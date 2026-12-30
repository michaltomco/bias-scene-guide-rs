use super::audio_popovers::{
    BiasPopoverView, MetronomePopoverView, MixPopoverView, SoundPopoverView,
};
use super::*;
use crate::practice_rec::PracticeRecEngine;

pub(super) struct TransportView {
    pub(super) play_btn: Button,
    pub(super) play_icon: DrawingArea,
    pub(super) timeline: DrawingArea,
    pub(super) tl_hover_lbl: Label,
    pub(super) time_cur: Label,
    pub(super) count_in_lbl: Label,
    pub(super) time_tot: Label,
    pub(super) scene_semaphore_box: gtk4::Box,
    pub(super) edit_btn: Button,
    pub(super) edit_icon: DrawingArea,
    pub(super) loop_btn: Button,
    pub(super) loop_icon: DrawingArea,
    pub(super) rec_btn: Button,
    pub(super) rec_icon: DrawingArea,
    pub(super) tab_ctrl_sep: gtk4::Separator,
    pub(super) mix: MixPopoverView,
    pub(super) sound: SoundPopoverView,
    pub(super) bias: BiasPopoverView,
    pub(super) metro: MetronomePopoverView,
}

#[derive(Default)]
pub(super) struct PlaybackFollowUps {
    pub(super) start_count_in_at: Option<f64>,
    pub(super) rec_mix_decode: Option<String>,
    pub(super) ensure_tab_anim: bool,
    pub(super) maybe_auto_switch_force: Option<bool>,
    pub(super) rebuild_practice_pills: bool,
    pub(super) rebuild_lick_rows: bool,
    pub(super) refresh_recall_ui: bool,
    pub(super) start_rec_preview: bool,
    pub(super) start_rec_capture: bool,
    pub(super) close_rec_drawer: bool,
}

#[derive(Default)]
struct ExclusiveTeardownFlags {
    rebuild_lick_rows: bool,
    refresh_recall_ui: bool,
}

fn apply_exclusive_engine_teardown_effect(
    effect: &PlaybackEffect,
    lick_preview: &mut crate::lick_library::LickPreviewController,
    recall_audition: &mut crate::recall_buffer::RecallAuditionPlayer,
    rec_controller: &RecordingController,
    practice_engine: Option<&mut PracticeRecEngine>,
    play_metro: &mut metronome::PlayMetronome,
    flags: &mut ExclusiveTeardownFlags,
) -> bool {
    match effect {
        PlaybackEffect::SyncPlayMetronome {
            mpv_playing,
            suppressed,
        } => {
            play_metro.sync_playback(*mpv_playing, *suppressed);
            true
        }
        PlaybackEffect::StopPracticeCapture => {
            if let Some(eng) = practice_engine {
                let _ = eng.stop_capture();
            }
            true
        }
        PlaybackEffect::StopPracticeReview => {
            if let Some(eng) = practice_engine {
                let _ = eng.stop_review();
            }
            true
        }
        PlaybackEffect::StopRecordingPreview => {
            rec_controller.stop_preview();
            true
        }
        PlaybackEffect::StopRecordingCapture => {
            rec_controller.stop_capture();
            true
        }
        PlaybackEffect::StopLickPreview => {
            lick_preview.stop();
            flags.rebuild_lick_rows = true;
            true
        }
        PlaybackEffect::StopRecallAudition => {
            recall_audition.stop();
            flags.refresh_recall_ui = true;
            true
        }
        _ => false,
    }
}

