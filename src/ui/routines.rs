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

pub(super) struct RoutinesUiState {
    pub(super) routines_path: PathBuf,
    pub(super) playlists_path: PathBuf,
    pub(super) routine_store: RoutineStore,
    pub(super) playlist_store: PlaylistStore,
    pub(super) session_mgr: PracticeSessionManager,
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
            session_mgr: PracticeSessionManager::new(),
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
            pane: None,
            error_lbl: None,
            rows_box: None,
            new_name_entry: None,
            adder_list_box: None,
            dock_box: None,
            dock_prev_btn: None,
            dock_center_btn: None,
            dock_pos_lbl: None,
            dock_title_lbl: None,
            dock_secondary_lbl: None,
            dock_timer_lbl: None,
            dock_missing_rm_btn: None,
            dock_save_btn: None,
            dock_pause_btn: None,
            dock_pause_icon: None,
            dock_auto_next_btn: None,
            dock_loop_all_btn: None,
            dock_next_btn: None,
            dock_stop_btn: None,
            queue_popover: None,
            queue_title_lbl: None,
            queue_rows_box: None,
            summary_overlay: None,
            summary_title_lbl: None,
            summary_stats_lbl: None,
            summary_loops_box: None,
            summary_error_lbl: None,
            summary_save_btn: None,
        }
    }

    pub(super) fn dock_mode(&self) -> DockMode {
        match self.session_mgr.active() {
            ActiveSession::Routine(_) => DockMode::Routine,
            ActiveSession::Playlist(p) if !p.is_stopped() => DockMode::Playlist,
            _ => DockMode::Hidden,
        }
    }

    pub(super) fn active_routine_progress(&self) -> Option<(usize, usize, bool)> {
        match self.session_mgr.active() {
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
    let lick_fn = |id: &str| resolve_lick_target(&a.licks.catalog, id);
    let resolver = SongCatalogResolver::new(&a.catalog, &all_presets).with_lick_resolver(&lick_fn);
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
    let lick_fn = |id: &str| resolve_lick_target(&a.licks.catalog, id);
    let resolver = SongCatalogResolver::new(&a.catalog, &all_presets).with_lick_resolver(&lick_fn);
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
                .catalog
                .list_repertoire_songs()
                .into_iter()
                .find(|s| s.slug == song_slug)
                .map(|s| s.title)
                .unwrap_or_else(|| song_slug.clone());
            RoutineItem::new(RoutineItemTarget::song(song_slug)).with_fallback_title(Some(title))
        }
        RepertoireQueueSeed::Loop { song_slug, loop_id } => {
            let songs = a.catalog.list_repertoire_songs();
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

// ---------------------------------------------------------------------------
// Public cross-ticket integration hooks (#112 Repertoire & out-of-band loads)
// ---------------------------------------------------------------------------

pub(super) fn quick_queue_repertoire_seed(app: &Rc<RefCell<App>>, seed: RepertoireQueueSeed) {
    {
        let mut a = app.borrow_mut();
        let item = routine_item_from_seed(&a, seed);
        let last_id = a.routines.last_routine_id.clone();
        let outcome = {
            let App { routines, .. } = &mut *a;
            routines
                .session_mgr
                .quick_queue_item(&mut routines.routine_store, &last_id, item)
        };
        let target_id = match outcome {
            QuickQueueOutcome::AppendedToActiveSession { routine_id }
            | QuickQueueOutcome::AppendedToStoredRoutine { routine_id } => routine_id,
        };
        a.routines.last_routine_id = target_id;
        persist_routines(&mut a.routines);
    }
    schedule_prefs_save(app, false);
    refresh_top_dock(&app.borrow());
    refresh_practice_hub_btn(&app.borrow());
    rebuild_routines_pane(app);
}

pub(super) fn start_quick_queue_from_repertoire(
    app: &Rc<RefCell<App>>,
    seeds: Vec<RepertoireQueueSeed>,
) {
    if seeds.is_empty() {
        return;
    }
    let effects = {
        let mut a = app.borrow_mut();
        let items: Vec<RoutineItem> = seeds
            .into_iter()
            .map(|s| routine_item_from_seed(&a, s))
            .collect();
        let routine = build_adhoc_routine("Repertoire Queue", items);
        let all_presets = BiasLibrary::global().list_presets();
        let chime = a.routines.routine_cue_chime;
        a.routines.summary = None;
        a.routines.adhoc_to_save = Some(routine.clone());
        a.routines.last_tick_instant = Some(Instant::now());
        let _ = a.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        let App {
            catalog,
            licks,
            routines,
            ..
        } = &mut *a;
        let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
        let resolver = SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
        routines
            .session_mgr
            .start_routine(&routine, true, chime, &resolver)
    };
    apply_routine_effects(app, effects);
    {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
    }
}

/// Returns `true` when an out-of-band navigation target points at the active
/// Routine item itself (so jumping to it must NOT auto-pause the Routine).
pub(super) fn navigation_matches_routine_item(
    item: &RoutineItem,
    target_song_slug: &str,
    target_loop_id: Option<&str>,
) -> bool {
    match &item.target {
        RoutineItemTarget::Song { song_slug } => {
            song_slug == target_song_slug && target_loop_id.is_none()
        }
        RoutineItemTarget::Loop {
            song_slug, loop_id, ..
        } => song_slug == target_song_slug && target_loop_id == Some(loop_id.as_str()),
        RoutineItemTarget::Lick { .. } => false,
    }
}

/// Pure state transition for out-of-band Song/Loop navigation.
///
/// - Stops an active Playlist unconditionally.
/// - Auto-pauses an active Practice Routine only when navigating outside its active item.
pub(super) fn apply_out_of_band_navigation(
    session_mgr: &mut PracticeSessionManager,
    target_song_slug: &str,
    target_loop_id: Option<&str>,
) -> (bool, bool) {
    match session_mgr.active_mut() {
        ActiveSession::Playlist(p) if !p.is_stopped() => {
            let _ = p.on_out_of_band_song_load();
            (true, true)
        }
        ActiveSession::Routine(r) => {
            let matches_current = r.current_item().is_some_and(|item| {
                navigation_matches_routine_item(item, target_song_slug, target_loop_id)
            });
            if matches_current {
                (false, false)
            } else {
                r.set_auto_pause(AutoPauseReason::OutOfBandSong, true);
                (true, false)
            }
        }
        _ => (false, false),
    }
}

pub(super) fn notify_out_of_band_navigation(
    app: &Rc<RefCell<App>>,
    target_song_slug: &str,
    target_loop_id: Option<&str>,
) {
    let changed = {
        let mut a = app.borrow_mut();
        if a.routines.suppress_oob_depth > 0 {
            return;
        }
        let (changed, close_queue) = apply_out_of_band_navigation(
            &mut a.routines.session_mgr,
            target_song_slug,
            target_loop_id,
        );
        if close_queue {
            let _ = a.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        }
        changed
    };
    if changed {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
        if let Some(ref qp) = a.routines.queue_popover {
            qp.set_visible(false);
        }
    }
}

pub(super) fn set_routine_auto_pause(
    app: &Rc<RefCell<App>>,
    reason: AutoPauseReason,
    active: bool,
) {
    let changed = {
        let mut a = app.borrow_mut();
        if let ActiveSession::Routine(r) = a.routines.session_mgr.active_mut() {
            r.set_auto_pause(reason, active);
            true
        } else {
            false
        }
    };
    if changed {
        refresh_top_dock(&app.borrow());
    }
}

// ---------------------------------------------------------------------------
// Playback timer polling (EOF rising edge + routine timer tick)
// ---------------------------------------------------------------------------

pub(super) fn poll_routines_and_playlists(app: &Rc<RefCell<App>>, eof_seq: u64) {
    let (routine_effects, playlist_effects, should_refresh_dock) = {
        let mut a = app.borrow_mut();
        let now = Instant::now();
        let dt_s = a
            .routines
            .last_tick_instant
            .map(|prev| now.duration_since(prev).as_secs_f64().clamp(0.0, 2.0))
            .unwrap_or(0.0);
        a.routines.last_tick_instant = Some(now);

        let eof_changed = eof_seq != a.routines.last_eof_seq;
        a.routines.last_eof_seq = eof_seq;

        let all_presets = BiasLibrary::global().list_presets();
        let App {
            catalog, routines, ..
        } = &mut *a;
        let resolver = SongCatalogResolver::new(catalog, &all_presets);

        match routines.session_mgr.active_mut() {
            ActiveSession::Routine(r) => {
                let effs = r.tick(dt_s);
                (effs, Vec::new(), true)
            }
            ActiveSession::Playlist(p) if eof_changed && !p.is_stopped() => {
                let effs = p.on_song_eof(eof_seq, &resolver);
                (Vec::new(), effs, true)
            }
            _ => (Vec::new(), Vec::new(), false),
        }
    };
    if !routine_effects.is_empty() {
        apply_routine_effects(app, routine_effects);
    }
    if !playlist_effects.is_empty() {
        apply_playlist_effects(app, playlist_effects);
    }
    if should_refresh_dock {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
    }
}

fn play_routine_chime(playback: Arc<dyn AudioPlayback>, metronome_volume: i32) {
    let pcm = synthesize_routine_chime_stereo_f32(crate::audio_io::SAMPLE_RATE, metronome_volume);
    if pcm.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        match playback.open_playback(crate::audio_io::CHUNK_FRAMES, PlaybackProfile::Standard) {
            Ok(mut stream) => {
                if let Err(e) = stream.write_frames(&pcm) {
                    eprintln!("routine chime write failed: {e}");
                }
                stream.finish();
            }
            Err(e) => {
                eprintln!("routine chime open failed: {e}");
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Effect execution for Practice Routines & Playlists
// ---------------------------------------------------------------------------

fn apply_routine_effects(app: &Rc<RefCell<App>>, effects: Vec<RoutineEffect>) {
    for eff in effects {
        match eff {
            RoutineEffect::LoadItemPaused {
                target,
                preset_override,
                start_ramp: _,
            } => {
                load_routine_item_paused(app, &target, preset_override.as_ref());
            }
            RoutineEffect::PlayCueChime => {
                let (playback, vol, enabled) = {
                    let a = app.borrow();
                    (
                        a.practice_audio_io.clone() as Arc<dyn AudioPlayback>,
                        a.metronome_volume,
                        a.routines.routine_cue_chime,
                    )
                };
                if enabled {
                    play_routine_chime(playback, vol);
                }
            }
            RoutineEffect::Finished(summary) => {
                show_session_summary(app, summary);
            }
            RoutineEffect::Stopped(opt_summary) => {
                if let Some(summary) = opt_summary {
                    show_session_summary(app, summary);
                }
            }
            RoutineEffect::Notice(msg) => {
                eprintln!("routine: {msg}");
                app.borrow_mut().routines.notice_msg = Some(msg);
            }
        }
    }
}

pub(super) fn apply_playlist_effects(app: &Rc<RefCell<App>>, effects: Vec<PlaylistEffect>) {
    for eff in effects {
        match eff {
            PlaylistEffect::LoadSongAndPlay {
                song_slug,
                preserve_audio_mix,
                reset_transpose,
                reset_speed,
                disable_looper,
            } => {
                load_playlist_song_and_play(
                    app,
                    &song_slug,
                    preserve_audio_mix,
                    reset_transpose,
                    reset_speed,
                    disable_looper,
                );
            }
            PlaylistEffect::Stop => {
                let _ = app
                    .borrow_mut()
                    .dropdowns
                    .close_overlay(OverlayId::PlaylistQueue);
                if let Some(ref qp) = app.borrow().routines.queue_popover {
                    qp.set_visible(false);
                }
            }
            PlaylistEffect::Notice(msg) => {
                eprintln!("playlist: {msg}");
                app.borrow_mut().routines.notice_msg = Some(msg);
            }
        }
    }
}

fn load_routine_item_paused(
    app: &Rc<RefCell<App>>,
    target: &RoutineItemTarget,
    preset_override: Option<&PresetOverride>,
) {
    app.borrow_mut().routines.suppress_oob_depth += 1;
    // Stop active Count-In before transitioning.
    app.borrow_mut().play_metro.cancel_count_in();
    match target {
        RoutineItemTarget::Song { song_slug } => {
            load_song_with_optional_override(app, song_slug, preset_override);
            set_looper_enabled(app, false);
            if app.borrow().pb().playing {
                let _ = dispatch_playback(
                    app,
                    PlaybackIntent::TogglePlay {
                        practice_popover_open: false,
                    },
                );
            }
            seek_to(app, 0.0, true);
        }
        RoutineItemTarget::Loop {
            song_slug,
            loop_id,
            start_ramp: _,
        } => {
            load_song_with_optional_override(app, song_slug, preset_override);
            set_looper_enabled(app, true);
            select_saved_loop(app, loop_id);
            if app.borrow().pb().playing {
                let _ = dispatch_playback(
                    app,
                    PlaybackIntent::TogglePlay {
                        practice_popover_open: false,
                    },
                );
            }
        }
        RoutineItemTarget::Lick { lick_id } => {
            let lick = app
                .borrow()
                .licks
                .catalog
                .licks
                .iter()
                .find(|l| l.id == *lick_id)
                .cloned();
            if let Some(l) = lick {
                enter_lick_mode(app, &l);
                if app.borrow().pb().playing {
                    let _ = dispatch_playback(
                        app,
                        PlaybackIntent::TogglePlay {
                            practice_popover_open: false,
                        },
                    );
                }
            } else {
                eprintln!("routine: missing lick id {lick_id}");
            }
        }
    }
    let mut a = app.borrow_mut();
    a.routines.suppress_oob_depth = a.routines.suppress_oob_depth.saturating_sub(1);
}

pub(super) fn load_song_with_optional_override(
    app: &Rc<RefCell<App>>,
    slug: &str,
    preset_override: Option<&PresetOverride>,
) {
    let plan = {
        let mut a = app.borrow_mut();
        let was_in_lick_mode = a.licks.in_lick_mode();
        if was_in_lick_mode {
            clear_lick_mode_state(&mut a);
        }
        // When no override is specified and this Song is already active (and not
        // exiting Lick Mode), keep the current Preset/Preset Set to avoid a
        // redundant MIDI PC.
        if preset_override.is_none()
            && !was_in_lick_mode
            && a.setup_session.song().map(|s| s.slug.as_str()) == Some(slug)
        {
            return;
        }
        let all_presets = BiasLibrary::global().list_presets();
        let override_preset = match preset_override {
            Some(PresetOverride::Preset(uuid)) => {
                all_presets.iter().find(|p| p.uuid == *uuid).cloned()
            }
            _ => None,
        };
        let override_set_id = match preset_override {
            Some(PresetOverride::PresetSet(id)) => Some(id.clone()),
            _ => None,
        };
        let keep_standalone = if preset_override.is_none() {
            match a.setup_session.active_setup() {
                ActiveSetup::StandalonePreset { uuid, .. }
                    if !uuid.is_empty()
                        && a.catalog
                            .preset_linked_songs(uuid)
                            .iter()
                            .any(|s| s == slug) =>
                {
                    all_presets.iter().find(|p| p.uuid == *uuid).cloned()
                }
                _ => None,
            }
        } else {
            None
        };
        let last_preset_set_id = match a.setup_session.active_setup() {
            ActiveSetup::PresetSet { set, .. } => Some(set.id.clone()),
            _ => None,
        };
        a.run_setup_transition(|session, catalog| {
            if let Some(preset) = override_preset {
                session.select_standalone_preset(catalog, &all_presets, slug, preset, |uuid| {
                    BiasLibrary::global().resolve_bias_scene(uuid)
                })
            } else if let Some(set_id) = override_set_id {
                let target_set = catalog
                    .load_song_by_slug(slug, &all_presets, session.timeline_inst())
                    .and_then(|s| s.preset_sets.into_iter().find(|ps| ps.id == set_id));
                if let Some(ps) = target_set {
                    let bank = ps
                        .member_uuids
                        .first()
                        .and_then(|u| all_presets.iter().find(|p| p.uuid == *u))
                        .map(|p| p.bank.clone())
                        .unwrap_or_default();
                    session.select_preset_set(catalog, &all_presets, slug, ps, bank, |uuid| {
                        BiasLibrary::global().resolve_bias_scene(uuid)
                    })
                } else {
                    session.select_no_preset(catalog, &all_presets, slug)
                }
            } else if let Some(preset) = keep_standalone {
                session.select_standalone_preset(catalog, &all_presets, slug, preset, |uuid| {
                    BiasLibrary::global().resolve_bias_scene(uuid)
                })
            } else {
                // Restore the Song's default or last-used Preset Set / linked Preset.
                let song_info =
                    catalog.load_song_by_slug(slug, &all_presets, session.timeline_inst());
                if let Some(song) = song_info {
                    let preferred_set = last_preset_set_id
                        .as_deref()
                        .and_then(|id| song.preset_sets.iter().find(|ps| ps.id == id))
                        .or_else(|| song.preset_sets.first())
                        .cloned();
                    if let Some(ps) = preferred_set {
                        let bank = ps
                            .member_uuids
                            .first()
                            .and_then(|u| all_presets.iter().find(|p| p.uuid == *u))
                            .map(|p| p.bank.clone())
                            .unwrap_or_default();
                        session.select_preset_set(catalog, &all_presets, slug, ps, bank, |uuid| {
                            BiasLibrary::global().resolve_bias_scene(uuid)
                        })
                    } else if let Some(linked_preset) = song
                        .linked
                        .get(session.timeline_inst())
                        .first()
                        .or_else(|| song.linked.get(&song.default_inst).first())
                        .cloned()
                    {
                        session.select_standalone_preset(
                            catalog,
                            &all_presets,
                            slug,
                            linked_preset,
                            |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
                        )
                    } else {
                        session.select_no_preset(catalog, &all_presets, slug)
                    }
                } else {
                    session.select_no_preset(catalog, &all_presets, slug)
                }
            }
        })
    };
    if plan.song_loaded.is_some() {
        execute_setup_plan(app, plan);
    }
}

fn load_playlist_song_and_play(
    app: &Rc<RefCell<App>>,
    slug: &str,
    preserve_audio_mix: bool,
    reset_transpose: bool,
    reset_speed: bool,
    disable_looper: bool,
) {
    let prev_mode = app.borrow().pb().mix_mode.clone();
    app.borrow_mut().routines.suppress_oob_depth += 1;
    load_song_by_slug_into_app(app, slug);
    if disable_looper {
        set_looper_enabled(app, false);
    }
    if reset_transpose {
        set_transpose(app, crate::mpv::DEFAULT_TRANSPOSE);
    }
    if reset_speed {
        let _ = dispatch_playback(
            app,
            PlaybackIntent::SetLoopSpeed {
                speed: 1.0,
                source: SpeedChangeSource::Reset,
            },
        );
    }
    if preserve_audio_mix && !prev_mode.is_empty() {
        let has_mode = app
            .borrow()
            .setup_session
            .song()
            .is_some_and(|s| s.tracks.contains_key(&prev_mode));
        let mode = if has_mode {
            prev_mode
        } else {
            "Full".to_string()
        };
        let _ = dispatch_playback(app, PlaybackIntent::SetAudioMix { mix_mode: mode });
    }
    seek_to(app, 0.0, true);
    if !app.borrow().pb().playing {
        let _ = dispatch_playback(
            app,
            PlaybackIntent::TogglePlay {
                practice_popover_open: false,
            },
        );
    }
    let mut a = app.borrow_mut();
    a.routines.suppress_oob_depth = a.routines.suppress_oob_depth.saturating_sub(1);
    rebuild_playlist_queue_popover(app);
}

// ---------------------------------------------------------------------------
// Dock & Session Actions
// ---------------------------------------------------------------------------

pub(super) fn start_routine_by_id(app: &Rc<RefCell<App>>, routine_id: &str) {
    let effects = {
        let mut a = app.borrow_mut();
        let Some(routine) = a.routines.routine_store.get(routine_id).cloned() else {
            return;
        };
        let all_presets = BiasLibrary::global().list_presets();
        let chime = a.routines.routine_cue_chime;
        a.routines.last_routine_id = routine.id.clone();
        a.routines.summary = None;
        a.routines.adhoc_to_save = None;
        a.routines.last_tick_instant = Some(Instant::now());
        let _ = a.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        let App {
            catalog,
            licks,
            routines,
            ..
        } = &mut *a;
        let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
        let resolver = SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
        routines
            .session_mgr
            .start_routine(&routine, false, chime, &resolver)
    };
    schedule_prefs_save(app, false);
    set_toolbar_dropdown_open(app, OverlayId::PracticeHub, false);
    apply_routine_effects(app, effects);
    let a = app.borrow();
    refresh_top_dock(&a);
    refresh_practice_hub_btn(&a);
}

pub(super) fn start_playlist_by_id(app: &Rc<RefCell<App>>, playlist_id: &str, start_idx: usize) {
    let effects = {
        let mut a = app.borrow_mut();
        let Some(pl) = a.routines.playlist_store.get(playlist_id).cloned() else {
            return;
        };
        let all_presets = BiasLibrary::global().list_presets();
        a.routines.summary = None;
        a.routines.adhoc_to_save = None;
        let _ = a.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        let App {
            catalog, routines, ..
        } = &mut *a;
        let resolver = SongCatalogResolver::new(catalog, &all_presets);
        routines
            .session_mgr
            .start_playlist(&pl, start_idx, &resolver)
    };
    set_songs_open(app, false);
    apply_playlist_effects(app, effects);
    {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
    }
    rebuild_playlist_queue_popover(app);
}

pub(super) fn dock_prev(app: &Rc<RefCell<App>>) {
    let (re, pe) = {
        let mut a = app.borrow_mut();
        let all_presets = BiasLibrary::global().list_presets();
        let App {
            catalog,
            licks,
            routines,
            ..
        } = &mut *a;
        let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
        let resolver = SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
        match routines.session_mgr.active_mut() {
            ActiveSession::Routine(r) => (r.prev(&resolver), Vec::new()),
            ActiveSession::Playlist(p) => (Vec::new(), p.advance(-1, &resolver)),
            ActiveSession::None => (Vec::new(), Vec::new()),
        }
    };
    apply_routine_effects(app, re);
    apply_playlist_effects(app, pe);
    refresh_top_dock(&app.borrow());
    refresh_practice_hub_btn(&app.borrow());
}

pub(super) fn dock_next(app: &Rc<RefCell<App>>) {
    let (re, pe) = {
        let mut a = app.borrow_mut();
        let all_presets = BiasLibrary::global().list_presets();
        let App {
            catalog,
            licks,
            routines,
            ..
        } = &mut *a;
        let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
        let resolver = SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
        match routines.session_mgr.active_mut() {
            ActiveSession::Routine(r) => (r.next(&resolver), Vec::new()),
            ActiveSession::Playlist(p) => (Vec::new(), p.advance(1, &resolver)),
            ActiveSession::None => (Vec::new(), Vec::new()),
        }
    };
    apply_routine_effects(app, re);
    apply_playlist_effects(app, pe);
    refresh_top_dock(&app.borrow());
    refresh_practice_hub_btn(&app.borrow());
}

pub(super) fn dock_toggle_pause(app: &Rc<RefCell<App>>) {
    let changed = {
        let mut a = app.borrow_mut();
        if let ActiveSession::Routine(r) = a.routines.session_mgr.active_mut() {
            r.toggle_pause();
            true
        } else {
            false
        }
    };
    if changed {
        refresh_top_dock(&app.borrow());
    }
}

pub(super) fn dock_stop(app: &Rc<RefCell<App>>) {
    let summary = {
        let mut a = app.borrow_mut();
        let _ = a.dropdowns.close_overlay(OverlayId::PlaylistQueue);
        a.routines.last_tick_instant = None;
        a.routines.session_mgr.stop_current()
    };
    if let Some(ref qp) = app.borrow().routines.queue_popover {
        qp.set_visible(false);
    }
    if let Some(s) = summary {
        show_session_summary(app, s);
    }
    let a = app.borrow();
    refresh_top_dock(&a);
    refresh_practice_hub_btn(&a);
}

pub(super) fn position_playlist_queue_popover(a: &App) {
    let Some(ref qp) = a.routines.queue_popover else {
        return;
    };
    let top_y = match (&a.shell_ui.top_dock, &a.card_overlay) {
        (Some(dock), Some(ov)) if dock.is_visible() => dock
            .compute_point(ov, &Point::new(0.0, dock.height() as f32))
            .map(|pt| (pt.y() as f64 + 6.0).round() as i32)
            .unwrap_or(44)
            .max(4),
        _ => 44,
    };
    if qp.margin_top() != top_y {
        qp.set_margin_top(top_y);
    }
}

pub(super) fn set_playlist_queue_open(app: &Rc<RefCell<App>>, open: bool) {
    let is_pl = matches!(
        app.borrow().routines.session_mgr.active(),
        ActiveSession::Playlist(p) if !p.is_stopped()
    );
    let actual = open && is_pl;
    let plan = {
        let mut a = app.borrow_mut();
        if actual {
            let ctx = dropdown_context(&a);
            a.dropdowns.open_overlay(OverlayId::PlaylistQueue, ctx)
        } else {
            a.dropdowns.close_overlay(OverlayId::PlaylistQueue)
        }
    };
    execute_dropdown_plan(app, plan);
    if actual {
        rebuild_playlist_queue_popover(app);
    }
    let a = app.borrow();
    if actual {
        position_playlist_queue_popover(&a);
    }
    if let Some(ref qp) = a.routines.queue_popover {
        qp.set_visible(actual);
    }
}

fn try_save_adhoc_summary(state: &mut RoutinesUiState) -> Result<(), String> {
    let Some(adhoc) = state.adhoc_to_save.clone() else {
        return Ok(());
    };
    let saved = state.routine_store.save_adhoc_routine(&adhoc);
    if persist_routines(state) {
        state.adhoc_to_save = None;
        state.last_routine_id = saved.id;
        Ok(())
    } else {
        state.routine_store.delete(&saved.id);
        let msg = state
            .error_msg
            .clone()
            .unwrap_or_else(|| "Failed to save routine".to_string());
        Err(msg)
    }
}

pub(super) fn dismiss_session_summary(app: &Rc<RefCell<App>>) {
    let plan = app
        .borrow_mut()
        .dropdowns
        .close_overlay(OverlayId::SessionSummary);
    execute_dropdown_plan(app, plan);
    let mut a = app.borrow_mut();
    a.routines.summary = None;
    a.routines.adhoc_to_save = None;
    if let Some(ref lbl) = a.routines.summary_error_lbl {
        lbl.set_text("");
        lbl.set_visible(false);
    }
    if let Some(ref ov) = a.routines.summary_overlay {
        ov.set_visible(false);
    }
}

fn show_session_summary(app: &Rc<RefCell<App>>, summary: RoutineSummary) {
    let plan = {
        let mut a = app.borrow_mut();
        let ctx = dropdown_context(&a);
        a.dropdowns.open_overlay(OverlayId::SessionSummary, ctx)
    };
    execute_dropdown_plan(app, plan);
    let (ov, title_lbl, stats_lbl, loops_box, err_lbl, save_btn) = {
        let mut a = app.borrow_mut();
        a.routines.summary = Some(summary.clone());
        (
            a.routines.summary_overlay.clone(),
            a.routines.summary_title_lbl.clone(),
            a.routines.summary_stats_lbl.clone(),
            a.routines.summary_loops_box.clone(),
            a.routines.summary_error_lbl.clone(),
            a.routines.summary_save_btn.clone(),
        )
    };
    if let Some(lbl) = title_lbl {
        lbl.set_label(&format!("Session Summary — {}", summary.routine_name));
    }
    if let Some(lbl) = stats_lbl {
        lbl.set_label(&format_summary_stats(&summary));
    }
    if let Some(lbl) = err_lbl {
        lbl.set_text("");
        lbl.set_visible(false);
    }
    if let Some(btn) = save_btn {
        let can_save = app.borrow().routines.adhoc_to_save.is_some() && summary.is_adhoc;
        btn.set_visible(can_save);
    }
    if let Some(lb) = loops_box {
        clear_box(&lb);
        if summary.practiced_loops.is_empty() {
            let empty = Label::new(Some("No Loops practiced in this session."));
            kit::add_class(&empty, kit::UiClass::TextMuted);
            kit::add_class(&empty, kit::UiClass::TextBody);
            lb.append(&empty);
        } else {
            for pl in &summary.practiced_loops {
                let row = gtk4::Box::new(Orientation::Horizontal, 6);
                let l = Label::builder()
                    .label(format!("{} — {}", pl.song_title, pl.loop_label))
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                kit::add_class(&l, kit::UiClass::TextBody);
                row.append(&l);
                lb.append(&row);
            }
        }
    }
    if let Some(o) = ov {
        o.set_visible(true);
    }
}

// ---------------------------------------------------------------------------
// Top Dock (30px shared bar), Playlist Queue Popover & Session Summary widgets
// ---------------------------------------------------------------------------

pub(super) fn build_top_dock(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let dock = gtk4::Box::new(Orientation::Horizontal, 6);
    kit::add_class(&dock, kit::UiClass::Banner);
    dock.set_visible(false);

    let prev_ib = kit::icon_btn(
        crate::icons::UiIcon::Prev,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Previous item",
            shortcut: Some("Alt+Left"),
            body: None,
        },
        &ctx,
    );
    prev_ib.button.set_focusable(false);
    prev_ib.button.set_focus_on_click(false);
    let app_p = app.clone();
    prev_ib.button.connect_clicked(move |_| dock_prev(&app_p));

    let center_btn = Button::new();
    kit::add_class(&center_btn, kit::UiClass::BtnGhost);
    center_btn.set_hexpand(true);
    center_btn.set_focusable(false);
    center_btn.set_focus_on_click(false);
    let center_inner = gtk4::Box::new(Orientation::Horizontal, 6);
    let pos_lbl = Label::new(Some(""));
    kit::add_class(&pos_lbl, kit::UiClass::TextMono);
    let title_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextBody);
    let secondary_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&secondary_lbl, kit::UiClass::TextBody);
    kit::add_class(&secondary_lbl, kit::UiClass::TextMuted);
    center_inner.append(&pos_lbl);
    center_inner.append(&title_lbl);
    center_inner.append(&secondary_lbl);
    center_btn.set_child(Some(&center_inner));
    let app_cb = app.clone();
    center_btn.connect_clicked(move |_| {
        let (mode, open) = {
            let a = app_cb.borrow();
            (
                a.routines.dock_mode(),
                a.dropdowns.is_open(OverlayId::PlaylistQueue),
            )
        };
        match mode {
            DockMode::Playlist => {
                set_playlist_queue_open(&app_cb, !open);
            }
            DockMode::Routine => {
                let effects = {
                    let mut a = app_cb.borrow_mut();
                    let all_presets = BiasLibrary::global().list_presets();
                    let App {
                        catalog,
                        licks,
                        routines,
                        ..
                    } = &mut *a;
                    let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
                    let resolver = SongCatalogResolver::new(catalog, &all_presets)
                        .with_lick_resolver(&lick_fn);
                    if let ActiveSession::Routine(r) = routines.session_mgr.active_mut()
                        && r.auto_pause_reasons()
                            .contains(&AutoPauseReason::OutOfBandSong)
                    {
                        r.snap_back_to_current(&resolver)
                    } else {
                        Vec::new()
                    }
                };
                if !effects.is_empty() {
                    apply_routine_effects(&app_cb, effects);
                    let a = app_cb.borrow();
                    refresh_top_dock(&a);
                    refresh_practice_hub_btn(&a);
                }
            }
            DockMode::Hidden => {}
        }
    });

    let timer_lbl = Label::new(Some(""));
    kit::add_class(&timer_lbl, kit::UiClass::Chip);

    let missing_rm_btn = kit::action_btn(
        "Remove",
        None,
        kit::ButtonVariant::Ghost,
        Some(kit::HelpSpec {
            title: "Remove missing item",
            shortcut: None,
            body: Some("Drop this missing item from the active Routine."),
        }),
        &ctx,
    );
    missing_rm_btn.set_focusable(false);
    missing_rm_btn.set_focus_on_click(false);
    missing_rm_btn.set_visible(false);
    let app_mrm = app.clone();
    missing_rm_btn.connect_clicked(move |_| {
        let effects = {
            let mut a = app_mrm.borrow_mut();
            let all_presets = BiasLibrary::global().list_presets();
            let App {
                catalog,
                licks,
                routines,
                ..
            } = &mut *a;
            let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
            let resolver =
                SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
            let effs = if let ActiveSession::Routine(r) = routines.session_mgr.active_mut() {
                r.remove_current_missing(&mut routines.routine_store, &resolver)
            } else {
                Vec::new()
            };
            persist_routines(routines);
            effs
        };
        if !effects.is_empty() {
            apply_routine_effects(&app_mrm, effects);
        }
        let a = app_mrm.borrow();
        refresh_top_dock(&a);
        refresh_practice_hub_btn(&a);
        drop(a);
        rebuild_routines_pane(&app_mrm);
    });

    let save_btn = kit::action_btn(
        "Save",
        None,
        kit::ButtonVariant::Primary,
        Some(kit::HelpSpec {
            title: "Save Routine",
            shortcut: None,
            body: Some("Keep this ad-hoc queue as a named Practice Routine."),
        }),
        &ctx,
    );
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    save_btn.set_visible(false);
    let app_ds = app.clone();
    save_btn.connect_clicked(move |_| {
        let saved_ok = {
            let mut a = app_ds.borrow_mut();
            let adhoc = match a.routines.session_mgr.active() {
                ActiveSession::Routine(r) if r.is_adhoc() => Some(PracticeRoutine {
                    id: r.routine_id().to_string(),
                    name: r.routine_name().to_string(),
                    items: r.items().to_vec(),
                }),
                _ => None,
            };
            if let Some(routine) = adhoc {
                let saved = a.routines.routine_store.save_adhoc_routine(&routine);
                if persist_routines(&mut a.routines) {
                    if let ActiveSession::Routine(r) = a.routines.session_mgr.active_mut() {
                        let _ = r.save_adhoc_to_store(&mut RoutineStore::default());
                    }
                    a.routines.adhoc_to_save = None;
                    a.routines.last_routine_id = saved.id;
                    true
                } else {
                    a.routines.routine_store.delete(&saved.id);
                    false
                }
            } else {
                false
            }
        };
        if saved_ok {
            schedule_prefs_save(&app_ds, false);
        }
        refresh_top_dock(&app_ds.borrow());
        rebuild_routines_pane(&app_ds);
    });

    let pause_ib = kit::icon_btn(
        crate::icons::UiIcon::Play { playing: true },
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Pause / Resume",
            shortcut: None,
            body: Some("Pause or resume the active Routine item timer."),
        },
        &ctx,
    );
    pause_ib.button.set_focusable(false);
    pause_ib.button.set_focus_on_click(false);
    let app_pa = app.clone();
    pause_ib
        .button
        .connect_clicked(move |_| dock_toggle_pause(&app_pa));

    let auto_next_btn = kit::action_btn(
        "Auto",
        None,
        kit::ButtonVariant::Pill,
        Some(kit::HelpSpec {
            title: "Auto-Next",
            shortcut: None,
            body: Some("Advance to the next Song when playback ends."),
        }),
        &ctx,
    );
    auto_next_btn.set_focusable(false);
    auto_next_btn.set_focus_on_click(false);
    let app_an = app.clone();
    auto_next_btn.connect_clicked(move |_| {
        {
            let mut a = app_an.borrow_mut();
            if let ActiveSession::Playlist(p) = a.routines.session_mgr.active_mut() {
                p.auto_next = !p.auto_next;
            }
        }
        refresh_top_dock(&app_an.borrow());
    });

    let loop_all_btn = kit::action_btn(
        "Loop",
        None,
        kit::ButtonVariant::Pill,
        Some(kit::HelpSpec {
            title: "Loop All",
            shortcut: None,
            body: Some("Restart the Playlist after its last Song."),
        }),
        &ctx,
    );
    loop_all_btn.set_focusable(false);
    loop_all_btn.set_focus_on_click(false);
    let app_la = app.clone();
    loop_all_btn.connect_clicked(move |_| {
        {
            let mut a = app_la.borrow_mut();
            if let ActiveSession::Playlist(p) = a.routines.session_mgr.active_mut() {
                p.loop_all = !p.loop_all;
            }
        }
        refresh_top_dock(&app_la.borrow());
    });

    let next_ib = kit::icon_btn(
        crate::icons::UiIcon::Next,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Next item",
            shortcut: Some("Alt+Right"),
            body: None,
        },
        &ctx,
    );
    next_ib.button.set_focusable(false);
    next_ib.button.set_focus_on_click(false);
    let app_nx = app.clone();
    next_ib.button.connect_clicked(move |_| dock_next(&app_nx));

    let stop_ib = kit::icon_btn(
        crate::icons::UiIcon::Close,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "End session",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    stop_ib.button.set_focusable(false);
    stop_ib.button.set_focus_on_click(false);
    let app_st = app.clone();
    stop_ib.button.connect_clicked(move |_| dock_stop(&app_st));

    dock.append(&prev_ib.button);
    dock.append(&center_btn);
    dock.append(&timer_lbl);
    dock.append(&missing_rm_btn);
    dock.append(&save_btn);
    dock.append(&pause_ib.button);
    dock.append(&auto_next_btn);
    dock.append(&loop_all_btn);
    dock.append(&next_ib.button);
    dock.append(&stop_ib.button);

    {
        let mut a = app.borrow_mut();
        a.routines.dock_box = Some(dock.clone());
        a.routines.dock_prev_btn = Some(prev_ib.button);
        a.routines.dock_center_btn = Some(center_btn);
        a.routines.dock_pos_lbl = Some(pos_lbl);
        a.routines.dock_title_lbl = Some(title_lbl);
        a.routines.dock_secondary_lbl = Some(secondary_lbl);
        a.routines.dock_timer_lbl = Some(timer_lbl);
        a.routines.dock_missing_rm_btn = Some(missing_rm_btn);
        a.routines.dock_save_btn = Some(save_btn);
        a.routines.dock_pause_btn = Some(pause_ib.button);
        a.routines.dock_pause_icon = Some(pause_ib.icon);
        a.routines.dock_auto_next_btn = Some(auto_next_btn);
        a.routines.dock_loop_all_btn = Some(loop_all_btn);
        a.routines.dock_next_btn = Some(next_ib.button);
        a.routines.dock_stop_btn = Some(stop_ib.button);
    }
    dock
}

pub(super) fn refresh_top_dock(a: &App) {
    let Some(ref dock) = a.routines.dock_box else {
        return;
    };
    let show_sec = dock_show_secondary_text(a.card_width);
    match a.routines.session_mgr.active() {
        ActiveSession::Routine(r) => {
            dock.set_visible(true);
            kit::set_tone(
                dock,
                if r.current_due() {
                    kit::Tone::Warn
                } else {
                    kit::Tone::Neutral
                },
            );
            let total = r.items().len();
            let idx = r.current_idx();
            let cur = r.current_item();
            if let Some(ref lbl) = a.routines.dock_pos_lbl {
                lbl.set_label(&format!("{}/{}", idx + 1, total.max(1)));
            }
            if let Some(ref lbl) = a.routines.dock_title_lbl {
                let t = cur
                    .map(|i| target_display_title(a, &i.target, i.fallback_title.as_deref()))
                    .unwrap_or_default();
                lbl.set_label(&t);
            }
            if let Some(ref lbl) = a.routines.dock_secondary_lbl {
                let note = cur.map(|i| i.note.trim()).unwrap_or("");
                let visible = show_sec && !note.is_empty();
                lbl.set_visible(visible);
                if visible {
                    lbl.set_label(&format!("— {note}"));
                }
            }
            if let Some(ref lbl) = a.routines.dock_timer_lbl {
                lbl.set_visible(true);
                kit::set_tone(
                    lbl,
                    if r.current_missing() {
                        kit::Tone::Danger
                    } else if r.current_due() {
                        kit::Tone::Warn
                    } else {
                        kit::Tone::Accent
                    },
                );
                if r.current_missing() {
                    lbl.set_label("Missing");
                } else {
                    lbl.set_label(&format_routine_timer(
                        r.elapsed_s(),
                        cur.and_then(|i| i.target_duration_s),
                        r.current_due(),
                    ));
                }
            }
            if let Some(ref btn) = a.routines.dock_missing_rm_btn {
                btn.set_visible(r.current_missing());
            }
            if let Some(ref btn) = a.routines.dock_save_btn {
                btn.set_visible(r.is_adhoc());
            }
            if let Some(ref btn) = a.routines.dock_pause_btn {
                btn.set_visible(!r.current_missing());
            }
            if let Some(ref ic) = a.routines.dock_pause_icon {
                ic.set_icon(crate::icons::UiIcon::Play {
                    playing: !r.is_timer_paused(),
                });
            }
            if let Some(ref btn) = a.routines.dock_auto_next_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_loop_all_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_next_btn {
                kit::set_state(btn, kit::UiState::Active, r.current_due());
            }
        }
        ActiveSession::Playlist(p) if !p.is_stopped() => {
            dock.set_visible(true);
            kit::set_tone(dock, kit::Tone::Neutral);
            let slugs = p.song_slugs();
            let total = slugs.len();
            let idx = p.current_idx();
            let song_map: BTreeMap<String, String> = a
                .catalog
                .list_repertoire_songs()
                .into_iter()
                .map(|s| (s.slug, s.title))
                .collect();
            let title_of = |slug: &str| {
                song_map
                    .get(slug)
                    .cloned()
                    .unwrap_or_else(|| slug.to_string())
            };
            if let Some(ref lbl) = a.routines.dock_pos_lbl {
                lbl.set_label(&format!("{}/{}", idx + 1, total.max(1)));
            }
            if let Some(ref lbl) = a.routines.dock_title_lbl {
                lbl.set_label(&title_of(p.current_song_slug().unwrap_or("")));
            }
            if let Some(ref lbl) = a.routines.dock_secondary_lbl {
                let next_t = playlist_next_title(slugs, idx, p.loop_all, title_of);
                let visible = show_sec && next_t.is_some();
                lbl.set_visible(visible);
                if let Some(nt) = next_t {
                    lbl.set_label(&format!("Next: {nt}"));
                }
            }
            if let Some(ref lbl) = a.routines.dock_timer_lbl {
                lbl.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_missing_rm_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_save_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_pause_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_auto_next_btn {
                btn.set_visible(true);
                kit::set_state(btn, kit::UiState::Active, p.auto_next);
            }
            if let Some(ref btn) = a.routines.dock_loop_all_btn {
                btn.set_visible(true);
                kit::set_state(btn, kit::UiState::Active, p.loop_all);
            }
            if let Some(ref btn) = a.routines.dock_next_btn {
                kit::set_state(btn, kit::UiState::Active, false);
            }
        }
        _ => {
            dock.set_visible(false);
            kit::set_tone(dock, kit::Tone::Neutral);
        }
    }
}

pub(super) fn build_playlist_queue_popover(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    let sheet = kit::SheetFrame::new("Playlist Tracks", &rows_box, &ctx);
    sheet.set_max_content_height(260);
    sheet.root.set_halign(Align::Center);
    sheet.root.set_valign(Align::Start);
    sheet.root.set_margin_top(44);
    sheet.root.set_size_request(360, -1);
    sheet.root.set_visible(false);

    let end_btn = kit::action_btn("End Playlist", None, kit::ButtonVariant::Ghost, None, &ctx);
    end_btn.set_focusable(false);
    end_btn.set_focus_on_click(false);
    let app_ep = app.clone();
    end_btn.connect_clicked(move |_| dock_stop(&app_ep));
    sheet.action_slot.append(&end_btn);

    let app_cl = app.clone();
    sheet.set_close_handler(move || set_playlist_queue_open(&app_cl, false));

    let pop = sheet.root;
    let title_lbl = sheet.title_label;
    {
        let mut a = app.borrow_mut();
        a.routines.queue_popover = Some(pop.clone());
        a.routines.queue_title_lbl = Some(title_lbl);
        a.routines.queue_rows_box = Some(rows_box);
    }
    pop
}

pub(super) fn rebuild_playlist_queue_popover(app: &Rc<RefCell<App>>) {
    let ctx = app.borrow().kit_ctx();
    let (title_lbl, rows_box, info) = {
        let a = app.borrow();
        let (Some(tl), Some(rb)) = (
            a.routines.queue_title_lbl.clone(),
            a.routines.queue_rows_box.clone(),
        ) else {
            return;
        };
        let info = match a.routines.session_mgr.active() {
            ActiveSession::Playlist(p) if !p.is_stopped() => Some((
                p.playlist_name().to_string(),
                p.current_idx(),
                p.song_slugs().to_vec(),
            )),
            _ => None,
        };
        (tl, rb, info)
    };
    clear_box(&rows_box);
    let Some((name, cur_idx, slugs)) = info else {
        return;
    };
    title_lbl.set_label(&format!("{name}  {}/{}", cur_idx + 1, slugs.len()));
    let song_map: BTreeMap<String, String> = app
        .borrow()
        .catalog
        .list_repertoire_songs()
        .into_iter()
        .map(|s| (s.slug, s.title))
        .collect();
    for (idx, slug) in slugs.iter().enumerate() {
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        kit::add_class(&row, kit::UiClass::ListRow);
        if idx == cur_idx {
            kit::set_state(&row, kit::UiState::Selected, true);
        }
        let title = song_map
            .get(slug)
            .map(String::as_str)
            .unwrap_or(slug.as_str());
        let lbl = Label::builder()
            .label(format!("{}. {title}", idx + 1))
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&lbl, kit::UiClass::TextBody);
        let btn = kit::action_btn(
            if idx == cur_idx { "Playing" } else { "Play" },
            None,
            kit::ButtonVariant::Pill,
            None,
            &ctx,
        );
        if idx == cur_idx {
            kit::set_state(&btn, kit::UiState::Active, true);
        }
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let app_j = app.clone();
        btn.connect_clicked(move |_| {
            let effs = {
                let mut a = app_j.borrow_mut();
                let all_presets = BiasLibrary::global().list_presets();
                let App {
                    catalog, routines, ..
                } = &mut *a;
                let resolver = SongCatalogResolver::new(catalog, &all_presets);
                if let ActiveSession::Playlist(p) = routines.session_mgr.active_mut() {
                    p.jump_to(idx, &resolver)
                } else {
                    Vec::new()
                }
            };
            apply_playlist_effects(&app_j, effs);
            refresh_top_dock(&app_j.borrow());
            rebuild_playlist_queue_popover(&app_j);
        });
        row.append(&lbl);
        row.append(&btn);
        rows_box.append(&row);
    }
}

pub(super) fn build_session_summary_overlay(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let ov = gtk4::Box::new(Orientation::Vertical, 8);
    kit::add_class(&ov, kit::UiClass::ModalFrame);
    ov.set_halign(Align::Center);
    ov.set_valign(Align::Center);
    ov.set_size_request(380, -1);
    ov.set_visible(false);

    let title_lbl = Label::builder()
        .label("Session Summary")
        .xalign(0.0)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextTitle);
    let stats_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&stats_lbl, kit::UiClass::TextMono);

    let loops_box = gtk4::Box::new(Orientation::Vertical, 4);
    kit::add_class(&loops_box, kit::UiClass::Card);

    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&error_lbl, kit::UiClass::Banner);
    kit::set_tone(&error_lbl, kit::Tone::Danger);
    error_lbl.set_visible(false);

    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    footer.set_halign(Align::End);
    let save_btn = kit::action_btn("Save Routine", None, kit::ButtonVariant::Action, None, &ctx);
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    save_btn.set_visible(false);
    let app_sv = app.clone();
    save_btn.connect_clicked(move |_| {
        let res = {
            let mut a = app_sv.borrow_mut();
            try_save_adhoc_summary(&mut a.routines)
        };
        match res {
            Ok(()) => {
                schedule_prefs_save(&app_sv, false);
                let a = app_sv.borrow();
                if let Some(ref lbl) = a.routines.summary_error_lbl {
                    lbl.set_text("");
                    lbl.set_visible(false);
                }
                if let Some(ref btn) = a.routines.summary_save_btn {
                    btn.set_visible(false);
                }
                drop(a);
                rebuild_routines_pane(&app_sv);
            }
            Err(msg) => {
                let a = app_sv.borrow();
                if let Some(ref lbl) = a.routines.summary_error_lbl {
                    lbl.set_text(&msg);
                    lbl.set_visible(true);
                }
                if let Some(ref btn) = a.routines.summary_save_btn {
                    btn.set_visible(true);
                }
            }
        }
    });

    let done_btn = kit::action_btn("Done", None, kit::ButtonVariant::Primary, None, &ctx);
    done_btn.set_focusable(false);
    done_btn.set_focus_on_click(false);
    let app_dn = app.clone();
    done_btn.connect_clicked(move |_| dismiss_session_summary(&app_dn));

    footer.append(&save_btn);
    footer.append(&done_btn);

    ov.append(&title_lbl);
    ov.append(&stats_lbl);
    ov.append(&loops_box);
    ov.append(&error_lbl);
    ov.append(&footer);

    {
        let mut a = app.borrow_mut();
        a.routines.summary_overlay = Some(ov.clone());
        a.routines.summary_title_lbl = Some(title_lbl);
        a.routines.summary_stats_lbl = Some(stats_lbl);
        a.routines.summary_loops_box = Some(loops_box);
        a.routines.summary_error_lbl = Some(error_lbl);
        a.routines.summary_save_btn = Some(save_btn);
    }
    ov
}

