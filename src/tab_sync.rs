//! Pure-domain deterministic Tabs-to-audio sync verifier and calibrator.
//!
//! Zero `gtk4`, `libc`, or `std::process` dependencies (enforced by
//! `scripts/check-guardrails`). All DSP uses deterministic radix-2 FFTs,
//! zero randomness, and reuses `crate::gp_parser` + `crate::audio_codec`.

use crate::audio_codec::{AudioCodec, AudioDecodeSpec, SAMPLE_RATE};
use crate::bias_library::{BiasLibrary, PresetInfo};
use crate::gp_parser::{self, PlaybackSlot, SyncAnchor, TabPart, TabScore};
use crate::song_catalog::{PresetPartSync, SongCatalog};
use crate::util;
use serde_json::json;
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::io::Write;
use std::path::{Path, PathBuf};

const ONSET_HZ: usize = 100;
const ONSET_HOP: usize = 480; // 10 ms @ 48 kHz
const ONSET_WIN: usize = 1024;
const ONSET_BIN_MIN: usize = 1;
const ONSET_BIN_MAX: usize = 256; // ~12 kHz @ 48 kHz / 1024

const CHROMA_HZ: usize = 20; // 50 ms hop
const CHROMA_DECIM: usize = 12; // 48 kHz -> 4 kHz
const CHROMA_SR: f64 = 4_000.0;
const CHROMA_HOP: usize = 200; // 50 ms @ 4 kHz
const CHROMA_WIN: usize = 2048; // 1.953 Hz / bin
const LOWPASS_TAPS: usize = 24;

const SMOOTH_HALF_WIN_ONSET: usize = 50; // ±0.5 s @ 100 Hz
const ONSET_GAUSS_SIGMA_FRAMES: f64 = 2.0; // 20 ms @ 100 Hz
const ONSET_GAUSS_RADIUS: isize = 6; // ±60 ms @ 100 Hz
const ONSET_COARSE_SIGMA_FRAMES: f64 = 5.0; // 50 ms @ 100 Hz
const ONSET_COARSE_RADIUS: isize = 15; // ±150 ms @ 100 Hz

const VERIFY_WINDOW_S: f64 = 12.0;
const VERIFY_STEP_S: f64 = 6.0;
const VERIFY_MAX_LAG_S: f64 = 1.5;
const CONFIDENT_SNR_MIN: f64 = 2.8;
const MIN_WINDOW_ONSETS: usize = 4;
const MIN_WINDOW_CHROMA_FRAMES: usize = 10;

const DEFAULT_MAX_OFFSET_S: f64 = 30.0;
const COARSE_CLIP_S: f64 = 40.0;
const MAX_ANCHORS: usize = 10;
const MIN_ANCHOR_SPACING_BARS: i32 = 8;

/// Role of a `TabPart` for stem-to-part correlation pairing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartRole {
    Percussion,
    Bass,
    Guitar,
}

/// Extracted deterministic audio features for a single stem or full mix.
#[derive(Clone, Debug, Default)]
pub struct AudioChannelFeatures {
    /// Onset strength envelope at `100 Hz`, locally mean-subtracted and RMS-normalized.
    pub onset: Vec<f64>,
    /// 12-bin pitch-class chroma at `20 Hz` (empty for drums).
    pub chroma: Vec<[f64; 12]>,
}

/// Audio features extracted from all available stems for a Song.
#[derive(Clone, Debug, Default)]
pub struct AudioFeatures {
    pub duration_s: f64,
    pub full: Option<AudioChannelFeatures>,
    pub drums: Option<AudioChannelFeatures>,
    pub bass: Option<AudioChannelFeatures>,
    pub guitar: Option<AudioChannelFeatures>,
}

/// Per-window deterministic sync diagnostic.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowDiagnostic {
    pub start_s: f64,
    pub end_s: f64,
    pub tab_raw_center_s: f64,
    pub bar_start: i32,
    pub bar_end: i32,
    pub pass_start: i32,
    pub pass_end: i32,
    pub best_lag_ms: f64,
    pub onset_snr: f64,
    pub zero_lag_corr: f64,
    pub peak_corr: f64,
    pub chroma_cos_at_zero: f64,
    pub confident: bool,
}

/// Failure classification returned when `verify_sync` does not pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailReason {
    PitchMismatch,
    StructuralMismatch,
    NeedsOffset,
    NeedsAnchors,
}

impl FailReason {
    pub fn as_str(self) -> &'static str {
        match self {
            FailReason::PitchMismatch => "pitch_mismatch",
            FailReason::StructuralMismatch => "structural_mismatch",
            FailReason::NeedsOffset => "needs_offset",
            FailReason::NeedsAnchors => "needs_anchors",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FailReason::PitchMismatch => "Pitch mismatch",
            FailReason::StructuralMismatch => "Structural mismatch",
            FailReason::NeedsOffset => "Needs offset",
            FailReason::NeedsAnchors => "Needs sync anchors",
        }
    }
}

/// Verdict of deterministic sync verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncVerdict {
    Pass,
    Fail(FailReason),
}

/// Complete report produced by `verify_sync`.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncReport {
    pub verdict: SyncVerdict,
    pub offset: f64,
    pub sync_anchors: Vec<SyncAnchor>,
    pub has_pitched_parts: bool,
    pub global_chroma_cos: f64,
    pub global_chroma_z: f64,
    pub detected_semitone_shift: i32,
    pub active_windows: usize,
    pub confident_windows: usize,
    pub confident_ratio: f64,
    pub median_abs_lag_ms: f64,
    pub median_signed_lag_ms: f64,
    pub p90_abs_lag_ms: f64,
    pub max_abs_lag_ms: f64,
    pub max_adjacent_jump_ms: f64,
    pub median_onset_snr: f64,
    pub windows: Vec<WindowDiagnostic>,
}

/// Output of `calibrate_sync` including fresh re-verification.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationReport {
    pub initial_report: SyncReport,
    pub calibrated_offset: f64,
    pub calibrated_sync_anchors: Vec<SyncAnchor>,
    pub calibrated_report: SyncReport,
}

#[derive(Clone, Copy, Debug)]
pub struct ChromaBand {
    min_hz: f64,
    max_hz: f64,
}

const BAND_BASS: ChromaBand = ChromaBand {
    min_hz: 35.0,
    max_hz: 500.0,
};
const BAND_GUITAR: ChromaBand = ChromaBand {
    min_hz: 75.0,
    max_hz: 1500.0,
};
const BAND_FULL: ChromaBand = ChromaBand {
    min_hz: 40.0,
    max_hz: 1500.0,
};

/// Classify a `TabPart` into Percussion, Bass, or Guitar/other pitched.
pub fn classify_part_role(part: &TabPart) -> PartRole {
    if part.is_percussion {
        return PartRole::Percussion;
    }
    let name_lower = part.name.to_ascii_lowercase();
    let is_bass_by_tuning = part.is_fretted
        && part.string_count <= 5
        && part
            .tuning_midi
            .iter()
            .copied()
            .min()
            .is_some_and(|m| m <= 35);
    if name_lower.contains("bass") || is_bass_by_tuning {
        PartRole::Bass
    } else {
        PartRole::Guitar
    }
}

/// Iterative radix-2 Cooley-Tukey FFT (deterministic, zero allocation).
pub fn fft_in_place(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    assert_eq!(n, im.len(), "FFT buffers must have equal length");
    assert!(n.is_power_of_two(), "FFT length must be a power of two");
    if n <= 1 {
        return;
    }

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let ang = sign * 2.0 * PI / len as f64;
        let wlen_re = ang.cos();
        let wlen_im = ang.sin();
        let half = len >> 1;
        for i in (0..n).step_by(len) {
            let mut w_re = 1.0;
            let mut w_im = 0.0;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
        }
        len <<= 1;
    }

    if inverse {
        let inv_n = 1.0 / n as f64;
        for x in re.iter_mut() {
            *x *= inv_n;
        }
        for x in im.iter_mut() {
            *x *= inv_n;
        }
    }
}

fn hann_window(n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![1.0; n];
    }
    let denom = (n - 1) as f64;
    (0..n)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos()))
        .collect()
}

fn lowpass_kernel_24() -> [f64; LOWPASS_TAPS] {
    // 24-tap Hann-windowed sinc lowpass for 12x decimation (cutoff ~1600 Hz @ 48 kHz)
    let fc = 1600.0 / SAMPLE_RATE as f64;
    let mid = (LOWPASS_TAPS - 1) as f64 * 0.5;
    let mut k = [0.0f64; LOWPASS_TAPS];
    let mut sum = 0.0;
    for (i, slot) in k.iter_mut().enumerate() {
        let x = i as f64 - mid;
        let sinc = if x.abs() < 1e-9 {
            2.0 * fc
        } else {
            (2.0 * PI * fc * x).sin() / (PI * x)
        };
        let win = 0.5 * (1.0 - (2.0 * PI * i as f64 / (LOWPASS_TAPS - 1) as f64).cos());
        let val = sinc * win;
        *slot = val;
        sum += val;
    }
    if sum.abs() > 1e-9 {
        for v in &mut k {
            *v /= sum;
        }
    }
    k
}

fn subtract_moving_average_and_clamp(data: &mut [f64], half_win: usize) {
    let n = data.len();
    if n == 0 {
        return;
    }
    let mut prefix = Vec::with_capacity(n + 1);
    prefix.push(0.0);
    let mut acc = 0.0;
    for &x in data.iter() {
        acc += x;
        prefix.push(acc);
    }
    for (i, val) in data.iter_mut().enumerate() {
        let lo = i.saturating_sub(half_win);
        let hi = (i + half_win + 1).min(n);
        let mean = (prefix[hi] - prefix[lo]) / (hi - lo).max(1) as f64;
        *val = (*val - mean).max(0.0);
    }
}

fn normalize_rms_in_place(data: &mut [f64]) {
    if data.is_empty() {
        return;
    }
    let sum_sq: f64 = data.iter().map(|&x| x * x).sum();
    let rms = (sum_sq / data.len() as f64).sqrt();
    if rms > 1e-9 {
        let inv = 1.0 / rms;
        for x in data.iter_mut() {
            *x *= inv;
        }
    }
}

fn normalize_l2_12(v: &mut [f64; 12]) {
    let norm = v.iter().map(|&x| x * x).sum::<f64>().sqrt();
    if norm > 1e-6 {
        let inv = 1.0 / norm;
        for x in v.iter_mut() {
            *x *= inv;
        }
    } else {
        *v = [0.0; 12];
    }
}

fn compute_onset_from_mono(mono: &[f64]) -> Vec<f64> {
    if mono.is_empty() {
        return Vec::new();
    }
    let win = hann_window(ONSET_WIN);
    let mut re = vec![0.0; ONSET_WIN];
    let mut im = vec![0.0; ONSET_WIN];
    let n_bins = ONSET_BIN_MAX - ONSET_BIN_MIN;
    let mut prev_mag = vec![0.0; n_bins];
    let half_win = ONSET_WIN / 2;
    let n_frames = mono.len() / ONSET_HOP + 1;
    let mut flux = Vec::with_capacity(n_frames);

    for f in 0..n_frames {
        // Center frame `f` at sample `f * ONSET_HOP` (exact t = f / ONSET_HZ).
        let center = (f * ONSET_HOP) as isize;
        let start = center - half_win as isize;
        for i in 0..ONSET_WIN {
            let si = start + i as isize;
            let sample = if si >= 0 && (si as usize) < mono.len() {
                mono[si as usize]
            } else {
                0.0
            };
            re[i] = sample * win[i];
            im[i] = 0.0;
        }
        fft_in_place(&mut re, &mut im, false);
        let mut s = 0.0;
        for (k, pm) in prev_mag.iter_mut().enumerate().take(n_bins) {
            let b = ONSET_BIN_MIN + k;
            let mag = (re[b] * re[b] + im[b] * im[b]).sqrt();
            let lm = (1.0 + 10.0 * mag).ln();
            if f > 0 {
                let d = lm - *pm;
                if d > 0.0 {
                    s += d;
                }
            }
            *pm = lm;
        }
        flux.push(s);
    }

    subtract_moving_average_and_clamp(&mut flux, SMOOTH_HALF_WIN_ONSET);
    normalize_rms_in_place(&mut flux);
    flux
}

fn decimate_12x(mono: &[f64]) -> Vec<f64> {
    if mono.is_empty() {
        return Vec::new();
    }
    let kernel = lowpass_kernel_24();
    let half_taps = (LOWPASS_TAPS / 2) as isize;
    let out_len = mono.len() / CHROMA_DECIM + 1;
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let center = (idx * CHROMA_DECIM) as isize;
        let base = center - half_taps;
        let mut acc = 0.0;
        for (j, &coeff) in kernel.iter().enumerate() {
            let si = base + j as isize;
            if si >= 0 && (si as usize) < mono.len() {
                acc += mono[si as usize] * coeff;
            }
        }
        out.push(acc);
    }
    out
}

