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
}
