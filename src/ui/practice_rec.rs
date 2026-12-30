//! Play-mode Practice Recording UI (Variant D floating popover, Cairo
//! BeatGrid-aligned waveform & Beat-Deviation Lollipop Plot, transport hand-off,
//! and `Shift+R` hotkey routing).

use super::*;
use crate::audio_io::{BiasPortStatus, PlatformAudioIo, WetAudioHub};
use crate::practice_groove::{
    GrooveAnalysis, GrooveStatus, GrooveViewport, POCKET_BEAT_MS, VIEWPORT_MAX_BEATS,
    compute_beat_viewport,
};
use crate::practice_rec::{
    BIAS_UNAVAILABLE_BANNER, CaptureConfig, EngineState, LockedPlaybackSettings, PassSummary,
    PracticeEvent, PracticeRecEngine, PracticeScope, SoloMode,
};

pub(super) const AUTO_LATENCY_TOOLTIP: &str =
    "Aligns median onset to BeatGrid — calibrate on a steady pass";
const LOLLIPOP_MAX_MS: f64 = 50.0;
pub(super) const MIN_BEAT_LABEL_SPACING_PX: f64 = 22.0;

pub(super) fn should_show_beat_ms_labels(beat_spacing_px: f64) -> bool {
    beat_spacing_px.is_finite() && beat_spacing_px >= MIN_BEAT_LABEL_SPACING_PX
}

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

