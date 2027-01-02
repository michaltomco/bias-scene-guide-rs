//! Shared lock-free master volume, master mute, and metronome click settings.
//!
//! Pure-domain module with zero `gtk4`, `libc`, or `std::process::Command`
//! dependencies.

use crate::click_audio::MetronomeSound;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, Ordering};

pub const MIN_METRO_OFFSET_MS: i32 = -2000;
pub const MAX_METRO_OFFSET_MS: i32 = 2000;

pub fn clamp_metronome_offset_ms(ms: i32) -> i32 {
    ms.clamp(MIN_METRO_OFFSET_MS, MAX_METRO_OFFSET_MS)
}

/// Convert a metronome volume percentage (`0.0..=100.0`) into linear click gain.
pub fn pct_to_click_gain(pct: f32) -> f32 {
    if !pct.is_finite() {
        return 0.0;
    }
    (pct.clamp(0.0, 100.0) / 100.0) * 6.0
}

/// Canonical live mix settings shared via `Arc<AudioMixSettings>` across
/// `PlayMetronome`, `LoopRecorderEngine`, `PreviewPlayer`, and
/// `PracticeRecEngine`.
pub struct AudioMixSettings {
    master_volume_bits: AtomicU32,
    master_muted: AtomicBool,
    click_gain_bits: AtomicU32,
    click_muted: AtomicBool,
    metronome_sound_id: AtomicU8,
    metronome_offset_ms: AtomicI32,
}

impl AudioMixSettings {
    pub fn new(volume_0_1: f32, click_pct: f32, muted: bool) -> Self {
        let vol = if volume_0_1.is_finite() {
            volume_0_1.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            master_volume_bits: AtomicU32::new(vol.to_bits()),
            master_muted: AtomicBool::new(muted),
            click_gain_bits: AtomicU32::new(pct_to_click_gain(click_pct).to_bits()),
            click_muted: AtomicBool::new(false),
            metronome_sound_id: AtomicU8::new(MetronomeSound::Woodblock.as_u8()),
            metronome_offset_ms: AtomicI32::new(0),
        }
    }

