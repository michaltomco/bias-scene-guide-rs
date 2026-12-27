use crate::song_catalog::ai_bank_instrument;
use crate::util::{atomic_write_json, bias_lib_dir, midi_file_path, songs_file_path};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PRESET_FILES: &[&str] = &["data.json", "meta.json"];

pub fn resolve_repo_dir_from(
    env_dir: Option<&Path>,
    exe: Option<&Path>,
    cwd: Option<&Path>,
) -> Result<PathBuf, String> {
    if let Some(dir) = env_dir {
        if dir.is_dir() {
            return Ok(dir.to_path_buf());
        }
    }
    if let Some(exe_path) = exe {
        let mut cur = exe_path.parent();
        for _ in 0..4 {
            if let Some(dir) = cur {
                if dir.join("Cargo.toml").is_file() {
                    return Ok(dir.to_path_buf());
                }
                cur = dir.parent();
            } else {
                break;
            }
        }
    }
    if let Some(dir) = cwd {
        if dir.join("Cargo.toml").is_file() {
            return Ok(dir.to_path_buf());
        }
    }
    Err(
        "Could not locate repository directory. Set BIAS_GUIDE_REPO_DIR or run from the repository root."
            .to_string(),
    )
}

pub fn resolve_repo_dir() -> Result<PathBuf, String> {
    let env_dir = std::env::var_os("BIAS_GUIDE_REPO_DIR").map(PathBuf::from);
    let exe = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    resolve_repo_dir_from(env_dir.as_deref(), exe.as_deref(), cwd.as_deref())
}

