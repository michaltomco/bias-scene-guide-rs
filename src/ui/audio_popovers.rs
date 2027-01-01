use super::shell;
use super::{
    App, METRO_OFFSET_STEP_MS, VOL_STEP, adjust_instrument_volume, adjust_transpose, adjust_volume,
    anchor_metronome_offset_at_playhead, apply_dirty_ui_borrowed, attach_hold_repeat,
    bias_has_alert, click_toggle_toolbar_dropdown, commit_metronome_offset, commit_transpose_entry,
    connect_dropdown_entry_focus_leave, dispatch_playback, dispatch_playback_borrowed,
    format_transpose_semitones, hover_enter_toolbar_dropdown, kit, nudge_metronome_offset,
    rebuild_bias_presets, refresh_bias_btn, refresh_bias_route_widgets,
    refresh_instrument_vol_widgets, refresh_metro_dropdown_widgets, run_deferred_ui_actions,
    schedule_prefs_save, select_metronome_sound, should_commit_transpose_focus_leave,
    toggle_bias_power, toggle_bias_window, toggle_floating_submenu, toggle_global_metronome,
    toggle_instrument_mute, toggle_metronome_mute, toggle_mute, wire_floating_submenu_motion,
    wire_toolbar_dropdown_motion,
};
use crate::bias_audio::MAX_INSTRUMENT_PCT;
use crate::click_audio;
use crate::hypr::BiasWinState;
use crate::icons::{self, MixIconKind, UiIcon, draw_ui_icon};
use crate::playback_coordinator::PlaybackIntent;
use crate::song_catalog::ALL_TRACK_MODES;
use crate::toolbar_dropdowns::{DropdownAlign, OverlayId};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Button, DrawingArea, Entry, EventControllerFocus, EventControllerScroll,
    EventControllerScrollFlags, GestureClick, Label, Orientation, PolicyType, Scale,
    ScrolledWindow, Widget,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

pub(super) struct MixPopoverView {
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) mode_btns: BTreeMap<String, Button>,
    pub(super) mode_icons: BTreeMap<String, DrawingArea>,
}

pub(super) struct SoundPopoverView {
    pub(super) vol_btn: Button,
    pub(super) vol_icon: DrawingArea,
    pub(super) vol_scale: Scale,
    pub(super) vol_box: gtk4::Box,
    pub(super) drawer: gtk4::Box,
    pub(super) play_mute_icon: DrawingArea,
    pub(super) transpose_entry: Entry,
    pub(super) transpose_minus_btn: Button,
    pub(super) transpose_plus_btn: Button,
}

pub(super) struct BiasPopoverView {
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) power_btn: Button,
    pub(super) power_icon: DrawingArea,
    pub(super) win_btn: Button,
    pub(super) win_icon: DrawingArea,
    pub(super) preset_chip: Label,
    pub(super) preset_btn: Button,
    pub(super) presets_menu: gtk4::Box,
    pub(super) presets_scroll: ScrolledWindow,
    pub(super) presets_box: gtk4::Box,
    pub(super) route_status_lbl: Label,
    pub(super) fix_btn: Button,
    pub(super) sink_toggle_btn: Button,
    pub(super) sink_toggle_lbl: Label,
    pub(super) sinks_menu: gtk4::Box,
    pub(super) sinks_scroll: ScrolledWindow,
    pub(super) sinks_box: gtk4::Box,
    pub(super) inst_vol_box: gtk4::Box,
    pub(super) inst_vol_icon: DrawingArea,
    pub(super) inst_vol_scale: Scale,
    pub(super) inst_vol_pct_lbl: Label,
}

pub(super) struct MetronomePopoverView {
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) vol_row: gtk4::Box,
    pub(super) power_btn: Button,
    pub(super) power_icon: kit::IconView,
    pub(super) mute_icon: DrawingArea,
    pub(super) preset_btns: Vec<(click_audio::MetronomeSound, Button, DrawingArea)>,
    pub(super) offset_entry: Entry,
}

