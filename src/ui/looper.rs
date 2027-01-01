use super::*;

pub(super) fn current_tab_beat_grid(a: &App) -> Option<metronome::BeatGrid> {
    a.core.tabs_session.cached_beat_grid().cloned()
}

pub(super) fn current_beat_grid(a: &App) -> metronome::BeatGrid {
    if let Some(grid) = current_tab_beat_grid(a) {
        return grid;
    }
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        a.core
            .setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(0.0)
    };
    let beats = a.play_metro().current_beats();
    let grid = metronome::build_beat_grid_from_beats(&beats, dur);
    if grid.is_empty() {
        let fb = metronome::build_beat_schedule(None, &[], 0, resolve_fallback_bpm(a), dur);
        metronome::build_beat_grid_from_beats(&fb, dur)
    } else {
        grid
    }
}

pub(super) fn selected_saved_loop(a: &App) -> Option<&SavedLoop> {
    let id = a.pb().selected_loop_id.as_deref()?;
    a.saved_loops().iter().find(|l| l.id == id)
}

pub(super) fn loop_mastery_display(
    mastery: crate::song_catalog::MasteryState,
    best_clean_speed_pct: Option<u16>,
) -> (kit::Tone, Option<String>) {
    let tone = match mastery {
        crate::song_catalog::MasteryState::Learned => kit::Tone::Ok,
        crate::song_catalog::MasteryState::InProgress => kit::Tone::Warn,
        crate::song_catalog::MasteryState::NotStarted => kit::Tone::Neutral,
    };
    let speed_badge = best_clean_speed_pct.map(|pct| format!("{pct}%"));
    (tone, speed_badge)
}

pub(super) fn update_loop_controls(a: &App) {
    let in_lick = a.licks.in_lick_mode();
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else if in_lick {
        a.licks
            .active_lick
            .as_ref()
            .map(|l| l.duration_s.max(0.1))
            .unwrap_or(0.1)
    } else {
        a.core
            .setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(0.0)
    };

    // Toggle Song-only vs Lick Mode Looper sections
    if let Some(views) = shell::try_ui_shell() {
        let lp = &views.looper;
        lp.scroll.set_visible(!in_lick);
        lp.add_btn.set_visible(!in_lick);
        lp.add_btn.set_sensitive(a.core.tabs_session.has_score());
        lp.ab_bar.set_visible(in_lick);
    }
    if let Some(sw) = shell::ui_widgets()
        && let Some(ref w) = sw.licks.borrow().looper_hint_lbl
    {
        w.set_visible(in_lick);
    }

    if in_lick {
        let ab = a.pb().loop_range;
        let has_ab = ab.is_some();
        let mark_a = a.licks.ephemeral_loop_draft.mark_a;
        let (start_v, end_v) = ab.unwrap_or((mark_a.unwrap_or(0.0), dur));
        if let Some(views) = shell::try_ui_shell() {
            let lp = &views.looper;
            lp.start_lbl.set_text(&fmt_time_cs(start_v));
            kit::set_state(
                &lp.start_lbl,
                kit::UiState::Muted,
                !(has_ab || mark_a.is_some()),
            );
            lp.end_lbl.set_text(&fmt_time_cs(end_v));
            kit::set_state(&lp.end_lbl, kit::UiState::Muted, !has_ab);
            for b in [
                &lp.start_minus_btn,
                &lp.start_plus_btn,
                &lp.end_minus_btn,
                &lp.end_plus_btn,
            ] {
                b.set_sensitive(has_ab);
            }
        }
        refresh_loop_speed_widgets(a);
        refresh_lick_ab_controls(a);
        return;
    }

    refresh_loop_speed_widgets(a);
}

pub(super) fn refresh_loop_speed_widgets(a: &App) {
    let in_lick = a.licks.in_lick_mode();
    let (min_s, max_s) = crate::playback_coordinator::speed_bounds_for_mode(in_lick);
    let clamped = crate::playback_coordinator::clamp_speed_for_mode(a.pb().loop_speed, in_lick);
    let pct = (clamped * 100.0).round();
    let speed_active = a.pb().loop_enabled || in_lick;
    if let Some(views) = shell::try_ui_shell() {
        let lp = &views.looper;
        kit::set_state(&lp.speed_row, kit::UiState::Muted, !speed_active);
        a.syncing_loop_speed.set(true);
        lp.speed_scale.set_range(min_s * 100.0, max_s * 100.0);
        lp.speed_scale.set_value(pct);
        a.syncing_loop_speed.set(false);
        kit::set_button_label(&lp.speed_reset_btn, &format!("{}%", pct as i32));
        kit::set_state(
            &lp.speed_reset_btn,
            kit::UiState::Active,
            speed_active && (clamped - crate::mpv::DEFAULT_SPEED).abs() > 0.001,
        );
    }
}

pub(super) fn set_loop_speed_with_source(
    app: &Rc<RefCell<App>>,
    speed: f64,
    source: SpeedChangeSource,
) {
    let plan = dispatch_playback(app, PlaybackIntent::SetLoopSpeed { speed, source });
    if plan.speed_locked {
        refresh_loop_speed_widgets(&app.borrow());
    }
}

