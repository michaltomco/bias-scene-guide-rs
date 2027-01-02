use super::*;

pub type PracticeEventCallback = Arc<dyn Fn(PracticeEvent) + Send + Sync>;

enum WorkerCommand {
    StartCapture {
        config: Box<CaptureConfig>,
        reply: mpsc::Sender<Result<Vec<PracticeEvent>, String>>,
    },
    StopCapture {
        reply: mpsc::Sender<Vec<PracticeEvent>>,
    },
    StartReview {
        mix_mode: String,
        reply: mpsc::Sender<Result<Vec<PracticeEvent>, String>>,
    },
    SetReviewPaused {
        paused: bool,
        reply: mpsc::Sender<Vec<PracticeEvent>>,
    },
    SeekReview {
        frame: usize,
        reply: mpsc::Sender<Result<Vec<PracticeEvent>, String>>,
    },
    HotSwapMix {
        new_mix_mode: String,
        reply: mpsc::Sender<Result<(), String>>,
    },
    StopReview {
        reply: mpsc::Sender<Vec<PracticeEvent>>,
    },
    SelectPass {
        pass_id: u64,
        reply: mpsc::Sender<bool>,
    },
    ClearPasses {
        reply: mpsc::Sender<()>,
    },
    SetSoloMode {
        mode: SoloMode,
        reply: mpsc::Sender<()>,
    },
    SetMuteRec {
        muted: bool,
        reply: mpsc::Sender<()>,
    },
    SetAbBalance {
        value: u8,
        reply: mpsc::Sender<()>,
    },
    SetLatencyOffset {
        offset_ms: i32,
        beat_times_song_s: Vec<f64>,
        reply: mpsc::Sender<Result<(), String>>,
    },
    AutoAlignLatency {
        beat_times_song_s: Vec<f64>,
        reply: mpsc::Sender<Result<Option<i32>, String>>,
    },
    UpdateTracks {
        backing_tracks: BackingTracks,
        reply: mpsc::Sender<()>,
    },
    HasTrack {
        mix_mode: String,
        reply: mpsc::Sender<bool>,
    },
    SongSwitch {
        slug: String,
        reply: mpsc::Sender<Vec<PracticeEvent>>,
    },
    Shutdown {
        reply: mpsc::Sender<()>,
    },
}

struct PracticeWorker {
    wet_hub: WetAudioHub,
    playback: Arc<dyn AudioPlayback>,
    backing_tracks: BackingTracks,
    audio_settings: Arc<AudioMixSettings>,
    session: PracticeSession,
    wet_sub: Option<WetSubscription>,
    review_stream: Option<Box<dyn PlaybackStream>>,
    review_next_tick: Option<Instant>,
    cmd_rx: mpsc::Receiver<WorkerCommand>,
    event_tx: mpsc::Sender<PracticeEvent>,
    event_cb: Arc<Mutex<Option<PracticeEventCallback>>>,
    snapshot: Arc<RwLock<PracticeSnapshot>>,
    shutdown_requested: bool,
}

impl PracticeWorker {
    fn sync_master_from_settings(&mut self) {
        let vol = self.audio_settings.master_volume();
        let muted = self.audio_settings.is_master_muted();
        let m = self.session.mixer_mut();
        m.master_volume = vol;
        m.master_muted = muted;
    }

    fn publish_snapshot(&self) {
        let snap = PracticeSnapshot::from_session(&self.session);
        if let Ok(mut guard) = self.snapshot.write() {
            *guard = snap;
        }
    }

    fn emit(&self, ev: PracticeEvent) {
        let _ = self.event_tx.send(ev.clone());
        let cb = self.event_cb.lock().ok().and_then(|g| g.clone());
        if let Some(cb) = cb {
            cb(ev);
        }
    }

    fn emit_all(&self, events: &[PracticeEvent]) {
        if events.is_empty() {
            return;
        }
        let cb = self.event_cb.lock().ok().and_then(|g| g.clone());
        for ev in events {
            let _ = self.event_tx.send(ev.clone());
            if let Some(ref cb) = cb {
                cb(ev.clone());
            }
        }
    }

    fn stop_review_internal(&mut self) -> Vec<PracticeEvent> {
        self.review_next_tick = None;
        if let Some(mut s) = self.review_stream.take() {
            s.stop();
        }
        self.session.stop_review()
    }