fn timestamp() -> String {
    let mut t: libc::time_t = 0;
    unsafe {
        libc::time(&mut t);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

fn copy_if_different(src: &Path, dst: &Path) -> bool {
    if !src.exists() {
        return false;
    }
    if dst.exists() {
        if let (Ok(rs), Ok(rd)) = (fs::canonicalize(src), fs::canonicalize(dst)) {
            if rs == rd {
                return false;
            }
        }
    }
    if let Some(parent) = dst.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    fs::copy(src, dst).is_ok()
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn parse_midi_program_changes(raw_midi: &Value) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    let Some(pc_map) = raw_midi.get("program_change").and_then(|v| v.as_object()) else {
        return out;
    };
    for (pc_str, actions) in pc_map {
        let Ok(pc) = pc_str.parse::<i64>() else {
            continue;
        };
        if !(0..=127).contains(&pc) {
            continue;
        }
        let Some(arr) = actions.as_array() else {
            continue;
        };
        for act in arr {
            if act.get("behavior").and_then(|v| v.as_str()) == Some("preset.goto") {
                if let Some(pid) = act.get("preset_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    out.insert(pid.to_string(), pc);
                }
            }
        }
    }
    out
}

pub fn build_midi_program_changes(raw_midi: &Value, bank_presets: &[(String, String)]) -> Value {
    let mut result = if raw_midi.is_object() {
        raw_midi.clone()
    } else {
        json!({})
    };
    let mut existing_presets: HashSet<String> = parse_midi_program_changes(&result)
        .into_keys()
        .collect();
    let obj = result.as_object_mut().unwrap();
    obj.entry("control_number").or_insert_with(|| json!({}));
    obj.entry("enabled").or_insert_with(|| json!(true));
    obj.entry("listen_channels").or_insert_with(|| json!((1..=16).collect::<Vec<i64>>()));
    if !obj.get("program_change").map(|v| v.is_object()).unwrap_or(false) {
        obj.insert("program_change".to_string(), json!({}));
    }

    let mut used_pcs: HashSet<i64> = HashSet::new();
    if let Some(pc_map) = obj.get("program_change").and_then(|v| v.as_object()) {
        for k in pc_map.keys() {
            if let Ok(n) = k.parse::<i64>() {
                if (0..=127).contains(&n) {
                    used_pcs.insert(n);
                }
            }
        }
    }

    let pc_map = obj.get_mut("program_change").unwrap().as_object_mut().unwrap();
    let mut next_pc: i64 = 0;
    for (bank_id, preset_id) in bank_presets {
        if bank_id.is_empty() || preset_id.is_empty() || existing_presets.contains(preset_id) {
            continue;
        }
        while used_pcs.contains(&next_pc) && next_pc <= 127 {
            next_pc += 1;
        }
        if next_pc > 127 {
            break;
        }
        pc_map.insert(
            next_pc.to_string(),
            json!([{
                "bank_id": bank_id,
                "behavior": "preset.goto",
                "preset_id": preset_id,
            }]),
        );
        used_pcs.insert(next_pc);
        existing_presets.insert(preset_id.clone());
        next_pc += 1;
    }
    result
}

pub fn cmd_export(repo_dir: &Path) -> i32 {
    let data_dir = repo_dir.join("data");
    let presets_out = data_dir.join("presets");
    let global_presets = bias_lib_dir();
    let midi_src = midi_file_path();
    let songs_json = songs_file_path();

    let _ = fs::create_dir_all(&data_dir);
    let songs_dst = data_dir.join("songs.json");
    let songs_copied = if songs_json.exists() {
        let same = fs::canonicalize(&songs_json)
            .ok()
            .zip(fs::canonicalize(&songs_dst).ok())
            .map(|(a, b)| a == b)
            .unwrap_or(false);
        if same {
            true
        } else {
            copy_if_different(&songs_json, &songs_dst)
        }
    } else {
        false
    };

    let midi_copied = copy_if_different(&midi_src, &data_dir.join("midi.json"));

    let mut bank_count = 0usize;
    let mut preset_count = 0usize;
    let bank_file = global_presets.join("bank.json");
    if let Some(raw_banks) = read_json(&bank_file) {
        let custom_banks: Vec<Value> = raw_banks
            .get("LiveBanks")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|b| !b.get("is_factory").and_then(|v| v.as_bool()).unwrap_or(false))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let _ = fs::create_dir_all(&presets_out);
        let _ = atomic_write_json(&presets_out.join("banks.json"), &json!({ "LiveBanks": custom_banks }));

        let mut keep_bank_folders = HashSet::new();
        for bank in &custom_banks {
            let Some(bf) = bank.get("bank_folder").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
                continue;
            };
            keep_bank_folders.insert(bf.to_string());
            let src_bank = global_presets.join(bf);
            if !src_bank.is_dir() {
                continue;
            }
            bank_count += 1;
            let dst_bank = presets_out.join(bf);
            let _ = fs::create_dir_all(&dst_bank);
            copy_if_different(&src_bank.join("preset.json"), &dst_bank.join("preset.json"));

            let mut keep_uuids = HashSet::new();
            let mut children: Vec<_> = fs::read_dir(&src_bank)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .collect();
            children.sort();

            for child in children {
                if !child.is_dir() {
                    continue;
                }
                if !PRESET_FILES.iter().any(|f| child.join(f).is_file()) {
                    continue;
                }
                let name = child.file_name().unwrap().to_string_lossy().to_string();
                keep_uuids.insert(name.clone());
                preset_count += 1;
                let dst_preset = dst_bank.join(&name);
                let _ = fs::create_dir_all(&dst_preset);
                for fname in PRESET_FILES {
                    let fsrc = child.join(fname);
                    if fsrc.is_file() {
                        copy_if_different(&fsrc, &dst_preset.join(fname));
                    }
                }
                if let Ok(entries) = fs::read_dir(&dst_preset) {
                    for ent in entries.flatten() {
                        let en = ent.file_name().to_string_lossy().to_string();
                        if !PRESET_FILES.contains(&en.as_str()) {
                            let ep = ent.path();
                            if ep.is_dir() {
                                let _ = fs::remove_dir_all(&ep);
                            } else {
                                let _ = fs::remove_file(&ep);
                            }
                        }
                    }
                }
            }

            if let Ok(entries) = fs::read_dir(&dst_bank) {
                for ent in entries.flatten() {
                    let ep = ent.path();
                    if ep.is_dir() {
                        let en = ent.file_name().to_string_lossy().to_string();
                        if !keep_uuids.contains(&en) {
                            let _ = fs::remove_dir_all(&ep);
                        }
                    }
                }
            }
        }

        if let Ok(entries) = fs::read_dir(&presets_out) {
            for ent in entries.flatten() {
                let ep = ent.path();
                if ep.is_dir() {
                    let en = ent.file_name().to_string_lossy().to_string();
                    if !keep_bank_folders.contains(&en) {
                        let _ = fs::remove_dir_all(&ep);
                    }
                }
            }
        }
    }

    println!(
        "Exported: songs.json={}, midi.json={}, {} custom banks, {} presets -> {}",
        if songs_copied { "ok" } else { "missing" },
        if midi_copied { "ok" } else { "missing" },
        bank_count,
        preset_count,
        data_dir.display()
    );
    0
}

