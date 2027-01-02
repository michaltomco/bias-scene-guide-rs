use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "bias_sync_data_test_{}_{}_{}",
            name,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("create temp dir");
        Self(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, contents).expect("write file");
        p
    }

    fn ctx(&self, bias_running: bool) -> SyncContext {
        let root = self.path();
        SyncContext {
            repo_dir: root.join("repo"),
            songs_path: root.join("live/songs/songs.json"),
            bias_lib: BiasLibrary::new(
                root.join("live/BIAS_FX2/GlobalPresets"),
                root.join("live/BIAS_FX2/midi.json"),
                root.join("live/BIAS_FX2.settings"),
            ),
            is_bias_running: Box::new(move || bias_running),
        }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_json_assert(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

fn has_backup_matching(dir: &Path, prefix: &str) -> bool {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().starts_with(prefix))
}

#[test]
fn test_build_and_parse_midi_program_changes() {
    let base = json!({
        "enabled": true,
        "program_change": {
            "0": [{ "bank_id": "B1", "behavior": "preset.goto", "preset_id": "P0" }]
        }
    });
    let presets = vec![
        ("B1".to_string(), "P0".to_string()),
        ("B1".to_string(), "P1".to_string()),
        ("B2".to_string(), "P2".to_string()),
    ];
    let updated = build_midi_program_changes(&base, &presets);
    let parsed = parse_midi_program_changes(&updated);
    assert_eq!(parsed.get("P0"), Some(&0));
    assert_eq!(parsed.get("P1"), Some(&1));
    assert_eq!(parsed.get("P2"), Some(&2));
    assert_eq!(parsed.len(), 3);
}

#[test]
fn test_resolve_repo_dir_priority_and_errors() {
    let maple_repo = TestDir::new("maple_env");
    let fretline_repo = TestDir::new("fretline_env");
    let legacy_repo = TestDir::new("legacy_env");
    let exe_repo = TestDir::new("exe");
    let cwd_repo = TestDir::new("cwd");
    let empty = TestDir::new("empty");

    fs::write(exe_repo.0.join("Cargo.toml"), "[package]\n").unwrap();
    let fake_exe = exe_repo.0.join("target/release/maple");
    fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();

    fs::write(cwd_repo.0.join("Cargo.toml"), "[package]\n").unwrap();

    let make_env = |maple: Option<&std::ffi::OsStr>,
                    fretline: Option<&std::ffi::OsStr>,
                    legacy: Option<&std::ffi::OsStr>| {
        let m = maple.map(|v| v.to_os_string());
        let f = fretline.map(|v| v.to_os_string());
        let l = legacy.map(|v| v.to_os_string());
        move |key: &str| match key {
            "MAPLE_REPO_DIR" => m.clone(),
            "FRETLINE_REPO_DIR" => f.clone(),
            "BIAS_GUIDE_REPO_DIR" => l.clone(),
            _ => None,
        }
    };

    // 1. MAPLE_REPO_DIR wins over FRETLINE_REPO_DIR, BIAS_GUIDE_REPO_DIR, exe, and cwd.
    assert_eq!(
        resolve_repo_dir_from(
            make_env(
                Some(maple_repo.0.as_os_str()),
                Some(fretline_repo.0.as_os_str()),
                Some(legacy_repo.0.as_os_str())
            ),
            Some(&fake_exe),
            Some(&cwd_repo.0),
        ),
        Ok(maple_repo.0.clone())
    );

    // 2a. Falls back to FRETLINE_REPO_DIR when MAPLE_REPO_DIR is unset.
    assert_eq!(
        resolve_repo_dir_from(
            make_env(
                None,
                Some(fretline_repo.0.as_os_str()),
                Some(legacy_repo.0.as_os_str())
            ),
            Some(&fake_exe),
            Some(&cwd_repo.0),
        ),
        Ok(fretline_repo.0.clone())
    );

    // 2b. Falls back to FRETLINE_REPO_DIR when MAPLE_REPO_DIR is empty.
    assert_eq!(
        resolve_repo_dir_from(
            make_env(
                Some(std::ffi::OsStr::new("")),
                Some(fretline_repo.0.as_os_str()),
                Some(legacy_repo.0.as_os_str())
            ),
            Some(&fake_exe),
            Some(&cwd_repo.0),
        ),
        Ok(fretline_repo.0.clone())
    );

    // 3a. Falls back to BIAS_GUIDE_REPO_DIR when both MAPLE_REPO_DIR and FRETLINE_REPO_DIR are unset.
    assert_eq!(
        resolve_repo_dir_from(
            make_env(None, None, Some(legacy_repo.0.as_os_str())),
            Some(&fake_exe),
            Some(&cwd_repo.0),
        ),
        Ok(legacy_repo.0.clone())
    );

    // 3b. Falls back to BIAS_GUIDE_REPO_DIR when both MAPLE_REPO_DIR and FRETLINE_REPO_DIR are empty.
    assert_eq!(
        resolve_repo_dir_from(
            make_env(
                Some(std::ffi::OsStr::new("")),
                Some(std::ffi::OsStr::new("")),
                Some(legacy_repo.0.as_os_str())
            ),
            Some(&fake_exe),
            Some(&cwd_repo.0),
        ),
        Ok(legacy_repo.0.clone())
    );

    // 4. Non-empty nonexistent MAPLE_REPO_DIR does not fall back to legacy env vars;
    //    it falls through to executable ancestor containing Cargo.toml.
    let missing_env = empty.0.join("does-not-exist");
    assert_eq!(
        resolve_repo_dir_from(
            make_env(
                Some(missing_env.as_os_str()),
                Some(fretline_repo.0.as_os_str()),
                Some(legacy_repo.0.as_os_str())
            ),
            Some(&fake_exe),
            Some(&cwd_repo.0),
        ),
        Ok(exe_repo.0.clone())
    );

    // 5. Falls back to current working directory containing Cargo.toml.
    let unrelated_exe = empty.0.join("bin/maple");
    assert_eq!(
        resolve_repo_dir_from(
            make_env(None, None, None),
            Some(&unrelated_exe),
            Some(&cwd_repo.0),
        ),
        Ok(cwd_repo.0.clone())
    );

    // 5b. Resolves workspace root from a deep member test binary path
    //     (`target/debug/build/maple-core/<hash>/out/maple_core`).
    let deep_exe = exe_repo
        .0
        .join("target/debug/build/maple-core/deadbeef/out/maple_core");
    assert_eq!(
        resolve_repo_dir_from(
            make_env(None, None, None),
            Some(&deep_exe),
            Some(&cwd_repo.0)
        ),
        Ok(exe_repo.0.clone())
    );

    // 6. Returns Err when no candidate resolves (no hardcoded personal fallback).
    let err = resolve_repo_dir_from(
        make_env(None, None, None),
        Some(&unrelated_exe),
        Some(&empty.0),
    )
    .expect_err("should fail when no repo dir is found");
    assert!(
        err.contains("MAPLE_REPO_DIR"),
        "error should mention MAPLE_REPO_DIR, got: {err}"
    );
}

#[test]
fn test_export_custom_only_banks_pruning_and_missing_optional_sources() {
    let dir = TestDir::new("export_ok");
    let ctx = dir.ctx(false);

    // Missing optional sources are non-fatal (exit 0)
    assert_eq!(export(&ctx), 0);
    assert!(ctx.repo_dir.join("data").is_dir());

    // Populate live songs, midi, factory + custom banks, and stale exported artifacts
    dir.write("live/songs/songs.json", r#"{"songs":[]}"#);
    dir.write("live/BIAS_FX2/midi.json", r#"{"enabled":true}"#);
    dir.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "Favorites": [],
            "LiveBanks": [
                { "bank_folder": "factory-1", "bank_name": "Factory Rock", "is_factory": true },
                { "bank_folder": "custom-1", "bank_name": "AI Bass", "is_factory": false }
            ]
        })
        .to_string(),
    );
    dir.write(
        "live/BIAS_FX2/GlobalPresets/factory-1/preset.json",
        &json!({ "LivePresets": [{ "preset_name": "Fac", "preset_uuid": "pf1" }] }).to_string(),
    );
    dir.write(
        "live/BIAS_FX2/GlobalPresets/custom-1/preset.json",
        &json!({ "LivePresets": [{ "preset_name": "Bass", "preset_uuid": "u1" }] }).to_string(),
    );
    dir.write(
        "live/BIAS_FX2/GlobalPresets/custom-1/u1/data.json",
        r#"{"scenes":{"latestEditedSceneSlot":1}}"#,
    );
    dir.write(
        "live/BIAS_FX2/GlobalPresets/custom-1/u1/meta.json",
        r#"{"author":"me"}"#,
    );

    // Seed stale artifacts that export must prune
    dir.write("repo/data/presets/stale-bank/old/data.json", "{}");
    dir.write("repo/data/presets/custom-1/stale-uuid/data.json", "{}");
    dir.write("repo/data/presets/custom-1/u1/extra.bin", "stale");
    dir.write("repo/data/presets/custom-1/u1/extra-dir/f.txt", "stale");

    assert_eq!(export(&ctx), 0);

    assert!(ctx.repo_dir.join("data/songs.json").is_file());
    assert!(ctx.repo_dir.join("data/midi.json").is_file());
    let banks = read_json_assert(&ctx.repo_dir.join("data/presets/banks.json"));
    let arr = banks["LiveBanks"].as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["bank_folder"], "custom-1");

    assert!(
        ctx.repo_dir
            .join("data/presets/custom-1/preset.json")
            .is_file()
    );
    assert!(
        ctx.repo_dir
            .join("data/presets/custom-1/u1/data.json")
            .is_file()
    );
    assert!(
        ctx.repo_dir
            .join("data/presets/custom-1/u1/meta.json")
            .is_file()
    );
    assert!(!ctx.repo_dir.join("data/presets/factory-1").exists());
    assert!(!ctx.repo_dir.join("data/presets/stale-bank").exists());
    assert!(
        !ctx.repo_dir
            .join("data/presets/custom-1/stale-uuid")
            .exists()
    );
    assert!(
        !ctx.repo_dir
            .join("data/presets/custom-1/u1/extra.bin")
            .exists()
    );
    assert!(
        !ctx.repo_dir
            .join("data/presets/custom-1/u1/extra-dir")
            .exists()
    );
}

