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
pub const MIN_PRESET_SET_MEMBERS: usize = 2;
pub const MAX_PRESET_SET_MEMBERS: usize = 4;
pub const MAX_SCENES: i32 = 16;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetSetOrigin {
    AutoGrouped,
    Manual,
}

#[allow(dead_code)]
impl PresetSetOrigin {
    pub fn as_str(&self) -> &'static str {
        match self {
            PresetSetOrigin::AutoGrouped => "auto",
            PresetSetOrigin::Manual => "manual",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        if s.eq_ignore_ascii_case("auto") {
            PresetSetOrigin::AutoGrouped
        } else {
            PresetSetOrigin::Manual
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresetSetRecord {
    pub id: String,
    pub label: String,
    pub instrument: String,
    pub members: Vec<String>,
    pub origin: PresetSetOrigin,
    pub timeline: Option<Vec<Marker>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresetSet {
    pub id: String,
    pub label: String,
    pub instrument: String,
    pub member_uuids: Vec<String>,
    pub timeline_override: Option<Vec<Marker>>,
    pub origin: PresetSetOrigin,
}

#[allow(dead_code)]
impl PresetSet {
    pub fn scene_count(&self) -> i32 {
        (self.member_uuids.len() as i32) * 4
    }

    pub fn resolve_scene(&self, global_scene: i32) -> Option<(&str, i32)> {
        if !(1..=self.scene_count()).contains(&global_scene) {
            return None;
        }
        let idx = ((global_scene - 1) / 4) as usize;
        let local = ((global_scene - 1) % 4) + 1;
        self.member_uuids.get(idx).map(|u| (u.as_str(), local))
    }

    pub fn missing_pc_members(&self, pc_map: &HashMap<String, u8>) -> Vec<String> {
        self.member_uuids
            .iter()
            .filter(|u| !pc_map.contains_key(u.as_str()))
            .cloned()
            .collect()
    }

    pub fn has_missing_pc(&self, pc_map: &HashMap<String, u8>) -> bool {
        self.member_uuids
            .iter()
            .any(|u| !pc_map.contains_key(u.as_str()))
    }

    pub fn tab_part_key(&self) -> &str {
        &self.id
    }

    pub fn effective_timeline<'a>(&'a self, song_timelines: &'a Timelines) -> &'a [Marker] {
        self.timeline_override
            .as_deref()
            .unwrap_or_else(|| song_timelines.get(&self.instrument))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SongSetups {
    pub sets: Vec<PresetSet>,
    pub standalone_bass: Vec<PresetInfo>,
    pub standalone_guitar: Vec<PresetInfo>,
}

pub fn auto_preset_set_id(member_uuids: &[String]) -> String {
    format!("auto:{}", member_uuids.join(","))
}

pub fn parse_preset_series_suffix(name: &str) -> Option<(String, usize, usize)> {
    let trimmed = name.trim();
    if !trimmed.ends_with(')') {
        return None;
    }
    let open = trimmed.rfind('(')?;
    let inside = &trimmed[open + 1..trimmed.len() - 1];
    let (k_str, n_str) = inside.split_once('/')?;
    if !k_str.chars().all(|c| c.is_ascii_digit()) || !n_str.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let k = k_str.parse::<usize>().ok()?;
    let n = n_str.parse::<usize>().ok()?;
    if k == 0 || n == 0 || k > n {
        return None;
    }
    let base = trimmed[..open].trim_end();
    if base.is_empty() {
        return None;
    }
    Some((base.to_string(), k, n))
}

pub fn parse_song_preset_sets(entry: &Value) -> Vec<PresetSetRecord> {
    let mut out = Vec::new();
    let Some(arr) = entry.get("preset_sets").and_then(|v| v.as_array()) else {
        return out;
    };
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if id.is_empty() {
            continue;
        }
        let label = obj
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let instrument = obj
            .get("instrument")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let members: Vec<String> = obj
            .get("members")
            .and_then(|v| v.as_array())
            .map(|m_arr| {
                m_arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let origin = obj
            .get("origin")
            .and_then(|v| v.as_str())
            .map(PresetSetOrigin::from_str_lossy)
            .unwrap_or(PresetSetOrigin::Manual);
        let timeline = match obj.get("timeline") {
            Some(v) if v.is_array() => Some(parse_markers(Some(v))),
            _ => None,
        };
        out.push(PresetSetRecord {
            id,
            label,
            instrument,
            members,
            origin,
            timeline,
        });
    }
    out
}

pub fn resolve_song_preset_sets(entry: &Value, linked: &LinkedPresets) -> Vec<PresetSet> {
    let records = parse_song_preset_sets(entry);
    let mut linked_inst: HashMap<&str, &str> = HashMap::new();
    for p in &linked.bass {
        linked_inst.insert(p.uuid.as_str(), "bass");
    }
    for p in &linked.guitar {
        linked_inst.insert(p.uuid.as_str(), "guitar");
    }

    let mut claimed: HashSet<String> = HashSet::new();
    let mut sets: Vec<PresetSet> = Vec::new();
    let mut auto_overrides: Vec<&PresetSetRecord> = Vec::new();

    for rec in &records {
        if rec.origin == PresetSetOrigin::AutoGrouped {
            auto_overrides.push(rec);
            continue;
        }
        if !(MIN_PRESET_SET_MEMBERS..=MAX_PRESET_SET_MEMBERS).contains(&rec.members.len()) {
            continue;
        }
        let Some(&first_inst) = linked_inst.get(rec.members[0].as_str()) else {
            continue;
        };
        let instrument = if TIMELINE_INST_KEYS.contains(&rec.instrument.as_str()) {
            rec.instrument.clone()
        } else {
            first_inst.to_string()
        };
        let mut uniq = HashSet::new();
        let all_valid = rec.members.iter().all(|u| {
            uniq.insert(u.as_str())
                && linked_inst.get(u.as_str()).copied() == Some(instrument.as_str())
                && !claimed.contains(u)
        });
        if !all_valid {
            continue;
        }
        let label = if rec.label.is_empty() {
            rec.id.clone()
        } else {
            rec.label.clone()
        };
        for u in &rec.members {
            claimed.insert(u.clone());
        }
        sets.push(PresetSet {
            id: rec.id.clone(),
            label,
            instrument,
            member_uuids: rec.members.clone(),
            timeline_override: rec.timeline.clone(),
            origin: PresetSetOrigin::Manual,
        });
    }

    // Auto-group remaining unclaimed presets matching "<base> (k/N)" within same bank and instrument
    let mut auto_sets: Vec<PresetSet> = Vec::new();
    for (inst, list) in [("bass", &linked.bass), ("guitar", &linked.guitar)] {
        let mut groups: BTreeMap<(String, String, usize), Vec<(usize, String, &PresetInfo)>> =
            BTreeMap::new();
        for p in list {
            if claimed.contains(&p.uuid) {
                continue;
            }
            let Some((base, k, n)) = parse_preset_series_suffix(&p.name) else {
                continue;
            };
            let bank_key = p.bank.trim().to_ascii_lowercase();
            let base_key = base.to_ascii_lowercase();
            groups
                .entry((bank_key, base_key, n))
                .or_default()
                .push((k, base, p));
        }
        for ((_bank_key, _base_key, n), mut items) in groups {
            if !(MIN_PRESET_SET_MEMBERS..=MAX_PRESET_SET_MEMBERS).contains(&n) {
                continue;
            }
            if items.len() != n {
                continue;
            }
            items.sort_by_key(|(k, _, _)| *k);
            let complete = items
                .iter()
                .enumerate()
                .all(|(idx, (k, _, _))| *k == idx + 1);
            if !complete {
                continue;
            }
            let member_uuids: Vec<String> = items.iter().map(|(_, _, p)| p.uuid.clone()).collect();
            let det_id = auto_preset_set_id(&member_uuids);
            let label = items[0].1.clone();
            let timeline_override = auto_overrides
                .iter()
                .find(|r| r.id == det_id || r.members == member_uuids)
                .and_then(|r| r.timeline.clone());
            for u in &member_uuids {
                claimed.insert(u.clone());
            }
            auto_sets.push(PresetSet {
                id: det_id,
                label,
                instrument: inst.to_string(),
                member_uuids,
                timeline_override,
                origin: PresetSetOrigin::AutoGrouped,
            });
        }
    }
    auto_sets.sort_by(|a, b| {
        a.instrument
            .cmp(&b.instrument)
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
    });
    sets.extend(auto_sets);
    sets
}

pub fn partition_song_setups(linked: &LinkedPresets, preset_sets: &[PresetSet]) -> SongSetups {
    let hidden: HashSet<&str> = preset_sets
        .iter()
        .flat_map(|s| s.member_uuids.iter().map(|u| u.as_str()))
        .collect();
    let standalone_bass = linked
        .bass
        .iter()
        .filter(|p| !hidden.contains(p.uuid.as_str()))
        .cloned()
        .collect();
    let standalone_guitar = linked
        .guitar
        .iter()
        .filter(|p| !hidden.contains(p.uuid.as_str()))
        .cloned()
        .collect();
    SongSetups {
        sets: preset_sets.to_vec(),
        standalone_bass,
        standalone_guitar,
    }
}

pub fn generate_preset_set_id(existing: &[PresetSetRecord]) -> String {
    let used: HashSet<&str> = existing.iter().map(|r| r.id.as_str()).collect();
    let mut n = 1usize;
    loop {
        let cand = format!("set-{}", n);
        if !used.contains(cand.as_str()) {
            return cand;
        }
        n += 1;
    }
}

pub fn validate_manual_preset_set(
    label: &str,
    instrument: &str,
    members: &[String],
) -> std::io::Result<(String, String, Vec<String>)> {
    let clean_label = label.trim().to_string();
    if clean_label.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Preset Set name is required.",
        ));
    }
    let clean_inst = instrument.trim().to_ascii_lowercase();
    if !TIMELINE_INST_KEYS.contains(&clean_inst.as_str()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Invalid instrument '{instrument}'; expected bass or guitar."),
        ));
    }
    let mut clean_members = Vec::with_capacity(members.len());
    let mut seen = HashSet::new();
    for raw in members {
        let uuid = raw.trim();
        if uuid.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Preset Set member UUID cannot be empty.",
            ));
        }
        if !seen.insert(uuid.to_string()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Preset Set cannot contain duplicate Presets.",
            ));
        }
        clean_members.push(uuid.to_string());
    }
    if !(MIN_PRESET_SET_MEMBERS..=MAX_PRESET_SET_MEMBERS).contains(&clean_members.len()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "Preset Set must contain {MIN_PRESET_SET_MEMBERS}–{MAX_PRESET_SET_MEMBERS} Presets (got {}).",
                clean_members.len()
            ),
        ));
    }
    Ok((clean_label, clean_inst, clean_members))
}