    fn stop_capture_internal(&mut self) -> Vec<PracticeEvent> {
        self.wet_sub = None;
        self.session.stop_capture()
    }

    fn handle_command(&mut self, cmd: WorkerCommand) {
        match cmd {
            WorkerCommand::StartCapture { config, reply } => {
                let mut stop_evs = self.stop_capture_internal();
                stop_evs.extend(self.stop_review_internal());
                if !stop_evs.is_empty() {
                    self.emit_all(&stop_evs);
                }

                let res = match self.wet_hub.subscribe() {
                    Ok(sub) => {
                        let start_res = self.session.start_capture(
                            *config,
                            &self.backing_tracks,
                            self.playback.as_ref(),
                            &self.audio_settings,
                        );
                        if start_res.is_ok() {
                            self.wet_sub = Some(sub);
                        }
                        self.publish_snapshot();
                        if let Ok(ref evs) = start_res {
                            self.emit_all(evs);
                        }
                        start_res
                    }
                    Err(_) => {
                        let evs = self.session.process_wet_event(
                            WetEvent::StatusChanged(BiasPortStatus::Unavailable),
                            &self.audio_settings,
                        );
                        self.publish_snapshot();
                        self.emit_all(&evs);
                        Ok(evs)
                    }
                };
                let _ = reply.send(res);
            }
            WorkerCommand::StopCapture { reply } => {
                let evs = self.stop_capture_internal();
                self.publish_snapshot();
                self.emit_all(&evs);
                let _ = reply.send(evs);
            }
            WorkerCommand::StartReview { mix_mode, reply } => {
                let mut stop_evs = self.stop_capture_internal();
                stop_evs.extend(self.stop_review_internal());
                if !stop_evs.is_empty() {
                    self.emit_all(&stop_evs);
                }
                let res = (|| {
                    let stream = self
                        .playback
                        .open_playback(crate::audio_io::CHUNK_FRAMES, PlaybackProfile::Standard)?;
                    let evs = self.session.start_review(&mix_mode, &self.backing_tracks)?;
                    self.review_stream = Some(stream);
                    self.review_next_tick = None;
                    Ok(evs)
                })();
                self.publish_snapshot();
                if let Ok(ref evs) = res {
                    self.emit_all(evs);
                }
                let _ = reply.send(res);
            }
            WorkerCommand::SetReviewPaused { paused, reply } => {
                let evs = self.session.set_review_paused(paused);
                if !paused {
                    self.review_next_tick = None;
                }
                self.publish_snapshot();
                self.emit_all(&evs);
                let _ = reply.send(evs);
            }
            WorkerCommand::SeekReview { frame, reply } => {
                let res = self.session.seek_review(frame);
                self.review_next_tick = None;
                self.publish_snapshot();
                if let Ok(ref evs) = res {
                    self.emit_all(evs);
                }
                let _ = reply.send(res);
            }
            WorkerCommand::HotSwapMix {
                new_mix_mode,
                reply,
            } => {
                let res = self
                    .session
                    .hot_swap_mix(&new_mix_mode, &self.backing_tracks);
                self.publish_snapshot();
                let _ = reply.send(res);
            }
            WorkerCommand::StopReview { reply } => {
                let evs = self.stop_review_internal();
                self.publish_snapshot();
                self.emit_all(&evs);
                let _ = reply.send(evs);
            }
            WorkerCommand::SelectPass { pass_id, reply } => {
                let ok = self.session.store_mut().select_by_id(pass_id);
                self.publish_snapshot();
                let _ = reply.send(ok);
            }
            WorkerCommand::ClearPasses { reply } => {
                let _ = self.stop_review_internal();
                self.session.clear_passes();
                self.publish_snapshot();
                let _ = reply.send(());
            }
            WorkerCommand::SetSoloMode { mode, reply } => {
                self.session.mixer_mut().set_solo_mode(mode);
                self.publish_snapshot();
                let _ = reply.send(());
            }
            WorkerCommand::SetMuteRec { muted, reply } => {
                self.session.mixer_mut().set_mute_rec(muted);
                self.publish_snapshot();
                let _ = reply.send(());
            }
            WorkerCommand::SetAbBalance { value, reply } => {
                self.session.mixer_mut().set_ab_balance(value);
                self.publish_snapshot();
                let _ = reply.send(());
            }
            WorkerCommand::SetLatencyOffset {
                offset_ms,
                beat_times_song_s,
                reply,
            } => {
                let res = if let Some(pass) = self.session.store_mut().selected_mut() {
                    pass.set_latency_offset_ms(offset_ms, &beat_times_song_s)
                } else {
                    Ok(())
                };
                self.publish_snapshot();
                let _ = reply.send(res);
            }
            WorkerCommand::AutoAlignLatency {
                beat_times_song_s,
                reply,
            } => {
                let res = if let Some(pass) = self.session.store_mut().selected_mut() {
                    pass.auto_align_latency(&beat_times_song_s)
                } else {
                    Ok(None)
                };
                self.publish_snapshot();
                let _ = reply.send(res);
            }
            WorkerCommand::UpdateTracks {
                backing_tracks,
                reply,
            } => {
                self.backing_tracks = backing_tracks;
                let _ = reply.send(());
            }
            WorkerCommand::HasTrack { mix_mode, reply } => {
                let _ = reply.send(self.backing_tracks.has_track(&mix_mode));
            }
            WorkerCommand::SongSwitch { slug, reply } => {
                self.wet_sub = None;
                let mut evs = self.stop_review_internal();
                evs.extend(self.session.on_song_switch(&slug));
                self.publish_snapshot();
                self.emit_all(&evs);
                let _ = reply.send(evs);
            }
            WorkerCommand::Shutdown { reply } => {
                self.wet_sub = None;
                let _ = self
                    .session
                    .finalize_capture(CaptureStopReason::UserStopped, false);
                let _ = self.stop_review_internal();
                self.publish_snapshot();
                self.shutdown_requested = true;
                let _ = reply.send(());
            }
        }
    }

