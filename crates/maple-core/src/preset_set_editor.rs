use crate::bias_library::PresetInfo;
use crate::song_catalog::{
    CatalogSongSetup, MAX_PRESET_SET_MEMBERS, MIN_PRESET_SET_MEMBERS, PresetSet, PresetSetOrigin,
    SongCatalog, check_members_against_claimed, preset_effective_instrument, title_case_slug,
    validate_manual_preset_set, validate_preset_set_member_instruments,
};
use std::collections::{HashMap, HashSet};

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

fn collect_copyable_preset_sets(
    songs: &[CatalogSongSetup],
    target_slug: &str,
    all_presets: &[PresetInfo],
) -> Vec<CopyablePresetSet> {
    let names_by_uuid: HashMap<&str, &str> = all_presets
        .iter()
        .filter(|p| !p.uuid.is_empty())
        .map(|p| (p.uuid.as_str(), p.name.as_str()))
        .collect();
    let mut out = Vec::new();
    for song in songs {
        if song.slug == target_slug || song.preset_sets.is_empty() {
            continue;
        }
        for set in &song.preset_sets {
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
                source_song_slug: song.slug.clone(),
                source_song_title: song.title.clone(),
                set_id: set.id.clone(),
                label: set.label.clone(),
                instrument: set.instrument.clone(),
                origin: set.origin.clone(),
                member_uuids: set.member_uuids.clone(),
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

#[cfg(test)]
pub fn copyable_preset_sets(
    catalog: &SongCatalog,
    target_slug: &str,
    all_presets: &[PresetInfo],
) -> Vec<CopyablePresetSet> {
    let snapshot = catalog.setup_snapshot(all_presets);
    collect_copyable_preset_sets(&snapshot.songs, target_slug, all_presets)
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

/// Computes the Preset Set editor projection from a single consistent `SongCatalog` snapshot.
pub fn project(
    catalog: &SongCatalog,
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
    let snapshot = catalog.setup_snapshot(all_presets);
    let target_song = snapshot.songs.iter().find(|s| s.slug == slug);

    let song_title = target_song
        .map(|s| s.title.clone())
        .unwrap_or_else(|| title_case_slug(slug));
    let match_prefixes = target_song
        .map(|s| s.match_prefixes.clone())
        .unwrap_or_default();
    let claimed_by_other_manual: HashSet<String> = target_song
        .map(|s| {
            s.preset_set_records
                .iter()
                .filter(|r| {
                    r.origin == PresetSetOrigin::Manual
                        && editing_set_id.as_deref() != Some(r.id.as_str())
                })
                .flat_map(|r| r.members.iter().cloned())
                .collect()
        })
        .unwrap_or_default();
    let linked_uuids: HashSet<&str> = target_song
        .map(|s| {
            s.linked
                .bass
                .iter()
                .chain(s.linked.guitar.iter())
                .map(|p| p.uuid.as_str())
                .collect()
        })
        .unwrap_or_default();

    let candidates = all_presets
        .iter()
        .map(|p| {
            let mut shared_other_songs: Vec<String> = snapshot
                .preset_links
                .get(&p.uuid)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter(|s| s.as_str() != slug)
                .cloned()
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
        collect_copyable_preset_sets(&snapshot.songs, slug, all_presets)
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
}

#[cfg(test)]
mod preset_set_editor_projection_tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::{Path, PathBuf};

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

        let proj = project(&catalog, "schism", None, "bass", &presets, &pc_map);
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
        let create_proj = project(&catalog, "schism", None, "bass", &presets, &pc_map);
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
        let edit_proj = project(
            &catalog,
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

        let proj = project(&catalog, "target", None, "bass", &presets, &pc_map);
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
        let proj_small = project(&catalog, "schism", None, "bass", &small, &pc_map);
        assert_eq!(proj_small.candidates.len(), 5);
        assert_eq!(catalog.read_count(), 1);

        let large: Vec<PresetInfo> = (0..250)
            .map(|i| mk_preset(&format!("p-{i}"), &format!("Preset {i}"), "AI Bass"))
            .collect();
        catalog.reset_read_count();
        let proj_large = project(&catalog, "schism", None, "bass", &large, &pc_map);
        assert_eq!(proj_large.candidates.len(), 250);
        assert_eq!(catalog.read_count(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
