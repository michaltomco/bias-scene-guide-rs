use super::*;

pub(in crate::ui) fn position_playlist_queue_popover(_a: &App) {
    let Some(sw) = shell::ui_widgets() else {
        return;
    };
    let qp_opt = sw.routines.borrow().queue_popover.clone();
    let Some(qp) = qp_opt else {
        return;
    };
    let top_y = match shell::try_ui_shell() {
        Some(s) if s.header.top_dock.is_visible() => s
            .header
            .top_dock
            .compute_point(
                &s.header.card_overlay,
                &Point::new(0.0, s.header.top_dock.height() as f32),
            )
            .map(|pt| (pt.y() as f64 + 6.0).round() as i32)
            .unwrap_or(44)
            .max(4),
        _ => 44,
    };
    if qp.margin_top() != top_y {
        qp.set_margin_top(top_y);
    }
}

pub(in crate::ui) fn set_playlist_queue_open(app: &Rc<RefCell<App>>, open: bool) {
    let is_pl = matches!(
        app.borrow().core.session_mgr.active(),
        ActiveSession::Playlist(p) if !p.is_stopped()
    );
    let actual = open && is_pl;
    let plan = {
        let mut a = app.borrow_mut();
        if actual {
            let ctx = dropdown_context(&a);
            a.core.dropdowns.open_overlay(OverlayId::PlaylistQueue, ctx)
        } else {
            a.core.dropdowns.close_overlay(OverlayId::PlaylistQueue)
        }
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn try_save_adhoc_summary(
    stores: &mut PracticeSessionStores,
    error_msg: &mut Option<String>,
) -> Result<(), String> {
    let Some(adhoc) = stores.adhoc_to_save.clone() else {
        return Ok(());
    };
    let saved = stores.routine_store.save_adhoc_routine(&adhoc);
    if persist_routines(stores, error_msg) {
        stores.adhoc_to_save = None;
        stores.last_routine_id = saved.id;
        Ok(())
    } else {
        stores.routine_store.delete(&saved.id);
        let msg = error_msg
            .clone()
            .unwrap_or_else(|| "Failed to save routine".to_string());
        Err(msg)
    }
}

pub(in crate::ui) fn dismiss_session_summary(app: &Rc<RefCell<App>>) {
    let plan = app
        .borrow_mut()
        .core
        .dropdowns
        .close_overlay(OverlayId::SessionSummary);
    execute_dropdown_plan(app, plan);
}

pub(super) fn show_session_summary(app: &Rc<RefCell<App>>, summary: RoutineSummary) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.core
            .dropdowns
            .open_overlay(OverlayId::SessionSummary, ctx)
    };
    execute_dropdown_plan(app, plan);
    let (ov, title_lbl, stats_lbl, loops_box, err_lbl, save_btn) = {
        app.borrow_mut().core.routines.summary = Some(summary.clone());
        let Some(sw) = shell::ui_widgets() else {
            return;
        };
        let w = sw.routines.borrow();
        (
            w.summary_overlay.clone(),
            w.summary_title_lbl.clone(),
            w.summary_stats_lbl.clone(),
            w.summary_loops_box.clone(),
            w.summary_error_lbl.clone(),
            w.summary_save_btn.clone(),
        )
    };
    if let Some(lbl) = title_lbl {
        lbl.set_label(&format!("Session Summary — {}", summary.routine_name));
    }
    if let Some(lbl) = stats_lbl {
        lbl.set_label(&format_summary_stats(&summary));
    }
    if let Some(lbl) = err_lbl {
        lbl.set_text("");
        lbl.set_visible(false);
    }
    if let Some(btn) = save_btn {
        let can_save = app.borrow().core.routines.adhoc_to_save.is_some() && summary.is_adhoc;
        btn.set_visible(can_save);
    }
    if let Some(lb) = loops_box {
        clear_box(&lb);
        if summary.practiced_loops.is_empty() {
            let empty = Label::new(Some("No Loops practiced in this session."));
            kit::add_class(&empty, kit::UiClass::TextMuted);
            kit::add_class(&empty, kit::UiClass::TextBody);
            lb.append(&empty);
        } else {
            for pl in &summary.practiced_loops {
                let row = gtk4::Box::new(Orientation::Horizontal, 6);
                let l = Label::builder()
                    .label(format!("{} — {}", pl.song_title, pl.loop_label))
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                kit::add_class(&l, kit::UiClass::TextBody);
                row.append(&l);
                lb.append(&row);
            }
        }
    }
    if let Some(o) = ov {
        o.set_visible(true);
    }
}

