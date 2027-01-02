use super::*;
#[cfg(unix)]
use crate::gp_parser;
use crate::song_catalog::LoopCoord;
use crate::tab_timing::TabTimingMap;
use crate::util::wait_until;

#[test]
fn test_fallback_bpm_schedule() {
    let beats = TabTimingMap::default().beat_schedule(120.0, 5.0);
    assert!(beats.len() >= 10);
    assert!((beats[0].time_s - 0.0).abs() < 1e-6);
    assert!(beats[0].accent);
    assert!((beats[1].time_s - 0.5).abs() < 1e-6);
    assert!(!beats[1].accent);
    assert!((beats[4].time_s - 2.0).abs() < 1e-6);
    assert!(beats[4].accent);
}

#[test]
fn test_tab_beat_schedule_with_mixed_meter_and_intro() {
    let timing = crate::tab_timing::test_timing(2.0, &[(1, 4, 4), (2, 7, 8)]);
    let beats = timing.beat_schedule(120.0, 10.0);
    assert_eq!(beats.len(), 15);
    assert!(beats[0].accent && (beats[0].time_s - 0.0).abs() < 1e-6);
    assert!(beats[4].accent && (beats[4].time_s - 2.0).abs() < 1e-6);
    assert!(beats[8].accent && (beats[8].time_s - 4.0).abs() < 1e-6);
    assert!(!beats[9].accent && (beats[9].time_s - 4.25).abs() < 1e-6);
}

#[cfg(target_os = "linux")]
#[test]
fn test_pipe_sz_shrink() {
    let pipe_sz = crate::audio_io::LOW_LATENCY_PIPE_SZ_BYTES;
    let mut fds: [libc::c_int; 2] = [0; 2];
    let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
    assert_eq!(rc, 0);
    let new_sz = unsafe { libc::fcntl(fds[1], libc::F_SETPIPE_SZ, pipe_sz) };
    unsafe {
        libc::close(fds[0]);
        libc::close(fds[1]);
    }
    assert!(new_sz >= pipe_sz, "F_SETPIPE_SZ returned {}", new_sz);
}

#[test]
fn test_dp_beat_detection_synthetic() {
    let hop_s = 0.010;
    let total = 2000usize; // 20s
    let mut env = vec![0.0f32; total];
    let period_s = 60.0 / 128.0; // 0.46875s
    let mut t = 0.30f64;
    while t < 19.5 {
        let idx = (t / hop_s).round() as usize;
        if idx < total {
            env[idx] = 1.0;
        }
        t += period_s;
    }
    let beats = track_beats_from_onset_envelope(&env, hop_s);
    assert!(beats.len() >= 35, "got {} beats", beats.len());
    let mut dts: Vec<f64> = beats
        .windows(2)
        .map(|w| w[1].time_s - w[0].time_s)
        .collect();
    dts.sort_by(|a, b| a.total_cmp(b));
    let med = dts[dts.len() / 2];
    assert!(
        (med - period_s).abs() < 0.015,
        "med={} expected={}",
        med,
        period_s
    );
}

#[cfg(unix)]
#[test]
fn test_real_drums_sync() {
    let mm_drums = Path::new("/home/mito/Documents/BIAS-FX2/songs/my-medicine/drums.flac");
    let mm_tab = Path::new("/home/mito/Documents/BIAS-FX2/songs/my-medicine/tab.gp5");
    if mm_drums.is_file() && mm_tab.is_file() {
        let (env, hop_s) = compute_onset_envelope(mm_drums).expect("env mm");
        let score = gp_parser::parse_tab_file(mm_tab).expect("tab mm");
        let anchors = vec![
            crate::tab_timing::SyncAnchor {
                bar: 1,
                pass: 1,
                time: 12.63,
            },
            crate::tab_timing::SyncAnchor {
                bar: 53,
                pass: 1,
                time: 179.03,
            },
        ];
        let timed = TabTimingMap::raw(&score).synced(&anchors, 0.0);
        let raw_beats = timed.beat_schedule(150.0, 210.0);
        let refined = refine_tab_beats_with_drums(raw_beats, &env, hop_s);
        let mid_beats: Vec<_> = refined
            .iter()
            .filter(|b| b.time_s >= 47.0 && b.time_s <= 59.0)
            .collect();
        let mut dts: Vec<f64> = mid_beats
            .windows(2)
            .map(|w| w[1].time_s - w[0].time_s)
            .collect();
        dts.sort_by(|a, b| a.total_cmp(b));
        let med = dts[dts.len() / 2];
        // Expect auto double-time from 0.80s (75 BPM) to 0.40s (150 BPM)!
        assert!((med - 0.40).abs() < 0.015, "mm med_dt={}", med);
    }

    let sch_drums = Path::new("/home/mito/Documents/BIAS-FX2/songs/schism/drums.flac");
    if sch_drums.is_file() {
        let (env, hop_s) = compute_onset_envelope(sch_drums).expect("env schism");
        let beats = track_beats_from_onset_envelope(&env, hop_s);
        assert!(beats.len() > 200, "schism beats={}", beats.len());
    }
}

