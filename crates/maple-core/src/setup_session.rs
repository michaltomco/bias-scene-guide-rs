//! Headless state machine for the active **Song**, algebraic setup selection
//! (**NoPreset** | **StandalonePreset** | **PresetSet**), active **Scene Change
//! Timestamps**, preferred **Tabs** **Part** resolution, and serialized MIDI
//! **Scene** switching.

use crate::bias_library::PresetInfo;
use crate::lick_library::{LickPresetTracker, LickReturnContext, enter_lick_mode_context};
use crate::midi::SwitchTarget;
use crate::prefs::UserPrefs;
use crate::rec_store::RecordingSeedInput;
use crate::song_catalog::{self, Marker, PresetSet, SongCatalog, SongInfo, TIMELINE_INST_KEYS};
use crate::tab_timing::TabTimingMap;
use std::path::PathBuf;

pub type AutoSwitchKey = (String, i32, i32);

/// Algebraic representation of the currently active BIAS FX 2 setup.
/// Impossible combinations (such as a cleared Preset Set with stale member
/// fields or a linked slug without a Preset) cannot be constructed.
#[derive(Clone, Debug, PartialEq)]
pub enum ActiveSetup {
    NoPreset,
    StandalonePreset {
        uuid: String,
        name: String,
        bank: String,
        linked_song_slug: Option<String>,
    },
    PresetSet {
        set: PresetSet,
        member0_bank: String,
        linked_song_slug: Option<String>,
    },
}

impl ActiveSetup {
    pub fn tab_part_key(&self) -> Option<&str> {
        match self {
            ActiveSetup::NoPreset => None,
            ActiveSetup::StandalonePreset { uuid, .. } => {
                if uuid.is_empty() {
                    None
                } else {
                    Some(uuid.as_str())
                }
            }
            ActiveSetup::PresetSet { set, .. } => Some(set.tab_part_key()),
        }
    }

    pub fn preset_set(&self) -> Option<&PresetSet> {
        match self {
            ActiveSetup::PresetSet { set, .. } => Some(set),
            _ => None,
        }
    }

    pub fn is_preset_set(&self) -> bool {
        matches!(self, ActiveSetup::PresetSet { .. })
    }

    pub fn scene_capacity(&self) -> i32 {
        match self {
            ActiveSetup::PresetSet { set, .. } => set.scene_count(),
            ActiveSetup::NoPreset | ActiveSetup::StandalonePreset { .. } => 4,
        }
    }

    pub fn primary_preset_uuid(&self) -> Option<&str> {
        match self {
            ActiveSetup::NoPreset => None,
            ActiveSetup::StandalonePreset { uuid, .. } => {
                if uuid.is_empty() {
                    None
                } else {
                    Some(uuid.as_str())
                }
            }
            ActiveSetup::PresetSet { set, .. } => set.member_uuids.first().map(|s| s.as_str()),
        }
    }

    pub fn instrument(&self) -> Option<&str> {
        match self {
            ActiveSetup::NoPreset => None,
            ActiveSetup::StandalonePreset { bank, .. } => {
                Some(song_catalog::infer_instrument_from_bank(bank))
            }
            ActiveSetup::PresetSet { set, .. } => Some(set.instrument.as_str()),
        }
    }
}

/// Explicit setup target when activating a **Song** through `SetupSession`.
#[derive(Clone, Debug, PartialEq)]
pub enum ActivationTarget {
    /// Resolve the target **Song**'s setup automatically:
    /// 1. When `prefer_current_if_linked` is true, preserve the currently active
    ///    standalone **Preset** if linked to the target **Song**, or the active
    ///    **Preset Set** if owned by the target **Song**.
    /// 2. Otherwise pick the target **Song**'s first **Preset Set**.
    /// 3. Otherwise pick the target **Song**'s first linked **Preset** for the
    ///    active **Instrument** (falling back to the **Song**'s default **Instrument**).
    /// 4. Otherwise `NoPreset`.
    ResolveSongDefault { prefer_current_if_linked: bool },
    /// Activate a specific **Preset Set** owned by the target **Song**.
    PresetSet {
        set: PresetSet,
        member0_bank: String,
    },
    /// Activate a specific **Preset Set** by ID on the target **Song** (falls back to `NoPreset`).
    PresetSetById(String),
    /// Activate a specific standalone **Preset** on the target **Song**.
    StandalonePreset(PresetInfo),
    /// Activate a specific standalone **Preset** by UUID on the target **Song** (falls back to `NoPreset`).
    StandalonePresetByUuid(String),
    /// Explicitly clear the active **Preset** (`NoPreset`).
    NoPreset,
}

/// Unified request to activate a **Song**, **Preset**, or **Preset Set** inside `SetupSession`.
#[derive(Clone, Debug)]
pub struct ActivationRequest<'a> {
    pub song_slug: &'a str,
    pub target: ActivationTarget,
    /// When true and already on `song_slug`, return a no-op plan to avoid
    /// redundant rebuilds and MIDI Program Change sends.
    pub skip_if_same_song: bool,
    /// Persist `last_song`, `last_preset_uuid`, `last_preset_set_id`, and `auto_switch`.
    pub persist_prefs: bool,
}

/// Parameters for restoring a return Song and BIAS FX 2 setup when exiting Lick Mode.
#[derive(Clone, Debug)]
pub struct LickExitRequest<'a> {
    pub song_slug: &'a str,
    pub preset_uuid: Option<&'a str>,
    pub preset_set_id: Option<&'a str>,
    pub playhead_s: f64,
    pub bias_preset_diverged: bool,
}

/// Persisted preference updates emitted by `SetupSession` transitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrefsPatch {
    pub last_song: String,
    pub last_preset_uuid: String,
    pub last_preset_set_id: String,
    pub last_preset_bass_uuid: String,
    pub last_preset_guitar_uuid: String,
    pub auto_switch: bool,
}

