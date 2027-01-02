//! Pure-domain Tabs session state, score caching, canonical Part resolution,
//! cached BeatGrid derivation, Tab Timeline Loop beat-range picking,
//! Record-drawer window slicing, and deterministic PLL Playhead smoothing.
//!
//! Zero `gtk4`, `libc`, or subprocess dependencies (enforced by `scripts/check-guardrails`).

use crate::gp_parser::{self, TabPart, TabScore};
use crate::retune::{PartRetuneCfg, RetuneReport, RetuneRequest, is_valid_tuning, retune_part};
use crate::song_catalog::TabsCfg;
use crate::tab_timing::{BeatGrid, TabTimingMap, build_empty_tab_score, normalize_tempo};
use std::path::PathBuf;
use std::rc::Rc;

/// Metadata for a clicked beat on the Tab Timeline during two-click Loop picking.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatPick {
    pub bar_number: i32,
    pub pass_num: i32,
    pub beat: usize,
    pub beats_in_bar: usize,
    pub start_t: f64,
    pub end_t: f64,
}

/// Cache key fingerprinting the loaded Tabs file for a Song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabsScoreKey {
    pub song_slug: String,
    pub path: PathBuf,
    pub mtime_secs: Option<u64>,
}

/// Cache decision for loading a Song's Tabs file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabsLoadAction {
    Skip,
    RecomputeSlots,
    ParseFile,
}

/// Two-click beat-range picking state machine on the Tab Timeline.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TabLoopPick {
    #[default]
    Idle,
    PickStart,
    PickEnd {
        bar_num: i32,
        beat: usize,
        start_t: f64,
        end_t: f64,
    },
}

/// Projected UI state for the Tab Timeline Loop-picker controls.
#[derive(Clone, Debug, PartialEq)]
pub struct TabLoopPickUiState {
    pub label: String,
    pub active: bool,
    pub show_clear: bool,
    pub pick_mode: bool,
    pub pending_range: Option<(f64, f64)>,
}

/// Sliced Notation data for the compact Record-drawer Tab Timeline.
#[derive(Clone, Debug)]
pub struct RecordTabSlice {
    pub part: TabPart,
    pub timing: TabTimingMap,
}

/// Declarative UI update plan emitted by `TabsSession` transitions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabsUpdatePlan {
    pub refresh_play_canvas_data: bool,
    pub refresh_play_canvas_pos: bool,
    pub refresh_record_canvas: bool,
    pub refresh_metronome_beats: bool,
    pub sync_loop_bounds_to_playback: bool,
    pub refresh_tab_loop_widgets: bool,
    pub refresh_status: bool,
}

impl TabsUpdatePlan {
    /// Combines two update plans by OR-ing each refresh flag.
    pub fn merge(self, other: Self) -> Self {
        Self {
            refresh_play_canvas_data: self.refresh_play_canvas_data
                || other.refresh_play_canvas_data,
            refresh_play_canvas_pos: self.refresh_play_canvas_pos || other.refresh_play_canvas_pos,
            refresh_record_canvas: self.refresh_record_canvas || other.refresh_record_canvas,
            refresh_metronome_beats: self.refresh_metronome_beats || other.refresh_metronome_beats,
            sync_loop_bounds_to_playback: self.sync_loop_bounds_to_playback
                || other.sync_loop_bounds_to_playback,
            refresh_tab_loop_widgets: self.refresh_tab_loop_widgets
                || other.refresh_tab_loop_widgets,
            refresh_status: self.refresh_status || other.refresh_status,
        }
    }

    /// Merges `next` into an optional previous plan.
    pub fn merge_opt(prev: Option<Self>, next: Self) -> Self {
        match prev {
            None => next,
            Some(p) => p.merge(next),
        }
    }
}

/// Inputs required to load or refresh Tabs for the active Song.
pub struct TabsLoadRequest<'a> {
    pub song_slug: &'a str,
    pub tab_path: Option<PathBuf>,
    pub mtime_secs: Option<u64>,
    pub tabs_cfg: &'a TabsCfg,
    pub preset_part_pref: Option<usize>,
    pub force_reload: bool,
    pub duration_s: f64,
}