fn compute_chroma_from_mono(mono: &[f64], band: ChromaBand) -> Vec<[f64; 12]> {
    let dec = decimate_12x(mono);
    if dec.is_empty() {
        return Vec::new();
    }
    let win = hann_window(CHROMA_WIN);
    let freq_per_bin = CHROMA_SR / CHROMA_WIN as f64;
    let bin_lo = ((band.min_hz / freq_per_bin).floor() as usize).max(1);
    let bin_hi = ((band.max_hz / freq_per_bin).ceil() as usize).min(CHROMA_WIN / 2 - 1);

    let bin_pcs: Vec<usize> = (bin_lo..=bin_hi)
        .map(|b| {
            let freq = b as f64 * freq_per_bin;
            let midi = (69.0 + 12.0 * (freq / 440.0).log2()).round() as i32;
            midi.rem_euclid(12) as usize
        })
        .collect();

    let mut re = vec![0.0; CHROMA_WIN];
    let mut im = vec![0.0; CHROMA_WIN];
    let half_win = CHROMA_WIN / 2;
    let n_frames = dec.len() / CHROMA_HOP + 1;
    let mut chroma = Vec::with_capacity(n_frames);

    for f in 0..n_frames {
        // Center frame `f` at decimated sample `f * CHROMA_HOP` (exact t = f / CHROMA_HZ).
        let center = (f * CHROMA_HOP) as isize;
        let start = center - half_win as isize;
        for i in 0..CHROMA_WIN {
            let si = start + i as isize;
            let sample = if si >= 0 && (si as usize) < dec.len() {
                dec[si as usize]
            } else {
                0.0
            };
            re[i] = sample * win[i];
            im[i] = 0.0;
        }
        fft_in_place(&mut re, &mut im, false);
        let mut frame = [0.0f64; 12];
        for (offset, &pc) in bin_pcs.iter().enumerate() {
            let b = bin_lo + offset;
            let mag = (re[b] * re[b] + im[b] * im[b]).sqrt();
            frame[pc] += mag;
        }
        normalize_l2_12(&mut frame);
        chroma.push(frame);
    }
    chroma
}

/// Extract deterministic onset & chroma features from an in-memory 48 kHz mono buffer.
pub fn extract_channel_features_from_mono(
    mono: &[f64],
    chroma_band: Option<ChromaBand>,
) -> AudioChannelFeatures {
    let onset = compute_onset_from_mono(mono);
    let chroma = chroma_band
        .map(|b| compute_chroma_from_mono(mono, b))
        .unwrap_or_default();
    AudioChannelFeatures { onset, chroma }
}

fn read_track_mono_f64(path: &Path, codec: &dyn AudioCodec) -> Result<Vec<f64>, String> {
    let mut stream = codec.open_stream(&AudioDecodeSpec::new(path))?;
    let mut mono = Vec::new();
    while let Some(chunk) = stream.next_chunk(4096)? {
        mono.reserve(chunk.len() / 2);
        for frame in chunk.as_chunks::<2>().0 {
            mono.push(0.5 * (frame[0] as f64 + frame[1] as f64));
        }
    }
    Ok(mono)
}

/// Extract audio features from all available Audio Mixes in `tracks` using the
/// unified [`AudioCodec`] seam (supporting lossless FLAC, WAV, and lossy Song Bundles).
pub fn extract_audio_features_from_tracks_with_codec(
    tracks: &BTreeMap<String, PathBuf>,
    codec: &dyn AudioCodec,
) -> Result<AudioFeatures, String> {
    let mut out = AudioFeatures::default();
    let specs: [(&str, Option<ChromaBand>); 4] = [
        ("full", Some(BAND_FULL)),
        ("drums", None),
        ("bass", Some(BAND_BASS)),
        ("guitar", Some(BAND_GUITAR)),
    ];
    for (name, band) in specs {
        let Some(path) = tracks.get(name) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let mono = read_track_mono_f64(path, codec)?;
        let dur_s = mono.len() as f64 / SAMPLE_RATE as f64;
        if dur_s > out.duration_s {
            out.duration_s = dur_s;
        }
        let feat = extract_channel_features_from_mono(&mono, band);
        match name {
            "full" => out.full = Some(feat),
            "drums" => out.drums = Some(feat),
            "bass" => out.bass = Some(feat),
            "guitar" => out.guitar = Some(feat),
            _ => {}
        }
    }
    if out.full.is_none() && out.drums.is_none() && out.bass.is_none() && out.guitar.is_none() {
        return Err("No readable Audio Mix tracks found for Song".to_string());
    }
    Ok(out)
}

fn convolve_gaussian(impulses: &[f64], sigma_frames: f64, radius: isize) -> Vec<f64> {
    let n = impulses.len();
    if n == 0 {
        return Vec::new();
    }
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut ksum = 0.0;
    for d in -radius..=radius {
        let v = (-0.5 * (d as f64 / sigma_frames).powi(2)).exp();
        kernel.push(v);
        ksum += v;
    }
    for v in &mut kernel {
        *v /= ksum;
    }
    let mut out = vec![0.0; n];
    for (i, &amp) in impulses.iter().enumerate() {
        if amp <= 0.0 {
            continue;
        }
        for (ki, &kv) in kernel.iter().enumerate() {
            let j = i as isize + (ki as isize - radius);
            if j >= 0 && (j as usize) < n {
                out[j as usize] += amp * kv;
            }
        }
    }
    out
}

#[derive(Clone, Debug)]
struct TabOnsetEvent {
    time_s: f64,
    weight: f64,
}

#[derive(Clone, Debug)]
struct TabChromaEvent {
    start_s: f64,
    end_s: f64,
    pc: usize,
}

#[derive(Clone, Debug, Default)]
struct TabRoleFeatures {
    onsets: Vec<TabOnsetEvent>,
    chroma: Vec<TabChromaEvent>,
}

#[derive(Clone, Debug, Default)]
struct TabFeatures {
    percussion: TabRoleFeatures,
    bass: TabRoleFeatures,
    guitar: TabRoleFeatures,
    all: TabRoleFeatures,
    all_pitched: TabRoleFeatures,
    has_pitched_parts: bool,
    first_active_s: f64,
    last_active_s: f64,
}

fn collect_tab_features(score: &TabScore, timed_slots: &[PlaybackSlot]) -> TabFeatures {
    let mut out = TabFeatures {
        first_active_s: f64::INFINITY,
        last_active_s: 0.0,
        ..Default::default()
    };

    for part in &score.parts {
        let role = classify_part_role(part);
        if role != PartRole::Percussion {
            out.has_pitched_parts = true;
        }
        for slot in timed_slots {
            let Some(measure) = part.measures.get(slot.measure_idx) else {
                continue;
            };
            let slot_dur = (slot.end_time - slot.start_time).max(0.01);
            let beat_q = slot.beat_quarters.max(0.25);
            for beat in &measure.beats {
                if beat.rest || beat.notes.is_empty() {
                    continue;
                }
                let t0 = slot.start_time + beat.start_frac * slot_dur;
                let avail = (1.0 - beat.start_frac).max(0.001);
                let frac_dur = (beat.dur_quarters / beat_q).clamp(0.02_f64.min(avail), avail);
                let t1 = slot.start_time + (beat.start_frac + frac_dur) * slot_dur;
                if t0 < out.first_active_s {
                    out.first_active_s = t0;
                }
                if t1 > out.last_active_s {
                    out.last_active_s = t1;
                }

                let all_tied = beat.notes.iter().all(|n| n.tied);
                if !all_tied {
                    let weight = if role == PartRole::Percussion
                        && beat
                            .notes
                            .iter()
                            .any(|n| matches!(n.midi, Some(35 | 36 | 38 | 40)))
                    {
                        1.5
                    } else if beat.start_frac < 1e-3 {
                        1.3
                    } else if beat.notes.iter().all(|n| n.ghost) {
                        0.4
                    } else {
                        1.0
                    };
                    let ev = TabOnsetEvent { time_s: t0, weight };
                    match role {
                        PartRole::Percussion => out.percussion.onsets.push(ev.clone()),
                        PartRole::Bass => out.bass.onsets.push(ev.clone()),
                        PartRole::Guitar => out.guitar.onsets.push(ev.clone()),
                    }
                    out.all.onsets.push(ev);
                }

                if role != PartRole::Percussion {
                    for note in &beat.notes {
                        if let Some(midi) = note.midi {
                            let cev = TabChromaEvent {
                                start_s: t0,
                                end_s: t1,
                                pc: midi.rem_euclid(12) as usize,
                            };
                            match role {
                                PartRole::Bass => out.bass.chroma.push(cev.clone()),
                                PartRole::Guitar => out.guitar.chroma.push(cev.clone()),
                                PartRole::Percussion => {}
                            }
                            out.all_pitched.chroma.push(cev);
                        }
                    }
                }
            }
        }
    }

    if !out.first_active_s.is_finite() {
        out.first_active_s = 0.0;
    }
    out
}

fn render_onset_envelope(
    events: &[TabOnsetEvent],
    len_frames: usize,
    sigma_frames: f64,
    radius: isize,
) -> Vec<f64> {
    if len_frames == 0 {
        return Vec::new();
    }
    let mut impulses = vec![0.0; len_frames];
    for ev in events {
        let idx = (ev.time_s * ONSET_HZ as f64).round() as isize;
        if idx >= 0 && (idx as usize) < len_frames {
            impulses[idx as usize] += ev.weight;
        }
    }
    let mut env = convolve_gaussian(&impulses, sigma_frames, radius);
    subtract_moving_average_and_clamp(&mut env, SMOOTH_HALF_WIN_ONSET);
    normalize_rms_in_place(&mut env);
    env
}

fn render_chroma_frames(events: &[TabChromaEvent], len_frames: usize) -> Vec<[f64; 12]> {
    let mut frames = vec![[0.0f64; 12]; len_frames];
    if len_frames == 0 {
        return frames;
    }
    for ev in events {
        let f0 = (ev.start_s * CHROMA_HZ as f64).floor().max(0.0) as usize;
        let f1 = (ev.end_s * CHROMA_HZ as f64).ceil().max(f0 as f64 + 1.0) as usize;
        let f1 = f1.min(len_frames);
        for frame in frames.iter_mut().take(f1).skip(f0) {
            frame[ev.pc] += 1.0;
        }
    }
    for frame in &mut frames {
        normalize_l2_12(frame);
    }
    frames
}

fn count_onsets_in(events: &[TabOnsetEvent], t0: f64, t1: f64) -> usize {
    events
        .iter()
        .filter(|e| e.time_s >= t0 && e.time_s < t1)
        .count()
}

fn count_active_chroma_frames(frames: &[[f64; 12]], f0: usize, f1: usize) -> usize {
    let hi = f1.min(frames.len());
    frames[f0.min(hi)..hi]
        .iter()
        .filter(|v| v.iter().any(|&x| x > 0.0))
        .count()
}

/// Pearson correlation between `audio[s_idx + lag]` and `tab[s_idx]` over `t0..t1`.
/// Positive `lag` means audio occurs later than tab (`lag = audio_time - tab_time`).
fn pearson_at_lag(audio: &[f64], tab: &[f64], f0: usize, f1: usize, lag: isize) -> Option<f64> {
    let n_a = audio.len() as isize;
    let hi = f1.min(tab.len());
    let lo = f0.min(hi);
    let mut sum_a = 0.0;
    let mut sum_t = 0.0;
    let mut count = 0usize;
    for (i, &tv) in tab.iter().enumerate().take(hi).skip(lo) {
        let ai = i as isize + lag;
        if ai >= 0 && ai < n_a {
            sum_a += audio[ai as usize];
            sum_t += tv;
            count += 1;
        }
    }
    if count < 8 {
        return None;
    }
    let inv_n = 1.0 / count as f64;
    let mean_a = sum_a * inv_n;
    let mean_t = sum_t * inv_n;
    let mut num = 0.0;
    let mut da2 = 0.0;
    let mut dt2 = 0.0;
    for (i, &tv) in tab.iter().enumerate().take(hi).skip(lo) {
        let ai = i as isize + lag;
        if ai >= 0 && ai < n_a {
            let da = audio[ai as usize] - mean_a;
            let dt = tv - mean_t;
            num += da * dt;
            da2 += da * da;
            dt2 += dt * dt;
        }
    }
    let denom = (da2 * dt2).sqrt();
    if denom <= 1e-12 {
        return None;
    }
    Some((num / denom).clamp(-1.0, 1.0))
}

/// Mean cosine similarity between `audio[i + lag]` and `tab[i]` over active tab frames.
fn chroma_cosine_at_lag(
    audio: &[[f64; 12]],
    tab: &[[f64; 12]],
    f0: usize,
    f1: usize,
    lag: isize,
    pc_shift: usize,
) -> Option<f64> {
    let n_a = audio.len() as isize;
    let hi = f1.min(tab.len());
    let lo = f0.min(hi);
    let mut sum = 0.0;
    let mut count = 0usize;
    for (i, tv) in tab.iter().enumerate().take(hi).skip(lo) {
        if !tv.iter().any(|&x| x > 0.0) {
            continue;
        }
        let ai = i as isize + lag;
        if ai < 0 || ai >= n_a {
            continue;
        }
        let av = &audio[ai as usize];
        if !av.iter().any(|&x| x > 0.0) {
            continue;
        }
        let mut dot = 0.0;
        for pc in 0..12 {
            dot += av[pc] * tv[(pc + 12 - pc_shift) % 12];
        }
        sum += dot;
        count += 1;
    }
    if count < MIN_WINDOW_CHROMA_FRAMES / 2 {
        return None;
    }
    Some(sum / count as f64)
}

struct OnsetChannelPair<'a> {
    audio: &'a [f64],
    tab: Vec<f64>,
    tab_events: &'a [TabOnsetEvent],
    weight: f64,
}

struct ChromaChannelPair<'a> {
    audio: &'a [[f64; 12]],
    tab: Vec<[f64; 12]>,
    weight: f64,
}