pub(super) fn format_scope_chip(
    scope: Option<&PracticeScope>,
    loop_range: Option<(f64, f64)>,
) -> String {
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

pub(super) fn beat_delta_color(
    delta_ms: f64,
    pal: &crate::theme::ThemePalette,
) -> crate::theme::ThemeColor {
    if delta_ms.abs() <= POCKET_BEAT_MS {
        pal.sem_green // In pocket
    } else if delta_ms < -POCKET_BEAT_MS {
        pal.sem_red // Rushing
    } else {
        pal.wave_cyan // Dragging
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
    io: Arc<PlatformAudioIo>,
    tracks: BTreeMap<String, PathBuf>,
    audio_settings: Arc<AudioMixSettings>,
) -> PracticeRecEngine {
    let backing = crate::practice_rec::BackingTracks::new(
        tracks,
        Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
    );
    PracticeRecEngine::new(hub, io, backing, audio_settings)
}

fn current_song_tracks_map(a: &App) -> BTreeMap<String, PathBuf> {
    a.setup_session
        .song()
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
    let slug = a
        .setup_session
        .song()
        .map(|s| s.slug.as_str())
        .unwrap_or("");
    if a.practice_engine_slug == slug && a.practice_engine.is_some() {
        return;
    }
    let tracks = current_song_tracks_map(a);
    if let Some(ref eng) = a.practice_engine {
        let _ = eng.on_song_switch(slug);
        eng.update_tracks(crate::practice_rec::BackingTracks::new(
            tracks,
            Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
        ));
        a.practice_engine_slug = slug.to_string();
        return;
    }
    let eng = create_practice_engine_with_hub(
        a.practice_wet_hub.clone(),
        a.practice_audio_io.clone(),
        tracks,
        a.audio_settings.clone(),
    );
    eng.set_event_callback(a.practice_emit.clone());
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
        .is_some_and(|e| e.snapshot().is_capturing())
}

pub(super) fn is_practice_reviewing(a: &App) -> bool {
    a.practice_engine
        .as_ref()
        .is_some_and(|e| e.snapshot().is_reviewing())
}

fn current_practice_beat_times(a: &App) -> Vec<f64> {
    let grid = current_beat_grid(a);
    grid.steps.iter().map(|s| s.start_s).collect()
}

fn resolve_active_practice_scope(a: &App) -> PracticeScope {
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
    };
    if a.pb().loop_enabled
        && let Some((la, lb)) = a.pb().loop_range
        && lb > la + 0.1
    {
        return PracticeScope::Loop {
            start_s: la,
            end_s: lb,
            label: format!("Loop {}–{}", fmt_time(la), fmt_time(lb)),
        };
    }
    let start_s = crate::practice_rec::resolve_full_song_start_s(a.pb().position_s, dur);
    PracticeScope::FullSong {
        start_s,
        end_s: dur.max(start_s),
    }
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct PracticeEventEffects {
    pub latest_playhead_s: Option<f64>,
    pub trigger_auto_switch: bool,
    pub need_rebuild_pills: bool,
    pub open_popover_on_complete: bool,
    pub need_refresh: bool,
    pub count_in_text: Option<Option<String>>,
    pub banner_override: Option<Option<String>>,
    pub error_msg: Option<String>,
}

/// Coalesce a drained batch of worker events into a single UI update pass.
pub(super) fn fold_practice_events(events: &[PracticeEvent]) -> PracticeEventEffects {
    let mut eff = PracticeEventEffects::default();
    for ev in events {
        match ev {
            PracticeEvent::Playhead { song_pos_s, .. }
            | PracticeEvent::ReviewFrame { song_pos_s, .. } => {
                eff.latest_playhead_s = Some(*song_pos_s);
                eff.need_refresh = true;
            }
            PracticeEvent::SceneCue { .. } => {
                eff.trigger_auto_switch = true;
            }
            PracticeEvent::PassCompleted { .. } => {
                eff.need_rebuild_pills = true;
                eff.need_refresh = true;
            }
            PracticeEvent::CaptureStopped { .. } => {
                eff.count_in_text = Some(None);
                eff.need_rebuild_pills = true;
                eff.open_popover_on_complete = true;
                eff.need_refresh = true;
            }
            PracticeEvent::ReviewEnded
            | PracticeEvent::StateChanged(_)
            | PracticeEvent::MetronomeTick { .. } => {
                eff.need_refresh = true;
            }
            PracticeEvent::BiasStatusBanner { message } => {
                eff.banner_override = Some(message.clone().filter(|m| !m.is_empty()));
                eff.need_refresh = true;
            }
            PracticeEvent::CountInTick { beat_index, .. } => {
                eff.count_in_text = Some(Some(format!("Count-in {}/4", beat_index + 1)));
                eff.need_refresh = true;
            }
            PracticeEvent::CountInComplete => {
                eff.count_in_text = Some(None);
                eff.need_refresh = true;
            }
            PracticeEvent::Error(msg) => {
                eff.error_msg = Some(msg.clone());
                eff.need_refresh = true;
            }
        }
    }
    eff
}

pub(super) fn handle_practice_events(app: &Rc<RefCell<App>>, events: &[PracticeEvent]) {
    if events.is_empty() {
        return;
    }
    let eff = fold_practice_events(events);
    if let Some(ref msg) = eff.error_msg {
        eprintln!("practice engine error: {msg}");
    }
    let mut ended_follow = PlaybackFollowUps::default();
    let capture_stopped = events
        .iter()
        .any(|e| matches!(e, PracticeEvent::CaptureStopped { .. }));
    let review_ended = events
        .iter()
        .any(|e| matches!(e, PracticeEvent::ReviewEnded));
    if eff.latest_playhead_s.is_some()
        || eff.count_in_text.is_some()
        || eff.banner_override.is_some()
        || eff.error_msg.is_some()
        || capture_stopped
        || review_ended
    {
        let mut a = app.borrow_mut();
        if let Some(pos_s) = eff.latest_playhead_s {
            a.playback_coord
                .handle(PlaybackIntent::UpdatePracticePlayhead { pos_s });
            snap_tab_clock(&mut a, Some(pos_s));
        }
        if let Some(ci) = eff.count_in_text {
            a.practice_count_in_text = ci;
        }
        if let Some(banner) = eff.banner_override {
            a.practice_banner_override = banner;
        }
        if let Some(err) = eff.error_msg {
            a.practice_error_msg = Some(err);
        }
        if capture_stopped {
            ended_follow =
                dispatch_playback_borrowed(&mut a, PlaybackIntent::PracticeCaptureEnded).1;
        } else if review_ended {
            ended_follow =
                dispatch_playback_borrowed(&mut a, PlaybackIntent::PracticeReviewEnded).1;
        }
    }
    run_playback_followups(app, ended_follow);
    if eff.trigger_auto_switch {
        maybe_auto_switch(app, true);
    }
    if eff.need_rebuild_pills {
        rebuild_practice_pass_pills(app);
    }
    if eff.open_popover_on_complete {
        set_toolbar_dropdown_open(app, OverlayId::Practice, true);
    }
    if eff.need_refresh {
        let a = app.borrow();
        refresh_practice_ui(&a);
        refresh_player_widgets(&a);
    }
}

// ---------------------------------------------------------------------------
// Public actions called from transport, hotkeys, Record drawer, Song switch
// ---------------------------------------------------------------------------

pub(super) fn toggle_practice_capture(app: &Rc<RefCell<App>>) {
    let was_capturing = is_practice_capturing(&app.borrow());
    if was_capturing {
        let _ = dispatch_playback(app, PlaybackIntent::StopPracticeCapture);
        set_routine_auto_pause(
            app,
            crate::practice_routine::AutoPauseReason::PracticeRec,
            false,
        );
        set_toolbar_dropdown_open(app, OverlayId::Practice, true);
        return;
    }

    let started = {
        let mut a = app.borrow_mut();
        let port_status = a.practice_wet_hub.refresh_bias_status();
        let bias_ready = a.bias_state != BiasWinState::Stopped
            && matches!(port_status, BiasPortStatus::Ready { .. });
        if !bias_ready {
            let _ = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::StartPracticeCapture { bias_ready: false },
            );
            a.practice_banner_override = Some(BIAS_UNAVAILABLE_BANNER.to_string());
            refresh_practice_ui(&a);
            return;
        }
        a.practice_banner_override = None;
        a.practice_count_in_text = None;
        a.practice_error_msg = None;
        ensure_practice_engine_tracks(&mut a);
        let Some(song) = a.setup_session.song() else {
            return;
        };
        let slug = song.slug.clone();
        let dur = if a.pb().duration_s > 0.0 {
            a.pb().duration_s
        } else {
            song.duration
        };
        let scope = resolve_active_practice_scope(&a);
        let speed =
            crate::playback_coordinator::effective_speed(a.pb().loop_enabled, a.pb().loop_speed);
        let transpose = a.player.transpose();
        let mix_mode = a.pb().mix_mode.clone();
        let latency_offset_ms = a.practice_latency_ms;
        let beat_times_song_s = current_practice_beat_times(&a);
        let (count_in_frames, count_in_beat_frames) = compute_practice_count_in_frames(
            a.pb().loop_count_in,
            &beat_times_song_s,
            speed,
            crate::audio_io::SAMPLE_RATE,
        );
        let silent_count_in = a.pb().loop_silent_count_in;
        let cfg = CaptureConfig {
            song_slug: slug,
            song_duration_s: dur,
            scope,
            playhead_s: a.pb().position_s,
            locked: LockedPlaybackSettings::clamped(speed, transpose),
            mix_mode,
            latency_offset_ms,
            beat_times_song_s,
            count_in_frames,
            count_in_beat_frames,
            silent_count_in,
            metronome_enabled: a.pb().metronome_enabled,
        };
        let (plan, _) = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StartPracticeCapture { bias_ready: true },
        );
        if plan.rejected_reason.is_some() {
            return;
        }
        if let Some(ref mut eng) = a.practice_engine {
            match eng.start_capture(cfg) {
                Ok(evs) => {
                    if evs
                        .iter()
                        .any(|e| matches!(e, PracticeEvent::BiasStatusBanner { message: Some(_) }))
                    {
                        a.practice_banner_override = Some(BIAS_UNAVAILABLE_BANNER.to_string());
                    }
                }
                Err(err) => {
                    eprintln!("practice capture failed: {err}");
                    a.practice_banner_override = Some(BIAS_UNAVAILABLE_BANNER.to_string());
                    let _ =
                        dispatch_playback_borrowed(&mut a, PlaybackIntent::PracticeCaptureEnded);
                }
            }
        }
        refresh_practice_ui(&a);
        refresh_player_widgets(&a);
        true
    };

    if started {
        set_routine_auto_pause(
            app,
            crate::practice_routine::AutoPauseReason::PracticeRec,
            true,
        );
        // Auto-open/pin Practice popover on capture start.
        set_toolbar_dropdown_open(app, OverlayId::Practice, true);
    }
}