pub(super) fn execute_playback_plan_borrowed(
    a: &mut App,
    plan: &PlaybackPlan,
) -> PlaybackFollowUps {
    let mut follow = PlaybackFollowUps::default();
    let mut teardown_flags = ExclusiveTeardownFlags::default();
    let mut refresh_transport = false;
    let mut refresh_loop = false;
    let mut refresh_practice = false;
    let mut refresh_recording = false;

    for effect in &plan.effects {
        if apply_exclusive_engine_teardown_effect(
            effect,
            &mut a.licks.preview,
            &mut a.recall.audition,
            &a.rec_controller,
            a.practice_engine.as_mut(),
            &mut a.play_metro,
            &mut teardown_flags,
        ) {
            continue;
        }
        match effect {
            PlaybackEffect::MpvPlay => {
                a.player.resume();
                let p = a.pb().position_s;
                snap_tab_clock(a, Some(p));
            }
            PlaybackEffect::MpvPause => {
                a.player.pause();
            }
            PlaybackEffect::MpvPauseAt { pos_s } => {
                snap_tab_clock(a, Some(*pos_s));
                a.player.pause_at(*pos_s);
            }
            PlaybackEffect::MpvSeek { pos_s } => {
                snap_tab_clock(a, Some(*pos_s));
                a.player.seek(*pos_s);
            }
            PlaybackEffect::MpvSetAbLoop {
                start_s,
                end_s,
                seek,
            } => {
                if *seek {
                    snap_tab_clock(a, Some(*start_s));
                }
                a.player.set_ab_loop(*start_s, *end_s, false, *seek);
            }
            PlaybackEffect::MpvClearAbLoop { resume_if_paused } => {
                a.player.clear_ab_loop(*resume_if_paused);
            }
            PlaybackEffect::MpvSetMix { mix_mode } => {
                if mix_mode != "full" {
                    a.mix_inst = mix_mode.strip_prefix("no_").unwrap_or(mix_mode).to_string();
                }
                a.player.set_mode(mix_mode);
                sync_timeline_waveform_borrowed(a);
            }
            PlaybackEffect::MpvSetVolume { volume } => {
                a.player.set_volume(*volume);
                a.audio_settings.set_master_volume((*volume / 100.0) as f32);
            }
            PlaybackEffect::MpvSetMute { muted } => {
                a.player.set_mute(*muted);
                a.audio_settings.set_master_muted(*muted);
            }
            PlaybackEffect::MpvSetSpeed { speed } => {
                a.player.set_speed(*speed);
            }
            PlaybackEffect::MpvSetTranspose { semitones } => {
                a.player.set_transpose(*semitones);
                if let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
                    tc.set_transpose(*semitones);
                }
            }
            PlaybackEffect::StartLoopCountIn {
                loop_start_s,
                silent: _,
            } => {
                follow.start_count_in_at = Some(*loop_start_s);
            }
            PlaybackEffect::CancelLoopCountIn => {
                cancel_loop_count_in(a);
            }
            PlaybackEffect::ClearPracticePasses => {
                a.practice_count_in_text = None;
                a.practice_error_msg = None;
                if let Some(ref eng) = a.practice_engine {
                    eng.clear_passes();
                }
                follow.rebuild_practice_pills = true;
            }
            PlaybackEffect::PausePracticeReview => {
                if let Some(ref eng) = a.practice_engine {
                    let _ = eng.set_review_paused(true);
                }
            }
            PlaybackEffect::ResumePracticeReview => {
                if let Some(ref eng) = a.practice_engine {
                    let _ = eng.set_review_paused(false);
                }
            }
            PlaybackEffect::SetPracticeMix { mix_mode } => {
                handle_practice_mix_change(a, mix_mode);
            }
            PlaybackEffect::SetPracticeVolume { volume } => {
                a.audio_settings.set_master_volume((*volume / 100.0) as f32);
            }
            PlaybackEffect::SetPracticeMute { muted } => {
                a.audio_settings.set_master_muted(*muted);
            }
            PlaybackEffect::SetRecLiveMix { mix_mode } => {
                follow.rec_mix_decode = Some(mix_mode.clone());
            }
            PlaybackEffect::SetRecLiveVolume { volume } => {
                a.audio_settings.set_master_volume((*volume / 100.0) as f32);
            }
            PlaybackEffect::SetRecLiveMute { muted } => {
                a.audio_settings.set_master_muted(*muted);
            }
            PlaybackEffect::SetRecLiveMetronome { enabled } => {
                a.rec_controller.set_riff_click_enabled(*enabled);
                a.play_metro.set_enabled(*enabled);
            }
            PlaybackEffect::StartRecordingPreview => {
                follow.start_rec_preview = true;
            }
            PlaybackEffect::StartRecordingCapture => {
                follow.start_rec_capture = true;
            }
            PlaybackEffect::CloseRecordingDrawer => {
                follow.close_rec_drawer = true;
            }
            PlaybackEffect::RefreshTransportUi => {
                refresh_transport = true;
            }
            PlaybackEffect::RefreshLoopUi => {
                refresh_loop = true;
            }
            PlaybackEffect::RefreshPracticeUi => {
                refresh_practice = true;
            }
            PlaybackEffect::RefreshRecordingUi => {
                refresh_recording = true;
            }
            PlaybackEffect::MaybeAutoSwitchScene { force } => {
                let prev = follow.maybe_auto_switch_force.unwrap_or(false);
                follow.maybe_auto_switch_force = Some(prev || *force);
            }
            PlaybackEffect::EnsureTabAnim => {
                follow.ensure_tab_anim = true;
            }
            PlaybackEffect::StopTabAnim => {
                a.anim_active = false;
            }
            PlaybackEffect::SyncPlayMetronome { .. }
            | PlaybackEffect::StopPracticeCapture
            | PlaybackEffect::StopPracticeReview
            | PlaybackEffect::StopRecordingPreview
            | PlaybackEffect::StopRecordingCapture
            | PlaybackEffect::StopLickPreview
            | PlaybackEffect::StopRecallAudition
            | PlaybackEffect::StartPracticeCapture { .. }
            | PlaybackEffect::StartPracticeReview { .. } => {}
        }
    }

    follow.rebuild_lick_rows |= teardown_flags.rebuild_lick_rows;
    follow.refresh_recall_ui |= teardown_flags.refresh_recall_ui;

    if refresh_loop {
        update_loop_controls(a);
        refresh_loop_speed_widgets(a);
        refresh_loop_btn(a);
        refresh_tab_loop_widgets(a);
    }
    if refresh_practice {
        refresh_practice_ui(a);
    }
    if refresh_recording {
        refresh_rec_controls(a);
    }
    if refresh_transport {
        refresh_count_in_badge(a);
        refresh_player_widgets(a);
        refresh_playback_vol_widgets(a);
        refresh_transpose_widgets(a);
    }

    follow
}

