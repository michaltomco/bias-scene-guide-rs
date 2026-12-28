use super::*;

pub(super) fn set_rec_status(a: &mut App, msg: impl Into<String>) {
    let s = msg.into();
    a.rec_status_text = s.clone();
    if let Some(ref lbl) = a.rec_status_lbl {
        lbl.set_text(&s);
    }
}

pub(super) fn report_rec_error(a: &mut App, context: &str, err: &str) {
    eprintln!("{}: {}", context, err);
    set_rec_status(a, format!("Error: {}", err));
}

pub(super) fn refresh_rec_btn(a: &App) {
    let is_live = a.rec_engine.is_running();
    if let Some(ref b) = a.rec_btn {
        if is_live {
            b.add_css_class("rec-live");
            b.remove_css_class("rec-on");
        } else if a.rec_open {
            b.add_css_class("rec-on");
            b.remove_css_class("rec-live");
        } else {
            b.remove_css_class("rec-on");
            b.remove_css_class("rec-live");
        }
    }
    if let Some(ref ic) = a.rec_icon {
        ic.queue_draw();
    }
}

pub(super) fn refresh_rec_controls(a: &App) {
    let is_live = a.rec_engine.is_running();
    let prev_id = a.rec_preview.playing_id();
    let is_backing_prev = prev_id.as_deref() == Some("__backing__");
    let has_session = a.rec_session.is_some();
    let has_slot = a.active_rec_loop().is_some();

    if let Some(ref rb) = a.rec_record_btn {
        rb.set_sensitive(has_slot && a.rec_layout.is_some());
        if is_live {
            rb.set_label("■ Stop");
            rb.add_css_class("rec-live");
        } else {
            rb.set_label("● Record Loop");
            rb.remove_css_class("rec-live");
        }
    }
    if let Some(ref bb) = a.rec_backing_btn {
        bb.set_sensitive(!is_live && has_slot && a.rec_layout.is_some());
        if is_backing_prev {
            bb.set_label("■ Stop");
            bb.add_css_class("playing");
        } else {
            bb.set_label("▶ Backing");
            bb.remove_css_class("playing");
        }
    }
    if let Some(ref ci) = a.rec_countin_chk {
        ci.set_sensitive(has_session);
    }
    if let Some(ref sp) = a.rec_bpm_spin {
        sp.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref rst) = a.rec_reset_btn {
        rst.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref se) = a.rec_start_entry {
        se.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref ee) = a.rec_end_entry {
        ee.set_sensitive(!is_live && has_slot);
    }
    for nb in &a.rec_nudge_btns {
        nb.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref wf) = a.rec_waveform {
        let show_rf = a.rec_live.riff_click_enabled.load(Ordering::Relaxed);
        let show_ci = a.rec_live.count_in_enabled.load(Ordering::Relaxed);
        wf.set_flags(show_rf, show_ci, is_live);
    }
    if let Some(ref sb) = a.songs_btn {
        sb.set_sensitive(!is_live);
    }
    if let Some(ref lbl) = a.rec_status_lbl {
        lbl.set_text(&a.rec_status_text);
    }
    refresh_rec_btn(a);
}

