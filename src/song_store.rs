use crate::util::{atomic_write_json, norm};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const MIX_INST_KEYS: &[&str] = &["bass", "guitar", "vocals", "drums"];
pub const ALL_TRACK_MODES: &[&str] = &[
    "full",
    "no_bass",
    "bass",
    "no_guitar",
    "guitar",
    "no_vocals",
    "vocals",
    "no_drums",
    "drums",
];
pub const TIMELINE_INST_KEYS: &[&str] = &["bass", "guitar"];

pub fn track_title(mode: &str) -> &'static str {
    match mode {
        "full" => "Full",
        "no_bass" => "No Bass",
        "bass" => "Bass",
        "no_guitar" => "No Guitar",
        "guitar" => "Guitar",
        "no_vocals" => "No Vocals",
        "vocals" => "Vocals",
        "no_drums" => "No Drums",
        "drums" => "Drums",
        _ => "Full",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub time: f64,
    pub scene: i32,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresetInfo {
    pub name: String,
    pub uuid: String,
    pub bank: String,
}

#[derive(Clone, Debug, Default)]
pub struct LinkedPresets {
    pub bass: Vec<PresetInfo>,
    pub guitar: Vec<PresetInfo>,
}

#[allow(dead_code)]
impl LinkedPresets {
    pub fn get(&self, inst: &str) -> &[PresetInfo] {
        if inst == "guitar" {
            &self.guitar
        } else {
            &self.bass
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Timelines {
    pub bass: Vec<Marker>,
    pub guitar: Vec<Marker>,
}

impl Timelines {
    pub fn get(&self, inst: &str) -> &[Marker] {
        if inst == "guitar" {
            &self.guitar
        } else {
            &self.bass
        }
    }
    pub fn set(&mut self, inst: &str, markers: Vec<Marker>) {
        if inst == "guitar" {
            self.guitar = markers;
        } else {
            self.bass = markers;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopCoord {
    pub bar: i32,
    pub pass: i32,
    pub beat: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedLoop {
    pub id: String,
    pub label: String,
    pub start_s: f64,
    pub end_s: f64,
    pub start_coord: Option<LoopCoord>,
    pub end_coord: Option<LoopCoord>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SongInfo {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub tracks: BTreeMap<String, String>,
    pub timelines: Timelines,
    pub default_inst: String,
    pub linked: LinkedPresets,
    pub loops: Vec<SavedLoop>,
}

#[derive(Clone, Debug)]
pub struct PlayableSong {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub linked: LinkedPresets,
}

pub fn infer_instrument_from_bank(bank_name: &str) -> &'static str {
    if bank_name.to_ascii_lowercase().contains("guitar") {
        "guitar"
    } else {
        "bass"
    }
}

pub fn ai_bank_instrument(bank_name: &str) -> Option<&'static str> {
    match bank_name.trim().to_ascii_lowercase().as_str() {
        "ai bass" => Some("bass"),
        "ai guitar" => Some("guitar"),
        _ => None,
    }
}

pub fn parse_markers(raw: Option<&Value>) -> Vec<Marker> {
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

pub fn parse_song_timelines(entry: &Value) -> Timelines {
    if let Some(tls) = entry.get("timelines").and_then(|v| v.as_object()) {
        Timelines {
            bass: parse_markers(tls.get("bass")),
            guitar: parse_markers(tls.get("guitar")),
        }
    } else {
        Timelines {
            bass: parse_markers(entry.get("timeline")),
            guitar: Vec::new(),
        }
    }
}

pub fn discover_song_tracks(songs_dir: &Path, entry: &Value) -> BTreeMap<String, String> {
    let mut tracks = BTreeMap::new();
    let slug = entry.get("slug").and_then(|v| v.as_str()).unwrap_or("");
    let raw_tracks = entry.get("tracks").and_then(|v| v.as_object());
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
            let fb = songs_dir.join(slug).join(format!("{}.flac", mode));
            if fb.is_file() {
                let abs = fs::canonicalize(&fb).unwrap_or(fb);
                tracks.insert(mode.to_string(), abs.to_string_lossy().to_string());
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

pub fn serialize_markers(markers: &[Marker]) -> Value {
    let mut sorted = markers.to_vec();
    sorted.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.scene.cmp(&b.scene)));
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

pub fn save_song_timeline_to_file(
    songs_file: &Path,
    slug: &str,
    markers: &[Marker],
    instrument: &str,
) -> std::io::Result<Vec<Marker>> {
    let inst = if TIMELINE_INST_KEYS.contains(&instrument) {
        instrument
    } else {
        "bass"
    };
    let mut sorted = markers.to_vec();
    sorted.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.scene.cmp(&b.scene)));
    let payload = serialize_markers(&sorted);
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let text = fs::read_to_string(&target)?;
    let mut raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if let Some(songs) = raw.get_mut("songs").and_then(|v| v.as_array_mut()) {
        for entry in songs.iter_mut() {
            if entry.get("slug").and_then(|v| v.as_str()) != Some(slug) {
                continue;
            }
            let obj = entry.as_object_mut().unwrap();
            let mut bass = if let Some(tls) = obj.get("timelines").and_then(|v| v.as_object()) {
                serialize_markers(&parse_markers(tls.get("bass")))
            } else {
                serialize_markers(&parse_markers(obj.get("timeline")))
            };
            let mut guitar = if let Some(tls) = obj.get("timelines").and_then(|v| v.as_object()) {
                serialize_markers(&parse_markers(tls.get("guitar")))
            } else {
                Value::Array(Vec::new())
            };
            if inst == "guitar" {
                guitar = payload.clone();
            } else {
                bass = payload.clone();
            }
            let mut tls_map = Map::new();
            tls_map.insert("bass".to_string(), bass);
            tls_map.insert("guitar".to_string(), guitar);
            obj.insert("timelines".to_string(), Value::Object(tls_map));
            obj.remove("timeline");
            break;
        }
    }
    atomic_write_json(&target, &raw)?;
    Ok(sorted)
}

fn parse_loop_coord(raw: Option<&Value>) -> Option<LoopCoord> {
    let obj = raw?.as_object()?;
    let bar = obj.get("bar")?.as_i64()? as i32;
    let pass = obj.get("pass").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
    let beat = obj.get("beat").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    if bar < 1 || pass < 1 || beat < 1 {
        return None;
    }
    Some(LoopCoord { bar, pass, beat })
}

fn serialize_loop_coord(coord: Option<&LoopCoord>) -> Option<Value> {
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

pub fn parse_song_loops(entry: &Value) -> Vec<SavedLoop> {
    let Some(arr) = entry.get("loops").and_then(|v| v.as_array()) else {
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
        out.push(SavedLoop {
            id,
            label,
            start_s: start_s.max(0.0),
            end_s: end_s.max(start_s.max(0.0) + 0.01),
            start_coord,
            end_coord,
        });
    }
    out
}

pub fn serialize_loops(loops: &[SavedLoop]) -> Value {
    let round_ms = |t: f64| (t.max(0.0) * 1000.0).round() / 1000.0;
    Value::Array(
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
                Value::Object(m)
            })
            .collect(),
    )
}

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

pub fn extract_preset_model_suffix(
    preset_name: &str,
    song_title: &str,
    match_prefixes: &[String],
) -> Option<String> {
    let pname = preset_name.trim();
    if pname.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut bases = Vec::new();
    for raw in std::iter::once(song_title).chain(match_prefixes.iter().map(|s| s.as_str())) {
        let b = raw.trim();
        if !b.is_empty() && seen.insert(b.to_ascii_lowercase()) {
            bases.push(b.to_string());
        }
    }
    bases.sort_by_key(|b| std::cmp::Reverse(b.len()));
    let pname_lower = pname.to_ascii_lowercase();
    for base in bases {
        let b_norm: Vec<&str> = base.split_whitespace().collect();
        if b_norm.is_empty() {
            continue;
        }
        // Match tokens case-insensitively with flexible whitespace followed by " - <suffix>"
        let mut rest = pname;
        let mut ok = true;
        for (idx, tok) in b_norm.iter().enumerate() {
            let trimmed = if idx == 0 {
                rest.trim_start()
            } else {
                let ws_len = rest.len() - rest.trim_start().len();
                if ws_len == 0 {
                    ok = false;
                    break;
                }
                rest.trim_start()
            };
            if trimmed.len() >= tok.len()
                && trimmed[..tok.len()].eq_ignore_ascii_case(tok)
            {
                rest = &trimmed[tok.len()..];
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            let _ = &pname_lower;
            continue;
        }
        let after = rest.trim_start();
        if let Some(suffix) = after.strip_prefix('-') {
            let s = suffix.trim();
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

pub fn preset_short_label(
    preset_name: &str,
    song_title: &str,
    match_prefixes: &[String],
) -> String {
    extract_preset_model_suffix(preset_name, song_title, match_prefixes)
        .unwrap_or_else(|| preset_name.to_string())
}

pub fn song_match_prefixes(entry: &Value) -> Vec<String> {
    entry
        .get("match")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn song_linked_presets(
    cfg: &Value,
    song_entry: &Value,
    all_presets: &[PresetInfo],
) -> LinkedPresets {
    let slug = song_entry.get("slug").and_then(|v| v.as_str()).unwrap_or("");
    let title = song_entry
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let matches = song_match_prefixes(song_entry);
    let preset_links = cfg.get("preset_links").and_then(|v| v.as_object());

    let mut bass_map: HashMap<String, PresetInfo> = HashMap::new();
    let mut guitar_map: HashMap<String, PresetInfo> = HashMap::new();

    for p in all_presets {
        if p.uuid.is_empty() {
            continue;
        }
        let explicit = preset_links
            .and_then(|m| m.get(&p.uuid))
            .and_then(|v| v.as_str())
            == Some(slug);
        let in_links = preset_links.map(|m| m.contains_key(&p.uuid)).unwrap_or(false);
        let ai_inst = ai_bank_instrument(&p.bank);
        let auto_ai = !explicit
            && !in_links
            && ai_inst.is_some()
            && extract_preset_model_suffix(&p.name, title, &matches).is_some();
        if !explicit && !auto_ai {
            continue;
        }
        let inst = ai_inst.unwrap_or_else(|| infer_instrument_from_bank(&p.bank));
        if inst == "guitar" {
            guitar_map.insert(p.uuid.clone(), p.clone());
        } else {
            bass_map.insert(p.uuid.clone(), p.clone());
        }
    }
    let mut bass: Vec<PresetInfo> = bass_map.into_values().collect();
    let mut guitar: Vec<PresetInfo> = guitar_map.into_values().collect();
    bass.sort_by_key(|p| p.name.to_ascii_lowercase());
    guitar.sort_by_key(|p| p.name.to_ascii_lowercase());
    LinkedPresets { bass, guitar }
}

pub fn parse_midi_program_changes(raw_midi: &Value) -> HashMap<String, u8> {
    let mut out = HashMap::new();
    let Some(pc_map) = raw_midi.get("program_change").and_then(|v| v.as_object()) else {
        return out;
    };
    for (pc_str, actions) in pc_map {
        let Ok(pc) = pc_str.parse::<i32>() else {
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
                if let Some(pid) = act.get("preset_id").and_then(|v| v.as_str()) {
                    if !pid.is_empty() {
                        out.insert(pid.to_string(), pc as u8);
                    }
                }
            }
        }
    }
    out
}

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
            out.push(PlayableSong {
                slug: slug.to_string(),
                title,
                duration,
                linked,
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
            });
        }
    }
    out
}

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
        loops,
    })
}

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
    if let Some(slug) = cfg
        .get("preset_links")
        .and_then(|v| v.get(preset_uuid))
        .and_then(|v| v.as_str())
    {
        matched = songs.iter().find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug));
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
    Some(SongInfo {
        slug: slug.to_string(),
        title,
        duration,
        tracks,
        timelines,
        default_inst,
        linked,
        loops,
    })
}

pub fn link_preset_to_song(
    songs_file: &Path,
    preset_uuid: &str,
    slug: &str,
    title: &str,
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

fn title_case_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub const MIN_CARD_W: i32 = 520;
pub const DEFAULT_CARD_W: i32 = 1040;
pub const MAX_CARD_W: i32 = 1600;
pub const MIN_CARD_H: i32 = 420;
pub const DEFAULT_CARD_H: i32 = 600;
pub const MAX_CARD_H: i32 = 1000;
pub const DEFAULT_METRO_VOL: i32 = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserPrefs {
    pub auto_switch: bool,
    pub card_width: i32,
    pub card_height: i32,
    pub last_song: String,
    pub last_preset_uuid: String,
    pub rec_input_port: String,
    pub metronome_volume: i32,
    pub launch_bias_on_start: bool,
    pub metronome_sound: crate::rec_audio::MetronomeSound,
    pub loop_count_in: bool,
    pub loop_silent_count_in: bool,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            auto_switch: false,
            card_width: DEFAULT_CARD_W,
            card_height: DEFAULT_CARD_H,
            last_song: String::new(),
            last_preset_uuid: String::new(),
            rec_input_port: String::new(),
            metronome_volume: DEFAULT_METRO_VOL,
            launch_bias_on_start: true,
            metronome_sound: crate::rec_audio::MetronomeSound::Woodblock,
            loop_count_in: false,
            loop_silent_count_in: false,
        }
    }
}

pub fn load_prefs(state_file: &Path) -> UserPrefs {
    let Ok(text) = fs::read_to_string(state_file) else {
        return UserPrefs::default();
    };
    let Ok(raw) = serde_json::from_str::<Value>(&text) else {
        return UserPrefs::default();
    };
    let auto_switch = raw
        .get("auto_switch")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let card_width = raw
        .get("card_width")
        .and_then(|v| v.as_i64())
        .map(|w| (w as i32).clamp(MIN_CARD_W, MAX_CARD_W))
        .unwrap_or(DEFAULT_CARD_W);
    let card_height = raw
        .get("card_height")
        .and_then(|v| v.as_i64())
        .map(|h| (h as i32).clamp(MIN_CARD_H, MAX_CARD_H))
        .unwrap_or(DEFAULT_CARD_H);
    let last_song = raw
        .get("last_song")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let last_preset_uuid = raw
        .get("last_preset_uuid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let rec_input_port = raw
        .get("rec_input_port")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let metronome_volume = raw
        .get("metronome_volume")
        .and_then(|v| v.as_i64())
        .map(|v| (v as i32).clamp(0, 100))
        .unwrap_or(DEFAULT_METRO_VOL);
    let launch_bias_on_start = raw
        .get("launch_bias_on_start")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let metronome_sound = raw
        .get("metronome_sound")
        .and_then(|v| v.as_str())
        .map(crate::rec_audio::MetronomeSound::from_id)
        .unwrap_or(crate::rec_audio::MetronomeSound::Woodblock);
    let loop_count_in = raw
        .get("loop_count_in")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let loop_silent_count_in = raw
        .get("loop_silent_count_in")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    UserPrefs {
        auto_switch,
        card_width,
        card_height,
        last_song,
        last_preset_uuid,
        rec_input_port,
        metronome_volume,
        launch_bias_on_start,
        metronome_sound,
        loop_count_in,
        loop_silent_count_in,
    }
}

pub fn save_prefs(state_file: &Path, prefs: &UserPrefs) {
    let w = prefs.card_width.clamp(MIN_CARD_W, MAX_CARD_W);
    let h = prefs.card_height.clamp(MIN_CARD_H, MAX_CARD_H);
    let mv = prefs.metronome_volume.clamp(0, 100);
    let _ = atomic_write_json(
        state_file,
        &json!({
            "auto_switch": prefs.auto_switch,
            "card_width": w,
            "card_height": h,
            "last_song": prefs.last_song,
            "last_preset_uuid": prefs.last_preset_uuid,
            "rec_input_port": prefs.rec_input_port,
            "metronome_volume": mv,
            "launch_bias_on_start": prefs.launch_bias_on_start,
            "metronome_sound": prefs.metronome_sound.id(),
            "loop_count_in": prefs.loop_count_in,
            "loop_silent_count_in": prefs.loop_silent_count_in,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rec_audio::MetronomeSound;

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
        save_prefs(&state_file, &p);
        assert!(!load_prefs(&state_file).launch_bias_on_start);

        // Explicit true round-trips
        p.launch_bias_on_start = true;
        save_prefs(&state_file, &p);
        assert!(load_prefs(&state_file).launch_bias_on_start);

        let _ = fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn test_legacy_songs_json_without_loops_defaults_empty() {
        let dir = mk_temp_dir("legacy");
        let (songs_file, songs_dir) = seed_legacy_songs_json(&dir);
        let cfg: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let song = load_song_by_slug(&cfg, &songs_dir, "schism", &[], "bass").expect("song loads");
        assert!(song.loops.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_song_loop_crud_preserves_unrelated_fields() {
        let dir = mk_temp_dir("crud");
        let (songs_file, songs_dir) = seed_legacy_songs_json(&dir);

        // Add first whole-bar Loop (no explicit id -> generated)
        let l1 = SavedLoop {
            id: String::new(),
            label: "Bars 13–16".to_string(),
            start_s: 24.0,
            end_s: 32.5,
            start_coord: Some(LoopCoord { bar: 13, pass: 1, beat: 1 }),
            end_coord: Some(LoopCoord { bar: 16, pass: 1, beat: 4 }),
        };
        let after_add1 = add_song_loop(&songs_file, "schism", l1).expect("add l1");
        assert_eq!(after_add1.len(), 1);
        assert!(!after_add1[0].id.is_empty());
        let id1 = after_add1[0].id.clone();

        // Add second sub-bar Loop with explicit id and no coords (drum-onset fallback style)
        let l2 = SavedLoop {
            id: "intro-hook".to_string(),
            label: "0:04 – 0:08".to_string(),
            start_s: 4.123,
            end_s: 8.456,
            start_coord: None,
            end_coord: None,
        };
        let after_add2 = add_song_loop(&songs_file, "schism", l2).expect("add l2");
        assert_eq!(after_add2.len(), 2);
        assert_eq!(after_add2[0].id, id1);
        assert_eq!(after_add2[1].id, "intro-hook");

        // Update / rename first Loop and nudge its start
        let mut updated1 = after_add2[0].clone();
        updated1.label = "Main Bass Riff".to_string();
        updated1.start_s = 24.5;
        updated1.start_coord = Some(LoopCoord { bar: 13, pass: 1, beat: 2 });
        let after_upd = update_song_loop(&songs_file, "schism", updated1.clone()).expect("update l1");
        assert_eq!(after_upd.len(), 2);
        assert_eq!(after_upd[0].label, "Main Bass Riff");
        assert!((after_upd[0].start_s - 24.5).abs() < 1e-6);
        assert_eq!(after_upd[0].start_coord, Some(LoopCoord { bar: 13, pass: 1, beat: 2 }));

        // Saving Scene Change Timestamps must not clobber Loops
        save_song_timeline_to_file(
            &songs_file,
            "schism",
            &[Marker { time: 15.0, scene: 3, label: "Chorus".to_string() }],
            "bass",
        )
        .expect("save timeline");

        // Reload via SongInfo and verify all fields preserved
        let cfg: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let reloaded = load_song_by_slug(&cfg, &songs_dir, "schism", &[], "bass").expect("reload");
        assert_eq!(reloaded.title, "Tool - Schism");
        assert!((reloaded.duration - 403.5).abs() < 1e-6);
        assert_eq!(reloaded.timelines.bass.len(), 1);
        assert_eq!(reloaded.timelines.bass[0].scene, 3);
        assert_eq!(cfg["preset_links"]["preset-uuid-1"], "schism");
        assert_eq!(cfg["songs"][0]["tabs"]["url"], "https://example.com/schism");
        assert_eq!(cfg["songs"][0]["tabs"]["sync_anchors"][0]["bar"], 1);
        assert_eq!(reloaded.loops.len(), 2);
        assert_eq!(reloaded.loops[0], updated1);
        assert_eq!(reloaded.loops[1].id, "intro-hook");
        assert!((reloaded.loops[1].start_s - 4.123).abs() < 1e-6);
        assert_eq!(reloaded.loops[1].start_coord, None);

        // Delete first Loop and verify second remains
        let after_del = delete_song_loop(&songs_file, "schism", &id1).expect("delete l1");
        assert_eq!(after_del.len(), 1);
        assert_eq!(after_del[0].id, "intro-hook");

        // Deleting unknown id is a safe no-op
        let after_noop = delete_song_loop(&songs_file, "schism", "missing").expect("delete noop");
        assert_eq!(after_noop.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_user_prefs_metronome_roundtrip_legacy_and_clamping() {
        let dir = std::env::temp_dir().join(format!("bias_prefs_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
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
            save_prefs(&state_file, &prefs);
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
        );
        assert_eq!(load_prefs(&state_file).metronome_volume, 100);
        assert_eq!(load_prefs(&state_file).metronome_sound, MetronomeSound::Cowbell);

        save_prefs(
            &state_file,
            &UserPrefs {
                metronome_volume: -12,
                metronome_sound: MetronomeSound::Rimshot,
                ..UserPrefs::default()
            },
        );
        assert_eq!(load_prefs(&state_file).metronome_volume, 0);
        assert_eq!(load_prefs(&state_file).metronome_sound, MetronomeSound::Rimshot);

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
        let dir = mk_temp_dir("loop_count_in_prefs");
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
            save_prefs(&state_file, &prefs);
            let loaded = load_prefs(&state_file);
            assert_eq!(loaded.loop_count_in, ci);
            assert_eq!(loaded.loop_silent_count_in, sci);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
