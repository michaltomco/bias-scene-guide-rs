//! Pure-domain Tabs session state, score caching, canonical Part resolution,
//! cached BeatGrid derivation, Tab Timeline Loop beat-range picking,
//! Record-drawer window slicing, and deterministic PLL Playhead smoothing.
//!
//! Zero `gtk4`, `libc`, or subprocess dependencies (enforced by `scripts/check-guardrails`).

use crate::gp_parser::{self, PlaybackSlot, TabPart, TabScore};
use crate::metronome::{self, BeatGrid};
use crate::retune::{PartRetuneCfg, RetuneReport, RetuneRequest, is_valid_tuning, retune_part};
use crate::song_catalog::TabsCfg;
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
    pub slots: Vec<PlaybackSlot>,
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
                    p.is_fretted && !p.is_percussion && (4..=5).contains(&p.tuning_midi.len())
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
    base_slots: Vec<PlaybackSlot>,
    timed_slots: Vec<PlaybackSlot>,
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

    pub fn timed_slots(&self) -> &[PlaybackSlot] {
        &self.timed_slots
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
        let score = self.score.as_ref()?;
        if self.timed_slots.is_empty() {
            return None;
        }
        let sig = self.view_sig.as_deref().unwrap_or("");
        let dur_bits = duration_s.to_bits();
        let cache_hit = self
            .cached_beat_grid
            .as_ref()
            .is_some_and(|(s, d, _)| s == sig && *d == dur_bits);
        if !cache_hit {
            let grid = metronome::build_beat_grid_from_tabs(
                score,
                &self.timed_slots,
                self.part_idx,
                duration_s,
            );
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
        self.base_slots.clear();
        self.timed_slots.clear();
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
                        let base_slots = gp_parser::build_playback_slots(&score);
                        let part_idx = resolve_preferred_part_idx(
                            &score.parts,
                            req.preset_part_pref,
                            req.tabs_cfg.default_part,
                        );
                        self.score = Some(score);
                        self.is_synthetic = false;
                        self.score_key = Some(next_key);
                        self.base_slots = base_slots;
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
        let eff_bpm = if bpm.is_finite() && bpm > 0.0 {
            bpm.clamp(40.0, 240.0)
        } else {
            120.0
        };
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
                let score =
                    gp_parser::build_empty_tab_score(title, duration_s, eff_bpm, default_inst);
                let base_slots = gp_parser::build_playback_slots(&score);
                self.score = Some(score);
                self.is_synthetic = true;
                self.score_key = Some(next_key);
                self.base_slots = base_slots;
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
            self.timed_slots.clear();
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
        if self.view_sig.as_deref() == Some(sig.as_str()) && !self.timed_slots.is_empty() {
            let _ = self.beat_grid(duration_s);
            return TabsUpdatePlan {
                refresh_play_canvas_pos: true,
                refresh_tab_loop_widgets: true,
                ..TabsUpdatePlan::default()
            };
        }
        let slots = gp_parser::compute_slot_timings(
            &self.base_slots,
            &tabs_cfg.sync_anchors,
            tabs_cfg.offset,
        );
        self.timed_slots = slots;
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
        let slots = slice_slots_for_window(&self.timed_slots, start_s, end_s);
        if slots.is_empty() {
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
        Some(RecordTabSlice { part, slots })
    }
}

pub fn slice_slots_for_window(
    slots: &[PlaybackSlot],
    start_s: f64,
    end_s: f64,
) -> Vec<PlaybackSlot> {
    slots
        .iter()
        .filter(|s| s.end_time > start_s + 0.05 && s.start_time < end_s - 0.05)
        .enumerate()
        .map(|(i, s)| {
            let mut c = s.clone();
            c.slot_idx = i;
            c
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gp_parser::SyncAnchor;
    use std::fs::{self, File};
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "maple-tabs-session-{}-{nanos}-{name}",
            std::process::id()
        ))
    }

    fn write_minimal_gp_fixture(path: &std::path::Path) {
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

    fn mk_part(index: usize, name: &str) -> TabPart {
        TabPart {
            index,
            name: name.to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 4,
            tuning_midi: vec![43, 38, 33, 28],
            tuning_labels: vec![
                "G".to_string(),
                "D".to_string(),
                "A".to_string(),
                "E".to_string(),
            ],
            measures: Vec::new(),
        }
    }

    #[test]
    fn canonical_part_resolution_order_and_clamping() {
        let parts = vec![
            mk_part(0, "Vocals"),
            mk_part(1, "Lead Guitar"),
            mk_part(2, "Bass Guitar"),
        ];
        // preset_pref > default_part > bass heuristic > 0
        assert_eq!(resolve_preferred_part_idx(&parts, Some(0), Some(1)), 0);
        assert_eq!(resolve_preferred_part_idx(&parts, None, Some(1)), 1);
        assert_eq!(resolve_preferred_part_idx(&parts, None, None), 2);
        // Out-of-range clamps cleanly.
        assert_eq!(resolve_preferred_part_idx(&parts, Some(99), None), 2);
        assert_eq!(resolve_preferred_part_idx(&parts, None, Some(99)), 2);
        // No bass part falls back to index 0.
        let no_bass = vec![mk_part(0, "Keys"), mk_part(1, "Drums")];
        assert_eq!(resolve_preferred_part_idx(&no_bass, None, None), 0);
        assert_eq!(resolve_preferred_part_idx(&[], Some(3), Some(2)), 0);
    }

    #[test]
    fn load_plan_caching_negative_cache_and_mtime_invalidation() {
        let tab_path = std::env::temp_dir().join("maple_tabs_a.gp");
        let k1 = TabsScoreKey {
            song_slug: "s1".to_string(),
            path: tab_path.clone(),
            mtime_secs: Some(10),
        };
        let k2 = TabsScoreKey {
            song_slug: "s1".to_string(),
            path: tab_path,
            mtime_secs: Some(11),
        };
        assert_eq!(
            plan_song_tabs_load(false, false, None, &k1),
            TabsLoadAction::ParseFile
        );
        assert_eq!(
            plan_song_tabs_load(false, true, Some(&k1), &k1),
            TabsLoadAction::RecomputeSlots
        );
        assert_eq!(
            plan_song_tabs_load(false, false, Some(&k1), &k1),
            TabsLoadAction::Skip
        );
        assert_eq!(
            plan_song_tabs_load(true, true, Some(&k1), &k1),
            TabsLoadAction::ParseFile
        );
        assert_eq!(
            plan_song_tabs_load(false, false, Some(&k1), &k2),
            TabsLoadAction::ParseFile
        );

        let gp_path = tmp_path("mini.gp");
        write_minimal_gp_fixture(&gp_path);
        let mut sess = TabsSession::new();
        assert!(sess.record_window_slice(0.0, 4.0).is_none());
        let mut cfg = TabsCfg {
            file: "mini.gp".to_string(),
            default_part: None,
            offset: 0.0,
            unroll_repeats: false,
            sync_anchors: Vec::new(),
            songsterr_url: String::new(),
        };
        let p1 = sess.load_for_song(
            TabsLoadRequest {
                song_slug: "mini",
                tab_path: Some(gp_path.clone()),
                mtime_secs: Some(100),
                tabs_cfg: &cfg,
                preset_part_pref: None,
                force_reload: false,
                duration_s: 10.0,
            },
            true,
        );
        assert!(p1.refresh_play_canvas_data);
        assert!(p1.refresh_metronome_beats);
        assert!(p1.sync_loop_bounds_to_playback);
        // Bass heuristic picked index 1.
        assert_eq!(sess.part_idx(), 1);
        assert!(sess.cached_beat_grid().is_some());

        // Same key with no config change hits cached BeatGrid without full data refresh.
        let p2 = sess.load_for_song(
            TabsLoadRequest {
                song_slug: "mini",
                tab_path: Some(gp_path.clone()),
                mtime_secs: Some(100),
                tabs_cfg: &cfg,
                preset_part_pref: None,
                force_reload: false,
                duration_s: 10.0,
            },
            true,
        );
        assert!(!p2.refresh_play_canvas_data);
        assert!(p2.refresh_play_canvas_pos);

        // Sync Anchor shift invalidates cache and refreshes grid + sync plan.
        let orig_start = sess.cached_beat_grid().unwrap().steps[0].start_s;
        cfg.sync_anchors.push(SyncAnchor {
            bar: 1,
            pass: 1,
            time: 1.5,
        });
        let p3 = sess.recompute_timings(&cfg, 10.0, true);
        assert!(p3.refresh_play_canvas_data);
        assert!(p3.refresh_record_canvas);
        assert!(p3.refresh_metronome_beats);
        assert!(p3.sync_loop_bounds_to_playback);
        let shifted_start = sess.timed_slots()[0].start_time;
        assert!((shifted_start - 1.5).abs() < 1e-4);
        assert!((shifted_start - orig_start).abs() > 0.5);

        let slice = sess
            .record_window_slice(1.5, 5.5)
            .expect("expected recording window slice");
        assert!(!slice.slots.is_empty());
        assert!((slice.slots[0].start_time - 1.5).abs() < 1e-4);
        assert_eq!(slice.part.index, sess.part_idx());
        assert!(sess.record_window_slice(100.0, 104.0).is_none());

        // Missing file caches negative result and clears score.
        let missing = tmp_path("does-not-exist.gp");
        let p4 = sess.load_for_song(
            TabsLoadRequest {
                song_slug: "miss",
                tab_path: Some(missing.clone()),
                mtime_secs: None,
                tabs_cfg: &cfg,
                preset_part_pref: None,
                force_reload: false,
                duration_s: 10.0,
            },
            true,
        );
        assert!(!sess.has_score());
        assert!(p4.refresh_status);
        assert!(sess.status_message().unwrap_or("").contains("Missing"));
        let p5 = sess.load_for_song(
            TabsLoadRequest {
                song_slug: "miss",
                tab_path: Some(missing),
                mtime_secs: None,
                tabs_cfg: &cfg,
                preset_part_pref: None,
                force_reload: false,
                duration_s: 10.0,
            },
            true,
        );
        assert_eq!(p5, TabsUpdatePlan::default());

        let _ = fs::remove_file(&gp_path);
    }

    #[test]
    fn load_empty_for_song_creates_loopable_synthetic_score_and_replaces_with_real_gp() {
        let mut sess = TabsSession::new();
        let cfg = TabsCfg::default();
        let plan = sess.load_empty_for_song(
            "no-tab-song",
            "No Tab Song",
            16.0,
            120.0,
            "bass",
            &cfg,
            true,
            false,
        );
        assert!(plan.refresh_play_canvas_data);
        assert!(sess.has_score());
        assert!(!sess.has_real_score());
        assert_eq!(sess.score().unwrap().parts.len(), 1);
        assert_eq!(sess.score().unwrap().parts[0].string_count, 4);
        assert_eq!(sess.score().unwrap().bar_count, 8);
        assert!(!sess.timed_slots().is_empty());

        let _ = sess.toggle_loop_pick();
        let beat = BeatPick {
            bar_number: 2,
            pass_num: 1,
            beat: 1,
            beats_in_bar: 4,
            start_t: 2.0,
            end_t: 2.5,
        };
        let (_, range) = sess.pick_beat(beat);
        assert!(range.is_none());
        let (_, range2) = sess.pick_beat(BeatPick {
            bar_number: 3,
            pass_num: 1,
            beat: 4,
            beats_in_bar: 4,
            start_t: 5.5,
            end_t: 6.0,
        });
        assert_eq!(range2, Some((2.0, 6.0)));

        let gp_path = tmp_path("replace_empty.gp");
        write_minimal_gp_fixture(&gp_path);
        let _ = sess.load_for_song(
            TabsLoadRequest {
                song_slug: "no-tab-song",
                tab_path: Some(gp_path.clone()),
                mtime_secs: Some(1),
                tabs_cfg: &cfg,
                preset_part_pref: None,
                force_reload: false,
                duration_s: 16.0,
            },
            true,
        );
        assert!(sess.has_score());
        assert!(sess.has_real_score());
        let _ = fs::remove_file(&gp_path);
    }

    #[test]
    fn tab_loop_pick_state_machine_normalizes_reverse_and_same_beat_picks() {
        let mut sess = TabsSession::new();
        assert_eq!(sess.loop_pick(), TabLoopPick::Idle);
        let ui_idle = sess.loop_pick_ui_state(false);
        assert_eq!(ui_idle.label, "Pick Loop");
        assert!(!ui_idle.pick_mode);

        let _ = sess.toggle_loop_pick();
        assert_eq!(sess.loop_pick(), TabLoopPick::PickStart);
        assert!(sess.loop_pick_ui_state(false).pick_mode);

        let beat_a = BeatPick {
            bar_number: 4,
            pass_num: 1,
            beat: 3,
            beats_in_bar: 4,
            start_t: 10.0,
            end_t: 10.5,
        };
        let beat_b = BeatPick {
            bar_number: 2,
            pass_num: 1,
            beat: 1,
            beats_in_bar: 4,
            start_t: 4.0,
            end_t: 4.5,
        };
        let (_, r1) = sess.pick_beat(beat_a);
        assert!(r1.is_none());
        assert_eq!(
            sess.loop_pick_ui_state(false).pending_range,
            Some((10.0, 10.5))
        );

        // Clicking an earlier beat normalizes (lo, hi).
        let (_, r2) = sess.pick_beat(beat_b);
        assert_eq!(r2, Some((4.0, 10.5)));
        assert_eq!(sess.loop_pick(), TabLoopPick::Idle);

        // Cancel returns to Idle cleanly.
        let _ = sess.toggle_loop_pick();
        assert!(sess.cancel_loop_pick().refresh_tab_loop_widgets);
        assert_eq!(sess.loop_pick(), TabLoopPick::Idle);
    }

    #[test]
    fn record_playhead_mapping_and_pll_smoothing_converge_and_snap() {
        assert!((map_record_playhead(12.0, 0.5, 2.0) - 12.0).abs() < 1e-9);
        assert!((map_record_playhead(12.0, 3.5, 2.0) - 13.5).abs() < 1e-9);

        let mut pll = TabPlayheadSmoother::default();
        pll.snap(10.0, 1.0);
        // First frame primes frame clock with dt = 0.
        let p0 = pll.step(1_000_000, 10.01, 1.0);
        assert!((p0 - 10.0).abs() < 1e-6);
        // Error beyond snap threshold snaps immediately.
        let ps = pll.step(1_016_000, 11.0, 1.0);
        assert!((ps - 11.0).abs() < 1e-6);
        // Small error slews smoothly toward target.
        let p1 = pll.step(1_032_000, 11.08, 1.0);
        assert!(p1 > 11.0 && p1 < 11.08);

        assert!((clamp_playhead_pos(25.0, 60.0, Some((10.0, 20.0)), false) - 19.995).abs() < 1e-6);
        assert!((clamp_playhead_pos(5.0, 60.0, Some((10.0, 20.0)), true) - 5.0).abs() < 1e-6);
    }

    #[test]
    fn test_slice_slots_for_window() {
        let mk = |idx, s, e| PlaybackSlot {
            slot_idx: idx,
            measure_idx: idx,
            bar_number: (idx + 1) as i32,
            pass_num: 1,
            beat_quarters: 4.0,
            nominal_duration: 2.0,
            start_time: s,
            end_time: e,
        };
        let slots = vec![
            mk(0, 0.0, 2.0),
            mk(1, 2.0, 4.0),
            mk(2, 4.0, 6.0),
            mk(3, 6.0, 8.0),
        ];
        let sliced = slice_slots_for_window(&slots, 2.0, 6.0);
        assert_eq!(sliced.len(), 2);
        assert_eq!(sliced[0].slot_idx, 0);
        assert_eq!(sliced[0].bar_number, 2);
        assert_eq!(sliced[1].slot_idx, 1);
        assert_eq!(sliced[1].bar_number, 3);
    }

    #[test]
    fn tabs_session_retune_play_cache_transpose_and_record_slice_uses_zero_transpose() {
        use crate::gp_parser::{RetuneNoteStatus, TabBeat, TabMeasure, TabNote};
        let mut sess = TabsSession::new();
        let part = TabPart {
            index: 0,
            name: "Bass".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 4,
            tuning_midi: vec![43, 38, 33, 28],
            tuning_labels: vec!["G", "D", "A", "E"]
                .into_iter()
                .map(String::from)
                .collect(),
            measures: vec![TabMeasure {
                index: 0,
                bar_number: 1,
                time_num: 4,
                time_den: 4,
                tempo_bpm: 120.0,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: String::new(),
                beats: vec![TabBeat {
                    start_frac: 0.0,
                    dur_quarters: 1.0,
                    rest: false,
                    notes: vec![TabNote {
                        string: 3,
                        fret: Some(0),
                        midi: Some(28),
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
                    }],
                    palm_mute: false,
                    text: String::new(),
                }],
            }],
        };
        // Setting global instrument tuning before any score loads is valid and returns default plan.
        let pre_plan = sess.set_instrument_tuning(Some(PartRetuneCfg {
            tuning_midi: vec![43, 38, 33, 26],
            fold_octaves: false,
        }));
        assert_eq!(pre_plan, TabsUpdatePlan::default());
        assert_eq!(
            sess.instrument_tuning().map(|c| c.tuning_midi.as_slice()),
            Some(&[43, 38, 33, 26][..])
        );

        let score = TabScore {
            title: "Retune".to_string(),
            artist: "Test".to_string(),
            parts: vec![part],
            bar_count: 1,
            source_path: String::new(),
        };
        // Loading a real score automatically retunes to the active global instrument tuning.
        sess.score = Some(score);
        sess.is_synthetic = false;
        sess.base_slots = gp_parser::build_playback_slots(sess.score.as_ref().unwrap());
        sess.timed_slots = gp_parser::compute_slot_timings(&sess.base_slots, &[], 0.0);
        sess.part_idx = 0;
        sess.refresh_play_retune_cache();

        assert!(sess.is_retune_active());
        assert_eq!(
            sess.original_fretted_tuning_midi(),
            Some(&[43, 38, 33, 28][..])
        );
        assert_eq!(sess.effective_tuning_midi(), Some(&[43, 38, 33, 26][..]));
        // E1 (28) on Drop D (26) -> fret 2.
        assert_eq!(
            sess.active_part().unwrap().measures[0].beats[0].notes[0].fret,
            Some(2)
        );
        let ptr_before = Rc::as_ptr(&sess.active_part_rc().unwrap());

        // Setting identical instrument tuning is a no-op and preserves cache.
        assert_eq!(
            sess.set_instrument_tuning(Some(PartRetuneCfg {
                tuning_midi: vec![43, 38, 33, 26],
                fold_octaves: false,
            })),
            TabsUpdatePlan::default()
        );
        assert_eq!(Rc::as_ptr(&sess.active_part_rc().unwrap()), ptr_before);

        // Transpose -2 re-solves Play mode (E1 - 2 = D1 -> fret 0), while Record slice stays at transpose 0 (fret 2).
        let tplan = sess.set_transpose(-2);
        assert!(tplan.refresh_play_canvas_data);
        assert_eq!(
            sess.active_part().unwrap().measures[0].beats[0].notes[0].fret,
            Some(0)
        );
        let rec_slice = sess.record_window_slice(0.0, 4.0).expect("record slice");
        assert_eq!(rec_slice.part.measures[0].beats[0].notes[0].fret, Some(2));

        // Matching original .gp tuning yields active_retune_cfg() == None even with fold_octaves=true.
        let rplan = sess.set_instrument_tuning(Some(PartRetuneCfg {
            tuning_midi: vec![43, 38, 33, 28],
            fold_octaves: true,
        }));
        assert!(rplan.refresh_play_canvas_data);
        assert!(rplan.refresh_record_canvas);
        assert!(!sess.is_retune_active());
        assert_eq!(sess.effective_tuning_midi(), Some(&[43, 38, 33, 28][..]));
        assert_eq!(
            sess.active_part().unwrap().measures[0].beats[0].notes[0].fret,
            Some(0)
        );

        // Persists across clear() and does not activate on synthetic scores.
        let _ = sess.set_instrument_tuning(Some(PartRetuneCfg {
            tuning_midi: vec![43, 38, 33, 26],
            fold_octaves: false,
        }));
        let _ = sess.clear(None, None);
        assert_eq!(
            sess.instrument_tuning().map(|c| c.tuning_midi.as_slice()),
            Some(&[43, 38, 33, 26][..])
        );
        let _ = sess.load_empty_for_song(
            "empty",
            "Empty",
            10.0,
            120.0,
            "bass",
            &TabsCfg {
                file: String::new(),
                offset: 0.0,
                unroll_repeats: false,
                default_part: None,
                sync_anchors: Vec::new(),
                songsterr_url: String::new(),
            },
            false,
            true,
        );
        assert_eq!(sess.original_fretted_tuning_midi(), None);
        assert_eq!(sess.active_retune_cfg(), None);
    }

    #[test]
    fn resolves_preferred_part_for_detected_instrument_respecting_preset_override() {
        let mk_part = |index: usize, name: &str, tuning: &[i32]| TabPart {
            index,
            name: name.to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: tuning.len(),
            tuning_midi: tuning.to_vec(),
            tuning_labels: Vec::new(),
            measures: Vec::new(),
        };
        let parts = vec![
            mk_part(0, "Lead Guitar", &[64, 59, 55, 50, 45, 38]),
            mk_part(1, "Bass", &[43, 38, 33, 28]),
        ];
        assert_eq!(
            resolve_preferred_part_idx_for_instrument(&parts, None, "bass", Some(0)),
            1
        );
        assert_eq!(
            resolve_preferred_part_idx_for_instrument(&parts, None, "guitar", Some(1)),
            0
        );
        // Per-Preset preferred Part always wins.
        assert_eq!(
            resolve_preferred_part_idx_for_instrument(&parts, Some(1), "guitar", Some(0)),
            1
        );
    }
}
