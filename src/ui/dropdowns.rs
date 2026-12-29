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
    let Some(ref ov) = a.card_overlay else {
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
    which: ToolbarDropdown,
) -> (Option<Button>, Option<gtk4::Box>) {
    match which {
        ToolbarDropdown::Metronome => (a.metro_btn.clone(), a.metro_drawer.clone()),
        ToolbarDropdown::Tuner => (a.tuner_btn.clone(), a.tuner_drawer.clone()),
        ToolbarDropdown::Sound => (a.vol_btn.clone(), a.sound_drawer.clone()),
        ToolbarDropdown::AudioMix => (a.mix_btn.clone(), a.mix_drawer.clone()),
        ToolbarDropdown::Transpose => (None, None),
        ToolbarDropdown::BiasSound => (a.bias_btn.clone(), a.bias_drawer.clone()),
        ToolbarDropdown::Edit => (a.edit_btn.clone(), a.edit_drawer.clone()),
        ToolbarDropdown::Looper => (a.loop_btn.clone(), a.loop_drawer.clone()),
        ToolbarDropdown::Practice => (a.practice_btn.clone(), a.practice_drawer.clone()),
        ToolbarDropdown::PracticeHub => (a.licks.hub_btn.clone(), a.licks.hub_drawer.clone()),
        ToolbarDropdown::Recall => (a.recall.pill_btn.clone(), a.recall.drawer.clone()),
        ToolbarDropdown::AppSettings => (a.app_settings_btn.clone(), a.app_settings_drawer.clone()),
        ToolbarDropdown::TabSettings => (a.tab_settings_btn.clone(), a.tab_settings_box.clone()),
    }
}

pub(super) fn find_focused_or_editing_dropdown(
    editing_loop: bool,
    is_drawer_focused: impl Fn(ToolbarDropdown) -> bool,
) -> Option<ToolbarDropdown> {
    ToolbarDropdown::ALL
        .iter()
        .copied()
        .filter(|d| d.spec().focus_protected)
        .find(|&d| (d == ToolbarDropdown::Looper && editing_loop) || is_drawer_focused(d))
}

pub(super) fn dropdown_context(a: &App) -> DropdownContext {
    let focused = RootExt::focus(&a.win);
    let focused_ref = focused.as_ref();
    let focused_or_editing_dropdown =
        find_focused_or_editing_dropdown(a.editing_loop_id.is_some(), |d| {
            let (_, drawer) = toolbar_dropdown_widgets(a, d);
            has_open_submenu(a, d)
                || is_descendant(focused_ref, drawer.as_ref().map(|w| w.upcast_ref()))
        });
    DropdownContext {
        external_modal_open: a.songs_open,
        rec_open: a.rec_open(),
        rec_running: a.rec_running(),
        help_mode_active: a.help_ctrl.is_help_mode(),
        focused_or_editing_dropdown,
    }
}

pub(super) fn refresh_toolbar_dropdown_button(a: &App, which: ToolbarDropdown) {
    match which {
        ToolbarDropdown::Sound => refresh_sound_btn_style(a),
        ToolbarDropdown::AudioMix => refresh_mix_btn(a),
        ToolbarDropdown::Transpose => {}
        ToolbarDropdown::BiasSound => refresh_bias_btn(a),
        ToolbarDropdown::Metronome => refresh_metro_dropdown_widgets(a),
        ToolbarDropdown::Tuner => refresh_tuner_btn(a),
        ToolbarDropdown::Edit => refresh_edit_btn(a),
        ToolbarDropdown::Looper => refresh_loop_btn(a),
        ToolbarDropdown::Practice => refresh_practice_toolbar_btn(a),
        ToolbarDropdown::PracticeHub => refresh_practice_hub_btn(a),
        ToolbarDropdown::Recall => refresh_recall_btn(a),
        ToolbarDropdown::AppSettings => refresh_app_settings_btn(a),
        ToolbarDropdown::TabSettings => refresh_tab_settings_btn(a),
    }
}

