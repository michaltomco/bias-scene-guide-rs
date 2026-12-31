use super::*;

pub(super) fn gtk_halign_for_dropdown(align: DropdownAlign) -> Align {
    match align {
        DropdownAlign::End => Align::End,
        DropdownAlign::Start => Align::Start,
    }
}

pub(super) fn configure_floating_dropdown(
    overlay: &Overlay,
    drawer: &gtk4::Box,
    width: i32,
    align: DropdownAlign,
) {
    kit::add_class(drawer, kit::UiClass::PopoverFrame);
    drawer.set_halign(gtk_halign_for_dropdown(align));
    drawer.set_valign(Align::Start);
    if width > 0 {
        drawer.set_size_request(width, -1);
    }
    drawer.set_visible(false);
    overlay.add_overlay(drawer);
    overlay.set_measure_overlay(drawer, false);
}

pub(super) fn position_floating_dropdown(
    a: &App,
    drawer: &gtk4::Box,
    anchor: &Button,
    align: DropdownAlign,
    scroll: Option<(&ScrolledWindow, i32, i32, i32)>,
) {
    let Some(ov) = a.shell.as_ref().map(|_s| &_s.header.card_overlay) else {
        return;
    };
    let ov_w = if ov.width() > 0 {
        ov.width()
    } else {
        a.size.0.max(320)
    };
    let ov_h = if ov.height() > 0 {
        ov.height()
    } else {
        a.size.1.max(260)
    };
    let nat_w = drawer.measure(Orientation::Horizontal, -1).1;
    let (req_w, _) = drawer.size_request();
    let dropdown_w = if drawer.width() > 0 {
        drawer.width()
    } else if nat_w > 0 {
        nat_w
    } else {
        req_w.max(0)
    };
    let (ax, ay, aw, ah) = if let Some(bounds) = anchor.compute_bounds(ov) {
        (
            bounds.x() as f64,
            bounds.y() as f64,
            bounds.width() as f64,
            bounds.height() as f64,
        )
    } else {
        let aw = anchor.width().max(26) as f64;
        let ah = anchor.height().max(30) as f64;
        let ax = match align {
            DropdownAlign::Start => DROPDOWN_EDGE_PAD as f64,
            DropdownAlign::End => (ov_w as f64 - DROPDOWN_EDGE_PAD as f64 - aw).max(0.0),
        };
        (ax, 40.0, aw, ah)
    };
    let (extra_h, min_h, max_h) = scroll
        .map(|(_, e, mn, mx)| (e, mn, mx))
        .unwrap_or((0, 0, ov_h));
    let pos = compute_floating_dropdown_pos(
        ax, ay, aw, ah, dropdown_w, ov_w, ov_h, extra_h, min_h, max_h, align,
    );
    let halign = gtk_halign_for_dropdown(align);
    if drawer.halign() != halign {
        drawer.set_halign(halign);
    }
    if drawer.margin_start() != pos.margin_start {
        drawer.set_margin_start(pos.margin_start);
    }
    if drawer.margin_end() != pos.margin_end {
        drawer.set_margin_end(pos.margin_end);
    }
    if drawer.margin_top() != pos.margin_top {
        drawer.set_margin_top(pos.margin_top);
    }
    if let Some((sw, _, _, _)) = scroll {
        sw.set_max_content_height(pos.max_height);
    }
}

