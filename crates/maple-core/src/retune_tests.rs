use super::*;
use crate::gp_parser::{TabBeat, TabMeasure};

fn mk_note(string: usize, fret: i32, midi: i32) -> TabNote {
    TabNote {
        string,
        fret: Some(fret),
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
        retune_status: RetuneNoteStatus::Normal,
    }
}

fn mk_beat(start_frac: f64, dur_quarters: f64, notes: Vec<TabNote>) -> TabBeat {
    TabBeat {
        start_frac,
        dur_quarters,
        rest: notes.is_empty(),
        notes,
        palm_mute: false,
        text: String::new(),
    }
}

fn mk_part(tuning_midi: Vec<i32>, measures: Vec<TabMeasure>) -> TabPart {
    let labels = tuning_labels_high_to_low(&tuning_midi);
    TabPart {
        index: 0,
        name: "Test Part".to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: tuning_midi.len(),
        tuning_midi,
        tuning_labels: labels,
        measures,
    }
}

fn mk_measure(index: usize, beats: Vec<TabBeat>) -> TabMeasure {
    TabMeasure {
        index,
        bar_number: index as i32 + 1,
        time_num: 4,
        time_den: 4,
        tempo_bpm: 120.0,
        tempo_changes: Vec::new(),
        repeat_start: false,
        repeat_end: 0,
        alt_endings: Vec::new(),
        section: String::new(),
        beats,
    }
}

#[test]
fn e_standard_bass_to_drop_d_preserves_locality_and_pitch() {
    let e_std = vec![43, 38, 33, 28];
    let drop_d = vec![43, 38, 33, 26];
    let part = mk_part(
        e_std,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 1.0, vec![mk_note(3, 0, 28)]), // E1 -> D string fret 2
                mk_beat(0.25, 1.0, vec![mk_note(3, 3, 31)]), // G1 -> D string fret 5
                mk_beat(0.5, 1.0, vec![mk_note(2, 2, 35)]), // B1 -> A string fret 2
            ],
        )],
    );
    let req = RetuneRequest {
        target_tuning_midi: drop_d.clone(),
        transpose_semitones: 0,
        fold_octaves: false,
    };
    let (out, report) = retune_part(&part, &req);
    assert!(report.is_clean());
    assert_eq!(out.tuning_midi, drop_d);
    assert_eq!(out.tuning_labels, vec!["G", "D", "A", "D"]);

    let n0 = &out.measures[0].beats[0].notes[0];
    let n1 = &out.measures[0].beats[1].notes[0];
    let n2 = &out.measures[0].beats[2].notes[0];
    assert_eq!((n0.string, n0.fret), (3, Some(2)));
    assert_eq!((n1.string, n1.fret), (3, Some(5)));
    assert_eq!((n2.string, n2.fret), (2, Some(2)));
    assert_eq!(drop_d[n0.string] + n0.fret.unwrap(), 28);
    assert_eq!(drop_d[n1.string] + n1.fret.unwrap(), 31);
    assert_eq!(drop_d[n2.string] + n2.fret.unwrap(), 35);
}

#[test]
fn drop_d_to_e_standard_flags_out_of_range_and_folds_octaves() {
    let drop_d = vec![43, 38, 33, 26];
    let e_std = vec![43, 38, 33, 28];
    let part = mk_part(
        drop_d,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 1.0, vec![mk_note(3, 0, 26)]), // D1 out of range on E-Std
                mk_beat(0.25, 1.0, vec![mk_note(3, 2, 28)]), // E1 playable
            ],
        )],
    );

    let (out_oor, rep_oor) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: e_std.clone(),
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert_eq!(rep_oor.out_of_range_count, 1);
    assert_eq!(rep_oor.octave_folded_count, 0);
    let n0 = &out_oor.measures[0].beats[0].notes[0];
    assert_eq!(n0.retune_status, RetuneNoteStatus::OutOfRange);
    assert!(n0.fret.is_some()); // never dropped or hidden

    let (out_fold, rep_fold) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: e_std.clone(),
            transpose_semitones: 0,
            fold_octaves: true,
        },
    );
    assert_eq!(rep_fold.out_of_range_count, 0);
    assert_eq!(rep_fold.octave_folded_count, 1);
    let f0 = &out_fold.measures[0].beats[0].notes[0];
    assert_eq!(f0.retune_status, RetuneNoteStatus::OctaveFolded(1));
    assert_eq!(e_std[f0.string] + f0.fret.unwrap(), 38); // D1 + 12 = D2
}

