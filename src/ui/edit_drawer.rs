use super::*;

#[allow(dead_code)] // Legacy helper retained for #98 edit drawer migration.
pub(super) fn set_timeline_inst(app: &Rc<RefCell<App>>, inst: &str) {
    if !TIMELINE_INST_KEYS.contains(&inst) {
        return;
    }
    let (edit_open, loop_open) = {
        let mut a = app.borrow_mut();
        if a.timeline_inst == inst {
            refresh_player_widgets(&a);
            return;
        }
        a.timeline_inst = inst.to_string();
        a.edit_picker_row = None;
        if a.song.is_some() {
            let markers = a.active_timeline_markers();
            a.markers = markers.clone();
            a.auto_last_key = None;
            if let Some(ref ab) = a.auto_btn {
                ab.set_sensitive(!markers.is_empty());
            }
        }
        refresh_edit_set_bar(&a);
        (
            a.dropdowns.is_open(ToolbarDropdown::Edit),
            a.dropdowns.is_open(ToolbarDropdown::Looper),
        )
    };
    if edit_open {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
    }
    if loop_open {
        rebuild_loop_rows(app);
    }
    refresh_player_widgets(&app.borrow());
    maybe_auto_switch(app, true);
}

pub(super) fn refresh_edit_btn(a: &App) {
    if let Some(ref b) = a.edit_btn {
        if a.dropdowns.is_pinned(ToolbarDropdown::Edit) {
            b.add_css_class("edit-on");
        } else {
            b.remove_css_class("edit-on");
        }
    }
    if let Some(ref ic) = a.edit_icon {
        ic.queue_draw();
    }
}

pub(super) fn refresh_edit_set_bar(a: &App) {
    let (has_set, has_override, diverged) =
        match (a.song.as_ref(), a.active_preset_set_for_timeline()) {
            (Some(song), Some(set)) => (
                true,
                set.timeline_override.is_some(),
                song_catalog::preset_set_has_divergence(set, &song.timelines),
            ),
            _ => (false, false, false),
        };
    let (show_reset, show_promote) = edit_set_actions_visibility(has_set, diverged);
    if let Some(ref bar) = a.edit_set_bar {
        bar.set_visible(show_reset);
    }
    if let Some(ref btn) = a.edit_reset_btn {
        btn.set_visible(show_reset);
        btn.set_sensitive(has_override || diverged);
    }
    if let Some(ref btn) = a.edit_promote_btn {
        btn.set_visible(show_promote);
    }
}

pub(super) fn sync_active_set_override_in_app(
    a: &mut App,
    set_id: &str,
    new_override: Option<Vec<Marker>>,
) {
    if let Some(ref mut active) = a.active_preset_set
        && active.id == set_id
    {
        active.timeline_override = new_override.clone();
    }
    if let Some(ref mut song) = a.song
        && let Some(entry) = song.preset_sets.iter_mut().find(|s| s.id == set_id)
    {
        entry.timeline_override = new_override;
    }
}

pub(super) fn set_edit_error(a: &App, msg: Option<&str>) {
    if let Some(ref lbl) = a.edit_err_lbl {
        match msg {
            Some(m) if !m.is_empty() => {
                lbl.set_label(m);
                lbl.set_visible(true);
            }
            _ => {
                lbl.set_label("");
                lbl.set_visible(false);
            }
        }
    }
}

pub(super) fn reset_active_set_timeline(app: &Rc<RefCell<App>>) {
    let (saved_opt, edit_open) = {
        let mut a = app.borrow_mut();
        let (Some(slug), Some(set)) = (
            a.song.as_ref().map(|s| s.slug.clone()),
            a.active_preset_set_for_timeline().cloned(),
        ) else {
            return;
        };
        match a.catalog.reset_preset_set_timeline(&slug, &set) {
            Ok(default_markers) => {
                set_edit_error(&a, None);
                sync_active_set_override_in_app(&mut a, &set.id, None);
                a.markers = default_markers.clone();
                a.edit_picker_row = None;
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!default_markers.is_empty());
                }
                refresh_edit_set_bar(&a);
                (
                    Some(default_markers),
                    a.dropdowns.is_open(ToolbarDropdown::Edit),
                )
            }
            Err(e) => {
                eprintln!(
                    "failed to reset Preset Set '{}' timeline for '{}': {e}",
                    set.id, slug
                );
                set_edit_error(&a, Some(&format!("Failed to reset timeline: {e}")));
                (None, a.dropdowns.is_open(ToolbarDropdown::Edit))
            }
        }
    };
    if saved_opt.is_some() {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
        refresh_player_widgets(&app.borrow());
        maybe_auto_switch(app, true);
    } else if edit_open {
        schedule_reposition_toolbar_dropdowns(app);
    }
}