// ---------------------------------------------------------------------------
// Top Dock (30px shared bar), Playlist Queue Popover & Session Summary widgets
// ---------------------------------------------------------------------------

pub(in crate::ui) fn build_top_dock(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let dock = gtk4::Box::new(Orientation::Horizontal, 6);
    kit::add_class(&dock, kit::UiClass::Banner);
    dock.set_visible(false);

    let prev_ib = kit::icon_btn(
        crate::icons::UiIcon::Prev,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Previous item",
            shortcut: Some("Alt+Left"),
            body: None,
        },
        &ctx,
    );
    prev_ib.button.set_focusable(false);
    prev_ib.button.set_focus_on_click(false);
    let app_p = app.clone();
    prev_ib.button.connect_clicked(move |_| dock_prev(&app_p));

    let center_btn = Button::new();
    kit::add_class(&center_btn, kit::UiClass::BtnGhost);
    center_btn.set_hexpand(true);
    center_btn.set_focusable(false);
    center_btn.set_focus_on_click(false);
    let center_inner = gtk4::Box::new(Orientation::Horizontal, 6);
    let pos_lbl = Label::new(Some(""));
    kit::add_class(&pos_lbl, kit::UiClass::TextMono);
    let title_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextBody);
    let secondary_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&secondary_lbl, kit::UiClass::TextBody);
    kit::add_class(&secondary_lbl, kit::UiClass::TextMuted);
    center_inner.append(&pos_lbl);
    center_inner.append(&title_lbl);
    center_inner.append(&secondary_lbl);
    center_btn.set_child(Some(&center_inner));
    let app_cb = app.clone();
    center_btn.connect_clicked(move |_| {
        let (mode, open) = {
            let a = app_cb.borrow();
            (
                RoutinesUiState::dock_mode(&a.core.session_mgr),
                a.core.dropdowns.is_open(OverlayId::PlaylistQueue),
            )
        };
        match mode {
            DockMode::Playlist => {
                set_playlist_queue_open(&app_cb, !open);
            }
            DockMode::Routine => {
                let effects = {
                    let mut a = app_cb.borrow_mut();
                    let all_presets = BiasLibrary::global().list_presets();
                    let App { core, .. } = &mut *a;
                    let lick_fn =
                        |id: &str| crate::app_state::resolve_lick_target(core.licks.catalog(), id);
                    let resolver = SongCatalogResolver::new(&core.catalog, &all_presets)
                        .with_lick_resolver(&lick_fn);
                    if let ActiveSession::Routine(r) = core.session_mgr.active_mut()
                        && r.auto_pause_reasons()
                            .contains(&AutoPauseReason::OutOfBandSong)
                    {
                        r.snap_back_to_current(&resolver)
                    } else {
                        Vec::new()
                    }
                };
                if !effects.is_empty() {
                    apply_routine_effects(&app_cb, effects);
                    let a = app_cb.borrow();
                    refresh_top_dock(&a);
                    refresh_practice_hub_btn(&a);
                }
            }
            DockMode::Hidden => {}
        }
    });

    let timer_lbl = Label::new(Some(""));
    kit::add_class(&timer_lbl, kit::UiClass::Chip);

    let missing_rm_btn = kit::action_btn(
        "Remove",
        None,
        kit::ButtonVariant::Ghost,
        Some(kit::HelpSpec {
            title: "Remove missing item",
            shortcut: None,
            body: Some("Drop this missing item from the active Routine."),
        }),
        &ctx,
    );
    missing_rm_btn.set_focusable(false);
    missing_rm_btn.set_focus_on_click(false);
    missing_rm_btn.set_visible(false);
    let app_mrm = app.clone();
    missing_rm_btn.connect_clicked(move |_| {
        let effects = {
            let mut a = app_mrm.borrow_mut();
            let all_presets = BiasLibrary::global().list_presets();
            let App { core, routines, .. } = &mut *a;
            let lick_fn =
                |id: &str| crate::app_state::resolve_lick_target(core.licks.catalog(), id);
            let resolver =
                SongCatalogResolver::new(&core.catalog, &all_presets).with_lick_resolver(&lick_fn);
            let effs = if let ActiveSession::Routine(r) = core.session_mgr.active_mut() {
                r.remove_current_missing(&mut core.routines.routine_store, &resolver)
            } else {
                Vec::new()
            };
            persist_routines(&core.routines, &mut routines.error_msg);
            effs
        };
        if !effects.is_empty() {
            apply_routine_effects(&app_mrm, effects);
        }
        let a = app_mrm.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
        drop(a);
        rebuild_routines_pane(&app_mrm);
    });

    let save_btn = kit::action_btn(
        "Save",
        None,
        kit::ButtonVariant::Primary,
        Some(kit::HelpSpec {
            title: "Save Routine",
            shortcut: None,
            body: Some("Keep this ad-hoc queue as a named Practice Routine."),
        }),
        &ctx,
    );
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    save_btn.set_visible(false);
    let app_ds = app.clone();
    save_btn.connect_clicked(move |_| {
        let saved_ok = {
            let mut a = app_ds.borrow_mut();
            let adhoc = match a.core.session_mgr.active() {
                ActiveSession::Routine(r) if r.is_adhoc() => Some(PracticeRoutine {
                    id: r.routine_id().to_string(),
                    name: r.routine_name().to_string(),
                    items: r.items().to_vec(),
                }),
                _ => None,
            };
            if let Some(routine) = adhoc {
                let saved = a.core.routines.routine_store.save_adhoc_routine(&routine);
                if persist_routines_app(&mut a) {
                    if let ActiveSession::Routine(r) = a.core.session_mgr.active_mut() {
                        let _ = r.save_adhoc_to_store(&mut RoutineStore::default());
                    }
                    a.core.routines.adhoc_to_save = None;
                    a.core.routines.last_routine_id = saved.id;
                    true
                } else {
                    a.core.routines.routine_store.delete(&saved.id);
                    false
                }
            } else {
                false
            }
        };
        if saved_ok {
            schedule_prefs_save(&app_ds, false);
        }
        refresh_top_dock(&app_ds.borrow());
        rebuild_routines_pane(&app_ds);
    });

    let pause_ib = kit::icon_btn(
        crate::icons::UiIcon::Play { playing: true },
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Pause / Resume",
            shortcut: None,
            body: Some("Pause or resume the active Routine item timer."),
        },
        &ctx,
    );
    pause_ib.button.set_focusable(false);
    pause_ib.button.set_focus_on_click(false);
    let app_pa = app.clone();
    pause_ib
        .button
        .connect_clicked(move |_| dock_toggle_pause(&app_pa));

    let auto_next_btn = kit::action_btn(
        "Auto",
        None,
        kit::ButtonVariant::Pill,
        Some(kit::HelpSpec {
            title: "Auto-Next",
            shortcut: None,
            body: Some("Advance to the next Song when playback ends."),
        }),
        &ctx,
    );
    auto_next_btn.set_focusable(false);
    auto_next_btn.set_focus_on_click(false);
    let app_an = app.clone();
    auto_next_btn.connect_clicked(move |_| {
        {
            let mut a = app_an.borrow_mut();
            if let ActiveSession::Playlist(p) = a.core.session_mgr.active_mut() {
                p.auto_next = !p.auto_next;
            }
        }
        refresh_top_dock(&app_an.borrow());
    });

    let loop_all_btn = kit::action_btn(
        "Loop",
        None,
        kit::ButtonVariant::Pill,
        Some(kit::HelpSpec {
            title: "Loop All",
            shortcut: None,
            body: Some("Restart the Playlist after its last Song."),
        }),
        &ctx,
    );
    loop_all_btn.set_focusable(false);
    loop_all_btn.set_focus_on_click(false);
    let app_la = app.clone();
    loop_all_btn.connect_clicked(move |_| {
        {
            let mut a = app_la.borrow_mut();
            if let ActiveSession::Playlist(p) = a.core.session_mgr.active_mut() {
                p.loop_all = !p.loop_all;
            }
        }
        refresh_top_dock(&app_la.borrow());
    });

    let next_ib = kit::icon_btn(
        crate::icons::UiIcon::Next,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Next item",
            shortcut: Some("Alt+Right"),
            body: None,
        },
        &ctx,
    );
    next_ib.button.set_focusable(false);
    next_ib.button.set_focus_on_click(false);
    let app_nx = app.clone();
    next_ib.button.connect_clicked(move |_| dock_next(&app_nx));

    let stop_ib = kit::icon_btn(
        crate::icons::UiIcon::Close,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "End session",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    stop_ib.button.set_focusable(false);
    stop_ib.button.set_focus_on_click(false);
    let app_st = app.clone();
    stop_ib.button.connect_clicked(move |_| dock_stop(&app_st));

    dock.append(&prev_ib.button);
    dock.append(&center_btn);
    dock.append(&timer_lbl);
    dock.append(&missing_rm_btn);
    dock.append(&save_btn);
    dock.append(&pause_ib.button);
    dock.append(&auto_next_btn);
    dock.append(&loop_all_btn);
    dock.append(&next_ib.button);
    dock.append(&stop_ib.button);

    {
        if let Some(sw) = shell::ui_widgets() {
            let mut w = sw.routines.borrow_mut();
            w.dock_box = Some(dock.clone());
            w.dock_prev_btn = Some(prev_ib.button);
            w.dock_center_btn = Some(center_btn);
            w.dock_pos_lbl = Some(pos_lbl);
            w.dock_title_lbl = Some(title_lbl);
            w.dock_secondary_lbl = Some(secondary_lbl);
            w.dock_timer_lbl = Some(timer_lbl);
            w.dock_missing_rm_btn = Some(missing_rm_btn);
            w.dock_save_btn = Some(save_btn);
            w.dock_pause_btn = Some(pause_ib.button);
            w.dock_pause_icon = Some(pause_ib.icon);
            w.dock_auto_next_btn = Some(auto_next_btn);
            w.dock_loop_all_btn = Some(loop_all_btn);
            w.dock_next_btn = Some(next_ib.button);
            w.dock_stop_btn = Some(stop_ib.button);
        }
    }
    dock
}