#[test]
fn test_beat_grid_mixed_meter_4_4_7_4_5_8_6_8() {
    let timing = crate::tab_timing::test_timing(0.0, &[(1, 4, 4), (2, 7, 4), (3, 5, 8), (4, 6, 8)]);
    let grid = timing.beat_grid(8.25);
    assert!(grid.has_tabs);
    assert_eq!(grid.steps.len(), 22);

    let bar1: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(1)).collect();
    let bar2: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(2)).collect();
    let bar3: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(3)).collect();
    let bar4: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(4)).collect();
    assert_eq!(bar1.len(), 4);
    assert_eq!(bar2.len(), 7);
    assert_eq!(bar3.len(), 5);
    assert_eq!(bar4.len(), 6);
    assert_eq!(bar4[0].beats_in_bar, 6);
    assert_eq!(bar4[5].beat, 6);
    assert!((bar4[5].start_s - 8.0).abs() < 1e-6);
    assert!((bar4[5].end_s - 8.25).abs() < 1e-6);
}

#[test]
fn test_beat_grid_snapping_and_default_labels() {
    let timing =
        crate::tab_timing::test_timing(24.0, &[(13, 4, 4), (14, 4, 4), (15, 4, 4), (16, 4, 4)]);
    let grid = timing.beat_grid(32.0);

    // Whole-bar range Bars 13–16
    let (s, e) = grid.snap_range(24.05, 31.95).unwrap();
    assert!((s.start_s - 24.0).abs() < 1e-6);
    assert!((e.end_s - 32.0).abs() < 1e-6);
    assert_eq!(format_default_loop_label(s, e), "Bars 13–16");

    // Single whole bar Bar 13
    let (s1, e1) = grid
        .snap_coord_range(
            &crate::song_catalog::LoopCoord {
                bar: 13,
                pass: 1,
                beat: 1,
            },
            &crate::song_catalog::LoopCoord {
                bar: 13,
                pass: 1,
                beat: 4,
            },
        )
        .unwrap();
    assert_eq!(format_default_loop_label(s1, e1), "Bar 13");

    // Sub-bar across bars (even when supplied reversed)
    let (sr, er) = grid
        .snap_coord_range(
            &crate::song_catalog::LoopCoord {
                bar: 15,
                pass: 1,
                beat: 2,
            },
            &crate::song_catalog::LoopCoord {
                bar: 13,
                pass: 1,
                beat: 3,
            },
        )
        .unwrap();
    assert!((sr.start_s - 25.0).abs() < 1e-6);
    assert!((er.end_s - 29.0).abs() < 1e-6);
    assert_eq!(format_default_loop_label(sr, er), "Bar 13.3 – 15.2");

    // Single beat Bar 13.2
    let (sb, eb) = grid
        .snap_coord_range(
            &crate::song_catalog::LoopCoord {
                bar: 13,
                pass: 1,
                beat: 2,
            },
            &crate::song_catalog::LoopCoord {
                bar: 13,
                pass: 1,
                beat: 2,
            },
        )
        .unwrap();
    assert!((sb.start_s - 24.5).abs() < 1e-6);
    assert!((eb.end_s - 25.0).abs() < 1e-6);
    assert_eq!(format_default_loop_label(sb, eb), "Bar 13.2");
}

