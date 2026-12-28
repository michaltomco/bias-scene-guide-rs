use super::*;

pub(super) fn current_tab_beat_grid(a: &App) -> Option<metronome::BeatGrid> {
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
    };
    if let (Some(score), false) = (a.tab_score.as_ref(), a.tab_slots.is_empty()) {
        Some(metronome::build_beat_grid_from_tabs(
            score,
            &a.tab_slots,
            a.tab_part_idx,
            dur,
        ))
    } else {
        None
    }
}

pub(super) fn current_beat_grid(a: &App) -> metronome::BeatGrid {
    if let Some(grid) = current_tab_beat_grid(a) {
        return grid;
    }
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
    };
    let beats = a.play_metro.current_beats();
    let grid = metronome::build_beat_grid_from_beats(&beats, dur);
    if grid.is_empty() {
        let fb = metronome::build_beat_schedule(None, &[], 0, resolve_fallback_bpm(a), dur);
        metronome::build_beat_grid_from_beats(&fb, dur)
    } else {
        grid
    }
}

pub(super) fn selected_saved_loop(a: &App) -> Option<&SavedLoop> {
    let id = a.selected_loop_id.as_deref()?;
    a.saved_loops.iter().find(|l| l.id == id)
}

pub(super) fn update_loop_controls(a: &App) {
    let in_lick = a.licks.in_lick_mode();
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else if in_lick {
        a.licks
            .active_lick
            .as_ref()
            .map(|l| l.duration_s.max(0.1))
            .unwrap_or(0.1)
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
    };

    // Toggle Song-only vs Lick Mode Looper sections
    if let Some(ref w) = a.loop_power_btn {
        w.set_visible(!in_lick);
    }
    if let Some(ref w) = a.loop_ci_row {
        w.set_visible(!in_lick);
    }
    if let Some(ref w) = a.loop_scroll {
        w.set_visible(!in_lick);
    }
    if let Some(ref w) = a.loop_add_btn {
        w.set_visible(!in_lick);
    }
    if in_lick && let Some(ref w) = a.loop_scene_box {
        w.set_visible(false);
    }
    if let Some(ref w) = a.licks.looper_ab_row {
        w.set_visible(in_lick);
    }
    if let Some(ref w) = a.licks.looper_hint_lbl {
        w.set_visible(in_lick);
    }

    if in_lick {
        let ab = a.licks.ephemeral_loop;
        let has_ab = ab.is_some();
        let mark_a = a.licks.ephemeral_loop_draft.mark_a;
        let (start_v, end_v) = ab.unwrap_or((mark_a.unwrap_or(0.0), dur));
        if let Some(ref la) = a.loop_start_lbl {
            la.set_text(&fmt_time_cs(start_v));
            if has_ab || mark_a.is_some() {
                la.remove_css_class("dim");
            } else {
                la.add_css_class("dim");
            }
        }
        if let Some(ref lb) = a.loop_end_lbl {
            lb.set_text(&fmt_time_cs(end_v));
            if has_ab {
                lb.remove_css_class("dim");
            } else {
                lb.add_css_class("dim");
            }
        }
        for b in [
            &a.loop_start_minus_btn,
            &a.loop_start_plus_btn,
            &a.loop_end_minus_btn,
            &a.loop_end_plus_btn,
        ]
        .into_iter()
        .flatten()
        {
            b.set_sensitive(has_ab);
        }
        refresh_loop_speed_widgets(a);
        refresh_lick_ab_controls(a);
        return;
    }

    let sel = selected_saved_loop(a);
    let has_sel = sel.is_some();
    let tab_grid = if sel.is_some_and(|l| l.start_coord.is_some() && l.end_coord.is_some()) {
        current_tab_beat_grid(a)
    } else {
        None
    };
    let (start_v, end_v) = sel
        .map(|l| metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref()))
        .unwrap_or((0.0, dur));
    if let Some(ref la) = a.loop_start_lbl {
        la.set_text(&fmt_time_cs(start_v));
        if has_sel {
            la.remove_css_class("dim");
        } else {
            la.add_css_class("dim");
        }
    }
    if let Some(ref lb) = a.loop_end_lbl {
        lb.set_text(&fmt_time_cs(end_v));
        if has_sel {
            lb.remove_css_class("dim");
        } else {
            lb.add_css_class("dim");
        }
    }
    for b in [
        &a.loop_start_minus_btn,
        &a.loop_start_plus_btn,
        &a.loop_end_minus_btn,
        &a.loop_end_plus_btn,
    ]
    .into_iter()
    .flatten()
    {
        b.set_sensitive(has_sel);
    }
    if let Some(ref pb) = a.loop_power_btn {
        if a.loop_enabled {
            pb.add_css_class("power-on");
        } else {
            pb.remove_css_class("power-on");
        }
    }
    refresh_loop_speed_widgets(a);
    if let Some(ref pi) = a.loop_power_icon {
        pi.queue_draw();
    }
    refresh_loop_count_in_btns(a);
}