fn build_onset_pairs<'a>(
    audio: &'a AudioFeatures,
    tab: &'a TabFeatures,
    len_frames: usize,
    sigma_frames: f64,
    radius: isize,
) -> Vec<OnsetChannelPair<'a>> {
    let has_stems = audio.drums.is_some() || audio.bass.is_some() || audio.guitar.is_some();
    let mut pairs = Vec::new();
    if let Some(ref ch) = audio.drums
        && !ch.onset.is_empty()
        && !tab.percussion.onsets.is_empty()
    {
        pairs.push(OnsetChannelPair {
            audio: &ch.onset,
            tab: render_onset_envelope(&tab.percussion.onsets, len_frames, sigma_frames, radius),
            tab_events: &tab.percussion.onsets,
            weight: 1.0,
        });
    }
    if let Some(ref ch) = audio.bass
        && !ch.onset.is_empty()
        && !tab.bass.onsets.is_empty()
    {
        pairs.push(OnsetChannelPair {
            audio: &ch.onset,
            tab: render_onset_envelope(&tab.bass.onsets, len_frames, sigma_frames, radius),
            tab_events: &tab.bass.onsets,
            weight: 0.8,
        });
    }
    if let Some(ref ch) = audio.guitar
        && !ch.onset.is_empty()
        && !tab.guitar.onsets.is_empty()
    {
        pairs.push(OnsetChannelPair {
            audio: &ch.onset,
            tab: render_onset_envelope(&tab.guitar.onsets, len_frames, sigma_frames, radius),
            tab_events: &tab.guitar.onsets,
            weight: 0.7,
        });
    }
    if let Some(ref ch) = audio.full
        && !ch.onset.is_empty()
        && !tab.all.onsets.is_empty()
    {
        pairs.push(OnsetChannelPair {
            audio: &ch.onset,
            tab: render_onset_envelope(&tab.all.onsets, len_frames, sigma_frames, radius),
            tab_events: &tab.all.onsets,
            weight: if has_stems { 0.5 } else { 1.0 },
        });
    }
    pairs
}

fn build_chroma_pairs<'a>(
    audio: &'a AudioFeatures,
    tab: &'a TabFeatures,
    len_frames: usize,
) -> Vec<ChromaChannelPair<'a>> {
    let has_stems = audio.bass.is_some() || audio.guitar.is_some();
    let mut pairs = Vec::new();
    if let Some(ref ch) = audio.bass
        && !ch.chroma.is_empty()
        && !tab.bass.chroma.is_empty()
    {
        pairs.push(ChromaChannelPair {
            audio: &ch.chroma,
            tab: render_chroma_frames(&tab.bass.chroma, len_frames),
            weight: 1.0,
        });
    }
    if let Some(ref ch) = audio.guitar
        && !ch.chroma.is_empty()
        && !tab.guitar.chroma.is_empty()
    {
        pairs.push(ChromaChannelPair {
            audio: &ch.chroma,
            tab: render_chroma_frames(&tab.guitar.chroma, len_frames),
            weight: 0.9,
        });
    }
    if let Some(ref ch) = audio.full
        && !ch.chroma.is_empty()
        && !tab.all_pitched.chroma.is_empty()
    {
        pairs.push(ChromaChannelPair {
            audio: &ch.chroma,
            tab: render_chroma_frames(&tab.all_pitched.chroma, len_frames),
            weight: if has_stems { 0.6 } else { 1.0 },
        });
    }
    pairs
}

