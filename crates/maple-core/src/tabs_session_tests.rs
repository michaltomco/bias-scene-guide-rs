use super::*;
use crate::tab_timing::SyncAnchor;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn tmp_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "maple-tabs-session-{}-{nanos}-{name}",
        std::process::id()
    ))
}

fn mk_part(index: usize, name: &str) -> TabPart {
    TabPart {
        index,
        name: name.to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: 4,
        tuning_midi: vec![43, 38, 33, 28],
        tuning_labels: vec![
            "G".to_string(),
            "D".to_string(),
            "A".to_string(),
            "E".to_string(),
        ],
        measures: Vec::new(),
    }
}

#[test]
fn canonical_part_resolution_order_and_clamping() {
    let parts = vec![
        mk_part(0, "Vocals"),
        mk_part(1, "Lead Guitar"),
        mk_part(2, "Bass Guitar"),
    ];
    // preset_pref > default_part > bass heuristic > 0
    assert_eq!(resolve_preferred_part_idx(&parts, Some(0), Some(1)), 0);
    assert_eq!(resolve_preferred_part_idx(&parts, None, Some(1)), 1);
    assert_eq!(resolve_preferred_part_idx(&parts, None, None), 2);
    // Out-of-range clamps cleanly.
    assert_eq!(resolve_preferred_part_idx(&parts, Some(99), None), 2);
    assert_eq!(resolve_preferred_part_idx(&parts, None, Some(99)), 2);
    // No bass part falls back to index 0.
    let no_bass = vec![mk_part(0, "Keys"), mk_part(1, "Drums")];
    assert_eq!(resolve_preferred_part_idx(&no_bass, None, None), 0);
    assert_eq!(resolve_preferred_part_idx(&[], Some(3), Some(2)), 0);
}

