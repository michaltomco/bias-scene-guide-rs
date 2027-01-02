use super::*;

// ---------------------------------------------------------------------------
// Practice Hub -> `Routines` Pane CRUD + SheetFrame push-view item adder
// ---------------------------------------------------------------------------

pub(in crate::ui) fn build_routines_pane(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let pane = gtk4::Box::new(Orientation::Vertical, 8);
    pane.set_visible(false);

    // Top bar: New routine input + [+] (Cue Chime lives solely in App Settings).
    let top_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let name_entry = Entry::new();
    name_entry.set_placeholder_text(Some("New routine…"));
    kit::add_class(&name_entry, kit::UiClass::Input);
    name_entry.set_hexpand(true);
    let app_chg = app.clone();
    name_entry.connect_changed(move |ent| {
        app_chg.borrow_mut().routines.new_routine_draft = ent.text().to_string();
    });
    let app_act = app.clone();
    name_entry.connect_activate(move |_| create_routine_from_draft(&app_act));

    let add_btn = kit::icon_btn(
        crate::icons::UiIcon::Plus,
        kit::ButtonVariant::Primary,
        kit::HelpSpec {
            title: "Create Routine",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    add_btn.icon.set_active(true);
    add_btn.button.set_size_request(28, 28);
    add_btn.button.set_focusable(false);
    add_btn.button.set_focus_on_click(false);
    let app_ad = app.clone();
    add_btn
        .button
        .connect_clicked(move |_| create_routine_from_draft(&app_ad));

    top_row.append(&name_entry);
    top_row.append(&add_btn.button);
    pane.append(&top_row);

    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&error_lbl, kit::UiClass::Banner);
    kit::set_tone(&error_lbl, kit::Tone::Danger);
    error_lbl.set_visible(false);
    pane.append(&error_lbl);

    // Scroll is owned by the parent SheetFrame (no nested ScrolledWindow).
    let rows_box = gtk4::Box::new(Orientation::Vertical, 6);
    pane.append(&rows_box);

    if let Some(sw) = shell::ui_widgets() {
        let mut w = sw.routines.borrow_mut();
        w.pane = Some(pane.clone());
        w.error_lbl = Some(error_lbl);
        w.rows_box = Some(rows_box);
        w.new_name_entry = Some(name_entry);
    }
    pane
}

fn create_routine_from_draft(app: &Rc<RefCell<App>>) {
    let name = app.borrow().routines.new_routine_draft.trim().to_string();
    if name.is_empty() {
        return;
    }
    {
        let mut a = app.borrow_mut();
        let id = a.core.routines.routine_store.create(&name).id.clone();
        a.routines.expanded_routine_id = Some(id.clone());
        a.core.routines.last_routine_id = id;
        a.routines.new_routine_draft.clear();
        persist_routines_app(&mut a);
    }
    if let Some(sw) = shell::ui_widgets()
        && let Some(ref ent) = sw.routines.borrow().new_name_entry
    {
        ent.set_text("");
    }
    schedule_prefs_save(app, false);
    rebuild_routines_pane(app);
}

fn commit_routine_rename(app: &Rc<RefCell<App>>, routine_id: &str, raw: &str, current: &str) {
    let Some(next_name) = resolve_commit_name(raw, current) else {
        return;
    };
    let changed = {
        let mut a = app.borrow_mut();
        let ok = a.core.routines.routine_store.rename(routine_id, &next_name);
        if ok {
            persist_routines_app(&mut a);
        }
        ok
    };
    if changed {
        rebuild_routines_pane(app);
    }
}

fn commit_item_note(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    item_id: &str,
    raw: &str,
    current: &str,
) {
    let Some(next_note) = resolve_commit_note(raw, current) else {
        return;
    };
    let rid = routine_id.to_string();
    let iid = item_id.to_string();
    mutate_routine_and_sync(app, routine_id, move |store| {
        store.update_item(
            &rid,
            &iid,
            RoutineItemPatch {
                target_duration_s: None,
                note: Some(next_note),
                preset_override: None,
                start_ramp: None,
            },
        );
    });
}

fn commit_item_duration(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    item_id: &str,
    raw: &str,
    current: Option<u32>,
) {
    let Some(next_dur) = resolve_commit_duration(raw, current) else {
        return;
    };
    let rid = routine_id.to_string();
    let iid = item_id.to_string();
    mutate_routine_and_sync(app, routine_id, move |store| {
        store.update_item(
            &rid,
            &iid,
            RoutineItemPatch {
                target_duration_s: Some(next_dur),
                note: None,
                preset_override: None,
                start_ramp: None,
            },
        );
    });
}

pub(in crate::ui) fn rebuild_routines_pane(app: &Rc<RefCell<App>>) {
    let (rows_box, error_lbl) = {
        let Some(sw) = shell::ui_widgets() else {
            return;
        };
        let w = sw.routines.borrow();
        let Some(rb) = w.rows_box.clone() else {
            return;
        };
        (rb, w.error_lbl.clone())
    };
    let (ctx, routines, expanded_id, err_msg) = {
        let a = app.borrow();
        (
            a.kit_ctx(),
            a.core.routines.routine_store.all().to_vec(),
            a.routines.expanded_routine_id.clone(),
            a.routines.error_msg.clone(),
        )
    };
    if let Some(lbl) = error_lbl {
        if let Some(m) = err_msg {
            lbl.set_text(&m);
            lbl.set_visible(true);
        } else {
            lbl.set_text("");
            lbl.set_visible(false);
        }
    }
    clear_box(&rows_box);

    if routines.is_empty() {
        let empty = Label::builder()
            .label("No Practice Routines yet — create one above to queue Songs, Loops, and Licks.")
            .xalign(0.5)
            .wrap(true)
            .hexpand(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        rows_box.append(&empty);
        return;
    }

    for rt in &routines {
        let is_expanded = expanded_id.as_deref() == Some(rt.id.as_str());
        let card = gtk4::Box::new(Orientation::Vertical, 6);
        kit::add_class(&card, kit::UiClass::Card);

        // Header row: expand toggle + Start icon button
        let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
        let toggle = Button::new();
        kit::add_class(&toggle, kit::UiClass::BtnGhost);
        toggle.set_hexpand(true);
        toggle.set_focusable(false);
        toggle.set_focus_on_click(false);
        let hi = gtk4::Box::new(Orientation::Vertical, 1);
        let top_h = gtk4::Box::new(Orientation::Horizontal, 6);
        let chev = kit::IconView::new(
            if is_expanded {
                crate::icons::UiIcon::ChevronDown
            } else {
                crate::icons::UiIcon::ChevronRight
            },
            14,
            &ctx.registry,
        );
        let name_lbl = Label::builder()
            .label(&rt.name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&name_lbl, kit::UiClass::TextTitle);
        top_h.append(&chev.area);
        top_h.append(&name_lbl);
        let missing_count = count_missing_items(&app.borrow(), &rt.items);
        if missing_count > 0 {
            let mb = kit::pill_label(
                &format!("{missing_count} missing"),
                kit::Tone::Danger,
                None,
                &ctx,
            );
            top_h.append(&mb);
        }
        let meta_lbl = Label::builder()
            .label(format_routine_meta(&rt.items))
            .xalign(0.0)
            .build();
        kit::add_class(&meta_lbl, kit::UiClass::TextMono);
        hi.append(&top_h);
        hi.append(&meta_lbl);
        toggle.set_child(Some(&hi));
        let app_tg = app.clone();
        let rid_tg = rt.id.clone();
        toggle.connect_clicked(move |_| {
            {
                let mut a = app_tg.borrow_mut();
                if a.routines.expanded_routine_id.as_deref() == Some(rid_tg.as_str()) {
                    a.routines.expanded_routine_id = None;
                } else {
                    a.routines.expanded_routine_id = Some(rid_tg.clone());
                }
            }
            rebuild_routines_pane(&app_tg);
        });

        let start_ib = kit::icon_btn(
            crate::icons::UiIcon::Play { playing: false },
            kit::ButtonVariant::Primary,
            kit::HelpSpec {
                title: "Start Routine",
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        start_ib.icon.set_active(true);
        start_ib.button.set_size_request(28, 28);
        start_ib.button.set_sensitive(!rt.items.is_empty());
        start_ib.button.set_focusable(false);
        start_ib.button.set_focus_on_click(false);
        let app_st = app.clone();
        let rid_st = rt.id.clone();
        start_ib
            .button
            .connect_clicked(move |_| start_routine_by_id(&app_st, &rid_st));

        hdr.append(&toggle);
        hdr.append(&start_ib.button);
        card.append(&hdr);

        if is_expanded {
            let sep = gtk4::Separator::new(Orientation::Horizontal);
            kit::add_class(&sep, kit::UiClass::Divider);
            card.append(&sep);

            let body = gtk4::Box::new(Orientation::Vertical, 6);

            // Inline rename (commits on Enter + blur) + Copy + two-step Delete
            let rename_row = gtk4::Box::new(Orientation::Horizontal, 4);
            let rename_entry = Entry::new();
            kit::add_class(&rename_entry, kit::UiClass::Input);
            rename_entry.set_hexpand(true);
            rename_entry.set_text(&rt.name);
            rename_entry.set_placeholder_text(Some("Routine name…"));
            let app_rn = app.clone();
            let rid_rn = rt.id.clone();
            let cur_rn = rt.name.clone();
            rename_entry.connect_activate(move |ent| {
                commit_routine_rename(&app_rn, &rid_rn, &ent.text(), &cur_rn);
            });
            let rn_focus = EventControllerFocus::new();
            let app_rf = app.clone();
            let rid_rf = rt.id.clone();
            let cur_rf = rt.name.clone();
            let ent_rf = rename_entry.clone();
            rn_focus.connect_leave(move |_| {
                commit_routine_rename(&app_rf, &rid_rf, &ent_rf.text(), &cur_rf);
            });
            rename_entry.add_controller(rn_focus);

            let dup_btn = kit::action_btn(
                "Copy",
                None,
                kit::ButtonVariant::Ghost,
                Some(kit::HelpSpec {
                    title: "Duplicate Routine",
                    shortcut: None,
                    body: None,
                }),
                &ctx,
            );
            dup_btn.set_focusable(false);
            dup_btn.set_focus_on_click(false);
            let app_dp = app.clone();
            let rid_dp = rt.id.clone();
            dup_btn.connect_clicked(move |_| {
                {
                    let mut a = app_dp.borrow_mut();
                    if let Some(copy_id) = a
                        .core
                        .routines
                        .routine_store
                        .duplicate(&rid_dp)
                        .map(|r| r.id.clone())
                    {
                        a.routines.expanded_routine_id = Some(copy_id);
                        persist_routines_app(&mut a);
                    }
                }
                rebuild_routines_pane(&app_dp);
            });

            let app_dl = app.clone();
            let rid_dl = rt.id.clone();
            let del_cb = kit::confirm_btn(
                "Delete",
                "Confirm?",
                Some(crate::icons::UiIcon::Trash),
                Some(kit::HelpSpec {
                    title: "Delete Routine",
                    shortcut: None,
                    body: None,
                }),
                &ctx,
                move || {
                    {
                        let mut a = app_dl.borrow_mut();
                        a.core.routines.routine_store.delete(&rid_dl);
                        if a.routines.expanded_routine_id.as_deref() == Some(rid_dl.as_str()) {
                            a.routines.expanded_routine_id = None;
                        }
                        if a.routines.adder_open_for_id.as_deref() == Some(rid_dl.as_str()) {
                            a.routines.adder_open_for_id = None;
                        }
                        persist_routines_app(&mut a);
                    }
                    rebuild_routines_pane(&app_dl);
                },
            );
            del_cb.button.set_focusable(false);
            del_cb.button.set_focus_on_click(false);

            rename_row.append(&rename_entry);
            rename_row.append(&dup_btn);
            rename_row.append(&del_cb.button);
            body.append(&rename_row);

            let count = rt.items.len();
            for (idx, item) in rt.items.iter().enumerate() {
                let (title, is_missing) = match resolve_routine_target(
                    &app.borrow(),
                    &item.target,
                    item.fallback_title.as_deref(),
                ) {
                    ResolvedTarget::Found { title, .. } => (title, false),
                    ResolvedTarget::Missing { fallback_title } => (fallback_title, true),
                };
                let irow_wrap = gtk4::Box::new(Orientation::Vertical, 4);
                kit::add_class(&irow_wrap, kit::UiClass::ListRow);

                // Row 1: idx. <ellipsized title> + compact timer pill + inline MM:SS + Up/Down/Close
                let irow = gtk4::Box::new(Orientation::Horizontal, 4);
                let tlbl = Label::builder()
                    .label(format!("{}. {title}", idx + 1))
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                kit::add_class(&tlbl, kit::UiClass::TextBody);
                if is_missing {
                    kit::add_class(&tlbl, kit::UiClass::TextMuted);
                }
                irow.append(&tlbl);

                if is_missing {
                    let mb = kit::pill_label("Missing", kit::Tone::Danger, None, &ctx);
                    irow.append(&mb);
                }

                // Duration quick-preset pill
                let dur_lbl = duration_chip_label(item.target_duration_s);
                let dur_btn = kit::action_btn(
                    &dur_lbl,
                    None,
                    kit::ButtonVariant::Pill,
                    Some(kit::HelpSpec {
                        title: "Item timer",
                        shortcut: None,
                        body: Some("Cycles Off / 1m / 2m / 3m / 5m / 10m."),
                    }),
                    &ctx,
                );
                dur_btn.set_focusable(false);
                dur_btn.set_focus_on_click(false);
                let app_d = app.clone();
                let rid_d = rt.id.clone();
                let iid_d = item.id.clone();
                let cur_d = item.target_duration_s;
                dur_btn.connect_clicked(move |_| {
                    let next_d = next_duration_preset(cur_d);
                    mutate_routine_and_sync(&app_d, &rid_d, |store| {
                        store.update_item(
                            &rid_d,
                            &iid_d,
                            RoutineItemPatch {
                                target_duration_s: Some(next_d),
                                note: None,
                                preset_override: None,
                                start_ramp: None,
                            },
                        );
                    });
                });
                irow.append(&dur_btn);

                // Compact custom MM:SS duration entry (commits on Enter + blur)
                let dur_entry = Entry::new();
                kit::add_class(&dur_entry, kit::UiClass::Input);
                dur_entry.set_width_chars(5);
                dur_entry.set_max_length(6);
                dur_entry.set_placeholder_text(Some("MM:SS"));
                if let Some(secs) = item.target_duration_s {
                    dur_entry.set_text(&format_secs_mmss(secs as u64));
                }
                let app_de = app.clone();
                let rid_de = rt.id.clone();
                let iid_de = item.id.clone();
                let cur_de = item.target_duration_s;
                dur_entry.connect_activate(move |ent| {
                    commit_item_duration(&app_de, &rid_de, &iid_de, &ent.text(), cur_de);
                });
                let de_focus = EventControllerFocus::new();
                let app_df = app.clone();
                let rid_df = rt.id.clone();
                let iid_df = item.id.clone();
                let ent_df = dur_entry.clone();
                de_focus.connect_leave(move |_| {
                    commit_item_duration(&app_df, &rid_df, &iid_df, &ent_df.text(), cur_de);
                });
                dur_entry.add_controller(de_focus);
                irow.append(&dur_entry);

                let up_ib = kit::icon_btn(
                    crate::icons::UiIcon::Up,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Move up",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                up_ib.button.set_sensitive(idx > 0);
                up_ib.button.set_focusable(false);
                up_ib.button.set_focus_on_click(false);
                let app_u = app.clone();
                let rid_u = rt.id.clone();
                up_ib.button.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_u, &rid_u, |store| {
                        store.move_item(&rid_u, idx, -1);
                    });
                });

                let dn_ib = kit::icon_btn(
                    crate::icons::UiIcon::Down,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Move down",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                dn_ib.button.set_sensitive(idx + 1 < count);
                dn_ib.button.set_focusable(false);
                dn_ib.button.set_focus_on_click(false);
                let app_dn = app.clone();
                let rid_dn = rt.id.clone();
                dn_ib.button.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_dn, &rid_dn, |store| {
                        store.move_item(&rid_dn, idx, 1);
                    });
                });

                let rm_ib = kit::icon_btn(
                    crate::icons::UiIcon::Close,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Remove item",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                rm_ib.button.set_focusable(false);
                rm_ib.button.set_focus_on_click(false);
                let app_r = app.clone();
                let rid_r = rt.id.clone();
                rm_ib.button.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_r, &rid_r, |store| {
                        store.remove_item(&rid_r, idx);
                    });
                });

                irow.append(&up_ib.button);
                irow.append(&dn_ib.button);
                irow.append(&rm_ib.button);
                irow_wrap.append(&irow);

                // Row 2: Note input (commits on Enter + blur) + Tone override pill.
                // Unwired [Ramp] toggle is intentionally hidden until Speed Ramp lands.
                let meta_row = gtk4::Box::new(Orientation::Horizontal, 4);
                let note_entry = Entry::new();
                kit::add_class(&note_entry, kit::UiClass::Input);
                note_entry.set_hexpand(true);
                note_entry.set_placeholder_text(Some("Note…"));
                note_entry.set_text(&item.note);
                let app_nt = app.clone();
                let rid_nt = rt.id.clone();
                let iid_nt = item.id.clone();
                let cur_nt = item.note.clone();
                note_entry.connect_activate(move |ent| {
                    commit_item_note(&app_nt, &rid_nt, &iid_nt, &ent.text(), &cur_nt);
                });
                let nt_focus = EventControllerFocus::new();
                let app_nf = app.clone();
                let rid_nf = rt.id.clone();
                let iid_nf = item.id.clone();
                let cur_nf = item.note.clone();
                let ent_nf = note_entry.clone();
                nt_focus.connect_leave(move |_| {
                    commit_item_note(&app_nf, &rid_nf, &iid_nf, &ent_nf.text(), &cur_nf);
                });
                note_entry.add_controller(nt_focus);
                meta_row.append(&note_entry);

                let song_slug_opt = match &item.target {
                    RoutineItemTarget::Song { song_slug }
                    | RoutineItemTarget::Loop { song_slug, .. } => Some(song_slug.clone()),
                    RoutineItemTarget::Lick { .. } => None,
                };
                if let Some(ref slug) = song_slug_opt {
                    let (options, cur_label) = {
                        let a = app.borrow();
                        let all_presets = BiasLibrary::global().list_presets();
                        let inst = a.core.setup_session.timeline_inst().to_string();
                        let mut opts: Vec<(Option<PresetOverride>, String)> =
                            vec![(None, "Tone: Default".to_string())];
                        if let Some(song) =
                            a.core.catalog.load_song_by_slug(slug, &all_presets, &inst)
                        {
                            for ps in song.preset_sets {
                                opts.push((
                                    Some(PresetOverride::PresetSet(ps.id)),
                                    format!("Set: {}", ps.label),
                                ));
                            }
                            for p in song.linked.get(&inst) {
                                opts.push((
                                    Some(PresetOverride::Preset(p.uuid.clone())),
                                    p.name.clone(),
                                ));
                            }
                        }
                        let cur_lbl = opts
                            .iter()
                            .find(|(o, _)| o.as_ref() == item.preset_override.as_ref())
                            .map(|(_, l)| l.clone())
                            .unwrap_or_else(|| "Tone: Custom".to_string());
                        (opts, cur_lbl)
                    };
                    let ov_btn = kit::action_btn(
                        &cur_label,
                        None,
                        kit::ButtonVariant::Pill,
                        Some(kit::HelpSpec {
                            title: "Tone override",
                            shortcut: None,
                            body: Some("Cycle Preset or Preset Set for this item."),
                        }),
                        &ctx,
                    );
                    ov_btn.set_focusable(false);
                    ov_btn.set_focus_on_click(false);
                    let app_ov = app.clone();
                    let rid_ov = rt.id.clone();
                    let iid_ov = item.id.clone();
                    let cur_ov = item.preset_override.clone();
                    ov_btn.connect_clicked(move |_| {
                        if options.len() <= 1 {
                            return;
                        }
                        let pos = options
                            .iter()
                            .position(|(o, _)| o.as_ref() == cur_ov.as_ref())
                            .unwrap_or(0);
                        let next_ov = options[(pos + 1) % options.len()].0.clone();
                        mutate_routine_and_sync(&app_ov, &rid_ov, |store| {
                            store.update_item(
                                &rid_ov,
                                &iid_ov,
                                RoutineItemPatch {
                                    target_duration_s: None,
                                    note: None,
                                    preset_override: Some(next_ov),
                                    start_ramp: None,
                                },
                            );
                        });
                    });
                    meta_row.append(&ov_btn);
                }

                irow_wrap.append(&meta_row);
                body.append(&irow_wrap);
            }

            // `+ Add Item` opens an in-drawer SheetFrame push-view (zero nested scrollbars).
            let add_item_btn = kit::action_btn(
                "Add Item",
                Some(crate::icons::UiIcon::Plus),
                kit::ButtonVariant::Action,
                None,
                &ctx,
            );
            add_item_btn.set_halign(Align::Start);
            add_item_btn.set_focusable(false);
            add_item_btn.set_focus_on_click(false);
            let app_at = app.clone();
            let rid_at = rt.id.clone();
            let rname_at = rt.name.clone();
            add_item_btn.connect_clicked(move |_| {
                open_routine_item_adder(&app_at, &rid_at, &rname_at);
            });
            body.append(&add_item_btn);

            card.append(&body);
        }
        rows_box.append(&card);
    }
}

