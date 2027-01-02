//! Dispatch through `dispatch_playback(app, intent)` or, inside an existing
//! mutable App borrow, `a.dispatch_playback(intent)`. Use the corresponding
//! `apply_playback_outcome` for outcomes embedded in a larger transition.
//! Both forms refresh borrowed widgets immediately. Follow-ups run after
//! the outermost unborrowed call or at GTK idle for a held borrow. Callers
//! may inspect the result for feedback, but must never reapply it.
use super::*;
use std::rc::Weak;

#[derive(Default)]
pub(super) struct PlaybackQueue {
    app: Weak<RefCell<App>>,
    pending: Option<DeferredUiActions>,
    idle_scheduled: bool,
    flushing: bool,
}

impl PlaybackQueue {
    pub(super) fn new(app: &Rc<RefCell<App>>) -> Self {
        Self {
            app: Rc::downgrade(app),
            ..Self::default()
        }
    }
}

impl App {
    pub(super) fn dispatch_playback(&mut self, intent: PlaybackIntent) -> RuntimeOutcome {
        let outcome = self.core.playback.handle(intent);
        self.apply_playback_outcome(&outcome);
        outcome
    }

    pub(super) fn apply_playback_outcome(&mut self, outcome: &RuntimeOutcome) {
        let Some(runtime) = queue_outcome(self, outcome) else {
            return;
        };
        let queue = &mut runtime.borrow_mut().playback;
        if queue.idle_scheduled || queue.flushing {
            return;
        }
        queue.idle_scheduled = true;
        let runtime = Rc::downgrade(&runtime);
        glib::idle_add_local(move || {
            let Some(rt) = runtime.upgrade() else {
                return ControlFlow::Break;
            };
            let Some(app) = rt.borrow().playback.app.upgrade() else {
                return ControlFlow::Break;
            };
            if app.try_borrow_mut().is_err() {
                return ControlFlow::Continue;
            }
            rt.borrow_mut().playback.idle_scheduled = false;
            flush(&rt, &app);
            ControlFlow::Break
        });
    }
}

pub(super) fn dispatch_playback(app: &Rc<RefCell<App>>, intent: PlaybackIntent) -> RuntimeOutcome {
    let outcome = app.borrow_mut().core.playback.handle(intent);
    apply_playback_outcome(app, &outcome);
    outcome
}

pub(super) fn apply_playback_outcome(app: &Rc<RefCell<App>>, outcome: &RuntimeOutcome) {
    let runtime = queue_outcome(&mut app.borrow_mut(), outcome);
    let Some(runtime) = runtime else { return };
    flush(&runtime, app);
}

fn queue_outcome(a: &mut App, outcome: &RuntimeOutcome) -> Option<Rc<RefCell<shell::UiRuntime>>> {
    let deferred = apply_dirty_ui_borrowed(a, outcome);
    let runtime = shell::try_ui_runtime().expect("playback requires the UI runtime");
    {
        let queue = &mut runtime.borrow_mut().playback;
        // A cancellation can supersede a start already taken by the current flush.
        if queue.pending.is_none()
            && !deferred.has_follow_up()
            && !(deferred.cancel_count_in && queue.flushing)
        {
            return None;
        }
        queue.pending.get_or_insert_default().merge(deferred);
    }
    Some(runtime)
}

fn flush(runtime: &RefCell<shell::UiRuntime>, app: &Rc<RefCell<App>>) {
    if runtime.borrow().playback.flushing {
        return;
    }
    runtime.borrow_mut().playback.flushing = true;
    loop {
        // GTK refresh signals can dispatch more actions, including a cancellation
        // of a Count-In we haven't started yet. Drain those before starting audio.
        let mut batch = DeferredUiActions::default();
        loop {
            let pending = runtime.borrow_mut().playback.pending.take();
            let Some(deferred) = pending else { break };
            refresh_rows_and_drawer(app, &deferred);
            batch.merge(deferred);
        }
        run_playback_effects(app, batch);
        if runtime.borrow().playback.pending.is_none() {
            break;
        }
    }
    runtime.borrow_mut().playback.flushing = false;
    let should_flush_reload = {
        let a = app.borrow();
        !a.pb().playing
            && !a.rec_running()
            && !is_practice_capturing(&a)
            && a.core.has_pending_catalog_reload()
    };
    if should_flush_reload {
        flush_deferred_catalog_reload(app);
    }
}

#[derive(Default)]
struct DeferredUiActions {
    dirty: DirtyUi,
    cancel_count_in: bool,
    start_count_in_at: Option<f64>,
    rec_mix_decode: Option<String>,
    rebuild_practice_pills: bool,
}

