use super::*;

fn sample_song(slug: &str) -> SongSnapshot {
    SongSnapshot {
        slug: slug.to_string(),
        duration_s: 180.0,
        available_mixes: vec![
            "full".to_string(),
            "no_bass".to_string(),
            "no_guitar".to_string(),
            "bass".to_string(),
        ],
        scene_marker_times: vec![10.0, 40.0, 90.0],
        loops: vec![
            LoopSpec {
                id: "l1".to_string(),
                start_s: 20.0,
                end_s: 30.0,
            },
            LoopSpec {
                id: "l2".to_string(),
                start_s: 50.0,
                end_s: 60.0,
            },
        ],
    }
}

// -----------------------------------------------------------------------
// PlaybackRuntime fake engine adapters & tests
// -----------------------------------------------------------------------
// -----------------------------------------------------------------------
// PlaybackRuntime integration tests (real local engines + FakeAudioIo/FakeAudioCodec)
// -----------------------------------------------------------------------

use crate::audio_codec::FakeAudioCodec;
use crate::audio_io::{FakeAudioIo, WetAudioHub};
use crate::practice_rec::{BackingTracks, LockedPlaybackSettings, PracticeScope};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

type EventLog = Rc<RefCell<Vec<String>>>;

#[derive(Clone, Default)]
struct FakePlayer {
    log: EventLog,
    fail_next_play: Option<String>,
    pos_s: f64,
    volumes: Vec<f64>,
    mutes: Vec<bool>,
    speeds: Vec<f64>,
    transposes: Vec<i32>,
    mixes: Vec<String>,
    ab_loops: Vec<(f64, f64, bool)>,
}

impl PlayModePlayerAdapter for FakePlayer {
    fn load_song(
        &mut self,
        slug: &str,
        _tracks: std::collections::BTreeMap<String, String>,
        _fallback_duration_s: f64,
    ) {
        self.log.borrow_mut().push(format!("player.load({slug})"));
    }
    fn runtime_snapshot(&self) -> PlayerRuntimeSnapshot {
        PlayerRuntimeSnapshot {
            pos_s: self.pos_s,
            mix_mode: "full".to_string(),
            volume: 100.0,
            ..PlayerRuntimeSnapshot::default()
        }
    }
    fn play(&mut self) -> Result<Option<f64>, String> {
        self.log.borrow_mut().push("player.play".to_string());
        if let Some(err) = self.fail_next_play.take() {
            return Err(err);
        }
        Ok(Some(self.pos_s))
    }
    fn pause(&mut self) {
        self.log.borrow_mut().push("player.pause".to_string());
    }
    fn pause_at(&mut self, pos_s: f64) -> Option<f64> {
        self.pos_s = pos_s;
        self.log
            .borrow_mut()
            .push(format!("player.pause_at({pos_s:.1})"));
        Some(pos_s)
    }
    fn seek(&mut self, pos_s: f64) -> Option<f64> {
        self.pos_s = pos_s;
        self.log
            .borrow_mut()
            .push(format!("player.seek({pos_s:.1})"));
        Some(pos_s)
    }
    fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool) -> Option<f64> {
        self.ab_loops.push((start_s, end_s, seek));
        self.log
            .borrow_mut()
            .push(format!("player.ab_loop({start_s:.1},{end_s:.1},{seek})"));
        if seek {
            self.pos_s = start_s;
            Some(start_s)
        } else {
            None
        }
    }
    fn clear_ab_loop(&mut self, resume_if_paused: bool) {
        self.log
            .borrow_mut()
            .push(format!("player.clear_ab_loop({resume_if_paused})"));
    }
    fn set_mix(&mut self, mix_mode: &str) {
        self.mixes.push(mix_mode.to_string());
        self.log
            .borrow_mut()
            .push(format!("player.mix({mix_mode})"));
    }
    fn set_volume(&mut self, volume: f64) {
        self.volumes.push(volume);
    }
    fn set_mute(&mut self, muted: bool) {
        self.mutes.push(muted);
    }
    fn set_speed(&mut self, speed: f64) {
        self.speeds.push(speed);
        self.log
            .borrow_mut()
            .push(format!("player.speed({speed:.2})"));
    }
    fn set_transpose(&mut self, semitones: i32) {
        self.transposes.push(semitones);
    }
}