// ---------------------------------------------------------------------------
// Practice Hub -> `Routines` Pane CRUD + SheetFrame push-view item adder
// ---------------------------------------------------------------------------

pub(super) fn build_routines_pane(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let pane = gtk4::Box::new(Orientation::Vertical, 8);
    pane.set_visible(false);

    // Top bar: New routine input + [+] (Cue Chime lives solely in App Settings).
    let top_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let name_entry = Entry::new();
    name_entry.set_placeholder_text(Some("New routine…"));
    kit::add_class(&name_entry, kit::UiClass::Input);
    name_entry.set_hexpand(true);
    let app_chg = app.clone();
    name_entry.connect_changed(move |ent| {
        app_chg.borrow_mut().routines.new_routine_draft = ent.text().to_string();
    });
    let app_act = app.clone();
    name_entry.connect_activate(move |_| create_routine_from_draft(&app_act));

    let add_btn = kit::icon_btn(
        crate::icons::UiIcon::Plus,
        kit::ButtonVariant::Primary,
        kit::HelpSpec {
            title: "Create Routine",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    add_btn.icon.set_active(true);
    add_btn.button.set_size_request(28, 28);
    add_btn.button.set_focusable(false);
    add_btn.button.set_focus_on_click(false);
    let app_ad = app.clone();
    add_btn
        .button
        .connect_clicked(move |_| create_routine_from_draft(&app_ad));

    top_row.append(&name_entry);
    top_row.append(&add_btn.button);
    pane.append(&top_row);

    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&error_lbl, kit::UiClass::Banner);
    kit::set_tone(&error_lbl, kit::Tone::Danger);
    error_lbl.set_visible(false);
    pane.append(&error_lbl);

    // Scroll is owned by the parent SheetFrame (no nested ScrolledWindow).
    let rows_box = gtk4::Box::new(Orientation::Vertical, 6);
    pane.append(&rows_box);

    {
        let mut a = app.borrow_mut();
        a.routines.pane = Some(pane.clone());
        a.routines.error_lbl = Some(error_lbl);
        a.routines.rows_box = Some(rows_box);
        a.routines.new_name_entry = Some(name_entry);
    }
    pane
}

fn create_routine_from_draft(app: &Rc<RefCell<App>>) {
    let name = app.borrow().routines.new_routine_draft.trim().to_string();
    if name.is_empty() {
        return;
    }
    {
        let mut a = app.borrow_mut();
        let id = a.routines.routine_store.create(&name).id.clone();
        a.routines.expanded_routine_id = Some(id.clone());
        a.routines.last_routine_id = id;
        a.routines.new_routine_draft.clear();
        if let Some(ref ent) = a.routines.new_name_entry {
            ent.set_text("");
        }
        persist_routines(&mut a.routines);
    }
    schedule_prefs_save(app, false);
    rebuild_routines_pane(app);
}

fn commit_routine_rename(app: &Rc<RefCell<App>>, routine_id: &str, raw: &str, current: &str) {
    let Some(next_name) = resolve_commit_name(raw, current) else {
        return;
    };
    let changed = {
        let mut a = app.borrow_mut();
        let ok = a.routines.routine_store.rename(routine_id, &next_name);
        if ok {
            persist_routines(&mut a.routines);
        }
        ok
    };
    if changed {
        rebuild_routines_pane(app);
    }
}

fn commit_item_note(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    item_id: &str,
    raw: &str,
    current: &str,
) {
    let Some(next_note) = resolve_commit_note(raw, current) else {
        return;
    };
    let rid = routine_id.to_string();
    let iid = item_id.to_string();
    mutate_routine_and_sync(app, routine_id, move |store| {
        store.update_item(
            &rid,
            &iid,
            RoutineItemPatch {
                target_duration_s: None,
                note: Some(next_note),
                preset_override: None,
                start_ramp: None,
            },
        );
    });
}

fn commit_item_duration(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    item_id: &str,
    raw: &str,
    current: Option<u32>,
) {
    let Some(next_dur) = resolve_commit_duration(raw, current) else {
        return;
    };
    let rid = routine_id.to_string();
    let iid = item_id.to_string();
    mutate_routine_and_sync(app, routine_id, move |store| {
        store.update_item(
            &rid,
            &iid,
            RoutineItemPatch {
                target_duration_s: Some(next_dur),
                note: None,
                preset_override: None,
                start_ramp: None,
            },
        );
    });
}

pub(super) fn rebuild_routines_pane(app: &Rc<RefCell<App>>) {
    let ctx = app.borrow().kit_ctx();
    let (rows_box, error_lbl, routines, expanded_id, err_msg) = {
        let a = app.borrow();
        let Some(rb) = a.routines.rows_box.clone() else {
            return;
        };
        (
            rb,
            a.routines.error_lbl.clone(),
            a.routines.routine_store.all().to_vec(),
            a.routines.expanded_routine_id.clone(),
            a.routines.error_msg.clone(),
        )
    };
    if let Some(lbl) = error_lbl {
        if let Some(m) = err_msg {
            lbl.set_text(&m);
            lbl.set_visible(true);
        } else {
            lbl.set_text("");
            lbl.set_visible(false);
        }
    }
    clear_box(&rows_box);

    if routines.is_empty() {
        let empty = Label::builder()
            .label("No Practice Routines yet — create one above to queue Songs, Loops, and Licks.")
            .xalign(0.5)
            .wrap(true)
            .hexpand(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        rows_box.append(&empty);
        return;
    }

    for rt in &routines {
        let is_expanded = expanded_id.as_deref() == Some(rt.id.as_str());
        let card = gtk4::Box::new(Orientation::Vertical, 6);
        kit::add_class(&card, kit::UiClass::Card);

        // Header row: expand toggle + Start icon button
        let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
        let toggle = Button::new();
        kit::add_class(&toggle, kit::UiClass::BtnGhost);
        toggle.set_hexpand(true);
        toggle.set_focusable(false);
        toggle.set_focus_on_click(false);
        let hi = gtk4::Box::new(Orientation::Vertical, 1);
        let top_h = gtk4::Box::new(Orientation::Horizontal, 6);
        let chev = kit::IconView::new(
            if is_expanded {
                crate::icons::UiIcon::ChevronDown
            } else {
                crate::icons::UiIcon::ChevronRight
            },
            14,
            &ctx.registry,
        );
        let name_lbl = Label::builder()
            .label(&rt.name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&name_lbl, kit::UiClass::TextTitle);
        top_h.append(&chev.area);
        top_h.append(&name_lbl);
        let missing_count = count_missing_items(&app.borrow(), &rt.items);
        if missing_count > 0 {
            let mb = kit::pill_label(
                &format!("{missing_count} missing"),
                kit::Tone::Danger,
                None,
                &ctx,
            );
            top_h.append(&mb);
        }
        let meta_lbl = Label::builder()
            .label(format_routine_meta(&rt.items))
            .xalign(0.0)
            .build();
        kit::add_class(&meta_lbl, kit::UiClass::TextMono);
        hi.append(&top_h);
        hi.append(&meta_lbl);
        toggle.set_child(Some(&hi));
        let app_tg = app.clone();
        let rid_tg = rt.id.clone();
        toggle.connect_clicked(move |_| {
            {
                let mut a = app_tg.borrow_mut();
                if a.routines.expanded_routine_id.as_deref() == Some(rid_tg.as_str()) {
                    a.routines.expanded_routine_id = None;
                } else {
                    a.routines.expanded_routine_id = Some(rid_tg.clone());
                }
            }
            rebuild_routines_pane(&app_tg);
        });

        let start_ib = kit::icon_btn(
            crate::icons::UiIcon::Play { playing: false },
            kit::ButtonVariant::Primary,
            kit::HelpSpec {
                title: "Start Routine",
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        start_ib.icon.set_active(true);
        start_ib.button.set_size_request(28, 28);
        start_ib.button.set_sensitive(!rt.items.is_empty());
        start_ib.button.set_focusable(false);
        start_ib.button.set_focus_on_click(false);
        let app_st = app.clone();
        let rid_st = rt.id.clone();
        start_ib
            .button
            .connect_clicked(move |_| start_routine_by_id(&app_st, &rid_st));

        hdr.append(&toggle);
        hdr.append(&start_ib.button);
        card.append(&hdr);

        if is_expanded {
            let sep = gtk4::Separator::new(Orientation::Horizontal);
            kit::add_class(&sep, kit::UiClass::Divider);
            card.append(&sep);

            let body = gtk4::Box::new(Orientation::Vertical, 6);

            // Inline rename (commits on Enter + blur) + Copy + two-step Delete
            let rename_row = gtk4::Box::new(Orientation::Horizontal, 4);
            let rename_entry = Entry::new();
            kit::add_class(&rename_entry, kit::UiClass::Input);
            rename_entry.set_hexpand(true);
            rename_entry.set_text(&rt.name);
            rename_entry.set_placeholder_text(Some("Routine name…"));
            let app_rn = app.clone();
            let rid_rn = rt.id.clone();
            let cur_rn = rt.name.clone();
            rename_entry.connect_activate(move |ent| {
                commit_routine_rename(&app_rn, &rid_rn, &ent.text(), &cur_rn);
            });
            let rn_focus = EventControllerFocus::new();
            let app_rf = app.clone();
            let rid_rf = rt.id.clone();
            let cur_rf = rt.name.clone();
            let ent_rf = rename_entry.clone();
            rn_focus.connect_leave(move |_| {
                commit_routine_rename(&app_rf, &rid_rf, &ent_rf.text(), &cur_rf);
            });
            rename_entry.add_controller(rn_focus);

            let dup_btn = kit::action_btn(
                "Copy",
                None,
                kit::ButtonVariant::Ghost,
                Some(kit::HelpSpec {
                    title: "Duplicate Routine",
                    shortcut: None,
                    body: None,
                }),
                &ctx,
            );
            dup_btn.set_focusable(false);
            dup_btn.set_focus_on_click(false);
            let app_dp = app.clone();
            let rid_dp = rt.id.clone();
            dup_btn.connect_clicked(move |_| {
                {
                    let mut a = app_dp.borrow_mut();
                    if let Some(copy_id) = a
                        .routines
                        .routine_store
                        .duplicate(&rid_dp)
                        .map(|r| r.id.clone())
                    {
                        a.routines.expanded_routine_id = Some(copy_id);
                        persist_routines(&mut a.routines);
                    }
                }
                rebuild_routines_pane(&app_dp);
            });

            let app_dl = app.clone();
            let rid_dl = rt.id.clone();
            let del_cb = kit::confirm_btn(
                "Delete",
                "Confirm?",
                Some(crate::icons::UiIcon::Trash),
                Some(kit::HelpSpec {
                    title: "Delete Routine",
                    shortcut: None,
                    body: None,
                }),
                &ctx,
                move || {
                    {
                        let mut a = app_dl.borrow_mut();
                        a.routines.routine_store.delete(&rid_dl);
                        if a.routines.expanded_routine_id.as_deref() == Some(rid_dl.as_str()) {
                            a.routines.expanded_routine_id = None;
                        }
                        if a.routines.adder_open_for_id.as_deref() == Some(rid_dl.as_str()) {
                            a.routines.adder_open_for_id = None;
                        }
                        persist_routines(&mut a.routines);
                    }
                    rebuild_routines_pane(&app_dl);
                },
            );
            del_cb.button.set_focusable(false);
            del_cb.button.set_focus_on_click(false);

            rename_row.append(&rename_entry);
            rename_row.append(&dup_btn);
            rename_row.append(&del_cb.button);
            body.append(&rename_row);

            let count = rt.items.len();
            for (idx, item) in rt.items.iter().enumerate() {
                let (title, is_missing) = match resolve_routine_target(
                    &app.borrow(),
                    &item.target,
                    item.fallback_title.as_deref(),
                ) {
                    ResolvedTarget::Found { title, .. } => (title, false),
                    ResolvedTarget::Missing { fallback_title } => (fallback_title, true),
                };
                let irow_wrap = gtk4::Box::new(Orientation::Vertical, 4);
                kit::add_class(&irow_wrap, kit::UiClass::ListRow);

                // Row 1: idx. <ellipsized title> + compact timer pill + inline MM:SS + Up/Down/Close
                let irow = gtk4::Box::new(Orientation::Horizontal, 4);
                let tlbl = Label::builder()
                    .label(format!("{}. {title}", idx + 1))
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                kit::add_class(&tlbl, kit::UiClass::TextBody);
                if is_missing {
                    kit::add_class(&tlbl, kit::UiClass::TextMuted);
                }
                irow.append(&tlbl);

                if is_missing {
                    let mb = kit::pill_label("Missing", kit::Tone::Danger, None, &ctx);
                    irow.append(&mb);
                }

                // Duration quick-preset pill
                let dur_lbl = duration_chip_label(item.target_duration_s);
                let dur_btn = kit::action_btn(
                    &dur_lbl,
                    None,
                    kit::ButtonVariant::Pill,
                    Some(kit::HelpSpec {
                        title: "Item timer",
                        shortcut: None,
                        body: Some("Cycles Off / 1m / 2m / 3m / 5m / 10m."),
                    }),
                    &ctx,
                );
                dur_btn.set_focusable(false);
                dur_btn.set_focus_on_click(false);
                let app_d = app.clone();
                let rid_d = rt.id.clone();
                let iid_d = item.id.clone();
                let cur_d = item.target_duration_s;
                dur_btn.connect_clicked(move |_| {
                    let next_d = next_duration_preset(cur_d);
                    mutate_routine_and_sync(&app_d, &rid_d, |store| {
                        store.update_item(
                            &rid_d,
                            &iid_d,
                            RoutineItemPatch {
                                target_duration_s: Some(next_d),
                                note: None,
                                preset_override: None,
                                start_ramp: None,
                            },
                        );
                    });
                });
                irow.append(&dur_btn);

                // Compact custom MM:SS duration entry (commits on Enter + blur)
                let dur_entry = Entry::new();
                kit::add_class(&dur_entry, kit::UiClass::Input);
                dur_entry.set_width_chars(5);
                dur_entry.set_max_length(6);
                dur_entry.set_placeholder_text(Some("MM:SS"));
                if let Some(secs) = item.target_duration_s {
                    dur_entry.set_text(&format_secs_mmss(secs as u64));
                }
                let app_de = app.clone();
                let rid_de = rt.id.clone();
                let iid_de = item.id.clone();
                let cur_de = item.target_duration_s;
                dur_entry.connect_activate(move |ent| {
                    commit_item_duration(&app_de, &rid_de, &iid_de, &ent.text(), cur_de);
                });
                let de_focus = EventControllerFocus::new();
                let app_df = app.clone();
                let rid_df = rt.id.clone();
                let iid_df = item.id.clone();
                let ent_df = dur_entry.clone();
                de_focus.connect_leave(move |_| {
                    commit_item_duration(&app_df, &rid_df, &iid_df, &ent_df.text(), cur_de);
                });
                dur_entry.add_controller(de_focus);
                irow.append(&dur_entry);

                let up_ib = kit::icon_btn(
                    crate::icons::UiIcon::Up,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Move up",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                up_ib.button.set_sensitive(idx > 0);
                up_ib.button.set_focusable(false);
                up_ib.button.set_focus_on_click(false);
                let app_u = app.clone();
                let rid_u = rt.id.clone();
                up_ib.button.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_u, &rid_u, |store| {
                        store.move_item(&rid_u, idx, -1);
                    });
                });

                let dn_ib = kit::icon_btn(
                    crate::icons::UiIcon::Down,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Move down",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                dn_ib.button.set_sensitive(idx + 1 < count);
                dn_ib.button.set_focusable(false);
                dn_ib.button.set_focus_on_click(false);
                let app_dn = app.clone();
                let rid_dn = rt.id.clone();
                dn_ib.button.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_dn, &rid_dn, |store| {
                        store.move_item(&rid_dn, idx, 1);
                    });
                });

                let rm_ib = kit::icon_btn(
                    crate::icons::UiIcon::Close,
                    kit::ButtonVariant::FlatIcon,
                    kit::HelpSpec {
                        title: "Remove item",
                        shortcut: None,
                        body: None,
                    },
                    &ctx,
                );
                rm_ib.button.set_focusable(false);
                rm_ib.button.set_focus_on_click(false);
                let app_r = app.clone();
                let rid_r = rt.id.clone();
                rm_ib.button.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_r, &rid_r, |store| {
                        store.remove_item(&rid_r, idx);
                    });
                });

                irow.append(&up_ib.button);
                irow.append(&dn_ib.button);
                irow.append(&rm_ib.button);
                irow_wrap.append(&irow);

                // Row 2: Note input (commits on Enter + blur) + Tone override pill.
                // Unwired [Ramp] toggle is intentionally hidden until Speed Ramp lands.
                let meta_row = gtk4::Box::new(Orientation::Horizontal, 4);
                let note_entry = Entry::new();
                kit::add_class(&note_entry, kit::UiClass::Input);
                note_entry.set_hexpand(true);
                note_entry.set_placeholder_text(Some("Note…"));
                note_entry.set_text(&item.note);
                let app_nt = app.clone();
                let rid_nt = rt.id.clone();
                let iid_nt = item.id.clone();
                let cur_nt = item.note.clone();
                note_entry.connect_activate(move |ent| {
                    commit_item_note(&app_nt, &rid_nt, &iid_nt, &ent.text(), &cur_nt);
                });
                let nt_focus = EventControllerFocus::new();
                let app_nf = app.clone();
                let rid_nf = rt.id.clone();
                let iid_nf = item.id.clone();
                let cur_nf = item.note.clone();
                let ent_nf = note_entry.clone();
                nt_focus.connect_leave(move |_| {
                    commit_item_note(&app_nf, &rid_nf, &iid_nf, &ent_nf.text(), &cur_nf);
                });
                note_entry.add_controller(nt_focus);
                meta_row.append(&note_entry);

                let song_slug_opt = match &item.target {
                    RoutineItemTarget::Song { song_slug }
                    | RoutineItemTarget::Loop { song_slug, .. } => Some(song_slug.clone()),
                    RoutineItemTarget::Lick { .. } => None,
                };
                if let Some(ref slug) = song_slug_opt {
                    let (options, cur_label) = {
                        let a = app.borrow();
                        let all_presets = BiasLibrary::global().list_presets();
                        let inst = a.setup_session.timeline_inst().to_string();
                        let mut opts: Vec<(Option<PresetOverride>, String)> =
                            vec![(None, "Tone: Default".to_string())];
                        if let Some(song) = a.catalog.load_song_by_slug(slug, &all_presets, &inst) {
                            for ps in song.preset_sets {
                                opts.push((
                                    Some(PresetOverride::PresetSet(ps.id)),
                                    format!("Set: {}", ps.label),
                                ));
                            }
                            for p in song.linked.get(&inst) {
                                opts.push((
                                    Some(PresetOverride::Preset(p.uuid.clone())),
                                    p.name.clone(),
                                ));
                            }
                        }
                        let cur_lbl = opts
                            .iter()
                            .find(|(o, _)| o.as_ref() == item.preset_override.as_ref())
                            .map(|(_, l)| l.clone())
                            .unwrap_or_else(|| "Tone: Custom".to_string());
                        (opts, cur_lbl)
                    };
                    let ov_btn = kit::action_btn(
                        &cur_label,
                        None,
                        kit::ButtonVariant::Pill,
                        Some(kit::HelpSpec {
                            title: "Tone override",
                            shortcut: None,
                            body: Some("Cycle Preset or Preset Set for this item."),
                        }),
                        &ctx,
                    );
                    ov_btn.set_focusable(false);
                    ov_btn.set_focus_on_click(false);
                    let app_ov = app.clone();
                    let rid_ov = rt.id.clone();
                    let iid_ov = item.id.clone();
                    let cur_ov = item.preset_override.clone();
                    ov_btn.connect_clicked(move |_| {
                        if options.len() <= 1 {
                            return;
                        }
                        let pos = options
                            .iter()
                            .position(|(o, _)| o.as_ref() == cur_ov.as_ref())
                            .unwrap_or(0);
                        let next_ov = options[(pos + 1) % options.len()].0.clone();
                        mutate_routine_and_sync(&app_ov, &rid_ov, |store| {
                            store.update_item(
                                &rid_ov,
                                &iid_ov,
                                RoutineItemPatch {
                                    target_duration_s: None,
                                    note: None,
                                    preset_override: Some(next_ov),
                                    start_ramp: None,
                                },
                            );
                        });
                    });
                    meta_row.append(&ov_btn);
                }

                irow_wrap.append(&meta_row);
                body.append(&irow_wrap);
            }

            // `+ Add Item` opens an in-drawer SheetFrame push-view (zero nested scrollbars).
            let add_item_btn = kit::action_btn(
                "Add Item",
                Some(crate::icons::UiIcon::Plus),
                kit::ButtonVariant::Action,
                None,
                &ctx,
            );
            add_item_btn.set_halign(Align::Start);
            add_item_btn.set_focusable(false);
            add_item_btn.set_focus_on_click(false);
            let app_at = app.clone();
            let rid_at = rt.id.clone();
            let rname_at = rt.name.clone();
            add_item_btn.connect_clicked(move |_| {
                open_routine_item_adder(&app_at, &rid_at, &rname_at);
            });
            body.append(&add_item_btn);

            card.append(&body);
        }
        rows_box.append(&card);
    }
}

