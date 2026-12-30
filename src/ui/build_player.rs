use super::*;
use crate::icons::{MixIconKind, UiIcon, draw_ui_icon};

fn mix_icon_spec(mk: &str) -> (MixIconKind, bool, &'static str) {
    match mk {
        "full" => (MixIconKind::Full, false, "Full Mix"),
        "bass" => (MixIconKind::Bass, false, "Solo Bass"),
        "guitar" => (MixIconKind::Guitar, false, "Solo Guitar"),
        "vocals" => (MixIconKind::Vocals, false, "Solo Vocals"),
        "drums" => (MixIconKind::Drums, false, "Solo Drums"),
        "no_bass" => (MixIconKind::Bass, true, "Mute Bass"),
        "no_guitar" => (MixIconKind::Guitar, true, "Mute Guitar"),
        "no_vocals" => (MixIconKind::Vocals, true, "Mute Vocals"),
        "no_drums" => (MixIconKind::Drums, true, "Mute Drums"),
        _ => (MixIconKind::Full, false, "Audio Mix"),
    }
}

fn metronome_sound_label(sound: click_audio::MetronomeSound) -> &'static str {
    match sound {
        click_audio::MetronomeSound::Woodblock => "Woodblock Click",
        click_audio::MetronomeSound::Rimshot => "Rimshot Click",
        click_audio::MetronomeSound::Digital => "Digital Beep",
        click_audio::MetronomeSound::Cowbell => "Cowbell Click",
        click_audio::MetronomeSound::HiHat => "Hi-Hat Click",
    }
}

fn make_themed_icon_btn(
    app: &Rc<RefCell<App>>,
    variant: kit::ButtonVariant,
    help: kit::HelpSpec,
    icon_w: i32,
    icon_h: i32,
    icon_fn: impl Fn(&App) -> (UiIcon, bool) + 'static,
    on_click: impl Fn() + 'static,
) -> (Button, DrawingArea) {
    let ctx = app.borrow().kit_ctx();
    let b = Button::new();
    b.set_focusable(false);
    b.set_focus_on_click(false);
    b.set_valign(Align::Center);
    kit::add_class(&b, variant.ui_class());
    let ic = DrawingArea::new();
    ic.set_content_width(icon_w);
    ic.set_content_height(icon_h);
    ic.set_halign(Align::Center);
    ic.set_valign(Align::Center);
    ic.set_can_target(false);
    let app_i = app.clone();
    ic.set_draw_func(move |_da, cr, w, h| {
        let a = app_i.borrow();
        let pal = a.theme_registry.palette();
        let (icon, active) = icon_fn(&a);
        draw_ui_icon(cr, w as f64, h as f64, icon, &pal, active);
    });
    ctx.registry.register_area(&ic);
    b.set_child(Some(&ic));
    b.connect_clicked(move |_| on_click());
    ctx.register_help(&b, help);
    (b, ic)
}

type CompactOverflowWidgets = (
    gtk4::Box,
    gtk4::Stack,
    Label,
    (Button, DrawingArea),
    Scale,
    Label,
    Vec<(click_audio::MetronomeSound, Button, DrawingArea)>,
);

