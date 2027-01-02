use super::*;
use serde_json::Value;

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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
fn catalog_reads_the_last_sync_anchor_per_bar_and_pass() {
    let dir = mk_temp_dir("read_sync_anchors");
    let file = dir.join("songs.json");
    let raw = json!({"songs": [{
        "slug": "schism",
        "tabs": {"sync_anchors": [
            {"bar": 4, "pass": 2, "time": 8.127},
            {"bar": 4, "time": 1.0},
            {"bar": 4, "pass": 0, "time": 2.344},
            {"bar": 4, "time": null}
        ]}
    }]});
    atomic_write_json(&file, &raw).unwrap();
    let catalog = SongCatalog::new(file, dir.clone());
    assert_eq!(
        catalog.song_tabs_cfg("schism").sync_anchors,
        [
            SyncAnchor {
                bar: 4,
                pass: 1,
                time: 2.34
            },
            SyncAnchor {
                bar: 4,
                pass: 2,
                time: 8.13
            },
        ]
    );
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

    let after_invalid = catalog
        .upsert_sync_anchor(
            "schism",
            SyncAnchor {
                bar: 4,
                pass: 1,
                time: f64::NAN,
            },
        )
        .expect("ignore non-finite replacement");
    assert_eq!(after_invalid.sync_anchors, after_replace.sync_anchors);

    // Remove existing anchor using the same pass floor as insertion
    let after_rm = catalog
        .remove_sync_anchor("schism", 4, 0)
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let disk_ext: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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

    let persisted: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(
        persisted["songs"][0]["tabs"]["songsterr_url"].as_str(),
        Some(url)
    );

    // Empty or whitespace songsterr_url is omitted from serialized JSON.
    let mut raw2: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let entry: SongEntry =
        serde_json::from_value(json!({ "slug": "pneuma", "title": "Tool - Pneuma" })).unwrap();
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
    let entry_with_records: SongEntry = serde_json::from_value(entry_with_records).unwrap();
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
    let entry: SongEntry = serde_json::from_value(entry).unwrap();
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let mut raw_u: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let mut raw: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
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
    let copyable = crate::preset_set_editor::copyable_preset_sets(&catalog, "schism", &presets);

    assert_eq!(copyable.len(), 3);
    assert!(copyable.iter().all(|c| c.source_song_slug != "schism"));

    // Sorted deterministically by (source_song_title, source_song_slug, label, set_id)
    assert_eq!(
        copyable[0],
        crate::preset_set_editor::CopyablePresetSet {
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
        crate::preset_set_editor::CopyablePresetSet {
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
        crate::preset_set_editor::CopyablePresetSet {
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
    let copyable = crate::preset_set_editor::copyable_preset_sets(&catalog, "schism", &presets);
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
            None,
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
        .apply_tabs_calibration("schism", 0.78, vec![], None, None)
        .expect("clear anchors");
    assert!((cleared.offset - 0.78).abs() < 1e-6);
    assert!(cleared.sync_anchors.is_empty());
    assert_eq!(cleared.default_part, Some(2));
    assert_eq!(cleared.file, before.file);
    assert_eq!(cleared.unroll_repeats, before.unroll_repeats);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_catalog_apply_tabs_calibration_syncs_matching_preset_tab_parts() {
    let dir = mk_temp_dir("apply_tabs_calibration_preset_parts");
    let songs_dir = dir.join("songs");
    fs::create_dir_all(songs_dir.join("schism")).unwrap();
    let songs_file = dir.join("songs.json");
    fs::write(
        &songs_file,
        serde_json::to_string_pretty(&json!({
            "preset_links": {
                "bass-standalone": ["schism"],
                "bass-m1": ["schism"],
                "bass-m2": ["schism"],
                "guitar-standalone": ["schism"],
                "guitar-m1": ["schism"],
                "guitar-m2": ["schism"],
                "other-song-bass": ["pneuma"]
            },
            "preset_tab_parts": {
                "legacy-top-level": 9,
                "pneuma": {
                    "other-song-bass": 4
                },
                "schism": {
                    "bass-standalone": 7,
                    "bass-set": 8,
                    "guitar-standalone": 5,
                    "guitar-set": 6
                }
            },
            "songs": [
                {
                    "slug": "schism",
                    "title": "Schism",
                    "match": ["schism"],
                    "preset_sets": [
                        {
                            "id": "bass-set",
                            "label": "Schism Bass Set",
                            "instrument": "bass",
                            "members": ["bass-m1", "bass-m2"],
                            "origin": "manual"
                        },
                        {
                            "id": "guitar-set",
                            "label": "Schism Guitar Set",
                            "instrument": "guitar",
                            "members": ["guitar-m1", "guitar-m2"],
                            "origin": "manual"
                        }
                    ],
                    "tabs": { "file": "schism/tab.gp5" }
                },
                {
                    "slug": "pneuma",
                    "title": "Pneuma",
                    "tabs": { "file": "pneuma/tab.gp5" }
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mk_preset = |uuid: &str, name: &str, bank: &str| PresetInfo {
        uuid: uuid.to_string(),
        name: name.to_string(),
        bank: bank.to_string(),
    };
    let presets = vec![
        mk_preset("bass-standalone", "Schism Bass Main", "My Bass"),
        mk_preset("bass-m1", "Schism Bass A", "My Bass"),
        mk_preset("bass-m2", "Schism Bass B", "My Bass"),
        mk_preset("bass-ai", "Schism - SansAmp", "AI Bass"),
        mk_preset("guitar-standalone", "Schism Guitar Main", "My Guitar"),
        mk_preset("guitar-m1", "Schism Guitar A", "My Guitar"),
        mk_preset("guitar-m2", "Schism Guitar B", "My Guitar"),
        mk_preset("guitar-ai", "Schism - JCM800", "AI Guitar"),
        mk_preset("other-song-bass", "Pneuma Bass", "My Bass"),
    ];

    let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);
    catalog
        .apply_tabs_calibration(
            "schism",
            0.25,
            vec![SyncAnchor {
                bar: 1,
                pass: 1,
                time: 0.25,
            }],
            Some(3),
            Some(PresetPartSync {
                instrument: "bass",
                all_presets: &presets,
            }),
        )
        .expect("apply bass calibration with preset parts");

    let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(disk["preset_tab_parts"]["legacy-top-level"], 9);
    assert_eq!(disk["preset_tab_parts"]["pneuma"]["other-song-bass"], 4);
    let schism_parts = &disk["preset_tab_parts"]["schism"];
    // Matching bass setups updated (overwriting stale values, including auto-matched AI Bass).
    assert_eq!(schism_parts["bass-standalone"], 3);
    assert_eq!(schism_parts["bass-set"], 3);
    assert_eq!(schism_parts["bass-ai"], 3);
    // Member preset UUIDs inside a Preset Set are NOT written separately.
    assert!(schism_parts.get("bass-m1").is_none());
    assert!(schism_parts.get("bass-m2").is_none());
    // Other instrument setups on the same Song are untouched.
    assert_eq!(schism_parts["guitar-standalone"], 5);
    assert_eq!(schism_parts["guitar-set"], 6);
    assert!(schism_parts.get("guitar-ai").is_none());

    // Percussion instrument leaves preset_tab_parts untouched.
    catalog
        .apply_tabs_calibration(
            "schism",
            0.25,
            vec![SyncAnchor {
                bar: 1,
                pass: 1,
                time: 0.25,
            }],
            Some(1),
            Some(PresetPartSync {
                instrument: "percussion",
                all_presets: &presets,
            }),
        )
        .expect("apply percussion calibration");
    let after_perc: Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(
        after_perc["preset_tab_parts"]["schism"]["bass-standalone"],
        3
    );
    assert_eq!(after_perc["preset_tab_parts"]["schism"]["bass-set"], 3);

    // Omitting default_part leaves preset_tab_parts untouched.
    catalog
        .apply_tabs_calibration(
            "schism",
            0.30,
            vec![],
            None,
            Some(PresetPartSync {
                instrument: "guitar",
                all_presets: &presets,
            }),
        )
        .expect("apply calibration without default_part");
    let after_none: Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(
        after_none["preset_tab_parts"]["schism"]["guitar-standalone"],
        5
    );
    assert_eq!(after_none["preset_tab_parts"]["schism"]["guitar-set"], 6);

    // BIAS-absent fallback (`all_presets: &[]`) updates matching-instrument preset_sets only.
    catalog
        .apply_tabs_calibration(
            "schism",
            0.30,
            vec![],
            Some(0),
            Some(PresetPartSync {
                instrument: "guitar",
                all_presets: &[],
            }),
        )
        .expect("apply guitar calibration with empty preset list");
    let after_fallback: Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(
        after_fallback["preset_tab_parts"]["schism"]["guitar-set"],
        0
    );
    // Bass entries and standalone guitar UUID (unknown without BIAS Library) stay untouched.
    assert_eq!(after_fallback["preset_tab_parts"]["schism"]["bass-set"], 3);
    assert_eq!(
        after_fallback["preset_tab_parts"]["schism"]["guitar-standalone"],
        5
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_catalog_apply_tabs_calibration_no_matching_presets_skips_empty_song_map() {
    let dir = mk_temp_dir("apply_tabs_calibration_no_matches");
    let (songs_file, songs_dir) = crate::song_catalog::tests::seed_catalog(&dir);
    let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

    catalog
        .apply_tabs_calibration(
            "schism",
            0.1,
            vec![],
            Some(2),
            Some(PresetPartSync {
                instrument: "bass",
                all_presets: &[],
            }),
        )
        .expect("apply calibration with no matching setups");

    let disk: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert!(
        disk["preset_tab_parts"].get("schism").is_none(),
        "should not insert empty preset_tab_parts[slug] map: {disk}"
    );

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

#[test]
fn test_typed_catalog_roundtrip_preserves_unknown_keys_and_symlink_target() {
    let dir = mk_temp_dir("typed_roundtrip");
    let songs_dir = dir.join("songs");
    let song_dir = songs_dir.join("schism");
    fs::create_dir_all(&song_dir).unwrap();
    fs::write(song_dir.join("full.flac"), b"dummy").unwrap();

    let real_file = dir.join("real-songs.json");
    let raw = json!({
        "root_unknown": { "nested": 42 },
        "preset_links": {
            "legacy-single": "schism",
            "malformed-entry": 12345
        },
        "preset_tab_parts": {
            "legacy-bare": 2,
            "schism": {
                "custom_key": "keep-me"
            }
        },
        "songs": [
            {
                "slug": "schism",
                "title": "Schism",
                "duration": 400.0,
                "song_unknown": "preserve-song",
                "timelines": {
                    "bass": [{ "time": 10, "scene": 2, "label": "Verse" }],
                    "guitar": [],
                    "timelines_unknown": "preserve-timelines"
                },
                "tabs": {
                    "file": "schism/tab.gp",
                    "tabs_unknown": "preserve-tabs"
                },
                "preset_sets": [
                    {
                        "id": "set-1",
                        "label": "Main",
                        "instrument": "bass",
                        "members": ["p1", "p2"],
                        "origin": "manual",
                        "ps_unknown": true
                    }
                ]
            }
        ]
    });
    atomic_write_json(&real_file, &raw).unwrap();

    #[cfg(unix)]
    let catalog_path = {
        let link = dir.join("songs-link.json");
        std::os::unix::fs::symlink(&real_file, &link).unwrap();
        link
    };
    #[cfg(not(unix))]
    let catalog_path = real_file.clone();

    let mut catalog = SongCatalog::new(catalog_path.clone(), songs_dir);
    catalog.link_preset_to_song("p3", "schism").unwrap();
    catalog
        .save_song_timeline(
            "schism",
            "guitar",
            &[Marker {
                time: 5.5,
                scene: 3,
                label: "Riff".to_string(),
            }],
        )
        .unwrap();
    catalog.update_tabs_offset("schism", 0.25).unwrap();

    #[cfg(unix)]
    assert!(
        fs::symlink_metadata(&catalog_path)
            .unwrap()
            .file_type()
            .is_symlink(),
        "atomic write must keep symlink intact and update target"
    );

    let disk: Value = serde_json::from_str(&fs::read_to_string(&real_file).unwrap()).unwrap();
    assert_eq!(disk["root_unknown"]["nested"], 42);
    assert_eq!(disk["preset_links"]["legacy-single"], "schism");
    assert_eq!(disk["preset_links"]["malformed-entry"], 12345);
    assert_eq!(disk["preset_links"]["p3"], json!(["schism"]));
    assert_eq!(disk["preset_tab_parts"]["legacy-bare"], 2);
    assert_eq!(disk["preset_tab_parts"]["schism"]["custom_key"], "keep-me");
    let s0 = &disk["songs"][0];
    assert_eq!(s0["song_unknown"], "preserve-song");
    assert_eq!(s0["timelines"]["timelines_unknown"], "preserve-timelines");
    assert_eq!(s0["tabs"]["tabs_unknown"], "preserve-tabs");
    assert_eq!(s0["preset_sets"][0]["ps_unknown"], true);
    assert_eq!(s0["tabs"]["offset"], 0.25);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_unified_scan_matches_across_playable_repertoire_and_picker() {
    let dir = mk_temp_dir("unified_scan");
    let songs_dir = dir.join("songs");
    fs::create_dir_all(songs_dir.join("alpha-cat")).unwrap();
    fs::write(songs_dir.join("alpha-cat/full.flac"), b"dummy").unwrap();
    fs::create_dir_all(songs_dir.join("zeta-disk")).unwrap();
    fs::write(songs_dir.join("zeta-disk/full.opus"), b"dummy").unwrap();
    fs::create_dir_all(songs_dir.join("beta-disk")).unwrap();
    fs::write(songs_dir.join("beta-disk/full.mp3"), b"dummy").unwrap();
    // Folder without full mix must be excluded everywhere
    fs::create_dir_all(songs_dir.join("no-full")).unwrap();
    fs::write(songs_dir.join("no-full/bass.opus"), b"dummy").unwrap();

    let songs_file = dir.join("songs.json");
    let raw = json!({
        "preset_links": {},
        "songs": [
            { "slug": "alpha-cat", "title": "Alpha Catalog", "duration": 120.0 },
            { "slug": "alpha-cat", "title": "Duplicate Ignored", "duration": 999.0 },
            { "slug": "no-full", "title": "Missing Full", "duration": 60.0 }
        ]
    });
    atomic_write_json(&songs_file, &raw).unwrap();
    let catalog = SongCatalog::new(songs_file, songs_dir);

    let expected = vec!["alpha-cat", "beta-disk", "zeta-disk"];
    let playable: Vec<String> = catalog
        .list_playable_songs(&[])
        .into_iter()
        .map(|s| s.slug)
        .collect();
    let repertoire: Vec<String> = catalog
        .list_repertoire_songs()
        .into_iter()
        .map(|s| s.slug)
        .collect();
    let picker: Vec<String> = crate::song_picker::project(
        &catalog,
        &[],
        &HashMap::new(),
        crate::song_picker::SongPickerActive::default(),
    )
    .songs
    .into_iter()
    .map(|s| s.slug)
    .collect();

    assert_eq!(playable, expected);
    assert_eq!(repertoire, expected);
    assert_eq!(picker, expected);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_portable_song_snapshot_and_disk_only_fallback() {
    let dir = mk_temp_dir("portable_snapshot");
    let songs_dir = dir.join("songs");
    fs::create_dir_all(songs_dir.join("pneuma")).unwrap();
    fs::write(songs_dir.join("pneuma/full.flac"), b"dummy").unwrap();
    fs::write(songs_dir.join("pneuma/no_bass.flac"), b"dummy").unwrap();
    fs::create_dir_all(songs_dir.join("disk-only")).unwrap();
    fs::write(songs_dir.join("disk-only/full.opus"), b"dummy").unwrap();
    fs::create_dir_all(songs_dir.join("incomplete")).unwrap();
    fs::write(songs_dir.join("incomplete/bass.opus"), b"dummy").unwrap();

    let songs_file = dir.join("songs.json");
    let raw = json!({
        "preset_links": { "p-1": ["pneuma"] },
        "songs": [
            {
                "slug": "pneuma",
                "title": "Pneuma",
                "duration": 713.5,
                "timelines": {
                    "bass": [{ "time": 12.0, "scene": 2, "label": "Verse" }],
                    "guitar": []
                },
                "tabs": {
                    "file": "pneuma/tab.gp5",
                    "default_part": 3,
                    "offset": -0.5,
                    "unroll_repeats": true,
                    "songsterr_url": "https://www.songsterr.com/a/wsa/tool-pneuma",
                    "sync_anchors": [{ "bar": 1, "pass": 1, "time": 2.0 }]
                },
                "loops": [{
                    "id": "loop-1",
                    "label": "Intro",
                    "start_s": 0.0,
                    "end_s": 10.0,
                    "mastery": "learned",
                    "best_clean_speed_pct": 100,
                    "practice_time_s": 120,
                    "last_practiced_at": "2026-12-01T10:00:00Z"
                }]
            }
        ]
    });
    atomic_write_json(&songs_file, &raw).unwrap();
    let catalog = SongCatalog::new(songs_file, songs_dir);

    let snap = catalog
        .portable_song_snapshot("pneuma")
        .expect("catalog snapshot");
    assert_eq!(snap.slug, "pneuma");
    assert_eq!(snap.title, "Pneuma");
    assert_eq!(snap.duration, 713.5);
    assert!(snap.tracks.contains_key("full"));
    assert!(snap.tracks.contains_key("no_bass"));
    assert_eq!(snap.tabs.default_part, Some(3));
    assert_eq!(snap.loops.len(), 1);
    assert_eq!(snap.timelines.bass.len(), 1);

    let disk_snap = catalog
        .portable_song_snapshot("disk-only")
        .expect("disk-only fallback snapshot");
    assert_eq!(disk_snap.slug, "disk-only");
    assert_eq!(disk_snap.title, "Disk Only");
    assert!(disk_snap.tracks.contains_key("full"));

    assert!(catalog.portable_song_snapshot("incomplete").is_none());
    assert!(catalog.portable_song_snapshot("missing").is_none());
    assert!(catalog.song_exists_in_catalog_or_disk("pneuma"));
    assert!(catalog.song_exists_in_catalog_or_disk("disk-only"));
    assert!(!catalog.song_exists_in_catalog_or_disk("missing"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_upsert_imported_song_preserves_local_state_and_loop_mastery() {
    let dir = mk_temp_dir("upsert_import");
    let songs_dir = dir.join("songs");
    fs::create_dir_all(&songs_dir).unwrap();
    let songs_file = dir.join("songs.json");
    let initial = json!({
        "preset_links": { "uuid-bass": ["pneuma"] },
        "preset_tab_parts": { "uuid-bass": { "pneuma": 3 } },
        "songs": [
            {
                "slug": "pneuma",
                "title": "Pneuma (Local)",
                "match": ["tool pneuma", "pneuma"],
                "duration": 700.0,
                "tracks": {
                    "full": "pneuma/full.flac",
                    "vocals": "pneuma/vocals.flac"
                },
                "preset_sets": [
                    { "id": "set-1", "label": "Live", "instrument": "bass", "members": ["u1", "u2"] }
                ],
                "loops": [
                    {
                        "id": "loop-1",
                        "label": "Old Intro",
                        "start_s": 0.0,
                        "end_s": 10.0,
                        "mastery": "learned",
                        "best_clean_speed_pct": 105,
                        "practice_time_s": 600,
                        "last_practiced_at": "2026-12-20T09:30:00Z"
                    },
                    {
                        "id": "loop-old",
                        "label": "Removed",
                        "start_s": 20.0,
                        "end_s": 30.0
                    }
                ]
            }
        ]
    });
    atomic_write_json(&songs_file, &initial).unwrap();
    let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir);

    let mut imported_tracks = BTreeMap::new();
    imported_tracks.insert("full".to_string(), "pneuma/full.m4a".to_string());
    let import = PortableSongImport {
        slug: "pneuma".to_string(),
        title: "Pneuma".to_string(),
        duration: Some(713.5),
        imported_tracks,
        tabs: Some(TabsCfg {
            file: "pneuma/tab.gp".to_string(),
            default_part: Some(2),
            offset: 0.25,
            unroll_repeats: true,
            sync_anchors: vec![
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 1.5,
                },
                SyncAnchor {
                    bar: 1,
                    pass: 0,
                    time: 1.537,
                },
            ],
            songsterr_url: "https://www.songsterr.com/test".to_string(),
        }),
        loops: Some(vec![
            SavedLoop {
                id: "loop-1".to_string(),
                label: "New Intro".to_string(),
                start_s: 1.0,
                end_s: 11.0,
                start_coord: None,
                end_coord: None,
                mastery: MasteryState::NotStarted,
                best_clean_speed_pct: None,
                practice_time_s: 0,
                last_practiced_at: None,
            },
            SavedLoop {
                id: "loop-2".to_string(),
                label: "Chorus".to_string(),
                start_s: 40.0,
                end_s: 60.0,
                start_coord: None,
                end_coord: None,
                mastery: MasteryState::NotStarted,
                best_clean_speed_pct: None,
                practice_time_s: 0,
                last_practiced_at: None,
            },
        ]),
        timelines: Some(Timelines {
            bass: vec![Marker {
                time: 5.0,
                scene: 3,
                label: "Heavy".to_string(),
            }],
            guitar: Vec::new(),
        }),
    };
    catalog.upsert_imported_song(&import).expect("upsert");

    let saved: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(saved["preset_links"]["uuid-bass"], json!(["pneuma"]));
    assert_eq!(saved["preset_tab_parts"]["uuid-bass"]["pneuma"], 3);
    let s0 = &saved["songs"][0];
    assert_eq!(s0["title"], "Pneuma");
    assert_eq!(s0["duration"], 713.5);
    assert_eq!(s0["match"], json!(["tool pneuma", "pneuma"]));
    assert_eq!(s0["preset_sets"][0]["id"], "set-1");
    assert_eq!(s0["tracks"]["full"], "pneuma/full.m4a");
    assert_eq!(s0["tracks"]["vocals"], "pneuma/vocals.flac");
    assert_eq!(s0["tabs"]["file"], "pneuma/tab.gp");
    assert_eq!(
        s0["tabs"]["sync_anchors"],
        json!([{"bar": 1, "pass": 1, "time": 1.54}])
    );
    assert_eq!(s0["timelines"]["bass"][0]["scene"], 3);

    let loops = catalog.song_loops("pneuma");
    assert_eq!(loops.len(), 2);
    assert_eq!(loops[0].id, "loop-1");
    assert_eq!(loops[0].label, "New Intro");
    assert_eq!(loops[0].mastery, MasteryState::Learned);
    assert_eq!(loops[0].best_clean_speed_pct, Some(105));
    assert_eq!(loops[0].practice_time_s, 600);
    assert_eq!(
        loops[0].last_practiced_at.as_deref(),
        Some("2026-12-20T09:30:00Z")
    );
    assert_eq!(loops[1].id, "loop-2");
    assert_eq!(loops[1].mastery, MasteryState::NotStarted);

    // Also test inserting a brand-new song into the catalog.
    let mut new_tracks = BTreeMap::new();
    new_tracks.insert("full".to_string(), "schism/full.opus".to_string());
    catalog
        .upsert_imported_song(&PortableSongImport {
            slug: "schism".to_string(),
            title: "Schism".to_string(),
            duration: Some(407.0),
            imported_tracks: new_tracks,
            ..PortableSongImport::default()
        })
        .expect("upsert new song");
    let saved2: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(saved2["songs"].as_array().unwrap().len(), 2);
    assert_eq!(saved2["songs"][1]["slug"], "schism");
    assert_eq!(saved2["songs"][1]["match"], json!(["schism"]));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_legacy_tabs_retunings_key_deserializes_and_roundtrips_via_extra() {
    let dir = mk_temp_dir("legacy_tabs_retunings");
    let songs_file = dir.join("songs.json");
    let legacy_retunings = json!({
        "0": { "tuning_midi": [43, 38, 33, 26], "fold_octaves": true }
    });
    fs::write(
        &songs_file,
        serde_json::to_string_pretty(&json!({
            "songs": [{
                "slug": "pneuma",
                "title": "Pneuma",
                "tabs": {
                    "file": "pneuma/tab.gp",
                    "unknown_tab_key": "keep-me",
                    "retunings": legacy_retunings
                }
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut catalog = SongCatalog::new(songs_file.clone(), dir.clone());
    let cfg = catalog.song_tabs_cfg("pneuma");
    assert_eq!(cfg.file, "pneuma/tab.gp");

    // Writing an unrelated tabs change preserves unknown fields including legacy "retunings".
    catalog
        .update_tabs_offset("pneuma", 0.5)
        .expect("update tabs offset");
    let saved: Value = serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    assert_eq!(saved["songs"][0]["tabs"]["unknown_tab_key"], "keep-me");
    assert_eq!(saved["songs"][0]["tabs"]["retunings"], legacy_retunings);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_try_refresh_preserves_cache_on_malformed_json_and_recovers() {
    let dir = mk_temp_dir("try_refresh_malformed");
    let (songs_file, songs_dir) = seed_catalog(&dir);
    let catalog = SongCatalog::new(songs_file.clone(), songs_dir);

    assert!(catalog.try_refresh().is_ok());
    let presets = vec![mk_preset(
        "Tool - Schism - Main",
        "preset-uuid-1",
        "AI Bass",
    )];
    let before = catalog
        .load_song_by_slug("schism", &presets, "bass")
        .expect("initial song");
    assert_eq!(before.title, "Tool - Schism");

    // Write malformed JSON -> try_refresh returns Err, cached data remains intact.
    fs::write(&songs_file, "{ this is not valid json").unwrap();
    let err = catalog
        .try_refresh()
        .expect_err("malformed json must return Err");
    assert!(
        err.contains("failed to parse Song Catalog"),
        "unexpected error: {err}"
    );
    let during_error = catalog
        .load_song_by_slug("schism", &presets, "bass")
        .expect("last valid cached song preserved");
    assert_eq!(during_error.title, "Tool - Schism");

    // Repair file with updated title -> try_refresh retries (fingerprint was cleared) and reloads.
    let updated = json!({
        "songs": [
            {
                "slug": "schism",
                "title": "Tool - Schism (Updated)",
                "duration": 403.5,
                "tracks": { "full": "schism/full.flac" }
            }
        ]
    });
    atomic_write_json(&songs_file, &updated).unwrap();
    assert!(catalog.try_refresh().is_ok());
    let after = catalog
        .load_song_by_slug("schism", &presets, "bass")
        .expect("repaired song loads");
    assert_eq!(after.title, "Tool - Schism (Updated)");

    // Missing songs.json returns Ok(()) cleanly without crashing.
    fs::remove_file(&songs_file).unwrap();
    assert!(catalog.try_refresh().is_ok());

    let _ = fs::remove_dir_all(&dir);
}