#[test]
fn test_beat_grid_step_start_end_clamping() {
    let timing = crate::tab_timing::test_timing(0.0, &[(1, 4, 4), (2, 5, 8)]);
    let grid = timing.beat_grid(3.25);

    // Start at Bar 1 beat 4 (1.5s), End at Bar 2 beat 1 (2.25s)
    let (s1, e1) = grid.step_range_start(1.5, 2.25, 1).unwrap();
    assert_eq!((s1.bar, s1.beat), (Some(2), 1));
    assert_eq!((e1.bar, e1.beat), (Some(2), 1));

    // Stepping start forward again clamps to min 1 beat length
    let (s2, e2) = grid.step_range_start(s1.start_s, e1.end_s, 1).unwrap();
    assert_eq!(s2.index, e2.index);

    // Stepping end backward from single-beat range clamps to min 1 beat length
    let (s3, e3) = grid.step_range_end(s2.start_s, e2.end_s, -1).unwrap();
    assert_eq!(s3.index, e3.index);

    // Stepping start past beginning clamps to step 0
    let (s4, _) = grid.step_range_start(0.0, 0.5, -5).unwrap();
    assert_eq!(s4.index, 0);

    // Stepping end past end clamps to last step
    let (_, e5) = grid.step_range_end(2.75, 3.0, 99).unwrap();
    assert_eq!(e5.index, grid.steps.len() - 1);
}

#[test]
fn test_beat_grid_drum_onset_fallback() {
    let beats = vec![
        BeatEvent {
            time_s: 0.0,
            accent: true,
        },
        BeatEvent {
            time_s: 0.5,
            accent: false,
        },
        BeatEvent {
            time_s: 1.0,
            accent: false,
        },
        BeatEvent {
            time_s: 1.5,
            accent: false,
        },
        BeatEvent {
            time_s: 2.0,
            accent: true,
        },
        BeatEvent {
            time_s: 2.5,
            accent: false,
        },
    ];
    let grid = build_beat_grid_from_beats(&beats, 3.0);
    assert!(!grid.has_tabs);
    assert_eq!(grid.steps.len(), 6);
    assert_eq!(grid.steps[0].bar, None);
    assert_eq!(grid.steps[0].beat, 1);
    assert_eq!(grid.steps[4].beat, 1);
    let (s, e) = grid.snap_range(0.48, 2.02).unwrap();
    assert!((s.start_s - 0.5).abs() < 1e-6);
    assert!((e.end_s - 2.0).abs() < 1e-6);
    assert_eq!(format_default_loop_label(s, e), "0:01 – 0:02");
    let (s_next, e_next) = grid.step_range_end(s.start_s, e.end_s, 1).unwrap();
    assert!((s_next.start_s - 0.5).abs() < 1e-6);
    assert!((e_next.end_s - 2.5).abs() < 1e-6);
}

#[test]
fn test_select_active_click_beats_count_in_always_fires_and_no_double_click() {
    let continuous = vec![BeatEvent {
        time_s: 2.0,
        accent: true,
    }];
    let count_in = vec![
        BeatEvent {
            time_s: 0.0,
            accent: true,
        },
        BeatEvent {
            time_s: 0.5,
            accent: false,
        },
    ];

    // Continuous OFF, no Count-In -> silent
    assert_eq!(select_active_click_beats(false, &continuous, None), None);
    // Continuous ON, no Count-In -> continuous schedule
    assert_eq!(
        select_active_click_beats(true, &continuous, None),
        Some(continuous.as_slice())
    );
    // Continuous OFF, Count-In active -> Count-In clicks STILL fire
    assert_eq!(
        select_active_click_beats(false, &continuous, Some(&count_in)),
        Some(count_in.as_slice())
    );
    // Continuous ON, Count-In active -> Count-In REPLACES continuous (no double-click)
    assert_eq!(
        select_active_click_beats(true, &continuous, Some(&count_in)),
        Some(count_in.as_slice())
    );
}