    fn run(mut self) {
        let chunk_dur =
            Duration::from_secs_f64(crate::audio_io::CHUNK_FRAMES as f64 / SAMPLE_RATE as f64);

        while !self.shutdown_requested {
            // Always drain pending commands promptly before pumping audio.
            while let Ok(cmd) = self.cmd_rx.try_recv() {
                self.handle_command(cmd);
                if self.shutdown_requested {
                    return;
                }
            }

            // 1. Active capture mode.
            if self.session.is_capturing() {
                let wet_res = match self.wet_sub.as_ref() {
                    Some(sub) => sub.recv_timeout(Duration::from_millis(5)),
                    None => continue,
                };
                match wet_res {
                    Ok(wet_ev) => {
                        let evs = self.session.process_wet_event(wet_ev, &self.audio_settings);
                        if !self.session.is_capturing() {
                            self.wet_sub = None;
                        }
                        self.publish_snapshot();
                        self.emit_all(&evs);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        self.wet_sub = None;
                        let evs = self.session.process_wet_event(
                            WetEvent::PortLost("wet capture stream closed".to_string()),
                            &self.audio_settings,
                        );
                        self.publish_snapshot();
                        self.emit_all(&evs);
                    }
                }
                continue;
            }

            // 2. Active unpaused A/B review mode.
            if self.review_stream.is_some()
                && matches!(
                    self.session.state(),
                    EngineState::Reviewing { paused: false, .. }
                )
            {
                if let Some(next_tick) = self.review_next_tick {
                    let now = Instant::now();
                    if next_tick > now {
                        match self.cmd_rx.recv_timeout(next_tick - now) {
                            Ok(cmd) => {
                                self.handle_command(cmd);
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                self.shutdown_requested = true;
                                break;
                            }
                        }
                    }
                }

                self.sync_master_from_settings();
                let chunk_start = Instant::now();
                let step_res = if let Some(mut stream) = self.review_stream.take() {
                    let res = self
                        .session
                        .step_review(stream.as_mut(), crate::audio_io::CHUNK_FRAMES);
                    self.review_stream = Some(stream);
                    res
                } else {
                    continue;
                };

                match step_res {
                    Ok(evs) => {
                        let ended = evs.iter().any(|e| matches!(e, PracticeEvent::ReviewEnded));
                        if ended {
                            self.review_next_tick = None;
                            if let Some(mut s) = self.review_stream.take() {
                                s.stop();
                            }
                        } else {
                            self.review_next_tick = Some(chunk_start + chunk_dur);
                        }
                        self.publish_snapshot();
                        self.emit_all(&evs);
                    }
                    Err(e) => {
                        self.review_next_tick = None;
                        if let Some(mut s) = self.review_stream.take() {
                            s.stop();
                        }
                        let stop_evs = self.session.stop_review();
                        self.publish_snapshot();
                        self.emit(PracticeEvent::Error(e));
                        self.emit_all(&stop_evs);
                    }
                }
                continue;
            }

            // 3. Idle / paused / BIAS unavailable: wait with 0% CPU until next command.
            match self.cmd_rx.recv() {
                Ok(cmd) => self.handle_command(cmd),
                Err(_) => break,
            }
        }

        self.wet_sub = None;
        let _ = self
            .session
            .finalize_capture(CaptureStopReason::UserStopped, false);
        let _ = self.stop_review_internal();
        self.publish_snapshot();
    }
}

