use super::test_support::{TempFixture, activate_preset, dry_library, recording_fixture};
use super::*;
use crate::song_catalog::{PresetSetOrigin, Timelines};
use std::fs;

fn activate_set(
    session: &mut SetupSession,
    fx: &TempFixture,
    song_slug: &str,
    set: PresetSet,
    member0_bank: String,
    resolve_bias_scene: impl Fn(&str) -> i32,
) -> SetupPlan {
    session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug,
            target: ActivationTarget::PresetSet { set, member0_bank },
            skip_if_same_song: false,
            persist_prefs: true,
        },
        resolve_bias_scene,
    )
}

fn activate_none(session: &mut SetupSession, fx: &TempFixture, song_slug: &str) -> SetupPlan {
    session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug,
            target: ActivationTarget::NoPreset,
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    )
}

#[test]
fn standalone_preset_selection_on_same_song_resolves_tabs_part_and_suppresses_double_midi() {
    let fx = TempFixture::new("standalone_drift");
    let mut session = SetupSession::new(true);

    // Initial load of Pneuma with Bass preset.
    let bass = fx.presets[0].clone();
    let p1 = activate_preset(&mut session, &fx, "pneuma", bass, |_| 1);
    assert!(p1.reload_song_audio_ui);
    assert_eq!(p1.preferred_tab_part, Some(2));
    assert!(p1.will_auto_switch);
    assert_eq!(
        p1.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_1".into(),
            local_scene: Some(1),
        })
    );

    // Advance playhead to 50.0s (Guitar timeline has scene 4 at 45.0s).
    let _ = session.on_playhead_tick(&fx.catalog, 50.0, true, false);

    // Select Guitar standalone preset on the same Song.
    let gtr = fx.presets[2].clone();
    let p2 = activate_preset(&mut session, &fx, "pneuma", gtr, |_| 1);
    assert!(!p2.reload_song_audio_ui);
    assert_eq!(p2.preferred_tab_part, Some(4));
    assert!(!p2.clear_tab_part_to_default);
    assert!(p2.will_auto_switch);
    // Single combined MIDI target (no standalone PC racing with Auto-Switch CC).
    assert_eq!(
        p2.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_gtr_1".into(),
            local_scene: Some(4),
        })
    );
    assert_eq!(session.active_scene(), Some(4));
    assert_eq!(
        p2.prefs_patch,
        Some(PrefsPatch {
            last_song: "pneuma".into(),
            last_preset_uuid: "u_gtr_1".into(),
            last_preset_set_id: String::new(),
            last_preset_bass_uuid: "u_bass_1".into(),
            last_preset_guitar_uuid: "u_gtr_1".into(),
            auto_switch: true,
        })
    );

    // Immediately following playhead tick inside same span deduplicates MIDI.
    let tick = session.on_playhead_tick(&fx.catalog, 51.0, true, false);
    assert_eq!(tick.midi_switch, None);
}

#[test]
fn selecting_no_preset_clears_scene_emits_no_midi_and_restores_default_tabs_part() {
    let fx = TempFixture::new("no_preset");
    let mut session = SetupSession::new(true);

    let bass = fx.presets[0].clone();
    let _ = activate_preset(&mut session, &fx, "pneuma", bass, |_| 2);
    assert_eq!(session.active_scene(), Some(1));

    let plan = activate_none(&mut session, &fx, "pneuma");
    assert!(!plan.reload_song_audio_ui);
    assert_eq!(*session.active_setup(), ActiveSetup::NoPreset);
    assert_eq!(session.active_scene(), None);
    assert_eq!(plan.midi_switch, None);
    assert_eq!(plan.preferred_tab_part, None);
    assert!(plan.clear_tab_part_to_default);
    assert!(plan.rebuild_scene_semaphore);
    assert_eq!(
        plan.prefs_patch,
        Some(PrefsPatch {
            last_song: "pneuma".into(),
            last_preset_uuid: String::new(),
            last_preset_set_id: String::new(),
            last_preset_bass_uuid: "u_bass_1".into(),
            last_preset_guitar_uuid: String::new(),
            auto_switch: true,
        })
    );
}

#[test]
fn preset_set_selection_auto_and_manual_resolves_continuous_scenes_and_per_set_timeline() {
    let mut fx = TempFixture::new("preset_set");
    let mut session = SetupSession::new(true);

    // Auto-grouped Preset Set has 2 members -> 8 continuous scenes.
    let auto_sets = fx.catalog.song_preset_sets("pneuma", &fx.presets);
    let auto_set = auto_sets
        .iter()
        .find(|s| s.origin == PresetSetOrigin::AutoGrouped)
        .cloned()
        .expect("expected auto-grouped PresetSet");
    assert_eq!(auto_set.scene_count(), 8);

    // Move playhead to 65.0s -> scene 6 -> member 2 (u_bass_2), local scene 2.
    let _ = session.on_playhead_tick(&fx.catalog, 65.0, true, false);
    let p_auto = activate_set(
        &mut session,
        &fx,
        "pneuma",
        auto_set.clone(),
        "AI Bass".into(),
        |_| 1,
    );
    assert_eq!(session.scene_capacity(), 8);
    assert_eq!(session.active_scene(), Some(6));
    assert_eq!(p_auto.preferred_tab_part, Some(3));
    assert_eq!(
        p_auto.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_2".into(),
            local_scene: Some(2),
        })
    );
    assert_eq!(
        p_auto.prefs_patch,
        Some(PrefsPatch {
            last_song: "pneuma".into(),
            last_preset_uuid: String::new(),
            last_preset_set_id: auto_set.id.clone(),
            last_preset_bass_uuid: "u_bass_1".into(),
            last_preset_guitar_uuid: String::new(),
            auto_switch: true,
        })
    );

    // Create a manual Preset Set with a custom timeline override.
    let manual_rec = fx
        .catalog
        .create_manual_preset_set(
            "pneuma",
            "Custom Bass Rig",
            "bass",
            &["u_bass_1".into(), "u_bass_2".into()],
            &fx.presets,
        )
        .expect("create manual set");
    let manual_set = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|s| s.id == manual_rec.id)
        .unwrap();
    let custom_markers = vec![
        Marker {
            time: 0.0,
            scene: 5,
            label: "Scene 5".into(),
        },
        Marker {
            time: 10.0,
            scene: 7,
            label: "Scene 7".into(),
        },
    ];
    fx.catalog
        .save_preset_set_timeline("pneuma", &manual_set, &custom_markers)
        .expect("save override");
    let refreshed_manual = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|s| s.id == manual_rec.id)
        .unwrap();

    let _ = session.on_playhead_tick(&fx.catalog, 12.0, false, false);
    let p_manual = activate_set(
        &mut session,
        &fx,
        "pneuma",
        refreshed_manual,
        "AI Bass".into(),
        |_| 1,
    );
    assert_eq!(session.markers(), custom_markers.as_slice());
    assert_eq!(session.active_scene(), Some(7));
    assert_eq!(
        p_manual.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_2".into(),
            local_scene: Some(3),
        })
    );
    assert!(session.edit_set_actions_visibility().0);
    assert!(session.edit_set_actions_visibility().1);
    assert!(session.edit_set_actions_visibility().2);
}

