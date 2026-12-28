use super::*;

#[derive(Default)]
pub(super) struct PlaybackFollowUps {
    pub(super) start_count_in_at: Option<f64>,
    pub(super) rec_mix_decode: Option<String>,
    pub(super) ensure_tab_anim: bool,
    pub(super) maybe_auto_switch_force: Option<bool>,
    pub(super) rebuild_practice_pills: bool,
    pub(super) start_rec_preview: bool,
    pub(super) start_rec_capture: bool,
}

fn current_audio_owner(a: &App) -> AudioOwner {
    if a.rec_engine.is_running() {
        AudioOwner::RecordingCapture
    } else if a.rec_preview.playing_id().is_some() {
        AudioOwner::RecordingPreview
    } else if is_practice_capturing(a) {
        AudioOwner::PracticeCapture
    } else if is_practice_reviewing(a) {
        let paused = a
            .practice_engine
            .as_ref()
            .map(|e| e.snapshot().is_review_paused())
            .unwrap_or(false);
        AudioOwner::PracticeReview { paused }
    } else if let Some(mode) = a.play_metro.active_count_in_mode() {
        AudioOwner::LoopCountIn { mode }
    } else if a.cur_playing {
        AudioOwner::Mpv
    } else {
        AudioOwner::Idle
    }
}

pub(super) fn snapshot_playback_state_from_app(a: &App) -> PlaybackState {
    if a.licks.in_lick_mode() {
        let duration_s = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.licks
                .active_lick
                .as_ref()
                .map(|l| l.duration_s.max(0.1))
                .unwrap_or(0.1)
        };
        return PlaybackState {
            owner: current_audio_owner(a),
            song_slug: a
                .licks
                .active_lick
                .as_ref()
                .map(|l| format!("lick:{}", l.id)),
            duration_s,
            available_mixes: vec!["full".to_string()],
            scene_marker_times: Vec::new(),
            position_s: a.cur_pos,
            playing: a.cur_playing,
            mix_mode: "full".to_string(),
            volume: a.player.volume(),
            muted: a.player.muted(),
            transpose: a.player.transpose(),
            metronome_enabled: a.metronome_enabled,
            loop_enabled: a.licks.ephemeral_loop.is_some(),
            selected_loop_id: None,
            loop_range: a.licks.ephemeral_loop,
            loop_speed: a.loop_speed,
            loop_count_in: a.loop_count_in,
            loop_silent_count_in: a.loop_silent_count_in,
            locked_speed: app_practice_locked_speed(a),
            last_loop_check_pos: None,
            rec_drawer_open: false,
            lick_mode: true,
            loops: Vec::new(),
        };
    }
    let tab_grid = if a.loop_enabled && !a.saved_loops.is_empty() {
        current_tab_beat_grid(a)
    } else {
        None
    };
    let loops = a
        .saved_loops
        .iter()
        .map(|l| {
            let (start_s, end_s) = metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref());
            LoopSpec {
                id: l.id.clone(),
                start_s,
                end_s,
            }
        })
        .collect();
    let available_mixes = a
        .setup_session
        .song()
        .as_ref()
        .map(|s| {
            ALL_TRACK_MODES
                .iter()
                .filter(|m| s.tracks.contains_key(**m))
                .map(|m| (*m).to_string())
                .collect()
        })
        .unwrap_or_default();
    let duration_s = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
    };
    PlaybackState {
        owner: current_audio_owner(a),
        song_slug: a.setup_session.song().map(|s| s.slug.clone()),
        duration_s,
        available_mixes,
        scene_marker_times: a.setup_session.markers().iter().map(|m| m.time).collect(),
        position_s: a.cur_pos,
        playing: a.cur_playing,
        mix_mode: a.cur_mode.clone(),
        volume: a.player.volume(),
        muted: a.player.muted(),
        transpose: a.player.transpose(),
        metronome_enabled: a.metronome_enabled,
        loop_enabled: a.loop_enabled,
        selected_loop_id: a.selected_loop_id.clone(),
        loop_range: a.loop_range,
        loop_speed: a.loop_speed,
        loop_count_in: a.loop_count_in,
        loop_silent_count_in: a.loop_silent_count_in,
        locked_speed: app_practice_locked_speed(a),
        last_loop_check_pos: a.last_loop_check_pos,
        rec_drawer_open: a.rec_open,
        lick_mode: false,
        loops,
    }
}

pub(super) fn sync_playback_coord_from_app(a: &mut App) {
    let state = snapshot_playback_state_from_app(a);
    a.playback_coord.sync_external_state(state);
}

