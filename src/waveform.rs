use crate::audio_codec::WaveformPeaks;
use crate::theme::ThemePalette;
use crate::ui::kit::{self, UiClass, cairo_set_color, cairo_set_rgb};
use gtk4::cairo::{
    Antialias, Context, FontOptions, Format, HintMetrics, HintStyle, ImageSurface, SurfaceType,
};
use gtk4::prelude::*;
use gtk4::{DrawingArea, GestureDrag};
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheSig {
    width: i32,
    height: i32,
    scale_centi: i32,
    peaks_gen: u64,
    theme_gen: u64,
    entry_ms: i64,
    total_ms: i64,
    show_riff_ticks: bool,
    count_in_enabled: bool,
}

struct WaveformInner {
    area: DrawingArea,
    palette: ThemePalette,
    peaks: WaveformPeaks,
    peaks_gen: u64,
    total_s: f64,
    entry_s: f64,
    prefix_s: f64,
    countin_times: Vec<f64>,
    riff_beat_times: Vec<f64>,
    show_riff_ticks: bool,
    count_in_enabled: bool,
    playhead_s: Option<f64>,
    play_mode: WaveformPlayMode,
    locked: bool,
    dragging: bool,
    drag_start_x: f64,
    cache_sig: Option<CacheSig>,
    cache_surf: Option<ImageSurface>,
    on_entry_preview: EntryCallbackCell,
    on_entry_commit: EntryCallbackCell,
}

type EntryCallbackCell = Rc<RefCell<Option<Box<dyn Fn(f64)>>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WaveformPlayMode {
    Idle,
    Preview,
    Recording,
}

#[derive(Clone)]
pub struct WaveformWidget {
    inner: Rc<RefCell<WaveformInner>>,
}

impl WaveformWidget {
    pub fn new(
        height_px: i32,
        on_entry_preview: impl Fn(f64) + 'static,
        on_entry_commit: impl Fn(f64) + 'static,
    ) -> Self {
        let area = DrawingArea::new();
        area.set_content_height(height_px);
        area.set_hexpand(true);
        kit::add_class(&area, UiClass::Card);

        let inner = Rc::new(RefCell::new(WaveformInner {
            area: area.clone(),
            palette: ThemePalette::dark(),
            peaks: WaveformPeaks {
                peaks: Vec::new(),
                rms: Vec::new(),
            },
            peaks_gen: 0,
            total_s: 1.0,
            entry_s: 0.0,
            prefix_s: 0.0,
            countin_times: Vec::new(),
            riff_beat_times: Vec::new(),
            show_riff_ticks: false,
            count_in_enabled: true,
            playhead_s: None,
            play_mode: WaveformPlayMode::Idle,
            locked: false,
            dragging: false,
            drag_start_x: 0.0,
            cache_sig: None,
            cache_surf: None,
            on_entry_preview: Rc::new(RefCell::new(Some(Box::new(on_entry_preview)))),
            on_entry_commit: Rc::new(RefCell::new(Some(Box::new(on_entry_commit)))),
        }));

        let inn_d = inner.clone();
        area.set_draw_func(move |_da, cr, w, h| {
            let mut st = inn_d.borrow_mut();
            st.draw(cr, w, h);
        });

        let drag = GestureDrag::new();
        drag.set_button(1);
        let inn_b = inner.clone();
        drag.connect_drag_begin(move |_g, sx, _sy| {
            let cb_val = {
                let mut st = inn_b.borrow_mut();
                if st.locked || st.total_s <= 0.1 {
                    return;
                }
                st.dragging = true;
                st.drag_start_x = sx;
                let w = (st.area.width() as f64).max(1.0);
                let orig = st.x_to_orig_entry(sx, w);
                st.entry_s = orig + st.prefix_s;
                st.cache_sig = None;
                st.area.queue_draw();
                (st.on_entry_preview.clone(), orig)
            };
            if let Some(ref f) = *cb_val.0.borrow() {
                f(cb_val.1);
            }
        });
        let inn_u = inner.clone();
        drag.connect_drag_update(move |_g, ox, _oy| {
            let cb_val = {
                let mut st = inn_u.borrow_mut();
                if !st.dragging || st.locked {
                    return;
                }
                let x = st.drag_start_x + ox;
                let w = (st.area.width() as f64).max(1.0);
                let orig = st.x_to_orig_entry(x, w);
                st.entry_s = orig + st.prefix_s;
                st.cache_sig = None;
                st.area.queue_draw();
                (st.on_entry_preview.clone(), orig)
            };
            if let Some(ref f) = *cb_val.0.borrow() {
                f(cb_val.1);
            }
        });
        let inn_e = inner.clone();
        drag.connect_drag_end(move |_g, ox, _oy| {
            let cb_val = {
                let mut st = inn_e.borrow_mut();
                if !st.dragging {
                    return;
                }
                st.dragging = false;
                let x = st.drag_start_x + ox;
                let w = (st.area.width() as f64).max(1.0);
                let orig = st.x_to_orig_entry(x, w);
                st.entry_s = orig + st.prefix_s;
                st.cache_sig = None;
                st.area.queue_draw();
                (st.on_entry_commit.clone(), orig)
            };
            if let Some(ref f) = *cb_val.0.borrow() {
                f(cb_val.1);
            }
        });
        area.add_controller(drag);

        Self { inner }
    }

