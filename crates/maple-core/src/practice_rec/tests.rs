use super::*;
use crate::audio_io::{CHUNK_FRAMES, FakeAudioIo};
use crate::click_audio::MetronomeSound;

fn mk_temp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "maple-practice-rec-test-{}-{}",
        name,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn burst_stereo(frames: usize, value: f32) -> Vec<f32> {
    vec![value; frames * CHANNELS]
}

fn loop_config(slug: &str, start_s: f64, end_s: f64) -> CaptureConfig {
    CaptureConfig {
        song_slug: slug.to_string(),
        song_duration_s: 120.0,
        scope: PracticeScope::Loop {
            start_s,
            end_s,
            label: "Verse".to_string(),
        },
        playhead_s: start_s,
        locked: LockedPlaybackSettings::default(),
        mix_mode: "no_bass".to_string(),
        latency_offset_ms: 0,
        beat_times_song_s: vec![start_s, start_s + 0.5, start_s + 1.0, start_s + 1.5],
        count_in: None,
        metronome_enabled: false,
    }
}

#[test]
fn mixer_equal_power_crossfade_solo_mute_and_soft_clamp() {
    let mut m = MixerParams::default();
    assert_eq!(m.ab_balance, 50);
    assert_eq!(m.solo_mode, SoloMode::Both);

    let (mg, rg) = m.effective_gains();
    let expected_mid = std::f32::consts::FRAC_1_SQRT_2;
    assert!((mg - expected_mid).abs() < 1e-4);
    assert!((rg - expected_mid).abs() < 1e-4);
    assert!((mg * mg + rg * rg - 1.0).abs() < 1e-4);

    m.set_solo_mode(SoloMode::Mix);
    assert_eq!(m.effective_gains(), (1.0, 0.0));
    m.set_solo_mode(SoloMode::Rec);
    assert_eq!(m.effective_gains(), (0.0, 1.0));

    // Dragging slider clears solo back to Both.
    m.set_ab_balance(25);
    assert_eq!(m.solo_mode, SoloMode::Both);
    assert_eq!(m.ab_balance, 25);
    let (mg25, rg25) = m.effective_gains();
    assert!((mg25 * mg25 + rg25 * rg25 - 1.0).abs() < 1e-4);
    assert!(mg25 > rg25);

    // Mute Rec independently zeroes rec gain without moving slider.
    m.set_mute_rec(true);
    let (mg_m, rg_m) = m.effective_gains();
    assert!((mg_m - mg25).abs() < 1e-6);
    assert_eq!(rg_m, 0.0);
    assert_eq!(m.ab_balance, 25);

    // Master volume scales both gains; master mute zeroes both.
    m.set_mute_rec(false);
    m.master_volume = 0.5;
    let (mg_v, rg_v) = m.effective_gains();
    assert!((mg_v - mg25 * 0.5).abs() < 1e-6);
    assert!((rg_v - rg25 * 0.5).abs() < 1e-6);
    m.master_muted = true;
    assert_eq!(m.effective_gains(), (0.0, 0.0));

    // Soft-clamp caps mixed output to [-0.98, 0.98].
    let (ol, or) = mix_frame_pair(1.0, -1.0, 1.0, -1.0, &MixerParams::default());
    assert_eq!(ol, SOFT_CLAMP_LIMIT);
    assert_eq!(or, -SOFT_CLAMP_LIMIT);
}

#[test]
fn storage_uses_ram_up_to_60s_and_raii_temp_file_above_60s_plus_sweep() {
    let dir = mk_temp_dir("storage");

    // <= 60 s uses RAM (no temp file).
    let short_audio = PassAudio::from_stereo_f32_in_dir(&vec![0.25f32; 200], &dir).unwrap();
    assert_eq!(short_audio.storage_kind(), PassStorageKind::Ram);
    assert!(short_audio.temp_path().is_none());
    let mut read_buf = Vec::new();
    assert_eq!(
        short_audio.read_frames_f32(10, 5, &mut read_buf).unwrap(),
        5
    );
    assert_eq!(read_buf.len(), 10);

    // > 60 s (61 s = 2,928,000 frames) uses RAII temp PCM file and deletes on drop.
    let long_frames = (61 * SAMPLE_RATE) as usize;
    let long_pcm = vec![0.125f32; long_frames * CHANNELS];
    let temp_path = {
        let long_audio = PassAudio::from_stereo_f32_in_dir(&long_pcm, &dir).unwrap();
        assert_eq!(long_audio.storage_kind(), PassStorageKind::TempFile);
        let p = long_audio.temp_path().unwrap().to_path_buf();
        assert!(p.exists());
        let mut slice = Vec::new();
        assert_eq!(
            long_audio
                .read_frames_f32(long_frames - 4, 4, &mut slice)
                .unwrap(),
            4
        );
        assert!((slice[0] - 0.125).abs() < 1e-3);
        p
    };
    assert!(
        !temp_path.exists(),
        "temp pass file must be deleted on Drop"
    );

    // Startup stale sweep removes orphaned maple-practice-pass-*.pcm files only.
    assert_eq!(TEMP_FILE_PREFIX, "maple-practice-pass-");
    let stale = dir.join(format!("{TEMP_FILE_PREFIX}999-1.pcm"));
    let keep = dir.join("other-file.pcm");
    fs::write(&stale, b"stale").unwrap();
    fs::write(&keep, b"keep").unwrap();
    assert_eq!(sweep_stale_temp_files(&dir), 1);
    assert!(!stale.exists());
    assert!(keep.exists());

    let _ = fs::remove_dir_all(&dir);
}

fn mk_session_deps(
    mix_mode: &str,
    backing_pcm: Vec<f32>,
) -> (FakeAudioIo, FakeBackingTracks, AudioMixSettings) {
    let fake_io = FakeAudioIo::ready_bias();
    let factory = FakeBackingTracks::new();
    factory.insert_mix(mix_mode, backing_pcm);
    let settings = AudioMixSettings::new(1.0, 0.0, false);
    (fake_io, factory, settings)
}

