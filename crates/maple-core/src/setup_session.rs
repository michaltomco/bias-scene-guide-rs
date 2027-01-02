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
pub(crate) mod tests {
    use super::test_support::{TempFixture, activate_preset, dry_library, recording_fixture};
    use super::*;
    use crate::song_catalog::{PresetSetOrigin, Timelines};
    use std::fs;

    fn activate_set(
        session: &mut SetupSession,
        fx: &TempFixture,
        song_slug: &str,
        set: PresetSet,
        member0_bank: String,
        resolve_bias_scene: impl Fn(&str) -> i32,
    ) -> SetupPlan {
        session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug,
                target: ActivationTarget::PresetSet { set, member0_bank },
                skip_if_same_song: false,
                persist_prefs: true,
            },
            resolve_bias_scene,
        )
    }

    fn activate_none(session: &mut SetupSession, fx: &TempFixture, song_slug: &str) -> SetupPlan {
        session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug,
                target: ActivationTarget::NoPreset,
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        )
    }

    #[test]
    fn standalone_preset_selection_on_same_song_resolves_tabs_part_and_suppresses_double_midi() {
        let fx = TempFixture::new("standalone_drift");
        let mut session = SetupSession::new(true);

        // Initial load of Pneuma with Bass preset.
        let bass = fx.presets[0].clone();
        let p1 = activate_preset(&mut session, &fx, "pneuma", bass, |_| 1);
        assert!(p1.reload_song_audio_ui);
        assert_eq!(p1.preferred_tab_part, Some(2));
        assert!(p1.will_auto_switch);
        assert_eq!(
            p1.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_1".into(),
                local_scene: Some(1),
            })
        );

        // Advance playhead to 50.0s (Guitar timeline has scene 4 at 45.0s).
        let _ = session.on_playhead_tick(&fx.catalog, 50.0, true, false);

        // Select Guitar standalone preset on the same Song.
        let gtr = fx.presets[2].clone();
        let p2 = activate_preset(&mut session, &fx, "pneuma", gtr, |_| 1);
        assert!(!p2.reload_song_audio_ui);
        assert_eq!(p2.preferred_tab_part, Some(4));
        assert!(!p2.clear_tab_part_to_default);
        assert!(p2.will_auto_switch);
        // Single combined MIDI target (no standalone PC racing with Auto-Switch CC).
        assert_eq!(
            p2.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_gtr_1".into(),
                local_scene: Some(4),
            })
        );
        assert_eq!(session.active_scene(), Some(4));
        assert_eq!(
            p2.prefs_patch,
            Some(PrefsPatch {
                last_song: "pneuma".into(),
                last_preset_uuid: "u_gtr_1".into(),
                last_preset_set_id: String::new(),
                last_preset_bass_uuid: "u_bass_1".into(),
                last_preset_guitar_uuid: "u_gtr_1".into(),
                auto_switch: true,
            })
        );

        // Immediately following playhead tick inside same span deduplicates MIDI.
        let tick = session.on_playhead_tick(&fx.catalog, 51.0, true, false);
        assert_eq!(tick.midi_switch, None);
    }

    #[test]
    fn selecting_no_preset_clears_scene_emits_no_midi_and_restores_default_tabs_part() {
        let fx = TempFixture::new("no_preset");
        let mut session = SetupSession::new(true);

        let bass = fx.presets[0].clone();
        let _ = activate_preset(&mut session, &fx, "pneuma", bass, |_| 2);
        assert_eq!(session.active_scene(), Some(1));

        let plan = activate_none(&mut session, &fx, "pneuma");
        assert!(!plan.reload_song_audio_ui);
        assert_eq!(*session.active_setup(), ActiveSetup::NoPreset);
        assert_eq!(session.active_scene(), None);
        assert_eq!(plan.midi_switch, None);
        assert_eq!(plan.preferred_tab_part, None);
        assert!(plan.clear_tab_part_to_default);
        assert!(plan.rebuild_scene_semaphore);
        assert_eq!(
            plan.prefs_patch,
            Some(PrefsPatch {
                last_song: "pneuma".into(),
                last_preset_uuid: String::new(),
                last_preset_set_id: String::new(),
                last_preset_bass_uuid: "u_bass_1".into(),
                last_preset_guitar_uuid: String::new(),
                auto_switch: true,
            })
        );
    }

    #[test]
    fn preset_set_selection_auto_and_manual_resolves_continuous_scenes_and_per_set_timeline() {
        let mut fx = TempFixture::new("preset_set");
        let mut session = SetupSession::new(true);

        // Auto-grouped Preset Set has 2 members -> 8 continuous scenes.
        let auto_sets = fx.catalog.song_preset_sets("pneuma", &fx.presets);
        let auto_set = auto_sets
            .iter()
            .find(|s| s.origin == PresetSetOrigin::AutoGrouped)
            .cloned()
            .expect("expected auto-grouped PresetSet");
        assert_eq!(auto_set.scene_count(), 8);

        // Move playhead to 65.0s -> scene 6 -> member 2 (u_bass_2), local scene 2.
        let _ = session.on_playhead_tick(&fx.catalog, 65.0, true, false);
        let p_auto = activate_set(
            &mut session,
            &fx,
            "pneuma",
            auto_set.clone(),
            "AI Bass".into(),
            |_| 1,
        );
        assert_eq!(session.scene_capacity(), 8);
        assert_eq!(session.active_scene(), Some(6));
        assert_eq!(p_auto.preferred_tab_part, Some(3));
        assert_eq!(
            p_auto.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_2".into(),
                local_scene: Some(2),
            })
        );
        assert_eq!(
            p_auto.prefs_patch,
            Some(PrefsPatch {
                last_song: "pneuma".into(),
                last_preset_uuid: String::new(),
                last_preset_set_id: auto_set.id.clone(),
                last_preset_bass_uuid: "u_bass_1".into(),
                last_preset_guitar_uuid: String::new(),
                auto_switch: true,
            })
        );

        // Create a manual Preset Set with a custom timeline override.
        let manual_rec = fx
            .catalog
            .create_manual_preset_set(
                "pneuma",
                "Custom Bass Rig",
                "bass",
                &["u_bass_1".into(), "u_bass_2".into()],
                &fx.presets,
            )
            .expect("create manual set");
        let manual_set = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|s| s.id == manual_rec.id)
            .unwrap();
        let custom_markers = vec![
            Marker {
                time: 0.0,
                scene: 5,
                label: "Scene 5".into(),
            },
            Marker {
                time: 10.0,
                scene: 7,
                label: "Scene 7".into(),
            },
        ];
        fx.catalog
            .save_preset_set_timeline("pneuma", &manual_set, &custom_markers)
            .expect("save override");
        let refreshed_manual = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|s| s.id == manual_rec.id)
            .unwrap();

        let _ = session.on_playhead_tick(&fx.catalog, 12.0, false, false);
        let p_manual = activate_set(
            &mut session,
            &fx,
            "pneuma",
            refreshed_manual,
            "AI Bass".into(),
            |_| 1,
        );
        assert_eq!(session.markers(), custom_markers.as_slice());
        assert_eq!(session.active_scene(), Some(7));
        assert_eq!(
            p_manual.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_2".into(),
                local_scene: Some(3),
            })
        );
        assert!(session.edit_set_actions_visibility().0);
        assert!(session.edit_set_actions_visibility().1);
        assert!(session.edit_set_actions_visibility().2);
    }

    #[test]
    fn startup_restore_matches_interactive_selection_and_falls_back_gracefully() {
        let fx = TempFixture::new("startup_restore");

        // 1. Restore Preset Set
        let auto_set = fx.catalog.song_preset_sets("pneuma", &fx.presets)[0].clone();
        let prefs_set = UserPrefs {
            auto_switch: true,
            last_song: "pneuma".into(),
            last_preset_set_id: auto_set.id.clone(),
            ..UserPrefs::default()
        };
        let mut s_restore = SetupSession::new(false);
        let p_restore = s_restore.restore_from_prefs(&fx.catalog, &fx.presets, &prefs_set, |_| 1);

        let mut s_interactive = SetupSession::new(true);
        let p_interactive = activate_set(
            &mut s_interactive,
            &fx,
            "pneuma",
            auto_set,
            "AI Bass".into(),
            |_| 1,
        );

        assert_eq!(s_restore.active_setup(), s_interactive.active_setup());
        assert_eq!(s_restore.markers(), s_interactive.markers());
        assert_eq!(s_restore.active_scene(), s_interactive.active_scene());
        assert_eq!(
            p_restore.preferred_tab_part,
            p_interactive.preferred_tab_part
        );
        assert_eq!(p_restore.midi_switch, p_interactive.midi_switch);
        assert_eq!(p_restore.will_auto_switch, p_interactive.will_auto_switch);
        assert_eq!(p_restore.prefs_patch, None);

        // 2. Missing saved Preset Set falls back to NoPreset on the Song without crashing.
        let prefs_missing_set = UserPrefs {
            auto_switch: true,
            last_song: "pneuma".into(),
            last_preset_set_id: "manual:deleted-set".into(),
            ..UserPrefs::default()
        };
        let mut s_missing = SetupSession::new(false);
        let p_missing =
            s_missing.restore_from_prefs(&fx.catalog, &fx.presets, &prefs_missing_set, |_| 1);
        assert_eq!(*s_missing.active_setup(), ActiveSetup::NoPreset);
        assert_eq!(s_missing.song().unwrap().slug, "pneuma");
        assert_eq!(p_missing.midi_switch, None);

        // 3. Legacy standalone preset tab part fallback when restoring standalone preset.
        let prefs_missing_song = UserPrefs {
            auto_switch: false,
            last_song: "does-not-exist".into(),
            last_preset_uuid: "u_schism_bass".into(),
            ..UserPrefs::default()
        };
        let mut s_fallback_song = SetupSession::new(false);
        let _ = s_fallback_song.restore_from_prefs(
            &fx.catalog,
            &fx.presets,
            &prefs_missing_song,
            |_| 1,
        );
        assert!(s_fallback_song.song().is_some());
    }

    #[test]
    fn reconcile_after_edit_reorder_delete_and_unlink() {
        let mut fx = TempFixture::new("reconcile");
        let mut session = SetupSession::new(true);

        // Create and activate a manual Preset Set.
        let manual_rec = fx
            .catalog
            .create_manual_preset_set(
                "pneuma",
                "Main Rig",
                "bass",
                &["u_bass_1".into(), "u_bass_2".into()],
                &fx.presets,
            )
            .unwrap();
        let manual = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|s| s.id == manual_rec.id)
            .unwrap();
        let _ = activate_set(
            &mut session,
            &fx,
            "pneuma",
            manual.clone(),
            "AI Bass".into(),
            |_| 1,
        );

        // Reorder members -> reconcile must flag rebuild_scene_semaphore.
        fx.catalog
            .update_manual_preset_set(
                "pneuma",
                &manual.id,
                "Main Rig Reordered",
                "bass",
                &["u_bass_2".into(), "u_bass_1".into()],
                &fx.presets,
            )
            .unwrap();
        let p_reorder = session.reconcile_after_catalog_change(&fx.catalog, &fx.presets);
        assert!(p_reorder.rebuild_scene_semaphore);
        match session.active_setup() {
            ActiveSetup::PresetSet { set, .. } => {
                assert_eq!(set.member_uuids, vec!["u_bass_2", "u_bass_1"]);
                assert_eq!(set.label, "Main Rig Reordered");
            }
            other => panic!("expected PresetSet, got {other:?}"),
        }

        // Delete active Preset Set -> reconcile falls back cleanly to NoPreset.
        fx.catalog
            .delete_manual_preset_set("pneuma", &manual.id)
            .unwrap();
        let p_del = session.reconcile_after_catalog_change(&fx.catalog, &fx.presets);
        assert_eq!(*session.active_setup(), ActiveSetup::NoPreset);
        assert_eq!(session.active_scene(), None);
        assert!(p_del.rebuild_scene_semaphore);
        assert_eq!(p_del.prefs_patch.as_ref().unwrap().last_preset_set_id, "");

        // Activate standalone Preset and unlink it -> reconcile clears linked_song_slug.
        let gtr = fx.presets[2].clone();
        let _ = activate_preset(&mut session, &fx, "pneuma", gtr, |_| 1);
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::StandalonePreset {
                linked_song_slug: Some(_),
                ..
            }
        ));
        fx.catalog
            .unlink_preset_from_song("u_gtr_1", "pneuma")
            .unwrap();
        let _ = session.reconcile_after_catalog_change(&fx.catalog, &fx.presets);
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::StandalonePreset {
                linked_song_slug: None,
                ..
            }
        ));
    }

    #[test]
    fn timeline_inst_toggle_edit_reset_and_promote_sync_markers_and_reset_auto_last_key() {
        let mut fx = TempFixture::new("timeline_ops");
        let mut session = SetupSession::new(true);

        let manual_rec = fx
            .catalog
            .create_manual_preset_set(
                "pneuma",
                "Bass Rig",
                "bass",
                &["u_bass_1".into(), "u_bass_2".into()],
                &fx.presets,
            )
            .unwrap();
        let manual = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|s| s.id == manual_rec.id)
            .unwrap();
        let _ = activate_set(&mut session, &fx, "pneuma", manual, "AI Bass".into(), |_| 1);
        assert!(session.auto_last_key().is_some());

        // Toggle to Guitar (no markers -> wait, Pneuma guitar has 2 markers; Schism guitar is empty).
        let _ = session.set_timeline_inst(&fx.catalog, "guitar");
        assert_eq!(session.timeline_inst(), "guitar");
        assert_eq!(session.markers().len(), 2);

        // Toggle back to Bass.
        let _ = session.set_timeline_inst(&fx.catalog, "bass");
        assert_eq!(session.timeline_inst(), "bass");

        // Edit markers on active Preset Set -> creates override.
        let edited = vec![
            Marker {
                time: 0.0,
                scene: 2,
                label: "Scene 2".into(),
            },
            Marker {
                time: 15.0,
                scene: 5,
                label: "Scene 5".into(),
            },
        ];
        let p_edit = session.edit_markers(&mut fx.catalog, edited.clone());
        assert_eq!(session.markers(), edited.as_slice());
        assert!(p_edit.edit_error.is_none());
        assert!(session.edit_set_actions_visibility().2);

        // Reset back to Song default.
        let p_reset = session.reset_active_set_timeline(&mut fx.catalog);
        assert_eq!(session.markers().len(), 3);
        assert!(p_reset.edit_error.is_none());
        assert!(!session.edit_set_actions_visibility().1);

        // Edit again and promote to Song default.
        let promoted_markers = vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "Scene 1".into(),
            },
            Marker {
                time: 10.0,
                scene: 4,
                label: "Scene 4".into(),
            },
        ];
        let _ = session.edit_markers(&mut fx.catalog, promoted_markers.clone());
        let p_promote = session.promote_active_set_timeline(&mut fx.catalog);
        assert!(p_promote.edit_error.is_none());
        assert_eq!(session.markers(), promoted_markers.as_slice());
        assert_eq!(
            fx.catalog.song_timelines("pneuma").unwrap().get("bass"),
            promoted_markers.as_slice()
        );
        assert!(!session.edit_set_actions_visibility().2);
    }

    #[test]
    fn manual_scene_footswitch_and_bias_watcher_preserve_preset_set() {
        let fx = TempFixture::new("scene_switches");
        let mut session = SetupSession::new(true);

        let auto_set = fx.catalog.song_preset_sets("pneuma", &fx.presets)[0].clone();
        let _ = activate_set(
            &mut session,
            &fx,
            "pneuma",
            auto_set.clone(),
            "AI Bass".into(),
            |_| 1,
        );
        assert_eq!(session.active_tab_part_key(), Some(auto_set.id.as_str()));

        // BIAS FX 2 comes up.
        let _ = session.on_bias_state_changed(true, |_| 1);
        assert!(session.bias_running());

        // Manual switch to scene 7 (member 2, local 3) preserves Preset Set identity & preferred Part key.
        let p_man = session.select_scene_manual(7);
        assert_eq!(session.active_scene(), Some(7));
        assert_eq!(
            p_man.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_2".into(),
                local_scene: Some(3),
            })
        );
        assert_eq!(session.active_tab_part_key(), Some(auto_set.id.as_str()));

        // Physical footswitch is ignored while a Preset Set is active (ADR 0005).
        let p_fs_ignored = session.on_footswitch_scene(2);
        assert!(!p_fs_ignored.refresh_scene_buttons);
        assert_eq!(p_fs_ignored.midi_switch, None);
        assert_eq!(session.active_scene(), Some(7));

        // BIAS stops -> clears active_scene.
        let _ = session.on_bias_state_changed(false, |_| 1);
        assert_eq!(session.active_scene(), None);
        let p_fs_stopped = session.on_footswitch_scene(2);
        assert!(!p_fs_stopped.refresh_scene_buttons);

        // On a standalone Preset while BIAS is running, footswitch updates active_scene.
        let gtr = fx.presets[2].clone();
        let _ = activate_preset(&mut session, &fx, "pneuma", gtr, |_| 1);
        let _ = session.on_bias_state_changed(true, |_| 1);
        let p_fs = session.on_footswitch_scene(3);
        assert!(p_fs.refresh_scene_buttons);
        assert_eq!(session.active_scene(), Some(3));
    }

    #[test]
    fn playhead_seek_and_auto_switch_off_derive_flags_post_transition() {
        let fx = TempFixture::new("playhead_auto");
        let mut session = SetupSession::new(false);

        let schism_bass = fx.presets[3].clone();
        let p_off = activate_preset(&mut session, &fx, "schism", schism_bass, |_| 1);
        assert!(!p_off.will_auto_switch);

        // Turn Auto-Switch on -> post-transition will_auto_switch becomes true.
        let p_on = session.set_auto_switch(true);
        assert!(p_on.will_auto_switch);
        assert!(p_on.prefs_patch.unwrap().auto_switch);

        // Paused playhead tick without force does not dispatch MIDI.
        let p_paused = session.on_playhead_tick(&fx.catalog, 25.0, false, false);
        assert_eq!(p_paused.midi_switch, None);

        // Playing tick at 25.0s crosses into scene 2 and dispatches MIDI.
        let p_play = session.on_playhead_tick(&fx.catalog, 25.0, true, false);
        assert_eq!(
            p_play.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_schism_bass".into(),
                local_scene: Some(2),
            })
        );

        // Same span deduplicates.
        assert_eq!(
            session
                .on_playhead_tick(&fx.catalog, 26.0, true, false)
                .midi_switch,
            None
        );

        // Force seek re-dispatches even on same key.
        assert_eq!(
            session
                .on_playhead_tick(&fx.catalog, 26.0, true, true)
                .midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_schism_bass".into(),
                local_scene: Some(2),
            })
        );

        // Empty Guitar timeline on Schism -> post-transition will_auto_switch becomes false.
        let p_empty = session.set_timeline_inst(&fx.catalog, "guitar");
        assert!(!p_empty.will_auto_switch);
        assert!(!p_empty.auto_btn_sensitive);
    }

    #[test]
    fn recording_seed_input_uses_active_setup_resolved_markers() {
        let mut fx = TempFixture::new("rec_seed");
        let mut session = SetupSession::new(true);

        let manual_rec = fx
            .catalog
            .create_manual_preset_set(
                "pneuma",
                "Rec Rig",
                "bass",
                &["u_bass_1".into(), "u_bass_2".into()],
                &fx.presets,
            )
            .unwrap();
        let manual = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|s| s.id == manual_rec.id)
            .unwrap();
        let override_markers = vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "Scene 1".into(),
            },
            Marker {
                time: 8.0,
                scene: 6,
                label: "Scene 6".into(),
            },
        ];
        fx.catalog
            .save_preset_set_timeline("pneuma", &manual, &override_markers)
            .unwrap();
        let refreshed = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|s| s.id == manual.id)
            .unwrap();

        let _ = activate_set(
            &mut session,
            &fx,
            "pneuma",
            refreshed,
            "AI Bass".into(),
            |_| 1,
        );

        let seed = session
            .build_recording_seed_input(&TabTimingMap::default(), Some((0.0, 20.0)), Some(8), None)
            .expect("seed input");
        assert_eq!(seed.slug, "pneuma");
        assert_eq!(seed.duration_s, 700.0);
        assert_eq!(seed.markers, override_markers);
        assert_eq!(seed.loop_range, Some((0.0, 20.0)));
        assert_eq!(seed.max_scenes, Some(8));

        // Verify Timelines import isn't flagged unused.
        let _ = Timelines::default();
    }

    #[test]
    fn playhead_tick_and_bias_state_feed_standalone_preset_selection_and_deduplicate_midi() {
        let fx = TempFixture::new("playhead_bias_standalone");
        let mut session = SetupSession::new(true);
        let p_none = activate_none(&mut session, &fx, "pneuma");
        assert!(p_none.clear_tab_part_to_default);
        assert_eq!(p_none.midi_switch, None);

        let _ = session.on_playhead_tick(&fx.catalog, 35.0, true, false);
        let _ = session.on_bias_state_changed(true, |_| 4);
        assert_eq!(session.playhead_pos(), 35.0);
        assert!(session.playing());
        assert!(session.bias_running());

        let preset = fx.presets[0].clone(); // u_bass_1 (preferred_tab_part = 2 in TempFixture)
        let plan = activate_preset(&mut session, &fx, "pneuma", preset, |_| 4);

        // Single deduplicated MIDI switch targeting the Auto-Switch Scene at 35.0s.
        assert_eq!(
            plan.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_1".into(),
                local_scene: Some(3),
            })
        );
        assert_eq!(plan.preferred_tab_part, Some(2));
        assert!(!plan.clear_tab_part_to_default);
        assert_eq!(session.active_scene(), Some(3));
        assert_eq!(session.active_member_count(), 1);
        assert_eq!(
            session.prefs_identity(),
            ("pneuma".into(), "u_bass_1".into(), String::new())
        );
        assert!(plan.prefs_patch.is_some());
    }

    #[test]
    fn return_from_lick_mode_reloads_same_song_and_restores_standalone_preset_only_if_diverged() {
        let fx = TempFixture::new("return_lick_standalone");
        let mut session = SetupSession::new(true);
        let _ = session.on_bias_state_changed(true, |_| 1);
        let preset = fx.presets[0].clone(); // u_bass_1
        let _ = activate_preset(&mut session, &fx, "pneuma", preset, |_| 1);

        // Diverged = false: reloads same Song audio/UI, skips redundant MIDI.
        let plan_same = session.return_from_lick_mode(
            &fx.catalog,
            &fx.presets,
            LickExitRequest {
                song_slug: "pneuma",
                preset_uuid: Some("u_bass_1"),
                preset_set_id: None,
                playhead_s: 35.0,
                bias_preset_diverged: false,
            },
            |_| 1,
        );
        assert!(plan_same.reload_song_audio_ui);
        assert_eq!(
            plan_same.song_loaded.as_ref().map(|s| s.slug.as_str()),
            Some("pneuma")
        );
        assert_eq!(plan_same.midi_switch, None);
        assert_eq!(session.playhead_pos(), 35.0);
        assert!(!session.playing());

        // Diverged = true: reloads same Song and sends MIDI targeting Auto-Switch Scene at 35.0s.
        let plan_div = session.return_from_lick_mode(
            &fx.catalog,
            &fx.presets,
            LickExitRequest {
                song_slug: "pneuma",
                preset_uuid: Some("u_bass_1"),
                preset_set_id: None,
                playhead_s: 35.0,
                bias_preset_diverged: true,
            },
            |_| 1,
        );
        assert!(plan_div.reload_song_audio_ui);
        assert_eq!(
            plan_div.song_loaded.as_ref().map(|s| s.slug.as_str()),
            Some("pneuma")
        );
        assert_eq!(
            plan_div.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_1".into(),
                local_scene: Some(3),
            })
        );
        assert_eq!(session.active_scene(), Some(3));
    }

    #[test]
    fn return_from_lick_mode_restores_preset_set_scene_when_diverged_and_skips_when_not() {
        let mut fx = TempFixture::new("return_lick_pset");
        let pset_rec = fx
            .catalog
            .create_manual_preset_set(
                "pneuma",
                "Live Set",
                "bass",
                &["u_bass_1".into(), "u_bass_2".into()],
                &fx.presets,
            )
            .expect("create preset set");
        let pset = fx
            .catalog
            .list_playable_songs(&fx.presets)
            .into_iter()
            .find(|s| s.slug == "pneuma")
            .and_then(|s| s.preset_sets.into_iter().find(|p| p.id == pset_rec.id))
            .expect("playable preset set");

        let mut session = SetupSession::new(false);
        let _ = session.on_bias_state_changed(true, |_| 1);
        let _ = activate_set(
            &mut session,
            &fx,
            "pneuma",
            pset.clone(),
            "AI Bass".into(),
            |_| 1,
        );
        // Manually select Scene 6 (member 2, local scene 2).
        let _ = session.select_scene_manual(6);
        assert_eq!(session.active_scene(), Some(6));

        // Diverged = false: skips MIDI and keeps Scene 6.
        let plan_same = session.return_from_lick_mode(
            &fx.catalog,
            &fx.presets,
            LickExitRequest {
                song_slug: "pneuma",
                preset_uuid: None,
                preset_set_id: Some(&pset.id),
                playhead_s: 12.0,
                bias_preset_diverged: false,
            },
            |_| 1,
        );
        assert!(plan_same.reload_song_audio_ui);
        assert_eq!(plan_same.midi_switch, None);
        assert_eq!(session.active_scene(), Some(6));

        // Diverged = true: restores member 2 local scene 2 (Scene 6).
        let plan_div = session.return_from_lick_mode(
            &fx.catalog,
            &fx.presets,
            LickExitRequest {
                song_slug: "pneuma",
                preset_uuid: None,
                preset_set_id: Some(&pset.id),
                playhead_s: 12.0,
                bias_preset_diverged: true,
            },
            |_| 1,
        );
        assert!(plan_div.reload_song_audio_ui);
        assert_eq!(
            plan_div.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_2".into(),
                local_scene: Some(2),
            })
        );
        assert_eq!(session.active_scene(), Some(6));
    }

    #[test]
    fn activate_resolves_preset_set_linked_preset_and_single_transition_across_entrypoints() {
        let mut fx = TempFixture::new("activate_unified");
        let pset_rec = fx
            .catalog
            .create_manual_preset_set(
                "pneuma",
                "Live Set",
                "bass",
                &["u_bass_1".into(), "u_bass_2".into()],
                &fx.presets,
            )
            .expect("create preset set");
        let pset = fx
            .catalog
            .list_playable_songs(&fx.presets)
            .into_iter()
            .find(|s| s.slug == "pneuma")
            .and_then(|s| s.preset_sets.into_iter().find(|p| p.id == pset_rec.id))
            .expect("playable preset set");

        // Link u_gtr_1 to schism so schism has a linked standalone preset (no Preset Set).
        fx.catalog
            .link_preset_to_song("u_gtr_1", "schism")
            .expect("link preset to schism");

        // Add a third song with no Preset Set and no linked preset.
        let bare_dir = fx.dir.join("songs").join("bare");
        fs::create_dir_all(&bare_dir).unwrap();
        fs::write(bare_dir.join("full.mp3"), b"mp3").unwrap();
        let songs_file = fx.dir.join("songs.json");
        let mut json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
        json["songs"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "slug": "bare",
                "title": "Bare",
                "duration": 120.0,
                "tracks": { "full": "bare/full.mp3" },
                "timelines": { "bass": [], "guitar": [] }
            }));
        fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
        fx.catalog = SongCatalog::new(songs_file, fx.dir.join("songs"));

        let mut session = SetupSession::new(false);

        // 1. Default activation on pneuma (Playlist/Repertoire/Catalog row) resolves its PresetSet.
        let p_pneuma = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(p_pneuma.reload_song_audio_ui);
        assert_eq!(
            p_pneuma.song_loaded.as_ref().map(|s| s.slug.as_str()),
            Some("pneuma")
        );
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::PresetSet { set, .. } if set.id == pset.id
        ));
        assert_eq!(
            p_pneuma
                .prefs_patch
                .as_ref()
                .map(|p| p.last_preset_set_id.as_str()),
            Some(pset.id.as_str())
        );

        // 2. skip_if_same_song avoids redundant rebuild & MIDI send on already-active Song.
        let p_skip = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                skip_if_same_song: true,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(!p_skip.reload_song_audio_ui);
        assert!(p_skip.song_loaded.is_none());
        assert!(p_skip.midi_switch.is_none());
        assert!(!p_skip.refresh_player_widgets);

        // 3. Playlist auto-advance / default activation to schism resolves its linked bass Preset.
        let p_schism = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "schism",
                target: ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(p_schism.reload_song_audio_ui);
        assert_eq!(
            p_schism.song_loaded.as_ref().map(|s| s.slug.as_str()),
            Some("schism")
        );
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::StandalonePreset { uuid, .. } if uuid == "u_schism_bass"
        ));

        // 3b. When a shared standalone Preset is active and linked to target Song,
        // prefer_current_if_linked preserves it across the Song switch.
        let gtr = fx.presets[2].clone();
        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::StandalonePreset(gtr),
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "schism",
                target: ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::StandalonePreset { uuid, .. } if uuid == "u_gtr_1"
        ));

        // 4. Selecting a Preset Set under an unloaded Song executes ONE transition (no prior song load).
        let p_direct_set = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::PresetSet {
                    set: pset.clone(),
                    member0_bank: "AI Bass".into(),
                },
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(p_direct_set.reload_song_audio_ui);
        assert_eq!(
            p_direct_set.song_loaded.as_ref().map(|s| s.slug.as_str()),
            Some("pneuma")
        );
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::PresetSet { set, .. } if set.id == pset.id
        ));
        assert_eq!(
            p_direct_set.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_1".into(),
                local_scene: None,
            })
        );

        // 5. Bare song resolves cleanly to NoPreset.
        let p_bare = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "bare",
                target: ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(p_bare.reload_song_audio_ui);
        assert_eq!(session.active_setup(), &ActiveSetup::NoPreset);
        assert_eq!(p_bare.midi_switch, None);

        // 6. PresetSetById and StandalonePresetByUuid resolve correctly and fall back to NoPreset when missing.
        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::PresetSetById(pset.id.clone()),
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::PresetSet { set, .. } if set.id == pset.id
        ));

        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "schism",
                target: ActivationTarget::StandalonePresetByUuid("u_gtr_1".into()),
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(matches!(
            session.active_setup(),
            ActiveSetup::StandalonePreset { uuid, .. } if uuid == "u_gtr_1"
        ));

        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "schism",
                target: ActivationTarget::PresetSetById("missing-set".into()),
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert_eq!(session.active_setup(), &ActiveSetup::NoPreset);
    }

    #[test]
    fn lick_mode_entry_tracking_and_return_flow_through_setup_session() {
        let fx = TempFixture::new("lick_mode_owned");
        let mut session = SetupSession::new(false);
        let _ = session.on_bias_state_changed(true, |_| 1);
        let bass = fx.presets[0].clone();
        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::StandalonePreset(bass),
                skip_if_same_song: false,
                persist_prefs: true,
            },
            |_| 1,
        );
        let _ = session.select_scene_manual(2);

        // Entering an unlinked Lick captures return context and emits no MIDI switch.
        let t1 = session.enter_lick_mode(&fx.presets, 42.5, None);
        assert_eq!(t1, None);
        assert!(session.in_lick_mode());
        assert!(!session.lick_preset_diverged());
        let ctx = session
            .lick_return_context()
            .expect("captured return context");
        assert_eq!(ctx.song_slug, "pneuma");
        assert_eq!(ctx.playhead_s, 42.5);
        assert_eq!(ctx.preset_uuid.as_deref(), Some("u_bass_1"));
        assert_eq!(ctx.preset_set_id, None);

        // Switching to a Lick linked to u_gtr_1 emits a single Scene 1 switch and marks diverged.
        let t2 = session.enter_lick_mode(&fx.presets, 10.0, Some("u_gtr_1"));
        assert_eq!(
            t2,
            Some(SwitchTarget {
                preset_uuid: "u_gtr_1".into(),
                local_scene: Some(1),
            })
        );
        assert!(session.lick_preset_diverged());
        // Original Song return context is preserved across Lick -> Lick switches.
        assert_eq!(
            session.lick_return_context().map(|c| c.playhead_s),
            Some(42.5)
        );

        // Switching to another unlinked Lick preserves diverged state and emits no MIDI switch.
        let t3 = session.enter_lick_mode(&fx.presets, 3.0, None);
        assert_eq!(t3, None);
        assert!(session.lick_preset_diverged());

        // Exiting Lick Mode clears state, reloads return Song, and restores Scene 2 via MIDI.
        let (ret_ctx, plan) = session.exit_lick_mode(&fx.catalog, &fx.presets, |_| 1);
        assert_eq!(ret_ctx.map(|c| c.song_slug), Some("pneuma".to_string()));
        assert!(!session.in_lick_mode());
        assert!(session.lick_return_context().is_none());
        assert!(!session.lick_preset_diverged());
        assert!(plan.reload_song_audio_ui);
        assert_eq!(
            plan.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_1".into(),
                local_scene: Some(2),
            })
        );
        assert_eq!(session.active_scene(), Some(2));

        // Activating the same Song while in Lick Mode clears Lick Mode and forces audio reload
        // even when skip_if_same_song is true.
        let _ = session.enter_lick_mode(&fx.presets, 15.0, None);
        assert!(session.in_lick_mode());
        let p_reenter = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::ResolveSongDefault {
                    prefer_current_if_linked: true,
                },
                skip_if_same_song: true,
                persist_prefs: true,
            },
            |_| 1,
        );
        assert!(!session.in_lick_mode());
        assert!(p_reenter.reload_song_audio_ui);
        assert_eq!(
            p_reenter.song_loaded.as_ref().map(|s| s.slug.as_str()),
            Some("pneuma")
        );
    }

    #[test]
    fn switch_for_detected_instrument_uses_linked_preset_or_fallback() {
        let fx = TempFixture::new("inst-detect-switch");
        let mut session = SetupSession::new(false);
        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "pneuma",
                target: ActivationTarget::StandalonePresetByUuid("u_bass_1".into()),
                skip_if_same_song: false,
                persist_prefs: false,
            },
            |_| 1,
        );
        assert_eq!(session.active_setup().instrument(), Some("bass"));

        // Linked guitar preset on same Song switches directly and updates fallback.
        let p_gtr =
            session.switch_for_detected_instrument(&fx.catalog, &fx.presets, "guitar", |_| 1);
        assert_eq!(session.active_setup().instrument(), Some("guitar"));
        assert_eq!(session.last_preset_guitar_uuid(), "u_gtr_1");
        assert_eq!(
            p_gtr.midi_switch.as_ref().map(|t| t.preset_uuid.as_str()),
            Some("u_gtr_1")
        );

        // Song `schism` has a linked bass preset (`u_schism_bass`) -> picks it.
        // Switching to `guitar` (no linked guitar preset on `schism`) falls back to
        // SetupSession's persisted `last_preset_guitar_uuid` without mutating songs.json.
        let mut session2 = SetupSession::new(false);
        session2.set_last_preset_fallbacks("u_bass_1", "u_gtr_1");
        let _ = session2.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "schism",
                target: ActivationTarget::NoPreset,
                skip_if_same_song: false,
                persist_prefs: false,
            },
            |_| 1,
        );
        let p_linked =
            session2.switch_for_detected_instrument(&fx.catalog, &fx.presets, "bass", |_| 1);
        assert_eq!(
            p_linked
                .midi_switch
                .as_ref()
                .map(|t| t.preset_uuid.as_str()),
            Some("u_schism_bass")
        );
        assert_eq!(session2.last_preset_bass_uuid(), "u_schism_bass");
        assert!(matches!(
            session2.active_setup(),
            ActiveSetup::StandalonePreset {
                linked_song_slug: Some(slug),
                ..
            } if slug == "schism"
        ));

        let p_fb =
            session2.switch_for_detected_instrument(&fx.catalog, &fx.presets, "guitar", |_| 1);
        assert_eq!(
            p_fb.midi_switch.as_ref().map(|t| t.preset_uuid.as_str()),
            Some("u_gtr_1")
        );
        assert!(matches!(
            session2.active_setup(),
            ActiveSetup::StandalonePreset {
                linked_song_slug: None,
                ..
            }
        ));
    }

    #[test]
    fn refresh_active_song_loops_and_tabs_reflect_catalog_edits() {
        let mut fx = TempFixture::new("refresh_loops_tabs");
        let mut session = SetupSession::new(false);
        let _ = activate_none(&mut session, &fx, "pneuma");
        assert!(session.song().unwrap().loops.is_empty());

        let new_loop = crate::song_catalog::SavedLoop {
            id: "l1".into(),
            label: "Intro Riff".into(),
            start_s: 0.0,
            end_s: 12.0,
            start_coord: None,
            end_coord: None,
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        let _ = fx.catalog.add_song_loop("pneuma", new_loop).unwrap();
        assert!(session.refresh_active_song_loops(&fx.catalog));
        assert_eq!(session.song().unwrap().loops.len(), 1);
        assert_eq!(session.song().unwrap().loops[0].label, "Intro Riff");

        let _ = fx.catalog.update_tabs_offset("pneuma", 1.25).unwrap();
        assert!(session.refresh_active_song_tabs(&fx.catalog));
        assert!((session.song().unwrap().tabs.offset - 1.25).abs() < 1e-6);
    }

    const BIAS_RUNNING: bool = true;
    const BIAS_STOPPED: bool = false;
    const AUTO_ON: bool = true;
    const AUTO_OFF: bool = false;
    // (drawer open, persisted Plain Dry DI preference)
    const OPEN_DRY: (bool, bool) = (true, true);
    const OPEN_WET: (bool, bool) = (true, false);
    const CLOSED_DRY: (bool, bool) = (false, true);
    const CLOSED_WET: (bool, bool) = (false, false);

    fn configure_recording(session: &mut SetupSession, fx: &TempFixture, open: bool, dry: bool) {
        if open {
            session.open_rec_drawer(dry, || dry_library(fx));
        } else {
            session.set_rec_dry_monitor(dry, None, || panic!("drawer closed"));
        }
    }

    #[test]
    fn manual_scene_selection_updates_the_semaphore_even_when_midi_is_suppressed() {
        let fx = recording_fixture("manual_scene_midi");
        for ((open, dry), auto, expected) in [
            (OPEN_DRY, AUTO_ON, None),
            (OPEN_DRY, AUTO_OFF, None),
            (OPEN_WET, AUTO_ON, Some("u_schism_bass")),
            (OPEN_WET, AUTO_OFF, Some("u_schism_bass")),
            (CLOSED_DRY, AUTO_ON, Some("u_schism_bass")),
            (CLOSED_WET, AUTO_OFF, Some("u_schism_bass")),
        ] {
            let mut session = SetupSession::new(auto);
            session.on_bias_state_changed(true, |_| 1);
            activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
            configure_recording(&mut session, &fx, open, dry);
            let plan = session.select_scene_manual(3);
            assert_eq!(session.active_scene(), Some(3));
            assert!(plan.refresh_scene_buttons);
            assert_eq!(
                plan.midi_switch,
                expected.map(|uuid| SwitchTarget {
                    preset_uuid: uuid.into(),
                    local_scene: Some(3),
                }),
                "drawer={open}, dry={dry}, auto={auto}"
            );
        }
    }

    #[test]
    fn playhead_and_manual_scene_selection_respect_suppression_across_preset_set_members() {
        let fx = recording_fixture("preset_set_scene_midi");
        let set = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|set| set.origin == PresetSetOrigin::AutoGrouped)
            .unwrap();
        let target = |local_scene| {
            Some(SwitchTarget {
                preset_uuid: "u_bass_2".into(),
                local_scene: Some(local_scene),
            })
        };
        for (running, (open, dry), auto, manual, tick, scene) in [
            (BIAS_RUNNING, OPEN_DRY, AUTO_ON, None, None, 6),
            (BIAS_STOPPED, OPEN_DRY, AUTO_ON, None, None, 6),
            (BIAS_RUNNING, OPEN_DRY, AUTO_OFF, None, None, 7),
            (BIAS_RUNNING, OPEN_WET, AUTO_ON, target(3), target(2), 6),
            (BIAS_RUNNING, CLOSED_DRY, AUTO_ON, target(3), target(2), 6),
            (BIAS_RUNNING, CLOSED_WET, AUTO_OFF, target(3), None, 7),
        ] {
            let mut session = SetupSession::new(auto);
            session.on_bias_state_changed(running, |_| 1);
            activate_set(
                &mut session,
                &fx,
                "pneuma",
                set.clone(),
                "AI Bass".into(),
                |_| 1,
            );
            configure_recording(&mut session, &fx, open, dry);
            let plan = session.select_scene_manual(7);
            assert_eq!(session.active_scene(), Some(7));
            assert!(plan.refresh_scene_buttons);
            assert_eq!(plan.midi_switch, manual);

            let plan = session.on_playhead_tick(&fx.catalog, 65.0, true, false);
            assert_eq!(session.active_scene(), Some(scene));
            assert_eq!(plan.refresh_scene_buttons, auto);
            assert_eq!(
                plan.midi_switch, tick,
                "drawer={open}, dry={dry}, auto={auto}"
            );

            let repeat = session.on_playhead_tick(&fx.catalog, 66.0, true, false);
            assert!(!repeat.refresh_scene_buttons);
            assert_eq!(repeat.midi_switch, None);
        }
    }

    #[test]
    fn recording_loop_follows_its_target_only_with_auto_switching() {
        let fx = recording_fixture("recording_loop_follow");
        let set = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|set| set.origin == PresetSetOrigin::AutoGrouped)
            .unwrap();
        for (running, (open, dry), auto, highlighted, midi) in [
            (BIAS_RUNNING, OPEN_DRY, AUTO_ON, 7, None),
            (BIAS_STOPPED, OPEN_DRY, AUTO_ON, 7, None),
            (BIAS_RUNNING, OPEN_DRY, AUTO_OFF, 2, None),
            (BIAS_RUNNING, OPEN_WET, AUTO_OFF, 2, None),
            (BIAS_RUNNING, OPEN_WET, AUTO_ON, 7, Some("u_bass_2")),
            (BIAS_RUNNING, CLOSED_DRY, AUTO_ON, 7, Some("u_bass_2")),
        ] {
            let mut session = SetupSession::new(auto);
            session.on_bias_state_changed(running, |_| 1);
            activate_set(
                &mut session,
                &fx,
                "pneuma",
                set.clone(),
                "AI Bass".into(),
                |_| 1,
            );
            session.select_scene_manual(2);
            configure_recording(&mut session, &fx, open, dry);
            let plan = session.follow_recording_loop(7);
            assert_eq!(session.active_scene(), Some(highlighted));
            assert_eq!(plan.refresh_scene_buttons, auto);
            assert_eq!(
                plan.midi_switch,
                midi.map(|uuid| SwitchTarget {
                    preset_uuid: uuid.into(),
                    local_scene: Some(3),
                })
            );
        }
    }

    #[test]
    fn no_preset_still_highlights_manual_and_timeline_scenes_without_midi() {
        let fx = TempFixture::new("no_preset_scene_midi");
        let mut session = SetupSession::new(true);
        session.on_bias_state_changed(true, |_| 1);
        activate_none(&mut session, &fx, "schism");

        let manual = session.select_scene_manual(4);
        assert_eq!(session.active_scene(), Some(4));
        assert!(manual.refresh_scene_buttons);
        assert_eq!(manual.midi_switch, None);

        let tick = session.on_playhead_tick(&fx.catalog, 25.0, true, false);
        assert_eq!(session.active_scene(), Some(2));
        assert!(tick.refresh_scene_buttons);
        assert_eq!(tick.midi_switch, None);

        let follow = session.follow_recording_loop(3);
        assert_eq!(session.active_scene(), Some(3));
        assert!(follow.refresh_scene_buttons);
        assert_eq!(follow.midi_switch, None);
    }

    #[test]
    fn plain_di_toggle_restores_a_valid_auto_loop_or_the_current_scene() {
        let fx = recording_fixture("plain_di_restore");
        for (auto, target, restored) in [
            (true, Some(4), 4),
            (true, Some(16), 2),
            (true, None, 2),
            (false, Some(4), 3),
        ] {
            let mut session = SetupSession::new(auto);
            activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
            session.open_rec_drawer(true, || dry_library(&fx));
            session.select_scene_manual(3);
            let tick = session.on_playhead_tick(&fx.catalog, 25.0, true, false);
            assert_eq!(tick.midi_switch, None);
            assert_eq!(
                session
                    .set_rec_dry_monitor(false, target, || unreachable!())
                    .midi_switch,
                Some(SwitchTarget {
                    preset_uuid: "u_schism_bass".into(),
                    local_scene: Some(restored),
                })
            );
            assert_eq!(session.active_scene(), Some(restored));
        }
    }

    #[test]
    fn closing_recording_restores_the_selected_member_then_resumes_the_timeline() {
        let fx = recording_fixture("recording_close");
        let mut session = SetupSession::new(true);
        let mut set = fx
            .catalog
            .song_preset_sets("pneuma", &fx.presets)
            .into_iter()
            .find(|set| set.origin == PresetSetOrigin::AutoGrouped)
            .unwrap();
        set.member_uuids
            .extend(["u_bass_3".into(), "u_bass_4".into()]);
        activate_set(&mut session, &fx, "pneuma", set, "AI Bass".into(), |_| 1);
        let opened = session.open_rec_drawer(true, || dry_library(&fx));
        assert_eq!(
            opened.midi_switch,
            Some(SwitchTarget {
                preset_uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
                local_scene: Some(1),
            })
        );
        let tick = session.on_playhead_tick(&fx.catalog, 65.0, true, false);
        assert_eq!(tick.midi_switch, None);
        assert_eq!(session.follow_recording_loop(16).midi_switch, None);
        assert_eq!(session.active_scene(), Some(16));
        assert_eq!(
            session.close_rec_drawer().midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_4".into(),
                local_scene: Some(4),
            })
        );
        assert_eq!(session.close_rec_drawer().midi_switch, None);
        let resumed = session.on_playhead_tick(&fx.catalog, 66.0, true, false);
        assert_eq!(
            resumed.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_bass_2".into(),
                local_scene: Some(2),
            })
        );
    }

    #[test]
    fn plain_di_suppresses_same_song_preset_changes_until_a_song_reload() {
        let fx = recording_fixture("plain_di_song_reload");
        let mut session = SetupSession::new(true);
        activate_preset(&mut session, &fx, "pneuma", fx.presets[0].clone(), |_| 1);
        session.open_rec_drawer(true, || dry_library(&fx));

        let same = activate_preset(&mut session, &fx, "pneuma", fx.presets[2].clone(), |_| 1);
        assert_eq!(session.active_scene(), Some(2));
        assert_eq!(same.midi_switch, None);
        assert_eq!(same.preset_override_instrument.as_deref(), Some("guitar"));

        let reload = activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
        assert_eq!(reload.preset_override_instrument, None);
        assert_eq!(
            reload.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_schism_bass".into(),
                local_scene: Some(1),
            })
        );
        assert!(!session.is_rec_dry_monitor_active());
        assert!(session.select_scene_manual(2).midi_switch.is_some());
    }

    #[test]
    fn missing_plain_di_on_reopen_allows_the_selected_recording_loop_to_sound() {
        let fx = recording_fixture("plain_di_missing");
        let mut session = SetupSession::new(true);
        activate_preset(&mut session, &fx, "schism", fx.presets[3].clone(), |_| 1);
        session.open_rec_drawer(true, || dry_library(&fx));
        let missing = session.open_rec_drawer(true, RecordingMidiLibrary::default);
        assert!(missing.plain_dry_unavailable);
        assert_eq!(missing.midi_switch, None);
        assert_eq!(
            session.follow_recording_loop(4).midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_schism_bass".into(),
                local_scene: Some(4),
            })
        );
        assert_eq!(session.close_rec_drawer().midi_switch, None);
    }

    #[test]
    fn rec_dry_monitor_enter_exit_preserves_setup_and_handles_missing() {
        let fx = recording_fixture("rec_dry_mon");

        let mut session = SetupSession::new(true);
        let _ = session.activate(
            &fx.catalog,
            &fx.presets,
            ActivationRequest {
                song_slug: "schism",
                target: ActivationTarget::StandalonePresetByUuid("u_schism_bass".into()),
                skip_if_same_song: false,
                persist_prefs: false,
            },
            |_| 1,
        );
        let _ = session.select_scene_manual(3);
        let before_setup = session.active_setup().clone();
        let before_scene = session.active_scene();

        let unmapped = session.open_rec_drawer(true, || (fx.presets.clone(), Default::default()));
        assert!(unmapped.plain_dry_unavailable);
        assert!(unmapped.midi_switch.is_none());
        assert!(!session.is_rec_dry_monitor_active());

        let enter = session.set_rec_dry_monitor(true, None, || dry_library(&fx));
        assert_eq!(
            enter.midi_switch,
            Some(SwitchTarget {
                preset_uuid: crate::bias_library::PLAIN_DRY_PRESET_UUID.into(),
                local_scene: Some(1),
            })
        );
        assert_eq!(*session.active_setup(), before_setup);
        assert_eq!(session.active_scene(), before_scene);

        let exit = session.set_rec_dry_monitor(false, None, || unreachable!());
        assert_eq!(
            exit.midi_switch,
            Some(SwitchTarget {
                preset_uuid: "u_schism_bass".into(),
                local_scene: Some(3),
            })
        );
        assert!(!session.is_rec_dry_monitor_active());
        assert_eq!(session.close_rec_drawer().midi_switch, None);

        // NoPreset still allows an explicit Plain Dry DI switch, but no Song MIDI.
        activate_none(&mut session, &fx, "schism");
        assert!(
            session
                .open_rec_drawer(true, || dry_library(&fx))
                .midi_switch
                .is_some()
        );
        assert!(session.close_rec_drawer().midi_switch.is_none());
        assert!(!session.is_rec_dry_monitor_active());
    }
}
