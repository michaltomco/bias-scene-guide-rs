use crate::audio_settings::AudioMixSettings;
use crate::lick_library::LickPreviewController;
use crate::metronome::PlayMetronome;
use crate::mpv::MpvPlayer;
use crate::playback_coordinator::{
    PlayModePlayerAdapter, PlaybackEngines, PlaybackRuntime, PlayerRuntimeSnapshot,
};
use crate::prefs::UserPrefs;
use crate::rec_controller::RecordingController;
use crate::recall_buffer::RecallAuditionPlayer;
use std::sync::Arc;

pub(crate) struct MpvPlayerAdapter {
    player: MpvPlayer,
}

impl MpvPlayerAdapter {
    pub(crate) fn new(player: MpvPlayer) -> Self {
        Self { player }
    }

    pub(crate) fn inner(&self) -> &MpvPlayer {
        &self.player
    }

    pub(crate) fn stop_and_close(&mut self) {
        self.player.stop_and_close();
    }
}

impl PlayModePlayerAdapter for MpvPlayerAdapter {
    fn load_song(
        &mut self,
        slug: &str,
        tracks: std::collections::BTreeMap<String, String>,
        fallback_duration_s: f64,
    ) {
        self.player.load_song(slug, tracks, fallback_duration_s);
    }

    fn runtime_snapshot(&self) -> PlayerRuntimeSnapshot {
        let snap = self.player.snapshot();
        PlayerRuntimeSnapshot {
            pos_s: snap.pos,
            playing: snap.playing,
            mix_mode: snap.mode,
            volume: self.player.volume(),
            muted: self.player.muted(),
            transpose: self.player.transpose(),
        }
    }

    fn play(&mut self) -> Result<Option<f64>, String> {
        self.player.resume();
        Ok(Some(self.player.snapshot().pos))
    }

    fn pause(&mut self) {
        self.player.pause();
    }

    fn pause_at(&mut self, pos_s: f64) -> Option<f64> {
        self.player.pause_at(pos_s);
        Some(pos_s)
    }

    fn seek(&mut self, pos_s: f64) -> Option<f64> {
        self.player.seek(pos_s);
        Some(pos_s)
    }

    fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool) -> Option<f64> {
        self.player.set_ab_loop(start_s, end_s, false, seek);
        seek.then_some(start_s)
    }

    fn clear_ab_loop(&mut self, resume_if_paused: bool) {
        self.player.clear_ab_loop(resume_if_paused);
    }

    fn set_mix(&mut self, mix_mode: &str) {
        self.player.set_mode(mix_mode);
    }

    fn set_volume(&mut self, volume: f64) {
        self.player.set_volume(volume);
    }

    fn set_mute(&mut self, muted: bool) {
        self.player.set_mute(muted);
    }

    fn set_speed(&mut self, speed: f64) {
        self.player.set_speed(speed);
    }

    fn set_transpose(&mut self, semitones: i32) {
        self.player.set_transpose(semitones);
    }
}

pub(super) type AppPlaybackRuntime = PlaybackRuntime<MpvPlayerAdapter>;

pub(super) struct AppPlaybackExtras {
    pub(super) lick_preview: LickPreviewController,
    pub(super) recall_audition: RecallAuditionPlayer,
}

pub(super) fn new_app_playback_runtime(
    player: MpvPlayer,
    metro: PlayMetronome,
    prefs: &UserPrefs,
    practice: Option<crate::practice_rec::PracticeRecEngine>,
    rec_controller: RecordingController,
    extras: AppPlaybackExtras,
    audio_settings: Arc<AudioMixSettings>,
) -> AppPlaybackRuntime {
    PlaybackRuntime::with_prefs(
        PlaybackEngines {
            player: MpvPlayerAdapter::new(player),
            metronome: metro,
            practice,
            recording: rec_controller,
            lick_preview: extras.lick_preview,
            recall_audition: extras.recall_audition,
        },
        audio_settings,
        prefs.loop_count_in,
        prefs.loop_silent_count_in,
    )
}
