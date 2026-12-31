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

pub fn all_presets() -> &'static [TuningPreset] {
    BUILTIN_PRESETS
}

pub fn presets_for_instrument(inst: InstrumentTab) -> Vec<&'static TuningPreset> {
    BUILTIN_PRESETS
        .iter()
        .filter(|p| p.instrument == inst)
        .collect()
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
) -> (Vec<BeatCandidateState>, Vec<usize>) {
    // Returns (states, overflow_note_indices)
    if per_note_cands.is_empty() {
        return (
            vec![BeatCandidateState {
                placements: Vec::new(),
                cost: 0,
                hand_pos: None,
            }],
            Vec::new(),
        );
    }

    // Track best assignments allowing maximum playable notes placed on distinct strings.
    let mut best_count = 0usize;
    let mut states: Vec<BeatCandidateState> = Vec::new();
    let mut current: Vec<NotePlacement> = Vec::with_capacity(per_note_cands.len());
    let mut overflow_best: Vec<usize> = Vec::new();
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
        overflow_best: &mut Vec<usize>,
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
                overflow_best.clone_from(cur_overflow);
            }
            let total = cur_cost + chord_span_penalty(current, is_bass);
            states.push(BeatCandidateState {
                placements: current.clone(),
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
                overflow_best,
                is_bass,
            );
            current.pop();
        }
        if !tried_any || current.len() + remaining - 1 >= *best_count {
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
                overflow_best,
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
        &mut overflow_best,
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
        return (
            vec![BeatCandidateState {
                placements: Vec::new(),
                cost: 0,
                hand_pos: None,
            }],
            fallback_overflow,
        );
    }

    states.sort_by_key(|s| s.cost);
    if states.len() > MAX_CHORD_STATES {
        states.truncate(MAX_CHORD_STATES);
    }
    *locked_strings = base_mask;
    (states, overflow_best)
}

#[derive(Clone, Debug)]
struct BeatWork {
    measure_idx: usize,
    beat_idx: usize,
    orig_notes: Vec<TabNote>,
    states: Vec<BeatCandidateState>,
    tech_same_string_from_prev: Vec<usize>, // orig_string values that must match prev beat
}

