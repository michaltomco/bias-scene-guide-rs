use super::*;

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

pub(super) fn load_mono_f32(path: &Path) -> Result<Vec<f32>, String> {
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

pub(super) fn compute_take_stats(mono: &[f32]) -> TakeStats {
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

pub(super) struct SlotTimingInput<'a> {
    pub(super) raw_frames: usize,
    pub(super) orig_entry_s: f64,
    pub(super) bpm: f64,
    pub(super) count_in_beats: usize,
    pub(super) sound: MetronomeSound,
    pub(super) song_start_s: Option<f64>,
    pub(super) tab_timing: &'a TabTimingMap,
    pub(super) silent_count_in: bool,
}

pub(super) fn prepare_slot_timing(input: SlotTimingInput<'_>) -> PreparedSlotLayout {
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

pub(super) fn backing_sample(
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

pub(super) fn pad_backing_with_prefix(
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
pub(super) struct LiveMixParams {
    backing: Arc<Mutex<Arc<Vec<f32>>>>,
    pub(super) settings: Arc<AudioMixSettings>,
    pub(super) count_in_enabled: Arc<AtomicBool>,
    pub(super) riff_click_enabled: Arc<AtomicBool>,
}

impl LiveMixParams {
    pub(super) fn new(initial_backing: Arc<Vec<f32>>, settings: Arc<AudioMixSettings>) -> Self {
        Self {
            backing: Arc::new(Mutex::new(initial_backing)),
            settings,
            count_in_enabled: Arc::new(AtomicBool::new(true)),
            riff_click_enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn set_backing(&self, backing: Arc<Vec<f32>>) {
        if let Ok(mut g) = self.backing.lock() {
            *g = backing;
        }
    }

    pub(super) fn get_backing(&self) -> Arc<Vec<f32>> {
        self.backing.lock().unwrap().clone()
    }
}

pub(super) fn format_recording_stopped_status(
    saved: usize,
    failed: usize,
    error: Option<&str>,
) -> String {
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

pub(super) fn format_failed_saves_suffix(failed: usize, last_error: Option<&str>) -> String {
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
pub(super) struct SaveOutcomes {
    pub(super) saved: usize,
    pub(super) failed: usize,
}

pub(super) fn enqueue_take(
    save_tx: &mpsc::Sender<(String, Vec<f32>, f64)>,
    payload: (String, Vec<f32>, f64),
    dropped_sends: &mut usize,
) {
    if let Err(e) = save_tx.send(payload) {
        eprintln!("Failed to enqueue take for saving: {}", e);
        *dropped_sends += 1;
    }
}

pub(super) fn merge_dropped_saves(
    mut outcomes: SaveOutcomes,
    dropped_sends: usize,
) -> SaveOutcomes {
    outcomes.failed += dropped_sends;
    outcomes
}

pub(super) fn run_take_saver(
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
