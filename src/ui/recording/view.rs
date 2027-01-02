use super::controls::set_reset_btn_label;
use super::*;
use crate::tab_timing::{DEFAULT_TEMPO, MAX_TEMPO, MIN_TEMPO};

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
pub(in crate::ui) struct RecordingView {
    pub(in crate::ui) drawer: gtk4::Box,
    pub(in crate::ui) slot_pills_box: gtk4::Box,
    pub(in crate::ui) slot_drop_zone: gtk4::Box,
    pub(in crate::ui) start_entry: Entry,
    pub(in crate::ui) end_entry: Entry,
    pub(in crate::ui) nudge_btns: Vec<Button>,
    pub(in crate::ui) tabs_toggle_btn: Button,
    pub(in crate::ui) tabs_box: gtk4::Box,
    pub(in crate::ui) tab_canvas: TabCanvas,
    pub(in crate::ui) tab_part_btn: Button,
    pub(in crate::ui) tab_parts_box: gtk4::Box,
    pub(in crate::ui) tab_parts_list: gtk4::Box,
    pub(in crate::ui) waveform: WaveformWidget,
    pub(in crate::ui) status_lbl: Label,
    pub(in crate::ui) record_btn: Button,
    pub(in crate::ui) backing_btn: Button,
    pub(in crate::ui) countin_switch: kit::SwitchRow,
    pub(in crate::ui) plain_di_switch: kit::SwitchRow,
    pub(in crate::ui) bpm_spin: SpinButton,
    pub(in crate::ui) reset_btn: Button,
    pub(in crate::ui) takes_scroll: ScrolledWindow,
    pub(in crate::ui) takes_box: gtk4::Box,
    pub(in crate::ui) band1_row1: gtk4::Box,
    pub(in crate::ui) band1_row2: gtk4::Box,
    pub(in crate::ui) band1_window_box: gtk4::Box,
    pub(in crate::ui) band3_row1: gtk4::Box,
    pub(in crate::ui) band3_row2: gtk4::Box,
    pub(in crate::ui) band3_status_row: gtk4::Box,
    pub(in crate::ui) band3_bpm_reset_box: gtk4::Box,
    pub(in crate::ui) band3_di_box: gtk4::Box,
    pub(in crate::ui) compact_applied: Option<bool>,
    pub(in crate::ui) record_icon: kit::IconView,
    pub(in crate::ui) record_lbl: Label,
    pub(in crate::ui) backing_icon: kit::IconView,
    pub(in crate::ui) backing_lbl: Label,
    pub(in crate::ui) reset_lbl: Label,
    pub(in crate::ui) tabs_toggle_icon: kit::IconView,
    pub(in crate::ui) tab_part_lbl: Label,
    pub(in crate::ui) scene_picker_btn: Button,
    pub(in crate::ui) scene_picker_lbl: Label,
    pub(in crate::ui) scene_picker_dot: DrawingArea,
    pub(in crate::ui) scene_picker_box: gtk4::Box,
    pub(in crate::ui) scene_picker_list: gtk4::Box,
    pub(in crate::ui) meter_da: DrawingArea,
    pub(in crate::ui) meter_state: Rc<RefCell<(f64, f64)>>,
}

pub(in crate::ui) fn build_rec_drawer(app: &Rc<RefCell<App>>) -> RecordingView {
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
    let bpm_adj = Adjustment::new(DEFAULT_TEMPO, MIN_TEMPO, MAX_TEMPO, 1.0, 5.0, 0.0);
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
                a.rec_controller().set_bpm(sp.value()).is_err()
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
