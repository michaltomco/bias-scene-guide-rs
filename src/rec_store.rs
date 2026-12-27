use crate::gp_parser::PlaybackSlot;
use crate::rec_audio::{detect_entry_and_bpm, load_wav_stereo_f32, probe_wav_duration, save_mono_f32_and_wav};
use crate::song_catalog::{SongInfo, MAX_SCENES};
use crate::util::{atomic_write_json, playalong_dir_path};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
pub fn next_available_slot_num(slots: &[RecordingSlot], max_slots: i32) -> Option<i32> {
    let limit = max_slots.clamp(1, MAX_SCENES);
    (1..=limit).find(|n| !slots.iter().any(|s| s.num == *n))
}

#[allow(dead_code)] // Legacy shim; remove in #34.
pub fn slot_is_grouped(slots: &[RecordingSlot], idx: usize) -> bool {
    let Some(target) = slots.get(idx).map(|s| s.target_scene) else {
        return false;
    };
    slots.iter().filter(|s| s.target_scene == target).count() > 1
}

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
impl RecordingSlot {
    pub fn end_s(&self) -> Option<f64> {
        self.song_start_s.map(|ss| ss + self.duration_s)
    }

    pub fn riff_duration_s(&self) -> f64 {
        (self.duration_s - self.entry_s).max(0.5)
    }
}

#[derive(Clone, Debug, PartialEq)]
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

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
pub fn save_metronome_slot(song_dir: &Path, slot: &RecordingSlot) -> Result<(), String> {
    let (metro_path, mut raw) = load_metronome_json(song_dir)?;
    write_slot_to_metronome_json(&mut raw, slot);
    atomic_write_json(&metro_path, &raw)
        .map_err(|e| format!("write {}: {}", metro_path.display(), e))
}

#[allow(dead_code)] // Legacy shim; remove in #34.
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

#[allow(dead_code)] // Legacy shim; remove in #34.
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

// ============================================================================
// Unified RecordingSession core
// ============================================================================

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn loop_key_for_num(num: i32) -> String {
    format!("scene_{:02}", num)
}

