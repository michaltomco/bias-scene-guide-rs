use crate::bias_library::{PresetInfo, ai_bank_instrument};
use crate::gp_parser::{self, SyncAnchor};
use crate::util::{atomic_write_json, norm};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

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
pub const AUDIO_MIX_EXT_PRIORITY: &[&str] = &["flac", "opus", "m4a", "mp3"];
pub const TIMELINE_INST_KEYS: &[&str] = &["bass", "guitar"];
pub const MIN_PRESET_SET_MEMBERS: usize = 2;
pub const MAX_PRESET_SET_MEMBERS: usize = 4;
pub const MAX_SCENES: i32 = 16;
pub const SUPPORTED_TAB_EXTS: &[&str] = &["gp", "gpx", "gp5", "gp4", "gp3"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabsCfg {
    pub file: String,
    pub default_part: Option<usize>,
    pub offset: f64,
    pub unroll_repeats: bool,
    pub sync_anchors: Vec<SyncAnchor>,
    pub songsterr_url: String,
}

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

#[derive(Clone, Debug, Default, PartialEq)]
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

pub const MIN_CLEAN_SPEED_PCT: u16 = 25;
pub const MAX_CLEAN_SPEED_PCT: u16 = 150;

pub fn clamp_clean_speed_pct(pct: u16) -> u16 {
    pct.clamp(MIN_CLEAN_SPEED_PCT, MAX_CLEAN_SPEED_PCT)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MasteryState {
    #[default]
    NotStarted,
    InProgress,
    Learned,
}

#[allow(dead_code)]
impl MasteryState {
    pub fn as_str(self) -> &'static str {
        match self {
            MasteryState::NotStarted => "not_started",
            MasteryState::InProgress => "in_progress",
            MasteryState::Learned => "learned",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "in_progress" | "learning" | "clean_slow" => MasteryState::InProgress,
            "learned" | "mastered" => MasteryState::Learned,
            "not_started" | "new" => MasteryState::NotStarted,
            _ => MasteryState::NotStarted,
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            MasteryState::NotStarted => MasteryState::InProgress,
            MasteryState::InProgress => MasteryState::Learned,
            MasteryState::Learned => MasteryState::NotStarted,
        }
    }

    pub fn promote_from_clean(self, speed_pct: u16) -> Self {
        if speed_pct >= 100 {
            MasteryState::Learned
        } else {
            match self {
                MasteryState::NotStarted => MasteryState::InProgress,
                MasteryState::InProgress => MasteryState::InProgress,
                MasteryState::Learned => MasteryState::Learned,
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MasteryState::NotStarted => "Not Started",
            MasteryState::InProgress => "In Progress",
            MasteryState::Learned => "Learned",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedLoop {
    pub id: String,
    pub label: String,
    pub start_s: f64,
    pub end_s: f64,
    pub start_coord: Option<LoopCoord>,
    pub end_coord: Option<LoopCoord>,
    pub mastery: MasteryState,
    pub best_clean_speed_pct: Option<u16>,
    pub practice_time_s: u64,
    pub last_practiced_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RepertoireSongSource {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub loops: Vec<SavedLoop>,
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
    pub tabs: TabsCfg,
}

#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresetSetEditorContext {
    pub existing_records: Vec<PresetSetRecord>,
    pub match_prefixes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyablePresetSet {
    pub source_song_slug: String,
    pub source_song_title: String,
    pub set_id: String,
    pub label: String,
    pub instrument: String,
    pub origin: PresetSetOrigin,
    pub member_uuids: Vec<String>,
    pub member_names: Vec<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct PlayableSong {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub linked: LinkedPresets,
    pub preset_sets: Vec<PresetSet>,
}

// === Song Picker Projection ===

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetLinkKind {
    /// Auto-matched solely by AI bank + title/prefix (not explicitly linked in `preset_links`).
    AutoMatched,
    /// Explicitly linked in `preset_links`, and unlinking would immediately re-auto-match it
    /// (linked only to this Song, belongs to an AI bank, and matches the title/prefix).
    AutoRematch,
    /// Explicitly linked in `preset_links` and safely unlinkable (non-AI bank,
    /// non-matching name, or shared across multiple Songs).
    ExplicitUnlinkable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SongPickerPresetSetRow {
    pub set: PresetSet,
    pub short_label: String,
    pub instrument_label: String,
    pub scene_count: i32,
    pub has_missing_pc: bool,
    pub member0_bank: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SongPickerPresetRow {
    pub instrument: String,
    pub instrument_label: String,
    pub preset: PresetInfo,
    pub short_label: String,
    pub has_pc: bool,
    pub link_kind: PresetLinkKind,
    /// Other Song slugs this Preset is explicitly linked to (excluding this Song).
    pub shared_song_slugs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SongPickerSongRow {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub preset_sets: Vec<SongPickerPresetSetRow>,
    pub standalone_presets: Vec<SongPickerPresetRow>,
    pub has_missing_pc: bool,
    pub has_copyable_sets: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SongPickerConnectActive {
    pub song_slug: String,
    pub preset_uuid: String,
    pub preset_name: String,
    pub instrument_label: String,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SongPickerActive<'a> {
    pub song_slug: Option<&'a str>,
    pub preset_uuid: &'a str,
    pub preset_name: &'a str,
    pub preset_bank: &'a str,
    pub preset_set_active: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SongPickerProjection {
    pub songs: Vec<SongPickerSongRow>,
    pub connect_active: Option<SongPickerConnectActive>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileFingerprint {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl FileFingerprint {
    fn of_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok();
        let len = meta.len();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some(Self {
                modified,
                len,
                dev: meta.dev(),
                ino: meta.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            Some(Self { modified, len })
        }
    }
}

struct CatalogCache {
    fingerprint: Option<FileFingerprint>,
    loaded: bool,
    raw: Value,
}

fn empty_catalog_value() -> Value {
    json!({
        "preset_links": {},
        "preset_tab_parts": {},
        "songs": []
    })
}

pub struct SongCatalog {
    songs_file: PathBuf,
    songs_dir: PathBuf,
    cache: Mutex<CatalogCache>,
    #[cfg(test)]
    read_count: std::sync::atomic::AtomicUsize,
}

impl SongCatalog {
    pub fn new(songs_file: PathBuf, songs_dir: PathBuf) -> Self {
        Self {
            songs_file,
            songs_dir,
            cache: Mutex::new(CatalogCache {
                fingerprint: None,
                loaded: false,
                raw: empty_catalog_value(),
            }),
            #[cfg(test)]
            read_count: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    fn reset_read_count(&self) {
        self.read_count
            .store(0, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    fn read_count(&self) -> usize {
        self.read_count.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn resolved_target(&self) -> PathBuf {
        fs::canonicalize(&self.songs_file).unwrap_or_else(|_| self.songs_file.clone())
    }

    fn with_raw<R>(&self, f: impl FnOnce(&Value) -> R) -> R {
        #[cfg(test)]
        self.read_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let target = self.resolved_target();
        let fp = FileFingerprint::of_path(&target);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let needs_reload = !cache.loaded || cache.fingerprint != fp;
        if needs_reload {
            match fp {
                Some(ref cur_fp) => match fs::read_to_string(&target) {
                    Ok(text) => match serde_json::from_str::<Value>(&text) {
                        Ok(val) => {
                            cache.raw = val;
                            cache.fingerprint = Some(cur_fp.clone());
                            cache.loaded = true;
                        }
                        Err(e) => {
                            eprintln!("failed to parse Song Catalog '{}': {e}", target.display());
                            if !cache.loaded {
                                cache.raw = empty_catalog_value();
                                cache.loaded = true;
                            }
                            cache.fingerprint = None;
                        }
                    },
                    Err(e) => {
                        eprintln!("failed to read Song Catalog '{}': {e}", target.display());
                        if !cache.loaded {
                            cache.raw = empty_catalog_value();
                            cache.loaded = true;
                        }
                        cache.fingerprint = None;
                    }
                },
                None => {
                    cache.raw = empty_catalog_value();
                    cache.fingerprint = None;
                    cache.loaded = true;
                }
            }
        }
        f(&cache.raw)
    }

    pub fn list_playable_songs(&self, all_presets: &[PresetInfo]) -> Vec<PlayableSong> {
        self.with_raw(|raw| {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            if let Some(songs) = raw.get("songs").and_then(|v| v.as_array()) {
                for entry in songs {
                    let slug = entry.get("slug").and_then(|v| v.as_str()).unwrap_or("");
                    if slug.is_empty() || seen.contains(slug) {
                        continue;
                    }
                    if discover_song_tracks(&self.songs_dir, entry).is_empty() {
                        continue;
                    }
                    seen.insert(slug.to_string());
                    let title = entry
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(slug)
                        .to_string();
                    let duration = entry
                        .get("duration")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    let linked = song_linked_presets(raw, entry, all_presets);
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
            if let Ok(rd) = fs::read_dir(&self.songs_dir) {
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
                    let Some(name) = child.file_name().map(|n| n.to_string_lossy().to_string())
                    else {
                        continue;
                    };
                    if seen.contains(&name) {
                        continue;
                    }
                    let synth = json!({ "slug": name });
                    if discover_song_tracks(&self.songs_dir, &synth).is_empty() {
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
        })
    }

    #[allow(dead_code)]
    pub fn list_repertoire_songs(&self) -> Vec<RepertoireSongSource> {
        self.with_raw(|raw| {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            if let Some(songs) = raw.get("songs").and_then(|v| v.as_array()) {
                for entry in songs {
                    let slug = entry.get("slug").and_then(|v| v.as_str()).unwrap_or("");
                    if slug.is_empty() || seen.contains(slug) {
                        continue;
                    }
                    if discover_song_tracks(&self.songs_dir, entry).is_empty() {
                        continue;
                    }
                    seen.insert(slug.to_string());
                    let title = entry
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(slug)
                        .to_string();
                    let duration = entry
                        .get("duration")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    let loops = parse_song_loops(entry);
                    out.push(RepertoireSongSource {
                        slug: slug.to_string(),
                        title,
                        duration,
                        loops,
                    });
                }
            }
            if let Ok(rd) = fs::read_dir(&self.songs_dir) {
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
                    let Some(name) = child.file_name().map(|n| n.to_string_lossy().to_string())
                    else {
                        continue;
                    };
                    if seen.contains(&name) {
                        continue;
                    }
                    let synth = json!({ "slug": name });
                    if discover_song_tracks(&self.songs_dir, &synth).is_empty() {
                        continue;
                    }
                    seen.insert(name.clone());
                    let title = title_case_slug(&name);
                    out.push(RepertoireSongSource {
                        slug: name,
                        title,
                        duration: 0.0,
                        loops: Vec::new(),
                    });
                }
            }
            out
        })
    }

    /// Computes the full Song Picker view model in a single locked catalog read.
    pub fn song_picker_projection(
        &self,
        all_presets: &[PresetInfo],
        pc_map: &HashMap<String, u8>,
        active: SongPickerActive<'_>,
    ) -> SongPickerProjection {
        self.with_raw(|raw| {
            let preset_links = raw.get("preset_links").and_then(|v| v.as_object());
            let linked_slugs_for = |uuid: &str| -> Vec<String> {
                preset_links
                    .and_then(|m| m.get(uuid))
                    .map(parse_preset_link_slugs)
                    .unwrap_or_default()
            };

            let mut songs_with_sets: HashSet<String> = HashSet::new();
            let mut seen_catalog: HashSet<String> = HashSet::new();
            let mut songs_out: Vec<SongPickerSongRow> = Vec::new();
            let mut seen_playable: HashSet<String> = HashSet::new();

            if let Some(songs) = raw.get("songs").and_then(|v| v.as_array()) {
                for entry in songs {
                    let slug = entry
                        .get("slug")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if slug.is_empty() || !seen_catalog.insert(slug.to_string()) {
                        continue;
                    }
                    let linked = song_linked_presets(raw, entry, all_presets);
                    let preset_sets = resolve_song_preset_sets(entry, &linked);
                    if !preset_sets.is_empty() {
                        songs_with_sets.insert(slug.to_string());
                    }
                    if discover_song_tracks(&self.songs_dir, entry).is_empty() {
                        continue;
                    }
                    seen_playable.insert(slug.to_string());
                    let title = entry
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(slug)
                        .to_string();
                    let duration = entry
                        .get("duration")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    let prefixes = song_match_prefixes(entry);
                    let setups = partition_song_setups(&linked, &preset_sets);

                    let mut has_missing_pc = false;
                    let mut set_rows = Vec::with_capacity(setups.sets.len());
                    for pset in setups.sets {
                        let inst_lbl = if pset.instrument == "guitar" {
                            "Guitar"
                        } else {
                            "Bass"
                        };
                        let short_label = preset_short_label(&pset.label, &title, &prefixes);
                        let set_missing_pc = pset.has_missing_pc(pc_map);
                        if set_missing_pc {
                            has_missing_pc = true;
                        }
                        let member0_bank = linked
                            .get(&pset.instrument)
                            .iter()
                            .find(|p| {
                                pset.member_uuids.first().map(|u| u.as_str())
                                    == Some(p.uuid.as_str())
                            })
                            .map(|p| p.bank.clone())
                            .unwrap_or_else(|| {
                                if pset.instrument == "guitar" {
                                    "AI Guitar".to_string()
                                } else {
                                    "AI Bass".to_string()
                                }
                            });
                        let scene_count = pset.scene_count();
                        set_rows.push(SongPickerPresetSetRow {
                            set: pset,
                            short_label,
                            instrument_label: inst_lbl.to_string(),
                            scene_count,
                            has_missing_pc: set_missing_pc,
                            member0_bank,
                        });
                    }

                    let mut standalone_presets = Vec::with_capacity(
                        setups.standalone_bass.len() + setups.standalone_guitar.len(),
                    );
                    for (ik, pinfo) in setups
                        .standalone_bass
                        .into_iter()
                        .map(|p| ("bass", p))
                        .chain(setups.standalone_guitar.into_iter().map(|p| ("guitar", p)))
                    {
                        let inst_lbl = if ik == "guitar" { "Guitar" } else { "Bass" };
                        let short_label = preset_short_label(&pinfo.name, &title, &prefixes);
                        let has_pc = pc_map.contains_key(&pinfo.uuid);
                        if !has_pc {
                            has_missing_pc = true;
                        }
                        let linked_slugs = linked_slugs_for(&pinfo.uuid);
                        let is_explicit = linked_slugs.iter().any(|s| s == slug);
                        let shared_song_slugs: Vec<String> = linked_slugs
                            .iter()
                            .filter(|s| s.as_str() != slug)
                            .cloned()
                            .collect();
                        let link_kind = if !is_explicit {
                            PresetLinkKind::AutoMatched
                        } else if linked_slugs.len() == 1
                            && linked_slugs[0] == slug
                            && ai_bank_instrument(&pinfo.bank).is_some()
                            && extract_preset_model_suffix(&pinfo.name, &title, &prefixes).is_some()
                        {
                            PresetLinkKind::AutoRematch
                        } else {
                            PresetLinkKind::ExplicitUnlinkable
                        };
                        standalone_presets.push(SongPickerPresetRow {
                            instrument: ik.to_string(),
                            instrument_label: inst_lbl.to_string(),
                            preset: pinfo,
                            short_label,
                            has_pc,
                            link_kind,
                            shared_song_slugs,
                        });
                    }

                    songs_out.push(SongPickerSongRow {
                        slug: slug.to_string(),
                        title,
                        duration,
                        preset_sets: set_rows,
                        standalone_presets,
                        has_missing_pc,
                        has_copyable_sets: false,
                    });
                }
            }

            if let Ok(rd) = fs::read_dir(&self.songs_dir) {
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
                    let Some(name) = child.file_name().map(|n| n.to_string_lossy().to_string())
                    else {
                        continue;
                    };
                    if seen_playable.contains(&name) {
                        continue;
                    }
                    let synth = json!({ "slug": name });
                    if discover_song_tracks(&self.songs_dir, &synth).is_empty() {
                        continue;
                    }
                    seen_playable.insert(name.clone());
                    let title = title_case_slug(&name);
                    songs_out.push(SongPickerSongRow {
                        slug: name,
                        title,
                        duration: 0.0,
                        preset_sets: Vec::new(),
                        standalone_presets: Vec::new(),
                        has_missing_pc: false,
                        has_copyable_sets: false,
                    });
                }
            }

            let sets_song_count = songs_with_sets.len();
            for row in &mut songs_out {
                row.has_copyable_sets = sets_song_count >= 2
                    || (sets_song_count == 1 && !songs_with_sets.contains(&row.slug));
            }

            let connect_active = active
                .song_slug
                .filter(|s| !s.is_empty())
                .and_then(|cur_slug| {
                    if active.preset_set_active || active.preset_uuid.is_empty() {
                        return None;
                    }
                    let already_linked = linked_slugs_for(active.preset_uuid)
                        .iter()
                        .any(|s| s == cur_slug);
                    if already_linked {
                        return None;
                    }
                    let inst_lbl = if infer_instrument_from_bank(active.preset_bank) == "guitar" {
                        "Guitar"
                    } else {
                        "Bass"
                    };
                    Some(SongPickerConnectActive {
                        song_slug: cur_slug.to_string(),
                        preset_uuid: active.preset_uuid.to_string(),
                        preset_name: active.preset_name.to_string(),
                        instrument_label: inst_lbl.to_string(),
                    })
                });

            SongPickerProjection {
                songs: songs_out,
                connect_active,
            }
        })
    }

    pub fn load_song_by_slug(
        &self,
        slug: &str,
        all_presets: &[PresetInfo],
        default_inst: &str,
    ) -> Option<SongInfo> {
        if slug.is_empty() {
            return None;
        }
        self.with_raw(|raw| {
            let found = raw.get("songs").and_then(|v| v.as_array()).and_then(|arr| {
                arr.iter()
                    .find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug))
            });
            let synth = json!({ "slug": slug, "title": title_case_slug(slug), "duration": 0.0 });
            let entry = found.unwrap_or(&synth);
            let tracks = discover_song_tracks(&self.songs_dir, entry);
            if tracks.is_empty() {
                return None;
            }
            let duration = entry
                .get("duration")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let timelines = parse_song_timelines(entry);
            let loops = parse_song_loops(entry);
            let linked = song_linked_presets(raw, entry, all_presets);
            let preset_sets = resolve_song_preset_sets(entry, &linked);
            let tabs = parse_song_tabs_cfg(raw, slug);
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
        })
    }

    #[cfg(test)]
    pub fn song_loops(&self, slug: &str) -> Vec<SavedLoop> {
        self.with_raw(|raw| {
            find_song_entry(raw, slug)
                .ok()
                .map(parse_song_loops)
                .unwrap_or_default()
        })
    }

    #[cfg(test)]
    pub fn song_timelines(&self, slug: &str) -> Option<Timelines> {
        self.with_raw(|raw| find_song_entry(raw, slug).ok().map(parse_song_timelines))
    }

    #[cfg(test)]
    pub fn song_preset_sets(&self, slug: &str, all_presets: &[PresetInfo]) -> Vec<PresetSet> {
        self.with_raw(|raw| {
            let Ok(entry) = find_song_entry(raw, slug) else {
                return Vec::new();
            };
            let linked = song_linked_presets(raw, entry, all_presets);
            resolve_song_preset_sets(entry, &linked)
        })
    }

    #[cfg(test)]
    pub fn copyable_preset_sets(
        &self,
        target_slug: &str,
        all_presets: &[PresetInfo],
    ) -> Vec<CopyablePresetSet> {
        self.with_raw(|raw| collect_copyable_preset_sets(raw, target_slug, all_presets))
    }

    pub fn preset_linked_songs(&self, preset_uuid: &str) -> Vec<String> {
        let uuid = preset_uuid.trim();
        if uuid.is_empty() {
            return Vec::new();
        }
        self.with_raw(|raw| {
            raw.get("preset_links")
                .and_then(|v| v.as_object())
                .and_then(|m| m.get(uuid))
                .map(parse_preset_link_slugs)
                .unwrap_or_default()
        })
    }

    #[cfg(test)]
    fn song_match_prefixes(&self, slug: &str) -> Vec<String> {
        self.with_raw(|raw| {
            find_song_entry(raw, slug)
                .ok()
                .map(song_match_prefixes)
                .unwrap_or_default()
        })
    }

    #[cfg(test)]
    pub fn linked_presets(&self, slug: &str, all_presets: &[PresetInfo]) -> LinkedPresets {
        if slug.is_empty() {
            return LinkedPresets::default();
        }
        self.with_raw(|raw| {
            let synth = json!({ "slug": slug, "title": title_case_slug(slug) });
            let entry = find_song_entry(raw, slug).ok().unwrap_or(&synth);
            song_linked_presets(raw, entry, all_presets)
        })
    }

    #[cfg(test)]
    fn preset_set_editor_context(&self, slug: &str) -> PresetSetEditorContext {
        self.with_raw(|raw| {
            let Ok(entry) = find_song_entry(raw, slug) else {
                return PresetSetEditorContext::default();
            };
            PresetSetEditorContext {
                existing_records: parse_song_preset_sets(entry),
                match_prefixes: song_match_prefixes(entry),
            }
        })
    }

    pub fn song_ids_for_preset(
        &self,
        preset_name: &str,
        preset_uuid: &str,
        preset_bank: &str,
    ) -> Vec<String> {
        self.with_raw(|raw| {
            song_ids_for_preset_in_value(raw, preset_name, preset_uuid, preset_bank)
        })
    }

    #[cfg(test)]
    pub fn find_song_for_preset(
        &self,
        preset_name: &str,
        preset_uuid: &str,
        preset_bank: &str,
        all_presets: &[PresetInfo],
        preferred_slug: Option<&str>,
    ) -> Option<SongInfo> {
        let candidates = self.song_ids_for_preset(preset_name, preset_uuid, preset_bank);
        let inst = infer_instrument_from_bank(preset_bank);
        if let Some(pref) = preferred_slug.filter(|s| !s.is_empty())
            && candidates.iter().any(|c| c == pref)
            && let Some(info) = self.load_song_by_slug(pref, all_presets, inst)
        {
            return Some(info);
        }
        for slug in candidates {
            if let Some(info) = self.load_song_by_slug(&slug, all_presets, inst) {
                return Some(info);
            }
        }
        None
    }

    fn mutate_locked<R>(
        &self,
        create_if_missing: bool,
        f: impl FnOnce(&mut Value) -> io::Result<(R, bool)>,
    ) -> io::Result<R> {
        let target = self.resolved_target();
        let fp = FileFingerprint::of_path(&target);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let needs_reload = !cache.loaded || cache.fingerprint != fp;
        let base = if needs_reload {
            if create_if_missing && !target.exists() {
                empty_catalog_value()
            } else {
                let text = fs::read_to_string(&target)?;
                serde_json::from_str::<Value>(&text)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
            }
        } else {
            cache.raw.clone()
        };
        let mut staged = base.clone();
        let (result, dirty) = f(&mut staged)?;
        if !dirty {
            if needs_reload {
                cache.raw = base;
                cache.fingerprint = fp;
                cache.loaded = true;
            }
            return Ok(result);
        }
        atomic_write_json(&target, &staged)?;
        let new_fp = FileFingerprint::of_path(&target);
        cache.raw = staged;
        cache.fingerprint = new_fp;
        cache.loaded = true;
        Ok(result)
    }

    fn mutate<R>(
        &mut self,
        create_if_missing: bool,
        f: impl FnOnce(&mut Value) -> io::Result<(R, bool)>,
    ) -> io::Result<R> {
        self.mutate_locked(create_if_missing, f)
    }

    #[allow(dead_code)]
    pub fn cycle_loop_mastery(&self, slug: &str, loop_id: &str) -> Result<MasteryState, String> {
        self.mutate_locked(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut loops = parse_song_loops(entry);
            let Some(slot) = loops.iter_mut().find(|l| l.id == loop_id) else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Loop '{loop_id}' not found on song '{slug}'."),
                ));
            };
            let next = slot.mastery.cycle_next();
            slot.mastery = next;
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("loops".to_string(), serialize_loops(&loops));
            }
            Ok((next, true))
        })
        .map_err(|e| e.to_string())
    }

    pub fn link_preset_to_song(&mut self, preset_uuid: &str, slug: &str) -> io::Result<()> {
        let uuid = preset_uuid.trim();
        let slug = slug.trim();
        if uuid.is_empty() || slug.is_empty() {
            return Ok(());
        }
        self.mutate(true, |raw| {
            let link_dirty = add_preset_link_in_value(raw, uuid, slug);
            let song_dirty = ensure_song_entry_in_value(raw, slug);
            Ok(((), link_dirty || song_dirty))
        })
    }

    pub fn unlink_preset_from_song(&mut self, preset_uuid: &str, slug: &str) -> io::Result<bool> {
        let uuid = preset_uuid.trim();
        let slug = slug.trim();
        if uuid.is_empty() || slug.is_empty() {
            return Ok(false);
        }
        if !self.resolved_target().exists() {
            return Ok(false);
        }
        self.mutate(false, |raw| {
            let Some(links) = raw.get_mut("preset_links").and_then(|v| v.as_object_mut()) else {
                return Ok((false, false));
            };
            let Some(val) = links.get(uuid) else {
                return Ok((false, false));
            };
            let mut slugs = parse_preset_link_slugs(val);
            let before = slugs.len();
            slugs.retain(|s| s != slug);
            if slugs.len() == before {
                return Ok((false, false));
            }
            if slugs.is_empty() {
                links.remove(uuid);
            } else {
                links.insert(uuid.to_string(), json!(slugs));
            }
            Ok((true, true))
        })
    }

    pub fn create_manual_preset_set(
        &mut self,
        slug: &str,
        label: &str,
        instrument: &str,
        member_uuids: &[String],
        all_presets: &[PresetInfo],
    ) -> Result<PresetSetRecord, String> {
        let (clean_label, clean_inst, clean_members) =
            validate_manual_preset_set(label, instrument, member_uuids)
                .map_err(|e| e.to_string())?;
        validate_preset_set_member_instruments(&clean_inst, &clean_members, all_presets)
            .map_err(|e| e.to_string())?;
        let has_playable_folder = !slug.is_empty()
            && !slug.contains('/')
            && !slug.contains('\\')
            && slug != "."
            && slug != ".."
            && !discover_song_tracks(&self.songs_dir, &json!({ "slug": slug })).is_empty();
        self.mutate(has_playable_folder, |raw| {
            if has_playable_folder {
                ensure_song_entry_in_value(raw, slug);
            }
            let entry = find_song_entry_mut(raw, slug)?;
            let mut records = parse_song_preset_sets(entry);
            check_manual_preset_set_conflicts(&records, None, &clean_members)?;
            let rec = PresetSetRecord {
                id: generate_preset_set_id(&records),
                label: clean_label,
                instrument: clean_inst,
                members: clean_members.clone(),
                origin: PresetSetOrigin::Manual,
                timeline: None,
            };
            records.push(rec.clone());
            if let Some(obj) = entry.as_object_mut() {
                let prev_by_id = parse_prev_preset_sets_by_id(obj);
                write_preset_sets_into_song_obj(obj, &records, &prev_by_id);
            }
            for uuid in &clean_members {
                add_preset_link_in_value(raw, uuid, slug);
            }
            Ok((rec, true))
        })
        .map_err(|e| e.to_string())
    }

    pub fn update_manual_preset_set(
        &mut self,
        slug: &str,
        set_id: &str,
        label: &str,
        instrument: &str,
        member_uuids: &[String],
        all_presets: &[PresetInfo],
    ) -> Result<PresetSetRecord, String> {
        let (clean_label, clean_inst, clean_members) =
            validate_manual_preset_set(label, instrument, member_uuids)
                .map_err(|e| e.to_string())?;
        validate_preset_set_member_instruments(&clean_inst, &clean_members, all_presets)
            .map_err(|e| e.to_string())?;
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut records = parse_song_preset_sets(entry);
            let idx = records
                .iter()
                .position(|r| r.id == set_id && r.origin == PresetSetOrigin::Manual)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("Manual Preset Set '{set_id}' not found on song '{slug}'."),
                    )
                })?;
            check_manual_preset_set_conflicts(&records, Some(set_id), &clean_members)?;
            records[idx].label = clean_label;
            records[idx].instrument = clean_inst;
            records[idx].members = clean_members.clone();
            let updated = records[idx].clone();
            if let Some(obj) = entry.as_object_mut() {
                let prev_by_id = parse_prev_preset_sets_by_id(obj);
                write_preset_sets_into_song_obj(obj, &records, &prev_by_id);
            }
            for uuid in &clean_members {
                add_preset_link_in_value(raw, uuid, slug);
            }
            Ok((updated, true))
        })
        .map_err(|e| e.to_string())
    }

    pub fn delete_manual_preset_set(&mut self, slug: &str, set_id: &str) -> Result<(), String> {
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut records = parse_song_preset_sets(entry);
            let before = records.len();
            records.retain(|r| !(r.id == set_id && r.origin == PresetSetOrigin::Manual));
            let dirty = records.len() != before;
            if dirty && let Some(obj) = entry.as_object_mut() {
                let prev_by_id = parse_prev_preset_sets_by_id(obj);
                write_preset_sets_into_song_obj(obj, &records, &prev_by_id);
            }
            Ok(((), dirty))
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
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            if let Some(obj) = entry.as_object_mut() {
                write_timeline_into_song_obj(obj, instrument, &sorted);
            }
            Ok((sorted, true))
        })
    }

    pub fn save_preset_set_timeline(
        &mut self,
        slug: &str,
        set: &PresetSet,
        markers: &[Marker],
    ) -> io::Result<Vec<Marker>> {
        let sorted = sort_markers(markers);
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut records = parse_song_preset_sets(entry);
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
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Manual Preset Set '{}' not found on song '{slug}'.", set.id),
                ));
            }
            if let Some(obj) = entry.as_object_mut() {
                let prev_by_id = parse_prev_preset_sets_by_id(obj);
                write_preset_sets_into_song_obj(obj, &records, &prev_by_id);
            }
            Ok((sorted, true))
        })
    }

    pub fn reset_preset_set_timeline(
        &mut self,
        slug: &str,
        set: &PresetSet,
    ) -> io::Result<Vec<Marker>> {
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let modified = clear_preset_set_timeline_override(entry, set);
            let default_markers = parse_song_timelines(entry).get(&set.instrument).to_vec();
            Ok((default_markers, modified))
        })
    }

    pub fn promote_preset_set_timeline_to_song_default(
        &mut self,
        slug: &str,
        set: &PresetSet,
        markers: &[Marker],
    ) -> io::Result<Vec<Marker>> {
        let sorted = sort_markers(markers);
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            if let Some(obj) = entry.as_object_mut() {
                write_timeline_into_song_obj(obj, &set.instrument, &sorted);
            }
            clear_preset_set_timeline_override(entry, set);
            Ok((sorted, true))
        })
    }

    pub fn add_song_loop(
        &mut self,
        slug: &str,
        mut loop_item: SavedLoop,
    ) -> io::Result<Vec<SavedLoop>> {
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut loops = parse_song_loops(entry);
            if loop_item.id.trim().is_empty() || loops.iter().any(|l| l.id == loop_item.id) {
                loop_item.id = generate_loop_id(&loops);
            }
            loops.push(loop_item);
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("loops".to_string(), serialize_loops(&loops));
            }
            Ok((loops, true))
        })
    }

    pub fn update_song_loop(
        &mut self,
        slug: &str,
        updated: SavedLoop,
    ) -> io::Result<Vec<SavedLoop>> {
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut loops = parse_song_loops(entry);
            let Some(slot) = loops.iter_mut().find(|l| l.id == updated.id) else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Loop '{}' not found on song '{slug}'.", updated.id),
                ));
            };
            *slot = updated;
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("loops".to_string(), serialize_loops(&loops));
            }
            Ok((loops, true))
        })
    }

    pub fn delete_song_loop(&mut self, slug: &str, loop_id: &str) -> io::Result<Vec<SavedLoop>> {
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut loops = parse_song_loops(entry);
            let before = loops.len();
            loops.retain(|l| l.id != loop_id);
            let dirty = loops.len() != before;
            if dirty && let Some(obj) = entry.as_object_mut() {
                obj.insert("loops".to_string(), serialize_loops(&loops));
            }
            Ok((loops, dirty))
        })
    }

    pub fn song_tabs_cfg(&self, slug: &str) -> TabsCfg {
        self.with_raw(|raw| parse_song_tabs_cfg(raw, slug))
    }

    pub fn preferred_tabs_part(&self, song_slug: &str, preset_or_set_key: &str) -> Option<usize> {
        if preset_or_set_key.is_empty() {
            return None;
        }
        self.with_raw(|raw| {
            let parts = raw.get("preset_tab_parts")?.as_object()?;
            if !song_slug.is_empty()
                && let Some(idx) = parts
                    .get(song_slug)
                    .and_then(|v| v.as_object())
                    .and_then(|m| m.get(preset_or_set_key))
                    .and_then(|v| v.as_u64())
            {
                return Some(idx as usize);
            }
            parts
                .get(preset_or_set_key)
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
        })
    }

    pub fn select_tabs_part(
        &mut self,
        slug: &str,
        preset_or_set_key: Option<&str>,
        part_idx: usize,
    ) -> io::Result<()> {
        if let Some(key) = preset_or_set_key {
            let trimmed = key.trim();
            if trimmed.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Preset or Preset Set key cannot be empty.",
                ));
            }
            self.mutate(false, |raw| {
                let _ = find_song_entry(raw, slug)?;
                if !raw
                    .get("preset_tab_parts")
                    .map(|v| v.is_object())
                    .unwrap_or(false)
                {
                    raw["preset_tab_parts"] = json!({});
                }
                let root_parts = raw
                    .get_mut("preset_tab_parts")
                    .and_then(|v| v.as_object_mut())
                    .expect("preset_tab_parts object");
                if !root_parts.get(slug).map(|v| v.is_object()).unwrap_or(false) {
                    root_parts.insert(slug.to_string(), json!({}));
                }
                let song_parts = root_parts
                    .get_mut(slug)
                    .and_then(|v| v.as_object_mut())
                    .expect("per-song preset_tab_parts object");
                let dirty =
                    song_parts.get(trimmed).and_then(|v| v.as_u64()) != Some(part_idx as u64);
                if dirty {
                    song_parts.insert(trimmed.to_string(), json!(part_idx));
                }
                Ok(((), dirty))
            })
        } else {
            self.mutate(false, |raw| {
                let entry = find_song_entry_mut(raw, slug)?;
                let mut tc = parse_tabs_from_entry(entry);
                let dirty = tc.default_part != Some(part_idx);
                if dirty {
                    tc.default_part = Some(part_idx);
                    if let Some(obj) = entry.as_object_mut() {
                        write_tabs_into_song_obj(obj, &tc);
                    }
                }
                Ok(((), dirty))
            })
        }
    }

    fn mutate_tabs(
        &mut self,
        slug: &str,
        f: impl FnOnce(&mut TabsCfg) -> bool,
    ) -> io::Result<TabsCfg> {
        self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut tc = parse_tabs_from_entry(entry);
            let dirty = f(&mut tc);
            if dirty && let Some(obj) = entry.as_object_mut() {
                write_tabs_into_song_obj(obj, &tc);
            }
            Ok((tc, dirty))
        })
    }

    #[allow(dead_code)] // Retained for sync-anchor/unroll persistence and calibration tests.
    pub fn upsert_sync_anchor(&mut self, slug: &str, anchor: SyncAnchor) -> io::Result<TabsCfg> {
        let normalized = SyncAnchor {
            bar: anchor.bar,
            pass: anchor.pass.max(1),
            time: (anchor.time * 100.0).round() / 100.0,
        };
        self.mutate_tabs(slug, |tc| {
            if let Some(existing) = tc
                .sync_anchors
                .iter_mut()
                .find(|a| a.bar == normalized.bar && a.pass == normalized.pass)
            {
                *existing = normalized;
            } else {
                tc.sync_anchors.push(normalized);
            }
            tc.sync_anchors.sort_by_key(|a| (a.bar, a.pass));
            true
        })
    }

    #[allow(dead_code)] // Retained for sync-anchor/unroll persistence and calibration tests.
    pub fn remove_sync_anchor(&mut self, slug: &str, bar: i32, pass: i32) -> io::Result<TabsCfg> {
        let target_pass = pass.max(1);
        self.mutate_tabs(slug, |tc| {
            let before = tc.sync_anchors.len();
            tc.sync_anchors
                .retain(|a| !(a.bar == bar && a.pass == target_pass));
            tc.sync_anchors.len() != before
        })
    }

    pub fn song_track_paths(&self, slug: &str) -> BTreeMap<String, PathBuf> {
        self.with_raw(|raw| {
            let synth = json!({ "slug": slug });
            let entry = find_song_entry(raw, slug).unwrap_or(&synth);
            discover_song_tracks(&self.songs_dir, entry)
                .into_iter()
                .map(|(k, v)| (k, PathBuf::from(v)))
                .collect()
        })
    }

    /// Returns `true` when the Song's active `full` Audio Mix is a lossless `.flac` file.
    #[allow(dead_code)] // Reused by Song Bundle import conflict checks and lossy re-separate guards.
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

    pub fn apply_tabs_calibration(
        &mut self,
        slug: &str,
        offset: f64,
        sync_anchors: Vec<SyncAnchor>,
        default_part: Option<usize>,
    ) -> io::Result<TabsCfg> {
        let off = (offset * 100.0).round() / 100.0;
        let mut dedup: BTreeMap<(i32, i32), SyncAnchor> = BTreeMap::new();
        for a in sync_anchors {
            if !a.time.is_finite() {
                continue;
            }
            let norm_a = SyncAnchor {
                bar: a.bar,
                pass: a.pass.max(1),
                time: (a.time * 100.0).round() / 100.0,
            };
            dedup.insert((norm_a.bar, norm_a.pass), norm_a);
        }
        let normalized: Vec<SyncAnchor> = dedup.into_values().collect();
        self.mutate_tabs(slug, |tc| {
            let mut dirty = false;
            if (tc.offset - off).abs() >= 1e-4 {
                tc.offset = off;
                dirty = true;
            }
            if tc.sync_anchors != normalized {
                tc.sync_anchors = normalized.clone();
                dirty = true;
            }
            if let Some(dp) = default_part
                && tc.default_part != Some(dp)
            {
                tc.default_part = Some(dp);
                dirty = true;
            }
            dirty
        })
    }

    pub fn update_tabs_offset(&mut self, slug: &str, offset: f64) -> io::Result<TabsCfg> {
        let off = (offset * 100.0).round() / 100.0;
        self.mutate_tabs(slug, |tc| {
            if (tc.offset - off).abs() < 1e-4 {
                false
            } else {
                tc.offset = off;
                true
            }
        })
    }

    #[allow(dead_code)] // Retained for sync-anchor/unroll persistence and calibration tests.
    pub fn update_tabs_unroll_repeats(&mut self, slug: &str, unroll: bool) -> io::Result<TabsCfg> {
        self.mutate_tabs(slug, |tc| {
            if tc.unroll_repeats == unroll {
                false
            } else {
                tc.unroll_repeats = unroll;
                true
            }
        })
    }

    pub fn tab_file_path(&self, rel_file: &str) -> PathBuf {
        self.songs_dir.join(rel_file)
    }

    pub fn import_song_tab_file(&mut self, slug: &str, src_path: &Path) -> Result<TabsCfg, String> {
        if slug.is_empty()
            || slug.contains('/')
            || slug.contains('\\')
            || slug == "."
            || slug == ".."
        {
            return Err(format!("Invalid song slug: '{}'", slug));
        }
        let ext = src_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !SUPPORTED_TAB_EXTS.contains(&ext.as_str()) {
            return Err(format!("Unsupported file type: .{}", ext));
        }
        let song_exists = self.with_raw(|raw| find_song_entry(raw, slug).is_ok());
        if !song_exists {
            return Err(format!("Song '{}' not found in songs.json.", slug));
        }
        // Validate file before touching the destination directory
        gp_parser::parse_tab_file(src_path)?;

        let dest_dir = self.songs_dir.join(slug);
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        let dest = dest_dir.join(format!("tab.{}", ext));
        let prev_bytes = if dest.is_file() {
            Some(fs::read(&dest).map_err(|e| e.to_string())?)
        } else {
            None
        };
        fs::copy(src_path, &dest).map_err(|e| e.to_string())?;

        let rel = format!("{}/tab.{}", slug, ext);
        let save_res = self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut tc = parse_tabs_from_entry(entry);
            let dirty = tc.file != rel;
            if dirty {
                tc.file = rel.clone();
                if let Some(obj) = entry.as_object_mut() {
                    write_tabs_into_song_obj(obj, &tc);
                }
            }
            Ok((tc, dirty))
        });
        let updated = match save_res {
            Ok(tc) => tc,
            Err(e) => {
                // Roll back the destination file so disk matches the unchanged catalog
                let rollback_err = match prev_bytes {
                    Some(bytes) => fs::write(&dest, bytes).err(),
                    None => fs::remove_file(&dest).err(),
                };
                if let Some(rb_err) = rollback_err {
                    eprintln!(
                        "failed to roll back tab file '{}' after catalog save error: {rb_err}",
                        dest.display()
                    );
                    return Err(format!(
                        "{e} (rollback failed for '{}': {rb_err})",
                        dest.display()
                    ));
                }
                return Err(e.to_string());
            }
        };

        // Remove any superseded tab.<other_ext> files only after catalog commit succeeds
        match fs::read_dir(&dest_dir) {
            Ok(rd) => {
                for ent in rd.flatten() {
                    let p = ent.path();
                    if p == dest {
                        continue;
                    }
                    if p.file_stem().and_then(|s| s.to_str()) == Some("tab")
                        && let Some(ex) = p.extension().and_then(|s| s.to_str())
                        && SUPPORTED_TAB_EXTS.contains(&ex.to_ascii_lowercase().as_str())
                        && let Err(re) = fs::remove_file(&p)
                    {
                        eprintln!(
                            "failed to remove superseded tab file '{}': {re}",
                            p.display()
                        );
                    }
                }
            }
            Err(re) => {
                eprintln!(
                    "failed to read '{}' for superseded tab cleanup: {re}",
                    dest_dir.display()
                );
            }
        }
        Ok(updated)
    }

    pub fn remove_song_tab_file(&mut self, slug: &str) -> io::Result<TabsCfg> {
        let (updated, old_rel) = self.mutate(false, |raw| {
            let entry = find_song_entry_mut(raw, slug)?;
            let mut tc = parse_tabs_from_entry(entry);
            let old_rel = std::mem::take(&mut tc.file);
            let dirty = !old_rel.is_empty();
            if dirty && let Some(obj) = entry.as_object_mut() {
                write_tabs_into_song_obj(obj, &tc);
            }
            Ok(((tc, old_rel), dirty))
        })?;
        if !old_rel.is_empty()
            && let (Ok(root), Ok(target)) = (
                fs::canonicalize(&self.songs_dir),
                fs::canonicalize(self.songs_dir.join(&old_rel)),
            )
            && target.starts_with(&root)
            && target.is_file()
            && let Err(re) = fs::remove_file(&target)
        {
            eprintln!("failed to remove tab file '{}': {re}", target.display());
        }
        Ok(updated)
    }
}