fn solve_phrase(phrase: &[BeatWork]) -> Vec<Vec<NotePlacement>> {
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
    (0..n)
        .map(|t| phrase[t].states[chosen[t]].placements.clone())
        .collect()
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
    let mut prev_tied: HashMap<usize, TiedState> = HashMap::new();
    let mut prev_beat_orig_notes: Option<Vec<TabNote>> = None;

    let flush_phrase = |out: &mut TabPart, phrase: &mut Vec<BeatWork>| {
        if phrase.is_empty() {
            return;
        }
        let solved = solve_phrase(phrase);
        // Apply solved placements.
        for (bw, placements) in phrase.iter().zip(solved.iter()) {
            let notes = &mut out.measures[bw.measure_idx].beats[bw.beat_idx].notes;
            for p in placements {
                let n = &mut notes[p.note_idx];
                n.string = p.string;
                n.fret = Some(p.fret);
                n.midi = Some(p.midi);
                n.retune_status = p.status;
            }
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
            let mut next_tied: HashMap<usize, TiedState> = HashMap::new();
            let mut tied_indices: Vec<(usize, usize)> = Vec::new(); // (note_idx, orig_string)

            for (n_idx, note) in beat.notes.iter().enumerate() {
                let aligned_s = note.string.min(n_strings - 1);
                if note.dead {
                    let dst = &mut out.measures[m_idx].beats[b_idx].notes[n_idx];
                    dst.string = aligned_s;
                    dst.retune_status = RetuneNoteStatus::Normal;
                    continue;
                }
                if note.tied
                    && let Some(&ts) = prev_tied.get(&note.string)
                {
                    let dst = &mut out.measures[m_idx].beats[b_idx].notes[n_idx];
                    dst.string = ts.string;
                    dst.fret = ts.fret;
                    dst.midi = ts.midi;
                    dst.retune_status = ts.status;
                    if ts.string < 32 {
                        locked_strings |= 1u32 << ts.string;
                    }
                    next_tied.insert(note.string, ts);
                    tied_indices.push((n_idx, note.string));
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
                    next_tied.insert(
                        note.string,
                        TiedState {
                            string: aligned_s,
                            fret: dst.fret,
                            midi: dst.midi,
                            status: RetuneNoteStatus::OutOfRange,
                        },
                    );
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

            let (states, overflow_indices) =
                build_chord_states(&per_note_cands, &mut locked_strings, is_bass);
            for ov_idx in overflow_indices {
                let orig_n = &beat.notes[ov_idx];
                let aligned_s = orig_n.string.min(n_strings - 1);
                let target_midi =
                    note_orig_midi(orig_n, &part.tuning_midi).map(|m| m + req.transpose_semitones);
                let dst = &mut out.measures[m_idx].beats[b_idx].notes[ov_idx];
                dst.string = aligned_s;
                dst.fret = orig_n.fret.or(Some(0));
                dst.midi = target_midi;
                dst.retune_status = RetuneNoteStatus::OutOfRange;
            }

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

            // Refresh tied state map after beat; tied notes from a solved note in the
            // immediately preceding beat need the solved coordinates, so flush eagerly
            // only if the next note might tie — for simplicity keep a lightweight flush
            // when tied notes appear by resolving the current phrase prefix.
            if beat.notes.iter().any(|n| n.tied) {
                let _ = tied_indices;
            }
            if !beat.notes.iter().all(|n| n.dead || n.tied) {
                // Solve current phrase snapshot to populate exact tied states for the next beat.
                let snapshot = solve_phrase(&phrase);
                if let Some(last_p) = snapshot.last() {
                    for p in last_p {
                        next_tied.insert(
                            p.orig_string,
                            TiedState {
                                string: p.string,
                                fret: Some(p.fret),
                                midi: Some(p.midi),
                                status: p.status,
                            },
                        );
                    }
                }
            }
            prev_tied = next_tied;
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
mod tests {
    use super::*;
    use crate::gp_parser::{TabBeat, TabMeasure};

    fn mk_note(string: usize, fret: i32, midi: i32) -> TabNote {
        TabNote {
            string,
            fret: Some(fret),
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
            retune_status: RetuneNoteStatus::Normal,
        }
    }

    fn mk_beat(start_frac: f64, dur_quarters: f64, notes: Vec<TabNote>) -> TabBeat {
        TabBeat {
            start_frac,
            dur_quarters,
            rest: notes.is_empty(),
            notes,
            palm_mute: false,
            text: String::new(),
        }
    }

    fn mk_part(tuning_midi: Vec<i32>, measures: Vec<TabMeasure>) -> TabPart {
        let labels = tuning_labels_high_to_low(&tuning_midi);
        TabPart {
            index: 0,
            name: "Test Part".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: tuning_midi.len(),
            tuning_midi,
            tuning_labels: labels,
            measures,
        }
    }

    fn mk_measure(index: usize, beats: Vec<TabBeat>) -> TabMeasure {
        TabMeasure {
            index,
            bar_number: index as i32 + 1,
            time_num: 4,
            time_den: 4,
            tempo_bpm: 120.0,
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats,
        }
    }

    #[test]
    fn e_standard_bass_to_drop_d_preserves_locality_and_pitch() {
        let e_std = vec![43, 38, 33, 28];
        let drop_d = vec![43, 38, 33, 26];
        let part = mk_part(
            e_std,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 1.0, vec![mk_note(3, 0, 28)]), // E1 -> D string fret 2
                    mk_beat(0.25, 1.0, vec![mk_note(3, 3, 31)]), // G1 -> D string fret 5
                    mk_beat(0.5, 1.0, vec![mk_note(2, 2, 35)]), // B1 -> A string fret 2
                ],
            )],
        );
        let req = RetuneRequest {
            target_tuning_midi: drop_d.clone(),
            transpose_semitones: 0,
            fold_octaves: false,
        };
        let (out, report) = retune_part(&part, &req);
        assert!(report.is_clean());
        assert_eq!(out.tuning_midi, drop_d);
        assert_eq!(out.tuning_labels, vec!["G", "D", "A", "D"]);

        let n0 = &out.measures[0].beats[0].notes[0];
        let n1 = &out.measures[0].beats[1].notes[0];
        let n2 = &out.measures[0].beats[2].notes[0];
        assert_eq!((n0.string, n0.fret), (3, Some(2)));
        assert_eq!((n1.string, n1.fret), (3, Some(5)));
        assert_eq!((n2.string, n2.fret), (2, Some(2)));
        assert_eq!(drop_d[n0.string] + n0.fret.unwrap(), 28);
        assert_eq!(drop_d[n1.string] + n1.fret.unwrap(), 31);
        assert_eq!(drop_d[n2.string] + n2.fret.unwrap(), 35);
    }

    #[test]
    fn drop_d_to_e_standard_flags_out_of_range_and_folds_octaves() {
        let drop_d = vec![43, 38, 33, 26];
        let e_std = vec![43, 38, 33, 28];
        let part = mk_part(
            drop_d,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 1.0, vec![mk_note(3, 0, 26)]), // D1 out of range on E-Std
                    mk_beat(0.25, 1.0, vec![mk_note(3, 2, 28)]), // E1 playable
                ],
            )],
        );

        let (out_oor, rep_oor) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: e_std.clone(),
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert_eq!(rep_oor.out_of_range_count, 1);
        assert_eq!(rep_oor.octave_folded_count, 0);
        let n0 = &out_oor.measures[0].beats[0].notes[0];
        assert_eq!(n0.retune_status, RetuneNoteStatus::OutOfRange);
        assert!(n0.fret.is_some()); // never dropped or hidden

        let (out_fold, rep_fold) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: e_std.clone(),
                transpose_semitones: 0,
                fold_octaves: true,
            },
        );
        assert_eq!(rep_fold.out_of_range_count, 0);
        assert_eq!(rep_fold.octave_folded_count, 1);
        let f0 = &out_fold.measures[0].beats[0].notes[0];
        assert_eq!(f0.retune_status, RetuneNoteStatus::OctaveFolded(1));
        assert_eq!(e_std[f0.string] + f0.fret.unwrap(), 38); // D1 + 12 = D2
    }

    #[test]
    fn high_pitch_folds_down_by_octave() {
        let gtr = vec![64, 59, 55, 50, 45, 40];
        let bass = vec![43, 38, 33, 28];
        let part = mk_part(
            gtr,
            vec![mk_measure(
                0,
                vec![mk_beat(0.0, 1.0, vec![mk_note(0, 12, 76)])],
            )], // E5 > 43+24=67
        );
        let (out, rep) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: bass.clone(),
                transpose_semitones: 0,
                fold_octaves: true,
            },
        );
        assert_eq!(rep.octave_folded_count, 1);
        let n = &out.measures[0].beats[0].notes[0];
        assert_eq!(n.retune_status, RetuneNoteStatus::OctaveFolded(-1));
        assert_eq!(bass[n.string] + n.fret.unwrap(), 64);
    }

    #[test]
    fn five_to_four_string_and_seven_to_six_string_align_from_high_string() {
        let bass5 = vec![43, 38, 33, 28, 23];
        let bass4 = vec![43, 38, 33, 28];
        let p5 = mk_part(
            bass5,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 1.0, vec![mk_note(0, 2, 45)]),
                    mk_beat(0.25, 1.0, vec![mk_note(4, 0, 23)]), // low B0 out of range
                ],
            )],
        );
        let (o4, r4) = retune_part(
            &p5,
            &RetuneRequest {
                target_tuning_midi: bass4,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert_eq!(o4.string_count, 4);
        assert_eq!(
            (
                o4.measures[0].beats[0].notes[0].string,
                o4.measures[0].beats[0].notes[0].fret
            ),
            (0, Some(2))
        );
        assert_eq!(
            o4.measures[0].beats[1].notes[0].retune_status,
            RetuneNoteStatus::OutOfRange
        );
        assert_eq!(r4.out_of_range_count, 1);

        let gtr7 = vec![64, 59, 55, 50, 45, 40, 35];
        let gtr6 = vec![64, 59, 55, 50, 45, 40];
        let p7 = mk_part(
            gtr7,
            vec![mk_measure(
                0,
                vec![mk_beat(0.0, 1.0, vec![mk_note(1, 3, 62)])],
            )],
        );
        let (o6, r6) = retune_part(
            &p7,
            &RetuneRequest {
                target_tuning_midi: gtr6,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert!(r6.is_clean());
        assert_eq!(
            (
                o6.measures[0].beats[0].notes[0].string,
                o6.measures[0].beats[0].notes[0].fret
            ),
            (1, Some(3))
        );
    }

    #[test]
    fn transpose_composes_with_retuning() {
        let e_std = vec![43, 38, 33, 28];
        let drop_d = vec![43, 38, 33, 26];
        let part = mk_part(
            e_std,
            vec![mk_measure(
                0,
                vec![mk_beat(0.0, 1.0, vec![mk_note(3, 0, 28)])],
            )],
        );
        let (out, rep) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: drop_d.clone(),
                transpose_semitones: -2, // E1 - 2 = D1 -> Drop D open string (fret 0)
                fold_octaves: false,
            },
        );
        assert!(rep.is_clean());
        let n = &out.measures[0].beats[0].notes[0];
        assert_eq!((n.string, n.fret), (3, Some(0)));
        assert_eq!(drop_d[n.string] + n.fret.unwrap(), 26);
    }

    #[test]
    fn tied_note_locks_to_previous_string_and_fret() {
        let e_std = vec![43, 38, 33, 28];
        let drop_d = vec![43, 38, 33, 26];
        let mut tied = mk_note(3, 0, 28);
        tied.tied = true;
        let part = mk_part(
            e_std,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 1.0, vec![mk_note(3, 0, 28)]),
                    mk_beat(0.25, 1.0, vec![tied]),
                ],
            )],
        );
        let (out, _) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: drop_d,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        let a = &out.measures[0].beats[0].notes[0];
        let b = &out.measures[0].beats[1].notes[0];
        assert_eq!(
            (a.string, a.fret, a.retune_status),
            (b.string, b.fret, b.retune_status)
        );
    }

    #[test]
    fn hopo_gp7_dest_and_gp3_origin_stay_on_same_string_and_recompute_direction() {
        let e_std = vec![43, 38, 33, 28];
        let drop_d = vec![43, 38, 33, 26];
        // GP7 destination-marked pull-off
        let mut dest = mk_note(2, 0, 33);
        dest.hopo = "p".to_string();
        let part_gp7 = mk_part(
            e_std.clone(),
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 0.5, vec![mk_note(2, 2, 35)]),
                    mk_beat(0.125, 0.5, vec![dest]),
                ],
            )],
        );
        let (out7, _) = retune_part(
            &part_gp7,
            &RetuneRequest {
                target_tuning_midi: drop_d.clone(),
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert_eq!(
            out7.measures[0].beats[0].notes[0].string,
            out7.measures[0].beats[1].notes[0].string
        );
        assert_eq!(out7.measures[0].beats[1].notes[0].hopo, "p");

        // GP3-5 origin-marked hammer-on
        let mut orig = mk_note(3, 0, 28);
        orig.hopo = "h".to_string();
        let part_gp3 = mk_part(
            e_std,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 0.5, vec![orig]),
                    mk_beat(0.125, 0.5, vec![mk_note(3, 2, 30)]),
                ],
            )],
        );
        let (out3, _) = retune_part(
            &part_gp3,
            &RetuneRequest {
                target_tuning_midi: drop_d,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert_eq!(
            out3.measures[0].beats[0].notes[0].string,
            out3.measures[0].beats[1].notes[0].string
        );
        assert_eq!(out3.measures[0].beats[0].notes[0].hopo, "h");
    }

    #[test]
    fn slide_keeps_same_string() {
        let e_std = vec![64, 59, 55, 50, 45, 40];
        let drop_d = vec![64, 59, 55, 50, 45, 38];
        let mut s_orig = mk_note(5, 3, 43);
        s_orig.slide = true;
        let part = mk_part(
            e_std,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 0.5, vec![s_orig]),
                    mk_beat(0.125, 0.5, vec![mk_note(5, 5, 45)]),
                ],
            )],
        );
        let (out, _) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: drop_d,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert_eq!(
            out.measures[0].beats[0].notes[0].string,
            out.measures[0].beats[1].notes[0].string
        );
    }

    #[test]
    fn bend_avoids_open_string_and_flags_degraded_bend_when_unavoidable() {
        let e_std = vec![43, 38, 33, 28];
        let drop_d = vec![43, 38, 33, 26];
        let mut bend_a = mk_note(2, 0, 33);
        bend_a.bend = true;
        let mut bend_low_d = mk_note(3, 0, 26);
        bend_low_d.bend = true;
        let part = mk_part(
            e_std,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 1.0, vec![bend_a]), // A1 playable fretted on string 3 fret 7
                    mk_beat(0.25, 1.0, vec![bend_low_d]), // D1 ONLY playable open on Drop D
                ],
            )],
        );
        let (out, rep) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: drop_d,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        let n0 = &out.measures[0].beats[0].notes[0];
        let n1 = &out.measures[0].beats[1].notes[0];
        assert!(n0.fret.unwrap() > 0);
        assert_eq!(n0.retune_status, RetuneNoteStatus::Normal);
        assert_eq!(
            (n1.string, n1.fret, n1.retune_status),
            (3, Some(0), RetuneNoteStatus::DegradedBend)
        );
        assert_eq!(rep.degraded_bend_count, 1);
    }

    #[test]
    fn dead_notes_align_and_ghost_notes_keep_flag() {
        let bass5 = vec![43, 38, 33, 28, 23];
        let bass4 = vec![43, 38, 33, 28];
        let mut dead = mk_note(4, 0, 23);
        dead.dead = true;
        let mut ghost = mk_note(2, 5, 38);
        ghost.ghost = true;
        let part = mk_part(
            bass5,
            vec![mk_measure(
                0,
                vec![
                    mk_beat(0.0, 0.5, vec![dead]),
                    mk_beat(0.125, 0.5, vec![ghost]),
                ],
            )],
        );
        let (out, rep) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: bass4,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert!(rep.is_clean());
        let dn = &out.measures[0].beats[0].notes[0];
        let gn = &out.measures[0].beats[1].notes[0];
        assert!(dn.dead);
        assert_eq!(dn.string, 3);
        assert!(gn.ghost);
    }

    #[test]
    fn dense_chord_preserves_overflow_notes_as_out_of_range() {
        let gtr6 = vec![64, 59, 55, 50, 45, 40];
        let bass4 = vec![43, 38, 33, 28];
        let chord = vec![
            mk_note(0, 0, 43),
            mk_note(1, 0, 40),
            mk_note(2, 0, 38),
            mk_note(3, 0, 33),
            mk_note(4, 0, 28),
        ];
        let part = mk_part(gtr6, vec![mk_measure(0, vec![mk_beat(0.0, 1.0, chord)])]);
        let (out, rep) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: bass4,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        let notes = &out.measures[0].beats[0].notes;
        assert_eq!(notes.len(), 5);
        assert_eq!(rep.out_of_range_count, 1);
    }

    #[test]
    fn rest_and_empty_measure_reset_phrase_transitions() {
        let e_std = vec![43, 38, 33, 28];
        let part = mk_part(
            e_std.clone(),
            vec![
                mk_measure(
                    0,
                    vec![
                        mk_beat(0.0, 0.5, vec![mk_note(3, 0, 28)]),
                        mk_beat(0.25, 1.0, Vec::new()), // rest >= 1.0
                        mk_beat(0.5, 0.5, vec![mk_note(0, 12, 55)]),
                    ],
                ),
                mk_measure(1, Vec::new()), // empty measure
                mk_measure(2, vec![mk_beat(0.0, 1.0, vec![mk_note(3, 2, 30)])]),
            ],
        );
        let (out, rep) = retune_part(
            &part,
            &RetuneRequest {
                target_tuning_midi: e_std,
                transpose_semitones: 0,
                fold_octaves: false,
            },
        );
        assert!(rep.is_clean());
        assert_eq!(out.measures[2].beats[0].notes[0].fret, Some(2));
    }

    #[test]
    fn non_fretted_and_percussion_parts_pass_through_unchanged() {
        let mut drums = mk_part(
            vec![],
            vec![mk_measure(
                0,
                vec![mk_beat(0.0, 1.0, vec![mk_note(0, 0, 36)])],
            )],
        );
        drums.is_percussion = true;
        drums.is_fretted = false;
        let (out, rep) = retune_part(
            &drums,
            &RetuneRequest {
                target_tuning_midi: vec![43, 38, 33, 28],
                transpose_semitones: 2,
                fold_octaves: true,
            },
        );
        assert!(rep.is_clean());
        assert_eq!(out.measures[0].beats[0].notes[0].midi, Some(36));
    }

    #[test]
    fn preset_catalog_formatting_matching_and_bounds() {
        assert_eq!(presets_for_instrument(InstrumentTab::Bass4).len(), 8);
        assert_eq!(presets_for_instrument(InstrumentTab::Bass5).len(), 3);
        assert_eq!(presets_for_instrument(InstrumentTab::Guitar6).len(), 11);
        assert_eq!(presets_for_instrument(InstrumentTab::Guitar7).len(), 2);
        for p in all_presets() {
            assert!(is_valid_tuning(p.tuning_midi), "invalid preset {}", p.name);
        }
        assert_eq!(format_tuning_low_to_high(&[43, 38, 33, 26]), "D A D G");
        assert_eq!(
            format_tuning_low_to_high(&[64, 59, 55, 50, 45, 40]),
            "E B G D A E".split(' ').rev().collect::<Vec<_>>().join(" ")
        );
        assert_eq!(
            match_builtin_preset(&[43, 38, 33, 26]).map(|p| p.name),
            Some("Drop D")
        );
        assert!(!is_valid_tuning(&[43, 38, 33])); // too few
        assert!(!is_valid_tuning(&[64, 59, 55, 50, 45, 40, 35, 30])); // too many
        assert!(!is_valid_tuning(&[43, 38, 33, 20])); // below A0 (21)
        assert!(!is_valid_tuning(&[73, 59, 55, 50])); // above C5 (72)
    }
}