#[test]
fn load_plan_caching_negative_cache_and_mtime_invalidation() {
    let tab_path = std::env::temp_dir().join("maple_tabs_a.gp");
    let k1 = TabsScoreKey {
        song_slug: "s1".to_string(),
        path: tab_path.clone(),
        mtime_secs: Some(10),
    };
    let k2 = TabsScoreKey {
        song_slug: "s1".to_string(),
        path: tab_path,
        mtime_secs: Some(11),
    };
    assert_eq!(
        plan_song_tabs_load(false, false, None, &k1),
        TabsLoadAction::ParseFile
    );
    assert_eq!(
        plan_song_tabs_load(false, true, Some(&k1), &k1),
        TabsLoadAction::RecomputeSlots
    );
    assert_eq!(
        plan_song_tabs_load(false, false, Some(&k1), &k1),
        TabsLoadAction::Skip
    );
    assert_eq!(
        plan_song_tabs_load(true, true, Some(&k1), &k1),
        TabsLoadAction::ParseFile
    );
    assert_eq!(
        plan_song_tabs_load(false, false, Some(&k1), &k2),
        TabsLoadAction::ParseFile
    );

    let gp_path = tmp_path("mini.gp");
    write_minimal_gp_fixture(&gp_path);
    let mut sess = TabsSession::new();
    assert!(sess.record_window_slice(0.0, 4.0).is_none());
    let mut cfg = TabsCfg {
        file: "mini.gp".to_string(),
        default_part: None,
        offset: 0.0,
        unroll_repeats: false,
        sync_anchors: Vec::new(),
        songsterr_url: String::new(),
    };
    let p1 = sess.load_for_song(
        TabsLoadRequest {
            song_slug: "mini",
            tab_path: Some(gp_path.clone()),
            mtime_secs: Some(100),
            tabs_cfg: &cfg,
            preset_part_pref: None,
            force_reload: false,
            duration_s: 10.0,
        },
        true,
    );
    assert!(p1.refresh_play_canvas_data);
    assert!(p1.refresh_metronome_beats);
    assert!(p1.sync_loop_bounds_to_playback);
    // Bass heuristic picked index 1.
    assert_eq!(sess.part_idx(), 1);
    assert!(sess.cached_beat_grid().is_some());

    // Same key with no config change hits cached BeatGrid without full data refresh.
    let p2 = sess.load_for_song(
        TabsLoadRequest {
            song_slug: "mini",
            tab_path: Some(gp_path.clone()),
            mtime_secs: Some(100),
            tabs_cfg: &cfg,
            preset_part_pref: None,
            force_reload: false,
            duration_s: 10.0,
        },
        true,
    );
    assert!(!p2.refresh_play_canvas_data);
    assert!(p2.refresh_play_canvas_pos);

    // Sync Anchor shift invalidates cache and refreshes grid + sync plan.
    let orig_start = sess.cached_beat_grid().unwrap().steps[0].start_s;
    cfg.sync_anchors.push(SyncAnchor {
        bar: 1,
        pass: 1,
        time: 1.5,
    });
    let p3 = sess.recompute_timings(&cfg, 10.0, true);
    assert!(p3.refresh_play_canvas_data);
    assert!(p3.refresh_record_canvas);
    assert!(p3.refresh_metronome_beats);
    assert!(p3.sync_loop_bounds_to_playback);
    let shifted_start = sess.timing().slots()[0].start_time;
    assert!((shifted_start - 1.5).abs() < 1e-4);
    assert!((shifted_start - orig_start).abs() > 0.5);

    let slice = sess
        .record_window_slice(1.5, 5.5)
        .expect("expected recording window slice");
    assert!(!slice.timing.slots().is_empty());
    assert!((slice.timing.slots()[0].start_time - 1.5).abs() < 1e-4);
    assert_eq!(slice.part.index, sess.part_idx());
    assert!(sess.record_window_slice(100.0, 104.0).is_none());

    // Missing file caches negative result and clears score.
    let missing = tmp_path("does-not-exist.gp");
    let p4 = sess.load_for_song(
        TabsLoadRequest {
            song_slug: "miss",
            tab_path: Some(missing.clone()),
            mtime_secs: None,
            tabs_cfg: &cfg,
            preset_part_pref: None,
            force_reload: false,
            duration_s: 10.0,
        },
        true,
    );
    assert!(!sess.has_score());
    assert!(p4.refresh_status);
    assert!(sess.status_message().unwrap_or("").contains("Missing"));
    let p5 = sess.load_for_song(
        TabsLoadRequest {
            song_slug: "miss",
            tab_path: Some(missing),
            mtime_secs: None,
            tabs_cfg: &cfg,
            preset_part_pref: None,
            force_reload: false,
            duration_s: 10.0,
        },
        true,
    );
    assert_eq!(p5, TabsUpdatePlan::default());

    let _ = fs::remove_file(&gp_path);
}

#[test]
fn load_empty_for_song_creates_loopable_synthetic_score_and_replaces_with_real_gp() {
    let mut sess = TabsSession::new();
    let cfg = TabsCfg::default();
    let plan = sess.load_empty_for_song(
        "no-tab-song",
        "No Tab Song",
        16.0,
        120.0,
        "bass",
        &cfg,
        true,
        false,
    );
    assert!(plan.refresh_play_canvas_data);
    assert!(sess.has_score());
    assert!(!sess.has_real_score());
    assert_eq!(sess.score().unwrap().parts.len(), 1);
    assert_eq!(sess.score().unwrap().parts[0].string_count, 4);
    assert_eq!(sess.score().unwrap().bar_count, 8);
    assert!(!sess.timing().slots().is_empty());

    let _ = sess.toggle_loop_pick();
    let beat = BeatPick {
        bar_number: 2,
        pass_num: 1,
        beat: 1,
        beats_in_bar: 4,
        start_t: 2.0,
        end_t: 2.5,
    };
    let (_, range) = sess.pick_beat(beat);
    assert!(range.is_none());
    let (_, range2) = sess.pick_beat(BeatPick {
        bar_number: 3,
        pass_num: 1,
        beat: 4,
        beats_in_bar: 4,
        start_t: 5.5,
        end_t: 6.0,
    });
    assert_eq!(range2, Some((2.0, 6.0)));

    let gp_path = tmp_path("replace_empty.gp");
    write_minimal_gp_fixture(&gp_path);
    let _ = sess.load_for_song(
        TabsLoadRequest {
            song_slug: "no-tab-song",
            tab_path: Some(gp_path.clone()),
            mtime_secs: Some(1),
            tabs_cfg: &cfg,
            preset_part_pref: None,
            force_reload: false,
            duration_s: 16.0,
        },
        true,
    );
    assert!(sess.has_score());
    assert!(sess.has_real_score());
    let _ = fs::remove_file(&gp_path);
}

