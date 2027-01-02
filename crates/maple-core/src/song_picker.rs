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
mod song_picker_projection_tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::{Path, PathBuf};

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
        let proj = project(
            &catalog,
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
        let proj = project(&catalog, &presets, &pc_map, SongPickerActive::default());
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

        let before = project(&catalog, &presets, &pc_map, SongPickerActive::default());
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

        let after = project(&catalog, &presets, &pc_map, SongPickerActive::default());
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
        let p_eligible = project(
            &catalog,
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
        let p_linked = project(
            &catalog,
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
        let p_set_active = project(
            &catalog,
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
    fn project_song_matches_full_project_for_target_song() {
        let dir = mk_temp_dir("project_song_parity");
        let songs_dir = dir.join("songs");
        let songs_file = dir.join("songs.json");
        write_playable_song(&songs_dir, "song-a");
        write_playable_song(&songs_dir, "song-b");

        let cfg = json!({
            "preset_links": {
                "a1": ["song-a"],
                "a2": ["song-a"],
                "b1": ["song-b"]
            },
            "songs": [
                {
                    "slug": "song-a",
                    "title": "Song A",
                    "match": ["song a"],
                    "duration": 200.0,
                    "timelines": { "bass": [], "guitar": [] },
                    "preset_sets": [
                        {
                            "id": "set-a",
                            "label": "Song A - Rig",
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
                    "duration": 180.0,
                    "timelines": { "bass": [], "guitar": [] }
                }
            ]
        });
        fs::write(&songs_file, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

        let presets = vec![
            PresetInfo {
                name: "A1".into(),
                uuid: "a1".into(),
                bank: "My Bass".into(),
            },
            PresetInfo {
                name: "A2".into(),
                uuid: "a2".into(),
                bank: "My Bass".into(),
            },
            PresetInfo {
                name: "B1".into(),
                uuid: "b1".into(),
                bank: "My Bass".into(),
            },
            PresetInfo {
                name: "Unlinked Guitar".into(),
                uuid: "u-unlinked".into(),
                bank: "My Guitar".into(),
            },
        ];

        let catalog = SongCatalog::new(songs_file, songs_dir);
        let mut pc_map = HashMap::new();
        pc_map.insert("a1".to_string(), 1);
        pc_map.insert("a2".to_string(), 2);

        for slug in ["song-a", "song-b"] {
            let active = SongPickerActive {
                song_slug: Some(slug),
                preset_uuid: "u-unlinked",
                preset_name: "Unlinked Guitar",
                preset_bank: "My Guitar",
                preset_set_active: false,
            };
            let full = project(&catalog, &presets, &pc_map, active);
            let single = project_song(&catalog, &presets, &pc_map, slug, active);
            assert_eq!(single.songs.len(), 1);
            assert_eq!(
                single.songs[0],
                *full.songs.iter().find(|s| s.slug == slug).unwrap()
            );
            assert_eq!(single.connect_active, full.connect_active);
        }

        let missing = project_song(
            &catalog,
            &presets,
            &pc_map,
            "does-not-exist",
            SongPickerActive::default(),
        );
        assert!(missing.songs.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
