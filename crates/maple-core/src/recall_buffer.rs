//! Pure-Rust domain module for the rolling wet post-BIAS FX 2 **Recall Buffer**.
//!
//! Enforces zero `gtk4`, `libc`, or `std::process::Command` dependencies via
//! `scripts/check-guardrails`.

use crate::audio_io::{AudioPlayback, BiasPortStatus, PlaybackProfile, WetAudioHub, WetEvent};
use flacenc::bitsink::ByteSink;
use flacenc::component::BitRepr;
use flacenc::error::Verify;
use flacenc::source::MemSource;
use std::f32::consts::PI;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

pub const SAMPLE_RATE: u32 = crate::audio_io::SAMPLE_RATE;
pub const CHANNELS: usize = 2;
pub const CHUNK_FRAMES: usize = crate::audio_io::CHUNK_FRAMES;

pub const DURATION_PRESETS_MINS: [u16; 3] = [2, 5, 10];
pub const DEFAULT_DURATION_MINS: u16 = 5;

pub const WAKE_RMS_DBFS: f32 = -48.0;
pub const WAKE_PEAK_DBFS: f32 = -42.0;
pub const IDLE_RMS_DBFS: f32 = -54.0;
pub const IDLE_PEAK_DBFS: f32 = -48.0;
pub const IDLE_HOLDOUT_CHUNKS: usize = 625; // 10.0 s at 768 frames / 48 kHz
pub const PRE_ROLL_FRAMES: usize = 24_000; // 0.5 s at 48 kHz
pub const IDLE_TAIL_KEEP_FRAMES: usize = 72_000; // 1.5 s at 48 kHz

pub const DEFAULT_TRIM_WINDOW_S: f64 = 30.0;
pub const MIN_TRIM_DURATION_S: f64 = 1.0;
pub const FADE_FRAMES: usize = 240; // 5 ms at 48 kHz
pub const WAVEFORM_NOISE_FLOOR: f32 = 0.01; // -40 dBFS
pub const DEFAULT_WAVEFORM_BINS: usize = 560;

const DBFS_FLOOR: f32 = -120.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecallExportFormat {
    #[default]
    Flac,
    Wav,
}

impl RecallExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            RecallExportFormat::Flac => "flac",
            RecallExportFormat::Wav => "wav",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "wav" => RecallExportFormat::Wav,
            _ => RecallExportFormat::Flac,
        }
    }

    pub fn ext(self) -> &'static str {
        self.as_str()
    }
}

pub fn normalize_recall_duration_mins(mins: u16) -> u16 {
    match mins {
        2 | 5 | 10 => mins,
        _ => DEFAULT_DURATION_MINS,
    }
}

pub fn capacity_frames_for_mins(mins: u16) -> usize {
    normalize_recall_duration_mins(mins) as usize * 60 * SAMPLE_RATE as usize
}

pub use crate::click_audio::{f32_to_i16, i16_to_f32};

pub fn expand_export_dir(raw: &str, home: &Path, default_dir: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default_dir.to_path_buf();
    }
    if trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

// ---------------------------------------------------------------------------
// RecallRing: pre-allocated circular interleaved stereo i16 buffer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct RecallRing {
    buf: Vec<i16>,
    capacity_frames: usize,
    write_frame: usize,
    filled_frames: usize,
}

impl RecallRing {
    pub fn new(capacity_frames: usize) -> Self {
        let cap = capacity_frames.max(1);
        Self {
            buf: vec![0i16; cap * CHANNELS],
            capacity_frames: cap,
            write_frame: 0,
            filled_frames: 0,
        }
    }

    pub fn empty_unallocated(capacity_frames: usize) -> Self {
        Self {
            buf: Vec::new(),
            capacity_frames: capacity_frames.max(1),
            write_frame: 0,
            filled_frames: 0,
        }
    }

    pub fn is_allocated(&self) -> bool {
        !self.buf.is_empty()
    }

    pub fn ensure_allocated(&mut self) {
        let needed = self.capacity_frames * CHANNELS;
        if self.buf.len() != needed {
            self.buf = vec![0i16; needed];
            self.write_frame = 0;
            self.filled_frames = 0;
        }
    }

    pub fn release(&mut self) {
        self.buf = Vec::new();
        self.write_frame = 0;
        self.filled_frames = 0;
    }

    pub fn capacity_frames(&self) -> usize {
        self.capacity_frames
    }

    pub fn filled_frames(&self) -> usize {
        self.filled_frames
    }

    pub fn push_interleaved_f32(&mut self, samples: &[f32]) -> usize {
        let frames = samples.len() / CHANNELS;
        if frames == 0 {
            return 0;
        }
        self.ensure_allocated();
        let cap = self.capacity_frames;
        for f in 0..frames {
            let l = f32_to_i16(samples[f * CHANNELS]);
            let r = f32_to_i16(samples[f * CHANNELS + 1]);
            let base = self.write_frame * CHANNELS;
            self.buf[base] = l;
            self.buf[base + 1] = r;
            self.write_frame = (self.write_frame + 1) % cap;
        }
        self.filled_frames = (self.filled_frames + frames).min(cap);
        frames
    }

    pub fn push_interleaved_i16(&mut self, samples: &[i16]) -> usize {
        let frames = samples.len() / CHANNELS;
        if frames == 0 {
            return 0;
        }
        self.ensure_allocated();
        let cap = self.capacity_frames;
        for f in 0..frames {
            let base = self.write_frame * CHANNELS;
            let src = f * CHANNELS;
            self.buf[base] = samples[src];
            self.buf[base + 1] = samples[src + 1];
            self.write_frame = (self.write_frame + 1) % cap;
        }
        self.filled_frames = (self.filled_frames + frames).min(cap);
        frames
    }

    pub fn rewind_frames(&mut self, frames: usize) -> usize {
        let actual = frames.min(self.filled_frames);
        if actual == 0 || self.capacity_frames == 0 {
            return 0;
        }
        self.write_frame = (self.write_frame + self.capacity_frames
            - (actual % self.capacity_frames))
            % self.capacity_frames;
        self.filled_frames -= actual;
        actual
    }

    pub fn clear(&mut self) {
        self.write_frame = 0;
        self.filled_frames = 0;
    }

    pub fn resize_preserving_recent(&mut self, new_capacity_frames: usize) {
        let new_cap = new_capacity_frames.max(1);
        if new_cap == self.capacity_frames && (self.is_allocated() || self.filled_frames == 0) {
            return;
        }
        if !self.is_allocated() {
            self.capacity_frames = new_cap;
            self.write_frame = 0;
            self.filled_frames = 0;
            return;
        }
        let linear = self.clone_linear();
        let keep_frames = (linear.len() / CHANNELS).min(new_cap);
        let start_sample = linear.len() - keep_frames * CHANNELS;
        let mut new_buf = vec![0i16; new_cap * CHANNELS];
        new_buf[..keep_frames * CHANNELS].copy_from_slice(&linear[start_sample..]);
        self.buf = new_buf;
        self.capacity_frames = new_cap;
        self.filled_frames = keep_frames;
        self.write_frame = keep_frames % new_cap;
    }

