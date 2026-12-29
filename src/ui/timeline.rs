use super::*;
use crate::audio_codec::WaveformPeaks;
use crate::theme::{ThemeColor, ThemePalette};
use gtk4::cairo::{Format, ImageSurface, SurfaceType};
use std::collections::HashMap;
use std::sync::Condvar;

const TIMELINE_WAVEFORM_BINS: usize = 2400;
const TIMELINE_WAVEFORM_CACHE_CAP: usize = 24;

type TimelineWfKey = (PathBuf, Option<u64>);

struct TimelineWfJob {
    job_gen: u64,
    key: TimelineWfKey,
    duration_hint_s: f64,
}

pub(super) struct TimelineWaveformResult {
    pub(super) job_gen: u64,
    pub(super) key: TimelineWfKey,
    pub(super) peaks: Arc<WaveformPeaks>,
}

type TimelineWfQueue = Arc<(Mutex<(Option<TimelineWfJob>, bool)>, Condvar)>;

pub(super) struct TimelineWaveformWorker {
    queue: TimelineWfQueue,
}

impl TimelineWaveformWorker {
    pub(super) fn new(on_done: impl Fn(TimelineWaveformResult) + Send + 'static) -> Self {
        let queue: TimelineWfQueue = Arc::new((Mutex::new((None, false)), Condvar::new()));
        let q_bg = queue.clone();
        let _ = std::thread::Builder::new()
            .name("timeline-wf".to_string())
            .spawn(move || {
                loop {
                    let job = {
                        let (lock, cv) = &*q_bg;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.0.is_none() && !guard.1 {
                            guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        if guard.1 {
                            break;
                        }
                        guard.0.take()
                    };
                    if let Some(j) = job
                        && let Ok(peaks) = crate::ffmpeg_decoder::compute_audio_file_waveform_peaks(
                            &j.key.0,
                            j.duration_hint_s,
                            TIMELINE_WAVEFORM_BINS,
                        )
                    {
                        on_done(TimelineWaveformResult {
                            job_gen: j.job_gen,
                            key: j.key,
                            peaks: Arc::new(peaks),
                        });
                    }
                }
            });
        Self { queue }
    }

    fn submit(&self, job: TimelineWfJob) {
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 = Some(job);
        cv.notify_one();
    }
}

impl Drop for TimelineWaveformWorker {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.1 = true;
        guard.0 = None;
        cv.notify_all();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TimelineWfCacheSig {
    width: i32,
    height: i32,
    scale_centi: i32,
    peaks_gen: u64,
    theme_gen: u64,
}

pub(super) struct TimelineWaveformState {
    job_gen: u64,
    active_key: Option<TimelineWfKey>,
    peaks: Option<Arc<WaveformPeaks>>,
    peaks_gen: u64,
    cache: HashMap<TimelineWfKey, Arc<WaveformPeaks>>,
    surf_cache: RefCell<Option<(TimelineWfCacheSig, ImageSurface)>>,
    worker: TimelineWaveformWorker,
}

impl TimelineWaveformState {
    pub(super) fn new(worker: TimelineWaveformWorker) -> Self {
        Self {
            job_gen: 0,
            active_key: None,
            peaks: None,
            peaks_gen: 0,
            cache: HashMap::new(),
            surf_cache: RefCell::new(None),
            worker,
        }
    }
}

fn active_timeline_audio_source(a: &App) -> Option<(PathBuf, f64)> {
    if a.licks.in_lick_mode() {
        let lick = a.licks.active_lick.as_ref()?;
        return Some((a.licks.licks_dir.join(&lick.file), lick.duration_s.max(0.1)));
    }
    let song = a.setup_session.song()?;
    let path_str = song
        .tracks
        .get(a.pb().mix_mode.as_str())
        .or_else(|| song.tracks.get("full"))
        .or_else(|| song.tracks.values().next())?;
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        song.duration
    };
    Some((PathBuf::from(path_str), dur.max(0.0)))
}

pub(super) fn sync_timeline_waveform_borrowed(a: &mut App) {
    let Some((path, dur_s)) = active_timeline_audio_source(a) else {
        if a.timeline_wf.active_key.is_some() || a.timeline_wf.peaks.is_some() {
            a.timeline_wf.active_key = None;
            a.timeline_wf.peaks = None;
            a.timeline_wf.peaks_gen = a.timeline_wf.peaks_gen.wrapping_add(1);
            a.timeline_wf.surf_cache.borrow_mut().take();
            if let Some(ref tl) = a.timeline {
                tl.queue_draw();
            }
        }
        return;
    };
    let key: TimelineWfKey = (path.clone(), mtime_secs(&path));
    if a.timeline_wf.active_key.as_ref() == Some(&key) {
        return;
    }
    a.timeline_wf.active_key = Some(key.clone());
    a.timeline_wf.job_gen = a.timeline_wf.job_gen.wrapping_add(1);
    if let Some(cached) = a.timeline_wf.cache.get(&key).cloned() {
        a.timeline_wf.peaks = Some(cached);
        a.timeline_wf.peaks_gen = a.timeline_wf.peaks_gen.wrapping_add(1);
        a.timeline_wf.surf_cache.borrow_mut().take();
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        return;
    }
    a.timeline_wf.peaks = None;
    a.timeline_wf.peaks_gen = a.timeline_wf.peaks_gen.wrapping_add(1);
    a.timeline_wf.surf_cache.borrow_mut().take();
    let job_gen = a.timeline_wf.job_gen;
    a.timeline_wf.worker.submit(TimelineWfJob {
        job_gen,
        key,
        duration_hint_s: dur_s,
    });
    if let Some(ref tl) = a.timeline {
        tl.queue_draw();
    }
}

pub(super) fn apply_timeline_waveform_result(a: &mut App, res: TimelineWaveformResult) {
    if a.timeline_wf.cache.len() >= TIMELINE_WAVEFORM_CACHE_CAP {
        a.timeline_wf.cache.clear();
    }
    a.timeline_wf.cache.insert(res.key, res.peaks.clone());
    if res.job_gen == a.timeline_wf.job_gen {
        a.timeline_wf.peaks = Some(res.peaks);
        a.timeline_wf.peaks_gen = a.timeline_wf.peaks_gen.wrapping_add(1);
        a.timeline_wf.surf_cache.borrow_mut().take();
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
    }
}

fn draw_timeline_waveform_raw(
    cr: &Context,
    track_w: f64,
    bar_h: f64,
    scale: f64,
    peaks: Option<&WaveformPeaks>,
    pal: &ThemePalette,
) {
    let cy = bar_h * 0.5;
    set_tl_color(cr, pal.on_accent, 0.16);
    cr.set_line_width(1.0);
    cr.move_to(0.0, cy);
    cr.line_to(track_w, cy);
    let _ = cr.stroke();

    let Some(wp) = peaks else {
        return;
    };
    let n = wp.peaks.len();
    if n == 0 {
        return;
    }
    let amp = (bar_h * 0.44).max(4.0);
    let cols = (((track_w * scale).round() as usize).max(1)).min(n);
    let col_w = track_w / cols as f64;

    set_tl_color(cr, pal.on_accent, 0.42);
    for c in 0..cols {
        let i0 = (c * n) / cols;
        let i1 = (((c + 1) * n) / cols).max(i0 + 1).min(n);
        let mut pk = 0.0f32;
        for &v in &wp.peaks[i0..i1] {
            if v > pk {
                pk = v;
            }
        }
        let bh = (pk as f64 * amp).max(0.6);
        let bx = c as f64 * col_w;
        cr.rectangle(bx, cy - bh, col_w, bh * 2.0);
    }
    let _ = cr.fill();

    set_tl_color(cr, pal.on_accent, 0.88);
    for c in 0..cols {
        let i0 = (c * n) / cols;
        let i1 = (((c + 1) * n) / cols).max(i0 + 1).min(n);
        let mut rv = 0.0f32;
        for &v in &wp.rms[i0..i1] {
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

pub(super) fn draw_timeline_waveform_overlay(
    cr: &Context,
    track_w: f64,
    a: &App,
    pal: &ThemePalette,
) {
    let target = cr.target();
    let (ds_x, ds_y) = target.device_scale();
    let m = cr.matrix();
    let mx = (m.xx() * m.xx() + m.yx() * m.yx()).sqrt();
    let my = (m.xy() * m.xy() + m.yy() * m.yy()).sqrt();
    let target_scale = (ds_x * mx).max(ds_y * my);
    let area_scale = a
        .timeline
        .as_ref()
        .map(|tl| tl.scale_factor() as f64)
        .unwrap_or(1.0);
    let scale = if target.type_() == SurfaceType::Recording {
        target_scale.max(area_scale)
    } else {
        target_scale
    }
    .clamp(1.0, 4.0);
    let scale_centi = (scale * 100.0).round() as i32;
    let sig = TimelineWfCacheSig {
        width: track_w.round() as i32,
        height: BAR_H.round() as i32,
        scale_centi,
        peaks_gen: a.timeline_wf.peaks_gen,
        theme_gen: pal.generation,
    };

    let needs_rebuild = a
        .timeline_wf
        .surf_cache
        .borrow()
        .as_ref()
        .map(|(s, _)| *s != sig)
        .unwrap_or(true);
    if needs_rebuild {
        let phys_w = (track_w * scale).ceil().max(1.0) as i32;
        let phys_h = (BAR_H * scale).ceil().max(1.0) as i32;
        if let Ok(surf) = ImageSurface::create(Format::ARgb32, phys_w, phys_h) {
            surf.set_device_scale(scale, scale);
            if let Ok(scr) = Context::new(&surf) {
                draw_timeline_waveform_raw(
                    &scr,
                    track_w,
                    BAR_H,
                    scale,
                    a.timeline_wf.peaks.as_deref(),
                    pal,
                );
            }
            *a.timeline_wf.surf_cache.borrow_mut() = Some((sig, surf));
        }
    }

    if let Some((_, ref surf)) = *a.timeline_wf.surf_cache.borrow() {
        let _ = cr.set_source_surface(surf, TIMELINE_PAD, BAR_Y);
        let _ = cr.paint();
    } else {
        let _ = cr.save();
        cr.translate(TIMELINE_PAD, BAR_Y);
        draw_timeline_waveform_raw(
            cr,
            track_w,
            BAR_H,
            scale,
            a.timeline_wf.peaks.as_deref(),
            pal,
        );
        let _ = cr.restore();
    }
}

pub(super) fn draw_timeline_playhead(cr: &Context, play_x: f64, pal: &ThemePalette) {
    set_tl_color(cr, pal.playhead_rim, 0.75);
    cr.set_line_width(3.2);
    cr.move_to(play_x, BAR_Y - 2.0);
    cr.line_to(play_x, BAR_Y + BAR_H + 2.0);
    let _ = cr.stroke();

    set_tl_color(cr, pal.fg, 0.98);
    cr.set_line_width(2.0);
    cr.move_to(play_x, BAR_Y - 2.0);
    cr.line_to(play_x, BAR_Y + BAR_H + 2.0);
    let _ = cr.stroke();

    cr.arc(play_x, BAR_Y + 2.5, 3.2, 0.0, 2.0 * PI);
    set_tl_color(cr, pal.fg, 1.0);
    let _ = cr.fill_preserve();
    set_tl_color(cr, pal.playhead_rim, 0.9);
    cr.set_line_width(1.1);
    let _ = cr.stroke();
}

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
    icons::rounded_rect(cr, TIMELINE_PAD, BAR_Y, track_w, BAR_H, BAR_RADIUS);
    cr.clip();
    for &(s0, s1, sc) in &spans {
        let x0 = TIMELINE_PAD + (s0 / dur) * track_w;
        let x1 = TIMELINE_PAD + (s1 / dur) * track_w;
        let col = scene_theme_color(&pal, sc);
        set_tl_color(cr, col, 0.48);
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
    draw_timeline_waveform_overlay(cr, track_w, a, &pal);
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
    let _ = cr.restore();

    icons::rounded_rect(
        cr,
        TIMELINE_PAD + 0.5,
        BAR_Y + 0.5,
        (track_w - 1.0).max(1.0),
        BAR_H - 1.0,
        BAR_RADIUS,
    );
    set_tl_color(cr, pal.border, 0.85);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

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
            icons::rounded_rect(cr, lx0, BAR_Y, (lx1 - lx0).max(2.0), BAR_H, BAR_RADIUS);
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
                BAR_RADIUS + 1.0,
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
    {
        let ss = slot.song_start_s.unwrap_or(0.0);
        let se = (ss + slot.duration_s).clamp(ss, dur);
        let rx0 = TIMELINE_PAD + (ss.clamp(0.0, dur) / dur) * track_w;
        let rx1 = TIMELINE_PAD + (se.clamp(0.0, dur) / dur) * track_w;
        let rw = (rx1 - rx0).max(4.0);
        if a.rec_running() {
            icons::rounded_rect(cr, rx0, BAR_Y - 1.0, rw, BAR_H + 2.0, BAR_RADIUS);
            set_tl_color(cr, pal.sem_red, 0.24);
            let _ = cr.fill_preserve();
            set_tl_color(cr, pal.sem_red, 0.98);
            cr.set_line_width(2.2);
            let _ = cr.stroke();
        } else {
            icons::rounded_rect(cr, rx0, BAR_Y - 1.0, rw, BAR_H + 2.0, BAR_RADIUS);
            set_tl_color(cr, pal.playhead_rim, 0.55);
            cr.set_line_width(3.4);
            let _ = cr.stroke_preserve();
            set_tl_color(cr, pal.fg, 0.16);
            let _ = cr.fill_preserve();
            set_tl_color(cr, pal.fg, 0.96);
            cr.set_line_width(2.0);
            let _ = cr.stroke();
        }
    }
    if let Some(hx) = a.hover_x
        && hx >= TIMELINE_PAD
        && hx <= width - TIMELINE_PAD
    {
        set_tl_color(cr, pal.fg, 0.40);
        cr.set_line_width(1.0);
        cr.move_to(hx, BAR_Y - 2.0);
        cr.line_to(hx, BAR_Y + BAR_H + 2.0);
        let _ = cr.stroke();
    }
    draw_timeline_playhead(cr, play_x, &pal);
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