pub(super) fn update_rec_meter(a: &App, peak_dbfs: f64) {
    let Some(ref m) = a.rec_meter else {
        return;
    };
    let frac = ((peak_dbfs + 60.0) / 60.0).clamp(0.0, 1.0);
    m.set_fraction(frac);
    m.remove_css_class("meter-warn");
    m.remove_css_class("meter-hot");
    if peak_dbfs >= -1.0 {
        m.add_css_class("meter-hot");
    } else if peak_dbfs >= -9.0 {
        m.add_css_class("meter-warn");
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
    group_css_class: Option<String>,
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
    let label = if has_main {
        format!("{} ✓", badge)
    } else {
        badge.to_string()
    };
    let mut tooltip = if is_grouped {
        format!(
            "Scene {} ({}, loop {}) — {} ({:.1}s riff · {:.0} BPM)",
            lp.target_scene,
            badge,
            lp.num,
            lp.name,
            lp.riff_duration_s(),
            lp.bpm
        )
    } else {
        format!(
            "Scene {} — {} ({:.1}s riff · {:.0} BPM)",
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
    let group_css_class = if is_grouped {
        Some(format!(
            "rec-slot-grp-{}",
            lp.target_scene.clamp(1, song_catalog::MAX_SCENES)
        ))
    } else {
        None
    };
    RecPillMeta {
        label,
        tooltip,
        is_empty: !has_any_take,
        is_done: has_main,
        group_css_class,
    }
}

pub(super) fn mutate_rec_slot_group(
    app: &Rc<RefCell<App>>,
    dragged_idx: usize,
    mutate: impl FnOnce(&RecordingSession, i32) -> Result<bool, String>,
) {
    let send_sc = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let Some(session) = a.rec_session.clone() else {
            return;
        };
        let max_sc = a.active_scene_capacity();
        let prev_target = session.loop_at(dragged_idx).map(|l| l.target_scene);
        match mutate(&session, max_sc) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                report_rec_error(&mut a, "failed to save recording loop group", &e);
                let committed = session.loop_at(dragged_idx).map(|l| l.target_scene) != prev_target;
                if !committed {
                    drop(a);
                    rebuild_rec_slot_pills(app);
                    return;
                }
            }
        }
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        if a.rec_slot_idx == dragged_idx
            && a.setup_session.auto_switch()
            && !matches!(a.setup_session.active_setup(), ActiveSetup::NoPreset)
        {
            if let Some(lp) = session.loop_at(dragged_idx) {
                let target_sc = lp.target_scene;
                let plan = a.setup_session.select_scene_manual(target_sc);
                refresh_scene_btns(&a);
                Some((target_sc, plan.midi_switch))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some((sc, target_opt)) = send_sc {
        dispatch_scene_midi(sc, target_opt);
    }
    rebuild_rec_slot_pills(app);
}

pub(super) fn group_rec_slots(app: &Rc<RefCell<App>>, dragged_idx: usize, target_idx: usize) {
    mutate_rec_slot_group(app, dragged_idx, |session, _max_sc| {
        session.group_loops(dragged_idx, target_idx)
    });
}

pub(super) fn ungroup_rec_slot(app: &Rc<RefCell<App>>, dragged_idx: usize) {
    mutate_rec_slot_group(app, dragged_idx, |session, max_sc| {
        session.ungroup_loop(dragged_idx, max_sc)
    });
}

pub(super) fn rebuild_rec_slot_pills(app: &Rc<RefCell<App>>) {
    let (box_opt, drop_zone_opt, session_opt, loops, cur_idx, is_live, can_add) = {
        let a = app.borrow();
        let loops = a
            .rec_session
            .as_ref()
            .map(|s| s.loops())
            .unwrap_or_default();
        let can_add = a.rec_session.is_some()
            && loops.len() < (song_catalog::MAX_SCENES as usize)
            && a.setup_session.song().is_some();
        (
            a.rec_slot_pills_box.clone(),
            a.rec_slot_drop_zone.clone(),
            a.rec_session.clone(),
            loops,
            a.rec_slot_idx,
            a.rec_engine.is_running(),
            can_add,
        )
    };
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    if let Some(ref dz) = drop_zone_opt {
        dz.remove_css_class("rec-drop-active");
        dz.remove_css_class("rec-drop-hover");
        dz.set_visible(false);
    }
    let badges = rec_store::loop_badges(&loops);
    for (i, lp) in loops.iter().enumerate() {
        let entry_opt = session_opt.as_ref().map(|s| s.loop_takes(&lp.key));
        let has_any_take = entry_opt
            .as_ref()
            .map(|e| !e.takes.is_empty())
            .unwrap_or(false);
        let has_main = entry_opt
            .as_ref()
            .map(|e| e.main_take.is_some())
            .unwrap_or(false);
        let meta = build_rec_pill_meta(&loops, i, has_any_take, has_main, &badges[i]);
        let is_grouped = rec_store::loop_is_grouped(&loops, i);
        let b = Button::with_label(&meta.label);
        b.add_css_class("rec-slot-pill");
        b.set_tooltip_text(Some(&meta.tooltip));
        b.set_focusable(false);
        b.set_focus_on_click(false);
        b.set_sensitive(!is_live);
        if meta.is_empty {
            b.add_css_class("rec-slot-empty");
        }
        if meta.is_done {
            b.add_css_class("rec-slot-done");
        }
        if let Some(ref gcls) = meta.group_css_class {
            b.add_css_class(gcls);
        }
        if i == cur_idx {
            b.add_css_class("rec-slot-on");
        }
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
                    dz.add_css_class("rec-drop-active");
                }
            });
            let dz_end = drop_zone_opt.clone();
            drag_src.connect_drag_end(move |_, _, _| {
                if let Some(ref dz) = dz_end {
                    dz.remove_css_class("rec-drop-active");
                    dz.remove_css_class("rec-drop-hover");
                    dz.set_visible(false);
                }
            });
            b.add_controller(drag_src);

            let drop_t = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
            let b_enter = b.clone();
            drop_t.connect_enter(move |_, _, _| {
                b_enter.add_css_class("rec-slot-drop-hover");
                gdk::DragAction::MOVE
            });
            let b_leave = b.clone();
            drop_t.connect_leave(move |_| {
                b_leave.remove_css_class("rec-slot-drop-hover");
            });
            let app_d = app.clone();
            let b_drop = b.clone();
            drop_t.connect_drop(move |_, value, _, _| {
                b_drop.remove_css_class("rec-slot-drop-hover");
                if let Ok(src_idx_i32) = value.get::<i32>()
                    && src_idx_i32 >= 0
                {
                    let src_idx = src_idx_i32 as usize;
                    if src_idx != i {
                        group_rec_slots(&app_d, src_idx, i);
                        return true;
                    }
                }
                false
            });
            b.add_controller(drop_t);
        }
        bx.append(&b);
    }
    if can_add {
        let add_b = Button::with_label("+");
        add_b.add_css_class("rec-slot-pill");
        add_b.set_focusable(false);
        add_b.set_focus_on_click(false);
        add_b.set_sensitive(!is_live);
        let app_a = app.clone();
        add_b.connect_clicked(move |_| {
            add_rec_slot(&app_a);
        });
        bx.append(&add_b);
    }
    // Trailing empty space inside the pill strip acts as a drag-out-to-ungroup target
    let empty_drop = gtk4::Box::new(Orientation::Horizontal, 0);
    empty_drop.set_hexpand(true);
    empty_drop.add_css_class("rec-slot-drop-zone");
    if !is_live {
        let empty_dt = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let ed_enter = empty_drop.clone();
        empty_dt.connect_enter(move |_, _, _| {
            ed_enter.add_css_class("rec-drop-hover");
            gdk::DragAction::MOVE
        });
        let ed_leave = empty_drop.clone();
        empty_dt.connect_leave(move |_| {
            ed_leave.remove_css_class("rec-drop-hover");
        });
        let app_ug = app.clone();
        let ed_drop = empty_drop.clone();
        empty_dt.connect_drop(move |_, value, _, _| {
            ed_drop.remove_css_class("rec-drop-hover");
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
    let (new_idx, preserve_status) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let Some(session) = a.rec_session.clone() else {
            return;
        };
        let prev_loops = session.loops();
        let prev_len = prev_loops.len();
        let start = a.cur_pos.max(0.0);
        let dur = a
            .setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(start + 20.0);
        match session.add_loop(start, dur, &a.tab_slots) {
            Ok(added) => {
                let idx = session
                    .loops()
                    .iter()
                    .position(|l| l.key == added.key)
                    .unwrap_or(0);
                (idx, false)
            }
            Err(e) => {
                report_rec_error(&mut a, "failed to add recording loop", &e);
                let cur_loops = session.loops();
                if cur_loops.len() > prev_len {
                    let idx = cur_loops
                        .iter()
                        .position(|l| !prev_loops.iter().any(|p| p.key == l.key))
                        .unwrap_or(cur_loops.len() - 1);
                    (idx, true)
                } else {
                    return;
                }
            }
        }
    };
    select_rec_slot_inner(app, new_idx, preserve_status);
}

pub(super) fn sync_rec_slot_entries(app: &Rc<RefCell<App>>) {
    let (se_opt, ee_opt, sp_opt, rst_opt, ci_opt, lp_opt) = {
        let mut a = app.borrow_mut();
        a.syncing_rec_controls = true;
        (
            a.rec_start_entry.clone(),
            a.rec_end_entry.clone(),
            a.rec_bpm_spin.clone(),
            a.rec_reset_btn.clone(),
            a.rec_countin_chk.clone(),
            a.active_rec_loop(),
        )
    };
    if let Some(lp) = lp_opt {
        if let Some(se) = se_opt {
            se.set_text(&fmt_time_cs(lp.song_start_s.unwrap_or(0.0)));
        }
        if let Some(ee) = ee_opt {
            ee.set_text(&fmt_time_cs(lp.end_s().unwrap_or(lp.duration_s)));
        }
        if let Some(sp) = sp_opt {
            sp.set_value(lp.bpm);
        }
        if let Some(rst) = rst_opt {
            rst.set_label(&format!("Start {:.2}s ↺", lp.recording_start_s));
        }
        if let Some(ci) = ci_opt {
            ci.set_label(Some(&format!("Count-In ({})", lp.count_in_beats)));
        }
    } else {
        if let Some(se) = se_opt {
            se.set_text("");
        }
        if let Some(ee) = ee_opt {
            ee.set_text("");
        }
        if let Some(rst) = rst_opt {
            rst.set_label("Start 0.00s ↺");
        }
        if let Some(ci) = ci_opt {
            ci.set_label(Some("Count-In (4)"));
        }
    }
    app.borrow_mut().syncing_rec_controls = false;
}

pub(super) fn refresh_rec_tabs(app: &Rc<RefCell<App>>) {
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
        strip_box_opt,
        part_btn_opt,
        rtc_opt,
        cur_pi,
        all_parts,
    ) = {
        let a = app.borrow();
        let lp_opt = a.active_rec_loop();
        let has_tab = a.tab_score.is_some();
        let win_opt = lp_opt.and_then(|s| s.song_start_s.map(|ss| (ss, ss + s.duration_s)));
        let has_window = win_opt.is_some();
        let show_strip = a.rec_open && a.rec_tabs_visible && has_tab && has_window;
        let part_opt = a
            .tab_score
            .as_ref()
            .and_then(|sc| sc.parts.get(a.tab_part_idx).cloned());
        let part_name = part_opt
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Part".to_string());
        let sliced_slots = match (has_tab, win_opt) {
            (true, Some((ss, se))) => rec_audio::slice_slots_for_window(&a.tab_slots, ss, se),
            _ => Vec::new(),
        };
        let all_parts: Vec<(usize, String)> = a
            .tab_score
            .as_ref()
            .map(|sc| sc.parts.iter().map(|p| (p.index, p.name.clone())).collect())
            .unwrap_or_default();
        (
            has_tab,
            has_window,
            show_strip,
            part_name,
            part_opt,
            sliced_slots,
            a.rec_tab_parts_open,
            a.rec_tab_parts_list.clone(),
            a.rec_tab_parts_box.clone(),
            a.rec_tabs_toggle_btn.clone(),
            a.rec_tabs_box.clone(),
            a.rec_tab_part_btn.clone(),
            a.rec_tab_canvas.clone(),
            a.tab_part_idx,
            all_parts,
        )
    };
    if let Some(tb) = toggle_btn_opt {
        tb.set_visible(has_tab && has_window);
        if show_strip {
            tb.add_css_class("tab-on");
            tb.set_label("Tabs ▾");
        } else {
            tb.remove_css_class("tab-on");
            tb.set_label("Tabs ▸");
        }
    }
    if let Some(sb) = strip_box_opt {
        sb.set_visible(show_strip);
    }
    if let Some(pb) = part_btn_opt {
        pb.set_label(&format!("{} ▾", part_name));
    }
    if let Some(rtc) = rtc_opt {
        if show_strip {
            rtc.set_data(part_opt, sliced_slots, true);
        } else {
            rtc.set_data(None, Vec::new(), true);
        }
    }
    if let Some(pbox) = parts_box_opt {
        pbox.set_visible(show_strip && parts_open);
    }
    if parts_open && let Some(plist) = parts_list_opt {
        clear_box(&plist);
        for (idx, pname) in all_parts {
            let ib = Button::with_label(&pname);
            ib.add_css_class("tab-part-item");
            ib.set_focusable(false);
            ib.set_focus_on_click(false);
            if idx == cur_pi {
                ib.add_css_class("tab-part-active");
            }
            let app_p = app.clone();
            ib.connect_clicked(move |_| {
                {
                    let mut a = app_p.borrow_mut();
                    a.rec_tab_parts_open = false;
                    select_active_tabs_part(&mut a, idx);
                }
                refresh_rec_tabs(&app_p);
            });
            plist.append(&ib);
        }
    }
}

