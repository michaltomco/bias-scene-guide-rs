use super::*;

pub(super) struct SongsDrawerView {
    pub(super) sheet: kit::SheetFrame,
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
    pub(super) rows_box: gtk4::Box,
    pub(super) link_box: gtk4::Box,
    pub(super) add_btn: Button,
    pub(super) add_lbl: Label,
    pub(super) add_icon: kit::IconView,
}

const EXPORT_BUNDLE_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Export Song Bundle",
    shortcut: None,
    body: Some("Save a compressed Song Bundle archive containing selected Audio Mixes and Tabs."),
};

const MIDI_SYNC_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "MIDI Sync required",
    shortcut: None,
    body: Some("Close BIAS FX 2, sync MIDI mappings, and relaunch to switch presets via MIDI."),
};

const AUTO_REMATCH_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Auto-matched preset",
    shortcut: None,
    body: Some("Linked to this Song by title or prefix and cannot be unlinked."),
};

fn format_songs_add_label(running_slug: Option<&str>, progress: f64) -> String {
    if let Some(slug) = running_slug {
        let pct = (progress * 100.0).round().clamp(0.0, 100.0) as i32;
        format!("Separating {slug}… {pct}%")
    } else {
        "Add Song".to_string()
    }
}

fn format_preset_set_count_label(selected_count: usize) -> String {
    if selected_count < song_catalog::MIN_PRESET_SET_MEMBERS {
        format!(
            "{} / {} · need {}",
            selected_count,
            song_catalog::MAX_PRESET_SET_MEMBERS,
            song_catalog::MIN_PRESET_SET_MEMBERS
        )
    } else {
        format!(
            "{} / {} · {} Scenes",
            selected_count,
            song_catalog::MAX_PRESET_SET_MEMBERS,
            selected_count * 4
        )
    }
}

pub(super) fn refresh_songs_dialog_tabs(a: &App) {
    sync_songs_dialog_tab_visibility(a);
}

fn sync_songs_sheet_bounds(a: &App) {
    let Some(sheet) = a.shell.as_ref().map(|_s| &_s.drawers.songs.sheet) else {
        return;
    };
    let ov_h = a
        .shell
        .as_ref()
        .map(|s| s.header.card_overlay.height())
        .filter(|&h| h > 0)
        .unwrap_or_else(|| a.size.1.max(260));
    let top_y = sheet.root.margin_top().max(40);
    let max_h = (ov_h - top_y - 120).clamp(160, 460);
    sheet.set_max_content_height(max_h);
}

/// Pops the top inline view inside Songs Drawer. Returns `true` if a sub-view was popped.
pub(super) fn pop_songs_sheet_view(app: &Rc<RefCell<App>>) -> bool {
    let (popped, depth) = {
        let a = app.borrow();
        let Some(sheet) = a.shell.as_ref().map(|_s| &_s.drawers.songs.sheet) else {
            return false;
        };
        let p = sheet.pop_view();
        let d = sheet.push_depth();
        if p && d == 0 {
            sheet.set_footer_visible(true);
        }
        (p, d)
    };
    if popped && depth == 0 {
        let a = app.borrow();
        sync_songs_sheet_bounds(&a);
        drop(a);
        rebuild_songs_rows(app);
        reposition_songs_drawer(&app.borrow());
    }
    popped
}

fn clear_songs_sheet_views(a: &App) {
    if let Some(sheet) = a.shell.as_ref().map(|_s| &_s.drawers.songs.sheet) {
        while sheet.pop_view() {}
        sheet.set_footer_visible(true);
    }
}

pub(super) fn set_songs_open(app: &Rc<RefCell<App>>, open: bool) {
    if open && app.borrow().rec_running() {
        return;
    }
    if open {
        close_other_toolbar_dropdowns(app, None);
        close_tab_popups(app);
        let tab = app.borrow().songs_tab;
        sync_songs_dialog_tab_visibility(&app.borrow());
        match tab {
            SongsDialogTab::Catalog => rebuild_songs_rows(app),
            SongsDialogTab::Parts => rebuild_parts_rows(app),
            SongsDialogTab::Playlists => rebuild_playlists_tab(app),
        }
    } else {
        let mut a = app.borrow_mut();
        clear_songs_sheet_views(&a);
        a.songs_expand = None;
        a.repertoire.on_overlay_closed();
    }
    let plan = {
        let mut a = app.borrow_mut();
        if open {
            let ctx = dropdown_context(&a);
            a.dropdowns.open_overlay(OverlayId::Songs, ctx)
        } else {
            a.dropdowns.close_overlay(OverlayId::Songs)
        }
    };
    let a = app.borrow();
    if let Some(host) = a.shell.as_ref().map(|_s| &_s.header.sheet_host) {
        host.set_scrim(plan.scrim_visible, plan.scrim_dismisses);
    }
    if open {
        refresh_songs_add_btn(&a);
        reposition_songs_drawer(&a);
        sync_songs_sheet_bounds(&a);
    }
    if let Some(drawer) = a.shell.as_ref().map(|_s| _s.drawers.songs.drawer.clone()) {
        drawer.set_visible(open);
    }
    if let Some(btn) = a.shell.as_ref().map(|_s| &_s.header.songs_btn) {
        kit::set_state(btn, kit::UiState::Open, open);
    }
}

