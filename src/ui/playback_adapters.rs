use crate::lick_library::{LickPreviewController, LickPreviewEvent};
use crate::metronome::PlayMetronome;
use crate::mpv::MpvPlayer;
use crate::playback_coordinator::{
    LickPreviewAdapter, MetronomeAdapter, PlayModePlayerAdapter, PlaybackEngines, PlaybackRuntime,
    PracticeRecordingAdapter, RecallAuditionAdapter, RecordingSessionAdapter,
};
use crate::practice_rec::{CaptureConfig, PracticeEvent, PracticeRecEngine};
use crate::rec_controller::RecordingController;
use crate::recall_buffer::{RecallAuditionEvent, RecallAuditionPlayer};
use std::sync::{Arc, Mutex};

pub(super) struct MpvPlayerAdapter {
    player: MpvPlayer,
    pending_snap_pos: Option<f64>,
}

impl MpvPlayerAdapter {
    pub(super) fn new(player: MpvPlayer) -> Self {
        Self {
            player,
            pending_snap_pos: None,
        }
    }

    pub(super) fn inner(&self) -> &MpvPlayer {
        &self.player
    }

    pub(super) fn load_song(
        &mut self,
        slug: &str,
        tracks: std::collections::BTreeMap<String, String>,
        duration_s: f64,
    ) {
        self.player.load_song(slug, tracks, duration_s);
    }

    pub(super) fn stop_and_close(&mut self) {
        self.player.stop_and_close();
    }

    pub(super) fn take_snap_pos(&mut self) -> Option<f64> {
        self.pending_snap_pos.take()
    }
}

impl PlayModePlayerAdapter for MpvPlayerAdapter {
    fn play(&mut self) -> Result<(), String> {
        self.player.resume();
        self.pending_snap_pos = Some(self.player.snapshot().pos);
        Ok(())
    }

    fn pause(&mut self) {
        self.player.pause();
    }

    fn pause_at(&mut self, pos_s: f64) {
        self.pending_snap_pos = Some(pos_s);
        self.player.pause_at(pos_s);
    }

    fn seek(&mut self, pos_s: f64) {
        self.pending_snap_pos = Some(pos_s);
        self.player.seek(pos_s);
    }

    fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool) {
        if seek {
            self.pending_snap_pos = Some(start_s);
        }
        self.player.set_ab_loop(start_s, end_s, false, seek);
    }

    fn clear_ab_loop(&mut self, resume_if_paused: bool) {
        self.player.clear_ab_loop(resume_if_paused);
    }

    fn set_mix(&mut self, mix_mode: &str) {
        self.player.set_mode(mix_mode);
    }

    fn set_volume(&mut self, volume: f64) {
        self.player.set_volume(volume);
    }

    fn set_mute(&mut self, muted: bool) {
        self.player.set_mute(muted);
    }

    fn set_speed(&mut self, speed: f64) {
        self.player.set_speed(speed);
    }

    fn set_transpose(&mut self, semitones: i32) {
        self.player.set_transpose(semitones);
    }
}

pub(super) struct PlayMetronomeAdapter {
    metro: PlayMetronome,
    pending_count_in_at: Option<f64>,
    pending_cancel_count_in: bool,
}

impl PlayMetronomeAdapter {
    pub(super) fn new(metro: PlayMetronome) -> Self {
        Self {
            metro,
            pending_count_in_at: None,
            pending_cancel_count_in: false,
        }
    }

    pub(super) fn inner(&self) -> &PlayMetronome {
        &self.metro
    }

    pub(super) fn inner_mut(&mut self) -> &mut PlayMetronome {
        &mut self.metro
    }

    pub(super) fn take_count_in_at(&mut self) -> Option<f64> {
        self.pending_count_in_at.take()
    }

    pub(super) fn take_cancel_count_in(&mut self) -> bool {
        std::mem::take(&mut self.pending_cancel_count_in)
    }
}

impl MetronomeAdapter for PlayMetronomeAdapter {
    fn set_enabled(&mut self, enabled: bool) {
        self.metro.set_enabled(enabled);
    }

    fn sync_playback(&mut self, mpv_playing: bool, suppressed: bool) {
        self.metro.sync_playback(mpv_playing, suppressed);
    }

    fn start_loop_count_in(&mut self, loop_start_s: f64, _silent: bool) -> Result<(), String> {
        self.pending_cancel_count_in = false;
        self.pending_count_in_at = Some(loop_start_s);
        Ok(())
    }

    fn cancel_loop_count_in(&mut self) {
        self.pending_count_in_at = None;
        self.pending_cancel_count_in = true;
    }
}

pub(super) struct PracticeRecAdapter {
    engine: Option<PracticeRecEngine>,
    pending_capture: Option<CaptureConfig>,
    pending_clear_passes: bool,
    last_bias_banner: bool,
}