#[test]
fn test_resolve_saved_loop_bounds_follows_shifted_grid_and_falls_back() {
    let timing = crate::tab_timing::test_timing(5.0, &[(1, 4, 4), (2, 4, 4), (3, 4, 4)]);
    let grid_shifted = timing.beat_grid(11.0);

    let with_coords = crate::song_catalog::SavedLoop {
        id: "l1".to_string(),
        label: "Bar 2".to_string(),
        start_s: 2.0,
        end_s: 4.0,
        start_coord: Some(LoopCoord {
            bar: 2,
            pass: 1,
            beat: 1,
        }),
        end_coord: Some(LoopCoord {
            bar: 2,
            pass: 1,
            beat: 4,
        }),
        mastery: crate::song_catalog::MasteryState::NotStarted,
        best_clean_speed_pct: None,
        practice_time_s: 0,
        last_practiced_at: None,
    };
    assert_eq!(
        resolve_saved_loop_bounds(&with_coords, Some(&grid_shifted)),
        (7.0, 9.0)
    );
    // No grid falls back to stored timestamps
    assert_eq!(resolve_saved_loop_bounds(&with_coords, None), (2.0, 4.0));

    let no_coords = crate::song_catalog::SavedLoop {
        id: "l2".to_string(),
        label: "Stored".to_string(),
        start_s: 1.25,
        end_s: 3.75,
        start_coord: None,
        end_coord: None,
        mastery: crate::song_catalog::MasteryState::NotStarted,
        best_clean_speed_pct: None,
        practice_time_s: 0,
        last_practiced_at: None,
    };
    assert_eq!(
        resolve_saved_loop_bounds(&no_coords, Some(&grid_shifted)),
        (1.25, 3.75)
    );

    // Unmatched bar coord falls back cleanly
    let missing_bar = crate::song_catalog::SavedLoop {
        id: "l3".to_string(),
        label: "Missing".to_string(),
        start_s: 8.0,
        end_s: 10.0,
        start_coord: Some(LoopCoord {
            bar: 99,
            pass: 1,
            beat: 1,
        }),
        end_coord: Some(LoopCoord {
            bar: 100,
            pass: 1,
            beat: 4,
        }),
        mastery: crate::song_catalog::MasteryState::NotStarted,
        best_clean_speed_pct: None,
        practice_time_s: 0,
        last_practiced_at: None,
    };
    assert_eq!(
        resolve_saved_loop_bounds(&missing_bar, Some(&grid_shifted)),
        (8.0, 10.0)
    );
}

#[test]
fn test_advance_pll_window_scales_with_speed() {
    let chunk_s = 0.005;
    let mut click_mixer = ClickMixer::new();
    for speed in [0.5, 1.5] {
        let mut sp = None;
        let mut rate = 1.0;
        let (s0, e0) = advance_pll_window(
            10.0,
            0.0,
            chunk_s,
            speed,
            &mut sp,
            &mut rate,
            &mut click_mixer,
            &[],
            MetronomeSound::Woodblock,
        );
        assert!((s0 - 10.0).abs() < 1e-9);
        assert!(((e0 - s0) - chunk_s * speed).abs() < 1e-9);
        assert!((rate - speed).abs() < 1e-9);

        // Follow-up chunk stays locked smoothly around `speed` without resetting
        let (s1, e1) = advance_pll_window(
            e0,
            0.0,
            chunk_s,
            speed,
            &mut sp,
            &mut rate,
            &mut click_mixer,
            &[],
            MetronomeSound::Woodblock,
        );
        assert!((s1 - e0).abs() < 1e-9);
        assert!(((e1 - s1) - chunk_s * speed).abs() < 1e-6);
        assert!((rate - speed).abs() < 1e-4);
    }
}

fn peak_abs_range(stereo: &[f32], start_frame: usize, end_frame: usize) -> f32 {
    let lo = (start_frame * 2).min(stereo.len());
    let hi = (end_frame * 2).min(stereo.len());
    stereo[lo..hi]
        .iter()
        .fold(0.0f32, |acc, &s| acc.max(s.abs()))
}

#[test]
fn snap_metronome_offset_snaps_nearest_beat_and_clamps() {
    assert_eq!(snap_metronome_offset_ms(0, 1.0, &[]), None);
    let beats = vec![
        BeatEvent {
            time_s: 1.0,
            accent: true,
        },
        BeatEvent {
            time_s: 1.5,
            accent: false,
        },
        BeatEvent {
            time_s: 2.0,
            accent: false,
        },
    ];
    // Playhead 120ms late relative to beat at 1.0s -> +120ms offset
    assert_eq!(snap_metronome_offset_ms(0, 1.12, &beats), Some(120));
    // Playhead 80ms early relative to beat at 1.5s -> -80ms offset
    assert_eq!(snap_metronome_offset_ms(0, 1.42, &beats), Some(-80));
    // Clamps to +/-2000ms
    assert_eq!(snap_metronome_offset_ms(0, 5.5, &beats), Some(2000));
    assert_eq!(snap_metronome_offset_ms(0, -2.5, &beats), Some(-2000));
}