pub(super) fn run_dropdown_on_close(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
    match which {
        ToolbarDropdown::Edit => {
            stop_nudge_repeat(app);
            let mut a = app.borrow_mut();
            a.edit_picker_row = None;
            set_edit_error(&a, None);
        }
        ToolbarDropdown::Looper => {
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
        }
        ToolbarDropdown::Tuner => {
            let mut a = app.borrow_mut();
            clear_tuner_readout(&mut a);
            a.tuner_engine.stop();
            restore_bias_mute_after_tuner(&mut a);
        }
        ToolbarDropdown::PracticeHub => {
            on_practice_hub_close(app);
        }
        ToolbarDropdown::Recall => {
            on_recall_close(app);
        }
        ToolbarDropdown::AppSettings => {
            stop_nudge_repeat(app);
            flush_prefs_save(app);
        }
        ToolbarDropdown::TabSettings => {
            stop_nudge_repeat(app);
            let h = take_submenu_ui_handles(&app.borrow(), FloatingSubmenu::TabParts);
            apply_submenu_ui_handles(h, false);
        }
        ToolbarDropdown::BiasSound => {
            let (h1, h2) = {
                let a = app.borrow();
                (
                    take_submenu_ui_handles(&a, FloatingSubmenu::BiasPresets),
                    take_submenu_ui_handles(&a, FloatingSubmenu::BiasSinks),
                )
            };
            apply_submenu_ui_handles(h1, false);
            apply_submenu_ui_handles(h2, false);
        }
        ToolbarDropdown::Sound
        | ToolbarDropdown::AudioMix
        | ToolbarDropdown::Transpose
        | ToolbarDropdown::Metronome
        | ToolbarDropdown::Practice => {}
    }
}

pub(super) fn run_dropdown_on_open(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
    match which {
        ToolbarDropdown::Edit => {
            rebuild_edit_rows(app);
            refresh_edit_set_bar(&app.borrow());
        }
        ToolbarDropdown::Looper => {
            {
                let mut a = app.borrow_mut();
                if !a.licks.in_lick_mode() {
                    ensure_song_tabs_loaded(&mut a);
                }
                update_loop_controls(&a);
            }
            rebuild_loop_rows(app);
        }
        ToolbarDropdown::BiasSound => {
            rebuild_bias_presets(app);
            let a = app.borrow();
            a.inst_audio.request_refresh();
            a.bias_route_worker.request_refresh();
        }
        ToolbarDropdown::Metronome => {
            refresh_metro_dropdown_widgets(&app.borrow());
        }
        ToolbarDropdown::Tuner => {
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
        }
        ToolbarDropdown::Practice => {
            rebuild_practice_pass_pills(app);
            refresh_practice_ui(&app.borrow());
        }
        ToolbarDropdown::PracticeHub => {
            on_practice_hub_open(app);
        }
        ToolbarDropdown::Recall => {
            on_recall_open(app);
        }
        ToolbarDropdown::TabSettings => {
            refresh_tabs_widgets(app);
        }
        ToolbarDropdown::Sound
        | ToolbarDropdown::AudioMix
        | ToolbarDropdown::Transpose
        | ToolbarDropdown::AppSettings => {}
    }
}

