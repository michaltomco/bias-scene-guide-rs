use super::*;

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

pub(in crate::ui) fn refresh_rec_layout_app() {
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

pub(in crate::ui) fn refresh_rec_layout(_a: &App) {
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

pub(in crate::ui) fn set_rec_status_app(msg: impl Into<String>) {
    let s = msg.into();
    if let Some(views) = shell::try_ui_shell() {
        views.recording.status_lbl.set_text(&s);
    }
}

pub(in crate::ui) fn set_rec_status(_a: &mut App, msg: impl Into<String>) {
    let s = msg.into();
    if let Some(views) = shell::try_ui_shell() {
        views.recording.status_lbl.set_text(&s);
    }
}

pub(in crate::ui) fn refresh_rec_btn_app(app: &Rc<RefCell<App>>) {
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

pub(in crate::ui) fn refresh_rec_controls_app(app: &Rc<RefCell<App>>) {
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

pub(in crate::ui) fn update_rec_meter_app(peak_dbfs: f64) {
    let (frac, _zone) = rec_meter_level(peak_dbfs);
    if let Some(views) = shell::try_ui_shell() {
        *views.recording.meter_state.borrow_mut() = (frac, peak_dbfs);
        views.recording.meter_da.queue_draw();
    }
}

pub(in crate::ui) fn set_reset_btn_label(_a: &App, secs: f64) {
    if let Some(views) = shell::try_ui_shell() {
        views
            .recording
            .reset_lbl
            .set_text(&format!("Start {secs:.2}s"));
    }
}

pub(in crate::ui) fn apply_snapshot_waveform_app(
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

pub(in crate::ui) fn sync_rec_slot_entries(app: &Rc<RefCell<App>>) {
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

pub(in crate::ui) fn refresh_rec_tabs_borrowed(a: &App) {
    let lp_opt = a.active_rec_loop();
    let has_tab = a.core.tabs_session.has_score();
    let win_opt = lp_opt.and_then(|s| s.song_start_s.map(|ss| (ss, ss + s.duration_s)));
    let show_strip = a.rec_open() && a.rec_tabs_visible && has_tab && win_opt.is_some();
    let slice_opt = win_opt.and_then(|(ss, se)| a.core.tabs_session.record_window_slice(ss, se));
    let part_opt = slice_opt
        .as_ref()
        .map(|sl| sl.part.clone())
        .or_else(|| a.core.tabs_session.active_part().cloned());
    let sliced_timing = slice_opt.map(|sl| sl.timing).unwrap_or_default();
    let retune_state = rec_retune_visual_state(a);
    if let Some(views) = shell::try_ui_shell() {
        let rtc = &views.recording.tab_canvas;
        rtc.set_transpose(0);
        rtc.set_retune_state(retune_state);
        if show_strip {
            rtc.set_data(part_opt, sliced_timing, true);
        } else {
            rtc.set_data(None, Default::default(), true);
        }
    }
}

pub(in crate::ui) fn refresh_rec_tabs(app: &Rc<RefCell<App>>) {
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
        sliced_timing,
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
        let sliced_timing = slice_opt.map(|sl| sl.timing).unwrap_or_default();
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
            sliced_timing,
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
            rtc.set_data(part_opt, sliced_timing, true);
        } else {
            rtc.set_data(None, Default::default(), true);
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

pub(in crate::ui) fn request_rec_mix_decode(
    app: &Rc<RefCell<App>>,
    mix_mode: &str,
    _keep_status: bool,
) {
    app.borrow()
        .rec_controller()
        .set_mix_mode(mix_mode.to_string());
}