pub(super) fn toggle_practice_review(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    if is_practice_capturing(&a) {
        return;
    }
    ensure_practice_engine_tracks(&mut a);
    let mix_mode = a.pb().mix_mode.clone();
    let cur_snap = a.practice_engine.as_ref().map(|e| e.snapshot());
    let cur_state = cur_snap
        .as_ref()
        .map(|s| s.state.clone())
        .unwrap_or(EngineState::Idle);
    match cur_state {
        EngineState::Reviewing { .. } => {
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::TogglePracticeReviewPause);
        }
        _ => {
            let has_selected = cur_snap
                .as_ref()
                .is_some_and(|s| s.selected_pass().is_some());
            let (plan, _) = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::StartPracticeReview {
                    has_selected_pass: has_selected,
                },
            );
            if plan.rejected_reason.is_some() {
                return;
            }
            if let Some(ref eng) = a.practice_engine
                && let Err(err) = eng.start_review(&mix_mode)
            {
                eprintln!("practice review start failed: {err}");
                let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::PracticeReviewEnded);
            }
            refresh_practice_ui(&a);
            refresh_player_widgets(&a);
        }
    }
}

pub(super) fn handle_practice_mix_change(a: &mut App, mix_mode: &str) {
    if !is_practice_reviewing(a) {
        return;
    }
    if let Some(ref mut eng) = a.practice_engine
        && let Err(err) = eng.hot_swap_mix(mix_mode)
    {
        eprintln!("practice mix hot-swap failed: {err}");
    }
    refresh_practice_ui(a);
}

pub(super) fn select_practice_pass(app: &Rc<RefCell<App>>, pass_id: u64) {
    let a = app.borrow();
    if let Some(ref eng) = a.practice_engine {
        let _ = eng.select_pass(pass_id);
    }
    refresh_practice_ui(&a);
}

pub(super) fn clear_practice_passes(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        a.practice_count_in_text = None;
        a.practice_error_msg = None;
        let _ = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StopPracticeReview { resume_mpv: false },
        );
        if let Some(ref eng) = a.practice_engine {
            eng.clear_passes();
        }
        refresh_practice_ui(&a);
    }
    rebuild_practice_pass_pills(app);
}

pub(super) fn set_practice_solo(app: &Rc<RefCell<App>>, mode: SoloMode) {
    let a = app.borrow();
    if let Some(ref eng) = a.practice_engine {
        eng.set_solo_mode(mode);
    }
    refresh_practice_ui(&a);
}

pub(super) fn toggle_practice_mute_rec(app: &Rc<RefCell<App>>) {
    let a = app.borrow();
    if let Some(ref eng) = a.practice_engine {
        let next = !eng.snapshot().mixer.mute_rec;
        eng.set_mute_rec(next);
    }
    refresh_practice_ui(&a);
}

pub(super) fn set_practice_ab_balance(app: &Rc<RefCell<App>>, val: u8) {
    let a = app.borrow();
    if a.syncing_practice_ui.get() {
        return;
    }
    if let Some(ref eng) = a.practice_engine {
        eng.set_ab_balance(val);
    }
    refresh_practice_ui(&a);
}

pub(super) fn step_practice_latency(app: &Rc<RefCell<App>>, delta: i32) {
    let mut a = app.borrow_mut();
    let next = prefs::clamp_practice_latency_ms(a.practice_latency_ms + delta);
    a.practice_latency_ms = next;
    let beats = current_practice_beat_times(&a);
    if let Some(ref eng) = a.practice_engine
        && let Err(err) = eng.set_latency_offset_ms(next, beats)
    {
        eprintln!("practice latency update failed: {err}");
    }
    save_current_prefs(&a);
    refresh_practice_ui(&a);
}

pub(super) fn apply_practice_auto_latency(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    let beats = current_practice_beat_times(&a);
    let detected = a
        .practice_engine
        .as_ref()
        .and_then(|eng| eng.auto_align_latency(beats).ok().flatten());
    if let Some(ms) = detected
        && let Some(next) = prefs::auto_apply_practice_latency(a.practice_latency_ms, ms)
    {
        a.practice_latency_ms = next;
        save_current_prefs(&a);
    }
    refresh_practice_ui(&a);
}

fn scrub_practice_to_fraction(app: &Rc<RefCell<App>>, frac: f64, windowed: bool) {
    let frac = frac.clamp(0.0, 1.0);
    let a = app.borrow();
    let target_frac = if windowed {
        selected_pass_viewport(&a)
            .map(|(_, vp, _)| viewport_frac_to_full_frac(frac, &vp))
            .unwrap_or(frac)
    } else {
        frac
    };
    let Some(ref eng) = a.practice_engine else {
        return;
    };
    let snap = eng.snapshot();
    let Some(total_frames) = snap.selected_pass().map(|p| p.frames) else {
        return;
    };
    if total_frames == 0 {
        return;
    }
    let frame = ((total_frames as f64) * target_frac).round() as usize;
    let _ = eng.seek_review(frame.min(total_frames));
    refresh_practice_ui(&a);
}

// ---------------------------------------------------------------------------
// Variant D Cairo drawing: BeatGrid waveform, Lollipop plot, overview strip
// ---------------------------------------------------------------------------

fn selected_pass_viewport(a: &App) -> Option<(PassSummary, GrooveViewport, f64)> {
    let snap = a.practice_engine.as_ref()?.snapshot();
    let pass = snap.selected_pass()?.clone();
    let total = pass.frames.max(1);
    let frame = snap.review_cursor_frame.unwrap_or(0);
    let playhead_frac = (frame as f64 / total as f64).clamp(0.0, 1.0);
    let total_beats = pass.groove.offsets.len();
    let vp = compute_beat_viewport(total_beats, playhead_frac * total_beats as f64);
    Some((pass, vp, playhead_frac))
}

