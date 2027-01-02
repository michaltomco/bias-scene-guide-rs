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

pub(super) fn sync_songs_sheet_bounds(a: &App) {
    let Some(s) = shell::try_ui_shell() else {
        return;
    };
    let sheet = &s.songs.sheet;
    let ov_h = Some(s.header.card_overlay.height())
        .filter(|&h| h > 0)
        .unwrap_or_else(|| a.size.1.max(260));
    let top_y = sheet.root.margin_top().max(40);
    let max_h = (ov_h - top_y - 120).clamp(160, 460);
    sheet.set_max_content_height(max_h);
}

/// Pops the top inline view inside Songs Drawer. Returns `true` if a sub-view was popped.
pub(super) fn pop_songs_sheet_view(app: &Rc<RefCell<App>>) -> bool {
    let (popped, depth) = {
        let Some(s) = shell::try_ui_shell() else {
            return false;
        };
        let sheet = &s.songs.sheet;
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

pub(super) fn clear_songs_sheet_views(_a: &App) {
    if let Some(s) = shell::try_ui_shell() {
        let sheet = &s.songs.sheet;
        while sheet.pop_view() {}
        sheet.set_footer_visible(true);
    }
}

pub(super) fn set_songs_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().rec_running() {
            return;
        }
        let tab = app.borrow().songs_tab;
        sync_songs_dialog_tab_visibility(&app.borrow());
        match tab {
            SongsDialogTab::Catalog => rebuild_songs_rows(app),
            SongsDialogTab::Parts => rebuild_parts_rows(app),
            SongsDialogTab::Playlists => rebuild_playlists_tab(app),
        }
    }
    let plan = {
        let mut a = app.borrow_mut();
        if open {
            let ctx = dropdown_context(&a);
            a.core.dropdowns.open_overlay(OverlayId::Songs, ctx)
        } else {
            a.core.dropdowns.close_overlay(OverlayId::Songs)
        }
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn rebuild_songs_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, link_box, proj, cur_slug, expanded_slug, ctx) = {
        let a = app.borrow();
        let Some(s) = shell::try_ui_shell() else {
            return;
        };
        let (rb, lb) = (s.songs.rows_box.clone(), s.songs.link_box.clone());
        let all_p = BiasLibrary::global().list_presets();
        let pc_m = BiasLibrary::global().load_preset_pc_map();
        let cur_slug = a
            .core
            .setup_session
            .song()
            .map(|s| s.slug.clone())
            .unwrap_or_default();
        let proj = crate::song_picker::project(
            &a.core.catalog,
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
            activate_song_setup(
                &app_c,
                &slug_c,
                crate::setup_session::ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                NavigationOrigin::UserNavigation,
                true,
            );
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
                        activate_preset_set_row(
                            &app_load,
                            &sl_load,
                            set_clone.clone(),
                            m0_bank.clone(),
                        );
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
                        activate_standalone_preset_row(&app_load, &sl_load, p_clone.clone());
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
                            unlink_preset_and_refresh(
                                &app_u,
                                &uuid_u,
                                &sl_u,
                                &err_c,
                                rebuild_songs_rows,
                            );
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

pub(super) fn refresh_songs_add_btn(a: &App) {
    let running = a.stem_running_slug.is_some();
    let label = format_songs_add_label(a.stem_running_slug.as_deref(), a.stem_progress);
    if let Some(s) = shell::try_ui_shell() {
        s.songs.add_lbl.set_label(&label);
        kit::set_state(&s.songs.add_btn, kit::UiState::Active, running);
        s.songs.add_icon.set_active(running);
    }
}

/// Unified entry point for every UI **Song**, **Preset**, and **Preset Set** activation.
/// Unconditionally enforces OOB notification for user navigation and **Lick** mode teardown.
pub(super) fn activate_song_setup(
    app: &Rc<RefCell<App>>,
    song_slug: &str,
    target: crate::setup_session::ActivationTarget,
    origin: NavigationOrigin,
    skip_if_same_song: bool,
) -> bool {
    let (plan, close_queue_plan) = {
        let mut a = app.borrow_mut();
        a.core.bias_library = BiasLibrarySnapshot::from_global();
        let effective_origin = if a.routines.suppress_oob_depth > 0 {
            NavigationOrigin::InBandRoutine
        } else {
            origin
        };
        let plan = a
            .core
            .switch_song(song_slug, target, effective_origin, skip_if_same_song, true);
        if plan.exited_lick_mode {
            clear_lick_mode_state(&mut a);
        }
        let close_queue_plan = if !plan.ran && plan.oob_close_queue {
            Some(a.core.dropdowns.close_overlay(OverlayId::PlaylistQueue))
        } else {
            None
        };
        (plan, close_queue_plan)
    };
    if let Some(dp) = plan.dropdown_plan {
        execute_dropdown_plan(app, dp);
    } else if let Some(dp) = close_queue_plan {
        execute_dropdown_plan(app, dp);
    }
    if plan.oob_changed {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
    }
    if plan.ran {
        execute_activated_setup_plan(app, plan.setup_plan, Some(plan.activation));
    }
    plan.ran
}

fn activate_preset_set_row(
    app: &Rc<RefCell<App>>,
    song_slug: &str,
    set: song_catalog::PresetSet,
    member0_bank: String,
) {
    activate_song_setup(
        app,
        song_slug,
        crate::setup_session::ActivationTarget::PresetSet { set, member0_bank },
        NavigationOrigin::UserNavigation,
        false,
    );
}

fn activate_standalone_preset_row(
    app: &Rc<RefCell<App>>,
    song_slug: &str,
    preset: crate::bias_library::PresetInfo,
) {
    activate_song_setup(
        app,
        song_slug,
        crate::setup_session::ActivationTarget::StandalonePreset(preset),
        NavigationOrigin::UserNavigation,
        false,
    );
}

fn unlink_preset_and_refresh(
    app: &Rc<RefCell<App>>,
    preset_uuid: &str,
    song_slug: &str,
    err_lbl: &Label,
    rebuild_view: impl FnOnce(&Rc<RefCell<App>>),
) {
    let res = {
        let mut a = app.borrow_mut();
        a.core
            .catalog
            .unlink_preset_from_song(preset_uuid, song_slug)
    };
    match res {
        Ok(removed) => {
            if removed {
                let plan = {
                    let mut a = app.borrow_mut();
                    let all_p = BiasLibrary::global().list_presets();
                    a.run_setup_transition(|session, catalog| {
                        session.reconcile_after_catalog_change(catalog, &all_p)
                    })
                };
                execute_setup_plan(app, plan);
                rebuild_view(app);
            }
        }
        Err(e) => {
            eprintln!("failed to unlink preset '{preset_uuid}' from '{song_slug}': {e}");
            err_lbl.set_label(&format!("Failed to unlink Preset: {e}"));
            err_lbl.set_visible(true);
        }
    }
}

pub(super) fn load_song_by_slug_into_app(app: &Rc<RefCell<App>>, slug: &str) {
    load_song_by_slug_inner(app, slug, true);
}

pub(super) fn load_song_by_slug_inner(app: &Rc<RefCell<App>>, slug: &str, notify_oob: bool) {
    let origin = if notify_oob {
        NavigationOrigin::UserNavigation
    } else {
        NavigationOrigin::InBandRoutine
    };
    activate_song_setup(
        app,
        slug,
        crate::setup_session::ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: true,
        },
        origin,
        false,
    );
}

mod bundle;
mod preset_set;
mod presets;

pub(super) use bundle::*;
pub(super) use preset_set::*;
pub(super) use presets::*;

#[cfg(test)]
mod tests;