fn parse_tabs_from_entry(entry: &Value) -> TabsCfg {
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
            let pass_num = item
                .get("pass")
                .and_then(|v| v.as_i64())
                .unwrap_or(1)
                .max(1) as i32;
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
        songsterr_url: raw
            .get("songsterr_url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_string(),
    }
}

fn parse_song_tabs_cfg(raw: &Value, slug: &str) -> TabsCfg {
    if slug.is_empty() {
        return TabsCfg::default();
    }
    find_song_entry(raw, slug)
        .ok()
        .map(parse_tabs_from_entry)
        .unwrap_or_default()
}

fn clean_tabs_value(tcfg: &TabsCfg) -> Option<Value> {
    let mut map = Map::new();
    if !tcfg.file.is_empty() {
        map.insert("file".to_string(), json!(tcfg.file));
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
    let songsterr = tcfg.songsterr_url.trim();
    if !songsterr.is_empty() {
        map.insert("songsterr_url".to_string(), json!(songsterr));
    }
    if map.is_empty() {
        None
    } else {
        Some(Value::Object(map))
    }
}

fn write_tabs_into_song_obj(obj: &mut Map<String, Value>, tcfg: &TabsCfg) {
    const KNOWN_KEYS: &[&str] = &[
        "file",
        "default_part",
        "offset",
        "unroll_repeats",
        "sync_anchors",
        "songsterr_url",
    ];
    let mut map = obj
        .get("tabs")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    for k in KNOWN_KEYS {
        map.remove(*k);
    }
    if let Some(Value::Object(known)) = clean_tabs_value(tcfg) {
        for (k, v) in known {
            map.insert(k, v);
        }
    }
    let songsterr = tcfg.songsterr_url.trim();
    if !songsterr.is_empty() {
        map.insert("songsterr_url".to_string(), json!(songsterr));
    }
    if map.is_empty() {
        obj.remove("tabs");
    } else {
        obj.insert("tabs".to_string(), Value::Object(map));
    }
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

fn parse_song_preset_sets(entry: &Value) -> Vec<PresetSetRecord> {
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

fn resolve_song_preset_sets(entry: &Value, linked: &LinkedPresets) -> Vec<PresetSet> {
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
        type SeriesGroupKey = (String, String, usize);
        type SeriesGroupEntry<'a> = (usize, String, &'a PresetInfo);
        let mut groups: BTreeMap<SeriesGroupKey, Vec<SeriesGroupEntry<'_>>> = BTreeMap::new();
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
        a.instrument.cmp(&b.instrument).then_with(|| {
            a.label
                .to_ascii_lowercase()
                .cmp(&b.label.to_ascii_lowercase())
        })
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
) -> io::Result<(String, String, Vec<String>)> {
    let clean_label = label.trim().to_string();
    if clean_label.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Preset Set name is required.",
        ));
    }
    let clean_inst = instrument.trim().to_ascii_lowercase();
    if !TIMELINE_INST_KEYS.contains(&clean_inst.as_str()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid instrument '{instrument}'; expected bass or guitar."),
        ));
    }
    let mut clean_members = Vec::with_capacity(members.len());
    let mut seen = HashSet::new();
    for raw in members {
        let uuid = raw.trim();
        if uuid.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Preset Set member UUID cannot be empty.",
            ));
        }
        if !seen.insert(uuid.to_string()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Preset Set cannot contain duplicate Presets.",
            ));
        }
        clean_members.push(uuid.to_string());
    }
    if !(MIN_PRESET_SET_MEMBERS..=MAX_PRESET_SET_MEMBERS).contains(&clean_members.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Preset Set must contain {MIN_PRESET_SET_MEMBERS}–{MAX_PRESET_SET_MEMBERS} Presets (got {}).",
                clean_members.len()
            ),
        ));
    }
    Ok((clean_label, clean_inst, clean_members))
}