fn combined_onset_corr(
    pairs: &[OnsetChannelPair<'_>],
    t0: f64,
    t1: f64,
    lag: isize,
) -> Option<f64> {
    let f0 = (t0 * ONSET_HZ as f64).floor().max(0.0) as usize;
    let f1 = (t1 * ONSET_HZ as f64).ceil().max(f0 as f64 + 1.0) as usize;
    let mut w_sum = 0.0;
    let mut c_sum = 0.0;
    for p in pairs {
        if count_onsets_in(p.tab_events, t0, t1) < MIN_WINDOW_ONSETS {
            continue;
        }
        if let Some(c) = pearson_at_lag(p.audio, &p.tab, f0, f1, lag) {
            c_sum += c * p.weight;
            w_sum += p.weight;
        }
    }
    if w_sum <= 0.0 {
        None
    } else {
        Some(c_sum / w_sum)
    }
}

fn coarse_chroma_cos_with_coverage(
    pairs: &[ChromaChannelPair<'_>],
    t0: f64,
    t1: f64,
    lag_frames: isize,
) -> f64 {
    let f0 = (t0 * CHROMA_HZ as f64).floor().max(0.0) as usize;
    let f1 = (t1 * CHROMA_HZ as f64).ceil().max(f0 as f64 + 1.0) as usize;
    let mut w_sum = 0.0;
    let mut c_sum = 0.0;
    for p in pairs {
        let hi = f1.min(p.tab.len());
        let lo = f0.min(hi);
        let tab_active = p.tab[lo..hi]
            .iter()
            .filter(|v| v.iter().any(|&x| x > 0.0))
            .count();
        if tab_active < MIN_WINDOW_CHROMA_FRAMES {
            continue;
        }
        let n_a = p.audio.len() as isize;
        let mut dot_sum = 0.0;
        for (i, tv) in p.tab.iter().enumerate().take(hi).skip(lo) {
            if !tv.iter().any(|&x| x > 0.0) {
                continue;
            }
            let ai = i as isize + lag_frames;
            if ai < 0 || ai >= n_a {
                continue;
            }
            let av = &p.audio[ai as usize];
            for pc in 0..12 {
                dot_sum += av[pc] * tv[pc];
            }
        }
        // Divide by total active tab frames so shifting active tab notes into
        // out-of-bounds/silent audio is naturally penalized.
        c_sum += (dot_sum / tab_active as f64) * p.weight;
        w_sum += p.weight;
    }
    if w_sum <= 0.0 { 0.0 } else { c_sum / w_sum }
}

fn combined_chroma_cos(
    pairs: &[ChromaChannelPair<'_>],
    t0: f64,
    t1: f64,
    lag_frames: isize,
    pc_shift: usize,
) -> Option<f64> {
    let f0 = (t0 * CHROMA_HZ as f64).floor().max(0.0) as usize;
    let f1 = (t1 * CHROMA_HZ as f64).ceil().max(f0 as f64 + 1.0) as usize;
    let mut w_sum = 0.0;
    let mut c_sum = 0.0;
    for p in pairs {
        if count_active_chroma_frames(&p.tab, f0, f1) < MIN_WINDOW_CHROMA_FRAMES {
            continue;
        }
        if let Some(c) = chroma_cosine_at_lag(p.audio, &p.tab, f0, f1, lag_frames, pc_shift) {
            c_sum += c * p.weight;
            w_sum += p.weight;
        }
    }
    if w_sum <= 0.0 {
        None
    } else {
        Some(c_sum / w_sum)
    }
}

fn mean_and_std(vals: &[f64]) -> (f64, f64) {
    if vals.is_empty() {
        return (0.0, 0.0);
    }
    let inv = 1.0 / vals.len() as f64;
    let mean = vals.iter().sum::<f64>() * inv;
    let var = vals.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() * inv;
    (mean, var.sqrt())
}

fn z_scores(vals: &[f64]) -> Vec<f64> {
    let (m, s) = mean_and_std(vals);
    if s <= 1e-9 {
        return vec![0.0; vals.len()];
    }
    vals.iter().map(|&v| (v - m) / s).collect()
}

fn median(mut vals: Vec<f64>) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let mid = vals.len() / 2;
    if vals.len().is_multiple_of(2) {
        0.5 * (vals[mid - 1] + vals[mid])
    } else {
        vals[mid]
    }
}

fn percentile(mut vals: Vec<f64>, p: f64) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let idx = ((vals.len() - 1) as f64 * p.clamp(0.0, 1.0)).round() as usize;
    vals[idx.min(vals.len() - 1)]
}

fn round_cs(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn slots_covering_range(slots: &[PlaybackSlot], t0: f64, t1: f64) -> (i32, i32, i32, i32) {
    let mut first = None;
    let mut last = None;
    for s in slots {
        if s.end_time >= t0 && s.start_time <= t1 {
            if first.is_none() {
                first = Some((s.bar_number, s.pass_num));
            }
            last = Some((s.bar_number, s.pass_num));
        }
    }
    let (bs, ps) = first.unwrap_or((1, 1));
    let (be, pe) = last.unwrap_or((bs, ps));
    (bs, be, ps, pe)
}

fn global_chroma_stats(
    chroma_pairs: &[ChromaChannelPair<'_>],
    t0: f64,
    t1: f64,
) -> (f64, f64, i32) {
    if chroma_pairs.is_empty() {
        return (0.0, 0.0, 0);
    }
    let zero_cos = combined_chroma_cos(chroma_pairs, t0, t1, 0, 0).unwrap_or(0.0);
    // Background distribution across lags [-10 s, +10 s] step 0.25 s (5 frames @ 20 Hz), excluding |lag| < 0.5 s
    let mut bg = Vec::new();
    let max_lag_frames = 10 * CHROMA_HZ as isize;
    let step_frames = 5isize;
    let excl_frames = (CHROMA_HZ / 2) as isize;
    let mut lag = -max_lag_frames;
    while lag <= max_lag_frames {
        if lag.abs() >= excl_frames
            && let Some(c) = combined_chroma_cos(chroma_pairs, t0, t1, lag, 0)
        {
            bg.push(c);
        }
        lag += step_frames;
    }
    let (bg_mean, bg_std) = mean_and_std(&bg);
    let z = if bg_std > 1e-6 {
        (zero_cos - bg_mean) / bg_std
    } else if zero_cos > 0.5 {
        10.0
    } else {
        0.0
    };

    // Diagnostic: find best circular pitch-class shift 0..12
    let mut best_shift = 0usize;
    let mut best_cos = zero_cos;
    for s in 1..12 {
        if let Some(c) = combined_chroma_cos(chroma_pairs, t0, t1, 0, s)
            && c > best_cos
        {
            best_cos = c;
            best_shift = s;
        }
    }
    let signed_shift = if best_shift > 6 {
        best_shift as i32 - 12
    } else {
        best_shift as i32
    };
    (zero_cos, z, signed_shift)
}

/// Deterministically verify whether `score` (with `offset` & `sync_anchors`) is synced to `audio`.
pub fn verify_sync(
    audio: &AudioFeatures,
    score: &TabScore,
    base_slots: &[PlaybackSlot],
    offset: f64,
    sync_anchors: &[SyncAnchor],
) -> SyncReport {
    let timed_slots = gp_parser::compute_slot_timings(base_slots, sync_anchors, offset);
    let tab = collect_tab_features(score, &timed_slots);

    let span_end = tab.last_active_s.min(audio.duration_s);
    let span_start = tab.first_active_s.max(0.0);
    let onset_len =
        ((tab.last_active_s.max(audio.duration_s) + 2.0) * ONSET_HZ as f64).ceil() as usize;
    let chroma_len =
        ((tab.last_active_s.max(audio.duration_s) + 2.0) * CHROMA_HZ as f64).ceil() as usize;

    let onset_pairs = build_onset_pairs(
        audio,
        &tab,
        onset_len,
        ONSET_GAUSS_SIGMA_FRAMES,
        ONSET_GAUSS_RADIUS,
    );
    let chroma_pairs = build_chroma_pairs(audio, &tab, chroma_len);

    let (global_chroma_cos, global_chroma_z, detected_semitone_shift) =
        global_chroma_stats(&chroma_pairs, span_start, span_end);

    let max_lag_frames = (VERIFY_MAX_LAG_S * ONSET_HZ as f64).round() as isize;
    let mut windows = Vec::new();
    let mut w_start = span_start;
    let effective_end = span_end.max(span_start);
    let win_len = VERIFY_WINDOW_S.min((effective_end - span_start).max(1.0));

    loop {
        let w_end = (w_start + win_len).min(effective_end);
        if w_end - w_start < 4.0 && !windows.is_empty() {
            break;
        }
        // Precompute local chroma curve at 50 ms resolution across [-VERIFY_MAX_LAG_S, +VERIFY_MAX_LAG_S]
        let min_lc = (-max_lag_frames as f64 / 5.0).floor() as isize - 1;
        let max_lc = (max_lag_frames as f64 / 5.0).ceil() as isize + 1;
        let mut chroma_curve = Vec::new();
        if !chroma_pairs.is_empty() {
            chroma_curve.reserve((max_lc - min_lc + 1) as usize);
            for lc in min_lc..=max_lc {
                chroma_curve
                    .push(combined_chroma_cos(&chroma_pairs, w_start, w_end, lc, 0).unwrap_or(0.0));
            }
        }

        let mut curve = Vec::with_capacity((2 * max_lag_frames + 1) as usize);
        let mut lags_o = Vec::with_capacity((2 * max_lag_frames + 1) as usize);
        let mut zero_corr = None;
        let mut best_lag = 0isize;
        let mut best_combined = f64::NEG_INFINITY;
        let mut best_onset = f64::NEG_INFINITY;
        for lag in -max_lag_frames..=max_lag_frames {
            if let Some(o) = combined_onset_corr(&onset_pairs, w_start, w_end, lag) {
                if lag == 0 {
                    zero_corr = Some(o);
                }
                let c = interp_chroma_at_onset_lag(&chroma_curve, min_lc, lag);
                let score = o + 0.15 * c;
                if score > best_combined {
                    best_combined = score;
                    best_lag = lag;
                    best_onset = o;
                }
                curve.push(o);
                lags_o.push(lag);
            }
        }
        if curve.len() >= 10 {
            let (m, s) = mean_and_std(&curve);
            // Near-zero beat-alias tie-breaker (±0.12 s = ±12 onset frames)
            if best_lag.abs() > 12 {
                let mut near_lag = best_lag;
                let mut near_onset = f64::NEG_INFINITY;
                for (&lo, &o) in lags_o.iter().zip(curve.iter()) {
                    if lo.abs() <= 12 && o > near_onset {
                        near_onset = o;
                        near_lag = lo;
                    }
                }
                let near_snr = if s > 1e-9 { (near_onset - m) / s } else { 0.0 };
                if near_onset >= 0.85 * best_onset && near_snr >= CONFIDENT_SNR_MIN {
                    best_lag = near_lag;
                    best_onset = near_onset;
                }
            }
            let snr = if s > 1e-9 { (best_onset - m) / s } else { 0.0 };
            let chroma_zero =
                combined_chroma_cos(&chroma_pairs, w_start, w_end, 0, 0).unwrap_or(0.0);
            let (bar_start, bar_end, pass_start, pass_end) =
                slots_covering_range(&timed_slots, w_start, w_end);
            let center_s = 0.5 * (w_start + w_end);
            windows.push(WindowDiagnostic {
                start_s: w_start,
                end_s: w_end,
                tab_raw_center_s: center_s - offset,
                bar_start,
                bar_end,
                pass_start,
                pass_end,
                best_lag_ms: best_lag as f64 * (1000.0 / ONSET_HZ as f64),
                onset_snr: snr,
                zero_lag_corr: zero_corr.unwrap_or(0.0),
                peak_corr: best_onset,
                chroma_cos_at_zero: chroma_zero,
                confident: snr >= CONFIDENT_SNR_MIN,
            });
        }
        if w_end >= effective_end - 1e-6 {
            break;
        }
        w_start += VERIFY_STEP_S;
    }

    let active_windows = windows.len();
    let conf: Vec<&WindowDiagnostic> = windows.iter().filter(|w| w.confident).collect();
    let confident_windows = conf.len();
    let confident_ratio = if active_windows > 0 {
        confident_windows as f64 / active_windows as f64
    } else {
        0.0
    };

    let abs_lags: Vec<f64> = conf.iter().map(|w| w.best_lag_ms.abs()).collect();
    let signed_lags: Vec<f64> = conf.iter().map(|w| w.best_lag_ms).collect();
    let snrs: Vec<f64> = conf.iter().map(|w| w.onset_snr).collect();

    let median_abs_lag_ms = median(abs_lags.clone());
    let p90_abs_lag_ms = percentile(abs_lags.clone(), 0.9);
    let max_abs_lag_ms = abs_lags.iter().copied().fold(0.0, f64::max);
    let median_signed_lag_ms = median(signed_lags.clone());
    let median_onset_snr = median(snrs);

    let spread_p90_ms = if signed_lags.is_empty() {
        0.0
    } else {
        let devs = signed_lags
            .iter()
            .map(|&l| (l - median_signed_lag_ms).abs())
            .collect();
        percentile(devs, 0.9)
    };

    // 3-point median-filtered sustained jump detection so single outlier windows
    // or endpoint glitches do not trigger false StructuralMismatch.
    let smooth_lags: Vec<f64> = if signed_lags.len() < 3 {
        signed_lags.clone()
    } else {
        let n = signed_lags.len();
        (0..n)
            .map(|i| {
                if i == 0 {
                    signed_lags[1]
                } else if i == n - 1 {
                    signed_lags[n - 2]
                } else {
                    median(vec![signed_lags[i - 1], signed_lags[i], signed_lags[i + 1]])
                }
            })
            .collect()
    };
    let mut max_adjacent_jump_ms = 0.0f64;
    for pair in smooth_lags.windows(2) {
        let jump = (pair[1] - pair[0]).abs();
        if jump > max_adjacent_jump_ms {
            max_adjacent_jump_ms = jump;
        }
    }

    let enough_confident = active_windows >= 1
        && if active_windows < 3 {
            confident_windows == active_windows
        } else {
            confident_ratio >= 0.60
        };
    let pitch_ok = if tab.has_pitched_parts {
        global_chroma_z >= 2.0
    } else {
        median_onset_snr >= 4.0
    };

    let verdict = if !pitch_ok && tab.has_pitched_parts {
        SyncVerdict::Fail(FailReason::PitchMismatch)
    } else if !enough_confident || max_adjacent_jump_ms > 400.0 || !pitch_ok {
        SyncVerdict::Fail(FailReason::StructuralMismatch)
    } else if median_abs_lag_ms <= 45.0 && p90_abs_lag_ms <= 90.0 {
        SyncVerdict::Pass
    } else if median_signed_lag_ms.abs() > 45.0 && spread_p90_ms <= 80.0 {
        SyncVerdict::Fail(FailReason::NeedsOffset)
    } else {
        SyncVerdict::Fail(FailReason::NeedsAnchors)
    };

    SyncReport {
        verdict,
        offset,
        sync_anchors: sync_anchors.to_vec(),
        has_pitched_parts: tab.has_pitched_parts,
        global_chroma_cos,
        global_chroma_z,
        detected_semitone_shift,
        active_windows,
        confident_windows,
        confident_ratio,
        median_abs_lag_ms,
        median_signed_lag_ms,
        p90_abs_lag_ms,
        max_abs_lag_ms,
        max_adjacent_jump_ms,
        median_onset_snr,
        windows,
    }
}

fn find_top_peaks(
    lags: &[isize],
    scores: &[f64],
    max_peaks: usize,
    min_sep: isize,
) -> Vec<(isize, f64)> {
    let mut cands: Vec<(isize, f64)> = lags.iter().copied().zip(scores.iter().copied()).collect();
    cands.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut picked: Vec<(isize, f64)> = Vec::new();
    for (lag, score) in cands {
        if picked.iter().all(|(pl, _)| (lag - pl).abs() >= min_sep) {
            picked.push((lag, score));
            if picked.len() >= max_peaks {
                break;
            }
        }
    }
    picked
}

fn interp_chroma_at_onset_lag(
    chroma_curve: &[f64],
    min_chroma_lag: isize,
    lag_onset_frames: isize,
) -> f64 {
    if chroma_curve.is_empty() {
        return 0.0;
    }
    // 1 chroma frame = 5 onset frames
    let pos = lag_onset_frames as f64 / 5.0 - min_chroma_lag as f64;
    let i0 = pos.floor() as isize;
    let frac = pos - i0 as f64;
    let max_i = chroma_curve.len() as isize - 1;
    let c0 = chroma_curve[i0.clamp(0, max_i) as usize];
    let c1 = chroma_curve[(i0 + 1).clamp(0, max_i) as usize];
    c0 * (1.0 - frac) + c1 * frac
}

fn find_slot_near_raw_time(raw_slots: &[PlaybackSlot], target_raw_t: f64) -> &PlaybackSlot {
    let mut best = &raw_slots[0];
    let mut best_d = f64::INFINITY;
    for s in raw_slots {
        let d = (s.start_time - target_raw_t).abs();
        if d < best_d {
            best_d = d;
            best = s;
        }
    }
    best
}

fn raw_time_for_slot(raw_slots: &[PlaybackSlot], bar: i32, pass: i32) -> f64 {
    raw_slots
        .iter()
        .find(|s| s.bar_number == bar && s.pass_num == pass)
        .or_else(|| raw_slots.iter().find(|s| s.bar_number == bar))
        .map(|s| s.start_time)
        .unwrap_or(0.0)
}

fn anchor_predicted_lag(raw_slots: &[PlaybackSlot], anchors: &[SyncAnchor], raw_t: f64) -> f64 {
    if anchors.is_empty() {
        return 0.0;
    }
    let pts: Vec<(f64, f64)> = anchors
        .iter()
        .map(|a| {
            let rt = raw_time_for_slot(raw_slots, a.bar, a.pass);
            (rt, a.time - rt)
        })
        .collect();
    if raw_t <= pts[0].0 {
        return pts[0].1;
    }
    if raw_t >= pts.last().unwrap().0 {
        return pts.last().unwrap().1;
    }
    for pair in pts.windows(2) {
        let (t0, l0) = pair[0];
        let (t1, l1) = pair[1];
        if raw_t >= t0 && raw_t <= t1 {
            let span = (t1 - t0).max(1e-6);
            return l0 + (raw_t - t0) / span * (l1 - l0);
        }
    }
    pts.last().unwrap().1
}

/// Linear regression of `lag = a + b * raw_t` returning `(intercept, slope)`.
fn linear_fit(points: &[(f64, f64)]) -> (f64, f64) {
    if points.len() < 2 {
        let y = points.first().map(|p| p.1).unwrap_or(0.0);
        return (y, 0.0);
    }
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for &(x, y) in points {
        let dx = x - mx;
        num += dx * (y - my);
        den += dx * dx;
    }
    let slope = if den > 1e-9 { num / den } else { 0.0 };
    (my - slope * mx, slope)
}

/// Deterministically calibrate `offset` and piecewise `sync_anchors` for `score` against `audio`,
/// followed by a fresh unbiased `verify_sync` pass.
pub fn calibrate_sync(
    audio: &AudioFeatures,
    score: &TabScore,
    base_slots: &[PlaybackSlot],
    initial_offset: f64,
    initial_anchors: &[SyncAnchor],
    max_offset_s: f64,
) -> CalibrationReport {
    let initial_report = verify_sync(audio, score, base_slots, initial_offset, initial_anchors);
    let raw_slots = gp_parser::compute_slot_timings(base_slots, &[], 0.0);
    if raw_slots.is_empty() {
        return CalibrationReport {
            calibrated_offset: initial_offset,
            calibrated_sync_anchors: initial_anchors.to_vec(),
            calibrated_report: initial_report.clone(),
            initial_report,
        };
    }

    let tab = collect_tab_features(score, &raw_slots);
    let onset_len = ((tab.last_active_s + 2.0) * ONSET_HZ as f64).ceil() as usize;
    let chroma_len = ((tab.last_active_s + 2.0) * CHROMA_HZ as f64).ceil() as usize;

    let onset_coarse = build_onset_pairs(
        audio,
        &tab,
        onset_len,
        ONSET_COARSE_SIGMA_FRAMES,
        ONSET_COARSE_RADIUS,
    );
    let onset_fine = build_onset_pairs(
        audio,
        &tab,
        onset_len,
        ONSET_GAUSS_SIGMA_FRAMES,
        ONSET_GAUSS_RADIUS,
    );
    let chroma_pairs = build_chroma_pairs(audio, &tab, chroma_len);

    // 1. Coarse global offset search over [-max_offset_s, +max_offset_s]
    let clip_start = tab.first_active_s;
    let clip_end = (clip_start + COARSE_CLIP_S).min(tab.last_active_s);
    let max_lag_chroma = (max_offset_s.max(1.0) * CHROMA_HZ as f64).round() as isize;
    let mut lags_c = Vec::with_capacity((2 * max_lag_chroma + 1) as usize);
    let mut raw_chroma = Vec::with_capacity((2 * max_lag_chroma + 1) as usize);
    let mut raw_onset_c = Vec::with_capacity((2 * max_lag_chroma + 1) as usize);

    for lc in -max_lag_chroma..=max_lag_chroma {
        let c_val = coarse_chroma_cos_with_coverage(&chroma_pairs, clip_start, clip_end, lc);
        let o_val = combined_onset_corr(&onset_coarse, clip_start, clip_end, lc * 5).unwrap_or(0.0);
        lags_c.push(lc);
        raw_chroma.push(c_val);
        raw_onset_c.push(o_val);
    }

    let z_c = z_scores(&raw_chroma);
    let z_o = z_scores(&raw_onset_c);
    let combined_z: Vec<f64> = if !chroma_pairs.is_empty() {
        z_c.iter()
            .zip(z_o.iter())
            .map(|(zc, zo)| 0.65 * zc + 0.35 * zo)
            .collect()
    } else {
        z_o
    };

    // Min separation 0.4 s = 8 frames @ 20 Hz
    let top_peaks = find_top_peaks(&lags_c, &combined_z, 5, 8);
    let mut best_init_lag_s = 0.0f64;
    let mut best_init_score = f64::NEG_INFINITY;
    let refine_half = (0.25 * ONSET_HZ as f64).round() as isize;
    for (peak_lc, coarse_score) in top_peaks {
        let center_lo = peak_lc * 5;
        let mut local_best_l = center_lo;
        let mut local_best_o = f64::NEG_INFINITY;
        for lo in (center_lo - refine_half)..=(center_lo + refine_half) {
            if let Some(o) = combined_onset_corr(&onset_fine, clip_start, clip_end, lo)
                && o > local_best_o
            {
                local_best_o = o;
                local_best_l = lo;
            }
        }
        // Confirm against whole-song coarse chroma so repetitive riffs don't fool opening lock
        let whole_chroma = if !chroma_pairs.is_empty() {
            let full_lc = (local_best_l as f64 / 5.0).round() as isize;
            combined_chroma_cos(
                &chroma_pairs,
                tab.first_active_s,
                tab.last_active_s,
                full_lc,
                0,
            )
            .unwrap_or(0.0)
        } else {
            0.0
        };
        let total = coarse_score + 2.5 * local_best_o + 4.0 * whole_chroma;
        if total > best_init_score {
            best_init_score = total;
            best_init_lag_s = local_best_l as f64 / ONSET_HZ as f64;
        }
    }

    // 2. Sequential drift tracking across the entire tab
    let mut expected_lag_s = best_init_lag_s;
    let mut last_obs_t = tab.first_active_s;
    let mut observations: Vec<(f64, f64)> = Vec::new(); // (raw_center_s, lag_s)

    let mut w_start = tab.first_active_s;
    let win_len = VERIFY_WINDOW_S.min((tab.last_active_s - tab.first_active_s).max(1.0));
    loop {
        let w_end = (w_start + win_len).min(tab.last_active_s);
        if w_end - w_start < 4.0 && !observations.is_empty() {
            break;
        }
        let gap_s = (w_start - last_obs_t).max(0.0);
        let half_s = (0.35 + 0.04 * gap_s).min(1.0);
        let half_lo = (half_s * ONSET_HZ as f64).round() as isize;
        let exp_lo = (expected_lag_s * ONSET_HZ as f64).round() as isize;
        let min_lo = exp_lo - half_lo;
        let max_lo = exp_lo + half_lo;

        // Precompute chroma curve at 50 ms resolution across tracked lag range
        let min_lc = (min_lo as f64 / 5.0).floor() as isize - 1;
        let max_lc = (max_lo as f64 / 5.0).ceil() as isize + 1;
        let mut chroma_curve = Vec::new();
        if !chroma_pairs.is_empty() {
            chroma_curve.reserve((max_lc - min_lc + 1) as usize);
            for lc in min_lc..=max_lc {
                chroma_curve
                    .push(combined_chroma_cos(&chroma_pairs, w_start, w_end, lc, 0).unwrap_or(0.0));
            }
        }

        let mut onset_vals = Vec::with_capacity((max_lo - min_lo + 1) as usize);
        let mut lags_o = Vec::with_capacity((max_lo - min_lo + 1) as usize);
        for lo in min_lo..=max_lo {
            if let Some(o) = combined_onset_corr(&onset_fine, w_start, w_end, lo) {
                onset_vals.push(o);
                lags_o.push(lo);
            }
        }
        if onset_vals.len() >= 10 {
            let (m, s) = mean_and_std(&onset_vals);
            let mut best_l = exp_lo;
            let mut best_combined = f64::NEG_INFINITY;
            let mut best_o = f64::NEG_INFINITY;
            let mut best_c = 0.0f64;
            let denom = half_lo.max(1) as f64;
            for (&lo, &o) in lags_o.iter().zip(onset_vals.iter()) {
                let c = interp_chroma_at_onset_lag(&chroma_curve, min_lc, lo);
                let dist_penalty = 0.06 * ((lo - exp_lo) as f64 / denom).powi(2);
                let score = o + 0.25 * c - dist_penalty;
                if score > best_combined {
                    best_combined = score;
                    best_l = lo;
                    best_o = o;
                    best_c = c;
                }
            }
            let snr = if s > 1e-9 { (best_o - m) / s } else { 0.0 };
            if snr >= CONFIDENT_SNR_MIN || (snr >= 2.0 && best_c >= 0.45) {
                let lag_s = best_l as f64 / ONSET_HZ as f64;
                observations.push((0.5 * (w_start + w_end), lag_s));
                let tail_start = observations.len().saturating_sub(3);
                expected_lag_s = median(observations[tail_start..].iter().map(|p| p.1).collect());
                last_obs_t = w_start;
            }
        }
        if w_end >= tab.last_active_s - 1e-6 {
            break;
        }
        w_start += VERIFY_STEP_S;
    }

    // 3. Median-smoothed outlier rejection + fit minimal calibration
    let (cal_offset, cal_anchors) = if observations.is_empty() {
        (round_cs(best_init_lag_s), Vec::new())
    } else {
        let n_obs = observations.len();
        let med_lags: Vec<f64> = (0..n_obs)
            .map(|i| {
                let lo = i.saturating_sub(1);
                let hi = (i + 2).min(n_obs);
                median(observations[lo..hi].iter().map(|p| p.1).collect())
            })
            .collect();
        let mut clean_obs: Vec<(f64, f64)> = observations
            .iter()
            .zip(med_lags.iter())
            .filter(|(obs, ml)| (obs.1 - **ml).abs() <= 0.12)
            .map(|(obs, ml)| (obs.0, *ml))
            .collect();
        if clean_obs.is_empty() {
            clean_obs = observations.clone();
        }

        let lags: Vec<f64> = clean_obs.iter().map(|p| p.1).collect();
        let med = median(lags.clone());
        let devs: Vec<f64> = lags.iter().map(|&l| (l - med).abs()).collect();
        let p90_dev = percentile(devs, 0.9);

        if p90_dev <= 0.075 {
            (round_cs(med), Vec::new())
        } else {
            // Seed endpoints: extrapolate first anchor back to bar 1 pass 1 using earliest clean windows
            let head_n = clean_obs.len().min(5);
            let (head_a, head_b) = linear_fit(&clean_obs[..head_n]);
            let first_slot = &raw_slots[0];
            let first_lag = head_a + head_b * first_slot.start_time;
            let first_time = round_cs(first_slot.start_time + first_lag);

            let last_obs = *clean_obs.last().unwrap();
            let last_slot = find_slot_near_raw_time(&raw_slots, last_obs.0);
            let tail_start = clean_obs.len().saturating_sub(5);
            let (tail_a, tail_b) = linear_fit(&clean_obs[tail_start..]);
            let last_lag = tail_a + tail_b * last_slot.start_time;
            let last_time = round_cs(last_slot.start_time + last_lag);

            let mut anchors = vec![SyncAnchor {
                bar: first_slot.bar_number,
                pass: first_slot.pass_num,
                time: first_time,
            }];
            if (last_slot.bar_number != first_slot.bar_number
                || last_slot.pass_num != first_slot.pass_num)
                && last_time > first_time + 0.05
            {
                anchors.push(SyncAnchor {
                    bar: last_slot.bar_number,
                    pass: last_slot.pass_num,
                    time: last_time,
                });
            }

            // Greedily add interior anchors while max residual > 70 ms
            while anchors.len() < MAX_ANCHORS {
                let mut worst: Option<(f64, f64, f64)> = None; // (abs_err, raw_t, obs_lag)
                for &(rt, obs_lag) in &clean_obs {
                    let pred = anchor_predicted_lag(&raw_slots, &anchors, rt);
                    let err = (obs_lag - pred).abs();
                    if worst.is_none_or(|w| err > w.0) {
                        worst = Some((err, rt, obs_lag));
                    }
                }
                let Some((max_err, rt, obs_lag)) = worst else {
                    break;
                };
                if max_err <= 0.070 {
                    break;
                }
                let slot = find_slot_near_raw_time(&raw_slots, rt);
                if anchors
                    .iter()
                    .any(|a| (a.bar - slot.bar_number).abs() < MIN_ANCHOR_SPACING_BARS)
                {
                    break;
                }
                let new_time = round_cs(slot.start_time + obs_lag);
                let mut cand = anchors.clone();
                cand.push(SyncAnchor {
                    bar: slot.bar_number,
                    pass: slot.pass_num,
                    time: new_time,
                });
                cand.sort_by_key(|a| (a.bar, a.pass));
                // Enforce strictly increasing times
                let monotonic = cand.windows(2).all(|p| p[1].time > p[0].time + 0.05);
                if !monotonic {
                    break;
                }
                anchors = cand;
            }
            (0.0, anchors)
        }
    };

    // 4. Mandatory fresh unbiased verification pass
    let calibrated_report = verify_sync(audio, score, base_slots, cal_offset, &cal_anchors);

    CalibrationReport {
        initial_report,
        calibrated_offset: cal_offset,
        calibrated_sync_anchors: cal_anchors,
        calibrated_report,
    }
}

fn resolve_part_arg(score: &TabScore, raw: &str) -> Result<usize, String> {
    if let Ok(idx) = raw.parse::<usize>() {
        if idx < score.parts.len() {
            return Ok(idx);
        }
        return Err(format!(
            "Part index {idx} out of range (score has {} parts)",
            score.parts.len()
        ));
    }
    let want_role = match raw.to_ascii_lowercase().as_str() {
        "bass" => PartRole::Bass,
        "guitar" => PartRole::Guitar,
        "drums" | "percussion" => PartRole::Percussion,
        _ => {
            return Err(format!(
                "Invalid --part '{raw}' (expected index, 'bass', 'guitar', or 'drums')"
            ));
        }
    };
    score
        .parts
        .iter()
        .find(|p| classify_part_role(p) == want_role)
        .map(|p| p.index)
        .ok_or_else(|| format!("No {raw} Part found in score"))
}

fn report_to_json(report: &SyncReport) -> serde_json::Value {
    let (status, reason) = match report.verdict {
        SyncVerdict::Pass => ("pass", None),
        SyncVerdict::Fail(r) => ("fail", Some(r.as_str())),
    };
    json!({
        "verdict": status,
        "reason": reason,
        "offset": report.offset,
        "sync_anchors": report.sync_anchors.iter().map(|a| json!({
            "bar": a.bar,
            "pass": a.pass,
            "time": a.time,
        })).collect::<Vec<_>>(),
        "has_pitched_parts": report.has_pitched_parts,
        "global_chroma_cos": (report.global_chroma_cos * 1000.0).round() / 1000.0,
        "global_chroma_z": (report.global_chroma_z * 100.0).round() / 100.0,
        "detected_semitone_shift": report.detected_semitone_shift,
        "active_windows": report.active_windows,
        "confident_windows": report.confident_windows,
        "confident_ratio": (report.confident_ratio * 1000.0).round() / 1000.0,
        "median_abs_lag_ms": (report.median_abs_lag_ms * 10.0).round() / 10.0,
        "median_signed_lag_ms": (report.median_signed_lag_ms * 10.0).round() / 10.0,
        "p90_abs_lag_ms": (report.p90_abs_lag_ms * 10.0).round() / 10.0,
        "max_abs_lag_ms": (report.max_abs_lag_ms * 10.0).round() / 10.0,
        "max_adjacent_jump_ms": (report.max_adjacent_jump_ms * 10.0).round() / 10.0,
        "median_onset_snr": (report.median_onset_snr * 100.0).round() / 100.0,
        "windows": report.windows.iter().map(|w| json!({
            "start_s": (w.start_s * 100.0).round() / 100.0,
            "end_s": (w.end_s * 100.0).round() / 100.0,
            "bar_start": w.bar_start,
            "bar_end": w.bar_end,
            "best_lag_ms": (w.best_lag_ms * 10.0).round() / 10.0,
            "onset_snr": (w.onset_snr * 100.0).round() / 100.0,
            "zero_lag_corr": (w.zero_lag_corr * 1000.0).round() / 1000.0,
            "peak_corr": (w.peak_corr * 1000.0).round() / 1000.0,
            "chroma_cos_at_zero": (w.chroma_cos_at_zero * 1000.0).round() / 1000.0,
            "confident": w.confident,
        })).collect::<Vec<_>>(),
    })
}

fn print_report_human_to(out: &mut dyn Write, label: &str, report: &SyncReport) {
    let status = match report.verdict {
        SyncVerdict::Pass => "PASS".to_string(),
        SyncVerdict::Fail(r) => format!("FAIL ({})", r.label()),
    };
    let _ = writeln!(
        out,
        "{label}: {status} | offset={:+.2}s anchors={} | windows={}/{} confident | median|lag|={:.1}ms p90={:.1}ms signed={:+.1}ms max_jump={:.1}ms | chroma_z={:.2} (shift={:+})",
        report.offset,
        report.sync_anchors.len(),
        report.confident_windows,
        report.active_windows,
        report.median_abs_lag_ms,
        report.p90_abs_lag_ms,
        report.median_signed_lag_ms,
        report.max_adjacent_jump_ms,
        report.global_chroma_z,
        report.detected_semitone_shift,
    );
    for a in &report.sync_anchors {
        let _ = writeln!(
            out,
            "  anchor: bar {} pass {} -> {:.2}s",
            a.bar, a.pass, a.time
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ApplyDecision {
    apply: bool,
    forced: bool,
}

fn should_apply_calibration(apply: bool, force: bool, verdict: SyncVerdict) -> ApplyDecision {
    if !apply {
        return ApplyDecision {
            apply: false,
            forced: false,
        };
    }
    match verdict {
        SyncVerdict::Pass => ApplyDecision {
            apply: true,
            forced: false,
        },
        SyncVerdict::Fail(FailReason::StructuralMismatch) if force => ApplyDecision {
            apply: true,
            forced: true,
        },
        SyncVerdict::Fail(_) => ApplyDecision {
            apply: false,
            forced: false,
        },
    }
}

struct CliOpts {
    slug: String,
    tab_path: Option<PathBuf>,
    part_arg: Option<String>,
    calibrate: bool,
    apply: bool,
    force: bool,
    json_out: bool,
    max_offset_s: f64,
    songs_dir: PathBuf,
    songs_file: PathBuf,
}

fn parse_cli_opts(args: &[String]) -> Result<CliOpts, String> {
    let mut slug: Option<String> = None;
    let mut tab_path: Option<PathBuf> = None;
    let mut part_arg: Option<String> = None;
    let mut calibrate = false;
    let mut apply = false;
    let mut force = false;
    let mut json_out = false;
    let mut max_offset_s = DEFAULT_MAX_OFFSET_S;
    let mut songs_dir: Option<PathBuf> = None;
    let mut songs_file: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--tab" => {
                i += 1;
                let v = args.get(i).ok_or("--tab requires a path")?;
                tab_path = Some(PathBuf::from(v));
            }
            "--part" => {
                i += 1;
                let v = args.get(i).ok_or("--part requires an index or role")?;
                part_arg = Some(v.clone());
            }
            "--calibrate" => calibrate = true,
            "--apply" => {
                apply = true;
                calibrate = true;
            }
            "--force" => force = true,
            "--json" => json_out = true,
            "--max-offset" => {
                i += 1;
                let v = args.get(i).ok_or("--max-offset requires seconds")?;
                let parsed: f64 = v
                    .parse()
                    .map_err(|_| format!("Invalid --max-offset '{v}'"))?;
                if !parsed.is_finite() || parsed <= 0.0 {
                    return Err("--max-offset must be a positive number".to_string());
                }
                max_offset_s = parsed;
            }
            "--songs-dir" => {
                i += 1;
                let v = args.get(i).ok_or("--songs-dir requires a path")?;
                songs_dir = Some(PathBuf::from(v));
            }
            "--songs-file" => {
                i += 1;
                let v = args.get(i).ok_or("--songs-file requires a path")?;
                songs_file = Some(PathBuf::from(v));
            }
            "-h" | "--help" => {
                return Err(
                    "Usage: maple tab-sync <slug> [--tab <path>] [--part <idx|bass|guitar>] [--calibrate] [--apply] [--force] [--json] [--max-offset <sec>] [--songs-dir <dir>] [--songs-file <path>]"
                        .to_string(),
                );
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown flag: {other}"));
            }
            pos => {
                if slug.is_none() {
                    slug = Some(pos.to_string());
                } else {
                    return Err(format!("Unexpected positional argument: {pos}"));
                }
            }
        }
        i += 1;
    }

    if force && !apply {
        return Err("--force requires --apply".to_string());
    }
    let slug = slug.ok_or("Missing <slug> argument")?;
    let songs_dir = songs_dir.unwrap_or_else(util::songs_dir_path);
    let songs_file = songs_file.unwrap_or_else(util::songs_file_path);

    Ok(CliOpts {
        slug,
        tab_path,
        part_arg,
        calibrate,
        apply,
        force,
        json_out,
        max_offset_s,
        songs_dir,
        songs_file,
    })
}

struct CalibrationTarget<'a> {
    tab_path: &'a Path,
    score: &'a TabScore,
    resolved_part: Option<usize>,
    load_presets: &'a dyn Fn() -> Vec<PresetInfo>,
}

fn finalize_calibration(
    opts: &CliOpts,
    catalog: &mut SongCatalog,
    target: &CalibrationTarget<'_>,
    cal: &CalibrationReport,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let decision = should_apply_calibration(opts.apply, opts.force, cal.calibrated_report.verdict);
    let should_apply = decision.apply;
    let forced = decision.forced;

    if should_apply {
        if let Some(ref src_tab) = opts.tab_path
            && let Err(e) = catalog.import_song_tab_file(&opts.slug, src_tab)
        {
            let _ = writeln!(stderr, "error: failed to import tab file: {e}");
            return 2;
        }
        let instrument = target
            .resolved_part
            .and_then(|idx| target.score.parts.get(idx))
            .and_then(|part| match classify_part_role(part) {
                PartRole::Bass => Some("bass"),
                PartRole::Guitar => Some("guitar"),
                PartRole::Percussion => None,
            });
        let loaded_presets = instrument
            .map(|_| (target.load_presets)())
            .unwrap_or_default();
        let preset_parts = instrument.map(|inst| PresetPartSync {
            instrument: inst,
            all_presets: &loaded_presets,
        });
        if let Err(e) = catalog.apply_tabs_calibration(
            &opts.slug,
            cal.calibrated_offset,
            cal.calibrated_sync_anchors.clone(),
            target.resolved_part,
            preset_parts,
        ) {
            let _ = writeln!(
                stderr,
                "error: failed to save calibration to songs.json: {e}"
            );
            return 2;
        }
        if forced {
            let _ = writeln!(
                stderr,
                "warning: applied calibration for '{}' with --force despite FAIL (structural_mismatch).",
                opts.slug
            );
        }
    }

    if opts.json_out {
        let out = json!({
            "slug": opts.slug,
            "tab_file": target.tab_path.display().to_string(),
            "applied": should_apply,
            "forced": forced,
            "calibrated_offset": cal.calibrated_offset,
            "calibrated_sync_anchors": cal.calibrated_sync_anchors.iter().map(|a| json!({
                "bar": a.bar,
                "pass": a.pass,
                "time": a.time,
            })).collect::<Vec<_>>(),
            "initial": report_to_json(&cal.initial_report),
            "calibrated": report_to_json(&cal.calibrated_report),
        });
        let _ = writeln!(stdout, "{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        print_report_human_to(
            stdout,
            &format!("{} [initial]", opts.slug),
            &cal.initial_report,
        );
        print_report_human_to(
            stdout,
            &format!("{} [calibrated]", opts.slug),
            &cal.calibrated_report,
        );
        if opts.apply {
            if should_apply && forced {
                let _ = writeln!(
                    stdout,
                    "Applied calibration to songs.json for '{}' (forced: structural_mismatch).",
                    opts.slug
                );
            } else if should_apply {
                let _ = writeln!(
                    stdout,
                    "Applied calibration to songs.json for '{}'.",
                    opts.slug
                );
            } else if opts.force {
                let reason = match cal.calibrated_report.verdict {
                    SyncVerdict::Fail(r) => r.as_str(),
                    SyncVerdict::Pass => "pass",
                };
                let _ = writeln!(
                    stdout,
                    "Did NOT apply calibration for '{}': calibrated verdict is FAIL ({reason}); --force only overrides structural_mismatch.",
                    opts.slug
                );
            } else {
                let _ = writeln!(
                    stdout,
                    "Did NOT apply calibration for '{}': calibrated verdict is FAIL.",
                    opts.slug
                );
            }
        }
    }

    if cal.calibrated_report.verdict == SyncVerdict::Pass || forced {
        0
    } else {
        1
    }
}

fn run_tab_sync_with_deps(
    args: &[String],
    codec: &dyn AudioCodec,
    load_presets: &dyn Fn() -> Vec<PresetInfo>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let opts = match parse_cli_opts(args) {
        Ok(o) => o,
        Err(e) => {
            let _ = writeln!(stderr, "{e}");
            return 2;
        }
    };

    let mut catalog = SongCatalog::new(opts.songs_file.clone(), opts.songs_dir.clone());
    let tracks = catalog.song_track_paths(&opts.slug);
    if tracks.is_empty() {
        let _ = writeln!(
            stderr,
            "error: no audio tracks found for song '{}'",
            opts.slug
        );
        return 2;
    }

    let tabs_cfg = catalog.song_tabs_cfg(&opts.slug);
    let (tab_path, init_offset, init_anchors) = if let Some(ref p) = opts.tab_path {
        (p.clone(), 0.0, Vec::new())
    } else if !tabs_cfg.file.is_empty() {
        (
            catalog.tab_file_path(&tabs_cfg.file),
            tabs_cfg.offset,
            tabs_cfg.sync_anchors.clone(),
        )
    } else {
        let _ = writeln!(
            stderr,
            "error: song '{}' has no attached Tabs file (pass --tab <path>)",
            opts.slug
        );
        return 2;
    };

    let score = match gp_parser::parse_tab_file(&tab_path) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(
                stderr,
                "error: failed to parse '{}': {e}",
                tab_path.display()
            );
            return 2;
        }
    };
    let resolved_part = match opts.part_arg.as_deref() {
        Some(raw) => match resolve_part_arg(&score, raw) {
            Ok(idx) => Some(idx),
            Err(e) => {
                let _ = writeln!(stderr, "error: {e}");
                return 2;
            }
        },
        None => None,
    };

    let base_slots = gp_parser::build_playback_slots(&score);
    let audio = match extract_audio_features_from_tracks_with_codec(&tracks, codec) {
        Ok(a) => a,
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            return 2;
        }
    };

    if opts.calibrate {
        let cal = calibrate_sync(
            &audio,
            &score,
            &base_slots,
            init_offset,
            &init_anchors,
            opts.max_offset_s,
        );
        let target = CalibrationTarget {
            tab_path: &tab_path,
            score: &score,
            resolved_part,
            load_presets,
        };
        return finalize_calibration(&opts, &mut catalog, &target, &cal, stdout, stderr);
    }

    let report = verify_sync(&audio, &score, &base_slots, init_offset, &init_anchors);
    if opts.json_out {
        let out = json!({
            "slug": opts.slug,
            "tab_file": tab_path.display().to_string(),
            "report": report_to_json(&report),
        });
        let _ = writeln!(stdout, "{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        print_report_human_to(stdout, &opts.slug, &report);
    }
    if report.verdict == SyncVerdict::Pass {
        0
    } else {
        1
    }
}