pub(super) fn mix_icon_spec(mk: &str) -> (MixIconKind, bool, &'static str) {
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

pub(super) fn metronome_sound_label(sound: click_audio::MetronomeSound) -> &'static str {
    match sound {
        click_audio::MetronomeSound::Woodblock => "Woodblock Click",
        click_audio::MetronomeSound::Rimshot => "Rimshot Click",
        click_audio::MetronomeSound::Digital => "Digital Beep",
        click_audio::MetronomeSound::Cowbell => "Cowbell Click",
        click_audio::MetronomeSound::HiHat => "Hi-Hat Click",
    }
}

pub(super) fn make_themed_icon_btn(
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
        let pal = shell::try_ui_shell()
            .map(|s| s.theme_registry.palette())
            .unwrap_or_else(|| crate::theme::resolve_palette(a.theme_mode).0);
        let (icon, active) = icon_fn(&a);
        draw_ui_icon(cr, w as f64, h as f64, icon, &pal, active);
    });
    ctx.registry.register_area(&ic);
    b.set_child(Some(&ic));
    b.connect_clicked(move |_| on_click());
    ctx.register_help(&b, help);
    (b, ic)
}

pub(super) fn build_mix_popover(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
    is_compact: bool,
) -> MixPopoverView {
    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&seg, kit::UiClass::MixBar);
    seg.set_halign(Align::Center);
    let mut mode_btns = BTreeMap::new();
    let mut mode_icons = BTreeMap::new();
    let init_mix = app.borrow().pb().mix_mode.clone();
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
        kit::set_state(&b, kit::UiState::Active, mk == init_mix);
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
            let pal = shell::try_ui_shell()
                .map(|s| s.theme_registry.palette())
                .unwrap_or_else(|| crate::theme::resolve_palette(a.theme_mode).0);
            let active = a.pb().mix_mode == mk_s;
            let en = super::shell::try_ui_shell()
                .and_then(|s| s.transport.mix.mode_btns.get(&mk_s).cloned())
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
                .core
                .setup_session
                .song()
                .is_some_and(|s| s.tracks.contains_key(&mk_m));
            if !has_t {
                return;
            }
            app_m
                .borrow()
                .core
                .inst_detect
                .notify_user_override_if_opposing(
                    crate::instrument_detector::UserOverrideKind::AudioMix {
                        mix_mode: mk_m.clone(),
                    },
                );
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

    let (btn, icon) = make_themed_icon_btn(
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
            let active = a.core.dropdowns.is_pinned(OverlayId::AudioMix);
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

    let mix_frame = kit::popover_frame(DropdownAlign::Start, 0);
    let drawer = mix_frame.root.clone();
    drawer.set_visible(false);
    mix_frame.zone_1.append(&seg);
    wire_toolbar_dropdown_motion(app, OverlayId::AudioMix, &btn, &drawer);

    MixPopoverView {
        btn,
        icon,
        drawer,
        mode_btns,
        mode_icons,
    }
}