fn parse_loop_num(key: &str) -> Option<i32> {
    key.strip_prefix("scene_").and_then(|s| s.parse::<i32>().ok())
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingLoop {
    pub key: String,
    pub num: i32,
    pub target_scene: i32,
    pub name: String,
    pub backing_wav: Option<PathBuf>,
    pub song_start_s: Option<f64>,
    pub duration_s: f64,
    pub recording_start_s: f64,
    pub bpm: f64,
    pub default_recording_start_s: f64,
    pub default_bpm: f64,
    pub count_in_beats: usize,
    pub persisted: bool,
}

impl RecordingLoop {
    pub fn end_s(&self) -> Option<f64> {
        self.song_start_s.map(|ss| ss + self.duration_s)
    }

    pub fn riff_duration_s(&self) -> f64 {
        (self.duration_s - self.recording_start_s).max(0.5)
    }
}

#[derive(Clone, Debug)]
pub struct RecordingSeedInput {
    pub slug: String,
    pub duration_s: f64,
    pub markers: Vec<crate::song_catalog::Marker>,
    pub tab_slots: Vec<PlaybackSlot>,
    pub loop_range: Option<(f64, f64)>,
    pub max_scenes: Option<i32>,
    pub explicit_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoopTakesSummary {
    pub num: i32,
    pub target_scene: i32,
    pub name: String,
    pub backing_wav: String,
    pub backing_duration: f64,
    pub recording_start_s: f64,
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
pub struct GroupedLoopMainTake {
    pub loop_key: String,
    pub main_take: String,
    pub main_f32: String,
    pub main_wav: String,
    pub main_backing_offset_s: f64,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct TargetSceneLoopGroup {
    pub target_scene: i32,
    pub loop_keys: Vec<String>,
    pub main_takes: Vec<GroupedLoopMainTake>,
    pub skipped: bool,
}

pub fn next_available_loop_num(loops: &[RecordingLoop], max_loops: i32) -> Option<i32> {
    let limit = max_loops.clamp(1, MAX_SCENES);
    (1..=limit).find(|n| !loops.iter().any(|l| l.num == *n))
}

pub fn loop_is_grouped(loops: &[RecordingLoop], idx: usize) -> bool {
    let Some(target) = loops.get(idx).map(|l| l.target_scene) else {
        return false;
    };
    loops.iter().filter(|l| l.target_scene == target).count() > 1
}

pub fn loop_badges(loops: &[RecordingLoop]) -> Vec<String> {
    let mut members_by_target: BTreeMap<i32, Vec<(i32, usize)>> = BTreeMap::new();
    for (i, l) in loops.iter().enumerate() {
        members_by_target
            .entry(l.target_scene)
            .or_default()
            .push((l.num, i));
    }
    let mut badges = vec![String::new(); loops.len()];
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

fn discover_legacy_wavs(song_dir: &Path) -> BTreeMap<String, (i32, String, PathBuf)> {
    let mut wav_by_key = BTreeMap::new();
    if song_dir.is_dir() {
        let mut wavs: Vec<PathBuf> = fs::read_dir(song_dir)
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
            let key = loop_key_for_num(num);
            wav_by_key.insert(key, (num, name, wav));
        }
    }
    wav_by_key
}

fn seed_loops_from_input(seed: &RecordingSeedInput) -> Vec<RecordingLoop> {
    let seed_cap = seed.max_scenes.unwrap_or(MAX_SCENES).clamp(1, MAX_SCENES);
    let mut seeded = Vec::new();
    let mut seen_scenes = [false; (MAX_SCENES as usize) + 1];
    for mk in &seed.markers {
        if (1..=seed_cap).contains(&mk.scene) && !seen_scenes[mk.scene as usize] {
            seen_scenes[mk.scene as usize] = true;
            let t = mk.time.max(0.0);
            let start = (t - 2.0).max(0.0);
            let end = snap_end_to_bar_end(&seed.tab_slots, start, t + 18.0, seed.duration_s);
            let entry = (t - start).clamp(0.0, (end - start - 0.5).max(0.0));
            let bpm = r1(estimate_bpm_from_tab_slots(&seed.tab_slots, t).unwrap_or(110.0));
            seeded.push(RecordingLoop {
                key: loop_key_for_num(mk.scene),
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
                recording_start_s: r3(entry),
                bpm,
                default_recording_start_s: r3(entry),
                default_bpm: bpm,
                count_in_beats: 4,
                persisted: false,
            });
        }
    }
    seeded.sort_by_key(|l| l.num);

    if seeded.is_empty() {
        let (start, raw_end) = match seed.loop_range {
            Some((a, b)) if b > a + 0.5 => (a.max(0.0), b),
            _ => {
                let d = if seed.duration_s > 0.0 {
                    seed.duration_s.min(20.0)
                } else {
                    20.0
                };
                (0.0, d.max(2.0))
            }
        };
        let end = snap_end_to_bar_end(&seed.tab_slots, start, raw_end, seed.duration_s);
        let bpm = r1(estimate_bpm_from_tab_slots(&seed.tab_slots, start).unwrap_or(110.0));
        let entry = (2.0f64).min((end - start) * 0.25);
        seeded.push(RecordingLoop {
            key: loop_key_for_num(1),
            num: 1,
            target_scene: 1,
            name: "Scene 1".to_string(),
            backing_wav: None,
            song_start_s: Some(r3(start)),
            duration_s: r3((end - start).max(2.0)),
            recording_start_s: r3(entry),
            bpm,
            default_recording_start_s: r3(entry),
            default_bpm: bpm,
            count_in_beats: 4,
            persisted: false,
        });
    }
    seeded
}

fn read_json_object_optional(path: &Path) -> Result<Option<Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {}", path.display(), e)),
    };
    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("parse {}: {}", path.display(), e))?;
    if !val.is_object() {
        return Err(format!("invalid {}: expected JSON object", path.display()));
    }
    Ok(Some(val))
}

struct RecordingSessionInner {
    slug: String,
    song_dir: PathBuf,
    metro_path: PathBuf,
    takes_root: PathBuf,
    manifest_path: PathBuf,
    loops: Vec<RecordingLoop>,
    metro_data: Value,
    manifest_data: Value,
    manifest_dirty: bool,
}

#[derive(Clone)]
pub struct RecordingSession {
    inner: Arc<Mutex<RecordingSessionInner>>,
}

impl RecordingSession {
    pub fn open(seed: RecordingSeedInput) -> Result<Self, String> {
        let song_dir = seed
            .explicit_dir
            .clone()
            .unwrap_or_else(|| playalong_dir_path().join(&seed.slug));
        let metro_path = song_dir.join("metronome.json");
        let takes_root = song_dir.join("takes");
        let manifest_path = takes_root.join("manifest.json");

        let metro_data = read_json_object_optional(&metro_path)?.unwrap_or_else(|| json!({}));
        let mut manifest_data =
            read_json_object_optional(&manifest_path)?.unwrap_or_else(|| json!({}));
        let manifest_existed = manifest_path.exists();

        let wav_by_key = discover_legacy_wavs(&song_dir);
        let metro_obj = metro_data.as_object().unwrap();

        let mut keys: Vec<String> = metro_obj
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

        let loops = if !keys.is_empty() {
            let mut loaded = Vec::new();
            for key in keys {
                let num_from_key = parse_loop_num(&key).unwrap_or((loaded.len() + 1) as i32);
                let wav_entry = wav_by_key.get(&key);
                let mc = metro_obj.get(&key).filter(|v| v.is_object());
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

                let (
                    recording_start_s,
                    bpm,
                    default_recording_start_s,
                    default_bpm,
                    count_in_beats,
                    song_start_s,
                    duration_s,
                ) = if let Some(m) = mc {
                    let e = m.get("entry_s").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let b = m.get("bpm").and_then(|v| v.as_f64()).unwrap_or(110.0);
                    let de = m
                        .get("default_entry_s")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(e);
                    let db = m
                        .get("default_bpm")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(b);
                    let ci = m
                        .get("count_in_beats")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(4) as usize;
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

                let target_scene = mc
                    .and_then(|v| v.get("target_scene"))
                    .and_then(|v| v.as_i64())
                    .map(|n| n as i32)
                    .filter(|&n| (1..=MAX_SCENES).contains(&n))
                    .unwrap_or_else(|| num.clamp(1, MAX_SCENES));

                loaded.push(RecordingLoop {
                    key,
                    num,
                    target_scene,
                    name,
                    backing_wav,
                    song_start_s: song_start_s.map(r3),
                    duration_s: r3(duration_s),
                    recording_start_s: r3(recording_start_s),
                    bpm: r1(bpm),
                    default_recording_start_s: r3(default_recording_start_s),
                    default_bpm: r1(default_bpm),
                    count_in_beats,
                    persisted: mc.is_some(),
                });
            }
            loaded
        } else {
            seed_loops_from_input(&seed)
        };

        let before_sync = manifest_data.clone();
        {
            let obj = manifest_data.as_object_mut().unwrap();
            obj.insert("song_dir".to_string(), json!(song_dir.to_string_lossy()));
            if !obj.get("scenes").map(|v| v.is_object()).unwrap_or(false) {
                obj.insert("scenes".to_string(), json!({}));
            }
            let sc_map = obj.get_mut("scenes").unwrap().as_object_mut().unwrap();
            for lp in &loops {
                Self::sync_loop_in_manifest_map(sc_map, lp);
            }
            Self::rebuild_groups_in_manifest(&mut manifest_data);
        }
        let manifest_dirty = manifest_existed && manifest_data != before_sync;

        Ok(Self {
            inner: Arc::new(Mutex::new(RecordingSessionInner {
                slug: seed.slug,
                song_dir,
                metro_path,
                takes_root,
                manifest_path,
                loops,
                metro_data,
                manifest_data,
                manifest_dirty,
            })),
        })
    }

    fn sync_loop_in_manifest_map(sc_map: &mut serde_json::Map<String, Value>, lp: &RecordingLoop) {
        let entry = sc_map.entry(lp.key.clone()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        let eo = entry.as_object_mut().unwrap();
        eo.insert("num".to_string(), json!(lp.num));
        eo.insert(
            "target_scene".to_string(),
            json!(lp.target_scene.clamp(1, MAX_SCENES)),
        );
        eo.insert("name".to_string(), json!(lp.name));
        if let Some(ref w) = lp.backing_wav {
            eo.insert("backing_wav".to_string(), json!(w.to_string_lossy()));
        } else if !eo.contains_key("backing_wav") {
            eo.insert("backing_wav".to_string(), json!(""));
        }
        eo.insert("backing_duration".to_string(), json!(lp.duration_s));
        eo.insert("entry_s".to_string(), json!(lp.recording_start_s));
        eo.insert("bpm".to_string(), json!(lp.bpm));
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
            eo.insert("main_backing_offset_s".to_string(), Value::Null);
        }
    }

    fn rebuild_groups_in_manifest(data: &mut Value) {
        let mut grouped: BTreeMap<i32, TargetSceneLoopGroup> = BTreeMap::new();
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
                let g = grouped.entry(target_sc).or_insert_with(|| TargetSceneLoopGroup {
                    target_scene: target_sc,
                    loop_keys: Vec::new(),
                    main_takes: Vec::new(),
                    skipped: true,
                });
                g.loop_keys.push(key.clone());
                if let Some(main_take) = eo.get("main_take").and_then(|x| x.as_str()) {
                    let main_f32 = eo
                        .get("main_f32")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let main_wav = eo
                        .get("main_wav")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let offset = eo
                        .get("main_backing_offset_s")
                        .and_then(|x| x.as_f64())
                        .or_else(|| eo.get("entry_s").and_then(|x| x.as_f64()))
                        .unwrap_or(0.0);
                    g.main_takes.push(GroupedLoopMainTake {
                        loop_key: key.clone(),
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
                        "slot": mt.loop_key,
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
                    "slots": g.loop_keys,
                    "main_takes": main_takes_json,
                    "skipped": g.skipped,
                }),
            );
        }
        if let Some(obj) = data.as_object_mut() {
            obj.insert("target_scenes".to_string(), Value::Object(out_map));
        }
    }

    pub fn slug(&self) -> String {
        self.inner.lock().unwrap().slug.clone()
    }

    #[allow(dead_code)]
    pub fn song_dir(&self) -> PathBuf {
        self.inner.lock().unwrap().song_dir.clone()
    }

    pub fn loops(&self) -> Vec<RecordingLoop> {
        self.inner.lock().unwrap().loops.clone()
    }

    #[allow(dead_code)]
    pub fn get_loop(&self, loop_key: &str) -> Option<RecordingLoop> {
        self.inner
            .lock()
            .unwrap()
            .loops
            .iter()
            .find(|l| l.key == loop_key)
            .cloned()
    }

    pub fn loop_at(&self, idx: usize) -> Option<RecordingLoop> {
        self.inner.lock().unwrap().loops.get(idx).cloned()
    }

    fn write_loop_to_metronome_json(raw: &mut Value, lp: &RecordingLoop) {
        let entry = raw
            .as_object_mut()
            .unwrap()
            .entry(lp.key.clone())
            .or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        let obj = entry.as_object_mut().unwrap();
        obj.insert("name".to_string(), json!(lp.name));
        obj.insert(
            "target_scene".to_string(),
            json!(lp.target_scene.clamp(1, MAX_SCENES)),
        );
        obj.insert("entry_s".to_string(), json!(r3(lp.recording_start_s)));
        obj.insert("bpm".to_string(), json!(r1(lp.bpm)));
        obj.insert(
            "default_entry_s".to_string(),
            json!(r3(lp.default_recording_start_s)),
        );
        obj.insert("default_bpm".to_string(), json!(r1(lp.default_bpm)));
        obj.insert("count_in_beats".to_string(), json!(lp.count_in_beats));
        if let Some(ss) = lp.song_start_s {
            obj.insert("song_start_s".to_string(), json!(r3(ss)));
        }
        obj.insert("duration_s".to_string(), json!(r3(lp.duration_s)));
    }

    fn commit_loops_locked(
        inner: &mut RecordingSessionInner,
        prev_loops: Vec<RecordingLoop>,
        dirty_keys: &[String],
    ) -> Result<(), String> {
        let bootstrap_all =
            prev_loops.iter().any(|l| !l.persisted) || !inner.metro_path.exists();
        let keys_to_write: Vec<String> = if bootstrap_all {
            inner.loops.iter().map(|l| l.key.clone()).collect()
        } else {
            dirty_keys.to_vec()
        };

        let mut next_metro = inner.metro_data.clone();
        if !next_metro.is_object() {
            next_metro = json!({});
        }
        for lp in &inner.loops {
            if keys_to_write.iter().any(|k| k == &lp.key) {
                Self::write_loop_to_metronome_json(&mut next_metro, lp);
            }
        }

        // Primary write first: metronome.json
        if let Err(e) = fs::create_dir_all(&inner.song_dir)
            .map_err(|e| format!("mkdir {}: {}", inner.song_dir.display(), e))
            .and_then(|()| {
                atomic_write_json(&inner.metro_path, &next_metro)
                    .map_err(|e| format!("write {}: {}", inner.metro_path.display(), e))
            })
        {
            inner.loops = prev_loops;
            return Err(e);
        }

        // Primary committed: update in-memory metronome state, persisted flags, and manifest view
        inner.metro_data = next_metro;
        let written_loops: Vec<RecordingLoop> = inner
            .loops
            .iter_mut()
            .filter(|lp| keys_to_write.iter().any(|k| k == &lp.key))
            .map(|lp| {
                lp.persisted = true;
                lp.clone()
            })
            .collect();

        {
            let sc_map = inner
                .manifest_data
                .as_object_mut()
                .unwrap()
                .entry("scenes")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .unwrap();
            for lp in &written_loops {
                Self::sync_loop_in_manifest_map(sc_map, lp);
            }
            Self::rebuild_groups_in_manifest(&mut inner.manifest_data);
        }

        // Secondary mirror write: only if takes/manifest.json already exists on disk
        if inner.manifest_path.exists() {
            if let Err(e) = atomic_write_json(&inner.manifest_path, &inner.manifest_data)
                .map_err(|e| format!("write {}: {}", inner.manifest_path.display(), e))
            {
                inner.manifest_dirty = true;
                return Err(e);
            }
            inner.manifest_dirty = false;
        }
        Ok(())
    }

    pub fn update_window(
        &self,
        loop_key: &str,
        new_start_s: f64,
        new_end_s: f64,
        max_song_dur_s: f64,
    ) -> Result<bool, String> {
        if !new_start_s.is_finite() || !new_end_s.is_finite() || !max_song_dur_s.is_finite() {
            return Err("loop window bounds must be finite".to_string());
        }
        let mut inner = self.inner.lock().unwrap();
        let Some(idx) = inner.loops.iter().position(|l| l.key == loop_key) else {
            return Err(format!("unknown recording loop: {}", loop_key));
        };
        let s = new_start_s.max(0.0);
        let e = if max_song_dur_s > 0.0 {
            new_end_s.min(max_song_dur_s).max(s + 1.0)
        } else {
            new_end_s.max(s + 1.0)
        };
        let d = (e - s).max(1.0);
        let lp = &inner.loops[idx];
        let same = lp.song_start_s.map(|x| (x - s).abs() < 0.005).unwrap_or(false)
            && (lp.duration_s - d).abs() < 0.005;
        if same {
            return Ok(false);
        }
        let prev_loops = inner.loops.clone();
        let lp = &mut inner.loops[idx];
        lp.song_start_s = Some(r3(s));
        lp.duration_s = r3(d);
        lp.recording_start_s = r3(lp.recording_start_s.clamp(0.0, (d - 0.5).max(0.0)));
        Self::commit_loops_locked(&mut inner, prev_loops, &[loop_key.to_string()])?;
        Ok(true)
    }

    pub fn set_recording_start(
        &self,
        loop_key: &str,
        recording_start_s: f64,
    ) -> Result<RecordingLoop, String> {
        if !recording_start_s.is_finite() {
            return Err("recording_start_s must be finite".to_string());
        }
        let mut inner = self.inner.lock().unwrap();
        let Some(idx) = inner.loops.iter().position(|l| l.key == loop_key) else {
            return Err(format!("unknown recording loop: {}", loop_key));
        };
        let prev_loops = inner.loops.clone();
        let max_entry = (inner.loops[idx].duration_s - 0.5).max(0.0);
        inner.loops[idx].recording_start_s = r3(recording_start_s.clamp(0.0, max_entry));
        Self::commit_loops_locked(&mut inner, prev_loops, &[loop_key.to_string()])?;
        Ok(inner.loops[idx].clone())
    }

    pub fn set_bpm(&self, loop_key: &str, bpm: f64) -> Result<RecordingLoop, String> {
        if !bpm.is_finite() {
            return Err("bpm must be finite".to_string());
        }
        let mut inner = self.inner.lock().unwrap();
        let Some(idx) = inner.loops.iter().position(|l| l.key == loop_key) else {
            return Err(format!("unknown recording loop: {}", loop_key));
        };
        let prev_loops = inner.loops.clone();
        inner.loops[idx].bpm = r1(bpm.clamp(50.0, 220.0));
        Self::commit_loops_locked(&mut inner, prev_loops, &[loop_key.to_string()])?;
        Ok(inner.loops[idx].clone())
    }

    pub fn reset_defaults(&self, loop_key: &str) -> Result<RecordingLoop, String> {
        let mut inner = self.inner.lock().unwrap();
        let Some(idx) = inner.loops.iter().position(|l| l.key == loop_key) else {
            return Err(format!("unknown recording loop: {}", loop_key));
        };
        let prev_loops = inner.loops.clone();
        let lp = &mut inner.loops[idx];
        lp.recording_start_s = r3(lp
            .default_recording_start_s
            .clamp(0.0, (lp.duration_s - 0.5).max(0.0)));
        lp.bpm = r1(lp.default_bpm);
        Self::commit_loops_locked(&mut inner, prev_loops, &[loop_key.to_string()])?;
        Ok(inner.loops[idx].clone())
    }

    pub fn add_loop(
        &self,
        start_s: f64,
        song_dur_s: f64,
        tab_slots: &[PlaybackSlot],
    ) -> Result<RecordingLoop, String> {
        if !start_s.is_finite() || !song_dur_s.is_finite() {
            return Err("loop bounds must be finite".to_string());
        }
        let mut inner = self.inner.lock().unwrap();
        if inner.loops.len() >= (MAX_SCENES as usize) {
            return Err("maximum of 16 recording loops reached".to_string());
        }
        let Some(next_num) = next_available_loop_num(&inner.loops, MAX_SCENES) else {
            return Err("maximum of 16 recording loops reached".to_string());
        };
        let start = start_s.max(0.0);
        let dur = if song_dur_s > 0.0 {
            song_dur_s
        } else {
            start + 20.0
        };
        let end = snap_end_to_bar_end(tab_slots, start, start + 20.0, dur);
        let bpm = r1(estimate_bpm_from_tab_slots(tab_slots, start).unwrap_or(110.0));
        let entry = r3((2.0f64).min((end - start) * 0.25));
        let key = loop_key_for_num(next_num);
        let new_loop = RecordingLoop {
            key: key.clone(),
            num: next_num,
            target_scene: next_num,
            name: format!("Scene {}", next_num),
            backing_wav: None,
            song_start_s: Some(r3(start)),
            duration_s: r3((end - start).max(2.0)),
            recording_start_s: entry,
            bpm,
            default_recording_start_s: entry,
            default_bpm: bpm,
            count_in_beats: 4,
            persisted: false,
        };
        let prev_loops = inner.loops.clone();
        inner.loops.push(new_loop);
        inner.loops.sort_by_key(|l| l.num);
        Self::commit_loops_locked(&mut inner, prev_loops, &[key.clone()])?;
        Ok(inner
            .loops
            .iter()
            .find(|l| l.key == key)
            .cloned()
            .expect("added loop must exist"))
    }

    pub fn group_loops(&self, dragged_idx: usize, target_idx: usize) -> Result<bool, String> {
        let mut inner = self.inner.lock().unwrap();
        if dragged_idx >= inner.loops.len()
            || target_idx >= inner.loops.len()
            || dragged_idx == target_idx
        {
            return Ok(false);
        }
        let new_target = inner.loops[target_idx].target_scene.clamp(1, MAX_SCENES);
        if inner.loops[dragged_idx].target_scene == new_target {
            return Ok(false);
        }
        let prev_loops = inner.loops.clone();
        inner.loops[dragged_idx].target_scene = new_target;
        let key = inner.loops[dragged_idx].key.clone();
        Self::commit_loops_locked(&mut inner, prev_loops, &[key])?;
        Ok(true)
    }

    pub fn ungroup_loop(&self, idx: usize, max_scenes: i32) -> Result<bool, String> {
        let mut inner = self.inner.lock().unwrap();
        if idx >= inner.loops.len() || !loop_is_grouped(&inner.loops, idx) {
            return Ok(false);
        }
        let cap = max_scenes.clamp(1, MAX_SCENES);
        let used_by_others = |sc: i32| {
            inner
                .loops
                .iter()
                .enumerate()
                .any(|(i, l)| i != idx && l.target_scene == sc)
        };
        let pref = inner.loops[idx].num;
        let new_target = if (1..=cap).contains(&pref) && !used_by_others(pref) {
            pref
        } else if let Some(free_in_cap) = (1..=cap).find(|&sc| !used_by_others(sc)) {
            free_in_cap
        } else if let Some(free_any) = (1..=MAX_SCENES).find(|&sc| !used_by_others(sc)) {
            free_any
        } else {
            return Ok(false);
        };
        let prev_loops = inner.loops.clone();
        inner.loops[idx].target_scene = new_target;
        let key = inner.loops[idx].key.clone();
        Self::commit_loops_locked(&mut inner, prev_loops, &[key])?;
        Ok(true)
    }

    pub fn ensure_persisted(&self) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let needs_metro = inner.loops.iter().any(|l| !l.persisted) || !inner.metro_path.exists();
        if needs_metro {
            let prev_loops = inner.loops.clone();
            let all_keys: Vec<String> = inner.loops.iter().map(|l| l.key.clone()).collect();
            Self::commit_loops_locked(&mut inner, prev_loops, &all_keys)?;
            return Ok(());
        }
        if inner.manifest_dirty && inner.manifest_path.exists() {
            atomic_write_json(&inner.manifest_path, &inner.manifest_data)
                .map_err(|e| format!("write {}: {}", inner.manifest_path.display(), e))?;
            inner.manifest_dirty = false;
        }
        Ok(())
    }

    fn save_manifest_locked(inner: &mut RecordingSessionInner) -> Result<(), String> {
        fs::create_dir_all(&inner.takes_root)
            .map_err(|e| format!("mkdir {}: {}", inner.takes_root.display(), e))?;
        atomic_write_json(&inner.manifest_path, &inner.manifest_data)
            .map_err(|e| format!("write {}: {}", inner.manifest_path.display(), e))?;
        inner.manifest_dirty = false;
        Ok(())
    }

    fn refresh_entry_skipped_and_groups(data: &mut Value, loop_key: &str) {
        if let Some(eo) = data
            .get_mut("scenes")
            .and_then(|s| s.get_mut(loop_key))
            .and_then(|v| v.as_object_mut())
        {
            let empty = eo
                .get("takes")
                .and_then(|v| v.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(true);
            eo.insert("skipped".to_string(), json!(empty));
        }
        Self::rebuild_groups_in_manifest(data);
    }

    fn copy_atomic(src: &Path, dst: &Path) -> Result<(), String> {
        let tmp = dst.with_file_name(format!(
            "{}.tmp",
            dst.file_name().unwrap().to_string_lossy()
        ));
        fs::copy(src, &tmp)
            .map_err(|e| format!("copy {} -> {}: {}", src.display(), tmp.display(), e))?;
        fs::rename(&tmp, dst).map_err(|e| format!("rename {}: {}", dst.display(), e))
    }

    #[allow(dead_code)]
    pub fn target_scene_groups(&self) -> BTreeMap<i32, TargetSceneLoopGroup> {
        let inner = self.inner.lock().unwrap();
        let mut out = BTreeMap::new();
        let Some(ts_map) = inner
            .manifest_data
            .get("target_scenes")
            .and_then(|v| v.as_object())
        else {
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
            let loop_keys = go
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
                            Some(GroupedLoopMainTake {
                                loop_key: o.get("slot")?.as_str()?.to_string(),
                                main_take: o.get("main_take")?.as_str()?.to_string(),
                                main_f32: o
                                    .get("main_f32")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                main_wav: o
                                    .get("main_wav")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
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
                TargetSceneLoopGroup {
                    target_scene,
                    loop_keys,
                    main_takes,
                    skipped,
                },
            );
        }
        out
    }

    pub fn loop_takes(&self, loop_key: &str) -> LoopTakesSummary {
        let inner = self.inner.lock().unwrap();
        let Some(eo) = inner
            .manifest_data
            .get("scenes")
            .and_then(|s| s.get(loop_key))
            .and_then(|v| v.as_object())
        else {
            return LoopTakesSummary::default();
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
                            f32_path: o
                                .get("f32")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            wav_path: o
                                .get("wav")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            complete: o.get("complete").and_then(|v| v.as_bool()).unwrap_or(true),
                            backing_offset_s: o
                                .get("backing_offset_s")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0),
                            created_at: o
                                .get("created_at")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            duration: o.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            peak_dbfs: o
                                .get("peak_dbfs")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(-99.0),
                            act_rms_dbfs: o
                                .get("act_rms_dbfs")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(-99.0),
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
        LoopTakesSummary {
            num,
            target_scene,
            name: eo
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            backing_wav: eo
                .get("backing_wav")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            backing_duration: eo
                .get("backing_duration")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
            recording_start_s: eo.get("entry_s").and_then(|v| v.as_f64()).unwrap_or(0.0),
            bpm: eo.get("bpm").and_then(|v| v.as_f64()).unwrap_or(110.0),
            takes,
            skipped,
            main_take: eo
                .get("main_take")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            main_f32: eo
                .get("main_f32")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            main_wav: eo
                .get("main_wav")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            main_backing_offset_s: eo
                .get("main_backing_offset_s")
                .and_then(|v| v.as_f64()),
        }
    }

    pub fn add_take(
        &self,
        loop_key: &str,
        mono: &[f32],
        backing_offset_s: f64,
    ) -> Result<TakeRecord, String> {
        let mut inner = self.inner.lock().unwrap();
        let next_num = {
            let mut max_n = 0i32;
            if let Some(arr) = inner
                .manifest_data
                .get("scenes")
                .and_then(|s| s.get(loop_key))
                .and_then(|v| v.get("takes"))
                .and_then(|v| v.as_array())
            {
                for t in arr {
                    if let Some(id) = t.get("id").and_then(|v| v.as_str()) {
                        if let Some(n) = id.strip_prefix("take_").and_then(|s| s.parse::<i32>().ok())
                        {
                            max_n = max_n.max(n);
                        }
                    }
                }
            }
            max_n + 1
        };

        let take_id = format!("take_{:03}", next_num);
        let scene_dir = inner.takes_root.join(loop_key);
        fs::create_dir_all(&scene_dir)
            .map_err(|e| format!("mkdir {}: {}", scene_dir.display(), e))?;
        let f32_path = scene_dir.join(format!("{}.f32", take_id));
        let wav_path = scene_dir.join(format!("{}.wav", take_id));
        let stats = save_mono_f32_and_wav(&f32_path, &wav_path, mono)?;
        let offset_r3 = r3(backing_offset_s);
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

        let prev_manifest = inner.manifest_data.clone();
        {
            let sc_map = inner
                .manifest_data
                .as_object_mut()
                .unwrap()
                .entry("scenes")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .unwrap();
            let entry = sc_map
                .entry(loop_key.to_string())
                .or_insert_with(|| json!({}));
            let takes = entry
                .as_object_mut()
                .unwrap()
                .entry("takes")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap();
            takes.push(val);
        }
        if let Err(e) = Self::set_main_locked(&mut inner, loop_key, &take_id) {
            inner.manifest_data = prev_manifest;
            let _ = fs::remove_file(&f32_path);
            let _ = fs::remove_file(&wav_path);
            return Err(e);
        }
        Ok(rec)
    }

    fn set_main_locked(
        inner: &mut RecordingSessionInner,
        loop_key: &str,
        take_id: &str,
    ) -> Result<(), String> {
        let (f32_src, wav_src, offset) = {
            let Some(arr) = inner
                .manifest_data
                .get("scenes")
                .and_then(|s| s.get(loop_key))
                .and_then(|v| v.get("takes"))
                .and_then(|v| v.as_array())
            else {
                return Err(format!("unknown recording loop: {}", loop_key));
            };
            let Some(m) = arr
                .iter()
                .find(|t| t.get("id").and_then(|v| v.as_str()) == Some(take_id))
            else {
                return Err(format!("take {} not found in {}", take_id, loop_key));
            };
            (
                m.get("f32")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                m.get("wav")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                m.get("backing_offset_s").and_then(|v| v.as_f64()),
            )
        };
        if f32_src.is_empty() || !Path::new(&f32_src).is_file() {
            return Err(format!("Take file missing: {}", f32_src));
        }
        let scene_dir = inner.takes_root.join(loop_key);
        fs::create_dir_all(&scene_dir)
            .map_err(|e| format!("mkdir {}: {}", scene_dir.display(), e))?;
        let main_f32 = scene_dir.join("main.f32");
        let main_wav = scene_dir.join("main.wav");
        Self::copy_atomic(Path::new(&f32_src), &main_f32)?;
        if !wav_src.is_empty() && Path::new(&wav_src).is_file() {
            Self::copy_atomic(Path::new(&wav_src), &main_wav)?;
        }
        let prev_manifest = inner.manifest_data.clone();
        {
            let eo = inner
                .manifest_data
                .as_object_mut()
                .unwrap()
                .entry("scenes")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .unwrap()
                .entry(loop_key.to_string())
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .unwrap();
            let entry_fb = eo.get("entry_s").and_then(|v| v.as_f64()).unwrap_or(0.0);
            eo.insert("main_take".to_string(), json!(take_id));
            eo.insert("main_f32".to_string(), json!(main_f32.to_string_lossy()));
            eo.insert("main_wav".to_string(), json!(main_wav.to_string_lossy()));
            eo.insert(
                "main_backing_offset_s".to_string(),
                json!(offset.unwrap_or(entry_fb)),
            );
            Self::refresh_entry_skipped_and_groups(&mut inner.manifest_data, loop_key);
        }
        if let Err(e) = Self::save_manifest_locked(inner) {
            inner.manifest_data = prev_manifest;
            return Err(e);
        }
        Ok(())
    }

    pub fn set_main_take(&self, loop_key: &str, take_id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        Self::set_main_locked(&mut inner, loop_key, take_id)
    }

    pub fn delete_take(&self, loop_key: &str, take_id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let prev_manifest = inner.manifest_data.clone();
        let (f32_p, wav_p, was_main, fallback_id, found) = {
            let Some(eo) = inner
                .manifest_data
                .as_object_mut()
                .unwrap()
                .get_mut("scenes")
                .and_then(|s| s.get_mut(loop_key))
                .and_then(|v| v.as_object_mut())
            else {
                return Ok(());
            };
            let mut f32_p = String::new();
            let mut wav_p = String::new();
            let mut found = false;
            let mut remaining = Vec::new();
            if let Some(arr) = eo.get("takes").and_then(|v| v.as_array()) {
                for t in arr {
                    if t.get("id").and_then(|v| v.as_str()) == Some(take_id) {
                        found = true;
                        f32_p = t
                            .get("f32")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        wav_p = t
                            .get("wav")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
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
            (f32_p, wav_p, was_main, fb, found)
        };
        if !found {
            inner.manifest_data = prev_manifest;
            return Ok(());
        }

        if was_main {
            if let Some(fb_id) = fallback_id {
                if let Err(e) = Self::set_main_locked(&mut inner, loop_key, &fb_id) {
                    inner.manifest_data = prev_manifest;
                    return Err(e);
                }
            } else {
                if let Some(eo) = inner
                    .manifest_data
                    .as_object_mut()
                    .unwrap()
                    .get_mut("scenes")
                    .and_then(|s| s.get_mut(loop_key))
                    .and_then(|v| v.as_object_mut())
                {
                    eo.insert("main_take".to_string(), Value::Null);
                    eo.insert("main_f32".to_string(), Value::Null);
                    eo.insert("main_wav".to_string(), Value::Null);
                    eo.insert("main_backing_offset_s".to_string(), Value::Null);
                }
                Self::refresh_entry_skipped_and_groups(&mut inner.manifest_data, loop_key);
                if let Err(e) = Self::save_manifest_locked(&mut inner) {
                    inner.manifest_data = prev_manifest;
                    return Err(e);
                }
                let scene_dir = inner.takes_root.join(loop_key);
                let _ = fs::remove_file(scene_dir.join("main.f32"));
                let _ = fs::remove_file(scene_dir.join("main.wav"));
            }
        } else {
            Self::refresh_entry_skipped_and_groups(&mut inner.manifest_data, loop_key);
            if let Err(e) = Self::save_manifest_locked(&mut inner) {
                inner.manifest_data = prev_manifest;
                return Err(e);
            }
        }

        if !f32_p.is_empty() {
            let _ = fs::remove_file(&f32_p);
        }
        if !wav_p.is_empty() {
            let _ = fs::remove_file(&wav_p);
        }
        Ok(())
    }

    pub fn fallback_bpm(&self) -> Option<f64> {
        let inner = self.inner.lock().unwrap();
        inner
            .loops
            .iter()
            .filter(|l| l.bpm.is_finite() && (40.0..=240.0).contains(&l.bpm))
            .min_by_key(|l| l.num)
            .map(|l| l.bpm)
    }
}

/// Play-mode fallback BPM lookup.
/// Returns the lowest-numbered valid loop's BPM from `session` only when its
/// Song slug matches `slug`; otherwise reads the lowest-numbered valid loop
/// from `<song_dir>/metronome.json`.
pub fn resolve_fallback_bpm(
    session: Option<&RecordingSession>,
    slug: &str,
    song_dir: &Path,
) -> Option<f64> {
    if let Some(sess) = session {
        if sess.slug() == slug {
            return sess.fallback_bpm();
        }
    }
    let metro_path = song_dir.join("metronome.json");
    let val = read_json_object_optional(&metro_path).ok().flatten()?;
    let obj = val.as_object()?;
    let mut entries: Vec<(i32, &str, &Value)> = obj
        .iter()
        .filter_map(|(k, v)| Some((parse_loop_num(k)?, k.as_str(), v)))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    for (_, _, v) in entries {
        if let Some(bpm) = v.get("bpm").and_then(|x| x.as_f64()) {
            if bpm.is_finite() && (40.0..=240.0).contains(&bpm) {
                return Some(bpm);
            }
        }
    }
    None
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

    fn mk_marker(time: f64, scene: i32, label: &str) -> crate::song_catalog::Marker {
        crate::song_catalog::Marker {
            time,
            scene,
            label: label.to_string(),
        }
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
            tab_slots: Vec::new(),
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
            tab_slots: Vec::new(),
            loop_range: None,
            max_scenes: Some(8),
            explicit_dir: Some(dir.clone()),
        })
        .expect("capped open should succeed");
        assert_eq!(capped.loops().len(), 8);
        assert_eq!(next_available_loop_num(&capped.loops(), MAX_SCENES), Some(9));

        // loop_range fallback when markers empty
        let ranged = RecordingSession::open(RecordingSeedInput {
            slug: "test-range".to_string(),
            duration_s: 120.0,
            markers: Vec::new(),
            tab_slots: Vec::new(),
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
            tab_slots: Vec::new(),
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

        let _ = fs::remove_dir_all(&wav_dir);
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
            tab_slots: Vec::new(),
            loop_range: None,
            max_scenes: Some(4),
            explicit_dir: Some(dir.clone()),
        };

        // Corrupt metronome.json syntax
        let bad_metro = "{ not valid json";
        fs::write(&metro, bad_metro).unwrap();
        let err = RecordingSession::open(seed()).err().expect("corrupt metronome.json must fail");
        assert!(err.contains("metronome.json"), "unexpected err: {err}");
        assert_eq!(fs::read_to_string(&metro).unwrap(), bad_metro);

        // Non-object metronome.json
        fs::write(&metro, "[1, 2, 3]").unwrap();
        assert!(RecordingSession::open(seed()).is_err());
        assert_eq!(fs::read_to_string(&metro).unwrap(), "[1, 2, 3]");

        // Valid metronome.json + corrupt takes/manifest.json syntax
        fs::write(&metro, r#"{"scene_01":{"name":"Intro","entry_s":1.0,"bpm":120.0,"duration_s":10.0}}"#).unwrap();
        let bad_manifest = "{\"scenes\": [";
        fs::write(&manifest, bad_manifest).unwrap();
        let err = RecordingSession::open(seed()).err().expect("corrupt manifest.json must fail");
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

    fn seed_four_markers(dir: &Path) -> RecordingSeedInput {
        RecordingSeedInput {
            slug: "siblings".to_string(),
            duration_s: 200.0,
            markers: (1..=4)
                .map(|sc| mk_marker((sc as f64) * 15.0, sc, &format!("Part {}", sc)))
                .collect(),
            tab_slots: Vec::new(),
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
            assert!(!dir.join("takes/manifest.json").exists(), "must not create manifest.json");
            let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
            let loops = reopened.loops();
            assert_eq!(loops.len(), 4);
            assert!(loops.iter().all(|l| l.persisted));
            assert_eq!(loops[1].song_start_s, Some(25.0));
            assert_eq!(loops[1].duration_s, 20.0);
            // Clamping window within song duration and entry within duration - 0.5
            assert!(reopened.update_window("scene_02", 25.0, 25.2, 200.0).unwrap());
            let l2 = reopened.get_loop("scene_02").unwrap();
            assert_eq!(l2.duration_s, 1.0);
            assert!(l2.recording_start_s <= 0.5 + 1e-6);
            assert!(!reopened.update_window("scene_02", 25.0, 26.0, 200.0).unwrap(), "same window is no-op");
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
            assert_eq!(reopened.get_loop("scene_01").unwrap().recording_start_s, clamped.recording_start_s);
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
            assert_eq!(hi.bpm, 220.0);
            let lo = sess.set_bpm("scene_03", 10.0).unwrap();
            assert_eq!(lo.bpm, 50.0);
            let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
            assert_eq!(reopened.loops().len(), 4);
            assert!(reopened.loops().iter().all(|l| l.persisted));
            assert_eq!(reopened.get_loop("scene_03").unwrap().bpm, 50.0);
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
            let added = sess.add_loop(80.0, 200.0, &[]).unwrap();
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
            fs::write(dir.join("metronome.json"), serde_json::to_string_pretty(&raw).unwrap()).unwrap();
            let sess = RecordingSession::open(seed_four_markers(&dir)).unwrap();
            let _ = sess.set_bpm("scene_01", 125.0).unwrap();
            let disk: Value = serde_json::from_str(&fs::read_to_string(dir.join("metronome.json")).unwrap()).unwrap();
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
            assert_eq!(sess.loops(), orig_loops, "set_bpm must roll back memory on primary failure");

            assert!(sess.set_recording_start("scene_01", 4.0).is_err());
            assert_eq!(sess.loops(), orig_loops);

            assert!(sess.update_window("scene_01", 5.0, 25.0, 200.0).is_err());
            assert_eq!(sess.loops(), orig_loops);

            assert!(sess.reset_defaults("scene_01").is_err());
            assert_eq!(sess.loops(), orig_loops);

            assert!(sess.add_loop(100.0, 200.0, &[]).is_err());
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

            let err = sess.set_bpm("scene_01", 142.0).err().expect("mirror failure must return Err");
            assert!(err.contains("manifest.json"), "unexpected err: {err}");

            // Primary metronome.json and in-memory loop state stay committed (with siblings bootstrapped)
            let metro_disk: Value = serde_json::from_str(&fs::read_to_string(dir.join("metronome.json")).unwrap()).unwrap();
            assert_eq!(metro_disk["scene_01"]["bpm"], 142.0);
            assert!(metro_disk.get("scene_02").is_some());
            assert!(metro_disk.get("scene_03").is_some());
            assert!(metro_disk.get("scene_04").is_some());
            assert_eq!(sess.get_loop("scene_01").unwrap().bpm, 142.0);
            assert!(sess.loops().iter().all(|l| l.persisted));

            // Restore writable stale manifest.json and verify ensure_persisted() auto-heals it
            fs::remove_dir(&manifest_path).unwrap();
            fs::write(&manifest_path, stale_manifest).unwrap();
            sess.ensure_persisted().expect("auto-heal ensure_persisted should succeed");
            let healed: Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
            assert_eq!(healed["scenes"]["scene_01"]["bpm"], 142.0);

            // Also verify reopen auto-heals from committed metronome.json when manifest.json is stale
            fs::write(&manifest_path, stale_manifest).unwrap();
            let reopened = RecordingSession::open(seed_four_markers(&dir)).unwrap();
            assert_eq!(reopened.get_loop("scene_01").unwrap().bpm, 142.0);
            reopened.ensure_persisted().unwrap();
            let healed2: Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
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

        let t1 = sess.add_take("scene_02", &vec![0.1f32; 4800], 1.25).unwrap();
        let t2 = sess.add_take("scene_02", &vec![0.2f32; 4800], 2.50).unwrap();
        let t4 = sess.add_take("scene_04", &vec![0.3f32; 4800], 0.75).unwrap();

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
        assert!(disk["scenes"]["scene_02"]["main_f32"].as_str().unwrap().ends_with("scene_02/main.f32"));
        assert!(disk["scenes"]["scene_02"]["main_wav"].as_str().unwrap().ends_with("scene_02/main.wav"));
        assert_eq!(disk["target_scenes"]["2"]["slots"], json!(["scene_02", "scene_04"]));
        assert_eq!(disk["target_scenes"]["2"]["main_takes"][0]["slot"], "scene_02");
        assert_eq!(disk["target_scenes"]["2"]["main_takes"][1]["slot"], "scene_04");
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
        let disk_after: Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(disk_after["scenes"]["scene_02"]["main_take"], Value::Null);
        assert_eq!(disk_after["scenes"]["scene_02"]["main_f32"], Value::Null);
        assert_eq!(disk_after["scenes"]["scene_02"]["main_wav"], Value::Null);
        assert_eq!(disk_after["scenes"]["scene_02"]["main_backing_offset_s"], Value::Null);
        assert_eq!(disk_after["scenes"]["scene_02"]["skipped"], true);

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
        let pruned_disk: Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(pruned_disk["scenes"]["scene_04"]["main_backing_offset_s"], Value::Null);
        assert_eq!(pruned_disk["scenes"]["scene_04"]["skipped"], true);

        // Manifest write failure during delete_take rolls back in-memory state and preserves take file
        let t5 = reopened.add_take("scene_01", &vec![0.1f32; 4800], 0.5).unwrap();
        fs::remove_file(&manifest_path).unwrap();
        fs::create_dir(&manifest_path).unwrap();
        assert!(reopened.delete_take("scene_01", &t5.id).is_err());
        assert_eq!(reopened.loop_takes("scene_01").takes.len(), 1);
        assert!(Path::new(&t5.f32_path).is_file(), "take file must not be deleted if manifest save failed");
        assert!(reopened.set_main_take("scene_01", &t5.id).is_err());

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
            tab_slots: Vec::new(),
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
        fs::write(dir_b.join("metronome.json"), serde_json::to_string_pretty(&b_json).unwrap()).unwrap();
        assert_eq!(
            resolve_fallback_bpm(Some(&sess_a), "song-b", &dir_b),
            Some(124.5),
            "must ignore stale song-a session and skip invalid scene_02, picking numeric lowest valid scene_03"
        );
        assert_eq!(
            resolve_fallback_bpm(None, "song-b", &dir_b),
            Some(124.5)
        );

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
}
