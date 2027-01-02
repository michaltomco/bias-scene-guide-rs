use super::*;

pub(in crate::ui) fn set_rec_scene_picker_open(app: &Rc<RefCell<App>>, open: bool) {
    let (plan_opt, list_opt, snap, ctx) = {
        let mut a = app.borrow_mut();
        if open && a.rec_running() {
            return;
        }
        let snap = a.rec_controller().snapshot();
        if open && snap.selected_loop.is_none() {
            return;
        }
        let plan = if open {
            let ctx = dropdown_context(&a);
            a.core
                .dropdowns
                .open_overlay(OverlayId::RecScenePicker, ctx)
        } else {
            a.core.dropdowns.close_overlay(OverlayId::RecScenePicker)
        };
        (
            Some(plan),
            shell::try_ui_shell().map(|v| v.recording.scene_picker_list.clone()),
            snap,
            a.kit_ctx(),
        )
    };
    if let Some(plan) = plan_opt {
        execute_dropdown_plan(app, plan);
    }
    if open
        && let Some(ref list) = list_opt
        && let Some(state) = rec_scene_picker_state(&snap.loops, snap.selected_loop_idx)
    {
        clear_box(list);
        let hdr = kit::section_header(&format!(
            "SCENE {} ({})",
            state.current_scene, state.current_badge
        ));
        list.append(&hdr);
        if state.is_grouped {
            let ug_btn = kit::action_btn(
                "Ungroup",
                Some(icons::UiIcon::Close),
                kit::ButtonVariant::CardRow,
                Some(kit::HelpSpec {
                    title: "Ungroup Recording Loop",
                    shortcut: None,
                    body: Some("Assigns this loop back to its own Scene."),
                }),
                &ctx,
            );
            ug_btn.set_hexpand(true);
            let app_u = app.clone();
            let active_idx = state.active_idx;
            ug_btn.connect_clicked(move |_| {
                set_rec_scene_picker_open(&app_u, false);
                ungroup_rec_slot(&app_u, active_idx);
            });
            list.append(&ug_btn);
        }
        for target in state.targets {
            let row_btn = Button::new();
            kit::add_class(&row_btn, kit::UiClass::BtnCardRow);
            row_btn.set_hexpand(true);
            row_btn.set_focusable(false);
            row_btn.set_focus_on_click(false);
            let inner = gtk4::Box::new(Orientation::Horizontal, 6);
            let dot = DrawingArea::new();
            dot.set_content_width(14);
            dot.set_content_height(14);
            dot.set_valign(Align::Center);
            let sc = target.scene.clamp(1, song_catalog::MAX_SCENES);
            let app_d = app.clone();
            dot.set_draw_func(move |_da, cr, w, h| {
                let pal = shell::try_ui_shell()
                    .map(|s| s.theme_registry.palette())
                    .unwrap_or_else(|| crate::theme::resolve_palette(app_d.borrow().theme_mode).0);
                let idx = (sc as usize)
                    .saturating_sub(1)
                    .min(pal.scenes.len().saturating_sub(1));
                icons::draw_rec_scene_dot(
                    cr,
                    w as f64,
                    h as f64,
                    pal.scenes[idx],
                    pal.on_scenes[idx],
                    icons::RecSceneDotState::HasTake,
                );
            });
            ctx.registry.register_area(&dot);
            let sc_lbl = Label::new(Some(&format!("Scene {} ({})", target.scene, target.badge)));
            kit::add_class(&sc_lbl, kit::UiClass::TextBody);
            sc_lbl.set_xalign(0.0);
            let name_lbl = Label::new(Some(&target.name));
            kit::add_class(&name_lbl, kit::UiClass::TextMono);
            kit::add_class(&name_lbl, kit::UiClass::TextMuted);
            name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            name_lbl.set_hexpand(true);
            name_lbl.set_xalign(1.0);
            inner.append(&dot);
            inner.append(&sc_lbl);
            inner.append(&name_lbl);
            row_btn.set_child(Some(&inner));
            let app_g = app.clone();
            let active_idx = state.active_idx;
            let dst_idx = target.target_loop_idx;
            row_btn.connect_clicked(move |_| {
                set_rec_scene_picker_open(&app_g, false);
                group_rec_slots(&app_g, active_idx, dst_idx);
            });
            list.append(&row_btn);
        }
    }
}

pub(in crate::ui) fn group_rec_slots(
    app: &Rc<RefCell<App>>,
    dragged_idx: usize,
    target_idx: usize,
) {
    regroup_rec_loop(app, dragged_idx, Some(target_idx));
}