fn check_manual_preset_set_conflicts(
    existing: &[PresetSetRecord],
    exclude_id: Option<&str>,
    members: &[String],
) -> std::io::Result<()> {
    let claimed: HashSet<&str> = existing
        .iter()
        .filter(|r| r.origin == PresetSetOrigin::Manual && exclude_id != Some(r.id.as_str()))
        .flat_map(|r| r.members.iter().map(|m| m.as_str()))
        .collect();
    for m in members {
        if claimed.contains(m.as_str()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Preset '{m}' already belongs to another manual Preset Set."),
            ));
        }
    }
    Ok(())
}

fn merge_preset_set_record_object(rec: &PresetSetRecord, existing: Option<&Map<String, Value>>) -> Value {
    let mut obj = match existing {
        Some(prev) => prev.clone(),
        None => Map::new(),
    };
    obj.insert("id".to_string(), json!(rec.id));
    obj.insert("label".to_string(), json!(rec.label));
    obj.insert("instrument".to_string(), json!(rec.instrument));
    obj.insert("members".to_string(), json!(rec.members));
    obj.insert("origin".to_string(), json!(rec.origin.as_str()));
    match rec.timeline {
        Some(ref markers) => {
            obj.insert("timeline".to_string(), serialize_markers(markers));
        }
        None => {
            obj.remove("timeline");
        }
    }
    Value::Object(obj)
}

