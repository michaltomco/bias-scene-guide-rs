use super::timing::{
    LiveMixParams, SaveOutcomes, backing_sample, enqueue_take, merge_dropped_saves, run_take_saver,
};
use super::*;

pub(super) struct LiveClickPlayer {
    countin_frames: Vec<(usize, bool)>,
    riff_frames: Vec<(usize, bool)>,
    ci_mixer: ClickMixer,
    rf_mixer: ClickMixer,
}

impl LiveClickPlayer {
    pub(super) fn new(layout: &PreparedSlotLayout) -> Self {
        let countin_frames = layout
            .countin_times
            .iter()
            .enumerate()
            .filter_map(|(k, &ts)| {
                let idx = (ts * SR as f64).round() as isize;
                (idx >= 0 && (idx as usize) < layout.total_frames).then_some((idx as usize, k == 0))
            })
            .collect();
        let riff_frames = layout
            .riff_beat_times
            .iter()
            .enumerate()
            .filter_map(|(k, &ts)| {
                let idx = (ts * SR as f64).round() as usize;
                (idx < layout.total_frames).then_some((idx, k % 4 == 0))
            })
            .collect();
        Self {
            countin_frames,
            riff_frames,
            ci_mixer: ClickMixer::new(),
            rf_mixer: ClickMixer::new(),
        }
    }

    pub(super) fn next_sample(
        &mut self,
        frame: usize,
        sound: MetronomeSound,
        use_ci: bool,
        use_rf: bool,
        click_gain: f32,
    ) -> f32 {
        if let Ok(idx) = self
            .countin_frames
            .binary_search_by_key(&frame, |&(f, _)| f)
        {
            let accent = self.countin_frames[idx].1;
            if use_ci {
                self.ci_mixer.trigger(sound, accent, 1.0);
            }
        }
        if let Ok(idx) = self.riff_frames.binary_search_by_key(&frame, |&(f, _)| f) {
            let accent = self.riff_frames[idx].1;
            if use_rf {
                let gain = if accent {
                    ACCENT_BEAT_GAIN
                } else {
                    REGULAR_BEAT_GAIN
                };
                self.rf_mixer.trigger(sound, accent, gain);
            }
        }
        let mut sum = 0.0f32;
        let ci_s = self.ci_mixer.next_sample(click_gain);
        if use_ci {
            sum += ci_s;
        }
        let rf_s = self.rf_mixer.next_sample(click_gain);
        if use_rf {
            sum += rf_s;
        }
        sum
    }
}

pub(super) struct TakePreviewRequest {
    pub(super) item_id: String,
    pub(super) take_mono: Arc<Vec<f32>>,
    pub(super) backing_offset_frame: usize,
    pub(super) mix_backing: bool,
    pub(super) live: LiveMixParams,
    pub(super) total_s: f64,
    pub(super) tx: mpsc::Sender<RecCommand>,
}

struct PreviewState {
    stop_evt: Option<Arc<AtomicBool>>,
    playing_id: Option<String>,
}

#[derive(Clone)]
pub(super) struct PreviewPlayer {
    state: Arc<Mutex<PreviewState>>,
    playback: Arc<dyn AudioPlayback>,
}

