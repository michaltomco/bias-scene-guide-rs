//! Pure-domain Tabs **Re-Tuning** solver, built-in tuning preset catalog,
//! formatting/validation helpers, and shared configuration types.
//!
//! Zero `gtk4`, `libc`, or subprocess dependencies (enforced by `scripts/check-guardrails`).

pub use crate::gp_parser::RetuneNoteStatus;
use crate::gp_parser::{TabNote, TabPart, midi_to_note_name};
use std::collections::HashMap;

pub const MIN_STRINGS: usize = 4;
pub const MAX_STRINGS: usize = 7;
pub const MIN_OPEN_MIDI: i32 = 21; // A0
pub const MAX_OPEN_MIDI: i32 = 72; // C5
pub const MAX_FRET: i32 = 24;

pub const DETECT_LOCK_CENTS: f64 = 7.0;
pub const DETECT_LOCK_FRAMES: u32 = 16; // ~256 ms at 16 ms/hop
const DETECT_OCTAVE_GUARD_EXTRA_FRAMES: u32 = 10; // ~416 ms total for +12 st above low bass strings
const DETECT_OCTAVE_GUARD_MAX_ROOT_MIDI: i32 = 36; // C2 and below
const DETECT_SLOT_UPDATE_MAX_SEMITONES: i32 = 2;
const DETECT_PARTIAL_MAX_SEMITONES: i32 = 3;

const HIGH_FRET_THRESHOLD: i32 = 17;
const REST_RESET_QUARTERS: f64 = 1.0;
const SAME_STRING_TECH_PENALTY: i64 = 10_000;
const MAX_CHORD_STATES: usize = 48;

/// Input specification for recalculating a fretted **Part** onto a target physical tuning.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RetuneRequest {
    /// Target open-string MIDI pitches stored **high-to-low** (index `0` = highest string).
    pub target_tuning_midi: Vec<i32>,
    /// Active session **Transpose** in semitones composed onto sounding pitches.
    pub transpose_semitones: i32,
    /// When `true`, fold out-of-range pitches by the minimum `±12` octave multiple.
    pub fold_octaves: bool,
}

/// Summary diagnostic counts produced by [`retune_part`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetuneReport {
    pub out_of_range_count: usize,
    pub octave_folded_count: usize,
    pub degraded_bend_count: usize,
}

impl RetuneReport {
    pub fn is_clean(&self) -> bool {
        self.out_of_range_count == 0
            && self.octave_folded_count == 0
            && self.degraded_bend_count == 0
    }
}

/// Persisted per-`(Song, Part)` **Re-Tuning** override stored in `SongCatalog`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PartRetuneCfg {
    /// Target open-string MIDI pitches stored **high-to-low**.
    pub tuning_midi: Vec<i32>,
    pub fold_octaves: bool,
}

/// User-saved reusable custom tuning stored in `UserPrefs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomTuning {
    pub name: String,
    /// Target open-string MIDI pitches stored **high-to-low**.
    pub tuning_midi: Vec<i32>,
}

/// Instrument tab groupings for the **Re-Tuning** preset picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstrumentTab {
    Bass4,
    Bass5,
    Guitar6,
    Guitar7,
}

impl InstrumentTab {
    pub const ALL: &'static [Self] = &[Self::Bass4, Self::Bass5, Self::Guitar6, Self::Guitar7];

    pub const fn string_count(self) -> usize {
        match self {
            Self::Bass4 => 4,
            Self::Bass5 => 5,
            Self::Guitar6 => 6,
            Self::Guitar7 => 7,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Bass4 => "4-Bass",
            Self::Bass5 => "5-Bass",
            Self::Guitar6 => "6-Guitar",
            Self::Guitar7 => "7-Guitar",
        }
    }

    pub const fn from_string_count(n: usize) -> Self {
        match n {
            4 => Self::Bass4,
            5 => Self::Bass5,
            7 => Self::Guitar7,
            _ => Self::Guitar6,
        }
    }
}

/// Built-in physical instrument tuning preset stored **high-to-low**.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TuningPreset {
    pub name: &'static str,
    pub instrument: InstrumentTab,
    pub tuning_midi: &'static [i32],
}

