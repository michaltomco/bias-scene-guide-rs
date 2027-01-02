use crate::bias_library::{
    BiasLibrary, ai_bank_instrument, is_bias_process_running, parse_midi_program_changes,
};
use crate::util::{atomic_write_json, read_json_optional, songs_file_path};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const PRESET_FILES: &[&str] = &["data.json", "meta.json"];

pub struct SyncContext {
    pub repo_dir: PathBuf,
    pub songs_path: PathBuf,
    pub bias_lib: BiasLibrary,
    pub is_bias_running: Box<dyn Fn() -> bool>,
}

impl SyncContext {
    pub fn default_for_repo(repo_dir: PathBuf) -> Self {
        Self {
            repo_dir,
            songs_path: songs_file_path(),
            bias_lib: BiasLibrary::default_paths(),
            is_bias_running: Box::new(is_bias_process_running),
        }
    }
}

pub fn resolve_repo_dir_from(
    get_env: impl Fn(&str) -> Option<OsString>,
    exe: Option<&Path>,
    cwd: Option<&Path>,
) -> Result<PathBuf, String> {
    let env_dir = ["MAPLE_REPO_DIR", "FRETLINE_REPO_DIR", "BIAS_GUIDE_REPO_DIR"]
        .into_iter()
        .find_map(|key| get_env(key).filter(|v| !v.is_empty()).map(PathBuf::from));
    if let Some(dir) = env_dir
        && dir.is_dir()
    {
        return Ok(dir);
    }
    if let Some(exe_path) = exe {
        let mut cur = exe_path.parent();
        for _ in 0..8 {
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
    if let Some(dir) = cwd
        && dir.join("Cargo.toml").is_file()
    {
        return Ok(dir.to_path_buf());
    }
    Err(
        "Could not locate repository directory. Set MAPLE_REPO_DIR or run from the repository root."
            .to_string(),
    )
}

pub fn resolve_repo_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    resolve_repo_dir_from(|k| std::env::var_os(k), exe.as_deref(), cwd.as_deref())
}

fn timestamp() -> String {
    crate::util::local_timestamp_compact()
}

fn create_dir_all(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|e| format!("Failed to create directory {}: {e}", path.display()))
}

fn read_dir_paths(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read directory {}: {e}", dir.display()))?;
    for entry in entries {
        let ent = entry
            .map_err(|e| format!("Failed to read directory entry in {}: {e}", dir.display()))?;
        paths.push(ent.path());
    }
    paths.sort();
    Ok(paths)
}

fn remove_path(path: &Path) -> Result<(), String> {
    let res = if path.is_dir()
        && !path
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    res.map_err(|e| format!("Failed to remove {}: {e}", path.display()))
}

fn read_bytes_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Failed to read {}: {e}", path.display())),
    }
}

fn backup_copy(src: &Path, bak: &Path) -> Result<(), String> {
    fs::copy(src, bak).map(|_| ()).map_err(|e| {
        format!(
            "Failed to back up {} -> {}: {e}",
            src.display(),
            bak.display()
        )
    })
}

#[cfg(unix)]
fn backup_rename(src: &Path, bak: &Path) -> Result<(), String> {
    fs::rename(src, bak).map_err(|e| {
        format!(
            "Failed to back up {} -> {}: {e}",
            src.display(),
            bak.display()
        )
    })
}

fn copy_if_different(src: &Path, dst: &Path) -> Result<bool, String> {
    match fs::metadata(src) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Failed to stat {}: {e}", src.display())),
    }
    if dst.exists()
        && let (Ok(rs), Ok(rd)) = (fs::canonicalize(src), fs::canonicalize(dst))
        && rs == rd
    {
        return Ok(false);
    }
    if let Some(parent) = dst.parent() {
        create_dir_all(parent)?;
    }
    fs::copy(src, dst)
        .map(|_| true)
        .map_err(|e| format!("Failed to copy {} -> {}: {e}", src.display(), dst.display()))
}

fn is_same_canonical_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ra), Ok(rb)) => ra == rb,
        _ => false,
    }
}

