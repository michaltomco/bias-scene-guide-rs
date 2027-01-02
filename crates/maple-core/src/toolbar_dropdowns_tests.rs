use super::*;

#[test]
fn single_overlay_spec_table_is_indexed_and_reconciled() {
    assert_eq!(OverlayId::COUNT, 25);
    assert_eq!(OverlayId::ALL.len(), OverlayId::COUNT);
    for (i, &id) in OverlayId::ALL.iter().enumerate() {
        assert_eq!(id.index(), i);
    }

    // Reconciled widths (AudioMix, TabSettings, CompactOverflow, Tuner)
    assert_eq!(OverlayId::AudioMix.spec().width, 358);
    assert_eq!(OverlayId::TabSettings.spec().width, 280);
    assert_eq!(OverlayId::CompactOverflow.spec().width, 240);
    assert_eq!(OverlayId::Tuner.spec().width, 340);
    assert!(OverlayId::Tuner.spec().focus_protected);
    assert_eq!(OverlayId::Tuner.spec().scroll_bounds, Some((120, 420)));

    // Submenus declare their exact parent popovers and alignment.
    assert_eq!(OverlayId::BiasPresets.parent(), Some(OverlayId::BiasSound));
    assert_eq!(OverlayId::BiasPresets.spec().align, DropdownAlign::End);
    assert_eq!(OverlayId::BiasSinks.parent(), Some(OverlayId::BiasSound));
    assert_eq!(OverlayId::BiasSinks.spec().align, DropdownAlign::End);
    assert_eq!(OverlayId::TabParts.parent(), Some(OverlayId::TabSettings));
    assert_eq!(OverlayId::TabParts.spec().align, DropdownAlign::Start);
    assert_eq!(OverlayId::TunerPresets.parent(), Some(OverlayId::Tuner));
    assert_eq!(OverlayId::TunerPresets.spec().align, DropdownAlign::End);

    // Recall End-aligned popover clamps cleanly inside the minimum 520px card width.
    let pos_520 = compute_floating_dropdown_pos(
        460.0,
        16.0,
        28.0,
        28.0,
        OverlayId::Recall.spec().width,
        520,
        420,
        0,
        0,
        420,
        OverlayId::Recall.spec().align,
    );
    assert_eq!(pos_520.margin_start, 0);
    assert!(pos_520.margin_end >= DROPDOWN_EDGE_PAD);
    assert!(pos_520.margin_end + OverlayId::Recall.spec().width <= 520 - DROPDOWN_EDGE_PAD);
}

#[test]
fn hover_dropdowns_disabled_blocks_hover_but_allows_click() {
    let mut mgr = ToolbarDropdownManager::default();
    let disabled_ctx = DropdownContext {
        hover_dropdowns_disabled: true,
        ..Default::default()
    };

    let hover_plan = mgr.on_hover_enter_btn(OverlayId::Tuner, disabled_ctx);
    assert_eq!(hover_plan.to_open, None);
    assert!(!mgr.is_open(OverlayId::Tuner));

    let click_plan = mgr.on_click_toggle_pin(OverlayId::Tuner, disabled_ctx);
    assert_eq!(click_plan.to_open, Some(OverlayId::Tuner));
    assert!(mgr.is_open(OverlayId::Tuner));

    let close_plan = mgr.on_click_toggle_pin(OverlayId::Tuner, disabled_ctx);
    assert!(close_plan.to_close.contains(&OverlayId::Tuner));
    assert!(!mgr.is_open(OverlayId::Tuner));

    let enabled_plan = mgr.on_hover_enter_btn(OverlayId::Tuner, DropdownContext::default());
    assert_eq!(enabled_plan.to_open, Some(OverlayId::Tuner));
    assert!(mgr.is_open(OverlayId::Tuner));
}