pub(super) fn rebuild_rec_layout_from_raw(
    app: &Rc<RefCell<App>>,
    raw_backing: Arc<Vec<f32>>,
    peaks_override: Option<WaveformPeaks>,
) {
    let (lp, wf_opt, show_rf, show_ci, is_live, sound) = {
        let a = app.borrow();
        let Some(lp) = a.active_rec_loop() else {
            return;
        };
        (
            lp,
            a.rec_waveform.clone(),
            a.rec_live.riff_click_enabled.load(Ordering::Relaxed),
            a.rec_live.count_in_enabled.load(Ordering::Relaxed),
            a.rec_engine.is_running(),
            a.metronome_sound,
        )
    };
    let raw_frames = raw_backing.len() / 2;
    let layout = Arc::new(rec_audio::prepare_slot_timing(
        raw_frames,
        lp.recording_start_s,
        lp.bpm,
        lp.count_in_beats,
        sound,
    ));
    let padded = Arc::new(rec_audio::pad_backing_with_prefix(
        &raw_backing,
        layout.prefix_frames,
        layout.total_frames,
    ));
    let peaks = peaks_override.unwrap_or_else(|| rec_audio::compute_waveform_bins(&padded, 3600));
    {
        let mut a = app.borrow_mut();
        a.rec_live.set_backing(padded);
        a.rec_play_total_s = layout.total_s;
        a.rec_layout = Some(layout.clone());
        if let Some(ref rst) = a.rec_reset_btn {
            rst.set_label(&format!("Start {:.2}s ↺", lp.recording_start_s));
        }
        refresh_rec_controls(&a);
    }
    if let Some(wf) = wf_opt {
        wf.set_flags(show_rf, show_ci, is_live);
        wf.set_waveform(
            peaks,
            layout.total_s,
            layout.entry_s,
            layout.prefix_s,
            layout.countin_times.clone(),
            layout.riff_beat_times.clone(),
        );
    }
}

