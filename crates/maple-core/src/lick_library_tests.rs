use super::*;
use crate::audio_io::FakeAudioIo;
use std::sync::mpsc;
use std::time::Duration;

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "maple-lick-test-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn json_round_trip_and_backward_compat_defaults() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("licks.json");
    let catalog = LickCatalog {
        version: 1,
        licks: vec![Lick {
            id: "lick-1".to_string(),
            title: "Dorian Run".to_string(),
            file: "lick-1-dorian-run.flac".to_string(),
            duration_s: 7.4,
            created_at: "2026-01-02T03:04:05Z".to_string(),
            instrument: Some(LickInstrument::Bass),
            tuning: Some("EADG".to_string()),
            key: Some("Dm".to_string()),
            bpm: Some(112),
            tags: vec!["funk".to_string(), "slap".to_string()],
            notes: "Keep thumb relaxed".to_string(),
            favorite: true,
            preset_uuid: Some("pu-1".to_string()),
            preset_name: Some("AI Bass Funk".to_string()),
            song_slug: Some("my-song".to_string()),
        }],
    };
    save_lick_catalog(&path, &catalog).unwrap();
    let loaded = load_lick_catalog(&path).unwrap();
    assert_eq!(loaded, catalog);

    // Minimal entry missing optional fields loads cleanly with defaults.
    fs::write(
        &path,
        r#"{"licks":[{"id":"l2","file":"l2.wav","title":"Minimal"}]}"#,
    )
    .unwrap();
    let minimal = load_lick_catalog(&path).unwrap();
    assert_eq!(minimal.version, 1);
    assert_eq!(minimal.licks.len(), 1);
    let l = &minimal.licks[0];
    assert_eq!(l.duration_s, 0.0);
    assert_eq!(l.instrument, None);
    assert!(l.tags.is_empty());
    assert!(!l.favorite);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn path_traversal_rejected_in_lick_file() {
    for bad in [
        "",
        ".",
        "..",
        "../evil.wav",
        "sub/lick.wav",
        "sub\\lick.wav",
        "/abs/lick.wav",
        "C:lick.wav",
        "foo..bar.wav",
    ] {
        assert!(
            validate_lick_file_name(bad).is_err(),
            "expected rejection for {bad:?}"
        );
    }
    assert!(validate_lick_file_name("lick-1-funk.flac").is_ok());
}

