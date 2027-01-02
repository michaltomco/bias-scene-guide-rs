use super::playback::{LoopRecorderEngine, PreviewPlayer, TakePreviewRequest};
use super::timing::{
    LiveMixParams, SlotTimingInput, format_failed_saves_suffix, format_recording_stopped_status,
    load_mono_f32, pad_backing_with_prefix, prepare_slot_timing,
};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PreparedCacheKey {
    loop_key: String,
    mix_mode: String,
    recording_start_bits: u64,
    bpm_bits: u64,
    count_in_beats: usize,
    silent_count_in: bool,
}

type PreparedBundle = (Arc<PreparedSlotLayout>, Arc<Vec<f32>>, Arc<WaveformPeaks>);

pub(super) enum RecCommand {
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
    SetSilentCountIn {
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
        tab_timing: TabTimingMap,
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
    InternalTakeLoaded {
        session_gen: u64,
        take_preview_gen: u64,
        take_id: String,
        result: Result<(Arc<Vec<f32>>, usize, f64), String>,
    },
    InternalCaptureStarted {
        total_s: f64,
    },
    InternalCaptureProgress {
        loop_num: usize,
        pos_s: f64,
        total_s: f64,
        entry_s: f64,
        peak_dbfs: f64,
    },
    InternalTakeSaved {
        take_num: i32,
        count_in_session: usize,
    },
    InternalTakeSaveFailed {
        error: String,
        failed_in_session: usize,
    },
    InternalCaptureStopped {
        saved: usize,
        failed: usize,
        error: Option<String>,
    },
    InternalPreviewProgress {
        pos_s: f64,
        total_s: f64,
    },
    InternalPreviewDone,
    Shutdown,
}

pub(super) struct ControllerWorker {
    pub(super) cmd_tx: mpsc::Sender<RecCommand>,
    pub(super) recorder: LoopRecorderEngine,
    pub(super) preview: PreviewPlayer,
    pub(super) live: LiveMixParams,
    pub(super) audio_settings: Arc<AudioMixSettings>,
    pub(super) audio_codec: Arc<dyn AudioCodec>,
    pub(super) snapshot: Arc<RwLock<RecordingSnapshot>>,
    pub(super) event_cb: Arc<Mutex<Option<RecControllerCallback>>>,
    #[cfg(test)]
    pub(super) event_tx: mpsc::Sender<RecordingControllerEvent>,

    pub(super) session: Option<RecordingSession>,
    pub(super) mix_paths: BTreeMap<String, PathBuf>,
    pub(super) selected_loop_idx: usize,
    pub(super) active_mix_mode: String,
    pub(super) layout: Option<Arc<PreparedSlotLayout>>,
    pub(super) padded_peaks: Option<Arc<WaveformPeaks>>,
    pub(super) raw_cache: BTreeMap<(String, String), Arc<Vec<f32>>>,
    pub(super) prepared_cache: BTreeMap<PreparedCacheKey, PreparedBundle>,
    pub(super) session_gen: u64,
    pub(super) decode_gen: u64,
    pub(super) take_preview_gen: u64,
    pub(super) pending_take_id: Option<String>,
    pub(super) is_decoding: bool,
    pub(super) mix_backing_preview: bool,
    pub(super) status_text: String,
    pub(super) failed_saves: usize,
    pub(super) last_save_error: Option<String>,
    pub(super) fallback_bpm: f64,
    pub(super) tab_timing: TabTimingMap,
    pub(super) silent_count_in: bool,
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
            silent_count_in: self.silent_count_in,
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
        let audio_codec = self.audio_codec.clone();
        let wav_path = lp.backing_wav.clone();
        let sound = self.audio_settings.metronome_sound();
        let loop_key = lp.key.clone();
        let rec_start_s = lp.recording_start_s;
        let bpm = lp.bpm;
        let count_in_beats = lp.count_in_beats;
        let song_start_s = lp.song_start_s;
        let duration_s = lp.duration_s;
        let tab_timing = self.tab_timing.clone();
        let silent_count_in = self.silent_count_in;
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
                    audio_codec
                        .decode_window_stereo_f32(mp, ss, duration_s)
                        .map(Arc::new)
                } else if let Some(wp) = wav_path.as_ref()
                    && wp.is_file()
                {
                    audio_codec
                        .open_stream(&AudioDecodeSpec::new(wp))
                        .and_then(|mut stream| {
                            let mut pcm = Vec::new();
                            while let Some(chunk) =
                                stream.next_chunk(audio_codec::STREAM_CHUNK_FRAMES)?
                            {
                                pcm.extend_from_slice(&chunk);
                            }
                            Ok(Arc::new(pcm))
                        })
                } else if let Some(mp) = mix_path.as_ref()
                    && mp.is_file()
                {
                    audio_codec
                        .decode_window_stereo_f32(mp, 0.0, duration_s)
                        .map(Arc::new)
                } else {
                    Err(format!(
                        "Audio Mix '{mix_mode}' not available for this Recording Loop"
                    ))
                };

