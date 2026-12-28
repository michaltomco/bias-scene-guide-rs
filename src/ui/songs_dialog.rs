use super::*;

pub(super) fn set_songs_open(app: &Rc<RefCell<App>>, open: bool) {
    if open && app.borrow().rec_engine.is_running() {
        return;
    }
    if open {
        close_other_toolbar_dropdowns(app, None);
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
        rebuild_songs_rows(app);
    } else {
        app.borrow_mut().songs_expand = None;
    }
    let mut a = app.borrow_mut();
    a.songs_open = open;
    let extra_h = (if a
        .songs_link_box
        .as_ref()
        .map(|b| b.is_visible())
        .unwrap_or(false)
    {
        38
    } else {
        0
    }) + 36;
    if open {
        refresh_songs_add_btn(&a);
    }
    if let (Some(drawer), Some(scroll), Some(btn)) = (
        a.songs_drawer.clone(),
        a.songs_scroll.clone(),
        a.songs_btn.clone(),
    ) {
        if open {
            position_card_popup(&a, &drawer, &scroll, &btn, extra_h);
        }
        drawer.set_visible(open);
    }
    if let Some(ref btn) = a.songs_btn {
        if let Some(ref s) = a.song {
            btn.set_label(&format!("{} {}", s.title, if open { "▴" } else { "▾" }));
        }
        if open {
            btn.add_css_class("songs-open");
        } else {
            btn.remove_css_class("songs-open");
        }
    }
}

