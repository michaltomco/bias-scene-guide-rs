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
}
