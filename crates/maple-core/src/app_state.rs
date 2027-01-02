//! Headless, GTK-free application state (`AppState`) and compact refresh plans.
//!
//! Zero `gtk4`, `libc`, or `std::process::Command` dependencies.
//!
//! Production `App` in `src/ui/mod.rs` owns `core: AppState<MpvPlayerAdapter>`
//! as the single owner of core domain coordinators and playback runtime, while
//! headless integration tests construct `AppState` via `AppState::new_headless`
//! with injected fake adapters (`FakeAudioIo`, `FakeAudioCodec`,
//! `FakeFocusrite`, fake `mpv` player, temp-dir `SongCatalog`, and a read-only
//! `BiasLibrarySnapshot`).

use crate::audio_settings::AudioMixSettings;
use crate::bias_library::{BiasLibrary, PresetInfo};
use crate::instrument_detection::{DetectedInstrument, plan_instrument_switch};
use crate::instrument_detector::InstrumentDetector;
use crate::lick_library::{Lick, LickAbCommand, LickCatalog, LickSession};
use crate::playback_coordinator::{
    LoopSpec, PlayModePlayerAdapter, PlaybackIntent, PlaybackRuntime, RuntimeOutcome, SongSnapshot,
};
use crate::practice_routine::{
    ActiveSession, AutoPauseReason, PlaylistEffect, PracticeSessionManager, PracticeSessionStores,
    PresetOverride, ResolvedTarget, RoutineEffect, RoutineItem, RoutineItemTarget,
    RoutineTargetResolver, SongCatalogResolver,
};
use crate::prefs::CorePrefs;
use crate::retune::is_valid_tuning;
use crate::setup_session::{ActivationRequest, ActivationTarget, SetupPlan, SetupSession};
use crate::song_catalog::pick_default_mix_instrument;
use crate::song_catalog::{ALL_TRACK_MODES, SongCatalog, SongInfo};
use crate::tabs_session::TabsLoadRequest;
use crate::tabs_session::{TabsSession, TabsUpdatePlan};
use crate::toolbar_dropdowns::{DropdownPlan, OverlayId, ToolbarDropdownManager};
use crate::tuner_session::TunerSession;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

/// Source of read-only BIAS FX 2 library snapshots for `AppState`.
pub trait BiasLibrarySource: Send + Sync {
    fn snapshot(&self) -> BiasLibrarySnapshot;
}

/// Production adapter reading live BIAS FX 2 `GlobalPresets/`.
pub struct GlobalBiasLibrarySource;

impl BiasLibrarySource for GlobalBiasLibrarySource {
    fn snapshot(&self) -> BiasLibrarySnapshot {
        BiasLibrarySnapshot::from_global()
    }
}

/// In-memory adapter for headless tests.
pub struct StaticBiasLibrarySource(Mutex<BiasLibrarySnapshot>);

impl StaticBiasLibrarySource {
    pub fn new(snapshot: BiasLibrarySnapshot) -> Self {
        Self(Mutex::new(snapshot))
    }

    pub fn replace(&self, snapshot: BiasLibrarySnapshot) {
        *self.0.lock().expect("bias source lock") = snapshot;
    }
}

impl BiasLibrarySource for StaticBiasLibrarySource {
    fn snapshot(&self) -> BiasLibrarySnapshot {
        self.0.lock().expect("bias source lock").clone()
    }
}

/// Read-only snapshot of BIAS FX 2 presets and active scenes so headless
/// `AppState` transitions never call `BiasLibrary::global()`.
#[derive(Clone, Debug, Default)]
pub struct BiasLibrarySnapshot {
    pub presets: Vec<PresetInfo>,
    pub active_scenes: HashMap<String, i32>,
}

impl BiasLibrarySnapshot {
    /// Capture the current global BIAS library once at the production UI boundary.
    pub fn from_global() -> Self {
        let lib = BiasLibrary::global();
        let presets = lib.list_presets();
        let active_scenes = presets
            .iter()
            .map(|p| (p.uuid.clone(), lib.resolve_bias_scene(&p.uuid)))
            .collect();
        Self {
            presets,
            active_scenes,
        }
    }

    pub fn resolve_bias_scene(&self, preset_uuid: &str) -> i32 {
        self.active_scenes.get(preset_uuid).copied().unwrap_or(1)
    }
}

/// Cached identity of the currently loaded audio song.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedSongState {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub tracks: BTreeMap<String, String>,
}

impl LoadedSongState {
    pub fn from_song(song: &SongInfo) -> Self {
        Self {
            slug: song.slug.clone(),
            title: song.title.clone(),
            duration: song.duration,
            tracks: song.tracks.clone(),
        }
    }
}

/// Returns `true` when `next` is a different **Song** (or a re-resolved Song whose
/// title, duration, or **Audio Mix** set changed) than the loaded one, i.e. when
/// the player must be reloaded. Must run *before* `loaded_song` is overwritten.
fn is_song_switch(loaded: Option<&LoadedSongState>, next: &SongInfo) -> bool {
    loaded.is_none_or(|cur| {
        cur.slug != next.slug
            || cur.title != next.title
            || (cur.duration - next.duration).abs() > f64::EPSILON
            || cur.tracks != next.tracks
    })
}

/// What a **Song** activation did, so the UI knows what to render.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SongActivationKind {
    /// A different Song was activated: the player was loaded with it.
    Switch,
    /// The loaded Song was re-resolved (e.g. **Preset** change or metadata edit):
    /// no player reload.
    Refresh,
    /// Activation did not run (e.g. skip-if-same on the already loaded Song).
    #[default]
    NotRun,
}

/// Options controlling a **Song** activation.
#[derive(Clone, Copy, Debug, Default)]
pub struct SongActivationOptions {
    /// Forces a full [`SongActivationKind::Switch`] even when the resolved **Song**
    /// matches `loaded_song` (used when leaving **Lick** mode).
    pub force_switch: bool,
}

/// Single outcome of a **Song** activation for the GTK renderer.
#[derive(Clone, Debug, Default)]
pub struct SongActivationOutcome {
    pub kind: SongActivationKind,
    /// Playback runtime outcome of the **Song** switch or same-**Song** **Loop** sync
    /// (dirty flags to apply).
    pub playback: Option<RuntimeOutcome>,
    /// The **Tuner** was stopped and asked to restore the BIAS FX 2 mute it had
    /// applied, so instrument-volume and BIAS widgets must refresh.
    pub tuner_restored_bias_mute: bool,
    /// **Tabs** reload or **Part**-preference update plan for the renderer.
    pub tabs_plan: Option<TabsUpdatePlan>,
    /// Overlay force-close plan on a **Song** switch (`switch_song` also
    /// force-closes overlays on a same-**Song** **Preset** switch).
    pub dropdown_plan: Option<DropdownPlan>,
    /// Whether the **Songs** dialog rows should be rebuilt (Refresh only).
    pub rebuild_songs_rows: bool,
    /// Whether the **Edit** drawer rows should be rebuilt (Refresh only).
    pub rebuild_edit_rows: bool,
    /// Whether the **Looper** drawer rows should be rebuilt (Refresh only).
    pub rebuild_loop_rows: bool,
    /// Whether **Tabs** widgets should be refreshed (Refresh only).
    pub refresh_tabs_widgets: bool,
    /// Whether **Player** widgets should be refreshed (Refresh only, when no
    /// `playback` outcome already drives refresh).
    pub refresh_player_widgets: bool,
    /// Whether the **Auto-Switch** button should be sensitive.
    pub auto_btn_sensitive: bool,
    /// Whether the renderer should run `maybe_auto_switch(app, true)` (Refresh only).
    pub run_auto_switch: bool,
}

/// Origin of a **Song** / **Preset** / **Preset Set** activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationOrigin {
    /// User explicitly navigated to a Song, Preset, or Preset Set.
    /// Always notifies active **Practice Routines** of out-of-band navigation.
    UserNavigation,
    /// In-band advance driven by an active **Practice Routine** or **Repertoire** handoff.
    InBandRoutine,
}

