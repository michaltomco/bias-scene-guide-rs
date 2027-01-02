use super::session::{
    PLAIN_DRY_MISSING_STATUS, apply_rec_dry_monitor_toggle_with, set_rec_open_with,
};
use super::*;

fn mk_loop(num: i32, target_scene: i32, name: &str) -> rec_store::RecordingLoop {
    rec_store::RecordingLoop {
        key: format!("scene_{:02}", num),
        num,
        target_scene,
        name: name.to_string(),
        backing_wav: None,
        song_start_s: Some(0.0),
        duration_s: 12.0,
        recording_start_s: 2.0,
        bpm: 110.0,
        default_recording_start_s: 2.0,
        default_bpm: 110.0,
        count_in_beats: 4,
        persisted: false,
    }
}

#[test]
fn test_rec_hotkeys_seed_cap_and_pill_meta() {
    // Record-mode hotkeys 1..=9, 0, -, = map to indices 0..=11 gated by slot_count
    assert_eq!(rec_hotkey_to_slot_idx(Key::_1, 4), Some(0));
    assert_eq!(rec_hotkey_to_slot_idx(Key::_5, 4), None);
    assert_eq!(rec_hotkey_to_slot_idx(Key::_5, 8), Some(4));
    assert_eq!(rec_hotkey_to_slot_idx(Key::_0, 10), Some(9));
    assert_eq!(rec_hotkey_to_slot_idx(Key::minus, 10), None);
    assert_eq!(rec_hotkey_to_slot_idx(Key::minus, 12), Some(10));
    assert_eq!(rec_hotkey_to_slot_idx(Key::equal, 16), Some(11));
    assert_eq!(rec_hotkey_to_slot_idx(Key::q, 16), None);

    // Seed cap respects active setup when selected, otherwise allows full 1..=16
    assert_eq!(rec_seed_max_scenes(false, "", 4), None);
    assert_eq!(rec_seed_max_scenes(false, "uuid-1", 4), Some(4));
    assert_eq!(rec_seed_max_scenes(true, "uuid-1", 12), Some(12));

    let loops = vec![
        mk_loop(1, 1, "Intro"),
        mk_loop(2, 2, "Verse A"),
        mk_loop(5, 2, "Verse B"),
    ];
    let badges = rec_store::loop_badges(&loops);

    let empty_meta = build_rec_pill_meta(&loops, 0, false, false, &badges[0]);
    assert_eq!(empty_meta.label, "S1");
    assert!(empty_meta.is_empty);
    assert!(!empty_meta.is_done);
    assert_eq!(empty_meta.group_scene, None);
    assert!(empty_meta.tooltip.contains("skipped"));

    let grp_done = build_rec_pill_meta(&loops, 1, true, true, &badges[1]);
    assert_eq!(grp_done.label, "2a");
    assert!(!grp_done.is_empty);
    assert!(grp_done.is_done);
    assert_eq!(grp_done.group_scene, Some(2));
    assert!(grp_done.tooltip.contains("Scene 2"));
    assert!(grp_done.tooltip.contains("2a"));
    assert!(grp_done.tooltip.contains("loop 2"));

    let grp_empty = build_rec_pill_meta(&loops, 2, false, false, &badges[2]);
    assert_eq!(grp_empty.label, "2b");
    assert!(grp_empty.is_empty);
    assert_eq!(grp_empty.group_scene, Some(2));
    assert!(grp_empty.tooltip.contains("Scene 2"));
    assert!(grp_empty.tooltip.contains("skipped"));
}