#[test]
fn tab_loop_pick_state_machine_normalizes_reverse_and_same_beat_picks() {
    let mut sess = TabsSession::new();
    assert_eq!(sess.loop_pick(), TabLoopPick::Idle);
    let ui_idle = sess.loop_pick_ui_state(false);
    assert_eq!(ui_idle.label, "Pick Loop");
    assert!(!ui_idle.pick_mode);

    let _ = sess.toggle_loop_pick();
    assert_eq!(sess.loop_pick(), TabLoopPick::PickStart);
    assert!(sess.loop_pick_ui_state(false).pick_mode);

    let beat_a = BeatPick {
        bar_number: 4,
        pass_num: 1,
        beat: 3,
        beats_in_bar: 4,
        start_t: 10.0,
        end_t: 10.5,
    };
    let beat_b = BeatPick {
        bar_number: 2,
        pass_num: 1,
        beat: 1,
        beats_in_bar: 4,
        start_t: 4.0,
        end_t: 4.5,
    };
    let (_, r1) = sess.pick_beat(beat_a);
    assert!(r1.is_none());
    assert_eq!(
        sess.loop_pick_ui_state(false).pending_range,
        Some((10.0, 10.5))
    );

    // Clicking an earlier beat normalizes (lo, hi).
    let (_, r2) = sess.pick_beat(beat_b);
    assert_eq!(r2, Some((4.0, 10.5)));
    assert_eq!(sess.loop_pick(), TabLoopPick::Idle);

    // Cancel returns to Idle cleanly.
    let _ = sess.toggle_loop_pick();
    assert!(sess.cancel_loop_pick().refresh_tab_loop_widgets);
    assert_eq!(sess.loop_pick(), TabLoopPick::Idle);
}

#[test]
fn record_playhead_mapping_and_pll_smoothing_converge_and_snap() {
    assert!((map_record_playhead(12.0, 0.5, 2.0) - 12.0).abs() < 1e-9);
    assert!((map_record_playhead(12.0, 3.5, 2.0) - 13.5).abs() < 1e-9);

    let mut pll = TabPlayheadSmoother::default();
    pll.snap(10.0, 1.0);
    // First frame primes frame clock with dt = 0.
    let p0 = pll.step(1_000_000, 10.01, 1.0);
    assert!((p0 - 10.0).abs() < 1e-6);
    // Error beyond snap threshold snaps immediately.
    let ps = pll.step(1_016_000, 11.0, 1.0);
    assert!((ps - 11.0).abs() < 1e-6);
    // Small error slews smoothly toward target.
    let p1 = pll.step(1_032_000, 11.08, 1.0);
    assert!(p1 > 11.0 && p1 < 11.08);

    assert!((clamp_playhead_pos(25.0, 60.0, Some((10.0, 20.0)), false) - 19.995).abs() < 1e-6);
    assert!((clamp_playhead_pos(5.0, 60.0, Some((10.0, 20.0)), true) - 5.0).abs() < 1e-6);
}

