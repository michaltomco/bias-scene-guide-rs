use super::*;

pub(super) fn refresh_edit_btn(a: &App) {
    if let Some(ref b) = a.edit_btn {
        kit::set_state(
            b,
            kit::UiState::Active,
            a.dropdowns.is_pinned(ToolbarDropdown::Edit),
        );
    }
    if let Some(ref ic) = a.edit_icon {
        ic.queue_draw();
    }
}

pub(super) fn refresh_edit_set_bar(a: &App) {
    let (has_set, has_override, diverged) = a.setup_session.edit_set_actions_visibility();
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
    let plan = {
        let mut a_guard = app.borrow_mut();
        let a = &mut *a_guard;
        a.setup_session.reset_active_set_timeline(&mut a.catalog)
    };
    if let Some(ref err) = plan.edit_error {
        eprintln!("{err}");
    }
    execute_setup_plan(app, plan);
}

pub(super) fn promote_active_set_timeline(app: &Rc<RefCell<App>>) {
    let plan = {
        let mut a_guard = app.borrow_mut();
        let a = &mut *a_guard;
        a.setup_session.promote_active_set_timeline(&mut a.catalog)
    };
    if let Some(ref err) = plan.edit_error {
        eprintln!("{err}");
    }
    execute_setup_plan(app, plan);
}

pub(super) fn apply_markers(app: &Rc<RefCell<App>>, new_markers: Vec<Marker>, rebuild: bool) {
    let mut plan = {
        let mut a_guard = app.borrow_mut();
        let a = &mut *a_guard;
        a.setup_session.edit_markers(&mut a.catalog, new_markers)
    };
    if let Some(ref err) = plan.edit_error {
        eprintln!("{err}");
    }
    if !rebuild {
        plan.rebuild_edit_rows = false;
    }
    execute_setup_plan(app, plan);
}

