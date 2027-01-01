use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecLayoutMode {
    Wide,
    Compact,
}

pub(super) fn rec_layout_mode(compact: bool) -> RecLayoutMode {
    if compact {
        RecLayoutMode::Compact
    } else {
        RecLayoutMode::Wide
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecMeterZone {
    Normal,
    Warn,
    Hot,
}

pub(super) fn rec_meter_level(peak_dbfs: f64) -> (f64, RecMeterZone) {
    let frac = ((peak_dbfs + 60.0) / 60.0).clamp(0.0, 1.0);
    let zone = if peak_dbfs >= -1.0 {
        RecMeterZone::Hot
    } else if peak_dbfs >= -9.0 {
        RecMeterZone::Warn
    } else {
        RecMeterZone::Normal
    };
    (frac, zone)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecScenePickerTarget {
    pub(super) target_loop_idx: usize,
    pub(super) scene: i32,
    pub(super) badge: String,
    pub(super) name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecScenePickerState {
    pub(super) active_idx: usize,
    pub(super) current_scene: i32,
    pub(super) current_badge: String,
    pub(super) is_grouped: bool,
    pub(super) targets: Vec<RecScenePickerTarget>,
}

pub(super) fn rec_scene_picker_state(
    loops: &[RecordingLoop],
    selected_idx: usize,
) -> Option<RecScenePickerState> {
    let cur = loops.get(selected_idx)?;
    let badges = rec_store::loop_badges(loops);
    let is_grouped = rec_store::loop_is_grouped(loops, selected_idx);
    let mut seen_scenes = std::collections::BTreeSet::new();
    let mut targets = Vec::new();
    for (idx, lp) in loops.iter().enumerate() {
        if idx == selected_idx || lp.target_scene == cur.target_scene {
            continue;
        }
        if seen_scenes.insert(lp.target_scene) {
            targets.push(RecScenePickerTarget {
                target_loop_idx: idx,
                scene: lp.target_scene,
                badge: badges[idx].clone(),
                name: lp.name.clone(),
            });
        }
    }
    Some(RecScenePickerState {
        active_idx: selected_idx,
        current_scene: cur.target_scene,
        current_badge: badges[selected_idx].clone(),
        is_grouped,
        targets,
    })
}

fn reparent_to(widget: &impl IsA<Widget>, target: &gtk4::Box) {
    let w = widget.as_ref();
    if let Some(parent) = w.parent()
        && let Some(pbox) = parent.downcast_ref::<gtk4::Box>()
    {
        if pbox == target {
            return;
        }
        pbox.remove(w);
    }
    target.append(w);
}

thread_local! {
    static REBUILD_TAKES_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static REBUILD_PILLS_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static REFRESH_TABS_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SYNC_ENTRIES_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

fn run_guarded(active: &'static std::thread::LocalKey<Cell<bool>>, f: impl FnOnce()) {
    if active.with(Cell::get) {
        return;
    }
    struct ResetActive(&'static std::thread::LocalKey<Cell<bool>>);
    impl Drop for ResetActive {
        fn drop(&mut self) {
            self.0.with(|a| a.set(false));
        }
    }
    active.with(|a| a.set(true));
    let _reset = ResetActive(active);
    f();
}

fn apply_rec_layout(
    is_compact: bool,
    b1: Option<(&gtk4::Box, &gtk4::Box, &gtk4::Box, &Button)>,
    b3: Option<(&gtk4::Box, &gtk4::Box, &gtk4::Box, &gtk4::Box, &gtk4::Box)>,
) {
    if let Some((r1, r2, win_box, tabs_btn)) = b1 {
        if is_compact {
            reparent_to(win_box, r2);
            reparent_to(tabs_btn, r1);
            r2.set_visible(true);
        } else {
            r2.set_visible(false);
            reparent_to(win_box, r1);
            reparent_to(tabs_btn, r1);
            r1.reorder_child_after(tabs_btn, Some(win_box));
        }
    }
    if let Some((r1, r2, status_row, bpm_reset, di_box)) = b3 {
        if is_compact {
            reparent_to(bpm_reset, r2);
            reparent_to(di_box, r2);
            r2.set_visible(true);
        } else {
            r2.set_visible(false);
            reparent_to(bpm_reset, r1);
            reparent_to(di_box, status_row);
        }
    }
}

pub(super) fn refresh_rec_layout_app() {
    let Some(views) = shell::try_ui_shell() else {
        return;
    };
    let is_compact = matches!(
        rec_layout_mode(views.header.compact_mode.get()),
        RecLayoutMode::Compact
    );
    if views.recording_compact_applied.get() == Some(is_compact) {
        return;
    }
    let r = &views.recording;
    apply_rec_layout(
        is_compact,
        Some((
            &r.band1_row1,
            &r.band1_row2,
            &r.band1_window_box,
            &r.tabs_toggle_btn,
        )),
        Some((
            &r.band3_row1,
            &r.band3_row2,
            &r.band3_status_row,
            &r.band3_bpm_reset_box,
            &r.band3_di_box,
        )),
    );
    views.recording_compact_applied.set(Some(is_compact));
}

pub(super) fn refresh_rec_layout(_a: &App) {
    let Some(views) = shell::try_ui_shell() else {
        return;
    };
    let is_compact = matches!(
        rec_layout_mode(views.header.compact_mode.get()),
        RecLayoutMode::Compact
    );
    if views.recording_compact_applied.get() == Some(is_compact) {
        return;
    }
    let r = &views.recording;
    apply_rec_layout(
        is_compact,
        Some((
            &r.band1_row1,
            &r.band1_row2,
            &r.band1_window_box,
            &r.tabs_toggle_btn,
        )),
        Some((
            &r.band3_row1,
            &r.band3_row2,
            &r.band3_status_row,
            &r.band3_bpm_reset_box,
            &r.band3_di_box,
        )),
    );
    views.recording_compact_applied.set(Some(is_compact));
}

pub(super) fn set_rec_status_app(msg: impl Into<String>) {
    let s = msg.into();
    if let Some(views) = shell::try_ui_shell() {
        views.recording.status_lbl.set_text(&s);
    }
}

pub(super) fn set_rec_status(_a: &mut App, msg: impl Into<String>) {
    let s = msg.into();
    if let Some(views) = shell::try_ui_shell() {
        views.recording.status_lbl.set_text(&s);
    }
}

pub(super) fn refresh_rec_btn_app(app: &Rc<RefCell<App>>) {
    let (is_live, is_open) = {
        let a = app.borrow();
        (a.rec_running(), a.rec_open())
    };
    if let Some(views) = shell::try_ui_shell() {
        let b = &views.transport.rec_btn;
        kit::set_state(b, kit::UiState::RecLive, is_live);
        kit::set_state(b, kit::UiState::Active, !is_live && is_open);
        views.transport.rec_icon.queue_draw();
    }
}

pub(super) fn refresh_rec_controls_app(app: &Rc<RefCell<App>>) {
    let (snap, plain_di_active) = {
        let a = app.borrow();
        super::instrument_detection::sync_detector_session_busy(&a);
        (a.rec_controller().snapshot(), a.rec_dry_monitor)
    };
    let is_live = snap.is_capturing;
    let is_backing_prev = snap.playing_preview_id.as_deref() == Some("__backing__");
    let has_session = snap.slug.is_some();
    let has_slot = snap.selected_loop.is_some();
    let has_layout = snap.layout.is_some();

    if let Some(views) = shell::try_ui_shell() {
        let w = &views.recording;
        w.record_btn.set_sensitive(has_slot && has_layout);
        kit::set_class(&w.record_btn, kit::UiClass::BtnDanger, is_live);
        kit::set_state(&w.record_btn, kit::UiState::Confirming, is_live);
        kit::set_class(&w.record_btn, kit::UiClass::BtnPrimary, !is_live);
        w.record_lbl
            .set_text(if is_live { "Stop" } else { "Record Loop" });
        w.record_icon.set_icon(if is_live {
            icons::UiIcon::Play { playing: true }
        } else {
            icons::UiIcon::RecSession
        });
        w.record_icon.set_active(true);

        w.backing_btn
            .set_sensitive(!is_live && has_slot && has_layout);
        kit::set_state(&w.backing_btn, kit::UiState::Active, is_backing_prev);
        w.backing_lbl
            .set_text(if is_backing_prev { "Stop" } else { "Backing" });
        w.backing_icon.set_icon(icons::UiIcon::Play {
            playing: is_backing_prev,
        });
        w.backing_icon.set_active(is_backing_prev);

        w.countin_switch.row.set_sensitive(has_session);
        w.plain_di_switch.row.set_sensitive(!is_live);
        if w.plain_di_switch.is_active() != plain_di_active {
            w.plain_di_switch.set_active(plain_di_active);
        }
        w.bpm_spin.set_sensitive(!is_live && has_slot);
        w.reset_btn.set_sensitive(!is_live && has_slot);
        w.start_entry.set_sensitive(!is_live && has_slot);
        w.end_entry.set_sensitive(!is_live && has_slot);
        for nb in &w.nudge_btns {
            nb.set_sensitive(!is_live && has_slot);
        }
        w.scene_picker_btn.set_sensitive(!is_live && has_slot);
        let sc = snap
            .selected_loop
            .as_ref()
            .map(|lp| lp.target_scene)
            .unwrap_or(1);
        w.scene_picker_lbl.set_text(&format!("S{sc}"));
        w.scene_picker_dot.queue_draw();
        w.waveform
            .set_flags(snap.riff_click_enabled, snap.count_in_enabled, is_live);
        views.header.songs_btn.set_sensitive(!is_live);
        w.status_lbl.set_text(&snap.status_text);
    }
    refresh_recall_btn(&app.borrow());
    refresh_rec_btn_app(app);
}

pub(super) fn update_rec_meter_app(peak_dbfs: f64) {
    let (frac, _zone) = rec_meter_level(peak_dbfs);
    if let Some(views) = shell::try_ui_shell() {
        *views.recording.meter_state.borrow_mut() = (frac, peak_dbfs);
        views.recording.meter_da.queue_draw();
    }
}

pub(super) fn rec_hotkey_to_slot_idx(key: Key, slot_count: usize) -> Option<usize> {
    let cap = slot_count.min(song_catalog::MAX_SCENES as usize) as i32;
    hotkey_to_scene(key, cap).map(|n| (n - 1) as usize)
}

pub(super) fn rec_seed_max_scenes(
    has_active_preset_set: bool,
    preset_uuid: &str,
    active_capacity: i32,
) -> Option<i32> {
    if has_active_preset_set || !preset_uuid.is_empty() {
        Some(active_capacity)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecPillMeta {
    label: String,
    tooltip: String,
    is_empty: bool,
    is_done: bool,
    group_scene: Option<u8>,
}

pub(super) fn build_rec_pill_meta(
    loops: &[RecordingLoop],
    idx: usize,
    has_any_take: bool,
    has_main: bool,
    badge: &str,
) -> RecPillMeta {
    let lp = &loops[idx];
    let is_grouped = rec_store::loop_is_grouped(loops, idx);
    let label = badge.to_string();
    let mut tooltip = if is_grouped {
        format!(
            "Scene {} ({}, loop {}) — {} ({:.1}s loop · {:.0} BPM)",
            lp.target_scene,
            badge,
            lp.num,
            lp.name,
            lp.riff_duration_s(),
            lp.bpm
        )
    } else {
        format!(
            "Scene {} — {} ({:.1}s loop · {:.0} BPM)",
            lp.target_scene,
            lp.name,
            lp.riff_duration_s(),
            lp.bpm
        )
    };
    if !has_any_take {
        tooltip.push_str(" · Empty (skipped)");
    }
    if is_grouped {
        tooltip.push_str(" · Drag out to ungroup");
    } else {
        tooltip.push_str(" · Drag onto another pill to group");
    }
    let group_scene = if is_grouped {
        Some(lp.target_scene.clamp(1, song_catalog::MAX_SCENES) as u8)
    } else {
        None
    };
    RecPillMeta {
        label,
        tooltip,
        is_empty: !has_any_take,
        is_done: has_main,
        group_scene,
    }
}

fn set_reset_btn_label(_a: &App, secs: f64) {
    if let Some(views) = shell::try_ui_shell() {
        views
            .recording
            .reset_lbl
            .set_text(&format!("Start {secs:.2}s"));
    }
}

fn apply_snapshot_waveform_app(
    app: &Rc<RefCell<App>>,
    snap: &crate::rec_controller::RecordingSnapshot,
) {
    if let Some(layout) = snap.layout.as_ref() {
        app.borrow_mut().rec_play_total_s = layout.total_s;
    }
    let Some(views) = shell::try_ui_shell() else {
        return;
    };
    let wf = &views.recording.waveform;
    if let (Some(layout), Some(peaks)) = (snap.layout.as_ref(), snap.padded_peaks.as_ref()) {
        wf.set_scene(
            snap.selected_loop
                .as_ref()
                .map(|lp| lp.target_scene)
                .unwrap_or(1),
        );
        wf.set_flags(
            snap.riff_click_enabled,
            snap.count_in_enabled,
            snap.is_capturing,
        );
        wf.set_waveform(
            (**peaks).clone(),
            layout.total_s,
            layout.entry_s,
            layout.prefix_s,
            layout.countin_times.clone(),
            layout.riff_beat_times.clone(),
        );
    }
    if let Some(lp) = snap.selected_loop.as_ref() {
        views
            .recording
            .reset_lbl
            .set_text(&format!("Start {:.2}s", lp.recording_start_s));
    }
}

pub(super) fn set_rec_scene_picker_open(app: &Rc<RefCell<App>>, open: bool) {
    let (plan_opt, list_opt, snap, ctx) = {
        let mut a = app.borrow_mut();
        if open && a.rec_running() {
            return;
        }
        let snap = a.rec_controller().snapshot();
        if open && snap.selected_loop.is_none() {
            return;
        }
        let plan = if open {
            let ctx = dropdown_context(&a);
            a.core
                .dropdowns
                .open_overlay(OverlayId::RecScenePicker, ctx)
        } else {
            a.core.dropdowns.close_overlay(OverlayId::RecScenePicker)
        };
        (
            Some(plan),
            shell::try_ui_shell().map(|v| v.recording.scene_picker_list.clone()),
            snap,
            a.kit_ctx(),
        )
    };
    if let Some(plan) = plan_opt {
        execute_dropdown_plan(app, plan);
    }
    if open
        && let Some(ref list) = list_opt
        && let Some(state) = rec_scene_picker_state(&snap.loops, snap.selected_loop_idx)
    {
        clear_box(list);
        let hdr = kit::section_header(&format!(
            "SCENE {} ({})",
            state.current_scene, state.current_badge
        ));
        list.append(&hdr);
        if state.is_grouped {
            let ug_btn = kit::action_btn(
                "Ungroup",
                Some(icons::UiIcon::Close),
                kit::ButtonVariant::CardRow,
                Some(kit::HelpSpec {
                    title: "Ungroup Recording Loop",
                    shortcut: None,
                    body: Some("Assigns this loop back to its own Scene."),
                }),
                &ctx,
            );
            ug_btn.set_hexpand(true);
            let app_u = app.clone();
            let active_idx = state.active_idx;
            ug_btn.connect_clicked(move |_| {
                set_rec_scene_picker_open(&app_u, false);
                ungroup_rec_slot(&app_u, active_idx);
            });
            list.append(&ug_btn);
        }
        for target in state.targets {
            let row_btn = Button::new();
            kit::add_class(&row_btn, kit::UiClass::BtnCardRow);
            row_btn.set_hexpand(true);
            row_btn.set_focusable(false);
            row_btn.set_focus_on_click(false);
            let inner = gtk4::Box::new(Orientation::Horizontal, 6);
            let dot = DrawingArea::new();
            dot.set_content_width(14);
            dot.set_content_height(14);
            dot.set_valign(Align::Center);
            let sc = target.scene.clamp(1, song_catalog::MAX_SCENES);
            let app_d = app.clone();
            dot.set_draw_func(move |_da, cr, w, h| {
                let pal = shell::try_ui_shell()
                    .map(|s| s.theme_registry.palette())
                    .unwrap_or_else(|| crate::theme::resolve_palette(app_d.borrow().theme_mode).0);
                let idx = (sc as usize)
                    .saturating_sub(1)
                    .min(pal.scenes.len().saturating_sub(1));
                icons::draw_rec_scene_dot(
                    cr,
                    w as f64,
                    h as f64,
                    pal.scenes[idx],
                    pal.on_scenes[idx],
                    icons::RecSceneDotState::HasTake,
                );
            });
            ctx.registry.register_area(&dot);
            let sc_lbl = Label::new(Some(&format!("Scene {} ({})", target.scene, target.badge)));
            kit::add_class(&sc_lbl, kit::UiClass::TextBody);
            sc_lbl.set_xalign(0.0);
            let name_lbl = Label::new(Some(&target.name));
            kit::add_class(&name_lbl, kit::UiClass::TextMono);
            kit::add_class(&name_lbl, kit::UiClass::TextMuted);
            name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            name_lbl.set_hexpand(true);
            name_lbl.set_xalign(1.0);
            inner.append(&dot);
            inner.append(&sc_lbl);
            inner.append(&name_lbl);
            row_btn.set_child(Some(&inner));
            let app_g = app.clone();
            let active_idx = state.active_idx;
            let dst_idx = target.target_loop_idx;
            row_btn.connect_clicked(move |_| {
                set_rec_scene_picker_open(&app_g, false);
                group_rec_slots(&app_g, active_idx, dst_idx);
            });
            list.append(&row_btn);
        }
    }
}

pub(super) fn group_rec_slots(app: &Rc<RefCell<App>>, dragged_idx: usize, target_idx: usize) {
    let (changed, tl_opt, wf_scene, send_sc, refresh_scenes) = {
        let mut a = app.borrow_mut();
        if a.rec_running() {
            return;
        }
        let changed = a
            .rec_controller()
            .group_loops(dragged_idx, target_idx)
            .unwrap_or(false);
        if !changed {
            (false, None, None, None, false)
        } else {
            let tl_opt = shell::try_ui_shell().map(|v| v.transport.timeline.clone());
            let snap = a.rec_controller().snapshot();
            let wf_scene = shell::try_ui_shell()
                .map(|v| v.recording.waveform.clone())
                .zip(snap.selected_loop.as_ref().map(|lp| lp.target_scene));
            let (send_sc, refresh_scenes) = if snap.selected_loop_idx == dragged_idx
                && a.core.setup_session.auto_switch()
                && !a.core.setup_session.is_rec_dry_monitor_active()
                && !matches!(a.core.setup_session.active_setup(), ActiveSetup::NoPreset)
            {
                if let Some(lp) = snap.loops.get(dragged_idx) {
                    let target_sc = lp.target_scene;
                    let plan = a.core.setup_session.select_scene_manual(target_sc);
                    (Some((target_sc, plan.midi_switch)), true)
                } else {
                    (None, false)
                }
            } else {
                (None, false)
            };
            (true, tl_opt, wf_scene, send_sc, refresh_scenes)
        }
    };
    if !changed {
        refresh_rec_controls_app(app);
        return;
    }
    if let Some(tl) = tl_opt {
        tl.queue_draw();
    }
    if let Some((wf, sc)) = wf_scene {
        wf.set_scene(sc);
    }
    if refresh_scenes {
        refresh_scene_btns(&app.borrow());
    }
    if let Some((sc, target_opt)) = send_sc {
        dispatch_scene_midi(sc, target_opt);
    }
    rebuild_rec_slot_pills(app);
    refresh_rec_controls_app(app);
}

pub(super) fn ungroup_rec_slot(app: &Rc<RefCell<App>>, dragged_idx: usize) {
    let (changed, tl_opt, wf_scene, send_sc, refresh_scenes) = {
        let mut a = app.borrow_mut();
        if a.rec_running() {
            return;
        }
        let max_sc = a.active_scene_capacity();
        let changed = a
            .rec_controller()
            .ungroup_loop(dragged_idx, max_sc)
            .unwrap_or(false);
        if !changed {
            (false, None, None, None, false)
        } else {
            let tl_opt = shell::try_ui_shell().map(|v| v.transport.timeline.clone());
            let snap = a.rec_controller().snapshot();
            let wf_scene = shell::try_ui_shell()
                .map(|v| v.recording.waveform.clone())
                .zip(snap.selected_loop.as_ref().map(|lp| lp.target_scene));
            let (send_sc, refresh_scenes) = if snap.selected_loop_idx == dragged_idx
                && a.core.setup_session.auto_switch()
                && !a.core.setup_session.is_rec_dry_monitor_active()
                && !matches!(a.core.setup_session.active_setup(), ActiveSetup::NoPreset)
            {
                if let Some(lp) = snap.loops.get(dragged_idx) {
                    let target_sc = lp.target_scene;
                    let plan = a.core.setup_session.select_scene_manual(target_sc);
                    (Some((target_sc, plan.midi_switch)), true)
                } else {
                    (None, false)
                }
            } else {
                (None, false)
            };
            (true, tl_opt, wf_scene, send_sc, refresh_scenes)
        }
    };
    if !changed {
        refresh_rec_controls_app(app);
        return;
    }
    if let Some(tl) = tl_opt {
        tl.queue_draw();
    }
    if let Some((wf, sc)) = wf_scene {
        wf.set_scene(sc);
    }
    if refresh_scenes {
        refresh_scene_btns(&app.borrow());
    }
    if let Some((sc, target_opt)) = send_sc {
        dispatch_scene_midi(sc, target_opt);
    }
    rebuild_rec_slot_pills(app);
    refresh_rec_controls_app(app);
}

pub(super) fn rebuild_rec_slot_pills(app: &Rc<RefCell<App>>) {
    run_guarded(&REBUILD_PILLS_ACTIVE, || {
        rebuild_rec_slot_pills_inner(app);
    });
}

fn rebuild_rec_slot_pills_inner(app: &Rc<RefCell<App>>) {
    let (box_opt, drop_zone_opt, snap, can_add, ctx) = {
        let a = app.borrow();
        let snap = a.rec_controller().snapshot();
        let can_add = snap.slug.is_some()
            && snap.loops.len() < (song_catalog::MAX_SCENES as usize)
            && a.core.setup_session.song().is_some();
        (
            shell::try_ui_shell().map(|v| v.recording.slot_pills_box.clone()),
            shell::try_ui_shell().map(|v| v.recording.slot_drop_zone.clone()),
            snap,
            can_add,
            a.kit_ctx(),
        )
    };
    let loops = snap.loops;
    let cur_idx = snap.selected_loop_idx;
    let is_live = snap.is_capturing;
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    if let Some(ref dz) = drop_zone_opt {
        kit::set_state(dz, kit::UiState::Active, false);
        kit::set_state(dz, kit::UiState::Warn, false);
        dz.set_visible(false);
    }
    let sem_bar = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&sem_bar, kit::UiClass::MixBar);
    sem_bar.set_valign(Align::Center);
    let badges = rec_store::loop_badges(&loops);
    for (i, lp) in loops.iter().enumerate() {
        let (has_any_take, has_main) = snap
            .loop_take_flags
            .get(&lp.key)
            .copied()
            .unwrap_or((false, false));
        let meta = build_rec_pill_meta(&loops, i, has_any_take, has_main, &badges[i]);
        let is_grouped = rec_store::loop_is_grouped(&loops, i);
        let b = Button::new();
        kit::add_class(&b, kit::UiClass::MixBtn);
        kit::set_state(&b, kit::UiState::Compact, true);
        b.set_halign(Align::Center);
        b.set_valign(Align::Center);
        b.update_property(&[gtk4::accessible::Property::Label(&meta.tooltip)]);
        b.set_focusable(false);
        b.set_focus_on_click(false);
        b.set_sensitive(!is_live);
        let target_sc = lp.target_scene.clamp(1, song_catalog::MAX_SCENES);
        let dot = DrawingArea::new();
        dot.set_content_width(24);
        dot.set_content_height(22);
        dot.set_halign(Align::Center);
        dot.set_valign(Align::Center);
        let app_di = app.clone();
        let dot_state = if i == cur_idx {
            icons::RecSceneDotState::Selected
        } else if meta.is_done {
            icons::RecSceneDotState::HasMain
        } else if !meta.is_empty {
            icons::RecSceneDotState::HasTake
        } else {
            icons::RecSceneDotState::Empty
        };
        dot.set_draw_func(move |_da, cr, w, h| {
            let pal = shell::try_ui_shell()
                .map(|s| s.theme_registry.palette())
                .unwrap_or_else(|| crate::theme::resolve_palette(app_di.borrow().theme_mode).0);
            let idx = (target_sc as usize)
                .saturating_sub(1)
                .min(pal.scenes.len().saturating_sub(1));
            icons::draw_rec_scene_dot(
                cr,
                w as f64,
                h as f64,
                pal.scenes[idx],
                pal.on_scenes[idx],
                dot_state,
            );
        });
        ctx.registry.register_area(&dot);
        b.set_child(Some(&dot));
        let app_c = app.clone();
        b.connect_clicked(move |_| {
            select_rec_slot(&app_c, i);
        });
        if !is_live {
            let drag_src = DragSource::new();
            drag_src.set_actions(gdk::DragAction::MOVE);
            let drag_idx_i32 = i as i32;
            drag_src.connect_prepare(move |_, _, _| {
                let val = glib::Value::from(&drag_idx_i32);
                Some(gdk::ContentProvider::for_value(&val))
            });
            let dz_begin = drop_zone_opt.clone();
            drag_src.connect_drag_begin(move |_, _| {
                if is_grouped && let Some(ref dz) = dz_begin {
                    dz.set_visible(true);
                    kit::set_state(dz, kit::UiState::Active, true);
                }
            });
            let dz_end = drop_zone_opt.clone();
            drag_src.connect_drag_end(move |_, _, _| {
                if let Some(ref dz) = dz_end {
                    kit::set_state(dz, kit::UiState::Active, false);
                    kit::set_state(dz, kit::UiState::Warn, false);
                    dz.set_visible(false);
                }
            });
            b.add_controller(drag_src);

            let drop_t = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
            let b_enter = b.clone();
            drop_t.connect_enter(move |_, _, _| {
                kit::set_state(&b_enter, kit::UiState::Active, true);
                gdk::DragAction::MOVE
            });
            let b_leave = b.clone();
            drop_t.connect_leave(move |_| {
                kit::set_state(&b_leave, kit::UiState::Active, false);
            });
            let app_d = app.clone();
            let b_drop = b.clone();
            drop_t.connect_drop(move |_, value, _, _| {
                kit::set_state(&b_drop, kit::UiState::Active, false);
                if let Ok(src_idx_i32) = value.get::<i32>()
                    && src_idx_i32 >= 0
                {
                    let src_idx = src_idx_i32 as usize;
                    if src_idx != i {
                        group_rec_slots(&app_d, src_idx, i);
                    }
                    return true;
                }
                false
            });
            b.add_controller(drop_t);
        }
        sem_bar.append(&b);
    }
    if can_add {
        let add_b = kit::icon_btn(
            icons::UiIcon::Plus,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Add Recording Loop",
                shortcut: None,
                body: Some("Creates a new loop at the current playhead position."),
            },
            &ctx,
        );
        kit::set_state(&add_b.button, kit::UiState::Compact, true);
        add_b.button.set_focusable(false);
        add_b.button.set_focus_on_click(false);
        add_b.button.set_sensitive(!is_live);
        let app_a = app.clone();
        add_b.button.connect_clicked(move |_| {
            add_rec_slot(&app_a);
        });
        sem_bar.append(&add_b.button);
    }
    bx.append(&sem_bar);
    // Trailing empty space inside the pill strip acts as a drag-out-to-ungroup target
    let empty_drop = gtk4::Box::new(Orientation::Horizontal, 0);
    empty_drop.set_hexpand(true);
    if !is_live {
        let empty_dt = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let ed_enter = empty_drop.clone();
        empty_dt.connect_enter(move |_, _, _| {
            kit::set_state(&ed_enter, kit::UiState::Warn, true);
            gdk::DragAction::MOVE
        });
        let ed_leave = empty_drop.clone();
        empty_dt.connect_leave(move |_| {
            kit::set_state(&ed_leave, kit::UiState::Warn, false);
        });
        let app_ug = app.clone();
        let ed_drop = empty_drop.clone();
        empty_dt.connect_drop(move |_, value, _, _| {
            kit::set_state(&ed_drop, kit::UiState::Warn, false);
            if let Ok(src_idx_i32) = value.get::<i32>()
                && src_idx_i32 >= 0
            {
                ungroup_rec_slot(&app_ug, src_idx_i32 as usize);
                return true;
            }
            false
        });
        empty_drop.add_controller(empty_dt);
    }
    bx.append(&empty_drop);
}

pub(super) fn add_rec_slot(app: &Rc<RefCell<App>>) {
    let added = {
        let a = app.borrow();
        if a.rec_running() {
            return;
        }
        let start = a.pb().position_s.max(0.0);
        let dur = a
            .core
            .setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(start + 20.0);
        let slots = a.core.tabs_session.timed_slots().to_vec();
        a.rec_controller().add_loop(start, dur, slots).is_ok()
    };
    if added {
        let tl_opt = shell::try_ui_shell().map(|v| v.transport.timeline.clone());
        if let Some(tl) = tl_opt {
            tl.queue_draw();
        }
        rebuild_rec_slot_pills(app);
        sync_rec_slot_entries(app);
        refresh_rec_tabs(app);
        rebuild_rec_takes(app);
    } else {
        refresh_rec_controls_app(app);
    }
}

pub(super) fn sync_rec_slot_entries(app: &Rc<RefCell<App>>) {
    run_guarded(&SYNC_ENTRIES_ACTIVE, || {
        sync_rec_slot_entries_inner(app);
    });
}

fn sync_rec_slot_entries_inner(app: &Rc<RefCell<App>>) {
    struct SyncReset<'a>(&'a Rc<RefCell<App>>);
    impl Drop for SyncReset<'_> {
        fn drop(&mut self) {
            self.0.borrow_mut().syncing_rec_controls = false;
        }
    }
    let (se_opt, ee_opt, sp_opt, ci_opt, reset_lbl_opt, lp_opt) = {
        let mut a = app.borrow_mut();
        a.syncing_rec_controls = true;
        (
            shell::try_ui_shell().map(|v| v.recording.start_entry.clone()),
            shell::try_ui_shell().map(|v| v.recording.end_entry.clone()),
            shell::try_ui_shell().map(|v| v.recording.bpm_spin.clone()),
            shell::try_ui_shell().map(|v| v.recording.countin_switch.clone()),
            shell::try_ui_shell().map(|v| v.recording.reset_lbl.clone()),
            a.active_rec_loop(),
        )
    };
    let _sync_reset = SyncReset(app);
    if let Some(lp) = lp_opt {
        if let Some(se) = se_opt {
            let txt = fmt_time_cs(lp.song_start_s.unwrap_or(0.0));
            if se.text() != txt {
                se.set_text(&txt);
            }
        }
        if let Some(ee) = ee_opt {
            let txt = fmt_time_cs(lp.end_s().unwrap_or(lp.duration_s));
            if ee.text() != txt {
                ee.set_text(&txt);
            }
        }
        if let Some(sp) = sp_opt
            && (sp.value() - lp.bpm).abs() > 1e-6
        {
            sp.set_value(lp.bpm);
        }
        if let Some(lbl) = reset_lbl_opt {
            let txt = format!("Start {:.2}s", lp.recording_start_s);
            if lbl.text() != txt {
                lbl.set_text(&txt);
            }
        }
        if let Some(ci) = ci_opt {
            ci.set_label(&format!("Count-In ({})", lp.count_in_beats));
        }
    } else {
        if let Some(se) = se_opt
            && !se.text().is_empty()
        {
            se.set_text("");
        }
        if let Some(ee) = ee_opt
            && !ee.text().is_empty()
        {
            ee.set_text("");
        }
        if let Some(lbl) = reset_lbl_opt
            && lbl.text() != "Start 0.00s"
        {
            lbl.set_text("Start 0.00s");
        }
        if let Some(ci) = ci_opt {
            ci.set_label("Count-In (4)");
        }
    }
}

fn rec_retune_visual_state(a: &App) -> crate::tab_view::TabRetuneVisualState {
    match a.core.tabs_session.active_retune_cfg() {
        Some(cfg) => crate::tab_view::TabRetuneVisualState {
            active: true,
            target_tuning_midi: cfg.tuning_midi.clone(),
            fold_octaves: cfg.fold_octaves,
            effective_transpose_override: Some(0),
        },
        None => crate::tab_view::TabRetuneVisualState {
            active: false,
            target_tuning_midi: Vec::new(),
            fold_octaves: false,
            effective_transpose_override: Some(0),
        },
    }
}

pub(super) fn refresh_rec_tabs_borrowed(a: &App) {
    let lp_opt = a.active_rec_loop();
    let has_tab = a.core.tabs_session.has_score();
    let win_opt = lp_opt.and_then(|s| s.song_start_s.map(|ss| (ss, ss + s.duration_s)));
    let show_strip = a.rec_open() && a.rec_tabs_visible && has_tab && win_opt.is_some();
    let slice_opt = win_opt.and_then(|(ss, se)| a.core.tabs_session.record_window_slice(ss, se));
    let part_opt = slice_opt
        .as_ref()
        .map(|sl| sl.part.clone())
        .or_else(|| a.core.tabs_session.active_part().cloned());
    let sliced_slots = slice_opt.map(|sl| sl.slots).unwrap_or_default();
    let retune_state = rec_retune_visual_state(a);
    if let Some(views) = shell::try_ui_shell() {
        let rtc = &views.recording.tab_canvas;
        rtc.set_transpose(0);
        rtc.set_retune_state(retune_state);
        if show_strip {
            rtc.set_data(part_opt, sliced_slots, true);
        } else {
            rtc.set_data(None, Vec::new(), true);
        }
    }
}

pub(super) fn refresh_rec_tabs(app: &Rc<RefCell<App>>) {
    run_guarded(&REFRESH_TABS_ACTIVE, || {
        refresh_rec_tabs_inner(app);
    });
}

fn refresh_rec_tabs_inner(app: &Rc<RefCell<App>>) {
    let (
        has_tab,
        has_window,
        show_strip,
        part_name,
        part_opt,
        sliced_slots,
        parts_open,
        parts_list_opt,
        parts_box_opt,
        toggle_btn_opt,
        toggle_icon_opt,
        strip_box_opt,
        part_lbl_opt,
        rtc_opt,
        cur_pi,
        all_parts,
        retune_state,
        ctx,
    ) = {
        let a = app.borrow();
        let lp_opt = a.active_rec_loop();
        let has_tab = a.core.tabs_session.has_score();
        let win_opt = lp_opt.and_then(|s| s.song_start_s.map(|ss| (ss, ss + s.duration_s)));
        let has_window = win_opt.is_some();
        let show_strip = a.rec_open() && a.rec_tabs_visible && has_tab && has_window;
        let slice_opt =
            win_opt.and_then(|(ss, se)| a.core.tabs_session.record_window_slice(ss, se));
        let part_opt = slice_opt
            .as_ref()
            .map(|sl| sl.part.clone())
            .or_else(|| a.core.tabs_session.active_part().cloned());
        let part_name = part_opt
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Part".to_string());
        let sliced_slots = slice_opt.map(|sl| sl.slots).unwrap_or_default();
        let all_parts: Vec<(usize, String)> = a
            .core
            .tabs_session
            .score()
            .map(|sc| sc.parts.iter().map(|p| (p.index, p.name.clone())).collect())
            .unwrap_or_default();
        let retune_state = rec_retune_visual_state(&a);
        (
            has_tab,
            has_window,
            show_strip,
            part_name,
            part_opt,
            sliced_slots,
            a.core.dropdowns.is_open(OverlayId::RecTabParts),
            shell::try_ui_shell().map(|v| v.recording.tab_parts_list.clone()),
            shell::try_ui_shell().map(|v| v.recording.tab_parts_box.clone()),
            shell::try_ui_shell().map(|v| v.recording.tabs_toggle_btn.clone()),
            shell::try_ui_shell().map(|v| v.recording.tabs_toggle_icon.clone()),
            shell::try_ui_shell().map(|v| v.recording.tabs_box.clone()),
            shell::try_ui_shell().map(|v| v.recording.tab_part_lbl.clone()),
            shell::try_ui_shell().map(|v| v.recording.tab_canvas.clone()),
            a.core.tabs_session.part_idx(),
            all_parts,
            retune_state,
            a.kit_ctx(),
        )
    };
    if let Some(tb) = toggle_btn_opt {
        tb.set_visible(has_tab && has_window);
        kit::set_state(&tb, kit::UiState::Active, show_strip);
    }
    if let Some(ic) = toggle_icon_opt {
        ic.set_icon(if show_strip {
            icons::UiIcon::ChevronDown
        } else {
            icons::UiIcon::ChevronRight
        });
        ic.set_active(show_strip);
    }
    if let Some(sb) = strip_box_opt {
        sb.set_visible(show_strip);
    }
    if let Some(pl) = part_lbl_opt {
        pl.set_text(&part_name);
    }
    if let Some(rtc) = rtc_opt {
        rtc.set_transpose(0);
        rtc.set_retune_state(retune_state);
        if show_strip {
            rtc.set_data(part_opt, sliced_slots, true);
        } else {
            rtc.set_data(None, Vec::new(), true);
        }
    }
    if parts_open && let Some(plist) = parts_list_opt {
        clear_box(&plist);
        for (idx, pname) in all_parts {
            let ib = kit::action_btn(&pname, None, kit::ButtonVariant::CardRow, None, &ctx);
            ib.set_focusable(false);
            ib.set_focus_on_click(false);
            if idx == cur_pi {
                kit::set_state(&ib, kit::UiState::Selected, true);
            }
            let app_p = app.clone();
            ib.connect_clicked(move |_| {
                let close_plan = {
                    let mut a = app_p.borrow_mut();
                    select_active_tabs_part(&mut a, idx);
                    a.core.dropdowns.close_overlay(OverlayId::RecTabParts)
                };
                execute_dropdown_plan(&app_p, close_plan);
                refresh_rec_tabs(&app_p);
            });
            plist.append(&ib);
        }
    }
    if let Some(pbox) = parts_box_opt {
        pbox.set_visible(show_strip && parts_open);
    }
}

pub(super) fn request_rec_mix_decode(app: &Rc<RefCell<App>>, mix_mode: &str, _keep_status: bool) {
    app.borrow()
        .rec_controller()
        .set_mix_mode(mix_mode.to_string());
}

pub(super) fn load_rec_slots_for_song(app: &Rc<RefCell<App>>, explicit_dir: Option<PathBuf>) {
    let wf_reset_opt = {
        let mut a = app.borrow_mut();
        if explicit_dir.is_some() {
            a.rec_explicit_dir = explicit_dir;
        }
        if a.core.setup_session.song().is_none() {
            return;
        }
        if !a.core.tabs_session.has_score() {
            load_song_tabs_state(&mut a, false);
        }
        let max_sc = rec_seed_max_scenes(
            a.core.setup_session.active_setup().is_preset_set(),
            a.core
                .setup_session
                .active_setup()
                .primary_preset_uuid()
                .unwrap_or(""),
            a.active_scene_capacity(),
        );
        let Some(seed) = a.core.setup_session.build_recording_seed_input(
            a.core.tabs_session.timed_slots(),
            a.pb().loop_range,
            max_sc,
            a.rec_explicit_dir.clone(),
        ) else {
            return;
        };
        let mix_paths = a
            .core
            .setup_session
            .song()
            .map(|s| {
                s.tracks
                    .iter()
                    .map(|(k, v)| (k.clone(), PathBuf::from(v)))
                    .collect()
            })
            .unwrap_or_default();
        let mix_mode = a.pb().mix_mode.clone();
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        let res = a.rec_controller().open_song(OpenSongRecordingRequest {
            seed,
            mix_paths,
            mix_mode,
        });
        if res.is_err() {
            shell::try_ui_shell().map(|v| v.recording.waveform.clone())
        } else {
            None
        }
    };
    if let Some(wf) = wf_reset_opt {
        wf.set_playhead(None, WaveformPlayMode::Idle);
        wf.set_waveform(
            WaveformPeaks {
                peaks: Vec::new(),
                rms: Vec::new(),
            },
            1.0,
            0.0,
            0.0,
            Vec::new(),
            Vec::new(),
        );
    }
    refresh_rec_controls_app(app);
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
}

pub(super) fn select_rec_slot(app: &Rc<RefCell<App>>, idx: usize) {
    select_rec_slot_inner(app, idx, false);
}

pub(super) fn select_rec_slot_inner(app: &Rc<RefCell<App>>, idx: usize, preserve_status: bool) {
    let (deferred, send_sc, refresh_scenes, tl_opt, wf_opt, wf_scene) = {
        let mut a = app.borrow_mut();
        if a.rec_running() {
            return;
        }
        let outcome = a.core.stop_take_preview();
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        let Ok(snap) = a.rec_controller().select_loop(idx, preserve_status) else {
            drop(a);
            run_deferred_ui_actions(app, deferred);
            return;
        };
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        let (send_sc, refresh_scenes) = if a.core.setup_session.auto_switch()
            && !a.core.setup_session.is_rec_dry_monitor_active()
            && !matches!(a.core.setup_session.active_setup(), ActiveSetup::NoPreset)
        {
            if let Some(lp) = snap.selected_loop.as_ref() {
                let sc_num = lp.target_scene;
                let plan = a.core.setup_session.select_scene_manual(sc_num);
                (Some((sc_num, plan.midi_switch)), true)
            } else {
                (None, false)
            }
        } else {
            (None, false)
        };
        let tl_opt = shell::try_ui_shell().map(|v| v.transport.timeline.clone());
        let wf_opt = shell::try_ui_shell().map(|v| v.recording.waveform.clone());
        let wf_scene = snap.selected_loop.as_ref().map(|lp| lp.target_scene);
        (deferred, send_sc, refresh_scenes, tl_opt, wf_opt, wf_scene)
    };
    run_deferred_ui_actions(app, deferred);
    if refresh_scenes {
        refresh_scene_btns(&app.borrow());
    }
    if let Some(tl) = tl_opt {
        tl.queue_draw();
    }
    if let Some(wf) = wf_opt {
        if let Some(sc) = wf_scene {
            wf.set_scene(sc);
        }
        wf.set_playhead(None, WaveformPlayMode::Idle);
    }
    if let Some((sc, target_opt)) = send_sc {
        dispatch_scene_midi(sc, target_opt);
    }
    set_rec_scene_picker_open(app, false);
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_controls_app(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
}

pub(super) fn apply_rec_slot_window(app: &Rc<RefCell<App>>, new_start: f64, new_end: f64) {
    let (changed, tl_opt) = {
        let a = app.borrow();
        if a.rec_running() {
            return;
        }
        let max_dur = a
            .core
            .setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(0.0);
        let ok = matches!(
            a.rec_controller()
                .update_window(new_start, new_end, max_dur),
            Ok(true)
        );
        let tl_opt = if ok {
            shell::try_ui_shell().map(|v| v.transport.timeline.clone())
        } else {
            None
        };
        (ok, tl_opt)
    };
    if let Some(tl) = tl_opt {
        tl.queue_draw();
    }
    sync_rec_slot_entries(app);
    if changed {
        refresh_rec_tabs(app);
    } else {
        refresh_rec_controls_app(app);
    }
}

pub(super) fn rebuild_rec_takes(app: &Rc<RefCell<App>>) {
    run_guarded(&REBUILD_TAKES_ACTIVE, || {
        rebuild_rec_takes_inner(app);
    });
}

fn rebuild_rec_takes_inner(app: &Rc<RefCell<App>>) {
    let (box_opt, snap, ctx) = {
        let a = app.borrow();
        (
            shell::try_ui_shell().map(|v| v.recording.takes_box.clone()),
            a.rec_controller().snapshot(),
            a.kit_ctx(),
        )
    };
    let is_live = snap.is_capturing;
    let prev_id = snap.playing_preview_id;
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    let Some(entry) = snap.takes_summary else {
        return;
    };
    if entry.takes.is_empty() {
        let empty = Label::builder()
            .label("No completed takes yet — hit Record Loop to capture dry DI takes.")
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        bx.append(&empty);
        return;
    }

    for take in entry.takes.iter().rev() {
        let is_main = entry.main_take.as_deref() == Some(take.id.as_str());
        let is_playing = prev_id.as_deref() == Some(take.id.as_str());

        let row = gtk4::Box::new(Orientation::Horizontal, 8);
        kit::add_class(&row, kit::UiClass::ListRow);
        if is_main {
            kit::set_state(&row, kit::UiState::Selected, true);
        }

        let info = gtk4::Box::new(Orientation::Vertical, 1);
        info.set_hexpand(true);
        let top = gtk4::Box::new(Orientation::Horizontal, 6);
        let title = Label::builder()
            .label(take.id.replace('_', " ").to_uppercase())
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&title, kit::UiClass::TextTitle);
        top.append(&title);
        if is_main {
            let mb = kit::pill_label("MAIN", kit::Tone::Ok, None, &ctx);
            top.append(&mb);
        }
        if take.clips > 0 {
            let cb = kit::pill_label(
                &format!("{} CLIP", take.clips),
                kit::Tone::Danger,
                None,
                &ctx,
            );
            top.append(&cb);
        }
        info.append(&top);

        let meta = Label::builder()
            .label(format!(
                "{:.1}s · peak {:.1} dBFS · rms {:.1} dBFS · {}",
                take.duration, take.peak_dbfs, take.act_rms_dbfs, take.created_at
            ))
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&meta, kit::UiClass::TextMono);
        kit::add_class(&meta, kit::UiClass::TextMuted);
        info.append(&meta);
        row.append(&info);

        let play_b = kit::icon_btn(
            icons::UiIcon::Play {
                playing: is_playing,
            },
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: if is_playing {
                    "Stop Preview"
                } else {
                    "Preview Take"
                },
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        play_b.set_active(is_playing);
        play_b.button.set_focusable(false);
        play_b.button.set_focus_on_click(false);
        play_b.button.set_sensitive(!is_live);
        let app_pl = app.clone();
        let take_pl = take.clone();
        play_b.button.connect_clicked(move |_| {
            toggle_play_take(&app_pl, &take_pl);
        });
        row.append(&play_b.button);

        if !is_main {
            let use_b = kit::action_btn("Use", None, kit::ButtonVariant::Action, None, &ctx);
            use_b.set_valign(Align::Center);
            use_b.set_focusable(false);
            use_b.set_focus_on_click(false);
            use_b.set_sensitive(!is_live);
            let app_u = app.clone();
            let tid_u = take.id.clone();
            use_b.connect_clicked(move |_| {
                if app_u
                    .borrow()
                    .rec_controller()
                    .set_main_take(tid_u.clone())
                    .is_err()
                {
                    refresh_rec_controls_app(&app_u);
                }
                rebuild_rec_slot_pills(&app_u);
                rebuild_rec_takes(&app_u);
            });
            row.append(&use_b);
        }

        let app_d = app.clone();
        let tid_d = take.id.clone();
        let del_b = kit::confirm_btn(
            "Delete",
            "Confirm?",
            Some(icons::UiIcon::Trash),
            Some(kit::HelpSpec {
                title: "Delete Take",
                shortcut: None,
                body: None,
            }),
            &ctx,
            move || {
                if app_d
                    .borrow()
                    .rec_controller()
                    .delete_take(tid_d.clone())
                    .is_err()
                {
                    refresh_rec_controls_app(&app_d);
                }
                rebuild_rec_slot_pills(&app_d);
                rebuild_rec_takes(&app_d);
            },
        );
        del_b.button.set_valign(Align::Center);
        del_b.button.set_focusable(false);
        del_b.button.set_focus_on_click(false);
        del_b.button.set_sensitive(!is_live);
        row.append(&del_b.button);

        bx.append(&row);
    }
}

pub(super) fn toggle_play_take(app: &Rc<RefCell<App>>, take: &rec_store::TakeRecord) {
    let (already, deferred) = {
        let mut a = app.borrow_mut();
        let snap = a.rec_controller().snapshot();
        if snap.is_capturing {
            return;
        }
        let already = snap.playing_preview_id.as_deref() == Some(take.id.as_str());
        if already {
            let outcome = a.core.stop_take_preview();
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            (true, deferred)
        } else {
            let outcome = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::StartRecordingPreview {
                    target: crate::playback_coordinator::RecordingPreviewTarget::Take(
                        take.id.clone(),
                    ),
                    has_layout: true,
                },
            );
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            if outcome.rejected_reason.is_some() || outcome.error.is_some() {
                drop(a);
                run_deferred_ui_actions(app, deferred);
                return;
            }
            a.rec_play_pos_s = Some(0.0);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = snap
                .layout
                .as_ref()
                .map(|l| l.total_s)
                .unwrap_or(take.duration);
            a.rec_play_mode = WaveformPlayMode::Preview;
            (false, deferred)
        }
    };
    run_deferred_ui_actions(app, deferred);
    if already {
        let wf_opt = {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            a.rec_anim_active = false;
            shell::try_ui_shell().map(|v| v.recording.waveform.clone())
        };
        if let Some(wf) = wf_opt {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        rebuild_rec_takes(app);
        return;
    }
    rebuild_rec_takes(app);
    ensure_rec_anim(app);
}

pub(super) fn start_rec_backing_live(app: &Rc<RefCell<App>>) {
    let (ok, deferred) = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StartRecordingPreview {
                target: crate::playback_coordinator::RecordingPreviewTarget::Backing,
                has_layout: true,
            },
        );
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        if outcome.rejected_reason.is_some() || outcome.error.is_some() {
            (false, deferred)
        } else {
            let total_s = a
                .rec_controller()
                .snapshot()
                .layout
                .as_ref()
                .map(|l| l.total_s)
                .unwrap_or(1.0);
            a.rec_play_pos_s = Some(0.0);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Preview;
            (true, deferred)
        }
    };
    run_deferred_ui_actions(app, deferred);
    if ok {
        refresh_rec_controls_app(app);
        ensure_rec_anim(app);
    }
}

pub(super) fn toggle_rec_backing(app: &Rc<RefCell<App>>) {
    let (already, has_layout, deferred) = {
        let mut a = app.borrow_mut();
        let snap = a.rec_controller().snapshot();
        if snap.is_capturing {
            return;
        }
        let already = snap.playing_preview_id.as_deref() == Some("__backing__");
        let has_layout = snap.layout.is_some();
        if already {
            let outcome = a.core.stop_take_preview();
            (
                true,
                has_layout,
                Some(apply_dirty_ui_borrowed(&mut a, &outcome)),
            )
        } else {
            (false, has_layout, None)
        }
    };
    if let Some(d) = deferred {
        run_deferred_ui_actions(app, d);
    }
    if already {
        let wf_opt = {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            a.rec_anim_active = false;
            shell::try_ui_shell().map(|v| v.recording.waveform.clone())
        };
        if let Some(wf) = wf_opt {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        refresh_rec_controls_app(app);
        return;
    }
    if !has_layout {
        return;
    }
    start_rec_backing_live(app);
}

pub(super) fn start_rec_capture_live(app: &Rc<RefCell<App>>) {
    let (started, deferred) = {
        let mut a = app.borrow_mut();
        let snap = a.rec_controller().snapshot();
        let has_layout = snap.layout.is_some();
        let has_loop = snap.selected_loop.is_some();
        let port = a.rec_input_port.clone();
        let outcome = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StartRecordingCapture {
                input_port: port,
                has_layout,
                has_loop,
            },
        );
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        if outcome.rejected_reason.is_some() || outcome.error.is_some() {
            (false, deferred)
        } else {
            let total_s = a
                .rec_controller()
                .snapshot()
                .layout
                .as_ref()
                .map(|l| l.total_s)
                .unwrap_or(1.0);
            a.rec_play_pos_s = Some(0.0);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Recording;
            (true, deferred)
        }
    };
    run_deferred_ui_actions(app, deferred);
    if started {
        refresh_rec_controls_app(app);
        let close_plan = app.borrow_mut().core.dropdowns.on_recording_started();
        execute_dropdown_plan(app, close_plan);
        ensure_rec_anim(app);
    }
}

pub(super) fn toggle_rec_record(app: &Rc<RefCell<App>>) {
    let running = app.borrow().rec_running();
    if running {
        let _ = dispatch_playback(app, PlaybackIntent::StopRecordingCapture);
        set_rec_status_app("Stopping… (discarding partial loop)");
        return;
    }
    start_rec_capture_live(app);
}

pub(super) fn ensure_rec_anim(app: &Rc<RefCell<App>>) {
    let widget_opt = {
        let mut a = app.borrow_mut();
        if a.rec_anim_active {
            return;
        }
        a.rec_anim_active = true;
        shell::try_ui_shell().map(|v| v.recording.waveform.widget())
    };
    if let Some(widget) = widget_opt {
        let app_c = app.clone();
        widget.add_tick_callback(move |_w, _fc| {
            let (active, wf_update, tab_update) = {
                let mut a = app_c.borrow_mut();
                let snap = a.rec_controller().snapshot();
                let active = a.rec_open()
                    && (snap.is_capturing || snap.playing_preview_id.is_some())
                    && shell::try_ui_shell().is_some_and(|s| s.win.is_visible());
                if !active {
                    a.rec_anim_active = false;
                    (false, None, None)
                } else if let (Some(base), Some(mono)) = (a.rec_play_pos_s, a.rec_play_pos_mono) {
                    let mut pos = base + mono.elapsed().as_secs_f64().clamp(0.0, 0.25);
                    if a.rec_play_total_s > 0.0 {
                        pos = pos.clamp(0.0, a.rec_play_total_s);
                    }
                    let mode = a.rec_play_mode;
                    let wf_update =
                        shell::try_ui_shell().map(|v| (v.recording.waveform.clone(), pos, mode));
                    // Drive compact Recording Tabs playhead if loop has a song_start_s
                    let tab_update = if let (Some(lp), Some(layout), Some(views)) = (
                        snap.selected_loop.as_ref(),
                        snap.layout.as_ref(),
                        shell::try_ui_shell(),
                    ) && let Some(ss) = lp.song_start_s
                    {
                        let song_pos = map_record_playhead(ss, pos, layout.prefix_s);
                        Some((views.recording.tab_canvas.clone(), song_pos))
                    } else {
                        None
                    };
                    (true, wf_update, tab_update)
                } else {
                    (true, None, None)
                }
            };
            if !active {
                return ControlFlow::Break;
            }
            if let Some((wf, pos, mode)) = wf_update {
                wf.set_playhead(Some(pos), mode);
            }
            if let Some((rtc, song_pos)) = tab_update {
                rtc.set_state(song_pos);
            }
            ControlFlow::Continue
        });
    }
}

pub(super) fn handle_rec_event(app: &Rc<RefCell<App>>, ev: RecordingControllerEvent) {
    match ev {
        RecordingControllerEvent::SnapshotChanged | RecordingControllerEvent::LayoutReady => {
            let snap = app.borrow().rec_controller().snapshot();
            apply_snapshot_waveform_app(app, &snap);
            refresh_rec_controls_app(app);
        }
        RecordingControllerEvent::CaptureStarted { total_s } => {
            {
                let mut a = app.borrow_mut();
                a.rec_play_pos_s = Some(0.0);
                a.rec_play_pos_mono = Some(Instant::now());
                a.rec_play_total_s = total_s;
                a.rec_play_mode = WaveformPlayMode::Recording;
            }
            refresh_rec_controls_app(app);
            set_rec_scene_picker_open(app, false);
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
            ensure_rec_anim(app);
        }
        RecordingControllerEvent::PlayheadProgress {
            pos_s,
            total_s,
            entry_s,
            is_capture,
            loop_num,
            peak_dbfs,
        } => {
            {
                let mut a = app.borrow_mut();
                a.rec_play_pos_s = Some(pos_s);
                a.rec_play_pos_mono = Some(Instant::now());
                a.rec_play_total_s = total_s;
                a.rec_play_mode = if is_capture {
                    WaveformPlayMode::Recording
                } else {
                    WaveformPlayMode::Preview
                };
            }
            if let Some(pk) = peak_dbfs {
                update_rec_meter_app(pk);
                if let Some(ln) = loop_num {
                    let msg = if pos_s < entry_s {
                        format!(
                            "Loop {ln} · Count-In {:.1}s · DI {pk:.1} dBFS",
                            (entry_s - pos_s).max(0.0),
                        )
                    } else {
                        format!(
                            "Loop {ln} · REC {:.1}/{:.1}s · DI {pk:.1} dBFS",
                            pos_s - entry_s,
                            (total_s - entry_s).max(0.0),
                        )
                    };
                    set_rec_status_app(msg);
                }
            }
        }
        RecordingControllerEvent::TakeSaved => {
            refresh_rec_controls_app(app);
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecordingControllerEvent::TakeSaveFailed | RecordingControllerEvent::Error => {
            refresh_rec_controls_app(app);
        }
        RecordingControllerEvent::CaptureStopped => {
            let (wf_opt, deferred) = {
                let mut a = app.borrow_mut();
                a.rec_play_pos_s = None;
                a.rec_play_mode = WaveformPlayMode::Idle;
                a.rec_anim_active = false;
                let wf_opt = shell::try_ui_shell().map(|v| v.recording.waveform.clone());
                let outcome =
                    dispatch_playback_borrowed(&mut a, PlaybackIntent::RecordingCaptureEnded);
                let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
                (wf_opt, deferred)
            };
            update_rec_meter_app(-99.0);
            if let Some(wf) = wf_opt {
                wf.set_playhead(None, WaveformPlayMode::Idle);
            }
            run_deferred_ui_actions(app, deferred);
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecordingControllerEvent::PreviewStopped => {
            let (wf_opt, deferred) = {
                let mut a = app.borrow_mut();
                let snap = a.rec_controller().snapshot();
                let wf_opt = if snap.playing_preview_id.is_none() {
                    a.rec_play_pos_s = None;
                    a.rec_play_mode = WaveformPlayMode::Idle;
                    a.rec_anim_active = false;
                    shell::try_ui_shell().map(|v| v.recording.waveform.clone())
                } else {
                    None
                };
                let outcome =
                    dispatch_playback_borrowed(&mut a, PlaybackIntent::RecordingPreviewEnded);
                let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
                (wf_opt, deferred)
            };
            if let Some(wf) = wf_opt {
                wf.set_playhead(None, WaveformPlayMode::Idle);
            }
            run_deferred_ui_actions(app, deferred);
            rebuild_rec_takes(app);
        }
    }
}

type BiasLibSnapshot = (
    Vec<crate::bias_library::PresetInfo>,
    std::collections::HashMap<String, u8>,
);

const PLAIN_DRY_MISSING_STATUS: &str = "Plain Dry DI Preset not found or unmapped in BIAS FX 2";

fn load_live_bias_presets_and_pc_map() -> BiasLibSnapshot {
    let lib = BiasLibrary::global();
    (lib.list_presets(), lib.load_preset_pc_map())
}

fn apply_rec_dry_monitor_toggle_with(
    app: &Rc<RefCell<App>>,
    active: bool,
    load_library: impl FnOnce() -> BiasLibSnapshot,
    dispatch_midi: impl FnOnce(SwitchTarget),
) {
    let (skip, is_open) = {
        let mut a = app.borrow_mut();
        if a.syncing_rec_controls || a.rec_running() {
            (true, false)
        } else {
            a.rec_dry_monitor = active;
            save_current_prefs(&a);
            (false, a.rec_open())
        }
    };
    if skip || !is_open {
        return;
    }
    if active {
        let (all_presets, pc_map) = load_library();
        let target = app
            .borrow_mut()
            .core
            .setup_session
            .enter_rec_dry_monitor(&all_presets, |u| pc_map.contains_key(u));
        if let Some(t) = target {
            dispatch_midi(t);
        } else {
            set_rec_status_app(PLAIN_DRY_MISSING_STATUS);
        }
    } else {
        let (target_opt, refresh_scenes) = {
            let mut a = app.borrow_mut();
            let scene_override = if a.core.setup_session.auto_switch()
                && !matches!(a.core.setup_session.active_setup(), ActiveSetup::NoPreset)
            {
                let sc = a.active_rec_loop().map(|l| l.target_scene);
                if let Some(sc_num) = sc {
                    let _ = a.core.setup_session.select_scene_manual(sc_num);
                }
                sc
            } else {
                None
            };
            let target = a.core.setup_session.exit_rec_dry_monitor(scene_override);
            (target, scene_override.is_some())
        };
        if refresh_scenes {
            refresh_scene_btns(&app.borrow());
        }
        if let Some(t) = target_opt {
            dispatch_midi(t);
        }
    }
}

fn enter_rec_open_midi_with(
    app: &Rc<RefCell<App>>,
    load_library: impl FnOnce() -> BiasLibSnapshot,
    dispatch_target: impl FnOnce(SwitchTarget),
    dispatch_scene: impl FnOnce(i32, Option<SwitchTarget>),
) {
    let want_dry = app.borrow().rec_dry_monitor;
    let dry_target = if want_dry {
        let (all_presets, pc_map) = load_library();
        app.borrow_mut()
            .core
            .setup_session
            .enter_rec_dry_monitor(&all_presets, |u| pc_map.contains_key(u))
    } else {
        None
    };
    if want_dry && dry_target.is_none() {
        set_rec_status_app(PLAIN_DRY_MISSING_STATUS);
    }
    let (send_sc, refresh_scenes) = {
        let mut a = app.borrow_mut();
        if dry_target.is_none()
            && a.core.setup_session.auto_switch()
            && !matches!(a.core.setup_session.active_setup(), ActiveSetup::NoPreset)
        {
            if let Some(sc) = a.active_rec_loop().map(|l| l.target_scene) {
                let plan = a.core.setup_session.select_scene_manual(sc);
                (Some((sc, plan.midi_switch)), true)
            } else {
                (None, false)
            }
        } else {
            (None, false)
        }
    };
    if refresh_scenes {
        refresh_scene_btns(&app.borrow());
    }
    if let Some(target) = dry_target {
        dispatch_target(target);
    } else if let Some((sc, target_opt)) = send_sc {
        dispatch_scene(sc, target_opt);
    }
}

fn exit_rec_close_midi_with(app: &Rc<RefCell<App>>, dispatch_target: impl FnOnce(SwitchTarget)) {
    let restore_target = app
        .borrow_mut()
        .core
        .setup_session
        .exit_rec_dry_monitor(None);
    if let Some(target) = restore_target {
        dispatch_target(target);
    }
}

pub(super) fn set_rec_dry_monitor_enabled(app: &Rc<RefCell<App>>, active: bool) {
    apply_rec_dry_monitor_toggle_with(app, active, load_live_bias_presets_and_pc_map, |t| {
        send_target(t);
    });
}

pub(super) fn set_rec_open(app: &Rc<RefCell<App>>, open: bool) {
    if !open && app.borrow().rec_running() {
        return;
    }
    set_routine_auto_pause(
        app,
        crate::practice_routine::AutoPauseReason::RecordMode,
        open,
    );
    if open {
        if app.borrow().core.dropdowns.is_open(OverlayId::Songs) {
            set_songs_open(app, false);
        }
        close_other_toolbar_dropdowns(app, None);
        if app.borrow().core.dropdowns.is_tabs_open() {
            set_tabs_open(app, false);
        }
        let (drawer_opt, deferred) = {
            let mut a = app.borrow_mut();
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::OpenRecordingDrawer);
            a.core.setup_session.set_rec_drawer_open(true);
            let drawer_opt = shell::try_ui_shell().map(|v| v.recording.drawer.clone());
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            (drawer_opt, deferred)
        };
        if let Some(d) = drawer_opt {
            d.set_visible(true);
        }
        refresh_rec_btn_app(app);
        refresh_tab_toolbar_btn_visibility(&app.borrow());
        refresh_rec_layout_app();
        run_deferred_ui_actions(app, deferred);
        load_rec_slots_for_song(app, None);
        if let Some(tl) = shell::try_ui_shell().map(|v| v.transport.timeline.clone()) {
            tl.queue_draw();
        }
        enter_rec_open_midi_with(
            app,
            load_live_bias_presets_and_pc_map,
            |t| {
                send_target(t);
            },
            dispatch_scene_midi,
        );
        update_window_geometry(app);
    } else {
        stop_nudge_repeat();
        set_rec_scene_picker_open(app, false);
        let (drawer_opt, tl_opt, deferred, close_plan) = {
            let mut a = app.borrow_mut();
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::CloseRecordingDrawer);
            a.core.setup_session.set_rec_drawer_open(false);
            a.rec_anim_active = false;
            let close_plan = a.core.dropdowns.close_overlay(OverlayId::RecTabParts);
            a.rec_explicit_dir = None;
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            let drawer_opt = shell::try_ui_shell().map(|v| v.recording.drawer.clone());
            let tl_opt = shell::try_ui_shell().map(|v| v.transport.timeline.clone());
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            (drawer_opt, tl_opt, deferred, close_plan)
        };
        execute_dropdown_plan(app, close_plan);
        if let Some(d) = drawer_opt {
            d.set_visible(false);
        }
        if let Some(tl) = tl_opt {
            tl.queue_draw();
        }
        exit_rec_close_midi_with(app, |t| {
            send_target(t);
        });
        refresh_rec_btn_app(app);
        refresh_tab_toolbar_btn_visibility(&app.borrow());
        run_deferred_ui_actions(app, deferred);
        if !app.borrow().core.dropdowns.is_tabs_open() {
            set_tabs_open(app, true);
        } else {
            update_window_geometry(app);
        }
    }
}

pub(super) fn apply_record_launch_request(app: &Rc<RefCell<App>>, req: RecordLaunchRequest) {
    if app.borrow().rec_running() {
        return;
    }
    let switch_info = {
        let a = app.borrow();
        if let Some(ref slug) = req.slug {
            let same = a
                .core
                .setup_session
                .song()
                .map(|s| s.slug == *slug)
                .unwrap_or(false);
            if !same {
                let ti = a.core.setup_session.timeline_inst().to_string();
                a.core
                    .catalog
                    .load_song_by_slug(slug, &BiasLibrary::global().list_presets(), &ti)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(song) = switch_info {
        render_song_info(app, song, true, false);
    }
    // Default Audio Mix to no_<instrument> when launched via --record
    let deferred = {
        let mut a = app.borrow_mut();
        if let Some(s) = a.core.setup_session.song() {
            let no_inst = format!("no_{}", a.core.setup_session.timeline_inst());
            if s.tracks.contains_key(&no_inst) {
                let outcome = dispatch_playback_borrowed(
                    &mut a,
                    PlaybackIntent::SetAudioMix { mix_mode: no_inst },
                );
                Some(apply_dirty_ui_borrowed(&mut a, &outcome))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(d) = deferred {
        run_deferred_ui_actions(app, d);
    }
    app.borrow_mut().rec_explicit_dir = req.explicit_dir.clone();
    set_rec_open(app, true);
    if let Some(sh) = shell::try_ui_shell() {
        sh.win.present();
    }
}

pub(super) enum CtlIpcCommand {
    Record(RecordLaunchRequest),
    BiasOutput { sink: String },
}

fn dispatch_ctl_ipc_line(line: &str, on_cmd: &(impl Fn(CtlIpcCommand) + Send + 'static)) {
    if !line.trim().is_empty()
        && let Ok(v) = serde_json::from_str::<Value>(line)
    {
        match v.get("cmd").and_then(|c| c.as_str()) {
            Some("record") => {
                let slug = v
                    .get("slug")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
                let explicit_dir = v
                    .get("dir")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from);
                on_cmd(CtlIpcCommand::Record(RecordLaunchRequest {
                    slug,
                    explicit_dir,
                }));
            }
            Some("bias_output") => {
                let sink = v
                    .get("sink")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                on_cmd(CtlIpcCommand::BiasOutput { sink });
            }
            _ => {}
        }
    }
}

#[cfg(unix)]
pub(super) fn start_ctl_ipc_listener(on_cmd: impl Fn(CtlIpcCommand) + Send + 'static) {
    let sock_path = ctl_sock_path();
    let _ = fs::remove_file(&sock_path);
    let Ok(listener) = UnixListener::bind(&sock_path) else {
        return;
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                dispatch_ctl_ipc_line(&line, &on_cmd);
            }
        }
    });
}

#[cfg(windows)]
pub(super) fn start_ctl_ipc_listener(on_cmd: impl Fn(CtlIpcCommand) + Send + 'static) {
    use std::time::Duration;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{PIPE_ACCESS_INBOUND, ReadFile};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::core::w;

    std::thread::spawn(move || {
        loop {
            let pipe = unsafe {
                CreateNamedPipeW(
                    w!(r"\\.\pipe\maple-ctl"),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    1,
                    0,
                    4096,
                    0,
                    None,
                )
            };
            if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok();
            if connected {
                let mut data = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    let mut read: u32 = 0;
                    if unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), None) }.is_err()
                        || read == 0
                    {
                        break;
                    }
                    data.extend_from_slice(&buf[..read as usize]);
                    if data.len() > 64 * 1024 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&data);
                for line in text.lines() {
                    dispatch_ctl_ipc_line(line, &on_cmd);
                }
                unsafe {
                    let _ = DisconnectNamedPipe(pipe);
                }
            }
            unsafe {
                let _ = CloseHandle(pipe);
            }
        }
    });
}

fn compact_switch_row(sw: &kit::SwitchRow) {
    sw.row.set_hexpand(false);
    if let Some(lbl) = sw
        .row
        .first_child()
        .and_then(|w| w.downcast::<Label>().ok())
    {
        lbl.set_hexpand(false);
        lbl.set_xalign(0.0);
    }
}

fn build_icon_label_btn(
    icon: icons::UiIcon,
    text: &str,
    variant: kit::ButtonVariant,
    ctx: &kit::UiKitContext,
) -> (Button, kit::IconView, Label) {
    let button = Button::new();
    kit::add_class(&button, variant.ui_class());
    let row = gtk4::Box::new(Orientation::Horizontal, 6);
    row.set_halign(Align::Center);
    row.set_valign(Align::Center);
    let iv = kit::IconView::new(icon, 15, &ctx.registry);
    let lbl = Label::new(Some(text));
    if matches!(
        variant,
        kit::ButtonVariant::Action | kit::ButtonVariant::CardRow
    ) {
        kit::add_class(&lbl, kit::UiClass::TextBody);
    }
    row.append(&iv.area);
    row.append(&lbl);
    button.set_child(Some(&row));
    button.set_focusable(false);
    button.set_focus_on_click(false);
    (button, iv, lbl)
}

#[derive(Clone)]
pub(super) struct RecordingView {
    pub(super) drawer: gtk4::Box,
    pub(super) slot_pills_box: gtk4::Box,
    pub(super) slot_drop_zone: gtk4::Box,
    pub(super) start_entry: Entry,
    pub(super) end_entry: Entry,
    pub(super) nudge_btns: Vec<Button>,
    pub(super) tabs_toggle_btn: Button,
    pub(super) tabs_box: gtk4::Box,
    pub(super) tab_canvas: TabCanvas,
    pub(super) tab_part_btn: Button,
    pub(super) tab_parts_box: gtk4::Box,
    pub(super) tab_parts_list: gtk4::Box,
    pub(super) waveform: WaveformWidget,
    pub(super) status_lbl: Label,
    pub(super) record_btn: Button,
    pub(super) backing_btn: Button,
    pub(super) countin_switch: kit::SwitchRow,
    pub(super) plain_di_switch: kit::SwitchRow,
    pub(super) bpm_spin: SpinButton,
    pub(super) reset_btn: Button,
    pub(super) takes_scroll: ScrolledWindow,
    pub(super) takes_box: gtk4::Box,
    pub(super) band1_row1: gtk4::Box,
    pub(super) band1_row2: gtk4::Box,
    pub(super) band1_window_box: gtk4::Box,
    pub(super) band3_row1: gtk4::Box,
    pub(super) band3_row2: gtk4::Box,
    pub(super) band3_status_row: gtk4::Box,
    pub(super) band3_bpm_reset_box: gtk4::Box,
    pub(super) band3_di_box: gtk4::Box,
    pub(super) compact_applied: Option<bool>,
    pub(super) record_icon: kit::IconView,
    pub(super) record_lbl: Label,
    pub(super) backing_icon: kit::IconView,
    pub(super) backing_lbl: Label,
    pub(super) reset_lbl: Label,
    pub(super) tabs_toggle_icon: kit::IconView,
    pub(super) tab_part_lbl: Label,
    pub(super) scene_picker_btn: Button,
    pub(super) scene_picker_lbl: Label,
    pub(super) scene_picker_dot: DrawingArea,
    pub(super) scene_picker_box: gtk4::Box,
    pub(super) scene_picker_list: gtk4::Box,
    pub(super) meter_da: DrawingArea,
    pub(super) meter_state: Rc<RefCell<(f64, f64)>>,
}

pub(super) fn build_rec_drawer(app: &Rc<RefCell<App>>) -> RecordingView {
    let ctx = app.borrow().kit_ctx();

    let rec_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    kit::add_class(&rec_drawer, kit::UiClass::Card);
    rec_drawer.set_vexpand(true);
    rec_drawer.set_visible(false);
    {
        let bg_ug = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let app_ug = app.clone();
        bg_ug.connect_drop(move |_, value, _, _| {
            if let Ok(src_idx_i32) = value.get::<i32>()
                && src_idx_i32 >= 0
            {
                ungroup_rec_slot(&app_ug, src_idx_i32 as usize);
                return true;
            }
            false
        });
        rec_drawer.add_controller(bg_ug);
    }

    // Band 1 overlay hosts the floating Scene assignment / Ungroup popover
    let band1_overlay = Overlay::new();
    let band1_stack = gtk4::Box::new(Orientation::Vertical, 6);
    let band1_row1 = gtk4::Box::new(Orientation::Horizontal, 6);
    let band1_row2 = gtk4::Box::new(Orientation::Horizontal, 6);
    band1_row2.set_visible(false);

    let rec_pills_scroll = ScrolledWindow::new();
    rec_pills_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
    rec_pills_scroll.set_overlay_scrolling(true);
    rec_pills_scroll.set_kinetic_scrolling(false);
    rec_pills_scroll.set_propagate_natural_width(false);
    rec_pills_scroll.set_min_content_width(64);
    rec_pills_scroll.set_hexpand(true);
    rec_pills_scroll.set_focusable(false);
    let rec_slot_pills_box = gtk4::Box::new(Orientation::Horizontal, 4);
    rec_slot_pills_box.set_hexpand(true);
    rec_pills_scroll.set_child(Some(&rec_slot_pills_box));
    band1_row1.append(&rec_pills_scroll);

    // Compact ungroup drop zone shown while dragging a grouped pill
    let rec_slot_drop_zone = gtk4::Box::new(Orientation::Horizontal, 0);
    kit::add_class(&rec_slot_drop_zone, kit::UiClass::Chip);
    rec_slot_drop_zone.set_valign(Align::Center);
    rec_slot_drop_zone.set_visible(false);
    let dz_lbl = Label::new(Some("Ungroup"));
    dz_lbl.set_valign(Align::Center);
    kit::add_class(&dz_lbl, kit::UiClass::TextMicro);
    rec_slot_drop_zone.append(&dz_lbl);
    {
        let dz_dt = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let dz_enter = rec_slot_drop_zone.clone();
        dz_dt.connect_enter(move |_, _, _| {
            kit::set_state(&dz_enter, kit::UiState::Warn, true);
            gdk::DragAction::MOVE
        });
        let dz_leave = rec_slot_drop_zone.clone();
        dz_dt.connect_leave(move |_| {
            kit::set_state(&dz_leave, kit::UiState::Warn, false);
        });
        let app_dz = app.clone();
        let dz_drop = rec_slot_drop_zone.clone();
        dz_dt.connect_drop(move |_, value, _, _| {
            kit::set_state(&dz_drop, kit::UiState::Warn, false);
            kit::set_state(&dz_drop, kit::UiState::Active, false);
            dz_drop.set_visible(false);
            if let Ok(src_idx_i32) = value.get::<i32>()
                && src_idx_i32 >= 0
            {
                ungroup_rec_slot(&app_dz, src_idx_i32 as usize);
                return true;
            }
            false
        });
        rec_slot_drop_zone.add_controller(dz_dt);
    }
    band1_row1.append(&rec_slot_drop_zone);

    // Discoverable Scene assignment / Ungroup picker button for active Recording Loop
    let scene_picker_btn = Button::new();
    kit::add_class(&scene_picker_btn, kit::UiClass::BtnAction);
    scene_picker_btn.set_valign(Align::Center);
    scene_picker_btn.set_focusable(false);
    scene_picker_btn.set_focus_on_click(false);
    let sp_inner = gtk4::Box::new(Orientation::Horizontal, 5);
    sp_inner.set_valign(Align::Center);
    let sp_dot = DrawingArea::new();
    sp_dot.set_content_width(10);
    sp_dot.set_content_height(10);
    sp_dot.set_valign(Align::Center);
    let app_spd = app.clone();
    sp_dot.set_draw_func(move |_da, cr, w, h| {
        let a = app_spd.borrow();
        let pal = shell::try_ui_shell()
            .map(|s| s.theme_registry.palette())
            .unwrap_or_else(|| crate::theme::resolve_palette(a.theme_mode).0);
        let sc = a
            .active_rec_loop()
            .map(|lp| lp.target_scene)
            .unwrap_or(1)
            .clamp(1, song_catalog::MAX_SCENES);
        let idx = (sc as usize)
            .saturating_sub(1)
            .min(pal.scenes.len().saturating_sub(1));
        icons::draw_rec_scene_dot(
            cr,
            w as f64,
            h as f64,
            pal.scenes[idx],
            pal.on_scenes[idx],
            icons::RecSceneDotState::HasTake,
        );
    });
    ctx.registry.register_area(&sp_dot);
    let sp_lbl = Label::new(Some("S1"));
    kit::add_class(&sp_lbl, kit::UiClass::TextMono);
    let sp_chev = kit::IconView::new(icons::UiIcon::ChevronDown, 12, &ctx.registry);
    sp_inner.append(&sp_dot);
    sp_inner.append(&sp_lbl);
    sp_inner.append(&sp_chev.area);
    scene_picker_btn.set_child(Some(&sp_inner));
    let app_sp = app.clone();
    scene_picker_btn.connect_clicked(move |_| {
        let open = !app_sp
            .borrow()
            .core
            .dropdowns
            .is_open(OverlayId::RecScenePicker);
        set_rec_scene_picker_open(&app_sp, open);
    });
    band1_row1.append(&scene_picker_btn);

    let band1_window_box = gtk4::Box::new(Orientation::Horizontal, 4);
    band1_window_box.set_valign(Align::Center);
    let rs_lbl = Label::new(Some("START"));
    kit::add_class(&rs_lbl, kit::UiClass::TextMicro);
    let rs_m_btn = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge Start Earlier",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    rs_m_btn.button.set_focusable(false);
    rs_m_btn.button.set_focus_on_click(false);
    let rec_start_entry = Entry::new();
    kit::add_class(&rec_start_entry, kit::UiClass::Input);
    rec_start_entry.set_width_chars(8);
    rec_start_entry.set_max_width_chars(8);
    rec_start_entry.set_size_request(76, -1);
    EditableExt::set_alignment(&rec_start_entry, 0.5);
    let rs_p_btn = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge Start Later",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    rs_p_btn.button.set_focusable(false);
    rs_p_btn.button.set_focus_on_click(false);

    let re_lbl = Label::new(Some("END"));
    kit::add_class(&re_lbl, kit::UiClass::TextMicro);
    re_lbl.set_margin_start(4);
    let re_m_btn = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge End Earlier",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    re_m_btn.button.set_focusable(false);
    re_m_btn.button.set_focus_on_click(false);
    let rec_end_entry = Entry::new();
    kit::add_class(&rec_end_entry, kit::UiClass::Input);
    rec_end_entry.set_width_chars(8);
    rec_end_entry.set_max_width_chars(8);
    rec_end_entry.set_size_request(76, -1);
    EditableExt::set_alignment(&rec_end_entry, 0.5);
    let re_p_btn = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Nudge End Later",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    re_p_btn.button.set_focusable(false);
    re_p_btn.button.set_focus_on_click(false);

    for (btn, is_start, delta) in [
        (&rs_m_btn.button, true, -LOOP_NUDGE),
        (&rs_p_btn.button, true, LOOP_NUDGE),
        (&re_m_btn.button, false, -LOOP_NUDGE),
        (&re_p_btn.button, false, LOOP_NUDGE),
    ] {
        let app_rn = app.clone();
        attach_hold_repeat(
            btn,
            Rc::new(move || {
                let (s, e) = {
                    let a = app_rn.borrow();
                    let Some(sl) = a.active_rec_loop() else {
                        return;
                    };
                    let mut ss = sl.song_start_s.unwrap_or(0.0);
                    let mut ee = ss + sl.duration_s;
                    if is_start {
                        ss = (ss + delta).max(0.0).min((ee - 1.0).max(0.0));
                    } else {
                        ee = (ee + delta).max(ss + 1.0);
                    }
                    (ss, ee)
                };
                apply_rec_slot_window(&app_rn, s, e);
            }),
            app.clone(),
            |a| a.rec_open() && !a.rec_running(),
        );
    }

    let app_rse = app.clone();
    rec_start_entry.connect_activate(move |e| {
        if app_rse.borrow().syncing_rec_controls {
            return;
        }
        let max_d = app_rse
            .borrow()
            .core
            .setup_session
            .song()
            .as_ref()
            .map(|s| s.duration)
            .unwrap_or(36000.0);
        if let Some(new_s) = parse_time(&e.text(), max_d) {
            let cur_e = {
                let a = app_rse.borrow();
                a.active_rec_loop()
                    .map(|sl| sl.song_start_s.unwrap_or(0.0) + sl.duration_s)
                    .unwrap_or(new_s + 20.0)
            };
            apply_rec_slot_window(&app_rse, new_s, cur_e.max(new_s + 1.0));
        }
    });
    let app_ree = app.clone();
    rec_end_entry.connect_activate(move |e| {
        if app_ree.borrow().syncing_rec_controls {
            return;
        }
        let max_d = app_ree
            .borrow()
            .core
            .setup_session
            .song()
            .as_ref()
            .map(|s| s.duration)
            .unwrap_or(36000.0);
        if let Some(new_e) = parse_time(&e.text(), max_d) {
            let cur_s = {
                let a = app_ree.borrow();
                a.active_rec_loop()
                    .map(|sl| sl.song_start_s.unwrap_or(0.0))
                    .unwrap_or(0.0)
            };
            apply_rec_slot_window(&app_ree, cur_s, new_e.max(cur_s + 1.0));
        }
    });

    for w in [
        rs_lbl.upcast_ref::<Widget>(),
        rs_m_btn.button.upcast_ref(),
        rec_start_entry.upcast_ref(),
        rs_p_btn.button.upcast_ref(),
        re_lbl.upcast_ref(),
        re_m_btn.button.upcast_ref(),
        rec_end_entry.upcast_ref(),
        re_p_btn.button.upcast_ref(),
    ] {
        band1_window_box.append(w);
    }
    band1_row1.append(&band1_window_box);

    let (rec_tabs_toggle_btn, rec_tabs_toggle_icon, _tabs_lbl) = build_icon_label_btn(
        icons::UiIcon::ChevronDown,
        "Tabs",
        kit::ButtonVariant::Action,
        &ctx,
    );
    rec_tabs_toggle_btn.set_valign(Align::Center);
    let app_rtt = app.clone();
    rec_tabs_toggle_btn.connect_clicked(move |_| {
        let close_plan = {
            let mut a = app_rtt.borrow_mut();
            a.rec_tabs_visible = !a.rec_tabs_visible;
            if !a.rec_tabs_visible {
                Some(a.core.dropdowns.close_overlay(OverlayId::RecTabParts))
            } else {
                None
            }
        };
        if let Some(plan) = close_plan {
            execute_dropdown_plan(&app_rtt, plan);
        }
        refresh_rec_tabs(&app_rtt);
    });
    band1_row1.append(&rec_tabs_toggle_btn);

    band1_stack.append(&band1_row1);
    band1_stack.append(&band1_row2);
    band1_overlay.set_child(Some(&band1_stack));

    // Floating Scene assignment / Ungroup popover (aligned to start / left side)
    let scene_picker_box = gtk4::Box::new(Orientation::Vertical, 4);
    kit::add_class(&scene_picker_box, kit::UiClass::PopoverFrame);
    scene_picker_box.set_size_request(210, -1);
    scene_picker_box.set_halign(Align::Start);
    scene_picker_box.set_valign(Align::Start);
    scene_picker_box.set_margin_top(34);
    scene_picker_box.set_visible(false);
    let scene_picker_list = gtk4::Box::new(Orientation::Vertical, 4);
    scene_picker_box.append(&scene_picker_list);
    band1_overlay.add_overlay(&scene_picker_box);
    band1_overlay.set_measure_overlay(&scene_picker_box, false);
    rec_drawer.append(&band1_overlay);

    // Band 2: Compact collapsible slot-sliced Tabs strip
    let rec_tabs_box = gtk4::Box::new(Orientation::Vertical, 4);
    rec_tabs_box.set_visible(false);
    let rec_tabs_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let rt_lbl = kit::section_header("RECORDING TABS");
    rt_lbl.set_hexpand(true);
    let (rec_tab_part_btn, rec_tab_part_chev, rec_tab_part_lbl) = build_icon_label_btn(
        icons::UiIcon::ChevronDown,
        "Part",
        kit::ButtonVariant::Action,
        &ctx,
    );
    if let Some(row) = rec_tab_part_btn
        .child()
        .and_then(|w| w.downcast::<gtk4::Box>().ok())
    {
        row.reorder_child_after(&rec_tab_part_chev.area, Some(&rec_tab_part_lbl));
    }
    let app_rtpb = app.clone();
    rec_tab_part_btn.connect_clicked(move |_| {
        let plan = {
            let mut a = app_rtpb.borrow_mut();
            if a.core.dropdowns.is_open(OverlayId::RecTabParts) {
                a.core.dropdowns.close_overlay(OverlayId::RecTabParts)
            } else {
                let ctx = dropdown_context(&a);
                a.core.dropdowns.open_overlay(OverlayId::RecTabParts, ctx)
            }
        };
        execute_dropdown_plan(&app_rtpb, plan);
    });
    rec_tabs_hdr.append(&rt_lbl);
    rec_tabs_hdr.append(&rec_tab_part_btn);
    rec_tabs_box.append(&rec_tabs_hdr);

    let rec_tabs_overlay = Overlay::new();
    let rec_tabs_frame = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&rec_tabs_frame, kit::UiClass::Accordion);
    let rec_tabs_scroll = ScrolledWindow::new();
    rec_tabs_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    rec_tabs_scroll.set_overlay_scrolling(true);
    rec_tabs_scroll.set_kinetic_scrolling(false);
    rec_tabs_scroll.set_min_content_height(145);
    rec_tabs_scroll.set_max_content_height(165);
    let rec_tab_canvas = TabCanvas::new(|_t| {}, |_f| {});
    rec_tab_canvas.attach_scroll_window(&rec_tabs_scroll);
    rec_tabs_scroll.set_child(Some(&rec_tab_canvas.widget()));
    rec_tabs_frame.append(&rec_tabs_scroll);
    rec_tabs_overlay.set_child(Some(&rec_tabs_frame));

    let rec_tab_parts_box = gtk4::Box::new(Orientation::Vertical, 4);
    kit::add_class(&rec_tab_parts_box, kit::UiClass::PopoverFrame);
    rec_tab_parts_box.set_halign(Align::End);
    rec_tab_parts_box.set_valign(Align::Start);
    rec_tab_parts_box.set_margin_top(2);
    rec_tab_parts_box.set_margin_end(2);
    rec_tab_parts_box.set_visible(false);
    let rec_tab_parts_list = gtk4::Box::new(Orientation::Vertical, 4);
    rec_tab_parts_box.append(&rec_tab_parts_list);
    rec_tabs_overlay.add_overlay(&rec_tab_parts_box);
    rec_tabs_overlay.set_measure_overlay(&rec_tab_parts_box, false);
    rec_tabs_box.append(&rec_tabs_overlay);
    rec_drawer.append(&rec_tabs_box);

    // Band 3: Waveform + transport + Count-In / BPM / Start 0.00s Reset / DI meter
    let app_wfp = app.clone();
    let app_wfc = app.clone();
    let rec_waveform = WaveformWidget::new(
        96,
        move |orig_entry| {
            let a = app_wfp.borrow();
            let preview_s = (orig_entry * 1000.0).round() / 1000.0;
            set_reset_btn_label(&a, preview_s);
        },
        move |orig_entry| {
            let failed = app_wfc
                .borrow()
                .rec_controller()
                .set_recording_start(orig_entry)
                .is_err();
            if failed {
                sync_rec_slot_entries(&app_wfc);
                refresh_rec_controls_app(&app_wfc);
            }
        },
    );
    rec_waveform.set_palette(
        shell::try_ui_shell()
            .map(|s| s.theme_registry.palette())
            .unwrap_or_else(|| crate::theme::resolve_palette(app.borrow().theme_mode).0),
    );
    rec_drawer.append(&rec_waveform.widget());

    let band3_row1 = gtk4::Box::new(Orientation::Horizontal, 6);
    let band3_row2 = gtk4::Box::new(Orientation::Horizontal, 6);
    band3_row2.set_visible(false);

    let (rec_record_btn, record_icon, record_lbl) = build_icon_label_btn(
        icons::UiIcon::RecSession,
        "Record Loop",
        kit::ButtonVariant::Primary,
        &ctx,
    );
    let app_rrb = app.clone();
    rec_record_btn.connect_clicked(move |_| toggle_rec_record(&app_rrb));
    band3_row1.append(&rec_record_btn);

    let (rec_backing_btn, backing_icon, backing_lbl) = build_icon_label_btn(
        icons::UiIcon::Play { playing: false },
        "Backing",
        kit::ButtonVariant::Action,
        &ctx,
    );
    let app_rbb = app.clone();
    rec_backing_btn.connect_clicked(move |_| toggle_rec_backing(&app_rbb));
    band3_row1.append(&rec_backing_btn);

    let app_rci = app.clone();
    let rec_countin_switch = kit::switch_row(
        "Count-In (4)",
        true,
        Some(kit::HelpSpec {
            title: "Count-In",
            shortcut: None,
            body: Some("Plays click beats before recording starts."),
        }),
        &ctx,
        move |active| {
            app_rci
                .borrow()
                .rec_controller()
                .set_count_in_enabled(active);
        },
    );
    compact_switch_row(&rec_countin_switch);
    band3_row1.append(&rec_countin_switch.row);

    let init_rec_dry_monitor = app.borrow().rec_dry_monitor;
    let app_rdi = app.clone();
    let rec_plain_di_switch = kit::switch_row(
        "Plain DI",
        init_rec_dry_monitor,
        Some(kit::HelpSpec {
            title: "Plain DI Monitor",
            shortcut: None,
            body: Some(
                "Switches BIAS FX 2 to the Plain Dry DI Preset while the Recording Session is open and restores your Song Preset on close.",
            ),
        }),
        &ctx,
        move |active| {
            set_rec_dry_monitor_enabled(&app_rdi, active);
        },
    );
    compact_switch_row(&rec_plain_di_switch);
    band3_row1.append(&rec_plain_di_switch.row);

    let band3_bpm_reset_box = gtk4::Box::new(Orientation::Horizontal, 6);
    band3_bpm_reset_box.set_valign(Align::Center);
    let bpm_lbl = Label::new(Some("BPM"));
    kit::add_class(&bpm_lbl, kit::UiClass::TextMicro);
    let bpm_adj = Adjustment::new(110.0, 50.0, 220.0, 1.0, 5.0, 0.0);
    let rec_bpm_spin = SpinButton::new(Some(&bpm_adj), 1.0, 0);
    kit::add_class(&rec_bpm_spin, kit::UiClass::Input);
    rec_bpm_spin.set_width_chars(3);
    rec_bpm_spin.set_focusable(false);
    let app_rbs = app.clone();
    rec_bpm_spin.connect_value_changed(move |sp| {
        let failed = {
            let a = app_rbs.borrow();
            if a.syncing_rec_controls || a.rec_running() {
                false
            } else {
                let bpm = sp.value().clamp(50.0, 220.0);
                a.rec_controller().set_bpm(bpm).is_err()
            }
        };
        if failed {
            sync_rec_slot_entries(&app_rbs);
            refresh_rec_controls_app(&app_rbs);
        }
    });
    band3_bpm_reset_box.append(&bpm_lbl);
    band3_bpm_reset_box.append(&rec_bpm_spin);

    let (rec_reset_btn, _reset_icon, reset_lbl) = build_icon_label_btn(
        icons::UiIcon::Reset,
        "Start 0.00s",
        kit::ButtonVariant::Action,
        &ctx,
    );
    let app_rrst = app.clone();
    rec_reset_btn.connect_clicked(move |_| {
        {
            let a = app_rrst.borrow();
            if a.rec_running() {
                return;
            }
            let _ = a.rec_controller().reset_defaults();
        }
        sync_rec_slot_entries(&app_rrst);
        refresh_rec_controls_app(&app_rrst);
    });
    band3_bpm_reset_box.append(&rec_reset_btn);
    band3_row1.append(&band3_bpm_reset_box);

    rec_drawer.append(&band3_row1);
    rec_drawer.append(&band3_row2);

    let band3_status_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let rec_status_lbl = Label::builder()
        .label("Ready")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&rec_status_lbl, kit::UiClass::TextMono);
    kit::add_class(&rec_status_lbl, kit::UiClass::TextSecondary);
    band3_status_row.append(&rec_status_lbl);

    let band3_di_box = gtk4::Box::new(Orientation::Horizontal, 6);
    band3_di_box.set_valign(Align::Center);
    let di_lbl = Label::new(Some("DI"));
    kit::add_class(&di_lbl, kit::UiClass::TextMicro);
    let meter_state: Rc<RefCell<(f64, f64)>> = Rc::new(RefCell::new((0.0, -99.0)));
    let meter_da = DrawingArea::new();
    meter_da.set_content_width(120);
    meter_da.set_content_height(10);
    meter_da.set_valign(Align::Center);
    let ms_draw = meter_state.clone();
    let pal_reg = ctx.registry.clone();
    meter_da.set_draw_func(move |_da, cr, w, h| {
        let pal = pal_reg.palette();
        let (frac, peak_dbfs) = *ms_draw.borrow();
        let (_f, zone) = rec_meter_level(peak_dbfs);
        let wf = w as f64;
        let hf = h as f64;
        let r = (hf / 2.0).min(4.0);
        let draw_rounded = |x: f64, y: f64, rw: f64, rh: f64, rad: f64| {
            let rr = rad.min(rw / 2.0).min(rh / 2.0);
            cr.new_sub_path();
            cr.arc(x + rw - rr, y + rr, rr, -PI / 2.0, 0.0);
            cr.arc(x + rw - rr, y + rh - rr, rr, 0.0, PI / 2.0);
            cr.arc(x + rr, y + rh - rr, rr, PI / 2.0, PI);
            cr.arc(x + rr, y + rr, rr, PI, 3.0 * PI / 2.0);
            cr.close_path();
        };
        draw_rounded(0.5, 0.5, (wf - 1.0).max(1.0), (hf - 1.0).max(1.0), r);
        kit::cairo_set_color(cr, pal.surface_well, 1.0);
        let _ = cr.fill_preserve();
        kit::cairo_set_color(cr, pal.border, 1.0);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        let fill_w = ((wf - 2.0) * frac.clamp(0.0, 1.0)).max(0.0);
        if fill_w > 0.5 {
            let col = match zone {
                RecMeterZone::Hot => pal.sem_red,
                RecMeterZone::Warn => pal.sem_amber,
                RecMeterZone::Normal => pal.sem_green,
            };
            draw_rounded(1.0, 1.0, fill_w, (hf - 2.0).max(1.0), (r - 0.5).max(1.0));
            kit::cairo_set_color(cr, col, 1.0);
            let _ = cr.fill();
        }
    });
    ctx.registry.register_area(&meter_da);
    band3_di_box.append(&di_lbl);
    band3_di_box.append(&meter_da);
    band3_status_row.append(&band3_di_box);
    rec_drawer.append(&band3_status_row);

    // Band 4: Takes list (fills remaining bottom area)
    let takes_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let tk_lbl = kit::section_header("TAKES");
    tk_lbl.set_hexpand(true);
    let app_rmp = app.clone();
    let rec_mix_prev_switch = kit::switch_row(
        "Mix backing in preview",
        true,
        Some(kit::HelpSpec {
            title: "Mix Backing in Preview",
            shortcut: None,
            body: Some("Plays the backing Audio Mix alongside the dry DI Take during preview."),
        }),
        &ctx,
        move |active| {
            app_rmp
                .borrow()
                .rec_controller()
                .set_mix_backing_preview(active);
        },
    );
    compact_switch_row(&rec_mix_prev_switch);
    takes_hdr.append(&tk_lbl);
    takes_hdr.append(&rec_mix_prev_switch.row);
    rec_drawer.append(&takes_hdr);

    let rec_takes_scroll = ScrolledWindow::new();
    rec_takes_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    rec_takes_scroll.set_overlay_scrolling(true);
    rec_takes_scroll.set_kinetic_scrolling(false);
    rec_takes_scroll.set_vexpand(true);
    let rec_takes_box = gtk4::Box::new(Orientation::Vertical, 4);
    rec_takes_box.set_margin_end(10);
    rec_takes_scroll.set_child(Some(&rec_takes_box));
    rec_drawer.append(&rec_takes_scroll);

    RecordingView {
        drawer: rec_drawer,
        slot_pills_box: rec_slot_pills_box,
        slot_drop_zone: rec_slot_drop_zone,
        start_entry: rec_start_entry,
        end_entry: rec_end_entry,
        nudge_btns: vec![
            rs_m_btn.button,
            rs_p_btn.button,
            re_m_btn.button,
            re_p_btn.button,
        ],
        tabs_toggle_btn: rec_tabs_toggle_btn,
        tabs_box: rec_tabs_box,
        tab_canvas: rec_tab_canvas,
        tab_part_btn: rec_tab_part_btn,
        tab_parts_box: rec_tab_parts_box,
        tab_parts_list: rec_tab_parts_list,
        waveform: rec_waveform,
        status_lbl: rec_status_lbl,
        record_btn: rec_record_btn,
        backing_btn: rec_backing_btn,
        countin_switch: rec_countin_switch,
        plain_di_switch: rec_plain_di_switch,
        bpm_spin: rec_bpm_spin,
        reset_btn: rec_reset_btn,
        takes_scroll: rec_takes_scroll,
        takes_box: rec_takes_box,
        band1_row1,
        band1_row2,
        band1_window_box,
        band3_row1,
        band3_row2,
        band3_status_row,
        band3_bpm_reset_box,
        band3_di_box,
        compact_applied: None,
        record_icon,
        record_lbl,
        backing_icon,
        backing_lbl,
        reset_lbl,
        tabs_toggle_icon: rec_tabs_toggle_icon,
        tab_part_lbl: rec_tab_part_lbl,
        scene_picker_btn,
        scene_picker_lbl: sp_lbl,
        scene_picker_dot: sp_dot,
        scene_picker_box,
        scene_picker_list,
        meter_da,
        meter_state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_loop(num: i32, target_scene: i32, name: &str) -> rec_store::RecordingLoop {
        rec_store::RecordingLoop {
            key: format!("scene_{:02}", num),
            num,
            target_scene,
            name: name.to_string(),
            backing_wav: None,
            song_start_s: Some(0.0),
            duration_s: 12.0,
            recording_start_s: 2.0,
            bpm: 110.0,
            default_recording_start_s: 2.0,
            default_bpm: 110.0,
            count_in_beats: 4,
            persisted: false,
        }
    }

    #[test]
    fn test_rec_hotkeys_seed_cap_and_pill_meta() {
        // Record-mode hotkeys 1..=9, 0, -, = map to indices 0..=11 gated by slot_count
        assert_eq!(rec_hotkey_to_slot_idx(Key::_1, 4), Some(0));
        assert_eq!(rec_hotkey_to_slot_idx(Key::_5, 4), None);
        assert_eq!(rec_hotkey_to_slot_idx(Key::_5, 8), Some(4));
        assert_eq!(rec_hotkey_to_slot_idx(Key::_0, 10), Some(9));
        assert_eq!(rec_hotkey_to_slot_idx(Key::minus, 10), None);
        assert_eq!(rec_hotkey_to_slot_idx(Key::minus, 12), Some(10));
        assert_eq!(rec_hotkey_to_slot_idx(Key::equal, 16), Some(11));
        assert_eq!(rec_hotkey_to_slot_idx(Key::q, 16), None);

        // Seed cap respects active setup when selected, otherwise allows full 1..=16
        assert_eq!(rec_seed_max_scenes(false, "", 4), None);
        assert_eq!(rec_seed_max_scenes(false, "uuid-1", 4), Some(4));
        assert_eq!(rec_seed_max_scenes(true, "uuid-1", 12), Some(12));

        let loops = vec![
            mk_loop(1, 1, "Intro"),
            mk_loop(2, 2, "Verse A"),
            mk_loop(5, 2, "Verse B"),
        ];
        let badges = rec_store::loop_badges(&loops);

        let empty_meta = build_rec_pill_meta(&loops, 0, false, false, &badges[0]);
        assert_eq!(empty_meta.label, "S1");
        assert!(empty_meta.is_empty);
        assert!(!empty_meta.is_done);
        assert_eq!(empty_meta.group_scene, None);
        assert!(empty_meta.tooltip.contains("skipped"));

        let grp_done = build_rec_pill_meta(&loops, 1, true, true, &badges[1]);
        assert_eq!(grp_done.label, "2a");
        assert!(!grp_done.is_empty);
        assert!(grp_done.is_done);
        assert_eq!(grp_done.group_scene, Some(2));
        assert!(grp_done.tooltip.contains("Scene 2"));
        assert!(grp_done.tooltip.contains("2a"));
        assert!(grp_done.tooltip.contains("loop 2"));

        let grp_empty = build_rec_pill_meta(&loops, 2, false, false, &badges[2]);
        assert_eq!(grp_empty.label, "2b");
        assert!(grp_empty.is_empty);
        assert_eq!(grp_empty.group_scene, Some(2));
        assert!(grp_empty.tooltip.contains("Scene 2"));
        assert!(grp_empty.tooltip.contains("skipped"));
    }

    #[test]
    fn test_rec_layout_meter_and_scene_picker_state() {
        assert_eq!(rec_layout_mode(false), RecLayoutMode::Wide);
        assert_eq!(rec_layout_mode(true), RecLayoutMode::Compact);

        assert_eq!(rec_meter_level(-99.0), (0.0, RecMeterZone::Normal));
        assert_eq!(rec_meter_level(-30.0), (0.5, RecMeterZone::Normal));
        assert_eq!(rec_meter_level(-9.0).1, RecMeterZone::Warn);
        assert_eq!(rec_meter_level(-1.0).1, RecMeterZone::Hot);
        assert_eq!(rec_meter_level(3.0), (1.0, RecMeterZone::Hot));

        let loops = vec![
            mk_loop(1, 1, "Intro"),
            mk_loop(2, 2, "Verse A"),
            mk_loop(5, 2, "Verse B"),
            mk_loop(3, 3, "Chorus"),
        ];
        assert!(rec_scene_picker_state(&loops, 9).is_none());

        let s0 = rec_scene_picker_state(&loops, 0).expect("state for idx 0");
        assert_eq!(s0.current_scene, 1);
        assert!(!s0.is_grouped);
        assert_eq!(s0.targets.len(), 2);
        assert_eq!(s0.targets[0].scene, 2);
        assert_eq!(s0.targets[1].scene, 3);

        let s1 = rec_scene_picker_state(&loops, 1).expect("state for idx 1");
        assert_eq!(s1.current_scene, 2);
        assert_eq!(s1.current_badge, "2a");
        assert!(s1.is_grouped);
        assert_eq!(s1.targets.len(), 2);
        assert_eq!(s1.targets[0].scene, 1);
        assert_eq!(s1.targets[1].scene, 3);
    }

    fn build_test_rec_app(tmp_dir: &std::path::Path) -> Rc<RefCell<App>> {
        let win = Window::new();
        let main_loop = glib::MainLoop::new(None, false);
        let init_palette = crate::theme::ThemePalette::dark();
        let theme_registry = kit::ThemeRegistry::new(init_palette);
        let help_ctrl = kit::HelpController::new(crate::prefs::HoverHelpDelay::Off);
        let audio_settings = Arc::new(AudioMixSettings::new(0.5, 0.5, false));
        let fake_io = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
        let dry_hub = crate::audio_io::DryDiHub::new(
            fake_io.clone(),
            crate::audio_io::CHUNK_FRAMES,
            Arc::new(Mutex::new(String::new())),
        );
        let rec_controller = RecordingController::with_dry_hub(
            dry_hub.clone(),
            fake_io.clone(),
            audio_settings.clone(),
            None,
            Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
        );
        let (_det_ch, det_tx) =
            MainThreadChannel::<crate::instrument_detector::DetectorEvent>::new();
        let (_cal_ch, _cal_tx) =
            MainThreadChannel::<crate::instrument_detector::CalibrationEvent>::new();
        let detector = crate::instrument_detector::InstrumentDetector::new(
            dry_hub.clone(),
            Arc::new(crate::focusrite_control::SystemFocusriteControl::new()),
            tmp_dir.join("instrument_profiles.json"),
            false,
            false,
            String::new(),
            move |ev| det_tx.send(ev),
        );
        let (_route_ch, route_tx) = MainThreadChannel::<BiasRouteSnapshot>::new();
        let rec_input_port_shared = Arc::new(Mutex::new(String::new()));
        let route_worker = BiasRouteWorker::with_adapter(
            fake_io.clone(),
            rec_input_port_shared.clone(),
            move |s| route_tx.send(s),
        );
        let (_inst_ch, inst_tx) = MainThreadChannel::<InstrumentAudioState>::new();
        let inst_audio =
            InstrumentAudioWorker::with_adapter(fake_io.clone(), move |st| inst_tx.send(st));
        let (_tl_wf_ch, tl_wf_tx) = MainThreadChannel::<TimelineWaveformResult>::new();
        let tl_wf_worker = TimelineWaveformWorker::new(move |r| tl_wf_tx.send(r));
        let practice_audio_io = Arc::new(crate::audio_io::PlatformAudioIo::new());
        let practice_wet_hub = crate::audio_io::WetAudioHub::with_poll_interval(
            practice_audio_io.clone(),
            crate::audio_io::CHUNK_FRAMES,
            std::time::Duration::from_secs(60),
        );
        let (_recall_ch, recall_tx) = MainThreadChannel::<RecallUiEvent>::new();
        let recall_emit: RecallUiEmit = Arc::new(move |ev| recall_tx.send(ev));
        let recall = RecallUiState::new(
            practice_wet_hub.clone(),
            practice_audio_io.clone(),
            false,
            2,
            crate::recall_buffer::RecallExportFormat::Wav,
            String::new(),
            recall_emit,
        );
        let tuner = TunerSession::new(
            TunerSessionConfig::default(),
            dry_hub,
            practice_audio_io.clone(),
            inst_audio.clone(),
        );
        shell::install_ui_runtime(Rc::new(RefCell::new(shell::UiRuntime::new(main_loop))));
        let (licks, lick_catalog) =
            LickModeState::new(Arc::new(crate::audio_io::FakeAudioIo::ready_bias()));
        let core = AppState::from_parts(AppStateParts {
            catalog: SongCatalog::new(tmp_dir.join("songs.json"), tmp_dir.join("songs")),
            bias_library: BiasLibrarySnapshot::default(),
            setup_session: SetupSession::new(false),
            tabs_session: TabsSession::new(),
            tuner,
            inst_detect: detector,
            playback: new_app_playback_runtime(
                MpvPlayer::new(),
                PlayMetronome::with_audio_io(
                    MpvPlayer::new(),
                    audio_settings.clone(),
                    fake_io.clone(),
                ),
                None,
                rec_controller,
                crate::lick_library::LickPreviewController::new(
                    Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
                    fake_io.clone(),
                ),
                crate::recall_buffer::RecallAuditionPlayer::new(fake_io),
                audio_settings.clone(),
            ),
            lick_catalog,
            session_mgr: crate::practice_routine::PracticeSessionManager::new(),
            audio_settings,
        });
        let app = Rc::new(RefCell::new(App {
            core,
            size: (900, 700),
            bias_state: BiasWinState::Stopped,
            bias_launching: false,
            launch_bias_on_start: false,
            mix_inst: "bass".to_string(),
            drag_preview_pos: None,
            hover_x: None,
            dragging: false,
            drag_start_x: 0.0,
            songs_tab: SongsDialogTab::default(),
            songs_expand: None,
            repertoire: crate::repertoire::RepertoireViewState::default(),
            card_width: 900,
            card_height: 700,
            capture_mode: true,
            theme_mode: crate::theme::ThemeMode::Dark,
            last_omarchy_gen: String::new(),
            live_theme_slug: String::new(),
            syncing_loop_speed: Cell::new(false),
            editing_loop_id: None,
            anim_active: false,
            bias_output_sink: String::new(),
            bias_output_sink_shared: Arc::new(Mutex::new(String::new())),
            midi_output_port: String::new(),
            bias_route_worker: route_worker,
            bias_route_status: BiasRouteStatus::default(),
            bias_sinks: Vec::new(),
            playlists_tab: PlaylistsTabState::new(),
            routines: RoutinesUiState::new(String::new(), false),
            stem_runner: StemRunner::new(),
            stem_emit: None,
            stem_running_slug: None,
            stem_progress: 0.0,
            stem_stage: String::new(),
            stem_log_lines: Vec::new(),
            stem_last_finished: None,
            timeline_wf: TimelineWaveformState::new(tl_wf_worker),
            inst_audio,
            inst_available: false,
            inst_vol_pct: 100.0,
            inst_vol_muted: false,
            syncing_inst_vol: false,
            edit_picker_row: None,
            tab_archive_dir: String::new(),
            tab_archive_filter: String::new(),
            tab_archive_syncing: false,
            tab_convert_gen: 0,
            tab_convert_emit: None,
            hover_dropdowns: false,
            inst_detect: InstrumentDetectionUi::new(),
            rec_input_port: String::new(),
            rec_input_port_shared,
            rec_dry_monitor: true,
            metronome_volume: 50,
            metronome_sound: click_audio::MetronomeSound::Woodblock,
            metronome_offset_ms: 0,
            rec_explicit_dir: Some(tmp_dir.join("rec")),
            rec_tabs_visible: true,
            rec_play_pos_s: None,
            rec_play_pos_mono: None,
            rec_play_total_s: 1.0,
            rec_play_mode: WaveformPlayMode::Idle,
            rec_anim_active: false,
            syncing_rec_controls: false,
            practice_latency_ms: 0,
            practice_audio_io,
            practice_wet_hub,
            practice_engine_slug: String::new(),
            practice_emit: None,
            practice_banner_override: None,
            practice_count_in_text: None,
            practice_error_msg: None,
            syncing_practice_ui: Rc::new(Cell::new(false)),
            licks,
            recall,
        }));
        build_shell(&app, win, theme_registry, help_ctrl, None);
        app
    }

    fn seed_test_rec_song(
        app: &Rc<RefCell<App>>,
        tmp_dir: &std::path::Path,
    ) -> (PathBuf, String, String) {
        let rec_dir = tmp_dir.join("rec");
        std::fs::create_dir_all(&rec_dir).expect("create rec dir");
        let seed = rec_store::RecordingSeedInput {
            slug: "test-song".to_string(),
            duration_s: 120.0,
            markers: vec![
                song_catalog::Marker {
                    time: 0.0,
                    scene: 1,
                    label: "Intro".to_string(),
                },
                song_catalog::Marker {
                    time: 20.0,
                    scene: 2,
                    label: "Verse".to_string(),
                },
                song_catalog::Marker {
                    time: 40.0,
                    scene: 3,
                    label: "Chorus".to_string(),
                },
                song_catalog::Marker {
                    time: 60.0,
                    scene: 4,
                    label: "Outro".to_string(),
                },
            ],
            loop_range: None,
            max_scenes: Some(4),
            tab_slots: Vec::new(),
            explicit_dir: Some(rec_dir.clone()),
        };
        let store = rec_store::RecordingSession::open(seed.clone()).expect("open rec store");
        let mono = vec![0.1f32; 4800];
        let t1 = store.add_take("scene_01", &mono, 0.0).expect("add take 1");
        let t2 = store.add_take("scene_01", &mono, 0.0).expect("add take 2");
        let _ = store.add_take("scene_02", &mono, 0.0).expect("add take 3");

        app.borrow()
            .rec_controller()
            .open_song(OpenSongRecordingRequest {
                seed,
                mix_paths: std::collections::BTreeMap::new(),
                mix_mode: "full".to_string(),
            })
            .expect("open song in rec_controller");

        (rec_dir, t1.id, t2.id)
    }

    fn collect_buttons_with_label(root: &Widget, target: &str, out: &mut Vec<Button>) {
        if let Some(btn) = root.downcast_ref::<Button>() {
            let matches = btn
                .child()
                .and_then(|c| c.downcast::<Label>().ok())
                .is_some_and(|l| l.text() == target)
                || btn
                    .child()
                    .and_then(|c| c.downcast::<gtk4::Box>().ok())
                    .is_some_and(|bx| {
                        let mut ch = bx.first_child();
                        while let Some(w) = ch {
                            if let Some(l) = w.downcast_ref::<Label>()
                                && l.text() == target
                            {
                                return true;
                            }
                            ch = w.next_sibling();
                        }
                        false
                    });
            if matches {
                out.push(btn.clone());
            }
        }
        let mut ch = root.first_child();
        while let Some(w) = ch {
            collect_buttons_with_label(&w, target, out);
            ch = w.next_sibling();
        }
    }

    fn pump_gtk() {
        let ctx = glib::MainContext::default();
        while ctx.iteration(false) {}
    }

    #[test]
    fn test_recording_mode_reentrancy_and_ui_boundary() {
        crate::tab_view::tests::with_gtk_thread(|| {
            let tmp = std::env::temp_dir().join(format!(
                "maple-rec-ui-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&tmp).expect("mkdir tmp");
            let app = build_test_rec_app(&tmp);
            let (_rec_dir, t1_id, t2_id) = seed_test_rec_song(&app, &tmp);

            let reentrant_hits = Rc::new(Cell::new(0usize));
            {
                let views = shell::try_ui_shell().expect("shell");
                let rec = &views.recording;

                // Attach synchronous GTK signal handlers that mutably borrow `App` and trigger
                // Recording Mode UI rebuilds whenever visibility / sensitivity / text changes.
                let app_d = app.clone();
                let hits_d = reentrant_hits.clone();
                rec.drawer.connect_visible_notify(move |_| {
                    hits_d.set(hits_d.get() + 1);
                    let _ = app_d.borrow_mut().rec_play_total_s;
                    rebuild_rec_takes(&app_d);
                });

                let app_rb = app.clone();
                let hits_rb = reentrant_hits.clone();
                rec.record_btn.connect_sensitive_notify(move |_| {
                    hits_rb.set(hits_rb.get() + 1);
                    let _ = app_rb.borrow_mut().rec_play_total_s;
                });

                let app_se = app.clone();
                let hits_se = reentrant_hits.clone();
                rec.start_entry.connect_text_notify(move |_| {
                    hits_se.set(hits_se.get() + 1);
                    let _ = app_se.borrow_mut().rec_play_total_s;
                    sync_rec_slot_entries(&app_se);
                });
            }

            // 1. Toggle Recording Mode open and close with re-entrant signals firing.
            set_rec_open(&app, true);
            pump_gtk();
            assert!(app.borrow().rec_open());
            assert!(
                reentrant_hits.get() > 0,
                "expected synchronous GTK signal re-entry during set_rec_open"
            );

            // 2. Switch Recording Loop selection.
            select_rec_slot(&app, 1);
            pump_gtk();
            assert_eq!(
                app.borrow().rec_controller().snapshot().selected_loop_idx,
                1
            );
            select_rec_slot(&app, 0);
            pump_gtk();
            assert_eq!(
                app.borrow().rec_controller().snapshot().selected_loop_idx,
                0
            );

            // 3. Mark a non-main Take as Main Take via the rendered "Use" button.
            let takes_box = shell::try_ui_shell()
                .expect("shell")
                .recording
                .takes_box
                .clone();
            let initial_main = app
                .borrow()
                .rec_controller()
                .snapshot()
                .takes_summary
                .and_then(|s| s.main_take);
            assert!(initial_main.is_some());
            let expected_new_main = if initial_main.as_deref() == Some(t1_id.as_str()) {
                t2_id.clone()
            } else {
                t1_id.clone()
            };
            let mut use_btns = Vec::new();
            collect_buttons_with_label(takes_box.upcast_ref(), "Use", &mut use_btns);
            assert_eq!(use_btns.len(), 1, "expected 1 Use button for non-main take");
            use_btns[0].emit_clicked();
            pump_gtk();
            let after_main = app
                .borrow()
                .rec_controller()
                .snapshot()
                .takes_summary
                .and_then(|s| s.main_take);
            assert_eq!(after_main.as_deref(), Some(expected_new_main.as_str()));

            // 4. Delete a Take via the inline two-step "Delete" -> "Confirm?" button.
            let mut del_btns = Vec::new();
            collect_buttons_with_label(takes_box.upcast_ref(), "Delete", &mut del_btns);
            assert_eq!(del_btns.len(), 2, "expected 2 Delete buttons before delete");
            del_btns[0].emit_clicked();
            pump_gtk();
            let mut confirm_btns = Vec::new();
            collect_buttons_with_label(takes_box.upcast_ref(), "Confirm?", &mut confirm_btns);
            assert_eq!(confirm_btns.len(), 1, "expected 1 Confirm? button");
            confirm_btns[0].emit_clicked();
            pump_gtk();
            let remaining = app
                .borrow()
                .rec_controller()
                .snapshot()
                .takes_summary
                .map(|s| s.takes.len())
                .unwrap_or(0);
            assert_eq!(remaining, 1, "expected 1 take remaining after deletion");

            // 5. Group and ungroup loops onto a Scene via the drag-and-drop handler path.
            group_rec_slots(&app, 1, 0);
            pump_gtk();
            let grouped_loops = app.borrow().rec_controller().snapshot().loops;
            assert_eq!(
                grouped_loops[1].target_scene, grouped_loops[0].target_scene,
                "expected loop 1 grouped onto loop 0's scene"
            );
            ungroup_rec_slot(&app, 1);
            pump_gtk();
            let ungrouped_loops = app.borrow().rec_controller().snapshot().loops;
            assert_ne!(
                ungrouped_loops[1].target_scene, ungrouped_loops[0].target_scene,
                "expected loop 1 ungrouped back to its own scene"
            );

            // 6. Toggle Recording Mode closed.
            set_rec_open(&app, false);
            pump_gtk();
            assert!(!app.borrow().rec_open());
            assert!(!app.borrow().core.setup_session.is_rec_dry_monitor_active());

            let _ = std::fs::remove_dir_all(&tmp);
        });
    }

    #[test]
    fn recording_plain_di_toggle_and_open_close_dispatch_expected_midi() {
        crate::tab_view::tests::with_gtk_thread(|| {
            let tmp = std::env::temp_dir().join(format!(
                "maple-plain-di-boundary-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&tmp).expect("mkdir tmp");
            let app = build_test_rec_app(&tmp);
            let _ = seed_test_rec_song(&app, &tmp);

            let song_preset = crate::bias_library::PresetInfo {
                name: "Song Bass".into(),
                uuid: "u_song_bass".into(),
                bank: "AI Bass".into(),
            };
            let plain_preset = crate::bias_library::PresetInfo {
                name: "Plain Dry DI".into(),
                uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
                bank: "AI Bass".into(),
            };
            let all_with_dry = vec![song_preset.clone(), plain_preset];
            let pc_with_dry = std::collections::HashMap::from([
                ("u_song_bass".to_string(), 0u8),
                (crate::bias_library::PLAIN_DRY_PRESET_UUID.to_string(), 14u8),
            ]);

            // Activate a standalone Song preset with auto_switch enabled.
            {
                let mut a = app.borrow_mut();
                let songs_dir = tmp.join("songs");
                let _ = std::fs::create_dir_all(songs_dir.join("test-song"));
                let _ = std::fs::write(songs_dir.join("test-song/full.flac"), b"");
                let _ = std::fs::write(
                    tmp.join("songs.json"),
                    serde_json::json!({
                        "songs": [{
                            "slug": "test-song",
                            "title": "Test Song",
                            "duration": 120.0,
                            "default_inst": "bass",
                            "preset_uuids": ["u_song_bass"],
                            "tracks": { "full": songs_dir.join("test-song/full.flac") },
                            "timelines": { "bass": [{ "time": 0.0, "scene": 1 }], "guitar": [] }
                        }],
                        "preset_links": { "u_song_bass": "test-song" }
                    })
                    .to_string(),
                );
                let core = &mut a.core;
                core.catalog = SongCatalog::new(tmp.join("songs.json"), songs_dir);
                let _ = core.setup_session.set_auto_switch(true);
                let _ = core.setup_session.activate(
                    &core.catalog,
                    &all_with_dry,
                    crate::setup_session::ActivationRequest {
                        song_slug: "test-song",
                        target: crate::setup_session::ActivationTarget::StandalonePresetByUuid(
                            "u_song_bass".into(),
                        ),
                        skip_if_same_song: false,
                        persist_prefs: false,
                    },
                    |_| 1,
                );
                let _ = core.setup_session.select_scene_manual(2);
            }

            type SceneDispatchLog = Vec<(i32, Option<SwitchTarget>)>;
            let emitted: Rc<RefCell<Vec<SwitchTarget>>> = Rc::new(RefCell::new(Vec::new()));
            let scene_emitted: Rc<RefCell<SceneDispatchLog>> = Rc::new(RefCell::new(Vec::new()));
            let rec_target = |t: SwitchTarget| emitted.borrow_mut().push(t);
            let rec_scene = |sc: i32, t: Option<SwitchTarget>| {
                scene_emitted.borrow_mut().push((sc, t));
            };

            // 1. Open Recording Session with Plain DI enabled -> emits Plain Dry DI Scene 1.
            {
                let mut a = app.borrow_mut();
                let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::OpenRecordingDrawer);
            }
            enter_rec_open_midi_with(
                &app,
                || (all_with_dry.clone(), pc_with_dry.clone()),
                rec_target,
                rec_scene,
            );
            assert!(app.borrow().core.setup_session.is_rec_dry_monitor_active());
            assert_eq!(
                *emitted.borrow(),
                vec![SwitchTarget {
                    preset_uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
                    local_scene: Some(1),
                }]
            );
            assert!(scene_emitted.borrow().is_empty());

            // 2. Switching Recording Loop leaves Plain Dry DI active.
            select_rec_slot(&app, 1);
            pump_gtk();
            assert!(app.borrow().core.setup_session.is_rec_dry_monitor_active());

            // 3. Toggle Plain DI OFF -> restores Song preset & disables dry monitor.
            emitted.borrow_mut().clear();
            apply_rec_dry_monitor_toggle_with(
                &app,
                false,
                || (all_with_dry.clone(), pc_with_dry.clone()),
                rec_target,
            );
            assert!(!app.borrow().rec_dry_monitor);
            assert!(!app.borrow().core.setup_session.is_rec_dry_monitor_active());
            assert_eq!(emitted.borrow().len(), 1);
            assert_eq!(emitted.borrow()[0].preset_uuid, "u_song_bass");

            // 4. Toggle Plain DI ON -> re-enters Plain Dry DI Scene 1.
            emitted.borrow_mut().clear();
            apply_rec_dry_monitor_toggle_with(
                &app,
                true,
                || (all_with_dry.clone(), pc_with_dry.clone()),
                rec_target,
            );
            assert!(app.borrow().rec_dry_monitor);
            assert!(app.borrow().core.setup_session.is_rec_dry_monitor_active());
            assert_eq!(
                *emitted.borrow(),
                vec![SwitchTarget {
                    preset_uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
                    local_scene: Some(1),
                }]
            );

            // 5. Close Recording Session -> restores Song preset.
            emitted.borrow_mut().clear();
            exit_rec_close_midi_with(&app, rec_target);
            assert!(!app.borrow().core.setup_session.is_rec_dry_monitor_active());
            assert_eq!(emitted.borrow().len(), 1);
            assert_eq!(emitted.borrow()[0].preset_uuid, "u_song_bass");

            // 6. Missing Plain Dry DI preset -> inactive, no MIDI, status message updated.
            emitted.borrow_mut().clear();
            let only_song = vec![song_preset];
            let pc_only_song = std::collections::HashMap::from([("u_song_bass".to_string(), 0u8)]);
            apply_rec_dry_monitor_toggle_with(
                &app,
                true,
                || (only_song.clone(), pc_only_song.clone()),
                rec_target,
            );
            assert!(!app.borrow().core.setup_session.is_rec_dry_monitor_active());
            assert!(emitted.borrow().is_empty());
            let status_txt = shell::try_ui_shell()
                .expect("shell")
                .recording
                .status_lbl
                .text()
                .to_string();
            assert_eq!(status_txt, PLAIN_DRY_MISSING_STATUS);

            let _ = std::fs::remove_dir_all(&tmp);
        });
    }
}
