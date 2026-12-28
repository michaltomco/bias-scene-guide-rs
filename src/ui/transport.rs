use super::*;

pub(super) fn toggle_full_song_play(app: &Rc<RefCell<App>>) {
    {
        let a = app.borrow();
        if a.rec_engine.is_running() {
            drop(a);
            toggle_rec_record(app);
            return;
        }
        a.rec_preview.stop();
    }
    let start_ci_at = {
        let mut a = app.borrow_mut();
        if a.play_metro.is_count_in_active() {
            cancel_loop_count_in(&mut a);
            a.last_loop_check_pos = None;
            a.player.pause();
            a.cur_playing = false;
            a.anim_active = false;
            refresh_player_widgets(&a);
            sync_play_metronome(&a);
            return;
        }
        if !a.cur_playing && a.loop_enabled && a.loop_count_in {
            if let Some((la, _lb)) = a.loop_range {
                Some(la)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(la) = start_ci_at {
        start_loop_count_in(app, la);
        return;
    }
    let playing = {
        let mut a = app.borrow_mut();
        a.last_loop_check_pos = None;
        a.player.toggle_play();
        let snap = a.player.snapshot();
        a.cur_playing = snap.playing;
        a.cur_pos = snap.pos;
        if a.cur_playing {
            let p = a.cur_pos;
            snap_tab_clock(&mut a, Some(p));
        } else {
            a.anim_active = false;
        }
        refresh_player_widgets(&a);
        sync_play_metronome(&a);
        a.cur_playing
    };
    if playing {
        ensure_tab_anim(app);
        maybe_auto_switch(app, true);
    }
}

pub(super) fn toggle_play(app: &Rc<RefCell<App>>) {
    let handoff = {
        let a = app.borrow();
        if a.rec_engine.is_running() {
            drop(a);
            toggle_rec_record(app);
            return;
        }
        if a.rec_open {
            drop(a);
            toggle_rec_backing(app);
            return;
        }
        play_space_handoff(
            is_practice_capturing(&a),
            is_practice_reviewing(&a),
            a.dropdowns.is_open(ToolbarDropdown::Practice),
        )
    };
    match handoff {
        PlaySpaceAction::StopCapture => toggle_practice_capture(app),
        PlaySpaceAction::ToggleReviewPause => toggle_practice_review(app),
        PlaySpaceAction::StopReviewAndResumeMpv => stop_practice_review_and_resume_mpv(app),
        PlaySpaceAction::NormalTogglePlay => toggle_full_song_play(app),
    }
}

pub(super) fn seek_by(app: &Rc<RefCell<App>>, delta: f64) {
    let target = {
        let mut a = app.borrow_mut();
        cancel_loop_count_in(&mut a);
        a.last_loop_check_pos = None;
        let dur = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        let t = (a.cur_pos + delta).clamp(
            0.0,
            if dur > 0.0 {
                (dur - 0.1).max(0.0)
            } else {
                36000.0
            },
        );
        a.cur_pos = t;
        snap_tab_clock(&mut a, Some(t));
        a.player.seek(t);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
        }
        refresh_player_widgets(&a);
        t
    };
    let _ = target;
    maybe_auto_switch(app, true);
}

pub(super) fn jump_marker(app: &Rc<RefCell<App>>, delta: i32) {
    let target_opt = {
        let a = app.borrow();
        let pos = a.cur_pos;
        let grace = if a.cur_playing { 2.0 } else { 0.5 };
        if a.markers.is_empty() {
            if let Some((la, lb)) = a.loop_range {
                Some(if delta > 0 { lb } else { la })
            } else {
                None
            }
        } else if delta > 0 {
            a.markers
                .iter()
                .find(|m| m.time > pos + 0.25)
                .map(|m| m.time)
        } else {
            let mut prev = None;
            for m in &a.markers {
                if m.time < pos - grace {
                    prev = Some(m.time);
                } else {
                    break;
                }
            }
            Some(prev.unwrap_or(a.markers[0].time))
        }
    };
    if let Some(t) = target_opt {
        {
            let mut a = app.borrow_mut();
            cancel_loop_count_in(&mut a);
            a.last_loop_check_pos = None;
            a.cur_pos = t;
            snap_tab_clock(&mut a, Some(t));
            a.player.seek(t);
            if let Some(ref tc) = a.tab_canvas {
                tc.set_auto_follow(true);
                refresh_tab_follow_btn(&a);
            }
            refresh_player_widgets(&a);
        }
        maybe_auto_switch(app, true);
    }
}

pub(super) fn adjust_volume(app: &Rc<RefCell<App>>, delta: f64) {
    let (scale_opt, new_v, player) = {
        let a = app.borrow();
        (
            a.vol_scale.clone(),
            (a.player.volume() + delta).round().clamp(0.0, 100.0),
            a.player.clone(),
        )
    };
    if let Some(sc) = scale_opt {
        sc.set_value(new_v);
    } else {
        player.set_volume(new_v);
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
    let clamped = crate::mpv::clamp_transpose(semitones);
    let refresh_parts = {
        let a = app.borrow();
        a.player.set_transpose(clamped);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_transpose(clamped);
        }
        refresh_transpose_widgets(&a);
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
    let a = app.borrow();
    let muted = a.player.toggle_mute();
    a.audio_settings.set_master_muted(muted);
    refresh_playback_vol_widgets(&a);
}

pub(super) fn cycle_mode(app: &Rc<RefCell<App>>, delta: i32) {
    let (nxt_opt, rec_open) = {
        let mut a = app.borrow_mut();
        let Some(ref s) = a.song else {
            return;
        };
        let avail: Vec<&str> = ALL_TRACK_MODES
            .iter()
            .copied()
            .filter(|m| s.tracks.contains_key(*m))
            .collect();
        if avail.len() <= 1 {
            return;
        }
        let idx = avail
            .iter()
            .position(|m| *m == a.cur_mode.as_str())
            .unwrap_or(0) as i32;
        let nxt = avail[(idx + delta).rem_euclid(avail.len() as i32) as usize];
        if nxt != "full" {
            a.mix_inst = nxt.strip_prefix("no_").unwrap_or(nxt).to_string();
        }
        a.player.set_mode(nxt);
        a.cur_mode = nxt.to_string();
        handle_practice_mix_change(&mut a, nxt);
        refresh_player_widgets(&a);
        (Some(nxt.to_string()), a.rec_open)
    };
    if rec_open && let Some(nxt) = nxt_opt {
        request_rec_mix_decode(app, &nxt, false);
    }
}

pub(super) fn toggle_auto(app: &Rc<RefCell<App>>) {
    let force_sw = {
        let mut a = app.borrow_mut();
        if a.markers.is_empty() {
            return;
        }
        a.auto_switch = !a.auto_switch;
        save_current_prefs(&a);
        if !a.auto_switch {
            a.auto_last_key = None;
        }
        refresh_player_widgets(&a);
        a.auto_switch
    };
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
        let (playing, open_tabs, wrap_to) = {
            let mut a = app_c.borrow_mut();
            if a.song.is_none() {
                a.tick_id = None;
                return ControlFlow::Break;
            }
            if a.dragging {
                refresh_player_widgets(&a);
                return ControlFlow::Continue;
            }
            if let Some(ci_mode) = a.play_metro.active_count_in_mode() {
                a.last_loop_check_pos =
                    armed_loop_check_pos(a.loop_enabled, a.loop_count_in, a.loop_range);
                a.cur_playing = true;
                if ci_mode == metronome::LoopCountInMode::PreRoll {
                    let snap = a.player.snapshot();
                    a.cur_pos = snap.pos;
                    if snap.duration > 0.0 {
                        a.cur_dur = snap.duration;
                    }
                    a.cur_mode = snap.mode.clone();
                } else if let Some((la, _)) = a.loop_range {
                    a.cur_pos = la;
                }
                refresh_count_in_badge(&a);
                refresh_player_widgets(&a);
                return ControlFlow::Continue;
            }
            let was_playing = a.cur_playing;
            let snap = a.player.snapshot();
            a.cur_playing = snap.playing;
            a.cur_pos = snap.pos;
            if snap.duration > 0.0 {
                a.cur_dur = snap.duration;
            }
            a.cur_mode = snap.mode.clone();
            let wrap_to = if a.loop_enabled && a.loop_count_in && !a.rec_open {
                if let Some((la, lb)) = a.loop_range {
                    let audio_now = snap.extrapolated_pos();
                    let prev_pos = a.last_loop_check_pos;
                    if should_wrap_loop_count_in(
                        prev_pos,
                        audio_now,
                        snap.pos,
                        snap.playing,
                        was_playing,
                        la,
                        lb,
                    ) {
                        a.last_loop_check_pos = None;
                        Some(la)
                    } else {
                        a.last_loop_check_pos = if snap.playing { Some(audio_now) } else { None };
                        None
                    }
                } else {
                    a.last_loop_check_pos = None;
                    None
                }
            } else {
                a.last_loop_check_pos = None;
                None
            };
            if wrap_to.is_none() {
                if snap.playing && !was_playing {
                    snap_tab_clock(&mut a, Some(snap.pos));
                } else if !snap.playing {
                    a.tab_smooth_pos = snap.pos;
                }
                refresh_count_in_badge(&a);
                refresh_player_widgets(&a);
                sync_play_metronome(&a);
            }
            (snap.playing, a.tabs_open, wrap_to)
        };
        if let Some(la) = wrap_to {
            start_loop_count_in(&app_c, la);
            return ControlFlow::Continue;
        }
        maybe_auto_switch(&app_c, false);
        if playing && open_tabs {
            ensure_tab_anim(&app_c);
        } else if !playing {
            app_c.borrow_mut().anim_active = false;
        }
        ControlFlow::Continue
    });
    app.borrow_mut().tick_id = Some(tid);
}

pub(super) fn resolve_fallback_bpm(a: &App) -> f64 {
    let Some(ref song) = a.song else {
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
        a.song.as_ref().map(|s| s.duration).unwrap_or(180.0)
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
    let slug = a.song.as_ref().map(|s| s.slug.clone()).unwrap_or_default();
    let tab_sig = a.tab_view_sig.clone().unwrap_or_default();
    let cache_key = format!("{}|{}|{}", slug, has_tabs, tab_sig);
    let audio_path = a.song.as_ref().and_then(|s| {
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
    let mut a = app.borrow_mut();
    a.metronome_enabled = !a.metronome_enabled;
    let on = a.metronome_enabled;
    a.rec_live.riff_click_enabled.store(on, Ordering::Relaxed);
    a.play_metro.set_enabled(on);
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
    sync_play_metronome(&a);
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