#[test]
fn high_pitch_folds_down_by_octave() {
    let gtr = vec![64, 59, 55, 50, 45, 40];
    let bass = vec![43, 38, 33, 28];
    let part = mk_part(
        gtr,
        vec![mk_measure(
            0,
            vec![mk_beat(0.0, 1.0, vec![mk_note(0, 12, 76)])],
        )], // E5 > 43+24=67
    );
    let (out, rep) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: bass.clone(),
            transpose_semitones: 0,
            fold_octaves: true,
        },
    );
    assert_eq!(rep.octave_folded_count, 1);
    let n = &out.measures[0].beats[0].notes[0];
    assert_eq!(n.retune_status, RetuneNoteStatus::OctaveFolded(-1));
    assert_eq!(bass[n.string] + n.fret.unwrap(), 64);
}

#[test]
fn five_to_four_string_and_seven_to_six_string_align_from_high_string() {
    let bass5 = vec![43, 38, 33, 28, 23];
    let bass4 = vec![43, 38, 33, 28];
    let p5 = mk_part(
        bass5,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 1.0, vec![mk_note(0, 2, 45)]),
                mk_beat(0.25, 1.0, vec![mk_note(4, 0, 23)]), // low B0 out of range
            ],
        )],
    );
    let (o4, r4) = retune_part(
        &p5,
        &RetuneRequest {
            target_tuning_midi: bass4,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert_eq!(o4.string_count, 4);
    assert_eq!(
        (
            o4.measures[0].beats[0].notes[0].string,
            o4.measures[0].beats[0].notes[0].fret
        ),
        (0, Some(2))
    );
    assert_eq!(
        o4.measures[0].beats[1].notes[0].retune_status,
        RetuneNoteStatus::OutOfRange
    );
    assert_eq!(r4.out_of_range_count, 1);

    let gtr7 = vec![64, 59, 55, 50, 45, 40, 35];
    let gtr6 = vec![64, 59, 55, 50, 45, 40];
    let p7 = mk_part(
        gtr7,
        vec![mk_measure(
            0,
            vec![mk_beat(0.0, 1.0, vec![mk_note(1, 3, 62)])],
        )],
    );
    let (o6, r6) = retune_part(
        &p7,
        &RetuneRequest {
            target_tuning_midi: gtr6,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert!(r6.is_clean());
    assert_eq!(
        (
            o6.measures[0].beats[0].notes[0].string,
            o6.measures[0].beats[0].notes[0].fret
        ),
        (1, Some(3))
    );
}

#[test]
fn transpose_composes_with_retuning() {
    let e_std = vec![43, 38, 33, 28];
    let drop_d = vec![43, 38, 33, 26];
    let part = mk_part(
        e_std,
        vec![mk_measure(
            0,
            vec![mk_beat(0.0, 1.0, vec![mk_note(3, 0, 28)])],
        )],
    );
    let (out, rep) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: drop_d.clone(),
            transpose_semitones: -2, // E1 - 2 = D1 -> Drop D open string (fret 0)
            fold_octaves: false,
        },
    );
    assert!(rep.is_clean());
    let n = &out.measures[0].beats[0].notes[0];
    assert_eq!((n.string, n.fret), (3, Some(0)));
    assert_eq!(drop_d[n.string] + n.fret.unwrap(), 26);
}

#[test]
fn tied_note_locks_to_previous_string_and_fret() {
    let e_std = vec![43, 38, 33, 28];
    let drop_d = vec![43, 38, 33, 26];
    let mut tied = mk_note(3, 0, 28);
    tied.tied = true;
    let part = mk_part(
        e_std,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 1.0, vec![mk_note(3, 0, 28)]),
                mk_beat(0.25, 1.0, vec![tied]),
            ],
        )],
    );
    let (out, _) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: drop_d,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    let a = &out.measures[0].beats[0].notes[0];
    let b = &out.measures[0].beats[1].notes[0];
    assert_eq!(
        (a.string, a.fret, a.retune_status),
        (b.string, b.fret, b.retune_status)
    );
}

