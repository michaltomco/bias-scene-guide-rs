#[cfg(test)]
use super::find_song_entry;
use super::timelines_loops::{
    discover_song_tracks, markers_equal, parse_markers, parse_song_timelines, serialize_markers,
    sort_markers, write_timeline_into_song_entry,
};
use super::types::{
    CatalogFile, LinkedPresets, MAX_PRESET_SET_MEMBERS, MIN_PRESET_SET_MEMBERS, Marker,
    PresetLinkEntry, PresetSet, PresetSetEntry, PresetSetOrigin, PresetSetRecord, SongEntry,
    SongSetups, TIMELINE_INST_KEYS, Timelines,
};
#[cfg(test)]
use super::types::{PresetSetEditorContext, SongInfo};
use super::{SongCatalog, ensure_song_entry_in_catalog, find_song_entry_mut};
use crate::bias_library::{PresetInfo, ai_bank_instrument};
use crate::util::norm;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;

impl SongCatalog {
    #[cfg(test)]
    pub fn song_preset_sets(&self, slug: &str, all_presets: &[PresetInfo]) -> Vec<PresetSet> {
        self.with_catalog(|catalog| {
            let Ok(entry) = find_song_entry(catalog, slug) else {
                return Vec::new();
            };
            let linked = song_linked_presets(catalog, entry, all_presets);
            resolve_song_preset_sets(entry, &linked)
        })
    }

    pub fn preset_linked_songs(&self, preset_uuid: &str) -> Vec<String> {
        let uuid = preset_uuid.trim();
        if uuid.is_empty() {
            return Vec::new();
        }
        self.with_catalog(|catalog| {
            catalog
                .preset_links
                .get(uuid)
                .map(PresetLinkEntry::slugs)
                .unwrap_or_default()
        })
    }

    #[cfg(test)]
    pub(super) fn song_match_prefixes(&self, slug: &str) -> Vec<String> {
        self.with_catalog(|catalog| {
            find_song_entry(catalog, slug)
                .ok()
                .map(|e| e.match_prefixes().to_vec())
                .unwrap_or_default()
        })
    }

    #[cfg(test)]
    pub fn linked_presets(&self, slug: &str, all_presets: &[PresetInfo]) -> LinkedPresets {
        if slug.is_empty() {
            return LinkedPresets::default();
        }
        self.with_catalog(|catalog| {
            let synth = SongEntry::synthetic(slug);
            let entry = find_song_entry(catalog, slug).ok().unwrap_or(&synth);
            song_linked_presets(catalog, entry, all_presets)
        })
    }

    #[cfg(test)]
    pub(super) fn preset_set_editor_context(&self, slug: &str) -> PresetSetEditorContext {
        self.with_catalog(|catalog| {
            let Ok(entry) = find_song_entry(catalog, slug) else {
                return PresetSetEditorContext::default();
            };
            PresetSetEditorContext {
                existing_records: parse_song_preset_sets(entry),
                match_prefixes: entry.match_prefixes().to_vec(),
            }
        })
    }