impl DeferredUiActions {
    fn has_follow_up(&self) -> bool {
        let synchronous = DirtyUi::TRANSPORT
            | DirtyUi::LOOP
            | DirtyUi::PRACTICE
            | DirtyUi::WAVEFORM
            | DirtyUi::TAB_TRANSPOSE;
        !synchronous.contains(self.dirty)
            || self.rebuild_practice_pills
            || self.start_count_in_at.is_some()
            || self.rec_mix_decode.is_some()
    }

    fn merge(&mut self, next: Self) {
        self.dirty |= next.dirty;
        self.rebuild_practice_pills |= next.rebuild_practice_pills;
        if next.cancel_count_in || next.start_count_in_at.is_some() {
            self.cancel_count_in = next.cancel_count_in;
            self.start_count_in_at = next.start_count_in_at;
        }
        if next.rec_mix_decode.is_some() {
            self.rec_mix_decode = next.rec_mix_decode;
        }
    }
}

fn apply_dirty_ui_borrowed(a: &mut App, outcome: &RuntimeOutcome) -> DeferredUiActions {
    let dirty = outcome.dirty;
    if dirty.contains(DirtyUi::REC_DRAWER_CLOSE) {
        // A Song change can close the drawer without a user close action.
        // Never restore the previous Song over the new setup.
        a.core.setup_session.reset_recording_on_song_reload();
    }
    let mut deferred = DeferredUiActions {
        dirty,
        cancel_count_in: outcome.cancel_count_in,
        ..DeferredUiActions::default()
    };

    if let Some(pos_s) = outcome.snap_pos {
        snap_tab_clock(a, Some(pos_s));
    }
    if outcome.cancel_count_in {
        cancel_loop_count_in(a);
    }
    if outcome.cleared_practice_passes {
        a.practice_count_in_text = None;
        a.practice_error_msg = None;
        deferred.rebuild_practice_pills = true;
    }
    if outcome.bias_banner {
        a.practice_banner_override = Some(crate::practice_rec::BIAS_UNAVAILABLE_BANNER.to_string());
    }
    deferred.start_count_in_at = outcome.start_count_in_at;
    deferred.rec_mix_decode = outcome.rec_mix_decode.clone();

    if dirty.contains(DirtyUi::WAVEFORM) {
        let mix_mode = a.pb().mix_mode.clone();
        if mix_mode != "full" {
            a.core.mix_inst = mix_mode
                .strip_prefix("no_")
                .unwrap_or(&mix_mode)
                .to_string();
        }
        sync_timeline_waveform_borrowed(a);
    }
    if dirty.contains(DirtyUi::TAB_TRANSPOSE) {
        let tr = a.pb().transpose;
        let plan = a.core.tabs_session.set_transpose(tr);
        execute_tabs_plan(a, plan);
        if let Some(views) = shell::try_ui_shell() {
            views.tabs.canvas.set_transpose(tr);
        }
    }
    if dirty.contains(DirtyUi::TRANSPORT) {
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

fn refresh_rows_and_drawer(app: &Rc<RefCell<App>>, deferred: &DeferredUiActions) {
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
        let (drawer, close_plans) = {
            let mut a = app.borrow_mut();
            a.rec_anim_active = false;
            let p1 = a.core.dropdowns.close_overlay(OverlayId::RecTabParts);
            let p2 = a.core.dropdowns.close_overlay(OverlayId::RecScenePicker);
            let drawer = shell::try_ui_shell().map(|v| v.recording.drawer.clone());
            (drawer, (p1, p2))
        };
        execute_dropdown_plan(app, close_plans.0);
        execute_dropdown_plan(app, close_plans.1);
        if let Some(d) = drawer {
            d.set_visible(false);
        }
        refresh_rec_btn_app(app);
        update_window_geometry(app);
    }
}

fn run_playback_effects(app: &Rc<RefCell<App>>, deferred: DeferredUiActions) {
    let dirty = deferred.dirty;
    if let Some(mix_mode) = deferred.rec_mix_decode {
        request_rec_mix_decode(app, &mix_mode, false);
    }
    if let Some(la) = deferred.start_count_in_at {
        start_loop_count_in(app, la);
    } else {
        if dirty.contains(DirtyUi::AUTO_SCENE_FORCE) {
            maybe_auto_switch(app, true);
        } else if dirty.contains(DirtyUi::AUTO_SCENE) {
            maybe_auto_switch(app, false);
        }
        if dirty.contains(DirtyUi::TAB_ANIM) {
            ensure_tab_anim(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use recording::tests::{pump_gtk, with_test_rec_app};

    fn activate_verse(app: &Rc<RefCell<App>>, tmp: &std::path::Path) {
        let audio = tmp.join("songs/verse/full.flac");
        std::fs::create_dir_all(audio.parent().unwrap()).unwrap();
        std::fs::write(&audio, []).unwrap();
        std::fs::write(
            tmp.join("songs.json"),
            serde_json::json!({
                "songs": [{
                    "slug": "verse", "title": "Verse", "duration": 60.0,
                    "default_inst": "bass", "tracks": { "full": audio },
                    "timelines": { "bass": [
                        { "time": 0.0, "scene": 1 },
                        { "time": 10.0, "scene": 3 }
                    ] }
                }]
            })
            .to_string(),
        )
        .unwrap();

        {
            use crate::setup_session::{ActivationRequest, ActivationTarget};
            let core = &mut app.borrow_mut().core;
            core.setup_session.activate(
                &core.catalog,
                &[],
                ActivationRequest {
                    song_slug: "verse",
                    target: ActivationTarget::StandalonePreset(bias_library::PresetInfo {
                        name: "Test Bass".into(),
                        uuid: "test-bass".into(),
                        bank: "AI Bass".into(),
                    }),
                    skip_if_same_song: false,
                    persist_prefs: false,
                },
                |_| 1,
            );
        }
    }

    #[test]
    fn adding_loop_before_idle_cancels_pending_silent_count_in() {
        with_test_rec_app(|app, tmp| {
            activate_verse(&app, tmp);
            prepare_loop(&app);
            app.borrow_mut()
                .dispatch_playback(PlaybackIntent::TogglePlay {
                    practice_popover_open: false,
                });

            add_loop_from_range(&app, 22.0, 27.0, true, None);
            pump_gtk();

            assert_eq!(app.borrow().saved_loops().len(), 1);
            assert!(!app.borrow().play_metro().is_count_in_active());
        });
    }

    #[test]
    fn playback_dispatch_forces_auto_scene_after_a_paused_seek() {
        with_test_rec_app(|app, tmp| {
            activate_verse(&app, tmp);
            app.borrow_mut().core.setup_session.set_auto_switch(true);
            let targets = crate::midi::capture_targets(|| {
                app.borrow_mut()
                    .dispatch_playback(PlaybackIntent::SeekTo { target_s: 15.0 });
                pump_gtk();
            });
            assert_eq!(
                targets,
                [SwitchTarget {
                    preset_uuid: "test-bass".into(),
                    local_scene: Some(3),
                }]
            );
        });
    }

    fn prepare_loop(app: &Rc<RefCell<App>>) {
        dispatch_playback(app, PlaybackIntent::ToggleSilentCountIn);
        dispatch_playback(
            app,
            PlaybackIntent::AddLoop {
                loop_spec: LoopSpec {
                    id: "verse".into(),
                    start_s: 8.0,
                    end_s: 20.0,
                },
                seek: true,
            },
        );
    }

    #[test]
    fn synchronous_outcome_flushes_earlier_drawer_close_before_idle() {
        with_test_rec_app(|app, _| {
            let views = shell::try_ui_shell().unwrap();
            let drawer = &views.recording.drawer;
            drawer.set_visible(true);
            app.borrow_mut().apply_playback_outcome(&RuntimeOutcome {
                dirty: DirtyUi::REC_DRAWER_CLOSE,
                ..Default::default()
            });
            assert!(drawer.get_visible());

            apply_playback_outcome(&app, &RuntimeOutcome::default());
            assert!(!drawer.get_visible());
            pump_gtk();
        });
    }

    #[test]
    fn playback_dispatch_handles_reentrant_cancel_during_drawer_close() {
        with_test_rec_app(|app, _| {
            prepare_loop(&app);
            let views = shell::try_ui_shell().unwrap();
            let drawer = &views.recording.drawer;
            drawer.set_visible(true);
            let pause = views.widgets.recall.borrow().pause_lbl.clone().unwrap();
            pause.set_text("Resume");
            let nested_refresh = Rc::new(Cell::new(false));
            drawer.connect_visible_notify({
                let app = app.clone();
                let pause = pause.clone();
                let nested_refresh = nested_refresh.clone();
                move |_| {
                    dispatch_playback(&app, PlaybackIntent::CancelLoopCountIn);
                    apply_playback_outcome(
                        &app,
                        &RuntimeOutcome {
                            dirty: DirtyUi::RECALL,
                            ..Default::default()
                        },
                    );
                    nested_refresh.set(pause.text() == "Pause");
                }
            });
            app.borrow_mut()
                .dispatch_playback(PlaybackIntent::TogglePlay {
                    practice_popover_open: false,
                });
            apply_playback_outcome(
                &app,
                &RuntimeOutcome {
                    dirty: DirtyUi::REC_DRAWER_CLOSE,
                    ..Default::default()
                },
            );
            assert!(
                !nested_refresh.get(),
                "follow-ups recursed inside the GTK signal"
            );
            assert_eq!(pause.text(), "Pause");
            pump_gtk();
            assert!(!app.borrow().play_metro().is_count_in_active());
        });
    }

    #[test]
    fn playback_dispatch_cancels_pending_count_in_before_idle() {
        with_test_rec_app(|app, _| {
            prepare_loop(&app);
            {
                let mut a = app.borrow_mut();
                a.dispatch_playback(PlaybackIntent::TogglePlay {
                    practice_popover_open: false,
                });
                a.dispatch_playback(PlaybackIntent::CancelLoopCountIn);
            }
            pump_gtk();
            assert!(!app.borrow().play_metro().is_count_in_active());
        });
    }

    #[test]
    fn playback_dispatch_starts_loop_count_in_after_a_held_borrow() {
        with_test_rec_app(|app, _| {
            prepare_loop(&app);
            {
                let mut a = app.borrow_mut();
                a.dispatch_playback(PlaybackIntent::TogglePlay {
                    practice_popover_open: false,
                });
                assert!(!a.play_metro().is_count_in_active());
            }
            pump_gtk();
            assert!(app.borrow().play_metro().is_count_in_active());
            dispatch_playback(&app, PlaybackIntent::CancelLoopCountIn);
        });
    }

    #[test]
    fn nudging_loop_start_runs_tab_anim_follow_up_after_cancelling_silent_count_in() {
        with_test_rec_app(|app, _| {
            prepare_loop(&app);
            dispatch_playback(
                &app,
                PlaybackIntent::TogglePlay {
                    practice_popover_open: false,
                },
            );
            pump_gtk();
            assert!(app.borrow().play_metro().is_count_in_active());
            app.borrow_mut().anim_active = true;

            dispatch_playback(
                &app,
                PlaybackIntent::NudgeSelectedLoop {
                    is_start: true,
                    new_start_s: 9.0,
                    new_end_s: 20.0,
                },
            );
            pump_gtk();

            assert!(!app.borrow().play_metro().is_count_in_active());
            assert!(!app.borrow().pb().playing);
            assert!(!app.borrow().anim_active);
            assert_eq!(app.borrow().pb().position_s, 9.0);
        });
    }

    #[test]
    fn playback_dispatch_merges_refreshes_and_uses_latest_count_in_and_mix() {
        with_test_rec_app(|app, _| {
            let views = shell::try_ui_shell().unwrap();
            let drawer = &views.recording.drawer;
            drawer.set_visible(true);
            let pause = views.widgets.recall.borrow().pause_lbl.clone().unwrap();
            pause.set_text("Resume");
            dispatch_playback(&app, PlaybackIntent::ToggleSilentCountIn);
            {
                let mut a = app.borrow_mut();
                a.apply_playback_outcome(&RuntimeOutcome {
                    dirty: DirtyUi::REC_DRAWER_CLOSE,
                    start_count_in_at: Some(5.0),
                    rec_mix_decode: Some("bass".into()),
                    ..Default::default()
                });
                a.apply_playback_outcome(&RuntimeOutcome {
                    dirty: DirtyUi::RECALL,
                    start_count_in_at: Some(12.0),
                    rec_mix_decode: Some("no_bass".into()),
                    ..Default::default()
                });
                assert!(drawer.get_visible());
                assert_eq!(pause.text(), "Resume");
            }
            pump_gtk();
            assert!(!drawer.get_visible());
            assert_eq!(pause.text(), "Pause");
            assert!(app.borrow().play_metro().is_count_in_active());
            assert_eq!(app.borrow().pb().position_s, 12.0);
            dispatch_playback(&app, PlaybackIntent::CancelLoopCountIn);
            let deadline = Instant::now() + std::time::Duration::from_secs(2);
            while app.borrow().rec_controller().snapshot().active_mix_mode != "no_bass" {
                assert!(
                    Instant::now() < deadline,
                    "latest Audio Mix was never decoded"
                );
                std::thread::yield_now();
            }
        });
    }
}