pub(super) fn rebuild_songs_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, link_box, proj, cur_slug, expanded_slug, ctx) = {
        let a = app.borrow();
        let (Some(rb), Some(lb)) = (
            a.shell.as_ref().map(|_s| _s.drawers.songs.rows_box.clone()),
            a.shell.as_ref().map(|_s| _s.drawers.songs.link_box.clone()),
        ) else {
            return;
        };
        let all_p = BiasLibrary::global().list_presets();
        let pc_m = BiasLibrary::global().load_preset_pc_map();
        let cur_slug = a
            .setup_session
            .song()
            .map(|s| s.slug.clone())
            .unwrap_or_default();
        let proj = crate::song_picker::project(
            &a.catalog,
            &all_p,
            &pc_m,
            crate::song_picker::SongPickerActive {
                song_slug: if cur_slug.is_empty() {
                    None
                } else {
                    Some(cur_slug.as_str())
                },
                preset_uuid: "",
                preset_name: "",
                preset_bank: "",
                preset_set_active: false,
            },
        );
        (rb, lb, proj, cur_slug, a.songs_expand.clone(), a.kit_ctx())
    };
    clear_box(&rows_box);
    clear_box(&link_box);
    link_box.set_visible(false);

    if proj.songs.is_empty() {
        let empty = Label::builder()
            .label("No playable songs found")
            .xalign(0.5)
            .hexpand(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        rows_box.append(&empty);
        return;
    }

    for item in proj.songs {
        let is_current = item.slug == cur_slug;
        let is_expanded = expanded_slug.as_deref() == Some(item.slug.as_str());

        let song_block = gtk4::Box::new(Orientation::Vertical, 4);

        let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
        let btn = Button::new();
        kit::add_class(&btn, kit::UiClass::BtnCardRow);
        kit::set_state(&btn, kit::UiState::Selected, is_current);
        btn.set_hexpand(true);
        btn.set_focusable(false);
        btn.set_focus_on_click(false);

        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        row.set_hexpand(true);
        let tl = Label::builder()
            .label(&item.title)
            .xalign(0.0)
            .hexpand(true)
            .build();
        kit::add_class(&tl, kit::UiClass::TextBody);
        tl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
        row.append(&tl);

        if item.has_missing_pc {
            row.append(&kit::pill_label(
                "MIDI Sync",
                kit::Tone::Warn,
                Some(MIDI_SYNC_HELP),
                &ctx,
            ));
        }

        if item.duration > 0.0 {
            let dl = Label::builder().label(fmt_time(item.duration)).build();
            kit::add_class(&dl, kit::UiClass::TextMono);
            kit::add_class(&dl, kit::UiClass::TextMuted);
            row.append(&dl);
        }
        btn.set_child(Some(&row));

        let app_c = app.clone();
        let slug_c = item.slug.clone();
        btn.connect_clicked(move |_| {
            set_songs_open(&app_c, false);
            load_song_with_optional_override(&app_c, &slug_c, None);
        });
        row_wrap.append(&btn);

        let exp_ib = kit::icon_btn(
            icons::UiIcon::ChevronDown,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Song options",
                shortcut: None,
                body: Some("Show Presets, Preset Sets, and Re-separate actions."),
            },
            &ctx,
        );
        exp_ib.set_active(is_expanded);
        exp_ib.button.set_focusable(false);
        exp_ib.button.set_focus_on_click(false);
        let app_ex = app.clone();
        let slug_ex = item.slug.clone();
        exp_ib.button.connect_clicked(move |_| {
            {
                let mut a = app_ex.borrow_mut();
                if a.songs_expand.as_deref() == Some(slug_ex.as_str()) {
                    a.songs_expand = None;
                } else {
                    a.songs_expand = Some(slug_ex.clone());
                }
            }
            rebuild_songs_rows(&app_ex);
            reposition_songs_drawer(&app_ex.borrow());
        });
        row_wrap.append(&exp_ib.button);
        song_block.append(&row_wrap);

        if is_expanded {
            let sub = gtk4::Box::new(Orientation::Vertical, 4);
            kit::add_class(&sub, kit::UiClass::Card);
            sub.set_margin_start(8);

            let err_lbl = Label::builder()
                .xalign(0.0)
                .wrap(true)
                .visible(false)
                .build();
            kit::add_class(&err_lbl, kit::UiClass::Banner);
            kit::set_tone(&err_lbl, kit::Tone::Danger);

            if !item.preset_sets.is_empty() {
                sub.append(&kit::section_header("PRESET SETS"));
                for set_row in &item.preset_sets {
                    let pset = &set_row.set;
                    let srow_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
                    let sbtn = Button::new();
                    kit::add_class(&sbtn, kit::UiClass::BtnCardRow);
                    sbtn.set_hexpand(true);
                    sbtn.set_focusable(false);
                    sbtn.set_focus_on_click(false);

                    let sr = gtk4::Box::new(Orientation::Horizontal, 6);
                    let sl = Label::builder()
                        .label(&set_row.short_label)
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    kit::add_class(&sl, kit::UiClass::TextBody);
                    sl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    sr.append(&sl);
                    sr.append(&kit::pill_label(
                        &format!("{} · {}", set_row.instrument_label, set_row.scene_count),
                        kit::Tone::Neutral,
                        None,
                        &ctx,
                    ));
                    if set_row.has_missing_pc {
                        sr.append(&kit::pill_label(
                            "MIDI Sync",
                            kit::Tone::Warn,
                            Some(MIDI_SYNC_HELP),
                            &ctx,
                        ));
                    }
                    sbtn.set_child(Some(&sr));

                    let app_load = app.clone();
                    let sl_load = item.slug.clone();
                    let set_clone = pset.clone();
                    let m0_bank = set_row.member0_bank.clone();
                    sbtn.connect_clicked(move |_| {
                        set_songs_open(&app_load, false);
                        notify_out_of_band_navigation(&app_load, &sl_load, None);
                        let plan = {
                            let mut a = app_load.borrow_mut();
                            if a.licks.in_lick_mode() {
                                clear_lick_mode_state(&mut a);
                            }
                            let all_p = BiasLibrary::global().list_presets();
                            a.run_setup_transition(|session, catalog| {
                                session.activate(
                                    catalog,
                                    &all_p,
                                    crate::setup_session::ActivationRequest {
                                        song_slug: &sl_load,
                                        target: crate::setup_session::ActivationTarget::PresetSet {
                                            set: set_clone.clone(),
                                            member0_bank: m0_bank.clone(),
                                        },
                                        skip_if_same_song: false,
                                        persist_prefs: true,
                                    },
                                    |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
                                )
                            })
                        };
                        if plan.song_loaded.is_some() || plan.refresh_player_widgets {
                            execute_setup_plan(&app_load, plan);
                        }
                    });
                    srow_wrap.append(&sbtn);

                    if pset.origin == song_catalog::PresetSetOrigin::Manual {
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
                            open_preset_set_dialog(
                                &app_e,
                                &sl_e,
                                &st_e,
                                Some(set_e.clone()),
                                false,
                            );
                        });
                        srow_wrap.append(&edit_ib.button);
                    }
                    sub.append(&srow_wrap);
                }
            }

            if !item.standalone_presets.is_empty() {
                sub.append(&kit::section_header("PRESETS"));
                for prow in &item.standalone_presets {
                    let pinfo = &prow.preset;
                    let prow_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
                    let pbtn = Button::new();
                    kit::add_class(&pbtn, kit::UiClass::BtnCardRow);
                    pbtn.set_hexpand(true);
                    pbtn.set_focusable(false);
                    pbtn.set_focus_on_click(false);

                    let pr = gtk4::Box::new(Orientation::Horizontal, 6);
                    let pl = Label::builder()
                        .label(&prow.short_label)
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    kit::add_class(&pl, kit::UiClass::TextBody);
                    pl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    pr.append(&pl);

                    if prow.link_kind == crate::song_picker::PresetLinkKind::AutoRematch {
                        pr.append(&kit::pill_label(
                            "Auto",
                            kit::Tone::Neutral,
                            Some(AUTO_REMATCH_HELP),
                            &ctx,
                        ));
                    }
                    pr.append(&kit::pill_label(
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
                    ));
                    pbtn.set_child(Some(&pr));

                    let app_load = app.clone();
                    let sl_load = item.slug.clone();
                    let p_clone = pinfo.clone();
                    pbtn.connect_clicked(move |_| {
                        set_songs_open(&app_load, false);
                        notify_out_of_band_navigation(&app_load, &sl_load, None);
                        let plan = {
                            let mut a = app_load.borrow_mut();
                            if a.licks.in_lick_mode() {
                                clear_lick_mode_state(&mut a);
                            }
                            let all_p = BiasLibrary::global().list_presets();
                            a.run_setup_transition(|session, catalog| {
                                session.activate(
                                    catalog,
                                    &all_p,
                                    crate::setup_session::ActivationRequest {
                                        song_slug: &sl_load,
                                        target:
                                            crate::setup_session::ActivationTarget::StandalonePreset(
                                                p_clone.clone(),
                                            ),
                                        skip_if_same_song: false,
                                        persist_prefs: true,
                                    },
                                    |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
                                )
                            })
                        };
                        if plan.song_loaded.is_some() || plan.refresh_player_widgets {
                            execute_setup_plan(&app_load, plan);
                        }
                    });
                    prow_wrap.append(&pbtn);

                    if prow.link_kind == crate::song_picker::PresetLinkKind::ExplicitUnlinkable {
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
                            let res = {
                                let mut a = app_u.borrow_mut();
                                a.catalog.unlink_preset_from_song(&uuid_u, &sl_u)
                            };
                            match res {
                                Ok(removed) => {
                                    if removed {
                                        let plan = {
                                            let mut a = app_u.borrow_mut();
                                            let all_p = BiasLibrary::global().list_presets();
                                            a.run_setup_transition(|session, catalog| {
                                                session
                                                    .reconcile_after_catalog_change(catalog, &all_p)
                                            })
                                        };
                                        execute_setup_plan(&app_u, plan);
                                        rebuild_songs_rows(&app_u);
                                    }
                                }
                                Err(e) => {
                                    eprintln!(
                                        "failed to unlink preset '{uuid_u}' from '{sl_u}': {e}"
                                    );
                                    err_c.set_label(&format!("Failed to unlink Preset: {e}"));
                                    err_c.set_visible(true);
                                }
                            }
                        });
                        prow_wrap.append(&unlink_ib.button);
                    }
                    sub.append(&prow_wrap);
                }
            }

            let actions = gtk4::Box::new(Orientation::Horizontal, 4);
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
                open_preset_set_dialog(&app_ns, &sl_ns, &st_ns, None, false);
            });
            actions.append(&new_set_btn);

            let copy_set_btn =
                kit::action_btn("Copy from…", None, kit::ButtonVariant::Ghost, None, &ctx);
            copy_set_btn.set_focusable(false);
            copy_set_btn.set_focus_on_click(false);
            copy_set_btn.set_sensitive(item.has_copyable_sets);
            let app_cp = app.clone();
            let sl_cp = item.slug.clone();
            let st_cp = item.title.clone();
            copy_set_btn.connect_clicked(move |_| {
                open_preset_set_dialog(&app_cp, &sl_cp, &st_cp, None, true);
            });
            actions.append(&copy_set_btn);

            let resep_btn = kit::action_btn(
                "Re-separate",
                Some(icons::UiIcon::Reset),
                kit::ButtonVariant::Ghost,
                None,
                &ctx,
            );
            resep_btn.set_focusable(false);
            resep_btn.set_focus_on_click(false);
            let app_rs = app.clone();
            let sl_rs = item.slug.clone();
            let tl_rs = item.title.clone();
            resep_btn.connect_clicked(move |_| {
                set_songs_open(&app_rs, false);
                open_stem_dialog(&app_rs, Some((sl_rs.clone(), tl_rs.clone())));
            });
            actions.append(&resep_btn);
            sub.append(&actions);

            let bundle_actions = gtk4::Box::new(Orientation::Horizontal, 4);
            let export_btn = kit::action_btn(
                "Export Bundle…",
                Some(icons::UiIcon::ExtLink),
                kit::ButtonVariant::Ghost,
                Some(EXPORT_BUNDLE_HELP),
                &ctx,
            );
            export_btn.set_hexpand(true);
            export_btn.set_focusable(false);
            export_btn.set_focus_on_click(false);
            let app_exb = app.clone();
            let sl_exb = item.slug.clone();
            let tl_exb = item.title.clone();
            export_btn.connect_clicked(move |_| {
                open_export_bundle_view(&app_exb, &sl_exb, &tl_exb);
            });
            bundle_actions.append(&export_btn);
            sub.append(&bundle_actions);
            sub.append(&err_lbl);

            song_block.append(&sub);
        }

        rows_box.append(&song_block);
    }
}

fn collapse_bias_presets_dropdown(app: &Rc<RefCell<App>>) {
    set_floating_submenu_open(app, OverlayId::BiasPresets, false);
}