struct TestHarness {
    rt: PlaybackRuntime<FakePlayer>,
    settings: Arc<AudioMixSettings>,
    _codec: Arc<FakeAudioCodec>,
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        self.rt.engines_mut().metronome.stop();
        self.rt.engines().recording.shutdown();
        self.rt.engines_mut().lick_preview.stop();
        self.rt.engines_mut().recall_audition.stop();
        if let Some(ref eng) = self.rt.engines().practice {
            let _ = eng.stop_capture();
            let _ = eng.stop_review();
        }
    }
}

fn loaded_runtime() -> TestHarness {
    let log = Rc::new(RefCell::new(Vec::new()));
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let codec = Arc::new(FakeAudioCodec::with_default_duration_s(10.0));
    codec.insert_stereo_track(PathBuf::from("lick.wav"), vec![0.1f32; 48_000 * 2], 48_000);
    codec.insert_stereo_track(PathBuf::from("full.wav"), vec![0.1f32; 48_000 * 2], 48_000);
    let settings = Arc::new(AudioMixSettings::default());
    let wet_hub = WetAudioHub::new(fake_io.clone(), 512);
    let mut tracks = BTreeMap::new();
    tracks.insert("full".to_string(), PathBuf::from("full.wav"));
    let practice_eng = PracticeRecEngine::new(
        wet_hub,
        fake_io.clone(),
        BackingTracks::new(tracks, codec.clone()),
        settings.clone(),
    );
    let engines = PlaybackEngines {
        player: FakePlayer {
            log: Rc::clone(&log),
            ..Default::default()
        },
        metronome: PlayMetronome::with_adapters(
            Arc::new(crate::metronome::FakeMetronomeClock::default()),
            settings.clone(),
            fake_io.clone(),
            Arc::new(crate::audio_codec::FakeAudioCodec::new()),
        ),
        practice: Some(practice_eng),
        recording: RecordingController::with_audio_io(
            fake_io.clone(),
            fake_io.clone(),
            settings.clone(),
            None,
        ),
        lick_preview: LickPreviewController::new(codec.clone(), fake_io.clone()),
        recall_audition: RecallAuditionPlayer::new(fake_io),
    };
    let mut rt = PlaybackRuntime::new(engines, settings.clone());
    let _ = rt.handle(PlaybackIntent::SwitchSong {
        song: sample_song("pneuma"),
    });
    log.borrow_mut().clear();
    TestHarness {
        rt,
        settings,
        _codec: codec,
    }
}

fn sample_lick_req(id: &str) -> LickPreviewRequest {
    LickPreviewRequest {
        lick_id: id.to_string(),
        path: PathBuf::from("lick.wav"),
        emit: Arc::new(|_| {}),
    }
}

fn sample_recall_req() -> RecallAuditionRequest {
    RecallAuditionRequest {
        samples: Arc::new(vec![1000i16; 9600]),
        cursor_frame: 0,
        loop_flag: Arc::new(AtomicBool::new(true)),
        bounds: Arc::new(Mutex::new((0, 4800))),
        emit: Arc::new(|_| {}),
    }
}

fn sample_practice_cfg(slug: &str) -> CaptureConfig {
    CaptureConfig {
        song_slug: slug.to_string(),
        song_duration_s: 180.0,
        scope: PracticeScope::FullSong {
            start_s: 0.0,
            end_s: 180.0,
        },
        playhead_s: 0.0,
        locked: LockedPlaybackSettings::clamped(1.0, 0),
        mix_mode: "full".to_string(),
        latency_offset_ms: 0,
        beat_times_song_s: vec![0.0, 0.5, 1.0, 1.5],
        count_in: None,
        metronome_enabled: false,
    }
}

