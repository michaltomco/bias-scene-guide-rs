use super::*;

// ---------------------------------------------------------------------------
// Public cross-ticket integration hooks (#112 Repertoire & out-of-band loads)
// ---------------------------------------------------------------------------

pub(in crate::ui) fn quick_queue_repertoire_seed(
    app: &Rc<RefCell<App>>,
    seed: RepertoireQueueSeed,
) {
    {
        let mut a = app.borrow_mut();
        let item = routine_item_from_seed(&a, seed);
        let last_id = a.core.routines.last_routine_id.clone();
        let outcome = {
            let App { core, .. } = &mut *a;
            core.session_mgr
                .quick_queue_item(&mut core.routines.routine_store, &last_id, item)
        };
        let target_id = match outcome {
            QuickQueueOutcome::AppendedToActiveSession { routine_id }
            | QuickQueueOutcome::AppendedToStoredRoutine { routine_id } => routine_id,
        };
        a.core.routines.last_routine_id = target_id;
        persist_routines_app(&mut a);
    }
    schedule_prefs_save(app, false);
    refresh_top_dock(&app.borrow());
    refresh_practice_hub_btn(&app.borrow());
    rebuild_routines_pane(app);
}

pub(in crate::ui) fn start_quick_queue_from_repertoire(
    app: &Rc<RefCell<App>>,
    seeds: Vec<RepertoireQueueSeed>,
) {
    if seeds.is_empty() {
        return;
    }
    let (effects, close_plan) = {
        let mut a = app.borrow_mut();
        let items: Vec<RoutineItem> = seeds
            .into_iter()
            .map(|s| routine_item_from_seed(&a, s))
            .collect();
        let routine = build_adhoc_routine("Repertoire Queue", items);
        let all_presets = BiasLibrary::global().list_presets();
        let chime = a.core.routines.routine_cue_chime;
        a.core.routines.summary = None;
        a.core.routines.adhoc_to_save = Some(routine.clone());
        a.routines.last_tick_instant = Some(Instant::now());
        let close_plan = a.core.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        let App { core, .. } = &mut *a;
        let lick_fn = |id: &str| crate::app_state::resolve_lick_target(core.licks.catalog(), id);
        let resolver =
            SongCatalogResolver::new(&core.catalog, &all_presets).with_lick_resolver(&lick_fn);
        let fx = core
            .session_mgr
            .start_routine(&routine, true, chime, &resolver);
        (fx, close_plan)
    };
    execute_dropdown_plan(app, close_plan);
    apply_routine_effects(app, effects);
    {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
    }
}

pub(in crate::ui) fn set_routine_auto_pause(
    app: &Rc<RefCell<App>>,
    reason: AutoPauseReason,
    active: bool,
) {
    let changed = {
        let mut a = app.borrow_mut();
        if let ActiveSession::Routine(r) = a.core.session_mgr.active_mut() {
            r.set_auto_pause(reason, active);
            true
        } else {
            false
        }
    };
    if changed {
        refresh_top_dock(&app.borrow());
    }
}

// ---------------------------------------------------------------------------
// Playback timer polling (EOF rising edge + routine timer tick)
// ---------------------------------------------------------------------------

pub(in crate::ui) fn poll_routines_and_playlists(app: &Rc<RefCell<App>>, eof_seq: u64) {
    let plan = {
        let mut a = app.borrow_mut();
        let now = Instant::now();
        let dt_s = a
            .routines
            .last_tick_instant
            .map(|prev| now.duration_since(prev).as_secs_f64().clamp(0.0, 2.0))
            .unwrap_or(0.0);
        a.routines.last_tick_instant = Some(now);
        a.core.poll_sessions(dt_s, eof_seq)
    };
    if !plan.routine_effects.is_empty() {
        apply_routine_effects(app, plan.routine_effects);
    }
    if !plan.playlist_effects.is_empty() {
        apply_playlist_effects(app, plan.playlist_effects);
    }
    if plan.refresh_dock {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
    }
}