pub(super) fn rebuild_edit_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, sgs, markers, dur, cap, picker_row, song_slug) = {
        let mut a = app.borrow_mut();
        let (Some(rb), Some(sgs)) = (a.edit_rows_box.clone(), a.edit_sgs.clone()) else {
            return;
        };
        let d = if a.pb().duration_s > 0.0 {
            a.pb().duration_s
        } else {
            a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
        };
        let cap = a.active_scene_capacity();
        let ms_len = a.setup_session.markers().len();
        if a.edit_picker_row.map(|r| r >= ms_len).unwrap_or(false)
            || edit_scene_picker_mode(cap) != EditScenePickerMode::GridBadge
        {
            a.edit_picker_row = None;
        }
        (
            rb,
            sgs,
            a.setup_session.markers().to_vec(),
            d,
            cap,
            a.edit_picker_row,
            a.setup_session
                .song()
                .map(|s| s.slug.clone())
                .unwrap_or_default(),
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
                    let app_dot = app.clone();
                    dot.set_draw_func(move |_da, cr, w, h| {
                        let pal = app_dot.borrow().theme_registry.palette();
                        let sidx = (sc_num as usize)
                            .saturating_sub(1)
                            .min(pal.scenes.len().saturating_sub(1));
                        icons::draw_scene_semaphore_dot(
                            cr,
                            w as f64,
                            h as f64,
                            pal.scenes[sidx],
                            pal.on_scenes[sidx],
                            selected,
                            true,
                        );
                    });
                    sb.set_child(Some(&dot));
                    let app_c = app.clone();
                    sb.connect_clicked(move |_| {
                        let mut ms = app_c.borrow().setup_session.markers().to_vec();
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
        minus.set_halign(Align::Center);
        minus.set_valign(Align::Center);
        minus.set_focusable(false);
        minus.set_focus_on_click(false);
        let entry = Entry::new();
        entry.add_css_class("edit-time");
        entry.set_hexpand(true);
        EditableExt::set_alignment(&entry, 0.5);
        entry.set_text(&fmt_time_cs(m.time));
        let plus = Button::with_label("+");
        plus.add_css_class("loop-nudge");
        plus.set_halign(Align::Center);
        plus.set_valign(Align::Center);
        plus.set_focusable(false);
        plus.set_focus_on_click(false);

        let entry_m = entry.clone();
        let app_m = app.clone();
        attach_hold_repeat(
            &minus,
            Rc::new(move || {
                let mut ms = app_m.borrow().setup_session.markers().to_vec();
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
                let mut ms = app_p.borrow().setup_session.markers().to_vec();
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
                let mut ms = app_e.borrow().setup_session.markers().to_vec();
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
                        a.setup_session.song().map(|s| s.slug.as_str()),
                        &row_song_slug,
                        a.setup_session.markers().get(idx),
                        orig_time,
                        orig_scene,
                    )
                };
                if !should_commit {
                    return;
                }
                if let Some(nt) = parse_time(txt, dur) {
                    let mut ms = app_c.borrow().setup_session.markers().to_vec();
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
            let mut ms = app_d.borrow().setup_session.markers().to_vec();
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
                    let mut ms = app_g.borrow().setup_session.markers().to_vec();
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

pub(super) fn build_edit_drawer(app: &Rc<RefCell<App>>, edit_btn: &Button) {
    // Edit drawer (15 rows before scrolling)
    let edit_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    edit_drawer.add_css_class("edit-drawer");
    edit_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Edit, edit_btn, &edit_drawer);
    let ctx = app.borrow().kit_ctx();
    let edit_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_ctrl_row.set_valign(Align::Center);
    let edit_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    edit_spacer.set_hexpand(true);
    edit_ctrl_row.append(&edit_spacer);
    let auto_btn = Button::new();
    kit::add_class(&auto_btn, kit::UiClass::BtnFlatIcon);
    auto_btn.set_halign(Align::End);
    auto_btn.set_valign(Align::Center);
    auto_btn.set_focusable(false);
    auto_btn.set_focus_on_click(false);
    auto_btn.set_sensitive(!app.borrow().setup_session.markers().is_empty());
    ctx.register_help(
        &auto_btn,
        kit::HelpSpec {
            title: "Auto-switch scenes",
            shortcut: Some("Alt+M"),
            body: Some("Automatically switch BIAS FX 2 scenes during playback"),
        },
    );
    let auto_icon = DrawingArea::new();
    auto_icon.set_content_width(16);
    auto_icon.set_content_height(16);
    auto_icon.set_halign(Align::Center);
    auto_icon.set_valign(Align::Center);
    let app_ai = app.clone();
    auto_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_ai.borrow();
        let act = a.setup_session.auto_switch();
        let pal = a.theme_registry.palette();
        icons::draw_ui_icon(cr, w as f64, h as f64, icons::UiIcon::Power, &pal, act);
    });
    ctx.registry.register_area(&auto_icon);
    auto_btn.set_child(Some(&auto_icon));
    let app_ac = app.clone();
    auto_btn.connect_clicked(move |_| toggle_auto(&app_ac));
    edit_ctrl_row.append(&auto_btn);
    edit_drawer.append(&edit_ctrl_row);

    let edit_set_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_set_bar.add_css_class("edit-set-bar");
    edit_set_bar.set_halign(Align::Center);
    edit_set_bar.set_visible(false);
    let edit_reset_btn = Button::with_label("Reset to Song default");
    edit_reset_btn.add_css_class("edit-set-action");
    edit_reset_btn.set_focusable(false);
    edit_reset_btn.set_focus_on_click(false);
    edit_reset_btn.set_tooltip_text(Some(
        "Discard this Preset Set's timeline override and restore the Song default",
    ));
    let app_rst = app.clone();
    edit_reset_btn.connect_clicked(move |_| {
        reset_active_set_timeline(&app_rst);
    });
    let edit_promote_btn = Button::with_label("Save as Song default");
    edit_promote_btn.add_css_class("edit-set-promote");
    edit_promote_btn.set_focusable(false);
    edit_promote_btn.set_focus_on_click(false);
    edit_promote_btn.set_visible(false);
    edit_promote_btn.set_tooltip_text(Some(
        "Promote this Preset Set's timeline to become the Song's official default",
    ));
    let app_prm = app.clone();
    edit_promote_btn.connect_clicked(move |_| {
        promote_active_set_timeline(&app_prm);
    });
    edit_set_bar.append(&edit_reset_btn);
    edit_set_bar.append(&edit_promote_btn);
    edit_drawer.append(&edit_set_bar);
    let edit_err_lbl = Label::builder()
        .label("")
        .xalign(0.5)
        .wrap(true)
        .visible(false)
        .build();
    edit_err_lbl.add_css_class("pset-err-lbl");
    edit_drawer.append(&edit_err_lbl);
    let sg_ord = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_sc = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_del = SizeGroup::new(SizeGroupMode::Horizontal);
    let ehdr = gtk4::Box::new(Orientation::Horizontal, 5);
    ehdr.set_margin_end(12);
    let o_h = Label::builder().label("#").xalign(1.0).build();
    o_h.add_css_class("edit-hdr");
    o_h.set_size_request(20, -1);
    sg_ord.add_widget(&o_h);
    ehdr.append(&o_h);
    let s_h = Label::builder().label("SCENE").xalign(0.5).build();
    s_h.add_css_class("edit-hdr");
    s_h.set_size_request(90, -1);
    sg_sc.add_widget(&s_h);
    ehdr.append(&s_h);
    let t_h = Label::builder()
        .label("TIME")
        .xalign(0.5)
        .hexpand(true)
        .build();
    t_h.add_css_class("edit-hdr");
    ehdr.append(&t_h);
    let dsp = gtk4::Box::new(Orientation::Horizontal, 0);
    dsp.set_size_request(22, -1);
    sg_del.add_widget(&dsp);
    ehdr.append(&dsp);
    edit_drawer.append(&ehdr);
    let edit_scroll = ScrolledWindow::new();
    edit_scroll.add_css_class("edit-scroll");
    edit_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    edit_scroll.set_overlay_scrolling(true);
    edit_scroll.set_kinetic_scrolling(false);
    edit_scroll.set_propagate_natural_height(true);
    edit_scroll.set_max_content_height(460);
    edit_scroll.set_focusable(false);
    let edit_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    edit_rows_box.set_margin_end(12);
    edit_scroll.set_child(Some(&edit_rows_box));
    edit_drawer.append(&edit_scroll);
    let add_btn = Button::with_label("+");
    add_btn.add_css_class("edit-add");
    add_btn.set_focusable(false);
    add_btn.set_focus_on_click(false);
    let app_add = app.clone();
    add_btn.connect_clicked(move |_| {
        let mut ms = app_add.borrow().setup_session.markers().to_vec();
        let cur = (app_add.borrow().pb().position_s * 100.0).round() / 100.0;
        ms.push(Marker {
            time: cur,
            scene: 1,
            label: "Scene 1".to_string(),
        });
        apply_markers(&app_add, ms, true);
    });
    edit_drawer.append(&add_btn);

    let mut a = app.borrow_mut();
    a.auto_btn = Some(auto_btn);
    a.auto_icon = Some(auto_icon);
    a.edit_drawer = Some(edit_drawer);
    a.edit_scroll = Some(edit_scroll);
    a.edit_rows_box = Some(edit_rows_box);
    a.edit_sgs = Some((sg_ord, sg_sc, sg_del));
    a.edit_set_bar = Some(edit_set_bar);
    a.edit_reset_btn = Some(edit_reset_btn);
    a.edit_promote_btn = Some(edit_promote_btn);
    a.edit_err_lbl = Some(edit_err_lbl);
}