#[test]
fn runtime_preempts_exclusively_across_real_local_engines() {
    let mut h = loaded_runtime();

    // Start mpv -> preempt with LickPreview
    let o = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert_eq!(h.rt.state().owner, AudioOwner::Mpv);
    assert_eq!(o.snap_pos, Some(0.0));
    assert!(o.dirty.contains(DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM));

    let o =
        h.rt.handle(PlaybackIntent::StartLickPreview(sample_lick_req("lick-1")));
    assert_eq!(h.rt.state().owner, AudioOwner::LickPreview);
    assert!(o.error.is_none(), "{:?}", o.error);
    assert_eq!(h.rt.engines().lick_preview.active_lick_id(), Some("lick-1"));
    assert!(o.dirty.contains(DirtyUi::LICKS | DirtyUi::TRANSPORT));

    // LickPreview -> RecallAudition (returns recall_seq on RuntimeOutcome)
    let o =
        h.rt.handle(PlaybackIntent::StartRecallAudition(sample_recall_req()));
    assert_eq!(h.rt.state().owner, AudioOwner::RecallAudition);
    assert!(o.error.is_none(), "{:?}", o.error);
    assert!(o.recall_seq.is_some());
    assert_eq!(h.rt.engines().lick_preview.active_lick_id(), None);
    assert!(h.rt.engines().recall_audition.is_playing());
    assert!(
        o.dirty
            .contains(DirtyUi::LICKS | DirtyUi::RECALL | DirtyUi::TRANSPORT)
    );

    // RecallAudition -> PracticeCapture
    let o = h.rt.handle(PlaybackIntent::StartPracticeCapture(
        PracticeCaptureStart::Start(Box::new(sample_practice_cfg("pneuma"))),
    ));
    assert_eq!(h.rt.state().owner, AudioOwner::PracticeCapture);
    assert!(o.error.is_none(), "{:?}", o.error);
    assert!(!h.rt.engines().recall_audition.is_playing());
    assert!(
        o.dirty
            .contains(DirtyUi::RECALL | DirtyUi::PRACTICE | DirtyUi::TRANSPORT)
    );

    // PracticeCapture -> StopPracticeCapture
    let o = h.rt.handle(PlaybackIntent::StopPracticeCapture);
    assert_eq!(h.rt.state().owner, AudioOwner::Idle);
    assert_eq!(h.rt.state().locked_speed, None);
    assert!(o.dirty.contains(DirtyUi::PRACTICE | DirtyUi::TRANSPORT));
}

#[test]
fn runtime_rolls_back_and_surfaces_typed_rejections_and_banners() {
    let mut h = loaded_runtime();

    // Player play failure
    h.rt.engines_mut().player.fail_next_play = Some("mpv offline".to_string());
    let o = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert_eq!(h.rt.state().owner, AudioOwner::Idle);
    assert!(!h.rt.state().playing);
    assert_eq!(o.error.as_deref(), Some("mpv offline"));
    assert!(o.dirty.contains(DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM));

    // PracticeCapture BiasUnavailable sets bias_banner on RuntimeOutcome.
    let o = h.rt.handle(PlaybackIntent::StartPracticeCapture(
        PracticeCaptureStart::BiasUnavailable,
    ));
    assert_eq!(
        o,
        RuntimeOutcome {
            rejected_reason: Some(RejectReason::BiasUnavailable),
            bias_banner: true,
            ..Default::default()
        }
    );

    // PracticeEngine unavailable rolls back cleanly after preempting LickPreview.
    let _ =
        h.rt.handle(PlaybackIntent::StartLickPreview(sample_lick_req("l1")));
    h.rt.set_practice_engine(None);
    let o = h.rt.handle(PlaybackIntent::StartPracticeCapture(
        PracticeCaptureStart::Start(Box::new(sample_practice_cfg("pneuma"))),
    ));
    assert_eq!(h.rt.state().owner, AudioOwner::Idle);
    assert_eq!(h.rt.engines().lick_preview.active_lick_id(), None);
    assert_eq!(o.error.as_deref(), Some("practice engine unavailable"));
    assert!(
        o.dirty
            .contains(DirtyUi::LICKS | DirtyUi::PRACTICE | DirtyUi::TRANSPORT)
    );

    // PracticeReview without selected pass rejects.
    let o = h.rt.handle(PlaybackIntent::StartPracticeReview {
        has_selected_pass: false,
    });
    assert_eq!(
        o.rejected_reason,
        Some(RejectReason::NoSelectedPracticePass)
    );

    // RecordingPreview without layout rejects.
    let o = h.rt.handle(PlaybackIntent::StartRecordingPreview {
        target: RecordingPreviewTarget::Backing,
        has_layout: false,
    });
    assert_eq!(o.rejected_reason, Some(RejectReason::NoRecordingLayout));

    // RecordingCapture without loop rejects.
    let o = h.rt.handle(PlaybackIntent::StartRecordingCapture {
        input_port: "in:0".to_string(),
        has_layout: true,
        has_loop: false,
    });
    assert_eq!(o.rejected_reason, Some(RejectReason::NoRecordingLoop));

    // RecallAudition with empty samples rolls back to Idle.
    let o =
        h.rt.handle(PlaybackIntent::StartRecallAudition(RecallAuditionRequest {
            samples: Arc::new(Vec::new()),
            cursor_frame: 0,
            loop_flag: Arc::new(AtomicBool::new(false)),
            bounds: Arc::new(Mutex::new((0, 0))),
            emit: Arc::new(|_| {}),
        }));
    assert_eq!(h.rt.state().owner, AudioOwner::Idle);
    assert!(o.error.is_some());
    assert!(o.dirty.contains(DirtyUi::RECALL | DirtyUi::TRANSPORT));
}