impl PracticeRecAdapter {
    pub(super) fn new(engine: Option<PracticeRecEngine>) -> Self {
        Self {
            engine,
            pending_capture: None,
            pending_clear_passes: false,
            last_bias_banner: false,
        }
    }

    pub(super) fn inner(&self) -> Option<&PracticeRecEngine> {
        self.engine.as_ref()
    }

    pub(super) fn set_engine(&mut self, engine: Option<PracticeRecEngine>) {
        self.engine = engine;
    }

    pub(super) fn stage_capture(&mut self, cfg: CaptureConfig) {
        self.pending_capture = Some(cfg);
    }

    pub(super) fn take_clear_passes(&mut self) -> bool {
        std::mem::take(&mut self.pending_clear_passes)
    }

    pub(super) fn take_bias_banner(&mut self) -> bool {
        std::mem::take(&mut self.last_bias_banner)
    }
}

impl PracticeRecordingAdapter for PracticeRecAdapter {
    fn start_capture(
        &mut self,
        _mix_mode: &str,
        _locked_speed: f64,
        _transpose: i32,
        _silent_count_in: bool,
    ) -> Result<(), String> {
        let Some(cfg) = self.pending_capture.take() else {
            return Err("practice capture config not staged".to_string());
        };
        let Some(ref mut eng) = self.engine else {
            return Err("practice engine unavailable".to_string());
        };
        let evs = eng.start_capture(cfg).map_err(|e| e.to_string())?;
        self.last_bias_banner = evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::BiasStatusBanner { message: Some(_) }));
        Ok(())
    }

    fn stop_capture(&mut self) {
        if let Some(ref mut eng) = self.engine {
            let _ = eng.stop_capture();
        }
    }

    fn start_review(&mut self, mix_mode: &str) -> Result<(), String> {
        let Some(ref eng) = self.engine else {
            return Err("practice engine unavailable".to_string());
        };
        eng.start_review(mix_mode)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn set_review_paused(&mut self, paused: bool) {
        if let Some(ref eng) = self.engine {
            let _ = eng.set_review_paused(paused);
        }
    }

    fn stop_review(&mut self) {
        if let Some(ref eng) = self.engine {
            let _ = eng.stop_review();
        }
    }

    fn set_mix(&mut self, mix_mode: &str) {
        if let Some(ref mut eng) = self.engine
            && let Err(err) = eng.hot_swap_mix(mix_mode)
        {
            eprintln!("practice mix hot-swap failed: {err}");
        }
    }

    fn set_volume(&mut self, _volume: f64) {}

    fn set_mute(&mut self, _muted: bool) {}

    fn clear_passes(&mut self) {
        if let Some(ref eng) = self.engine {
            eng.clear_passes();
        }
        self.pending_clear_passes = true;
    }
}

pub(super) enum RecPreviewTarget {
    Backing,
    Take(String),
}

pub(super) struct RecordingSessionEngineAdapter {
    controller: RecordingController,
    pending_preview: Option<RecPreviewTarget>,
    pending_capture_port: Option<String>,
    pending_live_mix_decode: Option<String>,
}

impl RecordingSessionEngineAdapter {
    pub(super) fn new(controller: RecordingController) -> Self {
        Self {
            controller,
            pending_preview: None,
            pending_capture_port: None,
            pending_live_mix_decode: None,
        }
    }

    pub(super) fn inner(&self) -> &RecordingController {
        &self.controller
    }

    pub(super) fn stage_preview(&mut self, target: RecPreviewTarget) {
        self.pending_preview = Some(target);
    }

    pub(super) fn stage_capture(&mut self, input_port: String) {
        self.pending_capture_port = Some(input_port);
    }

    pub(super) fn take_live_mix_decode(&mut self) -> Option<String> {
        self.pending_live_mix_decode.take()
    }
}

impl RecordingSessionAdapter for RecordingSessionEngineAdapter {
    fn start_preview(&mut self) -> Result<(), String> {
        let target = self
            .pending_preview
            .take()
            .unwrap_or(RecPreviewTarget::Backing);
        match target {
            RecPreviewTarget::Backing => self.controller.start_backing_preview(),
            RecPreviewTarget::Take(take_id) => self.controller.start_take_preview(take_id),
        }
    }

    fn stop_preview(&mut self) {
        self.controller.stop_preview();
    }

    fn start_capture(&mut self) -> Result<(), String> {
        let Some(port) = self.pending_capture_port.take() else {
            return Err("recording input port not staged".to_string());
        };
        self.controller.start_capture(port)
    }

    fn stop_capture(&mut self) {
        self.controller.stop_capture();
    }