#[test]
fn placement_geometry_and_constants_clamp_across_window_sizes() {
    assert_eq!(HOVER_CLOSE_DELAY_MS, 160);
    assert_eq!(DROPDOWN_GAP_Y, 4.0);
    assert_eq!(DROPDOWN_EDGE_PAD, 12);
    assert_eq!(DROPDOWN_BOTTOM_PAD, 16);

    let pos = compute_floating_dropdown_pos(
        750.0,
        96.0,
        26.0,
        30.0,
        310,
        860,
        600,
        62,
        84,
        460,
        OverlayId::Edit.spec().align,
    );
    assert_eq!(
        pos,
        DropdownPos {
            margin_start: 0,
            margin_end: 84,
            margin_top: 130,
            max_height: 392,
        }
    );

    let clamped_r = compute_floating_dropdown_pos(
        830.0,
        96.0,
        26.0,
        30.0,
        310,
        860,
        600,
        62,
        84,
        460,
        DropdownAlign::End,
    );
    assert_eq!(clamped_r.margin_end, 12);

    let clamped_l = compute_floating_dropdown_pos(
        4.0,
        96.0,
        26.0,
        30.0,
        220,
        860,
        600,
        0,
        84,
        320,
        OverlayId::Sound.spec().align,
    );
    assert_eq!(clamped_l.margin_start, 12);
}

#[test]
fn hover_lifecycle_and_parent_child_submenu_protection() {
    let mut mgr = ToolbarDropdownManager::default();
    let ctx = DropdownContext::default();

    // Hover enter opens unpinned, cancels stale timer, refreshes button.
    let p = mgr.on_hover_enter_btn(OverlayId::BiasSound, ctx);
    assert_eq!(p.to_open, Some(OverlayId::BiasSound));
    assert!(mgr.is_open(OverlayId::BiasSound));
    assert!(!mgr.is_pinned(OverlayId::BiasSound));

    // Open child submenu BiasPresets: leaving BiasSound button must NOT schedule close timer.
    let p = mgr.set_submenu_open(OverlayId::BiasPresets, true, ctx);
    assert_eq!(p.to_open_submenu, Some(OverlayId::BiasPresets));
    assert!(mgr.is_open(OverlayId::BiasPresets));
    assert!(mgr.has_open_submenu_for(OverlayId::BiasSound));

    let p = mgr.on_hover_leave_btn(OverlayId::BiasSound, ctx);
    assert!(p.timers_to_start.is_empty());

    // Switching submenu to BiasSinks closes BiasPresets cleanly without closing parent.
    let p = mgr.set_submenu_open(OverlayId::BiasSinks, true, ctx);
    assert_eq!(p.to_close_submenus, vec![OverlayId::BiasPresets]);
    assert_eq!(p.to_open_submenu, Some(OverlayId::BiasSinks));
    assert!(!mgr.is_open(OverlayId::BiasPresets));
    assert!(mgr.is_open(OverlayId::BiasSinks));
    assert!(mgr.is_open(OverlayId::BiasSound));

    // Closing parent automatically closes child submenu.
    let p = mgr.close_overlay(OverlayId::BiasSound);
    assert_eq!(p.to_close, vec![OverlayId::BiasSound]);
    assert_eq!(p.to_close_submenus, vec![OverlayId::BiasSinks]);
    assert!(!mgr.is_open(OverlayId::BiasSinks));
    assert!(!mgr.is_open(OverlayId::BiasSound));
}

