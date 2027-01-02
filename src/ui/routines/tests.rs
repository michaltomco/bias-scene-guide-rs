use super::*;

#[test]
fn dock_secondary_visibility_respects_720px_threshold() {
    assert!(!dock_show_secondary_text(719));
    assert!(dock_show_secondary_text(720));
    assert!(dock_show_secondary_text(960));
}

#[test]
fn header_label_shows_live_progress_when_routine_active() {
    assert_eq!(format_routine_header_label(None), "☰ Practice ▾");
    assert_eq!(format_routine_header_label(Some((1, 4))), "☰ 2/4 ▾");
    assert_eq!(format_routine_header_label(Some((0, 0))), "☰ Practice ▾");
}

#[test]
fn routine_timer_formats_open_counting_and_due() {
    assert_eq!(format_routine_timer(65.4, None, false), "1:05 · Open");
    assert_eq!(format_routine_timer(12.9, Some(120), false), "0:12/2:00");
    assert_eq!(
        format_routine_timer(120.0, Some(120), true),
        "2:00/2:00 Done"
    );
}

#[test]
fn routine_meta_distinguishes_timed_and_untimed() {
    let open_item = RoutineItem::new(RoutineItemTarget::song("s1"));
    assert_eq!(
        format_routine_meta(std::slice::from_ref(&open_item)),
        "Untimed · 1 item"
    );
    let timed = open_item.with_duration(Some(180));
    assert_eq!(format_routine_meta(&[timed]), "Timed · 3m · 1 item");
}

#[test]
fn duration_presets_and_custom_mmss_parser() {
    assert_eq!(
        DURATION_PRESETS,
        &[
            (None, "Off"),
            (Some(60), "1m"),
            (Some(120), "2m"),
            (Some(180), "3m"),
            (Some(300), "5m"),
            (Some(600), "10m"),
        ]
    );
    assert_eq!(parse_duration_mmss(""), Some(None));
    assert_eq!(parse_duration_mmss("off"), Some(None));
    assert_eq!(parse_duration_mmss("0:00"), Some(None));
    assert_eq!(parse_duration_mmss("2:30"), Some(Some(150)));
    assert_eq!(parse_duration_mmss("0:45"), Some(Some(45)));
    assert_eq!(parse_duration_mmss("3"), Some(Some(180)));
    assert_eq!(parse_duration_mmss("90s"), Some(Some(90)));
    assert_eq!(parse_duration_mmss("4m"), Some(Some(240)));
    assert_eq!(parse_duration_mmss("1:60"), None);
    assert_eq!(parse_duration_mmss("abc"), None);
}