#[test]
fn rolling_3_pass_eviction_and_song_switch_clear() {
    let dir = mk_temp_dir("rolling");
    let (fake_io, factory, settings) =
        mk_session_deps("no_bass", burst_stereo(SAMPLE_RATE as usize * 12, 0.2));
    let mut session = PracticeSession::with_temp_dir(dir.clone());
    let cfg = loop_config("song-a", 10.0, 12.0); // 2 s loop = 96_000 frames
    session
        .start_capture(cfg, &factory.backing_tracks(), &fake_io, &settings)
        .unwrap();
    assert!(session.speed_lock_active());
    assert_eq!(session.locked_speed(), Some(1.0));

    let pass_frames = 2 * SAMPLE_RATE as usize;
    for i in 1..=4 {
        let pcm = burst_stereo(pass_frames, 0.1 * i as f32);
        let evs = session.process_wet_event(WetEvent::Frames(Arc::from(pcm)), &settings);
        assert!(
            evs.iter()
                .any(|e| matches!(e, PracticeEvent::PassCompleted { .. }))
        );
    }

    // Only latest 3 passes retained, relabeled Pass 1..Pass 3, monotonic IDs 2, 3, 4.
    assert_eq!(session.store().len(), 3);
    let ids: Vec<u64> = session.store().passes().iter().map(|p| p.id).collect();
    let labels: Vec<&str> = session
        .store()
        .passes()
        .iter()
        .map(|p| p.label.as_str())
        .collect();
    assert_eq!(ids, vec![2, 3, 4]);
    assert_eq!(labels, vec!["Pass 1", "Pass 2", "Pass 3"]);
    assert_eq!(session.store().selected_id(), Some(4));

    // Song switch stops capture and clears ephemeral passes.
    session.on_song_switch("song-b");
    assert!(!session.speed_lock_active());
    assert!(session.store().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn loop_partial_pass_salvaged_only_in_pass_1_and_discarded_after_full_pass() {
    let dir = mk_temp_dir("salvage");
    let (fake_io, factory, settings) =
        mk_session_deps("no_bass", burst_stereo(SAMPLE_RATE as usize * 4, 0.2));
    let tracks = factory.backing_tracks();
    let mut session = PracticeSession::with_temp_dir(dir.clone());

    // Case 1: Stop during Pass 1 with 1.2 s (>= 1.0 s) -> salvaged.
    session
        .start_capture(loop_config("s", 0.0, 2.0), &tracks, &fake_io, &settings)
        .unwrap();
    session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo(
            (1.2 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))),
        &settings,
    );
    session.stop_capture();
    assert_eq!(session.store().len(), 1);
    assert!(session.store().passes()[0].duration_s >= 1.19);

    // Case 2: 1 full pass + 1.2 s partial wrap -> partial discarded.
    session.clear_passes();
    session
        .start_capture(loop_config("s", 0.0, 2.0), &tracks, &fake_io, &settings)
        .unwrap();
    session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo(
            (3.2 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))),
        &settings,
    );
    session.stop_capture();
    assert_eq!(session.store().len(), 1);
    assert!((session.store().passes()[0].duration_s - 2.0).abs() < 0.01);

    // Case 3: Stop during Pass 1 with 0.5 s (< 1.0 s) -> discarded.
    session.clear_passes();
    session
        .start_capture(loop_config("s", 0.0, 2.0), &tracks, &fake_io, &settings)
        .unwrap();
    session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo(
            (0.5 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))),
        &settings,
    );
    session.stop_capture();
    assert!(session.store().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn full_song_scope_resets_near_end_and_stops_at_end_or_user_stop() {
    assert_eq!(resolve_full_song_start_s(119.5, 120.0), 0.0);
    assert_eq!(resolve_full_song_start_s(42.0, 120.0), 42.0);
    assert_eq!(resolve_full_song_start_s(-3.0, 120.0), 0.0);

    let dir = mk_temp_dir("fullsong");
    let (fake_io, factory, settings) =
        mk_session_deps("full", burst_stereo(SAMPLE_RATE as usize * 12, 0.3));
    let mut session = PracticeSession::with_temp_dir(dir.clone());
    let cfg = CaptureConfig {
        song_slug: "full".to_string(),
        song_duration_s: 10.0,
        scope: PracticeScope::FullSong {
            start_s: 0.0,
            end_s: 10.0,
        },
        playhead_s: 7.0,
        locked: LockedPlaybackSettings::default(),
        mix_mode: "full".to_string(),
        latency_offset_ms: 0,
        beat_times_song_s: vec![7.0, 8.0, 9.0],
        count_in: None,
        metronome_enabled: false,
    };
    session
        .start_capture(cfg, &factory.backing_tracks(), &fake_io, &settings)
        .unwrap();
    let evs = session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo(
            (3.0 * SAMPLE_RATE as f64) as usize,
            0.3,
        ))),
        &settings,
    );
    assert!(evs.iter().any(|e| matches!(
        e,
        PracticeEvent::CaptureStopped {
            reason: CaptureStopReason::SongEnded,
            ..
        }
    )));
    assert_eq!(session.store().len(), 1);
    assert_eq!(
        session.store().passes()[0].scope,
        PracticeScope::FullSong {
            start_s: 7.0,
            end_s: 10.0,
        }
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mid_capture_bias_disconnect_salvages_without_dry_fallback_and_rearms() {
    let dir = mk_temp_dir("bias-drop");
    let (fake_io, factory, settings) =
        mk_session_deps("no_bass", burst_stereo(SAMPLE_RATE as usize * 4, 0.2));
    let mut session = PracticeSession::with_temp_dir(dir.clone());
    session
        .start_capture(
            loop_config("s", 0.0, 2.0),
            &factory.backing_tracks(),
            &fake_io,
            &settings,
        )
        .unwrap();

    // Complete Pass 1 and record 1.2 s of Pass 2 before disconnect.
    session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo(
            (3.2 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))),
        &settings,
    );
    let drop_evs =
        session.process_wet_event(WetEvent::PortLost("BIAS exited".to_string()), &settings);
    assert_eq!(session.bias_banner(), Some(BIAS_UNAVAILABLE_BANNER));
    assert!(!session.speed_lock_active());
    assert_eq!(session.store().len(), 1);
    assert!(drop_evs.iter().any(|e| matches!(
        e,
        PracticeEvent::BiasStatusBanner { message: Some(m) } if m == BIAS_UNAVAILABLE_BANNER
    )));

    // Reconnect clears banner and returns to Idle.
    let rec_evs = session.process_wet_event(
        WetEvent::StatusChanged(BiasPortStatus::Ready {
            out_1: "BIAS FX 2_x64:out_1".to_string(),
            out_2: "BIAS FX 2_x64:out_2".to_string(),
        }),
        &settings,
    );
    assert_eq!(session.state(), &EngineState::Idle);
    assert_eq!(session.bias_banner(), None);
    assert!(
        rec_evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::BiasStatusBanner { message: None }))
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn count_in_emits_clock_ticks_without_capturing_pre_roll() {
    let dir = mk_temp_dir("countin");
    let (fake_io, factory, settings) =
        mk_session_deps("no_bass", burst_stereo(SAMPLE_RATE as usize * 8, 0.25));
    let mut session = PracticeSession::with_temp_dir(dir.clone());
    let mut cfg = loop_config("s", 5.0, 7.0);
    // 120 BPM, 2 beats = 1.0 s Silent Count-In
    let plan = crate::count_in::BeatSource::common_time(120.0).plan(5.0, 5.0, true, 1.0, Some(2));
    cfg.count_in = Some(plan);

    let start_evs = session
        .start_capture(cfg, &factory.backing_tracks(), &fake_io, &settings)
        .unwrap();
    assert!(matches!(
        session.state(),
        EngineState::CountIn { silent: true, .. }
    ));
    assert!(start_evs.iter().any(|e| matches!(
        e,
        PracticeEvent::CountInTick {
            beat_index: 0,
            total_beats: 2,
            silent: true,
            ..
        }
    )));

    // Feed 1 s count-in + 2 s loop = 3 s total; captured pass must be exactly 2 s.
    let evs = session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo((3 * SAMPLE_RATE) as usize, 0.25))),
        &settings,
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, PracticeEvent::CountInComplete))
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, PracticeEvent::SceneCue { .. }))
    );
    assert_eq!(session.store().len(), 1);
    assert!((session.store().passes()[0].duration_s - 2.0).abs() < 0.001);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn session_near_zero_count_in_fallback_and_preroll_loop_wrap_drive_fake_adapters() {
    let dir = mk_temp_dir("session-ci-fallback");
    let ci_frames = SAMPLE_RATE as usize / 2; // 0.5 s
    let loop_frames = SAMPLE_RATE as usize; // 1.0 s

    // 1. Loop start_s (0.25 s) < count-in (0.5 s) -> automatic Silent Count-In fallback from planner.
    let (fake_io, factory, settings) =
        mk_session_deps("no_bass", burst_stereo(SAMPLE_RATE as usize * 2, 0.5));
    let mut session = PracticeSession::with_temp_dir(dir.clone());
    let mut cfg = loop_config("near-zero-session", 0.25, 1.25);
    // 6/8 at 120 BPM with 2-beat override = 0.5 s count-in
    let six_eight = crate::count_in::BeatSource::Constant {
        bpm: 120.0,
        numerator: 6,
        denominator: 8,
    };
    let fallback_plan = six_eight.plan(0.25, 0.25, false, 1.0, Some(2));
    assert_eq!(fallback_plan.mode, CountInMode::Silent);
    assert!(fallback_plan.auto_fallback_silent);
    assert_eq!(fallback_plan.total_frames, ci_frames);
    cfg.count_in = Some(fallback_plan);

    let start_evs = session
        .start_capture(cfg, &factory.backing_tracks(), &fake_io, &settings)
        .unwrap();
    assert!(matches!(
        session.state(),
        EngineState::CountIn { silent: true, .. }
    ));
    assert!(start_evs.iter().any(|e| matches!(
        e,
        PracticeEvent::CountInTick {
            beat_index: 0,
            total_beats: 2,
            silent: true,
            ..
        }
    )));
    let open_spec = &factory.open_history()[0];
    assert!((open_spec.start_s.unwrap_or(0.0) - 0.25).abs() < 1e-6);
    assert!((open_spec.duration_s.unwrap_or(0.0) - 1.0).abs() < 1e-6);

    session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo(ci_frames + 32, 0.1))),
        &settings,
    );
    let played = fake_io.playback_frames();
    assert!(played[..ci_frames * CHANNELS].iter().all(|&s| s == 0.0));
    assert!(
        played[ci_frames * CHANNELS..]
            .iter()
            .all(|&s| (s - 0.5).abs() < 1e-5)
    );
    session.stop_capture();

    // 2. Non-silent pre-roll (start_s = 4.0 >= 0.5) opens at 3.5 s and wraps back to 4.0 s.
    let mut preroll_pcm = vec![0.0f32; (3.5 * SAMPLE_RATE as f64).round() as usize * CHANNELS];
    preroll_pcm.extend(burst_stereo(ci_frames, 0.2));
    preroll_pcm.extend(burst_stereo(loop_frames, 0.6));
    let (fake_io2, factory2, settings2) = mk_session_deps("no_bass", preroll_pcm);
    let mut cfg2 = loop_config("preroll-session", 4.0, 5.0);
    cfg2.count_in = Some(six_eight.plan(4.0, 4.0, false, 1.0, Some(2)));

    session
        .start_capture(cfg2, &factory2.backing_tracks(), &fake_io2, &settings2)
        .unwrap();
    let h = factory2.open_history();
    assert!((h[0].start_s.unwrap_or(0.0) - 3.5).abs() < 1e-6);
    assert!((h[0].duration_s.unwrap_or(0.0) - 1.5).abs() < 1e-6);

    let wrap_frames = 16usize;
    session.process_wet_event(
        WetEvent::Frames(Arc::from(burst_stereo(
            ci_frames + loop_frames + wrap_frames,
            0.1,
        ))),
        &settings2,
    );
    let played2 = fake_io2.playback_frames();
    assert!(
        played2[..ci_frames * CHANNELS]
            .iter()
            .all(|&s| (s - 0.2).abs() < 1e-5)
    );
    assert!(
        played2[ci_frames * CHANNELS..(ci_frames + loop_frames) * CHANNELS]
            .iter()
            .all(|&s| (s - 0.6).abs() < 1e-5)
    );
    assert!(
        played2[(ci_frames + loop_frames) * CHANNELS..]
            .iter()
            .all(|&s| (s - 0.6).abs() < 1e-5)
    );
    let h2 = factory2.open_history();
    assert_eq!(h2.len(), 2);
    assert!((h2[1].start_s.unwrap_or(0.0) - 4.0).abs() < 1e-6);
    session.stop_capture();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn end_to_end_fake_audio_io_capture_review_and_live_mix_hot_swap() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let frames = SAMPLE_RATE as usize * 14; // covers 10..12s loop
    factory.insert_mix("no_bass", burst_stereo(frames, 0.4));
    factory.insert_mix("full", burst_stereo(frames, 0.8));

    let settings = Arc::new(AudioMixSettings::new(1.0, 60.0, false));
    let mut engine =
        PracticeRecEngine::new(hub, fake_io.clone(), factory.backing_tracks(), settings);
    let mut cfg = loop_config("demo", 10.0, 12.0);
    cfg.locked = LockedPlaybackSettings::clamped(0.75, -2);
    engine.start_capture(cfg).unwrap();
    assert_eq!(engine.locked_speed(), Some(0.75));

    let wall_frames = ((2.0 / 0.75) * SAMPLE_RATE as f64).round() as usize;
    fake_io.push_frames(burst_stereo(wall_frames, 0.2));
    for _ in 0..100 {
        if engine.snapshot().has_passes() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(engine.snapshot().passes.len(), 1);
    engine.stop_capture();

    // Start review on the worker thread with Solo Mix and verify output matches no_bass (0.4).
    let review_offset = fake_io.playback_frames().len();
    engine.set_solo_mode(SoloMode::Mix);
    engine.start_review("no_bass").unwrap();
    for _ in 0..100 {
        if engine.snapshot().review_cursor_frame.unwrap_or(0) >= CHUNK_FRAMES {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(engine.snapshot().review_cursor_frame.unwrap_or(0) >= CHUNK_FRAMES);

    // Pause, hot-swap Audio Mix mid-review using locked (0.75, -2), then resume.
    engine.set_review_paused(true);
    let paused_cursor = engine.snapshot().review_cursor_frame.unwrap_or(0);
    assert!(engine.snapshot().is_review_paused());
    engine.hot_swap_mix("full").unwrap();
    assert_eq!(engine.snapshot().review_mix_mode.as_deref(), Some("full"));

    let swapped_offset = fake_io.playback_frames().len();
    engine.set_review_paused(false);
    for _ in 0..100 {
        if engine.snapshot().review_cursor_frame.unwrap_or(0) >= paused_cursor + CHUNK_FRAMES {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let history = factory.open_history();
    assert_eq!(history.len(), 4); // 1 capture open + 1 review open + 1 seek reopen + 1 hot-swap open
    assert_eq!(history[3].path, PathBuf::from("fake-mix/full.flac"));
    assert!((history[3].speed - 0.75).abs() < 1e-6);
    assert_eq!(history[3].transpose_semitones, -2);

    let played = fake_io.playback_frames();
    assert!((played[review_offset] - 0.4).abs() < 1e-4);
    assert!((played[swapped_offset] - 0.8).abs() < 1e-4);

    engine.stop_review();
    engine.shutdown();
}

#[test]
fn capture_opens_backing_and_playback_pumps_frames_and_silences_silent_count_in() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let frames = SAMPLE_RATE as usize * 8; // covers 4..6s loop
    factory.insert_mix("no_bass", burst_stereo(frames, 0.35));

    let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
    let engine = PracticeRecEngine::new(hub, fake_io.clone(), factory.backing_tracks(), settings);
    let ci_plan =
        crate::count_in::BeatSource::common_time(120.0).plan(4.0, 4.0, true, 1.0, Some(2));
    let ci_frames = ci_plan.total_frames;
    let mut cfg = loop_config("ci-test", 4.0, 6.0);
    cfg.count_in = Some(ci_plan);

    engine.start_capture(cfg).unwrap();
    assert_eq!(factory.open_history().len(), 1);
    assert_eq!(
        factory.open_history()[0].path,
        PathBuf::from("fake-mix/no_bass.flac")
    );
    assert!((factory.open_history()[0].start_s.unwrap_or(0.0) - 4.0).abs() < 1e-6);
    assert_eq!(fake_io.open_playback_count(), 1);
    assert!(engine.is_capture_worker_active());

    // Push silent count-in frames + 32 capturing frames.
    let total = ci_frames + 32;
    fake_io.push_frames(burst_stereo(total, 0.1));
    for _ in 0..100 {
        let _ = engine.drain_events();
        if fake_io.playback_frames().len() >= total * CHANNELS {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let played = fake_io.playback_frames();
    assert_eq!(played.len(), total * CHANNELS);
    // Silent count-in frames must be muted (0.0).
    assert!(
        played[..ci_frames * CHANNELS].iter().all(|&s| s == 0.0),
        "expected muted backing during silent count-in"
    );
    // Capture frames must contain backing PCM (0.35).
    assert!(
        played[ci_frames * CHANNELS..total * CHANNELS]
            .iter()
            .all(|&s| (s - 0.35).abs() < 1e-5),
        "expected backing PCM during capture"
    );

    engine.stop_capture();
    assert!(!engine.is_capture_worker_active());
}

#[test]
fn simulate_port_loss_during_capture_closes_playback_cleanly() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    factory.insert_mix("no_bass", burst_stereo(SAMPLE_RATE as usize * 2, 0.5));

    let settings = Arc::new(AudioMixSettings::new(1.0, 60.0, false));
    let engine = PracticeRecEngine::new(hub, fake_io.clone(), factory.backing_tracks(), settings);
    engine
        .start_capture(loop_config("drop-test", 0.0, 2.0))
        .unwrap();
    assert!(engine.is_capture_worker_active());

    fake_io.simulate_port_loss("BIAS FX 2 disappeared");
    let mut saw_banner = false;
    for _ in 0..50 {
        let evs = engine.drain_events();
        if evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::BiasStatusBanner { message: Some(_) }))
        {
            saw_banner = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(saw_banner, "expected BiasStatusBanner on port loss");
    assert!(!engine.is_capture_worker_active());
}

#[test]
fn groove_recalculates_on_manual_nudge_and_auto_align() {
    let dir = mk_temp_dir("groove-nudge");
    let frames = SAMPLE_RATE as usize * 2; // 2 s
    let mut pcm = vec![0.0f32; frames * CHANNELS];
    let beat_times = vec![0.2, 0.7, 1.2, 1.7];
    // Place crisp bursts 30 ms late relative to each beat.
    for &bt in &beat_times {
        let start = ((bt + 0.030) * SAMPLE_RATE as f64).round() as usize;
        for i in 0..480 {
            let idx = (start + i) * CHANNELS;
            if idx + 1 < pcm.len() {
                let s = 0.7 * (i as f32 * 0.25).sin();
                pcm[idx] = s;
                pcm[idx + 1] = s;
            }
        }
    }
    let mut pass = PracticePass::build(
        1,
        "Pass 1".to_string(),
        PracticeScope::Loop {
            start_s: 0.0,
            end_s: 2.0,
            label: "Groove".to_string(),
        },
        LockedPlaybackSettings::default(),
        0,
        &pcm,
        &beat_times,
        &dir,
    )
    .unwrap();

    assert!(pass.groove.matched_count >= 3);
    let raw_avg = pass.groove.avg_ms;
    assert!(raw_avg > 15.0, "expected late avg delta, got {raw_avg}");

    // Manual latency nudge shifts corrected avg delta immediately.
    pass.set_latency_offset_ms(10, &beat_times).unwrap();
    assert_eq!(pass.latency_offset_ms, 10);
    assert!((pass.groove.avg_ms - (raw_avg - 10.0)).abs() < 1.0);

    // Auto alignment pulls median latency close to 0 ms.
    let applied = pass.auto_align_latency(&beat_times).unwrap();
    assert!(applied.is_some());
    assert!(pass.groove.avg_ms.abs() < 5.0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn practice_review_observes_live_audio_mix_settings_updates() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let frames = SAMPLE_RATE as usize * 2;
    factory.insert_mix("no_bass", burst_stereo(frames, 0.8));

    let settings = Arc::new(AudioMixSettings::new(1.0, 60.0, false));
    let engine = PracticeRecEngine::new(
        hub,
        fake_io.clone(),
        factory.backing_tracks(),
        settings.clone(),
    );
    assert!(Arc::ptr_eq(engine.audio_settings(), &settings));

    // Seed a captured pass.
    let cfg = loop_config("vol-test", 0.0, 2.0);
    engine.start_capture(cfg).unwrap();
    fake_io.push_frames(burst_stereo(frames, 0.2));
    for _ in 0..100 {
        if engine.snapshot().has_passes() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(engine.snapshot().passes.len(), 1);
    engine.stop_capture();

    let wait_for_next_chunk = |prev_len: usize| {
        for _ in 0..100 {
            if fake_io.playback_frames().len() >= prev_len + CHUNK_FRAMES * CHANNELS {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };

    engine.set_solo_mode(SoloMode::Mix);
    engine.start_review("no_bass").unwrap();

    // Full volume: 0.8 * 1.0 = 0.8
    let off0 = fake_io.playback_frames().len();
    wait_for_next_chunk(off0);
    let p0 = fake_io.playback_frames();
    assert!(
        p0[off0..off0 + CHUNK_FRAMES * CHANNELS]
            .iter()
            .all(|&s| (s - 0.8).abs() < 1e-5)
    );

    // Pause so we get a clean chunk boundary for volume change.
    engine.set_review_paused(true);
    settings.set_master_volume(0.5);
    let off1 = fake_io.playback_frames().len();
    engine.set_review_paused(false);
    wait_for_next_chunk(off1);
    let p1 = fake_io.playback_frames();
    assert!(
        p1[off1..off1 + CHUNK_FRAMES * CHANNELS]
            .iter()
            .all(|&s| (s - 0.4).abs() < 1e-5)
    );

    // Mute via shared AudioMixSettings: 0.0
    engine.set_review_paused(true);
    settings.set_master_muted(true);
    let off2 = fake_io.playback_frames().len();
    engine.set_review_paused(false);
    wait_for_next_chunk(off2);
    let p2 = fake_io.playback_frames();
    assert!(
        p2[off2..off2 + CHUNK_FRAMES * CHANNELS]
            .iter()
            .all(|&s| s == 0.0)
    );

    // Unmute via shared AudioMixSettings: restores 0.4
    engine.set_review_paused(true);
    settings.set_master_muted(false);
    let off3 = fake_io.playback_frames().len();
    engine.set_review_paused(false);
    wait_for_next_chunk(off3);
    let p3 = fake_io.playback_frames();
    assert!(
        p3[off3..off3 + CHUNK_FRAMES * CHANNELS]
            .iter()
            .all(|&s| (s - 0.4).abs() < 1e-5)
    );

    engine.stop_review();
}

#[test]
fn capture_worker_pumps_playback_and_completes_pass_without_drain() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let frames = SAMPLE_RATE as usize; // 1 s loop
    factory.insert_mix("no_bass", burst_stereo(SAMPLE_RATE as usize * 6, 0.35));

    let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
    let engine = PracticeRecEngine::new(hub, fake_io.clone(), factory.backing_tracks(), settings);
    let cfg = loop_config("worker-no-drain", 4.0, 5.0);
    engine.start_capture(cfg).unwrap();

    fake_io.push_frames(burst_stereo(frames, 0.2));
    // Never call drain_wet_events(): worker thread must pump autonomously.
    for _ in 0..100 {
        if fake_io.playback_frames().len() >= frames * CHANNELS {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let played = fake_io.playback_frames();
    assert_eq!(played.len(), frames * CHANNELS);
    assert!(played.iter().all(|&s| (s - 0.35).abs() < 1e-5));

    let stop_evs = engine.stop_capture();
    assert!(
        stop_evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::CaptureStopped { .. }))
    );
    assert_eq!(engine.snapshot().passes.len(), 1);
}

#[test]
fn count_in_and_metronome_clicks_mix_into_playback_without_polluting_wet_capture() {
    let dir = mk_temp_dir("clicks-no-bleed");
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let loop_frames = SAMPLE_RATE as usize; // 1.0 s loop
    // Silent backing so any energy in playback is strictly from clicks.
    factory.insert_mix("no_bass", burst_stereo(loop_frames, 0.0));

    let settings = Arc::new(AudioMixSettings::new(1.0, 80.0, false));
    settings.set_metronome_sound(MetronomeSound::Cowbell);
    let engine = PracticeRecEngine::with_temp_dir(
        hub,
        fake_io.clone(),
        factory.backing_tracks(),
        settings,
        dir.clone(),
    );

    let six_eight = crate::count_in::BeatSource::Constant {
        bpm: 120.0,
        numerator: 6,
        denominator: 8,
    };
    let ci_plan = six_eight.plan(4.0, 4.0, true, 1.0, Some(2));
    let ci_frames = ci_plan.total_frames; // 0.5 s count-in (2 beats)
    let ci_beat_frames = ci_plan.beat_frames[1]; // 0.25 s per beat
    let mut cfg = loop_config("clicks-test", 4.0, 5.0);
    cfg.beat_times_song_s = vec![4.0, 4.5];
    cfg.count_in = Some(ci_plan);
    cfg.metronome_enabled = true;

    engine.start_capture(cfg).unwrap();

    let total_frames = ci_frames + loop_frames;
    let wet_val = 0.15f32;
    fake_io.push_frames(burst_stereo(total_frames, wet_val));

    for _ in 0..100 {
        if fake_io.playback_frames().len() >= total_frames * CHANNELS {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let played = fake_io.playback_frames();
    assert_eq!(played.len(), total_frames * CHANNELS);

    // Count-In beat 0 (frame 0) and beat 1 (frame ci_beat_frames) must have audible energy.
    let peak_in = |start_f: usize, len_f: usize| -> f32 {
        played[start_f * CHANNELS..(start_f + len_f) * CHANNELS]
            .iter()
            .fold(0.0f32, |acc, &s| acc.max(s.abs()))
    };
    assert!(
        peak_in(0, 1024) > 0.05,
        "expected Count-In beat 0 click energy"
    );
    assert!(
        peak_in(ci_beat_frames, 1024) > 0.05,
        "expected Count-In beat 1 click energy"
    );
    // Capture metronome beat at t=4.0 (pass frame 0) and t=4.5 (pass frame 0.5*SR).
    assert!(
        peak_in(ci_frames, 1024) > 0.05,
        "expected metronome click energy at capture start"
    );
    assert!(
        peak_in(ci_frames + SAMPLE_RATE as usize / 2, 1024) > 0.05,
        "expected metronome click energy at mid-loop beat"
    );

    engine.stop_capture();
    assert_eq!(engine.snapshot().passes.len(), 1);
    // Verify wet capture has zero click bleed by reviewing with Solo Rec.
    engine.set_solo_mode(SoloMode::Rec);
    let rev_off = fake_io.playback_frames().len();
    engine.start_review("no_bass").unwrap();
    for _ in 0..100 {
        if fake_io.playback_frames().len() >= rev_off + CHUNK_FRAMES * CHANNELS {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop_review();
    let rev_played = &fake_io.playback_frames()[rev_off..rev_off + CHUNK_FRAMES * CHANNELS];
    assert!(
        rev_played.iter().all(|&s| (s - wet_val).abs() < 1e-3),
        "wet capture must not contain click bleed"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn non_silent_preroll_count_in_opens_earlier_and_flows_without_rewind() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let ci_frames = SAMPLE_RATE as usize / 2; // 0.5 s pre-roll
    let loop_frames = SAMPLE_RATE as usize; // 1.0 s loop

    let mut backing_pcm = vec![0.0f32; (3.5 * SAMPLE_RATE as f64).round() as usize * CHANNELS];
    backing_pcm.extend(burst_stereo(ci_frames, 0.2));
    backing_pcm.extend(burst_stereo(loop_frames, 0.6));
    factory.insert_mix("no_bass", backing_pcm);

    let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
    let engine = PracticeRecEngine::new(hub, fake_io.clone(), factory.backing_tracks(), settings);

    let six_eight = crate::count_in::BeatSource::Constant {
        bpm: 120.0,
        numerator: 6,
        denominator: 8,
    };
    let mut cfg = loop_config("preroll-align", 4.0, 5.0);
    cfg.count_in = Some(six_eight.plan(4.0, 4.0, false, 1.0, Some(2)));

    engine.start_capture(cfg).unwrap();

    let history = factory.open_history();
    assert_eq!(history.len(), 1);
    assert!(
        (history[0].start_s.unwrap_or(0.0) - 3.5).abs() < 1e-6,
        "expected backing opened at start_s - count_in (3.5), got {:?}",
        history[0].start_s
    );
    assert!(
        (history[0].duration_s.unwrap_or(0.0) - 1.5).abs() < 1e-6,
        "expected backing duration loop + count_in (1.5), got {:?}",
        history[0].duration_s
    );

    let wrap_frames = 16usize;
    let total_frames = ci_frames + loop_frames + wrap_frames;
    fake_io.push_frames(burst_stereo(total_frames, 0.1));
    for _ in 0..100 {
        if fake_io.playback_frames().len() >= total_frames * CHANNELS {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let played = fake_io.playback_frames();
    assert_eq!(played.len(), total_frames * CHANNELS);
    // Pre-roll frames must be 0.2.
    assert!(
        played[..ci_frames * CHANNELS]
            .iter()
            .all(|&s| (s - 0.2).abs() < 1e-5),
        "expected pre-roll backing PCM (0.2) during count-in"
    );
    // Pass 1 frames must flow continuously into 0.6 with zero rewind to 0.2.
    assert!(
        played[ci_frames * CHANNELS..(ci_frames + loop_frames) * CHANNELS]
            .iter()
            .all(|&s| (s - 0.6).abs() < 1e-5),
        "expected continuous backing PCM (0.6) after pre-roll"
    );
    // Loop wrap (start of Pass 2) must seek to loop_start_frame (ci_frames -> 0.6), not pre-roll (0.2).
    assert!(
        played[(ci_frames + loop_frames) * CHANNELS..]
            .iter()
            .all(|&s| (s - 0.6).abs() < 1e-5),
        "expected loop wrap to stay at start_s (0.6), not rewind into pre-roll"
    );

    engine.stop_capture();
    let wrap_history = factory.open_history();
    assert_eq!(wrap_history.len(), 2); // 1 initial pre-roll open + 1 seek reopen at loop start
    assert!(
        (wrap_history[1].start_s.unwrap_or(0.0) - 4.0).abs() < 1e-6,
        "expected loop wrap seek to reopen at loop start_s (4.0), got {:?}",
        wrap_history[1].start_s
    );
}

#[test]
fn near_zero_count_in_falls_back_to_silent_count_in() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let ci_frames = SAMPLE_RATE as usize / 2; // 0.5 s count-in
    let loop_frames = SAMPLE_RATE as usize; // 1.0 s loop
    factory.insert_mix("no_bass", burst_stereo(loop_frames, 0.5));

    let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
    let engine = PracticeRecEngine::new(hub, fake_io.clone(), factory.backing_tracks(), settings);

    let six_eight = crate::count_in::BeatSource::Constant {
        bpm: 120.0,
        numerator: 6,
        denominator: 8,
    };
    let mut cfg = loop_config("near-zero", 0.25, 1.25); // 0.25 s < 0.5 s count-in
    cfg.count_in = Some(six_eight.plan(0.25, 0.25, false, 1.0, Some(2)));

    let start_evs = engine.start_capture(cfg).unwrap();
    assert!(start_evs.iter().any(|e| matches!(
        e,
        PracticeEvent::CountInTick {
            beat_index: 0,
            total_beats: 2,
            silent: true,
            ..
        }
    )));

    let history = factory.open_history();
    assert_eq!(history.len(), 1);
    assert!(
        (history[0].start_s.unwrap_or(0.0) - 0.25).abs() < 1e-6,
        "expected backing opened at 0.25 on Silent Count-In fallback, got {:?}",
        history[0].start_s
    );
    assert!(
        (history[0].duration_s.unwrap_or(0.0) - 1.0).abs() < 1e-6,
        "expected backing duration 1.0 on Silent Count-In fallback, got {:?}",
        history[0].duration_s
    );

    let total_frames = ci_frames + 32;
    fake_io.push_frames(burst_stereo(total_frames, 0.1));
    for _ in 0..100 {
        if fake_io.playback_frames().len() >= total_frames * CHANNELS {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let played = fake_io.playback_frames();
    assert_eq!(played.len(), total_frames * CHANNELS);
    assert!(
        played[..ci_frames * CHANNELS].iter().all(|&s| s == 0.0),
        "expected silent backing during automatic Silent Count-In fallback"
    );
    assert!(
        played[ci_frames * CHANNELS..]
            .iter()
            .all(|&s| (s - 0.5).abs() < 1e-5),
        "expected backing PCM (0.5) immediately after Silent Count-In fallback"
    );

    engine.stop_capture();
}

#[test]
fn capture_playback_applies_live_master_volume_and_mute_next_block() {
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    factory.insert_mix("no_bass", burst_stereo(SAMPLE_RATE as usize * 6, 0.8));

    let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
    let engine = PracticeRecEngine::new(
        hub,
        fake_io.clone(),
        factory.backing_tracks(),
        settings.clone(),
    );
    engine
        .start_capture(loop_config("cap-vol", 4.0, 5.0))
        .unwrap();

    let wait_for_len = |target_frames: usize| {
        for _ in 0..100 {
            if fake_io.playback_frames().len() >= target_frames * CHANNELS {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };

    // Block 1 at volume 1.0 -> 0.8
    fake_io.push_frames(burst_stereo(16, 0.1));
    wait_for_len(16);
    let p = fake_io.playback_frames();
    assert_eq!(p.len(), 16 * CHANNELS);
    assert!(p.iter().all(|&s| (s - 0.8).abs() < 1e-5));

    // Block 2 at volume 0.5 -> 0.4
    settings.set_master_volume(0.5);
    fake_io.push_frames(burst_stereo(16, 0.1));
    wait_for_len(32);
    let p = fake_io.playback_frames();
    assert_eq!(p.len(), 32 * CHANNELS);
    assert!(p[16 * CHANNELS..].iter().all(|&s| (s - 0.4).abs() < 1e-5));

    // Block 3 muted -> 0.0
    settings.set_master_muted(true);
    fake_io.push_frames(burst_stereo(16, 0.1));
    wait_for_len(48);
    let p = fake_io.playback_frames();
    assert_eq!(p.len(), 48 * CHANNELS);
    assert!(p[32 * CHANNELS..].iter().all(|&s| s == 0.0));

    // Block 4 unmuted -> restores 0.4
    settings.set_master_muted(false);
    fake_io.push_frames(burst_stereo(16, 0.1));
    wait_for_len(64);
    let p = fake_io.playback_frames();
    assert_eq!(p.len(), 64 * CHANNELS);
    assert!(p[48 * CHANNELS..].iter().all(|&s| (s - 0.4).abs() < 1e-5));

    engine.stop_capture();
}

#[test]
fn full_worker_lifecycle_capture_groove_review_mixer_passes_song_switch_shutdown() {
    let dir = mk_temp_dir("full-worker-lifecycle");
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let loop_frames = SAMPLE_RATE as usize; // 1.0 s loop
    factory.insert_mix("no_bass", burst_stereo(SAMPLE_RATE as usize * 4, 0.4));
    factory.insert_mix("full", burst_stereo(SAMPLE_RATE as usize * 4, 0.8));

    let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
    let mut engine = PracticeRecEngine::with_temp_dir(
        hub,
        fake_io.clone(),
        factory.backing_tracks(),
        settings.clone(),
        dir.clone(),
    );

    let observed_events = Arc::new(std::sync::Mutex::new(Vec::<PracticeEvent>::new()));
    let obs_cb = observed_events.clone();
    engine.set_event_callback(Some(Arc::new(move |ev| {
        obs_cb.lock().unwrap().push(ev);
    })));

    // 1. Capture 2 passes (with crisp onset bursts for groove analysis).
    let mut cfg = loop_config("song-1", 2.0, 3.0);
    cfg.beat_times_song_s = vec![2.0, 2.5];
    engine.start_capture(cfg).unwrap();
    let mut wet_pass = vec![0.0f32; loop_frames * CHANNELS];
    for &bt in &[0.03f64, 0.53] {
        let start = (bt * SAMPLE_RATE as f64).round() as usize;
        for i in 0..480 {
            let idx = (start + i) * CHANNELS;
            let s = 0.6 * (i as f32 * 0.25).sin();
            wet_pass[idx] = s;
            wet_pass[idx + 1] = s;
        }
    }
    fake_io.push_frames(wet_pass.clone());
    fake_io.push_frames(wet_pass);
    for _ in 0..100 {
        if engine.snapshot().passes.len() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(engine.snapshot().passes.len(), 2);
    let id1 = engine.snapshot().passes[0].id;
    let id2 = engine.snapshot().passes[1].id;
    engine.stop_capture();

    // 2. Select pass 1, adjust latency offset, and verify groove recalculates.
    assert!(engine.select_pass(id1));
    assert_eq!(engine.snapshot().selected_pass_id, Some(id1));
    let raw_lat = engine.snapshot().selected_pass().unwrap().latency_offset_ms;
    assert_eq!(raw_lat, 0);
    engine.set_latency_offset_ms(20, vec![2.0, 2.5]).unwrap();
    assert_eq!(
        engine.snapshot().selected_pass().unwrap().latency_offset_ms,
        20
    );
    let _ = engine.auto_align_latency(vec![2.0, 2.5]).unwrap();
    assert!(engine.select_pass(id2));
    assert_eq!(engine.snapshot().selected_pass_id, Some(id2));

    // 3. A/B review with balance, solo, mute-rec, pause, seek, Audio Mix hot-swap, live vol.
    engine.set_solo_mode(SoloMode::Mix);
    assert_eq!(engine.snapshot().mixer.solo_mode, SoloMode::Mix);
    engine.set_ab_balance(75);
    assert_eq!(engine.snapshot().mixer.solo_mode, SoloMode::Both);
    assert_eq!(engine.snapshot().mixer.ab_balance, 75);
    engine.set_mute_rec(true);
    assert!(engine.snapshot().mixer.mute_rec);
    engine.set_solo_mode(SoloMode::Mix);

    engine.start_review("no_bass").unwrap();
    assert!(engine.snapshot().is_reviewing());
    for _ in 0..100 {
        if engine.snapshot().review_cursor_frame.unwrap_or(0) >= CHUNK_FRAMES {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    // Pause & seek.
    engine.set_review_paused(true);
    assert!(engine.snapshot().is_review_paused());
    engine.seek_review(4096).unwrap();
    assert_eq!(engine.snapshot().review_cursor_frame, Some(4096));

    // Hot-swap Audio Mix while paused and verify new mix plays on resume.
    engine.hot_swap_mix("full").unwrap();
    assert_eq!(engine.snapshot().review_mix_mode.as_deref(), Some("full"));
    settings.set_master_volume(0.5);
    let off = fake_io.playback_frames().len();
    engine.set_review_paused(false);
    for _ in 0..100 {
        if fake_io.playback_frames().len() >= off + CHUNK_FRAMES * CHANNELS {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let played_after_swap = &fake_io.playback_frames()[off..off + CHUNK_FRAMES * CHANNELS];
    assert!(
        played_after_swap.iter().all(|&s| (s - 0.4).abs() < 1e-4),
        "expected hot-swapped full (0.8) * master_volume (0.5) = 0.4"
    );

    // 4. In-place Song track factory update.
    let factory2 = FakeBackingTracks::new();
    factory2.insert_mix("no_bass", burst_stereo(loop_frames, 0.25));
    engine.update_tracks(factory2.backing_tracks());
    assert_eq!(factory2.open_history().len(), 0);

    // 5. Clear passes stops review and empties store.
    engine.clear_passes();
    assert!(!engine.snapshot().has_passes());
    assert!(!engine.snapshot().is_reviewing());

    // 6. Song switch & clean worker shutdown.
    let switch_evs = engine.on_song_switch("song-2");
    assert!(
        switch_evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::StateChanged(EngineState::Idle)))
    );
    engine.shutdown();
    assert!(!observed_events.lock().unwrap().is_empty());

    // Verify no leftover temp files in temp dir.
    let remaining = fs::read_dir(&dir).unwrap().count();
    assert_eq!(remaining, 0, "expected zero leftover temp pass files");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn implicit_stop_on_start_capture_and_start_review_emits_teardown_events() {
    let dir = mk_temp_dir("implicit-stop-events");
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
    let factory = FakeBackingTracks::new();
    let loop_frames = SAMPLE_RATE as usize * 2; // 2.0 s loop so 1.016 s is strictly partial
    factory.insert_mix("no_bass", burst_stereo(loop_frames, 0.4));

    let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
    let mut engine = PracticeRecEngine::with_temp_dir(
        hub,
        fake_io.clone(),
        factory.backing_tracks(),
        settings,
        dir.clone(),
    );

    let observed = Arc::new(std::sync::Mutex::new(Vec::<PracticeEvent>::new()));
    let obs_cb = observed.clone();
    engine.set_event_callback(Some(Arc::new(move |ev| {
        obs_cb.lock().unwrap().push(ev);
    })));

    // 1. Start capture, push partial frames (>= MIN_SAVED_PASS_FRAMES), then start review
    //    without explicit stop. Implicit capture teardown must emit CaptureStopped /
    //    PassCompleted events (not drop them).
    let cfg = loop_config("song-1", 2.0, 4.0);
    engine.start_capture(cfg.clone()).unwrap();
    let partial_frames = MIN_SAVED_PASS_FRAMES + CHUNK_FRAMES;
    let wet_chunk = vec![0.3f32; partial_frames * CHANNELS];
    fake_io.push_frames(wet_chunk);
    for _ in 0..100 {
        if observed.lock().unwrap().iter().any(|e| {
            matches!(
                e,
                PracticeEvent::Playhead { pass_frame, .. } if *pass_frame >= MIN_SAVED_PASS_FRAMES
            )
        }) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        observed.lock().unwrap().iter().any(|e| {
            matches!(
                e,
                PracticeEvent::Playhead { pass_frame, .. } if *pass_frame >= MIN_SAVED_PASS_FRAMES
            )
        }),
        "expected capture worker to process >= MIN_SAVED_PASS_FRAMES before implicit stop"
    );
    observed.lock().unwrap().clear();

    engine.start_review("no_bass").unwrap();
    {
        let evs = observed.lock().unwrap();
        assert!(
            evs.iter()
                .any(|e| matches!(e, PracticeEvent::CaptureStopped { .. })),
            "expected CaptureStopped event on implicit stop from start_review, got {evs:?}"
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, PracticeEvent::PassCompleted { .. })),
            "expected PassCompleted event on implicit stop from start_review, got {evs:?}"
        );
    }
    assert!(engine.snapshot().is_reviewing());

    // 2. Now start capture while review is active without explicit stop_review.
    //    Implicit review teardown must emit ReviewEnded / StateChanged(Idle) (not drop it).
    observed.lock().unwrap().clear();
    engine.start_capture(cfg).unwrap();
    {
        let evs = observed.lock().unwrap();
        assert!(
            evs.iter().any(|e| matches!(e, PracticeEvent::ReviewEnded))
                || evs
                    .iter()
                    .any(|e| matches!(e, PracticeEvent::StateChanged(EngineState::Idle))),
            "expected review teardown event on implicit stop from start_capture, got {evs:?}"
        );
    }

    engine.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