const BUILTIN_PRESETS: &[TuningPreset] = &[
    // 4-string Bass (high-to-low)
    TuningPreset {
        name: "E Standard",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[43, 38, 33, 28],
    },
    TuningPreset {
        name: "Eb Standard",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[42, 37, 32, 27],
    },
    TuningPreset {
        name: "D Standard",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[41, 36, 31, 26],
    },
    TuningPreset {
        name: "Drop D",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[43, 38, 33, 26],
    },
    TuningPreset {
        name: "Drop C#",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[42, 37, 32, 25],
    },
    TuningPreset {
        name: "Drop C",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[41, 36, 31, 24],
    },
    TuningPreset {
        name: "C Standard",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[39, 34, 29, 24],
    },
    TuningPreset {
        name: "BEAD",
        instrument: InstrumentTab::Bass4,
        tuning_midi: &[38, 33, 28, 23],
    },
    // 5-string Bass (high-to-low)
    TuningPreset {
        name: "B Standard",
        instrument: InstrumentTab::Bass5,
        tuning_midi: &[43, 38, 33, 28, 23],
    },
    TuningPreset {
        name: "Bb Standard",
        instrument: InstrumentTab::Bass5,
        tuning_midi: &[42, 37, 32, 27, 22],
    },
    TuningPreset {
        name: "Drop A",
        instrument: InstrumentTab::Bass5,
        tuning_midi: &[43, 38, 33, 28, 21],
    },
    // 6-string Guitar (high-to-low)
    TuningPreset {
        name: "E Standard",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[64, 59, 55, 50, 45, 40],
    },
    TuningPreset {
        name: "Eb Standard",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[63, 58, 54, 49, 44, 39],
    },
    TuningPreset {
        name: "D Standard",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[62, 57, 53, 48, 43, 38],
    },
    TuningPreset {
        name: "Drop D",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[64, 59, 55, 50, 45, 38],
    },
    TuningPreset {
        name: "Drop C#",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[63, 58, 54, 49, 44, 37],
    },
    TuningPreset {
        name: "Drop C",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[62, 57, 53, 48, 43, 36],
    },
    TuningPreset {
        name: "C Standard",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[60, 55, 51, 46, 41, 36],
    },
    TuningPreset {
        name: "Drop B",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[61, 56, 52, 47, 42, 35],
    },
    TuningPreset {
        name: "Open G",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[62, 59, 55, 50, 43, 38],
    },
    TuningPreset {
        name: "Open D",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[62, 57, 54, 50, 45, 38],
    },
    TuningPreset {
        name: "DADGAD",
        instrument: InstrumentTab::Guitar6,
        tuning_midi: &[62, 57, 55, 50, 45, 38],
    },
    // 7-string Guitar (high-to-low)
    TuningPreset {
        name: "B Standard",
        instrument: InstrumentTab::Guitar7,
        tuning_midi: &[64, 59, 55, 50, 45, 40, 35],
    },
    TuningPreset {
        name: "Drop A",
        instrument: InstrumentTab::Guitar7,
        tuning_midi: &[64, 59, 55, 50, 45, 40, 33],
    },
];

#[cfg(test)]
pub fn all_presets() -> &'static [TuningPreset] {
    BUILTIN_PRESETS
}

pub fn presets_for_instrument(inst: InstrumentTab) -> Vec<&'static TuningPreset> {
    BUILTIN_PRESETS
        .iter()
        .filter(|p| p.instrument == inst)
        .collect()
}

pub fn default_tuning_midi() -> Vec<i32> {
    default_bass_tuning_midi()
}

pub fn default_bass_tuning_midi() -> Vec<i32> {
    vec![43, 38, 33, 28]
}

pub fn default_guitar_tuning_midi() -> Vec<i32> {
    vec![64, 59, 55, 50, 45, 40]
}

/// Classify a tuning as `"bass"` (`<= 5` strings) or `"guitar"` (`>= 6` strings).
pub fn tuning_instrument_class(tuning_midi: &[i32]) -> &'static str {
    if tuning_midi.len() <= 5 {
        "bass"
    } else {
        "guitar"
    }
}

pub fn is_valid_tuning(tuning_midi: &[i32]) -> bool {
    (MIN_STRINGS..=MAX_STRINGS).contains(&tuning_midi.len())
        && tuning_midi
            .iter()
            .all(|&m| (MIN_OPEN_MIDI..=MAX_OPEN_MIDI).contains(&m))
}

pub fn clamp_open_midi(midi: i32) -> i32 {
    midi.clamp(MIN_OPEN_MIDI, MAX_OPEN_MIDI)
}

pub fn tuning_labels_high_to_low(tuning_midi: &[i32]) -> Vec<String> {
    tuning_midi
        .iter()
        .map(|&m| midi_to_note_name(m, false))
        .collect()
}

pub fn format_tuning_low_to_high(tuning_midi: &[i32]) -> String {
    tuning_midi
        .iter()
        .rev()
        .map(|&m| midi_to_note_name(m, false))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn format_note_with_octave(midi: i32) -> String {
    midi_to_note_name(midi, true)
}

pub fn match_builtin_preset(tuning_midi: &[i32]) -> Option<&'static TuningPreset> {
    BUILTIN_PRESETS
        .iter()
        .find(|p| p.tuning_midi == tuning_midi)
}