    fn set_live_mix(&mut self, mix_mode: &str) {
        self.pending_live_mix_decode = Some(mix_mode.to_string());
    }

    fn set_live_volume(&mut self, _volume: f64) {}

    fn set_live_mute(&mut self, _muted: bool) {}

    fn set_live_metronome(&mut self, enabled: bool) {
        self.controller.set_riff_click_enabled(enabled);
    }
}

pub(super) struct PendingLickPreview {
    pub(super) lick_id: String,
    pub(super) path: std::path::PathBuf,
    pub(super) emit: Arc<dyn Fn(LickPreviewEvent) + Send + Sync>,
}

pub(super) struct LickPreviewEngineAdapter {
    controller: LickPreviewController,
    pending_start: Option<PendingLickPreview>,
}

impl LickPreviewEngineAdapter {
    pub(super) fn new(controller: LickPreviewController) -> Self {
        Self {
            controller,
            pending_start: None,
        }
    }

    pub(super) fn inner(&self) -> &LickPreviewController {
        &self.controller
    }

    pub(super) fn stage_preview(&mut self, pending: PendingLickPreview) {
        self.pending_start = Some(pending);
    }

    pub(super) fn clear_if_finished(&mut self, seq: u64) {
        self.controller.clear_if_finished(seq);
    }
}

impl LickPreviewAdapter for LickPreviewEngineAdapter {
    fn start_preview(&mut self) -> Result<(), String> {
        let Some(p) = self.pending_start.take() else {
            return Err("lick preview not staged".to_string());
        };
        let emit = p.emit;
        let _seq = self.controller.start(p.lick_id, p.path, move |ev| {
            emit(ev);
        })?;
        Ok(())
    }

    fn stop(&mut self) {
        self.controller.stop();
    }
}

pub(super) struct PendingRecallAudition {
    pub(super) samples: Arc<Vec<i16>>,
    pub(super) cursor_frame: usize,
    pub(super) loop_flag: Arc<std::sync::atomic::AtomicBool>,
    pub(super) bounds: Arc<Mutex<(usize, usize)>>,
    pub(super) emit: Arc<dyn Fn(RecallAuditionEvent) + Send + Sync>,
}

pub(super) struct RecallAuditionEngineAdapter {
    player: RecallAuditionPlayer,
    pending_start: Option<PendingRecallAudition>,
    last_seq: Option<u64>,
}

impl RecallAuditionEngineAdapter {
    pub(super) fn new(player: RecallAuditionPlayer) -> Self {
        Self {
            player,
            pending_start: None,
            last_seq: None,
        }
    }

    pub(super) fn inner(&self) -> &RecallAuditionPlayer {
        &self.player
    }

    pub(super) fn stage_audition(&mut self, pending: PendingRecallAudition) {
        self.pending_start = Some(pending);
    }

    pub(super) fn take_last_seq(&mut self) -> Option<u64> {
        self.last_seq.take()
    }

    pub(super) fn clear_if_finished(&mut self, seq: u64) {
        self.player.clear_if_finished(seq);
    }
}

impl RecallAuditionAdapter for RecallAuditionEngineAdapter {
    fn start_audition(&mut self) -> Result<(), String> {
        let Some(p) = self.pending_start.take() else {
            return Err("recall audition not staged".to_string());
        };
        let emit = p.emit;
        let seq = self.player.start(
            p.samples,
            p.cursor_frame,
            p.loop_flag,
            p.bounds,
            move |ev| {
                emit(ev);
            },
        )?;
        self.last_seq = Some(seq);
        Ok(())
    }

    fn stop(&mut self) {
        self.player.stop();
    }
}

pub(super) type AppPlaybackRuntime = PlaybackRuntime<
    MpvPlayerAdapter,
    PlayMetronomeAdapter,
    PracticeRecAdapter,
    RecordingSessionEngineAdapter,
    LickPreviewEngineAdapter,
    RecallAuditionEngineAdapter,
>;

pub(super) fn new_app_playback_runtime(
    player: MpvPlayer,
    metro: PlayMetronome,
    practice_engine: Option<PracticeRecEngine>,
    rec_controller: RecordingController,
    lick_preview: LickPreviewController,
    recall_audition: RecallAuditionPlayer,
) -> AppPlaybackRuntime {
    PlaybackRuntime::with_prefs(
        PlaybackEngines {
            player: MpvPlayerAdapter::new(player),
            metronome: PlayMetronomeAdapter::new(metro),
            practice: PracticeRecAdapter::new(practice_engine),
            recording: RecordingSessionEngineAdapter::new(rec_controller),
            lick_preview: LickPreviewEngineAdapter::new(lick_preview),
            recall_audition: RecallAuditionEngineAdapter::new(recall_audition),
        },
        false,
        false,
    )
}