#[test]
fn startup_restore_matches_interactive_selection_and_falls_back_gracefully() {
    let fx = TempFixture::new("startup_restore");

    // 1. Restore Preset Set
    let auto_set = fx.catalog.song_preset_sets("pneuma", &fx.presets)[0].clone();
    let prefs_set = UserPrefs {
        auto_switch: true,
        last_song: "pneuma".into(),
        last_preset_set_id: auto_set.id.clone(),
        ..UserPrefs::default()
    };
    let mut s_restore = SetupSession::new(false);
    let p_restore = s_restore.restore_from_prefs(&fx.catalog, &fx.presets, &prefs_set, |_| 1);

    let mut s_interactive = SetupSession::new(true);
    let p_interactive = activate_set(
        &mut s_interactive,
        &fx,
        "pneuma",
        auto_set,
        "AI Bass".into(),
        |_| 1,
    );

    assert_eq!(s_restore.active_setup(), s_interactive.active_setup());
    assert_eq!(s_restore.markers(), s_interactive.markers());
    assert_eq!(s_restore.active_scene(), s_interactive.active_scene());
    assert_eq!(
        p_restore.preferred_tab_part,
        p_interactive.preferred_tab_part
    );
    assert_eq!(p_restore.midi_switch, p_interactive.midi_switch);
    assert_eq!(p_restore.will_auto_switch, p_interactive.will_auto_switch);
    assert_eq!(p_restore.prefs_patch, None);

    // 2. Missing saved Preset Set falls back to NoPreset on the Song without crashing.
    let prefs_missing_set = UserPrefs {
        auto_switch: true,
        last_song: "pneuma".into(),
        last_preset_set_id: "manual:deleted-set".into(),
        ..UserPrefs::default()
    };
    let mut s_missing = SetupSession::new(false);
    let p_missing =
        s_missing.restore_from_prefs(&fx.catalog, &fx.presets, &prefs_missing_set, |_| 1);
    assert_eq!(*s_missing.active_setup(), ActiveSetup::NoPreset);
    assert_eq!(s_missing.song().unwrap().slug, "pneuma");
    assert_eq!(p_missing.midi_switch, None);

    // 3. Legacy standalone preset tab part fallback when restoring standalone preset.
    let prefs_missing_song = UserPrefs {
        auto_switch: false,
        last_song: "does-not-exist".into(),
        last_preset_uuid: "u_schism_bass".into(),
        ..UserPrefs::default()
    };
    let mut s_fallback_song = SetupSession::new(false);
    let _ =
        s_fallback_song.restore_from_prefs(&fx.catalog, &fx.presets, &prefs_missing_song, |_| 1);
    assert!(s_fallback_song.song().is_some());
}

#[test]
fn reconcile_after_edit_reorder_delete_and_unlink() {
    let mut fx = TempFixture::new("reconcile");
    let mut session = SetupSession::new(true);

    // Create and activate a manual Preset Set.
    let manual_rec = fx
        .catalog
        .create_manual_preset_set(
            "pneuma",
            "Main Rig",
            "bass",
            &["u_bass_1".into(), "u_bass_2".into()],
            &fx.presets,
        )
        .unwrap();
    let manual = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|s| s.id == manual_rec.id)
        .unwrap();
    let _ = activate_set(
        &mut session,
        &fx,
        "pneuma",
        manual.clone(),
        "AI Bass".into(),
        |_| 1,
    );

    // Reorder members -> reconcile must flag rebuild_scene_semaphore.
    fx.catalog
        .update_manual_preset_set(
            "pneuma",
            &manual.id,
            "Main Rig Reordered",
            "bass",
            &["u_bass_2".into(), "u_bass_1".into()],
            &fx.presets,
        )
        .unwrap();
    let p_reorder = session.reconcile_after_catalog_change(&fx.catalog, &fx.presets);
    assert!(p_reorder.rebuild_scene_semaphore);
    match session.active_setup() {
        ActiveSetup::PresetSet { set, .. } => {
            assert_eq!(set.member_uuids, vec!["u_bass_2", "u_bass_1"]);
            assert_eq!(set.label, "Main Rig Reordered");
        }
        other => panic!("expected PresetSet, got {other:?}"),
    }

    // Delete active Preset Set -> reconcile falls back cleanly to NoPreset.
    fx.catalog
        .delete_manual_preset_set("pneuma", &manual.id)
        .unwrap();
    let p_del = session.reconcile_after_catalog_change(&fx.catalog, &fx.presets);
    assert_eq!(*session.active_setup(), ActiveSetup::NoPreset);
    assert_eq!(session.active_scene(), None);
    assert!(p_del.rebuild_scene_semaphore);
    assert_eq!(p_del.prefs_patch.as_ref().unwrap().last_preset_set_id, "");

    // Activate standalone Preset and unlink it -> reconcile clears linked_song_slug.
    let gtr = fx.presets[2].clone();
    let _ = activate_preset(&mut session, &fx, "pneuma", gtr, |_| 1);
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::StandalonePreset {
            linked_song_slug: Some(_),
            ..
        }
    ));
    fx.catalog
        .unlink_preset_from_song("u_gtr_1", "pneuma")
        .unwrap();
    let _ = session.reconcile_after_catalog_change(&fx.catalog, &fx.presets);
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::StandalonePreset {
            linked_song_slug: None,
            ..
        }
    ));
}