    pub fn clone_linear(&self) -> Vec<i16> {
        if self.filled_frames == 0 || !self.is_allocated() {
            return Vec::new();
        }
        let cap = self.capacity_frames;
        let start_frame = (self.write_frame + cap - self.filled_frames) % cap;
        let mut out = Vec::with_capacity(self.filled_frames * CHANNELS);
        let first_frames = (cap - start_frame).min(self.filled_frames);
        let first_start = start_frame * CHANNELS;
        let first_end = first_start + first_frames * CHANNELS;
        out.extend_from_slice(&self.buf[first_start..first_end]);
        let rem_frames = self.filled_frames - first_frames;
        if rem_frames > 0 {
            out.extend_from_slice(&self.buf[..rem_frames * CHANNELS]);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// RecallStatus & SilenceGate
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecallStatus {
    NoBias,
    SuppressedReamp,
    Paused,
    Empty,
    Idle,
    Capturing,
}

pub fn resolve_recall_status(
    bias: &BiasPortStatus,
    manual_paused: bool,
    filled_frames: usize,
    gate_capturing: bool,
) -> RecallStatus {
    match bias {
        BiasPortStatus::Unavailable => RecallStatus::NoBias,
        BiasPortStatus::SuppressedReamp => RecallStatus::SuppressedReamp,
        BiasPortStatus::Ready { .. } => {
            if manual_paused {
                RecallStatus::Paused
            } else if filled_frames == 0 {
                RecallStatus::Empty
            } else if !gate_capturing {
                RecallStatus::Idle
            } else {
                RecallStatus::Capturing
            }
        }
    }
}

pub fn chunk_levels_dbfs(interleaved_stereo_f32: &[f32]) -> (f32, f32) {
    if interleaved_stereo_f32.is_empty() {
        return (DBFS_FLOOR, DBFS_FLOOR);
    }
    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f32;
    let mut count = 0usize;
    for &s in interleaved_stereo_f32 {
        let v = if s.is_finite() { s } else { 0.0 };
        let abs = v.abs();
        if abs > peak {
            peak = abs;
        }
        sum_sq += (v as f64) * (v as f64);
        count += 1;
    }
    let rms = if count > 0 {
        (sum_sq / count as f64).sqrt() as f32
    } else {
        0.0
    };
    let rms_db = if rms > 1e-6 {
        (20.0 * rms.log10()).max(DBFS_FLOOR)
    } else {
        DBFS_FLOOR
    };
    let peak_db = if peak > 1e-6 {
        (20.0 * peak.log10()).max(DBFS_FLOOR)
    } else {
        DBFS_FLOOR
    };
    (rms_db, peak_db)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SilenceGateOutcome {
    pub written_frames: usize,
    pub rewound_frames: usize,
    pub capturing: bool,
}

#[derive(Clone, Debug)]
pub struct SilenceGate {
    capturing: bool,
    silent_chunks: usize,
    silent_frames: usize,
    pre_roll: RecallRing,
}

impl Default for SilenceGate {
    fn default() -> Self {
        Self::new()
    }
}

impl SilenceGate {
    pub fn new() -> Self {
        Self {
            capturing: false,
            silent_chunks: 0,
            silent_frames: 0,
            pre_roll: RecallRing::new(PRE_ROLL_FRAMES),
        }
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing
    }

    pub fn reset_to_idle(&mut self) {
        self.capturing = false;
        self.silent_chunks = 0;
        self.silent_frames = 0;
        self.pre_roll.clear();
    }

    pub fn process_chunk(&mut self, samples: &[f32], ring: &mut RecallRing) -> SilenceGateOutcome {
        let frames = samples.len() / CHANNELS;
        if frames == 0 {
            return SilenceGateOutcome {
                written_frames: 0,
                rewound_frames: 0,
                capturing: self.capturing,
            };
        }
        let (rms_db, peak_db) = chunk_levels_dbfs(samples);
        if !self.capturing {
            if rms_db >= WAKE_RMS_DBFS || peak_db >= WAKE_PEAK_DBFS {
                self.capturing = true;
                self.silent_chunks = 0;
                self.silent_frames = 0;
                let pre = self.pre_roll.clone_linear();
                self.pre_roll.clear();
                let pre_frames = ring.push_interleaved_i16(&pre);
                let cur_frames = ring.push_interleaved_f32(samples);
                SilenceGateOutcome {
                    written_frames: pre_frames + cur_frames,
                    rewound_frames: 0,
                    capturing: true,
                }
            } else {
                self.pre_roll.push_interleaved_f32(samples);
                SilenceGateOutcome {
                    written_frames: 0,
                    rewound_frames: 0,
                    capturing: false,
                }
            }
        } else {
            let written_frames = ring.push_interleaved_f32(samples);
            if rms_db < IDLE_RMS_DBFS && peak_db < IDLE_PEAK_DBFS {
                self.silent_chunks += 1;
                self.silent_frames += written_frames;
                if self.silent_chunks >= IDLE_HOLDOUT_CHUNKS {
                    let trim = self.silent_frames.saturating_sub(IDLE_TAIL_KEEP_FRAMES);
                    let rewound_frames = ring.rewind_frames(trim);
                    self.reset_to_idle();
                    return SilenceGateOutcome {
                        written_frames,
                        rewound_frames,
                        capturing: false,
                    };
                }
            } else {
                self.silent_chunks = 0;
                self.silent_frames = 0;
            }
            SilenceGateOutcome {
                written_frames,
                rewound_frames: 0,
                capturing: true,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Stereo Waveform Peaks & RecallSnapshot
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StereoWaveformBin {
    pub peak_l: f32,
    pub rms_l: f32,
    pub peak_r: f32,
    pub rms_r: f32,
}

pub fn compute_stereo_waveform_bins(
    samples_i16: &[i16],
    bin_count: usize,
) -> Vec<StereoWaveformBin> {
    let total_frames = samples_i16.len() / CHANNELS;
    if total_frames == 0 || bin_count == 0 {
        return Vec::new();
    }
    let eff_bins = bin_count.min(total_frames);
    let mut bins = Vec::with_capacity(eff_bins);
    let mut global_max_peak = 0.0f32;

    for b in 0..eff_bins {
        let f0 = (b * total_frames) / eff_bins;
        let f1 = (((b + 1) * total_frames) / eff_bins)
            .max(f0 + 1)
            .min(total_frames);
        let n = (f1 - f0) as f64;
        let mut peak_l = 0.0f32;
        let mut peak_r = 0.0f32;
        let mut sq_l = 0.0f64;
        let mut sq_r = 0.0f64;
        for f in f0..f1 {
            let l = i16_to_f32(samples_i16[f * CHANNELS]);
            let r = i16_to_f32(samples_i16[f * CHANNELS + 1]);
            peak_l = peak_l.max(l.abs());
            peak_r = peak_r.max(r.abs());
            sq_l += (l as f64) * (l as f64);
            sq_r += (r as f64) * (r as f64);
        }
        let rms_l = (sq_l / n).sqrt() as f32;
        let rms_r = (sq_r / n).sqrt() as f32;
        global_max_peak = global_max_peak.max(peak_l).max(peak_r);
        bins.push(StereoWaveformBin {
            peak_l,
            rms_l,
            peak_r,
            rms_r,
        });
    }

    let denom = global_max_peak.max(WAVEFORM_NOISE_FLOOR);
    for bin in &mut bins {
        bin.peak_l = (bin.peak_l / denom).clamp(0.0, 1.0);
        bin.rms_l = (bin.rms_l / denom).clamp(0.0, 1.0);
        bin.peak_r = (bin.peak_r / denom).clamp(0.0, 1.0);
        bin.rms_r = (bin.rms_r / denom).clamp(0.0, 1.0);
    }
    bins
}

#[derive(Clone, Debug)]
pub struct RecallSnapshot {
    pub samples: Arc<Vec<i16>>,
    pub waveform: Vec<StereoWaveformBin>,
    pub trim_start_s: f64,
    pub trim_end_s: f64,
    pub playhead_s: f64,
}

impl RecallSnapshot {
    pub fn from_samples(samples: Vec<i16>, bin_count: usize) -> Self {
        let dur = (samples.len() / CHANNELS) as f64 / SAMPLE_RATE as f64;
        let trim_start_s = if dur > DEFAULT_TRIM_WINDOW_S {
            dur - DEFAULT_TRIM_WINDOW_S
        } else {
            0.0
        };
        let waveform = compute_stereo_waveform_bins(&samples, bin_count);
        Self {
            samples: Arc::new(samples),
            waveform,
            trim_start_s,
            trim_end_s: dur,
            playhead_s: trim_start_s,
        }
    }

    pub fn frame_count(&self) -> usize {
        self.samples.len() / CHANNELS
    }

    pub fn duration_s(&self) -> f64 {
        self.frame_count() as f64 / SAMPLE_RATE as f64
    }

    pub fn set_trim_start(&mut self, start_s: f64) {
        let dur = self.duration_s();
        let min_len = MIN_TRIM_DURATION_S.min(dur);
        self.trim_start_s = start_s.clamp(0.0, (self.trim_end_s - min_len).max(0.0));
        self.playhead_s = self.playhead_s.clamp(self.trim_start_s, self.trim_end_s);
    }

    pub fn set_trim_end(&mut self, end_s: f64) {
        let dur = self.duration_s();
        let min_len = MIN_TRIM_DURATION_S.min(dur);
        self.trim_end_s = end_s.clamp((self.trim_start_s + min_len).min(dur), dur);
        self.playhead_s = self.playhead_s.clamp(self.trim_start_s, self.trim_end_s);
    }

    pub fn shift_trim_range(&mut self, orig_start: f64, orig_end: f64, delta_s: f64) {
        let dur = self.duration_s();
        let len = (orig_end - orig_start).max(MIN_TRIM_DURATION_S.min(dur));
        let new_start = (orig_start + delta_s).clamp(0.0, (dur - len).max(0.0));
        self.trim_start_s = new_start;
        self.trim_end_s = (new_start + len).min(dur);
        self.playhead_s = self.playhead_s.clamp(self.trim_start_s, self.trim_end_s);
    }

    pub fn trim_frame_range(&self) -> (usize, usize) {
        let total = self.frame_count();
        let start = ((self.trim_start_s * SAMPLE_RATE as f64).round().max(0.0) as usize).min(total);
        let end = ((self.trim_end_s * SAMPLE_RATE as f64).round().max(0.0) as usize)
            .max(start)
            .min(total);
        (start, end)
    }

    pub fn slice_samples(&self) -> &[i16] {
        let (start, end) = self.trim_frame_range();
        &self.samples[start * CHANNELS..end * CHANNELS]
    }
}

// ---------------------------------------------------------------------------
// Export pipeline: sanitization, collision safety, fade, WAV/FLAC, atomic write
// ---------------------------------------------------------------------------

pub fn default_export_stem(song_slug: Option<&str>, local_ts: &str) -> String {
    let ts = local_ts.trim();
    match song_slug.map(str::trim).filter(|s| !s.is_empty()) {
        Some(slug) => format!("{slug}-recall-{ts}"),
        None => format!("recall-{ts}"),
    }
}

fn strip_audio_ext(s: &str) -> &str {
    let mut cur = s.trim();
    loop {
        let lower = cur.to_ascii_lowercase();
        if lower.ends_with(".flac") {
            cur = cur[..cur.len() - 5].trim_end();
        } else if lower.ends_with(".wav") {
            cur = cur[..cur.len() - 4].trim_end();
        } else {
            break;
        }
    }
    cur
}

fn sanitize_ascii_stem(raw: &str) -> String {
    let stripped = strip_audio_ext(raw);
    let mut out = String::with_capacity(stripped.len());
    let mut last_dash = false;
    for ch in stripped.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            out.push(lower);
            last_dash = false;
        } else if (lower == '-' || lower.is_ascii_whitespace() || lower == '.') && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches(|c| c == '-' || c == '_').to_string()
}

pub fn sanitize_export_stem(raw: &str, fallback: &str) -> String {
    let clean = sanitize_ascii_stem(raw);
    if !clean.is_empty() {
        return clean;
    }
    let fb = sanitize_ascii_stem(fallback);
    if !fb.is_empty() {
        fb
    } else {
        "recall".to_string()
    }
}

pub fn resolve_export_path(
    dir: &Path,
    user_input: &str,
    fallback_stem: &str,
    format: RecallExportFormat,
) -> PathBuf {
    let stem = sanitize_export_stem(user_input, fallback_stem);
    let ext = format.ext();
    let candidate = dir.join(format!("{stem}.{ext}"));
    if !candidate.exists() {
        return candidate;
    }
    let mut n = 2usize;
    loop {
        let next = dir.join(format!("{stem}-{n}.{ext}"));
        if !next.exists() {
            return next;
        }
        n += 1;
    }
}

pub fn apply_raised_cosine_fade(samples_i16: &mut [i16], fade_frames: usize) {
    let total_frames = samples_i16.len() / CHANNELS;
    let n = fade_frames.min(total_frames / 2);
    if n == 0 {
        return;
    }
    for i in 0..n {
        let gain = 0.5 * (1.0 - (PI * i as f32 / n as f32).cos());
        let in_base = i * CHANNELS;
        let out_base = (total_frames - 1 - i) * CHANNELS;
        for ch in 0..CHANNELS {
            samples_i16[in_base + ch] = (samples_i16[in_base + ch] as f32 * gain).round() as i16;
            samples_i16[out_base + ch] = (samples_i16[out_base + ch] as f32 * gain).round() as i16;
        }
    }
}

pub fn encode_wav_stereo_i16(samples_i16: &[i16], sample_rate: u32) -> Vec<u8> {
    crate::audio_codec::encode_wav_stereo_i16(samples_i16, sample_rate)
}

pub fn encode_flac_stereo_i16(samples_i16: &[i16], sample_rate: u32) -> Result<Vec<u8>, String> {
    let i32_samples: Vec<i32> = samples_i16.iter().map(|&s| s as i32).collect();
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| format!("FLAC encoder config error: {e:?}"))?;
    let source = MemSource::from_samples(&i32_samples, CHANNELS, 16, sample_rate as usize);
    let flac_stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| format!("FLAC encode error: {e:?}"))?;
    let mut sink = ByteSink::new();
    flac_stream
        .write(&mut sink)
        .map_err(|e| format!("FLAC stream write error: {e:?}"))?;
    Ok(sink.as_slice().to_vec())
}

pub fn export_recall_slice(
    samples_i16: &[i16],
    target_path: &Path,
    format: RecallExportFormat,
) -> Result<PathBuf, String> {
    if samples_i16.len() < CHANNELS {
        return Err("Cannot export an empty Recall Buffer slice.".to_string());
    }
    let mut faded = samples_i16.to_vec();
    apply_raised_cosine_fade(&mut faded, FADE_FRAMES);
    let bytes = match format {
        RecallExportFormat::Wav => encode_wav_stereo_i16(&faded, SAMPLE_RATE),
        RecallExportFormat::Flac => encode_flac_stereo_i16(&faded, SAMPLE_RATE)?,
    };
    if let Some(parent) = target_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let mut tmp_name: OsString = target_path.as_os_str().to_os_string();
    tmp_name.push(".tmp");
    let tmp_path = PathBuf::from(tmp_name);
    if let Err(e) = fs::write(&tmp_path, &bytes) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write {}: {e}", tmp_path.display()));
    }
    if let Err(e) = crate::util::atomic_replace_file(&tmp_path, target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to move {} to {}: {e}",
            tmp_path.display(),
            target_path.display()
        ));
    }
    Ok(target_path.to_path_buf())
}

// ---------------------------------------------------------------------------
// RecallEngine: background WetAudioHub ingest into RecallRing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct RecallUiSnapshot {
    pub enabled: bool,
    pub status: RecallStatus,
    pub filled_frames: usize,
    pub capacity_frames: usize,
    pub duration_s: f64,
    pub capacity_s: f64,
    pub live_added_frames: u64,
    pub manual_paused: bool,
}

pub type RecallChangeCallback = Arc<dyn Fn() + Send + Sync>;

struct RecallEngineInner {
    enabled: bool,
    duration_mins: u16,
    ring: RecallRing,
    gate: SilenceGate,
    bias_status: BiasPortStatus,
    manual_paused: bool,
    live_added_frames: u64,
    on_change: Option<RecallChangeCallback>,
}

impl RecallEngineInner {
    fn status(&self) -> RecallStatus {
        resolve_recall_status(
            &self.bias_status,
            self.manual_paused,
            self.ring.filled_frames(),
            self.gate.is_capturing(),
        )
    }