#[test]
fn play_metronome_continuous_aligns_clicks_with_low_latency_and_stops_cleanly() {
    let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
    let player = MpvPlayer::new();
    let settings = Arc::new(AudioMixSettings::new(1.0, 50.0, false));
    let metro = PlayMetronome::with_audio_io(player.clone(), settings, fake.clone());

    // Use a periodic beat grid so wall-clock thread startup jitter under parallel CPU load
    // never skips the only beat in the schedule.
    let beats: Vec<BeatEvent> = (0..100)
        .map(|i| BeatEvent {
            time_s: i as f64 * 0.05,
            accent: i % 4 == 0,
        })
        .collect();
    metro.update_song_schedule("test_cont".to_string(), beats, false, None);
    metro.set_enabled(true);
    player.play_from(0.0);
    metro.sync_playback(true, false);

    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            let frames = fake.playback_frames();
            frames.len() >= METRO_CHUNK_FRAMES * 2
                && peak_abs_range(&frames, 0, frames.len() / 2) > 0.05
        }),
        "expected continuous metronome to emit aligned click frames, got len={} peak={}",
        fake.playback_frames().len(),
        {
            let frames = fake.playback_frames();
            peak_abs_range(&frames, 0, frames.len() / 2)
        }
    );
    assert_eq!(
        fake.opened_playback_profiles(),
        vec![PlaybackProfile::LowLatency]
    );

    // Stop cleanly and confirm the playback stream is closed before reopening.
    metro.stop();
    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            fake.playback_stop_count() == 1
        }),
        "expected playback stream to stop cleanly after stop()"
    );

    // Re-syncing after stop opens a fresh LowLatency playback stream.
    metro.sync_playback(true, false);
    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            fake.open_playback_count() == 2
        }),
        "expected sync_playback after stop() to reopen stream"
    );
    assert_eq!(
        fake.opened_playback_profiles(),
        vec![PlaybackProfile::LowLatency, PlaybackProfile::LowLatency]
    );
    metro.stop();
    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            fake.playback_stop_count() == 2
        }),
        "expected reopened playback stream to stop cleanly after stop()"
    );
    player.stop_and_close();
}

#[test]
fn play_metronome_silent_count_in_emits_clicks_and_finishes_cleanly() {
    let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
    let player = MpvPlayer::new();
    let settings = Arc::new(AudioMixSettings::new(1.0, 50.0, false));
    let metro = PlayMetronome::with_audio_io(player.clone(), settings, fake.clone());

    // Continuous metronome is OFF; Silent Count-In must still emit clicks.
    metro.set_enabled(false);
    let plan = CountInPlan {
        mode: CountInMode::Silent,
        auto_fallback_silent: false,
        target_s: 4.0,
        pre_roll_start_s: 4.0,
        duration_song_s: 0.05,
        duration_wall_s: 0.05,
        total_frames: 2400,
        beat_frames: vec![0, 1200],
        beats: vec![
            BeatEvent {
                time_s: 0.0,
                accent: true,
            },
            BeatEvent {
                time_s: 0.025,
                accent: false,
            },
        ],
    };
    metro.start_loop_count_in(plan);

    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            !metro.is_count_in_active()
        }),
        "expected silent count-in to complete"
    );
    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            fake.playback_stop_count() == 1
        }),
        "expected silent count-in playback stream to stop cleanly"
    );

    assert_eq!(
        fake.opened_playback_profiles(),
        vec![PlaybackProfile::LowLatency]
    );
    let stereo = fake.playback_frames();
    let total_frames = stereo.len() / 2;
    assert!(
        (2400..=2640).contains(&total_frames),
        "expected ~2400 frames (50 ms at 48 kHz), got {total_frames}"
    );
    assert!(
        peak_abs_range(&stereo, 0, METRO_CHUNK_FRAMES) > 0.05,
        "expected beat 1 accent click near frame 0"
    );
    let beat2_frame = (0.025 * SR as f64) as usize; // 1200
    assert!(
        peak_abs_range(&stereo, beat2_frame, beat2_frame + METRO_CHUNK_FRAMES) > 0.05,
        "expected beat 2 click near frame {beat2_frame}"
    );
    player.stop_and_close();
}