pub(super) fn toolbar_dropdown_widgets(
    a: &App,
    which: OverlayId,
) -> (Option<Button>, Option<gtk4::Box>) {
    match which {
        OverlayId::Metronome => (
            a.shell.as_ref().map(|_s| _s.transport.metro.btn.clone()),
            a.shell.as_ref().map(|_s| _s.transport.metro.drawer.clone()),
        ),
        OverlayId::Tuner => (
            a.shell.as_ref().map(|_s| _s.drawers.tuner.btn.clone()),
            a.shell.as_ref().map(|_s| _s.drawers.tuner.drawer.clone()),
        ),
        OverlayId::Sound => (
            a.shell
                .as_ref()
                .map(|_s| _s.transport.sound.vol_btn.clone()),
            a.shell.as_ref().map(|_s| _s.transport.sound.drawer.clone()),
        ),
        OverlayId::AudioMix => (
            a.shell.as_ref().map(|_s| _s.transport.mix.btn.clone()),
            a.shell.as_ref().map(|_s| _s.transport.mix.drawer.clone()),
        ),
        OverlayId::BiasSound => (
            a.shell.as_ref().map(|_s| _s.transport.bias.btn.clone()),
            a.shell.as_ref().map(|_s| _s.transport.bias.drawer.clone()),
        ),
        OverlayId::Edit => (
            a.shell.as_ref().map(|_s| _s.transport.edit_btn.clone()),
            a.shell.as_ref().map(|_s| _s.drawers.edit.drawer.clone()),
        ),
        OverlayId::Looper => (
            a.shell.as_ref().map(|_s| _s.transport.loop_btn.clone()),
            a.shell.as_ref().map(|_s| _s.drawers.looper.drawer.clone()),
        ),
        OverlayId::Practice => (
            a.shell
                .as_ref()
                .map(|_s| _s.drawers.practice.rec_btn.clone())
                .or_else(|| a.shell.as_ref().map(|_s| _s.drawers.practice.btn.clone())),
            a.shell
                .as_ref()
                .map(|_s| _s.drawers.practice.drawer.clone()),
        ),
        OverlayId::PracticeHub => (a.licks.hub_btn.clone(), a.licks.hub_drawer.clone()),
        OverlayId::Recall => (a.recall.pill_btn.clone(), a.recall.drawer.clone()),
        OverlayId::AppSettings => (
            a.shell
                .as_ref()
                .map(|_s| _s.header.app_settings_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.header.app_settings_drawer.clone()),
        ),
        OverlayId::InstrumentDetection => (
            a.inst_detect.pill_btn.clone(),
            a.inst_detect.popover.clone(),
        ),
        OverlayId::InstrumentCalibration => (
            None,
            a.inst_detect.cal_sheet.as_ref().map(|s| s.root.clone()),
        ),
        OverlayId::TabSettings => (
            a.shell.as_ref().map(|_s| _s.tabs.settings_btn.clone()),
            a.shell.as_ref().map(|_s| _s.tabs.settings_box.clone()),
        ),
        OverlayId::CompactOverflow => (
            a.shell.as_ref().map(|_s| _s.header.overflow.btn.clone()),
            a.shell.as_ref().map(|_s| _s.header.overflow.drawer.clone()),
        ),
        OverlayId::PlaylistQueue => (
            a.routines.dock_center_btn.clone(),
            a.routines.queue_popover.clone(),
        ),
        OverlayId::RecScenePicker => (
            a.shell
                .as_ref()
                .map(|_s| _s.recording.scene_picker_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.recording.scene_picker_box.clone()),
        ),
        OverlayId::RecTabParts => (
            a.shell.as_ref().map(|_s| _s.recording.tab_part_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.recording.tab_parts_box.clone()),
        ),
        OverlayId::Songs => (
            a.shell.as_ref().map(|_s| _s.header.songs_btn.clone()),
            a.shell.as_ref().map(|_s| _s.drawers.songs.drawer.clone()),
        ),
        OverlayId::BiasPresets => (
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.preset_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.presets_menu.clone()),
        ),
        OverlayId::BiasSinks => (
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.sink_toggle_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.sinks_menu.clone()),
        ),
        OverlayId::TabParts => (
            a.shell.as_ref().map(|_s| _s.tabs.part_toggle_btn.clone()),
            a.shell.as_ref().map(|_s| _s.tabs.parts_menu.clone()),
        ),
        OverlayId::TunerPresets => (
            a.shell
                .as_ref()
                .map(|_s| _s.drawers.tuner.preset_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.drawers.tuner.presets_menu.clone()),
        ),
        OverlayId::SeparateAudioMixes | OverlayId::SessionSummary => (None, None),
    }
}

pub(super) fn floating_submenu_widgets(
    a: &App,
    which: OverlayId,
) -> (
    Option<Button>,
    Option<gtk4::Box>,
    Option<ScrolledWindow>,
    i32,
) {
    let max_h = which.spec().scroll_bounds.map(|(_, mx)| mx).unwrap_or(200);
    match which {
        OverlayId::BiasPresets => (
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.preset_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.presets_menu.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.presets_scroll.clone()),
            max_h,
        ),
        OverlayId::BiasSinks => (
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.sink_toggle_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.sinks_menu.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.transport.bias.sinks_scroll.clone()),
            max_h,
        ),
        OverlayId::TabParts => (
            a.shell.as_ref().map(|_s| _s.tabs.part_toggle_btn.clone()),
            a.shell.as_ref().map(|_s| _s.tabs.parts_menu.clone()),
            a.shell.as_ref().map(|_s| _s.tabs.parts_scroll.clone()),
            max_h,
        ),
        OverlayId::TunerPresets => (
            a.shell
                .as_ref()
                .map(|_s| _s.drawers.tuner.preset_btn.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.drawers.tuner.presets_menu.clone()),
            a.shell
                .as_ref()
                .map(|_s| _s.drawers.tuner.presets_scroll.clone()),
            max_h,
        ),
        _ => (None, None, None, max_h),
    }
}

pub(super) fn find_focused_or_editing_dropdown(
    editing_loop: bool,
    is_drawer_focused: impl Fn(OverlayId) -> bool,
) -> Option<OverlayId> {
    OverlayId::TOOLBAR_POPOVERS
        .iter()
        .copied()
        .filter(|id| id.spec().focus_protected)
        .find(|&id| (id == OverlayId::Looper && editing_loop) || is_drawer_focused(id))
}

pub(super) fn dropdown_context(a: &App) -> DropdownContext {
    let focused = RootExt::focus(&a.win);
    let focused_ref = focused.as_ref();
    let focused_or_editing_dropdown =
        find_focused_or_editing_dropdown(a.editing_loop_id.is_some(), |id| {
            let (_, drawer) = toolbar_dropdown_widgets(a, id);
            a.dropdowns.has_open_submenu_for(id)
                || is_descendant(focused_ref, drawer.as_ref().map(|w| w.upcast_ref()))
        });
    DropdownContext {
        external_modal_open: a.dropdowns.is_open(OverlayId::Songs),
        rec_open: a.rec_open(),
        rec_running: a.rec_running(),
        help_mode_active: a.help_ctrl.is_help_mode(),
        hover_dropdowns_disabled: !a.hover_dropdowns,
        focused_or_editing_dropdown,
    }
}