pub fn build_midi_program_changes(raw_midi: &Value, bank_presets: &[(String, String)]) -> Value {
    let mut result = if raw_midi.is_object() {
        raw_midi.clone()
    } else {
        json!({})
    };
    let mut existing_presets: HashSet<String> =
        parse_midi_program_changes(&result).into_keys().collect();
    let obj = result.as_object_mut().unwrap();
    obj.entry("control_number").or_insert_with(|| json!({}));
    obj.entry("enabled").or_insert_with(|| json!(true));
    obj.entry("listen_channels")
        .or_insert_with(|| json!((1..=16).collect::<Vec<i64>>()));
    if !obj
        .get("program_change")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        obj.insert("program_change".to_string(), json!({}));
    }

    let mut used_pcs: HashSet<i64> = HashSet::new();
    if let Some(pc_map) = obj.get("program_change").and_then(|v| v.as_object()) {
        for k in pc_map.keys() {
            if let Ok(n) = k.parse::<i64>()
                && (0..=127).contains(&n)
            {
                used_pcs.insert(n);
            }
        }
    }

    let pc_map = obj
        .get_mut("program_change")
        .unwrap()
        .as_object_mut()
        .unwrap();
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

fn export_inner(ctx: &SyncContext) -> Result<(), String> {
    let data_dir = ctx.repo_dir.join("data");
    let presets_out = data_dir.join("presets");
    let global_presets = ctx.bias_lib.global_presets_dir();
    let midi_src = ctx.bias_lib.midi_path();
    let songs_json = &ctx.songs_path;

    // Validate all JSON inputs strictly before writing or pruning any target files.
    let _ = read_json_optional(midi_src, "MIDI file")?;
    let bank_file = ctx.bias_lib.read_bank_file()?;
    let has_bank_file = bank_file.is_some();
    let custom_banks: Vec<_> = bank_file
        .map(|bf| bf.banks.into_iter().filter(|b| !b.is_factory).collect())
        .unwrap_or_default();

    let mut bank_children: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for bank in &custom_banks {
        if bank.folder.is_empty() {
            continue;
        }
        let src_bank = global_presets.join(&bank.folder);
        if !src_bank.is_dir() {
            continue;
        }
        let _ = ctx.bias_lib.read_bank_presets(&bank.folder, &bank.name)?;
        let children = read_dir_paths(&src_bank)?;
        bank_children.insert(bank.folder.clone(), children);
    }

    create_dir_all(&data_dir)?;
    let songs_dst = data_dir.join("songs.json");
    let songs_copied = if songs_json.exists() {
        if is_same_canonical_file(songs_json, &songs_dst) {
            true
        } else {
            copy_if_different(songs_json, &songs_dst)?
        }
    } else {
        false
    };

    let midi_copied = copy_if_different(midi_src, &data_dir.join("midi.json"))?;

    let mut bank_count = 0usize;
    let mut preset_count = 0usize;
    if has_bank_file {
        let custom_raw: Vec<Value> = custom_banks.iter().map(|b| b.raw.clone()).collect();
        create_dir_all(&presets_out)?;
        atomic_write_json(
            &presets_out.join("banks.json"),
            &json!({ "LiveBanks": custom_raw }),
        )
        .map_err(|e| {
            format!(
                "Failed to write {}: {e}",
                presets_out.join("banks.json").display()
            )
        })?;

        let mut keep_bank_folders = HashSet::new();
        for bank in &custom_banks {
            if bank.folder.is_empty() {
                continue;
            }
            keep_bank_folders.insert(bank.folder.clone());
            let Some(children) = bank_children.get(&bank.folder) else {
                continue;
            };
            let src_bank = global_presets.join(&bank.folder);
            bank_count += 1;
            let dst_bank = presets_out.join(&bank.folder);
            create_dir_all(&dst_bank)?;
            copy_if_different(&src_bank.join("preset.json"), &dst_bank.join("preset.json"))?;

            let mut keep_uuids = HashSet::new();
            for child in children {
                if !child.is_dir() {
                    continue;
                }
                if !PRESET_FILES.iter().any(|f| child.join(f).is_file()) {
                    continue;
                }
                let Some(name_os) = child.file_name() else {
                    continue;
                };
                let name = name_os.to_string_lossy().to_string();
                keep_uuids.insert(name.clone());
                preset_count += 1;
                let dst_preset = dst_bank.join(&name);
                create_dir_all(&dst_preset)?;
                for fname in PRESET_FILES {
                    let fsrc = child.join(fname);
                    if fsrc.is_file() {
                        copy_if_different(&fsrc, &dst_preset.join(fname))?;
                    }
                }
                for ep in read_dir_paths(&dst_preset)? {
                    let en = ep
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if !PRESET_FILES.contains(&en.as_str()) {
                        remove_path(&ep)?;
                    }
                }
            }

            for ep in read_dir_paths(&dst_bank)? {
                if ep.is_dir() {
                    let en = ep
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if !keep_uuids.contains(&en) {
                        remove_path(&ep)?;
                    }
                }
            }
        }

        for ep in read_dir_paths(&presets_out)? {
            if ep.is_dir() {
                let en = ep
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if !keep_bank_folders.contains(&en) {
                    remove_path(&ep)?;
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
    Ok(())
}

fn run_sync_cmd(res: Result<(), String>) -> i32 {
    match res {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

pub fn export(ctx: &SyncContext) -> i32 {
    run_sync_cmd(export_inner(ctx))
}

pub fn cmd_export(repo_dir: &Path) -> i32 {
    let ctx = SyncContext::default_for_repo(repo_dir.to_path_buf());
    export(&ctx)
}

fn validate_preset_file_optional(path: &Path) -> Result<(), String> {
    let Some(val) = read_json_optional(path, "preset file")? else {
        return Ok(());
    };
    if !val
        .get("LivePresets")
        .map(|v| v.is_array())
        .unwrap_or(false)
    {
        return Err(format!(
            "Preset file {} is missing LivePresets array",
            path.display()
        ));
    }
    Ok(())
}

fn restore_inner(ctx: &SyncContext) -> Result<(), String> {
    let ts = timestamp();
    let data_dir = ctx.repo_dir.join("data");
    let presets_out = data_dir.join("presets");
    let global_presets = ctx.bias_lib.global_presets_dir();
    let midi_dst = ctx.bias_lib.midi_path();
    let songs_json = &ctx.songs_path;

    // Pre-validate all JSON inputs before backing up or modifying any target file.
    let midi_src = data_dir.join("midi.json");
    let midi_src_exists = midi_src.exists();
    if midi_src_exists {
        let _ = read_json_optional(&midi_src, "MIDI file")?;
    }

    let banks_src = presets_out.join("banks.json");
    let should_restore_banks = banks_src.exists() && global_presets.exists();
    let (exported_banks, mut raw_live, bank_children) = if should_restore_banks {
        let exported_val = read_json_optional(&banks_src, "banks file")?
            .ok_or_else(|| format!("Missing {}", banks_src.display()))?;
        let exported_banks = exported_val
            .get("LiveBanks")
            .and_then(|a| a.as_array())
            .cloned()
            .ok_or_else(|| {
                format!(
                    "Banks file {} is missing LiveBanks array",
                    banks_src.display()
                )
            })?;

        let raw_live = match ctx.bias_lib.read_bank_file()? {
            Some(bf) => bf.raw,
            None => json!({ "Favorites": [], "LiveBanks": [] }),
        };

        let mut children_map: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for bank in &exported_banks {
            let Some(bf) = bank
                .get("bank_folder")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let src_bank = presets_out.join(bf);
            if !src_bank.is_dir() {
                continue;
            }
            validate_preset_file_optional(&src_bank.join("preset.json"))?;
            children_map.insert(bf.to_string(), read_dir_paths(&src_bank)?);
        }
        (exported_banks, raw_live, children_map)
    } else {
        (Vec::new(), json!({}), HashMap::new())
    };

    let songs_src = data_dir.join("songs.json");
    if songs_src.exists() {
        if let Some(parent) = songs_json.parent() {
            create_dir_all(parent)?;
        }
        #[cfg(unix)]
        {
            let already_linked = songs_json
                .symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
                && is_same_canonical_file(songs_json, &songs_src);
            if !already_linked {
                if songs_json.exists() || songs_json.symlink_metadata().is_ok() {
                    let bak = songs_json.with_file_name(format!("songs.json.bak.{}", ts));
                    backup_rename(songs_json, &bak)?;
                    println!("Backed up existing songs.json -> {}", bak.display());
                }
                symlink(&songs_src, songs_json).map_err(|e| {
                    format!(
                        "Failed to link songs.json ({} -> {}): {e}",
                        songs_json.display(),
                        songs_src.display()
                    )
                })?;
            }
            println!("Linked {} -> {}", songs_json.display(), songs_src.display());
        }
        #[cfg(not(unix))]
        {
            if songs_json.exists() && !is_same_canonical_file(songs_json, &songs_src) {
                let src_bytes = read_bytes_optional(&songs_src)?;
                let dst_bytes = read_bytes_optional(songs_json)?;
                if dst_bytes != src_bytes {
                    let bak = songs_json.with_file_name(format!("songs.json.bak.{}", ts));
                    backup_copy(songs_json, &bak)?;
                    println!("Backed up existing songs.json -> {}", bak.display());
                }
            }
            copy_if_different(&songs_src, songs_json)?;
            println!("Copied {} -> {}", songs_src.display(), songs_json.display());
        }
    }

    if midi_src_exists && midi_dst.parent().map(|p| p.exists()).unwrap_or(false) {
        let src_bytes = read_bytes_optional(&midi_src)?;
        let dst_bytes = read_bytes_optional(midi_dst)?;
        let differs = dst_bytes != src_bytes;
        if dst_bytes.is_some() && differs {
            let bak = midi_dst.with_file_name(format!("midi.json.bak.{}", ts));
            backup_copy(midi_dst, &bak)?;
            println!("Backed up existing midi.json -> {}", bak.display());
        }
        copy_if_different(&midi_src, midi_dst)?;
        println!("Restored {}", midi_dst.display());
    }

    if should_restore_banks {
        let live_bank_file = global_presets.join("bank.json");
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

        let mut bank_count = 0usize;
        let mut preset_count = 0usize;
        let mut changed_banks = false;
        for bank in exported_banks {
            let Some(bf) = bank
                .get("bank_folder")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(children) = bank_children.get(bf) else {
                continue;
            };
            let src_bank = presets_out.join(bf);
            bank_count += 1;
            let dst_bank = global_presets.join(bf);
            create_dir_all(&dst_bank)?;
            copy_if_different(&src_bank.join("preset.json"), &dst_bank.join("preset.json"))?;

            for child in children {
                if !child.is_dir() {
                    continue;
                }
                let Some(name) = child.file_name() else {
                    continue;
                };
                preset_count += 1;
                let dst_preset = dst_bank.join(name);
                create_dir_all(&dst_preset)?;
                for fname in PRESET_FILES {
                    let fsrc = child.join(fname);
                    if fsrc.is_file() {
                        copy_if_different(&fsrc, &dst_preset.join(fname))?;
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
                backup_copy(&live_bank_file, &bak)?;
                println!("Backed up existing bank.json -> {}", bak.display());
            }
            if let Some(obj) = raw_live.as_object_mut() {
                obj.insert("LiveBanks".to_string(), Value::Array(live_banks));
            } else {
                let mut m = Map::new();
                m.insert("LiveBanks".to_string(), Value::Array(live_banks));
                raw_live = Value::Object(m);
            }
            atomic_write_json(&live_bank_file, &raw_live)
                .map_err(|e| format!("Failed to write {}: {e}", live_bank_file.display()))?;
        }

        println!(
            "Restored {} custom banks, {} presets -> {}",
            bank_count,
            preset_count,
            global_presets.display()
        );
    }
    Ok(())
}

pub fn restore(ctx: &SyncContext) -> i32 {
    run_sync_cmd(restore_inner(ctx))
}

pub fn cmd_restore(repo_dir: &Path) -> i32 {
    let ctx = SyncContext::default_for_repo(repo_dir.to_path_buf());
    restore(&ctx)
}

fn sync_midi_inner(ctx: &SyncContext, write_live: bool, force: bool) -> Result<(), String> {
    let data_dir = ctx.repo_dir.join("data");
    let midi_live = ctx.bias_lib.midi_path();
    let bank_file = ctx.bias_lib.read_bank_file()?.ok_or_else(|| {
        format!(
            "Missing {}",
            ctx.bias_lib
                .global_presets_dir()
                .join("bank.json")
                .display()
        )
    })?;

    let target_banks: Vec<_> = bank_file
        .banks
        .into_iter()
        .filter(|b| !b.is_factory && ai_bank_instrument(&b.name).is_some())
        .collect();

    if target_banks.is_empty() {
        return Err("No AI Bass / AI Guitar banks found in bank.json".to_string());
    }

    let mut bank_presets: Vec<(String, String)> = Vec::new();
    for bank in &target_banks {
        if bank.folder.is_empty() {
            continue;
        }
        if let Some(presets) = ctx.bias_lib.read_bank_presets(&bank.folder, &bank.name)? {
            for p in presets {
                if !p.uuid.is_empty() {
                    bank_presets.push((bank.folder.clone(), p.uuid));
                }
            }
        }
    }

    let midi_repo = data_dir.join("midi.json");
    let src_path = if midi_repo.exists() {
        &midi_repo
    } else {
        midi_live
    };
    let raw_midi = read_json_optional(src_path, "MIDI file")?.unwrap_or_else(|| json!({}));
    if write_live && midi_live.exists() && src_path != midi_live {
        let _ = read_json_optional(midi_live, "live MIDI file")?;
    }
    let updated = build_midi_program_changes(&raw_midi, &bank_presets);
    let can_write_live = write_live && (!(ctx.is_bias_running)() || force);
    if can_write_live && midi_live.exists() {
        let bak = midi_live.with_file_name(format!("midi.json.bak.{}", timestamp()));
        backup_copy(midi_live, &bak)?;
        println!("Backed up existing midi.json -> {}", bak.display());
    }
    atomic_write_json(&midi_repo, &updated)
        .map_err(|e| format!("Failed to write {}: {e}", midi_repo.display()))?;
    let pc_count = parse_midi_program_changes(&updated).len();
    println!(
        "Updated {} with {} program_change preset mappings across {} AI bank(s).",
        midi_repo.display(),
        pc_count,
        target_banks.len()
    );

    if write_live {
        if !can_write_live {
            return Err(
                "BIAS FX 2 is currently running; refusing to overwrite live midi.json without --force. \
                 Close BIAS FX 2 first, then re-run `./sync-data sync-midi --live`."
                    .to_string(),
            );
        }
        atomic_write_json(midi_live, &updated)
            .map_err(|e| format!("Failed to write {}: {e}", midi_live.display()))?;
        println!(
            "Updated live {} -> relaunch BIAS FX 2 to activate MIDI preset switching.",
            midi_live.display()
        );
    }
    Ok(())
}

pub fn sync_midi(ctx: &SyncContext, write_live: bool, force: bool) -> i32 {
    run_sync_cmd(sync_midi_inner(ctx, write_live, force))
}

pub fn cmd_sync_midi(repo_dir: &Path, write_live: bool, force: bool) -> i32 {
    let ctx = SyncContext::default_for_repo(repo_dir.to_path_buf());
    sync_midi(&ctx, write_live, force)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleImportOutcome {
    Imported {
        presets_added: usize,
        midi_updated: bool,
    },
    StagedPending {
        reason: String,
    },
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    create_dir_all(dst)?;
    for entry in
        fs::read_dir(src).map_err(|e| format!("Failed to read directory {}: {e}", src.display()))?
    {
        let ent = entry.map_err(|e| format!("Failed to read entry in {}: {e}", src.display()))?;
        let from = ent.path();
        let to = dst.join(ent.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| {
                format!("Failed to copy {} -> {}: {e}", from.display(), to.display())
            })?;
        }
    }
    Ok(())
}

fn stage_bundle_to_pending(bundle_dir: &Path, pending_dir: &Path) -> Result<(), String> {
    if is_same_canonical_file(bundle_dir, pending_dir) {
        return Ok(());
    }
    if pending_dir.exists() {
        fs::remove_dir_all(pending_dir).map_err(|e| {
            format!(
                "Failed to clear pending bundle {}: {e}",
                pending_dir.display()
            )
        })?;
    }
    copy_dir_recursive(bundle_dir, pending_dir)
}

fn merge_midi_bundle(existing: &Value, bundled: &Value) -> (Value, bool) {
    let mut out = existing.clone();
    if !out.is_object() {
        out = json!({});
    }
    let Some(out_obj) = out.as_object_mut() else {
        return (out, false);
    };
    let Some(bun_obj) = bundled.as_object() else {
        return (out, false);
    };
    let mut changed = false;

    for section in ["control_number", "program_change"] {
        if let Some(bun_sec) = bun_obj.get(section).and_then(|v| v.as_object()) {
            let entry = out_obj
                .entry(section.to_string())
                .or_insert_with(|| json!({}));
            if let Some(dst_sec) = entry.as_object_mut() {
                for (k, v) in bun_sec {
                    if !dst_sec.contains_key(k) {
                        dst_sec.insert(k.clone(), v.clone());
                        changed = true;
                    }
                }
            }
        }
    }
    if let Some(enabled) = bun_obj.get("enabled")
        && !out_obj.contains_key("enabled")
    {
        out_obj.insert("enabled".to_string(), enabled.clone());
        changed = true;
    }
    (out, changed)
}

pub fn install_bundle_presets(
    bundle_dir: &Path,
    bias_lib: &BiasLibrary,
    pending_dir: &Path,
    is_bias_running: impl Fn() -> bool,
) -> Result<BundleImportOutcome, String> {
    if !bundle_dir.is_dir() {
        return Err(format!(
            "Bundled preset directory not found: {}",
            bundle_dir.display()
        ));
    }
    let gp_dir = bias_lib.global_presets_dir();
    let bank_path = gp_dir.join("bank.json");

    if !bank_path.is_file() {
        stage_bundle_to_pending(bundle_dir, pending_dir)?;
        return Ok(BundleImportOutcome::StagedPending {
            reason: "BIAS FX 2 has not initialized its library yet. Launch BIAS FX 2 once, sign in, close it, then click Import in Maple.".to_string(),
        });
    }
    if is_bias_running() {
        stage_bundle_to_pending(bundle_dir, pending_dir)?;
        return Ok(BundleImportOutcome::StagedPending {
            reason: "BIAS FX 2 is currently running. Close BIAS FX 2, then click Import in Maple."
                .to_string(),
        });
    }

    let banks_meta_val = read_json_optional(&bundle_dir.join("banks.json"), "bundled banks.json")?
        .ok_or_else(|| "Bundled banks.json is missing.".to_string())?;
    let bundled_banks = banks_meta_val
        .get("LiveBanks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let backup_dir = gp_dir
        .parent()
        .unwrap_or(gp_dir)
        .join("backups")
        .join(format!("maple-import-{}", timestamp()));
    create_dir_all(&backup_dir)?;
    backup_copy(&bank_path, &backup_dir.join("bank.json"))?;

    let mut bank_val = read_json_optional(&bank_path, "live bank.json")?
        .unwrap_or_else(|| json!({ "LiveBanks": [] }));
    let mut bank_changed = false;
    {
        let arr = bank_val
            .as_object_mut()
            .ok_or_else(|| "Live bank.json is not a JSON object.".to_string())?
            .entry("LiveBanks")
            .or_insert_with(|| json!([]));
        let live_banks = arr
            .as_array_mut()
            .ok_or_else(|| "Live bank.json LiveBanks is not an array.".to_string())?;
        for b in &bundled_banks {
            let Some(folder) = b.get("bank_folder").and_then(|v| v.as_str()) else {
                continue;
            };
            let exists = live_banks
                .iter()
                .any(|lb| lb.get("bank_folder").and_then(|v| v.as_str()) == Some(folder));
            if !exists {
                live_banks.push(b.clone());
                bank_changed = true;
            }
        }
    }
    if bank_changed {
        atomic_write_json(&bank_path, &bank_val)
            .map_err(|e| format!("Failed to write {}: {e}", bank_path.display()))?;
    }

    let mut presets_added = 0usize;
    for b in &bundled_banks {
        let Some(folder) = b.get("bank_folder").and_then(|v| v.as_str()) else {
            continue;
        };
        let src_bank = bundle_dir.join(folder);
        if !src_bank.is_dir() {
            continue;
        }
        let dst_bank = gp_dir.join(folder);
        create_dir_all(&dst_bank)?;
        let dst_preset_path = dst_bank.join("preset.json");
        if dst_preset_path.is_file() {
            let bak_bank = backup_dir.join(folder);
            create_dir_all(&bak_bank)?;
            backup_copy(&dst_preset_path, &bak_bank.join("preset.json"))?;
        }

        let src_preset_val =
            read_json_optional(&src_bank.join("preset.json"), "bundled preset.json")?
                .unwrap_or_else(|| json!({ "LivePresets": [] }));
        let mut dst_preset_val = read_json_optional(&dst_preset_path, "live preset.json")?
            .unwrap_or_else(|| json!({ "LivePresets": [] }));

        let bundled_items = src_preset_val
            .get("LivePresets")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut preset_json_changed = !dst_preset_path.is_file();
        {
            let arr = dst_preset_val
                .as_object_mut()
                .ok_or_else(|| "Live preset.json is not a JSON object.".to_string())?
                .entry("LivePresets")
                .or_insert_with(|| json!([]));
            let live_presets = arr
                .as_array_mut()
                .ok_or_else(|| "Live preset.json LivePresets is not an array.".to_string())?;
            let mut next_order = live_presets
                .iter()
                .filter_map(|p| p.get("display_order").and_then(|v| v.as_i64()))
                .max()
                .map(|m| m + 1)
                .unwrap_or(0);

            for item in &bundled_items {
                let Some(uuid) = item.get("preset_uuid").and_then(|v| v.as_str()) else {
                    continue;
                };
                let src_uuid_dir = src_bank.join(uuid);
                let dst_uuid_dir = dst_bank.join(uuid);
                if src_uuid_dir.is_dir() && !dst_uuid_dir.exists() {
                    copy_dir_recursive(&src_uuid_dir, &dst_uuid_dir)?;
                }
                let exists = live_presets
                    .iter()
                    .any(|lp| lp.get("preset_uuid").and_then(|v| v.as_str()) == Some(uuid));
                if !exists {
                    let mut entry = item.clone();
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert("display_order".to_string(), json!(next_order));
                        next_order += 1;
                    }
                    live_presets.push(entry);
                    presets_added += 1;
                    preset_json_changed = true;
                }
            }
        }
        if preset_json_changed {
            atomic_write_json(&dst_preset_path, &dst_preset_val)
                .map_err(|e| format!("Failed to write {}: {e}", dst_preset_path.display()))?;
        }
    }

    let mut midi_updated = false;
    let src_midi = bundle_dir.join("midi.json");
    if src_midi.is_file() {
        let bun_midi = read_json_optional(&src_midi, "bundled midi.json")?.unwrap_or_default();
        let dst_midi = bias_lib.midi_path();
        if dst_midi.is_file() {
            backup_copy(dst_midi, &backup_dir.join("midi.json"))?;
        }
        let existing_midi =
            read_json_optional(dst_midi, "live midi.json")?.unwrap_or_else(|| json!({}));
        let (merged, changed) = merge_midi_bundle(&existing_midi, &bun_midi);
        if changed || !dst_midi.is_file() {
            atomic_write_json(dst_midi, &merged)
                .map_err(|e| format!("Failed to write {}: {e}", dst_midi.display()))?;
            midi_updated = true;
        }
    }

    if pending_dir.exists() {
        let _ = fs::remove_dir_all(pending_dir);
    }
    bias_lib.invalidate_cache();

    Ok(BundleImportOutcome::Imported {
        presets_added,
        midi_updated,
    })
}

pub fn cmd_install_bundle_presets(bundle_dir: &Path) -> i32 {
    let bias_lib = BiasLibrary::default_paths();
    let pending_dir = crate::util::pending_bundle_dir_path();
    match install_bundle_presets(bundle_dir, &bias_lib, &pending_dir, is_bias_process_running) {
        Ok(BundleImportOutcome::Imported {
            presets_added,
            midi_updated,
        }) => {
            println!(
                "Imported {presets_added} preset(s) (midi_updated={midi_updated}) into BIAS FX 2."
            );
            0
        }
        Ok(BundleImportOutcome::StagedPending { reason }) => {
            println!("Staged bundled presets for later import: {reason}");
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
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
        let text =
            fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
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
        assert_eq!(restore(&ctx), 0);
    }

    #[test]
    fn test_restore_aborts_on_corrupt_bank_json_or_banks_json_or_backup_failure() {
        // 1. Corrupt live bank.json -> exits 1 without overwriting
        let d1 = TestDir::new("restore_corrupt_live_bank");
        let c1 = d1.ctx(false);
        d1.write(
            "repo/data/presets/banks.json",
            &json!({ "LiveBanks": [{ "bank_folder": "c1", "bank_name": "AI Bass" }] }).to_string(),
        );
        d1.write("repo/data/presets/c1/preset.json", r#"{"LivePresets":[]}"#);
        d1.write("live/BIAS_FX2/GlobalPresets/bank.json", "{corrupt live");
        assert_eq!(restore(&c1), 1);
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
}
