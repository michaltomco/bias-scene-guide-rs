//! Pure-domain headless dry DI Recording Session controller.
//!
//! Matches `PracticeRecEngine`'s command-channel + dedicated worker + immutable
//! `Arc<RwLock<RecordingSnapshot>>` + callback architecture. Keeps all FLAC/WAV
//! decoding, silent-prefix padding, padded waveform peak binning (3600 bins),
//! `.f32` Take loading, live Count-In sound overlay rebuilds, and atomic
//! persistence + rollback off the GTK main thread.

use crate::audio_codec::{self, WaveformPeaks};
use crate::audio_io::{AudioCapture, AudioPlayback, PlatformAudioIo};
use crate::audio_settings::AudioMixSettings;
use crate::gp_parser::PlaybackSlot;
use crate::rec_audio::{self, MetronomeSound, PreparedSlotLayout, SR};
use crate::rec_engine::{
    LiveMixParams, LoopRecorderEngine, PreviewPlayer, RecEngineEvent, format_failed_saves_suffix,
    format_recording_stopped_status,
};
use crate::rec_store::{LoopTakesSummary, RecordingLoop, RecordingSeedInput, RecordingSession};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::{self, JoinHandle};

pub const RECORDING_WAVEFORM_BINS: usize = 3600;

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
            fallback_bpm: 120.0,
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

/// Injectable window decoder callback `(path, start_s, duration_s) -> interleaved stereo 48 kHz f32`.
pub type AudioWindowDecoder =
    Arc<dyn Fn(&Path, f64, f64) -> Result<Vec<f32>, String> + Send + Sync>;

#[cfg(test)]
fn default_audio_window_decoder() -> AudioWindowDecoder {
    Arc::new(|path, start_s, duration_s| {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "flac" => audio_codec::decode_flac_window_stereo_f32(path, start_s, duration_s),
            "wav" => audio_codec::decode_wav_window_stereo_f32(path, start_s, duration_s),
            _ => Err(format!(
                "Unsupported Audio Mix format '{}' without external decoder",
                path.display()
            )),
        }
    })
}

