use super::audio_popovers::{
    build_bias_popover, build_metronome_popover, build_mix_popover, build_sound_popover,
    make_themed_icon_btn,
};
use super::edit_drawer::{EditDrawerView, build_edit_drawer};
use super::header::{CompactOverflowView, build_compact_overflow_popover};
use super::looper::{LooperView, build_looper_drawer};
use super::practice_rec::{
    PracticeRecView, build_practice_drawer, build_practice_rec_btn, build_practice_toolbar_btn,
};
use super::recording::{RecordingView, build_rec_drawer};
use super::shell;
use super::tabs_drawer::{TabsView, build_tabs_drawer};
use super::transport::TransportView;
use super::tuner_view::{TunerView, build_tuner_popover};
use super::{
    App, SEEK_STEP, TIMELINE_PAD, build_lick_ab_buttons, click_toggle_toolbar_dropdown,
    draw_timeline, jump_marker, kit, refresh_player_widgets, seek_by, seek_to, set_rec_open,
    toggle_play, x_to_time,
};
use crate::icons::UiIcon;
use crate::toolbar_dropdowns::OverlayId;
use gtk4::prelude::*;
use gtk4::{
    Align, Button, CenterBox, DrawingArea, EventControllerMotion, GestureDrag, Label, Orientation,
    Overlay,
};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) struct PlayerBuildOutput {
    pub(super) player_overlay: Overlay,
    pub(super) player_card: gtk4::Box,
    pub(super) transport: TransportView,
    pub(super) tabs: TabsView,
    pub(super) recording: RecordingView,
    pub(super) edit: EditDrawerView,
    pub(super) looper: LooperView,
    pub(super) tuner: TunerView,
    pub(super) practice: PracticeRecView,
    pub(super) overflow: CompactOverflowView,
    pub(super) compact_mode: bool,
}

