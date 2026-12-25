use crate::gp_parser::{locate_time, pick_slot_for_measure, PlaybackSlot, TabPart};
use gtk4::cairo::{Antialias, Context, FontOptions, Format, HintMetrics, HintStyle, ImageSurface, LinearGradient, SurfaceType};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{DrawingArea, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags, GestureClick, PropagationPhase, ScrolledWindow, StateFlags};
use pangocairo::functions::{create_layout, show_layout};
use pangocairo::pango::{FontDescription, Layout};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::rc::Rc;

const BG_CANVAS: (f64, f64, f64, f64) = (0.086, 0.086, 0.086, 1.0);
const BG_ROW_BAND: (f64, f64, f64, f64) = (0.106, 0.106, 0.106, 1.0);
const BG_ACTIVE: (f64, f64, f64, f64) = (0.918, 0.620, 0.141, 0.09);
const BG_HOVER: (f64, f64, f64, f64) = (1.0, 1.0, 1.0, 0.05);

const COL_ORANGE: (f64, f64, f64, f64) = (0.918, 0.620, 0.141, 1.0);
const COL_STRING: (f64, f64, f64, f64) = (0.235, 0.235, 0.235, 1.0);
const COL_BARLINE: (f64, f64, f64, f64) = (0.333, 0.333, 0.333, 1.0);
const COL_REPEAT_DOT: (f64, f64, f64, f64) = (0.812, 0.812, 0.812, 1.0);
const COL_BRACKET: (f64, f64, f64, f64) = (0.604, 0.604, 0.604, 1.0);
const COL_TUNING: (f64, f64, f64, f64) = (0.533, 0.533, 0.533, 1.0);
const COL_BAR_NUM: (f64, f64, f64, f64) = (0.471, 0.471, 0.471, 1.0);
const COL_NOTE: (f64, f64, f64, f64) = (0.937, 0.937, 0.937, 1.0);
const COL_NOTE_DIM: (f64, f64, f64, f64) = (0.541, 0.541, 0.541, 1.0);
const COL_TECH: (f64, f64, f64, f64) = (0.72, 0.72, 0.72, 1.0);

const PAD_X: f64 = 8.0;
const PAD_TOP: f64 = 6.0;
const PAD_BOTTOM: f64 = 10.0;
const TUNING_GUTTER: f64 = 22.0;
const ROW_TOP_META: f64 = 36.0;
const ROW_BOTTOM_PAD: f64 = 14.0;
const ROW_GAP: f64 = 10.0;
const BAND_PAD: f64 = 11.0;
const STRING_SPACING: f64 = 15.0;
const PERC_LINES: usize = 3;
const PERC_SPACING: f64 = 18.0;
const MIN_MEASURE_W: f64 = 148.0;

