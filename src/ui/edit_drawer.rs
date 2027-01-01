use super::*;

pub(super) fn refresh_edit_btn(a: &App) {
    if let Some(s) = shell::try_ui_shell() {
        kit::set_state(
            &s.transport.edit_btn,
            kit::UiState::Active,
            a.core.dropdowns.is_pinned(OverlayId::Edit),
        );
        s.transport.edit_icon.queue_draw();
    }
}

pub(super) fn refresh_edit_set_bar(a: &App) {
    let (has_set, has_override, diverged) = a.core.setup_session.edit_set_actions_visibility();
    let (show_reset, show_promote) = edit_set_actions_visibility(has_set, diverged);
    if let Some(s) = shell::try_ui_shell() {
        s.edit.set_bar.set_visible(show_reset);
        s.edit.reset_btn.set_visible(show_reset);
        s.edit.reset_btn.set_sensitive(has_override || diverged);
        s.edit.promote_btn.set_visible(show_promote);
    }
}

pub(super) fn set_edit_error(_a: &App, msg: Option<&str>) {
    if let Some(s) = shell::try_ui_shell() {
        let lbl = &s.edit.err_lbl;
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
        a.core
            .setup_session
            .reset_active_set_timeline(&mut a.core.catalog)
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
        a.core
            .setup_session
            .promote_active_set_timeline(&mut a.core.catalog)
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
        a.core
            .setup_session
            .edit_markers(&mut a.core.catalog, new_markers)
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
    let (rows_box, sgs, markers, dur, cap, picker_row, song_slug, ctx) = {
        let mut a = app.borrow_mut();
        let Some(s) = shell::try_ui_shell() else {
            return;
        };
        let (rb, sgs) = (s.edit.rows_box.clone(), s.edit.sgs.clone());
        let d = if a.pb().duration_s > 0.0 {
            a.pb().duration_s
        } else {
            a.core
                .setup_session
                .song()
                .map(|s| s.duration)
                .unwrap_or(0.0)
        };
        let cap = a.active_scene_capacity();
        let ms_len = a.core.setup_session.markers().len();
        if a.edit_picker_row.map(|r| r >= ms_len).unwrap_or(false)
            || edit_scene_picker_mode(cap) != EditScenePickerMode::GridBadge
        {
            a.edit_picker_row = None;
        }
        (
            rb,
            sgs,
            a.core.setup_session.markers().to_vec(),
            d,
            cap,
            a.edit_picker_row,
            a.core
                .setup_session
                .song()
                .map(|s| s.slug.clone())
                .unwrap_or_default(),
            a.kit_ctx(),
        )
    };
    clear_box(&rows_box);
    if markers.is_empty() {
        let empty = Label::builder()
            .label("No scene switches yet")
            .xalign(0.5)
            .hexpand(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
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
        kit::add_class(&ord, kit::UiClass::TextMono);
        kit::add_class(&ord, kit::UiClass::TextMuted);
        ord.set_size_request(20, -1);
        sgs.0.add_widget(&ord);
        row.append(&ord);

        let sc_grp = gtk4::Box::new(Orientation::Horizontal, 2);
        sc_grp.set_valign(Align::Center);
        sgs.1.add_widget(&sc_grp);
        match picker_mode {
            EditScenePickerMode::InlineDots => {
                for sc_num in 1..=4 {
                    let selected = m.scene == sc_num;
                    let sb = Button::new();
                    kit::add_class(&sb, kit::UiClass::MixBtn);
                    kit::set_state(&sb, kit::UiState::Compact, true);
                    sb.set_halign(Align::Center);
                    sb.set_valign(Align::Center);
                    sb.set_focusable(false);
                    sb.set_focus_on_click(false);
                    sb.update_property(&[gtk4::accessible::Property::Label(&format!(
                        "Scene {sc_num}"
                    ))]);
                    let dot = DrawingArea::new();
                    dot.set_content_width(20);
                    dot.set_content_height(20);
                    dot.set_halign(Align::Center);
                    dot.set_valign(Align::Center);
                    let app_dot = app.clone();
                    dot.set_draw_func(move |_da, cr, w, h| {
                        let pal = shell::try_ui_shell()
                            .map(|s| s.theme_registry.palette())
                            .unwrap_or_else(|| {
                                crate::theme::resolve_palette(app_dot.borrow().theme_mode).0
                            });
                        let sidx = (sc_num as usize)
                            .saturating_sub(1)
                            .min(pal.scenes.len().saturating_sub(1));
                        icons::draw_scene_semaphore_dot(
                            cr,
                            w as f64,
                            h as f64,
                            pal.scenes[sidx],
                            selected,
                            true,
                        );
                    });
                    ctx.registry.register_area(&dot);
                    sb.set_child(Some(&dot));
                    let app_c = app.clone();
                    sb.connect_clicked(move |_| {
                        let mut ms = app_c.borrow().core.setup_session.markers().to_vec();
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
                kit::add_class(&badge, kit::UiClass::BtnAction);
                kit::set_state(&badge, kit::UiState::Active, is_open);
                badge.set_focusable(false);
                badge.set_focus_on_click(false);
                badge.update_property(&[gtk4::accessible::Property::Label(&format!(
                    "Scene {sc_cur}, choose 1 to {cap}"
                ))]);
                let inner = gtk4::Box::new(Orientation::Horizontal, 2);
                inner.set_halign(Align::Center);
                inner.set_valign(Align::Center);
                let dot = DrawingArea::new();
                dot.set_content_width(20);
                dot.set_content_height(20);
                dot.set_halign(Align::Center);
                dot.set_valign(Align::Center);
                let app_dot = app.clone();
                dot.set_draw_func(move |_da, cr, w, h| {
                    let pal = shell::try_ui_shell()
                        .map(|s| s.theme_registry.palette())
                        .unwrap_or_else(|| {
                            crate::theme::resolve_palette(app_dot.borrow().theme_mode).0
                        });
                    icons::draw_numbered_scene_dot(
                        cr,
                        w as f64,
                        h as f64,
                        pal.scene_colors(sc_cur as u8),
                        sc_cur,
                        true,
                        true,
                    );
                });
                ctx.registry.register_area(&dot);
                let chev = kit::IconView::new(
                    if is_open {
                        icons::UiIcon::Up
                    } else {
                        icons::UiIcon::Down
                    },
                    10,
                    &ctx.registry,
                );
                chev.set_active(is_open);
                inner.append(&dot);
                inner.append(&chev.area);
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
        let minus_ib = kit::icon_btn(
            icons::UiIcon::Minus,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Nudge timestamp earlier",
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        let minus = minus_ib.button;
        kit::set_state(&minus, kit::UiState::Compact, true);
        minus.set_valign(Align::Center);
        minus.set_focusable(false);
        minus.set_focus_on_click(false);
        let entry = Entry::new();
        kit::add_class(&entry, kit::UiClass::Input);
        kit::add_class(&entry, kit::UiClass::TextMono);
        entry.set_hexpand(true);
        entry.set_width_chars(8);
        EditableExt::set_alignment(&entry, 0.5);
        entry.set_text(&fmt_time_cs(m.time));
        let plus_ib = kit::icon_btn(
            icons::UiIcon::Plus,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Nudge timestamp later",
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        let plus = plus_ib.button;
        kit::set_state(&plus, kit::UiState::Compact, true);
        plus.set_valign(Align::Center);
        plus.set_focusable(false);
        plus.set_focus_on_click(false);

        let entry_m = entry.clone();
        let app_m = app.clone();
        attach_hold_repeat(
            &minus,
            Rc::new(move || {
                let mut ms = app_m.borrow().core.setup_session.markers().to_vec();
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
            |a| a.core.dropdowns.is_open(OverlayId::Edit),
        );
        let entry_p = entry.clone();
        let app_p = app.clone();
        attach_hold_repeat(
            &plus,
            Rc::new(move || {
                let mut ms = app_p.borrow().core.setup_session.markers().to_vec();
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
            |a| a.core.dropdowns.is_open(OverlayId::Edit),
        );

        let app_e = app.clone();
        entry.connect_activate(move |e| {
            if let Some(nt) = parse_time(&e.text(), dur) {
                let mut ms = app_e.borrow().core.setup_session.markers().to_vec();
                if idx < ms.len() {
                    ms[idx].time = nt;
                    apply_markers(&app_e, ms, true);
                }
            }
            let win = shell::try_ui_shell()
                .expect("UiShell installed")
                .win
                .clone();
            RootExt::set_focus(&win, None::<&Widget>);
            notify_dropdown_focus_leave(&app_e, OverlayId::Edit);
        });
        let orig_time = m.time;
        let orig_scene = m.scene;
        let row_song_slug = song_slug.clone();
        connect_dropdown_entry_focus_leave(&entry, app, OverlayId::Edit, move |app_c, txt| {
            let should_commit = {
                let a = app_c.borrow();
                should_commit_edit_marker_focus_leave(
                    a.core.dropdowns.is_open(OverlayId::Edit),
                    a.core.setup_session.song().map(|s| s.slug.as_str()),
                    &row_song_slug,
                    a.core.setup_session.markers().get(idx),
                    orig_time,
                    orig_scene,
                )
            };
            if !should_commit {
                return;
            }
            if let Some(nt) = parse_time(txt, dur) {
                let mut ms = app_c.borrow().core.setup_session.markers().to_vec();
                if idx < ms.len() && (ms[idx].time - nt).abs() >= 0.005 {
                    ms[idx].time = nt;
                    apply_markers(app_c, ms, false);
                }
            }
        });

        tbox.append(&minus);
        tbox.append(&entry);
        tbox.append(&plus);
        row.append(&tbox);

        let del_ib = kit::icon_btn(
            icons::UiIcon::Close,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Remove scene switch",
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        let del = del_ib.button;
        kit::set_state(&del, kit::UiState::Compact, true);
        del.set_valign(Align::Center);
        del.set_focusable(false);
        del.set_focus_on_click(false);
        sgs.2.add_widget(&del);
        let app_d = app.clone();
        del.connect_clicked(move |_| {
            let mut ms = app_d.borrow().core.setup_session.markers().to_vec();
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
            kit::add_class(&grid, kit::UiClass::Card);
            grid.set_row_spacing(3);
            grid.set_column_spacing(3);
            grid.set_margin_start(25);
            grid.set_halign(Align::Start);
            for sc_num in 1..=cap {
                let Some((col, gr_row)) = edit_grid_coords(sc_num) else {
                    continue;
                };
                let selected = m.scene == sc_num;
                let gb = Button::new();
                kit::add_class(&gb, kit::UiClass::MixBtn);
                kit::set_state(&gb, kit::UiState::Compact, true);
                gb.set_halign(Align::Center);
                gb.set_valign(Align::Center);
                gb.set_focusable(false);
                gb.set_focus_on_click(false);
                gb.update_property(&[gtk4::accessible::Property::Label(&format!(
                    "Scene {sc_num}"
                ))]);
                let gdot = DrawingArea::new();
                gdot.set_content_width(22);
                gdot.set_content_height(22);
                gdot.set_halign(Align::Center);
                gdot.set_valign(Align::Center);
                let app_gdot = app.clone();
                gdot.set_draw_func(move |_da, cr, w, h| {
                    let pal = shell::try_ui_shell()
                        .map(|s| s.theme_registry.palette())
                        .unwrap_or_else(|| {
                            crate::theme::resolve_palette(app_gdot.borrow().theme_mode).0
                        });
                    icons::draw_numbered_scene_dot(
                        cr,
                        w as f64,
                        h as f64,
                        pal.scene_colors(sc_num as u8),
                        sc_num,
                        selected,
                        true,
                    );
                });
                ctx.registry.register_area(&gdot);
                gb.set_child(Some(&gdot));
                let app_g = app.clone();
                gb.connect_clicked(move |_| {
                    let mut ms = app_g.borrow().core.setup_session.markers().to_vec();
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

pub(super) struct EditDrawerView {
    pub(super) auto_btn: Button,
    pub(super) auto_icon: kit::IconView,
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
    pub(super) rows_box: gtk4::Box,
    pub(super) sgs: (SizeGroup, SizeGroup, SizeGroup),
    pub(super) set_bar: gtk4::Box,
    pub(super) reset_btn: Button,
    pub(super) promote_btn: Button,
    pub(super) err_lbl: Label,
}

pub(super) fn build_edit_drawer(app: &Rc<RefCell<App>>, edit_btn: &Button) -> EditDrawerView {
    let frame = kit::popover_frame(DropdownAlign::End, OverlayId::Edit.spec().width);
    let edit_drawer = frame.root.clone();
    edit_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Edit, edit_btn, &edit_drawer);
    let ctx = app.borrow().kit_ctx();

    // Zone 1: right-aligned Auto-Switch power toggle (matching toolbar anchor side)
    let edit_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_ctrl_row.set_valign(Align::Center);
    let edit_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    edit_spacer.set_hexpand(true);
    edit_ctrl_row.append(&edit_spacer);
    let auto_ib = kit::icon_btn(
        icons::UiIcon::Power,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Automatic scene switching",
            shortcut: Some("Alt+M"),
            body: Some("Automatically switch BIAS FX 2 scenes during playback"),
        },
        &ctx,
    );
    let auto_btn = auto_ib.button;
    let auto_icon = auto_ib.icon;
    auto_btn.set_halign(Align::End);
    auto_btn.set_valign(Align::Center);
    auto_btn.set_focusable(false);
    auto_btn.set_focus_on_click(false);
    auto_btn.set_sensitive(!app.borrow().core.setup_session.markers().is_empty());
    let app_ac = app.clone();
    auto_btn.connect_clicked(move |_| toggle_auto(&app_ac));
    edit_ctrl_row.append(&auto_btn);
    frame.zone_1.append(&edit_ctrl_row);

    let edit_err_lbl = Label::builder()
        .label("")
        .xalign(0.5)
        .wrap(true)
        .visible(false)
        .build();
    kit::add_class(&edit_err_lbl, kit::UiClass::Banner);
    kit::set_state(&edit_err_lbl, kit::UiState::Danger, true);
    frame.zone_1.append(&edit_err_lbl);

    // Zone 2: Scene Change Timestamp rows + full-width `+` button
    let sg_ord = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_sc = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_del = SizeGroup::new(SizeGroupMode::Horizontal);
    let ehdr = gtk4::Box::new(Orientation::Horizontal, 5);
    ehdr.set_margin_end(12);
    let o_h = Label::builder().label("#").xalign(1.0).build();
    kit::add_class(&o_h, kit::UiClass::TextMicro);
    o_h.set_size_request(20, -1);
    sg_ord.add_widget(&o_h);
    ehdr.append(&o_h);
    let s_h = Label::builder().label("SCENE").xalign(0.5).build();
    kit::add_class(&s_h, kit::UiClass::TextMicro);
    s_h.set_size_request(90, -1);
    sg_sc.add_widget(&s_h);
    ehdr.append(&s_h);
    let t_h = Label::builder()
        .label("TIME")
        .xalign(0.5)
        .hexpand(true)
        .build();
    kit::add_class(&t_h, kit::UiClass::TextMicro);
    ehdr.append(&t_h);
    let dsp = gtk4::Box::new(Orientation::Horizontal, 0);
    dsp.set_size_request(18, -1);
    sg_del.add_widget(&dsp);
    ehdr.append(&dsp);
    frame.zone_2.append(&ehdr);

    let edit_scroll = ScrolledWindow::new();
    edit_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    edit_scroll.set_overlay_scrolling(true);
    edit_scroll.set_kinetic_scrolling(false);
    edit_scroll.set_propagate_natural_height(true);
    if let Some((_, max_h)) = OverlayId::Edit.spec().scroll_bounds {
        edit_scroll.set_max_content_height(max_h);
    }
    edit_scroll.set_focusable(false);
    let edit_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    edit_rows_box.set_margin_end(12);
    edit_scroll.set_child(Some(&edit_rows_box));
    frame.zone_2.append(&edit_scroll);

    let add_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::Action,
        kit::HelpSpec {
            title: "Add scene switch",
            shortcut: None,
            body: Some("Insert a scene switch at the current playhead"),
        },
        &ctx,
    );
    let add_btn = add_ib.button;
    add_btn.set_hexpand(true);
    add_btn.set_halign(Align::Fill);
    add_btn.set_focusable(false);
    add_btn.set_focus_on_click(false);
    let app_add = app.clone();
    add_btn.connect_clicked(move |_| {
        let mut ms = app_add.borrow().core.setup_session.markers().to_vec();
        let cur = (app_add.borrow().pb().position_s * 100.0).round() / 100.0;
        ms.push(Marker {
            time: cur,
            scene: 1,
            label: "Scene 1".to_string(),
        });
        apply_markers(&app_add, ms, true);
    });
    frame.zone_2.append(&add_btn);

    // Zone 3 (bottom, behind hairline Divider): Reset Default / Save Default
    let edit_set_bar = gtk4::Box::new(Orientation::Vertical, 6);
    edit_set_bar.set_visible(false);
    let z3_div = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&z3_div, kit::UiClass::Divider);
    edit_set_bar.append(&z3_div);

    let edit_set_row = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_set_row.set_halign(Align::Center);
    let edit_reset_btn = kit::action_btn(
        "Reset Default",
        None,
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Reset Default",
            shortcut: None,
            body: Some("Discard this Preset Set timeline override and restore the Song default"),
        }),
        &ctx,
    );
    edit_reset_btn.set_focusable(false);
    edit_reset_btn.set_focus_on_click(false);
    let app_rst = app.clone();
    edit_reset_btn.connect_clicked(move |_| {
        reset_active_set_timeline(&app_rst);
    });
    let edit_promote_btn = kit::action_btn(
        "Save Default",
        None,
        kit::ButtonVariant::Primary,
        Some(kit::HelpSpec {
            title: "Save Default",
            shortcut: None,
            body: Some("Save this Preset Set timeline as the Song default"),
        }),
        &ctx,
    );
    edit_promote_btn.set_focusable(false);
    edit_promote_btn.set_focus_on_click(false);
    edit_promote_btn.set_visible(false);
    let app_prm = app.clone();
    edit_promote_btn.connect_clicked(move |_| {
        promote_active_set_timeline(&app_prm);
    });
    edit_set_row.append(&edit_reset_btn);
    edit_set_row.append(&edit_promote_btn);
    edit_set_bar.append(&edit_set_row);
    frame.zone_2.append(&edit_set_bar);

    EditDrawerView {
        auto_btn,
        auto_icon,
        drawer: edit_drawer,
        scroll: edit_scroll,
        rows_box: edit_rows_box,
        sgs: (sg_ord, sg_sc, sg_del),
        set_bar: edit_set_bar,
        reset_btn: edit_reset_btn,
        promote_btn: edit_promote_btn,
        err_lbl: edit_err_lbl,
    }
}