pub(super) fn rebuild_songs_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, link_box, proj, cur_uuid, cur_set_id, cur_slug, cur_expand) = {
        let a = app.borrow();
        let (Some(rb), Some(lb)) = (a.songs_rows_box.clone(), a.songs_link_box.clone()) else {
            return;
        };
        let all_p = BiasLibrary::global().list_presets();
        let pc_m = BiasLibrary::global().load_preset_pc_map();
        let cur_slug = a.song.as_ref().map(|s| s.slug.clone()).unwrap_or_default();
        let proj = a.catalog.song_picker_projection(
            &all_p,
            &pc_m,
            song_catalog::SongPickerActive {
                song_slug: if cur_slug.is_empty() {
                    None
                } else {
                    Some(cur_slug.as_str())
                },
                preset_uuid: &a.preset_uuid,
                preset_name: &a.preset_name,
                preset_bank: &a.preset_bank,
                preset_set_active: a.active_preset_set.is_some(),
            },
        );
        (
            rb,
            lb,
            proj,
            a.preset_uuid.clone(),
            a.active_preset_set.as_ref().map(|s| s.id.clone()),
            cur_slug,
            a.songs_expand.clone(),
        )
    };
    clear_box(&rows_box);
    if proj.songs.is_empty() {
        let empty = Label::builder()
            .label("No playable songs found")
            .xalign(0.5)
            .hexpand(true)
            .build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
    }
    for item in proj.songs {
        let expanded = cur_expand.as_deref() == Some(item.slug.as_str());
        let btn = Button::new();
        btn.add_css_class("song-row");
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        if item.slug == cur_slug {
            btn.add_css_class("song-row-on");
        }
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        row.set_hexpand(true);
        let tl = Label::builder()
            .label(&item.title)
            .xalign(0.0)
            .hexpand(true)
            .build();
        tl.add_css_class("song-row-title");
        tl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
        row.append(&tl);
        if item.duration > 0.0 {
            let dl = Label::builder().label(fmt_time(item.duration)).build();
            dl.add_css_class("song-row-dur");
            row.append(&dl);
        }
        let ch = Label::builder()
            .label(if expanded { "▴" } else { "▾" })
            .build();
        ch.add_css_class("song-row-dur");
        row.append(&ch);
        btn.set_child(Some(&row));
        let app_c = app.clone();
        let slug_c = item.slug.clone();
        btn.connect_clicked(move |_| {
            {
                let mut a = app_c.borrow_mut();
                a.songs_expand = if a.songs_expand.as_deref() == Some(slug_c.as_str()) {
                    None
                } else {
                    Some(slug_c.clone())
                };
            }
            rebuild_songs_rows(&app_c);
        });
        rows_box.append(&btn);

        if expanded {
            let sub = gtk4::Box::new(Orientation::Vertical, 3);
            sub.add_css_class("song-presets-sub");
            let err_lbl = Label::builder()
                .xalign(0.0)
                .wrap(true)
                .visible(false)
                .build();
            err_lbl.add_css_class("pset-err-lbl");

            for set_row in &item.preset_sets {
                let pset = &set_row.set;
                let ib = Button::new();
                ib.add_css_class("song-sub-item");
                ib.set_focusable(false);
                ib.set_focus_on_click(false);
                if cur_set_id.as_deref() == Some(pset.id.as_str()) {
                    ib.add_css_class("song-row-on");
                }
                let ir = gtk4::Box::new(Orientation::Horizontal, 6);
                let il = Label::builder()
                    .label(&set_row.short_label)
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                il.add_css_class("song-row-title");
                il.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                ir.append(&il);
                let cap_pill = Label::builder()
                    .label(format!(
                        "{} · {}",
                        set_row.instrument_label, set_row.scene_count
                    ))
                    .build();
                cap_pill.add_css_class("song-pill");
                ir.append(&cap_pill);
                if set_row.has_missing_pc {
                    let warn_pill = Label::builder().label("Sync MIDI").build();
                    warn_pill.add_css_class("song-pill");
                    warn_pill.add_css_class("song-pill-warn");
                    ir.append(&warn_pill);
                }
                ib.set_child(Some(&ir));
                let app_p = app.clone();
                let sl_p = item.slug.clone();
                let set_clone = pset.clone();
                let member0_bank = set_row.member0_bank.clone();
                ib.connect_clicked(move |_| {
                    set_songs_open(&app_p, false);
                    let member0_uuid = set_clone.member_uuids.first().cloned().unwrap_or_default();
                    let ik = set_clone.instrument.clone();
                    let same = {
                        let mut a = app_p.borrow_mut();
                        a.manual_slug = Some(sl_p.clone());
                        a.active_preset_set = Some(set_clone.clone());
                        a.preset_uuid = member0_uuid.clone();
                        a.preset_name = set_clone.label.clone();
                        a.preset_bank = member0_bank.clone();
                        a.active_preset_linked_slug = sl_p.clone();
                        a.last_song = sl_p.clone();
                        a.last_preset_set_id = set_clone.id.clone();
                        a.last_preset_uuid.clear();
                        a.auto_last_key = None;
                        save_current_prefs(&a);
                        a.song.as_ref().map(|s| s.slug == sl_p).unwrap_or(false)
                    };
                    let will_auto_switch = if same {
                        set_timeline_inst(&app_p, &ik);
                        let (edit_open, loop_open, will_auto) = {
                            let mut a = app_p.borrow_mut();
                            let markers = a.active_timeline_markers();
                            a.markers = markers.clone();
                            a.edit_picker_row = None;
                            a.auto_last_key = None;
                            if let Some(ref ab) = a.auto_btn {
                                ab.set_sensitive(!markers.is_empty());
                            }
                            refresh_edit_set_bar(&a);
                            let will_auto = will_auto_switch_for_markers(a.auto_switch, &a.markers);
                            (
                                a.dropdowns.is_open(ToolbarDropdown::Edit),
                                a.dropdowns.is_open(ToolbarDropdown::Looper),
                                will_auto,
                            )
                        };
                        if edit_open {
                            rebuild_edit_rows(&app_p);
                            schedule_reposition_toolbar_dropdowns(&app_p);
                        }
                        if loop_open {
                            rebuild_loop_rows(&app_p);
                        }
                        let pref = {
                            let a = app_p.borrow();
                            let slug = a.song.as_ref().map(|s| s.slug.as_str()).unwrap_or("");
                            a.active_tab_part_key()
                                .and_then(|k| a.catalog.preferred_tabs_part(slug, &k))
                        };
                        if let Some(pi) = pref {
                            let mut a = app_p.borrow_mut();
                            if let Some(ref sc) = a.tab_score
                                && pi < sc.parts.len()
                            {
                                a.tab_part_idx = pi;
                                recompute_tab_slots(&mut a);
                            }
                        }
                        if app_p.borrow().tabs_open {
                            refresh_tabs_widgets(&app_p);
                        }
                        will_auto
                    } else {
                        let info_opt = {
                            let a = app_p.borrow();
                            a.catalog.load_song_by_slug(
                                &sl_p,
                                &BiasLibrary::global().list_presets(),
                                &ik,
                            )
                        };
                        if let Some(info) = info_opt {
                            render_song_info(&app_p, info, true, true, false);
                            let a = app_p.borrow();
                            will_auto_switch_for_markers(a.auto_switch, &a.markers)
                        } else {
                            false
                        }
                    };
                    rebuild_scene_semaphore(&app_p);
                    if !will_auto_switch && !member0_uuid.is_empty() {
                        send_preset_midi(&member0_uuid);
                    }
                    {
                        let mut a = app_p.borrow_mut();
                        if a.bias_state != BiasWinState::Stopped {
                            a.active_scene =
                                Some(BiasLibrary::global().resolve_bias_scene(&member0_uuid));
                            refresh_scene_btns(&a);
                        }
                    }
                    refresh_player_widgets(&app_p.borrow());
                    maybe_auto_switch(&app_p, true);
                });
                if pset.origin == song_catalog::PresetSetOrigin::Manual {
                    let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
                    row_wrap.add_css_class("pset-row-box");
                    ib.set_hexpand(true);
                    row_wrap.append(&ib);
                    let edit_btn = Button::with_label("✎");
                    edit_btn.add_css_class("loop-rename-btn");
                    edit_btn.set_tooltip_text(Some("Edit Preset Set"));
                    edit_btn.set_focusable(false);
                    edit_btn.set_focus_on_click(false);
                    let app_e = app.clone();
                    let sl_e = item.slug.clone();
                    let st_e = item.title.clone();
                    let set_e = pset.clone();
                    edit_btn.connect_clicked(move |_| {
                        set_songs_open(&app_e, false);
                        open_preset_set_dialog(&app_e, &sl_e, &st_e, Some(set_e.clone()), false);
                    });
                    row_wrap.append(&edit_btn);
                    sub.append(&row_wrap);
                } else {
                    sub.append(&ib);
                }
            }

            for prow in &item.standalone_presets {
                let pinfo = &prow.preset;
                let ik = prow.instrument.clone();
                let ib = Button::new();
                ib.add_css_class("song-sub-item");
                ib.set_focusable(false);
                ib.set_focus_on_click(false);
                if cur_set_id.is_none() && pinfo.uuid == cur_uuid {
                    ib.add_css_class("song-row-on");
                }
                let ir = gtk4::Box::new(Orientation::Horizontal, 6);
                let il = Label::builder()
                    .label(&prow.short_label)
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                il.add_css_class("song-row-title");
                il.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                ir.append(&il);
                let pill = Label::builder()
                    .label(if prow.has_pc {
                        prow.instrument_label.as_str()
                    } else {
                        "Sync MIDI"
                    })
                    .build();
                pill.add_css_class("song-pill");
                if !prow.has_pc {
                    pill.add_css_class("song-pill-warn");
                }
                ir.append(&pill);
                ib.set_child(Some(&ir));
                let app_p = app.clone();
                let sl_p = item.slug.clone();
                let p_clone = pinfo.clone();
                let u_p = pinfo.uuid.clone();
                ib.connect_clicked(move |_| {
                    set_songs_open(&app_p, false);
                    let same = {
                        let mut a = app_p.borrow_mut();
                        a.manual_slug = Some(sl_p.clone());
                        a.active_preset_set = None;
                        a.preset_uuid = p_clone.uuid.clone();
                        a.preset_name = p_clone.name.clone();
                        a.preset_bank = p_clone.bank.clone();
                        a.active_preset_linked_slug = sl_p.clone();
                        a.last_song = sl_p.clone();
                        a.last_preset_uuid = u_p.clone();
                        a.last_preset_set_id.clear();
                        a.auto_last_key = None;
                        save_current_prefs(&a);
                        a.song.as_ref().map(|s| s.slug == sl_p).unwrap_or(false)
                    };
                    if same {
                        set_timeline_inst(&app_p, &ik);
                        let (edit_open, loop_open) = {
                            let mut a = app_p.borrow_mut();
                            let markers = a.active_timeline_markers();
                            a.markers = markers.clone();
                            a.edit_picker_row = None;
                            a.auto_last_key = None;
                            if let Some(ref ab) = a.auto_btn {
                                ab.set_sensitive(!markers.is_empty());
                            }
                            refresh_edit_set_bar(&a);
                            (
                                a.dropdowns.is_open(ToolbarDropdown::Edit),
                                a.dropdowns.is_open(ToolbarDropdown::Looper),
                            )
                        };
                        if edit_open {
                            rebuild_edit_rows(&app_p);
                            schedule_reposition_toolbar_dropdowns(&app_p);
                        }
                        if loop_open {
                            rebuild_loop_rows(&app_p);
                        }
                    } else {
                        let info_opt = {
                            let a = app_p.borrow();
                            a.catalog.load_song_by_slug(
                                &sl_p,
                                &BiasLibrary::global().list_presets(),
                                &ik,
                            )
                        };
                        if let Some(info) = info_opt {
                            render_song_info(&app_p, info, true, true, false);
                        }
                    }
                    rebuild_scene_semaphore(&app_p);
                    send_preset_midi(&u_p);
                    {
                        let mut a = app_p.borrow_mut();
                        if a.bias_state != BiasWinState::Stopped {
                            a.active_scene = Some(BiasLibrary::global().resolve_bias_scene(&u_p));
                            refresh_scene_btns(&a);
                        }
                    }
                    refresh_player_widgets(&app_p.borrow());
                    maybe_auto_switch(&app_p, true);
                });
                match prow.link_kind {
                    song_catalog::PresetLinkKind::AutoRematch => {
                        ib.set_tooltip_text(Some(
                            "Auto-matched to this Song by title/prefix (cannot unlink)",
                        ));
                        sub.append(&ib);
                    }
                    song_catalog::PresetLinkKind::AutoMatched => {
                        sub.append(&ib);
                    }
                    song_catalog::PresetLinkKind::ExplicitUnlinkable => {
                        let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
                        row_wrap.add_css_class("pset-row-box");
                        ib.set_hexpand(true);
                        row_wrap.append(&ib);
                        let unlink_btn = Button::with_label("×");
                        unlink_btn.add_css_class("edit-del");
                        let tip = if prow.shared_song_slugs.is_empty() {
                            "Unlink Preset from this Song".to_string()
                        } else {
                            format!(
                                "Unlink Preset from this Song (also linked to {})",
                                prow.shared_song_slugs.join(", ")
                            )
                        };
                        unlink_btn.set_tooltip_text(Some(&tip));
                        unlink_btn.set_focusable(false);
                        unlink_btn.set_focus_on_click(false);
                        let app_u = app.clone();
                        let sl_u = item.slug.clone();
                        let uuid_u = pinfo.uuid.clone();
                        let err_c = err_lbl.clone();
                        unlink_btn.connect_clicked(move |_| {
                            let res = {
                                let mut a = app_u.borrow_mut();
                                a.catalog.unlink_preset_from_song(&uuid_u, &sl_u)
                            };
                            match res {
                                Ok(removed) => {
                                    if removed {
                                        let mut a = app_u.borrow_mut();
                                        if a.preset_uuid == uuid_u
                                            && a.active_preset_set.is_none()
                                            && a.active_preset_linked_slug == sl_u
                                        {
                                            a.active_preset_linked_slug.clear();
                                        }
                                        a.auto_last_key = None;
                                        drop(a);
                                        rebuild_songs_rows(&app_u);
                                        refresh_player_widgets(&app_u.borrow());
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
                        row_wrap.append(&unlink_btn);
                        sub.append(&row_wrap);
                    }
                }
            }

            let pset_actions = gtk4::Box::new(Orientation::Horizontal, 4);
            let new_set_btn = Button::new();
            new_set_btn.add_css_class("song-sub-item");
            new_set_btn.set_hexpand(true);
            new_set_btn.set_focusable(false);
            new_set_btn.set_focus_on_click(false);
            let nsl = Label::builder()
                .label("+ New Preset Set…")
                .xalign(0.0)
                .hexpand(true)
                .build();
            nsl.add_css_class("song-sub-new");
            new_set_btn.set_child(Some(&nsl));
            let app_ns = app.clone();
            let sl_ns = item.slug.clone();
            let st_ns = item.title.clone();
            new_set_btn.connect_clicked(move |_| {
                set_songs_open(&app_ns, false);
                open_preset_set_dialog(&app_ns, &sl_ns, &st_ns, None, false);
            });
            pset_actions.append(&new_set_btn);

            let copy_set_btn = Button::new();
            copy_set_btn.add_css_class("song-sub-item");
            copy_set_btn.set_focusable(false);
            copy_set_btn.set_focus_on_click(false);
            copy_set_btn.set_sensitive(item.has_copyable_sets);
            copy_set_btn.set_tooltip_text(Some(if item.has_copyable_sets {
                "Copy a Preset Set from another Song"
            } else {
                "No Preset Sets on other Songs to copy."
            }));
            let csl = Label::builder().label("Copy from…").xalign(0.5).build();
            csl.add_css_class("song-row-dur");
            copy_set_btn.set_child(Some(&csl));
            let app_cp = app.clone();
            let sl_cp = item.slug.clone();
            let st_cp = item.title.clone();
            copy_set_btn.connect_clicked(move |_| {
                set_songs_open(&app_cp, false);
                open_preset_set_dialog(&app_cp, &sl_cp, &st_cp, None, true);
            });
            pset_actions.append(&copy_set_btn);
            sub.append(&pset_actions);

            let none_btn = Button::new();
            none_btn.add_css_class("song-sub-item");
            none_btn.set_focusable(false);
            none_btn.set_focus_on_click(false);
            let nl = Label::builder()
                .label("No preset")
                .xalign(0.0)
                .hexpand(true)
                .build();
            nl.add_css_class("song-row-dur");
            none_btn.set_child(Some(&nl));
            let app_n = app.clone();
            let sl_n = item.slug.clone();
            none_btn.connect_clicked(move |_| {
                set_songs_open(&app_n, false);
                let (same, info_opt) = {
                    let mut a = app_n.borrow_mut();
                    a.manual_slug = Some(sl_n.clone());
                    a.active_preset_set = None;
                    a.preset_uuid.clear();
                    a.preset_name.clear();
                    a.preset_bank.clear();
                    a.active_preset_linked_slug.clear();
                    a.last_song = sl_n.clone();
                    a.last_preset_uuid.clear();
                    a.last_preset_set_id.clear();
                    a.auto_last_key = None;
                    save_current_prefs(&a);
                    let same = a.song.as_ref().map(|s| s.slug == sl_n).unwrap_or(false);
                    let info = if same {
                        None
                    } else {
                        let ti = a.timeline_inst.clone();
                        a.catalog.load_song_by_slug(
                            &sl_n,
                            &BiasLibrary::global().list_presets(),
                            &ti,
                        )
                    };
                    (same, info)
                };
                if !same {
                    if let Some(info) = info_opt {
                        render_song_info(&app_n, info, false, false, false);
                    }
                } else {
                    let (edit_open, loop_open) = {
                        let mut a = app_n.borrow_mut();
                        let markers = a.active_timeline_markers();
                        a.markers = markers.clone();
                        a.edit_picker_row = None;
                        a.auto_last_key = None;
                        if let Some(ref ab) = a.auto_btn {
                            ab.set_sensitive(!markers.is_empty());
                        }
                        refresh_edit_set_bar(&a);
                        refresh_player_widgets(&a);
                        (
                            a.dropdowns.is_open(ToolbarDropdown::Edit),
                            a.dropdowns.is_open(ToolbarDropdown::Looper),
                        )
                    };
                    if edit_open {
                        rebuild_edit_rows(&app_n);
                        schedule_reposition_toolbar_dropdowns(&app_n);
                    }
                    if loop_open {
                        rebuild_loop_rows(&app_n);
                    }
                }
                rebuild_scene_semaphore(&app_n);
            });
            sub.append(&none_btn);

            let resep_btn = Button::new();
            resep_btn.add_css_class("song-sub-item");
            resep_btn.set_focusable(false);
            resep_btn.set_focus_on_click(false);
            let rl = Label::builder()
                .label("Re-separate Audio Mixes…")
                .xalign(0.0)
                .hexpand(true)
                .build();
            rl.add_css_class("song-row-dur");
            resep_btn.set_child(Some(&rl));
            let app_rs = app.clone();
            let sl_rs = item.slug.clone();
            let tl_rs = item.title.clone();
            resep_btn.connect_clicked(move |_| {
                set_songs_open(&app_rs, false);
                open_stem_dialog(&app_rs, Some((sl_rs.clone(), tl_rs.clone())));
            });
            sub.append(&resep_btn);

            if item.has_missing_pc {
                let hint = Label::builder()
                    .label("Close BIAS FX 2, run `./sync-data sync-midi --live`, and relaunch to switch presets via MIDI.")
                    .xalign(0.0)
                    .wrap(true)
                    .build();
                hint.add_css_class("preset-hint");
                hint.set_margin_top(2);
                sub.append(&hint);
            }
            sub.append(&err_lbl);
            rows_box.append(&sub);
        }
    }

    clear_box(&link_box);
    if let Some(ca) = proj.connect_active {
        link_box.set_visible(true);
        let lb = Button::with_label(&format!(
            "Connect \"{}\" ({}) to this song",
            ca.preset_name, ca.instrument_label
        ));
        lb.add_css_class("song-link-btn");
        lb.set_focusable(false);
        lb.set_focus_on_click(false);
        let link_err_lbl = Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .build();
        link_err_lbl.add_css_class("pset-err-lbl");
        let app_l = app.clone();
        let pu = ca.preset_uuid;
        let sl = ca.song_slug;
        let err_c = link_err_lbl.clone();
        lb.connect_clicked(move |_| {
            let res = {
                let mut a = app_l.borrow_mut();
                a.catalog.link_preset_to_song(&pu, &sl)
            };
            match res {
                Ok(()) => {
                    let mut a = app_l.borrow_mut();
                    if a.preset_uuid == pu {
                        a.active_preset_linked_slug = sl.clone();
                    }
                    a.auto_last_key = None;
                    drop(a);
                    rebuild_songs_rows(&app_l);
                    refresh_player_widgets(&app_l.borrow());
                }
                Err(e) => {
                    eprintln!("failed to link preset '{pu}' to '{sl}': {e}");
                    err_c.set_label(&format!("Failed to connect Preset: {e}"));
                    err_c.set_visible(true);
                }
            }
        });
        link_box.append(&lb);
        link_box.append(&link_err_lbl);
    } else {
        link_box.set_visible(false);
    }
}

pub(super) fn refresh_songs_add_btn(a: &App) {
    let Some(ref btn) = a.songs_add_btn else {
        return;
    };
    if let Some(ref slug) = a.stem_running_slug {
        let pct = (a.stem_progress * 100.0).round().clamp(0.0, 100.0) as i32;
        btn.set_label(&format!("Separating {slug}… {pct}%"));
        btn.add_css_class("stem-running");
    } else {
        btn.set_label("+ Add / Separate Song");
        btn.remove_css_class("stem-running");
    }
}

pub(super) fn sync_app_after_preset_set_change(
    app: &Rc<RefCell<App>>,
    slug: &str,
    deleted_id: Option<&str>,
    updated_id: Option<&str>,
) {
    let switch_inst: Option<String> = {
        let mut a = app.borrow_mut();
        let all_p = BiasLibrary::global().list_presets();
        let fresh_sets = if a.song.as_ref().map(|s| s.slug == slug).unwrap_or(false) {
            let linked = a.catalog.linked_presets(slug, &all_p);
            let psets = a.catalog.song_preset_sets(slug, &all_p);
            if let Some(ref mut s) = a.song {
                s.linked = linked;
                s.preset_sets = psets.clone();
            }
            psets
        } else {
            Vec::new()
        };

        let mut next_inst = None;
        if let Some(del_id) = deleted_id {
            let active_match = a
                .active_preset_set
                .as_ref()
                .map(|s| s.id == del_id)
                .unwrap_or(false);
            let pref_match = a.last_preset_set_id == del_id;
            if active_match {
                a.active_preset_set = None;
                a.preset_uuid.clear();
                a.preset_name.clear();
                a.preset_bank.clear();
                a.active_preset_linked_slug.clear();
                a.auto_last_key = None;
                a.active_scene = None;
                a.edit_picker_row = None;
                let markers = a.active_timeline_markers();
                a.markers = markers.clone();
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!markers.is_empty());
                }
                refresh_edit_set_bar(&a);
            }
            if pref_match {
                a.last_preset_set_id.clear();
            }
            if active_match || pref_match {
                save_current_prefs(&a);
            }
        }
        if let Some(upd_id) = updated_id {
            let active_match = a
                .active_preset_set
                .as_ref()
                .map(|s| s.id == upd_id)
                .unwrap_or(false);
            if active_match
                && let Some(new_set) = fresh_sets.iter().find(|s| s.id == upd_id).cloned()
            {
                a.preset_name = new_set.label.clone();
                if !new_set.member_uuids.iter().any(|u| u == &a.preset_uuid) {
                    a.preset_uuid = new_set.member_uuids.first().cloned().unwrap_or_default();
                }
                let cap = new_set.scene_count();
                a.active_scene = a.active_scene.map(|sc| sc.clamp(1, cap));
                if new_set.instrument != a.timeline_inst {
                    next_inst = Some(new_set.instrument.clone());
                }
                a.active_preset_set = Some(new_set);
                a.edit_picker_row = None;
                let markers = a.active_timeline_markers();
                a.markers = markers.clone();
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!markers.is_empty());
                }
                refresh_edit_set_bar(&a);
                a.auto_last_key = None;
            }
        }
        next_inst
    };
    if let Some(ik) = switch_inst {
        set_timeline_inst(app, &ik);
    }
    if app.borrow().dropdowns.is_open(ToolbarDropdown::Edit) {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
    }
    rebuild_scene_semaphore(app);
    refresh_player_widgets(&app.borrow());
    if app.borrow().songs_open {
        rebuild_songs_rows(app);
    }
}