pub(super) fn pop_practice_hub_push_views(app: &Rc<RefCell<App>>) {
    let sheet = {
        let mut a = app.borrow_mut();
        a.routines.adder_open_for_id = None;
        a.routines.adder_list_box = None;
        a.licks.hub_sheet.clone()
    };
    if let Some(sh) = sheet {
        while sh.pop_view() {}
    }
}

fn open_routine_item_adder(app: &Rc<RefCell<App>>, routine_id: &str, routine_name: &str) {
    let (tab, query, sheet) = {
        let mut a = app.borrow_mut();
        a.routines.adder_open_for_id = Some(routine_id.to_string());
        a.routines.adder_query.clear();
        (
            a.routines.adder_tab,
            a.routines.adder_query.clone(),
            a.licks.hub_sheet.clone(),
        )
    };
    let Some(sheet) = sheet else {
        return;
    };
    while sheet.pop_view() {}
    let adder_box = build_routine_item_adder(app, routine_id, tab, &query);
    sheet.push_view(routine_name, &adder_box);
}

fn build_routine_item_adder(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    tab: RoutineAdderTab,
    query: &str,
) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let box_ = gtk4::Box::new(Orientation::Vertical, 6);

    let list_box = gtk4::Box::new(Orientation::Vertical, 4);
    let app_seg = app.clone();
    let rid_seg = routine_id.to_string();
    let lb_seg = list_box.clone();
    let seg = kit::segmented_group(
        &[
            (RoutineAdderTab::Songs, "Songs", None),
            (RoutineAdderTab::Loops, "Loops", None),
            (RoutineAdderTab::Licks, "Licks", None),
        ],
        tab,
        &ctx,
        move |next_tab| {
            let q = {
                let mut a = app_seg.borrow_mut();
                a.routines.adder_tab = next_tab;
                a.routines.adder_query.clone()
            };
            populate_routine_adder_list(&app_seg, &lb_seg, &rid_seg, next_tab, &q);
        },
    );
    box_.append(&seg.widget);

    let search = Entry::new();
    search.set_placeholder_text(Some("Filter items to add…"));
    kit::add_class(&search, kit::UiClass::Input);
    search.set_text(query);
    populate_routine_adder_list(app, &list_box, routine_id, tab, query);

    let app_sq = app.clone();
    let rid_sq = routine_id.to_string();
    let lb_c = list_box.clone();
    search.connect_changed(move |ent| {
        let q = ent.text().to_string();
        let active_tab = {
            let mut a = app_sq.borrow_mut();
            a.routines.adder_query = q.clone();
            a.routines.adder_tab
        };
        populate_routine_adder_list(&app_sq, &lb_c, &rid_sq, active_tab, &q);
    });
    box_.append(&search);
    // Flat list inside SheetFrame scroll — zero nested scrollbars.
    box_.append(&list_box);

    app.borrow_mut().routines.adder_list_box = Some(list_box);
    box_
}