                match raw_res {
                    Ok(raw) => {
                        let raw_frames = raw.len() / 2;
                        let layout = Arc::new(prepare_slot_timing(SlotTimingInput {
                            raw_frames,
                            orig_entry_s: rec_start_s,
                            bpm,
                            count_in_beats,
                            sound,
                            song_start_s,
                            tab_timing: &tab_timing,
                            silent_count_in,
                        }));
                        let padded = Arc::new(pad_backing_with_prefix(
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

    pub(super) fn handle_command(&mut self, cmd: RecCommand) -> bool {
        match cmd {
            RecCommand::OpenSong { req, reply } => {
                self.preview.stop();
                self.session_gen = self.session_gen.wrapping_add(1);
                self.decode_gen = self.decode_gen.wrapping_add(1);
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
                self.tab_timing = req.seed.tab_timing.clone();

                match RecordingSession::open(req.seed) {
                    Ok(session) => {
                        let has_loops = !session.loops().is_empty();
                        self.fallback_bpm = session.fallback_bpm().unwrap_or(DEFAULT_TEMPO);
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
                        self.fallback_bpm = DEFAULT_TEMPO;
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
                self.take_preview_gen = self.take_preview_gen.wrapping_add(1);
                self.pending_take_id = None;
                self.session = None;
                self.layout = None;
                self.padded_peaks = None;
                self.raw_cache.clear();
                self.prepared_cache.clear();
                self.tab_timing = TabTimingMap::default();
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
            RecCommand::SetSilentCountIn { enabled } => {
                if self.silent_count_in != enabled {
                    self.silent_count_in = enabled;
                    if self.session.is_some() && self.active_loop().is_some() {
                        self.request_prepare_active_loop(true);
                    } else {
                        self.publish_snapshot();
                    }
                }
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
                // LiveClickPlayer reads audio_settings.metronome_sound() on every audio chunk,
                // so no overlay rebuild or backing cache invalidation is required.
                self.audio_settings.set_metronome_sound(sound);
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
                self.preview.play_backing_live(
                    "__backing__".to_string(),
                    layout,
                    self.live.clone(),
                    self.cmd_tx.clone(),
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
                        let res = load_mono_f32(&f32_path)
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
                self.recorder.start(
                    lp,
                    layout,
                    self.live.clone(),
                    session,
                    override_port,
                    self.cmd_tx.clone(),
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
                tab_timing,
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
                match session.add_loop(start_s, song_dur_s, &tab_timing) {
                    Ok(added) => {
                        if !tab_timing.slots().is_empty()
                            && !self.tab_timing.same_timing(&tab_timing)
                        {
                            self.tab_timing = tab_timing;
                            self.prepared_cache.clear();
                        }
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
                        self.preview.play_take_live(TakePreviewRequest {
                            item_id: take_id,
                            take_mono: mono,
                            backing_offset_frame,
                            mix_backing: self.mix_backing_preview,
                            live: self.live.clone(),
                            total_s,
                            tx: self.cmd_tx.clone(),
                        });
                        self.status_text = "Playing Take…".to_string();
                        self.publish_snapshot();
                    }
                    Err(err) => {
                        self.record_error("Failed to load Take audio", &err);
                        self.emit(RecordingControllerEvent::PreviewStopped);
                    }
                }
            }
            RecCommand::InternalCaptureStarted { total_s } => {
                self.failed_saves = 0;
                self.last_save_error = None;
                self.status_text = "Recording…".to_string();
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::CaptureStarted { total_s });
            }
            RecCommand::InternalCaptureProgress {
                loop_num,
                pos_s,
                total_s,
                entry_s,
                peak_dbfs,
            } => {
                self.emit(RecordingControllerEvent::PlayheadProgress {
                    pos_s,
                    total_s,
                    entry_s,
                    is_capture: true,
                    loop_num: Some(loop_num),
                    peak_dbfs: Some(peak_dbfs),
                });
            }
            RecCommand::InternalTakeSaved {
                take_num,
                count_in_session,
            } => {
                let mut msg = format!("Saved Take #{take_num} ({count_in_session})");
                msg.push_str(&format_failed_saves_suffix(
                    self.failed_saves,
                    self.last_save_error.as_deref(),
                ));
                self.status_text = msg;
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::TakeSaved);
            }
            RecCommand::InternalTakeSaveFailed {
                error,
                failed_in_session,
            } => {
                self.failed_saves = failed_in_session;
                self.last_save_error = Some(error.clone());
                self.status_text = format!("Take save failed ({failed_in_session}): {error}");
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::TakeSaveFailed);
            }
            RecCommand::InternalCaptureStopped {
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
            RecCommand::InternalPreviewProgress { pos_s, total_s } => {
                self.emit(RecordingControllerEvent::PlayheadProgress {
                    pos_s,
                    total_s,
                    entry_s: 0.0,
                    is_capture: false,
                    loop_num: None,
                    peak_dbfs: None,
                });
            }
            RecCommand::InternalPreviewDone => {
                if self.preview.playing_id().is_none() && !self.recorder.is_running() {
                    self.status_text = "Ready".to_string();
                }
                self.publish_snapshot();
                self.emit(RecordingControllerEvent::PreviewStopped);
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