#[test]
fn tuner_presets_submenu_lifecycle() {
    let mut mgr = ToolbarDropdownManager::default();
    let ctx = DropdownContext::default();

    // Hover-open Tuner and open TunerPresets submenu: leaving Tuner button must not schedule close timer.
    let p = mgr.on_hover_enter_btn(OverlayId::Tuner, ctx);
    assert_eq!(p.to_open, Some(OverlayId::Tuner));
    assert!(mgr.is_open(OverlayId::Tuner));

    let p = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
    assert_eq!(p.to_open_submenu, Some(OverlayId::TunerPresets));
    assert!(mgr.is_open(OverlayId::TunerPresets));
    assert!(mgr.has_open_submenu_for(OverlayId::Tuner));

    let p = mgr.on_hover_leave_btn(OverlayId::Tuner, ctx);
    assert!(p.timers_to_start.is_empty());

    // Escape closes TunerPresets before Tuner.
    match mgr.on_escape(EscapeContext::default()) {
        EscapeAction::ApplyPlan(plan) => {
            assert_eq!(plan.to_close_submenus, vec![OverlayId::TunerPresets]);
            assert!(plan.to_close.is_empty());
        }
        other => panic!("expected ApplyPlan closing TunerPresets, got {other:?}"),
    }
    assert!(!mgr.is_open(OverlayId::TunerPresets));
    assert!(mgr.is_open(OverlayId::Tuner));

    // Clicking inside Tuner (outside submenu) closes only TunerPresets.
    let _ = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
    let res = mgr.on_outside_click(|id| id == OverlayId::Tuner, ctx);
    assert_eq!(res.to_close_submenus, vec![OverlayId::TunerPresets]);
    assert!(res.to_close.is_empty());
    assert!(!mgr.is_open(OverlayId::TunerPresets));
    assert!(mgr.is_open(OverlayId::Tuner));

    // Clicking outside both closes Tuner and TunerPresets together.
    let _ = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
    let res = mgr.on_outside_click(|_| false, ctx);
    assert_eq!(res.to_close_submenus, vec![OverlayId::TunerPresets]);
    assert_eq!(res.to_close, vec![OverlayId::Tuner]);
    assert!(!mgr.is_open(OverlayId::TunerPresets));
    assert!(!mgr.is_open(OverlayId::Tuner));

    // Closing Tuner directly cascades to TunerPresets.
    let _ = mgr.open_overlay(OverlayId::Tuner, ctx);
    let _ = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
    let p = mgr.close_overlay(OverlayId::Tuner);
    assert_eq!(p.to_close, vec![OverlayId::Tuner]);
    assert_eq!(p.to_close_submenus, vec![OverlayId::TunerPresets]);
    assert!(!mgr.is_open(OverlayId::TunerPresets));
    assert!(!mgr.is_open(OverlayId::Tuner));
}

