use super::*;
use crate::gp_parser::{TabBeat, TabMeasure, TabNote};

fn make_synthetic_score(num_bars: usize, bpm: f64, pitches: &[i32]) -> TabScore {
    let mut drum_measures = Vec::with_capacity(num_bars);
    let mut bass_measures = Vec::with_capacity(num_bars);
    // Asymmetric beat pattern so onset envelope has a unique lag peak (no 500 ms tie)
    let drum_fracs: &[(f64, i32)] = &[(0.0, 36), (0.25, 38), (0.5, 36), (0.625, 36), (0.75, 38)];
    let bass_fracs: &[(f64, f64)] = &[(0.0, 1.0), (0.25, 1.0), (0.5, 0.5), (0.625, 1.5)];
    for i in 0..num_bars {
        let mut d_beats = Vec::new();
        let mut b_beats = Vec::new();
        for &(frac, d_midi) in drum_fracs {
            d_beats.push(TabBeat {
                start_frac: frac,
                dur_quarters: 0.5,
                rest: false,
                notes: vec![TabNote {
                    string: 0,
                    fret: None,
                    midi: Some(d_midi),
                    label: String::new(),
                    tied: false,
                    dead: false,
                    ghost: false,
                    hopo: String::new(),
                    slide: false,
                    vibrato: false,
                    bend: false,
                    palm_mute: false,
                    retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                }],
                palm_mute: false,
                text: String::new(),
            });
        }
        for (bi, &(frac, dq)) in bass_fracs.iter().enumerate() {
            let midi = pitches[(i * 4 + bi) % pitches.len()];
            b_beats.push(TabBeat {
                start_frac: frac,
                dur_quarters: dq,
                rest: false,
                notes: vec![TabNote {
                    string: 3,
                    fret: Some((midi - 28).max(0)),
                    midi: Some(midi),
                    label: String::new(),
                    tied: false,
                    dead: false,
                    ghost: false,
                    hopo: String::new(),
                    slide: false,
                    vibrato: false,
                    bend: false,
                    palm_mute: false,
                    retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                }],
                palm_mute: false,
                text: String::new(),
            });
        }
        drum_measures.push(TabMeasure {
            index: i,
            bar_number: i as i32 + 1,
            time_num: 4,
            time_den: 4,
            tempo_bpm: bpm,
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats: d_beats,
        });
        bass_measures.push(TabMeasure {
            index: i,
            bar_number: i as i32 + 1,
            time_num: 4,
            time_den: 4,
            tempo_bpm: bpm,
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats: b_beats,
        });
    }
    TabScore {
        title: "Synth".to_string(),
        artist: "Test".to_string(),
        bar_count: num_bars,
        source_path: String::new(),
        parts: vec![
            TabPart {
                index: 0,
                name: "Drums".to_string(),
                is_percussion: true,
                is_fretted: false,
                string_count: 0,
                tuning_midi: Vec::new(),
                tuning_labels: Vec::new(),
                measures: drum_measures,
            },
            TabPart {
                index: 1,
                name: "Bass".to_string(),
                is_percussion: false,
                is_fretted: true,
                string_count: 4,
                tuning_midi: vec![43, 38, 33, 28],
                tuning_labels: vec!["G", "D", "A", "E"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                measures: bass_measures,
            },
        ],
    }
}

fn synth_audio_for_score(
    score: &TabScore,
    time_map: impl Fn(f64) -> f64,
    total_dur_s: f64,
) -> AudioFeatures {
    let total_samples = (total_dur_s * SAMPLE_RATE as f64).ceil() as usize;
    let mut drums = vec![0.0f64; total_samples];
    let mut bass = vec![0.0f64; total_samples];

    let raw = TabTimingMap::raw(score);
    for slot in raw.slots() {
        for beat in &score.parts[0].measures[slot.measure_idx].beats {
            let t = time_map(slot.note_span(beat.start_frac, beat.dur_quarters).0);
            if t < 0.0 {
                continue;
            }
            let s0 = (t * SAMPLE_RATE as f64).round() as usize;
            let dur = (0.045 * SAMPLE_RATE as f64) as usize;
            let freq = if beat.notes[0].midi == Some(36) {
                110.0
            } else {
                1800.0
            };
            for k in 0..dur {
                if s0 + k >= total_samples {
                    break;
                }
                let env = (-(k as f64) / (0.008 * SAMPLE_RATE as f64)).exp();
                let osc = (2.0 * PI * freq * k as f64 / SAMPLE_RATE as f64).sin();
                drums[s0 + k] += 0.8 * env * osc;
            }
        }
        for beat in &score.parts[1].measures[slot.measure_idx].beats {
            let midi = beat.notes[0].midi.unwrap_or(40) as f64;
            let freq = 440.0 * 2.0f64.powf((midi - 69.0) / 12.0);
            let (start, end) = slot.note_span(beat.start_frac, beat.dur_quarters);
            let t0 = time_map(start);
            let t1 = time_map(end);
            if t1 <= 0.0 {
                continue;
            }
            let s0 = (t0.max(0.0) * SAMPLE_RATE as f64).round() as usize;
            let s1 = (t1.max(0.0) * SAMPLE_RATE as f64).round() as usize;
            for (k, sample) in bass
                .iter_mut()
                .enumerate()
                .take(s1.min(total_samples))
                .skip(s0)
            {
                let dt = (k - s0) as f64 / SAMPLE_RATE as f64;
                let atk = (dt / 0.004).min(1.0);
                let dec = (-dt / 0.25).exp();
                let sig = (2.0 * PI * freq * dt).sin()
                    + 0.45 * (2.0 * PI * 2.0 * freq * dt).sin()
                    + 0.2 * (2.0 * PI * 3.0 * freq * dt).sin();
                *sample += 0.55 * atk * dec * sig;
            }
        }
    }

    let drums_feat = extract_channel_features_from_mono(&drums, None);
    let bass_feat = extract_channel_features_from_mono(&bass, Some(BAND_BASS));
    AudioFeatures {
        duration_s: total_dur_s,
        full: None,
        drums: Some(drums_feat),
        bass: Some(bass_feat),
        guitar: None,
    }
}

#[test]
fn fft_recovers_known_sine_frequency() {
    let n = 1024usize;
    let sr = 4000.0;
    let target_bin = 64usize;
    let freq = target_bin as f64 * sr / n as f64;
    let mut re: Vec<f64> = (0..n)
        .map(|i| (2.0 * PI * freq * i as f64 / sr).sin())
        .collect();
    let mut im = vec![0.0; n];
    fft_in_place(&mut re, &mut im, false);
    let (peak_bin, _) = (0..n / 2)
        .map(|k| (k, (re[k] * re[k] + im[k] * im[k]).sqrt()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert_eq!(peak_bin, target_bin);
}

#[test]
fn verify_sync_passes_when_aligned() {
    let pitches = [
        38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
    ];
    let score = make_synthetic_score(36, 120.0, &pitches);
    let raw = TabTimingMap::raw(&score);
    let audio = synth_audio_for_score(&score, |t| t, 76.0);
    let rep = verify_sync(&audio, &score, &raw, 0.0, &[]);
    assert_eq!(rep.verdict, SyncVerdict::Pass, "report: {rep:?}");
    assert!(rep.median_abs_lag_ms <= 20.0);
}

#[test]
fn verify_sync_maps_audio_windows_back_to_raw_time_through_repeat_anchors() {
    let mut score = make_synthetic_score(4, 120.0, &[38, 41, 43, 40]);
    score.parts[0].measures[0].repeat_start = true;
    score.parts[0].measures[3].repeat_end = 2;
    let raw = TabTimingMap::raw(&score);
    let audio = synth_audio_for_score(&score, |t| 1.5 + t + t.min(8.0) * 0.5, 23.0);
    let anchors = [
        SyncAnchor {
            bar: 1,
            pass: 0,
            time: 1.004,
        },
        SyncAnchor {
            bar: 1,
            pass: 2,
            time: 13.0,
        },
    ];
    let report = verify_sync(&audio, &score, &raw, 0.5, &anchors);
    let first = &report.windows[0];
    // The 8-second first pass spans 1.5..13.5 s, touching the second pass.
    assert_eq!(first.tab_raw_center_s, 4.0);
    assert_eq!((first.bar_start, first.pass_start), (1, 1));
    assert_eq!((first.bar_end, first.pass_end), (1, 2));
    assert_eq!(
        report.sync_anchors[0],
        SyncAnchor {
            bar: 1,
            pass: 1,
            time: 1.0
        }
    );
}

#[test]
fn verify_sync_handles_beats_near_end_of_measure() {
    let pitches = [
        38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
    ];
    let mut score = make_synthetic_score(36, 120.0, &pitches);
    for (bar_idx, start_frac) in [(0usize, 0.984375), (1, 0.999), (2, 1.0)] {
        score.parts[1].measures[bar_idx].beats.push(TabBeat {
            start_frac,
            dur_quarters: 0.0625,
            rest: false,
            notes: vec![TabNote {
                string: 3,
                fret: Some(10),
                midi: Some(38),
                label: String::new(),
                tied: false,
                dead: false,
                ghost: false,
                hopo: String::new(),
                slide: false,
                vibrato: false,
                bend: false,
                palm_mute: false,
                retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
            }],
            palm_mute: false,
            text: String::new(),
        });
    }
    let raw = TabTimingMap::raw(&score);
    let audio = synth_audio_for_score(&score, |t| t, 76.0);
    let rep = verify_sync(&audio, &score, &raw, 0.0, &[]);
    assert_eq!(rep.verdict, SyncVerdict::Pass, "report: {rep:?}");
    assert!(rep.median_abs_lag_ms <= 20.0);
}

#[test]
fn verify_sync_fails_and_calibrates_constant_offset() {
    let pitches = [
        38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
    ];
    let score = make_synthetic_score(36, 120.0, &pitches);
    let raw = TabTimingMap::raw(&score);
    let audio = synth_audio_for_score(&score, |t| t + 1.45, 78.0);
    let cal = calibrate_sync(&audio, &score, &raw, 0.0, &[], 10.0);
    assert!(
        matches!(cal.initial_report.verdict, SyncVerdict::Fail(_)),
        "initial should fail: {:?}",
        cal.initial_report.verdict
    );
    assert_eq!(
        cal.calibrated_report.verdict,
        SyncVerdict::Pass,
        "calibrated report: {:?}",
        cal.calibrated_report
    );
    assert!(
        (cal.calibrated_offset - 1.45).abs() <= 0.03,
        "expected ~1.45s, got {}",
        cal.calibrated_offset
    );
    assert!(cal.calibrated_sync_anchors.is_empty());
}

#[test]
fn verify_sync_fails_and_calibrates_intro_plus_tempo_drift() {
    let pitches = [
        38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40, 33, 36, 40, 38, 45, 43, 41,
    ];
    let score = make_synthetic_score(48, 120.0, &pitches);
    let raw = TabTimingMap::raw(&score);
    // +3.50 s intro plus 1.8% slower live tempo
    let audio = synth_audio_for_score(&score, |t| 3.50 + t * 1.018, 104.0);
    let cal = calibrate_sync(&audio, &score, &raw, 0.0, &[], 10.0);
    assert_eq!(
        cal.calibrated_report.verdict,
        SyncVerdict::Pass,
        "calibrated report: {:?}",
        cal.calibrated_report
    );
    assert!(
        !cal.calibrated_sync_anchors.is_empty(),
        "drift should produce sync anchors"
    );
    assert!(
        (cal.calibrated_sync_anchors[0].time - 3.50).abs() <= 0.08,
        "bar 1 anchor expected ~3.50s, got {:?}",
        cal.calibrated_sync_anchors[0]
    );
}

#[test]
fn verify_sync_fails_on_half_beat_shift() {
    let pitches = [
        38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
    ];
    let score = make_synthetic_score(36, 120.0, &pitches);
    let raw = TabTimingMap::raw(&score);
    let audio = synth_audio_for_score(&score, |t| t + 0.25, 76.0);
    let rep = verify_sync(&audio, &score, &raw, 0.0, &[]);
    assert_eq!(
        rep.verdict,
        SyncVerdict::Fail(FailReason::NeedsOffset),
        "report: {rep:?}"
    );
}

#[test]
fn verify_sync_fails_on_pitch_mismatch() {
    let pitches_a = [
        28, 31, 33, 35, 28, 31, 36, 33, 29, 32, 34, 36, 28, 33, 35, 31,
    ];
    let pitches_b = [
        34, 37, 39, 41, 34, 37, 42, 39, 35, 38, 40, 42, 34, 39, 41, 37,
    ];
    let score_a = make_synthetic_score(36, 120.0, &pitches_a);
    let score_b = make_synthetic_score(36, 120.0, &pitches_b);
    let raw_a = TabTimingMap::raw(&score_a);
    let audio_b = synth_audio_for_score(&score_b, |t| t, 76.0);
    let rep = verify_sync(&audio_b, &score_a, &raw_a, 0.0, &[]);
    assert_eq!(
        rep.verdict,
        SyncVerdict::Fail(FailReason::PitchMismatch),
        "report: {rep:?}"
    );
}

#[test]
fn verify_sync_fails_on_structural_jump() {
    let pitches = [
        38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
    ];
    let score = make_synthetic_score(48, 120.0, &pitches);
    let raw = TabTimingMap::raw(&score);
    // Sudden +4.7 s jump halfway through song
    let audio = synth_audio_for_score(&score, |t| if t < 48.0 { t } else { t + 4.7 }, 104.0);
    let rep = verify_sync(&audio, &score, &raw, 0.0, &[]);
    assert_eq!(
        rep.verdict,
        SyncVerdict::Fail(FailReason::StructuralMismatch),
        "report: {rep:?}"
    );
}

#[test]
fn classify_bass_part_matches_unnamed_four_string_low_tuning() {
    let mark_damon = TabPart {
        index: 3,
        name: "Mark Damon".to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: 4,
        tuning_midi: vec![43, 38, 33, 28],
        tuning_labels: vec!["G", "D", "A", "E"]
            .into_iter()
            .map(String::from)
            .collect(),
        measures: Vec::new(),
    };
    assert_eq!(classify_part_role(&mark_damon), PartRole::Bass);

    let guitar = TabPart {
        index: 0,
        name: "Lead".to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: 6,
        tuning_midi: vec![64, 59, 55, 50, 45, 40],
        tuning_labels: vec!["E", "B", "G", "D", "A", "E"]
            .into_iter()
            .map(String::from)
            .collect(),
        measures: Vec::new(),
    };
    assert_eq!(classify_part_role(&guitar), PartRole::Guitar);
}

#[test]
fn cli_help_mentions_maple_command() {
    let err = match parse_cli_opts(&["--help".to_string()]) {
        Ok(_) => panic!("--help should return usage"),
        Err(e) => e,
    };
    assert!(
        err.contains("Usage: maple tab-sync"),
        "expected maple usage, got: {err}"
    );
    assert!(
        err.contains("[--force]"),
        "expected [--force] in usage, got: {err}"
    );
}

#[test]
fn cli_force_requires_apply_and_parses_with_apply() {
    let s = |vals: &[&str]| vals.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();

    for bad_args in [
        vec!["schism", "--force"],
        vec!["schism", "--calibrate", "--force"],
    ] {
        let err = parse_cli_opts(&s(&bad_args))
            .err()
            .expect("--force without --apply should fail");
        assert!(
            err.contains("--force") && err.contains("--apply"),
            "unexpected error for {bad_args:?}: {err}"
        );
        let mut out = Vec::new();
        let mut err_buf = Vec::new();
        let notified = std::cell::RefCell::new(Vec::<Option<String>>::new());
        let rc = run_tab_sync_with_deps(
            &s(&bad_args),
            &crate::audio_codec::FakeAudioCodec::new(),
            &Vec::new,
            &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
            &mut out,
            &mut err_buf,
        );
        assert_eq!(rc, 2);
        assert!(notified.borrow().is_empty());
        assert!(
            String::from_utf8(err_buf)
                .unwrap()
                .contains("--force requires --apply")
        );
    }

    let opts = parse_cli_opts(&s(&["schism", "--apply", "--force"]))
        .expect("--apply --force should parse");
    assert!(opts.apply);
    assert!(opts.calibrate);
    assert!(opts.force);
}

fn mk_tab_sync_test_dir(label: &str) -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "maple-tab-sync-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write_minimal_gp_with_parts(path: &Path) {
    use std::io::Write as _;
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<GPIF>
  <Score><Title>Schism</Title><Artist>Tool</Artist></Score>
  <MasterTrack><Tracks>0 1</Tracks></MasterTrack>
  <MasterBars>
    <MasterBar><Time>4/4</Time><Bars>0 1</Bars></MasterBar>
  </MasterBars>
  <Tracks>
    <Track id="0">
      <Name>Bass</Name>
      <Staves>
        <Staff>
          <Properties>
            <Property name="Tuning"><Pitches>28 33 38 43</Pitches></Property>
          </Properties>
        </Staff>
      </Staves>
    </Track>
    <Track id="1">
      <Name>Drums</Name>
      <InstrumentSet><Type>drumKit</Type></InstrumentSet>
    </Track>
  </Tracks>
  <Bars>
    <Bar id="0"><Voices>0</Voices></Bar>
    <Bar id="1"><Voices>1</Voices></Bar>
  </Bars>
  <Voices>
    <Voice id="0"><Beats></Beats></Voice>
    <Voice id="1"><Beats></Beats></Voice>
  </Voices>
  <Beats></Beats>
  <Rhythms></Rhythms>
</GPIF>"#;
    let file = std::fs::File::create(path).unwrap();
    let mut zw = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    zw.start_file("Content/score.gpif", opts).unwrap();
    zw.write_all(xml.as_bytes()).unwrap();
    zw.finish().unwrap();
}

fn make_stub_report(verdict: SyncVerdict) -> SyncReport {
    SyncReport {
        verdict,
        offset: 0.25,
        sync_anchors: vec![SyncAnchor {
            bar: 1,
            pass: 1,
            time: 0.25,
        }],
        has_pitched_parts: true,
        global_chroma_cos: 0.85,
        global_chroma_z: 9.9,
        detected_semitone_shift: 0,
        active_windows: 10,
        confident_windows: 7,
        confident_ratio: 0.7,
        median_abs_lag_ms: 25.0,
        median_signed_lag_ms: 0.0,
        p90_abs_lag_ms: 120.0,
        max_abs_lag_ms: 770.0,
        max_adjacent_jump_ms: 770.0,
        median_onset_snr: 4.5,
        windows: Vec::new(),
    }
}

fn seed_tab_sync_fixture(
    label: &str,
) -> (
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
    TabScore,
    Vec<PresetInfo>,
) {
    let dir = mk_tab_sync_test_dir(label);
    let songs_dir = dir.join("songs");
    std::fs::create_dir_all(songs_dir.join("schism")).unwrap();
    let songs_file = dir.join("songs.json");
    std::fs::write(
        &songs_file,
        serde_json::to_string_pretty(&json!({
            "preset_links": {
                "bass-standalone": ["schism"],
                "bass-m1": ["schism"],
                "bass-m2": ["schism"],
                "guitar-standalone": ["schism"]
            },
            "preset_tab_parts": {
                "legacy-top": 9,
                "pneuma": { "other": 4 },
                "schism": {
                    "bass-standalone": 7,
                    "guitar-standalone": 5
                }
            },
            "songs": [{
                "slug": "schism",
                "title": "Schism",
                "preset_sets": [{
                    "id": "bass-set",
                    "label": "Schism Bass Set",
                    "instrument": "bass",
                    "members": ["bass-m1", "bass-m2"],
                    "origin": "manual"
                }],
                "tabs": { "file": "" }
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let src_tab = dir.join("schism-src.gp");
    write_minimal_gp_with_parts(&src_tab);
    let score = gp_parser::parse_tab_file(&src_tab).expect("parse fixture gp");
    let presets = vec![
        PresetInfo {
            uuid: "bass-standalone".to_string(),
            name: "Schism Bass".to_string(),
            bank: "My Bass".to_string(),
        },
        PresetInfo {
            uuid: "bass-m1".to_string(),
            name: "Schism Bass A".to_string(),
            bank: "My Bass".to_string(),
        },
        PresetInfo {
            uuid: "bass-m2".to_string(),
            name: "Schism Bass B".to_string(),
            bank: "My Bass".to_string(),
        },
        PresetInfo {
            uuid: "guitar-standalone".to_string(),
            name: "Schism Guitar".to_string(),
            bank: "My Guitar".to_string(),
        },
    ];
    (dir, songs_dir, songs_file, src_tab, score, presets)
}

#[test]
fn finalize_calibration_matrix_covers_force_verdicts_json_stderr_and_preset_parts() {
    let cases = [
        // (label, apply, force, json_out, verdict, expect_rc, expect_applied, expect_forced, expect_warn)
        (
            "no_force_structural",
            true,
            false,
            true,
            SyncVerdict::Fail(FailReason::StructuralMismatch),
            1,
            false,
            false,
            false,
        ),
        (
            "force_structural_json",
            true,
            true,
            true,
            SyncVerdict::Fail(FailReason::StructuralMismatch),
            0,
            true,
            true,
            true,
        ),
        (
            "force_structural_human",
            true,
            true,
            false,
            SyncVerdict::Fail(FailReason::StructuralMismatch),
            0,
            true,
            true,
            true,
        ),
        (
            "force_pass_json",
            true,
            true,
            true,
            SyncVerdict::Pass,
            0,
            true,
            false,
            false,
        ),
        (
            "force_pitch_human",
            true,
            true,
            false,
            SyncVerdict::Fail(FailReason::PitchMismatch),
            1,
            false,
            false,
            false,
        ),
        (
            "force_needs_offset_json",
            true,
            true,
            true,
            SyncVerdict::Fail(FailReason::NeedsOffset),
            1,
            false,
            false,
            false,
        ),
        (
            "force_needs_anchors_human",
            true,
            true,
            false,
            SyncVerdict::Fail(FailReason::NeedsAnchors),
            1,
            false,
            false,
            false,
        ),
    ];

    for (
        label,
        apply,
        force,
        json_out,
        verdict,
        expect_rc,
        expect_applied,
        expect_forced,
        expect_warn,
    ) in cases
    {
        let (dir, songs_dir, songs_file, src_tab, score, presets) = seed_tab_sync_fixture(label);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());
        let opts = CliOpts {
            slug: "schism".to_string(),
            tab_path: Some(src_tab.clone()),
            part_arg: Some("0".to_string()),
            calibrate: true,
            apply,
            force,
            json_out,
            max_offset_s: DEFAULT_MAX_OFFSET_S,
            songs_dir: songs_dir.clone(),
            songs_file: songs_file.clone(),
        };
        let cal = CalibrationReport {
            initial_report: make_stub_report(SyncVerdict::Fail(FailReason::NeedsOffset)),
            calibrated_offset: 0.25,
            calibrated_sync_anchors: vec![SyncAnchor {
                bar: 1,
                pass: 1,
                time: 0.25,
            }],
            calibrated_report: make_stub_report(verdict),
        };
        let load_presets = || presets.clone();
        let target = CalibrationTarget {
            tab_path: &src_tab,
            score: &score,
            resolved_part: Some(0),
            load_presets: &load_presets,
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let notified = std::cell::RefCell::new(Vec::<Option<String>>::new());
        let rc = finalize_calibration(
            &opts,
            &mut catalog,
            &target,
            &cal,
            &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
            &mut out,
            &mut err,
        );
        let stdout = String::from_utf8(out).unwrap();
        let stderr = String::from_utf8(err).unwrap();

        assert_eq!(
            rc, expect_rc,
            "case {label}: stdout={stdout} stderr={stderr}"
        );
        let expected_notifications = if expect_applied {
            vec![Some("schism".to_string())]
        } else {
            vec![]
        };
        assert_eq!(
            *notified.borrow(),
            expected_notifications,
            "case {label}: unexpected reload notifications"
        );
        assert_eq!(
            stderr.contains("--force"),
            expect_warn,
            "case {label}: unexpected stderr={stderr:?}"
        );

        if json_out {
            let parsed: serde_json::Value = serde_json::from_str(&stdout)
                .unwrap_or_else(|e| panic!("case {label}: invalid json stdout: {e}: {stdout}"));
            assert_eq!(parsed["applied"], expect_applied, "case {label}");
            assert_eq!(parsed["forced"], expect_forced, "case {label}");
            match verdict {
                SyncVerdict::Pass => assert_eq!(parsed["calibrated"]["verdict"], "pass"),
                SyncVerdict::Fail(r) => {
                    assert_eq!(parsed["calibrated"]["verdict"], "fail");
                    assert_eq!(parsed["calibrated"]["reason"], r.as_str());
                }
            }
        } else if apply && !expect_applied && force {
            assert!(
                stdout.contains("--force only overrides structural_mismatch"),
                "case {label}: expected explanation in stdout: {stdout}"
            );
        }

        let imported_tab = songs_dir.join("schism/tab.gp");
        let disk: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&songs_file).unwrap()).unwrap();
        if expect_applied {
            assert!(
                imported_tab.is_file(),
                "case {label}: tab.gp should be imported"
            );
            assert_eq!(disk["songs"][0]["tabs"]["default_part"], 0, "case {label}");
            assert_eq!(disk["songs"][0]["tabs"]["offset"], 0.25, "case {label}");
            assert_eq!(
                disk["preset_tab_parts"]["schism"]["bass-standalone"], 0,
                "case {label}"
            );
            assert_eq!(
                disk["preset_tab_parts"]["schism"]["bass-set"], 0,
                "case {label}"
            );
            assert_eq!(
                disk["preset_tab_parts"]["schism"]["guitar-standalone"], 5,
                "case {label}"
            );
            assert!(
                disk["preset_tab_parts"]["schism"].get("bass-m1").is_none(),
                "case {label}"
            );
            assert_eq!(disk["preset_tab_parts"]["legacy-top"], 9, "case {label}");
            assert_eq!(
                disk["preset_tab_parts"]["pneuma"]["other"], 4,
                "case {label}"
            );
        } else {
            assert!(
                !imported_tab.exists(),
                "case {label}: tab.gp must not be written"
            );
            assert_eq!(
                disk["preset_tab_parts"]["schism"]["bass-standalone"], 7,
                "case {label}"
            );
            assert!(
                disk["preset_tab_parts"]["schism"].get("bass-set").is_none(),
                "case {label}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn finalize_calibration_skips_preset_parts_for_percussion_and_supports_bias_fallback() {
    // Percussion part updates default_part but leaves preset_tab_parts untouched.
    let (dir_p, songs_dir_p, songs_file_p, src_tab_p, score_p, presets_p) =
        seed_tab_sync_fixture("percussion_part");
    let mut catalog_p = SongCatalog::new(songs_file_p.clone(), songs_dir_p.clone());
    let opts_p = CliOpts {
        slug: "schism".to_string(),
        tab_path: Some(src_tab_p.clone()),
        part_arg: Some("1".to_string()),
        calibrate: true,
        apply: true,
        force: false,
        json_out: true,
        max_offset_s: DEFAULT_MAX_OFFSET_S,
        songs_dir: songs_dir_p,
        songs_file: songs_file_p.clone(),
    };
    let cal_p = CalibrationReport {
        initial_report: make_stub_report(SyncVerdict::Pass),
        calibrated_offset: 0.25,
        calibrated_sync_anchors: vec![],
        calibrated_report: make_stub_report(SyncVerdict::Pass),
    };
    let load_presets_p = || presets_p.clone();
    let target_p = CalibrationTarget {
        tab_path: &src_tab_p,
        score: &score_p,
        resolved_part: Some(1),
        load_presets: &load_presets_p,
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let rc = finalize_calibration(
        &opts_p,
        &mut catalog_p,
        &target_p,
        &cal_p,
        &|_| {},
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 0);
    let disk_p: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&songs_file_p).unwrap()).unwrap();
    assert_eq!(disk_p["songs"][0]["tabs"]["default_part"], 1);
    assert_eq!(disk_p["preset_tab_parts"]["schism"]["bass-standalone"], 7);
    assert!(
        disk_p["preset_tab_parts"]["schism"]
            .get("bass-set")
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir_p);

    // Empty preset slice (BIAS absent) still updates matching-instrument preset_sets.
    let (dir_f, songs_dir_f, songs_file_f, src_tab_f, score_f, _) =
        seed_tab_sync_fixture("bias_absent_fallback");
    let mut catalog_f = SongCatalog::new(songs_file_f.clone(), songs_dir_f.clone());
    let opts_f = CliOpts {
        slug: "schism".to_string(),
        tab_path: Some(src_tab_f.clone()),
        part_arg: Some("0".to_string()),
        calibrate: true,
        apply: true,
        force: true,
        json_out: true,
        max_offset_s: DEFAULT_MAX_OFFSET_S,
        songs_dir: songs_dir_f,
        songs_file: songs_file_f.clone(),
    };
    let cal_f = CalibrationReport {
        initial_report: make_stub_report(SyncVerdict::Fail(FailReason::StructuralMismatch)),
        calibrated_offset: 0.25,
        calibrated_sync_anchors: vec![],
        calibrated_report: make_stub_report(SyncVerdict::Fail(FailReason::StructuralMismatch)),
    };
    let target_f = CalibrationTarget {
        tab_path: &src_tab_f,
        score: &score_f,
        resolved_part: Some(0),
        load_presets: &Vec::new,
    };
    let mut out_f = Vec::new();
    let mut err_f = Vec::new();
    let rc_f = finalize_calibration(
        &opts_f,
        &mut catalog_f,
        &target_f,
        &cal_f,
        &|_| {},
        &mut out_f,
        &mut err_f,
    );
    assert_eq!(rc_f, 0);
    let disk_f: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&songs_file_f).unwrap()).unwrap();
    assert_eq!(disk_f["preset_tab_parts"]["schism"]["bass-set"], 0);
    assert_eq!(disk_f["preset_tab_parts"]["schism"]["bass-standalone"], 7);
    let _ = std::fs::remove_dir_all(&dir_f);
}

#[test]
fn extract_audio_features_decodes_lossless_and_lossy_via_audio_codec() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "maple-tab-sync-codec-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let flac_path = dir.join("full.flac");
    let opus_path = dir.join("drums.opus");
    std::fs::write(&flac_path, b"placeholder").expect("write flac placeholder");
    std::fs::write(&opus_path, b"placeholder").expect("write opus placeholder");

    let frames = SAMPLE_RATE as usize; // 1.0s
    let mut stereo = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let v = if (i % 12_000) < 240 { 0.8f32 } else { 0.0 };
        stereo.push(v);
        stereo.push(v);
    }
    let fake = crate::audio_codec::FakeAudioCodec::new();
    fake.insert_stereo_track(&flac_path, stereo.clone(), SAMPLE_RATE);
    fake.insert_stereo_track(&opus_path, stereo, SAMPLE_RATE);

    let mut tracks = BTreeMap::new();
    tracks.insert("full".to_string(), flac_path.clone());
    tracks.insert("drums".to_string(), opus_path.clone());

    let feats = extract_audio_features_from_tracks_with_codec(&tracks, &fake)
        .expect("extract features via FakeAudioCodec");
    assert!((feats.duration_s - 1.0).abs() < 1e-6);
    assert!(feats.full.is_some());
    assert!(feats.drums.is_some());
    assert_eq!(fake.opened_specs().len(), 2);
    assert_eq!(fake.opened_specs()[0].path, flac_path);
    assert_eq!(fake.opened_specs()[1].path, opus_path);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finalize_calibration_does_not_notify_on_persistence_error_and_verify_skips_notify() {
    // 1. Persistence error (missing tab source during apply) must not notify.
    let (dir, songs_dir, songs_file, src_tab, score, _presets) =
        seed_tab_sync_fixture("notify_persist_err");
    let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());
    let missing_tab = dir.join("missing.gp");
    let opts = CliOpts {
        slug: "schism".to_string(),
        tab_path: Some(missing_tab.clone()),
        part_arg: Some("0".to_string()),
        calibrate: true,
        apply: true,
        force: false,
        json_out: true,
        max_offset_s: DEFAULT_MAX_OFFSET_S,
        songs_dir: songs_dir.clone(),
        songs_file: songs_file.clone(),
    };
    let cal = CalibrationReport {
        initial_report: make_stub_report(SyncVerdict::Fail(FailReason::NeedsOffset)),
        calibrated_offset: 0.25,
        calibrated_sync_anchors: vec![],
        calibrated_report: make_stub_report(SyncVerdict::Pass),
    };
    let target = CalibrationTarget {
        tab_path: &missing_tab,
        score: &score,
        resolved_part: Some(0),
        load_presets: &Vec::new,
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let notified = std::cell::RefCell::new(Vec::<Option<String>>::new());
    let rc = finalize_calibration(
        &opts,
        &mut catalog,
        &target,
        &cal,
        &|slug| notified.borrow_mut().push(slug.map(str::to_string)),
        &mut out,
        &mut err,
    );
    assert_eq!(rc, 2);
    assert!(notified.borrow().is_empty());

    // 2. Verify mode (no --calibrate / --apply) must not notify.
    let full_wav = songs_dir.join("schism/full.flac");
    std::fs::write(&full_wav, b"placeholder").expect("write full track placeholder");
    let fake = crate::audio_codec::FakeAudioCodec::new();
    fake.insert_stereo_track(
        &full_wav,
        vec![0.0f32; SAMPLE_RATE as usize * 2],
        SAMPLE_RATE,
    );

    let s = |vals: &[&str]| vals.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();
    let songs_dir_str = songs_dir.to_string_lossy().into_owned();
    let songs_file_str = songs_file.to_string_lossy().into_owned();
    let tab_str = src_tab.to_string_lossy().into_owned();
    let mut v_out = Vec::new();
    let mut v_err = Vec::new();
    let v_notified = std::cell::RefCell::new(Vec::<Option<String>>::new());
    let v_rc = run_tab_sync_with_deps(
        &s(&[
            "schism",
            "--tab",
            &tab_str,
            "--songs-dir",
            &songs_dir_str,
            "--songs-file",
            &songs_file_str,
            "--json",
        ]),
        &fake,
        &Vec::new,
        &|slug| v_notified.borrow_mut().push(slug.map(str::to_string)),
        &mut v_out,
        &mut v_err,
    );
    assert!(v_rc == 0 || v_rc == 1, "unexpected verify rc={v_rc}");
    assert!(v_notified.borrow().is_empty());
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8(v_out).unwrap()).expect("valid json stdout");
    assert_eq!(parsed["slug"], "schism");
    assert!(v_err.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}
