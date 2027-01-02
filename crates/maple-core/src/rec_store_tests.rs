use super::*;

#[test]
fn recording_loops_follow_stretched_bars_and_stop_at_song_end() {
    use crate::tab_timing::SyncAnchor;

    let dir = mk_temp_dir("synced_loop");
    let score = crate::tab_timing::build_empty_tab_score("Stretch", 14.0, 120.0, "Bass");
    let timing = TabTimingMap::raw(&score).synced(
        &[
            SyncAnchor {
                bar: 1,
                pass: 1,
                time: 0.0,
            },
            SyncAnchor {
                bar: 7,
                pass: 1,
                time: 24.0,
            },
        ],
        0.0,
    );
    let session = RecordingSession::open(RecordingSeedInput {
        duration_s: 23.0,
        markers: vec![mk_marker(2.5, 1, "Intro")],
        tab_timing: timing.clone(),
        ..seed_four_markers(&dir)
    })
    .unwrap();
    let seeded = session.get_loop("scene_01").unwrap();
    assert_eq!((seeded.bpm, seeded.default_bpm), (60.0, 60.0));
    assert_eq!((seeded.song_start_s, seeded.duration_s), (Some(0.5), 22.5));
    let added = session.add_loop(1.0, 26.0, &timing).unwrap();
    assert_eq!((added.bpm, added.duration_s), (60.0, 23.0));
    fs::remove_dir_all(dir).unwrap();
}

fn mk_temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("bias_{}_{}_{}", name, std::process::id(), nanos));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn mk_marker(time: f64, scene: i32, label: &str) -> crate::song_catalog::Marker {
    crate::song_catalog::Marker {
        time,
        scene,
        label: label.to_string(),
    }
}