fn load_songs_json(songs_file: &Path) -> std::io::Result<(PathBuf, Value)> {
    let target = fs::canonicalize(songs_file).unwrap_or_else(|_| songs_file.to_path_buf());
    let text = fs::read_to_string(&target)?;
    let raw: Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok((target, raw))
}

fn find_song_entry<'a>(raw: &'a Value, slug: &str) -> std::io::Result<&'a Value> {
    raw.get("songs")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug)))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Song '{slug}' not found in songs.json."),
            )
        })
}

fn find_song_entry_mut<'a>(raw: &'a mut Value, slug: &str) -> std::io::Result<&'a mut Value> {
    raw.get_mut("songs")
        .and_then(|v| v.as_array_mut())
        .and_then(|arr| arr.iter_mut().find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug)))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Song '{slug}' not found in songs.json."),
            )
        })
}

fn parse_prev_preset_sets_by_id(obj: &Map<String, Value>) -> HashMap<String, Map<String, Value>> {
    obj.get("preset_sets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_object())
                .filter_map(|m| {
                    let id = m.get("id").and_then(|v| v.as_str())?.trim();
                    if id.is_empty() {
                        None
                    } else {
                        Some((id.to_string(), m.clone()))
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write_preset_sets_into_song_obj(
    obj: &mut Map<String, Value>,
    records: &[PresetSetRecord],
    prev_by_id: &HashMap<String, Map<String, Value>>,
) {
    if records.is_empty() {
        obj.remove("preset_sets");
    } else {
        let payload = Value::Array(
            records
                .iter()
                .map(|r| merge_preset_set_record_object(r, prev_by_id.get(&r.id)))
                .collect(),
        );
        obj.insert("preset_sets".to_string(), payload);
    }
}

fn is_empty_auto_stub(rec: &PresetSetRecord, existing: Option<&Map<String, Value>>) -> bool {
    if rec.origin != PresetSetOrigin::AutoGrouped || rec.timeline.is_some() {
        return false;
    }
    match existing {
        None => true,
        Some(prev) => prev.keys().all(|k| {
            matches!(
                k.as_str(),
                "id" | "label" | "instrument" | "members" | "origin" | "timeline"
            )
        }),
    }
}

fn clear_preset_set_timeline_override(entry: &mut Value, set: &PresetSet) -> bool {
    let mut records = parse_song_preset_sets(entry);
    let Some(idx) = find_preset_set_record_idx(&records, set) else {
        return false;
    };
    let Some(obj) = entry.as_object_mut() else {
        return false;
    };
    let prev_by_id = parse_prev_preset_sets_by_id(obj);
    let had_timeline = records[idx].timeline.is_some();
    if had_timeline {
        records[idx].timeline = None;
    }
    let remove_stub = is_empty_auto_stub(&records[idx], prev_by_id.get(&records[idx].id));
    if remove_stub {
        records.remove(idx);
    }
    if !had_timeline && !remove_stub {
        return false;
    }
    write_preset_sets_into_song_obj(obj, &records, &prev_by_id);
    true
}

fn write_timeline_into_song_obj(
    obj: &mut Map<String, Value>,
    instrument: &str,
    sorted: &[Marker],
) {
    let inst = if TIMELINE_INST_KEYS.contains(&instrument) {
        instrument
    } else {
        "bass"
    };
    let payload = serialize_markers(sorted);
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
        guitar = payload;
    } else {
        bass = payload;
    }
    let mut tls_map = Map::new();
    tls_map.insert("bass".to_string(), bass);
    tls_map.insert("guitar".to_string(), guitar);
    obj.insert("timelines".to_string(), Value::Object(tls_map));
    obj.remove("timeline");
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

fn sort_markers(markers: &[Marker]) -> Vec<Marker> {
    let mut sorted = markers.to_vec();
    sorted.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.scene.cmp(&b.scene)));
    sorted
}

pub fn markers_equal(a: &[Marker], b: &[Marker]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| (x.time - y.time).abs() < 1e-6 && x.scene == y.scene && x.label == y.label)
}

pub fn preset_set_has_divergence(set: &PresetSet, song_timelines: &Timelines) -> bool {
    match set.timeline_override {
        Some(ref ovr) => !markers_equal(ovr, song_timelines.get(&set.instrument)),
        None => false,
    }
}

fn find_preset_set_record_idx(records: &[PresetSetRecord], set: &PresetSet) -> Option<usize> {
    if set.origin == PresetSetOrigin::AutoGrouped {
        records.iter().position(|r| {
            r.id == set.id
                || (r.origin == PresetSetOrigin::AutoGrouped && r.members == set.member_uuids)
        })
    } else {
        records
            .iter()
            .position(|r| r.id == set.id && r.origin == PresetSetOrigin::Manual)
    }
}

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
#[derive(Clone, Debug)]
pub struct SongInfo {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub tracks: BTreeMap<String, String>,
    pub timelines: Timelines,
    pub default_inst: String,
    pub linked: LinkedPresets,
    pub preset_sets: Vec<PresetSet>,
    pub loops: Vec<SavedLoop>,
}

#[derive(Clone, Debug)]
pub struct PlayableSong {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub linked: LinkedPresets,
    pub preset_sets: Vec<PresetSet>,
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
    let preset_sets = resolve_song_preset_sets(entry, &linked);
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
    })
}