#[test]
fn escape_precedence_covers_every_tier_and_mode() {
    let idle = EscapeContext::default();

    // 1. SeparateAudioMixes modal beats SessionSummary / popovers / sheets.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::SeparateAudioMixes, DropdownContext::default());
    assert_eq!(
        mgr.on_escape(EscapeContext {
            lick_preview_active: true,
            rec_open: true,
            ..idle
        }),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::SeparateAudioMixes],
            refresh_buttons: vec![OverlayId::SeparateAudioMixes],
            ..Default::default()
        })
    );
    assert!(!mgr.is_open(OverlayId::SeparateAudioMixes));

    // 2. SessionSummary modal beats lower layers.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::SessionSummary, DropdownContext::default());
    assert_eq!(
        mgr.on_escape(EscapeContext {
            tab_loop_pick_active: true,
            ..idle
        }),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::SessionSummary],
            refresh_buttons: vec![OverlayId::SessionSummary],
            ..Default::default()
        })
    );
    assert!(!mgr.is_open(OverlayId::SessionSummary));

    // 3. CompactOverflow beats lower modes.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::CompactOverflow, DropdownContext::default());
    assert_eq!(
        mgr.on_escape(idle),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::CompactOverflow],
            refresh_buttons: vec![OverlayId::CompactOverflow],
            ..Default::default()
        })
    );
    assert!(!mgr.is_open(OverlayId::CompactOverflow));

    // 4. PlaylistQueue beats lower modes.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::PlaylistQueue, DropdownContext::default());
    assert_eq!(
        mgr.on_escape(idle),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::PlaylistQueue],
            refresh_buttons: vec![OverlayId::PlaylistQueue],
            ..Default::default()
        })
    );
    assert!(!mgr.is_open(OverlayId::PlaylistQueue));

    // 5. Mode cancellations follow exact order: lick preview > tab loop pick > loop rename > transpose entry.
    let mut mgr = ToolbarDropdownManager::default();
    assert_eq!(
        mgr.on_escape(EscapeContext {
            lick_preview_active: true,
            tab_loop_pick_active: true,
            editing_loop_active: true,
            transpose_entry_focused: true,
            ..idle
        }),
        EscapeAction::StopLickPreview
    );
    assert_eq!(
        mgr.on_escape(EscapeContext {
            tab_loop_pick_active: true,
            editing_loop_active: true,
            transpose_entry_focused: true,
            ..idle
        }),
        EscapeAction::CancelTabLoopPick
    );
    assert_eq!(
        mgr.on_escape(EscapeContext {
            editing_loop_active: true,
            transpose_entry_focused: true,
            ..idle
        }),
        EscapeAction::CancelLoopRename
    );
    assert_eq!(
        mgr.on_escape(EscapeContext {
            transpose_entry_focused: true,
            ..idle
        }),
        EscapeAction::UnfocusTransposeEntry
    );

    // 6. RecTabParts and RecScenePicker close before recording drawer.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::RecTabParts, DropdownContext::default());
    assert_eq!(
        mgr.on_escape(EscapeContext {
            rec_open: true,
            ..idle
        }),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::RecTabParts],
            refresh_buttons: vec![OverlayId::RecTabParts],
            ..Default::default()
        })
    );
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::RecScenePicker, DropdownContext::default());
    assert_eq!(
        mgr.on_escape(EscapeContext {
            rec_open: true,
            ..idle
        }),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::RecScenePicker],
            refresh_buttons: vec![OverlayId::RecScenePicker],
            ..Default::default()
        })
    );

    // 7. Submenu closes before its parent popover.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::BiasSound, DropdownContext::default());
    let _ = mgr.set_submenu_open(OverlayId::BiasPresets, true, DropdownContext::default());
    match mgr.on_escape(idle) {
        EscapeAction::ApplyPlan(plan) => {
            assert_eq!(plan.to_close_submenus, vec![OverlayId::BiasPresets]);
            assert!(plan.to_close.is_empty());
        }
        other => panic!("expected ApplyPlan closing submenu, got {other:?}"),
    }
    assert!(!mgr.is_open(OverlayId::BiasPresets));
    assert!(mgr.is_open(OverlayId::BiasSound));

    // 8. Second Escape closes parent popover.
    match mgr.on_escape(idle) {
        EscapeAction::ApplyPlan(plan) => {
            assert_eq!(plan.to_close, vec![OverlayId::BiasSound]);
        }
        other => panic!("expected ApplyPlan closing BiasSound, got {other:?}"),
    }
    assert!(!mgr.is_open(OverlayId::BiasSound));

    // 9. Songs pops nested view before closing the sheet itself.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::Songs, DropdownContext::default());
    assert_eq!(
        mgr.on_escape(EscapeContext {
            songs_has_nested_view: true,
            ..idle
        }),
        EscapeAction::PopSongsSheetView
    );
    assert_eq!(
        mgr.on_escape(EscapeContext {
            songs_has_nested_view: false,
            ..idle
        }),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::Songs],
            refresh_buttons: vec![OverlayId::Songs],
            ..Default::default()
        })
    );

    // 10. Recording drawer closes only when idle (not actively recording).
    let mut mgr = ToolbarDropdownManager::default();
    assert_eq!(
        mgr.on_escape(EscapeContext {
            rec_open: true,
            rec_running: true,
            ..idle
        }),
        EscapeAction::None
    );
    assert_eq!(
        mgr.on_escape(EscapeContext {
            rec_open: true,
            rec_running: false,
            ..idle
        }),
        EscapeAction::CloseRecording
    );
}

