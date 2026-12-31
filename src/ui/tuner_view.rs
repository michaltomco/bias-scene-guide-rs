use super::*;
use crate::icons::UiIcon;
use crate::retune::{
    CustomTuning, InstrumentTab, MAX_OPEN_MIDI, MIN_OPEN_MIDI, PartRetuneCfg, clamp_open_midi,
    format_note_with_octave, format_tuning_low_to_high, is_valid_tuning, match_tuning_name,
    presets_for_instrument,
};
use crate::ui::kit::{self, ButtonVariant, HelpSpec, Tone, UiClass, UiState};

pub(super) struct TunerView {
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) canvas: DrawingArea,
    pub(super) ref_lbl: Label,
    pub(super) detected_row: gtk4::Box,
    pub(super) detected_lbl: Label,
    pub(super) hdr_actions: gtk4::Box,
    pub(super) preset_btn: Button,
    pub(super) preset_name_lbl: Label,
    pub(super) preset_notes_lbl: Label,
    pub(super) apply_detected_btn: Button,
    pub(super) presets_menu: gtk4::Box,
    pub(super) presets_tabs: kit::SegmentedGroup<InstrumentTab>,
    pub(super) presets_scroll: ScrolledWindow,
    pub(super) presets_list: gtk4::Box,
    pub(super) tuning_scroll: ScrolledWindow,
    pub(super) tuning_body: gtk4::Box,
}

