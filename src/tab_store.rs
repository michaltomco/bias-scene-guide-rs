use crate::gp_parser;
use crate::util::atomic_write_json;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

pub const SUPPORTED_TAB_EXTS: &[&str] = &["gp", "gpx", "gp5", "gp4", "gp3"];

#[derive(Clone, Debug, PartialEq)]
pub struct SyncAnchor {
    pub bar: i32,
    pub pass: i32,
    pub time: f64,
}

#[derive(Clone, Debug, Default)]
pub struct TabsCfg {
    pub file: String,
    pub songsterr_url: String,
    pub default_part: Option<usize>,
    pub offset: f64,
    pub unroll_repeats: bool,
    pub sync_anchors: Vec<SyncAnchor>,
}

pub fn get_song_tabs_cfg(cfg: &Value, slug: &str) -> TabsCfg {
    if slug.is_empty() {
        return TabsCfg::default();
    }
    let Some(entry) = cfg
        .get("songs")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug)))
    else {
        return TabsCfg::default();
    };
    let Some(raw) = entry.get("tabs").and_then(|v| v.as_object()) else {
        return TabsCfg::default();
    };
    let mut anchors = Vec::new();
    if let Some(arr) = raw.get("sync_anchors").and_then(|v| v.as_array()) {
        for item in arr {
            let (Some(bar), Some(t_val)) = (
                item.get("bar").and_then(|v| v.as_i64()),
                item.get("time").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            let pass_num = item.get("pass").and_then(|v| v.as_i64()).unwrap_or(1).max(1) as i32;
            anchors.push(SyncAnchor {
                bar: bar as i32,
                pass: pass_num,
                time: (t_val * 100.0).round() / 100.0,
            });
        }
    }
    TabsCfg {
        file: raw
            .get("file")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        songsterr_url: raw
            .get("songsterr_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        default_part: raw
            .get("default_part")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize),
        offset: (raw.get("offset").and_then(|v| v.as_f64()).unwrap_or(0.0) * 100.0).round() / 100.0,
        unroll_repeats: raw
            .get("unroll_repeats")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        sync_anchors: anchors,
    }
}

pub fn get_preset_tab_part(cfg: &Value, preset_uuid: &str) -> Option<usize> {
    if preset_uuid.is_empty() {
        return None;
    }
    cfg.get("preset_tab_parts")
        .and_then(|v| v.get(preset_uuid))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
}

fn clean_tabs_value(tcfg: &TabsCfg) -> Option<Value> {
    let mut map = serde_json::Map::new();
    if !tcfg.file.is_empty() {
        map.insert("file".to_string(), json!(tcfg.file));
    }
    let url = tcfg.songsterr_url.trim();
    if !url.is_empty() {
        map.insert("songsterr_url".to_string(), json!(url));
    }
    if let Some(dp) = tcfg.default_part {
        map.insert("default_part".to_string(), json!(dp));
    }
    let off = (tcfg.offset * 100.0).round() / 100.0;
    if off.abs() >= 1e-4 {
        map.insert("offset".to_string(), json!(off));
    }
    if tcfg.unroll_repeats {
        map.insert("unroll_repeats".to_string(), json!(true));
    }
    if !tcfg.sync_anchors.is_empty() {
        map.insert(
            "sync_anchors".to_string(),
            Value::Array(
                tcfg.sync_anchors
                    .iter()
                    .map(|a| {
                        json!({
                            "bar": a.bar,
                            "pass": a.pass.max(1),
                            "time": (a.time * 100.0).round() / 100.0,
                        })
                    })
                    .collect(),
            ),
        );
    }
    if map.is_empty() {
        None
    } else {
        Some(Value::Object(map))
    }
}

pub fn save_song_tabs(songs_file: &Path, slug: &str, tcfg: &TabsCfg) -> std::io::Result<()> {
    if slug.is_empty() {
        return Ok(());
    }
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let text = fs::read_to_string(&target)?;
    let mut raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let clean = clean_tabs_value(tcfg);
    if let Some(songs) = raw.get_mut("songs").and_then(|v| v.as_array_mut()) {
        for entry in songs.iter_mut() {
            if entry.get("slug").and_then(|v| v.as_str()) == Some(slug) {
                let obj = entry.as_object_mut().unwrap();
                match clean {
                    Some(v) => {
                        obj.insert("tabs".to_string(), v);
                    }
                    None => {
                        obj.remove("tabs");
                    }
                }
                break;
            }
        }
    }
    atomic_write_json(&target, &raw)
}

pub fn save_preset_tab_part(
    songs_file: &Path,
    preset_uuid: &str,
    part_idx: usize,
) -> std::io::Result<()> {
    if preset_uuid.is_empty() {
        return Ok(());
    }
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let text = fs::read_to_string(&target)?;
    let mut raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if !raw
        .get("preset_tab_parts")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        raw["preset_tab_parts"] = json!({});
    }
    raw["preset_tab_parts"][preset_uuid] = json!(part_idx);
    atomic_write_json(&target, &raw)
}

pub fn import_tab_file(songs_dir: &Path, slug: &str, src_path: &Path) -> Result<String, String> {
    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !SUPPORTED_TAB_EXTS.contains(&ext.as_str()) {
        return Err(format!("Unsupported file type: .{}", ext));
    }
    // Validate before touching destination directory
    gp_parser::parse_tab_file(src_path)?;
    let dest_dir = songs_dir.join(slug);
    fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
    if let Ok(rd) = fs::read_dir(&dest_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.file_stem().and_then(|s| s.to_str()) == Some("tab") {
                if let Some(ex) = p.extension().and_then(|s| s.to_str()) {
                    if SUPPORTED_TAB_EXTS.contains(&ex.to_ascii_lowercase().as_str()) {
                        let _ = fs::remove_file(p);
                    }
                }
            }
        }
    }
    let dest = dest_dir.join(format!("tab.{}", ext));
    fs::copy(src_path, &dest).map_err(|e| e.to_string())?;
    Ok(format!("{}/tab.{}", slug, ext))
}

pub fn remove_tab_file(songs_dir: &Path, rel_path: &str) -> bool {
    if rel_path.is_empty() {
        return false;
    }
    let Ok(root) = fs::canonicalize(songs_dir) else {
        return false;
    };
    let Ok(target) = fs::canonicalize(root.join(rel_path)) else {
        return false;
    };
    if !target.starts_with(&root) || !target.is_file() {
        return false;
    }
    fs::remove_file(target).is_ok()
}
