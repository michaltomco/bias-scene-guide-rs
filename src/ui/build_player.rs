use super::*;

pub(super) fn build_player(app: &Rc<RefCell<App>>, song: &SongInfo) -> Overlay {
    let player = app.borrow().player.clone();
    player.load_song(&song.slug, song.tracks.clone(), song.duration);
    {
        let mut a = app.borrow_mut();
        let snap = player.snapshot();
        a.cur_dur = song.duration;
        a.cur_pos = snap.pos;
        a.cur_playing = snap.playing;
        a.cur_mode = snap.mode;
    }

    let panel = gtk4::Box::new(Orientation::Vertical, 6);
    panel.add_css_class("player");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    // Row 1: Single-line 9-icon Audio Mix bar
    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    seg.add_css_class("seg-group");
    seg.set_halign(Align::Center);
    let mut mode_btns = BTreeMap::new();
    let mut mode_icons = BTreeMap::new();
    for &mk in ALL_TRACK_MODES {
        if matches!(mk, "no_bass" | "no_guitar" | "no_vocals" | "no_drums") {
            let sep = gtk4::Box::new(Orientation::Horizontal, 0);
            sep.add_css_class("seg-sep");
            seg.append(&sep);
        }
        let b = Button::new();
        b.add_css_class("seg-btn");
        b.add_css_class("seg-mix");
        b.set_focusable(false);
        b.set_focus_on_click(false);
        b.set_sensitive(song.tracks.contains_key(mk));
        if mk == app.borrow().cur_mode {
            b.add_css_class("seg-on");
        }
        let icon = DrawingArea::new();
        icon.set_content_width(24);
        icon.set_content_height(18);
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        let app_i = app.clone();
        let mk_s = mk.to_string();
        icon.set_draw_func(move |_da, cr, w, h| {
            let a = app_i.borrow();
            let active = a.cur_mode == mk_s;
            let en = a
                .mode_btns
                .get(&mk_s)
                .map(|bt| bt.is_sensitive())
                .unwrap_or(true);
            icons::draw_mix_icon(cr, w as f64, h as f64, &mk_s, active, en);
        });
        b.set_child(Some(&icon));
        let app_m = app.clone();
        let mk_m = mk.to_string();
        let has_t = song.tracks.contains_key(mk);
        b.connect_clicked(move |_| {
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
    panel.append(&seg);

    // Compact single-track Lick info strip (replaces Audio Mix bar while in Lick Mode)
    let lick_info_strip = gtk4::Box::new(Orientation::Horizontal, 6);
    lick_info_strip.add_css_class("lick-info-strip");
    lick_info_strip.set_halign(Align::Center);
    lick_info_strip.set_visible(false);
    let lick_info_meta_box = gtk4::Box::new(Orientation::Horizontal, 6);
    lick_info_meta_box.set_valign(Align::Center);
    lick_info_strip.append(&lick_info_meta_box);

    let lick_strip_ab_box = gtk4::Box::new(Orientation::Horizontal, 3);
    lick_strip_ab_box.set_valign(Align::Center);
    let strip_set_a_btn = Button::with_label("Set A");
    strip_set_a_btn.add_css_class("lick-chip");
    strip_set_a_btn.set_focusable(false);
    strip_set_a_btn.set_focus_on_click(false);
    let app_ssa = app.clone();
    strip_set_a_btn.connect_clicked(move |_| lick_set_loop_a(&app_ssa));

    let strip_set_b_btn = Button::with_label("Set B");
    strip_set_b_btn.add_css_class("lick-chip");
    strip_set_b_btn.set_focusable(false);
    strip_set_b_btn.set_focus_on_click(false);
    let app_ssb = app.clone();
    strip_set_b_btn.connect_clicked(move |_| lick_set_loop_b(&app_ssb));

    let strip_clear_ab_btn = Button::with_label("Clear");
    strip_clear_ab_btn.add_css_class("lick-chip");
    strip_clear_ab_btn.set_focusable(false);
    strip_clear_ab_btn.set_focus_on_click(false);
    let app_sca = app.clone();
    strip_clear_ab_btn.connect_clicked(move |_| lick_clear_loop(&app_sca));

    lick_strip_ab_box.append(&strip_set_a_btn);
    lick_strip_ab_box.append(&strip_set_b_btn);
    lick_strip_ab_box.append(&strip_clear_ab_btn);
    lick_info_strip.append(&lick_strip_ab_box);
    panel.append(&lick_info_strip);
    {
        let mut a = app.borrow_mut();
        a.licks.mix_bar = Some(seg.clone());
        a.licks.info_strip = Some(lick_info_strip);
        a.licks.info_meta_box = Some(lick_info_meta_box);
        a.licks.strip_set_a_btn = Some(strip_set_a_btn);
        a.licks.strip_set_b_btn = Some(strip_set_b_btn);
        a.licks.strip_clear_ab_btn = Some(strip_clear_ab_btn);
    }

    // Row 2: Interactive Cairo timeline
    let timeline = DrawingArea::new();
    timeline.set_content_height(22);
    timeline.set_hexpand(true);
    let app_tl = app.clone();
    timeline.set_draw_func(move |_da, cr, w, _h| draw_timeline(cr, w as f64, &app_tl.borrow()));

    let drag = GestureDrag::new();
    drag.set_button(1);
    let (app_db, tl_db) = (app.clone(), timeline.clone());
    drag.connect_drag_begin(move |_g, sx, _sy| {
        let mut a = app_db.borrow_mut();
        a.dragging = true;
        a.drag_start_x = sx;
        a.cur_pos = x_to_time(&a, &tl_db, sx);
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
        a.cur_pos = x_to_time(&a, &tl_du, x);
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
        app_dc.borrow_mut().dragging = false;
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

    // Row 3: Timestamps + centered Loop Count-In badge (zero layout shift)
    let meta = CenterBox::new();
    let time_cur = Label::builder().label("0:00").xalign(0.0).build();
    time_cur.add_css_class("tcode");
    let count_in_lbl = Label::builder().label("").xalign(0.5).build();
    count_in_lbl.add_css_class("count-in-badge");
    count_in_lbl.set_valign(Align::Center);
    count_in_lbl.set_visible(false);
    let time_tot = Label::builder()
        .label(fmt_time(song.duration))
        .xalign(1.0)
        .build();
    time_tot.add_css_class("tcode");
    meta.set_start_widget(Some(&time_cur));
    meta.set_center_widget(Some(&count_in_lbl));
    meta.set_end_widget(Some(&time_tot));
    panel.append(&meta);

    // Row 4: Controls ([Sound] [Auto] [BIAS] [1 2 3 4] [Metro] | [|◀] [◀◀] [▶] [▶▶] [▶|] | [Edit] [Loop] [Tabs] [Rec])
    let controls = CenterBox::new();
    let left_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);

    // Compact toolbar speaker icon (tooltip-free): hover previews Playback slider,
    // scroll wheel adjusts Playback volume by ±5% and shows slider, click pins open/closed.
    let vol_btn = Button::new();
    vol_btn.add_css_class("vol-btn");
    vol_btn.set_valign(Align::Center);
    vol_btn.set_focusable(false);
    vol_btn.set_focus_on_click(false);
    let vol_icon = DrawingArea::new();
    vol_icon.set_content_width(18);
    vol_icon.set_content_height(16);
    vol_icon.set_halign(Align::Center);
    vol_icon.set_valign(Align::Center);
    let app_vi = app.clone();
    vol_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_vi.borrow();
        icons::draw_vol_icon(
            cr,
            w as f64,
            h as f64,
            a.player.volume(),
            a.player.muted(),
            a.dropdowns.is_pinned(ToolbarDropdown::Sound),
        );
    });
    vol_btn.set_child(Some(&vol_icon));
    let app_vc = app.clone();
    vol_btn
        .connect_clicked(move |_| click_toggle_toolbar_dropdown(&app_vc, ToolbarDropdown::Sound));
    let vol_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_vs = app.clone();
    vol_sc.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_vs, ToolbarDropdown::Sound);
        adjust_volume(&app_vs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    vol_btn.add_controller(vol_sc);
    left_ctrls.append(&vol_btn);

    // Floating Playback Sound dropdown (0-100%)
    let sound_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    sound_drawer.add_css_class("sound-drawer");
    sound_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Sound, &vol_btn, &sound_drawer);
    let sd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_sds = app.clone();
    sd_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_volume(&app_sds, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    sound_drawer.add_controller(sd_sc);

    // Playback row
    let vol_box = gtk4::Box::new(Orientation::Horizontal, 6);
    vol_box.add_css_class("sound-row");
    if player.muted() || player.volume() <= 0.5 {
        vol_box.add_css_class("vol-muted");
    }
    let sound_play_mute_btn = Button::new();
    sound_play_mute_btn.add_css_class("sound-mute-btn");
    sound_play_mute_btn.set_valign(Align::Center);
    sound_play_mute_btn.set_focusable(false);
    sound_play_mute_btn.set_focus_on_click(false);
    let sound_play_mute_icon = DrawingArea::new();
    sound_play_mute_icon.set_content_width(18);
    sound_play_mute_icon.set_content_height(16);
    sound_play_mute_icon.set_halign(Align::Center);
    sound_play_mute_icon.set_valign(Align::Center);
    let app_pmi = app.clone();
    sound_play_mute_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_pmi.borrow();
        icons::draw_vol_icon(
            cr,
            w as f64,
            h as f64,
            a.player.volume(),
            a.player.muted(),
            false,
        );
    });
    sound_play_mute_btn.set_child(Some(&sound_play_mute_icon));
    let app_pmc = app.clone();
    sound_play_mute_btn.connect_clicked(move |_| toggle_mute(&app_pmc));
    let vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    vol_scale.add_css_class("vol-scale");
    vol_scale.set_size_request(120, -1);
    vol_scale.set_hexpand(true);
    vol_scale.set_valign(Align::Center);
    vol_scale.set_value(player.volume());
    vol_scale.set_focusable(false);
    let vol_pct = Label::builder()
        .label(format!("{}%", player.volume().round() as i32))
        .xalign(1.0)
        .build();
    vol_pct.add_css_class("vol-pct");
    vol_pct.set_width_chars(5);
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
    sound_drawer.append(&vol_box);

    // Transpose button (immediately after Playback Sound): hover previews, scroll steps ±1,
    // click pins open/closed, right-click resets to 0.
    let transpose_btn = Button::new();
    transpose_btn.add_css_class("transpose-btn");
    transpose_btn.set_valign(Align::Center);
    transpose_btn.set_focusable(false);
    transpose_btn.set_focus_on_click(false);
    let transpose_icon = DrawingArea::new();
    transpose_icon.set_content_width(18);
    transpose_icon.set_content_height(16);
    transpose_icon.set_halign(Align::Center);
    transpose_icon.set_valign(Align::Center);
    let app_tri = app.clone();
    transpose_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_transpose_icon(
            cr,
            w as f64,
            h as f64,
            app_tri
                .borrow()
                .dropdowns
                .is_pinned(ToolbarDropdown::Transpose),
        );
    });
    transpose_btn.set_child(Some(&transpose_icon));
    let app_trc = app.clone();
    transpose_btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_trc, ToolbarDropdown::Transpose)
    });
    let tr_rclick = GestureClick::new();
    tr_rclick.set_button(3);
    let app_trr = app.clone();
    tr_rclick.connect_pressed(move |_g, _n, _x, _y| {
        set_transpose(&app_trr, crate::mpv::DEFAULT_TRANSPOSE);
    });
    transpose_btn.add_controller(tr_rclick);
    let tr_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_trs = app.clone();
    tr_sc.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_trs, ToolbarDropdown::Transpose);
        let step = if dy > 0.0 {
            -1
        } else if dy < 0.0 {
            1
        } else {
            0
        };
        if step != 0 {
            adjust_transpose(&app_trs, step);
        }
        glib::Propagation::Stop
    });
    transpose_btn.add_controller(tr_sc);
    left_ctrls.append(&transpose_btn);

    // Floating Transpose dropdown (attached to card_overlay in render_song_info)
    let transpose_drawer = gtk4::Box::new(Orientation::Vertical, 0);
    transpose_drawer.add_css_class("transpose-drawer");
    transpose_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(
        app,
        ToolbarDropdown::Transpose,
        &transpose_btn,
        &transpose_drawer,
    );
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
    transpose_drawer.add_controller(trd_sc);

    let transpose_row = gtk4::Box::new(Orientation::Horizontal, 4);
    transpose_row.add_css_class("transpose-row");
    transpose_row.set_valign(Align::Center);
    let transpose_minus_btn = Button::with_label("−");
    transpose_minus_btn.add_css_class("loop-nudge");
    transpose_minus_btn.set_focusable(false);
    transpose_minus_btn.set_focus_on_click(false);
    let app_trm = app.clone();
    transpose_minus_btn.connect_clicked(move |_| {
        adjust_transpose(&app_trm, -1);
    });
    let transpose_entry = Entry::new();
    transpose_entry.add_css_class("transpose-val");
    transpose_entry.set_hexpand(true);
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
    let transpose_song_slug = song.slug.clone();
    connect_dropdown_entry_focus_leave(
        &transpose_entry,
        app,
        ToolbarDropdown::Transpose,
        move |app_c, txt| {
            let should_commit = {
                let a = app_c.borrow();
                should_commit_transpose_focus_leave(
                    a.dropdowns.is_open(ToolbarDropdown::Transpose),
                    a.setup_session.song().map(|s| s.slug.as_str()),
                    &transpose_song_slug,
                )
            };
            if should_commit {
                commit_transpose_entry(app_c, txt);
            }
        },
    );
    let transpose_plus_btn = Button::with_label("+");
    transpose_plus_btn.add_css_class("loop-nudge");
    transpose_plus_btn.set_focusable(false);
    transpose_plus_btn.set_focus_on_click(false);
    let app_trp = app.clone();
    transpose_plus_btn.connect_clicked(move |_| {
        adjust_transpose(&app_trp, 1);
    });
    transpose_row.append(&transpose_minus_btn);
    transpose_row.append(&transpose_entry);
    transpose_row.append(&transpose_plus_btn);
    transpose_drawer.append(&transpose_row);

    // BIAS FX 2 button: hover previews Instrument volume, scroll adjusts ±5% and shows slider,
    // left-click pins dropdown open/closed, right-click toggles BIAS FX 2 window.
    let bias_btn = Button::new();
    bias_btn.add_css_class("bias-btn");
    bias_btn.set_valign(Align::Center);
    bias_btn.set_focusable(false);
    bias_btn.set_focus_on_click(false);
    let bias_icon = DrawingArea::new();
    bias_icon.set_content_width(18);
    bias_icon.set_content_height(16);
    bias_icon.set_halign(Align::Center);
    bias_icon.set_valign(Align::Center);
    let app_bi = app.clone();
    bias_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_bi.borrow();
        icons::draw_bias_icon(
            cr,
            w as f64,
            h as f64,
            a.bias_state == BiasWinState::Visible,
            a.bias_state == BiasWinState::Hidden,
            a.bias_launching,
            a.dropdowns.is_pinned(ToolbarDropdown::BiasSound),
        );
    });
    bias_btn.set_child(Some(&bias_icon));
    let app_bb = app.clone();
    bias_btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_bb, ToolbarDropdown::BiasSound)
    });
    let bias_rclick = GestureClick::new();
    bias_rclick.set_button(3);
    let app_brc = app.clone();
    bias_rclick.connect_pressed(move |_g, _n, _x, _y| toggle_bias_window(&app_brc));
    bias_btn.add_controller(bias_rclick);
    let bias_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bs = app.clone();
    bias_sc.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_bs, ToolbarDropdown::BiasSound);
        adjust_instrument_volume(&app_bs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    bias_btn.add_controller(bias_sc);
    left_ctrls.append(&bias_btn);

    // Floating BIAS FX 2 / Instrument Sound dropdown (0-150% software boost)
    let bias_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    bias_drawer.add_css_class("sound-drawer");
    bias_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::BiasSound, &bias_btn, &bias_drawer);
    let bd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bds = app.clone();
    bd_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_instrument_volume(&app_bds, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    bias_drawer.add_controller(bd_sc);

    let bias_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    bias_ctrl_row.set_homogeneous(true);
    bias_ctrl_row.set_halign(Align::Start);

    let bias_power_btn = Button::new();
    bias_power_btn.add_css_class("bias-win-btn");
    bias_power_btn.set_focusable(false);
    bias_power_btn.set_focus_on_click(false);
    let bias_power_icon = DrawingArea::new();
    bias_power_icon.set_content_width(16);
    bias_power_icon.set_content_height(16);
    bias_power_icon.set_halign(Align::Center);
    bias_power_icon.set_valign(Align::Center);
    let app_bpi = app.clone();
    bias_power_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_power_icon(
            cr,
            w as f64,
            h as f64,
            app_bpi.borrow().bias_state != BiasWinState::Stopped,
        );
    });
    bias_power_btn.set_child(Some(&bias_power_icon));
    let app_bpc = app.clone();
    bias_power_btn.connect_clicked(move |_| toggle_bias_power(&app_bpc));

    let bias_win_btn = Button::new();
    bias_win_btn.add_css_class("bias-win-btn");
    bias_win_btn.set_focusable(false);
    bias_win_btn.set_focus_on_click(false);
    let bias_win_icon = DrawingArea::new();
    bias_win_icon.set_content_width(20);
    bias_win_icon.set_content_height(16);
    bias_win_icon.set_halign(Align::Center);
    bias_win_icon.set_valign(Align::Center);
    let app_bwi = app.clone();
    bias_win_icon.set_draw_func(move |_da, cr, w, h| {
        let st = app_bwi.borrow().bias_state;
        icons::draw_eye_icon(
            cr,
            w as f64,
            h as f64,
            st == BiasWinState::Visible,
            st != BiasWinState::Stopped,
        );
    });
    bias_win_btn.set_child(Some(&bias_win_icon));
    let app_bwc = app.clone();
    bias_win_btn.connect_clicked(move |_| toggle_bias_window(&app_bwc));

    bias_ctrl_row.append(&bias_power_btn);
    bias_ctrl_row.append(&bias_win_btn);
    bias_drawer.append(&bias_ctrl_row);

    // Instrument row (live BIAS FX 2_x64 PipeWire stream, 0-150% software boost)
    let inst_vol_box = gtk4::Box::new(Orientation::Horizontal, 6);
    inst_vol_box.add_css_class("sound-row");
    let inst_vol_btn = Button::new();
    inst_vol_btn.add_css_class("sound-mute-btn");
    inst_vol_btn.set_valign(Align::Center);
    inst_vol_btn.set_focusable(false);
    inst_vol_btn.set_focus_on_click(false);
    let inst_vol_icon = DrawingArea::new();
    inst_vol_icon.set_content_width(18);
    inst_vol_icon.set_content_height(16);
    inst_vol_icon.set_halign(Align::Center);
    inst_vol_icon.set_valign(Align::Center);
    let app_ivi = app.clone();
    inst_vol_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_ivi.borrow();
        let (vol, muted) = if a.inst_available {
            (a.inst_vol_pct, a.inst_vol_muted)
        } else {
            (100.0, false)
        };
        icons::draw_vol_icon(cr, w as f64, h as f64, vol, muted, false);
    });
    inst_vol_btn.set_child(Some(&inst_vol_icon));
    let app_ivc = app.clone();
    inst_vol_btn.connect_clicked(move |_| toggle_instrument_mute(&app_ivc));
    let inst_vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, MAX_INSTRUMENT_PCT, 1.0);
    inst_vol_scale.add_css_class("vol-scale");
    inst_vol_scale.set_size_request(120, -1);
    inst_vol_scale.set_hexpand(true);
    inst_vol_scale.set_valign(Align::Center);
    inst_vol_scale.set_focusable(false);
    let inst_vol_pct_lbl = Label::builder().label("—").xalign(1.0).build();
    inst_vol_pct_lbl.add_css_class("vol-pct");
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
    bias_drawer.append(&inst_vol_box);

    let metro_btn = Button::new();
    metro_btn.add_css_class("metro-btn");
    if app.borrow().metronome_enabled {
        metro_btn.add_css_class("metro-on");
    }
    metro_btn.set_valign(Align::Center);
    metro_btn.set_focusable(false);
    metro_btn.set_focus_on_click(false);
    let metro_icon = DrawingArea::new();
    metro_icon.set_content_width(18);
    metro_icon.set_content_height(16);
    metro_icon.set_halign(Align::Center);
    metro_icon.set_valign(Align::Center);
    let app_mi = app.clone();
    metro_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_mi.borrow();
        icons::draw_metronome_icon(
            cr,
            w as f64,
            h as f64,
            a.metronome_enabled || a.dropdowns.is_pinned(ToolbarDropdown::Metronome),
        );
    });
    metro_btn.set_child(Some(&metro_icon));
    let app_mc = app.clone();
    metro_btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_mc, ToolbarDropdown::Metronome)
    });

    // Floating Metronome dropdown (attached to card_overlay in render_song_info)
    let metro_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    metro_drawer.add_css_class("sound-drawer");
    metro_drawer.set_focusable(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Metronome, &metro_btn, &metro_drawer);

    let init_metro_on = app.borrow().metronome_enabled;
    let init_metro_vol = app.borrow().metronome_volume;
    let metro_vol_row = gtk4::Box::new(Orientation::Horizontal, 6);
    metro_vol_row.add_css_class("sound-row");
    metro_vol_row.set_valign(Align::Center);
    if !init_metro_on || init_metro_vol <= 0 {
        metro_vol_row.add_css_class("vol-muted");
    }
    let metro_mute_btn = Button::new();
    metro_mute_btn.add_css_class("sound-mute-btn");
    metro_mute_btn.set_valign(Align::Center);
    metro_mute_btn.set_focusable(false);
    metro_mute_btn.set_focus_on_click(false);
    let metro_mute_icon = DrawingArea::new();
    metro_mute_icon.set_content_width(18);
    metro_mute_icon.set_content_height(16);
    metro_mute_icon.set_halign(Align::Center);
    metro_mute_icon.set_valign(Align::Center);
    let app_mmi = app.clone();
    metro_mute_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_mmi.borrow();
        icons::draw_vol_icon(
            cr,
            w as f64,
            h as f64,
            a.metronome_volume as f64,
            !a.metronome_enabled,
            false,
        );
    });
    metro_mute_btn.set_child(Some(&metro_mute_icon));
    let app_mmb = app.clone();
    metro_mute_btn.connect_clicked(move |_| toggle_global_metronome(&app_mmb));

    let metro_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    metro_scale.add_css_class("vol-scale");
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
    metro_pct.add_css_class("vol-pct");
    let app_mv = app.clone();
    let mp_c = metro_pct.clone();
    metro_scale.connect_value_changed(move |sc| {
        let v = sc.value().round().clamp(0.0, 100.0);
        mp_c.set_text(&format!("{}%", v as i32));
        {
            let mut a = app_mv.borrow_mut();
            a.metronome_volume = v as i32;
            a.audio_settings.set_click_volume_pct(v as f32);
            refresh_metro_dropdown_widgets(&a);
        }
        schedule_prefs_save(&app_mv, false);
    });
    metro_vol_row.append(&metro_mute_btn);
    metro_vol_row.append(&metro_scale);
    metro_vol_row.append(&metro_pct);
    metro_drawer.append(&metro_vol_row);

    let metro_presets_box = gtk4::Box::new(Orientation::Horizontal, 4);
    metro_presets_box.set_homogeneous(true);
    let init_metro_sound = app.borrow().metronome_sound;
    let mut metro_preset_btns = Vec::new();
    for &sound in rec_audio::MetronomeSound::ALL {
        let btn = Button::new();
        btn.add_css_class("metro-preset-btn");
        if sound == init_metro_sound {
            btn.add_css_class("metro-preset-on");
        }
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let icon = DrawingArea::new();
        icon.set_content_width(22);
        icon.set_content_height(18);
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        let app_psi = app.clone();
        icon.set_draw_func(move |_da, cr, w, h| {
            let active = app_psi.borrow().metronome_sound == sound;
            icons::draw_metronome_sound_icon(cr, w as f64, h as f64, sound, active);
        });
        btn.set_child(Some(&icon));
        let app_ps = app.clone();
        btn.connect_clicked(move |_| select_metronome_sound(&app_ps, sound));
        metro_presets_box.append(&btn);
        metro_preset_btns.push((sound, btn, icon));
    }
    metro_drawer.append(&metro_presets_box);
    let md_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let md_c = metro_scale.clone();
    md_scroll.connect_scroll(move |_c, _dx, dy| {
        let nv = (md_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        md_c.set_value(nv);
        glib::Propagation::Stop
    });
    metro_drawer.add_controller(md_scroll);

    // Mouse-wheel over toolbar icon adjusts metronome volume in ±5% steps and previews dropdown.
    let ms_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let ms_c = metro_scale.clone();
    let app_ms = app.clone();
    ms_scroll.connect_scroll(move |_c, _dx, dy| {
        hover_enter_toolbar_dropdown(&app_ms, ToolbarDropdown::Metronome);
        let nv = (ms_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        ms_c.set_value(nv);
        glib::Propagation::Stop
    });
    metro_btn.add_controller(ms_scroll);
    left_ctrls.append(&metro_btn);

    let tuner_btn = Button::new();
    tuner_btn.add_css_class("tuner-btn");
    if app.borrow().dropdowns.is_pinned(ToolbarDropdown::Tuner) {
        tuner_btn.add_css_class("tuner-on");
    }
    tuner_btn.set_valign(Align::Center);
    tuner_btn.set_focusable(false);
    tuner_btn.set_focus_on_click(false);
    let tuner_icon = DrawingArea::new();
    tuner_icon.set_content_width(18);
    tuner_icon.set_content_height(16);
    tuner_icon.set_halign(Align::Center);
    tuner_icon.set_valign(Align::Center);
    let app_ti = app.clone();
    tuner_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_tuner_icon(
            cr,
            w as f64,
            h as f64,
            app_ti.borrow().dropdowns.is_pinned(ToolbarDropdown::Tuner),
        );
    });
    tuner_btn.set_child(Some(&tuner_icon));
    let app_tc = app.clone();
    tuner_btn
        .connect_clicked(move |_| click_toggle_toolbar_dropdown(&app_tc, ToolbarDropdown::Tuner));
    left_ctrls.append(&tuner_btn);

    // Floating Tuner dropdown (attached to card_overlay in render_song_info)
    let tuner_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    tuner_drawer.add_css_class("tuner-drawer");
    tuner_drawer.set_focusable(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Tuner, &tuner_btn, &tuner_drawer);

    let tuner_canvas = DrawingArea::new();
    tuner_canvas.set_content_width(228);
    tuner_canvas.set_content_height(124);
    let app_tg = app.clone();
    tuner_canvas.set_draw_func(move |_da, cr, w, h| {
        let a = app_tg.borrow();
        draw_tuner_gauge(cr, w as f64, h as f64, &a);
    });
    tuner_drawer.append(&tuner_canvas);

    let tuner_footer = gtk4::Box::new(Orientation::Horizontal, 4);
    tuner_footer.set_halign(Align::Center);
    tuner_footer.set_valign(Align::Center);

    let tuner_ref_minus = Button::with_label("−");
    tuner_ref_minus.add_css_class("tuner-ref-btn");
    tuner_ref_minus.set_focusable(false);
    tuner_ref_minus.set_focus_on_click(false);
    let app_trm = app.clone();
    tuner_ref_minus.connect_clicked(move |_| {
        let hz = app_trm.borrow().tuner_a4_hz - 1.0;
        set_tuner_a4(&app_trm, hz);
    });

    let init_a4 = app.borrow().tuner_a4_hz;
    let tuner_ref_lbl = Label::builder()
        .label(format!("A4 {}", init_a4 as i32))
        .build();
    tuner_ref_lbl.add_css_class("tuner-ref-lbl");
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

    let tuner_ref_plus = Button::with_label("+");
    tuner_ref_plus.add_css_class("tuner-ref-btn");
    tuner_ref_plus.set_focusable(false);
    tuner_ref_plus.set_focus_on_click(false);
    let app_trp = app.clone();
    tuner_ref_plus.connect_clicked(move |_| {
        let hz = app_trp.borrow().tuner_a4_hz + 1.0;
        set_tuner_a4(&app_trp, hz);
    });

    tuner_footer.append(&tuner_ref_minus);
    tuner_footer.append(&tuner_ref_lbl);
    tuner_footer.append(&tuner_ref_plus);
    tuner_drawer.append(&tuner_footer);

    let mid_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    mid_ctrls.set_halign(Align::Center);

    type DrawBtnFn = Box<dyn Fn(&Context, f64, f64)>;
    let make_btn =
        |cls: &str, draw_fn: DrawBtnFn, on_click: Box<dyn Fn()>| -> (Button, DrawingArea) {
            let b = Button::new();
            b.add_css_class(cls);
            b.set_focusable(false);
            b.set_focus_on_click(false);
            let ic = DrawingArea::new();
            ic.set_content_width(18);
            ic.set_content_height(16);
            ic.set_halign(Align::Center);
            ic.set_valign(Align::Center);
            ic.set_draw_func(move |_da, cr, w, h| draw_fn(cr, w as f64, h as f64));
            b.set_child(Some(&ic));
            b.connect_clicked(move |_| on_click());
            (b, ic)
        };

    let app_prev = app.clone();
    let (prev_btn, _) = make_btn(
        "step-btn",
        Box::new(|cr, w, h| icons::draw_step_icon(cr, w, h, -1)),
        Box::new(move || jump_marker(&app_prev, -1)),
    );
    let app_rew = app.clone();
    let (rew_btn, _) = make_btn(
        "step-btn",
        Box::new(|cr, w, h| icons::draw_seek_icon(cr, w, h, -1)),
        Box::new(move || seek_by(&app_rew, -SEEK_STEP)),
    );
    let app_pi = app.clone();
    let app_pc = app.clone();
    let (play_btn, play_icon) = make_btn(
        "play-btn",
        Box::new(move |cr, w, h| icons::draw_play_icon(cr, w, h, app_pi.borrow().cur_playing)),
        Box::new(move || toggle_play(&app_pc)),
    );
    let practice_rec_btn = build_practice_rec_btn(app);
    let app_fwd = app.clone();
    let (fwd_btn, _) = make_btn(
        "step-btn",
        Box::new(|cr, w, h| icons::draw_seek_icon(cr, w, h, 1)),
        Box::new(move || seek_by(&app_fwd, SEEK_STEP)),
    );
    let app_next = app.clone();
    let (next_btn, _) = make_btn(
        "step-btn",
        Box::new(|cr, w, h| icons::draw_step_icon(cr, w, h, 1)),
        Box::new(move || jump_marker(&app_next, 1)),
    );
    for b in [
        &prev_btn,
        &rew_btn,
        &play_btn,
        &practice_rec_btn,
        &fwd_btn,
        &next_btn,
    ] {
        mid_ctrls.append(b);
    }

    let right_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    let app_ei = app.clone();
    let app_ec = app.clone();
    let (edit_btn, edit_icon) = make_btn(
        "edit-btn",
        Box::new(move |cr, w, h| {
            let (col, pinned) = {
                let a = app_ei.borrow();
                let c = if a.bias_state != BiasWinState::Stopped {
                    let cap = a.active_scene_capacity();
                    a.setup_session
                        .active_scene()
                        .filter(|&sc| (1..=cap).contains(&sc))
                        .map(scene_color)
                } else {
                    None
                };
                (c, a.dropdowns.is_pinned(ToolbarDropdown::Edit))
            };
            icons::draw_edit_icon(cr, w, h, col, pinned);
        }),
        Box::new(move || {
            click_toggle_toolbar_dropdown(&app_ec, ToolbarDropdown::Edit);
        }),
    );
    let app_li = app.clone();
    let app_lc = app.clone();
    let (loop_btn, loop_icon) = make_btn(
        "loop-btn",
        Box::new(move |cr, w, h| {
            let a = app_li.borrow();
            icons::draw_loop_icon(
                cr,
                w,
                h,
                a.loop_enabled || a.dropdowns.is_pinned(ToolbarDropdown::Looper),
            );
        }),
        Box::new(move || {
            click_toggle_toolbar_dropdown(&app_lc, ToolbarDropdown::Looper);
        }),
    );
    let app_ti = app.clone();
    let app_tc = app.clone();
    let (tabs_btn, tabs_icon) = make_btn(
        "tabs-btn",
        Box::new(move |cr, w, h| icons::draw_tabs_icon(cr, w, h, app_ti.borrow().tabs_open)),
        Box::new(move || {
            let op = !app_tc.borrow().tabs_open;
            set_tabs_open(&app_tc, op);
        }),
    );
    let app_ri = app.clone();
    let app_rc = app.clone();
    let (rec_btn, rec_icon) = make_btn(
        "rec-btn",
        Box::new(move |cr, w, h| {
            let a = app_ri.borrow();
            icons::draw_record_icon(cr, w, h, a.rec_open, a.rec_engine.is_running());
        }),
        Box::new(move || {
            let op = !app_rc.borrow().rec_open;
            set_rec_open(&app_rc, op);
        }),
    );
    let practice_btn = build_practice_toolbar_btn(app);
    let practice_drawer = build_practice_drawer(app, &practice_btn);
    right_ctrls.append(&edit_btn);
    right_ctrls.append(&loop_btn);
    right_ctrls.append(&practice_btn);
    right_ctrls.append(&tabs_btn);
    right_ctrls.append(&rec_btn);

    controls.set_start_widget(Some(&left_ctrls));
    controls.set_center_widget(Some(&mid_ctrls));
    controls.set_end_widget(Some(&right_ctrls));
    panel.append(&controls);

    // Edit drawer (15 rows before scrolling)
    let edit_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    edit_drawer.add_css_class("edit-drawer");
    edit_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Edit, &edit_btn, &edit_drawer);
    let edit_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_ctrl_row.set_halign(Align::Center);
    let auto_btn = Button::new();
    auto_btn.add_css_class("auto-btn");
    auto_btn.set_focusable(false);
    auto_btn.set_focus_on_click(false);
    auto_btn.set_sensitive(!app.borrow().setup_session.markers().is_empty());
    let auto_icon = DrawingArea::new();
    auto_icon.set_content_width(18);
    auto_icon.set_content_height(16);
    auto_icon.set_halign(Align::Center);
    auto_icon.set_valign(Align::Center);
    let app_ai = app.clone();
    auto_icon.set_draw_func(move |_da, cr, w, h| {
        let act = app_ai.borrow().setup_session.auto_switch();
        icons::draw_auto_icon(cr, w as f64, h as f64, act);
    });
    auto_btn.set_child(Some(&auto_icon));
    let app_ac = app.clone();
    auto_btn.connect_clicked(move |_| toggle_auto(&app_ac));
    edit_ctrl_row.append(&auto_btn);
    edit_drawer.append(&edit_ctrl_row);

    let scene_semaphore_box = gtk4::Box::new(Orientation::Vertical, 3);
    scene_semaphore_box.set_halign(Align::Center);
    edit_drawer.append(&scene_semaphore_box);
    let edit_set_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_set_bar.add_css_class("edit-set-bar");
    edit_set_bar.set_halign(Align::Center);
    edit_set_bar.set_visible(false);
    let edit_reset_btn = Button::with_label("Reset to Song default");
    edit_reset_btn.add_css_class("edit-set-action");
    edit_reset_btn.set_focusable(false);
    edit_reset_btn.set_focus_on_click(false);
    edit_reset_btn.set_tooltip_text(Some(
        "Discard this Preset Set's timeline override and restore the Song default",
    ));
    let app_rst = app.clone();
    edit_reset_btn.connect_clicked(move |_| {
        reset_active_set_timeline(&app_rst);
    });
    let edit_promote_btn = Button::with_label("Save as Song default");
    edit_promote_btn.add_css_class("edit-set-promote");
    edit_promote_btn.set_focusable(false);
    edit_promote_btn.set_focus_on_click(false);
    edit_promote_btn.set_visible(false);
    edit_promote_btn.set_tooltip_text(Some(
        "Promote this Preset Set's timeline to become the Song's official default",
    ));
    let app_prm = app.clone();
    edit_promote_btn.connect_clicked(move |_| {
        promote_active_set_timeline(&app_prm);
    });
    edit_set_bar.append(&edit_reset_btn);
    edit_set_bar.append(&edit_promote_btn);
    edit_drawer.append(&edit_set_bar);
    let edit_err_lbl = Label::builder()
        .label("")
        .xalign(0.5)
        .wrap(true)
        .visible(false)
        .build();
    edit_err_lbl.add_css_class("pset-err-lbl");
    edit_drawer.append(&edit_err_lbl);
    let sg_ord = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_sc = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_del = SizeGroup::new(SizeGroupMode::Horizontal);
    let ehdr = gtk4::Box::new(Orientation::Horizontal, 5);
    ehdr.set_margin_end(12);
    let o_h = Label::builder().label("#").xalign(1.0).build();
    o_h.add_css_class("edit-hdr");
    o_h.set_size_request(20, -1);
    sg_ord.add_widget(&o_h);
    ehdr.append(&o_h);
    let s_h = Label::builder().label("SCENE").xalign(0.5).build();
    s_h.add_css_class("edit-hdr");
    s_h.set_size_request(90, -1);
    sg_sc.add_widget(&s_h);
    ehdr.append(&s_h);
    let t_h = Label::builder()
        .label("TIME")
        .xalign(0.5)
        .hexpand(true)
        .build();
    t_h.add_css_class("edit-hdr");
    ehdr.append(&t_h);
    let dsp = gtk4::Box::new(Orientation::Horizontal, 0);
    dsp.set_size_request(22, -1);
    sg_del.add_widget(&dsp);
    ehdr.append(&dsp);
    edit_drawer.append(&ehdr);
    let edit_scroll = ScrolledWindow::new();
    edit_scroll.add_css_class("edit-scroll");
    edit_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    edit_scroll.set_overlay_scrolling(true);
    edit_scroll.set_kinetic_scrolling(false);
    edit_scroll.set_propagate_natural_height(true);
    edit_scroll.set_max_content_height(460);
    edit_scroll.set_focusable(false);
    let edit_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    edit_rows_box.set_margin_end(12);
    edit_scroll.set_child(Some(&edit_rows_box));
    edit_drawer.append(&edit_scroll);
    let add_btn = Button::with_label("+");
    add_btn.add_css_class("edit-add");
    add_btn.set_focusable(false);
    add_btn.set_focus_on_click(false);
    let app_add = app.clone();
    add_btn.connect_clicked(move |_| {
        let mut ms = app_add.borrow().setup_session.markers().to_vec();
        let cur = (app_add.borrow().cur_pos * 100.0).round() / 100.0;
        ms.push(Marker {
            time: cur,
            scene: 1,
            label: "Scene 1".to_string(),
        });
        apply_markers(&app_add, ms, true);
    });
    edit_drawer.append(&add_btn);

    // Tabs drawer
    let tabs_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    tabs_drawer.add_css_class("tabs-drawer");
    tabs_drawer.set_visible(false);
    let tab_status_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    tab_status_lbl.add_css_class("tab-status");
    tab_status_lbl.set_visible(false);
    tabs_drawer.append(&tab_status_lbl);

    let tab_setup_box = gtk4::Box::new(Orientation::Vertical, 6);
    let su_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_url_setup_entry = Entry::new();
    tab_url_setup_entry.add_css_class("tab-setup-entry");
    tab_url_setup_entry.set_placeholder_text(Some("Songsterr URL (optional)"));
    tab_url_setup_entry.set_hexpand(true);
    let app_su = app.clone();
    tab_url_setup_entry.connect_activate(move |e| {
        commit_tab_url(&app_su, &e.text());
        RootExt::set_focus(&app_su.borrow().win, None::<&Widget>);
    });
    su_row.append(&tab_url_setup_entry);
    let setup_open_btn = Button::new();
    setup_open_btn.add_css_class("tab-icon-btn");
    setup_open_btn.set_focusable(false);
    setup_open_btn.set_focus_on_click(false);
    let su_oi = DrawingArea::new();
    su_oi.set_content_width(16);
    su_oi.set_content_height(16);
    let so_c = setup_open_btn.clone();
    su_oi.set_draw_func(move |_da, cr, w, h| {
        icons::draw_extlink_icon(cr, w as f64, h as f64, so_c.is_sensitive())
    });
    setup_open_btn.set_child(Some(&su_oi));
    let app_so = app.clone();
    setup_open_btn.connect_clicked(move |_| {
        let url = {
            let a = app_so.borrow();
            let s = a
                .setup_session
                .song()
                .map(|x| x.slug.as_str())
                .unwrap_or("");
            a.catalog.song_tabs_cfg(s).songsterr_url
        };
        if !url.is_empty() {
            let _ = std::process::Command::new("xdg-open").arg(url).spawn();
        }
    });
    su_row.append(&setup_open_btn);
    tab_setup_box.append(&su_row);
    let import_btn = Button::with_label("Choose .gp file");
    import_btn.add_css_class("tab-import-btn");
    import_btn.set_focusable(false);
    import_btn.set_focus_on_click(false);
    let app_imp = app.clone();
    import_btn.connect_clicked(move |_| open_tab_file_dialog(&app_imp));
    tab_setup_box.append(&import_btn);
    tabs_drawer.append(&tab_setup_box);

    let tab_loaded_box = gtk4::Box::new(Orientation::Vertical, 6);
    let tab_toolbar = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_part_btn = Button::with_label("Part ▾");
    tab_part_btn.add_css_class("tab-part-btn");
    tab_part_btn.set_focusable(false);
    tab_part_btn.set_focus_on_click(false);
    let app_ptb = app.clone();
    tab_part_btn.connect_clicked(move |_| {
        let open_now = {
            let mut a = app_ptb.borrow_mut();
            a.tab_parts_open = !a.tab_parts_open;
            if a.tab_parts_open {
                a.tabs_settings_open = false;
            }
            a.tab_parts_open
        };
        if open_now {
            close_other_toolbar_dropdowns(&app_ptb, None);
            if app_ptb.borrow().app_settings_open {
                set_app_settings_open(&app_ptb, false);
            }
        }
        refresh_tabs_widgets(&app_ptb);
    });
    tab_toolbar.append(&tab_part_btn);

    let tab_loop_btn = Button::with_label("Pick Loop");
    tab_loop_btn.add_css_class("tab-small-btn");
    tab_loop_btn.set_focusable(false);
    tab_loop_btn.set_focus_on_click(false);
    let app_tlb = app.clone();
    tab_loop_btn.connect_clicked(move |_| {
        let mut a = app_tlb.borrow_mut();
        if a.tab_loop_pick == TabLoopPick::Idle {
            a.tab_loop_pick = TabLoopPick::PickStart;
        } else {
            a.tab_loop_pick = TabLoopPick::Idle;
        }
        refresh_tab_loop_widgets(&a);
    });
    tab_toolbar.append(&tab_loop_btn);

    let tab_loop_clear_btn = Button::with_label("✕");
    tab_loop_clear_btn.add_css_class("tab-small-btn");
    tab_loop_clear_btn.set_visible(false);
    tab_loop_clear_btn.set_focusable(false);
    tab_loop_clear_btn.set_focus_on_click(false);
    let app_tlc = app.clone();
    tab_loop_clear_btn.connect_clicked(move |_| {
        deselect_active_loop(&app_tlc);
    });
    tab_toolbar.append(&tab_loop_clear_btn);

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    tab_toolbar.append(&spacer);

    let tab_follow_btn = Button::new();
    tab_follow_btn.add_css_class("tab-icon-btn");
    tab_follow_btn.set_focusable(false);
    tab_follow_btn.set_focus_on_click(false);
    let tab_follow_icon = DrawingArea::new();
    tab_follow_icon.set_content_width(16);
    tab_follow_icon.set_content_height(16);
    let app_fi = app.clone();
    tab_follow_icon.set_draw_func(move |_da, cr, w, h| {
        let det = app_fi
            .borrow()
            .tab_canvas
            .as_ref()
            .map(|tc| !tc.get_auto_follow())
            .unwrap_or(false);
        icons::draw_follow_icon(cr, w as f64, h as f64, det);
    });
    tab_follow_btn.set_child(Some(&tab_follow_icon));
    let app_fc = app.clone();
    tab_follow_btn.connect_clicked(move |_| {
        let a = app_fc.borrow();
        if let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
        }
    });
    tab_toolbar.append(&tab_follow_btn);

    let tab_open_url_btn = Button::new();
    tab_open_url_btn.add_css_class("tab-icon-btn");
    tab_open_url_btn.set_focusable(false);
    tab_open_url_btn.set_focus_on_click(false);
    let tou_i = DrawingArea::new();
    tou_i.set_content_width(16);
    tou_i.set_content_height(16);
    let tou_c = tab_open_url_btn.clone();
    tou_i.set_draw_func(move |_da, cr, w, h| {
        icons::draw_extlink_icon(cr, w as f64, h as f64, tou_c.is_sensitive())
    });
    tab_open_url_btn.set_child(Some(&tou_i));
    let app_ou = app.clone();
    tab_open_url_btn.connect_clicked(move |_| {
        let url = {
            let a = app_ou.borrow();
            let s = a
                .setup_session
                .song()
                .map(|x| x.slug.as_str())
                .unwrap_or("");
            a.catalog.song_tabs_cfg(s).songsterr_url
        };
        if !url.is_empty() {
            let _ = std::process::Command::new("xdg-open").arg(url).spawn();
        }
    });
    tab_toolbar.append(&tab_open_url_btn);

    let tab_settings_btn = Button::new();
    tab_settings_btn.add_css_class("tab-icon-btn");
    tab_settings_btn.set_focusable(false);
    tab_settings_btn.set_focus_on_click(false);
    let tab_settings_icon = DrawingArea::new();
    tab_settings_icon.set_content_width(16);
    tab_settings_icon.set_content_height(16);
    let app_si = app.clone();
    tab_settings_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_gear_icon(cr, w as f64, h as f64, app_si.borrow().tabs_settings_open);
    });
    tab_settings_btn.set_child(Some(&tab_settings_icon));
    let app_sc_b = app.clone();
    tab_settings_btn.connect_clicked(move |_| {
        let open_now = {
            let mut a = app_sc_b.borrow_mut();
            a.tabs_settings_open = !a.tabs_settings_open;
            if a.tabs_settings_open {
                a.tab_parts_open = false;
            }
            a.tabs_settings_open
        };
        if open_now {
            close_other_toolbar_dropdowns(&app_sc_b, None);
            if app_sc_b.borrow().app_settings_open {
                set_app_settings_open(&app_sc_b, false);
            }
        }
        refresh_tabs_widgets(&app_sc_b);
    });
    tab_toolbar.append(&tab_settings_btn);
    tab_loaded_box.append(&tab_toolbar);

    // Floating Part picker overlay
    let tab_parts_box = gtk4::Box::new(Orientation::Vertical, 0);
    tab_parts_box.add_css_class("tab-parts-box");
    tab_parts_box.set_halign(Align::Start);
    tab_parts_box.set_valign(Align::Start);
    tab_parts_box.set_margin_top(2);
    tab_parts_box.set_size_request(260, -1);
    tab_parts_box.set_visible(false);
    let tp_scroll = ScrolledWindow::new();
    tp_scroll.add_css_class("edit-scroll");
    tp_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tp_scroll.set_overlay_scrolling(true);
    tp_scroll.set_kinetic_scrolling(false);
    tp_scroll.set_propagate_natural_height(true);
    tp_scroll.set_max_content_height(210);
    tp_scroll.set_focusable(false);
    let tab_parts_list = gtk4::Box::new(Orientation::Vertical, 3);
    tab_parts_list.set_margin_end(6);
    tp_scroll.set_child(Some(&tab_parts_list));
    tab_parts_box.append(&tp_scroll);

    // Floating Settings overlay
    let tab_settings_box = gtk4::Box::new(Orientation::Vertical, 6);
    tab_settings_box.add_css_class("tab-settings-box");
    tab_settings_box.set_halign(Align::Fill);
    tab_settings_box.set_valign(Align::Start);
    tab_settings_box.set_margin_top(2);
    tab_settings_box.set_margin_start(4);
    tab_settings_box.set_margin_end(4);
    tab_settings_box.set_visible(false);
    let sr_a = gtk4::Box::new(Orientation::Horizontal, 4);
    let tab_url_entry = Entry::new();
    tab_url_entry.add_css_class("tab-setup-entry");
    tab_url_entry.set_placeholder_text(Some("Songsterr URL (optional)"));
    tab_url_entry.set_hexpand(true);
    let app_tu = app.clone();
    tab_url_entry.connect_activate(move |e| {
        commit_tab_url(&app_tu, &e.text());
        RootExt::set_focus(&app_tu.borrow().win, None::<&Widget>);
    });
    sr_a.append(&tab_url_entry);
    let rep_btn = Button::with_label("Replace .gp");
    rep_btn.add_css_class("tab-small-btn");
    rep_btn.set_focusable(false);
    rep_btn.set_focus_on_click(false);
    let app_rep = app.clone();
    rep_btn.connect_clicked(move |_| open_tab_file_dialog(&app_rep));
    sr_a.append(&rep_btn);
    let rm_btn = Button::with_label("×");
    rm_btn.add_css_class("edit-del");
    rm_btn.set_focusable(false);
    rm_btn.set_focus_on_click(false);
    let app_rm = app.clone();
    rm_btn.connect_clicked(move |_| {
        {
            let mut a = app_rm.borrow_mut();
            if let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) {
                match a.catalog.remove_song_tab_file(&slug) {
                    Ok(updated) => {
                        if let Some(sm) = a.setup_session.song_mut() {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        load_song_tabs_state(&mut a, true);
                    }
                    Err(e) => {
                        eprintln!("failed to remove tab file for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to remove tab: {e}"));
                    }
                }
            }
        }
        refresh_tabs_widgets(&app_rm);
    });
    sr_a.append(&rm_btn);
    tab_settings_box.append(&sr_a);

    let sr_b = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_unroll_btn = Button::with_label("Unroll");
    tab_unroll_btn.add_css_class("tab-small-btn");
    tab_unroll_btn.set_focusable(false);
    tab_unroll_btn.set_focus_on_click(false);
    let app_un = app.clone();
    tab_unroll_btn.connect_clicked(move |_| {
        {
            let mut a = app_un.borrow_mut();
            if let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) {
                let next_unroll = !a.catalog.song_tabs_cfg(&slug).unroll_repeats;
                match a.catalog.update_tabs_unroll_repeats(&slug, next_unroll) {
                    Ok(updated) => {
                        if let Some(sm) = a.setup_session.song_mut() {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        recompute_tab_slots(&mut a);
                    }
                    Err(e) => {
                        eprintln!("failed to update repeat unroll for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to save unroll setting: {e}"));
                    }
                }
            }
        }
        refresh_tabs_widgets(&app_un);
    });
    sr_b.append(&tab_unroll_btn);
    let off_lbl = Label::builder()
        .label("OFFSET")
        .xalign(1.0)
        .hexpand(true)
        .build();
    off_lbl.add_css_class("edit-hdr");
    sr_b.append(&off_lbl);
    let off_minus = Button::with_label("−");
    off_minus.add_css_class("loop-nudge");
    off_minus.set_focusable(false);
    off_minus.set_focus_on_click(false);
    let tab_offset_entry = Entry::new();
    tab_offset_entry.add_css_class("edit-time");
    tab_offset_entry.set_width_chars(7);
    EditableExt::set_alignment(&tab_offset_entry, 0.5);
    let app_oe = app.clone();
    tab_offset_entry.connect_activate(move |e| {
        commit_tab_offset(&app_oe, &e.text());
        RootExt::set_focus(&app_oe.borrow().win, None::<&Widget>);
    });
    let off_plus = Button::with_label("+");
    off_plus.add_css_class("loop-nudge");
    off_plus.set_focusable(false);
    off_plus.set_focus_on_click(false);
    let app_om = app.clone();
    attach_hold_repeat(
        &off_minus,
        Rc::new(move || nudge_tab_offset(&app_om, -TAB_NUDGE)),
        app.clone(),
        |a| a.tabs_open && a.tabs_settings_open,
    );
    let app_op = app.clone();
    attach_hold_repeat(
        &off_plus,
        Rc::new(move || nudge_tab_offset(&app_op, TAB_NUDGE)),
        app.clone(),
        |a| a.tabs_open && a.tabs_settings_open,
    );
    sr_b.append(&off_minus);
    sr_b.append(&tab_offset_entry);
    sr_b.append(&off_plus);
    tab_settings_box.append(&sr_b);

    let anc_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let anc_l = Label::builder()
        .label("SYNC ANCHORS")
        .xalign(0.0)
        .hexpand(true)
        .build();
    anc_l.add_css_class("edit-hdr");
    anc_hdr.append(&anc_l);
    let anc_add = Button::with_label("+");
    anc_add.add_css_class("loop-nudge");
    anc_add.set_focusable(false);
    anc_add.set_focus_on_click(false);
    let app_aa = app.clone();
    anc_add.connect_clicked(move |_| {
        {
            let mut a = app_aa.borrow_mut();
            let slot_opt = a.tab_canvas.as_ref().and_then(|tc| tc.get_active_slot());
            if let (Some(slug), Some(sl)) =
                (a.setup_session.song().map(|s| s.slug.clone()), slot_opt)
            {
                let cur_t = (a.cur_pos * 100.0).round() / 100.0;
                match a.catalog.upsert_sync_anchor(
                    &slug,
                    SyncAnchor {
                        bar: sl.bar_number,
                        pass: sl.pass_num,
                        time: cur_t,
                    },
                ) {
                    Ok(updated) => {
                        if let Some(sm) = a.setup_session.song_mut() {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        recompute_tab_slots(&mut a);
                    }
                    Err(e) => {
                        eprintln!("failed to save Sync Anchor for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to save Sync Anchor: {e}"));
                    }
                }
            }
        }
        refresh_tabs_widgets(&app_aa);
    });
    anc_hdr.append(&anc_add);
    tab_settings_box.append(&anc_hdr);
    let tab_anchors_box = gtk4::Box::new(Orientation::Vertical, 4);
    tab_settings_box.append(&tab_anchors_box);

    let tab_frame = gtk4::Box::new(Orientation::Vertical, 0);
    tab_frame.add_css_class("tab-frame");
    tab_frame.set_vexpand(true);
    let tabs_scroll = ScrolledWindow::new();
    tabs_scroll.add_css_class("edit-scroll");
    tabs_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tabs_scroll.set_overlay_scrolling(true);
    tabs_scroll.set_kinetic_scrolling(false);
    tabs_scroll.set_propagate_natural_height(false);
    tabs_scroll.set_min_content_height(0);
    tabs_scroll.set_max_content_height(-1);
    tabs_scroll.set_vexpand(true);
    tabs_scroll.set_focusable(false);

    let app_ts = app.clone();
    let app_tf = app.clone();
    let tab_canvas = TabCanvas::new(
        move |target| {
            {
                let a = app_ts.borrow();
                RootExt::set_focus(&a.win, None::<&Widget>);
            }
            seek_to(&app_ts, target, false);
        },
        move |_f| {
            if let Ok(a) = app_tf.try_borrow() {
                refresh_tab_follow_btn(&a);
            } else {
                let app_c = app_tf.clone();
                glib::idle_add_local_once(move || {
                    if let Ok(a) = app_c.try_borrow() {
                        refresh_tab_follow_btn(&a);
                    }
                });
            }
        },
    );
    let app_bp = app.clone();
    tab_canvas.set_beat_pick_handler(move |pick| {
        handle_tab_beat_pick(&app_bp, pick);
    });
    tab_canvas.attach_scroll_window(&tabs_scroll);
    tabs_scroll.set_child(Some(&tab_canvas.widget()));
    tab_frame.append(&tabs_scroll);

    let tab_overlay = Overlay::new();
    tab_overlay.set_vexpand(true);
    tab_overlay.set_child(Some(&tab_frame));
    tab_overlay.add_overlay(&tab_parts_box);
    tab_overlay.set_measure_overlay(&tab_parts_box, false);
    tab_overlay.add_overlay(&tab_settings_box);
    tab_overlay.set_measure_overlay(&tab_settings_box, false);
    tab_loaded_box.append(&tab_overlay);
    tabs_drawer.append(&tab_loaded_box);
    panel.append(&tabs_drawer);

    // Floating Looper dropdown (anchored below loop_btn via card_overlay)
    let loop_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    loop_drawer.add_css_class("loop-drawer");
    loop_drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Looper, &loop_btn, &loop_drawer);

    let lh_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let l_hdr = Label::builder()
        .label("LOOPER")
        .xalign(0.0)
        .hexpand(true)
        .build();
    l_hdr.add_css_class("loop-hdr");
    lh_row.append(&l_hdr);

    let loop_power_btn = Button::new();
    loop_power_btn.add_css_class("loop-power-btn");
    loop_power_btn.set_focusable(false);
    loop_power_btn.set_focus_on_click(false);
    let loop_power_icon = DrawingArea::new();
    loop_power_icon.set_content_width(16);
    loop_power_icon.set_content_height(16);
    loop_power_icon.set_halign(Align::Center);
    loop_power_icon.set_valign(Align::Center);
    let app_lpi = app.clone();
    loop_power_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_power_icon(cr, w as f64, h as f64, app_lpi.borrow().loop_enabled);
    });
    loop_power_btn.set_child(Some(&loop_power_icon));
    let app_lpc = app.clone();
    loop_power_btn.connect_clicked(move |_| {
        let next = !app_lpc.borrow().loop_enabled;
        set_looper_enabled(&app_lpc, next);
    });
    lh_row.append(&loop_power_btn);
    loop_drawer.append(&lh_row);

    let loop_ci_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let loop_count_in_btn = Button::with_label("Count-In");
    loop_count_in_btn.add_css_class("loop-toggle-btn");
    loop_count_in_btn.set_hexpand(true);
    loop_count_in_btn.set_focusable(false);
    loop_count_in_btn.set_focus_on_click(false);
    let app_lci = app.clone();
    loop_count_in_btn.connect_clicked(move |_| {
        toggle_loop_count_in(&app_lci);
    });
    let loop_silent_count_in_btn = Button::with_label("Silent Count-In");
    loop_silent_count_in_btn.add_css_class("loop-toggle-btn");
    loop_silent_count_in_btn.set_hexpand(true);
    loop_silent_count_in_btn.set_focusable(false);
    loop_silent_count_in_btn.set_focus_on_click(false);
    let app_lsci = app.clone();
    loop_silent_count_in_btn.connect_clicked(move |_| {
        toggle_loop_silent_count_in(&app_lsci);
    });
    loop_ci_row.append(&loop_count_in_btn);
    loop_ci_row.append(&loop_silent_count_in_btn);
    loop_drawer.append(&loop_ci_row);

    let loop_speed_row = gtk4::Box::new(Orientation::Horizontal, 4);
    loop_speed_row.add_css_class("loop-speed-row");
    loop_speed_row.set_valign(Align::Center);
    let sp_minus = Button::with_label("−");
    sp_minus.add_css_class("loop-nudge");
    sp_minus.set_focusable(false);
    sp_minus.set_focus_on_click(false);
    let app_spm = app.clone();
    sp_minus.connect_clicked(move |_| {
        let next = app_spm.borrow().loop_speed - LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed_with_source(&app_spm, next, SpeedChangeSource::StepButton);
    });
    let loop_speed_scale = Scale::with_range(
        Orientation::Horizontal,
        crate::mpv::MIN_SPEED * 100.0,
        crate::mpv::MAX_SPEED * 100.0,
        LOOP_SPEED_STEP_PCT,
    );
    loop_speed_scale.add_css_class("vol-scale");
    loop_speed_scale.set_hexpand(true);
    loop_speed_scale.set_valign(Align::Center);
    loop_speed_scale.set_draw_value(false);
    loop_speed_scale.set_focusable(false);
    loop_speed_scale.set_value(app.borrow().loop_speed * 100.0);
    let app_sps = app.clone();
    loop_speed_scale.connect_value_changed(move |sc| {
        let pct = (sc.value() / LOOP_SPEED_STEP_PCT).round() * LOOP_SPEED_STEP_PCT;
        let Ok(mut a) = app_sps.try_borrow_mut() else {
            return;
        };
        if a.syncing_loop_speed.get() {
            return;
        }
        let snapped =
            crate::playback_coordinator::clamp_speed_for_mode(pct / 100.0, a.licks.in_lick_mode());
        let (plan, _) = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::SetLoopSpeed {
                speed: snapped,
                source: SpeedChangeSource::Slider,
            },
        );
        if plan.speed_locked {
            refresh_loop_speed_widgets(&a);
        }
    });
    let sp_plus = Button::with_label("+");
    sp_plus.add_css_class("loop-nudge");
    sp_plus.set_focusable(false);
    sp_plus.set_focus_on_click(false);
    let app_spp = app.clone();
    sp_plus.connect_clicked(move |_| {
        let next = app_spp.borrow().loop_speed + LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed_with_source(&app_spp, next, SpeedChangeSource::StepButton);
    });
    let loop_speed_reset_btn = Button::with_label("100%");
    loop_speed_reset_btn.add_css_class("loop-speed-val");
    loop_speed_reset_btn.set_focusable(false);
    loop_speed_reset_btn.set_focus_on_click(false);
    let app_spr = app.clone();
    loop_speed_reset_btn.connect_clicked(move |_| {
        set_loop_speed_with_source(
            &app_spr,
            crate::mpv::DEFAULT_SPEED,
            SpeedChangeSource::Reset,
        );
    });
    loop_speed_row.append(&sp_minus);
    loop_speed_row.append(&loop_speed_scale);
    loop_speed_row.append(&sp_plus);
    loop_speed_row.append(&loop_speed_reset_btn);
    loop_drawer.append(&loop_speed_row);

    let ab_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    let col_a = gtk4::Box::new(Orientation::Vertical, 2);
    col_a.set_hexpand(true);
    let la_lbl = Label::builder().label("START").xalign(0.5).build();
    la_lbl.add_css_class("loop-ab-lbl");
    col_a.append(&la_lbl);
    let ra_box = gtk4::Box::new(Orientation::Horizontal, 3);
    let am = Button::with_label("−");
    am.add_css_class("loop-nudge");
    am.set_focusable(false);
    am.set_focus_on_click(false);
    let loop_start_lbl = Label::builder()
        .label("0:00.00")
        .xalign(0.5)
        .hexpand(true)
        .build();
    loop_start_lbl.add_css_class("loop-time-val");
    let ap = Button::with_label("+");
    ap.add_css_class("loop-nudge");
    ap.set_focusable(false);
    ap.set_focus_on_click(false);
    ra_box.append(&am);
    ra_box.append(&loop_start_lbl);
    ra_box.append(&ap);
    col_a.append(&ra_box);

    let dash = Label::builder().label("–").valign(Align::End).build();
    dash.add_css_class("loop-dash");
    dash.set_margin_bottom(4);

    let col_b = gtk4::Box::new(Orientation::Vertical, 2);
    col_b.set_hexpand(true);
    let lb_lbl = Label::builder().label("END").xalign(0.5).build();
    lb_lbl.add_css_class("loop-ab-lbl");
    col_b.append(&lb_lbl);
    let rb_box = gtk4::Box::new(Orientation::Horizontal, 3);
    let bm = Button::with_label("−");
    bm.add_css_class("loop-nudge");
    bm.set_focusable(false);
    bm.set_focus_on_click(false);
    let loop_end_lbl = Label::builder()
        .label("0:00.00")
        .xalign(0.5)
        .hexpand(true)
        .build();
    loop_end_lbl.add_css_class("loop-time-val");
    let bp = Button::with_label("+");
    bp.add_css_class("loop-nudge");
    bp.set_focusable(false);
    bp.set_focus_on_click(false);
    rb_box.append(&bm);
    rb_box.append(&loop_end_lbl);
    rb_box.append(&bp);
    col_b.append(&rb_box);

    ab_bar.append(&col_a);
    ab_bar.append(&dash);
    ab_bar.append(&col_b);
    loop_drawer.append(&ab_bar);

    for (btn, is_start, delta_beats) in [
        (&am, true, -1isize),
        (&ap, true, 1isize),
        (&bm, false, -1isize),
        (&bp, false, 1isize),
    ] {
        let app_n = app.clone();
        attach_hold_repeat(
            btn,
            Rc::new(move || {
                nudge_selected_loop(&app_n, is_start, delta_beats);
            }),
            app.clone(),
            |a| {
                a.dropdowns.is_open(ToolbarDropdown::Looper)
                    && (a.selected_loop_id.is_some()
                        || (a.licks.in_lick_mode() && a.licks.ephemeral_loop.is_some()))
            },
        );
    }

    // Lick Mode ephemeral session-only A-B loop controls (shown instead of Song Loops in Lick Mode)
    let looper_lick_ab_row = gtk4::Box::new(Orientation::Horizontal, 4);
    looper_lick_ab_row.set_homogeneous(true);
    looper_lick_ab_row.set_visible(false);
    let looper_set_a_btn = Button::with_label("Set A");
    looper_set_a_btn.add_css_class("lick-chip");
    looper_set_a_btn.set_focusable(false);
    looper_set_a_btn.set_focus_on_click(false);
    let app_lsa = app.clone();
    looper_set_a_btn.connect_clicked(move |_| lick_set_loop_a(&app_lsa));

    let looper_set_b_btn = Button::with_label("Set B");
    looper_set_b_btn.add_css_class("lick-chip");
    looper_set_b_btn.set_focusable(false);
    looper_set_b_btn.set_focus_on_click(false);
    let app_lsb = app.clone();
    looper_set_b_btn.connect_clicked(move |_| lick_set_loop_b(&app_lsb));

    let looper_clear_ab_btn = Button::with_label("Clear");
    looper_clear_ab_btn.add_css_class("lick-chip");
    looper_clear_ab_btn.set_focusable(false);
    looper_clear_ab_btn.set_focus_on_click(false);
    let app_lca = app.clone();
    looper_clear_ab_btn.connect_clicked(move |_| lick_clear_loop(&app_lca));

    looper_lick_ab_row.append(&looper_set_a_btn);
    looper_lick_ab_row.append(&looper_set_b_btn);
    looper_lick_ab_row.append(&looper_clear_ab_btn);
    loop_drawer.append(&looper_lick_ab_row);

    let looper_lick_hint_lbl = Label::builder()
        .label("Full-Lick repeat (session-only A–B)")
        .xalign(0.5)
        .wrap(true)
        .build();
    looper_lick_hint_lbl.add_css_class("edit-empty");
    looper_lick_hint_lbl.set_visible(false);
    loop_drawer.append(&looper_lick_hint_lbl);

    let loop_scroll = ScrolledWindow::new();
    loop_scroll.add_css_class("edit-scroll");
    loop_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    loop_scroll.set_overlay_scrolling(true);
    loop_scroll.set_kinetic_scrolling(false);
    loop_scroll.set_propagate_natural_height(true);
    if let Some((_, max_h)) = ToolbarDropdown::Looper.spec().scroll_bounds {
        loop_scroll.set_max_content_height(max_h);
    }
    loop_scroll.set_focusable(false);
    let loop_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    loop_rows_box.set_margin_end(8);
    loop_scroll.set_child(Some(&loop_rows_box));
    loop_drawer.append(&loop_scroll);

    let loop_add_btn = Button::with_label("+");
    loop_add_btn.add_css_class("edit-add");
    loop_add_btn.set_focusable(false);
    loop_add_btn.set_focus_on_click(false);
    let app_la = app.clone();
    loop_add_btn.connect_clicked(move |_| {
        add_loop_at_playhead(&app_la);
    });
    loop_drawer.append(&loop_add_btn);

    let loop_scene_box = gtk4::Box::new(Orientation::Vertical, 3);
    loop_scene_box.set_visible(false);
    let ls_hdr = Label::builder().label("ADD FROM SCENE").xalign(0.0).build();
    ls_hdr.add_css_class("loop-scene-hdr");
    loop_scene_box.append(&ls_hdr);
    let ls_scroll = ScrolledWindow::new();
    ls_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
    ls_scroll.set_overlay_scrolling(true);
    ls_scroll.set_kinetic_scrolling(false);
    ls_scroll.set_focusable(false);
    let loop_scene_row = gtk4::Box::new(Orientation::Horizontal, 4);
    ls_scroll.set_child(Some(&loop_scene_row));
    loop_scene_box.append(&ls_scroll);
    loop_drawer.append(&loop_scene_box);

    // Record drawer (merged BIAS Loop Recorder — owns bottom area when open)
    let rec_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    rec_drawer.add_css_class("rec-drawer");
    rec_drawer.set_vexpand(true);
    rec_drawer.set_visible(false);

    // Band 1: Scrollable slot pills (S1-S16, drag-to-group/ungroup) + window Start/End + compact Tabs toggle
    let rec_top_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    let rec_pills_scroll = ScrolledWindow::new();
    rec_pills_scroll.add_css_class("rec-pills-scroll");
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
    rec_top_bar.append(&rec_pills_scroll);

    // Compact ungroup drop zone shown while dragging a grouped pill (reachable even when 16 pills overflow)
    let rec_slot_drop_zone = gtk4::Box::new(Orientation::Horizontal, 0);
    rec_slot_drop_zone.add_css_class("rec-slot-drop-zone");
    rec_slot_drop_zone.set_valign(Align::Center);
    rec_slot_drop_zone.set_tooltip_text(Some("Drop grouped loop here to ungroup"));
    rec_slot_drop_zone.set_visible(false);
    let dz_lbl = Label::new(Some("Ungroup"));
    dz_lbl.set_valign(Align::Center);
    rec_slot_drop_zone.append(&dz_lbl);
    {
        let dz_dt = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let dz_enter = rec_slot_drop_zone.clone();
        dz_dt.connect_enter(move |_, _, _| {
            dz_enter.add_css_class("rec-drop-hover");
            gdk::DragAction::MOVE
        });
        let dz_leave = rec_slot_drop_zone.clone();
        dz_dt.connect_leave(move |_| {
            dz_leave.remove_css_class("rec-drop-hover");
        });
        let app_dz = app.clone();
        let dz_drop = rec_slot_drop_zone.clone();
        dz_dt.connect_drop(move |_, value, _, _| {
            dz_drop.remove_css_class("rec-drop-hover");
            dz_drop.remove_css_class("rec-drop-active");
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
    rec_top_bar.append(&rec_slot_drop_zone);

    let rs_lbl = Label::new(Some("START"));
    rs_lbl.add_css_class("loop-ab-lbl");
    let rs_m = Button::with_label("−");
    rs_m.add_css_class("loop-nudge");
    rs_m.set_focusable(false);
    rs_m.set_focus_on_click(false);
    let rec_start_entry = Entry::new();
    rec_start_entry.add_css_class("edit-time");
    rec_start_entry.set_width_chars(8);
    rec_start_entry.set_max_width_chars(8);
    rec_start_entry.set_size_request(76, -1);
    EditableExt::set_alignment(&rec_start_entry, 0.5);
    let rs_p = Button::with_label("+");
    rs_p.add_css_class("loop-nudge");
    rs_p.set_focusable(false);
    rs_p.set_focus_on_click(false);

    let re_lbl = Label::new(Some("END"));
    re_lbl.add_css_class("loop-ab-lbl");
    re_lbl.set_margin_start(4);
    let re_m = Button::with_label("−");
    re_m.add_css_class("loop-nudge");
    re_m.set_focusable(false);
    re_m.set_focus_on_click(false);
    let rec_end_entry = Entry::new();
    rec_end_entry.add_css_class("edit-time");
    rec_end_entry.set_width_chars(8);
    rec_end_entry.set_max_width_chars(8);
    rec_end_entry.set_size_request(76, -1);
    EditableExt::set_alignment(&rec_end_entry, 0.5);
    let re_p = Button::with_label("+");
    re_p.add_css_class("loop-nudge");
    re_p.set_focusable(false);
    re_p.set_focus_on_click(false);

    for (btn, is_start, delta) in [
        (&rs_m, true, -LOOP_NUDGE),
        (&rs_p, true, LOOP_NUDGE),
        (&re_m, false, -LOOP_NUDGE),
        (&re_p, false, LOOP_NUDGE),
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
            |a| a.rec_open && !a.rec_engine.is_running(),
        );
    }

    let app_rse = app.clone();
    rec_start_entry.connect_activate(move |e| {
        if app_rse.borrow().syncing_rec_controls {
            return;
        }
        let max_d = app_rse
            .borrow()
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

    let rec_tabs_toggle_btn = Button::with_label("Tabs ▾");
    rec_tabs_toggle_btn.add_css_class("tab-small-btn");
    rec_tabs_toggle_btn.set_margin_start(4);
    rec_tabs_toggle_btn.set_focusable(false);
    rec_tabs_toggle_btn.set_focus_on_click(false);
    let app_rtt = app.clone();
    rec_tabs_toggle_btn.connect_clicked(move |_| {
        {
            let mut a = app_rtt.borrow_mut();
            a.rec_tabs_visible = !a.rec_tabs_visible;
            if !a.rec_tabs_visible {
                a.rec_tab_parts_open = false;
            }
        }
        refresh_rec_tabs(&app_rtt);
    });

    for w in [
        rs_lbl.upcast_ref::<Widget>(),
        rs_m.upcast_ref(),
        rec_start_entry.upcast_ref(),
        rs_p.upcast_ref(),
        re_lbl.upcast_ref(),
        re_m.upcast_ref(),
        rec_end_entry.upcast_ref(),
        re_p.upcast_ref(),
        rec_tabs_toggle_btn.upcast_ref(),
    ] {
        rec_top_bar.append(w);
    }
    rec_drawer.append(&rec_top_bar);

    // Band 2: Compact collapsible slot-sliced Tabs strip
    let rec_tabs_box = gtk4::Box::new(Orientation::Vertical, 4);
    rec_tabs_box.set_visible(false);
    let rec_tabs_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let rt_lbl = Label::builder()
        .label("RECORDING TABS")
        .xalign(0.0)
        .hexpand(true)
        .build();
    rt_lbl.add_css_class("edit-hdr");
    let rec_tab_part_btn = Button::with_label("Part ▾");
    rec_tab_part_btn.add_css_class("tab-part-btn");
    rec_tab_part_btn.set_focusable(false);
    rec_tab_part_btn.set_focus_on_click(false);
    let app_rtpb = app.clone();
    rec_tab_part_btn.connect_clicked(move |_| {
        {
            let mut a = app_rtpb.borrow_mut();
            a.rec_tab_parts_open = !a.rec_tab_parts_open;
        }
        refresh_rec_tabs(&app_rtpb);
    });
    rec_tabs_hdr.append(&rt_lbl);
    rec_tabs_hdr.append(&rec_tab_part_btn);
    rec_tabs_box.append(&rec_tabs_hdr);

    let rec_tabs_overlay = Overlay::new();
    let rec_tabs_frame = gtk4::Box::new(Orientation::Vertical, 0);
    rec_tabs_frame.add_css_class("rec-tabs-frame");
    let rec_tabs_scroll = ScrolledWindow::new();
    rec_tabs_scroll.add_css_class("edit-scroll");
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

    let rec_tab_parts_box = gtk4::Box::new(Orientation::Vertical, 3);
    rec_tab_parts_box.add_css_class("tab-parts-box");
    rec_tab_parts_box.set_halign(Align::End);
    rec_tab_parts_box.set_valign(Align::Start);
    rec_tab_parts_box.set_margin_top(2);
    rec_tab_parts_box.set_margin_end(2);
    rec_tab_parts_box.set_visible(false);
    let rec_tab_parts_list = gtk4::Box::new(Orientation::Vertical, 3);
    rec_tab_parts_box.append(&rec_tab_parts_list);
    rec_tabs_overlay.add_overlay(&rec_tab_parts_box);
    rec_tabs_overlay.set_measure_overlay(&rec_tab_parts_box, false);
    rec_tabs_box.append(&rec_tabs_overlay);
    rec_drawer.append(&rec_tabs_box);

    // Band 3: Waveform + transport + Count-In / Metronome / BPM / DI meter
    let app_wfp = app.clone();
    let app_wfc = app.clone();
    let rec_waveform = WaveformWidget::new(
        96,
        move |orig_entry| {
            let a = app_wfp.borrow();
            if let Some(ref rst) = a.rec_reset_btn {
                let preview_s = (orig_entry * 1000.0).round() / 1000.0;
                rst.set_label(&format!("Start {:.2}s ↺", preview_s));
            }
        },
        move |orig_entry| {
            let (raw_opt, failed) = {
                let mut a = app_wfc.borrow_mut();
                let Some(session) = a.rec_session.clone() else {
                    return;
                };
                let idx = a.rec_slot_idx;
                let Some(lp) = session.loop_at(idx) else {
                    return;
                };
                let cur_mode = a.cur_mode.clone();
                let prev_start = lp.recording_start_s;
                let failed = if let Err(e) = session.set_recording_start(&lp.key, orig_entry) {
                    report_rec_error(&mut a, "failed to save recording start", &e);
                    true
                } else {
                    false
                };
                let committed = !failed
                    || session
                        .loop_at(idx)
                        .map(|after| (after.recording_start_s - prev_start).abs() > f64::EPSILON)
                        .unwrap_or(false);
                let raw = if committed {
                    a.rec_raw_backing_cache
                        .get(&(lp.key, cur_mode))
                        .map(|(r, _)| r.clone())
                } else {
                    None
                };
                (raw, failed)
            };
            if failed {
                sync_rec_slot_entries(&app_wfc);
            }
            if let Some(raw) = raw_opt {
                rebuild_rec_layout_from_raw(&app_wfc, raw, None);
            }
        },
    );
    rec_drawer.append(&rec_waveform.widget());

    let rec_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let rec_record_btn = Button::with_label("● Record Loop");
    rec_record_btn.add_css_class("rec-rec-btn");
    rec_record_btn.set_focusable(false);
    rec_record_btn.set_focus_on_click(false);
    let app_rrb = app.clone();
    rec_record_btn.connect_clicked(move |_| toggle_rec_record(&app_rrb));
    rec_ctrl_row.append(&rec_record_btn);

    let rec_backing_btn = Button::with_label("▶ Backing");
    rec_backing_btn.add_css_class("rec-play-btn");
    rec_backing_btn.set_focusable(false);
    rec_backing_btn.set_focus_on_click(false);
    let app_rbb = app.clone();
    rec_backing_btn.connect_clicked(move |_| toggle_rec_backing(&app_rbb));
    rec_ctrl_row.append(&rec_backing_btn);

    let rec_countin_chk = CheckButton::with_label("Count-In (4)");
    rec_countin_chk.add_css_class("rec-toggle-chk");
    rec_countin_chk.set_active(true);
    rec_countin_chk.set_focusable(false);
    let app_rci = app.clone();
    rec_countin_chk.connect_toggled(move |chk| {
        let on = chk.is_active();
        let a = app_rci.borrow();
        a.rec_live.count_in_enabled.store(on, Ordering::Relaxed);
        if let Some(ref wf) = a.rec_waveform {
            wf.set_flags(
                a.rec_live.riff_click_enabled.load(Ordering::Relaxed),
                on,
                a.rec_engine.is_running(),
            );
        }
    });
    rec_ctrl_row.append(&rec_countin_chk);

    let bpm_lbl = Label::new(Some("BPM"));
    bpm_lbl.add_css_class("loop-ab-lbl");
    bpm_lbl.set_margin_start(4);
    let bpm_adj = Adjustment::new(110.0, 50.0, 220.0, 1.0, 5.0, 0.0);
    let rec_bpm_spin = SpinButton::new(Some(&bpm_adj), 1.0, 0);
    rec_bpm_spin.add_css_class("rec-bpm-spin");
    rec_bpm_spin.set_focusable(false);
    let app_rbs = app.clone();
    rec_bpm_spin.connect_value_changed(move |sp| {
        let (syncing, failed, raw_opt) = {
            let mut a = app_rbs.borrow_mut();
            if a.syncing_rec_controls || a.rec_engine.is_running() {
                (true, false, None)
            } else {
                let Some(session) = a.rec_session.clone() else {
                    return;
                };
                let idx = a.rec_slot_idx;
                let Some(lp) = session.loop_at(idx) else {
                    return;
                };
                let bpm = sp.value().clamp(50.0, 220.0);
                let cur_mode = a.cur_mode.clone();
                let prev_bpm = lp.bpm;
                match session.set_bpm(&lp.key, bpm) {
                    Ok(_) => {
                        let raw = a
                            .rec_raw_backing_cache
                            .get(&(lp.key, cur_mode))
                            .map(|(r, _)| r.clone());
                        (false, false, raw)
                    }
                    Err(e) => {
                        report_rec_error(&mut a, "failed to save recording loop BPM", &e);
                        let committed = session
                            .loop_at(idx)
                            .map(|after| (after.bpm - prev_bpm).abs() > f64::EPSILON)
                            .unwrap_or(false);
                        let raw = if committed {
                            a.rec_raw_backing_cache
                                .get(&(lp.key, cur_mode))
                                .map(|(r, _)| r.clone())
                        } else {
                            None
                        };
                        (false, !committed, raw)
                    }
                }
            }
        };
        if !syncing {
            if failed {
                sync_rec_slot_entries(&app_rbs);
            }
            if let Some(raw) = raw_opt {
                rebuild_rec_layout_from_raw(&app_rbs, raw, None);
            }
        }
    });
    rec_ctrl_row.append(&bpm_lbl);
    rec_ctrl_row.append(&rec_bpm_spin);

    let rec_reset_btn = Button::with_label("Start 0.00s ↺");
    rec_reset_btn.add_css_class("tab-small-btn");
    rec_reset_btn.set_focusable(false);
    rec_reset_btn.set_focus_on_click(false);
    let app_rrst = app.clone();
    rec_reset_btn.connect_clicked(move |_| {
        let raw_opt = {
            let mut a = app_rrst.borrow_mut();
            if a.rec_engine.is_running() {
                return;
            }
            let Some(session) = a.rec_session.clone() else {
                return;
            };
            let idx = a.rec_slot_idx;
            let Some(lp) = session.loop_at(idx) else {
                return;
            };
            let cur_mode = a.cur_mode.clone();
            let prev_bpm = lp.bpm;
            let prev_start = lp.recording_start_s;
            let committed = match session.reset_defaults(&lp.key) {
                Ok(_) => true,
                Err(e) => {
                    report_rec_error(&mut a, "failed to reset recording loop defaults", &e);
                    session
                        .loop_at(idx)
                        .map(|after| {
                            (after.bpm - prev_bpm).abs() > f64::EPSILON
                                || (after.recording_start_s - prev_start).abs() > f64::EPSILON
                        })
                        .unwrap_or(false)
                }
            };
            if committed {
                a.rec_raw_backing_cache
                    .get(&(lp.key, cur_mode))
                    .map(|(r, _)| r.clone())
            } else {
                None
            }
        };
        sync_rec_slot_entries(&app_rrst);
        if let Some(raw) = raw_opt {
            rebuild_rec_layout_from_raw(&app_rrst, raw, None);
        }
    });
    rec_ctrl_row.append(&rec_reset_btn);
    rec_drawer.append(&rec_ctrl_row);

    let rec_status_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let rec_status_lbl = Label::builder()
        .label("Ready")
        .xalign(0.0)
        .hexpand(true)
        .build();
    rec_status_lbl.add_css_class("rec-status-lbl");
    let rec_meter = ProgressBar::new();
    rec_meter.add_css_class("rec-meter");
    rec_meter.set_size_request(140, -1);
    rec_meter.set_valign(Align::Center);
    rec_meter.set_fraction(0.0);
    let di_lbl = Label::new(Some("DI"));
    di_lbl.add_css_class("loop-ab-lbl");
    rec_status_row.append(&rec_status_lbl);
    rec_status_row.append(&di_lbl);
    rec_status_row.append(&rec_meter);
    rec_drawer.append(&rec_status_row);

    // Band 4: Takes list (fills remaining bottom area)
    let takes_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let tk_lbl = Label::builder()
        .label("TAKES")
        .xalign(0.0)
        .hexpand(true)
        .build();
    tk_lbl.add_css_class("edit-hdr");
    let rec_mix_prev_chk = CheckButton::with_label("Mix backing in preview");
    rec_mix_prev_chk.add_css_class("rec-toggle-chk");
    rec_mix_prev_chk.set_active(true);
    rec_mix_prev_chk.set_focusable(false);
    let app_rmp = app.clone();
    rec_mix_prev_chk.connect_toggled(move |chk| {
        app_rmp.borrow_mut().rec_mix_backing_preview = chk.is_active();
    });
    takes_hdr.append(&tk_lbl);
    takes_hdr.append(&rec_mix_prev_chk);
    rec_drawer.append(&takes_hdr);

    let rec_takes_scroll = ScrolledWindow::new();
    rec_takes_scroll.add_css_class("edit-scroll");
    rec_takes_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    rec_takes_scroll.set_overlay_scrolling(true);
    rec_takes_scroll.set_kinetic_scrolling(false);
    rec_takes_scroll.set_vexpand(true);
    let rec_takes_box = gtk4::Box::new(Orientation::Vertical, 4);
    rec_takes_box.set_margin_end(10);
    rec_takes_scroll.set_child(Some(&rec_takes_box));
    rec_drawer.append(&rec_takes_scroll);

    panel.append(&rec_drawer);

    // Player Overlay (timeline hover pill + floating Volume drawer)
    let player_overlay = Overlay::new();
    player_overlay.set_child(Some(&panel));
    let tl_hover_lbl = Label::builder().label("").build();
    tl_hover_lbl.add_css_class("tl-hover-pill");
    tl_hover_lbl.set_halign(Align::Start);
    tl_hover_lbl.set_valign(Align::Start);
    tl_hover_lbl.set_can_target(false);
    tl_hover_lbl.set_visible(false);
    player_overlay.add_overlay(&tl_hover_lbl);
    player_overlay.set_measure_overlay(&tl_hover_lbl, false);

    {
        let mut a = app.borrow_mut();
        a.play_btn = Some(play_btn);
        a.play_icon = Some(play_icon);
        a.mode_btns = mode_btns;
        a.mode_icons = mode_icons;
        a.timeline = Some(timeline);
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
        a.transpose_btn = Some(transpose_btn);
        a.transpose_icon = Some(transpose_icon);
        a.transpose_drawer = Some(transpose_drawer);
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
        a.auto_btn = Some(auto_btn);
        a.auto_icon = Some(auto_icon);
        a.bias_btn = Some(bias_btn);
        a.bias_icon = Some(bias_icon);
        a.bias_drawer = Some(bias_drawer);
        a.bias_power_btn = Some(bias_power_btn);
        a.bias_power_icon = Some(bias_power_icon);
        a.bias_win_btn = Some(bias_win_btn);
        a.bias_win_icon = Some(bias_win_icon);
        a.scene_semaphore_box = Some(scene_semaphore_box);
        refresh_bias_btn(&a);
        a.edit_btn = Some(edit_btn);
        a.edit_icon = Some(edit_icon);
        a.edit_drawer = Some(edit_drawer);
        a.edit_scroll = Some(edit_scroll);
        a.edit_rows_box = Some(edit_rows_box);
        a.edit_sgs = Some((sg_ord, sg_sc, sg_del));
        a.edit_set_bar = Some(edit_set_bar);
        a.edit_reset_btn = Some(edit_reset_btn);
        a.edit_promote_btn = Some(edit_promote_btn);
        a.edit_err_lbl = Some(edit_err_lbl);
        a.loop_btn = Some(loop_btn);
        a.loop_icon = Some(loop_icon);
        a.practice_rec_btn = Some(practice_rec_btn);
        a.practice_btn = Some(practice_btn);
        a.practice_drawer = Some(practice_drawer);
        refresh_practice_ui(&a);
        a.loop_drawer = Some(loop_drawer);
        a.loop_scroll = Some(loop_scroll);
        a.loop_rows_box = Some(loop_rows_box);
        a.loop_power_btn = Some(loop_power_btn);
        a.loop_power_icon = Some(loop_power_icon);
        a.loop_ci_row = Some(loop_ci_row);
        a.loop_count_in_btn = Some(loop_count_in_btn);
        a.loop_silent_count_in_btn = Some(loop_silent_count_in_btn);
        a.loop_speed_row = Some(loop_speed_row);
        a.loop_speed_scale = Some(loop_speed_scale);
        a.loop_speed_reset_btn = Some(loop_speed_reset_btn);
        refresh_loop_count_in_btns(&a);
        refresh_loop_speed_widgets(&a);
        a.loop_start_lbl = Some(loop_start_lbl);
        a.loop_end_lbl = Some(loop_end_lbl);
        a.loop_start_minus_btn = Some(am);
        a.loop_start_plus_btn = Some(ap);
        a.loop_end_minus_btn = Some(bm);
        a.loop_end_plus_btn = Some(bp);
        a.loop_add_btn = Some(loop_add_btn);
        a.loop_scene_box = Some(loop_scene_box);
        a.loop_scene_row = Some(loop_scene_row);
        a.licks.looper_ab_row = Some(looper_lick_ab_row);
        a.licks.looper_set_a_btn = Some(looper_set_a_btn);
        a.licks.looper_set_b_btn = Some(looper_set_b_btn);
        a.licks.looper_clear_ab_btn = Some(looper_clear_ab_btn);
        a.licks.looper_hint_lbl = Some(looper_lick_hint_lbl);
        a.tabs_btn = Some(tabs_btn);
        a.tabs_icon = Some(tabs_icon);
        a.tabs_drawer = Some(tabs_drawer);
        a.tabs_scroll = Some(tabs_scroll);
        a.tab_canvas = Some(tab_canvas);
        a.tab_part_btn = Some(tab_part_btn);
        a.tab_parts_box = Some(tab_parts_box);
        a.tab_parts_list = Some(tab_parts_list);
        a.tab_follow_btn = Some(tab_follow_btn);
        a.tab_follow_icon = Some(tab_follow_icon);
        a.tab_open_url_btn = Some(tab_open_url_btn);
        a.tab_setup_open_btn = Some(setup_open_btn);
        a.tab_url_entry = Some(tab_url_entry);
        a.tab_url_setup_entry = Some(tab_url_setup_entry);
        a.tab_settings_btn = Some(tab_settings_btn);
        a.tab_settings_icon = Some(tab_settings_icon);
        a.tab_settings_box = Some(tab_settings_box);
        a.tab_setup_box = Some(tab_setup_box);
        a.tab_loaded_box = Some(tab_loaded_box);
        a.tab_unroll_btn = Some(tab_unroll_btn);
        a.tab_offset_entry = Some(tab_offset_entry);
        a.tab_anchors_box = Some(tab_anchors_box);
        a.tab_status_lbl = Some(tab_status_lbl);
        a.tab_loop_btn = Some(tab_loop_btn);
        a.tab_loop_clear_btn = Some(tab_loop_clear_btn);
        refresh_tab_loop_widgets(&a);
        a.rec_btn = Some(rec_btn);
        a.rec_icon = Some(rec_icon);
        a.rec_drawer = Some(rec_drawer);
        a.rec_slot_pills_box = Some(rec_slot_pills_box);
        a.rec_slot_drop_zone = Some(rec_slot_drop_zone);
        a.rec_start_entry = Some(rec_start_entry);
        a.rec_end_entry = Some(rec_end_entry);
        a.rec_nudge_btns = vec![rs_m, rs_p, re_m, re_p];
        a.rec_tabs_toggle_btn = Some(rec_tabs_toggle_btn);
        a.rec_tabs_box = Some(rec_tabs_box);
        a.rec_tabs_scroll = Some(rec_tabs_scroll);
        a.rec_tab_canvas = Some(rec_tab_canvas);
        a.rec_tab_part_btn = Some(rec_tab_part_btn);
        a.rec_tab_parts_box = Some(rec_tab_parts_box);
        a.rec_tab_parts_list = Some(rec_tab_parts_list);
        a.rec_waveform = Some(rec_waveform);
        a.rec_status_lbl = Some(rec_status_lbl);
        a.rec_record_btn = Some(rec_record_btn);
        a.rec_backing_btn = Some(rec_backing_btn);
        a.rec_countin_chk = Some(rec_countin_chk);
        a.rec_bpm_spin = Some(rec_bpm_spin);
        a.rec_reset_btn = Some(rec_reset_btn);
        a.rec_meter = Some(rec_meter);
        a.rec_mix_prev_chk = Some(rec_mix_prev_chk);
        a.rec_takes_scroll = Some(rec_takes_scroll);
        a.rec_takes_box = Some(rec_takes_box);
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
        refresh_player_widgets(&a);
    }
    ensure_timer(app);
    player_overlay
}