#[test]
fn runtime_fans_out_volume_mute_metronome_transpose_and_live_rec_mix_decode() {
    let mut h = loaded_runtime();

    // Volume clamps and writes directly into shared AudioMixSettings.
    let o = h.rt.handle(PlaybackIntent::SetVolume { volume: 120.0 });
    assert_eq!(o.dirty, DirtyUi::TRANSPORT);
    assert_eq!(h.rt.engines().player.volumes, vec![100.0]);
    assert!((h.settings.master_volume() - 1.0).abs() < 1e-6);

    let _ = h.rt.handle(PlaybackIntent::SetVolume { volume: 42.0 });
    assert!((h.settings.master_volume() - 0.42).abs() < 1e-5);

    // Mute writes directly into shared AudioMixSettings and player.
    let _ = h.rt.handle(PlaybackIntent::ToggleMute);
    assert!(h.settings.is_master_muted());
    assert_eq!(h.rt.engines().player.mutes, vec![true]);

    // Transpose clamps and marks TAB_TRANSPOSE + TRANSPORT dirty.
    let o = h.rt.handle(PlaybackIntent::SetTranspose { semitones: 19 });
    assert_eq!(o.dirty, DirtyUi::TRANSPORT | DirtyUi::TAB_TRANSPOSE);
    assert_eq!(h.rt.state().transpose, 12);
    assert_eq!(h.rt.engines().player.transposes.last(), Some(&12));
    let reset = h.rt.handle(PlaybackIntent::SetTranspose {
        semitones: DEFAULT_TRANSPOSE,
    });
    assert_eq!(
        reset,
        RuntimeOutcome {
            dirty: DirtyUi::TRANSPORT | DirtyUi::TAB_TRANSPOSE,
            ..Default::default()
        }
    );

    // Metronome toggle fans out directly to RecordingController + PlayMetronome.
    let o = h.rt.handle(PlaybackIntent::ToggleMetronome);
    assert_eq!(o.dirty, DirtyUi::TRANSPORT);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !h.rt.engines().recording.snapshot().riff_click_enabled {
        assert!(
            std::time::Instant::now() < deadline,
            "RecordingController riff_click_enabled did not turn true"
        );
        std::thread::yield_now();
    }

    // Loop selection & nudge emit snap_pos on RuntimeOutcome.
    let o = h.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".to_string(),
    });
    assert_eq!(o.snap_pos, Some(20.0));
    assert!(o.dirty.contains(DirtyUi::LOOP | DirtyUi::TRANSPORT));
    assert_eq!(
        h.rt.engines().player.ab_loops.last(),
        Some(&(20.0, 30.0, true))
    );

    let o = h.rt.handle(PlaybackIntent::NudgeSelectedLoop {
        is_start: true,
        new_start_s: 21.0,
        new_end_s: 31.0,
    });
    assert_eq!(o.snap_pos, Some(21.0));
    assert!(o.dirty.contains(DirtyUi::LOOP | DirtyUi::TRANSPORT));

    // Recording drawer open emits rec_mix_decode on RuntimeOutcome.
    let _ = h.rt.handle(PlaybackIntent::OpenRecordingDrawer);
    let o = h.rt.handle(PlaybackIntent::SetAudioMix {
        mix_mode: "no_bass".to_string(),
    });
    assert_eq!(o.rec_mix_decode.as_deref(), Some("no_bass"));
    assert!(
        o.dirty
            .contains(DirtyUi::WAVEFORM | DirtyUi::RECORDING | DirtyUi::TRANSPORT)
    );
    assert_eq!(h.rt.engines().player.mixes, vec!["no_bass".to_string()]);
}