pub(super) fn open_preset_set_dialog(
    app: &Rc<RefCell<App>>,
    slug: &str,
    song_title: &str,
    edit_set: Option<song_catalog::PresetSet>,
    open_copy_picker: bool,
) {
    let (parent, proj, all_presets) = {
        let a = app.borrow();
        let all_presets = BiasLibrary::global().list_presets();
        let pc_map = BiasLibrary::global().load_preset_pc_map();
        let default_inst = if a.timeline_inst == "guitar" {
            "guitar"
        } else {
            "bass"
        };
        let proj = a.catalog.preset_set_editor_projection(
            slug,
            edit_set.as_ref(),
            default_inst,
            &all_presets,
            &pc_map,
        );
        (a.win.clone(), proj, all_presets)
    };

    let proj = Rc::new(proj);
    let all_presets = Rc::new(all_presets);
    let editing_id = proj.editing_set_id.clone();
    let candidate_by_uuid: Rc<
        std::collections::HashMap<String, song_catalog::PresetSetEditorCandidate>,
    > = Rc::new(
        proj.candidates
            .iter()
            .cloned()
            .map(|c| (c.preset.uuid.clone(), c))
            .collect(),
    );
    let init_label = proj.initial_draft.label.clone();
    let has_copyable = !proj.copyable_sets.is_empty();

    let dwin = Window::builder()
        .title(if editing_id.is_some() {
            "Edit Preset Set"
        } else {
            "New Preset Set"
        })
        .default_width(500)
        .resizable(true)
        .modal(true)
        .transient_for(&parent)
        .build();
    dwin.add_css_class("stem-dialog");

    let key_ctrl = EventControllerKey::new();
    let dwin_esc = dwin.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == gtk4::gdk::Key::Escape {
            dwin_esc.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    dwin.add_controller(key_ctrl);

    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.set_margin_start(14);
    root.set_margin_end(14);
    root.set_margin_top(12);
    root.set_margin_bottom(12);

    let song_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let song_lbl = Label::builder()
        .label(format!("Song: {song_title}"))
        .xalign(0.0)
        .hexpand(true)
        .build();
    song_lbl.add_css_class("song-row-dur");
    song_row.append(&song_lbl);

    let copy_panel = gtk4::Box::new(Orientation::Vertical, 4);
    let copy_btn = if editing_id.is_none() {
        let btn = Button::with_label("Copy from…");
        btn.add_css_class("seg-btn");
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        btn.set_sensitive(has_copyable);
        btn.set_tooltip_text(Some(if !has_copyable {
            "No Preset Sets on other Songs to copy."
        } else {
            "Pre-fill from another Song's Preset Set"
        }));
        if open_copy_picker && has_copyable {
            btn.add_css_class("seg-on");
        }
        let cp_toggle = copy_panel.clone();
        btn.connect_clicked(move |b| {
            let show = !cp_toggle.is_visible();
            cp_toggle.set_visible(show);
            if show {
                b.add_css_class("seg-on");
            } else {
                b.remove_css_class("seg-on");
            }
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
        let copy_hdr = Label::builder()
            .label("COPY FROM ANOTHER SONG")
            .xalign(0.0)
            .build();
        copy_hdr.add_css_class("loop-hdr");
        copy_panel.append(&copy_hdr);

        if !has_copyable {
            let empty = Label::builder()
                .label("No Preset Sets on other Songs to copy.")
                .xalign(0.0)
                .wrap(true)
                .build();
            empty.add_css_class("edit-empty");
            copy_panel.append(&empty);
        } else {
            let copy_scroll = ScrolledWindow::new();
            copy_scroll.add_css_class("edit-scroll");
            copy_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
            copy_scroll.set_propagate_natural_height(true);
            copy_scroll.set_max_content_height(180);
            copy_scroll.set_child(Some(&copy_list_box));
            copy_panel.append(&copy_scroll);
        }
        root.append(&copy_panel);
    }

    let name_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let name_lbl = Label::builder().label("Name").xalign(0.0).build();
    name_lbl.add_css_class("loop-hdr");
    name_lbl.set_size_request(76, -1);
    let name_entry = Entry::builder()
        .placeholder_text("e.g. Live Set")
        .hexpand(true)
        .build();
    name_entry.set_text(&init_label);
    name_entry.add_css_class("edit-time");
    name_row.append(&name_lbl);
    name_row.append(&name_entry);
    root.append(&name_row);

    let inst_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let inst_lbl = Label::builder().label("Instrument").xalign(0.0).build();
    inst_lbl.add_css_class("loop-hdr");
    inst_lbl.set_size_request(76, -1);
    let inst_seg = gtk4::Box::new(Orientation::Horizontal, 2);
    inst_seg.add_css_class("seg-group");
    let bass_btn = Button::with_label("Bass");
    bass_btn.add_css_class("seg-btn");
    bass_btn.set_focusable(false);
    bass_btn.set_focus_on_click(false);
    let guitar_btn = Button::with_label("Guitar");
    guitar_btn.add_css_class("seg-btn");
    guitar_btn.set_focusable(false);
    guitar_btn.set_focus_on_click(false);
    inst_seg.append(&bass_btn);
    inst_seg.append(&guitar_btn);
    inst_row.append(&inst_lbl);
    inst_row.append(&inst_seg);
    root.append(&inst_row);

    let sel_hdr_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let sel_hdr = Label::builder()
        .label("SELECTED PRESETS (2–4)")
        .xalign(0.0)
        .hexpand(true)
        .build();
    sel_hdr.add_css_class("loop-hdr");
    let sel_count_lbl = Label::builder().label("").xalign(1.0).build();
    sel_count_lbl.add_css_class("song-row-dur");
    sel_hdr_row.append(&sel_hdr);
    sel_hdr_row.append(&sel_count_lbl);
    root.append(&sel_hdr_row);

    let sel_box = gtk4::Box::new(Orientation::Vertical, 4);
    root.append(&sel_box);

    let avail_hdr_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let avail_hdr = Label::builder()
        .label("AVAILABLE PRESETS")
        .xalign(0.0)
        .hexpand(true)
        .build();
    avail_hdr.add_css_class("loop-hdr");
    let show_all_chk = CheckButton::with_label("Show all presets");
    show_all_chk.set_focusable(false);
    avail_hdr_row.append(&avail_hdr);
    avail_hdr_row.append(&show_all_chk);
    root.append(&avail_hdr_row);

    let avail_scroll = ScrolledWindow::new();
    avail_scroll.add_css_class("edit-scroll");
    avail_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    avail_scroll.set_propagate_natural_height(true);
    avail_scroll.set_min_content_height(110);
    avail_scroll.set_max_content_height(200);
    let avail_box = gtk4::Box::new(Orientation::Vertical, 4);
    avail_scroll.set_child(Some(&avail_box));
    root.append(&avail_scroll);

    let err_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    err_lbl.add_css_class("pset-err-lbl");
    err_lbl.set_visible(false);
    root.append(&err_lbl);

    let footer = gtk4::Box::new(Orientation::Horizontal, 8);
    let del_btn = Button::with_label("Delete");
    del_btn.add_css_class("stem-cancel-btn");
    del_btn.set_focusable(false);
    del_btn.set_focus_on_click(false);
    del_btn.set_visible(editing_id.is_some());
    footer.append(&del_btn);

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&spacer);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.add_css_class("seg-btn");
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    let dwin_cancel = dwin.clone();
    cancel_btn.connect_clicked(move |_| dwin_cancel.close());
    footer.append(&cancel_btn);

    let save_btn = Button::with_label(if editing_id.is_some() {
        "Save Changes"
    } else {
        "Create Preset Set"
    });
    save_btn.add_css_class("stem-primary-btn");
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    footer.append(&save_btn);
    root.append(&footer);

    dwin.set_child(Some(&root));

    let draft = Rc::new(RefCell::new(proj.initial_draft.clone()));
    let dirty = Rc::new(RefCell::new(false));
    let action_err: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    type RebuildCbCell = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
    let rebuild_fn: RebuildCbCell = Rc::new(RefCell::new(None));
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
        let bass_btn_c = bass_btn.clone();
        let guitar_btn_c = guitar_btn.clone();
        let sel_count_c = sel_count_lbl.clone();
        let sel_box_c = sel_box.clone();
        let avail_box_c = avail_box.clone();
        let cand_by_uuid_c = candidate_by_uuid.clone();
        let sync_val_c = sync_validation.clone();
        let rebuild_holder = rebuild_fn.clone();

        Rc::new(move || {
            let (inst, members, show_all) = {
                let d = draft_c.borrow();
                (d.instrument.clone(), d.members.clone(), d.show_all)
            };
            if inst == "guitar" {
                guitar_btn_c.add_css_class("seg-on");
                bass_btn_c.remove_css_class("seg-on");
            } else {
                bass_btn_c.add_css_class("seg-on");
                guitar_btn_c.remove_css_class("seg-on");
            }

            let count_txt = if members.len() < song_catalog::MIN_PRESET_SET_MEMBERS {
                format!(
                    "{} / {} selected · need at least {}",
                    members.len(),
                    song_catalog::MAX_PRESET_SET_MEMBERS,
                    song_catalog::MIN_PRESET_SET_MEMBERS
                )
            } else {
                format!(
                    "{} / {} selected · {} Scenes",
                    members.len(),
                    song_catalog::MAX_PRESET_SET_MEMBERS,
                    members.len() * 4
                )
            };
            sel_count_c.set_label(&count_txt);

            clear_box(&sel_box_c);
            if members.is_empty() {
                let empty = Label::builder()
                    .label("Add 2–4 Presets below in the order you want Scenes 1..N.")
                    .xalign(0.0)
                    .build();
                empty.add_css_class("edit-empty");
                sel_box_c.append(&empty);
            } else {
                let len = members.len();
                for (idx, uuid) in members.iter().enumerate() {
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    row.add_css_class("pset-sel-row");
                    let range_lbl = Label::builder()
                        .label(preset_set_scene_range_label(idx))
                        .build();
                    range_lbl.add_css_class("pset-range-pill");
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
                    nl.add_css_class("song-row-title");
                    nl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    row.append(&nl);

                    if cand_opt.map(|c| c.missing_pc).unwrap_or(true) {
                        let pill = Label::builder().label("Sync MIDI").build();
                        pill.add_css_class("song-pill");
                        pill.add_css_class("song-pill-warn");
                        row.append(&pill);
                    }

                    let up_btn = Button::with_label("↑");
                    up_btn.add_css_class("pset-order-btn");
                    up_btn.set_focusable(false);
                    up_btn.set_focus_on_click(false);
                    up_btn.set_sensitive(idx > 0);
                    let d_u = draft_c.clone();
                    let dirty_u = dirty_c.clone();
                    let err_u = action_err_c.clone();
                    let rh_u = rebuild_holder.clone();
                    up_btn.connect_clicked(move |_| {
                        if d_u.borrow_mut().move_member(idx, -1) {
                            *dirty_u.borrow_mut() = true;
                            *err_u.borrow_mut() = None;
                            if let Some(ref f) = *rh_u.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&up_btn);

                    let dn_btn = Button::with_label("↓");
                    dn_btn.add_css_class("pset-order-btn");
                    dn_btn.set_focusable(false);
                    dn_btn.set_focus_on_click(false);
                    dn_btn.set_sensitive(idx + 1 < len);
                    let d_d = draft_c.clone();
                    let dirty_d = dirty_c.clone();
                    let err_d = action_err_c.clone();
                    let rh_d = rebuild_holder.clone();
                    dn_btn.connect_clicked(move |_| {
                        if d_d.borrow_mut().move_member(idx, 1) {
                            *dirty_d.borrow_mut() = true;
                            *err_d.borrow_mut() = None;
                            if let Some(ref f) = *rh_d.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&dn_btn);

                    let rm_btn = Button::with_label("×");
                    rm_btn.add_css_class("edit-del");
                    rm_btn.set_focusable(false);
                    rm_btn.set_focus_on_click(false);
                    let d_r = draft_c.clone();
                    let dirty_r = dirty_c.clone();
                    let err_r = action_err_c.clone();
                    let rh_r = rebuild_holder.clone();
                    let uuid_r = uuid.clone();
                    rm_btn.connect_clicked(move |_| {
                        if d_r.borrow_mut().remove_member(&uuid_r) {
                            *dirty_r.borrow_mut() = true;
                            *err_r.borrow_mut() = None;
                            if let Some(ref f) = *rh_r.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&rm_btn);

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
                    "No more linked Presets for this Song. Enable \"Show all presets\" to include others."
                };
                let empty = Label::builder().label(msg).xalign(0.0).wrap(true).build();
                empty.add_css_class("edit-empty");
                avail_box_c.append(&empty);
            } else {
                let can_add = members.len() < song_catalog::MAX_PRESET_SET_MEMBERS;
                for c in candidates {
                    let p = &c.preset;
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    row.add_css_class("pset-avail-row");
                    let nl = Label::builder()
                        .label(&p.name)
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    nl.add_css_class("song-row-title");
                    nl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    row.append(&nl);

                    if !c.is_linked_to_song {
                        let pill_txt = c.shared_badge().unwrap_or_else(|| "Unlinked".to_string());
                        let pill = Label::builder().label(&pill_txt).build();
                        pill.add_css_class("song-pill");
                        row.append(&pill);
                    }
                    if c.missing_pc {
                        let pill = Label::builder().label("Sync MIDI").build();
                        pill.add_css_class("song-pill");
                        pill.add_css_class("song-pill-warn");
                        row.append(&pill);
                    }

                    let add_btn = Button::with_label("+ Add");
                    add_btn.add_css_class("pset-order-btn");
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
            btn.add_css_class("song-sub-item");
            btn.set_focusable(false);
            btn.set_focus_on_click(false);

            let col = gtk4::Box::new(Orientation::Vertical, 2);
            let top = gtk4::Box::new(Orientation::Horizontal, 6);
            let lbl = Label::builder()
                .label(&c.label)
                .xalign(0.0)
                .hexpand(true)
                .build();
            lbl.add_css_class("song-row-title");
            lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
            top.append(&lbl);

            let inst_pill = Label::builder()
                .label(if c.instrument == "guitar" {
                    "Guitar"
                } else {
                    "Bass"
                })
                .build();
            inst_pill.add_css_class("song-pill");
            top.append(&inst_pill);

            let origin_pill = Label::builder()
                .label(match c.origin {
                    song_catalog::PresetSetOrigin::AutoGrouped => "Auto",
                    song_catalog::PresetSetOrigin::Manual => "Manual",
                })
                .build();
            origin_pill.add_css_class("song-pill");
            top.append(&origin_pill);

            let count_pill = Label::builder()
                .label(format!("{} Presets", c.member_uuids.len()))
                .build();
            count_pill.add_css_class("song-pill");
            top.append(&count_pill);

            col.append(&top);

            let detail = format!("{} · {}", c.source_song_title, c.member_names.join(", "));
            let sub_lbl = Label::builder()
                .label(&detail)
                .xalign(0.0)
                .hexpand(true)
                .build();
            sub_lbl.add_css_class("song-row-dur");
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
                    b.remove_css_class("seg-on");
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

    for (btn, target_inst) in [(&bass_btn, "bass"), (&guitar_btn, "guitar")] {
        let d_i = draft.clone();
        let dirty_i = dirty.clone();
        let err_i = action_err.clone();
        let rf_i = rebuild_cb.clone();
        let all_presets_i = all_presets.clone();
        btn.connect_clicked(move |_| {
            if d_i.borrow_mut().set_instrument(target_inst, &all_presets_i) {
                *dirty_i.borrow_mut() = true;
                *err_i.borrow_mut() = None;
                rf_i();
            }
        });
    }

    let d_sa = draft.clone();
    let rf_sa = rebuild_cb.clone();
    show_all_chk.connect_toggled(move |chk| {
        d_sa.borrow_mut().set_show_all(chk.is_active());
        rf_sa();
    });

    if let Some(ref id_del_src) = editing_id {
        let app_del = app.clone();
        let slug_del = slug.to_string();
        let id_del = id_del_src.clone();
        let err_del = action_err.clone();
        let sync_val_del = sync_validation.clone();
        let dwin_del = dwin.clone();
        del_btn.connect_clicked(move |_| {
            let res = {
                let mut a = app_del.borrow_mut();
                a.catalog.delete_manual_preset_set(&slug_del, &id_del)
            };
            match res {
                Ok(()) => {
                    sync_app_after_preset_set_change(&app_del, &slug_del, Some(&id_del), None);
                    dwin_del.close();
                }
                Err(e) => {
                    eprintln!("preset set delete failed: {e}");
                    *err_del.borrow_mut() = Some(format!("Delete failed: {e}"));
                    sync_val_del();
                }
            }
        });
    }

    {
        let app_sv = app.clone();
        let slug_sv = slug.to_string();
        let edit_id_sv = editing_id.clone();
        let all_presets_sv = all_presets.clone();
        let draft_sv = draft.clone();
        let err_sv = action_err.clone();
        let sync_val_sv = sync_validation.clone();
        let dwin_sv = dwin.clone();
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
                    dwin_sv.close();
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
    dwin.present();
}

pub(super) fn load_song_by_slug_into_app(app: &Rc<RefCell<App>>, slug: &str) {
    let info_opt = {
        let mut a = app.borrow_mut();
        let ti = a.timeline_inst.clone();
        a.manual_slug = Some(slug.to_string());
        a.last_song = slug.to_string();
        if a.active_preset_set.is_none()
            && !a.preset_uuid.is_empty()
            && a.catalog
                .preset_linked_songs(&a.preset_uuid)
                .iter()
                .any(|s| s == slug)
        {
            a.active_preset_linked_slug = slug.to_string();
        }
        save_current_prefs(&a);
        a.catalog
            .load_song_by_slug(slug, &BiasLibrary::global().list_presets(), &ti)
    };
    if let Some(info) = info_opt {
        render_song_info(app, info, false, false, true);
    }
}