#[test]
fn test_loop_badges_and_grouping_rules() {
    let mk_loop = |num: i32, target_scene: i32| RecordingLoop {
        key: loop_key_for_num(num),
        num,
        target_scene,
        name: format!("Scene {}", num),
        backing_wav: None,
        song_start_s: Some((num as f64) * 10.0),
        duration_s: 12.0,
        recording_start_s: 2.0,
        bpm: 110.0,
        default_recording_start_s: 2.0,
        default_bpm: 110.0,
        count_in_beats: 4,
        persisted: false,
    };
    let loops = vec![mk_loop(1, 1), mk_loop(2, 2), mk_loop(3, 2), mk_loop(5, 2)];
    assert_eq!(loop_badges(&loops), vec!["S1", "2a", "2b", "2c"]);
    assert!(!loop_is_grouped(&loops, 0));
    assert!(loop_is_grouped(&loops, 1));
    assert!(loop_is_grouped(&loops, 2));
    assert!(loop_is_grouped(&loops, 3));

    // Verify 3-way group, independent backing windows, and ungroup fallback rules via RecordingSession
    let dir = mk_temp_dir("rs_group_rules");
    let sess = RecordingSession::open(RecordingSeedInput {
        slug: "group-rules".to_string(),
        duration_s: 200.0,
        markers: vec![
            mk_marker(10.0, 1, "Intro"),
            mk_marker(20.0, 2, "Verse A"),
            mk_marker(30.0, 3, "Chorus"),
            mk_marker(50.0, 5, "Verse B"),
        ],
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(8),
        explicit_dir: Some(dir.clone()),
    })
    .unwrap();

    assert!(sess.group_loops(3, 1).unwrap());
    assert!(sess.group_loops(2, 3).unwrap());
    let grouped = sess.loops();
    assert_eq!(loop_badges(&grouped), vec!["S1", "2a", "2b", "2c"]);
    assert_eq!(grouped[1].song_start_s, Some(18.0));
    assert_eq!(grouped[2].song_start_s, Some(28.0));
    assert_eq!(grouped[3].song_start_s, Some(48.0));

    // Ungroup loop 5 (idx 3) -> restores its own num (5)
    assert!(sess.ungroup_loop(3, 8).unwrap());
    assert_eq!(sess.loops()[3].target_scene, 5);
    assert_eq!(loop_badges(&sess.loops()), vec!["S1", "2a", "2b", "S5"]);

    // Ungroup loop 2 (idx 1) while loop 3 still holds target 2 -> picks smallest free (3)
    assert!(sess.ungroup_loop(1, 8).unwrap());
    assert_eq!(sess.loops()[1].target_scene, 3);
    assert_eq!(sess.loops()[2].target_scene, 2);
    assert_eq!(loop_badges(&sess.loops()), vec!["S1", "S3", "S2", "S5"]);

    // When preferred num exceeds max_scenes=4, ungroup picks smallest free within 1..=4
    assert!(sess.group_loops(3, 2).unwrap()); // loop 5 joins target 2 (loops 3 & 5)
    assert!(sess.ungroup_loop(3, 4).unwrap()); // 1,2,3 taken; 4 is free within 1..=4
    assert_eq!(sess.loops()[3].target_scene, 4);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn session_open_lazy_seeds_up_to_16_without_creating_files() {
    let dir = mk_temp_dir("rs_lazy_seed_16");
    let mut markers: Vec<_> = (1..=16)
        .map(|sc| mk_marker((sc as f64) * 10.0, sc, &format!("Part {}", sc)))
        .collect();
    markers.push(mk_marker(200.0, 17, "Ignored"));

    let session = RecordingSession::open(RecordingSeedInput {
        slug: "test-16".to_string(),
        duration_s: 600.0,
        markers: markers.clone(),
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: None,
        explicit_dir: Some(dir.clone()),
    })
    .expect("lazy open should succeed");

    assert_eq!(session.slug(), "test-16");
    assert_eq!(session.song_dir(), dir);
    assert!(!dir.exists(), "open must not create directories or files");
    let loops = session.loops();
    assert_eq!(loops.len(), 16);
    assert_eq!(loops[0].key, "scene_01");
    assert_eq!(loops[0].num, 1);
    assert_eq!(loops[0].target_scene, 1);
    assert_eq!(loops[0].song_start_s, Some(8.0));
    assert_eq!(loops[0].recording_start_s, 2.0);
    assert_eq!(loops[0].default_recording_start_s, 2.0);
    assert!(!loops[0].persisted);
    assert_eq!(loops[15].key, "scene_16");
    assert_eq!(loops[15].target_scene, 16);
    assert_eq!(next_available_loop_num(&loops, MAX_SCENES), None);

    // Capped by max_scenes
    let capped = RecordingSession::open(RecordingSeedInput {
        slug: "test-8".to_string(),
        duration_s: 600.0,
        markers,
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(8),
        explicit_dir: Some(dir.clone()),
    })
    .expect("capped open should succeed");
    assert_eq!(capped.loops().len(), 8);
    assert_eq!(
        next_available_loop_num(&capped.loops(), MAX_SCENES),
        Some(9)
    );

    // loop_range fallback when markers empty
    let ranged = RecordingSession::open(RecordingSeedInput {
        slug: "test-range".to_string(),
        duration_s: 120.0,
        markers: Vec::new(),
        tab_timing: Default::default(),
        loop_range: Some((12.0, 28.0)),
        max_scenes: Some(4),
        explicit_dir: Some(dir.clone()),
    })
    .expect("range fallback open should succeed");
    let rloops = ranged.loops();
    assert_eq!(rloops.len(), 1);
    assert_eq!(rloops[0].key, "scene_01");
    assert_eq!(rloops[0].song_start_s, Some(12.0));
    assert_eq!(rloops[0].duration_s, 16.0);
    assert!(!dir.exists());

    // Legacy per-scene backing .wav discovery without metronome.json
    let wav_dir = mk_temp_dir("rs_legacy_wav");
    fs::create_dir_all(&wav_dir).unwrap();
    let samples = vec![0.0f32; 48000 * 2]; // 1s stereo at 48kHz
    let wav_path = wav_dir.join("02_verse_riff.wav");
    let header_len = 44usize;
    let data_len = samples.len() * 2;
    let mut wav = Vec::with_capacity(header_len + data_len);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
    wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&(48000u32 * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data_len as u32).to_le_bytes());
    wav.resize(header_len + data_len, 0);
    fs::write(&wav_path, wav).unwrap();

    let wav_session = RecordingSession::open(RecordingSeedInput {
        slug: "wav-song".to_string(),
        duration_s: 120.0,
        markers: Vec::new(),
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: None,
        explicit_dir: Some(wav_dir.clone()),
    })
    .expect("wav discovery open should succeed");
    let wloops = wav_session.loops();
    assert_eq!(wloops.len(), 1);
    assert_eq!(wloops[0].key, "scene_02");
    assert_eq!(wloops[0].num, 2);
    assert_eq!(wloops[0].name, "Verse Riff");
    assert_eq!(wloops[0].backing_wav, Some(wav_path));
    assert!(!wloops[0].persisted);
    assert!(!wav_dir.join("metronome.json").exists());

    // Legacy 4-scene metronome.json without target_scene defaults target_scene = num
    // and never drops persisted loops even when max_scenes is smaller
    let legacy_dir = mk_temp_dir("rs_legacy_4_scene");
    fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_json = json!({
        "scene_01": {"name": "Intro", "entry_s": 1.0, "bpm": 120.0, "song_start_s": 0.0, "duration_s": 10.0},
        "scene_02": {"name": "Verse", "entry_s": 1.5, "bpm": 120.0, "song_start_s": 10.0, "duration_s": 12.0},
        "scene_03": {"name": "Chorus", "entry_s": 2.0, "bpm": 120.0, "song_start_s": 22.0, "duration_s": 14.0},
        "scene_04": {"name": "Bridge", "entry_s": 1.0, "bpm": 120.0, "song_start_s": 36.0, "duration_s": 16.0}
    });
    fs::write(
        legacy_dir.join("metronome.json"),
        serde_json::to_string_pretty(&legacy_json).unwrap(),
    )
    .unwrap();
    let legacy_sess = RecordingSession::open(RecordingSeedInput {
        slug: "legacy-4".to_string(),
        duration_s: 200.0,
        markers: Vec::new(),
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(2),
        explicit_dir: Some(legacy_dir.clone()),
    })
    .expect("legacy 4-scene open should succeed");
    let legacy_loops = legacy_sess.loops();
    assert_eq!(
        legacy_loops.len(),
        4,
        "persisted legacy loops must never be dropped"
    );
    for (i, lp) in legacy_loops.iter().enumerate() {
        assert_eq!(lp.num, (i + 1) as i32);
        assert_eq!(lp.target_scene, (i + 1) as i32);
        assert!(lp.persisted);
    }

    let _ = fs::remove_dir_all(&wav_dir);
    let _ = fs::remove_dir_all(&legacy_dir);
}