pub struct PracticeRecEngine {
    #[cfg(test)]
    audio_settings: Arc<AudioMixSettings>,
    cmd_tx: mpsc::Sender<WorkerCommand>,
    #[cfg(test)]
    event_rx: mpsc::Receiver<PracticeEvent>,
    event_cb: Arc<Mutex<Option<PracticeEventCallback>>>,
    snapshot: Arc<RwLock<PracticeSnapshot>>,
    worker_join: Option<JoinHandle<()>>,
}

impl Drop for PracticeRecEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl PracticeRecEngine {
    pub fn new(
        wet_hub: WetAudioHub,
        playback: Arc<dyn AudioPlayback>,
        backing_tracks: BackingTracks,
        audio_settings: Arc<AudioMixSettings>,
    ) -> Self {
        Self::with_temp_dir(
            wet_hub,
            playback,
            backing_tracks,
            audio_settings,
            practice_temp_dir(),
        )
    }

    pub fn with_temp_dir(
        wet_hub: WetAudioHub,
        playback: Arc<dyn AudioPlayback>,
        backing_tracks: BackingTracks,
        audio_settings: Arc<AudioMixSettings>,
        temp_dir: PathBuf,
    ) -> Self {
        let mut session = PracticeSession::with_temp_dir(temp_dir);
        session.mixer_mut().master_volume = audio_settings.master_volume();
        session.mixer_mut().master_muted = audio_settings.is_master_muted();
        let initial_snapshot = Arc::new(RwLock::new(PracticeSnapshot::from_session(&session)));
        let (cmd_tx, cmd_rx) = mpsc::channel();
        #[cfg(test)]
        let (event_tx, event_rx) = mpsc::channel();
        #[cfg(not(test))]
        let (event_tx, _event_rx) = mpsc::channel();
        let event_cb: Arc<Mutex<Option<PracticeEventCallback>>> = Arc::new(Mutex::new(None));

        let worker = PracticeWorker {
            wet_hub,
            playback,
            backing_tracks,
            audio_settings: audio_settings.clone(),
            session,
            wet_sub: None,
            review_stream: None,
            review_next_tick: None,
            cmd_rx,
            event_tx,
            event_cb: event_cb.clone(),
            snapshot: initial_snapshot.clone(),
            shutdown_requested: false,
        };

        let join = thread::Builder::new()
            .name("maple-practice-worker".to_string())
            .spawn(move || worker.run())
            .expect("spawn practice worker thread");

        Self {
            #[cfg(test)]
            audio_settings,
            cmd_tx,
            #[cfg(test)]
            event_rx,
            event_cb,
            snapshot: initial_snapshot,
            worker_join: Some(join),
        }
    }

    #[cfg(test)]
    pub fn audio_settings(&self) -> &Arc<AudioMixSettings> {
        &self.audio_settings
    }

    #[cfg(test)]
    pub fn is_capture_worker_active(&self) -> bool {
        self.snapshot().is_capturing()
    }

    pub fn snapshot(&self) -> PracticeSnapshot {
        self.snapshot
            .read()
            .expect("practice snapshot rwlock poisoned")
            .clone()
    }

    pub fn set_event_callback(&self, cb: Option<PracticeEventCallback>) {
        if let Ok(mut guard) = self.event_cb.lock() {
            *guard = cb;
        }
    }

    #[cfg(test)]
    pub fn drain_events(&self) -> Vec<PracticeEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    #[allow(dead_code)] // Retained until #102 removes legacy helpers.
    pub fn speed_lock_active(&self) -> bool {
        self.snapshot().speed_lock_active
    }

    #[allow(dead_code)] // Retained for headless test assertions after #115 coordinator cutover.
    pub fn locked_speed(&self) -> Option<f64> {
        self.snapshot().locked_speed
    }

