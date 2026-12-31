use super::audio_popovers::{
    BiasPopoverView, MetronomePopoverView, MixPopoverView, SoundPopoverView,
};
use super::*;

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
pub(super) struct DeferredUiActions {
    pub(super) dirty: DirtyUi,
    pub(super) start_count_in_at: Option<f64>,
    pub(super) rec_mix_decode: Option<String>,
    pub(super) rebuild_practice_pills: bool,
    pub(super) skip_tab_anim: bool,
}

pub(super) fn apply_dirty_ui_borrowed(a: &mut App, outcome: &RuntimeOutcome) -> DeferredUiActions {
    let dirty = outcome.dirty;
    let mut deferred = DeferredUiActions {
        dirty,
        ..DeferredUiActions::default()
    };

    if let Some(pos_s) = a.playback.engines_mut().player.take_snap_pos() {
        snap_tab_clock(a, Some(pos_s));
    }
    if a.playback.engines_mut().metronome.take_cancel_count_in() {
        cancel_loop_count_in(a);
    }
    if a.playback.engines_mut().practice.take_clear_passes() {
        a.practice_count_in_text = None;
        a.practice_error_msg = None;
        deferred.rebuild_practice_pills = true;
    }
    if a.playback.engines_mut().practice.take_bias_banner() {
        a.practice_banner_override = Some(crate::practice_rec::BIAS_UNAVAILABLE_BANNER.to_string());
    }
    deferred.start_count_in_at = a.playback.engines_mut().metronome.take_count_in_at();
    deferred.rec_mix_decode = a.playback.engines_mut().recording.take_live_mix_decode();

    if dirty.contains(DirtyUi::WAVEFORM) {
        let mix_mode = a.pb().mix_mode.clone();
        if mix_mode != "full" {
            a.mix_inst = mix_mode
                .strip_prefix("no_")
                .unwrap_or(&mix_mode)
                .to_string();
        }
        sync_timeline_waveform_borrowed(a);
    }
    if dirty.contains(DirtyUi::TAB_TRANSPOSE) {
        let tr = a.pb().transpose;
        let plan = a.tabs_session.set_transpose(tr);
        execute_tabs_plan(a, plan);
        if let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            tc.set_transpose(tr);
        }
    }
    if dirty.contains(DirtyUi::TRANSPORT) {
        a.audio_settings
            .set_master_volume((a.pb().volume / 100.0) as f32);
        a.audio_settings.set_master_muted(a.pb().muted);
        super::instrument_detection::sync_detector_session_busy(a);
    }
    if dirty.contains(DirtyUi::TAB_ANIM) && !a.pb().playing {
        a.anim_active = false;
    }
    if dirty.contains(DirtyUi::LOOP) {
        update_loop_controls(a);
        refresh_loop_speed_widgets(a);
        refresh_loop_btn(a);
        refresh_tab_loop_widgets(a);
    }
    if dirty.contains(DirtyUi::PRACTICE) {
        refresh_practice_ui(a);
    }
    if dirty.contains(DirtyUi::TRANSPORT) {
        refresh_count_in_badge(a);
        refresh_player_widgets(a);
        refresh_playback_vol_widgets(a);
        refresh_transpose_widgets(a);
    }

    deferred
}

