//! Practice Routines CRUD (`☰ Practice ▾` → `Routines` tab), shared `30px`
//! Top Dock (Routine & Playlist modes), Playlist queue popover, Session Summary
//! overlay, and playback/EOF/chime/auto-pause integration.

use super::*;
use crate::audio_io::{AudioPlayback, PlaybackProfile};
use crate::practice_routine::{
    ActiveSession, AutoPauseReason, PlaylistEffect, PlaylistStore, PracticeRoutine,
    PracticeSessionManager, PresetOverride, QuickQueueOutcome, ResolvedTarget, RoutineEffect,
    RoutineItem, RoutineItemPatch, RoutineItemTarget, RoutineStore, RoutineSummary,
    RoutineTargetResolver, SongCatalogResolver, build_adhoc_routine,
    synthesize_routine_chime_stereo_f32,
};
use crate::repertoire::RepertoireQueueSeed;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

pub(super) const DOCK_SECONDARY_MIN_WIDTH: i32 = 720;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RoutineAdderTab {
    Songs,
    Loops,
    Licks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DockMode {
    Hidden,
    Routine,
    Playlist,
}

pub(super) const DURATION_PRESETS: &[(Option<u32>, &str)] = &[
    (None, "Off"),
    (Some(60), "1m"),
    (Some(120), "2m"),
    (Some(180), "3m"),
    (Some(300), "5m"),
    (Some(600), "10m"),
];

/// Parse a compact custom duration input (`""`/`"off"`/`"open"`/`"0"` → `Some(None)`,
/// `"MM:SS"` or bare minutes `"M"` or `"SSs"` → `Some(Some(secs))`, invalid → `None`).
pub(super) fn parse_duration_mmss(input: &str) -> Option<Option<u32>> {
    let trimmed = input.trim().to_ascii_lowercase();
    if trimmed.is_empty() || matches!(trimmed.as_str(), "off" | "open" | "0" | "0:00") {
        return Some(None);
    }
    if let Some((m_str, s_str)) = trimmed.split_once(':') {
        let mins: u32 = m_str.trim().parse().ok()?;
        let secs: u32 = s_str.trim().parse().ok()?;
        if secs >= 60 {
            return None;
        }
        let total = mins.checked_mul(60)?.checked_add(secs)?;
        return if total == 0 {
            Some(None)
        } else {
            Some(Some(total))
        };
    }
    if let Some(s_str) = trimmed.strip_suffix('s') {
        let secs: u32 = s_str.trim().parse().ok()?;
        return if secs == 0 {
            Some(None)
        } else {
            Some(Some(secs))
        };
    }
    if let Some(m_str) = trimmed.strip_suffix('m') {
        let mins: u32 = m_str.trim().parse().ok()?;
        let total = mins.checked_mul(60)?;
        return if total == 0 {
            Some(None)
        } else {
            Some(Some(total))
        };
    }
    let mins: u32 = trimmed.parse().ok()?;
    let total = mins.checked_mul(60)?;
    if total == 0 {
        Some(None)
    } else {
        Some(Some(total))
    }
}

pub(super) fn duration_chip_label(target_s: Option<u32>) -> String {
    if let Some((_, label)) = DURATION_PRESETS.iter().find(|(d, _)| *d == target_s) {
        return (*label).to_string();
    }
    match target_s {
        Some(secs) => format_secs_mmss(secs as u64),
        None => "Off".to_string(),
    }
}

pub(super) fn next_duration_preset(current: Option<u32>) -> Option<u32> {
    let pos = DURATION_PRESETS
        .iter()
        .position(|(d, _)| *d == current)
        .unwrap_or(0);
    DURATION_PRESETS[(pos + 1) % DURATION_PRESETS.len()].0
}

pub(super) fn resolve_commit_name(raw: &str, current: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == current.trim() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn resolve_commit_note(raw: &str, current: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed == current.trim() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn resolve_commit_duration(raw: &str, current: Option<u32>) -> Option<Option<u32>> {
    let parsed = parse_duration_mmss(raw)?;
    if parsed == current {
        None
    } else {
        Some(parsed)
    }
}

pub(super) fn dock_show_secondary_text(card_width: i32) -> bool {
    card_width >= DOCK_SECONDARY_MIN_WIDTH
}

#[cfg(test)]
pub(super) fn format_routine_header_label(active: Option<(usize, usize)>) -> String {
    match active {
        Some((idx, total)) if total > 0 => format!("☰ {}/{} ▾", idx + 1, total),
        _ => "☰ Practice ▾".to_string(),
    }
}

pub(super) fn format_routine_timer(elapsed_s: f64, target_s: Option<u32>, due: bool) -> String {
    let e_str = format_secs_mmss(elapsed_s.max(0.0).floor() as u64);
    match target_s {
        Some(t) if due => format!("{e_str}/{} Done", format_secs_mmss(t as u64)),
        Some(t) => format!("{e_str}/{}", format_secs_mmss(t as u64)),
        None => format!("{e_str} · Open"),
    }
}

pub(super) fn format_secs_mmss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(super) fn format_routine_meta(items: &[RoutineItem]) -> String {
    let total_s: u32 = items.iter().filter_map(|i| i.target_duration_s).sum();
    let count = items.len();
    let word = if count == 1 { "item" } else { "items" };
    if total_s > 0 {
        let mins = (total_s as f64 / 60.0).ceil() as u64;
        format!("Timed · {mins}m · {count} {word}")
    } else {
        format!("Untimed · {count} {word}")
    }
}

pub(super) fn should_handle_dock_alt_nav(
    has_song: bool,
    dock_active: bool,
    rec_open: bool,
    editable_focus: bool,
) -> bool {
    has_song && dock_active && !rec_open && !editable_focus
}

pub(super) fn playlist_next_title(
    song_slugs: &[String],
    current_idx: usize,
    loop_all: bool,
    title_of: impl Fn(&str) -> String,
) -> Option<String> {
    if song_slugs.is_empty() {
        return None;
    }
    let next_idx = if current_idx + 1 < song_slugs.len() {
        Some(current_idx + 1)
    } else if loop_all {
        Some(0)
    } else {
        None
    };
    next_idx.map(|i| title_of(&song_slugs[i]))
}

pub(super) fn format_summary_stats(summary: &RoutineSummary) -> String {
    let total_secs = summary.total_real_s.max(0.0).floor() as u64;
    format!(
        "Real time {}  ·  Completed: {}/{}  ·  Skipped: {}",
        format_secs_mmss(total_secs),
        summary.completed,
        summary.total,
        summary.skipped
    )
}

/// GTK widget handles for Practice Routines, Top Dock, Playlist Queue popover,
/// and Session Summary overlay — stored on [`UiShell::widgets`] outside `RefCell<App>`.
#[derive(Default)]
pub(super) struct RoutinesWidgets {
    // Routines pane widgets
    pub(super) pane: Option<gtk4::Box>,
    pub(super) error_lbl: Option<Label>,
    pub(super) rows_box: Option<gtk4::Box>,
    pub(super) new_name_entry: Option<Entry>,
    pub(super) adder_list_box: Option<gtk4::Box>,
    // Top Dock widgets (30px shared bar)
    pub(super) dock_box: Option<gtk4::Box>,
    pub(super) dock_prev_btn: Option<Button>,
    pub(super) dock_center_btn: Option<Button>,
    pub(super) dock_pos_lbl: Option<Label>,
    pub(super) dock_title_lbl: Option<Label>,
    pub(super) dock_secondary_lbl: Option<Label>,
    pub(super) dock_timer_lbl: Option<Label>,
    pub(super) dock_missing_rm_btn: Option<Button>,
    pub(super) dock_save_btn: Option<Button>,
    pub(super) dock_pause_btn: Option<Button>,
    pub(super) dock_pause_icon: Option<kit::IconView>,
    pub(super) dock_auto_next_btn: Option<Button>,
    pub(super) dock_loop_all_btn: Option<Button>,
    pub(super) dock_next_btn: Option<Button>,
    pub(super) dock_stop_btn: Option<Button>,
    // Playlist tracks popover
    pub(super) queue_popover: Option<gtk4::Box>,
    pub(super) queue_title_lbl: Option<Label>,
    pub(super) queue_rows_box: Option<gtk4::Box>,
    // Session Summary overlay
    pub(super) summary_overlay: Option<gtk4::Box>,
    pub(super) summary_title_lbl: Option<Label>,
    pub(super) summary_stats_lbl: Option<Label>,
    pub(super) summary_loops_box: Option<gtk4::Box>,
    pub(super) summary_error_lbl: Option<Label>,
    pub(super) summary_save_btn: Option<Button>,
}

pub(super) use crate::app_state::apply_out_of_band_navigation;

pub(super) struct RoutinesUiState {
    pub(super) routines_path: PathBuf,
    pub(super) playlists_path: PathBuf,
    pub(super) routine_store: RoutineStore,
    pub(super) playlist_store: PlaylistStore,
    pub(super) last_routine_id: String,
    pub(super) routine_cue_chime: bool,
    pub(super) expanded_routine_id: Option<String>,
    pub(super) adder_open_for_id: Option<String>,
    pub(super) adder_tab: RoutineAdderTab,
    pub(super) adder_query: String,
    pub(super) new_routine_draft: String,
    pub(super) error_msg: Option<String>,
    pub(super) notice_msg: Option<String>,
    pub(super) last_eof_seq: u64,
    pub(super) last_tick_instant: Option<Instant>,
    pub(super) summary: Option<RoutineSummary>,
    pub(super) adhoc_to_save: Option<PracticeRoutine>,
    pub(super) suppress_oob_depth: u32,
}

impl RoutinesUiState {
    pub(super) fn new(last_routine_id: String, routine_cue_chime: bool) -> Self {
        let routines_path = crate::util::routines_file_path();
        let playlists_path = crate::util::playlists_file_path();
        let mut errors = Vec::new();
        let routine_store = match RoutineStore::load(&routines_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("routines load failed: {e}");
                errors.push(e);
                RoutineStore::default()
            }
        };
        let playlist_store = match PlaylistStore::load(&playlists_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("playlists load failed: {e}");
                errors.push(e);
                PlaylistStore::default()
            }
        };
        Self {
            routines_path,
            playlists_path,
            routine_store,
            playlist_store,
            last_routine_id,
            routine_cue_chime,
            expanded_routine_id: None,
            adder_open_for_id: None,
            adder_tab: RoutineAdderTab::Songs,
            adder_query: String::new(),
            new_routine_draft: String::new(),
            error_msg: if errors.is_empty() {
                None
            } else {
                Some(errors.join(" · "))
            },
            notice_msg: None,
            last_eof_seq: 0,
            last_tick_instant: None,
            summary: None,
            adhoc_to_save: None,
            suppress_oob_depth: 0,
        }
    }

    pub(super) fn dock_mode(session_mgr: &PracticeSessionManager) -> DockMode {
        match session_mgr.active() {
            ActiveSession::Routine(_) => DockMode::Routine,
            ActiveSession::Playlist(p) if !p.is_stopped() => DockMode::Playlist,
            _ => DockMode::Hidden,
        }
    }

    pub(super) fn active_routine_progress(
        session_mgr: &PracticeSessionManager,
    ) -> Option<(usize, usize, bool)> {
        match session_mgr.active() {
            ActiveSession::Routine(r) => {
                let total = r.items().len();
                if total == 0 {
                    None
                } else {
                    Some((r.current_idx(), total, r.current_due()))
                }
            }
            _ => None,
        }
    }
}

pub(super) fn persist_routines(state: &mut RoutinesUiState) -> bool {
    match state.routine_store.save(&state.routines_path) {
        Ok(()) => {
            state.error_msg = None;
            true
        }
        Err(e) => {
            eprintln!("routines save failed: {e}");
            state.error_msg = Some(e);
            false
        }
    }
}

pub(super) fn persist_playlists(state: &mut RoutinesUiState) -> bool {
    match state.playlist_store.save(&state.playlists_path) {
        Ok(()) => {
            state.error_msg = None;
            true
        }
        Err(e) => {
            eprintln!("playlists save failed: {e}");
            state.error_msg = Some(e);
            false
        }
    }
}

fn resolve_lick_target(
    licks: &crate::lick_library::LickCatalog,
    lick_id: &str,
) -> Option<ResolvedTarget> {
    licks.licks.iter().find(|l| l.id == lick_id).map(|l| {
        if l.file.trim().is_empty() {
            ResolvedTarget::Missing {
                fallback_title: l.title.clone(),
            }
        } else {
            ResolvedTarget::Found {
                title: l.title.clone(),
                subtitle: l
                    .instrument
                    .map(|i| i.label().to_string())
                    .unwrap_or_default(),
                duration_s: (l.duration_s > 0.0).then_some(l.duration_s),
                default_preset_hint: l.preset_uuid.clone(),
            }
        }
    })
}

fn resolve_routine_target(
    a: &App,
    target: &RoutineItemTarget,
    fallback: Option<&str>,
) -> ResolvedTarget {
    let all_presets = BiasLibrary::global().list_presets();
    let lick_fn = |id: &str| resolve_lick_target(a.core.licks.catalog(), id);
    let resolver =
        SongCatalogResolver::new(&a.core.catalog, &all_presets).with_lick_resolver(&lick_fn);
    resolver.resolve(target, fallback)
}

fn target_display_title(a: &App, target: &RoutineItemTarget, fallback: Option<&str>) -> String {
    match resolve_routine_target(a, target, fallback) {
        ResolvedTarget::Found { title, .. } => title,
        ResolvedTarget::Missing { fallback_title } => fallback_title,
    }
}

fn count_missing_items(a: &App, items: &[RoutineItem]) -> usize {
    let all_presets = BiasLibrary::global().list_presets();
    let lick_fn = |id: &str| resolve_lick_target(a.core.licks.catalog(), id);
    let resolver =
        SongCatalogResolver::new(&a.core.catalog, &all_presets).with_lick_resolver(&lick_fn);
    items
        .iter()
        .filter(|i| {
            matches!(
                resolver.resolve(&i.target, i.fallback_title.as_deref()),
                ResolvedTarget::Missing { .. }
            )
        })
        .count()
}

fn routine_item_from_seed(a: &App, seed: RepertoireQueueSeed) -> RoutineItem {
    match seed {
        RepertoireQueueSeed::Song { song_slug } => {
            let title = a
                .core
                .catalog
                .list_repertoire_songs()
                .into_iter()
                .find(|s| s.slug == song_slug)
                .map(|s| s.title)
                .unwrap_or_else(|| song_slug.clone());
            RoutineItem::new(RoutineItemTarget::song(song_slug)).with_fallback_title(Some(title))
        }
        RepertoireQueueSeed::Loop { song_slug, loop_id } => {
            let songs = a.core.catalog.list_repertoire_songs();
            let fallback = songs
                .iter()
                .find(|s| s.slug == song_slug)
                .and_then(|s| {
                    s.loops
                        .iter()
                        .find(|l| l.id == loop_id)
                        .map(|l| format!("{} — {}", s.title, l.label))
                })
                .unwrap_or_else(|| format!("{song_slug} / {loop_id}"));
            RoutineItem::new(RoutineItemTarget::loop_target(song_slug, loop_id, false))
                .with_fallback_title(Some(fallback))
        }
    }
}

mod dock;
mod pane;
mod session;

pub(super) use dock::*;
pub(super) use pane::*;
pub(super) use session::*;

#[cfg(test)]
mod tests;