/// Canonical Tabs Part resolution across the entire application.
///
/// Priority:
/// 1. Per-`(song_slug, preset_or_set_key)` preference (`preset_pref`)
/// 2. Per-Song configured default Part (`default_part`)
/// 3. First Part whose name contains `"bass"` (case-insensitive)
/// 4. Index `0`
///
/// Always clamped to `parts.len().saturating_sub(1)`.
pub fn resolve_preferred_part_idx(
    parts: &[TabPart],
    preset_pref: Option<usize>,
    default_part: Option<usize>,
) -> usize {
    if parts.is_empty() {
        return 0;
    }
    let chosen = preset_pref
        .or(default_part)
        .or_else(|| {
            parts
                .iter()
                .find(|p| p.name.to_ascii_lowercase().contains("bass"))
                .map(|p| p.index)
        })
        .unwrap_or(0);
    chosen.min(parts.len().saturating_sub(1))
}

/// Resolve the preferred Tabs **Part** when **Instrument Detection** switches between
/// `bass` and `guitar`. Per-Preset preference (`preset_pref`) always wins; otherwise
/// pick the first matching `Bass` or `Guitar` Part before falling back to `default_part`.
pub fn resolve_preferred_part_idx_for_instrument(
    parts: &[TabPart],
    preset_pref: Option<usize>,
    preferred_inst: &str,
    default_part: Option<usize>,
) -> usize {
    if parts.is_empty() {
        return 0;
    }
    if let Some(pref) = preset_pref {
        return pref.min(parts.len().saturating_sub(1));
    }
    let target = preferred_inst.trim().to_ascii_lowercase();
    let matched = if target == "bass" {
        parts
            .iter()
            .find(|p| p.name.to_ascii_lowercase().contains("bass"))
            .or_else(|| {
                parts.iter().find(|p| {
                    crate::tab_sync::classify_part_role(p) == crate::tab_sync::PartRole::Bass
                })
            })
            .map(|p| p.index)
    } else if target == "guitar" {
        parts
            .iter()
            .find(|p| {
                let low = p.name.to_ascii_lowercase();
                (low.contains("guitar") || low.contains("gtr")) && !low.contains("bass")
            })
            .or_else(|| {
                parts.iter().find(|p| {
                    let low = p.name.to_ascii_lowercase();
                    p.is_fretted
                        && !p.is_percussion
                        && !low.contains("bass")
                        && (6..=7).contains(&p.tuning_midi.len())
                })
            })
            .map(|p| p.index)
    } else {
        None
    };
    if let Some(idx) = matched {
        return idx.min(parts.len().saturating_sub(1));
    }
    resolve_preferred_part_idx(parts, None, default_part)
}

/// Snap a **Tabs** global offset (seconds) so the nearest boundary of the
/// active measure slot aligns with `pos_s`, clamped to `[-600.0, 600.0]` and
/// rounded to 0.01 s.
pub fn snap_tab_offset_for_slot(
    cur_offset: f64,
    pos_s: f64,
    slot_start: f64,
    slot_end: f64,
) -> f64 {
    let nearest = if (pos_s - slot_start).abs() <= (pos_s - slot_end).abs() {
        slot_start
    } else {
        slot_end
    };
    let delta = pos_s - nearest;
    ((cur_offset + delta).clamp(-600.0, 600.0) * 100.0).round() / 100.0
}

/// Pure fingerprint-based cache decision for loading a Song's Tabs file.
pub fn plan_song_tabs_load(
    force_reload: bool,
    has_score: bool,
    cached_key: Option<&TabsScoreKey>,
    next_key: &TabsScoreKey,
) -> TabsLoadAction {
    if !force_reload && cached_key == Some(next_key) {
        return if has_score {
            TabsLoadAction::RecomputeSlots
        } else {
            TabsLoadAction::Skip
        };
    }
    TabsLoadAction::ParseFile
}

/// Deterministic PLL smoother for scrolling Tab Timeline Playhead rendering.
#[derive(Clone, Debug)]
pub struct TabPlayheadSmoother {
    smooth_pos: f64,
    last_frame_us: i64,
    clock_rate: f64,
}

impl Default for TabPlayheadSmoother {
    fn default() -> Self {
        Self {
            smooth_pos: 0.0,
            last_frame_us: 0,
            clock_rate: 1.0,
        }
    }
}

