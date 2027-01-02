//! Pure-domain headless dry DI Recording Session controller.
//!
//! Sole external seam for **Recording Session** playback, capture, timing, and
//! persistence. Owns the background worker, immutable `Arc<RwLock<RecordingSnapshot>>`,
//! live PCM preview/capture threads, click synthesizer, silent-prefix padding,
//! padded waveform peak binning (3600 bins), `.f32` Take loading, and atomic
//! persistence + rollback off the GTK main thread.

use crate::audio_codec::{self, AudioCodec, AudioDecodeSpec, WaveformPeaks};
#[cfg(any(test, feature = "test-support"))]
use crate::audio_io::AudioCapture;
use crate::audio_io::{AudioPlayback, DryDiEvent, DryDiHub, PlaybackProfile};
use crate::audio_settings::AudioMixSettings;
use crate::click_audio::{
    ACCENT_BEAT_GAIN, ClickMixer, MetronomeSound, REGULAR_BEAT_GAIN, SOFT_CLAMP_LIMIT,
};
use crate::count_in::{BeatSource, CountInMode};
use crate::rec_store::{
    LoopTakesSummary, RecordingLoop, RecordingSeedInput, RecordingSession, TakeRecord,
};
use crate::tab_timing::{DEFAULT_TEMPO, TabTimingMap, normalize_tempo};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const RECORDING_WAVEFORM_BINS: usize = 3600;
const SR: u32 = audio_codec::SAMPLE_RATE;
const REC_CHUNK_FRAMES: usize = audio_codec::STREAM_CHUNK_FRAMES; // 16 ms at 48 kHz

/// Immutable UI-facing snapshot published by the controller worker.
#[derive(Clone, Debug)]
pub struct RecordingSnapshot {
    pub slug: Option<String>,
    pub loops: Vec<RecordingLoop>,
    pub selected_loop_idx: usize,
    pub selected_loop: Option<RecordingLoop>,
    pub takes_summary: Option<LoopTakesSummary>,
    /// Per-Recording-Loop `(has_any_take, has_main_take)` flags for pill rendering.
    pub loop_take_flags: BTreeMap<String, (bool, bool)>,
    #[cfg_attr(not(test), allow(dead_code))] // Exposed for headless test assertions.
    pub active_mix_mode: String,
    pub layout: Option<Arc<PreparedSlotLayout>>,
    /// Worker-computed waveform peaks over the FINAL padded backing buffer.
    /// GTK renders these directly without recomputing peaks.
    pub padded_peaks: Option<Arc<WaveformPeaks>>,
    #[cfg_attr(not(test), allow(dead_code))] // Exposed for headless test assertions.
    pub is_decoding: bool,
    pub is_capturing: bool,
    pub playing_preview_id: Option<String>,
    pub count_in_enabled: bool,
    pub riff_click_enabled: bool,
    pub status_text: String,
    pub fallback_bpm: f64,
}

impl Default for RecordingSnapshot {
    fn default() -> Self {
        Self {
            slug: None,
            loops: Vec::new(),
            selected_loop_idx: 0,
            selected_loop: None,
            takes_summary: None,
            loop_take_flags: BTreeMap::new(),
            active_mix_mode: "full".to_string(),
            layout: None,
            padded_peaks: None,
            is_decoding: false,
            is_capturing: false,
            playing_preview_id: None,
            count_in_enabled: true,
            riff_click_enabled: false,
            status_text: "Ready".to_string(),
            fallback_bpm: DEFAULT_TEMPO,
        }
    }
}

/// Asynchronous events emitted by `RecordingController` to the GTK drain or tests.
#[derive(Clone, Debug)]
pub enum RecordingControllerEvent {
    SnapshotChanged,
    CaptureStarted {
        total_s: f64,
    },
    PlayheadProgress {
        pos_s: f64,
        total_s: f64,
        entry_s: f64,
        is_capture: bool,
        loop_num: Option<usize>,
        peak_dbfs: Option<f64>,
    },
    TakeSaved,
    TakeSaveFailed,
    CaptureStopped,
    PreviewStopped,
    LayoutReady,
    Error,
}

pub type RecControllerCallback = Arc<dyn Fn(RecordingControllerEvent) + Send + Sync>;

/// Inputs to open a Song's dry DI Recording Session.
#[derive(Clone, Debug)]
pub struct OpenSongRecordingRequest {
    pub seed: RecordingSeedInput,
    pub mix_paths: BTreeMap<String, PathBuf>,
    pub mix_mode: String,
}

/// Deep headless controller for dry DI Recording Sessions.
pub struct RecordingController {
    cmd_tx: mpsc::Sender<RecCommand>,
    snapshot: Arc<RwLock<RecordingSnapshot>>,
    event_cb: Arc<Mutex<Option<RecControllerCallback>>>,
    #[cfg(test)]
    event_rx: Mutex<mpsc::Receiver<RecordingControllerEvent>>,
    worker_join: Mutex<Option<JoinHandle<()>>>,
}

