use super::RowFonts;
use super::layout::{
    BAND_PAD, BeatSpan, CellBox, PAD_X, TUNING_GUTTER, beat_x, cell_beat_span_x, cell_loop_span,
    cell_metric_beats, group_overlapping_beats, hopo_arc_endpoints, loop_boundary_x,
    non_fretted_line,
};
use crate::gp_parser::{RetuneNoteStatus, TabPart, transpose_tuning_labels};
use crate::tab_timing::PlaybackSlot;
use crate::theme::{ThemeColor, ThemePalette};
use crate::ui::kit::cairo_set_color;
use gtk4::cairo::Context;
use pangocairo::functions::show_layout;
use pangocairo::pango::{FontDescription, Layout};
use std::collections::HashMap;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CalloutTokenColor {
    Normal,
    Dim,
    OutOfRange,
    OctaveFolded,
    DegradedBend,
}

#[derive(Clone, Debug)]
pub(super) struct CalloutToken {
    pub(super) label: String,
    pub(super) color_kind: CalloutTokenColor,
    pub(super) hopo_from_prev: bool,
    pub(super) start_frac: f64,
    pub(super) end_frac: f64,
    pub(super) tx: f64,
    pub(super) tw: f64,
}

#[derive(Clone, Debug)]
pub(super) struct RowCallout {
    pub(super) visual_idx: usize,
    pub(super) pill_y: f64,
    pub(super) pill_h: f64,
    pub(super) tokens: Vec<CalloutToken>,
}

pub(super) fn measure_text(layout: &Layout, text: &str, font: &FontDescription) -> (i32, i32) {
    layout.set_font_description(Some(font));
    layout.set_text(text);
    layout.pixel_size()
}

#[allow(clippy::too_many_arguments)] // mechanical cairo text drawing helper
pub(super) fn draw_text(
    cr: &Context,
    layout: &Layout,
    text: &str,
    font: &FontDescription,
    x: f64,
    y: f64,
    color: ThemeColor,
    alpha: f64,
    align: u8,
    bg_color: Option<(ThemeColor, f64)>,
    pad_x: f64,
) -> (i32, i32) {
    layout.set_font_description(Some(font));
    layout.set_text(text);
    let (tw, th) = layout.pixel_size();
    let dx = match align {
        1 => x - tw as f64 / 2.0,
        2 => x - tw as f64,
        _ => x,
    };
    let dy = y - th as f64 / 2.0;
    if let Some((bg, a)) = bg_color {
        cairo_set_color(cr, bg, a);
        cr.rectangle(dx - pad_x, dy, tw as f64 + pad_x * 2.0, th as f64);
        let _ = cr.fill();
    }
    cairo_set_color(cr, color, alpha);
    cr.move_to(dx, dy);
    show_layout(cr, layout);
    (tw, th)
}

#[derive(Clone, Copy)]
pub(super) struct RowLoopView<'a> {
    pub(super) saved_loops: &'a [(f64, f64)],
    pub(super) active_loop_idx: Option<usize>,
    pub(super) show_saved_loops: bool,
    pub(super) active_loop_range: Option<(f64, f64)>,
}

#[derive(Clone, Copy)]
pub(super) struct RepeatSignStyle {
    pub(super) color: ThemeColor,
    pub(super) alpha: f64,
    pub(super) wrap_alpha: f64,
}