#[test]
fn test_export_aborts_on_corrupt_json_and_write_failure_without_clobbering() {
    let dir = TestDir::new("export_err");
    let ctx = dir.ctx(false);

    dir.write(
        "repo/data/presets/banks.json",
        r#"{"LiveBanks":[{"bank_folder":"keep"}]}"#,
    );
    dir.write("repo/data/midi.json", r#"{"keep":true}"#);

    // Corrupt live bank.json -> exits 1 without overwriting existing banks.json or midi.json
    dir.write("live/BIAS_FX2/GlobalPresets/bank.json", "{corrupt");
    assert_eq!(export(&ctx), 1);
    assert_eq!(
        read_json_assert(&ctx.repo_dir.join("data/presets/banks.json"))["LiveBanks"][0]["bank_folder"],
        "keep"
    );
    assert_eq!(
        read_json_assert(&ctx.repo_dir.join("data/midi.json"))["keep"],
        true
    );

    // Fix bank.json, corrupt custom preset.json -> exits 1 without clobbering
    dir.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "LiveBanks": [{ "bank_folder": "c1", "bank_name": "AI Bass", "is_factory": false }]
        })
        .to_string(),
    );
    dir.write("live/BIAS_FX2/GlobalPresets/c1/preset.json", "{corrupt");
    assert_eq!(export(&ctx), 1);
    assert_eq!(
        read_json_assert(&ctx.repo_dir.join("data/presets/banks.json"))["LiveBanks"][0]["bank_folder"],
        "keep"
    );

    // Fix preset.json, corrupt live midi.json -> exits 1 without clobbering
    dir.write(
        "live/BIAS_FX2/GlobalPresets/c1/preset.json",
        &json!({ "LivePresets": [] }).to_string(),
    );
    dir.write("live/BIAS_FX2/midi.json", "{corrupt");
    assert_eq!(export(&ctx), 1);
    assert_eq!(
        read_json_assert(&ctx.repo_dir.join("data/midi.json"))["keep"],
        true
    );

    // Write failure: repo/data is a regular file instead of a directory
    let bad_dir = TestDir::new("export_write_fail");
    let bad_ctx = bad_dir.ctx(false);
    bad_dir.write("repo/data", "not a dir");
    assert_eq!(export(&bad_ctx), 1);
}

