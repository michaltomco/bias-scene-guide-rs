//! Headless Play-mode transport, Loop/Count-In, Speed Ramp, and multi-engine
//! arbitration runtime (`PlaybackRuntime`) owning `PlaybackState` and injected
//! audio-engine adapters. Returns a compact `DirtyUi` bitmask for UI refresh.

use crate::audio_settings::AudioMixSettings;
use crate::count_in::{BeatSource, CountInMode};
use crate::lick_library::{LickPreviewController, LickPreviewEvent};
use crate::metronome::PlayMetronome;
use crate::mpv::{
    DEFAULT_SPEED, DEFAULT_TRANSPOSE, MAX_SPEED, MIN_SPEED, SONG_MIN_SPEED, clamp_transpose,
};
use crate::practice_rec::{CaptureConfig, PracticeEvent, PracticeRecEngine};
use crate::rec_controller::RecordingController;
use crate::recall_buffer::{RecallAuditionEvent, RecallAuditionPlayer};
use crate::song_catalog::ALL_TRACK_MODES;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

const DEFAULT_VOLUME: f64 = 100.0;
const MIN_VOLUME: f64 = 0.0;
const MAX_VOLUME: f64 = 100.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioOwner {
    #[default]
    Idle,
    Mpv,
    LoopCountIn {
        mode: CountInMode,
    },
    PracticeCapture,
    PracticeReview {
        paused: bool,
    },
    RecordingPreview,
    RecordingCapture,
    LickPreview,
    RecallAudition,
}

impl AudioOwner {
    pub fn is_practice_capturing(self) -> bool {
        matches!(self, Self::PracticeCapture)
    }

    pub fn is_practice_reviewing(self) -> bool {
        matches!(self, Self::PracticeReview { .. })
    }

    pub fn is_count_in_active(self) -> bool {
        matches!(self, Self::LoopCountIn { .. })
    }

    pub fn is_recording_active(self) -> bool {
        matches!(self, Self::RecordingPreview | Self::RecordingCapture)
    }

    pub fn is_lick_previewing(self) -> bool {
        matches!(self, Self::LickPreview)
    }

    pub fn is_recall_auditioning(self) -> bool {
        matches!(self, Self::RecallAudition)
    }