fn build_compact_overflow_popover(
    app: &Rc<RefCell<App>>,
    overflow_btn: &Button,
    ctx: &kit::UiKitContext,
) -> CompactOverflowWidgets {
    let frame = kit::popover_frame(DropdownAlign::Start, 236);
    frame.root.set_valign(Align::Start);
    frame.root.set_visible(false);

    let stack = gtk4::Stack::new();
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);
    stack.set_transition_type(gtk4::StackTransitionType::None);

    let menu = gtk4::Box::new(Orientation::Vertical, 4);
    let make_nav_row =
        |label: &'static str, icon: UiIcon, page: &'static str, stack: &gtk4::Stack| -> Button {
            let row_btn = Button::new();
            row_btn.set_focusable(false);
            row_btn.set_focus_on_click(false);
            kit::add_class(&row_btn, kit::UiClass::BtnCardRow);
            let h = gtk4::Box::new(Orientation::Horizontal, 8);
            h.set_valign(Align::Center);
            let iv = kit::IconView::new(icon, 16, &ctx.registry);
            let lbl = Label::new(Some(label));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);
            kit::add_class(&lbl, kit::UiClass::TextBody);
            let chev = kit::IconView::new(UiIcon::ChevronRight, 14, &ctx.registry);
            h.append(&iv.area);
            h.append(&lbl);
            h.append(&chev.area);
            row_btn.set_child(Some(&h));
            let st = stack.clone();
            row_btn.connect_clicked(move |_| {
                st.set_visible_child_name(page);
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

    let make_sub_page = |title: &str, body: &gtk4::Box, stack: &gtk4::Stack| -> gtk4::Box {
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
        let st = stack.clone();
        back_ib.button.connect_clicked(move |_| {
            st.set_visible_child_name("menu");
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
        app.borrow().player.transpose(),
    )));
    tr_lbl.set_hexpand(true);
    tr_lbl.set_xalign(0.5);
    kit::add_class(&tr_lbl, kit::UiClass::TextMono);
    let app_tm = app.clone();
    let tr_lbl_m = tr_lbl.clone();
    tr_minus.button.connect_clicked(move |_| {
        adjust_transpose(&app_tm, -1);
        tr_lbl_m.set_text(&format_transpose_semitones(
            app_tm.borrow().player.transpose(),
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
            app_tp.borrow().player.transpose(),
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
            app_trr.borrow().player.transpose(),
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
            a.audio_settings.set_click_volume_pct(v as f32);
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
            let pal = a.theme_registry.palette();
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
        "Open Scene Editor",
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
    overflow_btn.connect_clicked(move |_| {
        let next_open = !app_ob
            .borrow()
            .dropdowns
            .is_open(OverlayId::CompactOverflow);
        set_compact_overflow_open(&app_ob, next_open);
    });

    (
        frame.root,
        stack,
        tr_lbl,
        (met_toggle, met_toggle_icon),
        met_scale,
        met_pct,
        met_sound_btns,
    )
}

pub(super) fn build_player(
    app: &Rc<RefCell<App>>,
    practice_hub_btn: &Button,
    recall_pill: &Button,
) -> Overlay {
    let player = app.borrow().player.clone();
    let ctx = app.borrow().kit_ctx();

    let panel = gtk4::Box::new(Orientation::Vertical, 6);
    kit::add_class(&panel, kit::UiClass::PlayerStrip);
    kit::add_class(&panel, kit::UiClass::PlayerCard);
    panel.set_hexpand(true);
    panel.set_vexpand(app.borrow().dropdowns.is_tabs_open() || app.borrow().rec_open());

    // Row 1: Single-line 9-icon Audio Mix bar
    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&seg, kit::UiClass::MixBar);
    seg.set_halign(Align::Center);
    let mut mode_btns = BTreeMap::new();
    let mut mode_icons = BTreeMap::new();
    let is_compact = app.borrow().card_width < 680;
    for &mk in ALL_TRACK_MODES {
        if matches!(mk, "no_bass" | "no_guitar" | "no_vocals" | "no_drums") {
            let sep = gtk4::Separator::new(Orientation::Vertical);
            kit::add_class(&sep, kit::UiClass::Divider);
            seg.append(&sep);
        }
        let (kind, crossed, help_title) = mix_icon_spec(mk);
        let b = Button::new();
        kit::add_class(&b, kit::UiClass::MixBtn);
        kit::set_state(&b, kit::UiState::Compact, is_compact);
        b.set_focusable(false);
        b.set_focus_on_click(false);
        b.set_sensitive(false);
        kit::set_state(&b, kit::UiState::Active, mk == app.borrow().pb().mix_mode);
        let icon = DrawingArea::new();
        icon.set_content_width(22);
        icon.set_content_height(18);
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        icon.set_can_target(false);
        let app_i = app.clone();
        let mk_s = mk.to_string();
        icon.set_draw_func(move |_da, cr, w, h| {
            let a = app_i.borrow();
            let pal = a.theme_registry.palette();
            let active = a.pb().mix_mode == mk_s;
            let en = a
                .mode_btns
                .get(&mk_s)
                .map(|bt| bt.is_sensitive())
                .unwrap_or(true);
            draw_ui_icon(
                cr,
                w as f64,
                h as f64,
                UiIcon::AudioMix {
                    kind,
                    crossed,
                    active,
                    enabled: en,
                },
                &pal,
                active,
            );
        });
        ctx.registry.register_area(&icon);
        b.set_child(Some(&icon));
        ctx.register_help(
            &b,
            kit::HelpSpec {
                title: help_title,
                shortcut: None,
                body: None,
            },
        );
        let app_m = app.clone();
        let mk_m = mk.to_string();
        b.connect_clicked(move |_| {
            let has_t = app_m
                .borrow()
                .setup_session
                .song()
                .is_some_and(|s| s.tracks.contains_key(&mk_m));
            if !has_t {
                return;
            }
            let _ = dispatch_playback(
                &app_m,
                PlaybackIntent::SetAudioMix {
                    mix_mode: mk_m.clone(),
                },
            );
        });
        seg.append(&b);
        mode_btns.insert(mk.to_string(), b);
        mode_icons.insert(mk.to_string(), icon);
    }

    // Row 1: Scene Picker MixBar centered above the timeline bar
    let scene_semaphore_box = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&scene_semaphore_box, kit::UiClass::MixBar);
    scene_semaphore_box.set_halign(Align::Center);
    scene_semaphore_box.set_valign(Align::Center);
    panel.append(&scene_semaphore_box);

    // Compact single-track Lick info strip (replaces Scene Picker while in Lick Mode)
    let lick_info_strip = gtk4::Box::new(Orientation::Horizontal, 6);
    kit::add_class(&lick_info_strip, kit::UiClass::TabSubbar);
    lick_info_strip.set_halign(Align::Center);
    lick_info_strip.set_visible(false);
    let lick_info_meta_box = gtk4::Box::new(Orientation::Horizontal, 6);
    lick_info_meta_box.set_valign(Align::Center);
    lick_info_strip.append(&lick_info_meta_box);

    let lick_strip_ab_box = gtk4::Box::new(Orientation::Horizontal, 3);
    lick_strip_ab_box.set_valign(Align::Center);
    let (strip_set_a_btn, strip_set_b_btn, strip_clear_ab_btn) = build_lick_ab_buttons(app);
    lick_strip_ab_box.append(&strip_set_a_btn);
    lick_strip_ab_box.append(&strip_set_b_btn);
    lick_strip_ab_box.append(&strip_clear_ab_btn);
    lick_info_strip.append(&lick_strip_ab_box);
    panel.append(&lick_info_strip);
    {
        let mut a = app.borrow_mut();
        a.licks.info_strip = Some(lick_info_strip);
        a.licks.info_meta_box = Some(lick_info_meta_box);
        a.licks.strip_set_a_btn = Some(strip_set_a_btn);
        a.licks.strip_set_b_btn = Some(strip_set_b_btn);
        a.licks.strip_clear_ab_btn = Some(strip_clear_ab_btn);
    }

    // Row 2: Interactive Cairo timeline
    let timeline = DrawingArea::new();
    timeline.set_content_height(56);
    timeline.set_hexpand(true);
    let app_tl = app.clone();
    timeline.set_draw_func(move |_da, cr, w, _h| draw_timeline(cr, w as f64, &app_tl.borrow()));
    ctx.registry.register_area(&timeline);

    let drag = GestureDrag::new();
    drag.set_button(1);
    let (app_db, tl_db) = (app.clone(), timeline.clone());
    drag.connect_drag_begin(move |_g, sx, _sy| {
        let mut a = app_db.borrow_mut();
        a.dragging = true;
        a.drag_start_x = sx;
        a.drag_preview_pos = Some(x_to_time(&a, &tl_db, sx));
        refresh_player_widgets(&a);
    });
    let (app_du, tl_du) = (app.clone(), timeline.clone());
    drag.connect_drag_update(move |_g, ox, _oy| {
        let mut a = app_du.borrow_mut();
        if !a.dragging {
            return;
        }
        let x = a.drag_start_x + ox;
        a.hover_x = Some(x.clamp(
            TIMELINE_PAD,
            (tl_du.width() as f64 - TIMELINE_PAD).max(TIMELINE_PAD),
        ));
        a.drag_preview_pos = Some(x_to_time(&a, &tl_du, x));
        refresh_player_widgets(&a);
    });
    let (app_de, tl_de) = (app.clone(), timeline.clone());
    drag.connect_drag_end(move |_g, ox, _oy| {
        let target = {
            let mut a = app_de.borrow_mut();
            if !a.dragging {
                return;
            }
            a.dragging = false;
            a.drag_preview_pos = None;
            let ex = a.drag_start_x + ox;
            if ex < 0.0 || ex > tl_de.width() as f64 {
                a.hover_x = None;
            }
            x_to_time(&a, &tl_de, ex)
        };
        seek_to(&app_de, target, true);
    });
    let app_dc = app.clone();
    drag.connect_cancel(move |_g, _s| {
        let mut a = app_dc.borrow_mut();
        a.dragging = false;
        a.drag_preview_pos = None;
    });
    timeline.add_controller(drag);

    let mot = EventControllerMotion::new();
    let app_mm = app.clone();
    mot.connect_motion(move |_c, x, _y| {
        let mut a = app_mm.borrow_mut();
        a.hover_x = Some(x);
        refresh_player_widgets(&a);
    });
    let app_ml = app.clone();
    mot.connect_leave(move |_c| {
        let mut a = app_ml.borrow_mut();
        a.hover_x = None;
        refresh_player_widgets(&a);
    });
    timeline.add_controller(mot);
    panel.append(&timeline);

    // Row 3: Timestamps + centered Loop / Practice Count-In badge (zero layout shift)
    let meta = CenterBox::new();
    kit::add_class(&meta, kit::UiClass::MetaRow);
    let time_cur = Label::builder().label("0:00").xalign(0.0).build();
    kit::add_class(&time_cur, kit::UiClass::TextMono);
    let count_in_lbl = Label::builder().label("").xalign(0.5).build();
    kit::add_class(&count_in_lbl, kit::UiClass::Chip);
    kit::set_tone(&count_in_lbl, kit::Tone::Accent);
    count_in_lbl.set_valign(Align::Center);
    count_in_lbl.set_visible(false);
    let time_tot = Label::builder().label("0:00").xalign(1.0).build();
    kit::add_class(&time_tot, kit::UiClass::TextMono);
    meta.set_start_widget(Some(&time_cur));
    meta.set_center_widget(Some(&count_in_lbl));
    meta.set_end_widget(Some(&time_tot));
    panel.append(&meta);

    // Build tabs drawer up front so its part/follow/settings controls live in Group 2 of the toolbar
    let (tabs_drawer, tab_w) = build_tabs_drawer(app);

    // Row 4: Unified 3-group studio toolbar (Playback & Tabs | Playback Nav | Input/Effects/Learning/Recording)
    let controls = CenterBox::new();
    kit::add_class(&controls, kit::UiClass::TransportBar);
    let nav_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    nav_ctrls.set_halign(Align::Center);
    kit::add_class(&nav_ctrls, kit::UiClass::ToolbarGroup);
    let playback_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    playback_ctrls.set_halign(Align::Start);
    kit::add_class(&playback_ctrls, kit::UiClass::ToolbarGroup);
    let input_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    kit::add_class(&input_ctrls, kit::UiClass::ToolbarGroup);
    let left_ctrls = &playback_ctrls;

    // Sound trigger + Tier 1 Popover (Start, 220px)
    let (vol_btn, vol_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Backing volume",
            shortcut: None,
            body: Some("Scroll adjusts · Pin keeps open"),
        },
        18,
        16,
        |a| {
            (
                UiIcon::Volume {
                    vol: a.player.volume().round().clamp(0.0, 100.0) as u8,
                    muted: a.player.muted(),
                },
                a.dropdowns.is_pinned(OverlayId::Sound),
            )
        },
        {
            let app_vc = app.clone();
            move || click_toggle_toolbar_dropdown(&app_vc, OverlayId::Sound)
        },
    );
    let vol_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_vs = app.clone();
    vol_sc.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_vs, OverlayId::Sound);
        adjust_volume(&app_vs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    vol_btn.add_controller(vol_sc);
    left_ctrls.append(&vol_btn);

    let (mix_btn, mix_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Audio mix",
            shortcut: None,
            body: Some("Solo or mute bass, guitar, vocals & drums"),
        },
        20,
        16,
        |a| {
            let mk = a.pb().mix_mode.as_str();
            let (kind, crossed, _) = mix_icon_spec(mk);
            let active = a.dropdowns.is_pinned(OverlayId::AudioMix);
            (
                UiIcon::AudioMix {
                    kind,
                    crossed,
                    active,
                    enabled: true,
                },
                active,
            )
        },
        {
            let app_mc = app.clone();
            move || click_toggle_toolbar_dropdown(&app_mc, OverlayId::AudioMix)
        },
    );
    left_ctrls.append(&mix_btn);

    let mix_frame = kit::popover_frame(DropdownAlign::Start, 0);
    let mix_drawer = mix_frame.root.clone();
    mix_drawer.set_visible(false);
    mix_frame.zone_1.append(&seg);
    wire_toolbar_dropdown_motion(app, OverlayId::AudioMix, &mix_btn, &mix_drawer);

    let sound_frame = kit::popover_frame(DropdownAlign::Start, 220);
    let sound_drawer = sound_frame.root.clone();
    sound_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Sound, &vol_btn, &sound_drawer);
    let sd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_sds = app.clone();
    sd_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_volume(&app_sds, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });

    let vol_box = gtk4::Box::new(Orientation::Horizontal, 6);
    vol_box.add_controller(sd_sc);
    kit::set_state(
        &vol_box,
        kit::UiState::Muted,
        player.muted() || player.volume() <= 0.5,
    );
    let (sound_play_mute_btn, sound_play_mute_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Mute backing",
            shortcut: Some("M"),
            body: None,
        },
        18,
        16,
        |a| {
            (
                UiIcon::Volume {
                    vol: a.player.volume().round().clamp(0.0, 100.0) as u8,
                    muted: a.player.muted(),
                },
                false,
            )
        },
        {
            let app_pmc = app.clone();
            move || toggle_mute(&app_pmc)
        },
    );
    let vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    kit::add_class(&vol_scale, kit::UiClass::Slider);
    vol_scale.set_size_request(116, -1);
    vol_scale.set_hexpand(true);
    vol_scale.set_valign(Align::Center);
    vol_scale.set_value(player.volume());
    vol_scale.set_focusable(false);
    let vol_pct = Label::builder()
        .label(format!("{}%", player.volume().round() as i32))
        .xalign(1.0)
        .build();
    kit::add_class(&vol_pct, kit::UiClass::TextMono);
    vol_pct.set_width_chars(4);
    let (app_vv, vp_c) = (app.clone(), vol_pct.clone());
    vol_scale.connect_value_changed(move |sc| {
        let v = sc.value();
        let should_unmute = {
            let mut a = app_vv.borrow_mut();
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::SetVolume { volume: v });
            vp_c.set_text(&format!("{}%", v.round() as i32));
            a.player.muted() && v > 0.5
        };
        if should_unmute {
            let _ = dispatch_playback(&app_vv, PlaybackIntent::ToggleMute);
        }
    });
    vol_box.append(&sound_play_mute_btn);
    vol_box.append(&vol_scale);
    vol_box.append(&vol_pct);
    sound_frame.zone_1.append(&vol_box);

    let tr_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&tr_sep, kit::UiClass::Divider);
    sound_frame.zone_2.append(&tr_sep);

    let transpose_row = gtk4::Box::new(Orientation::Horizontal, 4);
    transpose_row.set_valign(Align::Center);
    let trd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_trds = app.clone();
    trd_sc.connect_scroll(move |_c, _dx, dy| {
        let step = if dy > 0.0 {
            -1
        } else if dy < 0.0 {
            1
        } else {
            0
        };
        if step != 0 {
            adjust_transpose(&app_trds, step);
        }
        glib::Propagation::Stop
    });
    transpose_row.add_controller(trd_sc);

    let tr_lbl = kit::section_header("TRANSPOSE");
    tr_lbl.set_xalign(0.0);
    tr_lbl.set_hexpand(true);
    let tr_minus_ib = kit::icon_btn(
        UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Transpose down",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let transpose_minus_btn = tr_minus_ib.button;
    let app_trm = app.clone();
    transpose_minus_btn.connect_clicked(move |_| {
        adjust_transpose(&app_trm, -1);
    });
    let transpose_entry = Entry::new();
    kit::add_class(&transpose_entry, kit::UiClass::Input);
    transpose_entry.set_hexpand(false);
    transpose_entry.set_valign(Align::Center);
    transpose_entry.set_width_chars(3);
    transpose_entry.set_max_width_chars(4);
    EditableExt::set_alignment(&transpose_entry, 0.5);
    transpose_entry.set_text(&format_transpose_semitones(app.borrow().player.transpose()));
    let app_ta = app.clone();
    transpose_entry.connect_activate(move |e| {
        let txt = e.text().to_string();
        commit_transpose_entry(&app_ta, &txt);
        let win = app_ta.borrow().win.clone();
        RootExt::set_focus(&win, None::<&Widget>);
    });
    let transpose_focus_slug: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let tr_focus_in = EventControllerFocus::new();
    let app_tfi = app.clone();
    let slug_tfi = transpose_focus_slug.clone();
    tr_focus_in.connect_enter(move |_| {
        *slug_tfi.borrow_mut() = app_tfi
            .borrow()
            .setup_session
            .song()
            .map(|s| s.slug.clone());
    });
    transpose_entry.add_controller(tr_focus_in);
    let slug_tfl = transpose_focus_slug;
    connect_dropdown_entry_focus_leave(
        &transpose_entry,
        app,
        OverlayId::Sound,
        move |app_c, txt| {
            let should_commit = {
                let a = app_c.borrow();
                let focus_slug = slug_tfl.borrow();
                focus_slug.as_deref().is_some_and(|slug| {
                    should_commit_transpose_focus_leave(
                        a.dropdowns.is_open(OverlayId::Sound),
                        a.setup_session.song().map(|s| s.slug.as_str()),
                        slug,
                    )
                })
            };
            if should_commit {
                commit_transpose_entry(app_c, txt);
            }
        },
    );
    let tr_plus_ib = kit::icon_btn(
        UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Transpose up",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let transpose_plus_btn = tr_plus_ib.button;
    let app_trp = app.clone();
    transpose_plus_btn.connect_clicked(move |_| {
        adjust_transpose(&app_trp, 1);
    });
    transpose_row.append(&tr_lbl);
    transpose_row.append(&transpose_minus_btn);
    transpose_row.append(&transpose_entry);
    transpose_row.append(&transpose_plus_btn);
    sound_frame.zone_2.append(&transpose_row);

    // BIAS FX 2 trigger + 3-zone Tier 1 Popover (Start, 268px)
    let (bias_btn, bias_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "BIAS FX 2",
            shortcut: None,
            body: Some("Instrument amp & routing · Right-click shows window"),
        },
        18,
        16,
        |a| {
            (
                UiIcon::Bias(icons::BiasIconState {
                    visible: a.bias_state == BiasWinState::Visible,
                    hidden: a.bias_state == BiasWinState::Hidden,
                    launching: a.bias_launching,
                    pinned: a.dropdowns.is_pinned(OverlayId::BiasSound),
                    alert: bias_has_alert(a),
                }),
                a.dropdowns.is_pinned(OverlayId::BiasSound),
            )
        },
        {
            let app_bb = app.clone();
            move || click_toggle_toolbar_dropdown(&app_bb, OverlayId::BiasSound)
        },
    );
    let bias_rclick = GestureClick::new();
    bias_rclick.set_button(3);
    let app_brc = app.clone();
    bias_rclick.connect_pressed(move |_g, _n, _x, _y| toggle_bias_window(&app_brc));
    bias_btn.add_controller(bias_rclick);
    let bias_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bs = app.clone();
    bias_sc.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_bs, OverlayId::BiasSound);
        adjust_instrument_volume(&app_bs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    bias_btn.add_controller(bias_sc);
    left_ctrls.append(&bias_btn);

    let bias_frame = kit::popover_frame(DropdownAlign::End, 268);
    bias_frame.show_zone_3(true);
    let bias_drawer = bias_frame.root.clone();
    bias_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, OverlayId::BiasSound, &bias_btn, &bias_drawer);
    let bd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bds = app.clone();
    bd_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_instrument_volume(&app_bds, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    bias_drawer.add_controller(bd_sc);

    // Zone 1: Power + Show/Hide eye + active Preset/Set chip
    let bias_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 4);
    bias_ctrl_row.set_valign(Align::Center);
    let (bias_power_btn, bias_power_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Start / Stop BIAS FX 2",
            shortcut: None,
            body: None,
        },
        16,
        16,
        |a| (UiIcon::Power, a.bias_state != BiasWinState::Stopped),
        {
            let app_bpc = app.clone();
            move || toggle_bias_power(&app_bpc)
        },
    );
    let (bias_win_btn, bias_win_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Show / Hide BIAS FX 2 window",
            shortcut: None,
            body: None,
        },
        20,
        16,
        |a| {
            let st = a.bias_state;
            (
                UiIcon::Eye {
                    visible: st == BiasWinState::Visible,
                    enabled: st != BiasWinState::Stopped,
                },
                st == BiasWinState::Visible,
            )
        },
        {
            let app_bwc = app.clone();
            move || toggle_bias_window(&app_bwc)
        },
    );
    let bias_preset_btn = Button::new();
    kit::add_class(&bias_preset_btn, kit::UiClass::BtnAction);
    bias_preset_btn.set_hexpand(true);
    bias_preset_btn.set_focusable(false);
    bias_preset_btn.set_focus_on_click(false);
    let bp_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let bias_preset_chip = Label::builder()
        .label("No preset")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&bias_preset_chip, kit::UiClass::TextBody);
    let bp_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &ctx.registry);
    bp_row.append(&bias_preset_chip);
    bp_row.append(&bp_chev.area);
    bias_preset_btn.set_child(Some(&bp_row));
    ctx.register_help(
        &bias_preset_btn,
        kit::HelpSpec {
            title: "BIAS FX 2 preset",
            shortcut: None,
            body: Some("Choose a Preset or Preset Set for this Song"),
        },
    );
    bias_ctrl_row.append(&bias_preset_btn);
    bias_ctrl_row.append(&bias_win_btn);
    bias_ctrl_row.append(&bias_power_btn);
    bias_frame.zone_1.append(&bias_ctrl_row);

    let bias_presets_menu = gtk4::Box::new(Orientation::Vertical, 0);
    bias_presets_menu.set_visible(false);
    wire_floating_submenu_motion(app, OverlayId::BiasSound, &bias_presets_menu);
    let bias_presets_scroll = ScrolledWindow::new();
    bias_presets_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    bias_presets_scroll.set_propagate_natural_width(false);
    bias_presets_scroll.set_propagate_natural_height(true);
    bias_presets_scroll.set_max_content_height(210);
    let bias_presets_box = gtk4::Box::new(Orientation::Vertical, 4);
    bias_presets_scroll.set_child(Some(&bias_presets_box));
    bias_presets_menu.append(&bias_presets_scroll);

    // Zone 2: Instrument volume slider (0–150%)
    let inst_vol_box = gtk4::Box::new(Orientation::Horizontal, 6);
    let (inst_vol_btn, inst_vol_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Mute instrument",
            shortcut: None,
            body: None,
        },
        18,
        16,
        |a| {
            let (vol, muted) = if a.inst_available {
                (
                    a.inst_vol_pct.round().clamp(0.0, 100.0) as u8,
                    a.inst_vol_muted,
                )
            } else {
                (100, false)
            };
            (UiIcon::Volume { vol, muted }, false)
        },
        {
            let app_ivc = app.clone();
            move || toggle_instrument_mute(&app_ivc)
        },
    );
    let inst_vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, MAX_INSTRUMENT_PCT, 1.0);
    kit::add_class(&inst_vol_scale, kit::UiClass::Slider);
    inst_vol_scale.set_size_request(120, -1);
    inst_vol_scale.set_hexpand(true);
    inst_vol_scale.set_valign(Align::Center);
    inst_vol_scale.set_focusable(false);
    let inst_vol_pct_lbl = Label::builder().label("—").xalign(1.0).build();
    kit::add_class(&inst_vol_pct_lbl, kit::UiClass::TextMono);
    inst_vol_pct_lbl.set_width_chars(5);
    let app_ivv = app.clone();
    inst_vol_scale.connect_value_changed(move |sc| {
        let v = sc.value().round().clamp(0.0, MAX_INSTRUMENT_PCT);
        let Ok(mut a) = app_ivv.try_borrow_mut() else {
            return;
        };
        if a.syncing_inst_vol || !a.inst_available {
            return;
        }
        a.inst_vol_pct = v;
        if a.inst_vol_muted && v > 0.5 {
            a.inst_vol_muted = false;
            a.inst_audio.request_set_mute(false);
        }
        a.inst_audio.request_set_volume(v);
        refresh_instrument_vol_widgets(&mut a);
    });
    inst_vol_box.append(&inst_vol_btn);
    inst_vol_box.append(&inst_vol_scale);
    inst_vol_box.append(&inst_vol_pct_lbl);
    bias_frame.zone_2.append(&inst_vol_box);

    // Zone 3 (behind hairline divider): output status, conditional fix button, collapsible sink list
    let bias_route_hdr_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let bias_route_hdr = kit::section_header("OUTPUT");
    bias_route_hdr.set_hexpand(true);
    let bias_route_status_lbl = Label::builder().label("Checking…").xalign(1.0).build();
    kit::add_class(&bias_route_status_lbl, kit::UiClass::Badge);
    bias_route_hdr_row.append(&bias_route_hdr);
    bias_route_hdr_row.append(&bias_route_status_lbl);
    bias_frame.zone_3.append(&bias_route_hdr_row);

    let bias_fix_btn = kit::action_btn(
        "Route to Focusrite",
        None,
        kit::ButtonVariant::Primary,
        Some(kit::HelpSpec {
            title: "Route to Focusrite",
            shortcut: None,
            body: Some("Restore BIAS FX 2 audio routing"),
        }),
        &ctx,
    );
    bias_fix_btn.set_focusable(false);
    bias_fix_btn.set_focus_on_click(false);
    bias_fix_btn.set_visible(false);
    let app_bfx = app.clone();
    bias_fix_btn.connect_clicked(move |_| {
        {
            let mut a = app_bfx.borrow_mut();
            a.bias_output_sink.clear();
            if let Ok(mut shared) = a.bias_output_sink_shared.lock() {
                shared.clear();
            }
            a.bias_route_worker.request_restore_focusrite();
            a.inst_audio.request_refresh();
        }
        schedule_prefs_save(&app_bfx, true);
    });
    bias_frame.zone_3.append(&bias_fix_btn);

    let bias_sink_toggle_btn = Button::new();
    kit::add_class(&bias_sink_toggle_btn, kit::UiClass::BtnAction);
    bias_sink_toggle_btn.set_hexpand(true);
    bias_sink_toggle_btn.set_focusable(false);
    bias_sink_toggle_btn.set_focus_on_click(false);
    let bs_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let bias_sink_toggle_lbl = Label::builder()
        .label("No output")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&bias_sink_toggle_lbl, kit::UiClass::TextBody);
    let bs_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &ctx.registry);
    bs_row.append(&bias_sink_toggle_lbl);
    bs_row.append(&bs_chev.area);
    bias_sink_toggle_btn.set_child(Some(&bs_row));
    ctx.register_help(
        &bias_sink_toggle_btn,
        kit::HelpSpec {
            title: "BIAS FX 2 output",
            shortcut: None,
            body: Some("Choose an audio output device"),
        },
    );
    bias_frame.zone_3.append(&bias_sink_toggle_btn);

    let bias_sinks_menu = gtk4::Box::new(Orientation::Vertical, 0);
    bias_sinks_menu.set_visible(false);
    wire_floating_submenu_motion(app, OverlayId::BiasSound, &bias_sinks_menu);
    let bias_sinks_scroll = ScrolledWindow::new();
    bias_sinks_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    bias_sinks_scroll.set_propagate_natural_width(false);
    bias_sinks_scroll.set_propagate_natural_height(true);
    bias_sinks_scroll.set_max_content_height(160);
    let bias_sinks_box = gtk4::Box::new(Orientation::Vertical, 4);
    bias_sinks_scroll.set_child(Some(&bias_sinks_box));
    bias_sinks_menu.append(&bias_sinks_scroll);

    {
        let app_bp = app.clone();
        bias_preset_btn.connect_clicked(move |_| {
            rebuild_bias_presets(&app_bp);
            toggle_floating_submenu(&app_bp, OverlayId::BiasPresets);
        });
    }
    {
        let app_bs = app.clone();
        bias_sink_toggle_btn.connect_clicked(move |_| {
            toggle_floating_submenu(&app_bs, OverlayId::BiasSinks);
        });
    }

    // Metronome trigger + Tier 1 Popover (Start, 232px)
    let (metro_btn, metro_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Metronome",
            shortcut: None,
            body: Some("Click sound & volume"),
        },
        18,
        16,
        |a| {
            (
                UiIcon::Metronome,
                a.pb().metronome_enabled || a.dropdowns.is_pinned(OverlayId::Metronome),
            )
        },
        {
            let app_mc = app.clone();
            move || click_toggle_toolbar_dropdown(&app_mc, OverlayId::Metronome)
        },
    );
    kit::set_state(
        &metro_btn,
        kit::UiState::Active,
        app.borrow().pb().metronome_enabled,
    );

    let metro_frame = kit::popover_frame(DropdownAlign::Start, 232);
    let metro_drawer = metro_frame.root.clone();
    metro_drawer.set_focusable(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Metronome, &metro_btn, &metro_drawer);

    let init_metro_on = app.borrow().pb().metronome_enabled;
    let init_metro_vol = app.borrow().metronome_volume;
    let metro_vol_row = gtk4::Box::new(Orientation::Horizontal, 6);
    metro_vol_row.set_valign(Align::Center);
    kit::set_state(
        &metro_vol_row,
        kit::UiState::Muted,
        !init_metro_on || init_metro_vol <= 0,
    );
    let (metro_mute_btn, metro_mute_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Mute metronome",
            shortcut: None,
            body: Some("Mute or unmute click audio while keeping metronome powered on"),
        },
        18,
        16,
        |a| {
            (
                UiIcon::Volume {
                    vol: a.metronome_volume.clamp(0, 100) as u8,
                    muted: a.audio_settings.is_click_muted() || a.metronome_volume <= 0,
                },
                false,
            )
        },
        {
            let app_mmb = app.clone();
            move || toggle_metronome_mute(&app_mmb)
        },
    );
    let metro_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    kit::add_class(&metro_scale, kit::UiClass::Slider);
    metro_scale.set_hexpand(true);
    metro_scale.set_valign(Align::Center);
    metro_scale.set_draw_value(false);
    metro_scale.set_focusable(false);
    metro_scale.set_value(init_metro_vol as f64);
    let metro_pct = Label::builder()
        .label(format!("{}%", init_metro_vol))
        .xalign(1.0)
        .width_chars(4)
        .build();
    kit::add_class(&metro_pct, kit::UiClass::TextMono);
    let app_mv = app.clone();
    let mp_c = metro_pct.clone();
    metro_scale.connect_value_changed(move |sc| {
        let v = sc.value().round().clamp(0.0, 100.0);
        mp_c.set_text(&format!("{}%", v as i32));
        {
            let mut a = app_mv.borrow_mut();
            a.metronome_volume = v as i32;
            a.audio_settings.set_click_volume_pct(v as f32);
            if v > 0.5 && a.audio_settings.is_click_muted() {
                a.audio_settings.set_click_muted(false);
            }
            refresh_metro_dropdown_widgets(&a);
        }
        schedule_prefs_save(&app_mv, false);
    });
    let metro_power_ib = kit::icon_btn(
        UiIcon::Power,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Toggle metronome",
            shortcut: None,
            body: Some("Power metronome on or off"),
        },
        &ctx,
    );
    let metro_power_btn = metro_power_ib.button;
    let metro_power_icon = metro_power_ib.icon;
    let app_mpw = app.clone();
    metro_power_btn.connect_clicked(move |_| toggle_global_metronome(&app_mpw));
    metro_vol_row.append(&metro_power_btn);
    metro_vol_row.append(&metro_mute_btn);
    metro_vol_row.append(&metro_scale);
    metro_vol_row.append(&metro_pct);
    metro_frame.zone_1.append(&metro_vol_row);

    let metro_presets_box = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&metro_presets_box, kit::UiClass::MixBar);
    metro_presets_box.set_halign(Align::Center);
    let init_metro_sound = app.borrow().metronome_sound;
    let mut metro_preset_btns = Vec::new();
    for &sound in click_audio::MetronomeSound::ALL {
        let btn = Button::new();
        kit::add_class(&btn, kit::UiClass::MixBtn);
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let icon = DrawingArea::new();
        icon.set_content_width(22);
        icon.set_content_height(18);
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        icon.set_can_target(false);
        let app_i = app.clone();
        icon.set_draw_func(move |_da, cr, w, h| {
            let a = app_i.borrow();
            let pal = a.theme_registry.palette();
            draw_ui_icon(
                cr,
                w as f64,
                h as f64,
                UiIcon::MetronomeSound(sound),
                &pal,
                a.metronome_sound == sound,
            );
        });
        ctx.registry.register_area(&icon);
        btn.set_child(Some(&icon));
        let app_ps = app.clone();
        btn.connect_clicked(move |_| select_metronome_sound(&app_ps, sound));
        ctx.register_help(
            &btn,
            kit::HelpSpec {
                title: metronome_sound_label(sound),
                shortcut: None,
                body: None,
            },
        );
        kit::set_state(&btn, kit::UiState::Active, sound == init_metro_sound);
        metro_presets_box.append(&btn);
        metro_preset_btns.push((sound, btn, icon));
    }
    metro_frame.zone_2.append(&metro_presets_box);
    let md_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let md_c = metro_scale.clone();
    md_scroll.connect_scroll(move |_c, _dx, dy| {
        let nv = (md_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        md_c.set_value(nv);
        glib::Propagation::Stop
    });
    metro_vol_row.add_controller(md_scroll);

    let metro_off_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&metro_off_sep, kit::UiClass::Divider);
    metro_frame.zone_2.append(&metro_off_sep);

    let metro_off_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let mo_lbl = kit::section_header("OFFSET");
    mo_lbl.set_xalign(0.0);
    mo_lbl.set_hexpand(true);
    metro_off_row.append(&mo_lbl);
    let mo_minus = kit::icon_btn(
        UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Decrease metronome offset",
            shortcut: None,
            body: None,
        },
        &ctx,
    )
    .button;
    mo_minus.set_focusable(false);
    mo_minus.set_focus_on_click(false);
    let metro_offset_entry = Entry::new();
    kit::add_class(&metro_offset_entry, kit::UiClass::Input);
    kit::add_class(&metro_offset_entry, kit::UiClass::TextMono);
    metro_offset_entry.set_width_chars(7);
    EditableExt::set_alignment(&metro_offset_entry, 0.5);
    metro_offset_entry.set_text(&fmt_offset(
        app.borrow().metronome_offset_ms as f64 / 1000.0,
    ));
    let app_moe = app.clone();
    metro_offset_entry.connect_activate(move |e| {
        commit_metronome_offset(&app_moe, &e.text());
        RootExt::set_focus(&app_moe.borrow().win, None::<&Widget>);
    });
    connect_dropdown_entry_focus_leave(
        &metro_offset_entry,
        app,
        OverlayId::Metronome,
        |app_c, txt| {
            commit_metronome_offset(app_c, txt);
        },
    );
    let mo_plus = kit::icon_btn(
        UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Increase metronome offset",
            shortcut: None,
            body: None,
        },
        &ctx,
    )
    .button;
    mo_plus.set_focusable(false);
    mo_plus.set_focus_on_click(false);
    let app_mom = app.clone();
    attach_hold_repeat(
        &mo_minus,
        Rc::new(move || nudge_metronome_offset(&app_mom, -METRO_OFFSET_STEP_MS)),
        app.clone(),
        |a| a.dropdowns.is_open(OverlayId::Metronome),
    );
    let app_mop = app.clone();
    attach_hold_repeat(
        &mo_plus,
        Rc::new(move || nudge_metronome_offset(&app_mop, METRO_OFFSET_STEP_MS)),
        app.clone(),
        |a| a.dropdowns.is_open(OverlayId::Metronome),
    );
    let mo_anchor = kit::icon_btn(
        UiIcon::Follow,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Sync offset to playhead",
            shortcut: None,
            body: Some("Snap nearest metronome beat to current playback time."),
        },
        &ctx,
    )
    .button;
    mo_anchor.set_focusable(false);
    mo_anchor.set_focus_on_click(false);
    let app_moa = app.clone();
    mo_anchor.connect_clicked(move |_| anchor_metronome_offset_at_playhead(&app_moa));
    let mo_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_mos = app.clone();
    mo_scroll.connect_scroll(move |_c, _dx, dy| {
        let delta = if dy > 0.0 {
            -METRO_OFFSET_STEP_MS
        } else {
            METRO_OFFSET_STEP_MS
        };
        nudge_metronome_offset(&app_mos, delta);
        glib::Propagation::Stop
    });
    metro_off_row.add_controller(mo_scroll);
    metro_off_row.append(&mo_minus);
    metro_off_row.append(&metro_offset_entry);
    metro_off_row.append(&mo_plus);
    metro_off_row.append(&mo_anchor);
    metro_frame.zone_2.append(&metro_off_row);

    let ms_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let ms_c = metro_scale.clone();
    let app_ms = app.clone();
    ms_scroll.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_ms, OverlayId::Metronome);
        let nv = (ms_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        ms_c.set_value(nv);
        glib::Propagation::Stop
    });
    metro_btn.add_controller(ms_scroll);
    left_ctrls.append(&metro_btn);

    // Tuner trigger
    let (tuner_btn, tuner_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Tuner",
            shortcut: None,
            body: Some("Chromatic DI tuner"),
        },
        18,
        16,
        |a| (UiIcon::Tuner, a.dropdowns.is_pinned(OverlayId::Tuner)),
        {
            let app_tc = app.clone();
            move || click_toggle_toolbar_dropdown(&app_tc, OverlayId::Tuner)
        },
    );
    kit::set_state(
        &tuner_btn,
        kit::UiState::Open,
        app.borrow().dropdowns.is_pinned(OverlayId::Tuner),
    );
    left_ctrls.append(&tuner_btn);

    let (edit_btn, edit_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Scenes & presets",
            shortcut: None,
            body: Some("Live scene dot · Edit scene change timestamps"),
        },
        18,
        16,
        |a| {
            let scene = if a.bias_state != BiasWinState::Stopped {
                let cap = a.active_scene_capacity();
                a.setup_session
                    .active_scene()
                    .filter(|&sc| (1..=cap).contains(&sc))
                    .map(|sc| sc as u8)
            } else {
                None
            };
            let pinned = a.dropdowns.is_pinned(OverlayId::Edit);
            (UiIcon::EditScene { scene, pinned }, pinned)
        },
        {
            let app_ec = app.clone();
            move || click_toggle_toolbar_dropdown(&app_ec, OverlayId::Edit)
        },
    );
    left_ctrls.append(&edit_btn);

    let tuner_frame = kit::popover_frame(DropdownAlign::End, 244);
    let tuner_drawer = tuner_frame.root.clone();
    tuner_drawer.set_focusable(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Tuner, &tuner_btn, &tuner_drawer);

    let tuner_canvas = DrawingArea::new();
    tuner_canvas.set_content_width(228);
    tuner_canvas.set_content_height(124);
    let app_tg = app.clone();
    tuner_canvas.set_draw_func(move |_da, cr, w, h| {
        let a = app_tg.borrow();
        draw_tuner_gauge(cr, w as f64, h as f64, &a);
    });
    ctx.registry.register_area(&tuner_canvas);
    tuner_frame.zone_1.append(&tuner_canvas);

    let tuner_footer = gtk4::Box::new(Orientation::Horizontal, 4);
    tuner_footer.set_halign(Align::Center);
    tuner_footer.set_valign(Align::Center);
    let tuner_ref_minus_ib = kit::icon_btn(
        UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Lower A4 reference",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    kit::set_state(&tuner_ref_minus_ib.button, kit::UiState::Compact, true);
    let app_trm = app.clone();
    tuner_ref_minus_ib.button.connect_clicked(move |_| {
        let hz = app_trm.borrow().tuner_a4_hz - 1.0;
        set_tuner_a4(&app_trm, hz);
    });
    let init_a4 = app.borrow().tuner_a4_hz;
    let tuner_ref_lbl = Label::builder()
        .label(format!("A4 {}", init_a4 as i32))
        .build();
    kit::add_class(&tuner_ref_lbl, kit::UiClass::TextMono);
    let ref_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_trs = app.clone();
    ref_scroll.connect_scroll(move |_c, _dx, dy| {
        let delta = if dy > 0.0 { -1.0 } else { 1.0 };
        let hz = app_trs.borrow().tuner_a4_hz + delta;
        set_tuner_a4(&app_trs, hz);
        glib::Propagation::Stop
    });
    tuner_ref_lbl.add_controller(ref_scroll);
    let ref_dbl = GestureClick::new();
    let app_trd = app.clone();
    ref_dbl.connect_pressed(move |_g, n_press, _x, _y| {
        if n_press == 2 {
            set_tuner_a4(&app_trd, DEFAULT_A4_HZ);
        }
    });
    tuner_ref_lbl.add_controller(ref_dbl);
    let tuner_ref_plus_ib = kit::icon_btn(
        UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Raise A4 reference",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    kit::set_state(&tuner_ref_plus_ib.button, kit::UiState::Compact, true);
    let app_trp = app.clone();
    tuner_ref_plus_ib.button.connect_clicked(move |_| {
        let hz = app_trp.borrow().tuner_a4_hz + 1.0;
        set_tuner_a4(&app_trp, hz);
    });
    tuner_footer.append(&tuner_ref_minus_ib.button);
    tuner_footer.append(&tuner_ref_lbl);
    tuner_footer.append(&tuner_ref_plus_ib.button);
    tuner_frame.zone_2.append(&tuner_footer);

    // Compact Overflow button (shown only below 680px)
    let compact_overflow_ib = kit::icon_btn(
        UiIcon::More,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "More tools",
            shortcut: None,
            body: Some("Transpose, Metronome, Tuner & Scenes"),
        },
        &ctx,
    );
    let compact_overflow_btn = compact_overflow_ib.button;
    let compact_overflow_icon = compact_overflow_ib.icon;
    compact_overflow_btn.set_visible(is_compact);
    left_ctrls.append(&compact_overflow_btn);
    let (
        compact_overflow_drawer,
        compact_overflow_stack,
        compact_overflow_tr_lbl,
        compact_overflow_met_toggle,
        compact_overflow_met_scale,
        compact_overflow_met_pct,
        compact_overflow_met_sound_btns,
    ) = build_compact_overflow_popover(app, &compact_overflow_btn, &ctx);

    // Remove stray appends — widgets are arranged explicitly into the 3 groups below
    left_ctrls.remove(&bias_btn);
    left_ctrls.remove(&tuner_btn);
    left_ctrls.remove(&edit_btn);
    left_ctrls.remove(&compact_overflow_btn);

    // Group 1 (Start): Playback Navigation
    let (prev_btn, _) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Previous scene",
            shortcut: Some("["),
            body: None,
        },
        18,
        16,
        |_| (UiIcon::Prev, false),
        {
            let app_prev = app.clone();
            move || jump_marker(&app_prev, -1)
        },
    );
    let (rew_btn, _) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Seek back 5s",
            shortcut: Some("Left"),
            body: None,
        },
        18,
        16,
        |_| (UiIcon::SeekBack, false),
        {
            let app_rew = app.clone();
            move || seek_by(&app_rew, -SEEK_STEP)
        },
    );
    let (play_btn, play_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::TransportPlay,
        kit::HelpSpec {
            title: "Play / Pause",
            shortcut: Some("Space"),
            body: None,
        },
        20,
        18,
        |a| {
            let p = a.pb().playing;
            (UiIcon::Play { playing: p }, p)
        },
        {
            let app_pc = app.clone();
            move || toggle_play(&app_pc)
        },
    );
    let (practice_rec_btn, practice_rec_icon) = build_practice_rec_btn(app);
    let (fwd_btn, _) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Seek forward 5s",
            shortcut: Some("Right"),
            body: None,
        },
        18,
        16,
        |_| (UiIcon::SeekFwd, false),
        {
            let app_fwd = app.clone();
            move || seek_by(&app_fwd, SEEK_STEP)
        },
    );
    let (next_btn, _) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Next scene",
            shortcut: Some("]"),
            body: None,
        },
        18,
        16,
        |_| (UiIcon::Next, false),
        {
            let app_next = app.clone();
            move || jump_marker(&app_next, 1)
        },
    );
    for b in [&prev_btn, &rew_btn, &play_btn, &fwd_btn, &next_btn] {
        nav_ctrls.append(b);
    }

    let (loop_btn, loop_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Loop",
            shortcut: Some("L"),
            body: Some("Loop range, count-in & speed"),
        },
        18,
        16,
        |a| {
            let active = a.pb().loop_enabled || a.dropdowns.is_pinned(OverlayId::Looper);
            (UiIcon::Loop, active)
        },
        {
            let app_lc = app.clone();
            move || click_toggle_toolbar_dropdown(&app_lc, OverlayId::Looper)
        },
    );
    let (rec_btn, rec_icon) = make_themed_icon_btn(
        app,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Recording session",
            shortcut: None,
            body: Some("Open dry DI recording studio"),
        },
        18,
        16,
        |a| (UiIcon::RecSession, !a.rec_running() && a.rec_open()),
        {
            let app_rc = app.clone();
            move || {
                let op = !app_rc.borrow().rec_open();
                set_rec_open(&app_rc, op);
            }
        },
    );
    let practice_btn = build_practice_toolbar_btn(app);
    let practice_drawer = build_practice_drawer(app, &practice_rec_btn);
    // Keep practice_btn hidden from Row 4 (single plain solid red circle ● trigger only)
    practice_btn.set_visible(false);

    // Apply initial compact visibility
    metro_btn.set_visible(!is_compact);
    tuner_btn.set_visible(!is_compact);
    edit_btn.set_visible(!is_compact);

    // Group 2 (Center): Playback & Tab Modifiers
    // Reorder vol_btn, mix_btn, loop_btn, metro_btn, compact_overflow_btn | settings
    playback_ctrls.insert_child_after(&loop_btn, Some(&mix_btn));
    playback_ctrls.reorder_child_after(&metro_btn, Some(&loop_btn));
    playback_ctrls.append(&compact_overflow_btn);
    let tab_ctrl_sep = gtk4::Separator::new(Orientation::Vertical);
    kit::add_class(&tab_ctrl_sep, kit::UiClass::Divider);
    playback_ctrls.append(&tab_ctrl_sep);
    playback_ctrls.append(&tab_w.settings_btn);

    // Group 3 (End): Input, Effects, Learning & Recording
    let input_sep = gtk4::Separator::new(Orientation::Vertical);
    kit::add_class(&input_sep, kit::UiClass::Divider);
    input_ctrls.append(&bias_btn);
    input_ctrls.append(&tuner_btn);
    input_ctrls.append(&edit_btn);
    input_ctrls.append(&input_sep);
    input_ctrls.append(practice_hub_btn);
    input_ctrls.append(recall_pill);
    input_ctrls.append(&practice_rec_btn);
    input_ctrls.append(&practice_btn);
    input_ctrls.append(&rec_btn);

    controls.set_start_widget(Some(&playback_ctrls));
    controls.set_center_widget(Some(&nav_ctrls));
    controls.set_end_widget(Some(&input_ctrls));
    panel.append(&controls);

    build_edit_drawer(app, &edit_btn);
    panel.append(&tabs_drawer);
    build_looper_drawer(app, &loop_btn);
    panel.append(&build_rec_drawer(app));

    // Player Overlay (timeline hover pill)
    let player_overlay = Overlay::new();
    player_overlay.set_child(Some(&panel));
    let tl_hover_lbl = Label::builder().label("").build();
    kit::add_class(&tl_hover_lbl, kit::UiClass::Chip);
    tl_hover_lbl.set_halign(Align::Start);
    tl_hover_lbl.set_valign(Align::Start);
    tl_hover_lbl.set_can_target(false);
    tl_hover_lbl.set_visible(false);
    player_overlay.add_overlay(&tl_hover_lbl);
    player_overlay.set_measure_overlay(&tl_hover_lbl, false);

    {
        let mut a = app.borrow_mut();
        a.shell_ui.player_card = Some(panel);
        a.shell_ui.tab_ctrl_sep = Some(tab_ctrl_sep);
        a.shell_ui.metro_power_btn = Some(metro_power_btn);
        a.shell_ui.metro_power_icon = Some(metro_power_icon);
        a.shell_ui.metro_offset_entry = Some(metro_offset_entry);
        a.shell_ui.bias_preset_chip = Some(bias_preset_chip);
        a.shell_ui.bias_preset_btn = Some(bias_preset_btn);
        a.shell_ui.bias_preset_chev = Some(bp_chev);
        a.shell_ui.bias_presets_menu = Some(bias_presets_menu);
        a.shell_ui.bias_presets_scroll = Some(bias_presets_scroll);
        a.shell_ui.bias_sink_toggle_btn = Some(bias_sink_toggle_btn);
        a.shell_ui.bias_sink_toggle_lbl = Some(bias_sink_toggle_lbl);
        a.shell_ui.bias_sink_chev = Some(bs_chev);
        a.shell_ui.bias_sinks_menu = Some(bias_sinks_menu);
        a.shell_ui.bias_sinks_scroll = Some(bias_sinks_scroll);
        a.shell_ui.compact_overflow_btn = Some(compact_overflow_btn);
        a.shell_ui.compact_overflow_icon = Some(compact_overflow_icon);
        a.shell_ui.compact_overflow_drawer = Some(compact_overflow_drawer);
        a.shell_ui.compact_overflow_stack = Some(compact_overflow_stack);
        a.shell_ui.compact_overflow_tr_lbl = Some(compact_overflow_tr_lbl);
        a.shell_ui.compact_overflow_met_toggle = Some(compact_overflow_met_toggle);
        a.shell_ui.compact_overflow_met_scale = Some(compact_overflow_met_scale);
        a.shell_ui.compact_overflow_met_pct = Some(compact_overflow_met_pct);
        a.shell_ui.compact_overflow_met_sound_btns = compact_overflow_met_sound_btns;
        a.shell_ui.compact_mode = is_compact;
        a.play_btn = Some(play_btn);
        a.play_icon = Some(play_icon);
        a.mode_btns = mode_btns;
        a.mode_icons = mode_icons;
        a.mix_btn = Some(mix_btn);
        a.mix_icon = Some(mix_icon);
        a.mix_drawer = Some(mix_drawer);
        a.timeline = Some(timeline);
        sync_timeline_waveform_borrowed(&mut a);
        a.tl_hover_lbl = Some(tl_hover_lbl);
        a.player_overlay = Some(player_overlay.clone());
        a.time_cur = Some(time_cur);
        a.count_in_lbl = Some(count_in_lbl);
        a.time_tot = Some(time_tot);
        a.vol_btn = Some(vol_btn);
        a.vol_icon = Some(vol_icon);
        a.vol_scale = Some(vol_scale);
        a.vol_pct = Some(vol_pct);
        a.vol_box = Some(vol_box);
        a.sound_drawer = Some(sound_drawer);
        a.sound_play_mute_icon = Some(sound_play_mute_icon);
        a.transpose_entry = Some(transpose_entry);
        a.transpose_minus_btn = Some(transpose_minus_btn);
        a.transpose_plus_btn = Some(transpose_plus_btn);
        refresh_transpose_widgets(&a);
        a.inst_vol_box = Some(inst_vol_box);
        a.inst_vol_btn = Some(inst_vol_btn);
        a.inst_vol_icon = Some(inst_vol_icon);
        a.inst_vol_scale = Some(inst_vol_scale);
        a.inst_vol_pct_lbl = Some(inst_vol_pct_lbl);
        refresh_instrument_vol_widgets(&mut a);
        a.bias_btn = Some(bias_btn);
        a.bias_icon = Some(bias_icon);
        a.bias_drawer = Some(bias_drawer);
        a.bias_power_btn = Some(bias_power_btn);
        a.bias_power_icon = Some(bias_power_icon);
        a.bias_win_btn = Some(bias_win_btn);
        a.bias_win_icon = Some(bias_win_icon);
        a.bias_route_status_lbl = Some(bias_route_status_lbl);
        a.bias_fix_btn = Some(bias_fix_btn);
        a.bias_sinks_box = Some(bias_sinks_box);
        a.bias_presets_box = Some(bias_presets_box);
        refresh_bias_btn(&a);
        refresh_bias_route_widgets(&a);
        a.edit_btn = Some(edit_btn);
        a.edit_icon = Some(edit_icon);
        a.scene_semaphore_box = Some(scene_semaphore_box);
        a.loop_btn = Some(loop_btn);
        a.loop_icon = Some(loop_icon);
        a.practice_rec_btn = Some(practice_rec_btn);
        a.practice_rec_icon = Some(practice_rec_icon);
        a.practice_btn = Some(practice_btn);
        a.practice_drawer = Some(practice_drawer);
        refresh_practice_ui(&a);
        a.rec_btn = Some(rec_btn);
        a.rec_icon = Some(rec_icon);
        a.metro_btn = Some(metro_btn);
        a.metro_icon = Some(metro_icon);
        a.metro_drawer = Some(metro_drawer);
        a.metro_vol_row = Some(metro_vol_row);
        a.metro_mute_icon = Some(metro_mute_icon);
        a.metro_scale = Some(metro_scale);
        a.metro_pct = Some(metro_pct);
        a.metro_preset_btns = metro_preset_btns;
        a.tuner_btn = Some(tuner_btn);
        a.tuner_icon = Some(tuner_icon);
        a.tuner_drawer = Some(tuner_drawer);
        a.tuner_canvas = Some(tuner_canvas);
        a.tuner_ref_lbl = Some(tuner_ref_lbl);
        refresh_play_metronome_beats(&a);
        refresh_metro_dropdown_widgets(&a);
        refresh_tab_toolbar_btn_visibility(&a);
        refresh_player_widgets(&a);
    }
    ensure_timer(app);
    rebuild_bias_presets(app);
    player_overlay
}
