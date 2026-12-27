pub use crate::song_catalog::*;
use crate::tab_store;
use crate::util::{atomic_write_json, norm};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

fn load_songs_json(songs_file: &Path) -> std::io::Result<(PathBuf, Value)> {
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let text = fs::read_to_string(&target)?;
    let raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok((target, raw))
}

pub fn read_song_preset_sets_from_file(
    songs_file: &Path,
    slug: &str,
) -> std::io::Result<Vec<PresetSetRecord>> {
    let (_target, raw) = load_songs_json(songs_file)?;
    let entry = find_song_entry(&raw, slug)?;
    Ok(parse_song_preset_sets(entry))
}

pub fn save_song_preset_sets_to_file(
    songs_file: &Path,
    slug: &str,
    records: &[PresetSetRecord],
) -> std::io::Result<Vec<PresetSetRecord>> {
    let (target, mut raw) = load_songs_json(songs_file)?;
    let entry = find_song_entry_mut(&mut raw, slug)?;
    if let Some(obj) = entry.as_object_mut() {
        let prev_by_id = parse_prev_preset_sets_by_id(obj);
        write_preset_sets_into_song_obj(obj, records, &prev_by_id);
    }
    atomic_write_json(&target, &raw)?;
    Ok(records.to_vec())
}

#[allow(dead_code)]
pub fn create_manual_preset_set(
    songs_file: &Path,
    slug: &str,
    label: &str,
    instrument: &str,
    members: &[String],
) -> std::io::Result<PresetSetRecord> {
    let (clean_label, clean_inst, clean_members) =
        validate_manual_preset_set(label, instrument, members)?;
    let mut records = read_song_preset_sets_from_file(songs_file, slug)?;
    check_manual_preset_set_conflicts(&records, None, &clean_members)?;
    let rec = PresetSetRecord {
        id: generate_preset_set_id(&records),
        label: clean_label,
        instrument: clean_inst,
        members: clean_members,
        origin: PresetSetOrigin::Manual,
        timeline: None,
    };
    records.push(rec.clone());
    save_song_preset_sets_to_file(songs_file, slug, &records)?;
    Ok(rec)
}

#[allow(dead_code)]
pub fn update_manual_preset_set(
    songs_file: &Path,
    slug: &str,
    id: &str,
    label: &str,
    instrument: &str,
    members: &[String],
) -> std::io::Result<PresetSetRecord> {
    let (clean_label, clean_inst, clean_members) =
        validate_manual_preset_set(label, instrument, members)?;
    let mut records = read_song_preset_sets_from_file(songs_file, slug)?;
    let idx = records
        .iter()
        .position(|r| r.id == id && r.origin == PresetSetOrigin::Manual)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Manual Preset Set '{id}' not found on song '{slug}'."),
            )
        })?;
    check_manual_preset_set_conflicts(&records, Some(id), &clean_members)?;
    records[idx].label = clean_label;
    records[idx].instrument = clean_inst;
    records[idx].members = clean_members;
    let updated = records[idx].clone();
    save_song_preset_sets_to_file(songs_file, slug, &records)?;
    Ok(updated)
}

#[allow(dead_code)]
pub fn delete_manual_preset_set(
    songs_file: &Path,
    slug: &str,
    id: &str,
) -> std::io::Result<bool> {
    let mut records = read_song_preset_sets_from_file(songs_file, slug)?;
    let before = records.len();
    records.retain(|r| !(r.id == id && r.origin == PresetSetOrigin::Manual));
    if records.len() == before {
        return Ok(false);
    }
    save_song_preset_sets_to_file(songs_file, slug, &records)?;
    Ok(true)
}