#[test]
fn session_open_rejects_corrupt_or_unreadable_json_without_overwriting() {
    let dir = mk_temp_dir("rs_corrupt_json");
    fs::create_dir_all(dir.join("takes")).unwrap();
    let metro = dir.join("metronome.json");
    let manifest = dir.join("takes/manifest.json");
    let seed = || RecordingSeedInput {
        slug: "corrupt".to_string(),
        duration_s: 120.0,
        markers: vec![mk_marker(10.0, 1, "Intro")],
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(4),
        explicit_dir: Some(dir.clone()),
    };

    // Corrupt metronome.json syntax
    let bad_metro = "{ not valid json";
    fs::write(&metro, bad_metro).unwrap();
    let err = RecordingSession::open(seed())
        .err()
        .expect("corrupt metronome.json must fail");
    assert!(err.contains("metronome.json"), "unexpected err: {err}");
    assert_eq!(fs::read_to_string(&metro).unwrap(), bad_metro);

    // Non-object metronome.json
    fs::write(&metro, "[1, 2, 3]").unwrap();
    assert!(RecordingSession::open(seed()).is_err());
    assert_eq!(fs::read_to_string(&metro).unwrap(), "[1, 2, 3]");

    // Valid metronome.json + corrupt takes/manifest.json syntax
    fs::write(
        &metro,
        r#"{"scene_01":{"name":"Intro","entry_s":1.0,"bpm":120.0,"duration_s":10.0}}"#,
    )
    .unwrap();
    let bad_manifest = "{\"scenes\": [";
    fs::write(&manifest, bad_manifest).unwrap();
    let err = RecordingSession::open(seed())
        .err()
        .expect("corrupt manifest.json must fail");
    assert!(err.contains("manifest.json"), "unexpected err: {err}");
    assert_eq!(fs::read_to_string(&manifest).unwrap(), bad_manifest);

    // Non-object takes/manifest.json
    fs::write(&manifest, r#""hello""#).unwrap();
    assert!(RecordingSession::open(seed()).is_err());
    assert_eq!(fs::read_to_string(&manifest).unwrap(), r#""hello""#);

    // Unreadable (directory) metronome.json
    let dir2 = mk_temp_dir("rs_unreadable_metro");
    fs::create_dir_all(dir2.join("metronome.json")).unwrap();
    let err = RecordingSession::open(RecordingSeedInput {
        explicit_dir: Some(dir2.clone()),
        ..seed()
    })
    .err()
    .expect("directory at metronome.json must fail");
    assert!(err.contains("metronome.json"), "unexpected err: {err}");

    // Unreadable (directory) takes/manifest.json
    let dir3 = mk_temp_dir("rs_unreadable_manifest");
    fs::create_dir_all(dir3.join("takes/manifest.json")).unwrap();
    let err = RecordingSession::open(RecordingSeedInput {
        explicit_dir: Some(dir3.clone()),
        ..seed()
    })
    .err()
    .expect("directory at manifest.json must fail");
    assert!(err.contains("manifest.json"), "unexpected err: {err}");

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
    let _ = fs::remove_dir_all(&dir3);
}

#[test]
fn session_open_rejects_non_object_nested_json_without_overwriting() {
    let dir = mk_temp_dir("rs_nested_non_obj");
    fs::create_dir_all(dir.join("takes")).unwrap();
    let metro = dir.join("metronome.json");
    let manifest = dir.join("takes/manifest.json");
    let seed = || RecordingSeedInput {
        slug: "nested-bad".to_string(),
        duration_s: 120.0,
        markers: vec![mk_marker(10.0, 1, "Intro")],
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(4),
        explicit_dir: Some(dir.clone()),
    };

    // Non-object per-loop entry in metronome.json
    let bad_loop = r#"{"scene_01": "bad"}"#;
    fs::write(&metro, bad_loop).unwrap();
    let err = RecordingSession::open(seed())
        .err()
        .expect("non-object loop entry in metronome.json must fail");
    assert!(err.contains("metronome.json"), "unexpected err: {err}");
    assert_eq!(fs::read_to_string(&metro).unwrap(), bad_loop);

    // Valid metronome.json + non-object "scenes" in takes/manifest.json
    let good_metro = r#"{"scene_01":{"name":"Intro","entry_s":1.0,"bpm":120.0,"duration_s":10.0}}"#;
    fs::write(&metro, good_metro).unwrap();
    let bad_scenes = r#"{"scenes": "bad"}"#;
    fs::write(&manifest, bad_scenes).unwrap();
    let err = RecordingSession::open(seed())
        .err()
        .expect("non-object scenes in manifest.json must fail");
    assert!(err.contains("manifest.json"), "unexpected err: {err}");
    assert_eq!(fs::read_to_string(&manifest).unwrap(), bad_scenes);

    let _ = fs::remove_dir_all(&dir);
}

fn seed_four_markers(dir: &Path) -> RecordingSeedInput {
    RecordingSeedInput {
        slug: "siblings".to_string(),
        duration_s: 200.0,
        markers: (1..=4)
            .map(|sc| mk_marker((sc as f64) * 15.0, sc, &format!("Part {}", sc)))
            .collect(),
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(4),
        explicit_dir: Some(dir.to_path_buf()),
    }
}

#[test]
fn session_mutations_bootstrap_all_unpersisted_siblings_and_clamp() {
    // 1. update_window
    {
        let dir = mk_temp_dir("rs_boot_window");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert!(!dir.exists());
        assert!(sess.update_window("scene_02", 25.0, 45.0, 200.0).unwrap());
        assert!(
            !dir.join("takes/manifest.json").exists(),
            "must not create manifest.json"
        );
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        let loops = reopened.loops();
        assert_eq!(loops.len(), 4);
        assert!(loops.iter().all(|l| l.persisted));
        assert_eq!(loops[1].song_start_s, Some(25.0));
        assert_eq!(loops[1].duration_s, 20.0);
        // Clamping window within song duration and entry within duration - 0.5
        assert!(
            reopened
                .update_window("scene_02", 25.0, 25.2, 200.0)
                .unwrap()
        );
        let l2 = reopened.get_loop("scene_02").unwrap();
        assert_eq!(l2.duration_s, 1.0);
        assert!(l2.recording_start_s <= 0.5 + 1e-6);
        assert!(
            !reopened
                .update_window("scene_02", 25.0, 26.0, 200.0)
                .unwrap(),
            "same window is no-op"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    // 2. set_recording_start
    {
        let dir = mk_temp_dir("rs_boot_entry");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        let updated = sess.set_recording_start("scene_01", 3.4567).unwrap();
        assert_eq!(updated.recording_start_s, 3.457);
        let clamped = sess.set_recording_start("scene_01", 999.0).unwrap();
        assert!((clamped.recording_start_s - (clamped.duration_s - 0.5)).abs() < 1e-6);
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert_eq!(reopened.loops().len(), 4);
        assert!(reopened.loops().iter().all(|l| l.persisted));
        assert_eq!(
            reopened.get_loop("scene_01").unwrap().recording_start_s,
            clamped.recording_start_s
        );
        assert!(sess.set_recording_start("scene_01", f64::NAN).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    // 3. set_bpm
    {
        let dir = mk_temp_dir("rs_boot_bpm");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        let updated = sess.set_bpm("scene_03", 132.46).unwrap();
        assert_eq!(updated.bpm, 132.5);
        let hi = sess.set_bpm("scene_03", 300.0).unwrap();
        assert_eq!(hi.bpm, 240.0);
        let lo = sess.set_bpm("scene_03", 10.0).unwrap();
        assert_eq!(lo.bpm, 40.0);
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert_eq!(reopened.loops().len(), 4);
        assert!(reopened.loops().iter().all(|l| l.persisted));
        assert_eq!(reopened.get_loop("scene_03").unwrap().bpm, 40.0);
        assert!(sess.set_bpm("scene_03", f64::INFINITY).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    // 4. reset_defaults
    {
        let dir = mk_temp_dir("rs_boot_reset");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        let orig = sess.get_loop("scene_04").unwrap();
        let _ = sess.reset_defaults("scene_04").unwrap();
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert_eq!(reopened.loops().len(), 4);
        assert!(reopened.loops().iter().all(|l| l.persisted));
        assert_eq!(reopened.get_loop("scene_04").unwrap().bpm, orig.default_bpm);
        assert_eq!(
            reopened.get_loop("scene_04").unwrap().recording_start_s,
            orig.default_recording_start_s
        );
        let _ = fs::remove_dir_all(&dir);
    }

    // 5. add_loop
    {
        let dir = mk_temp_dir("rs_boot_add");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        let added = sess
            .add_loop(80.0, 200.0, &TabTimingMap::default())
            .unwrap();
        assert_eq!(added.key, "scene_05");
        assert_eq!(added.num, 5);
        assert!(added.persisted);
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert_eq!(reopened.loops().len(), 5);
        assert!(reopened.loops().iter().all(|l| l.persisted));
        assert!(!dir.join("takes/manifest.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    // 6. group_loops & ungroup_loop
    {
        let dir = mk_temp_dir("rs_boot_group");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert!(!sess.group_loops(1, 1).unwrap());
        assert!(!sess.ungroup_loop(1, 4).unwrap());
        assert!(sess.group_loops(3, 1).unwrap());
        assert_eq!(loop_badges(&sess.loops()), vec!["S1", "2a", "S3", "2b"]);
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert_eq!(reopened.loops().len(), 4);
        assert!(reopened.loops().iter().all(|l| l.persisted));
        assert_eq!(reopened.loops()[3].target_scene, 2);
        assert!(reopened.ungroup_loop(3, 4).unwrap());
        assert_eq!(reopened.loops()[3].target_scene, 4);
        assert_eq!(loop_badges(&reopened.loops()), vec!["S1", "S2", "S3", "S4"]);
        let _ = fs::remove_dir_all(&dir);
    }

    // 7. ensure_persisted
    {
        let dir = mk_temp_dir("rs_boot_ensure");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert!(!dir.exists());
        sess.ensure_persisted().unwrap();
        assert!(dir.join("metronome.json").is_file());
        assert!(!dir.join("takes/manifest.json").exists());
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert_eq!(reopened.loops().len(), 4);
        assert!(reopened.loops().iter().all(|l| l.persisted));
        let _ = fs::remove_dir_all(&dir);
    }

    // 8. Preserves unknown top-level and per-loop keys in metronome.json
    {
        let dir = mk_temp_dir("rs_preserve_unknown");
        fs::create_dir_all(&dir).unwrap();
        let raw = json!({
            "custom_top": {"hello": "world"},
            "scene_01": {
                "name": "Intro",
                "entry_s": 1.0,
                "bpm": 120.0,
                "duration_s": 10.0,
                "custom_loop_key": 42
            }
        });
        fs::write(
            dir.join("metronome.json"),
            serde_json::to_string_pretty(&raw).unwrap(),
        )
        .unwrap();
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        let _ = sess.set_bpm("scene_01", 125.0).unwrap();
        let disk: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("metronome.json")).unwrap()).unwrap();
        assert_eq!(disk["custom_top"], json!({"hello": "world"}));
        assert_eq!(disk["scene_01"]["custom_loop_key"], 42);
        assert_eq!(disk["scene_01"]["bpm"], 125.0);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn session_primary_first_write_order_rollback_and_mirror_auto_heal() {
    // Part 1: Primary write failure aborts before touching manifest.json and rolls back memory
    {
        let dir = mk_temp_dir("rs_primary_fail");
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        let orig_loops = sess.loops();

        // Create an existing valid manifest.json sentinel
        fs::create_dir_all(dir.join("takes")).unwrap();
        let manifest_path = dir.join("takes/manifest.json");
        let sentinel = r#"{"scenes":{},"custom_sentinel":true}"#;
        fs::write(&manifest_path, sentinel).unwrap();

        // Reopen with valid manifest.json so session knows it exists, then block metronome.json
        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        fs::create_dir_all(dir.join("metronome.json")).unwrap();

        assert!(sess.set_bpm("scene_01", 150.0).is_err());
        assert_eq!(
            sess.loops(),
            orig_loops,
            "set_bpm must roll back memory on primary failure"
        );

        assert!(sess.set_recording_start("scene_01", 4.0).is_err());
        assert_eq!(sess.loops(), orig_loops);

        assert!(sess.update_window("scene_01", 5.0, 25.0, 200.0).is_err());
        assert_eq!(sess.loops(), orig_loops);

        assert!(sess.reset_defaults("scene_01").is_err());
        assert_eq!(sess.loops(), orig_loops);

        assert!(
            sess.add_loop(100.0, 200.0, &TabTimingMap::default())
                .is_err()
        );
        assert_eq!(sess.loops(), orig_loops);

        assert!(sess.group_loops(3, 1).is_err());
        assert_eq!(sess.loops(), orig_loops);

        assert!(sess.ensure_persisted().is_err());
        assert_eq!(sess.loops(), orig_loops);

        // Secondary file must never have been touched
        assert_eq!(fs::read_to_string(&manifest_path).unwrap(), sentinel);
        let _ = fs::remove_dir_all(&dir);
    }

    // Part 2: Primary succeeds + existing manifest.json mirror fails -> keeps primary commit, returns Err, auto-heals
    {
        let dir = mk_temp_dir("rs_mirror_fail");
        fs::create_dir_all(dir.join("takes")).unwrap();
        let manifest_path = dir.join("takes/manifest.json");
        let stale_manifest = r#"{"scenes":{"scene_01":{"num":1,"target_scene":1,"name":"Part 1","backing_wav":"","backing_duration":20.0,"entry_s":2.0,"bpm":110.0,"takes":[],"skipped":true}}}"#;
        fs::write(&manifest_path, stale_manifest).unwrap();

        let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        // Force mirror write failure after open
        fs::remove_file(&manifest_path).unwrap();
        fs::create_dir(&manifest_path).unwrap();

        let err = sess
            .set_bpm("scene_01", 142.0)
            .expect_err("mirror failure must return Err");
        assert!(err.contains("manifest.json"), "unexpected err: {err}");

        // Primary metronome.json and in-memory loop state stay committed (with siblings bootstrapped)
        let metro_disk: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("metronome.json")).unwrap()).unwrap();
        assert_eq!(metro_disk["scene_01"]["bpm"], 142.0);
        assert!(metro_disk.get("scene_02").is_some());
        assert!(metro_disk.get("scene_03").is_some());
        assert!(metro_disk.get("scene_04").is_some());
        assert_eq!(sess.get_loop("scene_01").unwrap().bpm, 142.0);
        assert!(sess.loops().iter().all(|l| l.persisted));

        // Restore writable stale manifest.json and verify ensure_persisted() auto-heals it
        fs::remove_dir(&manifest_path).unwrap();
        fs::write(&manifest_path, stale_manifest).unwrap();
        sess.ensure_persisted()
            .expect("auto-heal ensure_persisted should succeed");
        let healed: Value =
            serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(healed["scenes"]["scene_01"]["bpm"], 142.0);

        // Also verify reopen auto-heals from committed metronome.json when manifest.json is stale
        fs::write(&manifest_path, stale_manifest).unwrap();
        let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
        assert_eq!(reopened.get_loop("scene_01").unwrap().bpm, 142.0);
        reopened.ensure_persisted().unwrap();
        let healed2: Value =
            serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(healed2["scenes"]["scene_01"]["bpm"], 142.0);

        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn session_take_lifecycle_schema_pruning_and_offset_cleanup() {
    let dir = mk_temp_dir("rs_take_lifecycle");
    let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    assert!(sess.group_loops(3, 1).unwrap()); // scene_04 -> target_scene 2 alongside scene_02

    assert!(sess.loop_takes("scene_01").skipped);
    assert!(sess.loop_takes("scene_02").skipped);

    let t1 = sess
        .add_take("scene_02", &vec![0.1f32; 4800], 1.25)
        .unwrap();
    let t2 = sess
        .add_take("scene_02", &vec![0.2f32; 4800], 2.50)
        .unwrap();
    let t4 = sess
        .add_take("scene_04", &vec![0.3f32; 4800], 0.75)
        .unwrap();

    let s2 = sess.loop_takes("scene_02");
    assert!(!s2.skipped);
    assert_eq!(s2.main_take.as_deref(), Some(t2.id.as_str()));
    assert_eq!(s2.main_backing_offset_s, Some(2.5));
    assert!(dir.join("takes/scene_02/main.f32").is_file());
    assert!(dir.join("takes/scene_02/main.wav").is_file());

    // set_main_take switches main take and offset
    sess.set_main_take("scene_02", &t1.id).unwrap();
    let s2 = sess.loop_takes("scene_02");
    assert_eq!(s2.main_take.as_deref(), Some(t1.id.as_str()));
    assert_eq!(s2.main_backing_offset_s, Some(1.25));

    // Missing take returns Err
    assert!(sess.set_main_take("scene_02", "take_999").is_err());

    // Verify exact reamp.py on-disk JSON schema
    let manifest_path = dir.join("takes/manifest.json");
    let disk: Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(disk["scenes"]["scene_01"]["skipped"], true);
    assert_eq!(disk["scenes"]["scene_02"]["skipped"], false);
    assert_eq!(disk["scenes"]["scene_02"]["main_take"], t1.id);
    assert_eq!(disk["scenes"]["scene_02"]["main_backing_offset_s"], 1.25);
    assert!(
        disk["scenes"]["scene_02"]["main_f32"]
            .as_str()
            .unwrap()
            .replace('\\', "/")
            .ends_with("scene_02/main.f32")
    );
    assert!(
        disk["scenes"]["scene_02"]["main_wav"]
            .as_str()
            .unwrap()
            .replace('\\', "/")
            .ends_with("scene_02/main.wav")
    );
    assert_eq!(
        disk["target_scenes"]["2"]["slots"],
        json!(["scene_02", "scene_04"])
    );
    assert_eq!(
        disk["target_scenes"]["2"]["main_takes"][0]["slot"],
        "scene_02"
    );
    assert_eq!(
        disk["target_scenes"]["2"]["main_takes"][1]["slot"],
        "scene_04"
    );
    assert_eq!(disk["target_scenes"]["2"]["skipped"], false);
    assert_eq!(disk["target_scenes"]["1"]["skipped"], true);

    let groups = sess.target_scene_groups();
    assert_eq!(groups[&2].loop_keys, vec!["scene_02", "scene_04"]);
    assert_eq!(groups[&2].main_takes.len(), 2);
    assert_eq!(groups[&2].main_takes[0].loop_key, "scene_02");
    assert_eq!(groups[&2].main_takes[1].main_take, t4.id);

    // Delete current main -> falls back to remaining take (t2) with its offset (2.5)
    sess.delete_take("scene_02", &t1.id).unwrap();
    let s2 = sess.loop_takes("scene_02");
    assert_eq!(s2.main_take.as_deref(), Some(t2.id.as_str()));
    assert_eq!(s2.main_backing_offset_s, Some(2.5));

    // Delete last take -> nulls ALL four main fields including main_backing_offset_s and marks skipped
    sess.delete_take("scene_02", &t2.id).unwrap();
    let s2 = sess.loop_takes("scene_02");
    assert!(s2.skipped);
    assert_eq!(s2.main_take, None);
    assert_eq!(s2.main_f32, None);
    assert_eq!(s2.main_wav, None);
    assert_eq!(s2.main_backing_offset_s, None);
    assert!(!dir.join("takes/scene_02/main.f32").exists());
    assert!(!dir.join("takes/scene_02/main.wav").exists());
    let disk_after: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(disk_after["scenes"]["scene_02"]["main_take"], Value::Null);
    assert_eq!(disk_after["scenes"]["scene_02"]["main_f32"], Value::Null);
    assert_eq!(disk_after["scenes"]["scene_02"]["main_wav"], Value::Null);
    assert_eq!(
        disk_after["scenes"]["scene_02"]["main_backing_offset_s"],
        Value::Null
    );
    assert_eq!(disk_after["scenes"]["scene_02"]["skipped"], true);
    let groups_after = sess.target_scene_groups();
    assert!(
        !groups_after[&2].skipped,
        "group 2 stays active while scene_04 still has a take"
    );
    assert_eq!(groups_after[&2].main_takes.len(), 1);
    assert_eq!(groups_after[&2].main_takes[0].loop_key, "scene_04");

    // Missing .f32 file pruned on open nulls all four main fields including main_backing_offset_s
    fs::remove_file(&t4.f32_path).unwrap();
    let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    let s4 = reopened.loop_takes("scene_04");
    assert!(s4.takes.is_empty());
    assert!(s4.skipped);
    assert_eq!(s4.main_take, None);
    assert_eq!(s4.main_f32, None);
    assert_eq!(s4.main_wav, None);
    assert_eq!(s4.main_backing_offset_s, None);
    reopened.ensure_persisted().unwrap();
    let pruned_disk: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(
        pruned_disk["scenes"]["scene_04"]["main_backing_offset_s"],
        Value::Null
    );
    assert_eq!(pruned_disk["scenes"]["scene_04"]["skipped"], true);

    // Manifest write failure during delete_take rolls back in-memory state and preserves take file
    let t5 = reopened
        .add_take("scene_01", &vec![0.1f32; 4800], 0.5)
        .unwrap();
    fs::remove_file(&manifest_path).unwrap();
    fs::create_dir(&manifest_path).unwrap();
    assert!(reopened.delete_take("scene_01", &t5.id).is_err());
    assert_eq!(reopened.loop_takes("scene_01").takes.len(), 1);
    assert!(
        Path::new(&t5.f32_path).is_file(),
        "take file must not be deleted if manifest save failed"
    );
    assert!(reopened.set_main_take("scene_01", &t5.id).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn session_main_files_unchanged_when_manifest_write_fails() {
    let dir = mk_temp_dir("rs_main_no_diverge");
    let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    let manifest_path = dir.join("takes/manifest.json");
    let scene_dir = dir.join("takes/scene_01");
    let main_f32 = scene_dir.join("main.f32");
    let main_wav = scene_dir.join("main.wav");

    let t1 = sess.add_take("scene_01", &vec![0.1f32; 4800], 0.5).unwrap();
    let t2 = sess.add_take("scene_01", &vec![0.4f32; 4800], 1.0).unwrap();
    assert_eq!(
        sess.loop_takes("scene_01").main_take.as_deref(),
        Some(t2.id.as_str())
    );

    let orig_main_f32 = fs::read(&main_f32).unwrap();
    let orig_main_wav = fs::read(&main_wav).unwrap();
    assert_eq!(orig_main_f32, fs::read(&t2.f32_path).unwrap());
    assert_eq!(orig_main_wav, fs::read(&t2.wav_path).unwrap());
    let orig_manifest = fs::read_to_string(&manifest_path).unwrap();

    // Force manifest.json write failure
    fs::remove_file(&manifest_path).unwrap();
    fs::create_dir(&manifest_path).unwrap();

    // 1. set_main_take to t1 fails -> main.{f32,wav} must stay at t2 bytes, no .tmp left
    assert!(sess.set_main_take("scene_01", &t1.id).is_err());
    assert_eq!(
        fs::read(&main_f32).unwrap(),
        orig_main_f32,
        "set_main_take must not clobber main.f32 on manifest failure"
    );
    assert_eq!(
        fs::read(&main_wav).unwrap(),
        orig_main_wav,
        "set_main_take must not clobber main.wav on manifest failure"
    );
    assert_eq!(
        sess.loop_takes("scene_01").main_take.as_deref(),
        Some(t2.id.as_str())
    );
    assert!(!scene_dir.join("main.f32.tmp").exists());
    assert!(!scene_dir.join("main.wav.tmp").exists());

    // 2. add_take fails -> main.{f32,wav} must stay at t2 bytes, new take files removed, no .tmp left
    assert!(sess.add_take("scene_01", &vec![0.7f32; 4800], 1.5).is_err());
    assert_eq!(
        fs::read(&main_f32).unwrap(),
        orig_main_f32,
        "add_take must not clobber main.f32 on manifest failure"
    );
    assert_eq!(
        fs::read(&main_wav).unwrap(),
        orig_main_wav,
        "add_take must not clobber main.wav on manifest failure"
    );
    assert_eq!(sess.loop_takes("scene_01").takes.len(), 2);
    assert_eq!(
        sess.loop_takes("scene_01").main_take.as_deref(),
        Some(t2.id.as_str())
    );
    assert!(!scene_dir.join("take_003.f32").exists());
    assert!(!scene_dir.join("take_003.wav").exists());
    assert!(!scene_dir.join("main.f32.tmp").exists());
    assert!(!scene_dir.join("main.wav.tmp").exists());

    // 3. delete_take on current main (t2, with fallback t1) fails -> main.{f32,wav} must stay at t2 bytes, t2 preserved
    assert!(sess.delete_take("scene_01", &t2.id).is_err());
    assert_eq!(
        fs::read(&main_f32).unwrap(),
        orig_main_f32,
        "delete_take must not clobber main.f32 on manifest failure"
    );
    assert_eq!(
        fs::read(&main_wav).unwrap(),
        orig_main_wav,
        "delete_take must not clobber main.wav on manifest failure"
    );
    assert_eq!(sess.loop_takes("scene_01").takes.len(), 2);
    assert_eq!(
        sess.loop_takes("scene_01").main_take.as_deref(),
        Some(t2.id.as_str())
    );
    assert!(Path::new(&t2.f32_path).is_file());
    assert!(!scene_dir.join("main.f32.tmp").exists());
    assert!(!scene_dir.join("main.wav.tmp").exists());

    // Restore manifest and verify consistency with disk
    fs::remove_dir(&manifest_path).unwrap();
    fs::write(&manifest_path, orig_manifest).unwrap();
    let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    assert_eq!(
        reopened.loop_takes("scene_01").main_take.as_deref(),
        Some(t2.id.as_str())
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn resolve_fallback_bpm_matches_slug_and_reads_lowest_numbered_loop() {
    let dir_a = mk_temp_dir("rs_fb_bpm_a");
    let dir_b = mk_temp_dir("rs_fb_bpm_b");
    let dir_c = mk_temp_dir("rs_fb_bpm_c");

    let sess_a = RecordingSession::open(RecordingSeedInput {
        slug: "song-a".to_string(),
        duration_s: 120.0,
        markers: vec![mk_marker(10.0, 3, "Bridge"), mk_marker(30.0, 5, "Outro")],
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(8),
        explicit_dir: Some(dir_a.clone()),
    })
    .unwrap();
    let _ = sess_a.set_bpm("scene_03", 137.0).unwrap();
    let _ = sess_a.set_bpm("scene_05", 92.0).unwrap();

    // Matching slug uses active session's lowest-numbered loop (scene_03)
    assert_eq!(
        resolve_fallback_bpm(Some(&sess_a), "song-a", &dir_a),
        Some(137.0)
    );

    // Mismatching slug ignores stale session and reads target song's metronome.json
    fs::create_dir_all(&dir_b).unwrap();
    let b_json = json!({
        "scene_02": {"name": "Invalid", "bpm": 0.0},
        "scene_10": {"name": "Late", "bpm": 98.0},
        "scene_03": {"name": "Chorus", "bpm": 124.5}
    });
    fs::write(
        dir_b.join("metronome.json"),
        serde_json::to_string_pretty(&b_json).unwrap(),
    )
    .unwrap();
    assert_eq!(
        resolve_fallback_bpm(Some(&sess_a), "song-b", &dir_b),
        Some(124.5),
        "must ignore stale song-a session and skip invalid scene_02, picking numeric lowest valid scene_03"
    );
    assert_eq!(resolve_fallback_bpm(None, "song-b", &dir_b), Some(124.5));

    // Missing or corrupt metronome.json returns None
    assert_eq!(resolve_fallback_bpm(None, "song-c", &dir_c), None);
    fs::create_dir_all(&dir_c).unwrap();
    fs::write(dir_c.join("metronome.json"), "{bad json").unwrap();
    assert_eq!(resolve_fallback_bpm(None, "song-c", &dir_c), None);

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
    let _ = fs::remove_dir_all(&dir_c);
}

#[test]
fn recording_session_is_clone_send_sync_and_shared() {
    fn assert_send_sync_clone<T: Send + Sync + Clone>() {}
    assert_send_sync_clone::<RecordingSession>();

    let dir = mk_temp_dir("rs_shared_handle");
    let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    let handle = sess.clone();
    std::thread::spawn(move || {
        let _ = handle.set_bpm("scene_01", 128.0).unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(sess.get_loop("scene_01").unwrap().bpm, 128.0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn session_add_take_rejects_unknown_loop_key() {
    let dir = mk_temp_dir("rs_add_take_unknown");
    let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    let err = sess.add_take("scene_99", &vec![0.1f32; 480], 0.5);
    assert!(err.is_err(), "expected unknown loop_key to be rejected");
    assert!(!dir.join("takes/scene_99").exists());
    assert!(!dir.join("takes/manifest.json").exists());
    assert!(sess.loop_takes("scene_99").takes.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn session_add_take_rejects_path_traversal_and_invalid_loop_keys() {
    let dir = mk_temp_dir("rs_add_take_traversal");
    let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    let bad_keys = [
        "",
        ".",
        "..",
        "../escape",
        "../../tmp/pwn",
        "scene_01/../escape",
        "scene_01/sub",
        "scene_01\\sub",
        "scene 01",
        "scene_01\0",
    ];
    for key in bad_keys {
        assert!(
            sess.add_take(key, &vec![0.1f32; 480], 0.5).is_err(),
            "expected invalid loop_key {key:?} to be rejected"
        );
    }
    assert!(!dir.join("takes").exists());
    assert!(!dir.join("escape").exists());

    // Even if metronome.json contains a crafted traversal key, add_take must reject it.
    let crafted_dir = mk_temp_dir("rs_add_take_crafted_key");
    fs::create_dir_all(&crafted_dir).unwrap();
    let crafted_key = "scene_01/../escape";
    let crafted_metro = json!({
        crafted_key: {
            "name": "Crafted",
            "target_scene": 1,
            "entry_s": 0.0,
            "bpm": 120.0,
            "default_entry_s": 0.0,
            "default_bpm": 120.0,
            "count_in_beats": 4,
            "song_start_s": 0.0,
            "duration_s": 10.0
        }
    });
    fs::write(
        crafted_dir.join("metronome.json"),
        serde_json::to_string_pretty(&crafted_metro).unwrap(),
    )
    .unwrap();
    let crafted_sess = RecordingSession::open(seed_four_markers(&crafted_dir)).unwrap();
    assert!(
        crafted_sess
            .add_take(crafted_key, &vec![0.1f32; 480], 0.5)
            .is_err(),
        "crafted traversal key from metronome.json must still be rejected"
    );
    assert!(!crafted_dir.join("takes").exists());
    assert!(!crafted_dir.join("escape").exists());

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&crafted_dir);
}

#[test]
fn session_add_take_concurrent_calls_produce_distinct_takes() {
    let dir = mk_temp_dir("rs_add_take_concurrent");
    let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
    let s1 = sess.clone();
    let s2 = sess.clone();
    let h1 = std::thread::spawn(move || s1.add_take("scene_01", &vec![0.1f32; 4800], 0.5));
    let h2 = std::thread::spawn(move || s2.add_take("scene_01", &vec![0.2f32; 4800], 1.0));
    let r1 = h1.join().unwrap().expect("thread 1 add_take");
    let r2 = h2.join().unwrap().expect("thread 2 add_take");
    let mut ids = vec![r1.id.clone(), r2.id.clone()];
    ids.sort();
    assert_eq!(ids, vec!["take_001", "take_002"]);
    assert!(Path::new(&r1.f32_path).is_file());
    assert!(Path::new(&r2.f32_path).is_file());
    let summary = sess.loop_takes("scene_01");
    assert_eq!(summary.takes.len(), 2);
    let _ = fs::remove_dir_all(&dir);
}