fn draw_practice_waveform(a: &App, cr: &Context, w: f64, h: f64) {
    let pal = a.theme_registry.palette();
    kit::cairo_set_rgb(cr, pal.wave_bg);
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
            kit::cairo_set_color(cr, pal.wave_cyan, 0.55);
            cr.rectangle(x, mid_y - amp, bar_w, amp * 2.0);
            let _ = cr.fill();
        }
    }

    // BeatGrid rush/drag corridors & ticks
    let offsets = &pass.groove.offsets;
    if !offsets.is_empty() {
        let vis = (vp.window_end.saturating_sub(vp.window_start)).max(1) as f64;
        let beat_spacing_px = inner_w / vis;
        let show_ms_labels = should_show_beat_ms_labels(beat_spacing_px);

        for (local_i, off) in offsets[vp.window_start..vp.window_end].iter().enumerate() {
            let bx = pad_x + ((local_i as f64 + 0.5) / vis) * inner_w;
            let col = beat_delta_color(off.delta_ms, &pal);
            let shift_px = (off.delta_ms / LOLLIPOP_MAX_MS).clamp(-1.0, 1.0) * 14.0;
            let ox = (bx + shift_px).clamp(pad_x, w - pad_x);

            // Rush / drag corridor
            kit::cairo_set_color(cr, col, 0.24);
            let x0 = bx.min(ox);
            cr.rectangle(x0, 2.0, (bx - ox).abs().max(1.0), h - 4.0);
            let _ = cr.fill();

            // BeatGrid vertical line
            kit::cairo_set_color(cr, pal.fg_muted, 0.30);
            cr.set_line_width(1.0);
            cr.move_to(bx, 0.0);
            cr.line_to(bx, h);
            let _ = cr.stroke();

            // Per-beat ms delta label (auto-hidden below 22px beat spacing)
            if show_ms_labels {
                let lbl = format!("{:+.0}", off.delta_ms);
                kit::cairo_set_rgb(cr, col);
                cr.set_font_size(8.0);
                cr.move_to((bx - 8.0).max(2.0), h - 3.0);
                let _ = cr.show_text(&lbl);
            }
        }
    }

    // Playhead mapped into the active beat window
    let local_frac = full_frac_to_viewport_frac(playhead_frac, &vp);
    let px = pad_x + local_frac * inner_w;
    kit::cairo_set_rgb(cr, pal.accent_hi);
    cr.set_line_width(1.5);
    cr.move_to(px, 0.0);
    cr.line_to(px, h);
    let _ = cr.stroke();
}

fn draw_practice_lollipop(a: &App, cr: &Context, w: f64, h: f64) {
    let pal = a.theme_registry.palette();
    kit::cairo_set_rgb(cr, pal.wave_bg);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let pad_left = 30.0;
    let pad_right = 8.0;
    let inner_w = (w - pad_left - pad_right).max(1.0);
    let mid_y = h * 0.5;
    let scale_y = h * 0.42;

    // ±8 ms green pocket band
    let band_h = (POCKET_BEAT_MS / LOLLIPOP_MAX_MS) * scale_y;
    kit::cairo_set_color(cr, pal.sem_green, 0.14);
    cr.rectangle(pad_left, mid_y - band_h, inner_w, band_h * 2.0);
    let _ = cr.fill();

    // 0 ms center line
    kit::cairo_set_color(cr, pal.border_strong, 0.85);
    cr.set_line_width(1.0);
    cr.move_to(pad_left, mid_y);
    cr.line_to(pad_left + inner_w, mid_y);
    let _ = cr.stroke();

    // Axis labels
    kit::cairo_set_rgb(cr, pal.fg_muted);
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
        let col = beat_delta_color(off.delta_ms, &pal);

        kit::cairo_set_rgb(cr, col);
        cr.set_line_width(1.5);
        cr.move_to(bx, mid_y);
        cr.line_to(bx, y);
        let _ = cr.stroke();

        cr.arc(bx, y, 2.7, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

fn draw_practice_overview(a: &App, cr: &Context, w: f64, h: f64) {
    let pal = a.theme_registry.palette();
    kit::cairo_set_rgb(cr, pal.wave_bg);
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
    kit::cairo_set_color(cr, pal.wave_cyan, 0.18);
    cr.rectangle(win_x0, 0.0, (win_x1 - win_x0).max(2.0), h);
    let _ = cr.fill();

    // Per-beat dots across full pass
    for (i, off) in offsets.iter().enumerate() {
        let x = ((i as f64 + 0.5) / total_beats as f64) * w;
        let col = beat_delta_color(off.delta_ms, &pal);
        kit::cairo_set_rgb(cr, col);
        cr.rectangle(x - 1.0, 3.0, 2.0, h - 6.0);
        let _ = cr.fill();
    }

    // Playhead
    let px = playhead_frac * w;
    kit::cairo_set_rgb(cr, pal.accent_hi);
    cr.set_line_width(1.5);
    cr.move_to(px, 0.0);
    cr.line_to(px, h);
    let _ = cr.stroke();
}

// ---------------------------------------------------------------------------
// Variant D GTK4 widget construction & refresh
// ---------------------------------------------------------------------------

pub(super) struct PracticeRecView {
    pub(super) rec_btn: Button,
    pub(super) rec_icon: kit::IconView,
    pub(super) btn: Button,
    pub(super) drawer: gtk4::Box,
    pub(super) scope_chip: Label,
    pub(super) summary_lbl: Label,
    pub(super) bias_banner: gtk4::Box,
    pub(super) pass_pills_box: gtk4::Box,
    pub(super) new_pass_btn: Button,
    pub(super) new_pass_lbl: Label,
    pub(super) clear_btn: kit::ConfirmButton,
    pub(super) empty_lbl: Label,
    pub(super) plots_box: gtk4::Box,
    pub(super) waveform_da: DrawingArea,
    pub(super) lollipop_da: DrawingArea,
    pub(super) overview_da: DrawingArea,
    pub(super) review_btn: Button,
    pub(super) review_icon: kit::IconView,
    pub(super) review_lbl: Label,
    pub(super) solo_group: kit::SegmentedGroup<crate::practice_rec::SoloMode>,
    pub(super) mute_rec_btn: Button,
    pub(super) mute_rec_icon: kit::IconView,
    pub(super) ab_mix_lbl: Label,
    pub(super) ab_scale: Scale,
    pub(super) lat_val_lbl: Label,
    pub(super) auto_lat_btn: Button,
}

pub(super) fn build_practice_rec_btn(app: &Rc<RefCell<App>>) -> (Button, kit::IconView) {
    let ctx = app.borrow().kit_ctx();
    let ib = kit::icon_btn(
        crate::icons::UiIcon::PracticeRec {
            live: false,
            disabled: false,
        },
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Practice recording",
            shortcut: Some("Shift+R"),
            body: Some("Practice Recording over active Loop or Full Song"),
        },
        &ctx,
    );
    ib.button.set_focusable(false);
    ib.button.set_focus_on_click(false);
    ib.button.set_valign(Align::Center);
    let app_c = app.clone();
    ib.button
        .connect_clicked(move |_| toggle_practice_capture(&app_c));
    (ib.button, ib.icon)
}

pub(super) fn build_practice_toolbar_btn(app: &Rc<RefCell<App>>) -> Button {
    let ctx = app.borrow().kit_ctx();
    let btn = kit::action_btn(
        "Practice",
        None,
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Practice Recording",
            shortcut: None,
            body: Some("Practice Recording and groove self-review"),
        }),
        &ctx,
    );
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    btn.set_valign(Align::Center);
    let app_c = app.clone();
    btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_c, OverlayId::Practice);
    });
    btn
}

