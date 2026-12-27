use crate::gp_parser::PlaybackSlot;
use crate::rec_audio::{detect_entry_and_bpm, load_wav_stereo_f32, probe_wav_duration, save_mono_f32_and_wav};
use crate::song_store::SongInfo;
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
    pub name: String,
    pub backing_wav: String,
    pub backing_duration: f64,
    pub entry_s: f64,
    pub bpm: f64,
    pub takes: Vec<TakeRecord>,
    pub main_take: Option<String>,
    pub main_f32: Option<String>,
    pub main_wav: Option<String>,
    pub main_backing_offset_s: Option<f64>,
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

pub fn load_or_seed_slots(
    explicit_dir: Option<&Path>,
    song: &SongInfo,
    inst: &str,
    tab_slots: &[PlaybackSlot],
    loop_range: Option<(f64, f64)>,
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
            slots.push(RecordingSlot {
                key,
                num,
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
    let markers = song.timelines.get(inst);
    let mut seeded = Vec::new();
    let mut seen_scenes = [false; 5];
    for mk in markers {
        if (1..=4).contains(&mk.scene) && !seen_scenes[mk.scene as usize] {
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

pub fn save_metronome_slot(song_dir: &Path, slot: &RecordingSlot) -> Result<(), String> {
    fs::create_dir_all(song_dir).map_err(|e| format!("mkdir {}: {}", song_dir.display(), e))?;
    let metro_path = song_dir.join("metronome.json");
    let mut raw: Value = fs::read_to_string(&metro_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|v: &Value| v.is_object())
        .unwrap_or_else(|| json!({}));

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
    obj.insert("entry_s".to_string(), json!(r3(slot.entry_s)));
    obj.insert("bpm".to_string(), json!(r1(slot.bpm)));
    obj.insert("default_entry_s".to_string(), json!(r3(slot.default_entry_s)));
    obj.insert("default_bpm".to_string(), json!(r1(slot.default_bpm)));
    obj.insert("count_in_beats".to_string(), json!(slot.count_in_beats));
    if let Some(ss) = slot.song_start_s {
        obj.insert("song_start_s".to_string(), json!(r3(ss)));
    }
    obj.insert("duration_s".to_string(), json!(r3(slot.duration_s)));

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
        eo.insert("takes".to_string(), Value::Array(takes));
        let cur_main = eo.get("main_take").and_then(|v| v.as_str()).unwrap_or("");
        if !valid_ids.iter().any(|id| id == cur_main) {
            eo.insert("main_take".to_string(), Value::Null);
            eo.insert("main_f32".to_string(), Value::Null);
            eo.insert("main_wav".to_string(), Value::Null);
        }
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
        if persist_if_exists && inner.manifest_path.exists() {
            let _ = Self::save_locked(&inner);
        }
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
        let takes = eo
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

        SlotManifestEntry {
            num: eo.get("num").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
            name: eo.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            backing_wav: eo.get("backing_wav").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            backing_duration: eo.get("backing_duration").and_then(|v| v.as_f64()).unwrap_or(0.0),
            entry_s: eo.get("entry_s").and_then(|v| v.as_f64()).unwrap_or(0.0),
            bpm: eo.get("bpm").and_then(|v| v.as_f64()).unwrap_or(110.0),
            takes,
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
        Self::save_locked(&inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song_store::{LinkedPresets, Timelines};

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
                    crate::song_store::Marker { time: 5.0, scene: 1, label: "Intro".to_string() },
                    crate::song_store::Marker { time: 40.0, scene: 2, label: "Verse".to_string() },
                ],
                guitar: vec![],
            },
            default_inst: "bass".to_string(),
            linked: LinkedPresets::default(),
            preset_sets: Vec::new(),
            loops: Vec::new(),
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
}