impl TabPlayheadSmoother {
    pub fn smooth_pos(&self) -> f64 {
        self.smooth_pos
    }

    pub fn snap(&mut self, pos_s: f64, base_speed: f64) {
        self.smooth_pos = pos_s;
        self.last_frame_us = 0;
        self.clock_rate = base_speed;
    }

    pub fn reset_clock(&mut self) {
        self.last_frame_us = 0;
        self.clock_rate = 1.0;
    }

    pub fn set_paused_pos(&mut self, pos_s: f64) {
        self.smooth_pos = pos_s;
    }

    /// Advance the PLL Playhead smoother by one frame tick and return the new position.
    pub fn step(&mut self, frame_time_us: i64, audio_pos_s: f64, base_speed: f64) -> f64 {
        let dt = if self.last_frame_us > 0 {
            ((frame_time_us - self.last_frame_us) as f64 / 1_000_000.0).clamp(0.0, 0.05)
        } else {
            0.0
        };
        self.last_frame_us = frame_time_us;

        let err = audio_pos_s - self.smooth_pos;
        if err.abs() > 0.22 * base_speed.max(0.5) {
            self.smooth_pos = audio_pos_s;
            self.clock_rate = base_speed;
        } else {
            let target_rate = if err.abs() <= 0.018 {
                base_speed
            } else {
                (base_speed + 0.35 * (err - 0.018f64.copysign(err)))
                    .clamp(base_speed * 0.97, base_speed * 1.03)
            };
            self.clock_rate += 0.08 * (target_rate - self.clock_rate);
            self.smooth_pos += dt * self.clock_rate;
        }
        self.smooth_pos
    }
}

/// Clamp a Tab Timeline Playhead position to active Loop bounds (unless in Pre-Roll Count-In)
/// or to the Song duration.
pub fn clamp_playhead_pos(
    pos_s: f64,
    duration_s: f64,
    loop_range: Option<(f64, f64)>,
    in_preroll: bool,
) -> f64 {
    if let (Some((la, lb)), false) = (loop_range, in_preroll) {
        pos_s.clamp(la, (lb - 0.005).max(la))
    } else if duration_s > 0.0 {
        pos_s.clamp(0.0, duration_s)
    } else {
        pos_s
    }
}

/// Map a dry DI Recording Session timeline position onto Song time for the compact
/// Record-drawer Tab Timeline, pinning at `song_start_s` during the Count-In prefix.
pub fn map_record_playhead(song_start_s: f64, recorder_pos_s: f64, prefix_s: f64) -> f64 {
    song_start_s + (recorder_pos_s - prefix_s).max(0.0)
}

#[derive(Clone, Debug)]
struct CachedRetunedPart {
    part_idx: usize,
    cfg: Option<PartRetuneCfg>,
    transpose: i32,
    part: Rc<TabPart>,
    report: RetuneReport,
}

/// Pure-Rust owner of Tabs score caching, Part resolution, Sync Anchor timings,
/// cached BeatGrid derivation, Loop picking, Record slicing, Playhead smoothing,
/// and global physical instrument **Re-Tuning** solving/caching.
#[derive(Clone, Debug, Default)]
pub struct TabsSession {
    score: Option<TabScore>,
    is_synthetic: bool,
    score_key: Option<TabsScoreKey>,
    timing: TabTimingMap,
    part_idx: usize,
    transpose: i32,
    instrument_tuning: Option<PartRetuneCfg>,
    cached_play_part: Option<CachedRetunedPart>,
    view_sig: Option<String>,
    cached_beat_grid: Option<(String, u64, BeatGrid)>,
    loop_pick: TabLoopPick,
    playhead: TabPlayheadSmoother,
    status_message: Option<String>,
}