#[test]
fn tabs_session_retune_play_cache_transpose_and_record_slice_uses_zero_transpose() {
    use crate::gp_parser::{RetuneNoteStatus, TabBeat, TabMeasure, TabNote};
    let mut sess = TabsSession::new();
    let part = TabPart {
        index: 0,
        name: "Bass".to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: 4,
        tuning_midi: vec![43, 38, 33, 28],
        tuning_labels: vec!["G", "D", "A", "E"]
            .into_iter()
            .map(String::from)
            .collect(),
        measures: vec![TabMeasure {
            index: 0,
            bar_number: 1,
            time_num: 4,
            time_den: 4,
            tempo_bpm: 120.0,
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats: vec![TabBeat {
                start_frac: 0.0,
                dur_quarters: 1.0,
                rest: false,
                notes: vec![TabNote {
                    string: 3,
                    fret: Some(0),
                    midi: Some(28),
                    label: String::new(),
                    tied: false,
                    dead: false,
                    ghost: false,
                    hopo: String::new(),
                    slide: false,
                    vibrato: false,
                    bend: false,
                    palm_mute: false,
                    retune_status: RetuneNoteStatus::Normal,
                }],
                palm_mute: false,
                text: String::new(),
            }],
        }],
    };
    // Setting global instrument tuning before any score loads is valid and returns default plan.
    let pre_plan = sess.set_instrument_tuning(Some(PartRetuneCfg {
        tuning_midi: vec![43, 38, 33, 26],
        fold_octaves: false,
    }));
    assert_eq!(pre_plan, TabsUpdatePlan::default());
    assert_eq!(
        sess.instrument_tuning().map(|c| c.tuning_midi.as_slice()),
        Some(&[43, 38, 33, 26][..])
    );

    let score = TabScore {
        title: "Retune".to_string(),
        artist: "Test".to_string(),
        parts: vec![part],
        bar_count: 1,
        source_path: String::new(),
    };
    // Loading a real score automatically retunes to the active global instrument tuning.
    sess.score = Some(score);
    sess.is_synthetic = false;
    sess.timing = TabTimingMap::raw(sess.score.as_ref().unwrap());
    sess.part_idx = 0;
    sess.refresh_play_retune_cache();

    assert!(sess.is_retune_active());
    assert_eq!(
        sess.original_fretted_tuning_midi(),
        Some(&[43, 38, 33, 28][..])
    );
    assert_eq!(sess.effective_tuning_midi(), Some(&[43, 38, 33, 26][..]));
    // E1 (28) on Drop D (26) -> fret 2.
    assert_eq!(
        sess.active_part().unwrap().measures[0].beats[0].notes[0].fret,
        Some(2)
    );
    let ptr_before = Rc::as_ptr(&sess.active_part_rc().unwrap());

    // Setting identical instrument tuning is a no-op and preserves cache.
    assert_eq!(
        sess.set_instrument_tuning(Some(PartRetuneCfg {
            tuning_midi: vec![43, 38, 33, 26],
            fold_octaves: false,
        })),
        TabsUpdatePlan::default()
    );
    assert_eq!(Rc::as_ptr(&sess.active_part_rc().unwrap()), ptr_before);

    // Transpose -2 re-solves Play mode (E1 - 2 = D1 -> fret 0), while Record slice stays at transpose 0 (fret 2).
    let tplan = sess.set_transpose(-2);
    assert!(tplan.refresh_play_canvas_data);
    assert_eq!(
        sess.active_part().unwrap().measures[0].beats[0].notes[0].fret,
        Some(0)
    );
    let rec_slice = sess.record_window_slice(0.0, 4.0).expect("record slice");
    assert_eq!(rec_slice.part.measures[0].beats[0].notes[0].fret, Some(2));

    // Matching original .gp tuning yields active_retune_cfg() == None even with fold_octaves=true.
    let rplan = sess.set_instrument_tuning(Some(PartRetuneCfg {
        tuning_midi: vec![43, 38, 33, 28],
        fold_octaves: true,
    }));
    assert!(rplan.refresh_play_canvas_data);
    assert!(rplan.refresh_record_canvas);
    assert!(!sess.is_retune_active());
    assert_eq!(sess.effective_tuning_midi(), Some(&[43, 38, 33, 28][..]));
    assert_eq!(
        sess.active_part().unwrap().measures[0].beats[0].notes[0].fret,
        Some(0)
    );

    // Persists across clear() and does not activate on synthetic scores.
    let _ = sess.set_instrument_tuning(Some(PartRetuneCfg {
        tuning_midi: vec![43, 38, 33, 26],
        fold_octaves: false,
    }));
    let _ = sess.clear(None, None);
    assert_eq!(
        sess.instrument_tuning().map(|c| c.tuning_midi.as_slice()),
        Some(&[43, 38, 33, 26][..])
    );
    let _ = sess.load_empty_for_song(
        "empty",
        "Empty",
        10.0,
        120.0,
        "bass",
        &TabsCfg {
            file: String::new(),
            offset: 0.0,
            unroll_repeats: false,
            default_part: None,
            sync_anchors: Vec::new(),
            songsterr_url: String::new(),
        },
        false,
        true,
    );
    assert_eq!(sess.original_fretted_tuning_midi(), None);
    assert_eq!(sess.active_retune_cfg(), None);
}

