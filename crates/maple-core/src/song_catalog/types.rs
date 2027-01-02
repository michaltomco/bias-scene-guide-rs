use super::preset_sets::parse_preset_link_slugs;
use super::title_case_slug;
use crate::bias_library::PresetInfo;
use crate::tab_timing::SyncAnchor;
use crate::util::FileFingerprint;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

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

#[derive(Clone, Debug, Default, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
pub struct CatalogSongSetup {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub has_playable_tracks: bool,
    pub match_prefixes: Vec<String>,
    pub linked: LinkedPresets,
    pub preset_sets: Vec<PresetSet>,
    pub preset_set_records: Vec<PresetSetRecord>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatalogSetupSnapshot {
    pub songs: Vec<CatalogSongSetup>,
    pub preset_links: HashMap<String, Vec<String>>,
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

#[derive(Clone, Debug, PartialEq)]
pub struct PortableSongSnapshot {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub tracks: BTreeMap<String, PathBuf>,
    pub tabs: TabsCfg,
    pub loops: Vec<SavedLoop>,
    pub timelines: Timelines,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortableSongImport {
    pub slug: String,
    pub title: String,
    pub duration: Option<f64>,
    /// Map of mode -> relative path under `songs_dir` (e.g. `"<slug>/full.m4a"`).
    pub imported_tracks: BTreeMap<String, String>,
    /// When `Some`, updates `entry.tabs` (`file` already formatted as `"<slug>/tab.<ext>"` or `""`).
    pub tabs: Option<TabsCfg>,
    /// When `Some`, replaces `entry.loops` while carrying over local mastery/speed/practice_time/last_practiced_at by `id`.
    pub loops: Option<Vec<SavedLoop>>,
    /// When `Some`, updates `entry.timelines`.
    pub timelines: Option<Timelines>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum PresetLinkEntry {
    Single(String),
    Multi(Vec<String>),
    Other(Value),
}

impl PresetLinkEntry {
    pub(super) fn slugs(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut push = |raw: &str| {
            let clean = raw.trim();
            if !clean.is_empty() && seen.insert(clean.to_string()) {
                out.push(clean.to_string());
            }
        };
        match self {
            Self::Single(s) => push(s),
            Self::Multi(arr) => {
                for item in arr {
                    push(item);
                }
            }
            Self::Other(val) => {
                for s in parse_preset_link_slugs(val) {
                    push(&s);
                }
            }
        }
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum PresetTabPartEntry {
    LegacyPart(u64),
    BySong(BTreeMap<String, Value>),
    Other(Value),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct TimelinesEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bass: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) guitar: Option<Value>,
    #[serde(flatten)]
    pub(super) extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct TabsEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) default_part: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) offset: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) unroll_repeats: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sync_anchors: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) songsterr_url: Option<String>,
    #[serde(flatten)]
    pub(super) extra: BTreeMap<String, Value>,
}

impl TabsEntry {
    pub(super) fn is_empty(&self) -> bool {
        self.file.is_none()
            && self.default_part.is_none()
            && self.offset.is_none()
            && self.unroll_repeats.is_none()
            && self.sync_anchors.is_none()
            && self.songsterr_url.is_none()
            && self.extra.is_empty()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct PresetSetEntry {
    #[serde(default)]
    pub(super) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) instrument: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) members: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) timeline: Option<Value>,
    #[serde(flatten)]
    pub(super) extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct SongEntry {
    #[serde(default)]
    pub(super) slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) title: Option<String>,
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub(super) match_prefixes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tracks: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) timelines: Option<TimelinesEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) timeline: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) preset_sets: Option<Vec<PresetSetEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) loops: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tabs: Option<TabsEntry>,
    #[serde(flatten)]
    pub(super) extra: BTreeMap<String, Value>,
}

impl SongEntry {
    pub(super) fn synthetic(slug: &str) -> Self {
        Self {
            slug: slug.to_string(),
            title: Some(title_case_slug(slug)),
            duration: Some(0.0),
            ..Self::default()
        }
    }

    pub(super) fn display_title(&self) -> String {
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.slug.clone())
    }

    pub(super) fn duration_or_zero(&self) -> f64 {
        self.duration.unwrap_or(0.0)
    }

    pub(super) fn match_prefixes(&self) -> &[String] {
        self.match_prefixes.as_deref().unwrap_or(&[])
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct CatalogFile {
    #[serde(default)]
    pub(super) preset_links: BTreeMap<String, PresetLinkEntry>,
    #[serde(default)]
    pub(super) preset_tab_parts: BTreeMap<String, PresetTabPartEntry>,
    #[serde(default)]
    pub(super) songs: Vec<SongEntry>,
    #[serde(flatten)]
    pub(super) extra: BTreeMap<String, Value>,
}

pub(super) enum PlayableSongEntry<'a> {
    Catalog(&'a SongEntry),
    DiskOnly { slug: String, title: String },
}

pub(super) struct CatalogCache {
    pub(super) fingerprint: Option<FileFingerprint>,
    pub(super) loaded: bool,
    pub(super) catalog: CatalogFile,
}

pub struct PresetPartSync<'a> {
    pub instrument: &'a str,
    pub all_presets: &'a [PresetInfo],
}