/// CLI entrypoint for `maple tab-sync`. Returns exit code (`0` pass, `1` fail, `2` error).
pub fn cmd_tab_sync(args: &[String]) -> i32 {
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let mut out_lock = stdout.lock();
    let mut err_lock = stderr.lock();
    run_tab_sync_with_deps(
        args,
        &crate::ffmpeg_decoder::SystemAudioCodec,
        &|| BiasLibrary::global().list_presets(),
        &mut out_lock,
        &mut err_lock,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gp_parser::{TabBeat, TabMeasure, TabNote};

    fn make_synthetic_score(num_bars: usize, bpm: f64, pitches: &[i32]) -> TabScore {
        let mut drum_measures = Vec::with_capacity(num_bars);
        let mut bass_measures = Vec::with_capacity(num_bars);
        // Asymmetric beat pattern so onset envelope has a unique lag peak (no 500 ms tie)
        let drum_fracs: &[(f64, i32)] =
            &[(0.0, 36), (0.25, 38), (0.5, 36), (0.625, 36), (0.75, 38)];
        let bass_fracs: &[(f64, f64)] = &[(0.0, 1.0), (0.25, 1.0), (0.5, 0.5), (0.625, 1.5)];
        for i in 0..num_bars {
            let mut d_beats = Vec::new();
            let mut b_beats = Vec::new();
            for &(frac, d_midi) in drum_fracs {
                d_beats.push(TabBeat {
                    start_frac: frac,
                    dur_quarters: 0.5,
                    rest: false,
                    notes: vec![TabNote {
                        string: 0,
                        fret: None,
                        midi: Some(d_midi),
                        label: String::new(),
                        tied: false,
                        dead: false,
                        ghost: false,
                        hopo: String::new(),
                        slide: false,
                        vibrato: false,
                        bend: false,
                        palm_mute: false,
                        retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                    }],
                    palm_mute: false,
                    text: String::new(),
                });
            }
            for (bi, &(frac, dq)) in bass_fracs.iter().enumerate() {
                let midi = pitches[(i * 4 + bi) % pitches.len()];
                b_beats.push(TabBeat {
                    start_frac: frac,
                    dur_quarters: dq,
                    rest: false,
                    notes: vec![TabNote {
                        string: 3,
                        fret: Some((midi - 28).max(0)),
                        midi: Some(midi),
                        label: String::new(),
                        tied: false,
                        dead: false,
                        ghost: false,
                        hopo: String::new(),
                        slide: false,
                        vibrato: false,
                        bend: false,
                        palm_mute: false,
                        retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                    }],
                    palm_mute: false,
                    text: String::new(),
                });
            }
            drum_measures.push(TabMeasure {
                index: i,
                bar_number: i as i32 + 1,
                time_num: 4,
                time_den: 4,
                tempo_bpm: bpm,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: String::new(),
                beats: d_beats,
            });
            bass_measures.push(TabMeasure {
                index: i,
                bar_number: i as i32 + 1,
                time_num: 4,
                time_den: 4,
                tempo_bpm: bpm,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: String::new(),
                beats: b_beats,
            });
        }
        TabScore {
            title: "Synth".to_string(),
            artist: "Test".to_string(),
            bar_count: num_bars,
            source_path: String::new(),
            parts: vec![
                TabPart {
                    index: 0,
                    name: "Drums".to_string(),
                    is_percussion: true,
                    is_fretted: false,
                    string_count: 0,
                    tuning_midi: Vec::new(),
                    tuning_labels: Vec::new(),
                    measures: drum_measures,
                },
                TabPart {
                    index: 1,
                    name: "Bass".to_string(),
                    is_percussion: false,
                    is_fretted: true,
                    string_count: 4,
                    tuning_midi: vec![43, 38, 33, 28],
                    tuning_labels: vec!["G", "D", "A", "E"]
                        .into_iter()
                        .map(String::from)
                        .collect(),
                    measures: bass_measures,
                },
            ],
        }
    }

    fn synth_audio_for_score(
        score: &TabScore,
        time_map: impl Fn(f64) -> f64,
        total_dur_s: f64,
    ) -> AudioFeatures {
        let total_samples = (total_dur_s * SAMPLE_RATE as f64).ceil() as usize;
        let mut drums = vec![0.0f64; total_samples];
        let mut bass = vec![0.0f64; total_samples];

        let slots = gp_parser::build_playback_slots(score);
        for slot in &slots {
            let slot_dur = slot.end_time - slot.start_time;
            for beat in &score.parts[0].measures[slot.measure_idx].beats {
                let t = time_map(slot.start_time + beat.start_frac * slot_dur);
                if t < 0.0 {
                    continue;
                }
                let s0 = (t * SAMPLE_RATE as f64).round() as usize;
                let dur = (0.045 * SAMPLE_RATE as f64) as usize;
                let freq = if beat.notes[0].midi == Some(36) {
                    110.0
                } else {
                    1800.0
                };
                for k in 0..dur {
                    if s0 + k >= total_samples {
                        break;
                    }
                    let env = (-(k as f64) / (0.008 * SAMPLE_RATE as f64)).exp();
                    let osc = (2.0 * PI * freq * k as f64 / SAMPLE_RATE as f64).sin();
                    drums[s0 + k] += 0.8 * env * osc;
                }
            }
            for beat in &score.parts[1].measures[slot.measure_idx].beats {
                let midi = beat.notes[0].midi.unwrap_or(40) as f64;
                let freq = 440.0 * 2.0f64.powf((midi - 69.0) / 12.0);
                let t0 = time_map(slot.start_time + beat.start_frac * slot_dur);
                let t1 = time_map(
                    slot.start_time + (beat.start_frac + beat.dur_quarters / 4.0) * slot_dur,
                );
                if t1 <= 0.0 {
                    continue;
                }
                let s0 = (t0.max(0.0) * SAMPLE_RATE as f64).round() as usize;
                let s1 = (t1.max(0.0) * SAMPLE_RATE as f64).round() as usize;
                for (k, sample) in bass
                    .iter_mut()
                    .enumerate()
                    .take(s1.min(total_samples))
                    .skip(s0)
                {
                    let dt = (k - s0) as f64 / SAMPLE_RATE as f64;
                    let atk = (dt / 0.004).min(1.0);
                    let dec = (-dt / 0.25).exp();
                    let sig = (2.0 * PI * freq * dt).sin()
                        + 0.45 * (2.0 * PI * 2.0 * freq * dt).sin()
                        + 0.2 * (2.0 * PI * 3.0 * freq * dt).sin();
                    *sample += 0.55 * atk * dec * sig;
                }
            }
        }

        let drums_feat = extract_channel_features_from_mono(&drums, None);
        let bass_feat = extract_channel_features_from_mono(&bass, Some(BAND_BASS));
        AudioFeatures {
            duration_s: total_dur_s,
            full: None,
            drums: Some(drums_feat),
            bass: Some(bass_feat),
            guitar: None,
        }
    }

    #[test]
    fn fft_recovers_known_sine_frequency() {
        let n = 1024usize;
        let sr = 4000.0;
        let target_bin = 64usize;
        let freq = target_bin as f64 * sr / n as f64;
        let mut re: Vec<f64> = (0..n)
            .map(|i| (2.0 * PI * freq * i as f64 / sr).sin())
            .collect();
        let mut im = vec![0.0; n];
        fft_in_place(&mut re, &mut im, false);
        let (peak_bin, _) = (0..n / 2)
            .map(|k| (k, (re[k] * re[k] + im[k] * im[k]).sqrt()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert_eq!(peak_bin, target_bin);
    }

    #[test]
    fn verify_sync_passes_when_aligned() {
        let pitches = [
            38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
        ];
        let score = make_synthetic_score(36, 120.0, &pitches);
        let slots = gp_parser::build_playback_slots(&score);
        let audio = synth_audio_for_score(&score, |t| t, 76.0);
        let rep = verify_sync(&audio, &score, &slots, 0.0, &[]);
        assert_eq!(rep.verdict, SyncVerdict::Pass, "report: {rep:?}");
        assert!(rep.median_abs_lag_ms <= 20.0);
    }

    #[test]
    fn verify_sync_handles_beats_near_end_of_measure() {
        let pitches = [
            38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
        ];
        let mut score = make_synthetic_score(36, 120.0, &pitches);
        for (bar_idx, start_frac) in [(0usize, 0.984375), (1, 0.999), (2, 1.0)] {
            score.parts[1].measures[bar_idx].beats.push(TabBeat {
                start_frac,
                dur_quarters: 0.0625,
                rest: false,
                notes: vec![TabNote {
                    string: 3,
                    fret: Some(10),
                    midi: Some(38),
                    label: String::new(),
                    tied: false,
                    dead: false,
                    ghost: false,
                    hopo: String::new(),
                    slide: false,
                    vibrato: false,
                    bend: false,
                    palm_mute: false,
                    retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                }],
                palm_mute: false,
                text: String::new(),
            });
        }
        let slots = gp_parser::build_playback_slots(&score);
        let audio = synth_audio_for_score(&score, |t| t, 76.0);
        let rep = verify_sync(&audio, &score, &slots, 0.0, &[]);
        assert_eq!(rep.verdict, SyncVerdict::Pass, "report: {rep:?}");
        assert!(rep.median_abs_lag_ms <= 20.0);
    }

    #[test]
    fn verify_sync_fails_and_calibrates_constant_offset() {
        let pitches = [
            38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
        ];
        let score = make_synthetic_score(36, 120.0, &pitches);
        let slots = gp_parser::build_playback_slots(&score);
        let audio = synth_audio_for_score(&score, |t| t + 1.45, 78.0);
        let cal = calibrate_sync(&audio, &score, &slots, 0.0, &[], 10.0);
        assert!(
            matches!(cal.initial_report.verdict, SyncVerdict::Fail(_)),
            "initial should fail: {:?}",
            cal.initial_report.verdict
        );
        assert_eq!(
            cal.calibrated_report.verdict,
            SyncVerdict::Pass,
            "calibrated report: {:?}",
            cal.calibrated_report
        );
        assert!(
            (cal.calibrated_offset - 1.45).abs() <= 0.03,
            "expected ~1.45s, got {}",
            cal.calibrated_offset
        );
        assert!(cal.calibrated_sync_anchors.is_empty());
    }

    #[test]
    fn verify_sync_fails_and_calibrates_intro_plus_tempo_drift() {
        let pitches = [
            38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40, 33, 36, 40, 38, 45, 43,
            41,
        ];
        let score = make_synthetic_score(48, 120.0, &pitches);
        let slots = gp_parser::build_playback_slots(&score);
        // +3.50 s intro plus 1.8% slower live tempo
        let audio = synth_audio_for_score(&score, |t| 3.50 + t * 1.018, 104.0);
        let cal = calibrate_sync(&audio, &score, &slots, 0.0, &[], 10.0);
        assert_eq!(
            cal.calibrated_report.verdict,
            SyncVerdict::Pass,
            "calibrated report: {:?}",
            cal.calibrated_report
        );
        assert!(
            !cal.calibrated_sync_anchors.is_empty(),
            "drift should produce sync anchors"
        );
        assert!(
            (cal.calibrated_sync_anchors[0].time - 3.50).abs() <= 0.08,
            "bar 1 anchor expected ~3.50s, got {:?}",
            cal.calibrated_sync_anchors[0]
        );
    }

    #[test]
    fn verify_sync_fails_on_half_beat_shift() {
        let pitches = [
            38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
        ];
        let score = make_synthetic_score(36, 120.0, &pitches);
        let slots = gp_parser::build_playback_slots(&score);
        let audio = synth_audio_for_score(&score, |t| t + 0.25, 76.0);
        let rep = verify_sync(&audio, &score, &slots, 0.0, &[]);
        assert_eq!(
            rep.verdict,
            SyncVerdict::Fail(FailReason::NeedsOffset),
            "report: {rep:?}"
        );
    }

    #[test]
    fn verify_sync_fails_on_pitch_mismatch() {
        let pitches_a = [
            28, 31, 33, 35, 28, 31, 36, 33, 29, 32, 34, 36, 28, 33, 35, 31,
        ];
        let pitches_b = [
            34, 37, 39, 41, 34, 37, 42, 39, 35, 38, 40, 42, 34, 39, 41, 37,
        ];
        let score_a = make_synthetic_score(36, 120.0, &pitches_a);
        let score_b = make_synthetic_score(36, 120.0, &pitches_b);
        let slots_a = gp_parser::build_playback_slots(&score_a);
        let audio_b = synth_audio_for_score(&score_b, |t| t, 76.0);
        let rep = verify_sync(&audio_b, &score_a, &slots_a, 0.0, &[]);
        assert_eq!(
            rep.verdict,
            SyncVerdict::Fail(FailReason::PitchMismatch),
            "report: {rep:?}"
        );
    }

    #[test]
    fn verify_sync_fails_on_structural_jump() {
        let pitches = [
            38, 41, 43, 40, 38, 38, 45, 43, 36, 40, 43, 41, 35, 38, 43, 40,
        ];
        let score = make_synthetic_score(48, 120.0, &pitches);
        let slots = gp_parser::build_playback_slots(&score);
        // Sudden +4.7 s jump halfway through song
        let audio = synth_audio_for_score(&score, |t| if t < 48.0 { t } else { t + 4.7 }, 104.0);
        let rep = verify_sync(&audio, &score, &slots, 0.0, &[]);
        assert_eq!(
            rep.verdict,
            SyncVerdict::Fail(FailReason::StructuralMismatch),
            "report: {rep:?}"
        );
    }

    #[test]
    fn classify_bass_part_matches_unnamed_four_string_low_tuning() {
        let mark_damon = TabPart {
            index: 3,
            name: "Mark Damon".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 4,
            tuning_midi: vec![43, 38, 33, 28],
            tuning_labels: vec!["G", "D", "A", "E"]
                .into_iter()
                .map(String::from)
                .collect(),
            measures: Vec::new(),
        };
        assert_eq!(classify_part_role(&mark_damon), PartRole::Bass);

        let guitar = TabPart {
            index: 0,
            name: "Lead".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 6,
            tuning_midi: vec![64, 59, 55, 50, 45, 40],
            tuning_labels: vec!["E", "B", "G", "D", "A", "E"]
                .into_iter()
                .map(String::from)
                .collect(),
            measures: Vec::new(),
        };
        assert_eq!(classify_part_role(&guitar), PartRole::Guitar);
    }

    #[test]
    fn cli_help_mentions_maple_command() {
        let err = match parse_cli_opts(&["--help".to_string()]) {
            Ok(_) => panic!("--help should return usage"),
            Err(e) => e,
        };
        assert!(
            err.contains("Usage: maple tab-sync"),
            "expected maple usage, got: {err}"
        );
        assert!(
            err.contains("[--force]"),
            "expected [--force] in usage, got: {err}"
        );
    }

    #[test]
    fn cli_force_requires_apply_and_parses_with_apply() {
        let s = |vals: &[&str]| vals.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();

        for bad_args in [
            vec!["schism", "--force"],
            vec!["schism", "--calibrate", "--force"],
        ] {
            let err = parse_cli_opts(&s(&bad_args))
                .err()
                .expect("--force without --apply should fail");
            assert!(
                err.contains("--force") && err.contains("--apply"),
                "unexpected error for {bad_args:?}: {err}"
            );
            let mut out = Vec::new();
            let mut err_buf = Vec::new();
            let rc = run_tab_sync_with_deps(
                &s(&bad_args),
                &crate::audio_codec::FakeAudioCodec::new(),
                &Vec::new,
                &mut out,
                &mut err_buf,
            );
            assert_eq!(rc, 2);
            assert!(
                String::from_utf8(err_buf)
                    .unwrap()
                    .contains("--force requires --apply")
            );
        }

        let opts = parse_cli_opts(&s(&["schism", "--apply", "--force"]))
            .expect("--apply --force should parse");
        assert!(opts.apply);
        assert!(opts.calibrate);
        assert!(opts.force);
    }

    fn mk_tab_sync_test_dir(label: &str) -> PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "maple-tab-sync-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn write_minimal_gp_with_parts(path: &Path) {
        use std::io::Write as _;
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<GPIF>
  <Score><Title>Schism</Title><Artist>Tool</Artist></Score>
  <MasterTrack><Tracks>0 1</Tracks></MasterTrack>
  <MasterBars>
    <MasterBar><Time>4/4</Time><Bars>0 1</Bars></MasterBar>
  </MasterBars>
  <Tracks>
    <Track id="0">
      <Name>Bass</Name>
      <Staves>
        <Staff>
          <Properties>
            <Property name="Tuning"><Pitches>28 33 38 43</Pitches></Property>
          </Properties>
        </Staff>
      </Staves>
    </Track>
    <Track id="1">
      <Name>Drums</Name>
      <InstrumentSet><Type>drumKit</Type></InstrumentSet>
    </Track>
  </Tracks>
  <Bars>
    <Bar id="0"><Voices>0</Voices></Bar>
    <Bar id="1"><Voices>1</Voices></Bar>
  </Bars>
  <Voices>
    <Voice id="0"><Beats></Beats></Voice>
    <Voice id="1"><Beats></Beats></Voice>
  </Voices>
  <Beats></Beats>
  <Rhythms></Rhythms>
</GPIF>"#;
        let file = std::fs::File::create(path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("Content/score.gpif", opts).unwrap();
        zw.write_all(xml.as_bytes()).unwrap();
        zw.finish().unwrap();
    }

    fn make_stub_report(verdict: SyncVerdict) -> SyncReport {
        SyncReport {
            verdict,
            offset: 0.25,
            sync_anchors: vec![SyncAnchor {
                bar: 1,
                pass: 1,
                time: 0.25,
            }],
            has_pitched_parts: true,
            global_chroma_cos: 0.85,
            global_chroma_z: 9.9,
            detected_semitone_shift: 0,
            active_windows: 10,
            confident_windows: 7,
            confident_ratio: 0.7,
            median_abs_lag_ms: 25.0,
            median_signed_lag_ms: 0.0,
            p90_abs_lag_ms: 120.0,
            max_abs_lag_ms: 770.0,
            max_adjacent_jump_ms: 770.0,
            median_onset_snr: 4.5,
            windows: Vec::new(),
        }
    }

    fn seed_tab_sync_fixture(
        label: &str,
    ) -> (
        PathBuf,
        PathBuf,
        PathBuf,
        PathBuf,
        TabScore,
        Vec<PresetInfo>,
    ) {
        let dir = mk_tab_sync_test_dir(label);
        let songs_dir = dir.join("songs");
        std::fs::create_dir_all(songs_dir.join("schism")).unwrap();
        let songs_file = dir.join("songs.json");
        std::fs::write(
            &songs_file,
            serde_json::to_string_pretty(&json!({
                "preset_links": {
                    "bass-standalone": ["schism"],
                    "bass-m1": ["schism"],
                    "bass-m2": ["schism"],
                    "guitar-standalone": ["schism"]
                },
                "preset_tab_parts": {
                    "legacy-top": 9,
                    "pneuma": { "other": 4 },
                    "schism": {
                        "bass-standalone": 7,
                        "guitar-standalone": 5
                    }
                },
                "songs": [{
                    "slug": "schism",
                    "title": "Schism",
                    "preset_sets": [{
                        "id": "bass-set",
                        "label": "Schism Bass Set",
                        "instrument": "bass",
                        "members": ["bass-m1", "bass-m2"],
                        "origin": "manual"
                    }],
                    "tabs": { "file": "" }
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let src_tab = dir.join("schism-src.gp");
        write_minimal_gp_with_parts(&src_tab);
        let score = gp_parser::parse_tab_file(&src_tab).expect("parse fixture gp");
        let presets = vec![
            PresetInfo {
                uuid: "bass-standalone".to_string(),
                name: "Schism Bass".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                uuid: "bass-m1".to_string(),
                name: "Schism Bass A".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                uuid: "bass-m2".to_string(),
                name: "Schism Bass B".to_string(),
                bank: "My Bass".to_string(),
            },
            PresetInfo {
                uuid: "guitar-standalone".to_string(),
                name: "Schism Guitar".to_string(),
                bank: "My Guitar".to_string(),
            },
        ];
        (dir, songs_dir, songs_file, src_tab, score, presets)
    }

    #[test]
    fn finalize_calibration_matrix_covers_force_verdicts_json_stderr_and_preset_parts() {
        let cases = [
            // (label, apply, force, json_out, verdict, expect_rc, expect_applied, expect_forced, expect_warn)
            (
                "no_force_structural",
                true,
                false,
                true,
                SyncVerdict::Fail(FailReason::StructuralMismatch),
                1,
                false,
                false,
                false,
            ),
            (
                "force_structural_json",
                true,
                true,
                true,
                SyncVerdict::Fail(FailReason::StructuralMismatch),
                0,
                true,
                true,
                true,
            ),
            (
                "force_structural_human",
                true,
                true,
                false,
                SyncVerdict::Fail(FailReason::StructuralMismatch),
                0,
                true,
                true,
                true,
            ),
            (
                "force_pass_json",
                true,
                true,
                true,
                SyncVerdict::Pass,
                0,
                true,
                false,
                false,
            ),
            (
                "force_pitch_human",
                true,
                true,
                false,
                SyncVerdict::Fail(FailReason::PitchMismatch),
                1,
                false,
                false,
                false,
            ),
            (
                "force_needs_offset_json",
                true,
                true,
                true,
                SyncVerdict::Fail(FailReason::NeedsOffset),
                1,
                false,
                false,
                false,
            ),
            (
                "force_needs_anchors_human",
                true,
                true,
                false,
                SyncVerdict::Fail(FailReason::NeedsAnchors),
                1,
                false,
                false,
                false,
            ),
        ];

        for (
            label,
            apply,
            force,
            json_out,
            verdict,
            expect_rc,
            expect_applied,
            expect_forced,
            expect_warn,
        ) in cases
        {
            let (dir, songs_dir, songs_file, src_tab, score, presets) =
                seed_tab_sync_fixture(label);
            let mut catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());
            let opts = CliOpts {
                slug: "schism".to_string(),
                tab_path: Some(src_tab.clone()),
                part_arg: Some("0".to_string()),
                calibrate: true,
                apply,
                force,
                json_out,
                max_offset_s: DEFAULT_MAX_OFFSET_S,
                songs_dir: songs_dir.clone(),
                songs_file: songs_file.clone(),
            };
            let cal = CalibrationReport {
                initial_report: make_stub_report(SyncVerdict::Fail(FailReason::NeedsOffset)),
                calibrated_offset: 0.25,
                calibrated_sync_anchors: vec![SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 0.25,
                }],
                calibrated_report: make_stub_report(verdict),
            };
            let load_presets = || presets.clone();
            let target = CalibrationTarget {
                tab_path: &src_tab,
                score: &score,
                resolved_part: Some(0),
                load_presets: &load_presets,
            };
            let mut out = Vec::new();
            let mut err = Vec::new();
            let rc = finalize_calibration(&opts, &mut catalog, &target, &cal, &mut out, &mut err);
            let stdout = String::from_utf8(out).unwrap();
            let stderr = String::from_utf8(err).unwrap();

            assert_eq!(
                rc, expect_rc,
                "case {label}: stdout={stdout} stderr={stderr}"
            );
            assert_eq!(
                stderr.contains("--force"),
                expect_warn,
                "case {label}: unexpected stderr={stderr:?}"
            );

            if json_out {
                let parsed: serde_json::Value = serde_json::from_str(&stdout)
                    .unwrap_or_else(|e| panic!("case {label}: invalid json stdout: {e}: {stdout}"));
                assert_eq!(parsed["applied"], expect_applied, "case {label}");
                assert_eq!(parsed["forced"], expect_forced, "case {label}");
                match verdict {
                    SyncVerdict::Pass => assert_eq!(parsed["calibrated"]["verdict"], "pass"),
                    SyncVerdict::Fail(r) => {
                        assert_eq!(parsed["calibrated"]["verdict"], "fail");
                        assert_eq!(parsed["calibrated"]["reason"], r.as_str());
                    }
                }
            } else if apply && !expect_applied && force {
                assert!(
                    stdout.contains("--force only overrides structural_mismatch"),
                    "case {label}: expected explanation in stdout: {stdout}"
                );
            }

            let imported_tab = songs_dir.join("schism/tab.gp");
            let disk: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&songs_file).unwrap()).unwrap();
            if expect_applied {
                assert!(
                    imported_tab.is_file(),
                    "case {label}: tab.gp should be imported"
                );
                assert_eq!(disk["songs"][0]["tabs"]["default_part"], 0, "case {label}");
                assert_eq!(disk["songs"][0]["tabs"]["offset"], 0.25, "case {label}");
                assert_eq!(
                    disk["preset_tab_parts"]["schism"]["bass-standalone"], 0,
                    "case {label}"
                );
                assert_eq!(
                    disk["preset_tab_parts"]["schism"]["bass-set"], 0,
                    "case {label}"
                );
                assert_eq!(
                    disk["preset_tab_parts"]["schism"]["guitar-standalone"], 5,
                    "case {label}"
                );
                assert!(
                    disk["preset_tab_parts"]["schism"].get("bass-m1").is_none(),
                    "case {label}"
                );
                assert_eq!(disk["preset_tab_parts"]["legacy-top"], 9, "case {label}");
                assert_eq!(
                    disk["preset_tab_parts"]["pneuma"]["other"], 4,
                    "case {label}"
                );
            } else {
                assert!(
                    !imported_tab.exists(),
                    "case {label}: tab.gp must not be written"
                );
                assert_eq!(
                    disk["preset_tab_parts"]["schism"]["bass-standalone"], 7,
                    "case {label}"
                );
                assert!(
                    disk["preset_tab_parts"]["schism"].get("bass-set").is_none(),
                    "case {label}"
                );
            }

            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn finalize_calibration_skips_preset_parts_for_percussion_and_supports_bias_fallback() {
        // Percussion part updates default_part but leaves preset_tab_parts untouched.
        let (dir_p, songs_dir_p, songs_file_p, src_tab_p, score_p, presets_p) =
            seed_tab_sync_fixture("percussion_part");
        let mut catalog_p = SongCatalog::new(songs_file_p.clone(), songs_dir_p.clone());
        let opts_p = CliOpts {
            slug: "schism".to_string(),
            tab_path: Some(src_tab_p.clone()),
            part_arg: Some("1".to_string()),
            calibrate: true,
            apply: true,
            force: false,
            json_out: true,
            max_offset_s: DEFAULT_MAX_OFFSET_S,
            songs_dir: songs_dir_p,
            songs_file: songs_file_p.clone(),
        };
        let cal_p = CalibrationReport {
            initial_report: make_stub_report(SyncVerdict::Pass),
            calibrated_offset: 0.25,
            calibrated_sync_anchors: vec![],
            calibrated_report: make_stub_report(SyncVerdict::Pass),
        };
        let load_presets_p = || presets_p.clone();
        let target_p = CalibrationTarget {
            tab_path: &src_tab_p,
            score: &score_p,
            resolved_part: Some(1),
            load_presets: &load_presets_p,
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let rc = finalize_calibration(
            &opts_p,
            &mut catalog_p,
            &target_p,
            &cal_p,
            &mut out,
            &mut err,
        );
        assert_eq!(rc, 0);
        let disk_p: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&songs_file_p).unwrap()).unwrap();
        assert_eq!(disk_p["songs"][0]["tabs"]["default_part"], 1);
        assert_eq!(disk_p["preset_tab_parts"]["schism"]["bass-standalone"], 7);
        assert!(
            disk_p["preset_tab_parts"]["schism"]
                .get("bass-set")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&dir_p);

        // Empty preset slice (BIAS absent) still updates matching-instrument preset_sets.
        let (dir_f, songs_dir_f, songs_file_f, src_tab_f, score_f, _) =
            seed_tab_sync_fixture("bias_absent_fallback");
        let mut catalog_f = SongCatalog::new(songs_file_f.clone(), songs_dir_f.clone());
        let opts_f = CliOpts {
            slug: "schism".to_string(),
            tab_path: Some(src_tab_f.clone()),
            part_arg: Some("0".to_string()),
            calibrate: true,
            apply: true,
            force: true,
            json_out: true,
            max_offset_s: DEFAULT_MAX_OFFSET_S,
            songs_dir: songs_dir_f,
            songs_file: songs_file_f.clone(),
        };
        let cal_f = CalibrationReport {
            initial_report: make_stub_report(SyncVerdict::Fail(FailReason::StructuralMismatch)),
            calibrated_offset: 0.25,
            calibrated_sync_anchors: vec![],
            calibrated_report: make_stub_report(SyncVerdict::Fail(FailReason::StructuralMismatch)),
        };
        let target_f = CalibrationTarget {
            tab_path: &src_tab_f,
            score: &score_f,
            resolved_part: Some(0),
            load_presets: &Vec::new,
        };
        let mut out_f = Vec::new();
        let mut err_f = Vec::new();
        let rc_f = finalize_calibration(
            &opts_f,
            &mut catalog_f,
            &target_f,
            &cal_f,
            &mut out_f,
            &mut err_f,
        );
        assert_eq!(rc_f, 0);
        let disk_f: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&songs_file_f).unwrap()).unwrap();
        assert_eq!(disk_f["preset_tab_parts"]["schism"]["bass-set"], 0);
        assert_eq!(disk_f["preset_tab_parts"]["schism"]["bass-standalone"], 7);
        let _ = std::fs::remove_dir_all(&dir_f);
    }

    #[test]
    fn extract_audio_features_decodes_lossless_and_lossy_via_audio_codec() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "maple-tab-sync-codec-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let flac_path = dir.join("full.flac");
        let opus_path = dir.join("drums.opus");
        std::fs::write(&flac_path, b"placeholder").expect("write flac placeholder");
        std::fs::write(&opus_path, b"placeholder").expect("write opus placeholder");

        let frames = SAMPLE_RATE as usize; // 1.0s
        let mut stereo = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = if (i % 12_000) < 240 { 0.8f32 } else { 0.0 };
            stereo.push(v);
            stereo.push(v);
        }
        let fake = crate::audio_codec::FakeAudioCodec::new();
        fake.insert_stereo_track(&flac_path, stereo.clone(), SAMPLE_RATE);
        fake.insert_stereo_track(&opus_path, stereo, SAMPLE_RATE);

        let mut tracks = BTreeMap::new();
        tracks.insert("full".to_string(), flac_path.clone());
        tracks.insert("drums".to_string(), opus_path.clone());

        let feats = extract_audio_features_from_tracks_with_codec(&tracks, &fake)
            .expect("extract features via FakeAudioCodec");
        assert!((feats.duration_s - 1.0).abs() < 1e-6);
        assert!(feats.full.is_some());
        assert!(feats.drums.is_some());
        assert_eq!(fake.opened_specs().len(), 2);
        assert_eq!(fake.opened_specs()[0].path, flac_path);
        assert_eq!(fake.opened_specs()[1].path, opus_path);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