    pub fn widget(&self) -> DrawingArea {
        self.inner.borrow().area.clone()
    }

    pub fn set_waveform(
        &self,
        peaks: WaveformPeaks,
        total_s: f64,
        entry_s: f64,
        prefix_s: f64,
        countin_times: Vec<f64>,
        riff_beat_times: Vec<f64>,
    ) {
        let mut st = self.inner.borrow_mut();
        st.peaks = peaks;
        st.peaks_gen = st.peaks_gen.wrapping_add(1);
        st.total_s = total_s.max(0.1);
        st.entry_s = entry_s.clamp(0.0, st.total_s);
        st.prefix_s = prefix_s.max(0.0);
        st.countin_times = countin_times;
        st.riff_beat_times = riff_beat_times;
        st.cache_sig = None;
        st.area.queue_draw();
    }

    pub fn set_flags(&self, show_riff_ticks: bool, count_in_enabled: bool, locked: bool) {
        let mut st = self.inner.borrow_mut();
        if st.show_riff_ticks != show_riff_ticks || st.count_in_enabled != count_in_enabled {
            st.show_riff_ticks = show_riff_ticks;
            st.count_in_enabled = count_in_enabled;
            st.cache_sig = None;
            st.area.queue_draw();
        }
        st.locked = locked;
    }

    pub fn set_playhead(&self, pos_s: Option<f64>, mode: WaveformPlayMode) {
        let mut st = self.inner.borrow_mut();
        st.playhead_s = pos_s;
        st.play_mode = mode;
        st.area.queue_draw();
    }

    pub fn set_palette(&self, palette: ThemePalette) {
        let mut st = self.inner.borrow_mut();
        if st.palette.generation != palette.generation || st.palette != palette {
            st.palette = palette;
            st.cache_sig = None;
            st.area.queue_draw();
        }
    }
}

impl WaveformInner {
    fn x_to_orig_entry(&self, x: f64, w: f64) -> f64 {
        let t = (x / w).clamp(0.0, 1.0) * self.total_s;
        let max_orig = (self.total_s - self.prefix_s - 0.5).max(0.0);
        (t - self.prefix_s).clamp(0.0, max_orig)
    }