fn populate_routine_adder_list(
    app: &Rc<RefCell<App>>,
    container: &gtk4::Box,
    routine_id: &str,
    tab: RoutineAdderTab,
    query: &str,
) {
    clear_box(container);
    let q = query.trim().to_ascii_lowercase();
    let mut count = 0usize;
    match tab {
        RoutineAdderTab::Songs => {
            let songs = app.borrow().catalog.list_repertoire_songs();
            for s in songs {
                if !q.is_empty() && !s.title.to_ascii_lowercase().contains(&q) {
                    continue;
                }
                count += 1;
                let item = RoutineItem::new(RoutineItemTarget::song(s.slug.clone()))
                    .with_fallback_title(Some(s.title.clone()));
                append_adder_row(app, container, routine_id, &s.title, item);
            }
        }
        RoutineAdderTab::Loops => {
            let songs = app.borrow().catalog.list_repertoire_songs();
            for s in songs {
                for l in s.loops {
                    let display = format!("{} — {}", s.title, l.label);
                    if !q.is_empty() && !display.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    count += 1;
                    let item = RoutineItem::new(RoutineItemTarget::loop_target(
                        s.slug.clone(),
                        l.id.clone(),
                        false,
                    ))
                    .with_fallback_title(Some(display.clone()));
                    append_adder_row(app, container, routine_id, &display, item);
                }
            }
        }
        RoutineAdderTab::Licks => {
            let licks = app.borrow().licks.catalog.licks.clone();
            for l in licks {
                if !q.is_empty() && !l.title.to_ascii_lowercase().contains(&q) {
                    continue;
                }
                count += 1;
                let item = RoutineItem::new(RoutineItemTarget::lick(l.id.clone()))
                    .with_fallback_title(Some(l.title.clone()));
                append_adder_row(app, container, routine_id, &l.title, item);
            }
        }
    }
    if count == 0 {
        let lbl = Label::new(Some("No matching items"));
        kit::add_class(&lbl, kit::UiClass::TextMuted);
        kit::add_class(&lbl, kit::UiClass::TextBody);
        container.append(&lbl);
    }
}