#[test]
fn timeline_inst_toggle_edit_reset_and_promote_sync_markers_and_reset_auto_last_key() {
    let mut fx = TempFixture::new("timeline_ops");
    let mut session = SetupSession::new(true);

    let manual_rec = fx
        .catalog
        .create_manual_preset_set(
            "pneuma",
            "Bass Rig",
            "bass",
            &["u_bass_1".into(), "u_bass_2".into()],
            &fx.presets,
        )
        .unwrap();
    let manual = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|s| s.id == manual_rec.id)
        .unwrap();
    let _ = activate_set(&mut session, &fx, "pneuma", manual, "AI Bass".into(), |_| 1);
    assert!(session.auto_last_key().is_some());

    // Toggle to Guitar (no markers -> wait, Pneuma guitar has 2 markers; Schism guitar is empty).
    let _ = session.set_timeline_inst(&fx.catalog, "guitar");
    assert_eq!(session.timeline_inst(), "guitar");
    assert_eq!(session.markers().len(), 2);

    // Toggle back to Bass.
    let _ = session.set_timeline_inst(&fx.catalog, "bass");
    assert_eq!(session.timeline_inst(), "bass");

    // Edit markers on active Preset Set -> creates override.
    let edited = vec![
        Marker {
            time: 0.0,
            scene: 2,
            label: "Scene 2".into(),
        },
        Marker {
            time: 15.0,
            scene: 5,
            label: "Scene 5".into(),
        },
    ];
    let p_edit = session.edit_markers(&mut fx.catalog, edited.clone());
    assert_eq!(session.markers(), edited.as_slice());
    assert!(p_edit.edit_error.is_none());
    assert!(session.edit_set_actions_visibility().2);

    // Reset back to Song default.
    let p_reset = session.reset_active_set_timeline(&mut fx.catalog);
    assert_eq!(session.markers().len(), 3);
    assert!(p_reset.edit_error.is_none());
    assert!(!session.edit_set_actions_visibility().1);

    // Edit again and promote to Song default.
    let promoted_markers = vec![
        Marker {
            time: 0.0,
            scene: 1,
            label: "Scene 1".into(),
        },
        Marker {
            time: 10.0,
            scene: 4,
            label: "Scene 4".into(),
        },
    ];
    let _ = session.edit_markers(&mut fx.catalog, promoted_markers.clone());
    let p_promote = session.promote_active_set_timeline(&mut fx.catalog);
    assert!(p_promote.edit_error.is_none());
    assert_eq!(session.markers(), promoted_markers.as_slice());
    assert_eq!(
        fx.catalog.song_timelines("pneuma").unwrap().get("bass"),
        promoted_markers.as_slice()
    );
    assert!(!session.edit_set_actions_visibility().2);
}

#[test]
fn manual_scene_footswitch_and_bias_watcher_preserve_preset_set() {
    let fx = TempFixture::new("scene_switches");
    let mut session = SetupSession::new(true);

    let auto_set = fx.catalog.song_preset_sets("pneuma", &fx.presets)[0].clone();
    let _ = activate_set(
        &mut session,
        &fx,
        "pneuma",
        auto_set.clone(),
        "AI Bass".into(),
        |_| 1,
    );
    assert_eq!(session.active_tab_part_key(), Some(auto_set.id.as_str()));

    // BIAS FX 2 comes up.
    let _ = session.on_bias_state_changed(true, |_| 1);
    assert!(session.bias_running());

    // Manual switch to scene 7 (member 2, local 3) preserves Preset Set identity & preferred Part key.
    let p_man = session.select_scene_manual(7);
    assert_eq!(session.active_scene(), Some(7));
    assert_eq!(
        p_man.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_2".into(),
            local_scene: Some(3),
        })
    );
    assert_eq!(session.active_tab_part_key(), Some(auto_set.id.as_str()));

    // Physical footswitch is ignored while a Preset Set is active (ADR 0005).
    let p_fs_ignored = session.on_footswitch_scene(2);
    assert!(!p_fs_ignored.refresh_scene_buttons);
    assert_eq!(p_fs_ignored.midi_switch, None);
    assert_eq!(session.active_scene(), Some(7));

    // BIAS stops -> clears active_scene.
    let _ = session.on_bias_state_changed(false, |_| 1);
    assert_eq!(session.active_scene(), None);
    let p_fs_stopped = session.on_footswitch_scene(2);
    assert!(!p_fs_stopped.refresh_scene_buttons);

    // On a standalone Preset while BIAS is running, footswitch updates active_scene.
    let gtr = fx.presets[2].clone();
    let _ = activate_preset(&mut session, &fx, "pneuma", gtr, |_| 1);
    let _ = session.on_bias_state_changed(true, |_| 1);
    let p_fs = session.on_footswitch_scene(3);
    assert!(p_fs.refresh_scene_buttons);
    assert_eq!(session.active_scene(), Some(3));
}

#[test]
fn playhead_seek_and_auto_switch_off_derive_flags_post_transition() {
    let fx = TempFixture::new("playhead_auto");
    let mut session = SetupSession::new(false);

    let schism_bass = fx.presets[3].clone();
    let p_off = activate_preset(&mut session, &fx, "schism", schism_bass, |_| 1);
    assert!(!p_off.will_auto_switch);

    // Turn Auto-Switch on -> post-transition will_auto_switch becomes true.
    let p_on = session.set_auto_switch(true);
    assert!(p_on.will_auto_switch);
    assert!(p_on.prefs_patch.unwrap().auto_switch);

    // Paused playhead tick without force does not dispatch MIDI.
    let p_paused = session.on_playhead_tick(&fx.catalog, 25.0, false, false);
    assert_eq!(p_paused.midi_switch, None);

    // Playing tick at 25.0s crosses into scene 2 and dispatches MIDI.
    let p_play = session.on_playhead_tick(&fx.catalog, 25.0, true, false);
    assert_eq!(
        p_play.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_schism_bass".into(),
            local_scene: Some(2),
        })
    );

    // Same span deduplicates.
    assert_eq!(
        session
            .on_playhead_tick(&fx.catalog, 26.0, true, false)
            .midi_switch,
        None
    );

    // Force seek re-dispatches even on same key.
    assert_eq!(
        session
            .on_playhead_tick(&fx.catalog, 26.0, true, true)
            .midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_schism_bass".into(),
            local_scene: Some(2),
        })
    );

    // Empty Guitar timeline on Schism -> post-transition will_auto_switch becomes false.
    let p_empty = session.set_timeline_inst(&fx.catalog, "guitar");
    assert!(!p_empty.will_auto_switch);
    assert!(!p_empty.auto_btn_sensitive);
}

