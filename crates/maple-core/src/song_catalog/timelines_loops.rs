use super::types::{
    ALL_TRACK_MODES, AUDIO_MIX_EXT_PRIORITY, LoopCoord, MIX_INST_KEYS, Marker, MasteryState,
    SavedLoop, SongEntry, TIMELINE_INST_KEYS, Timelines, TimelinesEntry, clamp_clean_speed_pct,
};
use super::{SongCatalog, find_song_entry, find_song_entry_mut};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

impl SongCatalog {
    pub fn song_loops(&self, slug: &str) -> Vec<SavedLoop> {
        self.with_catalog(|catalog| {
            find_song_entry(catalog, slug)
                .ok()
                .map(parse_song_loops)
                .unwrap_or_default()
        })
    }

    #[cfg(test)]
    pub fn song_timelines(&self, slug: &str) -> Option<Timelines> {
        self.with_catalog(|catalog| {
            find_song_entry(catalog, slug)
                .ok()
                .map(parse_song_timelines)
        })
    }

    #[allow(dead_code)]
    pub fn cycle_loop_mastery(&self, slug: &str, loop_id: &str) -> Result<MasteryState, String> {
        self.mutate_locked(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut loops = parse_song_loops(entry);
            let Some(slot) = loops.iter_mut().find(|l| l.id == loop_id) else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Loop '{loop_id}' not found on song '{slug}'."),
                ));
            };
            let next = slot.mastery.cycle_next();
            slot.mastery = next;
            entry.loops = Some(serialize_loops(&loops));
            Ok((next, true))
        })
        .map_err(|e| e.to_string())
    }

    pub fn save_song_timeline(
        &mut self,
        slug: &str,
        instrument: &str,
        markers: &[Marker],
    ) -> io::Result<Vec<Marker>> {
        let sorted = sort_markers(markers);
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            write_timeline_into_song_entry(entry, instrument, &sorted);
            Ok((sorted, true))
        })
    }

    pub fn add_song_loop(
        &mut self,
        slug: &str,
        mut loop_item: SavedLoop,
    ) -> io::Result<Vec<SavedLoop>> {
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut loops = parse_song_loops(entry);
            if loop_item.id.trim().is_empty() || loops.iter().any(|l| l.id == loop_item.id) {
                loop_item.id = generate_loop_id(&loops);
            }
            loops.push(loop_item);
            entry.loops = Some(serialize_loops(&loops));
            Ok((loops, true))
        })
    }

    pub fn update_song_loop(
        &mut self,
        slug: &str,
        updated: SavedLoop,
    ) -> io::Result<Vec<SavedLoop>> {
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut loops = parse_song_loops(entry);
            let Some(slot) = loops.iter_mut().find(|l| l.id == updated.id) else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Loop '{}' not found on song '{slug}'.", updated.id),
                ));
            };
            *slot = updated;
            entry.loops = Some(serialize_loops(&loops));
            Ok((loops, true))
        })
    }

    pub fn delete_song_loop(&mut self, slug: &str, loop_id: &str) -> io::Result<Vec<SavedLoop>> {
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut loops = parse_song_loops(entry);
            let before = loops.len();
            loops.retain(|l| l.id != loop_id);
            let dirty = loops.len() != before;
            if dirty {
                entry.loops = Some(serialize_loops(&loops));
            }
            Ok((loops, dirty))
        })
    }

    pub fn song_track_paths(&self, slug: &str) -> BTreeMap<String, PathBuf> {
        self.with_catalog(|catalog| {
            let synth = SongEntry::synthetic(slug);
            let entry = find_song_entry(catalog, slug).unwrap_or(&synth);
            discover_song_tracks(&self.songs_dir, entry)
                .into_iter()
                .map(|(k, v)| (k, PathBuf::from(v)))
                .collect()
        })
    }

    /// Returns `true` when the Song's active `full` Audio Mix is a lossless `.flac` file.
    pub fn song_has_lossless_full(&self, slug: &str) -> bool {
        if slug.trim().is_empty() {
            return false;
        }
        self.song_track_paths(slug)
            .get("full")
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
    }
}

