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
use crate::lick_library::LickCatalog;
use crate::playback_coordinator::{
    LoopSpec, PlayModePlayerAdapter, PlaybackIntent, PlaybackRuntime, RuntimeOutcome, SongSnapshot,
};
use crate::practice_routine::{
    ActiveSession, AutoPauseReason, PlaylistEffect, PracticeSessionManager, ResolvedTarget,
    RoutineEffect, RoutineItem, RoutineItemTarget, SongCatalogResolver,
};
use crate::retune::is_valid_tuning;
use crate::setup_session::{ActivationRequest, ActivationTarget, SetupPlan, SetupSession};
use crate::song_catalog::pick_default_mix_instrument;
use crate::song_catalog::{ALL_TRACK_MODES, SongCatalog, SongInfo};
use crate::tabs_session::TabsLoadRequest;
use crate::tabs_session::{TabsSession, TabsUpdatePlan};
use crate::toolbar_dropdowns::{DropdownPlan, OverlayId, ToolbarDropdownManager};
use crate::tuner_session::TunerSession;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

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
    pub tabs_plan: Option<TabsUpdatePlan>,
    pub refresh_tabs_widgets: bool,
    pub refresh_player_widgets: bool,
}

/// Production dependencies assembled by `src/ui/run.rs` for [`AppState::from_parts`].
pub struct AppStateParts<P> {
    pub catalog: SongCatalog,
    pub bias_library: BiasLibrarySnapshot,
    pub setup_session: SetupSession,
    pub tabs_session: TabsSession,
    pub tuner: TunerSession,
    pub inst_detect: InstrumentDetector,
    pub playback: PlaybackRuntime<P>,
    pub lick_catalog: LickCatalog,
    pub session_mgr: PracticeSessionManager,
    pub audio_settings: Arc<AudioMixSettings>,
}

/// Bundle of headless adapters for [`AppState::new_headless`].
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

/// Pure-Rust, GTK-free application state owning core domain coordinators and
/// `PlaybackRuntime<P>`.
pub struct AppState<P: PlayModePlayerAdapter> {
    pub catalog: SongCatalog,
    pub bias_library: BiasLibrarySnapshot,
    pub setup_session: SetupSession,
    pub loaded_song: Option<LoadedSongState>,
    /// Instrument whose **Audio Mixes** the Audio Mix controls target.
    pub mix_inst: String,
    pub dropdowns: ToolbarDropdownManager,
    pub tabs_session: TabsSession,
    pub tuner: TunerSession,
    pub inst_detect: InstrumentDetector,
    pub playback: PlaybackRuntime<P>,
    pub lick_catalog: LickCatalog,
    pub in_lick_mode: bool,
    pub session_mgr: PracticeSessionManager,
    pub audio_settings: Arc<AudioMixSettings>,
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

impl<P: PlayModePlayerAdapter> AppState<P> {
    /// Construct a production `AppState` from initialized subsystems.
    pub fn from_parts(parts: AppStateParts<P>) -> Self {
        Self {
            catalog: parts.catalog,
            bias_library: parts.bias_library,
            setup_session: parts.setup_session,
            loaded_song: None,
            mix_inst: "bass".to_string(),
            dropdowns: ToolbarDropdownManager::default(),
            tabs_session: parts.tabs_session,
            tuner: parts.tuner,
            inst_detect: parts.inst_detect,
            playback: parts.playback,
            lick_catalog: parts.lick_catalog,
            in_lick_mode: false,
            session_mgr: parts.session_mgr,
            audio_settings: parts.audio_settings,
        }
    }