fn append_adder_row(
    app: &Rc<RefCell<App>>,
    container: &gtk4::Box,
    routine_id: &str,
    label: &str,
    item: RoutineItem,
) {
    let ctx = app.borrow().kit_ctx();
    let btn = Button::new();
    kit::add_class(&btn, kit::UiClass::BtnCardRow);
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    let row = gtk4::Box::new(Orientation::Horizontal, 6);
    let tl = Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&tl, kit::UiClass::TextBody);
    let plus = kit::IconView::new(crate::icons::UiIcon::Plus, 14, &ctx.registry);
    row.append(&tl);
    row.append(&plus.area);
    btn.set_child(Some(&row));

    let app_a = app.clone();
    let rid_a = routine_id.to_string();
    btn.connect_clicked(move |_| {
        let it = item.clone();
        mutate_routine_and_sync(&app_a, &rid_a, |store| {
            store.add_item(&rid_a, it);
        });
    });
    container.append(&btn);
}

fn mutate_routine_and_sync_state(
    routines: &mut RoutinesUiState,
    routine_id: &str,
    resolver: &dyn RoutineTargetResolver,
    mutate: impl FnOnce(&mut RoutineStore),
) -> Vec<RoutineEffect> {
    mutate(&mut routines.routine_store);
    routines.last_routine_id = routine_id.to_string();
    persist_routines(routines);
    let Some(rt) = routines.routine_store.get(routine_id).cloned() else {
        return Vec::new();
    };
    if let ActiveSession::Routine(session) = routines.session_mgr.active_mut()
        && session.routine_id() == routine_id
    {
        session.sync_from_routine(&rt, resolver)
    } else {
        Vec::new()
    }
}