pub(super) fn write_timeline_into_song_entry(
    entry: &mut SongEntry,
    instrument: &str,
    sorted: &[Marker],
) {
    let inst = if TIMELINE_INST_KEYS.contains(&instrument) {
        instrument
    } else {
        "bass"
    };
    let payload = serialize_markers(sorted);
    let (mut bass, mut guitar, extra) = if let Some(tls) = entry.timelines.take() {
        (
            serialize_markers(&parse_markers(tls.bass.as_ref())),
            serialize_markers(&parse_markers(tls.guitar.as_ref())),
            tls.extra,
        )
    } else {
        (
            serialize_markers(&parse_markers(entry.timeline.as_ref())),
            Value::Array(Vec::new()),
            BTreeMap::new(),
        )
    };
    if inst == "guitar" {
        guitar = payload;
    } else {
        bass = payload;
    }
    entry.timelines = Some(TimelinesEntry {
        bass: Some(bass),
        guitar: Some(guitar),
        extra,
    });
    entry.timeline = None;
}

pub(super) fn sort_markers(markers: &[Marker]) -> Vec<Marker> {
    let mut sorted = markers.to_vec();
    sorted.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.scene.cmp(&b.scene)));
    sorted
}

pub fn markers_equal(a: &[Marker], b: &[Marker]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            (x.time - y.time).abs() < 1e-6 && x.scene == y.scene && x.label == y.label
        })
}

pub(super) fn parse_markers(raw: Option<&Value>) -> Vec<Marker> {
    let mut out = Vec::new();
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return out;
    };
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(time) = obj.get("time").and_then(|v| v.as_f64()) else {
            continue;
        };
        let Some(scene) = obj.get("scene").and_then(|v| v.as_i64()) else {
            continue;
        };
        let lbl = obj
            .get("label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Scene {}", scene));
        out.push(Marker {
            time,
            scene: scene as i32,
            label: lbl,
        });
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.scene.cmp(&b.scene)));
    out
}

pub(super) fn parse_song_timelines(entry: &SongEntry) -> Timelines {
    if let Some(tls) = entry.timelines.as_ref() {
        Timelines {
            bass: parse_markers(tls.bass.as_ref()),
            guitar: parse_markers(tls.guitar.as_ref()),
        }
    } else {
        Timelines {
            bass: parse_markers(entry.timeline.as_ref()),
            guitar: Vec::new(),
        }
    }
}

pub(super) fn discover_song_tracks(
    songs_dir: &Path,
    entry: &SongEntry,
) -> BTreeMap<String, String> {
    let mut tracks = BTreeMap::new();
    let slug = entry.slug.as_str();
    let raw_tracks = entry.tracks.as_ref();
    for &mode in ALL_TRACK_MODES {
        if let Some(rel) = raw_tracks
            .and_then(|m| m.get(mode))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            let cand = songs_dir.join(rel);
            if cand.is_file() {
                let abs = fs::canonicalize(&cand).unwrap_or(cand);
                tracks.insert(mode.to_string(), abs.to_string_lossy().to_string());
                continue;
            }
        }
        if !slug.is_empty() {
            for &ext in AUDIO_MIX_EXT_PRIORITY {
                let fb = songs_dir.join(slug).join(format!("{mode}.{ext}"));
                if fb.is_file() {
                    let abs = fs::canonicalize(&fb).unwrap_or(fb);
                    tracks.insert(mode.to_string(), abs.to_string_lossy().to_string());
                    break;
                }
            }
        }
    }
    if !tracks.contains_key("full") {
        tracks.clear();
    }
    tracks
}

pub fn instrument_has_mix(inst: &str, tracks: &BTreeMap<String, String>) -> bool {
    tracks.contains_key(inst) || tracks.contains_key(&format!("no_{}", inst))
}

pub fn pick_default_mix_instrument(preferred: &str, tracks: &BTreeMap<String, String>) -> String {
    if MIX_INST_KEYS.contains(&preferred) && instrument_has_mix(preferred, tracks) {
        return preferred.to_string();
    }
    for &inst in MIX_INST_KEYS {
        if instrument_has_mix(inst, tracks) {
            return inst.to_string();
        }
    }
    if MIX_INST_KEYS.contains(&preferred) {
        preferred.to_string()
    } else {
        "bass".to_string()
    }
}

pub(super) fn serialize_markers(markers: &[Marker]) -> Value {
    let sorted = sort_markers(markers);
    Value::Array(
        sorted
            .into_iter()
            .map(|m| {
                let t_val = if (m.time - m.time.round()).abs() < 1e-6 {
                    json!(m.time.round() as i64)
                } else {
                    json!((m.time * 100.0).round() / 100.0)
                };
                json!({
                    "time": t_val,
                    "scene": m.scene,
                    "label": if m.label.is_empty() { format!("Scene {}", m.scene) } else { m.label },
                })
            })
            .collect(),
    )
}