#[allow(dead_code)]
pub fn save_preset_set_timeline_to_file(
    songs_file: &Path,
    slug: &str,
    set: &PresetSet,
    markers: &[Marker],
) -> std::io::Result<Vec<Marker>> {
    let sorted = sort_markers(markers);
    let mut records = read_song_preset_sets_from_file(songs_file, slug)?;
    if let Some(idx) = find_preset_set_record_idx(&records, set) {
        records[idx].timeline = Some(sorted.clone());
    } else if set.origin == PresetSetOrigin::AutoGrouped {
        records.push(PresetSetRecord {
            id: auto_preset_set_id(&set.member_uuids),
            label: set.label.clone(),
            instrument: set.instrument.clone(),
            members: set.member_uuids.clone(),
            origin: PresetSetOrigin::AutoGrouped,
            timeline: Some(sorted.clone()),
        });
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Manual Preset Set '{}' not found on song '{slug}'.", set.id),
        ));
    }
    save_song_preset_sets_to_file(songs_file, slug, &records)?;
    Ok(sorted)
}

#[allow(dead_code)]
pub fn reset_preset_set_timeline_to_file(
    songs_file: &Path,
    slug: &str,
    set: &PresetSet,
) -> std::io::Result<Vec<Marker>> {
    let (target, mut raw) = load_songs_json(songs_file)?;
    let entry = find_song_entry_mut(&mut raw, slug)?;
    let modified = clear_preset_set_timeline_override(entry, set);
    let default_markers = parse_song_timelines(entry).get(&set.instrument).to_vec();
    if modified {
        atomic_write_json(&target, &raw)?;
    }
    Ok(default_markers)
}

#[allow(dead_code)]
pub fn promote_preset_set_timeline_to_song_default(
    songs_file: &Path,
    slug: &str,
    set: &PresetSet,
    markers: &[Marker],
) -> std::io::Result<Vec<Marker>> {
    let sorted = sort_markers(markers);
    let (target, mut raw) = load_songs_json(songs_file)?;
    let entry = find_song_entry_mut(&mut raw, slug)?;
    if let Some(obj) = entry.as_object_mut() {
        write_timeline_into_song_obj(obj, &set.instrument, &sorted);
    }
    clear_preset_set_timeline_override(entry, set);
    atomic_write_json(&target, &raw)?;
    Ok(sorted)
}

#[allow(dead_code)]
pub fn save_song_timeline_to_file(
    songs_file: &Path,
    slug: &str,
    markers: &[Marker],
    instrument: &str,
) -> std::io::Result<Vec<Marker>> {
    let sorted = sort_markers(markers);
    let (target, mut raw) = load_songs_json(songs_file)?;
    if let Ok(entry) = find_song_entry_mut(&mut raw, slug) {
        if let Some(obj) = entry.as_object_mut() {
            write_timeline_into_song_obj(obj, instrument, &sorted);
        }
    }
    atomic_write_json(&target, &raw)?;
    Ok(sorted)
}

#[allow(dead_code)]
pub fn save_song_loops_to_file(
    songs_file: &Path,
    slug: &str,
    loops: &[SavedLoop],
) -> std::io::Result<Vec<SavedLoop>> {
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let text = fs::read_to_string(&target)?;
    let mut raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let payload = serialize_loops(loops);
    if let Some(songs) = raw.get_mut("songs").and_then(|v| v.as_array_mut()) {
        for entry in songs.iter_mut() {
            if entry.get("slug").and_then(|v| v.as_str()) != Some(slug) {
                continue;
            }
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("loops".to_string(), payload);
            }
            break;
        }
    }
    atomic_write_json(&target, &raw)?;
    Ok(loops.to_vec())
}

#[allow(dead_code)]
fn read_song_loops_from_file(songs_file: &Path, slug: &str) -> std::io::Result<Vec<SavedLoop>> {
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let text = fs::read_to_string(&target)?;
    let raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let entry = raw
        .get("songs")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug)));
    Ok(entry.map(parse_song_loops).unwrap_or_default())
}

#[allow(dead_code)]
pub fn add_song_loop(
    songs_file: &Path,
    slug: &str,
    mut loop_item: SavedLoop,
) -> std::io::Result<Vec<SavedLoop>> {
    let mut loops = read_song_loops_from_file(songs_file, slug)?;
    if loop_item.id.trim().is_empty() || loops.iter().any(|l| l.id == loop_item.id) {
        loop_item.id = generate_loop_id(&loops);
    }
    loops.push(loop_item);
    save_song_loops_to_file(songs_file, slug, &loops)
}