pub(super) fn run_playback_followups(app: &Rc<RefCell<App>>, follow: PlaybackFollowUps) {
    if follow.rebuild_practice_pills {
        rebuild_practice_pass_pills(app);
    }
    if follow.rebuild_lick_rows {
        rebuild_lick_rows(app);
    }
    if follow.refresh_recall_ui {
        refresh_recall_ui(&app.borrow());
    }
    if follow.close_rec_drawer {
        let mut a = app.borrow_mut();
        a.rec_anim_active = false;
        let _ = a.dropdowns.close_overlay(OverlayId::RecTabParts);
        let _ = a.dropdowns.close_overlay(OverlayId::RecScenePicker);
        if let Some(d) = a.shell.as_ref().map(|_s| &_s.recording.drawer) {
            d.set_visible(false);
        }
        if let Some(pb) = a.shell.as_ref().map(|_s| &_s.recording.tab_parts_box) {
            pb.set_visible(false);
        }
        if let Some(spb) = a.shell.as_ref().map(|_s| &_s.recording.scene_picker_box) {
            spb.set_visible(false);
        }
        refresh_rec_btn(&a);
        drop(a);
        update_window_geometry(app);
    }
    if follow.start_rec_capture {
        start_rec_capture_live(app);
        return;
    }
    if follow.start_rec_preview {
        start_rec_backing_live(app);
        return;
    }
    if let Some(mix_mode) = follow.rec_mix_decode {
        request_rec_mix_decode(app, &mix_mode, false);
    }
    if let Some(la) = follow.start_count_in_at {
        start_loop_count_in(app, la);
        return;
    }
    if let Some(force) = follow.maybe_auto_switch_force {
        maybe_auto_switch(app, force);
    }
    if follow.ensure_tab_anim {
        ensure_tab_anim(app);
    }
}

pub(super) fn dispatch_playback_borrowed(
    a: &mut App,
    intent: PlaybackIntent,
) -> (PlaybackPlan, PlaybackFollowUps) {
    let plan = a.playback_coord.handle(intent);
    let follow = execute_playback_plan_borrowed(a, &plan);
    (plan, follow)
}

pub(super) fn dispatch_playback(app: &Rc<RefCell<App>>, intent: PlaybackIntent) -> PlaybackPlan {
    let (plan, follow) = {
        let mut a = app.borrow_mut();
        dispatch_playback_borrowed(&mut a, intent)
    };
    run_playback_followups(app, follow);
    plan
}

pub(super) fn seek_to(app: &Rc<RefCell<App>>, target_s: f64, reset_tab_follow: bool) {
    let follow = {
        let mut a = app.borrow_mut();
        if !a.rec_running() {
            a.rec_controller.stop_preview();
        }
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::SeekTo { target_s });
        if reset_tab_follow && let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            tc.set_auto_follow(true);
        }
        follow
    };
    run_playback_followups(app, follow);
}

pub(super) fn toggle_play(app: &Rc<RefCell<App>>) {
    let practice_popover_open = app.borrow().dropdowns.is_open(OverlayId::Practice);
    let plan = dispatch_playback(
        app,
        PlaybackIntent::TogglePlay {
            practice_popover_open,
        },
    );
    if plan.effects.contains(&PlaybackEffect::StopPracticeCapture) {
        set_toolbar_dropdown_open(app, OverlayId::Practice, true);
    }
}

pub(super) fn seek_by(app: &Rc<RefCell<App>>, delta: f64) {
    let follow = {
        let mut a = app.borrow_mut();
        let (_, follow) =
            dispatch_playback_borrowed(&mut a, PlaybackIntent::SeekBy { delta_s: delta });
        if let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            tc.set_auto_follow(true);
        }
        follow
    };
    run_playback_followups(app, follow);
}

pub(super) fn jump_marker(app: &Rc<RefCell<App>>, delta: i32) {
    let follow = {
        let mut a = app.borrow_mut();
        let (_, follow) =
            dispatch_playback_borrowed(&mut a, PlaybackIntent::JumpSceneMarker { delta });
        if let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            tc.set_auto_follow(true);
        }
        follow
    };
    run_playback_followups(app, follow);
}

pub(super) fn adjust_volume(app: &Rc<RefCell<App>>, delta: f64) {
    let (scale_opt, new_v) = {
        let a = app.borrow();
        (
            a.shell
                .as_ref()
                .map(|_s| _s.transport.sound.vol_scale.clone()),
            (a.player.volume() + delta).round().clamp(0.0, 100.0),
        )
    };
    if let Some(sc) = scale_opt {
        sc.set_value(new_v);
    } else {
        let _ = dispatch_playback(app, PlaybackIntent::SetVolume { volume: new_v });
    }
}