#[test]
fn play_metronome_preroll_count_in_emits_clicks_with_continuous_off() {
    let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
    let player = MpvPlayer::new();
    let settings = Arc::new(AudioMixSettings::new(1.0, 50.0, false));
    let metro = PlayMetronome::with_audio_io(player.clone(), settings, fake.clone());

    metro.set_enabled(false);
    let plan = crate::count_in::BeatSource::common_time(240.).plan(1.25, 1.25, false, 1., Some(1));
    metro.start_loop_count_in(plan);

    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            !metro.is_count_in_active()
        }),
        "expected pre-roll count-in to complete"
    );
    assert_eq!(
        fake.opened_playback_profiles(),
        vec![PlaybackProfile::LowLatency]
    );
    let stereo = fake.playback_frames();
    assert!(
        peak_abs_range(&stereo, 0, METRO_CHUNK_FRAMES) > 0.05,
        "expected pre-roll count-in to emit audible click energy"
    );
    // After PreRoll completes with continuous metronome OFF, worker stops cleanly.
    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            fake.playback_stop_count() == 1
        }),
        "expected count-in playback stream to stop cleanly"
    );
    player.stop_and_close();
}

#[test]
fn play_click_preview_with_uses_low_latency_and_respects_zero_volume() {
    let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());

    play_click_preview_with(MetronomeSound::Woodblock, 0.0, fake.clone());
    thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(fake.open_playback_count(), 0);
    assert!(fake.playback_frames().is_empty());

    play_click_preview_with(MetronomeSound::Woodblock, 60.0, fake.clone());
    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            !fake.playback_frames().is_empty()
        }),
        "expected click preview to emit stereo PCM frames"
    );
    assert_eq!(
        fake.opened_playback_profiles(),
        vec![PlaybackProfile::LowLatency]
    );
    assert!(
        wait_until(std::time::Duration::from_secs(1), || {
            fake.playback_finish_count() == 1
        }),
        "expected click preview to drain via finish(), got finish={} stop={}",
        fake.playback_finish_count(),
        fake.playback_stop_count()
    );
    assert_eq!(fake.playback_stop_count(), 0);
    let stereo = fake.playback_frames();
    let total_frames = stereo.len() / 2;
    assert!(peak_abs_range(&stereo, 0, total_frames) > 0.05);
    assert_eq!(stereo[stereo.len() - 1], 0.0);
    assert_eq!(stereo[stereo.len() - 2], 0.0);
}