pub(super) fn promote_active_set_timeline(app: &Rc<RefCell<App>>) {
    let (saved_opt, edit_open) = {
        let mut a = app.borrow_mut();
        let (Some(slug), Some(set)) = (
            a.song.as_ref().map(|s| s.slug.clone()),
            a.active_preset_set_for_timeline().cloned(),
        ) else {
            return;
        };
        let cur_markers = a.markers.clone();
        match a
            .catalog
            .promote_preset_set_timeline_to_song_default(&slug, &set, &cur_markers)
        {
            Ok(promoted) => {
                set_edit_error(&a, None);
                if let Some(ref mut song) = a.song {
                    song.timelines.set(&set.instrument, promoted.clone());
                }
                sync_active_set_override_in_app(&mut a, &set.id, None);
                a.markers = promoted.clone();
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!promoted.is_empty());
                }
                refresh_edit_set_bar(&a);
                (Some(promoted), a.dropdowns.is_open(ToolbarDropdown::Edit))
            }
            Err(e) => {
                eprintln!(
                    "failed to promote Preset Set '{}' timeline to Song '{}' default: {e}",
                    set.id, slug
                );
                set_edit_error(&a, Some(&format!("Failed to save Song default: {e}")));
                (None, a.dropdowns.is_open(ToolbarDropdown::Edit))
            }
        }
    };
    if saved_opt.is_some() {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
        refresh_player_widgets(&app.borrow());
        maybe_auto_switch(app, true);
    } else if edit_open {
        schedule_reposition_toolbar_dropdowns(app);
    }
}

pub(super) fn apply_markers(app: &Rc<RefCell<App>>, new_markers: Vec<Marker>, rebuild: bool) {
    let (changed, edit_open) = {
        let mut a = app.borrow_mut();
        let Some(ref s) = a.song else {
            return;
        };
        let slug = s.slug.clone();
        let ti = a.timeline_inst.clone();
        let active_set = a.active_preset_set_for_timeline().cloned();
        let saved_res = if let Some(ref set) = active_set {
            a.catalog.save_preset_set_timeline(&slug, set, &new_markers)
        } else {
            a.catalog.save_song_timeline(&slug, &ti, &new_markers)
        };
        match saved_res {
            Ok(saved) => {
                set_edit_error(&a, None);
                if let Some(ref set) = active_set {
                    sync_active_set_override_in_app(&mut a, &set.id, Some(saved.clone()));
                } else if let Some(ref mut sm) = a.song {
                    sm.timelines.set(&ti, saved.clone());
                }
                a.markers = saved.clone();
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!saved.is_empty());
                }
                refresh_edit_set_bar(&a);
                (true, a.dropdowns.is_open(ToolbarDropdown::Edit))
            }
            Err(e) => {
                eprintln!("failed to save timeline for '{}': {e}", slug);
                set_edit_error(&a, Some(&format!("Failed to save timeline: {e}")));
                (false, a.dropdowns.is_open(ToolbarDropdown::Edit))
            }
        }
    };
    if changed {
        if rebuild {
            rebuild_edit_rows(app);
        }
        if edit_open {
            schedule_reposition_toolbar_dropdowns(app);
        }
        refresh_player_widgets(&app.borrow());
        maybe_auto_switch(app, true);
    } else if edit_open {
        schedule_reposition_toolbar_dropdowns(app);
    }
}