pub(super) fn build_tuner_popover(app: &Rc<RefCell<App>>, ctx: &kit::UiKitContext) -> TunerView {
    let (btn, icon) = super::audio_popovers::make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Tuner",
            shortcut: None,
            body: Some("Chromatic DI tuner"),
        },
        18,
        16,
        |a| {
            (
                icons::UiIcon::Tuner,
                a.dropdowns.is_pinned(OverlayId::Tuner),
            )
        },
        {
            let app_tc = app.clone();
            move || click_toggle_toolbar_dropdown(&app_tc, OverlayId::Tuner)
        },
    );
    kit::set_state(
        &btn,
        kit::UiState::Open,
        app.borrow().dropdowns.is_pinned(OverlayId::Tuner),
    );

    let tuner_frame = kit::popover_frame(DropdownAlign::End, OverlayId::Tuner.spec().width);
    let drawer = tuner_frame.root.clone();
    drawer.set_focusable(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Tuner, &btn, &drawer);

    let canvas = DrawingArea::new();
    canvas.set_content_width(316);
    canvas.set_content_height(116);
    canvas.set_hexpand(true);
    let app_tg = app.clone();
    canvas.set_draw_func(move |_da, cr, w, h| {
        let a = app_tg.borrow();
        draw_tuner_gauge(cr, w as f64, h as f64, &a);
    });
    ctx.registry.register_area(&canvas);
    tuner_frame.zone_1.append(&canvas);

    let tuner_footer = gtk4::Box::new(Orientation::Horizontal, 4);
    tuner_footer.set_halign(Align::Center);
    tuner_footer.set_valign(Align::Center);
    let tuner_ref_minus_ib = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Lower A4 reference",
            shortcut: None,
            body: None,
        },
        ctx,
    );
    kit::set_state(&tuner_ref_minus_ib.button, kit::UiState::Compact, true);
    let app_trm = app.clone();
    tuner_ref_minus_ib.button.connect_clicked(move |_| {
        let hz = app_trm.borrow().tuner_a4_hz - 1.0;
        set_tuner_a4(&app_trm, hz);
    });
    let init_a4 = app.borrow().tuner_a4_hz;
    let ref_lbl = Label::builder()
        .label(format!("A4 {}", init_a4 as i32))
        .build();
    kit::add_class(&ref_lbl, kit::UiClass::TextMono);
    let ref_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_trs = app.clone();
    ref_scroll.connect_scroll(move |_c, _dx, dy| {
        let delta = if dy > 0.0 { -1.0 } else { 1.0 };
        let hz = app_trs.borrow().tuner_a4_hz + delta;
        set_tuner_a4(&app_trs, hz);
        glib::Propagation::Stop
    });
    ref_lbl.add_controller(ref_scroll);
    let ref_dbl = GestureClick::new();
    let app_trd = app.clone();
    ref_dbl.connect_pressed(move |_g, n_press, _x, _y| {
        if n_press == 2 {
            set_tuner_a4(&app_trd, DEFAULT_A4_HZ);
        }
    });
    ref_lbl.add_controller(ref_dbl);
    let tuner_ref_plus_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Raise A4 reference",
            shortcut: None,
            body: None,
        },
        ctx,
    );
    kit::set_state(&tuner_ref_plus_ib.button, kit::UiState::Compact, true);
    let app_trp = app.clone();
    tuner_ref_plus_ib.button.connect_clicked(move |_| {
        let hz = app_trp.borrow().tuner_a4_hz + 1.0;
        set_tuner_a4(&app_trp, hz);
    });
    tuner_footer.append(&tuner_ref_minus_ib.button);
    tuner_footer.append(&ref_lbl);
    tuner_footer.append(&tuner_ref_plus_ib.button);
    tuner_frame.zone_1.append(&tuner_footer);

    let detected_row = gtk4::Box::new(Orientation::Horizontal, 6);
    detected_row.set_visible(false);
    let detected_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&detected_lbl, UiClass::TextMono);
    kit::add_class(&detected_lbl, UiClass::TextMuted);
    let clear_ib = kit::icon_btn(
        UiIcon::Close,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Clear detected tuning",
            shortcut: None,
            body: Some("Reset the captured tuner notes."),
        },
        ctx,
    );
    kit::set_state(&clear_ib.button, UiState::Compact, true);
    clear_ib.button.set_focusable(false);
    clear_ib.button.set_focus_on_click(false);
    {
        let app_cl = app.clone();
        clear_ib.button.connect_clicked(move |_| {
            app_cl.borrow_mut().tuner_detector.clear();
            rebuild_tuner_tuning_ui(&app_cl);
            reposition_open_toolbar_dropdowns(&app_cl.borrow());
        });
    }
    detected_row.append(&detected_lbl);
    detected_row.append(&clear_ib.button);
    tuner_frame.zone_1.append(&detected_row);

    let tuning_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&tuning_sep, UiClass::Divider);
    tuner_frame.zone_2.append(&tuning_sep);

    let hdr_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let hdr_lbl = kit::section_header("PRESETS FOR TABS");
    hdr_lbl.set_hexpand(true);
    hdr_lbl.set_valign(Align::Center);
    let hdr_actions = gtk4::Box::new(Orientation::Horizontal, 4);
    hdr_actions.set_valign(Align::Center);
    hdr_row.append(&hdr_lbl);
    hdr_row.append(&hdr_actions);
    tuner_frame.zone_2.append(&hdr_row);

    let preset_btn = Button::new();
    kit::add_class(&preset_btn, UiClass::BtnAction);
    preset_btn.set_hexpand(true);
    preset_btn.set_focusable(false);
    preset_btn.set_focus_on_click(false);
    let pb_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let preset_name_lbl = Label::builder()
        .label("E Standard")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&preset_name_lbl, UiClass::TextBody);
    let preset_notes_lbl = Label::builder().label("").xalign(1.0).build();
    kit::add_class(&preset_notes_lbl, UiClass::TextMono);
    kit::add_class(&preset_notes_lbl, UiClass::TextMuted);
    let preset_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &ctx.registry);
    pb_row.append(&preset_name_lbl);
    pb_row.append(&preset_notes_lbl);
    pb_row.append(&preset_chev.area);
    preset_btn.set_child(Some(&pb_row));
    ctx.register_help(
        &preset_btn,
        HelpSpec {
            title: "Presets for tabs",
            shortcut: None,
            body: Some("Choose an instrument tuning preset to re-tune Tabs."),
        },
    );
    {
        let app_tp = app.clone();
        preset_btn.connect_clicked(move |_| {
            let opening = !app_tp.borrow().dropdowns.is_open(OverlayId::TunerPresets);
            if opening {
                app_tp.borrow_mut().tuner_tuning_tab = None;
                rebuild_tuner_presets_menu(&app_tp);
            }
            toggle_floating_submenu(&app_tp, OverlayId::TunerPresets);
        });
    }
    let preset_row = gtk4::Box::new(Orientation::Horizontal, 6);
    preset_row.append(&preset_btn);

    let apply_detected_btn = kit::action_btn(
        "Use tuned",
        None,
        ButtonVariant::Primary,
        Some(HelpSpec {
            title: "Use detected tuning",
            shortcut: None,
            body: Some("Apply the tuning detected by the chromatic tuner to Tabs."),
        }),
        ctx,
    );
    apply_detected_btn.set_focusable(false);
    apply_detected_btn.set_focus_on_click(false);
    apply_detected_btn.set_visible(false);
    {
        let app_ad = app.clone();
        apply_detected_btn.connect_clicked(move |_| {
            let target = {
                let a = app_ad.borrow();
                (
                    a.tuner_detector
                        .infer_tuning_high_to_low(&a.tuner_tuning_midi),
                    a.tuner_fold_octaves,
                )
            };
            if let (Some(midi), fold) = target {
                {
                    let mut a = app_ad.borrow_mut();
                    a.tuner_tuning_tab = None;
                    a.tuner_save_open = false;
                    a.tuner_draft_name.clear();
                }
                set_floating_submenu_open(&app_ad, OverlayId::TunerPresets, false);
                apply_tuner_tuning(&app_ad, midi, fold);
            }
        });
    }
    preset_row.append(&apply_detected_btn);
    tuner_frame.zone_2.append(&preset_row);

    let presets_menu = gtk4::Box::new(Orientation::Vertical, 6);
    presets_menu.set_visible(false);
    wire_floating_submenu_motion(app, OverlayId::Tuner, &presets_menu);

    let init_tab = InstrumentTab::from_string_count(app.borrow().tuner_tuning_midi.len());
    let tab_items: Vec<(InstrumentTab, &str, Option<HelpSpec>)> = InstrumentTab::ALL
        .iter()
        .copied()
        .map(|t| (t, t.label(), None))
        .collect();
    let app_tab = app.clone();
    let presets_tabs = kit::segmented_group(&tab_items, init_tab, ctx, move |tab_kind| {
        app_tab.borrow_mut().tuner_tuning_tab = Some(tab_kind);
        rebuild_tuner_presets_menu(&app_tab);
        reposition_open_toolbar_dropdowns(&app_tab.borrow());
    });
    presets_menu.append(&presets_tabs.widget);

    let presets_scroll = ScrolledWindow::new();
    presets_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    presets_scroll.set_overlay_scrolling(true);
    presets_scroll.set_kinetic_scrolling(false);
    presets_scroll.set_propagate_natural_width(false);
    presets_scroll.set_propagate_natural_height(true);
    presets_scroll.set_max_content_height(260);
    presets_scroll.set_focusable(false);
    let presets_list = gtk4::Box::new(Orientation::Vertical, 4);
    presets_scroll.set_child(Some(&presets_list));
    presets_menu.append(&presets_scroll);

    let tuning_scroll = ScrolledWindow::new();
    tuning_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tuning_scroll.set_overlay_scrolling(true);
    tuning_scroll.set_kinetic_scrolling(false);
    tuning_scroll.set_propagate_natural_width(false);
    tuning_scroll.set_propagate_natural_height(true);
    tuning_scroll.set_max_content_height(400);
    tuning_scroll.set_focusable(false);
    let tuning_body = gtk4::Box::new(Orientation::Vertical, 8);
    tuning_scroll.set_child(Some(&tuning_body));
    tuner_frame.zone_2.append(&tuning_scroll);

    TunerView {
        btn,
        icon,
        drawer,
        canvas,
        ref_lbl,
        detected_row,
        detected_lbl,
        hdr_actions,
        preset_btn,
        preset_name_lbl,
        preset_notes_lbl,
        apply_detected_btn,
        presets_menu,
        presets_tabs,
        presets_scroll,
        presets_list,
        tuning_scroll,
        tuning_body,
    }
}