#[test]
fn test_rec_layout_meter_and_scene_picker_state() {
    assert_eq!(rec_layout_mode(false), RecLayoutMode::Wide);
    assert_eq!(rec_layout_mode(true), RecLayoutMode::Compact);

    assert_eq!(rec_meter_level(-99.0), (0.0, RecMeterZone::Normal));
    assert_eq!(rec_meter_level(-30.0), (0.5, RecMeterZone::Normal));
    assert_eq!(rec_meter_level(-9.0).1, RecMeterZone::Warn);
    assert_eq!(rec_meter_level(-1.0).1, RecMeterZone::Hot);
    assert_eq!(rec_meter_level(3.0), (1.0, RecMeterZone::Hot));

    let loops = vec![
        mk_loop(1, 1, "Intro"),
        mk_loop(2, 2, "Verse A"),
        mk_loop(5, 2, "Verse B"),
        mk_loop(3, 3, "Chorus"),
    ];
    assert!(rec_scene_picker_state(&loops, 9).is_none());

    let s0 = rec_scene_picker_state(&loops, 0).expect("state for idx 0");
    assert_eq!(s0.current_scene, 1);
    assert!(!s0.is_grouped);
    assert_eq!(s0.targets.len(), 2);
    assert_eq!(s0.targets[0].scene, 2);
    assert_eq!(s0.targets[1].scene, 3);

    let s1 = rec_scene_picker_state(&loops, 1).expect("state for idx 1");
    assert_eq!(s1.current_scene, 2);
    assert_eq!(s1.current_badge, "2a");
    assert!(s1.is_grouped);
    assert_eq!(s1.targets.len(), 2);
    assert_eq!(s1.targets[0].scene, 1);
    assert_eq!(s1.targets[1].scene, 3);
}