pub(super) fn refresh_playback_vol_widgets(a: &App) {
    if let Some(vb) = a.shell.as_ref().map(|_s| &_s.transport.sound.vol_box) {
        kit::set_state(
            vb,
            kit::UiState::Muted,
            a.player.muted() || a.player.volume() <= 0.5,
        );
    }
    if let Some(vi) = a.shell.as_ref().map(|_s| &_s.transport.sound.vol_icon) {
        vi.queue_draw();
    }
    if let Some(pi) = a
        .shell
        .as_ref()
        .map(|_s| &_s.transport.sound.play_mute_icon)
    {
        pi.queue_draw();
    }
}

pub(super) fn refresh_instrument_vol_widgets(a: &mut App) {
    let avail = a.inst_available;
    let pct = a.inst_vol_pct.clamp(0.0, MAX_INSTRUMENT_PCT);
    let muted = a.inst_vol_muted;
    if let Some(box_w) = a.shell.as_ref().map(|_s| &_s.transport.bias.inst_vol_box) {
        box_w.set_sensitive(avail);
        kit::set_state(box_w, kit::UiState::Muted, !avail || muted || pct <= 0.5);
    }
    if let Some(sc) = a.shell.as_ref().map(|_s| &_s.transport.bias.inst_vol_scale) {
        a.syncing_inst_vol = true;
        sc.set_value(pct);
        a.syncing_inst_vol = false;
    }
    if let Some(lbl) = a
        .shell
        .as_ref()
        .map(|_s| &_s.transport.bias.inst_vol_pct_lbl)
    {
        if avail {
            lbl.set_text(&format!("{}%", pct.round() as i32));
        } else {
            lbl.set_text("—");
        }
    }
    if let Some(ic) = a.shell.as_ref().map(|_s| &_s.transport.bias.inst_vol_icon) {
        ic.queue_draw();
    }
}

pub(super) fn apply_instrument_audio_state(a: &mut App, st: InstrumentAudioState) {
    match st {
        InstrumentAudioState::Unavailable => {
            a.inst_available = false;
        }
        InstrumentAudioState::Available { volume, .. } => {
            a.inst_available = true;
            a.inst_vol_pct = volume.percent;
            a.inst_vol_muted = volume.muted;
            if plan_tuner_open_async_mute(
                a.dropdowns.is_open(OverlayId::Tuner),
                volume.muted,
                &mut a.tuner_muted_bias,
            ) {
                a.inst_vol_muted = true;
                a.inst_audio.request_set_mute(true);
            }
        }
    }
    refresh_instrument_vol_widgets(a);
    refresh_bias_btn(a);
    refresh_bias_route_widgets(a);
}

pub(super) fn toggle_instrument_mute(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    if !a.inst_available {
        return;
    }
    a.inst_vol_muted = !a.inst_vol_muted;
    let muted = a.inst_vol_muted;
    a.inst_audio.request_set_mute(muted);
    refresh_instrument_vol_widgets(&mut a);
    refresh_bias_btn(&a);
    refresh_bias_route_widgets(&a);
}

pub(super) fn toggle_bias_power(app: &Rc<RefCell<App>>) {
    let launch = {
        let mut a = app.borrow_mut();
        match a.bias_state {
            BiasWinState::Stopped => {
                if a.bias_launching {
                    return;
                }
                a.bias_launching = true;
                refresh_bias_btn(&a);
                true
            }
            BiasWinState::Visible | BiasWinState::Hidden => false,
        }
    };
    std::thread::spawn(move || {
        if launch {
            hypr::launch_bias_fx2();
        } else {
            hypr::close_bias_fx2();
        }
    });
}

pub(super) fn toggle_bias_window(app: &Rc<RefCell<App>>) {
    let st = {
        let mut a = app.borrow_mut();
        let s = a.bias_state;
        if s == BiasWinState::Stopped {
            a.bias_launching = true;
            refresh_bias_btn(&a);
        }
        s
    };
    std::thread::spawn(move || match st {
        BiasWinState::Stopped => hypr::launch_bias_fx2(),
        BiasWinState::Visible => hypr::hide_bias_fx2(),
        BiasWinState::Hidden => hypr::show_bias_fx2(),
    });
}

pub(super) fn adjust_instrument_volume(app: &Rc<RefCell<App>>, delta: f64) {
    let mut a = app.borrow_mut();
    if !a.inst_available {
        a.inst_audio.request_refresh();
        return;
    }
    let new_v = (a.inst_vol_pct + delta)
        .round()
        .clamp(0.0, MAX_INSTRUMENT_PCT);
    a.inst_vol_pct = new_v;
    if a.inst_vol_muted && new_v > 0.5 {
        a.inst_vol_muted = false;
        a.inst_audio.request_set_mute(false);
    }
    a.inst_audio.request_set_volume(new_v);
    refresh_instrument_vol_widgets(&mut a);
}

pub(super) fn cancel_hover_timer(slot: &mut Option<SourceId>) {
    if let Some(tid) = slot.take() {
        tid.remove();
    }
}

pub(super) fn format_transpose_semitones(semitones: i32) -> String {
    let s = crate::mpv::clamp_transpose(semitones);
    if s > 0 {
        format!("+{s}")
    } else {
        s.to_string()
    }
}

pub(super) fn parse_transpose_input(s: &str) -> Option<i32> {
    s.trim()
        .parse::<i32>()
        .ok()
        .map(crate::mpv::clamp_transpose)
}