impl TabsSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn score(&self) -> Option<&TabScore> {
        self.score.as_ref()
    }

    pub fn has_score(&self) -> bool {
        self.score.is_some()
    }

    pub fn has_real_score(&self) -> bool {
        self.score.is_some() && !self.is_synthetic
    }

    pub fn original_active_part(&self) -> Option<&TabPart> {
        self.score.as_ref()?.parts.get(self.part_idx)
    }

    pub fn active_part(&self) -> Option<&TabPart> {
        if let Some(ref c) = self.cached_play_part
            && c.part_idx == self.part_idx
            && c.cfg.as_ref() == self.active_retune_cfg()
            && c.transpose == self.transpose
        {
            return Some(c.part.as_ref());
        }
        self.original_active_part()
    }

    pub fn active_part_rc(&self) -> Option<Rc<TabPart>> {
        if let Some(ref c) = self.cached_play_part
            && c.part_idx == self.part_idx
            && c.cfg.as_ref() == self.active_retune_cfg()
            && c.transpose == self.transpose
        {
            return Some(c.part.clone());
        }
        self.original_active_part().map(|p| Rc::new(p.clone()))
    }

    #[cfg(test)]
    pub fn instrument_tuning(&self) -> Option<&PartRetuneCfg> {
        self.instrument_tuning.as_ref()
    }

    pub fn original_fretted_tuning_midi(&self) -> Option<&[i32]> {
        if !self.has_real_score() {
            return None;
        }
        let orig = self.original_active_part()?;
        (orig.is_fretted && !orig.is_percussion).then_some(orig.tuning_midi.as_slice())
    }

    pub fn active_retune_cfg(&self) -> Option<&PartRetuneCfg> {
        let orig_tuning = self.original_fretted_tuning_midi()?;
        let cfg = self.instrument_tuning.as_ref()?;
        (cfg.tuning_midi.as_slice() != orig_tuning).then_some(cfg)
    }

    pub fn is_retune_active(&self) -> bool {
        self.active_retune_cfg().is_some()
    }

    pub fn active_retune_report(&self) -> RetuneReport {
        if let Some(ref c) = self.cached_play_part
            && c.part_idx == self.part_idx
            && c.cfg.as_ref() == self.active_retune_cfg()
            && c.transpose == self.transpose
        {
            c.report
        } else {
            RetuneReport::default()
        }
    }

    #[cfg(test)]
    pub fn effective_tuning_midi(&self) -> Option<&[i32]> {
        self.active_retune_cfg()
            .map(|c| c.tuning_midi.as_slice())
            .or_else(|| self.original_fretted_tuning_midi())
    }

    fn refresh_play_retune_cache(&mut self) {
        let Some(orig) = self.score.as_ref().and_then(|s| s.parts.get(self.part_idx)) else {
            self.cached_play_part = None;
            return;
        };
        let cfg = self.active_retune_cfg().cloned();
        if let Some(ref c) = self.cached_play_part
            && c.part_idx == self.part_idx
            && c.cfg == cfg
            && c.transpose == self.transpose
        {
            return;
        }
        let (part, report) = if let Some(ref retune_cfg) = cfg {
            let (solved, rep) = retune_part(
                orig,
                &RetuneRequest {
                    target_tuning_midi: retune_cfg.tuning_midi.clone(),
                    transpose_semitones: self.transpose,
                    fold_octaves: retune_cfg.fold_octaves,
                },
            );
            (Rc::new(solved), rep)
        } else {
            (Rc::new(orig.clone()), RetuneReport::default())
        };
        self.cached_play_part = Some(CachedRetunedPart {
            part_idx: self.part_idx,
            cfg,
            transpose: self.transpose,
            part,
            report,
        });
    }

    pub fn set_transpose(&mut self, semitones: i32) -> TabsUpdatePlan {
        let clamped = semitones.clamp(-12, 12);
        if self.transpose == clamped {
            return TabsUpdatePlan::default();
        }
        self.transpose = clamped;
        let retune_active = self.is_retune_active();
        self.refresh_play_retune_cache();
        if retune_active {
            TabsUpdatePlan {
                refresh_play_canvas_data: true,
                refresh_play_canvas_pos: true,
                ..TabsUpdatePlan::default()
            }
        } else {
            TabsUpdatePlan::default()
        }
    }

    pub fn set_instrument_tuning(&mut self, cfg: Option<PartRetuneCfg>) -> TabsUpdatePlan {
        let next = match cfg {
            Some(c) if is_valid_tuning(&c.tuning_midi) => Some(c),
            Some(_) => return TabsUpdatePlan::default(),
            None => None,
        };
        if self.instrument_tuning == next {
            return TabsUpdatePlan::default();
        }
        self.instrument_tuning = next;
        self.refresh_play_retune_cache();
        if self.has_real_score() {
            TabsUpdatePlan {
                refresh_play_canvas_data: true,
                refresh_play_canvas_pos: true,
                refresh_record_canvas: true,
                ..TabsUpdatePlan::default()
            }
        } else {
            TabsUpdatePlan::default()
        }
    }

    pub fn part_idx(&self) -> usize {
        self.part_idx
    }

    pub fn timing(&self) -> &TabTimingMap {
        &self.timing
    }

    pub fn view_sig(&self) -> Option<&str> {
        self.view_sig.as_deref()
    }

    pub fn loop_pick(&self) -> TabLoopPick {
        self.loop_pick
    }

    pub fn status_message(&self) -> Option<&str> {
        self.status_message.as_deref()
    }

    pub fn smooth_pos(&self) -> f64 {
        self.playhead.smooth_pos()
    }

    pub fn snap_playhead(&mut self, pos_s: f64, base_speed: f64) {
        self.playhead.snap(pos_s, base_speed);
    }

    pub fn reset_playhead_clock(&mut self) {
        self.playhead.reset_clock();
    }

    pub fn set_paused_playhead(&mut self, pos_s: f64) {
        self.playhead.set_paused_pos(pos_s);
    }

    pub fn step_playhead(&mut self, frame_time_us: i64, audio_pos_s: f64, base_speed: f64) -> f64 {
        self.playhead.step(frame_time_us, audio_pos_s, base_speed)
    }

    pub fn cached_beat_grid(&self) -> Option<&BeatGrid> {
        self.cached_beat_grid.as_ref().map(|(_, _, g)| g)
    }

    pub fn beat_grid(&mut self, duration_s: f64) -> Option<&BeatGrid> {
        if self.timing.slots().is_empty() {
            return None;
        }
        let sig = self.view_sig.as_deref().unwrap_or("");
        let dur_bits = duration_s.to_bits();
        let cache_hit = self
            .cached_beat_grid
            .as_ref()
            .is_some_and(|(s, d, _)| s == sig && *d == dur_bits);
        if !cache_hit {
            let grid = self.timing.beat_grid(duration_s);
            self.cached_beat_grid = Some((sig.to_string(), dur_bits, grid));
        }
        self.cached_beat_grid.as_ref().map(|(_, _, g)| g)
    }

    pub fn plan_load(&self, force_reload: bool, next_key: &TabsScoreKey) -> TabsLoadAction {
        plan_song_tabs_load(
            force_reload,
            self.score.is_some(),
            self.score_key.as_ref(),
            next_key,
        )
    }

    pub fn clear(
        &mut self,
        cached_key: Option<TabsScoreKey>,
        status: Option<String>,
    ) -> TabsUpdatePlan {
        self.score = None;
        self.is_synthetic = false;
        self.score_key = cached_key;
        self.timing = TabTimingMap::default();
        self.part_idx = 0;
        self.cached_play_part = None;
        self.view_sig = None;
        self.cached_beat_grid = None;
        self.loop_pick = TabLoopPick::Idle;
        self.status_message = status;
        TabsUpdatePlan {
            refresh_play_canvas_data: true,
            refresh_record_canvas: true,
            refresh_metronome_beats: true,
            refresh_tab_loop_widgets: true,
            refresh_status: true,
            ..TabsUpdatePlan::default()
        }
    }

    pub fn load_for_song(
        &mut self,
        req: TabsLoadRequest<'_>,
        sync_loop_player: bool,
    ) -> TabsUpdatePlan {
        let Some(tab_path) = req.tab_path else {
            return self.clear(None, Some(String::new()));
        };
        let next_key = TabsScoreKey {
            song_slug: req.song_slug.to_string(),
            path: tab_path.clone(),
            mtime_secs: req.mtime_secs,
        };
        match self.plan_load(req.force_reload, &next_key) {
            TabsLoadAction::Skip => TabsUpdatePlan::default(),
            TabsLoadAction::RecomputeSlots => {
                if let Some(ref score) = self.score {
                    self.part_idx = resolve_preferred_part_idx(
                        &score.parts,
                        req.preset_part_pref,
                        req.tabs_cfg.default_part,
                    );
                }
                self.recompute_timings(req.tabs_cfg, req.duration_s, sync_loop_player)
            }
            TabsLoadAction::ParseFile => {
                if !tab_path.is_file() {
                    let msg = format!("Missing local Tabs: {}", tab_path.display());
                    return self.clear(Some(next_key), Some(msg));
                }
                match gp_parser::parse_tab_file(&tab_path) {
                    Ok(score) => {
                        let timing = TabTimingMap::raw(&score);
                        let part_idx = resolve_preferred_part_idx(
                            &score.parts,
                            req.preset_part_pref,
                            req.tabs_cfg.default_part,
                        );
                        self.score = Some(score);
                        self.is_synthetic = false;
                        self.score_key = Some(next_key);
                        self.timing = timing;
                        self.part_idx = part_idx;
                        self.cached_play_part = None;
                        self.refresh_play_retune_cache();
                        self.view_sig = None;
                        self.cached_beat_grid = None;
                        self.status_message = Some(String::new());
                        let mut plan =
                            self.recompute_timings(req.tabs_cfg, req.duration_s, sync_loop_player);
                        plan.refresh_status = true;
                        plan
                    }
                    Err(e) => {
                        let msg = format!("Failed to read Tabs: {e}");
                        self.clear(Some(next_key), Some(msg))
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)] // explicit synthetic-tab inputs matching TabsLoadRequest
    pub fn load_empty_for_song(
        &mut self,
        song_slug: &str,
        title: &str,
        duration_s: f64,
        bpm: f64,
        default_inst: &str,
        tabs_cfg: &TabsCfg,
        sync_loop_player: bool,
        force_reload: bool,
    ) -> TabsUpdatePlan {
        let eff_bpm = normalize_tempo(bpm);
        let next_key = TabsScoreKey {
            song_slug: song_slug.to_string(),
            path: PathBuf::from(format!(
                "__empty__:{default_inst}:{}:{:.0}",
                duration_s.max(2.0).round() as u64,
                eff_bpm
            )),
            mtime_secs: None,
        };
        match self.plan_load(force_reload, &next_key) {
            TabsLoadAction::Skip => TabsUpdatePlan::default(),
            TabsLoadAction::RecomputeSlots => {
                self.recompute_timings(tabs_cfg, duration_s, sync_loop_player)
            }
            TabsLoadAction::ParseFile => {
                let score = build_empty_tab_score(title, duration_s, eff_bpm, default_inst);
                let timing = TabTimingMap::raw(&score);
                self.score = Some(score);
                self.is_synthetic = true;
                self.score_key = Some(next_key);
                self.timing = timing;
                self.part_idx = 0;
                self.cached_play_part = None;
                self.refresh_play_retune_cache();
                self.view_sig = None;
                self.cached_beat_grid = None;
                self.status_message = Some(String::new());
                let mut plan = self.recompute_timings(tabs_cfg, duration_s, sync_loop_player);
                plan.refresh_status = true;
                plan
            }
        }
    }

    pub fn recompute_timings(
        &mut self,
        tabs_cfg: &TabsCfg,
        duration_s: f64,
        sync_loop_player: bool,
    ) -> TabsUpdatePlan {
        let Some(ref score) = self.score else {
            self.timing = TabTimingMap::default();
            self.view_sig = None;
            self.cached_beat_grid = None;
            return TabsUpdatePlan::default();
        };
        let p_idx = self.part_idx.min(score.parts.len().saturating_sub(1));
        self.part_idx = p_idx;
        self.refresh_play_retune_cache();
        let sig = format!(
            "{:?}|{}|{:.2}|{}|{:?}",
            self.score_key, p_idx, tabs_cfg.offset, tabs_cfg.unroll_repeats, tabs_cfg.sync_anchors
        );
        if self.view_sig.as_deref() == Some(sig.as_str()) && !self.timing.slots().is_empty() {
            let _ = self.beat_grid(duration_s);
            return TabsUpdatePlan {
                refresh_play_canvas_pos: true,
                refresh_tab_loop_widgets: true,
                ..TabsUpdatePlan::default()
            };
        }
        self.timing = self.timing.synced(&tabs_cfg.sync_anchors, tabs_cfg.offset);
        self.view_sig = Some(sig);
        self.cached_beat_grid = None;
        let _ = self.beat_grid(duration_s);
        TabsUpdatePlan {
            refresh_play_canvas_data: true,
            refresh_play_canvas_pos: true,
            refresh_record_canvas: true,
            refresh_metronome_beats: true,
            sync_loop_bounds_to_playback: sync_loop_player,
            refresh_tab_loop_widgets: true,
            refresh_status: false,
        }
    }

    pub fn apply_part_preference(
        &mut self,
        preset_part_pref: Option<usize>,
        default_part: Option<usize>,
        tabs_cfg: &TabsCfg,
        duration_s: f64,
    ) -> TabsUpdatePlan {
        let Some(ref score) = self.score else {
            return TabsUpdatePlan::default();
        };
        let next = resolve_preferred_part_idx(&score.parts, preset_part_pref, default_part);
        if next == self.part_idx {
            return TabsUpdatePlan::default();
        }
        self.part_idx = next;
        self.recompute_timings(tabs_cfg, duration_s, true)
    }

    pub fn apply_instrument_part_preference(
        &mut self,
        preset_part_pref: Option<usize>,
        detected_inst: &str,
        default_part: Option<usize>,
        tabs_cfg: &TabsCfg,
        duration_s: f64,
    ) -> TabsUpdatePlan {
        let Some(ref score) = self.score else {
            return TabsUpdatePlan::default();
        };
        let next = resolve_preferred_part_idx_for_instrument(
            &score.parts,
            preset_part_pref,
            detected_inst,
            default_part,
        );
        if next == self.part_idx {
            return TabsUpdatePlan::default();
        }
        self.part_idx = next;
        self.recompute_timings(tabs_cfg, duration_s, true)
    }

    pub fn select_part(
        &mut self,
        part_idx: usize,
        tabs_cfg: &TabsCfg,
        duration_s: f64,
    ) -> TabsUpdatePlan {
        let Some(ref score) = self.score else {
            return TabsUpdatePlan::default();
        };
        self.part_idx = part_idx.min(score.parts.len().saturating_sub(1));
        self.recompute_timings(tabs_cfg, duration_s, true)
    }

    pub fn toggle_loop_pick(&mut self) -> TabsUpdatePlan {
        self.loop_pick = match self.loop_pick {
            TabLoopPick::Idle => TabLoopPick::PickStart,
            TabLoopPick::PickStart | TabLoopPick::PickEnd { .. } => TabLoopPick::Idle,
        };
        TabsUpdatePlan {
            refresh_tab_loop_widgets: true,
            ..TabsUpdatePlan::default()
        }
    }

    pub fn cancel_loop_pick(&mut self) -> TabsUpdatePlan {
        if self.loop_pick == TabLoopPick::Idle {
            return TabsUpdatePlan::default();
        }
        self.loop_pick = TabLoopPick::Idle;
        TabsUpdatePlan {
            refresh_tab_loop_widgets: true,
            ..TabsUpdatePlan::default()
        }
    }

    pub fn pick_beat(&mut self, pick: BeatPick) -> (TabsUpdatePlan, Option<(f64, f64)>) {
        match self.loop_pick {
            TabLoopPick::Idle => (TabsUpdatePlan::default(), None),
            TabLoopPick::PickStart => {
                self.loop_pick = TabLoopPick::PickEnd {
                    bar_num: pick.bar_number,
                    beat: pick.beat,
                    start_t: pick.start_t,
                    end_t: pick.end_t,
                };
                (
                    TabsUpdatePlan {
                        refresh_tab_loop_widgets: true,
                        ..TabsUpdatePlan::default()
                    },
                    None,
                )
            }
            TabLoopPick::PickEnd {
                start_t: a_s,
                end_t: a_e,
                ..
            } => {
                self.loop_pick = TabLoopPick::Idle;
                let lo = a_s.min(pick.start_t);
                let hi = a_e.max(pick.end_t);
                (
                    TabsUpdatePlan {
                        refresh_tab_loop_widgets: true,
                        ..TabsUpdatePlan::default()
                    },
                    Some((lo, hi)),
                )
            }
        }
    }

    pub fn loop_pick_ui_state(&self, has_active_loop: bool) -> TabLoopPickUiState {
        match self.loop_pick {
            TabLoopPick::Idle => TabLoopPickUiState {
                label: "Pick Loop".to_string(),
                active: has_active_loop,
                show_clear: has_active_loop,
                pick_mode: false,
                pending_range: None,
            },
            TabLoopPick::PickStart => TabLoopPickUiState {
                label: "Pick start beat…".to_string(),
                active: true,
                show_clear: false,
                pick_mode: true,
                pending_range: None,
            },
            TabLoopPick::PickEnd {
                bar_num,
                beat,
                start_t,
                end_t,
            } => TabLoopPickUiState {
                label: format!("Bar {bar_num}.{beat} → pick end…"),
                active: true,
                show_clear: false,
                pick_mode: true,
                pending_range: Some((start_t, end_t)),
            },
        }
    }

    pub fn record_window_slice(&self, start_s: f64, end_s: f64) -> Option<RecordTabSlice> {
        let orig = self.original_active_part()?;
        let timing = self.timing.record_window(start_s, end_s);
        if timing.slots().is_empty() {
            return None;
        }
        let part = if let Some(cfg) = self.active_retune_cfg() {
            if self.transpose == 0
                && let Some(ref c) = self.cached_play_part
                && c.part_idx == self.part_idx
                && c.cfg.as_ref() == Some(cfg)
                && c.transpose == 0
            {
                c.part.as_ref().clone()
            } else {
                retune_part(
                    orig,
                    &RetuneRequest {
                        target_tuning_midi: cfg.tuning_midi.clone(),
                        transpose_semitones: 0,
                        fold_octaves: cfg.fold_octaves,
                    },
                )
                .0
            }
        } else {
            orig.clone()
        };
        Some(RecordTabSlice { part, timing })
    }
}

#[cfg(test)]
pub(crate) fn write_minimal_gp_fixture(path: &std::path::Path) {
    use std::fs::File;
    use std::io::Write;
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<GPIF>
  <MasterTrack>
    <Tracks>0 1</Tracks>
    <Automations>
      <Automation><Type>Tempo</Type><Bar>0</Bar><Value>120 2</Value></Automation>
    </Automations>
  </MasterTrack>
  <MasterBars>
    <MasterBar><Time>4/4</Time><Bars>0 2</Bars></MasterBar>
    <MasterBar><Time>4/4</Time><Bars>1 3</Bars></MasterBar>
  </MasterBars>
  <Tracks>
    <Track id="0">
      <Name>Lead Guitar</Name>
      <Staves><Staff><Properties><Property name="Tuning"><Pitches>40 45 50 55 59 64</Pitches></Property></Properties></Staff></Staves>
    </Track>
    <Track id="1">
      <Name>Bass</Name>
      <Staves><Staff><Properties><Property name="Tuning"><Pitches>28 33 38 43</Pitches></Property></Properties></Staff></Staves>
    </Track>
  </Tracks>
  <Bars>
    <Bar id="0"><Voices>0 -1 -1 -1</Voices></Bar>
    <Bar id="1"><Voices>1 -1 -1 -1</Voices></Bar>
    <Bar id="2"><Voices>2 -1 -1 -1</Voices></Bar>
    <Bar id="3"><Voices>3 -1 -1 -1</Voices></Bar>
  </Bars>
  <Voices>
    <Voice id="0"><Beats>0</Beats></Voice>
    <Voice id="1"><Beats>0</Beats></Voice>
    <Voice id="2"><Beats>0</Beats></Voice>
    <Voice id="3"><Beats>0</Beats></Voice>
  </Voices>
  <Beats>
    <Beat id="0"><Rhythm ref="0"/><Notes></Notes></Beat>
  </Beats>
  <Rhythms>
    <Rhythm id="0"><NoteValue>Whole</NoteValue></Rhythm>
  </Rhythms>
  <Notes></Notes>
</GPIF>"#;
    let file = File::create(path).expect("create gp zip");
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("Content/score.gpif", opts)
        .expect("start gpif");
    zip.write_all(xml.as_bytes()).expect("write gpif");
    zip.finish().expect("finish zip");
}

#[cfg(test)]
#[path = "tabs_session_tests.rs"]
mod tests;
