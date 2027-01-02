use super::audio_popovers::{make_themed_icon_btn, metronome_sound_label};
use super::shell;
use super::{
    App, adjust_transpose, append_recall_settings_section, click_toggle_toolbar_dropdown,
    connect_dropdown_entry_focus_leave, format_transpose_semitones, kit,
    refresh_metro_dropdown_widgets, refresh_tabs_sourcing_ui, run, schedule_prefs_save,
    select_metronome_sound, set_app_settings_open, set_compact_overflow_open, set_songs_open,
    set_toolbar_dropdown_open, set_transpose, toggle_global_metronome,
    wire_toolbar_dropdown_motion,
};
use crate::bias_library::BiasLibrary;
use crate::click_audio;
use crate::icons::{self, UiIcon, draw_ui_icon};
use crate::prefs;
use crate::toolbar_dropdowns::{DropdownAlign, OverlayId};
use gtk4::prelude::*;
use gtk4::{
    Align, Button, CenterBox, DrawingArea, Entry, FileDialog, Label, Orientation, Overlay,
    PolicyType, Scale, ScrolledWindow, gio,
};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) struct CompactOverflowView {
    pub(super) btn: Button,
    pub(super) icon: kit::IconView,
    pub(super) drawer: gtk4::Box,
    pub(super) stack: gtk4::Stack,
    pub(super) tr_lbl: Label,
    pub(super) met_toggle: (Button, DrawingArea),
    pub(super) met_scale: Scale,
    pub(super) met_pct: Label,
    pub(super) met_sound_btns: Vec<(click_audio::MetronomeSound, Button, DrawingArea)>,
}

pub(super) struct HeaderView {
    pub(super) card_overlay: Overlay,
    pub(super) player_overlay: Overlay,
    pub(super) player_card: gtk4::Box,
    pub(super) sheet_host: kit::SheetHost,
    pub(super) top_dock: gtk4::Box,
    pub(super) songs_btn: Button,
    pub(super) app_settings_btn: Button,
    pub(super) app_settings_icon: DrawingArea,
    pub(super) app_settings_drawer: gtk4::Box,
    pub(super) overflow: CompactOverflowView,
    pub(super) compact_mode: bool,
}