#[test]
fn hopo_gp7_dest_and_gp3_origin_stay_on_same_string_and_recompute_direction() {
    let e_std = vec![43, 38, 33, 28];
    let drop_d = vec![43, 38, 33, 26];
    // GP7 destination-marked pull-off
    let mut dest = mk_note(2, 0, 33);
    dest.hopo = "p".to_string();
    let part_gp7 = mk_part(
        e_std.clone(),
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 0.5, vec![mk_note(2, 2, 35)]),
                mk_beat(0.125, 0.5, vec![dest]),
            ],
        )],
    );
    let (out7, _) = retune_part(
        &part_gp7,
        &RetuneRequest {
            target_tuning_midi: drop_d.clone(),
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert_eq!(
        out7.measures[0].beats[0].notes[0].string,
        out7.measures[0].beats[1].notes[0].string
    );
    assert_eq!(out7.measures[0].beats[1].notes[0].hopo, "p");

    // GP3-5 origin-marked hammer-on
    let mut orig = mk_note(3, 0, 28);
    orig.hopo = "h".to_string();
    let part_gp3 = mk_part(
        e_std,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 0.5, vec![orig]),
                mk_beat(0.125, 0.5, vec![mk_note(3, 2, 30)]),
            ],
        )],
    );
    let (out3, _) = retune_part(
        &part_gp3,
        &RetuneRequest {
            target_tuning_midi: drop_d,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert_eq!(
        out3.measures[0].beats[0].notes[0].string,
        out3.measures[0].beats[1].notes[0].string
    );
    assert_eq!(out3.measures[0].beats[0].notes[0].hopo, "h");
}

#[test]
fn slide_keeps_same_string() {
    let e_std = vec![64, 59, 55, 50, 45, 40];
    let drop_d = vec![64, 59, 55, 50, 45, 38];
    let mut s_orig = mk_note(5, 3, 43);
    s_orig.slide = true;
    let part = mk_part(
        e_std,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 0.5, vec![s_orig]),
                mk_beat(0.125, 0.5, vec![mk_note(5, 5, 45)]),
            ],
        )],
    );
    let (out, _) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: drop_d,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert_eq!(
        out.measures[0].beats[0].notes[0].string,
        out.measures[0].beats[1].notes[0].string
    );
}

#[test]
fn bend_avoids_open_string_and_flags_degraded_bend_when_unavoidable() {
    let e_std = vec![43, 38, 33, 28];
    let drop_d = vec![43, 38, 33, 26];
    let mut bend_a = mk_note(2, 0, 33);
    bend_a.bend = true;
    let mut bend_low_d = mk_note(3, 0, 26);
    bend_low_d.bend = true;
    let part = mk_part(
        e_std,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 1.0, vec![bend_a]), // A1 playable fretted on string 3 fret 7
                mk_beat(0.25, 1.0, vec![bend_low_d]), // D1 ONLY playable open on Drop D
            ],
        )],
    );
    let (out, rep) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: drop_d,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    let n0 = &out.measures[0].beats[0].notes[0];
    let n1 = &out.measures[0].beats[1].notes[0];
    assert!(n0.fret.unwrap() > 0);
    assert_eq!(n0.retune_status, RetuneNoteStatus::Normal);
    assert_eq!(
        (n1.string, n1.fret, n1.retune_status),
        (3, Some(0), RetuneNoteStatus::DegradedBend)
    );
    assert_eq!(rep.degraded_bend_count, 1);
}

#[test]
fn dead_notes_align_and_ghost_notes_keep_flag() {
    let bass5 = vec![43, 38, 33, 28, 23];
    let bass4 = vec![43, 38, 33, 28];
    let mut dead = mk_note(4, 0, 23);
    dead.dead = true;
    let mut ghost = mk_note(2, 5, 38);
    ghost.ghost = true;
    let part = mk_part(
        bass5,
        vec![mk_measure(
            0,
            vec![
                mk_beat(0.0, 0.5, vec![dead]),
                mk_beat(0.125, 0.5, vec![ghost]),
            ],
        )],
    );
    let (out, rep) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: bass4,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert!(rep.is_clean());
    let dn = &out.measures[0].beats[0].notes[0];
    let gn = &out.measures[0].beats[1].notes[0];
    assert!(dn.dead);
    assert_eq!(dn.string, 3);
    assert!(gn.ghost);
}

