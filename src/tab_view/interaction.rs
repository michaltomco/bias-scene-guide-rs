use super::layout::{
    BAND_PAD, CellBox, bar_x_span, beat_x, cell_beat_span_x, cell_metric_beats, clamped_playhead_x,
};
use super::{BeatPick, TabCanvas, TabCanvasInner};
use crate::gp_parser::RetuneNoteStatus;
use crate::retune::format_note_with_octave;
use crate::tab_timing::PlaybackSlot;
use crate::theme::ThemeColor;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    DrawingArea, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags,
    GestureClick, GestureDrag, PropagationPhase, ScrolledWindow, StateFlags,
};
use std::cell::RefCell;
use std::rc::Rc;

impl TabCanvasInner {
    pub(super) fn hit_test(&self, x: f64, y: f64) -> Option<CellBox> {
        self.cells
            .iter()
            .copied()
            .find(|c| x >= c.x && x <= c.x + c.w && y >= c.y && y <= c.y + c.h)
    }

    pub(super) fn active_playhead_geom(&self) -> Option<(f64, f64, f64)> {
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

    pub(super) fn is_near_playhead(&self, x: f64, y: f64) -> bool {
        let Some((px, y0, bar_h)) = self.active_playhead_geom() else {
            return false;
        };
        (x - px).abs() <= 8.0 && y >= y0 - 6.0 && y <= y0 + bar_h + 4.0
    }

    pub(super) fn cell_at_or_nearest(&self, x: f64, y: f64, snap_nearest: bool) -> Option<CellBox> {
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

    pub(super) fn cell_slot(&self, cell: &CellBox) -> Option<&PlaybackSlot> {
        if self.unroll
            && let Some(index) = cell.slot_idx
        {
            self.timing.slots().get(index)
        } else {
            self.timing
                .pick_slot_for_measure(cell.measure_idx, self.pos)
        }
    }

    pub(super) fn time_at_point(&self, x: f64, y: f64, snap_nearest: bool) -> Option<f64> {
        let cell = self.cell_at_or_nearest(x, y, snap_nearest)?;
        let slot = self.cell_slot(&cell)?;
        let row = self.rows.get(cell.row_idx)?;
        let idx_r = row
            .iter()
            .position(|c| c.visual_idx == cell.visual_idx)
            .unwrap_or(0);
        let nxt = row.get(idx_r + 1);
        let (x0, x1) = bar_x_span(self.unroll, &cell, nxt);
        let frac = ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 0.999);
        Some((slot.start_time + frac * (slot.end_time - slot.start_time).max(0.0)).max(0.0))
    }

    pub(super) fn update_cursor(&self, x: Option<f64>, y: Option<f64>) {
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

    pub(super) fn hit_test_beat_idx(&self, cell: &CellBox, x: f64) -> Option<(usize, usize)> {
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

    pub(super) fn hit_test_beat_inner(&self, x: f64, y: f64) -> Option<BeatPick> {
        let cell = self.hit_test(x, y)?;
        let slot = self.cell_slot(&cell)?;
        let (beat_idx, bpb) = self.hit_test_beat_idx(&cell, x)?;
        let (start_t, end_t) = slot.beat_span(beat_idx, bpb);
        Some(BeatPick {
            bar_number: cell.bar_number,
            pass_num: slot.pass_num,
            beat: beat_idx + 1,
            beats_in_bar: bpb,
            start_t,
            end_t,
        })
    }

    pub(super) fn scroll_to_active_row(&mut self, force: bool) {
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

    pub(super) fn hit_test_flagged_note_diag(
        &self,
        x: f64,
        y: f64,
    ) -> Option<(f64, f64, ThemeColor, String)> {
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
    pub(super) fn attach_controllers(area: &DrawingArea, inner: &Rc<RefCell<TabCanvasInner>>) {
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
}