pub(super) fn parse_loop_coord(raw: Option<&Value>) -> Option<LoopCoord> {
    let obj = raw?.as_object()?;
    let bar = obj.get("bar")?.as_i64()? as i32;
    let pass = obj.get("pass").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
    let beat = obj.get("beat").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    if bar < 1 || pass < 1 || beat < 1 {
        return None;
    }
    Some(LoopCoord { bar, pass, beat })
}

pub(super) fn serialize_loop_coord(coord: Option<&LoopCoord>) -> Option<Value> {
    let c = coord?;
    Some(json!({
        "bar": c.bar,
        "pass": c.pass,
        "beat": c.beat,
    }))
}

pub fn generate_loop_id(existing: &[SavedLoop]) -> String {
    let used: HashSet<&str> = existing.iter().map(|l| l.id.as_str()).collect();
    let mut n = 1usize;
    loop {
        let cand = format!("loop-{}", n);
        if !used.contains(cand.as_str()) {
            return cand;
        }
        n += 1;
    }
}

pub(super) fn parse_song_loops(entry: &SongEntry) -> Vec<SavedLoop> {
    let Some(arr) = entry.loops.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(start_s) = obj.get("start_s").and_then(|v| v.as_f64()) else {
            continue;
        };
        let Some(end_s) = obj.get("end_s").and_then(|v| v.as_f64()) else {
            continue;
        };
        if !start_s.is_finite() || !end_s.is_finite() || end_s <= start_s {
            continue;
        }
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| generate_loop_id(&out));
        let label = obj
            .get("label")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Loop {}", out.len() + 1));
        let start_coord = parse_loop_coord(obj.get("start_coord"));
        let end_coord = parse_loop_coord(obj.get("end_coord"));
        let mastery = obj
            .get("mastery")
            .and_then(|v| v.as_str())
            .map(MasteryState::from_str_lossy)
            .unwrap_or_default();
        let best_clean_speed_pct = obj
            .get("best_clean_speed_pct")
            .and_then(|v| v.as_u64())
            .map(|p| clamp_clean_speed_pct(p.min(u16::MAX as u64) as u16));
        let practice_time_s = obj
            .get("practice_time_s")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let last_practiced_at = obj
            .get("last_practiced_at")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        out.push(SavedLoop {
            id,
            label,
            start_s: start_s.max(0.0),
            end_s: end_s.max(start_s.max(0.0) + 0.01),
            start_coord,
            end_coord,
            mastery,
            best_clean_speed_pct,
            practice_time_s,
            last_practiced_at,
        });
    }
    out
}

pub(super) fn serialize_loops(loops: &[SavedLoop]) -> Vec<Value> {
    let round_ms = |t: f64| (t.max(0.0) * 1000.0).round() / 1000.0;
    loops
        .iter()
        .map(|l| {
            let mut m = Map::new();
            m.insert("id".to_string(), json!(l.id));
            m.insert("label".to_string(), json!(l.label));
            m.insert("start_s".to_string(), json!(round_ms(l.start_s)));
            m.insert("end_s".to_string(), json!(round_ms(l.end_s)));
            if let Some(sc) = serialize_loop_coord(l.start_coord.as_ref()) {
                m.insert("start_coord".to_string(), sc);
            }
            if let Some(ec) = serialize_loop_coord(l.end_coord.as_ref()) {
                m.insert("end_coord".to_string(), ec);
            }
            if l.mastery != MasteryState::NotStarted {
                m.insert("mastery".to_string(), json!(l.mastery.as_str()));
            }
            if let Some(pct) = l.best_clean_speed_pct {
                m.insert(
                    "best_clean_speed_pct".to_string(),
                    json!(clamp_clean_speed_pct(pct)),
                );
            }
            if l.practice_time_s > 0 {
                m.insert("practice_time_s".to_string(), json!(l.practice_time_s));
            }
            if let Some(ref ts) = l.last_practiced_at
                && !ts.trim().is_empty()
            {
                m.insert("last_practiced_at".to_string(), json!(ts));
            }
            Value::Object(m)
        })
        .collect()
}