#[test]
fn recording_seed_input_uses_active_setup_resolved_markers() {
    let mut fx = TempFixture::new("rec_seed");
    let mut session = SetupSession::new(true);

    let manual_rec = fx
        .catalog
        .create_manual_preset_set(
            "pneuma",
            "Rec Rig",
            "bass",
            &["u_bass_1".into(), "u_bass_2".into()],
            &fx.presets,
        )
        .unwrap();
    let manual = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|s| s.id == manual_rec.id)
        .unwrap();
    let override_markers = vec![
        Marker {
            time: 0.0,
            scene: 1,
            label: "Scene 1".into(),
        },
        Marker {
            time: 8.0,
            scene: 6,
            label: "Scene 6".into(),
        },
    ];
    fx.catalog
        .save_preset_set_timeline("pneuma", &manual, &override_markers)
        .unwrap();
    let refreshed = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|s| s.id == manual.id)
        .unwrap();

    let _ = activate_set(
        &mut session,
        &fx,
        "pneuma",
        refreshed,
        "AI Bass".into(),
        |_| 1,
    );

    let seed = session
        .build_recording_seed_input(&TabTimingMap::default(), Some((0.0, 20.0)), Some(8), None)
        .expect("seed input");
    assert_eq!(seed.slug, "pneuma");
    assert_eq!(seed.duration_s, 700.0);
    assert_eq!(seed.markers, override_markers);
    assert_eq!(seed.loop_range, Some((0.0, 20.0)));
    assert_eq!(seed.max_scenes, Some(8));

    // Verify Timelines import isn't flagged unused.
    let _ = Timelines::default();
}

#[test]
fn playhead_tick_and_bias_state_feed_standalone_preset_selection_and_deduplicate_midi() {
    let fx = TempFixture::new("playhead_bias_standalone");
    let mut session = SetupSession::new(true);
    let p_none = activate_none(&mut session, &fx, "pneuma");
    assert!(p_none.clear_tab_part_to_default);
    assert_eq!(p_none.midi_switch, None);

    let _ = session.on_playhead_tick(&fx.catalog, 35.0, true, false);
    let _ = session.on_bias_state_changed(true, |_| 4);
    assert_eq!(session.playhead_pos(), 35.0);
    assert!(session.playing());
    assert!(session.bias_running());

    let preset = fx.presets[0].clone(); // u_bass_1 (preferred_tab_part = 2 in TempFixture)
    let plan = activate_preset(&mut session, &fx, "pneuma", preset, |_| 4);

    // Single deduplicated MIDI switch targeting the Auto-Switch Scene at 35.0s.
    assert_eq!(
        plan.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_1".into(),
            local_scene: Some(3),
        })
    );
    assert_eq!(plan.preferred_tab_part, Some(2));
    assert!(!plan.clear_tab_part_to_default);
    assert_eq!(session.active_scene(), Some(3));
    assert_eq!(session.active_member_count(), 1);
    assert_eq!(
        session.prefs_identity(),
        ("pneuma".into(), "u_bass_1".into(), String::new())
    );
    assert!(plan.prefs_patch.is_some());
}

#[test]
fn return_from_lick_mode_reloads_same_song_and_restores_standalone_preset_only_if_diverged() {
    let fx = TempFixture::new("return_lick_standalone");
    let mut session = SetupSession::new(true);
    let _ = session.on_bias_state_changed(true, |_| 1);
    let preset = fx.presets[0].clone(); // u_bass_1
    let _ = activate_preset(&mut session, &fx, "pneuma", preset, |_| 1);

    // Diverged = false: reloads same Song audio/UI, skips redundant MIDI.
    let plan_same = session.return_from_lick_mode(
        &fx.catalog,
        &fx.presets,
        LickExitRequest {
            song_slug: "pneuma",
            preset_uuid: Some("u_bass_1"),
            preset_set_id: None,
            playhead_s: 35.0,
            bias_preset_diverged: false,
        },
        |_| 1,
    );
    assert!(plan_same.reload_song_audio_ui);
    assert_eq!(
        plan_same.song_loaded.as_ref().map(|s| s.slug.as_str()),
        Some("pneuma")
    );
    assert_eq!(plan_same.midi_switch, None);
    assert_eq!(session.playhead_pos(), 35.0);
    assert!(!session.playing());

    // Diverged = true: reloads same Song and sends MIDI targeting Auto-Switch Scene at 35.0s.
    let plan_div = session.return_from_lick_mode(
        &fx.catalog,
        &fx.presets,
        LickExitRequest {
            song_slug: "pneuma",
            preset_uuid: Some("u_bass_1"),
            preset_set_id: None,
            playhead_s: 35.0,
            bias_preset_diverged: true,
        },
        |_| 1,
    );
    assert!(plan_div.reload_song_audio_ui);
    assert_eq!(
        plan_div.song_loaded.as_ref().map(|s| s.slug.as_str()),
        Some("pneuma")
    );
    assert_eq!(
        plan_div.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_1".into(),
            local_scene: Some(3),
        })
    );
    assert_eq!(session.active_scene(), Some(3));
}

#[test]
fn return_from_lick_mode_restores_preset_set_scene_when_diverged_and_skips_when_not() {
    let mut fx = TempFixture::new("return_lick_pset");
    let pset_rec = fx
        .catalog
        .create_manual_preset_set(
            "pneuma",
            "Live Set",
            "bass",
            &["u_bass_1".into(), "u_bass_2".into()],
            &fx.presets,
        )
        .expect("create preset set");
    let pset = fx
        .catalog
        .list_playable_songs(&fx.presets)
        .into_iter()
        .find(|s| s.slug == "pneuma")
        .and_then(|s| s.preset_sets.into_iter().find(|p| p.id == pset_rec.id))
        .expect("playable preset set");

    let mut session = SetupSession::new(false);
    let _ = session.on_bias_state_changed(true, |_| 1);
    let _ = activate_set(
        &mut session,
        &fx,
        "pneuma",
        pset.clone(),
        "AI Bass".into(),
        |_| 1,
    );
    // Manually select Scene 6 (member 2, local scene 2).
    let _ = session.select_scene_manual(6);
    assert_eq!(session.active_scene(), Some(6));

    // Diverged = false: skips MIDI and keeps Scene 6.
    let plan_same = session.return_from_lick_mode(
        &fx.catalog,
        &fx.presets,
        LickExitRequest {
            song_slug: "pneuma",
            preset_uuid: None,
            preset_set_id: Some(&pset.id),
            playhead_s: 12.0,
            bias_preset_diverged: false,
        },
        |_| 1,
    );
    assert!(plan_same.reload_song_audio_ui);
    assert_eq!(plan_same.midi_switch, None);
    assert_eq!(session.active_scene(), Some(6));

    // Diverged = true: restores member 2 local scene 2 (Scene 6).
    let plan_div = session.return_from_lick_mode(
        &fx.catalog,
        &fx.presets,
        LickExitRequest {
            song_slug: "pneuma",
            preset_uuid: None,
            preset_set_id: Some(&pset.id),
            playhead_s: 12.0,
            bias_preset_diverged: true,
        },
        |_| 1,
    );
    assert!(plan_div.reload_song_audio_ui);
    assert_eq!(
        plan_div.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_2".into(),
            local_scene: Some(2),
        })
    );
    assert_eq!(session.active_scene(), Some(6));
}