#[test]
fn runtime_loop_edits_refresh_controls_without_starting_playback() {
    let mut h = loaded_runtime();
    h.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".into(),
    });
    let speed = h.rt.handle(PlaybackIntent::SetLoopSpeed {
        speed: 0.8,
        source: SpeedChangeSource::Slider,
    });
    assert_eq!(
        speed,
        RuntimeOutcome {
            dirty: DirtyUi::LOOP,
            ..Default::default()
        }
    );

    let sync = h.rt.handle(PlaybackIntent::SyncLoops {
        loops: vec![LoopSpec {
            id: "l1".into(),
            start_s: 19.0,
            end_s: 30.0,
        }],
        seek_to_start: false,
    });
    let refresh = RuntimeOutcome {
        dirty: DirtyUi::LOOP | DirtyUi::TRANSPORT,
        ..Default::default()
    };
    assert_eq!(sync, refresh);
    assert_eq!(h.rt.state().loop_range, Some((19.0, 30.0)));

    let delete = h.rt.handle(PlaybackIntent::DeleteLoop {
        loop_id: "l1".into(),
    });
    assert_eq!(delete, refresh);
    assert!(!h.rt.state().loop_enabled);
}

#[test]
fn runtime_nudging_the_loop_start_cancels_a_silent_count_in_without_restarting_it() {
    let mut h = loaded_runtime();
    h.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".into(),
    });
    h.rt.handle(PlaybackIntent::ToggleSilentCountIn);
    let start = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert_eq!(start.start_count_in_at, Some(20.0));

    let nudge = h.rt.handle(PlaybackIntent::NudgeSelectedLoop {
        is_start: true,
        new_start_s: 21.0,
        new_end_s: 30.0,
    });
    assert_eq!(
        nudge,
        RuntimeOutcome {
            dirty: DirtyUi::LOOP | DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM,
            snap_pos: Some(21.0),
            cancel_count_in: true,
            ..Default::default()
        }
    );
    assert!(!h.rt.state().playing);
}

#[test]
fn runtime_update_scene_markers_emits_no_outcome_follow_ups() {
    let mut h = loaded_runtime();
    let o = h.rt.handle(PlaybackIntent::UpdateSceneMarkers {
        times: vec![5.0, 12.0],
    });
    assert_eq!(o, RuntimeOutcome::default());
    assert_eq!(h.rt.state().scene_marker_times, vec![5.0, 12.0]);
}

#[test]
fn runtime_speed_ramp_advances_with_overshoot_and_step_count_in_outcome() {
    let mut h = loaded_runtime();
    let _ = h.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".to_string(), // 20.0..=30.0
    });
    let o = h.rt.configure_speed_ramp(Some(SpeedRampConfig {
        enabled: true,
        start_speed: 0.90,
        target_speed: 1.10, // overshoot above 100%
        step: 0.10,
        passes_per_step: 2,
        count_in_on_step: true,
    }));
    assert!(o.dirty.contains(DirtyUi::LOOP));
    assert_eq!(h.rt.state().loop_speed, 0.90);
    assert!(h.rt.speed_ramp().active);

    let _ = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    let _ = h.rt.handle(PlaybackIntent::PollTick {
        pos_s: 25.0,
        extrapolated_pos_s: 25.0,
        duration_s: 180.0,
        mpv_playing: true,
    });

    // Pass 1 completes: stays at 0.90, no step Count-In.
    let o1 = h.rt.handle(PlaybackIntent::PollTick {
        pos_s: 29.97,
        extrapolated_pos_s: 29.99,
        duration_s: 180.0,
        mpv_playing: true,
    });
    assert_eq!(h.rt.state().loop_speed, 0.90);
    assert_eq!(h.rt.speed_ramp().completed_passes, 1);
    assert_eq!(o1.start_count_in_at, None);

    // Pass 2 completes -> steps to 1.00 + emits start_count_in_at on RuntimeOutcome.
    let _ = h.rt.handle(PlaybackIntent::PollTick {
        pos_s: 25.0,
        extrapolated_pos_s: 25.0,
        duration_s: 180.0,
        mpv_playing: true,
    });
    let o2 = h.rt.handle(PlaybackIntent::PollTick {
        pos_s: 29.97,
        extrapolated_pos_s: 29.99,
        duration_s: 180.0,
        mpv_playing: true,
    });
    assert_eq!(h.rt.state().loop_speed, 1.00);
    assert_eq!(h.rt.speed_ramp().completed_passes, 0);
    h.rt.execute_loop_count_in(
        &BeatSource::common_time(120.),
        o2.start_count_in_at.unwrap(),
        None,
    );
    assert!(h.rt.state().owner.is_count_in_active());
    assert_eq!(o2.start_count_in_at, Some(20.0));
    assert!(o2.dirty.contains(DirtyUi::LOOP | DirtyUi::TRANSPORT));

    // Finish Count-In and complete 2 more passes -> overshoots to 1.10 and completes ramp.
    let _ = h.rt.handle(PlaybackIntent::CountInFinished {
        pos_s: 20.0,
        playing: true,
    });
    for _ in 0..2 {
        let _ = h.rt.handle(PlaybackIntent::PollTick {
            pos_s: 25.0,
            extrapolated_pos_s: 25.0,
            duration_s: 180.0,
            mpv_playing: true,
        });
        let _ = h.rt.handle(PlaybackIntent::PollTick {
            pos_s: 29.97,
            extrapolated_pos_s: 29.99,
            duration_s: 180.0,
            mpv_playing: true,
        });
    }
    assert_eq!(h.rt.state().loop_speed, 1.10);
    assert!(!h.rt.speed_ramp().active);
}