pub(super) fn apply_tuner_tuning(
    app: &Rc<RefCell<App>>,
    tuning_midi: Vec<i32>,
    fold_octaves: bool,
) {
    if !is_valid_tuning(&tuning_midi) {
        return;
    }
    {
        let mut a = app.borrow_mut();
        a.tuner_tuning_midi = tuning_midi.clone();
        a.tuner_fold_octaves = fold_octaves;
        if crate::retune::tuning_instrument_class(&tuning_midi) == "bass" {
            a.tuner_tuning_bass_midi = tuning_midi.clone();
        } else {
            a.tuner_tuning_guitar_midi = tuning_midi.clone();
        }
        if !a.inst_detect.applying_switch {
            let eff = a.inst_detect.effective_instrument();
            let chosen = crate::retune::tuning_instrument_class(&tuning_midi);
            if let Some(d) = eff
                && d.as_str() != chosen
            {
                a.inst_detect.detector.notify_manual_override();
            }
        }
        let plan = a.tabs_session.set_instrument_tuning(Some(PartRetuneCfg {
            tuning_midi,
            fold_octaves,
        }));
        execute_tabs_plan(&mut a, plan);
        save_current_prefs(&a);
    }
    rebuild_tuner_tuning_ui(app);
    refresh_tabs_widgets(app);
    reposition_open_toolbar_dropdowns(&app.borrow());
}