/// Inputs to open a Song's dry DI Recording Session.
#[derive(Clone, Debug)]
pub struct OpenSongRecordingRequest {
    pub seed: RecordingSeedInput,
    pub mix_paths: BTreeMap<String, PathBuf>,
    pub mix_mode: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PreparedCacheKey {
    loop_key: String,
    mix_mode: String,
    recording_start_bits: u64,
    bpm_bits: u64,
    count_in_beats: usize,
    sound_id: u8,
}

type PreparedBundle = (Arc<PreparedSlotLayout>, Arc<Vec<f32>>, Arc<WaveformPeaks>);

enum RecCommand {
    OpenSong {
        req: OpenSongRecordingRequest,
        reply: mpsc::Sender<Result<RecordingSnapshot, String>>,
    },
    CloseSession {
        reply: mpsc::Sender<()>,
    },
    SelectLoop {
        idx: usize,
        preserve_status: bool,
        reply: mpsc::Sender<Result<RecordingSnapshot, String>>,
    },
    SetMixMode {
        mix_mode: String,
    },
    SetCountInEnabled {
        enabled: bool,
    },
    SetRiffClickEnabled {
        enabled: bool,
    },
    SetMixBackingPreview {
        enabled: bool,
    },
    SetMetronomeSound {
        sound: MetronomeSound,
    },
    StartBackingPreview {
        reply: mpsc::Sender<Result<(), String>>,
    },
    StartTakePreview {
        take_id: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    StopPreview {
        reply: mpsc::Sender<()>,
    },
    StartCapture {
        override_port: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    StopCapture {
        reply: mpsc::Sender<()>,
    },
    UpdateWindow {
        start_s: f64,
        end_s: f64,
        max_song_dur_s: f64,
        reply: mpsc::Sender<Result<bool, String>>,
    },
    SetRecordingStart {
        recording_start_s: f64,
        reply: mpsc::Sender<Result<RecordingLoop, String>>,
    },
    SetBpm {
        bpm: f64,
        reply: mpsc::Sender<Result<RecordingLoop, String>>,
    },
    ResetDefaults {
        reply: mpsc::Sender<Result<RecordingLoop, String>>,
    },
    AddLoop {
        start_s: f64,
        song_dur_s: f64,
        tab_slots: Vec<PlaybackSlot>,
        reply: mpsc::Sender<Result<RecordingLoop, String>>,
    },
    GroupLoops {
        dragged_idx: usize,
        target_idx: usize,
        reply: mpsc::Sender<Result<bool, String>>,
    },
    UngroupLoop {
        idx: usize,
        max_scenes: i32,
        reply: mpsc::Sender<Result<bool, String>>,
    },
    SetMainTake {
        take_id: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    DeleteTake {
        take_id: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    // Internal async worker completions
    InternalDecodeDone {
        session_gen: u64,
        decode_gen: u64,
        loop_key: String,
        mix_mode: String,
        cache_key: PreparedCacheKey,
        raw: Arc<Vec<f32>>,
        bundle: PreparedBundle,
        preserve_status: bool,
    },
    InternalDecodeError {
        session_gen: u64,
        decode_gen: u64,
        error: String,
    },
    InternalOverlayRebuilt {
        session_gen: u64,
        decode_gen: u64,
        overlay_gen: u64,
        cache_key: Option<PreparedCacheKey>,
        layout: Arc<PreparedSlotLayout>,
    },
    InternalTakeLoaded {
        session_gen: u64,
        take_preview_gen: u64,
        take_id: String,
        result: Result<(Arc<Vec<f32>>, usize, f64), String>,
    },
    InternalEngineEvent {
        event: RecEngineEvent,
    },
    Shutdown,
}

struct ControllerWorker {
    cmd_tx: mpsc::Sender<RecCommand>,
    recorder: LoopRecorderEngine,
    preview: PreviewPlayer,
    live: LiveMixParams,
    audio_settings: Arc<AudioMixSettings>,
    window_decoder: AudioWindowDecoder,
    snapshot: Arc<RwLock<RecordingSnapshot>>,
    event_cb: Arc<Mutex<Option<RecControllerCallback>>>,
    #[cfg(test)]
    event_tx: mpsc::Sender<RecordingControllerEvent>,

    session: Option<RecordingSession>,
    mix_paths: BTreeMap<String, PathBuf>,
    selected_loop_idx: usize,
    active_mix_mode: String,
    layout: Option<Arc<PreparedSlotLayout>>,
    padded_peaks: Option<Arc<WaveformPeaks>>,
    raw_cache: BTreeMap<(String, String), Arc<Vec<f32>>>,
    prepared_cache: BTreeMap<PreparedCacheKey, PreparedBundle>,
    session_gen: u64,
    decode_gen: u64,
    overlay_gen: u64,
    take_preview_gen: u64,
    pending_take_id: Option<String>,
    is_decoding: bool,
    mix_backing_preview: bool,
    status_text: String,
    failed_saves: usize,
    last_save_error: Option<String>,
    last_di_peak_dbfs: f64,
    fallback_bpm: f64,
}

impl ControllerWorker {
    fn emit(&self, ev: RecordingControllerEvent) {
        #[cfg(test)]
        let _ = self.event_tx.send(ev.clone());
        if let Ok(guard) = self.event_cb.lock()
            && let Some(ref cb) = *guard
        {
            cb(ev);
        }
    }

    fn active_loop(&self) -> Option<RecordingLoop> {
        self.session
            .as_ref()
            .and_then(|s| s.loop_at(self.selected_loop_idx))
    }

    fn publish_snapshot(&self) {
        let loops = self.session.as_ref().map(|s| s.loops()).unwrap_or_default();
        let mut loop_take_flags = BTreeMap::new();
        if let Some(ref s) = self.session {
            for lp in &loops {
                let sum = s.loop_takes(&lp.key);
                loop_take_flags.insert(
                    lp.key.clone(),
                    (!sum.takes.is_empty(), sum.main_take.is_some()),
                );
            }
        }
        let selected_loop = self
            .session
            .as_ref()
            .and_then(|s| s.loop_at(self.selected_loop_idx));
        let takes_summary = selected_loop
            .as_ref()
            .and_then(|lp| self.session.as_ref().map(|s| s.loop_takes(&lp.key)));
        let snap = RecordingSnapshot {
            slug: self.session.as_ref().map(|s| s.slug().to_string()),
            loops,
            selected_loop_idx: self.selected_loop_idx,
            selected_loop,
            takes_summary,
            loop_take_flags,
            active_mix_mode: self.active_mix_mode.clone(),
            layout: self.layout.clone(),
            padded_peaks: self.padded_peaks.clone(),
            is_decoding: self.is_decoding,
            is_capturing: self.recorder.is_running(),
            playing_preview_id: self
                .preview
                .playing_id()
                .or_else(|| self.pending_take_id.clone()),
            count_in_enabled: self.live.count_in_enabled.load(Ordering::Relaxed),
            riff_click_enabled: self.live.riff_click_enabled.load(Ordering::Relaxed),
            status_text: self.status_text.clone(),
            fallback_bpm: self.fallback_bpm,
        };
        if let Ok(mut guard) = self.snapshot.write() {
            *guard = snap;
        }
        self.emit(RecordingControllerEvent::SnapshotChanged);
    }

    fn current_snapshot(&self) -> RecordingSnapshot {
        self.snapshot.read().map(|g| g.clone()).unwrap_or_default()
    }

    fn cache_key_for(&self, lp: &RecordingLoop, mix_mode: &str) -> PreparedCacheKey {
        PreparedCacheKey {
            loop_key: lp.key.clone(),
            mix_mode: mix_mode.to_string(),
            recording_start_bits: lp.recording_start_s.to_bits(),
            bpm_bits: lp.bpm.to_bits(),
            count_in_beats: lp.count_in_beats,
            sound_id: self.audio_settings.metronome_sound().as_u8(),
        }
    }

    fn request_prepare_active_loop(&mut self, preserve_status: bool) {
        let Some(lp) = self.active_loop() else {
            self.decode_gen = self.decode_gen.wrapping_add(1);
            self.is_decoding = false;
            self.layout = None;
            self.padded_peaks = None;
            self.publish_snapshot();
            return;
        };
        let mix_mode = self.active_mix_mode.clone();
        let cache_key = self.cache_key_for(&lp, &mix_mode);

        // Cache hit on exact prepared bundle: zero DSP/peak work needed.
        if let Some((layout, padded, peaks)) = self.prepared_cache.get(&cache_key).cloned() {
            self.decode_gen = self.decode_gen.wrapping_add(1);
            self.is_decoding = false;
            self.live.set_backing(padded);
            self.layout = Some(layout);
            self.padded_peaks = Some(peaks);
            if !preserve_status {
                self.status_text = "Ready".to_string();
            }
            self.publish_snapshot();
            self.emit(RecordingControllerEvent::LayoutReady);
            return;
        }

        // Otherwise bump generation and run decode/pad/peaks on a background worker.
        self.decode_gen = self.decode_gen.wrapping_add(1);
        let session_gen = self.session_gen;
        let decode_gen = self.decode_gen;
        let raw_cached = self
            .raw_cache
            .get(&(lp.key.clone(), mix_mode.clone()))
            .cloned();
        let mix_path = self
            .mix_paths
            .get(&mix_mode)
            .cloned()
            .or_else(|| self.mix_paths.get("full").cloned());
        let window_decoder = self.window_decoder.clone();
        let wav_path = lp.backing_wav.clone();
        let sound = self.audio_settings.metronome_sound();
        let loop_key = lp.key.clone();
        let rec_start_s = lp.recording_start_s;
        let bpm = lp.bpm;
        let count_in_beats = lp.count_in_beats;
        let song_start_s = lp.song_start_s;
        let duration_s = lp.duration_s;
        let tx = self.cmd_tx.clone();

        self.is_decoding = true;
        if !preserve_status {
            self.status_text = "Loading Audio Mix…".to_string();
        }
        self.publish_snapshot();

        thread::Builder::new()
            .name("maple-rec-decode".to_string())
            .spawn(move || {
                let raw_res: Result<Arc<Vec<f32>>, String> = if let Some(raw) = raw_cached {
                    Ok(raw)
                } else if let (Some(mp), Some(ss)) = (mix_path.as_ref(), song_start_s)
                    && mp.is_file()
                {
                    window_decoder(mp, ss, duration_s).map(Arc::new)
                } else if let Some(wp) = wav_path.as_ref()
                    && wp.is_file()
                {
                    audio_codec::decode_wav_stereo_f32(wp).map(Arc::new)
                } else if let Some(mp) = mix_path.as_ref()
                    && mp.is_file()
                {
                    window_decoder(mp, 0.0, duration_s).map(Arc::new)
                } else {
                    Err(format!(
                        "Audio Mix '{mix_mode}' not available for this Recording Loop"
                    ))
                };

                match raw_res {
                    Ok(raw) => {
                        let raw_frames = raw.len() / 2;
                        let layout = Arc::new(rec_audio::prepare_slot_timing(
                            raw_frames,
                            rec_start_s,
                            bpm,
                            count_in_beats,
                            sound,
                        ));
                        let padded = Arc::new(rec_audio::pad_backing_with_prefix(
                            &raw,
                            layout.prefix_frames,
                            layout.total_frames,
                        ));
                        let peaks = Arc::new(audio_codec::compute_waveform_peaks(
                            &padded,
                            RECORDING_WAVEFORM_BINS,
                        ));
                        let _ = tx.send(RecCommand::InternalDecodeDone {
                            session_gen,
                            decode_gen,
                            loop_key,
                            mix_mode,
                            cache_key,
                            raw,
                            bundle: (layout, padded, peaks),
                            preserve_status,
                        });
                    }
                    Err(error) => {
                        let _ = tx.send(RecCommand::InternalDecodeError {
                            session_gen,
                            decode_gen,
                            error,
                        });
                    }
                }
            })
            .ok();
    }

    fn record_error(&mut self, ctx: &str, err: &str) {
        let msg = format!("{ctx}: {err}");
        eprintln!("recording controller error: {msg}");
        self.status_text = msg;
        self.publish_snapshot();
        self.emit(RecordingControllerEvent::Error);
    }

    fn handle_engine_event(&mut self, ev: RecEngineEvent) {
        match ev {
            RecEngineEvent::RecordingStarted {
                slot_key: _,
                total_s,
                entry_s: _,
            } => {
                self.failed_saves = 0;
                self.last_save_error = None;
                self.status_text = "Recording…".to_string();
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::CaptureStarted { total_s });
            }
            RecEngineEvent::RecordingProgress {
                loop_num,
                pos_s,
                total_s,
                entry_s,
                peak_dbfs,
                rms_dbfs: _,
            } => {
                self.last_di_peak_dbfs = peak_dbfs;
                self.emit(RecordingControllerEvent::PlayheadProgress {
                    pos_s,
                    total_s,
                    entry_s,
                    is_capture: true,
                    loop_num: Some(loop_num),
                    peak_dbfs: Some(peak_dbfs),
                });
            }
            RecEngineEvent::TakeSaved {
                slot_key: _,
                take,
                count_in_session,
            } => {
                let mut msg = format!("Saved Take #{} ({count_in_session})", take.num);
                msg.push_str(&format_failed_saves_suffix(
                    self.failed_saves,
                    self.last_save_error.as_deref(),
                ));
                self.status_text = msg;
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::TakeSaved);
            }
            RecEngineEvent::TakeSaveFailed {
                slot_key: _,
                error,
                failed_in_session,
            } => {
                self.failed_saves = failed_in_session;
                self.last_save_error = Some(error.clone());
                self.status_text = format!("Take save failed ({failed_in_session}): {error}");
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::TakeSaveFailed);
            }
            RecEngineEvent::RecordingStopped {
                slot_key: _,
                saved,
                failed,
                error,
            } => {
                let mut stop_msg = format_recording_stopped_status(saved, failed, error.as_deref());
                if failed > 0
                    && let Some(ref save_err) = self.last_save_error
                    && !save_err.is_empty()
                {
                    stop_msg = stop_msg.trim_end_matches('.').to_string();
                    stop_msg.push_str(&format!(": {save_err}"));
                }
                self.status_text = stop_msg;
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::CaptureStopped);
            }
            RecEngineEvent::PreviewProgress {
                item_id: _,
                pos_s,
                total_s,
            } => {
                self.emit(RecordingControllerEvent::PlayheadProgress {
                    pos_s,
                    total_s,
                    entry_s: 0.0,
                    is_capture: false,
                    loop_num: None,
                    peak_dbfs: None,
                });
            }
            RecEngineEvent::PreviewDone { item_id: _ } => {
                if self.preview.playing_id().is_none() && !self.recorder.is_running() {
                    self.status_text = "Ready".to_string();
                }
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::PreviewStopped);
            }
        }
    }

