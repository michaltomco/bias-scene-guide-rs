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

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TakeStats {
    pub duration: f64,
    pub peak_dbfs: f64,
    pub act_rms_dbfs: f64,
    pub clips: usize,
}

#[derive(Clone, Debug)]
pub struct PreparedSlotLayout {
    pub prefix_frames: usize,
    pub total_frames: usize,
    pub entry_frame: usize,
    pub entry_s: f64,
    pub orig_entry_s: f64,
    pub prefix_s: f64,
    pub total_s: f64,
    pub count_in_mode: CountInMode,
    pub countin_times: Vec<f64>,
    pub riff_beat_times: Vec<f64>,
}

fn load_mono_f32(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read f32 {}: {}", path.display(), e))?;
    let n = bytes.len() / 4;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let b = i * 4;
        out.push(f32::from_le_bytes([
            bytes[b],
            bytes[b + 1],
            bytes[b + 2],
            bytes[b + 3],
        ]));
    }
    Ok(out)
}

fn compute_take_stats(mono: &[f32]) -> TakeStats {
    if mono.is_empty() {
        return TakeStats {
            duration: 0.0,
            peak_dbfs: -99.0,
            act_rms_dbfs: -99.0,
            clips: 0,
        };
    }
    let mut max_abs = 0.0f64;
    let mut clips = 0usize;
    for &s in mono {
        let a = (s as f64).abs();
        if a > max_abs {
            max_abs = a;
        }
        if a >= 0.999 {
            clips += 1;
        }
    }
    let peak_dbfs = 20.0 * (max_abs + 1e-12).log10();

    let win = (0.1 * SR as f64) as usize;
    let hop = win / 2;
    let mut rms_sum = 0.0f64;
    let mut rms_cnt = 0usize;
    let mut i = 0usize;
    while i < mono.len().saturating_sub(win).max(1) {
        let end = (i + win).min(mono.len());
        if end > i {
            let mut sq = 0.0f64;
            for &s in &mono[i..end] {
                let d = s as f64;
                sq += d * d;
            }
            let r = (sq / (end - i) as f64 + 1e-12).sqrt();
            if 20.0 * r.log10() > -55.0 {
                rms_sum += r;
                rms_cnt += 1;
            }
        }
        i += hop.max(1);
    }
    let act_rms_dbfs = if rms_cnt > 0 {
        20.0 * ((rms_sum / rms_cnt as f64) + 1e-12).log10()
    } else {
        -99.0
    };
    let round1 = |v: f64| (v * 10.0).round() / 10.0;
    let round3 = |v: f64| (v * 1000.0).round() / 1000.0;
    TakeStats {
        duration: round3(mono.len() as f64 / SR as f64),
        peak_dbfs: round1(peak_dbfs),
        act_rms_dbfs: round1(act_rms_dbfs),
        clips,
    }
}

pub(crate) fn save_mono_f32_and_wav(
    f32_path: &Path,
    wav_path: &Path,
    mono: &[f32],
) -> Result<TakeStats, String> {
    if let Some(parent) = f32_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }
    if let Some(parent) = wav_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }

    let tmp_f32 = f32_path.with_extension("f32.tmp");
    {
        let mut buf = Vec::with_capacity(mono.len() * 4);
        for &s in mono {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        fs::write(&tmp_f32, &buf).map_err(|e| format!("write {}: {}", tmp_f32.display(), e))?;
    }
    crate::util::atomic_replace_file(&tmp_f32, f32_path)
        .map_err(|e| format!("rename {}: {}", f32_path.display(), e))?;

    let tmp_wav = wav_path.with_extension("wav.tmp");
    let wav_bytes = audio_codec::encode_wav_mono_f32(mono, SR);
    fs::write(&tmp_wav, &wav_bytes).map_err(|e| format!("write {}: {}", tmp_wav.display(), e))?;
    crate::util::atomic_replace_file(&tmp_wav, wav_path)
        .map_err(|e| format!("rename {}: {}", wav_path.display(), e))?;

    Ok(compute_take_stats(mono))
}

pub(crate) fn detect_entry_and_bpm(stereo_interleaved: &[f32]) -> (f64, f64) {
    let n_frames = stereo_interleaved.len() / 2;
    let hop = 240usize; // 5 ms
    let n_hops = n_frames / hop;
    if n_hops < 200 {
        return (0.0, DEFAULT_TEMPO);
    }
    let mut mono = Vec::with_capacity(n_hops * hop);
    for i in 0..(n_hops * hop) {
        mono.push(0.5 * (stereo_interleaved[i * 2] + stereo_interleaved[i * 2 + 1]));
    }
    let mut env = vec![0.0f32; n_hops];
    let mut max_env = 0.0f32;
    for (h, env_slot) in env.iter_mut().enumerate().take(n_hops) {
        let base = h * hop;
        let mut sq = 0.0f32;
        for &s in &mono[base..base + hop] {
            sq += s * s;
        }
        let r = (sq / hop as f32).sqrt();
        *env_slot = r;
        if r > max_env {
            max_env = r;
        }
    }
    let thr = 0.15 * if max_env > 0.0 { max_env } else { 1.0 };
    let entry_s = env
        .iter()
        .position(|&v| v > thr)
        .map(|idx| (idx * hop) as f64 / SR as f64)
        .unwrap_or(0.0);

    let mut att = vec![0.0f32; n_hops];
    let mut prev = mono[0];
    for (h, att_slot) in att.iter_mut().enumerate().take(n_hops) {
        let base = h * hop;
        let mut sq = 0.0f32;
        for &s in &mono[base..base + hop] {
            let d = s - prev;
            prev = s;
            sq += d * d;
        }
        *att_slot = (sq / hop as f32).sqrt();
    }
    let mut da = Vec::with_capacity(n_hops.saturating_sub(1));
    for h in 1..n_hops {
        da.push((att[h] - att[h - 1]).max(0.0));
    }
    let start_h = (((entry_s + 0.2) * SR as f64) / hop as f64) as usize;
    let start_h = start_h.min(da.len().saturating_sub(1));
    let seg = &da[start_h..];
    if seg.len() < ((2.0 * SR as f64) / hop as f64) as usize {
        return (((entry_s * 1000.0).round() / 1000.0), DEFAULT_TEMPO);
    }
    let lo = ((0.35 * SR as f64) / hop as f64) as usize;
    let hi = (((0.85 * SR as f64) / hop as f64) as usize).min(seg.len().saturating_sub(1));
    if hi <= lo {
        return (((entry_s * 1000.0).round() / 1000.0), DEFAULT_TEMPO);
    }
    let mut best_lag = lo;
    let mut best_ac = f32::NEG_INFINITY;
    for lag in lo..hi {
        let mut sum = 0.0f32;
        let limit = seg.len() - lag;
        for i in 0..limit {
            sum += seg[i] * seg[i + lag];
        }
        if sum > best_ac {
            best_ac = sum;
            best_lag = lag;
        }
    }
    let bpm = (60.0 / ((best_lag * hop) as f64 / SR as f64) * 10.0).round() / 10.0;
    (((entry_s * 1000.0).round() / 1000.0), normalize_tempo(bpm))
}