pub(super) fn execute_dropdown_plan(app: &Rc<RefCell<App>>, plan: DropdownPlan) {
    // 1. Cancel timers.
    if !plan.timers_to_cancel.is_empty() {
        let mut a = app.borrow_mut();
        for dd in &plan.timers_to_cancel {
            cancel_hover_timer(&mut a.dropdown_hover_timers[dd.index()]);
        }
    }

    // 2. Run on_close teardown hooks and hide closed drawers (outside App borrow).
    for dd in plan.to_close {
        run_dropdown_on_close(app, dd);
        let drawer = {
            let a = app.borrow();
            toolbar_dropdown_widgets(&a, dd).1
        };
        if let Some(d) = drawer {
            d.set_visible(false);
        }
    }

    // 3. Close external drawers / popups (outside App borrow).
    if plan.close_songs && app.borrow().songs_open {
        set_songs_open(app, false);
    }
    if plan.close_tab_popups {
        close_tab_popups(app);
    }
    if plan.close_recording && app.borrow().rec_open() {
        set_rec_open(app, false);
    }
    {
        let mut a = app.borrow_mut();
        if a.dropdowns.active_overlay() != Some(OverlayId::CompactOverflow)
            && a.shell_ui.compact_overflow_open
        {
            a.shell_ui.compact_overflow_open = false;
            if let Some(ref d) = a.shell_ui.compact_overflow_drawer {
                d.set_visible(false);
            }
        }
        if let Some(ref host) = a.shell_ui.sheet_host {
            host.set_scrim(plan.scrim_visible, plan.scrim_dismisses);
        }
    }

    // 4. Refresh content BEFORE positioning and showing newly opened dropdown.
    if let Some(dd) = plan.to_open {
        run_dropdown_on_open(app, dd);
        show_toolbar_dropdown(app, dd, true);
    }

    // 5. Refresh affected toolbar button styles.
    if !plan.refresh_buttons.is_empty() {
        let a = app.borrow();
        for dd in &plan.refresh_buttons {
            refresh_toolbar_dropdown_button(&a, *dd);
        }
    }

    // 6. Start hover-close timers.
    for dd in plan.timers_to_start {
        let app_t = app.clone();
        let tid = glib::timeout_add_local_once(
            std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
            move || {
                let fire_plan = {
                    let mut a = app_t.borrow_mut();
                    a.dropdown_hover_timers[dd.index()] = None;
                    let ctx = dropdown_context(&a);
                    a.dropdowns.on_hover_timer_fire(dd, ctx)
                };
                execute_dropdown_plan(&app_t, fire_plan);
            },
        );
        let prev = {
            let mut a = app.borrow_mut();
            a.dropdown_hover_timers[dd.index()].replace(tid)
        };
        if let Some(old_tid) = prev {
            old_tid.remove();
        }
    }

    // 7. Clear focus if it remains inside a closed dropdown (NEVER hold App borrow across set_focus).
    for dd in plan.clear_focus_if_inside {
        let win_to_clear = {
            let a = app.borrow();
            let drawer = toolbar_dropdown_widgets(&a, dd).1;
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
    if let Some(ref lbl) = a.shell_ui.compact_overflow_tr_lbl {
        lbl.set_text(&format_transpose_semitones(a.player.transpose()));
    }
    let met_on = a.pb().metronome_enabled;
    if let Some((ref btn, ref icon)) = a.shell_ui.compact_overflow_met_toggle {
        kit::set_state(btn, kit::UiState::Active, met_on);
        icon.queue_draw();
    }
    for (sound, btn, icon) in &a.shell_ui.compact_overflow_met_sound_btns {
        kit::set_state(btn, kit::UiState::Active, *sound == a.metronome_sound);
        icon.queue_draw();
    }
    let vol = a.metronome_volume.clamp(0, 100);
    if let Some(ref sc) = a.shell_ui.compact_overflow_met_scale
        && (sc.value() - vol as f64).abs() > 0.5
    {
        sc.set_value(vol as f64);
    }
    if let Some(ref pct) = a.shell_ui.compact_overflow_met_pct {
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
    let (drawer, stack, anchor, icon) = {
        let mut a = app.borrow_mut();
        a.shell_ui.compact_overflow_open = open;
        if open {
            refresh_compact_overflow_widgets(&a);
        }
        (
            a.shell_ui.compact_overflow_drawer.clone(),
            a.shell_ui.compact_overflow_stack.clone(),
            a.shell_ui.compact_overflow_btn.clone(),
            a.shell_ui.compact_overflow_icon.clone(),
        )
    };
    if let Some(ref btn) = anchor {
        kit::set_state(btn, kit::UiState::Active, open);
    }
    if let Some(ref ic) = icon {
        ic.set_active(open);
    }
    if let Some(d) = drawer {
        if open {
            if let Some(st) = stack {
                st.set_visible_child_name("menu");
            }
            if let Some(btn) = anchor {
                position_floating_dropdown(&app.borrow(), &d, &btn, DropdownAlign::Start, None);
            }
        }
        d.set_visible(open);
    }
}

pub(super) fn set_toolbar_dropdown_open(
    app: &Rc<RefCell<App>>,
    which: ToolbarDropdown,
    open: bool,
) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.set_open(which, open, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn click_toggle_toolbar_dropdown(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.on_click_toggle_pin(which, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn hover_enter_toolbar_dropdown(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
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

pub(super) fn hover_leave_btn_toolbar_dropdown(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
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

pub(super) fn hover_enter_drawer_toolbar_dropdown(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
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

pub(super) fn hover_leave_drawer_toolbar_dropdown(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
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

pub(super) fn notify_dropdown_focus_leave(app: &Rc<RefCell<App>>, which: ToolbarDropdown) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.on_focus_leave(which, ctx)
    };
    execute_dropdown_plan(app, plan);
}

pub(super) fn wire_toolbar_dropdown_motion(
    app: &Rc<RefCell<App>>,
    which: ToolbarDropdown,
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
    transpose_open: bool,
    active_song_slug: Option<&str>,
    orig_song_slug: &str,
) -> bool {
    transpose_open && active_song_slug == Some(orig_song_slug)
}

pub(super) fn connect_dropdown_entry_focus_leave<F>(
    entry: &Entry,
    app: &Rc<RefCell<App>>,
    which: ToolbarDropdown,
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

pub(super) fn close_other_toolbar_dropdowns(app: &Rc<RefCell<App>>, keep: Option<ToolbarDropdown>) {
    let plan = app.borrow_mut().dropdowns.close_all_except(keep);
    execute_dropdown_plan(app, plan);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FloatingSubmenu {
    BiasPresets,
    BiasSinks,
    TabParts,
}

impl FloatingSubmenu {
    pub(super) const ALL: [Self; 3] = [Self::BiasPresets, Self::BiasSinks, Self::TabParts];

    pub(super) const fn parent(self) -> ToolbarDropdown {
        match self {
            Self::BiasPresets | Self::BiasSinks => ToolbarDropdown::BiasSound,
            Self::TabParts => ToolbarDropdown::TabSettings,
        }
    }
}

pub(super) fn floating_submenu_widgets(
    a: &App,
    which: FloatingSubmenu,
) -> (
    Option<Button>,
    Option<gtk4::Box>,
    Option<ScrolledWindow>,
    i32,
) {
    match which {
        FloatingSubmenu::BiasPresets => (
            a.shell_ui.bias_preset_btn.clone(),
            a.shell_ui.bias_presets_menu.clone(),
            a.shell_ui.bias_presets_scroll.clone(),
            210,
        ),
        FloatingSubmenu::BiasSinks => (
            a.shell_ui.bias_sink_toggle_btn.clone(),
            a.shell_ui.bias_sinks_menu.clone(),
            a.shell_ui.bias_sinks_scroll.clone(),
            160,
        ),
        FloatingSubmenu::TabParts => (
            a.shell_ui.tab_part_toggle_btn.clone(),
            a.shell_ui.tab_parts_menu.clone(),
            a.shell_ui.tab_parts_scroll.clone(),
            180,
        ),
    }
}

fn has_open_submenu(a: &App, dd: ToolbarDropdown) -> bool {
    FloatingSubmenu::ALL.into_iter().any(|sm| {
        sm.parent() == dd
            && floating_submenu_widgets(a, sm)
                .1
                .is_some_and(|m| m.is_visible())
    })
}

fn is_descendant_of_dropdown_submenu(
    a: &App,
    dd: ToolbarDropdown,
    picked: Option<&Widget>,
) -> bool {
    FloatingSubmenu::ALL.into_iter().any(|sm| {
        sm.parent() == dd
            && floating_submenu_widgets(a, sm)
                .1
                .is_some_and(|m| m.is_visible() && is_descendant(picked, Some(m.upcast_ref())))
    })
}

fn floating_submenu_chev(a: &App, which: FloatingSubmenu) -> Option<kit::IconView> {
    match which {
        FloatingSubmenu::BiasPresets => a.shell_ui.bias_preset_chev.clone(),
        FloatingSubmenu::BiasSinks => a.shell_ui.bias_sink_chev.clone(),
        FloatingSubmenu::TabParts => a.shell_ui.tab_part_chev.clone(),
    }
}

type SubmenuUiHandles = (Option<Button>, Option<gtk4::Box>, Option<kit::IconView>);

fn take_submenu_ui_handles(a: &App, which: FloatingSubmenu) -> SubmenuUiHandles {
    let (btn_opt, menu_opt, _, _) = floating_submenu_widgets(a, which);
    (btn_opt, menu_opt, floating_submenu_chev(a, which))
}

fn apply_submenu_ui_handles((btn_opt, menu_opt, chev_opt): SubmenuUiHandles, open: bool) {
    if let Some(m) = menu_opt {
        m.set_visible(open);
    }
    if let Some(b) = btn_opt {
        kit::set_state(&b, kit::UiState::Active, open);
    }
    if let Some(ic) = chev_opt {
        ic.set_active(open);
    }
}

pub(super) fn position_floating_submenu(
    a: &App,
    which: FloatingSubmenu,
    menu: &gtk4::Box,
    anchor: &Button,
    scroll: Option<(&ScrolledWindow, i32)>,
) {
    let Some(ref ov) = a.card_overlay else {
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
    let (raw_x, target_w) = match which {
        FloatingSubmenu::BiasPresets => {
            if let Some(ref pd) = a.bias_drawer
                && let Some(pb) = pd.compute_bounds(ov)
            {
                let pw = (pb.width().round() as i32).clamp(200, max_ov_w.min(280));
                (pb.x() as f64, pw)
            } else {
                (ax, 268.min(max_ov_w))
            }
        }
        FloatingSubmenu::BiasSinks => {
            let w = (aw.round() as i32).clamp(180, max_ov_w.min(268));
            (ax, w)
        }
        FloatingSubmenu::TabParts => {
            let w = (aw.round() as i32).clamp(220, max_ov_w.min(280));
            (ax, w)
        }
    };
    menu.set_size_request(target_w, -1);

    let margin_start = (raw_x.round() as i32).clamp(
        DROPDOWN_EDGE_PAD,
        (ov_w - target_w - DROPDOWN_EDGE_PAD).max(DROPDOWN_EDGE_PAD),
    );
    let margin_top = ((ay + ah + 2.0).round() as i32).max(4);
    if menu.halign() != Align::Start {
        menu.set_halign(Align::Start);
    }
    if menu.margin_start() != margin_start {
        menu.set_margin_start(margin_start);
    }
    if menu.margin_end() != 0 {
        menu.set_margin_end(0);
    }
    if menu.margin_top() != margin_top {
        menu.set_margin_top(margin_top);
    }
    if let Some((sw, max_h)) = scroll {
        let avail_h = (ov_h - margin_top - 16 - 16).clamp(80, max_h);
        sw.set_max_content_height(avail_h);
    }
}

pub(super) fn wire_floating_submenu_motion(
    app: &Rc<RefCell<App>>,
    parent: ToolbarDropdown,
    menu: &gtk4::Box,
) {
    let mot = EventControllerMotion::new();
    let app_e = app.clone();
    mot.connect_enter(move |_c, _x, _y| hover_enter_drawer_toolbar_dropdown(&app_e, parent));
    let app_l = app.clone();
    mot.connect_leave(move |_c| hover_leave_drawer_toolbar_dropdown(&app_l, parent));
    menu.add_controller(mot);
}

pub(super) fn set_floating_submenu_open(
    app: &Rc<RefCell<App>>,
    which: FloatingSubmenu,
    open: bool,
) {
    if open {
        let mut to_close: Vec<SubmenuUiHandles> = Vec::new();
        let mut to_notify = Vec::new();
        let target_handles = {
            let a = app.borrow();
            for sm in FloatingSubmenu::ALL {
                if sm != which {
                    let h = take_submenu_ui_handles(&a, sm);
                    if h.1.as_ref().is_some_and(|m| m.is_visible()) {
                        to_close.push(h);
                        if sm.parent() != which.parent() {
                            to_notify.push(sm.parent());
                        }
                    }
                }
            }
            take_submenu_ui_handles(&a, which)
        };
        for h in to_close {
            apply_submenu_ui_handles(h, false);
        }
        apply_submenu_ui_handles(target_handles, true);
        {
            let a = app.borrow();
            let (btn_opt, menu_opt, scroll_opt, max_h) = floating_submenu_widgets(&a, which);
            if let (Some(btn), Some(menu)) = (btn_opt, menu_opt) {
                position_floating_submenu(
                    &a,
                    which,
                    &menu,
                    &btn,
                    scroll_opt.as_ref().map(|s| (s, max_h)),
                );
            }
        }
        for p in to_notify {
            notify_dropdown_focus_leave(app, p);
        }
        let app_rp = app.clone();
        glib::idle_add_local_once(move || {
            let a = app_rp.borrow();
            let (btn_opt, menu_opt, scroll_opt, max_h) = floating_submenu_widgets(&a, which);
            if let (Some(btn), Some(menu)) = (btn_opt, menu_opt)
                && menu.is_visible()
            {
                position_floating_submenu(
                    &a,
                    which,
                    &menu,
                    &btn,
                    scroll_opt.as_ref().map(|s| (s, max_h)),
                );
            }
        });
    } else {
        let (handles, was_open) = {
            let a = app.borrow();
            let h = take_submenu_ui_handles(&a, which);
            let was = h.1.as_ref().is_some_and(|m| m.is_visible());
            (h, was)
        };
        apply_submenu_ui_handles(handles, false);
        if closed_or(was_open) {
            notify_dropdown_focus_leave(app, which.parent());
        }
    }
}

fn closed_or(was_open: bool) -> bool {
    was_open
}

pub(super) fn toggle_floating_submenu(app: &Rc<RefCell<App>>, which: FloatingSubmenu) {
    let is_open = {
        let a = app.borrow();
        floating_submenu_widgets(&a, which)
            .1
            .is_some_and(|m| m.is_visible())
    };
    set_floating_submenu_open(app, which, !is_open);
}

pub(super) fn close_all_floating_submenus(app: &Rc<RefCell<App>>) -> bool {
    let mut to_close: Vec<SubmenuUiHandles> = Vec::new();
    let mut closed_parents = Vec::new();
    {
        let a = app.borrow();
        for sm in FloatingSubmenu::ALL {
            let h = take_submenu_ui_handles(&a, sm);
            if h.1.as_ref().is_some_and(|m| m.is_visible()) {
                to_close.push(h);
                closed_parents.push(sm.parent());
            }
        }
    }
    for h in to_close {
        apply_submenu_ui_handles(h, false);
    }
    let any = !closed_parents.is_empty();
    for p in closed_parents {
        notify_dropdown_focus_leave(app, p);
    }
    any
}

pub(super) fn reposition_open_floating_submenus(a: &App) {
    for sm in FloatingSubmenu::ALL {
        let (btn_opt, menu_opt, scroll_opt, max_h) = floating_submenu_widgets(a, sm);
        if let (Some(btn), Some(menu)) = (btn_opt, menu_opt)
            && menu.is_visible()
        {
            position_floating_submenu(a, sm, &menu, &btn, scroll_opt.as_ref().map(|s| (s, max_h)));
        }
    }
}

pub(super) fn active_toolbar_dropdown_to_close_on_click(
    a: &App,
    picked: Option<&Widget>,
) -> Option<ToolbarDropdown> {
    a.dropdowns.dropdown_to_close_on_outside_click(|dd| {
        let (btn, drawer) = toolbar_dropdown_widgets(a, dd);
        is_descendant(picked, btn.as_ref().map(|w| w.upcast_ref()))
            || is_descendant(picked, drawer.as_ref().map(|w| w.upcast_ref()))
            || is_descendant_of_dropdown_submenu(a, dd, picked)
    })
}

pub(super) fn position_toolbar_dropdown(a: &App, which: ToolbarDropdown) {
    let (btn_opt, drawer_opt) = toolbar_dropdown_widgets(a, which);
    let (Some(d), Some(btn)) = (drawer_opt.as_ref(), btn_opt.as_ref()) else {
        return;
    };
    let spec = which.spec();
    let scroll = match (which, spec.scroll_bounds) {
        (ToolbarDropdown::Edit, Some((min_h, max_h))) => {
            let show_set_bar = a.active_preset_set_for_timeline().is_some();
            let extra_h = edit_dropdown_extra_h(a.active_member_count(), show_set_bar);
            a.edit_scroll.as_ref().map(|s| (s, extra_h, min_h, max_h))
        }
        (ToolbarDropdown::Looper, Some((min_h, max_h))) => {
            if a.licks.in_lick_mode() {
                None
            } else {
                a.loop_scroll
                    .as_ref()
                    .map(|s| (s, LOOPER_DROPDOWN_EXTRA_H, min_h, max_h))
            }
        }
        _ => None,
    };
    if which == ToolbarDropdown::Recall {
        let ov_w = a
            .card_overlay
            .as_ref()
            .map(|ov| if ov.width() > 0 { ov.width() } else { a.size.0 })
            .unwrap_or(a.size.0);
        d.set_size_request(recall_popover_width_for_overlay(ov_w), -1);
    }
    position_floating_dropdown(a, d, btn, spec.align, scroll);
}

pub(super) fn show_toolbar_dropdown(app: &Rc<RefCell<App>>, which: ToolbarDropdown, open: bool) {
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
    for &dd in ToolbarDropdown::ALL {
        if a.dropdowns.is_open(dd) {
            position_toolbar_dropdown(a, dd);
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

        // Edit: matching open dropdown, song slug, time, and scene commits
        assert!(should_commit_edit_marker_focus_leave(
            true,
            Some("schism"),
            "schism",
            Some(&marker),
            12.5,
            2,
        ));
        // Edit: floating-point rounding within tolerance still commits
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
        // Edit: closed dropdown skips commit
        assert!(!should_commit_edit_marker_focus_leave(
            false,
            Some("schism"),
            "schism",
            Some(&marker),
            12.5,
            2,
        ));
        // Edit: stale song slug or no active song skips commit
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
        // Edit: deleted row skips commit
        assert!(!should_commit_edit_marker_focus_leave(
            true,
            Some("schism"),
            "schism",
            None,
            12.5,
            2,
        ));
        // Edit: reordered or changed row (time or scene) skips commit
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

        // Transpose: matching open dropdown and song slug commits
        assert!(should_commit_transpose_focus_leave(
            true,
            Some("schism"),
            "schism",
        ));
        // Transpose: closed dropdown or stale/missing song skips commit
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
        assert!(!should_commit_transpose_focus_leave(true, None, "schism",));
    }

    #[test]
    fn test_find_focused_or_editing_dropdown_uses_spec_focus_protected() {
        for &d in ToolbarDropdown::ALL {
            let got = find_focused_or_editing_dropdown(false, |cand| cand == d);
            let expected = if d.spec().focus_protected {
                Some(d)
            } else {
                None
            };
            assert_eq!(got, expected, "unexpected result for dropdown {d:?}");
        }
        assert_eq!(
            find_focused_or_editing_dropdown(true, |_| false),
            Some(ToolbarDropdown::Looper)
        );
    }
}
