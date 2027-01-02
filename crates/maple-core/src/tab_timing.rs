//! Pure time mapping for Tabs, including repeats, Sync Anchors and audio offset.

use crate::gp_parser::{TabMeasure, TabPart, TabScore};
use crate::song_catalog::LoopCoord;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncAnchor {
    pub bar: i32,
    #[serde(default = "default_pass")]
    pub pass: i32,
    pub time: f64,
}

fn default_pass() -> i32 {
    1
}

pub fn normalize_anchor_pass(pass: i32) -> i32 {
    pass.max(default_pass())
}

/// Keep the last finite time for each bar and pass, in catalog order.
pub fn normalize_anchors(anchors: &[SyncAnchor]) -> Vec<SyncAnchor> {
    let mut by_bar = BTreeMap::new();
    for a in anchors.iter().filter(|a| a.time.is_finite()) {
        let pass = normalize_anchor_pass(a.pass);
        let time = round_cs(a.time);
        by_bar.insert(
            (a.bar, pass),
            SyncAnchor {
                bar: a.bar,
                pass,
                time,
            },
        );
    }
    by_bar.into_values().collect()
}

#[derive(Clone, Debug)]
pub struct PlaybackSlot {
    pub slot_idx: usize,
    pub measure_idx: usize,
    pub bar_number: i32,
    pub pass_num: i32,
    pub beat_quarters: f64,
    pub nominal_duration: f64,
    pub start_time: f64,
    pub end_time: f64,
}

/// Metric count beats per measure (e.g., 4 in 4/4, 7 in 7/4, 5 in 5/8, 6 in 6/8).
pub fn metric_beats_per_bar(time_num: i32, time_den: i32, beat_quarters: f64) -> usize {
    if matches!(time_den, 2 | 4 | 8 | 16) {
        time_num.max(1) as usize
    } else {
        beat_quarters.round().max(1.0) as usize
    }
}

#[derive(Clone, Debug, Default)]
pub struct TabTimingMap {
    slots: Arc<[PlaybackSlot]>,
    beats_per_measure: Arc<[usize]>,
}

impl TabTimingMap {
    pub fn raw(score: &TabScore) -> Self {
        let beats_per_measure = score
            .parts
            .first()
            .into_iter()
            .flat_map(|part| &part.measures)
            .map(|m| metric_beats_per_bar(m.time_num, m.time_den, measure_quarters(m)))
            .collect();
        Self {
            slots: build_playback_slots(score).into(),
            beats_per_measure,
        }
    }

    /// Apply Song audio timing to the original score durations. Reapplying never adds drift.
    pub fn synced(&self, anchors: &[SyncAnchor], offset: f64) -> Self {
        Self {
            slots: compute_slot_timings(&self.slots, &normalize_anchors(anchors), offset).into(),
            beats_per_measure: self.beats_per_measure.clone(),
        }
    }

    /// Metric beats per bar and their Song duration in seconds on the current pass.
    pub fn metric_beat_at(&self, time: f64) -> Option<(usize, f64)> {
        let (index, _) = self.locate_time(time);
        let slot = self.slots.get(index)?;
        let count = self.beats_per_measure[slot.measure_idx];
        Some((count, (slot.end_time - slot.start_time) / count as f64))
    }

    /// Effective quarter-note tempo of the mapped bar, extending the first bar into the intro.
    pub fn tempo_at(&self, time: f64) -> f64 {
        let (index, _) = self.locate_time(time);
        self.slots
            .get(index)
            .filter(|s| time < s.end_time)
            .map(|s| normalize_tempo(60.0 * s.beat_quarters / (s.end_time - s.start_time)))
            .unwrap_or(DEFAULT_TEMPO)
    }

    pub fn snap_bar_start(&self, time: f64) -> f64 {
        let (index, _) = self.locate_time(time);
        self.slots
            .get(index)
            .filter(|s| s.start_time <= time && time < s.end_time)
            .map_or(time, |s| s.start_time)
    }