pub fn cmd_restore(repo_dir: &Path) -> i32 {
    let ts = timestamp();
    let data_dir = repo_dir.join("data");
    let presets_out = data_dir.join("presets");
    let global_presets = bias_lib_dir();
    let midi_dst = midi_file_path();
    let songs_json = songs_file_path();

    let songs_src = data_dir.join("songs.json");
    if songs_src.exists() {
        if let Some(parent) = songs_json.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let already_linked = songs_json.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false)
            && fs::canonicalize(&songs_json).ok() == fs::canonicalize(&songs_src).ok();
        if !already_linked {
            if songs_json.exists() || songs_json.symlink_metadata().is_ok() {
                let bak = songs_json.with_file_name(format!("songs.json.bak.{}", ts));
                let _ = fs::rename(&songs_json, &bak);
                println!("Backed up existing songs.json -> {}", bak.display());
            }
            if let Err(e) = symlink(&songs_src, &songs_json) {
                eprintln!("Failed to link songs.json: {}", e);
                return 1;
            }
        }
        println!("Linked {} -> {}", songs_json.display(), songs_src.display());
    }

    let midi_src = data_dir.join("midi.json");
    if midi_src.exists() && midi_dst.parent().map(|p| p.exists()).unwrap_or(false) {
        let differs = fs::read(&midi_dst).ok() != fs::read(&midi_src).ok();
        if midi_dst.exists() && differs {
            let bak = midi_dst.with_file_name(format!("midi.json.bak.{}", ts));
            let _ = fs::copy(&midi_dst, &bak);
            println!("Backed up existing midi.json -> {}", bak.display());
        }
        copy_if_different(&midi_src, &midi_dst);
        println!("Restored {}", midi_dst.display());
    }

    let banks_src = presets_out.join("banks.json");
    let mut bank_count = 0usize;
    let mut preset_count = 0usize;
    if banks_src.exists() && global_presets.exists() {
        let exported_banks = read_json(&banks_src)
            .and_then(|v| v.get("LiveBanks").and_then(|a| a.as_array()).cloned())
            .unwrap_or_default();
        let live_bank_file = global_presets.join("bank.json");
        let mut raw_live = read_json(&live_bank_file)
            .unwrap_or_else(|| json!({ "Favorites": [], "LiveBanks": [] }));
        let mut live_banks = raw_live
            .get("LiveBanks")
            .and_then(|a| a.as_array())
            .cloned()
            .unwrap_or_default();
        let mut by_folder: HashMap<String, usize> = HashMap::new();
        for (i, b) in live_banks.iter().enumerate() {
            if let Some(bf) = b.get("bank_folder").and_then(|v| v.as_str()) {
                by_folder.insert(bf.to_string(), i);
            }
        }

        let mut changed_banks = false;
        for bank in exported_banks {
            let Some(bf) = bank.get("bank_folder").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
                continue;
            };
            let src_bank = presets_out.join(bf);
            if !src_bank.is_dir() {
                continue;
            }
            bank_count += 1;
            let dst_bank = global_presets.join(bf);
            let _ = fs::create_dir_all(&dst_bank);
            copy_if_different(&src_bank.join("preset.json"), &dst_bank.join("preset.json"));

            let mut children: Vec<_> = fs::read_dir(&src_bank)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .collect();
            children.sort();
            for child in children {
                if !child.is_dir() {
                    continue;
                }
                preset_count += 1;
                let name = child.file_name().unwrap();
                let dst_preset = dst_bank.join(name);
                let _ = fs::create_dir_all(&dst_preset);
                for fname in PRESET_FILES {
                    let fsrc = child.join(fname);
                    if fsrc.is_file() {
                        copy_if_different(&fsrc, &dst_preset.join(fname));
                    }
                }
            }

            if let Some(&idx) = by_folder.get(bf) {
                if live_banks[idx] != bank {
                    live_banks[idx] = bank;
                    changed_banks = true;
                }
            } else {
                by_folder.insert(bf.to_string(), live_banks.len());
                live_banks.push(bank);
                changed_banks = true;
            }
        }

        if changed_banks || !live_bank_file.exists() {
            if live_bank_file.exists() {
                let bak = live_bank_file.with_file_name(format!("bank.json.bak.{}", ts));
                let _ = fs::copy(&live_bank_file, &bak);
                println!("Backed up existing bank.json -> {}", bak.display());
            }
            if let Some(obj) = raw_live.as_object_mut() {
                obj.insert("LiveBanks".to_string(), Value::Array(live_banks));
            } else {
                let mut m = Map::new();
                m.insert("LiveBanks".to_string(), Value::Array(live_banks));
                raw_live = Value::Object(m);
            }
            let _ = atomic_write_json(&live_bank_file, &raw_live);
        }

        println!(
            "Restored {} custom banks, {} presets -> {}",
            bank_count,
            preset_count,
            global_presets.display()
        );
    }
    0
}