#[test]
fn summary_save_failure_preserves_adhoc_to_save() {
    let dir = std::env::temp_dir().join(format!("maple_rt_save_fail_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    // Point routines_path at an existing directory so writing fails reliably.
    let mut stores = PracticeSessionStores::in_memory();
    stores.routines_path = dir.clone();
    stores.playlists_path = dir.join("playlists.json");
    let mut error_msg = None;
    let adhoc = build_adhoc_routine(
        "Repertoire Queue",
        vec![RoutineItem::new(RoutineItemTarget::song("s1"))],
    );
    stores.adhoc_to_save = Some(adhoc);
    let res = try_save_adhoc_summary(&mut stores, &mut error_msg);
    assert!(res.is_err());
    assert!(stores.adhoc_to_save.is_some());
    assert!(error_msg.is_some());
    assert!(stores.routine_store.all().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mutate_routine_and_sync_updates_last_routine_id_and_returns_effects() {
    struct FoundResolver;
    impl RoutineTargetResolver for FoundResolver {
        fn resolve(&self, _target: &RoutineItemTarget, fallback: Option<&str>) -> ResolvedTarget {
            ResolvedTarget::Found {
                title: fallback.unwrap_or("ok").to_string(),
                subtitle: String::new(),
                duration_s: None,
                default_preset_hint: None,
            }
        }
    }

    let dir = std::env::temp_dir().join(format!("maple_rt_sync_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut stores = PracticeSessionStores::in_memory();
    stores.last_routine_id = "other".to_string();
    stores.routines_path = dir.join("routines.json");
    stores.playlists_path = dir.join("playlists.json");
    let mut error_msg = None;
    let rid = stores.routine_store.create("Warmup").id.clone();
    stores
        .routine_store
        .add_item(&rid, RoutineItem::new(RoutineItemTarget::song("song-a")));
    let rt = stores.routine_store.get(&rid).unwrap().clone();
    let mut session_mgr = PracticeSessionManager::new();
    let _ = session_mgr.start_routine(&rt, false, false, &FoundResolver);

    // Removing the only item emits a Stopped effect and updates last_routine_id.
    let effects = mutate_routine_and_sync_state(
        &mut session_mgr,
        &mut stores,
        &mut error_msg,
        &rid,
        &FoundResolver,
        |store| {
            store.remove_item(&rid, 0);
        },
    );
    assert_eq!(stores.last_routine_id, rid);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, RoutineEffect::Stopped(_))),
        "expected Stopped effect, got {effects:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alt_nav_gating_requires_play_mode_active_dock_no_rec_no_input() {
    assert!(should_handle_dock_alt_nav(true, true, false, false));
    assert!(!should_handle_dock_alt_nav(false, true, false, false));
    assert!(!should_handle_dock_alt_nav(true, false, false, false));
    assert!(!should_handle_dock_alt_nav(true, true, true, false));
    assert!(!should_handle_dock_alt_nav(true, true, false, true));
}

#[test]
fn playlist_next_title_respects_loop_all() {
    let slugs = vec!["a".to_string(), "b".to_string()];
    let map = |s: &str| format!("Song {s}");
    assert_eq!(
        playlist_next_title(&slugs, 0, false, map),
        Some("Song b".to_string())
    );
    assert_eq!(playlist_next_title(&slugs, 1, false, map), None);
    assert_eq!(
        playlist_next_title(&slugs, 1, true, map),
        Some("Song a".to_string())
    );
}

#[test]
fn duration_chip_label_shows_preset_or_mmss() {
    assert_eq!(duration_chip_label(None), "Off");
    assert_eq!(duration_chip_label(Some(60)), "1m");
    assert_eq!(duration_chip_label(Some(300)), "5m");
    assert_eq!(duration_chip_label(Some(150)), "2:30");
    assert_eq!(duration_chip_label(Some(45)), "0:45");
}

#[test]
fn next_duration_preset_cycles_and_wraps() {
    assert_eq!(next_duration_preset(None), Some(60));
    assert_eq!(next_duration_preset(Some(60)), Some(120));
    assert_eq!(next_duration_preset(Some(600)), None);
    assert_eq!(next_duration_preset(Some(150)), Some(60));
}

#[test]
fn resolve_commit_helpers_skip_noop_and_invalid_inputs() {
    assert_eq!(resolve_commit_name("  Warmup  ", "Warmup"), None);
    assert_eq!(resolve_commit_name("   ", "Warmup"), None);
    assert_eq!(
        resolve_commit_name("  Speed Drill ", "Warmup"),
        Some("Speed Drill".to_string())
    );

    assert_eq!(resolve_commit_note("  focus  ", "focus"), None);
    assert_eq!(
        resolve_commit_note("  keep wrist loose ", "focus"),
        Some("keep wrist loose".to_string())
    );
    assert_eq!(resolve_commit_note("", "focus"), Some(String::new()));

    assert_eq!(resolve_commit_duration("2:30", Some(150)), None);
    assert_eq!(resolve_commit_duration("1:60", Some(150)), None);
    assert_eq!(resolve_commit_duration("off", None), None);
    assert_eq!(resolve_commit_duration("2:30", None), Some(Some(150)));
    assert_eq!(resolve_commit_duration("", Some(150)), Some(None));
}