#[allow(dead_code)]
pub fn update_song_loop(
    songs_file: &Path,
    slug: &str,
    updated: SavedLoop,
) -> std::io::Result<Vec<SavedLoop>> {
    let mut loops = read_song_loops_from_file(songs_file, slug)?;
    if let Some(slot) = loops.iter_mut().find(|l| l.id == updated.id) {
        *slot = updated;
    }
    save_song_loops_to_file(songs_file, slug, &loops)
}

#[allow(dead_code)]
pub fn delete_song_loop(
    songs_file: &Path,
    slug: &str,
    loop_id: &str,
) -> std::io::Result<Vec<SavedLoop>> {
    let mut loops = read_song_loops_from_file(songs_file, slug)?;
    let before = loops.len();
    loops.retain(|l| l.id != loop_id);
    if loops.len() != before {
        save_song_loops_to_file(songs_file, slug, &loops)
    } else {
        Ok(loops)
    }
}

#[allow(dead_code)]
pub fn list_playable_songs(
    cfg: &Value,
    songs_dir: &Path,
    all_presets: &[PresetInfo],
) -> Vec<PlayableSong> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(songs) = cfg.get("songs").and_then(|v| v.as_array()) {
        for entry in songs {
            let slug = entry.get("slug").and_then(|v| v.as_str()).unwrap_or("");
            if slug.is_empty() || seen.contains(slug) {
                continue;
            }
            if discover_song_tracks(songs_dir, entry).is_empty() {
                continue;
            }
            seen.insert(slug.to_string());
            let title = entry
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(slug)
                .to_string();
            let duration = entry.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let linked = song_linked_presets(cfg, entry, all_presets);
            let preset_sets = resolve_song_preset_sets(entry, &linked);
            out.push(PlayableSong {
                slug: slug.to_string(),
                title,
                duration,
                linked,
                preset_sets,
            });
        }
    }
    if let Ok(rd) = fs::read_dir(songs_dir) {
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort_by_key(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
        });
        for child in children {
            if !child.is_dir() {
                continue;
            }
            let Some(name) = child.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            if seen.contains(&name) {
                continue;
            }
            let synth = json!({ "slug": name });
            if discover_song_tracks(songs_dir, &synth).is_empty() {
                continue;
            }
            seen.insert(name.clone());
            let title = title_case_slug(&name);
            out.push(PlayableSong {
                slug: name,
                title,
                duration: 0.0,
                linked: LinkedPresets::default(),
                preset_sets: Vec::new(),
            });
        }
    }
    out
}

#[allow(dead_code)]
pub fn load_song_by_slug(
    cfg: &Value,
    songs_dir: &Path,
    slug: &str,
    all_presets: &[PresetInfo],
    default_inst: &str,
) -> Option<SongInfo> {
    if slug.is_empty() {
        return None;
    }
    let found = cfg
        .get("songs")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug)));
    let synth = json!({ "slug": slug, "title": title_case_slug(slug), "duration": 0.0 });
    let entry = found.unwrap_or(&synth);
    let tracks = discover_song_tracks(songs_dir, entry);
    if tracks.is_empty() {
        return None;
    }
    let duration = entry.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let timelines = parse_song_timelines(entry);
    let loops = parse_song_loops(entry);
    let linked = song_linked_presets(cfg, entry, all_presets);
    let preset_sets = resolve_song_preset_sets(entry, &linked);
    let tabs = tab_store::get_song_tabs_cfg(cfg, slug);
    let title = entry
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| title_case_slug(slug));
    let inst = if TIMELINE_INST_KEYS.contains(&default_inst) {
        default_inst
    } else {
        "bass"
    };
    Some(SongInfo {
        slug: slug.to_string(),
        title,
        duration,
        tracks,
        timelines,
        default_inst: inst.to_string(),
        linked,
        preset_sets,
        loops,
        tabs,
    })
}