#[test]
fn runtime_count_in_uses_silent_owner_after_refresh_reveals_short_intro() {
    let mut h = loaded_runtime();
    h.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".to_string(),
    });
    h.rt.handle(PlaybackIntent::ToggleCountIn);
    let outcome = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert_eq!(outcome.start_count_in_at, Some(20.0));
    let source = crate::count_in::BeatSource::common_time(120.);
    h.rt.execute_loop_count_in(&source, 0.5, Some((0.5, 10.5)));
    assert_eq!(
        h.rt.state().owner,
        AudioOwner::LoopCountIn {
            mode: CountInMode::Silent
        }
    );
    assert_eq!(h.rt.state().loop_range, Some((0.5, 10.5)));
    h.rt.handle(PlaybackIntent::PollTick {
        pos_s: 20.,
        extrapolated_pos_s: 20.,
        duration_s: 180.,
        mpv_playing: false,
    });
    assert_eq!(h.rt.state().position_s, 0.5);
    assert!(
        h.rt.handle(PlaybackIntent::CancelLoopCountIn)
            .cancel_count_in
    );
}

#[test]
fn runtime_count_in_can_be_cancelled_before_execute_loop_count_in() {
    // Pre-roll: CancelLoopCountIn before execute_loop_count_in must emit cancel_count_in.
    let mut h = loaded_runtime();
    h.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".to_string(),
    });
    h.rt.handle(PlaybackIntent::ToggleCountIn);
    let start = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert_eq!(start.start_count_in_at, Some(20.0));
    assert_eq!(
        h.rt.state().owner,
        AudioOwner::LoopCountIn {
            mode: CountInMode::PreRoll
        }
    );
    let cancelled = h.rt.handle(PlaybackIntent::CancelLoopCountIn);
    assert!(cancelled.cancel_count_in);
    assert_eq!(h.rt.state().owner, AudioOwner::Idle);

    // Silent + AddLoop: adding a Loop before execute_loop_count_in cancels and stops playing.
    let mut h_silent = loaded_runtime();
    h_silent.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".to_string(),
    });
    h_silent.rt.handle(PlaybackIntent::ToggleSilentCountIn);
    let start_silent = h_silent.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert_eq!(start_silent.start_count_in_at, Some(20.0));
    assert_eq!(
        h_silent.rt.state().owner,
        AudioOwner::LoopCountIn {
            mode: CountInMode::Silent
        }
    );
    let added = h_silent.rt.handle(PlaybackIntent::AddLoop {
        loop_spec: LoopSpec {
            id: "l2".to_string(),
            start_s: 10.0,
            end_s: 15.0,
        },
        seek: true,
    });
    assert!(added.cancel_count_in);
    assert_eq!(h_silent.rt.state().owner, AudioOwner::Idle);
    assert!(!h_silent.rt.state().playing);
}