#[test]
fn activate_resolves_preset_set_linked_preset_and_single_transition_across_entrypoints() {
    let mut fx = TempFixture::new("activate_unified");
    let pset_rec = fx
        .catalog
        .create_manual_preset_set(
            "pneuma",
            "Live Set",
            "bass",
            &["u_bass_1".into(), "u_bass_2".into()],
            &fx.presets,
        )
        .expect("create preset set");
    let pset = fx
        .catalog
        .list_playable_songs(&fx.presets)
        .into_iter()
        .find(|s| s.slug == "pneuma")
        .and_then(|s| s.preset_sets.into_iter().find(|p| p.id == pset_rec.id))
        .expect("playable preset set");

    // Link u_gtr_1 to schism so schism has a linked standalone preset (no Preset Set).
    fx.catalog
        .link_preset_to_song("u_gtr_1", "schism")
        .expect("link preset to schism");

    // Add a third song with no Preset Set and no linked preset.
    let bare_dir = fx.dir.join("songs").join("bare");
    fs::create_dir_all(&bare_dir).unwrap();
    fs::write(bare_dir.join("full.mp3"), b"mp3").unwrap();
    let songs_file = fx.dir.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    json["songs"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "slug": "bare",
            "title": "Bare",
            "duration": 120.0,
            "tracks": { "full": "bare/full.mp3" },
            "timelines": { "bass": [], "guitar": [] }
        }));
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    fx.catalog = SongCatalog::new(songs_file, fx.dir.join("songs"));

    let mut session = SetupSession::new(false);

    // 1. Default activation on pneuma (Playlist/Repertoire/Catalog row) resolves its PresetSet.
    let p_pneuma = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(p_pneuma.reload_song_audio_ui);
    assert_eq!(
        p_pneuma.song_loaded.as_ref().map(|s| s.slug.as_str()),
        Some("pneuma")
    );
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::PresetSet { set, .. } if set.id == pset.id
    ));
    assert_eq!(
        p_pneuma
            .prefs_patch
            .as_ref()
            .map(|p| p.last_preset_set_id.as_str()),
        Some(pset.id.as_str())
    );

    // 2. skip_if_same_song avoids redundant rebuild & MIDI send on already-active Song.
    let p_skip = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            skip_if_same_song: true,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(!p_skip.reload_song_audio_ui);
    assert!(p_skip.song_loaded.is_none());
    assert!(p_skip.midi_switch.is_none());
    assert!(!p_skip.refresh_player_widgets);

    // 3. Playlist auto-advance / default activation to schism resolves its linked bass Preset.
    let p_schism = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "schism",
            target: ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(p_schism.reload_song_audio_ui);
    assert_eq!(
        p_schism.song_loaded.as_ref().map(|s| s.slug.as_str()),
        Some("schism")
    );
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::StandalonePreset { uuid, .. } if uuid == "u_schism_bass"
    ));

    // 3b. When a shared standalone Preset is active and linked to target Song,
    // prefer_current_if_linked preserves it across the Song switch.
    let gtr = fx.presets[2].clone();
    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::StandalonePreset(gtr),
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "schism",
            target: ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::StandalonePreset { uuid, .. } if uuid == "u_gtr_1"
    ));

    // 4. Selecting a Preset Set under an unloaded Song executes ONE transition (no prior song load).
    let p_direct_set = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::PresetSet {
                set: pset.clone(),
                member0_bank: "AI Bass".into(),
            },
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(p_direct_set.reload_song_audio_ui);
    assert_eq!(
        p_direct_set.song_loaded.as_ref().map(|s| s.slug.as_str()),
        Some("pneuma")
    );
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::PresetSet { set, .. } if set.id == pset.id
    ));
    assert_eq!(
        p_direct_set.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_1".into(),
            local_scene: None,
        })
    );

    // 5. Bare song resolves cleanly to NoPreset.
    let p_bare = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "bare",
            target: ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(p_bare.reload_song_audio_ui);
    assert_eq!(session.active_setup(), &ActiveSetup::NoPreset);
    assert_eq!(p_bare.midi_switch, None);

    // 6. PresetSetById and StandalonePresetByUuid resolve correctly and fall back to NoPreset when missing.
    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::PresetSetById(pset.id.clone()),
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::PresetSet { set, .. } if set.id == pset.id
    ));

    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "schism",
            target: ActivationTarget::StandalonePresetByUuid("u_gtr_1".into()),
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(matches!(
        session.active_setup(),
        ActiveSetup::StandalonePreset { uuid, .. } if uuid == "u_gtr_1"
    ));

    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "schism",
            target: ActivationTarget::PresetSetById("missing-set".into()),
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert_eq!(session.active_setup(), &ActiveSetup::NoPreset);
}

