use crate::gp_parser::{
    PlaybackSlot, RetuneNoteStatus, TabPart, locate_time, pick_slot_for_measure,
    transpose_tuning_labels,
};
use crate::metronome::metric_beats_per_bar;
use crate::retune::format_note_with_octave;
use crate::theme::{ThemeColor, ThemePalette};
use crate::ui::kit::cairo_set_color;
use gtk4::cairo::{
    Antialias, Context, FontOptions, Format, HintMetrics, HintStyle, ImageSurface, SurfaceType,
};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    DrawingArea, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags,
    GestureClick, GestureDrag, PropagationPhase, ScrolledWindow, StateFlags,
};
use pangocairo::functions::{create_layout, show_layout};
use pangocairo::pango::{FontDescription, Layout};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::rc::Rc;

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
const MIN_NOTE_GAP_PX: f64 = 1.5;
const LOOP_TOL: f64 = 0.02;
const FNV_OFFSET: u64 = 0xcbf29ce484222325;

#[derive(Clone, Debug, PartialEq)]
struct BeatSpan {
    nx: f64,
    half_box: f64,
    string_mask: u64,
}

fn group_overlapping_beats(spans: &[BeatSpan]) -> Vec<std::ops::Range<usize>> {
    let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, sp) in spans.iter().enumerate() {
        if let Some(last) = groups.last_mut() {
            let prev = &spans[last.end - 1];
            let shares_string = (prev.string_mask & sp.string_mask) != 0;
            let collides = sp.nx - sp.half_box < prev.nx + prev.half_box + MIN_NOTE_GAP_PX;
            if shares_string && collides {
                last.end = i + 1;
                continue;
            }
        }
        groups.push(i..i + 1);
    }
    groups
}