    pub fn start_capture(&self, config: CaptureConfig) -> Result<Vec<PracticeEvent>, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCommand::StartCapture {
                config: Box::new(config),
                reply,
            })
            .map_err(|_| "practice worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "practice worker dropped reply".to_string())?
    }

    pub fn stop_capture(&self) -> Vec<PracticeEvent> {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::StopCapture { reply })
            .is_err()
        {
            return Vec::new();
        }
        rx.recv().unwrap_or_default()
    }

    pub fn start_review(&self, mix_mode: &str) -> Result<Vec<PracticeEvent>, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCommand::StartReview {
                mix_mode: mix_mode.to_string(),
                reply,
            })
            .map_err(|_| "practice worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "practice worker dropped reply".to_string())?
    }

    pub fn set_review_paused(&self, paused: bool) -> Vec<PracticeEvent> {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::SetReviewPaused { paused, reply })
            .is_err()
        {
            return Vec::new();
        }
        rx.recv().unwrap_or_default()
    }

    pub fn seek_review(&self, frame: usize) -> Result<Vec<PracticeEvent>, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCommand::SeekReview { frame, reply })
            .map_err(|_| "practice worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "practice worker dropped reply".to_string())?
    }

    pub fn hot_swap_mix(&self, new_mix_mode: &str) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCommand::HotSwapMix {
                new_mix_mode: new_mix_mode.to_string(),
                reply,
            })
            .map_err(|_| "practice worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "practice worker dropped reply".to_string())?
    }

    pub fn stop_review(&self) -> Vec<PracticeEvent> {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::StopReview { reply })
            .is_err()
        {
            return Vec::new();
        }
        rx.recv().unwrap_or_default()
    }

    pub fn select_pass(&self, pass_id: u64) -> bool {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::SelectPass { pass_id, reply })
            .is_err()
        {
            return false;
        }
        rx.recv().unwrap_or(false)
    }

    pub fn clear_passes(&self) {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::ClearPasses { reply })
            .is_ok()
        {
            let _ = rx.recv();
        }
    }

    pub fn set_solo_mode(&self, mode: SoloMode) {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::SetSoloMode { mode, reply })
            .is_ok()
        {
            let _ = rx.recv();
        }
    }

    pub fn set_mute_rec(&self, muted: bool) {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::SetMuteRec { muted, reply })
            .is_ok()
        {
            let _ = rx.recv();
        }
    }

    pub fn set_ab_balance(&self, value: u8) {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::SetAbBalance { value, reply })
            .is_ok()
        {
            let _ = rx.recv();
        }
    }

    pub fn set_latency_offset_ms(
        &self,
        offset_ms: i32,
        beat_times_song_s: Vec<f64>,
    ) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCommand::SetLatencyOffset {
                offset_ms,
                beat_times_song_s,
                reply,
            })
            .map_err(|_| "practice worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "practice worker dropped reply".to_string())?
    }

    pub fn auto_align_latency(&self, beat_times_song_s: Vec<f64>) -> Result<Option<i32>, String> {
        let (reply, rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCommand::AutoAlignLatency {
                beat_times_song_s,
                reply,
            })
            .map_err(|_| "practice worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "practice worker dropped reply".to_string())?
    }

    pub fn has_backing_track(&self, mix_mode: &str) -> bool {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::HasTrack {
                mix_mode: mix_mode.to_string(),
                reply,
            })
            .is_err()
        {
            return false;
        }
        rx.recv().unwrap_or(false)
    }

    pub fn update_tracks(&self, backing_tracks: BackingTracks) {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::UpdateTracks {
                backing_tracks,
                reply,
            })
            .is_ok()
        {
            let _ = rx.recv();
        }
    }

    pub fn on_song_switch(&self, slug: &str) -> Vec<PracticeEvent> {
        let (reply, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCommand::SongSwitch {
                slug: slug.to_string(),
                reply,
            })
            .is_err()
        {
            return Vec::new();
        }
        rx.recv().unwrap_or_default()
    }

    pub fn shutdown(&mut self) {
        if let Some(join) = self.worker_join.take() {
            let (reply, rx) = mpsc::channel();
            if self.cmd_tx.send(WorkerCommand::Shutdown { reply }).is_ok() {
                let _ = rx.recv();
            }
            let _ = join.join();
        }
    }
}
