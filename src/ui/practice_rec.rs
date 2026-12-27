//! Play-mode Practice Recording UI (Variant D floating popover, Cairo
//! BeatGrid-aligned waveform & Beat-Deviation Lollipop Plot, transport hand-off,
//! and `Shift+R` hotkey routing).

use super::*;
use crate::audio_io::{BiasPortStatus, PipeWireAudioIo, WetAudioHub};
use crate::practice_groove::{
    compute_beat_viewport, GrooveAnalysis, GrooveStatus, GrooveViewport, POCKET_BEAT_MS,
    VIEWPORT_MAX_BEATS,
};
use crate::practice_rec::{
    CaptureConfig, EngineState, FileBackingSourceFactory, LockedPlaybackSettings,
    PracticeEvent, PracticePass, PracticeRecEngine, PracticeScope, SoloMode,
    BIAS_UNAVAILABLE_BANNER,
};

pub(super) const AUTO_LATENCY_TOOLTIP: &str =
    "Aligns median onset to BeatGrid — calibrate on a steady pass";
const PRACTICE_POLL_MS: u64 = 16;
const LOLLIPOP_MAX_MS: f64 = 50.0;
const PRACTICE_REVIEW_CHUNK_FRAMES: usize = crate::audio_io::CHUNK_FRAMES;

// ---------------------------------------------------------------------------
// Pure routing, hand-off, speed-lock, and display helpers (unit-tested)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PracticeHotkeyAction {
    None,
    TogglePracticeCapture,
}