fn build_test_rec_app(tmp_dir: &std::path::Path) -> Rc<RefCell<App>> {
    let win = Window::new();
    let main_loop = glib::MainLoop::new(None, false);
    let init_palette = crate::theme::ThemePalette::dark();
    let theme_registry = kit::ThemeRegistry::new(init_palette);
    let help_ctrl = kit::HelpController::new(crate::prefs::HoverHelpDelay::Off);
    let audio_settings = Arc::new(AudioMixSettings::new(0.5, 0.5, false));
    let fake_io = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
    let dry_hub = crate::audio_io::DryDiHub::new(
        fake_io.clone(),
        crate::audio_io::CHUNK_FRAMES,
        Arc::new(Mutex::new(String::new())),
    );
    let rec_controller = RecordingController::with_dry_hub(
        dry_hub.clone(),
        fake_io.clone(),
        audio_settings.clone(),
        None,
        Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
    );
    let (_det_ch, det_tx) = MainThreadChannel::<crate::instrument_detector::DetectorEvent>::new();
    let (_cal_ch, _cal_tx) =
        MainThreadChannel::<crate::instrument_detector::CalibrationEvent>::new();
    let detector = crate::instrument_detector::InstrumentDetector::new(
        dry_hub.clone(),
        Arc::new(crate::focusrite_control::SystemFocusriteControl::new()),
        tmp_dir.join("instrument_profiles.json"),
        false,
        false,
        String::new(),
        move |ev| det_tx.send(ev),
    );
    let (_route_ch, route_tx) = MainThreadChannel::<BiasRouteSnapshot>::new();
    let rec_input_port_shared = Arc::new(Mutex::new(String::new()));
    let route_worker = BiasAudioCoordinator::with_adapter(
        fake_io.clone(),
        rec_input_port_shared.clone(),
        Arc::new(Mutex::new(String::new())),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
        move |s| route_tx.send(s.route),
        || {},
    );
    let (_inst_ch, inst_tx) = MainThreadChannel::<InstrumentAudioState>::new();
    let inst_audio =
        InstrumentAudioWorker::with_adapter(fake_io.clone(), move |st| inst_tx.send(st));
    let (_tl_wf_ch, tl_wf_tx) = MainThreadChannel::<TimelineWaveformResult>::new();
    let tl_wf_worker = TimelineWaveformWorker::new(move |r| tl_wf_tx.send(r));
    let practice_audio_io = Arc::new(crate::audio_io::PlatformAudioIo::new());
    let practice_wet_hub = crate::audio_io::WetAudioHub::with_poll_interval(
        practice_audio_io.clone(),
        crate::audio_io::CHUNK_FRAMES,
        std::time::Duration::from_secs(60),
    );
    let (_recall_ch, recall_tx) = MainThreadChannel::<RecallUiEvent>::new();
    let recall_emit: RecallUiEmit = Arc::new(move |ev| recall_tx.send(ev));
    let recall = RecallUiState::new(
        practice_wet_hub.clone(),
        false,
        2,
        crate::recall_buffer::RecallExportFormat::Wav,
        String::new(),
        recall_emit,
    );
    let tuner = TunerSession::new(
        TunerSessionConfig::default(),
        dry_hub,
        practice_audio_io.clone(),
        inst_audio.clone(),
    );
    shell::install_ui_runtime(Rc::new(RefCell::new(shell::UiRuntime::new(main_loop))));
    let (licks, lick_session) = LickModeState::new();
    let core = AppState::from_parts(AppStateParts {
        catalog: SongCatalog::new(tmp_dir.join("songs.json"), tmp_dir.join("songs")),
        bias_library: maple_core::app_state::BiasLibrarySnapshot::default(),
        bias_source: Arc::new(maple_core::app_state::StaticBiasLibrarySource::new(
            maple_core::app_state::BiasLibrarySnapshot::default(),
        )),
        setup_session: SetupSession::new(false),
        tabs_session: TabsSession::new(),
        tuner,
        inst_detect: detector,
        playback: new_app_playback_runtime(
            MpvPlayer::new(),
            PlayMetronome::with_adapters(
                Arc::new(crate::metronome::FakeMetronomeClock::default()),
                audio_settings.clone(),
                fake_io.clone(),
                Arc::new(crate::audio_codec::FakeAudioCodec::new()),
            ),
            &Default::default(),
            None,
            rec_controller,
            playback_adapters::AppPlaybackExtras {
                lick_preview: crate::lick_library::LickPreviewController::new(
                    Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
                    fake_io.clone(),
                ),
                recall_audition: crate::recall_buffer::RecallAuditionPlayer::new(fake_io),
            },
            audio_settings.clone(),
        ),
        licks: lick_session,
        session_mgr: crate::practice_routine::PracticeSessionManager::new(),
        routines: crate::practice_routine::PracticeSessionStores::in_memory(),
        audio_settings,
        codec: Arc::new(crate::audio_codec::FakeAudioCodec::new()),
        tab_converter: Arc::new(crate::tabs_converter::SystemTabConverter::new()),
    });
    let app = Rc::new(RefCell::new(App {
        core,
        size: (900, 700),
        bias_state: BiasWinState::Stopped,
        bias_launching: false,
        launch_bias_on_start: false,
        drag_preview_pos: None,
        hover_x: None,
        dragging: false,
        drag_start_x: 0.0,
        songs_tab: SongsDialogTab::default(),
        songs_expand: None,
        repertoire: crate::repertoire::RepertoireViewState::default(),
        card_width: 900,
        card_height: 700,
        capture_mode: true,
        theme_mode: crate::theme::ThemeMode::Dark,
        last_omarchy_gen: String::new(),
        live_theme_slug: String::new(),
        syncing_loop_speed: Cell::new(false),
        editing_loop_id: None,
        anim_active: false,
        bias_output_sink: String::new(),
        bias_output_sink_shared: Arc::new(Mutex::new(String::new())),
        midi_output_port: String::new(),
        bias_route_worker: route_worker,
        bias_route_status: BiasRouteStatus::default(),
        bias_sinks: Vec::new(),
        playlists_tab: PlaylistsTabState::new(),
        routines: RoutinesUiState::new(None),
        stem_runner: StemRunner::new(),
        stem_emit: None,
        stem_running_slug: None,
        stem_progress: 0.0,
        stem_stage: String::new(),
        stem_log_lines: Vec::new(),
        stem_last_finished: None,
        timeline_wf: TimelineWaveformState::new(tl_wf_worker),
        inst_audio,
        inst_available: false,
        inst_vol_pct: 100.0,
        inst_vol_muted: false,
        syncing_inst_vol: false,
        edit_picker_row: None,
        tab_archive_dir: String::new(),
        tab_archive_filter: String::new(),
        tab_archive_syncing: false,
        tab_convert_gen: 0,
        tab_convert_emit: None,
        hover_dropdowns: false,
        inst_detect: InstrumentDetectionUi::new(),
        rec_input_port: String::new(),
        rec_input_port_shared,
        rec_dry_monitor: true,
        metronome_volume: 50,
        metronome_sound: click_audio::MetronomeSound::Woodblock,
        metronome_offset_ms: 0,
        rec_explicit_dir: Some(tmp_dir.join("rec")),
        rec_tabs_visible: true,
        rec_play_pos_s: None,
        rec_play_pos_mono: None,
        rec_play_total_s: 1.0,
        rec_play_mode: WaveformPlayMode::Idle,
        rec_anim_active: false,
        syncing_rec_controls: false,
        practice_latency_ms: 0,
        practice_audio_io,
        practice_wet_hub,
        practice_emit: None,
        practice_banner_override: None,
        practice_count_in_text: None,
        practice_error_msg: None,
        syncing_practice_ui: Rc::new(Cell::new(false)),
        licks,
        recall,
    }));
    build_shell(&app, win, theme_registry, help_ctrl, None);
    app
}