    /// Construct a headless `AppState` with zero GTK initialization.
    #[cfg(test)]
    pub fn new_headless(deps: HeadlessAppDeps<P>) -> Self {
        use crate::audio_io::{DryDiHub, WetAudioHub};
        use crate::bias_audio::InstrumentAudioWorker;
        use crate::lick_library::LickPreviewController;
        use crate::metronome::PlayMetronome;
        use crate::mpv::MpvPlayer;
        use crate::playback_coordinator::PlaybackEngines;
        use crate::practice_rec::{BackingTracks, PracticeRecEngine};
        use crate::rec_controller::RecordingController;
        use crate::recall_buffer::RecallAuditionPlayer;
        use crate::tuner_session::TunerSessionConfig;
        use std::sync::Mutex;

        let audio_settings = Arc::new(AudioMixSettings::default());
        let wet_hub = WetAudioHub::new(deps.capture_io.clone(), crate::audio_io::CHUNK_FRAMES);
        let di_port_shared = Arc::new(Mutex::new(deps.di_port.clone()));
        let dry_hub = DryDiHub::new(
            deps.capture_io.clone(),
            crate::audio_io::CHUNK_FRAMES,
            di_port_shared,
        );
        let inst_audio = InstrumentAudioWorker::with_adapter(deps.instrument_audio.clone(), |_| {});
        let tuner = TunerSession::new(
            TunerSessionConfig::default(),
            dry_hub.clone(),
            deps.instrument_audio.clone(),
            inst_audio,
        );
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
        let engines = PlaybackEngines {
            player: deps.player,
            metronome: PlayMetronome::with_audio_io(
                MpvPlayer::new(),
                audio_settings.clone(),
                deps.playback_io.clone(),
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
            setup_session: SetupSession::new(deps.auto_switch),
            tabs_session: TabsSession::new(),
            tuner,
            inst_detect,
            playback,
            lick_catalog: LickCatalog::default(),
            session_mgr: PracticeSessionManager::new(),
            audio_settings,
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
        let (oob_changed, oob_close_queue) = if origin == NavigationOrigin::UserNavigation {
            apply_out_of_band_navigation(&mut self.session_mgr, song_slug, None)
        } else {
            (false, false)
        };
        let exited_lick_mode = self.in_lick_mode || self.setup_session.in_lick_mode();
        if exited_lick_mode {
            self.in_lick_mode = false;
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

    /// Activates an already resolved **Song** with explicit switch/refresh options.
    pub fn activate_loaded_song_with(
        &mut self,
        song: &SongInfo,
        opts: SongActivationOptions,
    ) -> SongActivationOutcome {
        if !opts.force_switch && !is_song_switch(self.loaded_song.as_ref(), song) {
            return self.refresh_loaded_song(song, false);
        }
        let snapshot = SongSnapshot {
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
            loops: song
                .loops
                .iter()
                .map(|l| LoopSpec {
                    id: l.id.clone(),
                    start_s: l.start_s,
                    end_s: l.end_s,
                })
                .collect(),
        };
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
        playback.dirty |= transpose.dirty;

        // Teardown of the previous Song's engines. `PlayMetronome::stop` also
        // cancels any pending or running Count-In.
        self.playback.engines().recording.close_session();
        self.playback.engines().metronome.stop();
        let tuner_restored_bias_mute = self.tuner.stop_and_restore_bias_mute();

        self.setup_session.replace_active_song(song.clone());
        self.dropdowns.set_tabs_open(false);
        let _ = self.tabs_session.clear(None, None);
        let tabs_plan = self.load_song_tabs(false, true);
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
            let tab_grid = if has_coord_loops {
                self.tabs_session.cached_beat_grid()
            } else {
                None
            };
            let loops = song
                .loops
                .iter()
                .map(|l| {
                    let (start_s, end_s) = crate::metronome::resolve_saved_loop_bounds(l, tab_grid);
                    LoopSpec {
                        id: l.id.clone(),
                        start_s,
                        end_s,
                    }
                })
                .collect();
            Some(self.playback.handle(PlaybackIntent::SyncLoops {
                loops,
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

    /// Core transition 2: **Playlist** / **Practice Routine** advance (`delta < 0` prev, `delta >= 0` next).
    pub fn advance_active_session(&mut self, delta: i32) -> SessionAdvancePlan {
        let lick_fn = |id: &str| resolve_lick_target(&self.lick_catalog, id);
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
        let bias = &self.bias_library;
        let setup_plan = self.setup_session.switch_for_detected_instrument(
            &self.catalog,
            &bias.presets,
            inst.as_str(),
            |uuid| bias.resolve_bias_scene(uuid),
        );
        let exited_lick_mode = self.in_lick_mode || self.setup_session.in_lick_mode();
        let loaded_differs = self
            .setup_session
            .song()
            .is_some_and(|s| is_song_switch(self.loaded_song.as_ref(), s));
        let mut activation =
            if setup_plan.song_loaded.is_some() || exited_lick_mode || loaded_differs {
                if exited_lick_mode {
                    self.in_lick_mode = false;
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
            tabs_plan,
            refresh_tabs_widgets: true,
            refresh_player_widgets: true,
        }
    }

    /// Core transition 4: stop an active **Take** preview via `PlaybackRuntime`.
    pub fn stop_take_preview(&mut self) -> RuntimeOutcome {
        self.playback.handle(PlaybackIntent::StopRecordingPreview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_codec::FakeAudioCodec;
    use crate::audio_io::FakeAudioIo;
    use crate::focusrite_control::FocusriteControl;
    use crate::instrument_detection::FocusriteAlsaState;
    use crate::practice_routine::Playlist;
    use crate::toolbar_dropdowns::{DropdownContext, OverlayId};
    use std::cell::RefCell;
    use std::fs;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let n = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "maple-app-state-{label}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct FakeFocusrite;

    impl FocusriteControl for FakeFocusrite {
        fn read_state(&self, _channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
            Ok(None)
        }
        fn enable_inst_and_air(&self, _channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
            Ok(None)
        }
    }

    #[derive(Clone, Default)]
    struct FakePlayer {
        log: Rc<RefCell<Vec<String>>>,
        pos_s: f64,
        transpose: i32,
    }

    impl PlayModePlayerAdapter for FakePlayer {
        fn load_song(
            &mut self,
            slug: &str,
            _tracks: BTreeMap<String, String>,
            _fallback_duration_s: f64,
        ) {
            self.log.borrow_mut().push(format!("load({slug})"));
        }
        fn runtime_snapshot(&self) -> crate::playback_coordinator::PlayerRuntimeSnapshot {
            crate::playback_coordinator::PlayerRuntimeSnapshot {
                pos_s: self.pos_s,
                mix_mode: "full".to_string(),
                volume: 100.0,
                transpose: self.transpose,
                ..Default::default()
            }
        }
        fn play(&mut self) -> Result<Option<f64>, String> {
            self.log.borrow_mut().push("play".to_string());
            Ok(Some(self.pos_s))
        }
        fn pause(&mut self) {
            self.log.borrow_mut().push("pause".to_string());
        }
        fn pause_at(&mut self, pos_s: f64) -> Option<f64> {
            self.pos_s = pos_s;
            self.log.borrow_mut().push(format!("pause_at({pos_s:.1})"));
            Some(pos_s)
        }
        fn seek(&mut self, pos_s: f64) -> Option<f64> {
            self.pos_s = pos_s;
            self.log.borrow_mut().push(format!("seek({pos_s:.1})"));
            Some(pos_s)
        }
        fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool) -> Option<f64> {
            self.log
                .borrow_mut()
                .push(format!("ab_loop({start_s:.1},{end_s:.1},{seek})"));
            seek.then_some(start_s)
        }
        fn clear_ab_loop(&mut self, resume_if_paused: bool) {
            self.log
                .borrow_mut()
                .push(format!("clear_ab_loop({resume_if_paused})"));
        }
        fn set_mix(&mut self, mix_mode: &str) {
            self.log.borrow_mut().push(format!("mix({mix_mode})"));
        }
        fn set_volume(&mut self, volume: f64) {
            self.log.borrow_mut().push(format!("vol({volume:.0})"));
        }
        fn set_mute(&mut self, muted: bool) {
            self.log.borrow_mut().push(format!("mute({muted})"));
        }
        fn set_speed(&mut self, speed: f64) {
            self.log.borrow_mut().push(format!("speed({speed:.2})"));
        }
        fn set_transpose(&mut self, semitones: i32) {
            self.transpose = semitones;
            self.log
                .borrow_mut()
                .push(format!("transpose({semitones})"));
        }
    }

    fn seed_catalog_base(root: &std::path::Path) -> (std::path::PathBuf, serde_json::Value) {
        let songs_dir = root.join("songs");
        fs::create_dir_all(songs_dir.join("song-a")).expect("song-a dir");
        fs::create_dir_all(songs_dir.join("song-b")).expect("song-b dir");
        fs::write(songs_dir.join("song-a/full.wav"), b"stub").expect("full a");
        fs::write(songs_dir.join("song-a/no_bass.wav"), b"stub").expect("nb a");
        fs::write(songs_dir.join("song-a/no_guitar.wav"), b"stub").expect("ng a");
        fs::write(songs_dir.join("song-b/full.wav"), b"stub").expect("full b");

        let songs_json = serde_json::json!({
            "songs": [
                {
                    "slug": "song-a",
                    "title": "Song A",
                    "duration": 180.0,
                    "tracks": {
                        "full": "song-a/full.wav",
                        "no_bass": "song-a/no_bass.wav",
                        "no_guitar": "song-a/no_guitar.wav"
                    }
                },
                {
                    "slug": "song-b",
                    "title": "Song B",
                    "duration": 210.0,
                    "tracks": {
                        "full": "song-b/full.wav"
                    }
                }
            ]
        });
        (songs_dir, songs_json)
    }

    fn seed_catalog(root: &std::path::Path) -> SongCatalog {
        let (songs_dir, songs_json) = seed_catalog_base(root);
        let songs_file = root.join("songs.json");
        fs::write(
            &songs_file,
            serde_json::to_string_pretty(&songs_json).unwrap(),
        )
        .expect("write songs.json");
        SongCatalog::new(songs_file, songs_dir)
    }

    fn seed_catalog_with_tabs(
        root: &std::path::Path,
        preset_tab_parts: serde_json::Value,
    ) -> SongCatalog {
        let (songs_dir, mut songs_json) = seed_catalog_base(root);
        crate::tabs_session::write_minimal_gp_fixture(&songs_dir.join("song-a/tab.gp"));
        crate::tabs_session::write_minimal_gp_fixture(&songs_dir.join("song-b/tab.gp"));

        let songs = songs_json["songs"].as_array_mut().expect("songs array");
        songs[0]["tabs"] = serde_json::json!({
            "file": "song-a/tab.gp",
            "default_part": 0
        });
        songs[1]["tabs"] = serde_json::json!({
            "file": "song-b/tab.gp",
            "default_part": 1
        });
        songs_json["preset_tab_parts"] = preset_tab_parts;

        let songs_file = root.join("songs.json");
        fs::write(
            &songs_file,
            serde_json::to_string_pretty(&songs_json).unwrap(),
        )
        .expect("write songs.json");
        SongCatalog::new(songs_file, songs_dir)
    }

    fn make_headless_state_with_catalog(
        catalog: SongCatalog,
        codec: Arc<FakeAudioCodec>,
    ) -> (TempDir, AppState<FakePlayer>) {
        let tmp = TempDir::new("headless");
        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let bias_library = BiasLibrarySnapshot {
            presets: vec![
                PresetInfo {
                    name: "Bass Tone".to_string(),
                    uuid: "bass-uuid".to_string(),
                    bank: "AI Bass".to_string(),
                },
                PresetInfo {
                    name: "Guitar Tone".to_string(),
                    uuid: "guitar-uuid".to_string(),
                    bank: "AI Guitar".to_string(),
                },
            ],
            active_scenes: HashMap::from([
                ("bass-uuid".to_string(), 2),
                ("guitar-uuid".to_string(), 3),
            ]),
        };
        let state = AppState::new_headless(HeadlessAppDeps {
            catalog,
            bias_library,
            capture_io: fake_io.clone(),
            playback_io: fake_io.clone(),
            instrument_audio: fake_io,
            codec,
            focusrite: Arc::new(FakeFocusrite),
            player: FakePlayer::default(),
            profiles_path: tmp.0.join("profiles.json"),
            di_port: String::new(),
            auto_switch: true,
        });
        (tmp, state)
    }

    fn make_headless_state_with_codec(
        root: &std::path::Path,
        codec: Arc<FakeAudioCodec>,
    ) -> (TempDir, AppState<FakePlayer>) {
        make_headless_state_with_catalog(seed_catalog(root), codec)
    }

    fn make_headless_state_with_tabs(
        root: &std::path::Path,
        preset_tab_parts: serde_json::Value,
    ) -> (TempDir, AppState<FakePlayer>) {
        let codec = Arc::new(FakeAudioCodec::with_default_duration_s(10.0));
        make_headless_state_with_catalog(seed_catalog_with_tabs(root, preset_tab_parts), codec)
    }

    fn active_part_summary(state: &AppState<FakePlayer>) -> Option<(usize, String)> {
        state
            .tabs_session
            .active_part()
            .map(|part| (part.index, part.name.clone()))
    }

    fn player_load_count(state: &AppState<FakePlayer>) -> usize {
        player_log(state)
            .iter()
            .filter(|call| call.starts_with("load("))
            .count()
    }

    fn make_headless_state(root: &std::path::Path) -> (TempDir, AppState<FakePlayer>) {
        let codec = Arc::new(FakeAudioCodec::with_default_duration_s(10.0));
        make_headless_state_with_codec(root, codec)
    }

    #[test]
    fn headless_song_switch_exits_lick_mode_and_closes_overlays() {
        let root = TempDir::new("switch-song");
        let (_tmp, mut state) = make_headless_state(&root.0);
        state.in_lick_mode = true;
        let _ = state
            .dropdowns
            .set_open(OverlayId::AudioMix, true, DropdownContext::default());
        assert!(state.dropdowns.is_open(OverlayId::AudioMix));

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: false,
            },
            NavigationOrigin::UserNavigation,
            false,
            false,
        );

        assert!(plan.ran);
        assert!(plan.exited_lick_mode);
        assert!(!state.in_lick_mode);
        assert_eq!(
            plan.loaded_song.as_ref().map(|s| s.slug.as_str()),
            Some("song-a")
        );
        assert_eq!(
            state.loaded_song.as_ref().map(|s| s.slug.as_str()),
            Some("song-a")
        );
        assert!(
            plan.dropdown_plan
                .as_ref()
                .unwrap()
                .to_close
                .contains(&OverlayId::AudioMix)
        );
        assert!(!state.dropdowns.is_open(OverlayId::AudioMix));
    }

    fn activate_song_default(state: &mut AppState<FakePlayer>, slug: &str) -> SongSwitchPlan {
        state.switch_song(
            slug,
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: false,
            },
            NavigationOrigin::UserNavigation,
            false,
            false,
        )
    }

    fn player_log(state: &AppState<FakePlayer>) -> Vec<String> {
        state.playback.engines().player.log.borrow().clone()
    }

    #[test]
    fn headless_switching_from_song_a_to_song_b_loads_song_b_into_player() {
        let root = TempDir::new("switch-a-b");
        let (_tmp, mut state) = make_headless_state(&root.0);

        let _ = activate_song_default(&mut state, "song-a");
        let plan = activate_song_default(&mut state, "song-b");

        assert_eq!(plan.activation.kind, SongActivationKind::Switch);
        assert!(
            player_log(&state).iter().any(|c| c == "load(song-b)"),
            "player must receive a load of Song B, got {:?}",
            player_log(&state)
        );
        assert_eq!(
            state.loaded_song.as_ref().map(|s| s.slug.as_str()),
            Some("song-b")
        );
    }

    /// Puts the engines the previous **Song** owns into a live state: an open
    /// **Recording Session**, a running silent **Count-In** on the Play-mode
    /// metronome, a Tuner that muted BIAS FX 2, and a non-zero **Transpose**.
    fn make_previous_song_live(state: &mut AppState<FakePlayer>, rec_dir: &std::path::Path) {
        use crate::audio_io::{InstrumentAudioState, InstrumentVolume};
        use crate::rec_controller::OpenSongRecordingRequest;
        use crate::rec_store::RecordingSeedInput;

        let song = state.setup_session.song().cloned().expect("active song");
        state
            .playback
            .engines()
            .recording
            .open_song(OpenSongRecordingRequest {
                seed: RecordingSeedInput {
                    slug: song.slug.clone(),
                    duration_s: song.duration,
                    markers: Vec::new(),
                    tab_timing: Default::default(),
                    loop_range: None,
                    max_scenes: Some(4),
                    explicit_dir: Some(rec_dir.to_path_buf()),
                },
                mix_paths: BTreeMap::new(),
                mix_mode: "full".to_string(),
            })
            .expect("open Recording Session");
        assert_eq!(
            state
                .playback
                .engines()
                .recording
                .snapshot()
                .slug
                .as_deref(),
            Some(song.slug.as_str())
        );

        let plan = state.count_in_source().plan(20., 20., true, 1., None);
        state
            .playback
            .engines_mut()
            .metronome
            .start_loop_count_in(plan);
        assert!(state.playback.engines().metronome.is_count_in_active());
        assert!(state.playback.engines().metronome.is_running());

        state.tuner.open(String::new());
        assert!(
            state
                .tuner
                .on_bias_audio_state(&InstrumentAudioState::Available {
                    id: 42,
                    volume: InstrumentVolume {
                        percent: 100.0,
                        muted: false,
                    },
                })
        );
        assert!(state.tuner.muted_bias());

        let _ = state
            .playback
            .handle(PlaybackIntent::SetTranspose { semitones: 3 });
        assert_eq!(state.playback.state().transpose, 3);
    }

    #[test]
    fn headless_song_switch_tears_down_previous_song_and_loads_new_one() {
        let root = TempDir::new("switch-teardown");
        let (tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        make_previous_song_live(&mut state, &tmp.0.join("rec"));
        state.mix_inst = "drums".to_string();

        let plan = activate_song_default(&mut state, "song-b");

        let outcome = &plan.activation;
        assert_eq!(outcome.kind, SongActivationKind::Switch);
        assert!(player_log(&state).iter().any(|c| c == "load(song-b)"));
        assert_eq!(
            state.playback.engines().recording.snapshot().slug,
            None,
            "Recording Session of the previous Song must be closed"
        );
        let metronome = &state.playback.engines().metronome;
        assert!(!metronome.is_running(), "Play-mode metronome must stop");
        assert!(
            !metronome.is_count_in_active(),
            "Count-In must be cancelled"
        );
        assert!(!state.tuner.is_open());
        assert!(!state.tuner.muted_bias(), "BIAS FX 2 mute must be restored");
        assert!(outcome.tuner_restored_bias_mute);
        assert_eq!(state.playback.state().transpose, 0);
        assert!(
            player_log(&state).iter().any(|c| c == "transpose(0)"),
            "player must receive transpose(0) reset, got {:?}",
            player_log(&state)
        );
        assert_eq!(state.playback.state().duration_s, 210.0);
        assert_eq!(
            state.tabs_session.score().map(|s| s.title.as_str()),
            Some("Song B"),
            "Tabs must be reloaded for the new Song"
        );
        assert!(outcome.tabs_plan.is_some());
        assert_eq!(state.mix_inst, "bass");
        assert_eq!(
            state.loaded_song.as_ref().map(|s| s.slug.as_str()),
            Some("song-b")
        );
    }

    #[test]
    fn headless_same_song_refresh_leaves_previous_song_engines_untouched() {
        let root = TempDir::new("refresh-untouched");
        let (tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        make_previous_song_live(&mut state, &tmp.0.join("rec"));
        let mut meta_only = state.setup_session.song().cloned().expect("song-a active");
        meta_only.default_inst = "guitar".to_string();

        let outcome = state.activate_loaded_song(&meta_only);

        assert_eq!(outcome.kind, SongActivationKind::Refresh);
        assert!(!outcome.tuner_restored_bias_mute);
        assert!(state.tuner.muted_bias());
        assert!(state.playback.engines().metronome.is_count_in_active());
        assert_eq!(
            state
                .playback
                .engines()
                .recording
                .snapshot()
                .slug
                .as_deref(),
            Some("song-a")
        );
        assert_eq!(state.playback.state().transpose, 3);
        state.playback.engines().metronome.stop();
    }

    #[test]
    fn headless_reselecting_loaded_song_with_skip_if_same_is_noop() {
        let root = TempDir::new("reselect-skip");
        let (_tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        let loads_before = player_log(&state)
            .iter()
            .filter(|c| c.starts_with("load("))
            .count();

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            NavigationOrigin::UserNavigation,
            true,
            false,
        );

        assert!(!plan.ran);
        assert_eq!(plan.activation.kind, SongActivationKind::NotRun);
        let loads_after = player_log(&state)
            .iter()
            .filter(|c| c.starts_with("load("))
            .count();
        assert_eq!(loads_before, 1);
        assert_eq!(
            loads_after, 1,
            "re-selecting the loaded Song must not reload"
        );
    }

    #[test]
    fn headless_activating_loaded_song_decides_switch_vs_refresh() {
        let root = TempDir::new("switch-vs-refresh");
        let (_tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        let song_a = state.setup_session.song().cloned().expect("song-a active");

        let mut meta_only = song_a.clone();
        meta_only.default_inst = "guitar".to_string();
        let refresh = state.activate_loaded_song(&meta_only);
        assert_eq!(refresh.kind, SongActivationKind::Refresh);
        assert!(refresh.playback.is_none());

        let mut renamed = song_a.clone();
        renamed.title = "Song A (Remastered)".to_string();
        let mut longer = song_a.clone();
        longer.duration = 185.0;
        let mut fewer_mixes = song_a;
        fewer_mixes.tracks.remove("no_bass");
        for changed in [renamed, longer, fewer_mixes] {
            let outcome = state.activate_loaded_song(&changed);
            assert_eq!(outcome.kind, SongActivationKind::Switch);
            assert!(outcome.playback.is_some());
        }
        let loads = player_log(&state)
            .iter()
            .filter(|c| c.as_str() == "load(song-a)")
            .count();
        assert_eq!(loads, 4, "initial load plus one per identity change");
    }

    #[test]
    fn headless_playlist_advance_steps_forward_and_backward() {
        let root = TempDir::new("playlist-advance");
        let (_tmp, mut state) = make_headless_state(&root.0);
        let playlist = Playlist {
            id: "pl-1".to_string(),
            name: "Warmup".to_string(),
            song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
        };
        {
            let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
            let _ = state.session_mgr.start_playlist(&playlist, 0, &resolver);
        }

        let next = state.advance_active_session(1);
        assert!(next.refresh_dock);
        assert!(next.refresh_practice_hub_btn);
        assert!(next.routine_effects.is_empty());
        assert!(next.playlist_effects.iter().any(|e| matches!(
            e,
            PlaylistEffect::LoadSongAndPlay { song_slug, .. } if song_slug == "song-b"
        )));

        let prev = state.advance_active_session(-1);
        assert!(prev.refresh_dock);
        assert!(prev.playlist_effects.iter().any(|e| matches!(
            e,
            PlaylistEffect::LoadSongAndPlay { song_slug, .. } if song_slug == "song-a"
        )));
    }

    #[test]
    fn headless_instrument_detection_switch_aligns_mix_and_tuning() {
        let root = TempDir::new("inst-switch");
        let (_tmp, mut state) = make_headless_state(&root.0);
        let _ = state.switch_song(
            "song-a",
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: false,
            },
            NavigationOrigin::UserNavigation,
            false,
            false,
        );
        let _ = state.playback.handle(PlaybackIntent::SwitchSong {
            song: crate::playback_coordinator::SongSnapshot {
                slug: "song-a".to_string(),
                duration_s: 180.0,
                available_mixes: vec![
                    "full".to_string(),
                    "no_bass".to_string(),
                    "no_guitar".to_string(),
                ],
                scene_marker_times: Vec::new(),
                loops: Vec::new(),
            },
        });
        let _ = state.playback.handle(PlaybackIntent::SetAudioMix {
            mix_mode: "no_guitar".to_string(),
        });

        let bass_plan = state.apply_detected_instrument_switch(DetectedInstrument::Bass);
        assert_eq!(bass_plan.instrument, Some(DetectedInstrument::Bass));
        assert_eq!(bass_plan.next_mix_mode.as_deref(), Some("no_bass"));
        assert_eq!(bass_plan.next_tuning_midi, Some(vec![43, 38, 33, 28]));
        assert!(bass_plan.refresh_tabs_widgets);
        assert!(bass_plan.refresh_player_widgets);

        let _ = state.playback.handle(PlaybackIntent::SetAudioMix {
            mix_mode: "no_bass".to_string(),
        });
        let gtr_plan = state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
        assert_eq!(gtr_plan.instrument, Some(DetectedInstrument::Guitar));
        assert_eq!(gtr_plan.next_mix_mode.as_deref(), Some("no_guitar"));
        assert_eq!(
            gtr_plan.next_tuning_midi,
            Some(vec![64, 59, 55, 50, 45, 40])
        );
    }

    #[test]
    fn headless_stop_take_preview_returns_outcome_without_gtk() {
        let root = TempDir::new("stop-preview");
        let (_tmp, mut state) = make_headless_state(&root.0);

        let outcome = state.stop_take_preview();
        assert!(outcome.error.is_none());
        assert!(!state.playback.state().owner.is_recording_active());
    }

    #[test]
    fn headless_cross_tier_overlay_dismissal_closes_popovers_and_cancels_tasks() {
        let root = TempDir::new("overlay-dismiss");
        let (_tmp, mut state) = make_headless_state(&root.0);
        let ctx = DropdownContext::default();

        // Opening cross-tier overlays closes any active toolbar popover.
        for cross_tier in [
            OverlayId::RecScenePicker,
            OverlayId::RecTabParts,
            OverlayId::Songs,
            OverlayId::SeparateAudioMixes,
        ] {
            let _ = state.dropdowns.set_open(OverlayId::AudioMix, true, ctx);
            assert!(state.dropdowns.is_open(OverlayId::AudioMix));

            let plan = state.dropdowns.set_open(cross_tier, true, ctx);
            assert!(
                plan.to_close.contains(&OverlayId::AudioMix),
                "opening {cross_tier:?} must close AudioMix popover"
            );
            assert!(!state.dropdowns.is_open(OverlayId::AudioMix));
            assert!(state.dropdowns.is_open(cross_tier));

            let _ = state.dropdowns.force_close_all();
        }

        // force_close_all() closes modal/sheet overlays so callers cancel background tasks.
        for modal in [
            OverlayId::InstrumentCalibration,
            OverlayId::SeparateAudioMixes,
            OverlayId::SessionSummary,
        ] {
            let _ = state.dropdowns.set_open(modal, true, ctx);
            assert!(state.dropdowns.is_open(modal));
            let plan = state.dropdowns.force_close_all();
            assert!(
                plan.to_close.contains(&modal),
                "force_close_all must close {modal:?}"
            );
            assert!(!state.dropdowns.is_open(modal));
        }

        // on_recording_started() closes blocked popovers and all modals.
        let _ = state.dropdowns.set_open(OverlayId::Tuner, true, ctx);
        let rec_tuner_plan = state.dropdowns.on_recording_started();
        assert!(rec_tuner_plan.to_close.contains(&OverlayId::Tuner));
        assert!(!state.dropdowns.is_open(OverlayId::Tuner));

        let _ = state
            .dropdowns
            .set_open(OverlayId::InstrumentCalibration, true, ctx);
        let rec_cal_plan = state.dropdowns.on_recording_started();
        assert!(
            rec_cal_plan
                .to_close
                .contains(&OverlayId::InstrumentCalibration)
        );
        assert!(!state.dropdowns.is_open(OverlayId::InstrumentCalibration));
    }

    #[test]
    fn headless_playback_runtime_preemption_over_fake_audio_io() {
        use crate::playback_coordinator::{AudioOwner, LickPreviewRequest, RecallAuditionRequest};
        use std::sync::atomic::AtomicBool;

        let root = TempDir::new("playback-preempt");
        let lick_path = root.0.join("lick.wav");
        fs::write(&lick_path, b"stub").expect("write stub lick");
        let codec = Arc::new(FakeAudioCodec::with_default_duration_s(10.0));
        codec.insert_stereo_track(&lick_path, vec![0.0_f32; 960 * 2], 48_000);
        let (_tmp, mut state) = make_headless_state_with_codec(&root.0, codec);
        let _ = state.playback.handle(PlaybackIntent::SwitchSong {
            song: crate::playback_coordinator::SongSnapshot {
                slug: "song-a".to_string(),
                duration_s: 180.0,
                available_mixes: vec!["full".to_string(), "no_bass".to_string()],
                scene_marker_times: vec![10.0, 40.0],
                loops: Vec::new(),
            },
        });

        // Shared AudioMixSettings propagates directly via PlaybackRuntime.
        let vol_out = state
            .playback
            .handle(PlaybackIntent::SetVolume { volume: 65.0 });
        assert!(vol_out.error.is_none());
        assert_eq!(state.playback.state().volume, 65.0);

        let mute_out = state.playback.handle(PlaybackIntent::ToggleMute);
        assert!(mute_out.error.is_none());
        assert!(state.playback.state().muted);

        // Start a Lick preview via typed payload, then preempt with Recall audition.
        let lick_out =
            state
                .playback
                .handle(PlaybackIntent::StartLickPreview(LickPreviewRequest {
                    lick_id: "lick-1".to_string(),
                    path: lick_path,
                    emit: Arc::new(|_| {}),
                }));
        assert!(
            lick_out.error.is_none(),
            "unexpected lick error: {:?}",
            lick_out.error
        );
        assert_eq!(state.playback.state().owner, AudioOwner::LickPreview);

        let recall_out =
            state
                .playback
                .handle(PlaybackIntent::StartRecallAudition(RecallAuditionRequest {
                    samples: Arc::new(vec![0i16; 960]),
                    cursor_frame: 0,
                    loop_flag: Arc::new(AtomicBool::new(false)),
                    bounds: Arc::new(Mutex::new((0, 480))),
                    emit: Arc::new(|_| {}),
                }));
        assert!(recall_out.error.is_none());
        assert_eq!(state.playback.state().owner, AudioOwner::RecallAudition);

        // Explicit StopRecallAudition returns owner to Idle; SeekTo emits snap_pos.
        let stop_recall = state.playback.handle(PlaybackIntent::StopRecallAudition);
        assert!(stop_recall.error.is_none());
        assert_eq!(state.playback.state().owner, AudioOwner::Idle);

        let seek_out = state
            .playback
            .handle(PlaybackIntent::SeekTo { target_s: 12.5 });
        assert!(seek_out.error.is_none());
        assert_eq!(seek_out.snap_pos, Some(12.5));
    }

    #[test]
    fn headless_instrument_switch_uses_setup_session_fallback_preset_and_retuning() {
        let root = TempDir::new("inst-fallback");
        let (_tmp, mut state) = make_headless_state(&root.0);
        // Seed per-instrument fallback presets on SetupSession.
        state
            .setup_session
            .set_last_preset_fallbacks("bass-uuid", "guitar-uuid");

        // Switch to song-b (no linked preset on song-b).
        let _ = state.switch_song(
            "song-b",
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: false,
            },
            NavigationOrigin::UserNavigation,
            false,
            false,
        );

        let bass_plan = state.apply_detected_instrument_switch(DetectedInstrument::Bass);
        assert_eq!(bass_plan.instrument, Some(DetectedInstrument::Bass));
        assert_eq!(state.setup_session.last_preset_bass_uuid(), "bass-uuid");
        assert_eq!(bass_plan.next_tuning_midi, Some(vec![43, 38, 33, 28]));

        let gtr_plan = state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
        assert_eq!(gtr_plan.instrument, Some(DetectedInstrument::Guitar));
        assert_eq!(state.setup_session.last_preset_guitar_uuid(), "guitar-uuid");
        assert_eq!(
            gtr_plan.next_tuning_midi,
            Some(vec![64, 59, 55, 50, 45, 40])
        );
    }

    #[test]
    fn headless_unified_activation_oob_and_lick_teardown() {
        let root = TempDir::new("oob-lick");
        let (_tmp, mut state) = make_headless_state(&root.0);

        // Start a playlist session so we can verify OOB stop on user navigation.
        let playlist = Playlist {
            id: "pl-oob".to_string(),
            name: "Setlist".to_string(),
            song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
        };
        {
            let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
            let _ = state.session_mgr.start_playlist(&playlist, 0, &resolver);
        }
        assert!(matches!(
            state.session_mgr.active(),
            ActiveSession::Playlist(_)
        ));

        // In-band playlist advance keeps the playlist active.
        let adv = state.advance_active_session(1);
        assert!(adv.playlist_effects.iter().any(|e| matches!(
            e,
            PlaylistEffect::LoadSongAndPlay { song_slug, .. } if song_slug == "song-b"
        )));
        assert!(matches!(
            state.session_mgr.active(),
            ActiveSession::Playlist(p) if !p.is_stopped()
        ));

        // User-origin song/preset switch tears down Lick mode and notifies playlist OOB directly.
        state.in_lick_mode = true;
        let plan = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(PresetInfo {
                uuid: "bass-uuid".to_string(),
                name: "Bass Tone".to_string(),
                bank: "AI Bass".to_string(),
            }),
            NavigationOrigin::UserNavigation,
            true,
            false,
        );
        assert!(plan.ran);
        assert!(plan.oob_changed);
        assert!(plan.oob_close_queue);
        assert!(plan.exited_lick_mode);
        assert!(!state.in_lick_mode);
        assert!(matches!(
            state.session_mgr.active(),
            ActiveSession::Playlist(p) if p.is_stopped()
        ));
    }

    #[test]
    fn headless_preset_only_change_refreshes_without_reload_or_teardown() {
        let root = TempDir::new("preset-only-refresh");
        let (tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        make_previous_song_live(&mut state, &tmp.0.join("rec"));
        let loads_before = player_log(&state)
            .iter()
            .filter(|c| c.starts_with("load("))
            .count();

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(PresetInfo {
                uuid: "guitar-uuid".to_string(),
                name: "Guitar Tone".to_string(),
                bank: "AI Guitar".to_string(),
            }),
            NavigationOrigin::UserNavigation,
            false,
            false,
        );

        assert!(plan.ran);
        assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
        assert!(
            plan.activation.tabs_plan.is_some(),
            "preset change must re-apply Tabs Part preference"
        );
        let loads_after = player_log(&state)
            .iter()
            .filter(|c| c.starts_with("load("))
            .count();
        assert_eq!(
            loads_after, loads_before,
            "changing only the Preset of the loaded Song must not reload the player"
        );
        assert_eq!(
            state
                .playback
                .engines()
                .recording
                .snapshot()
                .slug
                .as_deref(),
            Some("song-a"),
            "Recording Session must stay open on same-Song Preset switch"
        );
        assert!(
            state.playback.engines().metronome.is_count_in_active(),
            "Count-In / metronome must stay running on same-Song Preset switch"
        );
        assert!(
            state.tuner.muted_bias(),
            "Tuner BIAS mute must stay untouched on same-Song Preset switch"
        );
        assert!(!plan.activation.tuner_restored_bias_mute);
        assert_eq!(state.playback.state().transpose, 3);
        state.playback.engines().metronome.stop();
    }

    #[test]
    fn headless_leaving_lick_mode_on_same_song_runs_full_switch() {
        let root = TempDir::new("lick-exit-same-song");
        let (tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        make_previous_song_live(&mut state, &tmp.0.join("rec"));
        let loads_before = player_log(&state)
            .iter()
            .filter(|c| c.starts_with("load("))
            .count();

        // Enter Lick mode on both AppState and SetupSession (as the real UI does).
        state.in_lick_mode = true;
        let _ = state
            .setup_session
            .enter_lick_mode(&state.bias_library.presets, 10.0, None);

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: false,
            },
            NavigationOrigin::UserNavigation,
            true,
            false,
        );

        assert!(plan.ran);
        assert!(plan.exited_lick_mode);
        assert!(!state.in_lick_mode);
        assert_eq!(
            plan.activation.kind,
            SongActivationKind::Switch,
            "leaving Lick mode onto the same Song must run a full Switch activation"
        );
        let loads_after = player_log(&state)
            .iter()
            .filter(|c| c.as_str() == "load(song-a)")
            .count();
        assert_eq!(loads_after, loads_before + 1);
        assert_eq!(state.playback.engines().recording.snapshot().slug, None);
        assert!(!state.playback.engines().metronome.is_running());
        assert!(!state.playback.engines().metronome.is_count_in_active());
        assert!(!state.tuner.is_open());
        assert!(!state.tuner.muted_bias());
        assert!(plan.activation.tuner_restored_bias_mute);
        assert_eq!(state.playback.state().transpose, 0);
    }

    #[test]
    fn headless_playlist_advance_to_different_song_matches_manual_pick_teardown() {
        let root = TempDir::new("playlist-teardown");
        let (tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        let playlist = Playlist {
            id: "pl-teardown".to_string(),
            name: "Set".to_string(),
            song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
        };
        {
            let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
            let _ = state.session_mgr.start_playlist(&playlist, 0, &resolver);
        }
        make_previous_song_live(&mut state, &tmp.0.join("rec"));

        let adv = state.advance_active_session(1);
        let next_slug = adv
            .playlist_effects
            .iter()
            .find_map(|e| match e {
                PlaylistEffect::LoadSongAndPlay { song_slug, .. } => Some(song_slug.clone()),
                _ => None,
            })
            .expect("playlist advance must emit LoadSongAndPlay for song-b");

        let plan = state.switch_song(
            &next_slug,
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            NavigationOrigin::InBandRoutine,
            false,
            false,
        );

        assert!(plan.ran);
        assert_eq!(plan.activation.kind, SongActivationKind::Switch);
        assert!(player_log(&state).iter().any(|c| c == "load(song-b)"));
        assert_eq!(state.playback.engines().recording.snapshot().slug, None);
        assert!(!state.playback.engines().metronome.is_running());
        assert!(!state.playback.engines().metronome.is_count_in_active());
        assert!(!state.tuner.is_open());
        assert!(!state.tuner.muted_bias());
        assert!(plan.activation.tuner_restored_bias_mute);
        assert_eq!(state.playback.state().transpose, 0);
        assert_eq!(
            state.tabs_session.score().map(|s| s.title.as_str()),
            Some("Song B")
        );
        assert_eq!(
            state.loaded_song.as_ref().map(|s| s.slug.as_str()),
            Some("song-b")
        );
        assert!(
            matches!(state.session_mgr.active(), ActiveSession::Playlist(p) if !p.is_stopped()),
            "in-band Playlist advance must keep the Playlist active"
        );
    }

    #[test]
    fn headless_instrument_detection_switch_uses_activation_for_refresh_and_switch() {
        let root = TempDir::new("inst-detect-activation");
        let (tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");
        make_previous_song_live(&mut state, &tmp.0.join("rec"));
        let loads_before = player_log(&state)
            .iter()
            .filter(|c| c.starts_with("load("))
            .count();

        // Same-Song Instrument Detection switch refreshes without reload or teardown.
        let refresh_plan = state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
        assert_eq!(refresh_plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            player_log(&state)
                .iter()
                .filter(|c| c.starts_with("load("))
                .count(),
            loads_before,
            "same-Song Instrument Detection switch must not reload player"
        );
        assert_eq!(
            state
                .playback
                .engines()
                .recording
                .snapshot()
                .slug
                .as_deref(),
            Some("song-a"),
            "same-Song Instrument Detection switch must keep Recording Session open"
        );

        // Exiting Lick mode via Instrument Detection runs a full Switch activation.
        state.in_lick_mode = true;
        let switch_plan = state.apply_detected_instrument_switch(DetectedInstrument::Bass);
        assert!(switch_plan.exited_lick_mode);
        assert_eq!(switch_plan.activation.kind, SongActivationKind::Switch);
        assert!(!state.in_lick_mode);
        assert_eq!(
            player_log(&state)
                .iter()
                .filter(|c| c.as_str() == "load(song-a)")
                .count(),
            loads_before + 1
        );
        assert_eq!(state.playback.engines().recording.snapshot().slug, None);
        assert!(!state.playback.engines().metronome.is_running());
        assert!(!state.playback.engines().metronome.is_count_in_active());
        assert!(!state.tuner.is_open());
        assert!(!state.tuner.muted_bias());
        assert!(switch_plan.activation.tuner_restored_bias_mute);
        assert_eq!(state.playback.state().transpose, 0);
    }

    #[test]
    fn plan_practice_count_in_respects_toggle_silent_speed_and_fallback() {
        let root = TempDir::new("practice-ci-plan");
        let (_tmp, mut state) = make_headless_state(&root.0);
        let _ = activate_song_default(&mut state, "song-a");

        // Disabled by default -> None.
        assert!(state.plan_practice_count_in(8.0, 1.0).is_none());

        // Enable Count-In with no real Tabs loaded -> common-time 4/4 at 120 BPM fallback.
        let _ = state.playback.handle(PlaybackIntent::ToggleCountIn);
        let plan = state
            .plan_practice_count_in(8.0, 1.0)
            .expect("count-in enabled");
        assert_eq!(plan.beats.len(), 4);
        assert_eq!(plan.mode, crate::count_in::CountInMode::PreRoll);
        assert_eq!(plan.duration_song_s, 2.0);
        assert_eq!(plan.total_frames, 96_000);

        // Speed scaling (0.5x doubles wall duration and frame count).
        let slow = state
            .plan_practice_count_in(8.0, 0.5)
            .expect("slow count-in");
        assert_eq!(slow.duration_song_s, 2.0);
        assert_eq!(slow.duration_wall_s, 4.0);
        assert_eq!(slow.total_frames, 192_000);

        // Silent Count-In preference propagates to the plan.
        let _ = state.playback.handle(PlaybackIntent::ToggleSilentCountIn);
        let silent = state
            .plan_practice_count_in(8.0, 1.0)
            .expect("silent count-in");
        assert_eq!(silent.mode, crate::count_in::CountInMode::Silent);
        assert!(!silent.auto_fallback_silent);
        assert_eq!(silent.pre_roll_start_s, 8.0);
    }

    #[test]
    fn headless_initial_song_switch_resolves_tabs_part_or_default() {
        let root = TempDir::new("tabs-initial-switch");
        let (_tmp, mut state) = make_headless_state_with_tabs(
            &root.0,
            serde_json::json!({
                "song-a": {
                    "bass-uuid": 1
                }
            }),
        );

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(PresetInfo {
                uuid: "bass-uuid".to_string(),
                name: "Bass Tone".to_string(),
                bank: "AI Bass".to_string(),
            }),
            NavigationOrigin::UserNavigation,
            false,
            false,
        );
        assert_eq!(plan.activation.kind, SongActivationKind::Switch);
        assert_eq!(
            active_part_summary(&state),
            Some((1, "Bass".to_string())),
            "initial Song switch must select the Preset's preferred Part"
        );
        assert_eq!(player_load_count(&state), 1);

        let plan = activate_song_default(&mut state, "song-b");
        assert_eq!(plan.activation.kind, SongActivationKind::Switch);
        assert_eq!(
            active_part_summary(&state),
            Some((1, "Bass".to_string())),
            "initial Song switch without preset_tab_parts must fall back to default_part"
        );
        assert_eq!(player_load_count(&state), 2);

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(PresetInfo {
                uuid: "guitar-uuid".to_string(),
                name: "Guitar Tone".to_string(),
                bank: "AI Guitar".to_string(),
            }),
            NavigationOrigin::UserNavigation,
            false,
            false,
        );
        assert_eq!(plan.activation.kind, SongActivationKind::Switch);
        assert_eq!(
            active_part_summary(&state),
            Some((0, "Lead Guitar".to_string())),
            "initial Song switch with unmapped Preset must fall back to default_part"
        );
        assert_eq!(player_load_count(&state), 3);
    }

    #[test]
    fn headless_same_song_preset_refresh_switches_and_clears_tabs_part() {
        let root = TempDir::new("tabs-preset-refresh");
        let (_tmp, mut state) = make_headless_state_with_tabs(
            &root.0,
            serde_json::json!({
                "song-a": {
                    "bass-uuid": 1,
                    "guitar-uuid": 0
                }
            }),
        );
        let neutral_preset = PresetInfo {
            uuid: "neutral-uuid".to_string(),
            name: "Neutral Tone".to_string(),
            bank: "AI Guitar".to_string(),
        };
        state.bias_library.presets.push(neutral_preset.clone());

        let _ = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(PresetInfo {
                uuid: "bass-uuid".to_string(),
                name: "Bass Tone".to_string(),
                bank: "AI Bass".to_string(),
            }),
            NavigationOrigin::UserNavigation,
            false,
            false,
        );
        assert_eq!(active_part_summary(&state), Some((1, "Bass".to_string())));
        let loads_before = player_load_count(&state);
        assert_eq!(loads_before, 1);

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(PresetInfo {
                uuid: "guitar-uuid".to_string(),
                name: "Guitar Tone".to_string(),
                bank: "AI Guitar".to_string(),
            }),
            NavigationOrigin::UserNavigation,
            false,
            false,
        );
        assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            active_part_summary(&state),
            Some((0, "Lead Guitar".to_string())),
            "same-Song Preset refresh must switch to newly preferred Part"
        );
        assert_eq!(player_load_count(&state), loads_before);

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(PresetInfo {
                uuid: "bass-uuid".to_string(),
                name: "Bass Tone".to_string(),
                bank: "AI Bass".to_string(),
            }),
            NavigationOrigin::UserNavigation,
            false,
            false,
        );
        assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            active_part_summary(&state),
            Some((1, "Bass".to_string())),
            "same-Song Preset refresh must switch back to Bass preferred Part"
        );
        assert_eq!(player_load_count(&state), loads_before);

        let plan = state.switch_song(
            "song-a",
            ActivationTarget::StandalonePreset(neutral_preset),
            NavigationOrigin::UserNavigation,
            false,
            false,
        );
        assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            active_part_summary(&state),
            Some((0, "Lead Guitar".to_string())),
            "same-Song Preset refresh to unmapped Preset must clear back to default_part"
        );
        assert_eq!(player_load_count(&state), loads_before);
    }