fn save_custom_tuning_from_draft(app: &Rc<RefCell<App>>, name: &str) {
    let saved_ok = {
        let mut a = app.borrow_mut();
        let tuning_midi = a.tuner_tuning_midi.clone();
        if !crate::prefs::upsert_custom_tuning_in(
            &mut a.custom_tunings,
            CustomTuning {
                name: name.to_string(),
                tuning_midi,
            },
        ) {
            return;
        }
        a.tuner_save_open = false;
        a.tuner_draft_name.clear();
        save_current_prefs(&a);
        true
    };
    if saved_ok {
        rebuild_tuner_tuning_ui(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

fn delete_custom_tuning_by_name(app: &Rc<RefCell<App>>, name: &str) {
    {
        let mut a = app.borrow_mut();
        if crate::prefs::remove_custom_tuning_in(&mut a.custom_tunings, name) {
            save_current_prefs(&a);
        }
    }
    rebuild_tuner_tuning_ui(app);
    reposition_open_toolbar_dropdowns(&app.borrow());
}

fn orig_tab_help() -> HelpSpec {
    HelpSpec {
        title: "Original tab tuning",
        shortcut: None,
        body: Some("Matches the active Guitar Pro part's original tuning."),
    }
}

pub(super) fn rebuild_tuner_presets_menu(app: &Rc<RefCell<App>>) {
    let (
        presets_tabs_opt,
        presets_list_opt,
        eff_tuning,
        fold_octaves,
        orig_tab_tuning,
        active_tab,
        custom_tunings,
        kit_ctx,
    ) = {
        let a = app.borrow();
        let eff_tuning = a.tuner_tuning_midi.clone();
        let tab = a
            .tuner_tuning_tab
            .unwrap_or_else(|| InstrumentTab::from_string_count(eff_tuning.len()));
        let kit_ctx = kit::UiKitContext::new(a.theme_registry.clone());
        kit_ctx.set_help_hook(a.help_ctrl.as_hook());
        (
            a.shell
                .as_ref()
                .map(|s| s.drawers.tuner.presets_tabs.clone()),
            a.shell
                .as_ref()
                .map(|s| s.drawers.tuner.presets_list.clone()),
            eff_tuning,
            a.tuner_fold_octaves,
            a.tabs_session
                .original_fretted_tuning_midi()
                .map(|t| t.to_vec()),
            tab,
            a.custom_tunings.clone(),
            kit_ctx,
        )
    };
    let (Some(presets_tabs), Some(list)) = (presets_tabs_opt, presets_list_opt) else {
        return;
    };
    presets_tabs.set_active(active_tab);
    clear_box(&list);

    let mut orig_marked_in_presets = false;

    for preset in presets_for_instrument(active_tab) {
        let is_orig = orig_tab_tuning.as_deref() == Some(preset.tuning_midi);
        if is_orig {
            orig_marked_in_presets = true;
        }
        let selected = eff_tuning.as_slice() == preset.tuning_midi;
        let btn = Button::new();
        kit::add_class(&btn, UiClass::BtnCardRow);
        kit::set_state(&btn, UiState::Selected, selected);
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        let name_txt = if is_orig {
            format!("{} (.gp)", preset.name)
        } else {
            preset.name.to_string()
        };
        let nm = Label::builder()
            .label(&name_txt)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&nm, UiClass::TextBody);
        let meta = Label::builder()
            .label(format_tuning_low_to_high(preset.tuning_midi))
            .xalign(1.0)
            .build();
        kit::add_class(&meta, UiClass::TextMono);
        kit::add_class(&meta, UiClass::TextMuted);
        row.append(&nm);
        row.append(&meta);
        btn.set_child(Some(&row));
        if is_orig {
            kit_ctx.register_help(&btn, orig_tab_help());
        }
        let app_p = app.clone();
        let target_midi = preset.tuning_midi.to_vec();
        btn.connect_clicked(move |_| {
            {
                let mut a = app_p.borrow_mut();
                a.tuner_save_open = false;
                a.tuner_draft_name.clear();
                a.tuner_tuning_tab = None;
            }
            set_floating_submenu_open(&app_p, OverlayId::TunerPresets, false);
            apply_tuner_tuning(&app_p, target_midi.clone(), fold_octaves);
        });
        list.append(&btn);
    }

    for ct in custom_tunings
        .iter()
        .filter(|c| c.tuning_midi.len() == active_tab.string_count())
    {
        let is_orig = orig_tab_tuning.as_deref() == Some(ct.tuning_midi.as_slice());
        if is_orig {
            orig_marked_in_presets = true;
        }
        let selected = eff_tuning.as_slice() == ct.tuning_midi.as_slice();
        let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
        let sel_btn = Button::new();
        kit::add_class(&sel_btn, UiClass::BtnCardRow);
        kit::set_state(&sel_btn, UiState::Selected, selected);
        sel_btn.set_hexpand(true);
        sel_btn.set_focusable(false);
        sel_btn.set_focus_on_click(false);
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        let name_txt = if is_orig {
            format!("{} (.gp)", ct.name)
        } else {
            ct.name.clone()
        };
        let nm = Label::builder()
            .label(&name_txt)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&nm, UiClass::TextBody);
        let meta = Label::builder()
            .label(format_tuning_low_to_high(&ct.tuning_midi))
            .xalign(1.0)
            .build();
        kit::add_class(&meta, UiClass::TextMono);
        kit::add_class(&meta, UiClass::TextMuted);
        row.append(&nm);
        row.append(&meta);
        sel_btn.set_child(Some(&row));
        if is_orig {
            kit_ctx.register_help(&sel_btn, orig_tab_help());
        }
        let app_cp = app.clone();
        let target_midi = ct.tuning_midi.clone();
        sel_btn.connect_clicked(move |_| {
            {
                let mut a = app_cp.borrow_mut();
                a.tuner_save_open = false;
                a.tuner_draft_name.clear();
                a.tuner_tuning_tab = None;
            }
            set_floating_submenu_open(&app_cp, OverlayId::TunerPresets, false);
            apply_tuner_tuning(&app_cp, target_midi.clone(), fold_octaves);
        });
        let del_ib = kit::icon_btn(
            UiIcon::Close,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Delete custom tuning",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        kit::set_state(&del_ib.button, UiState::Compact, true);
        del_ib.button.set_focusable(false);
        del_ib.button.set_focus_on_click(false);
        let app_del = app.clone();
        let del_name = ct.name.clone();
        del_ib.button.connect_clicked(move |_| {
            delete_custom_tuning_by_name(&app_del, &del_name);
        });
        row_wrap.append(&sel_btn);
        row_wrap.append(&del_ib.button);
        list.append(&row_wrap);
    }

    if let Some(ref orig) = orig_tab_tuning
        && orig.len() == active_tab.string_count()
        && !orig_marked_in_presets
    {
        let selected = eff_tuning == *orig;
        let orig_btn = Button::new();
        kit::add_class(&orig_btn, UiClass::BtnCardRow);
        kit::set_state(&orig_btn, UiState::Selected, selected);
        orig_btn.set_focusable(false);
        orig_btn.set_focus_on_click(false);
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        let nm = Label::builder()
            .label("Original (.gp)")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&nm, UiClass::TextBody);
        let meta = Label::builder()
            .label(format_tuning_low_to_high(orig))
            .xalign(1.0)
            .build();
        kit::add_class(&meta, UiClass::TextMono);
        kit::add_class(&meta, UiClass::TextMuted);
        row.append(&nm);
        row.append(&meta);
        orig_btn.set_child(Some(&row));
        kit_ctx.register_help(&orig_btn, orig_tab_help());
        let app_o = app.clone();
        let orig_midi = orig.clone();
        orig_btn.connect_clicked(move |_| {
            {
                let mut a = app_o.borrow_mut();
                a.tuner_save_open = false;
                a.tuner_draft_name.clear();
                a.tuner_tuning_tab = None;
            }
            set_floating_submenu_open(&app_o, OverlayId::TunerPresets, false);
            apply_tuner_tuning(&app_o, orig_midi.clone(), fold_octaves);
        });
        list.append(&orig_btn);
    }
}

pub(super) fn rebuild_tuner_tuning_ui(app: &Rc<RefCell<App>>) {
    let (
        handles_opt,
        eff_tuning,
        fold_octaves,
        orig_tab_tuning,
        is_retuned,
        transpose,
        report,
        custom_tunings,
        save_open,
        draft_name,
        captured_low_to_high,
        inferred_tuning,
        kit_ctx,
    ) = {
        let a = app.borrow();
        let eff_tuning = a.tuner_tuning_midi.clone();
        let inferred_tuning = a.tuner_detector.infer_tuning_high_to_low(&eff_tuning);
        let kit_ctx = kit::UiKitContext::new(a.theme_registry.clone());
        kit_ctx.set_help_hook(a.help_ctrl.as_hook());
        (
            a.shell.as_ref().map(|s| {
                (
                    s.drawers.tuner.detected_row.clone(),
                    s.drawers.tuner.detected_lbl.clone(),
                    s.drawers.tuner.hdr_actions.clone(),
                    s.drawers.tuner.preset_name_lbl.clone(),
                    s.drawers.tuner.preset_notes_lbl.clone(),
                    s.drawers.tuner.apply_detected_btn.clone(),
                    s.drawers.tuner.tuning_body.clone(),
                )
            }),
            eff_tuning,
            a.tuner_fold_octaves,
            a.tabs_session
                .original_fretted_tuning_midi()
                .map(|t| t.to_vec()),
            a.tabs_session.is_retune_active(),
            a.player().transpose(),
            a.tabs_session.active_retune_report(),
            a.custom_tunings.clone(),
            a.tuner_save_open,
            a.tuner_draft_name.clone(),
            a.tuner_detector.captured_low_to_high().to_vec(),
            inferred_tuning,
            kit_ctx,
        )
    };
    let Some((
        detected_row,
        detected_lbl,
        hdr_actions,
        preset_name_lbl,
        preset_notes_lbl,
        apply_detected_btn,
        body,
    )) = handles_opt
    else {
        return;
    };
    clear_box(&hdr_actions);
    clear_box(&body);

    if captured_low_to_high.is_empty() {
        detected_row.set_visible(false);
    } else {
        let notes = captured_low_to_high
            .iter()
            .map(|&m| format_note_with_octave(m))
            .collect::<Vec<_>>()
            .join(" ");
        let txt = if let Some(ref inf) = inferred_tuning
            && let Some(name) = match_tuning_name(inf, &custom_tunings)
        {
            format!("Tuned: {notes} · {name}")
        } else {
            format!("Tuned: {notes}")
        };
        detected_lbl.set_text(&txt);
        detected_row.set_visible(true);
    }

    let show_apply = inferred_tuning
        .as_ref()
        .is_some_and(|inf| inf != &eff_tuning);
    apply_detected_btn.set_visible(show_apply);

    let matched_name = match_tuning_name(&eff_tuning, &custom_tunings);
    let readout = format_tuning_low_to_high(&eff_tuning);
    let display_name = if let Some(name) = matched_name {
        name
    } else if orig_tab_tuning.as_deref() == Some(eff_tuning.as_slice()) {
        "Original (.gp)"
    } else {
        "Custom"
    };
    preset_name_lbl.set_text(display_name);
    preset_notes_lbl.set_text(&readout);

    if let Some(ref orig) = orig_tab_tuning {
        if eff_tuning != *orig {
            let match_btn = kit::action_btn(
                "Match .gp",
                None,
                ButtonVariant::Ghost,
                Some(HelpSpec {
                    title: "Match original tab tuning",
                    shortcut: None,
                    body: Some("Set the tuner to the active Guitar Pro part's original tuning."),
                }),
                &kit_ctx,
            );
            match_btn.set_focusable(false);
            match_btn.set_focus_on_click(false);
            let app_m = app.clone();
            let orig_m = orig.clone();
            match_btn.connect_clicked(move |_| {
                {
                    let mut a = app_m.borrow_mut();
                    a.tuner_tuning_tab = None;
                    a.tuner_save_open = false;
                    a.tuner_draft_name.clear();
                }
                set_floating_submenu_open(&app_m, OverlayId::TunerPresets, false);
                apply_tuner_tuning(&app_m, orig_m.clone(), fold_octaves);
            });
            hdr_actions.append(&match_btn);
        } else {
            let tab_pill = kit::pill_label("Tab (.gp)", Tone::Ok, None, &kit_ctx);
            tab_pill.set_valign(Align::Center);
            hdr_actions.append(&tab_pill);
        }
    }

    if matched_name.is_none() && !save_open {
        let save_toggle = kit::action_btn(
            "Save",
            Some(UiIcon::Plus),
            ButtonVariant::Ghost,
            Some(HelpSpec {
                title: "Save custom tuning",
                shortcut: None,
                body: Some("Save this tuning for reuse across songs and parts."),
            }),
            &kit_ctx,
        );
        save_toggle.set_focusable(false);
        save_toggle.set_focus_on_click(false);
        let app_sv = app.clone();
        save_toggle.connect_clicked(move |_| {
            set_floating_submenu_open(&app_sv, OverlayId::TunerPresets, false);
            app_sv.borrow_mut().tuner_save_open = true;
            rebuild_tuner_tuning_ui(&app_sv);
            reposition_open_toolbar_dropdowns(&app_sv.borrow());
        });
        hdr_actions.append(&save_toggle);
    }

    // Physical-Instrument Target warning banner when both Re-Tuning and Transpose != 0 are active.
    if is_retuned && transpose != 0 {
        let banner = Label::builder()
            .label(format!(
                "Transpose {transpose:+} st active: frets recalculate for this physical tuning."
            ))
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&banner, UiClass::Banner);
        kit::set_tone(&banner, Tone::Warn);
        body.append(&banner);
    }

    // Inline custom tuning save form
    if save_open && matched_name.is_none() {
        let save_row = gtk4::Box::new(Orientation::Horizontal, 4);
        let entry = Entry::new();
        entry.set_placeholder_text(Some("Tuning name"));
        entry.set_text(&draft_name);
        entry.set_hexpand(true);
        kit::add_class(&entry, UiClass::Input);
        let app_ch = app.clone();
        entry.connect_changed(move |e| {
            app_ch.borrow_mut().tuner_draft_name = e.text().to_string();
        });
        let app_ent = app.clone();
        entry.connect_activate(move |e| {
            let txt = e.text().to_string();
            save_custom_tuning_from_draft(&app_ent, &txt);
        });
        connect_dropdown_entry_focus_leave(&entry, app, OverlayId::Tuner, |_, _| {});
        let confirm_btn = kit::action_btn("Save", None, ButtonVariant::Primary, None, &kit_ctx);
        confirm_btn.set_focusable(false);
        confirm_btn.set_focus_on_click(false);
        let app_ok = app.clone();
        let entry_ok = entry.clone();
        confirm_btn.connect_clicked(move |_| {
            let txt = entry_ok.text().to_string();
            save_custom_tuning_from_draft(&app_ok, &txt);
        });
        let cancel_ib = kit::icon_btn(
            UiIcon::Close,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Cancel saving tuning",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        cancel_ib.button.set_focusable(false);
        cancel_ib.button.set_focus_on_click(false);
        let app_cn = app.clone();
        cancel_ib.button.connect_clicked(move |_| {
            {
                let mut a = app_cn.borrow_mut();
                a.tuner_save_open = false;
                a.tuner_draft_name.clear();
            }
            rebuild_tuner_tuning_ui(&app_cn);
        });
        save_row.append(&entry);
        save_row.append(&confirm_btn);
        save_row.append(&cancel_ib.button);
        body.append(&save_row);
    }

    // Per-string tuner cards (low-to-high display order)
    let cards_row = gtk4::Box::new(Orientation::Horizontal, 4);
    cards_row.set_homogeneous(true);
    let n_str = eff_tuning.len();
    for disp_idx in 0..n_str {
        let high_to_low_idx = n_str - 1 - disp_idx;
        let midi = eff_tuning[high_to_low_idx];
        let card = gtk4::Box::new(Orientation::Vertical, 3);
        kit::add_class(&card, UiClass::Card);
        card.set_halign(Align::Fill);
        card.set_hexpand(true);

        let up_ib = kit::icon_btn(
            UiIcon::Plus,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Raise string pitch",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        kit::set_state(&up_ib.button, UiState::Compact, true);
        up_ib.button.set_focusable(false);
        up_ib.button.set_focus_on_click(false);
        up_ib.button.set_sensitive(midi < MAX_OPEN_MIDI);
        let app_up = app.clone();
        let next_up = eff_tuning.clone();
        up_ib.button.connect_clicked(move |_| {
            let mut t = next_up.clone();
            t[high_to_low_idx] = clamp_open_midi(t[high_to_low_idx] + 1);
            apply_tuner_tuning(&app_up, t, fold_octaves);
        });

        let note_lbl = Label::builder()
            .label(format_note_with_octave(midi))
            .halign(Align::Center)
            .build();
        kit::add_class(&note_lbl, UiClass::TextMono);

        let dn_ib = kit::icon_btn(
            UiIcon::Minus,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Lower string pitch",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        kit::set_state(&dn_ib.button, UiState::Compact, true);
        dn_ib.button.set_focusable(false);
        dn_ib.button.set_focus_on_click(false);
        dn_ib.button.set_sensitive(midi > MIN_OPEN_MIDI);
        let app_dn = app.clone();
        let next_dn = eff_tuning.clone();
        dn_ib.button.connect_clicked(move |_| {
            let mut t = next_dn.clone();
            t[high_to_low_idx] = clamp_open_midi(t[high_to_low_idx] - 1);
            apply_tuner_tuning(&app_dn, t, fold_octaves);
        });

        card.append(&up_ib.button);
        card.append(&note_lbl);
        card.append(&dn_ib.button);
        cards_row.append(&card);
    }
    body.append(&cards_row);

    // Tab-only footer behind hairline divider: octave-fold switch + live diagnostic pills.
    if orig_tab_tuning.is_some() {
        let footer_sep = gtk4::Separator::new(Orientation::Horizontal);
        kit::add_class(&footer_sep, UiClass::Divider);
        body.append(&footer_sep);

        let fold_row = kit::switch_row(
            "Fold out-of-range by octave",
            fold_octaves,
            Some(HelpSpec {
                title: "Octave fold",
                shortcut: None,
                body: Some("Shift out-of-range notes by 12 semitones into playable range."),
            }),
            &kit_ctx,
            {
                let app_f = app.clone();
                let cur_tuning = eff_tuning.clone();
                move |enabled| {
                    apply_tuner_tuning(&app_f, cur_tuning.clone(), enabled);
                }
            },
        );
        body.append(&fold_row.row);

        let diag_row = gtk4::FlowBox::new();
        diag_row.set_selection_mode(gtk4::SelectionMode::None);
        diag_row.set_row_spacing(4);
        diag_row.set_column_spacing(4);
        if !is_retuned || report.is_clean() {
            diag_row.insert(
                &kit::pill_label("All in range", Tone::Ok, None, &kit_ctx),
                -1,
            );
        } else {
            if report.out_of_range_count > 0 {
                diag_row.insert(
                    &kit::pill_label(
                        &format!("{} out of range", report.out_of_range_count),
                        Tone::Danger,
                        None,
                        &kit_ctx,
                    ),
                    -1,
                );
            }
            if report.octave_folded_count > 0 {
                diag_row.insert(
                    &kit::pill_label(
                        &format!("{} folded", report.octave_folded_count),
                        Tone::Accent,
                        None,
                        &kit_ctx,
                    ),
                    -1,
                );
            }
            if report.degraded_bend_count > 0 {
                diag_row.insert(
                    &kit::pill_label(
                        &format!("{} degraded bend", report.degraded_bend_count),
                        Tone::Warn,
                        None,
                        &kit_ctx,
                    ),
                    -1,
                );
            }
        }
        body.append(&diag_row);
    }

    rebuild_tuner_presets_menu(app);
}

pub(super) fn plan_tuner_open_mute(avail: bool, was_muted: bool) -> (bool, bool) {
    if avail && !was_muted {
        (true, true)
    } else {
        (false, false)
    }
}

pub(super) fn plan_tuner_close_unmute(tuner_muted_bias: &mut bool) -> bool {
    let should_unmute = *tuner_muted_bias;
    *tuner_muted_bias = false;
    should_unmute
}

pub(super) fn restore_bias_mute_after_tuner(a: &mut App) {
    a.tuner_suppress_unmute.store(false, Ordering::Release);
    if plan_tuner_close_unmute(&mut a.tuner_muted_bias) {
        a.inst_vol_muted = false;
        a.inst_audio.request_set_mute(false);
        refresh_instrument_vol_widgets(a);
        refresh_bias_btn(a);
        refresh_bias_route_widgets(a);
    }
}

pub(super) fn plan_tuner_open_async_mute(
    tuner_open: bool,
    live_muted: bool,
    tuner_muted_bias: &mut bool,
) -> bool {
    if !tuner_open {
        return false;
    }
    let (remember_unmute, send_mute) = plan_tuner_open_mute(true, live_muted);
    if send_mute {
        *tuner_muted_bias = remember_unmute;
        true
    } else {
        false
    }
}

pub(super) fn set_tuner_a4(app: &Rc<RefCell<App>>, hz: f64) {
    let clamped = hz.round().clamp(MIN_A4_HZ, MAX_A4_HZ);
    let mut a = app.borrow_mut();
    a.tuner_a4_hz = clamped;
    a.tuner_engine.set_a4_hz(clamped);
    if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.drawers.tuner.ref_lbl) {
        lbl.set_text(&format!("A4 {}", clamped as i32));
    }
    if let Some(cv) = a.shell.as_ref().map(|_s| &_s.drawers.tuner.canvas) {
        cv.queue_draw();
    }
}

pub(super) fn refresh_tuner_btn(a: &App) {
    if let Some(btn) = a.shell.as_ref().map(|_s| &_s.drawers.tuner.btn) {
        kit::set_state(
            btn,
            kit::UiState::Active,
            a.dropdowns.is_pinned(OverlayId::Tuner),
        );
    }
    if let Some(ic) = a.shell.as_ref().map(|_s| &_s.drawers.tuner.icon) {
        ic.queue_draw();
    }
}

pub(super) fn clear_tuner_readout(a: &mut App) {
    a.tuner_pitch = None;
    a.tuner_active = false;
    a.tuner_level = 0.0;
    a.tuner_error = None;
    if let Some(cv) = a.shell.as_ref().map(|_s| &_s.drawers.tuner.canvas) {
        cv.queue_draw();
    }
}

pub(super) fn draw_tuner_gauge(cr: &Context, w: f64, h: f64, a: &App) {
    let pal = a.theme_registry.palette();

    // Card background
    icons::rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 7.0);
    kit::cairo_set_color(cr, pal.surface_well, 1.0);
    let _ = cr.fill_preserve();
    kit::cairo_set_color(cr, pal.border, 1.0);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    if let Some(ref err) = a.tuner_error {
        kit::cairo_set_color(cr, pal.sem_red, 0.95);
        cr.select_font_face(
            "sans-serif",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        cr.set_font_size(12.0);
        let title = "No DI input found";
        if let Ok(ext) = cr.text_extents(title) {
            cr.move_to((w - ext.width()) * 0.5 - ext.x_bearing(), h * 0.44);
            let _ = cr.show_text(title);
        }
        kit::cairo_set_color(cr, pal.fg_secondary, 0.9);
        cr.select_font_face(
            "sans-serif",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Normal,
        );
        cr.set_font_size(10.0);
        let first_line = err.lines().next().unwrap_or(err.as_str());
        let clipped: String = if first_line.chars().count() > 36 {
            format!("{}…", first_line.chars().take(35).collect::<String>())
        } else {
            first_line.to_string()
        };
        if let Ok(ext) = cr.text_extents(&clipped) {
            cr.move_to((w - ext.width()) * 0.5 - ext.x_bearing(), h * 0.60);
            let _ = cr.show_text(&clipped);
        }
        return;
    }

    // Quiet indicator while BIAS FX 2 output is muted for tuning.
    if a.tuner_muted_bias || a.inst_vol_muted {
        cr.select_font_face(
            "monospace",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        cr.set_font_size(8.5);
        let tag = "BIAS muted";
        if let Ok(ext) = cr.text_extents(tag) {
            kit::cairo_set_color(cr, pal.fg_muted, 0.9);
            cr.move_to(w - 10.0 - ext.width() - ext.x_bearing(), 14.0);
            let _ = cr.show_text(tag);
        }
    }

    let emerald = pal.sem_green;
    let amber = pal.sem_amber;
    let coral = pal.sem_red;
    let dim_hold = pal.fg_muted;
    let idle_col = pal.border_strong;

    let pitch = a.tuner_pitch;
    let active = a.tuner_active;
    let status_col = match pitch {
        None => idle_col,
        Some(_) if !active => dim_hold,
        Some(p) if p.cents.abs() <= 5.0 => emerald,
        Some(p) if p.cents.abs() <= 15.0 => amber,
        Some(_) => coral,
    };

    // 1. Large Note + Octave
    let note_y = 48.0;
    kit::cairo_set_color(cr, status_col, 1.0);
    if let Some(p) = pitch {
        cr.select_font_face(
            "sans-serif",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        cr.set_font_size(44.0);
        let n_ext = cr.text_extents(p.note_name).ok();
        let n_w = n_ext.map(|e| e.x_advance()).unwrap_or(28.0);
        let oct_str = p.octave.to_string();
        cr.set_font_size(18.0);
        let o_ext = cr.text_extents(&oct_str).ok();
        let o_w = o_ext.map(|e| e.x_advance()).unwrap_or(10.0);
        let start_x = (w - (n_w + o_w + 1.0)) * 0.5;
        cr.set_font_size(44.0);
        cr.move_to(start_x, note_y);
        let _ = cr.show_text(p.note_name);
        cr.set_font_size(18.0);
        kit::cairo_set_color(cr, status_col, 0.85);
        cr.move_to(start_x + n_w + 1.0, note_y + 2.0);
        let _ = cr.show_text(&oct_str);
    } else {
        cr.select_font_face(
            "sans-serif",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        cr.set_font_size(38.0);
        if let Ok(ext) = cr.text_extents("—") {
            cr.move_to((w - ext.width()) * 0.5 - ext.x_bearing(), note_y - 4.0);
            let _ = cr.show_text("—");
        }
    }

    // 2. Precision -50¢ .. +50¢ meter bar
    let meter_y = 76.0;
    let x0 = 26.0;
    let x1 = w - 26.0;
    let cx = w * 0.5;
    let half_w = (x1 - x0) * 0.5;

    // Subtle track
    icons::rounded_rect(cr, x0, meter_y - 3.0, x1 - x0, 6.0, 3.0);
    kit::cairo_set_color(cr, pal.border, 1.0);
    let _ = cr.fill();

    // Emerald center target zone (±5¢)
    let zone_half = half_w * (5.0 / 50.0);
    icons::rounded_rect(cr, cx - zone_half, meter_y - 3.0, zone_half * 2.0, 6.0, 2.0);
    kit::cairo_set_color(cr, emerald, 0.28);
    let _ = cr.fill();

    // Tick marks every 10¢
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    for step in -5i32..=5 {
        let tx = cx + (step as f64 / 5.0) * half_w;
        let is_major = step == 0 || step.abs() == 5;
        let tick_h = if step == 0 {
            9.0
        } else if is_major {
            6.5
        } else {
            4.5
        };
        if step == 0 {
            kit::cairo_set_color(cr, emerald, 0.85);
            cr.set_line_width(1.6);
        } else {
            kit::cairo_set_color(cr, pal.fg_muted, 0.85);
            cr.set_line_width(1.0);
        }
        cr.move_to(tx, meter_y - tick_h);
        cr.line_to(tx, meter_y + tick_h);
        let _ = cr.stroke();
    }

    // Flat / Sharp end symbols (drawn as Cairo vectors to avoid missing font glyphs)
    let flat_lit = active && pitch.map(|p| p.cents < -5.0).unwrap_or(false);
    let sharp_lit = active && pitch.map(|p| p.cents > 5.0).unwrap_or(false);
    let fc = if flat_lit { status_col } else { pal.fg_muted };
    kit::cairo_set_color(cr, fc, 1.0);
    cr.set_line_width(1.3);
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    {
        let fx = 11.0;
        let fy = meter_y;
        cr.move_to(fx, fy - 5.2);
        cr.line_to(fx, fy + 4.2);
        cr.curve_to(fx + 3.8, fy + 3.2, fx + 4.6, fy + 0.0, fx + 2.4, fy - 0.6);
        cr.curve_to(fx + 1.0, fy - 1.0, fx + 0.2, fy - 0.2, fx, fy + 0.4);
        let _ = cr.stroke();
    }
    let sc = if sharp_lit { status_col } else { pal.fg_muted };
    kit::cairo_set_color(cr, sc, 1.0);
    cr.set_line_width(1.2);
    {
        let sx = w - 12.0;
        let sy = meter_y;
        cr.move_to(sx - 1.7, sy - 4.4);
        cr.line_to(sx - 1.7, sy + 4.4);
        cr.move_to(sx + 1.7, sy - 4.4);
        cr.line_to(sx + 1.7, sy + 4.4);
        cr.move_to(sx - 3.6, sy - 1.2);
        cr.line_to(sx + 3.6, sy - 2.4);
        cr.move_to(sx - 3.6, sy + 2.4);
        cr.line_to(sx + 3.6, sy + 1.2);
        let _ = cr.stroke();
    }

    // Indicator needle/pill
    if let Some(p) = pitch {
        let frac = (p.cents / 50.0).clamp(-1.0, 1.0);
        let nx = cx + frac * half_w;
        if active && p.cents.abs() <= 5.0 {
            kit::cairo_set_color(cr, emerald, 0.28);
            cr.arc(nx, meter_y, 9.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        icons::rounded_rect(cr, nx - 3.0, meter_y - 11.0, 6.0, 22.0, 3.0);
        kit::cairo_set_color(cr, status_col, 1.0);
        let _ = cr.fill();
    }

    // 3. Numeric readout row (cents left, Hz right)
    let read_y = h - 20.0;
    cr.select_font_face(
        "monospace",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(11.0);
    let (cents_txt, hz_txt, txt_col) = match pitch {
        Some(p) => (
            format!("{:+.1}¢", p.cents),
            format!("{:.1} Hz", p.freq_hz),
            if active { status_col } else { dim_hold },
        ),
        None => ("—".to_string(), "—".to_string(), pal.fg_muted),
    };
    kit::cairo_set_color(cr, txt_col, 1.0);
    cr.move_to(14.0, read_y);
    let _ = cr.show_text(&cents_txt);
    kit::cairo_set_color(
        cr,
        pal.fg_secondary,
        if pitch.is_some() { 1.0 } else { 0.55 },
    );
    if let Ok(ext) = cr.text_extents(&hz_txt) {
        cr.move_to(w - 14.0 - ext.width() - ext.x_bearing(), read_y);
        let _ = cr.show_text(&hz_txt);
    }

    // 4. Thin DI input level bar along bottom
    let lvl = a.tuner_level.clamp(0.0, 1.0) as f64;
    let bar_x = 12.0;
    let bar_w = w - 24.0;
    let bar_y = h - 9.0;
    let bar_h = 3.0;
    icons::rounded_rect(cr, bar_x, bar_y, bar_w, bar_h, 1.5);
    kit::cairo_set_color(cr, pal.border, 1.0);
    let _ = cr.fill();
    if lvl > 0.01 {
        let lc = if lvl > 0.78 { amber } else { emerald };
        icons::rounded_rect(cr, bar_x, bar_y, (bar_w * lvl).max(3.0), bar_h, 1.5);
        kit::cairo_set_color(cr, lc, 0.9);
        let _ = cr.fill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_tuner_auto_mute_preserves_prior_state() {
        // BIAS available & unmuted before tuning -> mutes on open, unmutes once on close
        let (mut remember, send_mute) = plan_tuner_open_mute(true, false);
        assert!(remember);
        assert!(send_mute);
        assert!(plan_tuner_close_unmute(&mut remember));
        assert!(!remember);
        assert!(!plan_tuner_close_unmute(&mut remember));

        // BIAS available & already muted before tuning -> stays muted on close
        let (mut remember, send_mute) = plan_tuner_open_mute(true, true);
        assert!(!remember);
        assert!(!send_mute);
        assert!(!plan_tuner_close_unmute(&mut remember));

        // BIAS unavailable -> neither mutes nor unmutes
        let (mut remember, send_mute) = plan_tuner_open_mute(false, false);
        assert!(!remember);
        assert!(!send_mute);
        assert!(!plan_tuner_close_unmute(&mut remember));
    }

    #[test]
    fn test_tuner_async_mute_respects_open_state_and_preserves_prior_mute() {
        // Refresh arrives after tuner already closed -> never mutes or sets remember flag.
        let mut remember = false;
        assert!(!plan_tuner_open_async_mute(false, false, &mut remember));
        assert!(!remember);

        // Open, BIAS available and unmuted -> mutes and remembers to unmute on close.
        let mut remember = false;
        assert!(plan_tuner_open_async_mute(true, false, &mut remember));
        assert!(remember);

        // Follow-up refresh arrives while tuner is open and stream is now muted -> keeps remember=true.
        assert!(!plan_tuner_open_async_mute(true, true, &mut remember));
        assert!(remember);
        assert!(plan_tuner_close_unmute(&mut remember));
        assert!(!remember);

        // Open, BIAS was already muted externally -> neither mutes nor sets remember=true.
        let mut remember = false;
        assert!(!plan_tuner_open_async_mute(true, true, &mut remember));
        assert!(!remember);
    }
}