pub fn match_tuning_name<'a>(
    tuning_midi: &[i32],
    custom_tunings: &'a [CustomTuning],
) -> Option<&'a str> {
    if let Some(p) = match_builtin_preset(tuning_midi) {
        return Some(p.name);
    }
    custom_tunings
        .iter()
        .find(|c| c.tuning_midi.as_slice() == tuning_midi)
        .map(|c| c.name.as_str())
}

/// Passive, order-independent tuning detector driven by live chromatic tuner readings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TuningDetector {
    captured_low_to_high: Vec<i32>,
    pending_midi: Option<i32>,
    pending_frames: u32,
    last_locked_midi: Option<i32>,
    pending_committed: bool,
}

impl TuningDetector {
    pub fn captured_low_to_high(&self) -> &[i32] {
        &self.captured_low_to_high
    }

    pub fn clear(&mut self) {
        self.captured_low_to_high.clear();
        self.reset_pending();
    }

    pub fn reset_pending(&mut self) {
        self.pending_midi = None;
        self.pending_frames = 0;
        self.last_locked_midi = None;
        self.pending_committed = false;
    }

    /// Seeds captured open-string MIDI pitches (used by snapshot surfaces and tests).
    pub fn seed_captured_low_to_high(&mut self, mut notes: Vec<i32>) {
        self.reset_pending();
        notes.retain(|&m| (MIN_OPEN_MIDI..=MAX_OPEN_MIDI).contains(&m));
        notes.sort_unstable();
        notes.dedup();
        notes.truncate(MAX_STRINGS);
        self.captured_low_to_high = notes;
    }

    /// Feeds one live tuner reading frame (`16 ms` cadence).
    /// Returns `true` when `captured_low_to_high` changed.
    pub fn observe(&mut self, reading: Option<(i32, f64)>, active: bool) -> bool {
        let Some((midi, cents)) = reading else {
            self.pending_midi = None;
            self.pending_frames = 0;
            self.pending_committed = false;
            return false;
        };
        if !active
            || !(MIN_OPEN_MIDI..=MAX_OPEN_MIDI).contains(&midi)
            || cents.abs() > DETECT_LOCK_CENTS
        {
            self.pending_midi = None;
            self.pending_frames = 0;
            self.pending_committed = false;
            return false;
        }

        if self.pending_midi == Some(midi) {
            if self.pending_committed {
                return false;
            }
            self.pending_frames = self.pending_frames.saturating_add(1);
        } else {
            self.pending_midi = Some(midi);
            self.pending_frames = 1;
            self.pending_committed = false;
        }

        let is_bass_octave_harmonic = self
            .last_locked_midi
            .is_some_and(|p| p <= DETECT_OCTAVE_GUARD_MAX_ROOT_MIDI && midi == p + 12)
            || self
                .captured_low_to_high
                .iter()
                .any(|&p| p <= DETECT_OCTAVE_GUARD_MAX_ROOT_MIDI && midi == p + 12);
        let required_frames = if is_bass_octave_harmonic {
            DETECT_LOCK_FRAMES + DETECT_OCTAVE_GUARD_EXTRA_FRAMES
        } else {
            DETECT_LOCK_FRAMES
        };

        if self.pending_frames >= required_frames {
            self.pending_committed = true;
            self.last_locked_midi = Some(midi);
            return self.record_locked_midi(midi);
        }
        false
    }

    fn record_locked_midi(&mut self, midi: i32) -> bool {
        if self.captured_low_to_high.contains(&midi) {
            return false;
        }

        // Update closest existing slot within ±2 semitones if strict ascending order is preserved.
        let closest = self
            .captured_low_to_high
            .iter()
            .enumerate()
            .filter_map(|(idx, &existing)| {
                let dist = (existing - midi).abs();
                (dist <= DETECT_SLOT_UPDATE_MAX_SEMITONES).then_some((dist, idx))
            })
            .min_by_key(|&(dist, _)| dist)
            .map(|(_, idx)| idx);

        if let Some(idx) = closest {
            let prev_ok = idx == 0 || self.captured_low_to_high[idx - 1] < midi;
            let next_ok = idx + 1 == self.captured_low_to_high.len()
                || midi < self.captured_low_to_high[idx + 1];
            if prev_ok && next_ok {
                self.captured_low_to_high[idx] = midi;
                return true;
            }
        }

        if self.captured_low_to_high.len() >= MAX_STRINGS {
            return false;
        }
        let ins = self
            .captured_low_to_high
            .binary_search(&midi)
            .unwrap_or_else(|i| i);
        self.captured_low_to_high.insert(ins, midi);
        true
    }