pub(super) fn build_player(
    app: &Rc<RefCell<App>>,
    practice_hub_btn: &Button,
    recall_pill: &Button,
) -> PlayerBuildOutput {
    let ctx = app.borrow().kit_ctx();
    let is_compact = app.borrow().card_width < 680;

    let panel = gtk4::Box::new(Orientation::Vertical, 6);
    kit::add_class(&panel, kit::UiClass::PlayerStrip);
    kit::add_class(&panel, kit::UiClass::PlayerCard);
    panel.set_hexpand(true);
    panel.set_vexpand(app.borrow().core.dropdowns.is_tabs_open() || app.borrow().rec_open());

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
    if let Some(sw) = shell::ui_widgets() {
        let mut lw = sw.licks.borrow_mut();
        lw.info_strip = Some(lick_info_strip);
        lw.info_meta_box = Some(lick_info_meta_box);
        lw.strip_set_a_btn = Some(strip_set_a_btn);
        lw.strip_set_b_btn = Some(strip_set_b_btn);
        lw.strip_clear_ab_btn = Some(strip_clear_ab_btn);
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

    // Build surface popovers and tabs drawer
    let tabs = build_tabs_drawer(app);
    let mix = build_mix_popover(app, &ctx, is_compact);
    let sound = build_sound_popover(app, &ctx);
    let bias = build_bias_popover(app, &ctx);
    let metro = build_metronome_popover(app, &ctx);
    let tuner = build_tuner_popover(app, &ctx);
    let overflow = build_compact_overflow_popover(app, &ctx, is_compact);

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
            let scene = if a.bias_state != crate::hypr::BiasWinState::Stopped {
                let cap = a.active_scene_capacity();
                a.core
                    .setup_session
                    .active_scene()
                    .filter(|&sc| (1..=cap).contains(&sc))
                    .map(|sc| sc as u8)
            } else {
                None
            };
            let pinned = a.core.dropdowns.is_pinned(OverlayId::Edit);
            (UiIcon::EditScene { scene, pinned }, pinned)
        },
        {
            let app_ec = app.clone();
            move || click_toggle_toolbar_dropdown(&app_ec, OverlayId::Edit)
        },
    );

    // Row 4: Unified 3-group studio toolbar (Playback & Tabs | Playback Nav | Input/Effects/Learning/Recording)
    let controls = CenterBox::new();
    kit::add_class(&controls, kit::UiClass::TransportBar);
    let playback_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    playback_ctrls.set_halign(Align::Start);
    kit::add_class(&playback_ctrls, kit::UiClass::ToolbarGroup);
    let nav_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    nav_ctrls.set_halign(Align::Center);
    kit::add_class(&nav_ctrls, kit::UiClass::ToolbarGroup);
    let input_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    kit::add_class(&input_ctrls, kit::UiClass::ToolbarGroup);

    // Group 1 (Center): Playback Navigation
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
            let (_, _, icon_active) = super::looper::loop_btn_visual_state(
                a.pb().loop_enabled,
                a.core.dropdowns.is_pinned(OverlayId::Looper),
            );
            (UiIcon::Loop, icon_active)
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

    let (practice_rec_btn, practice_rec_icon) = build_practice_rec_btn(app);
    let practice_btn = build_practice_toolbar_btn(app);
    // Keep practice_btn hidden from Row 4 (single plain solid red circle trigger only)
    practice_btn.set_visible(false);
    let practice = build_practice_drawer(app, practice_rec_btn, practice_rec_icon, practice_btn);

    // Apply initial compact visibility
    metro.btn.set_visible(!is_compact);
    tuner.btn.set_visible(!is_compact);
    edit_btn.set_visible(!is_compact);

    // Group 2 (Start): Playback & Tab Modifiers
    playback_ctrls.append(&sound.vol_btn);
    playback_ctrls.append(&mix.btn);
    playback_ctrls.append(&loop_btn);
    playback_ctrls.append(&metro.btn);
    playback_ctrls.append(&overflow.btn);
    let tab_ctrl_sep = gtk4::Separator::new(Orientation::Vertical);
    kit::add_class(&tab_ctrl_sep, kit::UiClass::Divider);
    playback_ctrls.append(&tab_ctrl_sep);
    playback_ctrls.append(&tabs.settings_btn);

    // Group 3 (End): Input, Effects, Learning & Recording
    let input_sep = gtk4::Separator::new(Orientation::Vertical);
    kit::add_class(&input_sep, kit::UiClass::Divider);
    input_ctrls.append(&bias.btn);
    input_ctrls.append(&tuner.btn);
    input_ctrls.append(&edit_btn);
    input_ctrls.append(&input_sep);
    input_ctrls.append(practice_hub_btn);
    input_ctrls.append(recall_pill);
    input_ctrls.append(&practice.rec_btn);
    input_ctrls.append(&practice.btn);
    input_ctrls.append(&rec_btn);

    controls.set_start_widget(Some(&playback_ctrls));
    controls.set_center_widget(Some(&nav_ctrls));
    controls.set_end_widget(Some(&input_ctrls));
    panel.append(&controls);

    let edit = build_edit_drawer(app, &edit_btn);
    panel.append(&tabs.drawer);
    let looper = build_looper_drawer(app, &loop_btn);
    let recording = build_rec_drawer(app);
    panel.append(&recording.drawer);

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

    let transport = TransportView {
        play_btn,
        play_icon,
        timeline,
        tl_hover_lbl,
        time_cur,
        count_in_lbl,
        time_tot,
        scene_semaphore_box,
        edit_btn,
        edit_icon,
        loop_btn,
        loop_icon,
        rec_btn,
        rec_icon,
        tab_ctrl_sep,
        mix,
        sound,
        bias,
        metro,
    };

    PlayerBuildOutput {
        player_overlay,
        player_card: panel,
        transport,
        tabs,
        recording,
        edit,
        looper,
        tuner,
        practice,
        overflow,
        compact_mode: is_compact,
    }
}