    /// Keep a Recording Loop end within 50 ms of a bar start where it is.
    pub fn snap_bar_end(&self, time: f64) -> f64 {
        let (index, _) = self.locate_time(time);
        self.slots
            .get(index)
            .filter(|s| s.start_time + 0.05 < time && time <= s.end_time)
            .map_or(time, |s| s.end_time)
    }

    /// Sync analysis includes bars touching either edge.
    pub fn slots_covering(&self, start: f64, end: f64) -> impl Iterator<Item = &PlaybackSlot> {
        self.slots
            .iter()
            .filter(move |s| s.end_time >= start && s.start_time <= end)
    }

    /// The compact Tab Timeline discards edge slivers and uses local slot indices.
    pub fn record_window(&self, start: f64, end: f64) -> Self {
        let slots = self
            .slots_covering(start, end)
            .filter(|s| s.end_time > start + 0.05 && s.start_time < end - 0.05)
            .enumerate()
            .map(|(slot_idx, s)| PlaybackSlot {
                slot_idx,
                ..s.clone()
            })
            .collect();
        Self {
            slots,
            beats_per_measure: self.beats_per_measure.clone(),
        }
    }

    pub fn locate_time(&self, t: f64) -> (usize, f64) {
        let slots = self.slots();
        if slots.is_empty() {
            return (0, 0.0);
        }
        if t <= slots[0].start_time {
            return (0, 0.0);
        }
        if t >= slots.last().unwrap().end_time {
            return (slots.len() - 1, 1.0);
        }
        let idx = slots
            .partition_point(|s| s.start_time <= t)
            .saturating_sub(1)
            .min(slots.len() - 1);
        let s = &slots[idx];
        let span = (s.end_time - s.start_time).max(1e-6);
        let frac = ((t - s.start_time) / span).clamp(0.0, 1.0);
        (idx, frac)
    }

    pub fn pick_slot_for_measure(
        &self,
        measure_idx: usize,
        current_time: f64,
    ) -> Option<&PlaybackSlot> {
        let mut best: Option<&PlaybackSlot> = None;
        let mut best_dist = f64::INFINITY;
        for s in self.slots() {
            if s.measure_idx != measure_idx {
                continue;
            }
            let d = (s.start_time - current_time).abs();
            if d < best_dist {
                best_dist = d;
                best = Some(s);
            }
        }
        best
    }

    pub fn slots(&self) -> &[PlaybackSlot] {
        &self.slots
    }

    pub fn same_timing(&self, other: &Self) -> bool {
        self.beats_per_measure == other.beats_per_measure
            && self.slots.len() == other.slots.len()
            && self.slots.iter().zip(other.slots.iter()).all(|(x, y)| {
                x.bar_number == y.bar_number
                    && x.pass_num == y.pass_num
                    && x.start_time.to_bits() == y.start_time.to_bits()
                    && x.end_time.to_bits() == y.end_time.to_bits()
                    && x.beat_quarters.to_bits() == y.beat_quarters.to_bits()
            })
    }

    /// The bar number, pass and metric beat are all one-based.
    pub fn beat_time(&self, bar: i32, pass: i32, beat: usize) -> Option<f64> {
        let slot = self
            .slots
            .iter()
            .find(|s| s.bar_number == bar && s.pass_num == pass)?;
        let count = self.beats_per_measure[slot.measure_idx];
        (1..=count)
            .contains(&beat)
            .then(|| slot.beat_span(beat - 1, count).0)
    }

    pub fn beat_at(&self, time: f64) -> Option<(i32, i32, usize)> {
        let (index, _) = self.locate_time(time);
        let slot = self.slots.get(index)?;
        let count = self.beats_per_measure[slot.measure_idx];
        let beat = (0..count).find(|&beat| time < slot.beat_span(beat, count).1)?;
        (time >= slot.start_time).then_some((slot.bar_number, slot.pass_num, beat + 1))
    }
}