fn pin_practice_preview_on_click(app: &Rc<RefCell<App>>) {
    let scrim_update = {
        let Ok(mut a) = app.try_borrow_mut() else {
            return;
        };
        if !a.dropdowns.is_open(OverlayId::Practice) || a.dropdowns.is_pinned(OverlayId::Practice) {
            return;
        }
        a.dropdowns.click_inside_overlay(OverlayId::Practice);
        let (vis, dismiss) = a.dropdowns.scrim_state();
        a.shell
            .as_ref()
            .map(|_s| _s.header.sheet_host.clone())
            .map(|h| (h, vis, dismiss))
    };
    if let Some((host, vis, dismiss)) = scrim_update {
        host.set_scrim(vis, dismiss);
    }
    refresh_practice_toolbar_btn(&app.borrow());
}

pub(super) fn build_practice_drawer(
    app: &Rc<RefCell<App>>,
    rec_btn: Button,
    rec_icon: kit::IconView,
    toolbar_btn: Button,
) -> PracticeRecView {
    let anchor_btn = &rec_btn;
    let ctx = app.borrow().kit_ctx();
    let body = gtk4::Box::new(Orientation::Vertical, 8);

    // 1. Header meta row: scope chip (in SheetFrame action_slot) + ellipsized timing summary
    let scope_chip = kit::pill_label("Full Song", kit::Tone::Neutral, None, &ctx);
    let summary_lbl = Label::builder()
        .label("No pass")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&summary_lbl, kit::UiClass::TextMono);
    kit::add_class(&summary_lbl, kit::UiClass::TextSecondary);
    body.append(&summary_lbl);

    // 2. Conditional BIAS FX 2 unavailable banner + Launch BIAS FX 2 (inside drawer only)
    let bias_banner = gtk4::Box::new(Orientation::Horizontal, 8);
    kit::add_class(&bias_banner, kit::UiClass::Banner);
    kit::set_state(&bias_banner, kit::UiState::Danger, true);
    let bias_banner_lbl = Label::builder()
        .label(BIAS_UNAVAILABLE_BANNER)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    kit::add_class(&bias_banner_lbl, kit::UiClass::TextBody);
    let launch_bias_btn = kit::action_btn(
        "Launch BIAS FX 2",
        None,
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    launch_bias_btn.set_focusable(false);
    launch_bias_btn.set_focus_on_click(false);
    launch_bias_btn.set_valign(Align::Center);
    let app_lb = app.clone();
    launch_bias_btn.connect_clicked(move |_| toggle_bias_power(&app_lb));
    bias_banner.append(&bias_banner_lbl);
    bias_banner.append(&launch_bias_btn);
    bias_banner.set_visible(false);
    body.append(&bias_banner);

    // 3. Pass selector row: Pass 1-3 pills + New Pass + two-step Clear
    let pass_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let pass_pills_box = gtk4::Box::new(Orientation::Horizontal, 4);
    pass_pills_box.set_hexpand(true);
    let new_pass_btn = Button::new();
    kit::add_class(&new_pass_btn, kit::UiClass::BtnAction);
    let np_row = gtk4::Box::new(Orientation::Horizontal, 6);
    np_row.set_halign(Align::Center);
    np_row.set_valign(Align::Center);
    let np_icon = kit::IconView::new(crate::icons::UiIcon::Reset, 14, &ctx.registry);
    let new_pass_lbl = Label::new(Some("New Pass"));
    kit::add_class(&new_pass_lbl, kit::UiClass::TextBody);
    np_row.append(&np_icon.area);
    np_row.append(&new_pass_lbl);
    new_pass_btn.set_child(Some(&np_row));
    new_pass_btn.set_focusable(false);
    new_pass_btn.set_focus_on_click(false);
    let app_np = app.clone();
    new_pass_btn.connect_clicked(move |_| toggle_practice_capture(&app_np));

    let app_cl = app.clone();
    let clear_confirm = kit::confirm_btn(
        "Clear",
        "Confirm?",
        Some(crate::icons::UiIcon::Trash),
        None,
        &ctx,
        move || clear_practice_passes(&app_cl),
    );
    clear_confirm.button.set_focusable(false);
    clear_confirm.button.set_focus_on_click(false);
    pass_row.append(&pass_pills_box);
    pass_row.append(&new_pass_btn);
    pass_row.append(&clear_confirm.button);
    body.append(&pass_row);

    // 4. Empty state OR Cairo BeatGrid waveform + Lollipop plot (+ >32-beat overview)
    let empty_lbl = Label::builder()
        .label("No wet Practice Recording yet — use transport Rec or New Pass.")
        .xalign(0.5)
        .wrap(true)
        .build();
    kit::add_class(&empty_lbl, kit::UiClass::EmptyState);
    kit::add_class(&empty_lbl, kit::UiClass::TextMuted);
    body.append(&empty_lbl);

    let plots_box = gtk4::Box::new(Orientation::Vertical, 4);
    let waveform_frame = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&waveform_frame, kit::UiClass::Card);
    let waveform_da = DrawingArea::new();
    waveform_da.set_content_height(54);
    waveform_da.set_hexpand(true);
    let app_wf = app.clone();
    waveform_da.set_draw_func(move |_da, cr, w, h| {
        draw_practice_waveform(&app_wf.borrow(), cr, w as f64, h as f64);
    });
    ctx.registry.register_area(&waveform_da);
    let wf_click = GestureClick::new();
    let app_wfc = app.clone();
    let wf_ref = waveform_da.clone();
    wf_click.connect_pressed(move |_, _, x, _| {
        let w = wf_ref.width().max(1) as f64;
        scrub_practice_to_fraction(&app_wfc, x / w, true);
    });
    waveform_da.add_controller(wf_click);
    waveform_frame.append(&waveform_da);

    let lollipop_frame = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&lollipop_frame, kit::UiClass::Card);
    let lollipop_da = DrawingArea::new();
    lollipop_da.set_content_height(62);
    lollipop_da.set_hexpand(true);
    let app_lp = app.clone();
    lollipop_da.set_draw_func(move |_da, cr, w, h| {
        draw_practice_lollipop(&app_lp.borrow(), cr, w as f64, h as f64);
    });
    ctx.registry.register_area(&lollipop_da);
    lollipop_frame.append(&lollipop_da);

    let overview_da = DrawingArea::new();
    overview_da.set_content_height(18);
    overview_da.set_hexpand(true);
    overview_da.set_visible(false);
    let app_ov = app.clone();
    overview_da.set_draw_func(move |_da, cr, w, h| {
        draw_practice_overview(&app_ov.borrow(), cr, w as f64, h as f64);
    });
    ctx.registry.register_area(&overview_da);
    let ov_click = GestureClick::new();
    let app_ovc = app.clone();
    let ov_ref = overview_da.clone();
    ov_click.connect_pressed(move |_, _, x, _| {
        let w = ov_ref.width().max(1) as f64;
        scrub_practice_to_fraction(&app_ovc, x / w, false);
    });
    overview_da.add_controller(ov_click);

    plots_box.append(&waveform_frame);
    plots_box.append(&lollipop_frame);
    plots_box.append(&overview_da);
    plots_box.set_visible(false);
    body.append(&plots_box);

    // 5. Self-review controls: Review / Pause + Mix | Both | Rec segmented_group
    let rev_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let review_btn = Button::new();
    kit::add_class(&review_btn, kit::UiClass::BtnAction);
    let rv_row = gtk4::Box::new(Orientation::Horizontal, 6);
    rv_row.set_halign(Align::Center);
    rv_row.set_valign(Align::Center);
    let review_icon = kit::IconView::new(
        crate::icons::UiIcon::Play { playing: false },
        14,
        &ctx.registry,
    );
    let review_lbl = Label::new(Some("Review"));
    kit::add_class(&review_lbl, kit::UiClass::TextBody);
    rv_row.append(&review_icon.area);
    rv_row.append(&review_lbl);
    review_btn.set_child(Some(&rv_row));
    review_btn.set_focusable(false);
    review_btn.set_focus_on_click(false);
    let app_rv = app.clone();
    review_btn.connect_clicked(move |_| toggle_practice_review(&app_rv));

    let app_s = app.clone();
    let solo_group = kit::segmented_group(
        &[
            (SoloMode::Mix, "Mix", None),
            (SoloMode::Both, "Both", None),
            (SoloMode::Rec, "Rec", None),
        ],
        SoloMode::Both,
        &ctx,
        move |mode| set_practice_solo(&app_s, mode),
    );

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    rev_row.append(&review_btn);
    rev_row.append(&spacer);
    rev_row.append(&solo_group.widget);
    body.append(&rev_row);

    // 6. Full-width horizontal A/B crossfade slider (<Audio Mix> <-> Rec) + inline icon-only Rec mute toggle
    let ab_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let ab_mix_lbl = Label::builder().label("Full").xalign(0.0).build();
    kit::add_class(&ab_mix_lbl, kit::UiClass::TextMono);
    kit::add_class(&ab_mix_lbl, kit::UiClass::TextSecondary);
    let ab_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    ab_scale.set_value(50.0);
    ab_scale.set_draw_value(false);
    ab_scale.set_hexpand(true);
    ab_scale.set_focusable(false);
    kit::add_class(&ab_scale, kit::UiClass::Slider);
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
    kit::add_class(&ab_rec_lbl, kit::UiClass::TextMono);
    kit::add_class(&ab_rec_lbl, kit::UiClass::TextSecondary);
    let mute_rec_ib = kit::icon_btn(
        crate::icons::UiIcon::Volume {
            vol: 80,
            muted: false,
        },
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Mute recorded pass",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    mute_rec_ib.button.set_focusable(false);
    mute_rec_ib.button.set_focus_on_click(false);
    let app_mr = app.clone();
    mute_rec_ib
        .button
        .connect_clicked(move |_| toggle_practice_mute_rec(&app_mr));

    ab_row.append(&ab_mix_lbl);
    ab_row.append(&ab_scale);
    ab_row.append(&ab_rec_lbl);
    ab_row.append(&mute_rec_ib.button);
    body.append(&ab_row);

    // 7. Latency Offset nudgers (compact 18x18 Minus / Plus) + Auto
    let lat_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let lat_title = Label::builder()
        .label("Latency Offset")
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&lat_title, kit::UiClass::TextBody);
    kit::add_class(&lat_title, kit::UiClass::TextSecondary);
    lat_row.append(&lat_title);

    let minus_ib = kit::icon_btn(
        crate::icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Decrease latency offset (-1 ms)",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    minus_ib.button.set_focusable(false);
    minus_ib.button.set_focus_on_click(false);
    let app_dm = app.clone();
    minus_ib
        .button
        .connect_clicked(move |_| step_practice_latency(&app_dm, -1));
    lat_row.append(&minus_ib.button);

    let lat_val_lbl = Label::builder().label("+0 ms").xalign(0.5).build();
    kit::add_class(&lat_val_lbl, kit::UiClass::TextMono);
    lat_val_lbl.set_width_chars(7);
    lat_row.append(&lat_val_lbl);

    let plus_ib = kit::icon_btn(
        crate::icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Increase latency offset (+1 ms)",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    plus_ib.button.set_focusable(false);
    plus_ib.button.set_focus_on_click(false);
    let app_dp = app.clone();
    plus_ib
        .button
        .connect_clicked(move |_| step_practice_latency(&app_dp, 1));
    lat_row.append(&plus_ib.button);

    let auto_lat_btn = kit::action_btn(
        "Auto",
        None,
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Auto-align latency",
            shortcut: None,
            body: Some(AUTO_LATENCY_TOOLTIP),
        }),
        &ctx,
    );
    auto_lat_btn.set_focusable(false);
    auto_lat_btn.set_focus_on_click(false);
    let app_al = app.clone();
    auto_lat_btn.connect_clicked(move |_| apply_practice_auto_latency(&app_al));
    lat_row.append(&auto_lat_btn);
    body.append(&lat_row);

    // Unified Tier 2 SheetFrame (End-aligned below Row 4, max 430px)
    let sheet = kit::SheetFrame::new("Practice Recording", &body, &ctx);
    sheet.action_slot.append(&scope_chip);
    let app_close = app.clone();
    sheet.set_close_handler(move || {
        set_toolbar_dropdown_open(&app_close, OverlayId::Practice, false);
    });
    sheet.root.set_visible(false);

    // Hover-preview (safe-triangle) on trigger + auto-pin on any click inside sheet
    wire_toolbar_dropdown_motion(app, OverlayId::Practice, anchor_btn, &sheet.root);
    let pin_click = GestureClick::new();
    pin_click.set_propagation_phase(PropagationPhase::Capture);
    let app_pin = app.clone();
    pin_click.connect_pressed(move |_, _, _, _| {
        pin_practice_preview_on_click(&app_pin);
    });
    sheet.root.add_controller(pin_click);

    PracticeRecView {
        rec_btn,
        rec_icon,
        btn: toolbar_btn,
        drawer: sheet.root,
        scope_chip,
        summary_lbl,
        bias_banner,
        pass_pills_box,
        new_pass_btn,
        new_pass_lbl,
        clear_btn: clear_confirm,
        empty_lbl,
        plots_box,
        waveform_da,
        lollipop_da,
        overview_da,
        review_btn,
        review_icon,
        review_lbl,
        solo_group,
        mute_rec_btn: mute_rec_ib.button,
        mute_rec_icon: mute_rec_ib.icon,
        ab_mix_lbl,
        ab_scale,
        lat_val_lbl,
        auto_lat_btn,
    }
}