pub(super) fn rebuild_bias_presets(app: &Rc<RefCell<App>>) {
    let (container, proj, cur_uuid, cur_set_id, ctx) = {
        let a = app.borrow();
        let Some(box_w) = a
            .shell
            .as_ref()
            .map(|_s| _s.transport.bias.presets_box.clone())
        else {
            return;
        };
        let all_p = BiasLibrary::global().list_presets();
        let pc_m = BiasLibrary::global().load_preset_pc_map();
        let cur_slug = a
            .setup_session
            .song()
            .map(|s| s.slug.clone())
            .unwrap_or_default();
        let (preset_uuid, preset_name, preset_bank, preset_set_active, active_set_id) =
            match a.setup_session.active_setup() {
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
        let proj = crate::song_picker::project(
            &a.catalog,
            &all_p,
            &pc_m,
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
            let plan = {
                let mut a = app_p.borrow_mut();
                let all_p = BiasLibrary::global().list_presets();
                a.run_setup_transition(|session, catalog| {
                    session.activate(
                        catalog,
                        &all_p,
                        crate::setup_session::ActivationRequest {
                            song_slug: &sl_p,
                            target: crate::setup_session::ActivationTarget::PresetSet {
                                set: set_clone.clone(),
                                member0_bank: member0_bank.clone(),
                            },
                            skip_if_same_song: false,
                            persist_prefs: true,
                        },
                        |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
                    )
                })
            };
            execute_setup_plan(&app_p, plan);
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
            let plan = {
                let mut a = app_p.borrow_mut();
                let all_p = BiasLibrary::global().list_presets();
                a.run_setup_transition(|session, catalog| {
                    session.activate(
                        catalog,
                        &all_p,
                        crate::setup_session::ActivationRequest {
                            song_slug: &sl_p,
                            target: crate::setup_session::ActivationTarget::StandalonePreset(
                                p_clone.clone(),
                            ),
                            skip_if_same_song: false,
                            persist_prefs: true,
                        },
                        |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
                    )
                })
            };
            execute_setup_plan(&app_p, plan);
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
                    let res = {
                        let mut a = app_u.borrow_mut();
                        a.catalog.unlink_preset_from_song(&uuid_u, &sl_u)
                    };
                    match res {
                        Ok(removed) => {
                            if removed {
                                let plan = {
                                    let mut a = app_u.borrow_mut();
                                    let all_p = BiasLibrary::global().list_presets();
                                    a.run_setup_transition(|session, catalog| {
                                        session.reconcile_after_catalog_change(catalog, &all_p)
                                    })
                                };
                                execute_setup_plan(&app_u, plan);
                                rebuild_bias_presets(&app_u);
                            }
                        }
                        Err(e) => {
                            eprintln!("failed to unlink preset '{uuid_u}' from '{sl_u}': {e}");
                            err_c.set_label(&format!("Failed to unlink Preset: {e}"));
                            err_c.set_visible(true);
                        }
                    }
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
            app.borrow().setup_session.active_setup(),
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
        let plan = {
            let mut a = app_n.borrow_mut();
            let all_p = BiasLibrary::global().list_presets();
            a.run_setup_transition(|session, catalog| {
                session.activate(
                    catalog,
                    &all_p,
                    crate::setup_session::ActivationRequest {
                        song_slug: &sl_n,
                        target: crate::setup_session::ActivationTarget::NoPreset,
                        skip_if_same_song: false,
                        persist_prefs: true,
                    },
                    |_| 1,
                )
            })
        };
        execute_setup_plan(&app_n, plan);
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
                a.catalog.link_preset_to_song(&pu, &sl)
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

pub(super) fn refresh_songs_add_btn(a: &App) {
    let running = a.stem_running_slug.is_some();
    let label = format_songs_add_label(a.stem_running_slug.as_deref(), a.stem_progress);
    if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.drawers.songs.add_lbl) {
        lbl.set_label(&label);
    }
    if let Some(btn) = a.shell.as_ref().map(|_s| &_s.drawers.songs.add_btn) {
        kit::set_state(btn, kit::UiState::Active, running);
    }
    if let Some(icon) = a.shell.as_ref().map(|_s| &_s.drawers.songs.add_icon) {
        icon.set_active(running);
    }
}

pub(super) fn sync_app_after_preset_set_change(
    app: &Rc<RefCell<App>>,
    slug: &str,
    deleted_id: Option<&str>,
    updated_id: Option<&str>,
) {
    let _ = (slug, updated_id);
    let plan = {
        let mut a = app.borrow_mut();
        let all_p = BiasLibrary::global().list_presets();
        let plan = a.run_setup_transition(|session, catalog| {
            session.reconcile_after_catalog_change(catalog, &all_p)
        });
        let _ = deleted_id;
        plan
    };
    execute_setup_plan(app, plan);
    if app.borrow().dropdowns.is_open(OverlayId::Songs) {
        rebuild_songs_rows(app);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresetSetInst {
    Bass,
    Guitar,
}

impl PresetSetInst {
    fn from_str(s: &str) -> Self {
        if s == "guitar" {
            Self::Guitar
        } else {
            Self::Bass
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Bass => "bass",
            Self::Guitar => "guitar",
        }
    }
}

/// Pushes the Preset Set editor as an inline view inside Songs Drawer's `SheetFrame`.
pub(super) fn open_preset_set_dialog(
    app: &Rc<RefCell<App>>,
    slug: &str,
    song_title: &str,
    edit_set: Option<song_catalog::PresetSet>,
    open_copy_picker: bool,
) {
    // Ensure Songs Drawer is open on Catalog with this Song expanded so popping returns straight to it.
    {
        let mut a = app.borrow_mut();
        a.songs_tab = SongsDialogTab::Catalog;
        a.songs_expand = Some(slug.to_string());
        sync_songs_dialog_tab_visibility(&a);
        if !a.dropdowns.is_open(OverlayId::Songs) {
            let ctx = dropdown_context(&a);
            let _ = a.dropdowns.open_overlay(OverlayId::Songs, ctx);
            if let Some(drawer) = a.shell.as_ref().map(|_s| &_s.drawers.songs.drawer) {
                drawer.set_visible(true);
            }
            if let Some(btn) = a.shell.as_ref().map(|_s| &_s.header.songs_btn) {
                kit::set_state(btn, kit::UiState::Open, true);
            }
        }
    }

    let (sheet_opt, proj, all_presets, ctx) = {
        let a = app.borrow();
        let all_presets = BiasLibrary::global().list_presets();
        let pc_map = BiasLibrary::global().load_preset_pc_map();
        let default_inst = if a.setup_session.timeline_inst() == "guitar" {
            "guitar"
        } else {
            "bass"
        };
        let proj = crate::preset_set_editor::project(
            &a.catalog,
            slug,
            edit_set.as_ref(),
            default_inst,
            &all_presets,
            &pc_map,
        );
        (
            a.shell.as_ref().map(|_s| _s.drawers.songs.sheet.clone()),
            proj,
            all_presets,
            a.kit_ctx(),
        )
    };
    let Some(sheet) = sheet_opt else {
        return;
    };

    let proj = Rc::new(proj);
    let all_presets = Rc::new(all_presets);
    let editing_id = proj.editing_set_id.clone();
    let candidate_by_uuid: Rc<
        std::collections::HashMap<String, crate::preset_set_editor::PresetSetEditorCandidate>,
    > = Rc::new(
        proj.candidates
            .iter()
            .cloned()
            .map(|c| (c.preset.uuid.clone(), c))
            .collect(),
    );
    let init_label = proj.initial_draft.label.clone();
    let init_inst = PresetSetInst::from_str(&proj.initial_draft.instrument);
    let init_show_all = proj.initial_draft.show_all;
    let has_copyable = !proj.copyable_sets.is_empty();

    let root = gtk4::Box::new(Orientation::Vertical, 8);
    root.set_margin_top(2);
    root.set_margin_bottom(2);

    // Header row: Song subtitle + optional Copy from… toggle
    let song_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let title_txt = if editing_id.is_some() {
        format!("Edit · {song_title}")
    } else {
        format!("New · {song_title}")
    };
    let song_lbl = Label::builder()
        .label(&title_txt)
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&song_lbl, kit::UiClass::TextTitle);
    song_lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
    song_row.append(&song_lbl);

    let copy_panel = gtk4::Box::new(Orientation::Vertical, 4);
    let copy_btn = if editing_id.is_none() {
        let btn = kit::action_btn(
            "Copy from…",
            None,
            kit::ButtonVariant::Ghost,
            Some(kit::HelpSpec {
                title: "Copy Preset Set",
                shortcut: None,
                body: Some(if has_copyable {
                    "Pre-fill from another Song's Preset Set."
                } else {
                    "No Preset Sets on other Songs to copy."
                }),
            }),
            &ctx,
        );
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        btn.set_sensitive(has_copyable);
        kit::set_state(&btn, kit::UiState::Active, open_copy_picker && has_copyable);
        let cp_toggle = copy_panel.clone();
        btn.connect_clicked(move |b| {
            let show = !cp_toggle.is_visible();
            cp_toggle.set_visible(show);
            kit::set_state(b, kit::UiState::Active, show);
        });
        song_row.append(&btn);
        Some(btn)
    } else {
        None
    };
    root.append(&song_row);

    let copy_list_box = gtk4::Box::new(Orientation::Vertical, 4);
    if editing_id.is_none() {
        copy_panel.set_visible(open_copy_picker && has_copyable);
        kit::add_class(&copy_panel, kit::UiClass::Card);
        copy_panel.append(&kit::section_header("COPY FROM ANOTHER SONG"));

        if !has_copyable {
            let empty = Label::builder()
                .label("No Preset Sets on other Songs to copy.")
                .xalign(0.0)
                .wrap(true)
                .build();
            kit::add_class(&empty, kit::UiClass::TextMuted);
            copy_panel.append(&empty);
        } else {
            let copy_scroll = ScrolledWindow::new();
            copy_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
            copy_scroll.set_propagate_natural_height(true);
            copy_scroll.set_max_content_height(150);
            copy_scroll.set_child(Some(&copy_list_box));
            copy_panel.append(&copy_scroll);
        }
        root.append(&copy_panel);
    }

    // Name input
    let name_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let name_lbl = kit::section_header("NAME");
    name_lbl.set_size_request(72, -1);
    let name_entry = Entry::builder()
        .placeholder_text("e.g. Live Set")
        .hexpand(true)
        .build();
    name_entry.set_text(&init_label);
    kit::add_class(&name_entry, kit::UiClass::Input);
    name_row.append(&name_lbl);
    name_row.append(&name_entry);
    root.append(&name_row);

    // Instrument segmented group
    let draft = Rc::new(RefCell::new(proj.initial_draft.clone()));
    let dirty = Rc::new(RefCell::new(false));
    let action_err: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    type RebuildCbCell = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
    let rebuild_fn: RebuildCbCell = Rc::new(RefCell::new(None));

    let inst_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let inst_lbl = kit::section_header("INSTRUMENT");
    inst_lbl.set_size_request(72, -1);
    let d_i = draft.clone();
    let dirty_i = dirty.clone();
    let err_i = action_err.clone();
    let rf_i = rebuild_fn.clone();
    let all_presets_i = all_presets.clone();
    let inst_seg = kit::segmented_group(
        &[
            (PresetSetInst::Bass, "Bass", None),
            (PresetSetInst::Guitar, "Guitar", None),
        ],
        init_inst,
        &ctx,
        move |inst| {
            if d_i
                .borrow_mut()
                .set_instrument(inst.as_str(), &all_presets_i)
            {
                *dirty_i.borrow_mut() = true;
                *err_i.borrow_mut() = None;
                if let Some(ref f) = *rf_i.borrow() {
                    f();
                }
            }
        },
    );
    inst_row.append(&inst_lbl);
    inst_row.append(&inst_seg.widget);
    root.append(&inst_row);

    // Selected presets
    let sel_hdr_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let sel_hdr = kit::section_header("SELECTED PRESETS (2–4)");
    sel_hdr.set_hexpand(true);
    let sel_count_lbl = Label::builder().label("").xalign(1.0).build();
    kit::add_class(&sel_count_lbl, kit::UiClass::TextMono);
    kit::add_class(&sel_count_lbl, kit::UiClass::TextMuted);
    sel_hdr_row.append(&sel_hdr);
    sel_hdr_row.append(&sel_count_lbl);
    root.append(&sel_hdr_row);

    let sel_box = gtk4::Box::new(Orientation::Vertical, 4);
    root.append(&sel_box);

    // Available presets + custom switch_row (replaces legacy CheckButton)
    let avail_hdr = kit::section_header("AVAILABLE PRESETS");
    root.append(&avail_hdr);

    let d_sa = draft.clone();
    let rf_sa = rebuild_fn.clone();
    let show_all_sw = kit::switch_row("Show all presets", init_show_all, None, &ctx, move |on| {
        d_sa.borrow_mut().set_show_all(on);
        if let Some(ref f) = *rf_sa.borrow() {
            f();
        }
    });
    root.append(&show_all_sw.row);

    let avail_scroll = ScrolledWindow::new();
    avail_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    avail_scroll.set_propagate_natural_height(true);
    avail_scroll.set_min_content_height(90);
    avail_scroll.set_max_content_height(180);
    let avail_box = gtk4::Box::new(Orientation::Vertical, 4);
    avail_scroll.set_child(Some(&avail_box));
    root.append(&avail_scroll);

    let err_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&err_lbl, kit::UiClass::Banner);
    kit::set_tone(&err_lbl, kit::Tone::Danger);
    err_lbl.set_visible(false);
    root.append(&err_lbl);

    // Inline editor footer
    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    if let Some(ref id_del_src) = editing_id {
        let app_del = app.clone();
        let slug_del = slug.to_string();
        let id_del = id_del_src.clone();
        let err_del = action_err.clone();
        let err_lbl_del = err_lbl.clone();
        let del_cb = kit::confirm_btn(
            "Delete",
            "Confirm?",
            Some(icons::UiIcon::Trash),
            None,
            &ctx,
            move || {
                let res = {
                    let mut a = app_del.borrow_mut();
                    a.catalog.delete_manual_preset_set(&slug_del, &id_del)
                };
                match res {
                    Ok(()) => {
                        sync_app_after_preset_set_change(&app_del, &slug_del, Some(&id_del), None);
                        pop_songs_sheet_view(&app_del);
                    }
                    Err(e) => {
                        eprintln!("preset set delete failed: {e}");
                        let msg = format!("Delete failed: {e}");
                        *err_del.borrow_mut() = Some(msg.clone());
                        err_lbl_del.set_label(&msg);
                        err_lbl_del.set_visible(true);
                    }
                }
            },
        );
        del_cb.button.set_focusable(false);
        del_cb.button.set_focus_on_click(false);
        footer.append(&del_cb.button);
    }

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&spacer);

    let cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Ghost, None, &ctx);
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    let app_cancel = app.clone();
    cancel_btn.connect_clicked(move |_| {
        pop_songs_sheet_view(&app_cancel);
    });
    footer.append(&cancel_btn);

    let save_btn = kit::action_btn(
        if editing_id.is_some() {
            "Save"
        } else {
            "Create"
        },
        None,
        kit::ButtonVariant::Primary,
        None,
        &ctx,
    );
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    footer.append(&save_btn);
    root.append(&footer);

    let sync_validation = {
        let proj_c = proj.clone();
        let all_presets_c = all_presets.clone();
        let save_btn_c = save_btn.clone();
        let err_lbl_c = err_lbl.clone();
        let draft_c = draft.clone();
        let dirty_c = dirty.clone();
        let action_err_c = action_err.clone();
        Rc::new(move || {
            let d = draft_c.borrow();
            let err = proj_c.validation_error(&d, &all_presets_c);
            save_btn_c.set_sensitive(proj_c.is_saveable(&d, &all_presets_c));
            if let Some(ref msg) = *action_err_c.borrow() {
                err_lbl_c.set_label(msg);
                err_lbl_c.set_visible(true);
            } else if *dirty_c.borrow()
                && let Some(msg) = err
            {
                err_lbl_c.set_label(&msg);
                err_lbl_c.set_visible(true);
            } else {
                err_lbl_c.set_visible(false);
            }
        })
    };

    let rebuild_cb: Rc<dyn Fn()> = {
        let draft_c = draft.clone();
        let dirty_c = dirty.clone();
        let action_err_c = action_err.clone();
        let proj_c = proj.clone();
        let inst_seg_c = inst_seg.clone();
        let sel_count_c = sel_count_lbl.clone();
        let sel_box_c = sel_box.clone();
        let avail_box_c = avail_box.clone();
        let cand_by_uuid_c = candidate_by_uuid.clone();
        let sync_val_c = sync_validation.clone();
        let rebuild_holder = rebuild_fn.clone();
        let ctx_c = ctx.clone();

        Rc::new(move || {
            let (inst, members, show_all) = {
                let d = draft_c.borrow();
                (d.instrument.clone(), d.members.clone(), d.show_all)
            };
            inst_seg_c.set_active(PresetSetInst::from_str(&inst));
            sel_count_c.set_label(&format_preset_set_count_label(members.len()));

            clear_box(&sel_box_c);
            if members.is_empty() {
                let empty = Label::builder()
                    .label("Add 2–4 Presets below in the order you want Scenes 1..N.")
                    .xalign(0.0)
                    .wrap(true)
                    .build();
                kit::add_class(&empty, kit::UiClass::TextMuted);
                sel_box_c.append(&empty);
            } else {
                let len = members.len();
                for (idx, uuid) in members.iter().enumerate() {
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    kit::add_class(&row, kit::UiClass::Card);
                    let range_lbl = Label::builder()
                        .label(preset_set_scene_range_label(idx))
                        .build();
                    kit::add_class(&range_lbl, kit::UiClass::Badge);
                    row.append(&range_lbl);

                    let cand_opt = cand_by_uuid_c.get(uuid);
                    let display = cand_opt
                        .map(|c| {
                            song_catalog::preset_short_label(
                                &c.preset.name,
                                &proj_c.song_title,
                                &proj_c.match_prefixes,
                            )
                        })
                        .unwrap_or_else(|| format!("Missing ({uuid})"));
                    let nl = Label::builder()
                        .label(&display)
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    kit::add_class(&nl, kit::UiClass::TextBody);
                    nl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    row.append(&nl);

                    if cand_opt.map(|c| c.missing_pc).unwrap_or(true) {
                        row.append(&kit::pill_label(
                            "MIDI Sync",
                            kit::Tone::Warn,
                            Some(MIDI_SYNC_HELP),
                            &ctx_c,
                        ));
                    }

                    let up_ib = kit::icon_btn(
                        icons::UiIcon::Up,
                        kit::ButtonVariant::FlatIcon,
                        kit::HelpSpec {
                            title: "Move up",
                            shortcut: None,
                            body: None,
                        },
                        &ctx_c,
                    );
                    up_ib.button.set_focusable(false);
                    up_ib.button.set_focus_on_click(false);
                    up_ib.button.set_sensitive(idx > 0);
                    let d_u = draft_c.clone();
                    let dirty_u = dirty_c.clone();
                    let err_u = action_err_c.clone();
                    let rh_u = rebuild_holder.clone();
                    up_ib.button.connect_clicked(move |_| {
                        if d_u.borrow_mut().move_member(idx, -1) {
                            *dirty_u.borrow_mut() = true;
                            *err_u.borrow_mut() = None;
                            if let Some(ref f) = *rh_u.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&up_ib.button);

                    let dn_ib = kit::icon_btn(
                        icons::UiIcon::Down,
                        kit::ButtonVariant::FlatIcon,
                        kit::HelpSpec {
                            title: "Move down",
                            shortcut: None,
                            body: None,
                        },
                        &ctx_c,
                    );
                    dn_ib.button.set_focusable(false);
                    dn_ib.button.set_focus_on_click(false);
                    dn_ib.button.set_sensitive(idx + 1 < len);
                    let d_d = draft_c.clone();
                    let dirty_d = dirty_c.clone();
                    let err_d = action_err_c.clone();
                    let rh_d = rebuild_holder.clone();
                    dn_ib.button.connect_clicked(move |_| {
                        if d_d.borrow_mut().move_member(idx, 1) {
                            *dirty_d.borrow_mut() = true;
                            *err_d.borrow_mut() = None;
                            if let Some(ref f) = *rh_d.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&dn_ib.button);

                    let rm_ib = kit::icon_btn(
                        icons::UiIcon::Close,
                        kit::ButtonVariant::FlatIcon,
                        kit::HelpSpec {
                            title: "Remove preset",
                            shortcut: None,
                            body: None,
                        },
                        &ctx_c,
                    );
                    rm_ib.button.set_focusable(false);
                    rm_ib.button.set_focus_on_click(false);
                    let d_r = draft_c.clone();
                    let dirty_r = dirty_c.clone();
                    let err_r = action_err_c.clone();
                    let rh_r = rebuild_holder.clone();
                    let uuid_r = uuid.clone();
                    rm_ib.button.connect_clicked(move |_| {
                        if d_r.borrow_mut().remove_member(&uuid_r) {
                            *dirty_r.borrow_mut() = true;
                            *err_r.borrow_mut() = None;
                            if let Some(ref f) = *rh_r.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&rm_ib.button);

                    sel_box_c.append(&row);
                }
            }

            clear_box(&avail_box_c);
            let d_snap = draft_c.borrow().clone();
            let candidates = proj_c.eligible_candidates(&d_snap, show_all);

            if candidates.is_empty() {
                let msg = if show_all {
                    "No more available Presets for this Instrument."
                } else {
                    "No more linked Presets. Enable \"Show all presets\" to include others."
                };
                let empty = Label::builder().label(msg).xalign(0.0).wrap(true).build();
                kit::add_class(&empty, kit::UiClass::TextMuted);
                avail_box_c.append(&empty);
            } else {
                let can_add = members.len() < song_catalog::MAX_PRESET_SET_MEMBERS;
                for c in candidates {
                    let p = &c.preset;
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    kit::add_class(&row, kit::UiClass::Card);
                    let nl = Label::builder()
                        .label(&p.name)
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    kit::add_class(&nl, kit::UiClass::TextBody);
                    nl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    row.append(&nl);

                    if !c.is_linked_to_song {
                        let pill_txt = c.shared_badge().unwrap_or_else(|| "Unlinked".to_string());
                        row.append(&kit::pill_label(
                            &pill_txt,
                            kit::Tone::Neutral,
                            None,
                            &ctx_c,
                        ));
                    }
                    if c.missing_pc {
                        row.append(&kit::pill_label(
                            "MIDI Sync",
                            kit::Tone::Warn,
                            Some(MIDI_SYNC_HELP),
                            &ctx_c,
                        ));
                    }

                    let add_btn = kit::action_btn(
                        "Add",
                        Some(icons::UiIcon::Plus),
                        kit::ButtonVariant::Action,
                        None,
                        &ctx_c,
                    );
                    add_btn.set_focusable(false);
                    add_btn.set_focus_on_click(false);
                    add_btn.set_sensitive(can_add);
                    let d_a = draft_c.clone();
                    let dirty_a = dirty_c.clone();
                    let err_a = action_err_c.clone();
                    let proj_a = proj_c.clone();
                    let rh_a = rebuild_holder.clone();
                    let uuid_a = p.uuid.clone();
                    add_btn.connect_clicked(move |_| {
                        let res = d_a
                            .borrow_mut()
                            .add_member(&uuid_a, &proj_a.claimed_by_other_manual);
                        *dirty_a.borrow_mut() = true;
                        match res {
                            Ok(()) => {
                                *err_a.borrow_mut() = None;
                            }
                            Err(e) => {
                                *err_a.borrow_mut() = Some(e);
                            }
                        }
                        if let Some(ref f) = *rh_a.borrow() {
                            f();
                        }
                    });
                    row.append(&add_btn);
                    avail_box_c.append(&row);
                }
            }

            sync_val_c();
        })
    };
    *rebuild_fn.borrow_mut() = Some(rebuild_cb.clone());

    if editing_id.is_none() && has_copyable {
        for c in &proj.copyable_sets {
            let btn = Button::new();
            kit::add_class(&btn, kit::UiClass::BtnCardRow);
            btn.set_focusable(false);
            btn.set_focus_on_click(false);

            let col = gtk4::Box::new(Orientation::Vertical, 2);
            let top = gtk4::Box::new(Orientation::Horizontal, 6);
            let lbl = Label::builder()
                .label(&c.label)
                .xalign(0.0)
                .hexpand(true)
                .build();
            kit::add_class(&lbl, kit::UiClass::TextBody);
            lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
            top.append(&lbl);

            top.append(&kit::pill_label(
                if c.instrument == "guitar" {
                    "Guitar"
                } else {
                    "Bass"
                },
                kit::Tone::Neutral,
                None,
                &ctx,
            ));
            top.append(&kit::pill_label(
                match c.origin {
                    song_catalog::PresetSetOrigin::AutoGrouped => "Auto",
                    song_catalog::PresetSetOrigin::Manual => "Manual",
                },
                kit::Tone::Neutral,
                None,
                &ctx,
            ));
            top.append(&kit::pill_label(
                &format!("{} Presets", c.member_uuids.len()),
                kit::Tone::Neutral,
                None,
                &ctx,
            ));
            col.append(&top);

            let detail = format!("{} · {}", c.source_song_title, c.member_names.join(", "));
            let sub_lbl = Label::builder()
                .label(&detail)
                .xalign(0.0)
                .hexpand(true)
                .build();
            kit::add_class(&sub_lbl, kit::UiClass::TextMono);
            kit::add_class(&sub_lbl, kit::UiClass::TextMuted);
            sub_lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
            col.append(&sub_lbl);

            btn.set_child(Some(&col));

            let d_cp = draft.clone();
            let dirty_cp = dirty.clone();
            let err_cp = action_err.clone();
            let ne_cp = name_entry.clone();
            let panel_cp = copy_panel.clone();
            let copy_btn_cp = copy_btn.clone();
            let rf_cp = rebuild_cb.clone();
            let copy_source = c.clone();
            btn.connect_clicked(move |_| {
                let next_label = {
                    let mut d = d_cp.borrow_mut();
                    d.apply_copy_source(&copy_source);
                    d.label.clone()
                };
                *dirty_cp.borrow_mut() = true;
                *err_cp.borrow_mut() = None;
                ne_cp.set_text(&next_label);
                panel_cp.set_visible(false);
                if let Some(ref b) = copy_btn_cp {
                    kit::set_state(b, kit::UiState::Active, false);
                }
                rf_cp();
            });
            copy_list_box.append(&btn);
        }
    }

    let d_ne = draft.clone();
    let dirty_ne = dirty.clone();
    let err_ne = action_err.clone();
    let sync_val_ne = sync_validation.clone();
    name_entry.connect_changed(move |entry| {
        d_ne.borrow_mut().set_label(entry.text().to_string());
        *dirty_ne.borrow_mut() = true;
        *err_ne.borrow_mut() = None;
        sync_val_ne();
    });

    {
        let app_sv = app.clone();
        let slug_sv = slug.to_string();
        let edit_id_sv = editing_id.clone();
        let all_presets_sv = all_presets.clone();
        let draft_sv = draft.clone();
        let err_sv = action_err.clone();
        let sync_val_sv = sync_validation.clone();
        save_btn.connect_clicked(move |_| {
            let (label, inst, members) = {
                let d = draft_sv.borrow();
                (d.label.clone(), d.instrument.clone(), d.members.clone())
            };
            let res = {
                let mut a = app_sv.borrow_mut();
                if let Some(ref id) = edit_id_sv {
                    a.catalog.update_manual_preset_set(
                        &slug_sv,
                        id,
                        &label,
                        &inst,
                        &members,
                        &all_presets_sv,
                    )
                } else {
                    a.catalog.create_manual_preset_set(
                        &slug_sv,
                        &label,
                        &inst,
                        &members,
                        &all_presets_sv,
                    )
                }
            };
            match res {
                Ok(saved) => {
                    sync_app_after_preset_set_change(&app_sv, &slug_sv, None, Some(&saved.id));
                    pop_songs_sheet_view(&app_sv);
                }
                Err(e) => {
                    eprintln!("preset set save failed: {e}");
                    *err_sv.borrow_mut() = Some(e);
                    sync_val_sv();
                }
            }
        });
    }

    rebuild_cb();
    sheet.set_footer_visible(false);
    sheet.push_view("Catalog", &root);
    sync_songs_sheet_bounds(&app.borrow());
}

fn available_bundle_instruments(
    track_paths: &std::collections::BTreeMap<String, PathBuf>,
) -> Vec<&'static str> {
    song_catalog::MIX_INST_KEYS
        .iter()
        .copied()
        .filter(|inst| {
            track_paths.contains_key(*inst) || track_paths.contains_key(&format!("no_{inst}"))
        })
        .collect()
}

fn format_instrument_label(inst: &str) -> &'static str {
    match inst {
        "bass" => "Bass",
        "guitar" => "Guitar",
        "vocals" => "Vocals",
        "drums" => "Drums",
        _ => "Instrument",
    }
}

fn format_import_preview_summary(preview: &crate::song_bundle::ImportPreview) -> String {
    let mut parts = Vec::new();
    let mix_count = preview.audio_mixes.len();
    parts.push(format!(
        "{mix_count} Audio Mix{}",
        if mix_count == 1 { "" } else { "es" }
    ));
    if let Some(ref fmt) = preview.format {
        let label = match preview.bitrate.as_deref() {
            Some(br) => format!("{} {br}", fmt.to_ascii_uppercase()),
            None => fmt.to_ascii_uppercase(),
        };
        parts.push(label);
    }
    if preview.has_tabs {
        parts.push("Tabs included".to_string());
    }
    if preview.loop_count > 0 {
        parts.push(format!(
            "{} Loop{}",
            preview.loop_count,
            if preview.loop_count == 1 { "" } else { "s" }
        ));
    }
    parts.join(" · ")
}

fn import_conflict_banner(preview: &crate::song_bundle::ImportPreview) -> (kit::Tone, String) {
    if preview.existing_has_lossless {
        (
            kit::Tone::Danger,
            format!(
                "Warning: '{}' already exists locally with lossless .flac Audio Mixes. Overwriting will replace them with this Song Bundle. Local Presets, Preset Sets, and Mastery State will be preserved.",
                preview.slug
            ),
        )
    } else {
        (
            kit::Tone::Warn,
            format!(
                "'{}' already exists locally. Overwriting will replace its Audio Mixes and Tabs. Local Presets, Preset Sets, and Mastery State will be preserved.",
                preview.slug
            ),
        )
    }
}

fn zip_file_filter_store() -> gio::ListStore {
    let filter = FileFilter::new();
    filter.set_name(Some("Song Bundle (*.zip)"));
    filter.add_pattern("*.zip");
    let filters = gio::ListStore::new::<FileFilter>();
    filters.append(&filter);
    filters
}

fn next_action_token(counter: &Cell<u64>) -> u64 {
    let next = counter.get().wrapping_add(1);
    counter.set(next);
    next
}

pub(super) fn open_export_bundle_view(app: &Rc<RefCell<App>>, slug: &str, song_title: &str) {
    use crate::song_bundle::{BundleFormat, ExportOptions};

    let (sheet_opt, avail_insts, has_tabs, default_dest, parent_win, ctx) = {
        let a = app.borrow();
        let tracks = a.catalog.song_track_paths(slug);
        let avail = available_bundle_instruments(&tracks);
        let tabs_cfg = a.catalog.song_tabs_cfg(slug);
        let has_tabs = !tabs_cfg.file.trim().is_empty();
        let opts = ExportOptions {
            slug: slug.to_string(),
            format: BundleFormat::M4a,
            bitrate: BundleFormat::M4a.default_bitrate(),
            instruments: None,
            include_tabs: has_tabs,
            zip: true,
            out: None,
        };
        let dest =
            crate::song_bundle::resolve_export_output_path(&opts, &crate::util::exports_dir_path());
        (
            a.shell.as_ref().map(|s| s.drawers.songs.sheet.clone()),
            avail,
            has_tabs,
            dest,
            a.win.clone(),
            a.kit_ctx(),
        )
    };
    let Some(sheet) = sheet_opt else {
        return;
    };

    let root = gtk4::Box::new(Orientation::Vertical, 8);
    root.set_margin_top(2);
    root.set_margin_bottom(2);

    // Header
    let hdr_row = gtk4::Box::new(Orientation::Vertical, 2);
    let title_lbl = Label::builder()
        .label("Export Song Bundle")
        .xalign(0.0)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextTitle);
    hdr_row.append(&title_lbl);

    let sub_lbl = Label::builder()
        .label(format!("{song_title} · {slug}"))
        .xalign(0.0)
        .build();
    kit::add_class(&sub_lbl, kit::UiClass::TextMuted);
    kit::add_class(&sub_lbl, kit::UiClass::TextMicro);
    sub_lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
    hdr_row.append(&sub_lbl);
    root.append(&hdr_row);

    // Format segmented group
    let format_state = Rc::new(Cell::new(BundleFormat::M4a));
    root.append(&kit::section_header("FORMAT"));
    let fmt_for_cb = format_state.clone();
    let fmt_seg = kit::segmented_group(
        &stem_dialog::bundle_format_items(),
        BundleFormat::M4a,
        &ctx,
        move |fmt| {
            fmt_for_cb.set(fmt);
        },
    );
    fmt_seg.widget.set_halign(Align::Fill);
    fmt_seg.widget.set_homogeneous(true);
    root.append(&fmt_seg.widget);

    // Instruments
    root.append(&kit::section_header("INSTRUMENTS"));
    let full_note = Label::builder()
        .label("Full Audio Mix is always included.")
        .xalign(0.0)
        .wrap(true)
        .build();
    kit::add_class(&full_note, kit::UiClass::TextMicro);
    kit::add_class(&full_note, kit::UiClass::TextMuted);
    root.append(&full_note);

    let inst_switches: Rc<Vec<(&'static str, kit::SwitchRow)>> = Rc::new(
        avail_insts
            .iter()
            .map(|&inst| {
                let sw = kit::switch_row(format_instrument_label(inst), true, None, &ctx, |_| {});
                root.append(&sw.row);
                (inst, sw)
            })
            .collect(),
    );
    if inst_switches.is_empty() {
        let none_lbl = Label::builder()
            .label("No separate instrument Audio Mixes found on disk.")
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&none_lbl, kit::UiClass::TextMuted);
        root.append(&none_lbl);
    }

    // Include Tabs
    let tabs_switch = if has_tabs {
        let sw = kit::switch_row(
            "Include Tabs",
            true,
            Some(kit::HelpSpec {
                title: "Include Tabs",
                shortcut: None,
                body: None,
            }),
            &ctx,
            |_| {},
        );
        root.append(&sw.row);
        Some(sw)
    } else {
        None
    };

    // Destination
    root.append(&kit::section_header("DESTINATION"));
    let dest_path = Rc::new(RefCell::new(default_dest.clone()));
    let dest_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let dest_lbl = Label::builder()
        .label(default_dest.display().to_string())
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&dest_lbl, kit::UiClass::TextMono);
    kit::add_class(&dest_lbl, kit::UiClass::TextMuted);
    dest_lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::Middle);
    dest_row.append(&dest_lbl);

    let choose_btn = kit::action_btn(
        "Choose…",
        Some(icons::UiIcon::Folder),
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    choose_btn.set_focusable(false);
    choose_btn.set_focus_on_click(false);
    dest_row.append(&choose_btn);
    root.append(&dest_row);

    // Inline progress & status banner
    let progress_bar = ProgressBar::new();
    progress_bar.set_fraction(0.0);
    progress_bar.set_visible(false);
    root.append(&progress_bar);

    let status_lbl = Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    kit::add_class(&status_lbl, kit::UiClass::Banner);
    root.append(&status_lbl);

    // Footer actions
    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&spacer);

    let cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Ghost, None, &ctx);
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    footer.append(&cancel_btn);

    let export_btn = kit::action_btn(
        "Export Bundle",
        Some(icons::UiIcon::ExtLink),
        kit::ButtonVariant::Primary,
        None,
        &ctx,
    );
    export_btn.set_focusable(false);
    export_btn.set_focus_on_click(false);
    footer.append(&export_btn);
    root.append(&footer);

    // Choose destination via native GTK Save FileDialog
    {
        let dest_c = dest_path.clone();
        let lbl_c = dest_lbl.clone();
        let win_c = parent_win.clone();
        choose_btn.connect_clicked(move |_| {
            let cur = dest_c.borrow().clone();
            let dialog = FileDialog::builder().title("Save Song Bundle").build();
            if let Some(parent) = cur.parent() {
                dialog.set_initial_folder(Some(&gio::File::for_path(parent)));
            }
            if let Some(name) = cur.file_name().and_then(|n| n.to_str()) {
                dialog.set_initial_name(Some(name));
            }
            let filters = zip_file_filter_store();
            dialog.set_filters(Some(&filters));

            let dest_cb = dest_c.clone();
            let lbl_cb = lbl_c.clone();
            dialog.save(Some(&win_c), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    lbl_cb.set_label(&path.display().to_string());
                    *dest_cb.borrow_mut() = path;
                }
            });
        });
    }

    let action_gen = Rc::new(Cell::new(0u64));
    {
        let gen_d = action_gen.clone();
        root.connect_destroy(move |_| {
            next_action_token(&gen_d);
        });
    }
    let set_controls_sensitive: Rc<dyn Fn(bool)> = {
        let export_c = export_btn.clone();
        let choose_c = choose_btn.clone();
        let fmt_c = fmt_seg.widget.clone();
        let sw_c = inst_switches.clone();
        let tabs_c = tabs_switch.clone();
        Rc::new(move |sensitive: bool| {
            export_c.set_sensitive(sensitive);
            choose_c.set_sensitive(sensitive);
            fmt_c.set_sensitive(sensitive);
            for (_, sw) in sw_c.iter() {
                sw.row.set_sensitive(sensitive);
            }
            if let Some(ref ts) = tabs_c {
                ts.row.set_sensitive(sensitive);
            }
        })
    };

    // Cancel
    {
        let app_c = app.clone();
        let gen_c = action_gen.clone();
        cancel_btn.connect_clicked(move |_| {
            next_action_token(&gen_c);
            pop_songs_sheet_view(&app_c);
        });
    }

    // Export on background thread
    {
        let slug_s = slug.to_string();
        let fmt_c = format_state.clone();
        let sw_c = inst_switches.clone();
        let tabs_c = tabs_switch.clone();
        let dest_c = dest_path.clone();
        let set_sensitive_c = set_controls_sensitive.clone();
        let gen_c = action_gen.clone();
        let prog_c = progress_bar.clone();
        let status_c = status_lbl.clone();
        let cancel_c = cancel_btn.clone();
        export_btn.connect_clicked(move |_| {
            let token = next_action_token(&gen_c);
            let fmt = fmt_c.get();
            let selected_insts: Vec<String> = sw_c
                .iter()
                .filter_map(|(inst, sw)| {
                    if sw.is_active() {
                        Some((*inst).to_string())
                    } else {
                        None
                    }
                })
                .collect();
            let include_tabs = tabs_c.as_ref().is_some_and(|sw| sw.is_active());
            let out_path = dest_c.borrow().clone();

            let opts = ExportOptions {
                slug: slug_s.clone(),
                format: fmt,
                bitrate: fmt.default_bitrate(),
                instruments: Some(selected_insts),
                include_tabs,
                zip: true,
                out: Some(out_path),
            };

            set_sensitive_c(false);
            prog_c.set_fraction(0.0);
            prog_c.set_visible(true);
            status_c.set_label("Exporting Song Bundle…");
            kit::set_tone(&status_c, kit::Tone::Neutral);
            status_c.set_visible(true);

            let set_sensitive_done = set_sensitive_c.clone();
            let gen_tick = gen_c.clone();
            let prog_done = prog_c.clone();
            let status_done = status_c.clone();
            let cancel_done = cancel_c.clone();
            let prog_tick = prog_c.clone();
            let status_tick = status_c.clone();

            let songs_dir = crate::util::songs_dir_path();
            let songs_file = crate::util::songs_file_path();
            let exports_dir = crate::util::exports_dir_path();

            enum ExportMsg {
                Progress(f64, String),
                Done(Result<crate::song_bundle::ExportResult, String>),
            }
            let (tx, rx) = std::sync::mpsc::channel::<ExportMsg>();

            std::thread::spawn(move || {
                let catalog = song_catalog::SongCatalog::new(songs_file, songs_dir.clone());
                let transcoder = crate::ffmpeg_decoder::FfmpegBundleTranscoder;
                let progress_cb = |done: usize, total: usize, stage: &str| {
                    let frac = if total > 0 {
                        done as f64 / total as f64
                    } else {
                        0.0
                    };
                    let _ = tx.send(ExportMsg::Progress(frac.clamp(0.0, 1.0), stage.to_string()));
                };
                let res = crate::song_bundle::export_bundle(
                    &opts,
                    &songs_dir,
                    &catalog,
                    &exports_dir,
                    &transcoder,
                    Some(&progress_cb),
                );
                let _ = tx.send(ExportMsg::Done(res));
            });

            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                if token != gen_tick.get() {
                    return glib::ControlFlow::Break;
                }
                loop {
                    match rx.try_recv() {
                        Ok(ExportMsg::Progress(frac, stage)) => {
                            prog_tick.set_fraction(frac);
                            status_tick.set_label(&stage);
                        }
                        Ok(ExportMsg::Done(res)) => {
                            set_sensitive_done(true);
                            match res {
                                Ok(result) => {
                                    prog_done.set_fraction(1.0);
                                    status_done.set_label(&format!(
                                        "Exported Song Bundle to {}",
                                        result.output_path.display()
                                    ));
                                    kit::set_tone(&status_done, kit::Tone::Ok);
                                    kit::set_button_label(&cancel_done, "Done");
                                }
                                Err(err) => {
                                    prog_done.set_visible(false);
                                    status_done.set_label(&format!("Export failed: {err}"));
                                    kit::set_tone(&status_done, kit::Tone::Danger);
                                }
                            }
                            return glib::ControlFlow::Break;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            return glib::ControlFlow::Continue;
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            set_sensitive_done(true);
                            prog_done.set_visible(false);
                            status_done.set_label("Export worker terminated unexpectedly.");
                            kit::set_tone(&status_done, kit::Tone::Danger);
                            return glib::ControlFlow::Break;
                        }
                    }
                }
            });
        });
    }

    sheet.set_footer_visible(false);
    sheet.push_view("Catalog", &root);
    sync_songs_sheet_bounds(&app.borrow());
}