/// Returns `true` when navigating to `(target_song_slug, target_loop_id)` matches `item`.
pub fn navigation_matches_routine_item(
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
pub fn apply_out_of_band_navigation(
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

/// Compact refresh plan returned by [`AppState::switch_song`].
#[derive(Clone, Debug, Default)]
pub struct SongSwitchPlan {
    pub ran: bool,
    pub exited_lick_mode: bool,
    pub oob_changed: bool,
    pub oob_close_queue: bool,
    pub setup_plan: SetupPlan,
    pub dropdown_plan: Option<DropdownPlan>,
    pub activation: SongActivationOutcome,
    #[cfg(test)]
    pub loaded_song: Option<LoadedSongState>,
}

/// Outcome of [`AppState::poll_sessions`].
#[derive(Clone, Debug, Default)]
pub struct SessionPollPlan {
    pub routine_effects: Vec<RoutineEffect>,
    pub playlist_effects: Vec<PlaylistEffect>,
    pub refresh_dock: bool,
}

/// Outcome of [`AppState::load_playlist_song_and_play`].
#[derive(Clone, Debug, Default)]
pub struct PlaylistLoadOutcome {
    pub switch_plan: SongSwitchPlan,
    pub playback: RuntimeOutcome,
}

/// Outcome of [`AppState::load_routine_item_paused`].
#[derive(Clone, Debug, Default)]
pub struct RoutineItemLoadOutcome {
    pub switch_plan: Option<SongSwitchPlan>,
    pub enter_lick: Option<EnterLickOutcome>,
    pub playback: RuntimeOutcome,
    pub missing_lick_id: Option<String>,
}

/// Outcome of [`AppState::jump_to_repertoire_loop`].
#[derive(Clone, Debug, Default)]
pub struct RepertoireJumpOutcome {
    pub oob_changed: bool,
    pub oob_close_queue: bool,
    pub switch_plan: Option<SongSwitchPlan>,
    pub playback: RuntimeOutcome,
}

/// Compact refresh plan returned by [`AppState::advance_active_session`].
#[derive(Clone, Debug, Default)]
pub struct SessionAdvancePlan {
    pub routine_effects: Vec<RoutineEffect>,
    pub playlist_effects: Vec<PlaylistEffect>,
    pub refresh_dock: bool,
    pub refresh_practice_hub_btn: bool,
}

/// Compact refresh plan returned by [`AppState::apply_detected_instrument_switch`].
#[derive(Clone, Debug, Default)]
pub struct InstrumentSwitchPlan {
    #[cfg(test)]
    pub instrument: Option<DetectedInstrument>,
    pub exited_lick_mode: bool,
    pub setup_plan: SetupPlan,
    pub activation: SongActivationOutcome,
    pub next_mix_mode: Option<String>,
    pub next_tuning_midi: Option<Vec<i32>>,
    pub next_tuning_fold_octaves: bool,
    pub refresh_tabs_widgets: bool,
    pub refresh_player_widgets: bool,
}

/// Compact refresh plan returned by [`AppState::reload_catalog`].
#[derive(Clone, Debug, Default)]
pub struct CatalogReloadPlan {
    /// Non-`None` when `songs.json` could not be read or parsed; in-memory
    /// state was preserved and no UI refresh should run.
    pub catalog_error: Option<String>,
    /// Refresh catalog-wide Songs / Repertoire Parts / Playlists views when open.
    pub refresh_songs_dialog: bool,
    /// `true` when the active **Song** matched `target_slug` (or `None`) and was
    /// refreshed from disk.
    pub active_song_reloaded: bool,
    /// `true` when the active **Song** was removed from the **Song Catalog** and
    /// disk; existing session/playback state was left intact.
    pub active_song_removed: bool,
    /// `true` when the player's audio tracks or duration changed and were reloaded.
    pub audio_reloaded: bool,
    /// `true` when the active **Song** reload was deferred because a live
    /// **Recording Session** (or practice capture) is actively capturing.
    pub deferred_for_recording: bool,
    /// `true` when an audio-mix reload (`player.load_song`) was deferred because
    /// playback is actively running; non-disruptive metadata/tabs still refreshed.
    pub deferred_audio_reload: bool,
    /// Setup reconciliation plan (**Preset** / **Preset Set** / **Scene Change Timestamps**).
    pub setup_plan: Option<SetupPlan>,
    /// Force-reloaded **Tabs** / **Sync Anchors** / **Part** selection plan.
    pub tabs_plan: Option<TabsUpdatePlan>,
    /// Playback runtime outcome from re-syncing **Loops** (and updating scene markers).
    pub playback: Option<RuntimeOutcome>,
    /// Rebuild **Edit** drawer rows when open.
    pub rebuild_edit_rows: bool,
    /// Rebuild **Looper** drawer rows when open.
    pub rebuild_loop_rows: bool,
    /// Refresh **Tabs** drawer widgets when open.
    pub refresh_tabs_widgets: bool,
    /// Refresh player header/transport/timeline widgets.
    pub refresh_player_widgets: bool,
    /// Whether the **Auto-Switch** button should be sensitive.
    pub auto_btn_sensitive: bool,
}

/// Outcome of [`AppState::enter_lick_mode`].
#[derive(Clone, Debug)]
pub struct EnterLickOutcome {
    pub midi_switch: Option<crate::midi::SwitchTarget>,
    pub playback: RuntimeOutcome,
}

/// Outcome of [`AppState::exit_lick_mode_to_return_song`].
#[derive(Clone, Debug, Default)]
pub struct ExitLickOutcome {
    pub setup_plan: SetupPlan,
    pub playback: Option<RuntimeOutcome>,
    pub restored_song: bool,
}

/// Canonical audio & MIDI device configuration shared across `AppState`,
/// `DryDiHub`, `BiasAudioCoordinator`, and `InstrumentDetector`.
#[derive(Clone, Debug)]
pub struct DeviceConfig {
    rec_input_port: Arc<Mutex<String>>,
    bias_output_sink: Arc<Mutex<String>>,
    midi_output_port: Arc<Mutex<String>>,
}

impl DeviceConfig {
    pub fn new(rec_input_port: String, bias_output_sink: String, midi_output_port: String) -> Self {
        Self::from_shared(
            Arc::new(Mutex::new(rec_input_port)),
            Arc::new(Mutex::new(bias_output_sink)),
            Arc::new(Mutex::new(midi_output_port)),
        )
    }

    pub fn from_shared(
        rec_input_port: Arc<Mutex<String>>,
        bias_output_sink: Arc<Mutex<String>>,
        midi_output_port: Arc<Mutex<String>>,
    ) -> Self {
        Self {
            rec_input_port,
            bias_output_sink,
            midi_output_port,
        }
    }

    pub fn rec_input_port_handle(&self) -> Arc<Mutex<String>> {
        self.rec_input_port.clone()
    }

    pub fn bias_output_sink_handle(&self) -> Arc<Mutex<String>> {
        self.bias_output_sink.clone()
    }

    pub fn rec_input_port(&self) -> String {
        self.rec_input_port
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn bias_output_sink(&self) -> String {
        self.bias_output_sink
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn midi_output_port(&self) -> String {
        self.midi_output_port
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_rec_input_port(&self, port: String) -> bool {
        if let Ok(mut g) = self.rec_input_port.lock()
            && *g != port
        {
            *g = port;
            return true;
        }
        false
    }

    pub fn set_bias_output_sink(&self, sink: String) {
        if let Ok(mut g) = self.bias_output_sink.lock() {
            *g = sink;
        }
    }

    pub fn set_midi_output_port(&self, port: String) -> bool {
        if let Ok(mut g) = self.midi_output_port.lock()
            && *g != port
        {
            *g = port;
            return true;
        }
        false
    }
}

/// Production dependencies assembled by `src/ui/run.rs` for [`AppState::from_parts`].
pub struct AppStateParts<P> {
    pub catalog: SongCatalog,
    pub bias_library: BiasLibrarySnapshot,
    pub bias_source: Arc<dyn BiasLibrarySource>,
    pub setup_session: SetupSession,
    pub tabs_session: TabsSession,
    pub tuner: TunerSession,
    pub inst_detect: InstrumentDetector,
    pub playback: PlaybackRuntime<P>,
    pub licks: LickSession,
    pub session_mgr: PracticeSessionManager,
    pub routines: PracticeSessionStores,
    pub audio_settings: Arc<AudioMixSettings>,
    pub devices: DeviceConfig,
    pub codec: Arc<dyn crate::audio_codec::AudioCodec>,
    pub tab_converter: Arc<dyn crate::tabs_sourcing::ExternalTabConverter + Send + Sync>,
}

/// Bundle of headless adapters for [`AppState::new_headless`].
#[cfg(test)]
struct NullTabConverter;

#[cfg(test)]
impl crate::tabs_sourcing::ExternalTabConverter for NullTabConverter {
    fn converter_name(&self) -> &str {
        "null"
    }
    fn is_available(&self) -> bool {
        false
    }
    fn convert_to_gp(
        &self,
        _src_path: &std::path::Path,
        _out_dir: &std::path::Path,
    ) -> Result<std::path::PathBuf, crate::tabs_sourcing::TabConvertError> {
        Err(crate::tabs_sourcing::TabConvertError::NotInstalled)
    }
}

#[cfg(test)]
pub struct HeadlessAppDeps<P> {
    pub catalog: SongCatalog,
    pub bias_library: BiasLibrarySnapshot,
    pub capture_io: Arc<dyn crate::audio_io::AudioCapture>,
    pub playback_io: Arc<dyn crate::audio_io::AudioPlayback>,
    pub instrument_audio: Arc<dyn crate::audio_io::InstrumentAudio>,
    pub codec: Arc<dyn crate::audio_codec::AudioCodec>,
    pub focusrite: Arc<dyn crate::focusrite_control::FocusriteControl>,
    pub player: P,
    pub profiles_path: std::path::PathBuf,
    pub di_port: String,
    pub auto_switch: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PendingCatalogReload {
    /// Scoped target slug, or `None` when a catalog-wide / multi-slug reload is pending.
    slug: Option<String>,
    /// `true` when only a disruptive audio-mix reload was deferred during playback.
    /// `false` when a full active-**Song** reload was deferred during recording.
    audio_reload_only: bool,
}

/// Pure-Rust, GTK-free application state owning core domain coordinators and
/// `PlaybackRuntime<P>`.
pub struct AppState<P: PlayModePlayerAdapter> {
    pub catalog: SongCatalog,
    pub bias_library: BiasLibrarySnapshot,
    bias_source: Arc<dyn BiasLibrarySource>,
    pub setup_session: SetupSession,
    pub loaded_song: Option<LoadedSongState>,
    /// Instrument whose **Audio Mixes** the Audio Mix controls target.
    pub mix_inst: String,
    pub dropdowns: ToolbarDropdownManager,
    pub tabs_session: TabsSession,
    pub tuner: TunerSession,
    pub inst_detect: InstrumentDetector,
    pub playback: PlaybackRuntime<P>,
    pub licks: LickSession,
    pub session_mgr: PracticeSessionManager,
    pub routines: PracticeSessionStores,
    pub audio_settings: Arc<AudioMixSettings>,
    pub devices: DeviceConfig,
    codec: Arc<dyn crate::audio_codec::AudioCodec>,
    tab_converter: Arc<dyn crate::tabs_sourcing::ExternalTabConverter + Send + Sync>,
    pending_catalog_reload: Option<PendingCatalogReload>,
}

/// Resolve a Lick target from a `LickCatalog` for routine/playlist stepping.
pub fn resolve_lick_target(licks: &LickCatalog, lick_id: &str) -> Option<ResolvedTarget> {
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

/// Attribution context resolved for a **Recall Buffer** **Lick** export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecallSessionContext {
    pub preset: Option<(String, String)>,
    pub song: Option<(String, String)>,
    pub instrument: crate::lick_library::LickInstrument,
}

impl<P: PlayModePlayerAdapter> AppState<P> {
    /// Shared external tab converter adapter injected at construction.
    pub fn tab_converter(
        &self,
    ) -> Arc<dyn crate::tabs_sourcing::ExternalTabConverter + Send + Sync> {
        self.tab_converter.clone()
    }

    /// Import either a native `.gp*` file or a convertible notation file
    /// (`.ptb`, `.tg`, `.xml`, `.mxl`, `.mid`, `.midi`) through the injected
    /// [`ExternalTabConverter`], refresh `SetupSession` if active, and
    /// force-reload `TabsSession`.
    pub fn import_tab_file(
        &mut self,
        slug: &str,
        src_path: &std::path::Path,
    ) -> Result<TabsUpdatePlan, crate::tabs_sourcing::TabImportError> {
        let _cfg = crate::tabs_sourcing::import_tab_candidate(
            &mut self.catalog,
            slug,
            src_path,
            self.tab_converter.as_ref(),
        )?;
        if self.setup_session.song().is_some_and(|s| s.slug == slug) {
            self.setup_session.refresh_active_song_tabs(&self.catalog);
        }
        Ok(self.load_song_tabs(true, true))
    }

    /// Import a native `.gp*` file into `SongCatalog`, refresh `SetupSession`
    /// if active, and force-reload `TabsSession`.
    pub fn import_native_tab(
        &mut self,
        slug: &str,
        path: &std::path::Path,
    ) -> Result<TabsUpdatePlan, String> {
        let _updated = self.catalog.import_song_tab_file(slug, path)?;
        if self.setup_session.song().is_some_and(|s| s.slug == slug) {
            self.setup_session.refresh_active_song_tabs(&self.catalog);
        }
        Ok(self.load_song_tabs(true, true))
    }

    fn apply_active_tabs_offset(
        &mut self,
        off: f64,
    ) -> Result<Option<(f64, TabsUpdatePlan)>, String> {
        let Some(song) = self.setup_session.song().cloned() else {
            return Ok(None);
        };
        let clamped = (off.clamp(-600.0, 600.0) * 100.0).round() / 100.0;
        let updated = self
            .catalog
            .update_tabs_offset(&song.slug, clamped)
            .map_err(|e| e.to_string())?;
        self.setup_session.refresh_active_song_tabs(&self.catalog);
        let dur = if self.playback.state().duration_s > 0.0 {
            self.playback.state().duration_s
        } else {
            song.duration
        };
        let tcfg = self.catalog.song_tabs_cfg(&song.slug);
        let plan = self.tabs_session.recompute_timings(&tcfg, dur, true);
        Ok(Some((updated.offset, plan)))
    }

    /// Commit an explicit **Tabs** global offset (seconds).
    pub fn commit_active_tabs_offset(
        &mut self,
        off: f64,
    ) -> Result<Option<(f64, TabsUpdatePlan)>, String> {
        let Some(song) = self.setup_session.song() else {
            return Ok(None);
        };
        let cur = self.catalog.song_tabs_cfg(&song.slug);
        if (cur.offset - off).abs() < 1e-4 {
            return Ok(None);
        }
        self.apply_active_tabs_offset(off)
    }

    /// Nudge the active **Song**'s **Tabs** global offset by `delta` seconds.
    pub fn nudge_active_tabs_offset(
        &mut self,
        delta: f64,
    ) -> Result<Option<(f64, TabsUpdatePlan)>, String> {
        let Some(song) = self.setup_session.song() else {
            return Ok(None);
        };
        let cur = self.catalog.song_tabs_cfg(&song.slug);
        self.apply_active_tabs_offset(cur.offset + delta)
    }

    /// Snap the active **Song**'s **Tabs** global offset so the nearest edge of
    /// `(slot_start, slot_end)` aligns with `pos_s`.
    pub fn snap_active_tabs_offset_for_slot(
        &mut self,
        pos_s: f64,
        slot_start: f64,
        slot_end: f64,
    ) -> Result<Option<(f64, TabsUpdatePlan)>, String> {
        let Some(song) = self.setup_session.song() else {
            return Ok(None);
        };
        let cur = self.catalog.song_tabs_cfg(&song.slug);
        let off =
            crate::tabs_session::snap_tab_offset_for_slot(cur.offset, pos_s, slot_start, slot_end);
        self.apply_active_tabs_offset(off)
    }

    /// Persist a **Tabs** **Part** selection in `SongCatalog`, refresh
    /// `SetupSession` when not scoped to a preset key, and update `TabsSession`.
    pub fn select_active_tabs_part(
        &mut self,
        part_idx: usize,
    ) -> Result<Option<TabsUpdatePlan>, String> {
        let Some(song) = self.setup_session.song().cloned() else {
            return Ok(None);
        };
        let tk_opt = self.setup_session.active_tab_part_key().map(str::to_string);
        self.catalog
            .select_tabs_part(&song.slug, tk_opt.as_deref(), part_idx)
            .map_err(|e| e.to_string())?;
        if tk_opt.is_none() {
            self.setup_session.refresh_active_song_tabs(&self.catalog);
        }
        let tcfg = self.catalog.song_tabs_cfg(&song.slug);
        let dur = if self.playback.state().duration_s > 0.0 {
            self.playback.state().duration_s
        } else {
            song.duration
        };
        Ok(Some(self.tabs_session.select_part(part_idx, &tcfg, dur)))
    }

    /// Remove the active **Song**'s attached **Tabs** file in `SongCatalog`,
    /// refresh `SetupSession`, and reload `TabsSession`.
    pub fn remove_active_song_tab_file(&mut self) -> Result<Option<TabsUpdatePlan>, String> {
        let Some(slug) = self.setup_session.song().map(|s| s.slug.clone()) else {
            return Ok(None);
        };
        let _updated = self
            .catalog
            .remove_song_tab_file(&slug)
            .map_err(|e| e.to_string())?;
        self.setup_session.refresh_active_song_tabs(&self.catalog);
        Ok(Some(self.load_song_tabs(true, true)))
    }

    /// Resolve active **Preset**, **Song**, and **Instrument** attribution for
    /// saving a **Recall Buffer** slice as a **Lick**.
    pub fn resolve_recall_context(&self) -> RecallSessionContext {
        use crate::setup_session::ActiveSetup;
        let in_lick = self.in_lick_mode();
        let preset = if in_lick {
            self.licks.active_lick().and_then(|l| {
                let uuid = l.preset_uuid.as_deref().filter(|s| !s.is_empty())?;
                let name = l
                    .preset_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(uuid);
                Some((uuid.to_string(), name.to_string()))
            })
        } else {
            None
        }
        .or_else(|| match self.setup_session.active_setup() {
            ActiveSetup::StandalonePreset { uuid, name, .. } if !uuid.is_empty() => {
                Some((uuid.clone(), name.clone()))
            }
            ActiveSetup::PresetSet { set: ps, .. } => ps
                .member_uuids
                .first()
                .filter(|u| !u.is_empty())
                .map(|u| (u.clone(), ps.label.clone())),
            ActiveSetup::NoPreset | ActiveSetup::StandalonePreset { .. } => None,
        });

        let song = if !in_lick {
            self.setup_session
                .song()
                .map(|s| (s.slug.clone(), s.title.clone()))
        } else {
            None
        };

        let preset_inst = if in_lick {
            self.licks
                .active_lick()
                .and_then(|l| l.instrument.map(|i| i.as_str()))
        } else {
            self.setup_session.active_setup().instrument()
        };
        let song_inst = (!in_lick).then(|| self.setup_session.timeline_inst());
        let detected_inst = self
            .inst_detect
            .snapshot()
            .effective_instrument()
            .map(|i| i.as_str());
        let instrument = crate::lick_library::default_recall_lick_instrument_with_detected(
            detected_inst,
            preset_inst,
            song_inst,
        );
        RecallSessionContext {
            preset,
            song,
            instrument,
        }
    }
    /// Construct a production `AppState` from initialized subsystems.
    pub fn from_parts(parts: AppStateParts<P>) -> Self {
        Self {
            catalog: parts.catalog,
            bias_library: parts.bias_library,
            bias_source: parts.bias_source,
            setup_session: parts.setup_session,
            loaded_song: None,
            mix_inst: "bass".to_string(),
            dropdowns: ToolbarDropdownManager::default(),
            tabs_session: parts.tabs_session,
            tuner: parts.tuner,
            inst_detect: parts.inst_detect,
            playback: parts.playback,
            licks: parts.licks,
            session_mgr: parts.session_mgr,
            routines: parts.routines,
            audio_settings: parts.audio_settings,
            devices: parts.devices,
            codec: parts.codec,
            tab_converter: parts.tab_converter,
            pending_catalog_reload: None,
        }
    }

    pub fn metronome_volume(&self) -> i32 {
        self.audio_settings.click_volume_pct().round() as i32
    }

    /// Update metronome click volume (`0.0..=100.0`) and auto-unmute above `0.5%`.
    pub fn set_metronome_volume_pct(&self, pct: f32) -> i32 {
        self.audio_settings
            .set_click_volume_pct_with_auto_unmute(pct);
        self.metronome_volume()
    }

    /// Update the canonical DI input port and propagate to `DryDiHub` and
    /// `InstrumentDetector` (when `notify_detector` is true).
    pub fn set_rec_input_port(&mut self, port: String, notify_detector: bool) -> bool {
        let changed = self.devices.set_rec_input_port(port.clone());
        if changed && notify_detector {
            self.inst_detect.on_di_port_changed(port);
        }
        changed
    }

    pub fn set_bias_output_sink(&self, sink: String) {
        self.devices.set_bias_output_sink(sink);
    }

    pub fn set_midi_output_port(&self, port: String) -> bool {
        self.devices.set_midi_output_port(port)
    }

    /// Snapshot core domain preferences owned by `AppState`, separate from UI-chrome prefs.
    pub fn export_core_prefs(&self) -> CorePrefs {
        let (last_song, last_preset_uuid, last_preset_set_id) = self.setup_session.prefs_identity();
        let pb = self.playback.state();
        let det = self.inst_detect.snapshot();
        CorePrefs {
            auto_switch: self.setup_session.auto_switch(),
            last_song,
            last_preset_uuid,
            last_preset_set_id,
            last_preset_bass_uuid: self.setup_session.last_preset_bass_uuid().to_string(),
            last_preset_guitar_uuid: self.setup_session.last_preset_guitar_uuid().to_string(),
            rec_input_port: self.devices.rec_input_port(),
            bias_output_sink: self.devices.bias_output_sink(),
            midi_output_port: self.devices.midi_output_port(),
            metronome_volume: self.metronome_volume(),
            metronome_sound: self.audio_settings.metronome_sound(),
            metronome_offset_ms: self.audio_settings.metronome_offset_ms(),
            loop_count_in: pb.loop_count_in,
            loop_silent_count_in: pb.loop_silent_count_in,
            routine_cue_chime: self.routines.routine_cue_chime,
            last_routine_id: self.routines.last_routine_id.clone(),
            custom_tunings: self.tuner.custom_tunings().to_vec(),
            tuner_tuning_midi: self.tuner.tuning_midi().to_vec(),
            tuner_tuning_bass_midi: self.tuner.tuning_bass_midi().to_vec(),
            tuner_tuning_guitar_midi: self.tuner.tuning_guitar_midi().to_vec(),
            tuner_fold_octaves: self.tuner.fold_octaves(),
            instrument_detection_enabled: det.enabled,
            focusrite_auto_inst_air: det.focusrite_auto_inst_air,
        }
    }

    /// Restore core domain preferences owned by `AppState` into live settings and device handles.
    pub fn apply_core_prefs(&mut self, core: &CorePrefs, allow_detector_enable: bool) {
        self.set_rec_input_port(core.rec_input_port.clone(), allow_detector_enable);
        self.set_bias_output_sink(core.bias_output_sink.clone());
        self.set_midi_output_port(core.midi_output_port.clone());
        self.audio_settings
            .set_click_volume_pct(core.metronome_volume as f32);
        self.audio_settings
            .set_metronome_sound(core.metronome_sound);
        self.audio_settings
            .set_metronome_offset_ms(core.metronome_offset_ms);
        self.playback
            .set_loop_count_in_prefs(core.loop_count_in, core.loop_silent_count_in);
        self.routines.routine_cue_chime = core.routine_cue_chime;
        self.routines.last_routine_id = core.last_routine_id.clone();
        self.inst_detect
            .set_focusrite_auto(core.focusrite_auto_inst_air);
        self.inst_detect
            .set_enabled(core.instrument_detection_enabled && allow_detector_enable);
    }

    /// Returns `true` when **Lick** mode is active.
    pub fn in_lick_mode(&self) -> bool {
        self.licks.in_lick_mode()
    }

    /// Refresh `bias_library` from the injected [`BiasLibrarySource`].
    pub fn refresh_bias_library(&mut self) {
        self.bias_library = self.bias_source.snapshot();
    }

    /// Construct a headless `AppState` with zero GTK initialization.
    #[cfg(test)]
    pub fn new_headless(deps: HeadlessAppDeps<P>) -> Self {
        let bias_source = Arc::new(StaticBiasLibrarySource::new(deps.bias_library.clone()));
        Self::new_headless_with_bias_source(deps, bias_source)
    }

    /// Construct a headless `AppState` with an explicit [`BiasLibrarySource`].
    #[cfg(test)]
    pub fn new_headless_with_bias_source(
        deps: HeadlessAppDeps<P>,
        bias_source: Arc<dyn BiasLibrarySource>,
    ) -> Self {
        use crate::audio_io::{DryDiHub, WetAudioHub};
        use crate::bias_audio::InstrumentAudioWorker;
        use crate::lick_library::LickPreviewController;
        use crate::metronome::PlayMetronome;
        use crate::playback_coordinator::PlaybackEngines;
        use crate::practice_rec::{BackingTracks, PracticeRecEngine};
        use crate::rec_controller::RecordingController;
        use crate::recall_buffer::RecallAuditionPlayer;
        use crate::tuner_session::TunerSessionConfig;

        let audio_settings = Arc::new(AudioMixSettings::default());
        let wet_hub = WetAudioHub::new(deps.capture_io.clone(), crate::audio_io::CHUNK_FRAMES);
        let devices = DeviceConfig::new(deps.di_port.clone(), String::new(), String::new());
        let dry_hub = DryDiHub::new(
            deps.capture_io.clone(),
            crate::audio_io::CHUNK_FRAMES,
            devices.rec_input_port_handle(),
        );
        let inst_audio = InstrumentAudioWorker::with_adapter(deps.instrument_audio.clone(), |_| {});
        let tuner = TunerSession::new(
            TunerSessionConfig::default(),
            dry_hub.clone(),
            deps.instrument_audio.clone(),
            inst_audio,
        );
        let licks_dir = deps
            .profiles_path
            .parent()
            .map(|p| p.join("licks"))
            .unwrap_or_else(|| std::path::PathBuf::from("licks"));
        let licks_json = licks_dir.join("licks.json");
        let licks = LickSession::in_memory(licks_dir, licks_json, deps.codec.clone());
        let inst_detect = InstrumentDetector::new(
            dry_hub.clone(),
            deps.focusrite,
            deps.profiles_path,
            false,
            false,
            deps.di_port,
            |_| {},
        );
        let practice_eng = PracticeRecEngine::new(
            wet_hub,
            deps.playback_io.clone(),
            BackingTracks::new(BTreeMap::new(), deps.codec.clone()),
            audio_settings.clone(),
        );
        let codec_for_state = deps.codec.clone();
        let engines = PlaybackEngines {
            player: deps.player,
            metronome: PlayMetronome::with_adapters(
                Arc::new(crate::metronome::FakeMetronomeClock::default()),
                audio_settings.clone(),
                deps.playback_io.clone(),
                deps.codec.clone(),
            ),
            practice: Some(practice_eng),
            recording: RecordingController::with_dry_hub(
                dry_hub,
                deps.playback_io.clone(),
                audio_settings.clone(),
                None,
                deps.codec.clone(),
            ),
            lick_preview: LickPreviewController::new(deps.codec, deps.playback_io.clone()),
            recall_audition: RecallAuditionPlayer::new(deps.playback_io),
        };
        let playback = PlaybackRuntime::with_prefs(engines, audio_settings.clone(), false, false);

        Self::from_parts(AppStateParts {
            catalog: deps.catalog,
            bias_library: deps.bias_library,
            bias_source,
            setup_session: SetupSession::new(deps.auto_switch),
            tabs_session: TabsSession::new(),
            tuner,
            inst_detect,
            playback,
            licks,
            session_mgr: PracticeSessionManager::new(),
            routines: PracticeSessionStores::in_memory(),
            audio_settings,
            devices,
            codec: codec_for_state,
            tab_converter: Arc::new(NullTabConverter),
        })
    }

    /// Core transition 1: **Song** / **Preset** / **Preset Set** switch.
    ///
    /// Notifies active **Practice Routines** / **Playlists** on user navigation,
    /// exits Lick mode when active, runs `SetupSession::activate` against the
    /// injected `BiasLibrarySnapshot`, closes all open overlays, and updates
    /// `loaded_song` when a song is loaded.
    pub fn switch_song(
        &mut self,
        song_slug: &str,
        target: ActivationTarget,
        origin: NavigationOrigin,
        skip_if_same_song: bool,
        persist_prefs: bool,
    ) -> SongSwitchPlan {
        self.refresh_bias_library();
        let (oob_changed, oob_close_queue) = if origin == NavigationOrigin::UserNavigation {
            apply_out_of_band_navigation(&mut self.session_mgr, song_slug, None)
        } else {
            (false, false)
        };
        let exited_lick_mode = self.in_lick_mode() || self.setup_session.in_lick_mode();
        if exited_lick_mode {
            self.licks.clear_mode_state();
        }
        let bias = &self.bias_library;
        let mut setup_plan = self.setup_session.activate(
            &self.catalog,
            &bias.presets,
            ActivationRequest {
                song_slug,
                target,
                skip_if_same_song: skip_if_same_song && !exited_lick_mode,
                persist_prefs,
            },
            |uuid| bias.resolve_bias_scene(uuid),
        );
        if exited_lick_mode
            && setup_plan.song_loaded.is_none()
            && self
                .setup_session
                .song()
                .is_some_and(|s| s.slug == song_slug)
        {
            setup_plan.reload_song_audio_ui = true;
            setup_plan.song_loaded = self.setup_session.song().cloned();
        }
        let ran = setup_plan.song_loaded.is_some() || setup_plan.refresh_player_widgets;
        if !ran {
            return SongSwitchPlan {
                ran: false,
                exited_lick_mode,
                oob_changed,
                oob_close_queue,
                setup_plan,
                dropdown_plan: None,
                activation: SongActivationOutcome::default(),
                #[cfg(test)]
                loaded_song: None,
            };
        }
        let mut activation = match setup_plan.song_loaded.as_ref() {
            Some(song) => self.activate_loaded_song_with(
                song,
                SongActivationOptions {
                    force_switch: exited_lick_mode,
                },
            ),
            None => match self.setup_session.song().cloned() {
                Some(song) => {
                    let preset_changed = setup_plan.preferred_tab_part.is_some()
                        || setup_plan.clear_tab_part_to_default
                        || setup_plan.refresh_scene_buttons
                        || setup_plan.midi_switch.is_some();
                    self.refresh_loaded_song(&song, preset_changed)
                }
                None => SongActivationOutcome {
                    kind: SongActivationKind::Refresh,
                    ..SongActivationOutcome::default()
                },
            },
        };
        let dropdown_plan = activation
            .dropdown_plan
            .take()
            .or_else(|| Some(self.dropdowns.force_close_all()));
        SongSwitchPlan {
            ran: true,
            exited_lick_mode,
            oob_changed,
            oob_close_queue,
            setup_plan,
            dropdown_plan,
            activation,
            #[cfg(test)]
            loaded_song: self.loaded_song.clone(),
        }
    }

    /// Activates an already resolved **Song**: decides real Song switch vs
    /// same-Song refresh against the previously loaded Song, and on a switch
    /// switches the playback runtime, loads the Song into the player, and
    /// records it as loaded.
    pub fn activate_loaded_song(&mut self, song: &SongInfo) -> SongActivationOutcome {
        self.activate_loaded_song_with(song, SongActivationOptions::default())
    }

    /// Resolve saved **Loops** against the currently loaded **Tabs** beat grid
    /// when any loop carries measure/beat coordinates.
    pub fn resolve_loop_specs(&self, loops: &[crate::song_catalog::SavedLoop]) -> Vec<LoopSpec> {
        let has_coord_loops = loops
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some());
        let tab_grid = if has_coord_loops {
            self.tabs_session.cached_beat_grid()
        } else {
            None
        };
        loops
            .iter()
            .map(|l| {
                let (start_s, end_s) = crate::metronome::resolve_saved_loop_bounds(l, tab_grid);
                LoopSpec {
                    id: l.id.clone(),
                    start_s,
                    end_s,
                }
            })
            .collect()
    }

    /// Resolve the active **Song**'s saved **Loops** using the current **Tabs** beat grid.
    pub fn active_loop_specs(&self) -> Vec<LoopSpec> {
        self.setup_session
            .song()
            .map(|s| self.resolve_loop_specs(&s.loops))
            .unwrap_or_default()
    }

    /// Build a [`SongSnapshot`] for `PlaybackRuntime` using the current
    /// `SetupSession` markers and resolved **Loop** bounds.
    pub(crate) fn build_song_snapshot(&self, song: &SongInfo) -> SongSnapshot {
        SongSnapshot {
            slug: song.slug.clone(),
            duration_s: song.duration,
            available_mixes: ALL_TRACK_MODES
                .iter()
                .filter(|m| song.tracks.contains_key(**m))
                .map(|m| (*m).to_string())
                .collect(),
            scene_marker_times: self
                .setup_session
                .markers()
                .iter()
                .map(|m| m.time)
                .collect(),
            loops: self.resolve_loop_specs(&song.loops),
        }
    }

    fn sync_practice_engine_tracks(&self, song: &SongInfo) {
        if let Some(eng) = self.playback.engines().practice.as_ref() {
            let tracks_map: BTreeMap<String, std::path::PathBuf> = song
                .tracks
                .iter()
                .map(|(k, v)| (k.clone(), std::path::PathBuf::from(v)))
                .collect();
            let _ = eng.on_song_switch(&song.slug);
            eng.update_tracks(crate::practice_rec::BackingTracks::new(
                tracks_map,
                self.codec.clone(),
            ));
        }
    }

    /// Activates an already resolved **Song** with explicit switch/refresh options.
    pub fn activate_loaded_song_with(
        &mut self,
        song: &SongInfo,
        opts: SongActivationOptions,
    ) -> SongActivationOutcome {
        if !opts.force_switch && !is_song_switch(self.loaded_song.as_ref(), song) {
            return self.refresh_loaded_song(song, false);
        }
        let snapshot = self.build_song_snapshot(song);
        let mut playback = self
            .playback
            .handle(PlaybackIntent::SwitchSong { song: snapshot });
        self.playback.engines_mut().player.load_song(
            &song.slug,
            song.tracks.clone(),
            song.duration,
        );
        let player = self.playback.engines().player.runtime_snapshot();
        // Pure state sync; SyncPlayerInit never emits dirty flags or errors.
        let _ = self.playback.handle(PlaybackIntent::SyncPlayerInit {
            pos_s: player.pos_s,
            duration_s: song.duration,
            playing: player.playing,
            mix_mode: player.mix_mode,
            volume: player.volume,
            muted: player.muted,
            transpose: player.transpose,
        });
        let transpose = self.playback.handle(PlaybackIntent::SetTranspose {
            semitones: crate::mpv::DEFAULT_TRANSPOSE,
        });
        playback.merge(transpose);

        // Teardown of the previous Song's engines. `PlayMetronome::stop` also
        // cancels any pending or running Count-In.
        self.playback.engines().recording.close_session();
        self.playback.engines().metronome.stop();
        let tuner_restored_bias_mute = self.tuner.stop_and_restore_bias_mute();

        self.setup_session.replace_active_song(song.clone());
        self.sync_practice_engine_tracks(song);
        self.dropdowns.set_tabs_open(false);
        let _ = self.tabs_session.clear(None, None);
        let tabs_plan = self.load_song_tabs(false, true);
        let has_coord_loops = song
            .loops
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some());
        if has_coord_loops {
            let dur = if self.playback.state().duration_s > 0.0 {
                self.playback.state().duration_s
            } else {
                song.duration
            };
            if self.tabs_session.beat_grid(dur).is_some() {
                let sync = self.playback.handle(PlaybackIntent::SyncLoops {
                    loops: self.resolve_loop_specs(&song.loops),
                    seek_to_start: false,
                });
                playback.merge(sync);
            }
        }
        self.mix_inst = pick_default_mix_instrument(&song.default_inst, &song.tracks);
        let dropdown_plan = self.dropdowns.force_close_all();

        self.loaded_song = Some(LoadedSongState::from_song(song));
        SongActivationOutcome {
            kind: SongActivationKind::Switch,
            playback: Some(playback),
            tuner_restored_bias_mute,
            tabs_plan: Some(tabs_plan),
            dropdown_plan: Some(dropdown_plan),
            auto_btn_sensitive: !self.setup_session.markers().is_empty(),
            ..SongActivationOutcome::default()
        }
    }

    fn refresh_loaded_song(
        &mut self,
        song: &SongInfo,
        preset_changed: bool,
    ) -> SongActivationOutcome {
        let loops_changed = self
            .setup_session
            .song()
            .is_some_and(|s| s.loops.as_slice() != song.loops.as_slice());
        self.setup_session.replace_active_song(song.clone());
        let marker_times = self
            .setup_session
            .markers()
            .iter()
            .map(|m| m.time)
            .collect();
        // Pure state sync; UpdateSceneMarkers never emits dirty flags or errors.
        let _ = self.playback.handle(PlaybackIntent::UpdateSceneMarkers {
            times: marker_times,
        });

        let prev_tab_sig = self.tabs_session.view_sig().map(|s| s.to_string());
        let had_tab_score = self.tabs_session.has_score();
        let has_coord_loops = song
            .loops
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some());
        let mut tabs_plan = if has_coord_loops {
            Some(self.load_song_tabs(false, false))
        } else {
            None
        };
        let tabs_changed = self.tabs_session.view_sig() != prev_tab_sig.as_deref()
            || self.tabs_session.has_score() != had_tab_score;
        let pb = self.playback.state();
        let should_sync_loops =
            loops_changed || (tabs_changed && pb.loop_enabled && pb.selected_loop_id.is_some());
        let playback = if should_sync_loops {
            Some(self.playback.handle(PlaybackIntent::SyncLoops {
                loops: self.resolve_loop_specs(&song.loops),
                seek_to_start: false,
            }))
        } else {
            None
        };

        if preset_changed {
            let tcfg = self.catalog.song_tabs_cfg(&song.slug);
            let pref = self
                .setup_session
                .active_tab_part_key()
                .and_then(|k| self.catalog.preferred_tabs_part(&song.slug, k));
            let dur = if self.playback.state().duration_s > 0.0 {
                self.playback.state().duration_s
            } else {
                song.duration
            };
            let part_plan =
                self.tabs_session
                    .apply_part_preference(pref, tcfg.default_part, &tcfg, dur);
            tabs_plan = Some(TabsUpdatePlan::merge_opt(tabs_plan, part_plan));
        }

        SongActivationOutcome {
            kind: SongActivationKind::Refresh,
            playback,
            tuner_restored_bias_mute: false,
            tabs_plan,
            dropdown_plan: None,
            rebuild_songs_rows: self.dropdowns.is_open(OverlayId::Songs),
            rebuild_edit_rows: self.dropdowns.is_open(OverlayId::Edit),
            rebuild_loop_rows: self.dropdowns.is_open(OverlayId::Looper) && loops_changed,
            refresh_tabs_widgets: self.dropdowns.is_tabs_open() && preset_changed,
            refresh_player_widgets: !should_sync_loops,
            auto_btn_sensitive: !self.setup_session.markers().is_empty(),
            run_auto_switch: preset_changed,
        }
    }

    pub fn count_in_source(&self) -> crate::count_in::BeatSource {
        use crate::count_in::BeatSource;
        let bpm = self.fallback_bpm();
        if self.tabs_session.has_real_score() {
            BeatSource::from_timing(self.tabs_session.timing(), bpm)
        } else {
            BeatSource::common_time(bpm)
        }
    }

    pub fn plan_practice_count_in(
        &self,
        target_s: f64,
        speed: f64,
    ) -> Option<crate::count_in::CountInPlan> {
        if !self.playback.state().loop_count_in {
            return None;
        }
        let silent = self.playback.state().loop_silent_count_in;
        let onsets = self.playback.engines().metronome.current_beats();
        Some(
            self.count_in_source()
                .plan(target_s, target_s, silent, speed, None)
                .with_onsets(&onsets),
        )
    }

    /// Refresh `PlayMetronome`'s beat schedule from the loaded **Tabs** and
    /// active **Song** without touching GTK.
    pub fn refresh_play_metronome_beats(&self) {
        let dur = if self.playback.state().duration_s > 0.0 {
            self.playback.state().duration_s
        } else {
            self.setup_session
                .song()
                .map(|s| s.duration)
                .unwrap_or(180.0)
        };
        let fb_bpm = self.fallback_bpm();
        let timing = self.tabs_session.timing();
        let has_tabs = self.tabs_session.has_real_score() && !timing.slots().is_empty();
        let base_beats = if has_tabs {
            timing.beat_schedule(fb_bpm, dur)
        } else {
            crate::tab_timing::fallback_schedule(fb_bpm, dur)
        };
        let slug = self
            .setup_session
            .song()
            .map(|s| s.slug.clone())
            .unwrap_or_default();
        let tab_sig = self.tabs_session.view_sig().unwrap_or_default();
        let cache_key = format!("{}|{}|{}", slug, has_tabs, tab_sig);
        let audio_path = self.setup_session.song().and_then(|s| {
            s.tracks
                .get("drums")
                .or_else(|| s.tracks.get("full"))
                .map(std::path::PathBuf::from)
        });
        self.playback
            .engines()
            .metronome
            .update_song_schedule(cache_key, base_beats, has_tabs, audio_path);
    }

    /// Ensure **Tabs** are loaded, resolve the selected saved **Loop** bounds,
    /// and start a **Count-In** atomically via `PlaybackRuntime`.
    pub fn start_loop_count_in(
        &mut self,
        loop_start_s: f64,
    ) -> (crate::count_in::CountInMode, TabsUpdatePlan) {
        let tabs_plan = self.load_song_tabs(false, true);
        let dur = if self.playback.state().duration_s > 0.0 {
            self.playback.state().duration_s
        } else {
            self.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
        };
        let has_coord = self.setup_session.song().is_some_and(|s| {
            s.loops
                .iter()
                .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
        });
        if has_coord {
            let _ = self.tabs_session.beat_grid(dur);
        }
        let tab_grid = self.tabs_session.cached_beat_grid();
        let sel_id = self.playback.state().selected_loop_id.clone();
        let (fresh_start_s, fresh_bounds) = sel_id
            .as_deref()
            .and_then(|id| {
                self.setup_session
                    .song()
                    .and_then(|s| s.loops.iter().find(|l| l.id == id))
            })
            .map(|l| {
                let bounds = crate::metronome::resolve_saved_loop_bounds(l, tab_grid);
                (bounds.0, Some(bounds))
            })
            .unwrap_or((loop_start_s, None));
        let source = self.count_in_source();
        let mode = self
            .playback
            .execute_loop_count_in(&source, fresh_start_s, fresh_bounds);
        (mode, tabs_plan)
    }

    /// Fallback BPM for synthetic **Tabs** and metronome schedules: the open
    /// **Recording Session**'s BPM, else 120.
    pub fn fallback_bpm(&self) -> f64 {
        let snap = self.playback.engines().recording.snapshot();
        if snap.slug.is_some() && snap.fallback_bpm > 0.0 {
            return snap.fallback_bpm;
        }
        crate::tab_timing::DEFAULT_TEMPO
    }

    /// Loads the active **Song**'s **Tabs** (or a synthetic empty score) into
    /// the Tabs session with the Preset's preferred **Part**; clears Tabs when
    /// no Song is active. Returns the plan for the UI to render.
    pub fn load_song_tabs(&mut self, force_reload: bool, sync_loop_player: bool) -> TabsUpdatePlan {
        let Some(song) = self.setup_session.song().cloned() else {
            return self.tabs_session.clear(None, None);
        };
        let tcfg = self.catalog.song_tabs_cfg(&song.slug);
        let (tab_path, mtime) = if tcfg.file.is_empty() {
            (None, None)
        } else {
            let p = self.catalog.tab_file_path(&tcfg.file);
            let m = crate::util::mtime_secs(&p);
            (Some(p), m)
        };
        let preset_part_pref = self
            .setup_session
            .active_tab_part_key()
            .and_then(|k| self.catalog.preferred_tabs_part(&song.slug, k));
        let pb = self.playback.state();
        let dur = if pb.duration_s > 0.0 {
            pb.duration_s
        } else {
            song.duration
        };
        let _ = self.tabs_session.set_transpose(pb.transpose);
        if let Some(tp) = tab_path {
            self.tabs_session.load_for_song(
                TabsLoadRequest {
                    song_slug: &song.slug,
                    tab_path: Some(tp),
                    mtime_secs: mtime,
                    tabs_cfg: &tcfg,
                    preset_part_pref,
                    force_reload,
                    duration_s: dur,
                },
                sync_loop_player,
            )
        } else {
            let bpm = self.fallback_bpm();
            self.tabs_session.load_empty_for_song(
                &song.slug,
                &song.title,
                dur,
                bpm,
                &song.default_inst,
                &tcfg,
                sync_loop_player,
                force_reload,
            )
        }
    }

    /// Persist a new **Loop** on the active **Song**, refresh `SetupSession`,
    /// and add it to `PlaybackRuntime`.
    pub fn add_active_song_loop(
        &mut self,
        item: crate::song_catalog::SavedLoop,
        seek: bool,
    ) -> Result<Option<RuntimeOutcome>, String> {
        let Some(slug) = self.setup_session.song().map(|s| s.slug.clone()) else {
            return Ok(None);
        };
        let saved = self
            .catalog
            .add_song_loop(&slug, item)
            .map_err(|e| e.to_string())?;
        self.setup_session.refresh_active_song_loops(&self.catalog);
        let outcome = saved.last().map(|l| {
            self.playback.handle(PlaybackIntent::AddLoop {
                loop_spec: LoopSpec {
                    id: l.id.clone(),
                    start_s: l.start_s,
                    end_s: l.end_s,
                },
                seek,
            })
        });
        Ok(outcome)
    }

    /// Persist updated bounds for a **Loop** on the active **Song**, refresh
    /// `SetupSession`, and nudge the selected **Loop** in `PlaybackRuntime`.
    pub fn update_active_song_loop(
        &mut self,
        next: crate::song_catalog::SavedLoop,
        is_start: bool,
    ) -> Result<Option<RuntimeOutcome>, String> {
        let Some(slug) = self.setup_session.song().map(|s| s.slug.clone()) else {
            return Ok(None);
        };
        let new_start_s = next.start_s;
        let new_end_s = next.end_s;
        let _saved = self
            .catalog
            .update_song_loop(&slug, next)
            .map_err(|e| e.to_string())?;
        self.setup_session.refresh_active_song_loops(&self.catalog);
        let outcome = self.playback.handle(PlaybackIntent::NudgeSelectedLoop {
            is_start,
            new_start_s,
            new_end_s,
        });
        Ok(Some(outcome))
    }

    /// Rename a **Loop** on the active **Song** and refresh `SetupSession`.
    /// Returns `Ok(true)` if the label changed and was persisted.
    pub fn rename_active_song_loop(
        &mut self,
        loop_id: &str,
        new_label: &str,
    ) -> Result<bool, String> {
        let trimmed = new_label.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let (Some(slug), Some(mut item)) = (
            self.setup_session.song().map(|s| s.slug.clone()),
            self.setup_session
                .song()
                .and_then(|s| s.loops.iter().find(|l| l.id == loop_id).cloned()),
        ) else {
            return Ok(false);
        };
        if item.label == trimmed {
            return Ok(false);
        }
        item.label = trimmed.to_string();
        let _saved = self
            .catalog
            .update_song_loop(&slug, item)
            .map_err(|e| e.to_string())?;
        self.setup_session.refresh_active_song_loops(&self.catalog);
        Ok(true)
    }

    /// Delete a **Loop** from the active **Song**, refresh `SetupSession`, and
    /// remove it from `PlaybackRuntime`.
    pub fn delete_active_song_loop(
        &mut self,
        loop_id: &str,
    ) -> Result<Option<RuntimeOutcome>, String> {
        let Some(slug) = self.setup_session.song().map(|s| s.slug.clone()) else {
            return Ok(None);
        };
        let _saved = self
            .catalog
            .delete_song_loop(&slug, loop_id)
            .map_err(|e| e.to_string())?;
        self.setup_session.refresh_active_song_loops(&self.catalog);
        let outcome = self.playback.handle(PlaybackIntent::DeleteLoop {
            loop_id: loop_id.to_string(),
        });
        Ok(Some(outcome))
    }

    /// Cycle a **Loop**'s **Mastery State** in `SongCatalog` and refresh
    /// `SetupSession` when `slug` is the active **Song**.
    /// Returns `(new_mastery, is_active_song)`.
    pub fn cycle_loop_mastery(
        &mut self,
        slug: &str,
        loop_id: &str,
    ) -> Result<(crate::song_catalog::MasteryState, bool), String> {
        let new_mastery = self.catalog.cycle_loop_mastery(slug, loop_id)?;
        let is_active = self.setup_session.song().is_some_and(|s| s.slug == slug);
        if is_active {
            self.setup_session.refresh_active_song_loops(&self.catalog);
        }
        Ok((new_mastery, is_active))
    }

    /// Resolve a **Practice Routine** item target against `SongCatalog`,
    /// `bias_library`, and `LickSession`.
    pub fn resolve_routine_target(
        &self,
        target: &RoutineItemTarget,
        fallback: Option<&str>,
    ) -> ResolvedTarget {
        let lick_fn = |id: &str| resolve_lick_target(self.licks.catalog(), id);
        let resolver = SongCatalogResolver::new(&self.catalog, &self.bias_library.presets)
            .with_lick_resolver(&lick_fn);
        resolver.resolve(target, fallback)
    }

    /// Count missing targets in a **Practice Routine** item list.
    pub fn count_missing_routine_items(&self, items: &[RoutineItem]) -> usize {
        let lick_fn = |id: &str| resolve_lick_target(self.licks.catalog(), id);
        let resolver = SongCatalogResolver::new(&self.catalog, &self.bias_library.presets)
            .with_lick_resolver(&lick_fn);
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

    /// Core transition 2: **Playlist** / **Practice Routine** advance (`delta < 0` prev, `delta >= 0` next).
    pub fn advance_active_session(&mut self, delta: i32) -> SessionAdvancePlan {
        self.refresh_bias_library();
        let lick_fn = |id: &str| resolve_lick_target(self.licks.catalog(), id);
        let resolver = SongCatalogResolver::new(&self.catalog, &self.bias_library.presets)
            .with_lick_resolver(&lick_fn);
        let (routine_effects, playlist_effects) = match self.session_mgr.active_mut() {
            ActiveSession::Routine(r) => {
                let re = if delta < 0 {
                    r.prev(&resolver)
                } else {
                    r.next(&resolver)
                };
                (re, Vec::new())
            }
            ActiveSession::Playlist(p) => {
                let step = if delta < 0 { -1 } else { 1 };
                (Vec::new(), p.advance(step, &resolver))
            }
            ActiveSession::None => (Vec::new(), Vec::new()),
        };
        let has_active = !matches!(self.session_mgr.active(), ActiveSession::None);
        SessionAdvancePlan {
            routine_effects,
            playlist_effects,
            refresh_dock: has_active,
            refresh_practice_hub_btn: has_active,
        }
    }

    /// Tick an active **Practice Routine** timer or step an active **Playlist**
    /// on rising `eof_seq` edges.
    pub fn poll_sessions(&mut self, dt_s: f64, eof_seq: u64) -> SessionPollPlan {
        let eof_changed = eof_seq != self.routines.last_eof_seq;
        self.routines.last_eof_seq = eof_seq;
        let resolver = SongCatalogResolver::new(&self.catalog, &self.bias_library.presets);
        match self.session_mgr.active_mut() {
            ActiveSession::Routine(r) => SessionPollPlan {
                routine_effects: r.tick(dt_s),
                playlist_effects: Vec::new(),
                refresh_dock: true,
            },
            ActiveSession::Playlist(p) if eof_changed && !p.is_stopped() => SessionPollPlan {
                routine_effects: Vec::new(),
                playlist_effects: p.on_song_eof(eof_seq, &resolver),
                refresh_dock: true,
            },
            _ => SessionPollPlan::default(),
        }
    }

    /// Load a **Playlist** **Song** in-band, preserve or fall back to canonical
    /// lowercase `"full"` **Audio Mix**, reset requested parameters, seek to
    /// `0.0`, and start playback.
    pub fn load_playlist_song_and_play(
        &mut self,
        song_slug: &str,
        preserve_audio_mix: bool,
        reset_transpose: bool,
        reset_speed: bool,
        disable_looper: bool,
    ) -> PlaylistLoadOutcome {
        let prev_mode = self.playback.state().mix_mode.clone();
        let switch_plan = self.switch_song(
            song_slug,
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            NavigationOrigin::InBandRoutine,
            true,
            true,
        );
        let mut playback = RuntimeOutcome::default();
        if disable_looper {
            let out = self
                .playback
                .handle(PlaybackIntent::SetLoopEnabled { enabled: false });
            playback.merge(out);
        }
        if reset_transpose {
            let out = self.playback.handle(PlaybackIntent::SetTranspose {
                semitones: crate::mpv::DEFAULT_TRANSPOSE,
            });
            playback.merge(out);
        }
        if reset_speed {
            let out = self.playback.handle(PlaybackIntent::SetLoopSpeed {
                speed: 1.0,
                source: crate::playback_coordinator::SpeedChangeSource::Reset,
            });
            playback.merge(out);
        }
        if preserve_audio_mix && !prev_mode.is_empty() {
            let has_mode = self
                .setup_session
                .song()
                .is_some_and(|s| s.tracks.contains_key(&prev_mode));
            let mode = if has_mode {
                prev_mode
            } else {
                "full".to_string()
            };
            let out = self
                .playback
                .handle(PlaybackIntent::SetAudioMix { mix_mode: mode });
            playback.merge(out);
        }
        let seek_out = self
            .playback
            .handle(PlaybackIntent::SeekTo { target_s: 0.0 });
        playback.merge(seek_out);
        if !self.playback.state().playing {
            let play_out = self.playback.handle(PlaybackIntent::TogglePlay {
                practice_popover_open: false,
            });
            playback.merge(play_out);
        }
        PlaylistLoadOutcome {
            switch_plan,
            playback,
        }
    }

    /// Load a **Practice Routine** item paused in-band (without auto-pausing
    /// the active **Practice Routine**).
    pub fn load_routine_item_paused(
        &mut self,
        target: &RoutineItemTarget,
        preset_override: Option<&PresetOverride>,
    ) -> RoutineItemLoadOutcome {
        let mut playback = self.playback.handle(PlaybackIntent::CancelLoopCountIn);
        let activation_target = match preset_override {
            Some(PresetOverride::Preset(uuid)) => {
                ActivationTarget::StandalonePresetByUuid(uuid.clone())
            }
            Some(PresetOverride::PresetSet(id)) => ActivationTarget::PresetSetById(id.clone()),
            None => ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
        };
        let skip_if_same = preset_override.is_none();
        let mut switch_plan = None;
        let mut enter_lick = None;
        let mut missing_lick_id = None;

        match target {
            RoutineItemTarget::Song { song_slug } => {
                switch_plan = Some(self.switch_song(
                    song_slug,
                    activation_target,
                    NavigationOrigin::InBandRoutine,
                    skip_if_same,
                    true,
                ));
                let lo = self
                    .playback
                    .handle(PlaybackIntent::SetLoopEnabled { enabled: false });
                playback.merge(lo);
                if self.playback.state().playing {
                    let p = self.playback.handle(PlaybackIntent::TogglePlay {
                        practice_popover_open: false,
                    });
                    playback.merge(p);
                }
                let s = self
                    .playback
                    .handle(PlaybackIntent::SeekTo { target_s: 0.0 });
                playback.merge(s);
            }
            RoutineItemTarget::Loop {
                song_slug,
                loop_id,
                start_ramp: _,
            } => {
                switch_plan = Some(self.switch_song(
                    song_slug,
                    activation_target,
                    NavigationOrigin::InBandRoutine,
                    skip_if_same,
                    true,
                ));
                if !self.playback.state().loop_enabled {
                    let lo = self
                        .playback
                        .handle(PlaybackIntent::SetLoopEnabled { enabled: true });
                    playback.merge(lo);
                }
                if self.playback.state().selected_loop_id.as_deref() != Some(loop_id.as_str()) {
                    let sel = self.playback.handle(PlaybackIntent::SelectLoop {
                        loop_id: loop_id.clone(),
                    });
                    playback.merge(sel);
                }
                if self.playback.state().playing {
                    let p = self.playback.handle(PlaybackIntent::TogglePlay {
                        practice_popover_open: false,
                    });
                    playback.merge(p);
                }
            }
            RoutineItemTarget::Lick { lick_id } => {
                let lick = self
                    .licks
                    .catalog()
                    .licks
                    .iter()
                    .find(|l| l.id == *lick_id)
                    .cloned();
                if let Some(l) = lick {
                    match self.enter_lick_mode(&l) {
                        Ok(out) => {
                            playback.merge(out.playback.clone());
                            enter_lick = Some(out);
                            if self.playback.state().playing {
                                let p = self.playback.handle(PlaybackIntent::TogglePlay {
                                    practice_popover_open: false,
                                });
                                playback.merge(p);
                            }
                        }
                        Err(e) => {
                            eprintln!("routine: failed to enter lick '{lick_id}': {e}");
                            missing_lick_id = Some(lick_id.clone());
                        }
                    }
                } else {
                    eprintln!("routine: missing lick id {lick_id}");
                    missing_lick_id = Some(lick_id.clone());
                }
            }
        }

        RoutineItemLoadOutcome {
            switch_plan,
            enter_lick,
            playback,
            missing_lick_id,
        }
    }

    /// Jump from **Repertoire** directly to a saved **Loop**, notifying OOB
    /// navigation with `(slug, Some(loop_id))`.
    pub fn jump_to_repertoire_loop(
        &mut self,
        slug: &str,
        loop_id: &str,
        start_s: f64,
    ) -> RepertoireJumpOutcome {
        let (oob_changed, oob_close_queue) =
            apply_out_of_band_navigation(&mut self.session_mgr, slug, Some(loop_id));
        let active_slug = self.setup_session.song().map(|s| s.slug.as_str());
        let reload_song = self.in_lick_mode() || active_slug != Some(slug);
        let already_selected =
            !reload_song && self.playback.state().selected_loop_id.as_deref() == Some(loop_id);
        let switch_plan = reload_song.then(|| {
            self.switch_song(
                slug,
                ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                NavigationOrigin::InBandRoutine,
                false,
                true,
            )
        });
        let mut playback = RuntimeOutcome::default();
        if reload_song || !self.playback.state().loop_enabled {
            let lo = self
                .playback
                .handle(PlaybackIntent::SetLoopEnabled { enabled: true });
            playback.merge(lo);
        }
        if reload_song || !already_selected {
            let sel = self.playback.handle(PlaybackIntent::SelectLoop {
                loop_id: loop_id.to_string(),
            });
            playback.merge(sel);
        }
        if playback.start_count_in_at.is_none()
            && !self.playback.engines().metronome.is_count_in_active()
        {
            let s = self
                .playback
                .handle(PlaybackIntent::SeekTo { target_s: start_s });
            playback.merge(s);
            if !self.playback.state().playing {
                let p = self.playback.handle(PlaybackIntent::TogglePlay {
                    practice_popover_open: false,
                });
                playback.merge(p);
            }
        }
        RepertoireJumpOutcome {
            oob_changed,
            oob_close_queue,
            switch_plan,
            playback,
        }
    }

    /// Core transition 3: **Instrument Detection** switch (`Bass` <-> `Guitar`).
    ///
    /// Aligns `SetupSession`, **Audio Mix** mode, **Tabs** **Part** preference,
    /// and **Re-Tuning** slot using the injected `BiasLibrarySnapshot` without
    /// touching GTK widgets or `BiasLibrary::global()`.
    ///
    /// Callers that execute the returned UI/audio side effects must hold
    /// `self.inst_detect.enter_apply_switch()` across both this call and those
    /// side effects so automatic updates are not treated as manual overrides.
    pub fn apply_detected_instrument_switch(
        &mut self,
        inst: DetectedInstrument,
    ) -> InstrumentSwitchPlan {
        self.refresh_bias_library();
        let bias = &self.bias_library;
        let setup_plan = self.setup_session.switch_for_detected_instrument(
            &self.catalog,
            &bias.presets,
            inst.as_str(),
            |uuid| bias.resolve_bias_scene(uuid),
        );
        let exited_lick_mode = self.in_lick_mode() || self.setup_session.in_lick_mode();
        let loaded_differs = self
            .setup_session
            .song()
            .is_some_and(|s| is_song_switch(self.loaded_song.as_ref(), s));
        let mut activation =
            if setup_plan.song_loaded.is_some() || exited_lick_mode || loaded_differs {
                if exited_lick_mode {
                    self.licks.clear_mode_state();
                }
                match setup_plan
                    .song_loaded
                    .clone()
                    .or_else(|| self.setup_session.song().cloned())
                {
                    Some(song) => self.activate_loaded_song_with(
                        &song,
                        SongActivationOptions {
                            force_switch: exited_lick_mode,
                        },
                    ),
                    None => SongActivationOutcome::default(),
                }
            } else {
                let marker_times = self
                    .setup_session
                    .markers()
                    .iter()
                    .map(|m| m.time)
                    .collect();
                let _ = self.playback.handle(PlaybackIntent::UpdateSceneMarkers {
                    times: marker_times,
                });
                let mut tabs_plan = None;
                if (setup_plan.preferred_tab_part.is_some() || setup_plan.clear_tab_part_to_default)
                    && let Some(song) = self.setup_session.song().cloned()
                {
                    let tcfg = self.catalog.song_tabs_cfg(&song.slug);
                    let dur = if self.playback.state().duration_s > 0.0 {
                        self.playback.state().duration_s
                    } else {
                        song.duration
                    };
                    let part_plan = self.tabs_session.apply_part_preference(
                        setup_plan.preferred_tab_part,
                        song.tabs.default_part,
                        &tcfg,
                        dur,
                    );
                    tabs_plan = Some(part_plan);
                }
                SongActivationOutcome {
                    kind: SongActivationKind::Refresh,
                    tabs_plan,
                    auto_btn_sensitive: !self.setup_session.markers().is_empty(),
                    ..SongActivationOutcome::default()
                }
            };
        let cur_mix = self.playback.state().mix_mode.clone();
        let switch_plan = plan_instrument_switch(
            inst,
            &cur_mix,
            |k| {
                self.setup_session
                    .song()
                    .is_some_and(|s| s.tracks.contains_key(k))
            },
            self.tuner.tuning_bass_midi(),
            self.tuner.tuning_guitar_midi(),
        );
        let tabs_plan = self.setup_session.song().cloned().map(|song| {
            let tcfg = self.catalog.song_tabs_cfg(&song.slug);
            let preset_pref = setup_plan.preferred_tab_part.or_else(|| {
                self.setup_session
                    .active_setup()
                    .tab_part_key()
                    .and_then(|k| self.catalog.preferred_tabs_part(&song.slug, k))
            });
            let dur = if self.playback.state().duration_s > 0.0 {
                self.playback.state().duration_s
            } else {
                song.duration
            };
            let inst_plan = self.tabs_session.apply_instrument_part_preference(
                preset_pref,
                inst.as_str(),
                song.tabs.default_part,
                &tcfg,
                dur,
            );
            TabsUpdatePlan::merge_opt(activation.tabs_plan.take(), inst_plan)
        });
        activation.tabs_plan = tabs_plan.or(activation.tabs_plan);
        let next_tuning_midi =
            is_valid_tuning(&switch_plan.next_tuning_midi).then_some(switch_plan.next_tuning_midi);
        InstrumentSwitchPlan {
            #[cfg(test)]
            instrument: Some(inst),
            exited_lick_mode,
            setup_plan,
            activation,
            next_mix_mode: switch_plan.next_mix_mode.map(str::to_string),
            next_tuning_midi,
            next_tuning_fold_octaves: self.tuner.fold_octaves(),
            refresh_tabs_widgets: true,
            refresh_player_widgets: true,
        }
    }

    /// Synchronize scene markers and optional **Tabs** **Part** preference
    /// after a `SetupPlan` that did not reload the **Song**.
    pub fn sync_after_setup_plan(&mut self, plan: &SetupPlan) -> SongActivationOutcome {
        let marker_times = self
            .setup_session
            .markers()
            .iter()
            .map(|m| m.time)
            .collect();
        let playback = self.playback.handle(PlaybackIntent::UpdateSceneMarkers {
            times: marker_times,
        });
        let tabs_plan = if (plan.preferred_tab_part.is_some() || plan.clear_tab_part_to_default)
            && let Some(song) = self.setup_session.song().cloned()
        {
            let tcfg = self.catalog.song_tabs_cfg(&song.slug);
            let dur = if self.playback.state().duration_s > 0.0 {
                self.playback.state().duration_s
            } else {
                song.duration
            };
            Some(self.tabs_session.apply_part_preference(
                plan.preferred_tab_part,
                song.tabs.default_part,
                &tcfg,
                dur,
            ))
        } else {
            None
        };
        SongActivationOutcome {
            kind: SongActivationKind::Refresh,
            playback: Some(playback),
            tabs_plan,
            auto_btn_sensitive: !self.setup_session.markers().is_empty(),
            ..SongActivationOutcome::default()
        }
    }

    /// Core transition 4: stop an active **Take** preview via `PlaybackRuntime`.
    pub fn stop_take_preview(&mut self) -> RuntimeOutcome {
        self.playback.handle(PlaybackIntent::StopRecordingPreview)
    }

    /// Enter **Lick** mode: validates the audio file, captures the return-**Song**
    /// context in `SetupSession`, updates `LickSession` and `PlaybackRuntime`,
    /// and loads the single-track Lick audio into the player.
    pub fn enter_lick_mode(&mut self, lick: &Lick) -> Result<EnterLickOutcome, String> {
        let audio_path = self.licks.lick_audio_path(lick);
        if !audio_path.is_file() {
            return Err(format!("Missing audio file: {}", lick.file));
        }
        self.refresh_bias_library();
        let prev_mix = self.playback.state().mix_mode.clone();
        if !self.in_lick_mode() {
            self.licks.record_saved_song_mode_if_unset(&prev_mix);
        }
        let playhead_s = self.playback.state().position_s;
        let midi_switch = self.setup_session.enter_lick_mode(
            &self.bias_library.presets,
            playhead_s,
            lick.preset_uuid.as_deref(),
        );
        let dur = lick.duration_s.max(0.1);
        let lick_slug = format!("lick:{}", lick.id);
        self.loaded_song = None;
        self.licks.set_active_lick(lick.clone());
        self.licks.ephemeral_loop_draft_mut().clear();

        let mut playback = self.playback.handle(PlaybackIntent::EnterLickMode {
            lick_id: lick.id.clone(),
            duration_s: dur,
        });
        let clear = self.playback.handle(PlaybackIntent::ClearLickEphemeralLoop);
        playback.merge(clear);

        let mut tracks = BTreeMap::new();
        tracks.insert("full".to_string(), audio_path.to_string_lossy().to_string());
        self.playback
            .engines_mut()
            .player
            .load_song(&lick_slug, tracks, dur);

        Ok(EnterLickOutcome {
            midi_switch,
            playback,
        })
    }

    /// Exit **Lick** mode and restore the saved return **Song**, **Audio Mix**,
    /// and **Playhead** into `AppState` and the player.
    pub fn exit_lick_mode_to_return_song(&mut self) -> ExitLickOutcome {
        let stop_preview = self.playback.handle(PlaybackIntent::StopLickPreview);
        let saved_mode = self.licks.take_saved_song_mode();
        self.licks.clear_mode_state();
        self.refresh_bias_library();

        let bias = &self.bias_library;
        let (ctx_opt, setup_plan) =
            self.setup_session
                .exit_lick_mode(&self.catalog, &bias.presets, |uuid| {
                    bias.resolve_bias_scene(uuid)
                });
        let Some(ctx) = ctx_opt else {
            return ExitLickOutcome {
                setup_plan,
                playback: Some(stop_preview),
                restored_song: false,
            };
        };
        let Some(song) = setup_plan
            .song_loaded
            .clone()
            .or_else(|| self.setup_session.song().cloned())
        else {
            return ExitLickOutcome {
                setup_plan,
                playback: Some(stop_preview),
                restored_song: false,
            };
        };

        let restored_mix = saved_mode
            .filter(|m| song.tracks.contains_key(m))
            .or_else(|| song.tracks.contains_key("full").then(|| "full".to_string()))
            .or_else(|| song.tracks.keys().next().cloned())
            .unwrap_or_else(|| "full".to_string());
        let clamped_pos = if song.duration > 0.0 && ctx.playhead_s.is_finite() {
            ctx.playhead_s.clamp(0.0, (song.duration - 0.1).max(0.0))
        } else {
            0.0
        };
        let snapshot = self.build_song_snapshot(&song);
        self.playback.engines_mut().player.load_song(
            &song.slug,
            song.tracks.clone(),
            song.duration,
        );
        self.loaded_song = Some(LoadedSongState::from_song(&song));
        self.mix_inst = pick_default_mix_instrument(&song.default_inst, &song.tracks);
        self.sync_practice_engine_tracks(&song);

        let mut playback = self.playback.handle(PlaybackIntent::ExitLickMode {
            song: snapshot,
            mix_mode: restored_mix,
            position_s: clamped_pos,
        });
        playback.merge(stop_preview);
        ExitLickOutcome {
            setup_plan,
            playback: Some(playback),
            restored_song: true,
        }
    }

    /// Clear **Lick** mode state without restoring a return **Song** (used when
    /// switching directly to another **Song**).
    pub fn clear_lick_mode(&mut self) -> RuntimeOutcome {
        let outcome = self.playback.handle(PlaybackIntent::StopLickPreview);
        self.playback.clear_lick_mode();
        self.setup_session.clear_lick_mode();
        self.licks.clear_mode_state();
        outcome
    }

    /// Delete a **Lick** from the **Lick Library**; if it is currently active
    /// in **Lick** mode, exit **Lick** mode cleanly back to the return **Song**
    /// before deleting so no mode flag drifts.
    pub fn delete_lick(
        &mut self,
        lick_id: &str,
    ) -> Result<(Lick, Option<ExitLickOutcome>), String> {
        let was_active = self.licks.active_lick().is_some_and(|l| l.id == lick_id);
        let exit = if was_active {
            Some(self.exit_lick_mode_to_return_song())
        } else {
            None
        };
        let removed = self.licks.delete(lick_id)?;
        Ok((removed, exit))
    }

    fn apply_lick_ab_command(&mut self, cmd: LickAbCommand) -> Option<RuntimeOutcome> {
        match cmd {
            LickAbCommand::MarkOnly(_) | LickAbCommand::NoOp => None,
            LickAbCommand::SetRange {
                start_s,
                end_s,
                seek,
            } => Some(self.playback.handle(PlaybackIntent::SetLickEphemeralLoop {
                start_s,
                end_s,
                seek,
            })),
            LickAbCommand::Clear => {
                Some(self.playback.handle(PlaybackIntent::ClearLickEphemeralLoop))
            }
        }
    }

    pub fn lick_set_loop_a(&mut self) -> Option<RuntimeOutcome> {
        if !self.in_lick_mode() {
            return None;
        }
        let pos = self.playback.state().position_s;
        let dur = self.playback.state().duration_s;
        let active = self.playback.state().loop_range;
        let cmd = self
            .licks
            .ephemeral_loop_draft_mut()
            .set_a(pos, dur, active);
        self.apply_lick_ab_command(cmd)
    }

    pub fn lick_set_loop_b(&mut self) -> Option<RuntimeOutcome> {
        if !self.in_lick_mode() {
            return None;
        }
        let pos = self.playback.state().position_s;
        let dur = self.playback.state().duration_s;
        let active = self.playback.state().loop_range;
        let cmd = self
            .licks
            .ephemeral_loop_draft_mut()
            .set_b(pos, dur, active);
        self.apply_lick_ab_command(cmd)
    }

    pub fn lick_clear_loop(&mut self) -> Option<RuntimeOutcome> {
        if !self.in_lick_mode() {
            return None;
        }
        self.licks.ephemeral_loop_draft_mut().clear();
        Some(self.playback.handle(PlaybackIntent::ClearLickEphemeralLoop))
    }

    pub fn lick_nudge_loop(&mut self, is_start: bool, delta_s: f64) -> Option<RuntimeOutcome> {
        if !self.in_lick_mode() {
            return None;
        }
        let active = self.playback.state().loop_range;
        let dur = self.playback.state().duration_s;
        let cmd = self
            .licks
            .ephemeral_loop_draft_mut()
            .nudge(active, is_start, delta_s, dur);
        self.apply_lick_ab_command(cmd)
    }

    /// Returns `true` when a catalog or audio-mix reload is deferred waiting
    /// for recording and/or playback to stop.
    pub fn has_pending_catalog_reload(&self) -> bool {
        self.pending_catalog_reload.is_some()
    }

    fn queue_pending_catalog_reload(&mut self, slug: Option<&str>, audio_reload_only: bool) {
        let incoming_slug = slug.map(str::to_string);
        match self.pending_catalog_reload.as_mut() {
            Some(existing) => {
                if existing.slug != incoming_slug {
                    existing.slug = None;
                }
                existing.audio_reload_only = existing.audio_reload_only && audio_reload_only;
            }
            None => {
                self.pending_catalog_reload = Some(PendingCatalogReload {
                    slug: incoming_slug,
                    audio_reload_only,
                });
            }
        }
    }

    /// Core transition 5: refresh `SongCatalog` from disk and plan live UI updates.
    ///
    /// Thin wrapper around [`AppState::reload_catalog_with`] with
    /// `practice_capturing = false`.
    pub fn reload_catalog(&mut self, target_slug: Option<&str>) -> CatalogReloadPlan {
        self.reload_catalog_with(target_slug, false)
    }

    /// Refresh `SongCatalog` from disk while respecting active playback and
    /// live **Recording Session** (including in-player practice capture) safety:
    ///
    /// - On `songs.json` read/parse error, preserves all in-memory state and
    ///   returns a no-op plan carrying `catalog_error`.
    /// - When recording is active, defers the active-**Song** reload in
    ///   `pending_catalog_reload` without disturbing capture, tabs, setup, or
    ///   playback state.
    /// - When playback is active (and not recording), refreshes non-disruptive
    ///   catalog and metadata views immediately (`sync_loop_player = false`,
    ///   `seek_to_start = false`) and defers `player.load_song` if audio tracks
    ///   or duration changed.
    pub fn reload_catalog_with(
        &mut self,
        target_slug: Option<&str>,
        practice_capturing: bool,
    ) -> CatalogReloadPlan {
        self.refresh_bias_library();
        let recording_active =
            self.playback.engines().recording.snapshot().is_capturing || practice_capturing;
        let playback_active = self.playback.state().playing;
        let normalized_slug = target_slug.map(str::trim).filter(|s| !s.is_empty());

        if recording_active {
            self.queue_pending_catalog_reload(normalized_slug, false);
            if let Err(err) = self.catalog.try_refresh() {
                return CatalogReloadPlan {
                    catalog_error: Some(err),
                    deferred_for_recording: true,
                    ..CatalogReloadPlan::default()
                };
            }
            return CatalogReloadPlan {
                refresh_songs_dialog: true,
                deferred_for_recording: true,
                ..CatalogReloadPlan::default()
            };
        }

        if let Err(err) = self.catalog.try_refresh() {
            return CatalogReloadPlan {
                catalog_error: Some(err),
                ..CatalogReloadPlan::default()
            };
        }

        let active_slug = if self.in_lick_mode() {
            None
        } else {
            self.setup_session.song().map(|s| s.slug.clone())
        };
        let matches_active = active_slug
            .as_deref()
            .is_some_and(|cur| normalized_slug.is_none() || normalized_slug == Some(cur));

        if !matches_active {
            return CatalogReloadPlan {
                refresh_songs_dialog: true,
                ..CatalogReloadPlan::default()
            };
        }

        let cur_slug = active_slug.expect("matches_active implies active_slug is Some");
        let timeline_inst = self.setup_session.timeline_inst().to_string();
        let Some(refreshed_song) =
            self.catalog
                .load_song_by_slug(&cur_slug, &self.bias_library.presets, &timeline_inst)
        else {
            return CatalogReloadPlan {
                refresh_songs_dialog: true,
                active_song_removed: true,
                ..CatalogReloadPlan::default()
            };
        };

        let needs_audio_reload = self.loaded_song.as_ref().is_none_or(|cur| {
            cur.slug != refreshed_song.slug
                || (cur.duration - refreshed_song.duration).abs() > f64::EPSILON
                || cur.tracks != refreshed_song.tracks
        });

        let setup_plan = self
            .setup_session
            .reconcile_after_catalog_change(&self.catalog, &self.bias_library.presets);
        let marker_times = self
            .setup_session
            .markers()
            .iter()
            .map(|m| m.time)
            .collect();
        let _ = self.playback.handle(PlaybackIntent::UpdateSceneMarkers {
            times: marker_times,
        });

        let (audio_reloaded, deferred_audio_reload) = if needs_audio_reload {
            if playback_active {
                self.queue_pending_catalog_reload(normalized_slug, true);
                (false, true)
            } else {
                self.playback.engines_mut().player.load_song(
                    &refreshed_song.slug,
                    refreshed_song.tracks.clone(),
                    refreshed_song.duration,
                );
                self.loaded_song = Some(LoadedSongState::from_song(&refreshed_song));
                (true, false)
            }
        } else {
            (false, false)
        };
        if !audio_reloaded && let Some(loaded) = self.loaded_song.as_mut() {
            loaded.title = refreshed_song.title.clone();
        }
        if audio_reloaded {
            self.sync_practice_engine_tracks(&refreshed_song);
        }

        let tabs_plan = self.load_song_tabs(true, !playback_active);

        let loops = self.resolve_loop_specs(&refreshed_song.loops);
        let playback = self.playback.handle(PlaybackIntent::SyncLoops {
            loops,
            seek_to_start: false,
        });

        let auto_btn_sensitive = !self.setup_session.markers().is_empty();
        CatalogReloadPlan {
            catalog_error: None,
            refresh_songs_dialog: true,
            active_song_reloaded: true,
            active_song_removed: false,
            audio_reloaded,
            deferred_for_recording: false,
            deferred_audio_reload,
            setup_plan: Some(setup_plan),
            tabs_plan: Some(tabs_plan),
            playback: Some(playback),
            rebuild_edit_rows: true,
            rebuild_loop_rows: true,
            refresh_tabs_widgets: true,
            refresh_player_widgets: true,
            auto_btn_sensitive,
        }
    }

    /// Flush any deferred catalog or audio-mix reload once recording and (for
    /// audio-only deferrals) playback have stopped.
    pub fn flush_deferred_catalog_reload(
        &mut self,
        practice_capturing: bool,
    ) -> Option<CatalogReloadPlan> {
        let pending = self.pending_catalog_reload.as_ref()?;
        let recording_active =
            self.playback.engines().recording.snapshot().is_capturing || practice_capturing;
        let playback_active = self.playback.state().playing;
        if recording_active || (pending.audio_reload_only && playback_active) {
            return None;
        }
        let pending = self.pending_catalog_reload.take()?;
        Some(self.reload_catalog_with(pending.slug.as_deref(), practice_capturing))
    }
}

#[cfg(test)]
#[path = "app_state_tests.rs"]
mod tests;