pub(super) fn refresh_transpose_widgets(a: &App) {
    let s = a.player.transpose();
    if let Some(entry) = a
        .shell
        .as_ref()
        .map(|_s| &_s.transport.sound.transpose_entry)
    {
        let formatted = format_transpose_semitones(s);
        if entry.text() != formatted {
            entry.set_text(&formatted);
        }
        kit::set_state(
            entry,
            kit::UiState::Active,
            s != crate::mpv::DEFAULT_TRANSPOSE,
        );
    }
    if let Some(btn) = a
        .shell
        .as_ref()
        .map(|_s| &_s.transport.sound.transpose_minus_btn)
    {
        btn.set_sensitive(s > crate::mpv::MIN_TRANSPOSE);
    }
    if let Some(btn) = a
        .shell
        .as_ref()
        .map(|_s| &_s.transport.sound.transpose_plus_btn)
    {
        btn.set_sensitive(s < crate::mpv::MAX_TRANSPOSE);
    }
    refresh_compact_overflow_widgets(a);
}

pub(super) fn set_transpose(app: &Rc<RefCell<App>>, semitones: i32) {
    let clamped = crate::mpv::clamp_transpose(semitones);
    let _ = dispatch_playback(app, PlaybackIntent::SetTranspose { semitones: clamped });
    let refresh_parts = {
        let a = app.borrow();
        a.dropdowns.is_open(OverlayId::TabSettings) && a.tabs_session.has_score()
    };
    if refresh_parts {
        refresh_tabs_widgets(app);
    }
}

pub(super) fn adjust_transpose(app: &Rc<RefCell<App>>, delta: i32) {
    let next = app.borrow().player.transpose() + delta;
    set_transpose(app, next);
}

pub(super) fn commit_transpose_entry(app: &Rc<RefCell<App>>, raw: &str) {
    if let Some(val) = parse_transpose_input(raw) {
        set_transpose(app, val);
    } else {
        refresh_transpose_widgets(&app.borrow());
    }
}

pub(super) fn refresh_sound_btn_style(a: &App) {
    if let Some(b) = a.shell.as_ref().map(|_s| &_s.transport.sound.vol_btn) {
        kit::set_state(
            b,
            kit::UiState::Open,
            a.dropdowns.is_pinned(OverlayId::Sound),
        );
        kit::set_state(b, kit::UiState::Muted, a.player.muted());
    }
    if let Some(ic) = a.shell.as_ref().map(|_s| &_s.transport.sound.vol_icon) {
        ic.queue_draw();
    }
}

pub(super) fn toggle_mute(app: &Rc<RefCell<App>>) {
    let _ = dispatch_playback(app, PlaybackIntent::ToggleMute);
}

pub(super) fn cycle_mode(app: &Rc<RefCell<App>>, delta: i32) {
    let _ = dispatch_playback(app, PlaybackIntent::CycleAudioMix { delta });
}

pub(super) fn toggle_auto(app: &Rc<RefCell<App>>) {
    let plan = {
        let mut a = app.borrow_mut();
        if a.setup_session.markers().is_empty() {
            return;
        }
        let next = !a.setup_session.auto_switch();
        a.run_setup_transition(|ss, cat| ss.set_auto_switch(cat, next))
    };
    let force_sw = plan.will_auto_switch;
    execute_setup_plan(app, plan);
    if force_sw {
        maybe_auto_switch(app, true);
    }
}

pub(super) fn ensure_timer(app: &Rc<RefCell<App>>) {
    if app.borrow().tick_id.is_some() {
        return;
    }
    let app_c = app.clone();
    let tid = glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let (follow, eof_seq) = {
            let mut a = app_c.borrow_mut();
            if a.setup_session.song().is_none() {
                a.tick_id = None;
                return ControlFlow::Break;
            }
            if a.dragging {
                refresh_player_widgets(&a);
                return ControlFlow::Continue;
            }
            let was_playing = a.pb().playing;
            let ci_mode = a.play_metro.active_count_in_mode();
            let snap = a.player.snapshot();
            let (_, follow) = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::PollTick {
                    pos_s: snap.pos,
                    extrapolated_pos_s: snap.extrapolated_pos(),
                    duration_s: snap.duration,
                    mpv_playing: snap.playing,
                },
            );
            if ci_mode.is_none() && follow.start_count_in_at.is_none() {
                if snap.playing && !was_playing {
                    snap_tab_clock(&mut a, Some(snap.pos));
                } else if !snap.playing {
                    a.tabs_session.set_paused_playhead(snap.pos);
                }
            }
            (follow, snap.eof_seq)
        };
        let mut adjusted_follow = follow;
        if adjusted_follow.ensure_tab_anim && !app_c.borrow().dropdowns.is_tabs_open() {
            adjusted_follow.ensure_tab_anim = false;
        }
        run_playback_followups(&app_c, adjusted_follow);
        poll_routines_and_playlists(&app_c, eof_seq);
        ControlFlow::Continue
    });
    app.borrow_mut().tick_id = Some(tid);
}

