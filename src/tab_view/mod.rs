mod draw;
mod interaction;
mod layout;

#[cfg(test)]
pub(crate) mod tests;

use self::draw::{
    RowCallout, RowLoopView, draw_playhead, draw_rounded_rect, draw_row_static, draw_text,
    measure_text,
};
use self::layout::{
    BAND_PAD, CellBox, FNV_OFFSET, LayoutSig, RowSig, cell_loop_span, cell_metric_beats,
    clamped_playhead_x, retune_state_hash, row_loop_span_hash,
};
use crate::gp_parser::TabPart;
use crate::tab_timing::{PlaybackSlot, TabTimingMap};
use crate::theme::{ThemeColor, ThemePalette};
use crate::ui::kit::cairo_set_color;
use gtk4::cairo::{
    Antialias, Context, FontOptions, Format, HintMetrics, HintStyle, ImageSurface, SurfaceType,
};
use gtk4::prelude::*;
use gtk4::{DrawingArea, ScrolledWindow};
use pangocairo::functions::create_layout;
use pangocairo::pango::{FontDescription, Layout};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub use crate::tabs_session::BeatPick;

/// Visual **Re-Tuning** state supplied to [`TabCanvas`] for gutter coloring,
/// cache invalidation, and Record Mode `effective_transpose_override = Some(0)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabRetuneVisualState {
    pub active: bool,
    pub target_tuning_midi: Vec<i32>,
    pub fold_octaves: bool,
    pub effective_transpose_override: Option<i32>,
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
    timing: TabTimingMap,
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

impl TabCanvasInner {
    fn recompute_active(&mut self) {
        if self.timing.slots().is_empty() || self.part.is_none() {
            self.active_slot_idx = None;
            self.active_frac = 0.0;
            self.active_visual_idx = None;
            return;
        }
        let (idx, frac) = self.timing.locate_time(self.pos);
        self.active_slot_idx = Some(idx);
        self.active_frac = frac;
        self.active_visual_idx = Some(if self.unroll {
            idx
        } else {
            self.timing.slots()[idx].measure_idx
        });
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
                    let slot = self.cell_slot(cell)?;
                    if let Some(hb) = hover_beat_opt {
                        let bpb = cell_metric_beats(part, cell);
                        Some(slot.beat_span(hb, bpb))
                    } else {
                        Some((slot.start_time, slot.end_time))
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
            timing: TabTimingMap::default(),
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

        Self::attach_controllers(&area, &inner);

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

    pub fn set_data(&self, part: Option<TabPart>, timing: TabTimingMap, unroll: bool) {
        self.set_data_rc(part.map(Rc::new), timing, unroll);
    }

    pub fn set_data_rc(&self, part: Option<Rc<TabPart>>, timing: TabTimingMap, unroll: bool) {
        let mut st = self.inner.borrow_mut();
        st.part = part;
        let mut by_m: HashMap<usize, Vec<PlaybackSlot>> = HashMap::new();
        for s in timing.slots() {
            by_m.entry(s.measure_idx).or_default().push(s.clone());
        }
        st.timing = timing;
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
        st.active_slot_idx
            .and_then(|i| st.timing.slots().get(i).cloned())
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