    /// Infers a target tuning in **high-to-low** order from the captured notes.
    ///
    /// - `4..=7` captured strings form a full tuning directly (custom or preset).
    /// - `1..=3` captured strings map onto unique closest open strings of `active_tuning_high_to_low`
    ///   within `±3` semitones while preserving strict ascending pitch order.
    pub fn infer_tuning_high_to_low(&self, active_tuning_high_to_low: &[i32]) -> Option<Vec<i32>> {
        if self.captured_low_to_high.is_empty() {
            return None;
        }
        if (MIN_STRINGS..=MAX_STRINGS).contains(&self.captured_low_to_high.len()) {
            let high_to_low: Vec<i32> = self.captured_low_to_high.iter().rev().copied().collect();
            return is_valid_tuning(&high_to_low).then_some(high_to_low);
        }

        if !is_valid_tuning(active_tuning_high_to_low) {
            return None;
        }
        let active_low_to_high: Vec<i32> =
            active_tuning_high_to_low.iter().rev().copied().collect();
        let mut candidate = active_low_to_high.clone();
        let mut used = vec![false; active_low_to_high.len()];

        for &midi in &self.captured_low_to_high {
            let mut best_dist = DETECT_PARTIAL_MAX_SEMITONES + 1;
            let mut best_idx: Option<usize> = None;
            let mut tie = false;

            for (idx, &open) in active_low_to_high.iter().enumerate() {
                let dist = (open - midi).abs();
                if dist <= DETECT_PARTIAL_MAX_SEMITONES {
                    if dist < best_dist {
                        best_dist = dist;
                        best_idx = Some(idx);
                        tie = false;
                    } else if dist == best_dist {
                        tie = true;
                    }
                }
            }

            let idx = best_idx?;
            if tie || used[idx] {
                return None;
            }
            used[idx] = true;
            candidate[idx] = midi;
        }

        if !candidate.windows(2).all(|w| w[0] < w[1]) {
            return None;
        }
        let high_to_low: Vec<i32> = candidate.into_iter().rev().collect();
        is_valid_tuning(&high_to_low).then_some(high_to_low)
    }
}

#[derive(Clone, Copy, Debug)]
struct NotePlacement {
    note_idx: usize,
    orig_string: usize,
    string: usize,
    fret: i32,
    midi: i32,
    status: RetuneNoteStatus,
    static_cost: i64,
}

#[derive(Clone, Debug)]
struct BeatCandidateState {
    placements: Vec<NotePlacement>,
    overflow: Vec<usize>,
    cost: i64,
    hand_pos: Option<i32>,
}

#[derive(Clone, Copy, Debug)]
struct TiedState {
    string: usize,
    fret: Option<i32>,
    midi: Option<i32>,
    status: RetuneNoteStatus,
}

fn is_bass_tuning(tuning_midi: &[i32]) -> bool {
    tuning_midi.iter().copied().min().unwrap_or(40) <= 31
}

fn note_orig_midi(note: &TabNote, orig_tuning: &[i32]) -> Option<i32> {
    note.midi.or_else(|| {
        note.fret
            .and_then(|f| orig_tuning.get(note.string).map(|&open| open + f))
    })
}

fn fold_midi_into_range(target_midi: i32, target_tuning: &[i32]) -> Option<(i32, i32)> {
    let has_playable = |m: i32| {
        target_tuning
            .iter()
            .any(|&open| (0..=MAX_FRET).contains(&(m - open)))
    };
    if has_playable(target_midi) {
        return Some((target_midi, 0));
    }
    for step in 1..=8 {
        let up = target_midi + 12 * step;
        if has_playable(up) {
            return Some((up, step));
        }
        let down = target_midi - 12 * step;
        if has_playable(down) {
            return Some((down, -step));
        }
    }
    None
}