impl PreviewPlayer {
    pub(super) fn with_audio_io(playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            state: Arc::new(Mutex::new(PreviewState {
                stop_evt: None,
                playing_id: None,
            })),
            playback,
        }
    }

    pub(super) fn playing_id(&self) -> Option<String> {
        self.state.lock().unwrap().playing_id.clone()
    }

    pub(super) fn stop(&self) {
        let stop_opt = {
            let mut st = self.state.lock().unwrap();
            st.playing_id = None;
            st.stop_evt.take()
        };
        if let Some(flag) = stop_opt {
            flag.store(true, Ordering::Release);
        }
    }

    fn spawn_preview_loop<F>(
        &self,
        item_id: String,
        total_frames: usize,
        total_s: f64,
        progress_offset_frames: usize,
        tx: mpsc::Sender<RecCommand>,
        mut fill_chunk: F,
    ) where
        F: FnMut(usize, usize, &mut Vec<f32>) + Send + 'static,
    {
        self.stop();
        let stop_flag = Arc::new(AtomicBool::new(false));
        {
            let mut st = self.state.lock().unwrap();
            st.stop_evt = Some(stop_flag.clone());
            st.playing_id = Some(item_id.clone());
        }
        let state_ref = self.state.clone();
        let playback = self.playback.clone();
        thread::spawn(move || {
            let mut stream =
                match playback.open_playback(REC_CHUNK_FRAMES, PlaybackProfile::Standard) {
                    Ok(s) => s,
                    Err(err) => {
                        eprintln!("[rec-ctrl] failed to open preview playback stream: {err}");
                        clear_playing_id(&state_ref, &item_id);
                        let _ = tx.send(RecCommand::InternalPreviewDone);
                        return;
                    }
                };

            let mut pos = 0usize;
            let mut pcm_buf = Vec::with_capacity(REC_CHUNK_FRAMES * 2);
            let mut last_ui = Instant::now() - Duration::from_secs(1);

            while pos < total_frames && !stop_flag.load(Ordering::Acquire) {
                let end = (pos + REC_CHUNK_FRAMES).min(total_frames);
                pcm_buf.clear();
                fill_chunk(pos, end, &mut pcm_buf);

                if stream.write_frames(&pcm_buf).is_err() {
                    break;
                }

                if last_ui.elapsed() >= Duration::from_millis(45) {
                    last_ui = Instant::now();
                    let _ = tx.send(RecCommand::InternalPreviewProgress {
                        pos_s: (progress_offset_frames + pos) as f64 / SR as f64,
                        total_s,
                    });
                }
                pos = end;
            }
            stream.stop();
            clear_playing_id(&state_ref, &item_id);
            let _ = tx.send(RecCommand::InternalPreviewDone);
        });
    }

    pub(super) fn play_backing_live(
        &self,
        item_id: String,
        layout: Arc<PreparedSlotLayout>,
        live: LiveMixParams,
        tx: mpsc::Sender<RecCommand>,
    ) {
        let total_frames = layout.total_frames;
        let total_s = layout.total_s;
        let mut live_clicks = LiveClickPlayer::new(&layout);
        self.spawn_preview_loop(
            item_id,
            total_frames,
            total_s,
            0,
            tx,
            move |pos, end, pcm_buf| {
                let backing = live.get_backing();
                let vol = live.settings.effective_volume();
                let click_gain = live.settings.effective_click_gain();
                let use_ci = live.count_in_enabled.load(Ordering::Relaxed);
                let use_rf = live.riff_click_enabled.load(Ordering::Relaxed);
                let click_sound = live.settings.metronome_sound();

                for f in pos..end {
                    let (mut l, mut r) = backing_sample(&backing, f, vol, use_ci, &layout);
                    let c = live_clicks.next_sample(f, click_sound, use_ci, use_rf, click_gain);
                    l += c;
                    r += c;
                    pcm_buf.push(l.clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT));
                    pcm_buf.push(r.clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT));
                }
            },
        );
    }

    pub(super) fn play_take_live(&self, req: TakePreviewRequest) {
        let TakePreviewRequest {
            item_id,
            take_mono,
            backing_offset_frame,
            mix_backing,
            live,
            total_s,
            tx,
        } = req;
        let total_frames = take_mono.len();
        self.spawn_preview_loop(
            item_id,
            total_frames,
            total_s,
            backing_offset_frame,
            tx,
            move |pos, end, pcm_buf| {
                let backing = if mix_backing {
                    Some(live.get_backing())
                } else {
                    None
                };
                let vol = live.settings.effective_volume() * 0.55;

                for i in pos..end {
                    let boosted = (take_mono[i] * 2.8).tanh() * 0.90;
                    let (mut l, mut r) = (boosted, boosted);
                    if let Some(ref bk) = backing {
                        let b_idx = (backing_offset_frame + i) * 2;
                        if b_idx + 1 < bk.len() {
                            l += bk[b_idx] * vol;
                            r += bk[b_idx + 1] * vol;
                        }
                    }
                    pcm_buf.push(l.clamp(-0.98, 0.98));
                    pcm_buf.push(r.clamp(-0.98, 0.98));
                }
            },
        );
    }
}