fn seed_test_rec_song(
    app: &Rc<RefCell<App>>,
    tmp_dir: &std::path::Path,
) -> (PathBuf, String, String) {
    let rec_dir = tmp_dir.join("rec");
    std::fs::create_dir_all(&rec_dir).expect("create rec dir");
    let seed = rec_store::RecordingSeedInput {
        slug: "test-song".to_string(),
        duration_s: 120.0,
        markers: vec![
            song_catalog::Marker {
                time: 0.0,
                scene: 1,
                label: "Intro".to_string(),
            },
            song_catalog::Marker {
                time: 20.0,
                scene: 2,
                label: "Verse".to_string(),
            },
            song_catalog::Marker {
                time: 40.0,
                scene: 3,
                label: "Chorus".to_string(),
            },
            song_catalog::Marker {
                time: 60.0,
                scene: 4,
                label: "Outro".to_string(),
            },
        ],
        loop_range: None,
        max_scenes: Some(4),
        tab_timing: Default::default(),
        explicit_dir: Some(rec_dir.clone()),
    };
    let store = rec_store::RecordingSession::open(seed.clone()).expect("open rec store");
    let mono = vec![0.1f32; 4800];
    let t1 = store.add_take("scene_01", &mono, 0.0).expect("add take 1");
    let t2 = store.add_take("scene_01", &mono, 0.0).expect("add take 2");
    let _ = store.add_take("scene_02", &mono, 0.0).expect("add take 3");

    app.borrow()
        .rec_controller()
        .open_song(OpenSongRecordingRequest {
            seed,
            mix_paths: std::collections::BTreeMap::new(),
            mix_mode: "full".to_string(),
        })
        .expect("open song in rec_controller");

    (rec_dir, t1.id, t2.id)
}

fn collect_buttons_with_label(root: &Widget, target: &str, out: &mut Vec<Button>) {
    if let Some(btn) = root.downcast_ref::<Button>() {
        let matches = btn
            .child()
            .and_then(|c| c.downcast::<Label>().ok())
            .is_some_and(|l| l.text() == target)
            || btn
                .child()
                .and_then(|c| c.downcast::<gtk4::Box>().ok())
                .is_some_and(|bx| {
                    let mut ch = bx.first_child();
                    while let Some(w) = ch {
                        if let Some(l) = w.downcast_ref::<Label>()
                            && l.text() == target
                        {
                            return true;
                        }
                        ch = w.next_sibling();
                    }
                    false
                });
        if matches {
            out.push(btn.clone());
        }
    }
    let mut ch = root.first_child();
    while let Some(w) = ch {
        collect_buttons_with_label(&w, target, out);
        ch = w.next_sibling();
    }
}

pub(in crate::ui) fn pump_gtk() {
    let ctx = glib::MainContext::default();
    while ctx.iteration(false) {}
}