pub(in crate::ui) fn pop_practice_hub_push_views(app: &Rc<RefCell<App>>) {
    if let Some(sw) = shell::ui_widgets() {
        sw.routines.borrow_mut().adder_list_box = None;
    }
    let sheet = {
        app.borrow_mut().routines.adder_open_for_id = None;
        shell::ui_widgets().and_then(|sw| sw.licks.borrow().hub_sheet.clone())
    };
    if let Some(sh) = sheet {
        while sh.pop_view() {}
    }
}

fn open_routine_item_adder(app: &Rc<RefCell<App>>, routine_id: &str, routine_name: &str) {
    let (tab, query, sheet) = {
        let mut a = app.borrow_mut();
        a.routines.adder_open_for_id = Some(routine_id.to_string());
        a.routines.adder_query.clear();
        let sheet = shell::ui_widgets().and_then(|sw| sw.licks.borrow().hub_sheet.clone());
        (a.routines.adder_tab, a.routines.adder_query.clone(), sheet)
    };
    let Some(sheet) = sheet else {
        return;
    };
    while sheet.pop_view() {}
    let adder_box = build_routine_item_adder(app, routine_id, tab, &query);
    sheet.push_view(routine_name, &adder_box);
}

fn build_routine_item_adder(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    tab: RoutineAdderTab,
    query: &str,
) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let box_ = gtk4::Box::new(Orientation::Vertical, 6);

    let list_box = gtk4::Box::new(Orientation::Vertical, 4);
    let app_seg = app.clone();
    let rid_seg = routine_id.to_string();
    let lb_seg = list_box.clone();
    let seg = kit::segmented_group(
        &[
            (RoutineAdderTab::Songs, "Songs", None),
            (RoutineAdderTab::Loops, "Loops", None),
            (RoutineAdderTab::Licks, "Licks", None),
        ],
        tab,
        &ctx,
        move |next_tab| {
            let q = {
                let mut a = app_seg.borrow_mut();
                a.routines.adder_tab = next_tab;
                a.routines.adder_query.clone()
            };
            populate_routine_adder_list(&app_seg, &lb_seg, &rid_seg, next_tab, &q);
        },
    );
    box_.append(&seg.widget);

    let search = Entry::new();
    search.set_placeholder_text(Some("Filter items to add…"));
    kit::add_class(&search, kit::UiClass::Input);
    search.set_text(query);
    populate_routine_adder_list(app, &list_box, routine_id, tab, query);

    let app_sq = app.clone();
    let rid_sq = routine_id.to_string();
    let lb_c = list_box.clone();
    search.connect_changed(move |ent| {
        let q = ent.text().to_string();
        let active_tab = {
            let mut a = app_sq.borrow_mut();
            a.routines.adder_query = q.clone();
            a.routines.adder_tab
        };
        populate_routine_adder_list(&app_sq, &lb_c, &rid_sq, active_tab, &q);
    });
    box_.append(&search);
    // Flat list inside SheetFrame scroll — zero nested scrollbars.
    box_.append(&list_box);

    if let Some(sw) = shell::ui_widgets() {
        sw.routines.borrow_mut().adder_list_box = Some(list_box);
    }
    box_
}

