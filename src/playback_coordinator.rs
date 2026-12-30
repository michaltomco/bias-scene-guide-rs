//! Headless Play-mode transport, Loop/Count-In, and multi-engine arbitration
//! coordinator. Returns an ordered `PlaybackPlan` that a single GTK executor
//! applies atomically (mirrors `src/toolbar_dropdowns.rs`).

use crate::metronome::LoopCountInMode;
use crate::mpv::{
    DEFAULT_SPEED, DEFAULT_TRANSPOSE, MAX_SPEED, MIN_SPEED, SONG_MIN_SPEED, clamp_transpose,
};
use crate::song_catalog::ALL_TRACK_MODES;

const DEFAULT_VOLUME: f64 = 100.0;
const MIN_VOLUME: f64 = 0.0;
const MAX_VOLUME: f64 = 100.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioOwner {
    #[default]
    Idle,
    Mpv,
    LoopCountIn {
        mode: LoopCountInMode,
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

#[derive(Clone, Debug, PartialEq)]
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
    UpdateCountInPosition {
        pos_s: f64,
        loop_range: Option<(f64, f64)>,
    },

    // Practice Recording
    StartPracticeCapture {
        bias_ready: bool,
    },
    StopPracticeCapture,
    PracticeCaptureEnded,
    StartPracticeReview {
        has_selected_pass: bool,
    },
    TogglePracticeReviewPause,
    StopPracticeReview {
        resume_mpv: bool,
    },
    PracticeReviewEnded,
    UpdatePracticePlayhead {
        pos_s: f64,
    },

    // Recording Session drawer & engines
    OpenRecordingDrawer,
    CloseRecordingDrawer,
    StartRecordingPreview {
        has_layout: bool,
    },
    StopRecordingPreview,
    RecordingPreviewEnded,
    StartRecordingCapture {
        has_layout: bool,
        has_loop: bool,
    },
    StopRecordingCapture,
    RecordingCaptureEnded,

    // Lick preview & Recall Buffer audition
    StartLickPreview,
    StopLickPreview,
    LickPreviewEnded,
    StartRecallAudition,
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
pub enum PlaybackEffect {
    // mpv transport & parameters
    MpvPlay,
    MpvPause,
    MpvPauseAt {
        pos_s: f64,
    },
    MpvSeek {
        pos_s: f64,
    },
    MpvSetAbLoop {
        start_s: f64,
        end_s: f64,
        seek: bool,
    },
    MpvClearAbLoop {
        resume_if_paused: bool,
    },
    MpvSetMix {
        mix_mode: String,
    },
    MpvSetVolume {
        volume: f64,
    },
    MpvSetMute {
        muted: bool,
    },
    MpvSetSpeed {
        speed: f64,
    },
    MpvSetTranspose {
        semitones: i32,
    },

    // Loop Count-In & PlayMetronome
    StartLoopCountIn {
        loop_start_s: f64,
        silent: bool,
    },
    CancelLoopCountIn,
    SyncPlayMetronome {
        mpv_playing: bool,
        suppressed: bool,
    },

    // Practice Recording engine
    StartPracticeCapture {
        mix_mode: String,
        locked_speed: f64,
        transpose: i32,
        silent_count_in: bool,
    },
    StopPracticeCapture,
    StartPracticeReview {
        mix_mode: String,
    },
    PausePracticeReview,
    ResumePracticeReview,
    StopPracticeReview,
    SetPracticeMix {
        mix_mode: String,
    },
    SetPracticeVolume {
        volume: f64,
    },
    SetPracticeMute {
        muted: bool,
    },
    ClearPracticePasses,

    // Recording Session drawer & live settings
    SetRecLiveMix {
        mix_mode: String,
    },
    SetRecLiveVolume {
        volume: f64,
    },
    SetRecLiveMute {
        muted: bool,
    },
    SetRecLiveMetronome {
        enabled: bool,
    },
    StartRecordingPreview,
    StopRecordingPreview,
    StartRecordingCapture,
    StopRecordingCapture,
    CloseRecordingDrawer,

    // Lick preview & Recall Buffer audition
    StopLickPreview,
    StopRecallAudition,

    // UI / follow-up signals
    RefreshTransportUi,
    RefreshLoopUi,
    RefreshPracticeUi,
    RefreshRecordingUi,
    MaybeAutoSwitchScene {
        force: bool,
    },
    EnsureTabAnim,
    StopTabAnim,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaybackPlan {
    pub effects: Vec<PlaybackEffect>,
    pub speed_locked: bool,
    pub rejected_reason: Option<RejectReason>,
}

impl PlaybackPlan {
    fn emit(&mut self, effect: PlaybackEffect) {
        self.effects.push(effect);
    }

    fn reject(reason: RejectReason) -> Self {
        Self {
            effects: Vec::new(),
            speed_locked: reason == RejectReason::SpeedLockedDuringCapture,
            rejected_reason: Some(reason),
        }
    }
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaybackCoordinator {
    state: PlaybackState,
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

impl PlaybackCoordinator {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_prefs(loop_count_in: bool, loop_silent_count_in: bool) -> Self {
        Self {
            state: PlaybackState {
                loop_count_in,
                loop_silent_count_in,
                ..PlaybackState::default()
            },
        }
    }

    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    pub fn speed_bounds_for_mode(lick_mode: bool) -> (f64, f64) {
        let min_s = if lick_mode { MIN_SPEED } else { SONG_MIN_SPEED };
        (min_s, MAX_SPEED)
    }

    pub fn handle(&mut self, intent: PlaybackIntent) -> PlaybackPlan {
        let mut plan = PlaybackPlan::default();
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
                if playing && self.state.owner == AudioOwner::Idle {
                    self.state.owner = AudioOwner::Mpv;
                }
            }
            PlaybackIntent::UpdateSceneMarkers { times } => {
                self.state.scene_marker_times = times;
            }
            PlaybackIntent::SwitchSong { song } => {
                self.handle_switch_song(song, &mut plan);
            }
            PlaybackIntent::EnterLickMode {
                lick_id,
                duration_s,
            } => {
                self.handle_enter_lick_mode(&lick_id, duration_s, &mut plan);
            }
            PlaybackIntent::ExitLickMode {
                song,
                mix_mode,
                position_s,
            } => {
                self.handle_exit_lick_mode(song, &mix_mode, position_s, &mut plan);
            }
            PlaybackIntent::SetLickEphemeralLoop {
                start_s,
                end_s,
                seek,
            } => {
                self.handle_set_lick_ephemeral_loop(start_s, end_s, seek, &mut plan);
            }
            PlaybackIntent::ClearLickEphemeralLoop => {
                self.handle_clear_lick_ephemeral_loop(&mut plan);
            }
            PlaybackIntent::SetAudioMix { mix_mode } => {
                return self.apply_audio_mix(&mix_mode);
            }
            PlaybackIntent::CycleAudioMix { delta } => {
                return self.handle_cycle_audio_mix(delta);
            }
            PlaybackIntent::SetVolume { volume } => {
                self.handle_set_volume(volume, &mut plan);
            }
            PlaybackIntent::ToggleMute => {
                self.handle_toggle_mute(&mut plan);
            }
            PlaybackIntent::SetTranspose { semitones } => {
                let clamped = clamp_transpose(semitones);
                self.state.transpose = clamped;
                plan.emit(PlaybackEffect::MpvSetTranspose { semitones: clamped });
                plan.emit(PlaybackEffect::RefreshTransportUi);
            }
            PlaybackIntent::ToggleMetronome => {
                self.state.metronome_enabled = !self.state.metronome_enabled;
                plan.emit(PlaybackEffect::SetRecLiveMetronome {
                    enabled: self.state.metronome_enabled,
                });
                plan.emit(PlaybackEffect::SyncPlayMetronome {
                    mpv_playing: self.state.playing && self.state.owner == AudioOwner::Mpv,
                    suppressed: self.state.owner.suppresses_play_metronome(),
                });
                plan.emit(PlaybackEffect::RefreshTransportUi);
            }
            PlaybackIntent::TogglePlay {
                practice_popover_open,
            } => {
                self.handle_toggle_play(practice_popover_open, &mut plan);
            }
            PlaybackIntent::SeekTo { target_s } => {
                self.handle_seek_to(target_s, &mut plan);
            }
            PlaybackIntent::SeekBy { delta_s } => {
                let target_s = self.state.position_s + delta_s;
                self.handle_seek_to(target_s, &mut plan);
            }
            PlaybackIntent::JumpSceneMarker { delta } => {
                self.handle_jump_scene_marker(delta, &mut plan);
            }
            PlaybackIntent::SetLoopSpeed { speed, source } => {
                return self.handle_set_loop_speed(speed, source);
            }
            PlaybackIntent::SetLoopEnabled { enabled } => {
                self.handle_set_loop_enabled(enabled, &mut plan);
            }
            PlaybackIntent::SelectLoop { loop_id } => {
                return self.handle_select_loop(&loop_id);
            }
            PlaybackIntent::AddLoop { loop_spec, seek } => {
                self.handle_add_loop(loop_spec, seek, &mut plan);
            }
            PlaybackIntent::DeleteLoop { loop_id } => {
                self.handle_delete_loop(&loop_id, &mut plan);
            }
            PlaybackIntent::SyncLoops {
                loops,
                seek_to_start,
            } => {
                self.handle_sync_loops(loops, seek_to_start, &mut plan);
            }
            PlaybackIntent::NudgeSelectedLoop {
                is_start,
                new_start_s,
                new_end_s,
            } => {
                self.handle_nudge_selected_loop(is_start, new_start_s, new_end_s, &mut plan);
            }
            PlaybackIntent::ToggleCountIn => {
                self.handle_toggle_count_in(&mut plan);
            }
            PlaybackIntent::ToggleSilentCountIn => {
                self.handle_toggle_silent_count_in(&mut plan);
            }
            PlaybackIntent::CountInFinished { pos_s, playing } => {
                self.handle_count_in_finished(pos_s, playing, &mut plan);
            }
            PlaybackIntent::UpdateCountInPosition { pos_s, loop_range } => {
                self.state.position_s = pos_s;
                if let Some(range) = loop_range {
                    self.state.loop_range = Some(range);
                    self.state.last_loop_check_pos = Some(range.0);
                }
            }
            PlaybackIntent::StartPracticeCapture { bias_ready } => {
                return self.handle_start_practice_capture(bias_ready);
            }
            PlaybackIntent::StopPracticeCapture => {
                self.handle_stop_practice_capture(&mut plan);
            }
            PlaybackIntent::PracticeCaptureEnded => {
                if self.state.owner.is_practice_capturing() {
                    self.state.owner = AudioOwner::Idle;
                    self.state.locked_speed = None;
                    plan.emit(PlaybackEffect::SyncPlayMetronome {
                        mpv_playing: false,
                        suppressed: false,
                    });
                    plan.emit(PlaybackEffect::RefreshPracticeUi);
                    plan.emit(PlaybackEffect::RefreshTransportUi);
                }
            }
            PlaybackIntent::StartPracticeReview { has_selected_pass } => {
                return self.handle_start_practice_review(has_selected_pass);
            }
            PlaybackIntent::TogglePracticeReviewPause => {
                self.handle_toggle_practice_review_pause(&mut plan);
            }
            PlaybackIntent::StopPracticeReview { resume_mpv } => {
                self.handle_stop_practice_review(resume_mpv, &mut plan);
            }
            PlaybackIntent::PracticeReviewEnded => {
                if self.state.owner.is_practice_reviewing() {
                    self.state.owner = AudioOwner::Idle;
                    plan.emit(PlaybackEffect::SyncPlayMetronome {
                        mpv_playing: false,
                        suppressed: false,
                    });
                    plan.emit(PlaybackEffect::RefreshPracticeUi);
                    plan.emit(PlaybackEffect::RefreshTransportUi);
                }
            }
            PlaybackIntent::UpdatePracticePlayhead { pos_s } => {
                if pos_s.is_finite() {
                    self.state.position_s = pos_s;
                }
            }
            PlaybackIntent::OpenRecordingDrawer => {
                self.handle_open_recording_drawer(&mut plan);
            }
            PlaybackIntent::CloseRecordingDrawer => {
                self.handle_close_recording_drawer(&mut plan);
            }
            PlaybackIntent::StartRecordingPreview { has_layout } => {
                return self.handle_start_recording_preview(has_layout);
            }
            PlaybackIntent::StopRecordingPreview => {
                self.handle_stop_recording_preview(&mut plan);
            }
            PlaybackIntent::RecordingPreviewEnded => {
                if self.state.owner == AudioOwner::RecordingPreview {
                    self.state.owner = AudioOwner::Idle;
                    plan.emit(PlaybackEffect::SyncPlayMetronome {
                        mpv_playing: false,
                        suppressed: false,
                    });
                    plan.emit(PlaybackEffect::RefreshRecordingUi);
                    plan.emit(PlaybackEffect::RefreshTransportUi);
                }
            }
            PlaybackIntent::StartRecordingCapture {
                has_layout,
                has_loop,
            } => {
                return self.handle_start_recording_capture(has_layout, has_loop);
            }
            PlaybackIntent::StopRecordingCapture => {
                self.handle_stop_recording_capture(&mut plan);
            }
            PlaybackIntent::RecordingCaptureEnded => {
                if self.state.owner == AudioOwner::RecordingCapture {
                    self.state.owner = AudioOwner::Idle;
                    plan.emit(PlaybackEffect::SyncPlayMetronome {
                        mpv_playing: false,
                        suppressed: false,
                    });
                    plan.emit(PlaybackEffect::RefreshRecordingUi);
                    plan.emit(PlaybackEffect::RefreshTransportUi);
                }
            }
            PlaybackIntent::StartLickPreview => {
                self.handle_start_lick_preview(&mut plan);
            }
            PlaybackIntent::StopLickPreview => {
                self.handle_stop_lick_preview(&mut plan);
            }
            PlaybackIntent::LickPreviewEnded => {
                if self.state.owner.is_lick_previewing() {
                    self.state.owner = AudioOwner::Idle;
                    plan.emit(PlaybackEffect::SyncPlayMetronome {
                        mpv_playing: false,
                        suppressed: false,
                    });
                    plan.emit(PlaybackEffect::RefreshTransportUi);
                }
            }
            PlaybackIntent::StartRecallAudition => {
                self.handle_start_recall_audition(&mut plan);
            }
            PlaybackIntent::StopRecallAudition => {
                self.handle_stop_recall_audition(&mut plan);
            }
            PlaybackIntent::RecallAuditionEnded => {
                if self.state.owner.is_recall_auditioning() {
                    self.state.owner = AudioOwner::Idle;
                    plan.emit(PlaybackEffect::SyncPlayMetronome {
                        mpv_playing: false,
                        suppressed: false,
                    });
                    plan.emit(PlaybackEffect::RefreshTransportUi);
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
                    &mut plan,
                );
            }
            PlaybackIntent::Shutdown => {
                self.handle_shutdown(&mut plan);
            }
        }
        plan
    }

    fn cancel_count_in(&mut self, plan: &mut PlaybackPlan) -> Option<LoopCountInMode> {
        let AudioOwner::LoopCountIn { mode } = self.state.owner else {
            return None;
        };
        self.state.owner = AudioOwner::Idle;
        self.state.last_loop_check_pos = None;
        plan.emit(PlaybackEffect::CancelLoopCountIn);
        if mode == LoopCountInMode::Silent {
            self.state.playing = false;
            plan.emit(PlaybackEffect::StopTabAnim);
        }
        Some(mode)
    }

    /// Central single-engine preemption across all 8 active audio owners.
    fn stop_active_owner(&mut self, plan: &mut PlaybackPlan, suppress_metro: bool) {
        match self.state.owner {
            AudioOwner::Idle => {}
            AudioOwner::Mpv => {
                self.state.owner = AudioOwner::Idle;
                self.state.playing = false;
                plan.emit(PlaybackEffect::StopTabAnim);
                plan.emit(PlaybackEffect::MpvPause);
            }
            AudioOwner::LoopCountIn { .. } => {
                self.cancel_count_in(plan);
                self.state.playing = false;
                plan.emit(PlaybackEffect::StopTabAnim);
                plan.emit(PlaybackEffect::MpvPause);
            }
            AudioOwner::PracticeCapture => {
                self.state.owner = AudioOwner::Idle;
                self.state.locked_speed = None;
                plan.emit(PlaybackEffect::StopPracticeCapture);
                plan.emit(PlaybackEffect::RefreshPracticeUi);
            }
            AudioOwner::PracticeReview { .. } => {
                self.state.owner = AudioOwner::Idle;
                plan.emit(PlaybackEffect::StopPracticeReview);
                plan.emit(PlaybackEffect::RefreshPracticeUi);
            }
            AudioOwner::RecordingPreview => {
                self.state.owner = AudioOwner::Idle;
                plan.emit(PlaybackEffect::StopRecordingPreview);
                plan.emit(PlaybackEffect::RefreshRecordingUi);
            }
            AudioOwner::RecordingCapture => {
                self.state.owner = AudioOwner::Idle;
                plan.emit(PlaybackEffect::StopRecordingCapture);
                plan.emit(PlaybackEffect::RefreshRecordingUi);
            }
            AudioOwner::LickPreview => {
                self.state.owner = AudioOwner::Idle;
                plan.emit(PlaybackEffect::StopLickPreview);
            }
            AudioOwner::RecallAudition => {
                self.state.owner = AudioOwner::Idle;
                plan.emit(PlaybackEffect::StopRecallAudition);
            }
        }
        self.state.last_loop_check_pos = None;
        self.state.playing = false;
        plan.emit(PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: suppress_metro,
        });
    }

    fn preempt_for_exclusive_engine(&mut self, plan: &mut PlaybackPlan) {
        self.stop_active_owner(plan, true);
        plan.emit(PlaybackEffect::StopTabAnim);
        plan.emit(PlaybackEffect::MpvPause);
    }

    fn handle_start_lick_preview(&mut self, plan: &mut PlaybackPlan) {
        self.preempt_for_exclusive_engine(plan);
        self.state.owner = AudioOwner::LickPreview;
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_stop_lick_preview(&mut self, plan: &mut PlaybackPlan) {
        if !self.state.owner.is_lick_previewing() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        plan.emit(PlaybackEffect::StopLickPreview);
        plan.emit(PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: false,
        });
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_start_recall_audition(&mut self, plan: &mut PlaybackPlan) {
        self.preempt_for_exclusive_engine(plan);
        self.state.owner = AudioOwner::RecallAudition;
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_stop_recall_audition(&mut self, plan: &mut PlaybackPlan) {
        if !self.state.owner.is_recall_auditioning() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        plan.emit(PlaybackEffect::StopRecallAudition);
        plan.emit(PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: false,
        });
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn apply_audio_mix(&mut self, mix_mode: &str) -> PlaybackPlan {
        if self.state.song_slug.is_none() {
            return PlaybackPlan::reject(RejectReason::NoSongLoaded);
        }
        if !self.state.available_mixes.is_empty()
            && !self.state.available_mixes.iter().any(|m| m == mix_mode)
        {
            return PlaybackPlan::reject(RejectReason::MixUnavailable);
        }
        let mut plan = PlaybackPlan::default();
        self.state.mix_mode = mix_mode.to_string();
        plan.emit(PlaybackEffect::MpvSetMix {
            mix_mode: mix_mode.to_string(),
        });
        if self.state.owner.is_practice_reviewing() {
            plan.emit(PlaybackEffect::SetPracticeMix {
                mix_mode: mix_mode.to_string(),
            });
            plan.emit(PlaybackEffect::RefreshPracticeUi);
        }
        if self.state.rec_drawer_open {
            plan.emit(PlaybackEffect::SetRecLiveMix {
                mix_mode: mix_mode.to_string(),
            });
        }
        plan.emit(PlaybackEffect::RefreshTransportUi);
        plan
    }

    fn handle_cycle_audio_mix(&mut self, delta: i32) -> PlaybackPlan {
        if self.state.song_slug.is_none() {
            return PlaybackPlan::reject(RejectReason::NoSongLoaded);
        }
        let avail = ordered_available_mixes(&self.state.available_mixes);
        if avail.len() <= 1 {
            return PlaybackPlan::default();
        }
        let idx = avail
            .iter()
            .position(|m| *m == self.state.mix_mode.as_str())
            .unwrap_or(0) as i32;
        let next = avail[(idx + delta).rem_euclid(avail.len() as i32) as usize].to_string();
        self.apply_audio_mix(&next)
    }

    fn handle_set_volume(&mut self, volume: f64, plan: &mut PlaybackPlan) {
        let clamped = clamp_volume(volume);
        self.state.volume = clamped;
        plan.emit(PlaybackEffect::MpvSetVolume { volume: clamped });
        plan.emit(PlaybackEffect::SetRecLiveVolume { volume: clamped });
        if self.state.owner.is_practice_capturing() || self.state.owner.is_practice_reviewing() {
            plan.emit(PlaybackEffect::SetPracticeVolume { volume: clamped });
        }
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_toggle_mute(&mut self, plan: &mut PlaybackPlan) {
        self.state.muted = !self.state.muted;
        let muted = self.state.muted;
        plan.emit(PlaybackEffect::MpvSetMute { muted });
        plan.emit(PlaybackEffect::SetRecLiveMute { muted });
        if self.state.owner.is_practice_capturing() || self.state.owner.is_practice_reviewing() {
            plan.emit(PlaybackEffect::SetPracticeMute { muted });
        }
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_toggle_play(&mut self, practice_popover_open: bool, plan: &mut PlaybackPlan) {
        match self.state.owner {
            AudioOwner::RecordingCapture => {
                self.handle_stop_recording_capture(plan);
            }
            AudioOwner::PracticeCapture => {
                self.handle_stop_practice_capture(plan);
            }
            AudioOwner::PracticeReview { .. } => {
                if practice_popover_open {
                    self.handle_toggle_practice_review_pause(plan);
                } else {
                    self.handle_stop_practice_review(true, plan);
                }
            }
            _ if self.state.rec_drawer_open => {
                if self.state.owner == AudioOwner::RecordingPreview {
                    self.handle_stop_recording_preview(plan);
                } else {
                    let preview_plan = self.handle_start_recording_preview(true);
                    plan.effects.extend(preview_plan.effects);
                    plan.rejected_reason = preview_plan.rejected_reason;
                }
            }
            _ => {
                self.handle_toggle_full_song_play(plan);
            }
        }
    }

    fn handle_toggle_full_song_play(&mut self, plan: &mut PlaybackPlan) {
        if self.state.owner == AudioOwner::RecordingCapture {
            self.handle_stop_recording_capture(plan);
            return;
        }
        if matches!(
            self.state.owner,
            AudioOwner::RecordingPreview | AudioOwner::LickPreview | AudioOwner::RecallAudition
        ) {
            self.stop_active_owner(plan, false);
        }
        if self.state.owner.is_count_in_active() {
            self.cancel_count_in(plan);
            self.state.playing = false;
            plan.emit(PlaybackEffect::MpvPause);
            plan.emit(PlaybackEffect::RefreshTransportUi);
            plan.emit(PlaybackEffect::SyncPlayMetronome {
                mpv_playing: false,
                suppressed: false,
            });
            return;
        }
        if !self.state.playing
            && !self.state.lick_mode
            && self.state.loop_enabled
            && self.state.loop_count_in
            && let Some((la, _)) = self.state.loop_range
        {
            self.start_loop_count_in(la, plan);
            return;
        }
        self.state.last_loop_check_pos = None;
        if self.state.playing {
            self.state.playing = false;
            self.state.owner = AudioOwner::Idle;
            plan.emit(PlaybackEffect::MpvPause);
            plan.emit(PlaybackEffect::StopTabAnim);
            plan.emit(PlaybackEffect::RefreshTransportUi);
            plan.emit(PlaybackEffect::SyncPlayMetronome {
                mpv_playing: false,
                suppressed: false,
            });
        } else {
            self.state.playing = true;
            self.state.owner = AudioOwner::Mpv;
            plan.emit(PlaybackEffect::MpvPlay);
            plan.emit(PlaybackEffect::RefreshTransportUi);
            plan.emit(PlaybackEffect::SyncPlayMetronome {
                mpv_playing: true,
                suppressed: false,
            });
            plan.emit(PlaybackEffect::EnsureTabAnim);
            if !self.state.lick_mode {
                plan.emit(PlaybackEffect::MaybeAutoSwitchScene { force: true });
            }
        }
    }

    fn handle_seek_to(&mut self, target_s: f64, plan: &mut PlaybackPlan) {
        self.cancel_count_in(plan);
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
        plan.emit(PlaybackEffect::MpvSeek { pos_s: clamped });
        plan.emit(PlaybackEffect::RefreshTransportUi);
        if !self.state.lick_mode {
            plan.emit(PlaybackEffect::MaybeAutoSwitchScene { force: true });
        }
    }

    fn handle_jump_scene_marker(&mut self, delta: i32, plan: &mut PlaybackPlan) {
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
            self.handle_seek_to(t, plan);
        }
    }

    fn handle_set_loop_speed(&mut self, speed: f64, source: SpeedChangeSource) -> PlaybackPlan {
        let snapped = match source {
            SpeedChangeSource::Reset => DEFAULT_SPEED,
            SpeedChangeSource::Slider | SpeedChangeSource::StepButton => {
                snap_speed_for_mode(speed, self.state.lick_mode)
            }
        };
        if self.state.owner.is_practice_capturing() {
            return PlaybackPlan::reject(RejectReason::SpeedLockedDuringCapture);
        }
        let mut plan = PlaybackPlan::default();
        self.state.loop_speed = snapped;
        let eff = effective_speed_in_mode(
            self.state.lick_mode,
            self.state.loop_enabled,
            self.state.loop_speed,
        );
        plan.emit(PlaybackEffect::MpvSetSpeed { speed: eff });
        plan.emit(PlaybackEffect::RefreshLoopUi);
        plan
    }

    fn sync_active_loop(&mut self, seek_to_start: bool, plan: &mut PlaybackPlan) {
        if self.state.lick_mode {
            if self.state.loop_enabled
                && let Some((la, lb)) = self.state.loop_range
            {
                if seek_to_start {
                    self.state.last_loop_check_pos = None;
                    self.state.position_s = la;
                }
                plan.emit(PlaybackEffect::MpvSetAbLoop {
                    start_s: la,
                    end_s: lb,
                    seek: seek_to_start,
                });
            } else {
                self.state.loop_range = None;
                self.state.last_loop_check_pos = None;
                plan.emit(PlaybackEffect::MpvClearAbLoop {
                    resume_if_paused: true,
                });
            }
            plan.emit(PlaybackEffect::MpvSetSpeed {
                speed: effective_speed_in_mode(
                    true,
                    self.state.loop_enabled,
                    self.state.loop_speed,
                ),
            });
            plan.emit(PlaybackEffect::RefreshLoopUi);
            plan.emit(PlaybackEffect::RefreshTransportUi);
            return;
        }
        if !self.state.loop_enabled {
            self.state.loop_range = None;
            self.state.last_loop_check_pos = None;
            plan.emit(PlaybackEffect::MpvClearAbLoop {
                resume_if_paused: false,
            });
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
                plan.emit(PlaybackEffect::MpvClearAbLoop {
                    resume_if_paused: false,
                });
                if seek_to_start {
                    plan.emit(PlaybackEffect::MpvSeek {
                        pos_s: selected.start_s,
                    });
                }
            } else {
                plan.emit(PlaybackEffect::MpvSetAbLoop {
                    start_s: selected.start_s,
                    end_s: selected.end_s,
                    seek: seek_to_start,
                });
            }
        } else {
            self.state.loop_range = None;
            self.state.last_loop_check_pos = None;
            plan.emit(PlaybackEffect::MpvClearAbLoop {
                resume_if_paused: true,
            });
        }
        plan.emit(PlaybackEffect::MpvSetSpeed {
            speed: effective_speed_in_mode(false, self.state.loop_enabled, self.state.loop_speed),
        });
        plan.emit(PlaybackEffect::RefreshLoopUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn start_loop_count_in(&mut self, loop_start_s: f64, plan: &mut PlaybackPlan) {
        let mode = if self.state.loop_silent_count_in {
            LoopCountInMode::Silent
        } else {
            LoopCountInMode::PreRoll
        };
        self.state.last_loop_check_pos = Some(loop_start_s);
        self.state.owner = AudioOwner::LoopCountIn { mode };
        self.state.playing = true;
        plan.emit(PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: false,
        });
        plan.emit(PlaybackEffect::StartLoopCountIn {
            loop_start_s,
            silent: self.state.loop_silent_count_in,
        });
        if mode == LoopCountInMode::Silent {
            self.state.position_s = loop_start_s;
            plan.emit(PlaybackEffect::StopTabAnim);
        } else {
            plan.emit(PlaybackEffect::EnsureTabAnim);
        }
        plan.emit(PlaybackEffect::RefreshTransportUi);
        plan.emit(PlaybackEffect::MaybeAutoSwitchScene { force: true });
    }

    fn handle_set_loop_enabled(&mut self, enabled: bool, plan: &mut PlaybackPlan) {
        if self.state.lick_mode {
            if enabled {
                if self.state.loop_range.is_some() {
                    self.state.loop_enabled = true;
                    self.sync_active_loop(false, plan);
                }
            } else {
                self.handle_clear_lick_ephemeral_loop(plan);
            }
            return;
        }
        if !enabled {
            self.cancel_count_in(plan);
        }
        self.state.last_loop_check_pos = None;
        self.state.loop_enabled = enabled;
        self.sync_active_loop(false, plan);
        self.state.last_loop_check_pos = armed_loop_check_pos(
            self.state.loop_enabled,
            self.state.loop_count_in,
            self.state.loop_range,
        );
    }

    fn handle_select_loop(&mut self, loop_id: &str) -> PlaybackPlan {
        let mut plan = PlaybackPlan::default();
        self.state.last_loop_check_pos = None;
        if self.state.loop_enabled && self.state.selected_loop_id.as_deref() == Some(loop_id) {
            self.cancel_count_in(&mut plan);
            self.state.selected_loop_id = None;
            self.state.loop_enabled = false;
            self.sync_active_loop(false, &mut plan);
            return plan;
        }
        let Some(found) = self.state.loops.iter().find(|l| l.id == loop_id).cloned() else {
            return PlaybackPlan::reject(RejectReason::LoopNotFound);
        };
        self.cancel_count_in(&mut plan);
        self.state.selected_loop_id = Some(found.id);
        self.state.loop_enabled = true;
        if self.state.playing && self.state.loop_count_in {
            self.sync_active_loop(false, &mut plan);
            self.start_loop_count_in(found.start_s, &mut plan);
        } else {
            self.sync_active_loop(true, &mut plan);
        }
        plan
    }

    fn handle_add_loop(&mut self, loop_spec: LoopSpec, seek: bool, plan: &mut PlaybackPlan) {
        let start_s = loop_spec.start_s;
        let id = loop_spec.id.clone();
        self.state.loops.push(loop_spec);
        self.state.selected_loop_id = Some(id);
        self.state.loop_enabled = true;
        self.state.last_loop_check_pos = None;
        if seek {
            self.cancel_count_in(plan);
        }
        if seek && self.state.playing && self.state.loop_count_in {
            self.sync_active_loop(false, plan);
            self.start_loop_count_in(start_s, plan);
        } else {
            self.sync_active_loop(seek, plan);
        }
    }

    fn handle_delete_loop(&mut self, loop_id: &str, plan: &mut PlaybackPlan) {
        self.state.loops.retain(|l| l.id != loop_id);
        if self.state.selected_loop_id.as_deref() == Some(loop_id) {
            self.cancel_count_in(plan);
            self.state.last_loop_check_pos = None;
            self.state.selected_loop_id = None;
            self.state.loop_enabled = false;
            self.sync_active_loop(false, plan);
        } else {
            plan.emit(PlaybackEffect::RefreshLoopUi);
        }
    }

    fn handle_sync_loops(
        &mut self,
        loops: Vec<LoopSpec>,
        seek_to_start: bool,
        plan: &mut PlaybackPlan,
    ) {
        self.state.loops = loops;
        let selected_missing = self
            .state
            .selected_loop_id
            .as_deref()
            .is_some_and(|id| !self.state.loops.iter().any(|l| l.id == id));
        if selected_missing {
            self.cancel_count_in(plan);
            self.state.last_loop_check_pos = None;
            self.state.selected_loop_id = None;
            self.state.loop_enabled = false;
            self.sync_active_loop(false, plan);
            return;
        }
        if self.state.loop_enabled && self.state.selected_loop_id.is_some() {
            self.sync_active_loop(seek_to_start, plan);
        } else {
            plan.emit(PlaybackEffect::RefreshLoopUi);
        }
    }

    fn handle_nudge_selected_loop(
        &mut self,
        is_start: bool,
        new_start_s: f64,
        new_end_s: f64,
        plan: &mut PlaybackPlan,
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
            self.cancel_count_in(plan);
        }
        self.sync_active_loop(seek_now, plan);
    }

    fn handle_toggle_count_in(&mut self, plan: &mut PlaybackPlan) {
        self.state.last_loop_check_pos = None;
        self.state.loop_count_in = !self.state.loop_count_in;
        if !self.state.loop_count_in {
            self.state.loop_silent_count_in = false;
            if let Some(LoopCountInMode::Silent) = self.cancel_count_in(plan) {
                self.state.owner = AudioOwner::Mpv;
                self.state.playing = true;
                plan.emit(PlaybackEffect::MpvPlay);
                plan.emit(PlaybackEffect::EnsureTabAnim);
            }
        }
        self.sync_active_loop(false, plan);
        self.state.last_loop_check_pos = armed_loop_check_pos(
            self.state.loop_enabled,
            self.state.loop_count_in,
            self.state.loop_range,
        );
    }

    fn handle_toggle_silent_count_in(&mut self, plan: &mut PlaybackPlan) {
        let next = !self.state.loop_silent_count_in;
        self.state.loop_silent_count_in = next;
        if next && !self.state.loop_count_in {
            self.state.loop_count_in = true;
            self.state.last_loop_check_pos = None;
            self.sync_active_loop(false, plan);
            self.state.last_loop_check_pos = armed_loop_check_pos(
                self.state.loop_enabled,
                self.state.loop_count_in,
                self.state.loop_range,
            );
        }
        plan.emit(PlaybackEffect::RefreshLoopUi);
    }

    fn handle_count_in_finished(&mut self, pos_s: f64, playing: bool, plan: &mut PlaybackPlan) {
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
        plan.emit(PlaybackEffect::RefreshTransportUi);
        if playing {
            plan.emit(PlaybackEffect::EnsureTabAnim);
        } else {
            plan.emit(PlaybackEffect::StopTabAnim);
        }
    }

    fn handle_start_practice_capture(&mut self, bias_ready: bool) -> PlaybackPlan {
        if self.state.song_slug.is_none() {
            return PlaybackPlan::reject(RejectReason::NoSongLoaded);
        }
        if !bias_ready {
            return PlaybackPlan::reject(RejectReason::BiasUnavailable);
        }
        if self.state.owner.is_recording_active() {
            return PlaybackPlan::reject(RejectReason::RecordingBusy);
        }
        let mut plan = PlaybackPlan::default();
        self.preempt_for_exclusive_engine(&mut plan);
        let speed = effective_speed(self.state.loop_enabled, self.state.loop_speed);
        self.state.locked_speed = Some(speed);
        self.state.owner = AudioOwner::PracticeCapture;
        plan.emit(PlaybackEffect::StartPracticeCapture {
            mix_mode: self.state.mix_mode.clone(),
            locked_speed: speed,
            transpose: self.state.transpose,
            silent_count_in: self.state.loop_silent_count_in,
        });
        plan.emit(PlaybackEffect::RefreshPracticeUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
        plan
    }

    fn handle_stop_practice_capture(&mut self, plan: &mut PlaybackPlan) {
        if !self.state.owner.is_practice_capturing() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        self.state.locked_speed = None;
        plan.emit(PlaybackEffect::StopPracticeCapture);
        plan.emit(PlaybackEffect::RefreshPracticeUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_start_practice_review(&mut self, has_selected_pass: bool) -> PlaybackPlan {
        if self.state.owner.is_practice_capturing() {
            return PlaybackPlan::reject(RejectReason::SpeedLockedDuringCapture);
        }
        if self.state.owner.is_recording_active() {
            return PlaybackPlan::reject(RejectReason::RecordingBusy);
        }
        if !has_selected_pass {
            return PlaybackPlan::reject(RejectReason::NoSelectedPracticePass);
        }
        let mut plan = PlaybackPlan::default();
        self.preempt_for_exclusive_engine(&mut plan);
        self.state.owner = AudioOwner::PracticeReview { paused: false };
        plan.emit(PlaybackEffect::StartPracticeReview {
            mix_mode: self.state.mix_mode.clone(),
        });
        plan.emit(PlaybackEffect::RefreshPracticeUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
        plan
    }

    fn handle_toggle_practice_review_pause(&mut self, plan: &mut PlaybackPlan) {
        let AudioOwner::PracticeReview { paused } = self.state.owner else {
            return;
        };
        let next_paused = !paused;
        self.state.owner = AudioOwner::PracticeReview {
            paused: next_paused,
        };
        if next_paused {
            plan.emit(PlaybackEffect::PausePracticeReview);
        } else {
            plan.emit(PlaybackEffect::ResumePracticeReview);
        }
        plan.emit(PlaybackEffect::RefreshPracticeUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_stop_practice_review(&mut self, resume_mpv: bool, plan: &mut PlaybackPlan) {
        if !self.state.owner.is_practice_reviewing() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        plan.emit(PlaybackEffect::StopPracticeReview);
        plan.emit(PlaybackEffect::RefreshPracticeUi);
        if resume_mpv {
            self.handle_toggle_full_song_play(plan);
        }
    }

    fn handle_open_recording_drawer(&mut self, plan: &mut PlaybackPlan) {
        self.stop_active_owner(plan, false);
        self.state.rec_drawer_open = true;
        plan.emit(PlaybackEffect::RefreshRecordingUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_close_recording_drawer(&mut self, plan: &mut PlaybackPlan) {
        if self.state.owner == AudioOwner::RecordingCapture {
            self.state.owner = AudioOwner::Idle;
            plan.emit(PlaybackEffect::StopRecordingCapture);
        } else if self.state.owner == AudioOwner::RecordingPreview {
            self.state.owner = AudioOwner::Idle;
            plan.emit(PlaybackEffect::StopRecordingPreview);
        }
        self.state.rec_drawer_open = false;
        plan.emit(PlaybackEffect::CloseRecordingDrawer);
        plan.emit(PlaybackEffect::SyncPlayMetronome {
            mpv_playing: self.state.playing && self.state.owner == AudioOwner::Mpv,
            suppressed: self.state.owner.suppresses_play_metronome(),
        });
        plan.emit(PlaybackEffect::RefreshRecordingUi);
    }

    fn handle_start_recording_preview(&mut self, has_layout: bool) -> PlaybackPlan {
        if self.state.owner == AudioOwner::RecordingCapture {
            return PlaybackPlan::reject(RejectReason::RecordingBusy);
        }
        if !has_layout {
            return PlaybackPlan::reject(RejectReason::NoRecordingLayout);
        }
        let mut plan = PlaybackPlan::default();
        self.preempt_for_exclusive_engine(&mut plan);
        self.state.owner = AudioOwner::RecordingPreview;
        plan.emit(PlaybackEffect::StartRecordingPreview);
        plan.emit(PlaybackEffect::RefreshRecordingUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
        plan
    }

    fn handle_stop_recording_preview(&mut self, plan: &mut PlaybackPlan) {
        if self.state.owner != AudioOwner::RecordingPreview {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        plan.emit(PlaybackEffect::StopRecordingPreview);
        plan.emit(PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: false,
        });
        plan.emit(PlaybackEffect::RefreshRecordingUi);
    }

    fn handle_start_recording_capture(&mut self, has_layout: bool, has_loop: bool) -> PlaybackPlan {
        if !has_layout {
            return PlaybackPlan::reject(RejectReason::NoRecordingLayout);
        }
        if !has_loop {
            return PlaybackPlan::reject(RejectReason::NoRecordingLoop);
        }
        let mut plan = PlaybackPlan::default();
        self.preempt_for_exclusive_engine(&mut plan);
        self.state.owner = AudioOwner::RecordingCapture;
        plan.emit(PlaybackEffect::StartRecordingCapture);
        plan.emit(PlaybackEffect::RefreshRecordingUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
        plan
    }

    fn handle_stop_recording_capture(&mut self, plan: &mut PlaybackPlan) {
        if self.state.owner != AudioOwner::RecordingCapture {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        plan.emit(PlaybackEffect::StopRecordingCapture);
        plan.emit(PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: false,
        });
        plan.emit(PlaybackEffect::RefreshRecordingUi);
    }

    fn teardown_active_engines(&mut self, plan: &mut PlaybackPlan) {
        self.stop_active_owner(plan, false);
        plan.emit(PlaybackEffect::StopTabAnim);
    }

    fn handle_switch_song(&mut self, song: SongSnapshot, plan: &mut PlaybackPlan) {
        let slug_changed = self.state.song_slug.as_deref() != Some(song.slug.as_str());
        let was_rec_open = self.state.rec_drawer_open;
        self.teardown_active_engines(plan);
        if slug_changed {
            plan.emit(PlaybackEffect::ClearPracticePasses);
        }
        if was_rec_open {
            plan.emit(PlaybackEffect::CloseRecordingDrawer);
        }
        plan.emit(PlaybackEffect::MpvPause);
        plan.emit(PlaybackEffect::MpvSetSpeed {
            speed: DEFAULT_SPEED,
        });
        plan.emit(PlaybackEffect::MpvSetTranspose {
            semitones: DEFAULT_TRANSPOSE,
        });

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
        plan.emit(PlaybackEffect::RefreshLoopUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_enter_lick_mode(&mut self, lick_id: &str, duration_s: f64, plan: &mut PlaybackPlan) {
        let lick_slug = format!("lick:{lick_id}");
        let slug_changed = self.state.song_slug.as_deref() != Some(lick_slug.as_str());
        self.teardown_active_engines(plan);
        if slug_changed {
            plan.emit(PlaybackEffect::ClearPracticePasses);
        }
        plan.emit(PlaybackEffect::MpvPause);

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

        plan.emit(PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: true,
        });
        plan.emit(PlaybackEffect::MpvSetSpeed {
            speed: DEFAULT_SPEED,
        });
        plan.emit(PlaybackEffect::RefreshLoopUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_exit_lick_mode(
        &mut self,
        song: SongSnapshot,
        mix_mode: &str,
        position_s: f64,
        plan: &mut PlaybackPlan,
    ) {
        self.teardown_active_engines(plan);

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

        plan.emit(PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: false,
        });
        plan.emit(PlaybackEffect::MpvSetSpeed {
            speed: DEFAULT_SPEED,
        });
        plan.emit(PlaybackEffect::MpvSetMix {
            mix_mode: restored_mix,
        });
        plan.emit(PlaybackEffect::MpvPauseAt { pos_s: clamped_pos });
        plan.emit(PlaybackEffect::RefreshLoopUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_set_lick_ephemeral_loop(
        &mut self,
        start_s: f64,
        end_s: f64,
        seek: bool,
        plan: &mut PlaybackPlan,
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
        plan.emit(PlaybackEffect::MpvSetAbLoop {
            start_s: lo,
            end_s: hi,
            seek,
        });
        plan.emit(PlaybackEffect::MpvSetSpeed {
            speed: effective_speed_in_mode(true, true, self.state.loop_speed),
        });
        plan.emit(PlaybackEffect::RefreshLoopUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_clear_lick_ephemeral_loop(&mut self, plan: &mut PlaybackPlan) {
        if !self.state.lick_mode {
            return;
        }
        self.state.loop_range = None;
        self.state.loop_enabled = false;
        self.state.selected_loop_id = None;
        self.state.last_loop_check_pos = None;
        plan.emit(PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: true,
        });
        plan.emit(PlaybackEffect::MpvSetSpeed {
            speed: effective_speed_in_mode(true, false, self.state.loop_speed),
        });
        plan.emit(PlaybackEffect::RefreshLoopUi);
        plan.emit(PlaybackEffect::RefreshTransportUi);
    }

    fn handle_poll_tick(
        &mut self,
        pos_s: f64,
        extrapolated_pos_s: f64,
        duration_s: f64,
        mpv_playing: bool,
        plan: &mut PlaybackPlan,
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
            if mode == LoopCountInMode::PreRoll {
                self.state.position_s = pos_s;
            } else if let Some((la, _)) = self.state.loop_range {
                self.state.position_s = la;
            }
            plan.emit(PlaybackEffect::RefreshTransportUi);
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
            && self.state.loop_count_in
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
            self.start_loop_count_in(la, plan);
            return;
        }
        plan.emit(PlaybackEffect::RefreshTransportUi);
        plan.emit(PlaybackEffect::SyncPlayMetronome {
            mpv_playing,
            suppressed: false,
        });
        if !self.state.lick_mode {
            plan.emit(PlaybackEffect::MaybeAutoSwitchScene { force: false });
        }
        if mpv_playing {
            plan.emit(PlaybackEffect::EnsureTabAnim);
        } else {
            plan.emit(PlaybackEffect::StopTabAnim);
        }
    }

    fn handle_shutdown(&mut self, plan: &mut PlaybackPlan) {
        self.stop_active_owner(plan, false);
        self.state.owner = AudioOwner::Idle;
        self.state.playing = false;
        self.state.locked_speed = None;
        self.state.last_loop_check_pos = None;
        self.state.rec_drawer_open = false;
        plan.emit(PlaybackEffect::MpvPause);
        plan.emit(PlaybackEffect::StopTabAnim);
    }
}

// ---------------------------------------------------------------------------
// PlaybackRuntime: deep module owning state + six injected audio engines
// ---------------------------------------------------------------------------

/// Compact bitmask indicating which UI surfaces and follow-up observers need
/// refresh after a [`PlaybackRuntime`] operation.
#[allow(dead_code)] // Consumed by UI drawers in #202.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirtyUi(u16);

#[allow(dead_code)] // Consumed by UI drawers in #202.
impl DirtyUi {
    pub const NONE: Self = Self(0);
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

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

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
#[allow(dead_code)] // Consumed by UI drawers in #202.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeOutcome {
    pub dirty: DirtyUi,
    pub speed_locked: bool,
    pub rejected_reason: Option<RejectReason>,
    pub error: Option<String>,
}

impl RuntimeOutcome {
    fn reject(reason: RejectReason) -> Self {
        Self {
            dirty: DirtyUi::NONE,
            speed_locked: reason == RejectReason::SpeedLockedDuringCapture,
            rejected_reason: Some(reason),
            error: None,
        }
    }

    fn rolled_back(dirty: DirtyUi, error: String) -> Self {
        Self {
            dirty,
            speed_locked: false,
            rejected_reason: None,
            error: Some(error),
        }
    }
}

/// Configuration for automatic **Speed Ramp** tempo progression attached to a **Loop**.
#[allow(dead_code)] // Consumed by UI drawers in #202.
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
#[allow(dead_code)] // Consumed by UI drawers in #202.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeedRampState {
    pub config: Option<SpeedRampConfig>,
    pub completed_passes: u32,
    pub active: bool,
}

/// Adapter for the Play-mode audio player (`mpv`).
#[allow(dead_code)] // Wired to concrete mpv adapter in #202.
pub trait PlayModePlayerAdapter {
    fn play(&mut self) -> Result<(), String>;
    fn pause(&mut self);
    fn pause_at(&mut self, pos_s: f64);
    fn seek(&mut self, pos_s: f64);
    fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool);
    fn clear_ab_loop(&mut self, resume_if_paused: bool);
    fn set_mix(&mut self, mix_mode: &str);
    fn set_volume(&mut self, volume: f64);
    fn set_mute(&mut self, muted: bool);
    fn set_speed(&mut self, speed: f64);
    fn set_transpose(&mut self, semitones: i32);
}

/// Adapter for the **Metronome** and **Count-In** cue engine.
#[allow(dead_code)] // Wired to concrete metronome adapter in #202.
pub trait MetronomeAdapter {
    fn set_enabled(&mut self, enabled: bool);
    fn sync_playback(&mut self, mpv_playing: bool, suppressed: bool);
    fn start_loop_count_in(&mut self, loop_start_s: f64, silent: bool) -> Result<(), String>;
    fn cancel_loop_count_in(&mut self);
}

/// Adapter for **Practice Recording** capture and review.
#[allow(dead_code)] // Wired to concrete PracticeRecEngine adapter in #202.
pub trait PracticeRecordingAdapter {
    fn start_capture(
        &mut self,
        mix_mode: &str,
        locked_speed: f64,
        transpose: i32,
        silent_count_in: bool,
    ) -> Result<(), String>;
    fn stop_capture(&mut self);
    fn start_review(&mut self, mix_mode: &str) -> Result<(), String>;
    fn set_review_paused(&mut self, paused: bool);
    fn stop_review(&mut self);
    fn set_mix(&mut self, mix_mode: &str);
    fn set_volume(&mut self, volume: f64);
    fn set_mute(&mut self, muted: bool);
    fn clear_passes(&mut self);
}

/// Adapter for **Recording Session** preview and dry DI **Take** capture.
#[allow(dead_code)] // Wired to concrete RecordingController adapter in #202.
pub trait RecordingSessionAdapter {
    fn start_preview(&mut self) -> Result<(), String>;
    fn stop_preview(&mut self);
    fn start_capture(&mut self) -> Result<(), String>;
    fn stop_capture(&mut self);
    fn set_live_mix(&mut self, mix_mode: &str);
    fn set_live_volume(&mut self, volume: f64);
    fn set_live_mute(&mut self, muted: bool);
    fn set_live_metronome(&mut self, enabled: bool);
}

/// Adapter for standalone **Lick** preview playback.
#[allow(dead_code)] // Wired to concrete LickPreviewController adapter in #202.
pub trait LickPreviewAdapter {
    fn start_preview(&mut self) -> Result<(), String>;
    fn stop(&mut self);
}

/// Adapter for **Recall Buffer** audition playback.
#[allow(dead_code)] // Wired to concrete RecallAuditionPlayer adapter in #202.
pub trait RecallAuditionAdapter {
    fn start_audition(&mut self) -> Result<(), String>;
    fn stop(&mut self);
}

/// Bundle of all six injected audio engine adapters owned by [`PlaybackRuntime`].
#[allow(dead_code)] // Wired to concrete adapters in #202.
pub struct PlaybackEngines<P, M, Pr, R, L, Rc> {
    pub player: P,
    pub metronome: M,
    pub practice: Pr,
    pub recording: R,
    pub lick_preview: L,
    pub recall_audition: Rc,
}

/// Deep playback runtime owning [`PlaybackState`], **Speed Ramp** state, and
/// injected adapters for all six audio engines. Executes exclusive audio-owner
/// preemption, rollback on engine start failure, parameter fan-out, **Count-In**
/// and **Speed Ramp** transitions atomically, returning a compact [`DirtyUi`]
/// bitmask.
#[allow(dead_code)] // Migrated into UI drawers in #202.
pub struct PlaybackRuntime<P, M, Pr, R, L, Rc> {
    state: PlaybackState,
    speed_ramp: SpeedRampState,
    engines: PlaybackEngines<P, M, Pr, R, L, Rc>,
}

#[allow(dead_code)] // Migrated into UI drawers in #202.
impl<P, M, Pr, R, L, Rc> PlaybackRuntime<P, M, Pr, R, L, Rc>
where
    P: PlayModePlayerAdapter,
    M: MetronomeAdapter,
    Pr: PracticeRecordingAdapter,
    R: RecordingSessionAdapter,
    L: LickPreviewAdapter,
    Rc: RecallAuditionAdapter,
{
    pub fn new(engines: PlaybackEngines<P, M, Pr, R, L, Rc>) -> Self {
        Self::with_prefs(engines, false, false)
    }

    pub fn with_prefs(
        engines: PlaybackEngines<P, M, Pr, R, L, Rc>,
        loop_count_in: bool,
        loop_silent_count_in: bool,
    ) -> Self {
        Self {
            state: PlaybackState {
                loop_count_in,
                loop_silent_count_in,
                ..PlaybackState::default()
            },
            speed_ramp: SpeedRampState::default(),
            engines,
        }
    }

    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    pub fn speed_ramp(&self) -> &SpeedRampState {
        &self.speed_ramp
    }

    pub fn engines(&self) -> &PlaybackEngines<P, M, Pr, R, L, Rc> {
        &self.engines
    }

    pub fn engines_mut(&mut self) -> &mut PlaybackEngines<P, M, Pr, R, L, Rc> {
        &mut self.engines
    }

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
                self.engines.recording.set_live_metronome(enabled);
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
            PlaybackIntent::UpdateCountInPosition { pos_s, loop_range } => {
                self.state.position_s = pos_s;
                if let Some(range) = loop_range {
                    self.state.loop_range = Some(range);
                    self.state.last_loop_check_pos = Some(range.0);
                }
            }
            PlaybackIntent::StartPracticeCapture { bias_ready } => {
                return self.handle_start_practice_capture(bias_ready);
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
            PlaybackIntent::StopPracticeReview { resume_mpv } => {
                self.handle_stop_practice_review(resume_mpv, &mut outcome);
            }
            PlaybackIntent::PracticeReviewEnded => {
                if self.state.owner.is_practice_reviewing() {
                    self.state.owner = AudioOwner::Idle;
                    self.engines.metronome.sync_playback(false, false);
                    outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
                }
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
            PlaybackIntent::StartRecordingPreview { has_layout } => {
                return self.handle_start_recording_preview(has_layout);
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
                has_layout,
                has_loop,
            } => {
                return self.handle_start_recording_capture(has_layout, has_loop);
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
            PlaybackIntent::StartLickPreview => {
                return self.handle_start_lick_preview();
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
            PlaybackIntent::StartRecallAudition => {
                return self.handle_start_recall_audition();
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

    fn cancel_count_in(&mut self, outcome: &mut RuntimeOutcome) -> Option<LoopCountInMode> {
        let AudioOwner::LoopCountIn { mode } = self.state.owner else {
            return None;
        };
        self.state.owner = AudioOwner::Idle;
        self.state.last_loop_check_pos = None;
        self.engines.metronome.cancel_loop_count_in();
        if mode == LoopCountInMode::Silent {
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
                self.engines.practice.stop_capture();
                outcome.dirty.insert(DirtyUi::PRACTICE);
            }
            AudioOwner::PracticeReview { .. } => {
                self.state.owner = AudioOwner::Idle;
                self.engines.practice.stop_review();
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

    fn handle_start_lick_preview(&mut self) -> RuntimeOutcome {
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        if let Err(err) = self.engines.lick_preview.start_preview() {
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

    fn handle_start_recall_audition(&mut self) -> RuntimeOutcome {
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        if let Err(err) = self.engines.recall_audition.start_audition() {
            return self
                .rollback_to_idle(outcome.dirty | DirtyUi::RECALL | DirtyUi::TRANSPORT, err);
        }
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
            self.engines.practice.set_mix(mix_mode);
            outcome.dirty.insert(DirtyUi::PRACTICE);
        }
        if self.state.rec_drawer_open {
            self.engines.recording.set_live_mix(mix_mode);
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
        self.engines.recording.set_live_volume(clamped);
        if self.state.owner.is_practice_capturing() || self.state.owner.is_practice_reviewing() {
            self.engines.practice.set_volume(clamped);
        }
        outcome.dirty.insert(DirtyUi::TRANSPORT);
    }

    fn handle_toggle_mute(&mut self, outcome: &mut RuntimeOutcome) {
        let muted = !self.state.muted;
        self.state.muted = muted;
        self.engines.player.set_mute(muted);
        self.engines.recording.set_live_mute(muted);
        if self.state.owner.is_practice_capturing() || self.state.owner.is_practice_reviewing() {
            self.engines.practice.set_mute(muted);
        }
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
                    let preview_out = self.handle_start_recording_preview(true);
                    outcome.dirty |= preview_out.dirty;
                    outcome.rejected_reason = preview_out.rejected_reason;
                    outcome.error = preview_out.error;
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
            self.start_loop_count_in(la, outcome);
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
            if let Err(err) = self.engines.player.play() {
                let rolled = self
                    .rollback_to_idle(outcome.dirty | DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM, err);
                *outcome = rolled;
                return;
            }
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
        self.engines.player.seek(clamped);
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
                self.engines.player.set_ab_loop(la, lb, seek_to_start);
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
                    self.engines.player.seek(selected.start_s);
                }
            } else {
                self.engines
                    .player
                    .set_ab_loop(selected.start_s, selected.end_s, seek_to_start);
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

    fn start_loop_count_in(&mut self, loop_start_s: f64, outcome: &mut RuntimeOutcome) {
        let mode = if self.state.loop_silent_count_in {
            LoopCountInMode::Silent
        } else {
            LoopCountInMode::PreRoll
        };
        self.engines.player.clear_ab_loop(false);
        if let Err(err) = self
            .engines
            .metronome
            .start_loop_count_in(loop_start_s, self.state.loop_silent_count_in)
        {
            let rolled = self.rollback_to_idle(
                outcome.dirty | DirtyUi::LOOP | DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM,
                err,
            );
            *outcome = rolled;
            return;
        }
        self.state.last_loop_check_pos = Some(loop_start_s);
        self.state.owner = AudioOwner::LoopCountIn { mode };
        self.state.playing = true;
        if mode == LoopCountInMode::Silent {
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
            self.start_loop_count_in(found.start_s, &mut outcome);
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
            self.start_loop_count_in(start_s, outcome);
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
            if let Some(LoopCountInMode::Silent) = self.cancel_count_in(outcome) {
                if let Err(err) = self.engines.player.play() {
                    let rolled = self.rollback_to_idle(
                        outcome.dirty | DirtyUi::LOOP | DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM,
                        err,
                    );
                    *outcome = rolled;
                    return;
                }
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

    fn handle_start_practice_capture(&mut self, bias_ready: bool) -> RuntimeOutcome {
        if self.state.song_slug.is_none() {
            return RuntimeOutcome::reject(RejectReason::NoSongLoaded);
        }
        if !bias_ready {
            return RuntimeOutcome::reject(RejectReason::BiasUnavailable);
        }
        if self.state.owner.is_recording_active() {
            return RuntimeOutcome::reject(RejectReason::RecordingBusy);
        }
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        let speed = effective_speed(self.state.loop_enabled, self.state.loop_speed);
        if let Err(err) = self.engines.practice.start_capture(
            &self.state.mix_mode,
            speed,
            self.state.transpose,
            self.state.loop_silent_count_in,
        ) {
            return self
                .rollback_to_idle(outcome.dirty | DirtyUi::PRACTICE | DirtyUi::TRANSPORT, err);
        }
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
        self.engines.practice.stop_capture();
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
        if let Err(err) = self.engines.practice.start_review(&self.state.mix_mode) {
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
        self.engines.practice.set_review_paused(next_paused);
        outcome.dirty |= DirtyUi::PRACTICE | DirtyUi::TRANSPORT;
    }

    fn handle_stop_practice_review(&mut self, resume_mpv: bool, outcome: &mut RuntimeOutcome) {
        if !self.state.owner.is_practice_reviewing() {
            return;
        }
        self.state.owner = AudioOwner::Idle;
        self.engines.practice.stop_review();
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

    fn handle_start_recording_preview(&mut self, has_layout: bool) -> RuntimeOutcome {
        if self.state.owner == AudioOwner::RecordingCapture {
            return RuntimeOutcome::reject(RejectReason::RecordingBusy);
        }
        if !has_layout {
            return RuntimeOutcome::reject(RejectReason::NoRecordingLayout);
        }
        let mut outcome = RuntimeOutcome::default();
        self.preempt_for_exclusive_engine(&mut outcome);
        if let Err(err) = self.engines.recording.start_preview() {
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
        if let Err(err) = self.engines.recording.start_capture() {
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
        if slug_changed {
            self.engines.practice.clear_passes();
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
            self.engines.practice.clear_passes();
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
        self.engines.player.pause_at(clamped_pos);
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
        self.engines.player.set_ab_loop(lo, hi, seek);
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
            if mode == LoopCountInMode::PreRoll {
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
                self.start_loop_count_in(la, outcome);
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
mod tests {
    use super::*;

    fn sample_song(slug: &str) -> SongSnapshot {
        SongSnapshot {
            slug: slug.to_string(),
            duration_s: 180.0,
            available_mixes: vec![
                "full".to_string(),
                "no_bass".to_string(),
                "no_guitar".to_string(),
                "bass".to_string(),
            ],
            scene_marker_times: vec![10.0, 40.0, 90.0],
            loops: vec![
                LoopSpec {
                    id: "l1".to_string(),
                    start_s: 20.0,
                    end_s: 30.0,
                },
                LoopSpec {
                    id: "l2".to_string(),
                    start_s: 50.0,
                    end_s: 60.0,
                },
            ],
        }
    }

    fn loaded_coord() -> PlaybackCoordinator {
        let mut c = PlaybackCoordinator::new();
        let _ = c.handle(PlaybackIntent::SwitchSong {
            song: sample_song("pneuma"),
        });
        c
    }

    fn pos_of(effects: &[PlaybackEffect], pred: impl Fn(&PlaybackEffect) -> bool) -> Option<usize> {
        effects.iter().position(pred)
    }

    #[test]
    fn audio_mix_button_and_cycle_emit_identical_updates_for_practice_review_and_recording_preview()
    {
        // Practice Recording review parity: SetAudioMix vs CycleAudioMix
        let mut by_btn = loaded_coord();
        let _ = by_btn.handle(PlaybackIntent::StartPracticeReview {
            has_selected_pass: true,
        });
        assert_eq!(
            by_btn.state().owner,
            AudioOwner::PracticeReview { paused: false }
        );
        let p_btn = by_btn.handle(PlaybackIntent::SetAudioMix {
            mix_mode: "no_bass".to_string(),
        });

        let mut by_cycle = loaded_coord();
        let _ = by_cycle.handle(PlaybackIntent::StartPracticeReview {
            has_selected_pass: true,
        });
        let p_cycle = by_cycle.handle(PlaybackIntent::CycleAudioMix { delta: 1 });

        assert_eq!(p_btn, p_cycle);
        assert!(p_btn.effects.contains(&PlaybackEffect::MpvSetMix {
            mix_mode: "no_bass".to_string()
        }));
        assert!(p_btn.effects.contains(&PlaybackEffect::SetPracticeMix {
            mix_mode: "no_bass".to_string()
        }));

        // Recording Session preview parity: SetAudioMix vs CycleAudioMix
        let mut rec_btn = loaded_coord();
        let _ = rec_btn.handle(PlaybackIntent::OpenRecordingDrawer);
        let _ = rec_btn.handle(PlaybackIntent::StartRecordingPreview { has_layout: true });
        let rp_btn = rec_btn.handle(PlaybackIntent::SetAudioMix {
            mix_mode: "no_bass".to_string(),
        });

        let mut rec_cycle = loaded_coord();
        let _ = rec_cycle.handle(PlaybackIntent::OpenRecordingDrawer);
        let _ = rec_cycle.handle(PlaybackIntent::StartRecordingPreview { has_layout: true });
        let rp_cycle = rec_cycle.handle(PlaybackIntent::CycleAudioMix { delta: 1 });

        assert_eq!(rp_btn, rp_cycle);
        assert!(rp_btn.effects.contains(&PlaybackEffect::MpvSetMix {
            mix_mode: "no_bass".to_string()
        }));
        assert!(rp_btn.effects.contains(&PlaybackEffect::SetRecLiveMix {
            mix_mode: "no_bass".to_string()
        }));
    }

    #[test]
    fn loop_speed_slider_step_and_reset_are_equally_locked_during_wet_capture() {
        let mut c = loaded_coord();
        let _ = c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        let _ = c.handle(PlaybackIntent::SetLoopSpeed {
            speed: 0.75,
            source: SpeedChangeSource::Slider,
        });
        assert_eq!(c.state().loop_speed, 0.75);

        let cap = c.handle(PlaybackIntent::StartPracticeCapture { bias_ready: true });
        assert_eq!(c.state().owner, AudioOwner::PracticeCapture);
        assert_eq!(c.state().locked_speed, Some(0.75));
        assert!(cap.effects.contains(&PlaybackEffect::StartPracticeCapture {
            mix_mode: "full".to_string(),
            locked_speed: 0.75,
            transpose: 0,
            silent_count_in: false,
        }));

        for (speed, source) in [
            (1.25, SpeedChangeSource::Slider),
            (0.80, SpeedChangeSource::StepButton),
            (1.00, SpeedChangeSource::Reset),
        ] {
            let p = c.handle(PlaybackIntent::SetLoopSpeed { speed, source });
            assert_eq!(
                p.rejected_reason,
                Some(RejectReason::SpeedLockedDuringCapture)
            );
            assert!(p.speed_locked);
            assert!(p.effects.is_empty());
            assert_eq!(c.state().loop_speed, 0.75);
        }

        // After stopping capture, speed changes apply again.
        let _ = c.handle(PlaybackIntent::StopPracticeCapture);
        assert_eq!(c.state().owner, AudioOwner::Idle);
        let p = c.handle(PlaybackIntent::SetLoopSpeed {
            speed: 0.90,
            source: SpeedChangeSource::Slider,
        });
        assert_eq!(p.rejected_reason, None);
        assert_eq!(c.state().loop_speed, 0.90);
        assert!(
            p.effects
                .contains(&PlaybackEffect::MpvSetSpeed { speed: 0.90 })
        );
    }

    #[test]
    fn volume_and_mute_fan_out_to_all_active_engines() {
        let mut c = loaded_coord();
        let _ = c.handle(PlaybackIntent::StartPracticeReview {
            has_selected_pass: true,
        });

        let pv = c.handle(PlaybackIntent::SetVolume { volume: 64.0 });
        assert_eq!(c.state().volume, 64.0);
        assert!(
            pv.effects
                .contains(&PlaybackEffect::MpvSetVolume { volume: 64.0 })
        );
        assert!(
            pv.effects
                .contains(&PlaybackEffect::SetRecLiveVolume { volume: 64.0 })
        );
        assert!(
            pv.effects
                .contains(&PlaybackEffect::SetPracticeVolume { volume: 64.0 })
        );

        let pm = c.handle(PlaybackIntent::ToggleMute);
        assert!(c.state().muted);
        assert!(
            pm.effects
                .contains(&PlaybackEffect::MpvSetMute { muted: true })
        );
        assert!(
            pm.effects
                .contains(&PlaybackEffect::SetRecLiveMute { muted: true })
        );
        assert!(
            pm.effects
                .contains(&PlaybackEffect::SetPracticeMute { muted: true })
        );

        // Out-of-range volume clamps to 0..=100.
        let _ = c.handle(PlaybackIntent::SetVolume { volume: 150.0 });
        assert_eq!(c.state().volume, 100.0);
        let _ = c.handle(PlaybackIntent::SetVolume { volume: -20.0 });
        assert_eq!(c.state().volume, 0.0);
    }

    #[test]
    fn starting_practice_or_recording_cancels_count_in_clears_wrap_suppresses_metronome_and_pauses_mpv()
     {
        let cases: [(&str, PlaybackIntent, AudioOwner); 4] = [
            (
                "practice_capture",
                PlaybackIntent::StartPracticeCapture { bias_ready: true },
                AudioOwner::PracticeCapture,
            ),
            (
                "practice_review",
                PlaybackIntent::StartPracticeReview {
                    has_selected_pass: true,
                },
                AudioOwner::PracticeReview { paused: false },
            ),
            (
                "recording_preview",
                PlaybackIntent::StartRecordingPreview { has_layout: true },
                AudioOwner::RecordingPreview,
            ),
            (
                "recording_capture",
                PlaybackIntent::StartRecordingCapture {
                    has_layout: true,
                    has_loop: true,
                },
                AudioOwner::RecordingCapture,
            ),
        ];

        for (label, intent, expected_owner) in cases {
            let mut c = loaded_coord();
            let _ = c.handle(PlaybackIntent::SelectLoop {
                loop_id: "l1".to_string(),
            });
            let _ = c.handle(PlaybackIntent::ToggleCountIn);
            let _ = c.handle(PlaybackIntent::TogglePlay {
                practice_popover_open: false,
            });
            assert!(
                c.state().owner.is_count_in_active(),
                "{label}: expected active Count-In before hand-off"
            );

            let p = c.handle(intent);
            assert_eq!(c.state().owner, expected_owner, "{label}: wrong owner");
            assert_eq!(
                c.state().last_loop_check_pos,
                None,
                "{label}: wrap state must be cleared"
            );
            assert!(!c.state().playing, "{label}: mpv playing must be false");

            let cancel_i = pos_of(&p.effects, |e| *e == PlaybackEffect::CancelLoopCountIn)
                .unwrap_or_else(|| panic!("{label}: missing CancelLoopCountIn"));
            let metro_i = pos_of(&p.effects, |e| {
                *e == PlaybackEffect::SyncPlayMetronome {
                    mpv_playing: false,
                    suppressed: true,
                }
            })
            .unwrap_or_else(|| panic!("{label}: missing suppressed SyncPlayMetronome"));
            let pause_i = pos_of(&p.effects, |e| *e == PlaybackEffect::MpvPause)
                .unwrap_or_else(|| panic!("{label}: missing MpvPause"));
            let start_i = pos_of(&p.effects, |e| {
                matches!(
                    e,
                    PlaybackEffect::StartPracticeCapture { .. }
                        | PlaybackEffect::StartPracticeReview { .. }
                        | PlaybackEffect::StartRecordingPreview
                        | PlaybackEffect::StartRecordingCapture
                )
            })
            .unwrap_or_else(|| panic!("{label}: missing engine start effect"));

            assert!(cancel_i < start_i, "{label}: cancel must precede start");
            assert!(
                metro_i < start_i,
                "{label}: suppress metro must precede start"
            );
            assert!(pause_i < start_i, "{label}: pause mpv must precede start");
        }
    }

    #[test]
    fn opening_recording_drawer_tears_down_practice_in_order() {
        for (start_intent, stop_effect) in [
            (
                PlaybackIntent::StartPracticeCapture { bias_ready: true },
                PlaybackEffect::StopPracticeCapture,
            ),
            (
                PlaybackIntent::StartPracticeReview {
                    has_selected_pass: true,
                },
                PlaybackEffect::StopPracticeReview,
            ),
        ] {
            let mut c = loaded_coord();
            let _ = c.handle(start_intent);
            let p = c.handle(PlaybackIntent::OpenRecordingDrawer);
            assert!(c.state().rec_drawer_open);
            assert_eq!(c.state().owner, AudioOwner::Idle);
            let stop_i = pos_of(&p.effects, |e| *e == stop_effect)
                .expect("expected practice stop on drawer open");
            let rec_ui_i = pos_of(&p.effects, |e| *e == PlaybackEffect::RefreshRecordingUi)
                .expect("expected recording UI refresh");
            assert!(stop_i < rec_ui_i);
        }
    }

    #[test]
    fn switch_song_and_shutdown_emit_full_teardown_and_reset_transient_state() {
        let mut c = loaded_coord();
        let _ = c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        let _ = c.handle(PlaybackIntent::StartPracticeCapture { bias_ready: true });

        let sw = c.handle(PlaybackIntent::SwitchSong {
            song: sample_song("schism"),
        });
        assert!(sw.effects.contains(&PlaybackEffect::StopPracticeCapture));
        assert!(sw.effects.contains(&PlaybackEffect::ClearPracticePasses));
        assert!(sw.effects.contains(&PlaybackEffect::MpvPause));
        assert_eq!(c.state().song_slug.as_deref(), Some("schism"));
        assert_eq!(c.state().owner, AudioOwner::Idle);
        assert_eq!(c.state().selected_loop_id, None);
        assert_eq!(c.state().locked_speed, None);
        assert_eq!(c.state().last_loop_check_pos, None);
        assert!(!c.state().loop_enabled);

        let _ = c.handle(PlaybackIntent::OpenRecordingDrawer);
        let _ = c.handle(PlaybackIntent::StartRecordingCapture {
            has_layout: true,
            has_loop: true,
        });
        let sd = c.handle(PlaybackIntent::Shutdown);
        assert!(sd.effects.contains(&PlaybackEffect::StopRecordingCapture));
        assert!(sd.effects.contains(&PlaybackEffect::MpvPause));
        assert_eq!(c.state().owner, AudioOwner::Idle);
        assert!(!c.state().rec_drawer_open);
        assert!(!c.state().playing);
    }

    #[test]
    fn loop_wrap_ticks_with_count_in_and_silent_count_in_never_double_trigger_after_seek() {
        for silent in [false, true] {
            let mut c = loaded_coord();
            let _ = c.handle(PlaybackIntent::SelectLoop {
                loop_id: "l1".to_string(), // 20.0..=30.0
            });
            let _ = c.handle(PlaybackIntent::ToggleCountIn);
            if silent {
                let _ = c.handle(PlaybackIntent::ToggleSilentCountIn);
            }
            let _ = c.handle(PlaybackIntent::TogglePlay {
                practice_popover_open: false,
            });
            assert_eq!(
                c.state().owner,
                AudioOwner::LoopCountIn {
                    mode: if silent {
                        LoopCountInMode::Silent
                    } else {
                        LoopCountInMode::PreRoll
                    }
                }
            );

            // Count-In completes into Mpv playback at loop start.
            let _ = c.handle(PlaybackIntent::CountInFinished {
                pos_s: 20.0,
                playing: true,
            });
            assert_eq!(c.state().owner, AudioOwner::Mpv);

            // Normal tick inside loop arms last_loop_check_pos without wrapping.
            let t1 = c.handle(PlaybackIntent::PollTick {
                pos_s: 25.0,
                extrapolated_pos_s: 25.0,
                duration_s: 180.0,
                mpv_playing: true,
            });
            assert!(
                !t1.effects
                    .iter()
                    .any(|e| matches!(e, PlaybackEffect::StartLoopCountIn { .. }))
            );

            // Tick crossing loop end triggers Count-In exactly once.
            let t2 = c.handle(PlaybackIntent::PollTick {
                pos_s: 29.97,
                extrapolated_pos_s: 29.99,
                duration_s: 180.0,
                mpv_playing: true,
            });
            assert!(t2.effects.contains(&PlaybackEffect::StartLoopCountIn {
                loop_start_s: 20.0,
                silent,
            }));

            // Subsequent poll ticks while Count-In is active do NOT double-trigger.
            let t3 = c.handle(PlaybackIntent::PollTick {
                pos_s: 30.02,
                extrapolated_pos_s: 30.05,
                duration_s: 180.0,
                mpv_playing: true,
            });
            assert!(
                !t3.effects
                    .iter()
                    .any(|e| matches!(e, PlaybackEffect::StartLoopCountIn { .. }))
            );

            // Seeking past loop end cancels Count-In and clears wrap state so next
            // poll tick does not spuriously wrap.
            let sk = c.handle(PlaybackIntent::SeekTo { target_s: 35.0 });
            assert!(sk.effects.contains(&PlaybackEffect::CancelLoopCountIn));
            assert_eq!(c.state().last_loop_check_pos, None);

            let t4 = c.handle(PlaybackIntent::PollTick {
                pos_s: 35.1,
                extrapolated_pos_s: 35.1,
                duration_s: 180.0,
                mpv_playing: true,
            });
            assert!(
                !t4.effects
                    .iter()
                    .any(|e| matches!(e, PlaybackEffect::StartLoopCountIn { .. }))
            );
        }
    }

    #[test]
    fn toggle_play_seek_jump_marker_and_loop_management_follow_existing_semantics() {
        let mut c = loaded_coord();

        // JumpSceneMarker forward/backward across [10.0, 40.0, 90.0].
        let j1 = c.handle(PlaybackIntent::JumpSceneMarker { delta: 1 });
        assert!(
            j1.effects
                .contains(&PlaybackEffect::MpvSeek { pos_s: 10.0 })
        );
        let j2 = c.handle(PlaybackIntent::JumpSceneMarker { delta: 1 });
        assert!(
            j2.effects
                .contains(&PlaybackEffect::MpvSeek { pos_s: 40.0 })
        );
        let j_back = c.handle(PlaybackIntent::JumpSceneMarker { delta: -1 });
        assert!(
            j_back
                .effects
                .contains(&PlaybackEffect::MpvSeek { pos_s: 10.0 })
        );

        // TogglePlay during PracticeReview with popover open pauses review;
        // with popover closed stops review and resumes mpv.
        let _ = c.handle(PlaybackIntent::StartPracticeReview {
            has_selected_pass: true,
        });
        let pause_p = c.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: true,
        });
        assert_eq!(c.state().owner, AudioOwner::PracticeReview { paused: true });
        assert!(
            pause_p
                .effects
                .contains(&PlaybackEffect::PausePracticeReview)
        );

        let resume_mpv = c.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(c.state().owner, AudioOwner::Mpv);
        assert!(
            resume_mpv
                .effects
                .contains(&PlaybackEffect::StopPracticeReview)
        );
        assert!(resume_mpv.effects.contains(&PlaybackEffect::MpvPlay));

        // AddLoop & NudgeSelectedLoop update active loop range.
        let _ = c.handle(PlaybackIntent::AddLoop {
            loop_spec: LoopSpec {
                id: "l3".to_string(),
                start_s: 100.0,
                end_s: 112.0,
            },
            seek: true,
        });
        assert_eq!(c.state().selected_loop_id.as_deref(), Some("l3"));
        assert_eq!(c.state().loop_range, Some((100.0, 112.0)));
        let _ = c.handle(PlaybackIntent::NudgeSelectedLoop {
            is_start: true,
            new_start_s: 102.0,
            new_end_s: 112.0,
        });
        assert_eq!(c.state().loop_range, Some((102.0, 112.0)));
        assert_eq!(c.state().position_s, 102.0);
    }

    #[test]
    fn teardown_practice_and_recording_via_start_lick_preview_and_recall_audition() {
        let mut c = loaded_coord();
        let _ = c.handle(PlaybackIntent::StartLickPreview);
        assert_eq!(c.state().owner, AudioOwner::LickPreview);
        assert!(c.state().owner.suppresses_play_metronome());

        // Starting Recall audition stops Lick preview and switches owner.
        let p_recall = c.handle(PlaybackIntent::StartRecallAudition);
        assert_eq!(c.state().owner, AudioOwner::RecallAudition);
        assert!(p_recall.effects.contains(&PlaybackEffect::StopLickPreview));
        assert!(p_recall.effects.contains(&PlaybackEffect::MpvPause));
        assert!(
            p_recall
                .effects
                .contains(&PlaybackEffect::SyncPlayMetronome {
                    mpv_playing: false,
                    suppressed: true,
                })
        );

        // Starting Lick preview stops Recall audition.
        let p_lick = c.handle(PlaybackIntent::StartLickPreview);
        assert_eq!(c.state().owner, AudioOwner::LickPreview);
        assert!(p_lick.effects.contains(&PlaybackEffect::StopRecallAudition));

        // Entering Lick mode stops active Lick preview or Recall audition.
        let p_enter_from_lick = c.handle(PlaybackIntent::EnterLickMode {
            lick_id: "lick-a".to_string(),
            duration_s: 5.0,
        });
        assert!(
            p_enter_from_lick
                .effects
                .contains(&PlaybackEffect::StopLickPreview)
        );
        let _ = c.handle(PlaybackIntent::StartRecallAudition);
        let p_enter_from_recall = c.handle(PlaybackIntent::EnterLickMode {
            lick_id: "lick-b".to_string(),
            duration_s: 5.0,
        });
        assert!(
            p_enter_from_recall
                .effects
                .contains(&PlaybackEffect::StopRecallAudition)
        );

        // Ending Lick preview returns owner to Idle cleanly.
        let _ = c.handle(PlaybackIntent::StartLickPreview);
        let p_end = c.handle(PlaybackIntent::LickPreviewEnded);
        assert_eq!(c.state().owner, AudioOwner::Idle);
        assert!(p_end.effects.contains(&PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: false,
        }));
    }

    #[test]
    fn exhaustive_eight_owner_arbitration_matrix() {
        #[derive(Clone, Copy)]
        enum OwnerKind {
            Mpv,
            CountIn,
            PracticeCapture,
            PracticeReview,
            RecordingPreview,
            RecordingCapture,
            LickPreview,
            RecallAudition,
        }

        let all = [
            OwnerKind::Mpv,
            OwnerKind::CountIn,
            OwnerKind::PracticeCapture,
            OwnerKind::PracticeReview,
            OwnerKind::RecordingPreview,
            OwnerKind::RecordingCapture,
            OwnerKind::LickPreview,
            OwnerKind::RecallAudition,
        ];

        let start = |c: &mut PlaybackCoordinator, kind: OwnerKind| -> PlaybackPlan {
            match kind {
                OwnerKind::Mpv => c.handle(PlaybackIntent::TogglePlay {
                    practice_popover_open: false,
                }),
                OwnerKind::CountIn => {
                    let _ = c.handle(PlaybackIntent::SelectLoop {
                        loop_id: "l1".to_string(),
                    });
                    let _ = c.handle(PlaybackIntent::ToggleCountIn);
                    c.handle(PlaybackIntent::TogglePlay {
                        practice_popover_open: false,
                    })
                }
                OwnerKind::PracticeCapture => {
                    c.handle(PlaybackIntent::StartPracticeCapture { bias_ready: true })
                }
                OwnerKind::PracticeReview => c.handle(PlaybackIntent::StartPracticeReview {
                    has_selected_pass: true,
                }),
                OwnerKind::RecordingPreview => {
                    c.handle(PlaybackIntent::StartRecordingPreview { has_layout: true })
                }
                OwnerKind::RecordingCapture => c.handle(PlaybackIntent::StartRecordingCapture {
                    has_layout: true,
                    has_loop: true,
                }),
                OwnerKind::LickPreview => c.handle(PlaybackIntent::StartLickPreview),
                OwnerKind::RecallAudition => c.handle(PlaybackIntent::StartRecallAudition),
            }
        };

        let expected_owner = |kind: OwnerKind| match kind {
            OwnerKind::Mpv => AudioOwner::Mpv,
            OwnerKind::CountIn => AudioOwner::LoopCountIn {
                mode: LoopCountInMode::PreRoll,
            },
            OwnerKind::PracticeCapture => AudioOwner::PracticeCapture,
            OwnerKind::PracticeReview => AudioOwner::PracticeReview { paused: false },
            OwnerKind::RecordingPreview => AudioOwner::RecordingPreview,
            OwnerKind::RecordingCapture => AudioOwner::RecordingCapture,
            OwnerKind::LickPreview => AudioOwner::LickPreview,
            OwnerKind::RecallAudition => AudioOwner::RecallAudition,
        };

        for from in all {
            for to in all {
                // Skip TogglePlay when already playing Mpv/CountIn/Practice/Recording since
                // TogglePlay acts as a stop/toggle button for those active owners.
                if matches!(to, OwnerKind::Mpv | OwnerKind::CountIn)
                    && matches!(
                        from,
                        OwnerKind::Mpv
                            | OwnerKind::CountIn
                            | OwnerKind::PracticeCapture
                            | OwnerKind::RecordingCapture
                    )
                {
                    continue;
                }
                // PracticeReview cannot start while PracticeCapture holds speed lock.
                if matches!(to, OwnerKind::PracticeReview)
                    && matches!(from, OwnerKind::PracticeCapture)
                {
                    continue;
                }
                // PracticeCapture/Review reject while RecordingCapture/Preview is active.
                if matches!(to, OwnerKind::PracticeCapture | OwnerKind::PracticeReview)
                    && matches!(
                        from,
                        OwnerKind::RecordingPreview | OwnerKind::RecordingCapture
                    )
                {
                    continue;
                }
                // RecordingPreview rejects while RecordingCapture is active.
                if matches!(to, OwnerKind::RecordingPreview)
                    && matches!(from, OwnerKind::RecordingCapture)
                {
                    continue;
                }

                let mut c = loaded_coord();
                let _ = start(&mut c, from);
                assert_eq!(c.state().owner, expected_owner(from));

                let plan = start(&mut c, to);
                assert_eq!(
                    c.state().owner,
                    expected_owner(to),
                    "owner mismatch after transition"
                );
                match from {
                    OwnerKind::LickPreview => {
                        if !matches!(to, OwnerKind::LickPreview) {
                            assert!(plan.effects.contains(&PlaybackEffect::StopLickPreview));
                        }
                    }
                    OwnerKind::RecallAudition => {
                        if !matches!(to, OwnerKind::RecallAudition) {
                            assert!(plan.effects.contains(&PlaybackEffect::StopRecallAudition));
                        }
                    }
                    OwnerKind::PracticeCapture => {
                        if !matches!(to, OwnerKind::PracticeCapture) {
                            assert!(plan.effects.contains(&PlaybackEffect::StopPracticeCapture));
                        }
                    }
                    OwnerKind::PracticeReview => {
                        if !matches!(to, OwnerKind::PracticeReview) {
                            assert!(plan.effects.contains(&PlaybackEffect::StopPracticeReview));
                        }
                    }
                    OwnerKind::RecordingPreview => {
                        if !matches!(to, OwnerKind::RecordingPreview) {
                            assert!(plan.effects.contains(&PlaybackEffect::StopRecordingPreview));
                        }
                    }
                    OwnerKind::RecordingCapture => {
                        if !matches!(to, OwnerKind::RecordingCapture) {
                            assert!(plan.effects.contains(&PlaybackEffect::StopRecordingCapture));
                        }
                    }
                    OwnerKind::Mpv => {
                        if !matches!(to, OwnerKind::Mpv | OwnerKind::CountIn) {
                            assert!(plan.effects.contains(&PlaybackEffect::MpvPause));
                        }
                    }
                    OwnerKind::CountIn => {
                        if !matches!(to, OwnerKind::CountIn) {
                            assert!(plan.effects.contains(&PlaybackEffect::CancelLoopCountIn));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn delete_loop_and_sync_loops_update_bounds_and_cancel_count_in_when_selected_removed() {
        let mut c = loaded_coord();
        let _ = c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        let _ = c.handle(PlaybackIntent::ToggleCountIn);
        let _ = c.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert!(c.state().owner.is_count_in_active());

        // Deleting an unselected loop keeps selection and Count-In intact.
        let _ = c.handle(PlaybackIntent::DeleteLoop {
            loop_id: "l2".to_string(),
        });
        assert_eq!(c.state().selected_loop_id.as_deref(), Some("l1"));
        assert!(c.state().owner.is_count_in_active());

        // SyncLoops shifts bounds after Sync Anchor adjustment.
        let sync = c.handle(PlaybackIntent::SyncLoops {
            loops: vec![LoopSpec {
                id: "l1".to_string(),
                start_s: 22.5,
                end_s: 32.5,
            }],
            seek_to_start: false,
        });
        assert_eq!(c.state().loop_range, Some((22.5, 32.5)));
        assert!(sync.effects.contains(&PlaybackEffect::RefreshLoopUi));

        // Deleting selected loop cancels Count-In, clears range, and clears A-B loop.
        let del = c.handle(PlaybackIntent::DeleteLoop {
            loop_id: "l1".to_string(),
        });
        assert_eq!(c.state().selected_loop_id, None);
        assert!(!c.state().loop_enabled);
        assert_eq!(c.state().loop_range, None);
        assert_eq!(c.state().owner, AudioOwner::Idle);
        assert!(del.effects.contains(&PlaybackEffect::CancelLoopCountIn));
        assert!(del.effects.contains(&PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: false
        }));
    }

    #[test]
    fn selecting_active_loop_again_deselects_and_disables_looper() {
        let mut c = loaded_coord();
        let _ = c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        assert!(c.state().loop_enabled);
        assert_eq!(c.state().selected_loop_id.as_deref(), Some("l1"));
        assert_eq!(c.state().loop_range, Some((20.0, 30.0)));

        let _ = c.handle(PlaybackIntent::SetLoopSpeed {
            speed: 0.75,
            source: SpeedChangeSource::Slider,
        });
        assert_eq!(c.state().loop_speed, 0.75);

        let off = c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        assert!(!c.state().loop_enabled);
        assert_eq!(c.state().selected_loop_id, None);
        assert_eq!(c.state().loop_range, None);
        assert!(off.effects.contains(&PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: false
        }));
        assert!(
            off.effects
                .contains(&PlaybackEffect::MpvSetSpeed { speed: 1.0 })
        );

        let _ = c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l2".to_string(),
        });
        assert!(c.state().loop_enabled);
        assert_eq!(c.state().selected_loop_id.as_deref(), Some("l2"));
    }

    #[test]
    fn space_arbitration_during_loop_count_in_cancels_and_pauses_mpv() {
        let mut c = PlaybackCoordinator::new();
        c.handle(PlaybackIntent::SwitchSong {
            song: sample_song("song-a"),
        });
        c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        c.handle(PlaybackIntent::ToggleCountIn);
        c.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert!(c.state().owner.is_count_in_active());

        let stop = c.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(c.state().owner, AudioOwner::Idle);
        assert!(!c.state().playing);
        assert!(stop.effects.contains(&PlaybackEffect::CancelLoopCountIn));
        assert!(stop.effects.contains(&PlaybackEffect::MpvPause));
        assert!(stop.effects.contains(&PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: false,
        }));
    }

    #[test]
    fn recording_drawer_open_cancels_count_in_and_close_stops_active_rec_engine() {
        let mut c = PlaybackCoordinator::new();
        c.handle(PlaybackIntent::SwitchSong {
            song: sample_song("song-a"),
        });
        c.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        c.handle(PlaybackIntent::ToggleCountIn);
        c.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert!(c.state().owner.is_count_in_active());

        let open = c.handle(PlaybackIntent::OpenRecordingDrawer);
        assert!(c.state().rec_drawer_open);
        assert_eq!(c.state().owner, AudioOwner::Idle);
        assert!(open.effects.contains(&PlaybackEffect::CancelLoopCountIn));
        assert!(open.effects.contains(&PlaybackEffect::MpvPause));

        let cap = c.handle(PlaybackIntent::StartRecordingCapture {
            has_layout: true,
            has_loop: true,
        });
        assert_eq!(c.state().owner, AudioOwner::RecordingCapture);
        assert!(cap.effects.contains(&PlaybackEffect::SyncPlayMetronome {
            mpv_playing: false,
            suppressed: true,
        }));

        let close = c.handle(PlaybackIntent::CloseRecordingDrawer);
        assert!(!c.state().rec_drawer_open);
        assert_eq!(c.state().owner, AudioOwner::Idle);
        assert!(
            close
                .effects
                .contains(&PlaybackEffect::StopRecordingCapture)
        );
        assert!(
            close
                .effects
                .contains(&PlaybackEffect::CloseRecordingDrawer)
        );
    }

    #[test]
    fn switch_song_clears_practice_passes_only_when_slug_changes() {
        let mut c = PlaybackCoordinator::new();
        c.handle(PlaybackIntent::SwitchSong {
            song: sample_song("song-a"),
        });
        c.handle(PlaybackIntent::StartPracticeCapture { bias_ready: true });
        assert_eq!(c.state().owner, AudioOwner::PracticeCapture);

        let same_slug = c.handle(PlaybackIntent::SwitchSong {
            song: sample_song("song-a"),
        });
        assert!(
            same_slug
                .effects
                .contains(&PlaybackEffect::StopPracticeCapture)
        );
        assert!(
            !same_slug
                .effects
                .contains(&PlaybackEffect::ClearPracticePasses)
        );

        let new_slug = c.handle(PlaybackIntent::SwitchSong {
            song: sample_song("song-b"),
        });
        assert!(
            new_slug
                .effects
                .contains(&PlaybackEffect::ClearPracticePasses)
        );
    }

    #[test]
    fn effective_speed_is_scoped_to_loop_and_clamped() {
        assert_eq!(effective_speed(false, 0.75), 1.0);
        assert_eq!(effective_speed(false, 1.35), 1.0);
        assert_eq!(effective_speed(true, 0.75), 0.75);
        assert_eq!(effective_speed(true, 1.35), 1.35);
        assert_eq!(effective_speed(true, 0.2), SONG_MIN_SPEED);
        assert_eq!(effective_speed(true, 2.5), MAX_SPEED);
        // Mode-scoped bounds: Song mode clamps at 0.50, Lick Mode allows 0.25..=1.50 even without sub-loop.
        assert_eq!(effective_speed_in_mode(false, true, 0.25), SONG_MIN_SPEED);
        assert_eq!(effective_speed_in_mode(false, false, 0.75), 1.0);
        assert_eq!(effective_speed_in_mode(true, false, 0.25), 0.25);
        assert_eq!(effective_speed_in_mode(true, true, 1.50), 1.50);
    }

    #[test]
    fn lick_mode_speed_adjustments_apply_in_full_lick_and_ephemeral_ab_loop_without_clobbering() {
        let mut c = loaded_coord();
        let enter = c.handle(PlaybackIntent::EnterLickMode {
            lick_id: "l1".to_string(),
            duration_s: 10.0,
        });
        assert!(c.state().lick_mode);
        assert_eq!(c.state().song_slug.as_deref(), Some("lick:l1"));
        assert!(enter.effects.contains(&PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: true
        }));

        // Full-Lick repeat: Slider, StepButton, and Reset update speed and never revert to 1.0.
        for (speed, source, expected) in [
            (0.25, SpeedChangeSource::Slider, 0.25),
            (0.65, SpeedChangeSource::Slider, 0.65),
            (1.50, SpeedChangeSource::Slider, 1.50),
            (0.30, SpeedChangeSource::StepButton, 0.30),
            (1.00, SpeedChangeSource::Reset, 1.00),
            (0.40, SpeedChangeSource::Slider, 0.40),
        ] {
            let p = c.handle(PlaybackIntent::SetLoopSpeed { speed, source });
            assert_eq!(c.state().loop_speed, expected);
            assert!(
                p.effects
                    .contains(&PlaybackEffect::MpvSetSpeed { speed: expected }),
                "expected MpvSetSpeed({expected}) for {source:?}, got {:?}",
                p.effects
            );
            assert_eq!(c.state().loop_range, None);
        }

        // Entering ephemeral A–B loop preserves 0.40× speed.
        let ab = c.handle(PlaybackIntent::SetLickEphemeralLoop {
            start_s: 2.0,
            end_s: 6.0,
            seek: false,
        });
        assert_eq!(c.state().loop_range, Some((2.0, 6.0)));
        assert!(c.state().loop_enabled);
        assert!(ab.effects.contains(&PlaybackEffect::MpvSetAbLoop {
            start_s: 2.0,
            end_s: 6.0,
            seek: false
        }));
        assert!(
            ab.effects
                .contains(&PlaybackEffect::MpvSetSpeed { speed: 0.40 })
        );

        // Changing speed inside ephemeral A–B loop preserves loop_range.
        let p_mid = c.handle(PlaybackIntent::SetLoopSpeed {
            speed: 0.75,
            source: SpeedChangeSource::Slider,
        });
        assert_eq!(c.state().loop_range, Some((2.0, 6.0)));
        assert!(
            p_mid
                .effects
                .contains(&PlaybackEffect::MpvSetSpeed { speed: 0.75 })
        );

        // Clearing ephemeral A–B loop restores full-Lick repeat and preserves 0.75× speed.
        let clr = c.handle(PlaybackIntent::ClearLickEphemeralLoop);
        assert_eq!(c.state().loop_range, None);
        assert!(!c.state().loop_enabled);
        assert!(clr.effects.contains(&PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: true
        }));
        assert!(
            clr.effects
                .contains(&PlaybackEffect::MpvSetSpeed { speed: 0.75 })
        );
    }

    #[test]
    fn lick_mode_skips_song_count_in_and_auto_switch_and_exit_resyncs_song() {
        let mut c = loaded_coord();
        let _ = c.handle(PlaybackIntent::ToggleCountIn);
        assert!(c.state().loop_count_in);

        let _ = c.handle(PlaybackIntent::EnterLickMode {
            lick_id: "l2".to_string(),
            duration_s: 12.0,
        });
        let _ = c.handle(PlaybackIntent::SetLickEphemeralLoop {
            start_s: 1.0,
            end_s: 5.0,
            seek: true,
        });

        let play = c.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(c.state().owner, AudioOwner::Mpv);
        assert!(play.effects.contains(&PlaybackEffect::MpvPlay));
        assert!(
            !play
                .effects
                .iter()
                .any(|e| matches!(e, PlaybackEffect::StartLoopCountIn { .. }))
        );
        assert!(
            !play
                .effects
                .iter()
                .any(|e| matches!(e, PlaybackEffect::MaybeAutoSwitchScene { .. }))
        );

        let return_song = sample_song("pneuma");
        let exit = c.handle(PlaybackIntent::ExitLickMode {
            song: return_song.clone(),
            mix_mode: "no_bass".to_string(),
            position_s: 42.5,
        });
        assert!(!c.state().lick_mode);
        assert_eq!(c.state().song_slug.as_deref(), Some("pneuma"));
        assert_eq!(c.state().duration_s, return_song.duration_s);
        assert_eq!(c.state().available_mixes, return_song.available_mixes);
        assert_eq!(c.state().scene_marker_times, return_song.scene_marker_times);
        assert_eq!(c.state().loops, return_song.loops);
        assert_eq!(c.state().mix_mode, "no_bass");
        assert_eq!(c.state().position_s, 42.5);
        assert!(!c.state().playing);
        assert_eq!(c.state().loop_speed, DEFAULT_SPEED);
        assert!(exit.effects.contains(&PlaybackEffect::MpvClearAbLoop {
            resume_if_paused: false
        }));
        assert!(exit.effects.contains(&PlaybackEffect::MpvSetMix {
            mix_mode: "no_bass".to_string()
        }));
        assert!(
            exit.effects
                .contains(&PlaybackEffect::MpvPauseAt { pos_s: 42.5 })
        );
        assert!(
            !exit
                .effects
                .iter()
                .any(|e| matches!(e, PlaybackEffect::MaybeAutoSwitchScene { .. }))
        );
    }

    #[test]
    fn silent_count_in_invariant_holds_across_toggles() {
        let mut c = loaded_coord();
        assert!(!c.state().loop_count_in);
        assert!(!c.state().loop_silent_count_in);

        // Enabling Silent Count-In while Count-In is off turns both on.
        let _ = c.handle(PlaybackIntent::ToggleSilentCountIn);
        assert!(c.state().loop_count_in);
        assert!(c.state().loop_silent_count_in);

        // Disabling Count-In automatically clears Silent Count-In.
        let _ = c.handle(PlaybackIntent::ToggleCountIn);
        assert!(!c.state().loop_count_in);
        assert!(!c.state().loop_silent_count_in);

        // Enabling Count-In leaves Silent Count-In off; toggling Silent on/off works independently.
        let _ = c.handle(PlaybackIntent::ToggleCountIn);
        assert!(c.state().loop_count_in);
        assert!(!c.state().loop_silent_count_in);
        let _ = c.handle(PlaybackIntent::ToggleSilentCountIn);
        assert!(c.state().loop_count_in);
        assert!(c.state().loop_silent_count_in);
        let _ = c.handle(PlaybackIntent::ToggleSilentCountIn);
        assert!(c.state().loop_count_in);
        assert!(!c.state().loop_silent_count_in);
    }

    // -----------------------------------------------------------------------
    // PlaybackRuntime fake engine adapters & tests
    // -----------------------------------------------------------------------

    use std::cell::RefCell;
    use std::rc::Rc;

    type EventLog = Rc<RefCell<Vec<String>>>;

    #[derive(Clone, Default)]
    struct FakePlayer {
        log: EventLog,
        fail_next_play: Option<String>,
        volumes: Vec<f64>,
        mutes: Vec<bool>,
        speeds: Vec<f64>,
        transposes: Vec<i32>,
        mixes: Vec<String>,
        ab_loops: Vec<(f64, f64, bool)>,
    }

    impl PlayModePlayerAdapter for FakePlayer {
        fn play(&mut self) -> Result<(), String> {
            self.log.borrow_mut().push("player.play".to_string());
            if let Some(err) = self.fail_next_play.take() {
                return Err(err);
            }
            Ok(())
        }
        fn pause(&mut self) {
            self.log.borrow_mut().push("player.pause".to_string());
        }
        fn pause_at(&mut self, pos_s: f64) {
            self.log
                .borrow_mut()
                .push(format!("player.pause_at({pos_s:.1})"));
        }
        fn seek(&mut self, pos_s: f64) {
            self.log
                .borrow_mut()
                .push(format!("player.seek({pos_s:.1})"));
        }
        fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool) {
            self.ab_loops.push((start_s, end_s, seek));
            self.log
                .borrow_mut()
                .push(format!("player.ab_loop({start_s:.1},{end_s:.1},{seek})"));
        }
        fn clear_ab_loop(&mut self, resume_if_paused: bool) {
            self.log
                .borrow_mut()
                .push(format!("player.clear_ab_loop({resume_if_paused})"));
        }
        fn set_mix(&mut self, mix_mode: &str) {
            self.mixes.push(mix_mode.to_string());
            self.log
                .borrow_mut()
                .push(format!("player.mix({mix_mode})"));
        }
        fn set_volume(&mut self, volume: f64) {
            self.volumes.push(volume);
        }
        fn set_mute(&mut self, muted: bool) {
            self.mutes.push(muted);
        }
        fn set_speed(&mut self, speed: f64) {
            self.speeds.push(speed);
            self.log
                .borrow_mut()
                .push(format!("player.speed({speed:.2})"));
        }
        fn set_transpose(&mut self, semitones: i32) {
            self.transposes.push(semitones);
        }
    }

    #[derive(Clone, Default)]
    struct FakeMetronome {
        log: EventLog,
        fail_next_count_in: Option<String>,
        enabled_calls: Vec<bool>,
        sync_calls: Vec<(bool, bool)>,
        count_in_calls: Vec<(f64, bool)>,
    }

    impl MetronomeAdapter for FakeMetronome {
        fn set_enabled(&mut self, enabled: bool) {
            self.enabled_calls.push(enabled);
        }
        fn sync_playback(&mut self, mpv_playing: bool, suppressed: bool) {
            self.sync_calls.push((mpv_playing, suppressed));
            self.log
                .borrow_mut()
                .push(format!("metro.sync({mpv_playing},{suppressed})"));
        }
        fn start_loop_count_in(&mut self, loop_start_s: f64, silent: bool) -> Result<(), String> {
            self.count_in_calls.push((loop_start_s, silent));
            self.log
                .borrow_mut()
                .push(format!("metro.count_in({loop_start_s:.1},{silent})"));
            if let Some(err) = self.fail_next_count_in.take() {
                return Err(err);
            }
            Ok(())
        }
        fn cancel_loop_count_in(&mut self) {
            self.log.borrow_mut().push("metro.cancel".to_string());
        }
    }

    #[derive(Clone, Default)]
    struct FakePractice {
        log: EventLog,
        fail_next_capture: Option<String>,
        fail_next_review: Option<String>,
        mixes: Vec<String>,
        volumes: Vec<f64>,
        mutes: Vec<bool>,
        clear_count: usize,
    }

    impl PracticeRecordingAdapter for FakePractice {
        fn start_capture(
            &mut self,
            mix_mode: &str,
            locked_speed: f64,
            transpose: i32,
            silent_count_in: bool,
        ) -> Result<(), String> {
            self.log.borrow_mut().push(format!(
                "practice.start_capture({mix_mode},{locked_speed:.2},{transpose},{silent_count_in})"
            ));
            if let Some(err) = self.fail_next_capture.take() {
                return Err(err);
            }
            Ok(())
        }
        fn stop_capture(&mut self) {
            self.log
                .borrow_mut()
                .push("practice.stop_capture".to_string());
        }
        fn start_review(&mut self, mix_mode: &str) -> Result<(), String> {
            self.log
                .borrow_mut()
                .push(format!("practice.start_review({mix_mode})"));
            if let Some(err) = self.fail_next_review.take() {
                return Err(err);
            }
            Ok(())
        }
        fn set_review_paused(&mut self, paused: bool) {
            self.log
                .borrow_mut()
                .push(format!("practice.review_paused({paused})"));
        }
        fn stop_review(&mut self) {
            self.log
                .borrow_mut()
                .push("practice.stop_review".to_string());
        }
        fn set_mix(&mut self, mix_mode: &str) {
            self.mixes.push(mix_mode.to_string());
        }
        fn set_volume(&mut self, volume: f64) {
            self.volumes.push(volume);
        }
        fn set_mute(&mut self, muted: bool) {
            self.mutes.push(muted);
        }
        fn clear_passes(&mut self) {
            self.clear_count += 1;
            self.log.borrow_mut().push("practice.clear".to_string());
        }
    }

    #[derive(Clone, Default)]
    struct FakeRecording {
        log: EventLog,
        fail_next_preview: Option<String>,
        fail_next_capture: Option<String>,
        mixes: Vec<String>,
        volumes: Vec<f64>,
        mutes: Vec<bool>,
        metronomes: Vec<bool>,
    }

    impl RecordingSessionAdapter for FakeRecording {
        fn start_preview(&mut self) -> Result<(), String> {
            self.log.borrow_mut().push("rec.start_preview".to_string());
            if let Some(err) = self.fail_next_preview.take() {
                return Err(err);
            }
            Ok(())
        }
        fn stop_preview(&mut self) {
            self.log.borrow_mut().push("rec.stop_preview".to_string());
        }
        fn start_capture(&mut self) -> Result<(), String> {
            self.log.borrow_mut().push("rec.start_capture".to_string());
            if let Some(err) = self.fail_next_capture.take() {
                return Err(err);
            }
            Ok(())
        }
        fn stop_capture(&mut self) {
            self.log.borrow_mut().push("rec.stop_capture".to_string());
        }
        fn set_live_mix(&mut self, mix_mode: &str) {
            self.mixes.push(mix_mode.to_string());
        }
        fn set_live_volume(&mut self, volume: f64) {
            self.volumes.push(volume);
        }
        fn set_live_mute(&mut self, muted: bool) {
            self.mutes.push(muted);
        }
        fn set_live_metronome(&mut self, enabled: bool) {
            self.metronomes.push(enabled);
        }
    }

    #[derive(Clone, Default)]
    struct FakeLickPreview {
        log: EventLog,
        fail_next_start: Option<String>,
    }

    impl LickPreviewAdapter for FakeLickPreview {
        fn start_preview(&mut self) -> Result<(), String> {
            self.log.borrow_mut().push("lick.start".to_string());
            if let Some(err) = self.fail_next_start.take() {
                return Err(err);
            }
            Ok(())
        }
        fn stop(&mut self) {
            self.log.borrow_mut().push("lick.stop".to_string());
        }
    }

    #[derive(Clone, Default)]
    struct FakeRecallAudition {
        log: EventLog,
        fail_next_start: Option<String>,
    }

    impl RecallAuditionAdapter for FakeRecallAudition {
        fn start_audition(&mut self) -> Result<(), String> {
            self.log.borrow_mut().push("recall.start".to_string());
            if let Some(err) = self.fail_next_start.take() {
                return Err(err);
            }
            Ok(())
        }
        fn stop(&mut self) {
            self.log.borrow_mut().push("recall.stop".to_string());
        }
    }

    type TestRuntime = PlaybackRuntime<
        FakePlayer,
        FakeMetronome,
        FakePractice,
        FakeRecording,
        FakeLickPreview,
        FakeRecallAudition,
    >;

    fn loaded_runtime() -> (TestRuntime, EventLog) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let engines = PlaybackEngines {
            player: FakePlayer {
                log: Rc::clone(&log),
                ..Default::default()
            },
            metronome: FakeMetronome {
                log: Rc::clone(&log),
                ..Default::default()
            },
            practice: FakePractice {
                log: Rc::clone(&log),
                ..Default::default()
            },
            recording: FakeRecording {
                log: Rc::clone(&log),
                ..Default::default()
            },
            lick_preview: FakeLickPreview {
                log: Rc::clone(&log),
                ..Default::default()
            },
            recall_audition: FakeRecallAudition {
                log: Rc::clone(&log),
                ..Default::default()
            },
        };
        let mut rt = PlaybackRuntime::new(engines);
        let _ = rt.handle(PlaybackIntent::SwitchSong {
            song: sample_song("pneuma"),
        });
        log.borrow_mut().clear();
        (rt, log)
    }

    #[test]
    fn runtime_preempts_exclusively_across_all_six_engines_in_order() {
        let (mut rt, log) = loaded_runtime();

        // Start mpv -> preempt with LickPreview
        let o = rt.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(rt.state().owner, AudioOwner::Mpv);
        assert!(o.dirty.contains(DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM));
        log.borrow_mut().clear();

        let o = rt.handle(PlaybackIntent::StartLickPreview);
        assert_eq!(rt.state().owner, AudioOwner::LickPreview);
        assert!(o.dirty.contains(DirtyUi::LICKS | DirtyUi::TRANSPORT));
        let events = log.borrow().clone();
        let pause_i = events.iter().position(|e| e == "player.pause").unwrap();
        let sup_i = events
            .iter()
            .position(|e| e == "metro.sync(false,true)")
            .unwrap();
        let start_i = events.iter().position(|e| e == "lick.start").unwrap();
        assert!(pause_i < start_i && sup_i < start_i, "events: {events:?}");

        // LickPreview -> RecallAudition
        log.borrow_mut().clear();
        let o = rt.handle(PlaybackIntent::StartRecallAudition);
        assert_eq!(rt.state().owner, AudioOwner::RecallAudition);
        assert!(
            o.dirty
                .contains(DirtyUi::LICKS | DirtyUi::RECALL | DirtyUi::TRANSPORT)
        );
        let events = log.borrow().clone();
        assert!(
            events.iter().position(|e| e == "lick.stop").unwrap()
                < events.iter().position(|e| e == "recall.start").unwrap(),
            "events: {events:?}"
        );

        // RecallAudition -> PracticeCapture
        log.borrow_mut().clear();
        let o = rt.handle(PlaybackIntent::StartPracticeCapture { bias_ready: true });
        assert_eq!(rt.state().owner, AudioOwner::PracticeCapture);
        assert!(
            o.dirty
                .contains(DirtyUi::RECALL | DirtyUi::PRACTICE | DirtyUi::TRANSPORT)
        );
        let events = log.borrow().clone();
        assert!(
            events.iter().position(|e| e == "recall.stop").unwrap()
                < events
                    .iter()
                    .position(|e| e.starts_with("practice.start_capture"))
                    .unwrap(),
            "events: {events:?}"
        );

        // PracticeCapture -> RecordingPreview
        log.borrow_mut().clear();
        let o = rt.handle(PlaybackIntent::StartRecordingPreview { has_layout: true });
        assert_eq!(rt.state().owner, AudioOwner::RecordingPreview);
        assert!(
            o.dirty
                .contains(DirtyUi::PRACTICE | DirtyUi::RECORDING | DirtyUi::TRANSPORT)
        );
        let events = log.borrow().clone();
        assert!(
            events
                .iter()
                .position(|e| e == "practice.stop_capture")
                .unwrap()
                < events
                    .iter()
                    .position(|e| e == "rec.start_preview")
                    .unwrap(),
            "events: {events:?}"
        );

        // RecordingPreview -> RecordingCapture
        log.borrow_mut().clear();
        let o = rt.handle(PlaybackIntent::StartRecordingCapture {
            has_layout: true,
            has_loop: true,
        });
        assert_eq!(rt.state().owner, AudioOwner::RecordingCapture);
        assert!(o.dirty.contains(DirtyUi::RECORDING | DirtyUi::TRANSPORT));
        let events = log.borrow().clone();
        assert!(
            events.iter().position(|e| e == "rec.stop_preview").unwrap()
                < events
                    .iter()
                    .position(|e| e == "rec.start_capture")
                    .unwrap(),
            "events: {events:?}"
        );
    }

    #[test]
    fn runtime_rolls_back_to_idle_when_any_engine_start_fails() {
        // 1. Player play failure
        let (mut rt, _) = loaded_runtime();
        rt.engines_mut().player.fail_next_play = Some("mpv offline".to_string());
        let o = rt.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert!(!rt.state().playing);
        assert_eq!(o.error.as_deref(), Some("mpv offline"));
        assert!(o.dirty.contains(DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM));
        assert_eq!(
            rt.engines().metronome.sync_calls.last(),
            Some(&(false, false))
        );

        // 2. Count-In start failure
        let (mut rt, _) = loaded_runtime();
        let _ = rt.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        let _ = rt.handle(PlaybackIntent::ToggleCountIn);
        rt.engines_mut().metronome.fail_next_count_in = Some("click device lost".to_string());
        let o = rt.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert!(!rt.state().playing);
        assert_eq!(rt.state().last_loop_check_pos, None);
        assert_eq!(o.error.as_deref(), Some("click device lost"));
        assert!(o.dirty.contains(DirtyUi::LOOP | DirtyUi::TRANSPORT));

        // 3. PracticeCapture failure after preempting LickPreview
        let (mut rt, log) = loaded_runtime();
        let _ = rt.handle(PlaybackIntent::StartLickPreview);
        log.borrow_mut().clear();
        rt.engines_mut().practice.fail_next_capture = Some("bias disconnected".to_string());
        let o = rt.handle(PlaybackIntent::StartPracticeCapture { bias_ready: true });
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert_eq!(rt.state().locked_speed, None);
        assert_eq!(o.error.as_deref(), Some("bias disconnected"));
        assert!(
            o.dirty
                .contains(DirtyUi::LICKS | DirtyUi::PRACTICE | DirtyUi::TRANSPORT)
        );
        assert!(log.borrow().contains(&"lick.stop".to_string()));
        assert_eq!(
            rt.engines().metronome.sync_calls.last(),
            Some(&(false, false))
        );

        // 4. PracticeReview failure
        let (mut rt, _) = loaded_runtime();
        rt.engines_mut().practice.fail_next_review = Some("review decode failed".to_string());
        let o = rt.handle(PlaybackIntent::StartPracticeReview {
            has_selected_pass: true,
        });
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert_eq!(o.error.as_deref(), Some("review decode failed"));
        assert!(o.dirty.contains(DirtyUi::PRACTICE | DirtyUi::TRANSPORT));

        // 5. RecordingPreview failure
        let (mut rt, _) = loaded_runtime();
        rt.engines_mut().recording.fail_next_preview = Some("preview init failed".to_string());
        let o = rt.handle(PlaybackIntent::StartRecordingPreview { has_layout: true });
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert_eq!(o.error.as_deref(), Some("preview init failed"));
        assert!(o.dirty.contains(DirtyUi::RECORDING | DirtyUi::TRANSPORT));

        // 6. RecordingCapture failure
        let (mut rt, _) = loaded_runtime();
        rt.engines_mut().recording.fail_next_capture = Some("di port missing".to_string());
        let o = rt.handle(PlaybackIntent::StartRecordingCapture {
            has_layout: true,
            has_loop: true,
        });
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert_eq!(o.error.as_deref(), Some("di port missing"));
        assert!(o.dirty.contains(DirtyUi::RECORDING | DirtyUi::TRANSPORT));

        // 7. LickPreview failure
        let (mut rt, _) = loaded_runtime();
        rt.engines_mut().lick_preview.fail_next_start = Some("lick file missing".to_string());
        let o = rt.handle(PlaybackIntent::StartLickPreview);
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert_eq!(o.error.as_deref(), Some("lick file missing"));
        assert!(o.dirty.contains(DirtyUi::LICKS | DirtyUi::TRANSPORT));

        // 8. RecallAudition failure
        let (mut rt, _) = loaded_runtime();
        rt.engines_mut().recall_audition.fail_next_start = Some("recall buffer empty".to_string());
        let o = rt.handle(PlaybackIntent::StartRecallAudition);
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert_eq!(o.error.as_deref(), Some("recall buffer empty"));
        assert!(o.dirty.contains(DirtyUi::RECALL | DirtyUi::TRANSPORT));
    }

    #[test]
    fn runtime_fans_out_volume_mute_transpose_mix_speed_metronome_and_loop_bounds() {
        let (mut rt, _) = loaded_runtime();

        // While idle (no practice active), volume/mute fan out to player + recording only.
        let o = rt.handle(PlaybackIntent::SetVolume { volume: 120.0 });
        assert_eq!(o.dirty, DirtyUi::TRANSPORT);
        assert_eq!(rt.engines().player.volumes, vec![100.0]);
        assert_eq!(rt.engines().recording.volumes, vec![100.0]);
        assert!(rt.engines().practice.volumes.is_empty());

        // Transpose clamps and marks TAB_TRANSPOSE + TRANSPORT dirty.
        let o = rt.handle(PlaybackIntent::SetTranspose { semitones: 19 });
        assert_eq!(o.dirty, DirtyUi::TRANSPORT | DirtyUi::TAB_TRANSPOSE);
        assert_eq!(rt.state().transpose, 12);
        assert_eq!(rt.engines().player.transposes.last(), Some(&12));

        // Metronome toggle fans out to recording + metronome adapters.
        let o = rt.handle(PlaybackIntent::ToggleMetronome);
        assert_eq!(o.dirty, DirtyUi::TRANSPORT);
        assert_eq!(rt.engines().recording.metronomes, vec![true]);
        assert_eq!(rt.engines().metronome.enabled_calls, vec![true]);

        // Loop selection & nudge update ab-loop bounds on player.
        let o = rt.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        assert!(o.dirty.contains(DirtyUi::LOOP | DirtyUi::TRANSPORT));
        assert_eq!(
            rt.engines().player.ab_loops.last(),
            Some(&(20.0, 30.0, true))
        );

        let o = rt.handle(PlaybackIntent::NudgeSelectedLoop {
            is_start: true,
            new_start_s: 21.0,
            new_end_s: 31.0,
        });
        assert!(o.dirty.contains(DirtyUi::LOOP | DirtyUi::TRANSPORT));
        assert_eq!(
            rt.engines().player.ab_loops.last(),
            Some(&(21.0, 31.0, true))
        );

        // Active PracticeReview receives volume, mute, and mix fan-out.
        let _ = rt.handle(PlaybackIntent::StartPracticeReview {
            has_selected_pass: true,
        });
        let _ = rt.handle(PlaybackIntent::SetVolume { volume: 42.0 });
        let _ = rt.handle(PlaybackIntent::ToggleMute);
        let o = rt.handle(PlaybackIntent::SetAudioMix {
            mix_mode: "no_bass".to_string(),
        });
        assert!(
            o.dirty
                .contains(DirtyUi::WAVEFORM | DirtyUi::PRACTICE | DirtyUi::TRANSPORT)
        );
        assert_eq!(rt.engines().practice.volumes, vec![42.0]);
        assert_eq!(rt.engines().practice.mutes, vec![true]);
        assert_eq!(rt.engines().practice.mixes, vec!["no_bass".to_string()]);
        assert_eq!(rt.engines().player.mixes, vec!["no_bass".to_string()]);

        // Recording drawer open receives live mix updates.
        let _ = rt.handle(PlaybackIntent::OpenRecordingDrawer);
        let o = rt.handle(PlaybackIntent::CycleAudioMix { delta: 1 });
        assert!(
            o.dirty
                .contains(DirtyUi::WAVEFORM | DirtyUi::RECORDING | DirtyUi::TRANSPORT)
        );
        assert_eq!(rt.engines().recording.mixes, vec!["bass".to_string()]);
    }

    #[test]
    fn runtime_speed_ramp_advances_with_overshoot_and_step_count_in() {
        let (mut rt, _) = loaded_runtime();
        let _ = rt.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(), // 20.0..=30.0
        });
        let o = rt.configure_speed_ramp(Some(SpeedRampConfig {
            enabled: true,
            start_speed: 0.90,
            target_speed: 1.10, // overshoot above 100%
            step: 0.10,
            passes_per_step: 2,
            count_in_on_step: true,
        }));
        assert!(o.dirty.contains(DirtyUi::LOOP));
        assert_eq!(rt.state().loop_speed, 0.90);
        assert!(rt.speed_ramp().active);

        // Start playback.
        let _ = rt.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        // Arm loop check inside loop.
        let _ = rt.handle(PlaybackIntent::PollTick {
            pos_s: 25.0,
            extrapolated_pos_s: 25.0,
            duration_s: 180.0,
            mpv_playing: true,
        });

        // Pass 1 completes: stays at 0.90, no step Count-In.
        let o1 = rt.handle(PlaybackIntent::PollTick {
            pos_s: 29.97,
            extrapolated_pos_s: 29.99,
            duration_s: 180.0,
            mpv_playing: true,
        });
        assert_eq!(rt.state().loop_speed, 0.90);
        assert_eq!(rt.speed_ramp().completed_passes, 1);
        assert!(!rt.state().owner.is_count_in_active());
        assert!(o1.dirty.contains(DirtyUi::TRANSPORT));

        // Arm mid-loop again and complete pass 2 -> steps to 1.00 + triggers step Count-In.
        let _ = rt.handle(PlaybackIntent::PollTick {
            pos_s: 25.0,
            extrapolated_pos_s: 25.0,
            duration_s: 180.0,
            mpv_playing: true,
        });
        let o2 = rt.handle(PlaybackIntent::PollTick {
            pos_s: 29.97,
            extrapolated_pos_s: 29.99,
            duration_s: 180.0,
            mpv_playing: true,
        });
        assert_eq!(rt.state().loop_speed, 1.00);
        assert_eq!(rt.speed_ramp().completed_passes, 0);
        assert!(rt.state().owner.is_count_in_active());
        assert!(o2.dirty.contains(DirtyUi::LOOP | DirtyUi::TRANSPORT));
        assert_eq!(rt.engines().metronome.count_in_calls.len(), 1);

        // Finish Count-In and complete 2 more passes -> overshoots to 1.10 and completes ramp.
        let _ = rt.handle(PlaybackIntent::CountInFinished {
            pos_s: 20.0,
            playing: true,
        });
        for _ in 0..2 {
            let _ = rt.handle(PlaybackIntent::PollTick {
                pos_s: 25.0,
                extrapolated_pos_s: 25.0,
                duration_s: 180.0,
                mpv_playing: true,
            });
            let _ = rt.handle(PlaybackIntent::PollTick {
                pos_s: 29.97,
                extrapolated_pos_s: 29.99,
                duration_s: 180.0,
                mpv_playing: true,
            });
        }
        assert_eq!(rt.state().loop_speed, 1.10);
        assert!(!rt.speed_ramp().active);
        assert_eq!(rt.engines().metronome.count_in_calls.len(), 2);

        // Manual speed change clears active ramp; switching song resets config.
        let _ = rt.configure_speed_ramp(Some(SpeedRampConfig {
            enabled: true,
            start_speed: 0.75,
            target_speed: 1.00,
            step: 0.05,
            passes_per_step: 1,
            count_in_on_step: false,
        }));
        assert!(rt.speed_ramp().active);
        let o_manual = rt.handle(PlaybackIntent::SetLoopSpeed {
            speed: 0.85,
            source: SpeedChangeSource::Slider,
        });
        assert_eq!(o_manual.dirty, DirtyUi::LOOP);
        assert!(!rt.speed_ramp().active);

        let _ = rt.handle(PlaybackIntent::SwitchSong {
            song: sample_song("schism"),
        });
        assert_eq!(rt.speed_ramp().config, None);
    }

    #[test]
    fn runtime_count_in_silent_mode_and_capture_lock_work_atomically() {
        let (mut rt, _) = loaded_runtime();
        let _ = rt.handle(PlaybackIntent::SelectLoop {
            loop_id: "l1".to_string(),
        });
        let _ = rt.handle(PlaybackIntent::ToggleSilentCountIn);
        assert!(rt.state().loop_count_in && rt.state().loop_silent_count_in);

        let o = rt.handle(PlaybackIntent::TogglePlay {
            practice_popover_open: false,
        });
        assert_eq!(
            rt.state().owner,
            AudioOwner::LoopCountIn {
                mode: LoopCountInMode::Silent
            }
        );
        assert!(
            o.dirty
                .contains(DirtyUi::TRANSPORT | DirtyUi::TAB_ANIM | DirtyUi::AUTO_SCENE_FORCE)
        );
        assert_eq!(rt.engines().metronome.count_in_calls, vec![(20.0, true)]);

        // Seeking cancels Count-In and clears wrap state.
        let o_seek = rt.handle(PlaybackIntent::SeekTo { target_s: 24.0 });
        assert_eq!(rt.state().owner, AudioOwner::Idle);
        assert_eq!(rt.state().last_loop_check_pos, None);
        assert!(o_seek.dirty.contains(DirtyUi::TRANSPORT));

        // PracticeCapture locks speed against manual changes and ramp updates.
        let _ = rt.handle(PlaybackIntent::StartPracticeCapture { bias_ready: true });
        let locked = rt.handle(PlaybackIntent::SetLoopSpeed {
            speed: 0.70,
            source: SpeedChangeSource::Slider,
        });
        assert!(locked.speed_locked);
        assert_eq!(
            locked.rejected_reason,
            Some(RejectReason::SpeedLockedDuringCapture)
        );
        assert!(locked.dirty.is_empty());
        assert_eq!(rt.state().loop_speed, DEFAULT_SPEED);
    }
}