    fn handle_command(&mut self, cmd: RecCommand) -> bool {
        match cmd {
            RecCommand::OpenSong { req, reply } => {
                self.preview.stop();
                self.session_gen = self.session_gen.wrapping_add(1);
                self.decode_gen = self.decode_gen.wrapping_add(1);
                self.overlay_gen = self.overlay_gen.wrapping_add(1);
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                self.pending_take_id = None;
                self.selected_loop_idx = 0;
                self.layout = None;
                self.padded_peaks = None;
                self.raw_cache.clear();
                self.prepared_cache.clear();
                self.mix_paths = req.mix_paths;
                self.active_mix_mode = req.mix_mode;
                self.failed_saves = 0;
                self.last_save_error = None;

                match RecordingSession::open(req.seed) {
                    Ok(session) => {
                        let has_loops = !session.loops().is_empty();
                        self.fallback_bpm = session.fallback_bpm().unwrap_or(120.0);
                        self.session = Some(session);
                        if !has_loops {
                            self.status_text = "Ready".to_string();
                            self.is_decoding = false;
                            self.publish_snapshot();
                        } else {
                            self.request_prepare_active_loop(false);
                        }
                        let _ = reply.send(Ok(self.current_snapshot()));
                    }
                    Err(e) => {
                        self.session = None;
                        self.fallback_bpm = 120.0;
                        self.is_decoding = false;
                        self.record_error("Failed to open Recording Session", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::CloseSession { reply } => {
                self.preview.stop();
                if self.recorder.is_running() {
                    self.recorder.stop();
                }
                self.session_gen = self.session_gen.wrapping_add(1);
                self.decode_gen = self.decode_gen.wrapping_add(1);
                self.overlay_gen = self.overlay_gen.wrapping_add(1);
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                self.pending_take_id = None;
                self.session = None;
                self.layout = None;
                self.padded_peaks = None;
                self.raw_cache.clear();
                self.prepared_cache.clear();
                self.is_decoding = false;
                self.status_text = "Ready".to_string();
                self.publish_snapshot();
                let _ = reply.send(());
            }
            RecCommand::SelectLoop {
                idx,
                preserve_status,
                reply,
            } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Err("Recording Loop is currently capturing".to_string()));
                    return true;
                }
                let exists = self.session.as_ref().and_then(|s| s.loop_at(idx)).is_some();
                if !exists {
                    let _ = reply.send(Err("Recording Loop not found".to_string()));
                    return true;
                }
                self.preview.stop();
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                self.pending_take_id = None;
                self.selected_loop_idx = idx;
                self.layout = None;
                self.padded_peaks = None;
                self.request_prepare_active_loop(preserve_status);
                let _ = reply.send(Ok(self.current_snapshot()));
            }
            RecCommand::SetMixMode { mix_mode } => {
                if self.active_mix_mode == mix_mode && self.layout.is_some() {
                    return true;
                }
                self.active_mix_mode = mix_mode;
                if self.session.is_some() {
                    self.request_prepare_active_loop(false);
                } else {
                    self.publish_snapshot();
                }
            }
            RecCommand::SetCountInEnabled { enabled } => {
                self.live.count_in_enabled.store(enabled, Ordering::Relaxed);
                self.publish_snapshot();
            }
            RecCommand::SetRiffClickEnabled { enabled } => {
                self.live
                    .riff_click_enabled
                    .store(enabled, Ordering::Relaxed);
                self.publish_snapshot();
            }
            RecCommand::SetMixBackingPreview { enabled } => {
                self.mix_backing_preview = enabled;
                self.publish_snapshot();
            }
            RecCommand::SetMetronomeSound { sound } => {
                self.audio_settings.set_metronome_sound(sound);
                self.overlay_gen = self.overlay_gen.wrapping_add(1);
                if let Some(layout) = self.layout.clone() {
                    let session_gen = self.session_gen;
                    let decode_gen = self.decode_gen;
                    let overlay_gen = self.overlay_gen;
                    let cache_key = self
                        .active_loop()
                        .map(|lp| self.cache_key_for(&lp, &self.active_mix_mode));
                    let tx = self.cmd_tx.clone();
                    thread::Builder::new()
                        .name("maple-rec-overlay".to_string())
                        .spawn(move || {
                            let rebuilt =
                                Arc::new(rec_audio::rebuild_slot_overlays(&layout, sound));
                            let _ = tx.send(RecCommand::InternalOverlayRebuilt {
                                session_gen,
                                decode_gen,
                                overlay_gen,
                                cache_key,
                                layout: rebuilt,
                            });
                        })
                        .ok();
                }
                self.publish_snapshot();
            }
            RecCommand::StartBackingPreview { reply } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Err("Recording capture is active".to_string()));
                    return true;
                }
                let Some(layout) = self.layout.clone() else {
                    let _ = reply.send(Err("Audio Mix is still loading".to_string()));
                    return true;
                };
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                self.pending_take_id = None;
                let tx = self.cmd_tx.clone();
                self.preview.play_backing_live(
                    "__backing__".to_string(),
                    layout,
                    self.live.clone(),
                    move |event| {
                        let _ = tx.send(RecCommand::InternalEngineEvent { event });
                    },
                );
                self.status_text = "Playing backing…".to_string();
                self.publish_snapshot();
                let _ = reply.send(Ok(()));
            }
            RecCommand::StartTakePreview { take_id, reply } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Err("Recording capture is active".to_string()));
                    return true;
                }
                let Some(lp) = self.active_loop() else {
                    let _ = reply.send(Err("No active Recording Loop".to_string()));
                    return true;
                };
                let Some(session) = self.session.as_ref() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let summary = session.loop_takes(&lp.key);
                let Some(take) = summary.takes.into_iter().find(|t| t.id == take_id) else {
                    let _ = reply.send(Err("Take not found".to_string()));
                    return true;
                };
                self.preview.stop();
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                let session_gen = self.session_gen;
                let take_preview_gen = self.take_preview_gen;
                self.pending_take_id = Some(take_id.clone());
                self.status_text = format!("Loading Take #{}…", take.num);
                self.publish_snapshot();

                let tx = self.cmd_tx.clone();
                let f32_path = PathBuf::from(&take.f32_path);
                let prefix_s = self.layout.as_ref().map(|l| l.prefix_s).unwrap_or(0.0);
                let backing_offset_frame =
                    ((take.backing_offset_s + prefix_s).max(0.0) * SR as f64).round() as usize;
                let total_s = self
                    .layout
                    .as_ref()
                    .map(|l| l.total_s)
                    .unwrap_or(take.duration.max(0.1));
                thread::Builder::new()
                    .name("maple-take-load".to_string())
                    .spawn(move || {
                        let res = rec_audio::load_mono_f32(&f32_path)
                            .map(|mono| (Arc::new(mono), backing_offset_frame, total_s));
                        let _ = tx.send(RecCommand::InternalTakeLoaded {
                            session_gen,
                            take_preview_gen,
                            take_id,
                            result: res,
                        });
                    })
                    .ok();
                let _ = reply.send(Ok(()));
            }
            RecCommand::StopPreview { reply } => {
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                self.pending_take_id = None;
                self.preview.stop();
                if !self.recorder.is_running() {
                    self.status_text = "Ready".to_string();
                }
                self.publish_snapshot();
                let _ = reply.send(());
            }
            RecCommand::StartCapture {
                override_port,
                reply,
            } => {
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let Some(lp) = self.active_loop() else {
                    let _ = reply.send(Err("No active Recording Loop".to_string()));
                    return true;
                };
                let Some(layout) = self.layout.clone() else {
                    let _ = reply.send(Err("Audio Mix is still loading".to_string()));
                    return true;
                };
                if let Err(e) = session.ensure_persisted() {
                    self.record_error("Failed to save Recording Session metadata", &e);
                    let _ = reply.send(Err(e));
                    return true;
                }
                self.preview.stop();
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                self.pending_take_id = None;
                let tx = self.cmd_tx.clone();
                self.recorder.start(
                    lp,
                    layout,
                    self.live.clone(),
                    session,
                    override_port,
                    move |event| {
                        let _ = tx.send(RecCommand::InternalEngineEvent { event });
                    },
                );
                self.publish_snapshot();
                let _ = reply.send(Ok(()));
            }
            RecCommand::StopCapture { reply } => {
                self.recorder.stop();
                self.publish_snapshot();
                let _ = reply.send(());
            }
            RecCommand::UpdateWindow {
                start_s,
                end_s,
                max_song_dur_s,
                reply,
            } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Ok(false));
                    return true;
                }
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let Some(lp) = session.loop_at(self.selected_loop_idx) else {
                    let _ = reply.send(Err("Recording Loop not found".to_string()));
                    return true;
                };
                let prev_start = lp.song_start_s;
                let prev_dur = lp.duration_s;
                match session.update_window(&lp.key, start_s, end_s, max_song_dur_s) {
                    Ok(true) => {
                        self.invalidate_loop_caches(&lp.key);
                        self.request_prepare_active_loop(false);
                        let _ = reply.send(Ok(true));
                    }
                    Ok(false) => {
                        let _ = reply.send(Ok(false));
                    }
                    Err(e) => {
                        let committed =
                            session
                                .loop_at(self.selected_loop_idx)
                                .is_some_and(|after| {
                                    after.song_start_s != prev_start || after.duration_s != prev_dur
                                });
                        if committed {
                            self.invalidate_loop_caches(&lp.key);
                            self.request_prepare_active_loop(true);
                        }
                        self.record_error("Failed to save Recording Loop window", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::SetRecordingStart {
                recording_start_s,
                reply,
            } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Err("Recording capture is active".to_string()));
                    return true;
                }
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let Some(lp) = session.loop_at(self.selected_loop_idx) else {
                    let _ = reply.send(Err("Recording Loop not found".to_string()));
                    return true;
                };
                let prev = lp.recording_start_s;
                match session.set_recording_start(&lp.key, recording_start_s) {
                    Ok(updated) => {
                        self.request_prepare_active_loop(false);
                        let _ = reply.send(Ok(updated));
                    }
                    Err(e) => {
                        let committed =
                            session
                                .loop_at(self.selected_loop_idx)
                                .is_some_and(|after| {
                                    (after.recording_start_s - prev).abs() > f64::EPSILON
                                });
                        if committed {
                            self.request_prepare_active_loop(true);
                        }
                        self.record_error("Failed to save Recording Start", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::SetBpm { bpm, reply } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Err("Recording capture is active".to_string()));
                    return true;
                }
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let Some(lp) = session.loop_at(self.selected_loop_idx) else {
                    let _ = reply.send(Err("Recording Loop not found".to_string()));
                    return true;
                };
                let prev = lp.bpm;
                match session.set_bpm(&lp.key, bpm) {
                    Ok(updated) => {
                        self.fallback_bpm = session.fallback_bpm().unwrap_or(self.fallback_bpm);
                        self.request_prepare_active_loop(false);
                        let _ = reply.send(Ok(updated));
                    }
                    Err(e) => {
                        let committed = session
                            .loop_at(self.selected_loop_idx)
                            .is_some_and(|after| (after.bpm - prev).abs() > f64::EPSILON);
                        if committed {
                            self.request_prepare_active_loop(true);
                        }
                        self.record_error("Failed to save Recording Loop BPM", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::ResetDefaults { reply } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Err("Recording capture is active".to_string()));
                    return true;
                }
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let Some(lp) = session.loop_at(self.selected_loop_idx) else {
                    let _ = reply.send(Err("Recording Loop not found".to_string()));
                    return true;
                };
                let prev_bpm = lp.bpm;
                let prev_start = lp.recording_start_s;
                match session.reset_defaults(&lp.key) {
                    Ok(updated) => {
                        self.fallback_bpm = session.fallback_bpm().unwrap_or(self.fallback_bpm);
                        self.request_prepare_active_loop(false);
                        let _ = reply.send(Ok(updated));
                    }
                    Err(e) => {
                        let committed =
                            session
                                .loop_at(self.selected_loop_idx)
                                .is_some_and(|after| {
                                    (after.bpm - prev_bpm).abs() > f64::EPSILON
                                        || (after.recording_start_s - prev_start).abs()
                                            > f64::EPSILON
                                });
                        if committed {
                            self.request_prepare_active_loop(true);
                        }
                        self.record_error("Failed to reset Recording Loop defaults", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::AddLoop {
                start_s,
                song_dur_s,
                tab_slots,
                reply,
            } => {
                if self.recorder.is_running() {
                    let _ = reply.send(Err("Recording capture is active".to_string()));
                    return true;
                }
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                match session.add_loop(start_s, song_dur_s, &tab_slots) {
                    Ok(added) => {
                        let new_idx = session
                            .loops()
                            .iter()
                            .position(|l| l.key == added.key)
                            .unwrap_or(self.selected_loop_idx);
                        self.selected_loop_idx = new_idx;
                        self.request_prepare_active_loop(false);
                        let _ = reply.send(Ok(added));
                    }
                    Err(e) => {
                        self.record_error("Failed to add Recording Loop", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::GroupLoops {
                dragged_idx,
                target_idx,
                reply,
            } => {
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                match session.group_loops(dragged_idx, target_idx) {
                    Ok(changed) => {
                        self.publish_snapshot();
                        let _ = reply.send(Ok(changed));
                    }
                    Err(e) => {
                        self.record_error("Failed to group Recording Loops", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::UngroupLoop {
                idx,
                max_scenes,
                reply,
            } => {
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                match session.ungroup_loop(idx, max_scenes) {
                    Ok(changed) => {
                        self.publish_snapshot();
                        let _ = reply.send(Ok(changed));
                    }
                    Err(e) => {
                        self.record_error("Failed to ungroup Recording Loop", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::SetMainTake { take_id, reply } => {
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let Some(lp) = self.active_loop() else {
                    let _ = reply.send(Err("Recording Loop not found".to_string()));
                    return true;
                };
                match session.set_main_take(&lp.key, &take_id) {
                    Ok(()) => {
                        self.publish_snapshot();
                        let _ = reply.send(Ok(()));
                    }
                    Err(e) => {
                        self.record_error("Failed to select Main Take", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::DeleteTake { take_id, reply } => {
                let Some(session) = self.session.clone() else {
                    let _ = reply.send(Err("No active Recording Session".to_string()));
                    return true;
                };
                let Some(lp) = self.active_loop() else {
                    let _ = reply.send(Err("Recording Loop not found".to_string()));
                    return true;
                };
                if self.preview.playing_id().as_deref() == Some(take_id.as_str())
                    || self.pending_take_id.as_deref() == Some(take_id.as_str())
                {
                    self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                    self.pending_take_id = None;
                    self.preview.stop();
                }
                match session.delete_take(&lp.key, &take_id) {
                    Ok(()) => {
                        self.publish_snapshot();
                        let _ = reply.send(Ok(()));
                    }
                    Err(e) => {
                        self.record_error("Failed to delete Take", &e);
                        let _ = reply.send(Err(e));
                    }
                }
            }
            RecCommand::InternalDecodeDone {
                session_gen,
                decode_gen,
                loop_key,
                mix_mode,
                cache_key,
                raw,
                bundle,
                preserve_status,
            } => {
                if session_gen != self.session_gen || decode_gen != self.decode_gen {
                    return true;
                }
                self.raw_cache.insert((loop_key, mix_mode), raw);
                self.prepared_cache.insert(cache_key, bundle.clone());
                self.is_decoding = false;
                self.live.set_backing(bundle.1);
                self.layout = Some(bundle.0);
                self.padded_peaks = Some(bundle.2);
                if !preserve_status {
                    self.status_text = "Ready".to_string();
                }
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::LayoutReady);
            }
            RecCommand::InternalDecodeError {
                session_gen,
                decode_gen,
                error,
            } => {
                if session_gen != self.session_gen || decode_gen != self.decode_gen {
                    return true;
                }
                self.is_decoding = false;
                self.layout = None;
                self.padded_peaks = None;
                self.record_error("Failed to load Audio Mix", &error);
            }
            RecCommand::InternalOverlayRebuilt {
                session_gen,
                decode_gen,
                overlay_gen,
                cache_key,
                layout,
            } => {
                if session_gen == self.session_gen
                    && decode_gen == self.decode_gen
                    && overlay_gen == self.overlay_gen
                {
                    if let (Some(ck), Some(peaks)) = (cache_key, self.padded_peaks.clone()) {
                        let padded = self.live.get_backing();
                        self.prepared_cache
                            .insert(ck, (layout.clone(), padded, peaks));
                    }
                    self.layout = Some(layout);
                    self.publish_snapshot();
                }
            }
            RecCommand::InternalTakeLoaded {
                session_gen,
                take_preview_gen,
                take_id,
                result,
            } => {
                if session_gen != self.session_gen || take_preview_gen != self.take_preview_gen {
                    return true;
                }
                self.pending_take_id = None;
                if self.recorder.is_running() {
                    self.publish_snapshot();
                    self.emit(RecordingControllerEvent::PreviewStopped);
                    return true;
                }
                match result {
                    Ok((mono, backing_offset_frame, total_s)) => {
                        let tx = self.cmd_tx.clone();
                        self.preview.play_take_live(
                            take_id,
                            mono,
                            backing_offset_frame,
                            self.mix_backing_preview,
                            self.live.clone(),
                            total_s,
                            move |event| {
                                let _ = tx.send(RecCommand::InternalEngineEvent { event });
                            },
                        );
                        self.status_text = "Playing Take…".to_string();
                        self.publish_snapshot();
                    }
                    Err(err) => {
                        self.record_error("Failed to load Take audio", &err);
                        self.emit(RecordingControllerEvent::PreviewStopped);
                    }
                }
            }
            RecCommand::InternalEngineEvent { event } => {
                self.handle_engine_event(event);
            }
            RecCommand::Shutdown => {
                self.preview.stop();
                self.recorder.stop();
                return false;
            }
        }
        true
    }

    fn invalidate_loop_caches(&mut self, loop_key: &str) {
        self.raw_cache.retain(|(k, _), _| k != loop_key);
        self.prepared_cache.retain(|k, _| k.loop_key != loop_key);
    }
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
    /// Production constructor using `PlatformAudioIo` and an injected window decoder.
    pub fn new(
        audio_settings: Arc<AudioMixSettings>,
        event_cb: Option<RecControllerCallback>,
        window_decoder: AudioWindowDecoder,
    ) -> Self {
        let io = Arc::new(PlatformAudioIo::new());
        Self::with_audio_io_and_decoder(io.clone(), io, audio_settings, event_cb, window_decoder)
    }

    /// Injectable constructor accepting `FakeAudioIo` and pure-Rust FLAC/WAV decoding for tests.
    #[cfg(test)]
    pub fn with_audio_io(
        capture: Arc<dyn AudioCapture>,
        playback: Arc<dyn AudioPlayback>,
        audio_settings: Arc<AudioMixSettings>,
        event_cb: Option<RecControllerCallback>,
    ) -> Self {
        Self::with_audio_io_and_decoder(
            capture,
            playback,
            audio_settings,
            event_cb,
            default_audio_window_decoder(),
        )
    }

    /// Injectable constructor accepting custom audio IO and an external window decoder seam.
    pub fn with_audio_io_and_decoder(
        capture: Arc<dyn AudioCapture>,
        playback: Arc<dyn AudioPlayback>,
        audio_settings: Arc<AudioMixSettings>,
        event_cb: Option<RecControllerCallback>,
        window_decoder: AudioWindowDecoder,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<RecCommand>();
        let snapshot = Arc::new(RwLock::new(RecordingSnapshot::default()));
        let event_cb_arc = Arc::new(Mutex::new(event_cb));
        #[cfg(test)]
        let (event_tx, event_rx) = mpsc::channel::<RecordingControllerEvent>();

        let mut worker = ControllerWorker {
            cmd_tx: cmd_tx.clone(),
            recorder: LoopRecorderEngine::with_audio_io(capture, playback.clone()),
            preview: PreviewPlayer::with_audio_io(playback),
            live: LiveMixParams::new(Arc::new(Vec::new()), audio_settings.clone()),
            audio_settings,
            window_decoder,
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
            overlay_gen: 0,
            take_preview_gen: 0,
            pending_take_id: None,
            is_decoding: false,
            mix_backing_preview: true,
            status_text: "Ready".to_string(),
            failed_saves: 0,
            last_save_error: None,
            last_di_peak_dbfs: -99.0,
            fallback_bpm: 120.0,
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
        tab_slots: Vec<PlaybackSlot>,
    ) -> Result<RecordingLoop, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(RecCommand::AddLoop {
                start_s,
                song_dur_s,
                tab_slots,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::FakeAudioIo;
    use crate::song_catalog::Marker;
    use flacenc::component::BitRepr;
    use std::fs;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn tmp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "maple-rec-ctrl-{}-{nanos}-{name}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn write_test_flac(path: &std::path::Path, secs: f64, freq_hz: f32) {
        let frames = (secs * SR as f64).round() as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / SR as f32;
            let v = ((2.0 * std::f32::consts::PI * freq_hz * t).sin() * 14_000.0) as i32;
            samples.push(v);
            samples.push(v);
        }
        let cfg = flacenc::config::Encoder::default();
        let verified = flacenc::error::Verify::into_verified(cfg).expect("verify config");
        let source = flacenc::source::MemSource::from_samples(&samples, 2, 16, SR as usize);
        let stream =
            flacenc::encode_with_fixed_block_size(&verified, source, 1024).expect("encode flac");
        let mut sink = flacenc::bitsink::ByteSink::new();
        stream.write(&mut sink).expect("serialize flac");
        fs::write(path, sink.as_slice()).expect("write flac");
    }

    fn wait_for<F: Fn() -> bool>(timeout_ms: u64, pred: F) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            if pred() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for condition after {timeout_ms}ms");
    }

    fn sample_seed(dir: &std::path::Path) -> RecordingSeedInput {
        RecordingSeedInput {
            slug: "test-song".to_string(),
            duration_s: 12.0,
            markers: vec![
                Marker {
                    time: 0.0,
                    scene: 1,
                    label: "Intro".to_string(),
                },
                Marker {
                    time: 4.0,
                    scene: 2,
                    label: "Verse".to_string(),
                },
            ],
            tab_slots: Vec::new(),
            loop_range: None,
            max_scenes: Some(4),
            explicit_dir: Some(dir.to_path_buf()),
        }
    }

    #[test]
    fn open_song_decodes_off_thread_delivers_padded_peaks_and_swaps_sound() {
        let dir = tmp_dir("open-decode");
        let full_flac = dir.join("full.flac");
        let nobass_flac = dir.join("no_bass.flac");
        write_test_flac(&full_flac, 12.0, 110.0);
        write_test_flac(&nobass_flac, 12.0, 220.0);

        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let settings = Arc::new(AudioMixSettings::default());
        let ctrl = RecordingController::with_audio_io(
            fake_io.clone(),
            fake_io.clone(),
            settings.clone(),
            None,
        );

        let mut mix_paths = BTreeMap::new();
        mix_paths.insert("full".to_string(), full_flac);
        mix_paths.insert("no_bass".to_string(), nobass_flac);

        let snap = ctrl
            .open_song(OpenSongRecordingRequest {
                seed: sample_seed(&dir),
                mix_paths,
                mix_mode: "full".to_string(),
            })
            .expect("open song");
        assert_eq!(snap.loops.len(), 2);

        wait_for(3_000, || ctrl.snapshot().padded_peaks.is_some());
        let ready = ctrl.snapshot();
        let peaks = ready.padded_peaks.expect("padded peaks");
        assert_eq!(peaks.peaks.len(), RECORDING_WAVEFORM_BINS);
        // Silent count-in prefix occupies the beginning of the padded buffer.
        assert!(
            peaks.peaks[0] < 1e-4,
            "expected silent prefix peak at bin 0"
        );
        assert!(
            peaks.peaks.iter().any(|&p| p > 0.5),
            "expected active audio peaks after prefix"
        );

        // Live Count-In sound swap updates AudioMixSettings immediately and rebuilds overlays.
        ctrl.set_metronome_sound(MetronomeSound::Cowbell);
        wait_for(2_000, || {
            ctrl.snapshot()
                .layout
                .is_some_and(|l| l.sound == MetronomeSound::Cowbell)
        });
        assert_eq!(settings.metronome_sound(), MetronomeSound::Cowbell);

        // Switching mix + loop rapidly discards stale decode results cleanly.
        ctrl.set_mix_mode("no_bass".to_string());
        ctrl.select_loop(1, false).expect("select loop 1");
        wait_for(3_000, || {
            let s = ctrl.snapshot();
            s.selected_loop_idx == 1 && !s.is_decoding && s.layout.is_some()
        });
        assert_eq!(ctrl.snapshot().active_mix_mode, "no_bass");
        let events = ctrl.drain_events();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RecordingControllerEvent::LayoutReady))
        );
        assert!(!ctrl.snapshot().is_decoding);

        // Backing preview streams frames into FakeAudioIo.
        ctrl.start_backing_preview().expect("start backing preview");
        wait_for(2_000, || !fake_io.playback_frames().is_empty());
        ctrl.stop_preview();

        ctrl.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_take_preview_and_atomic_persistence_rollback_lifecycle() {
        let dir = tmp_dir("errors");
        let full_flac = dir.join("full.flac");
        write_test_flac(&full_flac, 12.0, 110.0);
        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let settings = Arc::new(AudioMixSettings::default());
        let ctrl =
            RecordingController::with_audio_io(fake_io.clone(), fake_io.clone(), settings, None);

        let mut mix_paths = BTreeMap::new();
        mix_paths.insert("full".to_string(), full_flac);
        ctrl.open_song(OpenSongRecordingRequest {
            seed: sample_seed(&dir),
            mix_paths,
            mix_mode: "full".to_string(),
        })
        .expect("open song");
        wait_for(3_000, || ctrl.snapshot().layout.is_some());

        // Missing take returns explicit error.
        let err = ctrl
            .start_take_preview("missing".to_string())
            .expect_err("missing take should error");
        assert!(err.contains("Take"));
        assert!(
            !ctrl
                .snapshot()
                .status_text
                .to_ascii_lowercase()
                .contains("slot")
        );

        // Verify full capture lifecycle persists ADR 0003 files cleanly.
        let rec_dir = tmp_dir("capture");
        let rec_flac = rec_dir.join("full.flac");
        write_test_flac(&rec_flac, 2.0, 110.0);
        let cap_io = Arc::new(FakeAudioIo::ready_bias());
        let cap_ctrl = RecordingController::with_audio_io(
            cap_io.clone(),
            cap_io.clone(),
            Arc::new(AudioMixSettings::default()),
            None,
        );
        let mut cap_paths = BTreeMap::new();
        cap_paths.insert("full".to_string(), rec_flac);
        cap_ctrl
            .open_song(OpenSongRecordingRequest {
                seed: RecordingSeedInput {
                    slug: "cap-song".to_string(),
                    duration_s: 2.0,
                    markers: vec![Marker {
                        time: 0.0,
                        scene: 1,
                        label: "Main".to_string(),
                    }],
                    tab_slots: Vec::new(),
                    loop_range: None,
                    max_scenes: Some(4),
                    explicit_dir: Some(rec_dir.clone()),
                },
                mix_paths: cap_paths,
                mix_mode: "full".to_string(),
            })
            .expect("open capture song");
        wait_for(3_000, || cap_ctrl.snapshot().layout.is_some());
        let total_frames = cap_ctrl.snapshot().layout.unwrap().total_frames;
        // Push one full loop + extra chunk so LoopRecorderEngine saves take_001.
        cap_io.push_frames(vec![0.25f32; total_frames + 2048]);
        cap_io.push_eof();
        cap_ctrl
            .start_capture(String::new())
            .expect("start capture");
        wait_for(5_000, || {
            cap_ctrl
                .snapshot()
                .takes_summary
                .is_some_and(|s| !s.takes.is_empty())
        });
        cap_ctrl.stop_capture();
        wait_for(3_000, || !cap_ctrl.snapshot().is_capturing);

        let loop_dir = rec_dir.join("takes").join("scene_01");
        assert!(loop_dir.join("take_001.f32").is_file());
        assert!(loop_dir.join("take_001.wav").is_file());
        assert!(loop_dir.join("main.f32").is_file());
        assert!(loop_dir.join("main.wav").is_file());
        assert!(rec_dir.join("takes").join("manifest.json").is_file());

        // Off-thread Take .f32 preview streams into FakeAudioIo.
        let before_frames = cap_io.playback_frames().len();
        cap_ctrl
            .start_take_preview("take_001".to_string())
            .expect("start take preview");
        wait_for(3_000, || cap_io.playback_frames().len() > before_frames);
        cap_ctrl.stop_preview();

        // Persistence rollback: replace metronome.json with a directory so atomic write fails.
        let met_dir = rec_dir.join("metronome.json");
        let _ = fs::remove_file(&met_dir);
        fs::create_dir_all(&met_dir).expect("create blocking dir");
        let prev_start = cap_ctrl.snapshot().selected_loop.unwrap().recording_start_s;
        let save_err = cap_ctrl
            .set_recording_start(0.75)
            .expect_err("expected persistence error");
        assert!(!save_err.is_empty());
        assert!(
            (cap_ctrl.snapshot().selected_loop.unwrap().recording_start_s - prev_start).abs()
                < f64::EPSILON
        );
        assert!(
            cap_ctrl
                .snapshot()
                .status_text
                .contains("Failed to save Recording Start")
        );
        assert!(
            !cap_ctrl
                .snapshot()
                .status_text
                .to_ascii_lowercase()
                .contains("slot")
        );

        let prev_loop = cap_ctrl.snapshot().selected_loop.unwrap();
        let prev_start_s = prev_loop.song_start_s.unwrap_or(0.0);
        let prev_end = prev_start_s + prev_loop.duration_s;
        let win_err = cap_ctrl
            .update_window(prev_start_s, (prev_end - 0.5).max(0.5), 2.0)
            .expect_err("expected window persistence error");
        assert!(!win_err.is_empty());
        let after_loop = cap_ctrl.snapshot().selected_loop.unwrap();
        assert_eq!(after_loop.song_start_s, prev_loop.song_start_s);
        assert!((after_loop.duration_s - prev_loop.duration_s).abs() < f64::EPSILON);
        assert!(
            cap_ctrl
                .snapshot()
                .status_text
                .contains("Failed to save Recording Loop window")
        );

        // Two-loop session rollback for group_loops.
        let grp_dir = dir.join("metronome.json");
        let _ = fs::remove_file(&grp_dir);
        fs::create_dir_all(&grp_dir).expect("create blocking dir for group");
        let prev_scene_1 = ctrl.snapshot().loops[1].target_scene;
        let grp_err = ctrl
            .group_loops(1, 0)
            .expect_err("expected group persistence error");
        assert!(!grp_err.is_empty());
        assert_eq!(ctrl.snapshot().loops[1].target_scene, prev_scene_1);
        assert!(
            ctrl.snapshot()
                .status_text
                .contains("Failed to group Recording Loops")
        );
        assert!(
            !ctrl
                .snapshot()
                .status_text
                .to_ascii_lowercase()
                .contains("slot")
        );

        cap_ctrl.shutdown();
        let _ = fs::remove_dir_all(&rec_dir);

        ctrl.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn injected_non_flac_window_decoder_is_invoked_and_errors_surface() {
        let dir = tmp_dir("injected-decoder");
        let full_m4a = dir.join("full.m4a");
        fs::write(&full_m4a, b"fake-m4a").expect("write fake m4a");

        let seen: Arc<Mutex<Vec<(PathBuf, f64, f64)>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_cb = seen.clone();
        let decoder: AudioWindowDecoder = Arc::new(move |path, start_s, duration_s| {
            seen_cb
                .lock()
                .unwrap()
                .push((path.to_path_buf(), start_s, duration_s));
            let frames = (duration_s.max(0.5) * SR as f64).round() as usize;
            let mut pcm = Vec::with_capacity(frames * 2);
            for i in 0..frames {
                let v = ((i as f32) * 0.02).sin() * 0.5;
                pcm.push(v);
                pcm.push(-v);
            }
            Ok(pcm)
        });

        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let ctrl = RecordingController::with_audio_io_and_decoder(
            fake_io.clone(),
            fake_io.clone(),
            Arc::new(AudioMixSettings::default()),
            None,
            decoder,
        );

        let mut mix_paths = BTreeMap::new();
        mix_paths.insert("full".to_string(), full_m4a.clone());
        ctrl.open_song(OpenSongRecordingRequest {
            seed: sample_seed(&dir),
            mix_paths: mix_paths.clone(),
            mix_mode: "full".to_string(),
        })
        .expect("open non-flac song");
        wait_for(3_000, || ctrl.snapshot().padded_peaks.is_some());

        let selected = ctrl
            .snapshot()
            .selected_loop
            .expect("selected loop after open");
        let calls = seen.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, full_m4a);
        assert!((calls[0].1 - selected.song_start_s.unwrap_or(0.0)).abs() < 1e-6);
        assert!((calls[0].2 - selected.duration_s).abs() < 1e-6);
        assert!(
            ctrl.drain_events()
                .iter()
                .any(|e| matches!(e, RecordingControllerEvent::LayoutReady))
        );
        let peaks = ctrl.snapshot().padded_peaks.expect("padded peaks");
        assert!(peaks.peaks.iter().any(|&p| p > 0.25));
        ctrl.shutdown();

        let err_decoder: AudioWindowDecoder =
            Arc::new(|_path, _start_s, _dur_s| Err("simulated decode boom".to_string()));
        let err_ctrl = RecordingController::with_audio_io_and_decoder(
            fake_io.clone(),
            fake_io,
            Arc::new(AudioMixSettings::default()),
            None,
            err_decoder,
        );
        err_ctrl
            .open_song(OpenSongRecordingRequest {
                seed: sample_seed(&dir),
                mix_paths,
                mix_mode: "full".to_string(),
            })
            .expect("open song with failing decoder");
        wait_for(3_000, || {
            err_ctrl
                .snapshot()
                .status_text
                .contains("simulated decode boom")
        });
        assert!(
            err_ctrl
                .drain_events()
                .iter()
                .any(|e| matches!(e, RecordingControllerEvent::Error))
        );
        err_ctrl.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