fn candidates_for_note(
    note_idx: usize,
    note: &TabNote,
    solved_midi: i32,
    base_status: RetuneNoteStatus,
    target_tuning: &[i32],
) -> Vec<NotePlacement> {
    let mut fretted = Vec::new();
    let mut open_cands = Vec::new();
    let orig_string = note.string;
    let orig_fret = note.fret;

    for (s, &open) in target_tuning.iter().enumerate() {
        let f = solved_midi - open;
        if !(0..=MAX_FRET).contains(&f) {
            continue;
        }
        let s_diff = (s as i32 - orig_string as i32).abs() as i64;
        let mut cost = s_diff * 45;
        if let Some(of) = orig_fret {
            cost += (f - of).abs() as i64 * 6;
        }
        if f > HIGH_FRET_THRESHOLD && orig_fret.is_none_or(|of| of <= HIGH_FRET_THRESHOLD) {
            cost += (f - HIGH_FRET_THRESHOLD) as i64 * 18;
        }
        if f == 0 && !note.bend {
            if orig_fret == Some(0) {
                cost -= 12;
            } else {
                cost += 6;
            }
        }
        let placement = NotePlacement {
            note_idx,
            orig_string,
            string: s,
            fret: f,
            midi: solved_midi,
            status: base_status,
            static_cost: cost,
        };
        if f == 0 {
            open_cands.push(placement);
        } else {
            fretted.push(placement);
        }
    }

    if note.bend && !fretted.is_empty() {
        return fretted;
    }
    if note.bend && fretted.is_empty() && !open_cands.is_empty() {
        for c in &mut open_cands {
            if c.status == RetuneNoteStatus::Normal {
                c.status = RetuneNoteStatus::DegradedBend;
            }
        }
        return open_cands;
    }
    fretted.extend(open_cands);
    fretted
}

fn chord_span_penalty(placements: &[NotePlacement], is_bass: bool) -> i64 {
    let mut min_f: Option<i32> = None;
    let mut max_f: Option<i32> = None;
    for p in placements {
        if p.fret > 0 {
            min_f = Some(min_f.map_or(p.fret, |m| m.min(p.fret)));
            max_f = Some(max_f.map_or(p.fret, |m| m.max(p.fret)));
        }
    }
    let (Some(lo), Some(hi)) = (min_f, max_f) else {
        return 0;
    };
    let comfort = if is_bass && lo >= 5 { 5 } else { 4 };
    let span = hi - lo;
    if span > comfort {
        (span - comfort) as i64 * 120
    } else {
        0
    }
}

fn beat_hand_pos(placements: &[NotePlacement]) -> Option<i32> {
    let mut sum = 0i32;
    let mut count = 0i32;
    for p in placements {
        if p.fret > 0 {
            sum += p.fret;
            count += 1;
        }
    }
    if count > 0 {
        Some((sum + count / 2) / count)
    } else {
        None
    }
}

fn build_chord_states(
    per_note_cands: &[Vec<NotePlacement>],
    locked_strings: &mut u32,
    is_bass: bool,
) -> Vec<BeatCandidateState> {
    if per_note_cands.is_empty() {
        return vec![BeatCandidateState {
            placements: Vec::new(),
            overflow: Vec::new(),
            cost: 0,
            hand_pos: None,
        }];
    }

    // Track best assignments allowing maximum playable notes placed on distinct strings.
    let mut best_count = 0usize;
    let mut states: Vec<BeatCandidateState> = Vec::new();
    let mut current: Vec<NotePlacement> = Vec::with_capacity(per_note_cands.len());
    let mut cur_overflow: Vec<usize> = Vec::new();

    #[allow(clippy::too_many_arguments)] // recursive backtracking helper with explicit search buffers
    fn dfs(
        idx: usize,
        per_note_cands: &[Vec<NotePlacement>],
        used_mask: u32,
        cur_cost: i64,
        current: &mut Vec<NotePlacement>,
        cur_overflow: &mut Vec<usize>,
        best_count: &mut usize,
        states: &mut Vec<BeatCandidateState>,
        is_bass: bool,
    ) {
        let remaining = per_note_cands.len() - idx;
        if current.len() + remaining < *best_count {
            return;
        }
        if idx == per_note_cands.len() {
            let placed = current.len();
            if placed < *best_count {
                return;
            }
            if placed > *best_count {
                *best_count = placed;
                states.clear();
            }
            let total = cur_cost + chord_span_penalty(current, is_bass);
            states.push(BeatCandidateState {
                placements: current.clone(),
                overflow: cur_overflow.clone(),
                cost: total,
                hand_pos: beat_hand_pos(current),
            });
            return;
        }

        let mut tried_any = false;
        for cand in &per_note_cands[idx] {
            let bit = 1u32 << cand.string;
            if (used_mask & bit) != 0 {
                continue;
            }
            tried_any = true;
            current.push(*cand);
            dfs(
                idx + 1,
                per_note_cands,
                used_mask | bit,
                cur_cost + cand.static_cost,
                current,
                cur_overflow,
                best_count,
                states,
                is_bass,
            );
            current.pop();
        }
        if !tried_any || current.len() + remaining > *best_count {
            cur_overflow.push(per_note_cands[idx][0].note_idx);
            dfs(
                idx + 1,
                per_note_cands,
                used_mask,
                cur_cost,
                current,
                cur_overflow,
                best_count,
                states,
                is_bass,
            );
            cur_overflow.pop();
        }
    }

    let base_mask = *locked_strings;
    dfs(
        0,
        per_note_cands,
        base_mask,
        0,
        &mut current,
        &mut cur_overflow,
        &mut best_count,
        &mut states,
        is_bass,
    );

    if states.is_empty() {
        // Fallback if all strings were locked by tied notes.
        let mut fallback_overflow = Vec::new();
        for cands in per_note_cands {
            if let Some(first) = cands.first() {
                fallback_overflow.push(first.note_idx);
            }
        }
        return vec![BeatCandidateState {
            placements: Vec::new(),
            overflow: fallback_overflow,
            cost: 0,
            hand_pos: None,
        }];
    }

    states.sort_by_key(|s| s.cost);
    if states.len() > MAX_CHORD_STATES {
        states.truncate(MAX_CHORD_STATES);
    }
    *locked_strings = base_mask;
    states
}