    fn draw_static_layer(&self, cr: &Context, w: f64, h: f64, scale: f64) {
        let pal = &self.palette;
        cairo_set_rgb(cr, pal.wave_bg);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();

        let total = self.total_s.max(0.1);
        let entry_x = (self.entry_s / total) * w;

        // Pre-entry shading (Count-In zone)
        if entry_x > 0.5 {
            cairo_set_color(cr, pal.sem_amber, 0.09);
            cr.rectangle(0.0, 0.0, entry_x, h);
            let _ = cr.fill();
        }

        // Time grid (every 2s faint, 5s slightly brighter)
        let mut sec = 0i32;
        while (sec as f64) < total {
            let gx = (sec as f64 / total) * w;
            if sec > 0 {
                if sec % 5 == 0 {
                    cairo_set_color(cr, pal.fg, 0.11);
                    cr.set_line_width(1.0);
                } else {
                    cairo_set_color(cr, pal.fg, 0.045);
                    cr.set_line_width(1.0);
                }
                cr.move_to(gx, 0.0);
                cr.line_to(gx, h);
                let _ = cr.stroke();
            }
            sec += 2;
        }

        // Riff beat ticks
        if self.show_riff_ticks {
            cr.set_line_width(1.0);
            for (i, &ts) in self.riff_beat_times.iter().enumerate() {
                let bx = (ts / total) * w;
                let alpha = if i % 4 == 0 { 0.24 } else { 0.10 };
                cairo_set_color(cr, pal.sem_amber, alpha);
                cr.move_to(bx, 0.0);
                cr.line_to(bx, h);
                let _ = cr.stroke();
            }
        }

        // Centerline
        let cy = h * 0.5;
        cairo_set_color(cr, pal.fg, 0.09);
        cr.set_line_width(1.0);
        cr.move_to(0.0, cy);
        cr.line_to(w, cy);
        let _ = cr.stroke();

        // Waveform peak + RMS bars at native physical-pixel column density
        let n = self.peaks.peaks.len();
        if n > 0 {
            let amp = (h * 0.44).max(4.0);
            let cols = (((w * scale).round() as usize).max(1)).min(n);
            let col_w = w / cols as f64;
            cairo_set_color(cr, pal.wave_peak, 0.85);
            for c in 0..cols {
                let i0 = (c * n) / cols;
                let i1 = (((c + 1) * n) / cols).max(i0 + 1).min(n);
                let mut pk = 0.0f32;
                for &v in &self.peaks.peaks[i0..i1] {
                    if v > pk {
                        pk = v;
                    }
                }
                let bh = (pk as f64 * amp).max(0.6);
                let bx = c as f64 * col_w;
                cr.rectangle(bx, cy - bh, col_w, bh * 2.0);
            }
            let _ = cr.fill();

            cairo_set_color(cr, pal.wave_rms, 0.90);
            for c in 0..cols {
                let i0 = (c * n) / cols;
                let i1 = (((c + 1) * n) / cols).max(i0 + 1).min(n);
                let mut rv = 0.0f32;
                for &v in &self.peaks.rms[i0..i1] {
                    if v > rv {
                        rv = v;
                    }
                }
                let bh = (rv as f64 * amp).max(0.4);
                let bx = c as f64 * col_w;
                cr.rectangle(bx, cy - bh, col_w, bh * 2.0);
            }
            let _ = cr.fill();
        }

        // Count-In beat lines + numbers
        if self.count_in_enabled {
            cr.select_font_face(
                "sans-serif",
                gtk4::cairo::FontSlant::Normal,
                gtk4::cairo::FontWeight::Bold,
            );
            cr.set_font_size(9.5);
            for (i, &ts) in self.countin_times.iter().enumerate() {
                let cx = (ts / total) * w;
                cairo_set_color(cr, pal.sem_amber, 0.55);
                cr.set_line_width(1.2);
                cr.move_to(cx, 0.0);
                cr.line_to(cx, h);
                let _ = cr.stroke();
                cairo_set_color(cr, pal.sem_amber, 0.92);
                cr.move_to(cx + 3.0, 11.0);
                let _ = cr.show_text(&(i + 1).to_string());
            }
        }

        // Recording Start green dashed line + top handle
        cairo_set_color(cr, pal.sem_green, 0.95);
        cr.set_line_width(1.8);
        cr.set_dash(&[4.0, 3.0], 0.0);
        cr.move_to(entry_x, 0.0);
        cr.line_to(entry_x, h);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);

