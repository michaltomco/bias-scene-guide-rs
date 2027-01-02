use super::*;
use std::path::PathBuf;

fn mk_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bias_prefs_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

#[test]
fn test_launch_bias_on_start_pref_default_and_roundtrip() {
    assert!(UserPrefs::default().launch_bias_on_start);

    let dir = mk_temp_dir("launch_bias_on_start");
    let state_file = dir.join("state.json");

    // Missing key in existing state.json defaults to true
    fs::write(&state_file, r#"{"auto_switch":true,"card_width":1040}"#).unwrap();
    let loaded = load_prefs(&state_file);
    assert!(loaded.launch_bias_on_start);
    assert!(loaded.auto_switch);

    // Explicit false round-trips
    let mut p = loaded;
    p.launch_bias_on_start = false;
    save_prefs(&state_file, &p).unwrap();
    assert!(!load_prefs(&state_file).launch_bias_on_start);

    // Explicit true round-trips
    p.launch_bias_on_start = true;
    save_prefs(&state_file, &p).unwrap();
    assert!(load_prefs(&state_file).launch_bias_on_start);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_design_system_prefs_defaults_and_roundtrip() {
    let expected_theme = if cfg!(windows) {
        ThemeMode::Dark
    } else {
        ThemeMode::System
    };
    let defaults = UserPrefs::default();
    assert_eq!(defaults.theme_mode, expected_theme);
    assert_eq!(defaults.hover_help_delay, HoverHelpDelay::FiveSeconds);
    assert_eq!(defaults.hover_help_delay.as_ms(), 5000);
    assert_eq!(defaults.practice_hub_tab, PracticeHubTab::Routines);

    let dir = mk_temp_dir("design_system_prefs");
    let state_file = dir.join("state.json");

    // Legacy file without new keys gets defaults
    fs::write(&state_file, r#"{"auto_switch":true}"#).unwrap();
    let legacy = load_prefs(&state_file);
    assert_eq!(legacy.theme_mode, expected_theme);
    assert_eq!(legacy.hover_help_delay, HoverHelpDelay::FiveSeconds);
    assert_eq!(legacy.practice_hub_tab, PracticeHubTab::Routines);

    // Numeric ms values are also accepted
    fs::write(&state_file, r#"{"hover_help_delay":2000}"#).unwrap();
    assert_eq!(
        load_prefs(&state_file).hover_help_delay,
        HoverHelpDelay::TwoSeconds
    );
    fs::write(&state_file, r#"{"hover_help_delay":0}"#).unwrap();
    assert_eq!(
        load_prefs(&state_file).hover_help_delay,
        HoverHelpDelay::Off
    );

    // Explicit round-trip
    let mut p = legacy;
    p.theme_mode = ThemeMode::Light;
    p.hover_help_delay = HoverHelpDelay::TwoSeconds;
    p.practice_hub_tab = PracticeHubTab::Licks;
    save_prefs(&state_file, &p).unwrap();
    let loaded = load_prefs(&state_file);
    assert_eq!(loaded.theme_mode, ThemeMode::Light);
    assert_eq!(loaded.hover_help_delay, HoverHelpDelay::TwoSeconds);
    assert_eq!(loaded.practice_hub_tab, PracticeHubTab::Licks);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_user_prefs_metronome_roundtrip_legacy_and_clamping() {
    let dir = mk_temp_dir("metronome");
    let state_file = dir.join("state.json");

    // Defaults when missing
    let missing = load_prefs(&state_file);
    assert_eq!(missing.metronome_volume, DEFAULT_METRO_VOL);
    assert_eq!(missing.metronome_sound, MetronomeSound::Woodblock);

    // Round-trip every preset with volume
    for (idx, &sound) in MetronomeSound::ALL.iter().enumerate() {
        let prefs = UserPrefs {
            metronome_volume: 20 + idx as i32 * 15,
            metronome_sound: sound,
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        let loaded = load_prefs(&state_file);
        assert_eq!(loaded.metronome_sound, sound);
        assert_eq!(loaded.metronome_volume, prefs.metronome_volume);
    }

    // Clamping on save and load
    save_prefs(
        &state_file,
        &UserPrefs {
            metronome_volume: 145,
            metronome_sound: MetronomeSound::Cowbell,
            ..UserPrefs::default()
        },
    )
    .unwrap();
    assert_eq!(load_prefs(&state_file).metronome_volume, 100);
    assert_eq!(
        load_prefs(&state_file).metronome_sound,
        MetronomeSound::Cowbell
    );

    save_prefs(
        &state_file,
        &UserPrefs {
            metronome_volume: -12,
            metronome_sound: MetronomeSound::Rimshot,
            ..UserPrefs::default()
        },
    )
    .unwrap();
    assert_eq!(load_prefs(&state_file).metronome_volume, 0);
    assert_eq!(
        load_prefs(&state_file).metronome_sound,
        MetronomeSound::Rimshot
    );

    // Legacy state.json missing metronome_sound defaults safely to Woodblock
    fs::write(
        &state_file,
        r#"{"auto_switch":true,"card_width":900,"card_height":600,"metronome_volume":150}"#,
    )
    .unwrap();
    let legacy = load_prefs(&state_file);
    assert!(legacy.auto_switch);
    assert_eq!(legacy.card_width, 900);
    assert_eq!(legacy.metronome_volume, 100);
    assert_eq!(legacy.metronome_sound, MetronomeSound::Woodblock);

    // Unknown metronome_sound falls back to Woodblock
    fs::write(
        &state_file,
        r#"{"metronome_volume":-5,"metronome_sound":"laser_cat"}"#,
    )
    .unwrap();
    let unknown = load_prefs(&state_file);
    assert_eq!(unknown.metronome_volume, 0);
    assert_eq!(unknown.metronome_sound, MetronomeSound::Woodblock);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_user_prefs_loop_count_in_roundtrip_and_legacy_default() {
    let dir = mk_temp_dir("loop_count_in");
    let state_file = dir.join("state.json");

    // Missing file defaults both flags to false
    let missing = load_prefs(&state_file);
    assert!(!missing.loop_count_in);
    assert!(!missing.loop_silent_count_in);

    // Legacy state.json missing both keys defaults safely to false
    fs::write(
        &state_file,
        r#"{"auto_switch":true,"card_width":920,"card_height":600,"metronome_volume":75,"metronome_sound":"cowbell"}"#,
    )
    .unwrap();
    let legacy = load_prefs(&state_file);
    assert!(legacy.auto_switch);
    assert_eq!(legacy.metronome_sound, MetronomeSound::Cowbell);
    assert!(!legacy.loop_count_in);
    assert!(!legacy.loop_silent_count_in);

    // Round-trip all combinations
    for &(ci, sci) in &[(true, false), (true, true), (false, true), (false, false)] {
        let prefs = UserPrefs {
            loop_count_in: ci,
            loop_silent_count_in: sci,
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        let loaded = load_prefs(&state_file);
        assert_eq!(loaded.loop_count_in, ci);
        assert_eq!(loaded.loop_silent_count_in, sci);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_user_prefs_last_preset_set_id_roundtrip_and_legacy_default() {
    let dir = mk_temp_dir("last_preset_set_id");
    let state_file = dir.join("state.json");

    assert_eq!(UserPrefs::default().last_preset_set_id, "");
    fs::write(
        &state_file,
        r#"{"last_song":"pneuma","last_preset_uuid":"u1"}"#,
    )
    .unwrap();
    let legacy = load_prefs(&state_file);
    assert_eq!(legacy.last_song, "pneuma");
    assert_eq!(legacy.last_preset_uuid, "u1");
    assert_eq!(legacy.last_preset_set_id, "");

    let prefs = UserPrefs {
        last_song: "pneuma".to_string(),
        last_preset_uuid: String::new(),
        last_preset_set_id: "auto:u1,u2".to_string(),
        ..UserPrefs::default()
    };
    save_prefs(&state_file, &prefs).unwrap();
    let reloaded = load_prefs(&state_file);
    assert_eq!(reloaded.last_preset_set_id, "auto:u1,u2");
    assert_eq!(reloaded.last_preset_uuid, "");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_save_prefs_reports_write_failure() {
    let dir = mk_temp_dir("write_failure");
    // Point state_file at an existing directory so atomic rename always fails with EISDIR.
    let dir_as_file = dir.join("state.json");
    fs::create_dir_all(&dir_as_file).unwrap();

    let err = save_prefs(&dir_as_file, &UserPrefs::default())
        .expect_err("saving prefs over a directory must return Err");
    assert!(
        !err.to_string().is_empty(),
        "error message should be descriptive"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_practice_latency_ms_default_legacy_roundtrip_clamping_and_auto_policy() {
    let dir = mk_temp_dir("practice_latency");
    let state_file = dir.join("state.json");

    assert_eq!(
        UserPrefs::default().practice_latency_ms,
        DEFAULT_PRACTICE_LATENCY_MS
    );
    assert_eq!(DEFAULT_PRACTICE_LATENCY_MS, 0);

    // Missing file defaults to 0
    assert_eq!(load_prefs(&state_file).practice_latency_ms, 0);

    // Legacy state.json missing practice_latency_ms defaults to 0
    fs::write(&state_file, r#"{"auto_switch":true,"card_width":920}"#).unwrap();
    let legacy = load_prefs(&state_file);
    assert!(legacy.auto_switch);
    assert_eq!(legacy.practice_latency_ms, 0);

    // Round-trip negative, zero, and positive values
    for ms in [-100, -37, 0, 14, 100] {
        let prefs = UserPrefs {
            practice_latency_ms: ms,
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        assert_eq!(load_prefs(&state_file).practice_latency_ms, ms);
    }

    // Clamping on save
    save_prefs(
        &state_file,
        &UserPrefs {
            practice_latency_ms: 250,
            ..UserPrefs::default()
        },
    )
    .unwrap();
    assert_eq!(load_prefs(&state_file).practice_latency_ms, 100);

    save_prefs(
        &state_file,
        &UserPrefs {
            practice_latency_ms: -250,
            ..UserPrefs::default()
        },
    )
    .unwrap();
    assert_eq!(load_prefs(&state_file).practice_latency_ms, -100);

    // Clamping on load
    fs::write(&state_file, r#"{"practice_latency_ms":180}"#).unwrap();
    assert_eq!(load_prefs(&state_file).practice_latency_ms, 100);
    fs::write(&state_file, r#"{"practice_latency_ms":-180}"#).unwrap();
    assert_eq!(load_prefs(&state_file).practice_latency_ms, -100);

    // Standalone auto_apply_practice_latency policy helper
    assert_eq!(auto_apply_practice_latency(0, 32), Some(32));
    assert_eq!(auto_apply_practice_latency(0, 150), Some(100));
    assert_eq!(auto_apply_practice_latency(0, -150), Some(-100));
    assert_eq!(auto_apply_practice_latency(12, 32), None);

    // Auto calibration updates default ONLY when practice_latency_ms == 0
    let mut p = UserPrefs::default();
    assert!(p.apply_auto_practice_latency(32));
    assert_eq!(p.practice_latency_ms, 32);

    // Subsequent Auto does NOT overwrite non-zero default
    assert!(!p.apply_auto_practice_latency(-15));
    assert_eq!(p.practice_latency_ms, 32);

    // Manual stepper always updates and clamps
    assert_eq!(p.apply_manual_practice_latency(-140), -100);
    assert_eq!(p.practice_latency_ms, -100);
    assert_eq!(p.apply_manual_practice_latency(0), 0);
    assert_eq!(p.practice_latency_ms, 0);

    // Once manually reset to 0, Auto may update it again (with clamping)
    assert!(p.apply_auto_practice_latency(150));
    assert_eq!(p.practice_latency_ms, 100);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_metronome_offset_ms_roundtrip_legacy_and_clamp() {
    let dir = mk_temp_dir("metro_offset");
    let state_file = dir.join("state.json");
    assert_eq!(UserPrefs::default().metronome_offset_ms, 0);
    assert_eq!(load_prefs(&state_file).metronome_offset_ms, 0);

    fs::write(&state_file, r#"{"metronome_volume":50}"#).unwrap();
    assert_eq!(load_prefs(&state_file).metronome_offset_ms, 0);

    for ms in [-2000, -120, 0, 80, 2000] {
        save_prefs(
            &state_file,
            &UserPrefs {
                metronome_offset_ms: ms,
                ..UserPrefs::default()
            },
        )
        .unwrap();
        assert_eq!(load_prefs(&state_file).metronome_offset_ms, ms);
    }

    save_prefs(
        &state_file,
        &UserPrefs {
            metronome_offset_ms: 5000,
            ..UserPrefs::default()
        },
    )
    .unwrap();
    assert_eq!(load_prefs(&state_file).metronome_offset_ms, 2000);

    fs::write(&state_file, r#"{"metronome_offset_ms":-5000}"#).unwrap();
    assert_eq!(load_prefs(&state_file).metronome_offset_ms, -2000);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_routine_prefs_defaults_legacy_and_roundtrip() {
    let dir = mk_temp_dir("routine_prefs");
    let state_file = dir.join("state.json");

    assert!(UserPrefs::default().routine_cue_chime);
    assert_eq!(UserPrefs::default().last_routine_id, "");

    // Missing file defaults cleanly
    let missing = load_prefs(&state_file);
    assert!(missing.routine_cue_chime);
    assert_eq!(missing.last_routine_id, "");

    // Legacy state.json missing both keys preserves backward compatibility
    fs::write(&state_file, r#"{"auto_switch":true,"last_song":"pneuma"}"#).unwrap();
    let legacy = load_prefs(&state_file);
    assert!(legacy.auto_switch);
    assert_eq!(legacy.last_song, "pneuma");
    assert!(legacy.routine_cue_chime);
    assert_eq!(legacy.last_routine_id, "");

    // Explicit values round-trip
    let prefs = UserPrefs {
        routine_cue_chime: false,
        last_routine_id: "routine-42".to_string(),
        ..UserPrefs::default()
    };
    save_prefs(&state_file, &prefs).unwrap();
    let reloaded = load_prefs(&state_file);
    assert!(!reloaded.routine_cue_chime);
    assert_eq!(reloaded.last_routine_id, "routine-42");

    // JSON keys match exact spec
    let raw_json: Value = serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(raw_json["routine_cue_chime"], false);
    assert_eq!(raw_json["last_routine_id"], "routine-42");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_repertoire_sort_pref_roundtrip_default_and_unknown_fallback() {
    let dir = mk_temp_dir("repertoire_sort");
    let state_file = dir.join("state.json");

    assert_eq!(
        UserPrefs::default().repertoire_sort,
        RepertoireSort::Suggested
    );

    // Missing file defaults to Suggested
    assert_eq!(
        load_prefs(&state_file).repertoire_sort,
        RepertoireSort::Suggested
    );

    // Missing key in existing state.json defaults to Suggested
    fs::write(&state_file, r#"{"auto_switch":true,"card_width":920}"#).unwrap();
    let legacy = load_prefs(&state_file);
    assert!(legacy.auto_switch);
    assert_eq!(legacy.repertoire_sort, RepertoireSort::Suggested);

    // Round-trip all variants
    for sort in [
        RepertoireSort::Suggested,
        RepertoireSort::Weakest,
        RepertoireSort::Title,
    ] {
        let prefs = UserPrefs {
            repertoire_sort: sort,
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs).unwrap();
        assert_eq!(load_prefs(&state_file).repertoire_sort, sort);
    }

    // Unknown string falls back to Suggested
    fs::write(&state_file, r#"{"repertoire_sort":"mystery_mode"}"#).unwrap();
    assert_eq!(
        load_prefs(&state_file).repertoire_sort,
        RepertoireSort::Suggested
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_recall_prefs_defaults_legacy_roundtrip_and_fallbacks() {
    let dir = mk_temp_dir("recall_prefs");
    let state_file = dir.join("state.json");

    let def = UserPrefs::default();
    assert!(def.recall_enabled);
    assert_eq!(def.recall_duration_mins, 5);
    assert_eq!(def.recall_export_format, RecallExportFormat::Flac);
    assert_eq!(def.recall_export_dir, "");

    // Legacy state.json missing all recall keys defaults cleanly.
    fs::write(&state_file, r#"{"auto_switch":true,"last_song":"pneuma"}"#).unwrap();
    let legacy = load_prefs(&state_file);
    assert!(legacy.auto_switch);
    assert!(legacy.recall_enabled);
    assert_eq!(legacy.recall_duration_mins, 5);
    assert_eq!(legacy.recall_export_format, RecallExportFormat::Flac);
    assert_eq!(legacy.recall_export_dir, "");

    // Round-trip explicit values.
    let prefs = UserPrefs {
        recall_enabled: false,
        recall_duration_mins: 10,
        recall_export_format: RecallExportFormat::Wav,
        recall_export_dir: "~/Music/recalls".to_string(),
        ..UserPrefs::default()
    };
    save_prefs(&state_file, &prefs).unwrap();
    let loaded = load_prefs(&state_file);
    assert!(!loaded.recall_enabled);
    assert_eq!(loaded.recall_duration_mins, 10);
    assert_eq!(loaded.recall_export_format, RecallExportFormat::Wav);
    assert_eq!(loaded.recall_export_dir, "~/Music/recalls");

    // Invalid duration & unknown format fall back safely.
    fs::write(
        &state_file,
        r#"{"recall_duration_mins":7,"recall_export_format":"ogg"}"#,
    )
    .unwrap();
    let fallback = load_prefs(&state_file);
    assert_eq!(fallback.recall_duration_mins, 5);
    assert_eq!(fallback.recall_export_format, RecallExportFormat::Flac);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_bias_output_sink_defaults_and_roundtrips() {
    let dir = mk_temp_dir("bias_output_sink");
    let state_file = dir.join("state.json");

    assert_eq!(UserPrefs::default().bias_output_sink, "");

    fs::write(&state_file, r#"{"auto_switch":true,"last_song":"schism"}"#).unwrap();
    assert_eq!(load_prefs(&state_file).bias_output_sink, "");

    let prefs = UserPrefs {
        bias_output_sink: "alsa_output.pci-0000_06_00.1.hdmi-stereo".to_string(),
        ..UserPrefs::default()
    };
    save_prefs(&state_file, &prefs).unwrap();
    assert_eq!(
        load_prefs(&state_file).bias_output_sink,
        "alsa_output.pci-0000_06_00.1.hdmi-stereo"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_tab_archive_dir_defaults_roundtrips_and_clears() {
    let dir = mk_temp_dir("tab_archive_dir");
    let state_file = dir.join("state.json");

    assert_eq!(UserPrefs::default().tab_archive_dir, "");

    fs::write(&state_file, r#"{"auto_switch":true,"last_song":"schism"}"#).unwrap();
    assert_eq!(load_prefs(&state_file).tab_archive_dir, "");

    let prefs = UserPrefs {
        tab_archive_dir: "/home/user/Documents/Tabs".to_string(),
        ..UserPrefs::default()
    };
    save_prefs(&state_file, &prefs).unwrap();
    assert_eq!(
        load_prefs(&state_file).tab_archive_dir,
        "/home/user/Documents/Tabs"
    );

    let cleared = UserPrefs {
        tab_archive_dir: String::new(),
        ..prefs
    };
    save_prefs(&state_file, &cleared).unwrap();
    assert_eq!(load_prefs(&state_file).tab_archive_dir, "");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_custom_tunings_roundtrip_dedup_and_malformed_entries() {
    let dir = mk_temp_dir("custom_tunings");
    let state_file = dir.join("state.json");

    fs::write(
        &state_file,
        r#"{
                "custom_tunings": [
                    { "name": "  Tool Drop D  ", "tuning_midi": [43, 38, 33, 26] },
                    { "name": "tool drop d", "tuning_midi": [43, 38, 33, 25] },
                    { "name": "   ", "tuning_midi": [43, 38, 33, 28] },
                    { "name": "Too Few", "tuning_midi": [43, 38] },
                    { "name": "Too High", "tuning_midi": [73, 59, 55, 50] },
                    { "name": 123, "tuning_midi": [43, 38, 33, 28] },
                    { "name": "Baritone B", "tuning_midi": [59, 54, 50, 45, 40, 35] }
                ]
            }"#,
    )
    .unwrap();

    let mut loaded = load_prefs(&state_file);
    assert_eq!(loaded.custom_tunings.len(), 2);
    assert_eq!(loaded.custom_tunings[0].name, "Tool Drop D");
    assert_eq!(loaded.custom_tunings[0].tuning_midi, vec![43, 38, 33, 25]);
    assert_eq!(loaded.custom_tunings[1].name, "Baritone B");

    assert!(upsert_custom_tuning_in(
        &mut loaded.custom_tunings,
        CustomTuning {
            name: " Open C ".to_string(),
            tuning_midi: vec![64, 60, 55, 48, 43, 36],
        }
    ));
    assert!(!upsert_custom_tuning_in(
        &mut loaded.custom_tunings,
        CustomTuning {
            name: "Bad".to_string(),
            tuning_midi: vec![10, 20, 30, 40],
        }
    ));
    save_prefs(&state_file, &loaded).unwrap();
    let reloaded = load_prefs(&state_file);
    assert_eq!(reloaded.custom_tunings.len(), 3);

    let mut removed = reloaded;
    assert!(remove_custom_tuning_in(
        &mut removed.custom_tunings,
        "open c"
    ));
    assert!(!remove_custom_tuning_in(
        &mut removed.custom_tunings,
        "missing"
    ));
    assert_eq!(removed.custom_tunings.len(), 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_tuner_tuning_and_hover_dropdowns_defaults_validation_roundtrip() {
    let defaults = UserPrefs::default();
    assert_eq!(defaults.tuner_tuning_midi, vec![43, 38, 33, 28]);
    assert!(!defaults.tuner_fold_octaves);
    assert!(defaults.hover_dropdowns);

    let dir = mk_temp_dir("tuner_tuning_and_hover");
    let state_file = dir.join("state.json");

    // Missing keys default cleanly.
    fs::write(&state_file, r#"{}"#).unwrap();
    let legacy = load_prefs(&state_file);
    assert_eq!(legacy.tuner_tuning_midi, vec![43, 38, 33, 28]);
    assert!(!legacy.tuner_fold_octaves);
    assert!(legacy.hover_dropdowns);

    // Invalid tuner_tuning_midi falls back to default.
    fs::write(
        &state_file,
        r#"{"tuner_tuning_midi":[43,38],"tuner_fold_octaves":true,"hover_dropdowns":false}"#,
    )
    .unwrap();
    let bad_len = load_prefs(&state_file);
    assert_eq!(bad_len.tuner_tuning_midi, vec![43, 38, 33, 28]);
    assert!(bad_len.tuner_fold_octaves);
    assert!(!bad_len.hover_dropdowns);

    fs::write(&state_file, r#"{"tuner_tuning_midi":[73,59,55,50]}"#).unwrap();
    assert_eq!(
        load_prefs(&state_file).tuner_tuning_midi,
        vec![43, 38, 33, 28]
    );

    // Valid values roundtrip.
    let prefs = UserPrefs {
        tuner_tuning_midi: vec![64, 59, 55, 50, 45, 38],
        tuner_fold_octaves: true,
        hover_dropdowns: false,
        ..Default::default()
    };
    save_prefs(&state_file, &prefs).unwrap();
    let reloaded = load_prefs(&state_file);
    assert_eq!(reloaded.tuner_tuning_midi, vec![64, 59, 55, 50, 45, 38]);
    assert!(reloaded.tuner_fold_octaves);
    assert!(!reloaded.hover_dropdowns);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn instrument_detection_prefs_migrate_legacy_tuning_and_roundtrip() {
    let dir = mk_temp_dir("inst_detect");
    let state_file = dir.join("state.json");

    // Legacy 6-string tuner_tuning_midi migrates into guitar slot, bass gets default.
    fs::write(&state_file, r#"{"tuner_tuning_midi":[62,57,53,48,43,36]}"#).unwrap();
    let migrated = load_prefs(&state_file);
    assert!(!migrated.instrument_detection_enabled);
    assert!(migrated.focusrite_auto_inst_air);
    assert_eq!(
        migrated.tuner_tuning_guitar_midi,
        vec![62, 57, 53, 48, 43, 36]
    );
    assert_eq!(migrated.tuner_tuning_bass_midi, vec![43, 38, 33, 28]);

    // Full round-trip including per-instrument last presets.
    let prefs = UserPrefs {
        instrument_detection_enabled: true,
        focusrite_auto_inst_air: false,
        tuner_tuning_bass_midi: vec![43, 38, 33, 26],
        tuner_tuning_guitar_midi: vec![64, 59, 55, 50, 45, 38],
        last_preset_bass_uuid: "uuid-bass".into(),
        last_preset_guitar_uuid: "uuid-gtr".into(),
        ..Default::default()
    };
    save_prefs(&state_file, &prefs).unwrap();
    let reloaded = load_prefs(&state_file);
    assert!(reloaded.instrument_detection_enabled);
    assert!(!reloaded.focusrite_auto_inst_air);
    assert_eq!(reloaded.tuner_tuning_bass_midi, vec![43, 38, 33, 26]);
    assert_eq!(
        reloaded.tuner_tuning_guitar_midi,
        vec![64, 59, 55, 50, 45, 38]
    );
    assert_eq!(reloaded.last_preset_bass_uuid, "uuid-bass");
    assert_eq!(reloaded.last_preset_guitar_uuid, "uuid-gtr");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_rec_dry_monitor_pref_default_and_roundtrip() {
    let dir = mk_temp_dir("rec_dry_monitor");
    let state_file = dir.join("state.json");
    assert!(UserPrefs::default().rec_dry_monitor);

    fs::write(&state_file, "{}").unwrap();
    assert!(load_prefs(&state_file).rec_dry_monitor);

    let prefs_off = UserPrefs {
        rec_dry_monitor: false,
        ..Default::default()
    };
    save_prefs(&state_file, &prefs_off).unwrap();
    assert!(!load_prefs(&state_file).rec_dry_monitor);

    let prefs_on = UserPrefs {
        rec_dry_monitor: true,
        ..Default::default()
    };
    save_prefs(&state_file, &prefs_on).unwrap();
    assert!(load_prefs(&state_file).rec_dry_monitor);

    let _ = fs::remove_dir_all(&dir);
}
