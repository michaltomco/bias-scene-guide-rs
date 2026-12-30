use crate::audio_io::{AudioCapture, AudioPlayback, CaptureEvent, CaptureSource, PlaybackProfile};
use crate::audio_settings::AudioMixSettings;
use crate::click_audio::{
    ACCENT_BEAT_GAIN, ClickMixer, MetronomeSound, REGULAR_BEAT_GAIN, SOFT_CLAMP_LIMIT,
};
use crate::rec_audio::{PreparedSlotLayout, REC_CHUNK_FRAMES, SR};
use crate::rec_store::{RecordingLoop, RecordingSession, TakeRecord};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct LiveMixParams {
    pub backing: Arc<Mutex<Arc<Vec<f32>>>>,
    pub settings: Arc<AudioMixSettings>,
    pub count_in_enabled: Arc<AtomicBool>,
    pub riff_click_enabled: Arc<AtomicBool>,
}

impl LiveMixParams {
    pub fn new(initial_backing: Arc<Vec<f32>>, settings: Arc<AudioMixSettings>) -> Self {
        Self {
            backing: Arc::new(Mutex::new(initial_backing)),
            settings,
            count_in_enabled: Arc::new(AtomicBool::new(true)),
            riff_click_enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_backing(&self, backing: Arc<Vec<f32>>) {
        if let Ok(mut g) = self.backing.lock() {
            *g = backing;
        }
    }

    pub fn get_backing(&self) -> Arc<Vec<f32>> {
        self.backing.lock().unwrap().clone()
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum RecEngineEvent {
    RecordingStarted {
        slot_key: String,
        total_s: f64,
        entry_s: f64,
    },
    RecordingProgress {
        loop_num: usize,
        pos_s: f64,
        total_s: f64,
        entry_s: f64,
        peak_dbfs: f64,
        rms_dbfs: f64,
    },
    TakeSaved {
        slot_key: String,
        take: TakeRecord,
        count_in_session: usize,
    },
    TakeSaveFailed {
        slot_key: String,
        error: String,
        failed_in_session: usize,
    },
    RecordingStopped {
        slot_key: String,
        saved: usize,
        failed: usize,
        error: Option<String>,
    },
    PreviewProgress {
        item_id: String,
        pos_s: f64,
        total_s: f64,
    },
    PreviewDone {
        item_id: String,
    },
}

pub fn format_recording_stopped_status(saved: usize, failed: usize, error: Option<&str>) -> String {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    if let Some(err) = error {
        return match (saved, failed) {
            (0, 0) => format!("Error: {}", err),
            (s, 0) => format!("Error: {} ({} take{} saved)", err, s, plural(s)),
            (0, f) => format!("Error: {} ({} take{} failed to save)", err, f, plural(f)),
            (s, f) => format!("Error: {} ({} saved, {} failed to save)", err, s, f),
        };
    }
    match (saved, failed) {
        (0, f) if f > 0 => format!("Stopped (0 saved; {} take{} failed to save).", f, plural(f)),
        (s, 0) => format!("Stopped ({} completed take{} saved).", s, plural(s)),
        (s, f) => format!(
            "Stopped ({} completed take{} saved; {} failed to save).",
            s,
            plural(s),
            f
        ),
    }
}

pub fn format_failed_saves_suffix(failed: usize, last_error: Option<&str>) -> String {
    if failed == 0 {
        return String::new();
    }
    let noun = if failed == 1 { "save" } else { "saves" };
    match last_error {
        Some(err) if !err.is_empty() => format!(" · {} {} failed: {}", failed, noun, err),
        _ => format!(" · {} {} failed", failed, noun),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SaveOutcomes {
    saved: usize,
    failed: usize,
}

fn enqueue_take(
    save_tx: &mpsc::Sender<(String, Vec<f32>, f64)>,
    payload: (String, Vec<f32>, f64),
    dropped_sends: &mut usize,
) {
    if let Err(e) = save_tx.send(payload) {
        eprintln!("Failed to enqueue take for saving: {}", e);
        *dropped_sends += 1;
    }
}

fn merge_dropped_saves(mut outcomes: SaveOutcomes, dropped_sends: usize) -> SaveOutcomes {
    outcomes.failed += dropped_sends;
    outcomes
}

fn run_take_saver(
    save_rx: mpsc::Receiver<(String, Vec<f32>, f64)>,
    mut save_fn: impl FnMut(&str, &[f32], f64) -> Result<TakeRecord, String>,
    mut emit: impl FnMut(RecEngineEvent),
) -> SaveOutcomes {
    let mut outcomes = SaveOutcomes::default();
    while let Ok((sk, mono, offset_s)) = save_rx.recv() {
        match save_fn(&sk, &mono, offset_s) {
            Ok(take) => {
                outcomes.saved += 1;
                emit(RecEngineEvent::TakeSaved {
                    slot_key: sk,
                    take,
                    count_in_session: outcomes.saved,
                });
            }
            Err(error) => {
                eprintln!("Failed to save take: {}", error);
                outcomes.failed += 1;
                emit(RecEngineEvent::TakeSaveFailed {
                    slot_key: sk,
                    error,
                    failed_in_session: outcomes.failed,
                });
            }
        }
    }
    outcomes
}

struct LiveClickPlayer {
    countin_frames: Vec<(usize, bool)>,
    riff_frames: Vec<(usize, bool)>,
    ci_mixer: ClickMixer,
    rf_mixer: ClickMixer,
}

impl LiveClickPlayer {
    fn new(layout: &PreparedSlotLayout) -> Self {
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

    fn next_sample(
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

#[derive(Clone)]
pub struct PreviewPlayer {
    state: Arc<Mutex<PreviewState>>,
    playback: Arc<dyn AudioPlayback>,
}

struct PreviewState {
    stop_evt: Option<Arc<AtomicBool>>,
    playing_id: Option<String>,
}

impl PreviewPlayer {
    pub fn with_audio_io(playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            state: Arc::new(Mutex::new(PreviewState {
                stop_evt: None,
                playing_id: None,
            })),
            playback,
        }
    }

    pub fn playing_id(&self) -> Option<String> {
        self.state.lock().unwrap().playing_id.clone()
    }

    pub fn stop(&self) {
        let stop_opt = {
            let mut st = self.state.lock().unwrap();
            st.playing_id = None;
            st.stop_evt.take()
        };
        if let Some(flag) = stop_opt {
            flag.store(true, Ordering::Release);
        }
    }

    pub fn play_backing_live(
        &self,
        item_id: String,
        layout: Arc<PreparedSlotLayout>,
        live: LiveMixParams,
        emit: impl Fn(RecEngineEvent) + Send + 'static,
    ) {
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
                        eprintln!("[rec-engine] failed to open preview playback stream: {err}");
                        clear_playing_id(&state_ref, &item_id);
                        emit(RecEngineEvent::PreviewDone { item_id });
                        return;
                    }
                };

            let total_frames = layout.total_frames;
            let mut pos = 0usize;
            let mut pcm_buf = Vec::with_capacity(REC_CHUNK_FRAMES * 2);
            let mut last_ui = Instant::now() - Duration::from_secs(1);
            let mut live_clicks = LiveClickPlayer::new(&layout);

            while pos < total_frames && !stop_flag.load(Ordering::Acquire) {
                let backing = live.get_backing();
                let vol = live.settings.effective_volume();
                let click_gain = live.settings.effective_click_gain();
                let use_ci = live.count_in_enabled.load(Ordering::Relaxed);
                let use_rf = live.riff_click_enabled.load(Ordering::Relaxed);
                let click_sound = live.settings.metronome_sound();
                let end = (pos + REC_CHUNK_FRAMES).min(total_frames);

                pcm_buf.clear();
                for f in pos..end {
                    let o = f * 2;
                    let (mut l, mut r) = if o + 1 < backing.len() {
                        (backing[o] * vol, backing[o + 1] * vol)
                    } else {
                        (0.0, 0.0)
                    };
                    let c = live_clicks.next_sample(f, click_sound, use_ci, use_rf, click_gain);
                    l += c;
                    r += c;
                    pcm_buf.push(l.clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT));
                    pcm_buf.push(r.clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT));
                }

                if stream.write_frames(&pcm_buf).is_err() {
                    break;
                }

                if last_ui.elapsed() >= Duration::from_millis(45) {
                    last_ui = Instant::now();
                    emit(RecEngineEvent::PreviewProgress {
                        item_id: item_id.clone(),
                        pos_s: pos as f64 / SR as f64,
                        total_s: layout.total_s,
                    });
                }
                pos = end;
            }
            stream.stop();
            clear_playing_id(&state_ref, &item_id);
            emit(RecEngineEvent::PreviewDone { item_id });
        });
    }

    #[allow(clippy::too_many_arguments)] // live take playback entry point with explicit parameters
    pub fn play_take_live(
        &self,
        item_id: String,
        take_mono: Arc<Vec<f32>>,
        backing_offset_frame: usize,
        mix_backing: bool,
        live: LiveMixParams,
        total_s: f64,
        emit: impl Fn(RecEngineEvent) + Send + 'static,
    ) {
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
                        eprintln!("[rec-engine] failed to open preview playback stream: {err}");
                        clear_playing_id(&state_ref, &item_id);
                        emit(RecEngineEvent::PreviewDone { item_id });
                        return;
                    }
                };

            let n = take_mono.len();
            let mut pos = 0usize;
            let mut pcm_buf = Vec::with_capacity(REC_CHUNK_FRAMES * 2);
            let mut last_ui = Instant::now() - Duration::from_secs(1);

            while pos < n && !stop_flag.load(Ordering::Acquire) {
                let backing = if mix_backing {
                    Some(live.get_backing())
                } else {
                    None
                };
                let vol = live.settings.effective_volume() * 0.55;
                let end = (pos + REC_CHUNK_FRAMES).min(n);

                pcm_buf.clear();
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

                if stream.write_frames(&pcm_buf).is_err() {
                    break;
                }

                if last_ui.elapsed() >= Duration::from_millis(45) {
                    last_ui = Instant::now();
                    emit(RecEngineEvent::PreviewProgress {
                        item_id: item_id.clone(),
                        pos_s: (backing_offset_frame + pos) as f64 / SR as f64,
                        total_s,
                    });
                }
                pos = end;
            }
            stream.stop();
            clear_playing_id(&state_ref, &item_id);
            emit(RecEngineEvent::PreviewDone { item_id });
        });
    }
}