pub(super) fn refresh_loop_speed_widgets(a: &App) {
    let in_lick = a.licks.in_lick_mode();
    let (min_s, max_s) =
        crate::playback_coordinator::PlaybackCoordinator::speed_bounds_for_mode(in_lick);
    let clamped = crate::playback_coordinator::clamp_speed_for_mode(a.loop_speed, in_lick);
    let pct = (clamped * 100.0).round();
    let speed_active = a.loop_enabled || in_lick;
    if let Some(ref row) = a.loop_speed_row {
        if speed_active {
            row.remove_css_class("dim");
        } else {
            row.add_css_class("dim");
        }
    }
    if let Some(ref sc) = a.loop_speed_scale {
        a.syncing_loop_speed.set(true);
        sc.set_range(min_s * 100.0, max_s * 100.0);
        sc.set_value(pct);
        a.syncing_loop_speed.set(false);
    }
    if let Some(ref btn) = a.loop_speed_reset_btn {
        btn.set_label(&format!("{}%", pct as i32));
        if speed_active && (clamped - crate::mpv::DEFAULT_SPEED).abs() > 0.001 {
            btn.add_css_class("speed-active");
        } else {
            btn.remove_css_class("speed-active");
        }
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

pub(super) fn refresh_loop_count_in_btns(a: &App) {
    if let Some(ref b) = a.loop_count_in_btn {
        if a.loop_count_in {
            b.add_css_class("loop-toggle-on");
        } else {
            b.remove_css_class("loop-toggle-on");
        }
    }
    if let Some(ref b) = a.loop_silent_count_in_btn {
        if a.loop_silent_count_in {
            b.add_css_class("loop-toggle-on");
        } else {
            b.remove_css_class("loop-toggle-on");
        }
        if a.loop_count_in {
            b.remove_css_class("dim");
        } else {
            b.add_css_class("dim");
        }
    }
}

pub(super) fn refresh_count_in_badge(a: &App) {
    let Some(ref lbl) = a.count_in_lbl else {
        return;
    };
    match a.play_metro.count_in_status() {
        Some(st) => {
            let txt = format!("{} / {}", st.beat, st.total_beats);
            if lbl.text().as_str() != txt {
                lbl.set_text(&txt);
            }
            if st.mode == metronome::LoopCountInMode::PreRoll {
                lbl.add_css_class("count-in-preroll");
            } else {
                lbl.remove_css_class("count-in-preroll");
            }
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

pub(super) fn stop_count_in_ui_timer(a: &mut App) {
    if let Some(tid) = a.count_in_timer.take() {
        tid.remove();
    }
}

pub(super) fn cancel_loop_count_in(a: &mut App) {
    let cancelled = a.play_metro.cancel_count_in();
    stop_count_in_ui_timer(a);
    if let Some(mode) = cancelled {
        if mode == metronome::LoopCountInMode::Silent {
            a.cur_playing = a.player.snapshot().playing;
        }
        refresh_count_in_badge(a);
    }
}

pub(super) fn ensure_count_in_ui_timer(app: &Rc<RefCell<App>>) {
    if app.borrow().count_in_timer.is_some() {
        return;
    }
    let app_c = app.clone();
    let tid = glib::timeout_add_local(std::time::Duration::from_millis(33), move || {
        let follow = {
            let mut a = app_c.borrow_mut();
            if a.play_metro.is_count_in_active() {
                refresh_count_in_badge(&a);
                return ControlFlow::Continue;
            }
            a.count_in_timer = None;
            let snap = a.player.snapshot();
            if snap.playing {
                snap_tab_clock(&mut a, Some(snap.pos));
            }
            let (_, follow) = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::CountInFinished {
                    pos_s: snap.pos,
                    playing: snap.playing,
                },
            );
            follow
        };
        let mut adjusted = follow;
        if adjusted.ensure_tab_anim && !app_c.borrow().tabs_open {
            adjusted.ensure_tab_anim = false;
        }
        run_playback_followups(&app_c, adjusted);
        ControlFlow::Break
    });
    app.borrow_mut().count_in_timer = Some(tid);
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
        if let Some(bounds) = fresh_bounds {
            a.loop_range = Some(bounds);
        }
        // Seed check_pos at loop start so short loops that reach lb on the
        // first poll tick after Count-In still wrap instead of latching past lb.
        a.last_loop_check_pos = Some(fresh_start_s);
        let grid = current_beat_grid(&a);
        let plan = metronome::plan_loop_count_in(&grid, fresh_start_s, a.loop_silent_count_in);
        let mode = plan.mode;
        a.player.clear_ab_loop(false);
        a.cur_playing = true;
        if mode == metronome::LoopCountInMode::PreRoll {
            a.cur_pos = plan.pre_roll_start_s;
            snap_tab_clock(&mut a, Some(plan.pre_roll_start_s));
        } else {
            a.cur_pos = plan.loop_start_s;
            snap_tab_clock(&mut a, Some(plan.loop_start_s));
            a.anim_active = false;
        }
        a.play_metro.start_loop_count_in(plan);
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

pub(super) fn toggle_loop_count_in(app: &Rc<RefCell<App>>) {
    let mut follow = {
        let mut a = app.borrow_mut();
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::ToggleCountIn);
        follow
    };
    if follow.ensure_tab_anim && !app.borrow().tabs_open {
        follow.ensure_tab_anim = false;
    }
    run_playback_followups(app, follow);
    schedule_prefs_save(app, true);
}

pub(super) fn toggle_loop_silent_count_in(app: &Rc<RefCell<App>>) {
    let _ = dispatch_playback(app, PlaybackIntent::ToggleSilentCountIn);
    schedule_prefs_save(app, true);
}

pub(super) fn refresh_loop_btn(a: &App) {
    let active = a.loop_enabled;
    if let Some(ref lb) = a.loop_btn {
        if active {
            lb.add_css_class("loop-on");
        } else {
            lb.remove_css_class("loop-on");
        }
        if a.dropdowns.is_pinned(ToolbarDropdown::Looper) {
            lb.add_css_class("loop-panel-on");
        } else {
            lb.remove_css_class("loop-panel-on");
        }
    }
    if let Some(ref li) = a.loop_icon {
        li.queue_draw();
    }
}

pub(super) fn sync_active_loop_to_player(a: &mut App, seek_to_start: bool) {
    if a.licks.in_lick_mode() {
        if let Some((la, lb)) = a.licks.ephemeral_loop
            && a.loop_enabled
        {
            a.loop_range = Some((la, lb));
            if seek_to_start {
                a.last_loop_check_pos = None;
                a.cur_pos = la;
            }
            a.player.set_ab_loop(la, lb, false, seek_to_start);
        } else {
            a.loop_range = None;
            a.last_loop_check_pos = None;
            a.player.clear_ab_loop(true);
        }
        a.player
            .set_speed(crate::playback_coordinator::effective_speed_in_mode(
                true,
                a.loop_enabled,
                a.loop_speed,
            ));
        update_loop_controls(a);
        refresh_loop_btn(a);
        refresh_tab_loop_widgets(a);
        refresh_player_widgets(a);
        return;
    }
    if !a.loop_enabled {
        a.loop_range = None;
        a.last_loop_check_pos = None;
        a.player.clear_ab_loop(false);
    } else if let Some(l) = selected_saved_loop(a).cloned() {
        ensure_song_tabs_loaded(a);
        let tab_grid = current_tab_beat_grid(a);
        let (la, lb) = metronome::resolve_saved_loop_bounds(&l, tab_grid.as_ref());
        a.loop_range = Some((la, lb));
        if seek_to_start {
            a.last_loop_check_pos = None;
            a.cur_pos = la;
            snap_tab_clock(a, Some(la));
        }
        if a.loop_count_in {
            // When Count-In is ON, loop wraps are driven by the Count-In scheduler
            // rather than silent mpv A-B wrap.
            a.player.clear_ab_loop(false);
            if seek_to_start {
                a.player.seek(la);
            }
        } else {
            a.player.set_ab_loop(la, lb, false, seek_to_start);
        }
    } else {
        a.loop_range = None;
        a.last_loop_check_pos = None;
        a.player.clear_ab_loop(true);
    }
    a.player
        .set_speed(crate::playback_coordinator::effective_speed_in_mode(
            false,
            a.loop_enabled,
            a.loop_speed,
        ));
    update_loop_controls(a);
    refresh_loop_btn(a);
    refresh_tab_loop_widgets(a);
    refresh_player_widgets(a);
}

pub(super) fn deselect_active_loop(app: &Rc<RefCell<App>>) {
    if app.borrow().licks.in_lick_mode() {
        lick_clear_loop(app);
        return;
    }
    let _ = dispatch_playback(app, PlaybackIntent::DeselectLoop);
    rebuild_loop_rows(app);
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
    let (added, start_ci_at) = {
        let mut a = app.borrow_mut();
        if a.licks.in_lick_mode() {
            let (plan, _) = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::SetLickEphemeralLoop {
                    start_s: raw_start,
                    end_s: raw_end,
                    seek,
                },
            );
            a.licks.ephemeral_loop_draft.mark_a = a.licks.ephemeral_loop.map(|(la, _)| la);
            (plan.rejected_reason.is_none(), None)
        } else {
            let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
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
            match a.catalog.add_song_loop(&slug, item) {
                Ok(saved) => {
                    if let Some(sm) = a.setup_session.song_mut() {
                        sm.loops = saved.clone();
                    }
                    let added_spec = saved.last().map(|l| LoopSpec {
                        id: l.id.clone(),
                        start_s: l.start_s,
                        end_s: l.end_s,
                    });
                    a.saved_loops = saved;
                    a.editing_loop_id = None;
                    a.editing_loop_entry = None;
                    if let Some(loop_spec) = added_spec {
                        let (_, follow) = dispatch_playback_borrowed(
                            &mut a,
                            PlaybackIntent::AddLoop { loop_spec, seek },
                        );
                        (true, follow.start_count_in_at)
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
    if let Some(la) = start_ci_at {
        start_loop_count_in(app, la);
    }
    if added {
        rebuild_loop_rows(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

pub(super) fn add_loop_at_playhead(app: &Rc<RefCell<App>>) {
    let span = {
        let mut a = app.borrow_mut();
        ensure_song_tabs_loaded(&mut a);
        let grid = current_beat_grid(&a);
        if grid.is_empty() {
            return;
        }
        let Some(s_step) = grid.snap_start(a.cur_pos) else {
            return;
        };
        let bar_len = s_step.beats_in_bar.max(1);
        let end_idx = (s_step.index + bar_len - 1).min(grid.steps.len() - 1);
        let e_step = &grid.steps[end_idx];
        (s_step.start_s, e_step.end_s)
    };
    add_loop_from_range(app, span.0, span.1, false, None);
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
        let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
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
        match a.catalog.update_song_loop(&slug, next) {
            Ok(saved) => {
                if let Some(sm) = a.setup_session.song_mut() {
                    sm.loops = saved.clone();
                }
                a.saved_loops = saved;
                let _ = dispatch_playback_borrowed(
                    &mut a,
                    PlaybackIntent::NudgeSelectedLoop {
                        is_start,
                        new_start_s,
                        new_end_s,
                    },
                );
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
            a.setup_session.song().map(|s| s.slug.clone()),
            a.saved_loops.iter().find(|l| l.id == loop_id).cloned(),
        ) {
            if item.label == trimmed {
                clear_edit = true;
                true
            } else {
                item.label = trimmed.to_string();
                match a.catalog.update_song_loop(&slug, item) {
                    Ok(saved) => {
                        clear_edit = true;
                        if let Some(sm) = a.setup_session.song_mut() {
                            sm.loops = saved.clone();
                        }
                        a.saved_loops = saved;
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
            a.editing_loop_entry = None;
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
        let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
            return;
        };
        match a.catalog.delete_song_loop(&slug, loop_id) {
            Ok(saved) => {
                if let Some(sm) = a.setup_session.song_mut() {
                    sm.loops = saved.clone();
                }
                a.saved_loops = saved;
                if a.editing_loop_id.as_deref() == Some(loop_id) {
                    a.editing_loop_id = None;
                    a.editing_loop_entry = None;
                }
                if a.selected_loop_id.as_deref() == Some(loop_id) {
                    cancel_loop_count_in(&mut a);
                    a.last_loop_check_pos = None;
                    a.selected_loop_id = None;
                    sync_active_loop_to_player(&mut a, false);
                } else {
                    sync_tab_loops(&a);
                    refresh_player_widgets(&a);
                }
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
    if let Some(ref tc) = a.tab_canvas {
        let tab_grid = if a
            .saved_loops
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
        {
            current_tab_beat_grid(a)
        } else {
            None
        };
        let loops: Vec<(f64, f64)> = a
            .saved_loops
            .iter()
            .map(|l| metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref()))
            .collect();
        let active_idx = a
            .selected_loop_id
            .as_deref()
            .and_then(|sid| a.saved_loops.iter().position(|l| l.id == sid));
        tc.set_loops(loops, active_idx, a.loop_enabled);
    }
}

pub(super) fn refresh_tab_loop_widgets(a: &App) {
    let (btn_lbl, active, clear_vis, pick_active, pending) = match a.tab_loop_pick {
        TabLoopPick::Idle => (
            "Pick Loop".to_string(),
            a.loop_range.is_some(),
            a.loop_range.is_some(),
            false,
            None,
        ),
        TabLoopPick::PickStart => ("Pick start beat…".to_string(), true, false, true, None),
        TabLoopPick::PickEnd {
            bar_num,
            beat,
            start_t,
            end_t,
        } => (
            format!("Bar {}.{} → pick end…", bar_num, beat),
            true,
            false,
            true,
            Some((start_t, end_t)),
        ),
    };
    if let Some(ref b) = a.tab_loop_btn {
        b.set_label(&btn_lbl);
        if active {
            b.add_css_class("tab-on");
        } else {
            b.remove_css_class("tab-on");
        }
    }
    if let Some(ref cb) = a.tab_loop_clear_btn {
        cb.set_visible(clear_vis);
    }
    sync_tab_loops(a);
    if let Some(ref tc) = a.tab_canvas {
        tc.set_bar_pick_mode(pick_active, pending);
    }
}

pub(super) fn cancel_tab_loop_pick(a: &mut App) {
    if a.tab_loop_pick != TabLoopPick::Idle {
        a.tab_loop_pick = TabLoopPick::Idle;
        refresh_tab_loop_widgets(a);
    }
}

pub(super) fn handle_tab_beat_pick(app: &Rc<RefCell<App>>, pick: BeatPick) {
    let range_to_apply = {
        let mut a = app.borrow_mut();
        match a.tab_loop_pick {
            TabLoopPick::Idle => None,
            TabLoopPick::PickStart => {
                a.tab_loop_pick = TabLoopPick::PickEnd {
                    bar_num: pick.bar_number,
                    beat: pick.beat,
                    start_t: pick.start_t,
                    end_t: pick.end_t,
                };
                refresh_tab_loop_widgets(&a);
                None
            }
            TabLoopPick::PickEnd {
                start_t: a_s,
                end_t: a_e,
                ..
            } => {
                a.tab_loop_pick = TabLoopPick::Idle;
                let (lo, hi) = (a_s.min(pick.start_t), a_e.max(pick.end_t));
                refresh_tab_loop_widgets(&a);
                Some((lo, hi))
            }
        }
    };
    if let Some((s, e)) = range_to_apply {
        add_loop_from_range(app, s, e, true, None);
    }
}

pub(super) fn ensure_tabs_for_saved_loops(a: &mut App) {
    if has_coord_saved_loops(&a.saved_loops) {
        ensure_song_tabs_loaded(a);
    }
}

pub(super) fn rebuild_loop_rows(app: &Rc<RefCell<App>>) {
    if app.borrow().licks.in_lick_mode() {
        let a = app.borrow();
        update_loop_controls(&a);
        return;
    }
    let (
        rows_box,
        scene_box,
        scene_row,
        loops,
        selected_id,
        loop_enabled,
        editing_id,
        markers,
        dur,
        tab_grid,
    ) = {
        let mut a = app.borrow_mut();
        let Some(rb) = a.loop_rows_box.clone() else {
            return;
        };
        ensure_tabs_for_saved_loops(&mut a);
        let d = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
        };
        let tg = if has_coord_saved_loops(&a.saved_loops) {
            current_tab_beat_grid(&a)
        } else {
            None
        };
        (
            rb,
            a.loop_scene_box.clone(),
            a.loop_scene_row.clone(),
            a.saved_loops.clone(),
            a.selected_loop_id.clone(),
            a.loop_enabled,
            a.editing_loop_id.clone(),
            a.setup_session.markers().to_vec(),
            d,
            tg,
        )
    };
    app.borrow_mut().editing_loop_entry = None;
    clear_box(&rows_box);
    if loops.is_empty() {
        let empty = Label::builder()
            .label("No saved loops yet")
            .xalign(0.5)
            .hexpand(true)
            .build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
    } else {
        for item in &loops {
            let is_active = loop_enabled && selected_id.as_deref() == Some(item.id.as_str());
            let is_editing = editing_id.as_deref() == Some(item.id.as_str());
            let rb = gtk4::Box::new(Orientation::Horizontal, 4);
            rb.add_css_class("loop-row-box");
            if is_active {
                rb.add_css_class("in-loop");
            }

            if is_editing {
                let ent = Entry::new();
                ent.add_css_class("loop-rename-entry");
                ent.set_hexpand(true);
                ent.set_text(&item.label);
                let id_a = item.id.clone();
                let app_a = app.clone();
                ent.connect_activate(move |e| {
                    if rename_saved_loop(&app_a, &id_a, &e.text()) {
                        let win = app_a.borrow().win.clone();
                        RootExt::set_focus(&win, None::<&Widget>);
                        notify_dropdown_focus_leave(&app_a, ToolbarDropdown::Looper);
                    }
                });
                let id_f = item.id.clone();
                connect_dropdown_entry_focus_leave(
                    &ent,
                    app,
                    ToolbarDropdown::Looper,
                    move |app_c, txt| {
                        let should_commit = {
                            let a = app_c.borrow();
                            a.dropdowns.is_open(ToolbarDropdown::Looper)
                                && a.editing_loop_id.as_deref() == Some(id_f.as_str())
                        };
                        if should_commit {
                            rename_saved_loop(app_c, &id_f, txt);
                        }
                    },
                );
                app.borrow_mut().editing_loop_entry = Some(ent.clone());
                rb.append(&ent);
                let ent_g = ent.clone();
                glib::idle_add_local_once(move || {
                    ent_g.grab_focus();
                    ent_g.select_region(0, -1);
                });
            } else {
                let sel_btn = Button::new();
                sel_btn.add_css_class("loop-select-btn");
                sel_btn.set_hexpand(true);
                sel_btn.set_focusable(false);
                sel_btn.set_focus_on_click(false);
                let inner = gtk4::Box::new(Orientation::Horizontal, 6);
                let name_lbl = Label::builder()
                    .label(&item.label)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                name_lbl.add_css_class("loop-name");
                let (res_s, res_e) = metronome::resolve_saved_loop_bounds(item, tab_grid.as_ref());
                let time_lbl = Label::builder()
                    .label(format!("{}–{}", fmt_time(res_s), fmt_time(res_e)))
                    .xalign(1.0)
                    .build();
                time_lbl.add_css_class("loop-time-meta");
                inner.append(&name_lbl);
                inner.append(&time_lbl);
                sel_btn.set_child(Some(&inner));
                let id_s = item.id.clone();
                let app_s = app.clone();
                sel_btn.connect_clicked(move |_| {
                    select_saved_loop(&app_s, &id_s);
                });
                rb.append(&sel_btn);

                let ren_btn = Button::with_label("✎");
                ren_btn.add_css_class("loop-rename-btn");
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

            let del_btn = Button::with_label("×");
            del_btn.add_css_class("edit-del");
            del_btn.set_focusable(false);
            del_btn.set_focus_on_click(false);
            let id_d = item.id.clone();
            let app_d = app.clone();
            del_btn.connect_clicked(move |_| {
                delete_saved_loop(&app_d, &id_d);
            });
            rb.append(&del_btn);
            rows_box.append(&rb);
        }
    }

    if let (Some(sb), Some(sr)) = (scene_box, scene_row) {
        clear_box(&sr);
        let has_scenes = !markers.is_empty();
        sb.set_visible(has_scenes);
        if has_scenes {
            for (idx, m) in markers.iter().enumerate() {
                let st_t = if idx == 0 { 0.0 } else { m.time };
                let en_t = markers.get(idx + 1).map(|nm| nm.time).unwrap_or(dur);
                let chip = Button::new();
                chip.add_css_class("loop-scene-chip");
                chip.set_focusable(false);
                chip.set_focus_on_click(false);
                let cbox = gtk4::Box::new(Orientation::Horizontal, 4);
                let dot = Label::builder()
                    .label(m.scene.to_string())
                    .xalign(0.5)
                    .build();
                dot.add_css_class("loop-scene-dot");
                dot.add_css_class(&format!("sc-on-{}", m.scene));
                let t_lbl = Label::builder().label(fmt_time(st_t)).build();
                cbox.append(&dot);
                cbox.append(&t_lbl);
                chip.set_child(Some(&cbox));
                let app_sc = app.clone();
                let sc_label = m.label.clone();
                chip.connect_clicked(move |_| {
                    add_loop_from_range(&app_sc, st_t, en_t, true, Some(sc_label.clone()));
                });
                sr.append(&chip);
            }
        }
    }
}

pub(super) fn build_looper_drawer(app: &Rc<RefCell<App>>, loop_btn: &Button) {
    // Floating Looper dropdown (anchored below loop_btn via card_overlay)
    let loop_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    loop_drawer.add_css_class("loop-drawer");
    loop_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Looper, loop_btn, &loop_drawer);

    let lh_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let l_hdr = Label::builder()
        .label("LOOPER")
        .xalign(0.0)
        .hexpand(true)
        .build();
    l_hdr.add_css_class("loop-hdr");
    lh_row.append(&l_hdr);

    let loop_power_btn = Button::new();
    loop_power_btn.add_css_class("loop-power-btn");
    loop_power_btn.set_focusable(false);
    loop_power_btn.set_focus_on_click(false);
    let loop_power_icon = DrawingArea::new();
    loop_power_icon.set_content_width(16);
    loop_power_icon.set_content_height(16);
    loop_power_icon.set_halign(Align::Center);
    loop_power_icon.set_valign(Align::Center);
    let app_lpi = app.clone();
    loop_power_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_power_icon(cr, w as f64, h as f64, app_lpi.borrow().loop_enabled);
    });
    loop_power_btn.set_child(Some(&loop_power_icon));
    let app_lpc = app.clone();
    loop_power_btn.connect_clicked(move |_| {
        let next = !app_lpc.borrow().loop_enabled;
        set_looper_enabled(&app_lpc, next);
    });
    lh_row.append(&loop_power_btn);
    loop_drawer.append(&lh_row);

    let loop_ci_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let loop_count_in_btn = Button::with_label("Count-In");
    loop_count_in_btn.add_css_class("loop-toggle-btn");
    loop_count_in_btn.set_hexpand(true);
    loop_count_in_btn.set_focusable(false);
    loop_count_in_btn.set_focus_on_click(false);
    let app_lci = app.clone();
    loop_count_in_btn.connect_clicked(move |_| {
        toggle_loop_count_in(&app_lci);
    });
    let loop_silent_count_in_btn = Button::with_label("Silent Count-In");
    loop_silent_count_in_btn.add_css_class("loop-toggle-btn");
    loop_silent_count_in_btn.set_hexpand(true);
    loop_silent_count_in_btn.set_focusable(false);
    loop_silent_count_in_btn.set_focus_on_click(false);
    let app_lsci = app.clone();
    loop_silent_count_in_btn.connect_clicked(move |_| {
        toggle_loop_silent_count_in(&app_lsci);
    });
    loop_ci_row.append(&loop_count_in_btn);
    loop_ci_row.append(&loop_silent_count_in_btn);
    loop_drawer.append(&loop_ci_row);

    let loop_speed_row = gtk4::Box::new(Orientation::Horizontal, 4);
    loop_speed_row.add_css_class("loop-speed-row");
    loop_speed_row.set_valign(Align::Center);
    let sp_minus = Button::with_label("−");
    sp_minus.add_css_class("loop-nudge");
    sp_minus.set_focusable(false);
    sp_minus.set_focus_on_click(false);
    let app_spm = app.clone();
    sp_minus.connect_clicked(move |_| {
        let next = app_spm.borrow().loop_speed - LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed_with_source(&app_spm, next, SpeedChangeSource::StepButton);
    });
    let loop_speed_scale = Scale::with_range(
        Orientation::Horizontal,
        crate::mpv::MIN_SPEED * 100.0,
        crate::mpv::MAX_SPEED * 100.0,
        LOOP_SPEED_STEP_PCT,
    );
    loop_speed_scale.add_css_class("vol-scale");
    loop_speed_scale.set_hexpand(true);
    loop_speed_scale.set_valign(Align::Center);
    loop_speed_scale.set_draw_value(false);
    loop_speed_scale.set_focusable(false);
    loop_speed_scale.set_value(app.borrow().loop_speed * 100.0);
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
        let (plan, _) = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::SetLoopSpeed {
                speed: snapped,
                source: SpeedChangeSource::Slider,
            },
        );
        if plan.speed_locked {
            refresh_loop_speed_widgets(&a);
        }
    });
    let sp_plus = Button::with_label("+");
    sp_plus.add_css_class("loop-nudge");
    sp_plus.set_focusable(false);
    sp_plus.set_focus_on_click(false);
    let app_spp = app.clone();
    sp_plus.connect_clicked(move |_| {
        let next = app_spp.borrow().loop_speed + LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed_with_source(&app_spp, next, SpeedChangeSource::StepButton);
    });
    let loop_speed_reset_btn = Button::with_label("100%");
    loop_speed_reset_btn.add_css_class("loop-speed-val");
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
    loop_drawer.append(&loop_speed_row);

    let ab_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    let col_a = gtk4::Box::new(Orientation::Vertical, 2);
    col_a.set_hexpand(true);
    let la_lbl = Label::builder().label("START").xalign(0.5).build();
    la_lbl.add_css_class("loop-ab-lbl");
    col_a.append(&la_lbl);
    let ra_box = gtk4::Box::new(Orientation::Horizontal, 3);
    let am = Button::with_label("−");
    am.add_css_class("loop-nudge");
    am.set_focusable(false);
    am.set_focus_on_click(false);
    let loop_start_lbl = Label::builder()
        .label("0:00.00")
        .xalign(0.5)
        .hexpand(true)
        .build();
    loop_start_lbl.add_css_class("loop-time-val");
    let ap = Button::with_label("+");
    ap.add_css_class("loop-nudge");
    ap.set_focusable(false);
    ap.set_focus_on_click(false);
    ra_box.append(&am);
    ra_box.append(&loop_start_lbl);
    ra_box.append(&ap);
    col_a.append(&ra_box);

    let dash = Label::builder().label("–").valign(Align::End).build();
    dash.add_css_class("loop-dash");
    dash.set_margin_bottom(4);

    let col_b = gtk4::Box::new(Orientation::Vertical, 2);
    col_b.set_hexpand(true);
    let lb_lbl = Label::builder().label("END").xalign(0.5).build();
    lb_lbl.add_css_class("loop-ab-lbl");
    col_b.append(&lb_lbl);
    let rb_box = gtk4::Box::new(Orientation::Horizontal, 3);
    let bm = Button::with_label("−");
    bm.add_css_class("loop-nudge");
    bm.set_focusable(false);
    bm.set_focus_on_click(false);
    let loop_end_lbl = Label::builder()
        .label("0:00.00")
        .xalign(0.5)
        .hexpand(true)
        .build();
    loop_end_lbl.add_css_class("loop-time-val");
    let bp = Button::with_label("+");
    bp.add_css_class("loop-nudge");
    bp.set_focusable(false);
    bp.set_focus_on_click(false);
    rb_box.append(&bm);
    rb_box.append(&loop_end_lbl);
    rb_box.append(&bp);
    col_b.append(&rb_box);

    ab_bar.append(&col_a);
    ab_bar.append(&dash);
    ab_bar.append(&col_b);
    loop_drawer.append(&ab_bar);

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
                a.dropdowns.is_open(ToolbarDropdown::Looper)
                    && (a.selected_loop_id.is_some()
                        || (a.licks.in_lick_mode() && a.licks.ephemeral_loop.is_some()))
            },
        );
    }

    // Lick Mode ephemeral session-only A-B loop controls (shown instead of Song Loops in Lick Mode)
    let looper_lick_ab_row = gtk4::Box::new(Orientation::Horizontal, 4);
    looper_lick_ab_row.set_homogeneous(true);
    looper_lick_ab_row.set_visible(false);
    let (looper_set_a_btn, looper_set_b_btn, looper_clear_ab_btn) = build_lick_ab_buttons(app);
    looper_lick_ab_row.append(&looper_set_a_btn);
    looper_lick_ab_row.append(&looper_set_b_btn);
    looper_lick_ab_row.append(&looper_clear_ab_btn);
    loop_drawer.append(&looper_lick_ab_row);

    let looper_lick_hint_lbl = Label::builder()
        .label("Full-Lick repeat (session-only A–B)")
        .xalign(0.5)
        .wrap(true)
        .build();
    looper_lick_hint_lbl.add_css_class("edit-empty");
    looper_lick_hint_lbl.set_visible(false);
    loop_drawer.append(&looper_lick_hint_lbl);

    let loop_scroll = ScrolledWindow::new();
    loop_scroll.add_css_class("edit-scroll");
    loop_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    loop_scroll.set_overlay_scrolling(true);
    loop_scroll.set_kinetic_scrolling(false);
    loop_scroll.set_propagate_natural_height(true);
    if let Some((_, max_h)) = ToolbarDropdown::Looper.spec().scroll_bounds {
        loop_scroll.set_max_content_height(max_h);
    }
    loop_scroll.set_focusable(false);
    let loop_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    loop_rows_box.set_margin_end(8);
    loop_scroll.set_child(Some(&loop_rows_box));
    loop_drawer.append(&loop_scroll);

    let loop_add_btn = Button::with_label("+");
    loop_add_btn.add_css_class("edit-add");
    loop_add_btn.set_focusable(false);
    loop_add_btn.set_focus_on_click(false);
    let app_la = app.clone();
    loop_add_btn.connect_clicked(move |_| {
        add_loop_at_playhead(&app_la);
    });
    loop_drawer.append(&loop_add_btn);

    let loop_scene_box = gtk4::Box::new(Orientation::Vertical, 3);
    loop_scene_box.set_visible(false);
    let ls_hdr = Label::builder().label("ADD FROM SCENE").xalign(0.0).build();
    ls_hdr.add_css_class("loop-scene-hdr");
    loop_scene_box.append(&ls_hdr);
    let ls_scroll = ScrolledWindow::new();
    ls_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
    ls_scroll.set_overlay_scrolling(true);
    ls_scroll.set_kinetic_scrolling(false);
    ls_scroll.set_focusable(false);
    let loop_scene_row = gtk4::Box::new(Orientation::Horizontal, 4);
    ls_scroll.set_child(Some(&loop_scene_row));
    loop_scene_box.append(&ls_scroll);
    loop_drawer.append(&loop_scene_box);

    let mut a = app.borrow_mut();
    a.loop_drawer = Some(loop_drawer);
    a.loop_scroll = Some(loop_scroll);
    a.loop_rows_box = Some(loop_rows_box);
    a.loop_power_btn = Some(loop_power_btn);
    a.loop_power_icon = Some(loop_power_icon);
    a.loop_ci_row = Some(loop_ci_row);
    a.loop_count_in_btn = Some(loop_count_in_btn);
    a.loop_silent_count_in_btn = Some(loop_silent_count_in_btn);
    a.loop_speed_row = Some(loop_speed_row);
    a.loop_speed_scale = Some(loop_speed_scale);
    a.loop_speed_reset_btn = Some(loop_speed_reset_btn);
    refresh_loop_count_in_btns(&a);
    refresh_loop_speed_widgets(&a);
    a.loop_start_lbl = Some(loop_start_lbl);
    a.loop_end_lbl = Some(loop_end_lbl);
    a.loop_start_minus_btn = Some(am);
    a.loop_start_plus_btn = Some(ap);
    a.loop_end_minus_btn = Some(bm);
    a.loop_end_plus_btn = Some(bp);
    a.loop_add_btn = Some(loop_add_btn);
    a.loop_scene_box = Some(loop_scene_box);
    a.loop_scene_row = Some(loop_scene_row);
    a.licks.looper_ab_row = Some(looper_lick_ab_row);
    a.licks.looper_set_a_btn = Some(looper_set_a_btn);
    a.licks.looper_set_b_btn = Some(looper_set_b_btn);
    a.licks.looper_clear_ab_btn = Some(looper_clear_ab_btn);
    a.licks.looper_hint_lbl = Some(looper_lick_hint_lbl);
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
}
