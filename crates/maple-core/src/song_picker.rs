use crate::bias_library::{PresetInfo, ai_bank_instrument};
use crate::song_catalog::{
    PresetSet, SongCatalog, extract_preset_model_suffix, infer_instrument_from_bank,
    partition_song_setups, preset_short_label,
};
use std::collections::{HashMap, HashSet};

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

/// Computes the full Song Picker view model from a single consistent `SongCatalog` snapshot.
pub fn project(
    catalog: &SongCatalog,
    all_presets: &[PresetInfo],
    pc_map: &HashMap<String, u8>,
    active: SongPickerActive<'_>,
) -> SongPickerProjection {
    let snapshot = catalog.setup_snapshot(all_presets);
    let mut songs_with_sets: HashSet<String> = HashSet::new();
    let mut playable_songs = Vec::new();

    for song in snapshot.songs {
        if !song.preset_sets.is_empty() {
            songs_with_sets.insert(song.slug.clone());
        }
        if song.has_playable_tracks {
            playable_songs.push(song);
        }
    }

    let sets_song_count = songs_with_sets.len();
    let songs_out = playable_songs
        .into_iter()
        .map(|song| {
            project_song_row(
                song,
                &snapshot.preset_links,
                pc_map,
                sets_song_count,
                &songs_with_sets,
            )
        })
        .collect();

    let connect_active = build_connect_active(active, &snapshot.preset_links);
    SongPickerProjection {
        songs: songs_out,
        connect_active,
    }
}

/// Projects a single Song (preserving `has_copyable_sets` and `connect_active`
/// parity with [`project`]) without projecting every other Song in the catalog.
pub fn project_song(
    catalog: &SongCatalog,
    all_presets: &[PresetInfo],
    pc_map: &HashMap<String, u8>,
    song_slug: &str,
    active: SongPickerActive<'_>,
) -> SongPickerProjection {
    let snapshot = catalog.setup_snapshot(all_presets);
    let mut songs_with_sets: HashSet<String> = HashSet::new();
    let mut target_song = None;

    for song in snapshot.songs {
        if !song.preset_sets.is_empty() {
            songs_with_sets.insert(song.slug.clone());
        }
        if song.has_playable_tracks && song.slug == song_slug {
            target_song = Some(song);
        }
    }

    let sets_song_count = songs_with_sets.len();
    let songs_out = target_song
        .map(|song| {
            vec![project_song_row(
                song,
                &snapshot.preset_links,
                pc_map,
                sets_song_count,
                &songs_with_sets,
            )]
        })
        .unwrap_or_default();

    let connect_active = build_connect_active(active, &snapshot.preset_links);
    SongPickerProjection {
        songs: songs_out,
        connect_active,
    }
}

fn project_song_row(
    song: crate::song_catalog::CatalogSongSetup,
    preset_links: &HashMap<String, Vec<String>>,
    pc_map: &HashMap<String, u8>,
    sets_song_count: usize,
    songs_with_sets: &HashSet<String>,
) -> SongPickerSongRow {
    let linked_slugs_for =
        |uuid: &str| -> &[String] { preset_links.get(uuid).map(Vec::as_slice).unwrap_or(&[]) };

    let prefixes = &song.match_prefixes;
    let setups = partition_song_setups(&song.linked, &song.preset_sets);

    let mut has_missing_pc = false;
    let mut set_rows = Vec::with_capacity(setups.sets.len());
    for pset in setups.sets {
        let inst_lbl = if pset.instrument == "guitar" {
            "Guitar"
        } else {
            "Bass"
        };
        let short_label = preset_short_label(&pset.label, &song.title, prefixes);
        let set_missing_pc = pset.has_missing_pc(pc_map);
        if set_missing_pc {
            has_missing_pc = true;
        }
        let member0_bank = song
            .linked
            .get(&pset.instrument)
            .iter()
            .find(|p| pset.member_uuids.first().map(|u| u.as_str()) == Some(p.uuid.as_str()))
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

    let mut standalone_presets =
        Vec::with_capacity(setups.standalone_bass.len() + setups.standalone_guitar.len());
    for (ik, pinfo) in setups
        .standalone_bass
        .into_iter()
        .map(|p| ("bass", p))
        .chain(setups.standalone_guitar.into_iter().map(|p| ("guitar", p)))
    {
        let inst_lbl = if ik == "guitar" { "Guitar" } else { "Bass" };
        let short_label = preset_short_label(&pinfo.name, &song.title, prefixes);
        let has_pc = pc_map.contains_key(&pinfo.uuid);
        if !has_pc {
            has_missing_pc = true;
        }
        let linked_slugs = linked_slugs_for(&pinfo.uuid);
        let is_explicit = linked_slugs.iter().any(|s| s == &song.slug);
        let shared_song_slugs: Vec<String> = linked_slugs
            .iter()
            .filter(|s| s.as_str() != song.slug.as_str())
            .cloned()
            .collect();
        let link_kind = if !is_explicit {
            PresetLinkKind::AutoMatched
        } else if linked_slugs.len() == 1
            && linked_slugs[0] == song.slug
            && ai_bank_instrument(&pinfo.bank).is_some()
            && extract_preset_model_suffix(&pinfo.name, &song.title, prefixes).is_some()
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

    let has_copyable_sets =
        sets_song_count >= 2 || (sets_song_count == 1 && !songs_with_sets.contains(&song.slug));

    SongPickerSongRow {
        slug: song.slug,
        title: song.title,
        duration: song.duration,
        preset_sets: set_rows,
        standalone_presets,
        has_missing_pc,
        has_copyable_sets,
    }
}

fn build_connect_active(
    active: SongPickerActive<'_>,
    preset_links: &HashMap<String, Vec<String>>,
) -> Option<SongPickerConnectActive> {
    active
        .song_slug
        .filter(|s| !s.is_empty())
        .and_then(|cur_slug| {
            if active.preset_set_active || active.preset_uuid.is_empty() {
                return None;
            }
            let already_linked = preset_links
                .get(active.preset_uuid)
                .map(Vec::as_slice)
                .unwrap_or(&[])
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
        })
}

#[cfg(test)]
#[path = "song_picker_tests.rs"]
mod tests;
