use super::*;

pub(super) fn build_player(app: &Rc<RefCell<App>>, song: &SongInfo) -> Overlay {
    let player = app.borrow().player.clone();
    player.load_song(&song.slug, song.tracks.clone(), song.duration);
    {
        let mut a = app.borrow_mut();
        let snap = player.snapshot();
        a.playback_coord.handle(PlaybackIntent::SyncPlayerInit {
            pos_s: snap.pos,
            duration_s: song.duration,
            playing: snap.playing,
            mix_mode: snap.mode,
            volume: player.volume(),
            muted: player.muted(),
            transpose: player.transpose(),
        });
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
        if mk == app.borrow().pb().mix_mode {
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
            let active = a.pb().mix_mode == mk_s;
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
    let (strip_set_a_btn, strip_set_b_btn, strip_clear_ab_btn) = build_lick_ab_buttons(app);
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
            icons::BiasIconState {
                visible: a.bias_state == BiasWinState::Visible,
                hidden: a.bias_state == BiasWinState::Hidden,
                launching: a.bias_launching,
                pinned: a.dropdowns.is_pinned(ToolbarDropdown::BiasSound),
                alert: bias_has_alert(&a),
            },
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

    // Output routing section (Focusrite plug-and-play & PipeWire sink switcher)
    let bias_route_sep = gtk4::Box::new(Orientation::Horizontal, 0);
    bias_route_sep.add_css_class("bias-route-sep");
    bias_drawer.append(&bias_route_sep);

    let bias_route_hdr_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let bias_route_hdr = Label::builder().label("OUTPUT").xalign(0.0).build();
    bias_route_hdr.add_css_class("edit-hdr");
    bias_route_hdr.set_hexpand(true);
    let bias_route_status_lbl = Label::builder().label("Checking…").xalign(1.0).build();
    bias_route_status_lbl.add_css_class("bias-route-status");
    bias_route_hdr_row.append(&bias_route_hdr);
    bias_route_hdr_row.append(&bias_route_status_lbl);
    bias_drawer.append(&bias_route_hdr_row);

    let bias_fix_btn = Button::with_label("Route to Focusrite");
    bias_fix_btn.add_css_class("bias-fix-btn");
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
    bias_drawer.append(&bias_fix_btn);

    let bias_sinks_box = gtk4::Box::new(Orientation::Vertical, 4);
    bias_drawer.append(&bias_sinks_box);

    let metro_btn = Button::new();
    metro_btn.add_css_class("metro-btn");
    if app.borrow().pb().metronome_enabled {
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
            a.pb().metronome_enabled || a.dropdowns.is_pinned(ToolbarDropdown::Metronome),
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

    let init_metro_on = app.borrow().pb().metronome_enabled;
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
            !a.pb().metronome_enabled,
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
        Box::new(move |cr, w, h| icons::draw_play_icon(cr, w, h, app_pi.borrow().pb().playing)),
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
                a.pb().loop_enabled || a.dropdowns.is_pinned(ToolbarDropdown::Looper),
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
            icons::draw_record_icon(cr, w, h, a.rec_open(), a.rec_running());
        }),
        Box::new(move || {
            let op = !app_rc.borrow().rec_open();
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

    build_edit_drawer(app, &edit_btn);
    panel.append(&build_tabs_drawer(app));
    build_looper_drawer(app, &loop_btn);
    panel.append(&build_rec_drawer(app));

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
        refresh_bias_btn(&a);
        refresh_bias_route_widgets(&a);
        a.edit_btn = Some(edit_btn);
        a.edit_icon = Some(edit_icon);
        a.loop_btn = Some(loop_btn);
        a.loop_icon = Some(loop_icon);
        a.practice_rec_btn = Some(practice_rec_btn);
        a.practice_btn = Some(practice_btn);
        a.practice_drawer = Some(practice_drawer);
        refresh_practice_ui(&a);
        a.tabs_btn = Some(tabs_btn);
        a.tabs_icon = Some(tabs_icon);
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
        refresh_player_widgets(&a);
    }
    ensure_timer(app);
    player_overlay
}