pub(super) fn build_sound_popover(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
) -> SoundPopoverView {
    let player = app.borrow().player().clone();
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
                    vol: a.player().volume().round().clamp(0.0, 100.0) as u8,
                    muted: a.player().muted(),
                },
                a.core.dropdowns.is_pinned(OverlayId::Sound),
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

    let sound_frame = kit::popover_frame(DropdownAlign::Start, 220);
    let drawer = sound_frame.root.clone();
    drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Sound, &vol_btn, &drawer);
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
    let (sound_play_mute_btn, play_mute_icon) = make_themed_icon_btn(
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
                    vol: a.player().volume().round().clamp(0.0, 100.0) as u8,
                    muted: a.player().muted(),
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
        let (deferred, should_unmute) = {
            let mut a = app_vv.borrow_mut();
            let outcome =
                dispatch_playback_borrowed(&mut a, PlaybackIntent::SetVolume { volume: v });
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            vp_c.set_text(&format!("{}%", v.round() as i32));
            (deferred, a.player().muted() && v > 0.5)
        };
        run_deferred_ui_actions(&app_vv, deferred);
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
    let transpose_minus_btn = kit::icon_btn(
        UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Transpose down",
            shortcut: None,
            body: None,
        },
        ctx,
    )
    .button;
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
    transpose_entry.set_text(&format_transpose_semitones(player.transpose()));
    let app_ta = app.clone();
    transpose_entry.connect_activate(move |e| {
        let txt = e.text().to_string();
        commit_transpose_entry(&app_ta, &txt);
        let win = shell::try_ui_shell()
            .expect("UiShell installed")
            .win
            .clone();
        RootExt::set_focus(&win, None::<&Widget>);
    });
    let transpose_focus_slug: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let tr_focus_in = EventControllerFocus::new();
    let app_tfi = app.clone();
    let slug_tfi = transpose_focus_slug.clone();
    tr_focus_in.connect_enter(move |_| {
        *slug_tfi.borrow_mut() = app_tfi
            .borrow()
            .core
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
                        a.core.dropdowns.is_open(OverlayId::Sound),
                        a.core.setup_session.song().map(|s| s.slug.as_str()),
                        slug,
                    )
                })
            };
            if should_commit {
                commit_transpose_entry(app_c, txt);
            }
        },
    );
    let transpose_plus_btn = kit::icon_btn(
        UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Transpose up",
            shortcut: None,
            body: None,
        },
        ctx,
    )
    .button;
    let app_trp = app.clone();
    transpose_plus_btn.connect_clicked(move |_| {
        adjust_transpose(&app_trp, 1);
    });
    transpose_row.append(&tr_lbl);
    transpose_row.append(&transpose_minus_btn);
    transpose_row.append(&transpose_entry);
    transpose_row.append(&transpose_plus_btn);
    sound_frame.zone_2.append(&transpose_row);

    SoundPopoverView {
        vol_btn,
        vol_icon,
        vol_scale,
        vol_box,
        drawer,
        play_mute_icon,
        transpose_entry,
        transpose_minus_btn,
        transpose_plus_btn,
    }
}