#[test]
fn sanitize_filename_and_collision_suffixes() {
    let dir = temp_dir("sanitize");
    let mut existing = HashSet::new();
    let f1 = sanitize_lick_filename(&dir, "lick-42", "Slap Groove #1!", "FLAC", &existing).unwrap();
    assert_eq!(f1, "lick-42-slap-groove-1.flac");
    existing.insert(f1.clone());

    let f2 = sanitize_lick_filename(&dir, "lick-42", "Slap Groove #1!", "flac", &existing).unwrap();
    assert_eq!(f2, "lick-42-slap-groove-1-2.flac");
    fs::write(dir.join(&f2), b"x").unwrap();

    let f3 = sanitize_lick_filename(&dir, "lick-42", "Slap Groove #1!", "flac", &existing).unwrap();
    assert_eq!(f3, "lick-42-slap-groove-1-3.flac");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tag_normalization_dedups_trims_and_lowercases() {
    let tags = normalize_tags(["  Slap ", "#FUNK", "", "slap", "  funk  ", "Groove"]);
    assert_eq!(tags, vec!["slap", "funk", "groove"]);
}

#[test]
fn import_local_lick_copies_and_rolls_back_on_json_failure() {
    let dir = temp_dir("import");
    let licks_dir = dir.join("licks");
    fs::create_dir_all(&licks_dir).unwrap();
    let src = dir.join("My Riff.wav");
    fs::write(&src, b"fake-audio-bytes").unwrap();
    let decoder = crate::audio_codec::FakeAudioCodec::with_default_duration_s(4.25);

    // Success path copies verbatim and writes licks.json.
    let json_path = licks_dir.join("licks.json");
    let mut cat = LickCatalog::default();
    let lick = import_local_lick(&licks_dir, &json_path, &mut cat, &src, &decoder).unwrap();
    assert_eq!(lick.duration_s, 4.25);
    assert_eq!(
        fs::read(licks_dir.join(&lick.file)).unwrap(),
        b"fake-audio-bytes"
    );
    assert_eq!(load_lick_catalog(&json_path).unwrap().licks.len(), 1);

    // Failure writing licks.json (target is a directory) rolls back copied file.
    let bad_json = dir.join("json_is_dir");
    fs::create_dir_all(&bad_json).unwrap();
    let before_count = fs::read_dir(&licks_dir).unwrap().count();
    let err = import_local_lick(&licks_dir, &bad_json, &mut cat, &src, &decoder);
    assert!(err.is_err());
    let after_count = fs::read_dir(&licks_dir).unwrap().count();
    assert_eq!(before_count, after_count, "copied file must be rolled back");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn delete_lick_aborts_audio_removal_if_json_write_fails() {
    let dir = temp_dir("delete");
    let licks_dir = dir.join("licks");
    fs::create_dir_all(&licks_dir).unwrap();
    let audio = licks_dir.join("l1.wav");
    fs::write(&audio, b"data").unwrap();
    let mut cat = LickCatalog {
        version: 1,
        licks: vec![Lick {
            id: "l1".to_string(),
            title: "One".to_string(),
            file: "l1.wav".to_string(),
            duration_s: 1.0,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            instrument: None,
            tuning: None,
            key: None,
            bpm: None,
            tags: vec![],
            notes: String::new(),
            favorite: false,
            preset_uuid: None,
            preset_name: None,
            song_slug: None,
        }],
    };

    let bad_json = dir.join("dir_not_file");
    fs::create_dir_all(&bad_json).unwrap();
    assert!(delete_lick(&licks_dir, &bad_json, &mut cat, "l1").is_err());
    assert!(audio.is_file(), "audio file must remain when save fails");
    assert_eq!(cat.licks.len(), 1);

    let good_json = licks_dir.join("licks.json");
    delete_lick(&licks_dir, &good_json, &mut cat, "l1").unwrap();
    assert!(!audio.exists());
    assert!(cat.licks.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reconcile_flags_missing_and_imports_unindexed_ignoring_tmp() {
    let dir = temp_dir("reconcile");
    let json_path = dir.join("licks.json");
    fs::write(dir.join("orphan.flac"), b"a").unwrap();
    fs::write(dir.join("ignore.flac.tmp"), b"b").unwrap();
    fs::write(dir.join("notes.txt"), b"c").unwrap();
    fs::write(&json_path, b"{}").unwrap();

    let mut cat = LickCatalog {
        version: 1,
        licks: vec![Lick {
            id: "missing-1".to_string(),
            title: "Ghost".to_string(),
            file: "gone.wav".to_string(),
            duration_s: 3.0,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            instrument: None,
            tuning: None,
            key: None,
            bpm: None,
            tags: vec![],
            notes: String::new(),
            favorite: false,
            preset_uuid: None,
            preset_name: None,
            song_slug: None,
        }],
    };

    let rep = reconcile_licks_dir(&dir, &cat);
    assert!(rep.missing_ids.contains("missing-1"));
    assert_eq!(rep.unindexed_files, vec!["orphan.flac"]);
    assert_eq!(cat.licks.len(), 1, "metadata must not be auto-deleted");

    let decoder = crate::audio_codec::FakeAudioCodec::with_default_duration_s(5.5);
    let imported =
        import_unindexed_files(&dir, &json_path, &mut cat, &rep.unindexed_files, &decoder).unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].file, "orphan.flac");
    assert_eq!(imported[0].title, "orphan");
    assert_eq!(imported[0].duration_s, 5.5);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn filter_search_and_sort_cover_all_fields() {
    let cat = LickCatalog {
        version: 1,
        licks: vec![
            Lick {
                id: "a".to_string(),
                title: "Zebra Funk".to_string(),
                file: "a.wav".to_string(),
                duration_s: 3.0,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                instrument: Some(LickInstrument::Bass),
                tuning: Some("BEADG".to_string()),
                key: Some("Em".to_string()),
                bpm: Some(120),
                tags: vec!["slap".to_string()],
                notes: "ghost notes".to_string(),
                favorite: true,
                preset_uuid: None,
                preset_name: Some("Modern Bass".to_string()),
                song_slug: Some("s1".to_string()),
            },
            Lick {
                id: "b".to_string(),
                title: "Alpha Blues".to_string(),
                file: "b.wav".to_string(),
                duration_s: 4.0,
                created_at: "2026-02-01T00:00:00Z".to_string(),
                instrument: Some(LickInstrument::Guitar),
                tuning: Some("EADGBE".to_string()),
                key: Some("Am".to_string()),
                bpm: None,
                tags: vec!["blues".to_string()],
                notes: "bend".to_string(),
                favorite: false,
                preset_uuid: None,
                preset_name: Some("Crunch".to_string()),
                song_slug: None,
            },
        ],
    };
    let mut songs = HashMap::new();
    songs.insert("s1".to_string(), "Schism".to_string());
    let missing = HashSet::new();

    for q in [
        "zebra",
        "slap",
        "em",
        "beadg",
        "ghost",
        "modern bass",
        "schism",
    ] {
        let f = LickFilter {
            search: q.to_string(),
            ..Default::default()
        };
        let res = filter_and_sort_licks(&cat, &missing, &f, LickSort::Newest, &songs);
        assert_eq!(res.len(), 1, "query {q:?} should match lick a");
        assert_eq!(res[0].lick.id, "a");
    }

    let fav = LickFilter {
        favorites_only: true,
        ..Default::default()
    };
    assert_eq!(
        filter_and_sort_licks(&cat, &missing, &fav, LickSort::Newest, &songs).len(),
        1
    );

    let newest = filter_and_sort_licks(
        &cat,
        &missing,
        &LickFilter::default(),
        LickSort::Newest,
        &songs,
    );
    assert_eq!(newest[0].lick.id, "b");
    let title = filter_and_sort_licks(
        &cat,
        &missing,
        &LickFilter::default(),
        LickSort::Title,
        &songs,
    );
    assert_eq!(title[0].lick.id, "b");
    let bpm = filter_and_sort_licks(
        &cat,
        &missing,
        &LickFilter::default(),
        LickSort::Bpm,
        &songs,
    );
    assert_eq!(bpm[0].lick.id, "a");
    assert_eq!(bpm[1].lick.id, "b");
}

#[test]
fn preview_controller_start_replace_stop_and_decode_error() {
    let dec = Arc::new(crate::audio_codec::FakeAudioCodec::with_default_duration_s(
        1.0,
    ));
    let base = std::env::temp_dir().join("maple_fake_licks");
    let p1 = base.join("lick1.wav");
    let p2 = base.join("lick2.wav");
    let p_err = base.join("bad.wav");
    dec.insert_stereo_track(&p1, vec![0.25_f32; 32], SAMPLE_RATE);
    dec.insert_stereo_track(&p2, vec![0.1_f32; 16], SAMPLE_RATE);
    dec.insert_error(&p_err, "decode boom");

    let audio = Arc::new(FakeAudioIo::ready_bias());
    let mut ctrl = LickPreviewController::new(dec, audio.clone());

    let (tx, rx) = mpsc::channel();
    ctrl.start("l1".to_string(), p1, move |ev| {
        let _ = tx.send(ev);
    })
    .unwrap();
    assert_eq!(ctrl.active_lick_id(), Some("l1"));
    let ev = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(ev, LickPreviewEvent::Finished { ref lick_id, .. } if lick_id == "l1"));

    let (tx2, rx2) = mpsc::channel();
    ctrl.start("l2".to_string(), p2, move |ev| {
        let _ = tx2.send(ev);
    })
    .unwrap();
    let ev2 = rx2.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(ev2, LickPreviewEvent::Finished { ref lick_id, .. } if lick_id == "l2"));
    ctrl.stop();
    assert_eq!(ctrl.active_lick_id(), None);
    assert!(audio.open_playback_count() >= 2);

    let err = ctrl.start("bad".to_string(), p_err, |_| {});
    assert!(err.unwrap_err().contains("decode boom"));
}

#[test]
fn return_context_preserved_across_lick_to_lick_switches() {
    let song_ctx = LickReturnContext {
        song_slug: "pneuma".to_string(),
        song_title: "Pneuma".to_string(),
        playhead_s: 42.5,
        preset_uuid: Some("p1".to_string()),
        preset_set_id: Some("set1".to_string()),
    };
    let first = enter_lick_mode_context(None, Some(song_ctx.clone()));
    assert_eq!(first.as_ref(), Some(&song_ctx));

    // Second Lick->Lick switch keeps original return context.
    let second = enter_lick_mode_context(first, None);
    assert_eq!(second.as_ref(), Some(&song_ctx));
}

#[test]
fn lick_preset_tracker_preserves_active_preset_across_unlinked_licks() {
    let known = ["p1", "p2", "p3"];
    let exists = |u: &str| known.contains(&u);

    let mut tracker = LickPresetTracker::default();
    // Song(P1) -> Lick A(P1): skips MIDI, not diverged.
    assert_eq!(
        tracker.enter_from_song(Some("p1"), Some("p1"), exists),
        None
    );
    assert_eq!(tracker.tracked_preset_uuid(), Some("p1"));
    assert!(!tracker.diverged_from_song());

    // Song(P1) -> Lick A(P2): sends P2, diverged.
    assert_eq!(
        tracker.enter_from_song(Some("p1"), Some("p2"), exists),
        Some("p2".to_string())
    );
    assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
    assert!(tracker.diverged_from_song());

    // Lick A(P2) -> unlinked Lick B(None) -> Lick C(P2):
    // preserves tracked P2 and diverged flag, skips redundant MIDI on C.
    assert_eq!(tracker.switch_lick(None, exists), None);
    assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
    assert!(tracker.diverged_from_song());
    assert_eq!(tracker.switch_lick(Some("p2"), exists), None);
    assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
    assert!(tracker.diverged_from_song());

    // Song(P1) -> unlinked Lick B(None) -> Lick C(P1): skips both, stays not diverged.
    assert_eq!(tracker.enter_from_song(Some("p1"), None, exists), None);
    assert_eq!(tracker.tracked_preset_uuid(), Some("p1"));
    assert!(!tracker.diverged_from_song());
    assert_eq!(tracker.switch_lick(Some("p1"), exists), None);
    assert!(!tracker.diverged_from_song());

    // Missing preset UUID leaves tracked preset and diverged flag intact.
    assert_eq!(tracker.switch_lick(Some("missing"), exists), None);
    assert_eq!(tracker.tracked_preset_uuid(), Some("p1"));
    assert!(!tracker.diverged_from_song());

    // Song(None / PresetSet) -> Lick A(P2) -> unlinked Lick B(None): sends P2, stays diverged.
    assert_eq!(
        tracker.enter_from_song(None, Some("p2"), exists),
        Some("p2".to_string())
    );
    assert_eq!(tracker.switch_lick(None, exists), None);
    assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
    assert!(tracker.diverged_from_song());

    tracker.reset();
    assert_eq!(tracker.tracked_preset_uuid(), None);
    assert!(!tracker.diverged_from_song());
}

#[test]
fn ephemeral_loop_draft_set_a_set_b_and_nudge_lifecycle() {
    let mut draft = LickEphemeralLoopDraft::default();

    // Set B without prior Set A ranges from 0.0 to pos.
    assert_eq!(
        draft.set_b(3.0, 10.0, None),
        LickAbCommand::SetRange {
            start_s: 0.0,
            end_s: 3.0,
            seek: false
        }
    );

    // Set A marks pending A; Set B before A auto-normalizes.
    draft.clear();
    assert_eq!(draft.set_a(5.0, 10.0, None), LickAbCommand::MarkOnly(5.0));
    assert_eq!(draft.mark_a, Some(5.0));
    assert_eq!(
        draft.set_b(2.0, 10.0, None),
        LickAbCommand::SetRange {
            start_s: 2.0,
            end_s: 5.0,
            seek: false
        }
    );

    // Set A with active loop before B updates range.
    assert_eq!(
        draft.set_a(3.0, 10.0, Some((2.0, 5.0))),
        LickAbCommand::SetRange {
            start_s: 3.0,
            end_s: 5.0,
            seek: false
        }
    );

    // Set A at/after existing B clears old range while preserving new pending A.
    assert_eq!(
        draft.set_a(6.0, 10.0, Some((3.0, 5.0))),
        LickAbCommand::Clear
    );
    assert_eq!(draft.mark_a, Some(6.0));
    assert_eq!(
        draft.set_b(8.0, 10.0, None),
        LickAbCommand::SetRange {
            start_s: 6.0,
            end_s: 8.0,
            seek: false
        }
    );

    // Nudge adjusts start/end by fixed time delta and clamps to [0.0, dur] and min span.
    assert_eq!(
        draft.nudge(Some((6.0, 8.0)), true, -LICK_EPHEMERAL_NUDGE_S, 10.0),
        LickAbCommand::SetRange {
            start_s: 5.9,
            end_s: 8.0,
            seek: true
        }
    );
    assert_eq!(
        draft.nudge(Some((6.0, 6.1)), false, -LICK_EPHEMERAL_NUDGE_S, 10.0),
        LickAbCommand::SetRange {
            start_s: 6.0,
            end_s: 6.05,
            seek: false
        }
    );
    assert_eq!(
        draft.nudge(Some((6.0, 6.05)), false, -LICK_EPHEMERAL_NUDGE_S, 10.0),
        LickAbCommand::NoOp
    );
    assert_eq!(draft.nudge(None, true, 0.1, 10.0), LickAbCommand::NoOp);

    // Collapsed and non-finite inputs are rejected.
    assert_eq!(normalize_lick_ephemeral_loop(2.0, 2.02, 10.0), None);
    assert_eq!(normalize_lick_ephemeral_loop(f64::NAN, 4.0, 10.0), None);
    assert_eq!(draft.set_b(6.02, 10.0, None), LickAbCommand::NoOp);
}

#[test]
fn default_recall_lick_title_and_instrument_prefill_matrix() {
    // (Song + Preset) distinct names
    assert_eq!(
        default_recall_lick_title(Some("Schism"), Some("Wal Bridge"), "2026-12-28_1300"),
        "Schism — Wal Bridge"
    );
    // (Song == Preset, case-insensitive)
    assert_eq!(
        default_recall_lick_title(Some("Schism"), Some("schism"), "2026-12-28_1300"),
        "Schism — 2026-12-28_1300"
    );
    assert_eq!(
        default_recall_lick_title(Some("Schism"), Some("SCHISM"), "   "),
        "Schism"
    );
    // (Song only)
    assert_eq!(
        default_recall_lick_title(Some("Pneuma"), None, "2026-12-28_1300"),
        "Pneuma — 2026-12-28_1300"
    );
    assert_eq!(
        default_recall_lick_title(Some("Pneuma"), Some("  "), ""),
        "Pneuma"
    );
    // (Preset only)
    assert_eq!(
        default_recall_lick_title(None, Some("Modern Bass"), "2026-12-28_1300"),
        "Modern Bass — 2026-12-28_1300"
    );
    assert_eq!(
        default_recall_lick_title(Some("  "), Some("Modern Bass"), ""),
        "Modern Bass"
    );
    // (Neither)
    assert_eq!(
        default_recall_lick_title(None, None, "2026-12-28_1300"),
        "Recall 2026-12-28_1300"
    );
    assert_eq!(
        default_recall_lick_title(Some(""), Some("  "), "   "),
        "Untitled Lick"
    );

    // Instrument priority: preset > song > default Bass
    assert_eq!(
        default_recall_lick_instrument(Some("guitar"), Some("bass")),
        LickInstrument::Guitar
    );
    assert_eq!(
        default_recall_lick_instrument(Some("Bass"), Some("guitar")),
        LickInstrument::Bass
    );
    assert_eq!(
        default_recall_lick_instrument(None, Some("Guitar")),
        LickInstrument::Guitar
    );
    assert_eq!(
        default_recall_lick_instrument(Some("vocals"), Some("drums")),
        LickInstrument::Bass
    );
    assert_eq!(
        default_recall_lick_instrument(None, None),
        LickInstrument::Bass
    );
}

fn stereo_sine_i16(frames: usize, freq_l: f32, freq_r: f32, amp: f32) -> Vec<i16> {
    let mut out = Vec::with_capacity(frames * crate::recall_buffer::CHANNELS);
    for i in 0..frames {
        let t = i as f32 / crate::recall_buffer::SAMPLE_RATE as f32;
        // Offset phase slightly so endpoints are non-zero before fading.
        let l = ((2.0 * std::f32::consts::PI * freq_l * t) + 0.5).sin() * amp;
        let r = ((2.0 * std::f32::consts::PI * freq_r * t) + 0.8).sin() * amp;
        out.push(crate::recall_buffer::f32_to_i16(l));
        out.push(crate::recall_buffer::f32_to_i16(r));
    }
    out
}

#[test]
fn save_recall_slice_as_lick_writes_faded_flac_metadata_and_links() {
    let dir = temp_dir("recall-save");
    let licks_dir = dir.join("licks");
    let json_path = licks_dir.join("licks.json");

    let frames = crate::recall_buffer::SAMPLE_RATE as usize; // 1.0 s stereo
    let raw = stereo_sine_i16(frames, 110.0, 220.0, 0.5);
    assert_ne!(raw[0], 0);
    assert_ne!(raw[1], 0);

    // Empty slice fails cleanly without creating files.
    let empty_req = SaveRecallLickRequest {
        title: "Empty".to_string(),
        instrument: LickInstrument::Bass,
        tags: vec![],
        preset_uuid: None,
        preset_name: None,
        song_slug: None,
        song_title: None,
        local_ts: "2026-12-28_1300".to_string(),
    };
    assert!(save_recall_slice_as_lick(&licks_dir, &json_path, &[], &empty_req).is_err());
    assert!(!json_path.exists());

    // Attached Preset + Song, special title chars, unnormalized tags.
    let req = SaveRecallLickRequest {
        title: "Schism — Wal #1!".to_string(),
        instrument: LickInstrument::Bass,
        tags: vec![
            "  Odd-Meter ".to_string(),
            "#Recall".to_string(),
            "odd-meter".to_string(),
        ],
        preset_uuid: Some("pu-wal".to_string()),
        preset_name: Some("Wal Bridge".to_string()),
        song_slug: Some("schism".to_string()),
        song_title: Some("Schism".to_string()),
        local_ts: "2026-12-28_1300".to_string(),
    };
    let lick = save_recall_slice_as_lick(&licks_dir, &json_path, &raw, &req).unwrap();
    assert!(lick.file.ends_with("-schism-wal-1.flac"));
    assert!((lick.duration_s - 1.0).abs() < 1e-6);
    assert_eq!(lick.created_at.len(), 20);
    assert!(lick.created_at.ends_with('Z'));
    assert_eq!(lick.instrument, Some(LickInstrument::Bass));
    assert_eq!(lick.tags, vec!["odd-meter", "recall"]);
    assert_eq!(lick.preset_uuid.as_deref(), Some("pu-wal"));
    assert_eq!(lick.preset_name.as_deref(), Some("Wal Bridge"));
    assert_eq!(lick.song_slug.as_deref(), Some("schism"));

    // Verify bit-exact 48 kHz 16-bit stereo FLAC round-trip with 5 ms raised-cosine fade.
    let mut expected = raw.clone();
    crate::recall_buffer::apply_raised_cosine_fade(
        &mut expected,
        crate::recall_buffer::FADE_FRAMES,
    );
    let dest = licks_dir.join(&lick.file);
    let mut reader = claxon::FlacReader::open(&dest).expect("claxon decode");
    let info = reader.streaminfo();
    assert_eq!(info.sample_rate, crate::recall_buffer::SAMPLE_RATE);
    assert_eq!(info.channels, 2);
    assert_eq!(info.bits_per_sample, 16);
    assert_eq!(info.samples, Some(frames as u64));

    let mut decoded = Vec::with_capacity(frames * crate::recall_buffer::CHANNELS);
    let mut block_reader = reader.blocks();
    let mut scratch = Vec::new();
    while let Some(block) = block_reader.read_next_or_eof(scratch).expect("flac block") {
        for f in 0..block.duration() {
            decoded.push(block.sample(0, f) as i16);
            decoded.push(block.sample(1, f) as i16);
        }
        scratch = block.into_buffer();
    }
    assert_eq!(decoded, expected);

    // Catalog persisted on disk contains the saved lick.
    let reloaded = load_lick_catalog(&json_path).unwrap();
    assert_eq!(reloaded.licks, vec![lick]);

    // Blank title with detached preset/song uses timestamp default and clears links.
    let req_blank = SaveRecallLickRequest {
        title: "   ".to_string(),
        instrument: LickInstrument::Guitar,
        tags: vec![],
        preset_uuid: None,
        preset_name: Some("Ignored Without UUID".to_string()),
        song_slug: None,
        song_title: Some("Ignored Without Slug".to_string()),
        local_ts: "2026-12-28_1305".to_string(),
    };
    let lick2 = save_recall_slice_as_lick(&licks_dir, &json_path, &raw, &req_blank).unwrap();
    assert_eq!(lick2.title, "Recall 2026-12-28_1305");
    assert_eq!(lick2.instrument, Some(LickInstrument::Guitar));
    assert_eq!(lick2.preset_uuid, None);
    assert_eq!(lick2.preset_name, None);
    assert_eq!(lick2.song_slug, None);

    // Collision suffixing with deterministic colliding ID.
    let c1 = save_recall_slice_as_lick_with_id(
        &licks_dir,
        &json_path,
        &raw,
        &req,
        "same-id".to_string(),
    )
    .unwrap();
    let c2 = save_recall_slice_as_lick_with_id(
        &licks_dir,
        &json_path,
        &raw,
        &req,
        "same-id".to_string(),
    )
    .unwrap();
    let c3 = save_recall_slice_as_lick_with_id(
        &licks_dir,
        &json_path,
        &raw,
        &req,
        "same-id".to_string(),
    )
    .unwrap();
    assert_eq!(c1.file, "same-id-schism-wal-1.flac");
    assert_eq!(c2.file, "same-id-schism-wal-1-2.flac");
    assert_eq!(c3.file, "same-id-schism-wal-1-3.flac");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_recall_slice_as_lick_rolls_back_flac_on_json_write_failure() {
    let dir = temp_dir("recall-rollback");
    let licks_dir = dir.join("licks");
    fs::create_dir_all(&licks_dir).unwrap();
    let bad_json = dir.join("dir_not_file");
    fs::create_dir_all(&bad_json).unwrap();
    let raw = stereo_sine_i16(2048, 220.0, 440.0, 0.4);
    let req = SaveRecallLickRequest {
        title: "Rollback Me".to_string(),
        instrument: LickInstrument::Bass,
        tags: vec!["test".to_string()],
        preset_uuid: None,
        preset_name: None,
        song_slug: None,
        song_title: None,
        local_ts: "2026-12-28_1310".to_string(),
    };

    assert!(save_recall_slice_as_lick(&licks_dir, &bad_json, &raw, &req).is_err());
    let flac_count = fs::read_dir(&licks_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("flac"))
        .count();
    assert_eq!(
        flac_count, 0,
        "written FLAC must be rolled back on JSON failure"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn undo_saved_lick_removes_entry_and_flac_and_aborts_on_json_error() {
    let dir = temp_dir("recall-undo");
    let licks_dir = dir.join("licks");
    let json_path = licks_dir.join("licks.json");
    let bad_json = dir.join("dir_not_file");
    fs::create_dir_all(&bad_json).unwrap();
    let raw = stereo_sine_i16(2048, 220.0, 440.0, 0.4);
    let req = SaveRecallLickRequest {
        title: "Undo Me".to_string(),
        instrument: LickInstrument::Bass,
        tags: vec![],
        preset_uuid: None,
        preset_name: None,
        song_slug: None,
        song_title: None,
        local_ts: "2026-12-28_1315".to_string(),
    };

    let saved = save_recall_slice_as_lick(&licks_dir, &json_path, &raw, &req).unwrap();
    let mut cat = load_lick_catalog(&json_path).unwrap();
    let audio_path = licks_dir.join(&saved.file);
    assert!(audio_path.is_file());

    // Abort before removing FLAC if licks.json write fails.
    assert!(undo_saved_lick(&licks_dir, &bad_json, &mut cat, &saved.id).is_err());
    assert!(audio_path.is_file());
    assert_eq!(cat.licks.len(), 1);

    // Clean undo removes entry from licks.json and deletes the .flac file.
    let removed = undo_saved_lick(&licks_dir, &json_path, &mut cat, &saved.id).unwrap();
    assert_eq!(removed.id, saved.id);
    assert!(cat.licks.is_empty());
    assert!(!audio_path.exists());
    assert!(load_lick_catalog(&json_path).unwrap().licks.is_empty());

    // Repeating undo with the same ID returns an error.
    assert!(undo_saved_lick(&licks_dir, &json_path, &mut cat, &saved.id).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lick_session_owns_catalog_reconcile_and_active_lick_state() {
    let dir = temp_dir("lick-session");
    let licks_dir = dir.join("licks");
    fs::create_dir_all(&licks_dir).unwrap();
    let json_path = licks_dir.join("licks.json");
    let codec = Arc::new(crate::audio_codec::FakeAudioCodec::with_default_duration_s(
        3.5,
    ));

    // Unindexed audio file present before session loads.
    let unindexed_path = licks_dir.join("orphan.wav");
    fs::write(&unindexed_path, b"stub").unwrap();

    let (mut session, load_err) = LickSession::load(licks_dir.clone(), json_path.clone(), codec);
    assert!(load_err.is_none());
    assert!(!session.in_lick_mode());
    assert_eq!(
        session.reconcile().unindexed_files,
        vec!["orphan.wav".to_string()]
    );

    // Import unindexed refreshes catalog and reconcile automatically.
    let added = session
        .import_unindexed(&["orphan.wav".to_string()])
        .expect("import unindexed");
    assert_eq!(added.len(), 1);
    let lick = added[0].clone();
    assert!(session.reconcile().unindexed_files.is_empty());
    assert_eq!(session.catalog().licks.len(), 1);

    // Set active lick and verify update_metadata & toggle_favorite keep active_lick in sync.
    session.set_active_lick(lick.clone());
    assert!(session.in_lick_mode());
    let fav = session.toggle_favorite(&lick.id).expect("toggle favorite");
    assert!(fav);
    assert!(session.active_lick().unwrap().favorite);

    let updated = session
        .update_metadata(
            &lick.id,
            LickMetadataPatch {
                title: "Renamed Riff".to_string(),
                instrument: Some(LickInstrument::Guitar),
                tuning: Some("Drop D".to_string()),
                key: None,
                bpm: Some(120),
                tags: vec!["Blues".to_string()],
                notes: "note".to_string(),
                favorite: true,
                preset_uuid: None,
                preset_name: None,
                song_slug: None,
            },
        )
        .expect("update metadata");
    assert_eq!(updated.title, "Renamed Riff");
    assert_eq!(session.active_lick().unwrap().title, "Renamed Riff");

    // Delete clears active_lick and removes file.
    let removed = session.delete(&lick.id).expect("delete lick");
    assert_eq!(removed.id, lick.id);
    assert!(!session.in_lick_mode());
    assert!(!unindexed_path.exists());
    assert!(session.catalog().licks.is_empty());

    // Reload from disk refreshes catalog and reconcile.
    fs::write(licks_dir.join("after.wav"), b"stub").unwrap();
    assert!(session.reload_from_disk().is_ok());
    assert_eq!(
        session.reconcile().unindexed_files,
        vec!["after.wav".to_string()]
    );

    let _ = fs::remove_dir_all(&dir);
}
