use super::*;
use crate::theme::{ThemeColor, ThemePalette};

fn set_tl_color(cr: &Context, color: ThemeColor, alpha: f64) {
    icons::set_color(cr, color, alpha);
}

fn scene_theme_color(pal: &ThemePalette, scene: i32) -> ThemeColor {
    if (1..=song_catalog::MAX_SCENES).contains(&scene) {
        pal.scenes[(scene - 1) as usize]
    } else {
        pal.fg_muted
    }
}

pub(super) fn draw_timeline(cr: &Context, width: f64, a: &App) {
    if a.licks.in_lick_mode() {
        draw_lick_timeline(cr, width, a);
        return;
    }
    let Some(song) = a.setup_session.song() else {
        return;
    };
    let pal = a.theme_registry.palette();
    let dur = (if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        song.duration
    })
    .max(1.0);
    let pos = a.display_pos().clamp(0.0, dur);
    let track_w = (width - 2.0 * TIMELINE_PAD).max(1.0);
    let play_x = TIMELINE_PAD + (pos / dur) * track_w;

    let mut spans = Vec::new();
    for (i, m) in a.setup_session.markers().iter().enumerate() {
        let s0 = if i == 0 { 0.0 } else { m.time.max(0.0) };
        let s1 = a
            .setup_session
            .markers()
            .get(i + 1)
            .map(|nm| nm.time)
            .unwrap_or(dur);
        if s1 > s0 {
            spans.push((s0, s1.min(dur), m.scene));
        }
    }
    if spans.is_empty() {
        spans.push((0.0, dur, 1));
    }

    let _ = cr.save();
    icons::rounded_rect(cr, TIMELINE_PAD, BAR_Y, track_w, BAR_H, BAR_H / 2.0);
    cr.clip();
    for &(s0, s1, sc) in &spans {
        let x0 = TIMELINE_PAD + (s0 / dur) * track_w;
        let x1 = TIMELINE_PAD + (s1 / dur) * track_w;
        let col = scene_theme_color(&pal, sc);
        set_tl_color(cr, col, if sc != 0 { 0.34 } else { 0.48 });
        cr.rectangle(x0, BAR_Y, (x1 - x0).max(1.0), BAR_H);
        let _ = cr.fill();
    }
    let _ = cr.save();
    cr.rectangle(TIMELINE_PAD, BAR_Y, (play_x - TIMELINE_PAD).max(0.0), BAR_H);
    cr.clip();
    for &(s0, s1, sc) in &spans {
        let x0 = TIMELINE_PAD + (s0 / dur) * track_w;
        let x1 = TIMELINE_PAD + (s1 / dur) * track_w;
        let col = scene_theme_color(&pal, sc);
        set_tl_color(cr, col, 0.96);
        cr.rectangle(x0, BAR_Y, (x1 - x0).max(1.0), BAR_H);
        let _ = cr.fill();
    }
    let _ = cr.restore();
    let _ = cr.restore();

    for (idx, m) in a.setup_session.markers().iter().enumerate() {
        if idx > 0 {
            let tx = TIMELINE_PAD + (m.time.clamp(0.0, dur) / dur) * track_w;
            set_tl_color(cr, pal.tab_bg, 0.88);
            cr.set_line_width(1.6);
            cr.move_to(tx, BAR_Y);
            cr.line_to(tx, BAR_Y + BAR_H);
            let _ = cr.stroke();
        }
    }
    let tab_grid = if a.pb().loop_enabled
        && a.saved_loops
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
    {
        current_tab_beat_grid(a)
    } else {
        None
    };
    let brackets = resolve_timeline_loop_brackets(
        a.pb().loop_enabled,
        &a.saved_loops,
        a.pb().selected_loop_id.as_deref(),
        tab_grid.as_ref(),
    );
    for (la, lb) in brackets.inactive {
        let lx0 = TIMELINE_PAD + (la.clamp(0.0, dur) / dur) * track_w;
        let lx1 = TIMELINE_PAD + (lb.clamp(0.0, dur) / dur) * track_w;
        if lx1 > lx0 {
            icons::rounded_rect(cr, lx0, BAR_Y, (lx1 - lx0).max(2.0), BAR_H, BAR_H / 2.0);
            set_tl_color(cr, pal.tab_loop_inactive, 0.14);
            let _ = cr.fill_preserve();
            set_tl_color(cr, pal.tab_loop_inactive, 0.65);
            cr.set_line_width(1.3);
            let _ = cr.stroke();
        }
    }
    if let Some((la, lb)) = brackets.active {
        let lx0 = TIMELINE_PAD + (la.clamp(0.0, dur) / dur) * track_w;
        let lx1 = TIMELINE_PAD + (lb.clamp(0.0, dur) / dur) * track_w;
        if lx1 > lx0 {
            icons::rounded_rect(
                cr,
                lx0,
                BAR_Y - 1.0,
                (lx1 - lx0).max(3.0),
                BAR_H + 2.0,
                (BAR_H + 2.0) / 2.0,
            );
            set_tl_color(cr, pal.playhead, 0.22);
            let _ = cr.fill_preserve();
            set_tl_color(cr, pal.playhead, 0.96);
            cr.set_line_width(1.8);
            let _ = cr.stroke();
        }
    }
    if a.rec_open()
        && let Some(slot) = a.active_rec_loop()
        && let (Some(ss), Some(se)) = (slot.song_start_s, slot.end_s())
    {
        let rx0 = TIMELINE_PAD + (ss.clamp(0.0, dur) / dur) * track_w;
        let rx1 = TIMELINE_PAD + (se.clamp(0.0, dur) / dur) * track_w;
        if rx1 > rx0 {
            let col = if a.rec_running() {
                pal.sem_red
            } else {
                scene_theme_color(&pal, slot.target_scene)
            };
            icons::rounded_rect(
                cr,
                rx0,
                BAR_Y - 1.5,
                (rx1 - rx0).max(3.0),
                BAR_H + 3.0,
                (BAR_H + 3.0) / 2.0,
            );
            set_tl_color(cr, col, 0.22);
            let _ = cr.fill_preserve();
            set_tl_color(cr, col, 0.95);
            cr.set_line_width(1.6);
            let _ = cr.stroke();
        }
    }
    if let Some(hx) = a.hover_x
        && hx >= TIMELINE_PAD
        && hx <= width - TIMELINE_PAD
    {
        set_tl_color(cr, pal.playhead, 0.35);
        cr.set_line_width(1.0);
        cr.move_to(hx, BAR_Y - 3.0);
        cr.line_to(hx, BAR_Y + BAR_H + 3.0);
        let _ = cr.stroke();
    }
    set_tl_color(cr, pal.playhead, 0.98);
    cr.set_line_width(2.0);
    cr.move_to(play_x, BAR_Y - 3.0);
    cr.line_to(play_x, BAR_Y + BAR_H + 3.0);
    let _ = cr.stroke();
    cr.arc(play_x, BAR_Y + BAR_H / 2.0, 4.5, 0.0, 2.0 * PI);
    set_tl_color(cr, pal.playhead, 1.0);
    let _ = cr.fill_preserve();
    set_tl_color(cr, pal.playhead_rim, 0.9);
    cr.set_line_width(1.2);
    let _ = cr.stroke();
}

pub(super) fn x_to_time(a: &App, area: &DrawingArea, x: f64) -> f64 {
    let w = (area.width() as f64).max(1.0);
    let min_dur = if a.licks.in_lick_mode() { 0.1 } else { 1.0 };
    let dur = (if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        a.setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(min_dur)
    })
    .max(min_dur);
    let tw = (w - 2.0 * TIMELINE_PAD).max(1.0);
    ((x - TIMELINE_PAD) / tw).clamp(0.0, 1.0) * dur
}