impl PlaybackSlot {
    /// Guitar Pro notes can start at the very end of a measure (#276).
    pub fn note_span(&self, start_frac: f64, dur_quarters: f64) -> (f64, f64) {
        let available = (1.0 - start_frac).max(0.001);
        let fraction =
            (dur_quarters / self.beat_quarters.max(0.25)).clamp(0.02_f64.min(available), available);
        let duration = (self.end_time - self.start_time).max(0.01);
        (
            self.start_time + start_frac * duration,
            self.start_time + (start_frac + fraction) * duration,
        )
    }

    /// A zero-based metric beat, with adjacent spans sharing an exact boundary.
    pub fn beat_span(&self, beat_idx: usize, count: usize) -> (f64, f64) {
        let count = count.max(1);
        let beat = beat_idx.min(count - 1);
        let boundary = |b| {
            if b == count {
                self.end_time
            } else {
                self.start_time + b as f64 / count as f64 * (self.end_time - self.start_time)
            }
        };
        (boundary(beat), boundary(beat + 1))
    }
}

pub const MIN_TEMPO: f64 = 40.0;
pub const MAX_TEMPO: f64 = 240.0;
pub const DEFAULT_TEMPO: f64 = 120.0;

pub fn normalize_tempo(bpm: f64) -> f64 {
    if bpm.is_finite() && bpm > 0.0 {
        bpm.clamp(MIN_TEMPO, MAX_TEMPO)
    } else {
        DEFAULT_TEMPO
    }
}

/// Synthesizes an empty 4/4 [`TabScore`] covering `duration_s` at `bpm` so songs without
/// a local Guitar Pro file still support tab playhead dragging and loop picking.
pub(crate) fn build_empty_tab_score(
    title: &str,
    duration_s: f64,
    bpm: f64,
    default_inst: &str,
) -> TabScore {
    let eff_bpm = normalize_tempo(bpm);
    let bar_dur = 4.0 * 60.0 / eff_bpm;
    let bar_count = (duration_s.max(bar_dur) / bar_dur)
        .ceil()
        .clamp(1.0, 2000.0) as usize;
    let measures: Vec<TabMeasure> = (0..bar_count)
        .map(|i| TabMeasure {
            index: i,
            bar_number: (i + 1) as i32,
            time_num: 4,
            time_den: 4,
            tempo_bpm: eff_bpm,
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats: Vec::new(),
        })
        .collect();
    let (name, string_count, tuning_midi, tuning_labels) =
        if default_inst.eq_ignore_ascii_case("bass") {
            (
                "Bass".to_string(),
                4,
                vec![43, 38, 33, 28],
                vec![
                    "G".to_string(),
                    "D".to_string(),
                    "A".to_string(),
                    "E".to_string(),
                ],
            )
        } else {
            (
                "Guitar".to_string(),
                6,
                vec![64, 59, 55, 50, 45, 40],
                vec![
                    "E".to_string(),
                    "B".to_string(),
                    "G".to_string(),
                    "D".to_string(),
                    "A".to_string(),
                    "E".to_string(),
                ],
            )
        };
    let part = TabPart {
        index: 0,
        name,
        is_percussion: false,
        is_fretted: true,
        string_count,
        tuning_midi,
        tuning_labels,
        measures,
    };
    TabScore {
        title: title.to_string(),
        artist: String::new(),
        parts: vec![part],
        bar_count,
        source_path: String::new(),
    }
}

fn measure_quarters(m: &TabMeasure) -> f64 {
    (m.time_num as f64 * (4.0 / m.time_den.max(1) as f64)).max(0.25)
}

// ---------------------------------------------------------------------------
// Playback traversal & Sync Anchor timing engine
// ---------------------------------------------------------------------------

