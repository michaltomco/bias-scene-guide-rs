//! Pure-Rust groove analysis DSP for Play-mode Practice Recording.
//!
//! Zero `gtk4`, `libc`, or `std::process::Command` dependencies.

use crate::metronome::BeatGrid;
pub use crate::prefs::clamp_practice_latency_ms;

pub const GROOVE_SAMPLE_RATE: u32 = 48_000;
pub const GROOVE_HOP_FRAMES: usize = 96; // 2 ms @ 48 kHz
pub const GROOVE_HOP_MS: f64 = (GROOVE_HOP_FRAMES as f64 * 1000.0) / GROOVE_SAMPLE_RATE as f64;

pub const POCKET_BEAT_MS: f64 = 8.0;
pub const POCKET_VERDICT_AVG_MS: f64 = 6.0;
pub const POCKET_VERDICT_PCT: f64 = 65.0;
pub const MAX_MATCH_WINDOW_MS: f64 = 120.0;
pub const MATCH_WINDOW_PERIOD_FRAC: f64 = 0.35;
pub const DEFAULT_BEAT_PERIOD_MS: f64 = 500.0; // 120 BPM fallback when < 2 beats
pub const VIEWPORT_MAX_BEATS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrooveStatus {
    InPocket,
    Rushing,
    Dragging,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BeatOffset {
    pub beat_index: usize,
    pub beat_song_s: f64,
    /// Expected beat position in wall-clock ms inside the captured pass (scaled by `1 / speed`).
    pub expected_ms: f64,
    /// Detected onset position in wall-clock ms inside the captured pass.
    pub onset_ms: f64,
    /// Uncorrected delta: `onset_ms - expected_ms`.
    pub raw_delta_ms: f64,
    /// Latency-corrected delta: `raw_delta_ms - latency_offset_ms`.
    pub delta_ms: f64,
    pub status: GrooveStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GrooveAnalysis {
    pub onsets_ms: Vec<f64>,
    pub offsets: Vec<BeatOffset>,
    pub avg_ms: f64,
    pub in_pocket_count: usize,
    pub matched_count: usize,
    pub in_pocket_pct: f64,
    pub verdict: Option<GrooveStatus>,
    /// Median `raw_delta_ms` clamped to `-100..=+100 ms` when at least one raw beat matches.
    pub auto_latency_ms: Option<i32>,
    pub latency_offset_ms: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrooveViewport {
    pub total_beats: usize,
    pub window_start: usize,
    pub window_end: usize,
    pub overview_start: usize,
    pub overview_end: usize,
    pub is_windowed: bool,
}

/// Convert interleaved stereo PCM into a mono sum (`0.5 * (L + R)`).
pub fn mono_sum_stereo_interleaved(stereo: &[f32]) -> Vec<f32> {
    stereo
        .as_chunks::<2>()
        .0
        .iter()
        .map(|lr| 0.5 * (lr[0] + lr[1]))
        .collect()
}

const HPF_CUTOFF_HZ: f32 = 140.0;
const LOG_ENERGY_SCALE: f32 = 40.0;
const FLUX_HALF_HOPS: usize = 10; // 20 ms pre/post energy windows on the 2 ms hop grid
const ADAPTIVE_HALF_WIN: usize = 50; // ±100 ms around each 2 ms hop
const ADAPTIVE_MULT: f32 = 3.0;
const ADAPTIVE_OFFSET: f32 = 0.08;
const MIN_ABS_FLUX: f32 = 0.15;
const MIN_ONSET_RMS: f32 = 0.008;
const MIN_ONSET_GAP_HOPS: usize = 25; // 50 ms refractory period

/// Detect attack onsets in milliseconds on a 48 kHz mono signal using a
/// 2 ms hop (`96` frames) high-pass-filtered log-energy flux envelope with
/// parabolic sub-hop peak interpolation above an adaptive noise floor.
pub fn detect_onsets_ms_mono(mono_48k: &[f32]) -> Vec<f64> {
    let n_hops = mono_48k.len() / GROOVE_HOP_FRAMES;
    if n_hops < FLUX_HALF_HOPS * 2 + 2 {
        return Vec::new();
    }

    // 1st-order high-pass filter to suppress DC drift and low-frequency hum.
    let rc = 1.0 / (std::f32::consts::TAU * HPF_CUTOFF_HZ);
    let dt = 1.0 / GROOVE_SAMPLE_RATE as f32;
    let alpha = rc / (rc + dt);
    let mut prev_x = 0.0f32;
    let mut prev_y = 0.0f32;

    // Accumulate high-pass-filtered energy per 2 ms hop via prefix sums so
    // ripple-free pre/post window energies are O(1) per hop.
    let mut prefix_sq = Vec::with_capacity(n_hops + 1);
    prefix_sq.push(0.0f64);
    for hop in 0..n_hops {
        let base = hop * GROOVE_HOP_FRAMES;
        let mut sum_sq = 0.0f64;
        for &x in &mono_48k[base..base + GROOVE_HOP_FRAMES] {
            let y = alpha * (prev_y + x - prev_x);
            prev_x = x;
            prev_y = y;
            sum_sq += (y as f64) * (y as f64);
        }
        prefix_sq.push(prefix_sq[hop] + sum_sq);
    }

    let win_frames = (FLUX_HALF_HOPS * GROOVE_HOP_FRAMES) as f64;
    let mut flux = vec![0.0f32; n_hops];
    let mut rms_after = vec![0.0f32; n_hops];
    for i in FLUX_HALF_HOPS..(n_hops - FLUX_HALF_HOPS) {
        let before_sq = (prefix_sq[i] - prefix_sq[i - FLUX_HALF_HOPS]) / win_frames;
        let after_sq = (prefix_sq[i + FLUX_HALF_HOPS] - prefix_sq[i]) / win_frames;
        rms_after[i] = after_sq.sqrt() as f32;
        let log_before = (1.0 + LOG_ENERGY_SCALE as f64 * before_sq).ln();
        let log_after = (1.0 + LOG_ENERGY_SCALE as f64 * after_sq).ln();
        flux[i] = (log_after - log_before).max(0.0) as f32;
    }

    // Adaptive local-median thresholding + peak picking with refractory window.
    let mut scratch = Vec::with_capacity(ADAPTIVE_HALF_WIN * 2 + 1);
    let mut peaks: Vec<(usize, f32)> = Vec::new();
    for i in 1..(n_hops - 1) {
        let v = flux[i];
        if v < MIN_ABS_FLUX || rms_after[i] < MIN_ONSET_RMS {
            continue;
        }
        if v < flux[i - 1] || v <= flux[i + 1] {
            continue;
        }

        let win_start = i.saturating_sub(ADAPTIVE_HALF_WIN);
        let win_end = (i + ADAPTIVE_HALF_WIN + 1).min(n_hops);
        scratch.clear();
        scratch.extend_from_slice(&flux[win_start..win_end]);
        let mid = scratch.len() / 2;
        scratch.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        let local_median = scratch[mid];
        let threshold = (local_median * ADAPTIVE_MULT + ADAPTIVE_OFFSET).max(MIN_ABS_FLUX);
        if v <= threshold {
            continue;
        }

        if let Some(last) = peaks.last_mut()
            && i - last.0 < MIN_ONSET_GAP_HOPS
        {
            if v > last.1 {
                *last = (i, v);
            }
            continue;
        }
        peaks.push((i, v));
    }

    peaks
        .into_iter()
        .map(|(i, _)| {
            let a = flux[i - 1] as f64;
            let b = flux[i] as f64;
            let c = flux[i + 1] as f64;
            let denom = 2.0 * (a - 2.0 * b + c);
            let delta = if denom.abs() > 1e-12 {
                ((a - c) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            (i as f64 + delta) * GROOVE_HOP_MS
        })
        .collect()
}

/// Detect attack onsets in milliseconds on a 48 kHz interleaved stereo signal.
#[allow(dead_code)]
pub fn detect_onsets_ms_stereo(stereo_interleaved_48k: &[f32]) -> Vec<f64> {
    let mono = mono_sum_stereo_interleaved(stereo_interleaved_48k);
    detect_onsets_ms_mono(&mono)
}

/// Classify a single beat's latency-corrected timing delta in milliseconds.
pub fn classify_delta_ms(delta_ms: f64) -> GrooveStatus {
    if delta_ms.abs() <= POCKET_BEAT_MS {
        GrooveStatus::InPocket
    } else if delta_ms < -POCKET_BEAT_MS {
        GrooveStatus::Rushing
    } else {
        GrooveStatus::Dragging
    }
}

/// Compute the overall pass verdict from average delta and in-pocket percentage.
pub fn compute_verdict(
    avg_ms: f64,
    in_pocket_pct: f64,
    matched_count: usize,
) -> Option<GrooveStatus> {
    if matched_count == 0 {
        return None;
    }
    if avg_ms.abs() <= POCKET_VERDICT_AVG_MS && in_pocket_pct >= POCKET_VERDICT_PCT {
        Some(GrooveStatus::InPocket)
    } else if avg_ms < 0.0 {
        Some(GrooveStatus::Rushing)
    } else {
        Some(GrooveStatus::Dragging)
    }
}

/// Compute `Auto` latency alignment (`median(raw_onset_ms - beat_ms)`) clamped
/// to `-100..=+100 ms`.
pub fn compute_auto_latency_ms(raw_deltas_ms: &[f64]) -> Option<i32> {
    let mut vals: Vec<f64> = raw_deltas_ms
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let n = vals.len();
    let median = if n % 2 == 1 {
        vals[n / 2]
    } else {
        0.5 * (vals[n / 2 - 1] + vals[n / 2])
    };
    Some(clamp_practice_latency_ms(median.round() as i32))
}

fn nearest_onset_within(onsets_ms: &[f64], target_ms: f64, window_ms: f64) -> Option<f64> {
    let mut best: Option<(f64, f64)> = None;
    for &onset in onsets_ms {
        let dist = (onset - target_ms).abs();
        if dist <= window_ms {
            match best {
                Some((_, best_dist)) if dist >= best_dist => {}
                _ => best = Some((onset, dist)),
            }
        }
    }
    best.map(|(onset, _)| onset)
}

fn local_beat_period_ms(expected_beats_ms: &[f64], idx: usize) -> f64 {
    if expected_beats_ms.len() < 2 {
        return DEFAULT_BEAT_PERIOD_MS;
    }
    let period = if idx == 0 {
        expected_beats_ms[1] - expected_beats_ms[0]
    } else if idx + 1 >= expected_beats_ms.len() {
        expected_beats_ms[idx] - expected_beats_ms[idx - 1]
    } else {
        0.5 * (expected_beats_ms[idx + 1] - expected_beats_ms[idx - 1])
    };
    if period.is_finite() && period > 1.0 {
        period
    } else {
        DEFAULT_BEAT_PERIOD_MS
    }
}

/// Analyze groove timing on a 48 kHz mono PCM buffer against song-space beat
/// timestamps inside `[span_start_s, span_end_s)`.
pub fn analyze_groove(
    mono_48k: &[f32],
    beat_times_song_s: &[f64],
    span_start_s: f64,
    span_end_s: f64,
    speed: f64,
    latency_offset_ms: i32,
) -> GrooveAnalysis {
    let onsets_ms = detect_onsets_ms_mono(mono_48k);
    analyze_groove_from_onsets(
        onsets_ms,
        beat_times_song_s,
        span_start_s,
        span_end_s,
        speed,
        latency_offset_ms,
    )
}

/// Analyze groove timing on a 48 kHz interleaved stereo PCM buffer (mono-summed).
pub fn analyze_groove_stereo(
    stereo_interleaved_48k: &[f32],
    beat_times_song_s: &[f64],
    span_start_s: f64,
    span_end_s: f64,
    speed: f64,
    latency_offset_ms: i32,
) -> GrooveAnalysis {
    let mono = mono_sum_stereo_interleaved(stereo_interleaved_48k);
    analyze_groove(
        &mono,
        beat_times_song_s,
        span_start_s,
        span_end_s,
        speed,
        latency_offset_ms,
    )
}

/// Convenience wrapper matching a `BeatGrid`'s step start timestamps.
#[allow(dead_code)]
pub fn analyze_groove_with_grid(
    stereo_interleaved_48k: &[f32],
    grid: &BeatGrid,
    span_start_s: f64,
    span_end_s: f64,
    speed: f64,
    latency_offset_ms: i32,
) -> GrooveAnalysis {
    let beat_times: Vec<f64> = grid.steps.iter().map(|s| s.start_s).collect();
    analyze_groove_stereo(
        stereo_interleaved_48k,
        &beat_times,
        span_start_s,
        span_end_s,
        speed,
        latency_offset_ms,
    )
}

fn analyze_groove_from_onsets(
    onsets_ms: Vec<f64>,
    beat_times_song_s: &[f64],
    span_start_s: f64,
    span_end_s: f64,
    speed: f64,
    latency_offset_ms: i32,
) -> GrooveAnalysis {
    let clamped_latency = clamp_practice_latency_ms(latency_offset_ms);
    let safe_speed = if speed.is_finite() && speed > 0.0 {
        speed
    } else {
        1.0
    };

    const EPS: f64 = 1e-6;
    let span_beats: Vec<f64> = beat_times_song_s
        .iter()
        .copied()
        .filter(|&t| t >= span_start_s - EPS && t < span_end_s - EPS)
        .collect();

    let expected_beats_ms: Vec<f64> = span_beats
        .iter()
        .map(|&t| ((t - span_start_s) / safe_speed) * 1000.0)
        .collect();

    let mut offsets = Vec::with_capacity(span_beats.len());
    let mut raw_deltas = Vec::with_capacity(span_beats.len());
    let mut in_pocket_count = 0usize;
    let mut sum_delta = 0.0f64;

    for (beat_index, (&beat_song_s, &expected_ms)) in
        span_beats.iter().zip(expected_beats_ms.iter()).enumerate()
    {
        let period_ms = local_beat_period_ms(&expected_beats_ms, beat_index);
        let window_ms = (MATCH_WINDOW_PERIOD_FRAC * period_ms).min(MAX_MATCH_WINDOW_MS);

        if let Some(raw_onset_ms) = nearest_onset_within(&onsets_ms, expected_ms, window_ms) {
            raw_deltas.push(raw_onset_ms - expected_ms);
        }

        let target_ms = expected_ms + clamped_latency as f64;
        let Some(onset_ms) = nearest_onset_within(&onsets_ms, target_ms, window_ms) else {
            continue;
        };

        let raw_delta_ms = onset_ms - expected_ms;
        let delta_ms = onset_ms - target_ms;
        let status = classify_delta_ms(delta_ms);
        if status == GrooveStatus::InPocket {
            in_pocket_count += 1;
        }
        sum_delta += delta_ms;
        offsets.push(BeatOffset {
            beat_index,
            beat_song_s,
            expected_ms,
            onset_ms,
            raw_delta_ms,
            delta_ms,
            status,
        });
    }

    let matched_count = offsets.len();
    let avg_ms = if matched_count == 0 {
        0.0
    } else {
        sum_delta / matched_count as f64
    };
    let in_pocket_pct = if matched_count == 0 {
        0.0
    } else {
        (in_pocket_count as f64 * 100.0) / matched_count as f64
    };
    let verdict = compute_verdict(avg_ms, in_pocket_pct, matched_count);
    let auto_latency_ms = compute_auto_latency_ms(&raw_deltas);

    GrooveAnalysis {
        onsets_ms,
        offsets,
        avg_ms,
        in_pocket_count,
        matched_count,
        in_pocket_pct,
        verdict,
        auto_latency_ms,
        latency_offset_ms: clamped_latency,
    }
}

/// Compute the playhead-following 32-beat detail viewport + full-pass overview bounds.
///
/// Passes with `<= 32` beats return the full pass with `is_windowed = false`.
pub fn compute_beat_viewport(total_beats: usize, playhead_beat: f64) -> GrooveViewport {
    if total_beats <= VIEWPORT_MAX_BEATS {
        return GrooveViewport {
            total_beats,
            window_start: 0,
            window_end: total_beats,
            overview_start: 0,
            overview_end: total_beats,
            is_windowed: false,
        };
    }

    let max_start = total_beats - VIEWPORT_MAX_BEATS;
    let half = (VIEWPORT_MAX_BEATS / 2) as isize;
    let center = if playhead_beat.is_finite() {
        playhead_beat.floor() as isize
    } else {
        0
    };
    let window_start = (center - half).clamp(0, max_start as isize) as usize;
    let window_end = window_start + VIEWPORT_MAX_BEATS;

    GrooveViewport {
        total_beats,
        window_start,
        window_end,
        overview_start: 0,
        overview_end: total_beats,
        is_windowed: true,
    }
}

/// Compute the 32-beat detail viewport for a playhead timestamp in milliseconds.
#[allow(dead_code)]
pub fn compute_beat_viewport_at_time(beat_times_ms: &[f64], playhead_ms: f64) -> GrooveViewport {
    let idx = beat_times_ms.partition_point(|&t| t <= playhead_ms);
    let playhead_beat = idx.saturating_sub(1) as f64;
    compute_beat_viewport(beat_times_ms.len(), playhead_beat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn add_guitar_burst(buf: &mut [f32], start_ms: f64, amp: f32) {
        let start = ((start_ms / 1000.0) * GROOVE_SAMPLE_RATE as f64).round() as usize;
        let len = (0.180 * GROOVE_SAMPLE_RATE as f64) as usize;
        for i in 0..len {
            let idx = start + i;
            if idx >= buf.len() {
                break;
            }
            let t = i as f32 / GROOVE_SAMPLE_RATE as f32;
            // Fast pick attack + harmonic body with exponential decay.
            let env = (1.0 - (-t * 1400.0).exp()) * (-t * 18.0).exp();
            let sig = 0.55 * (TAU * 220.0 * t).sin()
                + 0.30 * (TAU * 440.0 * t).sin()
                + 0.25 * (TAU * 880.0 * t).sin();
            buf[idx] += amp * env * sig;
        }
    }

    #[test]
    fn detects_sub_hop_guitar_burst_onsets_within_1_5ms() {
        let total_frames = GROOVE_SAMPLE_RATE as usize * 3;
        let mut mono = vec![0.0f32; total_frames];
        // Mix of hop-aligned and fractional-hop onset times (hop = 2 ms).
        let expected_ms = [250.0, 751.2, 1250.7, 1751.6, 2250.4];
        for &t in &expected_ms {
            add_guitar_burst(&mut mono, t, 0.7);
        }

        let detected = detect_onsets_ms_mono(&mono);
        assert_eq!(
            detected.len(),
            expected_ms.len(),
            "expected {} onsets, got {:?}",
            expected_ms.len(),
            detected
        );
        for (got, exp) in detected.iter().zip(expected_ms.iter()) {
            assert!(
                (got - exp).abs() <= 1.5,
                "onset {got:.3} ms too far from expected {exp:.3} ms"
            );
        }
    }

    #[test]
    fn ignores_silence_hum_and_sustained_chord_tail() {
        let total_frames = GROOVE_SAMPLE_RATE as usize * 3;
        // Pure silence
        assert!(detect_onsets_ms_mono(&vec![0.0f32; total_frames]).is_empty());

        // Steady 60 Hz hum
        let hum: Vec<f32> = (0..total_frames)
            .map(|i| 0.08 * (TAU * 60.0 * i as f32 / GROOVE_SAMPLE_RATE as f32).sin())
            .collect();
        assert!(
            detect_onsets_ms_mono(&hum).is_empty(),
            "60 Hz hum should not trigger onsets"
        );

        // One attack followed by a long sustained chord (no extra onsets during sustain)
        let mut chord = vec![0.0f32; total_frames];
        let attack_ms = 300.0;
        let start = ((attack_ms / 1000.0) * GROOVE_SAMPLE_RATE as f64) as usize;
        for (i, sample) in chord[start..].iter_mut().enumerate() {
            let t = i as f32 / GROOVE_SAMPLE_RATE as f32;
            let env = 1.0 - (-t * 1000.0).exp();
            *sample = 0.25
                * env
                * ((TAU * 196.0 * t).sin() + (TAU * 246.94 * t).sin() + (TAU * 293.66 * t).sin());
        }
        let detected = detect_onsets_ms_mono(&chord);
        assert_eq!(
            detected.len(),
            1,
            "expected only initial chord onset, got {detected:?}"
        );
        assert!((detected[0] - attack_ms).abs() <= 2.0);

        // Stereo mono-sum detection: signal only on Right channel
        let mut stereo = vec![0.0f32; total_frames * 2];
        let mut mono_burst = vec![0.0f32; total_frames];
        add_guitar_burst(&mut mono_burst, 500.0, 0.8);
        for (i, &s) in mono_burst.iter().enumerate() {
            stereo[i * 2 + 1] = s;
        }
        let stereo_onsets = detect_onsets_ms_stereo(&stereo);
        assert_eq!(stereo_onsets.len(), 1, "got {stereo_onsets:?}");
        assert!((stereo_onsets[0] - 500.0).abs() <= 1.5);
    }

    #[test]
    fn matches_beats_with_speed_scaling_latency_and_omits_misses() {
        // 120 BPM in song time: beats at 10.0, 10.5, 11.0, 11.5, 12.0 s.
        // Span is [10.0, 12.0) -> 4 beats inside span (12.0 belongs to next span).
        // Speed = 0.8 (80%) -> wall-clock beat spacing = 0.5 / 0.8 = 0.625 s = 625 ms:
        //   beat 0 -> 0 ms (omit: too close to start / silent rest)
        //   beat 1 -> 625 ms (play +20 ms raw, latency +15 ms => delta +5 ms InPocket)
        //   beat 2 -> 1250 ms (rest: NO onset -> omitted!)
        //   beat 3 -> 1875 ms (play +5 ms raw, latency +15 ms => delta -10 ms Rushing)
        let speed = 0.8;
        let latency_offset_ms = 15;
        let total_frames = GROOVE_SAMPLE_RATE as usize * 3;
        let mut mono = vec![0.0f32; total_frames];
        add_guitar_burst(&mut mono, 625.0 + 20.0, 0.7);
        add_guitar_burst(&mut mono, 1875.0 + 5.0, 0.7);

        let beats = [9.5, 10.0, 10.5, 11.0, 11.5, 12.0, 12.5];
        let res = analyze_groove(&mono, &beats, 10.0, 12.0, speed, latency_offset_ms);

        assert_eq!(res.matched_count, 2, "offsets: {:?}", res.offsets);
        assert_eq!(res.offsets.len(), 2);

        let b1 = &res.offsets[0];
        assert_eq!(b1.beat_index, 1);
        assert!((b1.expected_ms - 625.0).abs() < 1e-6);
        assert!((b1.delta_ms - 5.0).abs() <= 1.5, "got {}", b1.delta_ms);
        assert_eq!(b1.status, GrooveStatus::InPocket);

        let b3 = &res.offsets[1];
        assert_eq!(b3.beat_index, 3);
        assert!((b3.expected_ms - 1875.0).abs() < 1e-6);
        assert!((b3.delta_ms - (-10.0)).abs() <= 1.5, "got {}", b3.delta_ms);
        assert_eq!(b3.status, GrooveStatus::Rushing);

        assert_eq!(res.in_pocket_count, 1);
        assert!((res.in_pocket_pct - 50.0).abs() < 1e-6);
        assert_eq!(res.latency_offset_ms, 15);
    }

    #[test]
    fn enforces_match_window_cap_at_fast_and_slow_tempos() {
        // Fast tempo: 240 BPM -> period 250 ms -> 0.35 * 250 = 87.5 ms (< 120 ms cap).
        let fast_beats = [0.0, 0.25, 0.5, 0.75];
        let fast_onsets = vec![250.0 + 95.0, 500.0 + 80.0]; // 95 ms outside, 80 ms inside
        let fast = analyze_groove_from_onsets(fast_onsets, &fast_beats, 0.0, 1.0, 1.0, 0);
        assert_eq!(fast.matched_count, 1);
        assert_eq!(fast.offsets[0].beat_index, 2);

        // Slow tempo: 60 BPM -> period 1000 ms -> 0.35 * 1000 = 350 ms -> capped at 120 ms.
        let slow_beats = [0.0, 1.0, 2.0, 3.0];
        let slow_onsets = vec![1000.0 + 130.0, 2000.0 + 115.0]; // 130 ms outside, 115 ms inside
        let slow = analyze_groove_from_onsets(slow_onsets, &slow_beats, 0.0, 4.0, 1.0, 0);
        assert_eq!(slow.matched_count, 1);
        assert_eq!(slow.offsets[0].beat_index, 2);
    }

    #[test]
    fn computes_auto_latency_median_with_outlier_resistance_and_clamping() {
        assert_eq!(compute_auto_latency_ms(&[]), None);
        assert_eq!(compute_auto_latency_ms(&[f64::NAN, f64::INFINITY]), None);
        // Odd count with extreme outlier
        assert_eq!(
            compute_auto_latency_ms(&[18.0, 20.0, 22.0, 19.0, 99.0]),
            Some(20)
        );
        // Even count: median of [-12, -10, -6, 100] is -8
        assert_eq!(
            compute_auto_latency_ms(&[-12.0, -10.0, -6.0, 100.0]),
            Some(-8)
        );
        // Clamped to -100..=+100
        assert_eq!(compute_auto_latency_ms(&[140.0, 155.0]), Some(100));
        assert_eq!(compute_auto_latency_ms(&[-140.0, -155.0]), Some(-100));

        // End-to-end from PCM: 5 beats shifted by +34 ms latency
        let total_frames = GROOVE_SAMPLE_RATE as usize * 4;
        let mut mono = vec![0.0f32; total_frames];
        let beats = [0.5, 1.0, 1.5, 2.0, 2.5];
        for &b in &beats {
            add_guitar_burst(&mut mono, b * 1000.0 + 34.0, 0.7);
        }
        let analysis = analyze_groove(&mono, &beats, 0.0, 3.0, 1.0, 0);
        let auto = analysis.auto_latency_ms.expect("auto latency");
        assert!((auto - 34).abs() <= 2, "expected ~34 ms, got {auto}");
    }

    #[test]
    fn classifies_beats_and_pass_verdicts_at_exact_thresholds() {
        // Per-beat ±8 ms pocket boundary
        assert_eq!(classify_delta_ms(-8.1), GrooveStatus::Rushing);
        assert_eq!(classify_delta_ms(-8.0), GrooveStatus::InPocket);
        assert_eq!(classify_delta_ms(0.0), GrooveStatus::InPocket);
        assert_eq!(classify_delta_ms(8.0), GrooveStatus::InPocket);
        assert_eq!(classify_delta_ms(8.1), GrooveStatus::Dragging);

        // Pass verdict rules: |avg_ms| <= 6 AND >= 65% in pocket
        assert_eq!(compute_verdict(0.0, 100.0, 0), None);
        assert_eq!(compute_verdict(6.0, 65.0, 20), Some(GrooveStatus::InPocket));
        assert_eq!(
            compute_verdict(-6.0, 65.0, 20),
            Some(GrooveStatus::InPocket)
        );
        // Failing percentage threshold (64.9% < 65%) falls back to sign of avg_ms
        assert_eq!(compute_verdict(2.0, 64.9, 20), Some(GrooveStatus::Dragging));
        assert_eq!(compute_verdict(-2.0, 64.9, 20), Some(GrooveStatus::Rushing));
        // Failing avg threshold (|avg| > 6 ms) falls back to sign of avg_ms
        assert_eq!(compute_verdict(6.1, 80.0, 20), Some(GrooveStatus::Dragging));
        assert_eq!(compute_verdict(-6.1, 80.0, 20), Some(GrooveStatus::Rushing));
    }

    #[test]
    fn computes_viewport_windowing_for_short_and_long_passes() {
        // Short / exact 32-beat pass: full pass, not windowed
        let short = compute_beat_viewport(16, 4.0);
        assert_eq!(
            short,
            GrooveViewport {
                total_beats: 16,
                window_start: 0,
                window_end: 16,
                overview_start: 0,
                overview_end: 16,
                is_windowed: false,
            }
        );
        let exact = compute_beat_viewport(32, 20.0);
        assert!(!exact.is_windowed);
        assert_eq!((exact.window_start, exact.window_end), (0, 32));

        // Long pass (64 beats): clamped at start, centered in middle, clamped at end
        let start = compute_beat_viewport(64, 3.0);
        assert!(start.is_windowed);
        assert_eq!((start.window_start, start.window_end), (0, 32));
        assert_eq!((start.overview_start, start.overview_end), (0, 64));

        let mid = compute_beat_viewport(64, 30.0);
        assert!(mid.is_windowed);
        assert_eq!((mid.window_start, mid.window_end), (14, 46));
        assert_eq!((mid.overview_start, mid.overview_end), (0, 64));

        let end = compute_beat_viewport(64, 62.0);
        assert!(end.is_windowed);
        assert_eq!((end.window_start, end.window_end), (32, 64));

        // Time-based helper
        let times_ms: Vec<f64> = (0..64).map(|i| i as f64 * 500.0).collect();
        let vp_at_time = compute_beat_viewport_at_time(&times_ms, 15_000.0);
        assert_eq!((vp_at_time.window_start, vp_at_time.window_end), (14, 46));
    }

    #[test]
    fn analyzes_stereo_capture_against_beat_grid() {
        let beats = [
            crate::metronome::BeatEvent {
                time_s: 0.5,
                accent: true,
            },
            crate::metronome::BeatEvent {
                time_s: 1.0,
                accent: false,
            },
            crate::metronome::BeatEvent {
                time_s: 1.5,
                accent: false,
            },
            crate::metronome::BeatEvent {
                time_s: 2.0,
                accent: false,
            },
        ];
        let grid = crate::metronome::build_beat_grid_from_beats(&beats, 2.5);
        let total_frames = GROOVE_SAMPLE_RATE as usize * 3;
        let mut mono = vec![0.0f32; total_frames];
        for b in &beats {
            add_guitar_burst(&mut mono, b.time_s * 1000.0, 0.7);
        }
        let mut stereo = Vec::with_capacity(total_frames * 2);
        for s in mono {
            stereo.push(s);
            stereo.push(s);
        }
        let res = analyze_groove_with_grid(&stereo, &grid, 0.0, 2.5, 1.0, 0);
        assert_eq!(res.matched_count, 4);
        assert_eq!(res.verdict, Some(GrooveStatus::InPocket));
        assert_eq!(res.in_pocket_pct, 100.0);
    }
}