fn preset_effective_instrument(bank: &str) -> &'static str {
    ai_bank_instrument(bank).unwrap_or_else(|| infer_instrument_from_bank(bank))
}

fn validate_preset_set_member_instruments(
    instrument: &str,
    members: &[String],
    all_presets: &[PresetInfo],
) -> io::Result<()> {
    for u in members {
        if let Some(p) = all_presets.iter().find(|p| &p.uuid == u) {
            let p_inst = preset_effective_instrument(&p.bank);
            if p_inst != instrument {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Preset '{}' belongs to {p_inst}, not {instrument}.", p.name),
                ));
            }
        }
    }
    Ok(())
}

fn check_members_against_claimed(claimed: &HashSet<&str>, members: &[String]) -> io::Result<()> {
    for m in members {
        if claimed.contains(m.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Preset '{m}' already belongs to another manual Preset Set."),
            ));
        }
    }
    Ok(())
}

fn check_manual_preset_set_conflicts(
    existing: &[PresetSetRecord],
    exclude_id: Option<&str>,
    members: &[String],
) -> io::Result<()> {
    let claimed: HashSet<&str> = existing
        .iter()
        .filter(|r| r.origin == PresetSetOrigin::Manual && exclude_id != Some(r.id.as_str()))
        .flat_map(|r| r.members.iter().map(|m| m.as_str()))
        .collect();
    check_members_against_claimed(&claimed, members)
}

fn merge_preset_set_record_object(
    rec: &PresetSetRecord,
    existing: Option<&Map<String, Value>>,
) -> Value {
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

fn find_song_entry<'a>(raw: &'a Value, slug: &str) -> io::Result<&'a Value> {
    raw.get("songs")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Song '{slug}' not found in songs.json."),
            )
        })
}