pub(super) fn resolve_fallback_bpm(a: &App) -> f64 {
    let snap = a.rec_controller.snapshot();
    if snap.slug.is_some() && snap.fallback_bpm > 0.0 {
        return snap.fallback_bpm;
    }
    120.0
}

pub(super) fn refresh_play_metronome_beats(a: &App) {
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(180.0)
    };
    let fb_bpm = resolve_fallback_bpm(a);
    let has_tabs = a.tabs_session.has_real_score() && !a.tabs_session.timed_slots().is_empty();
    let base_beats = metronome::build_beat_schedule(
        if has_tabs {
            a.tabs_session.score()
        } else {
            None
        },
        if has_tabs {
            a.tabs_session.timed_slots()
        } else {
            &[]
        },
        a.tabs_session.part_idx(),
        fb_bpm,
        dur,
    );
    let slug = a
        .setup_session
        .song()
        .map(|s| s.slug.clone())
        .unwrap_or_default();
    let tab_sig = a.tabs_session.view_sig().unwrap_or_default();
    let cache_key = format!("{}|{}|{}", slug, has_tabs, tab_sig);
    let audio_path = a.setup_session.song().and_then(|s| {
        s.tracks
            .get("drums")
            .or_else(|| s.tracks.get("full"))
            .map(PathBuf::from)
    });
    a.play_metro
        .update_song_schedule(cache_key, base_beats, has_tabs, audio_path);
}

pub(super) fn refresh_metro_dropdown_widgets(a: &App) {
    let on = a.pb().metronome_enabled;
    if let Some(mb) = a.shell.as_ref().map(|_s| &_s.transport.metro.btn) {
        kit::set_state(mb, kit::UiState::Active, on);
        kit::set_state(
            mb,
            kit::UiState::Open,
            a.dropdowns.is_pinned(OverlayId::Metronome),
        );
    }
    if let Some(mi) = a.shell.as_ref().map(|_s| &_s.transport.metro.icon) {
        mi.queue_draw();
    }
    if let Some(vr) = a.shell.as_ref().map(|_s| &_s.transport.metro.vol_row) {
        kit::set_state(
            vr,
            kit::UiState::Muted,
            !on || a.audio_settings.is_click_muted() || a.metronome_volume <= 0,
        );
    }
    if let Some(btn) = a.shell.as_ref().map(|_s| &_s.transport.metro.power_btn) {
        kit::set_state(btn, kit::UiState::Active, on);
    }
    if let Some(ic) = a.shell.as_ref().map(|_s| &_s.transport.metro.power_icon) {
        ic.set_active(on);
    }
    if let Some(mi) = a.shell.as_ref().map(|_s| &_s.transport.metro.mute_icon) {
        mi.queue_draw();
    }
    for (sound, btn, icon) in a
        .shell
        .as_ref()
        .into_iter()
        .flat_map(|_s| _s.transport.metro.preset_btns.iter())
    {
        kit::set_state(btn, kit::UiState::Active, *sound == a.metronome_sound);
        icon.queue_draw();
    }
    if let Some(oe) = a.shell.as_ref().map(|_s| &_s.transport.metro.offset_entry)
        && RootExt::focus(&a.win)
            .as_ref()
            .map(|w| !is_descendant(Some(w), Some(oe.upcast_ref())))
            .unwrap_or(true)
    {
        oe.set_text(&fmt_offset(a.metronome_offset_ms as f64 / 1000.0));
    }
    refresh_compact_overflow_widgets(a);
}

pub(super) const METRO_OFFSET_STEP_MS: i32 = 10;

pub(super) fn set_metronome_offset_ms(app: &Rc<RefCell<App>>, ms: i32) {
    let clamped = crate::audio_settings::clamp_metronome_offset_ms(ms);
    {
        let mut a = app.borrow_mut();
        a.metronome_offset_ms = clamped;
        a.audio_settings.set_metronome_offset_ms(clamped);
        if let Some(oe) = a.shell.as_ref().map(|_s| &_s.transport.metro.offset_entry) {
            oe.set_text(&fmt_offset(clamped as f64 / 1000.0));
        }
    }
    schedule_prefs_save(app, true);
}

pub(super) fn nudge_metronome_offset(app: &Rc<RefCell<App>>, delta_ms: i32) {
    let next = app.borrow().metronome_offset_ms + delta_ms;
    set_metronome_offset_ms(app, next);
}

pub(super) fn commit_metronome_offset(app: &Rc<RefCell<App>>, raw: &str) {
    if let Some(sec) = parse_offset(raw) {
        set_metronome_offset_ms(app, (sec * 1000.0).round() as i32);
    } else {
        let a = app.borrow();
        if let Some(oe) = a.shell.as_ref().map(|_s| &_s.transport.metro.offset_entry) {
            oe.set_text(&fmt_offset(a.metronome_offset_ms as f64 / 1000.0));
        }
    }
}

pub(super) fn anchor_metronome_offset_at_playhead(app: &Rc<RefCell<App>>) {
    let next_opt = {
        let a = app.borrow();
        let beats = a.play_metro.current_beats();
        metronome::snap_metronome_offset_ms(a.metronome_offset_ms, a.display_pos(), &beats)
    };
    if let Some(next_ms) = next_opt {
        set_metronome_offset_ms(app, next_ms);
    }
}