#[allow(dead_code)]
pub fn find_song_for_preset(
    cfg: &Value,
    songs_dir: &Path,
    preset_name: &str,
    preset_uuid: &str,
    bank_name: &str,
    all_presets: &[PresetInfo],
) -> Option<SongInfo> {
    let songs = cfg.get("songs").and_then(|v| v.as_array())?;
    let mut matched: Option<&Value> = None;
    if let Some(val) = cfg.get("preset_links").and_then(|v| v.get(preset_uuid)) {
        for slug in parse_preset_link_slugs(val) {
            if let Some(found) = songs
                .iter()
                .find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug.as_str()))
            {
                matched = Some(found);
                break;
            }
        }
    }
    if matched.is_none() && ai_bank_instrument(bank_name).is_some() {
        for s in songs {
            let title = s.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let prefixes = song_match_prefixes(s);
            if extract_preset_model_suffix(preset_name, title, &prefixes).is_some() {
                matched = Some(s);
                break;
            }
        }
    }
    if matched.is_none() {
        let n_name = norm(preset_name);
        if !n_name.is_empty() {
            for s in songs {
                let prefixes = song_match_prefixes(s);
                if prefixes.iter().any(|m| {
                    let nm = norm(m);
                    !nm.is_empty() && n_name.starts_with(&nm)
                }) {
                    matched = Some(s);
                    break;
                }
            }
        }
    }
    let entry = matched?;
    let tracks = discover_song_tracks(songs_dir, entry);
    if tracks.is_empty() {
        return None;
    }
    let slug = entry.get("slug").and_then(|v| v.as_str()).unwrap_or("");
    let title = entry
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(slug)
        .to_string();
    let duration = entry.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let timelines = parse_song_timelines(entry);
    let loops = parse_song_loops(entry);
    let default_inst = infer_instrument_from_bank(bank_name).to_string();
    let linked = song_linked_presets(cfg, entry, all_presets);
    let preset_sets = resolve_song_preset_sets(entry, &linked);
    let tabs = tab_store::get_song_tabs_cfg(cfg, slug);
    Some(SongInfo {
        slug: slug.to_string(),
        title,
        duration,
        tracks,
        timelines,
        default_inst,
        linked,
        preset_sets,
        loops,
        tabs,
    })
}