#[test]
fn outside_click_dismissal_across_all_tiers_and_submenus() {
    let ctx = DropdownContext::default();

    // Clicking inside child submenu keeps BOTH submenu and parent open.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::BiasSound, ctx);
    let _ = mgr.set_submenu_open(OverlayId::BiasPresets, true, ctx);
    let res = mgr.on_outside_click(|id| id == OverlayId::BiasPresets, ctx);
    assert!(res.to_close.is_empty());
    assert!(res.to_close_submenus.is_empty());
    assert!(mgr.is_open(OverlayId::BiasPresets));
    assert!(mgr.is_open(OverlayId::BiasSound));

    // Clicking inside parent popover (outside submenu) closes ONLY submenu.
    let res = mgr.on_outside_click(|id| id == OverlayId::BiasSound, ctx);
    assert!(res.to_close.is_empty());
    assert_eq!(res.to_close_submenus, vec![OverlayId::BiasPresets]);
    assert!(!mgr.is_open(OverlayId::BiasPresets));
    assert!(mgr.is_open(OverlayId::BiasSound));

    // Clicking outside both closes parent and submenu together.
    let _ = mgr.set_submenu_open(OverlayId::BiasSinks, true, ctx);
    let res = mgr.on_outside_click(|_| false, ctx);
    assert_eq!(res.to_close_submenus, vec![OverlayId::BiasSinks]);
    assert_eq!(res.to_close, vec![OverlayId::BiasSound]);
    assert!(!mgr.is_open(OverlayId::BiasSinks));
    assert!(!mgr.is_open(OverlayId::BiasSound));

    // Tier 2 Sheet (Songs) dismisses on outside click.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::Songs, ctx);
    let res = mgr.on_outside_click(|id| id == OverlayId::Songs, ctx);
    assert!(res.to_close.is_empty());
    let res = mgr.on_outside_click(|_| false, ctx);
    assert_eq!(res.to_close, vec![OverlayId::Songs]);

    // Modal SeparateAudioMixes dismisses on outside click; SessionSummary does NOT.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::SeparateAudioMixes, ctx);
    let res = mgr.on_outside_click(|_| false, ctx);
    assert_eq!(res.to_close, vec![OverlayId::SeparateAudioMixes]);

    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::SessionSummary, ctx);
    let res = mgr.on_outside_click(|_| false, ctx);
    assert!(res.to_close.is_empty());

    // Tier 1 non-hover popovers (CompactOverflow, PlaylistQueue, RecScenePicker, RecTabParts) dismiss on outside click.
    for id in [
        OverlayId::CompactOverflow,
        OverlayId::PlaylistQueue,
        OverlayId::RecScenePicker,
        OverlayId::RecTabParts,
    ] {
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(id, ctx);
        assert!(mgr.on_outside_click(|c| c == id, ctx).to_close.is_empty());
        assert_eq!(mgr.on_outside_click(|_| false, ctx).to_close, vec![id]);
    }
}

#[test]
fn scrim_policy_help_mode_and_recording_guards() {
    let mut mgr = ToolbarDropdownManager::default();
    let idle = DropdownContext::default();

    // Help mode blocks hover-open but allows explicit click.
    let help_ctx = DropdownContext {
        help_mode_active: true,
        ..Default::default()
    };
    for &dd in OverlayId::TOOLBAR_POPOVERS {
        assert_eq!(mgr.on_hover_enter_btn(dd, help_ctx).to_open, None);
    }
    assert_eq!(
        mgr.on_click_toggle_pin(OverlayId::Sound, help_ctx).to_open,
        Some(OverlayId::Sound)
    );

    // Tier 2 Songs closes Tier 1 Sound and shows dismissible scrim.
    let p = mgr.open_overlay(OverlayId::Songs, idle);
    assert_eq!(p.to_close, vec![OverlayId::Sound]);
    assert!(p.scrim_visible && p.scrim_dismisses);
    let p = mgr.on_scrim_click();
    assert!(!p.scrim_visible && !p.scrim_dismisses);
    assert_eq!(mgr.active_overlay(), None);

    // Practice supports hover preview + auto-pin on click inside.
    let p = mgr.hover_enter_overlay(OverlayId::Practice, idle);
    assert_eq!(p.to_open, Some(OverlayId::Practice));
    assert!(p.scrim_visible && p.scrim_dismisses);
    assert!(!mgr.is_pinned(OverlayId::Practice));
    mgr.click_inside_overlay(OverlayId::Practice);
    assert!(mgr.is_pinned(OverlayId::Practice));

    // Recording started closes blocked popovers and Songs sheet.
    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::Looper, idle);
    let p = mgr.on_recording_started();
    assert_eq!(p.to_close, vec![OverlayId::Looper]);
    assert!(!mgr.is_open(OverlayId::Looper));

    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::Songs, idle);
    let p = mgr.on_recording_started();
    assert_eq!(p.to_close, vec![OverlayId::Songs]);
    assert!(!p.scrim_visible && !p.scrim_dismisses);
    assert!(!mgr.is_open(OverlayId::Songs));

    // Non-dismissible SessionSummary ignores scrim click.
    let mut mgr = ToolbarDropdownManager::default();
    let p = mgr.open_overlay(OverlayId::SessionSummary, idle);
    assert!(p.scrim_visible && !p.scrim_dismisses);
    let p = mgr.on_scrim_click();
    assert_eq!(mgr.active_overlay(), Some(OverlayId::SessionSummary));
    assert!(p.scrim_visible && !p.scrim_dismisses);
}