/// Route `Shift+R` in Play mode (when Record drawer is closed and no text entry
/// is focused) to start/stop wet Practice Recording while leaving plain `r`
/// untouched for the Record drawer.
pub(super) fn practice_hotkey_action(
    key: Key,
    shift: bool,
    alt: bool,
    ctrl: bool,
    rec_open: bool,
    editable_focus: bool,
) -> PracticeHotkeyAction {
    if editable_focus || rec_open || alt || ctrl {
        return PracticeHotkeyAction::None;
    }
    if shift && matches!(key, Key::R | Key::r) {
        PracticeHotkeyAction::TogglePracticeCapture
    } else {
        PracticeHotkeyAction::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlaySpaceAction {
    StopCapture,
    ToggleReviewPause,
    StopReviewAndResumeMpv,
    NormalTogglePlay,
}

/// Transport `▶` / `Space` hand-off rules for Play-mode Practice Recording.
pub(super) fn play_space_handoff(
    is_capturing: bool,
    is_reviewing: bool,
    popover_open: bool,
) -> PlaySpaceAction {
    if is_capturing {
        PlaySpaceAction::StopCapture
    } else if is_reviewing {
        if popover_open {
            PlaySpaceAction::ToggleReviewPause
        } else {
            PlaySpaceAction::StopReviewAndResumeMpv
        }
    } else {
        PlaySpaceAction::NormalTogglePlay
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PracticeRecBtnState {
    pub label: &'static str,
    pub is_live: bool,
    pub sensitive: bool,
    pub tooltip: &'static str,
}

pub(super) fn practice_rec_btn_state(
    is_capturing: bool,
    has_passes: bool,
    bias_running: bool,
) -> PracticeRecBtnState {
    if is_capturing {
        PracticeRecBtnState {
            label: "Stop",
            is_live: true,
            sensitive: true,
            tooltip: "Stop wet Practice Recording",
        }
    } else if !bias_running {
        PracticeRecBtnState {
            label: if has_passes { "Re-rec" } else { "Rec" },
            is_live: false,
            sensitive: false,
            tooltip: BIAS_UNAVAILABLE_BANNER,
        }
    } else {
        PracticeRecBtnState {
            label: if has_passes { "Re-rec" } else { "Rec" },
            is_live: false,
            sensitive: true,
            tooltip: "One-click wet Practice Recording over active Loop or Full Song (Shift+R)",
        }
    }
}

/// Guard hook for Speed Ramp / speed changes: returns `true` while capturing.
pub(super) fn practice_speed_lock_active(is_capturing: bool) -> bool {
    is_capturing
}

/// When Practice Recording capture is active, keep the locked speed unchanged.
pub(super) fn guard_practice_speed_change(
    is_capturing: bool,
    locked_speed: Option<f64>,
    requested_speed: f64,
) -> f64 {
    if is_capturing {
        locked_speed.unwrap_or(requested_speed)
    } else {
        requested_speed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PracticeTeardownPlan {
    pub stop_capture: bool,
    pub stop_review: bool,
    pub clear_passes: bool,
}

pub(super) fn teardown_plan_for_rec_drawer_open(
    is_capturing: bool,
    is_reviewing: bool,
) -> PracticeTeardownPlan {
    PracticeTeardownPlan {
        stop_capture: is_capturing,
        stop_review: is_reviewing,
        clear_passes: false,
    }
}

pub(super) fn teardown_plan_for_song_switch(
    is_capturing: bool,
    is_reviewing: bool,
    slug_changed: bool,
) -> PracticeTeardownPlan {
    PracticeTeardownPlan {
        stop_capture: is_capturing,
        stop_review: is_reviewing,
        clear_passes: slug_changed,
    }
}

pub(super) fn should_show_overview_strip(total_beats: usize) -> bool {
    total_beats > VIEWPORT_MAX_BEATS
}

pub(super) fn format_latency_ms(ms: i32) -> String {
    if ms >= 0 {
        format!("+{} ms", ms)
    } else {
        format!("−{} ms", ms.unsigned_abs())
    }
}

pub(super) fn format_scope_chip(scope: Option<&PracticeScope>, loop_range: Option<(f64, f64)>) -> String {
    if let Some(sc) = scope {
        match sc {
            PracticeScope::Loop { start_s, end_s, .. } => {
                format!("Loop {}–{}", fmt_time(*start_s), fmt_time(*end_s))
            }
            PracticeScope::FullSong { .. } => "Full Song".to_string(),
        }
    } else if let Some((la, lb)) = loop_range {
        format!("Loop {}–{}", fmt_time(la), fmt_time(lb))
    } else {
        "Full Song".to_string()
    }
}

pub(super) fn format_pocket_summary(analysis: Option<&GrooveAnalysis>) -> String {
    let Some(g) = analysis else {
        return "No pass".to_string();
    };
    let Some(verdict) = g.verdict else {
        return "No pass".to_string();
    };
    let verdict_str = match verdict {
        GrooveStatus::InPocket => "In pocket",
        GrooveStatus::Rushing => "Rushing",
        GrooveStatus::Dragging => "Dragging",
    };
    let sign = if g.avg_ms >= 0.0 { "+" } else { "−" };
    format!(
        "Avg {}{} ms · {} · {:.0}% pocket",
        sign,
        g.avg_ms.abs().round() as i32,
        verdict_str,
        g.in_pocket_pct
    )
}

pub(super) fn beat_delta_rgb(delta_ms: f64) -> (f64, f64, f64) {
    if delta_ms.abs() <= POCKET_BEAT_MS {
        (0.239, 0.780, 0.459) // In pocket: #3dc775 green
    } else if delta_ms < -POCKET_BEAT_MS {
        (0.878, 0.459, 0.341) // Rushing: #e07557 coral
    } else {
        (0.361, 0.741, 0.722) // Dragging: #5cbdb8 teal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ViewportFracRange {
    pub start_frac: f64,
    pub end_frac: f64,
}

pub(super) fn viewport_frac_range(vp: &GrooveViewport) -> ViewportFracRange {
    if !vp.is_windowed || vp.total_beats == 0 {
        return ViewportFracRange {
            start_frac: 0.0,
            end_frac: 1.0,
        };
    }
    let total = vp.total_beats as f64;
    let start_frac = (vp.window_start as f64 / total).clamp(0.0, 1.0);
    let end_frac = (vp.window_end as f64 / total).clamp(start_frac, 1.0);
    ViewportFracRange {
        start_frac,
        end_frac,
    }
}

pub(super) fn full_frac_to_viewport_frac(full_frac: f64, vp: &GrooveViewport) -> f64 {
    let r = viewport_frac_range(vp);
    let span = (r.end_frac - r.start_frac).max(1e-9);
    ((full_frac - r.start_frac) / span).clamp(0.0, 1.0)
}

pub(super) fn viewport_frac_to_full_frac(local_frac: f64, vp: &GrooveViewport) -> f64 {
    let r = viewport_frac_range(vp);
    (r.start_frac + local_frac.clamp(0.0, 1.0) * (r.end_frac - r.start_frac)).clamp(0.0, 1.0)
}

/// Derive 4-beat count-in `(count_in_frames, count_in_beat_frames)` from the
/// active song's BeatGrid intervals at the locked playback speed, falling back
/// to 120 BPM (`0.5 s` per beat) only when no valid BeatGrid gap exists.
pub(super) fn compute_practice_count_in_frames(
    enabled: bool,
    beat_times_song_s: &[f64],
    speed: f64,
    sample_rate: u32,
) -> (usize, usize) {
    let mut gaps: Vec<f64> = beat_times_song_s
        .windows(2)
        .filter_map(|w| {
            let d = w[1] - w[0];
            (d.is_finite() && d > 0.05 && d < 5.0).then_some(d)
        })
        .collect();
    let beat_song_s = if gaps.is_empty() {
        0.5 // 120 BPM fallback
    } else {
        gaps.sort_by(|a, b| a.total_cmp(b));
        let mid = gaps.len() / 2;
        if gaps.len() % 2 == 1 {
            gaps[mid]
        } else {
            0.5 * (gaps[mid - 1] + gaps[mid])
        }
    };
    let safe_speed = if speed.is_finite() {
        speed.clamp(0.25, 1.50)
    } else {
        1.0
    };
    let beat_wall_s = beat_song_s / safe_speed;
    let beat_frames = ((beat_wall_s * sample_rate as f64).round() as usize).max(1);
    let total_frames = if enabled { beat_frames * 4 } else { 0 };
    (total_frames, beat_frames)
}

// ---------------------------------------------------------------------------
// Engine creation & App state helpers
// ---------------------------------------------------------------------------

pub(super) fn create_practice_engine_with_hub(
    hub: WetAudioHub,
    io: Arc<PipeWireAudioIo>,
    tracks: BTreeMap<String, PathBuf>,
) -> PracticeRecEngine {
    let factory = Arc::new(FileBackingSourceFactory::new(tracks));
    PracticeRecEngine::new(hub, io, factory)
}

fn current_song_tracks_map(a: &App) -> BTreeMap<String, PathBuf> {
    a.song
        .as_ref()
        .map(|s| {
            s.tracks
                .iter()
                .map(|(k, v)| (k.clone(), PathBuf::from(v)))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn ensure_practice_engine_tracks(a: &mut App) {
    let slug = a.song.as_ref().map(|s| s.slug.as_str()).unwrap_or("");
    if a.practice_engine_slug == slug && a.practice_engine.is_some() {
        return;
    }
    if let Some(mut eng) = a.practice_engine.take() {
        let _ = eng.stop_review();
        let _ = eng.stop_capture();
    }
    let tracks = current_song_tracks_map(a);
    let mut eng = create_practice_engine_with_hub(
        a.practice_wet_hub.clone(),
        a.practice_audio_io.clone(),
        tracks,
    );
    eng.session_mut()
        .mixer_mut()
        .master_volume = (a.player.volume() / 100.0).clamp(0.0, 1.0) as f32;
    eng.session_mut().mixer_mut().master_muted = a.player.muted();
    a.practice_engine = Some(eng);
    a.practice_engine_slug = slug.to_string();
}

fn is_practice_bias_ready(a: &App) -> bool {
    a.bias_state != BiasWinState::Stopped
        && matches!(
            a.practice_wet_hub.bias_port_status(),
            BiasPortStatus::Ready { .. }
        )
        && a.practice_banner_override.is_none()
}

pub(super) fn is_practice_capturing(a: &App) -> bool {
    a.practice_engine
        .as_ref()
        .is_some_and(|e| {
            matches!(
                e.session().state(),
                EngineState::CountIn { .. } | EngineState::Capturing { .. }
            )
        })
}

pub(super) fn is_practice_reviewing(a: &App) -> bool {
    a.practice_engine
        .as_ref()
        .is_some_and(|e| matches!(e.session().state(), EngineState::Reviewing { .. }))
}

pub(super) fn is_practice_review_paused(a: &App) -> bool {
    a.practice_engine.as_ref().is_some_and(|e| {
        matches!(
            e.session().state(),
            EngineState::Reviewing { paused: true, .. }
        )
    })
}

pub(super) fn app_practice_speed_lock_active(a: &App) -> bool {
    let capturing = is_practice_capturing(a);
    let eng_locked = a
        .practice_engine
        .as_ref()
        .is_some_and(|e| e.speed_lock_active());
    practice_speed_lock_active(capturing || eng_locked)
}

pub(super) fn app_practice_locked_speed(a: &App) -> Option<f64> {
    a.practice_engine.as_ref().and_then(|e| e.locked_speed())
}

fn current_practice_beat_times(a: &App) -> Vec<f64> {
    let grid = current_beat_grid(a);
    grid.steps.iter().map(|s| s.start_s).collect()
}

fn resolve_active_practice_scope(a: &App) -> PracticeScope {
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
    };
    if a.loop_enabled {
        if let Some((la, lb)) = a.loop_range {
            if lb > la + 0.1 {
                return PracticeScope::Loop {
                    start_s: la,
                    end_s: lb,
                    label: format!("Loop {}–{}", fmt_time(la), fmt_time(lb)),
                };
            }
        }
    }
    let start_s = crate::practice_rec::resolve_full_song_start_s(a.cur_pos, dur);
    PracticeScope::FullSong {
        start_s,
        end_s: dur.max(start_s),
    }
}

fn stop_practice_poll_timer(a: &mut App) {
    if let Some(tid) = a.practice_poll_timer.take() {
        tid.remove();
    }
}

fn start_practice_poll_timer(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        stop_practice_poll_timer(&mut a);
    }
    let app_t = app.clone();
    let tid = glib::timeout_add_local(
        std::time::Duration::from_millis(PRACTICE_POLL_MS),
        move || {
            let events = {
                let mut a = app_t.borrow_mut();
                let Some(ref mut eng) = a.practice_engine else {
                    a.practice_poll_timer = None;
                    return ControlFlow::Break;
                };
                if matches!(
                    eng.session().state(),
                    EngineState::CountIn { .. } | EngineState::Capturing { .. }
                ) {
                    eng.drain_wet_events()
                } else if matches!(
                    eng.session().state(),
                    EngineState::Reviewing { paused: false, .. }
                ) {
                    match eng.step_review(PRACTICE_REVIEW_CHUNK_FRAMES) {
                        Ok(evs) => evs,
                        Err(e) => vec![PracticeEvent::Error(e)],
                    }
                } else {
                    Vec::new()
                }
            };

            let mut need_refresh = false;
            let mut need_rebuild_pills = false;
            let mut open_popover_on_complete = false;
            let mut stop_timer = false;
            let mut trigger_auto_switch = false;
            for ev in events {
                match ev {
                    PracticeEvent::Playhead { song_pos_s, .. }
                    | PracticeEvent::ReviewFrame { song_pos_s, .. } => {
                        let mut a = app_t.borrow_mut();
                        a.cur_pos = song_pos_s;
                        snap_tab_clock(&mut a, Some(song_pos_s));
                        need_refresh = true;
                    }
                    PracticeEvent::SceneCue { .. } => {
                        trigger_auto_switch = true;
                    }
                    PracticeEvent::PassCompleted { .. } => {
                        need_rebuild_pills = true;
                        need_refresh = true;
                    }
                    PracticeEvent::CaptureStopped { .. } => {
                        app_t.borrow_mut().practice_count_in_text = None;
                        need_rebuild_pills = true;
                        open_popover_on_complete = true;
                        stop_timer = true;
                        need_refresh = true;
                    }
                    PracticeEvent::ReviewEnded => {
                        stop_timer = true;
                        need_refresh = true;
                    }
                    PracticeEvent::BiasStatusBanner { message } => {
                        let mut a = app_t.borrow_mut();
                        a.practice_banner_override = message.filter(|m| !m.is_empty());
                        need_refresh = true;
                    }
                    PracticeEvent::CountInTick { beat_index, .. } => {
                        let mut a = app_t.borrow_mut();
                        a.practice_count_in_text = Some(format!("Count-in {}/4", beat_index + 1));
                        need_refresh = true;
                    }
                    PracticeEvent::CountInComplete => {
                        let mut a = app_t.borrow_mut();
                        a.practice_count_in_text = None;
                        need_refresh = true;
                    }
                    PracticeEvent::Error(msg) => {
                        eprintln!("practice engine error: {msg}");
                        let mut a = app_t.borrow_mut();
                        a.practice_error_msg = Some(msg);
                        need_refresh = true;
                    }
                    PracticeEvent::StateChanged(_) | PracticeEvent::MetronomeTick { .. } => {
                        need_refresh = true;
                    }
                }
            }
            if trigger_auto_switch {
                maybe_auto_switch(&app_t, true);
            }
            if need_rebuild_pills {
                rebuild_practice_pass_pills(&app_t);
            }
            if open_popover_on_complete {
                set_toolbar_dropdown_open(&app_t, ToolbarDropdown::Practice, true);
            }
            if need_refresh {
                let a = app_t.borrow();
                refresh_practice_ui(&a);
                refresh_player_widgets(&a);
            }
            let still_active = {
                let a = app_t.borrow();
                is_practice_capturing(&a) || (is_practice_reviewing(&a) && !is_practice_review_paused(&a))
            };
            if stop_timer || !still_active {
                app_t.borrow_mut().practice_poll_timer = None;
                ControlFlow::Break
            } else {
                ControlFlow::Continue
            }
        },
    );
    app.borrow_mut().practice_poll_timer = Some(tid);
}

// ---------------------------------------------------------------------------
// Public actions called from transport, hotkeys, Record drawer, Song switch
// ---------------------------------------------------------------------------

pub(super) fn toggle_practice_capture(app: &Rc<RefCell<App>>) {
    let was_capturing = is_practice_capturing(&app.borrow());
    if was_capturing {
        {
            let mut a = app.borrow_mut();
            stop_practice_poll_timer(&mut a);
            if let Some(ref mut eng) = a.practice_engine {
                let _ = eng.stop_capture();
            }
            refresh_practice_ui(&a);
        }
        set_toolbar_dropdown_open(app, ToolbarDropdown::Practice, true);
        return;
    }

    let started = {
        let mut a = app.borrow_mut();
        let port_status = a.practice_wet_hub.refresh_bias_status();
        if a.bias_state == BiasWinState::Stopped
            || !matches!(port_status, BiasPortStatus::Ready { .. })
        {
            a.practice_banner_override = Some(BIAS_UNAVAILABLE_BANNER.to_string());
            refresh_practice_ui(&a);
            return;
        }
        a.practice_banner_override = None;
        a.practice_count_in_text = None;
        a.practice_error_msg = None;
        ensure_practice_engine_tracks(&mut a);
        let Some(ref song) = a.song else {
            return;
        };
        let slug = song.slug.clone();
        let dur = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            song.duration
        };
        let scope = resolve_active_practice_scope(&a);
        let speed = effective_playback_speed(a.loop_enabled, a.loop_speed);
        let transpose = a.player.transpose();
        let mix_mode = a.cur_mode.clone();
        let latency_offset_ms = a.practice_latency_ms;
        let beat_times_song_s = current_practice_beat_times(&a);
        let (count_in_frames, count_in_beat_frames) = compute_practice_count_in_frames(
            a.loop_count_in,
            &beat_times_song_s,
            speed,
            crate::audio_io::SAMPLE_RATE,
        );
        let silent_count_in = a.loop_silent_count_in;
        let cfg = CaptureConfig {
            song_slug: slug,
            song_duration_s: dur,
            scope,
            playhead_s: a.cur_pos,
            locked: LockedPlaybackSettings::clamped(speed, transpose),
            mix_mode,
            latency_offset_ms,
            beat_times_song_s,
            count_in_frames,
            count_in_beat_frames,
            silent_count_in,
        };
        cancel_loop_count_in(&mut a);
        a.last_loop_check_pos = None;
        a.player.pause();
        a.cur_playing = false;
        a.anim_active = false;
        sync_play_metronome(&a);
        let ok = if let Some(ref mut eng) = a.practice_engine {
            match eng.start_capture(cfg) {
                Ok(evs) => {
                    if evs.iter().any(|e| {
                        matches!(
                            e,
                            PracticeEvent::BiasStatusBanner {
                                message: Some(_)
                            }
                        )
                    }) {
                        a.practice_banner_override = Some(BIAS_UNAVAILABLE_BANNER.to_string());
                        false
                    } else {
                        true
                    }
                }
                Err(err) => {
                    eprintln!("practice capture failed: {err}");
                    a.practice_banner_override = Some(BIAS_UNAVAILABLE_BANNER.to_string());
                    false
                }
            }
        } else {
            false
        };
        refresh_practice_ui(&a);
        refresh_player_widgets(&a);
        ok
    };

    // Auto-open/pin Practice popover on capture start.
    set_toolbar_dropdown_open(app, ToolbarDropdown::Practice, true);
    if started {
        start_practice_poll_timer(app);
    }
}

pub(super) fn toggle_practice_review(app: &Rc<RefCell<App>>) {
    let mut need_poll = false;
    {
        let mut a = app.borrow_mut();
        if is_practice_capturing(&a) {
            return;
        }
        ensure_practice_engine_tracks(&mut a);
        let mix_mode = a.cur_mode.clone();
        let cur_state = a
            .practice_engine
            .as_ref()
            .map(|e| e.session().state().clone())
            .unwrap_or(EngineState::Idle);
        match cur_state {
            EngineState::Reviewing { paused: false, .. } => {
                if let Some(ref mut eng) = a.practice_engine {
                    let _ = eng.session_mut().set_review_paused(true);
                }
                stop_practice_poll_timer(&mut a);
            }
            EngineState::Reviewing { paused: true, .. } => {
                if let Some(ref mut eng) = a.practice_engine {
                    let _ = eng.session_mut().set_review_paused(false);
                }
                need_poll = true;
            }
            _ => {
                let has_selected = a
                    .practice_engine
                    .as_ref()
                    .is_some_and(|e| e.session().store().selected().is_some());
                if !has_selected {
                    return;
                }
                a.player.pause();
                a.cur_playing = false;
                a.anim_active = false;
                sync_play_metronome(&a);
                if let Some(ref mut eng) = a.practice_engine {
                    if let Err(err) = eng.start_review(&mix_mode) {
                        eprintln!("practice review start failed: {err}");
                    } else {
                        need_poll = true;
                    }
                }
            }
        }
        refresh_practice_ui(&a);
        refresh_player_widgets(&a);
    }
    if need_poll {
        start_practice_poll_timer(app);
    }
}

pub(super) fn stop_practice_review_and_resume_mpv(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        stop_practice_poll_timer(&mut a);
        if let Some(ref mut eng) = a.practice_engine {
            let _ = eng.stop_review();
        }
        refresh_practice_ui(&a);
    }
    toggle_full_song_play(app);
}

pub(super) fn stop_practice_for_rec_drawer(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    let plan = teardown_plan_for_rec_drawer_open(
        is_practice_capturing(&a),
        is_practice_reviewing(&a),
    );
    if !plan.stop_capture && !plan.stop_review {
        return;
    }
    stop_practice_poll_timer(&mut a);
    if let Some(ref mut eng) = a.practice_engine {
        if plan.stop_capture {
            let _ = eng.stop_capture();
        }
        if plan.stop_review {
            let _ = eng.stop_review();
        }
    }
    refresh_practice_ui(&a);
}

pub(super) fn stop_practice_for_song_switch(a: &mut App, next_slug: &str) {
    let slug_changed = a.practice_engine_slug != next_slug;
    let plan = teardown_plan_for_song_switch(
        is_practice_capturing(a),
        is_practice_reviewing(a),
        slug_changed,
    );
    if !plan.stop_capture && !plan.stop_review && !plan.clear_passes {
        return;
    }
    stop_practice_poll_timer(a);
    if let Some(ref mut eng) = a.practice_engine {
        let _ = eng.on_song_switch(next_slug);
    }
    if slug_changed {
        a.practice_engine = None;
        a.practice_engine_slug.clear();
    }
    refresh_practice_ui(a);
}

pub(super) fn handle_practice_mix_change(a: &mut App, mix_mode: &str) {
    if !is_practice_reviewing(a) {
        return;
    }
    if let Some(ref mut eng) = a.practice_engine {
        if let Err(err) = eng.hot_swap_mix(mix_mode) {
            eprintln!("practice mix hot-swap failed: {err}");
        }
    }
    refresh_practice_ui(a);
}

pub(super) fn select_practice_pass(app: &Rc<RefCell<App>>, pass_id: u64) {
    let mut a = app.borrow_mut();
    if let Some(ref mut eng) = a.practice_engine {
        let _ = eng.session_mut().store_mut().select_by_id(pass_id);
    }
    refresh_practice_ui(&a);
}

pub(super) fn clear_practice_passes(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        stop_practice_poll_timer(&mut a);
        a.practice_count_in_text = None;
        a.practice_error_msg = None;
        if let Some(ref mut eng) = a.practice_engine {
            let _ = eng.stop_review();
            eng.session_mut().clear_passes();
        }
        refresh_practice_ui(&a);
    }
    rebuild_practice_pass_pills(app);
}

pub(super) fn set_practice_solo(app: &Rc<RefCell<App>>, mode: SoloMode) {
    let mut a = app.borrow_mut();
    if let Some(ref mut eng) = a.practice_engine {
        eng.session_mut().mixer_mut().set_solo_mode(mode);
    }
    refresh_practice_ui(&a);
}

pub(super) fn toggle_practice_mute_rec(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    if let Some(ref mut eng) = a.practice_engine {
        let next = !eng.session().mixer().mute_rec;
        eng.session_mut().mixer_mut().set_mute_rec(next);
    }
    refresh_practice_ui(&a);
}

pub(super) fn set_practice_ab_balance(app: &Rc<RefCell<App>>, val: u8) {
    let mut a = app.borrow_mut();
    if a.syncing_practice_ui.get() {
        return;
    }
    if let Some(ref mut eng) = a.practice_engine {
        eng.session_mut().mixer_mut().set_ab_balance(val);
    }
    refresh_practice_ui(&a);
}

pub(super) fn step_practice_latency(app: &Rc<RefCell<App>>, delta: i32) {
    let mut a = app.borrow_mut();
    let next = prefs::clamp_practice_latency_ms(a.practice_latency_ms + delta);
    a.practice_latency_ms = next;
    let beats = current_practice_beat_times(&a);
    if let Some(ref mut eng) = a.practice_engine {
        if let Some(pass) = eng.session_mut().store_mut().selected_mut() {
            let _ = pass.set_latency_offset_ms(next, &beats);
        }
    }
    save_current_prefs(&a);
    refresh_practice_ui(&a);
}

pub(super) fn apply_practice_auto_latency(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    let beats = current_practice_beat_times(&a);
    let detected = a
        .practice_engine
        .as_mut()
        .and_then(|eng| {
            eng.session_mut()
                .store_mut()
                .selected_mut()
                .and_then(|pass| pass.auto_align_latency(&beats).ok().flatten())
        });
    if let Some(ms) = detected {
        if let Some(next) = prefs::auto_apply_practice_latency(a.practice_latency_ms, ms) {
            a.practice_latency_ms = next;
            save_current_prefs(&a);
        }
    }
    refresh_practice_ui(&a);
}

fn scrub_practice_to_fraction(app: &Rc<RefCell<App>>, frac: f64, windowed: bool) {
    let frac = frac.clamp(0.0, 1.0);
    let mut a = app.borrow_mut();
    let target_frac = if windowed {
        selected_pass_viewport(&a)
            .map(|(_, vp, _)| viewport_frac_to_full_frac(frac, &vp))
            .unwrap_or(frac)
    } else {
        frac
    };
    let Some(ref mut eng) = a.practice_engine else {
        return;
    };
    let Some(total_frames) = eng.session().store().selected().map(|p| p.audio.frames()) else {
        return;
    };
    if total_frames == 0 {
        return;
    }
    let frame = ((total_frames as f64) * target_frac).round() as usize;
    let _ = eng.session_mut().seek_review(frame.min(total_frames));
    refresh_practice_ui(&a);
}

// ---------------------------------------------------------------------------
// Variant D Cairo drawing: BeatGrid waveform, Lollipop plot, overview strip
// ---------------------------------------------------------------------------

fn active_pass_playhead_frac(a: &App) -> Option<f64> {
    let eng = a.practice_engine.as_ref()?;
    let pass = eng.session().store().selected()?;
    let total = pass.audio.frames().max(1);
    let frame = eng.session().review_cursor_frame().unwrap_or(0);
    Some((frame as f64 / total as f64).clamp(0.0, 1.0))
}

fn selected_pass_viewport(a: &App) -> Option<(&PracticePass, GrooveViewport, f64)> {
    let eng = a.practice_engine.as_ref()?;
    let pass = eng.session().store().selected()?;
    let playhead_frac = active_pass_playhead_frac(a).unwrap_or(0.0);
    let total_beats = pass.groove.offsets.len();
    let vp = compute_beat_viewport(total_beats, playhead_frac * total_beats as f64);
    Some((pass, vp, playhead_frac))
}

fn draw_practice_waveform(a: &App, cr: &Context, w: f64, h: f64) {
    cr.set_source_rgb(0.071, 0.071, 0.071); // #121212
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let Some((pass, vp, playhead_frac)) = selected_pass_viewport(a) else {
        return;
    };
    let pad_x = 8.0;
    let inner_w = (w - pad_x * 2.0).max(1.0);
    let mid_y = h * 0.5;
    let peaks = &pass.peaks.peaks;
    let n = peaks.len();
    let range = viewport_frac_range(&vp);

    // Waveform bars (sliced to the visible beat window when > 32 beats)
    if n > 0 {
        let start_i = ((n as f64) * range.start_frac).floor() as usize;
        let end_i = ((n as f64) * range.end_frac).ceil() as usize;
        let start_i = start_i.min(n.saturating_sub(1));
        let end_i = end_i.clamp(start_i + 1, n);
        let vis_peaks = &peaks[start_i..end_i];
        let step_w = inner_w / vis_peaks.len() as f64;
        let bar_w = (step_w * 0.72).max(1.0);
        for (i, &pk) in vis_peaks.iter().enumerate() {
            let x = pad_x + i as f64 * step_w;
            let amp = (pk as f64).clamp(0.0, 1.0) * (h * 0.40);
            cr.set_source_rgba(0.361, 0.741, 0.722, 0.55); // #5cbdb8
            cr.rectangle(x, mid_y - amp, bar_w, amp * 2.0);
            let _ = cr.fill();
        }
    }

    // BeatGrid rush/drag corridors & ticks
    let offsets = &pass.groove.offsets;
    if !offsets.is_empty() {
        let vis = (vp.window_end.saturating_sub(vp.window_start)).max(1) as f64;

        for (local_i, off) in offsets[vp.window_start..vp.window_end].iter().enumerate() {
            let bx = pad_x + ((local_i as f64 + 0.5) / vis) * inner_w;
            let (r, g, b) = beat_delta_rgb(off.delta_ms);
            let shift_px = (off.delta_ms / LOLLIPOP_MAX_MS).clamp(-1.0, 1.0) * 14.0;
            let ox = (bx + shift_px).clamp(pad_x, w - pad_x);

            // Rush / drag corridor
            cr.set_source_rgba(r, g, b, 0.24);
            let x0 = bx.min(ox);
            cr.rectangle(x0, 2.0, (bx - ox).abs().max(1.0), h - 4.0);
            let _ = cr.fill();

            // BeatGrid vertical line
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
            cr.set_line_width(1.0);
            cr.move_to(bx, 0.0);
            cr.line_to(bx, h);
            let _ = cr.stroke();

            // Per-beat ms delta label
            let lbl = format!("{:+.0}", off.delta_ms);
            cr.set_source_rgb(r, g, b);
            cr.set_font_size(8.0);
            cr.move_to((bx - 8.0).max(2.0), h - 3.0);
            let _ = cr.show_text(&lbl);
        }
    }

    // Playhead mapped into the active beat window
    let local_frac = full_frac_to_viewport_frac(playhead_frac, &vp);
    let px = pad_x + local_frac * inner_w;
    cr.set_source_rgb(0.965, 0.722, 0.290); // #f6b84a
    cr.set_line_width(1.5);
    cr.move_to(px, 0.0);
    cr.line_to(px, h);
    let _ = cr.stroke();
}

fn draw_practice_lollipop(a: &App, cr: &Context, w: f64, h: f64) {
    cr.set_source_rgb(0.071, 0.071, 0.071); // #121212
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let pad_left = 30.0;
    let pad_right = 8.0;
    let inner_w = (w - pad_left - pad_right).max(1.0);
    let mid_y = h * 0.5;
    let scale_y = h * 0.42;

    // ±8 ms green pocket band
    let band_h = (POCKET_BEAT_MS / LOLLIPOP_MAX_MS) * scale_y;
    cr.set_source_rgba(0.239, 0.780, 0.459, 0.14);
    cr.rectangle(pad_left, mid_y - band_h, inner_w, band_h * 2.0);
    let _ = cr.fill();

    // 0 ms center line
    cr.set_source_rgb(0.20, 0.20, 0.20);
    cr.set_line_width(1.0);
    cr.move_to(pad_left, mid_y);
    cr.line_to(pad_left + inner_w, mid_y);
    let _ = cr.stroke();

    // Axis labels
    cr.set_source_rgb(0.431, 0.431, 0.431); // #6e6e6e
    cr.set_font_size(8.0);
    cr.move_to(2.0, 10.0);
    let _ = cr.show_text("early");
    cr.move_to(2.0, mid_y + 3.0);
    let _ = cr.show_text("0ms");
    cr.move_to(2.0, h - 4.0);
    let _ = cr.show_text("late");

    let Some((pass, vp, _)) = selected_pass_viewport(a) else {
        return;
    };
    let offsets = &pass.groove.offsets;
    if offsets.is_empty() {
        return;
    }

    let vis = (vp.window_end.saturating_sub(vp.window_start)).max(1) as f64;

    for (local_i, off) in offsets[vp.window_start..vp.window_end].iter().enumerate() {
        let bx = pad_left + ((local_i as f64 + 0.5) / vis) * inner_w;
        let clamped = off.delta_ms.clamp(-LOLLIPOP_MAX_MS, LOLLIPOP_MAX_MS);
        let y = mid_y + (clamped / LOLLIPOP_MAX_MS) * scale_y;
        let (r, g, b) = beat_delta_rgb(off.delta_ms);

        cr.set_source_rgb(r, g, b);
        cr.set_line_width(1.5);
        cr.move_to(bx, mid_y);
        cr.line_to(bx, y);
        let _ = cr.stroke();

        cr.arc(bx, y, 2.7, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

fn draw_practice_overview(a: &App, cr: &Context, w: f64, h: f64) {
    cr.set_source_rgb(0.071, 0.071, 0.071);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let Some((pass, vp, playhead_frac)) = selected_pass_viewport(a) else {
        return;
    };
    let offsets = &pass.groove.offsets;
    let total_beats = offsets.len();
    if total_beats == 0 {
        return;
    }

    let win_x0 = (vp.window_start as f64 / total_beats as f64) * w;
    let win_x1 = (vp.window_end as f64 / total_beats as f64) * w;

    // Active 32-beat window highlight
    cr.set_source_rgba(0.361, 0.741, 0.722, 0.18);
    cr.rectangle(win_x0, 0.0, (win_x1 - win_x0).max(2.0), h);
    let _ = cr.fill();

    // Per-beat dots across full pass
    for (i, off) in offsets.iter().enumerate() {
        let x = ((i as f64 + 0.5) / total_beats as f64) * w;
        let (r, g, b) = beat_delta_rgb(off.delta_ms);
        cr.set_source_rgb(r, g, b);
        cr.rectangle(x - 1.0, 3.0, 2.0, h - 6.0);
        let _ = cr.fill();
    }

    // Playhead
    let px = playhead_frac * w;
    cr.set_source_rgb(0.965, 0.722, 0.290);
    cr.set_line_width(1.5);
    cr.move_to(px, 0.0);
    cr.line_to(px, h);
    let _ = cr.stroke();
}

// ---------------------------------------------------------------------------
// Variant D GTK4 widget construction & refresh
// ---------------------------------------------------------------------------

pub(super) fn build_practice_rec_btn(app: &Rc<RefCell<App>>) -> Button {
    let btn = Button::with_label("Rec");
    btn.add_css_class("practice-rec-btn");
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    btn.set_valign(Align::Center);
    let app_c = app.clone();
    btn.connect_clicked(move |_| toggle_practice_capture(&app_c));
    btn
}

pub(super) fn build_practice_toolbar_btn(app: &Rc<RefCell<App>>) -> Button {
    let btn = Button::with_label("Practice");
    btn.add_css_class("practice-toolbar-btn");
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    btn.set_valign(Align::Center);
    btn.set_tooltip_text(Some("Practice Recording & Groove Self-Review"));
    let app_c = app.clone();
    btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_c, ToolbarDropdown::Practice);
    });
    btn
}

pub(super) fn build_practice_drawer(app: &Rc<RefCell<App>>, anchor_btn: &Button) -> gtk4::Box {
    let drawer = gtk4::Box::new(Orientation::Vertical, 8);
    drawer.add_css_class("practice-drawer");
    drawer.set_visible(false);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Practice, anchor_btn, &drawer);

    // 1. Header row: title + scope chip + pocket summary
    let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let title = Label::builder().label("Practice Recording").xalign(0.0).build();
    title.add_css_class("practice-hdr-title");
    let scope_chip = Label::builder().label("Full Song").build();
    scope_chip.add_css_class("practice-scope-chip");
    let summary_lbl = Label::builder().label("No pass").xalign(1.0).hexpand(true).build();
    summary_lbl.add_css_class("practice-summary-lbl");
    hdr.append(&title);
    hdr.append(&scope_chip);
    hdr.append(&summary_lbl);
    drawer.append(&hdr);

    // 2. Conditional BIAS FX 2 unavailable banner + Launch BIAS
    let bias_banner = gtk4::Box::new(Orientation::Horizontal, 6);
    bias_banner.add_css_class("practice-bias-banner");
    let bias_banner_lbl = Label::builder()
        .label(BIAS_UNAVAILABLE_BANNER)
        .xalign(0.0)
        .hexpand(true)
        .build();
    bias_banner_lbl.add_css_class("practice-bias-banner-lbl");
    let launch_bias_btn = Button::with_label("Launch BIAS");
    launch_bias_btn.add_css_class("practice-small-btn");
    launch_bias_btn.set_focusable(false);
    launch_bias_btn.set_focus_on_click(false);
    let app_lb = app.clone();
    launch_bias_btn.connect_clicked(move |_| toggle_bias_power(&app_lb));
    bias_banner.append(&bias_banner_lbl);
    bias_banner.append(&launch_bias_btn);
    bias_banner.set_visible(false);
    drawer.append(&bias_banner);

    // 3. Pass selector row: Pass 1-3 pills + ↻ New Pass + Clear
    let pass_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let pass_pills_box = gtk4::Box::new(Orientation::Horizontal, 4);
    pass_pills_box.set_hexpand(true);
    let new_pass_btn = Button::with_label("↻ New Pass");
    new_pass_btn.add_css_class("practice-small-btn");
    new_pass_btn.set_focusable(false);
    new_pass_btn.set_focus_on_click(false);
    let app_np = app.clone();
    new_pass_btn.connect_clicked(move |_| toggle_practice_capture(&app_np));
    let clear_btn = Button::with_label("Clear");
    clear_btn.add_css_class("practice-ghost-btn");
    clear_btn.set_focusable(false);
    clear_btn.set_focus_on_click(false);
    let app_cl = app.clone();
    clear_btn.connect_clicked(move |_| clear_practice_passes(&app_cl));
    pass_row.append(&pass_pills_box);
    pass_row.append(&new_pass_btn);
    pass_row.append(&clear_btn);
    drawer.append(&pass_row);

    // 4. Empty state OR Cairo BeatGrid waveform + Lollipop plot (+ >32-beat overview)
    let empty_lbl = Label::builder()
        .label("No wet Practice Recording yet — click Rec in transport or ↻ New Pass.")
        .xalign(0.5)
        .wrap(true)
        .build();
    empty_lbl.add_css_class("practice-empty-lbl");
    drawer.append(&empty_lbl);

    let plots_box = gtk4::Box::new(Orientation::Vertical, 4);
    let waveform_da = DrawingArea::new();
    waveform_da.add_css_class("practice-canvas");
    waveform_da.set_content_height(54);
    waveform_da.set_hexpand(true);
    let app_wf = app.clone();
    waveform_da.set_draw_func(move |_da, cr, w, h| {
        draw_practice_waveform(&app_wf.borrow(), cr, w as f64, h as f64);
    });
    let wf_click = GestureClick::new();
    let app_wfc = app.clone();
    let wf_ref = waveform_da.clone();
    wf_click.connect_pressed(move |_, _, x, _| {
        let w = wf_ref.width().max(1) as f64;
        scrub_practice_to_fraction(&app_wfc, x / w, true);
    });
    waveform_da.add_controller(wf_click);

    let lollipop_da = DrawingArea::new();
    lollipop_da.add_css_class("practice-canvas");
    lollipop_da.set_content_height(62);
    lollipop_da.set_hexpand(true);
    let app_lp = app.clone();
    lollipop_da.set_draw_func(move |_da, cr, w, h| {
        draw_practice_lollipop(&app_lp.borrow(), cr, w as f64, h as f64);
    });

    let overview_da = DrawingArea::new();
    overview_da.add_css_class("practice-canvas");
    overview_da.set_content_height(18);
    overview_da.set_hexpand(true);
    overview_da.set_visible(false);
    let app_ov = app.clone();
    overview_da.set_draw_func(move |_da, cr, w, h| {
        draw_practice_overview(&app_ov.borrow(), cr, w as f64, h as f64);
    });
    let ov_click = GestureClick::new();
    let app_ovc = app.clone();
    let ov_ref = overview_da.clone();
    ov_click.connect_pressed(move |_, _, x, _| {
        let w = ov_ref.width().max(1) as f64;
        scrub_practice_to_fraction(&app_ovc, x / w, false);
    });
    overview_da.add_controller(ov_click);

    plots_box.append(&waveform_da);
    plots_box.append(&lollipop_da);
    plots_box.append(&overview_da);
    plots_box.set_visible(false);
    drawer.append(&plots_box);

    // 5. Self-review controls: ▶ Review / ❚❚ Pause, Mix | Both | Rec, Mute Rec
    let rev_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let review_btn = Button::with_label("▶ Review");
    review_btn.add_css_class("practice-small-btn");
    review_btn.set_focusable(false);
    review_btn.set_focus_on_click(false);
    let app_rv = app.clone();
    review_btn.connect_clicked(move |_| toggle_practice_review(&app_rv));

    let solo_box = gtk4::Box::new(Orientation::Horizontal, 0);
    solo_box.add_css_class("practice-seg-group");
    let solo_mix_btn = Button::with_label("Mix");
    let solo_both_btn = Button::with_label("Both");
    let solo_rec_btn = Button::with_label("Rec");
    for (b, mode) in [
        (&solo_mix_btn, SoloMode::Mix),
        (&solo_both_btn, SoloMode::Both),
        (&solo_rec_btn, SoloMode::Rec),
    ] {
        b.add_css_class("practice-seg-btn");
        b.set_focusable(false);
        b.set_focus_on_click(false);
        let app_s = app.clone();
        b.connect_clicked(move |_| set_practice_solo(&app_s, mode));
        solo_box.append(b);
    }

    let mute_rec_btn = Button::with_label("Mute Rec");
    mute_rec_btn.add_css_class("practice-small-btn");
    mute_rec_btn.set_focusable(false);
    mute_rec_btn.set_focus_on_click(false);
    let app_mr = app.clone();
    mute_rec_btn.connect_clicked(move |_| toggle_practice_mute_rec(&app_mr));

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    rev_row.append(&review_btn);
    rev_row.append(&spacer);
    rev_row.append(&solo_box);
    rev_row.append(&mute_rec_btn);
    drawer.append(&rev_row);

    // 6. Full-width horizontal A/B crossfade slider (<Audio Mix> <-> Rec)
    let ab_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let ab_mix_lbl = Label::builder().label("Full").xalign(0.0).build();
    ab_mix_lbl.add_css_class("practice-ab-lbl");
    let ab_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    ab_scale.set_value(50.0);
    ab_scale.set_draw_value(false);
    ab_scale.set_hexpand(true);
    ab_scale.set_focusable(false);
    ab_scale.add_css_class("practice-ab-scale");
    let app_ab = app.clone();
    let syncing_ab = app.borrow().syncing_practice_ui.clone();
    ab_scale.connect_value_changed(move |sc| {
        if syncing_ab.get() {
            return;
        }
        let v = sc.value().round().clamp(0.0, 100.0) as u8;
        set_practice_ab_balance(&app_ab, v);
    });
    let ab_rec_lbl = Label::builder().label("Rec").xalign(1.0).build();
    ab_rec_lbl.add_css_class("practice-ab-lbl");
    ab_row.append(&ab_mix_lbl);
    ab_row.append(&ab_scale);
    ab_row.append(&ab_rec_lbl);
    drawer.append(&ab_row);

    // 7. Latency Offset stepper (−5, −1, ±ms, +1, +5) + Auto
    let lat_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let lat_title = Label::builder()
        .label("Latency Offset")
        .xalign(0.0)
        .hexpand(true)
        .build();
    lat_title.add_css_class("practice-lat-lbl");
    lat_row.append(&lat_title);

    for (lbl, delta) in [("−5", -5), ("−1", -1)] {
        let b = Button::with_label(lbl);
        b.add_css_class("practice-step-btn");
        b.set_focusable(false);
        b.set_focus_on_click(false);
        let app_d = app.clone();
        b.connect_clicked(move |_| step_practice_latency(&app_d, delta));
        lat_row.append(&b);
    }

    let lat_val_lbl = Label::builder().label("+0 ms").xalign(0.5).build();
    lat_val_lbl.add_css_class("practice-lat-val");
    lat_val_lbl.set_width_chars(7);
    lat_row.append(&lat_val_lbl);

    for (lbl, delta) in [("+1", 1), ("+5", 5)] {
        let b = Button::with_label(lbl);
        b.add_css_class("practice-step-btn");
        b.set_focusable(false);
        b.set_focus_on_click(false);
        let app_d = app.clone();
        b.connect_clicked(move |_| step_practice_latency(&app_d, delta));
        lat_row.append(&b);
    }

    let auto_lat_btn = Button::with_label("Auto");
    auto_lat_btn.add_css_class("practice-small-btn");
    auto_lat_btn.set_focusable(false);
    auto_lat_btn.set_focus_on_click(false);
    auto_lat_btn.set_tooltip_text(Some(AUTO_LATENCY_TOOLTIP));
    let app_al = app.clone();
    auto_lat_btn.connect_clicked(move |_| apply_practice_auto_latency(&app_al));
    lat_row.append(&auto_lat_btn);
    drawer.append(&lat_row);

    {
        let mut a = app.borrow_mut();
        a.practice_scope_chip = Some(scope_chip);
        a.practice_summary_lbl = Some(summary_lbl);
        a.practice_bias_banner = Some(bias_banner);
        a.practice_pass_pills_box = Some(pass_pills_box);
        a.practice_new_pass_btn = Some(new_pass_btn);
        a.practice_clear_btn = Some(clear_btn);
        a.practice_empty_lbl = Some(empty_lbl);
        a.practice_plots_box = Some(plots_box);
        a.practice_waveform_da = Some(waveform_da);
        a.practice_lollipop_da = Some(lollipop_da);
        a.practice_overview_da = Some(overview_da);
        a.practice_review_btn = Some(review_btn);
        a.practice_solo_mix_btn = Some(solo_mix_btn);
        a.practice_solo_both_btn = Some(solo_both_btn);
        a.practice_solo_rec_btn = Some(solo_rec_btn);
        a.practice_mute_rec_btn = Some(mute_rec_btn);
        a.practice_ab_mix_lbl = Some(ab_mix_lbl);
        a.practice_ab_scale = Some(ab_scale);
        a.practice_lat_val_lbl = Some(lat_val_lbl);
        a.practice_auto_lat_btn = Some(auto_lat_btn);
    }

    drawer
}

pub(super) fn refresh_practice_toolbar_btn(a: &App) {
    let Some(ref btn) = a.practice_btn else {
        return;
    };
    let pinned = a.dropdowns.is_pinned(ToolbarDropdown::Practice);
    let capturing = is_practice_capturing(a);
    let has_passes = a
        .practice_engine
        .as_ref()
        .is_some_and(|e| !e.session().store().is_empty());
    btn.remove_css_class("pinned");
    btn.remove_css_class("live");
    btn.remove_css_class("has-rec");
    if capturing {
        btn.add_css_class("live");
    } else if pinned {
        btn.add_css_class("pinned");
    } else if has_passes {
        btn.add_css_class("has-rec");
    }
}

pub(super) fn refresh_practice_ui(a: &App) {
    let capturing = is_practice_capturing(a);
    let reviewing = is_practice_reviewing(a);
    let rev_paused = is_practice_review_paused(a);
    let bias_running = is_practice_bias_ready(a);
    let has_passes = a
        .practice_engine
        .as_ref()
        .is_some_and(|e| !e.session().store().is_empty());
    let selected_pass = a
        .practice_engine
        .as_ref()
        .and_then(|e| e.session().store().selected());

    // Center transport Rec button
    if let Some(ref btn) = a.practice_rec_btn {
        let st = practice_rec_btn_state(capturing, has_passes, bias_running);
        btn.set_label(st.label);
        btn.set_sensitive(st.sensitive);
        btn.set_tooltip_text(Some(st.tooltip));
        btn.remove_css_class("live");
        btn.remove_css_class("has-rec");
        if st.is_live {
            btn.add_css_class("live");
        } else if has_passes {
            btn.add_css_class("has-rec");
        }
    }

    // Centered meta slot badge (count-in, error, or BIAS unavailable banner)
    if let Some(ref lbl) = a.count_in_lbl {
        if a.play_metro.count_in_status().is_none() {
            if let Some(ref ci) = a.practice_count_in_text {
                lbl.set_text(ci);
                lbl.set_visible(true);
            } else if let Some(ref err) = a.practice_error_msg {
                lbl.set_text(err);
                lbl.set_visible(true);
            } else if !bias_running && !capturing {
                lbl.set_text(
                    a.practice_banner_override
                        .as_deref()
                        .unwrap_or(BIAS_UNAVAILABLE_BANNER),
                );
                lbl.set_visible(true);
            } else {
                lbl.set_visible(false);
            }
        }
    }

    refresh_practice_toolbar_btn(a);

    // Header chips
    if let Some(ref sc) = a.practice_scope_chip {
        let loop_r = if a.loop_enabled { a.loop_range } else { None };
        sc.set_text(&format_scope_chip(selected_pass.map(|p| &p.scope), loop_r));
    }
    if let Some(ref sum) = a.practice_summary_lbl {
        if let Some(ref ci) = a.practice_count_in_text {
            sum.set_text(ci);
        } else if let Some(ref err) = a.practice_error_msg {
            sum.set_text(err);
        } else {
            sum.set_text(&format_pocket_summary(selected_pass.map(|p| &p.groove)));
        }
    }

    // BIAS unavailable banner
    if let Some(ref banner) = a.practice_bias_banner {
        banner.set_visible(!bias_running);
    }

    // New Pass / Stop button
    if let Some(ref np) = a.practice_new_pass_btn {
        np.set_label(if capturing { "■ Stop" } else { "↻ New Pass" });
        np.set_sensitive(capturing || bias_running);
    }
    if let Some(ref cl) = a.practice_clear_btn {
        cl.set_sensitive(!capturing && has_passes);
    }

    // Empty vs Plots (+ >32-beat overview strip)
    let has_selected = selected_pass.is_some();
    if let Some(ref emp) = a.practice_empty_lbl {
        emp.set_visible(!has_selected && !capturing);
    }
    if let Some(ref pb) = a.practice_plots_box {
        pb.set_visible(has_selected);
    }
    if let Some(ref ov) = a.practice_overview_da {
        let total_beats = selected_pass.map(|p| p.groove.offsets.len()).unwrap_or(0);
        ov.set_visible(should_show_overview_strip(total_beats));
        ov.queue_draw();
    }
    if let Some(ref wf) = a.practice_waveform_da {
        wf.queue_draw();
    }
    if let Some(ref lp) = a.practice_lollipop_da {
        lp.queue_draw();
    }

    // Self-review controls
    if let Some(ref rv) = a.practice_review_btn {
        rv.set_sensitive(!capturing && has_selected);
        if reviewing && !rev_paused {
            rv.set_label("❚❚ Pause");
            rv.add_css_class("cyan-on");
        } else {
            rv.set_label("▶ Review");
            rv.remove_css_class("cyan-on");
        }
    }

    let mixer = a
        .practice_engine
        .as_ref()
        .map(|e| *e.session().mixer())
        .unwrap_or_default();
    for (b_opt, mode) in [
        (&a.practice_solo_mix_btn, SoloMode::Mix),
        (&a.practice_solo_both_btn, SoloMode::Both),
        (&a.practice_solo_rec_btn, SoloMode::Rec),
    ] {
        if let Some(b) = b_opt {
            if mixer.solo_mode == mode {
                b.add_css_class("seg-on");
            } else {
                b.remove_css_class("seg-on");
            }
        }
    }
    if let Some(ref mr) = a.practice_mute_rec_btn {
        if mixer.mute_rec {
            mr.set_label("Rec Muted");
            mr.add_css_class("red-on");
        } else {
            mr.set_label("Mute Rec");
            mr.remove_css_class("red-on");
        }
    }
    if let Some(ref lbl) = a.practice_ab_mix_lbl {
        lbl.set_text(crate::song_catalog::track_title(&a.cur_mode));
    }
    if let Some(ref sc) = a.practice_ab_scale {
        let target = mixer.ab_balance as f64;
        if (sc.value() - target).abs() >= 0.5 {
            a.syncing_practice_ui.set(true);
            sc.set_value(target);
            a.syncing_practice_ui.set(false);
        }
    }

    // Latency offset readout
    let lat_ms = selected_pass
        .map(|p| p.groove.latency_offset_ms)
        .unwrap_or(a.practice_latency_ms);
    if let Some(ref lv) = a.practice_lat_val_lbl {
        lv.set_text(&format_latency_ms(lat_ms));
    }
    if let Some(ref ab) = a.practice_auto_lat_btn {
        ab.set_sensitive(has_selected);
    }
}

pub(super) fn rebuild_practice_pass_pills(app: &Rc<RefCell<App>>) {
    let (pills_box_opt, passes, selected_id) = {
        let a = app.borrow();
        let Some(ref box_w) = a.practice_pass_pills_box else {
            return;
        };
        let list: Vec<(u64, String)> = a
            .practice_engine
            .as_ref()
            .map(|e| {
                e.session()
                    .store()
                    .passes()
                    .iter()
                    .map(|p| (p.id, p.label.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let sel = a
            .practice_engine
            .as_ref()
            .and_then(|e| e.session().store().selected_id());
        (Some(box_w.clone()), list, sel)
    };
    let Some(pills_box) = pills_box_opt else {
        return;
    };
    clear_box(&pills_box);
    for (id, label) in passes {
        let b = Button::with_label(&label);
        b.add_css_class("practice-pass-pill");
        if selected_id == Some(id) {
            b.add_css_class("on");
        }
        b.set_focusable(false);
        b.set_focus_on_click(false);
        let app_c = app.clone();
        b.connect_clicked(move |_| select_practice_pass(&app_c, id));
        pills_box.append(&b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_r_routes_practice_capture_while_plain_r_is_preserved() {
        // Shift+R in Play mode (Record drawer closed, no editable focus) -> TogglePracticeCapture
        assert_eq!(
            practice_hotkey_action(Key::R, true, false, false, false, false),
            PracticeHotkeyAction::TogglePracticeCapture
        );
        assert_eq!(
            practice_hotkey_action(Key::r, true, false, false, false, false),
            PracticeHotkeyAction::TogglePracticeCapture
        );

        // Plain r MUST NOT trigger Practice Recording (reserved for Record drawer)
        assert_eq!(
            practice_hotkey_action(Key::r, false, false, false, false, false),
            PracticeHotkeyAction::None
        );

        // Blocked when Record drawer is open
        assert_eq!(
            practice_hotkey_action(Key::R, true, false, false, true, false),
            PracticeHotkeyAction::None
        );

        // Blocked when a text entry is focused
        assert_eq!(
            practice_hotkey_action(Key::R, true, false, false, false, true),
            PracticeHotkeyAction::None
        );

        // Blocked with Alt or Ctrl modifiers
        assert_eq!(
            practice_hotkey_action(Key::R, true, true, false, false, false),
            PracticeHotkeyAction::None
        );
        assert_eq!(
            practice_hotkey_action(Key::R, true, false, true, false, false),
            PracticeHotkeyAction::None
        );
    }

    #[test]
    fn play_space_handoff_rules() {
        assert_eq!(
            play_space_handoff(true, false, false),
            PlaySpaceAction::StopCapture
        );
        assert_eq!(
            play_space_handoff(true, false, true),
            PlaySpaceAction::StopCapture
        );
        assert_eq!(
            play_space_handoff(false, true, true),
            PlaySpaceAction::ToggleReviewPause
        );
        assert_eq!(
            play_space_handoff(false, true, false),
            PlaySpaceAction::StopReviewAndResumeMpv
        );
        assert_eq!(
            play_space_handoff(false, false, false),
            PlaySpaceAction::NormalTogglePlay
        );
        assert_eq!(
            play_space_handoff(false, false, true),
            PlaySpaceAction::NormalTogglePlay
        );
    }

    #[test]
    fn record_drawer_and_song_switch_teardown_plans() {
        let idle = teardown_plan_for_rec_drawer_open(false, false);
        assert!(!idle.stop_capture && !idle.stop_review && !idle.clear_passes);

        let cap = teardown_plan_for_rec_drawer_open(true, false);
        assert!(cap.stop_capture && !cap.stop_review && !cap.clear_passes);

        let rev = teardown_plan_for_rec_drawer_open(false, true);
        assert!(!rev.stop_capture && rev.stop_review && !rev.clear_passes);

        let sw_same = teardown_plan_for_song_switch(false, true, false);
        assert!(!sw_same.stop_capture && sw_same.stop_review && !sw_same.clear_passes);

        let sw_new = teardown_plan_for_song_switch(true, false, true);
        assert!(sw_new.stop_capture && !sw_new.stop_review && sw_new.clear_passes);
    }

    #[test]
    fn speed_lock_guards_speed_changes_during_capture() {
        assert!(practice_speed_lock_active(true));
        assert!(!practice_speed_lock_active(false));

        assert_eq!(guard_practice_speed_change(true, Some(0.85), 1.0), 0.85);
        assert_eq!(guard_practice_speed_change(false, Some(0.85), 1.0), 1.0);
        assert_eq!(guard_practice_speed_change(false, None, 1.25), 1.25);
    }

    #[test]
    fn rec_button_state_and_overview_strip_threshold() {
        let stopped = practice_rec_btn_state(false, false, false);
        assert_eq!(stopped.label, "Rec");
        assert!(!stopped.sensitive);
        assert_eq!(stopped.tooltip, BIAS_UNAVAILABLE_BANNER);

        let ready = practice_rec_btn_state(false, false, true);
        assert_eq!(ready.label, "Rec");
        assert!(ready.sensitive);
        assert!(!ready.is_live);

        let has_rec = practice_rec_btn_state(false, true, true);
        assert_eq!(has_rec.label, "Re-rec");
        assert!(has_rec.sensitive);

        let live = practice_rec_btn_state(true, true, false);
        assert_eq!(live.label, "Stop");
        assert!(live.is_live);
        assert!(live.sensitive);

        assert!(!should_show_overview_strip(32));
        assert!(should_show_overview_strip(33));
        assert_eq!(format_latency_ms(0), "+0 ms");
        assert_eq!(format_latency_ms(-5), "−5 ms");
        assert_eq!(format_latency_ms(12), "+12 ms");
    }

    #[test]
    fn beat_delta_rgb_uses_distinct_pocket_rush_and_drag_colors() {
        let pocket = beat_delta_rgb(0.0);
        assert_eq!(beat_delta_rgb(-POCKET_BEAT_MS), pocket);
        assert_eq!(beat_delta_rgb(POCKET_BEAT_MS), pocket);

        let rushing = beat_delta_rgb(-8.1);
        let dragging = beat_delta_rgb(8.1);

        assert_eq!(pocket, (0.239, 0.780, 0.459)); // green
        assert_eq!(rushing, (0.878, 0.459, 0.341)); // coral
        assert_eq!(dragging, (0.361, 0.741, 0.722)); // teal
        assert_ne!(pocket, rushing);
        assert_ne!(pocket, dragging);
        assert_ne!(rushing, dragging);
    }

    #[test]
    fn viewport_fraction_mapping_identity_and_windowed() {
        // <= 32 beats: unwindowed identity mapping
        let full_vp = compute_beat_viewport(16, 8.0);
        assert!(!full_vp.is_windowed);
        let r_full = viewport_frac_range(&full_vp);
        assert!((r_full.start_frac - 0.0).abs() < 1e-9);
        assert!((r_full.end_frac - 1.0).abs() < 1e-9);
        assert!((full_frac_to_viewport_frac(0.35, &full_vp) - 0.35).abs() < 1e-9);
        assert!((viewport_frac_to_full_frac(0.75, &full_vp) - 0.75).abs() < 1e-9);

        // > 32 beats: windowed mapping slices peaks/playhead and scrubs inside window
        let win_vp = compute_beat_viewport(64, 48.0);
        assert!(win_vp.is_windowed);
        let r = viewport_frac_range(&win_vp);
        let expected_start = win_vp.window_start as f64 / 64.0;
        let expected_end = win_vp.window_end as f64 / 64.0;
        assert!((r.start_frac - expected_start).abs() < 1e-9);
        assert!((r.end_frac - expected_end).abs() < 1e-9);

        // Midpoint of window maps cleanly both ways
        let mid_full = 0.5 * (expected_start + expected_end);
        assert!((full_frac_to_viewport_frac(mid_full, &win_vp) - 0.5).abs() < 1e-9);
        assert!((viewport_frac_to_full_frac(0.5, &win_vp) - mid_full).abs() < 1e-9);
        // Clicking left/right edges of detail waveform stays within window bounds
        assert!((viewport_frac_to_full_frac(0.0, &win_vp) - expected_start).abs() < 1e-9);
        assert!((viewport_frac_to_full_frac(1.0, &win_vp) - expected_end).abs() < 1e-9);
    }

    #[test]
    fn compute_practice_count_in_frames_uses_beat_grid_tempo_and_speed() {
        let sr = 48_000;
        // Disabled -> 0 total frames, beat_frames still derived
        let beats_60bpm = vec![0.0, 1.0, 2.0, 3.0];
        assert_eq!(
            compute_practice_count_in_frames(false, &beats_60bpm, 1.0, sr),
            (0, 48_000)
        );
        // 60 BPM @ 1.0x -> 1.0s/beat, 4.0s total
        assert_eq!(
            compute_practice_count_in_frames(true, &beats_60bpm, 1.0, sr),
            (4 * 48_000, 48_000)
        );
        // 60 BPM @ 0.5x -> 2.0s/beat, 8.0s total
        assert_eq!(
            compute_practice_count_in_frames(true, &beats_60bpm, 0.5, sr),
            (4 * 96_000, 96_000)
        );
        // Fallback to 120 BPM (0.5s/beat) when no BeatGrid available
        assert_eq!(
            compute_practice_count_in_frames(true, &[], 1.0, sr),
            (4 * 24_000, 24_000)
        );
    }
}