pub(super) fn rebuild_edit_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, sgs, markers, dur, cap, picker_row, song_slug) = {
        let mut a = app.borrow_mut();
        let (Some(rb), Some(sgs)) = (a.edit_rows_box.clone(), a.edit_sgs.clone()) else {
            return;
        };
        let d = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        let cap = a.active_scene_capacity();
        if a.edit_picker_row
            .map(|r| r >= a.markers.len())
            .unwrap_or(false)
            || edit_scene_picker_mode(cap) != EditScenePickerMode::GridBadge
        {
            a.edit_picker_row = None;
        }
        (
            rb,
            sgs,
            a.markers.clone(),
            d,
            cap,
            a.edit_picker_row,
            a.song.as_ref().map(|s| s.slug.clone()).unwrap_or_default(),
        )
    };
    clear_box(&rows_box);
    if markers.is_empty() {
        let empty = Label::builder()
            .label("No scene switches yet")
            .xalign(0.5)
            .hexpand(true)
            .build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
        return;
    }
    let picker_mode = edit_scene_picker_mode(cap);
    for (idx, m) in markers.iter().enumerate() {
        let row = gtk4::Box::new(Orientation::Horizontal, 5);
        let ord = Label::builder()
            .label(format!("{}.", idx + 1))
            .xalign(1.0)
            .build();
        ord.add_css_class("edit-ord");
        ord.set_size_request(20, -1);
        sgs.0.add_widget(&ord);
        row.append(&ord);

        let sc_grp = gtk4::Box::new(Orientation::Horizontal, 2);
        sc_grp.add_css_class("edit-scene-group");
        sc_grp.set_valign(Align::Center);
        sgs.1.add_widget(&sc_grp);
        match picker_mode {
            EditScenePickerMode::InlineDots => {
                for sc_num in 1..=4 {
                    let selected = m.scene == sc_num;
                    let sb = Button::new();
                    sb.add_css_class("edit-sc");
                    sb.set_focusable(false);
                    sb.set_focus_on_click(false);
                    let dot = DrawingArea::new();
                    dot.set_content_width(20);
                    dot.set_content_height(20);
                    dot.set_halign(Align::Center);
                    dot.set_valign(Align::Center);
                    dot.set_draw_func(move |_da, cr, w, h| {
                        icons::draw_scene_semaphore_dot(
                            cr,
                            w as f64,
                            h as f64,
                            scene_color(sc_num),
                            selected,
                            true,
                        );
                    });
                    sb.set_child(Some(&dot));
                    let app_c = app.clone();
                    sb.connect_clicked(move |_| {
                        let mut ms = app_c.borrow().markers.clone();
                        if idx < ms.len() {
                            ms[idx].scene = sc_num;
                            apply_markers(&app_c, ms, true);
                        }
                    });
                    sc_grp.append(&sb);
                }
            }
            EditScenePickerMode::GridBadge => {
                sc_grp.set_halign(Align::Center);
                let is_open = picker_row == Some(idx);
                let sc_cur = m.scene;
                let badge = Button::new();
                badge.add_css_class("edit-sc-badge");
                if is_open {
                    badge.add_css_class("edit-sc-badge-open");
                }
                badge.set_focusable(false);
                badge.set_focus_on_click(false);
                badge.set_tooltip_text(Some(&format!(
                    "Scene {} — click to choose (1–{})",
                    sc_cur, cap
                )));
                let inner = gtk4::Box::new(Orientation::Horizontal, 2);
                inner.set_halign(Align::Center);
                inner.set_valign(Align::Center);
                let dot = DrawingArea::new();
                dot.set_content_width(20);
                dot.set_content_height(20);
                dot.set_halign(Align::Center);
                dot.set_valign(Align::Center);
                dot.set_draw_func(move |_da, cr, w, h| {
                    icons::draw_numbered_scene_dot(
                        cr,
                        w as f64,
                        h as f64,
                        scene_color(sc_cur),
                        sc_cur,
                        true,
                        true,
                    );
                });
                let chev = Label::new(Some(if is_open { "▴" } else { "▾" }));
                chev.add_css_class("edit-ord");
                inner.append(&dot);
                inner.append(&chev);
                badge.set_child(Some(&inner));
                let app_b = app.clone();
                badge.connect_clicked(move |_| {
                    {
                        let mut a = app_b.borrow_mut();
                        a.edit_picker_row = if a.edit_picker_row == Some(idx) {
                            None
                        } else {
                            Some(idx)
                        };
                    }
                    rebuild_edit_rows(&app_b);
                    schedule_reposition_toolbar_dropdowns(&app_b);
                });
                sc_grp.append(&badge);
            }
        }
        row.append(&sc_grp);

        let tbox = gtk4::Box::new(Orientation::Horizontal, 3);
        tbox.set_hexpand(true);
        let minus = Button::with_label("−");
        minus.add_css_class("loop-nudge");
        minus.set_focusable(false);
        minus.set_focus_on_click(false);
        let entry = Entry::new();
        entry.add_css_class("edit-time");
        entry.set_hexpand(true);
        EditableExt::set_alignment(&entry, 0.5);
        entry.set_text(&fmt_time_cs(m.time));
        let plus = Button::with_label("+");
        plus.add_css_class("loop-nudge");
        plus.set_focusable(false);
        plus.set_focus_on_click(false);

        let entry_m = entry.clone();
        let app_m = app.clone();
        attach_hold_repeat(
            &minus,
            Rc::new(move || {
                let mut ms = app_m.borrow().markers.clone();
                if idx >= ms.len() {
                    return;
                }
                let nt =
                    (ms[idx].time - LOOP_NUDGE).clamp(0.0, if dur > 0.0 { dur } else { 36000.0 });
                let nt = (nt * 100.0).round() / 100.0;
                ms[idx].time = nt;
                entry_m.set_text(&fmt_time_cs(nt));
                apply_markers(&app_m, ms, false);
            }),
            app.clone(),
            |a| a.dropdowns.is_open(ToolbarDropdown::Edit),
        );
        let entry_p = entry.clone();
        let app_p = app.clone();
        attach_hold_repeat(
            &plus,
            Rc::new(move || {
                let mut ms = app_p.borrow().markers.clone();
                if idx >= ms.len() {
                    return;
                }
                let nt =
                    (ms[idx].time + LOOP_NUDGE).clamp(0.0, if dur > 0.0 { dur } else { 36000.0 });
                let nt = (nt * 100.0).round() / 100.0;
                ms[idx].time = nt;
                entry_p.set_text(&fmt_time_cs(nt));
                apply_markers(&app_p, ms, false);
            }),
            app.clone(),
            |a| a.dropdowns.is_open(ToolbarDropdown::Edit),
        );

        let app_e = app.clone();
        entry.connect_activate(move |e| {
            if let Some(nt) = parse_time(&e.text(), dur) {
                let mut ms = app_e.borrow().markers.clone();
                if idx < ms.len() {
                    ms[idx].time = nt;
                    apply_markers(&app_e, ms, true);
                }
            }
            let win = app_e.borrow().win.clone();
            RootExt::set_focus(&win, None::<&Widget>);
            notify_dropdown_focus_leave(&app_e, ToolbarDropdown::Edit);
        });
        let orig_time = m.time;
        let orig_scene = m.scene;
        let row_song_slug = song_slug.clone();
        connect_dropdown_entry_focus_leave(
            &entry,
            app,
            ToolbarDropdown::Edit,
            move |app_c, txt| {
                let should_commit = {
                    let a = app_c.borrow();
                    should_commit_edit_marker_focus_leave(
                        a.dropdowns.is_open(ToolbarDropdown::Edit),
                        a.song.as_ref().map(|s| s.slug.as_str()),
                        &row_song_slug,
                        a.markers.get(idx),
                        orig_time,
                        orig_scene,
                    )
                };
                if !should_commit {
                    return;
                }
                if let Some(nt) = parse_time(txt, dur) {
                    let mut ms = app_c.borrow().markers.clone();
                    if idx < ms.len() && (ms[idx].time - nt).abs() >= 0.005 {
                        ms[idx].time = nt;
                        apply_markers(app_c, ms, false);
                    }
                }
            },
        );

        tbox.append(&minus);
        tbox.append(&entry);
        tbox.append(&plus);
        row.append(&tbox);

        let del = Button::with_label("×");
        del.add_css_class("edit-del");
        del.set_focusable(false);
        del.set_focus_on_click(false);
        sgs.2.add_widget(&del);
        let app_d = app.clone();
        del.connect_clicked(move |_| {
            let mut ms = app_d.borrow().markers.clone();
            if idx < ms.len() {
                ms.remove(idx);
                app_d.borrow_mut().edit_picker_row = None;
                apply_markers(&app_d, ms, true);
            }
        });
        row.append(&del);
        rows_box.append(&row);

        if picker_mode == EditScenePickerMode::GridBadge && picker_row == Some(idx) {
            let grid = gtk4::Grid::new();
            grid.add_css_class("edit-sc-grid");
            grid.set_row_spacing(3);
            grid.set_column_spacing(3);
            grid.set_halign(Align::Start);
            for sc_num in 1..=cap {
                let Some((col, gr_row)) = edit_grid_coords(sc_num) else {
                    continue;
                };
                let selected = m.scene == sc_num;
                let gb = Button::new();
                gb.add_css_class("edit-sc-grid-btn");
                gb.set_focusable(false);
                gb.set_focus_on_click(false);
                gb.set_tooltip_text(Some(&format!("Scene {}", sc_num)));
                let gdot = DrawingArea::new();
                gdot.set_content_width(22);
                gdot.set_content_height(22);
                gdot.set_halign(Align::Center);
                gdot.set_valign(Align::Center);
                gdot.set_draw_func(move |_da, cr, w, h| {
                    icons::draw_numbered_scene_dot(
                        cr,
                        w as f64,
                        h as f64,
                        scene_color(sc_num),
                        sc_num,
                        selected,
                        true,
                    );
                });
                gb.set_child(Some(&gdot));
                let app_g = app.clone();
                gb.connect_clicked(move |_| {
                    let mut ms = app_g.borrow().markers.clone();
                    if idx < ms.len() {
                        ms[idx].scene = sc_num;
                        app_g.borrow_mut().edit_picker_row = None;
                        apply_markers(&app_g, ms, true);
                    }
                });
                grid.attach(&gb, col, gr_row, 1, 1);
            }
            rows_box.append(&grid);
        }
    }
}
