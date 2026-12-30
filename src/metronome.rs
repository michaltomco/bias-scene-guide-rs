use crate::audio_codec::STREAM_CHUNK_FRAMES;
use crate::audio_io::{AudioPlayback, PlatformAudioIo, PlaybackProfile};
use crate::audio_settings::{AudioMixSettings, pct_to_click_gain};
use crate::ffmpeg_decoder::{FfmpegDecodeSpec, FfmpegPcmStream};
use crate::gp_parser::{PlaybackSlot, TabScore};
use crate::mpv::MpvPlayer;
use crate::rec_audio::{MetronomeSound, SR, make_click};
use crate::song_catalog::{LoopCoord, SavedLoop};
use crate::util::fmt_time;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const METRO_CHUNK_FRAMES: usize = 240; // 5 ms at 48 kHz
const LOOKAHEAD_S: f64 = 0.015; // matches audio_io LowLatency (--latency=10ms + tiny pipe)
const ENV_HOP: usize = 480; // 10 ms onset envelope hop at 48 kHz

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatEvent {
    pub time_s: f64,
    pub accent: bool,
}

fn beats_per_bar(time_num: i32, time_den: i32, beat_quarters: f64) -> usize {
    if time_den == 8 {
        if time_num >= 6 && time_num % 3 == 0 {
            (time_num / 3).max(1) as usize
        } else {
            time_num.max(1) as usize
        }
    } else if time_den == 4 || time_den == 2 {
        time_num.max(1) as usize
    } else {
        beat_quarters.round().max(1.0) as usize
    }
}