impl RecordingController {
    /// Production constructor sharing a [`DryDiHub`] across Tuner, Recorder, and Instrument Detection.
    pub fn with_dry_hub(
        dry_hub: DryDiHub,
        playback: Arc<dyn AudioPlayback>,
        audio_settings: Arc<AudioMixSettings>,
        event_cb: Option<RecControllerCallback>,
        audio_codec: Arc<dyn AudioCodec>,
    ) -> Self {
        Self::build_with_hub(dry_hub, playback, audio_settings, event_cb, audio_codec)
    }

    /// Injectable constructor accepting `FakeAudioIo` and a default `FakeAudioCodec` for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_audio_io(
        capture: Arc<dyn AudioCapture>,
        playback: Arc<dyn AudioPlayback>,
        audio_settings: Arc<AudioMixSettings>,
        event_cb: Option<RecControllerCallback>,
    ) -> Self {
        Self::with_audio_io_and_codec(
            capture,
            playback,
            audio_settings,
            event_cb,
            Arc::new(audio_codec::FakeAudioCodec::new()),
        )
    }

    /// Injectable constructor accepting custom audio IO and an [`AudioCodec`] seam.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_audio_io_and_codec(
        capture: Arc<dyn AudioCapture>,
        playback: Arc<dyn AudioPlayback>,
        audio_settings: Arc<AudioMixSettings>,
        event_cb: Option<RecControllerCallback>,
        audio_codec: Arc<dyn AudioCodec>,
    ) -> Self {
        let dry_hub = DryDiHub::new(
            capture,
            REC_CHUNK_FRAMES,
            Arc::new(Mutex::new(String::new())),
        );
        Self::build_with_hub(dry_hub, playback, audio_settings, event_cb, audio_codec)
    }

    fn build_with_hub(
        dry_hub: DryDiHub,
        playback: Arc<dyn AudioPlayback>,
        audio_settings: Arc<AudioMixSettings>,
        event_cb: Option<RecControllerCallback>,
        audio_codec: Arc<dyn AudioCodec>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<RecCommand>();
        let snapshot = Arc::new(RwLock::new(RecordingSnapshot::default()));
        let event_cb_arc = Arc::new(Mutex::new(event_cb));
        #[cfg(test)]
        let (event_tx, event_rx) = mpsc::channel::<RecordingControllerEvent>();

        let mut worker = ControllerWorker {
            cmd_tx: cmd_tx.clone(),
            recorder: LoopRecorderEngine::with_dry_hub(dry_hub, playback.clone()),
            preview: PreviewPlayer::with_audio_io(playback),
            live: LiveMixParams::new(Arc::new(Vec::new()), audio_settings.clone()),
            audio_settings,
            audio_codec,
            snapshot: snapshot.clone(),
            event_cb: event_cb_arc.clone(),
            #[cfg(test)]
            event_tx,
            session: None,
            mix_paths: BTreeMap::new(),
            selected_loop_idx: 0,
            active_mix_mode: "full".to_string(),
            layout: None,
            padded_peaks: None,
            raw_cache: BTreeMap::new(),
            prepared_cache: BTreeMap::new(),
            session_gen: 0,
            decode_gen: 0,
            take_preview_gen: 0,
            pending_take_id: None,
            is_decoding: false,
            mix_backing_preview: true,
            status_text: "Ready".to_string(),
            failed_saves: 0,
            last_save_error: None,
            fallback_bpm: DEFAULT_TEMPO,
            tab_timing: TabTimingMap::default(),
            silent_count_in: false,
        };

        let join = thread::Builder::new()
            .name("maple-rec-ctrl".to_string())
            .spawn(move || {
                while let Ok(cmd) = cmd_rx.recv() {
                    if !worker.handle_command(cmd) {
                        break;
                    }
                }
            })
            .expect("spawn recording controller worker");

        Self {
            cmd_tx,
            snapshot,
            event_cb: event_cb_arc,
            #[cfg(test)]
            event_rx: Mutex::new(event_rx),
            worker_join: Mutex::new(Some(join)),
        }
    }

    pub fn set_event_callback(&self, cb: Option<RecControllerCallback>) {
        if let Ok(mut guard) = self.event_cb.lock() {
            *guard = cb;
        }
    }

    pub fn snapshot(&self) -> RecordingSnapshot {
        self.snapshot.read().map(|g| g.clone()).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn drain_events(&self) -> Vec<RecordingControllerEvent> {
        let mut out = Vec::new();
        if let Ok(rx) = self.event_rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }

    pub fn open_song(&self, req: OpenSongRecordingRequest) -> Result<RecordingSnapshot, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::OpenSong { req, reply })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn close_session(&self) {
        let (reply, rx) = mpsc::channel();
        if self.cmd_tx.send(RecCommand::CloseSession { reply }).is_ok() {
            let _ = rx.recv();
        }
    }

    pub fn select_loop(
        &self,
        idx: usize,
        preserve_status: bool,
    ) -> Result<RecordingSnapshot, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::SelectLoop {
                idx,
                preserve_status,
                reply,
            })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn set_mix_mode(&self, mix_mode: String) {
        let _ = self.cmd_tx.send(RecCommand::SetMixMode { mix_mode });
    }

    pub fn set_count_in_enabled(&self, enabled: bool) {
        let _ = self.cmd_tx.send(RecCommand::SetCountInEnabled { enabled });
    }

    pub fn set_silent_count_in(&self, enabled: bool) {
        let _ = self.cmd_tx.send(RecCommand::SetSilentCountIn { enabled });
    }

    pub fn set_riff_click_enabled(&self, enabled: bool) {
        let _ = self
            .cmd_tx
            .send(RecCommand::SetRiffClickEnabled { enabled });
    }

    pub fn set_mix_backing_preview(&self, enabled: bool) {
        let _ = self
            .cmd_tx
            .send(RecCommand::SetMixBackingPreview { enabled });
    }

    pub fn set_metronome_sound(&self, sound: MetronomeSound) {
        let _ = self.cmd_tx.send(RecCommand::SetMetronomeSound { sound });
    }

    pub fn start_backing_preview(&self) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::StartBackingPreview { reply })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn start_take_preview(&self, take_id: String) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::StartTakePreview { take_id, reply })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn stop_preview(&self) {
        let (reply, rx) = mpsc::channel();
        if self.cmd_tx.send(RecCommand::StopPreview { reply }).is_ok() {
            let _ = rx.recv();
        }
    }

    pub fn start_capture(&self, override_port: String) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::StartCapture {
                override_port,
                reply,
            })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn stop_capture(&self) {
        let (reply, rx) = mpsc::channel();
        if self.cmd_tx.send(RecCommand::StopCapture { reply }).is_ok() {
            let _ = rx.recv();
        }
    }

    pub fn update_window(
        &self,
        start_s: f64,
        end_s: f64,
        max_song_dur_s: f64,
    ) -> Result<bool, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::UpdateWindow {
                start_s,
                end_s,
                max_song_dur_s,
                reply,
            })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn set_recording_start(&self, recording_start_s: f64) -> Result<RecordingLoop, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::SetRecordingStart {
                recording_start_s,
                reply,
            })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn set_bpm(&self, bpm: f64) -> Result<RecordingLoop, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::SetBpm { bpm, reply })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn reset_defaults(&self) -> Result<RecordingLoop, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::ResetDefaults { reply })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn add_loop(
        &self,
        start_s: f64,
        song_dur_s: f64,
        tab_timing: TabTimingMap,
    ) -> Result<RecordingLoop, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::AddLoop {
                start_s,
                song_dur_s,
                tab_timing,
                reply,
            })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn group_loops(&self, dragged_idx: usize, target_idx: usize) -> Result<bool, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::GroupLoops {
                dragged_idx,
                target_idx,
                reply,
            })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn ungroup_loop(&self, idx: usize, max_scenes: i32) -> Result<bool, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::UngroupLoop {
                idx,
                max_scenes,
                reply,
            })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn set_main_take(&self, take_id: String) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::SetMainTake { take_id, reply })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn delete_take(&self, take_id: String) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::DeleteTake { take_id, reply })
            .map_err(|_| "Recording controller stopped".to_string())?;
        rx.recv()
            .map_err(|_| "Recording controller dropped reply".to_string())?
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(RecCommand::Shutdown);
        if let Ok(mut guard) = self.worker_join.lock()
            && let Some(join) = guard.take()
        {
            let _ = join.join();
        }
    }
}

impl Drop for RecordingController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

mod playback;
mod timing;
mod worker;

#[cfg(test)]
use playback::LiveClickPlayer;
use playback::{LoopRecorderEngine, PreviewPlayer};
use timing::LiveMixParams;
pub use timing::PreparedSlotLayout;
#[cfg(test)]
use timing::{
    SaveOutcomes, SlotTimingInput, backing_sample, enqueue_take, format_failed_saves_suffix,
    format_recording_stopped_status, load_mono_f32, merge_dropped_saves, pad_backing_with_prefix,
    prepare_slot_timing,
};
pub(crate) use timing::{detect_entry_and_bpm, save_mono_f32_and_wav};
use worker::{ControllerWorker, RecCommand};

#[cfg(test)]
mod tests;