#[allow(dead_code)]
pub fn preset_uuids_linked_to_other_songs(cfg: &Value, slug: &str) -> HashSet<String> {
    cfg.get("preset_links")
        .and_then(|v| v.as_object())
        .map(|links| {
            links
                .iter()
                .filter_map(|(uuid, target)| {
                    if parse_preset_link_slugs(target).iter().any(|s| s != slug) {
                        Some(uuid.clone())
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

#[allow(dead_code)]
pub fn check_presets_unowned_by_other_songs(
    songs_file: &Path,
    slug: &str,
    preset_uuids: &[String],
) -> std::io::Result<()> {
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    if !target.exists() {
        return Ok(());
    }
    let text = fs::read_to_string(&target)?;
    let raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let Some(links) = raw.get("preset_links").and_then(|v| v.as_object()) else {
        return Ok(());
    };
    for uuid in preset_uuids {
        if let Some(existing_slug) = links.get(uuid).and_then(|v| v.as_str()) {
            if !existing_slug.is_empty() && existing_slug != slug {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!(
                        "Preset '{uuid}' is already linked to song '{existing_slug}'."
                    ),
                ));
            }
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn link_preset_to_song_inner(
    songs_file: &Path,
    preset_uuid: &str,
    slug: &str,
    title: &str,
    reject_other_song: bool,
) -> std::io::Result<()> {
    if preset_uuid.is_empty() || slug.is_empty() {
        return Ok(());
    }
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let mut raw: Value = if target.exists() {
        let text = fs::read_to_string(&target)?;
        serde_json::from_str(&text)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
    } else {
        json!({ "preset_links": {}, "songs": [] })
    };
    if !raw.get("preset_links").map(|v| v.is_object()).unwrap_or(false) {
        raw["preset_links"] = json!({});
    }
    if reject_other_song {
        if let Some(existing_slug) = raw["preset_links"].get(preset_uuid).and_then(|v| v.as_str()) {
            if !existing_slug.is_empty() && existing_slug != slug {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!(
                        "Preset '{preset_uuid}' is already linked to song '{existing_slug}'."
                    ),
                ));
            }
        }
    }
    raw["preset_links"][preset_uuid] = json!(slug);
    if !raw.get("songs").map(|v| v.is_array()).unwrap_or(false) {
        raw["songs"] = json!([]);
    }
    let exists = raw["songs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug));
    if !exists {
        let display_title = if title.is_empty() {
            title_case_slug(slug)
        } else {
            title.to_string()
        };
        raw["songs"].as_array_mut().unwrap().push(json!({
            "slug": slug,
            "title": display_title,
            "match": [display_title.to_ascii_lowercase()],
            "duration": 0.0,
            "tracks": { "full": format!("{}/full.flac", slug) },
            "timelines": { "bass": [], "guitar": [] },
        }));
    }
    atomic_write_json(&target, &raw)
}

#[allow(dead_code)]
pub fn link_preset_to_song(
    songs_file: &Path,
    preset_uuid: &str,
    slug: &str,
    title: &str,
) -> std::io::Result<()> {
    link_preset_to_song_inner(songs_file, preset_uuid, slug, title, false)
}

#[allow(dead_code)]
pub fn link_preset_to_song_if_unowned(
    songs_file: &Path,
    preset_uuid: &str,
    slug: &str,
    title: &str,
) -> std::io::Result<()> {
    link_preset_to_song_inner(songs_file, preset_uuid, slug, title, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bias_song_store_{}_{}_{}",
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

    fn seed_legacy_songs_json(dir: &Path) -> (PathBuf, PathBuf) {
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join("schism");
        fs::create_dir_all(&song_dir).unwrap();
        fs::write(song_dir.join("full.flac"), b"dummy").unwrap();
        let songs_file = dir.join("songs.json");
        let raw = json!({
            "preset_links": {
                "preset-uuid-1": "schism"
            },
            "songs": [
                {
                    "slug": "schism",
                    "title": "Tool - Schism",
                    "match": ["schism"],
                    "duration": 403.5,
                    "tracks": { "full": "schism/full.flac" },
                    "timelines": {
                        "bass": [{ "time": 12.5, "scene": 2, "label": "Riff" }],
                        "guitar": []
                    },
                    "tabs": {
                        "url": "https://example.com/schism",
                        "file": "schism/tab.gp5",
                        "offset": 0.5,
                        "unroll_repeats": true,
                        "sync_anchors": [{ "bar": 1, "pass": 1, "time": 0.5 }]
                    }
                }
            ]
        });
        atomic_write_json(&songs_file, &raw).unwrap();
        (songs_file, songs_dir)
    }

    fn mk_preset(name: &str, uuid: &str, bank: &str) -> PresetInfo {
        PresetInfo {
            name: name.to_string(),
            uuid: uuid.to_string(),
            bank: bank.to_string(),
        }
    }

    #[test]
    fn test_manual_preset_set_create_and_legacy_read() {
        let dir = mk_temp_dir("manual_preset_set_create");
        let (songs_file, _songs_dir) = seed_legacy_songs_json(&dir);

        // Legacy songs.json without preset_sets reads cleanly as empty
        let initial = read_song_preset_sets_from_file(&songs_file, "schism").unwrap();
        assert!(initial.is_empty());

        // Add unrelated loop field to ensure preservation across writes
        let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"][0]["loops"] = json!([
            { "id": "loop-1", "label": "Verse", "start_s": 10.0, "end_s": 25.0 }
        ]);
        atomic_write_json(&songs_file, &raw).unwrap();

        let created = create_manual_preset_set(
            &songs_file,
            "schism",
            "  Custom Live Rig  ",
            "BASS",
            &["u-a".to_string(), "u-b".to_string()],
        )
        .unwrap();
        assert_eq!(created.id, "set-1");
        assert_eq!(created.label, "Custom Live Rig");
        assert_eq!(created.instrument, "bass");
        assert_eq!(created.members, vec!["u-a", "u-b"]);
        assert_eq!(created.origin, PresetSetOrigin::Manual);
        assert_eq!(created.timeline, None);

        // Preserves unrelated fields
        let after: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(after["songs"][0]["loops"][0]["id"], "loop-1");
        assert_eq!(after["songs"][0]["tabs"]["file"], "schism/tab.gp5");
        assert_eq!(after["songs"][0]["timelines"]["bass"][0]["label"], "Riff");
        assert_eq!(after["preset_links"]["preset-uuid-1"], "schism");

        // Collapses manual members out of standalone listing
        let linked = LinkedPresets {
            bass: vec![
                mk_preset("Custom Alpha", "u-a", "AI Bass"),
                mk_preset("Custom Beta", "u-b", "AI Bass"),
                mk_preset("Standalone Gamma", "u-c", "AI Bass"),
            ],
            guitar: Vec::new(),
        };
        let resolved = resolve_song_preset_sets(&after["songs"][0], &linked);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].id, "set-1");
        assert_eq!(resolved[0].origin, PresetSetOrigin::Manual);
        let setups = partition_song_setups(&linked, &resolved);
        assert_eq!(setups.standalone_bass.len(), 1);
        assert_eq!(setups.standalone_bass[0].uuid, "u-c");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manual_preset_set_validation_bounds_and_conflicts() {
        let dir = mk_temp_dir("manual_preset_set_validation");
        let (songs_file, _songs_dir) = seed_legacy_songs_json(&dir);

        // Bounds & input validation
        let cases: Vec<(&str, &str, Vec<&str>, &str)> = vec![
            ("   ", "bass", vec!["u1", "u2"], "blank label"),
            ("Rig", "drums", vec!["u1", "u2"], "invalid instrument"),
            ("Rig", "bass", vec![], "0 members"),
            ("Rig", "bass", vec!["u1"], "1 member"),
            ("Rig", "bass", vec!["u1", "u2", "u3", "u4", "u5"], "5 members"),
            ("Rig", "bass", vec!["u1", "u1"], "duplicate member"),
            ("Rig", "bass", vec!["u1", "  "], "empty uuid"),
        ];
        for (lbl, inst, mems, desc) in cases {
            let mv: Vec<String> = mems.into_iter().map(|s| s.to_string()).collect();
            let err = create_manual_preset_set(&songs_file, "schism", lbl, inst, &mv)
                .expect_err(&format!("expected error for {desc}"));
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{desc}");
        }

        // Unknown song slug
        let err = create_manual_preset_set(
            &songs_file,
            "missing-song",
            "Rig",
            "bass",
            &["u1".to_string(), "u2".to_string()],
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);

        // Auto override record does not block claiming a member in a manual set
        save_song_preset_sets_to_file(
            &songs_file,
            "schism",
            &[PresetSetRecord {
                id: "auto:u1,u2".to_string(),
                label: "Auto Pair".to_string(),
                instrument: "bass".to_string(),
                members: vec!["u1".to_string(), "u2".to_string()],
                origin: PresetSetOrigin::AutoGrouped,
                timeline: Some(vec![Marker {
                    time: 5.0,
                    scene: 2,
                    label: "Auto".to_string(),
                }]),
            }],
        )
        .unwrap();

        let m1 = create_manual_preset_set(
            &songs_file,
            "schism",
            "Manual Rig",
            "bass",
            &["u1".to_string(), "u3".to_string()],
        )
        .unwrap();
        assert_eq!(m1.id, "set-1");

        // Second manual set cannot reuse u3 (already claimed by manual set-1)
        let conflict = create_manual_preset_set(
            &songs_file,
            "schism",
            "Conflicting Rig",
            "bass",
            &["u3".to_string(), "u4".to_string()],
        )
        .unwrap_err();
        assert_eq!(conflict.kind(), std::io::ErrorKind::InvalidInput);

        // Max 4 members succeeds
        let m2 = create_manual_preset_set(
            &songs_file,
            "schism",
            "Full Quad",
            "guitar",
            &[
                "g1".to_string(),
                "g2".to_string(),
                "g3".to_string(),
                "g4".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(m2.id, "set-2");
        assert_eq!(m2.members.len(), 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manual_preset_set_update_and_delete_preserves_timeline_and_auto_overrides() {
        let dir = mk_temp_dir("manual_preset_set_update_delete");
        let (songs_file, _songs_dir) = seed_legacy_songs_json(&dir);

        let s1 = create_manual_preset_set(
            &songs_file,
            "schism",
            "First Rig",
            "bass",
            &["u1".to_string(), "u2".to_string()],
        )
        .unwrap();
        let s2 = create_manual_preset_set(
            &songs_file,
            "schism",
            "Second Rig",
            "bass",
            &["u4".to_string(), "u5".to_string()],
        )
        .unwrap();

        // Inject timeline override + extra unknown field (e.g. future `timelines`) + an auto record
        let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"][0]["preset_sets"][0]["timeline"] = json!([
            { "time": 0.0, "scene": 1, "label": "Intro" },
            { "time": 30.0, "scene": 5, "label": "Bridge" }
        ]);
        raw["songs"][0]["preset_sets"][0]["timelines"] = json!({
            "bass": [{ "time": 0.0, "scene": 1, "label": "Keep Me" }]
        });
        raw["songs"][0]["preset_sets"].as_array_mut().unwrap().push(json!({
            "id": "auto:a1,a2",
            "label": "Auto Rig",
            "instrument": "guitar",
            "members": ["a1", "a2"],
            "origin": "auto",
            "timeline": [{ "time": 1.0, "scene": 2, "label": "Auto Marker" }]
        }));
        atomic_write_json(&songs_file, &raw).unwrap();

        // Updating cannot steal a member from s2
        let conflict = update_manual_preset_set(
            &songs_file,
            "schism",
            &s1.id,
            "Renamed Rig",
            "bass",
            &["u1".to_string(), "u4".to_string()],
        )
        .unwrap_err();
        assert_eq!(conflict.kind(), std::io::ErrorKind::InvalidInput);

        // Cannot update an auto record through manual update
        let auto_err = update_manual_preset_set(
            &songs_file,
            "schism",
            "auto:a1,a2",
            "Hacked",
            "guitar",
            &["a1".to_string(), "a2".to_string()],
        )
        .unwrap_err();
        assert_eq!(auto_err.kind(), std::io::ErrorKind::NotFound);

        // Valid rename, reorder, and add 3rd member preserves timeline & unknown `timelines`
        let updated = update_manual_preset_set(
            &songs_file,
            "schism",
            &s1.id,
            "Renamed Live Rig",
            "bass",
            &["u3".to_string(), "u2".to_string(), "u1".to_string()],
        )
        .unwrap();
        assert_eq!(updated.id, s1.id);
        assert_eq!(updated.label, "Renamed Live Rig");
        assert_eq!(updated.members, vec!["u3", "u2", "u1"]);
        assert_eq!(updated.timeline.as_ref().map(|v| v.len()), Some(2));

        let after_update: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(after_update["songs"][0]["preset_sets"][0]["timeline"].as_array().unwrap().len(), 2);
        assert_eq!(
            after_update["songs"][0]["preset_sets"][0]["timelines"]["bass"][0]["label"],
            "Keep Me"
        );
        assert_eq!(after_update["songs"][0]["tabs"]["file"], "schism/tab.gp5");

        // Deleting an auto record via manual delete returns Ok(false) and preserves it
        assert!(!delete_manual_preset_set(&songs_file, "schism", "auto:a1,a2").unwrap());
        // Deleting s1 removes only s1, keeping s2 and auto record; u1..u3 return to standalone
        assert!(delete_manual_preset_set(&songs_file, "schism", &s1.id).unwrap());
        let after_del = read_song_preset_sets_from_file(&songs_file, "schism").unwrap();
        assert_eq!(after_del.len(), 2);
        assert!(after_del.iter().any(|r| r.id == s2.id));
        assert!(after_del.iter().any(|r| r.id == "auto:a1,a2"));

        let linked = LinkedPresets {
            bass: vec![
                mk_preset("P1", "u1", "AI Bass"),
                mk_preset("P2", "u2", "AI Bass"),
                mk_preset("P3", "u3", "AI Bass"),
                mk_preset("P4", "u4", "AI Bass"),
                mk_preset("P5", "u5", "AI Bass"),
            ],
            guitar: Vec::new(),
        };
        let after_del_json: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let resolved = resolve_song_preset_sets(&after_del_json["songs"][0], &linked);
        let setups = partition_song_setups(&linked, &resolved);
        let standalone: HashSet<&str> = setups.standalone_bass.iter().map(|p| p.uuid.as_str()).collect();
        for freed in ["u1", "u2", "u3"] {
            assert!(standalone.contains(freed), "{freed} should return to standalone");
        }
        for still_grouped in ["u4", "u5"] {
            assert!(!standalone.contains(still_grouped));
        }

        // Clearing timeline via save_song_preset_sets_to_file removes "timeline" key (for #16 Reset)
        let cleared: Vec<PresetSetRecord> = after_del
            .into_iter()
            .map(|mut r| {
                if r.id == "auto:a1,a2" {
                    r.timeline = None;
                }
                r
            })
            .collect();
        save_song_preset_sets_to_file(&songs_file, "schism", &cleared).unwrap();
        let after_clear: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let auto_obj = after_clear["songs"][0]["preset_sets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "auto:a1,a2")
            .unwrap();
        assert!(auto_obj.get("timeline").is_none());

        // Deleting last remaining manual set still keeps auto record; saving empty removes key
        assert!(delete_manual_preset_set(&songs_file, "schism", &s2.id).unwrap());
        assert!(!delete_manual_preset_set(&songs_file, "schism", &s2.id).unwrap());
        save_song_preset_sets_to_file(&songs_file, "schism", &[]).unwrap();
        let after_empty: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert!(after_empty["songs"][0].get("preset_sets").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_link_preset_to_song_if_unowned_rejects_stealing() {
        let dir = mk_temp_dir("link_if_unowned");
        let (songs_file, _) = seed_legacy_songs_json(&dir);
        let cfg: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let other = preset_uuids_linked_to_other_songs(&cfg, "other-song");
        assert!(other.contains("preset-uuid-1"));
        assert!(preset_uuids_linked_to_other_songs(&cfg, "schism").is_empty());

        // Linking an already-owned preset to a different song is rejected
        let err = link_preset_to_song_if_unowned(&songs_file, "preset-uuid-1", "other-song", "Other Song")
            .expect_err("must reject stealing preset owned by another song");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        let check_err = check_presets_unowned_by_other_songs(
            &songs_file,
            "other-song",
            &["preset-uuid-1".to_string()],
        )
        .expect_err("pre-check must reject preset owned by another song");
        assert_eq!(check_err.kind(), std::io::ErrorKind::AlreadyExists);

        // Linking an unowned preset succeeds
        link_preset_to_song_if_unowned(&songs_file, "brand-new-uuid", "schism", "Schism").unwrap();
        // Linking to the same song is idempotent
        link_preset_to_song_if_unowned(&songs_file, "preset-uuid-1", "schism", "Schism").unwrap();
        let after: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(after["preset_links"]["preset-uuid-1"], "schism");
        assert_eq!(after["preset_links"]["brand-new-uuid"], "schism");

        let _ = fs::remove_dir_all(&dir);
    }
}