pub(in crate::ui) fn refresh_top_dock(a: &App) {
    let Some(sw) = shell::ui_widgets() else {
        return;
    };
    let w = sw.routines.borrow();
    let Some(ref dock) = w.dock_box else {
        return;
    };
    let show_sec = dock_show_secondary_text(a.card_width);
    match a.core.session_mgr.active() {
        ActiveSession::Routine(r) => {
            dock.set_visible(true);
            kit::set_tone(
                dock,
                if r.current_due() {
                    kit::Tone::Warn
                } else {
                    kit::Tone::Neutral
                },
            );
            let total = r.items().len();
            let idx = r.current_idx();
            let cur = r.current_item();
            if let Some(ref lbl) = w.dock_pos_lbl {
                lbl.set_label(&format!("{}/{}", idx + 1, total.max(1)));
            }
            if let Some(ref lbl) = w.dock_title_lbl {
                let t = cur
                    .map(|i| target_display_title(a, &i.target, i.fallback_title.as_deref()))
                    .unwrap_or_default();
                lbl.set_label(&t);
            }
            if let Some(ref lbl) = w.dock_secondary_lbl {
                let note = cur.map(|i| i.note.trim()).unwrap_or("");
                let visible = show_sec && !note.is_empty();
                lbl.set_visible(visible);
                if visible {
                    lbl.set_label(&format!("— {note}"));
                }
            }
            if let Some(ref lbl) = w.dock_timer_lbl {
                lbl.set_visible(true);
                kit::set_tone(
                    lbl,
                    if r.current_missing() {
                        kit::Tone::Danger
                    } else if r.current_due() {
                        kit::Tone::Warn
                    } else {
                        kit::Tone::Accent
                    },
                );
                if r.current_missing() {
                    lbl.set_label("Missing");
                } else {
                    lbl.set_label(&format_routine_timer(
                        r.elapsed_s(),
                        cur.and_then(|i| i.target_duration_s),
                        r.current_due(),
                    ));
                }
            }
            if let Some(ref btn) = w.dock_missing_rm_btn {
                btn.set_visible(r.current_missing());
            }
            if let Some(ref btn) = w.dock_save_btn {
                btn.set_visible(r.is_adhoc());
            }
            if let Some(ref btn) = w.dock_pause_btn {
                btn.set_visible(!r.current_missing());
            }
            if let Some(ref ic) = w.dock_pause_icon {
                ic.set_icon(crate::icons::UiIcon::Play {
                    playing: !r.is_timer_paused(),
                });
            }
            if let Some(ref btn) = w.dock_auto_next_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = w.dock_loop_all_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = w.dock_next_btn {
                kit::set_state(btn, kit::UiState::Active, r.current_due());
            }
        }
        ActiveSession::Playlist(p) if !p.is_stopped() => {
            dock.set_visible(true);
            kit::set_tone(dock, kit::Tone::Neutral);
            let slugs = p.song_slugs();
            let total = slugs.len();
            let idx = p.current_idx();
            let song_map: BTreeMap<String, String> = a
                .core
                .catalog
                .list_repertoire_songs()
                .into_iter()
                .map(|s| (s.slug, s.title))
                .collect();
            let title_of = |slug: &str| {
                song_map
                    .get(slug)
                    .cloned()
                    .unwrap_or_else(|| slug.to_string())
            };
            if let Some(ref lbl) = w.dock_pos_lbl {
                lbl.set_label(&format!("{}/{}", idx + 1, total.max(1)));
            }
            if let Some(ref lbl) = w.dock_title_lbl {
                lbl.set_label(&title_of(p.current_song_slug().unwrap_or("")));
            }
            if let Some(ref lbl) = w.dock_secondary_lbl {
                let next_t = playlist_next_title(slugs, idx, p.loop_all, title_of);
                let visible = show_sec && next_t.is_some();
                lbl.set_visible(visible);
                if let Some(nt) = next_t {
                    lbl.set_label(&format!("Next: {nt}"));
                }
            }
            if let Some(ref lbl) = w.dock_timer_lbl {
                lbl.set_visible(false);
            }
            if let Some(ref btn) = w.dock_missing_rm_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = w.dock_save_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = w.dock_pause_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = w.dock_auto_next_btn {
                btn.set_visible(true);
                kit::set_state(btn, kit::UiState::Active, p.auto_next);
            }
            if let Some(ref btn) = w.dock_loop_all_btn {
                btn.set_visible(true);
                kit::set_state(btn, kit::UiState::Active, p.loop_all);
            }
            if let Some(ref btn) = w.dock_next_btn {
                kit::set_state(btn, kit::UiState::Active, false);
            }
        }
        _ => {
            dock.set_visible(false);
            kit::set_tone(dock, kit::Tone::Neutral);
        }
    }
}