pub(in crate::ui) fn ungroup_rec_slot(app: &Rc<RefCell<App>>, dragged_idx: usize) {
    regroup_rec_loop(app, dragged_idx, None);
}

fn regroup_rec_loop(app: &Rc<RefCell<App>>, idx: usize, target: Option<usize>) {
    let result = {
        let a = app.borrow();
        if a.rec_running() {
            return;
        }
        match target {
            Some(target_idx) => a.rec_controller().group_loops(idx, target_idx),
            None => a
                .rec_controller()
                .ungroup_loop(idx, a.active_scene_capacity()),
        }
    };
    match result {
        Ok(true) => {
            let snap = app.borrow().rec_controller().snapshot();
            apply_rec_loop_scene(app, &snap, idx, send_target);
            rebuild_rec_slot_pills(app);
        }
        Ok(false) => {}
        Err(err) => eprintln!("Failed to update Recording Loop grouping: {err}"),
    }
    refresh_rec_controls_app(app);
}

pub(in crate::ui) fn apply_rec_loop_scene(
    app: &Rc<RefCell<App>>,
    snap: &crate::rec_controller::RecordingSnapshot,
    changed_idx: usize,
    send: impl FnOnce(SwitchTarget),
) {
    if let Some(views) = shell::try_ui_shell() {
        views.transport.timeline.queue_draw();
        if let Some(lp) = &snap.selected_loop {
            views.recording.waveform.set_scene(lp.target_scene);
        }
    }
    if snap.selected_loop_idx == changed_idx
        && let Some(lp) = &snap.selected_loop
    {
        let plan = app
            .borrow_mut()
            .core
            .setup_session
            .follow_recording_loop(lp.target_scene);
        execute_scene_plan_with(app, plan, send);
    }
}

pub(in crate::ui) fn rebuild_rec_slot_pills(app: &Rc<RefCell<App>>) {
    run_guarded(&REBUILD_PILLS_ACTIVE, || {
        rebuild_rec_slot_pills_inner(app);
    });
}