    pub fn suppresses_play_metronome(self) -> bool {
        matches!(
            self,
            Self::PracticeCapture
                | Self::PracticeReview { .. }
                | Self::RecordingPreview
                | Self::RecordingCapture
                | Self::LickPreview
                | Self::RecallAudition
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeedChangeSource {
    Slider,
    StepButton,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    SpeedLockedDuringCapture,
    BiasUnavailable,
    NoSelectedPracticePass,
    RecordingBusy,
    NoSongLoaded,
    NoRecordingLayout,
    NoRecordingLoop,
    MixUnavailable,
    LoopNotFound,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoopSpec {
    pub id: String,
    pub start_s: f64,
    pub end_s: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SongSnapshot {
    pub slug: String,
    pub duration_s: f64,
    pub available_mixes: Vec<String>,
    pub scene_marker_times: Vec<f64>,
    pub loops: Vec<LoopSpec>,
}

#[derive(Clone, Debug)]
pub enum PracticeCaptureStart {
    BiasUnavailable,
    Start(Box<CaptureConfig>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingPreviewTarget {
    Backing,
    Take(String),
}

#[derive(Clone)]
pub struct LickPreviewRequest {
    pub lick_id: String,
    pub path: PathBuf,
    pub emit: Arc<dyn Fn(LickPreviewEvent) + Send + Sync>,
}

impl std::fmt::Debug for LickPreviewRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LickPreviewRequest")
            .field("lick_id", &self.lick_id)
            .field("path", &self.path)
            .finish()
    }
}

#[derive(Clone)]
pub struct RecallAuditionRequest {
    pub samples: Arc<Vec<i16>>,
    pub cursor_frame: usize,
    pub loop_flag: Arc<AtomicBool>,
    pub bounds: Arc<Mutex<(usize, usize)>>,
    pub emit: Arc<dyn Fn(RecallAuditionEvent) + Send + Sync>,
}

impl std::fmt::Debug for RecallAuditionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecallAuditionRequest")
            .field("frames", &(self.samples.len() / 2))
            .field("cursor_frame", &self.cursor_frame)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub enum PlaybackIntent {
    // Transport
    TogglePlay {
        practice_popover_open: bool,
    },
    SeekTo {
        target_s: f64,
    },
    SeekBy {
        delta_s: f64,
    },
    JumpSceneMarker {
        delta: i32,
    },

    // Shared mix / volume / mute / transpose / metronome
    SetAudioMix {
        mix_mode: String,
    },
    CycleAudioMix {
        delta: i32,
    },
    SetVolume {
        volume: f64,
    },
    ToggleMute,
    SetTranspose {
        semitones: i32,
    },
    ToggleMetronome,

    // Loop & Count-In
    SetLoopSpeed {
        speed: f64,
        source: SpeedChangeSource,
    },
    SetLoopEnabled {
        enabled: bool,
    },
    SelectLoop {
        loop_id: String,
    },
    AddLoop {
        loop_spec: LoopSpec,
        seek: bool,
    },
    DeleteLoop {
        loop_id: String,
    },
    SyncLoops {
        loops: Vec<LoopSpec>,
        seek_to_start: bool,
    },
    NudgeSelectedLoop {
        is_start: bool,
        new_start_s: f64,
        new_end_s: f64,
    },
    #[allow(dead_code)] // Retained for PlaybackCoordinator count-in state-machine tests.
    ToggleCountIn,
    #[allow(dead_code)] // Retained for PlaybackCoordinator count-in state-machine tests.
    ToggleSilentCountIn,
    CountInFinished {
        pos_s: f64,
        playing: bool,
    },
    CancelLoopCountIn,

    // Practice Recording
    StartPracticeCapture(PracticeCaptureStart),
    StopPracticeCapture,
    PracticeCaptureEnded,
    StartPracticeReview {
        has_selected_pass: bool,
    },
    TogglePracticeReviewPause,
    PracticeReviewEnded,
    ClearPracticePasses,
    UpdatePracticePlayhead {
        pos_s: f64,
    },

    // Recording Session drawer & engines
    OpenRecordingDrawer,
    CloseRecordingDrawer,
    StartRecordingPreview {
        target: RecordingPreviewTarget,
        has_layout: bool,
    },
    StopRecordingPreview,
    RecordingPreviewEnded,
    StartRecordingCapture {
        input_port: String,
        has_layout: bool,
        has_loop: bool,
    },
    StopRecordingCapture,
    RecordingCaptureEnded,

    // Lick preview & Recall Buffer audition
    StartLickPreview(LickPreviewRequest),
    StopLickPreview,
    LickPreviewEnded,
    StartRecallAudition(RecallAuditionRequest),
    StopRecallAudition,
    RecallAuditionEnded,

    // Lifecycle & poll tick
    SyncPlayerInit {
        pos_s: f64,
        duration_s: f64,
        playing: bool,
        mix_mode: String,
        volume: f64,
        muted: bool,
        transpose: i32,
    },
    UpdateSceneMarkers {
        times: Vec<f64>,
    },
    SwitchSong {
        song: SongSnapshot,
    },
    EnterLickMode {
        lick_id: String,
        duration_s: f64,
    },
    ExitLickMode {
        song: SongSnapshot,
        mix_mode: String,
        position_s: f64,
    },
    SetLickEphemeralLoop {
        start_s: f64,
        end_s: f64,
        seek: bool,
    },
    ClearLickEphemeralLoop,
    PollTick {
        pos_s: f64,
        extrapolated_pos_s: f64,
        duration_s: f64,
        mpv_playing: bool,
    },
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackState {
    pub owner: AudioOwner,
    pub song_slug: Option<String>,
    pub duration_s: f64,
    pub available_mixes: Vec<String>,
    pub scene_marker_times: Vec<f64>,
    pub position_s: f64,
    pub playing: bool,
    pub mix_mode: String,
    pub volume: f64,
    pub muted: bool,
    pub transpose: i32,
    pub metronome_enabled: bool,
    pub loop_enabled: bool,
    pub selected_loop_id: Option<String>,
    pub loop_range: Option<(f64, f64)>,
    pub loop_speed: f64,
    pub loop_count_in: bool,
    pub loop_silent_count_in: bool,
    pub locked_speed: Option<f64>,
    pub last_loop_check_pos: Option<f64>,
    pub rec_drawer_open: bool,
    pub lick_mode: bool,
    pub loops: Vec<LoopSpec>,
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            owner: AudioOwner::Idle,
            song_slug: None,
            duration_s: 0.0,
            available_mixes: Vec::new(),
            scene_marker_times: Vec::new(),
            position_s: 0.0,
            playing: false,
            mix_mode: "full".to_string(),
            volume: DEFAULT_VOLUME,
            muted: false,
            transpose: DEFAULT_TRANSPOSE,
            metronome_enabled: false,
            loop_enabled: false,
            selected_loop_id: None,
            loop_range: None,
            loop_speed: DEFAULT_SPEED,
            loop_count_in: false,
            loop_silent_count_in: false,
            locked_speed: None,
            last_loop_check_pos: None,
            rec_drawer_open: false,
            lick_mode: false,
            loops: Vec::new(),
        }
    }
}

fn clamp_volume(volume: f64) -> f64 {
    if volume.is_finite() {
        volume.clamp(MIN_VOLUME, MAX_VOLUME)
    } else {
        DEFAULT_VOLUME
    }
}

pub fn clamp_speed_for_mode(speed: f64, lick_mode: bool) -> f64 {
    if !speed.is_finite() {
        return DEFAULT_SPEED;
    }
    let min_s = if lick_mode { MIN_SPEED } else { SONG_MIN_SPEED };
    speed.clamp(min_s, MAX_SPEED)
}

fn snap_speed_for_mode(speed: f64, lick_mode: bool) -> f64 {
    if speed.is_finite() {
        clamp_speed_for_mode((speed * 20.0).round() / 20.0, lick_mode)
    } else {
        DEFAULT_SPEED
    }
}

pub fn effective_speed_in_mode(lick_mode: bool, loop_enabled: bool, loop_speed: f64) -> f64 {
    if lick_mode {
        clamp_speed_for_mode(loop_speed, true)
    } else if loop_enabled {
        clamp_speed_for_mode(loop_speed, false)
    } else {
        DEFAULT_SPEED
    }
}

pub fn effective_speed(loop_enabled: bool, loop_speed: f64) -> f64 {
    effective_speed_in_mode(false, loop_enabled, loop_speed)
}

fn armed_loop_check_pos(
    loop_enabled: bool,
    loop_count_in: bool,
    loop_range: Option<(f64, f64)>,
) -> Option<f64> {
    if loop_enabled && loop_count_in {
        loop_range.map(|(la, _)| la)
    } else {
        None
    }
}

fn should_wrap_loop_count_in(
    prev_pos: Option<f64>,
    audio_now: f64,
    snap_pos: f64,
    playing: bool,
    was_playing: bool,
    la: f64,
    lb: f64,
) -> bool {
    let Some(prev) = prev_pos else {
        return false;
    };
    if playing {
        prev < lb && audio_now >= lb - 0.04
    } else {
        let stop_floor = (lb - 0.5).max(la + 0.04);
        was_playing && prev >= la && prev < lb + 0.5 && snap_pos >= stop_floor
    }
}

fn ordered_available_mixes(available: &[String]) -> Vec<&str> {
    ALL_TRACK_MODES
        .iter()
        .copied()
        .filter(|m| available.iter().any(|a| a == *m))
        .collect()
}

pub fn speed_bounds_for_mode(lick_mode: bool) -> (f64, f64) {
    let min_s = if lick_mode { MIN_SPEED } else { SONG_MIN_SPEED };
    (min_s, MAX_SPEED)
}

// ---------------------------------------------------------------------------
// PlaybackRuntime: deep module owning state + six injected audio engines
// ---------------------------------------------------------------------------

/// Compact bitmask indicating which UI surfaces and follow-up observers need
/// refresh after a [`PlaybackRuntime`] operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirtyUi(u16);

impl DirtyUi {
    pub const TRANSPORT: Self = Self(1 << 0);
    pub const LOOP: Self = Self(1 << 1);
    pub const PRACTICE: Self = Self(1 << 2);
    pub const RECORDING: Self = Self(1 << 3);
    pub const LICKS: Self = Self(1 << 4);
    pub const RECALL: Self = Self(1 << 5);
    pub const TAB_ANIM: Self = Self(1 << 6);
    pub const AUTO_SCENE: Self = Self(1 << 7);
    pub const AUTO_SCENE_FORCE: Self = Self(1 << 8);
    pub const WAVEFORM: Self = Self(1 << 9);
    pub const TAB_TRANSPOSE: Self = Self(1 << 10);
    pub const REC_DRAWER_CLOSE: Self = Self(1 << 11);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOr for DirtyUi {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl std::ops::BitOrAssign for DirtyUi {
    fn bitor_assign(&mut self, rhs: Self) {
        self.insert(rhs);
    }
}

/// Result returned by [`PlaybackRuntime::handle`] and helper mutators.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeOutcome {
    pub dirty: DirtyUi,
    pub speed_locked: bool,
    pub rejected_reason: Option<RejectReason>,
    pub error: Option<String>,
    pub snap_pos: Option<f64>,
    pub cancel_count_in: bool,
    pub start_count_in_at: Option<f64>,
    pub rec_mix_decode: Option<String>,
    pub recall_seq: Option<u64>,
    pub bias_banner: bool,
    pub cleared_practice_passes: bool,
}

impl RuntimeOutcome {
    pub fn merge(&mut self, next: RuntimeOutcome) {
        self.dirty |= next.dirty;
        self.cleared_practice_passes |= next.cleared_practice_passes;
        self.speed_locked |= next.speed_locked;
        if next.cancel_count_in || next.start_count_in_at.is_some() {
            self.cancel_count_in = next.cancel_count_in;
            self.start_count_in_at = next.start_count_in_at;
        }
        if next.snap_pos.is_some() {
            self.snap_pos = next.snap_pos;
        }
        if next.rec_mix_decode.is_some() {
            self.rec_mix_decode = next.rec_mix_decode;
        }
        if next.recall_seq.is_some() {
            self.recall_seq = next.recall_seq;
        }
        if next.bias_banner {
            self.bias_banner = true;
        }
        if next.error.is_some() {
            self.error = next.error;
        }
        if next.rejected_reason.is_some() {
            self.rejected_reason = next.rejected_reason;
        }
    }

    fn reject(reason: RejectReason) -> Self {
        Self {
            speed_locked: reason == RejectReason::SpeedLockedDuringCapture,
            rejected_reason: Some(reason),
            bias_banner: reason == RejectReason::BiasUnavailable,
            ..Self::default()
        }
    }

    fn rolled_back(dirty: DirtyUi, error: String) -> Self {
        Self {
            dirty,
            error: Some(error),
            ..Self::default()
        }
    }

    fn absorb_snap(&mut self, snap: Option<f64>) {
        if let Some(pos_s) = snap {
            self.snap_pos = Some(pos_s);
        }
    }
}

/// Configuration for automatic **Speed Ramp** tempo progression attached to a **Loop**.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedRampConfig {
    pub enabled: bool,
    pub start_speed: f64,
    pub target_speed: f64,
    pub step: f64,
    pub passes_per_step: u32,
    pub count_in_on_step: bool,
}

/// Runtime tracking state for an active **Speed Ramp**.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeedRampState {
    pub config: Option<SpeedRampConfig>,
    pub completed_passes: u32,
    pub active: bool,
}

/// Adapter for the Play-mode audio player (`mpv`).
/// Player-reported runtime state used to seed [`PlaybackState`] right after a
/// **Song** is loaded (`PlaybackIntent::SyncPlayerInit`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerRuntimeSnapshot {
    pub pos_s: f64,
    pub playing: bool,
    pub mix_mode: String,
    pub volume: f64,
    pub muted: bool,
    pub transpose: i32,
}

pub trait PlayModePlayerAdapter {
    fn play(&mut self) -> Result<Option<f64>, String>;
    fn pause(&mut self);
    fn pause_at(&mut self, pos_s: f64) -> Option<f64>;
    fn seek(&mut self, pos_s: f64) -> Option<f64>;
    fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool) -> Option<f64>;
    fn clear_ab_loop(&mut self, resume_if_paused: bool);
    fn set_mix(&mut self, mix_mode: &str);
    fn set_volume(&mut self, volume: f64);
    fn set_mute(&mut self, muted: bool);
    fn set_speed(&mut self, speed: f64);
    fn set_transpose(&mut self, semitones: i32);
    /// Loads a **Song**'s **Audio Mixes** (`mix mode -> path`) into the player.
    fn load_song(
        &mut self,
        slug: &str,
        tracks: std::collections::BTreeMap<String, String>,
        fallback_duration_s: f64,
    );
    /// Current player position, play state, **Audio Mix**, volume, mute and
    /// **Transpose**.
    fn runtime_snapshot(&self) -> PlayerRuntimeSnapshot;
}

/// Bundle of the Play-mode player adapter and all five local-substitutable audio
/// engines owned directly by [`PlaybackRuntime`].
pub struct PlaybackEngines<P> {
    pub player: P,
    pub metronome: PlayMetronome,
    pub practice: Option<PracticeRecEngine>,
    pub recording: RecordingController,
    pub lick_preview: LickPreviewController,
    pub recall_audition: RecallAuditionPlayer,
}

/// Deep playback runtime owning [`PlaybackState`], **Speed Ramp** state,
/// shared [`AudioMixSettings`], the Play-mode player adapter, and all five
/// local-substitutable audio engines. Executes exclusive audio-owner
/// preemption, rollback on engine start failure, parameter fan-out, **Count-In**
/// and **Speed Ramp** transitions atomically, returning a [`RuntimeOutcome`]
/// with dirty flags and explicit deferred UI effects.
pub struct PlaybackRuntime<P> {
    state: PlaybackState,
    speed_ramp: SpeedRampState,
    audio_settings: Arc<AudioMixSettings>,
    engines: PlaybackEngines<P>,
}

impl<P> PlaybackRuntime<P>
where
    P: PlayModePlayerAdapter,
{
    #[cfg(test)]
    pub fn new(engines: PlaybackEngines<P>, audio_settings: Arc<AudioMixSettings>) -> Self {
        Self::with_prefs(engines, audio_settings, false, false)
    }

    pub fn with_prefs(
        engines: PlaybackEngines<P>,
        audio_settings: Arc<AudioMixSettings>,
        loop_count_in: bool,
        loop_silent_count_in: bool,
    ) -> Self {
        engines.recording.set_silent_count_in(loop_silent_count_in);
        Self {
            state: PlaybackState {
                loop_count_in,
                loop_silent_count_in,
                ..PlaybackState::default()
            },
            speed_ramp: SpeedRampState::default(),
            audio_settings,
            engines,
        }
    }

    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    #[cfg(test)]
    pub fn speed_ramp(&self) -> &SpeedRampState {
        &self.speed_ramp
    }

    pub fn engines(&self) -> &PlaybackEngines<P> {
        &self.engines
    }

    pub fn engines_mut(&mut self) -> &mut PlaybackEngines<P> {
        &mut self.engines
    }

    pub fn set_practice_engine(&mut self, engine: Option<PracticeRecEngine>) {
        self.engines.practice = engine;
    }

    pub fn set_loop_count_in_prefs(&mut self, loop_count_in: bool, loop_silent_count_in: bool) {
        self.state.loop_count_in = loop_count_in;
        self.state.loop_silent_count_in = loop_silent_count_in;
        self.engines
            .recording
            .set_silent_count_in(loop_silent_count_in);
    }

    #[cfg(test)]
    pub fn configure_speed_ramp(&mut self, config: Option<SpeedRampConfig>) -> RuntimeOutcome {
        let mut outcome = RuntimeOutcome::default();
        let Some(raw) = config else {
            self.speed_ramp = SpeedRampState::default();
            outcome.dirty.insert(DirtyUi::LOOP);
            return outcome;
        };
        let min_step = 0.05;
        let normalized = SpeedRampConfig {
            enabled: raw.enabled,
            start_speed: clamp_speed_for_mode(raw.start_speed, self.state.lick_mode),
            target_speed: clamp_speed_for_mode(raw.target_speed, self.state.lick_mode),
            step: if raw.step.is_finite() && raw.step > 0.0 {
                (raw.step * 20.0).round().max(1.0) / 20.0
            } else {
                min_step
            },
            passes_per_step: raw.passes_per_step.max(1),
            count_in_on_step: raw.count_in_on_step,
        };
        self.speed_ramp.config = Some(normalized);
        self.speed_ramp.completed_passes = 0;
        if normalized.enabled {
            self.speed_ramp.active = true;
            if !self.state.owner.is_practice_capturing() {
                self.state.loop_speed = normalized.start_speed;
                let eff = effective_speed_in_mode(
                    self.state.lick_mode,
                    self.state.loop_enabled,
                    self.state.loop_speed,
                );
                self.engines.player.set_speed(eff);
            }
        } else {
            self.speed_ramp.active = false;
        }
        outcome.dirty.insert(DirtyUi::LOOP);
        outcome
    }

    pub fn handle(&mut self, intent: PlaybackIntent) -> RuntimeOutcome {
        let mut outcome = RuntimeOutcome::default();
        match intent {
            PlaybackIntent::SyncPlayerInit {
                pos_s,
                duration_s,
                playing,
                mix_mode,
                volume,
                muted,
                transpose,
            } => {
                self.state.position_s = pos_s;
                self.state.duration_s = duration_s.max(0.0);
                self.state.playing = playing;
                self.state.mix_mode = mix_mode;
                self.state.volume = clamp_volume(volume);
                self.state.muted = muted;
                self.state.transpose = clamp_transpose(transpose);
                self.audio_settings
                    .set_master_volume((self.state.volume / 100.0) as f32);
                self.audio_settings.set_master_muted(self.state.muted);
                if playing && self.state.owner == AudioOwner::Idle {
                    self.state.owner = AudioOwner::Mpv;
                }
            }
            PlaybackIntent::UpdateSceneMarkers { times } => {
                self.state.scene_marker_times = times;
            }
            PlaybackIntent::SwitchSong { song } => {
                self.handle_switch_song(song, &mut outcome);
            }
            PlaybackIntent::EnterLickMode {
                lick_id,
                duration_s,
            } => {
                self.handle_enter_lick_mode(&lick_id, duration_s, &mut outcome);
            }
            PlaybackIntent::ExitLickMode {
                song,
                mix_mode,
                position_s,
            } => {
                self.handle_exit_lick_mode(song, &mix_mode, position_s, &mut outcome);
            }
            PlaybackIntent::SetLickEphemeralLoop {
                start_s,
                end_s,
                seek,
            } => {
                self.handle_set_lick_ephemeral_loop(start_s, end_s, seek, &mut outcome);
            }
            PlaybackIntent::ClearLickEphemeralLoop => {
                self.handle_clear_lick_ephemeral_loop(&mut outcome);
            }
            PlaybackIntent::SetAudioMix { mix_mode } => {
                return self.apply_audio_mix(&mix_mode);
            }
            PlaybackIntent::CycleAudioMix { delta } => {
                return self.handle_cycle_audio_mix(delta);
            }
            PlaybackIntent::SetVolume { volume } => {
                self.handle_set_volume(volume, &mut outcome);
            }
            PlaybackIntent::ToggleMute => {
                self.handle_toggle_mute(&mut outcome);
            }
            PlaybackIntent::SetTranspose { semitones } => {
                let clamped = clamp_transpose(semitones);
                self.state.transpose = clamped;
                self.engines.player.set_transpose(clamped);
                outcome.dirty |= DirtyUi::TRANSPORT | DirtyUi::TAB_TRANSPOSE;
            }
            PlaybackIntent::ToggleMetronome => {
                let enabled = !self.state.metronome_enabled;
                self.state.metronome_enabled = enabled;
                self.engines.recording.set_riff_click_enabled(enabled);
                self.engines.metronome.set_enabled(enabled);
                self.engines.metronome.sync_playback(
                    self.state.playing && self.state.owner == AudioOwner::Mpv,
                    self.state.owner.suppresses_play_metronome(),
                );
                outcome.dirty.insert(DirtyUi::TRANSPORT);
            }
            PlaybackIntent::TogglePlay {
                practice_popover_open,
            } => {
                self.handle_toggle_play(practice_popover_open, &mut outcome);
            }
            PlaybackIntent::SeekTo { target_s } => {
                self.handle_seek_to(target_s, &mut outcome);
            }
            PlaybackIntent::SeekBy { delta_s } => {
                let target_s = self.state.position_s + delta_s;
                self.handle_seek_to(target_s, &mut outcome);
            }
            PlaybackIntent::JumpSceneMarker { delta } => {
                self.handle_jump_scene_marker(delta, &mut outcome);
            }
            PlaybackIntent::SetLoopSpeed { speed, source } => {
                return self.handle_set_loop_speed(speed, source);
            }
            PlaybackIntent::SetLoopEnabled { enabled } => {
                self.handle_set_loop_enabled(enabled, &mut outcome);
            }
            PlaybackIntent::SelectLoop { loop_id } => {
                return self.handle_select_loop(&loop_id);
            }
            PlaybackIntent::AddLoop { loop_spec, seek } => {
                self.handle_add_loop(loop_spec, seek, &mut outcome);
            }
            PlaybackIntent::DeleteLoop { loop_id } => {
                self.handle_delete_loop(&loop_id, &mut outcome);
            }
            PlaybackIntent::SyncLoops {
                loops,
                seek_to_start,
            } => {
                self.handle_sync_loops(loops, seek_to_start, &mut outcome);
            }
            PlaybackIntent::NudgeSelectedLoop {
                is_start,
                new_start_s,
                new_end_s,
            } => {
                self.handle_nudge_selected_loop(is_start, new_start_s, new_end_s, &mut outcome);
            }
            PlaybackIntent::ToggleCountIn => {
                self.handle_toggle_count_in(&mut outcome);
            }
            PlaybackIntent::ToggleSilentCountIn => {
                self.handle_toggle_silent_count_in(&mut outcome);
            }
            PlaybackIntent::CountInFinished { pos_s, playing } => {
                self.handle_count_in_finished(pos_s, playing, &mut outcome);
            }
            PlaybackIntent::CancelLoopCountIn => {
                let cancelled = self.engines.metronome.cancel_count_in();
                if let AudioOwner::LoopCountIn { mode } = self.state.owner {
                    self.state.owner = AudioOwner::Idle;
                    self.state.last_loop_check_pos = None;
                    if mode == CountInMode::Silent {
                        self.state.playing = false;
                        outcome.dirty.insert(DirtyUi::TAB_ANIM);
                    }
                    outcome.cancel_count_in = true;
                    outcome.start_count_in_at = None;
                    outcome.dirty.insert(DirtyUi::TRANSPORT);
                } else if cancelled.is_some() {
                    outcome.cancel_count_in = true;
                    outcome.start_count_in_at = None;
                    outcome.dirty.insert(DirtyUi::TRANSPORT);
                }
            }
            PlaybackIntent::StartPracticeCapture(req) => {
                return self.handle_start_practice_capture(req);
            }
            PlaybackIntent::StopPracticeCapture => {
                self.handle_stop_practice_capture(&mut outcome);
            }
            PlaybackIntent::PracticeCaptureEnded => {
                if self.state.owner.is_practice_capturing() {
                    self.state.owner = AudioOwner::Idle;
                    self.state.locked_speed = None;
                    self.engines.metronome.sync_playback(false, false);
                    outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
                }
            }
            PlaybackIntent::StartPracticeReview { has_selected_pass } => {
                return self.handle_start_practice_review(has_selected_pass);
            }
            PlaybackIntent::TogglePracticeReviewPause => {
                self.handle_toggle_practice_review_pause(&mut outcome);
            }
            PlaybackIntent::PracticeReviewEnded => {
                if self.state.owner.is_practice_reviewing() {
                    self.state.owner = AudioOwner::Idle;
                    self.engines.metronome.sync_playback(false, false);
                    outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
                }
            }
            PlaybackIntent::ClearPracticePasses => {
                self.handle_stop_practice_review(false, &mut outcome);
                if let Some(ref eng) = self.engines.practice {
                    eng.clear_passes();
                }
                outcome.cleared_practice_passes = true;
                outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
            }
            PlaybackIntent::UpdatePracticePlayhead { pos_s } => {
                if pos_s.is_finite() {
                    self.state.position_s = pos_s;
                }
            }
            PlaybackIntent::OpenRecordingDrawer => {
                self.handle_open_recording_drawer(&mut outcome);
            }
            PlaybackIntent::CloseRecordingDrawer => {
                self.handle_close_recording_drawer(&mut outcome);
            }
            PlaybackIntent::StartRecordingPreview { target, has_layout } => {
                return self.handle_start_recording_preview(target, has_layout);
            }
            PlaybackIntent::StopRecordingPreview => {
                self.handle_stop_recording_preview(&mut outcome);
            }
            PlaybackIntent::RecordingPreviewEnded => {
                if self.state.owner == AudioOwner::RecordingPreview {
                    self.state.owner = AudioOwner::Idle;
                    self.engines.metronome.sync_playback(false, false);
                    outcome.dirty |= DirtyUi::RECORDING | DirtyUi::TRANSPORT;
                }
            }
            PlaybackIntent::StartRecordingCapture {
                input_port,
                has_layout,
                has_loop,
            } => {
                return self.handle_start_recording_capture(input_port, has_layout, has_loop);
            }
            PlaybackIntent::StopRecordingCapture => {
                self.handle_stop_recording_capture(&mut outcome);
            }
            PlaybackIntent::RecordingCaptureEnded => {
                if self.state.owner == AudioOwner::RecordingCapture {
                    self.state.owner = AudioOwner::Idle;
                    self.engines.metronome.sync_playback(false, false);
                    outcome.dirty |= DirtyUi::RECORDING | DirtyUi::TRANSPORT;
                }
            }
            PlaybackIntent::StartLickPreview(req) => {
                return self.handle_start_lick_preview(req);
            }
            PlaybackIntent::StopLickPreview => {
                self.handle_stop_lick_preview(&mut outcome);
            }
            PlaybackIntent::LickPreviewEnded => {
                if self.state.owner.is_lick_previewing() {
                    self.state.owner = AudioOwner::Idle;
                    self.engines.metronome.sync_playback(false, false);
                    outcome.dirty |= DirtyUi::LICKS | DirtyUi::TRANSPORT;
                }
            }
            PlaybackIntent::StartRecallAudition(req) => {
                return self.handle_start_recall_audition(req);
            }
            PlaybackIntent::StopRecallAudition => {
                self.handle_stop_recall_audition(&mut outcome);
            }
            PlaybackIntent::RecallAuditionEnded => {
                if self.state.owner.is_recall_auditioning() {
                    self.state.owner = AudioOwner::Idle;
                    self.engines.metronome.sync_playback(false, false);
                    outcome.dirty |= DirtyUi::RECALL | DirtyUi::TRANSPORT;
                }
            }
            PlaybackIntent::PollTick {
                pos_s,
                extrapolated_pos_s,
                duration_s,
                mpv_playing,
            } => {
                self.handle_poll_tick(
                    pos_s,
                    extrapolated_pos_s,
                    duration_s,
                    mpv_playing,
                    &mut outcome,
                );
            }
            PlaybackIntent::Shutdown => {
                self.handle_shutdown(&mut outcome);
            }
        }
        outcome
    }

    fn rollback_to_idle(&mut self, dirty: DirtyUi, error: String) -> RuntimeOutcome {
        self.state.owner = AudioOwner::Idle;
        self.state.playing = false;
        self.state.locked_speed = None;
        self.state.last_loop_check_pos = None;
        self.engines.metronome.sync_playback(false, false);
        RuntimeOutcome::rolled_back(dirty, error)
    }

    fn cancel_count_in(&mut self, outcome: &mut RuntimeOutcome) -> Option<CountInMode> {
        let AudioOwner::LoopCountIn { mode } = self.state.owner else {
            return None;
        };
        self.state.owner = AudioOwner::Idle;
        self.state.last_loop_check_pos = None;
        let _ = self.engines.metronome.cancel_count_in();
        outcome.start_count_in_at = None;
        outcome.cancel_count_in = true;
        if mode == CountInMode::Silent {
            self.state.playing = false;
            outcome.dirty.insert(DirtyUi::TAB_ANIM);
        }
        Some(mode)
    }

    /// Central single-engine preemption across all six audio engines.
    fn stop_active_owner(&mut self, outcome: &mut RuntimeOutcome, suppress_metro: bool) {
        match self.state.owner {
            AudioOwner::Idle => {}
            AudioOwner::Mpv => {
                self.state.owner = AudioOwner::Idle;
                self.state.playing = false;
                self.engines.player.pause();
                outcome.dirty.insert(DirtyUi::TAB_ANIM);
            }
            AudioOwner::LoopCountIn { .. } => {
                self.cancel_count_in(outcome);
                self.state.playing = false;
                self.engines.player.pause();
                outcome.dirty.insert(DirtyUi::TAB_ANIM);
            }
            AudioOwner::PracticeCapture => {
                self.state.owner = AudioOwner::Idle;
                self.state.locked_speed = None;
                if let Some(ref eng) = self.engines.practice {
                    let _ = eng.stop_capture();
                }
                outcome.dirty.insert(DirtyUi::PRACTICE);
            }
            AudioOwner::PracticeReview { .. } => {
                self.state.owner = AudioOwner::Idle;
                if let Some(ref eng) = self.engines.practice {
                    let _ = eng.stop_review();
                }
                outcome.dirty.insert(DirtyUi::PRACTICE);
            }
            AudioOwner::RecordingPreview => {
                self.state.owner = AudioOwner::Idle;
                self.engines.recording.stop_preview();
                outcome.dirty.insert(DirtyUi::RECORDING);
            }
            AudioOwner::RecordingCapture => {
                self.state.owner = AudioOwner::Idle;
                self.engines.recording.stop_capture();
                outcome.dirty.insert(DirtyUi::RECORDING);
            }
            AudioOwner::LickPreview => {
                self.state.owner = AudioOwner::Idle;
                self.engines.lick_preview.stop();
                outcome.dirty.insert(DirtyUi::LICKS);
            }
            AudioOwner::RecallAudition => {
                self.state.owner = AudioOwner::Idle;
                self.engines.recall_audition.stop();
                outcome.dirty.insert(DirtyUi::RECALL);
            }
        }
        self.state.last_loop_check_pos = None;
        self.state.playing = false;
        self.engines.metronome.sync_playback(false, suppress_metro);
    }

    fn preempt_for_exclusive_engine(&mut self, outcome: &mut RuntimeOutcome) {
        self.stop_active_owner(outcome, true);
        self.engines.player.pause();
        outcome.dirty.insert(DirtyUi::TAB_ANIM);
    }

    fn handle_start_lick_preview(&mut self, req: LickPreviewRequest) -> RuntimeOutcome {
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        let emit = req.emit;
        if let Err(err) = self
            .engines
            .lick_preview
            .start(req.lick_id, req.path, move |ev| {
                emit(ev);
            })
        {
            return self.rollback_to_idle(outcome.dirty | DirtyUi::LICKS | DirtyUi::TRANSPORT, err);
        }
        self.state.owner = AudioOwner::LickPreview;
        outcome.dirty |= DirtyUi::LICKS | DirtyUi::TRANSPORT;
        outcome
    }

    fn handle_stop_lick_preview(&mut self, outcome: &mut RuntimeOutcome) {
        if !self.state.owner.is_lick_previewing() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        self.engines.lick_preview.stop();
        self.engines.metronome.sync_playback(false, false);
        outcome.dirty |= DirtyUi::LICKS | DirtyUi::TRANSPORT;
    }

    fn handle_start_recall_audition(&mut self, req: RecallAuditionRequest) -> RuntimeOutcome {
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        let emit = req.emit;
        let seq = match self.engines.recall_audition.start(
            req.samples,
            req.cursor_frame,
            req.loop_flag,
            req.bounds,
            move |ev| {
                emit(ev);
            },
        ) {
            Ok(seq) => seq,
            Err(err) => {
                return self
                    .rollback_to_idle(outcome.dirty | DirtyUi::RECALL | DirtyUi::TRANSPORT, err);
            }
        };
        outcome.recall_seq = Some(seq);
        self.state.owner = AudioOwner::RecallAudition;
        outcome.dirty |= DirtyUi::RECALL | DirtyUi::TRANSPORT;
        outcome
    }

    fn handle_stop_recall_audition(&mut self, outcome: &mut RuntimeOutcome) {
        if !self.state.owner.is_recall_auditioning() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        self.engines.recall_audition.stop();
        self.engines.metronome.sync_playback(false, false);
        outcome.dirty |= DirtyUi::RECALL | DirtyUi::TRANSPORT;
    }

    fn apply_audio_mix(&mut self, mix_mode: &str) -> RuntimeOutcome {
        if self.state.song_slug.is_none() {
            return RuntimeOutcome::reject(RejectReason::NoSongLoaded);
        }
        if !self.state.available_mixes.is_empty()
            && !self.state.available_mixes.iter().any(|m| m == mix_mode)
        {
            return RuntimeOutcome::reject(RejectReason::MixUnavailable);
        }
        let mut outcome = RuntimeOutcome::default();
        self.state.mix_mode = mix_mode.to_string();
        self.engines.player.set_mix(mix_mode);
        outcome.dirty.insert(DirtyUi::WAVEFORM);
        if self.state.owner.is_practice_reviewing() {
            if let Some(ref eng) = self.engines.practice
                && let Err(err) = eng.hot_swap_mix(mix_mode)
            {
                eprintln!("practice mix hot-swap failed: {err}");
            }
            outcome.dirty.insert(DirtyUi::PRACTICE);
        }
        if self.state.rec_drawer_open {
            outcome.rec_mix_decode = Some(mix_mode.to_string());
            outcome.dirty.insert(DirtyUi::RECORDING);
        }
        outcome.dirty.insert(DirtyUi::TRANSPORT);
        outcome
    }

    fn handle_cycle_audio_mix(&mut self, delta: i32) -> RuntimeOutcome {
        if self.state.song_slug.is_none() {
            return RuntimeOutcome::reject(RejectReason::NoSongLoaded);
        }
        let avail = ordered_available_mixes(&self.state.available_mixes);
        if avail.len() <= 1 {
            return RuntimeOutcome::default();
        }
        let idx = avail
            .iter()
            .position(|m| *m == self.state.mix_mode.as_str())
            .unwrap_or(0) as i32;
        let next = avail[(idx + delta).rem_euclid(avail.len() as i32) as usize].to_string();
        self.apply_audio_mix(&next)
    }

    fn handle_set_volume(&mut self, volume: f64, outcome: &mut RuntimeOutcome) {
        let clamped = clamp_volume(volume);
        self.state.volume = clamped;
        self.engines.player.set_volume(clamped);
        self.audio_settings
            .set_master_volume((clamped / 100.0) as f32);
        outcome.dirty.insert(DirtyUi::TRANSPORT);
    }

    fn handle_toggle_mute(&mut self, outcome: &mut RuntimeOutcome) {
        let muted = !self.state.muted;
        self.state.muted = muted;
        self.engines.player.set_mute(muted);
        self.audio_settings.set_master_muted(muted);
        outcome.dirty.insert(DirtyUi::TRANSPORT);
    }

    fn handle_toggle_play(&mut self, practice_popover_open: bool, outcome: &mut RuntimeOutcome) {
        match self.state.owner {
            AudioOwner::RecordingCapture => {
                self.handle_stop_recording_capture(outcome);
            }
            AudioOwner::PracticeCapture => {
                self.handle_stop_practice_capture(outcome);
            }
            AudioOwner::PracticeReview { .. } => {
                if practice_popover_open {
                    self.handle_toggle_practice_review_pause(outcome);
                } else {
                    self.handle_stop_practice_review(true, outcome);
                }
            }
            _ if self.state.rec_drawer_open => {
                if self.state.owner == AudioOwner::RecordingPreview {
                    self.handle_stop_recording_preview(outcome);
                } else {
                    let preview_out =
                        self.handle_start_recording_preview(RecordingPreviewTarget::Backing, true);
                    outcome.dirty |= preview_out.dirty;
                    outcome.rejected_reason = preview_out.rejected_reason;
                    outcome.error = preview_out.error;
                    if let Some(pos) = preview_out.snap_pos {
                        outcome.snap_pos = Some(pos);
                    }
                    if preview_out.cancel_count_in {
                        outcome.cancel_count_in = true;
                        outcome.start_count_in_at = None;
                    }
                }
            }
            _ => {
                self.handle_toggle_full_song_play(outcome);
            }
        }
    }

    fn handle_toggle_full_song_play(&mut self, outcome: &mut RuntimeOutcome) {
        if self.state.owner == AudioOwner::RecordingCapture {
            self.handle_stop_recording_capture(outcome);
            return;
        }
        if matches!(
            self.state.owner,
            AudioOwner::RecordingPreview | AudioOwner::LickPreview | AudioOwner::RecallAudition
        ) {
            self.stop_active_owner(outcome, false);
        }
        if self.state.owner.is_count_in_active() {
            self.cancel_count_in(outcome);
            self.state.playing = false;
            self.engines.player.pause();
            self.engines.metronome.sync_playback(false, false);
            outcome.dirty.insert(DirtyUi::TRANSPORT);
            return;
        }
        if !self.state.playing
            && !self.state.lick_mode
            && self.state.loop_enabled
            && self.state.loop_count_in
            && let Some((la, _)) = self.state.loop_range
        {
            self.request_loop_count_in(la, outcome);
            return;
        }
        self.state.last_loop_check_pos = None;
        if self.state.playing {
            self.state.playing = false;
            self.state.owner = AudioOwner::Idle;
            self.engines.player.pause();
            self.engines.metronome.sync_playback(false, false);
            outcome.dirty |= DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM;
        } else {
            let snap = match self.engines.player.play() {
                Ok(snap) => snap,
                Err(err) => {
                    let rolled = self.rollback_to_idle(
                        outcome.dirty | DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM,
                        err,
                    );
                    *outcome = rolled;
                    return;
                }
            };
            outcome.absorb_snap(snap);
            self.state.playing = true;
            self.state.owner = AudioOwner::Mpv;
            self.engines.metronome.sync_playback(true, false);
            outcome.dirty |= DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM;
            if !self.state.lick_mode {
                outcome.dirty |= DirtyUi::AUTO_SCENE | DirtyUi::AUTO_SCENE_FORCE;
            }
        }
    }

    fn handle_seek_to(&mut self, target_s: f64, outcome: &mut RuntimeOutcome) {
        if self.state.owner == AudioOwner::RecordingPreview {
            self.state.owner = AudioOwner::Idle;
            self.engines.recording.stop_preview();
            outcome.dirty.insert(DirtyUi::RECORDING);
        }
        self.cancel_count_in(outcome);
        self.state.last_loop_check_pos = None;
        let max_s = if self.state.duration_s > 0.0 {
            (self.state.duration_s - 0.1).max(0.0)
        } else {
            36000.0
        };
        let clamped = if target_s.is_finite() {
            target_s.clamp(0.0, max_s)
        } else {
            self.state.position_s
        };
        self.state.position_s = clamped;
        let snap = self.engines.player.seek(clamped);
        outcome.absorb_snap(snap);
        outcome.dirty.insert(DirtyUi::TRANSPORT);
        if !self.state.lick_mode {
            outcome.dirty |= DirtyUi::AUTO_SCENE | DirtyUi::AUTO_SCENE_FORCE;
        }
    }

    fn handle_jump_scene_marker(&mut self, delta: i32, outcome: &mut RuntimeOutcome) {
        let pos = self.state.position_s;
        let grace = if self.state.playing { 2.0 } else { 0.5 };
        let target_opt = if self.state.scene_marker_times.is_empty() {
            self.state
                .loop_range
                .map(|(la, lb)| if delta > 0 { lb } else { la })
        } else if delta > 0 {
            self.state
                .scene_marker_times
                .iter()
                .copied()
                .find(|&t| t > pos + 0.25)
        } else {
            let mut prev = None;
            for &t in &self.state.scene_marker_times {
                if t < pos - grace {
                    prev = Some(t);
                } else {
                    break;
                }
            }
            Some(prev.unwrap_or(self.state.scene_marker_times[0]))
        };
        if let Some(t) = target_opt {
            self.handle_seek_to(t, outcome);
        }
    }

    fn handle_set_loop_speed(&mut self, speed: f64, source: SpeedChangeSource) -> RuntimeOutcome {
        let snapped = match source {
            SpeedChangeSource::Reset => DEFAULT_SPEED,
            SpeedChangeSource::Slider | SpeedChangeSource::StepButton => {
                snap_speed_for_mode(speed, self.state.lick_mode)
            }
        };
        if self.state.owner.is_practice_capturing() {
            return RuntimeOutcome::reject(RejectReason::SpeedLockedDuringCapture);
        }
        self.speed_ramp.active = false;
        self.speed_ramp.completed_passes = 0;
        self.state.loop_speed = snapped;
        let eff = effective_speed_in_mode(
            self.state.lick_mode,
            self.state.loop_enabled,
            self.state.loop_speed,
        );
        self.engines.player.set_speed(eff);
        RuntimeOutcome {
            dirty: DirtyUi::LOOP,
            ..RuntimeOutcome::default()
        }
    }

    fn sync_active_loop(&mut self, seek_to_start: bool, outcome: &mut RuntimeOutcome) {
        if self.state.lick_mode {
            if self.state.loop_enabled
                && let Some((la, lb)) = self.state.loop_range
            {
                if seek_to_start {
                    self.state.last_loop_check_pos = None;
                    self.state.position_s = la;
                }
                let snap = self.engines.player.set_ab_loop(la, lb, seek_to_start);
                outcome.absorb_snap(snap);
            } else {
                self.state.loop_range = None;
                self.state.last_loop_check_pos = None;
                self.engines.player.clear_ab_loop(true);
            }
            self.engines.player.set_speed(effective_speed_in_mode(
                true,
                self.state.loop_enabled,
                self.state.loop_speed,
            ));
            outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT;
            return;
        }
        if !self.state.loop_enabled {
            self.state.loop_range = None;
            self.state.last_loop_check_pos = None;
            self.engines.player.clear_ab_loop(false);
        } else if let Some(selected) = self
            .state
            .selected_loop_id
            .as_deref()
            .and_then(|id| self.state.loops.iter().find(|l| l.id == id))
            .cloned()
        {
            self.state.loop_range = Some((selected.start_s, selected.end_s));
            if seek_to_start {
                self.state.last_loop_check_pos = None;
                self.state.position_s = selected.start_s;
            }
            if self.state.loop_count_in {
                self.engines.player.clear_ab_loop(false);
                if seek_to_start {
                    let snap = self.engines.player.seek(selected.start_s);
                    outcome.absorb_snap(snap);
                }
            } else {
                let snap = self.engines.player.set_ab_loop(
                    selected.start_s,
                    selected.end_s,
                    seek_to_start,
                );
                outcome.absorb_snap(snap);
            }
        } else {
            self.state.loop_range = None;
            self.state.last_loop_check_pos = None;
            self.engines.player.clear_ab_loop(true);
        }
        self.engines.player.set_speed(effective_speed_in_mode(
            false,
            self.state.loop_enabled,
            self.state.loop_speed,
        ));
        outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT;
    }

    /// Execute after Tabs have loaded and the saved Loop's coordinates are resolved.
    pub fn execute_loop_count_in(
        &mut self,
        source: &BeatSource,
        target_s: f64,
        loop_range: Option<(f64, f64)>,
    ) -> CountInMode {
        let speed = effective_speed(self.state.loop_enabled, self.state.loop_speed);
        let plan = source
            .plan(
                target_s,
                target_s,
                self.state.loop_silent_count_in,
                speed,
                None,
            )
            .with_onsets(&self.engines.metronome.current_beats());
        let mode = plan.mode;
        if let Some(range) = loop_range {
            self.state.loop_range = Some(range);
        }
        self.state.last_loop_check_pos = Some(plan.target_s);
        self.state.position_s = plan.pre_roll_start_s;
        self.state.owner = AudioOwner::LoopCountIn { mode };
        self.state.playing = true;
        self.engines.metronome.start_loop_count_in(plan);
        mode
    }

    fn request_loop_count_in(&mut self, loop_start_s: f64, outcome: &mut RuntimeOutcome) {
        let mode = if self.state.loop_silent_count_in {
            CountInMode::Silent
        } else {
            CountInMode::PreRoll
        };
        self.engines.player.clear_ab_loop(false);
        outcome.cancel_count_in = false;
        outcome.start_count_in_at = Some(loop_start_s);
        self.state.last_loop_check_pos = Some(loop_start_s);
        self.state.owner = AudioOwner::LoopCountIn { mode };
        self.state.playing = true;
        if mode == CountInMode::Silent {
            self.state.position_s = loop_start_s;
        }
        outcome.dirty |= DirtyUi::TRANSPORT
            | DirtyUi::TAB_ANIM
            | DirtyUi::AUTO_SCENE
            | DirtyUi::AUTO_SCENE_FORCE;
    }

    fn handle_set_loop_enabled(&mut self, enabled: bool, outcome: &mut RuntimeOutcome) {
        if self.state.lick_mode {
            if enabled {
                if self.state.loop_range.is_some() {
                    self.state.loop_enabled = true;
                    self.sync_active_loop(false, outcome);
                }
            } else {
                self.handle_clear_lick_ephemeral_loop(outcome);
            }
            return;
        }
        if !enabled {
            self.cancel_count_in(outcome);
        }
        self.state.last_loop_check_pos = None;
        self.state.loop_enabled = enabled;
        self.sync_active_loop(false, outcome);
        self.state.last_loop_check_pos = armed_loop_check_pos(
            self.state.loop_enabled,
            self.state.loop_count_in,
            self.state.loop_range,
        );
    }

    fn handle_select_loop(&mut self, loop_id: &str) -> RuntimeOutcome {
        let mut outcome = RuntimeOutcome::default();
        self.state.last_loop_check_pos = None;
        if self.state.loop_enabled && self.state.selected_loop_id.as_deref() == Some(loop_id) {
            self.cancel_count_in(&mut outcome);
            self.state.selected_loop_id = None;
            self.state.loop_enabled = false;
            self.sync_active_loop(false, &mut outcome);
            return outcome;
        }
        let Some(found) = self.state.loops.iter().find(|l| l.id == loop_id).cloned() else {
            return RuntimeOutcome::reject(RejectReason::LoopNotFound);
        };
        self.cancel_count_in(&mut outcome);
        self.state.selected_loop_id = Some(found.id);
        self.state.loop_enabled = true;
        if self.state.playing && self.state.loop_count_in {
            self.sync_active_loop(false, &mut outcome);
            self.request_loop_count_in(found.start_s, &mut outcome);
        } else {
            self.sync_active_loop(true, &mut outcome);
        }
        outcome
    }

    fn handle_add_loop(&mut self, loop_spec: LoopSpec, seek: bool, outcome: &mut RuntimeOutcome) {
        let start_s = loop_spec.start_s;
        let id = loop_spec.id.clone();
        self.state.loops.push(loop_spec);
        self.state.selected_loop_id = Some(id);
        self.state.loop_enabled = true;
        self.state.last_loop_check_pos = None;
        if seek {
            self.cancel_count_in(outcome);
        }
        if seek && self.state.playing && self.state.loop_count_in {
            self.sync_active_loop(false, outcome);
            self.request_loop_count_in(start_s, outcome);
        } else {
            self.sync_active_loop(seek, outcome);
        }
    }

    fn handle_delete_loop(&mut self, loop_id: &str, outcome: &mut RuntimeOutcome) {
        self.state.loops.retain(|l| l.id != loop_id);
        if self.state.selected_loop_id.as_deref() == Some(loop_id) {
            self.cancel_count_in(outcome);
            self.state.last_loop_check_pos = None;
            self.state.selected_loop_id = None;
            self.state.loop_enabled = false;
            self.sync_active_loop(false, outcome);
        } else {
            outcome.dirty.insert(DirtyUi::LOOP);
        }
    }

    fn handle_sync_loops(
        &mut self,
        loops: Vec<LoopSpec>,
        seek_to_start: bool,
        outcome: &mut RuntimeOutcome,
    ) {
        self.state.loops = loops;
        let selected_missing = self
            .state
            .selected_loop_id
            .as_deref()
            .is_some_and(|id| !self.state.loops.iter().any(|l| l.id == id));
        if selected_missing {
            self.cancel_count_in(outcome);
            self.state.last_loop_check_pos = None;
            self.state.selected_loop_id = None;
            self.state.loop_enabled = false;
            self.sync_active_loop(false, outcome);
            return;
        }
        if self.state.loop_enabled && self.state.selected_loop_id.is_some() {
            self.sync_active_loop(seek_to_start, outcome);
        } else {
            outcome.dirty.insert(DirtyUi::LOOP);
        }
    }

    fn handle_nudge_selected_loop(
        &mut self,
        is_start: bool,
        new_start_s: f64,
        new_end_s: f64,
        outcome: &mut RuntimeOutcome,
    ) {
        let Some(id) = self.state.selected_loop_id.clone() else {
            return;
        };
        let Some(item) = self.state.loops.iter_mut().find(|l| l.id == id) else {
            return;
        };
        item.start_s = new_start_s;
        item.end_s = new_end_s;
        self.state.last_loop_check_pos = None;
        let seek_now = is_start && self.state.loop_enabled;
        if seek_now {
            self.cancel_count_in(outcome);
        }
        self.sync_active_loop(seek_now, outcome);
    }

    fn handle_toggle_count_in(&mut self, outcome: &mut RuntimeOutcome) {
        self.state.last_loop_check_pos = None;
        self.state.loop_count_in = !self.state.loop_count_in;
        if !self.state.loop_count_in {
            self.state.loop_silent_count_in = false;
            self.engines.recording.set_silent_count_in(false);
            if let Some(CountInMode::Silent) = self.cancel_count_in(outcome) {
                let snap = match self.engines.player.play() {
                    Ok(snap) => snap,
                    Err(err) => {
                        let rolled = self.rollback_to_idle(
                            outcome.dirty | DirtyUi::LOOP | DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM,
                            err,
                        );
                        *outcome = rolled;
                        return;
                    }
                };
                outcome.absorb_snap(snap);
                self.state.owner = AudioOwner::Mpv;
                self.state.playing = true;
                outcome.dirty.insert(DirtyUi::TAB_ANIM);
            }
        }
        self.sync_active_loop(false, outcome);
        self.state.last_loop_check_pos = armed_loop_check_pos(
            self.state.loop_enabled,
            self.state.loop_count_in,
            self.state.loop_range,
        );
    }

    fn handle_toggle_silent_count_in(&mut self, outcome: &mut RuntimeOutcome) {
        let next = !self.state.loop_silent_count_in;
        self.state.loop_silent_count_in = next;
        self.engines.recording.set_silent_count_in(next);
        if next && !self.state.loop_count_in {
            self.state.loop_count_in = true;
            self.state.last_loop_check_pos = None;
            self.sync_active_loop(false, outcome);
            self.state.last_loop_check_pos = armed_loop_check_pos(
                self.state.loop_enabled,
                self.state.loop_count_in,
                self.state.loop_range,
            );
        }
        outcome.dirty.insert(DirtyUi::LOOP);
    }

    fn handle_count_in_finished(
        &mut self,
        pos_s: f64,
        playing: bool,
        outcome: &mut RuntimeOutcome,
    ) {
        if !self.state.owner.is_count_in_active() {
            return;
        }
        self.state.position_s = pos_s;
        self.state.playing = playing;
        self.state.owner = if playing {
            AudioOwner::Mpv
        } else {
            AudioOwner::Idle
        };
        outcome.dirty |= DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM;
    }

    fn handle_start_practice_capture(&mut self, req: PracticeCaptureStart) -> RuntimeOutcome {
        if self.state.song_slug.is_none() {
            return RuntimeOutcome::reject(RejectReason::NoSongLoaded);
        }
        let cfg = match req {
            PracticeCaptureStart::BiasUnavailable => {
                return RuntimeOutcome::reject(RejectReason::BiasUnavailable);
            }
            PracticeCaptureStart::Start(cfg) => *cfg,
        };
        if self.state.owner.is_recording_active() {
            return RuntimeOutcome::reject(RejectReason::RecordingBusy);
        }
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        let speed = effective_speed(self.state.loop_enabled, self.state.loop_speed);
        let Some(ref eng) = self.engines.practice else {
            return self.rollback_to_idle(
                outcome.dirty | DirtyUi::PRACTICE | DirtyUi::TRANSPORT,
                "practice engine unavailable".to_string(),
            );
        };
        let evs = match eng.start_capture(cfg) {
            Ok(evs) => evs,
            Err(err) => {
                return self
                    .rollback_to_idle(outcome.dirty | DirtyUi::PRACTICE | DirtyUi::TRANSPORT, err);
            }
        };
        outcome.bias_banner = evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::BiasStatusBanner { message: Some(_) }));
        self.state.locked_speed = Some(speed);
        self.state.owner = AudioOwner::PracticeCapture;
        outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
        outcome
    }

    fn handle_stop_practice_capture(&mut self, outcome: &mut RuntimeOutcome) {
        if !self.state.owner.is_practice_capturing() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        self.state.locked_speed = None;
        if let Some(ref eng) = self.engines.practice {
            let _ = eng.stop_capture();
        }
        self.engines.metronome.sync_playback(false, false);
        outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
    }

    fn handle_start_practice_review(&mut self, has_selected_pass: bool) -> RuntimeOutcome {
        if self.state.owner.is_practice_capturing() {
            return RuntimeOutcome::reject(RejectReason::SpeedLockedDuringCapture);
        }
        if self.state.owner.is_recording_active() {
            return RuntimeOutcome::reject(RejectReason::RecordingBusy);
        }
        if !has_selected_pass {
            return RuntimeOutcome::reject(RejectReason::NoSelectedPracticePass);
        }
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        let Some(ref eng) = self.engines.practice else {
            return self.rollback_to_idle(
                outcome.dirty | DirtyUi::PRACTICE | DirtyUi::TRANSPORT,
                "practice engine unavailable".to_string(),
            );
        };
        if let Err(err) = eng.start_review(&self.state.mix_mode) {
            return self
                .rollback_to_idle(outcome.dirty | DirtyUi::PRACTICE | DirtyUi::TRANSPORT, err);
        }
        self.state.owner = AudioOwner::PracticeReview { paused: false };
        outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
        outcome
    }

    fn handle_toggle_practice_review_pause(&mut self, outcome: &mut RuntimeOutcome) {
        let AudioOwner::PracticeReview { paused } = self.state.owner else {
            return;
        };
        let next_paused = !paused;
        self.state.owner = AudioOwner::PracticeReview {
            paused: next_paused,
        };
        if let Some(ref eng) = self.engines.practice {
            let _ = eng.set_review_paused(next_paused);
        }
        outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
    }

    fn handle_stop_practice_review(&mut self, resume_mpv: bool, outcome: &mut RuntimeOutcome) {
        if !self.state.owner.is_practice_reviewing() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        if let Some(ref eng) = self.engines.practice {
            let _ = eng.stop_review();
        }
        outcome.dirty.insert(DirtyUi::PRACTICE);
        if resume_mpv {
            self.handle_toggle_full_song_play(outcome);
        } else {
            self.engines.metronome.sync_playback(false, false);
        }
    }

    fn handle_open_recording_drawer(&mut self, outcome: &mut RuntimeOutcome) {
        self.stop_active_owner(outcome, false);
        self.state.rec_drawer_open = true;
        outcome.dirty |= DirtyUi::RECORDING | DirtyUi::TRANSPORT;
    }

    fn handle_close_recording_drawer(&mut self, outcome: &mut RuntimeOutcome) {
        if self.state.owner == AudioOwner::RecordingCapture {
            self.state.owner = AudioOwner::Idle;
            self.engines.recording.stop_capture();
        } else if self.state.owner == AudioOwner::RecordingPreview {
            self.state.owner = AudioOwner::Idle;
            self.engines.recording.stop_preview();
        }
        self.state.rec_drawer_open = false;
        self.engines.metronome.sync_playback(
            self.state.playing && self.state.owner == AudioOwner::Mpv,
            self.state.owner.suppresses_play_metronome(),
        );
        outcome.dirty |= DirtyUi::RECORDING | DirtyUi::REC_DRAWER_CLOSE;
    }

    fn handle_start_recording_preview(
        &mut self,
        target: RecordingPreviewTarget,
        has_layout: bool,
    ) -> RuntimeOutcome {
        if self.state.owner == AudioOwner::RecordingCapture {
            return RuntimeOutcome::reject(RejectReason::RecordingBusy);
        }
        if !has_layout {
            return RuntimeOutcome::reject(RejectReason::NoRecordingLayout);
        }
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        let res = match target {
            RecordingPreviewTarget::Backing => self.engines.recording.start_backing_preview(),
            RecordingPreviewTarget::Take(take_id) => {
                self.engines.recording.start_take_preview(take_id)
            }
        };
        if let Err(err) = res {
            return self
                .rollback_to_idle(outcome.dirty | DirtyUi::RECORDING | DirtyUi::TRANSPORT, err);
        }
        self.state.owner = AudioOwner::RecordingPreview;
        outcome.dirty |= DirtyUi::RECORDING | DirtyUi::TRANSPORT;
        outcome
    }

    fn handle_stop_recording_preview(&mut self, outcome: &mut RuntimeOutcome) {
        if self.state.owner != AudioOwner::RecordingPreview {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        self.engines.recording.stop_preview();
        self.engines.metronome.sync_playback(false, false);
        outcome.dirty.insert(DirtyUi::RECORDING);
    }

    fn handle_start_recording_capture(
        &mut self,
        input_port: String,
        has_layout: bool,
        has_loop: bool,
    ) -> RuntimeOutcome {
        if !has_layout {
            return RuntimeOutcome::reject(RejectReason::NoRecordingLayout);
        }
        if !has_loop {
            return RuntimeOutcome::reject(RejectReason::NoRecordingLoop);
        }
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        if let Err(err) = self.engines.recording.start_capture(input_port) {
            return self
                .rollback_to_idle(outcome.dirty | DirtyUi::RECORDING | DirtyUi::TRANSPORT, err);
        }
        self.state.owner = AudioOwner::RecordingCapture;
        outcome.dirty |= DirtyUi::RECORDING | DirtyUi::TRANSPORT;
        outcome
    }

    fn handle_stop_recording_capture(&mut self, outcome: &mut RuntimeOutcome) {
        if self.state.owner != AudioOwner::RecordingCapture {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        self.engines.recording.stop_capture();
        self.engines.metronome.sync_playback(false, false);
        outcome.dirty.insert(DirtyUi::RECORDING);
    }

    fn teardown_active_engines(&mut self, outcome: &mut RuntimeOutcome) {
        self.stop_active_owner(outcome, false);
        outcome.dirty.insert(DirtyUi::TAB_ANIM);
    }

    fn handle_switch_song(&mut self, song: SongSnapshot, outcome: &mut RuntimeOutcome) {
        let slug_changed = self.state.song_slug.as_deref() != Some(song.slug.as_str());
        let was_rec_open = self.state.rec_drawer_open;
        self.teardown_active_engines(outcome);
        self.engines.metronome.sync_playback(false, false);
        if slug_changed {
            if let Some(ref eng) = self.engines.practice {
                eng.clear_passes();
            }
            outcome.cleared_practice_passes = true;
            outcome.dirty.insert(DirtyUi::PRACTICE);
        }
        if was_rec_open {
            outcome.dirty.insert(DirtyUi::REC_DRAWER_CLOSE);
        }
        self.engines.player.pause();
        self.engines.player.set_speed(DEFAULT_SPEED);
        self.engines.player.set_transpose(DEFAULT_TRANSPOSE);

        self.speed_ramp = SpeedRampState::default();
        self.state.owner = AudioOwner::Idle;
        self.state.lick_mode = false;
        self.state.rec_drawer_open = false;
        self.state.song_slug = Some(song.slug);
        self.state.duration_s = song.duration_s;
        self.state.available_mixes = song.available_mixes;
        self.state.scene_marker_times = song.scene_marker_times;
        self.state.loops = song.loops;
        self.state.position_s = 0.0;
        self.state.playing = false;
        self.state.transpose = DEFAULT_TRANSPOSE;
        self.state.selected_loop_id = None;
        self.state.loop_range = None;
        self.state.loop_enabled = false;
        self.state.loop_speed = DEFAULT_SPEED;
        self.state.locked_speed = None;
        self.state.last_loop_check_pos = None;
        if !self.state.available_mixes.is_empty()
            && !self
                .state
                .available_mixes
                .iter()
                .any(|m| m == &self.state.mix_mode)
        {
            self.state.mix_mode = self.state.available_mixes[0].clone();
        }
        outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT | DirtyUi::TAB_TRANSPOSE;
    }

    /// Clear `lick_mode` directly when exiting **Lick** mode without a return
    /// **Song** snapshot (e.g. `AppState::clear_lick_mode`).
    pub fn clear_lick_mode(&mut self) {
        self.state.lick_mode = false;
    }

    fn handle_enter_lick_mode(
        &mut self,
        lick_id: &str,
        duration_s: f64,
        outcome: &mut RuntimeOutcome,
    ) {
        let lick_slug = format!("lick:{lick_id}");
        let slug_changed = self.state.song_slug.as_deref() != Some(lick_slug.as_str());
        self.teardown_active_engines(outcome);
        if slug_changed {
            if let Some(ref eng) = self.engines.practice {
                eng.clear_passes();
            }
            outcome.cleared_practice_passes = true;
            outcome.dirty.insert(DirtyUi::PRACTICE);
        }
        self.engines.player.pause();

        self.speed_ramp = SpeedRampState::default();
        self.state.owner = AudioOwner::Idle;
        self.state.lick_mode = true;
        self.state.song_slug = Some(lick_slug);
        self.state.duration_s = duration_s.max(0.1);
        self.state.available_mixes = vec!["full".to_string()];
        self.state.scene_marker_times.clear();
        self.state.loops.clear();
        self.state.position_s = 0.0;
        self.state.playing = false;
        self.state.mix_mode = "full".to_string();
        self.state.transpose = DEFAULT_TRANSPOSE;
        self.state.selected_loop_id = None;
        self.state.loop_range = None;
        self.state.loop_enabled = false;
        self.state.loop_speed = DEFAULT_SPEED;
        self.state.locked_speed = None;
        self.state.last_loop_check_pos = None;

        self.engines.player.clear_ab_loop(true);
        self.engines.player.set_speed(DEFAULT_SPEED);
        outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT;
    }

    fn handle_exit_lick_mode(
        &mut self,
        song: SongSnapshot,
        mix_mode: &str,
        position_s: f64,
        outcome: &mut RuntimeOutcome,
    ) {
        self.teardown_active_engines(outcome);

        let restored_mix = if song.available_mixes.iter().any(|m| m == mix_mode) {
            mix_mode.to_string()
        } else if song.available_mixes.iter().any(|m| m == "full") {
            "full".to_string()
        } else {
            song.available_mixes
                .first()
                .cloned()
                .unwrap_or_else(|| "full".to_string())
        };
        let clamped_pos = if song.duration_s > 0.0 && position_s.is_finite() {
            position_s.clamp(0.0, (song.duration_s - 0.1).max(0.0))
        } else {
            0.0
        };

        self.speed_ramp = SpeedRampState::default();
        self.state.owner = AudioOwner::Idle;
        self.state.lick_mode = false;
        self.state.song_slug = Some(song.slug);
        self.state.duration_s = song.duration_s;
        self.state.available_mixes = song.available_mixes;
        self.state.scene_marker_times = song.scene_marker_times;
        self.state.loops = song.loops;
        self.state.mix_mode = restored_mix.clone();
        self.state.position_s = clamped_pos;
        self.state.playing = false;
        self.state.transpose = DEFAULT_TRANSPOSE;
        self.state.selected_loop_id = None;
        self.state.loop_range = None;
        self.state.loop_enabled = false;
        self.state.loop_speed = DEFAULT_SPEED;
        self.state.locked_speed = None;
        self.state.last_loop_check_pos = None;

        self.engines.player.clear_ab_loop(false);
        self.engines.player.set_speed(DEFAULT_SPEED);
        self.engines.player.set_mix(&restored_mix);
        let snap = self.engines.player.pause_at(clamped_pos);
        outcome.absorb_snap(snap);
        outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT | DirtyUi::WAVEFORM;
    }

    fn handle_set_lick_ephemeral_loop(
        &mut self,
        start_s: f64,
        end_s: f64,
        seek: bool,
        outcome: &mut RuntimeOutcome,
    ) {
        if !self.state.lick_mode {
            return;
        }
        let Some((lo, hi)) = crate::lick_library::normalize_lick_ephemeral_loop(
            start_s,
            end_s,
            self.state.duration_s,
        ) else {
            return;
        };
        self.state.loop_range = Some((lo, hi));
        self.state.loop_enabled = true;
        self.state.selected_loop_id = None;
        self.state.last_loop_check_pos = None;
        if seek {
            self.state.position_s = lo;
        }
        let snap = self.engines.player.set_ab_loop(lo, hi, seek);
        outcome.absorb_snap(snap);
        self.engines
            .player
            .set_speed(effective_speed_in_mode(true, true, self.state.loop_speed));
        outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT;
    }

    fn handle_clear_lick_ephemeral_loop(&mut self, outcome: &mut RuntimeOutcome) {
        if !self.state.lick_mode {
            return;
        }
        self.state.loop_range = None;
        self.state.loop_enabled = false;
        self.state.selected_loop_id = None;
        self.state.last_loop_check_pos = None;
        self.engines.player.clear_ab_loop(true);
        self.engines
            .player
            .set_speed(effective_speed_in_mode(true, false, self.state.loop_speed));
        outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT;
    }

    /// Advances the active **Speed Ramp** after one completed **Loop** pass.
    /// Returns `(speed_changed, count_in_requested)`.
    fn advance_speed_ramp_pass(&mut self, outcome: &mut RuntimeOutcome) -> (bool, bool) {
        if !self.speed_ramp.active
            || self.state.locked_speed.is_some()
            || !self.state.loop_enabled
            || self.state.lick_mode
        {
            return (false, false);
        }
        let Some(cfg) = self.speed_ramp.config else {
            return (false, false);
        };
        if !cfg.enabled {
            return (false, false);
        }
        self.speed_ramp.completed_passes = self.speed_ramp.completed_passes.saturating_add(1);
        if self.speed_ramp.completed_passes < cfg.passes_per_step {
            return (false, false);
        }
        self.speed_ramp.completed_passes = 0;

        let cur = self.state.loop_speed;
        let next = if cur < cfg.target_speed {
            (cur + cfg.step).min(cfg.target_speed)
        } else if cur > cfg.target_speed {
            (cur - cfg.step).max(cfg.target_speed)
        } else {
            self.speed_ramp.active = false;
            return (false, false);
        };
        let next = clamp_speed_for_mode((next * 20.0).round() / 20.0, self.state.lick_mode);
        let changed = (next - cur).abs() > f64::EPSILON;
        self.state.loop_speed = next;
        if (next - cfg.target_speed).abs() <= f64::EPSILON {
            self.speed_ramp.active = false;
        }
        if changed {
            let eff = effective_speed_in_mode(
                self.state.lick_mode,
                self.state.loop_enabled,
                self.state.loop_speed,
            );
            self.engines.player.set_speed(eff);
            outcome.dirty |= DirtyUi::LOOP | DirtyUi::TRANSPORT;
        }
        (changed, changed && cfg.count_in_on_step)
    }

    fn handle_poll_tick(
        &mut self,
        pos_s: f64,
        extrapolated_pos_s: f64,
        duration_s: f64,
        mpv_playing: bool,
        outcome: &mut RuntimeOutcome,
    ) {
        if self.state.song_slug.is_none() {
            return;
        }
        if duration_s > 0.0 {
            self.state.duration_s = duration_s;
        }
        if let AudioOwner::LoopCountIn { mode } = self.state.owner {
            self.state.last_loop_check_pos = armed_loop_check_pos(
                self.state.loop_enabled,
                self.state.loop_count_in,
                self.state.loop_range,
            );
            self.state.playing = true;
            if mode == CountInMode::PreRoll {
                self.state.position_s = pos_s;
            } else if let Some((la, _)) = self.state.loop_range {
                self.state.position_s = la;
            }
            outcome.dirty.insert(DirtyUi::TRANSPORT);
            return;
        }
        if self.state.owner.suppresses_play_metronome() {
            self.state.last_loop_check_pos = None;
            return;
        }
        let was_playing = self.state.playing;
        self.state.playing = mpv_playing;
        self.state.position_s = pos_s;
        self.state.owner = if mpv_playing {
            AudioOwner::Mpv
        } else {
            AudioOwner::Idle
        };

        let wrap_to = if !self.state.lick_mode
            && self.state.loop_enabled
            && (self.state.loop_count_in || self.speed_ramp.active)
            && !self.state.rec_drawer_open
        {
            if let Some((la, lb)) = self.state.loop_range {
                if should_wrap_loop_count_in(
                    self.state.last_loop_check_pos,
                    extrapolated_pos_s,
                    pos_s,
                    mpv_playing,
                    was_playing,
                    la,
                    lb,
                ) {
                    self.state.last_loop_check_pos = None;
                    Some(la)
                } else {
                    self.state.last_loop_check_pos = if mpv_playing {
                        Some(extrapolated_pos_s)
                    } else {
                        None
                    };
                    None
                }
            } else {
                self.state.last_loop_check_pos = None;
                None
            }
        } else {
            self.state.last_loop_check_pos = None;
            None
        };

        if let Some(la) = wrap_to {
            let (_changed, ramp_count_in) = self.advance_speed_ramp_pass(outcome);
            if self.state.loop_count_in || ramp_count_in {
                self.request_loop_count_in(la, outcome);
                return;
            }
            self.state.last_loop_check_pos = Some(la);
        }
        outcome.dirty |= DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM;
        self.engines.metronome.sync_playback(mpv_playing, false);
        if !self.state.lick_mode {
            outcome.dirty.insert(DirtyUi::AUTO_SCENE);
        }
    }

    fn handle_shutdown(&mut self, outcome: &mut RuntimeOutcome) {
        self.stop_active_owner(outcome, false);
        self.engines.metronome.stop();
        self.state.owner = AudioOwner::Idle;
        self.state.playing = false;
        self.state.locked_speed = None;
        self.state.last_loop_check_pos = None;
        self.state.rec_drawer_open = false;
        self.speed_ramp = SpeedRampState::default();
        self.engines.player.pause();
        outcome.dirty.insert(DirtyUi::TAB_ANIM);
    }
}

#[cfg(test)]
#[path = "playback_coordinator_tests.rs"]
mod tests;