        cr.move_to(entry_x - 5.0, 0.0);
        cr.line_to(entry_x + 5.0, 0.0);
        cr.line_to(entry_x, 8.0);
        cr.close_path();
        let _ = cr.fill();
    }

    fn draw(&mut self, cr: &Context, w: i32, h: i32) {
        if w <= 0 || h <= 0 {
            return;
        }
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

        let sig = CacheSig {
            width: w,
            height: h,
            scale_centi,
            peaks_gen: self.peaks_gen,
            theme_gen: self.palette.generation,
            entry_ms: (self.entry_s * 1000.0).round() as i64,
            total_ms: (self.total_s * 1000.0).round() as i64,
            show_riff_ticks: self.show_riff_ticks,
            count_in_enabled: self.count_in_enabled,
        };
        if self.cache_sig != Some(sig) || self.cache_surf.is_none() {
            let phys_w = ((w as f64) * scale).ceil().max(1.0) as i32;
            let phys_h = ((h as f64) * scale).ceil().max(1.0) as i32;
            if let Ok(surf) = ImageSurface::create(Format::ARgb32, phys_w, phys_h) {
                surf.set_device_scale(scale, scale);
                if let Ok(scr) = Context::new(&surf) {
                    if let Ok(mut opts) = FontOptions::new() {
                        opts.set_antialias(Antialias::Gray);
                        opts.set_hint_style(HintStyle::Slight);
                        opts.set_hint_metrics(HintMetrics::On);
                        scr.set_font_options(&opts);
                    }
                    self.draw_static_layer(&scr, w as f64, h as f64, scale);
                }
                self.cache_surf = Some(surf);
                self.cache_sig = Some(sig);
            }
        }
        if let Some(ref surf) = self.cache_surf {
            let _ = cr.set_source_surface(surf, 0.0, 0.0);
            let _ = cr.paint();
        } else {
            self.draw_static_layer(cr, w as f64, h as f64, scale);
        }

        // Dynamic played tint + playhead
        let wf = w as f64;
        let hf = h as f64;
        let total = self.total_s.max(0.1);
        let entry_x = (self.entry_s / total) * wf;

        if let Some(pos) = self.playhead_s {
            let pal = &self.palette;
            let px = (pos.clamp(0.0, total) / total) * wf;
            let (tint, line_col) = match self.play_mode {
                WaveformPlayMode::Recording => {
                    if pos < self.entry_s {
                        (pal.sem_amber, pal.sem_amber)
                    } else {
                        (pal.sem_red, pal.sem_red)
                    }
                }
                WaveformPlayMode::Preview => (pal.wave_cyan, pal.wave_cyan),
                WaveformPlayMode::Idle => (pal.playhead, pal.playhead),
            };
            if self.play_mode == WaveformPlayMode::Recording && pos > self.entry_s {
                cairo_set_color(cr, pal.sem_amber, 0.14);
                cr.rectangle(0.0, 0.0, entry_x, hf);
                let _ = cr.fill();
                cairo_set_color(cr, tint, 0.16);
                cr.rectangle(entry_x, 0.0, (px - entry_x).max(0.0), hf);
                let _ = cr.fill();
            } else {
                cairo_set_color(cr, tint, 0.14);
                cr.rectangle(0.0, 0.0, px, hf);
                let _ = cr.fill();
            }

            cairo_set_color(cr, line_col, 0.98);
            cr.set_line_width(2.0);
            cr.move_to(px, 0.0);
            cr.line_to(px, hf);
            let _ = cr.stroke();
            cr.arc(px, 4.0, 3.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_theme_switch_invalidates_cache_and_updates_pixels() {
        crate::tab_view::tests::with_gtk_thread(|| {
            let wf = WaveformWidget::new(64, |_| {}, |_| {});
            let mut dark = ThemePalette::dark();
            dark.generation = 10;
            wf.set_palette(dark);

            let surf_d = ImageSurface::create(Format::ARgb32, 120, 64).unwrap();
            let cr_d = Context::new(&surf_d).unwrap();
            wf.inner.borrow_mut().draw(&cr_d, 120, 64);
            assert_eq!(
                wf.inner.borrow().cache_sig.map(|s| s.theme_gen),
                Some(10),
                "CacheSig must record theme_gen"
            );
            drop(cr_d);
            let dark_data = surf_d.take_data().unwrap();
            let dark_bg = [dark_data[0], dark_data[1], dark_data[2]];

            let mut light = ThemePalette::light();
            light.generation = 11;
            wf.set_palette(light);
            assert!(
                wf.inner.borrow().cache_sig.is_none(),
                "set_palette must invalidate cache_sig"
            );

            let surf_l = ImageSurface::create(Format::ARgb32, 120, 64).unwrap();
            let cr_l = Context::new(&surf_l).unwrap();
            wf.inner.borrow_mut().draw(&cr_l, 120, 64);
            assert_eq!(
                wf.inner.borrow().cache_sig.map(|s| s.theme_gen),
                Some(11),
                "CacheSig must update theme_gen after switch"
            );
            drop(cr_l);
            let light_data = surf_l.take_data().unwrap();
            let light_bg = [light_data[0], light_data[1], light_data[2]];
            assert_ne!(
                dark_bg, light_bg,
                "dark and light palettes must render distinct waveform backgrounds"
            );
        });
    }
}