pub(in crate::ui) fn build_playlist_queue_popover(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    let sheet = kit::SheetFrame::new("Playlist Tracks", &rows_box, &ctx);
    sheet.set_max_content_height(260);
    sheet.root.set_halign(Align::Center);
    sheet.root.set_valign(Align::Start);
    sheet.root.set_margin_top(44);
    sheet.root.set_size_request(360, -1);
    sheet.root.set_visible(false);

    let end_btn = kit::action_btn("End Playlist", None, kit::ButtonVariant::Ghost, None, &ctx);
    end_btn.set_focusable(false);
    end_btn.set_focus_on_click(false);
    let app_ep = app.clone();
    end_btn.connect_clicked(move |_| dock_stop(&app_ep));
    sheet.action_slot.append(&end_btn);

    let app_cl = app.clone();
    sheet.set_close_handler(move || set_playlist_queue_open(&app_cl, false));

    let pop = sheet.root;
    let title_lbl = sheet.title_label;
    {
        if let Some(sw) = shell::ui_widgets() {
            let mut w = sw.routines.borrow_mut();
            w.queue_popover = Some(pop.clone());
            w.queue_title_lbl = Some(title_lbl);
            w.queue_rows_box = Some(rows_box);
        }
    }
    pop
}

pub(in crate::ui) fn rebuild_playlist_queue_popover(app: &Rc<RefCell<App>>) {
    let Some(sw) = shell::ui_widgets() else {
        return;
    };
    let (title_lbl, rows_box) = {
        let w = sw.routines.borrow();
        let (Some(tl), Some(rb)) = (w.queue_title_lbl.clone(), w.queue_rows_box.clone()) else {
            return;
        };
        (tl, rb)
    };
    let (ctx, info) = {
        let a = app.borrow();
        let info = match a.core.session_mgr.active() {
            ActiveSession::Playlist(p) if !p.is_stopped() => Some((
                p.playlist_name().to_string(),
                p.current_idx(),
                p.song_slugs().to_vec(),
            )),
            _ => None,
        };
        (a.kit_ctx(), info)
    };
    clear_box(&rows_box);
    let Some((name, cur_idx, slugs)) = info else {
        return;
    };
    title_lbl.set_label(&format!("{name}  {}/{}", cur_idx + 1, slugs.len()));
    let song_map: BTreeMap<String, String> = app
        .borrow()
        .core
        .catalog
        .list_repertoire_songs()
        .into_iter()
        .map(|s| (s.slug, s.title))
        .collect();
    for (idx, slug) in slugs.iter().enumerate() {
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        kit::add_class(&row, kit::UiClass::ListRow);
        if idx == cur_idx {
            kit::set_state(&row, kit::UiState::Selected, true);
        }
        let title = song_map
            .get(slug)
            .map(String::as_str)
            .unwrap_or(slug.as_str());
        let lbl = Label::builder()
            .label(format!("{}. {title}", idx + 1))
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&lbl, kit::UiClass::TextBody);
        let btn = kit::action_btn(
            if idx == cur_idx { "Playing" } else { "Play" },
            None,
            kit::ButtonVariant::Pill,
            None,
            &ctx,
        );
        if idx == cur_idx {
            kit::set_state(&btn, kit::UiState::Active, true);
        }
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let app_j = app.clone();
        btn.connect_clicked(move |_| {
            let effs = {
                let mut a = app_j.borrow_mut();
                let all_presets = BiasLibrary::global().list_presets();
                let App { core, .. } = &mut *a;
                let resolver = SongCatalogResolver::new(&core.catalog, &all_presets);
                if let ActiveSession::Playlist(p) = core.session_mgr.active_mut() {
                    p.jump_to(idx, &resolver)
                } else {
                    Vec::new()
                }
            };
            apply_playlist_effects(&app_j, effs);
            refresh_top_dock(&app_j.borrow());
            rebuild_playlist_queue_popover(&app_j);
        });
        row.append(&lbl);
        row.append(&btn);
        rows_box.append(&row);
    }
}