pub(super) fn request_rec_mix_decode(app: &Rc<RefCell<App>>, mix_mode: &str, keep_status: bool) {
    let (decode_gen, slot, song_opt, cached_opt, emit_opt) = {
        let mut a = app.borrow_mut();
        let Some(slot) = a.active_rec_loop() else {
            return;
        };
        a.rec_decode_gen = a.rec_decode_gen.wrapping_add(1);
        let decode_gen = a.rec_decode_gen;
        let cache_key = (slot.key.clone(), mix_mode.to_string());
        let cached = a.rec_raw_backing_cache.get(&cache_key).cloned();
        (
            decode_gen,
            slot,
            a.setup_session.song().cloned(),
            cached,
            a.rec_emit.clone(),
        )
    };

    if let Some((raw, _peaks)) = cached_opt {
        rebuild_rec_layout_from_raw(app, raw, None);
        return;
    }

    let flac_path_opt = song_opt
        .as_ref()
        .and_then(|s| s.tracks.get(mix_mode).or_else(|| s.tracks.get("full")))
        .map(PathBuf::from);
    let mode_s = mix_mode.to_string();
    let Some(emit) = emit_opt else {
        return;
    };

    if !keep_status {
        let mut a = app.borrow_mut();
        set_rec_status(
            &mut a,
            format!("Loading {} mix…", song_catalog::track_title(mix_mode)),
        );
    }

    std::thread::spawn(move || {
        let res: Result<Vec<f32>, String> = match (slot.song_start_s, flac_path_opt) {
            (Some(ss), Some(fp)) if fp.is_file() => {
                rec_audio::load_flac_window_stereo_f32(&fp, ss, slot.duration_s)
            }
            _ => match slot.backing_wav {
                Some(ref wp) if wp.is_file() => rec_audio::load_wav_stereo_f32(wp),
                _ => Err(
                    "No FLAC Audio Mix or backing WAV available for this recording loop."
                        .to_string(),
                ),
            },
        };
        match res {
            Ok(raw) => {
                let peaks = rec_audio::compute_waveform_bins(&raw, 3600);
                emit(RecEngineEvent::MixDecoded {
                    slot_key: slot.key,
                    mix_mode: mode_s,
                    decode_gen,
                    backing: Arc::new(raw),
                    peaks,
                });
            }
            Err(e) => {
                emit(RecEngineEvent::MixDecodeError {
                    slot_key: slot.key,
                    mix_mode: mode_s,
                    decode_gen,
                    error: e,
                });
            }
        }
    });
}

pub(super) fn load_rec_slots_for_song(app: &Rc<RefCell<App>>, explicit_dir: Option<PathBuf>) {
    let (has_loops, mix_mode) = {
        let mut a = app.borrow_mut();
        if explicit_dir.is_some() {
            a.rec_explicit_dir = explicit_dir.clone();
        }
        if a.setup_session.song().is_none() {
            return;
        }
        if a.tab_score.is_none() {
            load_song_tabs_state(&mut a, false);
        }
        let max_sc = rec_seed_max_scenes(
            a.setup_session.active_setup().is_preset_set(),
            a.setup_session
                .active_setup()
                .primary_preset_uuid()
                .unwrap_or(""),
            a.active_scene_capacity(),
        );
        let Some(seed) = a.setup_session.build_recording_seed_input(
            &a.tab_slots,
            a.loop_range,
            max_sc,
            a.rec_explicit_dir.clone(),
        ) else {
            return;
        };
        a.rec_slot_idx = 0;
        a.rec_layout = None;
        a.rec_raw_backing_cache.clear();
        a.rec_decode_gen = a.rec_decode_gen.wrapping_add(1);
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        match RecordingSession::open(seed) {
            Ok(session) => {
                let has_loops = !session.loops().is_empty();
                a.rec_session = Some(session);
                if !has_loops {
                    set_rec_status(&mut a, "Ready");
                }
                refresh_rec_controls(&a);
                (has_loops, a.cur_mode.clone())
            }
            Err(e) => {
                a.rec_session = None;
                if let Some(ref wf) = a.rec_waveform {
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
                report_rec_error(&mut a, "failed to open recording session", &e);
                refresh_rec_controls(&a);
                (false, a.cur_mode.clone())
            }
        }
    };
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
    if has_loops {
        request_rec_mix_decode(app, &mix_mode, false);
    }
}

pub(super) fn select_rec_slot(app: &Rc<RefCell<App>>, idx: usize) {
    select_rec_slot_inner(app, idx, false);
}

pub(super) fn select_rec_slot_inner(app: &Rc<RefCell<App>>, idx: usize, preserve_status: bool) {
    let (send_sc, mix_mode) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let Some(lp) = a.rec_session.as_ref().and_then(|s| s.loop_at(idx)) else {
            return;
        };
        a.rec_preview.stop();
        a.rec_slot_idx = idx;
        a.rec_layout = None;
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        let sc_num = lp.target_scene;
        let send_sc = if a.setup_session.auto_switch()
            && !matches!(a.setup_session.active_setup(), ActiveSetup::NoPreset)
        {
            let plan = a.setup_session.select_scene_manual(sc_num);
            refresh_scene_btns(&a);
            Some((sc_num, plan.midi_switch))
        } else {
            None
        };
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        if let Some(ref wf) = a.rec_waveform {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        (send_sc, a.cur_mode.clone())
    };
    if let Some((sc, target_opt)) = send_sc {
        dispatch_scene_midi(sc, target_opt);
    }
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
    request_rec_mix_decode(app, &mix_mode, preserve_status);
}

pub(super) fn apply_rec_slot_window(app: &Rc<RefCell<App>>, new_start: f64, new_end: f64) {
    let (changed, keep_status, mix_mode) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let max_dur = a.setup_session.song().map(|s| s.duration).unwrap_or(0.0);
        let idx = a.rec_slot_idx;
        let Some(session) = a.rec_session.clone() else {
            return;
        };
        let Some(lp) = session.loop_at(idx) else {
            return;
        };
        let prev_start = lp.song_start_s;
        let prev_dur = lp.duration_s;
        match session.update_window(&lp.key, new_start, new_end, max_dur) {
            Ok(true) => {
                a.rec_raw_backing_cache.retain(|(k, _), _| k != &lp.key);
                if let Some(ref tl) = a.timeline {
                    tl.queue_draw();
                }
                (true, false, a.cur_mode.clone())
            }
            Ok(false) => (false, false, a.cur_mode.clone()),
            Err(e) => {
                report_rec_error(&mut a, "failed to save recording loop window", &e);
                let committed = session
                    .loop_at(idx)
                    .map(|after| after.song_start_s != prev_start || after.duration_s != prev_dur)
                    .unwrap_or(false);
                if committed {
                    a.rec_raw_backing_cache.retain(|(k, _), _| k != &lp.key);
                    if let Some(ref tl) = a.timeline {
                        tl.queue_draw();
                    }
                }
                (committed, true, a.cur_mode.clone())
            }
        }
    };
    sync_rec_slot_entries(app);
    if changed {
        refresh_rec_tabs(app);
        request_rec_mix_decode(app, &mix_mode, keep_status);
    }
}