#[test]
fn tabs_open_is_independent_of_primary_overlay_mutual_exclusion() {
    let mut mgr = ToolbarDropdownManager::default();
    assert!(!mgr.is_tabs_open());
    mgr.set_tabs_open(true);
    assert!(mgr.is_tabs_open());

    let _ = mgr.open_overlay(OverlayId::TabSettings, DropdownContext::default());
    assert!(mgr.is_tabs_open());
    assert!(mgr.is_open(OverlayId::TabSettings));

    let _ = mgr.force_close_all();
    assert!(mgr.is_tabs_open());
    assert!(!mgr.is_open(OverlayId::TabSettings));
}

#[test]
fn instrument_detection_and_calibration_overlay_policies() {
    let idle = DropdownContext::default();
    assert_eq!(
        OverlayId::InstrumentDetection.spec().align,
        DropdownAlign::End
    );
    assert_eq!(
        OverlayId::InstrumentDetection.spec().tier,
        OverlayTier::Tier1Popover
    );

    let mut mgr = ToolbarDropdownManager::default();
    let _ = mgr.open_overlay(OverlayId::InstrumentDetection, idle);
    assert!(mgr.is_open(OverlayId::InstrumentDetection));
    assert!(matches!(
        mgr.on_escape(EscapeContext::default()),
        EscapeAction::ApplyPlan(_)
    ));
    assert!(!mgr.is_open(OverlayId::InstrumentDetection));

    // InstrumentCalibration is blocked while recording, opens with dismissible scrim,
    // and closes on both scrim click and Escape.
    let rec_ctx = DropdownContext {
        rec_running: true,
        ..idle
    };
    let _ = mgr.open_overlay(OverlayId::InstrumentCalibration, rec_ctx);
    assert!(!mgr.is_open(OverlayId::InstrumentCalibration));

    let open_plan = mgr.open_overlay(OverlayId::InstrumentCalibration, idle);
    assert_eq!(open_plan.to_open, Some(OverlayId::InstrumentCalibration));
    assert!(open_plan.scrim_visible && open_plan.scrim_dismisses);
    assert!(mgr.is_open(OverlayId::InstrumentCalibration));
    assert_eq!(
        mgr.on_escape(EscapeContext::default()),
        EscapeAction::ApplyPlan(DropdownPlan {
            to_close: vec![OverlayId::InstrumentCalibration],
            refresh_buttons: vec![OverlayId::InstrumentCalibration],
            ..Default::default()
        })
    );
    assert!(!mgr.is_open(OverlayId::InstrumentCalibration));

    let _ = mgr.open_overlay(OverlayId::InstrumentCalibration, idle);
    let scrim_plan = mgr.on_scrim_click();
    assert_eq!(scrim_plan.to_close, vec![OverlayId::InstrumentCalibration]);
    assert!(!scrim_plan.scrim_visible && !scrim_plan.scrim_dismisses);
    assert!(!mgr.is_open(OverlayId::InstrumentCalibration));
}

