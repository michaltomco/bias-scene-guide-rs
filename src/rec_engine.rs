use crate::rec_audio::{
    MetronomeSound, PreparedSlotLayout, WaveformPeaks, REC_CHUNK_FRAMES, SR,
};
use crate::rec_store::{RecordingLoop, RecordingSession, TakeRecord};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub fn find_di_input_port(override_port: &str) -> Result<String, String> {
    let ov = override_port.trim();
    if !ov.is_empty() {
        return Ok(ov.to_string());
    }
    let out = Command::new("pw-link")
        .arg("-o")
        .output()
        .map_err(|e| format!("failed to run pw-link: {}", e))?;
    if !out.status.success() {
        return Err("pw-link -o failed; is PipeWire running?".to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let ports: Vec<&str> = text.lines().map(|l| l.trim()).collect();
    if let Some(p) = ports
        .iter()
        .find(|p| p.contains("Scarlett") && p.contains("Mic1__source:capture_MONO"))
    {
        return Ok((*p).to_string());
    }
    if let Some(p) = ports
        .iter()
        .find(|p| p.contains("Scarlett") && p.contains("capture_MONO"))
    {
        return Ok((*p).to_string());
    }
    Err(
        "Focusrite Scarlett Mic1 capture_MONO port not found.\nCheck that your Focusrite interface is plugged in (or set a custom DI Input Port in Settings)."
            .to_string(),
    )
}

pub fn pct_to_click_gain(pct: f32) -> f32 {
    (pct.clamp(0.0, 100.0) / 100.0) * 6.0
}

#[derive(Clone)]
pub struct LiveMixParams {
    pub backing: Arc<Mutex<Arc<Vec<f32>>>>,
    volume_bits: Arc<AtomicU32>,
    click_gain_bits: Arc<AtomicU32>,
    metronome_sound_id: Arc<AtomicU8>,
    pub muted: Arc<AtomicBool>,
    pub count_in_enabled: Arc<AtomicBool>,
    pub riff_click_enabled: Arc<AtomicBool>,
}

impl LiveMixParams {
    pub fn new(initial_backing: Arc<Vec<f32>>, volume_0_1: f32, click_pct: f32, muted: bool) -> Self {
        Self {
            backing: Arc::new(Mutex::new(initial_backing)),
            volume_bits: Arc::new(AtomicU32::new(volume_0_1.clamp(0.0, 1.0).to_bits())),
            click_gain_bits: Arc::new(AtomicU32::new(pct_to_click_gain(click_pct).to_bits())),
            metronome_sound_id: Arc::new(AtomicU8::new(MetronomeSound::Woodblock.as_u8())),
            muted: Arc::new(AtomicBool::new(muted)),
            count_in_enabled: Arc::new(AtomicBool::new(true)),
            riff_click_enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn metronome_sound(&self) -> MetronomeSound {
        MetronomeSound::from_u8(self.metronome_sound_id.load(Ordering::Relaxed))
    }

    pub fn set_metronome_sound(&self, sound: MetronomeSound) {
        self.metronome_sound_id.store(sound.as_u8(), Ordering::Relaxed);
    }

    pub fn set_backing(&self, backing: Arc<Vec<f32>>) {
        if let Ok(mut g) = self.backing.lock() {
            *g = backing;
        }
    }

    pub fn get_backing(&self) -> Arc<Vec<f32>> {
        self.backing.lock().unwrap().clone()
    }

    pub fn set_volume(&self, v: f32) {
        self.volume_bits.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn effective_volume(&self) -> f32 {
        if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
        }
    }

    pub fn set_click_volume_pct(&self, pct: f32) {
        self.click_gain_bits
            .store(pct_to_click_gain(pct).to_bits(), Ordering::Relaxed);
    }

    pub fn effective_click_gain(&self) -> f32 {
        f32::from_bits(self.click_gain_bits.load(Ordering::Relaxed))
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
    MixDecoded {
        slot_key: String,
        mix_mode: String,
        decode_gen: u64,
        backing: Arc<Vec<f32>>,
        peaks: WaveformPeaks,
    },
    MixDecodeError {
        slot_key: String,
        mix_mode: String,
        decode_gen: u64,
        error: String,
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

struct LiveClickOverlays {
    sound: MetronomeSound,
    countin: Option<Vec<f32>>,
    riff: Option<Vec<f32>>,
}

impl LiveClickOverlays {
    fn new(layout: &PreparedSlotLayout) -> Self {
        Self {
            sound: layout.sound,
            countin: None,
            riff: None,
        }
    }

    fn resolve<'a>(
        &'a mut self,
        layout: &'a PreparedSlotLayout,
        want: MetronomeSound,
    ) -> (&'a [f32], &'a [f32]) {
        if want != self.sound {
            let (ci, rf) = crate::rec_audio::render_click_overlays(
                layout.total_frames,
                &layout.countin_times,
                &layout.riff_beat_times,
                want,
            );
            self.countin = Some(ci);
            self.riff = Some(rf);
            self.sound = want;
        }
        (
            self.countin.as_deref().unwrap_or(&layout.countin_overlay),
            self.riff.as_deref().unwrap_or(&layout.riff_overlay),
        )
    }
}

fn terminate_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[derive(Clone)]
pub struct PreviewPlayer {
    state: Arc<Mutex<PreviewState>>,
}

struct PreviewState {
    stop_evt: Option<Arc<AtomicBool>>,
    playing_id: Option<String>,
}

impl PreviewPlayer {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(PreviewState {
                stop_evt: None,
                playing_id: None,
            })),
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
        thread::spawn(move || {
            let node = format!("bias_loop_prev_{}", std::process::id());
            let mut proc = match Command::new("pw-cat")
                .args([
                    "--playback",
                    "--raw",
                    "--format=f32",
                    &format!("--rate={}", SR),
                    "--channels=2",
                    "--latency=20ms",
                    "-P",
                    &format!("node.name={}", node),
                    "-",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(c) => c,
                Err(_) => {
                    clear_playing_id(&state_ref, &item_id);
                    emit(RecEngineEvent::PreviewDone { item_id });
                    return;
                }
            };

            let mut stdin = proc.stdin.take();
            let total_frames = layout.total_frames;
            let mut pos = 0usize;
            let mut byte_buf = Vec::with_capacity(REC_CHUNK_FRAMES * 8);
            let mut last_ui = Instant::now() - Duration::from_secs(1);
            let mut live_clicks = LiveClickOverlays::new(&layout);

            while pos < total_frames && !stop_flag.load(Ordering::Acquire) {
                let backing = live.get_backing();
                let vol = live.effective_volume();
                let click_gain = live.effective_click_gain();
                let use_ci = live.count_in_enabled.load(Ordering::Relaxed);
                let use_rf = live.riff_click_enabled.load(Ordering::Relaxed);
                let (ci_ov, rf_ov) = live_clicks.resolve(&layout, live.metronome_sound());
                let end = (pos + REC_CHUNK_FRAMES).min(total_frames);

                byte_buf.clear();
                for f in pos..end {
                    let o = f * 2;
                    let (mut l, mut r) = if o + 1 < backing.len() {
                        (backing[o] * vol, backing[o + 1] * vol)
                    } else {
                        (0.0, 0.0)
                    };
                    if use_ci && o + 1 < ci_ov.len() {
                        l += ci_ov[o] * click_gain;
                        r += ci_ov[o + 1] * click_gain;
                    }
                    if use_rf && o + 1 < rf_ov.len() {
                        l += rf_ov[o] * click_gain;
                        r += rf_ov[o + 1] * click_gain;
                    }
                    byte_buf.extend_from_slice(&l.clamp(-0.98, 0.98).to_le_bytes());
                    byte_buf.extend_from_slice(&r.clamp(-0.98, 0.98).to_le_bytes());
                }

                if let Some(ref mut s) = stdin {
                    if s.write_all(&byte_buf).is_err() {
                        break;
                    }
                } else {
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
            drop(stdin);
            if stop_flag.load(Ordering::Acquire) {
                terminate_child(&mut proc);
            } else {
                let _ = proc.wait();
            }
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
        thread::spawn(move || {
            let node = format!("bias_loop_prev_{}", std::process::id());
            let mut proc = match Command::new("pw-cat")
                .args([
                    "--playback",
                    "--raw",
                    "--format=f32",
                    &format!("--rate={}", SR),
                    "--channels=2",
                    "--latency=20ms",
                    "-P",
                    &format!("node.name={}", node),
                    "-",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(c) => c,
                Err(_) => {
                    clear_playing_id(&state_ref, &item_id);
                    emit(RecEngineEvent::PreviewDone { item_id });
                    return;
                }
            };

            let mut stdin = proc.stdin.take();
            let n = take_mono.len();
            let mut pos = 0usize;
            let mut byte_buf = Vec::with_capacity(REC_CHUNK_FRAMES * 8);
            let mut last_ui = Instant::now() - Duration::from_secs(1);

            while pos < n && !stop_flag.load(Ordering::Acquire) {
                let backing = if mix_backing { Some(live.get_backing()) } else { None };
                let vol = live.effective_volume() * 0.55;
                let end = (pos + REC_CHUNK_FRAMES).min(n);

                byte_buf.clear();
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
                    byte_buf.extend_from_slice(&l.clamp(-0.98, 0.98).to_le_bytes());
                    byte_buf.extend_from_slice(&r.clamp(-0.98, 0.98).to_le_bytes());
                }

                if let Some(ref mut s) = stdin {
                    if s.write_all(&byte_buf).is_err() {
                        break;
                    }
                } else {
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
            drop(stdin);
            if stop_flag.load(Ordering::Acquire) {
                terminate_child(&mut proc);
            } else {
                let _ = proc.wait();
            }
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

#[derive(Clone)]
pub struct LoopRecorderEngine {
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
}

impl LoopRecorderEngine {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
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

        thread::spawn(move || {
            let slot_key = recording_loop.key.clone();
            let mut error_msg: Option<String> = None;
            let mut linked: Option<(String, String)> = None;
            let mut rec_proc: Option<Child> = None;
            let mut play_proc: Option<Child> = None;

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
                let di_port = find_di_input_port(&override_port)?;
                let pid = std::process::id();
                let rec_node = format!("bias_loop_rec_{}", pid);
                let play_node = format!("bias_loop_play_{}", pid);

                let mut rp = Command::new("pw-cat")
                    .args([
                        "--record",
                        "--raw",
                        "--format=f32",
                        &format!("--rate={}", SR),
                        "--channels=1",
                        "--latency=20ms",
                        "-P",
                        &format!("node.name={} stream.capture.sink=false node.autoconnect=false", rec_node),
                        "-",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("failed to spawn pw-cat --record: {}", e))?;

                let mut rec_stdout = rp
                    .stdout
                    .take()
                    .ok_or_else(|| "pw-cat --record stdout unavailable".to_string())?;
                rec_proc = Some(rp);

                let mut in_port: Option<String> = None;
                let prefix = format!("{}:", rec_node);
                for _ in 0..80 {
                    if stop_flag.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if let Ok(out) = Command::new("pw-link").arg("-i").output() {
                        let text = String::from_utf8_lossy(&out.stdout);
                        if let Some(m) = text.lines().map(|l| l.trim()).find(|p| p.starts_with(&prefix)) {
                            in_port = Some(m.to_string());
                            break;
                        }
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                if stop_flag.load(Ordering::Acquire) {
                    return Ok(());
                }
                let in_port = in_port.ok_or_else(|| "Timed out waiting for PipeWire DI recorder port.".to_string())?;

                let link_status = Command::new("pw-link")
                    .args([&di_port, &in_port])
                    .status()
                    .map_err(|e| format!("failed to run pw-link: {}", e))?;
                if !link_status.success() {
                    return Err(format!("pw-link {} {} failed", di_port, in_port));
                }
                linked = Some((di_port.clone(), in_port.clone()));

                let mut first = [0u8; 4096];
                match rec_stdout.read(&mut first) {
                    Ok(0) | Err(_) => return Ok(()),
                    Ok(_) => {}
                }
                if stop_flag.load(Ordering::Acquire) {
                    return Ok(());
                }

                let mut pp = Command::new("pw-cat")
                    .args([
                        "--playback",
                        "--raw",
                        "--format=f32",
                        &format!("--rate={}", SR),
                        "--channels=2",
                        "--latency=20ms",
                        "-P",
                        &format!("node.name={}", play_node),
                        "-",
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("failed to spawn pw-cat --playback: {}", e))?;

                let mut play_stdin = pp
                    .stdin
                    .take()
                    .ok_or_else(|| "pw-cat --playback stdin unavailable".to_string())?;
                play_proc = Some(pp);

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
                    let mut byte_buf = Vec::with_capacity(REC_CHUNK_FRAMES * 8);
                    let mut live_clicks = LiveClickOverlays::new(&layout_play);
                    while !stop_play.load(Ordering::Acquire) {
                        let backing = live_play.get_backing();
                        let vol = live_play.effective_volume();
                        let click_gain = live_play.effective_click_gain();
                        let use_ci = live_play.count_in_enabled.load(Ordering::Relaxed);
                        let use_rf = live_play.riff_click_enabled.load(Ordering::Relaxed);
                        let (ci_ov, rf_ov) =
                            live_clicks.resolve(&layout_play, live_play.metronome_sound());

                        byte_buf.clear();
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
                                if use_ci && o + 1 < ci_ov.len() {
                                    l += ci_ov[o] * click_gain;
                                    r += ci_ov[o + 1] * click_gain;
                                }
                                if use_rf && o + 1 < rf_ov.len() {
                                    l += rf_ov[o] * click_gain;
                                    r += rf_ov[o + 1] * click_gain;
                                }
                                byte_buf.extend_from_slice(&l.clamp(-0.98, 0.98).to_le_bytes());
                                byte_buf.extend_from_slice(&r.clamp(-0.98, 0.98).to_le_bytes());
                            }
                            pos = (pos + take) % total_frames;
                            written += take;
                        }
                        if play_stdin.write_all(&byte_buf).is_err() {
                            break;
                        }
                    }
                    drop(play_stdin);
                });

                let total_frames = layout.total_frames;
                let entry_frame = layout.entry_frame.min(total_frames.saturating_sub(1));
                let mut read_buf = vec![0u8; REC_CHUNK_FRAMES * 4];
                let mut leftover = Vec::<u8>::with_capacity(4);
                let mut loop_buf = Vec::<f32>::with_capacity(total_frames + REC_CHUNK_FRAMES);
                let mut loop_num = 1usize;
                let mut last_ui = Instant::now() - Duration::from_secs(1);

                while !stop_flag.load(Ordering::Acquire) {
                    let n = match rec_stdout.read(&mut read_buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(_) => break,
                    };
                    leftover.extend_from_slice(&read_buf[..n]);
                    let usable = (leftover.len() / 4) * 4;
                    if usable == 0 {
                        continue;
                    }
                    let mut samples = Vec::with_capacity(usable / 4);
                    let mut i = 0usize;
                    while i < usable {
                        samples.push(f32::from_le_bytes([
                            leftover[i],
                            leftover[i + 1],
                            leftover[i + 2],
                            leftover[i + 3],
                        ]));
                        i += 4;
                    }
                    leftover.drain(..usable);

                    if last_ui.elapsed() >= Duration::from_millis(45) {
                        last_ui = Instant::now();
                        let mut pk = 0.0f64;
                        let mut sq = 0.0f64;
                        for &s in &samples {
                            let d = s as f64;
                            let a = d.abs();
                            if a > pk {
                                pk = a;
                            }
                            sq += d * d;
                        }
                        let rms = if !samples.is_empty() {
                            (sq / samples.len() as f64 + 1e-12).sqrt()
                        } else {
                            1e-12
                        };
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
                if let Some(ref mut pp) = play_proc {
                    terminate_child(pp);
                }
                let _ = play_handle.join();
                Ok(())
            })();

            if let Err(e) = res {
                error_msg = Some(e);
            }

            // Always unlink PipeWire port and clean up child processes
            if let Some((src, dst)) = linked.take() {
                let _ = Command::new("pw-link").args(["-d", &src, &dst]).status();
            }
            if let Some(ref mut pp) = play_proc {
                terminate_child(pp);
            }
            if let Some(ref mut rp) = rec_proc {
                terminate_child(rp);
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

    #[test]
    fn test_click_volume_scaling_and_mute() {
        assert!((pct_to_click_gain(0.0) - 0.0).abs() < 1e-6);
        assert!((pct_to_click_gain(50.0) - 3.0).abs() < 1e-6);
        assert!((pct_to_click_gain(100.0) - 6.0).abs() < 1e-6);

        let live = LiveMixParams::new(Arc::new(Vec::new()), 0.5, 60.0, false);
        assert!((live.effective_click_gain() - 3.6).abs() < 1e-5);
        live.set_click_volume_pct(100.0);
        assert!((live.effective_click_gain() - 6.0).abs() < 1e-5);
        live.muted.store(true, Ordering::Relaxed);
        assert_eq!(live.effective_volume(), 0.0);
        assert!((live.effective_click_gain() - 6.0).abs() < 1e-5);
        live.set_click_volume_pct(0.0);
        assert_eq!(live.effective_click_gain(), 0.0);
        live.set_click_volume_pct(100.0);
        live.muted.store(false, Ordering::Relaxed);
        assert!((live.effective_volume() - 0.5).abs() < 1e-5);
        assert!((live.effective_click_gain() - 6.0).abs() < 1e-5);

        // Shared metronome sound preset across clones
        let live_clone = live.clone();
        assert_eq!(live.metronome_sound(), crate::rec_audio::MetronomeSound::Woodblock);
        live_clone.set_metronome_sound(crate::rec_audio::MetronomeSound::Cowbell);
        assert_eq!(live.metronome_sound(), crate::rec_audio::MetronomeSound::Cowbell);
    }

    #[test]
    fn test_live_click_overlays_switches_sound_in_place() {
        let layout = crate::rec_audio::prepare_slot_timing(
            SR as usize * 4,
            0.5,
            120.0,
            4,
            MetronomeSound::Woodblock,
        );
        let mut live_clicks = LiveClickOverlays::new(&layout);
        let (wb_ci, wb_rf) = live_clicks.resolve(&layout, MetronomeSound::Woodblock);
        let wb_ci = wb_ci.to_vec();
        let wb_rf = wb_rf.to_vec();
        assert_eq!(wb_ci.len(), layout.total_frames * 2);
        assert_eq!(wb_rf.len(), layout.total_frames * 2);

        let (dg_ci, dg_rf) = live_clicks.resolve(&layout, MetronomeSound::Digital);
        let dg_ci = dg_ci.to_vec();
        let dg_rf = dg_rf.to_vec();
        assert_eq!(dg_ci.len(), layout.total_frames * 2);
        assert_eq!(dg_rf.len(), layout.total_frames * 2);
        assert_ne!(wb_ci, dg_ci);
        assert_ne!(wb_rf, dg_rf);

        let (cb_ci, cb_rf) = live_clicks.resolve(&layout, MetronomeSound::Cowbell);
        assert_eq!(cb_ci.len(), layout.total_frames * 2);
        assert_eq!(cb_rf.len(), layout.total_frames * 2);
        assert_ne!(dg_ci, cb_ci);
        assert_ne!(dg_rf, cb_rf);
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
        tx.send(("scene_01".to_string(), vec![0.1; 8], 0.5)).unwrap();
        tx.send(("scene_01".to_string(), vec![0.2; 8], 0.5)).unwrap();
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

        assert_eq!(outcomes, SaveOutcomes { saved: 2, failed: 0 });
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
        tx.send(("scene_01".to_string(), vec![0.1; 8], 0.5)).unwrap();
        tx.send(("scene_01".to_string(), vec![0.2; 8], 0.5)).unwrap();
        drop(tx);

        let mut events = Vec::new();
        let outcomes = run_take_saver(
            rx,
            |_sk, _mono, _offset| Err("disk full".to_string()),
            |ev| events.push(ev),
        );

        assert_eq!(outcomes, SaveOutcomes { saved: 0, failed: 2 });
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
        tx.send(("scene_01".to_string(), vec![0.1; 8], 0.5)).unwrap();
        tx.send(("scene_01".to_string(), vec![0.2; 8], 0.5)).unwrap();
        tx.send(("scene_01".to_string(), vec![0.3; 8], 0.5)).unwrap();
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

        assert_eq!(outcomes, SaveOutcomes { saved: 2, failed: 1 });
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
        enqueue_take(&tx, ("scene_01".to_string(), vec![0.1; 4], 0.5), &mut dropped);
        enqueue_take(&tx, ("scene_01".to_string(), vec![0.2; 4], 0.5), &mut dropped);
        assert_eq!(dropped, 2);

        let merged = merge_dropped_saves(SaveOutcomes { saved: 1, failed: 1 }, dropped);
        assert_eq!(merged, SaveOutcomes { saved: 1, failed: 3 });

        assert_eq!(
            format_failed_saves_suffix(2, Some("disk full")),
            " · 2 saves failed: disk full"
        );
        assert_eq!(format_failed_saves_suffix(1, None), " · 1 save failed");
        assert_eq!(format_failed_saves_suffix(0, Some("disk full")), "");
    }
}