pub(super) fn run_deferred_ui_actions(app: &Rc<RefCell<App>>, deferred: DeferredUiActions) {
    let dirty = deferred.dirty;
    if deferred.rebuild_practice_pills {
        rebuild_practice_pass_pills(app);
    }
    if dirty.contains(DirtyUi::LICKS) {
        rebuild_lick_rows(app);
    }
    if dirty.contains(DirtyUi::RECORDING) {
        refresh_rec_controls_app(app);
    }
    if dirty.contains(DirtyUi::RECALL) {
        refresh_recall_ui(&app.borrow());
    }
    if dirty.contains(DirtyUi::REC_DRAWER_CLOSE) {
        let (drawer, parts_box, picker_box) = {
            let mut a = app.borrow_mut();
            a.rec_anim_active = false;
            let _ = a.dropdowns.close_overlay(OverlayId::RecTabParts);
            let _ = a.dropdowns.close_overlay(OverlayId::RecScenePicker);
            (
                a.shell.as_ref().map(|_s| _s.recording.drawer.clone()),
                a.shell
                    .as_ref()
                    .map(|_s| _s.recording.tab_parts_box.clone()),
                a.shell
                    .as_ref()
                    .map(|_s| _s.recording.scene_picker_box.clone()),
            )
        };
        if let Some(d) = drawer {
            d.set_visible(false);
        }
        if let Some(pb) = parts_box {
            pb.set_visible(false);
        }
        if let Some(spb) = picker_box {
            spb.set_visible(false);
        }
        refresh_rec_btn_app(app);
        update_window_geometry(app);
    }
    if let Some(mix_mode) = deferred.rec_mix_decode {
        request_rec_mix_decode(app, &mix_mode, false);
    }
    if let Some(la) = deferred.start_count_in_at {
        start_loop_count_in(app, la);
        return;
    }
    if dirty.contains(DirtyUi::AUTO_SCENE_FORCE) {
        maybe_auto_switch(app, true);
    } else if dirty.contains(DirtyUi::AUTO_SCENE) {
        maybe_auto_switch(app, false);
    }
    if dirty.contains(DirtyUi::TAB_ANIM) && !deferred.skip_tab_anim && app.borrow().pb().playing {
        ensure_tab_anim(app);
    }
}

pub(super) fn apply_dirty_ui(app: &Rc<RefCell<App>>, outcome: &RuntimeOutcome) {
    let deferred = {
        let mut a = app.borrow_mut();
        apply_dirty_ui_borrowed(&mut a, outcome)
    };
    run_deferred_ui_actions(app, deferred);
}

pub(super) fn dispatch_playback_borrowed(a: &mut App, intent: PlaybackIntent) -> RuntimeOutcome {
    a.playback.handle(intent)
}

pub(super) fn dispatch_playback(app: &Rc<RefCell<App>>, intent: PlaybackIntent) -> RuntimeOutcome {
    let (outcome, deferred) = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, intent);
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        (outcome, deferred)
    };
    run_deferred_ui_actions(app, deferred);
    outcome
}

pub(super) fn seek_to(app: &Rc<RefCell<App>>, target_s: f64, reset_tab_follow: bool) {
    let deferred = {
        let mut a = app.borrow_mut();
        if !a.rec_running() {
            a.rec_controller().stop_preview();
        }
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::SeekTo { target_s });
        if reset_tab_follow && let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            tc.set_auto_follow(true);
        }
        apply_dirty_ui_borrowed(&mut a, &outcome)
    };
    run_deferred_ui_actions(app, deferred);
}

pub(super) fn toggle_play(app: &Rc<RefCell<App>>) {
    let was_practice_capturing = app.borrow().pb().owner.is_practice_capturing();
    let practice_popover_open = app.borrow().dropdowns.is_open(OverlayId::Practice);
    let outcome = dispatch_playback(
        app,
        PlaybackIntent::TogglePlay {
            practice_popover_open,
        },
    );
    if was_practice_capturing
        && !app.borrow().pb().owner.is_practice_capturing()
        && outcome.error.is_none()
    {
        set_toolbar_dropdown_open(app, OverlayId::Practice, true);
    }
}

pub(super) fn seek_by(app: &Rc<RefCell<App>>, delta: f64) {
    let deferred = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::SeekBy { delta_s: delta });
        if let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            tc.set_auto_follow(true);
        }
        apply_dirty_ui_borrowed(&mut a, &outcome)
    };
    run_deferred_ui_actions(app, deferred);
}

pub(super) fn jump_marker(app: &Rc<RefCell<App>>, delta: i32) {
    let deferred = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::JumpSceneMarker { delta });
        if let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            tc.set_auto_follow(true);
        }
        apply_dirty_ui_borrowed(&mut a, &outcome)
    };
    run_deferred_ui_actions(app, deferred);
}