struct SlotTimingInput<'a> {
    raw_frames: usize,
    orig_entry_s: f64,
    bpm: f64,
    count_in_beats: usize,
    sound: MetronomeSound,
    song_start_s: Option<f64>,
    tab_timing: &'a TabTimingMap,
    silent_count_in: bool,
}

fn prepare_slot_timing(input: SlotTimingInput<'_>) -> PreparedSlotLayout {
    let SlotTimingInput {
        raw_frames,
        orig_entry_s,
        bpm,
        count_in_beats,
        sound,
        song_start_s,
        tab_timing,
        silent_count_in,
    } = input;
    let orig_entry_s = orig_entry_s.max(0.0);
    let max_click_len = crate::click_audio::make_click(sound, true, 1.0)
        .len()
        .max(crate::click_audio::make_click(sound, false, 1.0).len());

    let (prefix_frames, total_frames, entry_frame, countin_times, count_in_mode, beat_s) =
        if count_in_beats > 0 {
            let (source, target_s) = match song_start_s {
                Some(ss)
                    if !tab_timing.slots().is_empty()
                        && (normalize_tempo(bpm) - tab_timing.tempo_at(ss + orig_entry_s))
                            .abs()
                            < 0.5 =>
                {
                    (BeatSource::from_timing(tab_timing, bpm), ss + orig_entry_s)
                }
                _ => (BeatSource::common_time(bpm), orig_entry_s),
            };
            let plan = source.plan(
                target_s,
                orig_entry_s,
                silent_count_in,
                1.0,
                Some(count_in_beats),
            );
            let orig_entry_frame = (orig_entry_s * SR as f64).round() as usize;
            let prefix_frames = plan.total_frames.saturating_sub(orig_entry_frame);
            let total_frames = raw_frames.saturating_add(prefix_frames).max(1);
            let entry_frame = orig_entry_frame
                .saturating_add(prefix_frames)
                .min(total_frames - 1);
            let count_in_start_frame = entry_frame.saturating_sub(plan.total_frames);
            let countin_times = plan
                .beat_frames
                .iter()
                .filter_map(|&bf| {
                    let f = count_in_start_frame.saturating_add(bf);
                    (f < total_frames).then_some(f as f64 / SR as f64)
                })
                .collect();
            let beat_s = plan.duration_song_s / plan.beats.len() as f64;
            (
                prefix_frames,
                total_frames,
                entry_frame,
                countin_times,
                plan.mode,
                beat_s,
            )
        } else {
            let total_frames = raw_frames.max(1);
            let entry_frame = ((orig_entry_s * SR as f64).round() as usize).min(total_frames - 1);
            let beat_s = 60.0 / normalize_tempo(bpm);
            (
                0,
                total_frames,
                entry_frame,
                Vec::new(),
                CountInMode::PreRoll,
                beat_s,
            )
        };

    let entry_s = entry_frame as f64 / SR as f64;
    let prefix_s = prefix_frames as f64 / SR as f64;
    let total_s = total_frames as f64 / SR as f64;

    let mut riff_beat_times = Vec::new();
    let mut k = 0usize;
    loop {
        let ts = entry_s + k as f64 * beat_s;
        let idx = (ts * SR as f64).round() as usize;
        if idx + max_click_len >= total_frames {
            break;
        }
        riff_beat_times.push(ts);
        k += 1;
    }

    PreparedSlotLayout {
        prefix_frames,
        total_frames,
        entry_frame,
        entry_s,
        orig_entry_s,
        prefix_s,
        total_s,
        count_in_mode,
        countin_times,
        riff_beat_times,
    }
}

fn backing_sample(
    backing: &[f32],
    frame: usize,
    vol: f32,
    use_ci: bool,
    layout: &PreparedSlotLayout,
) -> (f32, f32) {
    if use_ci && layout.count_in_mode == CountInMode::Silent && frame < layout.entry_frame {
        return (0.0, 0.0);
    }
    let o = frame * 2;
    if o + 1 < backing.len() {
        (backing[o] * vol, backing[o + 1] * vol)
    } else {
        (0.0, 0.0)
    }
}

fn pad_backing_with_prefix(
    raw_stereo: &[f32],
    prefix_frames: usize,
    total_frames: usize,
) -> Vec<f32> {
    let mut out = vec![0.0f32; total_frames * 2];
    let dst_start = prefix_frames.min(total_frames) * 2;
    let max_copy = out.len().saturating_sub(dst_start);
    let copy_len = raw_stereo.len().min(max_copy);
    out[dst_start..dst_start + copy_len].copy_from_slice(&raw_stereo[..copy_len]);
    out
}