/// Ordered action plan returned by every `SetupSession` transition for a thin
/// GTK executor to apply.
#[derive(Clone, Debug, Default)]
pub struct SetupPlan {
    pub reload_song_audio_ui: bool,
    pub song_loaded: Option<SongInfo>,
    pub midi_switch: Option<SwitchTarget>,
    pub preset_override_instrument: Option<String>,
    pub plain_dry_unavailable: bool,
    pub preferred_tab_part: Option<usize>,
    pub clear_tab_part_to_default: bool,
    pub rebuild_scene_semaphore: bool,
    pub rebuild_edit_rows: bool,
    pub rebuild_loop_rows: bool,
    pub refresh_player_widgets: bool,
    pub refresh_scene_buttons: bool,
    pub refresh_edit_set_bar: bool,
    pub refresh_tabs_widgets: bool,
    pub auto_btn_sensitive: bool,
    pub will_auto_switch: bool,
    pub prefs_patch: Option<PrefsPatch>,
    pub edit_error: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct LickModeState {
    active: bool,
    return_context: Option<LickReturnContext>,
    preset_tracker: LickPresetTracker,
}

pub type RecordingMidiLibrary = (Vec<PresetInfo>, std::collections::HashMap<String, u8>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordingMonitor {
    Closed,
    Song,
    PlainDryDi,
}

/// Pure, GTK-free state machine owning the active Song, algebraic setup state,
/// active Scene Change Timestamps, Lick Mode context/tracking, and Auto-Switch MIDI deduplication.
#[derive(Clone, Debug)]
pub struct SetupSession {
    song: Option<SongInfo>,
    active_setup: ActiveSetup,
    timeline_inst: String,
    markers: Vec<Marker>,
    active_scene: Option<i32>,
    auto_switch: bool,
    auto_last_key: Option<AutoSwitchKey>,
    bias_running: bool,
    playhead_pos: f64,
    playing: bool,
    last_preset_bass_uuid: String,
    last_preset_guitar_uuid: String,
    lick_mode: LickModeState,
    recording_monitor: RecordingMonitor,
}

impl Default for SetupSession {
    fn default() -> Self {
        Self::new(false)
    }
}

fn resolve_active_timeline_markers(
    song: &SongInfo,
    active_set: Option<&PresetSet>,
    inst: &str,
) -> Vec<Marker> {
    if let Some(set) = active_set
        && set.instrument == inst
    {
        return set.effective_timeline(&song.timelines).to_vec();
    }
    song.timelines.get(inst).to_vec()
}

fn active_scene_at(markers: &[Marker], pos: f64) -> Option<(i32, i32)> {
    let mut best: Option<(i32, i32)> = None;
    for (idx, m) in markers.iter().enumerate() {
        if idx == 0 || m.time <= pos + 0.05 {
            best = Some((idx as i32, m.scene));
        } else {
            break;
        }
    }
    best
}

fn default_bank_for_inst(inst: &str) -> String {
    if inst == "guitar" {
        "AI Guitar".to_string()
    } else {
        "AI Bass".to_string()
    }
}

fn member0_bank_for_set(set: &PresetSet, all_presets: &[PresetInfo]) -> String {
    set.member_uuids
        .first()
        .and_then(|u| all_presets.iter().find(|p| p.uuid == *u))
        .map(|p| p.bank.clone())
        .unwrap_or_else(|| default_bank_for_inst(&set.instrument))
}

impl SetupSession {
    pub fn new(auto_switch: bool) -> Self {
        Self {
            song: None,
            active_setup: ActiveSetup::NoPreset,
            timeline_inst: "bass".to_string(),
            markers: Vec::new(),
            active_scene: None,
            auto_switch,
            auto_last_key: None,
            bias_running: false,
            playhead_pos: 0.0,
            playing: false,
            last_preset_bass_uuid: String::new(),
            last_preset_guitar_uuid: String::new(),
            lick_mode: LickModeState::default(),
            recording_monitor: RecordingMonitor::Closed,
        }
    }

    /// Seed per-**Instrument** fallback **Preset** UUIDs from persisted prefs.
    pub fn set_last_preset_fallbacks(
        &mut self,
        bass_uuid: impl Into<String>,
        guitar_uuid: impl Into<String>,
    ) {
        self.last_preset_bass_uuid = bass_uuid.into();
        self.last_preset_guitar_uuid = guitar_uuid.into();
    }

    fn scene_midi_suppressed(&self) -> bool {
        matches!(self.active_setup, ActiveSetup::NoPreset) || self.is_rec_dry_monitor_active()
    }

    fn scene_midi_target(&self, scene: i32) -> Option<SwitchTarget> {
        if self.scene_midi_suppressed() {
            return None;
        }
        self.resolve_scene_target(scene)
    }

    pub fn is_rec_dry_monitor_active(&self) -> bool {
        self.recording_monitor == RecordingMonitor::PlainDryDi
    }

    /// Establish monitoring before the drawer loads its Recording Loops.
    pub fn open_rec_drawer(
        &mut self,
        dry: bool,
        load_library: impl FnOnce() -> RecordingMidiLibrary,
    ) -> SetupPlan {
        self.recording_monitor = RecordingMonitor::Song;
        self.set_rec_dry_monitor(dry, None, load_library)
    }

    pub fn set_rec_dry_monitor(
        &mut self,
        enabled: bool,
        loop_scene: Option<i32>,
        load_library: impl FnOnce() -> RecordingMidiLibrary,
    ) -> SetupPlan {
        if self.recording_monitor == RecordingMonitor::Closed {
            return SetupPlan::default();
        }
        if !enabled {
            return self.restore_song_monitor(loop_scene);
        }
        let (presets, pc_map) = load_library();
        let Some(preset) = crate::bias_library::find_plain_dry_preset(&presets)
            .filter(|p| pc_map.contains_key(&p.uuid))
        else {
            self.recording_monitor = RecordingMonitor::Song;
            return SetupPlan {
                plain_dry_unavailable: true,
                ..SetupPlan::default()
            };
        };
        // This is an explicit Preset switch, independent of the Song's setup.
        self.recording_monitor = RecordingMonitor::PlainDryDi;
        SetupPlan {
            midi_switch: Some(SwitchTarget {
                preset_uuid: preset.uuid.clone(),
                local_scene: Some(1),
            }),
            ..SetupPlan::default()
        }
    }

    fn restore_song_monitor(&mut self, loop_scene: Option<i32>) -> SetupPlan {
        if !self.is_rec_dry_monitor_active() {
            return SetupPlan::default();
        }
        self.recording_monitor = RecordingMonitor::Song;
        let mut plan = loop_scene
            .map(|scene| self.follow_recording_loop(scene))
            .unwrap_or_default();
        // AUTO off, no selected loop, or a stale target outside the current setup.
        if plan.midi_switch.is_none() {
            plan.midi_switch = self.scene_midi_target(self.active_scene.unwrap_or(1));
        }
        plan
    }

    pub fn close_rec_drawer(&mut self) -> SetupPlan {
        let plan = self.restore_song_monitor(None);
        self.recording_monitor = RecordingMonitor::Closed;
        plan
    }

    pub fn reset_recording_on_song_reload(&mut self) {
        self.recording_monitor = RecordingMonitor::Closed;
    }

    pub fn last_preset_bass_uuid(&self) -> &str {
        &self.last_preset_bass_uuid
    }

    pub fn last_preset_guitar_uuid(&self) -> &str {
        &self.last_preset_guitar_uuid
    }

    pub fn last_preset_uuid_for(&self, inst: &str) -> &str {
        if inst == "guitar" {
            &self.last_preset_guitar_uuid
        } else {
            &self.last_preset_bass_uuid
        }
    }

    fn record_active_preset_fallback(&mut self) -> bool {
        let Some(uuid) = self.active_setup.primary_preset_uuid() else {
            return false;
        };
        let uuid_s = uuid.to_string();
        match self.active_setup.instrument() {
            Some("bass") if self.last_preset_bass_uuid != uuid_s => {
                self.last_preset_bass_uuid = uuid_s;
                true
            }
            Some("guitar") if self.last_preset_guitar_uuid != uuid_s => {
                self.last_preset_guitar_uuid = uuid_s;
                true
            }
            _ => false,
        }
    }

    fn current_prefs_patch(&self, last_song: String) -> PrefsPatch {
        let (last_preset_uuid, last_preset_set_id) = match &self.active_setup {
            ActiveSetup::NoPreset => (String::new(), String::new()),
            ActiveSetup::StandalonePreset { uuid, .. } => (uuid.clone(), String::new()),
            ActiveSetup::PresetSet { set, .. } => (String::new(), set.id.clone()),
        };
        PrefsPatch {
            last_song,
            last_preset_uuid,
            last_preset_set_id,
            last_preset_bass_uuid: self.last_preset_bass_uuid.clone(),
            last_preset_guitar_uuid: self.last_preset_guitar_uuid.clone(),
            auto_switch: self.auto_switch,
        }
    }

    pub fn in_lick_mode(&self) -> bool {
        self.lick_mode.active
    }

    pub fn lick_return_context(&self) -> Option<&LickReturnContext> {
        self.lick_mode.return_context.as_ref()
    }

    #[cfg(test)]
    pub fn lick_preset_diverged(&self) -> bool {
        self.lick_mode.preset_tracker.diverged_from_song()
    }

    pub fn song(&self) -> Option<&SongInfo> {
        self.song.as_ref()
    }

    /// Replaces the cached active **Song** with a freshly loaded snapshot from `SongCatalog`.
    pub fn replace_active_song(&mut self, song: SongInfo) {
        self.song = Some(song);
    }

    /// Refreshes the cached active **Song**'s **Loops** from `SongCatalog`
    /// without touching BIAS FX 2 or emitting MIDI.
    pub fn refresh_active_song_loops(&mut self, catalog: &SongCatalog) -> bool {
        let Some(song) = self.song.as_mut() else {
            return false;
        };
        song.loops = catalog.song_loops(&song.slug);
        true
    }

    /// Refreshes the cached active **Song**'s **Tabs** config from `SongCatalog`
    /// without touching BIAS FX 2 or emitting MIDI.
    pub fn refresh_active_song_tabs(&mut self, catalog: &SongCatalog) -> bool {
        let Some(song) = self.song.as_mut() else {
            return false;
        };
        song.tabs = catalog.song_tabs_cfg(&song.slug);
        true
    }

    pub fn active_setup(&self) -> &ActiveSetup {
        &self.active_setup
    }

    pub fn timeline_inst(&self) -> &str {
        &self.timeline_inst
    }

    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    pub fn active_scene(&self) -> Option<i32> {
        self.active_scene
    }

    pub fn auto_switch(&self) -> bool {
        self.auto_switch
    }

    #[cfg(test)]
    pub fn auto_last_key(&self) -> Option<&AutoSwitchKey> {
        self.auto_last_key.as_ref()
    }

    #[cfg(test)]
    pub fn bias_running(&self) -> bool {
        self.bias_running
    }

    #[cfg(test)]
    pub fn playhead_pos(&self) -> f64 {
        self.playhead_pos
    }

    #[cfg(test)]
    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn scene_capacity(&self) -> i32 {
        self.active_setup.scene_capacity()
    }

    pub fn active_member_count(&self) -> usize {
        self.active_setup
            .preset_set()
            .map(|s| {
                s.member_uuids
                    .len()
                    .clamp(1, song_catalog::MAX_PRESET_SET_MEMBERS)
            })
            .unwrap_or(1)
    }

    pub fn prefs_identity(&self) -> (String, String, String) {
        let last_song = self
            .song
            .as_ref()
            .map(|s| s.slug.clone())
            .unwrap_or_default();
        let (last_preset_uuid, last_preset_set_id) = match &self.active_setup {
            ActiveSetup::NoPreset => (String::new(), String::new()),
            ActiveSetup::StandalonePreset { uuid, .. } => (uuid.clone(), String::new()),
            ActiveSetup::PresetSet { set, .. } => (String::new(), set.id.clone()),
        };
        (last_song, last_preset_uuid, last_preset_set_id)
    }

    pub fn active_tab_part_key(&self) -> Option<&str> {
        self.active_setup.tab_part_key()
    }

    pub fn active_preset_set_for_timeline(&self) -> Option<&PresetSet> {
        self.active_setup
            .preset_set()
            .filter(|s| s.instrument == self.timeline_inst)
    }

    pub fn preset_connected_for_auto(&self, catalog: &SongCatalog) -> bool {
        let Some(song) = self.song.as_ref() else {
            return false;
        };
        if self.markers.is_empty() {
            return false;
        }
        let (linked, inst) = match &self.active_setup {
            ActiveSetup::NoPreset => return false,
            ActiveSetup::PresetSet {
                set,
                linked_song_slug,
                ..
            } => (
                linked_song_slug.as_deref() == Some(song.slug.as_str()),
                set.instrument.as_str(),
            ),
            ActiveSetup::StandalonePreset {
                uuid,
                bank,
                linked_song_slug,
                ..
            } => {
                if uuid.is_empty() {
                    return false;
                }
                let is_linked = linked_song_slug.as_deref() == Some(song.slug.as_str())
                    || catalog
                        .preset_linked_songs(uuid)
                        .iter()
                        .any(|s| s == &song.slug);
                (is_linked, song_catalog::infer_instrument_from_bank(bank))
            }
        };
        linked && inst == self.timeline_inst
    }

    pub fn will_auto_switch(&self) -> bool {
        self.auto_switch && !self.markers.is_empty()
    }

    pub fn edit_set_actions_visibility(&self) -> (bool, bool, bool) {
        match (self.song.as_ref(), self.active_preset_set_for_timeline()) {
            (Some(song), Some(set)) => (
                true,
                set.timeline_override.is_some(),
                song_catalog::preset_set_has_divergence(set, &song.timelines),
            ),
            _ => (false, false, false),
        }
    }

    pub fn resolve_scene_target(&self, global_scene: i32) -> Option<SwitchTarget> {
        match &self.active_setup {
            ActiveSetup::PresetSet { set, .. } => {
                set.resolve_scene(global_scene)
                    .map(|(uuid, local_sc)| SwitchTarget {
                        preset_uuid: uuid.to_string(),
                        local_scene: Some(local_sc),
                    })
            }
            ActiveSetup::StandalonePreset { uuid, .. }
                if !uuid.is_empty() && (1..=4).contains(&global_scene) =>
            {
                Some(SwitchTarget {
                    preset_uuid: uuid.clone(),
                    local_scene: Some(global_scene),
                })
            }
            _ => None,
        }
    }

    pub fn resolve_active_bias_scene(&self, resolve_preset_scene: impl Fn(&str) -> i32) -> i32 {
        match &self.active_setup {
            ActiveSetup::PresetSet { set, .. } => {
                let member_idx = self
                    .active_scene
                    .filter(|&s| (1..=set.scene_count()).contains(&s))
                    .map(|s| ((s - 1) / 4) as usize)
                    .unwrap_or(0);
                let uuid = set
                    .member_uuids
                    .get(member_idx)
                    .or_else(|| set.member_uuids.first())
                    .map(|s| s.as_str())
                    .unwrap_or("");
                (member_idx as i32) * 4 + resolve_preset_scene(uuid)
            }
            ActiveSetup::StandalonePreset { uuid, .. } => resolve_preset_scene(uuid),
            ActiveSetup::NoPreset => resolve_preset_scene(""),
        }
    }

    pub fn build_recording_seed_input(
        &self,
        tab_timing: &TabTimingMap,
        loop_range: Option<(f64, f64)>,
        max_scenes: Option<i32>,
        explicit_dir: Option<PathBuf>,
    ) -> Option<RecordingSeedInput> {
        let song = self.song.as_ref()?;
        Some(RecordingSeedInput {
            slug: song.slug.clone(),
            duration_s: song.duration,
            markers: resolve_active_timeline_markers(
                song,
                self.active_setup.preset_set(),
                &self.timeline_inst,
            ),
            tab_timing: tab_timing.clone(),
            loop_range,
            max_scenes,
            explicit_dir,
        })
    }

    /// Unified core transition shared by preset-set selection, standalone
    /// preset selection, no-preset selection, and startup restore.
    // All parameters are distinct per-call inputs for the single transition entrypoint.
    #[allow(clippy::too_many_arguments)]
    fn activate_setup(
        &mut self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
        song_slug: &str,
        next_setup: ActiveSetup,
        preferred_inst: &str,
        persist_prefs: bool,
        resolve_bias_scene: &dyn Fn(&str) -> i32,
    ) -> SetupPlan {
        let same_song = self
            .song
            .as_ref()
            .map(|s| s.slug == song_slug)
            .unwrap_or(false);
        let was_in_lick_mode = self.lick_mode.active;
        if was_in_lick_mode {
            self.clear_lick_mode();
        }
        let reload_song_audio_ui = !same_song || was_in_lick_mode;

        let mut song_loaded = None;
        if !same_song {
            let loaded = catalog.load_song_by_slug(song_slug, all_presets, preferred_inst);
            if let Some(ref info) = loaded {
                self.song = Some(info.clone());
                song_loaded = Some(info.clone());
            } else {
                // Target song does not exist in catalog; do not corrupt state.
                return SetupPlan::default();
            }
        } else if was_in_lick_mode {
            song_loaded = self.song.clone();
        }
        if reload_song_audio_ui {
            self.reset_recording_on_song_reload();
        }

        let target_inst = if TIMELINE_INST_KEYS.contains(&preferred_inst) {
            preferred_inst.to_string()
        } else {
            self.song
                .as_ref()
                .map(|s| s.default_inst.clone())
                .unwrap_or_else(|| "bass".to_string())
        };

        self.active_setup = next_setup;
        let _ = self.record_active_preset_fallback();
        self.timeline_inst = target_inst;
        self.markers = self
            .song
            .as_ref()
            .map(|s| {
                resolve_active_timeline_markers(
                    s,
                    self.active_setup.preset_set(),
                    &self.timeline_inst,
                )
            })
            .unwrap_or_default();
        self.auto_last_key = None;

        // Post-transition derivation (CODING_STANDARDS rule 3).
        let connected = self.preset_connected_for_auto(catalog);
        let will_auto = self.will_auto_switch();

        // Single serialized MIDI switch target (ADR 0005):
        // Never emit a standalone PC followed by a competing CC/PC when Auto-Switch fires.
        let mut midi_switch = None;
        match &self.active_setup {
            ActiveSetup::NoPreset => {
                self.active_scene = None;
            }
            ActiveSetup::StandalonePreset { .. } | ActiveSetup::PresetSet { .. } => {
                if will_auto
                    && connected
                    && let Some((idx, sc)) = active_scene_at(&self.markers, self.playhead_pos)
                    && (1..=self.scene_capacity()).contains(&sc)
                {
                    let slug = self
                        .song
                        .as_ref()
                        .map(|s| s.slug.clone())
                        .unwrap_or_default();
                    self.auto_last_key = Some((slug, idx, sc));
                    self.active_scene = Some(sc);
                    midi_switch = self.resolve_scene_target(sc);
                }
                if midi_switch.is_none() {
                    if let Some(uuid) = self.active_setup.primary_preset_uuid() {
                        midi_switch = Some(SwitchTarget {
                            preset_uuid: uuid.to_string(),
                            local_scene: None,
                        });
                    }
                    if self.bias_running {
                        self.active_scene =
                            Some(self.resolve_active_bias_scene(resolve_bias_scene));
                    } else {
                        self.active_scene = None;
                    }
                }
            }
        }

        // Preferred Tabs Part resolution (ADR 0006).
        let (preferred_tab_part, clear_tab_part_to_default) = match self.active_setup.tab_part_key()
        {
            Some(key) => {
                let pref = catalog.preferred_tabs_part(song_slug, key);
                (pref, pref.is_none())
            }
            None => (None, true),
        };

        let prefs_patch = if persist_prefs {
            Some(self.current_prefs_patch(song_slug.to_string()))
        } else {
            None
        };

        SetupPlan {
            reload_song_audio_ui,
            song_loaded,
            // A same-Song Preset choice can pause Instrument Detection even under Plain Dry DI.
            preset_override_instrument: self
                .active_setup
                .instrument()
                .filter(|_| !reload_song_audio_ui)
                .map(str::to_owned),
            midi_switch: midi_switch.filter(|_| !self.scene_midi_suppressed()),
            preferred_tab_part,
            clear_tab_part_to_default,
            rebuild_scene_semaphore: true,
            rebuild_edit_rows: true,
            rebuild_loop_rows: true,
            refresh_player_widgets: true,
            refresh_scene_buttons: true,
            refresh_edit_set_bar: true,
            refresh_tabs_widgets: true,
            auto_btn_sensitive: !self.markers.is_empty(),
            will_auto_switch: will_auto,
            prefs_patch,
            edit_error: None,
            ..SetupPlan::default()
        }
    }

    /// Unified high-leverage activation entrypoint used by Song Catalog, Repertoire,
    /// Playlists, Practice Routines, and startup restore.
    pub fn activate(
        &mut self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
        req: ActivationRequest<'_>,
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> SetupPlan {
        if req.skip_if_same_song
            && !self.lick_mode.active
            && self.song.as_ref().map(|s| s.slug.as_str()) == Some(req.song_slug)
        {
            return SetupPlan::default();
        }

        let (next_setup, preferred_inst) = match req.target {
            ActivationTarget::PresetSet { set, member0_bank } => {
                let inst = set.instrument.clone();
                (
                    ActiveSetup::PresetSet {
                        set,
                        member0_bank,
                        linked_song_slug: Some(req.song_slug.to_string()),
                    },
                    inst,
                )
            }
            ActivationTarget::StandalonePreset(preset) => {
                let inst = song_catalog::infer_instrument_from_bank(&preset.bank).to_string();
                (
                    ActiveSetup::StandalonePreset {
                        uuid: preset.uuid,
                        name: preset.name,
                        bank: preset.bank,
                        linked_song_slug: Some(req.song_slug.to_string()),
                    },
                    inst,
                )
            }
            ActivationTarget::NoPreset => (ActiveSetup::NoPreset, self.timeline_inst.clone()),
            ActivationTarget::StandalonePresetByUuid(uuid) => {
                if let Some(preset) = all_presets.iter().find(|p| p.uuid == uuid).cloned() {
                    let inst = song_catalog::infer_instrument_from_bank(&preset.bank).to_string();
                    (
                        ActiveSetup::StandalonePreset {
                            uuid: preset.uuid,
                            name: preset.name,
                            bank: preset.bank,
                            linked_song_slug: Some(req.song_slug.to_string()),
                        },
                        inst,
                    )
                } else {
                    (ActiveSetup::NoPreset, self.timeline_inst.clone())
                }
            }
            ActivationTarget::PresetSetById(set_id) => {
                let target_set = catalog
                    .load_song_by_slug(req.song_slug, all_presets, &self.timeline_inst)
                    .and_then(|s| s.preset_sets.into_iter().find(|ps| ps.id == set_id));
                if let Some(ps) = target_set {
                    let bank = member0_bank_for_set(&ps, all_presets);
                    let inst = ps.instrument.clone();
                    (
                        ActiveSetup::PresetSet {
                            set: ps,
                            member0_bank: bank,
                            linked_song_slug: Some(req.song_slug.to_string()),
                        },
                        inst,
                    )
                } else {
                    (ActiveSetup::NoPreset, self.timeline_inst.clone())
                }
            }
            ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked,
            } => {
                let Some(song_info) =
                    catalog.load_song_by_slug(req.song_slug, all_presets, &self.timeline_inst)
                else {
                    return SetupPlan::default();
                };
                self.resolve_song_default_setup(
                    catalog,
                    all_presets,
                    &song_info,
                    prefer_current_if_linked,
                )
            }
        };

        self.activate_setup(
            catalog,
            all_presets,
            req.song_slug,
            next_setup,
            &preferred_inst,
            req.persist_prefs,
            &resolve_bias_scene,
        )
    }

    /// Switch the active **Preset** or **Preset Set** when **Instrument Detection**
    /// commits a physical `Bass` <-> `Guitar` change:
    /// 1. Keep active **Preset Set** if already on `inst`, else pick the Song's first
    ///    **Preset Set** matching `inst`.
    /// 2. Keep active linked standalone **Preset** if already matching `inst`, else pick
    ///    the Song's first linked standalone **Preset** matching `inst`.
    /// 3. If the Song has no linked setup for `inst`, fall back to `SetupSession`'s
    ///    persisted last-used **Preset** for `inst` as an unlinked standalone preset
    ///    (without mutating `songs.json`), or leave BIAS FX 2 untouched if no valid fallback exists.
    pub fn switch_for_detected_instrument(
        &mut self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
        inst: &str,
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> SetupPlan {
        let Some(song) = self.song.clone() else {
            return SetupPlan::default();
        };
        let target_inst = if inst == "guitar" { "guitar" } else { "bass" };

        // 1. Preset Set on the current Song matching target_inst
        if let ActiveSetup::PresetSet { ref set, .. } = self.active_setup
            && set.instrument == target_inst
        {
            return SetupPlan::default();
        }
        if let Some(ps) = song
            .preset_sets
            .iter()
            .find(|p| p.instrument == target_inst)
            .cloned()
        {
            let member0_bank = member0_bank_for_set(&ps, all_presets);
            return self.activate_setup(
                catalog,
                all_presets,
                &song.slug,
                ActiveSetup::PresetSet {
                    set: ps,
                    member0_bank,
                    linked_song_slug: Some(song.slug.clone()),
                },
                target_inst,
                true,
                &resolve_bias_scene,
            );
        }

        // 2. Linked standalone Preset on the current Song matching target_inst
        if let ActiveSetup::StandalonePreset { ref bank, .. } = self.active_setup
            && song_catalog::infer_instrument_from_bank(bank) == target_inst
        {
            return SetupPlan::default();
        }
        if let Some(preset) = song.linked.get(target_inst).first().cloned() {
            return self.activate_setup(
                catalog,
                all_presets,
                &song.slug,
                ActiveSetup::StandalonePreset {
                    uuid: preset.uuid,
                    name: preset.name,
                    bank: preset.bank,
                    linked_song_slug: Some(song.slug.clone()),
                },
                target_inst,
                true,
                &resolve_bias_scene,
            );
        }

        // 3. Fallback to last-used Preset for target_inst (unlinked; never mutates songs.json)
        let fb_uuid = self.last_preset_uuid_for(target_inst).to_string();
        if !fb_uuid.is_empty()
            && let Some(preset) = all_presets.iter().find(|p| p.uuid == fb_uuid).cloned()
        {
            return self.activate_setup(
                catalog,
                all_presets,
                &song.slug,
                ActiveSetup::StandalonePreset {
                    uuid: preset.uuid,
                    name: preset.name,
                    bank: preset.bank,
                    linked_song_slug: None,
                },
                target_inst,
                true,
                &resolve_bias_scene,
            );
        }

        // No linked setup and no fallback preset: align timeline_inst without sending MIDI.
        self.set_timeline_inst(catalog, target_inst)
    }

    fn resolve_song_default_setup(
        &self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
        song: &SongInfo,
        prefer_current_if_linked: bool,
    ) -> (ActiveSetup, String) {
        if prefer_current_if_linked {
            match &self.active_setup {
                ActiveSetup::StandalonePreset { uuid, .. }
                    if !uuid.is_empty()
                        && catalog
                            .preset_linked_songs(uuid)
                            .iter()
                            .any(|s| s == &song.slug) =>
                {
                    if let Some(preset) = all_presets.iter().find(|p| p.uuid == *uuid).cloned() {
                        let inst =
                            song_catalog::infer_instrument_from_bank(&preset.bank).to_string();
                        return (
                            ActiveSetup::StandalonePreset {
                                uuid: preset.uuid,
                                name: preset.name,
                                bank: preset.bank,
                                linked_song_slug: Some(song.slug.clone()),
                            },
                            inst,
                        );
                    }
                }
                ActiveSetup::PresetSet { set, .. } => {
                    if let Some(ps) = song.preset_sets.iter().find(|p| p.id == set.id).cloned() {
                        let bank = member0_bank_for_set(&ps, all_presets);
                        let inst = ps.instrument.clone();
                        return (
                            ActiveSetup::PresetSet {
                                set: ps,
                                member0_bank: bank,
                                linked_song_slug: Some(song.slug.clone()),
                            },
                            inst,
                        );
                    }
                }
                _ => {}
            }
        }

        if let Some(ps) = song.preset_sets.first().cloned() {
            let bank = member0_bank_for_set(&ps, all_presets);
            let inst = ps.instrument.clone();
            return (
                ActiveSetup::PresetSet {
                    set: ps,
                    member0_bank: bank,
                    linked_song_slug: Some(song.slug.clone()),
                },
                inst,
            );
        }

        if let Some(linked_preset) = song
            .linked
            .get(&self.timeline_inst)
            .first()
            .or_else(|| song.linked.get(&song.default_inst).first())
            .or_else(|| {
                TIMELINE_INST_KEYS
                    .iter()
                    .find_map(|inst| song.linked.get(inst).first())
            })
            .cloned()
        {
            let inst = song_catalog::infer_instrument_from_bank(&linked_preset.bank).to_string();
            return (
                ActiveSetup::StandalonePreset {
                    uuid: linked_preset.uuid,
                    name: linked_preset.name,
                    bank: linked_preset.bank,
                    linked_song_slug: Some(song.slug.clone()),
                },
                inst,
            );
        }

        (ActiveSetup::NoPreset, self.timeline_inst.clone())
    }

    /// Enter (or switch within) Lick Mode. Captures the active Song return context
    /// on Song → Lick transitions, preserves it across Lick → Lick switches, tracks
    /// BIAS FX 2 Preset divergence, and returns any required MIDI switch target.
    pub fn enter_lick_mode(
        &mut self,
        all_presets: &[PresetInfo],
        playhead_s: f64,
        lick_preset_uuid: Option<&str>,
    ) -> Option<SwitchTarget> {
        let was_in_lick = self.lick_mode.active;
        let current_song_ctx = self.song.as_ref().map(|s| {
            let (preset_uuid, preset_set_id) = match &self.active_setup {
                ActiveSetup::StandalonePreset { uuid, .. } => (Some(uuid.clone()), None),
                ActiveSetup::PresetSet { set, .. } => (None, Some(set.id.clone())),
                ActiveSetup::NoPreset => (None, None),
            };
            LickReturnContext {
                song_slug: s.slug.clone(),
                song_title: s.title.clone(),
                playhead_s,
                preset_uuid,
                preset_set_id,
            }
        });
        let existing = self.lick_mode.return_context.take();
        self.lick_mode.return_context = enter_lick_mode_context(existing, current_song_ctx);
        self.lick_mode.active = true;

        let preset_exists = |uuid: &str| all_presets.iter().any(|p| p.uuid == uuid);
        let send_uuid = if !was_in_lick {
            let song_preset_uuid = match &self.active_setup {
                ActiveSetup::StandalonePreset { uuid, .. } if !uuid.is_empty() => {
                    Some(uuid.as_str())
                }
                _ => None,
            };
            self.lick_mode.preset_tracker.enter_from_song(
                song_preset_uuid,
                lick_preset_uuid,
                preset_exists,
            )
        } else {
            self.lick_mode
                .preset_tracker
                .switch_lick(lick_preset_uuid, preset_exists)
        };
        send_uuid.map(|uuid| SwitchTarget {
            preset_uuid: uuid,
            local_scene: Some(1),
        })
    }

    /// Clear Lick Mode tracking and return context without reloading a Song.
    pub fn clear_lick_mode(&mut self) {
        self.lick_mode.active = false;
        self.lick_mode.return_context = None;
        self.lick_mode.preset_tracker.reset();
    }

    /// Exit Lick Mode back to the captured return Song (if any), restoring its
    /// setup and emitting a MIDI switch only when BIAS FX 2 diverged.
    pub fn exit_lick_mode(
        &mut self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> (Option<LickReturnContext>, SetupPlan) {
        let diverged = self.lick_mode.preset_tracker.diverged_from_song();
        let ctx = self.lick_mode.return_context.take();
        self.lick_mode.active = false;
        self.lick_mode.preset_tracker.reset();

        let Some(ctx) = ctx else {
            return (None, SetupPlan::default());
        };
        let plan = self.return_from_lick_mode(
            catalog,
            all_presets,
            LickExitRequest {
                song_slug: &ctx.song_slug,
                preset_uuid: ctx.preset_uuid.as_deref(),
                preset_set_id: ctx.preset_set_id.as_deref(),
                playhead_s: ctx.playhead_s,
                bias_preset_diverged: diverged,
            },
            resolve_bias_scene,
        );
        (Some(ctx), plan)
    }

    /// Reload the return Song and restore its BIAS FX 2 setup when exiting Lick Mode.
    /// Always sets `reload_song_audio_ui = true` and `song_loaded = Some(info)` even
    /// when `self.song` already holds `req.song_slug`, because Lick Mode replaced the
    /// live `MpvPlayer` track.
    pub fn return_from_lick_mode(
        &mut self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
        req: LickExitRequest<'_>,
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> SetupPlan {
        let (next_setup, preferred_inst) = if let Some(set_id) = req.preset_set_id
            && let Some(ps) = catalog
                .list_playable_songs(all_presets)
                .into_iter()
                .find(|s| s.slug == req.song_slug)
                .and_then(|s| s.preset_sets.into_iter().find(|p| p.id == set_id))
        {
            let member0_bank = member0_bank_for_set(&ps, all_presets);
            let inst = ps.instrument.clone();
            (
                ActiveSetup::PresetSet {
                    set: ps,
                    member0_bank,
                    linked_song_slug: Some(req.song_slug.to_string()),
                },
                inst,
            )
        } else if let Some(pu) = req.preset_uuid
            && let Some(preset) = all_presets.iter().find(|p| p.uuid == pu).cloned()
        {
            let inst = song_catalog::infer_instrument_from_bank(&preset.bank).to_string();
            let linked_slugs =
                catalog.song_ids_for_preset(&preset.name, &preset.uuid, &preset.bank);
            let linked_song_slug = linked_slugs
                .iter()
                .any(|s| s == req.song_slug)
                .then(|| req.song_slug.to_string());
            (
                ActiveSetup::StandalonePreset {
                    uuid: preset.uuid,
                    name: preset.name,
                    bank: preset.bank,
                    linked_song_slug,
                },
                inst,
            )
        } else {
            (ActiveSetup::NoPreset, self.timeline_inst.clone())
        };

        let Some(info) = catalog.load_song_by_slug(req.song_slug, all_presets, &preferred_inst)
        else {
            return SetupPlan::default();
        };
        let target_inst = if TIMELINE_INST_KEYS.contains(&preferred_inst.as_str()) {
            preferred_inst
        } else {
            info.default_inst.clone()
        };
        let prev_active_scene = self.active_scene;
        let clamped_pos = if info.duration > 0.0 && req.playhead_s.is_finite() {
            req.playhead_s.clamp(0.0, (info.duration - 0.1).max(0.0))
        } else {
            0.0
        };

        self.reset_recording_on_song_reload();
        self.song = Some(info.clone());
        self.active_setup = next_setup;
        let _ = self.record_active_preset_fallback();
        self.timeline_inst = target_inst;
        self.markers = resolve_active_timeline_markers(
            &info,
            self.active_setup.preset_set(),
            &self.timeline_inst,
        );
        self.playhead_pos = clamped_pos;
        self.playing = false;
        self.auto_last_key = None;

        let connected = self.preset_connected_for_auto(catalog);
        let will_auto = self.will_auto_switch();

        let midi_switch = if !req.bias_preset_diverged {
            match &self.active_setup {
                ActiveSetup::NoPreset => {
                    self.active_scene = None;
                }
                ActiveSetup::StandalonePreset { .. } | ActiveSetup::PresetSet { .. } => {
                    if let Some(sc) =
                        prev_active_scene.filter(|&s| (1..=self.scene_capacity()).contains(&s))
                    {
                        self.active_scene = Some(sc);
                    } else if self.bias_running {
                        self.active_scene =
                            Some(self.resolve_active_bias_scene(&resolve_bias_scene));
                    } else {
                        self.active_scene = None;
                    }
                }
            }
            None
        } else {
            match &self.active_setup {
                ActiveSetup::NoPreset => {
                    self.active_scene = None;
                    None
                }
                ActiveSetup::StandalonePreset { .. } | ActiveSetup::PresetSet { .. } => {
                    if will_auto
                        && connected
                        && let Some((idx, sc)) = active_scene_at(&self.markers, self.playhead_pos)
                        && (1..=self.scene_capacity()).contains(&sc)
                    {
                        self.auto_last_key = Some((info.slug.clone(), idx, sc));
                        self.active_scene = Some(sc);
                        self.resolve_scene_target(sc)
                    } else if let Some(sc) =
                        prev_active_scene.filter(|&s| (1..=self.scene_capacity()).contains(&s))
                        && let Some(target) = self.resolve_scene_target(sc)
                    {
                        self.active_scene = Some(sc);
                        Some(target)
                    } else {
                        let target =
                            self.active_setup
                                .primary_preset_uuid()
                                .map(|uuid| SwitchTarget {
                                    preset_uuid: uuid.to_string(),
                                    local_scene: None,
                                });
                        self.active_scene = if self.bias_running {
                            Some(self.resolve_active_bias_scene(&resolve_bias_scene))
                        } else {
                            None
                        };
                        target
                    }
                }
            }
        };

        let (preferred_tab_part, clear_tab_part_to_default) = match self.active_setup.tab_part_key()
        {
            Some(key) => {
                let pref = catalog.preferred_tabs_part(req.song_slug, key);
                (pref, pref.is_none())
            }
            None => (None, true),
        };

        SetupPlan {
            reload_song_audio_ui: true,
            song_loaded: Some(info),
            midi_switch,
            preferred_tab_part,
            clear_tab_part_to_default,
            rebuild_scene_semaphore: true,
            rebuild_edit_rows: true,
            rebuild_loop_rows: true,
            refresh_player_widgets: true,
            refresh_scene_buttons: true,
            refresh_edit_set_bar: true,
            refresh_tabs_widgets: true,
            auto_btn_sensitive: !self.markers.is_empty(),
            will_auto_switch: will_auto,
            prefs_patch: None,
            edit_error: None,
            ..SetupPlan::default()
        }
    }

    pub fn restore_from_prefs(
        &mut self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
        prefs: &UserPrefs,
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> SetupPlan {
        self.auto_switch = prefs.auto_switch;
        let list = catalog.list_playable_songs(all_presets);
        let Some(target_slug) =
            (if !prefs.last_song.is_empty() && list.iter().any(|s| s.slug == prefs.last_song) {
                Some(prefs.last_song.clone())
            } else {
                list.first().map(|s| s.slug.clone())
            })
        else {
            return SetupPlan::default();
        };

        let mut next_setup = ActiveSetup::NoPreset;
        let mut restored_inst = "bass".to_string();

        if !prefs.last_preset_set_id.is_empty()
            && let Some(playable) = list.iter().find(|s| s.slug == target_slug)
            && let Some(pset) = playable
                .preset_sets
                .iter()
                .find(|s| s.id == prefs.last_preset_set_id)
        {
            let member0_uuid = pset.member_uuids.first().cloned().unwrap_or_default();
            let member0_bank = playable
                .linked
                .get(&pset.instrument)
                .iter()
                .find(|p| p.uuid == member0_uuid)
                .map(|p| p.bank.clone())
                .unwrap_or_else(|| default_bank_for_inst(&pset.instrument));
            restored_inst = if pset.instrument == "guitar" {
                "guitar".to_string()
            } else {
                "bass".to_string()
            };
            next_setup = ActiveSetup::PresetSet {
                set: pset.clone(),
                member0_bank,
                linked_song_slug: Some(target_slug.clone()),
            };
        }

        if matches!(next_setup, ActiveSetup::NoPreset)
            && !prefs.last_preset_uuid.is_empty()
            && let Some(p) = all_presets
                .iter()
                .find(|p| p.uuid == prefs.last_preset_uuid)
        {
            let linked_slugs = catalog.song_ids_for_preset(&p.name, &p.uuid, &p.bank);
            if linked_slugs.iter().any(|s| s == &target_slug) {
                restored_inst = song_catalog::infer_instrument_from_bank(&p.bank).to_string();
                next_setup = ActiveSetup::StandalonePreset {
                    uuid: p.uuid.clone(),
                    name: p.name.clone(),
                    bank: p.bank.clone(),
                    linked_song_slug: Some(target_slug.clone()),
                };
            }
        }

        self.activate_setup(
            catalog,
            all_presets,
            &target_slug,
            next_setup,
            &restored_inst,
            false,
            &resolve_bias_scene,
        )
    }

    /// Reconciles active setup after a Preset Set edit/reorder/delete or a
    /// Preset link/unlink in `SongCatalog`.
    pub fn reconcile_after_catalog_change(
        &mut self,
        catalog: &SongCatalog,
        all_presets: &[PresetInfo],
    ) -> SetupPlan {
        let Some(current_song) = self.song.as_ref() else {
            return SetupPlan::default();
        };
        let slug = current_song.slug.clone();
        let inst = self.timeline_inst.clone();
        let Some(refreshed_song) = catalog.load_song_by_slug(&slug, all_presets, &inst) else {
            return SetupPlan::default();
        };

        let mut prefs_patch = None;
        let mut rebuild_semaphore = false;

        match &mut self.active_setup {
            ActiveSetup::NoPreset => {}
            ActiveSetup::StandalonePreset {
                uuid,
                name,
                bank,
                linked_song_slug,
            } => {
                let linked_slugs = catalog.song_ids_for_preset(name, uuid, bank);
                let still_linked = linked_slugs.iter().any(|s| s == &slug);
                if still_linked {
                    *linked_song_slug = Some(slug.clone());
                } else {
                    *linked_song_slug = None;
                }
            }
            ActiveSetup::PresetSet {
                set,
                member0_bank,
                linked_song_slug,
            } => {
                if let Some(updated) = refreshed_song.preset_sets.iter().find(|s| s.id == set.id) {
                    if updated.scene_count() != set.scene_count()
                        || updated.member_uuids != set.member_uuids
                    {
                        rebuild_semaphore = true;
                    }
                    let m0_uuid = updated.member_uuids.first().cloned().unwrap_or_default();
                    *member0_bank = refreshed_song
                        .linked
                        .get(&updated.instrument)
                        .iter()
                        .find(|p| p.uuid == m0_uuid)
                        .map(|p| p.bank.clone())
                        .unwrap_or_else(|| default_bank_for_inst(&updated.instrument));
                    *set = updated.clone();
                    *linked_song_slug = Some(slug.clone());
                } else {
                    // Active Preset Set was deleted: fall back gracefully to NoPreset.
                    self.active_setup = ActiveSetup::NoPreset;
                    self.active_scene = None;
                    rebuild_semaphore = true;
                    prefs_patch = Some(PrefsPatch {
                        last_song: slug.clone(),
                        last_preset_uuid: String::new(),
                        last_preset_set_id: String::new(),
                        last_preset_bass_uuid: self.last_preset_bass_uuid.clone(),
                        last_preset_guitar_uuid: self.last_preset_guitar_uuid.clone(),
                        auto_switch: self.auto_switch,
                    });
                }
            }
        }

        self.song = Some(refreshed_song.clone());
        let new_markers = resolve_active_timeline_markers(
            &refreshed_song,
            self.active_setup.preset_set(),
            &self.timeline_inst,
        );
        let markers_changed = self.markers != new_markers;
        self.markers = new_markers;
        self.auto_last_key = None;

        if let Some(sc) = self.active_scene
            && !(1..=self.scene_capacity()).contains(&sc)
        {
            self.active_scene = None;
        }

        let will_auto = self.will_auto_switch();

        SetupPlan {
            reload_song_audio_ui: false,
            song_loaded: Some(refreshed_song),
            midi_switch: None,
            preferred_tab_part: None,
            clear_tab_part_to_default: false,
            rebuild_scene_semaphore: rebuild_semaphore,
            rebuild_edit_rows: markers_changed || rebuild_semaphore,
            rebuild_loop_rows: markers_changed,
            refresh_player_widgets: true,
            refresh_scene_buttons: true,
            refresh_edit_set_bar: true,
            refresh_tabs_widgets: false,
            auto_btn_sensitive: !self.markers.is_empty(),
            will_auto_switch: will_auto,
            prefs_patch,
            edit_error: None,
            ..SetupPlan::default()
        }
    }

    pub fn set_auto_switch(&mut self, enabled: bool) -> SetupPlan {
        self.auto_switch = enabled;
        self.auto_last_key = None;
        let will_auto = self.will_auto_switch();
        let last_song = self
            .song
            .as_ref()
            .map(|s| s.slug.clone())
            .unwrap_or_default();
        SetupPlan {
            refresh_player_widgets: true,
            auto_btn_sensitive: !self.markers.is_empty(),
            will_auto_switch: will_auto,
            prefs_patch: Some(self.current_prefs_patch(last_song)),
            ..SetupPlan::default()
        }
    }

    pub fn set_timeline_inst(&mut self, catalog: &SongCatalog, inst: &str) -> SetupPlan {
        if !TIMELINE_INST_KEYS.contains(&inst) {
            return SetupPlan::default();
        }
        if self.timeline_inst == inst {
            return SetupPlan {
                refresh_player_widgets: true,
                auto_btn_sensitive: !self.markers.is_empty(),
                will_auto_switch: self.will_auto_switch(),
                ..SetupPlan::default()
            };
        }
        self.timeline_inst = inst.to_string();
        if let Some(ref song) = self.song {
            self.markers =
                resolve_active_timeline_markers(song, self.active_setup.preset_set(), inst);
        }
        self.auto_last_key = None;
        SetupPlan {
            rebuild_edit_rows: true,
            rebuild_loop_rows: true,
            refresh_player_widgets: true,
            refresh_edit_set_bar: true,
            ..self.auto_switch_plan(catalog, true)
        }
    }

    fn sync_active_set_override(&mut self, set_id: &str, new_override: Option<Vec<Marker>>) {
        if let ActiveSetup::PresetSet { set, .. } = &mut self.active_setup
            && set.id == set_id
        {
            set.timeline_override = new_override.clone();
        }
        if let Some(ref mut song) = self.song
            && let Some(entry) = song.preset_sets.iter_mut().find(|s| s.id == set_id)
        {
            entry.timeline_override = new_override;
        }
    }

    pub fn edit_markers(
        &mut self,
        catalog: &mut SongCatalog,
        new_markers: Vec<Marker>,
    ) -> SetupPlan {
        let Some(song) = self.song.as_ref() else {
            return SetupPlan::default();
        };
        let slug = song.slug.clone();
        let ti = self.timeline_inst.clone();
        let active_set = self.active_preset_set_for_timeline().cloned();

        let saved_res = if let Some(ref set) = active_set {
            catalog.save_preset_set_timeline(&slug, set, &new_markers)
        } else {
            catalog.save_song_timeline(&slug, &ti, &new_markers)
        };

        match saved_res {
            Ok(saved) => {
                if let Some(ref set) = active_set {
                    self.sync_active_set_override(&set.id, Some(saved.clone()));
                } else if let Some(ref mut song_mut) = self.song {
                    song_mut.timelines.set(&ti, saved.clone());
                }
                self.markers = saved;
                self.auto_last_key = None;
                SetupPlan {
                    rebuild_edit_rows: true,
                    rebuild_loop_rows: true,
                    refresh_player_widgets: true,
                    refresh_edit_set_bar: true,
                    ..self.auto_switch_plan(catalog, true)
                }
            }
            Err(e) => SetupPlan {
                edit_error: Some(format!("Failed to save timeline: {e}")),
                ..SetupPlan::default()
            },
        }
    }

    pub fn reset_active_set_timeline(&mut self, catalog: &mut SongCatalog) -> SetupPlan {
        let (Some(song), Some(set)) = (
            self.song.as_ref(),
            self.active_preset_set_for_timeline().cloned(),
        ) else {
            return SetupPlan::default();
        };
        let slug = song.slug.clone();
        match catalog.reset_preset_set_timeline(&slug, &set) {
            Ok(default_markers) => {
                self.sync_active_set_override(&set.id, None);
                self.markers = default_markers;
                self.auto_last_key = None;
                SetupPlan {
                    rebuild_edit_rows: true,
                    rebuild_loop_rows: true,
                    refresh_player_widgets: true,
                    refresh_edit_set_bar: true,
                    ..self.auto_switch_plan(catalog, true)
                }
            }
            Err(e) => SetupPlan {
                edit_error: Some(format!("Failed to reset timeline: {e}")),
                ..SetupPlan::default()
            },
        }
    }

    pub fn promote_active_set_timeline(&mut self, catalog: &mut SongCatalog) -> SetupPlan {
        let (Some(song), Some(set)) = (
            self.song.as_ref(),
            self.active_preset_set_for_timeline().cloned(),
        ) else {
            return SetupPlan::default();
        };
        let slug = song.slug.clone();
        let cur_markers = self.markers.clone();
        match catalog.promote_preset_set_timeline_to_song_default(&slug, &set, &cur_markers) {
            Ok(promoted) => {
                if let Some(ref mut song_mut) = self.song {
                    song_mut.timelines.set(&set.instrument, promoted.clone());
                }
                self.sync_active_set_override(&set.id, None);
                self.markers = promoted;
                self.auto_last_key = None;
                SetupPlan {
                    rebuild_edit_rows: true,
                    rebuild_loop_rows: true,
                    refresh_player_widgets: true,
                    refresh_edit_set_bar: true,
                    ..self.auto_switch_plan(catalog, true)
                }
            }
            Err(e) => SetupPlan {
                edit_error: Some(format!("Failed to save Song default: {e}")),
                ..SetupPlan::default()
            },
        }
    }

    fn evaluate_auto_switch(&mut self, catalog: &SongCatalog, force: bool) -> Option<i32> {
        // Without a Preset the Song timeline still drives the Scene semaphore.
        if !self.auto_switch
            || (!matches!(self.active_setup, ActiveSetup::NoPreset)
                && !self.preset_connected_for_auto(catalog))
        {
            return None;
        }
        if !force && !self.playing {
            return None;
        }
        let (idx, sc) = active_scene_at(&self.markers, self.playhead_pos)?;
        if !(1..=self.scene_capacity()).contains(&sc) {
            return None;
        }
        let slug = self.song.as_ref()?.slug.clone();
        let key = (slug, idx, sc);
        if !force && self.auto_last_key.as_ref() == Some(&key) {
            return None;
        }
        self.auto_last_key = Some(key);
        self.active_scene = Some(sc);
        Some(sc)
    }

    fn auto_switch_plan(&mut self, catalog: &SongCatalog, force: bool) -> SetupPlan {
        let scene = self.evaluate_auto_switch(catalog, force);
        SetupPlan {
            midi_switch: scene.and_then(|sc| self.scene_midi_target(sc)),
            refresh_scene_buttons: scene.is_some(),
            auto_btn_sensitive: !self.markers.is_empty(),
            will_auto_switch: self.will_auto_switch(),
            ..SetupPlan::default()
        }
    }

    pub fn on_playhead_tick(
        &mut self,
        catalog: &SongCatalog,
        pos: f64,
        playing: bool,
        force: bool,
    ) -> SetupPlan {
        self.playhead_pos = pos;
        self.playing = playing;
        self.auto_switch_plan(catalog, force)
    }

    /// Recording Loop targets follow AUTO independently of the Song timeline.
    pub fn follow_recording_loop(&mut self, target_scene: i32) -> SetupPlan {
        if self.auto_switch {
            self.select_scene_manual(target_scene)
        } else {
            SetupPlan::default()
        }
    }

    /// Manual Scene semaphore button click. Preserves the active Preset Set's
    /// identity and preferred Tabs Part across member Preset switches.
    pub fn select_scene_manual(&mut self, global_scene: i32) -> SetupPlan {
        if !(1..=self.scene_capacity()).contains(&global_scene) {
            return SetupPlan::default();
        }
        self.active_scene = Some(global_scene);
        // Reset auto_last_key so resuming Auto-Switch can re-assert its timeline Scene.
        self.auto_last_key = None;
        SetupPlan {
            midi_switch: self.scene_midi_target(global_scene),
            refresh_scene_buttons: true,
            ..SetupPlan::default()
        }
    }

    /// Physical footswitch notification (v1: single-Preset 1..=4 only; ignored
    /// while a Preset Set is active per ADR 0005).
    pub fn on_footswitch_scene(&mut self, local_scene: i32) -> SetupPlan {
        if !self.bias_running
            || self.active_setup.is_preset_set()
            || !(1..=4).contains(&local_scene)
        {
            return SetupPlan::default();
        }
        self.active_scene = Some(local_scene);
        SetupPlan {
            refresh_scene_buttons: true,
            ..SetupPlan::default()
        }
    }

    /// BIAS FX 2 window/process lifecycle notification.
    pub fn on_bias_state_changed(
        &mut self,
        running: bool,
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> SetupPlan {
        self.bias_running = running;
        if running {
            if self.active_scene.is_none() && !matches!(self.active_setup, ActiveSetup::NoPreset) {
                self.active_scene = Some(self.resolve_active_bias_scene(resolve_bias_scene));
            }
        } else {
            self.active_scene = None;
        }
        SetupPlan {
            refresh_scene_buttons: true,
            ..SetupPlan::default()
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::*;
    use std::fs;

    pub struct TempFixture {
        pub dir: PathBuf,
        pub(crate) catalog: SongCatalog,
        pub presets: Vec<PresetInfo>,
    }

    impl TempFixture {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "maple_setup_session_{}_{}_{}",
                name,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let songs_dir = dir.join("songs");
            let pneuma_dir = songs_dir.join("pneuma");
            let schism_dir = songs_dir.join("schism");
            fs::create_dir_all(&pneuma_dir).unwrap();
            fs::create_dir_all(&schism_dir).unwrap();
            fs::write(pneuma_dir.join("full.mp3"), b"mp3").unwrap();
            fs::write(schism_dir.join("full.mp3"), b"mp3").unwrap();

            let songs_file = dir.join("songs.json");
            let initial = serde_json::json!({
                "songs": [
                    {
                        "slug": "pneuma",
                        "title": "Pneuma",
                        "duration": 700.0,
                        "tracks": { "full": "pneuma/full.mp3" },
                        "timelines": {
                            "bass": [
                                { "time": 0.0, "scene": 1 },
                                { "time": 30.0, "scene": 3 },
                                { "time": 60.0, "scene": 6 }
                            ],
                            "guitar": [
                                { "time": 0.0, "scene": 2 },
                                { "time": 45.0, "scene": 4 }
                            ]
                        }
                    },
                    {
                        "slug": "schism",
                        "title": "Schism",
                        "duration": 400.0,
                        "tracks": { "full": "schism/full.mp3" },
                        "timelines": {
                            "bass": [
                                { "time": 0.0, "scene": 1 },
                                { "time": 20.0, "scene": 2 }
                            ],
                            "guitar": []
                        }
                    }
                ],
                "preset_links": {
                    "u_bass_1": ["pneuma"],
                    "u_bass_2": ["pneuma"],
                    "u_gtr_1": ["pneuma"],
                    "u_schism_bass": ["schism"]
                },
                "preset_tab_parts": {
                    "pneuma": {
                        "u_bass_1": 2,
                        "u_gtr_1": 4,
                        "auto:u_bass_1,u_bass_2": 3
                    },
                    "legacy_uuid": 1
                }
            });
            fs::write(&songs_file, serde_json::to_string_pretty(&initial).unwrap()).unwrap();

            let presets = vec![
                PresetInfo {
                    uuid: "u_bass_1".into(),
                    name: "Tool - Pneuma - Bass (1/2)".into(),
                    bank: "AI Bass".into(),
                },
                PresetInfo {
                    uuid: "u_bass_2".into(),
                    name: "Tool - Pneuma - Bass (2/2)".into(),
                    bank: "AI Bass".into(),
                },
                PresetInfo {
                    uuid: "u_gtr_1".into(),
                    name: "Tool - Pneuma - Guitar".into(),
                    bank: "AI Guitar".into(),
                },
                PresetInfo {
                    uuid: "u_schism_bass".into(),
                    name: "Tool - Schism - Bass".into(),
                    bank: "AI Bass".into(),
                },
            ];

            let catalog = SongCatalog::new(songs_file, songs_dir);
            Self {
                dir,
                catalog,
                presets,
            }
        }
    }

    impl Drop for TempFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    pub fn activate_preset(
        session: &mut SetupSession,
        fx: &TempFixture,
        song_slug: &str,
        preset: PresetInfo,
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> SetupPlan {
        session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug,
                target: ActivationTarget::StandalonePreset(preset),
                skip_if_same_song: false,
                persist_prefs: true,
            },
            resolve_bias_scene,
        )
    }

    pub fn recording_fixture(name: &str) -> TempFixture {
        let mut fx = TempFixture::new(name);
        fx.presets.push(PresetInfo {
            name: "Plain Dry DI".into(),
            uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
            bank: "AI Bass".into(),
        });
        fx
    }

    pub fn dry_library(fx: &TempFixture) -> RecordingMidiLibrary {
        (
            fx.presets.clone(),
            std::collections::HashMap::from([(
                crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
                14,
            )]),
        )
    }
}

#[cfg(test)]
#[path = "setup_session_tests.rs"]
pub(crate) mod tests;