fn rebuild_rec_slot_pills_inner(app: &Rc<RefCell<App>>) {
    let (box_opt, drop_zone_opt, snap, can_add, ctx) = {
        let a = app.borrow();
        let snap = a.rec_controller().snapshot();
        let can_add = snap.slug.is_some()
            && snap.loops.len() < (song_catalog::MAX_SCENES as usize)
            && a.core.setup_session.song().is_some();
        (
            shell::try_ui_shell().map(|v| v.recording.slot_pills_box.clone()),
            shell::try_ui_shell().map(|v| v.recording.slot_drop_zone.clone()),
            snap,
            can_add,
            a.kit_ctx(),
        )
    };
    let loops = snap.loops;
    let cur_idx = snap.selected_loop_idx;
    let is_live = snap.is_capturing;
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    if let Some(ref dz) = drop_zone_opt {
        kit::set_state(dz, kit::UiState::Active, false);
        kit::set_state(dz, kit::UiState::Warn, false);
        dz.set_visible(false);
    }
    let sem_bar = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&sem_bar, kit::UiClass::MixBar);
    sem_bar.set_valign(Align::Center);
    let badges = rec_store::loop_badges(&loops);
    for (i, lp) in loops.iter().enumerate() {
        let (has_any_take, has_main) = snap
            .loop_take_flags
            .get(&lp.key)
            .copied()
            .unwrap_or((false, false));
        let meta = build_rec_pill_meta(&loops, i, has_any_take, has_main, &badges[i]);
        let is_grouped = rec_store::loop_is_grouped(&loops, i);
        let b = Button::new();
        kit::add_class(&b, kit::UiClass::MixBtn);
        kit::set_state(&b, kit::UiState::Compact, true);
        b.set_halign(Align::Center);
        b.set_valign(Align::Center);
        b.update_property(&[gtk4::accessible::Property::Label(&meta.tooltip)]);
        b.set_focusable(false);
        b.set_focus_on_click(false);
        b.set_sensitive(!is_live);
        let target_sc = lp.target_scene.clamp(1, song_catalog::MAX_SCENES);
        let dot = DrawingArea::new();
        dot.set_content_width(24);
        dot.set_content_height(22);
        dot.set_halign(Align::Center);
        dot.set_valign(Align::Center);
        let app_di = app.clone();
        let dot_state = if i == cur_idx {
            icons::RecSceneDotState::Selected
        } else if meta.is_done {
            icons::RecSceneDotState::HasMain
        } else if !meta.is_empty {
            icons::RecSceneDotState::HasTake
        } else {
            icons::RecSceneDotState::Empty
        };
        dot.set_draw_func(move |_da, cr, w, h| {
            let pal = shell::try_ui_shell()
                .map(|s| s.theme_registry.palette())
                .unwrap_or_else(|| crate::theme::resolve_palette(app_di.borrow().theme_mode).0);
            let idx = (target_sc as usize)
                .saturating_sub(1)
                .min(pal.scenes.len().saturating_sub(1));
            icons::draw_rec_scene_dot(
                cr,
                w as f64,
                h as f64,
                pal.scenes[idx],
                pal.on_scenes[idx],
                dot_state,
            );
        });
        ctx.registry.register_area(&dot);
        b.set_child(Some(&dot));
        let app_c = app.clone();
        b.connect_clicked(move |_| {
            select_rec_slot(&app_c, i);
        });
        if !is_live {
            let drag_src = DragSource::new();
            drag_src.set_actions(gdk::DragAction::MOVE);
            let drag_idx_i32 = i as i32;
            drag_src.connect_prepare(move |_, _, _| {
                let val = glib::Value::from(&drag_idx_i32);
                Some(gdk::ContentProvider::for_value(&val))
            });
            let dz_begin = drop_zone_opt.clone();
            drag_src.connect_drag_begin(move |_, _| {
                if is_grouped && let Some(ref dz) = dz_begin {
                    dz.set_visible(true);
                    kit::set_state(dz, kit::UiState::Active, true);
                }
            });
            let dz_end = drop_zone_opt.clone();
            drag_src.connect_drag_end(move |_, _, _| {
                if let Some(ref dz) = dz_end {
                    kit::set_state(dz, kit::UiState::Active, false);
                    kit::set_state(dz, kit::UiState::Warn, false);
                    dz.set_visible(false);
                }
            });
            b.add_controller(drag_src);

            let drop_t = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
            let b_enter = b.clone();
            drop_t.connect_enter(move |_, _, _| {
                kit::set_state(&b_enter, kit::UiState::Active, true);
                gdk::DragAction::MOVE
            });
            let b_leave = b.clone();
            drop_t.connect_leave(move |_| {
                kit::set_state(&b_leave, kit::UiState::Active, false);
            });
            let app_d = app.clone();
            let b_drop = b.clone();
            drop_t.connect_drop(move |_, value, _, _| {
                kit::set_state(&b_drop, kit::UiState::Active, false);
                if let Ok(src_idx_i32) = value.get::<i32>()
                    && src_idx_i32 >= 0
                {
                    let src_idx = src_idx_i32 as usize;
                    if src_idx != i {
                        group_rec_slots(&app_d, src_idx, i);
                    }
                    return true;
                }
                false
            });
            b.add_controller(drop_t);
        }
        sem_bar.append(&b);
    }
    if can_add {
        let add_b = kit::icon_btn(
            icons::UiIcon::Plus,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Add Recording Loop",
                shortcut: None,
                body: Some("Creates a new loop at the current playhead position."),
            },
            &ctx,
        );
        kit::set_state(&add_b.button, kit::UiState::Compact, true);
        add_b.button.set_focusable(false);
        add_b.button.set_focus_on_click(false);
        add_b.button.set_sensitive(!is_live);
        let app_a = app.clone();
        add_b.button.connect_clicked(move |_| {
            add_rec_slot(&app_a);
        });
        sem_bar.append(&add_b.button);
    }
    bx.append(&sem_bar);
    // Trailing empty space inside the pill strip acts as a drag-out-to-ungroup target
    let empty_drop = gtk4::Box::new(Orientation::Horizontal, 0);
    empty_drop.set_hexpand(true);
    if !is_live {
        let empty_dt = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let ed_enter = empty_drop.clone();
        empty_dt.connect_enter(move |_, _, _| {
            kit::set_state(&ed_enter, kit::UiState::Warn, true);
            gdk::DragAction::MOVE
        });
        let ed_leave = empty_drop.clone();
        empty_dt.connect_leave(move |_| {
            kit::set_state(&ed_leave, kit::UiState::Warn, false);
        });
        let app_ug = app.clone();
        let ed_drop = empty_drop.clone();
        empty_dt.connect_drop(move |_, value, _, _| {
            kit::set_state(&ed_drop, kit::UiState::Warn, false);
            if let Ok(src_idx_i32) = value.get::<i32>()
                && src_idx_i32 >= 0
            {
                ungroup_rec_slot(&app_ug, src_idx_i32 as usize);
                return true;
            }
            false
        });
        empty_drop.add_controller(empty_dt);
    }
    bx.append(&empty_drop);
}