pub(super) fn build_bias_popover(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
) -> BiasPopoverView {
    let (btn, icon) = make_themed_icon_btn(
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
                    pinned: a.core.dropdowns.is_pinned(OverlayId::BiasSound),
                    alert: bias_has_alert(a),
                }),
                a.core.dropdowns.is_pinned(OverlayId::BiasSound),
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
    btn.add_controller(bias_rclick);
    let bias_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bs = app.clone();
    bias_sc.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_bs, OverlayId::BiasSound);
        adjust_instrument_volume(&app_bs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    btn.add_controller(bias_sc);

    let bias_frame = kit::popover_frame(DropdownAlign::End, 268);
    bias_frame.show_zone_3(true);
    let drawer = bias_frame.root.clone();
    drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, OverlayId::BiasSound, &btn, &drawer);
    let bd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bds = app.clone();
    bd_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_instrument_volume(&app_bds, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    drawer.add_controller(bd_sc);

    // Zone 1: Power + Show/Hide eye + active Preset/Set chip
    let bias_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 4);
    bias_ctrl_row.set_valign(Align::Center);
    let (power_btn, power_icon) = make_themed_icon_btn(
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
    let (win_btn, win_icon) = make_themed_icon_btn(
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
    let preset_btn = Button::new();
    kit::add_class(&preset_btn, kit::UiClass::BtnAction);
    preset_btn.set_hexpand(true);
    preset_btn.set_focusable(false);
    preset_btn.set_focus_on_click(false);
    let bp_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let preset_chip = Label::builder()
        .label("No preset")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&preset_chip, kit::UiClass::TextBody);
    let _preset_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &ctx.registry);
    bp_row.append(&preset_chip);
    bp_row.append(&_preset_chev.area);
    preset_btn.set_child(Some(&bp_row));
    ctx.register_help(
        &preset_btn,
        kit::HelpSpec {
            title: "BIAS FX 2 preset",
            shortcut: None,
            body: Some("Choose a Preset or Preset Set for this Song"),
        },
    );
    bias_ctrl_row.append(&preset_btn);
    bias_ctrl_row.append(&win_btn);
    bias_ctrl_row.append(&power_btn);
    bias_frame.zone_1.append(&bias_ctrl_row);

    let presets_menu = gtk4::Box::new(Orientation::Vertical, 0);
    presets_menu.set_visible(false);
    wire_floating_submenu_motion(app, OverlayId::BiasSound, &presets_menu);
    let presets_scroll = ScrolledWindow::new();
    presets_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    presets_scroll.set_propagate_natural_width(false);
    presets_scroll.set_propagate_natural_height(true);
    presets_scroll.set_max_content_height(210);
    let presets_box = gtk4::Box::new(Orientation::Vertical, 4);
    presets_scroll.set_child(Some(&presets_box));
    presets_menu.append(&presets_scroll);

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
        let unmuted = a.inst_vol_muted && v > 0.5;
        if unmuted {
            a.inst_vol_muted = false;
            a.inst_audio.request_set_mute(false);
        }
        a.inst_audio.request_set_volume(v);
        refresh_instrument_vol_widgets(&mut a);
        if unmuted {
            refresh_bias_btn(&a);
            refresh_bias_route_widgets(&a);
        }
    });
    inst_vol_box.append(&inst_vol_btn);
    inst_vol_box.append(&inst_vol_scale);
    inst_vol_box.append(&inst_vol_pct_lbl);
    bias_frame.zone_2.append(&inst_vol_box);

    // Zone 3 (behind hairline divider): output status, conditional fix button, collapsible sink list
    let bias_route_hdr_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let bias_route_hdr = kit::section_header("OUTPUT");
    bias_route_hdr.set_hexpand(true);
    let route_status_lbl = Label::builder().label("Checking…").xalign(1.0).build();
    kit::add_class(&route_status_lbl, kit::UiClass::Badge);
    bias_route_hdr_row.append(&bias_route_hdr);
    bias_route_hdr_row.append(&route_status_lbl);
    bias_frame.zone_3.append(&bias_route_hdr_row);

    let fix_btn = kit::action_btn(
        "Route to Focusrite",
        None,
        kit::ButtonVariant::Primary,
        Some(kit::HelpSpec {
            title: "Route to Focusrite",
            shortcut: None,
            body: Some("Restore BIAS FX 2 audio routing"),
        }),
        ctx,
    );
    fix_btn.set_focusable(false);
    fix_btn.set_focus_on_click(false);
    fix_btn.set_visible(false);
    let app_bfx = app.clone();
    fix_btn.connect_clicked(move |_| {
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
    bias_frame.zone_3.append(&fix_btn);

    let sink_toggle_btn = Button::new();
    kit::add_class(&sink_toggle_btn, kit::UiClass::BtnAction);
    sink_toggle_btn.set_hexpand(true);
    sink_toggle_btn.set_focusable(false);
    sink_toggle_btn.set_focus_on_click(false);
    let bs_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let sink_toggle_lbl = Label::builder()
        .label("No output")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&sink_toggle_lbl, kit::UiClass::TextBody);
    let _sink_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &ctx.registry);
    bs_row.append(&sink_toggle_lbl);
    bs_row.append(&_sink_chev.area);
    sink_toggle_btn.set_child(Some(&bs_row));
    ctx.register_help(
        &sink_toggle_btn,
        kit::HelpSpec {
            title: "BIAS FX 2 output",
            shortcut: None,
            body: Some("Choose an audio output device"),
        },
    );
    bias_frame.zone_3.append(&sink_toggle_btn);

    let sinks_menu = gtk4::Box::new(Orientation::Vertical, 0);
    sinks_menu.set_visible(false);
    wire_floating_submenu_motion(app, OverlayId::BiasSound, &sinks_menu);
    let sinks_scroll = ScrolledWindow::new();
    sinks_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    sinks_scroll.set_propagate_natural_width(false);
    sinks_scroll.set_propagate_natural_height(true);
    sinks_scroll.set_max_content_height(160);
    let sinks_box = gtk4::Box::new(Orientation::Vertical, 4);
    sinks_scroll.set_child(Some(&sinks_box));
    sinks_menu.append(&sinks_scroll);

    {
        let app_bp = app.clone();
        preset_btn.connect_clicked(move |_| {
            rebuild_bias_presets(&app_bp);
            toggle_floating_submenu(&app_bp, OverlayId::BiasPresets);
        });
    }
    {
        let app_bs = app.clone();
        sink_toggle_btn.connect_clicked(move |_| {
            toggle_floating_submenu(&app_bs, OverlayId::BiasSinks);
        });
    }

    BiasPopoverView {
        btn,
        icon,
        drawer,
        power_btn,
        power_icon,
        win_btn,
        win_icon,
        preset_chip,
        preset_btn,
        presets_menu,
        presets_scroll,
        presets_box,
        route_status_lbl,
        fix_btn,
        sink_toggle_btn,
        sink_toggle_lbl,
        sinks_menu,
        sinks_scroll,
        sinks_box,
        inst_vol_box,
        inst_vol_icon,
        inst_vol_scale,
        inst_vol_pct_lbl,
    }
}