pub(super) fn rebuild_rec_takes(app: &Rc<RefCell<App>>) {
    let (box_opt, session_opt, slot_key, is_live, prev_id) = {
        let a = app.borrow();
        let sk = a.active_rec_loop().map(|l| l.key).unwrap_or_default();
        (
            a.rec_takes_box.clone(),
            a.rec_session.clone(),
            sk,
            a.rec_engine.is_running(),
            a.rec_preview.playing_id(),
        )
    };
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    let Some(session) = session_opt else {
        return;
    };
    let entry = session.loop_takes(&slot_key);
    if entry.takes.is_empty() {
        let empty = Label::builder()
            .label("No completed takes yet — hit Record Loop to capture dry DI takes.")
            .xalign(0.0)
            .build();
        empty.add_css_class("edit-empty");
        bx.append(&empty);
        return;
    }

    for take in entry.takes.iter().rev() {
        let is_main = entry.main_take.as_deref() == Some(take.id.as_str());
        let is_playing = prev_id.as_deref() == Some(take.id.as_str());

        let row = gtk4::Box::new(Orientation::Horizontal, 8);
        row.add_css_class("rec-take-row");
        if is_main {
            row.add_css_class("take-main");
        }

        let info = gtk4::Box::new(Orientation::Vertical, 1);
        info.set_hexpand(true);
        let top = gtk4::Box::new(Orientation::Horizontal, 6);
        let title = Label::builder()
            .label(take.id.replace('_', " ").to_uppercase())
            .xalign(0.0)
            .build();
        title.add_css_class("rec-take-title");
        top.append(&title);
        if is_main {
            let mb = Label::new(Some("★ MAIN TAKE"));
            mb.add_css_class("rec-main-badge");
            top.append(&mb);
        }
        if take.clips > 0 {
            let cb = Label::new(Some(&format!("{} CLIP", take.clips)));
            cb.add_css_class("rec-clip-badge");
            top.append(&cb);
        }
        info.append(&top);

        let meta = Label::builder()
            .label(format!(
                "{:.1}s  ·  peak {:.1} dBFS  ·  rms {:.1} dBFS  ·  {}",
                take.duration, take.peak_dbfs, take.act_rms_dbfs, take.created_at
            ))
            .xalign(0.0)
            .build();
        meta.add_css_class("rec-take-meta");
        info.append(&meta);
        row.append(&info);

        let play_b = Button::with_label(if is_playing { "■" } else { "▶" });
        play_b.add_css_class("rec-take-btn");
        if is_playing {
            play_b.add_css_class("take-playing");
        }
        play_b.set_focusable(false);
        play_b.set_focus_on_click(false);
        play_b.set_sensitive(!is_live);
        let app_pl = app.clone();
        let take_pl = take.clone();
        play_b.connect_clicked(move |_| {
            toggle_play_take(&app_pl, &take_pl);
        });
        row.append(&play_b);

        if !is_main {
            let use_b = Button::with_label("Use");
            use_b.add_css_class("rec-take-btn");
            use_b.set_focusable(false);
            use_b.set_focus_on_click(false);
            use_b.set_sensitive(!is_live);
            let app_u = app.clone();
            let sk_u = slot_key.clone();
            let tid_u = take.id.clone();
            use_b.connect_clicked(move |_| {
                let s_opt = app_u.borrow().rec_session.clone();
                if let Some(s) = s_opt
                    && let Err(e) = s.set_main_take(&sk_u, &tid_u)
                {
                    report_rec_error(&mut app_u.borrow_mut(), "failed to set main take", &e);
                }
                rebuild_rec_slot_pills(&app_u);
                rebuild_rec_takes(&app_u);
            });
            row.append(&use_b);
        }

        let del_b = Button::with_label("✕");
        del_b.add_css_class("rec-take-btn");
        del_b.add_css_class("rec-take-del");
        del_b.set_focusable(false);
        del_b.set_focus_on_click(false);
        del_b.set_sensitive(!is_live);
        let app_d = app.clone();
        let sk_d = slot_key.clone();
        let tid_d = take.id.clone();
        del_b.connect_clicked(move |_| {
            let (s_opt, stop_prev) = {
                let a = app_d.borrow();
                (
                    a.rec_session.clone(),
                    a.rec_preview.playing_id().as_deref() == Some(tid_d.as_str()),
                )
            };
            if stop_prev {
                app_d.borrow().rec_preview.stop();
            }
            if let Some(s) = s_opt
                && let Err(e) = s.delete_take(&sk_d, &tid_d)
            {
                report_rec_error(&mut app_d.borrow_mut(), "failed to delete take", &e);
            }
            rebuild_rec_slot_pills(&app_d);
            rebuild_rec_takes(&app_d);
        });
        row.append(&del_b);

        bx.append(&row);
    }
}