pub(in crate::ui) fn with_test_rec_app(
    f: impl FnOnce(Rc<RefCell<App>>, &std::path::Path) + Send + 'static,
) {
    crate::tab_view::tests::with_gtk_thread(move || {
        let tmp = std::env::temp_dir().join(format!(
            "maple-rec-ui-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).expect("mkdir tmp");
        let _reset = shell::TestUiReset;
        let app = build_test_rec_app(&tmp);
        f(app, &tmp);
        let _ = std::fs::remove_dir_all(&tmp);
    });
}

#[test]
fn test_recording_mode_reentrancy_and_ui_boundary() {
    with_test_rec_app(|app, tmp| {
        let (_rec_dir, t1_id, t2_id) = seed_test_rec_song(&app, tmp);
        app.borrow_mut().core.setup_session.set_auto_switch(true);

        let reentrant_hits = Rc::new(Cell::new(0usize));
        {
            let views = shell::try_ui_shell().expect("shell");
            let rec = &views.recording;

            // Attach synchronous GTK signal handlers that mutably borrow `App` and trigger
            // Recording Mode UI rebuilds whenever visibility / sensitivity / text changes.
            let app_d = app.clone();
            let hits_d = reentrant_hits.clone();
            rec.drawer.connect_visible_notify(move |_| {
                hits_d.set(hits_d.get() + 1);
                let _ = app_d.borrow_mut().rec_play_total_s;
                rebuild_rec_takes(&app_d);
            });

            let app_rb = app.clone();
            let hits_rb = reentrant_hits.clone();
            rec.record_btn.connect_sensitive_notify(move |_| {
                hits_rb.set(hits_rb.get() + 1);
                let _ = app_rb.borrow_mut().rec_play_total_s;
            });

            let app_se = app.clone();
            let hits_se = reentrant_hits.clone();
            rec.start_entry.connect_text_notify(move |_| {
                hits_se.set(hits_se.get() + 1);
                let _ = app_se.borrow_mut().rec_play_total_s;
                sync_rec_slot_entries(&app_se);
            });
        }

        // 1. Toggle Recording Mode open and close with re-entrant signals firing.
        set_rec_open(&app, true);
        pump_gtk();
        assert!(app.borrow().rec_open());
        assert!(
            reentrant_hits.get() > 0,
            "expected synchronous GTK signal re-entry during set_rec_open"
        );

        // 2. Switch Recording Loop selection.
        select_rec_slot(&app, 1);
        pump_gtk();
        assert_eq!(
            app.borrow().rec_controller().snapshot().selected_loop_idx,
            1
        );
        select_rec_slot(&app, 0);
        pump_gtk();
        assert_eq!(
            app.borrow().rec_controller().snapshot().selected_loop_idx,
            0
        );

        // 3. Mark a non-main Take as Main Take via the rendered "Use" button.
        let takes_box = shell::try_ui_shell()
            .expect("shell")
            .recording
            .takes_box
            .clone();
        let initial_main = app
            .borrow()
            .rec_controller()
            .snapshot()
            .takes_summary
            .and_then(|s| s.main_take);
        assert!(initial_main.is_some());
        let expected_new_main = if initial_main.as_deref() == Some(t1_id.as_str()) {
            t2_id.clone()
        } else {
            t1_id.clone()
        };
        let mut use_btns = Vec::new();
        collect_buttons_with_label(takes_box.upcast_ref(), "Use", &mut use_btns);
        assert_eq!(use_btns.len(), 1, "expected 1 Use button for non-main take");
        use_btns[0].emit_clicked();
        pump_gtk();
        let after_main = app
            .borrow()
            .rec_controller()
            .snapshot()
            .takes_summary
            .and_then(|s| s.main_take);
        assert_eq!(after_main.as_deref(), Some(expected_new_main.as_str()));

        // 4. Delete a Take via the inline two-step "Delete" -> "Confirm?" button.
        let mut del_btns = Vec::new();
        collect_buttons_with_label(takes_box.upcast_ref(), "Delete", &mut del_btns);
        assert_eq!(del_btns.len(), 2, "expected 2 Delete buttons before delete");
        del_btns[0].emit_clicked();
        pump_gtk();
        let mut confirm_btns = Vec::new();
        collect_buttons_with_label(takes_box.upcast_ref(), "Confirm?", &mut confirm_btns);
        assert_eq!(confirm_btns.len(), 1, "expected 1 Confirm? button");
        confirm_btns[0].emit_clicked();
        pump_gtk();
        let remaining = app
            .borrow()
            .rec_controller()
            .snapshot()
            .takes_summary
            .map(|s| s.takes.len())
            .unwrap_or(0);
        assert_eq!(remaining, 1, "expected 1 take remaining after deletion");

        // 5. Group and ungroup loops onto a Scene via the drag-and-drop handler path.
        select_rec_slot(&app, 1);
        assert_eq!(app.borrow().core.setup_session.active_scene(), Some(2));
        group_rec_slots(&app, 1, 0);
        pump_gtk();
        assert_eq!(app.borrow().core.setup_session.active_scene(), Some(1));
        let grouped_loops = app.borrow().rec_controller().snapshot().loops;
        assert_eq!(
            grouped_loops[1].target_scene, grouped_loops[0].target_scene,
            "expected loop 1 grouped onto loop 0's scene"
        );
        ungroup_rec_slot(&app, 1);
        pump_gtk();
        assert_eq!(app.borrow().core.setup_session.active_scene(), Some(2));
        let ungrouped_loops = app.borrow().rec_controller().snapshot().loops;
        assert_ne!(
            ungrouped_loops[1].target_scene, ungrouped_loops[0].target_scene,
            "expected loop 1 ungrouped back to its own scene"
        );

        // 6. The picker close signal must already see Recording Mode closed.
        let views = shell::try_ui_shell().unwrap();
        let rec = &views.recording;
        set_rec_scene_picker_open(&app, true);
        assert!(rec.scene_picker_box.get_visible());
        let open_at_picker_close = Rc::new(Cell::new(None));
        rec.scene_picker_box.connect_visible_notify({
            let app = app.clone();
            let observed = open_at_picker_close.clone();
            move |_| observed.set(Some(app.borrow().rec_open()))
        });
        set_rec_open(&app, false);
        assert_eq!(open_at_picker_close.get(), Some(false));
        assert!(!rec.scene_picker_box.get_visible());
        assert!(!rec.drawer.get_visible());
        pump_gtk();
        assert!(!app.borrow().rec_open());
        assert!(!app.borrow().core.setup_session.is_rec_dry_monitor_active());
    });
}

#[test]
fn recording_plain_di_drawer_dispatches_only_dry_and_restore_switches() {
    use crate::instrument_detection::{DetectedInstrument, DetectionState};
    use crate::setup_session::test_support::{activate_preset, dry_library, recording_fixture};

    crate::tab_view::tests::with_gtk_thread(|| {
        let _reset = shell::TestUiReset;
        let fx = recording_fixture("plain_di_drawer");
        let app = build_test_rec_app(&fx.dir);
        app.borrow_mut().core.setup_session.set_auto_switch(true);
        let choose = |index: usize| {
            activate_preset(
                &mut app.borrow_mut().core.setup_session,
                &fx,
                "pneuma",
                fx.presets[index].clone(),
                |_| 1,
            )
        };
        choose(0);
        app.borrow_mut().core.setup_session.select_scene_manual(3);
        let library = || dry_library(&fx);
        let mut emitted = Vec::new();
        let dry = SwitchTarget {
            preset_uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
            local_scene: Some(1),
        };
        set_rec_open_with(&app, true, library, |t| emitted.push(t));
        assert_eq!(emitted.as_slice(), std::slice::from_ref(&dry));
        assert_eq!(app.borrow().core.setup_session.active_scene(), Some(1));

        let detector = app.borrow().core.inst_detect.clone();
        detector.seed_active_for_test(DetectedInstrument::Bass);
        let guitar = choose(2);
        assert_eq!(guitar.midi_switch, None);
        execute_setup_plan(&app, guitar);
        assert!(matches!(
            detector.snapshot().state,
            DetectionState::Active {
                manual_override: true,
                ..
            }
        ));

        apply_rec_dry_monitor_toggle_with(&app, false, library, |t| emitted.push(t));
        apply_rec_dry_monitor_toggle_with(&app, true, library, |t| emitted.push(t));
        set_rec_open_with(&app, false, library, |t| emitted.push(t));
        let wet = SwitchTarget {
            preset_uuid: "u_gtr_1".into(),
            local_scene: Some(1),
        };
        assert_eq!(emitted, [dry.clone(), wet.clone(), dry, wet]);

        app.borrow_mut().rec_explicit_dir = Some(fx.dir.join("rec"));
        set_rec_open_with(&app, true, Default::default, |t| emitted.push(t));
        assert_eq!(
            shell::try_ui_shell().unwrap().recording.status_lbl.text(),
            PLAIN_DRY_MISSING_STATUS
        );
    });
}