#[test]
fn dense_chord_preserves_overflow_notes_as_out_of_range() {
    let gtr6 = vec![64, 59, 55, 50, 45, 40];
    let bass4 = vec![43, 38, 33, 28];
    let chord = vec![
        mk_note(0, 0, 43),
        mk_note(1, 0, 40),
        mk_note(2, 0, 38),
        mk_note(3, 0, 33),
        mk_note(4, 0, 28),
    ];
    let part = mk_part(gtr6, vec![mk_measure(0, vec![mk_beat(0.0, 1.0, chord)])]);
    let (out, rep) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: bass4,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    let notes = &out.measures[0].beats[0].notes;
    assert_eq!(notes.len(), 5);
    assert_eq!(rep.out_of_range_count, 1);
}

#[test]
fn rest_and_empty_measure_reset_phrase_transitions() {
    let e_std = vec![43, 38, 33, 28];
    let part = mk_part(
        e_std.clone(),
        vec![
            mk_measure(
                0,
                vec![
                    mk_beat(0.0, 0.5, vec![mk_note(3, 0, 28)]),
                    mk_beat(0.25, 1.0, Vec::new()), // rest >= 1.0
                    mk_beat(0.5, 0.5, vec![mk_note(0, 12, 55)]),
                ],
            ),
            mk_measure(1, Vec::new()), // empty measure
            mk_measure(2, vec![mk_beat(0.0, 1.0, vec![mk_note(3, 2, 30)])]),
        ],
    );
    let (out, rep) = retune_part(
        &part,
        &RetuneRequest {
            target_tuning_midi: e_std,
            transpose_semitones: 0,
            fold_octaves: false,
        },
    );
    assert!(rep.is_clean());
    assert_eq!(out.measures[2].beats[0].notes[0].fret, Some(2));
}

#[test]
fn non_fretted_and_percussion_parts_pass_through_unchanged() {
    let mut drums = mk_part(
        vec![],
        vec![mk_measure(
            0,
            vec![mk_beat(0.0, 1.0, vec![mk_note(0, 0, 36)])],
        )],
    );
    drums.is_percussion = true;
    drums.is_fretted = false;
    let (out, rep) = retune_part(
        &drums,
        &RetuneRequest {
            target_tuning_midi: vec![43, 38, 33, 28],
            transpose_semitones: 2,
            fold_octaves: true,
        },
    );
    assert!(rep.is_clean());
    assert_eq!(out.measures[0].beats[0].notes[0].midi, Some(36));
}

#[test]
fn preset_catalog_formatting_matching_and_bounds() {
    assert_eq!(presets_for_instrument(InstrumentTab::Bass4).len(), 8);
    assert_eq!(presets_for_instrument(InstrumentTab::Bass5).len(), 3);
    assert_eq!(presets_for_instrument(InstrumentTab::Guitar6).len(), 11);
    assert_eq!(presets_for_instrument(InstrumentTab::Guitar7).len(), 2);
    for p in all_presets() {
        assert!(is_valid_tuning(p.tuning_midi), "invalid preset {}", p.name);
    }
    assert_eq!(format_tuning_low_to_high(&[43, 38, 33, 26]), "D A D G");
    assert_eq!(
        format_tuning_low_to_high(&[64, 59, 55, 50, 45, 40]),
        "E B G D A E".split(' ').rev().collect::<Vec<_>>().join(" ")
    );
    assert_eq!(
        match_builtin_preset(&[43, 38, 33, 26]).map(|p| p.name),
        Some("Drop D")
    );
    assert!(!is_valid_tuning(&[43, 38, 33])); // too few
    assert!(!is_valid_tuning(&[64, 59, 55, 50, 45, 40, 35, 30])); // too many
    assert!(!is_valid_tuning(&[43, 38, 33, 20])); // below A0 (21)
    assert!(!is_valid_tuning(&[73, 59, 55, 50])); // above C5 (72)
}

fn feed_frames(det: &mut TuningDetector, midi: i32, cents: f64, active: bool, count: u32) -> bool {
    let mut changed = false;
    for _ in 0..count {
        changed |= det.observe(Some((midi, cents)), active);
    }
    changed
}