#[test]
fn lick_mode_entry_tracking_and_return_flow_through_setup_session() {
    let fx = TempFixture::new("lick_mode_owned");
    let mut session = SetupSession::new(false);
    let _ = session.on_bias_state_changed(true, |_| 1);
    let bass = fx.presets[0].clone();
    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::StandalonePreset(bass),
            skip_if_same_song: false,
            persist_prefs: true,
        },
        |_| 1,
    );
    let _ = session.select_scene_manual(2);

    // Entering an unlinked Lick captures return context and emits no MIDI switch.
    let t1 = session.enter_lick_mode(&fx.presets, 42.5, None);
    assert_eq!(t1, None);
    assert!(session.in_lick_mode());
    assert!(!session.lick_preset_diverged());
    let ctx = session
        .lick_return_context()
        .expect("captured return context");
    assert_eq!(ctx.song_slug, "pneuma");
    assert_eq!(ctx.playhead_s, 42.5);
    assert_eq!(ctx.preset_uuid.as_deref(), Some("u_bass_1"));
    assert_eq!(ctx.preset_set_id, None);

    // Switching to a Lick linked to u_gtr_1 emits a single Scene 1 switch and marks diverged.
    let t2 = session.enter_lick_mode(&fx.presets, 10.0, Some("u_gtr_1"));
    assert_eq!(
        t2,
        Some(SwitchTarget {
            preset_uuid: "u_gtr_1".into(),
            local_scene: Some(1),
        })
    );
    assert!(session.lick_preset_diverged());
    // Original Song return context is preserved across Lick -> Lick switches.
    assert_eq!(
        session.lick_return_context().map(|c| c.playhead_s),
        Some(42.5)
    );

    // Switching to another unlinked Lick preserves diverged state and emits no MIDI switch.
    let t3 = session.enter_lick_mode(&fx.presets, 3.0, None);
    assert_eq!(t3, None);
    assert!(session.lick_preset_diverged());

    // Exiting Lick Mode clears state, reloads return Song, and restores Scene 2 via MIDI.
    let (ret_ctx, plan) = session.exit_lick_mode(&fx.catalog, &fx.presets, |_| 1);
    assert_eq!(ret_ctx.map(|c| c.song_slug), Some("pneuma".to_string()));
    assert!(!session.in_lick_mode());
    assert!(session.lick_return_context().is_none());
    assert!(!session.lick_preset_diverged());
    assert!(plan.reload_song_audio_ui);
    assert_eq!(
        plan.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_1".into(),
            local_scene: Some(2),
        })
    );
    assert_eq!(session.active_scene(), Some(2));

    // Activating the same Song while in Lick Mode clears Lick Mode and forces audio reload
    // even when skip_if_same_song is true.
    let _ = session.enter_lick_mode(&fx.presets, 15.0, None);
    assert!(session.in_lick_mode());
    let p_reenter = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            skip_if_same_song: true,
            persist_prefs: true,
        },
        |_| 1,
    );
    assert!(!session.in_lick_mode());
    assert!(p_reenter.reload_song_audio_ui);
    assert_eq!(
        p_reenter.song_loaded.as_ref().map(|s| s.slug.as_str()),
        Some("pneuma")
    );
}

#[test]
fn switch_for_detected_instrument_uses_linked_preset_or_fallback() {
    let fx = TempFixture::new("inst-detect-switch");
    let mut session = SetupSession::new(false);
    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "pneuma",
            target: ActivationTarget::StandalonePresetByUuid("u_bass_1".into()),
            skip_if_same_song: false,
            persist_prefs: false,
        },
        |_| 1,
    );
    assert_eq!(session.active_setup().instrument(), Some("bass"));

    // Linked guitar preset on same Song switches directly and updates fallback.
    let p_gtr = session.switch_for_detected_instrument(&fx.catalog, &fx.presets, "guitar", |_| 1);
    assert_eq!(session.active_setup().instrument(), Some("guitar"));
    assert_eq!(session.last_preset_guitar_uuid(), "u_gtr_1");
    assert_eq!(
        p_gtr.midi_switch.as_ref().map(|t| t.preset_uuid.as_str()),
        Some("u_gtr_1")
    );

    // Song `schism` has a linked bass preset (`u_schism_bass`) -> picks it.
    // Switching to `guitar` (no linked guitar preset on `schism`) falls back to
    // SetupSession's persisted `last_preset_guitar_uuid` without mutating songs.json.
    let mut session2 = SetupSession::new(false);
    session2.set_last_preset_fallbacks("u_bass_1", "u_gtr_1");
    let _ = session2.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "schism",
            target: ActivationTarget::NoPreset,
            skip_if_same_song: false,
            persist_prefs: false,
        },
        |_| 1,
    );
    let p_linked = session2.switch_for_detected_instrument(&fx.catalog, &fx.presets, "bass", |_| 1);
    assert_eq!(
        p_linked
            .midi_switch
            .as_ref()
            .map(|t| t.preset_uuid.as_str()),
        Some("u_schism_bass")
    );
    assert_eq!(session2.last_preset_bass_uuid(), "u_schism_bass");
    assert!(matches!(
        session2.active_setup(),
        ActiveSetup::StandalonePreset {
            linked_song_slug: Some(slug),
            ..
        } if slug == "schism"
    ));

    let p_fb = session2.switch_for_detected_instrument(&fx.catalog, &fx.presets, "guitar", |_| 1);
    assert_eq!(
        p_fb.midi_switch.as_ref().map(|t| t.preset_uuid.as_str()),
        Some("u_gtr_1")
    );
    assert!(matches!(
        session2.active_setup(),
        ActiveSetup::StandalonePreset {
            linked_song_slug: None,
            ..
        }
    ));
}

#[test]
fn refresh_active_song_loops_and_tabs_reflect_catalog_edits() {
    let mut fx = TempFixture::new("refresh_loops_tabs");
    let mut session = SetupSession::new(false);
    let _ = activate_none(&mut session, &fx, "pneuma");
    assert!(session.song().unwrap().loops.is_empty());

    let new_loop = crate::song_catalog::SavedLoop {
        id: "l1".into(),
        label: "Intro Riff".into(),
        start_s: 0.0,
        end_s: 12.0,
        start_coord: None,
        end_coord: None,
        mastery: crate::song_catalog::MasteryState::NotStarted,
        best_clean_speed_pct: None,
        practice_time_s: 0,
        last_practiced_at: None,
    };
    let _ = fx.catalog.add_song_loop("pneuma", new_loop).unwrap();
    assert!(session.refresh_active_song_loops(&fx.catalog));
    assert_eq!(session.song().unwrap().loops.len(), 1);
    assert_eq!(session.song().unwrap().loops[0].label, "Intro Riff");

    let _ = fx.catalog.update_tabs_offset("pneuma", 1.25).unwrap();
    assert!(session.refresh_active_song_tabs(&fx.catalog));
    assert!((session.song().unwrap().tabs.offset - 1.25).abs() < 1e-6);
}

