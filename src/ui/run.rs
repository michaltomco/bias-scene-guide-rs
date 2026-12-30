use super::*;

pub fn run(
    player: MpvPlayer,
    initial_record: Option<RecordLaunchRequest>,
    capture: crate::CaptureOptions,
) -> glib::MainLoop {
    gtk4::init().expect("Failed to initialize GTK4");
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

    let (recall_tx, recall_rx) = std::sync::mpsc::channel::<RecallUiEvent>();
    let recall_pending = Arc::new(AtomicBool::new(false));
    let recall_pending_tx = recall_pending.clone();
    let recall_tx_m = Arc::new(Mutex::new(recall_tx));
    let recall_emit: RecallUiEmit = Arc::new(move |ev| {
        if let Ok(g) = recall_tx_m.lock() {
            let _ = g.send(ev);
        }
        if !recall_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = RECALL_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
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
    let tuner_suppress_unmute = Arc::new(AtomicBool::new(false));
    let (route_tx, route_rx) = std::sync::mpsc::channel::<BiasRouteSnapshot>();
    let route_pending = Arc::new(AtomicBool::new(false));
    let route_pending_tx = route_pending.clone();
    let route_tx_worker = route_tx.clone();
    let init_bias_route_worker = BiasRouteWorker::new(rec_input_port_shared.clone(), move |snap| {
        let _ = route_tx_worker.send(snap);
        if !route_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = BIAS_ROUTE_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let (inst_tx, inst_rx) = std::sync::mpsc::channel::<InstrumentAudioState>();
    let inst_pending = Arc::new(AtomicBool::new(false));
    let inst_pending_tx = inst_pending.clone();
    let init_inst_audio = InstrumentAudioWorker::new(move |st| {
        let _ = inst_tx.send(st);
        if !inst_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = INST_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let (tl_wf_tx, tl_wf_rx) = std::sync::mpsc::channel::<TimelineWaveformResult>();
    let tl_wf_pending = Arc::new(AtomicBool::new(false));
    let tl_wf_pending_tx = tl_wf_pending.clone();
    let init_tl_wf_worker = TimelineWaveformWorker::new(move |res| {
        let _ = tl_wf_tx.send(res);
        if !tl_wf_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = TIMELINE_WF_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let app = Rc::new(RefCell::new(App {
        win: win.clone(),
        main_loop: main_loop.clone(),
        player,
        catalog: SongCatalog::new(songs_file_path(), songs_dir_path()),
        setup_session: {
            let mut ss = SetupSession::new(auto_switch);
            let _ = ss.on_bias_state_changed(init_bias_state != BiasWinState::Stopped, |uuid| {
                BiasLibrary::global().resolve_bias_scene(uuid)
            });
            ss
        },
        layout: None,
        size: (init_card_w, init_card_h),
        bias_state: init_bias_state,
        bias_launching: false,
        launch_bias_on_start: prefs.launch_bias_on_start,
        mix_inst: "bass".to_string(),
        drag_preview_pos: None,
        hover_x: None,
        dragging: false,
        drag_start_x: 0.0,
        songs_open: false,
        songs_tab: SongsDialogTab::default(),
        songs_expand: None,
        repertoire: crate::repertoire::RepertoireViewState {
            sort: prefs.repertoire_sort,
            ..Default::default()
        },
        repertoire_ui: RepertoireUiWidgets::default(),
        shell_ui: ShellUiWidgets::default(),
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
        saved_loops: Vec::new(),
        editing_loop_id: None,
        editing_loop_entry: None,
        count_in_timer: None,
        tabs_open: false,
        tabs_session: TabsSession::new(),
        anim_active: false,
        tick_id: None,
        root_box: None,
        card_overlay: None,
        player_overlay: None,
        songs_btn: None,
        bias_btn: None,
        bias_icon: None,
        bias_drawer: None,
        bias_power_btn: None,
        bias_power_icon: None,
        bias_win_btn: None,
        bias_win_icon: None,
        bias_output_sink: prefs.bias_output_sink.clone(),
        bias_output_sink_shared: bias_output_sink_shared.clone(),
        midi_output_port: prefs.midi_output_port.clone(),
        tuner_suppress_unmute: tuner_suppress_unmute.clone(),
        bias_route_worker: init_bias_route_worker,
        bias_route_status: BiasRouteStatus::default(),
        bias_sinks: Vec::new(),
        bias_route_status_lbl: None,
        bias_fix_btn: None,
        bias_sinks_box: None,
        bias_presets_box: None,
        scene_semaphore_box: None,
        scene_btns: Vec::new(),
        app_settings_btn: None,
        app_settings_icon: None,
        app_settings_drawer: None,
        songs_sheet: None,
        songs_drawer: None,
        songs_scroll: None,
        songs_rows_box: None,
        songs_link_box: None,
        songs_add_btn: None,
        songs_add_lbl: None,
        songs_add_icon: None,
        playlists_tab: PlaylistsTabState::new(),
        routines: RoutinesUiState::new(prefs.last_routine_id.clone(), prefs.routine_cue_chime),
        stem_runner: StemRunner::new(),
        stem_emit: None,
        stem_running_slug: None,
        stem_progress: 0.0,
        stem_stage: String::new(),
        stem_log_lines: Vec::new(),
        stem_last_finished: None,
        stem_modal_open: false,
        stem_dialog: None,
        play_btn: None,
        play_icon: None,
        mode_btns: BTreeMap::new(),
        mode_icons: BTreeMap::new(),
        mix_btn: None,
        mix_icon: None,
        mix_drawer: None,
        timeline: None,
        timeline_wf: TimelineWaveformState::new(init_tl_wf_worker),
        tl_hover_lbl: None,
        time_cur: None,
        count_in_lbl: None,
        time_tot: None,
        vol_btn: None,
        vol_icon: None,
        vol_scale: None,
        vol_pct: None,
        vol_box: None,
        sound_drawer: None,
        sound_play_mute_icon: None,
        transpose_entry: None,
        transpose_minus_btn: None,
        transpose_plus_btn: None,
        inst_audio: init_inst_audio,
        inst_available: false,
        inst_vol_pct: 100.0,
        inst_vol_muted: false,
        syncing_inst_vol: false,
        inst_vol_box: None,
        inst_vol_btn: None,
        inst_vol_icon: None,
        inst_vol_scale: None,
        inst_vol_pct_lbl: None,
        auto_btn: None,
        auto_icon: None,
        edit_btn: None,
        edit_icon: None,
        edit_drawer: None,
        edit_scroll: None,
        edit_rows_box: None,
        edit_sgs: None,
        edit_picker_row: None,
        edit_set_bar: None,
        edit_reset_btn: None,
        edit_promote_btn: None,
        edit_err_lbl: None,
        loop_btn: None,
        loop_icon: None,
        loop_drawer: None,
        loop_scroll: None,
        loop_rows_box: None,
        loop_speed_row: None,
        loop_speed_scale: None,
        loop_speed_reset_btn: None,
        loop_start_lbl: None,
        loop_end_lbl: None,
        loop_start_minus_btn: None,
        loop_start_plus_btn: None,
        loop_end_minus_btn: None,
        loop_end_plus_btn: None,
        loop_add_btn: None,
        loop_ab_bar: None,
        tabs_drawer: None,
        tabs_scroll: None,
        tab_canvas: None,
        tab_parts_list: None,
        tab_settings_btn: None,
        tab_settings_icon: None,
        tab_settings_box: None,
        tab_setup_box: None,
        tab_loaded_box: None,
        tab_offset_entry: None,
        tab_status_lbl: None,
        tab_loop_btn: None,
        tab_archive_dir: prefs.tab_archive_dir.clone(),
        tab_archive_filter: String::new(),
        tab_archive_syncing: false,
        tab_convert_gen: 0,
        tab_convert_queue: Arc::new(Mutex::new(Vec::new())),
        tab_sourcing_ui: TabSourcingWidgets::default(),
        rec_input_port: prefs.rec_input_port.clone(),
        rec_input_port_shared,
        metronome_volume: prefs.metronome_volume,
        metronome_sound: prefs.metronome_sound,
        metronome_offset_ms: prefs.metronome_offset_ms,
        play_metro: init_metro,
        audio_settings: audio_settings.clone(),
        rec_controller: RecordingController::new(
            audio_settings.clone(),
            None,
            Arc::new(crate::ffmpeg_decoder::decode_audio_window_stereo_f32),
        ),
        rec_explicit_dir: None,
        rec_tabs_visible: true,
        rec_play_pos_s: None,
        rec_play_pos_mono: None,
        rec_play_total_s: 1.0,
        rec_play_mode: WaveformPlayMode::Idle,
        rec_anim_active: false,
        syncing_rec_controls: false,
        rec_tab_parts_open: false,
        rec_btn: None,
        rec_icon: None,
        rec_drawer: None,
        rec_slot_pills_box: None,
        rec_slot_drop_zone: None,
        rec_start_entry: None,
        rec_end_entry: None,
        rec_nudge_btns: Vec::new(),
        rec_tabs_toggle_btn: None,
        rec_tabs_box: None,
        rec_tabs_scroll: None,
        rec_tab_canvas: None,
        rec_tab_part_btn: None,
        rec_tab_parts_box: None,
        rec_tab_parts_list: None,
        rec_waveform: None,
        rec_status_lbl: None,
        rec_record_btn: None,
        rec_backing_btn: None,
        rec_countin_switch: None,
        rec_bpm_spin: None,
        rec_reset_btn: None,
        rec_mix_prev_switch: None,
        rec_ui: RecUiWidgets::default(),
        rec_takes_scroll: None,
        rec_takes_box: None,
        rec_port_entry: None,
        metro_btn: None,
        metro_icon: None,
        metro_drawer: None,
        metro_vol_row: None,
        metro_mute_icon: None,
        metro_scale: None,
        metro_pct: None,
        metro_preset_btns: Vec::new(),
        tuner_muted_bias: false,
        tuner_a4_hz: DEFAULT_A4_HZ,
        tuner_engine: TunerEngine::new(DEFAULT_A4_HZ),
        tuner_emit: None,
        tuner_pitch: None,
        tuner_active: false,
        tuner_level: 0.0,
        tuner_error: None,
        tuner_btn: None,
        tuner_icon: None,
        tuner_drawer: None,
        tuner_canvas: None,
        tuner_ref_lbl: None,
        playback_coord: PlaybackCoordinator::with_prefs(false, false),
        practice_latency_ms: prefs.practice_latency_ms,
        practice_audio_io: practice_audio_io.clone(),
        practice_wet_hub,
        practice_engine: None,
        practice_engine_slug: String::new(),
        practice_emit: None,
        practice_banner_override: None,
        practice_count_in_text: None,
        practice_error_msg: None,
        syncing_practice_ui: Rc::new(Cell::new(false)),
        practice_rec_btn: None,
        practice_rec_icon: None,
        practice_btn: None,
        practice_drawer: None,
        practice_scope_chip: None,
        practice_summary_lbl: None,
        practice_bias_banner: None,
        practice_pass_pills_box: None,
        practice_new_pass_btn: None,
        practice_new_pass_lbl: None,
        practice_clear_btn: None,
        practice_empty_lbl: None,
        practice_plots_box: None,
        practice_waveform_da: None,
        practice_lollipop_da: None,
        practice_overview_da: None,
        practice_review_btn: None,
        practice_review_icon: None,
        practice_review_lbl: None,
        practice_solo_group: None,
        practice_mute_rec_btn: None,
        practice_mute_rec_icon: None,
        practice_ab_mix_lbl: None,
        practice_ab_scale: None,
        practice_lat_val_lbl: None,
        practice_auto_lat_btn: None,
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
        let (
            picked,
            close_songs,
            close_dd,
            close_overflow,
            close_rec_parts,
            close_rec_scene_picker,
            close_pl_queue,
            close_submenus,
            unfocus,
        ) = {
            let a = app_wc.borrow();
            let picked = a.win.pick(x, y, gtk4::PickFlags::DEFAULT);
            let p_ref = picked.as_ref();
            let csub: Vec<FloatingSubmenu> = FloatingSubmenu::ALL
                .into_iter()
                .filter(|&sm| {
                    let (btn_opt, menu_opt, _, _) = floating_submenu_widgets(&a, sm);
                    menu_opt.as_ref().is_some_and(|m| m.is_visible())
                        && !is_descendant(p_ref, btn_opt.as_ref().map(|w| w.upcast_ref()))
                        && !is_descendant(p_ref, menu_opt.as_ref().map(|w| w.upcast_ref()))
                })
                .collect();
            let cs = a.songs_open
                && !is_descendant(p_ref, a.songs_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.songs_drawer.as_ref().map(|w| w.upcast_ref()));
            let cdd = active_toolbar_dropdown_to_close_on_click(&a, p_ref);
            let cov = a.shell_ui.compact_overflow_open
                && !is_descendant(
                    p_ref,
                    a.shell_ui
                        .compact_overflow_btn
                        .as_ref()
                        .map(|w| w.upcast_ref()),
                )
                && !is_descendant(
                    p_ref,
                    a.shell_ui
                        .compact_overflow_drawer
                        .as_ref()
                        .map(|w| w.upcast_ref()),
                );
            let crp = a.rec_tab_parts_open
                && !is_descendant(p_ref, a.rec_tab_part_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.rec_tab_parts_box.as_ref().map(|w| w.upcast_ref()));
            let crs = a.rec_ui.scene_picker_open
                && !is_descendant(
                    p_ref,
                    a.rec_ui.scene_picker_btn.as_ref().map(|w| w.upcast_ref()),
                )
                && !is_descendant(
                    p_ref,
                    a.rec_ui.scene_picker_box.as_ref().map(|w| w.upcast_ref()),
                );
            let cpq = a.routines.playlist_queue_open
                && !is_descendant(
                    p_ref,
                    a.routines.queue_popover.as_ref().map(|w| w.upcast_ref()),
                )
                && !is_descendant(
                    p_ref,
                    a.routines.dock_center_btn.as_ref().map(|w| w.upcast_ref()),
                );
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
            (picked, cs, cdd, cov, crp, crs, cpq, csub, uf)
        };
        let _ = picked;
        for sm in close_submenus {
            set_floating_submenu_open(&app_wc, sm, false);
        }
        if close_pl_queue {
            set_playlist_queue_open(&app_wc, false);
        }
        if close_songs {
            set_songs_open(&app_wc, false);
        }
        if close_overflow {
            set_compact_overflow_open(&app_wc, false);
        }
        if let Some(dd) = close_dd {
            set_toolbar_dropdown_open(&app_wc, dd, false);
        }
        if close_rec_parts {
            app_wc.borrow_mut().rec_tab_parts_open = false;
            refresh_rec_tabs(&app_wc);
        }
        if close_rec_scene_picker {
            set_rec_scene_picker_open(&app_wc, false);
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
            if app_k.borrow().stem_modal_open {
                close_stem_dialog(&app_k);
                return glib::Propagation::Stop;
            }
            if app_k.borrow().routines.summary.is_some() {
                dismiss_session_summary(&app_k);
                return glib::Propagation::Stop;
            }
            if app_k.borrow().shell_ui.compact_overflow_open {
                set_compact_overflow_open(&app_k, false);
                return glib::Propagation::Stop;
            }
            if app_k.borrow().routines.playlist_queue_open {
                set_playlist_queue_open(&app_k, false);
                return glib::Propagation::Stop;
            }
            if app_k.borrow().licks.preview.active_lick_id().is_some() {
                let mut a = app_k.borrow_mut();
                let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
                drop(a);
                rebuild_lick_rows(&app_k);
                return glib::Propagation::Stop;
            }
            if app_k.borrow().tabs_session.loop_pick() != crate::tabs_session::TabLoopPick::Idle {
                cancel_tab_loop_pick(&mut app_k.borrow_mut());
                return glib::Propagation::Stop;
            }
            if app_k.borrow().editing_loop_id.is_some() {
                {
                    let mut a = app_k.borrow_mut();
                    a.editing_loop_id = None;
                    a.editing_loop_entry = None;
                }
                rebuild_loop_rows(&app_k);
                notify_dropdown_focus_leave(&app_k, ToolbarDropdown::Looper);
                return glib::Propagation::Stop;
            }
            let transpose_entry_focused = {
                let a = app_k.borrow();
                a.transpose_entry.as_ref().is_some_and(|e| {
                    is_descendant(RootExt::focus(&a.win).as_ref(), Some(e.upcast_ref()))
                })
            };
            if transpose_entry_focused {
                let win = {
                    let a = app_k.borrow();
                    refresh_transpose_widgets(&a);
                    a.win.clone()
                };
                RootExt::set_focus(&win, None::<&Widget>);
                return glib::Propagation::Stop;
            }
            let a_snap = {
                let a = app_k.borrow();
                (
                    a.rec_tab_parts_open,
                    a.dropdowns.first_open(),
                    a.songs_open,
                    a.tabs_open,
                    a.rec_open(),
                    a.rec_running(),
                )
            };
            if a_snap.0 {
                app_k.borrow_mut().rec_tab_parts_open = false;
                refresh_rec_tabs(&app_k);
                return glib::Propagation::Stop;
            }
            if close_all_floating_submenus(&app_k) {
                return glib::Propagation::Stop;
            }
            if let Some(dd) = a_snap.1 {
                set_toolbar_dropdown_open(&app_k, dd, false);
                return glib::Propagation::Stop;
            }
            if a_snap.2 {
                if !pop_songs_sheet_view(&app_k) {
                    set_songs_open(&app_k, false);
                }
                return glib::Propagation::Stop;
            }
            if a_snap.4 && !a_snap.5 {
                set_rec_open(&app_k, false);
                return glib::Propagation::Stop;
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
            let slot_count = app_k.borrow().rec_controller.snapshot().loops.len();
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
                if app_k.borrow().dropdowns.is_open(ToolbarDropdown::Recall) {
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
                click_toggle_toolbar_dropdown(&app_k, ToolbarDropdown::Tuner);
                glib::Propagation::Stop
            }
            Key::s => {
                let op = !app_k.borrow().songs_open;
                set_songs_open(&app_k, op);
                glib::Propagation::Stop
            }
            Key::p => {
                let (so, exp, cur_sl) = {
                    let a = app_k.borrow();
                    (
                        a.songs_open,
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
            a.licks.stop_preview();
            a.recall.shutdown();
            a.play_metro.stop();
            a.tuner_engine.stop();
            if plan_tuner_close_unmute(&mut a.tuner_muted_bias)
                && let InstrumentAudioState::Available { id, .. } =
                    crate::instrument_audio::query_bias_audio()
            {
                let _ = crate::instrument_audio::set_stream_mute(id, false);
            }
            a.stem_runner.cancel();
            a.stem_modal_open = false;
            if let Some(ref host) = a.shell_ui.sheet_host {
                host.dismiss();
            }
            stop_count_in_ui_timer(&mut a);
            a.player.stop_and_close();
            a.main_loop.quit();
        }
        glib::Propagation::Proceed
    });

    // Recording engine event drain -> instant GTK main-thread wakeup via idle_add_once
    let (rtx, rrx) = std::sync::mpsc::channel::<RecordingControllerEvent>();
    let r_pending = Arc::new(AtomicBool::new(false));
    let app_r = app.clone();
    let r_pending_d = r_pending.clone();
    let r_drain: Rc<dyn Fn()> = Rc::new(move || {
        r_pending_d.store(false, Ordering::Release);
        while let Ok(ev) = rrx.try_recv() {
            handle_rec_event(&app_r, ev);
        }
    });
    REC_DRAIN.with(|s| *s.borrow_mut() = Some(r_drain));
    let r_pending_tx = r_pending;
    let rtx_m = Arc::new(std::sync::Mutex::new(rtx));
    let rec_emit: Arc<dyn Fn(RecordingControllerEvent) + Send + Sync> = Arc::new(move |ev| {
        if let Ok(g) = rtx_m.lock() {
            let _ = g.send(ev);
        }
        if !r_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = REC_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
    app.borrow()
        .rec_controller
        .set_event_callback(Some(rec_emit));

    // Lick quick-preview event drain -> instant GTK main-thread wakeup via idle_add_once
    let (ltx, lrx) = std::sync::mpsc::channel::<crate::lick_library::LickPreviewEvent>();
    let l_pending = Arc::new(AtomicBool::new(false));
    let app_l = app.clone();
    let l_pending_d = l_pending.clone();
    let l_drain: Rc<dyn Fn()> = Rc::new(move || {
        l_pending_d.store(false, Ordering::Release);
        while let Ok(ev) = lrx.try_recv() {
            handle_lick_preview_event(&app_l, ev);
        }
    });
    LICK_PREVIEW_DRAIN.with(|s| *s.borrow_mut() = Some(l_drain));
    let l_pending_tx = l_pending;
    let ltx_m = Arc::new(std::sync::Mutex::new(ltx));
    let lick_emit: Arc<dyn Fn(crate::lick_library::LickPreviewEvent) + Send + Sync> =
        Arc::new(move |ev| {
            if let Ok(g) = ltx_m.lock() {
                let _ = g.send(ev);
            }
            if !l_pending_tx.swap(true, Ordering::AcqRel) {
                glib::idle_add_once(|| {
                    let cb = LICK_PREVIEW_DRAIN.with(|s| s.borrow().clone());
                    if let Some(f) = cb {
                        f();
                    }
                });
            }
        });
    app.borrow_mut().licks.preview_emit = Some(lick_emit);

    // Stem separator event drain -> instant GTK main-thread wakeup via idle_add_once
    let (stx, srx) = std::sync::mpsc::channel::<StemEvent>();
    let s_pending = Arc::new(AtomicBool::new(false));
    let app_s = app.clone();
    let s_pending_d = s_pending.clone();
    let s_drain: Rc<dyn Fn()> = Rc::new(move || {
        s_pending_d.store(false, Ordering::Release);
        while let Ok(ev) = srx.try_recv() {
            handle_stem_event(&app_s, ev);
        }
    });
    STEM_DRAIN.with(|s| *s.borrow_mut() = Some(s_drain));
    let s_pending_tx = s_pending;
    let stx_m = Arc::new(std::sync::Mutex::new(stx));
    let stem_emit: Arc<dyn Fn(StemEvent) + Send + Sync> = Arc::new(move |ev| {
        if let Ok(g) = stx_m.lock() {
            let _ = g.send(ev);
        }
        if !s_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = STEM_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
    app.borrow_mut().stem_emit = Some(stem_emit);

    // Tab format converter completion drain -> instant GTK main-thread wakeup
    let app_tc = app.clone();
    let tc_drain: Rc<dyn Fn()> = Rc::new(move || {
        drain_tab_convert_queue(&app_tc);
    });
    TAB_CONVERT_DRAIN.with(|s| *s.borrow_mut() = Some(tc_drain));

    // Chromatic tuner event drain -> keep latest reading and redraw gauge
    let (ttx, trx) = std::sync::mpsc::channel::<TunerUpdate>();
    let t_pending = Arc::new(AtomicBool::new(false));
    let app_t = app.clone();
    let t_pending_d = t_pending.clone();
    let t_drain: Rc<dyn Fn()> = Rc::new(move || {
        t_pending_d.store(false, Ordering::Release);
        let mut latest = None;
        while let Ok(u) = trx.try_recv() {
            latest = Some(u);
        }
        if let Some(u) = latest {
            let mut a = app_t.borrow_mut();
            if !a.dropdowns.is_open(ToolbarDropdown::Tuner) {
                return;
            }
            match u {
                TunerUpdate::Reading {
                    pitch,
                    active,
                    level,
                } => {
                    a.tuner_pitch = pitch;
                    a.tuner_active = active;
                    a.tuner_level = level;
                    a.tuner_error = None;
                }
                TunerUpdate::Error(msg) => {
                    a.tuner_error = Some(msg);
                    a.tuner_pitch = None;
                    a.tuner_active = false;
                    a.tuner_level = 0.0;
                }
            }
            if let Some(ref cv) = a.tuner_canvas {
                cv.queue_draw();
            }
        }
    });
    TUNER_DRAIN.with(|s| *s.borrow_mut() = Some(t_drain));
    let t_pending_tx = t_pending;
    let ttx_m = Arc::new(std::sync::Mutex::new(ttx));
    let tuner_emit: Arc<dyn Fn(TunerUpdate) + Send + Sync> = Arc::new(move |u| {
        if let Ok(g) = ttx_m.lock() {
            let _ = g.send(u);
        }
        if !t_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = TUNER_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
    app.borrow_mut().tuner_emit = Some(tuner_emit);

    // Practice Recording engine event drain -> coalesced GTK main-thread wakeup via idle_add_once
    let (ptx, prx) = std::sync::mpsc::channel::<crate::practice_rec::PracticeEvent>();
    let p_pending = Arc::new(AtomicBool::new(false));
    let app_p = app.clone();
    let p_pending_d = p_pending.clone();
    let p_drain: Rc<dyn Fn()> = Rc::new(move || {
        p_pending_d.store(false, Ordering::Release);
        let mut batch = Vec::new();
        while let Ok(ev) = prx.try_recv() {
            batch.push(ev);
        }
        handle_practice_events(&app_p, &batch);
    });
    PRACTICE_DRAIN.with(|s| *s.borrow_mut() = Some(p_drain));
    let p_pending_tx = p_pending;
    let ptx_m = Arc::new(std::sync::Mutex::new(ptx));
    let practice_emit: crate::practice_rec::PracticeEventCallback = Arc::new(move |ev| {
        if let Ok(g) = ptx_m.lock() {
            let _ = g.send(ev);
        }
        if !p_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = PRACTICE_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
    app.borrow_mut().practice_emit = Some(practice_emit);

    // Recall Buffer event drain -> coalesced GTK main-thread wakeup via idle_add_once
    let app_rc_d = app.clone();
    let recall_pending_d = recall_pending;
    let recall_drain: Rc<dyn Fn()> = Rc::new(move || {
        recall_pending_d.store(false, Ordering::Release);
        let mut engine_dirty = false;
        while let Ok(ev) = recall_rx.try_recv() {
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
    RECALL_DRAIN.with(|s| *s.borrow_mut() = Some(recall_drain));

    // Single-instance control Unix socket IPC (--record & bias_output forwarding)
    let (itx, irx) = std::sync::mpsc::channel::<CtlIpcCommand>();
    let i_pending = Arc::new(AtomicBool::new(false));
    let app_i = app.clone();
    let i_pending_d = i_pending.clone();
    let i_drain: Rc<dyn Fn()> = Rc::new(move || {
        i_pending_d.store(false, Ordering::Release);
        while let Ok(cmd) = irx.try_recv() {
            match cmd {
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
            }
        }
    });
    IPC_DRAIN.with(|s| *s.borrow_mut() = Some(i_drain));
    let i_pending_tx = i_pending;
    start_ctl_ipc_listener(move |cmd| {
        let _ = itx.send(cmd);
        if !i_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = IPC_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let app_br = app.clone();
    let route_pending_d = route_pending.clone();
    let route_drain: Rc<dyn Fn()> = Rc::new(move || {
        route_pending_d.store(false, Ordering::Release);
        while let Ok(snap) = route_rx.try_recv() {
            apply_bias_route_snapshot(&app_br, snap);
        }
    });
    BIAS_ROUTE_DRAIN.with(|s| *s.borrow_mut() = Some(route_drain));

    let rec_input_port_shared = app.borrow().rec_input_port_shared.clone();
    let bias_output_sink_shared = app.borrow().bias_output_sink_shared.clone();
    let tuner_suppress_unmute = app.borrow().tuner_suppress_unmute.clone();
    let route_worker_for_watch = app.borrow().bias_route_worker.clone();
    crate::bias_audio::start_bias_audio_route_watcher(
        rec_input_port_shared,
        bias_output_sink_shared,
        tuner_suppress_unmute,
        move |_status| {
            route_worker_for_watch.request_refresh();
        },
    );

    let app_inst = app.clone();
    let inst_pending_d = inst_pending;
    let inst_drain: Rc<dyn Fn()> = Rc::new(move || {
        inst_pending_d.store(false, Ordering::Release);
        while let Ok(st) = inst_rx.try_recv() {
            let mut a = app_inst.borrow_mut();
            apply_instrument_audio_state(&mut a, st);
        }
    });
    INST_DRAIN.with(|s| *s.borrow_mut() = Some(inst_drain));

    let app_tlwf = app.clone();
    let tl_wf_pending_d = tl_wf_pending;
    let tl_wf_drain: Rc<dyn Fn()> = Rc::new(move || {
        tl_wf_pending_d.store(false, Ordering::Release);
        while let Ok(res) = tl_wf_rx.try_recv() {
            let mut a = app_tlwf.borrow_mut();
            apply_timeline_waveform_result(&mut a, res);
        }
    });
    TIMELINE_WF_DRAIN.with(|s| *s.borrow_mut() = Some(tl_wf_drain));

    // Background BIAS FX 2 status watcher -> instant GTK main-thread wakeup via idle_add_once.
    enum BiasWatchMsg {
        State(BiasWinState),
        Launching,
        Scene(i32),
    }
    let (tx, rx) = std::sync::mpsc::channel::<BiasWatchMsg>();
    let pending = Arc::new(AtomicBool::new(false));
    let app_w = app.clone();
    let pending_d = pending.clone();
    let drain: Rc<dyn Fn()> = Rc::new(move || {
        pending_d.store(false, Ordering::Release);
        while let Ok(msg) = rx.try_recv() {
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
        }
    });
    WATCH_DRAIN.with(|s| *s.borrow_mut() = Some(drain));

    let tx_watch = tx.clone();
    let pending_tx = pending.clone();
    hypr::start_bias_status_watcher(move |st| {
        let _ = tx_watch.send(BiasWatchMsg::State(st));
        if !pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = WATCH_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let tx_fs = tx.clone();
    let pending_fs = pending.clone();
    crate::midi::start_footswitch_scene_watcher(move |sc| {
        let _ = tx_fs.send(BiasWatchMsg::Scene(sc));
        if !pending_fs.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = WATCH_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    if app.borrow().launch_bias_on_start {
        let tx_launch = tx;
        let pending_launch = pending;
        std::thread::spawn(move || {
            if hypr::query_bias_state() == BiasWinState::Stopped
                && !bias_library::is_bias_process_running()
            {
                let _ = tx_launch.send(BiasWatchMsg::Launching);
                if !pending_launch.swap(true, Ordering::AcqRel) {
                    glib::idle_add_once(|| {
                        let cb = WATCH_DRAIN.with(|s| s.borrow().clone());
                        if let Some(f) = cb {
                            f();
                        }
                    });
                }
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
    if let Some(req) = initial_record {
        apply_record_launch_request(&app, req);
    }
    if capture.tabs_collapsed {
        set_tabs_open(&app, false);
    }
    if let Some(surface) = capture.open_surface.as_deref() {
        match surface {
            "songs" => set_songs_open(&app, true),
            "settings" | "app-settings" => set_app_settings_open(&app, true),
            "sound" | "transpose" => set_toolbar_dropdown_open(&app, ToolbarDropdown::Sound, true),
            "mix" | "audio-mix" => set_toolbar_dropdown_open(&app, ToolbarDropdown::AudioMix, true),
            "tabs" | "tab-settings" => {
                set_tabs_open(&app, true);
                set_toolbar_dropdown_open(&app, ToolbarDropdown::TabSettings, true);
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
            "bias" | "bias-sound" => {
                set_toolbar_dropdown_open(&app, ToolbarDropdown::BiasSound, true)
            }
            "bias-presets" => {
                set_toolbar_dropdown_open(&app, ToolbarDropdown::BiasSound, true);
                let app_sub = app.clone();
                glib::idle_add_local_once(move || {
                    rebuild_bias_presets(&app_sub);
                    set_floating_submenu_open(&app_sub, FloatingSubmenu::BiasPresets, true);
                });
            }
            "tabs-parts" => {
                set_toolbar_dropdown_open(&app, ToolbarDropdown::TabSettings, true);
                let app_sub = app.clone();
                glib::idle_add_local_once(move || {
                    set_floating_submenu_open(&app_sub, FloatingSubmenu::TabParts, true);
                    refresh_tabs_widgets(&app_sub);
                    reposition_open_toolbar_dropdowns(&app_sub.borrow());
                });
            }
            "metronome" => set_toolbar_dropdown_open(&app, ToolbarDropdown::Metronome, true),
            "tuner" => set_toolbar_dropdown_open(&app, ToolbarDropdown::Tuner, true),
            "edit" => set_toolbar_dropdown_open(&app, ToolbarDropdown::Edit, true),
            "looper" => set_toolbar_dropdown_open(&app, ToolbarDropdown::Looper, true),
            "practice" => set_toolbar_dropdown_open(&app, ToolbarDropdown::Practice, true),
            "practice-hub" => set_toolbar_dropdown_open(&app, ToolbarDropdown::PracticeHub, true),
            "recall" => set_toolbar_dropdown_open(&app, ToolbarDropdown::Recall, true),
            "rec" | "recording" => set_rec_open(&app, true),
            _ => {}
        }
    }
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
            a.tab_canvas.clone(),
            a.rec_tab_canvas.clone(),
            a.rec_waveform.clone(),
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