#[test]
fn test_restore_symlink_backups_merge_preserving_factory_and_favorites() {
    let dir = TestDir::new("restore_ok");
    let ctx = dir.ctx(false);

    // Optional missing repo files -> exit 0
    assert_eq!(restore(&ctx), 0);

    // Seed repo data
    dir.write("repo/data/songs.json", r#"{"songs":["s1"]}"#);
    dir.write(
        "repo/data/midi.json",
        r#"{"enabled":true,"program_change":{"1":[]}}"#,
    );
    dir.write(
        "repo/data/presets/banks.json",
        &json!({
            "LiveBanks": [
                { "bank_folder": "custom-1", "bank_name": "AI Bass", "is_factory": false }
            ]
        })
        .to_string(),
    );
    dir.write(
        "repo/data/presets/custom-1/preset.json",
        &json!({ "LivePresets": [{ "preset_name": "P1", "preset_uuid": "u1" }] }).to_string(),
    );
    dir.write(
        "repo/data/presets/custom-1/u1/data.json",
        r#"{"scenes":{}}"#,
    );
    dir.write("repo/data/presets/custom-1/u1/meta.json", r#"{"m":1}"#);

    // Seed live data to be backed up / merged
    dir.write("live/songs/songs.json", r#"{"songs":["old"]}"#);
    dir.write("live/BIAS_FX2/midi.json", r#"{"enabled":false}"#);
    dir.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "Favorites": [{ "preset_uuid": "fav-1" }],
            "LiveBanks": [
                { "bank_folder": "factory-1", "bank_name": "Factory", "is_factory": true }
            ]
        })
        .to_string(),
    );

    assert_eq!(restore(&ctx), 0);

    #[cfg(unix)]
    {
        // songs.json is symlinked to repo/data/songs.json and old file was backed up
        assert!(
            ctx.songs_path
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::canonicalize(&ctx.songs_path).unwrap(),
            fs::canonicalize(ctx.repo_dir.join("data/songs.json")).unwrap()
        );
    }
    #[cfg(not(unix))]
    {
        assert_eq!(
            fs::read_to_string(&ctx.songs_path).unwrap(),
            fs::read_to_string(ctx.repo_dir.join("data/songs.json")).unwrap()
        );
    }
    assert!(has_backup_matching(
        ctx.songs_path.parent().unwrap(),
        "songs.json.bak."
    ));

    // midi.json was restored and backed up
    assert_eq!(read_json_assert(ctx.bias_lib.midi_path())["enabled"], true);
    assert!(has_backup_matching(
        ctx.bias_lib.midi_path().parent().unwrap(),
        "midi.json.bak."
    ));

    // bank.json merged custom bank while preserving Favorites and factory bank, with backup
    let live_bank = read_json_assert(&ctx.bias_lib.global_presets_dir().join("bank.json"));
    assert_eq!(live_bank["Favorites"][0]["preset_uuid"], "fav-1");
    let banks = live_bank["LiveBanks"].as_array().unwrap();
    assert_eq!(banks.len(), 2);
    assert_eq!(banks[0]["bank_folder"], "factory-1");
    assert_eq!(banks[1]["bank_folder"], "custom-1");
    assert!(has_backup_matching(
        ctx.bias_lib.global_presets_dir(),
        "bank.json.bak."
    ));

    // Preset files restored
    assert!(
        ctx.bias_lib
            .global_presets_dir()
            .join("custom-1/preset.json")
            .is_file()
    );
    assert!(
        ctx.bias_lib
            .global_presets_dir()
            .join("custom-1/u1/data.json")
            .is_file()
    );
    assert!(
        ctx.bias_lib
            .global_presets_dir()
            .join("custom-1/u1/meta.json")
            .is_file()
    );

    // Second restore is idempotent (symlink already points to repo/data/songs.json)
    let notified = std::cell::RefCell::new(Vec::<Option<String>>::new());
    assert_eq!(
        restore_with_notifier(&ctx, &|slug| {
            notified.borrow_mut().push(slug.map(str::to_string));
        }),
        0
    );
    assert_eq!(*notified.borrow(), vec![None]);
}

#[test]
fn test_restore_aborts_on_corrupt_bank_json_or_banks_json_or_backup_failure() {
    // 1. Corrupt live bank.json -> exits 1 without overwriting or notifying
    let d1 = TestDir::new("restore_corrupt_live_bank");
    let c1 = d1.ctx(false);
    d1.write(
        "repo/data/presets/banks.json",
        &json!({ "LiveBanks": [{ "bank_folder": "c1", "bank_name": "AI Bass" }] }).to_string(),
    );
    d1.write("repo/data/presets/c1/preset.json", r#"{"LivePresets":[]}"#);
    d1.write("live/BIAS_FX2/GlobalPresets/bank.json", "{corrupt live");
    let notified = std::cell::RefCell::new(Vec::<Option<String>>::new());
    assert_eq!(
        restore_with_notifier(&c1, &|slug| {
            notified.borrow_mut().push(slug.map(str::to_string));
        }),
        1
    );
    assert!(notified.borrow().is_empty());
    assert_eq!(
        fs::read_to_string(c1.bias_lib.global_presets_dir().join("bank.json")).unwrap(),
        "{corrupt live"
    );

    // 2. Corrupt repo banks.json -> exits 1 without overwriting live bank.json
    let d2 = TestDir::new("restore_corrupt_banks_src");
    let c2 = d2.ctx(false);
    d2.write("repo/data/presets/banks.json", "{corrupt repo");
    d2.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        r#"{"Favorites":["keep"],"LiveBanks":[]}"#,
    );
    assert_eq!(restore(&c2), 1);
    assert_eq!(
        read_json_assert(&c2.bias_lib.global_presets_dir().join("bank.json"))["Favorites"][0],
        "keep"
    );

    // 3. Backup failure on bank.json -> pre-create directory blocking bank.json.bak.<ts>
    let d3 = TestDir::new("restore_bak_fail");
    let c3 = d3.ctx(false);
    d3.write(
        "repo/data/presets/banks.json",
        &json!({ "LiveBanks": [{ "bank_folder": "c1", "bank_name": "AI Bass" }] }).to_string(),
    );
    d3.write("repo/data/presets/c1/preset.json", r#"{"LivePresets":[]}"#);
    let live_bank_path = d3.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        r#"{"Favorites":["keep"],"LiveBanks":[]}"#,
    );
    let ts = timestamp();
    fs::create_dir_all(live_bank_path.with_file_name(format!("bank.json.bak.{}", ts))).unwrap();
    assert_eq!(restore(&c3), 1);
    assert_eq!(
        read_json_assert(&live_bank_path)["LiveBanks"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn test_sync_midi_ai_banks_pc_assignment_live_guard_force_and_errors() {
    // Missing bank.json -> exits 1
    let d_missing = TestDir::new("sync_missing_bank");
    assert_eq!(sync_midi(&d_missing.ctx(false), false, false), 1);

    // Zero AI banks -> exits 1
    let d_no_ai = TestDir::new("sync_no_ai");
    let c_no_ai = d_no_ai.ctx(false);
    d_no_ai.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "LiveBanks": [
                { "bank_folder": "f1", "bank_name": "AI Bass", "is_factory": true },
                { "bank_folder": "c1", "bank_name": "My Rock", "is_factory": false }
            ]
        })
        .to_string(),
    );
    assert_eq!(sync_midi(&c_no_ai, false, false), 1);

    // Corrupt midi.json -> exits 1 without clobbering
    let d_corrupt = TestDir::new("sync_corrupt_midi");
    let c_corrupt = d_corrupt.ctx(false);
    d_corrupt.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "LiveBanks": [{ "bank_folder": "ai-b", "bank_name": "AI Bass", "is_factory": false }]
        })
        .to_string(),
    );
    d_corrupt.write(
        "live/BIAS_FX2/GlobalPresets/ai-b/preset.json",
        &json!({ "LivePresets": [{ "preset_name": "P1", "preset_uuid": "u1" }] }).to_string(),
    );
    d_corrupt.write("live/BIAS_FX2/midi.json", "{corrupt");
    assert_eq!(sync_midi(&c_corrupt, true, false), 1);
    assert_eq!(
        fs::read_to_string(c_corrupt.bias_lib.midi_path()).unwrap(),
        "{corrupt"
    );

    // Corrupt AI bank preset.json -> exits 1 without clobbering
    let d_bad_p = TestDir::new("sync_corrupt_preset");
    let c_bad_p = d_bad_p.ctx(false);
    d_bad_p.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "LiveBanks": [{ "bank_folder": "ai-b", "bank_name": "AI Bass", "is_factory": false }]
        })
        .to_string(),
    );
    d_bad_p.write("live/BIAS_FX2/GlobalPresets/ai-b/preset.json", "{corrupt");
    assert_eq!(sync_midi(&c_bad_p, false, false), 1);

    // Full happy path: preserves control_number & existing mappings, assigns free PC slots
    let d_ok = TestDir::new("sync_ok");
    d_ok.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "LiveBanks": [
                { "bank_folder": "ai-b", "bank_name": "AI Bass", "is_factory": false },
                { "bank_folder": "ai-g", "bank_name": "AI Guitar", "is_factory": false },
                { "bank_folder": "other", "bank_name": "Other", "is_factory": false }
            ]
        })
        .to_string(),
    );
    d_ok.write(
        "live/BIAS_FX2/GlobalPresets/ai-b/preset.json",
        &json!({
            "LivePresets": [
                { "preset_name": "B0", "preset_uuid": "ub0" },
                { "preset_name": "B1", "preset_uuid": "ub1" }
            ]
        })
        .to_string(),
    );
    d_ok.write(
        "live/BIAS_FX2/GlobalPresets/ai-g/preset.json",
        &json!({
            "LivePresets": [
                { "preset_name": "G0", "preset_uuid": "ug0" }
            ]
        })
        .to_string(),
    );
    let original_live_midi = json!({
        "enabled": true,
        "control_number": { "20": ["switch.scene1"] },
        "program_change": {
            "0": [{ "bank_id": "ai-b", "behavior": "preset.goto", "preset_id": "ub0" }]
        }
    });
    d_ok.write("live/BIAS_FX2/midi.json", &original_live_midi.to_string());

    // With --live and BIAS running, refuses overwrite without --force
    let c_running = d_ok.ctx(true);
    assert_eq!(sync_midi(&c_running, true, false), 1);
    assert_eq!(
        read_json_assert(c_running.bias_lib.midi_path()),
        original_live_midi
    );

    // Verify repo midi.json got updated with free slots while preserving control_number & ub0=0
    let repo_midi = read_json_assert(&c_running.repo_dir.join("data/midi.json"));
    assert_eq!(repo_midi["control_number"]["20"][0], "switch.scene1");
    let parsed = parse_midi_program_changes(&repo_midi);
    assert_eq!(parsed.get("ub0"), Some(&0));
    assert_eq!(parsed.get("ub1"), Some(&1));
    assert_eq!(parsed.get("ug0"), Some(&2));
    assert_eq!(parsed.len(), 3);

    // With --live --force while running, backs up and updates live midi.json
    assert_eq!(sync_midi(&c_running, true, true), 0);
    assert!(has_backup_matching(
        c_running.bias_lib.midi_path().parent().unwrap(),
        "midi.json.bak."
    ));
    let live_after = read_json_assert(c_running.bias_lib.midi_path());
    assert_eq!(live_after, repo_midi);
}