#[test]
fn runtime_count_in_cancel_seek_and_clear_passes_emit_outcome_effects() {
    let mut h = loaded_runtime();
    let _ = h.rt.handle(PlaybackIntent::SelectLoop {
        loop_id: "l1".to_string(),
    });
    let _ = h.rt.handle(PlaybackIntent::ToggleSilentCountIn);
    let o = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    let source = BeatSource::common_time(120.);
    h.rt.execute_loop_count_in(&source, o.start_count_in_at.unwrap(), None);
    assert_eq!(
        h.rt.state().owner,
        AudioOwner::LoopCountIn {
            mode: CountInMode::Silent
        }
    );
    assert_eq!(o.start_count_in_at, Some(20.0));

    assert!(h.rt.engines().metronome.is_count_in_active());

    let o_seek = h.rt.handle(PlaybackIntent::SeekTo { target_s: 24.0 });
    assert_eq!(h.rt.state().owner, AudioOwner::Idle);
    assert!(o_seek.cancel_count_in);
    assert_eq!(o_seek.snap_pos, Some(24.0));
    assert!(!h.rt.engines().metronome.is_count_in_active());

    // ClearPracticePasses emits cleared_practice_passes.
    let o_clear = h.rt.handle(PlaybackIntent::ClearPracticePasses);
    assert!(o_clear.cleared_practice_passes);
    assert!(
        o_clear
            .dirty
            .contains(DirtyUi::PRACTICE | DirtyUi::TRANSPORT)
    );

    // SwitchSong clears passes only when slug changes.
    let same = h.rt.handle(PlaybackIntent::SwitchSong {
        song: sample_song("pneuma"),
    });
    assert!(!same.cleared_practice_passes);

    let other = h.rt.handle(PlaybackIntent::SwitchSong {
        song: sample_song("schism"),
    });
    assert!(other.cleared_practice_passes);

    // CancelLoopCountIn stops metronome count-in directly.
    let plan2 = source.plan(20., 20., true, 1., None);
    h.rt.engines_mut().metronome.start_loop_count_in(plan2);
    let o_cancel = h.rt.handle(PlaybackIntent::CancelLoopCountIn);
    assert!(o_cancel.cancel_count_in);
    assert!(!h.rt.engines().metronome.is_count_in_active());

    // Speed change rejected during PracticeCapture.
    let _ = h.rt.handle(PlaybackIntent::StartPracticeCapture(
        PracticeCaptureStart::Start(Box::new(sample_practice_cfg("schism"))),
    ));
    let locked = h.rt.handle(PlaybackIntent::SetLoopSpeed {
        speed: 0.70,
        source: SpeedChangeSource::Slider,
    });
    assert!(locked.speed_locked);
    assert_eq!(
        locked.rejected_reason,
        Some(RejectReason::SpeedLockedDuringCapture)
    );
    assert_eq!(h.rt.state().loop_speed, DEFAULT_SPEED);
}

#[test]
fn runtime_recording_drawer_close_and_lick_mode_exit_resync() {
    let mut h = loaded_runtime();
    let _ = h.rt.handle(PlaybackIntent::OpenRecordingDrawer);
    assert!(h.rt.state().rec_drawer_open);
    let o_close = h.rt.handle(PlaybackIntent::CloseRecordingDrawer);
    assert!(!h.rt.state().rec_drawer_open);
    assert!(
        o_close
            .dirty
            .contains(DirtyUi::RECORDING | DirtyUi::REC_DRAWER_CLOSE)
    );

    let _ = h.rt.handle(PlaybackIntent::ToggleCountIn);
    let _ = h.rt.handle(PlaybackIntent::EnterLickMode {
        lick_id: "lick-99".to_string(),
        duration_s: 12.0,
    });
    assert!(h.rt.state().lick_mode);
    let o_play = h.rt.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert_eq!(o_play.start_count_in_at, None);

    let o_exit = h.rt.handle(PlaybackIntent::ExitLickMode {
        song: sample_song("pneuma"),
        mix_mode: "no_bass".to_string(),
        position_s: 42.5,
    });
    assert!(!h.rt.state().lick_mode);
    assert_eq!(o_exit.snap_pos, Some(42.5));
    assert_eq!(h.rt.state().loops.len(), 2);
    assert!(
        o_exit
            .dirty
            .contains(DirtyUi::LOOP | DirtyUi::TRANSPORT | DirtyUi::WAVEFORM)
    );
}