pub(super) fn refresh_toolbar_dropdown_button(a: &App, which: OverlayId) {
    match which {
        OverlayId::Sound => refresh_sound_btn_style(a),
        OverlayId::AudioMix => refresh_mix_btn(a),
        OverlayId::BiasSound => refresh_bias_btn(a),
        OverlayId::Metronome => refresh_metro_dropdown_widgets(a),
        OverlayId::Tuner => refresh_tuner_btn(a),
        OverlayId::Edit => refresh_edit_btn(a),
        OverlayId::Looper => refresh_loop_btn(a),
        OverlayId::Practice => refresh_practice_toolbar_btn(a),
        OverlayId::PracticeHub => refresh_practice_hub_btn(a),
        OverlayId::Recall => refresh_recall_btn(a),
        OverlayId::AppSettings => refresh_app_settings_btn(a),
        OverlayId::InstrumentDetection => {
            if let Some(btn) = a.inst_detect.pill_btn.as_ref() {
                kit::set_state(
                    btn,
                    kit::UiState::Open,
                    a.dropdowns.is_pinned(OverlayId::InstrumentDetection),
                );
            }
        }
        OverlayId::TabSettings => refresh_tab_settings_btn(a),
        OverlayId::Songs => {
            if let Some(btn) = a.shell.as_ref().map(|_s| &_s.header.songs_btn) {
                kit::set_state(
                    btn,
                    kit::UiState::Open,
                    a.dropdowns.is_open(OverlayId::Songs),
                );
            }
        }
        OverlayId::CompactOverflow => {
            let open = a.dropdowns.is_open(OverlayId::CompactOverflow);
            if let Some(btn) = a.shell.as_ref().map(|_s| &_s.header.overflow.btn) {
                kit::set_state(btn, kit::UiState::Active, open);
            }
            if let Some(ic) = a.shell.as_ref().map(|_s| &_s.header.overflow.icon) {
                ic.set_active(open);
            }
        }
        OverlayId::PlaylistQueue
        | OverlayId::RecScenePicker
        | OverlayId::RecTabParts
        | OverlayId::SeparateAudioMixes
        | OverlayId::SessionSummary
        | OverlayId::InstrumentCalibration
        | OverlayId::BiasPresets
        | OverlayId::BiasSinks
        | OverlayId::TabParts
        | OverlayId::TunerPresets => {}
    }
}

pub(super) fn run_dropdown_on_close(app: &Rc<RefCell<App>>, which: OverlayId) {
    match which {
        OverlayId::Edit => {
            stop_nudge_repeat(app);
            let mut a = app.borrow_mut();
            a.edit_picker_row = None;
            set_edit_error(&a, None);
            apply_overlay_visible_borrowed(&a, which, false);
        }
        OverlayId::Looper => {
            stop_nudge_repeat(app);
            let pending_rename = {
                let mut a = app.borrow_mut();
                a.editing_loop_entry.take().and_then(|ent| {
                    a.editing_loop_id
                        .take()
                        .map(|id| (id, ent.text().to_string()))
                })
            };
            if let Some((id, txt)) = pending_rename {
                rename_saved_loop(app, &id, &txt);
            } else {
                let mut a = app.borrow_mut();
                a.editing_loop_id = None;
                a.editing_loop_entry = None;
            }
            apply_overlay_visible(app, which, false);
        }
        OverlayId::Tuner => {
            {
                let mut a = app.borrow_mut();
                a.tuner_tuning_tab = None;
                a.tuner_save_open = false;
                a.tuner_draft_name.clear();
                a.tuner_detector.reset_pending();
                clear_tuner_readout(&mut a);
                a.tuner_engine.stop();
                restore_bias_mute_after_tuner(&mut a);
            }
            apply_overlay_visible(app, which, false);
        }
        OverlayId::PracticeHub => {
            on_practice_hub_close(app);
            apply_overlay_visible(app, which, false);
        }
        OverlayId::Recall => {
            on_recall_close(app);
            apply_overlay_visible(app, which, false);
        }
        OverlayId::AppSettings => {
            stop_nudge_repeat(app);
            flush_prefs_save(app);
            apply_overlay_visible(app, which, false);
        }
        OverlayId::TabSettings | OverlayId::Metronome => {
            stop_nudge_repeat(app);
            apply_overlay_visible(app, which, false);
        }
        OverlayId::Sound
        | OverlayId::AudioMix
        | OverlayId::BiasSound
        | OverlayId::Practice
        | OverlayId::InstrumentDetection
        | OverlayId::CompactOverflow
        | OverlayId::PlaylistQueue
        | OverlayId::RecScenePicker
        | OverlayId::RecTabParts
        | OverlayId::BiasPresets
        | OverlayId::BiasSinks
        | OverlayId::TabParts
        | OverlayId::TunerPresets => {
            apply_overlay_visible(app, which, false);
        }
        OverlayId::Songs => {
            {
                let mut a = app.borrow_mut();
                clear_songs_sheet_views(&a);
                a.songs_expand = None;
                a.repertoire.on_overlay_closed();
            }
            apply_overlay_visible(app, which, false);
        }
        OverlayId::SeparateAudioMixes => {
            let (host_opt, dw_opt) = {
                let a = app.borrow();
                (
                    a.shell.as_ref().map(|s| s.header.sheet_host.clone()),
                    a.stem_dialog.clone(),
                )
            };
            if let Some(ref dw) = dw_opt {
                cancel_title_fetch_timer(dw);
                dw.auto_title.borrow_mut().cancel_pending_fetch();
            }
            if let Some(host) = host_opt {
                host.dismiss();
            }
        }
        OverlayId::SessionSummary => {
            let ov_opt = {
                let mut a = app.borrow_mut();
                a.routines.summary = None;
                a.routines.adhoc_to_save = None;
                if let Some(ref lbl) = a.routines.summary_error_lbl {
                    lbl.set_text("");
                    lbl.set_visible(false);
                }
                a.routines.summary_overlay.clone()
            };
            if let Some(ov) = ov_opt {
                ov.set_visible(false);
            }
        }
        OverlayId::InstrumentCalibration => {
            let sheet_opt = {
                let mut a = app.borrow_mut();
                if let Some(h) = a.inst_detect.cal_handle.take() {
                    h.cancel();
                }
                a.inst_detect.cal_running = false;
                a.inst_detect.cal_clear_confirm = false;
                a.inst_detect.cal_sheet.clone()
            };
            if let Some(sheet) = sheet_opt {
                sheet.root.set_visible(false);
            }
            refresh_instrument_detection_ui(app);
        }
    }
}