#[derive(Clone, Debug)]
struct BeatWork {
    measure_idx: usize,
    beat_idx: usize,
    orig_notes: Vec<TabNote>,
    states: Vec<BeatCandidateState>,
    tech_same_string_from_prev: Vec<usize>, // orig_string values that must match prev beat
}

fn solve_phrase(phrase: &[BeatWork]) -> Vec<&BeatCandidateState> {
    if phrase.is_empty() {
        return Vec::new();
    }
    let n = phrase.len();
    let mut dp: Vec<Vec<(i64, i32, usize)>> = Vec::with_capacity(n); // (total_cost, max_jump, backptr)
    dp.push(phrase[0].states.iter().map(|s| (s.cost, 0, 0)).collect());

    for t in 1..n {
        let prev = &phrase[t - 1];
        let curr = &phrase[t];
        let mut row = Vec::with_capacity(curr.states.len());
        for c_state in &curr.states {
            let mut best = (i64::MAX, i32::MAX, 0usize);
            for (p_idx, p_state) in prev.states.iter().enumerate() {
                let (prev_cost, prev_max_jump, _) = dp[t - 1][p_idx];
                if prev_cost == i64::MAX {
                    continue;
                }
                let mut trans = 0i64;
                // Same-string constraints for hopo (GP7/GPX + GP3-5) and slide.
                for &orig_s in &curr.tech_same_string_from_prev {
                    let prev_s = p_state
                        .placements
                        .iter()
                        .find(|p| p.orig_string == orig_s)
                        .map(|p| p.string);
                    let curr_s = c_state
                        .placements
                        .iter()
                        .find(|p| p.orig_string == orig_s)
                        .map(|p| p.string);
                    if let (Some(ps), Some(cs)) = (prev_s, curr_s)
                        && ps != cs
                    {
                        trans += SAME_STRING_TECH_PENALTY;
                    }
                }
                // Hand-position jump cost + minimax term.
                let mut step_jump = 0i32;
                if let (Some(pp), Some(cp)) = (p_state.hand_pos, c_state.hand_pos) {
                    step_jump = (cp - pp).abs();
                    trans += if step_jump <= 3 {
                        step_jump as i64 * 4
                    } else {
                        step_jump as i64 * 18
                    };
                }
                let next_max_jump = prev_max_jump.max(step_jump);
                let total = prev_cost
                    + trans
                    + c_state.cost
                    + (next_max_jump as i64 - prev_max_jump as i64) * 10;
                if (total, next_max_jump) < (best.0, best.1) {
                    best = (total, next_max_jump, p_idx);
                }
            }
            row.push(best);
        }
        dp.push(row);
    }

    let mut chosen = vec![0usize; n];
    let last_idx = dp[n - 1]
        .iter()
        .enumerate()
        .min_by_key(|(_, (cost, mj, _))| (*cost, *mj))
        .map(|(i, _)| i)
        .unwrap_or(0);
    chosen[n - 1] = last_idx;
    for t in (1..n).rev() {
        chosen[t - 1] = dp[t][chosen[t]].2;
    }
    (0..n).map(|t| &phrase[t].states[chosen[t]]).collect()
}