pub(super) fn toggle_play_take(app: &Rc<RefCell<App>>, take: &rec_store::TakeRecord) {
    let (already, live, mix_backing, layout_opt, preview, emit_opt) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let already = a.rec_preview.playing_id().as_deref() == Some(take.id.as_str());
        if already {
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecordingPreview);
        } else {
            let (plan, _) = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::StartRecordingPreview { has_layout: true },
            );
            if plan.rejected_reason.is_some() {
                return;
            }
        }
        (
            already,
            a.rec_live.clone(),
            a.rec_mix_backing_preview,
            a.rec_layout.clone(),
            a.rec_preview.clone(),
            a.rec_emit.clone(),
        )
    };
    if already {
        {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            a.rec_anim_active = false;
            if let Some(ref wf) = a.rec_waveform {
                wf.set_playhead(None, WaveformPlayMode::Idle);
            }
        }
        rebuild_rec_takes(app);
        return;
    }
    let mono = match rec_audio::load_mono_f32(std::path::Path::new(&take.f32_path)) {
        Ok(m) => Arc::new(m),
        Err(e) => {
            set_rec_status(&mut app.borrow_mut(), format!("Preview error: {}", e));
            return;
        }
    };
    let Some(emit) = emit_opt else {
        return;
    };
    // Align take preview using this take's own saved backing_offset_s + current prefix_s
    let prefix_s = layout_opt.as_ref().map(|l| l.prefix_s).unwrap_or(0.0);
    let total_s = layout_opt
        .as_ref()
        .map(|l| l.total_s)
        .unwrap_or(take.duration);
    let offset_frame =
        ((take.backing_offset_s + prefix_s).max(0.0) * rec_audio::SR as f64).round() as usize;

    {
        let mut a = app.borrow_mut();
        a.rec_play_pos_s = Some(offset_frame as f64 / rec_audio::SR as f64);
        a.rec_play_pos_mono = Some(Instant::now());
        a.rec_play_total_s = total_s;
        a.rec_play_mode = WaveformPlayMode::Preview;
        set_rec_status(&mut a, format!("Playing {}…", take.id));
    }
    preview.play_take_live(
        take.id.clone(),
        mono,
        offset_frame,
        mix_backing,
        live,
        total_s,
        move |ev| emit(ev),
    );
    rebuild_rec_takes(app);
    ensure_rec_anim(app);
}

pub(super) fn start_rec_backing_live(app: &Rc<RefCell<App>>) {
    let (layout_opt, live, preview, emit_opt) = {
        let a = app.borrow();
        (
            a.rec_layout.clone(),
            a.rec_live.clone(),
            a.rec_preview.clone(),
            a.rec_emit.clone(),
        )
    };
    let (Some(layout), Some(emit)) = (layout_opt, emit_opt) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        a.rec_play_pos_s = Some(0.0);
        a.rec_play_pos_mono = Some(Instant::now());
        a.rec_play_total_s = layout.total_s;
        a.rec_play_mode = WaveformPlayMode::Preview;
        set_rec_status(&mut a, "Previewing backing…");
    }
    preview.play_backing_live("__backing__".to_string(), layout, live, move |ev| emit(ev));
    {
        let a = app.borrow();
        refresh_rec_controls(&a);
    }
    ensure_rec_anim(app);
}

pub(super) fn toggle_rec_backing(app: &Rc<RefCell<App>>) {
    let (already, has_layout) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let already = a.rec_preview.playing_id().as_deref() == Some("__backing__");
        let has_layout = a.rec_layout.is_some();
        if already {
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecordingPreview);
        } else {
            let (plan, _) = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::StartRecordingPreview { has_layout },
            );
            if plan.rejected_reason.is_some() {
                return;
            }
        }
        (already, has_layout)
    };
    if already {
        let mut a = app.borrow_mut();
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        a.rec_anim_active = false;
        if let Some(ref wf) = a.rec_waveform {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        refresh_rec_controls(&a);
        return;
    }
    if !has_layout {
        return;
    }
    start_rec_backing_live(app);
}

pub(super) fn start_rec_capture_live(app: &Rc<RefCell<App>>) {
    let (idx, layout_opt, live, session_opt, port, emit_opt, preview) = {
        let a = app.borrow();
        (
            a.rec_slot_idx,
            a.rec_layout.clone(),
            a.rec_live.clone(),
            a.rec_session.clone(),
            a.rec_input_port.clone(),
            a.rec_emit.clone(),
            a.rec_preview.clone(),
        )
    };
    preview.stop();
    let (Some(layout), Some(session), Some(emit)) = (layout_opt, session_opt, emit_opt) else {
        return;
    };
    if let Err(e) = session.ensure_persisted() {
        report_rec_error(
            &mut app.borrow_mut(),
            "failed to persist recording session before recording",
            &e,
        );
        return;
    }
    let Some(recording_loop) = session.loop_at(idx) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        set_rec_status(&mut a, "Connecting PipeWire DI input…");
        a.rec_play_pos_s = Some(0.0);
        a.rec_play_pos_mono = Some(Instant::now());
        a.rec_play_total_s = layout.total_s;
        a.rec_play_mode = WaveformPlayMode::Recording;
        refresh_rec_controls(&a);
    }
    let close_plan = app.borrow_mut().dropdowns.on_recording_started();
    execute_dropdown_plan(app, close_plan);
    let engine = app.borrow().rec_engine.clone();
    engine.start(recording_loop, layout, live, session, port, move |ev| {
        emit(ev)
    });
}

pub(super) fn toggle_rec_record(app: &Rc<RefCell<App>>) {
    let running = app.borrow().rec_engine.is_running();
    if running {
        let _ = dispatch_playback(app, PlaybackIntent::StopRecordingCapture);
        set_rec_status(&mut app.borrow_mut(), "Stopping… (discarding partial loop)");
        return;
    }
    let allowed = {
        let mut a = app.borrow_mut();
        let has_layout = a.rec_layout.is_some();
        let has_loop = a
            .rec_session
            .as_ref()
            .and_then(|s| s.loop_at(a.rec_slot_idx))
            .is_some();
        let (plan, _) = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StartRecordingCapture {
                has_layout,
                has_loop,
            },
        );
        plan.rejected_reason.is_none()
    };
    if allowed {
        start_rec_capture_live(app);
    }
}