fn populate_routine_adder_list(
    app: &Rc<RefCell<App>>,
    container: &gtk4::Box,
    routine_id: &str,
    tab: RoutineAdderTab,
    query: &str,
) {
    clear_box(container);
    let q = query.trim().to_ascii_lowercase();
    let mut count = 0usize;
    match tab {
        RoutineAdderTab::Songs => {
            let songs = app.borrow().core.catalog.list_repertoire_songs();
            for s in songs {
                if !q.is_empty() && !s.title.to_ascii_lowercase().contains(&q) {
                    continue;
                }
                count += 1;
                let item = RoutineItem::new(RoutineItemTarget::song(s.slug.clone()))
                    .with_fallback_title(Some(s.title.clone()));
                append_adder_row(app, container, routine_id, &s.title, item);
            }
        }
        RoutineAdderTab::Loops => {
            let songs = app.borrow().core.catalog.list_repertoire_songs();
            for s in songs {
                for l in s.loops {
                    let display = format!("{} — {}", s.title, l.label);
                    if !q.is_empty() && !display.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    count += 1;
                    let item = RoutineItem::new(RoutineItemTarget::loop_target(
                        s.slug.clone(),
                        l.id.clone(),
                        false,
                    ))
                    .with_fallback_title(Some(display.clone()));
                    append_adder_row(app, container, routine_id, &display, item);
                }
            }
        }
        RoutineAdderTab::Licks => {
            let licks = app.borrow().core.licks.catalog().licks.clone();
            for l in licks {
                if !q.is_empty() && !l.title.to_ascii_lowercase().contains(&q) {
                    continue;
                }
                count += 1;
                let item = RoutineItem::new(RoutineItemTarget::lick(l.id.clone()))
                    .with_fallback_title(Some(l.title.clone()));
                append_adder_row(app, container, routine_id, &l.title, item);
            }
        }
    }
    if count == 0 {
        let lbl = Label::new(Some("No matching items"));
        kit::add_class(&lbl, kit::UiClass::TextMuted);
        kit::add_class(&lbl, kit::UiClass::TextBody);
        container.append(&lbl);
    }
}