#[derive(Clone, Copy)]
struct CellBox {
    visual_idx: usize,
    measure_idx: usize,
    bar_number: i32,
    pass_num: i32,
    repeat_start: bool,
    repeat_end: i32,
    slot_idx: Option<usize>,
    slot_start: f64,
    slot_end: f64,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    staff_y: f64,
    staff_h: f64,
    row_idx: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RowSig {
    width: i32,
    surf_h: i32,
    scale_centi: i32,
    active_col: i32,
    hover_col: i32,
    loop_mask: u32,
    loop_start_col: i32,
    loop_end_col: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LayoutSig {
    part_ptr: usize,
    slots_len: usize,
    unroll: bool,
    width: i32,
}

struct RowFonts {
    fret: FontDescription,
    tuning: FontDescription,
    meta: FontDescription,
    section: FontDescription,
    tech: FontDescription,
}

struct CachedRow {
    sig: RowSig,
    bg: ImageSurface,
    notes: Option<ImageSurface>,
}

struct TabCanvasInner {
    area: DrawingArea,
    scroll_win: Option<ScrolledWindow>,
    part: Option<Rc<TabPart>>,
    slots: Vec<PlaybackSlot>,
    slots_by_measure: HashMap<usize, Vec<PlaybackSlot>>,
    unroll: bool,
    pos: f64,
    loop_range: Option<(f64, f64)>,
    active_slot_idx: Option<usize>,
    active_frac: f64,
    active_visual_idx: Option<usize>,
    hover_visual_idx: Option<usize>,
    auto_follow: bool,
    last_scrolled_row: Option<usize>,
    programmatic_scroll: bool,
    cells: Vec<CellBox>,
    rows: Vec<Vec<CellBox>>,
    layout_sig: Option<LayoutSig>,
    row_cache: HashMap<usize, CachedRow>,
    fonts: RowFonts,
    bar_pick_mode: bool,
    pending_pick_range: Option<(f64, f64)>,
    on_bar_pick: Option<Rc<dyn Fn(i32, f64, f64)>>,
    on_seek: Option<Rc<dyn Fn(f64)>>,
    on_follow_changed: Option<Rc<dyn Fn(bool)>>,
}

#[derive(Clone)]
pub struct TabCanvas {
    inner: Rc<RefCell<TabCanvasInner>>,
}

fn non_fretted_line(label: &str, midi: Option<i32>) -> usize {
    match label.to_ascii_uppercase().as_str() {
        "HH" | "HP" | "OH" | "CR" | "RD" | "RB" | "CH" | "SP" => 0,
        "SD" | "RM" | "T1" | "T2" => 1,
        "BD" | "FT" => 2,
        _ => match midi {
            Some(m) if m >= 64 => 0,
            Some(m) if m >= 48 => 1,
            _ => 2,
        },
    }
}

fn rounded_bar(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

fn measure_text(layout: &Layout, text: &str, font: &FontDescription) -> (i32, i32) {
    layout.set_font_description(Some(font));
    layout.set_text(text);
    layout.pixel_size()
}

fn draw_text(
    cr: &Context,
    layout: &Layout,
    text: &str,
    font: &FontDescription,
    x: f64,
    y: f64,
    rgba: (f64, f64, f64, f64),
    align: u8,
    bg_rgba: Option<(f64, f64, f64, f64)>,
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
    if let Some((r, g, b, a)) = bg_rgba {
        cr.set_source_rgba(r, g, b, a);
        cr.rectangle(dx - pad_x, dy, tw as f64 + pad_x * 2.0, th as f64);
        let _ = cr.fill();
    }
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(dx, dy);
    show_layout(cr, layout);
    (tw, th)
}

#[inline]
fn cell_pad_l(unroll: bool, cell: &CellBox) -> f64 {
    if !unroll && cell.repeat_start { 18.0 } else { 12.0 }
}

#[inline]
fn bar_x_span(unroll: bool, cell: &CellBox, next: Option<&CellBox>) -> (f64, f64) {
    let x0 = cell.x + cell_pad_l(unroll, cell);
    let x1 = match next {
        Some(n) if n.row_idx == cell.row_idx => n.x + cell_pad_l(unroll, n),
        _ => cell.x + cell.w - 1.0,
    };
    (x0, (x0 + 1.0).max(x1))
}

#[inline]
fn beat_x(unroll: bool, cell: &CellBox, start_frac: f64, next: Option<&CellBox>) -> f64 {
    let (x0, x1) = bar_x_span(unroll, cell, next);
    let x = x0 + start_frac.clamp(0.0, 1.0) * (x1 - x0);
    let rm = if !unroll && cell.repeat_end >= 2 { 14.0 } else { 8.0 };
    x.min(cell.x + cell.w - rm)
}

#[inline]
fn playhead_x(unroll: bool, cell: &CellBox, frac: f64, next: Option<&CellBox>) -> f64 {
    let (x0, x1) = bar_x_span(unroll, cell, next);
    x0 + frac.clamp(0.0, 1.0) * (x1 - x0)
}

fn cell_in_loop(
    unroll: bool,
    loop_range: Option<(f64, f64)>,
    slots_by_measure: &HashMap<usize, Vec<PlaybackSlot>>,
    cell: &CellBox,
) -> bool {
    let Some((la, lb)) = loop_range else {
        return false;
    };
    if unroll && cell.slot_idx.is_some() {
        return cell.slot_end > la + 0.02 && cell.slot_start < lb - 0.02;
    }
    slots_by_measure
        .get(&cell.measure_idx)
        .map(|list| list.iter().any(|s| s.end_time > la + 0.02 && s.start_time < lb - 0.02))
        .unwrap_or(false)
}

fn draw_fret_note(
    bg_cr: &Context,
    fg_cr: &Context,
    fg_layout: &Layout,
    text: &str,
    font: &FontDescription,
    x: f64,
    y: f64,
    rgba: (f64, f64, f64, f64),
    bg_rgba: (f64, f64, f64, f64),
    pad_x: f64,
) -> (i32, i32) {
    fg_layout.set_font_description(Some(font));
    fg_layout.set_text(text);
    let (tw, th) = fg_layout.pixel_size();
    let dx = x - tw as f64 / 2.0;
    let dy = y - th as f64 / 2.0;
    bg_cr.set_source_rgba(bg_rgba.0, bg_rgba.1, bg_rgba.2, bg_rgba.3);
    bg_cr.rectangle(dx - pad_x, dy + 2.0, tw as f64 + pad_x * 2.0, (th as f64 - 4.0).max(2.0));
    let _ = bg_cr.fill();
    fg_cr.set_source_rgba(14.0 / 255.0, 14.0 / 255.0, 14.0 / 255.0, 0.82);
    for (ox, oy) in [(-0.8, 0.0), (0.8, 0.0), (0.0, -0.8), (0.0, 0.8)] {
        fg_cr.move_to(dx + ox, dy + oy);
        show_layout(fg_cr, fg_layout);
    }
    fg_cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    fg_cr.move_to(dx, dy);
    show_layout(fg_cr, fg_layout);
    (tw, th)
}

fn draw_playhead(cr: &Context, px: f64, y0: f64, bar_h: f64) {
    // Layer 1: Soft luminous horizontal amber wash
    let wash = LinearGradient::new(px - 14.0, 0.0, px + 10.0, 0.0);
    wash.add_color_stop_rgba(0.0, 0.918, 0.620, 0.141, 0.0);
    wash.add_color_stop_rgba(0.583, 0.918, 0.620, 0.141, 0.22);
    wash.add_color_stop_rgba(1.0, 0.918, 0.620, 0.141, 0.0);
    let _ = cr.set_source(&wash);
    cr.rectangle(px - 14.0, y0, 24.0, bar_h);
    let _ = cr.fill();

    // Layer 2: Crisp 2.4px vertical playhead needle spanning full band height
    let needle = LinearGradient::new(0.0, y0, 0.0, y0 + bar_h);
    needle.add_color_stop_rgba(0.0, 0.98, 0.75, 0.28, 0.96);
    needle.add_color_stop_rgba(0.5, 0.918, 0.620, 0.141, 0.92);
    needle.add_color_stop_rgba(1.0, 0.918, 0.620, 0.141, 0.82);
    rounded_bar(cr, px - 1.2, y0, 2.4, bar_h, 1.2);
    let _ = cr.set_source(&needle);
    let _ = cr.fill();

    // Layer 3: Sleek downward-pointing DAW playhead cap flush on top edge
    cr.move_to(px - 4.5, y0 - 1.0);
    cr.line_to(px + 4.5, y0 - 1.0);
    cr.line_to(px + 4.5, y0 + 1.0);
    cr.line_to(px, y0 + 3.5);
    cr.line_to(px - 4.5, y0 + 1.0);
    cr.close_path();
    cr.set_source_rgba(0.98, 0.75, 0.28, 0.98);
    let _ = cr.fill();
}

#[allow(clippy::too_many_arguments)]
fn draw_row_static(
    cr: &Context,
    layout: &Layout,
    notes_cr: Option<&Context>,
    notes_layout: Option<&Layout>,
    fonts: &RowFonts,
    part: &TabPart,
    row: &[CellBox],
    line_count: usize,
    spacing: f64,
    is_fretted: bool,
    unroll: bool,
    active_col: i32,
    hover_col: i32,
    loop_mask: u32,
    loop_start_col: i32,
    loop_end_col: i32,
) {
    let first = &row[0];
    if is_fretted {
        for s_idx in 0..line_count {
            let sy = first.staff_y + s_idx as f64 * spacing;
            if let Some(t_lbl) = part.tuning_labels.get(s_idx) {
                if !t_lbl.is_empty() {
                    draw_text(cr, layout, t_lbl, &fonts.tuning, PAD_X + TUNING_GUTTER - 6.0, sy, COL_TUNING, 2, None, 0.0);
                }
            }
        }
    } else {
        for (s_idx, lbl) in ["HI", "MD", "LO"].iter().enumerate() {
            let sy = first.staff_y + s_idx as f64 * spacing;
            draw_text(cr, layout, lbl, &fonts.tuning, PAD_X + TUNING_GUTTER - 6.0, sy, COL_TUNING, 2, None, 0.0);
        }
    }

    for (idx_in_row, cell) in row.iter().enumerate() {
        let m = &part.measures[cell.measure_idx];
        let is_active = idx_in_row as i32 == active_col;
        let is_hover = idx_in_row as i32 == hover_col;
        let in_loop = idx_in_row < 32 && (loop_mask & (1u32 << idx_in_row)) != 0;

        cr.set_source_rgba(BG_ROW_BAND.0, BG_ROW_BAND.1, BG_ROW_BAND.2, BG_ROW_BAND.3);
        cr.rectangle(cell.x, cell.staff_y - BAND_PAD, cell.w, cell.staff_h + BAND_PAD * 2.0);
        let _ = cr.fill();
        if is_active {
            cr.set_source_rgba(BG_ACTIVE.0, BG_ACTIVE.1, BG_ACTIVE.2, BG_ACTIVE.3);
            cr.rectangle(cell.x, cell.staff_y - BAND_PAD, cell.w, cell.staff_h + BAND_PAD * 2.0);
            let _ = cr.fill();
        }
        if is_hover {
            cr.set_source_rgba(BG_HOVER.0, BG_HOVER.1, BG_HOVER.2, BG_HOVER.3);
            cr.rectangle(cell.x, cell.staff_y - BAND_PAD, cell.w, cell.staff_h + BAND_PAD * 2.0);
            let _ = cr.fill();
        }

        let bar_lbl = if unroll && cell.pass_num > 1 {
            format!("{}×{}", cell.bar_number, cell.pass_num)
        } else {
            format!("{}", cell.bar_number)
        };
        let bar_col = if is_active || in_loop { COL_ORANGE } else { COL_BAR_NUM };
        let (tw_b, _) = draw_text(cr, layout, &bar_lbl, &fonts.meta, cell.x + 3.0, cell.y + 7.0, bar_col, 0, None, 0.0);
        let mut meta_x = cell.x + tw_b as f64 + 8.0;

        let show_ts = m.index == 0
            || part
                .measures
                .get(m.index - 1)
                .map(|pm| (pm.time_num, pm.time_den) != (m.time_num, m.time_den))
                .unwrap_or(true);
        if show_ts {
            let ts_lbl = format!("{}/{}", m.time_num, m.time_den);
            let (tw_ts, _) = draw_text(cr, layout, &ts_lbl, &fonts.tech, meta_x, cell.y + 7.0, COL_BRACKET, 0, None, 0.0);
            meta_x += tw_ts as f64 + 6.0;
        }
        if !m.section.is_empty() {
            let sec: String = m.section.chars().take(22).collect();
            draw_text(cr, layout, &sec, &fonts.section, meta_x, cell.y + 7.0, COL_ORANGE, 0, None, 0.0);
        }
        if !unroll && !m.alt_endings.is_empty() {
            let by = cell.y + 14.0;
            cr.set_source_rgba(COL_BRACKET.0, COL_BRACKET.1, COL_BRACKET.2, COL_BRACKET.3);
            cr.set_line_width(1.0);
            cr.move_to(cell.x + 1.0, by + 5.0);
            cr.line_to(cell.x + 1.0, by);
            cr.line_to(cell.x + cell.w - 2.0, by);
            let _ = cr.stroke();
            if m.section.is_empty() {
                let end_lbl = format!(
                    "{}.",
                    m.alt_endings.iter().map(|e| e.to_string()).collect::<Vec<_>>().join(",")
                );
                draw_text(cr, layout, &end_lbl, &fonts.tech, meta_x, cell.y + 7.0, COL_BRACKET, 0, None, 0.0);
            }
        }

        cr.set_source_rgba(COL_STRING.0, COL_STRING.1, COL_STRING.2, COL_STRING.3);
        cr.set_line_width(1.0);
        for s_idx in 0..line_count {
            let sy = (cell.staff_y + s_idx as f64 * spacing).round() + 0.5;
            cr.move_to(cell.x, sy);
            cr.line_to(cell.x + cell.w, sy);
        }
        let _ = cr.stroke();

        cr.set_source_rgba(COL_BARLINE.0, COL_BARLINE.1, COL_BARLINE.2, COL_BARLINE.3);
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
            cr.set_source_rgba(COL_REPEAT_DOT.0, COL_REPEAT_DOT.1, COL_REPEAT_DOT.2, COL_REPEAT_DOT.3);
            cr.set_line_width(2.2);
            cr.move_to(lx, cell.staff_y);
            cr.line_to(lx, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            cr.set_line_width(1.0);
            cr.move_to(lx + 3.5, cell.staff_y);
            cr.line_to(lx + 3.5, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            for dy in [0.33, 0.67] {
                cr.arc(lx + 7.5, cell.staff_y + cell.staff_h * dy, 1.8, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
        }
        if !unroll && m.repeat_end >= 2 {
            cr.set_source_rgba(COL_REPEAT_DOT.0, COL_REPEAT_DOT.1, COL_REPEAT_DOT.2, COL_REPEAT_DOT.3);
            cr.set_line_width(2.2);
            cr.move_to(rx - 0.5, cell.staff_y);
            cr.line_to(rx - 0.5, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            cr.set_line_width(1.0);
            cr.move_to(rx - 4.0, cell.staff_y);
            cr.line_to(rx - 4.0, cell.staff_y + cell.staff_h);
            let _ = cr.stroke();
            for dy in [0.33, 0.67] {
                cr.arc(rx - 8.0, cell.staff_y + cell.staff_h * dy, 1.8, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
            if m.repeat_end > 2 {
                let rl = format!("×{}", m.repeat_end);
                draw_text(cr, layout, &rl, &fonts.tech, rx - 4.0, cell.y + 7.0, COL_REPEAT_DOT, 2, None, 0.0);
            }
        }

        // Variant E: Golden musical repeat signs (||: ... :||) for active/previewed loop
        let is_loop_start = idx_in_row as i32 == loop_start_col;
        let is_loop_end = idx_in_row as i32 == loop_end_col;
        if is_loop_start || is_loop_end || (in_loop && (idx_in_row == 0 || idx_in_row + 1 == row.len())) {
            let sy0 = cell.staff_y;
            let sh = cell.staff_h;
            let dot_y1 = sy0 + sh * 0.34;
            let dot_y2 = sy0 + sh * 0.66;
            let thick_w = 3.2;
            let thin_w = 1.1;
            let dot_r = 2.0;

            if is_loop_start {
                let lx = cell.x;
                cr.set_source_rgba(COL_ORANGE.0, COL_ORANGE.1, COL_ORANGE.2, COL_ORANGE.3);
                cr.rectangle(lx, sy0, thick_w, sh);
                cr.rectangle(lx + thick_w + 2.8, sy0, thin_w, sh);
                let _ = cr.fill();
                let dx = lx + thick_w + 2.8 + thin_w + 3.8 + dot_r;
                cr.arc(dx, dot_y1, dot_r, 0.0, 2.0 * PI);
                let _ = cr.fill();
                cr.arc(dx, dot_y2, dot_r, 0.0, 2.0 * PI);
                let _ = cr.fill();
            } else if in_loop && idx_in_row == 0 {
                cr.set_source_rgba(COL_ORANGE.0, COL_ORANGE.1, COL_ORANGE.2, 0.45);
                cr.set_line_width(1.4);
                cr.set_dash(&[3.0, 3.0], 0.0);
                cr.move_to(cell.x + 0.5, sy0);
                cr.line_to(cell.x + 0.5, sy0 + sh);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }

            if is_loop_end {
                let ex = cell.x + cell.w;
                cr.set_source_rgba(COL_ORANGE.0, COL_ORANGE.1, COL_ORANGE.2, COL_ORANGE.3);
                cr.rectangle(ex - thick_w, sy0, thick_w, sh);
                cr.rectangle(ex - thick_w - 2.8 - thin_w, sy0, thin_w, sh);
                let _ = cr.fill();
                let dx = ex - thick_w - 2.8 - thin_w - 3.8 - dot_r;
                cr.arc(dx, dot_y1, dot_r, 0.0, 2.0 * PI);
                let _ = cr.fill();
                cr.arc(dx, dot_y2, dot_r, 0.0, 2.0 * PI);
                let _ = cr.fill();
            } else if in_loop && idx_in_row + 1 == row.len() {
                cr.set_source_rgba(COL_ORANGE.0, COL_ORANGE.1, COL_ORANGE.2, 0.45);
                cr.set_line_width(1.4);
                cr.set_dash(&[3.0, 3.0], 0.0);
                cr.move_to(cell.x + cell.w - 0.5, sy0);
                cr.line_to(cell.x + cell.w - 0.5, sy0 + sh);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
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
            draw_text(cr, layout, "PM", &fonts.tech, x0, cell.staff_y - 18.0, COL_TECH, 0, None, 0.0);
            if x1 > x0 + 18.0 {
                cr.set_source_rgba(COL_TECH.0, COL_TECH.1, COL_TECH.2, 0.55);
                cr.set_line_width(1.0);
                cr.set_dash(&[2.0, 2.0], 0.0);
                cr.move_to(x0 + 15.0, cell.staff_y - 17.5);
                cr.line_to(x1, cell.staff_y - 17.5);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
        }

        let note_bg = match (is_active, in_loop) {
            (true, true) => (0.28, 0.21, 0.11, 1.0),
            (false, true) => (0.22, 0.18, 0.11, 1.0),
            (true, false) => (0.18, 0.15, 0.11, 1.0),
            (false, false) => BG_ROW_BAND,
        };
        let inner_l = cell.x + if !unroll && m.repeat_start { 14.0 } else { 3.0 };
        let inner_r = cell.x + cell.w - if !unroll && m.repeat_end >= 2 { 14.0 } else { 3.0 };
        let mut prev_note_pos: HashMap<usize, f64> = HashMap::new();

        for bt in &m.beats {
            if bt.rest || bt.notes.is_empty() {
                continue;
            }
            let bx = beat_x(unroll, cell, bt.start_frac, nxt);
            let mut prepared = Vec::with_capacity(bt.notes.len());
            for n in &bt.notes {
                let (s_idx, txt) = if is_fretted {
                    let si = n.string.min(line_count.saturating_sub(1));
                    let t = if n.dead {
                        "x".to_string()
                    } else if let Some(fr) = n.fret {
                        if n.tied || n.ghost { format!("({})", fr) } else { fr.to_string() }
                    } else {
                        continue;
                    };
                    (si, t)
                } else {
                    let si = non_fretted_line(&n.label, n.midi);
                    let t = if !n.label.is_empty() {
                        n.label.clone()
                    } else {
                        n.fret.map(|f| f.to_string()).unwrap_or_else(|| "•".to_string())
                    };
                    (si, t)
                };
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
            let fg_cr = notes_cr.unwrap_or(cr);
            let fg_layout = notes_layout.unwrap_or(layout);
            for (s_idx, ny, txt, n) in prepared {
                let col = if n.tied || n.ghost { COL_NOTE_DIM } else { COL_NOTE };
                let (tw_n, _) = draw_fret_note(cr, fg_cr, fg_layout, &txt, &fonts.fret, nx, ny, col, note_bg, 1.5);
                let half_n = tw_n as f64 / 2.0;
                if is_fretted {
                    if !n.hopo.is_empty() {
                        if let Some(&px) = prev_note_pos.get(&s_idx) {
                            let mid_x = (px + nx) / 2.0;
                            fg_cr.set_source_rgba(COL_ORANGE.0, COL_ORANGE.1, COL_ORANGE.2, 0.8);
                            fg_cr.set_line_width(1.1);
                            fg_cr.move_to(px + 4.5, ny - 6.0);
                            fg_cr.curve_to(mid_x, ny - 11.5, mid_x, ny - 11.5, nx - 4.5, ny - 6.0);
                            let _ = fg_cr.stroke();
                        }
                    }
                    if n.slide && nx + half_n + 2.5 < inner_r {
                        fg_cr.set_source_rgba(COL_TECH.0, COL_TECH.1, COL_TECH.2, COL_TECH.3);
                        fg_cr.set_line_width(1.1);
                        fg_cr.move_to(nx + half_n + 1.5, ny + 3.0);
                        fg_cr.line_to((nx + half_n + 7.0).min(inner_r - 1.0), ny - 3.0);
                        let _ = fg_cr.stroke();
                    }
                    if n.vibrato && nx + half_n + 4.5 < inner_r {
                        draw_text(fg_cr, fg_layout, "~", &fonts.tech, nx + half_n + 1.5, ny - 5.0, COL_TECH, 0, None, 0.0);
                    }
                    if n.bend && nx + half_n + 4.5 < inner_r {
                        draw_text(fg_cr, fg_layout, "b", &fonts.tech, nx + half_n + 1.5, ny - 4.5, COL_ORANGE, 0, None, 0.0);
                    }
                    prev_note_pos.insert(s_idx, nx);
                }
            }
        }
    }
}

impl TabCanvasInner {
    fn staff_metrics(&self) -> (usize, f64, f64, f64) {
        let Some(ref part) = self.part else {
            let sh = (PERC_LINES - 1) as f64 * PERC_SPACING;
            return (PERC_LINES, PERC_SPACING, sh, ROW_TOP_META + sh + ROW_BOTTOM_PAD);
        };
        let (lines, spacing) = if !part.is_fretted || part.is_percussion {
            (PERC_LINES, PERC_SPACING)
        } else {
            let lc = part.string_count.max(1);
            (lc, if lc <= 6 { STRING_SPACING } else { 13.0 })
        };
        let sh = ((lines.saturating_sub(1)) as f64 * spacing).max(spacing);
        (lines, spacing, sh, ROW_TOP_META + sh + ROW_BOTTOM_PAD)
    }

    fn recompute_active(&mut self) {
        if self.slots.is_empty() || self.part.is_none() {
            self.active_slot_idx = None;
            self.active_frac = 0.0;
            self.active_visual_idx = None;
            return;
        }
        let (idx, frac) = locate_time(&self.slots, self.pos);
        self.active_slot_idx = Some(idx);
        self.active_frac = frac;
        self.active_visual_idx = Some(if self.unroll { idx } else { self.slots[idx].measure_idx });
    }

    fn ensure_layout(&mut self, width: i32) {
        let Some(ref part) = self.part else {
            self.cells.clear();
            self.rows.clear();
            self.layout_sig = None;
            self.row_cache.clear();
            return;
        };
        if width <= 20 {
            self.cells.clear();
            self.rows.clear();
            self.layout_sig = None;
            self.row_cache.clear();
            return;
        }
        let sig = LayoutSig {
            part_ptr: Rc::as_ptr(part) as usize,
            slots_len: self.slots.len(),
            unroll: self.unroll,
            width,
        };
        if self.layout_sig == Some(sig) {
            return;
        }
        self.layout_sig = Some(sig);
        self.row_cache.clear();

        let (_, _, staff_h, row_h) = self.staff_metrics();
        let avail_w = (width as f64 - PAD_X * 2.0 - TUNING_GUTTER).max(MIN_MEASURE_W);
        let target_cols = ((avail_w / 220.0) as usize).clamp(1, 8);

        // Collect items with their actual playback duration (seconds) so Playhead velocity is constant
        struct Item {
            vis_idx: usize,
            m_idx: usize,
            bar_num: i32,
            pass_num: i32,
            rep_start: bool,
            rep_end: i32,
            slot_idx: Option<usize>,
            slot_start: f64,
            slot_end: f64,
            dur: f64,
        }
        let mut items: Vec<Item> = Vec::new();
        if self.unroll && !self.slots.is_empty() {
            for s in &self.slots {
                let Some(m) = part.measures.get(s.measure_idx) else {
                    continue;
                };
                let d = (s.end_time - s.start_time).max(0.05);
                items.push(Item {
                    vis_idx: s.slot_idx,
                    m_idx: m.index,
                    bar_num: s.bar_number,
                    pass_num: s.pass_num,
                    rep_start: m.repeat_start,
                    rep_end: m.repeat_end,
                    slot_idx: Some(s.slot_idx),
                    slot_start: s.start_time,
                    slot_end: s.end_time,
                    dur: d,
                });
            }
        } else {
            for m in &part.measures {
                let first_sl = self.slots_by_measure.get(&m.index).and_then(|v| v.first());
                let d = if let Some(s) = first_sl {
                    let span = s.end_time - s.start_time;
                    if span > 0.05 { span } else { s.nominal_duration.max(0.05) }
                } else {
                    let q = (m.time_num as f64 * 4.0) / m.time_den.max(1) as f64;
                    (q * 60.0 / m.tempo_bpm.max(1.0)).max(0.05)
                };
                items.push(Item {
                    vis_idx: m.index,
                    m_idx: m.index,
                    bar_num: m.bar_number,
                    pass_num: first_sl.map(|s| s.pass_num).unwrap_or(1),
                    rep_start: m.repeat_start,
                    rep_end: m.repeat_end,
                    slot_idx: first_sl.map(|s| s.slot_idx),
                    slot_start: first_sl.map(|s| s.start_time).unwrap_or(0.0),
                    slot_end: first_sl.map(|s| s.end_time).unwrap_or(0.0),
                    dur: d,
                });
            }
        }

        let med_dur = if items.is_empty() {
            2.0
        } else {
            let mut durs: Vec<f64> = items.iter().map(|it| it.dur).collect();
            durs.sort_by(|a, b| a.total_cmp(b));
            durs[durs.len() / 2].max(0.1)
        };
        let px_per_sec = avail_w / (target_cols as f64 * med_dur);

        let mut cells = Vec::with_capacity(items.len());
        let mut rows = Vec::new();
        let mut y = PAD_TOP;
        let mut row_idx = 0usize;
        let mut row_w = 0.0f64;
        let mut cur_row: Vec<CellBox> = Vec::new();

        for it in items {
            let w = (it.dur * px_per_sec).clamp(56.0, avail_w);
            if !cur_row.is_empty() && row_w + w > avail_w + 1.0 {
                rows.push(cur_row);
                cur_row = Vec::new();
                row_w = 0.0;
                row_idx += 1;
                y += row_h + ROW_GAP;
            }
            let x = PAD_X + TUNING_GUTTER + row_w;
            let cell = CellBox {
                visual_idx: it.vis_idx,
                measure_idx: it.m_idx,
                bar_number: it.bar_num,
                pass_num: it.pass_num,
                repeat_start: it.rep_start,
                repeat_end: it.rep_end,
                slot_idx: it.slot_idx,
                slot_start: it.slot_start,
                slot_end: it.slot_end,
                x,
                y,
                w,
                h: row_h,
                staff_y: y + ROW_TOP_META,
                staff_h,
                row_idx,
            };
            cells.push(cell);
            cur_row.push(cell);
            row_w += w;
        }
        if !cur_row.is_empty() {
            rows.push(cur_row);
            y += row_h + ROW_GAP;
        }
        self.cells = cells;
        self.rows = rows;
        let total_h = (y - ROW_GAP + PAD_BOTTOM).ceil().max(120.0) as i32;
        if self.area.content_height() != total_h {
            let area = self.area.clone();
            glib::idle_add_local_once(move || {
                if area.content_height() != total_h {
                    area.set_content_height(total_h);
                }
            });
        }
    }

    fn hit_test(&self, x: f64, y: f64) -> Option<CellBox> {
        self.cells
            .iter()
            .copied()
            .find(|c| x >= c.x && x <= c.x + c.w && y >= c.y && y <= c.y + c.h)
    }

    fn scroll_to_active_row(&mut self, force: bool) {
        let Some(ref sw) = self.scroll_win else {
            return;
        };
        let Some(vis) = self.active_visual_idx else {
            return;
        };
        let Some(cell) = self.cells.iter().find(|c| c.visual_idx == vis) else {
            return;
        };
        if !force && self.last_scrolled_row == Some(cell.row_idx) {
            return;
        }
        self.last_scrolled_row = Some(cell.row_idx);
        let vadj = sw.vadjustment();
        let page = vadj.page_size();
        if page <= 0.0 {
            return;
        }
        let target = (cell.y - 36.0).clamp(0.0, (vadj.upper() - page).max(0.0));
        self.programmatic_scroll = true;
        vadj.set_value(target);
        self.programmatic_scroll = false;
    }

fn apply_crisp_font_options(cr: &Context) {
    if let Ok(mut opts) = FontOptions::new() {
        opts.set_antialias(Antialias::Gray);
        opts.set_hint_style(HintStyle::Slight);
        opts.set_hint_metrics(HintMetrics::On);
        cr.set_font_options(&opts);
    }
}

/// Zero-allocation draw path on row cache hits (no part/rows/measure clones).
    pub fn draw(&mut self, cr: &Context, width: i32, height: i32) {
        cr.set_source_rgba(BG_CANVAS.0, BG_CANVAS.1, BG_CANVAS.2, BG_CANVAS.3);
        let _ = cr.paint();

        if self.part.is_none() {
            let layout = create_layout(cr);
            draw_text(cr, &layout, "No tab part selected", &self.fonts.meta, width as f64 / 2.0, height as f64 / 2.0, COL_TUNING, 1, None, 0.0);
            return;
        }
        self.ensure_layout(width);
        if self.rows.is_empty() {
            return;
        }

        let (_cx0, mut vis_top, _cx1, mut vis_bot) = cr.clip_extents().unwrap_or((0.0, 0.0, width as f64, height as f64));
        if let Some(ref sw) = self.scroll_win {
            let va = sw.vadjustment();
            if va.page_size() > 0.0 {
                vis_top = vis_top.max(va.value());
                vis_bot = vis_bot.min(va.value() + va.page_size());
            }
        }
        vis_top -= 36.0;
        vis_bot += 36.0;

        let (line_count, spacing, _, _) = self.staff_metrics();
        let part = self.part.as_deref().unwrap();
        let is_fretted = part.is_fretted && !part.is_percussion;
        let unroll = self.unroll;
        let active_vis = self.active_visual_idx;
        let hover_vis = self.hover_visual_idx;
        let loop_range = if self.bar_pick_mode {
            if let Some((pa, pb)) = self.pending_pick_range {
                let hover_range = hover_vis.and_then(|hv| {
                    self.cells.iter().find(|c| c.visual_idx == hv).and_then(|cell| {
                        if self.unroll && cell.slot_idx.is_some() {
                            Some((cell.slot_start, cell.slot_end))
                        } else {
                            pick_slot_for_measure(&self.slots, cell.measure_idx, self.pos)
                                .map(|sl| (sl.start_time, sl.end_time))
                        }
                    })
                });
                match hover_range {
                    Some((ha, hb)) => Some((pa.min(ha), pb.max(hb))),
                    None => Some((pa, pb)),
                }
            } else {
                self.loop_range
            }
        } else {
            self.loop_range
        };
        let active_frac = self.active_frac;
        let slots_by_measure = &self.slots_by_measure;
        let fonts = &self.fonts;
        let rows = &self.rows;
        let row_cache = &mut self.row_cache;

        let target = cr.target();
        let (ds_x, ds_y) = target.device_scale();
        let m = cr.matrix();
        let mx = (m.xx() * m.xx() + m.yx() * m.yx()).sqrt();
        let my = (m.xy() * m.xy() + m.yy() * m.yy()).sqrt();
        let target_scale = (ds_x * mx).max(ds_y * my);
        let scale = if target.type_() == SurfaceType::Recording {
            target_scale.max(self.area.scale_factor() as f64)
        } else {
            target_scale
        }
        .clamp(1.0, 4.0);
        let scale_centi = (scale * 100.0).round() as i32;

        let (loop_first_vis, loop_last_vis) = if loop_range.is_some() {
            let mut f = None;
            let mut l = None;
            for c in &self.cells {
                if cell_in_loop(unroll, loop_range, slots_by_measure, c) {
                    if f.is_none() {
                        f = Some(c.visual_idx);
                    }
                    l = Some(c.visual_idx);
                }
            }
            (f, l)
        } else {
            (None, None)
        };

        let mut vis_bounds: Option<(usize, usize)> = None;

        for row in rows {
            let first = &row[0];
            if first.y + first.h < vis_top {
                continue;
            }
            if first.y > vis_bot {
                break;
            }
            vis_bounds = match vis_bounds {
                None => Some((first.row_idx, first.row_idx)),
                Some((lo, _)) => Some((lo, first.row_idx)),
            };

            let mut active_col = -1i32;
            let mut hover_col = -1i32;
            let mut loop_mask = 0u32;
            let mut loop_start_col = -1i32;
            let mut loop_end_col = -1i32;
            let mut row_playhead: Option<(CellBox, Option<CellBox>)> = None;
            for (ci, cell) in row.iter().enumerate() {
                if Some(cell.visual_idx) == active_vis {
                    active_col = ci as i32;
                    row_playhead = Some((*cell, row.get(ci + 1).copied()));
                }
                if Some(cell.visual_idx) == hover_vis {
                    hover_col = ci as i32;
                }
                if cell_in_loop(unroll, loop_range, slots_by_measure, cell) && ci < 32 {
                    loop_mask |= 1u32 << ci;
                }
                if Some(cell.visual_idx) == loop_first_vis {
                    loop_start_col = ci as i32;
                }
                if Some(cell.visual_idx) == loop_last_vis {
                    loop_end_col = ci as i32;
                }
            }
            let row_origin_y = (first.y - 2.0).floor();
            let surf_h = (first.h + 6.0).ceil().max(1.0) as i32;
            let row_sig = RowSig {
                width,
                surf_h,
                scale_centi,
                active_col,
                hover_col,
                loop_mask,
                loop_start_col,
                loop_end_col,
            };

            let cache_hit = row_cache
                .get(&first.row_idx)
                .map(|c| c.sig == row_sig && (active_col < 0 || c.notes.is_some()))
                .unwrap_or(false);
            if !cache_hit {
                let phys_w = ((width as f64) * scale).ceil().max(1.0) as i32;
                let phys_h = ((surf_h as f64) * scale).ceil().max(1.0) as i32;
                let rsurf = ImageSurface::create(Format::ARgb32, phys_w, phys_h).unwrap();
                rsurf.set_device_scale(scale, scale);
                let nsurf = if active_col >= 0 {
                    let ns = ImageSurface::create(Format::ARgb32, phys_w, phys_h).unwrap();
                    ns.set_device_scale(scale, scale);
                    Some(ns)
                } else {
                    None
                };
                {
                    let rcr = Context::new(&rsurf).unwrap();
                    Self::apply_crisp_font_options(&rcr);
                    rcr.set_source_rgba(BG_CANVAS.0, BG_CANVAS.1, BG_CANVAS.2, BG_CANVAS.3);
                    let _ = rcr.paint();
                    rcr.translate(0.0, -row_origin_y);
                    let rlayout = create_layout(&rcr);
                    if let Some(ref ns) = nsurf {
                        let ncr = Context::new(ns).unwrap();
                        Self::apply_crisp_font_options(&ncr);
                        ncr.translate(0.0, -row_origin_y);
                        let nlayout = create_layout(&ncr);
                        draw_row_static(
                            &rcr,
                            &rlayout,
                            Some(&ncr),
                            Some(&nlayout),
                            fonts,
                            part,
                            row,
                            line_count,
                            spacing,
                            is_fretted,
                            unroll,
                            active_col,
                            hover_col,
                            loop_mask,
                            loop_start_col,
                            loop_end_col,
                        );
                    } else {
                        draw_row_static(
                            &rcr,
                            &rlayout,
                            None,
                            None,
                            fonts,
                            part,
                            row,
                            line_count,
                            spacing,
                            is_fretted,
                            unroll,
                            active_col,
                            hover_col,
                            loop_mask,
                            loop_start_col,
                            loop_end_col,
                        );
                    }
                }
                rsurf.flush();
                if let Some(ref ns) = nsurf {
                    ns.flush();
                }
                row_cache.insert(first.row_idx, CachedRow { sig: row_sig, bg: rsurf, notes: nsurf });
            }
            if let Some(cached) = row_cache.get(&first.row_idx) {
                let _ = cr.set_source_surface(&cached.bg, 0.0, row_origin_y);
                let _ = cr.paint();
                if let Some((a_cell, n_cell)) = row_playhead {
                    let px = playhead_x(unroll, &a_cell, active_frac, n_cell.as_ref());
                    let y0 = a_cell.staff_y - BAND_PAD;
                    let bar_h = a_cell.staff_h + BAND_PAD * 2.0;
                    draw_playhead(cr, px, y0, bar_h);
                }
                if let Some(ref ns) = cached.notes {
                    let _ = cr.set_source_surface(ns, 0.0, row_origin_y);
                    let _ = cr.paint();
                }
            }
        }

        if row_cache.len() > 16 {
            let center = vis_bounds
                .map(|(lo, hi)| (lo + hi) as f64 / 2.0)
                .unwrap_or(0.0);
            let mut keys: Vec<usize> = row_cache.keys().copied().collect();
            keys.sort_by(|a, b| (*a as f64 - center).abs().total_cmp(&(*b as f64 - center).abs()));
            let keep: HashSet<usize> = keys.into_iter().take(12).collect();
            row_cache.retain(|k, _| keep.contains(k));
        }
    }
}

impl TabCanvas {
    pub fn new(on_seek: impl Fn(f64) + 'static, on_follow_changed: impl Fn(bool) + 'static) -> Self {
        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_content_height(240);

        let inner = Rc::new(RefCell::new(TabCanvasInner {
            area: area.clone(),
            scroll_win: None,
            part: None,
            slots: Vec::new(),
            slots_by_measure: HashMap::new(),
            unroll: false,
            pos: 0.0,
            loop_range: None,
            active_slot_idx: None,
            active_frac: 0.0,
            active_visual_idx: None,
            hover_visual_idx: None,
            auto_follow: true,
            last_scrolled_row: None,
            programmatic_scroll: false,
            cells: Vec::new(),
            rows: Vec::new(),
            layout_sig: None,
            row_cache: HashMap::new(),
            fonts: RowFonts {
                fret: FontDescription::from_string("monospace bold 10"),
                tuning: FontDescription::from_string("monospace bold 9"),
                meta: FontDescription::from_string("monospace 8.5"),
                section: FontDescription::from_string("sans bold 8.5"),
                tech: FontDescription::from_string("monospace bold 7.5"),
            },
            bar_pick_mode: false,
            pending_pick_range: None,
            on_bar_pick: None,
            on_seek: Some(Rc::new(on_seek)),
            on_follow_changed: Some(Rc::new(on_follow_changed)),
        }));

        let d_inner = inner.clone();
        area.set_draw_func(move |_a, cr, w, h| {
            d_inner.borrow_mut().draw(cr, w, h);
        });

        let click = GestureClick::new();
        click.set_button(1);
        let c_inner = inner.clone();
        click.connect_pressed(move |_g, _n, x, y| {
            let pick_evt = {
                let st = c_inner.borrow();
                if st.bar_pick_mode {
                    let hit = st.hit_test(x, y);
                    hit.and_then(|cell| {
                        let (st_t, en_t) = if st.unroll && cell.slot_idx.is_some() {
                            (cell.slot_start, cell.slot_end)
                        } else if let Some(sl) = pick_slot_for_measure(&st.slots, cell.measure_idx, st.pos) {
                            (sl.start_time, sl.end_time)
                        } else {
                            return None;
                        };
                        Some((cell.bar_number, st_t, en_t, st.on_bar_pick.clone()))
                    })
                } else {
                    None
                }
            };
            if let Some((bar_num, st_t, en_t, cb_opt)) = pick_evt {
                if let Some(cb) = cb_opt {
                    cb(bar_num, st_t, en_t);
                }
                return;
            }
            if c_inner.borrow().bar_pick_mode {
                return;
            }
            let (seek_target, on_seek, on_follow) = {
                let mut st = c_inner.borrow_mut();
                let Some(cell) = st.hit_test(x, y) else {
                    return;
                };
                let (st_t, en_t) = if st.unroll && cell.slot_idx.is_some() {
                    (cell.slot_start, cell.slot_end)
                } else if let Some(sl) = pick_slot_for_measure(&st.slots, cell.measure_idx, st.pos) {
                    (sl.start_time, sl.end_time)
                } else {
                    return;
                };
                let row = &st.rows[cell.row_idx];
                let idx_r = row.iter().position(|c| c.visual_idx == cell.visual_idx).unwrap_or(0);
                let nxt = row.get(idx_r + 1);
                let (x0, x1) = bar_x_span(st.unroll, &cell, nxt);
                let frac = ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 0.999);
                let target = (st_t + frac * (en_t - st_t).max(0.0)).max(0.0);
                st.auto_follow = true;
                st.last_scrolled_row = None;
                (target, st.on_seek.clone(), st.on_follow_changed.clone())
            };
            if let Some(cb) = on_follow {
                cb(true);
            }
            if let Some(cb) = on_seek {
                cb(seek_target);
            }
        });
        area.add_controller(click);

        let motion = EventControllerMotion::new();
        let m_inner = inner.clone();
        motion.connect_motion(move |_c, x, y| {
            let mut st = m_inner.borrow_mut();
            let nh = st.hit_test(x, y).map(|c| c.visual_idx);
            if nh != st.hover_visual_idx {
                st.hover_visual_idx = nh;
                st.area.queue_draw();
            }
        });
        let l_inner = inner.clone();
        motion.connect_leave(move |_c| {
            let mut st = l_inner.borrow_mut();
            if st.hover_visual_idx.is_some() {
                st.hover_visual_idx = None;
                st.area.queue_draw();
            }
        });
        area.add_controller(motion);

        Self { inner }
    }

    pub fn widget(&self) -> DrawingArea {
        self.inner.borrow().area.clone()
    }

    pub fn attach_scroll_window(&self, sw: &ScrolledWindow) {
        self.inner.borrow_mut().scroll_win = Some(sw.clone());
        let wheel = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(PropagationPhase::Capture);
        let w_inner = self.inner.clone();
        wheel.connect_scroll(move |_c, _dx, dy| {
            if dy.abs() > 0.0 {
                let cb = {
                    let mut st = w_inner.borrow_mut();
                    if st.auto_follow {
                        st.auto_follow = false;
                        st.on_follow_changed.clone()
                    } else {
                        None
                    }
                };
                if let Some(f) = cb {
                    f(false);
                }
            }
            glib::Propagation::Proceed
        });
        sw.add_controller(wheel);

        let sw_c = sw.clone();
        let v_inner = self.inner.clone();
        sw.vadjustment().connect_value_changed(move |_adj| {
            let cb = {
                let Ok(mut st) = v_inner.try_borrow_mut() else {
                    return;
                };
                if st.programmatic_scroll {
                    return;
                }
                if sw_c.is_mapped() && st.auto_follow && sw_c.state_flags().contains(StateFlags::ACTIVE) {
                    st.auto_follow = false;
                    st.on_follow_changed.clone()
                } else {
                    None
                }
            };
            if let Some(f) = cb {
                f(false);
            }
        });
    }

    pub fn set_data(&self, part: Option<TabPart>, slots: Vec<PlaybackSlot>, unroll: bool) {
        let mut st = self.inner.borrow_mut();
        st.part = part.map(Rc::new);
        let mut by_m: HashMap<usize, Vec<PlaybackSlot>> = HashMap::new();
        for s in &slots {
            by_m.entry(s.measure_idx).or_default().push(s.clone());
        }
        st.slots = slots;
        st.slots_by_measure = by_m;
        st.unroll = unroll;
        st.layout_sig = None;
        st.row_cache.clear();
        st.hover_visual_idx = None;
        st.last_scrolled_row = None;
        st.recompute_active();
        if st.part.is_some() {
            let w = st.area.width();
            if w > 20 {
                st.ensure_layout(w);
            } else if st.area.content_height() < 240 {
                st.area.set_content_height(240);
            }
        }
        st.area.queue_resize();
        st.area.queue_draw();
    }

    pub fn set_state(&self, pos: f64, loop_range: Option<(f64, f64)>) {
        let mut st = self.inner.borrow_mut();
        st.pos = pos;
        st.loop_range = loop_range;
        let old_vis = st.active_visual_idx;
        st.recompute_active();
        if st.auto_follow && st.active_visual_idx.is_some() && (old_vis != st.active_visual_idx || st.last_scrolled_row.is_none()) {
            st.scroll_to_active_row(false);
        }
        st.area.queue_draw();
    }

    pub fn set_auto_follow(&self, enabled: bool) {
        let cb = {
            let mut st = self.inner.borrow_mut();
            let changed = st.auto_follow != enabled;
            st.auto_follow = enabled;
            if enabled {
                st.last_scrolled_row = None;
                st.scroll_to_active_row(true);
            }
            st.area.queue_draw();
            if changed { st.on_follow_changed.clone() } else { None }
        };
        if let Some(f) = cb {
            f(enabled);
        }
    }

    pub fn get_auto_follow(&self) -> bool {
        self.inner.borrow().auto_follow
    }

    pub fn get_active_slot(&self) -> Option<PlaybackSlot> {
        let st = self.inner.borrow();
        st.active_slot_idx.and_then(|i| st.slots.get(i).cloned())
    }

    pub fn set_bar_pick_handler(&self, cb: impl Fn(i32, f64, f64) + 'static) {
        self.inner.borrow_mut().on_bar_pick = Some(Rc::new(cb));
    }

    pub fn set_bar_pick_mode(&self, active: bool, pending_start: Option<(f64, f64)>) {
        let mut st = self.inner.borrow_mut();
        st.bar_pick_mode = active;
        st.pending_pick_range = pending_start;
        st.area.set_cursor_from_name(Some(if active { "crosshair" } else { "default" }));
        st.area.queue_draw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gp_parser;
    use std::path::Path;
    use std::time::Instant;

    #[test]
    fn test_uniform_3_bar_layout_and_cache_bench() {
        let p = Path::new("/home/mito/Downloads/Tool - Pneuma.gp5");
        if !p.is_file() {
            return;
        }
        gtk4::init().unwrap();
        let sc = gp_parser::parse_tab_file(p).unwrap();
        let slots = gp_parser::compute_slot_timings(&gp_parser::build_playback_slots(&sc), &[], 0.78);
        let bass = sc.parts.iter().find(|pt| pt.name.to_ascii_lowercase().contains("bass")).unwrap().clone();

        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(bass), slots, false);
        tc.inner.borrow_mut().ensure_layout(782);

        {
            let st = tc.inner.borrow();
            // Verify constant Playhead velocity (px/sec) across 4/4 (bar 50), 7/4 (bar 52), and 5/8 (bar 53)
            let speed = |bar_num: i32| -> f64 {
                let c = st.cells.iter().find(|c| c.bar_number == bar_num).unwrap();
                c.w / (c.slot_end - c.slot_start)
            };
            let v50 = speed(50);
            let v52 = speed(52);
            let v53 = speed(53);
            println!("Playhead px/s: bar50(4/4)={:.2} bar52(7/4)={:.2} bar53(5/8)={:.2}", v50, v52, v53);
            assert!((v50 - v52).abs() / v50 < 0.005);
            assert!((v50 - v53).abs() / v50 < 0.005);
            for r in &st.rows {
                let rw: f64 = r.iter().map(|c| c.w).sum();
                assert!(rw <= 782.0 - PAD_X * 2.0 - TUNING_GUTTER + 1.5);
            }
        }

        let surf = ImageSurface::create(Format::ARgb32, 782, 340).unwrap();
        let cr = Context::new(&surf).unwrap();
        tc.set_state(120.0, None);
        let scroll_y = {
            let st = tc.inner.borrow();
            let ac = st.cells.iter().find(|c| Some(c.visual_idx) == st.active_visual_idx).unwrap();
            (ac.y - 36.0).max(0.0)
        };
        let draw_at = |t: f64| {
            tc.set_state(t, None);
            let _ = cr.save();
            cr.translate(0.0, -scroll_y);
            cr.rectangle(0.0, scroll_y, 782.0, 340.0);
            cr.clip();
            tc.inner.borrow_mut().draw(&cr, 782, (scroll_y + 420.0) as i32);
            let _ = cr.restore();
            surf.flush();
        };
        for i in 0..10 {
            draw_at(120.0 + i as f64 / 160.0);
        }
        let mut times = Vec::with_capacity(320);
        for i in 0..320 {
            let t0 = Instant::now();
            draw_at(120.0 + i as f64 / 160.0);
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(|a, b| a.total_cmp(b));
        let avg = times.iter().sum::<f64>() / times.len() as f64;
        let p95 = times[(times.len() as f64 * 0.95) as usize];
        let p99 = times[(times.len() as f64 * 0.99) as usize];
        let mx = *times.last().unwrap();
        println!(
            "Rust TabCanvas ZERO-ALLOC (per-row cache, 5 dense rows @ 160 Hz): avg={:.4} ms p95={:.4} ms p99={:.4} ms max={:.4} ms ({:.2}% of 1 core, ~{:.0} FPS)",
            avg, p95, p99, mx, avg / 6.25 * 100.0, 1000.0 / avg
        );
        assert!(avg < 0.25);

        // Verify 2.0x HiDPI row-cache rasterization on the same GTK test thread
        let hsurf = ImageSurface::create(Format::ARgb32, 1600, 680).unwrap();
        hsurf.set_device_scale(2.0, 2.0);
        let hcr = Context::new(&hsurf).unwrap();
        hcr.rectangle(0.0, 0.0, 800.0, 340.0);
        hcr.clip();
        tc.inner.borrow_mut().draw(&hcr, 800, 340);
        let st = tc.inner.borrow();
        let any_row = st.row_cache.values().next().expect("hidpi row cached");
        assert_eq!(any_row.bg.width(), 1600);
        assert_eq!(any_row.bg.device_scale(), (2.0, 2.0));
        assert_eq!(any_row.sig.scale_centi, 200);
        drop(st);

        // Verify bar-pick mode state toggle & cursor
        tc.set_bar_pick_mode(true, Some((10.0, 12.0)));
        assert!(tc.inner.borrow().bar_pick_mode);
        assert_eq!(tc.inner.borrow().pending_pick_range, Some((10.0, 12.0)));
        tc.set_bar_pick_mode(false, None);
        assert!(!tc.inner.borrow().bar_pick_mode);
    }
}