fn sync_app_mirror_from_coord(a: &mut App) {
    let st = a.playback_coord.state().clone();
    a.cur_pos = st.position_s;
    a.cur_playing = st.playing;
    a.cur_mode = st.mix_mode;
    a.loop_enabled = st.loop_enabled;
    a.selected_loop_id = st.selected_loop_id;
    a.loop_range = st.loop_range;
    a.loop_speed = st.loop_speed;
    a.loop_count_in = st.loop_count_in;
    a.loop_silent_count_in = st.loop_silent_count_in;
    a.last_loop_check_pos = st.last_loop_check_pos;
    a.metronome_enabled = st.metronome_enabled;
    a.rec_open = st.rec_drawer_open;
    if st.lick_mode {
        a.licks.ephemeral_loop = st.loop_range;
    }
}

pub(super) fn execute_playback_plan_borrowed(
    a: &mut App,
    plan: &PlaybackPlan,
) -> PlaybackFollowUps {
    sync_app_mirror_from_coord(a);
    let mut follow = PlaybackFollowUps::default();
    let mut refresh_transport = false;
    let mut refresh_loop = false;
    let mut refresh_practice = false;
    let mut refresh_recording = false;

    for effect in &plan.effects {
        match effect {
            PlaybackEffect::MpvPlay => {
                a.player.resume();
                let p = a.cur_pos;
                snap_tab_clock(a, Some(p));
            }
            PlaybackEffect::MpvPause => {
                a.player.pause();
            }
            PlaybackEffect::MpvPauseAt { pos_s } => {
                a.cur_pos = *pos_s;
                a.cur_playing = false;
                snap_tab_clock(a, Some(*pos_s));
                a.player.pause_at(*pos_s);
            }
            PlaybackEffect::MpvSeek { pos_s } => {
                a.cur_pos = *pos_s;
                snap_tab_clock(a, Some(*pos_s));
                a.player.seek(*pos_s);
            }
            PlaybackEffect::MpvSetAbLoop {
                start_s,
                end_s,
                seek,
            } => {
                if *seek {
                    a.cur_pos = *start_s;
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
                a.cur_mode = mix_mode.clone();
                a.player.set_mode(mix_mode);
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
                if let Some(ref tc) = a.tab_canvas {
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
            PlaybackEffect::SyncPlayMetronome {
                mpv_playing,
                suppressed,
            } => {
                a.play_metro.sync_playback(*mpv_playing, *suppressed);
            }
            PlaybackEffect::StopPracticeCapture => {
                if let Some(ref mut eng) = a.practice_engine {
                    let _ = eng.stop_capture();
                }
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
            PlaybackEffect::StopPracticeReview => {
                if let Some(ref mut eng) = a.practice_engine {
                    let _ = eng.stop_review();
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
                a.rec_live
                    .riff_click_enabled
                    .store(*enabled, Ordering::Relaxed);
                a.play_metro.set_enabled(*enabled);
            }
            PlaybackEffect::StartRecordingPreview => {
                follow.start_rec_preview = true;
            }
            PlaybackEffect::StopRecordingPreview => {
                a.rec_preview.stop();
            }
            PlaybackEffect::StartRecordingCapture => {
                follow.start_rec_capture = true;
            }
            PlaybackEffect::StopRecordingCapture => {
                a.rec_engine.stop();
            }
            PlaybackEffect::CloseRecordingDrawer => {
                a.rec_open = false;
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
            PlaybackEffect::StartPracticeCapture { .. }
            | PlaybackEffect::StartPracticeReview { .. } => {}
        }
    }

    if refresh_loop {
        update_loop_controls(a);
        refresh_loop_speed_widgets(a);
        refresh_loop_btn(a);
        refresh_loop_count_in_btns(a);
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
    sync_playback_coord_from_app(a);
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
        if !a.rec_engine.is_running() {
            a.rec_preview.stop();
        }
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::SeekTo { target_s });
        if reset_tab_follow && let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
        }
        follow
    };
    run_playback_followups(app, follow);
}

pub(super) fn toggle_play(app: &Rc<RefCell<App>>) {
    let practice_popover_open = app.borrow().dropdowns.is_open(ToolbarDropdown::Practice);
    let plan = dispatch_playback(
        app,
        PlaybackIntent::TogglePlay {
            practice_popover_open,
        },
    );
    if plan.effects.contains(&PlaybackEffect::StopPracticeCapture) {
        set_toolbar_dropdown_open(app, ToolbarDropdown::Practice, true);
    }
}

pub(super) fn seek_by(app: &Rc<RefCell<App>>, delta: f64) {
    let follow = {
        let mut a = app.borrow_mut();
        let (_, follow) =
            dispatch_playback_borrowed(&mut a, PlaybackIntent::SeekBy { delta_s: delta });
        if let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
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
        if let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
        }
        follow
    };
    run_playback_followups(app, follow);
}

pub(super) fn adjust_volume(app: &Rc<RefCell<App>>, delta: f64) {
    let (scale_opt, new_v) = {
        let a = app.borrow();
        (
            a.vol_scale.clone(),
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
    if let Some(ref vb) = a.vol_box {
        if a.player.muted() || a.player.volume() <= 0.5 {
            vb.add_css_class("vol-muted");
        } else {
            vb.remove_css_class("vol-muted");
        }
    }
    if let Some(ref vi) = a.vol_icon {
        vi.queue_draw();
    }
    if let Some(ref pi) = a.sound_play_mute_icon {
        pi.queue_draw();
    }
}

pub(super) fn refresh_instrument_vol_widgets(a: &mut App) {
    let avail = a.inst_available;
    let pct = a.inst_vol_pct.clamp(0.0, MAX_INSTRUMENT_PCT);
    let muted = a.inst_vol_muted;
    if let Some(ref box_w) = a.inst_vol_box {
        box_w.set_sensitive(avail);
        if avail {
            box_w.remove_css_class("sound-row-disabled");
        } else {
            box_w.add_css_class("sound-row-disabled");
        }
        if avail && (muted || pct <= 0.5) {
            box_w.add_css_class("vol-muted");
        } else {
            box_w.remove_css_class("vol-muted");
        }
    }
    if let Some(ref sc) = a.inst_vol_scale {
        a.syncing_inst_vol = true;
        sc.set_value(pct);
        a.syncing_inst_vol = false;
    }
    if let Some(ref lbl) = a.inst_vol_pct_lbl {
        if avail {
            lbl.set_text(&format!("{}%", pct.round() as i32));
        } else {
            lbl.set_text("—");
        }
    }
    if let Some(ref ic) = a.inst_vol_icon {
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
                a.dropdowns.is_open(ToolbarDropdown::Tuner),
                volume.muted,
                &mut a.tuner_muted_bias,
            ) {
                a.inst_vol_muted = true;
                a.inst_audio.request_set_mute(true);
            }
        }
    }
    refresh_instrument_vol_widgets(a);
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

pub(super) fn refresh_transpose_btn_style(a: &App) {
    if let Some(ref b) = a.transpose_btn {
        if a.dropdowns.is_pinned(ToolbarDropdown::Transpose) {
            b.add_css_class("transpose-on");
        } else {
            b.remove_css_class("transpose-on");
        }
    }
    if let Some(ref ic) = a.transpose_icon {
        ic.queue_draw();
    }
}

pub(super) fn refresh_transpose_widgets(a: &App) {
    let s = a.player.transpose();
    if let Some(ref entry) = a.transpose_entry {
        let formatted = format_transpose_semitones(s);
        if entry.text() != formatted {
            entry.set_text(&formatted);
        }
        if s != crate::mpv::DEFAULT_TRANSPOSE {
            entry.add_css_class("transpose-active");
        } else {
            entry.remove_css_class("transpose-active");
        }
    }
    if let Some(ref btn) = a.transpose_minus_btn {
        btn.set_sensitive(s > crate::mpv::MIN_TRANSPOSE);
    }
    if let Some(ref btn) = a.transpose_plus_btn {
        btn.set_sensitive(s < crate::mpv::MAX_TRANSPOSE);
    }
    refresh_transpose_btn_style(a);
}

pub(super) fn set_transpose(app: &Rc<RefCell<App>>, semitones: i32) {
    let _ = dispatch_playback(app, PlaybackIntent::SetTranspose { semitones });
    let refresh_parts = {
        let a = app.borrow();
        a.tab_parts_open && a.tab_score.is_some()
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
    if let Some(ref b) = a.vol_btn {
        if a.dropdowns.is_pinned(ToolbarDropdown::Sound) {
            b.add_css_class("sound-on");
        } else {
            b.remove_css_class("sound-on");
        }
    }
    if let Some(ref ic) = a.vol_icon {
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
            let was_playing = a.cur_playing;
            let ci_mode = a.play_metro.active_count_in_mode();
            let snap = a.player.snapshot();
            if snap.duration > 0.0 {
                a.cur_dur = snap.duration;
            }
            if ci_mode != Some(metronome::LoopCountInMode::Silent) {
                a.cur_mode = snap.mode.clone();
            }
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
                    a.tab_smooth_pos = snap.pos;
                }
            }
            (follow, snap.eof_seq)
        };
        let mut adjusted_follow = follow;
        if adjusted_follow.ensure_tab_anim && !app_c.borrow().tabs_open {
            adjusted_follow.ensure_tab_anim = false;
        }
        run_playback_followups(&app_c, adjusted_follow);
        poll_routines_and_playlists(&app_c, eof_seq);
        ControlFlow::Continue
    });
    app.borrow_mut().tick_id = Some(tid);
}

pub(super) fn resolve_fallback_bpm(a: &App) -> f64 {
    let Some(song) = a.setup_session.song() else {
        return 120.0;
    };
    let song_dir = a
        .rec_explicit_dir
        .clone()
        .unwrap_or_else(|| crate::util::playalong_dir_path().join(&song.slug));
    rec_store::resolve_fallback_bpm(a.rec_session.as_ref(), &song.slug, &song_dir).unwrap_or(120.0)
}

pub(super) fn refresh_play_metronome_beats(a: &App) {
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(180.0)
    };
    let fb_bpm = resolve_fallback_bpm(a);
    let has_tabs = a.tab_score.is_some() && !a.tab_slots.is_empty();
    let base_beats = metronome::build_beat_schedule(
        a.tab_score.as_ref(),
        &a.tab_slots,
        a.tab_part_idx,
        fb_bpm,
        dur,
    );
    let slug = a
        .setup_session
        .song()
        .map(|s| s.slug.clone())
        .unwrap_or_default();
    let tab_sig = a.tab_view_sig.clone().unwrap_or_default();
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

pub(super) fn sync_play_metronome(a: &App) {
    let rec_busy = a.rec_engine.is_running() || a.rec_preview.playing_id().is_some();
    a.play_metro.sync_playback(a.cur_playing, rec_busy);
}

pub(super) fn refresh_metro_dropdown_widgets(a: &App) {
    let on = a.metronome_enabled;
    if let Some(ref mb) = a.metro_btn {
        if on {
            mb.add_css_class("metro-on");
        } else {
            mb.remove_css_class("metro-on");
        }
        if a.dropdowns.is_pinned(ToolbarDropdown::Metronome) {
            mb.add_css_class("metro-panel-on");
        } else {
            mb.remove_css_class("metro-panel-on");
        }
    }
    if let Some(ref mi) = a.metro_icon {
        mi.queue_draw();
    }
    if let Some(ref vr) = a.metro_vol_row {
        if !on || a.metronome_volume <= 0 {
            vr.add_css_class("vol-muted");
        } else {
            vr.remove_css_class("vol-muted");
        }
    }
    if let Some(ref mi) = a.metro_mute_icon {
        mi.queue_draw();
    }
    for (sound, btn, icon) in &a.metro_preset_btns {
        if *sound == a.metronome_sound {
            btn.add_css_class("metro-preset-on");
        } else {
            btn.remove_css_class("metro-preset-on");
        }
        icon.queue_draw();
    }
}

pub(super) fn select_metronome_sound(app: &Rc<RefCell<App>>, sound: rec_audio::MetronomeSound) {
    let vol = {
        let mut a = app.borrow_mut();
        a.metronome_sound = sound;
        a.audio_settings.set_metronome_sound(sound);
        if let Some(ref layout) = a.rec_layout {
            let updated = Arc::new(rec_audio::rebuild_slot_overlays(layout, sound));
            a.rec_layout = Some(updated);
        }
        refresh_metro_dropdown_widgets(&a);
        a.metronome_volume
    };
    schedule_prefs_save(app, false);
    crate::metronome::play_click_preview(sound, vol as f32);
}

pub(super) fn toggle_global_metronome(app: &Rc<RefCell<App>>) {
    let follow = {
        let mut a = app.borrow_mut();
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::ToggleMetronome);
        let on = a.metronome_enabled;
        if on && a.tab_score.is_none() {
            load_song_tabs_state(&mut a, false);
        }
        refresh_play_metronome_beats(&a);
        if let Some(ref wf) = a.rec_waveform {
            wf.set_flags(
                on,
                a.rec_live.count_in_enabled.load(Ordering::Relaxed),
                a.rec_engine.is_running(),
            );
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
}