fn clear_playing_id(state: &Arc<Mutex<PreviewState>>, item_id: &str) {
    let mut st = state.lock().unwrap();
    if st.playing_id.as_deref() == Some(item_id) {
        st.playing_id = None;
        st.stop_evt = None;
    }
}

type StopHandle = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct LoopRecorderEngine {
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    active_capture_stop: Arc<Mutex<Option<StopHandle>>>,
    capture: Arc<dyn AudioCapture>,
    playback: Arc<dyn AudioPlayback>,
}

impl LoopRecorderEngine {
    pub fn with_audio_io(capture: Arc<dyn AudioCapture>, playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            active_capture_stop: Arc::new(Mutex::new(None)),
            capture,
            playback,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(cancel) = self.active_capture_stop.lock().unwrap().take() {
            cancel();
        }
    }

    pub fn start(
        &self,
        recording_loop: RecordingLoop,
        layout: Arc<PreparedSlotLayout>,
        live: LiveMixParams,
        session: RecordingSession,
        override_port: String,
        emit: impl Fn(RecEngineEvent) + Send + Sync + Clone + 'static,
    ) {
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        self.stop_flag.store(false, Ordering::Release);
        let running = self.running.clone();
        let stop_flag = self.stop_flag.clone();
        let active_capture_stop = self.active_capture_stop.clone();
        let capture = self.capture.clone();
        let playback = self.playback.clone();

        thread::spawn(move || {
            let slot_key = recording_loop.key.clone();
            let mut error_msg: Option<String> = None;
            let mut cap_stream = None;

            // Dedicated disk-saver thread so disk I/O never pauses capture reads
            let (save_tx, save_rx) = mpsc::channel::<(String, Vec<f32>, f64)>();
            let mut dropped_sends = 0usize;
            let session_save = session.clone();
            let emit_save = emit.clone();
            let saver_handle = thread::spawn(move || {
                run_take_saver(
                    save_rx,
                    move |sk, mono, offset_s| session_save.add_take(sk, mono, offset_s),
                    emit_save,
                )
            });

            let res: Result<(), String> = (|| {
                let mut cs = capture
                    .open_capture(CaptureSource::DryDiMono { override_port }, REC_CHUNK_FRAMES)?;
                let cancel = cs.stop_handle();
                if stop_flag.load(Ordering::Acquire) {
                    cs.stop();
                    return Ok(());
                }
                *active_capture_stop.lock().unwrap() = Some(cancel);

                // Wait for the first delivered capture chunk before starting playback so
                // backing playback stays aligned with capture start, and keep that chunk.
                let first_frames = match cs.next_event() {
                    CaptureEvent::Frames(frames) => frames,
                    CaptureEvent::PortLost(reason) => {
                        cs.stop();
                        return Err(reason);
                    }
                    CaptureEvent::Eof => {
                        cs.stop();
                        return Ok(());
                    }
                };
                cap_stream = Some(cs);
                if stop_flag.load(Ordering::Acquire) {
                    return Ok(());
                }

                let mut play_stream =
                    playback.open_playback(REC_CHUNK_FRAMES, PlaybackProfile::Standard)?;

                emit(RecEngineEvent::RecordingStarted {
                    slot_key: slot_key.clone(),
                    total_s: layout.total_s,
                    entry_s: layout.entry_s,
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
                                let o = f * 2;
                                let (mut l, mut r) = if o + 1 < backing.len() {
                                    (backing[o] * vol, backing[o + 1] * vol)
                                } else {
                                    (0.0, 0.0)
                                };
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

                let stream_ref = cap_stream.as_mut().unwrap();
                while !stop_flag.load(Ordering::Acquire) {
                    let samples = if let Some(first) = pending_first.take() {
                        first
                    } else {
                        match stream_ref.next_event() {
                            CaptureEvent::Frames(frames) => frames,
                            CaptureEvent::PortLost(reason) => {
                                error_msg = Some(reason);
                                break;
                            }
                            CaptureEvent::Eof => break,
                        }
                    };
                    if samples.is_empty() {
                        continue;
                    }

                    if last_ui.elapsed() >= Duration::from_millis(45) {
                        last_ui = Instant::now();
                        let mut pk = 0.0f64;
                        let mut sq = 0.0f64;
                        for &s in samples.iter() {
                            let d = s as f64;
                            let a = d.abs();
                            if a > pk {
                                pk = a;
                            }
                            sq += d * d;
                        }
                        let rms = (sq / samples.len() as f64 + 1e-12).sqrt();
                        emit(RecEngineEvent::RecordingProgress {
                            loop_num,
                            pos_s: loop_buf.len() as f64 / SR as f64,
                            total_s: layout.total_s,
                            entry_s: layout.entry_s,
                            peak_dbfs: 20.0 * (pk + 1e-12).log10(),
                            rms_dbfs: 20.0 * rms.log10(),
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

            // Always tear down capture stream and clear stop handle.
            *active_capture_stop.lock().unwrap() = None;
            if let Some(mut cs) = cap_stream.take() {
                cs.stop();
            }

            // Ensure all completed takes are persisted before emitting RecordingStopped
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
            emit(RecEngineEvent::RecordingStopped {
                slot_key,
                saved: outcomes.saved,
                failed: outcomes.failed,
                error: error_msg,
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::FakeAudioIo;
    use crate::rec_store::RecordingSeedInput;
    use crate::song_catalog::Marker;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicUsize;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "maple_rec_engine_{}_{}_{}",
                label,
                std::process::id(),
                id
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_layout(total_frames: usize, entry_frame: usize) -> Arc<PreparedSlotLayout> {
        Arc::new(PreparedSlotLayout {
            prefix_frames: entry_frame,
            total_frames,
            entry_frame,
            entry_s: entry_frame as f64 / SR as f64,
            orig_entry_s: 0.5,
            prefix_s: entry_frame as f64 / SR as f64,
            total_s: total_frames as f64 / SR as f64,
            riff_frames: total_frames - entry_frame,
            riff_s: (total_frames - entry_frame) as f64 / SR as f64,
            bpm: 120.0,
            beat_s: 0.5,
            countin_overlay: vec![0.0; total_frames * 2],
            riff_overlay: vec![0.0; total_frames * 2],
            countin_times: Vec::new(),
            riff_beat_times: Vec::new(),
            sound: MetronomeSound::Woodblock,
        })
    }

    fn read_f32_le_file(path: &str) -> Vec<f32> {
        let bytes = std::fs::read(path).expect("read take f32 file");
        assert_eq!(bytes.len() % 4, 0, "f32 file length must be multiple of 4");
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect()
    }

    #[test]
    fn loop_recorder_count_in_alignment_loop_wrap_take_saving_and_teardown() {
        let tmp = TempDirGuard::new("loop_wrap");
        let session = RecordingSession::open(RecordingSeedInput {
            slug: "rec-engine-test".to_string(),
            duration_s: 10.0,
            markers: vec![Marker {
                time: 0.0,
                scene: 1,
                label: "Verse".to_string(),
            }],
            tab_slots: Vec::new(),
            loop_range: None,
            max_scenes: Some(4),
            explicit_dir: Some(tmp.path().to_path_buf()),
        })
        .expect("open recording session");
        let recording_loop = session
            .get_loop("scene_01")
            .expect("scene_01 loop must exist");

        let entry_frame = REC_CHUNK_FRAMES * 2;
        let total_frames = REC_CHUNK_FRAMES * 6;
        let take_len = total_frames - entry_frame;
        let layout = test_layout(total_frames, entry_frame);

        let fake = Arc::new(FakeAudioIo::ready_bias());
        // Push 2 full loops + 1 partial chunk with distinct Count-In and Take sentinels.
        let mut loop1 = vec![-0.5f32; entry_frame];
        loop1.extend(std::iter::repeat_n(0.25f32, take_len));
        let mut loop2 = vec![-0.75f32; entry_frame];
        loop2.extend(std::iter::repeat_n(0.50f32, take_len));
        let partial = vec![0.90f32; REC_CHUNK_FRAMES];

        for chunk in loop1
            .chunks(REC_CHUNK_FRAMES)
            .chain(loop2.chunks(REC_CHUNK_FRAMES))
            .chain(partial.chunks(REC_CHUNK_FRAMES))
        {
            fake.push_frames(chunk.to_vec());
        }
        fake.push_eof();

        let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
        let live = LiveMixParams::new(Arc::new(vec![0.1; total_frames * 2]), settings);
        live.count_in_enabled.store(false, Ordering::Relaxed);
        live.riff_click_enabled.store(false, Ordering::Relaxed);

        let engine = LoopRecorderEngine::with_audio_io(fake.clone(), fake.clone());
        let (tx, rx) = mpsc::channel();
        engine.start(
            recording_loop,
            layout,
            live,
            session,
            "override:capture_MONO".to_string(),
            move |ev| {
                let _ = tx.send(ev);
            },
        );

        let mut started = false;
        let mut saved_takes = Vec::new();
        let mut stopped = None;
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(5)) {
            match ev {
                RecEngineEvent::RecordingStarted { .. } => started = true,
                RecEngineEvent::TakeSaved {
                    take,
                    count_in_session,
                    ..
                } => saved_takes.push((count_in_session, take)),
                RecEngineEvent::RecordingStopped {
                    saved,
                    failed,
                    error,
                    ..
                } => {
                    stopped = Some((saved, failed, error));
                    break;
                }
                _ => {}
            }
        }

        assert!(started, "RecordingStarted must be emitted");
        assert_eq!(stopped, Some((2, 0, None)));
        assert_eq!(saved_takes.len(), 2, "partial loop 3 must not be saved");
        assert!(!engine.is_running());

        assert_eq!(fake.open_capture_count(), 1);
        assert_eq!(
            fake.opened_sources(),
            vec![CaptureSource::DryDiMono {
                override_port: "override:capture_MONO".to_string(),
            }]
        );
        assert_eq!(fake.open_playback_count(), 1);
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::Standard]
        );
        assert!(fake.stop_count() >= 1, "capture stream must be stopped");

        // Verify Count-In stripping, Recording Start alignment, and exact on-disk Take files.
        let (c1, t1) = &saved_takes[0];
        let (c2, t2) = &saved_takes[1];
        assert_eq!((*c1, *c2), (1, 2));
        assert!(Path::new(&t1.wav_path).exists());
        assert!(Path::new(&t2.wav_path).exists());

        let s1 = read_f32_le_file(&t1.f32_path);
        let s2 = read_f32_le_file(&t2.f32_path);
        assert_eq!(s1.len(), take_len);
        assert_eq!(s2.len(), take_len);
        assert!(
            s1.iter().all(|&v| (v - 0.25).abs() < 1e-6),
            "take 1 must contain only post-entry samples"
        );
        assert!(
            s2.iter().all(|&v| (v - 0.50).abs() < 1e-6),
            "take 2 must wrap cleanly on sample boundary"
        );
    }

    #[test]
    fn loop_recorder_stop_unblocks_and_tears_down_cleanly() {
        let tmp = TempDirGuard::new("loop_stop");
        let session = RecordingSession::open(RecordingSeedInput {
            slug: "rec-stop-test".to_string(),
            duration_s: 10.0,
            markers: vec![Marker {
                time: 0.0,
                scene: 1,
                label: "Verse".to_string(),
            }],
            tab_slots: Vec::new(),
            loop_range: None,
            max_scenes: Some(4),
            explicit_dir: Some(tmp.path().to_path_buf()),
        })
        .expect("open recording session");
        let recording_loop = session.get_loop("scene_01").expect("scene_01 loop");

        let total_frames = REC_CHUNK_FRAMES * 6;
        let layout = test_layout(total_frames, REC_CHUNK_FRAMES * 2);
        let fake = Arc::new(FakeAudioIo::ready_bias());
        fake.push_frames(vec![0.1f32; REC_CHUNK_FRAMES]);

        let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
        let live = LiveMixParams::new(Arc::new(vec![0.0; total_frames * 2]), settings);

        let engine = LoopRecorderEngine::with_audio_io(fake.clone(), fake.clone());
        let (tx, rx) = mpsc::channel();
        engine.start(
            recording_loop,
            layout,
            live,
            session,
            String::new(),
            move |ev| {
                let _ = tx.send(ev);
            },
        );

        let mut got_started = false;
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(2)) {
            if matches!(ev, RecEngineEvent::RecordingStarted { .. }) {
                got_started = true;
                break;
            }
        }
        assert!(got_started, "expected RecordingStarted before stopping");

        engine.stop();

        let mut stopped = None;
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(2)) {
            if let RecEngineEvent::RecordingStopped {
                saved,
                failed,
                error,
                ..
            } = ev
            {
                stopped = Some((saved, failed, error));
                break;
            }
        }
        assert_eq!(stopped, Some((0, 0, None)));
        assert!(!engine.is_running());
        assert!(fake.stop_count() >= 1);
    }

    #[test]
    fn preview_player_backing_live_mix_swap_and_cancellation() {
        let total_frames = REC_CHUNK_FRAMES * 4;
        let layout = test_layout(total_frames, REC_CHUNK_FRAMES);

        let fake = Arc::new(FakeAudioIo::ready_bias());
        let preview = PreviewPlayer::with_audio_io(fake.clone());
        let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
        let live = LiveMixParams::new(Arc::new(vec![0.2f32; total_frames * 2]), settings);
        live.count_in_enabled.store(false, Ordering::Relaxed);
        live.riff_click_enabled.store(false, Ordering::Relaxed);

        let (tx, rx) = mpsc::channel();
        let live_swap = live.clone();
        let swapped = Arc::new(AtomicBool::new(false));
        let swapped_cb = swapped.clone();
        preview.play_backing_live("prev_1".to_string(), layout.clone(), live, move |ev| {
            if matches!(ev, RecEngineEvent::PreviewProgress { .. })
                && !swapped_cb.swap(true, Ordering::AcqRel)
            {
                live_swap.set_backing(Arc::new(vec![0.6f32; total_frames * 2]));
            }
            let _ = tx.send(ev);
        });

        let mut done = false;
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(2)) {
            if matches!(ev, RecEngineEvent::PreviewDone { ref item_id } if item_id == "prev_1") {
                done = true;
                break;
            }
        }
        assert!(done, "expected PreviewDone for prev_1");
        assert!(swapped.load(Ordering::Acquire));
        assert!(preview.playing_id().is_none());
        assert_eq!(fake.open_playback_count(), 1);
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::Standard]
        );

        let out = fake.playback_frames();
        assert_eq!(out.len(), total_frames * 2);
        let first_chunk = &out[..REC_CHUNK_FRAMES * 2];
        let rest_chunks = &out[REC_CHUNK_FRAMES * 2..];
        assert!(first_chunk.iter().all(|&s| (s - 0.2).abs() < 1e-5));
        assert!(rest_chunks.iter().all(|&s| (s - 0.6).abs() < 1e-5));

        // Clean cancellation mid-stream.
        let long_frames = REC_CHUNK_FRAMES * 20;
        let long_layout = test_layout(long_frames, REC_CHUNK_FRAMES);
        let cancel_fake = Arc::new(FakeAudioIo::ready_bias());
        let cancel_preview = PreviewPlayer::with_audio_io(cancel_fake.clone());
        let cancel_settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
        let cancel_live =
            LiveMixParams::new(Arc::new(vec![0.3f32; long_frames * 2]), cancel_settings);
        let preview_stop = cancel_preview.clone();
        let (ctx, crx) = mpsc::channel();
        cancel_preview.play_backing_live(
            "prev_cancel".to_string(),
            long_layout,
            cancel_live,
            move |ev| {
                if matches!(ev, RecEngineEvent::PreviewProgress { .. }) {
                    preview_stop.stop();
                }
                let _ = ctx.send(ev);
            },
        );

        let mut cancel_done = false;
        while let Ok(ev) = crx.recv_timeout(Duration::from_secs(2)) {
            if matches!(ev, RecEngineEvent::PreviewDone { ref item_id } if item_id == "prev_cancel")
            {
                cancel_done = true;
                break;
            }
        }
        assert!(cancel_done, "expected PreviewDone after stop()");
        assert!(cancel_preview.playing_id().is_none());
        assert!(
            cancel_fake.playback_frames().len() < long_frames * 2,
            "cancelled preview must stop before writing the full layout"
        );
    }

    #[test]
    fn preview_player_take_live_mix_swap_and_cancellation() {
        let total_frames = REC_CHUNK_FRAMES * 4;
        let take_mono = Arc::new(vec![0.0f32; total_frames]);

        let fake = Arc::new(FakeAudioIo::ready_bias());
        let preview = PreviewPlayer::with_audio_io(fake.clone());
        let settings = Arc::new(AudioMixSettings::new(1.0, 0.0, false));
        let live = LiveMixParams::new(Arc::new(vec![0.2f32; total_frames * 2]), settings);

        let (tx, rx) = mpsc::channel();
        let live_swap = live.clone();
        let swapped = Arc::new(AtomicBool::new(false));
        let swapped_cb = swapped.clone();
        preview.play_take_live(
            "take_prev".to_string(),
            take_mono,
            0,
            true,
            live,
            total_frames as f64 / SR as f64,
            move |ev| {
                if matches!(ev, RecEngineEvent::PreviewProgress { .. })
                    && !swapped_cb.swap(true, Ordering::AcqRel)
                {
                    live_swap.set_backing(Arc::new(vec![0.8f32; total_frames * 2]));
                }
                let _ = tx.send(ev);
            },
        );

        let mut done = false;
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(2)) {
            if matches!(ev, RecEngineEvent::PreviewDone { ref item_id } if item_id == "take_prev") {
                done = true;
                break;
            }
        }
        assert!(done);
        assert!(swapped.load(Ordering::Acquire));
        assert!(preview.playing_id().is_none());
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::Standard]
        );

        let out = fake.playback_frames();
        assert_eq!(out.len(), total_frames * 2);
        let first_chunk = &out[..REC_CHUNK_FRAMES * 2];
        let rest_chunks = &out[REC_CHUNK_FRAMES * 2..];
        assert!(first_chunk.iter().all(|&s| (s - 0.2 * 0.55).abs() < 1e-5));
        assert!(rest_chunks.iter().all(|&s| (s - 0.8 * 0.55).abs() < 1e-5));
    }

    #[test]
    fn test_live_click_player_switches_sound_in_place() {
        let layout = crate::rec_audio::prepare_slot_timing(
            SR as usize * 4,
            0.5,
            120.0,
            4,
            MetronomeSound::Woodblock,
        );
        let render = |sound: MetronomeSound| {
            let mut player = LiveClickPlayer::new(&layout);
            (0..layout.total_frames)
                .map(|f| player.next_sample(f, sound, true, true, 1.0))
                .collect::<Vec<f32>>()
        };

        let wb = render(MetronomeSound::Woodblock);
        let dg = render(MetronomeSound::Digital);
        let cb = render(MetronomeSound::Cowbell);
        assert_eq!(wb.len(), layout.total_frames);
        assert!(wb.iter().any(|&s| s.abs() > 0.05));
        assert_ne!(wb, dg);
        assert_ne!(dg, cb);
    }

    #[test]
    fn test_format_recording_stopped_status_cases() {
        // Saved-only
        assert_eq!(
            format_recording_stopped_status(0, 0, None),
            "Stopped (0 completed takes saved)."
        );
        assert_eq!(
            format_recording_stopped_status(1, 0, None),
            "Stopped (1 completed take saved)."
        );
        assert_eq!(
            format_recording_stopped_status(2, 0, None),
            "Stopped (2 completed takes saved)."
        );

        // Failed-only never claims completed takes saved
        let failed_one = format_recording_stopped_status(0, 1, None);
        assert_eq!(failed_one, "Stopped (0 saved; 1 take failed to save).");
        assert!(!failed_one.contains("completed take"));

        let failed_two = format_recording_stopped_status(0, 2, None);
        assert_eq!(failed_two, "Stopped (0 saved; 2 takes failed to save).");
        assert!(!failed_two.contains("completed take"));

        // Mixed saved and failed
        assert_eq!(
            format_recording_stopped_status(1, 1, None),
            "Stopped (1 completed take saved; 1 failed to save)."
        );
        assert_eq!(
            format_recording_stopped_status(2, 1, None),
            "Stopped (2 completed takes saved; 1 failed to save)."
        );

        // With recording error
        assert_eq!(
            format_recording_stopped_status(0, 0, Some("port gone")),
            "Error: port gone"
        );
        assert_eq!(
            format_recording_stopped_status(1, 0, Some("port gone")),
            "Error: port gone (1 take saved)"
        );
        assert_eq!(
            format_recording_stopped_status(0, 2, Some("port gone")),
            "Error: port gone (2 takes failed to save)"
        );
        assert_eq!(
            format_recording_stopped_status(1, 2, Some("port gone")),
            "Error: port gone (1 saved, 2 failed to save)"
        );
    }

    fn dummy_take(id: &str, num: i32) -> TakeRecord {
        TakeRecord {
            id: id.to_string(),
            num,
            f32_path: format!("/tmp/{}.f32", id),
            wav_path: format!("/tmp/{}.wav", id),
            complete: true,
            backing_offset_s: 0.0,
            created_at: "12:00:00".to_string(),
            duration: 4.0,
            peak_dbfs: -6.0,
            act_rms_dbfs: -18.0,
            clips: 0,
        }
    }

    #[test]
    fn test_run_take_saver_saved_only() {
        let (tx, rx) = mpsc::channel();
        tx.send(("scene_01".to_string(), vec![0.1; 8], 0.5))
            .unwrap();
        tx.send(("scene_01".to_string(), vec![0.2; 8], 0.5))
            .unwrap();
        drop(tx);

        let mut next = 0i32;
        let mut events = Vec::new();
        let outcomes = run_take_saver(
            rx,
            |_sk, _mono, _offset| {
                next += 1;
                Ok(dummy_take(&format!("take_{:03}", next), next))
            },
            |ev| events.push(ev),
        );

        assert_eq!(
            outcomes,
            SaveOutcomes {
                saved: 2,
                failed: 0
            }
        );
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[0],
            RecEngineEvent::TakeSaved { slot_key, take, count_in_session: 1 }
                if slot_key == "scene_01" && take.id == "take_001"
        ));
        assert!(matches!(
            &events[1],
            RecEngineEvent::TakeSaved { slot_key, take, count_in_session: 2 }
                if slot_key == "scene_01" && take.id == "take_002"
        ));
        assert_eq!(
            format_recording_stopped_status(outcomes.saved, outcomes.failed, None),
            "Stopped (2 completed takes saved)."
        );
    }