    pub fn master_volume(&self) -> f32 {
        f32::from_bits(self.master_volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_master_volume(&self, v: f32) {
        let clamped = if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.master_volume_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn is_master_muted(&self) -> bool {
        self.master_muted.load(Ordering::Relaxed)
    }

    pub fn set_master_muted(&self, muted: bool) {
        self.master_muted.store(muted, Ordering::Relaxed);
    }

    pub fn effective_volume(&self) -> f32 {
        if self.is_master_muted() {
            0.0
        } else {
            self.master_volume()
        }
    }

    pub fn click_volume_pct(&self) -> f32 {
        let gain = f32::from_bits(self.click_gain_bits.load(Ordering::Relaxed));
        ((gain / 6.0) * 100.0).clamp(0.0, 100.0)
    }

    pub fn set_click_volume_pct(&self, pct: f32) {
        self.click_gain_bits
            .store(pct_to_click_gain(pct).to_bits(), Ordering::Relaxed);
    }

    /// Update metronome click volume (`0.0..=100.0`) and auto-unmute when raised above `0.5%`.
    pub fn set_click_volume_pct_with_auto_unmute(&self, pct: f32) {
        let clamped = if pct.is_finite() {
            pct.clamp(0.0, 100.0)
        } else {
            0.0
        };
        self.set_click_volume_pct(clamped);
        if clamped > 0.5 && self.is_click_muted() {
            self.set_click_muted(false);
        }
    }

    pub fn is_click_muted(&self) -> bool {
        self.click_muted.load(Ordering::Relaxed)
    }

    pub fn set_click_muted(&self, muted: bool) {
        self.click_muted.store(muted, Ordering::Relaxed);
    }

    pub fn effective_click_gain(&self) -> f32 {
        if self.is_click_muted() {
            0.0
        } else {
            f32::from_bits(self.click_gain_bits.load(Ordering::Relaxed))
        }
    }

    pub fn metronome_sound(&self) -> MetronomeSound {
        MetronomeSound::from_u8(self.metronome_sound_id.load(Ordering::Relaxed))
    }

    pub fn set_metronome_sound(&self, sound: MetronomeSound) {
        self.metronome_sound_id
            .store(sound.as_u8(), Ordering::Relaxed);
    }

    pub fn metronome_offset_ms(&self) -> i32 {
        self.metronome_offset_ms.load(Ordering::Relaxed)
    }

    pub fn metronome_offset_s(&self) -> f64 {
        self.metronome_offset_ms() as f64 / 1000.0
    }

    pub fn set_metronome_offset_ms(&self, ms: i32) {
        self.metronome_offset_ms
            .store(clamp_metronome_offset_ms(ms), Ordering::Relaxed);
    }
}

impl Default for AudioMixSettings {
    fn default() -> Self {
        Self::new(1.0, 60.0, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn test_click_volume_scaling_and_mute() {
        assert!((pct_to_click_gain(0.0) - 0.0).abs() < 1e-6);
        assert!((pct_to_click_gain(50.0) - 3.0).abs() < 1e-6);
        assert!((pct_to_click_gain(100.0) - 6.0).abs() < 1e-6);
        assert_eq!(pct_to_click_gain(f32::NAN), 0.0);
        assert_eq!(pct_to_click_gain(-10.0), 0.0);
        assert!((pct_to_click_gain(150.0) - 6.0).abs() < 1e-6);

        let settings = Arc::new(AudioMixSettings::new(0.5, 60.0, false));
        assert!((settings.effective_click_gain() - 3.6).abs() < 1e-5);
        settings.set_click_volume_pct(100.0);
        assert!((settings.effective_click_gain() - 6.0).abs() < 1e-5);

        settings.set_master_muted(true);
        assert_eq!(settings.effective_volume(), 0.0);
        assert!((settings.effective_click_gain() - 6.0).abs() < 1e-5);

        settings.set_click_volume_pct(0.0);
        assert_eq!(settings.effective_click_gain(), 0.0);

        settings.set_click_volume_pct(100.0);
        settings.set_master_muted(false);
        assert!((settings.effective_volume() - 0.5).abs() < 1e-5);
        assert!((settings.effective_click_gain() - 6.0).abs() < 1e-5);

        settings.set_click_muted(true);
        assert!(settings.is_click_muted());
        assert_eq!(settings.effective_click_gain(), 0.0);
        assert_eq!(settings.metronome_offset_ms(), 0);
        settings.set_metronome_offset_ms(125);
        assert_eq!(settings.metronome_offset_ms(), 125);
        assert!((settings.metronome_offset_s() - 0.125).abs() < 1e-6);
        settings.set_metronome_offset_ms(9999);
        assert_eq!(settings.metronome_offset_ms(), MAX_METRO_OFFSET_MS);
        settings.set_metronome_offset_ms(-9999);
        assert_eq!(settings.metronome_offset_ms(), MIN_METRO_OFFSET_MS);
        settings.set_click_muted(false);
        assert!(!settings.is_click_muted());
        assert!((settings.effective_click_gain() - 6.0).abs() < 1e-5);

        settings.set_master_volume(f32::NAN);
        assert_eq!(settings.master_volume(), 0.0);
        settings.set_master_volume(1.8);
        assert_eq!(settings.master_volume(), 1.0);
    }

    #[test]
    fn test_settings_updates_observed_across_threads() {
        let settings = Arc::new(AudioMixSettings::new(0.25, 40.0, false));
        let reader_ref = settings.clone();

        let writer = thread::spawn(move || {
            settings.set_master_volume(0.8);
            settings.set_master_muted(true);
            settings.set_click_volume_pct(75.0);
            settings.set_metronome_sound(MetronomeSound::Cowbell);
        });
        writer.join().unwrap();

        let reader = thread::spawn(move || {
            (
                reader_ref.master_volume(),
                reader_ref.is_master_muted(),
                reader_ref.effective_volume(),
                reader_ref.effective_click_gain(),
                reader_ref.metronome_sound(),
            )
        });
        let (vol, muted, eff_vol, click_gain, sound) = reader.join().unwrap();
        assert!((vol - 0.8).abs() < 1e-6);
        assert!(muted);
        assert_eq!(eff_vol, 0.0);
        assert!((click_gain - 4.5).abs() < 1e-5);
        assert_eq!(sound, MetronomeSound::Cowbell);
    }

    #[test]
    fn test_click_volume_pct_getter_and_auto_unmute() {
        let settings = AudioMixSettings::new(0.5, 60.0, false);
        assert!((settings.click_volume_pct() - 60.0).abs() < 1e-4);

        settings.set_click_volume_pct(0.0);
        assert_eq!(settings.click_volume_pct(), 0.0);
        settings.set_click_muted(true);

        // At or below 0.5%, click remains muted.
        settings.set_click_volume_pct_with_auto_unmute(0.5);
        assert!(settings.is_click_muted());
        assert_eq!(settings.effective_click_gain(), 0.0);

        // Above 0.5%, click auto-unmutes and updates gain.
        settings.set_click_volume_pct_with_auto_unmute(35.0);
        assert!(!settings.is_click_muted());
        assert!((settings.click_volume_pct() - 35.0).abs() < 1e-4);
        assert!((settings.effective_click_gain() - 2.1).abs() < 1e-5);

        // Out-of-range and NaN inputs clamp safely.
        settings.set_click_volume_pct_with_auto_unmute(140.0);
        assert!((settings.click_volume_pct() - 100.0).abs() < 1e-4);
        settings.set_click_muted(true);
        settings.set_click_volume_pct_with_auto_unmute(f32::NAN);
        assert_eq!(settings.click_volume_pct(), 0.0);
        assert!(settings.is_click_muted());
    }
}