pub(super) fn build_compact_overflow_popover(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
    is_compact: bool,
) -> CompactOverflowView {
    let overflow_ib = kit::icon_btn(
        UiIcon::More,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "More tools",
            shortcut: None,
            body: Some("Transpose, Metronome, Tuner & Scenes"),
        },
        ctx,
    );
    let btn = overflow_ib.button;
    let icon = overflow_ib.icon;
    btn.set_visible(is_compact);

    let frame = kit::popover_frame(DropdownAlign::Start, 236);
    frame.root.set_valign(Align::Start);
    frame.root.set_visible(false);

    let stack = gtk4::Stack::new();
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);
    stack.set_transition_type(gtk4::StackTransitionType::None);

    let menu = gtk4::Box::new(Orientation::Vertical, 4);
    let make_nav_row =
        |label: &'static str, nav_icon: UiIcon, page: &'static str, st: &gtk4::Stack| -> Button {
            let row_btn = Button::new();
            row_btn.set_focusable(false);
            row_btn.set_focus_on_click(false);
            kit::add_class(&row_btn, kit::UiClass::BtnCardRow);
            let h = gtk4::Box::new(Orientation::Horizontal, 8);
            h.set_valign(Align::Center);
            let iv = kit::IconView::new(nav_icon, 16, &ctx.registry);
            let lbl = Label::new(Some(label));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);
            kit::add_class(&lbl, kit::UiClass::TextBody);
            let chev = kit::IconView::new(UiIcon::ChevronRight, 14, &ctx.registry);
            h.append(&iv.area);
            h.append(&lbl);
            h.append(&chev.area);
            row_btn.set_child(Some(&h));
            let st_c = st.clone();
            row_btn.connect_clicked(move |_| {
                st_c.set_visible_child_name(page);
            });
            row_btn
        };

    menu.append(&make_nav_row(
        "Transpose",
        UiIcon::Transpose,
        "transpose",
        &stack,
    ));
    menu.append(&make_nav_row(
        "Metronome",
        UiIcon::Metronome,
        "metronome",
        &stack,
    ));
    menu.append(&make_nav_row("Tuner", UiIcon::Tuner, "tuner", &stack));
    menu.append(&make_nav_row("Scenes / Edit", UiIcon::Edit, "edit", &stack));
    stack.add_named(&menu, Some("menu"));

    let make_sub_page = |title: &str, body: &gtk4::Box, st: &gtk4::Stack| -> gtk4::Box {
        let page = gtk4::Box::new(Orientation::Vertical, 6);
        let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
        kit::add_class(&hdr, kit::UiClass::PushHeader);
        let back_ib = kit::icon_btn(
            UiIcon::Back,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Back",
                shortcut: None,
                body: None,
            },
            ctx,
        );
        let st_c = st.clone();
        back_ib.button.connect_clicked(move |_| {
            st_c.set_visible_child_name("menu");
        });
        let title_lbl = Label::new(Some(title));
        title_lbl.set_xalign(0.0);
        title_lbl.set_hexpand(true);
        kit::add_class(&title_lbl, kit::UiClass::TextTitle);
        hdr.append(&back_ib.button);
        hdr.append(&title_lbl);
        page.append(&hdr);
        page.append(body);
        page
    };

    // Transpose sub-page (swap-in-place)
    let tr_body = gtk4::Box::new(Orientation::Horizontal, 4);
    tr_body.set_valign(Align::Center);
    let tr_minus = kit::icon_btn(
        UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Transpose down",
            shortcut: None,
            body: None,
        },
        ctx,
    );
    let tr_lbl = Label::new(Some(&format_transpose_semitones(
        app.borrow().player().transpose(),
    )));
    tr_lbl.set_hexpand(true);
    tr_lbl.set_xalign(0.5);
    kit::add_class(&tr_lbl, kit::UiClass::TextMono);
    let app_tm = app.clone();
    let tr_lbl_m = tr_lbl.clone();
    tr_minus.button.connect_clicked(move |_| {
        adjust_transpose(&app_tm, -1);
        tr_lbl_m.set_text(&format_transpose_semitones(
            app_tm.borrow().player().transpose(),
        ));
    });
    let tr_plus = kit::icon_btn(
        UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Transpose up",
            shortcut: None,
            body: None,
        },
        ctx,
    );
    let app_tp = app.clone();
    let tr_lbl_p = tr_lbl.clone();
    tr_plus.button.connect_clicked(move |_| {
        adjust_transpose(&app_tp, 1);
        tr_lbl_p.set_text(&format_transpose_semitones(
            app_tp.borrow().player().transpose(),
        ));
    });
    let tr_reset = kit::icon_btn(
        UiIcon::Reset,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Reset transpose",
            shortcut: None,
            body: None,
        },
        ctx,
    );
    let app_trr = app.clone();
    let tr_lbl_r = tr_lbl.clone();
    tr_reset.button.connect_clicked(move |_| {
        set_transpose(&app_trr, crate::mpv::DEFAULT_TRANSPOSE);
        tr_lbl_r.set_text(&format_transpose_semitones(
            app_trr.borrow().player().transpose(),
        ));
    });
    tr_body.append(&tr_minus.button);
    tr_body.append(&tr_lbl);
    tr_body.append(&tr_plus.button);
    tr_body.append(&tr_reset.button);
    stack.add_named(
        &make_sub_page("Transpose", &tr_body, &stack),
        Some("transpose"),
    );

    // Metronome sub-page (swap-in-place)
    let met_body = gtk4::Box::new(Orientation::Vertical, 6);
    let met_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let (met_toggle, met_toggle_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Toggle metronome",
            shortcut: None,
            body: None,
        },
        18,
        16,
        |a| {
            (
                UiIcon::Volume {
                    vol: a.metronome_volume.clamp(0, 100) as u8,
                    muted: !a.pb().metronome_enabled,
                },
                a.pb().metronome_enabled,
            )
        },
        {
            let app_c = app.clone();
            move || toggle_global_metronome(&app_c)
        },
    );
    kit::set_state(
        &met_toggle,
        kit::UiState::Active,
        app.borrow().pb().metronome_enabled,
    );
    let met_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    kit::add_class(&met_scale, kit::UiClass::Slider);
    met_scale.set_hexpand(true);
    met_scale.set_draw_value(false);
    met_scale.set_focusable(false);
    met_scale.set_value(app.borrow().metronome_volume as f64);
    let met_pct = Label::new(Some(&format!("{}%", app.borrow().metronome_volume)));
    kit::add_class(&met_pct, kit::UiClass::TextMono);
    met_pct.set_width_chars(4);
    met_pct.set_xalign(1.0);
    let app_ms = app.clone();
    let met_pct_c = met_pct.clone();
    met_scale.connect_value_changed(move |sc| {
        let v = sc.value().round().clamp(0.0, 100.0);
        met_pct_c.set_text(&format!("{}%", v as i32));
        {
            let mut a = app_ms.borrow_mut();
            a.metronome_volume = v as i32;
            a.core.audio_settings.set_click_volume_pct(v as f32);
            refresh_metro_dropdown_widgets(&a);
        }
        schedule_prefs_save(&app_ms, false);
    });
    met_row.append(&met_toggle);
    met_row.append(&met_scale);
    met_row.append(&met_pct);
    met_body.append(&met_row);
    let met_sounds = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&met_sounds, kit::UiClass::MixBar);
    met_sounds.set_halign(Align::Center);
    let init_ov_sound = app.borrow().metronome_sound;
    let mut met_sound_btns = Vec::new();
    for &sound in click_audio::MetronomeSound::ALL {
        let sb = Button::new();
        kit::add_class(&sb, kit::UiClass::MixBtn);
        sb.set_focusable(false);
        sb.set_focus_on_click(false);
        let si = DrawingArea::new();
        si.set_content_width(22);
        si.set_content_height(18);
        si.set_halign(Align::Center);
        si.set_valign(Align::Center);
        si.set_can_target(false);
        let app_si = app.clone();
        si.set_draw_func(move |_da, cr, w, h| {
            let a = app_si.borrow();
            let pal = shell::try_ui_shell()
                .map(|s| s.theme_registry.palette())
                .unwrap_or_else(|| crate::theme::resolve_palette(a.theme_mode).0);
            draw_ui_icon(
                cr,
                w as f64,
                h as f64,
                UiIcon::MetronomeSound(sound),
                &pal,
                a.metronome_sound == sound,
            );
        });
        ctx.registry.register_area(&si);
        sb.set_child(Some(&si));
        let app_ps = app.clone();
        sb.connect_clicked(move |_| select_metronome_sound(&app_ps, sound));
        ctx.register_help(
            &sb,
            kit::HelpSpec {
                title: metronome_sound_label(sound),
                shortcut: None,
                body: None,
            },
        );
        kit::set_state(&sb, kit::UiState::Active, sound == init_ov_sound);
        met_sounds.append(&sb);
        met_sound_btns.push((sound, sb, si));
    }
    met_body.append(&met_sounds);
    stack.add_named(
        &make_sub_page("Metronome", &met_body, &stack),
        Some("metronome"),
    );

    // Tuner sub-page (swap-in-place)
    let tun_body = gtk4::Box::new(Orientation::Vertical, 6);
    let open_tuner_btn = kit::action_btn(
        "Open Full Tuner",
        Some(UiIcon::Tuner),
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Open chromatic tuner",
            shortcut: None,
            body: None,
        }),
        ctx,
    );
    let app_ot = app.clone();
    open_tuner_btn.connect_clicked(move |_| {
        set_compact_overflow_open(&app_ot, false);
        set_toolbar_dropdown_open(&app_ot, OverlayId::Tuner, true);
    });
    tun_body.append(&open_tuner_btn);
    stack.add_named(&make_sub_page("Tuner", &tun_body, &stack), Some("tuner"));

    // Edit / Scenes sub-page (swap-in-place)
    let edit_body = gtk4::Box::new(Orientation::Vertical, 6);
    let open_edit_btn = kit::action_btn(
        "Edit Scenes",
        Some(UiIcon::Edit),
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Open scene & preset editor",
            shortcut: None,
            body: None,
        }),
        ctx,
    );
    let app_oe = app.clone();
    open_edit_btn.connect_clicked(move |_| {
        set_compact_overflow_open(&app_oe, false);
        set_toolbar_dropdown_open(&app_oe, OverlayId::Edit, true);
    });
    edit_body.append(&open_edit_btn);
    stack.add_named(
        &make_sub_page("Scenes / Edit", &edit_body, &stack),
        Some("edit"),
    );

    stack.set_visible_child_name("menu");
    frame.zone_1.append(&stack);

    let app_ob = app.clone();
    btn.connect_clicked(move |_| {
        let next_open = !app_ob
            .borrow()
            .core
            .dropdowns
            .is_open(OverlayId::CompactOverflow);
        set_compact_overflow_open(&app_ob, next_open);
    });

    CompactOverflowView {
        btn,
        icon,
        drawer: frame.root,
        stack,
        tr_lbl,
        met_toggle: (met_toggle, met_toggle_icon),
        met_scale,
        met_pct,
        met_sound_btns,
    }
}