fn play_routine_chime(playback: Arc<dyn AudioPlayback>, metronome_volume: i32) {
    let pcm = synthesize_routine_chime_stereo_f32(crate::audio_io::SAMPLE_RATE, metronome_volume);
    if pcm.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        match playback.open_playback(crate::audio_io::CHUNK_FRAMES, PlaybackProfile::Standard) {
            Ok(mut stream) => {
                if let Err(e) = stream.write_frames(&pcm) {
                    eprintln!("routine chime write failed: {e}");
                }
                stream.finish();
            }
            Err(e) => {
                eprintln!("routine chime open failed: {e}");
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Effect execution for Practice Routines & Playlists
// ---------------------------------------------------------------------------

pub(super) fn apply_routine_effects(app: &Rc<RefCell<App>>, effects: Vec<RoutineEffect>) {
    for eff in effects {
        match eff {
            RoutineEffect::LoadItemPaused {
                target,
                preset_override,
                start_ramp: _,
            } => {
                load_routine_item_paused(app, &target, preset_override.as_ref());
            }
            RoutineEffect::PlayCueChime => {
                let (playback, vol, enabled) = {
                    let a = app.borrow();
                    (
                        a.practice_audio_io.clone() as Arc<dyn AudioPlayback>,
                        a.core.metronome_volume(),
                        a.core.routines.routine_cue_chime,
                    )
                };
                if enabled {
                    play_routine_chime(playback, vol);
                }
            }
            RoutineEffect::Finished(summary) => {
                show_session_summary(app, summary);
            }
            RoutineEffect::Stopped(opt_summary) => {
                if let Some(summary) = opt_summary {
                    show_session_summary(app, summary);
                }
            }
            RoutineEffect::Notice(msg) => {
                eprintln!("routine: {msg}");
                app.borrow_mut().routines.notice_msg = Some(msg);
            }
        }
    }
}

pub(in crate::ui) fn apply_playlist_effects(app: &Rc<RefCell<App>>, effects: Vec<PlaylistEffect>) {
    for eff in effects {
        match eff {
            PlaylistEffect::LoadSongAndPlay {
                song_slug,
                preserve_audio_mix,
                reset_transpose,
                reset_speed,
                disable_looper,
            } => {
                load_playlist_song_and_play(
                    app,
                    &song_slug,
                    preserve_audio_mix,
                    reset_transpose,
                    reset_speed,
                    disable_looper,
                );
            }
            PlaylistEffect::Stop => {
                let _ = app
                    .borrow_mut()
                    .core
                    .dropdowns
                    .close_overlay(OverlayId::PlaylistQueue);
                if let Some(sw) = shell::ui_widgets()
                    && let Some(ref qp) = sw.routines.borrow().queue_popover
                {
                    qp.set_visible(false);
                }
            }
            PlaylistEffect::Notice(msg) => {
                eprintln!("playlist: {msg}");
                app.borrow_mut().routines.notice_msg = Some(msg);
            }
        }
    }
}

fn load_routine_item_paused(
    app: &Rc<RefCell<App>>,
    target: &RoutineItemTarget,
    preset_override: Option<&PresetOverride>,
) {
    let out = app
        .borrow_mut()
        .core
        .load_routine_item_paused(target, preset_override);
    if let Some(plan) = out.switch_plan {
        if let Some(dp) = plan.dropdown_plan {
            execute_dropdown_plan(app, dp);
        }
        if plan.ran {
            execute_activated_setup_plan(app, plan.setup_plan, Some(plan.activation));
        }
    }
    if let Some(lick_out) = out.enter_lick {
        dispatch_midi(lick_out.midi_switch, send_target);
        let mut a = app.borrow_mut();
        apply_lick_mode_chrome(&mut a);
        update_loop_controls(&a);
        refresh_player_widgets(&a);
    }
    if let Some(missing_id) = out.missing_lick_id {
        app.borrow_mut().routines.notice_msg = Some(format!("Missing Lick: {missing_id}"));
    }
    apply_playback_outcome(app, &out.playback);
}

fn load_playlist_song_and_play(
    app: &Rc<RefCell<App>>,
    slug: &str,
    preserve_audio_mix: bool,
    reset_transpose: bool,
    reset_speed: bool,
    disable_looper: bool,
) {
    let out = app.borrow_mut().core.load_playlist_song_and_play(
        slug,
        preserve_audio_mix,
        reset_transpose,
        reset_speed,
        disable_looper,
    );
    if let Some(dp) = out.switch_plan.dropdown_plan {
        execute_dropdown_plan(app, dp);
    }
    if out.switch_plan.ran {
        execute_activated_setup_plan(
            app,
            out.switch_plan.setup_plan,
            Some(out.switch_plan.activation),
        );
    }
    apply_playback_outcome(app, &out.playback);
    rebuild_playlist_queue_popover(app);
}

// ---------------------------------------------------------------------------
// Dock & Session Actions
// ---------------------------------------------------------------------------

pub(in crate::ui) fn start_routine_by_id(app: &Rc<RefCell<App>>, routine_id: &str) {
    let (effects, close_plan) = {
        let mut a = app.borrow_mut();
        let Some(routine) = a.core.routines.routine_store.get(routine_id).cloned() else {
            return;
        };
        let all_presets = BiasLibrary::global().list_presets();
        let chime = a.core.routines.routine_cue_chime;
        a.core.routines.last_routine_id = routine.id.clone();
        a.core.routines.summary = None;
        a.core.routines.adhoc_to_save = None;
        a.routines.last_tick_instant = Some(Instant::now());
        let close_plan = a.core.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        let App { core, .. } = &mut *a;
        let lick_fn = |id: &str| crate::app_state::resolve_lick_target(core.licks.catalog(), id);
        let resolver =
            SongCatalogResolver::new(&core.catalog, &all_presets).with_lick_resolver(&lick_fn);
        let fx = core
            .session_mgr
            .start_routine(&routine, false, chime, &resolver);
        (fx, close_plan)
    };
    execute_dropdown_plan(app, close_plan);
    schedule_prefs_save(app, false);
    set_toolbar_dropdown_open(app, OverlayId::PracticeHub, false);
    apply_routine_effects(app, effects);
    let a = app.borrow();
    refresh_top_dock(&a);
    refresh_practice_hub_btn(&a);
}

pub(in crate::ui) fn start_playlist_by_id(
    app: &Rc<RefCell<App>>,
    playlist_id: &str,
    start_idx: usize,
) {
    let (effects, close_plan) = {
        let mut a = app.borrow_mut();
        let Some(pl) = a.core.routines.playlist_store.get(playlist_id).cloned() else {
            return;
        };
        let all_presets = BiasLibrary::global().list_presets();
        a.core.routines.summary = None;
        a.core.routines.adhoc_to_save = None;
        let close_plan = a.core.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        let App { core, .. } = &mut *a;
        let resolver = SongCatalogResolver::new(&core.catalog, &all_presets);
        let fx = core.session_mgr.start_playlist(&pl, start_idx, &resolver);
        (fx, close_plan)
    };
    execute_dropdown_plan(app, close_plan);
    set_songs_open(app, false);
    apply_playlist_effects(app, effects);
    {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
    }
    rebuild_playlist_queue_popover(app);
}

fn dock_step(app: &Rc<RefCell<App>>, delta: i32) {
    let plan = {
        let mut a = app.borrow_mut();
        a.core.advance_active_session(delta)
    };
    apply_routine_effects(app, plan.routine_effects);
    apply_playlist_effects(app, plan.playlist_effects);
    if plan.refresh_dock {
        refresh_top_dock(&app.borrow());
    }
    if plan.refresh_practice_hub_btn {
        refresh_practice_hub_btn(&app.borrow());
    }
}

pub(in crate::ui) fn dock_prev(app: &Rc<RefCell<App>>) {
    dock_step(app, -1);
}

pub(in crate::ui) fn dock_next(app: &Rc<RefCell<App>>) {
    dock_step(app, 1);
}

pub(in crate::ui) fn dock_toggle_pause(app: &Rc<RefCell<App>>) {
    let changed = {
        let mut a = app.borrow_mut();
        if let ActiveSession::Routine(r) = a.core.session_mgr.active_mut() {
            r.toggle_pause();
            true
        } else {
            false
        }
    };
    if changed {
        refresh_top_dock(&app.borrow());
    }
}

pub(in crate::ui) fn dock_stop(app: &Rc<RefCell<App>>) {
    let (summary, close_plan) = {
        let mut a = app.borrow_mut();
        let close_plan = a.core.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        a.routines.last_tick_instant = None;
        (a.core.session_mgr.stop_current(), close_plan)
    };
    execute_dropdown_plan(app, close_plan);
    if let Some(s) = summary {
        show_session_summary(app, s);
    }
    let a = app.borrow();
    refresh_top_dock(&a);
    refresh_practice_hub_btn(&a);
}