pub(super) fn ensure_rec_anim(app: &Rc<RefCell<App>>) {
    let widget_opt = {
        let mut a = app.borrow_mut();
        if a.rec_anim_active {
            return;
        }
        a.rec_anim_active = true;
        a.rec_waveform.as_ref().map(|w| w.widget())
    };
    if let Some(widget) = widget_opt {
        let app_c = app.clone();
        widget.add_tick_callback(move |_w, _fc| {
            let mut a = app_c.borrow_mut();
            let active = a.rec_open
                && (a.rec_engine.is_running() || a.rec_preview.playing_id().is_some())
                && a.win.is_visible();
            if !active {
                a.rec_anim_active = false;
                return ControlFlow::Break;
            }
            if let (Some(base), Some(mono)) = (a.rec_play_pos_s, a.rec_play_pos_mono) {
                let mut pos = base + mono.elapsed().as_secs_f64().clamp(0.0, 0.25);
                if a.rec_play_total_s > 0.0 {
                    pos = pos.clamp(0.0, a.rec_play_total_s);
                }
                let mode = a.rec_play_mode;
                if let Some(ref wf) = a.rec_waveform {
                    wf.set_playhead(Some(pos), mode);
                }
                // Drive compact Recording Tabs playhead if loop has a song_start_s
                if let (Some(lp), Some(layout), Some(rtc)) = (
                    a.active_rec_loop(),
                    a.rec_layout.as_ref(),
                    a.rec_tab_canvas.as_ref(),
                ) && let Some(ss) = lp.song_start_s
                {
                    let song_pos = ss + (pos - layout.prefix_s).max(0.0);
                    rtc.set_state(song_pos);
                }
            }
            ControlFlow::Continue
        });
    }
}