/// Recalculates playable `(string, fret)` positions for a fretted, non-percussion **Part**
/// onto `req.target_tuning_midi` while preserving current sounding pitches.
pub fn retune_part(part: &TabPart, req: &RetuneRequest) -> (TabPart, RetuneReport) {
    if !part.is_fretted || part.is_percussion || !is_valid_tuning(&req.target_tuning_midi) {
        return (part.clone(), RetuneReport::default());
    }

    let target = &req.target_tuning_midi;
    let n_strings = target.len();
    let is_bass = is_bass_tuning(target);
    let mut out = part.clone();
    out.string_count = n_strings;
    out.tuning_midi = target.clone();
    out.tuning_labels = tuning_labels_high_to_low(target);

    let mut rest_accum = 0.0f64;
    let mut phrase: Vec<BeatWork> = Vec::new();
    let mut prev_beat_orig_notes: Option<Vec<TabNote>> = None;

    let flush_phrase = |out: &mut TabPart, phrase: &mut Vec<BeatWork>| {
        if phrase.is_empty() {
            return;
        }
        let solved = solve_phrase(phrase);
        let mut prev_final_by_orig_string: HashMap<usize, TiedState> = HashMap::new();
        // Apply solved placements and the exact winning state's overflow notes.
        for (bw, winning) in phrase.iter().zip(solved.iter()) {
            let notes = &mut out.measures[bw.measure_idx].beats[bw.beat_idx].notes;
            for p in &winning.placements {
                let n = &mut notes[p.note_idx];
                n.string = p.string;
                n.fret = Some(p.fret);
                n.midi = Some(p.midi);
                n.retune_status = p.status;
            }
            for &ov_idx in &winning.overflow {
                let orig_n = &bw.orig_notes[ov_idx];
                let aligned_s = orig_n.string.min(n_strings - 1);
                let target_midi =
                    note_orig_midi(orig_n, &part.tuning_midi).map(|m| m + req.transpose_semitones);
                let dst = &mut notes[ov_idx];
                dst.string = aligned_s;
                dst.fret = orig_n.fret.or(Some(0));
                dst.midi = target_midi;
                dst.retune_status = RetuneNoteStatus::OutOfRange;
            }
            // Lock tied continuations to the exact finalized (string, fret, midi, status)
            // of the preceding beat's note on the same original string (including overflow).
            let mut next_final_by_orig_string: HashMap<usize, TiedState> = HashMap::new();
            for (n_idx, orig_n) in bw.orig_notes.iter().enumerate() {
                if orig_n.dead {
                    continue;
                }
                if orig_n.tied
                    && let Some(&ts) = prev_final_by_orig_string.get(&orig_n.string)
                {
                    let dst = &mut notes[n_idx];
                    dst.string = ts.string;
                    dst.fret = ts.fret;
                    dst.midi = ts.midi;
                    dst.retune_status = ts.status;
                    next_final_by_orig_string.insert(orig_n.string, ts);
                } else {
                    let dst = &notes[n_idx];
                    next_final_by_orig_string.insert(
                        orig_n.string,
                        TiedState {
                            string: dst.string,
                            fret: dst.fret,
                            midi: dst.midi,
                            status: dst.retune_status,
                        },
                    );
                }
            }
            prev_final_by_orig_string = next_final_by_orig_string;
        }
        // Recompute hopo "h"/"p" directions from solved fret order across consecutive beats.
        for t in 1..phrase.len() {
            let prev_bw = &phrase[t - 1];
            let curr_bw = &phrase[t];
            for (pn_idx, orig_pn) in prev_bw.orig_notes.iter().enumerate() {
                if orig_pn.dead {
                    continue;
                }
                let Some((cn_idx, orig_cn)) = curr_bw
                    .orig_notes
                    .iter()
                    .enumerate()
                    .find(|(_, cn)| !cn.dead && cn.string == orig_pn.string)
                else {
                    continue;
                };
                let (ps, pf) = {
                    let n =
                        &out.measures[prev_bw.measure_idx].beats[prev_bw.beat_idx].notes[pn_idx];
                    (n.string, n.fret)
                };
                let (cs, cf) = {
                    let n =
                        &out.measures[curr_bw.measure_idx].beats[curr_bw.beat_idx].notes[cn_idx];
                    (n.string, n.fret)
                };
                if ps != cs {
                    continue;
                }
                let (Some(pf), Some(cf)) = (pf, cf) else {
                    continue;
                };
                let dir = if cf > pf {
                    Some("h")
                } else if cf < pf {
                    Some("p")
                } else {
                    None
                };
                if let Some(d) = dir {
                    if !orig_cn.hopo.is_empty() {
                        out.measures[curr_bw.measure_idx].beats[curr_bw.beat_idx].notes[cn_idx]
                            .hopo = d.to_string();
                    }
                    if !orig_pn.hopo.is_empty() {
                        out.measures[prev_bw.measure_idx].beats[prev_bw.beat_idx].notes[pn_idx]
                            .hopo = d.to_string();
                    }
                }
            }
        }
        phrase.clear();
    };

    for m_idx in 0..part.measures.len() {
        let measure = &part.measures[m_idx];
        if measure.beats.is_empty() {
            flush_phrase(&mut out, &mut phrase);
            rest_accum = 0.0;
            prev_beat_orig_notes = None;
            continue;
        }
        for b_idx in 0..measure.beats.len() {
            let beat = &measure.beats[b_idx];
            if beat.rest || beat.notes.is_empty() {
                rest_accum += beat.dur_quarters.max(0.0);
                if rest_accum >= REST_RESET_QUARTERS {
                    flush_phrase(&mut out, &mut phrase);
                    prev_beat_orig_notes = None;
                }
                continue;
            }
            rest_accum = 0.0;

            let mut locked_strings = 0u32;
            let mut per_note_cands: Vec<Vec<NotePlacement>> = Vec::new();

            for (n_idx, note) in beat.notes.iter().enumerate() {
                let aligned_s = note.string.min(n_strings - 1);
                if note.dead {
                    let dst = &mut out.measures[m_idx].beats[b_idx].notes[n_idx];
                    dst.string = aligned_s;
                    dst.retune_status = RetuneNoteStatus::Normal;
                    continue;
                }
                if note.tied
                    && prev_beat_orig_notes
                        .as_ref()
                        .is_some_and(|pns| pns.iter().any(|p| !p.dead && p.string == note.string))
                {
                    // Tied continuation is locked to beat t-1's final solved state inside flush_phrase.
                    continue;
                }

                let Some(orig_midi) = note_orig_midi(note, &part.tuning_midi) else {
                    let dst = &mut out.measures[m_idx].beats[b_idx].notes[n_idx];
                    dst.string = aligned_s;
                    dst.fret = note.fret.or(Some(0));
                    dst.retune_status = RetuneNoteStatus::OutOfRange;
                    continue;
                };
                let target_midi = orig_midi + req.transpose_semitones;
                let (solved_midi, status) = if target
                    .iter()
                    .any(|&open| (0..=MAX_FRET).contains(&(target_midi - open)))
                {
                    (target_midi, RetuneNoteStatus::Normal)
                } else if req.fold_octaves
                    && let Some((folded_midi, oct)) = fold_midi_into_range(target_midi, target)
                {
                    (folded_midi, RetuneNoteStatus::OctaveFolded(oct))
                } else {
                    let dst = &mut out.measures[m_idx].beats[b_idx].notes[n_idx];
                    dst.string = aligned_s;
                    dst.fret = note.fret.or(Some(0));
                    dst.midi = Some(target_midi);
                    dst.retune_status = RetuneNoteStatus::OutOfRange;
                    continue;
                };

                let cands = candidates_for_note(n_idx, note, solved_midi, status, target);
                if cands.is_empty() {
                    let dst = &mut out.measures[m_idx].beats[b_idx].notes[n_idx];
                    dst.string = aligned_s;
                    dst.fret = note.fret.or(Some(0));
                    dst.midi = Some(target_midi);
                    dst.retune_status = RetuneNoteStatus::OutOfRange;
                } else {
                    per_note_cands.push(cands);
                }
            }

            let has_only_dead = beat.notes.iter().all(|n| n.dead);
            if has_only_dead {
                // Dead-only beats do not perturb DP hand position or break phrases.
                continue;
            }

            let states = build_chord_states(&per_note_cands, &mut locked_strings, is_bass);

            // Record same-string technique links from previous beat.
            let mut tech_links = Vec::new();
            if let Some(ref prev_notes) = prev_beat_orig_notes {
                for cn in &beat.notes {
                    if cn.dead {
                        continue;
                    }
                    if let Some(pn) = prev_notes.iter().find(|p| !p.dead && p.string == cn.string)
                        && (!cn.hopo.is_empty() || !pn.hopo.is_empty() || pn.slide || cn.slide)
                    {
                        tech_links.push(cn.string);
                    }
                }
            }

            phrase.push(BeatWork {
                measure_idx: m_idx,
                beat_idx: b_idx,
                orig_notes: beat.notes.clone(),
                states,
                tech_same_string_from_prev: tech_links,
            });
            prev_beat_orig_notes = Some(beat.notes.clone());
        }
    }
    flush_phrase(&mut out, &mut phrase);

    // Tally final diagnostic report directly from solved output notes.
    let mut report = RetuneReport::default();
    for m in &out.measures {
        for b in &m.beats {
            for n in &b.notes {
                match n.retune_status {
                    RetuneNoteStatus::Normal => {}
                    RetuneNoteStatus::OutOfRange => report.out_of_range_count += 1,
                    RetuneNoteStatus::OctaveFolded(_) => report.octave_folded_count += 1,
                    RetuneNoteStatus::DegradedBend => report.degraded_bend_count += 1,
                }
            }
        }
    }
    (out, report)
}

#[cfg(test)]
#[path = "retune_tests.rs"]
mod tests;