#[test]
fn resolves_preferred_part_for_detected_instrument_respecting_preset_override() {
    let mk_part = |index: usize, name: &str, tuning: &[i32]| TabPart {
        index,
        name: name.to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: tuning.len(),
        tuning_midi: tuning.to_vec(),
        tuning_labels: Vec::new(),
        measures: Vec::new(),
    };
    let parts = vec![
        mk_part(0, "Lead Guitar", &[64, 59, 55, 50, 45, 38]),
        mk_part(1, "Bass", &[43, 38, 33, 28]),
    ];
    assert_eq!(
        resolve_preferred_part_idx_for_instrument(&parts, None, "bass", Some(0)),
        1
    );
    assert_eq!(
        resolve_preferred_part_idx_for_instrument(&parts, None, "guitar", Some(1)),
        0
    );
    // Per-Preset preferred Part always wins.
    assert_eq!(
        resolve_preferred_part_idx_for_instrument(&parts, Some(1), "guitar", Some(0)),
        1
    );
}

#[test]
fn part_role_distinguishes_ukulele_from_bass_using_tab_sync_classifier() {
    let mk_part = |index: usize, name: &str, tuning: &[i32]| TabPart {
        index,
        name: name.to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: tuning.len(),
        tuning_midi: tuning.to_vec(),
        tuning_labels: Vec::new(),
        measures: Vec::new(),
    };
    let parts = vec![
        mk_part(0, "Ukulele", &[67, 60, 64, 69]),
        mk_part(1, "4-string", &[43, 38, 33, 28]),
    ];
    assert_eq!(
        resolve_preferred_part_idx_for_instrument(&parts, None, "bass", Some(0)),
        1,
        "4-string high-tuned Ukulele must not be classified as Bass"
    );
    assert!((snap_tab_offset_for_slot(1.0, 10.2, 10.0, 12.0) - 1.2).abs() < 1e-6);
    assert!((snap_tab_offset_for_slot(599.0, 15.0, 10.0, 12.0) - 600.0).abs() < 1e-6);

    // Percussion "Bass Drum" must never match as Bass.
    let mut bass_drum = mk_part(0, "Bass Drum", &[]);
    bass_drum.is_percussion = true;
    bass_drum.is_fretted = false;
    let drum_and_bass = vec![bass_drum, mk_part(1, "4-string", &[43, 38, 33, 28])];
    assert_eq!(
        resolve_preferred_part_idx_for_instrument(&drum_and_bass, None, "bass", Some(0)),
        1,
        "percussion 'Bass Drum' must never be selected as Bass"
    );
}