/// Safe left-to-right HOPO slur endpoints guaranteeing `sx < ex` so close notes
/// never invert into a backward Bezier loop.
fn hopo_arc_endpoints(
    prev_x: f64,
    prev_half_w: f64,
    curr_x: f64,
    curr_half_w: f64,
) -> Option<(f64, f64)> {
    if curr_x <= prev_x + 1.0 {
        return None;
    }
    let sx = prev_x + (prev_half_w * 0.7).min(4.5);
    let ex = curr_x - (curr_half_w * 0.7).min(4.5);
    if ex - sx >= 3.0 {
        Some((sx, ex))
    } else {
        let mid = (prev_x + curr_x) * 0.5;
        let half = ((curr_x - prev_x) * 0.35).max(1.5);
        Some((mid - half, mid + half))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CalloutTokenColor {
    Normal,
    Dim,
    OutOfRange,
    OctaveFolded,
    DegradedBend,
}

#[derive(Clone, Debug)]
struct CalloutToken {
    label: String,
    color_kind: CalloutTokenColor,
    hopo_from_prev: bool,
    start_frac: f64,
    end_frac: f64,
    tx: f64,
    tw: f64,
}

#[derive(Clone, Debug)]
struct RowCallout {
    visual_idx: usize,
    pill_y: f64,
    pill_h: f64,
    tokens: Vec<CalloutToken>,
}

pub use crate::tabs_session::BeatPick;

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

/// Visual **Re-Tuning** state supplied to [`TabCanvas`] for gutter coloring,
/// cache invalidation, and Record Mode `effective_transpose_override = Some(0)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabRetuneVisualState {
    pub active: bool,
    pub target_tuning_midi: Vec<i32>,
    pub fold_octaves: bool,
    pub effective_transpose_override: Option<i32>,
}

fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn retune_state_hash(state: &TabRetuneVisualState, effective_transpose: i32) -> u64 {
    let mut h = FNV_OFFSET;
    h = fnv1a_update(h, &[state.active as u8, state.fold_octaves as u8]);
    h = fnv1a_update(h, &effective_transpose.to_le_bytes());
    for &m in &state.target_tuning_midi {
        h = fnv1a_update(h, &m.to_le_bytes());
    }
    h
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowSig {
    width: i32,
    surf_h: i32,
    scale_centi: i32,
    theme_gen: u64,
    hover_col: i32,
    hover_beat: i32,
    pick_mode: bool,
    looper_enabled: bool,
    active_loop_mask: u32,
    active_loops_hash: u64,
    inactive_loops_hash: u64,
    transpose: i32,
    retune_active: bool,
    retune_hash: u64,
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
    notes: ImageSurface,
    callouts: Vec<RowCallout>,
}

struct TabCanvasInner {
    area: DrawingArea,
    scroll_win: Option<ScrolledWindow>,
    palette: ThemePalette,
    part: Option<Rc<TabPart>>,
    slots: Vec<PlaybackSlot>,
    slots_by_measure: HashMap<usize, Vec<PlaybackSlot>>,
    unroll: bool,
    pos: f64,
    saved_loops: Vec<(f64, f64)>,
    active_loop_idx: Option<usize>,
    looper_enabled: bool,
    transpose: i32,
    retune_state: TabRetuneVisualState,
    active_slot_idx: Option<usize>,
    active_frac: f64,
    active_visual_idx: Option<usize>,
    hover_visual_idx: Option<usize>,
    hover_beat: Option<usize>,
    hover_note_diag: Option<(f64, f64, ThemeColor, String)>,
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
    dragging_playhead: bool,
    drag_start_x: f64,
    drag_start_y: f64,
    drag_target: Option<f64>,
    on_drag_preview: Option<Rc<dyn Fn(Option<f64>)>>,
    on_beat_pick: Option<Rc<dyn Fn(BeatPick)>>,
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

fn measure_text(layout: &Layout, text: &str, font: &FontDescription) -> (i32, i32) {
    layout.set_font_description(Some(font));
    layout.set_text(text);
    layout.pixel_size()
}

#[allow(clippy::too_many_arguments)] // mechanical cairo text drawing helper
fn draw_text(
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

#[inline]
fn cell_pad_l(unroll: bool, cell: &CellBox) -> f64 {
    if !unroll && cell.repeat_start {
        18.0
    } else {
        12.0
    }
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
    let rm = if !unroll && cell.repeat_end >= 2 {
        14.0
    } else {
        8.0
    };
    x.min(cell.x + cell.w - rm)
}

#[inline]
fn playhead_x(unroll: bool, cell: &CellBox, frac: f64, next: Option<&CellBox>) -> f64 {
    let (x0, x1) = bar_x_span(unroll, cell, next);
    x0 + frac.clamp(0.0, 1.0) * (x1 - x0)
}

#[inline]
fn clamped_playhead_x(unroll: bool, cell: &CellBox, frac: f64, next: Option<&CellBox>) -> f64 {
    let (x0, x1) = bar_x_span(unroll, cell, next);
    (x0 + frac.clamp(0.0, 1.0) * (x1 - x0)).clamp(cell.x + 1.0, x1)
}

fn cell_metric_beats(part: &TabPart, cell: &CellBox) -> usize {
    let Some(m) = part.measures.get(cell.measure_idx) else {
        return 4;
    };
    let beat_q = (m.time_num as f64 * 4.0) / m.time_den.max(1) as f64;
    metric_beats_per_bar(m.time_num, m.time_den, beat_q)
}

#[inline]
fn cell_beat_span_x(
    unroll: bool,
    cell: &CellBox,
    beat_idx: usize,
    bpb: usize,
    next: Option<&CellBox>,
) -> (f64, f64) {
    let bpb = bpb.max(1);
    let b = beat_idx.min(bpb - 1);
    let x_min = cell.x;
    let x_max = cell.x + cell.w;
    let bx0 = if b == 0 {
        x_min
    } else {
        playhead_x(unroll, cell, b as f64 / bpb as f64, next).clamp(x_min, x_max)
    };
    let bx1 = if b + 1 == bpb {
        x_max
    } else {
        playhead_x(unroll, cell, (b + 1) as f64 / bpb as f64, next).clamp(x_min, x_max)
    };
    (bx0, bx1.max(bx0))
}

#[inline]
fn cell_beat_time_span(slot_st: f64, slot_en: f64, beat_idx: usize, bpb: usize) -> (f64, f64) {
    let bpb = bpb.max(1);
    let b = beat_idx.min(bpb - 1);
    let dur = (slot_en - slot_st).max(0.0);
    let beat_st = slot_st + (b as f64 / bpb as f64) * dur;
    let beat_en = if b + 1 == bpb {
        slot_en
    } else {
        slot_st + ((b + 1) as f64 / bpb as f64) * dur
    };
    (beat_st, beat_en)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CellLoopSpan {
    start_frac: f64,
    end_frac: f64,
    is_start: bool,
    is_end: bool,
}

fn cell_loop_span(
    unroll: bool,
    la: f64,
    lb: f64,
    slots_by_measure: &HashMap<usize, Vec<PlaybackSlot>>,
    cell: &CellBox,
) -> Option<CellLoopSpan> {
    if lb <= la + LOOP_TOL {
        return None;
    }
    let (first_st, first_en, last_st, last_en) = if unroll && cell.slot_idx.is_some() {
        if cell.slot_end > la + LOOP_TOL && cell.slot_start < lb - LOOP_TOL {
            (
                cell.slot_start,
                cell.slot_end,
                cell.slot_start,
                cell.slot_end,
            )
        } else {
            return None;
        }
    } else {
        let list = slots_by_measure.get(&cell.measure_idx)?;
        let first = list
            .iter()
            .find(|s| s.end_time > la + LOOP_TOL && s.start_time < lb - LOOP_TOL)?;
        let last = list
            .iter()
            .rev()
            .find(|s| s.end_time > la + LOOP_TOL && s.start_time < lb - LOOP_TOL)
            .unwrap_or(first);
        (
            first.start_time,
            first.end_time,
            last.start_time,
            last.end_time,
        )
    };
    let first_dur = (first_en - first_st).max(1e-6);
    let last_dur = (last_en - last_st).max(1e-6);
    let is_start = la >= first_st - LOOP_TOL;
    let is_end = lb <= last_en + LOOP_TOL;
    let start_frac = if la <= first_st + LOOP_TOL {
        0.0
    } else {
        ((la - first_st) / first_dur).clamp(0.0, 1.0)
    };
    let end_frac = if lb >= last_en - LOOP_TOL {
        1.0
    } else {
        ((lb - last_st) / last_dur).clamp(0.0, 1.0)
    };
    Some(CellLoopSpan {
        start_frac,
        end_frac,
        is_start,
        is_end,
    })
}

#[inline]
fn loop_boundary_x(
    unroll: bool,
    cell: &CellBox,
    frac: f64,
    is_end: bool,
    next: Option<&CellBox>,
) -> f64 {
    if !is_end && frac <= 0.001 {
        cell.x + 0.5
    } else if is_end && frac >= 0.999 {
        cell.x + cell.w - 0.5
    } else {
        playhead_x(unroll, cell, frac, next).clamp(cell.x + 0.5, cell.x + cell.w - 0.5)
    }
}

#[inline]
fn fnv_mix(mut h: u64, val: u64) -> u64 {
    h ^= val;
    h.wrapping_mul(0x100000001b3)
}

fn row_loop_span_hash(
    mut h: u64,
    row: &[CellBox],
    unroll: bool,
    slots_by_measure: &HashMap<usize, Vec<PlaybackSlot>>,
    la: f64,
    lb: f64,
) -> u64 {
    for (ci, cell) in row.iter().enumerate() {
        if let Some(span) = cell_loop_span(unroll, la, lb, slots_by_measure, cell) {
            h = fnv_mix(h, ci as u64 + 1);
            h = fnv_mix(h, (span.is_start as u64) | ((span.is_end as u64) << 1));
            h = fnv_mix(h, (span.start_frac * 10_000.0).round() as u64);
            h = fnv_mix(h, (span.end_frac * 10_000.0).round() as u64);
        }
    }
    h
}

#[derive(Clone, Copy)]
struct RowLoopView<'a> {
    saved_loops: &'a [(f64, f64)],
    active_loop_idx: Option<usize>,
    show_saved_loops: bool,
    active_loop_range: Option<(f64, f64)>,
}

#[derive(Clone, Copy)]
struct RepeatSignStyle {
    color: ThemeColor,
    alpha: f64,
    wrap_alpha: f64,
}

fn draw_loop_repeat_signs(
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

fn draw_rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

#[allow(clippy::too_many_arguments)] // mechanical cairo fret-note drawing helper
fn draw_fret_note(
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

fn draw_playhead(cr: &Context, px: f64, y0: f64, bar_h: f64, pal: &ThemePalette) {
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
fn draw_row_static(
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

impl TabCanvasInner {
    fn staff_metrics(&self) -> (usize, f64, f64, f64) {
        let Some(ref part) = self.part else {
            let sh = (PERC_LINES - 1) as f64 * PERC_SPACING;
            return (
                PERC_LINES,
                PERC_SPACING,
                sh,
                ROW_TOP_META + sh + ROW_BOTTOM_PAD,
            );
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
        self.active_visual_idx = Some(if self.unroll {
            idx
        } else {
            self.slots[idx].measure_idx
        });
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
                    if span > 0.05 {
                        span
                    } else {
                        s.nominal_duration.max(0.05)
                    }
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

    fn active_playhead_geom(&self) -> Option<(f64, f64, f64)> {
        let vis = self.active_visual_idx?;
        let cell = self.cells.iter().copied().find(|c| c.visual_idx == vis)?;
        let row = self.rows.get(cell.row_idx)?;
        let idx_r = row.iter().position(|c| c.visual_idx == vis)?;
        let nxt = row.get(idx_r + 1);
        let px = clamped_playhead_x(self.unroll, &cell, self.active_frac, nxt);
        let y0 = cell.staff_y - BAND_PAD;
        let bar_h = cell.staff_h + BAND_PAD * 2.0;
        Some((px, y0, bar_h))
    }

    fn is_near_playhead(&self, x: f64, y: f64) -> bool {
        let Some((px, y0, bar_h)) = self.active_playhead_geom() else {
            return false;
        };
        (x - px).abs() <= 8.0 && y >= y0 - 6.0 && y <= y0 + bar_h + 4.0
    }

    fn cell_at_or_nearest(&self, x: f64, y: f64, snap_nearest: bool) -> Option<CellBox> {
        if let Some(cell) = self.hit_test(x, y) {
            return Some(cell);
        }
        if !snap_nearest {
            return None;
        }
        let row = self.rows.iter().filter(|r| !r.is_empty()).min_by(|a, b| {
            let da = {
                let top = a[0].y;
                let bot = a[0].y + a[0].h;
                if y >= top && y <= bot {
                    0.0
                } else {
                    (top - y).max(y - bot)
                }
            };
            let db = {
                let top = b[0].y;
                let bot = b[0].y + b[0].h;
                if y >= top && y <= bot {
                    0.0
                } else {
                    (top - y).max(y - bot)
                }
            };
            da.total_cmp(&db)
        })?;
        let first = row.first()?;
        let last = row.last()?;
        let clamped_x = x.clamp(first.x, last.x + last.w);
        row.iter()
            .copied()
            .find(|c| clamped_x >= c.x && clamped_x <= c.x + c.w)
            .or(Some(*last))
    }

    fn time_at_point(&self, x: f64, y: f64, snap_nearest: bool) -> Option<f64> {
        let cell = self.cell_at_or_nearest(x, y, snap_nearest)?;
        let (st_t, en_t) = if self.unroll && cell.slot_idx.is_some() {
            (cell.slot_start, cell.slot_end)
        } else {
            let sl = pick_slot_for_measure(&self.slots, cell.measure_idx, self.pos)?;
            (sl.start_time, sl.end_time)
        };
        let row = self.rows.get(cell.row_idx)?;
        let idx_r = row
            .iter()
            .position(|c| c.visual_idx == cell.visual_idx)
            .unwrap_or(0);
        let nxt = row.get(idx_r + 1);
        let (x0, x1) = bar_x_span(self.unroll, &cell, nxt);
        let frac = ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 0.999);
        Some((st_t + frac * (en_t - st_t).max(0.0)).max(0.0))
    }

    fn update_cursor(&self, x: Option<f64>, y: Option<f64>) {
        let name = if self.bar_pick_mode {
            "crosshair"
        } else if self.dragging_playhead {
            "grabbing"
        } else if let (Some(x), Some(y)) = (x, y)
            && self.is_near_playhead(x, y)
        {
            "grab"
        } else {
            "default"
        };
        self.area.set_cursor_from_name(Some(name));
    }

    fn hit_test_beat_idx(&self, cell: &CellBox, x: f64) -> Option<(usize, usize)> {
        let part = self.part.as_deref()?;
        let bpb = cell_metric_beats(part, cell);
        let row = self.rows.get(cell.row_idx)?;
        let idx_r = row
            .iter()
            .position(|c| c.visual_idx == cell.visual_idx)
            .unwrap_or(0);
        let nxt = row.get(idx_r + 1);
        let mut beat_idx = bpb - 1;
        for b in 0..bpb {
            let (_, bx1) = cell_beat_span_x(self.unroll, cell, b, bpb, nxt);
            if x < bx1 {
                beat_idx = b;
                break;
            }
        }
        Some((beat_idx, bpb))
    }

    fn hit_test_beat_inner(&self, x: f64, y: f64) -> Option<BeatPick> {
        let cell = self.hit_test(x, y)?;
        let (slot_st, slot_en, pass_num) = if self.unroll && cell.slot_idx.is_some() {
            (cell.slot_start, cell.slot_end, cell.pass_num)
        } else {
            let sl = pick_slot_for_measure(&self.slots, cell.measure_idx, self.pos)?;
            (sl.start_time, sl.end_time, sl.pass_num)
        };
        let (beat_idx, bpb) = self.hit_test_beat_idx(&cell, x)?;
        let (start_t, end_t) = cell_beat_time_span(slot_st, slot_en, beat_idx, bpb);
        Some(BeatPick {
            bar_number: cell.bar_number,
            pass_num,
            beat: beat_idx + 1,
            beats_in_bar: bpb,
            start_t,
            end_t,
        })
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
        let pal = self.palette.clone();
        cairo_set_color(cr, pal.tab_bg, 1.0);
        let _ = cr.paint();

        if self.part.is_none() {
            let layout = create_layout(cr);
            draw_text(
                cr,
                &layout,
                "No tab part selected",
                &self.fonts.meta,
                width as f64 / 2.0,
                height as f64 / 2.0,
                pal.tab_gutter,
                1.0,
                1,
                None,
                0.0,
            );
            return;
        }
        self.ensure_layout(width);
        if self.rows.is_empty() {
            return;
        }

        let (_cx0, mut vis_top, _cx1, mut vis_bot) =
            cr.clip_extents()
                .unwrap_or((0.0, 0.0, width as f64, height as f64));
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
        let pick_mode = self.bar_pick_mode;
        let hover_beat_opt = if pick_mode { self.hover_beat } else { None };
        let looper_enabled = self.looper_enabled;
        let retune_active = self.retune_state.active;
        let transpose = self
            .retune_state
            .effective_transpose_override
            .unwrap_or(self.transpose);
        let retune_hash = retune_state_hash(&self.retune_state, transpose);
        let saved_loops = &self.saved_loops;
        let active_loop_idx = if looper_enabled {
            self.active_loop_idx.filter(|&i| i < saved_loops.len())
        } else {
            None
        };
        let active_loop_range = if pick_mode {
            if let Some((pa, pb)) = self.pending_pick_range {
                let hover_range = hover_vis.and_then(|hv| {
                    let cell = self.cells.iter().find(|c| c.visual_idx == hv)?;
                    let (st_t, en_t) = if self.unroll && cell.slot_idx.is_some() {
                        (cell.slot_start, cell.slot_end)
                    } else {
                        let sl = pick_slot_for_measure(&self.slots, cell.measure_idx, self.pos)?;
                        (sl.start_time, sl.end_time)
                    };
                    if let Some(hb) = hover_beat_opt {
                        let bpb = cell_metric_beats(part, cell);
                        Some(cell_beat_time_span(st_t, en_t, hb, bpb))
                    } else {
                        Some((st_t, en_t))
                    }
                });
                match hover_range {
                    Some((ha, hb)) => Some((pa.min(ha), pb.max(hb))),
                    None => Some((pa, pb)),
                }
            } else if looper_enabled {
                active_loop_idx.map(|i| saved_loops[i])
            } else {
                None
            }
        } else if looper_enabled {
            active_loop_idx.map(|i| saved_loops[i])
        } else {
            None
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

            let mut hover_col = -1i32;
            let mut active_loop_mask = 0u32;
            let mut row_playhead: Option<(CellBox, Option<CellBox>)> = None;
            for (ci, cell) in row.iter().enumerate() {
                if Some(cell.visual_idx) == active_vis {
                    row_playhead = Some((*cell, row.get(ci + 1).copied()));
                }
                if Some(cell.visual_idx) == hover_vis {
                    hover_col = ci as i32;
                }
                if let Some((la, lb)) = active_loop_range
                    && ci < 32
                    && cell_loop_span(unroll, la, lb, slots_by_measure, cell).is_some()
                {
                    active_loop_mask |= 1u32 << ci;
                }
            }
            let hover_beat = if pick_mode && hover_col >= 0 {
                hover_beat_opt.map(|b| b as i32).unwrap_or(-1)
            } else {
                -1
            };
            let active_loops_hash = match active_loop_range {
                Some((la, lb)) => {
                    row_loop_span_hash(FNV_OFFSET, row, unroll, slots_by_measure, la, lb)
                }
                None => FNV_OFFSET,
            };
            let mut inactive_loops_hash = FNV_OFFSET;
            if looper_enabled {
                for (li, &(la, lb)) in saved_loops.iter().enumerate() {
                    if Some(li) == active_loop_idx {
                        continue;
                    }
                    inactive_loops_hash = row_loop_span_hash(
                        inactive_loops_hash,
                        row,
                        unroll,
                        slots_by_measure,
                        la,
                        lb,
                    );
                }
            }
            let row_origin_y = (first.y - 2.0).floor();
            let surf_h = (first.h + 6.0).ceil().max(1.0) as i32;
            let row_sig = RowSig {
                width,
                surf_h,
                scale_centi,
                theme_gen: pal.generation,
                hover_col,
                hover_beat,
                pick_mode,
                looper_enabled,
                active_loop_mask,
                active_loops_hash,
                inactive_loops_hash,
                transpose,
                retune_active,
                retune_hash,
            };

            let cache_hit = row_cache
                .get(&first.row_idx)
                .map(|c| c.sig == row_sig)
                .unwrap_or(false);
            if !cache_hit {
                let phys_w = ((width as f64) * scale).ceil().max(1.0) as i32;
                let phys_h = ((surf_h as f64) * scale).ceil().max(1.0) as i32;
                let rsurf = ImageSurface::create(Format::ARgb32, phys_w, phys_h).unwrap();
                rsurf.set_device_scale(scale, scale);
                let nsurf = ImageSurface::create(Format::ARgb32, phys_w, phys_h).unwrap();
                nsurf.set_device_scale(scale, scale);
                let callouts = {
                    let rcr = Context::new(&rsurf).unwrap();
                    Self::apply_crisp_font_options(&rcr);
                    cairo_set_color(&rcr, pal.tab_bg, 1.0);
                    let _ = rcr.paint();
                    rcr.translate(0.0, -row_origin_y);
                    let rlayout = create_layout(&rcr);
                    let ncr = Context::new(&nsurf).unwrap();
                    Self::apply_crisp_font_options(&ncr);
                    ncr.translate(0.0, -row_origin_y);
                    let nlayout = create_layout(&ncr);
                    draw_row_static(
                        &rcr,
                        &rlayout,
                        Some(&ncr),
                        Some(&nlayout),
                        fonts,
                        &pal,
                        part,
                        row,
                        line_count,
                        spacing,
                        is_fretted,
                        unroll,
                        slots_by_measure,
                        hover_col,
                        hover_beat,
                        pick_mode,
                        active_loop_mask,
                        RowLoopView {
                            saved_loops,
                            active_loop_idx,
                            show_saved_loops: looper_enabled,
                            active_loop_range,
                        },
                        transpose,
                        retune_active,
                        width as f64,
                    )
                };
                rsurf.flush();
                nsurf.flush();
                row_cache.insert(
                    first.row_idx,
                    CachedRow {
                        sig: row_sig,
                        bg: rsurf,
                        notes: nsurf,
                        callouts,
                    },
                );
            }
            if let Some(cached) = row_cache.get(&first.row_idx) {
                let _ = cr.set_source_surface(&cached.bg, 0.0, row_origin_y);
                let _ = cr.paint();
                if let Some((a_cell, n_cell)) = row_playhead {
                    let px = clamped_playhead_x(unroll, &a_cell, active_frac, n_cell.as_ref());
                    let y0 = a_cell.staff_y - BAND_PAD;
                    let bar_h = a_cell.staff_h + BAND_PAD * 2.0;
                    draw_playhead(cr, px, y0, bar_h, &pal);
                }
                let _ = cr.set_source_surface(&cached.notes, 0.0, row_origin_y);
                let _ = cr.paint();
                if let Some((a_cell, _)) = row_playhead
                    && !cached.callouts.is_empty()
                {
                    let mut dyn_layout: Option<Layout> = None;
                    for callout in &cached.callouts {
                        if callout.visual_idx != a_cell.visual_idx {
                            continue;
                        }
                        if let Some(tok) = callout
                            .tokens
                            .iter()
                            .find(|t| active_frac >= t.start_frac && active_frac < t.end_frac)
                        {
                            let lo = dyn_layout.get_or_insert_with(|| create_layout(cr));
                            draw_rounded_rect(
                                cr,
                                tok.tx - 2.0,
                                callout.pill_y + 2.0,
                                tok.tw + 4.0,
                                callout.pill_h - 4.0,
                                3.0,
                            );
                            cairo_set_color(cr, pal.accent, 0.22);
                            let _ = cr.fill();
                            draw_text(
                                cr,
                                lo,
                                &tok.label,
                                &fonts.tuning,
                                tok.tx,
                                callout.pill_y + callout.pill_h * 0.5,
                                pal.accent,
                                1.0,
                                0,
                                None,
                                0.0,
                            );
                        }
                    }
                }
            }
        }

        if row_cache.len() > 16 {
            let center = vis_bounds
                .map(|(lo, hi)| (lo + hi) as f64 / 2.0)
                .unwrap_or(0.0);
            let mut keys: Vec<usize> = row_cache.keys().copied().collect();
            keys.sort_by(|a, b| {
                (*a as f64 - center)
                    .abs()
                    .total_cmp(&(*b as f64 - center).abs())
            });
            let keep: HashSet<usize> = keys.into_iter().take(12).collect();
            row_cache.retain(|k, _| keep.contains(k));
        }

        if let Some((hx, hy, border_col, ref msg)) = self.hover_note_diag {
            let layout = create_layout(cr);
            let (tw, th) = measure_text(&layout, msg, &self.fonts.meta);
            let pw = tw as f64 + 14.0;
            let ph = th as f64 + 8.0;
            let px = (hx + 10.0).clamp(4.0, (width as f64 - pw - 4.0).max(4.0));
            let py = if hy - ph - 8.0 >= 4.0 {
                hy - ph - 8.0
            } else {
                (hy + 12.0).clamp(4.0, (height as f64 - ph - 4.0).max(4.0))
            };
            draw_rounded_rect(cr, px, py, pw, ph, 4.0);
            cairo_set_color(cr, pal.surface_raised, 0.96);
            let _ = cr.fill_preserve();
            cairo_set_color(cr, border_col, 0.9);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            draw_text(
                cr,
                &layout,
                msg,
                &self.fonts.meta,
                px + 7.0,
                py + ph * 0.5,
                pal.fg,
                1.0,
                0,
                None,
                0.0,
            );
        }
    }

    fn hit_test_flagged_note_diag(&self, x: f64, y: f64) -> Option<(f64, f64, ThemeColor, String)> {
        let part = self.part.as_deref()?;
        if !part.is_fretted || part.is_percussion {
            return None;
        }
        let cell = self.hit_test(x, y)?;
        let m = part.measures.get(cell.measure_idx)?;
        let (line_count, spacing, _, _) = self.staff_metrics();
        let row = self.rows.get(cell.row_idx)?;
        let idx_in_row = row.iter().position(|c| c.visual_idx == cell.visual_idx)?;
        let nxt = row.get(idx_in_row + 1);
        let inner_l = cell.x
            + if !self.unroll && m.repeat_start {
                14.0
            } else {
                3.0
            };
        let inner_r = cell.x + cell.w
            - if !self.unroll && m.repeat_end >= 2 {
                14.0
            } else {
                3.0
            };
        let min_open = part.tuning_midi.iter().copied().min();
        let max_open = part.tuning_midi.iter().copied().max();
        for bt in &m.beats {
            if bt.rest || bt.notes.is_empty() {
                continue;
            }
            let bx =
                beat_x(self.unroll, &cell, bt.start_frac, nxt).clamp(inner_l + 6.0, inner_r - 6.0);
            if (x - bx).abs() > 14.0 {
                continue;
            }
            for n in &bt.notes {
                if n.retune_status == RetuneNoteStatus::Normal {
                    continue;
                }
                let si = n.string.min(line_count.saturating_sub(1));
                let ny = cell.staff_y + si as f64 * spacing;
                if (y - ny).abs() > spacing * 0.55 {
                    continue;
                }
                let (col, msg) = match n.retune_status {
                    RetuneNoteStatus::Normal => continue,
                    RetuneNoteStatus::OutOfRange => {
                        let p_lbl = n
                            .midi
                            .map(format_note_with_octave)
                            .unwrap_or_else(|| "?".to_string());
                        let reason = match (n.midi, min_open, max_open) {
                            (Some(m), Some(lo), Some(hi)) if m >= lo && m <= hi + 24 => {
                                format!("Out of range: {p_lbl} (chord exceeds string count)")
                            }
                            (_, Some(lo), Some(hi)) => {
                                format!(
                                    "Out of range: {p_lbl} (range {}..{})",
                                    format_note_with_octave(lo),
                                    format_note_with_octave(hi + 24)
                                )
                            }
                            _ => format!("Out of range: {p_lbl}"),
                        };
                        (self.palette.sem_red, reason)
                    }
                    RetuneNoteStatus::OctaveFolded(oct) => {
                        let st = oct * 12;
                        let folded = n.midi;
                        let orig = folded.map(|m| m - st);
                        let desc = match (orig, folded) {
                            (Some(o), Some(f)) => format!(
                                "Octave-folded ({st:+} st): {} -> {}",
                                format_note_with_octave(o),
                                format_note_with_octave(f)
                            ),
                            _ => format!("Octave-folded ({st:+} st)"),
                        };
                        (self.palette.scenes[6], desc)
                    }
                    RetuneNoteStatus::DegradedBend => {
                        let p_lbl = n
                            .midi
                            .map(format_note_with_octave)
                            .unwrap_or_else(|| "?".to_string());
                        (
                            self.palette.scenes[1],
                            format!("Degraded bend: {p_lbl} on open string (fret 0)"),
                        )
                    }
                };
                return Some((bx, ny, col, msg));
            }
        }
        None
    }
}

impl TabCanvas {
    pub fn new(
        on_seek: impl Fn(f64) + 'static,
        on_follow_changed: impl Fn(bool) + 'static,
    ) -> Self {
        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_content_height(240);

        let inner = Rc::new(RefCell::new(TabCanvasInner {
            area: area.clone(),
            scroll_win: None,
            palette: ThemePalette::dark(),
            part: None,
            slots: Vec::new(),
            slots_by_measure: HashMap::new(),
            unroll: false,
            pos: 0.0,
            saved_loops: Vec::new(),
            active_loop_idx: None,
            looper_enabled: false,
            transpose: crate::mpv::DEFAULT_TRANSPOSE,
            retune_state: TabRetuneVisualState::default(),
            active_slot_idx: None,
            active_frac: 0.0,
            active_visual_idx: None,
            hover_visual_idx: None,
            hover_beat: None,
            hover_note_diag: None,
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
            dragging_playhead: false,
            drag_start_x: 0.0,
            drag_start_y: 0.0,
            drag_target: None,
            on_drag_preview: None,
            on_beat_pick: None,
            on_seek: Some(Rc::new(on_seek)),
            on_follow_changed: Some(Rc::new(on_follow_changed)),
        }));

        let d_inner = inner.clone();
        area.set_draw_func(move |_a, cr, w, h| {
            d_inner.borrow_mut().draw(cr, w, h);
        });

        let drag = GestureDrag::new();
        drag.set_button(1);
        let db_inner = inner.clone();
        drag.connect_drag_begin(move |_g, sx, sy| {
            let pick_evt = {
                let st = db_inner.borrow();
                if st.bar_pick_mode {
                    st.hit_test_beat_inner(sx, sy)
                        .map(|pick| (pick, st.on_beat_pick.clone()))
                } else {
                    None
                }
            };
            if let Some((pick, cb_opt)) = pick_evt {
                if let Some(cb) = cb_opt {
                    cb(pick);
                }
                return;
            }
            if db_inner.borrow().bar_pick_mode {
                return;
            }
            let (target, on_preview) = {
                let mut st = db_inner.borrow_mut();
                let Some(target) = st
                    .time_at_point(sx, sy, false)
                    .or_else(|| st.is_near_playhead(sx, sy).then_some(st.pos))
                else {
                    return;
                };
                st.dragging_playhead = true;
                st.drag_start_x = sx;
                st.drag_start_y = sy;
                st.drag_target = Some(target);
                st.pos = target;
                st.recompute_active();
                st.update_cursor(Some(sx), Some(sy));
                st.area.queue_draw();
                (target, st.on_drag_preview.clone())
            };
            if let Some(cb) = on_preview {
                cb(Some(target));
            }
        });
        let du_inner = inner.clone();
        drag.connect_drag_update(move |_g, ox, oy| {
            let (target, on_preview) = {
                let mut st = du_inner.borrow_mut();
                if !st.dragging_playhead {
                    return;
                }
                let (x, y) = (st.drag_start_x + ox, st.drag_start_y + oy);
                let Some(target) = st.time_at_point(x, y, true) else {
                    return;
                };
                st.drag_target = Some(target);
                st.pos = target;
                st.recompute_active();
                st.hover_visual_idx = st.hit_test(x, y).map(|c| c.visual_idx);
                st.area.queue_draw();
                (target, st.on_drag_preview.clone())
            };
            if let Some(cb) = on_preview {
                cb(Some(target));
            }
        });
        let de_inner = inner.clone();
        drag.connect_drag_end(move |_g, ox, oy| {
            let (target, on_preview, on_follow, on_seek) = {
                let mut st = de_inner.borrow_mut();
                if !st.dragging_playhead {
                    return;
                }
                st.dragging_playhead = false;
                let (x, y) = (st.drag_start_x + ox, st.drag_start_y + oy);
                let target = st.time_at_point(x, y, true).or(st.drag_target.take());
                st.drag_target = None;
                st.auto_follow = true;
                st.last_scrolled_row = None;
                st.update_cursor(Some(x), Some(y));
                st.area.queue_draw();
                (
                    target,
                    st.on_drag_preview.clone(),
                    st.on_follow_changed.clone(),
                    st.on_seek.clone(),
                )
            };
            if let Some(cb) = on_preview {
                cb(None);
            }
            if let Some(t) = target {
                if let Some(cb) = on_follow {
                    cb(true);
                }
                if let Some(cb) = on_seek {
                    cb(t);
                }
            }
        });
        let dc_inner = inner.clone();
        drag.connect_cancel(move |_g, _seq| {
            let on_preview = {
                let mut st = dc_inner.borrow_mut();
                if !st.dragging_playhead {
                    return;
                }
                st.dragging_playhead = false;
                st.drag_target = None;
                st.update_cursor(None, None);
                st.area.queue_draw();
                st.on_drag_preview.clone()
            };
            if let Some(cb) = on_preview {
                cb(None);
            }
        });
        area.add_controller(drag);

        let mid_click = GestureClick::new();
        mid_click.set_button(2);
        let mc_inner = inner.clone();
        mid_click.connect_pressed(move |_g, _n, _x, _y| {
            let cb = {
                let mut st = mc_inner.borrow_mut();
                let changed = !st.auto_follow;
                st.auto_follow = true;
                st.last_scrolled_row = None;
                st.scroll_to_active_row(true);
                st.area.queue_draw();
                if changed {
                    st.on_follow_changed.clone()
                } else {
                    None
                }
            };
            if let Some(f) = cb {
                f(true);
            }
        });
        area.add_controller(mid_click);

        let motion = EventControllerMotion::new();
        let m_inner = inner.clone();
        motion.connect_motion(move |_c, x, y| {
            let mut st = m_inner.borrow_mut();
            let hit = st.hit_test(x, y);
            let nh = hit.map(|c| c.visual_idx);
            let nh_beat = if st.bar_pick_mode {
                hit.and_then(|c| st.hit_test_beat_idx(&c, x).map(|(b, _)| b))
            } else {
                None
            };
            let new_diag = st.hit_test_flagged_note_diag(x, y);
            let diag_changed = new_diag != st.hover_note_diag;
            if nh != st.hover_visual_idx || nh_beat != st.hover_beat || diag_changed {
                st.hover_visual_idx = nh;
                st.hover_beat = nh_beat;
                st.hover_note_diag = new_diag;
                st.area.queue_draw();
            }
            st.update_cursor(Some(x), Some(y));
        });
        let l_inner = inner.clone();
        motion.connect_leave(move |_c| {
            let mut st = l_inner.borrow_mut();
            if st.hover_visual_idx.is_some()
                || st.hover_beat.is_some()
                || st.hover_note_diag.is_some()
            {
                st.hover_visual_idx = None;
                st.hover_beat = None;
                st.hover_note_diag = None;
                st.area.queue_draw();
            }
            st.update_cursor(None, None);
        });
        area.add_controller(motion);

        Self { inner }
    }

    pub fn widget(&self) -> DrawingArea {
        self.inner.borrow().area.clone()
    }

    pub fn set_palette(&self, palette: ThemePalette) {
        let mut st = self.inner.borrow_mut();
        if st.palette.generation != palette.generation || st.palette != palette {
            st.palette = palette;
            st.row_cache.clear();
            st.area.queue_draw();
        }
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
                if sw_c.is_mapped()
                    && st.auto_follow
                    && sw_c.state_flags().contains(StateFlags::ACTIVE)
                {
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
        self.set_data_rc(part.map(Rc::new), slots, unroll);
    }

    pub fn set_data_rc(&self, part: Option<Rc<TabPart>>, slots: Vec<PlaybackSlot>, unroll: bool) {
        let mut st = self.inner.borrow_mut();
        st.part = part;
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
        st.hover_beat = None;
        st.hover_note_diag = None;
        st.dragging_playhead = false;
        st.drag_target = None;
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

    pub fn set_retune_state(&self, state: TabRetuneVisualState) {
        let mut st = self.inner.borrow_mut();
        if st.retune_state == state {
            return;
        }
        st.retune_state = state;
        st.hover_note_diag = None;
        st.area.queue_draw();
    }

    pub fn set_state(&self, pos: f64) {
        let mut st = self.inner.borrow_mut();
        if st.dragging_playhead {
            return;
        }
        st.pos = pos;
        let old_vis = st.active_visual_idx;
        st.recompute_active();
        if st.auto_follow
            && st.active_visual_idx.is_some()
            && (old_vis != st.active_visual_idx || st.last_scrolled_row.is_none())
        {
            st.scroll_to_active_row(false);
        }
        st.area.queue_draw();
    }

    pub fn set_transpose(&self, semitones: i32) {
        let clamped = crate::mpv::clamp_transpose(semitones);
        let mut st = self.inner.borrow_mut();
        if st.transpose == clamped {
            return;
        }
        st.transpose = clamped;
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
            if changed {
                st.on_follow_changed.clone()
            } else {
                None
            }
        };
        if let Some(f) = cb {
            f(enabled);
        }
    }

    #[allow(dead_code)] // Retained for tab canvas auto-follow state inspection.
    pub fn get_auto_follow(&self) -> bool {
        self.inner.borrow().auto_follow
    }

    #[allow(dead_code)] // Retained for active-bar lookup by sync/calibration tooling.
    pub fn get_active_slot(&self) -> Option<PlaybackSlot> {
        let st = self.inner.borrow();
        st.active_slot_idx.and_then(|i| st.slots.get(i).cloned())
    }

    #[cfg(test)]
    pub fn hit_test_beat(&self, x: f64, y: f64) -> Option<BeatPick> {
        self.inner.borrow().hit_test_beat_inner(x, y)
    }

    pub fn set_loops(
        &self,
        loops: Vec<(f64, f64)>,
        active_idx: Option<usize>,
        looper_enabled: bool,
    ) {
        let active_idx = active_idx.filter(|&i| i < loops.len());
        let mut st = self.inner.borrow_mut();
        if st.saved_loops == loops
            && st.active_loop_idx == active_idx
            && st.looper_enabled == looper_enabled
        {
            return;
        }
        st.saved_loops = loops;
        st.active_loop_idx = active_idx;
        st.looper_enabled = looper_enabled;
        st.area.queue_draw();
    }

    pub fn set_drag_preview_handler(&self, cb: impl Fn(Option<f64>) + 'static) {
        self.inner.borrow_mut().on_drag_preview = Some(Rc::new(cb));
    }

    pub fn set_beat_pick_handler(&self, cb: impl Fn(BeatPick) + 'static) {
        self.inner.borrow_mut().on_beat_pick = Some(Rc::new(cb));
    }

    pub fn set_bar_pick_mode(&self, active: bool, pending_start: Option<(f64, f64)>) {
        let mut st = self.inner.borrow_mut();
        st.bar_pick_mode = active;
        st.pending_pick_range = pending_start;
        if active {
            st.dragging_playhead = false;
            st.drag_target = None;
        } else {
            st.hover_beat = None;
        }
        st.update_cursor(None, None);
        st.area.queue_draw();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::gp_parser;
    use std::time::Instant;

    pub(crate) fn with_gtk_thread<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
        use std::sync::{OnceLock, mpsc};
        type Job = Box<dyn FnOnce() + Send>;
        static TX: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("gtk-test".to_string())
                .spawn(move || {
                    gtk4::init().unwrap();
                    while let Ok(job) = rx.recv() {
                        job();
                    }
                })
                .expect("spawn gtk test thread");
            tx
        });
        let (done_tx, done_rx) = mpsc::channel();
        tx.send(Box::new(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
            let _ = done_tx.send(res);
        }))
        .expect("send gtk test job");
        match done_rx.recv().expect("recv gtk test result") {
            Ok(v) => v,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    fn make_dense_mixed_meter_score() -> (TabPart, Vec<PlaybackSlot>) {
        use crate::gp_parser::{TabBeat, TabMeasure, TabNote, TabScore};

        let meters = [(4i32, 4i32), (7, 4), (5, 8), (6, 8)];
        let measures: Vec<TabMeasure> = (0usize..60)
            .map(|idx| {
                let bar_number = (idx + 1) as i32;
                let (time_num, time_den) = match bar_number {
                    50 => (4, 4),
                    52 => (7, 4),
                    53 => (5, 8),
                    _ => meters[idx % meters.len()],
                };
                let beat_count = (time_num as usize).max(1);
                let beat_quarters = (4.0 / time_den as f64).max(0.25);
                let beats = (0..beat_count)
                    .map(|b| TabBeat {
                        start_frac: b as f64 / beat_count as f64,
                        dur_quarters: beat_quarters,
                        rest: false,
                        notes: vec![TabNote {
                            string: b % 4,
                            fret: Some(((idx * 3 + b * 2) % 12) as i32),
                            midi: Some(28 + ((idx + b) % 24) as i32),
                            label: String::new(),
                            tied: false,
                            dead: false,
                            ghost: false,
                            hopo: String::new(),
                            slide: false,
                            vibrato: false,
                            bend: false,
                            palm_mute: false,
                            retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                        }],
                        palm_mute: false,
                        text: String::new(),
                    })
                    .collect();
                TabMeasure {
                    index: idx,
                    bar_number,
                    time_num,
                    time_den,
                    tempo_bpm: 100.0,
                    tempo_changes: Vec::new(),
                    repeat_start: false,
                    repeat_end: 0,
                    alt_endings: Vec::new(),
                    section: String::new(),
                    beats,
                }
            })
            .collect();

        let bass = TabPart {
            index: 0,
            name: "Bass".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 4,
            tuning_midi: vec![43, 38, 33, 28],
            tuning_labels: vec!["G", "D", "A", "E"]
                .into_iter()
                .map(String::from)
                .collect(),
            measures,
        };
        let score = TabScore {
            title: "Synthetic Mixed Meter".to_string(),
            artist: "Maple Test Fixture".to_string(),
            parts: vec![bass.clone()],
            bar_count: 60,
            source_path: String::new(),
        };
        let slots =
            gp_parser::compute_slot_timings(&gp_parser::build_playback_slots(&score), &[], 0.78);
        (bass, slots)
    }

    #[test]
    fn test_mixed_meter_layout_hidpi_cache_and_loop_picking() {
        with_gtk_thread(run_mixed_meter_layout_hidpi_cache_and_loop_picking);
    }

    fn run_mixed_meter_layout_hidpi_cache_and_loop_picking() {
        let (bass, slots) = make_dense_mixed_meter_score();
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
            assert!((v50 - v52).abs() / v50 < 0.005);
            assert!((v50 - v53).abs() / v50 < 0.005);
            assert!(
                st.rows.len() >= 5,
                "expected at least 5 wrapped rows, got {}",
                st.rows.len()
            );
            for r in &st.rows {
                let rw: f64 = r.iter().map(|c| c.w).sum();
                assert!(rw <= 782.0 - PAD_X * 2.0 - TUNING_GUTTER + 1.5);
            }
        }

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

        // Run all additional GTK4/Cairo TabCanvas Seam #3 tests on this same GTK main thread
        run_sub_bar_beat_hit_testing_mixed_meter();
        run_two_click_loop_picking_and_hover_preview();
        run_multi_loop_repeat_signs_visibility_and_row_sig();
        run_seamless_barline_playhead_and_zero_bar_cache_miss();
    }

    #[test]
    #[ignore]
    fn bench_tab_canvas_row_cache_frame_time() {
        with_gtk_thread(run_tab_canvas_row_cache_frame_time_bench);
    }

    fn run_tab_canvas_row_cache_frame_time_bench() {
        let (bass, slots) = make_dense_mixed_meter_score();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(bass), slots, false);
        tc.inner.borrow_mut().ensure_layout(782);

        let surf = ImageSurface::create(Format::ARgb32, 782, 340).unwrap();
        let cr = Context::new(&surf).unwrap();
        tc.set_state(60.0);
        let scroll_y = {
            let st = tc.inner.borrow();
            let ac = st
                .cells
                .iter()
                .find(|c| Some(c.visual_idx) == st.active_visual_idx)
                .unwrap();
            (ac.y - 36.0).max(0.0)
        };
        let draw_at = |t: f64| {
            tc.set_state(t);
            let _ = cr.save();
            cr.translate(0.0, -scroll_y);
            cr.rectangle(0.0, scroll_y, 782.0, 340.0);
            cr.clip();
            tc.inner
                .borrow_mut()
                .draw(&cr, 782, (scroll_y + 420.0) as i32);
            let _ = cr.restore();
            surf.flush();
        };
        for i in 0..10 {
            draw_at(60.0 + i as f64 / 160.0);
        }
        let mut times = Vec::with_capacity(320);
        for i in 0..320 {
            let t0 = Instant::now();
            draw_at(60.0 + i as f64 / 160.0);
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(|a, b| a.total_cmp(b));
        let avg = times.iter().sum::<f64>() / times.len() as f64;
        let p95 = times[(times.len() as f64 * 0.95) as usize];
        let p99 = times[(times.len() as f64 * 0.99) as usize];
        let mx = *times.last().unwrap();
        println!(
            "Rust TabCanvas ZERO-ALLOC (per-row cache, dense synthetic rows @ 160 Hz): avg={:.4} ms p95={:.4} ms p99={:.4} ms max={:.4} ms ({:.2}% of 1 core, ~{:.0} FPS)",
            avg,
            p95,
            p99,
            mx,
            avg / 6.25 * 100.0,
            1000.0 / avg
        );
        assert!(avg < 0.25);
    }

    fn make_mixed_meter_fixture() -> (TabPart, Vec<PlaybackSlot>) {
        use crate::gp_parser::TabMeasure;
        let specs = [
            (0usize, 13i32, 4i32, 4i32, 0.0f64, 2.0f64),
            (1, 14, 7, 4, 2.0, 4.0),
            (2, 15, 5, 8, 4.0, 6.0),
            (3, 16, 6, 8, 6.0, 8.0),
        ];
        let measures = specs
            .iter()
            .map(|&(idx, bar, tn, td, _, _)| TabMeasure {
                index: idx,
                bar_number: bar,
                time_num: tn,
                time_den: td,
                tempo_bpm: 120.0,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: String::new(),
                beats: Vec::new(),
            })
            .collect();
        let part = TabPart {
            index: 0,
            name: "Bass".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 4,
            tuning_midi: vec![43, 38, 33, 28],
            tuning_labels: vec!["G", "D", "A", "E"]
                .into_iter()
                .map(String::from)
                .collect(),
            measures,
        };
        let slots = specs
            .iter()
            .map(|&(idx, bar, tn, td, st, en)| PlaybackSlot {
                slot_idx: idx,
                measure_idx: idx,
                bar_number: bar,
                pass_num: 1,
                beat_quarters: (tn as f64 * 4.0) / td as f64,
                nominal_duration: en - st,
                start_time: st,
                end_time: en,
            })
            .collect();
        (part, slots)
    }

    fn read_px(surf: &mut ImageSurface, x: i32, y: i32) -> (f64, f64, f64) {
        surf.flush();
        let stride = surf.stride() as usize;
        let data = surf.data().unwrap();
        let off = y as usize * stride + x as usize * 4;
        // ARgb32 little-endian: B, G, R, A
        let b = data[off] as f64 / 255.0;
        let g = data[off + 1] as f64 / 255.0;
        let r = data[off + 2] as f64 / 255.0;
        (r, g, b)
    }

    fn is_golden(rgb: (f64, f64, f64)) -> bool {
        rgb.0 > 0.75 && rgb.1 > 0.45 && rgb.2 < 0.30
    }

    fn is_muted_grey(rgb: (f64, f64, f64)) -> bool {
        let diff = (rgb.0 - rgb.1).abs().max((rgb.1 - rgb.2).abs());
        diff < 0.06 && rgb.0 > 0.25 && rgb.0 < 0.75
    }

    fn render_tc(tc: &TabCanvas, w: i32, h: i32) -> ImageSurface {
        let surf = ImageSurface::create(Format::ARgb32, w * 2, h * 2).unwrap();
        surf.set_device_scale(2.0, 2.0);
        let cr = Context::new(&surf).unwrap();
        cr.rectangle(0.0, 0.0, w as f64, h as f64);
        cr.clip();
        tc.inner.borrow_mut().draw(&cr, w, h);
        surf.flush();
        surf
    }

    fn run_sub_bar_beat_hit_testing_mixed_meter() {
        let (part, slots) = make_mixed_meter_fixture();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), slots, false);
        tc.inner.borrow_mut().ensure_layout(1200);

        let expected = [
            (13, 4usize, 0.0f64, 2.0f64),
            (14, 7, 2.0, 4.0),
            (15, 5, 4.0, 6.0),
            (16, 6, 6.0, 8.0),
        ];
        for (bar, bpb, st_t, en_t) in expected {
            let (cell, nxt) = {
                let st = tc.inner.borrow();
                let pos = st.cells.iter().position(|c| c.bar_number == bar).unwrap();
                (
                    st.cells[pos],
                    st.cells
                        .get(pos + 1)
                        .copied()
                        .filter(|n| n.row_idx == st.cells[pos].row_idx),
                )
            };
            let (x0, x1) = bar_x_span(false, &cell, nxt.as_ref());
            let cy = cell.staff_y + cell.staff_h * 0.5;
            let beat_dur = (en_t - st_t) / bpb as f64;
            for b in 0..bpb {
                let frac_mid = (b as f64 + 0.5) / bpb as f64;
                let px = (x0 + frac_mid * (x1 - x0)).clamp(cell.x + 1.0, cell.x + cell.w - 1.0);
                let pick = tc.hit_test_beat(px, cy).expect("expected beat pick");
                assert_eq!(pick.bar_number, bar);
                assert_eq!(pick.beat, b + 1);
                assert_eq!(pick.beats_in_bar, bpb);
                assert!((pick.start_t - (st_t + b as f64 * beat_dur)).abs() < 1e-6);
                assert!((pick.end_t - (st_t + (b + 1) as f64 * beat_dur)).abs() < 1e-6);
            }
        }
    }

    fn run_two_click_loop_picking_and_hover_preview() {
        use crate::gp_parser::TabScore;
        use crate::metronome::{build_beat_grid_from_tabs, format_default_loop_label};

        let (part, slots) = make_mixed_meter_fixture();
        let score = TabScore {
            title: "Test".to_string(),
            artist: "Test".to_string(),
            parts: vec![part.clone()],
            bar_count: 4,
            source_path: String::new(),
        };
        let grid = build_beat_grid_from_tabs(&score, &slots, 0, 8.0);
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), slots, false);
        tc.inner.borrow_mut().ensure_layout(1200);

        let pick_bar_beat = |bar: i32, beat_1idx: usize| -> BeatPick {
            let (cell, nxt, bpb) = {
                let st = tc.inner.borrow();
                let pos = st.cells.iter().position(|c| c.bar_number == bar).unwrap();
                let c = st.cells[pos];
                let n = st
                    .cells
                    .get(pos + 1)
                    .copied()
                    .filter(|x| x.row_idx == c.row_idx);
                let b = cell_metric_beats(st.part.as_deref().unwrap(), &c);
                (c, n, b)
            };
            let (bx0, bx1) = cell_beat_span_x(false, &cell, beat_1idx - 1, bpb, nxt.as_ref());
            let cy = cell.staff_y + cell.staff_h * 0.5;
            tc.hit_test_beat((bx0 + bx1) * 0.5, cy).unwrap()
        };

        let snap_pair = |a: BeatPick, b: BeatPick| -> (f64, f64, String) {
            let lo = a.start_t.min(b.start_t);
            let hi = a.end_t.max(b.end_t);
            let (s, e) = grid.snap_range(lo, hi).unwrap();
            (s.start_s, e.end_s, format_default_loop_label(s, e))
        };

        // 1-beat loop (same beat twice)
        let (s, e, lbl) = snap_pair(pick_bar_beat(13, 2), pick_bar_beat(13, 2));
        assert_eq!(lbl, "Bar 13.2");
        assert!((s - 0.5).abs() < 1e-6 && (e - 1.0).abs() < 1e-6);

        // Sub-bar loop (reversed order)
        let (s, e, lbl) = snap_pair(pick_bar_beat(13, 3), pick_bar_beat(13, 2));
        assert_eq!(lbl, "Bar 13.2 – 13.3");
        assert!((s - 0.5).abs() < 1e-6 && (e - 1.5).abs() < 1e-6);

        // Full single bar
        let (s, e, lbl) = snap_pair(pick_bar_beat(13, 1), pick_bar_beat(13, 4));
        assert_eq!(lbl, "Bar 13");
        assert!((s - 0.0).abs() < 1e-6 && (e - 2.0).abs() < 1e-6);

        // Multi-bar full (4/4 + 7/4)
        let (s, e, lbl) = snap_pair(pick_bar_beat(13, 1), pick_bar_beat(14, 7));
        assert_eq!(lbl, "Bars 13–14");
        assert!((s - 0.0).abs() < 1e-6 && (e - 4.0).abs() < 1e-6);

        // Multi-bar sub-bar (Bar 13.3 – 15.2 in 5/8)
        let (s, e, lbl) = snap_pair(pick_bar_beat(13, 3), pick_bar_beat(15, 2));
        assert_eq!(lbl, "Bar 13.3 – 15.2");
        assert!((s - 1.0).abs() < 1e-6 && (e - 4.8).abs() < 1e-6);

        // Hover preview in pick mode draws golden preview even when Looper power is OFF
        tc.set_loops(vec![(2.0, 4.0)], Some(0), false);
        let p13_2 = pick_bar_beat(13, 2);
        tc.set_bar_pick_mode(true, Some((p13_2.start_t, p13_2.end_t)));
        {
            let mut st = tc.inner.borrow_mut();
            st.hover_visual_idx = Some(0);
            st.hover_beat = Some(2); // Beat 13.3 (0-indexed 2)
        }
        let mut s_prev = render_tc(&tc, 1200, 160);
        let sig_prev_b3 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert!(sig_prev_b3.pick_mode);
        assert_eq!(sig_prev_b3.hover_beat, 2);
        let (b13_2_sx, b13_3_ex, mid_y) = {
            let st = tc.inner.borrow();
            let c13 = st.cells[0];
            let c14 = st.cells[1];
            (
                (playhead_x(false, &c13, 0.25, Some(&c14)) * 2.0).round() as i32,
                (playhead_x(false, &c13, 0.75, Some(&c14)) * 2.0).round() as i32,
                ((c13.staff_y + c13.staff_h * 0.5) * 2.0).round() as i32,
            )
        };
        assert!(is_golden(read_px(&mut s_prev, b13_2_sx, mid_y)));
        assert!(is_golden(read_px(&mut s_prev, b13_3_ex, mid_y)));

        // Moving hover to Beat 13.4 updates RowSig cache signature
        tc.inner.borrow_mut().hover_beat = Some(3);
        let _ = render_tc(&tc, 1200, 160);
        let sig_prev_b4 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_ne!(sig_prev_b4, sig_prev_b3);
        assert_eq!(sig_prev_b4.hover_beat, 3);

        // Exiting pick mode clears hover_beat
        tc.set_bar_pick_mode(false, None);
        assert!(tc.inner.borrow().hover_beat.is_none());
    }

    fn run_multi_loop_repeat_signs_visibility_and_row_sig() {
        let (part, slots) = make_mixed_meter_fixture();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), slots, false);

        let w = 1200;
        let h = 160;

        // Baseline: no loops at all, Looper OFF
        tc.set_loops(Vec::new(), None, false);
        let mut baseline = render_tc(&tc, w, h);

        // Loop 0: sub-bar Bar 13.2 - 13.3 ([0.5, 1.5]); Loop 1: full Bar 14 ([2.0, 4.0])
        let loops = vec![(0.5, 1.5), (2.0, 4.0)];
        let (b13_start_x, b13_end_x, b14_start_x, b14_end_x, staff_mid_y) = {
            let st = tc.inner.borrow();
            let c13 = st.cells[0];
            let c14 = st.cells[1];
            let s_x = playhead_x(false, &c13, 0.25, Some(&c14));
            let e_x = playhead_x(false, &c13, 0.75, Some(&c14));
            let m_y = ((c13.staff_y + c13.staff_h * 0.5) * 2.0).round() as i32;
            (
                (s_x * 2.0).round() as i32,
                (e_x * 2.0).round() as i32,
                ((c14.x + 0.5) * 2.0).round() as i32,
                ((c14.x + c14.w - 0.5) * 2.0).round() as i32,
                m_y,
            )
        };

        // Case A: Looper OFF hides ALL repeat signs (pixel-identical to empty baseline)
        tc.set_loops(loops.clone(), Some(0), false);
        let mut s_off = render_tc(&tc, w, h);
        let sig_off = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert!(!sig_off.looper_enabled);
        for &px in &[b13_start_x, b13_end_x, b14_start_x, b14_end_x] {
            assert_eq!(
                read_px(&mut s_off, px, staff_mid_y),
                read_px(&mut baseline, px, staff_mid_y)
            );
        }

        // Case B: Looper ON, Loop 0 active (golden sub-bar) + Loop 1 inactive (muted grey)
        tc.set_loops(loops.clone(), Some(0), true);
        let mut s_b = render_tc(&tc, w, h);
        let sig_b = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert!(sig_b.looper_enabled);
        assert_ne!(sig_b, sig_off);
        assert!(
            is_golden(read_px(&mut s_b, b13_start_x, staff_mid_y)),
            "Bar 13.2 start must be golden"
        );
        assert!(
            is_golden(read_px(&mut s_b, b13_end_x, staff_mid_y)),
            "Bar 13.3 end must be golden"
        );
        assert!(
            is_muted_grey(read_px(&mut s_b, b14_start_x, staff_mid_y)),
            "Bar 14 start must be muted grey"
        );
        assert!(
            is_muted_grey(read_px(&mut s_b, b14_end_x, staff_mid_y)),
            "Bar 14 end must be muted grey"
        );

        // Case C: Looper ON, Loop 1 active (swaps golden and grey)
        tc.set_loops(loops.clone(), Some(1), true);
        let mut s_c = render_tc(&tc, w, h);
        let sig_c = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_ne!(sig_c, sig_b);
        assert!(
            is_muted_grey(read_px(&mut s_c, b13_start_x, staff_mid_y)),
            "Bar 13.2 start must be muted grey"
        );
        assert!(
            is_muted_grey(read_px(&mut s_c, b13_end_x, staff_mid_y)),
            "Bar 13.3 end must be muted grey"
        );
        assert!(
            is_golden(read_px(&mut s_c, b14_start_x, staff_mid_y)),
            "Bar 14 start must be golden"
        );
        assert!(
            is_golden(read_px(&mut s_c, b14_end_x, staff_mid_y)),
            "Bar 14 end must be golden"
        );

        // Case D: Looper ON, no active loop (all muted grey)
        tc.set_loops(loops, None, true);
        let mut s_d = render_tc(&tc, w, h);
        let sig_d = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_ne!(sig_d, sig_b);
        assert_ne!(sig_d, sig_c);
        for &px in &[b13_start_x, b13_end_x, b14_start_x, b14_end_x] {
            assert!(is_muted_grey(read_px(&mut s_d, px, staff_mid_y)));
        }

        // Case E: Non-pick layout preserves loop state and unrelated rows keep empty hashes
        let _ = render_tc(&tc, 480, 400);
        let sig_r1 = tc.inner.borrow().row_cache.get(&1).map(|c| c.sig);
        if let Some(sr1) = sig_r1 {
            assert_eq!(sr1.active_loops_hash, FNV_OFFSET);
            assert_eq!(sr1.inactive_loops_hash, FNV_OFFSET);
        }
    }

    fn run_seamless_barline_playhead_and_zero_bar_cache_miss() {
        let (part, slots) = make_mixed_meter_fixture();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), slots, false);

        let w = 1200;
        let h = 160;
        tc.set_state(0.5);
        let _ = render_tc(&tc, w, h);

        let (c0, c1, c2, c_last, bg_ptr_b0, notes_ptr_b0, sig_b0) = {
            let st = tc.inner.borrow();
            assert!(st.rows[0].len() >= 3, "expected at least 3 cells on row 0");
            let c0 = st.rows[0][0];
            let c1 = st.rows[0][1];
            let c2 = st.rows[0][2];
            let c_last = *st.rows[0].last().unwrap();
            let cached = st.row_cache.get(&0).unwrap();
            (
                c0,
                c1,
                c2,
                c_last,
                cached.bg.to_raw_none() as usize,
                cached.notes.to_raw_none() as usize,
                cached.sig,
            )
        };

        // Playhead moves strictly monotonically past c0's barline right up to c1's beat 1
        let xs: Vec<f64> = [0.85, 0.92, 0.97, 1.0]
            .iter()
            .map(|&f| clamped_playhead_x(false, &c0, f, Some(&c1)))
            .collect();
        for pair in xs.windows(2) {
            assert!(pair[1] > pair[0], "playhead stalled at barline: {:?}", xs);
        }
        assert!(
            xs[3] > c0.x + c0.w,
            "expected playhead to reach next bar's beat 1"
        );
        let x_c1_start = clamped_playhead_x(false, &c1, 0.0, Some(&c2));
        assert!(
            (xs[3] - x_c1_start).abs() < 1e-6,
            "bar seam mismatch: {} vs {}",
            xs[3],
            x_c1_start
        );

        // Last cell on a row ends cleanly at c_last.x + c_last.w - 1.0
        let x_last = clamped_playhead_x(false, &c_last, 1.0, None);
        assert!((x_last - (c_last.x + c_last.w - 1.0)).abs() < 1e-6);

        // Crossing from bar 0 (t=0.5) to bar 1 (t=2.5) reuses the exact cached surfaces
        tc.set_state(2.5);
        let _ = render_tc(&tc, w, h);
        {
            let st = tc.inner.borrow();
            let cached = st.row_cache.get(&0).unwrap();
            assert_eq!(cached.sig, sig_b0);
            assert_eq!(cached.bg.to_raw_none() as usize, bg_ptr_b0);
            assert_eq!(cached.notes.to_raw_none() as usize, notes_ptr_b0);
        }
    }

    fn snapshot_rect_bytes(surf: &mut ImageSurface, x0: i32, y0: i32, x1: i32, y1: i32) -> Vec<u8> {
        surf.flush();
        let stride = surf.stride() as usize;
        let data = surf.data().unwrap();
        let mut out = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
        for y in y0..y1 {
            let row = &data[y as usize * stride..];
            out.extend_from_slice(&row[(x0 as usize * 4)..(x1 as usize * 4)]);
        }
        out
    }

    fn copy_surface_bytes(src: &ImageSurface, w: i32, h: i32) -> Vec<u8> {
        let mut copy = ImageSurface::create(Format::ARgb32, w, h).unwrap();
        let (sx, sy) = src.device_scale();
        copy.set_device_scale(sx, sy);
        {
            let cr = Context::new(&copy).unwrap();
            let _ = cr.set_source_surface(src, 0.0, 0.0);
            let _ = cr.paint();
        }
        snapshot_rect_bytes(&mut copy, 0, 0, w, h)
    }

    fn count_matching_px(
        surf: &mut ImageSurface,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        pred: impl Fn((f64, f64, f64)) -> bool,
    ) -> usize {
        let mut n = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                if pred(read_px(surf, x, y)) {
                    n += 1;
                }
            }
        }
        n
    }

    fn make_fretted_part_with_notes() -> (TabPart, Vec<PlaybackSlot>) {
        use crate::gp_parser::{TabBeat, TabMeasure, TabNote};
        let mut part_slots = make_mixed_meter_fixture();
        part_slots.0.measures[0].beats.push(TabBeat {
            start_frac: 0.25,
            dur_quarters: 1.0,
            rest: false,
            notes: vec![
                TabNote {
                    string: 3,
                    fret: Some(5),
                    midi: Some(33),
                    label: String::new(),
                    tied: false,
                    dead: false,
                    ghost: false,
                    hopo: String::new(),
                    slide: false,
                    vibrato: false,
                    bend: false,
                    palm_mute: false,
                    retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                },
                TabNote {
                    string: 2,
                    fret: Some(12),
                    midi: Some(45),
                    label: String::new(),
                    tied: false,
                    dead: false,
                    ghost: false,
                    hopo: String::new(),
                    slide: false,
                    vibrato: false,
                    bend: false,
                    palm_mute: false,
                    retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                },
            ],
            palm_mute: false,
            text: String::new(),
        });
        part_slots.0.measures[1] = TabMeasure {
            index: 1,
            bar_number: 14,
            time_num: 4,
            time_den: 4,
            tempo_bpm: 120.0,
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats: Vec::new(),
        };
        part_slots
    }

    fn make_percussion_part_with_notes() -> (TabPart, Vec<PlaybackSlot>) {
        use crate::gp_parser::{TabBeat, TabNote};
        let (mut part, slots) = make_mixed_meter_fixture();
        part.name = "Drums".to_string();
        part.is_percussion = true;
        part.is_fretted = false;
        part.string_count = 0;
        part.tuning_midi.clear();
        part.tuning_labels.clear();
        part.measures[0].beats.push(TabBeat {
            start_frac: 0.25,
            dur_quarters: 1.0,
            rest: false,
            notes: vec![TabNote {
                string: 0,
                fret: None,
                midi: Some(36),
                label: "BD".to_string(),
                tied: false,
                dead: false,
                ghost: false,
                hopo: String::new(),
                slide: false,
                vibrato: false,
                bend: false,
                palm_mute: false,
                retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
            }],
            palm_mute: false,
            text: String::new(),
        });
        (part, slots)
    }

    #[test]
    fn test_transpose_gutter_and_cache_invalidation() {
        with_gtk_thread(|| {
            let w = 1200;
            let h = 180;

            // --- Fretted part: tuning gutter tint, label change, cache invalidation, preserved frets ---
            let (part, slots) = make_fretted_part_with_notes();
            let tc = TabCanvas::new(|_| {}, |_| {});
            tc.set_data(Some(part), slots, false);

            let mut s0 = render_tc(&tc, w, h);
            let (sig0, bg_ptr0, notes_bytes0, gx0, gy0, gx1, gy1) = {
                let st = tc.inner.borrow();
                let c0 = st.rows[0][0];
                let cached = st.row_cache.get(&0).unwrap();
                let nb =
                    copy_surface_bytes(&cached.notes, cached.notes.width(), cached.notes.height());
                (
                    cached.sig,
                    cached.bg.to_raw_none() as usize,
                    nb,
                    4i32,
                    ((c0.staff_y - 10.0) * 2.0).round() as i32,
                    ((PAD_X + TUNING_GUTTER - 3.0) * 2.0).round() as i32,
                    ((c0.staff_y + c0.staff_h + 10.0) * 2.0).round() as i32,
                )
            };

            let gutter0 = snapshot_rect_bytes(&mut s0, gx0, gy0, gx1, gy1);
            assert!(
                notes_bytes0.iter().any(|&b| b != 0),
                "expected non-empty rendered fret notes in cached.notes"
            );
            assert!(
                count_matching_px(&mut s0, gx0, gy0, gx1, gy1, is_muted_grey) > 20,
                "transpose=0 gutter must render muted grey tuning labels"
            );
            assert_eq!(
                count_matching_px(&mut s0, gx0, gy0, gx1, gy1, is_golden),
                0,
                "transpose=0 gutter must not have amber pixels"
            );

            // Setting same value (0) reuses cached row surface
            tc.set_transpose(0);
            let _ = render_tc(&tc, w, h);
            assert_eq!(
                tc.inner
                    .borrow()
                    .row_cache
                    .get(&0)
                    .unwrap()
                    .bg
                    .to_raw_none() as usize,
                bg_ptr0
            );

            // Transpose down (-1): RowSig invalidates, gutter turns amber & pixels change, frets identical
            tc.set_transpose(-1);
            let mut sm1 = render_tc(&tc, w, h);
            let (sig_m1, notes_bytes_m1) = {
                let st = tc.inner.borrow();
                let cached = st.row_cache.get(&0).unwrap();
                let nb =
                    copy_surface_bytes(&cached.notes, cached.notes.width(), cached.notes.height());
                (cached.sig, nb)
            };
            assert_ne!(sig_m1, sig0, "RowSig must change when transpose changes");
            let gutter_m1 = snapshot_rect_bytes(&mut sm1, gx0, gy0, gx1, gy1);
            assert_ne!(gutter_m1, gutter0, "gutter pixels must change at -1");
            assert!(
                count_matching_px(&mut sm1, gx0, gy0, gx1, gy1, is_golden) > 20,
                "transpose=-1 gutter must render amber tuning labels"
            );
            assert_eq!(
                notes_bytes_m1, notes_bytes0,
                "written fret numbers must remain pixel-identical under transpose=-1"
            );

            // Transpose up (+1): distinct from both 0 and -1, amber, frets identical
            tc.set_transpose(1);
            let mut sp1 = render_tc(&tc, w, h);
            let gutter_p1 = snapshot_rect_bytes(&mut sp1, gx0, gy0, gx1, gy1);
            assert_ne!(gutter_p1, gutter0);
            assert_ne!(gutter_p1, gutter_m1);
            assert!(
                count_matching_px(&mut sp1, gx0, gy0, gx1, gy1, is_golden) > 20,
                "transpose=+1 gutter must render amber tuning labels"
            );

            // Octave wrap (+12) differs from 0 only by amber tint; reset to 0 matches baseline exactly
            tc.set_transpose(12);
            let mut sp12 = render_tc(&tc, w, h);
            assert!(count_matching_px(&mut sp12, gx0, gy0, gx1, gy1, is_golden) > 20);
            tc.set_transpose(20); // clamps to +12
            let mut sp20 = render_tc(&tc, w, h);
            assert_eq!(
                snapshot_rect_bytes(&mut sp20, gx0, gy0, gx1, gy1),
                snapshot_rect_bytes(&mut sp12, gx0, gy0, gx1, gy1),
                "out-of-range transpose must clamp to +12"
            );

            tc.set_transpose(0);
            let mut s_reset = render_tc(&tc, w, h);
            assert_eq!(
                snapshot_rect_bytes(&mut s_reset, gx0, gy0, gx1, gy1),
                gutter0,
                "resetting transpose to 0 must restore exact muted grey original labels"
            );

            // --- Percussion part: HI/MD/LO stay untouched and muted grey ---
            let (perc, perc_slots) = make_percussion_part_with_notes();
            let ptc = TabCanvas::new(|_| {}, |_| {});
            ptc.set_data(Some(perc), perc_slots, false);
            let mut p0 = render_tc(&ptc, w, h);
            let p_gutter0 = snapshot_rect_bytes(&mut p0, gx0, gy0, gx1, gy1);
            assert!(
                count_matching_px(&mut p0, gx0, gy0, gx1, gy1, is_muted_grey) > 20,
                "percussion HI/MD/LO gutter must render muted grey"
            );

            ptc.set_transpose(-2);
            let mut pm2 = render_tc(&ptc, w, h);
            let p_gutter_m2 = snapshot_rect_bytes(&mut pm2, gx0, gy0, gx1, gy1);
            assert_eq!(
                p_gutter_m2, p_gutter0,
                "percussion HI/MD/LO gutter must be completely unaffected by transpose"
            );
            assert_eq!(
                count_matching_px(&mut pm2, gx0, gy0, gx1, gy1, is_golden),
                0,
                "percussion gutter must not turn amber"
            );
        });
    }

    #[test]
    fn tab_canvas_theme_switch_invalidates_cache_and_flips_polarity() {
        with_gtk_thread(|| {
            let (part, slots) = make_fretted_part_with_notes();
            let tc = TabCanvas::new(|_| {}, |_| {});
            tc.set_data(Some(part), slots, false);
            let mut dark_pal = ThemePalette::dark();
            dark_pal.generation = 1;
            tc.set_palette(dark_pal);
            let w = 420;
            let h = 140;
            let mut dark_surf = render_tc(&tc, w, h);
            let dark_sig = tc.inner.borrow().row_cache.get(&0).map(|c| c.sig.theme_gen);
            assert_eq!(dark_sig, Some(1));
            let dark_px = snapshot_rect_bytes(&mut dark_surf, 0, 0, 4, 4);

            let mut light_pal = ThemePalette::light();
            light_pal.generation = 2;
            tc.set_palette(light_pal);
            assert!(
                tc.inner.borrow().row_cache.is_empty(),
                "set_palette must clear row_cache"
            );
            let mut light_surf = render_tc(&tc, w, h);
            let light_sig = tc.inner.borrow().row_cache.get(&0).map(|c| c.sig.theme_gen);
            assert_eq!(light_sig, Some(2));
            let light_px = snapshot_rect_bytes(&mut light_surf, 0, 0, 4, 4);
            assert_ne!(
                dark_px, light_px,
                "dark studio and light paper polarities must render distinct canvas backgrounds"
            );
        });
    }

    #[test]
    fn tab_playhead_drag_maps_across_bars_and_rows_and_blocks_set_state() {
        with_gtk_thread(|| {
            let (part, slots) = make_fretted_part_with_notes();
            let tc = TabCanvas::new(|_| {}, |_| {});
            tc.set_data(Some(part), slots, false);
            tc.inner.borrow_mut().ensure_layout(340);

            let (rows_len, first_cell, second_cell, row1_cell, ph_px, ph_y0, ph_h) = {
                let mut st = tc.inner.borrow_mut();
                st.pos = 1.0;
                st.recompute_active();
                let (px, y0, bh) = st
                    .active_playhead_geom()
                    .expect("active playhead geometry should exist");
                assert!(
                    st.is_near_playhead(px, y0 - 3.0),
                    "triangle cap above playhead should be grabbable"
                );
                assert!(
                    st.is_near_playhead(px + 4.0, y0 + bh * 0.5),
                    "vertical playhead line should be grabbable"
                );
                assert!(
                    !st.is_near_playhead(px + 20.0, y0 + bh * 0.5),
                    "far away coordinates should not count as near playhead"
                );
                let r0_0 = st.rows[0][0];
                let r0_1 = *st.rows[0].get(1).unwrap_or(&r0_0);
                let r1_0 = *st.rows.get(1).and_then(|r| r.first()).unwrap_or(&r0_0);
                (st.rows.len(), r0_0, r0_1, r1_0, px, y0, bh)
            };

            let _ = (ph_px, ph_y0, ph_h);
            {
                let st = tc.inner.borrow();
                let t0 = st
                    .time_at_point(first_cell.x + first_cell.w * 0.5, first_cell.y + 8.0, true)
                    .expect("first bar mid should resolve to time");
                let t1 = st
                    .time_at_point(
                        second_cell.x + second_cell.w * 0.5,
                        second_cell.y + 8.0,
                        true,
                    )
                    .expect("second bar mid should resolve to time");
                assert!(
                    t1 >= t0,
                    "dragging rightward across bars should advance time"
                );
                if rows_len > 1 {
                    let gap_y = (first_cell.y + first_cell.h + row1_cell.y) * 0.5;
                    let t_gap = st
                        .time_at_point(row1_cell.x + row1_cell.w * 0.5, gap_y, true)
                        .expect("gap between rows should snap to nearest row");
                    assert!(
                        t_gap >= t0,
                        "snapping across row gap should return valid non-negative time"
                    );
                    let t_row1 = st
                        .time_at_point(row1_cell.x + row1_cell.w * 0.5, row1_cell.y + 8.0, true)
                        .expect("row 1 should resolve to time");
                    assert!(
                        t_row1 > t1,
                        "dragging downward to row 1 should advance past row 0"
                    );
                }
            }

            {
                let mut st = tc.inner.borrow_mut();
                st.dragging_playhead = true;
                st.pos = 1.25;
                st.recompute_active();
            }
            tc.set_state(3.5);
            assert!(
                (tc.inner.borrow().pos - 1.25).abs() < 1e-6,
                "set_state must not overwrite playhead position while dragging"
            );

            tc.inner.borrow_mut().dragging_playhead = false;
            tc.set_state(3.5);
            assert!(
                (tc.inner.borrow().pos - 3.5).abs() < 1e-6,
                "set_state must resume updating once drag ends"
            );
        });
    }

    #[test]
    fn test_retune_rowsig_invalidation_and_record_override() {
        with_gtk_thread(|| {
            let w = 1200;
            let h = 180;
            let (part, slots) = make_fretted_part_with_notes();
            let tc = TabCanvas::new(|_| {}, |_| {});
            tc.set_data(Some(part), slots, false);

            let _ = render_tc(&tc, w, h);
            let sig_orig = tc.inner.borrow().row_cache.get(&0).unwrap().sig;

            // Toggling re-tuning on invalidates RowSig.
            tc.set_retune_state(TabRetuneVisualState {
                active: true,
                target_tuning_midi: vec![43, 38, 33, 26],
                fold_octaves: false,
                effective_transpose_override: None,
            });
            let _ = render_tc(&tc, w, h);
            let sig_drop_d = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
            assert_ne!(sig_drop_d, sig_orig);
            assert!(sig_drop_d.retune_active);

            // Changing target tuning invalidates RowSig.
            tc.set_retune_state(TabRetuneVisualState {
                active: true,
                target_tuning_midi: vec![41, 36, 31, 24],
                fold_octaves: false,
                effective_transpose_override: None,
            });
            let _ = render_tc(&tc, w, h);
            let sig_drop_c = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
            assert_ne!(sig_drop_c, sig_drop_d);

            // Changing fold_octaves invalidates RowSig.
            tc.set_retune_state(TabRetuneVisualState {
                active: true,
                target_tuning_midi: vec![41, 36, 31, 24],
                fold_octaves: true,
                effective_transpose_override: None,
            });
            let _ = render_tc(&tc, w, h);
            let sig_fold = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
            assert_ne!(sig_fold, sig_drop_c);

            // Changing transpose while re-tuning is active invalidates RowSig.
            tc.set_transpose(-2);
            let _ = render_tc(&tc, w, h);
            let sig_tr = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
            assert_ne!(sig_tr, sig_fold);

            // Record Mode override (effective_transpose_override = Some(0)) ignores transpose changes.
            tc.set_retune_state(TabRetuneVisualState {
                active: true,
                target_tuning_midi: vec![41, 36, 31, 24],
                fold_octaves: true,
                effective_transpose_override: Some(0),
            });
            let _ = render_tc(&tc, w, h);
            let sig_rec0 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
            assert_eq!(sig_rec0.transpose, 0);
            tc.set_transpose(3);
            let _ = render_tc(&tc, w, h);
            let sig_rec1 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
            assert_eq!(sig_rec1, sig_rec0);
        });
    }

    #[test]
    fn test_group_overlapping_beats_and_hopo_endpoints() {
        // Separated beats remain singletons; tight same-string cluster groups together.
        let spans = vec![
            BeatSpan {
                nx: 40.0,
                half_box: 6.0,
                string_mask: 1 << 1,
            },
            BeatSpan {
                nx: 110.0,
                half_box: 11.0,
                string_mask: 1 << 1,
            },
            BeatSpan {
                nx: 190.0,
                half_box: 6.0,
                string_mask: 1 << 1,
            },
            BeatSpan {
                nx: 196.0,
                half_box: 9.0,
                string_mask: 1 << 1,
            },
            BeatSpan {
                nx: 199.0,
                half_box: 9.0,
                string_mask: 1 << 1,
            },
        ];
        assert_eq!(group_overlapping_beats(&spans), vec![0..1, 1..2, 2..5]);

        // Close beats on different strings stay separate.
        let diff_str = vec![
            BeatSpan {
                nx: 100.0,
                half_box: 8.0,
                string_mask: 1 << 0,
            },
            BeatSpan {
                nx: 104.0,
                half_box: 8.0,
                string_mask: 1 << 2,
            },
        ];
        assert_eq!(group_overlapping_beats(&diff_str), vec![0..1, 1..2]);

        // Beats clamped to the exact same right-edge pixel group cleanly.
        let clamped = vec![
            BeatSpan {
                nx: 220.0,
                half_box: 8.0,
                string_mask: 1 << 1,
            },
            BeatSpan {
                nx: 220.0,
                half_box: 8.0,
                string_mask: 1 << 1,
            },
        ];
        assert_eq!(group_overlapping_beats(&clamped), vec![0..2]);

        // HOPO endpoints never cross left-to-right.
        let (sx, ex) = hopo_arc_endpoints(100.0, 4.0, 140.0, 7.0).unwrap();
        assert!(sx < ex);
        assert!(sx > 100.0 && ex < 140.0);
        let (sx_tight, ex_tight) = hopo_arc_endpoints(100.0, 8.0, 105.0, 8.0).unwrap();
        assert!(sx_tight < ex_tight);
        assert_eq!(hopo_arc_endpoints(100.0, 8.0, 100.5, 8.0), None);
    }

    #[test]
    fn test_callout_pill_cached_without_invalidating_rowsig_on_playhead_ticks() {
        with_gtk_thread(|| {
            let note = |s: usize, fret: i32, hopo: &str, tied: bool| crate::gp_parser::TabNote {
                string: s,
                fret: Some(fret),
                midi: Some(50 + fret),
                label: String::new(),
                tied,
                dead: false,
                ghost: false,
                hopo: hopo.to_string(),
                slide: false,
                vibrato: false,
                bend: false,
                palm_mute: false,
                retune_status: RetuneNoteStatus::Normal,
            };
            let part = TabPart {
                index: 0,
                name: "Bass".to_string(),
                is_percussion: false,
                is_fretted: true,
                string_count: 4,
                tuning_midi: vec![43, 38, 33, 26],
                tuning_labels: vec![
                    "G".to_string(),
                    "D".to_string(),
                    "A".to_string(),
                    "D".to_string(),
                ],
                measures: vec![crate::gp_parser::TabMeasure {
                    index: 0,
                    bar_number: 3,
                    time_num: 6,
                    time_den: 4,
                    tempo_bpm: 67.0,
                    tempo_changes: Vec::new(),
                    repeat_start: false,
                    repeat_end: 0,
                    alt_endings: Vec::new(),
                    section: String::new(),
                    beats: vec![
                        crate::gp_parser::TabBeat {
                            start_frac: 0.0,
                            dur_quarters: 2.5,
                            rest: false,
                            notes: vec![note(1, 0, "", false)],
                            palm_mute: false,
                            text: String::new(),
                        },
                        crate::gp_parser::TabBeat {
                            start_frac: 0.42,
                            dur_quarters: 2.0,
                            rest: false,
                            notes: vec![note(1, 0, "", true)],
                            palm_mute: false,
                            text: String::new(),
                        },
                        crate::gp_parser::TabBeat {
                            start_frac: 0.88,
                            dur_quarters: 0.25,
                            rest: false,
                            notes: vec![note(1, 0, "", false)],
                            palm_mute: false,
                            text: String::new(),
                        },
                        crate::gp_parser::TabBeat {
                            start_frac: 0.92,
                            dur_quarters: 0.25,
                            rest: false,
                            notes: vec![note(1, 10, "h", false)],
                            palm_mute: false,
                            text: String::new(),
                        },
                        crate::gp_parser::TabBeat {
                            start_frac: 0.96,
                            dur_quarters: 0.25,
                            rest: false,
                            notes: vec![note(1, 12, "h", false)],
                            palm_mute: false,
                            text: String::new(),
                        },
                    ],
                }],
            };
            let slots = vec![PlaybackSlot {
                slot_idx: 0,
                measure_idx: 0,
                bar_number: 3,
                pass_num: 1,
                beat_quarters: 6.0,
                nominal_duration: 5.38,
                start_time: 0.0,
                end_time: 5.38,
            }];

            let tc = TabCanvas::new(|_| {}, |_| {});
            tc.set_data(Some(part), slots, true);
            tc.set_state(4.95);
            let _ = render_tc(&tc, 520, 140);
            let (sig_a, callout_len, token_labels) = {
                let st = tc.inner.borrow();
                let cached = st.row_cache.get(&0).expect("row 0 cached");
                let labels: Vec<String> = cached.callouts[0]
                    .tokens
                    .iter()
                    .map(|t| t.label.clone())
                    .collect();
                (cached.sig, cached.callouts.len(), labels)
            };
            assert_eq!(callout_len, 1);
            assert_eq!(token_labels, vec!["0", "10", "12"]);

            // Advancing the playhead through the cluster must highlight dynamically without invalidating RowSig.
            tc.set_state(5.20);
            let _ = render_tc(&tc, 520, 140);
            let sig_b = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
            assert_eq!(sig_b, sig_a);

            // Light palette also renders cleanly and invalidates cache via theme_gen.
            let mut light_pal = ThemePalette::light();
            light_pal.generation = sig_a.theme_gen + 1;
            tc.set_palette(light_pal);
            let _ = render_tc(&tc, 520, 140);
            let st = tc.inner.borrow();
            let cached_light = st.row_cache.get(&0).expect("light row cached");
            assert_ne!(cached_light.sig.theme_gen, sig_a.theme_gen);
            assert_eq!(cached_light.callouts.len(), 1);
        });
    }
}
