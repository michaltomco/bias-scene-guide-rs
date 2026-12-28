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
    (None, "Open"),
    (Some(120), "2m"),
    (Some(300), "5m"),
    (Some(600), "10m"),
];

pub(super) fn dock_show_secondary_text(card_width: i32) -> bool {
    card_width >= DOCK_SECONDARY_MIN_WIDTH
}

pub(super) fn format_routine_header_label(active: Option<(usize, usize)>) -> String {
    match active {
        Some((idx, total)) if total > 0 => format!("☰ {}/{} ▾", idx + 1, total),
        _ => "☰ Practice ▾".to_string(),
    }
}

pub(super) fn format_routine_timer(elapsed_s: f64, target_s: Option<u32>, due: bool) -> String {
    let e = elapsed_s.max(0.0).floor() as u64;
    let e_str = format!("{}:{:02}", e / 60, e % 60);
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
        format!("Setlist (no timers) · {count} {word}")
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
    let mins = summary.total_real_s.max(0.0).floor() as u64;
    format!(
        "Real time {}  ·  Completed: {}/{}  ·  Skipped: {}",
        format_secs_mmss(mins),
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
    pub(super) playlist_queue_open: bool,
    pub(super) summary: Option<RoutineSummary>,
    pub(super) adhoc_to_save: Option<PracticeRoutine>,
    pub(super) suppress_oob_depth: u32,
    // Routines pane widgets
    pub(super) pane: Option<gtk4::Box>,
    pub(super) error_lbl: Option<Label>,
    pub(super) rows_box: Option<gtk4::Box>,
    pub(super) chime_chk: Option<CheckButton>,
    pub(super) new_name_entry: Option<Entry>,
    // Top Dock widgets (30px shared bar)
    pub(super) dock_box: Option<gtk4::Box>,
    pub(super) dock_prev_btn: Option<Button>,
    pub(super) dock_center_btn: Option<Button>,
    pub(super) dock_pos_lbl: Option<Label>,
    pub(super) dock_title_lbl: Option<Label>,
    pub(super) dock_secondary_lbl: Option<Label>,
    pub(super) dock_timer_lbl: Option<Label>,
    pub(super) dock_pause_btn: Option<Button>,
    pub(super) dock_auto_next_btn: Option<Button>,
    pub(super) dock_loop_all_btn: Option<Button>,
    pub(super) dock_next_btn: Option<Button>,
    pub(super) dock_stop_btn: Option<Button>,
    // Playlist queue popover
    pub(super) queue_popover: Option<gtk4::Box>,
    pub(super) queue_title_lbl: Option<Label>,
    pub(super) queue_rows_box: Option<gtk4::Box>,
    // Session Summary overlay
    pub(super) summary_overlay: Option<gtk4::Box>,
    pub(super) summary_title_lbl: Option<Label>,
    pub(super) summary_stats_lbl: Option<Label>,
    pub(super) summary_loops_box: Option<gtk4::Box>,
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
            playlist_queue_open: false,
            summary: None,
            adhoc_to_save: None,
            suppress_oob_depth: 0,
            pane: None,
            error_lbl: None,
            rows_box: None,
            chime_chk: None,
            new_name_entry: None,
            dock_box: None,
            dock_prev_btn: None,
            dock_center_btn: None,
            dock_pos_lbl: None,
            dock_title_lbl: None,
            dock_secondary_lbl: None,
            dock_timer_lbl: None,
            dock_pause_btn: None,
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

fn target_display_title(a: &App, target: &RoutineItemTarget, fallback: Option<&str>) -> String {
    let all_presets = BiasLibrary::global().list_presets();
    let lick_fn = |id: &str| resolve_lick_target(&a.licks.catalog, id);
    let resolver = SongCatalogResolver::new(&a.catalog, &all_presets).with_lick_resolver(&lick_fn);
    match resolver.resolve(target, fallback) {
        ResolvedTarget::Found { title, .. } => title,
        ResolvedTarget::Missing { fallback_title } => fallback_title,
    }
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
    let saved_id = {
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
        a.routines.last_routine_id = target_id.clone();
        persist_routines(&mut a.routines);
        target_id
    };
    let _ = saved_id;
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
    let (routine, effects) = {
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
        a.routines.playlist_queue_open = false;
        let effects = {
            let App {
                catalog,
                licks,
                routines,
                ..
            } = &mut *a;
            let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
            let resolver =
                SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
            routines
                .session_mgr
                .start_routine(&routine, true, chime, &resolver)
        };
        (routine, effects)
    };
    let _ = routine;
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
            a.routines.playlist_queue_open = false;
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
                app.borrow_mut().routines.playlist_queue_open = false;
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
            app.borrow().player.pause_at(0.0);
        }
        RoutineItemTarget::Loop {
            song_slug,
            loop_id,
            start_ramp: _,
        } => {
            load_song_with_optional_override(app, song_slug, preset_override);
            set_looper_enabled(app, true);
            select_saved_loop(app, loop_id);
            app.borrow().player.pause();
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
                app.borrow().player.pause();
            } else {
                eprintln!("routine: missing lick id {lick_id}");
            }
        }
    }
    let mut a = app.borrow_mut();
    a.routines.suppress_oob_depth = a.routines.suppress_oob_depth.saturating_sub(1);
}