const BIAS_RUNNING: bool = true;
const BIAS_STOPPED: bool = false;
const AUTO_ON: bool = true;
const AUTO_OFF: bool = false;
// (drawer open, persisted Plain Dry DI preference)
const OPEN_DRY: (bool, bool) = (true, true);
const OPEN_WET: (bool, bool) = (true, false);
const CLOSED_DRY: (bool, bool) = (false, true);
const CLOSED_WET: (bool, bool) = (false, false);

fn configure_recording(session: &mut SetupSession, fx: &TempFixture, open: bool, dry: bool) {
    if open {
        session.open_rec_drawer(dry, || dry_library(fx));
    } else {
        session.set_rec_dry_monitor(dry, None, || panic!("drawer closed"));
    }
}

#[test]
fn manual_scene_selection_updates_the_semaphore_even_when_midi_is_suppressed() {
    let fx = recording_fixture("manual_scene_midi");
    for ((open, dry), auto, expected) in [
        (OPEN_DRY, AUTO_ON, None),
        (OPEN_DRY, AUTO_OFF, None),
        (OPEN_WET, AUTO_ON, Some("u_schism_bass")),
        (OPEN_WET, AUTO_OFF, Some("u_schism_bass")),
        (CLOSED_DRY, AUTO_ON, Some("u_schism_bass")),
        (CLOSED_WET, AUTO_OFF, Some("u_schism_bass")),
    ] {
        let mut session = SetupSession::new(auto);
        session.on_bias_state_changed(true, |_| 1);
        activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
        configure_recording(&mut session, &fx, open, dry);
        let plan = session.select_scene_manual(3);
        assert_eq!(session.active_scene(), Some(3));
        assert!(plan.refresh_scene_buttons);
        assert_eq!(
            plan.midi_switch,
            expected.map(|uuid| SwitchTarget {
                preset_uuid: uuid.into(),
                local_scene: Some(3),
            }),
            "drawer={open}, dry={dry}, auto={auto}"
        );
    }
}

#[test]
fn playhead_and_manual_scene_selection_respect_suppression_across_preset_set_members() {
    let fx = recording_fixture("preset_set_scene_midi");
    let set = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|set| set.origin == PresetSetOrigin::AutoGrouped)
        .unwrap();
    let target = |local_scene| {
        Some(SwitchTarget {
            preset_uuid: "u_bass_2".into(),
            local_scene: Some(local_scene),
        })
    };
    for (running, (open, dry), auto, manual, tick, scene) in [
        (BIAS_RUNNING, OPEN_DRY, AUTO_ON, None, None, 6),
        (BIAS_STOPPED, OPEN_DRY, AUTO_ON, None, None, 6),
        (BIAS_RUNNING, OPEN_DRY, AUTO_OFF, None, None, 7),
        (BIAS_RUNNING, OPEN_WET, AUTO_ON, target(3), target(2), 6),
        (BIAS_RUNNING, CLOSED_DRY, AUTO_ON, target(3), target(2), 6),
        (BIAS_RUNNING, CLOSED_WET, AUTO_OFF, target(3), None, 7),
    ] {
        let mut session = SetupSession::new(auto);
        session.on_bias_state_changed(running, |_| 1);
        activate_set(
            &mut session,
            &fx,
            "pneuma",
            set.clone(),
            "AI Bass".into(),
            |_| 1,
        );
        configure_recording(&mut session, &fx, open, dry);
        let plan = session.select_scene_manual(7);
        assert_eq!(session.active_scene(), Some(7));
        assert!(plan.refresh_scene_buttons);
        assert_eq!(plan.midi_switch, manual);

        let plan = session.on_playhead_tick(&fx.catalog, 65.0, true, false);
        assert_eq!(session.active_scene(), Some(scene));
        assert_eq!(plan.refresh_scene_buttons, auto);
        assert_eq!(
            plan.midi_switch, tick,
            "drawer={open}, dry={dry}, auto={auto}"
        );

        let repeat = session.on_playhead_tick(&fx.catalog, 66.0, true, false);
        assert!(!repeat.refresh_scene_buttons);
        assert_eq!(repeat.midi_switch, None);
    }
}

#[test]
fn recording_loop_follows_its_target_only_with_auto_switching() {
    let fx = recording_fixture("recording_loop_follow");
    let set = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|set| set.origin == PresetSetOrigin::AutoGrouped)
        .unwrap();
    for (running, (open, dry), auto, highlighted, midi) in [
        (BIAS_RUNNING, OPEN_DRY, AUTO_ON, 7, None),
        (BIAS_STOPPED, OPEN_DRY, AUTO_ON, 7, None),
        (BIAS_RUNNING, OPEN_DRY, AUTO_OFF, 2, None),
        (BIAS_RUNNING, OPEN_WET, AUTO_OFF, 2, None),
        (BIAS_RUNNING, OPEN_WET, AUTO_ON, 7, Some("u_bass_2")),
        (BIAS_RUNNING, CLOSED_DRY, AUTO_ON, 7, Some("u_bass_2")),
    ] {
        let mut session = SetupSession::new(auto);
        session.on_bias_state_changed(running, |_| 1);
        activate_set(
            &mut session,
            &fx,
            "pneuma",
            set.clone(),
            "AI Bass".into(),
            |_| 1,
        );
        session.select_scene_manual(2);
        configure_recording(&mut session, &fx, open, dry);
        let plan = session.follow_recording_loop(7);
        assert_eq!(session.active_scene(), Some(highlighted));
        assert_eq!(plan.refresh_scene_buttons, auto);
        assert_eq!(
            plan.midi_switch,
            midi.map(|uuid| SwitchTarget {
                preset_uuid: uuid.into(),
                local_scene: Some(3),
            })
        );
    }
}

#[test]
fn no_preset_still_highlights_manual_and_timeline_scenes_without_midi() {
    let fx = TempFixture::new("no_preset_scene_midi");
    let mut session = SetupSession::new(true);
    session.on_bias_state_changed(true, |_| 1);
    activate_none(&mut session, &fx, "schism");

    let manual = session.select_scene_manual(4);
    assert_eq!(session.active_scene(), Some(4));
    assert!(manual.refresh_scene_buttons);
    assert_eq!(manual.midi_switch, None);

    let tick = session.on_playhead_tick(&fx.catalog, 25.0, true, false);
    assert_eq!(session.active_scene(), Some(2));
    assert!(tick.refresh_scene_buttons);
    assert_eq!(tick.midi_switch, None);

    let follow = session.follow_recording_loop(3);
    assert_eq!(session.active_scene(), Some(3));
    assert!(follow.refresh_scene_buttons);
    assert_eq!(follow.midi_switch, None);
}

