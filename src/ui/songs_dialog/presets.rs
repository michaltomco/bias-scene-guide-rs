use super::*;

fn collapse_bias_presets_dropdown(app: &Rc<RefCell<App>>) {
    set_floating_submenu_open(app, OverlayId::BiasPresets, false);
}

pub(in crate::ui) fn rebuild_bias_presets(app: &Rc<RefCell<App>>) {
    let (container, proj, cur_uuid, cur_set_id, ctx) = {
        let a = app.borrow();
        let Some(box_w) = shell::try_ui_shell().map(|s| s.transport.bias.presets_box.clone())
        else {
            return;
        };
        let all_p = BiasLibrary::global().list_presets();
        let pc_m = BiasLibrary::global().load_preset_pc_map();
        let cur_slug = a
            .core
            .setup_session
            .song()
            .map(|s| s.slug.clone())
            .unwrap_or_default();
        let (preset_uuid, preset_name, preset_bank, preset_set_active, active_set_id) =
            match a.core.setup_session.active_setup() {
                ActiveSetup::NoPreset => (String::new(), String::new(), String::new(), false, None),
                ActiveSetup::StandalonePreset {
                    uuid, name, bank, ..
                } => (uuid.clone(), name.clone(), bank.clone(), false, None),
                ActiveSetup::PresetSet {
                    set, member0_bank, ..
                } => (
                    set.member_uuids.first().cloned().unwrap_or_default(),
                    set.label.clone(),
                    member0_bank.clone(),
                    true,
                    Some(set.id.clone()),
                ),
            };
        let proj = crate::song_picker::project_song(
            &a.core.catalog,
            &all_p,
            &pc_m,
            &cur_slug,
            crate::song_picker::SongPickerActive {
                song_slug: if cur_slug.is_empty() {
                    None
                } else {
                    Some(cur_slug.as_str())
                },
                preset_uuid: &preset_uuid,
                preset_name: &preset_name,
                preset_bank: &preset_bank,
                preset_set_active,
            },
        );
        (box_w, proj, preset_uuid, active_set_id, a.kit_ctx())
    };
    clear_box(&container);

    let cur_slug = app
        .borrow()
        .core
        .setup_session
        .song()
        .map(|s| s.slug.clone())
        .unwrap_or_default();
    let Some(item) = proj.songs.into_iter().find(|s| s.slug == cur_slug) else {
        let empty = Label::builder()
            .label("No active song")
            .xalign(0.5)
            .hexpand(true)
            .build();
        kit::add_class(&empty, kit::UiClass::TextMuted);
        container.append(&empty);
        return;
    };

    let err_lbl = Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    kit::add_class(&err_lbl, kit::UiClass::Banner);
    kit::set_tone(&err_lbl, kit::Tone::Danger);

    for set_row in &item.preset_sets {
        let pset = &set_row.set;
        let is_selected = cur_set_id.as_deref() == Some(pset.id.as_str());
        let ib = Button::new();
        kit::add_class(&ib, kit::UiClass::BtnCardRow);
        kit::set_state(&ib, kit::UiState::Selected, is_selected);
        ib.set_focusable(false);
        ib.set_focus_on_click(false);
        let ir = gtk4::Box::new(Orientation::Horizontal, 6);
        let il = Label::builder()
            .label(&set_row.short_label)
            .xalign(0.0)
            .hexpand(true)
            .build();
        kit::add_class(&il, kit::UiClass::TextBody);
        il.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
        ir.append(&il);
        let cap_pill = kit::pill_label(
            &format!("{} · {}", set_row.instrument_label, set_row.scene_count),
            kit::Tone::Neutral,
            None,
            &ctx,
        );
        ir.append(&cap_pill);
        if set_row.has_missing_pc {
            let warn_pill =
                kit::pill_label("MIDI Sync", kit::Tone::Warn, Some(MIDI_SYNC_HELP), &ctx);
            ir.append(&warn_pill);
        }
        ib.set_child(Some(&ir));
        let app_p = app.clone();
        let sl_p = item.slug.clone();
        let set_clone = pset.clone();
        let member0_bank = set_row.member0_bank.clone();
        ib.connect_clicked(move |_| {
            activate_preset_set_row(&app_p, &sl_p, set_clone.clone(), member0_bank.clone());
            collapse_bias_presets_dropdown(&app_p);
            rebuild_bias_presets(&app_p);
            reposition_open_toolbar_dropdowns(&app_p.borrow());
        });
        if pset.origin == song_catalog::PresetSetOrigin::Manual {
            let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
            ib.set_hexpand(true);
            row_wrap.append(&ib);
            let edit_ib = kit::icon_btn(
                icons::UiIcon::Edit,
                kit::ButtonVariant::FlatIcon,
                kit::HelpSpec {
                    title: "Edit Preset Set",
                    shortcut: None,
                    body: None,
                },
                &ctx,
            );
            edit_ib.button.set_focusable(false);
            edit_ib.button.set_focus_on_click(false);
            let app_e = app.clone();
            let sl_e = item.slug.clone();
            let st_e = item.title.clone();
            let set_e = pset.clone();
            edit_ib.button.connect_clicked(move |_| {
                set_toolbar_dropdown_open(&app_e, OverlayId::BiasSound, false);
                open_preset_set_dialog(&app_e, &sl_e, &st_e, Some(set_e.clone()), false);
            });
            row_wrap.append(&edit_ib.button);
            container.append(&row_wrap);
        } else {
            container.append(&ib);
        }
    }

    for prow in &item.standalone_presets {
        let pinfo = &prow.preset;
        let is_selected = cur_set_id.is_none() && pinfo.uuid == cur_uuid;
        let ib = Button::new();
        kit::add_class(&ib, kit::UiClass::BtnCardRow);
        kit::set_state(&ib, kit::UiState::Selected, is_selected);
        ib.set_focusable(false);
        ib.set_focus_on_click(false);
        let ir = gtk4::Box::new(Orientation::Horizontal, 6);
        let il = Label::builder()
            .label(&prow.short_label)
            .xalign(0.0)
            .hexpand(true)
            .build();
        kit::add_class(&il, kit::UiClass::TextBody);
        il.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
        ir.append(&il);
        if prow.link_kind == crate::song_picker::PresetLinkKind::AutoRematch {
            ir.append(&kit::pill_label(
                "Auto",
                kit::Tone::Neutral,
                Some(AUTO_REMATCH_HELP),
                &ctx,
            ));
        }
        let pill = kit::pill_label(
            if prow.has_pc {
                prow.instrument_label.as_str()
            } else {
                "MIDI Sync"
            },
            if prow.has_pc {
                kit::Tone::Neutral
            } else {
                kit::Tone::Warn
            },
            if prow.has_pc {
                None
            } else {
                Some(MIDI_SYNC_HELP)
            },
            &ctx,
        );
        ir.append(&pill);
        ib.set_child(Some(&ir));
        let app_p = app.clone();
        let sl_p = item.slug.clone();
        let p_clone = pinfo.clone();
        ib.connect_clicked(move |_| {
            activate_standalone_preset_row(&app_p, &sl_p, p_clone.clone());
            collapse_bias_presets_dropdown(&app_p);
            rebuild_bias_presets(&app_p);
            reposition_open_toolbar_dropdowns(&app_p.borrow());
        });
        match prow.link_kind {
            crate::song_picker::PresetLinkKind::AutoRematch
            | crate::song_picker::PresetLinkKind::AutoMatched => {
                container.append(&ib);
            }
            crate::song_picker::PresetLinkKind::ExplicitUnlinkable => {
                let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
                ib.set_hexpand(true);
                row_wrap.append(&ib);
                let unlink_ib = kit::icon_btn(
                    icons::UiIcon::Close,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Unlink Preset",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                unlink_ib.button.set_focusable(false);
                unlink_ib.button.set_focus_on_click(false);
                let app_u = app.clone();
                let sl_u = item.slug.clone();
                let uuid_u = pinfo.uuid.clone();
                let err_c = err_lbl.clone();
                unlink_ib.button.connect_clicked(move |_| {
                    unlink_preset_and_refresh(&app_u, &uuid_u, &sl_u, &err_c, rebuild_bias_presets);
                });
                row_wrap.append(&unlink_ib.button);
                container.append(&row_wrap);
            }
        }
    }

    let none_btn = Button::new();
    kit::add_class(&none_btn, kit::UiClass::BtnCardRow);
    kit::set_state(
        &none_btn,
        kit::UiState::Selected,
        matches!(
            app.borrow().core.setup_session.active_setup(),
            ActiveSetup::NoPreset
        ),
    );
    none_btn.set_focusable(false);
    none_btn.set_focus_on_click(false);
    let nl = Label::builder()
        .label("No preset")
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&nl, kit::UiClass::TextMuted);
    none_btn.set_child(Some(&nl));
    let app_n = app.clone();
    let sl_n = item.slug.clone();
    none_btn.connect_clicked(move |_| {
        activate_song_setup(
            &app_n,
            &sl_n,
            crate::setup_session::ActivationTarget::NoPreset,
            NavigationOrigin::UserNavigation,
            false,
        );
        collapse_bias_presets_dropdown(&app_n);
        rebuild_bias_presets(&app_n);
        reposition_open_toolbar_dropdowns(&app_n.borrow());
    });
    container.append(&none_btn);

    let pset_actions = gtk4::Box::new(Orientation::Horizontal, 4);
    let new_set_btn = kit::action_btn(
        "New Preset Set",
        Some(icons::UiIcon::Plus),
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    new_set_btn.set_hexpand(true);
    new_set_btn.set_focusable(false);
    new_set_btn.set_focus_on_click(false);
    let app_ns = app.clone();
    let sl_ns = item.slug.clone();
    let st_ns = item.title.clone();
    new_set_btn.connect_clicked(move |_| {
        set_toolbar_dropdown_open(&app_ns, OverlayId::BiasSound, false);
        open_preset_set_dialog(&app_ns, &sl_ns, &st_ns, None, false);
    });
    pset_actions.append(&new_set_btn);

    let copy_set_btn = kit::action_btn("Copy from…", None, kit::ButtonVariant::Ghost, None, &ctx);
    copy_set_btn.set_focusable(false);
    copy_set_btn.set_focus_on_click(false);
    copy_set_btn.set_sensitive(item.has_copyable_sets);
    let app_cp = app.clone();
    let sl_cp = item.slug.clone();
    let st_cp = item.title.clone();
    copy_set_btn.connect_clicked(move |_| {
        set_toolbar_dropdown_open(&app_cp, OverlayId::BiasSound, false);
        open_preset_set_dialog(&app_cp, &sl_cp, &st_cp, None, true);
    });
    pset_actions.append(&copy_set_btn);
    container.append(&pset_actions);

    if let Some(ca) = proj.connect_active {
        let lb = kit::action_btn(
            &format!("Connect \"{}\" ({})", ca.preset_name, ca.instrument_label),
            None,
            kit::ButtonVariant::Primary,
            None,
            &ctx,
        );
        lb.set_focusable(false);
        lb.set_focus_on_click(false);
        let app_l = app.clone();
        let pu = ca.preset_uuid;
        let sl = ca.song_slug;
        let err_c = err_lbl.clone();
        lb.connect_clicked(move |_| {
            let res = {
                let mut a = app_l.borrow_mut();
                a.core.catalog.link_preset_to_song(&pu, &sl)
            };
            match res {
                Ok(()) => {
                    let plan = {
                        let mut a = app_l.borrow_mut();
                        let all_p = BiasLibrary::global().list_presets();
                        a.run_setup_transition(|session, catalog| {
                            session.reconcile_after_catalog_change(catalog, &all_p)
                        })
                    };
                    execute_setup_plan(&app_l, plan);
                    rebuild_bias_presets(&app_l);
                }
                Err(e) => {
                    eprintln!("failed to link preset '{pu}' to '{sl}': {e}");
                    err_c.set_label(&format!("Failed to connect Preset: {e}"));
                    err_c.set_visible(true);
                }
            }
        });
        container.append(&lb);
    }

    if item.has_missing_pc {
        let hint_row = gtk4::Box::new(Orientation::Horizontal, 6);
        hint_row.append(&kit::pill_label(
            "MIDI Sync",
            kit::Tone::Warn,
            Some(MIDI_SYNC_HELP),
            &ctx,
        ));
        let hint_lbl = Label::builder()
            .label("MIDI mappings missing for one or more presets")
            .xalign(0.0)
            .wrap(true)
            .hexpand(true)
            .build();
        kit::add_class(&hint_lbl, kit::UiClass::TextMuted);
        hint_row.append(&hint_lbl);
        container.append(&hint_row);
    }
    container.append(&err_lbl);
}

pub(in crate::ui) fn sync_app_after_preset_set_change(app: &Rc<RefCell<App>>) {
    let plan = {
        let mut a = app.borrow_mut();
        let all_p = BiasLibrary::global().list_presets();
        a.run_setup_transition(|session, catalog| {
            session.reconcile_after_catalog_change(catalog, &all_p)
        })
    };
    execute_setup_plan(app, plan);
    if app.borrow().core.dropdowns.is_open(OverlayId::Songs) {
        rebuild_songs_rows(app);
    }
}