pub(super) fn build_app_settings_drawer(
    app: &Rc<RefCell<App>>,
    app_settings_btn: &Button,
    init_card_h: i32,
    ctx: &kit::UiKitContext,
    help_ctrl: &kit::HelpController,
) -> gtk4::Box {
    let settings_body = gtk4::Box::new(Orientation::Vertical, 8);

    // Section 1: Appearance & Help
    settings_body.append(&kit::section_header("APPEARANCE & HELP"));
    let init_theme_mode = app.borrow().theme_mode;
    #[cfg(windows)]
    let theme_choices = &[
        (crate::theme::ThemeMode::Dark, "Dark", None),
        (crate::theme::ThemeMode::Light, "Light", None),
    ];
    #[cfg(not(windows))]
    let theme_choices = &[
        (crate::theme::ThemeMode::System, "System", None),
        (crate::theme::ThemeMode::Dark, "Dark", None),
        (crate::theme::ThemeMode::Light, "Light", None),
    ];
    let theme_seg = kit::segmented_group(theme_choices, init_theme_mode, ctx, {
        let app_th = app.clone();
        move |mode| {
            run::apply_theme_mode(&app_th, mode);
            schedule_prefs_save(&app_th, true);
        }
    });
    settings_body.append(&theme_seg.widget);

    let init_delay = help_ctrl.delay();
    let delay_seg = kit::segmented_group(
        &[
            (prefs::HoverHelpDelay::FiveSeconds, "5s", None),
            (prefs::HoverHelpDelay::TwoSeconds, "2s", None),
            (prefs::HoverHelpDelay::Off, "Off", None),
        ],
        init_delay,
        ctx,
        {
            let app_dl = app.clone();
            move |delay| {
                if let Some(sh) = shell::try_ui_shell() {
                    sh.help_ctrl.set_delay(delay);
                }
                schedule_prefs_save(&app_dl, true);
            }
        },
    );
    let delay_row = gtk4::Box::new(Orientation::Horizontal, 8);
    delay_row.set_valign(Align::Center);
    let delay_lbl = Label::builder()
        .label("Hover Help")
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&delay_lbl, kit::UiClass::TextBody);
    delay_row.append(&delay_lbl);
    delay_row.append(&delay_seg.widget);
    settings_body.append(&delay_row);

    let hover_dd_sw = kit::switch_row(
        "Hover Dropdowns",
        app.borrow().hover_dropdowns,
        Some(kit::HelpSpec {
            title: "Hover dropdowns",
            shortcut: None,
            body: Some("Open toolbar popovers automatically when hovering over their buttons."),
        }),
        ctx,
        {
            let app_hd = app.clone();
            move |on| {
                app_hd.borrow_mut().hover_dropdowns = on;
                schedule_prefs_save(&app_hd, true);
            }
        },
    );
    settings_body.append(&hover_dd_sw.row);

    let help_mode_sw = kit::switch_row("Help Mode (F1)", help_ctrl.is_help_mode(), None, ctx, {
        let app_hm = app.clone();
        move |on| {
            if let Some(sh) = shell::try_ui_shell() {
                sh.help_ctrl.set_help_mode(on);
            }
            if on {
                set_app_settings_open(&app_hm, false);
            }
        }
    });
    settings_body.append(&help_mode_sw.row);
    {
        let sw_sync = help_mode_sw.clone();
        help_ctrl.set_on_mode_change(move |on| {
            sw_sync.set_active(on);
        });
    }

    let sep0 = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep0, kit::UiClass::Divider);
    settings_body.append(&sep0);

    // Section 3: Audio & BIAS FX 2
    settings_body.append(&kit::section_header("AUDIO & BIAS FX 2"));
    let port_hdr = Label::builder().label("DI Input Port").xalign(0.0).build();
    kit::add_class(&port_hdr, kit::UiClass::TextBody);
    settings_body.append(&port_hdr);

    let rec_port_entry = Entry::new();
    kit::add_class(&rec_port_entry, kit::UiClass::Input);
    rec_port_entry.set_placeholder_text(Some("Auto (Scarlett Mic1)"));
    rec_port_entry.set_text(&app.borrow().rec_input_port);
    let app_rpe = app.clone();
    rec_port_entry.connect_changed(move |e| {
        let txt = e.text().trim().to_string();
        let mut a = app_rpe.borrow_mut();
        if a.rec_input_port != txt {
            a.rec_input_port = txt.clone();
            if let Ok(mut shared) = a.rec_input_port_shared.lock() {
                *shared = txt.clone();
            }
            if !a.capture_mode {
                a.core.inst_detect.on_di_port_changed(txt);
            }
            drop(a);
            schedule_prefs_save(&app_rpe, false);
        }
    });
    connect_dropdown_entry_focus_leave(&rec_port_entry, app, OverlayId::AppSettings, |_, _| {});
    settings_body.append(&rec_port_entry);

    #[cfg(windows)]
    {
        let midi_hdr = Label::builder()
            .label("MIDI Output Port")
            .xalign(0.0)
            .build();
        kit::add_class(&midi_hdr, kit::UiClass::TextBody);
        settings_body.append(&midi_hdr);

        let midi_entry = Entry::new();
        kit::add_class(&midi_entry, kit::UiClass::Input);
        midi_entry.set_placeholder_text(Some("Auto (Maple MIDI / loopMIDI)"));
        let cur_midi_port = app.borrow().midi_output_port.clone();
        midi_entry.set_text(&cur_midi_port);

        let midi_status_lbl = Label::builder().xalign(0.0).wrap(true).build();
        kit::add_class(&midi_status_lbl, kit::UiClass::TextMuted);
        let update_midi_status = {
            let lbl = midi_status_lbl.clone();
            move |port: &str| {
                if crate::midi::has_virtual_midi_output_port(port) {
                    lbl.set_label("Virtual MIDI port ready for AUTO scene switching.");
                } else {
                    lbl.set_label(
                        "No virtual MIDI port detected. Start loopMIDI (create a port named \"Maple MIDI\") for AUTO scene switching.",
                    );
                }
            }
        };
        update_midi_status(&cur_midi_port);

        let app_mp = app.clone();
        midi_entry.connect_changed(move |e| {
            let txt = e.text().trim().to_string();
            let changed = {
                let mut a = app_mp.borrow_mut();
                if a.midi_output_port != txt {
                    a.midi_output_port = txt.clone();
                    true
                } else {
                    false
                }
            };
            if changed {
                crate::midi::set_midi_output_port(txt.clone());
                update_midi_status(&txt);
                schedule_prefs_save(&app_mp, false);
            }
        });
        connect_dropdown_entry_focus_leave(&midi_entry, app, OverlayId::AppSettings, |_, _| {});
        settings_body.append(&midi_entry);
        settings_body.append(&midi_status_lbl);
    }

    let pending_bundle = crate::util::pending_bundle_dir_path();
    if pending_bundle.join("banks.json").is_file() {
        let bundle_box = gtk4::Box::new(Orientation::Vertical, 6);
        let bundle_sep = gtk4::Separator::new(Orientation::Horizontal);
        kit::add_class(&bundle_sep, kit::UiClass::Divider);
        bundle_box.append(&bundle_sep);
        bundle_box.append(&kit::section_header("BUNDLED PRESETS"));

        let bundle_status = Label::builder()
            .label("Launch BIAS FX 2 once, close it, then click Import.")
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&bundle_status, kit::UiClass::TextMuted);
        bundle_box.append(&bundle_status);

        let import_btn = kit::action_btn(
            "Import Pneuma Presets",
            None,
            kit::ButtonVariant::Primary,
            None,
            ctx,
        );
        let bundle_box_c = bundle_box.clone();
        let bundle_status_c = bundle_status.clone();
        let app_imp = app.clone();
        import_btn.connect_clicked(move |_| {
            let dir = crate::util::pending_bundle_dir_path();
            let res = crate::sync_data::install_bundle_presets(
                &dir,
                BiasLibrary::global(),
                &dir,
                crate::bias_library::is_bias_process_running,
            );
            match res {
                Ok(crate::sync_data::BundleImportOutcome::Imported { presets_added, .. }) => {
                    BiasLibrary::global().invalidate_cache();
                    super::songs_dialog::rebuild_bias_presets(&app_imp);
                    super::songs_dialog::rebuild_songs_rows(&app_imp);
                    bundle_status_c.set_label(&format!(
                        "Imported {presets_added} preset(s) into BIAS FX 2."
                    ));
                    bundle_box_c.set_visible(false);
                }
                Ok(crate::sync_data::BundleImportOutcome::StagedPending { reason }) => {
                    bundle_status_c.set_label(&reason);
                }
                Err(e) => {
                    bundle_status_c.set_label(&format!("Import failed: {e}"));
                }
            }
        });
        bundle_box.append(&import_btn);
        settings_body.append(&bundle_box);
    }

    let launch_bias_sw = kit::switch_row(
        "Auto-launch BIAS FX 2",
        app.borrow().launch_bias_on_start,
        None,
        ctx,
        {
            let app_lbc = app.clone();
            move |on| {
                {
                    let mut a = app_lbc.borrow_mut();
                    if a.launch_bias_on_start == on {
                        return;
                    }
                    a.launch_bias_on_start = on;
                }
                schedule_prefs_save(&app_lbc, false);
            }
        },
    );
    settings_body.append(&launch_bias_sw.row);

    let routine_chime_sw = kit::switch_row(
        "Routine Cue Chime",
        app.borrow().core.routines.routine_cue_chime,
        None,
        ctx,
        {
            let app_rc = app.clone();
            move |on| {
                {
                    let mut a = app_rc.borrow_mut();
                    if a.core.routines.routine_cue_chime == on {
                        return;
                    }
                    a.core.routines.routine_cue_chime = on;
                    if let crate::practice_routine::ActiveSession::Routine(r) =
                        a.core.session_mgr.active_mut()
                    {
                        r.set_cue_chime_enabled(on);
                    }
                }
                schedule_prefs_save(&app_rc, false);
            }
        },
    );
    settings_body.append(&routine_chime_sw.row);

    let sep_tabs = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep_tabs, kit::UiClass::Divider);
    settings_body.append(&sep_tabs);

    // Section: Tabs (optional local archive directory)
    settings_body.append(&kit::section_header("TABS"));
    let tab_arch_hdr = Label::builder()
        .label("Local Tab Archive")
        .xalign(0.0)
        .build();
    kit::add_class(&tab_arch_hdr, kit::UiClass::TextBody);
    settings_body.append(&tab_arch_hdr);

    let tab_arch_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let tab_arch_entry = Entry::new();
    kit::add_class(&tab_arch_entry, kit::UiClass::Input);
    tab_arch_entry.set_hexpand(true);
    tab_arch_entry.set_placeholder_text(Some("Disabled (optional folder)"));
    let init_tab_arch = app.borrow().tab_archive_dir.clone();
    tab_arch_entry.set_text(&init_tab_arch);

    let tab_arch_clear_btn = kit::icon_btn(
        icons::UiIcon::Close,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Clear local archive",
            shortcut: None,
            body: None,
        },
        ctx,
    )
    .button;
    tab_arch_clear_btn.set_focusable(false);
    tab_arch_clear_btn.set_focus_on_click(false);
    tab_arch_clear_btn.set_visible(!init_tab_arch.is_empty());

    let tab_arch_browse_btn = kit::icon_btn(
        icons::UiIcon::Folder,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Choose archive folder",
            shortcut: None,
            body: Some("Pick a local folder of Guitar Pro files to search offline."),
        },
        ctx,
    )
    .button;
    tab_arch_browse_btn.set_focusable(false);
    tab_arch_browse_btn.set_focus_on_click(false);

    {
        let app_ta = app.clone();
        let clear_c = tab_arch_clear_btn.clone();
        tab_arch_entry.connect_changed(move |e| {
            let txt = e.text().trim().to_string();
            let changed = {
                let mut a = app_ta.borrow_mut();
                if a.tab_archive_dir != txt {
                    a.tab_archive_dir = txt.clone();
                    true
                } else {
                    false
                }
            };
            clear_c.set_visible(!txt.is_empty());
            if changed {
                schedule_prefs_save(&app_ta, false);
                refresh_tabs_sourcing_ui(&app_ta);
            }
        });
    }
    connect_dropdown_entry_focus_leave(&tab_arch_entry, app, OverlayId::AppSettings, |_, _| {});
    {
        let app_br = app.clone();
        let entry_br = tab_arch_entry.clone();
        let clear_br = tab_arch_clear_btn.clone();
        tab_arch_browse_btn.connect_clicked(move |_| {
            let win = shell::try_ui_shell()
                .expect("UiShell installed")
                .win
                .clone();
            let dialog = FileDialog::builder()
                .title("Choose Local Tab Archive Folder")
                .build();
            let entry_c = entry_br.clone();
            let clear_c = clear_br.clone();
            let app_c = app_br.clone();
            dialog.select_folder(Some(&win), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    let path_str = path.to_string_lossy().to_string();
                    app_c.borrow_mut().tab_archive_dir = path_str.clone();
                    entry_c.set_text(&path_str);
                    clear_c.set_visible(!path_str.is_empty());
                    schedule_prefs_save(&app_c, true);
                    refresh_tabs_sourcing_ui(&app_c);
                }
            });
        });
    }
    {
        let app_cl = app.clone();
        let entry_cl = tab_arch_entry.clone();
        let clear_cl = tab_arch_clear_btn.clone();
        tab_arch_clear_btn.connect_clicked(move |_| {
            entry_cl.set_text("");
            clear_cl.set_visible(false);
            app_cl.borrow_mut().tab_archive_dir.clear();
            schedule_prefs_save(&app_cl, true);
            refresh_tabs_sourcing_ui(&app_cl);
        });
    }
    tab_arch_row.append(&tab_arch_entry);
    tab_arch_row.append(&tab_arch_browse_btn);
    tab_arch_row.append(&tab_arch_clear_btn);
    settings_body.append(&tab_arch_row);

    // Section: Instrument Detection
    super::instrument_detection::append_settings_section(app, &settings_body, ctx);

    let sep3 = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep3, kit::UiClass::Divider);
    settings_body.append(&sep3);

    // Section 4: Recall Buffer (header emitted by recall.rs)
    append_recall_settings_section(app, &settings_body);

    let app_settings_drawer = gtk4::Box::new(Orientation::Vertical, 0);
    let settings_scroll = ScrolledWindow::new();
    settings_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    settings_scroll.set_propagate_natural_height(true);
    settings_scroll.set_max_content_height((init_card_h - 96).clamp(180, 720));
    settings_scroll.set_child(Some(&settings_body));
    app_settings_drawer.append(&settings_scroll);
    wire_toolbar_dropdown_motion(
        app,
        OverlayId::AppSettings,
        app_settings_btn,
        &app_settings_drawer,
    );

    app_settings_drawer
}