pub(super) fn run_dropdown_on_open(app: &Rc<RefCell<App>>, which: OverlayId) {
    match which {
        OverlayId::Edit => {
            rebuild_edit_rows(app);
            refresh_edit_set_bar(&app.borrow());
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::Looper => {
            {
                let mut a = app.borrow_mut();
                if !a.licks.in_lick_mode() {
                    ensure_song_tabs_loaded(&mut a);
                }
                update_loop_controls(&a);
            }
            rebuild_loop_rows(app);
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::BiasSound => {
            rebuild_bias_presets(app);
            {
                let a = app.borrow();
                a.inst_audio.request_refresh();
                a.bias_route_worker.request_refresh();
            }
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::Metronome => {
            refresh_metro_dropdown_widgets(&app.borrow());
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::Tuner => {
            let start_args = {
                let mut a = app.borrow_mut();
                a.tuner_suppress_unmute.store(true, Ordering::Release);
                clear_tuner_readout(&mut a);
                a.inst_audio.request_refresh();
                (
                    a.tuner_engine.clone(),
                    a.rec_input_port.clone(),
                    a.tuner_emit.clone(),
                )
            };
            if let (engine, port, Some(emit)) = start_args {
                engine.start(port, move |u| emit(u));
            }
            rebuild_tuner_tuning_ui(app);
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::Practice => {
            rebuild_practice_pass_pills(app);
            refresh_practice_ui(&app.borrow());
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::PracticeHub => {
            on_practice_hub_open(app);
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::Recall => {
            on_recall_open(app);
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::TabSettings => {
            refresh_tabs_widgets(app);
            refresh_tabs_sourcing_ui(app);
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::Sound
        | OverlayId::AudioMix
        | OverlayId::AppSettings
        | OverlayId::InstrumentDetection => {
            show_toolbar_dropdown(app, which, true);
        }
        OverlayId::CompactOverflow => {
            let (drawer, stack, anchor) = {
                let a = app.borrow();
                refresh_compact_overflow_widgets(&a);
                (
                    a.shell.as_ref().map(|_s| _s.header.overflow.drawer.clone()),
                    a.shell.as_ref().map(|_s| _s.header.overflow.stack.clone()),
                    a.shell.as_ref().map(|_s| _s.header.overflow.btn.clone()),
                )
            };
            if let Some(d) = drawer {
                if let Some(st) = stack {
                    st.set_visible_child_name("menu");
                }
                if let Some(btn) = anchor {
                    position_floating_dropdown(
                        &app.borrow(),
                        &d,
                        &btn,
                        OverlayId::CompactOverflow.spec().align,
                        None,
                    );
                }
                d.set_visible(true);
            }
        }
        OverlayId::PlaylistQueue => {
            rebuild_playlist_queue_popover(app);
            let qp_opt = {
                let a = app.borrow();
                position_playlist_queue_popover(&a);
                a.routines.queue_popover.clone()
            };
            if let Some(qp) = qp_opt {
                qp.set_visible(true);
            }
        }
        OverlayId::RecScenePicker => {
            apply_overlay_visible(app, which, true);
        }
        OverlayId::RecTabParts => {
            refresh_rec_tabs(app);
        }
        OverlayId::Songs => {
            let drawer = {
                let a = app.borrow();
                refresh_songs_add_btn(&a);
                reposition_songs_drawer(&a);
                sync_songs_sheet_bounds(&a);
                a.shell.as_ref().map(|_s| _s.drawers.songs.drawer.clone())
            };
            if let Some(d) = drawer {
                d.set_visible(true);
            }
        }
        OverlayId::SeparateAudioMixes => {
            let (host_opt, dw_opt) = {
                let a = app.borrow();
                (
                    a.shell.as_ref().map(|_s| _s.header.sheet_host.clone()),
                    a.stem_dialog.clone(),
                )
            };
            if let (Some(host), Some(dw)) = (host_opt, dw_opt) {
                host.present_widget(&dw.root, 480, 48, true, true);
            }
        }
        OverlayId::SessionSummary => {
            let ov_opt = app.borrow().routines.summary_overlay.clone();
            if let Some(ov) = ov_opt {
                ov.set_visible(true);
            }
        }
        OverlayId::InstrumentCalibration => {
            let (sheet_opt, enforce_ch) = {
                let a = app.borrow();
                let enforce_ch = if a.inst_detect.focusrite_auto_inst_air && !a.capture_mode {
                    Some(a.inst_detect.active_channel(&a.rec_input_port))
                } else {
                    None
                };
                (a.inst_detect.cal_sheet.clone(), enforce_ch)
            };
            if let Some(sheet) = sheet_opt {
                sheet.root.set_visible(true);
            }
            if let Some(ch) = enforce_ch {
                app.borrow()
                    .inst_detect
                    .focusrite_worker
                    .request_enforce(ch);
            }
            refresh_instrument_detection_ui(app);
        }
        OverlayId::BiasPresets
        | OverlayId::BiasSinks
        | OverlayId::TabParts
        | OverlayId::TunerPresets => {}
    }
}

fn apply_overlay_visible_borrowed(a: &App, id: OverlayId, visible: bool) {
    if let Some(w) = toolbar_dropdown_widgets(a, id).1 {
        w.set_visible(visible);
    }
}

fn apply_overlay_visible(app: &Rc<RefCell<App>>, id: OverlayId, visible: bool) {
    let widget = {
        let a = app.borrow();
        toolbar_dropdown_widgets(&a, id).1
    };
    if let Some(w) = widget {
        w.set_visible(visible);
    }
}

pub(super) fn execute_dropdown_plan(app: &Rc<RefCell<App>>, plan: DropdownPlan) {
    // 1. Cancel timers.
    if !plan.timers_to_cancel.is_empty() {
        let mut a = app.borrow_mut();
        for id in &plan.timers_to_cancel {
            cancel_hover_timer(&mut a.dropdown_hover_timers[id.index()]);
        }
    }

    // 2. Hide closed child submenus (outside App borrow).
    for sm in &plan.to_close_submenus {
        apply_overlay_visible(app, *sm, false);
    }

    // 3. Run exhaustive on_close teardown hooks and hide closed overlays (outside App borrow).
    for id in plan.to_close {
        run_dropdown_on_close(app, id);
    }

    // 4. Close external tab popups / recording drawer (outside App borrow).
    if plan.close_tab_popups {
        close_tab_popups(app);
    }
    if plan.close_recording && app.borrow().rec_open() {
        set_rec_open(app, false);
    }

    // 5. Sync scrim AFTER any host.dismiss() performed by closed modals.
    let host_opt = app
        .borrow()
        .shell
        .as_ref()
        .map(|_s| _s.header.sheet_host.clone());
    if let Some(host) = host_opt {
        host.set_scrim(plan.scrim_visible, plan.scrim_dismisses);
    }

    // 6. Refresh content, position, and show newly opened overlay / submenu.
    if let Some(id) = plan.to_open {
        run_dropdown_on_open(app, id);
    }
    if let Some(sm) = plan.to_open_submenu {
        apply_overlay_visible(app, sm, true);
        {
            let a = app.borrow();
            let (btn_opt, menu_opt, scroll_opt, max_h) = floating_submenu_widgets(&a, sm);
            if let (Some(btn), Some(menu)) = (btn_opt, menu_opt) {
                position_floating_submenu(
                    &a,
                    sm,
                    &menu,
                    &btn,
                    scroll_opt.as_ref().map(|s| (s, max_h)),
                );
            }
        }
        let app_rp = app.clone();
        glib::idle_add_local_once(move || {
            let a = app_rp.borrow();
            let (btn_opt, menu_opt, scroll_opt, max_h) = floating_submenu_widgets(&a, sm);
            if let (Some(btn), Some(menu)) = (btn_opt, menu_opt)
                && a.dropdowns.is_open(sm)
            {
                position_floating_submenu(
                    &a,
                    sm,
                    &menu,
                    &btn,
                    scroll_opt.as_ref().map(|s| (s, max_h)),
                );
            }
        });
    }

    // 7. Refresh affected toolbar button styles.
    if !plan.refresh_buttons.is_empty() {
        let a = app.borrow();
        for id in &plan.refresh_buttons {
            refresh_toolbar_dropdown_button(&a, *id);
        }
    }

    // 8. Start hover-close timers.
    for id in plan.timers_to_start {
        let app_t = app.clone();
        let tid = glib::timeout_add_local_once(
            std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
            move || {
                let fire_plan = {
                    let mut a = app_t.borrow_mut();
                    a.dropdown_hover_timers[id.index()] = None;
                    let ctx = dropdown_context(&a);
                    a.dropdowns.on_hover_timer_fire(id, ctx)
                };
                execute_dropdown_plan(&app_t, fire_plan);
            },
        );
        let prev = {
            let mut a = app.borrow_mut();
            a.dropdown_hover_timers[id.index()].replace(tid)
        };
        if let Some(old_tid) = prev {
            old_tid.remove();
        }
    }

    // 9. Clear focus if it remains inside a closed dropdown (NEVER hold App borrow across set_focus).
    for id in plan.clear_focus_if_inside {
        let win_to_clear = {
            let a = app.borrow();
            let drawer = toolbar_dropdown_widgets(&a, id).1;
            if is_descendant(
                RootExt::focus(&a.win).as_ref(),
                drawer.as_ref().map(|w| w.upcast_ref()),
            ) {
                Some(a.win.clone())
            } else {
                None
            }
        };
        if let Some(win) = win_to_clear {
            RootExt::set_focus(&win, None::<&Widget>);
        }
    }
}

pub(super) fn refresh_compact_overflow_widgets(a: &App) {
    if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.header.overflow.tr_lbl) {
        lbl.set_text(&format_transpose_semitones(a.player().transpose()));
    }
    let met_on = a.pb().metronome_enabled;
    if let Some((btn, icon)) = a.shell.as_ref().map(|_s| &_s.header.overflow.met_toggle) {
        kit::set_state(btn, kit::UiState::Active, met_on);
        icon.queue_draw();
    }
    for (sound, btn, icon) in a
        .shell
        .as_ref()
        .into_iter()
        .flat_map(|_s| _s.header.overflow.met_sound_btns.iter())
    {
        kit::set_state(btn, kit::UiState::Active, *sound == a.metronome_sound);
        icon.queue_draw();
    }
    let vol = a.metronome_volume.clamp(0, 100);
    if let Some(sc) = a.shell.as_ref().map(|_s| &_s.header.overflow.met_scale)
        && (sc.value() - vol as f64).abs() > 0.5
    {
        sc.set_value(vol as f64);
    }
    if let Some(pct) = a.shell.as_ref().map(|_s| &_s.header.overflow.met_pct) {
        pct.set_text(&format!("{vol}%"));
    }
}

pub(super) fn set_compact_overflow_open(app: &Rc<RefCell<App>>, open: bool) {
    let plan = {
        let mut a = app.borrow_mut();
        if open {
            let ctx = dropdown_context(&a);
            a.dropdowns.open_overlay(OverlayId::CompactOverflow, ctx)
        } else {
            a.dropdowns.close_overlay(OverlayId::CompactOverflow)
        }
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn set_toolbar_dropdown_open(app: &Rc<RefCell<App>>, which: OverlayId, open: bool) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.set_open(which, open, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn click_toggle_toolbar_dropdown(app: &Rc<RefCell<App>>, which: OverlayId) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.on_click_toggle_pin(which, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn hover_enter_toolbar_dropdown(app: &Rc<RefCell<App>>, which: OverlayId) {
    let plan = {
        let Ok(mut a) = app.try_borrow_mut() else {
            let app_c = app.clone();
            glib::idle_add_local_once(move || hover_enter_toolbar_dropdown(&app_c, which));
            return;
        };
        let ctx = dropdown_context(&a);
        a.dropdowns.on_hover_enter_btn(which, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn hover_leave_btn_toolbar_dropdown(app: &Rc<RefCell<App>>, which: OverlayId) {
    let plan = {
        let Ok(mut a) = app.try_borrow_mut() else {
            let app_c = app.clone();
            glib::idle_add_local_once(move || hover_leave_btn_toolbar_dropdown(&app_c, which));
            return;
        };
        let ctx = dropdown_context(&a);
        a.dropdowns.on_hover_leave_btn(which, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn hover_enter_drawer_toolbar_dropdown(app: &Rc<RefCell<App>>, which: OverlayId) {
    let plan = {
        let Ok(mut a) = app.try_borrow_mut() else {
            let app_c = app.clone();
            glib::idle_add_local_once(move || hover_enter_drawer_toolbar_dropdown(&app_c, which));
            return;
        };
        a.dropdowns.on_hover_enter_drawer(which)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn hover_leave_drawer_toolbar_dropdown(app: &Rc<RefCell<App>>, which: OverlayId) {
    let plan = {
        let Ok(mut a) = app.try_borrow_mut() else {
            let app_c = app.clone();
            glib::idle_add_local_once(move || hover_leave_drawer_toolbar_dropdown(&app_c, which));
            return;
        };
        let ctx = dropdown_context(&a);
        a.dropdowns.on_hover_leave_drawer(which, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn notify_dropdown_focus_leave(app: &Rc<RefCell<App>>, which: OverlayId) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.on_focus_leave(which, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn wire_toolbar_dropdown_motion(
    app: &Rc<RefCell<App>>,
    which: OverlayId,
    btn: &Button,
    drawer: &gtk4::Box,
) {
    let btn_motion = EventControllerMotion::new();
    let app_be = app.clone();
    btn_motion.connect_enter(move |_c, _x, _y| hover_enter_toolbar_dropdown(&app_be, which));
    let app_bl = app.clone();
    btn_motion.connect_leave(move |_c| hover_leave_btn_toolbar_dropdown(&app_bl, which));
    btn.add_controller(btn_motion);

    let drawer_motion = EventControllerMotion::new();
    let app_de = app.clone();
    drawer_motion
        .connect_enter(move |_c, _x, _y| hover_enter_drawer_toolbar_dropdown(&app_de, which));
    let app_dl = app.clone();
    drawer_motion.connect_leave(move |_c| hover_leave_drawer_toolbar_dropdown(&app_dl, which));
    drawer.add_controller(drawer_motion);
}

pub(super) fn should_commit_edit_marker_focus_leave(
    edit_open: bool,
    active_song_slug: Option<&str>,
    orig_song_slug: &str,
    current_marker: Option<&Marker>,
    orig_time: f64,
    orig_scene: i32,
) -> bool {
    edit_open
        && active_song_slug == Some(orig_song_slug)
        && current_marker
            .is_some_and(|m| (m.time - orig_time).abs() < 1e-6 && m.scene == orig_scene)
}

pub(super) fn should_commit_transpose_focus_leave(
    sound_open: bool,
    active_song_slug: Option<&str>,
    orig_song_slug: &str,
) -> bool {
    sound_open && active_song_slug == Some(orig_song_slug)
}

pub(super) fn connect_dropdown_entry_focus_leave<F>(
    entry: &Entry,
    app: &Rc<RefCell<App>>,
    which: OverlayId,
    commit: F,
) where
    F: Fn(&Rc<RefCell<App>>, &str) + 'static,
{
    let fctrl = EventControllerFocus::new();
    let app_f = app.clone();
    let ent_f = entry.clone();
    let commit = Rc::new(commit);
    fctrl.connect_leave(move |_| {
        let txt = ent_f.text().to_string();
        let app_c = app_f.clone();
        let commit_c = commit.clone();
        if app_f.try_borrow().is_ok() {
            commit_c(&app_f, &txt);
            glib::idle_add_local_once(move || {
                notify_dropdown_focus_leave(&app_c, which);
            });
        } else {
            glib::idle_add_local_once(move || {
                commit_c(&app_c, &txt);
                notify_dropdown_focus_leave(&app_c, which);
            });
        }
    });
    entry.add_controller(fctrl);
}

pub(super) fn close_other_toolbar_dropdowns(app: &Rc<RefCell<App>>, keep: Option<OverlayId>) {
    let plan = app.borrow_mut().dropdowns.close_all_except(keep);
    execute_dropdown_plan(app, plan);
}

pub(super) fn position_floating_submenu(
    a: &App,
    which: OverlayId,
    menu: &gtk4::Box,
    anchor: &Button,
    scroll: Option<(&ScrolledWindow, i32)>,
) {
    let Some(ov) = a.shell.as_ref().map(|_s| &_s.header.card_overlay) else {
        return;
    };
    let ov_w = if ov.width() > 0 {
        ov.width()
    } else {
        a.size.0.max(320)
    };
    let ov_h = if ov.height() > 0 {
        ov.height()
    } else {
        a.size.1.max(260)
    };
    let (ax, ay, aw, ah) = if let Some(bounds) = anchor.compute_bounds(ov) {
        (
            bounds.x() as f64,
            bounds.y() as f64,
            bounds.width() as f64,
            bounds.height() as f64,
        )
    } else {
        (DROPDOWN_EDGE_PAD as f64, 80.0, 200.0, 28.0)
    };
    let max_ov_w = (ov_w - 2 * DROPDOWN_EDGE_PAD).max(180);
    let spec = which.spec();
    let target_w = match which {
        OverlayId::BiasPresets => spec.width.min(max_ov_w),
        OverlayId::BiasSinks => (aw.round() as i32).clamp(180, max_ov_w.min(spec.width)),
        OverlayId::TabParts => (aw.round() as i32).clamp(240, max_ov_w.min(spec.width)),
        OverlayId::TunerPresets => (aw.round() as i32).clamp(280, max_ov_w.min(spec.width)),
        _ => spec.width.min(max_ov_w),
    };
    menu.set_size_request(target_w, -1);

    let (extra_h, min_h, max_h) = scroll.map(|(_, mh)| (16, 80, mh)).unwrap_or((0, 0, ov_h));
    let pos = compute_floating_dropdown_pos(
        ax, ay, aw, ah, target_w, ov_w, ov_h, extra_h, min_h, max_h, spec.align,
    );
    let halign = gtk_halign_for_dropdown(spec.align);
    let margin_top = ((ay + ah + 2.0).round() as i32).max(4);
    if menu.halign() != halign {
        menu.set_halign(halign);
    }
    if menu.margin_start() != pos.margin_start {
        menu.set_margin_start(pos.margin_start);
    }
    if menu.margin_end() != pos.margin_end {
        menu.set_margin_end(pos.margin_end);
    }
    if menu.margin_top() != margin_top {
        menu.set_margin_top(margin_top);
    }
    if let Some((sw, _)) = scroll {
        sw.set_max_content_height(pos.max_height);
    }
}

pub(super) fn wire_floating_submenu_motion(
    app: &Rc<RefCell<App>>,
    parent: OverlayId,
    menu: &gtk4::Box,
) {
    let mot = EventControllerMotion::new();
    let app_e = app.clone();
    mot.connect_enter(move |_c, _x, _y| hover_enter_drawer_toolbar_dropdown(&app_e, parent));
    let app_l = app.clone();
    mot.connect_leave(move |_c| hover_leave_drawer_toolbar_dropdown(&app_l, parent));
    menu.add_controller(mot);
}

pub(super) fn set_floating_submenu_open(app: &Rc<RefCell<App>>, which: OverlayId, open: bool) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.set_submenu_open(which, open, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn toggle_floating_submenu(app: &Rc<RefCell<App>>, which: OverlayId) {
    let is_open = app.borrow().dropdowns.is_open(which);
    set_floating_submenu_open(app, which, !is_open);
}

pub(super) fn reposition_open_floating_submenus(a: &App) {
    if let Some(sm) = a.dropdowns.open_submenu() {
        let (btn_opt, menu_opt, scroll_opt, max_h) = floating_submenu_widgets(a, sm);
        if let (Some(btn), Some(menu)) = (btn_opt, menu_opt) {
            position_floating_submenu(a, sm, &menu, &btn, scroll_opt.as_ref().map(|s| (s, max_h)));
        }
    }
}

pub(super) fn position_toolbar_dropdown(a: &App, which: OverlayId) {
    let (btn_opt, drawer_opt) = toolbar_dropdown_widgets(a, which);
    let (Some(d), Some(btn)) = (drawer_opt.as_ref(), btn_opt.as_ref()) else {
        return;
    };
    let spec = which.spec();
    let scroll = match (which, spec.scroll_bounds) {
        (OverlayId::Edit, Some((min_h, max_h))) => {
            let show_set_bar = a.active_preset_set_for_timeline().is_some();
            let extra_h = edit_dropdown_extra_h(a.active_member_count(), show_set_bar);
            a.shell
                .as_ref()
                .map(|_s| &_s.drawers.edit.scroll)
                .map(|s| (s, extra_h, min_h, max_h))
        }
        (OverlayId::Looper, Some((min_h, max_h))) => {
            if a.licks.in_lick_mode() {
                None
            } else {
                a.shell.as_ref().map(|_s| {
                    (
                        &_s.drawers.looper.scroll,
                        LOOPER_DROPDOWN_EXTRA_H,
                        min_h,
                        max_h,
                    )
                })
            }
        }
        (OverlayId::Tuner, Some((min_h, max_h))) => a.shell.as_ref().map(|s| {
            (
                &s.drawers.tuner.tuning_scroll,
                TUNER_DROPDOWN_EXTRA_H,
                min_h,
                max_h,
            )
        }),
        _ => None,
    };
    if which == OverlayId::Recall {
        let ov_w = a
            .shell
            .as_ref()
            .map(|_s| {
                let ov = &_s.header.card_overlay;
                if ov.width() > 0 { ov.width() } else { a.size.0 }
            })
            .unwrap_or(a.size.0);
        d.set_size_request(recall_popover_width_for_overlay(ov_w), -1);
    }
    position_floating_dropdown(a, d, btn, spec.align, scroll);
}

pub(super) fn show_toolbar_dropdown(app: &Rc<RefCell<App>>, which: OverlayId, open: bool) {
    let drawer = {
        let a = app.borrow();
        let (_, drawer_opt) = toolbar_dropdown_widgets(&a, which);
        if let Some(d) = drawer_opt {
            if open {
                position_toolbar_dropdown(&a, which);
            }
            Some(d)
        } else {
            None
        }
    };
    let Some(d) = drawer else {
        return;
    };
    d.set_visible(open);
    if open {
        let app_rp = app.clone();
        glib::idle_add_local_once(move || {
            let a = app_rp.borrow();
            if a.dropdowns.is_open(which) {
                position_toolbar_dropdown(&a, which);
            }
        });
    }
}

pub(super) fn reposition_open_toolbar_dropdowns(a: &App) {
    for &id in OverlayId::TOOLBAR_POPOVERS {
        if a.dropdowns.is_open(id) {
            position_toolbar_dropdown(a, id);
        }
    }
    reposition_open_floating_submenus(a);
}

pub(super) fn schedule_reposition_toolbar_dropdowns(app: &Rc<RefCell<App>>) {
    let app_rp = app.clone();
    glib::idle_add_local_once(move || {
        reposition_open_toolbar_dropdowns(&app_rp.borrow());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_focus_leave_commit_guards() {
        let marker = Marker {
            time: 12.5,
            scene: 2,
            label: String::new(),
        };

        assert!(should_commit_edit_marker_focus_leave(
            true,
            Some("schism"),
            "schism",
            Some(&marker),
            12.5,
            2,
        ));
        assert!(should_commit_edit_marker_focus_leave(
            true,
            Some("schism"),
            "schism",
            Some(&Marker {
                time: 12.5 + 1e-7,
                scene: 2,
                label: String::new(),
            }),
            12.5,
            2,
        ));
        assert!(!should_commit_edit_marker_focus_leave(
            false,
            Some("schism"),
            "schism",
            Some(&marker),
            12.5,
            2,
        ));
        assert!(!should_commit_edit_marker_focus_leave(
            true,
            Some("lateralus"),
            "schism",
            Some(&marker),
            12.5,
            2,
        ));
        assert!(!should_commit_edit_marker_focus_leave(
            true,
            None,
            "schism",
            Some(&marker),
            12.5,
            2,
        ));
        assert!(!should_commit_edit_marker_focus_leave(
            true,
            Some("schism"),
            "schism",
            None,
            12.5,
            2,
        ));
        assert!(!should_commit_edit_marker_focus_leave(
            true,
            Some("schism"),
            "schism",
            Some(&Marker {
                time: 14.0,
                scene: 2,
                label: String::new(),
            }),
            12.5,
            2,
        ));
        assert!(!should_commit_edit_marker_focus_leave(
            true,
            Some("schism"),
            "schism",
            Some(&Marker {
                time: 12.5,
                scene: 3,
                label: String::new(),
            }),
            12.5,
            2,
        ));

        assert!(should_commit_transpose_focus_leave(
            true,
            Some("schism"),
            "schism",
        ));
        assert!(!should_commit_transpose_focus_leave(
            false,
            Some("schism"),
            "schism",
        ));
        assert!(!should_commit_transpose_focus_leave(
            true,
            Some("lateralus"),
            "schism",
        ));
        assert!(!should_commit_transpose_focus_leave(true, None, "schism"));
    }

    #[test]
    fn test_find_focused_or_editing_dropdown_uses_spec_focus_protected() {
        for &id in OverlayId::TOOLBAR_POPOVERS {
            let got = find_focused_or_editing_dropdown(false, |cand| cand == id);
            let expected = if id.spec().focus_protected {
                Some(id)
            } else {
                None
            };
            assert_eq!(got, expected, "unexpected result for overlay {id:?}");
        }
        assert_eq!(
            find_focused_or_editing_dropdown(true, |_| false),
            Some(OverlayId::Looper)
        );
    }
}
