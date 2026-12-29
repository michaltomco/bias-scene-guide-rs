use super::*;
use crate::audio_codec::WaveformPeaks;
use crate::theme::{ThemeColor, ThemePalette};
use gtk4::cairo::{Format, ImageSurface, SurfaceType};
use std::collections::{HashMap, VecDeque};
use std::sync::Condvar;

const TIMELINE_WAVEFORM_BINS: usize = 2400;
const TIMELINE_WAVEFORM_CACHE_CAP: usize = 64;

type TimelineWfKey = (PathBuf, Option<u64>);

struct TimelineWfJob {
    key: TimelineWfKey,
    duration_hint_s: f64,
}

pub(super) struct TimelineWaveformResult {
    pub(super) key: TimelineWfKey,
    pub(super) peaks: Arc<WaveformPeaks>,
}

struct TimelineWfQueueState {
    priority: Option<TimelineWfJob>,
    prefetch: VecDeque<TimelineWfJob>,
    shutdown: bool,
}

type TimelineWfQueue = Arc<(Mutex<TimelineWfQueueState>, Condvar)>;

pub(super) struct TimelineWaveformWorker {
    queue: TimelineWfQueue,
}

impl TimelineWaveformWorker {
    pub(super) fn new(on_done: impl Fn(TimelineWaveformResult) + Send + 'static) -> Self {
        let queue: TimelineWfQueue = Arc::new((
            Mutex::new(TimelineWfQueueState {
                priority: None,
                prefetch: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let q_bg = queue.clone();
        let _ = std::thread::Builder::new()
            .name("timeline-wf".to_string())
            .spawn(move || {
                loop {
                    let job = {
                        let (lock, cv) = &*q_bg;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.priority.is_none()
                            && guard.prefetch.is_empty()
                            && !guard.shutdown
                        {
                            guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        if guard.shutdown {
                            break;
                        }
                        guard.priority.take().or_else(|| guard.prefetch.pop_front())
                    };
                    if let Some(j) = job
                        && let Ok(peaks) = crate::ffmpeg_decoder::compute_audio_file_waveform_peaks(
                            &j.key.0,
                            j.duration_hint_s,
                            TIMELINE_WAVEFORM_BINS,
                        )
                    {
                        on_done(TimelineWaveformResult {
                            key: j.key,
                            peaks: Arc::new(peaks),
                        });
                    }
                }
            });
        Self { queue }
    }

    fn submit_priority(&self, job: TimelineWfJob, replace_prefetch: Option<Vec<TimelineWfJob>>) {
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(jobs) = replace_prefetch {
            guard.prefetch = jobs.into_iter().collect();
        } else {
            guard.prefetch.retain(|p| p.key != job.key);
        }
        guard.priority = Some(job);
        cv.notify_one();
    }

    fn set_prefetch(&self, jobs: Vec<TimelineWfJob>) {
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.prefetch = jobs.into_iter().collect();
        cv.notify_one();
    }
}

impl Drop for TimelineWaveformWorker {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.shutdown = true;
        guard.priority = None;
        guard.prefetch.clear();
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
    active_song_slug: Option<String>,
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
            active_song_slug: None,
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

fn collect_uncached_song_mix_jobs(
    a: &App,
    active_key: &TimelineWfKey,
    dur_s: f64,
) -> Vec<TimelineWfJob> {
    if a.licks.in_lick_mode() {
        return Vec::new();
    }
    let Some(song) = a.setup_session.song() else {
        return Vec::new();
    };
    let mut jobs = Vec::new();
    let mut seen: Vec<TimelineWfKey> = vec![active_key.clone()];
    let mut maybe_push = |path_str: &String| {
        let path = PathBuf::from(path_str);
        let key: TimelineWfKey = (path.clone(), mtime_secs(&path));
        if seen.iter().any(|k| k == &key) || a.timeline_wf.cache.contains_key(&key) {
            return;
        }
        seen.push(key.clone());
        jobs.push(TimelineWfJob {
            key,
            duration_hint_s: dur_s,
        });
    };
    for &mk in ALL_TRACK_MODES {
        if let Some(p) = song.tracks.get(mk) {
            maybe_push(p);
        }
    }
    for p in song.tracks.values() {
        maybe_push(p);
    }
    jobs
}

pub(super) fn sync_timeline_waveform_borrowed(a: &mut App) {
    let cur_slug = if a.licks.in_lick_mode() {
        None
    } else {
        a.setup_session.song().map(|s| s.slug.clone())
    };
    let same_song = cur_slug.is_some() && a.timeline_wf.active_song_slug == cur_slug;
    let Some((path, dur_s)) = active_timeline_audio_source(a) else {
        if a.timeline_wf.active_key.is_some() || a.timeline_wf.peaks.is_some() {
            a.timeline_wf.active_song_slug = None;
            a.timeline_wf.active_key = None;
            a.timeline_wf.peaks = None;
            a.timeline_wf.peaks_gen = a.timeline_wf.peaks_gen.wrapping_add(1);
            a.timeline_wf.surf_cache.borrow_mut().take();
            a.timeline_wf.worker.set_prefetch(Vec::new());
            if let Some(ref tl) = a.timeline {
                tl.queue_draw();
            }
        }
        return;
    };
    let key: TimelineWfKey = (path.clone(), mtime_secs(&path));
    if a.timeline_wf.active_key.as_ref() == Some(&key) && same_song {
        return;
    }
    a.timeline_wf.active_song_slug = cur_slug;
    a.timeline_wf.active_key = Some(key.clone());
    let prefetch_opt = (!same_song).then(|| collect_uncached_song_mix_jobs(a, &key, dur_s));
    if let Some(cached) = a.timeline_wf.cache.get(&key).cloned() {
        a.timeline_wf.peaks = Some(cached);
        a.timeline_wf.peaks_gen = a.timeline_wf.peaks_gen.wrapping_add(1);
        a.timeline_wf.surf_cache.borrow_mut().take();
        if let Some(jobs) = prefetch_opt
            && !jobs.is_empty()
        {
            a.timeline_wf.worker.set_prefetch(jobs);
        }
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        return;
    }
    if !same_song {
        // Different song or Lick transition: clear old waveform immediately.
        // Same-song mix switch: keep previous waveform visible until decoded to avoid blanking.
        a.timeline_wf.peaks = None;
        a.timeline_wf.peaks_gen = a.timeline_wf.peaks_gen.wrapping_add(1);
        a.timeline_wf.surf_cache.borrow_mut().take();
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
    }
    a.timeline_wf.worker.submit_priority(
        TimelineWfJob {
            key,
            duration_hint_s: dur_s,
        },
        prefetch_opt,
    );
}

pub(super) fn apply_timeline_waveform_result(a: &mut App, res: TimelineWaveformResult) {
    if a.timeline_wf.cache.len() >= TIMELINE_WAVEFORM_CACHE_CAP {
        a.timeline_wf.cache.clear();
    }
    let matches_active = a.timeline_wf.active_key.as_ref() == Some(&res.key);
    a.timeline_wf.cache.insert(res.key, res.peaks.clone());
    if matches_active {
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
    _scale: f64,
    peaks: Option<&WaveformPeaks>,
    pal: &ThemePalette,
) {
    let cy = bar_h * 0.5;
    let Some(wp) = peaks.filter(|p| !p.peaks.is_empty()) else {
        set_tl_color(cr, pal.on_accent, 0.16);
        cr.set_line_width(1.0);
        cr.move_to(0.0, cy);
        cr.line_to(track_w, cy);
        let _ = cr.stroke();
        return;
    };
    let n = wp.peaks.len();
    let amp = (bar_h * 0.44).max(4.0);
    let pts = ((track_w * 0.55).round() as usize)
        .clamp(2, n.min(900))
        .max(2);
    let mut pk_vals = Vec::with_capacity(pts);
    let mut rms_vals = Vec::with_capacity(pts);
    for c in 0..pts {
        let i0 = (c * n) / pts;
        let i1 = (((c + 1) * n) / pts).max(i0 + 1).min(n);
        let mut pk = 0.0f32;
        let mut rv = 0.0f32;
        for i in i0..i1 {
            if wp.peaks[i] > pk {
                pk = wp.peaks[i];
            }
            if let Some(&r) = wp.rms.get(i)
                && r > rv
            {
                rv = r;
            }
        }
        pk_vals.push(pk);
        rms_vals.push(rv);
    }
    let denom = (pts - 1) as f64;
    let draw_poly = |vals: &[f32], min_frac: f64, alpha: f64| {
        cr.new_path();
        for (i, &v) in vals.iter().enumerate() {
            let x = (i as f64 / denom) * track_w;
            let y = cy - (v as f64).max(min_frac) * amp;
            if i == 0 {
                cr.move_to(x, y);
            } else {
                cr.line_to(x, y);
            }
        }
        for (i, &v) in vals.iter().enumerate().rev() {
            let x = (i as f64 / denom) * track_w;
            let y = cy + (v as f64).max(min_frac) * amp;
            cr.line_to(x, y);
        }
        cr.close_path();
        set_tl_color(cr, pal.on_accent, alpha);
        let _ = cr.fill();
    };
    draw_poly(&pk_vals, 0.02, 0.36);
    draw_poly(&rms_vals, 0.015, 0.88);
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