    fn ui_snapshot(&self) -> RecallUiSnapshot {
        let filled = self.ring.filled_frames();
        let cap = self.ring.capacity_frames();
        RecallUiSnapshot {
            enabled: self.enabled,
            status: self.status(),
            filled_frames: filled,
            capacity_frames: cap,
            duration_s: filled as f64 / SAMPLE_RATE as f64,
            capacity_s: cap as f64 / SAMPLE_RATE as f64,
            live_added_frames: self.live_added_frames,
            manual_paused: self.manual_paused,
        }
    }
}

struct ActiveWorker {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

pub struct RecallEngine {
    hub: WetAudioHub,
    inner: Arc<Mutex<RecallEngineInner>>,
    worker: Option<ActiveWorker>,
}

impl RecallEngine {
    pub fn new(
        hub: WetAudioHub,
        enabled: bool,
        duration_mins: u16,
        on_change: Option<RecallChangeCallback>,
    ) -> Self {
        let mins = normalize_recall_duration_mins(duration_mins);
        let cap_frames = capacity_frames_for_mins(mins);
        let ring = if enabled {
            RecallRing::new(cap_frames)
        } else {
            RecallRing::empty_unallocated(cap_frames)
        };
        let bias_status = hub.bias_port_status();
        let mut engine = Self {
            hub,
            inner: Arc::new(Mutex::new(RecallEngineInner {
                enabled,
                duration_mins: mins,
                ring,
                gate: SilenceGate::new(),
                bias_status,
                manual_paused: false,
                live_added_frames: 0,
                on_change,
            })),
            worker: None,
        };
        if enabled {
            engine.start_worker();
        }
        engine
    }