pub(in crate::ui) fn add_rec_slot(app: &Rc<RefCell<App>>) {
    let added = {
        let a = app.borrow();
        if a.rec_running() {
            return;
        }
        let start = a.pb().position_s.max(0.0);
        let dur = a
            .core
            .setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(start + 20.0);
        let timing = a.core.tabs_session.timing().clone();
        a.rec_controller().add_loop(start, dur, timing).is_ok()
    };
    if added {
        let tl_opt = shell::try_ui_shell().map(|v| v.transport.timeline.clone());
        if let Some(tl) = tl_opt {
            tl.queue_draw();
        }
        rebuild_rec_slot_pills(app);
        sync_rec_slot_entries(app);
        refresh_rec_tabs(app);
        rebuild_rec_takes(app);
    } else {
        refresh_rec_controls_app(app);
    }
}

pub(in crate::ui) fn load_rec_slots_for_song(
    app: &Rc<RefCell<App>>,
    explicit_dir: Option<PathBuf>,
) {
    let wf_reset_opt = {
        let mut a = app.borrow_mut();
        if explicit_dir.is_some() {
            a.rec_explicit_dir = explicit_dir;
        }
        if a.core.setup_session.song().is_none() {
            return;
        }
        if !a.core.tabs_session.has_score() {
            load_song_tabs_state(&mut a, false);
        }
        let max_sc = rec_seed_max_scenes(
            a.core.setup_session.active_setup().is_preset_set(),
            a.core
                .setup_session
                .active_setup()
                .primary_preset_uuid()
                .unwrap_or(""),
            a.active_scene_capacity(),
        );
        let Some(seed) = a.core.setup_session.build_recording_seed_input(
            a.core.tabs_session.timing(),
            a.pb().loop_range,
            max_sc,
            a.rec_explicit_dir.clone(),
        ) else {
            return;
        };
        let mix_paths = a
            .core
            .setup_session
            .song()
            .map(|s| {
                s.tracks
                    .iter()
                    .map(|(k, v)| (k.clone(), PathBuf::from(v)))
                    .collect()
            })
            .unwrap_or_default();
        let mix_mode = a.pb().mix_mode.clone();
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        let res = a.rec_controller().open_song(OpenSongRecordingRequest {
            seed,
            mix_paths,
            mix_mode,
        });
        if res.is_err() {
            shell::try_ui_shell().map(|v| v.recording.waveform.clone())
        } else {
            None
        }
    };
    if let Some(wf) = wf_reset_opt {
        wf.set_playhead(None, WaveformPlayMode::Idle);
        wf.set_waveform(
            WaveformPeaks {
                peaks: Vec::new(),
                rms: Vec::new(),
            },
            1.0,
            0.0,
            0.0,
            Vec::new(),
            Vec::new(),
        );
    }
    refresh_rec_controls_app(app);
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
}

pub(in crate::ui) fn select_rec_slot(app: &Rc<RefCell<App>>, idx: usize) {
    select_rec_slot_inner(app, idx, false);
}

pub(in crate::ui) fn select_rec_slot_inner(
    app: &Rc<RefCell<App>>,
    idx: usize,
    preserve_status: bool,
) {
    let (deferred, snap) = {
        let mut a = app.borrow_mut();
        if a.rec_running() {
            return;
        }
        let outcome = a.core.stop_take_preview();
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        let Ok(snap) = a.rec_controller().select_loop(idx, preserve_status) else {
            drop(a);
            run_deferred_ui_actions(app, deferred);
            return;
        };
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        (deferred, snap)
    };
    run_deferred_ui_actions(app, deferred);
    apply_rec_loop_scene(app, &snap, idx, send_target);
    if let Some(views) = shell::try_ui_shell() {
        views
            .recording
            .waveform
            .set_playhead(None, WaveformPlayMode::Idle);
    }
    set_rec_scene_picker_open(app, false);
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_controls_app(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
}

pub(in crate::ui) fn apply_rec_slot_window(app: &Rc<RefCell<App>>, new_start: f64, new_end: f64) {
    let (changed, tl_opt) = {
        let a = app.borrow();
        if a.rec_running() {
            return;
        }
        let max_dur = a
            .core
            .setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(0.0);
        let ok = matches!(
            a.rec_controller()
                .update_window(new_start, new_end, max_dur),
            Ok(true)
        );
        let tl_opt = if ok {
            shell::try_ui_shell().map(|v| v.transport.timeline.clone())
        } else {
            None
        };
        (ok, tl_opt)
    };
    if let Some(tl) = tl_opt {
        tl.queue_draw();
    }
    sync_rec_slot_entries(app);
    if changed {
        refresh_rec_tabs(app);
    } else {
        refresh_rec_controls_app(app);
    }
}