pub(super) fn select_metronome_sound(app: &Rc<RefCell<App>>, sound: click_audio::MetronomeSound) {
    let vol = {
        let mut a = app.borrow_mut();
        a.metronome_sound = sound;
        a.audio_settings.set_metronome_sound(sound);
        a.rec_controller.set_metronome_sound(sound);
        refresh_metro_dropdown_widgets(&a);
        a.metronome_volume
    };
    schedule_prefs_save(app, false);
    crate::metronome::play_click_preview(sound, vol as f32);
}

pub(super) fn toggle_metronome_mute(app: &Rc<RefCell<App>>) {
    let a = app.borrow();
    let next = !a.audio_settings.is_click_muted();
    a.audio_settings.set_click_muted(next);
    refresh_metro_dropdown_widgets(&a);
}

pub(super) fn toggle_global_metronome(app: &Rc<RefCell<App>>) {
    let follow = {
        let mut a = app.borrow_mut();
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::ToggleMetronome);
        let on = a.pb().metronome_enabled;
        if on && !a.tabs_session.has_score() {
            load_song_tabs_state(&mut a, false);
        }
        refresh_play_metronome_beats(&a);
        if let Some(wf) = a.shell.as_ref().map(|_s| &_s.recording.waveform) {
            let snap = a.rec_controller.snapshot();
            wf.set_flags(on, snap.count_in_enabled, snap.is_capturing);
        }
        refresh_metro_dropdown_widgets(&a);
        follow
    };
    run_playback_followups(app, follow);
}