pub(super) fn open_import_bundle_view(app: &Rc<RefCell<App>>) {
    let (sheet_opt, parent_win, ctx) = {
        let a = app.borrow();
        (
            a.shell.as_ref().map(|s| s.drawers.songs.sheet.clone()),
            a.win.clone(),
            a.kit_ctx(),
        )
    };
    let Some(sheet) = sheet_opt else {
        return;
    };

    let root = gtk4::Box::new(Orientation::Vertical, 8);
    root.set_margin_top(2);
    root.set_margin_bottom(2);

    let title_lbl = Label::builder()
        .label("Import Song Bundle")
        .xalign(0.0)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextTitle);
    root.append(&title_lbl);

    let desc_lbl = Label::builder()
        .label("Select a .zip archive or Song Bundle folder to inspect and import into your local Song Catalog.")
        .xalign(0.0)
        .wrap(true)
        .build();
    kit::add_class(&desc_lbl, kit::UiClass::TextMuted);
    root.append(&desc_lbl);

    // Source chooser row
    let pick_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let pick_zip_btn = kit::action_btn(
        "Choose .zip…",
        Some(icons::UiIcon::Folder),
        kit::ButtonVariant::Primary,
        None,
        &ctx,
    );
    pick_zip_btn.set_hexpand(true);
    pick_zip_btn.set_focusable(false);
    pick_zip_btn.set_focus_on_click(false);
    pick_row.append(&pick_zip_btn);

    let pick_dir_btn = kit::action_btn(
        "Choose Folder…",
        Some(icons::UiIcon::Folder),
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    pick_dir_btn.set_hexpand(true);
    pick_dir_btn.set_focusable(false);
    pick_dir_btn.set_focus_on_click(false);
    pick_row.append(&pick_dir_btn);
    root.append(&pick_row);

    // Preview card (hidden until a bundle is inspected)
    let preview_card = gtk4::Box::new(Orientation::Vertical, 4);
    kit::add_class(&preview_card, kit::UiClass::Card);
    preview_card.set_visible(false);
    let preview_title = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&preview_title, kit::UiClass::TextBody);
    let preview_meta = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&preview_meta, kit::UiClass::TextMono);
    kit::add_class(&preview_meta, kit::UiClass::TextMuted);
    preview_card.append(&preview_title);
    preview_card.append(&preview_meta);
    root.append(&preview_card);

    // Progress & status banner
    let progress_bar = ProgressBar::new();
    progress_bar.set_fraction(0.0);
    progress_bar.set_visible(false);
    root.append(&progress_bar);

    let status_lbl = Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    kit::add_class(&status_lbl, kit::UiClass::Banner);
    root.append(&status_lbl);

    // Footer actions
    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    let load_btn = kit::action_btn("Load Song", None, kit::ButtonVariant::Primary, None, &ctx);
    load_btn.set_focusable(false);
    load_btn.set_focus_on_click(false);
    load_btn.set_visible(false);
    footer.append(&load_btn);

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&spacer);

    let cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Ghost, None, &ctx);
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    footer.append(&cancel_btn);

    let overwrite_btn = kit::action_btn("Overwrite", None, kit::ButtonVariant::Danger, None, &ctx);
    overwrite_btn.set_focusable(false);
    overwrite_btn.set_focus_on_click(false);
    overwrite_btn.set_visible(false);
    footer.append(&overwrite_btn);
    root.append(&footer);

    let selected_source: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    let imported_slug: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let action_gen = Rc::new(Cell::new(0u64));
    {
        let gen_d = action_gen.clone();
        root.connect_destroy(move |_| {
            next_action_token(&gen_d);
        });
    }

    let run_import: Rc<dyn Fn(PathBuf, bool)> = {
        let app_i = app.clone();
        let gen_i = action_gen.clone();
        let pick_zip_i = pick_zip_btn.clone();
        let pick_dir_i = pick_dir_btn.clone();
        let overwrite_i = overwrite_btn.clone();
        let load_i = load_btn.clone();
        let cancel_i = cancel_btn.clone();
        let status_i = status_lbl.clone();
        let prog_i = progress_bar.clone();
        let slug_i = imported_slug.clone();
        Rc::new(move |source_path: PathBuf, force: bool| {
            let token = next_action_token(&gen_i);
            pick_zip_i.set_sensitive(false);
            pick_dir_i.set_sensitive(false);
            overwrite_i.set_sensitive(false);
            load_i.set_visible(false);
            prog_i.set_fraction(0.2);
            prog_i.set_visible(true);
            status_i.set_label("Importing Song Bundle…");
            kit::set_tone(&status_i, kit::Tone::Neutral);
            status_i.set_visible(true);

            let app_d = app_i.clone();
            let gen_tick = gen_i.clone();
            let pick_zip_d = pick_zip_i.clone();
            let pick_dir_d = pick_dir_i.clone();
            let overwrite_d = overwrite_i.clone();
            let load_d = load_i.clone();
            let cancel_d = cancel_i.clone();
            let status_d = status_i.clone();
            let prog_d = prog_i.clone();
            let slug_d = slug_i.clone();

            let songs_dir = crate::util::songs_dir_path();
            let songs_file = crate::util::songs_file_path();

            let (tx, rx) =
                std::sync::mpsc::channel::<Result<crate::song_bundle::ImportResult, String>>();
            std::thread::spawn(move || {
                let mut catalog = song_catalog::SongCatalog::new(songs_file, songs_dir.clone());
                let res = crate::song_bundle::import_bundle(
                    &source_path,
                    &songs_dir,
                    &mut catalog,
                    force,
                );
                let _ = tx.send(res);
            });

            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                if token != gen_tick.get() {
                    return glib::ControlFlow::Break;
                }
                let res = match rx.try_recv() {
                    Ok(res) => res,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        return glib::ControlFlow::Continue;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Err("Import worker terminated unexpectedly.".to_string())
                    }
                };
                pick_zip_d.set_sensitive(true);
                pick_dir_d.set_sensitive(true);
                overwrite_d.set_sensitive(true);
                match res {
                    Ok(result) => {
                        prog_d.set_fraction(1.0);
                        overwrite_d.set_visible(false);
                        *slug_d.borrow_mut() = Some(result.slug.clone());
                        status_d.set_label(&format!(
                            "Imported '{}' ({}) — {} Audio Mix{}.",
                            result.title,
                            result.slug,
                            result.imported_mixes.len(),
                            if result.imported_mixes.len() == 1 {
                                ""
                            } else {
                                "es"
                            }
                        ));
                        kit::set_tone(&status_d, kit::Tone::Ok);
                        load_d.set_visible(true);
                        kit::set_button_label(&cancel_d, "Done");
                        rebuild_songs_rows(&app_d);
                    }
                    Err(err) => {
                        prog_d.set_visible(false);
                        status_d.set_label(&format!("Import failed: {err}"));
                        kit::set_tone(&status_d, kit::Tone::Danger);
                    }
                }
                glib::ControlFlow::Break
            });
        })
    };

    let inspect_selected: Rc<dyn Fn(PathBuf)> = {
        let sel_c = selected_source.clone();
        let gen_c = action_gen.clone();
        let preview_card_c = preview_card.clone();
        let preview_title_c = preview_title.clone();
        let preview_meta_c = preview_meta.clone();
        let status_c = status_lbl.clone();
        let prog_c = progress_bar.clone();
        let overwrite_c = overwrite_btn.clone();
        let load_c = load_btn.clone();
        let cancel_c = cancel_btn.clone();
        let pick_zip_c = pick_zip_btn.clone();
        let pick_dir_c = pick_dir_btn.clone();
        let run_import_c = run_import.clone();

        Rc::new(move |source_path: PathBuf| {
            let token = next_action_token(&gen_c);
            *sel_c.borrow_mut() = Some(source_path.clone());
            kit::set_button_label(&cancel_c, "Cancel");
            pick_zip_c.set_sensitive(false);
            pick_dir_c.set_sensitive(false);
            overwrite_c.set_visible(false);
            load_c.set_visible(false);
            preview_card_c.set_visible(false);
            prog_c.set_visible(false);
            status_c.set_label("Inspecting Song Bundle…");
            kit::set_tone(&status_c, kit::Tone::Neutral);
            status_c.set_visible(true);

            let gen_tick = gen_c.clone();
            let preview_card_d = preview_card_c.clone();
            let preview_title_d = preview_title_c.clone();
            let preview_meta_d = preview_meta_c.clone();
            let status_d = status_c.clone();
            let overwrite_d = overwrite_c.clone();
            let pick_zip_d = pick_zip_c.clone();
            let pick_dir_d = pick_dir_c.clone();
            let run_import_d = run_import_c.clone();
            let src_for_import = source_path.clone();

            let songs_dir = crate::util::songs_dir_path();
            let songs_file = crate::util::songs_file_path();

            let (tx, rx) =
                std::sync::mpsc::channel::<Result<crate::song_bundle::ImportPreview, String>>();
            std::thread::spawn(move || {
                let catalog = song_catalog::SongCatalog::new(songs_file, songs_dir.clone());
                let res = crate::song_bundle::inspect_bundle_with_catalog(
                    &source_path,
                    &songs_dir,
                    &catalog,
                );
                let _ = tx.send(res);
            });

            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                if token != gen_tick.get() {
                    return glib::ControlFlow::Break;
                }
                let res = match rx.try_recv() {
                    Ok(res) => res,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        return glib::ControlFlow::Continue;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Err("Inspection worker terminated unexpectedly.".to_string())
                    }
                };
                pick_zip_d.set_sensitive(true);
                pick_dir_d.set_sensitive(true);
                match res {
                    Ok(preview) => {
                        preview_title_d.set_label(&format!("{} ({})", preview.title, preview.slug));
                        preview_meta_d.set_label(&format_import_preview_summary(&preview));
                        preview_card_d.set_visible(true);
                        if preview.existing_song {
                            let (tone, msg) = import_conflict_banner(&preview);
                            status_d.set_label(&msg);
                            kit::set_tone(&status_d, tone);
                            status_d.set_visible(true);
                            overwrite_d.set_visible(true);
                        } else {
                            overwrite_d.set_visible(false);
                            run_import_d(src_for_import.clone(), false);
                        }
                    }
                    Err(err) => {
                        status_d.set_label(&format!("Invalid Song Bundle: {err}"));
                        kit::set_tone(&status_d, kit::Tone::Danger);
                        status_d.set_visible(true);
                    }
                }
                glib::ControlFlow::Break
            });
        })
    };

    // Choose .zip
    {
        let win_c = parent_win.clone();
        let insp_c = inspect_selected.clone();
        pick_zip_btn.connect_clicked(move |_| {
            let dialog = FileDialog::builder()
                .title("Choose Song Bundle (.zip)")
                .build();
            let filters = zip_file_filter_store();
            dialog.set_filters(Some(&filters));
            let insp_cb = insp_c.clone();
            dialog.open(Some(&win_c), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    insp_cb(path);
                }
            });
        });
    }

    // Choose Folder
    {
        let win_c = parent_win.clone();
        let insp_c = inspect_selected.clone();
        pick_dir_btn.connect_clicked(move |_| {
            let dialog = FileDialog::builder()
                .title("Choose Song Bundle Folder")
                .build();
            let insp_cb = insp_c.clone();
            dialog.select_folder(Some(&win_c), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    insp_cb(path);
                }
            });
        });
    }

    // Overwrite confirmation button
    {
        let sel_c = selected_source.clone();
        let run_c = run_import.clone();
        overwrite_btn.connect_clicked(move |_| {
            if let Some(src) = sel_c.borrow().clone() {
                run_c(src, true);
            }
        });
    }

    // Load newly imported song
    {
        let app_c = app.clone();
        let slug_c = imported_slug.clone();
        let gen_c = action_gen.clone();
        load_btn.connect_clicked(move |_| {
            next_action_token(&gen_c);
            if let Some(slug) = slug_c.borrow().clone() {
                set_songs_open(&app_c, false);
                load_song_by_slug_into_app(&app_c, &slug);
            }
        });
    }

    // Cancel / Done
    {
        let app_c = app.clone();
        let gen_c = action_gen.clone();
        cancel_btn.connect_clicked(move |_| {
            next_action_token(&gen_c);
            pop_songs_sheet_view(&app_c);
        });
    }

    sheet.set_footer_visible(false);
    sheet.push_view("Catalog", &root);
    sync_songs_sheet_bounds(&app.borrow());
}