pub(in crate::ui) fn build_session_summary_overlay(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let ov = gtk4::Box::new(Orientation::Vertical, 8);
    kit::add_class(&ov, kit::UiClass::ModalFrame);
    ov.set_halign(Align::Center);
    ov.set_valign(Align::Center);
    ov.set_size_request(380, -1);
    ov.set_visible(false);

    let title_lbl = Label::builder()
        .label("Session Summary")
        .xalign(0.0)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextTitle);
    let stats_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&stats_lbl, kit::UiClass::TextMono);

    let loops_box = gtk4::Box::new(Orientation::Vertical, 4);
    kit::add_class(&loops_box, kit::UiClass::Card);

    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&error_lbl, kit::UiClass::Banner);
    kit::set_tone(&error_lbl, kit::Tone::Danger);
    error_lbl.set_visible(false);

    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    footer.set_halign(Align::End);
    let save_btn = kit::action_btn("Save Routine", None, kit::ButtonVariant::Action, None, &ctx);
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    save_btn.set_visible(false);
    let app_sv = app.clone();
    save_btn.connect_clicked(move |_| {
        let res = {
            let mut a = app_sv.borrow_mut();
            let App { core, routines, .. } = &mut *a;
            try_save_adhoc_summary(&mut core.routines, &mut routines.error_msg)
        };
        match res {
            Ok(()) => {
                schedule_prefs_save(&app_sv, false);
                if let Some(sw) = shell::ui_widgets() {
                    let w = sw.routines.borrow();
                    if let Some(ref lbl) = w.summary_error_lbl {
                        lbl.set_text("");
                        lbl.set_visible(false);
                    }
                    if let Some(ref btn) = w.summary_save_btn {
                        btn.set_visible(false);
                    }
                }
                rebuild_routines_pane(&app_sv);
            }
            Err(msg) => {
                if let Some(sw) = shell::ui_widgets() {
                    let w = sw.routines.borrow();
                    if let Some(ref lbl) = w.summary_error_lbl {
                        lbl.set_text(&msg);
                        lbl.set_visible(true);
                    }
                    if let Some(ref btn) = w.summary_save_btn {
                        btn.set_visible(true);
                    }
                }
            }
        }
    });

    let done_btn = kit::action_btn("Done", None, kit::ButtonVariant::Primary, None, &ctx);
    done_btn.set_focusable(false);
    done_btn.set_focus_on_click(false);
    let app_dn = app.clone();
    done_btn.connect_clicked(move |_| dismiss_session_summary(&app_dn));

    footer.append(&save_btn);
    footer.append(&done_btn);

    ov.append(&title_lbl);
    ov.append(&stats_lbl);
    ov.append(&loops_box);
    ov.append(&error_lbl);
    ov.append(&footer);

    {
        if let Some(sw) = shell::ui_widgets() {
            let mut w = sw.routines.borrow_mut();
            w.summary_overlay = Some(ov.clone());
            w.summary_title_lbl = Some(title_lbl);
            w.summary_stats_lbl = Some(stats_lbl);
            w.summary_loops_box = Some(loops_box);
            w.summary_error_lbl = Some(error_lbl);
            w.summary_save_btn = Some(save_btn);
        }
    }
    ov
}