/// Metric count beats per measure (e.g., 4 in 4/4, 7 in 7/4, 5 in 5/8, 6 in 6/8).
pub fn metric_beats_per_bar(time_num: i32, time_den: i32, beat_quarters: f64) -> usize {
    if matches!(time_den, 2 | 4 | 8 | 16) {
        time_num.max(1) as usize
    } else {
        beat_quarters.round().max(1.0) as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BeatGridStep {
    pub index: usize,
    pub start_s: f64,
    pub end_s: f64,
    pub bar: Option<i32>,
    pub pass: Option<i32>,
    pub beat: usize,
    pub beats_in_bar: usize,
}

impl BeatGridStep {
    pub fn to_coord(&self) -> Option<LoopCoord> {
        Some(LoopCoord {
            bar: self.bar?,
            pass: self.pass.unwrap_or(1),
            beat: self.beat,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BeatGrid {
    pub steps: Vec<BeatGridStep>,
    pub has_tabs: bool,
    pub duration_s: f64,
}

impl BeatGrid {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn step_for_coord(&self, coord: &LoopCoord) -> Option<&BeatGridStep> {
        let mut fallback: Option<&BeatGridStep> = None;
        for st in &self.steps {
            if st.bar == Some(coord.bar) {
                if st.pass == Some(coord.pass) && st.beat == coord.beat {
                    return Some(st);
                }
                if fallback.is_none() && st.beat == coord.beat.clamp(1, st.beats_in_bar) {
                    fallback = Some(st);
                }
            }
        }
        fallback
    }

    pub fn snap_start(&self, t: f64) -> Option<&BeatGridStep> {
        if self.steps.is_empty() {
            return None;
        }
        let target = t.max(0.0);
        let idx = self.steps.partition_point(|s| s.start_s < target);
        let best_idx = if idx == 0 {
            0
        } else if idx >= self.steps.len() {
            self.steps.len() - 1
        } else {
            let prev = idx - 1;
            if (target - self.steps[prev].start_s).abs() <= (self.steps[idx].start_s - target).abs()
            {
                prev
            } else {
                idx
            }
        };
        self.steps.get(best_idx)
    }

    pub fn snap_end(&self, t: f64, min_start_idx: usize) -> Option<&BeatGridStep> {
        if self.steps.is_empty() {
            return None;
        }
        let min_idx = min_start_idx.min(self.steps.len() - 1);
        let target = t.max(self.steps[min_idx].start_s);
        let rel = self.steps[min_idx..].partition_point(|s| s.end_s < target);
        let idx = min_idx + rel;
        let best_idx = if idx <= min_idx {
            min_idx
        } else if idx >= self.steps.len() {
            self.steps.len() - 1
        } else {
            let prev = idx - 1;
            if (target - self.steps[prev].end_s).abs() <= (self.steps[idx].end_s - target).abs() {
                prev
            } else {
                idx
            }
        };
        self.steps.get(best_idx)
    }

    pub fn snap_range(&self, start_s: f64, end_s: f64) -> Option<(&BeatGridStep, &BeatGridStep)> {
        let s = self.snap_start(start_s.min(end_s))?;
        let e = self.snap_end(end_s.max(start_s), s.index)?;
        Some((s, e))
    }

    pub fn snap_coord_range(
        &self,
        a: &LoopCoord,
        b: &LoopCoord,
    ) -> Option<(&BeatGridStep, &BeatGridStep)> {
        let sa = self.step_for_coord(a)?;
        let sb = self.step_for_coord(b)?;
        if sa.index <= sb.index {
            Some((sa, sb))
        } else {
            Some((sb, sa))
        }
    }

    pub fn step_range_start(
        &self,
        start_s: f64,
        end_s: f64,
        delta_beats: isize,
    ) -> Option<(&BeatGridStep, &BeatGridStep)> {
        let (s, e) = self.snap_range(start_s, end_s)?;
        let new_s = (s.index as isize + delta_beats).clamp(0, e.index as isize) as usize;
        Some((&self.steps[new_s], e))
    }

    pub fn step_range_end(
        &self,
        start_s: f64,
        end_s: f64,
        delta_beats: isize,
    ) -> Option<(&BeatGridStep, &BeatGridStep)> {
        let (s, e) = self.snap_range(start_s, end_s)?;
        let max_idx = (self.steps.len() - 1) as isize;
        let new_e = (e.index as isize + delta_beats).clamp(s.index as isize, max_idx) as usize;
        Some((s, &self.steps[new_e]))
    }
}

pub fn build_beat_grid_from_tabs(
    score: &TabScore,
    tab_slots: &[PlaybackSlot],
    part_idx: usize,
    duration_s: f64,
) -> BeatGrid {
    let part = score.parts.get(part_idx).or_else(|| score.parts.first());
    let mut steps = Vec::with_capacity(tab_slots.len() * 4);
    let mut last_end = 0.0f64;

    if let Some(first) = tab_slots.first()
        && first.start_time > 0.05
    {
        let first_dur = (first.end_time - first.start_time).max(0.1);
        let (tn, td) = part
            .and_then(|p| p.measures.get(first.measure_idx))
            .map(|m| (m.time_num, m.time_den))
            .unwrap_or((4, 4));
        let bpb = metric_beats_per_bar(tn, td, first.beat_quarters);
        let beat_s = first_dur / bpb as f64;
        if beat_s >= 0.15 {
            let mut intro_starts = Vec::new();
            let mut k = 1usize;
            loop {
                let t = first.start_time - k as f64 * beat_s;
                if t < -0.001 {
                    break;
                }
                intro_starts.push(t.max(0.0));
                k += 1;
            }
            intro_starts.reverse();
            let total_intro = intro_starts.len();
            for (i, st) in intro_starts.into_iter().enumerate() {
                let en = if i + 1 < total_intro {
                    first.start_time - (total_intro - i - 1) as f64 * beat_s
                } else {
                    first.start_time
                };
                if en > st + 0.02 {
                    steps.push(BeatGridStep {
                        index: steps.len(),
                        start_s: st,
                        end_s: en,
                        bar: None,
                        pass: None,
                        beat: (i % bpb) + 1,
                        beats_in_bar: bpb,
                    });
                }
            }
        }
    }

    for slot in tab_slots {
        let dur = slot.end_time - slot.start_time;
        if dur <= 0.05 {
            continue;
        }
        let (tn, td) = part
            .and_then(|p| p.measures.get(slot.measure_idx))
            .map(|m| (m.time_num, m.time_den))
            .unwrap_or((4, 4));
        let bpb = metric_beats_per_bar(tn, td, slot.beat_quarters);
        let beat_s = dur / bpb as f64;
        for b in 0..bpb {
            let st = slot.start_time + b as f64 * beat_s;
            let en = if b + 1 == bpb {
                slot.end_time
            } else {
                slot.start_time + (b + 1) as f64 * beat_s
            };
            steps.push(BeatGridStep {
                index: steps.len(),
                start_s: st,
                end_s: en,
                bar: Some(slot.bar_number),
                pass: Some(slot.pass_num),
                beat: b + 1,
                beats_in_bar: bpb,
            });
            if en > last_end {
                last_end = en;
            }
        }
    }

    BeatGrid {
        steps,
        has_tabs: true,
        duration_s: duration_s.max(last_end),
    }
}

pub fn build_beat_grid_from_beats(beats: &[BeatEvent], duration_s: f64) -> BeatGrid {
    let mut times: Vec<f64> = beats
        .iter()
        .map(|b| b.time_s)
        .filter(|t| t.is_finite() && *t >= 0.0)
        .collect();
    times.sort_by(|a, b| a.total_cmp(b));
    times.dedup_by(|a, b| (*b - *a).abs() < 0.02);

    if times.is_empty() && duration_s > 0.0 {
        let mut t = 0.0;
        while t < duration_s {
            times.push(t);
            t += 0.5;
        }
    }

    let med_dt = {
        let mut dts: Vec<f64> = times
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|d| *d > 0.05)
            .collect();
        if dts.is_empty() {
            0.5
        } else {
            dts.sort_by(|a, b| a.total_cmp(b));
            dts[dts.len() / 2]
        }
    };

    let effective_dur = duration_s.max(times.last().copied().unwrap_or(0.0) + med_dt);
    let mut steps = Vec::with_capacity(times.len());
    for (i, &st) in times.iter().enumerate() {
        let raw_en = times
            .get(i + 1)
            .copied()
            .unwrap_or_else(|| (st + med_dt).min(effective_dur));
        let en = if raw_en > st + 0.02 {
            raw_en
        } else {
            st + med_dt.max(0.05)
        };
        if duration_s > 0.0 && st >= duration_s - 0.02 {
            break;
        }
        let clamped_en = if duration_s > 0.0 {
            en.min(duration_s).max(st + 0.02)
        } else {
            en
        };
        steps.push(BeatGridStep {
            index: steps.len(),
            start_s: st,
            end_s: clamped_en,
            bar: None,
            pass: None,
            beat: (i % 4) + 1,
            beats_in_bar: 4,
        });
    }

    BeatGrid {
        steps,
        has_tabs: false,
        duration_s: effective_dur,
    }
}

/// Resolve a persisted `SavedLoop`'s `(start_s, end_s)` against the current `BeatGrid`
/// using its `start_coord` / `end_coord` when present and matched, falling back to stored
/// timestamps otherwise.
pub fn resolve_saved_loop_bounds(l: &SavedLoop, grid: Option<&BeatGrid>) -> (f64, f64) {
    if let (Some(g), Some(sc), Some(ec)) = (grid, l.start_coord.as_ref(), l.end_coord.as_ref())
        && let Some((s, e)) = g.snap_coord_range(sc, ec)
    {
        return (s.start_s, e.end_s);
    }
    (l.start_s, l.end_s)
}

pub fn format_default_loop_label(start: &BeatGridStep, end: &BeatGridStep) -> String {
    match (start.bar, end.bar) {
        (Some(b0), Some(b1)) => {
            if start.index == end.index {
                format!("Bar {}.{}", b0, start.beat)
            } else if start.beat == 1 && end.beat == end.beats_in_bar {
                if b0 == b1 {
                    format!("Bar {}", b0)
                } else {
                    format!("Bars {}–{}", b0, b1)
                }
            } else {
                format!("Bar {}.{} – {}.{}", b0, start.beat, b1, end.beat)
            }
        }
        _ => {
            format!("{} – {}", fmt_time(start.start_s), fmt_time(end.end_s))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopCountInMode {
    PreRoll,
    Silent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoopCountInPlan {
    pub mode: LoopCountInMode,
    pub auto_fallback_silent: bool,
    pub loop_start_s: f64,
    pub pre_roll_start_s: f64,
    pub beat_count: usize,
    pub beat_dur_s: f64,
    pub total_dur_s: f64,
    pub beats: Vec<BeatEvent>,
}

impl LoopCountInPlan {
    /// 1-based countdown beat index (1..=beat_count) at elapsed seconds since Count-In start,
    /// or `None` once the Count-In has finished.
    pub fn beat_number_at(&self, elapsed_s: f64) -> Option<usize> {
        if !elapsed_s.is_finite() || elapsed_s < 0.0 || elapsed_s >= self.total_dur_s {
            return None;
        }
        let idx = (elapsed_s / self.beat_dur_s).floor() as usize;
        Some((idx + 1).min(self.beat_count))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountInStatus {
    pub mode: LoopCountInMode,
    pub beat: usize,
    pub total_beats: usize,
}

/// Choose which beat schedule drives clicks right now.
/// During an active Count-In, Count-In clicks always play (even when continuous Play
/// metronome is OFF) and replace the continuous schedule so beats never double-click.
pub fn select_active_click_beats<'a>(
    continuous_enabled: bool,
    continuous_beats: &'a [BeatEvent],
    active_count_in: Option<&'a [BeatEvent]>,
) -> Option<&'a [BeatEvent]> {
    if let Some(ci) = active_count_in {
        Some(ci)
    } else if continuous_enabled {
        Some(continuous_beats)
    } else {
        None
    }
}

/// Plan a 1-bar Count-In leading into `loop_start_s`.
/// With Tabs, matches the start bar's metric beat count and tempo.
/// Without Tabs, uses 4 beats at the local beat grid tempo (defaulting to 120 BPM if empty).
/// When `silent_pref` is false and less than 1 full bar exists before `loop_start_s`,
/// automatically falls back to `LoopCountInMode::Silent`.
#[cfg(test)]
pub fn plan_loop_count_in(
    grid: &BeatGrid,
    loop_start_s: f64,
    silent_pref: bool,
) -> LoopCountInPlan {
    plan_loop_count_in_with_beats(grid, &[], loop_start_s, silent_pref)
}

/// Plan a 1-bar Count-In leading into `loop_start_s`, using the normal metronome's
/// drum-onset-refined `song_beats` when available so Looper Count-In stays strictly
/// consistent with the live Play metronome.
pub fn plan_loop_count_in_with_beats(
    grid: &BeatGrid,
    song_beats: &[BeatEvent],
    loop_start_s: f64,
    silent_pref: bool,
) -> LoopCountInPlan {
    let start_s = loop_start_s.max(0.0);
    let (beat_count, mut beat_dur_s) = if let Some(start_step) = grid.snap_start(start_s) {
        if grid.has_tabs {
            let bc = start_step.beats_in_bar.max(1);
            let bd = match (start_step.bar, start_step.pass) {
                (Some(bar), Some(pass)) => {
                    let mut first_s = None;
                    let mut last_e = None;
                    let mut cnt = 0usize;
                    for st in &grid.steps {
                        if st.bar == Some(bar) && st.pass == Some(pass) {
                            if first_s.is_none() {
                                first_s = Some(st.start_s);
                            }
                            last_e = Some(st.end_s);
                            cnt += 1;
                        }
                    }
                    match (first_s, last_e, cnt) {
                        (Some(fs), Some(le), n) if n > 0 && le > fs => (le - fs) / n as f64,
                        _ => start_step.end_s - start_step.start_s,
                    }
                }
                _ => start_step.end_s - start_step.start_s,
            };
            (bc, bd.max(0.10))
        } else {
            let lo = start_step.index.saturating_sub(2);
            let hi = (start_step.index + 3).min(grid.steps.len());
            let mut dts: Vec<f64> = grid.steps[lo..hi]
                .iter()
                .map(|st| st.end_s - st.start_s)
                .filter(|&d| d > 0.05 && d.is_finite())
                .collect();
            let bd = if dts.is_empty() {
                0.5
            } else {
                dts.sort_by(|a, b| a.total_cmp(b));
                dts[dts.len() / 2]
            };
            (4, bd.clamp(0.15, 2.0))
        }
    } else {
        (4, 0.5)
    };

    let mut total_dur_s = beat_count as f64 * beat_dur_s;
    let has_full_pre_roll = start_s + 0.001 >= total_dur_s;
    let (mode, auto_fallback_silent) = if silent_pref {
        (LoopCountInMode::Silent, false)
    } else if !has_full_pre_roll {
        (LoopCountInMode::Silent, true)
    } else {
        (LoopCountInMode::PreRoll, false)
    };

    // Align PreRoll beats directly to the normal metronome's refined beat timestamps.
    if mode == LoopCountInMode::PreRoll && !song_beats.is_empty() {
        let end_idx = song_beats.partition_point(|b| b.time_s < start_s - 0.04);
        if end_idx >= beat_count {
            let pre_beats = song_beats[end_idx - beat_count..end_idx].to_vec();
            let pre_roll_start_s = (pre_beats[0].time_s - 0.02).max(0.0);
            let pre_total = (start_s - pre_roll_start_s).max(0.10);
            let pre_bd = pre_total / pre_beats.len() as f64;
            return LoopCountInPlan {
                mode,
                auto_fallback_silent,
                loop_start_s: start_s,
                pre_roll_start_s,
                beat_count: pre_beats.len(),
                beat_dur_s: pre_bd,
                total_dur_s: pre_total,
                beats: pre_beats,
            };
        }
    }

    // Align Silent Count-In tempo to the local median interval of `song_beats`.
    if mode == LoopCountInMode::Silent && song_beats.len() >= 2 {
        let idx = song_beats.partition_point(|b| b.time_s < start_s);
        let lo = idx.saturating_sub(2);
        let hi = (idx + 3).min(song_beats.len());
        let mut dts: Vec<f64> = song_beats[lo..hi]
            .windows(2)
            .map(|w| w[1].time_s - w[0].time_s)
            .filter(|&d| d > 0.05 && d.is_finite())
            .collect();
        if !dts.is_empty() {
            dts.sort_by(|a, b| a.total_cmp(b));
            beat_dur_s = dts[dts.len() / 2].clamp(0.10, 2.0);
            total_dur_s = beat_count as f64 * beat_dur_s;
        }
    }

    let pre_roll_start_s = if mode == LoopCountInMode::PreRoll {
        (start_s - total_dur_s).max(0.0)
    } else {
        start_s
    };

    let origin = if mode == LoopCountInMode::PreRoll {
        pre_roll_start_s
    } else {
        0.0
    };
    let beats = (0..beat_count)
        .map(|b| BeatEvent {
            time_s: origin + b as f64 * beat_dur_s,
            accent: b == 0,
        })
        .collect();

    LoopCountInPlan {
        mode,
        auto_fallback_silent,
        loop_start_s: start_s,
        pre_roll_start_s,
        beat_count,
        beat_dur_s,
        total_dur_s,
        beats,
    }
}

pub fn build_beat_schedule(
    tab_score: Option<&TabScore>,
    tab_slots: &[PlaybackSlot],
    part_idx: usize,
    fallback_bpm: f64,
    duration_s: f64,
) -> Vec<BeatEvent> {
    if let Some(score) = tab_score
        && !tab_slots.is_empty()
    {
        let part = score.parts.get(part_idx).or_else(|| score.parts.first());
        let mut beats = Vec::with_capacity(tab_slots.len() * 4);

        // Extrapolate intro beats backward before bar 1 if bar 1 starts after 0.05s
        let first = &tab_slots[0];
        if first.start_time > 0.05 {
            let first_dur = (first.end_time - first.start_time).max(0.1);
            let (tn, td) = part
                .and_then(|p| p.measures.get(first.measure_idx))
                .map(|m| (m.time_num, m.time_den))
                .unwrap_or((4, 4));
            let bpb = beats_per_bar(tn, td, first.beat_quarters);
            let beat_s = first_dur / bpb as f64;
            if beat_s >= 0.15 {
                let mut intro = Vec::new();
                let mut k: usize = 1;
                loop {
                    let t = first.start_time - k as f64 * beat_s;
                    if t < -0.001 {
                        break;
                    }
                    let accent = k.is_multiple_of(bpb);
                    intro.push(BeatEvent {
                        time_s: t.max(0.0),
                        accent,
                    });
                    k += 1;
                }
                intro.reverse();
                beats.extend(intro);
            }
        }

        for slot in tab_slots {
            let dur = slot.end_time - slot.start_time;
            if dur <= 0.05 {
                continue;
            }
            let (tn, td) = part
                .and_then(|p| p.measures.get(slot.measure_idx))
                .map(|m| (m.time_num, m.time_den))
                .unwrap_or((4, 4));
            let bpb = beats_per_bar(tn, td, slot.beat_quarters);
            let step = dur / bpb as f64;
            for b in 0..bpb {
                beats.push(BeatEvent {
                    time_s: slot.start_time + b as f64 * step,
                    accent: b == 0,
                });
            }
        }
        beats.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
        return beats;
    }

    let bpm = fallback_bpm.clamp(40.0, 240.0);
    let beat_s = 60.0 / bpm;
    let total = duration_s.max(60.0);
    let mut beats = Vec::new();
    let mut k = 0usize;
    loop {
        let t = k as f64 * beat_s;
        if t > total {
            break;
        }
        beats.push(BeatEvent {
            time_s: t,
            accent: k % 4 == 0,
        });
        k += 1;
    }
    beats
}

fn onset_envelope_from_rms_energy(energy: &[f32], hop_s: f64) -> Result<(Vec<f32>, f64), String> {
    if energy.len() < 4 {
        return Err("Audio too short for beat analysis".to_string());
    }
    let mut env = Vec::with_capacity(energy.len());
    let mut prev_log = (1.0f32 + 50.0 * energy[0]).ln();
    env.push(0.0f32);
    let mut max_v = 0.0f32;
    for &e in &energy[1..] {
        let cur_log = (1.0f32 + 50.0 * e).ln();
        let flux = (cur_log - prev_log).max(0.0);
        prev_log = cur_log;
        if flux > max_v {
            max_v = flux;
        }
        env.push(flux);
    }
    if max_v > 1e-6 {
        let inv = 1.0 / max_v;
        for v in &mut env {
            *v *= inv;
        }
    }
    Ok((env, hop_s))
}

fn compute_onset_envelope_flac_fast_path(path: &Path) -> Result<(Vec<f32>, f64), String> {
    let mut reader = claxon::FlacReader::open(path)
        .map_err(|e| format!("open FLAC {}: {}", path.display(), e))?;
    let info = reader.streaminfo();
    let sr = info.sample_rate.max(1);
    let hop = ((sr as usize) * ENV_HOP) / SR as usize;
    let hop = hop.max(64);
    let hop_s = hop as f64 / sr as f64;
    let ch = info.channels as usize;
    let bps = info.bits_per_sample;
    if ch == 0 || (bps != 16 && bps != 24) {
        return Err(format!(
            "Unsupported FLAC format ch={} bps={} in {}",
            ch,
            bps,
            path.display()
        ));
    }
    let scale = 1.0f32 / (1i64 << (bps - 1)) as f32;

    let est_frames = info.samples.unwrap_or(sr as u64 * 240) as usize;
    let mut energy = Vec::with_capacity(est_frames / hop + 16);
    let mut acc_sq = 0.0f64;
    let mut acc_cnt = 0usize;

    let mut blocks = reader.blocks();
    let mut buf = Vec::new();
    loop {
        match blocks.read_next_or_eof(buf) {
            Ok(Some(block)) => {
                let len = block.duration() as usize;
                let c0 = block.channel(0);
                if ch >= 2 {
                    let c1 = block.channel(1);
                    for i in 0..len {
                        let m = 0.5 * ((c0[i] as f32 * scale) + (c1[i] as f32 * scale)) as f64;
                        acc_sq += m * m;
                        acc_cnt += 1;
                        if acc_cnt == hop {
                            energy.push((acc_sq / hop as f64).sqrt() as f32);
                            acc_sq = 0.0;
                            acc_cnt = 0;
                        }
                    }
                } else {
                    for &s in &c0[..len] {
                        let m = (s as f32 * scale) as f64;
                        acc_sq += m * m;
                        acc_cnt += 1;
                        if acc_cnt == hop {
                            energy.push((acc_sq / hop as f64).sqrt() as f32);
                            acc_sq = 0.0;
                            acc_cnt = 0;
                        }
                    }
                }
                buf = block.into_buffer();
            }
            Ok(None) => break,
            Err(e) => return Err(format!("decode FLAC {}: {}", path.display(), e)),
        }
    }

    onset_envelope_from_rms_energy(&energy, hop_s)
}

fn compute_onset_envelope_via_ffmpeg(path: &Path) -> Result<(Vec<f32>, f64), String> {
    let mut stream = FfmpegPcmStream::open(&FfmpegDecodeSpec {
        path: path.to_path_buf(),
        start_s: None,
        duration_s: None,
        audio_filter: None,
    })?;
    let hop = ENV_HOP;
    let hop_s = hop as f64 / SR as f64;
    let mut energy = Vec::new();
    let mut acc_sq = 0.0f64;
    let mut acc_cnt = 0usize;

    while let Some(chunk) = stream.next_chunk(STREAM_CHUNK_FRAMES)? {
        for frame in chunk.as_chunks::<2>().0 {
            let m = 0.5 * (frame[0] + frame[1]) as f64;
            acc_sq += m * m;
            acc_cnt += 1;
            if acc_cnt == hop {
                energy.push((acc_sq / hop as f64).sqrt() as f32);
                acc_sq = 0.0;
                acc_cnt = 0;
            }
        }
    }

    onset_envelope_from_rms_energy(&energy, hop_s)
}

/// Decode an Audio Mix (preferring `drums`) into a normalized 10 ms log-flux onset envelope.
/// Uses the native `claxon::FlacReader` fast-path for `.flac` files and falls back to
/// streaming 48 kHz PCM via `ffmpeg` for non-FLAC formats (`.opus`, `.m4a`, `.mp3`, etc.).
pub fn compute_onset_envelope(path: &Path) -> Result<(Vec<f32>, f64), String> {
    let is_flac = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"));
    if is_flac {
        compute_onset_envelope_flac_fast_path(path)
    } else {
        compute_onset_envelope_via_ffmpeg(path)
    }
}

#[inline]
fn env_peak_near(env: &[f32], hop_s: f64, t: f64, half_win_s: f64) -> f32 {
    if env.is_empty() || t < 0.0 {
        return 0.0;
    }
    let lo = ((t - half_win_s).max(0.0) / hop_s).floor() as usize;
    let hi = ((t + half_win_s) / hop_s).ceil() as usize;
    let hi = hi.min(env.len().saturating_sub(1));
    if lo > hi || lo >= env.len() {
        return 0.0;
    }
    let mut best = 0.0f32;
    for &v in &env[lo..=hi] {
        if v > best {
            best = v;
        }
    }
    best
}

/// Refine tab-derived beats against the real drum-stem onset envelope:
/// 1. Detect half-time notation (e.g. 75 BPM tab on a 150 BPM rock beat) and insert midpoint beats.
/// 2. Snap global phase offset within ±45 ms (2 ms steps) to lock straight onto real drum transients.
pub fn refine_tab_beats_with_drums(
    mut beats: Vec<BeatEvent>,
    env: &[f32],
    hop_s: f64,
) -> Vec<BeatEvent> {
    if beats.len() < 4 || env.len() < 50 {
        return beats;
    }

    // 1. Auto double-time check for slow/half-time tabs
    let mut dts: Vec<f64> = beats
        .windows(2)
        .map(|w| w[1].time_s - w[0].time_s)
        .filter(|&d| d > 0.15 && d < 2.5)
        .collect();
    if !dts.is_empty() {
        dts.sort_by(|a, b| a.total_cmp(b));
        let med_dt = dts[dts.len() / 2];
        if med_dt > 0.68 {
            let mut on_sum = 0.0f64;
            let mut mid_sum = 0.0f64;
            let mut pairs = 0usize;
            for w in beats.windows(2) {
                let dt = w[1].time_s - w[0].time_s;
                if dt > 0.50 && dt < 1.6 {
                    let mid = 0.5 * (w[0].time_s + w[1].time_s);
                    on_sum += env_peak_near(env, hop_s, w[0].time_s, 0.025) as f64;
                    mid_sum += env_peak_near(env, hop_s, mid, 0.025) as f64;
                    pairs += 1;
                }
            }
            if pairs > 0
                && on_sum > 1e-4
                && (mid_sum / pairs as f64) >= 0.45 * (on_sum / pairs as f64)
            {
                let mut expanded = Vec::with_capacity(beats.len() * 2);
                for (i, &b) in beats.iter().enumerate() {
                    expanded.push(b);
                    if let Some(&next) = beats.get(i + 1) {
                        let dt = next.time_s - b.time_s;
                        if dt > 0.50 && dt < 1.6 {
                            expanded.push(BeatEvent {
                                time_s: 0.5 * (b.time_s + next.time_s),
                                accent: false,
                            });
                        }
                    }
                }
                beats = expanded;
            }
        }
    }

    // 2. Auto fine phase snap within [-45 ms, +45 ms] in 2 ms steps
    let score_offset = |off: f64| -> f64 {
        let mut s = 0.0f64;
        for b in &beats {
            let t = b.time_s + off;
            if t >= 0.0 {
                s += env_peak_near(env, hop_s, t, 0.012) as f64;
            }
        }
        s
    };
    let base_score = score_offset(0.0);
    let mut best_off = 0.0f64;
    let mut best_score = base_score;
    for step in -22i32..=22i32 {
        let off = step as f64 * 0.002;
        let sc = score_offset(off);
        if sc > best_score {
            best_score = sc;
            best_off = off;
        }
    }
    if best_off.abs() >= 0.002 && best_score > base_score * 1.10 {
        for b in &mut beats {
            b.time_s = (b.time_s + best_off).max(0.0);
        }
    }

    beats
}

/// Ellis (2007) dynamic programming beat detector for Songs without Tabs.
pub fn track_beats_from_onset_envelope(env: &[f32], hop_s: f64) -> Vec<BeatEvent> {
    let n = env.len();
    if n < 200 || hop_s <= 0.0 {
        return Vec::new();
    }

    // 1. Tempo estimation via weighted autocorrelation across [0.30s, 0.78s] (~77-200 BPM)
    let lo = (0.30 / hop_s).round() as usize;
    let hi = (0.78 / hop_s).round().min((n / 2) as f64) as usize;
    if hi <= lo {
        return Vec::new();
    }
    let step = if n > 12_000 { 2 } else { 1 };
    let mut best_lag = (0.50 / hop_s).round() as usize;
    let mut best_score = f64::NEG_INFINITY;
    let target_bpm = 120.0f64;
    let sigma_oct = 0.60f64;

    for lag in lo..=hi {
        let mut sum = 0.0f64;
        let limit = n - lag;
        let mut i = 0usize;
        while i < limit {
            sum += (env[i] * env[i + lag]) as f64;
            i += step;
        }
        let bpm = 60.0 / (lag as f64 * hop_s);
        let log_dist = (bpm / target_bpm).log2() / sigma_oct;
        let weight = (-0.5 * log_dist * log_dist).exp();
        let sc = sum * weight;
        if sc > best_score {
            best_score = sc;
            best_lag = lag;
        }
    }

    let t_period = best_lag as f64;
    let d_min = (t_period * 0.5).floor().max(10.0) as usize;
    let d_max = (t_period * 2.0).ceil().min((n - 1) as f64) as usize;
    if d_max <= d_min {
        return Vec::new();
    }

    // Precompute transition penalty -alpha * (ln(d / T))^2
    let alpha = 60.0f64;
    let pen: Vec<f64> = (d_min..=d_max)
        .map(|d| {
            let lr = (d as f64 / t_period).ln();
            -alpha * lr * lr
        })
        .collect();

    // 2. Dynamic programming forward pass
    let mut cum = vec![0.0f64; n];
    let mut back = vec![0usize; n];
    for t in 0..n {
        let mut best_prev = 0.0f64;
        let mut best_idx = 0usize;
        if t >= d_min {
            let upper = d_max.min(t);
            let mut has = false;
            for d in d_min..=upper {
                let cand = cum[t - d] + pen[d - d_min];
                if !has || cand > best_prev {
                    has = true;
                    best_prev = cand;
                    best_idx = t - d;
                }
            }
        }
        cum[t] = env[t] as f64 + best_prev;
        back[t] = best_idx;
    }

    // 3. Backtrack from highest-scoring tail frame
    let tail_start = n.saturating_sub((t_period * 2.0).round() as usize);
    let mut cur = tail_start;
    let mut best_tail = f64::NEG_INFINITY;
    for (t, &c) in cum.iter().enumerate().take(n).skip(tail_start) {
        if c > best_tail {
            best_tail = c;
            cur = t;
        }
    }

    let mut frames = Vec::new();
    let mut guard = 0usize;
    while cur > 0 && guard < n {
        frames.push(cur);
        let prev = back[cur];
        if prev >= cur {
            break;
        }
        cur = prev;
        guard += 1;
    }
    frames.reverse();

    if frames.is_empty() {
        return Vec::new();
    }

    let mut times: Vec<f64> = frames.into_iter().map(|f| f as f64 * hop_s).collect();

    // Extrapolate backward to 0.0 if the first beat enters later
    let med_dt = {
        let mut dts: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
        if dts.is_empty() {
            t_period * hop_s
        } else {
            dts.sort_by(|a, b| a.total_cmp(b));
            dts[dts.len() / 2]
        }
    };
    if times[0] > med_dt * 0.8 {
        let mut intro = Vec::new();
        let mut k = 1usize;
        loop {
            let t = times[0] - k as f64 * med_dt;
            if t < -0.001 {
                break;
            }
            intro.push(t.max(0.0));
            k += 1;
        }
        intro.reverse();
        intro.extend(times);
        times = intro;
    }

    times
        .into_iter()
        .enumerate()
        .map(|(i, time_s)| BeatEvent {
            time_s,
            accent: i % 4 == 0,
        })
        .collect()
}

struct ActiveCountIn {
    gen_id: u64,
    plan: Arc<LoopCountInPlan>,
    silent_elapsed_s: f64,
}

struct MetroState {
    enabled: bool,
    beats: Arc<Vec<BeatEvent>>,
    cache: BTreeMap<String, Arc<Vec<BeatEvent>>>,
    schedule_gen: u64,
    count_in_gen: u64,
    count_in: Option<ActiveCountIn>,
    active_running: bool,
    stop_flag: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct PlayMetronome {
    player: MpvPlayer,
    audio_settings: Arc<AudioMixSettings>,
    audio_io: Arc<dyn AudioPlayback>,
    state: Arc<Mutex<MetroState>>,
}

#[derive(Clone, Copy)]
struct ClickVoice {
    sound_idx: usize,
    accent: bool,
    pos: isize,
}

impl PlayMetronome {
    pub fn new(player: MpvPlayer, audio_settings: Arc<AudioMixSettings>) -> Self {
        Self::with_audio_io(player, audio_settings, Arc::new(PlatformAudioIo::new()))
    }

    pub fn with_audio_io(
        player: MpvPlayer,
        audio_settings: Arc<AudioMixSettings>,
        audio_io: Arc<dyn AudioPlayback>,
    ) -> Self {
        Self {
            player,
            audio_settings,
            audio_io,
            state: Arc::new(Mutex::new(MetroState {
                enabled: false,
                beats: Arc::new(Vec::new()),
                cache: BTreeMap::new(),
                schedule_gen: 0,
                count_in_gen: 0,
                count_in: None,
                active_running: false,
                stop_flag: Arc::new(AtomicBool::new(false)),
            })),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut st = self.state.lock().unwrap();
        st.enabled = enabled;
        if !enabled && st.count_in.is_none() {
            st.stop_flag.store(true, Ordering::Release);
            st.active_running = false;
        }
    }

    pub fn start_loop_count_in(&self, plan: LoopCountInPlan) {
        let mode = plan.mode;
        let seek_target = if mode == LoopCountInMode::PreRoll {
            plan.pre_roll_start_s
        } else {
            plan.loop_start_s
        };
        {
            let mut st = self.state.lock().unwrap();
            st.count_in_gen = st.count_in_gen.wrapping_add(1);
            let gen_id = st.count_in_gen;
            st.count_in = Some(ActiveCountIn {
                gen_id,
                plan: Arc::new(plan),
                silent_elapsed_s: 0.0,
            });
        }
        if mode == LoopCountInMode::PreRoll {
            self.player.play_from(seek_target);
        } else {
            self.player.pause_at(seek_target);
        }
        self.sync_playback(true, false);
    }

    pub fn cancel_count_in(&self) -> Option<LoopCountInMode> {
        let mut st = self.state.lock().unwrap();
        let prev = st.count_in.take().map(|ci| ci.plan.mode);
        if prev.is_some() {
            st.count_in_gen = st.count_in_gen.wrapping_add(1);
            if !st.enabled {
                st.stop_flag.store(true, Ordering::Release);
                st.active_running = false;
            }
        }
        prev
    }

    pub fn active_count_in_mode(&self) -> Option<LoopCountInMode> {
        self.state
            .lock()
            .unwrap()
            .count_in
            .as_ref()
            .map(|ci| ci.plan.mode)
    }

    pub fn is_count_in_active(&self) -> bool {
        self.state.lock().unwrap().count_in.is_some()
    }

    pub fn count_in_status(&self) -> Option<CountInStatus> {
        let (plan, silent_elapsed_s) = {
            let st = self.state.lock().unwrap();
            let ci = st.count_in.as_ref()?;
            (ci.plan.clone(), ci.silent_elapsed_s)
        };
        let elapsed = match plan.mode {
            LoopCountInMode::Silent => silent_elapsed_s,
            LoopCountInMode::PreRoll => {
                let snap = self.player.snapshot();
                let audio_now = snap.extrapolated_pos();
                (audio_now - plan.pre_roll_start_s).max(0.0)
            }
        };
        let beat = plan.beat_number_at(elapsed)?;
        Some(CountInStatus {
            mode: plan.mode,
            beat,
            total_beats: plan.beat_count,
        })
    }

    pub fn current_beats(&self) -> Arc<Vec<BeatEvent>> {
        self.state.lock().unwrap().beats.clone()
    }

    pub fn update_song_schedule(
        &self,
        cache_key: String,
        base_beats: Vec<BeatEvent>,
        has_tabs: bool,
        audio_path: Option<PathBuf>,
    ) {
        let my_gen = {
            let mut st = self.state.lock().unwrap();
            st.schedule_gen = st.schedule_gen.wrapping_add(1);
            let gen_id = st.schedule_gen;
            if let Some(cached) = st.cache.get(&cache_key).cloned() {
                st.beats = cached;
                return;
            }
            st.beats = Arc::new(base_beats.clone());
            gen_id
        };

        let Some(audio_path) = audio_path.filter(|p| p.is_file()) else {
            return;
        };

        let state_ref = self.state.clone();
        thread::spawn(move || {
            let Ok((env, hop_s)) = compute_onset_envelope(&audio_path) else {
                return;
            };
            let refined = if has_tabs {
                refine_tab_beats_with_drums(base_beats, &env, hop_s)
            } else {
                let tracked = track_beats_from_onset_envelope(&env, hop_s);
                if tracked.is_empty() {
                    base_beats
                } else {
                    tracked
                }
            };
            let arc = Arc::new(refined);
            let mut st = state_ref.lock().unwrap();
            st.cache.insert(cache_key, arc.clone());
            if st.schedule_gen == my_gen {
                st.beats = arc;
            }
        });
    }

    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap();
        if st.count_in.take().is_some() {
            st.count_in_gen = st.count_in_gen.wrapping_add(1);
        }
        st.stop_flag.store(true, Ordering::Release);
        st.active_running = false;
    }

    pub fn sync_playback(&self, mpv_playing: bool, record_busy: bool) {
        let stop_flag = {
            let mut st = self.state.lock().unwrap();
            let has_ci = st.count_in.is_some();
            let ci_silent = st
                .count_in
                .as_ref()
                .map(|c| c.plan.mode == LoopCountInMode::Silent)
                .unwrap_or(false);
            let want = (st.enabled || has_ci) && (mpv_playing || ci_silent) && !record_busy;
            if !want {
                if st.active_running {
                    st.stop_flag.store(true, Ordering::Release);
                    st.active_running = false;
                }
                return;
            }
            if st.active_running {
                return;
            }
            let sf = Arc::new(AtomicBool::new(false));
            st.stop_flag = sf.clone();
            st.active_running = true;
            sf
        };

        let player = self.player.clone();
        let audio_settings = self.audio_settings.clone();
        let audio_io = self.audio_io.clone();
        let state_ref = self.state.clone();

        thread::spawn(move || {
            let mut stream =
                match audio_io.open_playback(METRO_CHUNK_FRAMES, PlaybackProfile::LowLatency) {
                    Ok(s) => s,
                    Err(err) => {
                        eprintln!("[metronome] failed to open playback stream: {err}");
                        // Ensure Silent Count-In doesn't strand mpv paused if playback fails to open
                        let resume_fallback = {
                            let mut st = state_ref.lock().unwrap();
                            if st
                                .count_in
                                .as_ref()
                                .map(|c| c.plan.mode == LoopCountInMode::Silent)
                                .unwrap_or(false)
                            {
                                st.count_in = None;
                                st.count_in_gen = st.count_in_gen.wrapping_add(1);
                                true
                            } else {
                                false
                            }
                        };
                        if resume_fallback {
                            player.resume();
                        }
                        clear_metro_running(&state_ref, &stop_flag);
                        return;
                    }
                };

            let click_bank: Vec<(Vec<f32>, Vec<f32>)> = MetronomeSound::ALL
                .iter()
                .map(|&s| (make_click(s, true, 0.68), make_click(s, false, 0.58)))
                .collect();
            let mut voices: Vec<ClickVoice> = Vec::new();
            let mut stream_pos: Option<f64> = None;
            let mut clock_rate = 1.0f64;
            let mut seen_ci_gen: Option<u64> = None;
            let mut sample_buf = Vec::with_capacity(METRO_CHUNK_FRAMES * 2);
            let chunk_s = METRO_CHUNK_FRAMES as f64 / SR as f64;

            while !stop_flag.load(Ordering::Acquire) {
                let (cont_enabled, cont_beats, ci_opt) = {
                    let st = state_ref.lock().unwrap();
                    let ci = st
                        .count_in
                        .as_ref()
                        .map(|c| (c.gen_id, c.plan.clone(), c.silent_elapsed_s));
                    (st.enabled, st.beats.clone(), ci)
                };

                if let Some((ci_gen, plan, silent_elapsed)) = ci_opt {
                    if seen_ci_gen != Some(ci_gen) {
                        voices.clear();
                        stream_pos = None;
                        clock_rate = 1.0;
                        seen_ci_gen = Some(ci_gen);
                    }

                    let cur_sound_idx = (audio_settings.metronome_sound().as_u8() as usize)
                        .min(click_bank.len().saturating_sub(1));

                    if plan.mode == LoopCountInMode::Silent {
                        let speed = crate::mpv::clamp_speed(player.speed());
                        let win_start = silent_elapsed;
                        let win_end = win_start + chunk_s * speed;
                        let active_beats =
                            select_active_click_beats(cont_enabled, &cont_beats, Some(&plan.beats))
                                .unwrap_or(&[]);
                        schedule_beats_in_window(
                            active_beats,
                            win_start,
                            win_end,
                            cur_sound_idx,
                            &mut voices,
                        );

                        render_metro_chunk(
                            &click_bank,
                            &mut voices,
                            audio_settings.effective_click_gain(),
                            &mut sample_buf,
                        );
                        if stream.write_frames(&sample_buf).is_err() {
                            break;
                        }

                        let lead_s = if ci_gen > 0 && plan.total_dur_s >= 0.25 {
                            LOOKAHEAD_S * speed
                        } else {
                            0.0
                        };
                        let mut finished = false;
                        let mut keep_running = false;
                        {
                            let mut st = state_ref.lock().unwrap();
                            if let Some(ref mut ci) = st.count_in
                                && ci.gen_id == ci_gen
                            {
                                ci.silent_elapsed_s = win_end;
                                if win_end >= (ci.plan.total_dur_s - lead_s).max(0.0) {
                                    st.count_in = None;
                                    st.count_in_gen = st.count_in_gen.wrapping_add(1);
                                    finished = true;
                                    keep_running = st.enabled;
                                }
                            }
                        }
                        if finished {
                            player.resume();
                            voices.clear();
                            stream_pos = None;
                            clock_rate = 1.0;
                            seen_ci_gen = None;
                            if !keep_running {
                                break;
                            }
                        }
                        continue;
                    }

                    // PreRoll mode: track mpv audio clock across the pre-roll bar into loop_start_s
                    let snap = player.snapshot();
                    if !snap.playing {
                        let mut st = state_ref.lock().unwrap();
                        if st.count_in.as_ref().map(|c| c.gen_id) == Some(ci_gen) {
                            st.count_in = None;
                            st.count_in_gen = st.count_in_gen.wrapping_add(1);
                        }
                        break;
                    }
                    let audio_now = snap.extrapolated_pos();
                    let speed = crate::mpv::clamp_speed(snap.speed);
                    if audio_now >= plan.loop_start_s - 0.005 {
                        let keep_running = {
                            let mut st = state_ref.lock().unwrap();
                            if st.count_in.as_ref().map(|c| c.gen_id) == Some(ci_gen) {
                                st.count_in = None;
                                st.count_in_gen = st.count_in_gen.wrapping_add(1);
                            }
                            st.enabled
                        };
                        seen_ci_gen = None;
                        if !keep_running {
                            voices.clear();
                            break;
                        }
                        continue;
                    }

                    let target_pos = audio_now + LOOKAHEAD_S * speed;
                    let active_beats =
                        select_active_click_beats(cont_enabled, &cont_beats, Some(&plan.beats))
                            .unwrap_or(&[]);
                    let (win_start, win_end) = advance_pll_window(
                        target_pos,
                        0.0,
                        chunk_s,
                        speed,
                        &mut stream_pos,
                        &mut clock_rate,
                        &mut voices,
                        active_beats,
                        cur_sound_idx,
                    );
                    schedule_beats_in_window(
                        active_beats,
                        win_start,
                        win_end,
                        cur_sound_idx,
                        &mut voices,
                    );
                    render_metro_chunk(
                        &click_bank,
                        &mut voices,
                        audio_settings.effective_click_gain(),
                        &mut sample_buf,
                    );
                    if stream.write_frames(&sample_buf).is_err() {
                        break;
                    }
                    continue;
                }

                // Continuous Play metronome mode (no active Count-In)
                seen_ci_gen = None;
                let Some(active_beats) = select_active_click_beats(cont_enabled, &cont_beats, None)
                else {
                    break;
                };
                let snap = player.snapshot();
                if !snap.playing {
                    break;
                }
                let audio_now = snap.extrapolated_pos();
                let speed = crate::mpv::clamp_speed(snap.speed);
                let offset_s = audio_settings.metronome_offset_s();
                let target_pos = audio_now + LOOKAHEAD_S * speed;
                let cur_sound_idx = (audio_settings.metronome_sound().as_u8() as usize)
                    .min(click_bank.len().saturating_sub(1));

                let (win_start, win_end) = advance_pll_window(
                    target_pos,
                    offset_s,
                    chunk_s,
                    speed,
                    &mut stream_pos,
                    &mut clock_rate,
                    &mut voices,
                    active_beats,
                    cur_sound_idx,
                );
                schedule_beats_in_window(
                    active_beats,
                    win_start - offset_s,
                    win_end - offset_s,
                    cur_sound_idx,
                    &mut voices,
                );
                render_metro_chunk(
                    &click_bank,
                    &mut voices,
                    audio_settings.effective_click_gain(),
                    &mut sample_buf,
                );

                if stream.write_frames(&sample_buf).is_err() {
                    break;
                }
            }

            stream.stop();
            clear_metro_running(&state_ref, &stop_flag);
        });
    }
}

#[allow(clippy::too_many_arguments)] // mechanical internal PLL step helper
fn advance_pll_window(
    target_pos: f64,
    offset_s: f64,
    chunk_s: f64,
    speed: f64,
    stream_pos: &mut Option<f64>,
    clock_rate: &mut f64,
    voices: &mut Vec<ClickVoice>,
    beats: &[BeatEvent],
    cur_sound_idx: usize,
) -> (f64, f64) {
    let base_speed = crate::mpv::clamp_speed(speed);
    let win = if stream_pos.is_none_or(|sp| (target_pos - sp).abs() > 0.08 * base_speed.max(0.5)) {
        voices.clear();
        *clock_rate = base_speed;
        let beat_target = target_pos - offset_s;
        let lo_idx = beats.partition_point(|b| b.time_s < beat_target - 0.010);
        if let Some(b) = beats.get(lo_idx)
            && b.time_s <= beat_target + 0.008
        {
            voices.push(ClickVoice {
                sound_idx: cur_sound_idx,
                accent: b.accent,
                pos: 0,
            });
        }
        (target_pos, target_pos + chunk_s * base_speed)
    } else {
        let sp = stream_pos.unwrap();
        let err = target_pos - sp;
        let desired_rate = if err.abs() <= 0.004 * base_speed {
            base_speed
        } else {
            (base_speed + 0.45 * err).clamp(base_speed * 0.985, base_speed * 1.015)
        };
        *clock_rate += 0.15 * (desired_rate - *clock_rate);
        (sp, sp + chunk_s * *clock_rate)
    };
    *stream_pos = Some(win.1);
    win
}

/// Compute a 10ms-quantized metronome offset (clamped to `-2000..=+2000 ms`)
/// that snaps the nearest beat to `pos_s`.
pub fn snap_metronome_offset_ms(
    cur_offset_ms: i32,
    pos_s: f64,
    beats: &[BeatEvent],
) -> Option<i32> {
    if beats.is_empty() || !pos_s.is_finite() {
        return None;
    }
    let cur_s = cur_offset_ms as f64 / 1000.0;
    let raw_target = pos_s - cur_s;
    let idx = beats.partition_point(|b| b.time_s < raw_target);
    let cand_next = beats.get(idx);
    let cand_prev = idx.checked_sub(1).and_then(|i| beats.get(i));
    let nearest = match (cand_prev, cand_next) {
        (Some(p), Some(n)) => {
            if (p.time_s - raw_target).abs() <= (n.time_s - raw_target).abs() {
                p
            } else {
                n
            }
        }
        (Some(p), None) => p,
        (None, Some(n)) => n,
        (None, None) => return None,
    };
    let raw_ms = (((pos_s - nearest.time_s) * 100.0).round() as i32) * 10;
    Some(crate::audio_settings::clamp_metronome_offset_ms(raw_ms))
}

fn schedule_beats_in_window(
    beats: &[BeatEvent],
    win_start: f64,
    win_end: f64,
    cur_sound_idx: usize,
    voices: &mut Vec<ClickVoice>,
) {
    let span = (win_end - win_start).max(1e-6);
    let mut idx = beats.partition_point(|b| b.time_s < win_start);
    while idx < beats.len() && beats[idx].time_s < win_end {
        let b = &beats[idx];
        let frac = ((b.time_s - win_start) / span).clamp(0.0, 1.0);
        let start_off = (frac * METRO_CHUNK_FRAMES as f64)
            .round()
            .clamp(0.0, (METRO_CHUNK_FRAMES - 1) as f64) as isize;
        voices.push(ClickVoice {
            sound_idx: cur_sound_idx,
            accent: b.accent,
            pos: -start_off,
        });
        idx += 1;
    }
}

fn render_metro_chunk(
    click_bank: &[(Vec<f32>, Vec<f32>)],
    voices: &mut Vec<ClickVoice>,
    click_gain: f32,
    sample_buf: &mut Vec<f32>,
) {
    sample_buf.clear();
    for _frame in 0..METRO_CHUNK_FRAMES {
        let mut sum = 0.0f32;
        for v in voices.iter_mut() {
            if v.pos >= 0 {
                let (hi_click, lo_click) = &click_bank[v.sound_idx];
                let clk = if v.accent { hi_click } else { lo_click };
                if (v.pos as usize) < clk.len() {
                    sum += clk[v.pos as usize] * click_gain;
                }
            }
            v.pos += 1;
        }
        let sample = sum.clamp(-0.98, 0.98);
        sample_buf.push(sample);
        sample_buf.push(sample);
    }
    voices.retain(|v| {
        let (hi_click, lo_click) = &click_bank[v.sound_idx];
        let len = if v.accent {
            hi_click.len()
        } else {
            lo_click.len()
        } as isize;
        v.pos < len
    });
}

fn clear_metro_running(state: &Arc<Mutex<MetroState>>, sf: &Arc<AtomicBool>) {
    let mut st = state.lock().unwrap();
    if Arc::ptr_eq(&st.stop_flag, sf) {
        st.active_running = false;
    }
}

/// Play a single non-blocking accented preview click via the default PipeWire low-latency
/// playback adapter at `volume_pct` (0–100%).
/// Uses its own PipeWire stream so ongoing `mpv` playback is never interrupted.
pub fn play_click_preview(sound: MetronomeSound, volume_pct: f32) {
    play_click_preview_with(sound, volume_pct, Arc::new(PlatformAudioIo::new()));
}

/// Play a single non-blocking accented preview click via the injected `AudioPlayback` adapter
/// using `PlaybackProfile::LowLatency`.
pub fn play_click_preview_with(
    sound: MetronomeSound,
    volume_pct: f32,
    audio_io: Arc<dyn AudioPlayback>,
) {
    let click_gain = pct_to_click_gain(volume_pct);
    if click_gain <= 0.0 {
        return;
    }
    thread::spawn(move || {
        let mut stream =
            match audio_io.open_playback(METRO_CHUNK_FRAMES, PlaybackProfile::LowLatency) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("[metronome] failed to open click preview stream: {err}");
                    return;
                }
            };

        let click = make_click(sound, true, 0.68);
        let tail_frames = (0.025 * SR as f32) as usize;
        let mut buf = Vec::with_capacity((click.len() + tail_frames) * 2);
        for &s in &click {
            let v = (s * click_gain).clamp(-0.98, 0.98);
            buf.push(v);
            buf.push(v);
        }
        buf.resize(buf.len() + tail_frames * 2, 0.0);

        if let Err(err) = stream.write_frames(&buf) {
            eprintln!("[metronome] failed to write click preview frames: {err}");
        }
        stream.finish();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gp_parser::{self, TabMeasure, TabPart};

    #[test]
    fn test_fallback_bpm_schedule() {
        let beats = build_beat_schedule(None, &[], 0, 120.0, 5.0);
        assert!(beats.len() >= 10);
        assert!((beats[0].time_s - 0.0).abs() < 1e-6);
        assert!(beats[0].accent);
        assert!((beats[1].time_s - 0.5).abs() < 1e-6);
        assert!(!beats[1].accent);
        assert!((beats[4].time_s - 2.0).abs() < 1e-6);
        assert!(beats[4].accent);
    }

    #[test]
    fn test_tab_beat_schedule_with_mixed_meter_and_intro() {
        let mk_measure = |idx, num, den| TabMeasure {
            index: idx,
            bar_number: (idx + 1) as i32,
            time_num: num,
            time_den: den,
            tempo_bpm: 120.0,
            tempo_changes: vec![],
            repeat_start: false,
            repeat_end: 0,
            alt_endings: vec![],
            section: String::new(),
            beats: vec![],
        };
        let score = TabScore {
            title: "Test".to_string(),
            artist: "Test".to_string(),
            bar_count: 2,
            source_path: String::new(),
            parts: vec![TabPart {
                index: 0,
                name: "Bass".to_string(),
                is_percussion: false,
                is_fretted: true,
                string_count: 4,
                tuning_midi: vec![43, 38, 33, 28],
                tuning_labels: vec!["G".into(), "D".into(), "A".into(), "E".into()],
                measures: vec![mk_measure(0, 4, 4), mk_measure(1, 7, 8)],
            }],
        };
        let slots = vec![
            PlaybackSlot {
                slot_idx: 0,
                measure_idx: 0,
                bar_number: 1,
                pass_num: 1,
                beat_quarters: 4.0,
                nominal_duration: 2.0,
                start_time: 2.0,
                end_time: 4.0,
            },
            PlaybackSlot {
                slot_idx: 1,
                measure_idx: 1,
                bar_number: 2,
                pass_num: 1,
                beat_quarters: 3.5,
                nominal_duration: 1.75,
                start_time: 4.0,
                end_time: 5.75,
            },
        ];
        let beats = build_beat_schedule(Some(&score), &slots, 0, 120.0, 10.0);
        assert_eq!(beats.len(), 15);
        assert!(beats[0].accent && (beats[0].time_s - 0.0).abs() < 1e-6);
        assert!(beats[4].accent && (beats[4].time_s - 2.0).abs() < 1e-6);
        assert!(beats[8].accent && (beats[8].time_s - 4.0).abs() < 1e-6);
        assert!(!beats[9].accent && (beats[9].time_s - 4.25).abs() < 1e-6);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_pipe_sz_shrink() {
        let pipe_sz = crate::audio_io::LOW_LATENCY_PIPE_SZ_BYTES;
        let mut fds: [libc::c_int; 2] = [0; 2];
        let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
        assert_eq!(rc, 0);
        let new_sz = unsafe { libc::fcntl(fds[1], libc::F_SETPIPE_SZ, pipe_sz) };
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        assert!(new_sz >= pipe_sz, "F_SETPIPE_SZ returned {}", new_sz);
    }

    #[test]
    fn test_dp_beat_detection_synthetic() {
        let hop_s = 0.010;
        let total = 2000usize; // 20s
        let mut env = vec![0.0f32; total];
        let period_s = 60.0 / 128.0; // 0.46875s
        let mut t = 0.30f64;
        while t < 19.5 {
            let idx = (t / hop_s).round() as usize;
            if idx < total {
                env[idx] = 1.0;
            }
            t += period_s;
        }
        let beats = track_beats_from_onset_envelope(&env, hop_s);
        assert!(beats.len() >= 35, "got {} beats", beats.len());
        let mut dts: Vec<f64> = beats
            .windows(2)
            .map(|w| w[1].time_s - w[0].time_s)
            .collect();
        dts.sort_by(|a, b| a.total_cmp(b));
        let med = dts[dts.len() / 2];
        assert!(
            (med - period_s).abs() < 0.015,
            "med={} expected={}",
            med,
            period_s
        );
    }

    #[test]
    fn test_real_drums_sync() {
        let mm_drums = Path::new("/home/mito/Documents/BIAS-FX2/songs/my-medicine/drums.flac");
        let mm_tab = Path::new("/home/mito/Documents/BIAS-FX2/songs/my-medicine/tab.gp5");
        if mm_drums.is_file() && mm_tab.is_file() {
            let (env, hop_s) = compute_onset_envelope(mm_drums).expect("env mm");
            let score = gp_parser::parse_tab_file(mm_tab).expect("tab mm");
            let base = gp_parser::build_playback_slots(&score);
            let anchors = vec![
                crate::gp_parser::SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 12.63,
                },
                crate::gp_parser::SyncAnchor {
                    bar: 53,
                    pass: 1,
                    time: 179.03,
                },
            ];
            let timed = gp_parser::compute_slot_timings(&base, &anchors, 0.0);
            let raw_beats = build_beat_schedule(Some(&score), &timed, 3, 150.0, 210.0);
            let refined = refine_tab_beats_with_drums(raw_beats, &env, hop_s);
            let mid_beats: Vec<_> = refined
                .iter()
                .filter(|b| b.time_s >= 47.0 && b.time_s <= 59.0)
                .collect();
            let mut dts: Vec<f64> = mid_beats
                .windows(2)
                .map(|w| w[1].time_s - w[0].time_s)
                .collect();
            dts.sort_by(|a, b| a.total_cmp(b));
            let med = dts[dts.len() / 2];
            // Expect auto double-time from 0.80s (75 BPM) to 0.40s (150 BPM)!
            assert!((med - 0.40).abs() < 0.015, "mm med_dt={}", med);
        }

        let sch_drums = Path::new("/home/mito/Documents/BIAS-FX2/songs/schism/drums.flac");
        if sch_drums.is_file() {
            let (env, hop_s) = compute_onset_envelope(sch_drums).expect("env schism");
            let beats = track_beats_from_onset_envelope(&env, hop_s);
            assert!(beats.len() > 200, "schism beats={}", beats.len());
        }
    }

    fn mk_mixed_meter_score(
        bar_defs: &[(i32, i32, i32, f64, f64)],
    ) -> (TabScore, Vec<PlaybackSlot>) {
        let mut measures = Vec::new();
        let mut slots = Vec::new();
        for (idx, &(bar_number, num, den, s, e)) in bar_defs.iter().enumerate() {
            measures.push(TabMeasure {
                index: idx,
                bar_number,
                time_num: num,
                time_den: den,
                tempo_bpm: 120.0,
                tempo_changes: vec![],
                repeat_start: false,
                repeat_end: 0,
                alt_endings: vec![],
                section: String::new(),
                beats: vec![],
            });
            slots.push(PlaybackSlot {
                slot_idx: idx,
                measure_idx: idx,
                bar_number,
                pass_num: 1,
                beat_quarters: num as f64 * (4.0 / den as f64),
                nominal_duration: e - s,
                start_time: s,
                end_time: e,
            });
        }
        let score = TabScore {
            title: "Mixed".to_string(),
            artist: "Test".to_string(),
            bar_count: measures.len(),
            source_path: String::new(),
            parts: vec![TabPart {
                index: 0,
                name: "Bass".to_string(),
                is_percussion: false,
                is_fretted: true,
                string_count: 4,
                tuning_midi: vec![43, 38, 33, 28],
                tuning_labels: vec!["G".into(), "D".into(), "A".into(), "E".into()],
                measures,
            }],
        };
        (score, slots)
    }

    #[test]
    fn test_beat_grid_mixed_meter_4_4_7_4_5_8_6_8() {
        let (score, slots) = mk_mixed_meter_score(&[
            (1, 4, 4, 0.0, 2.0),   // 4 steps @ 0.5s
            (2, 7, 4, 2.0, 5.5),   // 7 steps @ 0.5s
            (3, 5, 8, 5.5, 6.75),  // 5 steps @ 0.25s
            (4, 6, 8, 6.75, 8.25), // 6 steps @ 0.25s (metric count beats = 6!)
        ]);
        let grid = build_beat_grid_from_tabs(&score, &slots, 0, 8.25);
        assert!(grid.has_tabs);
        assert_eq!(grid.steps.len(), 22);

        let bar1: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(1)).collect();
        let bar2: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(2)).collect();
        let bar3: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(3)).collect();
        let bar4: Vec<_> = grid.steps.iter().filter(|st| st.bar == Some(4)).collect();
        assert_eq!(bar1.len(), 4);
        assert_eq!(bar2.len(), 7);
        assert_eq!(bar3.len(), 5);
        assert_eq!(bar4.len(), 6);
        assert_eq!(bar4[0].beats_in_bar, 6);
        assert_eq!(bar4[5].beat, 6);
        assert!((bar4[5].start_s - 8.0).abs() < 1e-6);
        assert!((bar4[5].end_s - 8.25).abs() < 1e-6);
    }

    #[test]
    fn test_beat_grid_snapping_and_default_labels() {
        let (score, slots) = mk_mixed_meter_score(&[
            (13, 4, 4, 24.0, 26.0),
            (14, 4, 4, 26.0, 28.0),
            (15, 4, 4, 28.0, 30.0),
            (16, 4, 4, 30.0, 32.0),
        ]);
        let grid = build_beat_grid_from_tabs(&score, &slots, 0, 32.0);

        // Whole-bar range Bars 13–16
        let (s, e) = grid.snap_range(24.05, 31.95).unwrap();
        assert!((s.start_s - 24.0).abs() < 1e-6);
        assert!((e.end_s - 32.0).abs() < 1e-6);
        assert_eq!(format_default_loop_label(s, e), "Bars 13–16");

        // Single whole bar Bar 13
        let (s1, e1) = grid
            .snap_coord_range(
                &crate::song_catalog::LoopCoord {
                    bar: 13,
                    pass: 1,
                    beat: 1,
                },
                &crate::song_catalog::LoopCoord {
                    bar: 13,
                    pass: 1,
                    beat: 4,
                },
            )
            .unwrap();
        assert_eq!(format_default_loop_label(s1, e1), "Bar 13");

        // Sub-bar across bars (even when supplied reversed)
        let (sr, er) = grid
            .snap_coord_range(
                &crate::song_catalog::LoopCoord {
                    bar: 15,
                    pass: 1,
                    beat: 2,
                },
                &crate::song_catalog::LoopCoord {
                    bar: 13,
                    pass: 1,
                    beat: 3,
                },
            )
            .unwrap();
        assert!((sr.start_s - 25.0).abs() < 1e-6);
        assert!((er.end_s - 29.0).abs() < 1e-6);
        assert_eq!(format_default_loop_label(sr, er), "Bar 13.3 – 15.2");

        // Single beat Bar 13.2
        let (sb, eb) = grid
            .snap_coord_range(
                &crate::song_catalog::LoopCoord {
                    bar: 13,
                    pass: 1,
                    beat: 2,
                },
                &crate::song_catalog::LoopCoord {
                    bar: 13,
                    pass: 1,
                    beat: 2,
                },
            )
            .unwrap();
        assert!((sb.start_s - 24.5).abs() < 1e-6);
        assert!((eb.end_s - 25.0).abs() < 1e-6);
        assert_eq!(format_default_loop_label(sb, eb), "Bar 13.2");
    }

    #[test]
    fn test_beat_grid_step_start_end_clamping() {
        let (score, slots) = mk_mixed_meter_score(&[(1, 4, 4, 0.0, 2.0), (2, 5, 8, 2.0, 3.25)]);
        let grid = build_beat_grid_from_tabs(&score, &slots, 0, 3.25);

        // Start at Bar 1 beat 4 (1.5s), End at Bar 2 beat 1 (2.25s)
        let (s1, e1) = grid.step_range_start(1.5, 2.25, 1).unwrap();
        assert_eq!((s1.bar, s1.beat), (Some(2), 1));
        assert_eq!((e1.bar, e1.beat), (Some(2), 1));

        // Stepping start forward again clamps to min 1 beat length
        let (s2, e2) = grid.step_range_start(s1.start_s, e1.end_s, 1).unwrap();
        assert_eq!(s2.index, e2.index);

        // Stepping end backward from single-beat range clamps to min 1 beat length
        let (s3, e3) = grid.step_range_end(s2.start_s, e2.end_s, -1).unwrap();
        assert_eq!(s3.index, e3.index);

        // Stepping start past beginning clamps to step 0
        let (s4, _) = grid.step_range_start(0.0, 0.5, -5).unwrap();
        assert_eq!(s4.index, 0);

        // Stepping end past end clamps to last step
        let (_, e5) = grid.step_range_end(2.75, 3.0, 99).unwrap();
        assert_eq!(e5.index, grid.steps.len() - 1);
    }

    #[test]
    fn test_beat_grid_drum_onset_fallback() {
        let beats = vec![
            BeatEvent {
                time_s: 0.0,
                accent: true,
            },
            BeatEvent {
                time_s: 0.5,
                accent: false,
            },
            BeatEvent {
                time_s: 1.0,
                accent: false,
            },
            BeatEvent {
                time_s: 1.5,
                accent: false,
            },
            BeatEvent {
                time_s: 2.0,
                accent: true,
            },
            BeatEvent {
                time_s: 2.5,
                accent: false,
            },
        ];
        let grid = build_beat_grid_from_beats(&beats, 3.0);
        assert!(!grid.has_tabs);
        assert_eq!(grid.steps.len(), 6);
        assert_eq!(grid.steps[0].bar, None);
        assert_eq!(grid.steps[0].beat, 1);
        assert_eq!(grid.steps[4].beat, 1);
        let (s, e) = grid.snap_range(0.48, 2.02).unwrap();
        assert!((s.start_s - 0.5).abs() < 1e-6);
        assert!((e.end_s - 2.0).abs() < 1e-6);
        assert_eq!(format_default_loop_label(s, e), "0:01 – 0:02");
        let (s_next, e_next) = grid.step_range_end(s.start_s, e.end_s, 1).unwrap();
        assert!((s_next.start_s - 0.5).abs() < 1e-6);
        assert!((e_next.end_s - 2.5).abs() < 1e-6);
    }

    #[test]
    fn test_plan_loop_count_in_audio_silent_and_zero_fallback() {
        let (score, slots) = mk_mixed_meter_score(&[
            (1, 4, 4, 0.0, 2.0),    // 4 beats @ 0.5s (bar dur 2.0s)
            (2, 4, 4, 2.0, 4.0),    // 4 beats @ 0.5s (bar dur 2.0s)
            (3, 7, 4, 4.0, 7.5),    // 7 beats @ 0.5s (bar dur 3.5s)
            (4, 5, 8, 7.5, 8.75),   // 5 beats @ 0.25s (bar dur 1.25s)
            (5, 6, 8, 8.75, 10.25), // 6 beats @ 0.25s (bar dur 1.5s)
        ]);
        let grid = build_beat_grid_from_tabs(&score, &slots, 0, 10.25);

        // 1. PreRoll at bar 2 (loop_start = 2.0, bar dur = 2.0 -> pre_roll_start = 0.0)
        let p_pre = plan_loop_count_in(&grid, 2.0, false);
        assert_eq!(p_pre.mode, LoopCountInMode::PreRoll);
        assert!(!p_pre.auto_fallback_silent);
        assert_eq!(p_pre.beat_count, 4);
        assert!((p_pre.beat_dur_s - 0.5).abs() < 1e-6);
        assert!((p_pre.total_dur_s - 2.0).abs() < 1e-6);
        assert!((p_pre.pre_roll_start_s - 0.0).abs() < 1e-6);
        assert_eq!(p_pre.beats.len(), 4);
        assert!(p_pre.beats[0].accent && (p_pre.beats[0].time_s - 0.0).abs() < 1e-6);
        assert!(!p_pre.beats[1].accent && (p_pre.beats[1].time_s - 0.5).abs() < 1e-6);
        assert!(!p_pre.beats[3].accent && (p_pre.beats[3].time_s - 1.5).abs() < 1e-6);

        // 2. Auto-fallback to Silent when less than 1 full bar before loop start (0:00 and 1.0s)
        let p_zero = plan_loop_count_in(&grid, 0.0, false);
        assert_eq!(p_zero.mode, LoopCountInMode::Silent);
        assert!(p_zero.auto_fallback_silent);
        assert_eq!(p_zero.beat_count, 4);
        assert!((p_zero.pre_roll_start_s - 0.0).abs() < 1e-6);
        assert!(p_zero.beats[0].accent && (p_zero.beats[0].time_s - 0.0).abs() < 1e-6);
        assert!((p_zero.beats[3].time_s - 1.5).abs() < 1e-6);

        let p_short = plan_loop_count_in(&grid, 1.0, false);
        assert_eq!(p_short.mode, LoopCountInMode::Silent);
        assert!(p_short.auto_fallback_silent);
        assert!((p_short.loop_start_s - 1.0).abs() < 1e-6);
        assert!((p_short.pre_roll_start_s - 1.0).abs() < 1e-6);

        // 3. Explicit Silent Count-In even when plenty of audio exists before loop start
        let p_sil = plan_loop_count_in(&grid, 4.0, true);
        assert_eq!(p_sil.mode, LoopCountInMode::Silent);
        assert!(!p_sil.auto_fallback_silent);
        assert_eq!(p_sil.beat_count, 7);
        assert!((p_sil.beat_dur_s - 0.5).abs() < 1e-6);
        assert!((p_sil.total_dur_s - 3.5).abs() < 1e-6);
        assert_eq!(p_sil.beats.len(), 7);
        assert!(p_sil.beats[0].accent && (p_sil.beats[0].time_s - 0.0).abs() < 1e-6);
        assert!(!p_sil.beats[6].accent && (p_sil.beats[6].time_s - 3.0).abs() < 1e-6);
        assert_eq!(p_sil.beat_number_at(-0.01), None);
        assert_eq!(p_sil.beat_number_at(0.0), Some(1));
        assert_eq!(p_sil.beat_number_at(0.49), Some(1));
        assert_eq!(p_sil.beat_number_at(0.50), Some(2));
        assert_eq!(p_sil.beat_number_at(3.49), Some(7));
        assert_eq!(p_sil.beat_number_at(3.50), None);

        // 4. 5/8 and 6/8 start bars match metric beat count and tempo
        let p_58 = plan_loop_count_in(&grid, 7.5, false);
        assert_eq!(p_58.mode, LoopCountInMode::PreRoll);
        assert_eq!(p_58.beat_count, 5);
        assert!((p_58.beat_dur_s - 0.25).abs() < 1e-6);
        assert!((p_58.total_dur_s - 1.25).abs() < 1e-6);
        assert!((p_58.pre_roll_start_s - 6.25).abs() < 1e-6);

        let p_68 = plan_loop_count_in(&grid, 8.75, false);
        assert_eq!(p_68.mode, LoopCountInMode::PreRoll);
        assert_eq!(p_68.beat_count, 6);
        assert!((p_68.beat_dur_s - 0.25).abs() < 1e-6);
        assert!((p_68.total_dur_s - 1.5).abs() < 1e-6);
        assert!((p_68.pre_roll_start_s - 7.25).abs() < 1e-6);
    }

    #[test]
    fn test_plan_loop_count_in_no_tabs_4_beat_fallback() {
        // 150 BPM -> 0.4s per beat -> 1.6s bar
        let beats: Vec<BeatEvent> = (0..20)
            .map(|i| BeatEvent {
                time_s: i as f64 * 0.4,
                accent: i % 4 == 0,
            })
            .collect();
        let grid = build_beat_grid_from_beats(&beats, 8.0);
        assert!(!grid.has_tabs);

        let p = plan_loop_count_in(&grid, 3.2, false);
        assert_eq!(p.mode, LoopCountInMode::PreRoll);
        assert_eq!(p.beat_count, 4);
        assert!((p.beat_dur_s - 0.4).abs() < 1e-6);
        assert!((p.total_dur_s - 1.6).abs() < 1e-6);
        assert!((p.pre_roll_start_s - 1.6).abs() < 1e-6);

        // Near 0:00 without Tabs falls back to Silent 4-beat count-in
        let p_near0 = plan_loop_count_in(&grid, 0.8, false);
        assert_eq!(p_near0.mode, LoopCountInMode::Silent);
        assert!(p_near0.auto_fallback_silent);
        assert_eq!(p_near0.beat_count, 4);
        assert!((p_near0.beat_dur_s - 0.4).abs() < 1e-6);

        // Empty beat grid defaults to 4 beats at 120 BPM (0.5s)
        let empty = BeatGrid {
            steps: vec![],
            has_tabs: false,
            duration_s: 0.0,
        };
        let p_empty = plan_loop_count_in(&empty, 4.0, false);
        assert_eq!(p_empty.mode, LoopCountInMode::PreRoll);
        assert_eq!(p_empty.beat_count, 4);
        assert!((p_empty.beat_dur_s - 0.5).abs() < 1e-6);
    }

    #[test]
    fn test_plan_loop_count_in_with_beats_uses_refined_song_beats() {
        let (score, slots) = mk_mixed_meter_score(&[(1, 4, 4, 0.0, 2.0), (2, 4, 4, 2.0, 4.0)]);
        let grid = build_beat_grid_from_tabs(&score, &slots, 0, 4.0);
        // Drum-refined beats with realistic slight tempo drift
        let song_beats = vec![
            BeatEvent {
                time_s: 0.05,
                accent: true,
            },
            BeatEvent {
                time_s: 0.52,
                accent: false,
            },
            BeatEvent {
                time_s: 1.01,
                accent: false,
            },
            BeatEvent {
                time_s: 1.49,
                accent: false,
            },
            BeatEvent {
                time_s: 2.02,
                accent: true,
            },
            BeatEvent {
                time_s: 2.50,
                accent: false,
            },
        ];

        let plan = plan_loop_count_in_with_beats(&grid, &song_beats, 2.02, false);
        assert_eq!(plan.mode, LoopCountInMode::PreRoll);
        assert_eq!(plan.beats, song_beats[0..4].to_vec());
        assert!((plan.pre_roll_start_s - 0.03).abs() < 1e-6);
    }

    #[test]
    fn test_select_active_click_beats_count_in_always_fires_and_no_double_click() {
        let continuous = vec![BeatEvent {
            time_s: 2.0,
            accent: true,
        }];
        let count_in = vec![
            BeatEvent {
                time_s: 0.0,
                accent: true,
            },
            BeatEvent {
                time_s: 0.5,
                accent: false,
            },
        ];

        // Continuous OFF, no Count-In -> silent
        assert_eq!(select_active_click_beats(false, &continuous, None), None);
        // Continuous ON, no Count-In -> continuous schedule
        assert_eq!(
            select_active_click_beats(true, &continuous, None),
            Some(continuous.as_slice())
        );
        // Continuous OFF, Count-In active -> Count-In clicks STILL fire
        assert_eq!(
            select_active_click_beats(false, &continuous, Some(&count_in)),
            Some(count_in.as_slice())
        );
        // Continuous ON, Count-In active -> Count-In REPLACES continuous (no double-click)
        assert_eq!(
            select_active_click_beats(true, &continuous, Some(&count_in)),
            Some(count_in.as_slice())
        );
    }

    #[test]
    fn test_resolve_saved_loop_bounds_follows_shifted_grid_and_falls_back() {
        let (score_b, slots_b) = mk_mixed_meter_score(&[
            (1, 4, 4, 5.0, 7.0),
            (2, 4, 4, 7.0, 9.0),
            (3, 4, 4, 9.0, 11.0),
        ]);
        let grid_shifted = build_beat_grid_from_tabs(&score_b, &slots_b, 0, 11.0);

        let with_coords = crate::song_catalog::SavedLoop {
            id: "l1".to_string(),
            label: "Bar 2".to_string(),
            start_s: 2.0,
            end_s: 4.0,
            start_coord: Some(LoopCoord {
                bar: 2,
                pass: 1,
                beat: 1,
            }),
            end_coord: Some(LoopCoord {
                bar: 2,
                pass: 1,
                beat: 4,
            }),
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        assert_eq!(
            resolve_saved_loop_bounds(&with_coords, Some(&grid_shifted)),
            (7.0, 9.0)
        );
        // No grid falls back to stored timestamps
        assert_eq!(resolve_saved_loop_bounds(&with_coords, None), (2.0, 4.0));

        let no_coords = crate::song_catalog::SavedLoop {
            id: "l2".to_string(),
            label: "Stored".to_string(),
            start_s: 1.25,
            end_s: 3.75,
            start_coord: None,
            end_coord: None,
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        assert_eq!(
            resolve_saved_loop_bounds(&no_coords, Some(&grid_shifted)),
            (1.25, 3.75)
        );

        // Unmatched bar coord falls back cleanly
        let missing_bar = crate::song_catalog::SavedLoop {
            id: "l3".to_string(),
            label: "Missing".to_string(),
            start_s: 8.0,
            end_s: 10.0,
            start_coord: Some(LoopCoord {
                bar: 99,
                pass: 1,
                beat: 1,
            }),
            end_coord: Some(LoopCoord {
                bar: 100,
                pass: 1,
                beat: 4,
            }),
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        assert_eq!(
            resolve_saved_loop_bounds(&missing_bar, Some(&grid_shifted)),
            (8.0, 10.0)
        );
    }

    #[test]
    fn test_advance_pll_window_scales_with_speed() {
        let chunk_s = 0.005;
        let mut voices = Vec::new();
        for speed in [0.5, 1.5] {
            let mut sp = None;
            let mut rate = 1.0;
            let (s0, e0) = advance_pll_window(
                10.0,
                0.0,
                chunk_s,
                speed,
                &mut sp,
                &mut rate,
                &mut voices,
                &[],
                0,
            );
            assert!((s0 - 10.0).abs() < 1e-9);
            assert!(((e0 - s0) - chunk_s * speed).abs() < 1e-9);
            assert!((rate - speed).abs() < 1e-9);

            // Follow-up chunk stays locked smoothly around `speed` without resetting
            let (s1, e1) = advance_pll_window(
                e0,
                0.0,
                chunk_s,
                speed,
                &mut sp,
                &mut rate,
                &mut voices,
                &[],
                0,
            );
            assert!((s1 - e0).abs() < 1e-9);
            assert!(((e1 - s1) - chunk_s * speed).abs() < 1e-6);
            assert!((rate - speed).abs() < 1e-4);
        }
    }

    fn wait_until(timeout: std::time::Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if cond() {
                return true;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
        cond()
    }

    fn peak_abs_range(stereo: &[f32], start_frame: usize, end_frame: usize) -> f32 {
        let lo = (start_frame * 2).min(stereo.len());
        let hi = (end_frame * 2).min(stereo.len());
        stereo[lo..hi]
            .iter()
            .fold(0.0f32, |acc, &s| acc.max(s.abs()))
    }

    #[test]
    fn snap_metronome_offset_snaps_nearest_beat_and_clamps() {
        assert_eq!(snap_metronome_offset_ms(0, 1.0, &[]), None);
        let beats = vec![
            BeatEvent {
                time_s: 1.0,
                accent: true,
            },
            BeatEvent {
                time_s: 1.5,
                accent: false,
            },
            BeatEvent {
                time_s: 2.0,
                accent: false,
            },
        ];
        // Playhead 120ms late relative to beat at 1.0s -> +120ms offset
        assert_eq!(snap_metronome_offset_ms(0, 1.12, &beats), Some(120));
        // Playhead 80ms early relative to beat at 1.5s -> -80ms offset
        assert_eq!(snap_metronome_offset_ms(0, 1.42, &beats), Some(-80));
        // Clamps to +/-2000ms
        assert_eq!(snap_metronome_offset_ms(0, 5.5, &beats), Some(2000));
        assert_eq!(snap_metronome_offset_ms(0, -2.5, &beats), Some(-2000));
    }

    #[test]
    fn play_metronome_continuous_aligns_clicks_with_low_latency_and_stops_cleanly() {
        let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
        let player = MpvPlayer::new();
        let settings = Arc::new(AudioMixSettings::new(1.0, 50.0, false));
        let metro = PlayMetronome::with_audio_io(player.clone(), settings, fake.clone());

        // Use a periodic beat grid so wall-clock thread startup jitter under parallel CPU load
        // never skips the only beat in the schedule.
        let beats: Vec<BeatEvent> = (0..100)
            .map(|i| BeatEvent {
                time_s: i as f64 * 0.05,
                accent: i % 4 == 0,
            })
            .collect();
        metro.update_song_schedule("test_cont".to_string(), beats, false, None);
        metro.set_enabled(true);
        player.play_from(0.0);
        metro.sync_playback(true, false);

        assert!(
            wait_until(std::time::Duration::from_secs(1), || {
                let frames = fake.playback_frames();
                frames.len() >= METRO_CHUNK_FRAMES * 2
                    && peak_abs_range(&frames, 0, frames.len() / 2) > 0.05
            }),
            "expected continuous metronome to emit aligned click frames, got len={} peak={}",
            fake.playback_frames().len(),
            {
                let frames = fake.playback_frames();
                peak_abs_range(&frames, 0, frames.len() / 2)
            }
        );
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::LowLatency]
        );

        // Stop cleanly and confirm no further frames are emitted after teardown.
        metro.stop();
        thread::sleep(std::time::Duration::from_millis(25));
        let len_after_stop = fake.playback_frames().len();
        thread::sleep(std::time::Duration::from_millis(25));
        assert_eq!(
            fake.playback_frames().len(),
            len_after_stop,
            "playback frames continued growing after stop()"
        );

        // Re-syncing after stop opens a fresh LowLatency playback stream.
        metro.sync_playback(true, false);
        assert!(
            wait_until(std::time::Duration::from_secs(1), || {
                fake.open_playback_count() == 2
            }),
            "expected sync_playback after stop() to reopen stream"
        );
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::LowLatency, PlaybackProfile::LowLatency]
        );
        metro.stop();
        player.stop_and_close();
    }

    #[test]
    fn play_metronome_silent_count_in_emits_clicks_and_finishes_cleanly() {
        let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
        let player = MpvPlayer::new();
        let settings = Arc::new(AudioMixSettings::new(1.0, 50.0, false));
        let metro = PlayMetronome::with_audio_io(player.clone(), settings, fake.clone());

        // Continuous metronome is OFF; Silent Count-In must still emit clicks.
        metro.set_enabled(false);
        let plan = LoopCountInPlan {
            mode: LoopCountInMode::Silent,
            auto_fallback_silent: false,
            loop_start_s: 4.0,
            pre_roll_start_s: 4.0,
            beat_count: 2,
            beat_dur_s: 0.025,
            total_dur_s: 0.050,
            beats: vec![
                BeatEvent {
                    time_s: 0.0,
                    accent: true,
                },
                BeatEvent {
                    time_s: 0.025,
                    accent: false,
                },
            ],
        };
        metro.start_loop_count_in(plan);

        assert!(
            wait_until(std::time::Duration::from_secs(1), || {
                !metro.is_count_in_active()
            }),
            "expected silent count-in to complete"
        );
        thread::sleep(std::time::Duration::from_millis(20));

        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::LowLatency]
        );
        let stereo = fake.playback_frames();
        let total_frames = stereo.len() / 2;
        assert!(
            (2400..=2640).contains(&total_frames),
            "expected ~2400 frames (50 ms at 48 kHz), got {total_frames}"
        );
        assert!(
            peak_abs_range(&stereo, 0, METRO_CHUNK_FRAMES) > 0.05,
            "expected beat 1 accent click near frame 0"
        );
        let beat2_frame = (0.025 * SR as f64) as usize; // 1200
        assert!(
            peak_abs_range(&stereo, beat2_frame, beat2_frame + METRO_CHUNK_FRAMES) > 0.05,
            "expected beat 2 click near frame {beat2_frame}"
        );
        player.stop_and_close();
    }

    #[test]
    fn play_metronome_preroll_count_in_emits_clicks_with_continuous_off() {
        let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
        let player = MpvPlayer::new();
        let settings = Arc::new(AudioMixSettings::new(1.0, 50.0, false));
        let metro = PlayMetronome::with_audio_io(player.clone(), settings, fake.clone());

        metro.set_enabled(false);
        let plan = LoopCountInPlan {
            mode: LoopCountInMode::PreRoll,
            auto_fallback_silent: false,
            loop_start_s: 1.06,
            pre_roll_start_s: 1.0,
            beat_count: 2,
            beat_dur_s: 0.03,
            total_dur_s: 0.06,
            beats: vec![
                BeatEvent {
                    time_s: 1.0 + LOOKAHEAD_S,
                    accent: true,
                },
                BeatEvent {
                    time_s: 1.045,
                    accent: false,
                },
            ],
        };
        metro.start_loop_count_in(plan);

        assert!(
            wait_until(std::time::Duration::from_secs(1), || {
                !metro.is_count_in_active()
            }),
            "expected pre-roll count-in to complete"
        );
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::LowLatency]
        );
        let stereo = fake.playback_frames();
        assert!(
            peak_abs_range(&stereo, 0, stereo.len() / 2) > 0.05,
            "expected pre-roll count-in to emit audible click energy"
        );
        // After PreRoll completes with continuous metronome OFF, worker stops cleanly.
        thread::sleep(std::time::Duration::from_millis(20));
        let len_after_finish = fake.playback_frames().len();
        thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(fake.playback_frames().len(), len_after_finish);
        player.stop_and_close();
    }

    #[test]
    fn play_click_preview_with_uses_low_latency_and_respects_zero_volume() {
        let fake = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());

        play_click_preview_with(MetronomeSound::Woodblock, 0.0, fake.clone());
        thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(fake.open_playback_count(), 0);
        assert!(fake.playback_frames().is_empty());

        play_click_preview_with(MetronomeSound::Woodblock, 60.0, fake.clone());
        assert!(
            wait_until(std::time::Duration::from_secs(1), || {
                !fake.playback_frames().is_empty()
            }),
            "expected click preview to emit stereo PCM frames"
        );
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::LowLatency]
        );
        assert!(
            wait_until(std::time::Duration::from_secs(1), || {
                fake.playback_finish_count() == 1
            }),
            "expected click preview to drain via finish(), got finish={} stop={}",
            fake.playback_finish_count(),
            fake.playback_stop_count()
        );
        assert_eq!(fake.playback_stop_count(), 0);
        let stereo = fake.playback_frames();
        let total_frames = stereo.len() / 2;
        assert!(peak_abs_range(&stereo, 0, total_frames) > 0.05);
        assert_eq!(stereo[stereo.len() - 1], 0.0);
        assert_eq!(stereo[stereo.len() - 2], 0.0);
    }

    #[test]
    fn compute_onset_envelope_falls_back_to_ffmpeg_for_non_flac() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("maple-metro-ffmpeg-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let m4a_path = dir.join("drums.m4a");
        std::fs::write(&m4a_path, b"fake-m4a").expect("write fake m4a");

        // Emit 4 seconds of 48 kHz stereo PCM with sharp impulses every 0.50 s (120 BPM).
        let fake_script = r#"#!/usr/bin/env python3
import struct, sys
sr = 48000
total_frames = sr * 4
chunk = 4800
for base in range(0, total_frames, chunk):
    buf = bytearray()
    for i in range(base, min(base + chunk, total_frames)):
        pos_in_beat = i % (sr // 2)
        v = 0.8 if pos_in_beat < 240 else 0.0
        buf.extend(struct.pack("<2f", v, v))
    sys.stdout.buffer.write(buf)
sys.stdout.buffer.flush()
"#;
        crate::ffmpeg_decoder::with_fake_ffmpeg(fake_script, || {
            let (env, hop_s) = compute_onset_envelope(&m4a_path).expect("onset env via ffmpeg");
            assert!((hop_s - 0.01).abs() < 1e-6, "hop_s={hop_s}");
            assert_eq!(env.len(), 400);
            let max_peak = env.iter().copied().fold(0.0f32, f32::max);
            assert!(max_peak > 0.99, "expected normalized peak, got {max_peak}");
            let beats = track_beats_from_onset_envelope(&env, hop_s);
            assert!(
                beats.len() >= 2,
                "expected at least 2 tracked beats, got {}",
                beats.len()
            );
            let mut dts: Vec<f64> = beats
                .windows(2)
                .map(|w| w[1].time_s - w[0].time_s)
                .collect();
            dts.sort_by(|a, b| a.total_cmp(b));
            let med = dts[dts.len() / 2];
            assert!(
                (med - 0.50).abs() < 0.03,
                "expected ~0.50s period, got {med}"
            );
        });

        let fail_script = "#!/usr/bin/env bash\necho \"decode failure\" >&2\nexit 12\n";
        crate::ffmpeg_decoder::with_fake_ffmpeg(fail_script, || {
            let err = compute_onset_envelope(&m4a_path).expect_err("expected ffmpeg error");
            assert!(err.contains("decode failure"), "{err}");
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compute_onset_envelope_uses_claxon_fast_path_for_flac() {
        use flacenc::component::BitRepr;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("maple-metro-flac-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let flac_path = dir.join("drums.flac");
        let frames = SR as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = if (i % 24_000) < 480 { 24_000 } else { 0 };
            samples.push(v);
            samples.push(v);
        }
        let cfg = flacenc::config::Encoder::default();
        let verified = flacenc::error::Verify::into_verified(cfg).expect("verify config");
        let source = flacenc::source::MemSource::from_samples(&samples, 2, 16, SR as usize);
        let stream =
            flacenc::encode_with_fixed_block_size(&verified, source, 1024).expect("encode flac");
        let mut sink = flacenc::bitsink::ByteSink::new();
        stream.write(&mut sink).expect("serialize flac");
        std::fs::write(&flac_path, sink.as_slice()).expect("write flac");

        let fail_script =
            "#!/usr/bin/env bash\necho \"ffmpeg must not run for flac\" >&2\nexit 99\n";
        crate::ffmpeg_decoder::with_fake_ffmpeg(fail_script, || {
            let (env, hop_s) = compute_onset_envelope(&flac_path).expect("flac fast path");
            assert!((hop_s - 0.01).abs() < 1e-6, "hop_s={hop_s}");
            assert!(env.len() >= 90, "env len={}", env.len());
            let max_peak = env.iter().copied().fold(0.0f32, f32::max);
            assert!(max_peak > 0.99, "expected normalized peak, got {max_peak}");
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
