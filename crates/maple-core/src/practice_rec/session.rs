use super::*;

// ---------------------------------------------------------------------------
// Practice Session state machine (capture lifecycle, BIAS drop recovery, review)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineState {
    Idle,
    CountIn {
        silent: bool,
        remaining_frames: usize,
    },
    Capturing {
        scope_is_loop: bool,
        pass_index: usize,
        frames_captured: usize,
    },
    BiasUnavailable {
        message: String,
    },
    Reviewing {
        paused: bool,
        frame: usize,
        total_frames: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureStopReason {
    UserStopped,
    SongEnded,
    BiasDisconnected,
    SongSwitched,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PracticeEvent {
    StateChanged(EngineState),
    CountInTick {
        beat_index: usize,
        total_beats: usize,
        accent: bool,
        silent: bool,
    },
    CountInComplete,
    MetronomeTick {
        time_s: f64,
        accent: bool,
    },
    Playhead {
        song_pos_s: f64,
        pass_frame: usize,
    },
    SceneCue {
        song_pos_s: f64,
    },
    PassCompleted {
        pass_id: u64,
        label: String,
        frames: usize,
        storage: PassStorageKind,
    },
    CaptureStopped {
        reason: CaptureStopReason,
        saved_passes: usize,
    },
    BiasStatusBanner {
        message: Option<String>,
    },
    ReviewFrame {
        frame: usize,
        total_frames: usize,
        song_pos_s: f64,
    },
    ReviewEnded,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct CaptureConfig {
    pub song_slug: String,
    pub song_duration_s: f64,
    pub scope: PracticeScope,
    pub playhead_s: f64,
    #[allow(dead_code)]
    pub locked: LockedPlaybackSettings,
    pub mix_mode: String,
    pub latency_offset_ms: i32,
    pub beat_times_song_s: Vec<f64>,
    pub count_in: Option<CountInPlan>,
    pub metronome_enabled: bool,
}

pub(super) struct ActiveCapture {
    config: CaptureConfig,
    resolved_scope: PracticeScope,
    target_pass_frames: usize,
    loop_start_frame: usize,
    playback: Box<dyn PlaybackStream>,
    backing: CodecBackingStream,
    click_mixer: ClickMixer,
    scratch: Vec<f32>,
    count_in_remaining: usize,
    count_in_next_beat_idx: usize,
    in_progress_pcm: Vec<f32>,
    pass_frame: usize,
    completed_this_capture: usize,
    next_beat_idx: usize,
}

pub(super) struct ActiveReview {
    pass_id: u64,
    scope: PracticeScope,
    locked: LockedPlaybackSettings,
    mix_mode: String,
    backing: CodecBackingStream,
    cursor_frame: usize,
    total_frames: usize,
    paused: bool,
    scratch_mix: Vec<f32>,
    scratch_rec: Vec<f32>,
    scratch_out: Vec<f32>,
}

pub struct PracticeSession {
    store: PracticePassStore,
    state: EngineState,
    mixer: MixerParams,
    temp_dir: PathBuf,
    active_capture: Option<ActiveCapture>,
    active_review: Option<ActiveReview>,
}

impl Default for PracticeSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PracticeSession {
    pub fn new() -> Self {
        Self::with_temp_dir(practice_temp_dir())
    }

    pub fn with_temp_dir(temp_dir: PathBuf) -> Self {
        Self {
            store: PracticePassStore::new(),
            state: EngineState::Idle,
            mixer: MixerParams::default(),
            temp_dir,
            active_capture: None,
            active_review: None,
        }
    }

    pub fn state(&self) -> &EngineState {
        &self.state
    }

    pub fn store(&self) -> &PracticePassStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut PracticePassStore {
        &mut self.store
    }

    pub fn mixer(&self) -> &MixerParams {
        &self.mixer
    }

    pub fn mixer_mut(&mut self) -> &mut MixerParams {
        &mut self.mixer
    }

    /// Hook for Speed Ramp: returns `true` while Count-In or capture is active.
    #[allow(dead_code)] // Retained until #102 removes legacy helpers.
    pub fn speed_lock_active(&self) -> bool {
        self.active_capture.is_some()
    }

    /// Hook for Speed Ramp: returns the locked playback speed during capture.
    #[allow(dead_code)] // Retained for headless test assertions after #115 coordinator cutover.
    pub fn locked_speed(&self) -> Option<f64> {
        self.active_capture.as_ref().map(|c| c.config.locked.speed)
    }

    #[allow(dead_code)]
    pub fn locked_settings(&self) -> Option<LockedPlaybackSettings> {
        self.active_capture.as_ref().map(|c| c.config.locked)
    }

    #[allow(dead_code)]
    pub fn bias_banner(&self) -> Option<&str> {
        match &self.state {
            EngineState::BiasUnavailable { message } => Some(message.as_str()),
            _ => None,
        }
    }

    pub fn clear_passes(&mut self) {
        self.active_review = None;
        self.store.clear();
        if matches!(self.state, EngineState::Reviewing { .. }) {
            self.state = EngineState::Idle;
        }
    }

    pub fn on_song_switch(&mut self, slug: &str) -> Vec<PracticeEvent> {
        let mut events = Vec::new();
        if self.active_capture.is_some() {
            events.extend(self.finalize_capture(CaptureStopReason::SongSwitched, false));
        }
        if self.active_review.is_some() {
            self.active_review = None;
            events.push(PracticeEvent::ReviewEnded);
        }
        self.store.on_song_switch(slug);
        if !matches!(self.state, EngineState::BiasUnavailable { .. }) {
            self.state = EngineState::Idle;
            events.push(PracticeEvent::StateChanged(self.state.clone()));
        }
        events
    }

    pub fn is_capturing(&self) -> bool {
        self.active_capture.is_some()
    }

    pub fn start_capture(
        &mut self,
        mut config: CaptureConfig,
        tracks: &BackingTracks,
        playback: &dyn AudioPlayback,
        audio_settings: &AudioMixSettings,
    ) -> Result<Vec<PracticeEvent>, String> {
        let mut events = Vec::new();
        if self.active_capture.is_some() {
            events.extend(self.finalize_capture(CaptureStopReason::UserStopped, true));
        }
        if self.active_review.is_some() {
            events.extend(self.stop_review());
        }

        config.locked =
            LockedPlaybackSettings::clamped(config.locked.speed, config.locked.transpose);
        let locked = config.locked;

        let resolved_scope = match &config.scope {
            PracticeScope::Loop {
                start_s,
                end_s,
                label,
            } => PracticeScope::Loop {
                start_s: start_s.max(0.0),
                end_s: (*end_s).max(*start_s),
                label: label.clone(),
            },
            PracticeScope::FullSong { end_s, .. } => {
                let song_dur = if *end_s > 0.0 {
                    *end_s
                } else {
                    config.song_duration_s
                };
                let start_s = resolve_full_song_start_s(config.playhead_s, song_dur);
                PracticeScope::FullSong {
                    start_s,
                    end_s: song_dur.max(start_s),
                }
            }
        };

        let start_s = resolved_scope.start_s();
        let duration_s = resolved_scope.duration_s();
        let target_pass_frames = ((duration_s / locked.speed) * SAMPLE_RATE as f64)
            .round()
            .max(1.0) as usize;

        // Execute the pre-computed Count-In plan directly (mode, fallback, and timing are owned by CountInPlan).
        let active_plan = config.count_in.as_ref().filter(|p| p.total_frames > 0);
        let (
            count_in_frames,
            effective_silent,
            backing_start_s,
            backing_duration_s,
            loop_start_frame,
        ) = if let Some(plan) = active_plan {
            let silent = plan.mode == CountInMode::Silent;
            if silent {
                (plan.total_frames, true, start_s, duration_s, 0)
            } else {
                (
                    plan.total_frames,
                    false,
                    plan.pre_roll_start_s,
                    duration_s + plan.duration_song_s,
                    plan.total_frames,
                )
            }
        } else {
            (0, false, start_s, duration_s, 0)
        };

        let backing = tracks.open(
            &config.mix_mode,
            backing_start_s,
            backing_duration_s,
            locked,
        )?;
        let playback_stream =
            playback.open_playback(crate::audio_io::CHUNK_FRAMES, PlaybackProfile::Standard)?;

        self.store.on_song_switch(&config.song_slug);

        let next_beat_idx = config
            .beat_times_song_s
            .iter()
            .position(|&t| t >= start_s - 1e-6)
            .unwrap_or(config.beat_times_song_s.len());

        let initial_state = if count_in_frames > 0 {
            EngineState::CountIn {
                silent: effective_silent,
                remaining_frames: count_in_frames,
            }
        } else {
            EngineState::Capturing {
                scope_is_loop: resolved_scope.is_loop(),
                pass_index: 0,
                frames_captured: 0,
            }
        };

        let mut click_mixer = ClickMixer::new();
        let mut initial_tick = None;
        let count_in_next_beat_idx = if let Some(plan) = active_plan {
            if plan.beat_frames.first() == Some(&0) {
                let accent = plan.beats.first().is_some_and(|b| b.accent);
                let sound = audio_settings.metronome_sound();
                let gain = audio_settings.effective_click_gain();
                click_mixer.trigger(sound, accent, gain);
                initial_tick = Some(PracticeEvent::CountInTick {
                    beat_index: 0,
                    total_beats: plan.beats.len(),
                    accent,
                    silent: effective_silent,
                });
                1
            } else {
                0
            }
        } else {
            0
        };

        self.active_capture = Some(ActiveCapture {
            config,
            resolved_scope,
            target_pass_frames,
            loop_start_frame,
            playback: playback_stream,
            backing,
            click_mixer,
            scratch: Vec::new(),
            count_in_remaining: count_in_frames,
            count_in_next_beat_idx,
            in_progress_pcm: Vec::new(),
            pass_frame: 0,
            completed_this_capture: 0,
            next_beat_idx,
        });

        self.state = initial_state.clone();
        events.push(PracticeEvent::StateChanged(initial_state));
        if let Some(tick) = initial_tick {
            events.push(tick);
        } else if count_in_frames == 0 {
            events.push(PracticeEvent::SceneCue {
                song_pos_s: start_s,
            });
        }
        Ok(events)
    }

    pub fn stop_capture(&mut self) -> Vec<PracticeEvent> {
        if self.active_capture.is_none() {
            return Vec::new();
        }
        self.finalize_capture(CaptureStopReason::UserStopped, true)
    }

    /// Feed a `WetEvent` from `WetAudioHub` into the state machine.
    pub fn process_wet_event(
        &mut self,
        event: WetEvent,
        audio_settings: &AudioMixSettings,
    ) -> Vec<PracticeEvent> {
        match event {
            WetEvent::Frames(frames) => self.ingest_wet_frames(&frames, audio_settings),
            WetEvent::PortLost(_reason) => self.handle_bias_unavailable(),
            WetEvent::StatusChanged(
                BiasPortStatus::Unavailable | BiasPortStatus::SuppressedReamp,
            ) => self.handle_bias_unavailable(),
            WetEvent::StatusChanged(BiasPortStatus::Ready { .. }) => {
                if matches!(self.state, EngineState::BiasUnavailable { .. }) {
                    self.state = EngineState::Idle;
                    vec![
                        PracticeEvent::BiasStatusBanner { message: None },
                        PracticeEvent::StateChanged(EngineState::Idle),
                    ]
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn handle_bias_unavailable(&mut self) -> Vec<PracticeEvent> {
        let mut events = Vec::new();
        if self.active_capture.is_some() {
            // Preserve completed passes; salvage >= 1.0 s in-progress pass in Full Song or Pass 1.
            events.extend(self.finalize_capture(CaptureStopReason::BiasDisconnected, true));
        }
        let msg = BIAS_UNAVAILABLE_BANNER.to_string();
        if self.state
            != (EngineState::BiasUnavailable {
                message: msg.clone(),
            })
        {
            self.state = EngineState::BiasUnavailable {
                message: msg.clone(),
            };
            events.push(PracticeEvent::BiasStatusBanner { message: Some(msg) });
            events.push(PracticeEvent::StateChanged(self.state.clone()));
        }
        events
    }

    fn ingest_wet_frames(
        &mut self,
        interleaved_stereo: &[f32],
        audio_settings: &AudioMixSettings,
    ) -> Vec<PracticeEvent> {
        let Some(cap) = self.active_capture.as_mut() else {
            return Vec::new();
        };
        let total_in_frames = interleaved_stereo.len() / CHANNELS;
        if total_in_frames == 0 {
            return Vec::new();
        }
        let master_gain = audio_settings.effective_volume();
        let click_sound = audio_settings.metronome_sound();
        let click_gain = audio_settings.effective_click_gain();

        let mut events = Vec::new();
        let mut offset = 0usize;

        // 1. Sample-counted Count-In phase (never captured into pass PCM).
        if cap.count_in_remaining > 0
            && let Some(plan) = cap.config.count_in.clone()
        {
            let start_s = cap.resolved_scope.start_s();
            let is_loop = cap.resolved_scope.is_loop();
            let effective_silent = plan.mode == CountInMode::Silent;
            let ci_frames = cap.count_in_remaining.min(total_in_frames - offset);
            let elapsed_before = plan.total_frames.saturating_sub(cap.count_in_remaining);
            let sample_len = ci_frames * CHANNELS;
            cap.scratch.resize(sample_len, 0.0);
            if effective_silent {
                cap.scratch[..sample_len].fill(0.0);
            } else {
                match cap.backing.read_frames(&mut cap.scratch[..sample_len]) {
                    Ok(got) => {
                        if got < ci_frames {
                            cap.scratch[got * CHANNELS..sample_len].fill(0.0);
                        }
                    }
                    Err(e) => {
                        cap.scratch[..sample_len].fill(0.0);
                        events.push(PracticeEvent::Error(e));
                    }
                }
            }

            for local_f in 0..ci_frames {
                let elapsed = elapsed_before + local_f;
                while let Some(&bf) = plan.beat_frames.get(cap.count_in_next_beat_idx)
                    && elapsed >= bf
                {
                    let idx = cap.count_in_next_beat_idx;
                    let accent = plan.beats.get(idx).is_some_and(|b| b.accent);
                    cap.click_mixer.trigger(click_sound, accent, click_gain);
                    events.push(PracticeEvent::CountInTick {
                        beat_index: idx,
                        total_beats: plan.beats.len(),
                        accent,
                        silent: effective_silent,
                    });
                    cap.count_in_next_beat_idx += 1;
                }
                let c = cap.click_mixer.next_sample(1.0);
                let l = soft_clamp((cap.scratch[local_f * 2] + c) * master_gain);
                let r = soft_clamp((cap.scratch[local_f * 2 + 1] + c) * master_gain);
                cap.scratch[local_f * 2] = l;
                cap.scratch[local_f * 2 + 1] = r;
            }

            if let Err(e) = cap.playback.write_frames(&cap.scratch[..sample_len]) {
                events.push(PracticeEvent::Error(e));
            }

            cap.count_in_remaining -= ci_frames;
            offset += ci_frames;
            if cap.count_in_remaining == 0 {
                events.push(PracticeEvent::CountInComplete);
                events.push(PracticeEvent::SceneCue {
                    song_pos_s: start_s,
                });
                self.state = EngineState::Capturing {
                    scope_is_loop: is_loop,
                    pass_index: cap.completed_this_capture,
                    frames_captured: 0,
                };
                events.push(PracticeEvent::StateChanged(self.state.clone()));
            } else {
                self.state = EngineState::CountIn {
                    silent: effective_silent,
                    remaining_frames: cap.count_in_remaining,
                };
                events.push(PracticeEvent::StateChanged(self.state.clone()));
            }
        }

        // 2. Capture phase (backing + optional metronome clicks; clean wet PCM).
        while offset < total_in_frames {
            let mut commit_now = false;
            let mut song_ended = false;
            {
                let Some(cap) = self.active_capture.as_mut() else {
                    break;
                };
                let start_s = cap.resolved_scope.start_s();
                let end_s = cap.resolved_scope.end_s();
                let is_loop = cap.resolved_scope.is_loop();
                let locked = cap.config.locked;
                let rem_in_pass = cap.target_pass_frames.saturating_sub(cap.pass_frame);

                if rem_in_pass == 0 {
                    if is_loop {
                        if let Err(e) = cap.backing.seek_frame(cap.loop_start_frame) {
                            events.push(PracticeEvent::Error(e));
                            break;
                        }
                        cap.pass_frame = 0;
                        continue;
                    } else {
                        song_ended = true;
                    }
                } else {
                    let take = (total_in_frames - offset).min(rem_in_pass);
                    let sample_len = take * CHANNELS;
                    cap.scratch.resize(sample_len, 0.0);
                    match cap.backing.read_frames(&mut cap.scratch[..sample_len]) {
                        Ok(got) => {
                            if got < take {
                                cap.scratch[got * CHANNELS..sample_len].fill(0.0);
                            }
                        }
                        Err(e) => {
                            cap.scratch[..sample_len].fill(0.0);
                            events.push(PracticeEvent::Error(e));
                        }
                    }

                    for local_f in 0..take {
                        let abs_pass_f = cap.pass_frame + local_f;
                        while cap.next_beat_idx < cap.config.beat_times_song_s.len() {
                            let bt = cap.config.beat_times_song_s[cap.next_beat_idx];
                            if bt > end_s + 1e-6 {
                                break;
                            }
                            let beat_pass_f = (((bt - start_s).max(0.0) / locked.speed)
                                * SAMPLE_RATE as f64)
                                .round() as usize;
                            if beat_pass_f <= abs_pass_f {
                                let accent = cap.next_beat_idx == 0;
                                if cap.config.metronome_enabled {
                                    cap.click_mixer.trigger(click_sound, accent, click_gain);
                                }
                                events.push(PracticeEvent::MetronomeTick { time_s: bt, accent });
                                cap.next_beat_idx += 1;
                            } else {
                                break;
                            }
                        }
                        let c = cap.click_mixer.next_sample(1.0);
                        let l = soft_clamp((cap.scratch[local_f * 2] + c) * master_gain);
                        let r = soft_clamp((cap.scratch[local_f * 2 + 1] + c) * master_gain);
                        cap.scratch[local_f * 2] = l;
                        cap.scratch[local_f * 2 + 1] = r;
                    }

                    if let Err(e) = cap.playback.write_frames(&cap.scratch[..sample_len]) {
                        events.push(PracticeEvent::Error(e));
                    }

                    // Store UNTOUCHED wet audio (no click bleed).
                    let s0 = offset * CHANNELS;
                    let s1 = s0 + sample_len;
                    cap.in_progress_pcm
                        .extend_from_slice(&interleaved_stereo[s0..s1]);
                    offset += take;
                    cap.pass_frame += take;

                    let song_pos_s =
                        start_s + (cap.pass_frame as f64 / SAMPLE_RATE as f64) * locked.speed;
                    events.push(PracticeEvent::Playhead {
                        song_pos_s,
                        pass_frame: cap.pass_frame,
                    });

                    if cap.pass_frame >= cap.target_pass_frames {
                        commit_now = true;
                    } else {
                        self.state = EngineState::Capturing {
                            scope_is_loop: is_loop,
                            pass_index: cap.completed_this_capture,
                            frames_captured: cap.pass_frame,
                        };
                        events.push(PracticeEvent::StateChanged(self.state.clone()));
                    }
                }
            }

            if song_ended {
                events.extend(self.finalize_capture(CaptureStopReason::SongEnded, false));
                break;
            }

            if commit_now {
                let is_loop = self
                    .active_capture
                    .as_ref()
                    .is_some_and(|cap| cap.resolved_scope.is_loop());
                events.extend(self.commit_in_progress_pass(None));
                if is_loop {
                    if let Some(cap) = self.active_capture.as_mut() {
                        if let Err(e) = cap.backing.seek_frame(cap.loop_start_frame) {
                            events.push(PracticeEvent::Error(e));
                        }
                        let start_s = cap.resolved_scope.start_s();
                        cap.pass_frame = 0;
                        cap.next_beat_idx = cap
                            .config
                            .beat_times_song_s
                            .iter()
                            .position(|&t| t >= start_s - 1e-6)
                            .unwrap_or(cap.config.beat_times_song_s.len());
                        events.push(PracticeEvent::SceneCue {
                            song_pos_s: start_s,
                        });
                        self.state = EngineState::Capturing {
                            scope_is_loop: true,
                            pass_index: cap.completed_this_capture,
                            frames_captured: 0,
                        };
                        events.push(PracticeEvent::StateChanged(self.state.clone()));
                    }
                } else {
                    events.extend(self.finalize_capture(CaptureStopReason::SongEnded, false));
                    break;
                }
            }
        }

        events
    }

    fn commit_in_progress_pass(&mut self, override_end_s: Option<f64>) -> Vec<PracticeEvent> {
        let Some(cap) = self.active_capture.as_mut() else {
            return Vec::new();
        };
        let pcm = std::mem::take(&mut cap.in_progress_pcm);
        let frames = pcm.len() / CHANNELS;
        if frames == 0 {
            return Vec::new();
        }
        let scope = match &cap.resolved_scope {
            PracticeScope::Loop {
                start_s,
                end_s,
                label,
            } => PracticeScope::Loop {
                start_s: *start_s,
                end_s: override_end_s.unwrap_or(*end_s),
                label: label.clone(),
            },
            PracticeScope::FullSong { start_s, end_s } => PracticeScope::FullSong {
                start_s: *start_s,
                end_s: override_end_s.unwrap_or(*end_s),
            },
        };
        let locked = cap.config.locked;
        let lat = cap.config.latency_offset_ms;
        let beats = cap.config.beat_times_song_s.clone();
        cap.completed_this_capture += 1;

        let id = self.store.alloc_id();
        match PracticePass::build(
            id,
            format!("Pass {}", self.store.len() + 1),
            scope,
            locked,
            lat,
            &pcm,
            &beats,
            &self.temp_dir,
        ) {
            Ok(pass) => {
                let storage = pass.audio.storage_kind();
                let frames = pass.frames;
                self.store.push(pass);
                let label = self
                    .store
                    .passes()
                    .last()
                    .map(|p| p.label.clone())
                    .unwrap_or_default();
                vec![PracticeEvent::PassCompleted {
                    pass_id: id,
                    label,
                    frames,
                    storage,
                }]
            }
            Err(err) => vec![PracticeEvent::Error(err)],
        }
    }

    pub(super) fn finalize_capture(
        &mut self,
        reason: CaptureStopReason,
        allow_partial_salvage: bool,
    ) -> Vec<PracticeEvent> {
        let mut events = Vec::new();
        let should_salvage = if allow_partial_salvage {
            self.active_capture.as_ref().is_some_and(|cap| {
                let frames = cap.in_progress_pcm.len() / CHANNELS;
                if frames < MIN_SAVED_PASS_FRAMES {
                    return false;
                }
                if cap.resolved_scope.is_loop() {
                    // Discard trailing partial wrap once >= 1 full pass exists; keep >= 1.0 s in Pass 1.
                    cap.completed_this_capture == 0
                } else {
                    true
                }
            })
        } else {
            false
        };

        if should_salvage {
            let override_end_s = self.active_capture.as_ref().map(|cap| {
                let frames = cap.in_progress_pcm.len() / CHANNELS;
                cap.resolved_scope.start_s()
                    + (frames as f64 / SAMPLE_RATE as f64) * cap.config.locked.speed
            });
            events.extend(self.commit_in_progress_pass(override_end_s));
        }

        let saved_passes = if let Some(mut cap) = self.active_capture.take() {
            cap.playback.stop();
            drop(cap.backing);
            cap.completed_this_capture
        } else {
            0
        };

        if reason != CaptureStopReason::BiasDisconnected {
            self.state = EngineState::Idle;
            events.push(PracticeEvent::StateChanged(EngineState::Idle));
        }
        events.push(PracticeEvent::CaptureStopped {
            reason,
            saved_passes,
        });
        events
    }

    // -----------------------------------------------------------------------
    // Live A/B Review Mixer
    // -----------------------------------------------------------------------

    pub fn start_review(
        &mut self,
        mix_mode: &str,
        tracks: &BackingTracks,
    ) -> Result<Vec<PracticeEvent>, String> {
        if self.active_capture.is_some() {
            return Err("cannot start review while capturing".to_string());
        }
        let pass = self
            .store
            .selected()
            .ok_or_else(|| "no recorded pass selected".to_string())?;
        let backing = tracks.open(
            mix_mode,
            pass.scope.start_s(),
            pass.scope.duration_s(),
            pass.locked,
        )?;
        let total_frames = pass.frames;
        let state = EngineState::Reviewing {
            paused: false,
            frame: 0,
            total_frames,
        };
        self.active_review = Some(ActiveReview {
            pass_id: pass.id,
            scope: pass.scope.clone(),
            locked: pass.locked,
            mix_mode: mix_mode.to_string(),
            backing,
            cursor_frame: 0,
            total_frames,
            paused: false,
            scratch_mix: Vec::new(),
            scratch_rec: Vec::new(),
            scratch_out: Vec::new(),
        });
        self.state = state.clone();
        Ok(vec![PracticeEvent::StateChanged(state)])
    }

    pub fn stop_review(&mut self) -> Vec<PracticeEvent> {
        if self.active_review.take().is_none() {
            return Vec::new();
        }
        if !matches!(self.state, EngineState::BiasUnavailable { .. }) {
            self.state = EngineState::Idle;
        }
        vec![
            PracticeEvent::ReviewEnded,
            PracticeEvent::StateChanged(self.state.clone()),
        ]
    }

    pub fn set_review_paused(&mut self, paused: bool) -> Vec<PracticeEvent> {
        let Some(rev) = self.active_review.as_mut() else {
            return Vec::new();
        };
        rev.paused = paused;
        self.state = EngineState::Reviewing {
            paused,
            frame: rev.cursor_frame,
            total_frames: rev.total_frames,
        };
        vec![PracticeEvent::StateChanged(self.state.clone())]
    }

    pub fn seek_review(&mut self, frame: usize) -> Result<Vec<PracticeEvent>, String> {
        let Some(rev) = self.active_review.as_mut() else {
            return Err("review is not active".to_string());
        };
        let clamped = frame.min(rev.total_frames);
        rev.backing.seek_frame(clamped)?;
        rev.cursor_frame = clamped;
        self.state = EngineState::Reviewing {
            paused: rev.paused,
            frame: clamped,
            total_frames: rev.total_frames,
        };
        let song_pos_s =
            rev.scope.start_s() + (clamped as f64 / SAMPLE_RATE as f64) * rev.locked.speed;
        Ok(vec![
            PracticeEvent::ReviewFrame {
                frame: clamped,
                total_frames: rev.total_frames,
                song_pos_s,
            },
            PracticeEvent::StateChanged(self.state.clone()),
        ])
    }

    /// Seamlessly swap Audio Mix at the current review playhead frame using
    /// the active pass's locked `(speed, transpose)`.
    pub fn hot_swap_mix(
        &mut self,
        new_mix_mode: &str,
        tracks: &BackingTracks,
    ) -> Result<(), String> {
        let Some(rev) = self.active_review.as_mut() else {
            return Err("review is not active".to_string());
        };
        let new_backing = tracks.open_at_frame(
            new_mix_mode,
            rev.scope.start_s(),
            rev.scope.duration_s(),
            rev.locked,
            rev.cursor_frame,
        )?;
        rev.backing = new_backing;
        rev.mix_mode = new_mix_mode.to_string();
        Ok(())
    }

    /// Mix and write up to `chunk_frames` of review audio into `playback`.
    pub fn step_review(
        &mut self,
        playback: &mut dyn PlaybackStream,
        chunk_frames: usize,
    ) -> Result<Vec<PracticeEvent>, String> {
        let Some(rev) = self.active_review.as_mut() else {
            return Ok(Vec::new());
        };
        if rev.paused || chunk_frames == 0 {
            return Ok(Vec::new());
        }
        let pass = self
            .store
            .passes()
            .iter()
            .find(|p| p.id == rev.pass_id)
            .ok_or_else(|| "active review pass no longer exists".to_string())?;

        let rem = rev.total_frames.saturating_sub(rev.cursor_frame);
        if rem == 0 {
            if rev.scope.is_loop() && rev.total_frames > 0 {
                rev.cursor_frame = 0;
                rev.backing.seek_frame(0)?;
            } else {
                return Ok(self.stop_review());
            }
        }

        let want = chunk_frames.min(rev.total_frames - rev.cursor_frame);
        rev.scratch_mix.resize(want * CHANNELS, 0.0);
        let got_mix = rev
            .backing
            .read_frames(&mut rev.scratch_mix[..want * CHANNELS])?;
        if got_mix < want {
            for s in &mut rev.scratch_mix[got_mix * CHANNELS..want * CHANNELS] {
                *s = 0.0;
            }
        }
        let got_rec = pass
            .audio
            .read_frames_f32(rev.cursor_frame, want, &mut rev.scratch_rec)?;

        rev.scratch_out.clear();
        rev.scratch_out.reserve(want * CHANNELS);
        for f in 0..want {
            let ml = rev.scratch_mix[f * 2];
            let mr = rev.scratch_mix[f * 2 + 1];
            let (rl, rr) = if f < got_rec {
                (rev.scratch_rec[f * 2], rev.scratch_rec[f * 2 + 1])
            } else {
                (0.0, 0.0)
            };
            let (ol, or) = mix_frame_pair(ml, mr, rl, rr, &self.mixer);
            rev.scratch_out.push(ol);
            rev.scratch_out.push(or);
        }

        playback.write_frames(&rev.scratch_out)?;
        rev.cursor_frame += want;

        let mut events = Vec::new();
        let song_pos_s =
            rev.scope.start_s() + (rev.cursor_frame as f64 / SAMPLE_RATE as f64) * rev.locked.speed;
        events.push(PracticeEvent::ReviewFrame {
            frame: rev.cursor_frame,
            total_frames: rev.total_frames,
            song_pos_s,
        });

        if rev.cursor_frame >= rev.total_frames {
            if rev.scope.is_loop() {
                rev.cursor_frame = 0;
                rev.backing.seek_frame(0)?;
                self.state = EngineState::Reviewing {
                    paused: false,
                    frame: 0,
                    total_frames: rev.total_frames,
                };
            } else {
                events.extend(self.stop_review());
            }
        } else {
            self.state = EngineState::Reviewing {
                paused: false,
                frame: rev.cursor_frame,
                total_frames: rev.total_frames,
            };
        }

        Ok(events)
    }

    pub fn review_cursor_frame(&self) -> Option<usize> {
        self.active_review.as_ref().map(|r| r.cursor_frame)
    }

    #[allow(dead_code)]
    pub fn review_mix_mode(&self) -> Option<&str> {
        self.active_review.as_ref().map(|r| r.mix_mode.as_str())
    }
}

// ---------------------------------------------------------------------------
// High-level PracticeRecEngine wiring WetAudioHub + AudioPlayback + Backing
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Immutable snapshots & event callback for PracticeRecEngine callers
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct PassSummary {
    pub id: u64,
    pub label: String,
    pub scope: PracticeScope,
    #[allow(dead_code)]
    pub locked: LockedPlaybackSettings,
    #[allow(dead_code)]
    pub latency_offset_ms: i32,
    #[allow(dead_code)]
    pub duration_s: f64,
    pub frames: usize,
    #[allow(dead_code)]
    pub storage: PassStorageKind,
    pub peaks: WaveformPeaks,
    pub groove: GrooveAnalysis,
}

impl PassSummary {
    fn from_pass(p: &PracticePass) -> Self {
        Self {
            id: p.id,
            label: p.label.clone(),
            scope: p.scope.clone(),
            locked: p.locked,
            latency_offset_ms: p.latency_offset_ms,
            duration_s: p.duration_s,
            frames: p.frames,
            storage: p.audio.storage_kind(),
            peaks: p.peaks.clone(),
            groove: p.groove.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PracticeSnapshot {
    pub state: EngineState,
    pub mixer: MixerParams,
    pub passes: Vec<PassSummary>,
    pub selected_pass_id: Option<u64>,
    pub review_cursor_frame: Option<usize>,
    #[allow(dead_code)]
    pub review_mix_mode: Option<String>,
    #[allow(dead_code)] // Retained until #102 removes legacy helpers.
    pub speed_lock_active: bool,
    #[allow(dead_code)]
    // Retained for parity with PracticeSession tests after #115 coordinator cutover.
    pub locked_speed: Option<f64>,
    #[allow(dead_code)]
    pub bias_banner: Option<String>,
}

impl PracticeSnapshot {
    pub(super) fn from_session(session: &PracticeSession) -> Self {
        let passes = session
            .store()
            .passes()
            .iter()
            .map(PassSummary::from_pass)
            .collect();
        Self {
            state: session.state().clone(),
            mixer: *session.mixer(),
            passes,
            selected_pass_id: session.store().selected_id(),
            review_cursor_frame: session.review_cursor_frame(),
            review_mix_mode: session.review_mix_mode().map(ToOwned::to_owned),
            speed_lock_active: session.speed_lock_active(),
            locked_speed: session.locked_speed(),
            bias_banner: session.bias_banner().map(ToOwned::to_owned),
        }
    }

    pub fn selected_pass(&self) -> Option<&PassSummary> {
        let id = self.selected_pass_id?;
        self.passes.iter().find(|p| p.id == id)
    }

    pub fn has_passes(&self) -> bool {
        !self.passes.is_empty()
    }

    pub fn is_capturing(&self) -> bool {
        matches!(
            self.state,
            EngineState::CountIn { .. } | EngineState::Capturing { .. }
        )
    }

    pub fn is_reviewing(&self) -> bool {
        matches!(self.state, EngineState::Reviewing { .. })
    }

    pub fn is_review_paused(&self) -> bool {
        matches!(self.state, EngineState::Reviewing { paused: true, .. })
    }
}