    fn start_worker(&mut self) {
        if self.worker.is_some() {
            return;
        }
        let sub = self.hub.subscribe_persistent();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let inner_t = self.inner.clone();

        let join = match thread::Builder::new()
            .name("recall-ingest".to_string())
            .spawn(move || {
                while !stop_t.load(Ordering::Acquire) {
                    match sub.recv_timeout(std::time::Duration::from_millis(40)) {
                        Ok(ev) => {
                            let notify = Self::handle_wet_event(&inner_t, ev);
                            if let Some(cb) = notify {
                                cb();
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            }) {
            Ok(jh) => Some(jh),
            Err(e) => {
                eprintln!("[recall] failed to spawn ingest worker thread: {e}");
                return;
            }
        };

        self.worker = Some(ActiveWorker { stop, join });
    }

    fn stop_worker(&mut self) {
        if let Some(mut w) = self.worker.take() {
            w.stop.store(true, Ordering::Release);
            if let Some(jh) = w.join.take() {
                let _ = jh.join();
            }
        }
    }

    fn handle_wet_event(
        inner_arc: &Arc<Mutex<RecallEngineInner>>,
        ev: WetEvent,
    ) -> Option<RecallChangeCallback> {
        let mut inner = inner_arc.lock().unwrap();
        let prev_status = inner.status();
        let prev_sec = inner.ring.filled_frames() / SAMPLE_RATE as usize;
        let prev_live_sec = inner.live_added_frames / SAMPLE_RATE as u64;

        match ev {
            WetEvent::Frames(frames) => {
                if !inner.enabled
                    || inner.manual_paused
                    || !matches!(inner.bias_status, BiasPortStatus::Ready { .. })
                {
                    return None;
                }
                let RecallEngineInner {
                    ref mut gate,
                    ref mut ring,
                    ref mut live_added_frames,
                    ..
                } = *inner;
                let outcome = gate.process_chunk(&frames, ring);
                *live_added_frames = (*live_added_frames)
                    .saturating_add(outcome.written_frames as u64)
                    .saturating_sub(outcome.rewound_frames as u64);
            }
            WetEvent::PortLost(_) => {
                inner.bias_status = BiasPortStatus::Unavailable;
                inner.gate.reset_to_idle();
            }
            WetEvent::StatusChanged(next) => {
                if !matches!(next, BiasPortStatus::Ready { .. }) {
                    inner.gate.reset_to_idle();
                }
                inner.bias_status = next;
            }
        }

        let new_status = inner.status();
        let new_sec = inner.ring.filled_frames() / SAMPLE_RATE as usize;
        let new_live_sec = inner.live_added_frames / SAMPLE_RATE as u64;
        if new_status != prev_status || new_sec != prev_sec || new_live_sec != prev_live_sec {
            inner.on_change.clone()
        } else {
            None
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        let notify = {
            let mut inner = self.inner.lock().unwrap();
            if inner.enabled == enabled {
                return;
            }
            inner.enabled = enabled;
            if enabled {
                inner.ring.ensure_allocated();
                inner.gate.reset_to_idle();
            } else {
                inner.gate.reset_to_idle();
                inner.ring.release();
                inner.live_added_frames = 0;
            }
            inner.on_change.clone()
        };
        if enabled {
            self.start_worker();
        } else {
            self.stop_worker();
        }
        if let Some(cb) = notify {
            cb();
        }
    }

    pub fn set_duration_mins(&mut self, mins: u16) -> u16 {
        let norm = normalize_recall_duration_mins(mins);
        let notify = {
            let mut inner = self.inner.lock().unwrap();
            inner.duration_mins = norm;
            let new_cap = capacity_frames_for_mins(norm);
            inner.ring.resize_preserving_recent(new_cap);
            inner.on_change.clone()
        };
        if let Some(cb) = notify {
            cb();
        }
        norm
    }

    pub fn toggle_manual_paused(&mut self) -> bool {
        let (paused, notify) = {
            let mut inner = self.inner.lock().unwrap();
            inner.manual_paused = !inner.manual_paused;
            inner.gate.reset_to_idle();
            (inner.manual_paused, inner.on_change.clone())
        };
        if let Some(cb) = notify {
            cb();
        }
        paused
    }

    pub fn clear(&mut self) {
        let notify = {
            let mut inner = self.inner.lock().unwrap();
            inner.ring.clear();
            inner.gate.reset_to_idle();
            inner.live_added_frames = 0;
            inner.on_change.clone()
        };
        if let Some(cb) = notify {
            cb();
        }
    }

    pub fn take_snapshot(&mut self, bin_count: usize) -> RecallSnapshot {
        let (samples, notify) = {
            let mut inner = self.inner.lock().unwrap();
            inner.live_added_frames = 0;
            (inner.ring.clone_linear(), inner.on_change.clone())
        };
        if let Some(cb) = notify {
            cb();
        }
        RecallSnapshot::from_samples(samples, bin_count)
    }

    pub fn ui_snapshot(&self) -> RecallUiSnapshot {
        self.inner.lock().unwrap().ui_snapshot()
    }

    #[cfg(test)]
    pub fn ring_is_allocated(&self) -> bool {
        self.inner.lock().unwrap().ring.is_allocated()
    }

    pub fn shutdown(&mut self) {
        self.stop_worker();
    }
}

impl Drop for RecallEngine {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

// ---------------------------------------------------------------------------
// RecallAuditionPlayer: AudioPlayback worker with live loop & trim bounds
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum RecallAuditionEvent {
    Progress { seq: u64, pos_s: f64 },
    Finished { seq: u64 },
    Error { seq: u64, message: String },
}

struct ActiveAudition {
    seq: u64,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

pub struct RecallAuditionPlayer {
    playback: Arc<dyn AudioPlayback>,
    active: Option<ActiveAudition>,
    next_seq: u64,
}

impl RecallAuditionPlayer {
    pub fn new(playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            playback,
            active: None,
            next_seq: 1,
        }
    }

    pub fn is_playing(&self) -> bool {
        self.active.is_some()
    }

    pub fn stop(&mut self) {
        if let Some(mut act) = self.active.take() {
            act.stop.store(true, Ordering::Release);
            if let Some(jh) = act.join.take() {
                let _ = jh.join();
            }
        }
    }

    pub fn clear_if_finished(&mut self, seq: u64) {
        if self.active.as_ref().is_some_and(|a| a.seq == seq) {
            self.stop();
        }
    }

    #[allow(clippy::too_many_arguments)] // explicit audition state handles shared with UI drag/loop controls
    pub fn start(
        &mut self,
        samples: Arc<Vec<i16>>,
        cursor_frame: usize,
        loop_flag: Arc<AtomicBool>,
        bounds: Arc<Mutex<(usize, usize)>>,
        on_event: impl Fn(RecallAuditionEvent) + Send + 'static,
    ) -> Result<u64, String> {
        self.stop();
        let total_frames = samples.len() / CHANNELS;
        if total_frames == 0 {
            return Err("Recall Buffer is empty.".to_string());
        }
        let mut stream = self
            .playback
            .open_playback(CHUNK_FRAMES, PlaybackProfile::Standard)?;

        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();

        let join = thread::Builder::new()
            .name("recall-audition".to_string())
            .spawn(move || {
                let mut cur_frame = cursor_frame.min(total_frames);
                let mut chunk_f32 = Vec::with_capacity(CHUNK_FRAMES * CHANNELS);
                let mut err_msg: Option<String> = None;

                while !stop_t.load(Ordering::Acquire) {
                    let (b_start, b_end) = {
                        let (s, e) = *bounds.lock().unwrap();
                        let cs = s.min(total_frames);
                        let ce = e.max(cs).min(total_frames);
                        (cs, ce)
                    };
                    if cur_frame < b_start {
                        cur_frame = b_start;
                    }
                    if cur_frame >= b_end {
                        if loop_flag.load(Ordering::Acquire) && b_end > b_start {
                            cur_frame = b_start;
                        } else {
                            break;
                        }
                    }
                    let take = (b_end - cur_frame).min(CHUNK_FRAMES);
                    if take == 0 {
                        break;
                    }
                    chunk_f32.clear();
                    for f in cur_frame..(cur_frame + take) {
                        let idx = f * CHANNELS;
                        chunk_f32.push(i16_to_f32(samples[idx]));
                        chunk_f32.push(i16_to_f32(samples[idx + 1]));
                    }
                    if let Err(e) = stream.write_frames(&chunk_f32) {
                        if !stop_t.load(Ordering::Acquire) {
                            err_msg = Some(e);
                        }
                        break;
                    }
                    cur_frame += take;
                    on_event(RecallAuditionEvent::Progress {
                        seq,
                        pos_s: cur_frame as f64 / SAMPLE_RATE as f64,
                    });
                }

                if stop_t.load(Ordering::Acquire) {
                    stream.stop();
                } else if let Some(message) = err_msg {
                    stream.stop();
                    on_event(RecallAuditionEvent::Error { seq, message });
                } else {
                    stream.finish();
                    on_event(RecallAuditionEvent::Finished { seq });
                }
            })
            .map_err(|e| format!("Failed to spawn recall audition thread: {e}"))?;

        self.active = Some(ActiveAudition {
            seq,
            stop,
            join: Some(join),
        });
        Ok(seq)
    }
}

impl Drop for RecallAuditionPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Core session owning the **Recall Buffer** engine, frozen snapshot, audition
/// loop/bounds state, and export settings (GTK-free, testable via `WetAudioHub`
/// + `FakeAudioIo`).
pub struct RecallSession {
    pub enabled: bool,
    pub duration_mins: u16,
    pub export_format: RecallExportFormat,
    pub export_dir: String,
    pub engine: RecallEngine,
    pub snapshot: Option<RecallSnapshot>,
    pub audition_loop: bool,
    pub audition_loop_flag: Arc<AtomicBool>,
    pub audition_bounds: Arc<Mutex<(usize, usize)>>,
    pub audition_active_seq: Option<u64>,
}

impl RecallSession {
    pub fn new(
        hub: WetAudioHub,
        enabled: bool,
        duration_mins: u16,
        export_format: RecallExportFormat,
        export_dir: String,
        on_change: Option<RecallChangeCallback>,
    ) -> Self {
        let dur_norm = normalize_recall_duration_mins(duration_mins);
        Self {
            enabled,
            duration_mins: dur_norm,
            export_format,
            export_dir,
            engine: RecallEngine::new(hub, enabled, dur_norm, on_change),
            snapshot: None,
            audition_loop: false,
            audition_loop_flag: Arc::new(AtomicBool::new(false)),
            audition_bounds: Arc::new(Mutex::new((0, 0))),
            audition_active_seq: None,
        }
    }

    pub fn open_snapshot(&mut self, waveform_bins: usize) {
        self.snapshot = Some(self.engine.take_snapshot(waveform_bins));
        self.sync_audition_bounds();
    }

    pub fn refresh_snapshot(&mut self, waveform_bins: usize) {
        self.snapshot = Some(self.engine.take_snapshot(waveform_bins));
        self.sync_audition_bounds();
    }

    pub fn sync_audition_bounds(&self) {
        if let Some(ref snap) = self.snapshot {
            *self.audition_bounds.lock().unwrap() = snap.trim_frame_range();
        }
    }

    pub fn set_audition_loop(&mut self, enabled: bool) {
        self.audition_loop = enabled;
        self.audition_loop_flag.store(enabled, Ordering::Release);
    }

    pub fn extract_selected_slice(&self) -> Option<Vec<i16>> {
        self.snapshot.as_ref().map(|s| s.slice_samples().to_vec())
    }

    pub fn configure(&mut self, enabled: bool, duration_mins: u16) {
        let dur_norm = normalize_recall_duration_mins(duration_mins);
        self.enabled = enabled;
        self.duration_mins = dur_norm;
        self.engine.set_enabled(enabled);
        let _ = self.engine.set_duration_mins(dur_norm);
    }

    pub fn clear_buffer(&mut self) {
        self.audition_active_seq = None;
        self.snapshot = None;
        self.engine.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::FakeAudioIo;
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn mk_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "maple_recall_{}_{}_{}",
            label,
            std::process::id(),
            nanos
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn stereo_const(frames: usize, l: f32, r: f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * CHANNELS);
        for _ in 0..frames {
            out.push(l);
            out.push(r);
        }
        out
    }

    fn stereo_sine_i16(frames: usize, freq_l: f32, freq_r: f32, amp: f32) -> Vec<i16> {
        let mut out = Vec::with_capacity(frames * CHANNELS);
        for i in 0..frames {
            let t = i as f32 / SAMPLE_RATE as f32;
            let l = (2.0 * PI * freq_l * t).sin() * amp;
            let r = (2.0 * PI * freq_r * t).sin() * amp;
            out.push(f32_to_i16(l));
            out.push(f32_to_i16(r));
        }
        out
    }

    #[test]
    fn f32_to_i16_clamps_and_handles_nan() {
        assert_eq!(f32_to_i16(0.0), 0);
        assert_eq!(f32_to_i16(f32::NAN), 0);
        assert_eq!(f32_to_i16(f32::INFINITY), 0);
        assert_eq!(f32_to_i16(1.0), i16::MAX);
        assert_eq!(f32_to_i16(2.5), i16::MAX);
        assert_eq!(f32_to_i16(-1.0), i16::MIN);
        assert_eq!(f32_to_i16(-2.5), i16::MIN);
    }

    #[test]
    fn ring_wrap_around_rewind_resize_and_release() {
        let mut ring = RecallRing::new(4);
        ring.push_interleaved_i16(&[1, -1, 2, -2, 3, -3]);
        assert_eq!(ring.filled_frames(), 3);
        assert_eq!(ring.clone_linear(), vec![1, -1, 2, -2, 3, -3]);

        // Push past capacity -> oldest frames overwritten in FIFO order.
        ring.push_interleaved_i16(&[4, -4, 5, -5, 6, -6]);
        assert_eq!(ring.filled_frames(), 4);
        assert_eq!(ring.clone_linear(), vec![3, -3, 4, -4, 5, -5, 6, -6]);

        // Rewind discards trailing frames.
        assert_eq!(ring.rewind_frames(2), 2);
        assert_eq!(ring.filled_frames(), 2);
        assert_eq!(ring.clone_linear(), vec![3, -3, 4, -4]);

        // Shrink preserves most recent frames.
        ring.push_interleaved_i16(&[7, -7, 8, -8]);
        ring.resize_preserving_recent(2);
        assert_eq!(ring.capacity_frames(), 2);
        assert_eq!(ring.filled_frames(), 2);
        assert_eq!(ring.clone_linear(), vec![7, -7, 8, -8]);

        // Grow preserves existing frames.
        ring.resize_preserving_recent(5);
        assert_eq!(ring.capacity_frames(), 5);
        assert_eq!(ring.filled_frames(), 2);
        assert_eq!(ring.clone_linear(), vec![7, -7, 8, -8]);

        // Release frees buffer allocation.
        ring.release();
        assert!(!ring.is_allocated());
        assert_eq!(ring.filled_frames(), 0);
        assert!(ring.clone_linear().is_empty());

        ring.ensure_allocated();
        assert!(ring.is_allocated());
    }

    #[test]
    fn silence_gate_preroll_hysteresis_holdout_and_tail_trim() {
        let mut ring = RecallRing::new(SAMPLE_RATE as usize * 30);
        let mut gate = SilenceGate::new();

        // Feed 0.5 s of quiet pre-roll marker (-70 dBFS = ~0.000316) -> stays Idle, nothing written to ring.
        let quiet = stereo_const(CHUNK_FRAMES, 0.0003, -0.0003);
        let mut total_quiet_frames = 0;
        while total_quiet_frames < PRE_ROLL_FRAMES {
            let out = gate.process_chunk(&quiet, &mut ring);
            assert!(!out.capturing);
            assert_eq!(out.written_frames, 0);
            total_quiet_frames += CHUNK_FRAMES;
        }
        assert_eq!(ring.filled_frames(), 0);

        // Peak wake trigger: RMS well below -48 dBFS, one sample above -42 dBFS (~0.01).
        let mut peak_wake = stereo_const(CHUNK_FRAMES, 0.0, 0.0);
        peak_wake[0] = 0.012;
        let out = gate.process_chunk(&peak_wake, &mut ring);
        assert!(out.capturing);
        assert_eq!(out.written_frames, PRE_ROLL_FRAMES + CHUNK_FRAMES);
        assert_eq!(ring.filled_frames(), PRE_ROLL_FRAMES + CHUNK_FRAMES);

        // Hysteresis band: -50 dBFS sits between -54 dBFS (idle) and -48 dBFS (wake) -> stays Capturing.
        let mid = stereo_const(CHUNK_FRAMES, 0.0031, -0.0031);
        for _ in 0..10 {
            let o = gate.process_chunk(&mid, &mut ring);
            assert!(o.capturing);
        }

        // 624 consecutive silent chunks (< 10.0 s) stay Capturing.
        let silence = stereo_const(CHUNK_FRAMES, 0.0, 0.0);
        let before_silence = ring.filled_frames();
        for i in 0..(IDLE_HOLDOUT_CHUNKS - 1) {
            let o = gate.process_chunk(&silence, &mut ring);
            assert!(o.capturing, "chunk {i} should still be capturing");
            assert_eq!(o.rewound_frames, 0);
        }

        // 625th silent chunk transitions to Idle and rewinds tail to 1.5 s (72,000 frames).
        let final_out = gate.process_chunk(&silence, &mut ring);
        assert!(!final_out.capturing);
        let expected_rewind = IDLE_HOLDOUT_CHUNKS * CHUNK_FRAMES - IDLE_TAIL_KEEP_FRAMES;
        assert_eq!(final_out.rewound_frames, expected_rewind);
        assert_eq!(ring.filled_frames(), before_silence + IDLE_TAIL_KEEP_FRAMES);
    }

    #[test]
    fn silence_gate_wakes_on_rms_threshold() {
        let mut ring = RecallRing::new(SAMPLE_RATE as usize * 5);
        let mut gate = SilenceGate::new();
        // -47 dBFS RMS ≈ 0.004467 (above -48 dBFS RMS, peak below -42 dBFS ≈ 0.007943).
        let rms_wake = stereo_const(CHUNK_FRAMES, 0.0045, -0.0045);
        let (rms_db, peak_db) = chunk_levels_dbfs(&rms_wake);
        assert!(rms_db >= WAKE_RMS_DBFS);
        assert!(peak_db < WAKE_PEAK_DBFS);
        let out = gate.process_chunk(&rms_wake, &mut ring);
        assert!(out.capturing);
        assert_eq!(out.written_frames, CHUNK_FRAMES);
    }

    #[test]
    fn status_priority_matches_spec() {
        let ready = BiasPortStatus::Ready {
            out_1: "BIAS FX 2_x64:out_1".to_string(),
            out_2: "BIAS FX 2_x64:out_2".to_string(),
        };
        assert_eq!(
            resolve_recall_status(&BiasPortStatus::Unavailable, true, 100, true),
            RecallStatus::NoBias
        );
        assert_eq!(
            resolve_recall_status(&BiasPortStatus::SuppressedReamp, true, 100, true),
            RecallStatus::SuppressedReamp
        );
        assert_eq!(
            resolve_recall_status(&ready, true, 0, false),
            RecallStatus::Paused
        );
        assert_eq!(
            resolve_recall_status(&ready, false, 0, true),
            RecallStatus::Empty
        );
        assert_eq!(
            resolve_recall_status(&ready, false, 100, false),
            RecallStatus::Idle
        );
        assert_eq!(
            resolve_recall_status(&ready, false, 100, true),
            RecallStatus::Capturing
        );
    }

    #[test]
    fn snapshot_default_window_and_min_trim_clamp() {
        // Long buffer (45 s) -> defaults to last 30 s ([15.0, 45.0]).
        let long = vec![0i16; 45 * SAMPLE_RATE as usize * CHANNELS];
        let mut snap = RecallSnapshot::from_samples(long, 120);
        assert!((snap.duration_s() - 45.0).abs() < 1e-6);
        assert!((snap.trim_start_s - 15.0).abs() < 1e-6);
        assert!((snap.trim_end_s - 45.0).abs() < 1e-6);
        assert!((snap.playhead_s - 15.0).abs() < 1e-6);

        // Enforce 1.0 s minimum trim duration.
        snap.set_trim_start(44.9);
        assert!((snap.trim_end_s - snap.trim_start_s - 1.0).abs() < 1e-6);
        snap.set_trim_end(10.0);
        assert!((snap.trim_end_s - snap.trim_start_s - 1.0).abs() < 1e-6);

        // Range drag clamps within [0, dur].
        snap.shift_trim_range(20.0, 30.0, 25.0);
        assert!((snap.trim_start_s - 35.0).abs() < 1e-6);
        assert!((snap.trim_end_s - 45.0).abs() < 1e-6);

        // Short buffer (12 s) -> defaults to full buffer ([0.0, 12.0]).
        let short = vec![0i16; 12 * SAMPLE_RATE as usize * CHANNELS];
        let snap_s = RecallSnapshot::from_samples(short, 60);
        assert_eq!(snap_s.trim_start_s, 0.0);
        assert!((snap_s.trim_end_s - 12.0).abs() < 1e-6);
    }

    #[test]
    fn waveform_bins_apply_noise_floor_clamp() {
        // Very quiet hiss (-60 dBFS ≈ amplitude 0.001 => i16 ~33) must stay well below 1.0.
        let hiss: Vec<i16> = vec![33, -33]
            .into_iter()
            .cycle()
            .take(1024 * CHANNELS)
            .collect();
        let hiss_bins = compute_stereo_waveform_bins(&hiss, 16);
        assert_eq!(hiss_bins.len(), 16);
        assert!(hiss_bins[0].peak_l < 0.15);
        assert!(hiss_bins[0].peak_r < 0.15);

        // Loud signal normalizes max channel peak to 1.0.
        let loud = stereo_sine_i16(2048, 220.0, 440.0, 0.5);
        let loud_bins = compute_stereo_waveform_bins(&loud, 16);
        let max_p = loud_bins
            .iter()
            .fold(0.0f32, |acc, b| acc.max(b.peak_l).max(b.peak_r));
        assert!((max_p - 1.0).abs() < 1e-4);
    }

    #[test]
    fn fade_and_wav_and_flac_export_roundtrip() {
        let dir = mk_temp_dir("export");
        let frames = SAMPLE_RATE as usize; // 1.0 s stereo
        let raw = stereo_sine_i16(frames, 110.0, 220.0, 0.5);

        // Verify raised-cosine fade behavior directly.
        let mut faded = raw.clone();
        apply_raised_cosine_fade(&mut faded, FADE_FRAMES);
        assert_eq!(faded[0], 0);
        assert_eq!(faded[1], 0);
        assert_eq!(faded[(frames - 1) * 2], 0);
        assert_eq!(faded[(frames - 1) * 2 + 1], 0);
        // Middle untouched.
        assert_eq!(faded[frames], raw[frames]);

        // Tiny slice shorter than 2 * FADE_FRAMES does not panic.
        let mut tiny = vec![1000i16; 8];
        apply_raised_cosine_fade(&mut tiny, FADE_FRAMES);
        assert_eq!(tiny[0], 0);

        // Export WAV and validate header + payload.
        let wav_path = dir.join("take.wav");
        let saved_wav = export_recall_slice(&raw, &wav_path, RecallExportFormat::Wav).unwrap();
        let wav_bytes = fs::read(&saved_wav).unwrap();
        assert_eq!(&wav_bytes[0..4], b"RIFF");
        assert_eq!(&wav_bytes[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes([wav_bytes[22], wav_bytes[23]]), 2);
        assert_eq!(
            u32::from_le_bytes([wav_bytes[24], wav_bytes[25], wav_bytes[26], wav_bytes[27]]),
            SAMPLE_RATE
        );
        assert_eq!(u16::from_le_bytes([wav_bytes[34], wav_bytes[35]]), 16);
        assert_eq!(wav_bytes.len(), 44 + raw.len() * 2);

        // Export FLAC with pure-Rust flacenc and decode with claxon::FlacReader for bit-exact verification.
        let flac_path = dir.join("take.flac");
        let saved_flac = export_recall_slice(&raw, &flac_path, RecallExportFormat::Flac).unwrap();
        let mut reader = claxon::FlacReader::open(&saved_flac).expect("claxon decode");
        let info = reader.streaminfo();
        assert_eq!(info.sample_rate, SAMPLE_RATE);
        assert_eq!(info.channels, 2);
        assert_eq!(info.bits_per_sample, 16);
        assert_eq!(info.samples, Some(frames as u64));

        let mut decoded = Vec::with_capacity(frames * CHANNELS);
        let mut block_reader = reader.blocks();
        let mut scratch = Vec::new();
        while let Some(block) = block_reader.read_next_or_eof(scratch).expect("flac block") {
            for f in 0..block.duration() {
                decoded.push(block.sample(0, f) as i16);
                decoded.push(block.sample(1, f) as i16);
            }
            scratch = block.into_buffer();
        }
        assert_eq!(decoded, faded);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn filename_sanitization_extension_stripping_collision_and_tilde_expansion() {
        let dir = mk_temp_dir("names");
        assert_eq!(
            default_export_stem(Some("pneuma"), "2026-12-28_1200"),
            "pneuma-recall-2026-12-28_1200"
        );
        assert_eq!(
            default_export_stem(None, "2026-12-28_1200"),
            "recall-2026-12-28_1200"
        );
        assert_eq!(
            sanitize_export_stem("My Riff!!.FLAC.wav", "fallback"),
            "my-riff"
        );
        assert_eq!(sanitize_export_stem("   .wav  ", "song-1"), "song-1");

        let p1 = resolve_export_path(&dir, "Cool Riff.flac", "fb", RecallExportFormat::Flac);
        assert_eq!(p1.file_name().unwrap(), "cool-riff.flac");
        fs::write(&p1, b"x").unwrap();

        let p2 = resolve_export_path(&dir, "Cool Riff.wav", "fb", RecallExportFormat::Flac);
        assert_eq!(p2.file_name().unwrap(), "cool-riff-2.flac");
        fs::write(&p2, b"x").unwrap();

        let p3 = resolve_export_path(&dir, "Cool Riff", "fb", RecallExportFormat::Flac);
        assert_eq!(p3.file_name().unwrap(), "cool-riff-3.flac");

        let home = std::env::temp_dir().join("maple_tester");
        let def = home.join("Documents").join("BIAS-FX2").join("recalls");
        assert_eq!(expand_export_dir("", &home, &def), def);
        assert_eq!(
            expand_export_dir("~/music/riffs", &home, &def),
            home.join("music/riffs")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recall_engine_boundary_lifecycle_over_fake_audio_io() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        let hub =
            WetAudioHub::with_poll_interval(fake.clone(), CHUNK_FRAMES, Duration::from_millis(20));
        let (tx, rx) = mpsc::channel();
        let cb: RecallChangeCallback = Arc::new(move || {
            let _ = tx.send(());
        });

        let mut engine = RecallEngine::new(hub.clone(), true, 5, Some(cb));
        assert_eq!(hub.subscriber_count(), 1);
        assert!(engine.ring_is_allocated());

        // Push loud audio -> wakes SilenceGate and captures into ring.
        let loud = stereo_const(CHUNK_FRAMES, 0.25, -0.25);
        fake.push_frames(loud);
        let _ = rx.recv_timeout(Duration::from_secs(1));
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            if engine.ui_snapshot().filled_frames == CHUNK_FRAMES {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let snap_st = engine.ui_snapshot();
        assert_eq!(snap_st.status, RecallStatus::Capturing);
        assert_eq!(snap_st.filled_frames, CHUNK_FRAMES);
        assert_eq!(snap_st.live_added_frames, CHUNK_FRAMES as u64);

        // Simulate BIAS FX 2 exit -> status becomes NoBias, buffered audio preserved!
        fake.simulate_port_loss("BIAS FX 2 closed");
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            if engine.ui_snapshot().status == RecallStatus::NoBias {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(engine.ui_snapshot().status, RecallStatus::NoBias);
        assert_eq!(engine.ui_snapshot().filled_frames, CHUNK_FRAMES);

        // Reconnect and simulate offline re-amp -> SuppressedReamp preserves buffered audio.
        fake.simulate_reconnect("BIAS FX 2_x64:out_1", "BIAS FX 2_x64:out_2");
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            if engine.ui_snapshot().status != RecallStatus::NoBias {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        fake.simulate_reamp_start();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            if engine.ui_snapshot().status == RecallStatus::SuppressedReamp {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(engine.ui_snapshot().status, RecallStatus::SuppressedReamp);
        assert_eq!(engine.ui_snapshot().filled_frames, CHUNK_FRAMES);

        // Disable unsubscribes from hub and frees ring allocation.
        engine.set_enabled(false);
        assert_eq!(hub.subscriber_count(), 0);
        assert!(!engine.ring_is_allocated());

        // Re-enable allocates and resubscribes.
        engine.set_enabled(true);
        assert_eq!(hub.subscriber_count(), 1);
        assert!(engine.ring_is_allocated());
        engine.shutdown();
        assert_eq!(hub.subscriber_count(), 0);
    }

    #[test]
    fn audition_player_streams_frames_loops_and_stops() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        let mut player = RecallAuditionPlayer::new(fake.clone());
        let samples = Arc::new(stereo_sine_i16(CHUNK_FRAMES * 2, 220.0, 440.0, 0.4));
        let loop_flag = Arc::new(AtomicBool::new(false));
        let bounds = Arc::new(Mutex::new((0, CHUNK_FRAMES * 2)));
        let (done_tx, done_rx) = mpsc::channel();

        let seq = player
            .start(
                samples.clone(),
                0,
                loop_flag.clone(),
                bounds.clone(),
                move |ev| {
                    if let RecallAuditionEvent::Finished { seq } = ev {
                        let _ = done_tx.send(seq);
                    }
                },
            )
            .expect("start audition");

        let finished_seq = done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("audition finished");
        assert_eq!(finished_seq, seq);
        assert_eq!(fake.open_playback_count(), 1);
        assert_eq!(fake.playback_frames().len(), samples.len());
        assert_eq!(fake.playback_finish_count(), 1);
        player.clear_if_finished(seq);
        assert!(!player.is_playing());

        // Loop mode wraps past trim end until explicitly stopped mid-stream.
        let loop_flag_on = Arc::new(AtomicBool::new(true));
        let (prog_tx, prog_rx) = mpsc::channel();
        let _loop_seq = player
            .start(samples.clone(), 0, loop_flag_on, bounds, move |ev| {
                if let RecallAuditionEvent::Progress { .. } = ev {
                    let _ = prog_tx.send(());
                }
            })
            .expect("start looping audition");
        let mut saw_chunks = 0usize;
        while saw_chunks < 4 {
            prog_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("loop progress chunk");
            saw_chunks += 1;
        }
        assert!(player.is_playing());
        player.stop();
        assert!(!player.is_playing());
        assert!(fake.playback_frames().len() >= samples.len() * 2);
        assert!(fake.playback_stop_count() >= 1);
    }

    #[test]
    fn recall_session_manages_snapshot_bounds_loop_and_clear() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        let hub = WetAudioHub::new(fake, 256);
        let mut session = RecallSession::new(
            hub,
            false,
            2,
            RecallExportFormat::Flac,
            "/tmp".to_string(),
            None,
        );
        assert!(!session.enabled);
        assert_eq!(session.duration_mins, 2);
        assert!(session.snapshot.is_none());

        session.open_snapshot(120);
        assert!(session.snapshot.is_some());
        session.set_audition_loop(true);
        assert!(session.audition_loop);
        assert!(session.audition_loop_flag.load(Ordering::Acquire));

        session.sync_audition_bounds();
        assert_eq!(*session.audition_bounds.lock().unwrap(), (0, 0));

        session.clear_buffer();
        assert!(session.snapshot.is_none());
    }
}