pub(super) fn refresh_practice_toolbar_btn(a: &App) {
    let Some(btn) = a.shell.as_ref().map(|_s| &_s.drawers.practice.btn) else {
        return;
    };
    let pinned = a.dropdowns.is_pinned(OverlayId::Practice);
    let snap = a.practice_engine.as_ref().map(|e| e.snapshot());
    let capturing = snap.as_ref().is_some_and(|s| s.is_capturing());
    kit::set_state(btn, kit::UiState::RecLive, capturing);
    kit::set_state(btn, kit::UiState::Active, !capturing && pinned);
}

pub(super) fn refresh_practice_ui(a: &App) {
    let snap = a.practice_engine.as_ref().map(|e| e.snapshot());
    let capturing = snap.as_ref().is_some_and(|s| s.is_capturing());
    let reviewing = snap.as_ref().is_some_and(|s| s.is_reviewing());
    let rev_paused = snap.as_ref().is_some_and(|s| s.is_review_paused());
    let bias_running = is_practice_bias_ready(a);
    let has_passes = snap.as_ref().is_some_and(|s| s.has_passes());
    let selected_pass = snap.as_ref().and_then(|s| s.selected_pass());

    // Center transport Rec button (preserved CP1 icon-only circular trigger)
    if let Some(btn) = a.shell.as_ref().map(|_s| &_s.drawers.practice.rec_btn) {
        let st = practice_rec_btn_state(capturing, has_passes, bias_running);
        btn.set_sensitive(st.sensitive);
        kit::set_state(btn, kit::UiState::RecLive, st.is_live);
        if let Some(ic) = a.shell.as_ref().map(|_s| &_s.drawers.practice.rec_icon) {
            ic.set_active(st.is_live);
            ic.set_icon(crate::icons::UiIcon::PracticeRec {
                live: st.is_live,
                disabled: false,
            });
        }
    }

    // Centered meta slot badge (count-in or error only — BIAS banner lives inside drawer)
    if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.transport.count_in_lbl)
        && a.play_metro.count_in_status().is_none()
    {
        if let Some(ref ci) = a.practice_count_in_text {
            lbl.set_text(ci);
            lbl.set_visible(true);
        } else if let Some(ref err) = a.practice_error_msg {
            lbl.set_text(err);
            lbl.set_visible(true);
        } else {
            lbl.set_visible(false);
        }
    }

    refresh_practice_toolbar_btn(a);

    // Header chips
    if let Some(sc) = a.shell.as_ref().map(|_s| &_s.drawers.practice.scope_chip) {
        let loop_r = if a.pb().loop_enabled {
            a.pb().loop_range
        } else {
            None
        };
        sc.set_text(&format_scope_chip(selected_pass.map(|p| &p.scope), loop_r));
    }
    if let Some(sum) = a.shell.as_ref().map(|_s| &_s.drawers.practice.summary_lbl) {
        if let Some(ref ci) = a.practice_count_in_text {
            sum.set_text(ci);
        } else if let Some(ref err) = a.practice_error_msg {
            sum.set_text(err);
        } else {
            sum.set_text(&format_pocket_summary(selected_pass.map(|p| &p.groove)));
        }
    }

    // Conditional BIAS unavailable banner inside drawer
    if let Some(banner) = a.shell.as_ref().map(|_s| &_s.drawers.practice.bias_banner) {
        banner.set_visible(!bias_running);
    }

    // New Pass / Stop button
    if let Some(np) = a.shell.as_ref().map(|_s| &_s.drawers.practice.new_pass_btn) {
        kit::set_state(np, kit::UiState::Active, capturing);
        np.set_sensitive(capturing || bias_running);
    }
    if let Some(np_lbl) = a.shell.as_ref().map(|_s| &_s.drawers.practice.new_pass_lbl) {
        np_lbl.set_text(if capturing { "Stop" } else { "New Pass" });
    }
    if let Some(cl) = a.shell.as_ref().map(|_s| &_s.drawers.practice.clear_btn) {
        cl.button.set_sensitive(!capturing && has_passes);
        if capturing || !has_passes {
            cl.cancel();
        }
    }

    // Empty vs Plots (+ >32-beat overview strip)
    let has_selected = selected_pass.is_some();
    if let Some(emp) = a.shell.as_ref().map(|_s| &_s.drawers.practice.empty_lbl) {
        emp.set_visible(!has_selected && !capturing);
    }
    if let Some(pb) = a.shell.as_ref().map(|_s| &_s.drawers.practice.plots_box) {
        pb.set_visible(has_selected);
    }
    if let Some(ov) = a.shell.as_ref().map(|_s| &_s.drawers.practice.overview_da) {
        let total_beats = selected_pass.map(|p| p.groove.offsets.len()).unwrap_or(0);
        ov.set_visible(should_show_overview_strip(total_beats));
        ov.queue_draw();
    }
    if let Some(wf) = a.shell.as_ref().map(|_s| &_s.drawers.practice.waveform_da) {
        wf.queue_draw();
    }
    if let Some(lp) = a.shell.as_ref().map(|_s| &_s.drawers.practice.lollipop_da) {
        lp.queue_draw();
    }

    // Self-review controls
    let is_playing_review = reviewing && !rev_paused;
    if let Some(rv) = a.shell.as_ref().map(|_s| &_s.drawers.practice.review_btn) {
        rv.set_sensitive(!capturing && has_selected);
        kit::set_state(rv, kit::UiState::Active, is_playing_review);
    }
    if let Some(ic) = a.shell.as_ref().map(|_s| &_s.drawers.practice.review_icon) {
        ic.set_icon(crate::icons::UiIcon::Play {
            playing: is_playing_review,
        });
        ic.set_active(is_playing_review);
    }
    if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.drawers.practice.review_lbl) {
        lbl.set_text(if is_playing_review { "Pause" } else { "Review" });
    }

    let mixer = snap.as_ref().map(|s| s.mixer).unwrap_or_default();
    if let Some(seg) = a.shell.as_ref().map(|_s| &_s.drawers.practice.solo_group)
        && seg.active() != mixer.solo_mode
    {
        seg.set_active(mixer.solo_mode);
    }
    if let Some(mr) = a.shell.as_ref().map(|_s| &_s.drawers.practice.mute_rec_btn) {
        kit::set_state(mr, kit::UiState::Danger, mixer.mute_rec);
        kit::set_state(mr, kit::UiState::Muted, mixer.mute_rec);
    }
    if let Some(ic) = a
        .shell
        .as_ref()
        .map(|_s| &_s.drawers.practice.mute_rec_icon)
    {
        ic.set_icon(crate::icons::UiIcon::Volume {
            vol: 80,
            muted: mixer.mute_rec,
        });
    }
    if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.drawers.practice.ab_mix_lbl) {
        lbl.set_text(crate::song_catalog::track_title(&a.pb().mix_mode));
    }
    if let Some(sc) = a.shell.as_ref().map(|_s| &_s.drawers.practice.ab_scale) {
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
    if let Some(lv) = a.shell.as_ref().map(|_s| &_s.drawers.practice.lat_val_lbl) {
        lv.set_text(&format_latency_ms(lat_ms));
    }
    if let Some(ab) = a.shell.as_ref().map(|_s| &_s.drawers.practice.auto_lat_btn) {
        ab.set_sensitive(has_selected);
    }
}