#[cfg(unix)]
#[test]
fn compute_onset_envelope_falls_back_to_ffmpeg_for_non_flac() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("maple-metro-ffmpeg-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let m4a_path = dir.join("drums.m4a");
    std::fs::write(&m4a_path, b"fake-m4a").expect("write fake m4a");

    // Emit 4 seconds of 48 kHz stereo PCM with sharp impulses every 0.50 s (120 BPM).
    let fake_script = r#"#!/usr/bin/env python3
import struct, sys
sr = 48000
total_frames = sr * 4
chunk = 4800
for base in range(0, total_frames, chunk):
    buf = bytearray()
    for i in range(base, min(base + chunk, total_frames)):
        pos_in_beat = i % (sr // 2)
        v = 0.8 if pos_in_beat < 240 else 0.0
        buf.extend(struct.pack("<2f", v, v))
    sys.stdout.buffer.write(buf)
sys.stdout.buffer.flush()
"#;
    crate::ffmpeg_decoder::with_fake_ffmpeg(fake_script, || {
        let (env, hop_s) = compute_onset_envelope(&m4a_path).expect("onset env via ffmpeg");
        assert!((hop_s - 0.01).abs() < 1e-6, "hop_s={hop_s}");
        assert_eq!(env.len(), 400);
        let max_peak = env.iter().copied().fold(0.0f32, f32::max);
        assert!(max_peak > 0.99, "expected normalized peak, got {max_peak}");
        let beats = track_beats_from_onset_envelope(&env, hop_s);
        assert!(
            beats.len() >= 2,
            "expected at least 2 tracked beats, got {}",
            beats.len()
        );
        let mut dts: Vec<f64> = beats
            .windows(2)
            .map(|w| w[1].time_s - w[0].time_s)
            .collect();
        dts.sort_by(|a, b| a.total_cmp(b));
        let med = dts[dts.len() / 2];
        assert!(
            (med - 0.50).abs() < 0.03,
            "expected ~0.50s period, got {med}"
        );
    });

    let fail_script = "#!/usr/bin/env bash\necho \"decode failure\" >&2\nexit 12\n";
    crate::ffmpeg_decoder::with_fake_ffmpeg(fail_script, || {
        let err = compute_onset_envelope(&m4a_path).expect_err("expected ffmpeg error");
        assert!(err.contains("decode failure"), "{err}");
    });

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn compute_onset_envelope_uses_claxon_fast_path_for_flac() {
    use flacenc::component::BitRepr;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("maple-metro-flac-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let flac_path = dir.join("drums.flac");
    let frames = SR as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let v = if (i % 24_000) < 480 { 24_000 } else { 0 };
        samples.push(v);
        samples.push(v);
    }
    let cfg = flacenc::config::Encoder::default();
    let verified = flacenc::error::Verify::into_verified(cfg).expect("verify config");
    let source = flacenc::source::MemSource::from_samples(&samples, 2, 16, SR as usize);
    let stream =
        flacenc::encode_with_fixed_block_size(&verified, source, 1024).expect("encode flac");
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).expect("serialize flac");
    std::fs::write(&flac_path, sink.as_slice()).expect("write flac");

    let fail_script = "#!/usr/bin/env bash\necho \"ffmpeg must not run for flac\" >&2\nexit 99\n";
    crate::ffmpeg_decoder::with_fake_ffmpeg(fail_script, || {
        let (env, hop_s) = compute_onset_envelope(&flac_path).expect("flac fast path");
        assert!((hop_s - 0.01).abs() < 1e-6, "hop_s={hop_s}");
        assert!(env.len() >= 90, "env len={}", env.len());
        let max_peak = env.iter().copied().fold(0.0f32, f32::max);
        assert!(max_peak > 0.99, "expected normalized peak, got {max_peak}");
    });

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compute_onset_envelope_consumes_unified_audio_codec_seam() {
    let codec = crate::audio_codec::FakeAudioCodec::new();
    let path = Path::new("virtual/drums.opus");
    let frames = SR as usize * 2;
    let mut pcm = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let v = if (i % 24_000) < 480 { 0.8f32 } else { 0.0 };
        pcm.push(v);
        pcm.push(v);
    }
    codec.insert_stereo_track(path, pcm, SR);
    let (env, hop_s) =
        compute_onset_envelope_with_codec(path, &codec).expect("onset via FakeAudioCodec");
    assert!((hop_s - 0.01).abs() < 1e-6);
    assert_eq!(env.len(), 200);
    let max_peak = env.iter().copied().fold(0.0f32, f32::max);
    assert!(max_peak > 0.99);
    assert_eq!(codec.opened_specs().len(), 1);
    assert_eq!(codec.opened_specs()[0].path, path);
}

#[test]
fn play_metronome_with_adapters_emits_finished_event_and_resumes_clock() {
    let clock = Arc::new(FakeMetronomeClock::default());
    let fake_io = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
    let fake_codec = Arc::new(crate::audio_codec::FakeAudioCodec::new());
    let settings = Arc::new(AudioMixSettings::default());
    let metro = PlayMetronome::with_adapters(clock.clone(), settings, fake_io, fake_codec);

    let finished = Arc::new(Mutex::new(None));
    let finished_cb = finished.clone();
    metro.set_on_count_in_event(move |ev| {
        if let CountInEvent::Finished { pos_s, playing } = ev {
            *finished_cb.lock().unwrap() = Some((pos_s, playing));
        }
    });

    let plan = crate::count_in::BeatSource::common_time(120.0).plan(10.0, 10.0, true, 4.0, None);
    metro.start_loop_count_in(plan);

    assert!(crate::util::wait_until(
        std::time::Duration::from_secs(2),
        || finished.lock().unwrap().is_some(),
    ));
    assert!(clock.resume_calls() >= 1);
    assert!(finished.lock().unwrap().unwrap().1);
    metro.stop();
}
