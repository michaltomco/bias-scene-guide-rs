use super::*;

pub fn run(
    player: MpvPlayer,
    initial_record: Option<RecordLaunchRequest>,
    capture: crate::CaptureOptions,
) -> glib::MainLoop {
    gtk4::init().expect("Failed to initialize GTK4");
    Window::set_default_icon_name("maple");
    let win = Window::new();
    win.set_title(Some("Maple"));
    win.set_resizable(true);
    win.set_decorated(cfg!(windows));

    let prefs = prefs::load_prefs(&state_file_path());
    let capture_mode = capture.is_active();
    let active_theme_mode = capture.theme.unwrap_or(prefs.theme_mode);
    let (init_palette, init_live_slug, init_omarchy_gen) =
        crate::theme::resolve_palette(active_theme_mode);
    let theme_registry = kit::ThemeRegistry::new(init_palette.clone());
    let help_ctrl = kit::HelpController::new(prefs.hover_help_delay);
    let combined_css = crate::theme::build_app_css(&init_palette);
    #[allow(clippy::disallowed_methods)] // Sole runtime CssProvider seam.
    let css = CssProvider::new();
    #[allow(clippy::disallowed_methods, deprecated)] // Sole runtime CssProvider seam.
    css.load_from_data(&combined_css);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(&display, &css, 800);
    }

    let main_loop = glib::MainLoop::new(None, false);
    let auto_switch = prefs.auto_switch;
    let (init_card_w, init_card_h) = capture
        .size
        .unwrap_or((prefs.card_width, prefs.card_height));
    let init_bias_state = hypr::query_bias_state();
    win.set_default_size(init_card_w, init_card_h);

    let audio_settings = Arc::new(AudioMixSettings::new(
        0.5,
        prefs.metronome_volume as f32,
        false,
    ));
    audio_settings.set_metronome_sound(prefs.metronome_sound);
    audio_settings.set_metronome_offset_ms(prefs.metronome_offset_ms);
    let init_metro = PlayMetronome::new(player.clone(), audio_settings.clone());

    let practice_audio_io = Arc::new(crate::audio_io::PlatformAudioIo::new());
    let practice_wet_hub = crate::audio_io::WetAudioHub::with_poll_interval(
        practice_audio_io.clone(),
        crate::audio_io::CHUNK_FRAMES,
        std::time::Duration::from_secs(2),
    );

    let (recall_ch, recall_tx) = MainThreadChannel::<RecallUiEvent>::new();
    let recall_emit: RecallUiEmit = Arc::new(move |ev| recall_tx.send(ev));
    let init_recall = RecallUiState::new(
        practice_wet_hub.clone(),
        practice_audio_io.clone(),
        prefs.recall_enabled,
        prefs.recall_duration_mins,
        prefs.recall_export_format,
        prefs.recall_export_dir.clone(),
        recall_emit,
    );

    let rec_input_port_shared = Arc::new(Mutex::new(prefs.rec_input_port.clone()));
    let bias_output_sink_shared = Arc::new(Mutex::new(prefs.bias_output_sink.clone()));
    crate::midi::set_midi_output_port(prefs.midi_output_port.clone());
    let dry_di_hub = crate::audio_io::DryDiHub::new(
        practice_audio_io.clone(),
        crate::audio_io::CHUNK_FRAMES,
        rec_input_port_shared.clone(),
    );
    let init_inst_profiles =
        crate::instrument_detection::load_profiles(&crate::util::instrument_profiles_file_path());
    let (det_ch, det_tx) = MainThreadChannel::<crate::instrument_detector::DetectorEvent>::new();
    let (cal_ch, cal_tx) = MainThreadChannel::<crate::instrument_detector::CalibrationEvent>::new();
    let cal_emit: Arc<dyn Fn(crate::instrument_detector::CalibrationEvent) + Send + Sync> =
        Arc::new(move |ev| cal_tx.send(ev));
    let init_detector = crate::instrument_detector::InstrumentDetector::new(
        dry_di_hub.clone(),
        prefs.instrument_detection_enabled && !capture_mode,
        init_inst_profiles.clone(),
        move |ev| det_tx.send(ev),
    );
    let (fr_ch, fr_tx) = MainThreadChannel::<crate::focusrite_control::FocusriteSnapshot>::new();
    let init_focusrite_worker = crate::focusrite_control::FocusriteWorker::new(move |snap| {
        fr_tx.send(snap);
    });
    let focusrite_auto_flag = Arc::new(AtomicBool::new(prefs.focusrite_auto_inst_air));
    let tuner_suppress_unmute = Arc::new(AtomicBool::new(false));
    let (route_ch, route_tx) = MainThreadChannel::<BiasRouteSnapshot>::new();
    let init_bias_route_worker = BiasRouteWorker::with_adapter(
        practice_audio_io.clone(),
        rec_input_port_shared.clone(),
        move |snap| {
            route_tx.send(snap);
        },
    );

    let (inst_ch, inst_tx) = MainThreadChannel::<InstrumentAudioState>::new();
    let init_inst_audio =
        InstrumentAudioWorker::with_adapter(practice_audio_io.clone(), move |st| {
            inst_tx.send(st);
        });

    let (tl_wf_ch, tl_wf_tx) = MainThreadChannel::<TimelineWaveformResult>::new();
    let init_tl_wf_worker = TimelineWaveformWorker::new(move |res| {
        tl_wf_tx.send(res);
    });

    let app = Rc::new(RefCell::new(App {
        win: win.clone(),
        main_loop: main_loop.clone(),
        channel_drains: Vec::new(),
        catalog: SongCatalog::new(songs_file_path(), songs_dir_path()),
        setup_session: {
            let mut ss = SetupSession::new(auto_switch);
            let _ = ss.on_bias_state_changed(init_bias_state != BiasWinState::Stopped, |uuid| {
                BiasLibrary::global().resolve_bias_scene(uuid)
            });
            ss
        },
        loaded_song: None,
        size: (init_card_w, init_card_h),
        bias_state: init_bias_state,
        bias_launching: false,
        launch_bias_on_start: prefs.launch_bias_on_start,
        mix_inst: "bass".to_string(),
        drag_preview_pos: None,
        hover_x: None,
        dragging: false,
        drag_start_x: 0.0,
        songs_tab: SongsDialogTab::default(),
        songs_expand: None,
        repertoire: crate::repertoire::RepertoireViewState {
            sort: prefs.repertoire_sort,
            ..Default::default()
        },
        repertoire_ui: RepertoireUiWidgets::default(),
        shell: None,
        nudge_timer: None,
        card_width: init_card_w,
        card_height: init_card_h,
        width_save_timer: None,
        capture_mode,
        theme_mode: active_theme_mode,
        theme_registry,
        help_ctrl,
        omarchy_monitor: None,
        omarchy_debounce: None,
        last_omarchy_gen: init_omarchy_gen,
        live_theme_slug: init_live_slug,
        css_provider: Some(css),
        dropdowns: ToolbarDropdownManager::default(),
        dropdown_hover_timers: std::array::from_fn(|_| None),
        syncing_loop_speed: Cell::new(false),
        editing_loop_id: None,
        editing_loop_entry: None,
        count_in_timer: None,
        tabs_session: {
            let mut ts = TabsSession::new();
            let _ = ts.set_instrument_tuning(Some(crate::retune::PartRetuneCfg {
                tuning_midi: prefs.tuner_tuning_midi.clone(),
                fold_octaves: prefs.tuner_fold_octaves,
            }));
            ts
        },
        anim_active: false,
        tick_id: None,
        bias_output_sink: prefs.bias_output_sink.clone(),
        bias_output_sink_shared: bias_output_sink_shared.clone(),
        midi_output_port: prefs.midi_output_port.clone(),
        tuner_suppress_unmute: tuner_suppress_unmute.clone(),
        bias_route_worker: init_bias_route_worker,
        bias_route_status: BiasRouteStatus::default(),
        bias_sinks: Vec::new(),
        scene_btns: Vec::new(),
        playlists_tab: PlaylistsTabState::new(),
        routines: RoutinesUiState::new(prefs.last_routine_id.clone(), prefs.routine_cue_chime),
        stem_runner: StemRunner::new(),
        stem_emit: None,
        stem_running_slug: None,
        stem_progress: 0.0,
        stem_stage: String::new(),
        stem_log_lines: Vec::new(),
        stem_last_finished: None,
        stem_dialog: None,
        timeline_wf: TimelineWaveformState::new(init_tl_wf_worker),
        inst_audio: init_inst_audio,
        inst_available: false,
        inst_vol_pct: 100.0,
        inst_vol_muted: false,
        syncing_inst_vol: false,
        edit_picker_row: None,
        tab_archive_dir: prefs.tab_archive_dir.clone(),
        tab_archive_filter: String::new(),
        tab_archive_syncing: false,
        tab_convert_gen: 0,
        tab_convert_emit: None,
        tab_sourcing_ui: TabSourcingWidgets::default(),
        custom_tunings: prefs.custom_tunings.clone(),
        tuner_tuning_midi: prefs.tuner_tuning_midi.clone(),
        tuner_tuning_bass_midi: prefs.tuner_tuning_bass_midi.clone(),
        tuner_tuning_guitar_midi: prefs.tuner_tuning_guitar_midi.clone(),
        tuner_fold_octaves: prefs.tuner_fold_octaves,
        tuner_tuning_tab: None,
        tuner_save_open: false,
        tuner_draft_name: String::new(),
        hover_dropdowns: prefs.hover_dropdowns,
        last_preset_bass_uuid: prefs.last_preset_bass_uuid.clone(),
        last_preset_guitar_uuid: prefs.last_preset_guitar_uuid.clone(),
        inst_detect: {
            let mut ui = InstrumentDetectionUi::new(
                prefs.instrument_detection_enabled,
                prefs.focusrite_auto_inst_air,
                focusrite_auto_flag.clone(),
                dry_di_hub.clone(),
                init_inst_profiles,
                init_detector,
                init_focusrite_worker,
            );
            ui.cal_emit = Some(cal_emit);
            ui
        },
        rec_input_port: prefs.rec_input_port.clone(),
        rec_input_port_shared,
        metronome_volume: prefs.metronome_volume,
        metronome_sound: prefs.metronome_sound,
        metronome_offset_ms: prefs.metronome_offset_ms,
        audio_settings: audio_settings.clone(),
        rec_explicit_dir: None,
        rec_tabs_visible: true,
        rec_play_pos_s: None,
        rec_play_pos_mono: None,
        rec_play_total_s: 1.0,
        rec_play_mode: WaveformPlayMode::Idle,
        rec_anim_active: false,
        syncing_rec_controls: false,
        tuner_muted_bias: false,
        tuner_a4_hz: DEFAULT_A4_HZ,
        tuner_engine: TunerEngine::with_dry_hub(DEFAULT_A4_HZ, dry_di_hub.clone()),
        tuner_emit: None,
        tuner_pitch: None,
        tuner_active: false,
        tuner_level: 0.0,
        tuner_error: None,
        tuner_detector: crate::retune::TuningDetector::default(),
        playback: new_app_playback_runtime(
            player,
            init_metro,
            None,
            RecordingController::with_dry_hub(
                dry_di_hub.clone(),
                practice_audio_io.clone(),
                audio_settings.clone(),
                None,
                Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
            ),
            crate::lick_library::LickPreviewController::new(
                Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
                practice_audio_io.clone(),
            ),
            crate::recall_buffer::RecallAuditionPlayer::new(practice_audio_io.clone()),
        ),
        practice_latency_ms: prefs.practice_latency_ms,
        practice_audio_io: practice_audio_io.clone(),
        practice_wet_hub,
        practice_engine_slug: String::new(),
        practice_emit: None,
        practice_banner_override: None,
        practice_count_in_text: None,
        practice_error_msg: None,
        syncing_practice_ui: Rc::new(Cell::new(false)),
        licks: {
            let mut l = LickModeState::new(practice_audio_io.clone());
            l.tab = prefs.practice_hub_tab;
            l
        },
        recall: init_recall,
    }));

    // Click-away dismissal for floating overlays & Entry focus
    let wc = GestureClick::new();
    wc.set_propagation_phase(PropagationPhase::Capture);
    let app_wc = app.clone();
    wc.connect_pressed(move |_g, _n, x, y| {
        let (click_plan, unfocus) = {
            let mut a = app_wc.borrow_mut();
            let picked = a.win.pick(x, y, gtk4::PickFlags::DEFAULT);
            let p_ref = picked.as_ref();
            let ctx = dropdown_context(&a);
            let click_plan = {
                // Borrow `a` immutably inside the hit-test closure, then write back updated state.
                let mut mgr = a.dropdowns.clone();
                let res = mgr.on_outside_click(
                    |id| {
                        let (btn, drawer) = toolbar_dropdown_widgets(&a, id);
                        is_descendant(p_ref, btn.as_ref().map(|w| w.upcast_ref()))
                            || is_descendant(p_ref, drawer.as_ref().map(|w| w.upcast_ref()))
                    },
                    ctx,
                );
                a.dropdowns = mgr;
                res
            };
            let mut uf = false;
            if let Some(fw) = RootExt::focus(&a.win)
                && (fw.is::<Text>() || fw.is::<Entry>())
            {
                let fe = if fw.is::<Text>() {
                    fw.parent().unwrap_or_else(|| fw.clone())
                } else {
                    fw.clone()
                };
                if !is_descendant(p_ref, Some(&fe)) && !is_descendant(p_ref, Some(&fw)) {
                    uf = true;
                }
            }
            (click_plan, uf)
        };
        execute_dropdown_plan(&app_wc, click_plan.dropdown_plan);
        for id in click_plan.to_close {
            match id {
                OverlayId::PlaylistQueue => set_playlist_queue_open(&app_wc, false),
                OverlayId::Songs => set_songs_open(&app_wc, false),
                OverlayId::CompactOverflow => set_compact_overflow_open(&app_wc, false),
                OverlayId::RecTabParts => {
                    let _ = app_wc
                        .borrow_mut()
                        .dropdowns
                        .close_overlay(OverlayId::RecTabParts);
                    refresh_rec_tabs(&app_wc);
                }
                OverlayId::RecScenePicker => set_rec_scene_picker_open(&app_wc, false),
                OverlayId::SeparateAudioMixes => close_stem_dialog(&app_wc),
                OverlayId::InstrumentCalibration => set_calibration_open(&app_wc, false),
                _ => {}
            }
        }
        if unfocus {
            RootExt::set_focus(&app_wc.borrow().win, None::<&Widget>);
        }
    });
    let app_wcr = app.clone();
    wc.connect_released(move |_g, _n, _x, _y| stop_nudge_repeat(&app_wcr));
    let app_wcs = app.clone();
    wc.connect_stopped(move |_g| stop_nudge_repeat(&app_wcs));
    let app_wcu = app.clone();
    wc.connect_unpaired_release(move |_g, _x, _y, _b, _s| stop_nudge_repeat(&app_wcu));
    win.add_controller(wc);

    // Keyboard shortcuts (CAPTURE phase)
    let kc = EventControllerKey::new();
    kc.set_propagation_phase(PropagationPhase::Capture);
    let app_k = app.clone();
    kc.connect_key_pressed(move |_c, keyval, _code, state| {
        let (has_song, is_editable_focus) = {
            let a = app_k.borrow();
            let ed = RootExt::focus(&a.win)
                .map(|fw| fw.is_mapped() && (fw.is::<Text>() || fw.is::<Entry>()))
                .unwrap_or(false);
            (a.setup_session.song().is_some(), ed)
        };
        if !has_song {
            return glib::Propagation::Proceed;
        }
        if state.intersects(ModifierType::CONTROL_MASK | ModifierType::SUPER_MASK) {
            return glib::Propagation::Proceed;
        }
        let alt = state.contains(ModifierType::ALT_MASK);
        let shift = state.contains(ModifierType::SHIFT_MASK);
        let k = keyval.to_lower();
        if k == Key::Escape {
            let action = {
                let mut a = app_k.borrow_mut();
                let transpose_entry_focused = a
                    .shell
                    .as_ref()
                    .map(|_s| &_s.transport.sound.transpose_entry)
                    .is_some_and(|e| {
                        is_descendant(RootExt::focus(&a.win).as_ref(), Some(e.upcast_ref()))
                    });
                let esc_ctx = EscapeContext {
                    lick_preview_active: a.lick_preview().active_lick_id().is_some(),
                    tab_loop_pick_active: a.tabs_session.loop_pick()
                        != crate::tabs_session::TabLoopPick::Idle,
                    editing_loop_active: a.editing_loop_id.is_some(),
                    transpose_entry_focused,
                    songs_has_nested_view: false,
                    rec_open: a.rec_open(),
                    rec_running: a.rec_running(),
                };
                a.dropdowns.on_escape(esc_ctx)
            };
            match action {
                EscapeAction::None => {}
                EscapeAction::CloseOverlay(OverlayId::SeparateAudioMixes) => {
                    close_stem_dialog(&app_k);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(OverlayId::SessionSummary) => {
                    dismiss_session_summary(&app_k);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(OverlayId::InstrumentCalibration) => {
                    set_calibration_open(&app_k, false);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(OverlayId::CompactOverflow) => {
                    set_compact_overflow_open(&app_k, false);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(OverlayId::PlaylistQueue) => {
                    set_playlist_queue_open(&app_k, false);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(OverlayId::RecTabParts) => {
                    let _ = app_k
                        .borrow_mut()
                        .dropdowns
                        .close_overlay(OverlayId::RecTabParts);
                    refresh_rec_tabs(&app_k);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(OverlayId::RecScenePicker) => {
                    set_rec_scene_picker_open(&app_k, false);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(OverlayId::Songs) => {
                    if !pop_songs_sheet_view(&app_k) {
                        set_songs_open(&app_k, false);
                    }
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseOverlay(_) => return glib::Propagation::Stop,
                EscapeAction::PopSongsSheetView => {
                    pop_songs_sheet_view(&app_k);
                    return glib::Propagation::Stop;
                }
                EscapeAction::StopLickPreview => {
                    let _ = dispatch_playback(&app_k, PlaybackIntent::StopLickPreview);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CancelTabLoopPick => {
                    cancel_tab_loop_pick(&mut app_k.borrow_mut());
                    return glib::Propagation::Stop;
                }
                EscapeAction::CancelLoopRename => {
                    {
                        let mut a = app_k.borrow_mut();
                        a.editing_loop_id = None;
                        a.editing_loop_entry = None;
                    }
                    rebuild_loop_rows(&app_k);
                    notify_dropdown_focus_leave(&app_k, OverlayId::Looper);
                    return glib::Propagation::Stop;
                }
                EscapeAction::UnfocusTransposeEntry => {
                    let win = {
                        let a = app_k.borrow();
                        refresh_transpose_widgets(&a);
                        a.win.clone()
                    };
                    RootExt::set_focus(&win, None::<&Widget>);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CloseRecording => {
                    set_rec_open(&app_k, false);
                    return glib::Propagation::Stop;
                }
                EscapeAction::ApplyPlan(plan) => {
                    execute_dropdown_plan(&app_k, plan);
                    return glib::Propagation::Stop;
                }
            }
        }
        if is_editable_focus {
            return glib::Propagation::Proceed;
        }
        if alt {
            let dock_nav = {
                let a = app_k.borrow();
                should_handle_dock_alt_nav(
                    has_song,
                    a.routines.dock_mode() != DockMode::Hidden,
                    a.rec_open(),
                    is_editable_focus,
                )
            };
            match k {
                Key::Left | Key::KP_Left if dock_nav => {
                    dock_prev(&app_k);
                    return glib::Propagation::Stop;
                }
                Key::Right | Key::KP_Right if dock_nav => {
                    dock_next(&app_k);
                    return glib::Propagation::Stop;
                }
                Key::h | Key::Left | Key::KP_Left => {
                    cycle_mode(&app_k, -1);
                    return glib::Propagation::Stop;
                }
                Key::l | Key::Right | Key::KP_Right => {
                    cycle_mode(&app_k, 1);
                    return glib::Propagation::Stop;
                }
                Key::m => {
                    toggle_auto(&app_k);
                    return glib::Propagation::Stop;
                }
                Key::Up | Key::KP_Up | Key::k => {
                    adjust_transpose(&app_k, 1);
                    return glib::Propagation::Stop;
                }
                Key::Down | Key::KP_Down | Key::j => {
                    adjust_transpose(&app_k, -1);
                    return glib::Propagation::Stop;
                }
                Key::_0 | Key::KP_0 => {
                    set_transpose(&app_k, crate::mpv::DEFAULT_TRANSPOSE);
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            }
        }
        if shift {
            match k {
                Key::h | Key::Left | Key::KP_Left => {
                    jump_marker(&app_k, -1);
                    return glib::Propagation::Stop;
                }
                Key::l | Key::Right | Key::KP_Right => {
                    jump_marker(&app_k, 1);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        let rec_open_now = app_k.borrow().rec_open();
        if practice_hotkey_action(k, shift, alt, false, rec_open_now, is_editable_focus)
            == PracticeHotkeyAction::TogglePracticeCapture
        {
            toggle_practice_capture(&app_k);
            return glib::Propagation::Stop;
        }
        if rec_open_now {
            if k == Key::r {
                toggle_rec_record(&app_k);
                return glib::Propagation::Stop;
            }
            let slot_count = app_k.borrow().rec_controller().snapshot().loops.len();
            if let Some(idx) = rec_hotkey_to_slot_idx(k, slot_count) {
                select_rec_slot(&app_k, idx);
                return glib::Propagation::Stop;
            }
        } else {
            let max_sc = app_k.borrow().active_scene_capacity();
            if let Some(sc) = hotkey_to_scene(k, max_sc) {
                select_scene_manual(&app_k, sc);
                return glib::Propagation::Stop;
            }
        }
        match k {
            Key::space | Key::KP_Space => {
                if app_k.borrow().dropdowns.is_open(OverlayId::Recall) {
                    toggle_recall_audition(&app_k);
                } else {
                    toggle_play(&app_k);
                }
                glib::Propagation::Stop
            }
            Key::Left | Key::KP_Left | Key::h => {
                seek_by(&app_k, -SEEK_STEP);
                glib::Propagation::Stop
            }
            Key::Right | Key::KP_Right | Key::l => {
                seek_by(&app_k, SEEK_STEP);
                glib::Propagation::Stop
            }
            Key::Up | Key::KP_Up | Key::k => {
                adjust_volume(&app_k, VOL_STEP);
                glib::Propagation::Stop
            }
            Key::Down | Key::KP_Down | Key::j => {
                adjust_volume(&app_k, -VOL_STEP);
                glib::Propagation::Stop
            }
            Key::m => {
                toggle_mute(&app_k);
                glib::Propagation::Stop
            }
            Key::r => {
                if !rec_open_now {
                    set_rec_open(&app_k, true);
                }
                glib::Propagation::Stop
            }
            Key::t => {
                if rec_open_now && !app_k.borrow().rec_running() {
                    set_rec_open(&app_k, false);
                }
                glib::Propagation::Stop
            }
            Key::u => {
                click_toggle_toolbar_dropdown(&app_k, OverlayId::Tuner);
                glib::Propagation::Stop
            }
            Key::s => {
                let op = !app_k.borrow().dropdowns.is_open(OverlayId::Songs);
                set_songs_open(&app_k, op);
                glib::Propagation::Stop
            }
            Key::p => {
                let (so, exp, cur_sl) = {
                    let a = app_k.borrow();
                    (
                        a.dropdowns.is_open(OverlayId::Songs),
                        a.songs_expand.is_some(),
                        a.setup_session.song().map(|s| s.slug.clone()),
                    )
                };
                if so && exp {
                    set_songs_open(&app_k, false);
                } else if let Some(sl) = cur_sl {
                    app_k.borrow_mut().songs_expand = Some(sl);
                    set_songs_open(&app_k, true);
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    win.add_controller(kc);

    let app_dw = app.clone();
    win.connect_default_width_notify(move |_| schedule_reposition_toolbar_dropdowns(&app_dw));
    let app_dh = app.clone();
    win.connect_default_height_notify(move |_| schedule_reposition_toolbar_dropdowns(&app_dh));
    let app_rz = app.clone();
    win.connect_realize(move |w| {
        if let Some(surface) = w.surface() {
            let app_sw = app_rz.clone();
            surface.connect_notify_local(Some("width"), move |_, _| {
                schedule_reposition_toolbar_dropdowns(&app_sw);
            });
            let app_sh = app_rz.clone();
            surface.connect_notify_local(Some("height"), move |_, _| {
                schedule_reposition_toolbar_dropdowns(&app_sh);
            });
        }
    });

    let app_cl = app.clone();
    win.connect_close_request(move |_| {
        flush_prefs_save(&app_cl);
        {
            let mut a = app_cl.borrow_mut();
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::Shutdown);
            a.recall.shutdown();
            a.play_metro_mut().stop();
            a.tuner_engine.stop();
            if plan_tuner_close_unmute(&mut a.tuner_muted_bias)
                && let InstrumentAudioState::Available { id, .. } =
                    crate::audio_io::InstrumentAudio::query_bias_audio(a.practice_audio_io.as_ref())
            {
                let _ = crate::audio_io::InstrumentAudio::set_stream_mute(
                    a.practice_audio_io.as_ref(),
                    id,
                    false,
                );
            }
            a.stem_runner.cancel();
            let _ = a.dropdowns.close_overlay(OverlayId::SeparateAudioMixes);
            if let Some(host) = a.shell.as_ref().map(|_s| &_s.header.sheet_host) {
                host.dismiss();
            }
            stop_count_in_ui_timer(&mut a);
            a.playback.engines_mut().player.stop_and_close();
            a.main_loop.quit();
        }
        glib::Propagation::Proceed
    });

    // Recording engine event drain -> instant GTK main-thread wakeup via MainThreadChannel
    let (rec_ch, rec_tx) = MainThreadChannel::<RecordingControllerEvent>::new();
    let app_r = app.clone();
    let rec_drain = rec_ch.attach(move |ev| {
        handle_rec_event(&app_r, ev);
    });
    let rec_emit: Arc<dyn Fn(RecordingControllerEvent) + Send + Sync> =
        Arc::new(move |ev| rec_tx.send(ev));
    app.borrow()
        .rec_controller()
        .set_event_callback(Some(rec_emit));

    // Lick quick-preview event drain -> instant GTK main-thread wakeup via MainThreadChannel
    let (lick_ch, lick_tx) = MainThreadChannel::<crate::lick_library::LickPreviewEvent>::new();
    let app_l = app.clone();
    let lick_drain = lick_ch.attach(move |ev| {
        handle_lick_preview_event(&app_l, ev);
    });
    let lick_emit: Arc<dyn Fn(crate::lick_library::LickPreviewEvent) + Send + Sync> =
        Arc::new(move |ev| lick_tx.send(ev));
    app.borrow_mut().licks.preview_emit = Some(lick_emit);

    // Stem separator event drain -> instant GTK main-thread wakeup via MainThreadChannel
    let (stem_ch, stem_tx) = MainThreadChannel::<StemEvent>::new();
    let app_s = app.clone();
    let stem_drain = stem_ch.attach(move |ev| {
        handle_stem_event(&app_s, ev);
    });
    let stem_emit: Arc<dyn Fn(StemEvent) + Send + Sync> = Arc::new(move |ev| stem_tx.send(ev));
    app.borrow_mut().stem_emit = Some(stem_emit);

    // Tab format converter completion drain -> instant GTK main-thread wakeup
    let (tab_convert_ch, tab_convert_tx) = MainThreadChannel::<TabConvertDone>::new();
    let app_tc = app.clone();
    let tab_convert_drain = tab_convert_ch.attach_batch(move |batch| {
        handle_tab_convert_results(&app_tc, batch);
    });
    let tab_convert_emit: Arc<dyn Fn(TabConvertDone) + Send + Sync> =
        Arc::new(move |ev| tab_convert_tx.send(ev));
    app.borrow_mut().tab_convert_emit = Some(tab_convert_emit);

    // Chromatic tuner event drain -> feed every reading into detector, keep latest display state
    let (tuner_ch, tuner_tx) = MainThreadChannel::<TunerUpdate>::new();
    let app_t = app.clone();
    let tuner_drain = tuner_ch.attach_batch(move |batch| {
        if batch.is_empty() {
            return;
        }
        let detector_changed = {
            let mut a = app_t.borrow_mut();
            if !a.dropdowns.is_open(OverlayId::Tuner) {
                return;
            }
            let mut changed = false;
            for u in batch {
                match u {
                    TunerUpdate::Reading {
                        pitch,
                        active,
                        level,
                    } => {
                        if a.tuner_detector
                            .observe(pitch.map(|p| (p.midi, p.cents)), active)
                        {
                            changed = true;
                        }
                        a.tuner_pitch = pitch;
                        a.tuner_active = active;
                        a.tuner_level = level;
                        a.tuner_error = None;
                    }
                    TunerUpdate::Error(msg) => {
                        a.tuner_detector.reset_pending();
                        a.tuner_error = Some(msg);
                        a.tuner_pitch = None;
                        a.tuner_active = false;
                        a.tuner_level = 0.0;
                    }
                }
            }
            if let Some(cv) = a.shell.as_ref().map(|_s| &_s.drawers.tuner.canvas) {
                cv.queue_draw();
            }
            changed
        };
        if detector_changed {
            rebuild_tuner_tuning_ui(&app_t);
            reposition_open_toolbar_dropdowns(&app_t.borrow());
        }
    });
    let tuner_emit: Arc<dyn Fn(TunerUpdate) + Send + Sync> = Arc::new(move |u| tuner_tx.send(u));
    app.borrow_mut().tuner_emit = Some(tuner_emit);

    // Practice Recording engine event drain -> coalesced GTK main-thread wakeup via MainThreadChannel
    let (practice_ch, practice_tx) = MainThreadChannel::<crate::practice_rec::PracticeEvent>::new();
    let app_p = app.clone();
    let practice_drain = practice_ch.attach_batch(move |batch| {
        handle_practice_events(&app_p, &batch);
    });
    let practice_emit: crate::practice_rec::PracticeEventCallback =
        Arc::new(move |ev| practice_tx.send(ev));
    app.borrow_mut().practice_emit = Some(practice_emit);

    // Recall Buffer event drain -> coalesced GTK main-thread wakeup via MainThreadChannel
    let app_rc_d = app.clone();
    let recall_drain = recall_ch.attach_batch(move |batch| {
        let mut engine_dirty = false;
        for ev in batch {
            match ev {
                RecallUiEvent::EngineUpdated => {
                    engine_dirty = true;
                }
                other => {
                    handle_recall_ui_event(&app_rc_d, other);
                }
            }
        }
        if engine_dirty {
            handle_recall_ui_event(&app_rc_d, RecallUiEvent::EngineUpdated);
        }
    });

    // Single-instance control Unix socket IPC (--record & bias_output forwarding)
    let (ipc_ch, ipc_tx) = MainThreadChannel::<CtlIpcCommand>::new();
    let app_i = app.clone();
    let ipc_drain = ipc_ch.attach(move |cmd| match cmd {
        CtlIpcCommand::Record(req) => apply_record_launch_request(&app_i, req),
        CtlIpcCommand::BiasOutput { sink } => {
            {
                let mut a = app_i.borrow_mut();
                a.bias_output_sink = sink.clone();
                if let Ok(mut shared) = a.bias_output_sink_shared.lock() {
                    *shared = sink;
                }
                a.bias_route_worker.request_refresh();
                a.inst_audio.request_refresh();
            }
            schedule_prefs_save(&app_i, true);
        }
    });
    start_ctl_ipc_listener(move |cmd| {
        ipc_tx.send(cmd);
    });

    let app_br = app.clone();
    let route_drain = route_ch.attach(move |snap| {
        apply_bias_route_snapshot(&app_br, snap);
    });

    let rec_input_port_shared = app.borrow().rec_input_port_shared.clone();
    let bias_output_sink_shared = app.borrow().bias_output_sink_shared.clone();
    let tuner_suppress_unmute = app.borrow().tuner_suppress_unmute.clone();
    let route_worker_for_watch = app.borrow().bias_route_worker.clone();
    let fr_worker_for_hotplug = app.borrow().inst_detect.focusrite_worker.clone();
    let port_for_hotplug = app.borrow().rec_input_port_shared.clone();
    let fr_auto_flag_for_hotplug = app.borrow().inst_detect.focusrite_auto_flag.clone();
    let is_capture_mode = capture_mode;
    let audio_io_for_watch = app.borrow().practice_audio_io.clone();
    crate::bias_audio::start_bias_audio_route_watcher_with_adapter(
        audio_io_for_watch,
        rec_input_port_shared,
        bias_output_sink_shared,
        tuner_suppress_unmute,
        move |_status| {
            route_worker_for_watch.request_refresh();
        },
        move || {
            if is_capture_mode {
                return;
            }
            let port = port_for_hotplug
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let ch = crate::focusrite_control::resolve_focusrite_channel(&port);
            if fr_auto_flag_for_hotplug.load(Ordering::Acquire) {
                fr_worker_for_hotplug.request_enforce(ch);
            } else {
                fr_worker_for_hotplug.request_refresh(ch);
            }
        },
    );

    let app_det = app.clone();
    let det_drain = det_ch.attach(move |ev| {
        handle_detector_event(&app_det, ev);
    });
    let app_cal = app.clone();
    let cal_drain = cal_ch.attach(move |ev| {
        handle_calibration_event(&app_cal, ev);
    });
    let app_fr = app.clone();
    let fr_drain = fr_ch.attach(move |snap| {
        handle_focusrite_snapshot(&app_fr, snap);
    });

    let app_inst = app.clone();
    let inst_drain = inst_ch.attach(move |st| {
        let mut a = app_inst.borrow_mut();
        apply_instrument_audio_state(&mut a, st);
    });

    let app_tlwf = app.clone();
    let tl_wf_drain = tl_wf_ch.attach(move |res| {
        let mut a = app_tlwf.borrow_mut();
        apply_timeline_waveform_result(&mut a, res);
    });

    // Background BIAS FX 2 status watcher -> instant GTK main-thread wakeup via MainThreadChannel.
    enum BiasWatchMsg {
        State(BiasWinState),
        Launching,
        Scene(i32),
    }
    let (watch_ch, watch_tx) = MainThreadChannel::<BiasWatchMsg>::new();
    let app_w = app.clone();
    let watch_drain = watch_ch.attach(move |msg| {
        let mut a = app_w.borrow_mut();
        match msg {
            BiasWatchMsg::State(st) => {
                a.bias_state = st;
                let running = st != BiasWinState::Stopped;
                let _ = a.setup_session.on_bias_state_changed(running, |uuid| {
                    BiasLibrary::global().resolve_bias_scene(uuid)
                });
                if running {
                    a.bias_launching = false;
                    if matches!(
                        a.practice_wet_hub.refresh_bias_status(),
                        crate::audio_io::BiasPortStatus::Ready { .. }
                    ) {
                        a.practice_banner_override = None;
                    }
                } else {
                    a.inst_available = false;
                    let _ = a.practice_wet_hub.refresh_bias_status();
                    refresh_instrument_vol_widgets(&mut a);
                }
                a.inst_audio.request_refresh();
                refresh_bias_btn(&a);
                refresh_scene_btns(&a);
                refresh_practice_ui(&a);
            }
            BiasWatchMsg::Launching => {
                if a.bias_state == BiasWinState::Stopped {
                    a.bias_launching = true;
                    refresh_bias_btn(&a);
                }
            }
            BiasWatchMsg::Scene(sc) => {
                let plan = a.setup_session.on_footswitch_scene(sc);
                if plan.refresh_scene_buttons {
                    refresh_scene_btns(&a);
                }
            }
        }
    });

    app.borrow_mut().channel_drains.extend([
        rec_drain,
        lick_drain,
        stem_drain,
        tab_convert_drain,
        tuner_drain,
        practice_drain,
        recall_drain,
        ipc_drain,
        route_drain,
        inst_drain,
        det_drain,
        cal_drain,
        fr_drain,
        tl_wf_drain,
        watch_drain,
    ]);

    let tx_watch = watch_tx.clone();
    hypr::start_bias_status_watcher(move |st| {
        tx_watch.send(BiasWatchMsg::State(st));
    });

    let tx_fs = watch_tx.clone();
    crate::midi::start_footswitch_scene_watcher(move |sc| {
        tx_fs.send(BiasWatchMsg::Scene(sc));
    });

    if app.borrow().launch_bias_on_start {
        let tx_launch = watch_tx;
        std::thread::spawn(move || {
            if hypr::query_bias_state() == BiasWinState::Stopped
                && !bias_library::is_bias_process_running()
            {
                tx_launch.send(BiasWatchMsg::Launching);
                hypr::launch_bias_fx2();
            }
        });
    }

    // Live Omarchy parent-directory watcher (`$XDG_STATE_HOME/omarchy/current/`),
    // keyed on `theme.generation` with 80 ms debounce.
    #[cfg(not(windows))]
    {
        let cur_dir = crate::theme::omarchy_current_dir();
        if cur_dir.is_dir() {
            let gfile = gtk4::gio::File::for_path(&cur_dir);
            match gfile.monitor_directory(
                gtk4::gio::FileMonitorFlags::NONE,
                gtk4::gio::Cancellable::NONE,
            ) {
                Ok(monitor) => {
                    let app_m = app.clone();
                    monitor.connect_changed(move |_mon, file, _other, _ev| {
                        let fname = file
                            .basename()
                            .and_then(|n| n.to_str().map(|s| s.to_string()))
                            .unwrap_or_default();
                        if fname != "theme.generation" && fname != "theme.name" && fname != "theme"
                        {
                            return;
                        }
                        if let Some(old) = app_m.borrow_mut().omarchy_debounce.take() {
                            old.remove();
                        }
                        let app_d = app_m.clone();
                        let src = glib::timeout_add_local_once(
                            std::time::Duration::from_millis(80),
                            move || {
                                app_d.borrow_mut().omarchy_debounce = None;
                                let is_sys =
                                    app_d.borrow().theme_mode == crate::theme::ThemeMode::System;
                                let (slug, omarchy_gen, maybe_pal) =
                                    crate::theme::read_omarchy_live_theme();
                                let next_pal = {
                                    let mut a = app_d.borrow_mut();
                                    let changed = !omarchy_gen.is_empty()
                                        && omarchy_gen != a.last_omarchy_gen;
                                    if !slug.is_empty() {
                                        a.live_theme_slug = slug;
                                    }
                                    if changed {
                                        a.last_omarchy_gen = omarchy_gen;
                                    }
                                    if is_sys && changed { maybe_pal } else { None }
                                };
                                if let Some(pal) = next_pal {
                                    apply_live_theme_palette(&app_d, pal);
                                }
                            },
                        );
                        app_m.borrow_mut().omarchy_debounce = Some(src);
                    });
                    app.borrow_mut().omarchy_monitor = Some(monitor);
                }
                Err(err) => {
                    if !err.matches(gtk4::gio::IOErrorEnum::NotFound) {
                        eprintln!(
                            "maple: failed to monitor Omarchy theme directory {}: {err}",
                            cur_dir.display()
                        );
                    }
                }
            }
        }
    }

    // Construct the persistent GTK window shell and player widgets once at startup.
    build_shell(&app);

    // Immediately load last played song (or first playable song) and show window.
    let startup_plan = {
        let mut a = app.borrow_mut();
        let all_p = BiasLibrary::global().list_presets();
        a.run_setup_transition(|session, catalog| {
            session.restore_from_prefs(catalog, &all_p, &prefs, |uuid| {
                BiasLibrary::global().resolve_bias_scene(uuid)
            })
        })
    };
    if startup_plan.song_loaded.is_some() {
        execute_setup_plan(&app, startup_plan);
    }
    // Seed InstrumentDetector with the restored session's active instrument so startup
    // renders immediately and only switches after ~2 s if the *other* instrument is plugged in.
    if !capture_mode {
        let a = app.borrow();
        let seeded = a
            .setup_session
            .active_setup()
            .instrument()
            .and_then(crate::instrument_detection::DetectedInstrument::from_str_lossy);
        a.inst_detect.detector.seed_effective_instrument(seeded);
        let ch = a.inst_detect.active_channel(&a.rec_input_port);
        if a.inst_detect.focusrite_auto_inst_air {
            a.inst_detect.focusrite_worker.request_enforce(ch);
        } else {
            a.inst_detect.focusrite_worker.request_refresh(ch);
        }
    }
    if let Some(req) = initial_record {
        apply_record_launch_request(&app, req);
    }
    if capture.tabs_collapsed {
        set_tabs_open(&app, false);
    }
    if let Some(surface) = capture.open_surface.as_deref() {
        match surface {
            "songs" => set_songs_open(&app, true),
            "songs-export" => {
                let target = {
                    let a = app.borrow();
                    if let Some(song) = a.setup_session.song() {
                        Some((song.slug.clone(), song.title.clone()))
                    } else {
                        let all_p = BiasLibrary::global().list_presets();
                        a.catalog
                            .list_playable_songs(&all_p)
                            .into_iter()
                            .next()
                            .map(|s| (s.slug, s.title))
                    }
                };
                if let Some((ref slug, _)) = target {
                    app.borrow_mut().songs_expand = Some(slug.clone());
                }
                set_songs_open(&app, true);
                if let Some((slug, title)) = target {
                    let app_sub = app.clone();
                    glib::idle_add_local_once(move || {
                        songs_dialog::open_export_bundle_view(&app_sub, &slug, &title);
                    });
                }
            }
            "separate" | "stem-dialog" => open_stem_dialog(&app, None),
            "settings" | "app-settings" => set_app_settings_open(&app, true),
            "sound" | "transpose" => set_toolbar_dropdown_open(&app, OverlayId::Sound, true),
            "mix" | "audio-mix" => set_toolbar_dropdown_open(&app, OverlayId::AudioMix, true),
            "tabs" | "tab-settings" => {
                set_tabs_open(&app, true);
                set_toolbar_dropdown_open(&app, OverlayId::TabSettings, true);
            }
            "tabs-empty" => {
                set_tabs_open(&app, true);
                {
                    let mut a = app.borrow_mut();
                    if let Some(song) = a.setup_session.song().cloned() {
                        let tcfg = a.catalog.song_tabs_cfg(&song.slug);
                        let dur = if a.pb().duration_s > 0.0 {
                            a.pb().duration_s
                        } else {
                            song.duration
                        };
                        let bpm = resolve_fallback_bpm(&a);
                        let plan = a.tabs_session.load_empty_for_song(
                            &song.slug,
                            &song.title,
                            dur,
                            bpm,
                            &song.default_inst,
                            &tcfg,
                            false,
                            true,
                        );
                        execute_tabs_plan(&mut a, plan);
                    }
                }
                refresh_tabs_widgets(&app);
                refresh_tabs_sourcing_ui(&app);
            }
            "bias" | "bias-sound" => set_toolbar_dropdown_open(&app, OverlayId::BiasSound, true),
            "bias-presets" => {
                set_toolbar_dropdown_open(&app, OverlayId::BiasSound, true);
                let app_sub = app.clone();
                glib::idle_add_local_once(move || {
                    rebuild_bias_presets(&app_sub);
                    set_floating_submenu_open(&app_sub, OverlayId::BiasPresets, true);
                });
            }
            "tabs-parts" => {
                set_toolbar_dropdown_open(&app, OverlayId::TabSettings, true);
                let app_sub = app.clone();
                glib::idle_add_local_once(move || {
                    set_floating_submenu_open(&app_sub, OverlayId::TabParts, true);
                    refresh_tabs_widgets(&app_sub);
                    reposition_open_toolbar_dropdowns(&app_sub.borrow());
                });
            }
            "tabs-retune" => {
                set_tabs_open(&app, true);
                let target = {
                    let a = app.borrow();
                    a.tabs_session
                        .original_active_part()
                        .filter(|p| p.is_fretted && !p.is_percussion)
                        .map(|p| {
                            let mut t = p.tuning_midi.clone();
                            if let Some(last) = t.last_mut() {
                                *last = crate::retune::clamp_open_midi(*last - 2);
                            }
                            t
                        })
                };
                if let Some(tuning_midi) = target {
                    apply_tuner_tuning(&app, tuning_midi, false);
                }
                set_toolbar_dropdown_open(&app, OverlayId::Tuner, true);
            }
            "metronome" => set_toolbar_dropdown_open(&app, OverlayId::Metronome, true),
            "tuner" => set_toolbar_dropdown_open(&app, OverlayId::Tuner, true),
            "tuner-presets" => {
                set_toolbar_dropdown_open(&app, OverlayId::Tuner, true);
                let app_sub = app.clone();
                glib::idle_add_local_once(move || {
                    rebuild_tuner_presets_menu(&app_sub);
                    set_floating_submenu_open(&app_sub, OverlayId::TunerPresets, true);
                });
            }
            "tuner-detected" => {
                app.borrow_mut()
                    .tuner_detector
                    .seed_captured_low_to_high(vec![26, 33, 38, 43]);
                set_toolbar_dropdown_open(&app, OverlayId::Tuner, true);
                rebuild_tuner_tuning_ui(&app);
            }
            "edit" => set_toolbar_dropdown_open(&app, OverlayId::Edit, true),
            "looper" => set_toolbar_dropdown_open(&app, OverlayId::Looper, true),
            "practice" => set_toolbar_dropdown_open(&app, OverlayId::Practice, true),
            "practice-hub" => set_toolbar_dropdown_open(&app, OverlayId::PracticeHub, true),
            "recall" => set_toolbar_dropdown_open(&app, OverlayId::Recall, true),
            "instrument-detection" => {
                {
                    let mut a = app.borrow_mut();
                    a.inst_detect.enabled = true;
                    a.inst_detect.focusrite_state =
                        Some(crate::instrument_detection::FocusriteAlsaState {
                            channel: 1,
                            inst: true,
                            air: true,
                        });
                    a.inst_detect.state = crate::instrument_detection::DetectionState::Active {
                        effective_instrument: Some(
                            crate::instrument_detection::DetectedInstrument::Bass,
                        ),
                        physical_state: crate::instrument_detection::PhysicalState::Bass,
                        manual_override: false,
                        pending_switch: None,
                        alsa_mismatch: None,
                    };
                }
                refresh_instrument_detection_ui(&app);
                set_toolbar_dropdown_open(&app, OverlayId::InstrumentDetection, true);
            }
            "instrument-calibration" => {
                {
                    let mut a = app.borrow_mut();
                    a.inst_detect.focusrite_state =
                        Some(crate::instrument_detection::FocusriteAlsaState {
                            channel: 1,
                            inst: true,
                            air: true,
                        });
                    a.inst_detect.cal_step = crate::instrument_detection::ProfileClass::Guitar;
                    a.inst_detect.cal_progress = 0.0;
                    a.inst_detect.cal_peak_dbfs = Some(-88.4);
                }
                set_calibration_open(&app, true);
            }
            "rec" | "recording" => set_rec_open(&app, true),
            _ => {}
        }
    }
    refresh_instrument_detection_ui(&app);
    app.borrow().inst_audio.request_refresh();
    app.borrow().bias_route_worker.request_refresh();
    win.present();

    main_loop
}

/// Applies a new [`crate::theme::ThemePalette`] to the live `CssProvider` and notifies
/// all registered theme-reactive Cairo widgets.
pub(super) fn apply_live_theme_palette(
    app: &Rc<RefCell<App>>,
    palette: crate::theme::ThemePalette,
) {
    let combined_css = crate::theme::build_app_css(&palette);
    let (provider, registry, tab_canvas, rec_tab_canvas, rec_waveform) = {
        let a = app.borrow();
        (
            a.css_provider.clone(),
            a.theme_registry.clone(),
            a.shell.as_ref().map(|_s| _s.tabs.canvas.clone()),
            a.shell.as_ref().map(|_s| _s.recording.tab_canvas.clone()),
            a.shell.as_ref().map(|_s| _s.recording.waveform.clone()),
        )
    };
    if let Some(css) = provider {
        #[allow(clippy::disallowed_methods, deprecated)] // Sole runtime CssProvider seam.
        css.load_from_data(&combined_css);
    }
    if let Some(tc) = tab_canvas {
        tc.set_palette(palette.clone());
    }
    if let Some(rtc) = rec_tab_canvas {
        rtc.set_palette(palette.clone());
    }
    if let Some(rw) = rec_waveform {
        rw.set_palette(palette.clone());
    }
    registry.set_palette(palette);
}

/// Switches the active [`crate::theme::ThemeMode`] and immediately updates CSS + Cairo widgets.
pub(super) fn apply_theme_mode(app: &Rc<RefCell<App>>, mode: crate::theme::ThemeMode) {
    let (palette, slug, omarchy_gen) = crate::theme::resolve_palette(mode);
    {
        let mut a = app.borrow_mut();
        a.theme_mode = mode;
        if !slug.is_empty() {
            a.live_theme_slug = slug;
        }
        if !omarchy_gen.is_empty() {
            a.last_omarchy_gen = omarchy_gen;
        }
    }
    apply_live_theme_palette(app, palette);
}