pub(super) fn refresh_count_in_badge(a: &App) {
    let Some(views) = shell::try_ui_shell() else {
        return;
    };
    let lbl = &views.transport.count_in_lbl;
    match a.play_metro().count_in_status() {
        Some(st) => {
            let txt = format!("{} / {}", st.beat, st.total_beats);
            if lbl.text().as_str() != txt {
                lbl.set_text(&txt);
            }
            kit::set_state(
                lbl,
                kit::UiState::Warn,
                st.mode == metronome::LoopCountInMode::PreRoll,
            );
            if !lbl.is_visible() {
                lbl.set_visible(true);
            }
        }
        None => {
            if lbl.is_visible() {
                lbl.set_visible(false);
            }
        }
    }
}

pub(super) fn stop_count_in_ui_timer(_a: &mut App) {
    if let Some(rt) = shell::try_ui_runtime()
        && let Some(tid) = rt.borrow_mut().count_in_timer.take()
    {
        tid.remove();
    }
}

pub(super) fn cancel_loop_count_in(a: &mut App) {
    stop_count_in_ui_timer(a);
    refresh_count_in_badge(a);
}

pub(super) fn ensure_count_in_ui_timer(app: &Rc<RefCell<App>>) {
    if shell::try_ui_runtime().is_some_and(|rt| rt.borrow().count_in_timer.is_some()) {
        return;
    }
    let app_c = app.clone();
    let tid = glib::timeout_add_local(std::time::Duration::from_millis(33), move || {
        let deferred = {
            let mut a = app_c.borrow_mut();
            if a.play_metro().is_count_in_active() {
                refresh_count_in_badge(&a);
                return ControlFlow::Continue;
            }
            if let Some(rt) = shell::try_ui_runtime() {
                rt.borrow_mut().count_in_timer = None;
            }
            let snap = a.player().snapshot();
            if snap.playing {
                snap_tab_clock(&mut a, Some(snap.pos));
            }
            let outcome = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::CountInFinished {
                    pos_s: snap.pos,
                    playing: snap.playing,
                },
            );
            apply_dirty_ui_borrowed(&mut a, &outcome)
        };
        let mut adjusted = deferred;
        if adjusted.dirty.contains(DirtyUi::TAB_ANIM)
            && !app_c.borrow().core.dropdowns.is_tabs_open()
        {
            adjusted.skip_tab_anim = true;
        }
        run_deferred_ui_actions(&app_c, adjusted);
        ControlFlow::Break
    });
    if let Some(rt) = shell::try_ui_runtime() {
        rt.borrow_mut().count_in_timer = Some(tid);
    }
}

pub(super) fn start_loop_count_in(app: &Rc<RefCell<App>>, loop_start_s: f64) {
    let is_preroll = {
        let mut a = app.borrow_mut();
        ensure_song_tabs_loaded(&mut a);
        let tab_grid = current_tab_beat_grid(&a);
        let (fresh_start_s, fresh_bounds) = if let Some(l) = selected_saved_loop(&a) {
            let bounds = metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref());
            (bounds.0, Some(bounds))
        } else {
            (loop_start_s, None)
        };
        let grid = current_beat_grid(&a);
        let song_beats = a.play_metro().current_beats();
        let plan = metronome::plan_loop_count_in_with_beats(
            &grid,
            &song_beats,
            fresh_start_s,
            a.pb().loop_silent_count_in,
        );
        let mode = plan.mode;
        let start_pos = if mode == metronome::LoopCountInMode::PreRoll {
            plan.pre_roll_start_s
        } else {
            a.anim_active = false;
            plan.loop_start_s
        };
        // Pure state sync; UpdateCountInPosition never emits dirty flags or errors.
        let _ = a
            .core
            .playback
            .handle(PlaybackIntent::UpdateCountInPosition {
                pos_s: start_pos,
                loop_range: fresh_bounds,
            });
        snap_tab_clock(&mut a, Some(start_pos));
        a.play_metro_mut().start_loop_count_in(plan);
        refresh_count_in_badge(&a);
        refresh_player_widgets(&a);
        mode == metronome::LoopCountInMode::PreRoll
    };
    ensure_count_in_ui_timer(app);
    if is_preroll {
        ensure_tab_anim(app);
    }
    maybe_auto_switch(app, true);
}

pub(super) fn loop_btn_visual_state(loop_enabled: bool, pinned: bool) -> (bool, bool, bool) {
    (loop_enabled, pinned, loop_enabled || pinned)
}

pub(super) fn refresh_loop_btn(a: &App) {
    let (is_active, is_open, _) = loop_btn_visual_state(
        a.pb().loop_enabled,
        a.core.dropdowns.is_pinned(OverlayId::Looper),
    );
    if let Some(views) = shell::try_ui_shell() {
        kit::set_state(&views.transport.loop_btn, kit::UiState::Active, is_active);
        kit::set_state(&views.transport.loop_btn, kit::UiState::Open, is_open);
        views.transport.loop_icon.queue_draw();
    }
}

pub(super) fn resolved_loop_specs(a: &App) -> Vec<LoopSpec> {
    let tab_grid = if has_coord_saved_loops(a.saved_loops()) {
        current_tab_beat_grid(a)
    } else {
        None
    };
    a.saved_loops()
        .iter()
        .map(|l| {
            let (start_s, end_s) = metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref());
            LoopSpec {
                id: l.id.clone(),
                start_s,
                end_s,
            }
        })
        .collect()
}

pub(super) fn set_looper_enabled(app: &Rc<RefCell<App>>, enabled: bool) {
    if app.borrow().licks.in_lick_mode() {
        if !enabled {
            app.borrow_mut().licks.ephemeral_loop_draft.clear();
        }
        let _ = dispatch_playback(app, PlaybackIntent::SetLoopEnabled { enabled });
        refresh_lick_ab_controls(&app.borrow());
        return;
    }
    let _ = dispatch_playback(app, PlaybackIntent::SetLoopEnabled { enabled });
    rebuild_loop_rows(app);
}

