use super::*;

pub(super) struct TunerView {
    pub(super) btn: Button,
    pub(super) icon: DrawingArea,
    pub(super) drawer: gtk4::Box,
    pub(super) canvas: DrawingArea,
    pub(super) ref_lbl: Label,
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

    let tuner_frame = kit::popover_frame(DropdownAlign::End, 244);
    let drawer = tuner_frame.root.clone();
    drawer.set_focusable(false);
    wire_toolbar_dropdown_motion(app, OverlayId::Tuner, &btn, &drawer);

    let canvas = DrawingArea::new();
    canvas.set_content_width(228);
    canvas.set_content_height(124);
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
    tuner_frame.zone_2.append(&tuner_footer);

    TunerView {
        btn,
        icon,
        drawer,
        canvas,
        ref_lbl,
    }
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
