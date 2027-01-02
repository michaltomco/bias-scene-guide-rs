//! Pure-Rust Play-mode Practice Recording engine, rolling 3-pass store,
//! single-clock 48 kHz stereo `AudioCodec`-backed `BackingTracks`, and live A/B review mixer.
//!
//! Domain, DSP, and session state logic contain zero `gtk4`, `libc`, or direct
//! `std::process::Command` usage (enforced by `scripts/check-guardrails`).

use crate::audio_codec::{
    AudioCodec, AudioDecodeSpec, PcmStream, WaveformPeaks, compute_waveform_peaks,
};
use crate::audio_io::{
    AudioPlayback, BiasPortStatus, PlaybackProfile, PlaybackStream, WetAudioHub, WetEvent,
    WetSubscription,
};
use crate::audio_settings::AudioMixSettings;
use crate::click_audio::{ClickMixer, f32_to_i16, i16_to_f32};
use crate::count_in::{CountInMode, CountInPlan};
use crate::practice_groove::{GrooveAnalysis, analyze_groove_stereo};
use crate::prefs::clamp_practice_latency_ms;
use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: u32 = crate::audio_io::SAMPLE_RATE;
pub const CHANNELS: usize = 2;
pub const MAX_PASSES: usize = 3;
pub const RAM_STORAGE_THRESHOLD_S: f64 = 60.0;
pub const RAM_STORAGE_MAX_FRAMES: usize = (RAM_STORAGE_THRESHOLD_S * SAMPLE_RATE as f64) as usize;
pub const MIN_SAVED_PASS_S: f64 = 1.0;
pub const MIN_SAVED_PASS_FRAMES: usize = (MIN_SAVED_PASS_S * SAMPLE_RATE as f64) as usize;
pub const FULL_SONG_END_RESET_S: f64 = 1.0;
pub const SOFT_CLAMP_LIMIT: f32 = 0.98;
pub const BIAS_UNAVAILABLE_BANNER: &str = "BIAS FX 2 not running — wet capture paused";
pub const TEMP_FILE_PREFIX: &str = "maple-practice-pass-";
pub const DEFAULT_WAVEFORM_BINS: usize = 128;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// Scope, locked playback settings, and mixer math
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum PracticeScope {
    Loop {
        start_s: f64,
        end_s: f64,
        label: String,
    },
    FullSong {
        start_s: f64,
        end_s: f64,
    },
}

impl PracticeScope {
    pub fn start_s(&self) -> f64 {
        match self {
            PracticeScope::Loop { start_s, .. } | PracticeScope::FullSong { start_s, .. } => {
                *start_s
            }
        }
    }

    pub fn end_s(&self) -> f64 {
        match self {
            PracticeScope::Loop { end_s, .. } | PracticeScope::FullSong { end_s, .. } => *end_s,
        }
    }

    pub fn duration_s(&self) -> f64 {
        (self.end_s() - self.start_s()).max(0.0)
    }

    pub fn is_loop(&self) -> bool {
        matches!(self, PracticeScope::Loop { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LockedPlaybackSettings {
    pub speed: f64,
    pub transpose: i32,
}

impl Default for LockedPlaybackSettings {
    fn default() -> Self {
        Self {
            speed: 1.0,
            transpose: 0,
        }
    }
}

impl LockedPlaybackSettings {
    pub fn clamped(speed: f64, transpose: i32) -> Self {
        let safe_speed = if speed.is_finite() {
            speed.clamp(0.25, 1.50)
        } else {
            1.0
        };
        Self {
            speed: safe_speed,
            transpose: transpose.clamp(-12, 12),
        }
    }
}

pub fn resolve_full_song_start_s(playhead_s: f64, song_duration_s: f64) -> f64 {
    if !playhead_s.is_finite() || playhead_s <= 0.0 {
        return 0.0;
    }
    if song_duration_s.is_finite() && song_duration_s > 0.0 {
        if song_duration_s - playhead_s <= FULL_SONG_END_RESET_S {
            0.0
        } else {
            playhead_s
        }
    } else {
        playhead_s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoloMode {
    Mix,
    Both,
    Rec,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixerParams {
    pub ab_balance: u8,
    pub solo_mode: SoloMode,
    pub mute_rec: bool,
    pub master_volume: f32,
    pub master_muted: bool,
}

impl Default for MixerParams {
    fn default() -> Self {
        Self {
            ab_balance: 50,
            solo_mode: SoloMode::Both,
            mute_rec: false,
            master_volume: 1.0,
            master_muted: false,
        }
    }
}

impl MixerParams {
    pub fn set_ab_balance(&mut self, value: u8) {
        self.ab_balance = value.min(100);
        if self.solo_mode != SoloMode::Both {
            self.solo_mode = SoloMode::Both;
        }
    }

    pub fn set_solo_mode(&mut self, mode: SoloMode) {
        self.solo_mode = mode;
    }

    pub fn set_mute_rec(&mut self, muted: bool) {
        self.mute_rec = muted;
    }

    /// Returns `(mix_gain, rec_gain)` including master volume/mute and `Mute Rec`.
    pub fn effective_gains(&self) -> (f32, f32) {
        if self.master_muted {
            return (0.0, 0.0);
        }
        let (mix, mut rec) = match self.solo_mode {
            SoloMode::Mix => (1.0f32, 0.0f32),
            SoloMode::Rec => (0.0f32, 1.0f32),
            SoloMode::Both => {
                let t = self.ab_balance.min(100) as f32 / 100.0;
                let angle = t * FRAC_PI_2;
                (angle.cos(), angle.sin())
            }
        };
        if self.mute_rec {
            rec = 0.0;
        }
        let master = if self.master_volume.is_finite() {
            self.master_volume.max(0.0)
        } else {
            0.0
        };
        (mix * master, rec * master)
    }
}

#[inline]
pub fn soft_clamp(sample: f32) -> f32 {
    if !sample.is_finite() {
        0.0
    } else {
        sample.clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT)
    }
}

#[inline]
pub fn mix_frame_pair(
    mix_l: f32,
    mix_r: f32,
    rec_l: f32,
    rec_r: f32,
    params: &MixerParams,
) -> (f32, f32) {
    let (mg, rg) = params.effective_gains();
    (
        soft_clamp(mix_l * mg + rec_l * rg),
        soft_clamp(mix_r * mg + rec_r * rg),
    )
}

mod backing;
mod session;
mod storage;
mod worker;

#[cfg(test)]
use backing::FakeBackingTracks;
pub use backing::{BackingTracks, CodecBackingStream};
pub use session::{
    CaptureConfig, CaptureStopReason, EngineState, PassSummary, PracticeEvent, PracticeSession,
    PracticeSnapshot,
};
pub use storage::{
    PassAudio, PassStorageKind, PracticePass, PracticePassStore, TempPassFile, practice_temp_dir,
    sweep_stale_temp_files,
};
pub use worker::{PracticeEventCallback, PracticeRecEngine};

#[cfg(test)]
mod tests;