pub(super) fn handle_rec_event(app: &Rc<RefCell<App>>, ev: RecEngineEvent) {
    match ev {
        RecEngineEvent::RecordingStarted {
            slot_key: _,
            total_s,
            entry_s: _,
        } => {
            {
                let mut a = app.borrow_mut();
                a.rec_failed_saves = 0;
                a.rec_last_save_error = None;
                a.rec_play_pos_s = Some(0.0);
                a.rec_play_pos_mono = Some(Instant::now());
                a.rec_play_total_s = total_s;
                a.rec_play_mode = WaveformPlayMode::Recording;
                set_rec_status(&mut a, "Recording loop 1 — Count-In…");
                refresh_rec_controls(&a);
            }
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
            ensure_rec_anim(app);
        }
        RecEngineEvent::RecordingProgress {
            loop_num,
            pos_s,
            total_s,
            entry_s,
            peak_dbfs,
            rms_dbfs: _,
        } => {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = Some(pos_s);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Recording;
            a.rec_di_peak_dbfs = peak_dbfs;
            update_rec_meter(&a, peak_dbfs);
            let mut msg = if pos_s < entry_s {
                format!(
                    "Loop {} · Count-In {:.1}s · DI {:.1} dBFS",
                    loop_num,
                    (entry_s - pos_s).max(0.0),
                    peak_dbfs
                )
            } else {
                format!(
                    "Loop {} · REC {:.1}/{:.1}s · DI {:.1} dBFS",
                    loop_num,
                    pos_s - entry_s,
                    (total_s - entry_s).max(0.0),
                    peak_dbfs
                )
            };
            msg.push_str(&crate::rec_engine::format_failed_saves_suffix(
                a.rec_failed_saves,
                a.rec_last_save_error.as_deref(),
            ));
            set_rec_status(&mut a, msg);
        }
        RecEngineEvent::TakeSaved {
            slot_key: _,
            take,
            count_in_session,
        } => {
            set_rec_status(
                &mut app.borrow_mut(),
                format!(
                    "Saved {} (#{} this session) — peak {:.1} dBFS",
                    take.id, count_in_session, take.peak_dbfs
                ),
            );
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecEngineEvent::TakeSaveFailed {
            slot_key: _,
            error,
            failed_in_session,
        } => {
            let mut a = app.borrow_mut();
            a.rec_failed_saves = failed_in_session;
            a.rec_last_save_error = Some(error.clone());
            set_rec_status(
                &mut a,
                format!(
                    "Take save failed (#{} this session): {}",
                    failed_in_session, error
                ),
            );
        }
        RecEngineEvent::RecordingStopped {
            slot_key: _,
            saved,
            failed,
            error,
        } => {
            {
                let mut a = app.borrow_mut();
                let last_save_err = a.rec_last_save_error.take();
                a.rec_failed_saves = 0;
                a.rec_play_pos_s = None;
                a.rec_play_mode = WaveformPlayMode::Idle;
                a.rec_anim_active = false;
                update_rec_meter(&a, -99.0);
                if let Some(ref wf) = a.rec_waveform {
                    wf.set_playhead(None, WaveformPlayMode::Idle);
                }
                let mut stop_msg = crate::rec_engine::format_recording_stopped_status(
                    saved,
                    failed,
                    error.as_deref(),
                );
                if failed > 0
                    && let Some(ref save_err) = last_save_err
                    && !save_err.is_empty()
                {
                    stop_msg = stop_msg.trim_end_matches('.').to_string();
                    stop_msg.push_str(&format!(": {}", save_err));
                }
                set_rec_status(&mut a, stop_msg);
                sync_play_metronome(&a);
                refresh_rec_controls(&a);
            }
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecEngineEvent::PreviewProgress {
            item_id: _,
            pos_s,
            total_s,
        } => {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = Some(pos_s);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Preview;
        }
        RecEngineEvent::PreviewDone { item_id: _ } => {
            {
                let mut a = app.borrow_mut();
                if a.rec_preview.playing_id().is_none() {
                    a.rec_play_pos_s = None;
                    a.rec_play_mode = WaveformPlayMode::Idle;
                    a.rec_anim_active = false;
                    if let Some(ref wf) = a.rec_waveform {
                        wf.set_playhead(None, WaveformPlayMode::Idle);
                    }
                    if !a.rec_engine.is_running() {
                        set_rec_status(&mut a, "Ready");
                    }
                }
                sync_play_metronome(&a);
                refresh_rec_controls(&a);
            }
            rebuild_rec_takes(app);
        }
        RecEngineEvent::MixDecoded {
            slot_key,
            mix_mode,
            decode_gen,
            backing,
            peaks,
        } => {
            let should_apply = {
                let mut a = app.borrow_mut();
                a.rec_raw_backing_cache.insert(
                    (slot_key.clone(), mix_mode.clone()),
                    (backing.clone(), peaks.clone()),
                );
                let cur_slot = a
                    .active_rec_loop()
                    .map(|l| l.key == slot_key)
                    .unwrap_or(false);
                if cur_slot && decode_gen == a.rec_decode_gen {
                    if !a.rec_status_text.starts_with("Error:") {
                        set_rec_status(
                            &mut a,
                            format!("Ready · {} mix", song_catalog::track_title(&mix_mode)),
                        );
                    }
                    true
                } else {
                    false
                }
            };
            if should_apply {
                rebuild_rec_layout_from_raw(app, backing, None);
            }
        }
        RecEngineEvent::MixDecodeError {
            slot_key,
            mix_mode,
            decode_gen,
            error,
        } => {
            let mut a = app.borrow_mut();
            let cur_slot = a
                .active_rec_loop()
                .map(|l| l.key == slot_key)
                .unwrap_or(false);
            if cur_slot && decode_gen == a.rec_decode_gen {
                set_rec_status(
                    &mut a,
                    format!(
                        "{} mix error: {}",
                        song_catalog::track_title(&mix_mode),
                        error
                    ),
                );
                refresh_rec_controls(&a);
            }
        }
    }
}

pub(super) fn set_rec_open(app: &Rc<RefCell<App>>, open: bool) {
    if !open && app.borrow().rec_engine.is_running() {
        return;
    }
    if open {
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        close_other_toolbar_dropdowns(app, None);
        if app.borrow().tabs_open {
            set_tabs_open(app, false);
        }
        {
            let mut a = app.borrow_mut();
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::OpenRecordingDrawer);
            if let Some(ref d) = a.rec_drawer {
                d.set_visible(true);
            }
            refresh_rec_btn(&a);
        }
        load_rec_slots_for_song(app, None);
        let send_sc = {
            let mut a = app.borrow_mut();
            if let Some(ref tl) = a.timeline {
                tl.queue_draw();
            }
            if a.setup_session.auto_switch()
                && !matches!(a.setup_session.active_setup(), ActiveSetup::NoPreset)
            {
                if let Some(sc) = a.active_rec_loop().map(|l| l.target_scene) {
                    let plan = a.setup_session.select_scene_manual(sc);
                    refresh_scene_btns(&a);
                    Some((sc, plan.midi_switch))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((sc, target_opt)) = send_sc {
            dispatch_scene_midi(sc, target_opt);
        }
        update_window_geometry(app);
    } else {
        stop_nudge_repeat(app);
        let mut a = app.borrow_mut();
        let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::CloseRecordingDrawer);
        a.rec_anim_active = false;
        a.rec_tab_parts_open = false;
        a.rec_explicit_dir = None;
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        if let Some(ref d) = a.rec_drawer {
            d.set_visible(false);
        }
        if let Some(ref pb) = a.rec_tab_parts_box {
            pb.set_visible(false);
        }
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        refresh_rec_btn(&a);
        drop(a);
        update_window_geometry(app);
    }
}

pub(super) fn apply_record_launch_request(app: &Rc<RefCell<App>>, req: RecordLaunchRequest) {
    if app.borrow().rec_engine.is_running() {
        return;
    }
    let switch_info = {
        let a = app.borrow();
        if let Some(ref slug) = req.slug {
            let same = a
                .setup_session
                .song()
                .map(|s| s.slug == *slug)
                .unwrap_or(false);
            if !same {
                let ti = a.setup_session.timeline_inst().to_string();
                a.catalog
                    .load_song_by_slug(slug, &BiasLibrary::global().list_presets(), &ti)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(song) = switch_info {
        render_song_info(app, song, true, false, false);
    }
    // Default Audio Mix to no_<instrument> when launched via --record
    let preferred_mode = {
        let mut a = app.borrow_mut();
        if let Some(s) = a.setup_session.song() {
            let no_inst = format!("no_{}", a.setup_session.timeline_inst());
            if s.tracks.contains_key(&no_inst) {
                a.cur_mode = no_inst.clone();
                a.player.set_mode(&no_inst);
                refresh_player_widgets(&a);
                Some(no_inst)
            } else {
                None
            }
        } else {
            None
        }
    };
    let _ = preferred_mode;
    app.borrow_mut().rec_explicit_dir = req.explicit_dir.clone();
    set_rec_open(app, true);
    app.borrow().win.present();
}

pub(super) fn start_ctl_ipc_listener(on_req: impl Fn(RecordLaunchRequest) + Send + 'static) {
    let sock_path = ctl_sock_path();
    let _ = fs::remove_file(&sock_path);
    let Ok(listener) = UnixListener::bind(&sock_path) else {
        return;
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok()
                && !line.trim().is_empty()
                && let Ok(v) = serde_json::from_str::<Value>(&line)
                && v.get("cmd").and_then(|c| c.as_str()) == Some("record")
            {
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
                on_req(RecordLaunchRequest { slug, explicit_dir });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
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

        let mk_loop = |num: i32, target_scene: i32, name: &str| rec_store::RecordingLoop {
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
        };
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
        assert_eq!(empty_meta.group_css_class, None);
        assert!(empty_meta.tooltip.contains("skipped"));

        let grp_done = build_rec_pill_meta(&loops, 1, true, true, &badges[1]);
        assert_eq!(grp_done.label, "2a ✓");
        assert!(!grp_done.is_empty);
        assert!(grp_done.is_done);
        assert_eq!(grp_done.group_css_class.as_deref(), Some("rec-slot-grp-2"));
        assert!(grp_done.tooltip.contains("Scene 2"));
        assert!(grp_done.tooltip.contains("2a"));
        assert!(grp_done.tooltip.contains("loop 2"));

        let grp_empty = build_rec_pill_meta(&loops, 2, false, false, &badges[2]);
        assert_eq!(grp_empty.label, "2b");
        assert!(grp_empty.is_empty);
        assert_eq!(grp_empty.group_css_class.as_deref(), Some("rec-slot-grp-2"));
        assert!(grp_empty.tooltip.contains("Scene 2"));
        assert!(grp_empty.tooltip.contains("skipped"));
    }
}