pub(super) fn select_saved_loop(app: &Rc<RefCell<App>>, loop_id: &str) {
    let _ = dispatch_playback(
        app,
        PlaybackIntent::SelectLoop {
            loop_id: loop_id.to_string(),
        },
    );
    rebuild_loop_rows(app);
}

pub(super) fn add_loop_from_range(
    app: &Rc<RefCell<App>>,
    raw_start: f64,
    raw_end: f64,
    seek: bool,
    custom_label: Option<String>,
) {
    let (added, deferred_opt) = {
        let mut a = app.borrow_mut();
        if a.licks.in_lick_mode() {
            let outcome = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::SetLickEphemeralLoop {
                    start_s: raw_start,
                    end_s: raw_end,
                    seek,
                },
            );
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            a.licks.ephemeral_loop_draft.mark_a = a.pb().loop_range.map(|(la, _)| la);
            (outcome.rejected_reason.is_none(), Some(deferred))
        } else {
            let Some(slug) = a.core.setup_session.song().map(|s| s.slug.clone()) else {
                return;
            };
            ensure_song_tabs_loaded(&mut a);
            let grid = current_beat_grid(&a);
            let Some((s_step, e_step)) = grid.snap_range(raw_start, raw_end) else {
                return;
            };
            let label = custom_label
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| metronome::format_default_loop_label(s_step, e_step));
            let start_s = s_step.start_s;
            let item = SavedLoop {
                id: String::new(),
                label,
                start_s,
                end_s: e_step.end_s,
                start_coord: s_step.to_coord(),
                end_coord: e_step.to_coord(),
                mastery: crate::song_catalog::MasteryState::NotStarted,
                best_clean_speed_pct: None,
                practice_time_s: 0,
                last_practiced_at: None,
            };
            match a.core.catalog.add_song_loop(&slug, item) {
                Ok(saved) => {
                    a.refresh_active_song_loops();
                    let added_spec = saved.last().map(|l| LoopSpec {
                        id: l.id.clone(),
                        start_s: l.start_s,
                        end_s: l.end_s,
                    });
                    a.editing_loop_id = None;
                    if let Some(sw) = shell::ui_widgets() {
                        *sw.editing_loop_entry.borrow_mut() = None;
                    }
                    if let Some(loop_spec) = added_spec {
                        let outcome = dispatch_playback_borrowed(
                            &mut a,
                            PlaybackIntent::AddLoop { loop_spec, seek },
                        );
                        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
                        (true, Some(deferred))
                    } else {
                        (true, None)
                    }
                }
                Err(e) => {
                    eprintln!("failed to add Loop for '{slug}': {e}");
                    (false, None)
                }
            }
        }
    };
    if let Some(deferred) = deferred_opt {
        run_deferred_ui_actions(app, deferred);
    }
    if added {
        rebuild_loop_rows(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

pub(super) fn compute_nudged_loop(
    cur: &SavedLoop,
    grid: &metronome::BeatGrid,
    is_start: bool,
    delta_beats: isize,
) -> Option<SavedLoop> {
    let (cur_start, cur_end) = metronome::resolve_saved_loop_bounds(cur, Some(grid));
    let (s_step, e_step) = if is_start {
        grid.step_range_start(cur_start, cur_end, delta_beats)?
    } else {
        grid.step_range_end(cur_start, cur_end, delta_beats)?
    };
    if (s_step.start_s - cur_start).abs() < 1e-4 && (e_step.end_s - cur_end).abs() < 1e-4 {
        return None;
    }
    Some(SavedLoop {
        id: cur.id.clone(),
        label: cur.label.clone(),
        start_s: s_step.start_s,
        end_s: e_step.end_s,
        start_coord: s_step.to_coord(),
        end_coord: e_step.to_coord(),
        mastery: cur.mastery,
        best_clean_speed_pct: cur.best_clean_speed_pct,
        practice_time_s: cur.practice_time_s,
        last_practiced_at: cur.last_practiced_at.clone(),
    })
}

pub(super) fn nudge_selected_loop(app: &Rc<RefCell<App>>, is_start: bool, delta_beats: isize) {
    if app.borrow().licks.in_lick_mode() {
        lick_nudge_ephemeral_loop(
            app,
            is_start,
            delta_beats as f64 * crate::lick_library::LICK_EPHEMERAL_NUDGE_S,
        );
        return;
    }
    let updated = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.core.setup_session.song().map(|s| s.slug.clone()) else {
            return;
        };
        let Some(cur) = selected_saved_loop(&a).cloned() else {
            return;
        };
        ensure_song_tabs_loaded(&mut a);
        let grid = current_beat_grid(&a);
        let Some(next) = compute_nudged_loop(&cur, &grid, is_start, delta_beats) else {
            return;
        };
        let new_start_s = next.start_s;
        let new_end_s = next.end_s;
        match a.core.catalog.update_song_loop(&slug, next) {
            Ok(saved) => {
                let _ = saved;
                a.refresh_active_song_loops();
                let outcome = dispatch_playback_borrowed(
                    &mut a,
                    PlaybackIntent::NudgeSelectedLoop {
                        is_start,
                        new_start_s,
                        new_end_s,
                    },
                );
                let _ = apply_dirty_ui_borrowed(&mut a, &outcome);
                true
            }
            Err(e) => {
                eprintln!("failed to update Loop '{}' for '{slug}': {e}", cur.id);
                false
            }
        }
    };
    if updated {
        rebuild_loop_rows(app);
    }
}

pub(super) fn rename_saved_loop(app: &Rc<RefCell<App>>, loop_id: &str, new_label: &str) -> bool {
    let trimmed = new_label.trim();
    let changed = {
        let mut a = app.borrow_mut();
        let mut clear_edit = false;
        let ok = if trimmed.is_empty() {
            clear_edit = true;
            true
        } else if let (Some(slug), Some(mut item)) = (
            a.core.setup_session.song().map(|s| s.slug.clone()),
            a.saved_loops().iter().find(|l| l.id == loop_id).cloned(),
        ) {
            if item.label == trimmed {
                clear_edit = true;
                true
            } else {
                item.label = trimmed.to_string();
                match a.core.catalog.update_song_loop(&slug, item) {
                    Ok(saved) => {
                        let _ = saved;
                        clear_edit = true;
                        a.refresh_active_song_loops();
                        true
                    }
                    Err(e) => {
                        eprintln!("failed to rename Loop '{loop_id}' for '{slug}': {e}");
                        false
                    }
                }
            }
        } else {
            clear_edit = true;
            true
        };
        if clear_edit && a.editing_loop_id.as_deref() == Some(loop_id) {
            a.editing_loop_id = None;
            if let Some(sw) = shell::ui_widgets() {
                *sw.editing_loop_entry.borrow_mut() = None;
            }
        }
        ok
    };
    if changed {
        rebuild_loop_rows(app);
    }
    changed
}

pub(super) fn delete_saved_loop(app: &Rc<RefCell<App>>, loop_id: &str) {
    let deleted = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.core.setup_session.song().map(|s| s.slug.clone()) else {
            return;
        };
        match a.core.catalog.delete_song_loop(&slug, loop_id) {
            Ok(saved) => {
                let _ = saved;
                a.refresh_active_song_loops();
                if a.editing_loop_id.as_deref() == Some(loop_id) {
                    a.editing_loop_id = None;
                    if let Some(sw) = shell::ui_widgets() {
                        *sw.editing_loop_entry.borrow_mut() = None;
                    }
                }
                let outcome = dispatch_playback_borrowed(
                    &mut a,
                    PlaybackIntent::DeleteLoop {
                        loop_id: loop_id.to_string(),
                    },
                );
                let _ = apply_dirty_ui_borrowed(&mut a, &outcome);
                sync_tab_loops(&a);
                refresh_player_widgets(&a);
                true
            }
            Err(e) => {
                eprintln!("failed to delete Loop '{loop_id}' for '{slug}': {e}");
                false
            }
        }
    };
    if deleted {
        rebuild_loop_rows(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

pub(super) fn sync_tab_loops(a: &App) {
    if let Some(views) = shell::try_ui_shell() {
        let tc = &views.tabs.canvas;
        let tab_grid = if a
            .saved_loops()
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
        {
            current_tab_beat_grid(a)
        } else {
            None
        };
        let loops: Vec<(f64, f64)> = a
            .saved_loops()
            .iter()
            .map(|l| metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref()))
            .collect();
        let active_idx = a
            .pb()
            .selected_loop_id
            .as_deref()
            .and_then(|sid| a.saved_loops().iter().position(|l| l.id == sid));
        tc.set_loops(loops, active_idx, a.pb().loop_enabled);
    }
}

pub(super) fn refresh_tab_loop_widgets(a: &App) {
    let ui = a
        .core
        .tabs_session
        .loop_pick_ui_state(a.pb().loop_range.is_some());
    sync_tab_loops(a);
    if let Some(views) = shell::try_ui_shell() {
        let tc = &views.tabs.canvas;
        tc.set_bar_pick_mode(ui.pick_mode, ui.pending_range);
    }
}

pub(super) fn cancel_tab_loop_pick(a: &mut App) {
    let plan = a.core.tabs_session.cancel_loop_pick();
    if plan.refresh_tab_loop_widgets {
        refresh_tab_loop_widgets(a);
    }
}

pub(super) fn handle_tab_beat_pick(app: &Rc<RefCell<App>>, pick: BeatPick) {
    let range_to_apply = {
        let mut a = app.borrow_mut();
        let (plan, range) = a.core.tabs_session.pick_beat(pick);
        if plan.refresh_tab_loop_widgets {
            refresh_tab_loop_widgets(&a);
        }
        range
    };
    if let Some((s, e)) = range_to_apply {
        add_loop_from_range(app, s, e, true, None);
    }
}

pub(super) fn ensure_tabs_for_saved_loops(a: &mut App) {
    if has_coord_saved_loops(a.saved_loops()) {
        ensure_song_tabs_loaded(a);
    }
}

pub(super) fn rebuild_loop_rows(app: &Rc<RefCell<App>>) {
    if app.borrow().licks.in_lick_mode() {
        let a = app.borrow();
        update_loop_controls(&a);
        return;
    }
    let (rows_box, loops, selected_id, loop_enabled, editing_id, tab_grid, ctx) = {
        let Some(views) = shell::try_ui_shell() else {
            return;
        };
        let rb = views.looper.rows_box.clone();
        let mut a = app.borrow_mut();
        ensure_tabs_for_saved_loops(&mut a);
        let tg = if has_coord_saved_loops(a.saved_loops()) {
            current_tab_beat_grid(&a)
        } else {
            None
        };
        (
            rb,
            a.saved_loops().to_vec(),
            a.pb().selected_loop_id.clone(),
            a.pb().loop_enabled,
            a.editing_loop_id.clone(),
            tg,
            a.kit_ctx(),
        )
    };
    if let Some(sw) = shell::ui_widgets() {
        *sw.editing_loop_entry.borrow_mut() = None;
    }
    clear_box(&rows_box);
    if loops.is_empty() {
        let empty = Label::builder()
            .label("No saved loops yet")
            .xalign(0.5)
            .hexpand(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        rows_box.append(&empty);
    } else {
        for item in &loops {
            let is_active = loop_enabled && selected_id.as_deref() == Some(item.id.as_str());
            let is_editing = editing_id.as_deref() == Some(item.id.as_str());
            let rb = gtk4::Box::new(Orientation::Horizontal, 4);
            kit::add_class(&rb, kit::UiClass::ListRow);
            kit::set_state(&rb, kit::UiState::Selected, is_active);

            if is_editing {
                let ent = Entry::new();
                kit::add_class(&ent, kit::UiClass::Input);
                ent.set_hexpand(true);
                ent.set_text(&item.label);
                let id_a = item.id.clone();
                let app_a = app.clone();
                ent.connect_activate(move |e| {
                    if rename_saved_loop(&app_a, &id_a, &e.text()) {
                        let win = shell::try_ui_shell()
                            .expect("UiShell installed")
                            .win
                            .clone();
                        RootExt::set_focus(&win, None::<&Widget>);
                        notify_dropdown_focus_leave(&app_a, OverlayId::Looper);
                    }
                });
                let id_f = item.id.clone();
                connect_dropdown_entry_focus_leave(
                    &ent,
                    app,
                    OverlayId::Looper,
                    move |app_c, txt| {
                        let should_commit = {
                            let a = app_c.borrow();
                            a.core.dropdowns.is_open(OverlayId::Looper)
                                && a.editing_loop_id.as_deref() == Some(id_f.as_str())
                        };
                        if should_commit {
                            rename_saved_loop(app_c, &id_f, txt);
                        }
                    },
                );
                if let Some(sw) = shell::ui_widgets() {
                    *sw.editing_loop_entry.borrow_mut() = Some(ent.clone());
                }
                rb.append(&ent);
                let ent_g = ent.clone();
                glib::idle_add_local_once(move || {
                    ent_g.grab_focus();
                    ent_g.select_region(0, -1);
                });
            } else {
                let (tone, best_pct_badge) =
                    loop_mastery_display(item.mastery, item.best_clean_speed_pct);
                let sel_btn = Button::new();
                kit::add_class(&sel_btn, kit::UiClass::BtnGhost);
                sel_btn.set_hexpand(true);
                sel_btn.set_focusable(false);
                sel_btn.set_focus_on_click(false);
                let inner = gtk4::Box::new(Orientation::Horizontal, 6);
                inner.set_valign(Align::Center);

                // Read-only Mastery State dot
                let mdot = DrawingArea::new();
                mdot.set_content_width(8);
                mdot.set_content_height(8);
                mdot.set_valign(Align::Center);
                let mastery = item.mastery;
                let app_md = app.clone();
                mdot.set_draw_func(move |_da, cr, w, h| {
                    let pal = shell::try_ui_shell()
                        .map(|s| s.theme_registry.palette())
                        .unwrap_or_else(|| {
                            crate::theme::resolve_palette(app_md.borrow().theme_mode).0
                        });
                    let col = match mastery {
                        crate::song_catalog::MasteryState::Learned => pal.sem_green,
                        crate::song_catalog::MasteryState::InProgress => pal.sem_amber,
                        crate::song_catalog::MasteryState::NotStarted => pal.border_strong,
                    };
                    let cx = w as f64 * 0.5;
                    let cy = h as f64 * 0.5;
                    let r = (w.min(h) as f64 * 0.5) - 0.5;
                    kit::cairo_set_color(cr, col, 1.0);
                    cr.arc(cx, cy, r, 0.0, 2.0 * PI);
                    let _ = cr.fill();
                });
                ctx.registry.register_area(&mdot);
                inner.append(&mdot);

                let name_lbl = Label::builder()
                    .label(&item.label)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                kit::add_class(&name_lbl, kit::UiClass::TextBody);
                inner.append(&name_lbl);

                if let Some(pct_txt) = best_pct_badge {
                    let pill = kit::pill_label(&pct_txt, tone, None, &ctx);
                    inner.append(&pill);
                }

                let (res_s, res_e) = metronome::resolve_saved_loop_bounds(item, tab_grid.as_ref());
                let time_lbl = Label::builder()
                    .label(format!("{}–{}", fmt_time(res_s), fmt_time(res_e)))
                    .xalign(1.0)
                    .build();
                kit::add_class(&time_lbl, kit::UiClass::TextMono);
                kit::add_class(&time_lbl, kit::UiClass::TextMuted);
                inner.append(&time_lbl);
                sel_btn.set_child(Some(&inner));
                let id_s = item.id.clone();
                let app_s = app.clone();
                sel_btn.connect_clicked(move |_| {
                    select_saved_loop(&app_s, &id_s);
                });
                rb.append(&sel_btn);

                let ren_ib = kit::icon_btn(
                    icons::UiIcon::Edit,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Rename loop",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                let ren_btn = ren_ib.button;
                kit::set_state(&ren_btn, kit::UiState::Compact, true);
                ren_btn.set_valign(Align::Center);
                ren_btn.set_focusable(false);
                ren_btn.set_focus_on_click(false);
                let id_r = item.id.clone();
                let app_r = app.clone();
                ren_btn.connect_clicked(move |_| {
                    app_r.borrow_mut().editing_loop_id = Some(id_r.clone());
                    rebuild_loop_rows(&app_r);
                });
                rb.append(&ren_btn);
            }

            let id_d = item.id.clone();
            let app_d = app.clone();
            let del_ib = kit::icon_btn(
                icons::UiIcon::Trash,
                kit::ButtonVariant::FlatIcon,
                kit::HelpSpec {
                    title: "Delete loop",
                    shortcut: None,
                    body: None,
                },
                &ctx,
            );
            let del_btn = del_ib.button;
            kit::set_state(&del_btn, kit::UiState::Compact, true);
            del_btn.set_valign(Align::Center);
            del_btn.set_focusable(false);
            del_btn.set_focus_on_click(false);
            del_btn.connect_clicked(move |_| {
                delete_saved_loop(&app_d, &id_d);
            });
            rb.append(&del_btn);
            rows_box.append(&rb);
        }
    }
}

#[derive(Clone)]
pub(super) struct LooperView {
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
    pub(super) rows_box: gtk4::Box,
    pub(super) speed_row: gtk4::Box,
    pub(super) speed_scale: Scale,
    pub(super) speed_reset_btn: Button,
    pub(super) start_lbl: Label,
    pub(super) end_lbl: Label,
    pub(super) start_minus_btn: Button,
    pub(super) start_plus_btn: Button,
    pub(super) end_minus_btn: Button,
    pub(super) end_plus_btn: Button,
    pub(super) add_btn: Button,
    pub(super) ab_bar: gtk4::Box,
}

pub(super) fn build_looper_drawer(app: &Rc<RefCell<App>>, loop_btn: &Button) -> LooperView {
    // Floating Looper dropdown (anchored below loop_btn via card_overlay)
    let frame = kit::popover_frame(DropdownAlign::Start, OverlayId::Looper.spec().width);
    let loop_drawer = frame.root.clone();
    loop_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Looper, loop_btn, &loop_drawer);
    let ctx = app.borrow().kit_ctx();

    // Zone 1: Speed slider, compact -/+ steppers, and clickable 100% reset
    let loop_speed_row = gtk4::Box::new(Orientation::Horizontal, 4);
    kit::add_class(&loop_speed_row, kit::UiClass::Card);
    loop_speed_row.set_valign(Align::Center);
    let sp_minus_ib = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Decrease loop speed",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let sp_minus = sp_minus_ib.button;
    kit::set_state(&sp_minus, kit::UiState::Compact, true);
    sp_minus.set_focusable(false);
    sp_minus.set_focus_on_click(false);
    let app_spm = app.clone();
    sp_minus.connect_clicked(move |_| {
        let next = app_spm.borrow().pb().loop_speed - LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed_with_source(&app_spm, next, SpeedChangeSource::StepButton);
    });
    let loop_speed_scale = Scale::with_range(
        Orientation::Horizontal,
        crate::mpv::MIN_SPEED * 100.0,
        crate::mpv::MAX_SPEED * 100.0,
        LOOP_SPEED_STEP_PCT,
    );
    kit::add_class(&loop_speed_scale, kit::UiClass::Slider);
    loop_speed_scale.set_hexpand(true);
    loop_speed_scale.set_valign(Align::Center);
    loop_speed_scale.set_draw_value(false);
    loop_speed_scale.set_focusable(false);
    loop_speed_scale.set_value(app.borrow().pb().loop_speed * 100.0);
    let app_sps = app.clone();
    loop_speed_scale.connect_value_changed(move |sc| {
        let pct = (sc.value() / LOOP_SPEED_STEP_PCT).round() * LOOP_SPEED_STEP_PCT;
        let Ok(mut a) = app_sps.try_borrow_mut() else {
            return;
        };
        if a.syncing_loop_speed.get() {
            return;
        }
        let snapped =
            crate::playback_coordinator::clamp_speed_for_mode(pct / 100.0, a.licks.in_lick_mode());
        let outcome = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::SetLoopSpeed {
                speed: snapped,
                source: SpeedChangeSource::Slider,
            },
        );
        let _ = apply_dirty_ui_borrowed(&mut a, &outcome);
        if outcome.speed_locked {
            refresh_loop_speed_widgets(&a);
        }
    });
    let sp_plus_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Increase loop speed",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let sp_plus = sp_plus_ib.button;
    kit::set_state(&sp_plus, kit::UiState::Compact, true);
    sp_plus.set_focusable(false);
    sp_plus.set_focus_on_click(false);
    let app_spp = app.clone();
    sp_plus.connect_clicked(move |_| {
        let next = app_spp.borrow().pb().loop_speed + LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed_with_source(&app_spp, next, SpeedChangeSource::StepButton);
    });
    let loop_speed_reset_btn = kit::action_btn(
        "100%",
        None,
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Reset speed",
            shortcut: None,
            body: Some("Return playback speed to 100%"),
        }),
        &ctx,
    );
    loop_speed_reset_btn.set_focusable(false);
    loop_speed_reset_btn.set_focus_on_click(false);
    let app_spr = app.clone();
    loop_speed_reset_btn.connect_clicked(move |_| {
        set_loop_speed_with_source(
            &app_spr,
            crate::mpv::DEFAULT_SPEED,
            SpeedChangeSource::Reset,
        );
    });
    loop_speed_row.append(&sp_minus);
    loop_speed_row.append(&loop_speed_scale);
    loop_speed_row.append(&sp_plus);
    loop_speed_row.append(&loop_speed_reset_btn);
    frame.zone_1.append(&loop_speed_row);

    // Zone 2: Saved loops (Song mode) or ephemeral A-B nudgers (Lick mode)
    let ab_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    ab_bar.set_valign(Align::Center);
    let ra_box = gtk4::Box::new(Orientation::Horizontal, 3);
    ra_box.set_hexpand(true);
    let am_ib = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge start earlier",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let am = am_ib.button;
    kit::set_state(&am, kit::UiState::Compact, true);
    am.set_focusable(false);
    am.set_focus_on_click(false);
    let loop_start_lbl = Label::builder()
        .label("0:00.00")
        .xalign(0.5)
        .hexpand(true)
        .build();
    kit::add_class(&loop_start_lbl, kit::UiClass::Badge);
    kit::add_class(&loop_start_lbl, kit::UiClass::TextMono);
    let ap_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge start later",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let ap = ap_ib.button;
    kit::set_state(&ap, kit::UiState::Compact, true);
    ap.set_focusable(false);
    ap.set_focus_on_click(false);
    ra_box.append(&am);
    ra_box.append(&loop_start_lbl);
    ra_box.append(&ap);

    let dash = Label::builder().label("–").valign(Align::Center).build();
    kit::add_class(&dash, kit::UiClass::TextMuted);

    let rb_box = gtk4::Box::new(Orientation::Horizontal, 3);
    rb_box.set_hexpand(true);
    let bm_ib = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge end earlier",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let bm = bm_ib.button;
    kit::set_state(&bm, kit::UiState::Compact, true);
    bm.set_focusable(false);
    bm.set_focus_on_click(false);
    let loop_end_lbl = Label::builder()
        .label("0:00.00")
        .xalign(0.5)
        .hexpand(true)
        .build();
    kit::add_class(&loop_end_lbl, kit::UiClass::Badge);
    kit::add_class(&loop_end_lbl, kit::UiClass::TextMono);
    let bp_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge end later",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let bp = bp_ib.button;
    kit::set_state(&bp, kit::UiState::Compact, true);
    bp.set_focusable(false);
    bp.set_focus_on_click(false);
    rb_box.append(&bm);
    rb_box.append(&loop_end_lbl);
    rb_box.append(&bp);

    ab_bar.append(&ra_box);
    ab_bar.append(&dash);
    ab_bar.append(&rb_box);
    ab_bar.set_visible(false);

    for (btn, is_start, delta_beats) in [
        (&am, true, -1isize),
        (&ap, true, 1isize),
        (&bm, false, -1isize),
        (&bp, false, 1isize),
    ] {
        let app_n = app.clone();
        attach_hold_repeat(
            btn,
            Rc::new(move || {
                nudge_selected_loop(&app_n, is_start, delta_beats);
            }),
            app.clone(),
            |a| {
                a.core.dropdowns.is_open(OverlayId::Looper)
                    && (a.pb().selected_loop_id.is_some()
                        || (a.licks.in_lick_mode() && a.pb().loop_range.is_some()))
            },
        );
    }

    // Lick Mode ephemeral hint (Set A / Set B / Clear live in Row 1 Lick strip only)
    let looper_lick_hint_lbl = Label::builder()
        .label("Full-Lick repeat (session-only A–B)")
        .xalign(0.5)
        .wrap(true)
        .build();
    kit::add_class(&looper_lick_hint_lbl, kit::UiClass::EmptyState);
    looper_lick_hint_lbl.set_visible(false);
    frame.zone_2.append(&looper_lick_hint_lbl);

    let loop_scroll = ScrolledWindow::new();
    loop_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    loop_scroll.set_overlay_scrolling(true);
    loop_scroll.set_kinetic_scrolling(false);
    loop_scroll.set_propagate_natural_height(true);
    if let Some((_, max_h)) = OverlayId::Looper.spec().scroll_bounds {
        loop_scroll.set_max_content_height(max_h);
    }
    loop_scroll.set_focusable(false);
    let loop_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    loop_rows_box.set_margin_end(8);
    loop_scroll.set_child(Some(&loop_rows_box));
    frame.zone_2.append(&loop_scroll);

    let loop_add_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::Action,
        kit::HelpSpec {
            title: "Add loop from tabs",
            shortcut: None,
            body: Some("Select start and end bars on the tab to save a loop"),
        },
        &ctx,
    );
    let loop_add_btn = loop_add_ib.button;
    loop_add_btn.set_hexpand(true);
    loop_add_btn.set_halign(Align::Fill);
    loop_add_btn.set_focusable(false);
    loop_add_btn.set_focus_on_click(false);
    let app_la = app.clone();
    loop_add_btn.connect_clicked(move |_| {
        let started = {
            let mut a = app_la.borrow_mut();
            ensure_song_tabs_loaded(&mut a);
            if !a.core.tabs_session.has_score() {
                false
            } else {
                if !a.core.tabs_session.loop_pick_ui_state(false).pick_mode {
                    let plan = a.core.tabs_session.toggle_loop_pick();
                    execute_tabs_plan(&mut a, plan);
                }
                true
            }
        };
        if started {
            if !app_la.borrow().core.dropdowns.is_tabs_open() {
                set_tabs_open(&app_la, true);
            }
            set_toolbar_dropdown_open(&app_la, OverlayId::Looper, false);
        }
    });
    frame.zone_2.append(&loop_add_btn);

    frame.zone_2.append(&ab_bar);

    if let Some(sw) = shell::ui_widgets() {
        sw.licks.borrow_mut().looper_hint_lbl = Some(looper_lick_hint_lbl);
    }
    LooperView {
        drawer: loop_drawer,
        scroll: loop_scroll,
        rows_box: loop_rows_box,
        speed_row: loop_speed_row,
        speed_scale: loop_speed_scale,
        speed_reset_btn: loop_speed_reset_btn,
        start_lbl: loop_start_lbl,
        end_lbl: loop_end_lbl,
        start_minus_btn: am,
        start_plus_btn: ap,
        end_minus_btn: bm,
        end_plus_btn: bp,
        add_btn: loop_add_btn,
        ab_bar,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song_catalog::LoopCoord;
    #[test]
    fn test_compute_nudged_loop_preserves_coords_on_tabs_grid() {
        // Mixed-meter grid shifted by +1.0s offset (e.g. after a Sync Anchor or offset update)
        let grid = mk_test_tabs_grid(
            &[
                (1, 4, 4, 1.0, 3.0),  // 4 beats @ 0.5s
                (2, 5, 8, 3.0, 4.25), // 5 beats @ 0.25s
            ],
            5.0,
        );
        // Saved loop has stale unshifted start_s/end_s, but valid bar/beat coords for Bar 1 beat 1 – Bar 2 beat 2
        let cur = SavedLoop {
            id: "l1".to_string(),
            label: "Bar 1.1 – 2.2".to_string(),
            start_s: 0.0,
            end_s: 2.5,
            start_coord: Some(LoopCoord {
                bar: 1,
                pass: 1,
                beat: 1,
            }),
            end_coord: Some(LoopCoord {
                bar: 2,
                pass: 1,
                beat: 2,
            }),
            mastery: crate::song_catalog::MasteryState::InProgress,
            best_clean_speed_pct: Some(85),
            practice_time_s: 120,
            last_practiced_at: Some("2026-05-01T12:00:00Z".to_string()),
        };

        // Nudging end +1 beat steps from Bar 2 beat 2 -> Bar 2 beat 3 on the shifted 5/8 bar
        let nudged_end = compute_nudged_loop(&cur, &grid, false, 1).expect("nudged end");
        assert!((nudged_end.start_s - 1.0).abs() < 1e-6);
        assert!((nudged_end.end_s - 3.75).abs() < 1e-6);
        assert_eq!(
            nudged_end.mastery,
            crate::song_catalog::MasteryState::InProgress
        );
        assert_eq!(nudged_end.best_clean_speed_pct, Some(85));
        assert_eq!(nudged_end.practice_time_s, 120);
        assert_eq!(
            nudged_end.last_practiced_at.as_deref(),
            Some("2026-05-01T12:00:00Z")
        );
        assert_eq!(
            nudged_end.start_coord,
            Some(LoopCoord {
                bar: 1,
                pass: 1,
                beat: 1
            })
        );
        assert_eq!(
            nudged_end.end_coord,
            Some(LoopCoord {
                bar: 2,
                pass: 1,
                beat: 3
            })
        );

        // Nudging start +1 beat steps from Bar 1 beat 1 -> Bar 1 beat 2 preserving coords
        let nudged_start = compute_nudged_loop(&nudged_end, &grid, true, 1).expect("nudged start");
        assert!((nudged_start.start_s - 1.5).abs() < 1e-6);
        assert!((nudged_start.end_s - 3.75).abs() < 1e-6);
        assert_eq!(
            nudged_start.start_coord,
            Some(LoopCoord {
                bar: 1,
                pass: 1,
                beat: 2
            })
        );
        assert_eq!(
            nudged_start.end_coord,
            Some(LoopCoord {
                bar: 2,
                pass: 1,
                beat: 3
            })
        );

        // Fallback drum-onset/default grid continues to work without coords
        let fallback_beats = metronome::build_beat_schedule(None, &[], 0, 120.0, 4.0);
        let fallback_grid = metronome::build_beat_grid_from_beats(&fallback_beats, 4.0);
        let fb_loop = SavedLoop {
            id: "fb1".to_string(),
            label: "0:00 – 0:02".to_string(),
            start_s: 0.0,
            end_s: 2.0,
            start_coord: None,
            end_coord: None,
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        let fb_nudged = compute_nudged_loop(&fb_loop, &fallback_grid, false, 1).expect("fb nudge");
        assert!((fb_nudged.end_s - 2.5).abs() < 1e-6);
        assert_eq!(fb_nudged.start_coord, None);
        assert_eq!(fb_nudged.end_coord, None);
    }

    #[test]
    fn test_loop_mastery_display_maps_states_and_best_speed() {
        assert_eq!(
            loop_mastery_display(crate::song_catalog::MasteryState::NotStarted, None),
            (kit::Tone::Neutral, None)
        );
        assert_eq!(
            loop_mastery_display(crate::song_catalog::MasteryState::InProgress, Some(85)),
            (kit::Tone::Warn, Some("85%".to_string()))
        );
        assert_eq!(
            loop_mastery_display(crate::song_catalog::MasteryState::Learned, Some(100)),
            (kit::Tone::Ok, Some("100%".to_string()))
        );
    }

    #[test]
    fn test_loop_btn_visual_state_matches_toolbar_active_and_open() {
        assert_eq!(loop_btn_visual_state(false, false), (false, false, false));
        assert_eq!(loop_btn_visual_state(false, true), (false, true, true));
        assert_eq!(loop_btn_visual_state(true, false), (true, false, true));
        assert_eq!(loop_btn_visual_state(true, true), (true, true, true));
    }
}