pub(super) fn rebuild_practice_pass_pills(app: &Rc<RefCell<App>>) {
    let (pills_box_opt, passes, selected_id, ctx) = {
        let a = app.borrow();
        let Some(box_w) = a
            .shell
            .as_ref()
            .map(|_s| &_s.drawers.practice.pass_pills_box)
        else {
            return;
        };
        let snap = a.practice_engine.as_ref().map(|e| e.snapshot());
        let list: Vec<(u64, String)> = snap
            .as_ref()
            .map(|s| s.passes.iter().map(|p| (p.id, p.label.clone())).collect())
            .unwrap_or_default();
        let sel = snap.as_ref().and_then(|s| s.selected_pass_id);
        (Some(box_w.clone()), list, sel, a.kit_ctx())
    };
    let Some(pills_box) = pills_box_opt else {
        return;
    };
    clear_box(&pills_box);
    for (id, label) in passes {
        let b = kit::action_btn(&label, None, kit::ButtonVariant::Pill, None, &ctx);
        if selected_id == Some(id) {
            kit::set_state(&b, kit::UiState::Active, true);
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
    fn beat_delta_color_uses_distinct_theme_palette_tokens() {
        for pal in [
            crate::theme::ThemePalette::dark(),
            crate::theme::ThemePalette::light(),
        ] {
            let pocket = beat_delta_color(0.0, &pal);
            assert_eq!(beat_delta_color(-POCKET_BEAT_MS, &pal), pocket);
            assert_eq!(beat_delta_color(POCKET_BEAT_MS, &pal), pocket);

            let rushing = beat_delta_color(-8.1, &pal);
            let dragging = beat_delta_color(8.1, &pal);

            assert_eq!(pocket, pal.sem_green);
            assert_eq!(rushing, pal.sem_red);
            assert_eq!(dragging, pal.wave_cyan);
            assert_ne!(pocket, rushing);
            assert_ne!(pocket, dragging);
            assert_ne!(rushing, dragging);
        }
    }

    #[test]
    fn beat_ms_labels_hide_when_spacing_below_22px() {
        assert!(!should_show_beat_ms_labels(0.0));
        assert!(!should_show_beat_ms_labels(-5.0));
        assert!(!should_show_beat_ms_labels(f64::NAN));
        assert!(!should_show_beat_ms_labels(21.9));
        assert!(should_show_beat_ms_labels(22.0));
        assert!(should_show_beat_ms_labels(36.0));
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

    #[test]
    fn fold_practice_events_coalesces_playhead_and_preserves_state_transitions() {
        use crate::practice_rec::{CaptureStopReason, PassStorageKind};

        assert_eq!(fold_practice_events(&[]), PracticeEventEffects::default());

        let events = vec![
            PracticeEvent::Playhead {
                song_pos_s: 1.0,
                pass_frame: 48_000,
            },
            PracticeEvent::CountInTick {
                beat_index: 2,
                accent: false,
                silent: false,
            },
            PracticeEvent::ReviewFrame {
                song_pos_s: 2.5,
                frame: 120_000,
                total_frames: 240_000,
            },
            PracticeEvent::SceneCue { song_pos_s: 2.5 },
            PracticeEvent::CountInComplete,
            PracticeEvent::BiasStatusBanner {
                message: Some("".to_string()),
            },
            PracticeEvent::PassCompleted {
                pass_id: 1,
                label: "Pass 1".to_string(),
                frames: 240_000,
                storage: PassStorageKind::Ram,
            },
            PracticeEvent::CaptureStopped {
                reason: CaptureStopReason::UserStopped,
                saved_passes: 1,
            },
            PracticeEvent::ReviewEnded,
            PracticeEvent::Error("boom".to_string()),
            PracticeEvent::StateChanged(EngineState::Idle),
            PracticeEvent::MetronomeTick {
                time_s: 2.5,
                accent: true,
            },
        ];
        let eff = fold_practice_events(&events);
        assert_eq!(eff.latest_playhead_s, Some(2.5));
        assert!(eff.trigger_auto_switch);
        assert!(eff.need_rebuild_pills);
        assert!(eff.open_popover_on_complete);
        assert!(eff.need_refresh);
        assert_eq!(eff.count_in_text, Some(None));
        assert_eq!(eff.banner_override, Some(None));
        assert_eq!(eff.error_msg.as_deref(), Some("boom"));

        let banner_on = fold_practice_events(&[PracticeEvent::BiasStatusBanner {
            message: Some("BIAS offline".to_string()),
        }]);
        assert_eq!(
            banner_on.banner_override,
            Some(Some("BIAS offline".to_string()))
        );
        assert!(banner_on.need_refresh);
    }
}