#[test]
fn detector_respects_cents_threshold_and_dwell() {
    let mut det = TuningDetector::default();
    // Outside ±7¢ never locks
    assert!(!feed_frames(&mut det, 28, 7.1, true, 30));
    assert!(det.captured_low_to_high().is_empty());

    // Inactive frame resets dwell
    assert!(!feed_frames(
        &mut det,
        28,
        1.5,
        true,
        DETECT_LOCK_FRAMES - 1
    ));
    assert!(!det.observe(Some((28, 1.5)), false));
    assert!(!feed_frames(
        &mut det,
        28,
        1.5,
        true,
        DETECT_LOCK_FRAMES - 1
    ));
    assert!(det.captured_low_to_high().is_empty());

    // 16th consecutive frame within ±7¢ commits
    assert!(det.observe(Some((28, -7.0)), true));
    assert_eq!(det.captured_low_to_high(), &[28]);
}

#[test]
fn detector_guards_low_bass_octave_harmonic() {
    let mut det = TuningDetector::default();
    assert!(feed_frames(&mut det, 28, 0.0, true, DETECT_LOCK_FRAMES)); // E1
    assert_eq!(det.captured_low_to_high(), &[28]);

    // Brief +12 st spike (E2 = 40) for normal dwell must not lock
    assert!(!feed_frames(&mut det, 40, 0.0, true, DETECT_LOCK_FRAMES));
    assert_eq!(det.captured_low_to_high(), &[28]);

    // Sustained for extra guard frames does lock
    assert!(feed_frames(
        &mut det,
        40,
        0.0,
        true,
        DETECT_OCTAVE_GUARD_EXTRA_FRAMES
    ));
    assert_eq!(det.captured_low_to_high(), &[28, 40]);
}

#[test]
fn detector_is_order_independent_and_distinguishes_guitar_octaves() {
    let mut det = TuningDetector::default();
    // 6-string guitar E Standard played out of order (including both E4=64 and E2=40)
    for midi in [64, 50, 40, 59, 45, 55] {
        assert!(feed_frames(&mut det, midi, 0.0, true, DETECT_LOCK_FRAMES));
    }
    assert_eq!(det.captured_low_to_high(), &[40, 45, 50, 55, 59, 64]);
    assert_eq!(
        det.infer_tuning_high_to_low(&[43, 38, 33, 28]),
        Some(vec![64, 59, 55, 50, 45, 40])
    );
}

#[test]
fn detector_overwrites_slot_within_two_semitones_and_supports_partial_retune() {
    let mut det = TuningDetector::default();
    let bass_e_std = [43, 38, 33, 28]; // high-to-low: G2 D2 A1 E1

    // Single-string retune: E1 -> D1 infers Drop D
    assert!(feed_frames(&mut det, 26, 0.0, true, DETECT_LOCK_FRAMES));
    assert_eq!(
        det.infer_tuning_high_to_low(&bass_e_std),
        Some(vec![43, 38, 33, 26])
    );

    // Adjusting slot back up within ±2 st overwrites D1 -> E1 in place
    assert!(feed_frames(&mut det, 28, 0.0, true, DETECT_LOCK_FRAMES));
    assert_eq!(det.captured_low_to_high(), &[28]);

    // Unrelated note out of ±3 st range returns None
    det.clear();
    assert!(feed_frames(&mut det, 55, 0.0, true, DETECT_LOCK_FRAMES)); // G3
    assert_eq!(det.infer_tuning_high_to_low(&bass_e_std), None);

    // Full custom 4-string tuning works even if unrecognized
    det.clear();
    for midi in [25, 32, 38, 43] {
        assert!(feed_frames(&mut det, midi, 0.0, true, DETECT_LOCK_FRAMES));
    }
    assert_eq!(
        det.infer_tuning_high_to_low(&bass_e_std),
        Some(vec![43, 38, 32, 25])
    );
}

#[test]
fn detector_reset_pending_preserves_captured_and_clear_wipes() {
    let mut det = TuningDetector::default();
    assert!(feed_frames(&mut det, 26, 0.0, true, DETECT_LOCK_FRAMES));
    assert!(!feed_frames(&mut det, 33, 0.0, true, 5));
    det.reset_pending();
    assert_eq!(det.captured_low_to_high(), &[26]);
    // Dwell restarts from scratch after reset_pending
    assert!(!feed_frames(
        &mut det,
        33,
        0.0,
        true,
        DETECT_LOCK_FRAMES - 1
    ));
    assert!(det.observe(Some((33, 0.0)), true));
    assert_eq!(det.captured_low_to_high(), &[26, 33]);

    det.clear();
    assert!(det.captured_low_to_high().is_empty());
    assert_eq!(det.infer_tuning_high_to_low(&[43, 38, 33, 28]), None);
}