#[derive(Clone)]
struct LiveMixParams {
    backing: Arc<Mutex<Arc<Vec<f32>>>>,
    settings: Arc<AudioMixSettings>,
    count_in_enabled: Arc<AtomicBool>,
    riff_click_enabled: Arc<AtomicBool>,
}

impl LiveMixParams {
    fn new(initial_backing: Arc<Vec<f32>>, settings: Arc<AudioMixSettings>) -> Self {
        Self {
            backing: Arc::new(Mutex::new(initial_backing)),
            settings,
            count_in_enabled: Arc::new(AtomicBool::new(true)),
            riff_click_enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn set_backing(&self, backing: Arc<Vec<f32>>) {
        if let Ok(mut g) = self.backing.lock() {
            *g = backing;
        }
    }

    fn get_backing(&self) -> Arc<Vec<f32>> {
        self.backing.lock().unwrap().clone()
    }
}

fn format_recording_stopped_status(saved: usize, failed: usize, error: Option<&str>) -> String {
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

fn format_failed_saves_suffix(failed: usize, last_error: Option<&str>) -> String {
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
    mut on_saved: impl FnMut(i32, usize),
    mut on_failed: impl FnMut(String, usize),
) -> SaveOutcomes {
    let mut outcomes = SaveOutcomes::default();
    while let Ok((sk, mono, offset_s)) = save_rx.recv() {
        match save_fn(&sk, &mono, offset_s) {
            Ok(take) => {
                outcomes.saved += 1;
                on_saved(take.num, outcomes.saved);
            }
            Err(error) => {
                eprintln!("Failed to save take: {}", error);
                outcomes.failed += 1;
                on_failed(error, outcomes.failed);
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

struct TakePreviewRequest {
    item_id: String,
    take_mono: Arc<Vec<f32>>,
    backing_offset_frame: usize,
    mix_backing: bool,
    live: LiveMixParams,
    total_s: f64,
    tx: mpsc::Sender<RecCommand>,
}

struct PreviewState {
    stop_evt: Option<Arc<AtomicBool>>,
    playing_id: Option<String>,
}

#[derive(Clone)]
struct PreviewPlayer {
    state: Arc<Mutex<PreviewState>>,
    playback: Arc<dyn AudioPlayback>,
}

impl PreviewPlayer {
    fn with_audio_io(playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            state: Arc::new(Mutex::new(PreviewState {
                stop_evt: None,
                playing_id: None,
            })),
            playback,
        }
    }

    fn playing_id(&self) -> Option<String> {
        self.state.lock().unwrap().playing_id.clone()
    }

    fn stop(&self) {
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

    fn play_backing_live(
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

    fn play_take_live(&self, req: TakePreviewRequest) {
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
struct LoopRecorderEngine {
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    dry_hub: DryDiHub,
    playback: Arc<dyn AudioPlayback>,
}

impl LoopRecorderEngine {
    fn with_dry_hub(dry_hub: DryDiHub, playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            dry_hub,
            playback,
        }
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
    }

    fn start(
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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PreparedCacheKey {
    loop_key: String,
    mix_mode: String,
    recording_start_bits: u64,
    bpm_bits: u64,
    count_in_beats: usize,
    silent_count_in: bool,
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

struct ControllerWorker {
    cmd_tx: mpsc::Sender<RecCommand>,
    recorder: LoopRecorderEngine,
    preview: PreviewPlayer,
    live: LiveMixParams,
    audio_settings: Arc<AudioMixSettings>,
    audio_codec: Arc<dyn AudioCodec>,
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
    take_preview_gen: u64,
    pending_take_id: Option<String>,
    is_decoding: bool,
    mix_backing_preview: bool,
    status_text: String,
    failed_saves: usize,
    last_save_error: Option<String>,
    fallback_bpm: f64,
    tab_timing: TabTimingMap,
    silent_count_in: bool,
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

    fn handle_command(&mut self, cmd: RecCommand) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_codec::FakeAudioCodec;
    use crate::audio_io::CaptureSource;
    use crate::audio_io::FakeAudioIo;
    use crate::song_catalog::Marker;
    use std::f32::consts::PI;
    use std::sync::atomic::AtomicUsize;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "maple-rec-ctrl-{}-{nanos}-{label}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("mkdir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_sine_stereo(secs: f64, freq_hz: f32) -> Vec<f32> {
        let frames = (secs * SR as f64).round() as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / SR as f32;
            let v = (2.0 * PI * freq_hz * t).sin() * 0.6;
            samples.push(v);
            samples.push(v);
        }
        samples
    }

    fn read_f32_le_file(path: &Path) -> Vec<f32> {
        let bytes = fs::read(path).expect("read take f32 file");
        assert_eq!(bytes.len() % 4, 0, "f32 file length must be multiple of 4");
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect()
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

    fn sample_seed(dir: &Path) -> RecordingSeedInput {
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
            tab_timing: Default::default(),
            loop_range: None,
            max_scenes: Some(4),
            explicit_dir: Some(dir.to_path_buf()),
        }
    }

    fn setup_controller(
        dir: &Path,
        slug: &str,
        duration_s: f64,
        markers: Vec<Marker>,
        mix_modes: &[(&str, f32)],
    ) -> (RecordingController, Arc<FakeAudioIo>, Arc<AudioMixSettings>) {
        let codec = FakeAudioCodec::new();
        let mut mix_paths = BTreeMap::new();
        for &(mode, freq) in mix_modes {
            let p = dir.join(format!("{mode}.flac"));
            fs::write(&p, b"fake").expect("write fake flac");
            codec.insert_stereo_track(&p, make_sine_stereo(duration_s, freq), SR);
            mix_paths.insert(mode.to_string(), p);
        }
        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let settings = Arc::new(AudioMixSettings::default());
        let ctrl = RecordingController::with_audio_io_and_codec(
            fake_io.clone(),
            fake_io.clone(),
            settings.clone(),
            None,
            Arc::new(codec),
        );
        ctrl.open_song(OpenSongRecordingRequest {
            seed: RecordingSeedInput {
                slug: slug.to_string(),
                duration_s,
                markers,
                tab_timing: Default::default(),
                loop_range: None,
                max_scenes: Some(4),
                explicit_dir: Some(dir.to_path_buf()),
            },
            mix_paths,
            mix_mode: mix_modes[0].0.to_string(),
        })
        .expect("open song");
        (ctrl, fake_io, settings)
    }

    struct GatedCodec {
        inner: FakeAudioCodec,
        gate_path: PathBuf,
        entered_tx: Mutex<Option<mpsc::Sender<()>>>,
        release_rx: Mutex<Option<mpsc::Receiver<()>>>,
    }

    impl AudioCodec for GatedCodec {
        fn probe_duration_s(&self, path: &Path) -> Result<f64, String> {
            self.inner.probe_duration_s(path)
        }

        fn decode_window_stereo_f32(
            &self,
            path: &Path,
            start_s: f64,
            duration_s: f64,
        ) -> Result<Vec<f32>, String> {
            if path == self.gate_path {
                if let Some(tx) = self.entered_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = self.release_rx.lock().unwrap().take() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
            }
            self.inner
                .decode_window_stereo_f32(path, start_s, duration_s)
        }

        fn open_stream(
            &self,
            spec: &AudioDecodeSpec,
        ) -> Result<Box<dyn audio_codec::PcmStream>, String> {
            self.inner.open_stream(spec)
        }

        fn compute_waveform_peaks(
            &self,
            path: &Path,
            duration_hint_s: f64,
            bins: usize,
        ) -> Result<WaveformPeaks, String> {
            self.inner
                .compute_waveform_peaks(path, duration_hint_s, bins)
        }
    }

    #[test]
    fn test_prefix_padding_timing() {
        // At 120 BPM (0.5s/beat), 4 beats need 2.0s Count-In; Recording Start at 0.5s requires exact 1.5s prefix
        let raw_frames = SR as usize * 10;
        let layout = prepare_slot_timing(SlotTimingInput {
            raw_frames,
            orig_entry_s: 0.5,
            bpm: 120.0,
            count_in_beats: 4,
            sound: MetronomeSound::Woodblock,
            song_start_s: None,
            tab_timing: &TabTimingMap::default(),
            silent_count_in: false,
        });
        assert_eq!(layout.prefix_frames, (1.5 * SR as f64).round() as usize);
        assert!((layout.prefix_s - 1.5).abs() < 1e-9);
        assert_eq!(layout.countin_times.len(), 4);
        assert_eq!(layout.total_frames, raw_frames + layout.prefix_frames);
        let raw = vec![0.25f32; raw_frames * 2];
        let padded = pad_backing_with_prefix(&raw, layout.prefix_frames, layout.total_frames);
        assert_eq!(padded.len(), layout.total_frames * 2);
        assert_eq!(padded[0], 0.0);
        assert!((padded[layout.prefix_frames * 2] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_prepare_slot_timing_uses_tabs_meter_with_count_in_override() {
        let timing = crate::tab_timing::test_timing(0.0, &[(1, 4, 4), (2, 6, 8), (3, 4, 4)]);
        // Bar 2 starts at 2.0s in 6/8 at 120 BPM -> eighth-note interval = 0.25s.
        let layout = prepare_slot_timing(SlotTimingInput {
            raw_frames: SR as usize * 6,
            orig_entry_s: 2.0,
            bpm: 120.0,
            count_in_beats: 4,
            sound: MetronomeSound::Woodblock,
            song_start_s: Some(0.0),
            tab_timing: &timing,
            silent_count_in: false,
        });
        assert_eq!(layout.countin_times.len(), 4);
        assert_eq!(layout.count_in_mode, CountInMode::PreRoll);
        assert_eq!(layout.prefix_frames, 0);
        assert!((layout.countin_times[1] - layout.countin_times[0] - 0.25).abs() < 1e-6);
        assert!((layout.riff_beat_times[1] - layout.riff_beat_times[0] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_prepare_slot_timing_preroll_and_silent_modes() {
        let raw_frames = SR as usize * 6;
        // PreRoll when orig_entry_s (2.0s) >= count-in duration (2.0s at 120 BPM, 4 beats)
        let preroll = prepare_slot_timing(SlotTimingInput {
            raw_frames,
            orig_entry_s: 2.0,
            bpm: 120.0,
            count_in_beats: 4,
            sound: MetronomeSound::Woodblock,
            song_start_s: None,
            tab_timing: &TabTimingMap::default(),
            silent_count_in: false,
        });
        assert_eq!(preroll.count_in_mode, CountInMode::PreRoll);
        assert_eq!(preroll.prefix_frames, 0);
        let backing = vec![0.4f32; preroll.total_frames * 2];
        assert_eq!(backing_sample(&backing, 0, 1.0, true, &preroll), (0.4, 0.4));

        // Automatic Silent fallback when orig_entry_s (0.5s) < count-in duration (2.0s)
        let fallback = prepare_slot_timing(SlotTimingInput {
            raw_frames,
            orig_entry_s: 0.5,
            bpm: 120.0,
            count_in_beats: 4,
            sound: MetronomeSound::Woodblock,
            song_start_s: None,
            tab_timing: &TabTimingMap::default(),
            silent_count_in: false,
        });
        assert_eq!(fallback.count_in_mode, CountInMode::Silent);
        assert_eq!(
            backing_sample(&backing, 0, 1.0, true, &fallback),
            (0.0, 0.0)
        );
        assert_eq!(
            backing_sample(&backing, fallback.entry_frame, 1.0, true, &fallback),
            (0.4, 0.4)
        );
        // Explicit silent_count_in = true mutes backing before entry_frame even with enough lead-in
        let explicit_silent = prepare_slot_timing(SlotTimingInput {
            raw_frames,
            orig_entry_s: 2.0,
            bpm: 120.0,
            count_in_beats: 4,
            sound: MetronomeSound::Woodblock,
            song_start_s: None,
            tab_timing: &TabTimingMap::default(),
            silent_count_in: true,
        });
        assert_eq!(explicit_silent.count_in_mode, CountInMode::Silent);
        assert_eq!(
            backing_sample(&backing, 0, 1.0, true, &explicit_silent),
            (0.0, 0.0)
        );
        assert_eq!(
            backing_sample(
                &backing,
                explicit_silent.entry_frame,
                1.0,
                true,
                &explicit_silent
            ),
            (0.4, 0.4)
        );
        // Clicks remain audible during Silent Count-In
        let mut clicks = LiveClickPlayer::new(&explicit_silent);
        let has_click = (0..explicit_silent.entry_frame).any(|f| {
            clicks
                .next_sample(f, MetronomeSound::Woodblock, true, false, 1.0)
                .abs()
                > 0.01
        });
        assert!(has_click);
    }

    #[test]
    fn test_prepare_slot_timing_manual_bpm_overrides_tab_tempo() {
        let timing = crate::tab_timing::test_timing(0.0, &[(1, 4, 4), (2, 6, 8), (3, 4, 4)]);
        // Tab tempo at 2.0s is 120 BPM (6/8 -> 0.25s). Manual BPM 90 overrides to common-time 60/90s.
        let layout = prepare_slot_timing(SlotTimingInput {
            raw_frames: SR as usize * 6,
            orig_entry_s: 2.0,
            bpm: 90.0,
            count_in_beats: 4,
            sound: MetronomeSound::Woodblock,
            song_start_s: Some(0.0),
            tab_timing: &timing,
            silent_count_in: false,
        });
        assert_eq!(layout.countin_times.len(), 4);
        assert!((layout.countin_times[1] - layout.countin_times[0] - (60.0 / 90.0)).abs() < 1e-4);
    }

    #[test]
    fn test_save_and_load_wav_roundtrip_and_stats() {
        let dir = TempDirGuard::new("wav_roundtrip");
        let f32_p = dir.path().join("take.f32");
        let wav_p = dir.path().join("take.wav");
        let mut mono = Vec::with_capacity(SR as usize);
        for i in 0..SR as usize {
            let t = i as f32 / SR as f32;
            mono.push(0.5 * (2.0 * PI * 110.0 * t).sin());
        }
        mono[100] = 1.0; // 1 clip
        let stats = save_mono_f32_and_wav(&f32_p, &wav_p, &mono).expect("save");
        assert!((stats.duration - 1.0).abs() < 0.002);
        assert!(stats.peak_dbfs > -0.2);
        assert!(stats.act_rms_dbfs > -10.0 && stats.act_rms_dbfs < -7.0);
        assert_eq!(stats.clips, 1);

        let loaded_f32 = load_mono_f32(&f32_p).expect("load f32");
        assert_eq!(loaded_f32.len(), mono.len());
        let loaded_wav = audio_codec::decode_wav_stereo_f32(&wav_p).expect("load wav");
        assert_eq!(loaded_wav.len(), mono.len() * 2);
        assert!((loaded_wav[1000 * 2] - mono[1000]).abs() < 1e-3);
    }

    #[test]
    fn test_detect_entry_and_bpm() {
        let total = SR as usize * 8;
        let mut stereo = vec![0.0f32; total * 2];
        for beat in 0..12 {
            let start = SR as usize + beat * (SR as usize / 2);
            for j in 0..1200 {
                if start + j < total {
                    let v = 0.8
                        * (-(j as f32) / 200.0).exp()
                        * (2.0 * PI * 220.0 * j as f32 / SR as f32).sin();
                    stereo[(start + j) * 2] = v;
                    stereo[(start + j) * 2 + 1] = v;
                }
            }
        }
        let (entry_s, bpm) = detect_entry_and_bpm(&stereo);
        assert!((entry_s - 1.0).abs() < 0.08, "entry_s={}", entry_s);
        assert!((bpm - 120.0).abs() < 4.0, "bpm={}", bpm);
    }

    #[test]
    fn test_live_click_player_switches_sound_in_place() {
        let layout = prepare_slot_timing(SlotTimingInput {
            raw_frames: SR as usize * 4,
            orig_entry_s: 0.5,
            bpm: 120.0,
            count_in_beats: 4,
            sound: MetronomeSound::Woodblock,
            song_start_s: None,
            tab_timing: &TabTimingMap::default(),
            silent_count_in: false,
        });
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
    fn test_format_recording_stopped_status_and_saver_outcomes() {
        assert_eq!(
            format_recording_stopped_status(0, 0, None),
            "Stopped (0 completed takes saved)."
        );
        assert_eq!(
            format_recording_stopped_status(1, 0, None),
            "Stopped (1 completed take saved)."
        );
        assert_eq!(
            format_recording_stopped_status(0, 1, None),
            "Stopped (0 saved; 1 take failed to save)."
        );
        assert_eq!(
            format_recording_stopped_status(2, 1, None),
            "Stopped (2 completed takes saved; 1 failed to save)."
        );
        assert_eq!(
            format_recording_stopped_status(1, 2, Some("port gone")),
            "Error: port gone (1 saved, 2 failed to save)"
        );

        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut dropped = 0usize;
        enqueue_take(
            &tx,
            ("scene_01".to_string(), vec![0.1; 4], 0.5),
            &mut dropped,
        );
        assert_eq!(dropped, 1);
        assert_eq!(
            merge_dropped_saves(
                SaveOutcomes {
                    saved: 1,
                    failed: 0
                },
                dropped
            ),
            SaveOutcomes {
                saved: 1,
                failed: 1
            }
        );
        assert_eq!(
            format_failed_saves_suffix(2, Some("disk full")),
            " · 2 saves failed: disk full"
        );
        assert_eq!(format_failed_saves_suffix(0, Some("disk full")), "");
    }

    #[test]
    fn open_song_decodes_off_thread_delivers_padded_peaks_and_swaps_sound() {
        let dir = TempDirGuard::new("open-decode");
        let (ctrl, fake_io, settings) = setup_controller(
            dir.path(),
            "test-song",
            12.0,
            vec![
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
            &[("full", 110.0), ("no_bass", 220.0)],
        );
        assert_eq!(ctrl.snapshot().loops.len(), 2);

        wait_for(3_000, || ctrl.snapshot().padded_peaks.is_some());
        let peaks = ctrl.snapshot().padded_peaks.expect("padded peaks");
        assert_eq!(peaks.peaks.len(), RECORDING_WAVEFORM_BINS);
        assert!(
            peaks.peaks[0] < 1e-4,
            "expected silent prefix peak at bin 0"
        );
        assert!(peaks.peaks.iter().any(|&p| p > 0.5));

        // Live Count-In sound swap updates AudioMixSettings directly with no overlay rebuild.
        ctrl.set_metronome_sound(MetronomeSound::Cowbell);
        wait_for(2_000, || {
            settings.metronome_sound() == MetronomeSound::Cowbell
        });

        // Backing preview streams frames into FakeAudioIo.
        ctrl.start_backing_preview().expect("start backing preview");
        wait_for(2_000, || !fake_io.playback_frames().is_empty());
        ctrl.stop_preview();

        ctrl.shutdown();
    }

    #[test]
    fn e2e_recording_loop_edits_and_scene_grouping_persist_metronome_json() {
        let dir = TempDirGuard::new("loop-edits-grouping");
        let (ctrl, _io, _settings) = setup_controller(
            dir.path(),
            "edit-song",
            20.0,
            vec![
                Marker {
                    time: 0.0,
                    scene: 1,
                    label: "Intro".to_string(),
                },
                Marker {
                    time: 5.0,
                    scene: 2,
                    label: "Verse".to_string(),
                },
            ],
            &[("full", 110.0)],
        );
        wait_for(3_000, || ctrl.snapshot().layout.is_some());

        // Recording Loop edits: window, Recording Start, BPM, reset defaults, add loop.
        assert!(ctrl.update_window(0.5, 6.5, 20.0).expect("update window"));
        wait_for(3_000, || ctrl.snapshot().layout.is_some());
        let lp = ctrl.snapshot().selected_loop.unwrap();
        assert_eq!(lp.song_start_s, Some(0.5));
        assert!((lp.duration_s - 6.0).abs() < 1e-6);

        let updated_start = ctrl.set_recording_start(1.25).expect("set recording start");
        assert!((updated_start.recording_start_s - 1.25).abs() < 1e-6);
        let updated_bpm = ctrl.set_bpm(140.0).expect("set bpm");
        assert!((updated_bpm.bpm - 140.0).abs() < 1e-6);
        assert!((ctrl.snapshot().fallback_bpm - 140.0).abs() < 1e-6);

        let met_path = dir.path().join("metronome.json");
        assert!(met_path.is_file(), "metronome.json must be written on disk");
        let met_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&met_path).unwrap()).unwrap();
        let sc1 = met_json
            .get("scene_01")
            .expect("metronome.json must contain scene_01");
        assert!((sc1["entry_s"].as_f64().unwrap() - 1.25).abs() < 1e-6);
        assert!((sc1["bpm"].as_f64().unwrap() - 140.0).abs() < 1e-6);
        assert!((sc1["song_start_s"].as_f64().unwrap() - 0.5).abs() < 1e-6);
        assert!((sc1["duration_s"].as_f64().unwrap() - 6.0).abs() < 1e-6);

        let reset = ctrl.reset_defaults().expect("reset defaults");
        assert!(reset.recording_start_s >= 0.0);

        let added = ctrl
            .add_loop(10.0, 20.0, TabTimingMap::default())
            .expect("add loop");
        assert_eq!(ctrl.snapshot().loops.len(), 3);
        assert_eq!(ctrl.snapshot().selected_loop.unwrap().key, added.key);

        // Scene grouping & ungrouping.
        assert!(ctrl.group_loops(1, 0).expect("group loops 1 -> 0"));
        assert_eq!(
            ctrl.snapshot().loops[1].target_scene,
            ctrl.snapshot().loops[0].target_scene
        );
        let grouped_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&met_path).unwrap()).unwrap();
        assert_eq!(
            grouped_json["scene_02"]["target_scene"].as_i64(),
            Some(ctrl.snapshot().loops[0].target_scene as i64)
        );
        assert!(ctrl.ungroup_loop(1, 4).expect("ungroup loop 1"));
        assert_ne!(
            ctrl.snapshot().loops[1].target_scene,
            ctrl.snapshot().loops[0].target_scene
        );

        ctrl.shutdown();
    }

    #[test]
    fn e2e_take_capture_count_in_strip_main_take_delete_and_preview() {
        let dir = TempDirGuard::new("take-capture-e2e");
        let (ctrl, fake_io, _settings) = setup_controller(
            dir.path(),
            "cap-song",
            2.0,
            vec![Marker {
                time: 0.0,
                scene: 1,
                label: "Main".to_string(),
            }],
            &[("full", 110.0)],
        );
        wait_for(3_000, || ctrl.snapshot().layout.is_some());

        ctrl.set_count_in_enabled(false);
        ctrl.set_riff_click_enabled(false);
        let layout = ctrl.snapshot().layout.unwrap();
        let entry_frame = layout.entry_frame;
        let total_frames = layout.total_frames;
        let take_len = total_frames - entry_frame;

        // Push 2 full loops + 1 partial chunk with distinct Count-In and Take sentinels.
        let mut loop1 = vec![-0.5f32; entry_frame];
        loop1.extend(std::iter::repeat_n(0.25f32, take_len));
        let mut loop2 = vec![-0.75f32; entry_frame];
        loop2.extend(std::iter::repeat_n(0.50f32, take_len));
        for chunk in loop1
            .chunks(REC_CHUNK_FRAMES)
            .chain(loop2.chunks(REC_CHUNK_FRAMES))
        {
            fake_io.push_frames(chunk.to_vec());
        }
        fake_io.push_frames(vec![0.9f32; REC_CHUNK_FRAMES]);
        fake_io.push_eof();

        ctrl.start_capture("override:capture_MONO".to_string())
            .expect("start capture");
        wait_for(5_000, || {
            !ctrl.snapshot().is_capturing
                && ctrl
                    .snapshot()
                    .takes_summary
                    .as_ref()
                    .is_some_and(|s| s.takes.len() == 2)
        });

        assert_eq!(
            fake_io.opened_sources(),
            vec![CaptureSource::DryDiMono {
                override_port: "override:capture_MONO".to_string(),
            }]
        );
        assert_eq!(
            fake_io.opened_playback_profiles(),
            vec![PlaybackProfile::Standard]
        );
        assert!(
            ctrl.snapshot()
                .status_text
                .contains("2 completed takes saved")
        );

        let loop_dir = dir.path().join("takes").join("scene_01");
        assert!(loop_dir.join("take_001.f32").is_file());
        assert!(loop_dir.join("take_001.wav").is_file());
        assert!(loop_dir.join("take_002.f32").is_file());
        assert!(loop_dir.join("take_002.wav").is_file());
        assert!(loop_dir.join("main.f32").is_file());
        assert!(loop_dir.join("main.wav").is_file());
        assert!(dir.path().join("takes").join("manifest.json").is_file());

        let s1 = read_f32_le_file(&loop_dir.join("take_001.f32"));
        let s2 = read_f32_le_file(&loop_dir.join("take_002.f32"));
        assert_eq!(s1.len(), take_len);
        assert_eq!(s2.len(), take_len);
        assert!(s1.iter().all(|&v| (v - 0.25).abs() < 1e-6));
        assert!(s2.iter().all(|&v| (v - 0.50).abs() < 1e-6));

        // Select Main Take -> take_002, verify main.f32 updates, preview & delete.
        ctrl.set_main_take("take_002".to_string())
            .expect("set main take");
        let main_samples = read_f32_le_file(&loop_dir.join("main.f32"));
        assert!(main_samples.iter().all(|&v| (v - 0.50).abs() < 1e-6));

        let before_frames = fake_io.playback_frames().len();
        ctrl.start_take_preview("take_002".to_string())
            .expect("start take preview");
        wait_for(3_000, || fake_io.playback_frames().len() > before_frames);
        ctrl.stop_preview();

        ctrl.delete_take("take_001".to_string())
            .expect("delete take_001");
        assert_eq!(ctrl.snapshot().takes_summary.unwrap().takes.len(), 1);
        assert!(!loop_dir.join("take_001.f32").exists());

        ctrl.shutdown();
    }

    #[test]
    fn e2e_save_error_propagation_for_metadata_and_take_writes() {
        let dir = TempDirGuard::new("save-errors-e2e");
        let (ctrl, fake_io, _settings) = setup_controller(
            dir.path(),
            "err-song",
            6.0,
            vec![
                Marker {
                    time: 0.0,
                    scene: 1,
                    label: "A".to_string(),
                },
                Marker {
                    time: 3.0,
                    scene: 2,
                    label: "B".to_string(),
                },
            ],
            &[("full", 110.0)],
        );
        wait_for(3_000, || ctrl.snapshot().layout.is_some());

        // Block takes/scene_01 with a regular file so take saving fails during capture.
        let takes_dir = dir.path().join("takes");
        fs::create_dir_all(&takes_dir).expect("mkdir takes");
        fs::write(takes_dir.join("scene_01"), b"blocker").expect("create blocker file");

        let total_frames = ctrl.snapshot().layout.unwrap().total_frames;
        fake_io.push_frames(vec![0.25f32; total_frames]);
        fake_io.push_eof();
        ctrl.start_capture(String::new()).expect("start capture");
        wait_for(5_000, || {
            !ctrl.snapshot().is_capturing && ctrl.snapshot().status_text.contains("failed to save")
        });
        assert!(
            ctrl.snapshot().status_text.contains("Stopped (0 saved;"),
            "status={}",
            ctrl.snapshot().status_text
        );
        assert!(
            ctrl.drain_events()
                .iter()
                .any(|e| matches!(e, RecordingControllerEvent::TakeSaveFailed))
        );

        // Block metronome.json with a directory so all metadata mutations fail and roll back.
        let met_path = dir.path().join("metronome.json");
        let _ = fs::remove_file(&met_path);
        fs::create_dir_all(&met_path).expect("create blocking metronome.json dir");

        let prev = ctrl.snapshot().selected_loop.unwrap();
        assert!(ctrl.set_recording_start(0.75).is_err());
        assert!(
            ctrl.snapshot()
                .status_text
                .contains("Failed to save Recording Start")
        );
        assert!(
            (ctrl.snapshot().selected_loop.unwrap().recording_start_s - prev.recording_start_s)
                .abs()
                < f64::EPSILON
        );

        assert!(ctrl.set_bpm(155.0).is_err());
        assert!(
            ctrl.snapshot()
                .status_text
                .contains("Failed to save Recording Loop BPM")
        );
        assert!((ctrl.snapshot().selected_loop.unwrap().bpm - prev.bpm).abs() < f64::EPSILON);

        assert!(ctrl.update_window(0.0, 2.5, 6.0).is_err());
        assert!(
            ctrl.snapshot()
                .status_text
                .contains("Failed to save Recording Loop window")
        );

        assert!(ctrl.reset_defaults().is_err());
        assert!(
            ctrl.snapshot()
                .status_text
                .contains("Failed to reset Recording Loop defaults")
        );

        let prev_scene_1 = ctrl.snapshot().loops[1].target_scene;
        assert!(ctrl.group_loops(1, 0).is_err());
        assert_eq!(ctrl.snapshot().loops[1].target_scene, prev_scene_1);
        assert!(
            ctrl.snapshot()
                .status_text
                .contains("Failed to group Recording Loops")
        );

        ctrl.shutdown();
    }

    #[test]
    fn e2e_generation_and_race_cancellation_discards_stale_decodes_and_close() {
        let dir = TempDirGuard::new("gen-cancel-e2e");
        let full_flac = dir.path().join("full.flac");
        let nobass_flac = dir.path().join("no_bass.flac");
        fs::write(&full_flac, b"fake").unwrap();
        fs::write(&nobass_flac, b"fake").unwrap();

        let inner = FakeAudioCodec::new();
        inner.insert_stereo_track(&full_flac, make_sine_stereo(12.0, 110.0), SR);
        inner.insert_stereo_track(&nobass_flac, make_sine_stereo(12.0, 220.0), SR);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let gated = Arc::new(GatedCodec {
            inner,
            gate_path: full_flac.clone(),
            entered_tx: Mutex::new(Some(entered_tx)),
            release_rx: Mutex::new(Some(release_rx)),
        });

        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let ctrl = RecordingController::with_audio_io_and_codec(
            fake_io.clone(),
            fake_io,
            Arc::new(AudioMixSettings::default()),
            None,
            gated,
        );

        let mut mix_paths = BTreeMap::new();
        mix_paths.insert("full".to_string(), full_flac);
        mix_paths.insert("no_bass".to_string(), nobass_flac);

        ctrl.open_song(OpenSongRecordingRequest {
            seed: sample_seed(dir.path()),
            mix_paths,
            mix_mode: "full".to_string(),
        })
        .expect("open song");

        // Wait until decode of "full" is blocked inside GatedCodec.
        entered_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("full decode should start");

        // Switch to "no_bass" + loop 1 while "full" is still in flight.
        ctrl.set_mix_mode("no_bass".to_string());
        ctrl.select_loop(1, false).expect("select loop 1");
        wait_for(3_000, || {
            let s = ctrl.snapshot();
            s.selected_loop_idx == 1 && !s.is_decoding && s.layout.is_some()
        });

        // Release stale "full" decode and verify active state stays on "no_bass" loop 1.
        let _ = release_tx.send(());
        thread::sleep(Duration::from_millis(80));
        let snap = ctrl.snapshot();
        assert_eq!(snap.active_mix_mode, "no_bass");
        assert_eq!(snap.selected_loop_idx, 1);
        assert!(snap.layout.is_some());

        // Missing take returns explicit error.
        assert!(ctrl.start_take_preview("missing".to_string()).is_err());

        // close_session resets state cleanly.
        ctrl.close_session();
        let closed = ctrl.snapshot();
        assert!(closed.slug.is_none());
        assert!(closed.layout.is_none());
        assert!(!closed.is_decoding);
        assert!(!closed.is_capturing);

        ctrl.shutdown();
    }

    #[test]
    fn injected_non_flac_window_decoder_is_invoked_and_errors_surface() {
        let dir = TempDirGuard::new("injected-decoder");
        let full_m4a = dir.path().join("full.m4a");
        fs::write(&full_m4a, b"fake-m4a").expect("write fake m4a");

        let codec = FakeAudioCodec::new();
        codec.insert_stereo_track(&full_m4a, make_sine_stereo(12.0, 140.0), SR);

        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let ctrl = RecordingController::with_audio_io_and_codec(
            fake_io.clone(),
            fake_io.clone(),
            Arc::new(AudioMixSettings::default()),
            None,
            Arc::new(codec),
        );

        let mut mix_paths = BTreeMap::new();
        mix_paths.insert("full".to_string(), full_m4a.clone());
        ctrl.open_song(OpenSongRecordingRequest {
            seed: sample_seed(dir.path()),
            mix_paths: mix_paths.clone(),
            mix_mode: "full".to_string(),
        })
        .expect("open non-flac song");
        wait_for(3_000, || ctrl.snapshot().padded_peaks.is_some());

        assert!(
            ctrl.drain_events()
                .iter()
                .any(|e| matches!(e, RecordingControllerEvent::LayoutReady))
        );
        let peaks = ctrl.snapshot().padded_peaks.expect("padded peaks");
        assert!(peaks.peaks.iter().any(|&p| p > 0.25));
        ctrl.shutdown();

        let err_codec = FakeAudioCodec::new();
        err_codec.insert_error(&full_m4a, "simulated decode boom");
        let err_ctrl = RecordingController::with_audio_io_and_codec(
            fake_io.clone(),
            fake_io,
            Arc::new(AudioMixSettings::default()),
            None,
            Arc::new(err_codec),
        );
        err_ctrl
            .open_song(OpenSongRecordingRequest {
                seed: sample_seed(dir.path()),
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
    }
}