fn append_adder_row(
    app: &Rc<RefCell<App>>,
    container: &gtk4::Box,
    routine_id: &str,
    label: &str,
    item: RoutineItem,
) {
    let ctx = app.borrow().kit_ctx();
    let btn = Button::new();
    kit::add_class(&btn, kit::UiClass::BtnCardRow);
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    let row = gtk4::Box::new(Orientation::Horizontal, 6);
    let tl = Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&tl, kit::UiClass::TextBody);
    let plus = kit::IconView::new(crate::icons::UiIcon::Plus, 14, &ctx.registry);
    row.append(&tl);
    row.append(&plus.area);
    btn.set_child(Some(&row));

    let app_a = app.clone();
    let rid_a = routine_id.to_string();
    btn.connect_clicked(move |_| {
        let it = item.clone();
        mutate_routine_and_sync(&app_a, &rid_a, |store| {
            store.add_item(&rid_a, it);
        });
    });
    container.append(&btn);
}

pub(super) fn mutate_routine_and_sync_state(
    session_mgr: &mut PracticeSessionManager,
    stores: &mut PracticeSessionStores,
    error_msg: &mut Option<String>,
    routine_id: &str,
    resolver: &dyn RoutineTargetResolver,
    mutate: impl FnOnce(&mut RoutineStore),
) -> Vec<RoutineEffect> {
    mutate(&mut stores.routine_store);
    stores.last_routine_id = routine_id.to_string();
    persist_routines(stores, error_msg);
    let Some(rt) = stores.routine_store.get(routine_id).cloned() else {
        return Vec::new();
    };
    if let ActiveSession::Routine(session) = session_mgr.active_mut()
        && session.routine_id() == routine_id
    {
        session.sync_from_routine(&rt, resolver)
    } else {
        Vec::new()
    }
}

fn mutate_routine_and_sync(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    mutate: impl FnOnce(&mut RoutineStore),
) {
    let effects = {
        let mut a = app.borrow_mut();
        let all_presets = BiasLibrary::global().list_presets();
        let App { core, routines, .. } = &mut *a;
        let lick_fn = |id: &str| crate::app_state::resolve_lick_target(core.licks.catalog(), id);
        let resolver =
            SongCatalogResolver::new(&core.catalog, &all_presets).with_lick_resolver(&lick_fn);
        mutate_routine_and_sync_state(
            &mut core.session_mgr,
            &mut core.routines,
            &mut routines.error_msg,
            routine_id,
            &resolver,
            mutate,
        )
    };
    schedule_prefs_save(app, false);
    if !effects.is_empty() {
        apply_routine_effects(app, effects);
    }
    refresh_top_dock(&app.borrow());
    refresh_practice_hub_btn(&app.borrow());
    rebuild_routines_pane(app);
}
