use crate::gp_parser::PlaybackSlot;
use crate::rec_audio::{detect_entry_and_bpm, load_wav_stereo_f32, probe_wav_duration, save_mono_f32_and_wav};
use crate::song_catalog::{SongInfo, MAX_SCENES};
use crate::util::{atomic_write_json, playalong_dir_path};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct RecordingSlot {
    pub key: String,
    pub num: i32,
    pub target_scene: i32,
    pub name: String,
    pub backing_wav: Option<PathBuf>,
    pub song_start_s: Option<f64>,
    pub duration_s: f64,
    pub entry_s: f64,
    pub bpm: f64,
    pub default_entry_s: f64,
    pub default_bpm: f64,
    pub count_in_beats: usize,
    pub persisted: bool,
}

pub fn next_available_slot_num(slots: &[RecordingSlot], max_slots: i32) -> Option<i32> {
    let limit = max_slots.clamp(1, MAX_SCENES);
    (1..=limit).find(|n| !slots.iter().any(|s| s.num == *n))
}

pub fn slot_is_grouped(slots: &[RecordingSlot], idx: usize) -> bool {
    let Some(target) = slots.get(idx).map(|s| s.target_scene) else {
        return false;
    };
    slots.iter().filter(|s| s.target_scene == target).count() > 1
}

pub fn group_slots(slots: &mut [RecordingSlot], dragged_idx: usize, target_idx: usize) -> bool {
    if dragged_idx >= slots.len() || target_idx >= slots.len() || dragged_idx == target_idx {
        return false;
    }
    let new_target = slots[target_idx].target_scene.clamp(1, MAX_SCENES);
    if slots[dragged_idx].target_scene == new_target {
        return false;
    }
    slots[dragged_idx].target_scene = new_target;
    true
}

pub fn ungroup_slot(slots: &mut [RecordingSlot], idx: usize, max_scenes: i32) -> bool {
    if idx >= slots.len() || !slot_is_grouped(slots, idx) {
        return false;
    }
    let cap = max_scenes.clamp(1, MAX_SCENES);
    let used_by_others = |sc: i32| {
        slots
            .iter()
            .enumerate()
            .any(|(i, s)| i != idx && s.target_scene == sc)
    };
    let pref = slots[idx].num;
    let new_target = if (1..=cap).contains(&pref) && !used_by_others(pref) {
        pref
    } else if let Some(free_in_cap) = (1..=cap).find(|&sc| !used_by_others(sc)) {
        free_in_cap
    } else if let Some(free_any) = (1..=MAX_SCENES).find(|&sc| !used_by_others(sc)) {
        free_any
    } else {
        return false;
    };
    slots[idx].target_scene = new_target;
    true
}

pub fn slot_badges(slots: &[RecordingSlot]) -> Vec<String> {
    let mut members_by_target: BTreeMap<i32, Vec<(i32, usize)>> = BTreeMap::new();
    for (i, s) in slots.iter().enumerate() {
        members_by_target
            .entry(s.target_scene)
            .or_default()
            .push((s.num, i));
    }
    let mut badges = vec![String::new(); slots.len()];
    for (target, mut members) in members_by_target {
        if members.len() <= 1 {
            if let Some(&(_, i)) = members.first() {
                badges[i] = format!("S{}", target);
            }
        } else {
            members.sort_by_key(|&(num, i)| (num, i));
            for (pos, &(_, i)) in members.iter().enumerate() {
                let letter = (b'a' + (pos.min(25) as u8)) as char;
                badges[i] = format!("{}{}", target, letter);
            }
        }
    }
    badges
}

impl RecordingSlot {
    pub fn end_s(&self) -> Option<f64> {
        self.song_start_s.map(|ss| ss + self.duration_s)
    }

    pub fn riff_duration_s(&self) -> f64 {
        (self.duration_s - self.entry_s).max(0.5)
    }
}