#[test]
fn test_sync_midi_live_validates_live_midi_even_when_repo_midi_exists() {
    let d = TestDir::new("sync_live_corrupt_with_repo_midi");
    let ctx = d.ctx(false);
    d.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "LiveBanks": [{ "bank_folder": "ai-b", "bank_name": "AI Bass", "is_factory": false }]
        })
        .to_string(),
    );
    d.write(
        "live/BIAS_FX2/GlobalPresets/ai-b/preset.json",
        &json!({ "LivePresets": [{ "preset_name": "P1", "preset_uuid": "u1" }] }).to_string(),
    );
    let original_repo_midi = r#"{"enabled":true,"program_change":{}}"#;
    d.write("repo/data/midi.json", original_repo_midi);
    d.write("live/BIAS_FX2/midi.json", "{corrupt live");

    assert_eq!(sync_midi(&ctx, true, false), 1);
    assert_eq!(
        fs::read_to_string(ctx.repo_dir.join("data/midi.json")).unwrap(),
        original_repo_midi
    );
    assert_eq!(
        fs::read_to_string(ctx.bias_lib.midi_path()).unwrap(),
        "{corrupt live"
    );
}

#[test]
fn test_sync_midi_live_force_aborts_on_backup_failure_without_clobbering() {
    let d = TestDir::new("sync_live_bak_fail");
    let ctx = d.ctx(true);
    d.write(
        "live/BIAS_FX2/GlobalPresets/bank.json",
        &json!({
            "LiveBanks": [{ "bank_folder": "ai-b", "bank_name": "AI Bass", "is_factory": false }]
        })
        .to_string(),
    );
    d.write(
        "live/BIAS_FX2/GlobalPresets/ai-b/preset.json",
        &json!({ "LivePresets": [{ "preset_name": "P1", "preset_uuid": "u1" }] }).to_string(),
    );
    let original_repo_midi = r#"{"enabled":true,"program_change":{}}"#;
    let original_live_midi = r#"{"enabled":true,"control_number":{"20":["switch.scene1"]}}"#;
    d.write("repo/data/midi.json", original_repo_midi);
    let live_midi_path = d.write("live/BIAS_FX2/midi.json", original_live_midi);

    // Pre-create a directory at midi.json.bak.<ts> to force backup_copy to fail.
    let ts = timestamp();
    fs::create_dir_all(live_midi_path.with_file_name(format!("midi.json.bak.{}", ts))).unwrap();

    assert_eq!(sync_midi(&ctx, true, true), 1);
    assert_eq!(
        fs::read_to_string(ctx.repo_dir.join("data/midi.json")).unwrap(),
        original_repo_midi
    );
    assert_eq!(
        fs::read_to_string(ctx.bias_lib.midi_path()).unwrap(),
        original_live_midi
    );
}