// =========================================================================
// Record drawer helpers (merged BIAS Loop Recorder)
// =========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_format_transpose_semitones_signed_and_clamped() {
        assert_eq!(format_transpose_semitones(0), "0");
        assert_eq!(format_transpose_semitones(3), "+3");
        assert_eq!(format_transpose_semitones(-2), "-2");
        assert_eq!(format_transpose_semitones(12), "+12");
        assert_eq!(format_transpose_semitones(-12), "-12");
        assert_eq!(format_transpose_semitones(20), "+12");
        assert_eq!(format_transpose_semitones(-20), "-12");
    }

    #[test]
    fn test_parse_transpose_input_whitespace_clamp_and_invalid() {
        assert_eq!(parse_transpose_input("0"), Some(0));
        assert_eq!(parse_transpose_input("+0"), Some(0));
        assert_eq!(parse_transpose_input("-0"), Some(0));
        assert_eq!(parse_transpose_input("3"), Some(3));
        assert_eq!(parse_transpose_input("+3"), Some(3));
        assert_eq!(parse_transpose_input("-2"), Some(-2));
        assert_eq!(parse_transpose_input("  +4  "), Some(4));
        assert_eq!(parse_transpose_input("\t -5 \n"), Some(-5));
        assert_eq!(parse_transpose_input("12"), Some(12));
        assert_eq!(parse_transpose_input("-12"), Some(-12));
        assert_eq!(parse_transpose_input("20"), Some(12));
        assert_eq!(parse_transpose_input("-25"), Some(-12));
        assert_eq!(parse_transpose_input(""), None);
        assert_eq!(parse_transpose_input("   "), None);
        assert_eq!(parse_transpose_input("+"), None);
        assert_eq!(parse_transpose_input("-"), None);
        assert_eq!(parse_transpose_input("+ 3"), None);
        assert_eq!(parse_transpose_input("--2"), None);
        assert_eq!(parse_transpose_input("1.5"), None);
        assert_eq!(parse_transpose_input("abc"), None);
        assert_eq!(parse_transpose_input("2 semitones"), None);
        assert_eq!(parse_transpose_input("999999999999"), None);
    }

    struct ContinuousFakeReader;

    impl crate::audio_codec::PcmStream for ContinuousFakeReader {
        fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let frames = (out.len() / 2).min(64);
            for s in &mut out[..frames * 2] {
                *s = 0.1;
            }
            Ok(frames)
        }
    }

    struct ContinuousFakeDecoder;

    impl crate::audio_codec::AudioCodec for ContinuousFakeDecoder {
        fn probe_duration_s(&self, _path: &std::path::Path) -> Result<f64, String> {
            Ok(10.0)
        }

        fn open_stream(
            &self,
            _spec: &crate::audio_codec::AudioDecodeSpec,
        ) -> Result<Box<dyn crate::audio_codec::PcmStream>, String> {
            Ok(Box::new(ContinuousFakeReader))
        }

        fn decode_window_stereo_f32(
            &self,
            _path: &std::path::Path,
            _start_s: f64,
            _duration_s: f64,
        ) -> Result<Vec<f32>, String> {
            Ok(vec![0.1f32; 128])
        }

        fn compute_waveform_peaks(
            &self,
            _path: &std::path::Path,
            _duration_hint_s: f64,
            bins: usize,
        ) -> Result<crate::audio_codec::WaveformPeaks, String> {
            Ok(crate::audio_codec::WaveformPeaks {
                peaks: vec![0.1; bins],
                rms: vec![0.1; bins],
            })
        }
    }

    #[test]
    fn test_exclusive_teardown_effect_stops_live_lick_and_recall_engines() {
        let fake_io = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
        let settings = Arc::new(crate::audio_settings::AudioMixSettings::default());
        let mut coord = PlaybackCoordinator::new();
        coord.handle(PlaybackIntent::SwitchSong {
            song: crate::playback_coordinator::SongSnapshot {
                slug: "test-song".to_string(),
                duration_s: 60.0,
                available_mixes: vec!["full".to_string()],
                scene_marker_times: vec![0.0, 20.0],
                loops: Vec::new(),
            },
        });
        let mut lick_preview = crate::lick_library::LickPreviewController::new(
            Arc::new(ContinuousFakeDecoder),
            fake_io.clone(),
        );
        let mut recall_audition = crate::recall_buffer::RecallAuditionPlayer::new(fake_io.clone());
        let rec_controller = RecordingController::with_audio_io(
            fake_io.clone(),
            fake_io.clone(),
            settings.clone(),
            None,
        );
        let mut play_metro =
            metronome::PlayMetronome::with_audio_io(MpvPlayer::new(), settings, fake_io);

        let sample_buf = Arc::new(vec![1000i16; 9600]);
        let loop_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let bounds = Arc::new(std::sync::Mutex::new((0usize, 4800usize)));

        let apply = |plan: &PlaybackPlan,
                     lick_preview: &mut crate::lick_library::LickPreviewController,
                     recall_audition: &mut crate::recall_buffer::RecallAuditionPlayer,
                     play_metro: &mut metronome::PlayMetronome|
         -> ExclusiveTeardownFlags {
            let mut flags = ExclusiveTeardownFlags::default();
            for eff in &plan.effects {
                apply_exclusive_engine_teardown_effect(
                    eff,
                    lick_preview,
                    recall_audition,
                    &rec_controller,
                    None,
                    play_metro,
                    &mut flags,
                );
            }
            flags
        };

        // 1. Active Lick preview -> StartRecallAudition tears it down.
        let p = coord.handle(PlaybackIntent::StartLickPreview);
        let _ = apply(&p, &mut lick_preview, &mut recall_audition, &mut play_metro);
        lick_preview
            .start("lick-1".to_string(), PathBuf::from("dummy.wav"), |_| {})
            .expect("start lick preview");
        assert_eq!(lick_preview.active_lick_id(), Some("lick-1"));
        let p_recall = coord.handle(PlaybackIntent::StartRecallAudition);
        let flags = apply(
            &p_recall,
            &mut lick_preview,
            &mut recall_audition,
            &mut play_metro,
        );
        assert_eq!(lick_preview.active_lick_id(), None);
        assert!(flags.rebuild_lick_rows);

        // 2. Active Recall audition -> StartLickPreview tears it down.
        recall_audition
            .start(
                sample_buf.clone(),
                0,
                loop_flag.clone(),
                bounds.clone(),
                |_| {},
            )
            .expect("start recall audition");
        assert!(recall_audition.is_playing());
        let p_lick = coord.handle(PlaybackIntent::StartLickPreview);
        let flags = apply(
            &p_lick,
            &mut lick_preview,
            &mut recall_audition,
            &mut play_metro,
        );
        assert!(!recall_audition.is_playing());
        assert!(flags.refresh_recall_ui);

        // 3. Active Recall audition -> EnterLickMode tears it down.
        let p_rec = coord.handle(PlaybackIntent::StartRecallAudition);
        let _ = apply(
            &p_rec,
            &mut lick_preview,
            &mut recall_audition,
            &mut play_metro,
        );
        recall_audition
            .start(sample_buf, 0, loop_flag, bounds, |_| {})
            .expect("restart recall audition");
        assert!(recall_audition.is_playing());
        let p_enter = coord.handle(PlaybackIntent::EnterLickMode {
            lick_id: "lick-2".to_string(),
            duration_s: 10.0,
        });
        let flags = apply(
            &p_enter,
            &mut lick_preview,
            &mut recall_audition,
            &mut play_metro,
        );
        assert!(!recall_audition.is_playing());
        assert!(flags.refresh_recall_ui);

        // 4. Active Lick preview -> TogglePlay (Song playback) tears it down.
        let p_lick2 = coord.handle(PlaybackIntent::StartLickPreview);
        let _ = apply(
            &p_lick2,
            &mut lick_preview,
            &mut recall_audition,
            &mut play_metro,
        );
        lick_preview
            .start("lick-3".to_string(), PathBuf::from("dummy.wav"), |_| {})
            .expect("restart lick preview");
        assert_eq!(lick_preview.active_lick_id(), Some("lick-3"));
        let p_play = coord.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        let flags = apply(
            &p_play,
            &mut lick_preview,
            &mut recall_audition,
            &mut play_metro,
        );
        assert_eq!(lick_preview.active_lick_id(), None);
        assert!(flags.rebuild_lick_rows);

        play_metro.sync_playback(false, false);
        rec_controller.shutdown();
    }
}