fn clear_playing_id(state: &Arc<Mutex<PreviewState>>, item_id: &str) {
    let mut st = state.lock().unwrap();
    if st.playing_id.as_deref() == Some(item_id) {
        st.playing_id = None;
        st.stop_evt = None;
    }
}

#[derive(Clone)]
pub(super) struct LoopRecorderEngine {
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    dry_hub: DryDiHub,
    playback: Arc<dyn AudioPlayback>,
}

impl LoopRecorderEngine {
    pub(super) fn with_dry_hub(dry_hub: DryDiHub, playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            dry_hub,
            playback,
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub(super) fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
    }

    pub(super) fn start(
        &self,
        recording_loop: RecordingLoop,
        layout: Arc<PreparedSlotLayout>,
        live: LiveMixParams,
        session: RecordingSession,
        override_port: String,
        tx: mpsc::Sender<RecCommand>,
    ) {
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        self.stop_flag.store(false, Ordering::Release);
        let running = self.running.clone();
        let stop_flag = self.stop_flag.clone();
        let dry_hub = self.dry_hub.clone();
        let playback = self.playback.clone();

        thread::spawn(move || {
            let slot_key = recording_loop.key.clone();
            let mut error_msg: Option<String> = None;
            let mut cap_sub = None;

            // Dedicated disk-saver thread so disk I/O never pauses capture reads
            let (save_tx, save_rx) = mpsc::channel::<(String, Vec<f32>, f64)>();
            let mut dropped_sends = 0usize;
            let session_save = session.clone();
            let tx_save = tx.clone();
            let saver_handle = thread::spawn(move || {
                run_take_saver(
                    save_rx,
                    move |sk, mono, offset_s| session_save.add_take(sk, mono, offset_s),
                    |take_num, count_in_session| {
                        let _ = tx_save.send(RecCommand::InternalTakeSaved {
                            take_num,
                            count_in_session,
                        });
                    },
                    |error, failed_in_session| {
                        let _ = tx_save.send(RecCommand::InternalTakeSaveFailed {
                            error,
                            failed_in_session,
                        });
                    },
                )
            });

            let res: Result<(), String> = (|| {
                dry_hub.set_override_port(override_port);
                let sub = dry_hub.subscribe()?;
                if stop_flag.load(Ordering::Acquire) {
                    drop(sub);
                    return Ok(());
                }

                // Wait for the first delivered capture chunk before starting playback so
                // backing playback stays aligned with capture start, and keep that chunk.
                let first_frames = loop {
                    if stop_flag.load(Ordering::Acquire) {
                        drop(sub);
                        return Ok(());
                    }
                    match sub.recv_timeout(Duration::from_millis(25)) {
                        Ok(DryDiEvent::Frames(frames)) => break frames,
                        Ok(DryDiEvent::PortLost(reason)) | Ok(DryDiEvent::Unavailable(reason)) => {
                            drop(sub);
                            return Err(reason);
                        }
                        Ok(DryDiEvent::Reconnected) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Ok(DryDiEvent::Eof) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            drop(sub);
                            return Ok(());
                        }
                    }
                };
                cap_sub = Some(sub);
                if stop_flag.load(Ordering::Acquire) {
                    return Ok(());
                }

                let mut play_stream =
                    playback.open_playback(REC_CHUNK_FRAMES, PlaybackProfile::Standard)?;

                let _ = tx.send(RecCommand::InternalCaptureStarted {
                    total_s: layout.total_s,
                });

                let stop_play = stop_flag.clone();
                let layout_play = layout.clone();
                let live_play = live.clone();
                let play_handle = thread::spawn(move || {
                    let total_frames = layout_play.total_frames.max(1);
                    let mut pos = 0usize;
                    let mut pcm_buf = Vec::with_capacity(REC_CHUNK_FRAMES * 2);
                    let mut live_clicks = LiveClickPlayer::new(&layout_play);
                    while !stop_play.load(Ordering::Acquire) {
                        let backing = live_play.get_backing();
                        let vol = live_play.settings.effective_volume();
                        let click_gain = live_play.settings.effective_click_gain();
                        let use_ci = live_play.count_in_enabled.load(Ordering::Relaxed);
                        let use_rf = live_play.riff_click_enabled.load(Ordering::Relaxed);
                        let click_sound = live_play.settings.metronome_sound();

                        pcm_buf.clear();
                        let mut written = 0usize;
                        while written < REC_CHUNK_FRAMES {
                            let avail = total_frames - pos;
                            let take = avail.min(REC_CHUNK_FRAMES - written);
                            for f in pos..(pos + take) {
                                let (mut l, mut r) =
                                    backing_sample(&backing, f, vol, use_ci, &layout_play);
                                let c = live_clicks.next_sample(
                                    f,
                                    click_sound,
                                    use_ci,
                                    use_rf,
                                    click_gain,
                                );
                                l += c;
                                r += c;
                                pcm_buf.push(l.clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT));
                                pcm_buf.push(r.clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT));
                            }
                            pos = (pos + take) % total_frames;
                            written += take;
                        }
                        if play_stream.write_frames(&pcm_buf).is_err() {
                            break;
                        }
                    }
                    play_stream.stop();
                });

                let total_frames = layout.total_frames;
                let entry_frame = layout.entry_frame.min(total_frames.saturating_sub(1));
                let mut loop_buf = Vec::<f32>::with_capacity(total_frames + REC_CHUNK_FRAMES);
                let mut loop_num = 1usize;
                let mut last_ui = Instant::now() - Duration::from_secs(1);
                let mut pending_first: Option<Arc<[f32]>> = Some(first_frames);

                let sub_ref = cap_sub.as_ref().unwrap();
                while !stop_flag.load(Ordering::Acquire) {
                    let samples = if let Some(first) = pending_first.take() {
                        first
                    } else {
                        match sub_ref.recv_timeout(Duration::from_millis(25)) {
                            Ok(DryDiEvent::Frames(frames)) => frames,
                            Ok(DryDiEvent::PortLost(reason))
                            | Ok(DryDiEvent::Unavailable(reason)) => {
                                error_msg = Some(reason);
                                break;
                            }
                            Ok(DryDiEvent::Reconnected) | Err(mpsc::RecvTimeoutError::Timeout) => {
                                continue;
                            }
                            Ok(DryDiEvent::Eof) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                                break;
                            }
                        }
                    };
                    if samples.is_empty() {
                        continue;
                    }

                    if last_ui.elapsed() >= Duration::from_millis(45) {
                        last_ui = Instant::now();
                        let mut pk = 0.0f64;
                        for &s in samples.iter() {
                            let a = (s as f64).abs();
                            if a > pk {
                                pk = a;
                            }
                        }
                        let _ = tx.send(RecCommand::InternalCaptureProgress {
                            loop_num,
                            pos_s: loop_buf.len() as f64 / SR as f64,
                            total_s: layout.total_s,
                            entry_s: layout.entry_s,
                            peak_dbfs: 20.0 * (pk + 1e-12).log10(),
                        });
                    }

                    loop_buf.extend_from_slice(&samples);
                    while loop_buf.len() >= total_frames {
                        let riff_slice: Vec<f32> = loop_buf[entry_frame..total_frames].to_vec();
                        loop_buf.drain(..total_frames);
                        loop_num += 1;
                        enqueue_take(
                            &save_tx,
                            (slot_key.clone(), riff_slice, layout.orig_entry_s),
                            &mut dropped_sends,
                        );
                    }
                }

                stop_flag.store(true, Ordering::Release);
                let _ = play_handle.join();
                Ok(())
            })();

            if let Err(e) = res {
                error_msg = Some(e);
            }

            // Always drop capture subscription so DryDiHub releases the stream cleanly.
            drop(cap_sub.take());

            // Ensure all completed takes are persisted before emitting CaptureStopped
            drop(save_tx);
            let outcomes = merge_dropped_saves(
                saver_handle.join().unwrap_or_else(|_| {
                    eprintln!("Take saver thread panicked");
                    if error_msg.is_none() {
                        error_msg = Some("Take saver thread panicked.".to_string());
                    }
                    SaveOutcomes::default()
                }),
                dropped_sends,
            );

            running.store(false, Ordering::Release);
            let _ = tx.send(RecCommand::InternalCaptureStopped {
                saved: outcomes.saved,
                failed: outcomes.failed,
                error: error_msg,
            });
        });
    }
}
