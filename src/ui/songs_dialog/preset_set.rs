use super::*;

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
pub(in crate::ui) fn open_preset_set_dialog(
    app: &Rc<RefCell<App>>,
    slug: &str,
    song_title: &str,
    edit_set: Option<song_catalog::PresetSet>,
    open_copy_picker: bool,
) {
    // Ensure Songs Drawer is open on Catalog with this Song expanded so popping returns straight to it.
    let open_plan = {
        let mut a = app.borrow_mut();
        a.songs_tab = SongsDialogTab::Catalog;
        a.songs_expand = Some(slug.to_string());
        sync_songs_dialog_tab_visibility(&a);
        if !a.core.dropdowns.is_open(OverlayId::Songs) {
            let ctx = dropdown_context(&a);
            Some(a.core.dropdowns.open_overlay(OverlayId::Songs, ctx))
        } else {
            None
        }
    };
    if let Some(plan) = open_plan {
        execute_dropdown_plan(app, plan);
    }

    let (sheet_opt, proj, all_presets, ctx) = {
        let a = app.borrow();
        let all_presets = BiasLibrary::global().list_presets();
        let pc_map = BiasLibrary::global().load_preset_pc_map();
        let default_inst = if a.core.setup_session.timeline_inst() == "guitar" {
            "guitar"
        } else {
            "bass"
        };
        let proj = crate::preset_set_editor::project(
            &a.core.catalog,
            slug,
            edit_set.as_ref(),
            default_inst,
            &all_presets,
            &pc_map,
        );
        (
            shell::try_ui_shell().map(|s| s.songs.sheet.clone()),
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
                    a.core.catalog.delete_manual_preset_set(&slug_del, &id_del)
                };
                match res {
                    Ok(()) => {
                        sync_app_after_preset_set_change(&app_del);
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
                    a.core.catalog.update_manual_preset_set(
                        &slug_sv,
                        id,
                        &label,
                        &inst,
                        &members,
                        &all_presets_sv,
                    )
                } else {
                    a.core.catalog.create_manual_preset_set(
                        &slug_sv,
                        &label,
                        &inst,
                        &members,
                        &all_presets_sv,
                    )
                }
            };
            match res {
                Ok(_saved) => {
                    sync_app_after_preset_set_change(&app_sv);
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