pub(super) fn build_metronome_popover(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
) -> MetronomePopoverView {
    let (init_metro_on, init_metro_vol, init_metro_sound, init_metro_offset_ms) = {
        let a = app.borrow();
        (
            a.pb().metronome_enabled,
            a.metronome_volume,
            a.metronome_sound,
            a.metronome_offset_ms,
        )
    };
    let (btn, icon) = make_themed_icon_btn(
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
                a.pb().metronome_enabled || a.core.dropdowns.is_pinned(OverlayId::Metronome),
            )
        },
        {
            let app_mc = app.clone();
            move || click_toggle_toolbar_dropdown(&app_mc, OverlayId::Metronome)
        },
    );
    kit::set_state(&btn, kit::UiState::Active, init_metro_on);

    let metro_frame = kit::popover_frame(DropdownAlign::Start, 232);
    let drawer = metro_frame.root.clone();
    drawer.set_focusable(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Metronome, &btn, &drawer);

    let vol_row = gtk4::Box::new(Orientation::Horizontal, 6);
    vol_row.set_valign(Align::Center);
    kit::set_state(
        &vol_row,
        kit::UiState::Muted,
        !init_metro_on || init_metro_vol <= 0,
    );
    let (metro_mute_btn, mute_icon) = make_themed_icon_btn(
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
                    muted: a.core.audio_settings.is_click_muted() || a.metronome_volume <= 0,
                },
                false,
            )
        },
        {
            let app_mmb = app.clone();
            move || toggle_metronome_mute(&app_mmb)
        },
    );
    let scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    kit::add_class(&scale, kit::UiClass::Slider);
    scale.set_hexpand(true);
    scale.set_valign(Align::Center);
    scale.set_draw_value(false);
    scale.set_focusable(false);
    scale.set_value(init_metro_vol as f64);
    let pct = Label::builder()
        .label(format!("{}%", init_metro_vol))
        .xalign(1.0)
        .width_chars(4)
        .build();
    kit::add_class(&pct, kit::UiClass::TextMono);
    let app_mv = app.clone();
    let mp_c = pct.clone();
    scale.connect_value_changed(move |sc| {
        let v = sc.value().round().clamp(0.0, 100.0);
        mp_c.set_text(&format!("{}%", v as i32));
        {
            let mut a = app_mv.borrow_mut();
            a.metronome_volume = v as i32;
            a.core.audio_settings.set_click_volume_pct(v as f32);
            if v > 0.5 && a.core.audio_settings.is_click_muted() {
                a.core.audio_settings.set_click_muted(false);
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
            body: None,
        },
        ctx,
    );
    let power_btn = metro_power_ib.button;
    let power_icon = metro_power_ib.icon;
    let app_mpw = app.clone();
    power_btn.connect_clicked(move |_| toggle_global_metronome(&app_mpw));
    vol_row.append(&power_btn);
    vol_row.append(&metro_mute_btn);
    vol_row.append(&scale);
    vol_row.append(&pct);
    metro_frame.zone_1.append(&vol_row);

    let metro_presets_box = gtk4::Box::new(Orientation::Horizontal, 2);
    kit::add_class(&metro_presets_box, kit::UiClass::MixBar);
    metro_presets_box.set_halign(Align::Center);
    let mut preset_btns = Vec::new();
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
        let app_i = app.clone();
        si.set_draw_func(move |_da, cr, w, h| {
            let a = app_i.borrow();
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
        kit::set_state(&sb, kit::UiState::Active, sound == init_metro_sound);
        metro_presets_box.append(&sb);
        preset_btns.push((sound, sb, si));
    }
    metro_frame.zone_2.append(&metro_presets_box);
    let md_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let md_c = scale.clone();
    md_scroll.connect_scroll(move |_c, _dx, dy| {
        let nv = (md_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        md_c.set_value(nv);
        glib::Propagation::Stop
    });
    vol_row.add_controller(md_scroll);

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
        ctx,
    )
    .button;
    mo_minus.set_focusable(false);
    mo_minus.set_focus_on_click(false);
    let offset_entry = Entry::new();
    kit::add_class(&offset_entry, kit::UiClass::Input);
    kit::add_class(&offset_entry, kit::UiClass::TextMono);
    offset_entry.set_width_chars(7);
    EditableExt::set_alignment(&offset_entry, 0.5);
    offset_entry.set_text(&crate::util::fmt_offset(
        init_metro_offset_ms as f64 / 1000.0,
    ));
    let app_moe = app.clone();
    offset_entry.connect_activate(move |e| {
        commit_metronome_offset(&app_moe, &e.text());
        if let Some(sh) = shell::try_ui_shell() {
            RootExt::set_focus(&sh.win, None::<&Widget>);
        }
    });
    connect_dropdown_entry_focus_leave(&offset_entry, app, OverlayId::Metronome, |app_c, txt| {
        commit_metronome_offset(app_c, txt);
    });
    let mo_plus = kit::icon_btn(
        UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Increase metronome offset",
            shortcut: None,
            body: None,
        },
        ctx,
    )
    .button;
    mo_plus.set_focusable(false);
    mo_plus.set_focus_on_click(false);
    let app_mom = app.clone();
    attach_hold_repeat(
        &mo_minus,
        Rc::new(move || nudge_metronome_offset(&app_mom, -METRO_OFFSET_STEP_MS)),
        app.clone(),
        |a| a.core.dropdowns.is_open(OverlayId::Metronome),
    );
    let app_mop = app.clone();
    attach_hold_repeat(
        &mo_plus,
        Rc::new(move || nudge_metronome_offset(&app_mop, METRO_OFFSET_STEP_MS)),
        app.clone(),
        |a| a.core.dropdowns.is_open(OverlayId::Metronome),
    );
    let mo_anchor = kit::icon_btn(
        UiIcon::Follow,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Sync offset to playhead",
            shortcut: None,
            body: Some("Snap nearest metronome beat to current playback time."),
        },
        ctx,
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
    metro_off_row.append(&offset_entry);
    metro_off_row.append(&mo_plus);
    metro_off_row.append(&mo_anchor);
    metro_frame.zone_2.append(&metro_off_row);

    let ms_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let ms_c = scale.clone();
    let app_ms = app.clone();
    ms_scroll.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_ms, OverlayId::Metronome);
        let nv = (ms_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        ms_c.set_value(nv);
        glib::Propagation::Stop
    });
    btn.add_controller(ms_scroll);

    MetronomePopoverView {
        btn,
        icon,
        drawer,
        vol_row,
        power_btn,
        power_icon,
        mute_icon,
        preset_btns,
        offset_entry,
    }
}