fn load_song_with_optional_override(
    app: &Rc<RefCell<App>>,
    slug: &str,
    preset_override: Option<&PresetOverride>,
) {
    let plan = {
        let mut a = app.borrow_mut();
        if a.licks.in_lick_mode() {
            clear_lick_mode_state(&mut a);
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
            } else {
                session.select_no_preset(catalog, &all_presets, slug)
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
    let prev_mode = app.borrow().cur_mode.clone();
    app.borrow_mut().routines.suppress_oob_depth += 1;
    load_song_by_slug_into_app(app, slug);
    if disable_looper {
        set_looper_enabled(app, false);
    }
    if reset_transpose {
        set_transpose(app, crate::mpv::DEFAULT_TRANSPOSE);
    }
    if reset_speed {
        let mut a = app.borrow_mut();
        a.loop_speed = 1.0;
        a.player.set_speed(1.0);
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
        app.borrow().player.set_mode(&mode);
        app.borrow_mut().cur_mode = mode;
    }
    {
        let a = app.borrow();
        a.player.play_from(0.0);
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
        a.routines.playlist_queue_open = false;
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
    set_toolbar_dropdown_open(app, ToolbarDropdown::PracticeHub, false);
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
        a.routines.playlist_queue_open = false;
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
        a.routines.playlist_queue_open = false;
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

pub(super) fn set_playlist_queue_open(app: &Rc<RefCell<App>>, open: bool) {
    let is_pl = matches!(
        app.borrow().routines.session_mgr.active(),
        ActiveSession::Playlist(p) if !p.is_stopped()
    );
    let actual = open && is_pl;
    app.borrow_mut().routines.playlist_queue_open = actual;
    if actual {
        rebuild_playlist_queue_popover(app);
    }
    if let Some(ref qp) = app.borrow().routines.queue_popover {
        qp.set_visible(actual);
    }
}

pub(super) fn dismiss_session_summary(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    a.routines.summary = None;
    a.routines.adhoc_to_save = None;
    if let Some(ref ov) = a.routines.summary_overlay {
        ov.set_visible(false);
    }
}

fn show_session_summary(app: &Rc<RefCell<App>>, summary: RoutineSummary) {
    let (ov, title_lbl, stats_lbl, loops_box, save_btn) = {
        let mut a = app.borrow_mut();
        a.routines.summary = Some(summary.clone());
        (
            a.routines.summary_overlay.clone(),
            a.routines.summary_title_lbl.clone(),
            a.routines.summary_stats_lbl.clone(),
            a.routines.summary_loops_box.clone(),
            a.routines.summary_save_btn.clone(),
        )
    };
    if let Some(lbl) = title_lbl {
        lbl.set_label(&format!("Session Summary — {}", summary.routine_name));
    }
    if let Some(lbl) = stats_lbl {
        lbl.set_label(&format_summary_stats(&summary));
    }
    if let Some(btn) = save_btn {
        let can_save = app.borrow().routines.adhoc_to_save.is_some() && summary.is_adhoc;
        btn.set_visible(can_save);
    }
    if let Some(lb) = loops_box {
        clear_box(&lb);
        if summary.practiced_loops.is_empty() {
            let empty = Label::new(Some("No Loops practiced in this session."));
            empty.add_css_class("preset-hint");
            lb.append(&empty);
        } else {
            for pl in &summary.practiced_loops {
                let row = gtk4::Box::new(Orientation::Horizontal, 6);
                let l = Label::builder()
                    .label(format!("{} — {}", pl.song_title, pl.loop_label))
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                l.add_css_class("pl-song-title");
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
    let dock = gtk4::Box::new(Orientation::Horizontal, 6);
    dock.add_css_class("top-routine-dock");
    dock.set_visible(false);

    let prev_btn = Button::with_label("|◀");
    prev_btn.add_css_class("dock-icon-btn");
    prev_btn.set_focusable(false);
    prev_btn.set_focus_on_click(false);
    prev_btn.set_tooltip_text(Some("Previous item (Alt+Left)"));
    let app_p = app.clone();
    prev_btn.connect_clicked(move |_| dock_prev(&app_p));

    let center_btn = Button::new();
    center_btn.add_css_class("dock-center-btn");
    center_btn.set_hexpand(true);
    center_btn.set_focusable(false);
    center_btn.set_focus_on_click(false);
    let center_inner = gtk4::Box::new(Orientation::Horizontal, 6);
    let pos_lbl = Label::new(Some(""));
    pos_lbl.add_css_class("dock-pos-lbl");
    let title_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    title_lbl.add_css_class("dock-title-lbl");
    let secondary_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    secondary_lbl.add_css_class("dock-secondary-lbl");
    center_inner.append(&pos_lbl);
    center_inner.append(&title_lbl);
    center_inner.append(&secondary_lbl);
    center_btn.set_child(Some(&center_inner));
    let app_cb = app.clone();
    center_btn.connect_clicked(move |_| {
        let (is_pl, open) = {
            let a = app_cb.borrow();
            (
                a.routines.dock_mode() == DockMode::Playlist,
                a.routines.playlist_queue_open,
            )
        };
        if is_pl {
            set_playlist_queue_open(&app_cb, !open);
        }
    });

    let timer_lbl = Label::new(Some(""));
    timer_lbl.add_css_class("dock-timer-lbl");

    let pause_btn = Button::with_label("⏸");
    pause_btn.add_css_class("dock-icon-btn");
    pause_btn.set_focusable(false);
    pause_btn.set_focus_on_click(false);
    pause_btn.set_tooltip_text(Some("Pause / Resume Routine timer"));
    let app_pa = app.clone();
    pause_btn.connect_clicked(move |_| dock_toggle_pause(&app_pa));

    let auto_next_btn = Button::with_label("⇥");
    auto_next_btn.add_css_class("dock-icon-btn");
    auto_next_btn.set_focusable(false);
    auto_next_btn.set_focus_on_click(false);
    auto_next_btn.set_tooltip_text(Some("Toggle Auto-Next on Song end"));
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

    let loop_all_btn = Button::with_label("⟳");
    loop_all_btn.add_css_class("dock-icon-btn");
    loop_all_btn.set_focusable(false);
    loop_all_btn.set_focus_on_click(false);
    loop_all_btn.set_tooltip_text(Some("Toggle Loop All"));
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

    let next_btn = Button::with_label("▶|");
    next_btn.add_css_class("dock-icon-btn");
    next_btn.set_focusable(false);
    next_btn.set_focus_on_click(false);
    next_btn.set_tooltip_text(Some("Next item (Alt+Right)"));
    let app_nx = app.clone();
    next_btn.connect_clicked(move |_| dock_next(&app_nx));

    let stop_btn = Button::with_label("■");
    stop_btn.add_css_class("dock-icon-btn");
    stop_btn.set_focusable(false);
    stop_btn.set_focus_on_click(false);
    stop_btn.set_tooltip_text(Some("Stop session"));
    let app_st = app.clone();
    stop_btn.connect_clicked(move |_| dock_stop(&app_st));

    dock.append(&prev_btn);
    dock.append(&center_btn);
    dock.append(&timer_lbl);
    dock.append(&pause_btn);
    dock.append(&auto_next_btn);
    dock.append(&loop_all_btn);
    dock.append(&next_btn);
    dock.append(&stop_btn);

    {
        let mut a = app.borrow_mut();
        a.routines.dock_box = Some(dock.clone());
        a.routines.dock_prev_btn = Some(prev_btn);
        a.routines.dock_center_btn = Some(center_btn);
        a.routines.dock_pos_lbl = Some(pos_lbl);
        a.routines.dock_title_lbl = Some(title_lbl);
        a.routines.dock_secondary_lbl = Some(secondary_lbl);
        a.routines.dock_timer_lbl = Some(timer_lbl);
        a.routines.dock_pause_btn = Some(pause_btn);
        a.routines.dock_auto_next_btn = Some(auto_next_btn);
        a.routines.dock_loop_all_btn = Some(loop_all_btn);
        a.routines.dock_next_btn = Some(next_btn);
        a.routines.dock_stop_btn = Some(stop_btn);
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
            dock.remove_css_class("playlist");
            if r.current_due() {
                dock.add_css_class("due");
            } else {
                dock.remove_css_class("due");
            }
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
                lbl.set_label(&format_routine_timer(
                    r.elapsed_s(),
                    cur.and_then(|i| i.target_duration_s),
                    r.current_due(),
                ));
            }
            if let Some(ref btn) = a.routines.dock_pause_btn {
                btn.set_visible(true);
                btn.set_label(if r.is_timer_paused() { "▶" } else { "⏸" });
            }
            if let Some(ref btn) = a.routines.dock_auto_next_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_loop_all_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_next_btn {
                if r.current_due() {
                    btn.add_css_class("pulse");
                } else {
                    btn.remove_css_class("pulse");
                }
            }
            if let Some(ref btn) = a.routines.dock_center_btn {
                btn.set_tooltip_text(None);
            }
        }
        ActiveSession::Playlist(p) if !p.is_stopped() => {
            dock.set_visible(true);
            dock.add_css_class("playlist");
            dock.remove_css_class("due");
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
                lbl.set_label(&format!("♪ {}/{}", idx + 1, total.max(1)));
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
            if let Some(ref btn) = a.routines.dock_pause_btn {
                btn.set_visible(false);
            }
            if let Some(ref btn) = a.routines.dock_auto_next_btn {
                btn.set_visible(true);
                if p.auto_next {
                    btn.add_css_class("dock-toggle-on");
                } else {
                    btn.remove_css_class("dock-toggle-on");
                }
            }
            if let Some(ref btn) = a.routines.dock_loop_all_btn {
                btn.set_visible(true);
                if p.loop_all {
                    btn.add_css_class("dock-toggle-on");
                } else {
                    btn.remove_css_class("dock-toggle-on");
                }
            }
            if let Some(ref btn) = a.routines.dock_next_btn {
                btn.remove_css_class("pulse");
            }
            if let Some(ref btn) = a.routines.dock_center_btn {
                btn.set_tooltip_text(Some("Click to open Playlist queue"));
            }
        }
        _ => {
            dock.set_visible(false);
            dock.remove_css_class("due");
            dock.remove_css_class("playlist");
        }
    }
}

pub(super) fn build_playlist_queue_popover(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let pop = gtk4::Box::new(Orientation::Vertical, 6);
    pop.add_css_class("playlist-queue-popover");
    pop.set_halign(Align::Center);
    pop.set_valign(Align::Start);
    pop.set_margin_top(68);
    pop.set_size_request(360, -1);
    pop.set_visible(false);

    let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let title_lbl = Label::builder()
        .label("Playlist Queue")
        .xalign(0.0)
        .hexpand(true)
        .build();
    title_lbl.add_css_class("song-row-title");
    let end_btn = Button::with_label("End Playlist");
    end_btn.add_css_class("lick-chip");
    end_btn.set_focusable(false);
    end_btn.set_focus_on_click(false);
    let app_ep = app.clone();
    end_btn.connect_clicked(move |_| dock_stop(&app_ep));

    let close_btn = Button::with_label("×");
    close_btn.add_css_class("edit-del");
    close_btn.set_focusable(false);
    close_btn.set_focus_on_click(false);
    let app_cl = app.clone();
    close_btn.connect_clicked(move |_| set_playlist_queue_open(&app_cl, false));

    hdr.append(&title_lbl);
    hdr.append(&end_btn);
    hdr.append(&close_btn);
    pop.append(&hdr);

    let scroll = ScrolledWindow::new();
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(260);
    let rows_box = gtk4::Box::new(Orientation::Vertical, 3);
    scroll.set_child(Some(&rows_box));
    pop.append(&scroll);

    {
        let mut a = app.borrow_mut();
        a.routines.queue_popover = Some(pop.clone());
        a.routines.queue_title_lbl = Some(title_lbl);
        a.routines.queue_rows_box = Some(rows_box);
    }
    pop
}

pub(super) fn rebuild_playlist_queue_popover(app: &Rc<RefCell<App>>) {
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
    title_lbl.set_label(&format!("♪ {name}  {}/{}", cur_idx + 1, slugs.len()));
    let song_map: BTreeMap<String, String> = app
        .borrow()
        .catalog
        .list_repertoire_songs()
        .into_iter()
        .map(|s| (s.slug, s.title))
        .collect();
    for (idx, slug) in slugs.iter().enumerate() {
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        row.add_css_class("pl-song-row");
        if idx == cur_idx {
            row.add_css_class("pl-song-row-active");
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
        lbl.add_css_class("pl-song-title");
        let btn = Button::with_label(if idx == cur_idx { "Playing" } else { "Play" });
        btn.add_css_class(if idx == cur_idx {
            "lick-chip-on"
        } else {
            "lick-chip"
        });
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
    let ov = gtk4::Box::new(Orientation::Vertical, 8);
    ov.add_css_class("session-summary-overlay");
    ov.set_halign(Align::Center);
    ov.set_valign(Align::Center);
    ov.set_size_request(380, -1);
    ov.set_visible(false);

    let title_lbl = Label::builder()
        .label("Session Summary")
        .xalign(0.0)
        .build();
    title_lbl.add_css_class("song-row-title");
    let stats_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    stats_lbl.add_css_class("pl-meta-lbl");

    let loops_box = gtk4::Box::new(Orientation::Vertical, 4);
    loops_box.add_css_class("pl-inline-picker");

    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    footer.set_halign(Align::End);
    let save_btn = Button::with_label("Save Routine");
    save_btn.add_css_class("lick-chip");
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    save_btn.set_visible(false);
    let app_sv = app.clone();
    save_btn.connect_clicked(move |_| {
        {
            let mut a = app_sv.borrow_mut();
            if let Some(adhoc) = a.routines.adhoc_to_save.take() {
                a.routines.routine_store.save_adhoc_routine(&adhoc);
                persist_routines(&mut a.routines);
            }
        }
        rebuild_routines_pane(&app_sv);
        if let Some(ref btn) = app_sv.borrow().routines.summary_save_btn {
            btn.set_visible(false);
        }
    });

    let done_btn = Button::with_label("Done");
    done_btn.add_css_class("sm-btn-primary");
    done_btn.set_focusable(false);
    done_btn.set_focus_on_click(false);
    let app_dn = app.clone();
    done_btn.connect_clicked(move |_| dismiss_session_summary(&app_dn));

    footer.append(&save_btn);
    footer.append(&done_btn);

    ov.append(&title_lbl);
    ov.append(&stats_lbl);
    ov.append(&loops_box);
    ov.append(&footer);

    {
        let mut a = app.borrow_mut();
        a.routines.summary_overlay = Some(ov.clone());
        a.routines.summary_title_lbl = Some(title_lbl);
        a.routines.summary_stats_lbl = Some(stats_lbl);
        a.routines.summary_loops_box = Some(loops_box);
        a.routines.summary_save_btn = Some(save_btn);
    }
    ov
}

// ---------------------------------------------------------------------------
// `☰ Practice ▾` → `Routines` Pane CRUD + Songs | Loops | Licks adder
// ---------------------------------------------------------------------------

pub(super) fn build_routines_pane(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let pane = gtk4::Box::new(Orientation::Vertical, 6);
    pane.set_visible(false);

    // Top row: New routine input + [+] + Cue Chime toggle
    let top_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let name_entry = Entry::new();
    name_entry.set_placeholder_text(Some("New routine…"));
    name_entry.add_css_class("lick-search");
    name_entry.set_hexpand(true);
    let app_chg = app.clone();
    name_entry.connect_changed(move |ent| {
        app_chg.borrow_mut().routines.new_routine_draft = ent.text().to_string();
    });
    let app_act = app.clone();
    name_entry.connect_activate(move |_| create_routine_from_draft(&app_act));

    let add_btn = Button::with_label("+");
    add_btn.add_css_class("lick-add-btn");
    add_btn.set_focusable(false);
    add_btn.set_focus_on_click(false);
    add_btn.set_tooltip_text(Some("Create Practice Routine"));
    let app_ad = app.clone();
    add_btn.connect_clicked(move |_| create_routine_from_draft(&app_ad));

    top_row.append(&name_entry);
    top_row.append(&add_btn);
    pane.append(&top_row);

    let chime_chk = CheckButton::with_label("Cue chime when item timer finishes");
    chime_chk.add_css_class("rt-chime-chk");
    chime_chk.set_active(app.borrow().routines.routine_cue_chime);
    chime_chk.set_focusable(false);
    let app_ch = app.clone();
    chime_chk.connect_toggled(move |chk| {
        let on = chk.is_active();
        {
            let mut a = app_ch.borrow_mut();
            a.routines.routine_cue_chime = on;
            if let ActiveSession::Routine(r) = a.routines.session_mgr.active_mut() {
                r.set_cue_chime_enabled(on);
            }
        }
        schedule_prefs_save(&app_ch, false);
    });
    pane.append(&chime_chk);

    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    error_lbl.add_css_class("pset-err-lbl");
    error_lbl.set_visible(false);
    pane.append(&error_lbl);

    let scroll = ScrolledWindow::new();
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(360);
    let rows_box = gtk4::Box::new(Orientation::Vertical, 5);
    scroll.set_child(Some(&rows_box));
    pane.append(&scroll);

    {
        let mut a = app.borrow_mut();
        a.routines.pane = Some(pane.clone());
        a.routines.error_lbl = Some(error_lbl);
        a.routines.rows_box = Some(rows_box);
        a.routines.chime_chk = Some(chime_chk);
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

pub(super) fn rebuild_routines_pane(app: &Rc<RefCell<App>>) {
    let (rows_box, error_lbl, routines, expanded_id, adder_id, adder_tab, adder_query, err_msg) = {
        let a = app.borrow();
        let Some(rb) = a.routines.rows_box.clone() else {
            return;
        };
        (
            rb,
            a.routines.error_lbl.clone(),
            a.routines.routine_store.all().to_vec(),
            a.routines.expanded_routine_id.clone(),
            a.routines.adder_open_for_id.clone(),
            a.routines.adder_tab,
            a.routines.adder_query.clone(),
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
        empty.add_css_class("lick-empty-lbl");
        rows_box.append(&empty);
        return;
    }

    for rt in &routines {
        let is_expanded = expanded_id.as_deref() == Some(rt.id.as_str());
        let card = gtk4::Box::new(Orientation::Vertical, 4);
        card.add_css_class("pl-card");

        // Header row
        let hdr = gtk4::Box::new(Orientation::Horizontal, 4);
        let toggle = Button::new();
        toggle.add_css_class("card-click-hdr");
        toggle.set_hexpand(true);
        toggle.set_focusable(false);
        toggle.set_focus_on_click(false);
        let hi = gtk4::Box::new(Orientation::Vertical, 1);
        let top_h = gtk4::Box::new(Orientation::Horizontal, 5);
        let chev = Label::new(Some(if is_expanded { "▾" } else { "▸" }));
        chev.add_css_class("pl-chev");
        let name_lbl = Label::builder()
            .label(&rt.name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        name_lbl.add_css_class("song-row-title");
        top_h.append(&chev);
        top_h.append(&name_lbl);
        let meta_lbl = Label::builder()
            .label(format_routine_meta(&rt.items))
            .xalign(0.0)
            .build();
        meta_lbl.add_css_class("pl-meta-lbl");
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

        let start_btn = Button::with_label("▶");
        start_btn.add_css_class("sm-btn-primary");
        start_btn.set_sensitive(!rt.items.is_empty());
        start_btn.set_focusable(false);
        start_btn.set_focus_on_click(false);
        start_btn.set_tooltip_text(Some("Start Practice Routine"));
        let app_st = app.clone();
        let rid_st = rt.id.clone();
        start_btn.connect_clicked(move |_| start_routine_by_id(&app_st, &rid_st));

        let del_btn = Button::with_label("×");
        del_btn.add_css_class("edit-del");
        del_btn.set_focusable(false);
        del_btn.set_focus_on_click(false);
        del_btn.set_tooltip_text(Some("Delete Practice Routine"));
        let app_dl = app.clone();
        let rid_dl = rt.id.clone();
        del_btn.connect_clicked(move |_| {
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
        });

        hdr.append(&toggle);
        hdr.append(&start_btn);
        hdr.append(&del_btn);
        card.append(&hdr);

        if is_expanded {
            let body = gtk4::Box::new(Orientation::Vertical, 3);
            body.add_css_class("pl-body");
            let count = rt.items.len();
            for (idx, item) in rt.items.iter().enumerate() {
                let (title, is_missing) = {
                    let a = app.borrow();
                    let all_presets = BiasLibrary::global().list_presets();
                    let lick_fn = |id: &str| resolve_lick_target(&a.licks.catalog, id);
                    let resolver = SongCatalogResolver::new(&a.catalog, &all_presets)
                        .with_lick_resolver(&lick_fn);
                    match resolver.resolve(&item.target, item.fallback_title.as_deref()) {
                        ResolvedTarget::Found { title, .. } => (title, false),
                        ResolvedTarget::Missing { fallback_title } => (fallback_title, true),
                    }
                };
                let irow = gtk4::Box::new(Orientation::Horizontal, 4);
                irow.add_css_class("pl-song-row");
                if is_missing {
                    irow.add_css_class("pl-song-missing");
                }
                let tlbl = Label::builder()
                    .label(format!("{}. {title}", idx + 1))
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                tlbl.add_css_class("pl-song-title");
                irow.append(&tlbl);

                if is_missing {
                    let mb = Label::new(Some("Missing"));
                    mb.add_css_class("lick-badge-missing");
                    irow.append(&mb);
                }

                // Duration quick-preset button (cycles Open -> 2m -> 5m -> 10m -> Open)
                let dur_lbl = DURATION_PRESETS
                    .iter()
                    .find(|(d, _)| *d == item.target_duration_s)
                    .map(|(_, l)| *l)
                    .unwrap_or("Custom");
                let dur_btn = Button::with_label(dur_lbl);
                dur_btn.add_css_class("lick-chip");
                dur_btn.set_focusable(false);
                dur_btn.set_focus_on_click(false);
                dur_btn.set_tooltip_text(Some("Cycle item timer (Open / 2m / 5m / 10m)"));
                let app_d = app.clone();
                let rid_d = rt.id.clone();
                let iid_d = item.id.clone();
                let cur_d = item.target_duration_s;
                dur_btn.connect_clicked(move |_| {
                    let pos = DURATION_PRESETS
                        .iter()
                        .position(|(d, _)| *d == cur_d)
                        .unwrap_or(0);
                    let next_d = DURATION_PRESETS[(pos + 1) % DURATION_PRESETS.len()].0;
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

                let up = Button::with_label("↑");
                up.add_css_class("lick-icon-btn");
                up.set_sensitive(idx > 0);
                up.set_focusable(false);
                up.set_focus_on_click(false);
                let app_u = app.clone();
                let rid_u = rt.id.clone();
                up.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_u, &rid_u, |store| {
                        store.move_item(&rid_u, idx, -1);
                    });
                });

                let dn = Button::with_label("↓");
                dn.add_css_class("lick-icon-btn");
                dn.set_sensitive(idx + 1 < count);
                dn.set_focusable(false);
                dn.set_focus_on_click(false);
                let app_dn = app.clone();
                let rid_dn = rt.id.clone();
                dn.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_dn, &rid_dn, |store| {
                        store.move_item(&rid_dn, idx, 1);
                    });
                });

                let rm = Button::with_label("×");
                rm.add_css_class("edit-del");
                rm.set_focusable(false);
                rm.set_focus_on_click(false);
                let app_r = app.clone();
                let rid_r = rt.id.clone();
                rm.connect_clicked(move |_| {
                    mutate_routine_and_sync(&app_r, &rid_r, |store| {
                        store.remove_item(&rid_r, idx);
                    });
                });

                irow.append(&up);
                irow.append(&dn);
                irow.append(&rm);
                body.append(&irow);
            }

            // Inline item adder toggle: Songs | Loops | Licks
            let is_adder_open = adder_id.as_deref() == Some(rt.id.as_str());
            let add_toggle = Button::with_label(if is_adder_open {
                "Add Item ▴"
            } else {
                "+ ▾"
            });
            add_toggle.add_css_class("pl-picker-toggle");
            add_toggle.set_halign(Align::Start);
            add_toggle.set_focusable(false);
            add_toggle.set_focus_on_click(false);
            let app_at = app.clone();
            let rid_at = rt.id.clone();
            add_toggle.connect_clicked(move |_| {
                {
                    let mut a = app_at.borrow_mut();
                    if a.routines.adder_open_for_id.as_deref() == Some(rid_at.as_str()) {
                        a.routines.adder_open_for_id = None;
                        a.routines.adder_query.clear();
                    } else {
                        a.routines.adder_open_for_id = Some(rid_at.clone());
                    }
                }
                rebuild_routines_pane(&app_at);
            });
            body.append(&add_toggle);

            if is_adder_open {
                let adder_box = build_routine_item_adder(app, &rt.id, adder_tab, &adder_query);
                body.append(&adder_box);
            }

            card.append(&body);
        }
        rows_box.append(&card);
    }
}

fn build_routine_item_adder(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    tab: RoutineAdderTab,
    query: &str,
) -> gtk4::Box {
    let box_ = gtk4::Box::new(Orientation::Vertical, 4);
    box_.add_css_class("pl-inline-picker");

    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    seg.add_css_class("seg-group");
    for (t, label) in [
        (RoutineAdderTab::Songs, "Songs"),
        (RoutineAdderTab::Loops, "Loops"),
        (RoutineAdderTab::Licks, "Licks"),
    ] {
        let b = Button::with_label(label);
        b.add_css_class("seg-btn");
        if tab == t {
            b.add_css_class("seg-on");
        }
        b.set_hexpand(true);
        b.set_focusable(false);
        b.set_focus_on_click(false);
        let app_t = app.clone();
        b.connect_clicked(move |_| {
            app_t.borrow_mut().routines.adder_tab = t;
            rebuild_routines_pane(&app_t);
        });
        seg.append(&b);
    }
    box_.append(&seg);

    let search = Entry::new();
    search.set_placeholder_text(Some("Filter items to add…"));
    search.add_css_class("lick-search");
    search.set_text(query);
    let list_box = gtk4::Box::new(Orientation::Vertical, 2);
    populate_routine_adder_list(app, &list_box, routine_id, tab, query);

    let app_sq = app.clone();
    let rid_sq = routine_id.to_string();
    let lb_c = list_box.clone();
    search.connect_changed(move |ent| {
        let q = ent.text().to_string();
        app_sq.borrow_mut().routines.adder_query = q.clone();
        populate_routine_adder_list(&app_sq, &lb_c, &rid_sq, tab, &q);
    });
    box_.append(&search);

    let sc = ScrolledWindow::new();
    sc.set_policy(PolicyType::Never, PolicyType::Automatic);
    sc.set_propagate_natural_height(true);
    sc.set_max_content_height(140);
    sc.set_child(Some(&list_box));
    box_.append(&sc);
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
        lbl.add_css_class("preset-hint");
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
    let btn = Button::new();
    btn.add_css_class("pl-picker-row");
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    let row = gtk4::Box::new(Orientation::Horizontal, 6);
    let tl = Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    tl.add_css_class("pl-song-title");
    let plus = Label::new(Some("+"));
    plus.add_css_class("pl-dup-badge");
    row.append(&tl);
    row.append(&plus);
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

fn mutate_routine_and_sync(
    app: &Rc<RefCell<App>>,
    routine_id: &str,
    mutate: impl FnOnce(&mut RoutineStore),
) {
    {
        let mut a = app.borrow_mut();
        mutate(&mut a.routines.routine_store);
        persist_routines(&mut a.routines);
        let (updated, all_presets) = (
            a.routines.routine_store.get(routine_id).cloned(),
            BiasLibrary::global().list_presets(),
        );
        if let Some(rt) = updated {
            let App {
                catalog,
                licks,
                routines,
                ..
            } = &mut *a;
            let lick_fn = |id: &str| resolve_lick_target(&licks.catalog, id);
            let resolver =
                SongCatalogResolver::new(catalog, &all_presets).with_lick_resolver(&lick_fn);
            if let ActiveSession::Routine(session) = routines.session_mgr.active_mut()
                && session.routine_id() == routine_id
            {
                let _ = session.sync_from_routine(&rt, &resolver);
            }
        }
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
    fn routine_meta_distinguishes_timed_and_setlist() {
        let open_item = RoutineItem::new(RoutineItemTarget::song("s1"));
        assert_eq!(
            format_routine_meta(std::slice::from_ref(&open_item)),
            "Setlist (no timers) · 1 item"
        );
        let timed = open_item.with_duration(Some(180));
        assert_eq!(format_routine_meta(&[timed]), "Timed · 3m · 1 item");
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
}