pub fn measure_duration_sec(m: &TabMeasure) -> (f64, f64) {
    let beat_q = measure_quarters(m);
    let bpm = normalize_tempo(m.tempo_bpm);
    if m.tempo_changes.is_empty() {
        return (beat_q, beat_q * (60.0 / bpm));
    }
    let mut pts = vec![(0.0, bpm)];
    let mut rest: Vec<(f64, f64)> = m
        .tempo_changes
        .iter()
        .map(|&(f, b)| (f.clamp(0.0, 1.0), normalize_tempo(b)))
        .collect();
    rest.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.extend(rest);
    let mut dur = 0.0;
    for i in 0..pts.len() {
        let (f0, b0) = pts[i];
        let f1 = if i + 1 < pts.len() { pts[i + 1].0 } else { 1.0 };
        if f1 > f0 {
            dur += beat_q * (f1 - f0) * (60.0 / b0);
        }
    }
    (beat_q, dur.max(0.05))
}

fn build_playback_slots(score: &TabScore) -> Vec<PlaybackSlot> {
    let Some(first_part) = score.parts.first() else {
        return Vec::new();
    };
    let measures = &first_part.measures;
    let n = measures.len();
    if n == 0 {
        return Vec::new();
    }
    let cap = (n * 8).max(64);
    let mut slots = Vec::new();
    let mut idx = 0usize;
    let mut rep_start = 0usize;
    let mut pass_num = 1i32;
    let mut in_repeat = false;
    let mut last_rep_end: Option<usize> = None;
    let mut end_rem: HashMap<usize, i32> = HashMap::new();

    while idx < n && slots.len() < cap {
        let m = &measures[idx];
        if in_repeat && last_rep_end.map(|lr| idx > lr).unwrap_or(false) && m.alt_endings.is_empty()
        {
            pass_num = 1;
            in_repeat = false;
            last_rep_end = None;
            rep_start = idx;
        }
        if m.repeat_start && !in_repeat {
            rep_start = idx;
            pass_num = 1;
            in_repeat = true;
        }
        if !m.alt_endings.is_empty() && !m.alt_endings.contains(&pass_num) {
            idx += 1;
            continue;
        }
        let (beat_q, dur_s) = measure_duration_sec(m);
        slots.push(PlaybackSlot {
            slot_idx: slots.len(),
            measure_idx: idx,
            bar_number: m.bar_number,
            pass_num,
            beat_quarters: beat_q,
            nominal_duration: dur_s,
            start_time: 0.0,
            end_time: 0.0,
        });
        if m.repeat_end >= 2 {
            let rem = *end_rem.get(&idx).unwrap_or(&(m.repeat_end - 1));
            if rem > 0 {
                end_rem.insert(idx, rem - 1);
                last_rep_end = Some(idx);
                pass_num += 1;
                idx = rep_start;
                in_repeat = true;
                continue;
            } else {
                end_rem.remove(&idx);
                pass_num = 1;
                in_repeat = false;
                last_rep_end = None;
                rep_start = idx + 1;
            }
        }
        idx += 1;
    }
    compute_slot_timings(&slots, &[], 0.0)
}