#[test]
fn plain_di_toggle_restores_a_valid_auto_loop_or_the_current_scene() {
    let fx = recording_fixture("plain_di_restore");
    for (auto, target, restored) in [
        (true, Some(4), 4),
        (true, Some(16), 2),
        (true, None, 2),
        (false, Some(4), 3),
    ] {
        let mut session = SetupSession::new(auto);
        activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
        session.open_rec_drawer(true, || dry_library(&fx));
        session.select_scene_manual(3);
        let tick = session.on_playhead_tick(&fx.catalog, 25.0, true, false);
        assert_eq!(tick.midi_switch, None);
        assert_eq!(
            session
                .set_rec_dry_monitor(false, target, || unreachable!())
                .midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_schism_bass".into(),
                local_scene: Some(restored),
            })
        );
        assert_eq!(session.active_scene(), Some(restored));
    }
}

#[test]
fn closing_recording_restores_the_selected_member_then_resumes_the_timeline() {
    let fx = recording_fixture("recording_close");
    let mut session = SetupSession::new(true);
    let mut set = fx
        .catalog
        .song_preset_sets("pneuma", &fx.presets)
        .into_iter()
        .find(|set| set.origin == PresetSetOrigin::AutoGrouped)
        .unwrap();
    set.member_uuids
        .extend(["u_bass_3".into(), "u_bass_4".into()]);
    activate_set(&mut session, &fx, "pneuma", set, "AI Bass".into(), |_| 1);
    let opened = session.open_rec_drawer(true, || dry_library(&fx));
    assert_eq!(
        opened.midi_switch,
        Some(SwitchTarget {
            preset_uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
            local_scene: Some(1),
        })
    );
    let tick = session.on_playhead_tick(&fx.catalog, 65.0, true, false);
    assert_eq!(tick.midi_switch, None);
    assert_eq!(session.follow_recording_loop(16).midi_switch, None);
    assert_eq!(session.active_scene(), Some(16));
    assert_eq!(
        session.close_rec_drawer().midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_4".into(),
            local_scene: Some(4),
        })
    );
    assert_eq!(session.close_rec_drawer().midi_switch, None);
    let resumed = session.on_playhead_tick(&fx.catalog, 66.0, true, false);
    assert_eq!(
        resumed.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_bass_2".into(),
            local_scene: Some(2),
        })
    );
}

#[test]
fn plain_di_suppresses_same_song_preset_changes_until_a_song_reload() {
    let fx = recording_fixture("plain_di_song_reload");
    let mut session = SetupSession::new(true);
    activate_preset(&mut session, &fx, "pneuma", fx.presets[0].clone(), |_| 1);
    session.open_rec_drawer(true, || dry_library(&fx));

    let same = activate_preset(&mut session, &fx, "pneuma", fx.presets[2].clone(), |_| 1);
    assert_eq!(session.active_scene(), Some(2));
    assert_eq!(same.midi_switch, None);
    assert_eq!(same.preset_override_instrument.as_deref(), Some("guitar"));

    let reload = activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
    assert_eq!(reload.preset_override_instrument, None);
    assert_eq!(
        reload.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_schism_bass".into(),
            local_scene: Some(1),
        })
    );
    assert!(!session.is_rec_dry_monitor_active());
    assert!(session.select_scene_manual(2).midi_switch.is_some());
}

#[test]
fn missing_plain_di_on_reopen_allows_the_selected_recording_loop_to_sound() {
    let fx = recording_fixture("plain_di_missing");
    let mut session = SetupSession::new(true);
    activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
    session.open_rec_drawer(true, || dry_library(&fx));
    let missing = session.open_rec_drawer(true, RecordingMidiLibrary::default);
    assert!(missing.plain_dry_unavailable);
    assert_eq!(missing.midi_switch, None);
    assert_eq!(
        session.follow_recording_loop(4).midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_schism_bass".into(),
            local_scene: Some(4),
        })
    );
    assert_eq!(session.close_rec_drawer().midi_switch, None);
}

#[test]
fn rec_dry_monitor_enter_exit_preserves_setup_and_handles_missing() {
    let fx = recording_fixture("rec_dry_mon");

    let mut session = SetupSession::new(true);
    let _ = session.activate(
        &fx.catalog,
        &fx.presets,
        ActivationRequest {
            song_slug: "schism",
            target: ActivationTarget::StandalonePresetByUuid("u_schism_bass".into()),
            skip_if_same_song: false,
            persist_prefs: false,
        },
        |_| 1,
    );
    let _ = session.select_scene_manual(3);
    let before_setup = session.active_setup().clone();
    let before_scene = session.active_scene();

    let unmapped = session.open_rec_drawer(true, || (fx.presets.clone(), Default::default()));
    assert!(unmapped.plain_dry_unavailable);
    assert!(unmapped.midi_switch.is_none());
    assert!(!session.is_rec_dry_monitor_active());

    let enter = session.set_rec_dry_monitor(true, None, || dry_library(&fx));
    assert_eq!(
        enter.midi_switch,
        Some(SwitchTarget {
            preset_uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
            local_scene: Some(1),
        })
    );
    assert_eq!(*session.active_setup(), before_setup);
    assert_eq!(session.active_scene(), before_scene);

    let exit = session.set_rec_dry_monitor(false, None, || unreachable!());
    assert_eq!(
        exit.midi_switch,
        Some(SwitchTarget {
            preset_uuid: "u_schism_bass".into(),
            local_scene: Some(3),
        })
    );
    assert!(!session.is_rec_dry_monitor_active());
    assert_eq!(session.close_rec_drawer().midi_switch, None);

    // NoPreset still allows an explicit Plain Dry DI switch, but no Song MIDI.
    activate_none(&mut session, &fx, "schism");
    assert!(
        session
            .open_rec_drawer(true, || dry_library(&fx))
            .midi_switch
            .is_some()
    );
    assert!(session.close_rec_drawer().midi_switch.is_none());
    assert!(!session.is_rec_dry_monitor_active());
}