fn bias_running() -> bool {
    Command::new("pgrep")
        .args(["-fi", r"BIAS FX 2_x64\.exe"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn cmd_sync_midi(repo_dir: &Path, write_live: bool, force: bool) -> i32 {
    let data_dir = repo_dir.join("data");
    let global_presets = bias_lib_dir();
    let midi_live = midi_file_path();
    let bank_file = global_presets.join("bank.json");
    let Some(raw_banks) = read_json(&bank_file) else {
        eprintln!("Missing {}", bank_file.display());
        return 1;
    };

    let target_banks: Vec<Value> = raw_banks
        .get("LiveBanks")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|b| {
                    !b.get("is_factory").and_then(|v| v.as_bool()).unwrap_or(false)
                        && ai_bank_instrument(b.get("bank_name").and_then(|v| v.as_str()).unwrap_or(""))
                            .is_some()
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    if target_banks.is_empty() {
        eprintln!("No AI Bass / AI Guitar banks found in bank.json");
        return 1;
    }

    let mut bank_presets: Vec<(String, String)> = Vec::new();
    for bank in &target_banks {
        let Some(bf) = bank.get("bank_folder").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
            continue;
        };
        let pf = global_presets.join(bf).join("preset.json");
        if let Some(raw_presets) = read_json(&pf) {
            if let Some(arr) = raw_presets.get("LivePresets").and_then(|v| v.as_array()) {
                for p in arr {
                    if let Some(puuid) = p.get("preset_uuid").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                        bank_presets.push((bf.to_string(), puuid.to_string()));
                    }
                }
            }
        }
    }

    let midi_repo = data_dir.join("midi.json");
    let src_path = if midi_repo.exists() { &midi_repo } else { &midi_live };
    let raw_midi = read_json(src_path).unwrap_or_else(|| json!({}));
    let updated = build_midi_program_changes(&raw_midi, &bank_presets);
    if let Err(e) = atomic_write_json(&midi_repo, &updated) {
        eprintln!("Failed to write {}: {}", midi_repo.display(), e);
        return 1;
    }
    let pc_count = parse_midi_program_changes(&updated).len();
    println!(
        "Updated {} with {} program_change preset mappings across {} AI bank(s).",
        midi_repo.display(),
        pc_count,
        target_banks.len()
    );

    if write_live {
        if bias_running() && !force {
            eprintln!(
                "BIAS FX 2 is currently running; refusing to overwrite live midi.json without --force. \
                 Close BIAS FX 2 first, then re-run `./sync-data sync-midi --live`."
            );
            return 1;
        }
        if midi_live.exists() {
            let bak = midi_live.with_file_name(format!("midi.json.bak.{}", timestamp()));
            let _ = fs::copy(&midi_live, &bak);
            println!("Backed up existing midi.json -> {}", bak.display());
        }
        if let Err(e) = atomic_write_json(&midi_live, &updated) {
            eprintln!("Failed to write {}: {}", midi_live.display(), e);
            return 1;
        }
        println!(
            "Updated live {} -> relaunch BIAS FX 2 to activate MIDI preset switching.",
            midi_live.display()
        );
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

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

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "bias_sync_data_test_{}_{}_{}",
                name,
                std::process::id(),
                timestamp()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("create temp dir");
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_resolve_repo_dir_priority_and_errors() {
        let env_repo = TempDir::new("env");
        let exe_repo = TempDir::new("exe");
        let cwd_repo = TempDir::new("cwd");
        let empty = TempDir::new("empty");

        fs::write(exe_repo.0.join("Cargo.toml"), "[package]\n").unwrap();
        let fake_exe = exe_repo.0.join("target/release/bias-scene-guide-rs");
        fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();

        fs::write(cwd_repo.0.join("Cargo.toml"), "[package]\n").unwrap();

        // 1. BIAS_GUIDE_REPO_DIR wins when it is an existing directory.
        assert_eq!(
            resolve_repo_dir_from(Some(&env_repo.0), Some(&fake_exe), Some(&cwd_repo.0)),
            Ok(env_repo.0.clone())
        );

        // 2. Falls back to executable ancestor containing Cargo.toml.
        let missing_env = empty.0.join("does-not-exist");
        assert_eq!(
            resolve_repo_dir_from(Some(&missing_env), Some(&fake_exe), Some(&cwd_repo.0)),
            Ok(exe_repo.0.clone())
        );

        // 3. Falls back to current working directory containing Cargo.toml.
        let unrelated_exe = empty.0.join("bin/bias-scene-guide-rs");
        assert_eq!(
            resolve_repo_dir_from(None, Some(&unrelated_exe), Some(&cwd_repo.0)),
            Ok(cwd_repo.0.clone())
        );

        // 4. Returns Err when no candidate resolves (no hardcoded personal fallback).
        let err = resolve_repo_dir_from(None, Some(&unrelated_exe), Some(&empty.0))
            .expect_err("should fail when no repo dir is found");
        assert!(
            err.contains("BIAS_GUIDE_REPO_DIR"),
            "error should mention BIAS_GUIDE_REPO_DIR, got: {err}"
        );
    }
}
