use super::{TabCanvasInner, TabRetuneVisualState};
use crate::gp_parser::TabPart;
use crate::tab_timing::{PlaybackSlot, measure_duration_sec, metric_beats_per_bar};
use gtk4::glib;
use gtk4::prelude::*;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) const PAD_X: f64 = 8.0;
pub(super) const PAD_TOP: f64 = 6.0;
pub(super) const PAD_BOTTOM: f64 = 10.0;
pub(super) const TUNING_GUTTER: f64 = 22.0;
pub(super) const ROW_TOP_META: f64 = 36.0;
pub(super) const ROW_BOTTOM_PAD: f64 = 14.0;
pub(super) const ROW_GAP: f64 = 10.0;
pub(super) const BAND_PAD: f64 = 11.0;
pub(super) const STRING_SPACING: f64 = 15.0;
pub(super) const PERC_LINES: usize = 3;
pub(super) const PERC_SPACING: f64 = 18.0;
pub(super) const MIN_MEASURE_W: f64 = 148.0;
pub(super) const MIN_NOTE_GAP_PX: f64 = 1.5;
pub(super) const LOOP_TOL: f64 = 0.02;
pub(super) const FNV_OFFSET: u64 = 0xcbf29ce484222325;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct BeatSpan {
    pub(super) nx: f64,
    pub(super) half_box: f64,
    pub(super) string_mask: u64,
}

pub(super) fn group_overlapping_beats(spans: &[BeatSpan]) -> Vec<std::ops::Range<usize>> {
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
pub(super) fn hopo_arc_endpoints(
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

#[derive(Clone, Copy)]
pub(super) struct CellBox {
    pub(super) visual_idx: usize,
    pub(super) measure_idx: usize,
    pub(super) bar_number: i32,
    pub(super) pass_num: i32,
    pub(super) repeat_start: bool,
    pub(super) repeat_end: i32,
    pub(super) slot_idx: Option<usize>,
    pub(super) slot_start: f64,
    pub(super) slot_end: f64,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) w: f64,
    pub(super) h: f64,
    pub(super) staff_y: f64,
    pub(super) staff_h: f64,
    pub(super) row_idx: usize,
}

pub(super) fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub(super) fn retune_state_hash(state: &TabRetuneVisualState, effective_transpose: i32) -> u64 {
    let mut h = FNV_OFFSET;
    h = fnv1a_update(h, &[state.active as u8, state.fold_octaves as u8]);
    h = fnv1a_update(h, &effective_transpose.to_le_bytes());
    for &m in &state.target_tuning_midi {
        h = fnv1a_update(h, &m.to_le_bytes());
    }
    h
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowSig {
    pub(super) width: i32,
    pub(super) surf_h: i32,
    pub(super) scale_centi: i32,
    pub(super) theme_gen: u64,
    pub(super) hover_col: i32,
    pub(super) hover_beat: i32,
    pub(super) pick_mode: bool,
    pub(super) looper_enabled: bool,
    pub(super) active_loop_mask: u32,
    pub(super) active_loops_hash: u64,
    pub(super) inactive_loops_hash: u64,
    pub(super) transpose: i32,
    pub(super) retune_active: bool,
    pub(super) retune_hash: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct LayoutSig {
    pub(super) part_ptr: usize,
    pub(super) slots_len: usize,
    pub(super) unroll: bool,
    pub(super) width: i32,
}

pub(super) fn non_fretted_line(label: &str, midi: Option<i32>) -> usize {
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

pub(super) fn cell_pad_l(unroll: bool, cell: &CellBox) -> f64 {
    if !unroll && cell.repeat_start {
        18.0
    } else {
        12.0
    }
}

#[inline]
pub(super) fn bar_x_span(unroll: bool, cell: &CellBox, next: Option<&CellBox>) -> (f64, f64) {
    let x0 = cell.x + cell_pad_l(unroll, cell);
    let x1 = match next {
        Some(n) if n.row_idx == cell.row_idx => n.x + cell_pad_l(unroll, n),
        _ => cell.x + cell.w - 1.0,
    };
    (x0, (x0 + 1.0).max(x1))
}

#[inline]
pub(super) fn beat_x(unroll: bool, cell: &CellBox, start_frac: f64, next: Option<&CellBox>) -> f64 {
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
pub(super) fn playhead_x(unroll: bool, cell: &CellBox, frac: f64, next: Option<&CellBox>) -> f64 {
    let (x0, x1) = bar_x_span(unroll, cell, next);
    x0 + frac.clamp(0.0, 1.0) * (x1 - x0)
}

#[inline]
pub(super) fn clamped_playhead_x(
    unroll: bool,
    cell: &CellBox,
    frac: f64,
    next: Option<&CellBox>,
) -> f64 {
    let (x0, x1) = bar_x_span(unroll, cell, next);
    (x0 + frac.clamp(0.0, 1.0) * (x1 - x0)).clamp(cell.x + 1.0, x1)
}

pub(super) fn cell_metric_beats(part: &TabPart, cell: &CellBox) -> usize {
    let Some(m) = part.measures.get(cell.measure_idx) else {
        return 4;
    };
    let beat_q = (m.time_num as f64 * 4.0) / m.time_den.max(1) as f64;
    metric_beats_per_bar(m.time_num, m.time_den, beat_q)
}

#[inline]
pub(super) fn cell_beat_span_x(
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CellLoopSpan {
    pub(super) start_frac: f64,
    pub(super) end_frac: f64,
    pub(super) is_start: bool,
    pub(super) is_end: bool,
}

pub(super) fn cell_loop_span(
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
pub(super) fn loop_boundary_x(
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
pub(super) fn fnv_mix(mut h: u64, val: u64) -> u64 {
    h ^= val;
    h.wrapping_mul(0x100000001b3)
}

pub(super) fn row_loop_span_hash(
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

impl TabCanvasInner {
    pub(super) fn staff_metrics(&self) -> (usize, f64, f64, f64) {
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

    pub(super) fn ensure_layout(&mut self, width: i32) {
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
            slots_len: self.timing.slots().len(),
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
        if self.unroll && !self.timing.slots().is_empty() {
            for s in self.timing.slots() {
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
                    measure_duration_sec(m).1.max(0.05)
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
}
