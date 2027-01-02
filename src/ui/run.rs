use super::*;

fn configure_gtk_app_identity() {
    glib::set_prgname(Some("maple"));
    glib::set_application_name("Maple");
}

pub fn run(
    player: MpvPlayer,
    initial_record: Option<RecordLaunchRequest>,
    capture: crate::CaptureOptions,
) -> glib::MainLoop {
    configure_gtk_app_identity();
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
    let combined_css = crate::ui::css::build_app_css(&init_palette);
    #[allow(clippy::disallowed_methods)] // Sole runtime CssProvider seam.
    let css = CssProvider::new();
    #[allow(clippy::disallowed_methods, deprecated)] // Sole runtime CssProvider seam.
    css.load_from_data(&combined_css);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(&display, &css, 800);
    }

    let main_loop = glib::MainLoop::new(None, false);
    let ui_runtime = Rc::new(RefCell::new(shell::UiRuntime::new(main_loop.clone())));
    shell::install_ui_runtime(ui_runtime.clone());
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
    let (det_ch, det_tx) = MainThreadChannel::<crate::instrument_detector::DetectorEvent>::new();
    let (cal_ch, cal_tx) = MainThreadChannel::<crate::instrument_detector::CalibrationEvent>::new();
    let cal_emit: Arc<dyn Fn(crate::instrument_detector::CalibrationEvent) + Send + Sync> =
        Arc::new(move |ev| cal_tx.send(ev));
    let init_detector = crate::instrument_detector::InstrumentDetector::new(
        dry_di_hub.clone(),
        Arc::new(crate::focusrite_control::SystemFocusriteControl::new()),
        crate::util::instrument_profiles_file_path(),
        prefs.instrument_detection_enabled && !capture_mode,
        prefs.focusrite_auto_inst_air,
        prefs.rec_input_port.clone(),
        move |ev| det_tx.send(ev),
    );
    let (count_in_ch, count_in_tx) = MainThreadChannel::<metronome::CountInEvent>::new();
    if !capture_mode {
        init_metro.set_on_count_in_event(move |ev| {
            count_in_tx.send(ev);
        });
    }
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

    let init_tuner = TunerSession::new(
        TunerSessionConfig {
            custom_tunings: prefs.custom_tunings.clone(),
            tuning_midi: prefs.tuner_tuning_midi.clone(),
            tuning_bass_midi: prefs.tuner_tuning_bass_midi.clone(),
            tuning_guitar_midi: prefs.tuner_tuning_guitar_midi.clone(),
            fold_octaves: prefs.tuner_fold_octaves,
            a4_hz: DEFAULT_A4_HZ,
        },
        dry_di_hub.clone(),
        practice_audio_io.clone(),
        init_inst_audio.clone(),
    );

    let (init_licks, init_lick_session) = LickModeState::new(practice_audio_io.clone());
    let (init_routine_stores, init_routine_err) =
        maple_core::practice_routine::PracticeSessionStores::load(
            crate::util::routines_file_path(),
            crate::util::playlists_file_path(),
            prefs.last_routine_id.clone(),
            prefs.routine_cue_chime,
        );
    let init_practice_eng = create_practice_engine_with_hub(
        practice_wet_hub.clone(),
        practice_audio_io.clone(),
        BTreeMap::new(),
        audio_settings.clone(),
    );
    let init_codec: Arc<dyn maple_core::audio_codec::AudioCodec> =
        Arc::new(crate::ffmpeg_decoder::SystemAudioCodec);
    let bias_source = Arc::new(maple_core::app_state::GlobalBiasLibrarySource);
    let core = AppState::from_parts(AppStateParts {
        catalog: SongCatalog::new(songs_file_path(), songs_dir_path()),
        bias_library: maple_core::app_state::BiasLibrarySource::snapshot(bias_source.as_ref()),
        bias_source,
        setup_session: {
            let mut ss = SetupSession::new(auto_switch);
            ss.set_last_preset_fallbacks(
                prefs.last_preset_bass_uuid.clone(),
                prefs.last_preset_guitar_uuid.clone(),
            );
            let _ = ss.on_bias_state_changed(init_bias_state != BiasWinState::Stopped, |uuid| {
                BiasLibrary::global().resolve_bias_scene(uuid)
            });
            ss
        },
        tabs_session: {
            let mut ts = TabsSession::new();
            let _ = ts.set_instrument_tuning(Some(crate::retune::PartRetuneCfg {
                tuning_midi: prefs.tuner_tuning_midi.clone(),
                fold_octaves: prefs.tuner_fold_octaves,
            }));
            ts
        },
        tuner: init_tuner,
        inst_detect: init_detector,
        playback: new_app_playback_runtime(
            player,
            init_metro,
            &prefs,
            Some(init_practice_eng),
            RecordingController::with_dry_hub(
                dry_di_hub.clone(),
                practice_audio_io.clone(),
                audio_settings.clone(),
                None,
                Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
            ),
            (
                crate::lick_library::LickPreviewController::new(
                    Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
                    practice_audio_io.clone(),
                ),
                crate::recall_buffer::RecallAuditionPlayer::new(practice_audio_io.clone()),
            ),
            audio_settings.clone(),
        ),
        licks: init_lick_session,
        session_mgr: crate::practice_routine::PracticeSessionManager::new(),
        routines: init_routine_stores,
        audio_settings: audio_settings.clone(),
        codec: init_codec,
        tab_converter: Arc::new(crate::tabs_converter::SystemTabConverter::new()),
    });

    let app = Rc::new(RefCell::new(App {
        core,
        size: (init_card_w, init_card_h),
        bias_state: init_bias_state,
        bias_launching: false,
        launch_bias_on_start: prefs.launch_bias_on_start,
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
        card_width: init_card_w,
        card_height: init_card_h,
        capture_mode,
        theme_mode: active_theme_mode,
        last_omarchy_gen: init_omarchy_gen,
        live_theme_slug: init_live_slug,
        syncing_loop_speed: Cell::new(false),
        editing_loop_id: None,
        anim_active: false,
        bias_output_sink: prefs.bias_output_sink.clone(),
        bias_output_sink_shared: bias_output_sink_shared.clone(),
        midi_output_port: prefs.midi_output_port.clone(),
        bias_route_worker: init_bias_route_worker,
        bias_route_status: BiasRouteStatus::default(),
        bias_sinks: Vec::new(),
        playlists_tab: PlaylistsTabState::new(),
        routines: RoutinesUiState::new(init_routine_err),
        stem_runner: StemRunner::new(),
        stem_emit: None,
        stem_running_slug: None,
        stem_progress: 0.0,
        stem_stage: String::new(),
        stem_log_lines: Vec::new(),
        stem_last_finished: None,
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
        hover_dropdowns: prefs.hover_dropdowns,
        inst_detect: {
            let mut ui = InstrumentDetectionUi::new();
            ui.cal_emit = Some(cal_emit);
            ui
        },
        rec_input_port: prefs.rec_input_port.clone(),
        rec_input_port_shared,
        rec_dry_monitor: prefs.rec_dry_monitor,
        metronome_volume: prefs.metronome_volume,
        metronome_sound: prefs.metronome_sound,
        metronome_offset_ms: prefs.metronome_offset_ms,
        rec_explicit_dir: None,
        rec_tabs_visible: true,
        rec_play_pos_s: None,
        rec_play_pos_mono: None,
        rec_play_total_s: 1.0,
        rec_play_mode: WaveformPlayMode::Idle,
        rec_anim_active: false,
        syncing_rec_controls: false,
        practice_latency_ms: prefs.practice_latency_ms,
        practice_audio_io: practice_audio_io.clone(),
        practice_wet_hub,
        practice_emit: None,
        practice_banner_override: None,
        practice_count_in_text: None,
        practice_error_msg: None,
        syncing_practice_ui: Rc::new(Cell::new(false)),
        licks: {
            let mut l = init_licks;
            l.tab = prefs.practice_hub_tab;
            l
        },
        recall: init_recall,
    }));

    // Click-away dismissal for floating overlays & Entry focus
    let wc = GestureClick::new();
    wc.set_propagation_phase(PropagationPhase::Capture);
    let app_wc = app.clone();
    let win_wc = win.clone();
    wc.connect_pressed(move |_g, _n, x, y| {
        let (click_plan, unfocus) = {
            let p_ref;
            let (picked, sub_hit, active_hit, ctx, uf) = {
                let a = app_wc.borrow();
                let picked = win_wc.pick(x, y, gtk4::PickFlags::DEFAULT);
                p_ref = picked.as_ref();
                let is_hit = |id: OverlayId| {
                    let (btn, drawer) = toolbar_dropdown_widgets(&a, id);
                    is_descendant(p_ref, btn.as_ref().map(|w| w.upcast_ref()))
                        || is_descendant(p_ref, drawer.as_ref().map(|w| w.upcast_ref()))
                };
                let sh = a.core.dropdowns.open_submenu().map(|id| (id, is_hit(id)));
                let ah = a.core.dropdowns.active_overlay().map(|id| (id, is_hit(id)));
                let mut uf = false;
                if let Some(fw) = RootExt::focus(&win_wc)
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
                (picked.clone(), sh, ah, dropdown_context(&a), uf)
            };
            let _ = picked;
            let plan = app_wc.borrow_mut().core.dropdowns.on_outside_click(
                |id| {
                    sub_hit.is_some_and(|(s, h)| s == id && h)
                        || active_hit.is_some_and(|(a_id, h)| a_id == id && h)
                },
                ctx,
            );
            (plan, uf)
        };
        execute_dropdown_plan(&app_wc, click_plan);
        if unfocus {
            RootExt::set_focus(&win_wc, None::<&Widget>);
        }
    });
    wc.connect_released(move |_g, _n, _x, _y| stop_nudge_repeat());
    wc.connect_stopped(move |_g| stop_nudge_repeat());
    wc.connect_unpaired_release(move |_g, _x, _y, _b, _s| stop_nudge_repeat());
    win.add_controller(wc);

    // Keyboard shortcuts (CAPTURE phase)
    let kc = EventControllerKey::new();
    kc.set_propagation_phase(PropagationPhase::Capture);
    let app_k = app.clone();
    let win_k = win.clone();
    kc.connect_key_pressed(move |_c, keyval, _code, state| {
        let (has_song, is_editable_focus) = {
            let a = app_k.borrow();
            let ed = RootExt::focus(&win_k)
                .map(|fw| fw.is_mapped() && (fw.is::<Text>() || fw.is::<Entry>()))
                .unwrap_or(false);
            (a.core.setup_session.song().is_some(), ed)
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
                let transpose_entry_focused = shell::try_ui_shell().is_some_and(|s| {
                    is_descendant(
                        RootExt::focus(&win_k).as_ref(),
                        Some(s.transport.sound.transpose_entry.upcast_ref()),
                    )
                });
                let songs_has_nested_view =
                    shell::try_ui_shell().is_some_and(|s| s.songs.sheet.push_depth() > 0);
                let esc_ctx = EscapeContext {
                    lick_preview_active: a.lick_preview().active_lick_id().is_some(),
                    tab_loop_pick_active: a.core.tabs_session.loop_pick()
                        != crate::tabs_session::TabLoopPick::Idle,
                    editing_loop_active: a.editing_loop_id.is_some(),
                    transpose_entry_focused,
                    songs_has_nested_view,
                    rec_open: a.rec_open(),
                    rec_running: a.rec_running(),
                };
                a.core.dropdowns.on_escape(esc_ctx)
            };
            match action {
                EscapeAction::None => {}
                EscapeAction::PopSongsSheetView => {
                    pop_songs_sheet_view(&app_k);
                    return glib::Propagation::Stop;
                }
                EscapeAction::StopLickPreview => {
                    dispatch_playback(&app_k, PlaybackIntent::StopLickPreview);
                    return glib::Propagation::Stop;
                }
                EscapeAction::CancelTabLoopPick => {
                    cancel_tab_loop_pick(&mut app_k.borrow_mut());
                    return glib::Propagation::Stop;
                }
                EscapeAction::CancelLoopRename => {
                    app_k.borrow_mut().editing_loop_id = None;
                    if let Some(sw) = shell::ui_widgets() {
                        *sw.editing_loop_entry.borrow_mut() = None;
                    }
                    rebuild_loop_rows(&app_k);
                    notify_dropdown_focus_leave(&app_k, OverlayId::Looper);
                    return glib::Propagation::Stop;
                }
                EscapeAction::UnfocusTransposeEntry => {
                    refresh_transpose_widgets(&app_k.borrow());
                    RootExt::set_focus(&win_k, None::<&Widget>);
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
                    RoutinesUiState::dock_mode(&a.core.session_mgr) != DockMode::Hidden,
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
                if app_k.borrow().core.dropdowns.is_open(OverlayId::Recall) {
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
                let op = !app_k.borrow().core.dropdowns.is_open(OverlayId::Songs);
                set_songs_open(&app_k, op);
                glib::Propagation::Stop
            }
            Key::p => {
                let (so, exp, cur_sl) = {
                    let a = app_k.borrow();
                    (
                        a.core.dropdowns.is_open(OverlayId::Songs),
                        a.songs_expand.is_some(),
                        a.core.setup_session.song().map(|s| s.slug.clone()),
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
    let rt_cl = ui_runtime.clone();
    win.connect_close_request(move |_| {
        flush_prefs_save(&app_cl);
        let monitor_plan = app_cl.borrow_mut().core.setup_session.close_rec_drawer();
        dispatch_playback(&app_cl, PlaybackIntent::Shutdown);
        let close_plan = {
            let mut a = app_cl.borrow_mut();
            a.recall.shutdown();
            a.core.tuner.shutdown();
            a.stem_runner.cancel();
            if let Some(sw) = shell::ui_widgets()
                && let Some(ref dw) = *sw.stem_dialog.borrow()
            {
                cancel_title_fetch_timer(dw);
                dw.auto_title.borrow_mut().cancel_pending_fetch();
            }
            if let Some(h) = a.inst_detect.cal_handle.take() {
                h.cancel();
            }
            a.core.dropdowns.force_close_all()
        };
        if monitor_plan.midi_switch.is_some() {
            execute_scene_plan(&app_cl, monitor_plan);
            crate::midi::MidiSwitcher::global().flush();
        }
        execute_dropdown_plan(&app_cl, close_plan);
        {
            let mut a = app_cl.borrow_mut();
            if let Some(s) = shell::try_ui_shell() {
                s.header.sheet_host.dismiss();
            }
            a.core.playback.engines_mut().player.stop_and_close();
            rt_cl.borrow().main_loop.quit();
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
            if !a.core.dropdowns.is_open(OverlayId::Tuner) {
                return;
            }
            let mut changed = false;
            for u in batch {
                if a.core.tuner.on_tuner_update(u) {
                    changed = true;
                }
            }
            if let Some(s) = shell::try_ui_shell() {
                s.tuner.canvas.queue_draw();
            }
            changed
        };
        if detector_changed {
            rebuild_tuner_tuning_ui(&app_t);
            reposition_open_toolbar_dropdowns(&app_t.borrow());
        }
    });
    let tuner_emit: Arc<dyn Fn(TunerUpdate) + Send + Sync> = Arc::new(move |u| tuner_tx.send(u));
    app.borrow_mut().core.tuner.set_emit(tuner_emit);

    // Practice Recording engine event drain -> coalesced GTK main-thread wakeup via MainThreadChannel
    let (practice_ch, practice_tx) = MainThreadChannel::<crate::practice_rec::PracticeEvent>::new();
    let app_p = app.clone();
    let practice_drain = practice_ch.attach_batch(move |batch| {
        handle_practice_events(&app_p, &batch);
    });
    let practice_emit: crate::practice_rec::PracticeEventCallback =
        Arc::new(move |ev| practice_tx.send(ev));
    {
        let mut a = app.borrow_mut();
        if let Some(eng) = a.practice_engine() {
            eng.set_event_callback(Some(practice_emit.clone()));
        }
        a.practice_emit = Some(practice_emit);
    }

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
        CtlIpcCommand::Reload { slug } => apply_catalog_reload(&app_i, slug.as_deref()),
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
    let tuner_suppress_unmute = app.borrow().core.tuner.bias_mute_suppressed_flag();
    let route_worker_for_watch = app.borrow().bias_route_worker.clone();
    let det_for_hotplug = app.borrow().core.inst_detect.clone();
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
            det_for_hotplug.on_focusrite_hotplug();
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
                let _ = a.core.setup_session.on_bias_state_changed(running, |uuid| {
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
                let plan = a.core.setup_session.on_footswitch_scene(sc);
                if plan.refresh_scene_buttons {
                    refresh_scene_btns(&a);
                }
            }
        }
    });

    let app_ci = app.clone();
    let count_in_drain = count_in_ch.attach(move |ev| match ev {
        metronome::CountInEvent::BeatTick => {
            refresh_count_in_badge(&app_ci.borrow());
        }
        metronome::CountInEvent::Finished { pos_s, playing } => {
            {
                let mut a = app_ci.borrow_mut();
                if playing {
                    snap_tab_clock(&mut a, Some(pos_s));
                }
                refresh_count_in_badge(&a);
            }
            dispatch_playback(&app_ci, PlaybackIntent::CountInFinished { pos_s, playing });
        }
    });

    ui_runtime.borrow_mut().channel_drains.extend([
        count_in_drain,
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
                    let rt_m = ui_runtime.clone();
                    monitor.connect_changed(move |_mon, file, _other, _ev| {
                        let fname = file
                            .basename()
                            .and_then(|n| n.to_str().map(|s| s.to_string()))
                            .unwrap_or_default();
                        if fname != "theme.generation" && fname != "theme.name" && fname != "theme"
                        {
                            return;
                        }
                        if let Some(old) = rt_m.borrow_mut().omarchy_debounce.take() {
                            old.remove();
                        }
                        let app_d = app_m.clone();
                        let rt_d = rt_m.clone();
                        let src = glib::timeout_add_local_once(
                            std::time::Duration::from_millis(80),
                            move || {
                                rt_d.borrow_mut().omarchy_debounce = None;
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
                                    apply_live_theme_palette(pal);
                                }
                            },
                        );
                        rt_m.borrow_mut().omarchy_debounce = Some(src);
                    });
                    ui_runtime.borrow_mut().omarchy_monitor = Some(monitor);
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
    build_shell(&app, win.clone(), theme_registry, help_ctrl, Some(css));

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
            .core
            .setup_session
            .active_setup()
            .instrument()
            .and_then(crate::instrument_detection::DetectedInstrument::from_str_lossy);
        a.core.inst_detect.seed_effective_instrument(seeded);
        a.core.inst_detect.on_focusrite_hotplug();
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
                    if let Some(song) = a.core.setup_session.song() {
                        Some((song.slug.clone(), song.title.clone()))
                    } else {
                        let all_p = BiasLibrary::global().list_presets();
                        a.core
                            .catalog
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
                    if let Some(song) = a.core.setup_session.song().cloned() {
                        let tcfg = a.core.catalog.song_tabs_cfg(&song.slug);
                        let dur = if a.pb().duration_s > 0.0 {
                            a.pb().duration_s
                        } else {
                            song.duration
                        };
                        let bpm = resolve_fallback_bpm(&a);
                        let plan = a.core.tabs_session.load_empty_for_song(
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
                    a.core
                        .tabs_session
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
                    .core
                    .tuner
                    .seed_detected_tuning(&[26, 33, 38, 43]);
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
                    a.inst_detect.capture_snapshot =
                        Some(crate::instrument_detector::InstrumentDetectionSnapshot {
                            enabled: true,
                            focusrite_auto_inst_air: true,
                            is_calibrated: true,
                            take_counts: [1, 1, 1],
                            state: crate::instrument_detection::DetectionState::Active {
                                effective_instrument: Some(
                                    crate::instrument_detection::DetectedInstrument::Bass,
                                ),
                                physical_state: crate::instrument_detection::PhysicalState::Bass,
                                manual_override: false,
                                pending_switch: None,
                                alsa_mismatch: None,
                            },
                            focusrite_state: Some(
                                crate::instrument_detection::FocusriteAlsaState {
                                    channel: 1,
                                    inst: true,
                                    air: true,
                                },
                            ),
                            focusrite_error: None,
                        });
                }
                refresh_instrument_detection_ui(&app);
                set_toolbar_dropdown_open(&app, OverlayId::InstrumentDetection, true);
            }
            "instrument-calibration" => {
                {
                    let mut a = app.borrow_mut();
                    let mut snap = a.core.inst_detect.snapshot();
                    snap.focusrite_state = Some(crate::instrument_detection::FocusriteAlsaState {
                        channel: 1,
                        inst: true,
                        air: true,
                    });
                    a.inst_detect.capture_snapshot = Some(snap);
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
pub(super) fn apply_live_theme_palette(palette: crate::theme::ThemePalette) {
    let combined_css = crate::ui::css::build_app_css(&palette);
    let (provider, registry, tab_canvas, rec_tab_canvas, rec_waveform) = {
        let sh = shell::try_ui_shell();
        (
            sh.as_ref().and_then(|s| s.css_provider.borrow().clone()),
            sh.as_ref().map(|s| s.theme_registry.clone()),
            sh.as_ref().map(|s| s.tabs.canvas.clone()),
            sh.as_ref().map(|s| s.recording.tab_canvas.clone()),
            sh.as_ref().map(|s| s.recording.waveform.clone()),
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
    if let Some(reg) = registry {
        reg.set_palette(palette);
    }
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
    apply_live_theme_palette(palette);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_configure_gtk_app_identity_sets_maple_prgname_and_app_name() {
        configure_gtk_app_identity();
        assert_eq!(glib::prgname().as_deref(), Some("maple"));
        assert_eq!(glib::application_name().as_deref(), Some("Maple"));
    }
}