fn mutate_routine_and_sync(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    mutate: impl FnOnce(&mut RoutineStore),
) {
    let effects = {
        let mut a = app.borrow_mut();
        let all_presets = BiasLibrary::global().list_presets();
        let App {
            catalog,
            licks,
            routines,
            ..
        } = &mut *a;
        let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
        let resolver = SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
        mutate_routine_and_sync_state(routines, routine_id, &resolver, mutate)
    };
    schedule_prefs_save(app, false);
    if !effects.is_empty() {
        apply_routine_effects(app, effects);
    }
    refresh_top_dock(&app.borrow());
    refresh_practice_hub_btn(&app.borrow());
    rebuild_routines_pane(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_secondary_visibility_respects_720px_threshold() {
        assert!(!dock_show_secondary_text(719));
        assert!(dock_show_secondary_text(720));
        assert!(dock_show_secondary_text(960));
    }

    #[test]
    fn header_label_shows_live_progress_when_routine_active() {
        assert_eq!(format_routine_header_label(None), "☰ Practice ▾");
        assert_eq!(format_routine_header_label(Some((1, 4))), "☰ 2/4 ▾");
        assert_eq!(format_routine_header_label(Some((0, 0))), "☰ Practice ▾");
    }

    #[test]
    fn routine_timer_formats_open_counting_and_due() {
        assert_eq!(format_routine_timer(65.4, None, false), "1:05 · Open");
        assert_eq!(format_routine_timer(12.9, Some(120), false), "0:12/2:00");
        assert_eq!(
            format_routine_timer(120.0, Some(120), true),
            "2:00/2:00 Done"
        );
    }

    #[test]
    fn routine_meta_distinguishes_timed_and_untimed() {
        let open_item = RoutineItem::new(RoutineItemTarget::song("s1"));
        assert_eq!(
            format_routine_meta(std::slice::from_ref(&open_item)),
            "Untimed · 1 item"
        );
        let timed = open_item.with_duration(Some(180));
        assert_eq!(format_routine_meta(&[timed]), "Timed · 3m · 1 item");
    }

    #[test]
    fn duration_presets_and_custom_mmss_parser() {
        assert_eq!(
            DURATION_PRESETS,
            &[
                (None, "Off"),
                (Some(60), "1m"),
                (Some(120), "2m"),
                (Some(180), "3m"),
                (Some(300), "5m"),
                (Some(600), "10m"),
            ]
        );
        assert_eq!(parse_duration_mmss(""), Some(None));
        assert_eq!(parse_duration_mmss("off"), Some(None));
        assert_eq!(parse_duration_mmss("0:00"), Some(None));
        assert_eq!(parse_duration_mmss("2:30"), Some(Some(150)));
        assert_eq!(parse_duration_mmss("0:45"), Some(Some(45)));
        assert_eq!(parse_duration_mmss("3"), Some(Some(180)));
        assert_eq!(parse_duration_mmss("90s"), Some(Some(90)));
        assert_eq!(parse_duration_mmss("4m"), Some(Some(240)));
        assert_eq!(parse_duration_mmss("1:60"), None);
        assert_eq!(parse_duration_mmss("abc"), None);
    }

    #[test]
    fn summary_save_failure_preserves_adhoc_to_save() {
        let dir = std::env::temp_dir().join(format!("maple_rt_save_fail_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // Point routines_path at an existing directory so writing fails reliably.
        let mut state = RoutinesUiState::new(String::new(), false);
        state.routines_path = dir.clone();
        state.playlists_path = dir.join("playlists.json");
        let adhoc = build_adhoc_routine(
            "Repertoire Queue",
            vec![RoutineItem::new(RoutineItemTarget::song("s1"))],
        );
        state.adhoc_to_save = Some(adhoc);
        let res = try_save_adhoc_summary(&mut state);
        assert!(res.is_err());
        assert!(state.adhoc_to_save.is_some());
        assert!(state.error_msg.is_some());
        assert!(state.routine_store.all().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mutate_routine_and_sync_updates_last_routine_id_and_returns_effects() {
        struct FoundResolver;
        impl RoutineTargetResolver for FoundResolver {
            fn resolve(
                &self,
                _target: &RoutineItemTarget,
                fallback: Option<&str>,
            ) -> ResolvedTarget {
                ResolvedTarget::Found {
                    title: fallback.unwrap_or("ok").to_string(),
                    subtitle: String::new(),
                    duration_s: None,
                    default_preset_hint: None,
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("maple_rt_sync_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut state = RoutinesUiState::new("other".to_string(), false);
        state.routines_path = dir.join("routines.json");
        state.playlists_path = dir.join("playlists.json");
        let rid = state.routine_store.create("Warmup").id.clone();
        state
            .routine_store
            .add_item(&rid, RoutineItem::new(RoutineItemTarget::song("song-a")));
        let rt = state.routine_store.get(&rid).unwrap().clone();
        let _ = state
            .session_mgr
            .start_routine(&rt, false, false, &FoundResolver);

        // Removing the only item emits a Stopped effect and updates last_routine_id.
        let effects = mutate_routine_and_sync_state(&mut state, &rid, &FoundResolver, |store| {
            store.remove_item(&rid, 0);
        });
        assert_eq!(state.last_routine_id, rid);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, RoutineEffect::Stopped(_))),
            "expected Stopped effect, got {effects:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alt_nav_gating_requires_play_mode_active_dock_no_rec_no_input() {
        assert!(should_handle_dock_alt_nav(true, true, false, false));
        assert!(!should_handle_dock_alt_nav(false, true, false, false));
        assert!(!should_handle_dock_alt_nav(true, false, false, false));
        assert!(!should_handle_dock_alt_nav(true, true, true, false));
        assert!(!should_handle_dock_alt_nav(true, true, false, true));
    }

    #[test]
    fn playlist_next_title_respects_loop_all() {
        let slugs = vec!["a".to_string(), "b".to_string()];
        let map = |s: &str| format!("Song {s}");
        assert_eq!(
            playlist_next_title(&slugs, 0, false, map),
            Some("Song b".to_string())
        );
        assert_eq!(playlist_next_title(&slugs, 1, false, map), None);
        assert_eq!(
            playlist_next_title(&slugs, 1, true, map),
            Some("Song a".to_string())
        );
    }

    #[test]
    fn duration_chip_label_shows_preset_or_mmss() {
        assert_eq!(duration_chip_label(None), "Off");
        assert_eq!(duration_chip_label(Some(60)), "1m");
        assert_eq!(duration_chip_label(Some(300)), "5m");
        assert_eq!(duration_chip_label(Some(150)), "2:30");
        assert_eq!(duration_chip_label(Some(45)), "0:45");
    }

    #[test]
    fn next_duration_preset_cycles_and_wraps() {
        assert_eq!(next_duration_preset(None), Some(60));
        assert_eq!(next_duration_preset(Some(60)), Some(120));
        assert_eq!(next_duration_preset(Some(600)), None);
        assert_eq!(next_duration_preset(Some(150)), Some(60));
    }

    #[test]
    fn resolve_commit_helpers_skip_noop_and_invalid_inputs() {
        assert_eq!(resolve_commit_name("  Warmup  ", "Warmup"), None);
        assert_eq!(resolve_commit_name("   ", "Warmup"), None);
        assert_eq!(
            resolve_commit_name("  Speed Drill ", "Warmup"),
            Some("Speed Drill".to_string())
        );

        assert_eq!(resolve_commit_note("  focus  ", "focus"), None);
        assert_eq!(
            resolve_commit_note("  keep wrist loose ", "focus"),
            Some("keep wrist loose".to_string())
        );
        assert_eq!(resolve_commit_note("", "focus"), Some(String::new()));

        assert_eq!(resolve_commit_duration("2:30", Some(150)), None);
        assert_eq!(resolve_commit_duration("1:60", Some(150)), None);
        assert_eq!(resolve_commit_duration("off", None), None);
        assert_eq!(resolve_commit_duration("2:30", None), Some(Some(150)));
        assert_eq!(resolve_commit_duration("", Some(150)), Some(None));
    }
}