    #[test]
    fn headless_instrument_detection_switch_updates_tabs_part_preferred_and_fallback() {
        // Preferred Part path: intentionally inverted mapping proves preset_tab_parts wins.
        let pref_root = TempDir::new("tabs-inst-detect-pref");
        let (_tmp, mut pref_state) = make_headless_state_with_tabs(
            &pref_root.0,
            serde_json::json!({
                "song-a": {
                    "bass-uuid": 0,
                    "guitar-uuid": 1
                }
            }),
        );
        pref_state
            .setup_session
            .set_last_preset_fallbacks("bass-uuid", "guitar-uuid");
        let _ = activate_song_default(&mut pref_state, "song-a");
        let pref_loads = player_load_count(&pref_state);

        let bass_plan = pref_state.apply_detected_instrument_switch(DetectedInstrument::Bass);
        assert_eq!(bass_plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            active_part_summary(&pref_state),
            Some((0, "Lead Guitar".to_string())),
            "Bass Instrument Detection switch must honor bass-uuid preferred Part"
        );
        assert_eq!(player_load_count(&pref_state), pref_loads);

        let gtr_plan = pref_state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
        assert_eq!(gtr_plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            active_part_summary(&pref_state),
            Some((1, "Bass".to_string())),
            "Guitar Instrument Detection switch must honor guitar-uuid preferred Part"
        );
        assert_eq!(player_load_count(&pref_state), pref_loads);

        // Fallback path: with no preset_tab_parts entry, Instrument name selects Part.
        let fallback_root = TempDir::new("tabs-inst-detect-fallback");
        let (_tmp, mut fallback_state) =
            make_headless_state_with_tabs(&fallback_root.0, serde_json::json!({}));
        let _ = activate_song_default(&mut fallback_state, "song-a");
        let fallback_loads = player_load_count(&fallback_state);

        let bass_plan = fallback_state.apply_detected_instrument_switch(DetectedInstrument::Bass);
        assert_eq!(bass_plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            active_part_summary(&fallback_state),
            Some((1, "Bass".to_string())),
            "Bass Instrument Detection without preset_tab_parts must fall back to Bass Part"
        );
        assert_eq!(player_load_count(&fallback_state), fallback_loads);

        let gtr_plan = fallback_state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
        assert_eq!(gtr_plan.activation.kind, SongActivationKind::Refresh);
        assert_eq!(
            active_part_summary(&fallback_state),
            Some((0, "Lead Guitar".to_string())),
            "Guitar Instrument Detection without preset_tab_parts must fall back to Guitar Part"
        );
        assert_eq!(player_load_count(&fallback_state), fallback_loads);
    }
}