    #[test]
    fn test_run_take_saver_failed_only() {
        let (tx, rx) = mpsc::channel();
        tx.send(("scene_01".to_string(), vec![0.1; 8], 0.5))
            .unwrap();
        tx.send(("scene_01".to_string(), vec![0.2; 8], 0.5))
            .unwrap();
        drop(tx);

        let mut events = Vec::new();
        let outcomes = run_take_saver(
            rx,
            |_sk, _mono, _offset| Err("disk full".to_string()),
            |ev| events.push(ev),
        );

        assert_eq!(
            outcomes,
            SaveOutcomes {
                saved: 0,
                failed: 2
            }
        );
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[0],
            RecEngineEvent::TakeSaveFailed { slot_key, error, failed_in_session: 1 }
                if slot_key == "scene_01" && error == "disk full"
        ));
        assert!(matches!(
            &events[1],
            RecEngineEvent::TakeSaveFailed { slot_key, error, failed_in_session: 2 }
                if slot_key == "scene_01" && error == "disk full"
        ));
        let stop = format_recording_stopped_status(outcomes.saved, outcomes.failed, None);
        assert_eq!(stop, "Stopped (0 saved; 2 takes failed to save).");
        assert!(!stop.contains("completed take"));
    }

    #[test]
    fn test_run_take_saver_mixed_does_not_count_failed_as_saved() {
        let (tx, rx) = mpsc::channel();
        tx.send(("scene_01".to_string(), vec![0.1; 8], 0.5))
            .unwrap();
        tx.send(("scene_01".to_string(), vec![0.2; 8], 0.5))
            .unwrap();
        tx.send(("scene_01".to_string(), vec![0.3; 8], 0.5))
            .unwrap();
        drop(tx);

        let mut attempt = 0usize;
        let mut events = Vec::new();
        let outcomes = run_take_saver(
            rx,
            |_sk, _mono, _offset| {
                attempt += 1;
                if attempt == 1 {
                    Err("permission denied".to_string())
                } else {
                    let n = (attempt - 1) as i32;
                    Ok(dummy_take(&format!("take_{:03}", n), n))
                }
            },
            |ev| events.push(ev),
        );

        assert_eq!(
            outcomes,
            SaveOutcomes {
                saved: 2,
                failed: 1
            }
        );
        assert_eq!(events.len(), 3);
        assert!(matches!(
            &events[0],
            RecEngineEvent::TakeSaveFailed { slot_key, error, failed_in_session: 1 }
                if slot_key == "scene_01" && error == "permission denied"
        ));
        assert!(matches!(
            &events[1],
            RecEngineEvent::TakeSaved { slot_key, take, count_in_session: 1 }
                if slot_key == "scene_01" && take.id == "take_001"
        ));
        assert!(matches!(
            &events[2],
            RecEngineEvent::TakeSaved { slot_key, take, count_in_session: 2 }
                if slot_key == "scene_01" && take.id == "take_002"
        ));
        assert_eq!(
            format_recording_stopped_status(outcomes.saved, outcomes.failed, None),
            "Stopped (2 completed takes saved; 1 failed to save)."
        );
    }

    #[test]
    fn test_enqueue_take_counts_dropped_sends_into_failed_outcomes() {
        let (tx, rx) = mpsc::channel();
        drop(rx); // simulate exited/panicked saver thread

        let mut dropped = 0usize;
        enqueue_take(
            &tx,
            ("scene_01".to_string(), vec![0.1; 4], 0.5),
            &mut dropped,
        );
        enqueue_take(
            &tx,
            ("scene_01".to_string(), vec![0.2; 4], 0.5),
            &mut dropped,
        );
        assert_eq!(dropped, 2);

        let merged = merge_dropped_saves(
            SaveOutcomes {
                saved: 1,
                failed: 1,
            },
            dropped,
        );
        assert_eq!(
            merged,
            SaveOutcomes {
                saved: 1,
                failed: 3
            }
        );

        assert_eq!(
            format_failed_saves_suffix(2, Some("disk full")),
            " · 2 saves failed: disk full"
        );
        assert_eq!(format_failed_saves_suffix(1, None), " · 1 save failed");
        assert_eq!(format_failed_saves_suffix(0, Some("disk full")), "");
    }
}