pub fn preset_uuids_linked_to_other_songs(cfg: &Value, slug: &str) -> HashSet<String> {
    cfg.get("preset_links")
        .and_then(|v| v.as_object())
        .map(|links| {
            links
                .iter()
                .filter_map(|(uuid, target)| {
                    let s = target.as_str().unwrap_or("");
                    if !s.is_empty() && s != slug {
                        Some(uuid.clone())
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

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

pub fn link_preset_to_song(
    songs_file: &Path,
    preset_uuid: &str,
    slug: &str,
    title: &str,
) -> std::io::Result<()> {
    link_preset_to_song_inner(songs_file, preset_uuid, slug, title, false)
}

pub fn link_preset_to_song_if_unowned(
    songs_file: &Path,
    preset_uuid: &str,
    slug: &str,
    title: &str,
) -> std::io::Result<()> {
    link_preset_to_song_inner(songs_file, preset_uuid, slug, title, true)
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
    pub last_preset_set_id: String,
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
            last_preset_set_id: String::new(),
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
    let last_preset_set_id = raw
        .get("last_preset_set_id")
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
        last_preset_set_id,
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
            "last_preset_set_id": prefs.last_preset_set_id,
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

    fn mk_preset(name: &str, uuid: &str, bank: &str) -> PresetInfo {
        PresetInfo {
            name: name.to_string(),
            uuid: uuid.to_string(),
            bank: bank.to_string(),
        }
    }

    #[test]
    fn test_auto_group_preset_sets_and_edge_cases() {
        let linked = LinkedPresets {
            bass: vec![
                // Valid 2-part series out of order
                mk_preset("Tool - Pneuma - Opus High (2/2)", "u2", "AI Bass"),
                mk_preset("Tool - Pneuma - Opus High (1/2)", "u1", "AI Bass"),
                // Valid 3-part series
                mk_preset("Tool - Pneuma - Gemini Pro (3/3)", "g3", "AI Bass"),
                mk_preset("Tool - Pneuma - Gemini Pro (1/3)", "g1", "AI Bass"),
                mk_preset("Tool - Pneuma - Gemini Pro (2/3)", "g2", "AI Bass"),
                // Incomplete series (missing 2/2) -> stays standalone
                mk_preset("Tool - Pneuma - Incomplete (1/2)", "i1", "AI Bass"),
                // Duplicate index -> stays standalone
                mk_preset("Tool - Pneuma - Dup (1/2)", "d1a", "AI Bass"),
                mk_preset("Tool - Pneuma - Dup (1/2)", "d1b", "AI Bass"),
                mk_preset("Tool - Pneuma - Dup (2/2)", "d2", "AI Bass"),
                // >4 series -> stays standalone
                mk_preset("Tool - Pneuma - TooBig (1/5)", "b1", "AI Bass"),
                mk_preset("Tool - Pneuma - TooBig (2/5)", "b2", "AI Bass"),
                mk_preset("Tool - Pneuma - TooBig (3/5)", "b3", "AI Bass"),
                mk_preset("Tool - Pneuma - TooBig (4/5)", "b4", "AI Bass"),
                mk_preset("Tool - Pneuma - TooBig (5/5)", "b5", "AI Bass"),
                // Cross-bank mismatch -> stays standalone
                mk_preset("Tool - Pneuma - Split (1/2)", "s1", "AI Bass"),
                mk_preset("Tool - Pneuma - Split (2/2)", "s2", "Custom Bass"),
                // 1/1 -> stays standalone
                mk_preset("Tool - Pneuma - Single (1/1)", "o1", "AI Bass"),
                // Standalone normal preset
                mk_preset("Tool - Pneuma - Classic", "c1", "AI Bass"),
            ],
            guitar: Vec::new(),
        };
        let entry = json!({ "slug": "pneuma", "title": "Tool - Pneuma" });
        let sets = resolve_song_preset_sets(&entry, &linked);
        assert_eq!(sets.len(), 2);

        let opus = sets.iter().find(|s| s.label == "Tool - Pneuma - Opus High").expect("opus set");
        assert_eq!(opus.origin, PresetSetOrigin::AutoGrouped);
        assert_eq!(opus.instrument, "bass");
        assert_eq!(opus.member_uuids, vec!["u1", "u2"]);
        assert_eq!(opus.id, auto_preset_set_id(&["u1".to_string(), "u2".to_string()]));
        assert_eq!(opus.scene_count(), 8);

        let gem = sets.iter().find(|s| s.label == "Tool - Pneuma - Gemini Pro").expect("gemini set");
        assert_eq!(gem.member_uuids, vec!["g1", "g2", "g3"]);
        assert_eq!(gem.scene_count(), 12);

        let setups = partition_song_setups(&linked, &sets);
        assert_eq!(setups.sets.len(), 2);
        let standalone_uuids: HashSet<&str> = setups.standalone_bass.iter().map(|p| p.uuid.as_str()).collect();
        for grouped in ["u1", "u2", "g1", "g2", "g3"] {
            assert!(!standalone_uuids.contains(grouped), "{grouped} must be hidden from standalone list");
        }
        for kept in ["i1", "d1a", "d1b", "d2", "b1", "b2", "b3", "b4", "b5", "s1", "s2", "o1", "c1"] {
            assert!(standalone_uuids.contains(kept), "{kept} must remain standalone");
        }

        // Manual set claims its members BEFORE auto-grouping runs, and auto override attaches without duplicating
        let entry_with_records = json!({
            "slug": "pneuma",
            "title": "Tool - Pneuma",
            "preset_sets": [
                {
                    "id": "manual-1",
                    "label": "Custom Rig",
                    "instrument": "bass",
                    "members": ["u1", "c1"],
                    "origin": "manual"
                },
                {
                    "id": "custom-auto-override-id",
                    "label": "Tool - Pneuma - Gemini Pro",
                    "instrument": "bass",
                    "members": ["g1", "g2", "g3"],
                    "origin": "auto",
                    "timeline": [
                        { "time": 0.0, "scene": 1, "label": "Intro" },
                        { "time": 12.5, "scene": 5, "label": "Verse" }
                    ]
                }
            ]
        });
        let sets2 = resolve_song_preset_sets(&entry_with_records, &linked);
        assert_eq!(sets2.len(), 2);
        let manual = sets2.iter().find(|s| s.id == "manual-1").expect("manual set");
        assert_eq!(manual.origin, PresetSetOrigin::Manual);
        assert_eq!(manual.member_uuids, vec!["u1", "c1"]);
        // u2 lost u1 to manual-1 so it falls back to standalone
        let setups2 = partition_song_setups(&linked, &sets2);
        assert!(setups2.standalone_bass.iter().any(|p| p.uuid == "u2"));
        assert!(!setups2.standalone_bass.iter().any(|p| p.uuid == "u1"));
        assert!(!setups2.standalone_bass.iter().any(|p| p.uuid == "c1"));
        // Auto override attached to Gemini Pro without duplicating
        let gem2 = sets2.iter().find(|s| s.member_uuids == vec!["g1", "g2", "g3"]).expect("gemini set");
        assert_eq!(gem2.timeline_override.as_ref().map(|v| v.len()), Some(2));
    }

    #[test]
    fn test_preset_set_scene_resolution_pc_and_tab_part_key() {
        let set = PresetSet {
            id: "auto:u1,u2,u3,u4".to_string(),
            label: "Tool - Pneuma - Max".to_string(),
            instrument: "bass".to_string(),
            member_uuids: vec![
                "u1".to_string(),
                "u2".to_string(),
                "u3".to_string(),
                "u4".to_string(),
            ],
            timeline_override: None,
            origin: PresetSetOrigin::AutoGrouped,
        };
        assert_eq!(set.scene_count(), 16);
        assert_eq!(set.resolve_scene(0), None);
        assert_eq!(set.resolve_scene(1), Some(("u1", 1)));
        assert_eq!(set.resolve_scene(4), Some(("u1", 4)));
        assert_eq!(set.resolve_scene(5), Some(("u2", 1)));
        assert_eq!(set.resolve_scene(8), Some(("u2", 4)));
        assert_eq!(set.resolve_scene(9), Some(("u3", 1)));
        assert_eq!(set.resolve_scene(12), Some(("u3", 4)));
        assert_eq!(set.resolve_scene(13), Some(("u4", 1)));
        assert_eq!(set.resolve_scene(16), Some(("u4", 4)));
        assert_eq!(set.resolve_scene(17), None);

        // Shared tab_part_key stays stable across all member Presets
        assert_eq!(set.tab_part_key(), "auto:u1,u2,u3,u4");

        // Aggregate missing PC detection
        let mut pc_map = HashMap::from([
            ("u1".to_string(), 10u8),
            ("u2".to_string(), 11u8),
            ("u4".to_string(), 13u8),
        ]);
        assert!(set.has_missing_pc(&pc_map));
        assert_eq!(set.missing_pc_members(&pc_map), vec!["u3".to_string()]);
        pc_map.insert("u3".to_string(), 12u8);
        assert!(!set.has_missing_pc(&pc_map));
        assert!(set.missing_pc_members(&pc_map).is_empty());

        // Suffix parser edge cases
        assert_eq!(parse_preset_series_suffix("Band - Song (0/2)"), None);
        assert_eq!(parse_preset_series_suffix("Band - Song (3/2)"), None);
        assert_eq!(parse_preset_series_suffix("Band - Song (Live) (2/4)"), Some(("Band - Song (Live)".to_string(), 2, 4)));
    }

    #[test]
    fn test_user_prefs_last_preset_set_id_roundtrip_and_legacy_default() {
        let dir = mk_temp_dir("last_preset_set_id");
        let state_file = dir.join("state.json");

        assert_eq!(UserPrefs::default().last_preset_set_id, "");
        fs::write(&state_file, r#"{"last_song":"pneuma","last_preset_uuid":"u1"}"#).unwrap();
        let legacy = load_prefs(&state_file);
        assert_eq!(legacy.last_song, "pneuma");
        assert_eq!(legacy.last_preset_uuid, "u1");
        assert_eq!(legacy.last_preset_set_id, "");

        let prefs = UserPrefs {
            last_song: "pneuma".to_string(),
            last_preset_uuid: String::new(),
            last_preset_set_id: "auto:u1,u2".to_string(),
            ..UserPrefs::default()
        };
        save_prefs(&state_file, &prefs);
        let reloaded = load_prefs(&state_file);
        assert_eq!(reloaded.last_preset_set_id, "auto:u1,u2");
        assert_eq!(reloaded.last_preset_uuid, "");

        let _ = fs::remove_dir_all(&dir);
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
    fn test_manual_preset_set_timeline_seed_and_isolated_override() {
        let dir = mk_temp_dir("pset_tl_manual");
        let (songs_file, _) = seed_legacy_songs_json(&dir);
        let song_default = vec![
            Marker { time: 0.0, scene: 1, label: "Intro".to_string() },
            Marker { time: 30.0, scene: 2, label: "Verse".to_string() },
        ];
        save_song_timeline_to_file(&songs_file, "schism", &song_default, "bass").unwrap();

        let rec1 = create_manual_preset_set(
            &songs_file,
            "schism",
            "Main Rig",
            "bass",
            &["u1".to_string(), "u2".to_string()],
        )
        .unwrap();
        let rec2 = create_manual_preset_set(
            &songs_file,
            "schism",
            "Alt Rig",
            "bass",
            &["u3".to_string(), "u4".to_string()],
        )
        .unwrap();

        let linked = LinkedPresets {
            bass: vec![
                mk_preset("P1", "u1", "AI Bass"),
                mk_preset("P2", "u2", "AI Bass"),
                mk_preset("P3", "u3", "AI Bass"),
                mk_preset("P4", "u4", "AI Bass"),
            ],
            guitar: Vec::new(),
        };
        let raw_before: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let tls_before = parse_song_timelines(&raw_before["songs"][0]);
        let sets_before = resolve_song_preset_sets(&raw_before["songs"][0], &linked);
        let set1 = sets_before.iter().find(|s| s.id == rec1.id).unwrap();
        // Copy-on-create seeding: without override, effective timeline equals Song default
        assert!(set1.timeline_override.is_none());
        assert_eq!(set1.effective_timeline(&tls_before), song_default.as_slice());
        assert!(!preset_set_has_divergence(set1, &tls_before));

        // Edit set1 timeline (unsorted input gets sorted, scene 6 allowed)
        let custom = vec![
            Marker { time: 45.0, scene: 6, label: "Bridge".to_string() },
            Marker { time: 0.0, scene: 1, label: "Intro".to_string() },
        ];
        let saved = save_preset_set_timeline_to_file(&songs_file, "schism", set1, &custom).unwrap();
        assert_eq!(saved[0].time, 0.0);
        assert_eq!(saved[1].scene, 6);

        let raw_after: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let tls_after = parse_song_timelines(&raw_after["songs"][0]);
        // Song default is unchanged
        assert_eq!(tls_after.get("bass"), song_default.as_slice());
        let sets_after = resolve_song_preset_sets(&raw_after["songs"][0], &linked);
        let set1_after = sets_after.iter().find(|s| s.id == rec1.id).unwrap();
        let set2_after = sets_after.iter().find(|s| s.id == rec2.id).unwrap();
        assert!(preset_set_has_divergence(set1_after, &tls_after));
        assert_eq!(set1_after.effective_timeline(&tls_after), saved.as_slice());
        // Other manual set remains un-diverged on Song default
        assert!(!preset_set_has_divergence(set2_after, &tls_after));
        assert_eq!(set2_after.effective_timeline(&tls_after), song_default.as_slice());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_auto_grouped_auto_persist_reset_and_promote_song_default() {
        let dir = mk_temp_dir("pset_tl_auto_reset_promote");
        let (songs_file, _) = seed_legacy_songs_json(&dir);
        let song_default = vec![
            Marker { time: 0.0, scene: 1, label: "Intro".to_string() },
            Marker { time: 20.0, scene: 2, label: "Verse".to_string() },
        ];
        save_song_timeline_to_file(&songs_file, "schism", &song_default, "bass").unwrap();

        let linked = LinkedPresets {
            bass: vec![
                mk_preset("Tool - Schism - Rig (1/2)", "a1", "AI Bass"),
                mk_preset("Tool - Schism - Rig (2/2)", "a2", "AI Bass"),
                mk_preset("Other - A", "m1", "AI Bass"),
                mk_preset("Other - B", "m2", "AI Bass"),
            ],
            guitar: Vec::new(),
        };
        let manual = create_manual_preset_set(
            &songs_file,
            "schism",
            "Other Rig",
            "bass",
            &["m1".to_string(), "m2".to_string()],
        )
        .unwrap();
        let manual_tl = vec![Marker { time: 5.0, scene: 3, label: "ManualOnly".to_string() }];

        let raw0: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let sets0 = resolve_song_preset_sets(&raw0["songs"][0], &linked);
        let auto_set = sets0
            .iter()
            .find(|s| s.origin == PresetSetOrigin::AutoGrouped)
            .unwrap()
            .clone();
        let manual_set = sets0.iter().find(|s| s.id == manual.id).unwrap().clone();
        save_preset_set_timeline_to_file(&songs_file, "schism", &manual_set, &manual_tl).unwrap();

        // First edit on auto-grouped set auto-creates an origin:"auto" record keyed by deterministic id/members
        let edit1 = vec![
            Marker { time: 0.0, scene: 1, label: "Intro".to_string() },
            Marker { time: 20.0, scene: 5, label: "Verse P2".to_string() },
        ];
        save_preset_set_timeline_to_file(&songs_file, "schism", &auto_set, &edit1).unwrap();

        // Second edit updates in place without duplicating rows
        let edit2 = vec![
            Marker { time: 0.0, scene: 1, label: "Intro".to_string() },
            Marker { time: 22.5, scene: 6, label: "Chorus P2".to_string() },
        ];
        save_preset_set_timeline_to_file(&songs_file, "schism", &auto_set, &edit2).unwrap();

        let raw_edited: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let ps_arr = raw_edited["songs"][0]["preset_sets"].as_array().unwrap();
        assert_eq!(ps_arr.len(), 2, "must not duplicate auto-grouped record");
        let auto_json = ps_arr
            .iter()
            .find(|v| v["origin"] == "auto")
            .expect("auto override record");
        assert_eq!(auto_json["id"], auto_preset_set_id(&["a1".to_string(), "a2".to_string()]));
        assert_eq!(auto_json["members"], json!(["a1", "a2"]));
        // Song default untouched
        assert_eq!(parse_song_timelines(&raw_edited["songs"][0]).get("bass"), song_default.as_slice());

        // Reset auto-grouped set restores Song default and removes the empty auto stub record
        let reset_tls = reset_preset_set_timeline_to_file(&songs_file, "schism", &auto_set).unwrap();
        assert_eq!(reset_tls, song_default);
        let raw_reset: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let ps_after_reset = raw_reset["songs"][0]["preset_sets"].as_array().unwrap();
        assert!(
            ps_after_reset.iter().all(|v| v["origin"] != "auto"),
            "empty origin:'auto' stub must be removed after reset"
        );
        assert!(
            ps_after_reset.iter().any(|v| v["id"] == manual.id),
            "manual preset set must be preserved after auto reset"
        );
        let sets_reset = resolve_song_preset_sets(&raw_reset["songs"][0], &linked);
        let auto_after_reset = sets_reset.iter().find(|s| s.id == auto_set.id).unwrap();
        assert!(!preset_set_has_divergence(
            auto_after_reset,
            &parse_song_timelines(&raw_reset["songs"][0]),
        ));

        // Resetting an auto-grouped set with extra unknown metadata strips timeline but keeps the record
        save_preset_set_timeline_to_file(&songs_file, "schism", &auto_set, &edit1).unwrap();
        let mut raw_extra: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        for item in raw_extra["songs"][0]["preset_sets"].as_array_mut().unwrap() {
            if item["origin"] == "auto" {
                item.as_object_mut()
                    .unwrap()
                    .insert("custom_meta".to_string(), json!("keep-me"));
            }
        }
        atomic_write_json(&songs_file, &raw_extra).unwrap();
        reset_preset_set_timeline_to_file(&songs_file, "schism", &auto_set).unwrap();
        let raw_extra_after: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let kept_auto = raw_extra_after["songs"][0]["preset_sets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["origin"] == "auto")
            .expect("auto record with unknown keys must be kept");
        assert!(kept_auto.get("timeline").is_none());
        assert_eq!(kept_auto["custom_meta"], "keep-me");
        // Clean up the synthetic unknown key for the promote assertion below
        let mut raw_clean: Value = raw_extra_after;
        raw_clean["songs"][0]["preset_sets"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v["origin"] != "auto");
        atomic_write_json(&songs_file, &raw_clean).unwrap();

        // Resetting an auto-grouped set that has no persisted record yet is a clean no-op
        let dir2 = mk_temp_dir("pset_tl_auto_noop_reset");
        let (songs_file2, _) = seed_legacy_songs_json(&dir2);
        save_song_timeline_to_file(&songs_file2, "schism", &song_default, "bass").unwrap();
        let noop_tls = reset_preset_set_timeline_to_file(&songs_file2, "schism", &auto_set).unwrap();
        assert_eq!(noop_tls, song_default);
        let raw2: Value = serde_json::from_str(&fs::read_to_string(&songs_file2).unwrap()).unwrap();
        assert!(raw2["songs"][0].get("preset_sets").is_none());
        let _ = fs::remove_dir_all(&dir2);

        // Edit auto-grouped set again, then Save as Song default promotes it and removes empty auto stub
        save_preset_set_timeline_to_file(&songs_file, "schism", &auto_set, &edit2).unwrap();
        let promoted =
            promote_preset_set_timeline_to_song_default(&songs_file, "schism", &auto_set, &edit2)
                .unwrap();
        assert_eq!(promoted, edit2);
        let raw_promoted: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let tls_promoted = parse_song_timelines(&raw_promoted["songs"][0]);
        assert_eq!(tls_promoted.get("bass"), edit2.as_slice());
        assert!(
            raw_promoted["songs"][0]["preset_sets"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["origin"] != "auto"),
            "empty origin:'auto' stub must be removed after promote"
        );
        let sets_promoted = resolve_song_preset_sets(&raw_promoted["songs"][0], &linked);
        let auto_promoted = sets_promoted.iter().find(|s| s.id == auto_set.id).unwrap();
        assert!(auto_promoted.timeline_override.is_none());
        assert!(!preset_set_has_divergence(auto_promoted, &tls_promoted));
        // Unrelated manual set keeps its own independent override untouched
        let manual_promoted = sets_promoted.iter().find(|s| s.id == manual.id).unwrap();
        assert_eq!(manual_promoted.effective_timeline(&tls_promoted), manual_tl.as_slice());

        // Single-preset/No-effect save_song_timeline_to_file still updates Song official default directly
        let solo_edit = vec![Marker { time: 0.0, scene: 4, label: "SoloDefault".to_string() }];
        save_song_timeline_to_file(&songs_file, "schism", &solo_edit, "bass").unwrap();
        let raw_solo: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(parse_song_timelines(&raw_solo["songs"][0]).get("bass"), solo_edit.as_slice());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_resolve_song_preset_sets_rejects_mixed_or_mismatched_instruments() {
        let linked = LinkedPresets {
            bass: vec![
                mk_preset("Band - Song - Bass A", "b1", "AI Bass"),
                mk_preset("Band - Song - Bass B", "b2", "AI Bass"),
            ],
            guitar: vec![
                mk_preset("Band - Song - Guitar A", "g1", "AI Guitar"),
                mk_preset("Band - Song - Guitar B", "g2", "AI Guitar"),
            ],
        };
        let entry = json!({
            "slug": "song",
            "title": "Song",
            "preset_sets": [
                {
                    "id": "mixed",
                    "label": "Mixed Rig",
                    "instrument": "bass",
                    "members": ["b1", "g1"],
                    "origin": "manual"
                },
                {
                    "id": "wrong-inst",
                    "label": "Wrong Inst",
                    "instrument": "bass",
                    "members": ["g1", "g2"],
                    "origin": "manual"
                },
                {
                    "id": "valid-bass",
                    "label": "Valid Bass",
                    "instrument": "bass",
                    "members": ["b1", "b2"],
                    "origin": "manual"
                }
            ]
        });
        let sets = resolve_song_preset_sets(&entry, &linked);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].id, "valid-bass");
        assert_eq!(sets[0].instrument, "bass");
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