pub(super) fn load_song_by_slug_into_app(app: &Rc<RefCell<App>>, slug: &str) {
    load_song_by_slug_inner(app, slug, true);
}

pub(super) fn load_song_by_slug_inner(app: &Rc<RefCell<App>>, slug: &str, notify_oob: bool) {
    if notify_oob {
        notify_out_of_band_navigation(app, slug, None);
    }
    let plan = {
        let mut a = app.borrow_mut();
        if a.licks.in_lick_mode() {
            clear_lick_mode_state(&mut a);
        }
        let all_presets = BiasLibrary::global().list_presets();
        a.run_setup_transition(|session, catalog| {
            session.activate(
                catalog,
                &all_presets,
                crate::setup_session::ActivationRequest {
                    song_slug: slug,
                    target: crate::setup_session::ActivationTarget::ResolveSongDefault {
                        prefer_current_if_linked: true,
                    },
                    skip_if_same_song: false,
                    persist_prefs: true,
                },
                |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
            )
        })
    };
    if plan.song_loaded.is_some() || plan.refresh_player_widgets {
        execute_setup_plan(app, plan);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_songs_add_label_shows_live_progress_when_running() {
        assert_eq!(format_songs_add_label(None, 0.0), "Add Song");
        assert_eq!(
            format_songs_add_label(Some("lateralus"), 0.424),
            "Separating lateralus… 42%"
        );
        assert_eq!(
            format_songs_add_label(Some("schism"), 1.2),
            "Separating schism… 100%"
        );
    }

    #[test]
    fn format_preset_set_count_label_reflects_min_threshold() {
        assert_eq!(format_preset_set_count_label(1), "1 / 4 · need 2");
        assert_eq!(format_preset_set_count_label(2), "2 / 4 · 8 Scenes");
        assert_eq!(format_preset_set_count_label(4), "4 / 4 · 16 Scenes");
    }

    #[test]
    fn available_bundle_instruments_detects_isolated_and_backing_tracks() {
        let base = std::env::temp_dir().join("maple_bundle_tracks");
        let mut tracks = std::collections::BTreeMap::new();
        tracks.insert("full".to_string(), base.join("full.flac"));
        tracks.insert("bass".to_string(), base.join("bass.flac"));
        tracks.insert("no_drums".to_string(), base.join("no_drums.flac"));
        assert_eq!(available_bundle_instruments(&tracks), vec!["bass", "drums"]);
    }

    #[test]
    fn import_conflict_banner_escalates_tone_for_lossless_overwrite() {
        let base = crate::song_bundle::ImportPreview {
            slug: "demo-song".to_string(),
            title: "Demo Song".to_string(),
            format: Some("m4a".to_string()),
            bitrate: Some("192k".to_string()),
            audio_mixes: vec![
                ("full".to_string(), "full.m4a".to_string()),
                ("bass".to_string(), "bass.m4a".to_string()),
            ],
            has_tabs: true,
            tab_file: Some("tab.gp".to_string()),
            loop_count: 2,
            has_song_json: true,
            existing_song: true,
            existing_has_lossless: false,
        };
        assert_eq!(
            format_import_preview_summary(&base),
            "2 Audio Mixes · M4A 192k · Tabs included · 2 Loops"
        );
        let (warn_tone, warn_msg) = import_conflict_banner(&base);
        assert_eq!(warn_tone, kit::Tone::Warn);
        assert!(warn_msg.contains("Presets, Preset Sets, and Mastery State"));

        let lossless = crate::song_bundle::ImportPreview {
            existing_has_lossless: true,
            ..base
        };
        let (danger_tone, danger_msg) = import_conflict_banner(&lossless);
        assert_eq!(danger_tone, kit::Tone::Danger);
        assert!(danger_msg.contains("lossless .flac Audio Mixes"));
    }
}