    pub fn song_ids_for_preset(
        &self,
        preset_name: &str,
        preset_uuid: &str,
        preset_bank: &str,
    ) -> Vec<String> {
        self.with_catalog(|catalog| {
            song_ids_for_preset_in_catalog(catalog, preset_name, preset_uuid, preset_bank)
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

    pub fn link_preset_to_song(&mut self, preset_uuid: &str, slug: &str) -> io::Result<()> {
        let uuid = preset_uuid.trim();
        let slug = slug.trim();
        if uuid.is_empty() || slug.is_empty() {
            return Ok(());
        }
        self.mutate(true, |catalog| {
            let link_dirty = add_preset_link_in_catalog(catalog, uuid, slug);
            let song_dirty = ensure_song_entry_in_catalog(catalog, slug);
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
        self.mutate(false, |catalog| {
            let Some(entry) = catalog.preset_links.get(uuid) else {
                return Ok((false, false));
            };
            let mut slugs = entry.slugs();
            let before = slugs.len();
            slugs.retain(|s| s != slug);
            if slugs.len() == before {
                return Ok((false, false));
            }
            if slugs.is_empty() {
                catalog.preset_links.remove(uuid);
            } else {
                catalog
                    .preset_links
                    .insert(uuid.to_string(), PresetLinkEntry::Multi(slugs));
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
            && !discover_song_tracks(&self.songs_dir, &SongEntry::synthetic(slug)).is_empty();
        self.mutate(has_playable_folder, |catalog| {
            if has_playable_folder {
                ensure_song_entry_in_catalog(catalog, slug);
            }
            let entry = find_song_entry_mut(catalog, slug)?;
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
            write_preset_sets_into_song_entry(entry, &records);
            for uuid in &clean_members {
                add_preset_link_in_catalog(catalog, uuid, slug);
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
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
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
            write_preset_sets_into_song_entry(entry, &records);
            for uuid in &clean_members {
                add_preset_link_in_catalog(catalog, uuid, slug);
            }
            Ok((updated, true))
        })
        .map_err(|e| e.to_string())
    }

    pub fn delete_manual_preset_set(&mut self, slug: &str, set_id: &str) -> Result<(), String> {
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut records = parse_song_preset_sets(entry);
            let before = records.len();
            records.retain(|r| !(r.id == set_id && r.origin == PresetSetOrigin::Manual));
            let dirty = records.len() != before;
            if dirty {
                write_preset_sets_into_song_entry(entry, &records);
            }
            Ok(((), dirty))
        })
        .map_err(|e| e.to_string())
    }

    pub fn save_preset_set_timeline(
        &mut self,
        slug: &str,
        set: &PresetSet,
        markers: &[Marker],
    ) -> io::Result<Vec<Marker>> {
        let sorted = sort_markers(markers);
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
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
            write_preset_sets_into_song_entry(entry, &records);
            Ok((sorted, true))
        })
    }

    pub fn reset_preset_set_timeline(
        &mut self,
        slug: &str,
        set: &PresetSet,
    ) -> io::Result<Vec<Marker>> {
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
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
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            write_timeline_into_song_entry(entry, &set.instrument, &sorted);
            clear_preset_set_timeline_override(entry, set);
            Ok((sorted, true))
        })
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

pub(super) fn parse_song_preset_sets(entry: &SongEntry) -> Vec<PresetSetRecord> {
    let mut out = Vec::new();
    let Some(arr) = entry.preset_sets.as_deref() else {
        return out;
    };
    for item in arr {
        let id = item.id.trim().to_string();
        if id.is_empty() {
            continue;
        }
        let label = item.label.as_deref().unwrap_or("").trim().to_string();
        let instrument = item
            .instrument
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let members: Vec<String> = item
            .members
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let origin = item
            .origin
            .as_deref()
            .map(PresetSetOrigin::from_str_lossy)
            .unwrap_or(PresetSetOrigin::Manual);
        let timeline = match item.timeline.as_ref() {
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

pub(super) fn resolve_song_preset_sets(
    entry: &SongEntry,
    linked: &LinkedPresets,
) -> Vec<PresetSet> {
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

pub(crate) fn preset_effective_instrument(bank: &str) -> &'static str {
    ai_bank_instrument(bank).unwrap_or_else(|| infer_instrument_from_bank(bank))
}

pub(crate) fn validate_preset_set_member_instruments(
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

pub(crate) fn check_members_against_claimed(
    claimed: &HashSet<&str>,
    members: &[String],
) -> io::Result<()> {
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

pub(super) fn check_manual_preset_set_conflicts(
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

pub(super) fn merge_preset_set_record_entry(
    rec: &PresetSetRecord,
    existing: Option<&PresetSetEntry>,
) -> PresetSetEntry {
    let extra = existing.map(|prev| prev.extra.clone()).unwrap_or_default();
    PresetSetEntry {
        id: rec.id.clone(),
        label: Some(rec.label.clone()),
        instrument: Some(rec.instrument.clone()),
        members: Some(rec.members.clone()),
        origin: Some(rec.origin.as_str().to_string()),
        timeline: rec.timeline.as_deref().map(serialize_markers),
        extra,
    }
}

pub(super) fn prev_preset_sets_by_id(entry: &SongEntry) -> HashMap<String, PresetSetEntry> {
    entry
        .preset_sets
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|ps| {
            let id = ps.id.trim();
            if id.is_empty() {
                None
            } else {
                Some((id.to_string(), ps.clone()))
            }
        })
        .collect()
}

pub(super) fn write_preset_sets_into_song_entry(
    entry: &mut SongEntry,
    records: &[PresetSetRecord],
) {
    let prev_by_id = prev_preset_sets_by_id(entry);
    if records.is_empty() {
        entry.preset_sets = None;
    } else {
        entry.preset_sets = Some(
            records
                .iter()
                .map(|r| merge_preset_set_record_entry(r, prev_by_id.get(&r.id)))
                .collect(),
        );
    }
}

pub(super) fn is_empty_auto_stub(rec: &PresetSetRecord, existing: Option<&PresetSetEntry>) -> bool {
    if rec.origin != PresetSetOrigin::AutoGrouped || rec.timeline.is_some() {
        return false;
    }
    match existing {
        None => true,
        Some(prev) => prev.extra.is_empty(),
    }
}

pub(super) fn clear_preset_set_timeline_override(entry: &mut SongEntry, set: &PresetSet) -> bool {
    let mut records = parse_song_preset_sets(entry);
    let Some(idx) = find_preset_set_record_idx(&records, set) else {
        return false;
    };
    let prev_by_id = prev_preset_sets_by_id(entry);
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
    write_preset_sets_into_song_entry(entry, &records);
    true
}

pub fn preset_set_has_divergence(set: &PresetSet, song_timelines: &Timelines) -> bool {
    match set.timeline_override {
        Some(ref ovr) => !markers_equal(ovr, song_timelines.get(&set.instrument)),
        None => false,
    }
}

pub(super) fn find_preset_set_record_idx(
    records: &[PresetSetRecord],
    set: &PresetSet,
) -> Option<usize> {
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

pub(crate) fn extract_preset_model_suffix(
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

pub(super) fn song_ids_for_preset_in_catalog(
    catalog: &CatalogFile,
    preset_name: &str,
    preset_uuid: &str,
    preset_bank: &str,
) -> Vec<String> {
    let songs = &catalog.songs;
    if songs.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let push = |out: &mut Vec<String>, seen: &mut HashSet<String>, slug: &str| {
        if !slug.is_empty() && seen.insert(slug.to_string()) {
            out.push(slug.to_string());
        }
    };
    let uuid = preset_uuid.trim();
    if !uuid.is_empty()
        && let Some(entry) = catalog.preset_links.get(uuid)
    {
        for linked_slug in entry.slugs() {
            if songs.iter().any(|s| s.slug == linked_slug) {
                push(&mut out, &mut seen, &linked_slug);
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    if ai_bank_instrument(preset_bank).is_some() {
        for s in songs {
            let slug = s.slug.as_str();
            let title = s.title.as_deref().unwrap_or("");
            let prefixes = s.match_prefixes();
            if extract_preset_model_suffix(preset_name, title, prefixes).is_some() {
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
            let slug = s.slug.as_str();
            let prefixes = s.match_prefixes();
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

pub(super) fn parse_preset_link_slugs(val: &Value) -> Vec<String> {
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

pub(super) fn add_preset_link_in_catalog(
    catalog: &mut CatalogFile,
    preset_uuid: &str,
    slug: &str,
) -> bool {
    let mut slugs = catalog
        .preset_links
        .get(preset_uuid)
        .map(PresetLinkEntry::slugs)
        .unwrap_or_default();
    if slugs.iter().any(|s| s == slug) {
        return false;
    }
    slugs.push(slug.to_string());
    catalog
        .preset_links
        .insert(preset_uuid.to_string(), PresetLinkEntry::Multi(slugs));
    true
}

pub(super) fn song_linked_presets(
    catalog: &CatalogFile,
    song_entry: &SongEntry,
    all_presets: &[PresetInfo],
) -> LinkedPresets {
    let slug = song_entry.slug.as_str();
    let title = song_entry.title.as_deref().unwrap_or("");
    let matches = song_entry.match_prefixes();

    let mut bass_map: HashMap<String, PresetInfo> = HashMap::new();
    let mut guitar_map: HashMap<String, PresetInfo> = HashMap::new();

    for p in all_presets {
        if p.uuid.is_empty() {
            continue;
        }
        let linked_slugs = catalog
            .preset_links
            .get(&p.uuid)
            .map(PresetLinkEntry::slugs)
            .unwrap_or_default();
        let explicit = linked_slugs.iter().any(|s| s == slug);
        let in_links = !linked_slugs.is_empty();
        let ai_inst = ai_bank_instrument(&p.bank);
        let auto_ai = !explicit
            && !in_links
            && ai_inst.is_some()
            && extract_preset_model_suffix(&p.name, title, matches).is_some();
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