pub(super) fn build_header_row(
    app: &Rc<RefCell<App>>,
    header_center: &gtk4::Box,
    inst_detect_pill: &Button,
    ctx: &kit::UiKitContext,
    help_ctrl: &kit::HelpController,
) -> (CenterBox, Button, DrawingArea) {
    let app_settings_btn = Button::new();
    kit::add_class(&app_settings_btn, kit::UiClass::BtnFlatIcon);
    app_settings_btn.set_valign(Align::Center);
    app_settings_btn.set_focusable(false);
    app_settings_btn.set_focus_on_click(false);
    let app_settings_icon = DrawingArea::new();
    app_settings_icon.set_content_width(16);
    app_settings_icon.set_content_height(16);
    app_settings_icon.set_halign(Align::Center);
    app_settings_icon.set_valign(Align::Center);
    app_settings_icon.set_can_target(false);
    let app_asi = app.clone();
    app_settings_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_asi.borrow();
        let pal = shell::try_ui_shell()
            .map(|s| s.theme_registry.palette())
            .unwrap_or_else(|| crate::theme::resolve_palette(a.theme_mode).0);
        icons::draw_ui_icon(
            cr,
            w as f64,
            h as f64,
            icons::UiIcon::Gear,
            &pal,
            a.core.dropdowns.is_pinned(OverlayId::AppSettings),
        );
    });
    ctx.registry.register_area(&app_settings_icon);
    app_settings_btn.set_child(Some(&app_settings_icon));
    ctx.register_help(
        &app_settings_btn,
        kit::HelpSpec {
            title: "App settings",
            shortcut: None,
            body: Some("Theme, help, window size & audio"),
        },
    );
    let app_asb = app.clone();
    app_settings_btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_asb, OverlayId::AppSettings);
    });

    let help_pill = help_ctrl.help_pill.clone();
    if let Some(parent) = help_pill.parent()
        && let Ok(bx) = parent.downcast::<gtk4::Box>()
    {
        bx.remove(&help_pill);
    }

    let header_end = gtk4::Box::new(Orientation::Horizontal, 4);
    header_end.set_valign(Align::Center);
    header_end.append(inst_detect_pill);
    header_end.append(&help_pill);
    header_end.append(&app_settings_btn);

    let header_row = CenterBox::new();
    kit::add_class(&header_row, kit::UiClass::Header);
    header_row.set_hexpand(true);
    header_row.set_center_widget(Some(header_center));
    header_row.set_end_widget(Some(&header_end));

    (header_row, app_settings_btn, app_settings_icon)
}

pub(super) fn build_songs_header_btn(app: &Rc<RefCell<App>>, ctx: &kit::UiKitContext) -> Button {
    let songs_btn = Button::new();
    kit::add_class(&songs_btn, kit::UiClass::BtnGhost);
    let songs_title_lbl = Label::builder()
        .label("Songs")
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(32)
        .build();
    kit::add_class(&songs_title_lbl, kit::UiClass::HeaderTitle);
    songs_btn.set_child(Some(&songs_title_lbl));
    songs_btn.set_halign(Align::Center);
    songs_btn.set_focusable(false);
    songs_btn.set_focus_on_click(false);
    ctx.register_help(
        &songs_btn,
        kit::HelpSpec {
            title: "Song catalog",
            shortcut: None,
            body: Some("Switch songs, repertoire & playlists"),
        },
    );
    let app_sb = app.clone();
    songs_btn.connect_clicked(move |_| {
        let op = !app_sb.borrow().core.dropdowns.is_open(OverlayId::Songs);
        set_songs_open(&app_sb, op);
    });
    songs_btn
}