#[derive(Clone, Debug)]
pub struct TakeRecord {
    pub id: String,
    pub num: i32,
    pub f32_path: String,
    pub wav_path: String,
    pub complete: bool,
    pub backing_offset_s: f64,
    pub created_at: String,
    pub duration: f64,
    pub peak_dbfs: f64,
    pub act_rms_dbfs: f64,
    pub clips: usize,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct SlotManifestEntry {
    pub num: i32,
    pub target_scene: i32,
    pub name: String,
    pub backing_wav: String,
    pub backing_duration: f64,
    pub entry_s: f64,
    pub bpm: f64,
    pub takes: Vec<TakeRecord>,
    pub skipped: bool,
    pub main_take: Option<String>,
    pub main_f32: Option<String>,
    pub main_wav: Option<String>,
    pub main_backing_offset_s: Option<f64>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct GroupedMainTake {
    pub slot_key: String,
    pub main_take: String,
    pub main_f32: String,
    pub main_wav: String,
    pub main_backing_offset_s: f64,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct TargetSceneGroup {
    pub target_scene: i32,
    pub slots: Vec<String>,
    pub main_takes: Vec<GroupedMainTake>,
    pub skipped: bool,
}

fn title_case_words(s: &str) -> String {
    s.replace(['_', '-'], " ")
        .split_whitespace()
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_wav_num_and_name(stem: &str, fallback_idx: i32) -> (i32, String) {
    let bytes = stem.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0 && digits < bytes.len() {
        let sep = bytes[digits];
        if sep == b'_' || sep == b'-' || sep == b' ' {
            if let Ok(num) = stem[..digits].parse::<i32>() {
                let rest = stem[digits + 1..].trim_start_matches(['_', '-', ' ']);
                if !rest.is_empty() {
                    return (num, title_case_words(rest));
                }
            }
        }
    }
    (fallback_idx, title_case_words(stem))
}

fn now_hms() -> String {
    let mut t: libc::time_t = 0;
    unsafe {
        libc::time(&mut t);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

pub fn estimate_bpm_from_tab_slots(tab_slots: &[PlaybackSlot], t: f64) -> Option<f64> {
    let slot = tab_slots
        .iter()
        .find(|s| s.start_time <= t && t < s.end_time)
        .or_else(|| tab_slots.iter().find(|s| s.end_time > t))?;
    if slot.nominal_duration <= 0.05 || slot.beat_quarters <= 0.0 {
        return None;
    }
    let bpm = 60.0 * slot.beat_quarters / slot.nominal_duration;
    if bpm.is_finite() && (40.0..=240.0).contains(&bpm) {
        Some((bpm * 10.0).round() / 10.0)
    } else {
        None
    }
}

/// Extend a Recording Loop end timestamp to finish the tab bar it lands inside.
/// Leaves ends already at (or within 50 ms after) a bar start unchanged.
pub fn snap_end_to_bar_end(
    tab_slots: &[PlaybackSlot],
    start_s: f64,
    raw_end_s: f64,
    max_dur_s: f64,
) -> f64 {
    let snapped = tab_slots
        .iter()
        .find(|s| s.start_time + 0.05 < raw_end_s && raw_end_s <= s.end_time)
        .map(|s| s.end_time)
        .unwrap_or(raw_end_s);
    let clamped = if max_dur_s > 0.0 {
        snapped.min(max_dur_s)
    } else {
        snapped
    };
    clamped.max(start_s + 1.0)
}

#[cfg(test)]
pub fn load_or_seed_slots(
    explicit_dir: Option<&Path>,
    song: &SongInfo,
    inst: &str,
    tab_slots: &[PlaybackSlot],
    loop_range: Option<(f64, f64)>,
) -> (PathBuf, Vec<RecordingSlot>) {
    load_or_seed_slots_for_max(explicit_dir, song, inst, tab_slots, loop_range, None)
}

pub fn load_or_seed_slots_for_max(
    explicit_dir: Option<&Path>,
    song: &SongInfo,
    inst: &str,
    tab_slots: &[PlaybackSlot],
    loop_range: Option<(f64, f64)>,
    max_scenes: Option<i32>,
) -> (PathBuf, Vec<RecordingSlot>) {
    let song_dir = explicit_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| playalong_dir_path().join(&song.slug));

    let metro_path = song_dir.join("metronome.json");
    let metro_cfg: BTreeMap<String, Value> = fs::read_to_string(&metro_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|m| m.into_iter().collect())
        .unwrap_or_default();

    let mut wav_by_key: BTreeMap<String, (i32, String, PathBuf)> = BTreeMap::new();
    if song_dir.is_dir() {
        let mut wavs: Vec<PathBuf> = fs::read_dir(&song_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("wav"))
                        .unwrap_or(false)
                    && !p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with('.'))
                        .unwrap_or(false)
            })
            .collect();
        wavs.sort();
        for (i, wav) in wavs.into_iter().enumerate() {
            let stem = wav.file_stem().and_then(|s| s.to_str()).unwrap_or("scene");
            let (num, name) = parse_wav_num_and_name(stem, (i + 1) as i32);
            let key = format!("scene_{:02}", num);
            wav_by_key.insert(key, (num, name, wav));
        }
    }

    let mut keys: Vec<String> = metro_cfg
        .keys()
        .filter(|k| k.starts_with("scene_"))
        .cloned()
        .collect();
    for k in wav_by_key.keys() {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    keys.sort();

    if !keys.is_empty() {
        let mut slots = Vec::new();
        for key in keys {
            let num_from_key = key
                .strip_prefix("scene_")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or((slots.len() + 1) as i32);
            let wav_entry = wav_by_key.get(&key);
            let mc = metro_cfg.get(&key);
            let num = wav_entry.map(|w| w.0).unwrap_or(num_from_key);
            let name = mc
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or_else(|| wav_entry.map(|w| w.1.clone()))
                .unwrap_or_else(|| format!("Scene {}", num));
            let backing_wav = wav_entry.map(|w| w.2.clone());
            let wav_dur = backing_wav
                .as_ref()
                .and_then(|p| probe_wav_duration(p).ok());

            let (entry_s, bpm, default_entry_s, default_bpm, count_in_beats, song_start_s, duration_s) =
                if let Some(m) = mc {
                    let e = m.get("entry_s").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let b = m.get("bpm").and_then(|v| v.as_f64()).unwrap_or(110.0);
                    let de = m.get("default_entry_s").and_then(|v| v.as_f64()).unwrap_or(e);
                    let db = m.get("default_bpm").and_then(|v| v.as_f64()).unwrap_or(b);
                    let ci = m.get("count_in_beats").and_then(|v| v.as_u64()).unwrap_or(4) as usize;
                    let ss = m.get("song_start_s").and_then(|v| v.as_f64());
                    let dur = m
                        .get("duration_s")
                        .and_then(|v| v.as_f64())
                        .or(wav_dur)
                        .unwrap_or(20.0);
                    (e, b, de, db, ci.clamp(1, 16), ss, dur.max(1.0))
                } else {
                    let (e, b) = backing_wav
                        .as_ref()
                        .and_then(|p| load_wav_stereo_f32(p).ok())
                        .map(|arr| detect_entry_and_bpm(&arr))
                        .unwrap_or((2.0, 110.0));
                    (e, b, e, b, 4, None, wav_dur.unwrap_or(20.0).max(1.0))
                };

            let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
            let r1 = |v: f64| (v * 10.0).round() / 10.0;
            let target_scene = mc
                .and_then(|v| v.get("target_scene"))
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .filter(|&n| (1..=MAX_SCENES).contains(&n))
                .unwrap_or_else(|| num.clamp(1, MAX_SCENES));
            slots.push(RecordingSlot {
                key,
                num,
                target_scene,
                name,
                backing_wav,
                song_start_s: song_start_s.map(r3),
                duration_s: r3(duration_s),
                entry_s: r3(entry_s),
                bpm: r1(bpm),
                default_entry_s: r3(default_entry_s),
                default_bpm: r1(default_bpm),
                count_in_beats,
                persisted: mc.is_some(),
            });
        }
        return (song_dir, slots);
    }

    // Lazy in-memory seed from Song's Scene Change Timestamps (or loop_range / 0..20s)
    let seed_cap = max_scenes.unwrap_or(MAX_SCENES).clamp(1, MAX_SCENES);
    let markers = song.timelines.get(inst);
    let mut seeded = Vec::new();
    let mut seen_scenes = [false; (MAX_SCENES as usize) + 1];
    for mk in markers {
        if (1..=seed_cap).contains(&mk.scene) && !seen_scenes[mk.scene as usize] {
            seen_scenes[mk.scene as usize] = true;
            let t = mk.time.max(0.0);
            let start = (t - 2.0).max(0.0);
            let end = snap_end_to_bar_end(tab_slots, start, t + 18.0, song.duration);
            let entry = (t - start).clamp(0.0, (end - start - 0.5).max(0.0));
            let bpm = estimate_bpm_from_tab_slots(tab_slots, t).unwrap_or(110.0);
            let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
            seeded.push(RecordingSlot {
                key: format!("scene_{:02}", mk.scene),
                num: mk.scene,
                target_scene: mk.scene,
                name: if mk.label.is_empty() {
                    format!("Scene {}", mk.scene)
                } else {
                    mk.label.clone()
                },
                backing_wav: None,
                song_start_s: Some(r3(start)),
                duration_s: r3((end - start).max(2.0)),
                entry_s: r3(entry),
                bpm,
                default_entry_s: r3(entry),
                default_bpm: bpm,
                count_in_beats: 4,
                persisted: false,
            });
        }
    }
    seeded.sort_by_key(|s| s.num);

    if seeded.is_empty() {
        let (start, raw_end) = match loop_range {
            Some((a, b)) if b > a + 0.5 => (a.max(0.0), b),
            _ => {
                let d = if song.duration > 0.0 { song.duration.min(20.0) } else { 20.0 };
                (0.0, d.max(2.0))
            }
        };
        let end = snap_end_to_bar_end(tab_slots, start, raw_end, song.duration);
        let bpm = estimate_bpm_from_tab_slots(tab_slots, start).unwrap_or(110.0);
        let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
        let entry = (2.0f64).min((end - start) * 0.25);
        seeded.push(RecordingSlot {
            key: "scene_01".to_string(),
            num: 1,
            target_scene: 1,
            name: "Scene 1".to_string(),
            backing_wav: None,
            song_start_s: Some(r3(start)),
            duration_s: r3((end - start).max(2.0)),
            entry_s: r3(entry),
            bpm,
            default_entry_s: r3(entry),
            default_bpm: bpm,
            count_in_beats: 4,
            persisted: false,
        });
    }

    (song_dir, seeded)
}

fn write_slot_to_metronome_json(raw: &mut Value, slot: &RecordingSlot) {
    let entry = raw
        .as_object_mut()
        .unwrap()
        .entry(slot.key.clone())
        .or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    let obj = entry.as_object_mut().unwrap();
    let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
    let r1 = |v: f64| (v * 10.0).round() / 10.0;
    obj.insert("name".to_string(), json!(slot.name));
    obj.insert(
        "target_scene".to_string(),
        json!(slot.target_scene.clamp(1, MAX_SCENES)),
    );
    obj.insert("entry_s".to_string(), json!(r3(slot.entry_s)));
    obj.insert("bpm".to_string(), json!(r1(slot.bpm)));
    obj.insert("default_entry_s".to_string(), json!(r3(slot.default_entry_s)));
    obj.insert("default_bpm".to_string(), json!(r1(slot.default_bpm)));
    obj.insert("count_in_beats".to_string(), json!(slot.count_in_beats));
    if let Some(ss) = slot.song_start_s {
        obj.insert("song_start_s".to_string(), json!(r3(ss)));
    }
    obj.insert("duration_s".to_string(), json!(r3(slot.duration_s)));
}

fn load_metronome_json(song_dir: &Path) -> Result<(PathBuf, Value), String> {
    fs::create_dir_all(song_dir).map_err(|e| format!("mkdir {}: {}", song_dir.display(), e))?;
    let metro_path = song_dir.join("metronome.json");
    let raw: Value = fs::read_to_string(&metro_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|v: &Value| v.is_object())
        .unwrap_or_else(|| json!({}));
    Ok((metro_path, raw))
}

pub fn save_metronome_slot(song_dir: &Path, slot: &RecordingSlot) -> Result<(), String> {
    let (metro_path, mut raw) = load_metronome_json(song_dir)?;
    write_slot_to_metronome_json(&mut raw, slot);
    atomic_write_json(&metro_path, &raw)
        .map_err(|e| format!("write {}: {}", metro_path.display(), e))
}

pub fn save_metronome_slots(song_dir: &Path, slots: &[RecordingSlot]) -> Result<(), String> {
    let (metro_path, mut raw) = load_metronome_json(song_dir)?;
    for slot in slots {
        write_slot_to_metronome_json(&mut raw, slot);
    }
    atomic_write_json(&metro_path, &raw)
        .map_err(|e| format!("write {}: {}", metro_path.display(), e))
}

#[allow(dead_code)]
struct ManifestInner {
    song_dir: PathBuf,
    takes_root: PathBuf,
    manifest_path: PathBuf,
    data: Value,
}

#[derive(Clone)]
pub struct ManifestStore {
    inner: Arc<Mutex<ManifestInner>>,
}

impl ManifestStore {
    pub fn open_lazy(song_dir: PathBuf, slots: &[RecordingSlot]) -> Self {
        let takes_root = song_dir.join("takes");
        let manifest_path = takes_root.join("manifest.json");
        let mut data: Value = fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|v: &Value| v.is_object())
            .unwrap_or_else(|| json!({}));

        {
            let obj = data.as_object_mut().unwrap();
            obj.insert("song_dir".to_string(), json!(song_dir.to_string_lossy()));
            if !obj.get("scenes").map(|v| v.is_object()).unwrap_or(false) {
                obj.insert("scenes".to_string(), json!({}));
            }
            let sc_map = obj.get_mut("scenes").unwrap().as_object_mut().unwrap();
            for s in slots {
                Self::sync_slot_in_map(sc_map, s);
            }
            Self::rebuild_groups_in_data(&mut data);
        }

        Self {
            inner: Arc::new(Mutex::new(ManifestInner {
                song_dir,
                takes_root,
                manifest_path,
                data,
            })),
        }
    }

    fn sync_slot_in_map(sc_map: &mut serde_json::Map<String, Value>, s: &RecordingSlot) {
        let entry = sc_map.entry(s.key.clone()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        let eo = entry.as_object_mut().unwrap();
        eo.insert("num".to_string(), json!(s.num));
        eo.insert(
            "target_scene".to_string(),
            json!(s.target_scene.clamp(1, MAX_SCENES)),
        );
        eo.insert("name".to_string(), json!(s.name));
        if let Some(ref w) = s.backing_wav {
            eo.insert("backing_wav".to_string(), json!(w.to_string_lossy()));
        } else if !eo.contains_key("backing_wav") {
            eo.insert("backing_wav".to_string(), json!(""));
        }
        eo.insert("backing_duration".to_string(), json!(s.duration_s));
        eo.insert("entry_s".to_string(), json!(s.entry_s));
        eo.insert("bpm".to_string(), json!(s.bpm));
        let takes: Vec<Value> = eo
            .get("takes")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|t| {
                        t.get("f32")
                            .and_then(|p| p.as_str())
                            .map(|p| Path::new(p).is_file())
                            .unwrap_or(false)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let valid_ids: Vec<String> = takes
            .iter()
            .filter_map(|t| t.get("id").and_then(|x| x.as_str()).map(|s| s.to_string()))
            .collect();
        let is_skipped = takes.is_empty();
        eo.insert("takes".to_string(), Value::Array(takes));
        eo.insert("skipped".to_string(), json!(is_skipped));
        let cur_main = eo.get("main_take").and_then(|v| v.as_str()).unwrap_or("");
        if !valid_ids.iter().any(|id| id == cur_main) {
            eo.insert("main_take".to_string(), Value::Null);
            eo.insert("main_f32".to_string(), Value::Null);
            eo.insert("main_wav".to_string(), Value::Null);
        }
    }

    fn rebuild_groups_in_data(data: &mut Value) {
        let mut grouped: BTreeMap<i32, TargetSceneGroup> = BTreeMap::new();
        if let Some(sc_map) = data.get("scenes").and_then(|v| v.as_object()) {
            let mut entries: Vec<(i32, &String, &serde_json::Map<String, Value>)> = sc_map
                .iter()
                .filter_map(|(k, v)| {
                    let eo = v.as_object()?;
                    let num = eo.get("num").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                    Some((num, k, eo))
                })
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            for (num, key, eo) in entries {
                let target_sc = eo
                    .get("target_scene")
                    .and_then(|x| x.as_i64())
                    .map(|n| n as i32)
                    .filter(|&n| (1..=MAX_SCENES).contains(&n))
                    .unwrap_or_else(|| num.clamp(1, MAX_SCENES));
                let g = grouped.entry(target_sc).or_insert_with(|| TargetSceneGroup {
                    target_scene: target_sc,
                    slots: Vec::new(),
                    main_takes: Vec::new(),
                    skipped: true,
                });
                g.slots.push(key.clone());
                if let Some(main_take) = eo.get("main_take").and_then(|x| x.as_str()) {
                    let main_f32 = eo.get("main_f32").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let main_wav = eo.get("main_wav").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let offset = eo
                        .get("main_backing_offset_s")
                        .and_then(|x| x.as_f64())
                        .or_else(|| eo.get("entry_s").and_then(|x| x.as_f64()))
                        .unwrap_or(0.0);
                    g.main_takes.push(GroupedMainTake {
                        slot_key: key.clone(),
                        main_take: main_take.to_string(),
                        main_f32,
                        main_wav,
                        main_backing_offset_s: offset,
                    });
                }
            }
        }
        let mut out_map = serde_json::Map::new();
        for (target_sc, mut g) in grouped {
            g.skipped = g.main_takes.is_empty();
            let main_takes_json: Vec<Value> = g
                .main_takes
                .iter()
                .map(|mt| {
                    json!({
                        "slot": mt.slot_key,
                        "main_take": mt.main_take,
                        "main_f32": mt.main_f32,
                        "main_wav": mt.main_wav,
                        "main_backing_offset_s": mt.main_backing_offset_s,
                    })
                })
                .collect();
            out_map.insert(
                target_sc.to_string(),
                json!({
                    "target_scene": target_sc,
                    "slots": g.slots,
                    "main_takes": main_takes_json,
                    "skipped": g.skipped,
                }),
            );
        }
        if let Some(obj) = data.as_object_mut() {
            obj.insert("target_scenes".to_string(), Value::Object(out_map));
        }
    }

    fn refresh_entry_skipped_and_groups(data: &mut Value, slot_key: &str) {
        if let Some(eo) = data
            .get_mut("scenes")
            .and_then(|s| s.get_mut(slot_key))
            .and_then(|v| v.as_object_mut())
        {
            let empty = eo
                .get("takes")
                .and_then(|v| v.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(true);
            eo.insert("skipped".to_string(), json!(empty));
        }
        Self::rebuild_groups_in_data(data);
    }

    #[allow(dead_code)]
    pub fn song_dir(&self) -> PathBuf {
        self.inner.lock().unwrap().song_dir.clone()
    }

    fn save_locked(inner: &ManifestInner) -> Result<(), String> {
        fs::create_dir_all(&inner.takes_root)
            .map_err(|e| format!("mkdir {}: {}", inner.takes_root.display(), e))?;
        atomic_write_json(&inner.manifest_path, &inner.data)
            .map_err(|e| format!("write {}: {}", inner.manifest_path.display(), e))
    }

    pub fn update_slot_meta(&self, slot: &RecordingSlot, persist_if_exists: bool) {
        let mut inner = self.inner.lock().unwrap();
        let sc_map = inner
            .data
            .as_object_mut()
            .unwrap()
            .entry("scenes")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .unwrap();
        Self::sync_slot_in_map(sc_map, slot);
        Self::rebuild_groups_in_data(&mut inner.data);
        if persist_if_exists && inner.manifest_path.exists() {
            let _ = Self::save_locked(&inner);
        }
    }

    pub fn update_slots_meta(&self, slots: &[RecordingSlot], persist_if_exists: bool) {
        let mut inner = self.inner.lock().unwrap();
        let sc_map = inner
            .data
            .as_object_mut()
            .unwrap()
            .entry("scenes")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .unwrap();
        for slot in slots {
            Self::sync_slot_in_map(sc_map, slot);
        }
        Self::rebuild_groups_in_data(&mut inner.data);
        if persist_if_exists && inner.manifest_path.exists() {
            let _ = Self::save_locked(&inner);
        }
    }

    #[allow(dead_code)]
    pub fn get_target_scene_groups(&self) -> BTreeMap<i32, TargetSceneGroup> {
        let inner = self.inner.lock().unwrap();
        let mut out = BTreeMap::new();
        let Some(ts_map) = inner.data.get("target_scenes").and_then(|v| v.as_object()) else {
            return out;
        };
        for (k, v) in ts_map {
            let Some(go) = v.as_object() else {
                continue;
            };
            let target_scene = go
                .get("target_scene")
                .and_then(|x| x.as_i64())
                .map(|n| n as i32)
                .or_else(|| k.parse::<i32>().ok())
                .unwrap_or(0);
            let slots = go
                .get("slots")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| s.as_str().map(|x| x.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let main_takes = go
                .get("main_takes")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|mt| {
                            let o = mt.as_object()?;
                            Some(GroupedMainTake {
                                slot_key: o.get("slot")?.as_str()?.to_string(),
                                main_take: o.get("main_take")?.as_str()?.to_string(),
                                main_f32: o.get("main_f32").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                main_wav: o.get("main_wav").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                main_backing_offset_s: o
                                    .get("main_backing_offset_s")
                                    .and_then(|x| x.as_f64())
                                    .unwrap_or(0.0),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let skipped = go.get("skipped").and_then(|x| x.as_bool()).unwrap_or(true);
            out.insert(
                target_scene,
                TargetSceneGroup {
                    target_scene,
                    slots,
                    main_takes,
                    skipped,
                },
            );
        }
        out
    }

    pub fn get_slot_entry(&self, slot_key: &str) -> SlotManifestEntry {
        let inner = self.inner.lock().unwrap();
        let Some(eo) = inner
            .data
            .get("scenes")
            .and_then(|s| s.get(slot_key))
            .and_then(|v| v.as_object())
        else {
            return SlotManifestEntry::default();
        };
        let takes: Vec<TakeRecord> = eo
            .get("takes")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| {
                        let o = t.as_object()?;
                        Some(TakeRecord {
                            id: o.get("id")?.as_str()?.to_string(),
                            num: o.get("num").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                            f32_path: o.get("f32").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                            wav_path: o.get("wav").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                            complete: o.get("complete").and_then(|v| v.as_bool()).unwrap_or(true),
                            backing_offset_s: o.get("backing_offset_s").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            created_at: o.get("created_at").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                            duration: o.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            peak_dbfs: o.get("peak_dbfs").and_then(|v| v.as_f64()).unwrap_or(-99.0),
                            act_rms_dbfs: o.get("act_rms_dbfs").and_then(|v| v.as_f64()).unwrap_or(-99.0),
                            clips: o.get("clips").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let num = eo.get("num").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let target_scene = eo
            .get("target_scene")
            .and_then(|v| v.as_i64())
            .map(|n| n as i32)
            .filter(|&n| (1..=MAX_SCENES).contains(&n))
            .unwrap_or_else(|| num.clamp(1, MAX_SCENES));
        let skipped = eo
            .get("skipped")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| takes.is_empty());
        SlotManifestEntry {
            num,
            target_scene,
            name: eo.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            backing_wav: eo.get("backing_wav").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            backing_duration: eo.get("backing_duration").and_then(|v| v.as_f64()).unwrap_or(0.0),
            entry_s: eo.get("entry_s").and_then(|v| v.as_f64()).unwrap_or(0.0),
            bpm: eo.get("bpm").and_then(|v| v.as_f64()).unwrap_or(110.0),
            takes,
            skipped,
            main_take: eo.get("main_take").and_then(|v| v.as_str()).map(|s| s.to_string()),
            main_f32: eo.get("main_f32").and_then(|v| v.as_str()).map(|s| s.to_string()),
            main_wav: eo.get("main_wav").and_then(|v| v.as_str()).map(|s| s.to_string()),
            main_backing_offset_s: eo.get("main_backing_offset_s").and_then(|v| v.as_f64()),
        }
    }

    pub fn add_take(
        &self,
        slot_key: &str,
        mono: &[f32],
        backing_offset_s: f64,
    ) -> Result<TakeRecord, String> {
        let mut inner = self.inner.lock().unwrap();
        let next_num = {
            let mut max_n = 0i32;
            if let Some(arr) = inner
                .data
                .get("scenes")
                .and_then(|s| s.get(slot_key))
                .and_then(|v| v.get("takes"))
                .and_then(|v| v.as_array())
            {
                for t in arr {
                    if let Some(id) = t.get("id").and_then(|v| v.as_str()) {
                        if let Some(n) = id.strip_prefix("take_").and_then(|s| s.parse::<i32>().ok()) {
                            max_n = max_n.max(n);
                        }
                    }
                }
            }
            max_n + 1
        };

        let take_id = format!("take_{:03}", next_num);
        let scene_dir = inner.takes_root.join(slot_key);
        fs::create_dir_all(&scene_dir).map_err(|e| format!("mkdir {}: {}", scene_dir.display(), e))?;
        let f32_path = scene_dir.join(format!("{}.f32", take_id));
        let wav_path = scene_dir.join(format!("{}.wav", take_id));
        let stats = save_mono_f32_and_wav(&f32_path, &wav_path, mono)?;
        let offset_r3 = (backing_offset_s * 1000.0).round() / 1000.0;
        let created_at = now_hms();

        let rec = TakeRecord {
            id: take_id.clone(),
            num: next_num,
            f32_path: f32_path.to_string_lossy().to_string(),
            wav_path: wav_path.to_string_lossy().to_string(),
            complete: true,
            backing_offset_s: offset_r3,
            created_at: created_at.clone(),
            duration: stats.duration,
            peak_dbfs: stats.peak_dbfs,
            act_rms_dbfs: stats.act_rms_dbfs,
            clips: stats.clips,
        };

        let val = json!({
            "id": rec.id,
            "num": rec.num,
            "f32": rec.f32_path,
            "wav": rec.wav_path,
            "complete": rec.complete,
            "backing_offset_s": rec.backing_offset_s,
            "created_at": rec.created_at,
            "duration": rec.duration,
            "peak_dbfs": rec.peak_dbfs,
            "act_rms_dbfs": rec.act_rms_dbfs,
            "clips": rec.clips,
        });

        {
            let sc_map = inner
                .data
                .as_object_mut()
                .unwrap()
                .entry("scenes")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .unwrap();
            let entry = sc_map.entry(slot_key.to_string()).or_insert_with(|| json!({}));
            let takes = entry
                .as_object_mut()
                .unwrap()
                .entry("takes")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap();
            takes.push(val);
        }
        Self::set_main_locked(&mut inner, slot_key, &take_id)?;
        Ok(rec)
    }

    fn copy_atomic(src: &Path, dst: &Path) -> Result<(), String> {
        let tmp = dst.with_file_name(format!(
            "{}.tmp",
            dst.file_name().unwrap().to_string_lossy()
        ));
        fs::copy(src, &tmp).map_err(|e| format!("copy {} -> {}: {}", src.display(), tmp.display(), e))?;
        fs::rename(&tmp, dst).map_err(|e| format!("rename {}: {}", dst.display(), e))
    }

    fn set_main_locked(inner: &mut ManifestInner, slot_key: &str, take_id: &str) -> Result<(), String> {
        let (f32_src, wav_src, offset) = {
            let Some(arr) = inner
                .data
                .get("scenes")
                .and_then(|s| s.get(slot_key))
                .and_then(|v| v.get("takes"))
                .and_then(|v| v.as_array())
            else {
                return Ok(());
            };
            let Some(m) = arr.iter().find(|t| t.get("id").and_then(|v| v.as_str()) == Some(take_id)) else {
                return Ok(());
            };
            (
                m.get("f32").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                m.get("wav").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                m.get("backing_offset_s").and_then(|v| v.as_f64()),
            )
        };
        if f32_src.is_empty() || !Path::new(&f32_src).is_file() {
            return Err(format!("Take file missing: {}", f32_src));
        }
        let scene_dir = inner.takes_root.join(slot_key);
        fs::create_dir_all(&scene_dir).map_err(|e| format!("mkdir {}: {}", scene_dir.display(), e))?;
        let main_f32 = scene_dir.join("main.f32");
        let main_wav = scene_dir.join("main.wav");
        Self::copy_atomic(Path::new(&f32_src), &main_f32)?;
        if !wav_src.is_empty() && Path::new(&wav_src).is_file() {
            Self::copy_atomic(Path::new(&wav_src), &main_wav)?;
        }
        let eo = inner
            .data
            .as_object_mut()
            .unwrap()
            .entry("scenes")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .unwrap()
            .entry(slot_key.to_string())
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .unwrap();
        let entry_fb = eo.get("entry_s").and_then(|v| v.as_f64()).unwrap_or(0.0);
        eo.insert("main_take".to_string(), json!(take_id));
        eo.insert("main_f32".to_string(), json!(main_f32.to_string_lossy()));
        eo.insert("main_wav".to_string(), json!(main_wav.to_string_lossy()));
        eo.insert("main_backing_offset_s".to_string(), json!(offset.unwrap_or(entry_fb)));
        Self::refresh_entry_skipped_and_groups(&mut inner.data, slot_key);
        Self::save_locked(inner)
    }

    pub fn set_main(&self, slot_key: &str, take_id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        Self::set_main_locked(&mut inner, slot_key, take_id)
    }

    pub fn delete_take(&self, slot_key: &str, take_id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let (f32_p, wav_p, was_main, fallback_id) = {
            let Some(eo) = inner
                .data
                .as_object_mut()
                .unwrap()
                .get_mut("scenes")
                .and_then(|s| s.get_mut(slot_key))
                .and_then(|v| v.as_object_mut())
            else {
                return Ok(());
            };
            let mut f32_p = String::new();
            let mut wav_p = String::new();
            let mut remaining = Vec::new();
            if let Some(arr) = eo.get("takes").and_then(|v| v.as_array()) {
                for t in arr {
                    if t.get("id").and_then(|v| v.as_str()) == Some(take_id) {
                        f32_p = t.get("f32").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        wav_p = t.get("wav").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    } else {
                        remaining.push(t.clone());
                    }
                }
            }
            let was_main = eo.get("main_take").and_then(|v| v.as_str()) == Some(take_id);
            let fb = remaining
                .last()
                .and_then(|t| t.get("id").and_then(|v| v.as_str()))
                .map(|s| s.to_string());
            eo.insert("takes".to_string(), Value::Array(remaining));
            (f32_p, wav_p, was_main, fb)
        };

        if !f32_p.is_empty() {
            let _ = fs::remove_file(&f32_p);
        }
        if !wav_p.is_empty() {
            let _ = fs::remove_file(&wav_p);
        }
        if was_main {
            if let Some(fb_id) = fallback_id {
                return Self::set_main_locked(&mut inner, slot_key, &fb_id);
            }
            let scene_dir = inner.takes_root.join(slot_key);
            let _ = fs::remove_file(scene_dir.join("main.f32"));
            let _ = fs::remove_file(scene_dir.join("main.wav"));
            if let Some(eo) = inner
                .data
                .as_object_mut()
                .unwrap()
                .get_mut("scenes")
                .and_then(|s| s.get_mut(slot_key))
                .and_then(|v| v.as_object_mut())
            {
                eo.insert("main_take".to_string(), Value::Null);
                eo.insert("main_f32".to_string(), Value::Null);
                eo.insert("main_wav".to_string(), Value::Null);
            }
        }
        Self::refresh_entry_skipped_and_groups(&mut inner.data, slot_key);
        Self::save_locked(&inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song_catalog::{LinkedPresets, Timelines};

    #[test]
    fn test_lazy_seed_does_not_create_dir() {
        let dir = std::env::temp_dir().join(format!("bias_lazy_seed_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let song = SongInfo {
            slug: "test-song".to_string(),
            title: "Test Song".to_string(),
            duration: 120.0,
            tracks: BTreeMap::new(),
            timelines: Timelines {
                bass: vec![
                    crate::song_catalog::Marker { time: 5.0, scene: 1, label: "Intro".to_string() },
                    crate::song_catalog::Marker { time: 40.0, scene: 2, label: "Verse".to_string() },
                ],
                guitar: vec![],
            },
            default_inst: "bass".to_string(),
            linked: LinkedPresets::default(),
            preset_sets: Vec::new(),
            loops: Vec::new(),
            tabs: crate::song_catalog::TabsCfg::default(),
        };
        let (out_dir, slots) = load_or_seed_slots(Some(&dir), &song, "bass", &[], None);
        assert_eq!(out_dir, dir);
        assert!(!dir.exists(), "lazy seed must not create directory on disk");
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].num, 1);
        assert_eq!(slots[0].song_start_s, Some(3.0));
        assert_eq!(slots[0].entry_s, 2.0);
        assert!(!slots[0].persisted);
        let _ = ManifestStore::open_lazy(dir.clone(), &slots);
        assert!(!dir.exists(), "ManifestStore::open_lazy must not create directory");
    }

    #[test]
    fn test_manifest_add_set_main_delete_fallback() {
        let dir = std::env::temp_dir().join(format!("bias_manifest_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let slot = RecordingSlot {
            key: "scene_01".to_string(),
            num: 1,
            target_scene: 1,
            name: "Intro".to_string(),
            backing_wav: None,
            song_start_s: Some(0.0),
            duration_s: 1.0,
            entry_s: 0.25,
            bpm: 120.0,
            default_entry_s: 0.25,
            default_bpm: 120.0,
            count_in_beats: 4,
            persisted: false,
        };
        let store = ManifestStore::open_lazy(dir.clone(), &[slot]);
        let t1 = store.add_take("scene_01", &vec![0.1f32; 4800], 0.25).expect("add t1");
        let t2 = store.add_take("scene_01", &vec![0.2f32; 4800], 0.50).expect("add t2");
        assert_eq!(store.get_slot_entry("scene_01").main_take.as_deref(), Some(t2.id.as_str()));
        assert!(dir.join("takes/scene_01/main.f32").is_file());

        store.set_main("scene_01", &t1.id).expect("set main t1");
        assert_eq!(store.get_slot_entry("scene_01").main_take.as_deref(), Some(t1.id.as_str()));

        store.delete_take("scene_01", &t1.id).expect("del t1");
        assert_eq!(store.get_slot_entry("scene_01").main_take.as_deref(), Some(t2.id.as_str()));

        store.delete_take("scene_01", &t2.id).expect("del t2");
        assert_eq!(store.get_slot_entry("scene_01").main_take, None);
        assert!(!dir.join("takes/scene_01/main.f32").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_existing_playalong_dirs() {
        let pneuma = Path::new("/home/mito/Documents/BIAS-FX2/playalong/pneuma");
        if pneuma.is_dir() {
            let song = SongInfo {
                slug: "pneuma".to_string(),
                title: "Tool - Pneuma".to_string(),
                duration: 700.0,
                tracks: BTreeMap::new(),
                timelines: Timelines::default(),
                default_inst: "bass".to_string(),
                linked: LinkedPresets::default(),
                preset_sets: Vec::new(),
                loops: Vec::new(),
                tabs: crate::song_catalog::TabsCfg::default(),
            };
            let (_, slots) = load_or_seed_slots(Some(pneuma), &song, "bass", &[], None);
            assert_eq!(slots.len(), 4);
            assert!(slots[0].backing_wav.is_some());
        }
        let mm = Path::new("/home/mito/Documents/BIAS-FX2/playalong/my-medicine");
        if mm.is_dir() {
            let song = SongInfo {
                slug: "my-medicine".to_string(),
                title: "The Pretty Reckless - My Medicine".to_string(),
                duration: 200.0,
                tracks: BTreeMap::new(),
                timelines: Timelines::default(),
                default_inst: "bass".to_string(),
                linked: LinkedPresets::default(),
                preset_sets: Vec::new(),
                loops: Vec::new(),
                tabs: crate::song_catalog::TabsCfg::default(),
            };
            let (_, slots) = load_or_seed_slots(Some(mm), &song, "bass", &[], None);
            assert_eq!(slots.len(), 4);
            assert!(slots[0].song_start_s.is_some());
        }
    }

    #[test]
    fn test_snap_end_to_bar_end() {
        let mk = |idx, s, e| PlaybackSlot {
            slot_idx: idx,
            measure_idx: idx,
            bar_number: (idx + 1) as i32,
            pass_num: 1,
            beat_quarters: 4.0,
            nominal_duration: e - s,
            start_time: s,
            end_time: e,
        };
        let bars = vec![mk(0, 10.0, 13.5), mk(1, 13.5, 17.0), mk(2, 17.0, 20.2)];
        // Mid-bar end extends to finish the bar
        assert!((snap_end_to_bar_end(&bars, 0.0, 18.5, 100.0) - 20.2).abs() < 1e-6);
        // Right at a bar start stays put instead of adding a whole extra bar
        assert!((snap_end_to_bar_end(&bars, 0.0, 17.0, 100.0) - 17.0).abs() < 1e-6);
        // Clamps to max_dur_s
        assert!((snap_end_to_bar_end(&bars, 0.0, 18.5, 19.5) - 19.5).abs() < 1e-6);
        // Empty tab_slots falls back to raw_end_s
        assert!((snap_end_to_bar_end(&[], 0.0, 18.5, 100.0) - 18.5).abs() < 1e-6);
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

    fn mk_test_song(markers: Vec<crate::song_catalog::Marker>) -> SongInfo {
        SongInfo {
            slug: "test-16".to_string(),
            title: "Test 16".to_string(),
            duration: 600.0,
            tracks: BTreeMap::new(),
            timelines: Timelines {
                bass: markers,
                guitar: vec![],
            },
            default_inst: "bass".to_string(),
            linked: LinkedPresets::default(),
            preset_sets: Vec::new(),
            loops: Vec::new(),
            tabs: crate::song_catalog::TabsCfg::default(),
        }
    }

    #[test]
    fn test_seed_up_to_16_and_legacy_4_scene_target_default() {
        // 1. Seeding from timeline with 16 unique scenes seeds all 16 (and ignores >16)
        let dir = mk_temp_dir("seed_16");
        let mut markers: Vec<crate::song_catalog::Marker> = (1..=16)
            .map(|sc| crate::song_catalog::Marker {
                time: (sc as f64) * 10.0,
                scene: sc,
                label: format!("Part {}", sc),
            })
            .collect();
        markers.push(crate::song_catalog::Marker {
            time: 200.0,
            scene: 17,
            label: "Ignored".to_string(),
        });
        let song = mk_test_song(markers);
        let (_, slots) = load_or_seed_slots(Some(&dir), &song, "bass", &[], None);
        assert_eq!(slots.len(), 16);
        assert_eq!(slots[0].key, "scene_01");
        assert_eq!(slots[15].key, "scene_16");
        assert_eq!(slots[15].num, 16);
        assert_eq!(slots[15].target_scene, 16);
        assert_eq!(next_available_slot_num(&slots, crate::song_catalog::MAX_SCENES), None);
        assert!(!dir.exists(), "lazy seed must not create dir");

        // 2. Seeding gated by max_scenes = Some(8) seeds only scenes 1..=8
        let (_, capped) = load_or_seed_slots_for_max(Some(&dir), &song, "bass", &[], None, Some(8));
        assert_eq!(capped.len(), 8);
        assert_eq!(capped[7].num, 8);
        assert_eq!(next_available_slot_num(&capped, crate::song_catalog::MAX_SCENES), Some(9));

        // 3. Legacy 4-scene metronome.json without target_scene defaults target_scene = num
        fs::create_dir_all(&dir).unwrap();
        let legacy_json = json!({
            "scene_01": {"name": "Intro", "entry_s": 1.0, "bpm": 120.0, "song_start_s": 0.0, "duration_s": 10.0},
            "scene_02": {"name": "Verse", "entry_s": 1.5, "bpm": 120.0, "song_start_s": 10.0, "duration_s": 12.0},
            "scene_03": {"name": "Chorus", "entry_s": 2.0, "bpm": 120.0, "song_start_s": 22.0, "duration_s": 14.0},
            "scene_04": {"name": "Bridge", "entry_s": 1.0, "bpm": 120.0, "song_start_s": 36.0, "duration_s": 16.0}
        });
        fs::write(dir.join("metronome.json"), serde_json::to_string_pretty(&legacy_json).unwrap()).unwrap();
        let (_, loaded) = load_or_seed_slots_for_max(Some(&dir), &song, "bass", &[], None, Some(2));
        assert_eq!(loaded.len(), 4, "persisted legacy slots must never be dropped");
        for (i, s) in loaded.iter().enumerate() {
            assert_eq!(s.num, (i + 1) as i32);
            assert_eq!(s.target_scene, (i + 1) as i32);
            assert!(s.persisted);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_target_scene_persistence_skipped_and_grouped_manifest() {
        let dir = mk_temp_dir("manifest_groups");
        let mk_slot = |num: i32, target_scene: i32, name: &str| RecordingSlot {
            key: format!("scene_{:02}", num),
            num,
            target_scene,
            name: name.to_string(),
            backing_wav: None,
            song_start_s: Some((num as f64) * 10.0),
            duration_s: 2.0,
            entry_s: 0.25,
            bpm: 120.0,
            default_entry_s: 0.25,
            default_bpm: 120.0,
            count_in_beats: 4,
            persisted: false,
        };
        let s1 = mk_slot(1, 1, "Empty Intro");
        let s2 = mk_slot(2, 2, "Verse A");
        let s5 = mk_slot(5, 2, "Verse B");

        save_metronome_slot(&dir, &s1).unwrap();
        save_metronome_slot(&dir, &s2).unwrap();
        save_metronome_slot(&dir, &s5).unwrap();

        let song = mk_test_song(Vec::new());
        let (_, reloaded) = load_or_seed_slots(Some(&dir), &song, "bass", &[], None);
        assert_eq!(reloaded.len(), 3);
        assert_eq!(reloaded[0].target_scene, 1);
        assert_eq!(reloaded[1].target_scene, 2);
        assert_eq!(reloaded[2].target_scene, 2);

        let store = ManifestStore::open_lazy(dir.clone(), &reloaded);
        assert!(store.get_slot_entry("scene_01").skipped);
        assert_eq!(store.get_slot_entry("scene_05").target_scene, 2);

        let t2 = store.add_take("scene_02", &vec![0.1f32; 4800], 0.25).unwrap();
        let t5 = store.add_take("scene_05", &vec![0.2f32; 4800], 0.50).unwrap();

        assert!(store.get_slot_entry("scene_01").skipped);
        assert!(!store.get_slot_entry("scene_02").skipped);
        assert!(!store.get_slot_entry("scene_05").skipped);

        let groups = store.get_target_scene_groups();
        assert_eq!(groups.len(), 2);
        assert!(groups[&1].skipped);
        assert!(groups[&1].main_takes.is_empty());
        assert_eq!(groups[&2].slots, vec!["scene_02", "scene_05"]);
        assert!(!groups[&2].skipped);
        assert_eq!(groups[&2].main_takes.len(), 2);
        assert_eq!(groups[&2].main_takes[0].slot_key, "scene_02");
        assert_eq!(groups[&2].main_takes[0].main_take, t2.id);
        assert_eq!(groups[&2].main_takes[1].slot_key, "scene_05");
        assert_eq!(groups[&2].main_takes[1].main_take, t5.id);

        // Verify on-disk manifest.json preserves reamp.py fields and exposes skipped + target_scenes
        let disk: Value = serde_json::from_str(&fs::read_to_string(dir.join("takes/manifest.json")).unwrap()).unwrap();
        assert_eq!(disk["scenes"]["scene_01"]["skipped"], true);
        assert_eq!(disk["scenes"]["scene_01"]["target_scene"], 1);
        assert_eq!(disk["scenes"]["scene_02"]["skipped"], false);
        assert_eq!(disk["scenes"]["scene_02"]["main_take"], t2.id);
        assert!(disk["scenes"]["scene_02"]["main_f32"].as_str().unwrap().ends_with("scene_02/main.f32"));
        assert_eq!(disk["scenes"]["scene_05"]["target_scene"], 2);
        assert_eq!(disk["target_scenes"]["2"]["main_takes"].as_array().unwrap().len(), 2);
        assert_eq!(disk["target_scenes"]["1"]["skipped"], true);

        // Deleting all takes from scene_02 marks it skipped again, group 2 remains populated via scene_05
        store.delete_take("scene_02", &t2.id).unwrap();
        assert!(store.get_slot_entry("scene_02").skipped);
        let groups_after = store.get_target_scene_groups();
        assert!(!groups_after[&2].skipped);
        assert_eq!(groups_after[&2].main_takes.len(), 1);
        assert_eq!(groups_after[&2].main_takes[0].slot_key, "scene_05");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_group_ungroup_slots_and_badges() {
        let mk_slot = |num: i32| RecordingSlot {
            key: format!("scene_{:02}", num),
            num,
            target_scene: num,
            name: format!("Scene {}", num),
            backing_wav: None,
            song_start_s: Some((num as f64) * 10.0),
            duration_s: 12.0,
            entry_s: 2.0,
            bpm: 110.0,
            default_entry_s: 2.0,
            default_bpm: 110.0,
            count_in_beats: 4,
            persisted: false,
        };
        let mut slots = vec![mk_slot(1), mk_slot(2), mk_slot(3), mk_slot(5)];
        assert_eq!(slot_badges(&slots), vec!["S1", "S2", "S3", "S5"]);
        assert!(!slot_is_grouped(&slots, 1));
        assert!(!ungroup_slot(&mut slots, 1, 8), "ungrouping standalone slot is a no-op");
        assert!(!group_slots(&mut slots, 1, 1), "grouping slot onto itself is a no-op");

        // Drag slot 5 (idx 3) onto slot 2 (idx 1) -> both target Scene 2 with 2a / 2b badges
        assert!(group_slots(&mut slots, 3, 1));
        assert_eq!(slots[1].target_scene, 2);
        assert_eq!(slots[3].target_scene, 2);
        assert!(slot_is_grouped(&slots, 1));
        assert!(slot_is_grouped(&slots, 3));
        assert!(!slot_is_grouped(&slots, 0));
        assert_eq!(slot_badges(&slots), vec!["S1", "2a", "S3", "2b"]);

        // Drag slot 3 (idx 2) onto slot 5 (idx 3, currently targeting Scene 2) -> 2a / 2b / 2c
        assert!(group_slots(&mut slots, 2, 3));
        assert_eq!(slots[2].target_scene, 2);
        assert_eq!(slot_badges(&slots), vec!["S1", "2a", "2b", "2c"]);

        // Backing windows remain completely independent
        assert_eq!(slots[1].song_start_s, Some(20.0));
        assert_eq!(slots[2].song_start_s, Some(30.0));
        assert_eq!(slots[3].song_start_s, Some(50.0));

        // Drag slot 5 (idx 3) out of group -> restores its own num (5)
        assert!(ungroup_slot(&mut slots, 3, 8));
        assert_eq!(slots[3].target_scene, 5);
        assert_eq!(slot_badges(&slots), vec!["S1", "2a", "2b", "S5"]);

        // Drag slot 2 (idx 1) out while slot 3 still holds target 2 -> slot 2 gets smallest free (3)
        assert!(ungroup_slot(&mut slots, 1, 8));
        assert_eq!(slots[1].target_scene, 3);
        assert_eq!(slots[2].target_scene, 2);
        assert!(!slot_is_grouped(&slots, 1));
        assert!(!slot_is_grouped(&slots, 2));
        assert_eq!(slot_badges(&slots), vec!["S1", "S3", "S2", "S5"]);

        // If preferred num exceeds max_scenes (e.g. max_scenes=4), pick smallest free within 1..=4
        slots[3].target_scene = 2; // group slot 5 onto 2
        slots[1].target_scene = 4; // 1,2,4 taken; 3 is free
        assert!(ungroup_slot(&mut slots, 3, 4));
        assert_eq!(slots[3].target_scene, 3);
    }

    #[test]
    fn test_save_metronome_slots_preserves_unpersisted_siblings_and_reports_errors() {
        let dir = mk_temp_dir("save_all_unpersisted");
        let markers = (1..=4)
            .map(|sc| crate::song_catalog::Marker {
                time: (sc as f64) * 10.0,
                scene: sc,
                label: format!("Part {}", sc),
            })
            .collect();
        let song = mk_test_song(markers);
        let (_, mut slots) = load_or_seed_slots(Some(&dir), &song, "bass", &[], None);
        assert_eq!(slots.len(), 4);
        assert!(slots.iter().all(|s| !s.persisted));

        assert!(group_slots(&mut slots, 3, 1));
        save_metronome_slots(&dir, &slots).unwrap();

        let (_, reloaded) = load_or_seed_slots_for_max(Some(&dir), &song, "bass", &[], None, Some(4));
        assert_eq!(reloaded.len(), 4, "all sibling loops must survive grouping from fresh seed");
        assert_eq!(reloaded[0].target_scene, 1);
        assert_eq!(reloaded[1].target_scene, 2);
        assert_eq!(reloaded[2].target_scene, 3);
        assert_eq!(reloaded[3].target_scene, 2);
        assert!(reloaded.iter().all(|s| s.persisted));

        // Failing write (directory at metronome.json) must return Err
        let bad_dir = mk_temp_dir("save_slots_err");
        fs::create_dir_all(bad_dir.join("metronome.json")).unwrap();
        assert!(save_metronome_slots(&bad_dir, &slots).is_err());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&bad_dir);
    }
}
