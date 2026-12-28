use crate::bias_library::PresetInfo;
use crate::song_catalog::SongCatalog;
use crate::util::{atomic_write_json, read_json_optional};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub const SCHEMA_VERSION: u64 = 1;
pub const ROUTINE_MIN_COMPLETE_ELAPSED_S: f64 = 5.0;
pub const ROUTINE_EARLY_STOP_SUMMARY_S: f64 = 10.0;
#[allow(dead_code)] // Used by #112 quick-queue seam / domain tests.
pub const DEFAULT_QUICK_PRACTICE_NAME: &str = "Quick Practice";

static NEXT_ID_SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_id(prefix: &str) -> String {
    let seq = NEXT_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{seq}")
}

fn ensure_unique_id(prefix: &str, existing: impl Fn(&str) -> bool) -> String {
    loop {
        let candidate = fresh_id(prefix);
        if !existing(&candidate) {
            return candidate;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetOverride {
    Preset(String),
    PresetSet(String),
}

impl PresetOverride {
    fn to_json(&self) -> Value {
        match self {
            PresetOverride::Preset(uuid) => json!({ "kind": "preset", "id": uuid }),
            PresetOverride::PresetSet(id) => json!({ "kind": "preset_set", "id": id }),
        }
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let obj = v
            .as_object()
            .ok_or_else(|| "preset_override must be an object".to_string())?;
        let kind = obj
            .get("kind")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "preset_override.kind missing".to_string())?;
        let id = obj
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "preset_override.id missing".to_string())?
            .to_string();
        match kind {
            "preset" => Ok(PresetOverride::Preset(id)),
            "preset_set" => Ok(PresetOverride::PresetSet(id)),
            other => Err(format!("unknown preset_override.kind: {other}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoutineItemTarget {
    Song {
        song_slug: String,
    },
    Loop {
        song_slug: String,
        loop_id: String,
        start_ramp: bool,
    },
    Lick {
        lick_id: String,
    },
}

impl RoutineItemTarget {
    pub fn song(song_slug: impl Into<String>) -> Self {
        RoutineItemTarget::Song {
            song_slug: song_slug.into(),
        }
    }

    pub fn loop_target(
        song_slug: impl Into<String>,
        loop_id: impl Into<String>,
        start_ramp: bool,
    ) -> Self {
        RoutineItemTarget::Loop {
            song_slug: song_slug.into(),
            loop_id: loop_id.into(),
            start_ramp,
        }
    }

    pub fn lick(lick_id: impl Into<String>) -> Self {
        RoutineItemTarget::Lick {
            lick_id: lick_id.into(),
        }
    }

    pub fn start_ramp(&self) -> bool {
        match self {
            RoutineItemTarget::Loop { start_ramp, .. } => *start_ramp,
            RoutineItemTarget::Song { .. } | RoutineItemTarget::Lick { .. } => false,
        }
    }

    pub fn set_start_ramp(&mut self, value: bool) {
        if let RoutineItemTarget::Loop { start_ramp, .. } = self {
            *start_ramp = value;
        }
    }

    fn to_json(&self) -> Value {
        match self {
            RoutineItemTarget::Song { song_slug } => json!({
                "kind": "song",
                "song_slug": song_slug,
            }),
            RoutineItemTarget::Loop {
                song_slug,
                loop_id,
                start_ramp,
            } => json!({
                "kind": "loop",
                "song_slug": song_slug,
                "loop_id": loop_id,
                "start_ramp": start_ramp,
            }),
            RoutineItemTarget::Lick { lick_id } => json!({
                "kind": "lick",
                "lick_id": lick_id,
            }),
        }
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let obj = v
            .as_object()
            .ok_or_else(|| "target must be an object".to_string())?;
        let kind = obj
            .get("kind")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "target.kind missing".to_string())?;
        match kind {
            "song" => {
                let song_slug = obj
                    .get("song_slug")
                    .and_then(|x| x.as_str())
                    .ok_or_else(|| "target.song_slug missing".to_string())?
                    .to_string();
                Ok(RoutineItemTarget::Song { song_slug })
            }
            "loop" => {
                let song_slug = obj
                    .get("song_slug")
                    .and_then(|x| x.as_str())
                    .ok_or_else(|| "target.song_slug missing".to_string())?
                    .to_string();
                let loop_id = obj
                    .get("loop_id")
                    .and_then(|x| x.as_str())
                    .ok_or_else(|| "target.loop_id missing".to_string())?
                    .to_string();
                let start_ramp = obj
                    .get("start_ramp")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                Ok(RoutineItemTarget::Loop {
                    song_slug,
                    loop_id,
                    start_ramp,
                })
            }
            "lick" => {
                let lick_id = obj
                    .get("lick_id")
                    .and_then(|x| x.as_str())
                    .ok_or_else(|| "target.lick_id missing".to_string())?
                    .to_string();
                Ok(RoutineItemTarget::Lick { lick_id })
            }
            other => Err(format!("unknown target.kind: {other}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutineItem {
    pub id: String,
    pub target: RoutineItemTarget,
    pub target_duration_s: Option<u32>,
    pub note: String,
    pub preset_override: Option<PresetOverride>,
    pub fallback_title: Option<String>,
}

impl RoutineItem {
    pub fn new(target: RoutineItemTarget) -> Self {
        Self {
            id: fresh_id("item"),
            target,
            target_duration_s: None,
            note: String::new(),
            preset_override: None,
            fallback_title: None,
        }
    }

    #[allow(dead_code)] // Builder API used by domain tests and future editors.
    pub fn with_duration(mut self, seconds: Option<u32>) -> Self {
        self.target_duration_s = seconds;
        self
    }

    #[allow(dead_code)] // Builder API used by domain tests and future editors.
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    #[allow(dead_code)] // Builder API used by domain tests and future editors.
    pub fn with_preset_override(mut self, preset_override: Option<PresetOverride>) -> Self {
        self.preset_override = preset_override;
        self
    }

    pub fn with_fallback_title(mut self, fallback_title: Option<String>) -> Self {
        self.fallback_title = fallback_title;
        self
    }

    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("id".to_string(), json!(self.id));
        obj.insert("target".to_string(), self.target.to_json());
        if let Some(dur) = self.target_duration_s {
            obj.insert("target_duration_s".to_string(), json!(dur));
        } else {
            obj.insert("target_duration_s".to_string(), Value::Null);
        }
        obj.insert("note".to_string(), json!(self.note));
        if let Some(ref po) = self.preset_override {
            obj.insert("preset_override".to_string(), po.to_json());
        } else {
            obj.insert("preset_override".to_string(), Value::Null);
        }
        if let Some(ref ft) = self.fallback_title {
            obj.insert("fallback_title".to_string(), json!(ft));
        } else {
            obj.insert("fallback_title".to_string(), Value::Null);
        }
        Value::Object(obj)
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let obj = v
            .as_object()
            .ok_or_else(|| "routine item must be an object".to_string())?;
        let id = obj
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "routine item id missing".to_string())?
            .to_string();
        let target_val = obj
            .get("target")
            .ok_or_else(|| format!("routine item '{id}' missing target"))?;
        let target = RoutineItemTarget::from_json(target_val)?;
        let target_duration_s = match obj.get("target_duration_s") {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) => {
                let raw = n
                    .as_u64()
                    .ok_or_else(|| format!("routine item '{id}' invalid target_duration_s"))?;
                Some(u32::try_from(raw).unwrap_or(u32::MAX))
            }
            Some(_) => {
                return Err(format!("routine item '{id}' invalid target_duration_s"));
            }
        };
        let note = obj
            .get("note")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let preset_override = match obj.get("preset_override") {
            None | Some(Value::Null) => None,
            Some(val) => Some(PresetOverride::from_json(val)?),
        };
        let fallback_title = match obj.get("fallback_title") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(format!("routine item '{id}' invalid fallback_title"));
            }
        };
        Ok(Self {
            id,
            target,
            target_duration_s,
            note,
            preset_override,
            fallback_title,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoutineItemPatch {
    pub target_duration_s: Option<Option<u32>>,
    pub note: Option<String>,
    pub preset_override: Option<Option<PresetOverride>>,
    pub start_ramp: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PracticeRoutine {
    pub id: String,
    pub name: String,
    pub items: Vec<RoutineItem>,
}

impl PracticeRoutine {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "items": self.items.iter().map(RoutineItem::to_json).collect::<Vec<_>>(),
        })
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let obj = v
            .as_object()
            .ok_or_else(|| "routine entry must be an object".to_string())?;
        let id = obj
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "routine id missing".to_string())?
            .to_string();
        let name = obj
            .get("name")
            .and_then(|x| x.as_str())
            .ok_or_else(|| format!("routine '{id}' missing name"))?
            .to_string();
        let items_arr = obj
            .get("items")
            .and_then(|x| x.as_array())
            .ok_or_else(|| format!("routine '{id}' missing items array"))?;
        let mut items = Vec::with_capacity(items_arr.len());
        for raw_item in items_arr {
            items.push(RoutineItem::from_json(raw_item)?);
        }
        Ok(Self { id, name, items })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub song_slugs: Vec<String>,
}

impl Playlist {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "song_slugs": self.song_slugs,
        })
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let obj = v
            .as_object()
            .ok_or_else(|| "playlist entry must be an object".to_string())?;
        let id = obj
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "playlist id missing".to_string())?
            .to_string();
        let name = obj
            .get("name")
            .and_then(|x| x.as_str())
            .ok_or_else(|| format!("playlist '{id}' missing name"))?
            .to_string();
        let slugs_arr = obj
            .get("song_slugs")
            .and_then(|x| x.as_array())
            .ok_or_else(|| format!("playlist '{id}' missing song_slugs array"))?;
        let mut song_slugs = Vec::with_capacity(slugs_arr.len());
        for slug in slugs_arr {
            let s = slug
                .as_str()
                .ok_or_else(|| format!("playlist '{id}' contains non-string song_slug"))?;
            song_slugs.push(s.to_string());
        }
        Ok(Self {
            id,
            name,
            song_slugs,
        })
    }
}

fn check_version(obj: &Map<String, Value>, label: &str) -> Result<(), String> {
    let ver = obj
        .get("version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| format!("{label} missing integer version"))?;
    if ver != SCHEMA_VERSION {
        return Err(format!(
            "{label} unsupported version {ver} (expected {SCHEMA_VERSION})"
        ));
    }
    Ok(())
}

fn move_vec_item<T>(items: &mut [T], idx: usize, delta: isize) -> bool {
    if idx >= items.len() {
        return false;
    }
    let next = idx as isize + delta;
    if next < 0 || next >= items.len() as isize {
        return false;
    }
    let next_idx = next as usize;
    if next_idx == idx {
        return false;
    }
    if next_idx > idx {
        items[idx..=next_idx].rotate_left(1);
    } else {
        items[next_idx..=idx].rotate_right(1);
    }
    true
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaylistStore {
    playlists: Vec<Playlist>,
}

impl PlaylistStore {
    pub fn load(path: &Path) -> Result<Self, String> {
        let Some(val) = read_json_optional(path, "playlists")? else {
            return Ok(Self::default());
        };
        let obj = val
            .as_object()
            .ok_or_else(|| format!("playlists {} root must be an object", path.display()))?;
        check_version(obj, "playlists")?;
        let arr = obj
            .get("playlists")
            .and_then(|v| v.as_array())
            .ok_or_else(|| format!("playlists {} missing playlists array", path.display()))?;
        let mut playlists = Vec::with_capacity(arr.len());
        for entry in arr {
            playlists.push(Playlist::from_json(entry)?);
        }
        Ok(Self { playlists })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let payload = json!({
            "version": SCHEMA_VERSION,
            "playlists": self.playlists.iter().map(Playlist::to_json).collect::<Vec<_>>(),
        });
        atomic_write_json(path, &payload)
            .map_err(|e| format!("Failed to write playlists {}: {e}", path.display()))
    }

    pub fn all(&self) -> &[Playlist] {
        &self.playlists
    }

    pub fn get(&self, id: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|p| p.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Playlist> {
        self.playlists.iter_mut().find(|p| p.id == id)
    }

    pub fn create(&mut self, name: impl Into<String>) -> &Playlist {
        let id = ensure_unique_id("playlist", |cand| {
            self.playlists.iter().any(|p| p.id == cand)
        });
        self.playlists.push(Playlist {
            id,
            name: name.into(),
            song_slugs: Vec::new(),
        });
        self.playlists.last().unwrap()
    }

    #[allow(dead_code)] // Public domain API for Playlist rename UI.
    pub fn rename(&mut self, id: &str, name: impl Into<String>) -> bool {
        let Some(p) = self.get_mut(id) else {
            return false;
        };
        p.name = name.into();
        true
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.playlists.len();
        self.playlists.retain(|p| p.id != id);
        self.playlists.len() != before
    }

    pub fn append_song(&mut self, id: &str, song_slug: impl Into<String>) -> bool {
        let Some(p) = self.get_mut(id) else {
            return false;
        };
        p.song_slugs.push(song_slug.into());
        true
    }

    pub fn remove_item(&mut self, id: &str, idx: usize) -> bool {
        let Some(p) = self.get_mut(id) else {
            return false;
        };
        if idx >= p.song_slugs.len() {
            return false;
        }
        p.song_slugs.remove(idx);
        true
    }

    pub fn move_item(&mut self, id: &str, idx: usize, delta: isize) -> bool {
        let Some(p) = self.get_mut(id) else {
            return false;
        };
        move_vec_item(&mut p.song_slugs, idx, delta)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoutineStore {
    routines: Vec<PracticeRoutine>,
}

impl RoutineStore {
    pub fn load(path: &Path) -> Result<Self, String> {
        let Some(val) = read_json_optional(path, "routines")? else {
            return Ok(Self::default());
        };
        let obj = val
            .as_object()
            .ok_or_else(|| format!("routines {} root must be an object", path.display()))?;
        check_version(obj, "routines")?;
        let arr = obj
            .get("routines")
            .and_then(|v| v.as_array())
            .ok_or_else(|| format!("routines {} missing routines array", path.display()))?;
        let mut routines = Vec::with_capacity(arr.len());
        for entry in arr {
            routines.push(PracticeRoutine::from_json(entry)?);
        }
        Ok(Self { routines })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let payload = json!({
            "version": SCHEMA_VERSION,
            "routines": self.routines.iter().map(PracticeRoutine::to_json).collect::<Vec<_>>(),
        });
        atomic_write_json(path, &payload)
            .map_err(|e| format!("Failed to write routines {}: {e}", path.display()))
    }

    pub fn all(&self) -> &[PracticeRoutine] {
        &self.routines
    }

    pub fn get(&self, id: &str) -> Option<&PracticeRoutine> {
        self.routines.iter().find(|r| r.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut PracticeRoutine> {
        self.routines.iter_mut().find(|r| r.id == id)
    }

    pub fn create(&mut self, name: impl Into<String>) -> &PracticeRoutine {
        let id = ensure_unique_id("routine", |cand| self.routines.iter().any(|r| r.id == cand));
        self.routines.push(PracticeRoutine {
            id,
            name: name.into(),
            items: Vec::new(),
        });
        self.routines.last().unwrap()
    }

    #[allow(dead_code)] // Public domain API for Routine rename UI.
    pub fn rename(&mut self, id: &str, name: impl Into<String>) -> bool {
        let Some(r) = self.get_mut(id) else {
            return false;
        };
        r.name = name.into();
        true
    }

    #[allow(dead_code)] // Public domain API for Routine duplicate UI.
    pub fn duplicate(&mut self, id: &str) -> Option<&PracticeRoutine> {
        let src = self.get(id)?.clone();
        let new_id = ensure_unique_id("routine", |cand| self.routines.iter().any(|r| r.id == cand));
        let mut used_item_ids: BTreeSet<String> = self
            .routines
            .iter()
            .flat_map(|r| r.items.iter().map(|i| i.id.clone()))
            .collect();
        let items = src
            .items
            .into_iter()
            .map(|mut item| {
                let item_id = ensure_unique_id("item", |cand| used_item_ids.contains(cand));
                used_item_ids.insert(item_id.clone());
                item.id = item_id;
                item
            })
            .collect();
        self.routines.push(PracticeRoutine {
            id: new_id,
            name: format!("{} (Copy)", src.name),
            items,
        });
        self.routines.last()
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.routines.len();
        self.routines.retain(|r| r.id != id);
        self.routines.len() != before
    }

    pub fn add_item(&mut self, routine_id: &str, mut item: RoutineItem) -> bool {
        let Some(idx) = self.routines.iter().position(|r| r.id == routine_id) else {
            return false;
        };
        if item.id.is_empty() || self.routines[idx].items.iter().any(|i| i.id == item.id) {
            let existing = &self.routines[idx].items;
            item.id = ensure_unique_id("item", |cand| existing.iter().any(|i| i.id == cand));
        }
        self.routines[idx].items.push(item);
        true
    }

    pub fn remove_item(&mut self, routine_id: &str, idx: usize) -> bool {
        let Some(r) = self.get_mut(routine_id) else {
            return false;
        };
        if idx >= r.items.len() {
            return false;
        }
        r.items.remove(idx);
        true
    }

    #[allow(dead_code)] // Public domain API for item removal by id.
    pub fn remove_item_by_id(&mut self, routine_id: &str, item_id: &str) -> bool {
        let Some(r) = self.get_mut(routine_id) else {
            return false;
        };
        let before = r.items.len();
        r.items.retain(|i| i.id != item_id);
        r.items.len() != before
    }

    pub fn move_item(&mut self, routine_id: &str, idx: usize, delta: isize) -> bool {
        let Some(r) = self.get_mut(routine_id) else {
            return false;
        };
        move_vec_item(&mut r.items, idx, delta)
    }

    pub fn update_item(
        &mut self,
        routine_id: &str,
        item_id: &str,
        patch: RoutineItemPatch,
    ) -> bool {
        let Some(r) = self.get_mut(routine_id) else {
            return false;
        };
        let Some(item) = r.items.iter_mut().find(|i| i.id == item_id) else {
            return false;
        };
        if let Some(dur) = patch.target_duration_s {
            item.target_duration_s = dur;
        }
        if let Some(note) = patch.note {
            item.note = note;
        }
        if let Some(po) = patch.preset_override {
            item.preset_override = po;
        }
        if let Some(ramp) = patch.start_ramp {
            item.target.set_start_ramp(ramp);
        }
        true
    }

    /// Appends `item` to the routine matching `last_routine_id`, falling back to
    /// the first routine, or auto-creating `"Quick Practice"` if none exist.
    /// Returns the ID of the routine that received the item.
    #[allow(dead_code)] // Cross-ticket seam consumed by #112 quick-queue.
    pub fn quick_queue_item(&mut self, last_routine_id: &str, item: RoutineItem) -> String {
        let target_id = if !last_routine_id.is_empty() && self.get(last_routine_id).is_some() {
            last_routine_id.to_string()
        } else if let Some(first) = self.routines.first() {
            first.id.clone()
        } else {
            self.create(DEFAULT_QUICK_PRACTICE_NAME).id.clone()
        };
        self.add_item(&target_id, item);
        target_id
    }

    /// Persists an unsaved ad-hoc routine into this store, assigning a fresh
    /// ID if empty or colliding with an existing routine.
    pub fn save_adhoc_routine(&mut self, routine: &PracticeRoutine) -> PracticeRoutine {
        let mut saved = routine.clone();
        if saved.id.is_empty() || self.routines.iter().any(|r| r.id == saved.id) {
            saved.id =
                ensure_unique_id("routine", |cand| self.routines.iter().any(|r| r.id == cand));
        }
        self.routines.push(saved.clone());
        saved
    }
}

#[allow(dead_code)] // Cross-ticket seam consumed by #112 ad-hoc queue.
pub fn build_adhoc_routine(name: impl Into<String>, items: Vec<RoutineItem>) -> PracticeRoutine {
    PracticeRoutine {
        id: fresh_id("adhoc"),
        name: name.into(),
        items,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedTarget {
    Found {
        title: String,
        subtitle: String,
        duration_s: Option<f64>,
        default_preset_hint: Option<String>,
    },
    Missing {
        fallback_title: String,
    },
}

impl ResolvedTarget {
    pub fn is_missing(&self) -> bool {
        matches!(self, ResolvedTarget::Missing { .. })
    }
}

pub trait RoutineTargetResolver {
    fn resolve(&self, target: &RoutineItemTarget, fallback_title: Option<&str>) -> ResolvedTarget;
}

pub type LickResolverFn<'a> = &'a dyn Fn(&str) -> Option<ResolvedTarget>;

pub struct SongCatalogResolver<'a> {
    catalog: &'a SongCatalog,
    all_presets: &'a [PresetInfo],
    lick_resolver: Option<LickResolverFn<'a>>,
}

impl<'a> SongCatalogResolver<'a> {
    pub fn new(catalog: &'a SongCatalog, all_presets: &'a [PresetInfo]) -> Self {
        Self {
            catalog,
            all_presets,
            lick_resolver: None,
        }
    }

    pub fn with_lick_resolver(mut self, lick_resolver: LickResolverFn<'a>) -> Self {
        self.lick_resolver = Some(lick_resolver);
        self
    }

    fn default_preset_hint(song: &crate::song_catalog::SongInfo) -> Option<String> {
        if let Some(first_set) = song.preset_sets.first() {
            return Some(first_set.label.clone());
        }
        song.linked
            .get(&song.default_inst)
            .first()
            .map(|p| p.name.clone())
    }
}

impl RoutineTargetResolver for SongCatalogResolver<'_> {
    fn resolve(&self, target: &RoutineItemTarget, fallback_title: Option<&str>) -> ResolvedTarget {
        match target {
            RoutineItemTarget::Song { song_slug } => {
                if let Some(song) =
                    self.catalog
                        .load_song_by_slug(song_slug, self.all_presets, "bass")
                {
                    let duration_s = if song.duration > 0.0 {
                        Some(song.duration)
                    } else {
                        None
                    };
                    ResolvedTarget::Found {
                        title: song.title.clone(),
                        subtitle: "Song".to_string(),
                        duration_s,
                        default_preset_hint: Self::default_preset_hint(&song),
                    }
                } else {
                    ResolvedTarget::Missing {
                        fallback_title: fallback_title
                            .map(str::to_string)
                            .unwrap_or_else(|| song_slug.clone()),
                    }
                }
            }
            RoutineItemTarget::Loop {
                song_slug, loop_id, ..
            } => {
                if let Some(song) =
                    self.catalog
                        .load_song_by_slug(song_slug, self.all_presets, "bass")
                    && let Some(lp) = song.loops.iter().find(|l| l.id == *loop_id)
                {
                    let dur = (lp.end_s - lp.start_s).max(0.0);
                    return ResolvedTarget::Found {
                        title: lp.label.clone(),
                        subtitle: song.title.clone(),
                        duration_s: if dur > 0.0 { Some(dur) } else { None },
                        default_preset_hint: Self::default_preset_hint(&song),
                    };
                }
                ResolvedTarget::Missing {
                    fallback_title: fallback_title
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("{song_slug} / {loop_id}")),
                }
            }
            RoutineItemTarget::Lick { lick_id } => {
                if let Some(hook) = self.lick_resolver
                    && let Some(resolved) = hook(lick_id)
                {
                    return resolved;
                }
                ResolvedTarget::Missing {
                    fallback_title: fallback_title
                        .map(str::to_string)
                        .unwrap_or_else(|| lick_id.clone()),
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistEffect {
    LoadSongAndPlay {
        song_slug: String,
        preserve_audio_mix: bool,
        reset_transpose: bool,
        reset_speed: bool,
        disable_looper: bool,
    },
    Stop,
    Notice(String),
}

impl PlaylistEffect {
    fn load_song(song_slug: String) -> Self {
        PlaylistEffect::LoadSongAndPlay {
            song_slug,
            preserve_audio_mix: true,
            reset_transpose: true,
            reset_speed: true,
            disable_looper: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivePlaylistSession {
    playlist_id: String,
    playlist_name: String,
    song_slugs: Vec<String>,
    current_idx: usize,
    pub auto_next: bool,
    pub loop_all: bool,
    stopped: bool,
    last_eof_seq: Option<u64>,
}

impl ActivePlaylistSession {
    pub fn start(
        playlist: &Playlist,
        start_idx: usize,
        resolver: &dyn RoutineTargetResolver,
    ) -> (Self, Vec<PlaylistEffect>) {
        let mut session = Self {
            playlist_id: playlist.id.clone(),
            playlist_name: playlist.name.clone(),
            song_slugs: playlist.song_slugs.clone(),
            current_idx: 0,
            auto_next: true,
            loop_all: false,
            stopped: false,
            last_eof_seq: None,
        };
        let mut effects = Vec::new();
        if session.song_slugs.is_empty() {
            session.stopped = true;
            effects.push(PlaylistEffect::Stop);
            return (session, effects);
        }
        let clamped_start = start_idx.min(session.song_slugs.len() - 1);
        session.find_and_load_from(clamped_start, 1, false, resolver, &mut effects);
        (session, effects)
    }

    pub fn playlist_id(&self) -> &str {
        &self.playlist_id
    }

    pub fn playlist_name(&self) -> &str {
        &self.playlist_name
    }

    pub fn song_slugs(&self) -> &[String] {
        &self.song_slugs
    }

    pub fn current_idx(&self) -> usize {
        self.current_idx
    }

    pub fn current_song_slug(&self) -> Option<&str> {
        if self.stopped {
            return None;
        }
        self.song_slugs.get(self.current_idx).map(String::as_str)
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    fn song_exists(slug: &str, resolver: &dyn RoutineTargetResolver) -> bool {
        !resolver
            .resolve(&RoutineItemTarget::song(slug), Some(slug))
            .is_missing()
    }

    fn find_and_load_from(
        &mut self,
        start_idx: usize,
        dir: isize,
        wrap: bool,
        resolver: &dyn RoutineTargetResolver,
        effects: &mut Vec<PlaylistEffect>,
    ) -> bool {
        let len = self.song_slugs.len();
        if len == 0 {
            self.stopped = true;
            effects.push(PlaylistEffect::Stop);
            return false;
        }
        let step = if dir < 0 { -1isize } else { 1isize };
        let mut idx = start_idx as isize;
        let mut visited = 0usize;
        while visited < len {
            if idx < 0 || idx >= len as isize {
                if !wrap {
                    break;
                }
                idx = if idx < 0 { len as isize - 1 } else { 0 };
            }
            let u = idx as usize;
            let slug = &self.song_slugs[u];
            if Self::song_exists(slug, resolver) {
                self.current_idx = u;
                self.stopped = false;
                effects.push(PlaylistEffect::load_song(slug.clone()));
                return true;
            }
            effects.push(PlaylistEffect::Notice(format!(
                "Skipped missing Song '{slug}'."
            )));
            idx += step;
            visited += 1;
        }
        self.stopped = true;
        effects.push(PlaylistEffect::Notice(
            "Playlist stopped: no playable Songs remain.".to_string(),
        ));
        effects.push(PlaylistEffect::Stop);
        false
    }

    pub fn advance(
        &mut self,
        delta: isize,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<PlaylistEffect> {
        let mut effects = Vec::new();
        if self.stopped || self.song_slugs.is_empty() {
            self.stopped = true;
            effects.push(PlaylistEffect::Stop);
            return effects;
        }
        if delta == 0 {
            return effects;
        }
        let target = self.current_idx as isize + delta;
        let len = self.song_slugs.len() as isize;
        let start_idx = if self.loop_all {
            target.rem_euclid(len) as usize
        } else if target < 0 || target >= len {
            self.stopped = true;
            effects.push(PlaylistEffect::Stop);
            return effects;
        } else {
            target as usize
        };
        let dir = if delta < 0 { -1 } else { 1 };
        self.find_and_load_from(start_idx, dir, self.loop_all, resolver, &mut effects);
        effects
    }

    pub fn jump_to(
        &mut self,
        idx: usize,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<PlaylistEffect> {
        let mut effects = Vec::new();
        if idx >= self.song_slugs.len() {
            self.stopped = true;
            effects.push(PlaylistEffect::Stop);
            return effects;
        }
        self.find_and_load_from(idx, 1, self.loop_all, resolver, &mut effects);
        effects
    }

    pub fn on_song_eof(
        &mut self,
        eof_seq: u64,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<PlaylistEffect> {
        if self.stopped || !self.auto_next {
            return Vec::new();
        }
        if self.last_eof_seq == Some(eof_seq) {
            return Vec::new();
        }
        self.last_eof_seq = Some(eof_seq);
        self.advance(1, resolver)
    }

    pub fn on_out_of_band_song_load(&mut self) -> Vec<PlaylistEffect> {
        if self.stopped {
            return Vec::new();
        }
        self.stopped = true;
        vec![PlaylistEffect::Stop]
    }

    /// Synchronizes live playlist edits while preserving the currently playing
    /// Song without restarting audio. If the current entry was removed, steps
    /// cleanly to the next valid Song or stops if empty.
    pub fn sync_from_playlist(
        &mut self,
        playlist: &Playlist,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<PlaylistEffect> {
        let mut effects = Vec::new();
        if self.stopped || playlist.id != self.playlist_id {
            return effects;
        }
        self.playlist_name = playlist.name.clone();
        let prev_slug = self.song_slugs.get(self.current_idx).cloned();
        let prev_idx = self.current_idx;
        self.song_slugs = playlist.song_slugs.clone();

        if self.song_slugs.is_empty() {
            self.stopped = true;
            effects.push(PlaylistEffect::Stop);
            return effects;
        }

        if let Some(slug) = prev_slug {
            if self.song_slugs.get(prev_idx).map(String::as_str) == Some(slug.as_str()) {
                return effects;
            }
            if let Some(moved_idx) = self.song_slugs.iter().position(|s| s == &slug) {
                self.current_idx = moved_idx;
                return effects;
            }
        }

        let start_idx = prev_idx.min(self.song_slugs.len() - 1);
        self.find_and_load_from(start_idx, 1, self.loop_all, resolver, &mut effects);
        effects
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AutoPauseReason {
    RecordMode,
    PracticeRec,
    OutOfBandSong,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PracticedLoop {
    pub song_slug: String,
    pub loop_id: String,
    pub song_title: String,
    pub loop_label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoutineSummary {
    pub routine_name: String,
    pub is_adhoc: bool,
    pub total_real_s: f64,
    pub completed: usize,
    pub skipped: usize,
    pub total: usize,
    pub practiced_loops: Vec<PracticedLoop>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RoutineEffect {
    LoadItemPaused {
        target: RoutineItemTarget,
        preset_override: Option<PresetOverride>,
        start_ramp: bool,
    },
    PlayCueChime,
    Finished(RoutineSummary),
    Stopped(Option<RoutineSummary>),
    Notice(String),
}

#[derive(Clone, Debug)]
pub struct ActiveRoutineSession {
    routine_id: String,
    routine_name: String,
    is_adhoc: bool,
    items: Vec<RoutineItem>,
    current_idx: usize,
    elapsed_s: f64,
    total_real_s: f64,
    due_fired: bool,
    cue_chime_enabled: bool,
    manual_paused: bool,
    auto_pause_reasons: BTreeSet<AutoPauseReason>,
    current_missing: bool,
    current_resolved: Option<ResolvedTarget>,
    completed_ids: BTreeSet<String>,
    skipped_ids: BTreeSet<String>,
    practiced_loops_by_key: HashMap<(String, String), PracticedLoop>,
    practiced_loops_order: Vec<(String, String)>,
    finished: bool,
}

impl ActiveRoutineSession {
    pub fn start(
        routine: &PracticeRoutine,
        is_adhoc: bool,
        cue_chime_enabled: bool,
        resolver: &dyn RoutineTargetResolver,
    ) -> (Self, Vec<RoutineEffect>) {
        let mut session = Self {
            routine_id: routine.id.clone(),
            routine_name: routine.name.clone(),
            is_adhoc,
            items: routine.items.clone(),
            current_idx: 0,
            elapsed_s: 0.0,
            total_real_s: 0.0,
            due_fired: false,
            cue_chime_enabled,
            manual_paused: false,
            auto_pause_reasons: BTreeSet::new(),
            current_missing: false,
            current_resolved: None,
            completed_ids: BTreeSet::new(),
            skipped_ids: BTreeSet::new(),
            practiced_loops_by_key: HashMap::new(),
            practiced_loops_order: Vec::new(),
            finished: false,
        };
        let mut effects = Vec::new();
        if session.items.is_empty() {
            session.finished = true;
            effects.push(RoutineEffect::Finished(session.build_summary()));
            return (session, effects);
        }
        session.enter_current_item(resolver, &mut effects);
        (session, effects)
    }

    pub fn routine_id(&self) -> &str {
        &self.routine_id
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn routine_name(&self) -> &str {
        &self.routine_name
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn is_adhoc(&self) -> bool {
        self.is_adhoc
    }

    pub fn items(&self) -> &[RoutineItem] {
        &self.items
    }

    pub fn current_idx(&self) -> usize {
        self.current_idx
    }

    pub fn current_item(&self) -> Option<&RoutineItem> {
        if self.finished {
            return None;
        }
        self.items.get(self.current_idx)
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn current_resolved(&self) -> Option<&ResolvedTarget> {
        self.current_resolved.as_ref()
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn current_missing(&self) -> bool {
        self.current_missing
    }

    pub fn current_due(&self) -> bool {
        self.due_fired
    }

    pub fn elapsed_s(&self) -> f64 {
        self.elapsed_s
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn total_real_s(&self) -> f64 {
        self.total_real_s
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn is_manual_paused(&self) -> bool {
        self.manual_paused
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn auto_pause_reasons(&self) -> &BTreeSet<AutoPauseReason> {
        &self.auto_pause_reasons
    }

    pub fn is_timer_paused(&self) -> bool {
        self.finished
            || self.current_missing
            || self.manual_paused
            || !self.auto_pause_reasons.is_empty()
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    #[allow(dead_code)] // Public domain getter.
    pub fn cue_chime_enabled(&self) -> bool {
        self.cue_chime_enabled
    }

    pub fn set_cue_chime_enabled(&mut self, enabled: bool) {
        self.cue_chime_enabled = enabled;
    }

    pub fn toggle_pause(&mut self) -> bool {
        self.manual_paused = !self.manual_paused;
        self.manual_paused
    }

    pub fn set_auto_pause(&mut self, reason: AutoPauseReason, active: bool) {
        if active {
            self.auto_pause_reasons.insert(reason);
        } else {
            self.auto_pause_reasons.remove(&reason);
        }
    }

    pub fn tick(&mut self, dt_s: f64) -> Vec<RoutineEffect> {
        let mut effects = Vec::new();
        if self.is_timer_paused() || !dt_s.is_finite() || dt_s <= 0.0 {
            return effects;
        }
        self.elapsed_s += dt_s;
        self.total_real_s += dt_s;
        if let Some(item) = self.items.get(self.current_idx)
            && let Some(target_s) = item.target_duration_s
            && !self.due_fired
            && self.elapsed_s >= target_s as f64
        {
            self.due_fired = true;
            if self.cue_chime_enabled {
                effects.push(RoutineEffect::PlayCueChime);
            }
        }
        effects
    }

    fn record_practiced_loop(&mut self, item: &RoutineItem, resolved: &ResolvedTarget) {
        if let RoutineItemTarget::Loop {
            song_slug, loop_id, ..
        } = &item.target
            && let ResolvedTarget::Found {
                title, subtitle, ..
            } = resolved
        {
            let key = (song_slug.clone(), loop_id.clone());
            if !self.practiced_loops_by_key.contains_key(&key) {
                self.practiced_loops_order.push(key.clone());
                self.practiced_loops_by_key.insert(
                    key,
                    PracticedLoop {
                        song_slug: song_slug.clone(),
                        loop_id: loop_id.clone(),
                        song_title: subtitle.clone(),
                        loop_label: title.clone(),
                    },
                );
            }
        }
    }

    fn enter_current_item(
        &mut self,
        resolver: &dyn RoutineTargetResolver,
        effects: &mut Vec<RoutineEffect>,
    ) {
        self.elapsed_s = 0.0;
        self.due_fired = false;
        let Some(item) = self.items.get(self.current_idx).cloned() else {
            self.finished = true;
            self.current_missing = false;
            self.current_resolved = None;
            effects.push(RoutineEffect::Finished(self.build_summary()));
            return;
        };
        let resolved = resolver.resolve(&item.target, item.fallback_title.as_deref());
        match &resolved {
            ResolvedTarget::Found { .. } => {
                self.current_missing = false;
                self.record_practiced_loop(&item, &resolved);
                effects.push(RoutineEffect::LoadItemPaused {
                    start_ramp: item.target.start_ramp(),
                    target: item.target,
                    preset_override: item.preset_override,
                });
            }
            ResolvedTarget::Missing { fallback_title } => {
                self.current_missing = true;
                effects.push(RoutineEffect::Notice(format!(
                    "Item '{fallback_title}' is missing; timer paused at 0:00."
                )));
            }
        }
        self.current_resolved = Some(resolved);
    }

    fn mark_outgoing_on_next(&mut self) {
        let Some(item) = self.items.get(self.current_idx) else {
            return;
        };
        let is_skipped = self.current_missing
            || (item.target_duration_s.is_some()
                && self.elapsed_s < ROUTINE_MIN_COMPLETE_ELAPSED_S);
        if is_skipped {
            if !self.completed_ids.contains(&item.id) {
                self.skipped_ids.insert(item.id.clone());
            }
        } else {
            self.skipped_ids.remove(&item.id);
            self.completed_ids.insert(item.id.clone());
        }
    }

    pub fn next(&mut self, resolver: &dyn RoutineTargetResolver) -> Vec<RoutineEffect> {
        let mut effects = Vec::new();
        if self.finished {
            return effects;
        }
        self.mark_outgoing_on_next();
        if self.current_idx + 1 >= self.items.len() {
            self.finished = true;
            effects.push(RoutineEffect::Finished(self.build_summary()));
            return effects;
        }
        self.current_idx += 1;
        self.enter_current_item(resolver, &mut effects);
        effects
    }

    pub fn prev(&mut self, resolver: &dyn RoutineTargetResolver) -> Vec<RoutineEffect> {
        let mut effects = Vec::new();
        if self.finished || self.current_idx == 0 {
            return effects;
        }
        self.current_idx -= 1;
        self.enter_current_item(resolver, &mut effects);
        effects
    }

    /// Removes the currently active item when it is missing from the store and
    /// advances to the next item (or finishes if empty).
    #[allow(dead_code)] // Public domain API for missing-item cleanup.
    pub fn remove_current_missing(
        &mut self,
        store: &mut RoutineStore,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<RoutineEffect> {
        let mut effects = Vec::new();
        if self.finished || !self.current_missing || self.current_idx >= self.items.len() {
            return effects;
        }
        let removed_id = self.items.remove(self.current_idx).id;
        if !self.is_adhoc {
            store.remove_item_by_id(&self.routine_id, &removed_id);
        }
        if self.items.is_empty() {
            self.finished = true;
            self.current_missing = false;
            self.current_resolved = None;
            effects.push(RoutineEffect::Finished(self.build_summary()));
            return effects;
        }
        if self.current_idx >= self.items.len() {
            self.finished = true;
            self.current_missing = false;
            self.current_resolved = None;
            effects.push(RoutineEffect::Finished(self.build_summary()));
            return effects;
        }
        self.enter_current_item(resolver, &mut effects);
        effects
    }

    #[allow(dead_code)] // Public domain API for snap-back recovery.
    pub fn snap_back_to_current(
        &mut self,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<RoutineEffect> {
        let mut effects = Vec::new();
        if self.finished {
            return effects;
        }
        self.auto_pause_reasons
            .remove(&AutoPauseReason::OutOfBandSong);
        let Some(item) = self.items.get(self.current_idx).cloned() else {
            return effects;
        };
        let resolved = resolver.resolve(&item.target, item.fallback_title.as_deref());
        match &resolved {
            ResolvedTarget::Found { .. } => {
                self.current_missing = false;
                effects.push(RoutineEffect::LoadItemPaused {
                    start_ramp: item.target.start_ramp(),
                    target: item.target,
                    preset_override: item.preset_override,
                });
            }
            ResolvedTarget::Missing { fallback_title } => {
                self.current_missing = true;
                effects.push(RoutineEffect::Notice(format!(
                    "Item '{fallback_title}' is missing; timer paused at 0:00."
                )));
            }
        }
        self.current_resolved = Some(resolved);
        effects
    }

    /// Live-syncs edits to the backing routine by item `id` without restarting
    /// audio when the current item remains present.
    pub fn sync_from_routine(
        &mut self,
        routine: &PracticeRoutine,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<RoutineEffect> {
        let mut effects = Vec::new();
        if self.finished || routine.id != self.routine_id {
            return effects;
        }
        self.routine_name = routine.name.clone();
        let prev_id = self.items.get(self.current_idx).map(|i| i.id.clone());
        let prev_idx = self.current_idx;
        self.items = routine.items.clone();

        if self.items.is_empty() {
            self.finished = true;
            self.current_missing = false;
            self.current_resolved = None;
            effects.push(RoutineEffect::Stopped(self.early_stop_summary()));
            return effects;
        }

        if let Some(id) = prev_id
            && let Some(new_idx) = self.items.iter().position(|i| i.id == id)
        {
            self.current_idx = new_idx;
            return effects;
        }

        if prev_idx >= self.items.len() {
            self.finished = true;
            self.current_missing = false;
            self.current_resolved = None;
            effects.push(RoutineEffect::Finished(self.build_summary()));
            return effects;
        }

        self.current_idx = prev_idx;
        self.enter_current_item(resolver, &mut effects);
        effects
    }

    #[allow(dead_code)] // Cross-ticket seam consumed by #112 quick-queue.
    pub fn append_item_live(&mut self, mut item: RoutineItem) {
        if item.id.is_empty() || self.items.iter().any(|i| i.id == item.id) {
            let existing = &self.items;
            item.id = ensure_unique_id("item", |cand| existing.iter().any(|i| i.id == cand));
        }
        self.items.push(item);
    }

    fn build_summary(&self) -> RoutineSummary {
        let practiced_loops = self
            .practiced_loops_order
            .iter()
            .filter_map(|k| self.practiced_loops_by_key.get(k).cloned())
            .collect();
        RoutineSummary {
            routine_name: self.routine_name.clone(),
            is_adhoc: self.is_adhoc,
            total_real_s: self.total_real_s,
            completed: self.completed_ids.len(),
            skipped: self.skipped_ids.len(),
            total: self.items.len(),
            practiced_loops,
        }
    }

    fn early_stop_summary(&self) -> Option<RoutineSummary> {
        let interacted = self.completed_ids.len() + self.skipped_ids.len();
        if interacted >= 1 || self.total_real_s >= ROUTINE_EARLY_STOP_SUMMARY_S {
            Some(self.build_summary())
        } else {
            None
        }
    }

    pub fn stop_early(&mut self) -> Option<RoutineSummary> {
        self.finished = true;
        self.early_stop_summary()
    }

    #[allow(dead_code)] // Public domain API for saving ad-hoc routines.
    pub fn save_adhoc_to_store(&mut self, store: &mut RoutineStore) -> Option<PracticeRoutine> {
        if !self.is_adhoc {
            return None;
        }
        let routine = PracticeRoutine {
            id: self.routine_id.clone(),
            name: self.routine_name.clone(),
            items: self.items.clone(),
        };
        let saved = store.save_adhoc_routine(&routine);
        self.routine_id = saved.id.clone();
        self.is_adhoc = false;
        Some(saved)
    }
}

// Keeps the exact public variant shape specified for PracticeSessionManager.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum ActiveSession {
    None,
    Routine(ActiveRoutineSession),
    Playlist(ActivePlaylistSession),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Cross-ticket seam consumed by #112 quick-queue.
pub enum QuickQueueOutcome {
    AppendedToActiveSession { routine_id: String },
    AppendedToStoredRoutine { routine_id: String },
}

#[derive(Debug)]
pub struct PracticeSessionManager {
    active: ActiveSession,
}

impl Default for PracticeSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PracticeSessionManager {
    pub fn new() -> Self {
        Self {
            active: ActiveSession::None,
        }
    }

    pub fn active(&self) -> &ActiveSession {
        &self.active
    }

    pub fn active_mut(&mut self) -> &mut ActiveSession {
        &mut self.active
    }

    pub fn start_routine(
        &mut self,
        routine: &PracticeRoutine,
        is_adhoc: bool,
        cue_chime_enabled: bool,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<RoutineEffect> {
        // Mutual exclusion: cleanly stop any active Playlist or Routine.
        self.active = ActiveSession::None;
        let (session, effects) =
            ActiveRoutineSession::start(routine, is_adhoc, cue_chime_enabled, resolver);
        if !session.is_finished() {
            self.active = ActiveSession::Routine(session);
        }
        effects
    }

    pub fn start_playlist(
        &mut self,
        playlist: &Playlist,
        start_idx: usize,
        resolver: &dyn RoutineTargetResolver,
    ) -> Vec<PlaylistEffect> {
        // Mutual exclusion: cleanly stop any active Routine or Playlist.
        self.active = ActiveSession::None;
        let (session, effects) = ActivePlaylistSession::start(playlist, start_idx, resolver);
        if !session.is_stopped() {
            self.active = ActiveSession::Playlist(session);
        }
        effects
    }

    pub fn stop_current(&mut self) -> Option<RoutineSummary> {
        let prev = std::mem::replace(&mut self.active, ActiveSession::None);
        match prev {
            ActiveSession::Routine(mut r) => r.stop_early(),
            ActiveSession::Playlist(_) | ActiveSession::None => None,
        }
    }

    #[allow(dead_code)] // Cross-ticket seam consumed by #112 quick-queue.
    pub fn quick_queue_item(
        &mut self,
        store: &mut RoutineStore,
        last_routine_id: &str,
        item: RoutineItem,
    ) -> QuickQueueOutcome {
        if let ActiveSession::Routine(ref mut r) = self.active {
            let routine_id = r.routine_id().to_string();
            r.append_item_live(item);
            return QuickQueueOutcome::AppendedToActiveSession { routine_id };
        }
        let routine_id = store.quick_queue_item(last_routine_id, item);
        QuickQueueOutcome::AppendedToStoredRoutine { routine_id }
    }
}

/// Synthesizes a gentle ~350 ms two-note harmonic bell chime (A5 -> E6) as
/// interleaved stereo `f32` PCM scaled by `metronome_volume` (`0..=100`).
/// Returns an empty `Vec` when `metronome_volume <= 0` or `sample_rate == 0`.
pub fn synthesize_routine_chime_stereo_f32(sample_rate: u32, metronome_volume: i32) -> Vec<f32> {
    if sample_rate == 0 || metronome_volume <= 0 {
        return Vec::new();
    }
    let gain = (metronome_volume.clamp(0, 100) as f32) / 100.0;
    let total_dur_s = 0.35_f32;
    let total_frames = (sample_rate as f32 * total_dur_s).round().max(1.0) as usize;
    let note2_start_s = 0.14_f32;
    let tau = std::f32::consts::TAU;

    let mut out = Vec::with_capacity(total_frames * 2);
    for i in 0..total_frames {
        let t = i as f32 / sample_rate as f32;
        let mut s = 0.0_f32;

        // Note 1: A5 (880 Hz) with subtle second harmonic
        let env1 = (t / 0.008).min(1.0) * (-t * 14.0).exp();
        s += env1 * (0.65 * (tau * 880.0 * t).sin() + 0.18 * (tau * 1760.0 * t).sin());

        // Note 2: E6 (1318.51 Hz) with subtle second harmonic
        if t >= note2_start_s {
            let t2 = t - note2_start_s;
            let env2 = (t2 / 0.008).min(1.0) * (-t2 * 13.0).exp();
            s += env2 * (0.60 * (tau * 1318.51 * t2).sin() + 0.15 * (tau * 2637.02 * t2).sin());
        }

        let sample = (s * 0.42 * gain).clamp(-1.0, 1.0);
        out.push(sample);
        out.push(sample);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn mk_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fretline_routine_{}_{}_{}",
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

    struct FakeResolver {
        songs: HashMap<String, String>,
        loops: HashMap<(String, String), (String, String, f64)>,
        licks: HashMap<String, (String, f64)>,
    }

    impl FakeResolver {
        fn new() -> Self {
            Self {
                songs: HashMap::new(),
                loops: HashMap::new(),
                licks: HashMap::new(),
            }
        }

        fn with_song(mut self, slug: &str, title: &str) -> Self {
            self.songs.insert(slug.to_string(), title.to_string());
            self
        }

        fn with_loop(
            mut self,
            slug: &str,
            loop_id: &str,
            song_title: &str,
            loop_label: &str,
            dur_s: f64,
        ) -> Self {
            self.loops.insert(
                (slug.to_string(), loop_id.to_string()),
                (song_title.to_string(), loop_label.to_string(), dur_s),
            );
            self
        }

        #[allow(dead_code)] // Test helper kept for future lick-resolver cases.
        fn with_lick(mut self, id: &str, title: &str, dur_s: f64) -> Self {
            self.licks
                .insert(id.to_string(), (title.to_string(), dur_s));
            self
        }
    }

    impl RoutineTargetResolver for FakeResolver {
        fn resolve(
            &self,
            target: &RoutineItemTarget,
            fallback_title: Option<&str>,
        ) -> ResolvedTarget {
            match target {
                RoutineItemTarget::Song { song_slug } => match self.songs.get(song_slug) {
                    Some(title) => ResolvedTarget::Found {
                        title: title.clone(),
                        subtitle: "Song".to_string(),
                        duration_s: Some(180.0),
                        default_preset_hint: Some("Default Rig".to_string()),
                    },
                    None => ResolvedTarget::Missing {
                        fallback_title: fallback_title
                            .map(str::to_string)
                            .unwrap_or_else(|| song_slug.clone()),
                    },
                },
                RoutineItemTarget::Loop {
                    song_slug, loop_id, ..
                } => match self.loops.get(&(song_slug.clone(), loop_id.clone())) {
                    Some((song_title, label, dur)) => ResolvedTarget::Found {
                        title: label.clone(),
                        subtitle: song_title.clone(),
                        duration_s: Some(*dur),
                        default_preset_hint: None,
                    },
                    None => ResolvedTarget::Missing {
                        fallback_title: fallback_title
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("{song_slug}/{loop_id}")),
                    },
                },
                RoutineItemTarget::Lick { lick_id } => match self.licks.get(lick_id) {
                    Some((title, dur)) => ResolvedTarget::Found {
                        title: title.clone(),
                        subtitle: "Lick".to_string(),
                        duration_s: Some(*dur),
                        default_preset_hint: None,
                    },
                    None => ResolvedTarget::Missing {
                        fallback_title: fallback_title
                            .map(str::to_string)
                            .unwrap_or_else(|| lick_id.clone()),
                    },
                },
            }
        }
    }

    #[test]
    fn test_stores_atomic_roundtrip_missing_and_corrupt_files() {
        let dir = mk_temp_dir("stores_io");
        let routines_path = dir.join("routines.json");
        let playlists_path = dir.join("playlists.json");

        // Missing files load cleanly as empty stores
        assert!(RoutineStore::load(&routines_path).unwrap().all().is_empty());
        assert!(
            PlaylistStore::load(&playlists_path)
                .unwrap()
                .all()
                .is_empty()
        );

        // Populate and round-trip routines
        let mut rstore = RoutineStore::default();
        let rid = rstore.create("Warmup").id.clone();
        rstore.add_item(
            &rid,
            RoutineItem::new(RoutineItemTarget::song("pneuma"))
                .with_duration(Some(120))
                .with_note("Focus on dynamics")
                .with_preset_override(Some(PresetOverride::Preset("u1".to_string())))
                .with_fallback_title(Some("Pneuma".to_string())),
        );
        rstore.add_item(
            &rid,
            RoutineItem::new(RoutineItemTarget::loop_target("pneuma", "lp-1", true))
                .with_preset_override(Some(PresetOverride::PresetSet("set-1".to_string()))),
        );
        rstore.add_item(&rid, RoutineItem::new(RoutineItemTarget::lick("lick-9")));
        rstore.save(&routines_path).unwrap();

        let reloaded_r = RoutineStore::load(&routines_path).unwrap();
        assert_eq!(reloaded_r, rstore);

        // Populate and round-trip playlists (duplicates allowed)
        let mut pstore = PlaylistStore::default();
        let pid = pstore.create("Live Set").id.clone();
        pstore.append_song(&pid, "pneuma");
        pstore.append_song(&pid, "schism");
        pstore.append_song(&pid, "pneuma");
        pstore.save(&playlists_path).unwrap();

        let reloaded_p = PlaylistStore::load(&playlists_path).unwrap();
        assert_eq!(reloaded_p, pstore);

        // Corrupt JSON surfaces an error
        fs::write(&routines_path, "{ not valid json").unwrap();
        assert!(RoutineStore::load(&routines_path).is_err());

        // Unsupported version surfaces an error
        fs::write(&playlists_path, r#"{"version":99,"playlists":[]}"#).unwrap();
        assert!(PlaylistStore::load(&playlists_path).is_err());

        // Write error (directory at target path) surfaces an error
        let dir_as_file = dir.join("blocked.json");
        fs::create_dir_all(&dir_as_file).unwrap();
        assert!(rstore.save(&dir_as_file).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_playlist_and_routine_crud_duplicate_and_quick_queue() {
        let mut pstore = PlaylistStore::default();
        let pid = pstore.create("Set A").id.clone();
        assert!(pstore.rename(&pid, "Set A Renamed"));
        pstore.append_song(&pid, "a");
        pstore.append_song(&pid, "b");
        pstore.append_song(&pid, "a"); // duplicate allowed
        assert!(pstore.move_item(&pid, 0, 1));
        assert_eq!(pstore.get(&pid).unwrap().song_slugs, vec!["b", "a", "a"]);
        assert!(pstore.remove_item(&pid, 1));
        assert_eq!(pstore.get(&pid).unwrap().song_slugs, vec!["b", "a"]);
        assert!(pstore.delete(&pid));
        assert!(pstore.all().is_empty());

        let mut rstore = RoutineStore::default();
        // Quick-queue when empty auto-creates "Quick Practice"
        let auto_id = rstore.quick_queue_item("", RoutineItem::new(RoutineItemTarget::song("s1")));
        assert_eq!(
            rstore.get(&auto_id).unwrap().name,
            DEFAULT_QUICK_PRACTICE_NAME
        );
        assert_eq!(rstore.get(&auto_id).unwrap().items.len(), 1);

        let r2 = rstore.create("Night Drills").id.clone();
        let q_id = rstore.quick_queue_item(&r2, RoutineItem::new(RoutineItemTarget::song("s2")));
        assert_eq!(q_id, r2);

        // Update item fields
        let item_id = rstore.get(&r2).unwrap().items[0].id.clone();
        assert!(rstore.update_item(
            &r2,
            &item_id,
            RoutineItemPatch {
                target_duration_s: Some(Some(90)),
                note: Some("Use neck pickup".to_string()),
                preset_override: Some(Some(PresetOverride::Preset("p-1".to_string()))),
                start_ramp: None,
            }
        ));
        let updated = &rstore.get(&r2).unwrap().items[0];
        assert_eq!(updated.target_duration_s, Some(90));
        assert_eq!(updated.note, "Use neck pickup");

        // Duplicate clones with fresh IDs and "<Name> (Copy)"
        let copy = rstore.duplicate(&r2).unwrap().clone();
        assert_eq!(copy.name, "Night Drills (Copy)");
        assert_ne!(copy.id, r2);
        assert_ne!(copy.items[0].id, item_id);
        assert_eq!(copy.items[0].note, "Use neck pickup");

        // Move and remove
        rstore.add_item(&r2, RoutineItem::new(RoutineItemTarget::song("s3")));
        assert!(rstore.move_item(&r2, 1, -1));
        assert_eq!(
            rstore.get(&r2).unwrap().items[0].target,
            RoutineItemTarget::song("s3")
        );
        assert!(rstore.remove_item(&r2, 0));
        assert_eq!(rstore.get(&r2).unwrap().items.len(), 1);
        assert!(rstore.delete(&r2));
    }

    #[test]
    fn test_dynamic_resolver_reflects_renames_and_missing_licks() {
        let dir = mk_temp_dir("resolver");
        let songs_dir = dir.join("songs");
        fs::create_dir_all(songs_dir.join("pneuma")).unwrap();
        fs::write(songs_dir.join("pneuma/full.flac"), b"fLaC").unwrap();
        let songs_json = json!({
            "songs": [{
                "slug": "pneuma",
                "title": "Pneuma (Renamed)",
                "duration": 210.0,
                "loops": [{
                    "id": "lp-1",
                    "label": "Chorus Riff v2",
                    "start_s": 30.0,
                    "end_s": 60.0
                }]
            }]
        });
        let songs_file = songs_dir.join("songs.json");
        fs::write(&songs_file, serde_json::to_string(&songs_json).unwrap()).unwrap();

        let catalog = SongCatalog::new(songs_file, songs_dir);
        let resolver = SongCatalogResolver::new(&catalog, &[]);

        match resolver.resolve(&RoutineItemTarget::song("pneuma"), Some("Old Title")) {
            ResolvedTarget::Found {
                title, duration_s, ..
            } => {
                assert_eq!(title, "Pneuma (Renamed)");
                assert_eq!(duration_s, Some(210.0));
            }
            other => panic!("expected Found song, got {other:?}"),
        }

        match resolver.resolve(
            &RoutineItemTarget::loop_target("pneuma", "lp-1", false),
            None,
        ) {
            ResolvedTarget::Found {
                title,
                subtitle,
                duration_s,
                ..
            } => {
                assert_eq!(title, "Chorus Riff v2");
                assert_eq!(subtitle, "Pneuma (Renamed)");
                assert_eq!(duration_s, Some(30.0));
            }
            other => panic!("expected Found loop, got {other:?}"),
        }

        // Default Lick resolver returns Missing until Lick Library lands.
        match resolver.resolve(&RoutineItemTarget::lick("lick-1"), Some("Blues Turnaround")) {
            ResolvedTarget::Missing { fallback_title } => {
                assert_eq!(fallback_title, "Blues Turnaround");
            }
            other => panic!("expected Missing lick, got {other:?}"),
        }

        // Optional Lick resolver hook overrides default Missing.
        let hook = |id: &str| {
            if id == "lick-1" {
                Some(ResolvedTarget::Found {
                    title: "Blues Turnaround".to_string(),
                    subtitle: "Lick".to_string(),
                    duration_s: Some(4.5),
                    default_preset_hint: None,
                })
            } else {
                None
            }
        };
        let resolver_with_lick = SongCatalogResolver::new(&catalog, &[]).with_lick_resolver(&hook);
        assert!(matches!(
            resolver_with_lick.resolve(&RoutineItemTarget::lick("lick-1"), None),
            ResolvedTarget::Found { .. }
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_playlist_auto_next_loop_all_missing_skip_oob_and_live_sync() {
        let resolver = FakeResolver::new()
            .with_song("a", "A")
            .with_song("b", "B")
            .with_song("c", "C");

        let playlist = Playlist {
            id: "pl-1".to_string(),
            name: "Show".to_string(),
            song_slugs: vec![
                "missing-1".to_string(),
                "a".to_string(),
                "missing-2".to_string(),
                "b".to_string(),
            ],
        };

        // Start skips missing-1 with Notice and loads "a"
        let (mut session, fx) = ActivePlaylistSession::start(&playlist, 0, &resolver);
        assert_eq!(session.current_song_slug(), Some("a"));
        assert!(fx.iter().any(|e| matches!(e, PlaylistEffect::Notice(_))));
        assert!(fx.contains(&PlaylistEffect::LoadSongAndPlay {
            song_slug: "a".to_string(),
            preserve_audio_mix: true,
            reset_transpose: true,
            reset_speed: true,
            disable_looper: true,
        }));

        // Duplicate eof_seq is ignored
        let fx_eof = session.on_song_eof(1, &resolver);
        assert_eq!(session.current_song_slug(), Some("b"));
        assert!(
            fx_eof
                .iter()
                .any(|e| matches!(e, PlaylistEffect::Notice(_)))
        );
        assert!(session.on_song_eof(1, &resolver).is_empty());

        // With loop_all=true, EOF wraps back to "a"
        session.loop_all = true;
        let _ = session.on_song_eof(2, &resolver);
        assert_eq!(session.current_song_slug(), Some("a"));

        // Live-edit sync preserves playing song when reordered
        let edited = Playlist {
            id: "pl-1".to_string(),
            name: "Show v2".to_string(),
            song_slugs: vec!["c".to_string(), "a".to_string()],
        };
        let sync_fx = session.sync_from_playlist(&edited, &resolver);
        assert!(sync_fx.is_empty());
        assert_eq!(session.current_idx(), 1);
        assert_eq!(session.current_song_slug(), Some("a"));

        // Deleting current song steps cleanly
        let deleted_cur = Playlist {
            id: "pl-1".to_string(),
            name: "Show v3".to_string(),
            song_slugs: vec!["c".to_string()],
        };
        let sync_fx2 = session.sync_from_playlist(&deleted_cur, &resolver);
        assert_eq!(session.current_song_slug(), Some("c"));
        assert!(sync_fx2.iter().any(|e| matches!(
            e,
            PlaylistEffect::LoadSongAndPlay { song_slug, .. } if song_slug == "c"
        )));

        // auto_next=false ignores EOF
        session.auto_next = false;
        assert!(session.on_song_eof(3, &resolver).is_empty());

        // Out-of-band song load stops cleanly
        let oob_fx = session.on_out_of_band_song_load();
        assert_eq!(oob_fx, vec![PlaylistEffect::Stop]);
        assert!(session.is_stopped());
    }

    #[test]
    fn test_routine_timer_soft_cue_auto_pause_snap_back_skip_and_summary() {
        let resolver = FakeResolver::new().with_song("s1", "Song 1").with_loop(
            "s1",
            "lp-1",
            "Song 1",
            "Intro Loop",
            16.0,
        );

        let routine = PracticeRoutine {
            id: "r-1".to_string(),
            name: "Daily".to_string(),
            items: vec![
                RoutineItem::new(RoutineItemTarget::song("s1")).with_duration(Some(10)),
                RoutineItem::new(RoutineItemTarget::loop_target("s1", "lp-1", true))
                    .with_duration(Some(10)),
                RoutineItem::new(RoutineItemTarget::lick("missing-lick"))
                    .with_fallback_title(Some("Missing Lick".to_string())),
            ],
        };

        let (mut session, start_fx) = ActiveRoutineSession::start(&routine, false, true, &resolver);
        assert!(matches!(
            start_fx.as_slice(),
            [RoutineEffect::LoadItemPaused {
                target: RoutineItemTarget::Song { .. },
                start_ramp: false,
                ..
            }]
        ));

        // Stacked auto-pause reasons: timer stops until ALL clear (and manual_paused == false)
        session.set_auto_pause(AutoPauseReason::RecordMode, true);
        session.set_auto_pause(AutoPauseReason::OutOfBandSong, true);
        assert!(session.tick(5.0).is_empty());
        assert_eq!(session.elapsed_s(), 0.0);
        session.set_auto_pause(AutoPauseReason::RecordMode, false);
        assert!(session.is_timer_paused());

        // snap_back_to_current clears OutOfBandSong and reloads active item paused
        let snap_fx = session.snap_back_to_current(&resolver);
        assert!(!session.is_timer_paused());
        assert!(matches!(
            snap_fx.as_slice(),
            [RoutineEffect::LoadItemPaused { .. }]
        ));

        // SoftCue fires chime once when crossing target_duration_s, never auto-advances
        assert!(session.tick(9.5).is_empty());
        let chime_fx = session.tick(1.0);
        assert_eq!(chime_fx, vec![RoutineEffect::PlayCueChime]);
        assert!(session.current_due());
        assert_eq!(session.current_idx(), 0);
        assert!(session.tick(3.0).is_empty()); // latched, does not re-fire

        // next() after >= 5 s marks Completed
        let fx2 = session.next(&resolver);
        assert_eq!(session.current_idx(), 1);
        assert!(matches!(
            fx2.as_slice(),
            [RoutineEffect::LoadItemPaused {
                start_ramp: true,
                ..
            }]
        ));

        // prev() never marks Completed or Skipped
        let _ = session.prev(&resolver);
        assert_eq!(session.current_idx(), 0);
        let _ = session.next(&resolver);
        assert_eq!(session.current_idx(), 1);

        // Timed item advanced under 5 s marks Skipped
        let _ = session.tick(2.0);
        let fx3 = session.next(&resolver);
        assert!(session.current_missing());
        assert!(session.is_timer_paused());
        assert!(fx3.iter().any(|e| matches!(e, RoutineEffect::Notice(_))));

        // Natural finish past last item always produces RoutineSummary
        let fin_fx = session.next(&resolver);
        match fin_fx.as_slice() {
            [RoutineEffect::Finished(summary)] => {
                assert_eq!(summary.routine_name, "Daily");
                assert_eq!(summary.completed, 1);
                assert_eq!(summary.skipped, 2); // loop (<5s) + missing lick
                assert_eq!(summary.total, 3);
                assert_eq!(summary.practiced_loops.len(), 1);
                assert_eq!(summary.practiced_loops[0].loop_label, "Intro Loop");
            }
            other => panic!("expected Finished summary, got {other:?}"),
        }
    }

    #[test]
    fn test_routine_early_stop_threshold_adhoc_save_and_mutual_exclusion() {
        let resolver = FakeResolver::new()
            .with_song("s1", "Song 1")
            .with_song("s2", "Song 2");
        let adhoc = build_adhoc_routine(
            "Quick 2",
            vec![
                RoutineItem::new(RoutineItemTarget::song("s1")),
                RoutineItem::new(RoutineItemTarget::song("s2")),
            ],
        );
        let mut rstore = RoutineStore::default();
        let mut mgr = PracticeSessionManager::new();

        // Start routine -> stop immediately (<10s, 0 completed/skipped) => None summary
        let _ = mgr.start_routine(&adhoc, true, true, &resolver);
        assert!(mgr.stop_current().is_none());

        // Start routine -> save ad-hoc -> tick 10s -> stop => Some summary
        let _ = mgr.start_routine(&adhoc, true, true, &resolver);
        if let ActiveSession::Routine(r) = mgr.active_mut() {
            let saved = r.save_adhoc_to_store(&mut rstore).unwrap();
            assert!(!r.is_adhoc());
            assert_eq!(rstore.all().len(), 1);
            assert_eq!(rstore.all()[0].id, saved.id);
            let _ = r.tick(10.0);
        }
        let summary = mgr.stop_current().expect("expected early-stop summary");
        assert!(summary.total_real_s >= 10.0);

        // Quick-queue while Routine active appends ephemerally
        let _ = mgr.start_routine(&adhoc, false, true, &resolver);
        let outcome = mgr.quick_queue_item(
            &mut rstore,
            "",
            RoutineItem::new(RoutineItemTarget::song("s2")),
        );
        assert!(matches!(
            outcome,
            QuickQueueOutcome::AppendedToActiveSession { .. }
        ));
        if let ActiveSession::Routine(r) = mgr.active() {
            assert_eq!(r.items().len(), 3);
        }

        // Starting a Playlist replaces the active Routine (mutual exclusion)
        let pl = Playlist {
            id: "pl-1".to_string(),
            name: "Set".to_string(),
            song_slugs: vec!["s1".to_string()],
        };
        let _ = mgr.start_playlist(&pl, 0, &resolver);
        assert!(matches!(mgr.active(), ActiveSession::Playlist(_)));
    }

    #[test]
    fn test_chime_synthesis_bounds_and_mute() {
        assert!(synthesize_routine_chime_stereo_f32(48_000, 0).is_empty());
        assert!(synthesize_routine_chime_stereo_f32(48_000, -10).is_empty());
        assert!(synthesize_routine_chime_stereo_f32(0, 60).is_empty());

        let quiet = synthesize_routine_chime_stereo_f32(48_000, 25);
        let loud = synthesize_routine_chime_stereo_f32(48_000, 100);
        assert_eq!(quiet.len(), loud.len());
        assert_eq!(quiet.len() % 2, 0);
        let frames = loud.len() / 2;
        assert!((frames as f32 / 48_000.0 - 0.35).abs() < 0.01);

        let peak_q = quiet.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        let peak_l = loud.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(peak_q > 0.0 && peak_q < peak_l && peak_l <= 1.0);
        assert!(loud.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }
}