#[test]
fn all_25_overlays_uniform_mutual_exclusion_force_close_and_recording_start() {
    let idle = DropdownContext::default();

    // Cross-tier mutual exclusion: opening any non-submenu overlay closes any previously open one.
    for &first in OverlayId::ALL {
        if first.is_submenu() {
            continue;
        }
        for &second in OverlayId::ALL {
            if second.is_submenu() || first == second {
                continue;
            }
            let mut mgr = ToolbarDropdownManager::default();
            let open_first = mgr.open_overlay(first, idle);
            assert_eq!(open_first.to_open, Some(first));
            assert!(mgr.is_open(first));
            assert_eq!(mgr.active_overlay(), Some(first));

            let open_second = mgr.open_overlay(second, idle);
            assert_eq!(open_second.to_open, Some(second));
            assert!(
                open_second.to_close.contains(&first),
                "{first:?} -> {second:?}"
            );
            assert!(
                !mgr.is_open(first),
                "{first:?} still open after opening {second:?}"
            );
            assert!(mgr.is_open(second), "{second:?} not open");
            assert_eq!(mgr.active_overlay(), Some(second));
            assert_eq!(
                (open_second.scrim_visible, open_second.scrim_dismisses),
                (
                    second.spec().scrim_visible,
                    second.spec().dismiss_on_scrim_click
                ),
                "scrim mismatch for {second:?}"
            );
        }
    }

    // force_close_all emits every open non-submenu overlay in to_close and clears scrim.
    for &id in OverlayId::ALL {
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(id, idle);
        assert!(mgr.is_open(id));
        let close = mgr.force_close_all();
        if id.is_submenu() {
            assert_eq!(close.to_close_submenus, vec![id]);
        } else {
            assert_eq!(close.to_close, vec![id], "force_close_all missed {id:?}");
        }
        assert!(!close.scrim_visible && !close.scrim_dismisses);
        assert!(!mgr.is_open(id));
        assert_eq!(mgr.active_overlay(), None);
        assert_eq!(mgr.open_submenu(), None);
    }

    // on_recording_started dismisses all blocked overlays AND all modals with scrim cleared.
    for &id in OverlayId::ALL {
        if id.is_submenu() {
            continue;
        }
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(id, idle);
        let rec_plan = mgr.on_recording_started();
        let must_close = id.spec().blocked_while_recording || id.tier() == OverlayTier::Modal;
        if must_close {
            assert_eq!(
                rec_plan.to_close,
                vec![id],
                "on_recording_started must close {id:?}"
            );
            assert!(!mgr.is_open(id));
            assert!(!rec_plan.scrim_visible && !rec_plan.scrim_dismisses);
        } else {
            assert!(
                rec_plan.to_close.is_empty(),
                "on_recording_started unexpectedly closed {id:?}"
            );
            assert!(mgr.is_open(id));
        }
    }

    // Escape and outside-click across all 25 overlays.
    for &id in OverlayId::ALL {
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(id, idle);
        match mgr.on_escape(EscapeContext::default()) {
            EscapeAction::ApplyPlan(plan) => {
                if id.is_submenu() {
                    assert_eq!(plan.to_close_submenus, vec![id]);
                } else {
                    assert_eq!(plan.to_close, vec![id], "escape missed {id:?}");
                }
                assert!(!mgr.is_open(id));
            }
            other => panic!("expected ApplyPlan on Escape for {id:?}, got {other:?}"),
        }

        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(id, idle);
        let inside = mgr.on_outside_click(|cand| cand == id, idle);
        assert!(inside.to_close.is_empty() && inside.to_close_submenus.is_empty());
        assert!(mgr.is_open(id));

        let outside = mgr.on_outside_click(|_| false, idle);
        if id.is_submenu() {
            assert!(mgr.is_open(id));
        } else if id.tier() == OverlayTier::Modal && !id.spec().dismiss_on_scrim_click {
            assert!(outside.to_close.is_empty());
            assert!(mgr.is_open(id));
        } else {
            assert_eq!(outside.to_close, vec![id], "outside-click missed {id:?}");
            assert!(!mgr.is_open(id));
        }
    }
}

#[test]
fn tab_settings_usable_in_idle_recording_session_but_blocked_while_running() {
    let mut mgr = ToolbarDropdownManager::default();
    let rec_idle = DropdownContext {
        rec_open: true,
        rec_running: false,
        ..Default::default()
    };
    let rec_busy = DropdownContext {
        rec_open: true,
        rec_running: true,
        ..Default::default()
    };

    let hover_plan = mgr.on_hover_enter_btn(OverlayId::TabSettings, rec_idle);
    assert_eq!(hover_plan.to_open, Some(OverlayId::TabSettings));
    assert!(!hover_plan.close_recording);
    assert!(mgr.is_open(OverlayId::TabSettings));

    let pin_plan = mgr.on_click_toggle_pin(OverlayId::TabSettings, rec_idle);
    assert!(!pin_plan.close_recording);
    assert!(mgr.is_pinned(OverlayId::TabSettings));

    let rec_plan = mgr.on_recording_started();
    assert_eq!(rec_plan.to_close, vec![OverlayId::TabSettings]);
    assert!(!mgr.is_open(OverlayId::TabSettings));

    assert_eq!(
        mgr.on_hover_enter_btn(OverlayId::TabSettings, rec_busy)
            .to_open,
        None
    );
    assert_eq!(
        mgr.on_click_toggle_pin(OverlayId::TabSettings, rec_busy)
            .to_open,
        None
    );
}