pub(super) fn draw_loop_repeat_signs(
    cr: &Context,
    row: &[CellBox],
    unroll: bool,
    slots_by_measure: &HashMap<usize, Vec<PlaybackSlot>>,
    range: (f64, f64),
    style: RepeatSignStyle,
) {
    let RepeatSignStyle {
        color,
        alpha,
        wrap_alpha,
    } = style;
    let (la, lb) = range;
    let thin_w = 1.2;
    let gap = 2.0;
    let thick_w = 3.0;
    let dot_gap = 3.2;
    let dot_r = 2.0;

    for (idx_in_row, cell) in row.iter().enumerate() {
        let Some(span) = cell_loop_span(unroll, la, lb, slots_by_measure, cell) else {
            continue;
        };
        let nxt = row.get(idx_in_row + 1);
        let sy0 = cell.staff_y;
        let sh = cell.staff_h;
        let dot_y1 = sy0 + sh * 0.34;
        let dot_y2 = sy0 + sh * 0.66;

        if span.is_start {
            let lx = loop_boundary_x(unroll, cell, span.start_frac, false, nxt);
            cairo_set_color(cr, color, alpha);
            cr.rectangle(lx - thin_w * 0.5, sy0, thin_w, sh);
            cr.rectangle(lx - thin_w * 0.5 - gap - thick_w, sy0, thick_w, sh);
            let _ = cr.fill();
            let dx = lx + thin_w * 0.5 + dot_gap + dot_r;
            cr.arc(dx, dot_y1, dot_r, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.arc(dx, dot_y2, dot_r, 0.0, 2.0 * PI);
            let _ = cr.fill();
        } else if idx_in_row == 0 {
            cairo_set_color(cr, color, wrap_alpha);
            cr.set_line_width(1.4);
            cr.set_dash(&[3.0, 3.0], 0.0);
            cr.move_to(cell.x + 0.5, sy0);
            cr.line_to(cell.x + 0.5, sy0 + sh);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }

        if span.is_end {
            let rx = loop_boundary_x(unroll, cell, span.end_frac, true, nxt);
            cairo_set_color(cr, color, alpha);
            cr.rectangle(rx - thin_w * 0.5, sy0, thin_w, sh);
            cr.rectangle(rx + thin_w * 0.5 + gap, sy0, thick_w, sh);
            let _ = cr.fill();
            let dx = rx - thin_w * 0.5 - dot_gap - dot_r;
            cr.arc(dx, dot_y1, dot_r, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.arc(dx, dot_y2, dot_r, 0.0, 2.0 * PI);
            let _ = cr.fill();
        } else if idx_in_row + 1 == row.len() {
            cairo_set_color(cr, color, wrap_alpha);
            cr.set_line_width(1.4);
            cr.set_dash(&[3.0, 3.0], 0.0);
            cr.move_to(cell.x + cell.w - 0.5, sy0);
            cr.line_to(cell.x + cell.w - 0.5, sy0 + sh);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
    }
}

pub(super) fn draw_rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

#[allow(clippy::too_many_arguments)] // mechanical cairo fret-note drawing helper
pub(super) fn draw_fret_note(
    bg_cr: &Context,
    fg_cr: &Context,
    fg_layout: &Layout,
    text: &str,
    font: &FontDescription,
    x: f64,
    y: f64,
    fg_color: ThemeColor,
    bg_color: ThemeColor,
    halo_color: ThemeColor,
    pad_x: f64,
) -> (i32, i32) {
    fg_layout.set_font_description(Some(font));
    fg_layout.set_text(text);
    let (tw, th) = fg_layout.pixel_size();
    let dx = x - tw as f64 / 2.0;
    let dy = y - th as f64 / 2.0;
    cairo_set_color(bg_cr, bg_color, 1.0);
    bg_cr.rectangle(
        dx - pad_x,
        dy + 2.0,
        tw as f64 + pad_x * 2.0,
        (th as f64 - 4.0).max(2.0),
    );
    let _ = bg_cr.fill();
    cairo_set_color(fg_cr, halo_color, 0.82);
    for (ox, oy) in [(-0.8, 0.0), (0.8, 0.0), (0.0, -0.8), (0.0, 0.8)] {
        fg_cr.move_to(dx + ox, dy + oy);
        show_layout(fg_cr, fg_layout);
    }
    cairo_set_color(fg_cr, fg_color, 1.0);
    fg_cr.move_to(dx, dy);
    show_layout(fg_cr, fg_layout);
    (tw, th)
}

pub(super) fn draw_playhead(cr: &Context, px: f64, y0: f64, bar_h: f64, pal: &ThemePalette) {
    cairo_set_color(cr, pal.playhead, 1.0);

    // Solid 2px vertical playhead line spanning the full staff band height
    cr.rectangle(px - 1.0, y0, 2.0, bar_h);
    let _ = cr.fill();

    // Solid downward-pointing triangle cap sitting cleanly above the top edge
    cr.move_to(px - 4.5, y0 - 4.0);
    cr.line_to(px + 4.5, y0 - 4.0);
    cr.line_to(px, y0 + 2.0);
    cr.close_path();
    let _ = cr.fill();
}

#[allow(clippy::too_many_arguments)] // cairo row-rendering helper taking explicit drawing and loop state
pub(super) fn draw_row_static(
    cr: &Context,
    layout: &Layout,
    notes_cr: Option<&Context>,
    notes_layout: Option<&Layout>,
    fonts: &RowFonts,
    pal: &ThemePalette,
    part: &TabPart,
    row: &[CellBox],
    line_count: usize,
    spacing: f64,
    is_fretted: bool,
    unroll: bool,
    slots_by_measure: &HashMap<usize, Vec<PlaybackSlot>>,
    hover_col: i32,
    hover_beat: i32,
    pick_mode: bool,
    active_loop_mask: u32,
    loops: RowLoopView<'_>,
    transpose: i32,
    retune_active: bool,
    row_canvas_w: f64,
) -> Vec<RowCallout> {
    let first = &row[0];
    if is_fretted {
        let labels = if retune_active {
            part.tuning_labels.clone()
        } else {
            transpose_tuning_labels(part, transpose)
        };
        let col = if retune_active {
            pal.wave_cyan
        } else if transpose != 0 {
            pal.sem_amber
        } else {
            pal.tab_gutter
        };
        if retune_active && transpose != 0 {
            let tag = format!("Tr {transpose:+}");
            draw_text(
                cr,
                layout,
                &tag,
                &fonts.tech,
                PAD_X + TUNING_GUTTER - 3.0,
                first.staff_y - 14.0,
                pal.sem_amber,
                1.0,
                2,
                None,
                0.0,
            );
        }
        for s_idx in 0..line_count {
            let sy = first.staff_y + s_idx as f64 * spacing;
            if let Some(t_lbl) = labels.get(s_idx)
                && !t_lbl.is_empty()
            {
                draw_text(
                    cr,
                    layout,
                    t_lbl,
                    &fonts.tuning,
                    PAD_X + TUNING_GUTTER - 6.0,
                    sy,
                    col,
                    1.0,
                    2,
                    None,
                    0.0,
                );
            }
        }
    } else {
        for (s_idx, lbl) in ["HI", "MD", "LO"].iter().enumerate() {
            let sy = first.staff_y + s_idx as f64 * spacing;
            draw_text(
                cr,
                layout,
                lbl,
                &fonts.tuning,
                PAD_X + TUNING_GUTTER - 6.0,
                sy,
                pal.tab_gutter,
                1.0,
                2,
                None,
                0.0,
            );
        }
    }

    let mut callouts: Vec<RowCallout> = Vec::new();
    let mut row_pill_right_x = PAD_X + TUNING_GUTTER;

    for (idx_in_row, cell) in row.iter().enumerate() {
        let m = &part.measures[cell.measure_idx];
        let is_hover = idx_in_row as i32 == hover_col;
        let in_loop = idx_in_row < 32 && (active_loop_mask & (1u32 << idx_in_row)) != 0;
        let nxt = row.get(idx_in_row + 1);

        cairo_set_color(cr, pal.tab_band, 1.0);
        cr.rectangle(
            cell.x,
            cell.staff_y - BAND_PAD,
            cell.w,
            cell.staff_h + BAND_PAD * 2.0,
        );
        let _ = cr.fill();
        if is_hover {
            if pick_mode {
                let bpb = cell_metric_beats(part, cell);
                let y0 = cell.staff_y - BAND_PAD;
                let bh = cell.staff_h + BAND_PAD * 2.0;
                cairo_set_color(cr, pal.tab_beat_div, 0.22);
                cr.set_line_width(1.0);
                for b in 1..bpb {
                    let (bx0, _) = cell_beat_span_x(unroll, cell, b, bpb, nxt);
                    let lx = bx0.round() + 0.5;
                    cr.move_to(lx, y0);
                    cr.line_to(lx, y0 + bh);
                }
                let _ = cr.stroke();
                if hover_beat >= 0 && (hover_beat as usize) < bpb {
                    let (bx0, bx1) = cell_beat_span_x(unroll, cell, hover_beat as usize, bpb, nxt);
                    let bw = (bx1 - bx0).max(1.0);
                    cairo_set_color(cr, pal.accent, 0.14);
                    cr.rectangle(bx0, y0, bw, bh);
                    let _ = cr.fill();
                    cairo_set_color(cr, pal.accent, 0.55);
                    cr.set_line_width(1.2);
                    cr.move_to(bx0, y0 + 0.6);
                    cr.line_to(bx1, y0 + 0.6);
                    cr.move_to(bx0, y0 + bh - 0.6);
                    cr.line_to(bx1, y0 + bh - 0.6);
                    let _ = cr.stroke();
                }
            } else {
                cairo_set_color(cr, pal.fg, 0.05);
                cr.rectangle(
                    cell.x,
                    cell.staff_y - BAND_PAD,
                    cell.w,
                    cell.staff_h + BAND_PAD * 2.0,
                );
                let _ = cr.fill();
            }
        }

        let bar_lbl = if unroll && cell.pass_num > 1 {
            format!("{}×{}", cell.bar_number, cell.pass_num)
        } else {
            format!("{}", cell.bar_number)
        };
        let bar_col = if in_loop { pal.accent } else { pal.tab_bar_num };
        let (tw_b, _) = draw_text(
            cr,
            layout,
            &bar_lbl,
            &fonts.meta,
            cell.x + 3.0,
            cell.y + 7.0,
            bar_col,
            1.0,
            0,
            None,
            0.0,
        );
        let mut meta_x = cell.x + tw_b as f64 + 8.0;

        let show_ts = m.index == 0
            || part
                .measures
                .get(m.index - 1)
                .map(|pm| (pm.time_num, pm.time_den) != (m.time_num, m.time_den))
                .unwrap_or(true);
        if show_ts {
            let ts_lbl = format!("{}/{}", m.time_num, m.time_den);
            let (tw_ts, _) = draw_text(
                cr,
                layout,
                &ts_lbl,
                &fonts.tech,
                meta_x,
                cell.y + 7.0,
                pal.tab_bracket,
                1.0,
                0,
                None,
                0.0,
            );
            meta_x += tw_ts as f64 + 6.0;
        }
        if !m.section.is_empty() {
            let sec: String = m.section.chars().take(22).collect();
            draw_text(
                cr,
                layout,
                &sec,
                &fonts.section,
                meta_x,
                cell.y + 7.0,
                pal.accent,
                1.0,
                0,
                None,
                0.0,
            );
        }
        if !unroll && !m.alt_endings.is_empty() {
            let by = cell.y + 14.0;
            cairo_set_color(cr, pal.tab_bracket, 1.0);
            cr.set_line_width(1.0);
            cr.move_to(cell.x + 1.0, by + 5.0);
            cr.line_to(cell.x + 1.0, by);
            cr.line_to(cell.x + cell.w - 2.0, by);
            let _ = cr.stroke();
            if m.section.is_empty() {
                let end_lbl = format!(
                    "{}.",
                    m.alt_endings
                        .iter()
                        .map(|e| e.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                );
                draw_text(
                    cr,
                    layout,
                    &end_lbl,
                    &fonts.tech,
                    meta_x,
                    cell.y + 7.0,
                    pal.tab_bracket,
                    1.0,
                    0,
                    None,
                    0.0,
                );
            }
        }

        cairo_set_color(cr, pal.tab_string, 1.0);
        cr.set_line_width(1.0);
        for s_idx in 0..line_count {
            let sy = (cell.staff_y + s_idx as f64 * spacing).round() + 0.5;
            cr.move_to(cell.x, sy);
            cr.line_to(cell.x + cell.w, sy);
        }
        let _ = cr.stroke();

        cairo_set_color(cr, pal.tab_barline, 1.0);
        cr.set_line_width(1.2);
        if idx_in_row == 0 {
            cr.move_to(cell.x + 0.5, cell.staff_y);
            cr.line_to(cell.x + 0.5, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
        }
        let rx = cell.x + cell.w - 0.5;
        cr.move_to(rx, cell.staff_y);
        cr.line_to(rx, cell.staff_y + cell.staff_h);
        let _ = cr.stroke();

        if !unroll && m.repeat_start {
            let lx = cell.x + 1.5;
            cairo_set_color(cr, pal.tab_repeat_dot, 1.0);
            cr.set_line_width(2.2);
            cr.move_to(lx, cell.staff_y);
            cr.line_to(lx, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            cr.set_line_width(1.0);
            cr.move_to(lx + 3.5, cell.staff_y);
            cr.line_to(lx + 3.5, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            for dy in [0.33, 0.67] {
                cr.arc(
                    lx + 7.5,
                    cell.staff_y + cell.staff_h * dy,
                    1.8,
                    0.0,
                    2.0 * PI,
                );
                let _ = cr.fill();
            }
        }
        if !unroll && m.repeat_end >= 2 {
            cairo_set_color(cr, pal.tab_repeat_dot, 1.0);
            cr.set_line_width(2.2);
            cr.move_to(rx - 0.5, cell.staff_y);
            cr.line_to(rx - 0.5, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            cr.set_line_width(1.0);
            cr.move_to(rx - 4.0, cell.staff_y);
            cr.line_to(rx - 4.0, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            for dy in [0.33, 0.67] {
                cr.arc(
                    rx - 8.0,
                    cell.staff_y + cell.staff_h * dy,
                    1.8,
                    0.0,
                    2.0 * PI,
                );
                let _ = cr.fill();
            }
            if m.repeat_end > 2 {
                let rl = format!("×{}", m.repeat_end);
                draw_text(
                    cr,
                    layout,
                    &rl,
                    &fonts.tech,
                    rx - 4.0,
                    cell.y + 7.0,
                    pal.tab_repeat_dot,
                    1.0,
                    2,
                    None,
                    0.0,
                );
            }
        }

        let nxt = row.get(idx_in_row + 1);
        let mut pm_ranges = Vec::new();
        let mut pm_start: Option<f64> = None;
        for bt in &m.beats {
            let bx = beat_x(unroll, cell, bt.start_frac, nxt);
            if bt.palm_mute {
                if pm_start.is_none() {
                    pm_start = Some(bx);
                }
            } else if let Some(s0) = pm_start.take() {
                pm_ranges.push((s0, bx));
            }
        }
        if let Some(s0) = pm_start {
            pm_ranges.push((s0, cell.x + cell.w - 6.0));
        }
        for (x0, x1) in pm_ranges {
            draw_text(
                cr,
                layout,
                "PM",
                &fonts.tech,
                x0,
                cell.staff_y - 18.0,
                pal.tab_tech,
                1.0,
                0,
                None,
                0.0,
            );
            if x1 > x0 + 18.0 {
                cairo_set_color(cr, pal.tab_tech, 0.55);
                cr.set_line_width(1.0);
                cr.set_dash(&[2.0, 2.0], 0.0);
                cr.move_to(x0 + 15.0, cell.staff_y - 17.5);
                cr.line_to(x1, cell.staff_y - 17.5);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
        }

        let note_bg = pal.tab_band;
        let inner_l = cell.x + if !unroll && m.repeat_start { 14.0 } else { 3.0 };
        let inner_r = cell.x + cell.w
            - if !unroll && m.repeat_end >= 2 {
                14.0
            } else {
                3.0
            };
        let mut prev_note_pos: HashMap<usize, (f64, f64)> = HashMap::new();
        let fg_cr = notes_cr.unwrap_or(cr);
        let fg_layout = notes_layout.unwrap_or(layout);

        struct PreparedBeat<'a> {
            start_frac: f64,
            bx: f64,
            nx: f64,
            notes: Vec<(usize, f64, String, &'a crate::gp_parser::TabNote)>,
        }

        let mut prepared_beats: Vec<PreparedBeat<'_>> = Vec::new();
        let mut spans: Vec<BeatSpan> = Vec::new();
        for bt in &m.beats {
            if bt.rest || bt.notes.is_empty() {
                continue;
            }
            let bx = beat_x(unroll, cell, bt.start_frac, nxt);
            let mut prepared = Vec::with_capacity(bt.notes.len());
            let mut string_mask = 0u64;
            for n in &bt.notes {
                let (s_idx, txt) = if is_fretted {
                    let si = n.string.min(line_count.saturating_sub(1));
                    let t = if n.dead {
                        "x".to_string()
                    } else if let Some(fr) = n.fret {
                        if n.tied || n.ghost {
                            format!("({})", fr)
                        } else {
                            fr.to_string()
                        }
                    } else {
                        continue;
                    };
                    (si, t)
                } else {
                    let si = non_fretted_line(&n.label, n.midi);
                    let t = if !n.label.is_empty() {
                        n.label.clone()
                    } else {
                        n.fret
                            .map(|f| f.to_string())
                            .unwrap_or_else(|| "•".to_string())
                    };
                    (si, t)
                };
                if s_idx < 64 {
                    string_mask |= 1u64 << s_idx;
                }
                let ny = cell.staff_y + s_idx as f64 * spacing;
                prepared.push((s_idx, ny, txt, n));
            }
            if prepared.is_empty() {
                continue;
            }
            let max_tw = prepared
                .iter()
                .map(|(_, _, txt, _)| measure_text(layout, txt, &fonts.fret).0)
                .max()
                .unwrap_or(0);
            let half_box = max_tw as f64 / 2.0 + 1.5;
            let nx = if inner_r - inner_l <= 2.0 * half_box {
                (inner_l + inner_r) / 2.0
            } else {
                bx.clamp(inner_l + half_box, inner_r - half_box)
            };
            spans.push(BeatSpan {
                nx,
                half_box,
                string_mask,
            });
            prepared_beats.push(PreparedBeat {
                start_frac: bt.start_frac,
                bx,
                nx,
                notes: prepared,
            });
        }

        let groups = group_overlapping_beats(&spans);
        for grp in groups {
            if grp.len() == 1 {
                let pb = &prepared_beats[grp.start];
                let nx = pb.nx;
                for (s_idx, ny, txt, n) in &pb.notes {
                    let s_idx = *s_idx;
                    let ny = *ny;
                    let col = if n.tied || n.ghost {
                        pal.tab_note_dim
                    } else {
                        pal.tab_fret_fg
                    };
                    let (tw_n, th_n) = draw_fret_note(
                        cr,
                        fg_cr,
                        fg_layout,
                        txt,
                        &fonts.fret,
                        nx,
                        ny,
                        col,
                        note_bg,
                        pal.tab_bg,
                        1.5,
                    );
                    let half_n = tw_n as f64 / 2.0;
                    if is_fretted {
                        match n.retune_status {
                            RetuneNoteStatus::Normal => {}
                            RetuneNoteStatus::OutOfRange => {
                                let pw = (tw_n as f64 + 6.0).max(14.0);
                                let ph = (th_n as f64 + 1.0).max(13.0);
                                let px0 = nx - pw * 0.5;
                                let py0 = ny - ph * 0.5;
                                draw_rounded_rect(fg_cr, px0, py0, pw, ph, 4.0);
                                cairo_set_color(fg_cr, pal.sem_red, 0.18);
                                let _ = fg_cr.fill_preserve();
                                cairo_set_color(fg_cr, pal.sem_red, 0.95);
                                fg_cr.set_line_width(1.1);
                                let _ = fg_cr.stroke();
                                draw_text(
                                    fg_cr,
                                    fg_layout,
                                    "!",
                                    &fonts.tech,
                                    nx + pw * 0.5 + 1.0,
                                    ny - 4.0,
                                    pal.sem_red,
                                    1.0,
                                    0,
                                    None,
                                    0.0,
                                );
                            }
                            RetuneNoteStatus::OctaveFolded(oct) => {
                                let lav = pal.scenes[6];
                                let pw = (tw_n as f64 + 6.0).max(14.0);
                                let ph = (th_n as f64 + 1.0).max(13.0);
                                let px0 = nx - pw * 0.5;
                                let py0 = ny - ph * 0.5;
                                draw_rounded_rect(fg_cr, px0, py0, pw, ph, 4.0);
                                cairo_set_color(fg_cr, lav, 0.16);
                                let _ = fg_cr.fill_preserve();
                                cairo_set_color(fg_cr, lav, 0.95);
                                fg_cr.set_line_width(1.1);
                                let _ = fg_cr.stroke();
                                let tag = if oct >= 0 {
                                    format!("+{}", oct * 8)
                                } else {
                                    format!("{}", oct * 8)
                                };
                                draw_text(
                                    fg_cr,
                                    fg_layout,
                                    &tag,
                                    &fonts.tech,
                                    nx + pw * 0.5 + 1.0,
                                    ny - 4.5,
                                    lav,
                                    1.0,
                                    0,
                                    None,
                                    0.0,
                                );
                            }
                            RetuneNoteStatus::DegradedBend => {
                                let coral = pal.scenes[1];
                                let uy = ny + th_n as f64 * 0.42;
                                cairo_set_color(fg_cr, coral, 0.95);
                                fg_cr.set_line_width(1.4);
                                fg_cr.set_dash(&[2.5, 2.0], 0.0);
                                fg_cr.move_to(nx - half_n - 2.0, uy);
                                fg_cr.line_to(nx + half_n + 2.0, uy);
                                let _ = fg_cr.stroke();
                                fg_cr.set_dash(&[], 0.0);
                                draw_text(
                                    fg_cr,
                                    fg_layout,
                                    "b!",
                                    &fonts.tech,
                                    nx + half_n + 2.0,
                                    ny - 4.5,
                                    coral,
                                    1.0,
                                    0,
                                    None,
                                    0.0,
                                );
                            }
                        }
                        if !n.hopo.is_empty()
                            && let Some(&(px, phw)) = prev_note_pos.get(&s_idx)
                            && let Some((sx, ex)) = hopo_arc_endpoints(px, phw, nx, half_n)
                        {
                            let mid_x = (sx + ex) * 0.5;
                            cairo_set_color(fg_cr, pal.accent, 0.8);
                            fg_cr.set_line_width(1.1);
                            fg_cr.move_to(sx, ny - 6.0);
                            fg_cr.curve_to(mid_x, ny - 11.5, mid_x, ny - 11.5, ex, ny - 6.0);
                            let _ = fg_cr.stroke();
                        }
                        if n.slide && nx + half_n + 2.5 < inner_r {
                            cairo_set_color(fg_cr, pal.tab_tech, 1.0);
                            fg_cr.set_line_width(1.1);
                            fg_cr.move_to(nx + half_n + 1.5, ny + 3.0);
                            fg_cr.line_to((nx + half_n + 7.0).min(inner_r - 1.0), ny - 3.0);
                            let _ = fg_cr.stroke();
                        }
                        if n.vibrato && nx + half_n + 4.5 < inner_r {
                            draw_text(
                                fg_cr,
                                fg_layout,
                                "~",
                                &fonts.tech,
                                nx + half_n + 1.5,
                                ny - 5.0,
                                pal.tab_tech,
                                1.0,
                                0,
                                None,
                                0.0,
                            );
                        }
                        if n.bend
                            && n.retune_status != RetuneNoteStatus::DegradedBend
                            && nx + half_n + 4.5 < inner_r
                        {
                            draw_text(
                                fg_cr,
                                fg_layout,
                                "b",
                                &fonts.tech,
                                nx + half_n + 1.5,
                                ny - 4.5,
                                pal.accent,
                                1.0,
                                0,
                                None,
                                0.0,
                            );
                        }
                        prev_note_pos.insert(s_idx, (nx, half_n));
                    }
                }
            } else {
                // Variant C: Strict time grid on-string anchor ticks + elevated inline breakout pill.
                let cluster = &prepared_beats[grp.clone()];
                let clamp_lo = inner_l + 2.0;
                let clamp_hi = (inner_r - 2.0).max(clamp_lo);
                let mut x_min = f64::INFINITY;
                let mut x_max = f64::NEG_INFINITY;
                let mut cluster_strings: Vec<usize> = Vec::new();
                for pb in cluster {
                    let tx = pb.bx.clamp(clamp_lo, clamp_hi);
                    x_min = x_min.min(tx);
                    x_max = x_max.max(tx);
                    for &(s_idx, _, _, _) in &pb.notes {
                        if !cluster_strings.contains(&s_idx) {
                            cluster_strings.push(s_idx);
                        }
                    }
                }
                cluster_strings.sort_unstable();
                let x_mid = (x_min + x_max) * 0.5;
                let span_w = (x_max - x_min + 4.0).max(8.0);
                for &s_idx in &cluster_strings {
                    let sy = cell.staff_y + s_idx as f64 * spacing;
                    cairo_set_color(cr, pal.accent, 0.22);
                    cr.rectangle(x_min - 2.0, sy - 4.0, span_w, 8.0);
                    let _ = cr.fill();
                }
                cairo_set_color(fg_cr, pal.accent, 0.90);
                fg_cr.set_line_width(1.2);
                for pb in cluster {
                    let tx = pb.bx.clamp(clamp_lo, clamp_hi);
                    for &(s_idx, _, _, _) in &pb.notes {
                        let sy = cell.staff_y + s_idx as f64 * spacing;
                        fg_cr.move_to(tx, sy - 4.0);
                        fg_cr.line_to(tx, sy + 4.0);
                    }
                }
                let _ = fg_cr.stroke();

                if is_fretted {
                    for (s_idx, ny, _, n) in &cluster[0].notes {
                        let ny = *ny;
                        if !n.hopo.is_empty()
                            && let Some(&(px, phw)) = prev_note_pos.get(s_idx)
                            && let Some((sx, ex)) = hopo_arc_endpoints(px, phw, x_min, 2.0)
                        {
                            let mid_x = (sx + ex) * 0.5;
                            cairo_set_color(fg_cr, pal.accent, 0.8);
                            fg_cr.set_line_width(1.1);
                            fg_cr.move_to(sx, ny - 6.0);
                            fg_cr.curve_to(mid_x, ny - 11.5, mid_x, ny - 11.5, ex, ny - 6.0);
                            let _ = fg_cr.stroke();
                        }
                    }
                    for &s_idx in &cluster_strings {
                        prev_note_pos.insert(s_idx, (x_max, 2.0));
                    }
                }

                // Build callout tokens.
                let mut tokens: Vec<CalloutToken> = Vec::with_capacity(cluster.len());
                for (ci, pb) in cluster.iter().enumerate() {
                    let label = if pb.notes.len() == 1 {
                        let (_, _, ref txt, n) = pb.notes[0];
                        let mut s = txt.clone();
                        if is_fretted {
                            if n.slide {
                                s.push('/');
                            }
                            if n.bend && n.retune_status != RetuneNoteStatus::DegradedBend {
                                s.push('b');
                            }
                            if n.vibrato {
                                s.push('~');
                            }
                        }
                        s
                    } else {
                        let mut ordered: Vec<(usize, &str)> = pb
                            .notes
                            .iter()
                            .map(|(si, _, t, _)| (*si, t.as_str()))
                            .collect();
                        ordered.sort_by_key(|(si, _)| *si);
                        ordered
                            .into_iter()
                            .map(|(_, t)| t)
                            .collect::<Vec<_>>()
                            .join("/")
                    };
                    let color_kind = pb
                        .notes
                        .iter()
                        .find_map(|(_, _, _, n)| match n.retune_status {
                            RetuneNoteStatus::OutOfRange => Some(CalloutTokenColor::OutOfRange),
                            RetuneNoteStatus::OctaveFolded(_) => {
                                Some(CalloutTokenColor::OctaveFolded)
                            }
                            RetuneNoteStatus::DegradedBend => Some(CalloutTokenColor::DegradedBend),
                            RetuneNoteStatus::Normal => None,
                        })
                        .unwrap_or_else(|| {
                            if pb.notes.iter().all(|(_, _, _, n)| n.tied || n.ghost) {
                                CalloutTokenColor::Dim
                            } else {
                                CalloutTokenColor::Normal
                            }
                        });
                    let hopo_from_prev =
                        ci > 0 && pb.notes.iter().any(|(_, _, _, n)| !n.hopo.is_empty());
                    let end_frac = prepared_beats
                        .get(grp.start + ci + 1)
                        .map(|nb| nb.start_frac)
                        .unwrap_or(1.0);
                    let tw = measure_text(fg_layout, &label, &fonts.tuning).0 as f64;
                    tokens.push(CalloutToken {
                        label,
                        color_kind,
                        hopo_from_prev,
                        start_frac: pb.start_frac,
                        end_frac,
                        tx: 0.0,
                        tw,
                    });
                }

                let mut content_w = 0.0;
                for (ti, tk) in tokens.iter().enumerate() {
                    if ti > 0 {
                        content_w += if tk.hopo_from_prev { 10.0 } else { 7.0 };
                    }
                    content_w += tk.tw;
                }
                let pad_h = 6.0;
                let pill_h = 16.0;
                let pill_w = content_w + pad_h * 2.0;
                let pill_y = cell.staff_y - 23.0;
                let min_x = PAD_X + TUNING_GUTTER;
                let max_x = (row_canvas_w - pill_w - 6.0).max(min_x);
                let pill_x = (x_mid - pill_w * 0.5)
                    .max(row_pill_right_x)
                    .clamp(min_x, max_x);
                row_pill_right_x = pill_x + pill_w + 4.0;

                // Dashed hairline pointer from pill down to top string in cluster.
                let anchor_x = x_mid.clamp(pill_x + 5.0, (pill_x + pill_w - 5.0).max(pill_x + 5.0));
                let top_str_y =
                    cell.staff_y + cluster_strings.first().copied().unwrap_or(0) as f64 * spacing;
                cairo_set_color(fg_cr, pal.accent, 0.65);
                fg_cr.set_line_width(1.0);
                fg_cr.set_dash(&[2.0, 2.0], 0.0);
                fg_cr.move_to(anchor_x, pill_y + pill_h);
                fg_cr.line_to(x_mid, (top_str_y - 5.0).max(pill_y + pill_h));
                let _ = fg_cr.stroke();
                fg_cr.set_dash(&[], 0.0);

                // Pill body.
                draw_rounded_rect(fg_cr, pill_x, pill_y, pill_w, pill_h, 5.0);
                cairo_set_color(fg_cr, pal.surface_raised, 0.96);
                let _ = fg_cr.fill_preserve();
                cairo_set_color(fg_cr, pal.accent, 0.85);
                fg_cr.set_line_width(1.0);
                let _ = fg_cr.stroke();

                // Tokens and separators.
                let cy = pill_y + pill_h * 0.5;
                let mut cur_tx = pill_x + pad_h;
                for (ti, tk) in tokens.iter_mut().enumerate() {
                    if ti > 0 {
                        let sep_w = if tk.hopo_from_prev { 10.0 } else { 7.0 };
                        let gap_l = cur_tx + 1.0;
                        let gap_r = cur_tx + sep_w - 1.0;
                        let gap_mid = (gap_l + gap_r) * 0.5;
                        if tk.hopo_from_prev {
                            cairo_set_color(fg_cr, pal.accent, 0.9);
                            fg_cr.set_line_width(1.1);
                            fg_cr.move_to(gap_l, cy - 1.0);
                            fg_cr.curve_to(gap_mid, cy - 5.5, gap_mid, cy - 5.5, gap_r, cy - 1.0);
                            let _ = fg_cr.stroke();
                        } else {
                            cairo_set_color(fg_cr, pal.tab_note_dim, 0.75);
                            fg_cr.arc(gap_mid, cy, 1.0, 0.0, 2.0 * PI);
                            let _ = fg_cr.fill();
                        }
                        cur_tx += sep_w;
                    }
                    tk.tx = cur_tx;
                    let col = match tk.color_kind {
                        CalloutTokenColor::Normal => pal.tab_fret_fg,
                        CalloutTokenColor::Dim => pal.tab_note_dim,
                        CalloutTokenColor::OutOfRange => pal.sem_red,
                        CalloutTokenColor::OctaveFolded => pal.scenes[6],
                        CalloutTokenColor::DegradedBend => pal.scenes[1],
                    };
                    draw_text(
                        fg_cr,
                        fg_layout,
                        &tk.label,
                        &fonts.tuning,
                        cur_tx,
                        cy,
                        col,
                        1.0,
                        0,
                        None,
                        0.0,
                    );
                    cur_tx += tk.tw;
                }
                callouts.push(RowCallout {
                    visual_idx: cell.visual_idx,
                    pill_y,
                    pill_h,
                    tokens,
                });
            }
        }
    }

    // Dedicated overlay pass for straddling Loop repeat signs (||: ... :||)
    // so adjacent bars' tab_band fills never clip the outside thick bar.
    // Inactive Loops render first in muted grey; active Loop (or pick preview)
    // renders last in accent on top.
    if loops.show_saved_loops {
        for (li, &range) in loops.saved_loops.iter().enumerate() {
            if Some(li) == loops.active_loop_idx {
                continue;
            }
            draw_loop_repeat_signs(
                cr,
                row,
                unroll,
                slots_by_measure,
                range,
                RepeatSignStyle {
                    color: pal.tab_loop_inactive,
                    alpha: 1.0,
                    wrap_alpha: 0.35,
                },
            );
        }
    }
    if let Some(range) = loops.active_loop_range {
        draw_loop_repeat_signs(
            cr,
            row,
            unroll,
            slots_by_measure,
            range,
            RepeatSignStyle {
                color: pal.accent,
                alpha: 1.0,
                wrap_alpha: 0.45,
            },
        );
    }
    callouts
}