#[test]
fn test_install_bundle_presets_stages_when_uninitialized_or_running_and_merges_idempotently() {
    let d = TestDir::new("bundle_import");
    let bundle = d.0.join("bundle");
    let bank_id = "6683CD2A-39D9-EEC0-6510-369203A24FFE";
    let uuid_pneuma = "FC35ED71-B2FA-4074-B12A-32147784F8D2";

    d.write(
        "bundle/banks.json",
        &json!({
            "LiveBanks": [{ "bank_folder": bank_id, "bank_name": "AI Bass", "is_factory": false }]
        })
        .to_string(),
    );
    d.write(
        &format!("bundle/{bank_id}/preset.json"),
        &json!({
            "LivePresets": [{ "display_order": 0, "is_favorite": false, "preset_name": "Tool - Pneuma", "preset_uuid": uuid_pneuma }]
        })
        .to_string(),
    );
    d.write(
        &format!("bundle/{bank_id}/{uuid_pneuma}/data.json"),
        r#"{"name":"Tool - Pneuma"}"#,
    );
    d.write(
        &format!("bundle/{bank_id}/{uuid_pneuma}/meta.json"),
        r#"{"name":"Tool - Pneuma"}"#,
    );
    d.write(
        "bundle/midi.json",
        &json!({ "enabled": true, "control_number": { "0": ["switch.scene1"] }, "program_change": { "5": [{ "behavior": "preset.goto", "preset_id": uuid_pneuma }] } }).to_string(),
    );

    let gp_dir = d.0.join("live/GlobalPresets");
    let midi_path = d.0.join("live/midi.json");
    let settings_path = d.0.join("live/BIAS_FX2.settings");
    let pending_dir = d.0.join("pending");
    let bias_lib = BiasLibrary::new(gp_dir.clone(), midi_path.clone(), settings_path);

    // 1. Fresh install (no bank.json): stages into pending_dir
    let out1 = install_bundle_presets(&bundle, &bias_lib, &pending_dir, || false).unwrap();
    assert!(matches!(out1, BundleImportOutcome::StagedPending { .. }));
    assert!(pending_dir.join("banks.json").is_file());
    assert!(!gp_dir.join("bank.json").exists());

    // 2. BIAS initialized, but running: still stages without modifying live bank.json
    d.write(
        "live/GlobalPresets/bank.json",
        &json!({ "LiveBanks": [{ "bank_folder": "FACTORY", "bank_name": "Factory", "is_factory": true }] }).to_string(),
    );
    let out2 = install_bundle_presets(&bundle, &bias_lib, &pending_dir, || true).unwrap();
    assert!(matches!(out2, BundleImportOutcome::StagedPending { .. }));
    assert_eq!(
        serde_json::from_str::<Value>(&fs::read_to_string(gp_dir.join("bank.json")).unwrap())
            .unwrap()["LiveBanks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 3. Closed and initialized: merges presets + midi, preserves factory bank, clears pending
    let out3 = install_bundle_presets(&pending_dir, &bias_lib, &pending_dir, || false).unwrap();
    assert_eq!(
        out3,
        BundleImportOutcome::Imported {
            presets_added: 1,
            midi_updated: true,
        }
    );
    assert!(!pending_dir.exists());
    assert!(
        gp_dir
            .join(bank_id)
            .join(uuid_pneuma)
            .join("data.json")
            .is_file()
    );
    assert!(midi_path.is_file());
    let bank_after: Value =
        serde_json::from_str(&fs::read_to_string(gp_dir.join("bank.json")).unwrap()).unwrap();
    assert_eq!(bank_after["LiveBanks"].as_array().unwrap().len(), 2);

    // 4. Re-running import is idempotent
    let out4 = install_bundle_presets(&bundle, &bias_lib, &pending_dir, || false).unwrap();
    assert_eq!(
        out4,
        BundleImportOutcome::Imported {
            presets_added: 0,
            midi_updated: false,
        }
    );
}