fn find_song_entry_mut<'a>(raw: &'a mut Value, slug: &str) -> io::Result<&'a mut Value> {
    raw.get_mut("songs")
        .and_then(|v| v.as_array_mut())
        .and_then(|arr| {
            arr.iter_mut()
                .find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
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

fn write_timeline_into_song_obj(obj: &mut Map<String, Value>, instrument: &str, sorted: &[Marker]) {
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

fn sort_markers(markers: &[Marker]) -> Vec<Marker> {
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

pub fn infer_instrument_from_bank(bank_name: &str) -> &'static str {
    if bank_name.to_ascii_lowercase().contains("guitar") {
        "guitar"
    } else {
        "bass"
    }
}

fn parse_markers(raw: Option<&Value>) -> Vec<Marker> {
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

fn parse_song_timelines(entry: &Value) -> Timelines {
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

fn discover_song_tracks(songs_dir: &Path, entry: &Value) -> BTreeMap<String, String> {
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

fn serialize_markers(markers: &[Marker]) -> Value {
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

fn parse_song_loops(entry: &Value) -> Vec<SavedLoop> {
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

fn serialize_loops(loops: &[SavedLoop]) -> Value {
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
            .collect(),
    )
}

fn extract_preset_model_suffix(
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
            if trimmed.len() >= tok.len() && trimmed[..tok.len()].eq_ignore_ascii_case(tok) {
                rest = &trimmed[tok.len()..];
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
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

fn song_match_prefixes(entry: &Value) -> Vec<String> {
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

fn song_ids_for_preset_in_value(
    raw: &Value,
    preset_name: &str,
    preset_uuid: &str,
    preset_bank: &str,
) -> Vec<String> {
    let Some(songs) = raw.get("songs").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let push = |out: &mut Vec<String>, seen: &mut HashSet<String>, slug: &str| {
        if !slug.is_empty() && seen.insert(slug.to_string()) {
            out.push(slug.to_string());
        }
    };
    let uuid = preset_uuid.trim();
    if !uuid.is_empty()
        && let Some(val) = raw.get("preset_links").and_then(|v| v.get(uuid))
    {
        for linked_slug in parse_preset_link_slugs(val) {
            if songs
                .iter()
                .any(|s| s.get("slug").and_then(|x| x.as_str()) == Some(linked_slug.as_str()))
            {
                push(&mut out, &mut seen, &linked_slug);
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    if ai_bank_instrument(preset_bank).is_some() {
        for s in songs {
            let slug = s.get("slug").and_then(|v| v.as_str()).unwrap_or("");
            let title = s.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let prefixes = song_match_prefixes(s);
            if extract_preset_model_suffix(preset_name, title, &prefixes).is_some() {
                push(&mut out, &mut seen, slug);
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    let n_name = norm(preset_name);
    if !n_name.is_empty() {
        for s in songs {
            let slug = s.get("slug").and_then(|v| v.as_str()).unwrap_or("");
            let prefixes = song_match_prefixes(s);
            if prefixes.iter().any(|m| {
                let nm = norm(m);
                !nm.is_empty() && n_name.starts_with(&nm)
            }) {
                push(&mut out, &mut seen, slug);
            }
        }
    }
    out
}

fn parse_preset_link_slugs(val: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |raw: &str| {
        let clean = raw.trim();
        if !clean.is_empty() && seen.insert(clean.to_string()) {
            out.push(clean.to_string());
        }
    };
    match val {
        Value::String(s) => push(s),
        Value::Array(arr) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    push(s);
                }
            }
        }
        _ => {}
    }
    out
}

fn add_preset_link_in_value(raw: &mut Value, preset_uuid: &str, slug: &str) -> bool {
    if !raw
        .get("preset_links")
        .map(|v| v.is_object())
        .unwrap_or(false)
        && let Some(obj) = raw.as_object_mut()
    {
        obj.insert("preset_links".to_string(), json!({}));
    }
    let Some(links) = raw.get_mut("preset_links").and_then(|v| v.as_object_mut()) else {
        return false;
    };
    let mut slugs = links
        .get(preset_uuid)
        .map(parse_preset_link_slugs)
        .unwrap_or_default();
    if slugs.iter().any(|s| s == slug) {
        return false;
    }
    slugs.push(slug.to_string());
    links.insert(preset_uuid.to_string(), json!(slugs));
    true
}

fn ensure_song_entry_in_value(raw: &mut Value, slug: &str) -> bool {
    if !raw.get("songs").map(|v| v.is_array()).unwrap_or(false)
        && let Some(obj) = raw.as_object_mut()
    {
        obj.insert("songs".to_string(), json!([]));
    }
    let Some(songs) = raw.get_mut("songs").and_then(|v| v.as_array_mut()) else {
        return false;
    };
    if songs
        .iter()
        .any(|s| s.get("slug").and_then(|x| x.as_str()) == Some(slug))
    {
        return false;
    }
    let display_title = title_case_slug(slug);
    songs.push(json!({
        "slug": slug,
        "title": display_title,
        "match": [display_title.to_ascii_lowercase()],
        "duration": 0.0,
        "tracks": { "full": format!("{slug}/full.flac") },
        "timelines": { "bass": [], "guitar": [] },
    }));
    true
}

fn song_linked_presets(
    cfg: &Value,
    song_entry: &Value,
    all_presets: &[PresetInfo],
) -> LinkedPresets {
    let slug = song_entry
        .get("slug")
        .and_then(|v| v.as_str())
        .unwrap_or("");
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
        let linked_slugs = preset_links
            .and_then(|m| m.get(&p.uuid))
            .map(parse_preset_link_slugs)
            .unwrap_or_default();
        let explicit = linked_slugs.iter().any(|s| s == slug);
        let in_links = !linked_slugs.is_empty();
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

// === Preset Set Editor Projection & Draft ===

fn collect_copyable_preset_sets(
    raw: &Value,
    target_slug: &str,
    all_presets: &[PresetInfo],
) -> Vec<CopyablePresetSet> {
    let names_by_uuid: HashMap<&str, &str> = all_presets
        .iter()
        .filter(|p| !p.uuid.is_empty())
        .map(|p| (p.uuid.as_str(), p.name.as_str()))
        .collect();
    let Some(songs) = raw.get("songs").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in songs {
        let slug = entry
            .get("slug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if slug.is_empty() || slug == target_slug || !seen.insert(slug.to_string()) {
            continue;
        }
        let title = entry
            .get("title")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| title_case_slug(slug));
        let linked = song_linked_presets(raw, entry, all_presets);
        let sets = resolve_song_preset_sets(entry, &linked);
        for set in sets {
            let member_names = set
                .member_uuids
                .iter()
                .map(|u| {
                    names_by_uuid
                        .get(u.as_str())
                        .copied()
                        .unwrap_or(u.as_str())
                        .to_string()
                })
                .collect();
            out.push(CopyablePresetSet {
                source_song_slug: slug.to_string(),
                source_song_title: title.clone(),
                set_id: set.id,
                label: set.label,
                instrument: set.instrument,
                origin: set.origin,
                member_uuids: set.member_uuids,
                member_names,
            });
        }
    }
    out.sort_by(|a, b| {
        a.source_song_title
            .to_ascii_lowercase()
            .cmp(&b.source_song_title.to_ascii_lowercase())
            .then_with(|| a.source_song_slug.cmp(&b.source_song_slug))
            .then_with(|| {
                a.label
                    .to_ascii_lowercase()
                    .cmp(&b.label.to_ascii_lowercase())
            })
            .then_with(|| a.set_id.cmp(&b.set_id))
    });
    out
}

fn normalize_preset_set_inst(inst: &str) -> String {
    if inst.trim().eq_ignore_ascii_case("guitar") {
        "guitar".to_string()
    } else {
        "bass".to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetSetEditorCandidate {
    pub preset: PresetInfo,
    pub instrument: String,
    pub is_linked_to_song: bool,
    pub shared_other_songs: Vec<String>,
    pub claimed_by_other_manual: bool,
    pub missing_pc: bool,
}

impl PresetSetEditorCandidate {
    #[cfg(test)]
    pub fn is_shared_across_songs(&self) -> bool {
        !self.shared_other_songs.is_empty()
    }

    pub fn shared_badge(&self) -> Option<String> {
        let count = self.shared_other_songs.len();
        if count == 0 {
            None
        } else {
            Some(format!("Shared ({count})"))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetSetEditorDraft {
    pub editing_set_id: Option<String>,
    pub label: String,
    pub instrument: String,
    pub members: Vec<String>,
    pub show_all: bool,
}

impl PresetSetEditorDraft {
    pub fn new_create(default_inst: &str) -> Self {
        Self {
            editing_set_id: None,
            label: String::new(),
            instrument: normalize_preset_set_inst(default_inst),
            members: Vec::new(),
            show_all: false,
        }
    }

    pub fn from_preset_set(set: &PresetSet) -> Self {
        Self {
            editing_set_id: Some(set.id.clone()),
            label: set.label.clone(),
            instrument: normalize_preset_set_inst(&set.instrument),
            members: set.member_uuids.clone(),
            show_all: false,
        }
    }

    pub fn set_label(&mut self, label: impl Into<String>) {
        self.label = label.into();
    }

    pub fn set_show_all(&mut self, show_all: bool) {
        self.show_all = show_all;
    }

    pub fn set_instrument(&mut self, target_inst: &str, all_presets: &[PresetInfo]) -> bool {
        let normalized = normalize_preset_set_inst(target_inst);
        if self.instrument == normalized {
            return false;
        }
        self.instrument = normalized.clone();
        self.members.retain(|u| {
            all_presets
                .iter()
                .find(|p| &p.uuid == u)
                .map(|p| preset_effective_instrument(&p.bank) == normalized)
                .unwrap_or(false)
        });
        true
    }

    pub fn add_member(
        &mut self,
        uuid: &str,
        claimed_by_other_manual: &HashSet<String>,
    ) -> Result<(), String> {
        let clean = uuid.trim();
        if clean.is_empty() {
            return Err("Preset Set member UUID cannot be empty.".to_string());
        }
        if self.members.len() >= MAX_PRESET_SET_MEMBERS {
            return Err(format!(
                "Preset Set must contain {MIN_PRESET_SET_MEMBERS}–{MAX_PRESET_SET_MEMBERS} Presets."
            ));
        }
        if self.members.iter().any(|u| u == clean) {
            return Err("Preset Set cannot contain duplicate Presets.".to_string());
        }
        if claimed_by_other_manual.contains(clean) {
            return Err(format!(
                "Preset '{clean}' already belongs to another manual Preset Set."
            ));
        }
        self.members.push(clean.to_string());
        Ok(())
    }

    pub fn remove_member(&mut self, uuid: &str) -> bool {
        let before = self.members.len();
        self.members.retain(|u| u != uuid);
        self.members.len() != before
    }

    pub fn move_member(&mut self, idx: usize, delta: isize) -> bool {
        if idx >= self.members.len() || delta == 0 {
            return false;
        }
        let target = idx as isize + delta;
        if target < 0 || target as usize >= self.members.len() {
            return false;
        }
        self.members.swap(idx, target as usize);
        true
    }

    pub fn apply_copy_source(&mut self, source: &CopyablePresetSet) {
        self.label = source.label.clone();
        self.instrument = normalize_preset_set_inst(&source.instrument);
        self.members = source.member_uuids.clone();
    }

    pub fn validation_error(
        &self,
        claimed_by_other_manual: &HashSet<String>,
        all_presets: &[PresetInfo],
    ) -> Option<String> {
        let (_, clean_inst, clean_members) =
            match validate_manual_preset_set(&self.label, &self.instrument, &self.members) {
                Ok(v) => v,
                Err(e) => return Some(e.to_string()),
            };
        if let Err(e) =
            validate_preset_set_member_instruments(&clean_inst, &clean_members, all_presets)
        {
            return Some(e.to_string());
        }
        let claimed_refs: HashSet<&str> =
            claimed_by_other_manual.iter().map(|s| s.as_str()).collect();
        if let Err(e) = check_members_against_claimed(&claimed_refs, &clean_members) {
            return Some(e.to_string());
        }
        None
    }

    pub fn is_saveable(
        &self,
        claimed_by_other_manual: &HashSet<String>,
        all_presets: &[PresetInfo],
    ) -> bool {
        self.validation_error(claimed_by_other_manual, all_presets)
            .is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetSetEditorProjection {
    pub song_slug: String,
    pub song_title: String,
    pub match_prefixes: Vec<String>,
    pub editing_set_id: Option<String>,
    pub initial_draft: PresetSetEditorDraft,
    pub candidates: Vec<PresetSetEditorCandidate>,
    pub claimed_by_other_manual: HashSet<String>,
    pub copyable_sets: Vec<CopyablePresetSet>,
}

impl PresetSetEditorProjection {
    pub fn eligible_candidates(
        &self,
        draft: &PresetSetEditorDraft,
        show_all: bool,
    ) -> Vec<&PresetSetEditorCandidate> {
        let selected: HashSet<&str> = draft.members.iter().map(|s| s.as_str()).collect();
        let mut out: Vec<&PresetSetEditorCandidate> = self
            .candidates
            .iter()
            .filter(|c| {
                c.instrument == draft.instrument
                    && !selected.contains(c.preset.uuid.as_str())
                    && !c.claimed_by_other_manual
                    && (c.is_linked_to_song || show_all)
            })
            .collect();
        out.sort_by(|a, b| {
            b.is_linked_to_song.cmp(&a.is_linked_to_song).then_with(|| {
                a.preset
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.preset.name.to_ascii_lowercase())
            })
        });
        out
    }

    pub fn validation_error(
        &self,
        draft: &PresetSetEditorDraft,
        all_presets: &[PresetInfo],
    ) -> Option<String> {
        draft.validation_error(&self.claimed_by_other_manual, all_presets)
    }

    pub fn is_saveable(&self, draft: &PresetSetEditorDraft, all_presets: &[PresetInfo]) -> bool {
        draft.is_saveable(&self.claimed_by_other_manual, all_presets)
    }
}

impl SongCatalog {
    pub fn preset_set_editor_projection(
        &self,
        slug: &str,
        editing_set: Option<&PresetSet>,
        default_inst: &str,
        all_presets: &[PresetInfo],
        pc_map: &HashMap<String, u8>,
    ) -> PresetSetEditorProjection {
        let editing_set_id = editing_set.map(|s| s.id.clone());
        let initial_draft = match editing_set {
            Some(set) => PresetSetEditorDraft::from_preset_set(set),
            None => PresetSetEditorDraft::new_create(default_inst),
        };
        self.with_raw(|raw| {
            let synth = json!({ "slug": slug, "title": title_case_slug(slug) });
            let entry = find_song_entry(raw, slug).ok().unwrap_or(&synth);
            let song_title = entry
                .get("title")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| title_case_slug(slug));
            let match_prefixes = song_match_prefixes(entry);
            let existing_records = parse_song_preset_sets(entry);
            let claimed_by_other_manual: HashSet<String> = existing_records
                .iter()
                .filter(|r| {
                    r.origin == PresetSetOrigin::Manual
                        && editing_set_id.as_deref() != Some(r.id.as_str())
                })
                .flat_map(|r| r.members.iter().cloned())
                .collect();
            let linked = song_linked_presets(raw, entry, all_presets);
            let linked_uuids: HashSet<&str> = linked
                .bass
                .iter()
                .chain(linked.guitar.iter())
                .map(|p| p.uuid.as_str())
                .collect();
            let preset_links_map = raw.get("preset_links").and_then(|v| v.as_object());

            let candidates = all_presets
                .iter()
                .map(|p| {
                    let mut shared_other_songs: Vec<String> = preset_links_map
                        .and_then(|m| m.get(&p.uuid))
                        .map(parse_preset_link_slugs)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|s| s != slug)
                        .collect();
                    shared_other_songs.sort();
                    shared_other_songs.dedup();
                    PresetSetEditorCandidate {
                        preset: p.clone(),
                        instrument: preset_effective_instrument(&p.bank).to_string(),
                        is_linked_to_song: linked_uuids.contains(p.uuid.as_str()),
                        shared_other_songs,
                        claimed_by_other_manual: claimed_by_other_manual.contains(&p.uuid),
                        missing_pc: !pc_map.contains_key(&p.uuid),
                    }
                })
                .collect();

            let copyable_sets = if editing_set.is_none() {
                collect_copyable_preset_sets(raw, slug, all_presets)
            } else {
                Vec::new()
            };

            PresetSetEditorProjection {
                song_slug: slug.to_string(),
                song_title,
                match_prefixes,
                editing_set_id,
                initial_draft,
                candidates,
                claimed_by_other_manual,
                copyable_sets,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bias_song_catalog_{}_{}_{}",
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

    pub(super) fn seed_catalog(dir: &Path) -> (PathBuf, PathBuf) {
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join("schism");
        fs::create_dir_all(&song_dir).unwrap();
        fs::write(song_dir.join("full.flac"), b"dummy").unwrap();
        let songs_file = dir.join("songs.json");
        let raw = json!({
            "top_level_meta": { "tool": "sync-script", "version": 7 },
            "preset_links": {
                "preset-uuid-1": "schism"
            },
            "songs": [
                {
                    "slug": "schism",
                    "title": "Tool - Schism",
                    "match": ["schism"],
                    "duration": 403.5,
                    "custom_song_field": "preserve-me",
                    "tracks": { "full": "schism/full.flac" },
                    "timelines": {
                        "bass": [{ "time": 12.5, "scene": 2, "label": "Riff" }],
                        "guitar": []
                    },
                    "tabs": {
                        "file": "schism/tab.gp5",
                        "default_part": 2,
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
    fn test_catalog_lists_playable_and_loads_song_with_tabs_cfg() {
        let dir = mk_temp_dir("list_and_load");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let catalog = SongCatalog::new(songs_file, songs_dir.clone());

        let presets = vec![mk_preset(
            "Tool - Schism - Main",
            "preset-uuid-1",
            "AI Bass",
        )];
        let playable = catalog.list_playable_songs(&presets);
        assert_eq!(playable.len(), 1);
        assert_eq!(playable[0].slug, "schism");
        assert_eq!(playable[0].title, "Tool - Schism");
        assert!((playable[0].duration - 403.5).abs() < 1e-6);
        assert_eq!(playable[0].linked.bass.len(), 1);

        let song = catalog
            .load_song_by_slug("schism", &presets, "bass")
            .expect("song loads");
        assert_eq!(song.slug, "schism");
        assert_eq!(song.title, "Tool - Schism");
        assert_eq!(song.timelines.bass.len(), 1);
        assert_eq!(song.tabs.file, "schism/tab.gp5");
        assert_eq!(song.tabs.default_part, Some(2));
        assert!((song.tabs.offset - 0.5).abs() < 1e-6);
        assert!(song.tabs.unroll_repeats);
        assert_eq!(song.tabs.sync_anchors.len(), 1);
        assert_eq!(song.tabs.sync_anchors[0].bar, 1);
        assert!(catalog.song_loops("schism").is_empty());
        assert_eq!(catalog.song_timelines("schism").unwrap().bass.len(), 1);
        assert!(catalog.song_preset_sets("schism", &presets).is_empty());

        // Missing slug returns None
        assert!(
            catalog
                .load_song_by_slug("missing", &presets, "bass")
                .is_none()
        );

        // Unlisted directory on disk with full.flac is discovered as playable
        let extra = songs_dir.join("new-track");
        fs::create_dir_all(&extra).unwrap();
        fs::write(extra.join("full.flac"), b"dummy").unwrap();
        let playable2 = catalog.list_playable_songs(&presets);
        assert_eq!(playable2.len(), 2);
        assert_eq!(playable2[1].slug, "new-track");
        assert_eq!(playable2[1].title, "New Track");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_reloads_on_external_modification() {
        let dir = mk_temp_dir("external_reload");
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join("schism");
        fs::create_dir_all(&song_dir).unwrap();
        fs::write(song_dir.join("full.flac"), b"dummy").unwrap();
        let songs_file = dir.join("songs.json");

        // Initially absent -> returns empty catalog without failing
        let catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());
        let song_fallback = catalog
            .load_song_by_slug("schism", &[], "bass")
            .expect("discovers dir on disk");
        assert_eq!(song_fallback.title, "Schism");
        assert!(song_fallback.timelines.bass.is_empty());

        // External creation via atomic_write_json is picked up transparently on next &self read
        let v1 = json!({
            "preset_links": {},
            "songs": [{
                "slug": "schism",
                "title": "Tool - Schism",
                "duration": 403.5,
                "tracks": { "full": "schism/full.flac" },
                "timelines": {
                    "bass": [{ "time": 12.5, "scene": 2, "label": "Riff" }],
                    "guitar": []
                }
            }]
        });
        atomic_write_json(&songs_file, &v1).unwrap();
        let s1 = catalog.load_song_by_slug("schism", &[], "bass").unwrap();
        assert_eq!(s1.title, "Tool - Schism");
        assert_eq!(s1.timelines.bass.len(), 1);
        assert_eq!(s1.timelines.bass[0].label, "Riff");

        // External atomic edit updates title, tabs, and adds a second song
        let second_dir = songs_dir.join("pneuma");
        fs::create_dir_all(&second_dir).unwrap();
        fs::write(second_dir.join("full.flac"), b"dummy").unwrap();
        let v2 = json!({
            "preset_links": {},
            "songs": [
                {
                    "slug": "schism",
                    "title": "Tool - Schism (Remastered)",
                    "duration": 404.0,
                    "tracks": { "full": "schism/full.flac" },
                    "timelines": {
                        "bass": [
                            { "time": 12.5, "scene": 2, "label": "Riff" },
                            { "time": 42.0, "scene": 3, "label": "Bridge" }
                        ],
                        "guitar": []
                    },
                    "tabs": { "offset": 0.25 }
                },
                {
                    "slug": "pneuma",
                    "title": "Tool - Pneuma",
                    "duration": 713.0,
                    "tracks": { "full": "pneuma/full.flac" },
                    "timelines": { "bass": [], "guitar": [] }
                }
            ]
        });
        atomic_write_json(&songs_file, &v2).unwrap();
        let s2 = catalog.load_song_by_slug("schism", &[], "bass").unwrap();
        assert_eq!(s2.title, "Tool - Schism (Remastered)");
        assert_eq!(s2.timelines.bass.len(), 2);
        assert!((s2.tabs.offset - 0.25).abs() < 1e-6);
        assert_eq!(catalog.list_playable_songs(&[]).len(), 2);

        // External deletion falls back cleanly to directory discovery
        fs::remove_file(&songs_file).unwrap();
        let s3 = catalog.load_song_by_slug("schism", &[], "bass").unwrap();
        assert_eq!(s3.title, "Schism");
        assert!(s3.timelines.bass.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_timeline_save_reset_promote_and_unknown_keys() {
        let dir = mk_temp_dir("timeline_ops");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        let presets = vec![
            mk_preset("Tool - Schism - Rig (1/2)", "a1", "AI Bass"),
            mk_preset("Tool - Schism - Rig (2/2)", "a2", "AI Bass"),
            mk_preset("Tool - Schism - Alpha", "m1", "AI Bass"),
            mk_preset("Tool - Schism - Beta", "m2", "AI Bass"),
        ];

        // Inject a manual Preset Set with unknown metadata field
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"][0]["preset_sets"] = json!([
            {
                "id": "set-1",
                "label": "Manual Rig",
                "instrument": "bass",
                "members": ["m1", "m2"],
                "origin": "manual",
                "custom_set_meta": "keep-set-meta"
            }
        ]);
        raw["preset_links"]["m1"] = json!("schism");
        raw["preset_links"]["m2"] = json!("schism");
        atomic_write_json(&songs_file, &raw).unwrap();

        // Unknown slug returns NotFound
        let err = catalog
            .save_song_timeline(
                "missing",
                "bass",
                &[Marker {
                    time: 0.0,
                    scene: 1,
                    label: "Intro".to_string(),
                }],
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);

        // Save Song default timeline (unsorted input gets sorted) and updates cache immediately
        let song_default = vec![
            Marker {
                time: 20.0,
                scene: 2,
                label: "Verse".to_string(),
            },
            Marker {
                time: 0.0,
                scene: 1,
                label: "Intro".to_string(),
            },
        ];
        let saved_default = catalog
            .save_song_timeline("schism", "bass", &song_default)
            .unwrap();
        assert_eq!(saved_default[0].time, 0.0);
        assert_eq!(saved_default[1].scene, 2);
        assert_eq!(
            catalog.song_timelines("schism").unwrap().bass,
            saved_default
        );

        // Resolve sets via SongCatalog
        let sets = catalog.song_preset_sets("schism", &presets);
        let manual_set = sets.iter().find(|s| s.id == "set-1").unwrap().clone();
        let auto_set = sets
            .iter()
            .find(|s| s.origin == PresetSetOrigin::AutoGrouped)
            .unwrap()
            .clone();

        // Save manual Preset Set timeline override (isolated from Song default)
        let manual_tl = vec![Marker {
            time: 5.0,
            scene: 6,
            label: "Manual".to_string(),
        }];
        catalog
            .save_preset_set_timeline("schism", &manual_set, &manual_tl)
            .unwrap();
        assert_eq!(
            catalog.song_timelines("schism").unwrap().bass,
            saved_default
        );

        // Save auto-grouped Preset Set override creates origin:"auto" record, updates in place
        let auto_edit1 = vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "Intro".to_string(),
            },
            Marker {
                time: 18.0,
                scene: 5,
                label: "Verse P2".to_string(),
            },
        ];
        catalog
            .save_preset_set_timeline("schism", &auto_set, &auto_edit1)
            .unwrap();
        let auto_edit2 = vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "Intro".to_string(),
            },
            Marker {
                time: 22.5,
                scene: 6,
                label: "Chorus P2".to_string(),
            },
        ];
        catalog
            .save_preset_set_timeline("schism", &auto_set, &auto_edit2)
            .unwrap();

        let disk1: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let ps1 = disk1["songs"][0]["preset_sets"].as_array().unwrap();
        assert_eq!(ps1.len(), 2, "must not duplicate auto-grouped record");
        assert_eq!(ps1[0]["custom_set_meta"], "keep-set-meta");

        // Reset auto-grouped set restores Song default & removes empty auto stub
        let reset_tls = catalog
            .reset_preset_set_timeline("schism", &auto_set)
            .unwrap();
        assert_eq!(reset_tls, saved_default);
        let disk2: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert!(
            disk2["songs"][0]["preset_sets"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["origin"] != "auto")
        );

        // Resetting an auto-grouped set with no override is a clean no-op
        let noop = catalog
            .reset_preset_set_timeline("schism", &auto_set)
            .unwrap();
        assert_eq!(noop, saved_default);

        // Save auto override with extra unknown metadata -> reset strips timeline but keeps record
        catalog
            .save_preset_set_timeline("schism", &auto_set, &auto_edit1)
            .unwrap();
        let mut disk_extra: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        for item in disk_extra["songs"][0]["preset_sets"]
            .as_array_mut()
            .unwrap()
        {
            if item["origin"] == "auto" {
                item.as_object_mut()
                    .unwrap()
                    .insert("extra_auto_key".to_string(), json!("keep-auto"));
            }
        }
        atomic_write_json(&songs_file, &disk_extra).unwrap();
        catalog
            .reset_preset_set_timeline("schism", &auto_set)
            .unwrap();
        let disk_extra_after: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let kept_auto = disk_extra_after["songs"][0]["preset_sets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["origin"] == "auto")
            .expect("auto record with unknown metadata must survive reset");
        assert!(kept_auto.get("timeline").is_none());
        assert_eq!(kept_auto["extra_auto_key"], "keep-auto");

        // Promote manual set timeline to Song default atomically clears manual override
        // and updates Song default while preserving unknown top-level & per-Song keys
        let promoted = catalog
            .promote_preset_set_timeline_to_song_default("schism", &manual_set, &manual_tl)
            .unwrap();
        assert_eq!(promoted, manual_tl);
        assert_eq!(catalog.song_timelines("schism").unwrap().bass, manual_tl);
        let sets_after = catalog.song_preset_sets("schism", &presets);
        let manual_after = sets_after.iter().find(|s| s.id == "set-1").unwrap();
        assert!(manual_after.timeline_override.is_none());

        let final_disk: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(final_disk["top_level_meta"]["tool"], "sync-script");
        assert_eq!(final_disk["top_level_meta"]["version"], 7);
        assert_eq!(final_disk["songs"][0]["custom_song_field"], "preserve-me");
        assert_eq!(final_disk["songs"][0]["tabs"]["file"], "schism/tab.gp5");
        assert_eq!(final_disk["preset_links"]["preset-uuid-1"], "schism");
        assert_eq!(
            final_disk["songs"][0]["preset_sets"][0]["custom_set_meta"],
            "keep-set-meta"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_loop_crud_preserves_unknown_fields() {
        let dir = mk_temp_dir("loop_crud");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        // Legacy song without loops reads empty
        assert!(catalog.song_loops("schism").is_empty());

        // Add first whole-bar Loop (no explicit id -> generated)
        let l1 = SavedLoop {
            id: String::new(),
            label: "Bars 13–16".to_string(),
            start_s: 24.0,
            end_s: 32.5,
            start_coord: Some(LoopCoord {
                bar: 13,
                pass: 1,
                beat: 1,
            }),
            end_coord: Some(LoopCoord {
                bar: 16,
                pass: 1,
                beat: 4,
            }),
            mastery: MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        let after_add1 = catalog.add_song_loop("schism", l1).expect("add l1");
        assert_eq!(after_add1.len(), 1);
        assert!(!after_add1[0].id.is_empty());
        let id1 = after_add1[0].id.clone();

        // Cache reflects internal write immediately
        assert_eq!(catalog.song_loops("schism"), after_add1);

        // Add second Loop with explicit id and no coords
        let l2 = SavedLoop {
            id: "intro-hook".to_string(),
            label: "0:04 – 0:08".to_string(),
            start_s: 4.123,
            end_s: 8.456,
            start_coord: None,
            end_coord: None,
            mastery: MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        let after_add2 = catalog.add_song_loop("schism", l2).expect("add l2");
        assert_eq!(after_add2.len(), 2);
        assert_eq!(after_add2[1].id, "intro-hook");

        // Update/rename/nudge first Loop
        let mut updated1 = after_add2[0].clone();
        updated1.label = "Main Bass Riff".to_string();
        updated1.start_s = 24.5;
        updated1.start_coord = Some(LoopCoord {
            bar: 13,
            pass: 1,
            beat: 2,
        });
        let after_upd = catalog
            .update_song_loop("schism", updated1.clone())
            .expect("update l1");
        assert_eq!(after_upd.len(), 2);
        assert_eq!(after_upd[0], updated1);

        // Updating unknown Loop id returns NotFound
        let missing_err = catalog
            .update_song_loop(
                "schism",
                SavedLoop {
                    id: "does-not-exist".to_string(),
                    label: "Ghost".to_string(),
                    start_s: 1.0,
                    end_s: 2.0,
                    start_coord: None,
                    end_coord: None,
                    mastery: MasteryState::NotStarted,
                    best_clean_speed_pct: None,
                    practice_time_s: 0,
                    last_practiced_at: None,
                },
            )
            .unwrap_err();
        assert_eq!(missing_err.kind(), io::ErrorKind::NotFound);

        // Unknown slug returns NotFound
        let slug_err = catalog.delete_song_loop("missing-song", &id1).unwrap_err();
        assert_eq!(slug_err.kind(), io::ErrorKind::NotFound);

        // Saving Scene Change Timestamps must not clobber Loops
        catalog
            .save_song_timeline(
                "schism",
                "bass",
                &[Marker {
                    time: 15.0,
                    scene: 3,
                    label: "Chorus".to_string(),
                }],
            )
            .expect("save timeline");
        assert_eq!(catalog.song_loops("schism").len(), 2);

        // Delete first Loop leaves second intact
        let after_del = catalog.delete_song_loop("schism", &id1).expect("delete l1");
        assert_eq!(after_del.len(), 1);
        assert_eq!(after_del[0].id, "intro-hook");

        // Deleting unknown Loop id is a safe no-op
        let after_noop = catalog
            .delete_song_loop("schism", "missing")
            .expect("delete noop");
        assert_eq!(after_noop.len(), 1);

        // Unrelated top-level & per-Song fields preserved losslessly
        let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(disk["top_level_meta"]["tool"], "sync-script");
        assert_eq!(disk["songs"][0]["custom_song_field"], "preserve-me");
        assert_eq!(disk["songs"][0]["tabs"]["file"], "schism/tab.gp5");
        assert_eq!(disk["preset_links"]["preset-uuid-1"], "schism");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_write_failure_rolls_back_cache_and_disk() {
        let dir = mk_temp_dir("write_failure_rollback");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        // Prime cache
        let initial_tl = catalog.song_timelines("schism").unwrap();
        assert_eq!(initial_tl.bass.len(), 1);
        assert!(catalog.song_loops("schism").is_empty());
        let bytes_before = fs::read(&songs_file).unwrap();

        // Force atomic_write_json to fail by placing a directory at the temp write path
        let tmp_blocker = songs_file.with_extension("tmp.json");
        fs::create_dir_all(&tmp_blocker).unwrap();

        let err_tl = catalog.save_song_timeline(
            "schism",
            "bass",
            &[Marker {
                time: 99.0,
                scene: 4,
                label: "ShouldFail".to_string(),
            }],
        );
        assert!(
            err_tl.is_err(),
            "timeline write must fail when tmp path is a dir"
        );

        let err_loop = catalog.add_song_loop(
            "schism",
            SavedLoop {
                id: "fail-loop".to_string(),
                label: "Fail".to_string(),
                start_s: 1.0,
                end_s: 2.0,
                start_coord: None,
                end_coord: None,
                mastery: MasteryState::NotStarted,
                best_clean_speed_pct: None,
                practice_time_s: 0,
                last_practiced_at: None,
            },
        );
        assert!(
            err_loop.is_err(),
            "loop write must fail when tmp path is a dir"
        );

        // Cache and disk are both completely untouched
        assert_eq!(catalog.song_timelines("schism").unwrap(), initial_tl);
        assert!(catalog.song_loops("schism").is_empty());
        assert_eq!(fs::read(&songs_file).unwrap(), bytes_before);

        // Removing the blocker allows subsequent writes to succeed cleanly
        fs::remove_dir_all(&tmp_blocker).unwrap();
        let ok_tl = catalog
            .save_song_timeline(
                "schism",
                "bass",
                &[Marker {
                    time: 55.0,
                    scene: 3,
                    label: "Recovered".to_string(),
                }],
            )
            .expect("write succeeds after blocker removed");
        assert_eq!(catalog.song_timelines("schism").unwrap().bass, ok_tl);

        // External corruption blocks mutations even after a read observes the corrupt file
        let corrupt = b"{ not valid json";
        fs::write(&songs_file, corrupt).unwrap();
        assert_eq!(catalog.song_timelines("schism").unwrap().bass, ok_tl);
        let corrupt_err = catalog
            .save_song_timeline(
                "schism",
                "bass",
                &[Marker {
                    time: 1.0,
                    scene: 1,
                    label: "Nope".to_string(),
                }],
            )
            .unwrap_err();
        assert_eq!(corrupt_err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&songs_file).unwrap(), corrupt);
        assert_eq!(catalog.song_timelines("schism").unwrap().bass, ok_tl);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_sync_anchor_upsert_and_remove() {
        let dir = mk_temp_dir("sync_anchors");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        // Initial seed has one anchor at bar 1 pass 1 time 0.5
        let initial = catalog.song_tabs_cfg("schism");
        assert_eq!(initial.sync_anchors.len(), 1);
        assert_eq!(
            initial.sync_anchors[0],
            SyncAnchor {
                bar: 1,
                pass: 1,
                time: 0.5
            }
        );

        // Upsert new anchor at bar 8 pass 2 with >2 decimal places (sorted after bar 1)
        let after_add = catalog
            .upsert_sync_anchor(
                "schism",
                SyncAnchor {
                    bar: 8,
                    pass: 2,
                    time: 24.567,
                },
            )
            .expect("upsert bar 8");
        assert_eq!(
            after_add.sync_anchors,
            vec![
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 0.5
                },
                SyncAnchor {
                    bar: 8,
                    pass: 2,
                    time: 24.57
                },
            ]
        );
        assert_eq!(
            catalog.song_tabs_cfg("schism").sync_anchors,
            after_add.sync_anchors
        );

        // Upsert at bar 4 pass 0 clamps pass to 1 and inserts in sorted order
        let after_insert = catalog
            .upsert_sync_anchor(
                "schism",
                SyncAnchor {
                    bar: 4,
                    pass: 0,
                    time: 11.2,
                },
            )
            .expect("upsert bar 4");
        assert_eq!(
            after_insert.sync_anchors,
            vec![
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 0.5
                },
                SyncAnchor {
                    bar: 4,
                    pass: 1,
                    time: 11.2
                },
                SyncAnchor {
                    bar: 8,
                    pass: 2,
                    time: 24.57
                },
            ]
        );

        // Replace existing (bar, pass)
        let after_replace = catalog
            .upsert_sync_anchor(
                "schism",
                SyncAnchor {
                    bar: 4,
                    pass: 1,
                    time: 12.344,
                },
            )
            .expect("replace bar 4");
        assert_eq!(
            after_replace.sync_anchors,
            vec![
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 0.5
                },
                SyncAnchor {
                    bar: 4,
                    pass: 1,
                    time: 12.34
                },
                SyncAnchor {
                    bar: 8,
                    pass: 2,
                    time: 24.57
                },
            ]
        );

        // Remove existing anchor
        let after_rm = catalog
            .remove_sync_anchor("schism", 4, 1)
            .expect("remove bar 4");
        assert_eq!(
            after_rm.sync_anchors,
            vec![
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 0.5
                },
                SyncAnchor {
                    bar: 8,
                    pass: 2,
                    time: 24.57
                },
            ]
        );

        // Removing missing anchor is a no-op
        let after_noop = catalog
            .remove_sync_anchor("schism", 99, 1)
            .expect("remove missing");
        assert_eq!(after_noop.sync_anchors, after_rm.sync_anchors);

        // Unknown slug returns NotFound
        assert_eq!(
            catalog
                .upsert_sync_anchor(
                    "missing",
                    SyncAnchor {
                        bar: 1,
                        pass: 1,
                        time: 1.0
                    }
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );

        // Unknown top-level and per-Song fields preserved
        let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(disk["top_level_meta"]["tool"], "sync-script");
        assert_eq!(disk["songs"][0]["custom_song_field"], "preserve-me");
        assert_eq!(disk["songs"][0]["tabs"]["file"], "schism/tab.gp5");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_tabs_settings_updates_and_clean_removal() {
        let dir = mk_temp_dir("tabs_settings");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        // Offset rounds to 2 decimals and updates cache immediately
        let t1 = catalog
            .update_tabs_offset("schism", -1.236)
            .expect("offset");
        assert!((t1.offset - (-1.24)).abs() < 1e-6);
        assert!((catalog.song_tabs_cfg("schism").offset - (-1.24)).abs() < 1e-6);

        // Unroll repeats toggles cleanly
        let t3 = catalog
            .update_tabs_unroll_repeats("schism", false)
            .expect("unroll false");
        assert!(!t3.unroll_repeats);
        let t4 = catalog
            .update_tabs_unroll_repeats("schism", true)
            .expect("unroll true");
        assert!(t4.unroll_repeats);

        // Clearing offset, unroll, and anchors/file/default_part removes empty tabs object
        let empty_dir = dir.join("songs").join("empty-song");
        fs::create_dir_all(&empty_dir).unwrap();
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"].as_array_mut().unwrap().push(json!({
            "slug": "empty-song",
            "title": "Empty Song",
            "duration": 100.0
        }));
        atomic_write_json(&songs_file, &raw).unwrap();
        catalog.update_tabs_offset("empty-song", 2.5).unwrap();
        catalog
            .update_tabs_unroll_repeats("empty-song", true)
            .unwrap();
        catalog.update_tabs_offset("empty-song", 0.0).unwrap();
        catalog
            .update_tabs_unroll_repeats("empty-song", false)
            .unwrap();
        let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let empty_entry = disk["songs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["slug"] == "empty-song")
            .unwrap();
        assert!(
            empty_entry.get("tabs").is_none(),
            "empty tabs object should be pruned"
        );

        // Unknown keys inside tabs are preserved across mutations and prevent pruning
        let mut raw_ext: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw_ext["songs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|s| s["slug"] == "empty-song")
            .unwrap()["tabs"] = json!({ "offset": 1.0, "external_tab_meta": "keep-me" });
        atomic_write_json(&songs_file, &raw_ext).unwrap();
        catalog.update_tabs_offset("empty-song", 0.0).unwrap();
        let disk_ext: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let empty_ext = disk_ext["songs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["slug"] == "empty-song")
            .unwrap();
        assert_eq!(empty_ext["tabs"]["external_tab_meta"], "keep-me");
        assert!(empty_ext["tabs"].get("offset").is_none());

        // Unknown slug returns NotFound
        assert_eq!(
            catalog
                .update_tabs_offset("missing", 1.0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            catalog
                .update_tabs_unroll_repeats("missing", true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_preferred_tabs_part_per_song_and_legacy_fallback() {
        let dir = mk_temp_dir("part_selection");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["preset_tab_parts"] = json!({
            "shared-preset": 3,
            "legacy-only": 4
        });
        raw["songs"].as_array_mut().unwrap().push(json!({
            "slug": "pneuma",
            "title": "Tool - Pneuma",
            "duration": 713.0,
            "tabs": { "default_part": 1 }
        }));
        atomic_write_json(&songs_file, &raw).unwrap();

        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        // Legacy bare-key fallback works for both Songs
        assert_eq!(
            catalog.preferred_tabs_part("schism", "shared-preset"),
            Some(3)
        );
        assert_eq!(
            catalog.preferred_tabs_part("pneuma", "shared-preset"),
            Some(3)
        );
        assert_eq!(
            catalog.preferred_tabs_part("schism", "legacy-only"),
            Some(4)
        );
        assert_eq!(catalog.preferred_tabs_part("schism", "unknown"), None);
        assert_eq!(catalog.preferred_tabs_part("schism", ""), None);

        // Selecting a Part with an active Preset/Set updates ONLY preset_tab_parts[song_slug][key]
        // and does NOT alter songs[slug].tabs.default_part (which is 2 for schism, 1 for pneuma)
        catalog
            .select_tabs_part("schism", Some("shared-preset"), 0)
            .expect("select schism part");
        assert_eq!(
            catalog.preferred_tabs_part("schism", "shared-preset"),
            Some(0)
        );
        // Pneuma still falls back to legacy bare key 3, isolated from Schism
        assert_eq!(
            catalog.preferred_tabs_part("pneuma", "shared-preset"),
            Some(3)
        );
        assert_eq!(catalog.song_tabs_cfg("schism").default_part, Some(2));

        // Selecting a Part for pneuma under the same key stays isolated
        catalog
            .select_tabs_part("pneuma", Some("shared-preset"), 5)
            .expect("select pneuma part");
        assert_eq!(
            catalog.preferred_tabs_part("schism", "shared-preset"),
            Some(0)
        );
        assert_eq!(
            catalog.preferred_tabs_part("pneuma", "shared-preset"),
            Some(5)
        );
        assert_eq!(catalog.song_tabs_cfg("pneuma").default_part, Some(1));

        // Selecting a Part with None updates ONLY songs[slug].tabs.default_part
        catalog
            .select_tabs_part("schism", None, 4)
            .expect("select schism default part");
        assert_eq!(catalog.song_tabs_cfg("schism").default_part, Some(4));
        assert_eq!(
            catalog.preferred_tabs_part("schism", "shared-preset"),
            Some(0)
        );

        // Legacy bare entries remain untouched in JSON alongside nested per-Song maps
        let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(disk["preset_tab_parts"]["legacy-only"], 4);
        assert_eq!(disk["preset_tab_parts"]["shared-preset"], 3);
        assert_eq!(disk["preset_tab_parts"]["schism"]["shared-preset"], 0);
        assert_eq!(disk["preset_tab_parts"]["pneuma"]["shared-preset"], 5);
        assert_eq!(disk["top_level_meta"]["tool"], "sync-script");
        assert_eq!(disk["songs"][0]["custom_song_field"], "preserve-me");

        // Unknown song or empty key returns error
        assert_eq!(
            catalog
                .select_tabs_part("missing", None, 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            catalog
                .select_tabs_part("missing", Some("k"), 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            catalog
                .select_tabs_part("schism", Some("   "), 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        // Lookup using a song slug as the key must NOT accidentally treat nested object as integer
        assert_eq!(catalog.preferred_tabs_part("pneuma", "schism"), None);

        let _ = fs::remove_dir_all(&dir);
    }

    fn write_minimal_gp_file(path: &Path, title: &str) {
        use std::io::Write;
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<GPIF>
  <Score><Title>{title}</Title><Artist>Test Artist</Artist></Score>
  <MasterTrack><Tracks>0</Tracks></MasterTrack>
  <MasterBars>
    <MasterBar><Time>4/4</Time><Bars>0</Bars></MasterBar>
  </MasterBars>
  <Tracks>
    <Track id="0"><Name>Bass</Name></Track>
  </Tracks>
  <Bars><Bar id="0"><Voices>0</Voices></Bar></Bars>
  <Voices><Voice id="0"><Beats></Beats></Voice></Voices>
  <Beats></Beats>
  <Rhythms></Rhythms>
</GPIF>"#
        );
        let file = fs::File::create(path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("Content/score.gpif", opts).unwrap();
        zw.write_all(xml.as_bytes()).unwrap();
        zw.finish().unwrap();
    }

    #[test]
    fn test_catalog_import_and_remove_tab_file_with_rollback() {
        let dir = mk_temp_dir("tab_file_import_remove");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());

        // Seed an old tab.gp5 file on disk so we verify cross-extension cleanup
        let song_dir = songs_dir.join("schism");
        let old_gp5 = song_dir.join("tab.gp5");
        fs::write(&old_gp5, b"legacy-gp5").unwrap();

        let src_dir = dir.join("imports");
        fs::create_dir_all(&src_dir).unwrap();
        let valid_gp = src_dir.join("source.gp");
        write_minimal_gp_file(&valid_gp, "Schism V1");

        // Unsupported extension rejected without touching existing tab.gp5
        let bad_ext = src_dir.join("notes.txt");
        fs::write(&bad_ext, b"not a tab").unwrap();
        assert!(catalog.import_song_tab_file("schism", &bad_ext).is_err());
        assert!(old_gp5.exists());
        assert_eq!(catalog.song_tabs_cfg("schism").file, "schism/tab.gp5");

        // Corrupt .gp rejected without touching existing tab.gp5
        let corrupt_gp = src_dir.join("corrupt.gp");
        fs::write(&corrupt_gp, b"not a zip").unwrap();
        assert!(catalog.import_song_tab_file("schism", &corrupt_gp).is_err());
        assert!(old_gp5.exists());
        assert_eq!(catalog.song_tabs_cfg("schism").file, "schism/tab.gp5");

        // Unknown song rejected without copying any file
        assert!(catalog.import_song_tab_file("missing", &valid_gp).is_err());
        assert!(!songs_dir.join("missing").exists());

        // Write failure during import rolls back destination & keeps old tab.gp5 intact
        let tmp_blocker = songs_file.with_extension("tmp.json");
        fs::create_dir_all(&tmp_blocker).unwrap();
        assert!(catalog.import_song_tab_file("schism", &valid_gp).is_err());
        assert!(
            !song_dir.join("tab.gp").exists(),
            "new tab.gp must be rolled back on save failure"
        );
        assert!(old_gp5.exists(), "old tab.gp5 must survive failed import");
        assert_eq!(catalog.song_tabs_cfg("schism").file, "schism/tab.gp5");
        fs::remove_dir_all(&tmp_blocker).unwrap();

        // Successful import copies tab.gp, updates catalog, and removes old tab.gp5
        let imported = catalog
            .import_song_tab_file("schism", &valid_gp)
            .expect("valid import");
        assert_eq!(imported.file, "schism/tab.gp");
        assert!(song_dir.join("tab.gp").is_file());
        assert!(!old_gp5.exists());
        assert_eq!(catalog.song_tabs_cfg("schism").file, "schism/tab.gp");
        let original_gp_bytes = fs::read(song_dir.join("tab.gp")).unwrap();

        // Same-extension overwrite rollback restores original tab.gp bytes when catalog write fails
        let valid_gp_v2 = src_dir.join("source_v2.gp");
        write_minimal_gp_file(&valid_gp_v2, "Schism V2");
        let mut stale_raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        stale_raw["songs"][0]["tabs"]["file"] = json!("");
        atomic_write_json(&songs_file, &stale_raw).unwrap();
        fs::create_dir_all(&tmp_blocker).unwrap();
        assert!(
            catalog
                .import_song_tab_file("schism", &valid_gp_v2)
                .is_err()
        );
        assert_eq!(
            fs::read(song_dir.join("tab.gp")).unwrap(),
            original_gp_bytes,
            "failed overwrite must restore original tab.gp"
        );
        fs::remove_dir_all(&tmp_blocker).unwrap();
        // Restore tabs.file to schism/tab.gp to test remove_song_tab_file rollback
        stale_raw["songs"][0]["tabs"]["file"] = json!("schism/tab.gp");
        atomic_write_json(&songs_file, &stale_raw).unwrap();
        fs::create_dir_all(&tmp_blocker).unwrap();

        // Remove failure keeps BOTH file on disk and tabs.file in catalog
        assert!(catalog.remove_song_tab_file("schism").is_err());
        assert!(song_dir.join("tab.gp").is_file());
        assert_eq!(catalog.song_tabs_cfg("schism").file, "schism/tab.gp");
        fs::remove_dir_all(&tmp_blocker).unwrap();

        // Boundary safety: path escaping songs_dir must NOT be deleted when clearing tabs.file
        let outside_file = dir.join("outside-secret.gp");
        fs::write(&outside_file, b"keep-me").unwrap();
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"][0]["tabs"]["file"] = json!("../outside-secret.gp");
        atomic_write_json(&songs_file, &raw).unwrap();
        let cleared_escape = catalog
            .remove_song_tab_file("schism")
            .expect("clear escaping ref");
        assert_eq!(cleared_escape.file, "");
        assert!(
            outside_file.is_file(),
            "must never delete file outside songs_dir"
        );

        // Normal import followed by successful remove deletes tab.gp and clears tabs.file
        catalog
            .import_song_tab_file("schism", &valid_gp_v2)
            .expect("re-import");
        assert!(song_dir.join("tab.gp").is_file());
        let removed = catalog.remove_song_tab_file("schism").expect("remove tab");
        assert_eq!(removed.file, "");
        assert!(!song_dir.join("tab.gp").exists());
        assert_eq!(catalog.song_tabs_cfg("schism").file, "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_tab_file_path_resolves_under_injected_songs_dir() {
        let dir = mk_temp_dir("tab_file_path_injected");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let catalog = SongCatalog::new(songs_file, songs_dir.clone());
        let resolved = catalog.tab_file_path("schism/tab.gp5");
        assert_eq!(resolved, songs_dir.join("schism/tab.gp5"));
        assert_ne!(
            resolved,
            crate::util::songs_dir_path().join("schism/tab.gp5")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_tabs_write_failure_rolls_back_cache_and_disk() {
        let dir = mk_temp_dir("tabs_write_rollback");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        let initial_tabs = catalog.song_tabs_cfg("schism");
        let bytes_before = fs::read(&songs_file).unwrap();
        let tmp_blocker = songs_file.with_extension("tmp.json");
        fs::create_dir_all(&tmp_blocker).unwrap();

        assert!(
            catalog
                .upsert_sync_anchor(
                    "schism",
                    SyncAnchor {
                        bar: 20,
                        pass: 1,
                        time: 50.0
                    }
                )
                .is_err()
        );
        assert!(catalog.remove_sync_anchor("schism", 1, 1).is_err());
        assert!(catalog.update_tabs_offset("schism", 9.9).is_err());
        assert!(catalog.update_tabs_unroll_repeats("schism", false).is_err());
        assert!(catalog.select_tabs_part("schism", Some("p1"), 5).is_err());
        assert!(catalog.select_tabs_part("schism", None, 5).is_err());

        assert_eq!(catalog.song_tabs_cfg("schism"), initial_tabs);
        assert_eq!(catalog.preferred_tabs_part("schism", "p1"), None);
        assert_eq!(fs::read(&songs_file).unwrap(), bytes_before);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_songsterr_url_roundtrip_preservation_and_omission() {
        let dir = mk_temp_dir("songsterr_url");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let url = "https://www.songsterr.com/a/wsa/tool-schism-bass-tab-s123";

        // Absent songsterr_url defaults to empty string and is omitted on write.
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"][0]["tabs"]["songsterr_url"] = json!(url);
        atomic_write_json(&songs_file, &raw).unwrap();

        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());
        assert_eq!(catalog.song_tabs_cfg("schism").songsterr_url, url);

        // Preserved across offset, part selection, import, and remove.
        let after_off = catalog.update_tabs_offset("schism", -0.5).unwrap();
        assert_eq!(after_off.songsterr_url, url);

        catalog
            .select_tabs_part("schism", None, 2)
            .expect("select default part");
        assert_eq!(catalog.song_tabs_cfg("schism").songsterr_url, url);

        let gp_src = dir.join("schism-new.gp");
        write_minimal_gp_file(&gp_src, "Schism New");
        let after_import = catalog
            .import_song_tab_file("schism", &gp_src)
            .expect("import valid gp");
        assert_eq!(after_import.songsterr_url, url);

        let after_remove = catalog
            .remove_song_tab_file("schism")
            .expect("remove tab file");
        assert_eq!(after_remove.songsterr_url, url);

        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(
            persisted["songs"][0]["tabs"]["songsterr_url"].as_str(),
            Some(url)
        );

        // Empty or whitespace songsterr_url is omitted from serialized JSON.
        let mut raw2: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw2["songs"][0]["tabs"]["songsterr_url"] = json!("   ");
        atomic_write_json(&songs_file, &raw2).unwrap();
        let mut catalog2 = SongCatalog::new(songs_file.clone(), songs_dir);
        assert_eq!(catalog2.song_tabs_cfg("schism").songsterr_url, "");
        catalog2.update_tabs_offset("schism", 0.25).unwrap();
        let persisted2: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert!(
            persisted2["songs"][0]["tabs"]
                .get("songsterr_url")
                .is_none(),
            "empty/whitespace songsterr_url must be omitted"
        );

        let _ = fs::remove_dir_all(&dir);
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

        let opus = sets
            .iter()
            .find(|s| s.label == "Tool - Pneuma - Opus High")
            .expect("opus set");
        assert_eq!(opus.origin, PresetSetOrigin::AutoGrouped);
        assert_eq!(opus.instrument, "bass");
        assert_eq!(opus.member_uuids, vec!["u1", "u2"]);
        assert_eq!(
            opus.id,
            auto_preset_set_id(&["u1".to_string(), "u2".to_string()])
        );
        assert_eq!(opus.scene_count(), 8);

        let gem = sets
            .iter()
            .find(|s| s.label == "Tool - Pneuma - Gemini Pro")
            .expect("gemini set");
        assert_eq!(gem.member_uuids, vec!["g1", "g2", "g3"]);
        assert_eq!(gem.scene_count(), 12);

        let setups = partition_song_setups(&linked, &sets);
        assert_eq!(setups.sets.len(), 2);
        let standalone_uuids: HashSet<&str> = setups
            .standalone_bass
            .iter()
            .map(|p| p.uuid.as_str())
            .collect();
        for grouped in ["u1", "u2", "g1", "g2", "g3"] {
            assert!(
                !standalone_uuids.contains(grouped),
                "{grouped} must be hidden from standalone list"
            );
        }
        for kept in [
            "i1", "d1a", "d1b", "d2", "b1", "b2", "b3", "b4", "b5", "s1", "s2", "o1", "c1",
        ] {
            assert!(
                standalone_uuids.contains(kept),
                "{kept} must remain standalone"
            );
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
        let manual = sets2
            .iter()
            .find(|s| s.id == "manual-1")
            .expect("manual set");
        assert_eq!(manual.origin, PresetSetOrigin::Manual);
        assert_eq!(manual.member_uuids, vec!["u1", "c1"]);
        // u2 lost u1 to manual-1 so it falls back to standalone
        let setups2 = partition_song_setups(&linked, &sets2);
        assert!(setups2.standalone_bass.iter().any(|p| p.uuid == "u2"));
        assert!(!setups2.standalone_bass.iter().any(|p| p.uuid == "u1"));
        assert!(!setups2.standalone_bass.iter().any(|p| p.uuid == "c1"));
        // Auto override attached to Gemini Pro without duplicating
        let gem2 = sets2
            .iter()
            .find(|s| s.member_uuids == vec!["g1", "g2", "g3"])
            .expect("gemini set");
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
        assert_eq!(
            parse_preset_series_suffix("Band - Song (Live) (2/4)"),
            Some(("Band - Song (Live)".to_string(), 2, 4))
        );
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
    fn test_catalog_reads_legacy_string_and_array_preset_links() {
        let dir = mk_temp_dir("mn_reads");
        let songs_dir = dir.join("songs");
        for slug in ["schism", "pneuma"] {
            let sd = songs_dir.join(slug);
            fs::create_dir_all(&sd).unwrap();
            fs::write(sd.join("full.flac"), b"dummy").unwrap();
        }
        let songs_file = dir.join("songs.json");
        let raw = json!({
            "preset_links": {
                "legacy-uuid": "schism",
                "shared-uuid": ["  schism ", "pneuma", "schism", "", "  "],
                "empty-uuid": ["", "   "]
            },
            "songs": [
                {
                    "slug": "schism",
                    "title": "Tool - Schism",
                    "tracks": { "full": "schism/full.flac" }
                },
                {
                    "slug": "pneuma",
                    "title": "Tool - Pneuma",
                    "tracks": { "full": "pneuma/full.flac" }
                }
            ]
        });
        atomic_write_json(&songs_file, &raw).unwrap();

        let catalog = SongCatalog::new(songs_file, songs_dir);
        assert_eq!(catalog.preset_linked_songs("legacy-uuid"), vec!["schism"]);
        assert_eq!(
            catalog.preset_linked_songs("shared-uuid"),
            vec!["schism", "pneuma"]
        );
        assert!(catalog.preset_linked_songs("empty-uuid").is_empty());
        assert!(catalog.preset_linked_songs("missing-uuid").is_empty());

        let presets = vec![
            mk_preset("Tool - Schism - Main", "legacy-uuid", "AI Bass"),
            mk_preset("Tool - Shared - Bass", "shared-uuid", "AI Bass"),
        ];
        let playable = catalog.list_playable_songs(&presets);
        let schism = playable.iter().find(|s| s.slug == "schism").unwrap();
        let pneuma = playable.iter().find(|s| s.slug == "pneuma").unwrap();
        assert_eq!(schism.linked.bass.len(), 2);
        assert_eq!(pneuma.linked.bass.len(), 1);
        assert_eq!(pneuma.linked.bass[0].uuid, "shared-uuid");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_additive_link_and_per_song_unlink() {
        let dir = mk_temp_dir("mn_link_unlink");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let pneuma_dir = songs_dir.join("pneuma");
        fs::create_dir_all(&pneuma_dir).unwrap();
        fs::write(pneuma_dir.join("full.flac"), b"dummy").unwrap();
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"].as_array_mut().unwrap().push(json!({
            "slug": "pneuma",
            "title": "Tool - Pneuma",
            "tracks": { "full": "pneuma/full.flac" }
        }));
        atomic_write_json(&songs_file, &raw).unwrap();

        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        // Linking a legacy single-string preset to a second song is additive and preserves first song
        catalog
            .link_preset_to_song("preset-uuid-1", "pneuma")
            .unwrap();
        assert_eq!(
            catalog.preset_linked_songs("preset-uuid-1"),
            vec!["schism", "pneuma"]
        );
        let disk1: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(
            disk1["preset_links"]["preset-uuid-1"],
            json!(["schism", "pneuma"])
        );

        // Re-linking to an already-linked song is idempotent (no duplicate)
        catalog
            .link_preset_to_song("preset-uuid-1", "schism")
            .unwrap();
        assert_eq!(
            catalog.preset_linked_songs("preset-uuid-1"),
            vec!["schism", "pneuma"]
        );

        // Linking a brand-new preset writes clean array format
        catalog.link_preset_to_song("new-uuid", "schism").unwrap();
        let disk2: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(disk2["preset_links"]["new-uuid"], json!(["schism"]));

        // Linking to an unlisted song slug on disk creates its songs[] entry losslessly
        catalog
            .link_preset_to_song("new-uuid", "lateralus")
            .unwrap();
        let disk3: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(
            disk3["preset_links"]["new-uuid"],
            json!(["schism", "lateralus"])
        );
        assert!(
            disk3["songs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["slug"] == "lateralus")
        );

        // Unlinking from one song removes only that song and leaves the other intact
        assert!(
            catalog
                .unlink_preset_from_song("preset-uuid-1", "schism")
                .unwrap()
        );
        assert_eq!(catalog.preset_linked_songs("preset-uuid-1"), vec!["pneuma"]);
        let disk4: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(disk4["preset_links"]["preset-uuid-1"], json!(["pneuma"]));

        // Unlinking a song that is not linked returns Ok(false)
        assert!(
            !catalog
                .unlink_preset_from_song("preset-uuid-1", "schism")
                .unwrap()
        );
        assert!(
            !catalog
                .unlink_preset_from_song("missing-uuid", "schism")
                .unwrap()
        );

        // Unlinking the last song removes the UUID key completely
        assert!(
            catalog
                .unlink_preset_from_song("preset-uuid-1", "pneuma")
                .unwrap()
        );
        assert!(catalog.preset_linked_songs("preset-uuid-1").is_empty());
        let disk5: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert!(disk5["preset_links"].get("preset-uuid-1").is_none());
        assert_eq!(disk5["top_level_meta"]["tool"], "sync-script");
        assert_eq!(disk5["songs"][0]["custom_song_field"], "preserve-me");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_song_ids_for_preset_and_typed_context() {
        let dir = mk_temp_dir("song_ids_and_context");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let pneuma_dir = songs_dir.join("pneuma");
        fs::create_dir_all(&pneuma_dir).unwrap();
        fs::write(pneuma_dir.join("full.flac"), b"dummy").unwrap();
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["preset_links"]["shared-uuid"] = json!(["schism", "pneuma"]);
        raw["songs"].as_array_mut().unwrap().push(json!({
            "slug": "pneuma",
            "title": "Tool - Pneuma",
            "match": ["pneuma", "tool pneuma"],
            "tracks": { "full": "pneuma/full.flac" },
            "preset_sets": [{
                "id": "set-1",
                "label": "Pneuma Rig",
                "instrument": "bass",
                "members": ["shared-uuid", "other-uuid"],
                "origin": "manual"
            }]
        }));
        atomic_write_json(&songs_file, &raw).unwrap();

        let catalog = SongCatalog::new(songs_file, songs_dir);
        let presets = vec![
            mk_preset("Tool - Shared - Bass", "shared-uuid", "AI Bass"),
            mk_preset("Tool - Pneuma - Auto", "auto-pneuma", "AI Bass"),
            mk_preset("Unlinked Preset", "other-uuid", "AI Bass"),
        ];

        // Multi-Song explicit link returns ALL linked Songs in order
        assert_eq!(
            catalog.song_ids_for_preset("Tool - Shared - Bass", "shared-uuid", "AI Bass"),
            vec!["schism", "pneuma"]
        );

        // find_song_for_preset honors preferred_slug when it is one of the linked Songs
        let preferred = catalog
            .find_song_for_preset(
                "Tool - Shared - Bass",
                "shared-uuid",
                "AI Bass",
                &presets,
                Some("pneuma"),
            )
            .unwrap();
        assert_eq!(preferred.slug, "pneuma");

        // Falls back to first playable linked Song when preferred_slug is not linked
        let fallback = catalog
            .find_song_for_preset(
                "Tool - Shared - Bass",
                "shared-uuid",
                "AI Bass",
                &presets,
                Some("other-song"),
            )
            .unwrap();
        assert_eq!(fallback.slug, "schism");

        // Unlinked AI bank preset falls back to AI suffix match
        assert_eq!(
            catalog.song_ids_for_preset("Tool - Pneuma - Auto", "auto-pneuma", "AI Bass"),
            vec!["pneuma"]
        );

        // Unlinked non-AI preset falls back to match prefix
        assert_eq!(
            catalog.song_ids_for_preset("Schism Custom Tone", "custom-u", "Custom Bass"),
            vec!["schism"]
        );

        // Typed editor context & match prefixes
        assert_eq!(catalog.song_match_prefixes("schism"), vec!["schism"]);
        assert_eq!(
            catalog.song_match_prefixes("pneuma"),
            vec!["pneuma", "tool pneuma"]
        );
        let ctx = catalog.preset_set_editor_context("pneuma");
        assert_eq!(ctx.match_prefixes, vec!["pneuma", "tool pneuma"]);
        assert_eq!(ctx.existing_records.len(), 1);
        assert_eq!(ctx.existing_records[0].id, "set-1");

        let linked_pneuma = catalog.linked_presets("pneuma", &presets);
        assert_eq!(linked_pneuma.bass.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_atomic_preset_set_crud_and_cross_song_reuse() {
        let dir = mk_temp_dir("atomic_preset_set_crud");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let pneuma_dir = songs_dir.join("pneuma");
        fs::create_dir_all(&pneuma_dir).unwrap();
        fs::write(pneuma_dir.join("full.flac"), b"dummy").unwrap();
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["preset_links"]["p-a"] = json!("schism");
        raw["preset_links"]["p-b"] = json!(["schism"]);
        raw["songs"][0]["preset_sets"] = json!([
            {
                "id": "set-1",
                "label": "Schism Rig",
                "instrument": "bass",
                "members": ["p-a", "p-b"],
                "origin": "manual"
            }
        ]);
        raw["songs"].as_array_mut().unwrap().push(json!({
            "slug": "pneuma",
            "title": "Tool - Pneuma",
            "tracks": { "full": "pneuma/full.flac" },
            "custom_pneuma": "keep"
        }));
        atomic_write_json(&songs_file, &raw).unwrap();

        let presets = vec![
            mk_preset("Bass A", "p-a", "AI Bass"),
            mk_preset("Bass B", "p-b", "AI Bass"),
            mk_preset("Bass C", "p-c", "AI Bass"),
            mk_preset("Guitar G", "g-1", "AI Guitar"),
        ];

        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        // Creating a Preset Set on pneuma reusing p-a (owned by schism) and brand-new p-c succeeds
        // and additively links BOTH members in the same atomic write.
        let created = catalog
            .create_manual_preset_set(
                "pneuma",
                "  Pneuma Shared Rig  ",
                "BASS",
                &["p-a".to_string(), "p-c".to_string()],
                &presets,
            )
            .expect("cross-song preset set create succeeds");
        assert_eq!(created.id, "set-1");
        assert_eq!(created.label, "Pneuma Shared Rig");
        assert_eq!(created.instrument, "bass");
        assert_eq!(created.members, vec!["p-a", "p-c"]);

        // schism link is preserved; p-a is now linked to both songs; p-c is linked to pneuma
        assert_eq!(catalog.preset_linked_songs("p-a"), vec!["schism", "pneuma"]);
        assert_eq!(catalog.preset_linked_songs("p-c"), vec!["pneuma"]);
        let disk_after_create: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(
            disk_after_create["preset_links"]["p-a"],
            json!(["schism", "pneuma"])
        );
        assert_eq!(disk_after_create["preset_links"]["p-c"], json!(["pneuma"]));

        // Inject timeline override & unknown metadata on pneuma's set-1, plus an auto record
        let mut raw_u: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw_u["songs"][1]["preset_sets"][0]["timeline"] = json!([
            { "time": 0.0, "scene": 1, "label": "Intro" },
            { "time": 20.0, "scene": 5, "label": "Verse" }
        ]);
        raw_u["songs"][1]["preset_sets"][0]["extra_meta"] = json!("preserve-set");
        raw_u["songs"][1]["preset_sets"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id": "auto:x1,x2",
                "label": "Auto Rig",
                "instrument": "bass",
                "members": ["x1", "x2"],
                "origin": "auto"
            }));
        atomic_write_json(&songs_file, &raw_u).unwrap();

        // Rejects mismatched instrument against all_presets
        let mismatch = catalog.create_manual_preset_set(
            "pneuma",
            "Bad Mix",
            "bass",
            &["p-b".to_string(), "g-1".to_string()],
            &presets,
        );
        assert!(mismatch.is_err());

        // Rejects intra-Song manual conflict
        let conflict = catalog.create_manual_preset_set(
            "pneuma",
            "Conflict",
            "bass",
            &["p-a".to_string(), "p-b".to_string()],
            &presets,
        );
        assert!(conflict.is_err());

        // Rejects updating an auto-grouped record
        let auto_err = catalog.update_manual_preset_set(
            "pneuma",
            "auto:x1,x2",
            "Nope",
            "bass",
            &["p-b".to_string(), "p-c".to_string()],
            &presets,
        );
        assert!(auto_err.is_err());

        // Valid update swaps in p-b (also linked to schism) and preserves timeline & extra_meta
        let updated = catalog
            .update_manual_preset_set(
                "pneuma",
                "set-1",
                "Updated Pneuma Rig",
                "bass",
                &["p-b".to_string(), "p-a".to_string(), "p-c".to_string()],
                &presets,
            )
            .expect("update succeeds");
        assert_eq!(updated.label, "Updated Pneuma Rig");
        assert_eq!(updated.members, vec!["p-b", "p-a", "p-c"]);
        assert_eq!(updated.timeline.as_ref().map(|v| v.len()), Some(2));
        assert_eq!(catalog.preset_linked_songs("p-b"), vec!["schism", "pneuma"]);
        let disk_after_upd: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(
            disk_after_upd["songs"][1]["preset_sets"][0]["extra_meta"],
            "preserve-set"
        );
        assert_eq!(disk_after_upd["songs"][1]["custom_pneuma"], "keep");

        // Delete removes ONLY pneuma's manual set, leaving schism's set and shared links intact
        catalog
            .delete_manual_preset_set("pneuma", "set-1")
            .expect("delete succeeds");
        let pneuma_sets = catalog.preset_set_editor_context("pneuma").existing_records;
        assert_eq!(pneuma_sets.len(), 1);
        assert_eq!(pneuma_sets[0].id, "auto:x1,x2");
        let schism_sets = catalog.preset_set_editor_context("schism").existing_records;
        assert_eq!(schism_sets.len(), 1);
        assert_eq!(schism_sets[0].id, "set-1");
        assert_eq!(catalog.preset_linked_songs("p-a"), vec!["schism", "pneuma"]);
        assert_eq!(catalog.preset_linked_songs("p-b"), vec!["schism", "pneuma"]);
        assert_eq!(catalog.preset_linked_songs("p-c"), vec!["pneuma"]);

        // Write-failure rollback leaves both cache and disk untouched for links and Preset Sets
        let bytes_before = fs::read(&songs_file).unwrap();
        let tmp_blocker = songs_file.with_extension("tmp.json");
        fs::create_dir_all(&tmp_blocker).unwrap();

        assert!(catalog.link_preset_to_song("fail-uuid", "pneuma").is_err());
        assert!(catalog.unlink_preset_from_song("p-a", "pneuma").is_err());
        assert!(
            catalog
                .create_manual_preset_set(
                    "pneuma",
                    "Fail Set",
                    "bass",
                    &["p-a".to_string(), "p-b".to_string()],
                    &presets,
                )
                .is_err()
        );
        assert!(catalog.delete_manual_preset_set("schism", "set-1").is_err());

        assert!(catalog.preset_linked_songs("fail-uuid").is_empty());
        assert_eq!(catalog.preset_linked_songs("p-a"), vec!["schism", "pneuma"]);
        assert_eq!(
            catalog
                .preset_set_editor_context("pneuma")
                .existing_records
                .len(),
            1
        );
        assert_eq!(
            catalog
                .preset_set_editor_context("schism")
                .existing_records
                .len(),
            1
        );
        assert_eq!(fs::read(&songs_file).unwrap(), bytes_before);

        fs::remove_dir_all(&tmp_blocker).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_manual_preset_set_validation_bounds_and_auto_non_conflict() {
        let dir = mk_temp_dir("manual_preset_set_validation");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        raw["songs"][0]["preset_sets"] = json!([
            {
                "id": "auto:u1,u2",
                "label": "Auto Pair",
                "instrument": "bass",
                "members": ["u1", "u2"],
                "origin": "auto",
                "timeline": [{ "time": 5.0, "scene": 2, "label": "Auto" }]
            }
        ]);
        atomic_write_json(&songs_file, &raw).unwrap();

        let presets = vec![
            mk_preset("B1", "u1", "AI Bass"),
            mk_preset("B2", "u2", "AI Bass"),
            mk_preset("B3", "u3", "AI Bass"),
            mk_preset("B4", "u4", "AI Bass"),
            mk_preset("B5", "u5", "AI Bass"),
            mk_preset("G1", "g1", "AI Guitar"),
            mk_preset("G2", "g2", "AI Guitar"),
            mk_preset("G3", "g3", "AI Guitar"),
            mk_preset("G4", "g4", "AI Guitar"),
        ];
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        let cases: Vec<(&str, &str, Vec<&str>, &str)> = vec![
            ("   ", "bass", vec!["u1", "u2"], "blank label"),
            ("Rig", "drums", vec!["u1", "u2"], "invalid instrument"),
            ("Rig", "bass", vec![], "0 members"),
            ("Rig", "bass", vec!["u1"], "1 member"),
            (
                "Rig",
                "bass",
                vec!["u1", "u2", "u3", "u4", "u5"],
                "5 members",
            ),
            ("Rig", "bass", vec!["u1", "u1"], "duplicate member"),
            ("Rig", "bass", vec!["u1", "  "], "empty uuid"),
        ];
        for (lbl, inst, mems, desc) in cases {
            let mv: Vec<String> = mems.into_iter().map(|s| s.to_string()).collect();
            assert!(
                catalog
                    .create_manual_preset_set("schism", lbl, inst, &mv, &presets)
                    .is_err(),
                "expected error for {desc}"
            );
        }

        // Unknown song slug
        assert!(
            catalog
                .create_manual_preset_set(
                    "missing-song",
                    "Rig",
                    "bass",
                    &["u1".to_string(), "u2".to_string()],
                    &presets,
                )
                .is_err()
        );

        // Auto override record does not block claiming a member in a manual set
        let m1 = catalog
            .create_manual_preset_set(
                "schism",
                "Manual Rig",
                "bass",
                &["u1".to_string(), "u3".to_string()],
                &presets,
            )
            .expect("auto override must not block manual set");
        assert_eq!(m1.id, "set-1");

        // Second manual set cannot reuse u3 (already claimed by manual set-1)
        assert!(
            catalog
                .create_manual_preset_set(
                    "schism",
                    "Conflicting Rig",
                    "bass",
                    &["u3".to_string(), "u4".to_string()],
                    &presets,
                )
                .is_err()
        );

        // Max 4 members succeeds
        let m2 = catalog
            .create_manual_preset_set(
                "schism",
                "Full Quad",
                "guitar",
                &[
                    "g1".to_string(),
                    "g2".to_string(),
                    "g3".to_string(),
                    "g4".to_string(),
                ],
                &presets,
            )
            .expect("4-member set succeeds");
        assert_eq!(m2.id, "set-2");
        assert_eq!(m2.members.len(), 4);

        // Deleting an auto record via manual delete is a no-op and preserves it
        catalog
            .delete_manual_preset_set("schism", "auto:u1,u2")
            .expect("deleting auto record via manual delete should be a no-op");
        let recs = catalog.preset_set_editor_context("schism").existing_records;
        assert!(recs.iter().any(|r| r.id == "auto:u1,u2"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_copyable_preset_sets_lists_manual_and_auto_from_other_songs() {
        let dir = mk_temp_dir("copyable_list");
        let songs_file = dir.join("songs.json");
        let songs_dir = dir.join("songs");
        fs::create_dir_all(&songs_dir).unwrap();

        let raw = json!({
            "preset_links": {
                "s-m1": ["schism"],
                "s-m2": ["schism"],
                "p-m1": ["pneuma"],
                "p-m2": ["pneuma"],
                "p-a1": ["pneuma"],
                "p-a2": ["pneuma"],
                "l-a1": ["lateralus"],
                "l-a2": ["lateralus"],
                "l-a3": ["lateralus"],
                "bad-1": ["lateralus"],
                "bad-g": ["lateralus"],
                "inc-1": ["lateralus"]
            },
            "songs": [
                {
                    "slug": "schism",
                    "title": "Tool - Schism",
                    "timelines": {
                        "bass": [{ "time": 0.0, "scene": 1, "label": "Schism Default" }],
                        "guitar": []
                    },
                    "preset_sets": [
                        {
                            "id": "set-1",
                            "label": "Schism Manual",
                            "instrument": "bass",
                            "members": ["s-m1", "s-m2"],
                            "origin": "manual"
                        }
                    ]
                },
                {
                    "slug": "pneuma",
                    "title": "Tool - Pneuma",
                    "preset_sets": [
                        {
                            "id": "set-1",
                            "label": "Pneuma Manual",
                            "instrument": "bass",
                            "members": ["p-m1", "p-m2"],
                            "origin": "manual",
                            "timeline": [{ "time": 12.0, "scene": 2, "label": "Pneuma Custom" }]
                        }
                    ]
                },
                {
                    "slug": "lateralus",
                    "title": "Tool - Lateralus",
                    "preset_sets": [
                        {
                            "id": "invalid-mix",
                            "label": "Bad Mix",
                            "instrument": "bass",
                            "members": ["bad-1", "bad-g"],
                            "origin": "manual"
                        }
                    ]
                }
            ]
        });
        atomic_write_json(&songs_file, &raw).unwrap();

        let presets = vec![
            mk_preset("Schism One", "s-m1", "AI Bass"),
            mk_preset("Schism Two", "s-m2", "AI Bass"),
            mk_preset("Pneuma One", "p-m1", "AI Bass"),
            mk_preset("Pneuma Two", "p-m2", "AI Bass"),
            mk_preset("Tool - Pneuma - Auto (1/2)", "p-a1", "AI Guitar"),
            mk_preset("Tool - Pneuma - Auto (2/2)", "p-a2", "AI Guitar"),
            mk_preset("Tool - Lateralus - Rig (1/3)", "l-a1", "AI Bass"),
            mk_preset("Tool - Lateralus - Rig (2/3)", "l-a2", "AI Bass"),
            mk_preset("Tool - Lateralus - Rig (3/3)", "l-a3", "AI Bass"),
            mk_preset("Bad Bass", "bad-1", "AI Bass"),
            mk_preset("Bad Guitar", "bad-g", "AI Guitar"),
            mk_preset("Incomplete (1/2)", "inc-1", "AI Bass"),
        ];

        let catalog = SongCatalog::new(songs_file, songs_dir);
        let copyable = catalog.copyable_preset_sets("schism", &presets);

        assert_eq!(copyable.len(), 3);
        assert!(copyable.iter().all(|c| c.source_song_slug != "schism"));

        // Sorted deterministically by (source_song_title, source_song_slug, label, set_id)
        assert_eq!(
            copyable[0],
            CopyablePresetSet {
                source_song_slug: "lateralus".to_string(),
                source_song_title: "Tool - Lateralus".to_string(),
                set_id: "auto:l-a1,l-a2,l-a3".to_string(),
                label: "Tool - Lateralus - Rig".to_string(),
                instrument: "bass".to_string(),
                origin: PresetSetOrigin::AutoGrouped,
                member_uuids: vec!["l-a1".to_string(), "l-a2".to_string(), "l-a3".to_string(),],
                member_names: vec![
                    "Tool - Lateralus - Rig (1/3)".to_string(),
                    "Tool - Lateralus - Rig (2/3)".to_string(),
                    "Tool - Lateralus - Rig (3/3)".to_string(),
                ],
            }
        );
        assert_eq!(
            copyable[1],
            CopyablePresetSet {
                source_song_slug: "pneuma".to_string(),
                source_song_title: "Tool - Pneuma".to_string(),
                set_id: "set-1".to_string(),
                label: "Pneuma Manual".to_string(),
                instrument: "bass".to_string(),
                origin: PresetSetOrigin::Manual,
                member_uuids: vec!["p-m1".to_string(), "p-m2".to_string()],
                member_names: vec!["Pneuma One".to_string(), "Pneuma Two".to_string()],
            }
        );
        assert_eq!(
            copyable[2],
            CopyablePresetSet {
                source_song_slug: "pneuma".to_string(),
                source_song_title: "Tool - Pneuma".to_string(),
                set_id: "auto:p-a1,p-a2".to_string(),
                label: "Tool - Pneuma - Auto".to_string(),
                instrument: "guitar".to_string(),
                origin: PresetSetOrigin::AutoGrouped,
                member_uuids: vec!["p-a1".to_string(), "p-a2".to_string()],
                member_names: vec![
                    "Tool - Pneuma - Auto (1/2)".to_string(),
                    "Tool - Pneuma - Auto (2/2)".to_string(),
                ],
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_copy_on_reuse_inherits_target_timeline_and_isolates_source() {
        let dir = mk_temp_dir("copy_on_reuse_isolation");
        let songs_file = dir.join("songs.json");
        let songs_dir = dir.join("songs");
        fs::create_dir_all(&songs_dir).unwrap();

        let raw = json!({
            "top_level_meta": { "keep": true },
            "preset_links": {
                "p-m1": ["pneuma"],
                "p-m2": ["pneuma"],
                "p-a1": ["pneuma"],
                "p-a2": ["pneuma"]
            },
            "songs": [
                {
                    "slug": "schism",
                    "title": "Tool - Schism",
                    "timelines": {
                        "bass": [{ "time": 0.0, "scene": 1, "label": "Schism Bass Default" }],
                        "guitar": [{ "time": 5.0, "scene": 1, "label": "Schism Guitar Default" }]
                    },
                    "custom_field": "keep-schism"
                },
                {
                    "slug": "pneuma",
                    "title": "Tool - Pneuma",
                    "timelines": {
                        "bass": [{ "time": 2.0, "scene": 1, "label": "Pneuma Bass Default" }],
                        "guitar": [{ "time": 4.0, "scene": 1, "label": "Pneuma Guitar Default" }]
                    },
                    "preset_sets": [
                        {
                            "id": "set-1",
                            "label": "Pneuma Manual",
                            "instrument": "bass",
                            "members": ["p-m1", "p-m2"],
                            "origin": "manual",
                            "timeline": [
                                { "time": 12.0, "scene": 2, "label": "Pneuma Custom" },
                                { "time": 34.0, "scene": 5, "label": "Pneuma Bridge" }
                            ],
                            "extra_source_meta": "untouched"
                        }
                    ]
                }
            ]
        });
        atomic_write_json(&songs_file, &raw).unwrap();

        let presets = vec![
            mk_preset("Pneuma One", "p-m1", "AI Bass"),
            mk_preset("Pneuma Two", "p-m2", "AI Bass"),
            mk_preset("Extra Bass", "b-extra", "AI Bass"),
            mk_preset("Tool - Pneuma - Auto (1/2)", "p-a1", "AI Guitar"),
            mk_preset("Tool - Pneuma - Auto (2/2)", "p-a2", "AI Guitar"),
        ];

        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);
        let copyable = catalog.copyable_preset_sets("schism", &presets);
        let src_manual = copyable
            .iter()
            .find(|c| c.origin == PresetSetOrigin::Manual)
            .expect("source manual set listed")
            .clone();
        let src_auto = copyable
            .iter()
            .find(|c| c.origin == PresetSetOrigin::AutoGrouped)
            .expect("source auto set listed")
            .clone();

        // Copy manual set onto schism (reordered/as-is) — atomically links members & starts with no override
        let copied_manual = catalog
            .create_manual_preset_set(
                "schism",
                &src_manual.label,
                &src_manual.instrument,
                &src_manual.member_uuids,
                &presets,
            )
            .expect("copy manual preset set");
        assert_eq!(copied_manual.origin, PresetSetOrigin::Manual);
        assert!(copied_manual.timeline.is_none());
        assert_eq!(
            catalog.preset_linked_songs("p-m1"),
            vec!["pneuma", "schism"]
        );
        assert_eq!(
            catalog.preset_linked_songs("p-m2"),
            vec!["pneuma", "schism"]
        );

        // Copy auto-grouped set onto schism — becomes independent Manual set with no override
        let copied_auto = catalog
            .create_manual_preset_set(
                "schism",
                &src_auto.label,
                &src_auto.instrument,
                &src_auto.member_uuids,
                &presets,
            )
            .expect("copy auto preset set");
        assert_eq!(copied_auto.origin, PresetSetOrigin::Manual);
        assert!(copied_auto.timeline.is_none());
        assert_eq!(
            catalog.preset_linked_songs("p-a1"),
            vec!["pneuma", "schism"]
        );
        assert_eq!(
            catalog.preset_linked_songs("p-a2"),
            vec!["pneuma", "schism"]
        );

        // Target Song inherits its own default Scene Change Timestamps, NOT source Song's override
        let schism_timelines = catalog.song_timelines("schism").unwrap();
        let schism_sets = catalog.song_preset_sets("schism", &presets);
        let schism_manual_view = schism_sets
            .iter()
            .find(|s| s.id == copied_manual.id)
            .expect("copied manual visible on schism");
        assert!(schism_manual_view.timeline_override.is_none());
        assert_eq!(
            schism_manual_view.effective_timeline(&schism_timelines),
            &[Marker {
                time: 0.0,
                scene: 1,
                label: "Schism Bass Default".to_string(),
            }]
        );
        let schism_auto_view = schism_sets
            .iter()
            .find(|s| s.id == copied_auto.id)
            .expect("copied auto visible on schism");
        assert!(schism_auto_view.timeline_override.is_none());
        assert_eq!(
            schism_auto_view.effective_timeline(&schism_timelines),
            &[Marker {
                time: 5.0,
                scene: 1,
                label: "Schism Guitar Default".to_string(),
            }]
        );

        // Editing the copy on schism (rename, reorder, swap in extra member) does not touch pneuma
        catalog
            .update_manual_preset_set(
                "schism",
                &copied_manual.id,
                "Schism Tweak",
                "bass",
                &["b-extra".to_string(), "p-m2".to_string()],
                &presets,
            )
            .expect("edit copy");
        // Write failure on copy leaves cache and disk unchanged
        let bytes_before_fail = fs::read(&songs_file).unwrap();
        let schism_sets_before_fail = catalog.song_preset_sets("schism", &presets);
        let pneuma_sets_before_fail = catalog.song_preset_sets("pneuma", &presets);
        let m1_links_before_fail = catalog.preset_linked_songs("p-m1");
        let m2_links_before_fail = catalog.preset_linked_songs("p-m2");
        let tmp_blocker = songs_file.with_extension("tmp.json");
        fs::create_dir_all(&tmp_blocker).unwrap();
        assert!(
            catalog
                .create_manual_preset_set(
                    "schism",
                    "Should Fail",
                    "bass",
                    &["p-m1".to_string(), "p-m2".to_string()],
                    &presets,
                )
                .is_err()
        );
        assert_eq!(fs::read(&songs_file).unwrap(), bytes_before_fail);
        assert_eq!(
            catalog.song_preset_sets("schism", &presets),
            schism_sets_before_fail
        );
        assert_eq!(
            catalog.song_preset_sets("pneuma", &presets),
            pneuma_sets_before_fail
        );
        assert_eq!(catalog.preset_linked_songs("p-m1"), m1_links_before_fail);
        assert_eq!(catalog.preset_linked_songs("p-m2"), m2_links_before_fail);
        fs::remove_dir_all(&tmp_blocker).unwrap();

        // Deleting both copies on schism leaves pneuma's sets, timeline override, metadata, and shared links intact
        catalog
            .delete_manual_preset_set("schism", &copied_manual.id)
            .expect("delete manual copy");
        catalog
            .delete_manual_preset_set("schism", &copied_auto.id)
            .expect("delete auto copy");

        assert!(
            catalog
                .preset_set_editor_context("schism")
                .existing_records
                .is_empty()
        );
        let schism_after_delete = catalog.song_preset_sets("schism", &presets);
        assert!(
            schism_after_delete
                .iter()
                .all(|s| s.origin != PresetSetOrigin::Manual)
        );
        assert!(
            schism_after_delete
                .iter()
                .all(|s| s.id != copied_manual.id && s.id != copied_auto.id)
        );
        let pneuma_sets = catalog.song_preset_sets("pneuma", &presets);
        assert_eq!(pneuma_sets.len(), 2);
        let pneuma_manual = pneuma_sets
            .iter()
            .find(|s| s.id == "set-1")
            .expect("source manual still intact");
        assert_eq!(pneuma_manual.label, "Pneuma Manual");
        assert_eq!(pneuma_manual.member_uuids, vec!["p-m1", "p-m2"]);
        assert_eq!(
            pneuma_manual.timeline_override.as_ref().map(|v| v.len()),
            Some(2)
        );
        let pneuma_auto = pneuma_sets
            .iter()
            .find(|s| s.origin == PresetSetOrigin::AutoGrouped)
            .expect("source auto still intact");
        assert_eq!(pneuma_auto.member_uuids, vec!["p-a1", "p-a2"]);

        // Shared links stay intact (deleting a copy never unlinks members)
        assert_eq!(
            catalog.preset_linked_songs("p-m1"),
            vec!["pneuma", "schism"]
        );
        assert_eq!(
            catalog.preset_linked_songs("p-m2"),
            vec!["pneuma", "schism"]
        );
        assert_eq!(
            catalog.preset_linked_songs("p-a1"),
            vec!["pneuma", "schism"]
        );
        assert_eq!(
            catalog.preset_linked_songs("p-a2"),
            vec!["pneuma", "schism"]
        );
        assert_eq!(catalog.preset_linked_songs("b-extra"), vec!["schism"]);

        let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(disk["top_level_meta"]["keep"], true);
        assert_eq!(disk["songs"][0]["custom_field"], "keep-schism");
        assert_eq!(
            disk["songs"][1]["preset_sets"][0]["extra_source_meta"],
            "untouched"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_create_manual_preset_set_on_folder_only_song() {
        let dir = mk_temp_dir("folder_only_preset_set");
        let songs_file = dir.join("songs.json");
        let songs_dir = dir.join("songs");
        let folder = songs_dir.join("new-folder-song");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("full.flac"), b"fake").unwrap();

        let presets = vec![
            PresetInfo {
                name: "Clean Bass".to_string(),
                uuid: "f-b1".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                name: "Drive Bass".to_string(),
                uuid: "f-b2".to_string(),
                bank: "My Bass".to_string(),
            },
        ];

        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);
        let playable = catalog.list_playable_songs(&presets);
        assert_eq!(playable.len(), 1);
        assert_eq!(playable[0].slug, "new-folder-song");

        let created = catalog
            .create_manual_preset_set(
                "new-folder-song",
                "Folder Set",
                "bass",
                &["f-b1".to_string(), "f-b2".to_string()],
                &presets,
            )
            .expect("create Preset Set on folder-only Song should succeed");
        assert_eq!(created.label, "Folder Set");
        assert_eq!(created.members, vec!["f-b1", "f-b2"]);

        let sets = catalog.song_preset_sets("new-folder-song", &presets);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].id, created.id);
        assert_eq!(catalog.preset_linked_songs("f-b1"), vec!["new-folder-song"]);
        assert_eq!(catalog.preset_linked_songs("f-b2"), vec!["new-folder-song"]);

        let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        assert_eq!(disk["songs"][0]["slug"], "new-folder-song");
        assert_eq!(disk["songs"][0]["preset_sets"][0]["label"], "Folder Set");

        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod preset_set_editor_projection_tests {
    use super::*;

    fn mk_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bias_pset_editor_proj_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mk_preset(uuid: &str, name: &str, bank: &str) -> PresetInfo {
        PresetInfo {
            uuid: uuid.to_string(),
            name: name.to_string(),
            bank: bank.to_string(),
        }
    }

    fn write_catalog(dir: &Path, raw: Value) -> (PathBuf, PathBuf) {
        let songs_file = dir.join("songs.json");
        let songs_dir = dir.join("songs");
        fs::create_dir_all(&songs_dir).unwrap();
        fs::write(&songs_file, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
        (songs_file, songs_dir)
    }

    #[test]
    fn shared_preset_badges_and_missing_pc_across_songs() {
        let dir = mk_temp_dir("shared_badges");
        let raw = json!({
            "preset_links": {
                "p1": ["schism"],
                "p2": ["schism", "pneuma"],
                "p3": ["schism", "pneuma", "lateralus"],
                "p4": ["pneuma", "lateralus"]
            },
            "songs": [
                { "slug": "schism", "title": "Schism" },
                { "slug": "pneuma", "title": "Pneuma" },
                { "slug": "lateralus", "title": "Lateralus" }
            ]
        });
        let (songs_file, songs_dir) = write_catalog(&dir, raw);
        let catalog = SongCatalog::new(songs_file, songs_dir);
        let presets = vec![
            mk_preset("p1", "Schism Bass Only", "AI Bass"),
            mk_preset("p2", "Tool Shared Two", "AI Bass"),
            mk_preset("p3", "Tool Shared Three", "AI Bass"),
            mk_preset("p4", "Other Song Bass", "AI Bass"),
        ];
        let mut pc_map = HashMap::new();
        pc_map.insert("p1".to_string(), 1);
        pc_map.insert("p3".to_string(), 3);

        let proj = catalog.preset_set_editor_projection("schism", None, "bass", &presets, &pc_map);
        let by_id = |id: &str| {
            proj.candidates
                .iter()
                .find(|c| c.preset.uuid == id)
                .unwrap()
        };

        assert!(!by_id("p1").is_shared_across_songs());
        assert_eq!(by_id("p1").shared_badge(), None);
        assert!(by_id("p1").is_linked_to_song);
        assert!(!by_id("p1").missing_pc);

        assert!(by_id("p2").is_shared_across_songs());
        assert_eq!(by_id("p2").shared_other_songs, vec!["pneuma"]);
        assert_eq!(by_id("p2").shared_badge().as_deref(), Some("Shared (1)"));
        assert!(by_id("p2").missing_pc);

        assert_eq!(by_id("p3").shared_other_songs, vec!["lateralus", "pneuma"]);
        assert_eq!(by_id("p3").shared_badge().as_deref(), Some("Shared (2)"));
        assert!(!by_id("p3").missing_pc);

        assert!(!by_id("p4").is_linked_to_song);
        assert_eq!(by_id("p4").shared_badge().as_deref(), Some("Shared (2)"));

        let linked_only = proj.eligible_candidates(&proj.initial_draft, false);
        assert_eq!(linked_only.len(), 3);
        let all_eligible = proj.eligible_candidates(&proj.initial_draft, true);
        assert_eq!(all_eligible.len(), 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_song_vs_cross_song_manual_conflicts_and_editing_self_exclusion() {
        let dir = mk_temp_dir("conflicts");
        let raw = json!({
            "preset_links": {
                "b1": ["schism", "pneuma"],
                "b2": ["schism"],
                "b3": ["schism", "pneuma"],
                "b4": ["pneuma"]
            },
            "songs": [
                {
                    "slug": "schism",
                    "title": "Schism",
                    "preset_sets": [
                        {
                            "id": "manual-1",
                            "label": "Schism Live Rig",
                            "instrument": "bass",
                            "origin": "manual",
                            "members": ["b1", "b2"]
                        }
                    ]
                },
                {
                    "slug": "pneuma",
                    "title": "Pneuma",
                    "preset_sets": [
                        {
                            "id": "manual-2",
                            "label": "Pneuma Live Rig",
                            "instrument": "bass",
                            "origin": "manual",
                            "members": ["b3", "b4"]
                        }
                    ]
                }
            ]
        });
        let (songs_file, songs_dir) = write_catalog(&dir, raw);
        let catalog = SongCatalog::new(songs_file, songs_dir);
        let presets = vec![
            mk_preset("b1", "B1", "AI Bass"),
            mk_preset("b2", "B2", "AI Bass"),
            mk_preset("b3", "B3", "AI Bass"),
            mk_preset("b4", "B4", "AI Bass"),
        ];
        let pc_map = HashMap::new();

        // Create mode on Schism: b1/b2 are claimed by manual-1; b3/b4 (used on Pneuma) are NOT conflicting.
        let create_proj =
            catalog.preset_set_editor_projection("schism", None, "bass", &presets, &pc_map);
        assert!(create_proj.claimed_by_other_manual.contains("b1"));
        assert!(create_proj.claimed_by_other_manual.contains("b2"));
        assert!(!create_proj.claimed_by_other_manual.contains("b3"));
        assert!(!create_proj.claimed_by_other_manual.contains("b4"));

        let eligible: Vec<&str> = create_proj
            .eligible_candidates(&create_proj.initial_draft, true)
            .into_iter()
            .map(|c| c.preset.uuid.as_str())
            .collect();
        assert_eq!(eligible, vec!["b3", "b4"]);

        // Edit mode on Schism's manual-1: its own members b1/b2 must NOT conflict with themselves.
        let existing_set = catalog
            .song_preset_sets("schism", &presets)
            .into_iter()
            .find(|s| s.id == "manual-1")
            .unwrap();
        let edit_proj = catalog.preset_set_editor_projection(
            "schism",
            Some(&existing_set),
            "bass",
            &presets,
            &pc_map,
        );
        assert!(edit_proj.claimed_by_other_manual.is_empty());
        assert_eq!(edit_proj.editing_set_id.as_deref(), Some("manual-1"));
        assert_eq!(edit_proj.initial_draft.label, "Schism Live Rig");
        assert_eq!(edit_proj.initial_draft.members, vec!["b1", "b2"]);
        assert!(edit_proj.is_saveable(&edit_proj.initial_draft, &presets));
        assert!(edit_proj.copyable_sets.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn draft_instrument_toggle_prunes_and_enforces_bounds_and_validation() {
        let presets = vec![
            mk_preset("b1", "Bass 1", "AI Bass"),
            mk_preset("b2", "Bass 2", "AI Bass"),
            mk_preset("b3", "Bass 3", "AI Bass"),
            mk_preset("b4", "Bass 4", "AI Bass"),
            mk_preset("b5", "Bass 5", "AI Bass"),
            mk_preset("g1", "Guitar 1", "AI Guitar"),
        ];
        let claimed: HashSet<String> = ["b_claimed".to_string()].into_iter().collect();

        let mut draft = PresetSetEditorDraft::new_create("bass");
        assert!(!draft.is_saveable(&claimed, &presets));
        assert_eq!(
            draft.validation_error(&claimed, &presets).as_deref(),
            Some("Preset Set name is required.")
        );

        draft.set_label("My Set");
        assert!(!draft.is_saveable(&claimed, &presets));
        assert!(
            draft
                .validation_error(&claimed, &presets)
                .unwrap()
                .contains("2–4")
        );

        assert!(draft.add_member("b1", &claimed).is_ok());
        assert!(draft.add_member("b1", &claimed).is_err()); // duplicate
        assert!(draft.add_member("b_claimed", &claimed).is_err()); // conflict
        assert!(!draft.is_saveable(&claimed, &presets));

        assert!(draft.add_member("b2", &claimed).is_ok());
        assert!(draft.is_saveable(&claimed, &presets));
        assert!(draft.validation_error(&claimed, &presets).is_none());

        assert!(draft.add_member("b3", &claimed).is_ok());
        assert!(draft.add_member("b4", &claimed).is_ok());
        assert!(draft.add_member("b5", &claimed).is_err()); // max 4

        // Reorder checks
        assert!(!draft.move_member(0, -1));
        assert!(!draft.move_member(3, 1));
        assert!(draft.move_member(2, -1));
        assert_eq!(draft.members, vec!["b1", "b3", "b2", "b4"]);
        assert!(draft.remove_member("b3"));
        assert_eq!(draft.members, vec!["b1", "b2", "b4"]);

        // Instrument toggle no-op on same instrument
        assert!(!draft.set_instrument("bass", &presets));
        // Toggle to guitar prunes all bass members
        assert!(draft.set_instrument("guitar", &presets));
        assert_eq!(draft.instrument, "guitar");
        assert!(draft.members.is_empty());
        assert!(!draft.is_saveable(&claimed, &presets));

        // Direct mismatch validation matches SongCatalog predicate
        draft.members = vec!["b1".to_string(), "g1".to_string()];
        assert!(
            draft
                .validation_error(&claimed, &presets)
                .unwrap()
                .contains("belongs to bass, not guitar")
        );
    }

    #[test]
    fn copy_on_reuse_prefill_manual_and_auto_grouped_stays_independent() {
        let dir = mk_temp_dir("copy_on_reuse");
        let raw = json!({
            "preset_links": {
                "a1": ["source-auto"],
                "a2": ["source-auto"],
                "m1": ["source-manual"],
                "m2": ["source-manual"]
            },
            "songs": [
                {
                    "slug": "source-auto",
                    "title": "Alpha Auto",
                    "match_prefixes": ["Alpha"]
                },
                {
                    "slug": "source-manual",
                    "title": "Beta Manual",
                    "preset_sets": [
                        {
                            "id": "m-set-1",
                            "label": "Beta Rig",
                            "instrument": "guitar",
                            "origin": "manual",
                            "members": ["m1", "m2"]
                        }
                    ]
                },
                {
                    "slug": "target",
                    "title": "Target Song"
                }
            ]
        });
        let (songs_file, songs_dir) = write_catalog(&dir, raw);
        let mut catalog = SongCatalog::new(songs_file, songs_dir);
        let presets = vec![
            mk_preset("a1", "Alpha - Lead (1/2)", "AI Bass"),
            mk_preset("a2", "Alpha - Lead (2/2)", "AI Bass"),
            mk_preset("m1", "Beta Clean", "AI Guitar"),
            mk_preset("m2", "Beta Crunch", "AI Guitar"),
        ];
        let pc_map = HashMap::new();

        let proj = catalog.preset_set_editor_projection("target", None, "bass", &presets, &pc_map);
        assert_eq!(proj.copyable_sets.len(), 2);

        let auto_src = proj
            .copyable_sets
            .iter()
            .find(|c| c.origin == PresetSetOrigin::AutoGrouped)
            .unwrap();
        let manual_src = proj
            .copyable_sets
            .iter()
            .find(|c| c.origin == PresetSetOrigin::Manual)
            .unwrap();

        let mut draft_auto = proj.initial_draft.clone();
        draft_auto.apply_copy_source(auto_src);
        assert!(draft_auto.editing_set_id.is_none());
        assert_eq!(draft_auto.instrument, "bass");
        assert_eq!(draft_auto.members, vec!["a1", "a2"]);
        assert!(proj.is_saveable(&draft_auto, &presets));

        let mut draft_manual = proj.initial_draft.clone();
        draft_manual.apply_copy_source(manual_src);
        assert!(draft_manual.editing_set_id.is_none());
        assert_eq!(draft_manual.label, "Beta Rig");
        assert_eq!(draft_manual.instrument, "guitar");
        assert_eq!(draft_manual.members, vec!["m1", "m2"]);
        assert!(proj.is_saveable(&draft_manual, &presets));

        // Saving onto target must not mutate source-manual's set
        catalog
            .create_manual_preset_set(
                "target",
                &draft_manual.label,
                &draft_manual.instrument,
                &draft_manual.members,
                &presets,
            )
            .unwrap();
        let src_sets = catalog.song_preset_sets("source-manual", &presets);
        assert_eq!(src_sets.len(), 1);
        assert_eq!(src_sets[0].label, "Beta Rig");
        assert_eq!(src_sets[0].member_uuids, vec!["m1", "m2"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_catalog_read_invariant_regardless_of_preset_count() {
        let dir = mk_temp_dir("single_read");
        let raw = json!({
            "preset_links": {
                "p-0": ["schism", "pneuma"],
                "p-1": ["schism"]
            },
            "songs": [
                { "slug": "schism", "title": "Schism" },
                { "slug": "pneuma", "title": "Pneuma" }
            ]
        });
        let (songs_file, songs_dir) = write_catalog(&dir, raw);
        let catalog = SongCatalog::new(songs_file, songs_dir);
        let pc_map = HashMap::new();

        let small: Vec<PresetInfo> = (0..5)
            .map(|i| mk_preset(&format!("p-{i}"), &format!("Preset {i}"), "AI Bass"))
            .collect();
        catalog.reset_read_count();
        let proj_small =
            catalog.preset_set_editor_projection("schism", None, "bass", &small, &pc_map);
        assert_eq!(proj_small.candidates.len(), 5);
        assert_eq!(catalog.read_count(), 1);

        let large: Vec<PresetInfo> = (0..250)
            .map(|i| mk_preset(&format!("p-{i}"), &format!("Preset {i}"), "AI Bass"))
            .collect();
        catalog.reset_read_count();
        let proj_large =
            catalog.preset_set_editor_projection("schism", None, "bass", &large, &pc_map);
        assert_eq!(proj_large.candidates.len(), 250);
        assert_eq!(catalog.read_count(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod song_picker_projection_tests {
    use super::*;

    fn mk_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bias_song_picker_proj_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_playable_song(songs_dir: &Path, slug: &str) {
        let dir = songs_dir.join(slug);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("full.flac"), b"fake").unwrap();
    }

    #[test]
    fn classifies_auto_matched_auto_rematch_explicit_and_combined_presets() {
        let dir = mk_temp_dir("classify");
        let songs_dir = dir.join("songs");
        let songs_file = dir.join("songs.json");
        write_playable_song(&songs_dir, "song-a");
        write_playable_song(&songs_dir, "song-b");

        let cfg = json!({
            "preset_links": {
                "u-ai-explicit-only-a": ["song-a"],
                "u-custom-a": ["song-a"],
                "u-ai-combined": ["song-a", "song-b"]
            },
            "songs": [
                {
                    "slug": "song-a",
                    "title": "Song A",
                    "match": ["song a"],
                    "duration": 210.0,
                    "timelines": { "bass": [], "guitar": [] }
                },
                {
                    "slug": "song-b",
                    "title": "Song B",
                    "match": ["song b"],
                    "duration": 180.0,
                    "timelines": { "bass": [], "guitar": [] }
                }
            ]
        });
        fs::write(&songs_file, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

        let presets = vec![
            PresetInfo {
                name: "Song A - Auto Bass".to_string(),
                uuid: "u-ai-auto".to_string(),
                bank: "AI Bass".to_string(),
            },
            PresetInfo {
                name: "Song A - Explicit Guitar".to_string(),
                uuid: "u-ai-explicit-only-a".to_string(),
                bank: "AI Guitar".to_string(),
            },
            PresetInfo {
                name: "My Custom Tone".to_string(),
                uuid: "u-custom-a".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                name: "Song A - Shared Bass".to_string(),
                uuid: "u-ai-combined".to_string(),
                bank: "AI Bass".to_string(),
            },
        ];

        let catalog = SongCatalog::new(songs_file, songs_dir);
        let pc_map = HashMap::new();
        let proj = catalog.song_picker_projection(
            &presets,
            &pc_map,
            SongPickerActive {
                song_slug: Some("song-a"),
                ..Default::default()
            },
        );

        assert_eq!(proj.songs.len(), 2);
        let song_a = proj.songs.iter().find(|s| s.slug == "song-a").unwrap();
        assert_eq!(song_a.title, "Song A");
        assert_eq!(song_a.duration, 210.0);
        assert!(song_a.preset_sets.is_empty());
        assert_eq!(song_a.standalone_presets.len(), 4);

        let by_uuid = |uuid: &str| {
            song_a
                .standalone_presets
                .iter()
                .find(|p| p.preset.uuid == uuid)
                .unwrap()
        };

        let auto_p = by_uuid("u-ai-auto");
        assert_eq!(auto_p.link_kind, PresetLinkKind::AutoMatched);
        assert_eq!(auto_p.short_label, "Auto Bass");
        assert_eq!(auto_p.instrument_label, "Bass");
        assert!(!auto_p.has_pc);
        assert!(auto_p.shared_song_slugs.is_empty());

        let rematch_p = by_uuid("u-ai-explicit-only-a");
        assert_eq!(rematch_p.link_kind, PresetLinkKind::AutoRematch);
        assert_eq!(rematch_p.short_label, "Explicit Guitar");
        assert_eq!(rematch_p.instrument_label, "Guitar");
        assert!(rematch_p.shared_song_slugs.is_empty());

        let custom_p = by_uuid("u-custom-a");
        assert_eq!(custom_p.link_kind, PresetLinkKind::ExplicitUnlinkable);
        assert_eq!(custom_p.short_label, "My Custom Tone");
        assert_eq!(custom_p.instrument_label, "Bass");
        assert!(custom_p.shared_song_slugs.is_empty());

        let combined_p = by_uuid("u-ai-combined");
        assert_eq!(combined_p.link_kind, PresetLinkKind::ExplicitUnlinkable);
        assert_eq!(combined_p.short_label, "Shared Bass");
        assert_eq!(combined_p.shared_song_slugs, vec!["song-b".to_string()]);

        assert!(song_a.has_missing_pc);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aggregate_sync_midi_status_on_preset_sets() {
        let dir = mk_temp_dir("sync_midi");
        let songs_dir = dir.join("songs");
        let songs_file = dir.join("songs.json");
        write_playable_song(&songs_dir, "pneuma");

        let cfg = json!({
            "preset_links": {
                "m1": ["pneuma"],
                "m2": ["pneuma"],
                "g1": ["pneuma"],
                "g2": ["pneuma"]
            },
            "songs": [
                {
                    "slug": "pneuma",
                    "title": "Pneuma",
                    "match": ["pneuma"],
                    "duration": 700.0,
                    "timelines": { "bass": [], "guitar": [] },
                    "preset_sets": [
                        {
                            "id": "set-complete",
                            "label": "Pneuma - Full Rig",
                            "instrument": "bass",
                            "members": ["m1", "m2"],
                            "origin": "manual"
                        },
                        {
                            "id": "set-partial",
                            "label": "Pneuma - Partial Guitar",
                            "instrument": "guitar",
                            "members": ["g1", "g2"],
                            "origin": "manual"
                        }
                    ]
                }
            ]
        });
        fs::write(&songs_file, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

        let presets = vec![
            PresetInfo {
                name: "Pneuma Bass 1".to_string(),
                uuid: "m1".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                name: "Pneuma Bass 2".to_string(),
                uuid: "m2".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                name: "Pneuma Guitar 1".to_string(),
                uuid: "g1".to_string(),
                bank: "My Guitar".to_string(),
            },
            PresetInfo {
                name: "Pneuma Guitar 2".to_string(),
                uuid: "g2".to_string(),
                bank: "My Guitar".to_string(),
            },
        ];

        let mut pc_map = HashMap::new();
        pc_map.insert("m1".to_string(), 1);
        pc_map.insert("m2".to_string(), 2);
        pc_map.insert("g1".to_string(), 3);
        // g2 intentionally missing MIDI PC mapping

        let catalog = SongCatalog::new(songs_file, songs_dir);
        let proj = catalog.song_picker_projection(&presets, &pc_map, SongPickerActive::default());
        let song = &proj.songs[0];

        assert!(song.standalone_presets.is_empty());
        assert_eq!(song.preset_sets.len(), 2);
        assert!(song.has_missing_pc);

        let complete = song
            .preset_sets
            .iter()
            .find(|s| s.set.id == "set-complete")
            .unwrap();
        assert!(!complete.has_missing_pc);
        assert_eq!(complete.short_label, "Full Rig");
        assert_eq!(complete.instrument_label, "Bass");
        assert_eq!(complete.scene_count, 8);
        assert_eq!(complete.member0_bank, "My Bass");

        let partial = song
            .preset_sets
            .iter()
            .find(|s| s.set.id == "set-partial")
            .unwrap();
        assert!(partial.has_missing_pc);
        assert_eq!(partial.short_label, "Partial Guitar");
        assert_eq!(partial.instrument_label, "Guitar");
        assert_eq!(partial.scene_count, 8);
        assert_eq!(partial.member0_bank, "My Guitar");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_song_shared_link_unlink_does_not_mutate_other_song() {
        let dir = mk_temp_dir("shared_unlink");
        let songs_dir = dir.join("songs");
        let songs_file = dir.join("songs.json");
        write_playable_song(&songs_dir, "song-a");
        write_playable_song(&songs_dir, "song-b");

        let cfg = json!({
            "preset_links": {
                "shared-1": ["song-a", "song-b"]
            },
            "songs": [
                {
                    "slug": "song-a",
                    "title": "Song A",
                    "match": ["song a"],
                    "timelines": { "bass": [], "guitar": [] }
                },
                {
                    "slug": "song-b",
                    "title": "Song B",
                    "match": ["song b"],
                    "timelines": { "bass": [], "guitar": [] }
                }
            ]
        });
        fs::write(&songs_file, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

        let presets = vec![PresetInfo {
            name: "Shared Bass".to_string(),
            uuid: "shared-1".to_string(),
            bank: "My Bass".to_string(),
        }];

        let mut catalog = SongCatalog::new(songs_file, songs_dir);
        let pc_map = HashMap::new();

        let before = catalog.song_picker_projection(&presets, &pc_map, SongPickerActive::default());
        let a_row = before.songs.iter().find(|s| s.slug == "song-a").unwrap();
        let b_row = before.songs.iter().find(|s| s.slug == "song-b").unwrap();
        assert_eq!(
            a_row.standalone_presets[0].link_kind,
            PresetLinkKind::ExplicitUnlinkable
        );
        assert_eq!(
            a_row.standalone_presets[0].shared_song_slugs,
            vec!["song-b".to_string()]
        );
        assert_eq!(
            b_row.standalone_presets[0].shared_song_slugs,
            vec!["song-a".to_string()]
        );

        assert!(
            catalog
                .unlink_preset_from_song("shared-1", "song-a")
                .unwrap()
        );

        let after = catalog.song_picker_projection(&presets, &pc_map, SongPickerActive::default());
        let a_after = after.songs.iter().find(|s| s.slug == "song-a").unwrap();
        let b_after = after.songs.iter().find(|s| s.slug == "song-b").unwrap();
        assert!(a_after.standalone_presets.is_empty());
        assert_eq!(b_after.standalone_presets.len(), 1);
        assert_eq!(
            b_after.standalone_presets[0].link_kind,
            PresetLinkKind::ExplicitUnlinkable
        );
        assert!(b_after.standalone_presets[0].shared_song_slugs.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copyable_sets_availability_and_connect_active_eligibility() {
        let dir = mk_temp_dir("copy_connect");
        let songs_dir = dir.join("songs");
        let songs_file = dir.join("songs.json");
        write_playable_song(&songs_dir, "song-a");
        write_playable_song(&songs_dir, "song-b");

        let cfg = json!({
            "preset_links": {
                "a1": ["song-a"],
                "a2": ["song-a"]
            },
            "songs": [
                {
                    "slug": "song-a",
                    "title": "Song A",
                    "match": ["song a"],
                    "timelines": { "bass": [], "guitar": [] },
                    "preset_sets": [
                        {
                            "id": "set-1",
                            "label": "Song A Rig",
                            "instrument": "bass",
                            "members": ["a1", "a2"],
                            "origin": "manual"
                        }
                    ]
                },
                {
                    "slug": "song-b",
                    "title": "Song B",
                    "match": ["song b"],
                    "timelines": { "bass": [], "guitar": [] }
                }
            ]
        });
        fs::write(&songs_file, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

        let presets = vec![
            PresetInfo {
                name: "A1".to_string(),
                uuid: "a1".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                name: "A2".to_string(),
                uuid: "a2".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                name: "Unlinked Guitar".to_string(),
                uuid: "u-unlinked".to_string(),
                bank: "My Guitar".to_string(),
            },
        ];

        let catalog = SongCatalog::new(songs_file, songs_dir);
        let pc_map = HashMap::new();

        // Eligible to connect unlinked active preset to song-b
        let p_eligible = catalog.song_picker_projection(
            &presets,
            &pc_map,
            SongPickerActive {
                song_slug: Some("song-b"),
                preset_uuid: "u-unlinked",
                preset_name: "Unlinked Guitar",
                preset_bank: "My Guitar",
                preset_set_active: false,
            },
        );
        let song_a = p_eligible
            .songs
            .iter()
            .find(|s| s.slug == "song-a")
            .unwrap();
        let song_b = p_eligible
            .songs
            .iter()
            .find(|s| s.slug == "song-b")
            .unwrap();
        assert!(!song_a.has_copyable_sets);
        assert!(song_b.has_copyable_sets);
        assert_eq!(
            p_eligible.connect_active,
            Some(SongPickerConnectActive {
                song_slug: "song-b".to_string(),
                preset_uuid: "u-unlinked".to_string(),
                preset_name: "Unlinked Guitar".to_string(),
                instrument_label: "Guitar".to_string(),
            })
        );

        // Already linked to active song -> None
        let p_linked = catalog.song_picker_projection(
            &presets,
            &pc_map,
            SongPickerActive {
                song_slug: Some("song-a"),
                preset_uuid: "a1",
                preset_name: "A1",
                preset_bank: "My Bass",
                preset_set_active: false,
            },
        );
        assert_eq!(p_linked.connect_active, None);

        // Active Preset Set -> None
        let p_set_active = catalog.song_picker_projection(
            &presets,
            &pc_map,
            SongPickerActive {
                song_slug: Some("song-b"),
                preset_uuid: "u-unlinked",
                preset_name: "Unlinked Guitar",
                preset_bank: "My Guitar",
                preset_set_active: true,
            },
        );
        assert_eq!(p_set_active.connect_active, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_mastery_state_helpers_aliases_and_json_roundtrip() {
        assert_eq!(MasteryState::default(), MasteryState::NotStarted);
        assert_eq!(MasteryState::NotStarted.label(), "Not Started");
        assert_eq!(MasteryState::InProgress.label(), "In Progress");
        assert_eq!(MasteryState::Learned.label(), "Learned");

        // cycle_next wraps cleanly
        assert_eq!(
            MasteryState::NotStarted.cycle_next(),
            MasteryState::InProgress
        );
        assert_eq!(MasteryState::InProgress.cycle_next(), MasteryState::Learned);
        assert_eq!(MasteryState::Learned.cycle_next(), MasteryState::NotStarted);

        // promote_from_clean is upward-only
        assert_eq!(
            MasteryState::NotStarted.promote_from_clean(80),
            MasteryState::InProgress
        );
        assert_eq!(
            MasteryState::InProgress.promote_from_clean(60),
            MasteryState::InProgress
        );
        assert_eq!(
            MasteryState::Learned.promote_from_clean(75),
            MasteryState::Learned
        );
        assert_eq!(
            MasteryState::NotStarted.promote_from_clean(100),
            MasteryState::Learned
        );
        assert_eq!(
            MasteryState::InProgress.promote_from_clean(115),
            MasteryState::Learned
        );

        // Backward-compatible deserialization aliases & unknown fallback
        assert_eq!(
            MasteryState::from_str_lossy("not_started"),
            MasteryState::NotStarted
        );
        assert_eq!(
            MasteryState::from_str_lossy("new"),
            MasteryState::NotStarted
        );
        assert_eq!(
            MasteryState::from_str_lossy("in_progress"),
            MasteryState::InProgress
        );
        assert_eq!(
            MasteryState::from_str_lossy("learning"),
            MasteryState::InProgress
        );
        assert_eq!(
            MasteryState::from_str_lossy("clean_slow"),
            MasteryState::InProgress
        );
        assert_eq!(
            MasteryState::from_str_lossy("learned"),
            MasteryState::Learned
        );
        assert_eq!(
            MasteryState::from_str_lossy("mastered"),
            MasteryState::Learned
        );
        assert_eq!(
            MasteryState::from_str_lossy("bogus_state"),
            MasteryState::NotStarted
        );

        // Default fields are omitted from songs.json, populated fields round-trip, speed clamped 25..=150
        let dir = mk_temp_dir("mastery_json_roundtrip");
        let (songs_file, songs_dir) = super::tests::seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        let default_loop = SavedLoop {
            id: "def".to_string(),
            label: "Default".to_string(),
            start_s: 0.0,
            end_s: 4.0,
            start_coord: None,
            end_coord: None,
            mastery: MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        catalog.add_song_loop("schism", default_loop).unwrap();
        let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        let raw_def = disk["songs"][0]["loops"][0].as_object().unwrap();
        assert!(!raw_def.contains_key("mastery"));
        assert!(!raw_def.contains_key("best_clean_speed_pct"));
        assert!(!raw_def.contains_key("practice_time_s"));
        assert!(!raw_def.contains_key("last_practiced_at"));

        let stats_loop = SavedLoop {
            id: "stats".to_string(),
            label: "Stats".to_string(),
            start_s: 5.0,
            end_s: 9.0,
            start_coord: None,
            end_coord: None,
            mastery: MasteryState::InProgress,
            best_clean_speed_pct: Some(200),
            practice_time_s: 42,
            last_practiced_at: Some("2026-03-04T05:06:07Z".to_string()),
        };
        catalog.add_song_loop("schism", stats_loop).unwrap();
        let loaded = catalog.song_loops("schism");
        assert_eq!(loaded[1].mastery, MasteryState::InProgress);
        assert_eq!(loaded[1].best_clean_speed_pct, Some(150));
        assert_eq!(loaded[1].practice_time_s, 42);
        assert_eq!(
            loaded[1].last_practiced_at.as_deref(),
            Some("2026-03-04T05:06:07Z")
        );

        // Legacy alias + below-min speed clamp on load from disk
        let mut on_disk: Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        on_disk["songs"][0]["loops"][0]["mastery"] = json!("clean_slow");
        on_disk["songs"][0]["loops"][0]["best_clean_speed_pct"] = json!(10);
        on_disk["songs"][0]["loops"][1]["mastery"] = json!("mastered");
        fs::write(&songs_file, serde_json::to_string_pretty(&on_disk).unwrap()).unwrap();

        let reloaded = catalog.song_loops("schism");
        assert_eq!(reloaded[0].mastery, MasteryState::InProgress);
        assert_eq!(reloaded[0].best_clean_speed_pct, Some(25));
        assert_eq!(reloaded[1].mastery, MasteryState::Learned);

        // update_song_loop preserves mastery/practice fields on rename
        let mut renamed = reloaded[1].clone();
        renamed.label = "Renamed Stats".to_string();
        let after_rename = catalog.update_song_loop("schism", renamed).unwrap();
        assert_eq!(after_rename[1].label, "Renamed Stats");
        assert_eq!(after_rename[1].mastery, MasteryState::Learned);
        assert_eq!(after_rename[1].best_clean_speed_pct, Some(150));
        assert_eq!(after_rename[1].practice_time_s, 42);
        assert_eq!(
            after_rename[1].last_practiced_at.as_deref(),
            Some("2026-03-04T05:06:07Z")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cycle_loop_mastery_and_list_repertoire_songs_single_pass() {
        let dir = mk_temp_dir("repertoire_catalog");
        let (songs_file, songs_dir) = super::tests::seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());
        catalog
            .add_song_loop(
                "schism",
                SavedLoop {
                    id: "verse".to_string(),
                    label: "Verse".to_string(),
                    start_s: 2.0,
                    end_s: 6.0,
                    start_coord: None,
                    end_coord: None,
                    mastery: MasteryState::NotStarted,
                    best_clean_speed_pct: Some(85),
                    practice_time_s: 30,
                    last_practiced_at: Some("2026-04-01T00:00:00Z".to_string()),
                },
            )
            .unwrap();

        // Atomic cycle_loop_mastery takes &self and preserves other fields
        assert_eq!(
            catalog.cycle_loop_mastery("schism", "verse").unwrap(),
            MasteryState::InProgress
        );
        assert_eq!(
            catalog.cycle_loop_mastery("schism", "verse").unwrap(),
            MasteryState::Learned
        );
        let loops_after = catalog.song_loops("schism");
        assert_eq!(loops_after[0].mastery, MasteryState::Learned);
        assert_eq!(loops_after[0].best_clean_speed_pct, Some(85));
        assert_eq!(loops_after[0].practice_time_s, 30);
        assert_eq!(
            loops_after[0].last_practiced_at.as_deref(),
            Some("2026-04-01T00:00:00Z")
        );
        assert!(catalog.cycle_loop_mastery("schism", "missing").is_err());

        // Single-pass list_repertoire_songs performs one locked catalog read
        let before_reads = catalog.read_count();
        let rep = catalog.list_repertoire_songs();
        assert_eq!(catalog.read_count(), before_reads + 1);
        let schism = rep
            .iter()
            .find(|s| s.slug == "schism")
            .expect("schism in repertoire");
        assert_eq!(schism.loops.len(), 1);
        assert_eq!(schism.loops[0].mastery, MasteryState::Learned);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_apply_tabs_calibration_and_clear() {
        let dir = mk_temp_dir("apply_tabs_calibration");
        let (songs_file, songs_dir) = crate::song_catalog::tests::seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

        let before = catalog.song_tabs_cfg("schism");
        let updated = catalog
            .apply_tabs_calibration(
                "schism",
                1.236,
                vec![
                    SyncAnchor {
                        bar: 20,
                        pass: 0,
                        time: 45.678,
                    },
                    SyncAnchor {
                        bar: 1,
                        pass: 1,
                        time: 2.344,
                    },
                    SyncAnchor {
                        bar: 20,
                        pass: 1,
                        time: 45.9,
                    },
                ],
                Some(2),
            )
            .expect("apply calibration");

        assert!((updated.offset - 1.24).abs() < 1e-6);
        assert_eq!(updated.default_part, Some(2));
        assert_eq!(updated.file, before.file);
        assert_eq!(updated.unroll_repeats, before.unroll_repeats);
        assert_eq!(
            updated.sync_anchors,
            vec![
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 2.34,
                },
                SyncAnchor {
                    bar: 20,
                    pass: 1,
                    time: 45.9,
                },
            ]
        );

        let cleared = catalog
            .apply_tabs_calibration("schism", 0.78, vec![], None)
            .expect("clear anchors");
        assert!((cleared.offset - 0.78).abs() < 1e-6);
        assert!(cleared.sync_anchors.is_empty());
        assert_eq!(cleared.default_part, Some(2));
        assert_eq!(cleared.file, before.file);
        assert_eq!(cleared.unroll_repeats, before.unroll_repeats);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_song_track_paths() {
        let dir = mk_temp_dir("song_track_paths");
        let (songs_file, songs_dir) = crate::song_catalog::tests::seed_catalog(&dir);
        let catalog = SongCatalog::new(songs_file, songs_dir.clone());
        let tracks = catalog.song_track_paths("schism");
        assert!(tracks.contains_key("full"));
        assert!(tracks["full"].is_absolute());
        assert!(tracks["full"].is_file());
        assert!(catalog.song_track_paths("nonexistent-song").is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_discover_song_tracks_extension_priority_ladder_and_mixed_modes() {
        let dir = mk_temp_dir("ext_priority");
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join("ladder");
        fs::create_dir_all(&song_dir).unwrap();
        let songs_file = dir.join("songs.json");
        let catalog = SongCatalog::new(songs_file, songs_dir.clone());

        // Seed all four extensions for `full`.
        for ext in ["flac", "opus", "m4a", "mp3"] {
            fs::write(song_dir.join(format!("full.{ext}")), b"dummy").unwrap();
        }
        // Mixed extensions across other modes.
        fs::write(song_dir.join("no_bass.m4a"), b"dummy").unwrap();
        fs::write(song_dir.join("no_bass.mp3"), b"dummy").unwrap();
        fs::write(song_dir.join("drums.mp3"), b"dummy").unwrap();

        let t1 = catalog.song_track_paths("ladder");
        assert_eq!(
            t1["full"].file_name().and_then(|n| n.to_str()),
            Some("full.flac")
        );
        assert_eq!(
            t1["no_bass"].file_name().and_then(|n| n.to_str()),
            Some("no_bass.m4a")
        );
        assert_eq!(
            t1["drums"].file_name().and_then(|n| n.to_str()),
            Some("drums.mp3")
        );
        assert!(catalog.song_has_lossless_full("ladder"));

        // Remove .flac -> falls back to .opus.
        fs::remove_file(song_dir.join("full.flac")).unwrap();
        let t2 = catalog.song_track_paths("ladder");
        assert_eq!(
            t2["full"].file_name().and_then(|n| n.to_str()),
            Some("full.opus")
        );
        assert!(!catalog.song_has_lossless_full("ladder"));

        // Remove .opus -> falls back to .m4a.
        fs::remove_file(song_dir.join("full.opus")).unwrap();
        let t3 = catalog.song_track_paths("ladder");
        assert_eq!(
            t3["full"].file_name().and_then(|n| n.to_str()),
            Some("full.m4a")
        );
        assert!(!catalog.song_has_lossless_full("ladder"));

        // Remove .m4a -> falls back to .mp3.
        fs::remove_file(song_dir.join("full.m4a")).unwrap();
        let t4 = catalog.song_track_paths("ladder");
        assert_eq!(
            t4["full"].file_name().and_then(|n| n.to_str()),
            Some("full.mp3")
        );
        assert!(!catalog.song_has_lossless_full("ladder"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_discover_song_tracks_explicit_override_and_missing_fallback() {
        let dir = mk_temp_dir("explicit_override");
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join("override");
        fs::create_dir_all(&song_dir).unwrap();
        fs::write(song_dir.join("full.flac"), b"dummy").unwrap();
        fs::write(song_dir.join("full.m4a"), b"dummy").unwrap();
        fs::write(song_dir.join("drums.opus"), b"dummy").unwrap();

        let songs_file = dir.join("songs.json");
        let raw = json!({
            "preset_links": {},
            "songs": [
                {
                    "slug": "override",
                    "title": "Override Song",
                    "tracks": {
                        "full": "override/full.m4a",
                        "drums": "override/does-not-exist.mp3"
                    }
                }
            ]
        });
        atomic_write_json(&songs_file, &raw).unwrap();
        let catalog = SongCatalog::new(songs_file, songs_dir);

        let tracks = catalog.song_track_paths("override");
        assert_eq!(
            tracks["full"].file_name().and_then(|n| n.to_str()),
            Some("full.m4a")
        );
        assert!(!catalog.song_has_lossless_full("override"));
        assert_eq!(
            tracks["drums"].file_name().and_then(|n| n.to_str()),
            Some("drums.opus")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_discover_song_tracks_rejects_missing_full_even_with_lossy_audio_mixes() {
        let dir = mk_temp_dir("missing_full");
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join("incomplete");
        fs::create_dir_all(&song_dir).unwrap();
        fs::write(song_dir.join("drums.opus"), b"dummy").unwrap();
        fs::write(song_dir.join("no_bass.m4a"), b"dummy").unwrap();
        fs::write(song_dir.join("bass.mp3"), b"dummy").unwrap();

        let songs_file = dir.join("songs.json");
        let catalog = SongCatalog::new(songs_file, songs_dir);

        assert!(catalog.song_track_paths("incomplete").is_empty());
        assert!(catalog.list_playable_songs(&[]).is_empty());
        assert!(!catalog.song_has_lossless_full("incomplete"));
        assert!(!catalog.song_has_lossless_full(""));
        assert!(!catalog.song_has_lossless_full("   "));
        assert!(!catalog.song_has_lossless_full("missing"));

        let _ = fs::remove_dir_all(&dir);
    }
}