fn compute_slot_timings(
    slots: &[PlaybackSlot],
    sync_anchors: &[SyncAnchor],
    offset: f64,
) -> Vec<PlaybackSlot> {
    if slots.is_empty() {
        return Vec::new();
    }
    let mut raw_t = Vec::with_capacity(slots.len() + 1);
    raw_t.push(0.0);
    let mut acc = 0.0;
    for s in slots {
        acc += s.nominal_duration.max(0.01);
        raw_t.push(acc);
    }

    let mut anchor_map: HashMap<usize, f64> = HashMap::new();
    for a in sync_anchors {
        if !a.time.is_finite() {
            continue;
        }
        let matched = slots
            .iter()
            .find(|s| s.bar_number == a.bar && s.pass_num == a.pass)
            .or_else(|| slots.iter().find(|s| s.bar_number == a.bar))
            .map(|s| s.slot_idx);
        if let Some(si) = matched {
            anchor_map.insert(si, a.time);
        }
    }
    let mut anchors: Vec<(usize, f64)> = anchor_map.into_iter().collect();
    anchors.sort_by_key(|p| p.0);

    let n = slots.len();
    let mut base_t = vec![0.0; n + 1];
    if anchors.is_empty() {
        base_t = raw_t;
    } else {
        let (s0, t0) = anchors[0];
        for i in 0..=s0 {
            base_t[i] = t0 - (raw_t[s0] - raw_t[i]);
        }
        for k in 0..anchors.len() - 1 {
            let (sa, ta) = anchors[k];
            let (sb, tb) = anchors[k + 1];
            let raw_span = (raw_t[sb] - raw_t[sa]).max(1e-6);
            let scale = (tb - ta) / raw_span;
            for i in sa..=sb {
                base_t[i] = ta + (raw_t[i] - raw_t[sa]) * scale;
            }
        }
        let (sl, tl) = *anchors.last().unwrap();
        for i in sl..=n {
            base_t[i] = tl + (raw_t[i] - raw_t[sl]);
        }
    }

    slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let st = base_t[i] + offset;
            let et = (st + 0.01).max(base_t[i + 1] + offset);
            let mut c = s.clone();
            c.start_time = st;
            c.end_time = et;
            c
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatEvent {
    pub time_s: f64,
    pub accent: bool,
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

impl TabTimingMap {
    /// Count backward from bar one so a partial intro lands on the downbeat.
    fn metric_steps(&self) -> impl Iterator<Item = BeatGridStep> + '_ {
        let intro = self.slots.first().into_iter().flat_map(|first| {
            let count = self.beats_per_measure[first.measure_idx];
            let interval = (first.end_time - first.start_time) / count as f64;
            let beats = if first.start_time > 0.05 && interval >= 0.15 {
                ((first.start_time + 0.001) / interval).floor() as usize
            } else {
                0
            };
            (1..=beats).rev().map(move |k| BeatGridStep {
                index: 0,
                start_s: (first.start_time - k as f64 * interval).max(0.0),
                end_s: first.start_time - (k - 1) as f64 * interval,
                bar: None,
                pass: None,
                beat: count - (k - 1) % count,
                beats_in_bar: count,
            })
        });
        let bars = self.slots.iter().flat_map(|slot| {
            let count = self.beats_per_measure[slot.measure_idx];
            (0..count).map(move |b| {
                let (start_s, end_s) = slot.beat_span(b, count);
                BeatGridStep {
                    index: 0,
                    start_s,
                    end_s,
                    bar: Some(slot.bar_number),
                    pass: Some(slot.pass_num),
                    beat: b + 1,
                    beats_in_bar: count,
                }
            })
        });
        intro
            .chain(bars)
            .enumerate()
            .map(|(index, step)| BeatGridStep { index, ..step })
    }

    /// Play-mode clicks use the same metric boundaries as Loop snapping.
    pub fn beat_schedule(&self, fallback_bpm: f64, duration_s: f64) -> Vec<BeatEvent> {
        if self.slots.is_empty() {
            return fallback_schedule(fallback_bpm, duration_s);
        }
        let mut beats: Vec<_> = self
            .metric_steps()
            .map(|step| BeatEvent {
                time_s: step.start_s,
                accent: step.beat == 1,
            })
            .collect();
        beats.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
        beats
    }

    pub fn beat_grid(&self, duration_s: f64) -> BeatGrid {
        let steps: Vec<_> = self.metric_steps().collect();
        BeatGrid {
            duration_s: duration_s.max(steps.last().map_or(0.0, |step| step.end_s)),
            has_tabs: !self.slots.is_empty(),
            steps,
        }
    }
}

/// Without Tabs provide at least a minute of 4/4 while audio duration is loading.
pub fn fallback_schedule(bpm: f64, duration_s: f64) -> Vec<BeatEvent> {
    let interval = 60.0 / normalize_tempo(bpm);
    let total = duration_s.max(60.0);
    (0usize..)
        .map(|k| BeatEvent {
            time_s: k as f64 * interval,
            accent: k.is_multiple_of(4),
        })
        .take_while(|beat| beat.time_s <= total)
        .collect()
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
            t += 60.0 / DEFAULT_TEMPO;
        }
    }

    let med_dt = {
        let mut dts: Vec<f64> = times
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|d| *d > 0.05)
            .collect();
        if dts.is_empty() {
            60.0 / DEFAULT_TEMPO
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

#[cfg(any(test, feature = "test-support"))]
pub fn test_timing(offset: f64, meters: &[(i32, i32, i32)]) -> TabTimingMap {
    let mut score = build_empty_tab_score("Mixed", meters.len() as f64 * 2.0, 120.0, "Bass");
    for (m, &(bar, num, den)) in score.parts[0].measures.iter_mut().zip(meters) {
        m.bar_number = bar;
        m.time_num = num;
        m.time_den = den;
    }
    TabTimingMap::raw(&score).synced(&[], offset)
}

impl TabTimingMap {
    /// Pick the closest start in playback order, preferring the earlier bar on ties.
    pub fn nearest_bar_start(&self, time: f64) -> Option<&PlaybackSlot> {
        let distance = |slot: &PlaybackSlot| (slot.start_time - time).abs();
        self.slots
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// Time shift to another timing of the same score at the same playback position.
    /// Slot order follows repeats, even when anchor order by bar and pass does not.
    pub fn lag_to(&self, target: &Self, time: f64) -> f64 {
        let (index, fraction) = self.locate_time(time);
        let Some((from, to)) = self.slots.get(index).zip(target.slots.get(index)) else {
            return 0.0;
        };
        let start = to.start_time - from.start_time;
        let end = to.end_time - from.end_time;
        start + fraction * (end - start)
    }
}

pub fn round_cs(time: f64) -> f64 {
    (time * 100.0).round() / 100.0
}

impl PlaybackSlot {
    pub fn anchor_with_lag(&self, lag: f64) -> SyncAnchor {
        SyncAnchor {
            bar: self.bar_number,
            pass: self.pass_num,
            time: round_cs(self.start_time + lag),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_grid_includes_partial_intro_and_metric_beats_on_every_pass() {
        let mut score = build_empty_tab_score("Compound", 2.0, 120.0, "Bass");
        let first = &mut score.parts[0].measures[0];
        first.time_num = 6;
        first.time_den = 8;
        first.repeat_start = true;
        first.repeat_end = 2;
        let map = TabTimingMap::raw(&score).synced(
            &[
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 1.0,
                },
                SyncAnchor {
                    bar: 1,
                    pass: 2,
                    time: 4.0,
                },
            ],
            0.0,
        );
        let grid = map.beat_grid(5.0);
        assert_eq!(grid.duration_s, 5.5);
        assert_eq!(grid.steps.len(), 14);
        assert_eq!((grid.steps[0].bar, grid.steps[0].beat), (None, 5));
        assert_eq!((grid.steps[1].start_s, grid.steps[1].end_s), (0.5, 1.0));
        assert_eq!((grid.steps[7].start_s, grid.steps[7].end_s), (3.5, 4.0));
        assert_eq!((grid.steps[8].pass, grid.steps[8].beat), (Some(2), 1));
        assert_eq!(grid.steps[13].start_s, 5.25);
    }

    #[test]
    fn schedule_clicks_on_six_eighths_with_a_downbeat_after_the_intro() {
        let map = test_timing(0.5, &[(1, 6, 8)]);
        let beats = map.beat_schedule(80.0, 3.0);
        let clicks: Vec<_> = beats.iter().map(|b| (b.time_s, b.accent)).collect();
        assert_eq!(
            clicks,
            [
                (0.0, false),
                (0.25, false),
                (0.5, true),
                (0.75, false),
                (1.0, false),
                (1.25, false),
                (1.5, false),
                (1.75, false),
            ]
        );
    }

    #[test]
    fn calibration_picks_the_nearest_bar_start_and_keeps_its_pass() {
        let mut score = build_empty_tab_score("Repeat", 6.0, 120.0, "Bass");
        score.parts[0].measures[0].repeat_start = true;
        score.parts[0].measures[1].repeat_end = 2;
        let raw = TabTimingMap::raw(&score);
        let slot = raw.nearest_bar_start(3.1).unwrap();
        assert_eq!(
            slot.anchor_with_lag(0.236),
            SyncAnchor {
                bar: 1,
                pass: 2,
                time: 4.24
            }
        );
        assert_eq!(raw.nearest_bar_start(3.0).unwrap().bar_number, 2);
        assert!(TabTimingMap::default().nearest_bar_start(0.0).is_none());
    }

    #[test]
    fn sync_lag_tracks_playback_order_across_repeats_and_inverts_for_diagnostics() {
        let mut score = build_empty_tab_score("Repeat", 6.0, 120.0, "Bass");
        score.parts[0].measures[0].repeat_start = true;
        score.parts[0].measures[1].repeat_end = 2;
        let raw = TabTimingMap::raw(&score);
        let synced = raw.synced(
            &[
                SyncAnchor {
                    bar: 1,
                    pass: 2,
                    time: 7.0,
                },
                SyncAnchor {
                    bar: 2,
                    pass: 1,
                    time: 3.0,
                },
            ],
            0.5,
        );
        // Raw 2..4 s spans 3.5..7.5 s in the recording.
        assert_eq!(raw.lag_to(&synced, 1.0), 1.5);
        assert_eq!(raw.lag_to(&synced, 3.0), 2.5);
        assert_eq!(synced.lag_to(&raw, 5.5), -2.5);
        assert_eq!(raw.lag_to(&synced, 8.0), 3.5);
    }

    #[test]
    fn raw_timing_distinguishes_repeat_passes_and_tempo_changes() {
        let mut score = build_empty_tab_score("Repeat", 6.0, 120.0, "Bass");
        let measures = &mut score.parts[0].measures;
        measures[0].repeat_start = true;
        measures[1].repeat_end = 2;
        measures[1].tempo_bpm = 60.0;
        let map = TabTimingMap::raw(&score);

        for (bar, pass, beat, time) in [
            (1, 1, 2, 0.5),
            (2, 1, 3, 4.0),
            (1, 2, 1, 6.0),
            (2, 2, 4, 11.0),
            (3, 1, 1, 12.0),
        ] {
            assert_eq!(map.beat_time(bar, pass, beat), Some(time));
            assert_eq!(map.beat_at(time), Some((bar, pass, beat)));
        }
        assert_eq!(map.beat_time(3, 2, 1), None);
    }
    #[test]
    fn anchors_are_normalized_once_per_bar_and_pass() {
        let anchors = [
            SyncAnchor {
                bar: 2,
                pass: 1,
                time: 4.047,
            },
            SyncAnchor {
                bar: 1,
                pass: 1,
                time: 0.1,
            },
            SyncAnchor {
                bar: 1,
                pass: 0,
                time: 0.444,
            },
            SyncAnchor {
                bar: 2,
                pass: 2,
                time: f64::NAN,
            },
        ];
        let normalized = normalize_anchors(&anchors);
        assert_eq!(
            normalized,
            [
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 0.44
                },
                SyncAnchor {
                    bar: 2,
                    pass: 1,
                    time: 4.05
                },
            ]
        );
        assert_eq!(normalize_anchors(&normalized), normalized);
    }
    #[test]
    fn anchors_stretch_metric_beats_before_offset_without_changing_raw_times() {
        let mut score = build_empty_tab_score("Synced", 6.0, 120.0, "Bass");
        score.parts[0].measures[0].time_num = 6;
        score.parts[0].measures[0].time_den = 8;
        let raw = TabTimingMap::raw(&score);
        let synced = raw.synced(
            &[
                SyncAnchor {
                    bar: 1,
                    pass: 0,
                    time: 0.254,
                },
                SyncAnchor {
                    bar: 2,
                    pass: 1,
                    time: 3.25,
                },
            ],
            0.5,
        );
        assert_eq!(raw.beat_time(1, 1, 6), Some(1.25));
        assert_eq!(synced.beat_time(1, 1, 6), Some(3.25));
        assert_eq!(synced.beat_at(3.25), Some((1, 1, 6)));
        assert_eq!(synced.beat_at(3.75), Some((2, 1, 1)));
        assert_eq!(synced.beat_at(0.74), None);
        assert_eq!(synced.beat_at(7.75), None);
    }
    #[test]
    fn tempo_follows_synced_bar_duration_with_limits_and_fallback() {
        let mut score = build_empty_tab_score("Tempo", 8.0, 120.0, "Bass");
        score.parts[0].measures[1].tempo_bpm = 20.0;
        score.parts[0].measures[2].tempo_bpm = 400.0;
        score.parts[0].measures[3].tempo_bpm = f64::NAN;
        let map = TabTimingMap::raw(&score).synced(
            &[
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 1.0,
                },
                SyncAnchor {
                    bar: 2,
                    pass: 1,
                    time: 5.0,
                },
            ],
            0.0,
        );
        assert_eq!(map.tempo_at(0.0), 60.0);
        assert_eq!(map.tempo_at(4.0), 60.0);
        assert_eq!(map.tempo_at(5.0), 40.0);
        assert_eq!(map.tempo_at(11.0), 240.0);
        assert_eq!(map.tempo_at(12.0), 120.0);
        assert_eq!(TabTimingMap::default().tempo_at(0.0), 120.0);
        assert_eq!(normalize_tempo(-1.0), 120.0);
    }
    #[test]
    fn snap_retains_boundaries_and_extends_only_after_fifty_ms() {
        let score = build_empty_tab_score("Bars", 4.0, 120.0, "Bass");
        let map = TabTimingMap::raw(&score);
        assert_eq!(map.snap_bar_start(1.99), 0.0);
        assert_eq!(map.snap_bar_start(2.0), 2.0);
        assert_eq!(map.snap_bar_end(1.99), 2.0);
        assert_eq!(map.snap_bar_end(2.0), 2.0);
        assert_eq!(map.snap_bar_end(2.05), 2.05);
        assert_eq!(map.snap_bar_end(2.051), 4.0);
        assert_eq!(map.snap_bar_end(5.0), 5.0);
        assert_eq!(map.snap_bar_start(-1.0), -1.0);
    }
    #[test]
    fn note_spans_near_the_bar_end_never_invert_the_duration_bounds() {
        let score = build_empty_tab_score("Short note", 2.0, 120.0, "Bass");
        let map = TabTimingMap::raw(&score);
        let slot = &map.slots()[0];
        assert_eq!(slot.note_span(0.984375, 0.25), (1.96875, 2.0));
        assert_eq!(slot.note_span(0.999, 0.25), (1.998, 2.0));
        assert_eq!(slot.note_span(1.0, 0.25), (2.0, 2.002));
    }
    #[test]
    fn covering_range_includes_touching_bars_but_record_window_excludes_them() {
        let score = build_empty_tab_score("Bars", 8.0, 120.0, "Bass");
        let map = TabTimingMap::raw(&score);
        let bars: Vec<_> = map.slots_covering(2.0, 6.0).map(|s| s.bar_number).collect();
        assert_eq!(bars, [1, 2, 3, 4]);
        let slice = map.record_window(1.98, 6.02);
        let bars: Vec<_> = slice
            .slots()
            .iter()
            .map(|s| (s.slot_idx, s.bar_number))
            .collect();
        assert_eq!(bars, [(0, 2), (1, 3)]);
        assert_eq!(slice.beat_at(2.0), Some((2, 1, 1)));
    }
}
