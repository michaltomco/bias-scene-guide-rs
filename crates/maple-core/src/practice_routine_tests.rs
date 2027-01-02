use super::*;
use std::fs;
use std::path::PathBuf;

fn mk_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "maple_routine_{}_{}_{}",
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
    fn resolve(&self, target: &RoutineItemTarget, fallback_title: Option<&str>) -> ResolvedTarget {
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

#[test]
fn practice_session_stores_load_and_persist_roundtrip() {
    let dir = std::env::temp_dir().join(format!("maple-practice-stores-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let r_path = dir.join("routines.json");
    let p_path = dir.join("playlists.json");

    let (mut stores, err) =
        PracticeSessionStores::load(r_path.clone(), p_path.clone(), "last-1".into(), true);
    assert!(err.is_none());
    assert_eq!(stores.last_routine_id, "last-1");
    assert!(stores.routine_cue_chime);
    assert_eq!(stores.last_eof_seq, 0);

    let rid = stores.routine_store.create("Warmup").id.clone();
    let pid = stores.playlist_store.create("Setlist").id.clone();
    assert!(stores.save_routines().is_ok());
    assert!(stores.save_playlists().is_ok());

    let (reloaded, err2) = PracticeSessionStores::load(r_path, p_path, String::new(), false);
    assert!(err2.is_none());
    assert_eq!(reloaded.routine_store.all().len(), 1);
    assert_eq!(reloaded.routine_store.all()[0].id, rid);
    assert_eq!(reloaded.playlist_store.all().len(), 1);
    assert_eq!(reloaded.playlist_store.all()[0].id, pid);

    let _ = fs::remove_dir_all(&dir);
}