pub(super) fn adjust_volume(app: &Rc<RefCell<App>>, delta: f64) {
    let (scale_opt, new_v) = {
        let a = app.borrow();
        (
            a.shell
                .as_ref()
                .map(|_s| _s.transport.sound.vol_scale.clone()),
            (a.player().volume() + delta).round().clamp(0.0, 100.0),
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
            a.player().muted() || a.player().volume() <= 0.5,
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
    let unmuted = a.inst_vol_muted && new_v > 0.5;
    if unmuted {
        a.inst_vol_muted = false;
        a.inst_audio.request_set_mute(false);
    }
    a.inst_audio.request_set_volume(new_v);
    refresh_instrument_vol_widgets(&mut a);
    if unmuted {
        refresh_bias_btn(&a);
        refresh_bias_route_widgets(&a);
    }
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
    let s = a.player().transpose();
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
    let (refresh_parts, refresh_tuner) = {
        let a = app.borrow();
        (
            a.dropdowns.is_open(OverlayId::TabSettings) && a.tabs_session.has_score(),
            a.dropdowns.is_open(OverlayId::Tuner),
        )
    };
    if refresh_parts {
        refresh_tabs_widgets(app);
    }
    if refresh_tuner {
        rebuild_tuner_tuning_ui(app);
    }
}

pub(super) fn adjust_transpose(app: &Rc<RefCell<App>>, delta: i32) {
    let next = app.borrow().player().transpose() + delta;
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
        kit::set_state(b, kit::UiState::Muted, a.player().muted());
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
        let (deferred, eof_seq) = {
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
            let ci_mode = a.play_metro().active_count_in_mode();
            let snap = a.player().snapshot();
            let outcome = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::PollTick {
                    pos_s: snap.pos,
                    extrapolated_pos_s: snap.extrapolated_pos(),
                    duration_s: snap.duration,
                    mpv_playing: snap.playing,
                },
            );
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            if ci_mode.is_none() && deferred.start_count_in_at.is_none() {
                if snap.playing && !was_playing {
                    snap_tab_clock(&mut a, Some(snap.pos));
                } else if !snap.playing {
                    a.tabs_session.set_paused_playhead(snap.pos);
                }
            }
            (deferred, snap.eof_seq)
        };
        let mut adjusted = deferred;
        if adjusted.dirty.contains(DirtyUi::TAB_ANIM) && !app_c.borrow().dropdowns.is_tabs_open() {
            adjusted.skip_tab_anim = true;
        }
        run_deferred_ui_actions(&app_c, adjusted);
        poll_routines_and_playlists(&app_c, eof_seq);
        ControlFlow::Continue
    });
    app.borrow_mut().tick_id = Some(tid);
}

pub(super) fn resolve_fallback_bpm(a: &App) -> f64 {
    let snap = a.rec_controller().snapshot();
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
    a.play_metro()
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
        let beats = a.play_metro().current_beats();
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
        a.rec_controller().set_metronome_sound(sound);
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
    let deferred = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::ToggleMetronome);
        let on = a.pb().metronome_enabled;
        if on && !a.tabs_session.has_score() {
            load_song_tabs_state(&mut a, false);
        }
        refresh_play_metronome_beats(&a);
        if let Some(wf) = a.shell.as_ref().map(|_s| &_s.recording.waveform) {
            let snap = a.rec_controller().snapshot();
            wf.set_flags(on, snap.count_in_enabled, snap.is_capturing);
        }
        refresh_metro_dropdown_widgets(&a);
        apply_dirty_ui_borrowed(&mut a, &outcome)
    };
    run_deferred_ui_actions(app, deferred);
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
    fn test_playback_runtime_preempts_live_lick_and_recall_engines() {
        let fake_io = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
        let settings = Arc::new(crate::audio_settings::AudioMixSettings::default());
        let lick_preview = crate::lick_library::LickPreviewController::new(
            Arc::new(ContinuousFakeDecoder),
            fake_io.clone(),
        );
        let recall_audition = crate::recall_buffer::RecallAuditionPlayer::new(fake_io.clone());
        let rec_controller = RecordingController::with_audio_io(
            fake_io.clone(),
            fake_io.clone(),
            settings.clone(),
            None,
        );
        let play_metro =
            metronome::PlayMetronome::with_audio_io(MpvPlayer::new(), settings, fake_io);
        let mut rt = new_app_playback_runtime(
            MpvPlayer::new(),
            play_metro,
            None,
            rec_controller,
            lick_preview,
            recall_audition,
        );

        let _ = rt.handle(PlaybackIntent::SwitchSong {
            song: crate::playback_coordinator::SongSnapshot {
                slug: "test-song".to_string(),
                duration_s: 60.0,
                available_mixes: vec!["full".to_string()],
                scene_marker_times: vec![0.0, 20.0],
                loops: Vec::new(),
            },
        });

        let sample_buf = Arc::new(vec![1000i16; 9600]);
        let loop_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let bounds = Arc::new(std::sync::Mutex::new((0usize, 4800usize)));
        let noop_lick: Arc<dyn Fn(crate::lick_library::LickPreviewEvent) + Send + Sync> =
            Arc::new(|_| {});
        let noop_recall: Arc<dyn Fn(crate::recall_buffer::RecallAuditionEvent) + Send + Sync> =
            Arc::new(|_| {});

        // 1. Active Lick preview -> StartRecallAudition tears it down and sets DirtyUi::LICKS.
        rt.engines_mut()
            .lick_preview
            .stage_preview(PendingLickPreview {
                lick_id: "lick-1".to_string(),
                path: PathBuf::from("dummy.wav"),
                emit: noop_lick.clone(),
            });
        let o = rt.handle(PlaybackIntent::StartLickPreview);
        assert!(o.error.is_none());
        assert_eq!(
            rt.engines().lick_preview.inner().active_lick_id(),
            Some("lick-1")
        );

        rt.engines_mut()
            .recall_audition
            .stage_audition(PendingRecallAudition {
                samples: sample_buf.clone(),
                cursor_frame: 0,
                loop_flag: loop_flag.clone(),
                bounds: bounds.clone(),
                emit: noop_recall.clone(),
            });
        let o_recall = rt.handle(PlaybackIntent::StartRecallAudition);
        assert!(o_recall.error.is_none());
        assert_eq!(rt.engines().lick_preview.inner().active_lick_id(), None);
        assert!(rt.engines().recall_audition.inner().is_playing());
        assert!(o_recall.dirty.contains(DirtyUi::LICKS | DirtyUi::RECALL));

        // 2. Active Recall audition -> StartLickPreview tears it down and sets DirtyUi::RECALL.
        rt.engines_mut()
            .lick_preview
            .stage_preview(PendingLickPreview {
                lick_id: "lick-2".to_string(),
                path: PathBuf::from("dummy.wav"),
                emit: noop_lick.clone(),
            });
        let o_lick = rt.handle(PlaybackIntent::StartLickPreview);
        assert!(o_lick.error.is_none());
        assert!(!rt.engines().recall_audition.inner().is_playing());
        assert_eq!(
            rt.engines().lick_preview.inner().active_lick_id(),
            Some("lick-2")
        );
        assert!(o_lick.dirty.contains(DirtyUi::LICKS | DirtyUi::RECALL));

        // 3. Active Lick preview -> StartRecallAudition -> EnterLickMode tears it down.
        rt.engines_mut()
            .recall_audition
            .stage_audition(PendingRecallAudition {
                samples: sample_buf,
                cursor_frame: 0,
                loop_flag,
                bounds,
                emit: noop_recall,
            });
        let _ = rt.handle(PlaybackIntent::StartRecallAudition);
        assert!(rt.engines().recall_audition.inner().is_playing());
        let o_enter = rt.handle(PlaybackIntent::EnterLickMode {
            lick_id: "lick-2".to_string(),
            duration_s: 10.0,
        });
        assert!(!rt.engines().recall_audition.inner().is_playing());
        assert!(o_enter.dirty.contains(DirtyUi::RECALL));

        // 4. Active Lick preview -> TogglePlay (Song playback) tears it down.
        rt.engines_mut()
            .lick_preview
            .stage_preview(PendingLickPreview {
                lick_id: "lick-3".to_string(),
                path: PathBuf::from("dummy.wav"),
                emit: noop_lick,
            });
        let _ = rt.handle(PlaybackIntent::StartLickPreview);
        assert_eq!(
            rt.engines().lick_preview.inner().active_lick_id(),
            Some("lick-3")
        );
        let o_play = rt.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(rt.engines().lick_preview.inner().active_lick_id(), None);
        assert!(o_play.dirty.contains(DirtyUi::LICKS));

        rt.engines_mut()
            .metronome
            .inner_mut()
            .sync_playback(false, false);
        rt.engines().recording.inner().shutdown();
    }
}
