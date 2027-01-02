//! Pure-domain click sound presets, click synthesis, voice-based `ClickMixer`,
//! and consolidated PCM `f32`↔`i16` sample conversions shared across Metronome,
//! Practice Recording, Recording Session, Recall Buffer, and Audio Codec.
//!
//! Zero `gtk4`, `libc`, or subprocess dependencies.

use std::f32::consts::PI;

pub const SAMPLE_RATE: u32 = 48_000;
pub const SOFT_CLAMP_LIMIT: f32 = 0.98;

/// Gain multipliers matching the standard beat levels used by Metronome and
/// Recording Session overlays (count-in clicks use `1.0`).
pub const ACCENT_BEAT_GAIN: f32 = 0.68;
pub const REGULAR_BEAT_GAIN: f32 = 0.58;

// ---------------------------------------------------------------------------
// PCM f32 <-> i16 conversions
// ---------------------------------------------------------------------------

/// Convert a normalized floating-point PCM sample (`-1.0..=1.0`) to signed 16-bit PCM.
/// Non-finite values map to `0`, and out-of-range values are clamped.
#[inline]
pub fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let clamped = sample.clamp(-1.0, 1.0);
    if clamped < 0.0 {
        (clamped * 32_768.0).round().max(i16::MIN as f32) as i16
    } else {
        (clamped * 32_767.0).round().min(i16::MAX as f32) as i16
    }
}

/// Convert a signed 16-bit PCM sample to normalized floating-point (`-1.0..=1.0`).
#[inline]
pub fn i16_to_f32(sample: i16) -> f32 {
    if sample < 0 {
        sample as f32 / 32_768.0
    } else {
        sample as f32 / 32_767.0
    }
}

// ---------------------------------------------------------------------------
// Click sound presets & synthesis
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum MetronomeSound {
    #[default]
    Woodblock = 0,
    Rimshot = 1,
    Digital = 2,
    Cowbell = 3,
    HiHat = 4,
}

impl MetronomeSound {
    pub const ALL: &'static [MetronomeSound] = &[
        Self::Woodblock,
        Self::Rimshot,
        Self::Digital,
        Self::Cowbell,
        Self::HiHat,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Woodblock => "woodblock",
            Self::Rimshot => "rimshot",
            Self::Digital => "digital",
            Self::Cowbell => "cowbell",
            Self::HiHat => "hihat",
        }
    }

    #[cfg(test)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Woodblock => "Woodblock",
            Self::Rimshot => "Rimshot",
            Self::Digital => "Digital",
            Self::Cowbell => "Cowbell",
            Self::HiHat => "Hi-Hat",
        }
    }

    pub fn from_id(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "rimshot" => Self::Rimshot,
            "digital" => Self::Digital,
            "cowbell" => Self::Cowbell,
            "hihat" | "hi-hat" | "hi_hat" => Self::HiHat,
            _ => Self::Woodblock,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Rimshot,
            2 => Self::Digital,
            3 => Self::Cowbell,
            4 => Self::HiHat,
            _ => Self::Woodblock,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

fn next_noise_sample(state: &mut u32) -> f32 {
    // Deterministic xorshift32 mapped to [-1.0, 1.0].
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    (x as f32 / u32::MAX as f32) * 2.0 - 1.0
}

fn raised_cosine_attack(i: usize, att_n: usize) -> f32 {
    if att_n > 0 && i < att_n {
        0.5 * (1.0 - (PI * i as f32 / att_n as f32).cos())
    } else {
        1.0
    }
}

fn scale_to_peak(samples: &mut [f32], target_peak: f32) {
    let pk = samples.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    if pk > 1e-6 {
        let s = target_peak / pk;
        for v in samples.iter_mut() {
            *v *= s;
        }
    }
}

#[cfg(test)]
pub fn make_woodblock_click(accent: bool, gain: f32) -> Vec<f32> {
    make_click(MetronomeSound::Woodblock, accent, gain)
}

/// Synthesize a mono 48 kHz metronome click buffer for the given preset.
/// Peak amplitude at `gain = 1.0` stays safely below `0.15` so even 6× gain
/// (100% volume) stays bounded well inside `[-0.98, 0.98]` without clipping.
pub fn make_click(sound: MetronomeSound, accent: bool, gain: f32) -> Vec<f32> {
    let sr = SAMPLE_RATE as f32;
    if sound == MetronomeSound::Woodblock {
        let n = (0.042 * sr) as usize;
        let att_n = (0.0025 * sr) as usize;
        let f1 = if accent { 700.0f32 } else { 520.0f32 };
        let f2 = f1 * 1.48;
        let lvl = (if accent { 0.18f32 } else { 0.12f32 }) * gain;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 / sr;
            let attack = raised_cosine_attack(i, att_n);
            let env1 = (-t * 95.0).exp();
            let env2 = (-t * 190.0).exp();
            let sig = (0.78 * (2.0 * PI * f1 * t).sin() * env1
                + 0.22 * (2.0 * PI * f2 * t).sin() * env2)
                * attack;
            out.push(sig * lvl);
        }
        return out;
    }

    let target_peak = (if accent { 0.145f32 } else { 0.095f32 }) * gain;
    let mut out = match sound {
        MetronomeSound::Woodblock => unreachable!(),
        MetronomeSound::Rimshot => {
            let n = (0.038 * sr) as usize;
            let att_n = (0.0006 * sr) as usize;
            let f_ring = if accent { 1880.0f32 } else { 1260.0f32 };
            let f_body = if accent { 340.0f32 } else { 250.0f32 };
            let mut rng = if accent {
                0xA511_E9B3u32
            } else {
                0x6C8E_9CF5u32
            };
            let mut prev_n = 0.0f32;
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let t = i as f32 / sr;
                let attack = raised_cosine_attack(i, att_n);
                let white = next_noise_sample(&mut rng);
                let hp_noise = (white - prev_n) * 0.5;
                prev_n = white;
                let crack = hp_noise * (-t * 185.0).exp() * 0.90;
                let ring = (2.0 * PI * f_ring * t).sin() * (-t * 135.0).exp() * 0.42;
                let body = (2.0 * PI * f_body * t).sin() * (-t * 110.0).exp() * 0.35;
                out.push((crack + ring + body) * attack);
            }
            out
        }
        MetronomeSound::Digital => {
            let n = (0.032 * sr) as usize;
            let att_n = (0.0008 * sr) as usize;
            let f1 = if accent { 1567.98f32 } else { 987.77f32 }; // G6 / B5
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let t = i as f32 / sr;
                let attack = raised_cosine_attack(i, att_n);
                let env = if t < 0.012 {
                    1.0
                } else {
                    (-(t - 0.012) * 180.0).exp()
                };
                let harm = if accent {
                    0.14 * (4.0 * PI * f1 * t).sin()
                } else {
                    0.0
                };
                let sig = ((2.0 * PI * f1 * t).sin() + harm) * env * attack;
                out.push(sig);
            }
            out
        }
        MetronomeSound::Cowbell => {
            let n = (0.058 * sr) as usize;
            let att_n = (0.0008 * sr) as usize;
            let (f1, f2) = if accent {
                (610.0f32, 905.0f32)
            } else {
                (540.0f32, 800.0f32)
            };
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let t = i as f32 / sr;
                let attack = raised_cosine_attack(i, att_n);
                let env_body = (-t * 48.0).exp();
                let env_ping = (-t * 210.0).exp();
                let s1 = (2.0 * PI * f1 * t).sin();
                let s2 = (2.0 * PI * f2 * t).sin();
                let raw = (s1 + s2) * (0.65 * env_body + 0.35 * env_ping);
                let metallic = (raw * 1.65).tanh();
                out.push(metallic * attack);
            }
            out
        }
        MetronomeSound::HiHat => {
            let dur = if accent { 0.045f32 } else { 0.028f32 };
            let n = (dur * sr) as usize;
            let att_n = (0.0005 * sr) as usize;
            let decay = if accent { 110.0f32 } else { 205.0f32 };
            let ratios: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];
            let pitch_mul = if accent { 5.2f32 } else { 4.4f32 };
            let mut rng = if accent {
                0x9E37_79B9u32
            } else {
                0x7F4A_7C15u32
            };
            let mut prev_n = 0.0f32;
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let t = i as f32 / sr;
                let attack = raised_cosine_attack(i, att_n);
                let white = next_noise_sample(&mut rng);
                let hp = (white - prev_n) * 0.5;
                prev_n = white;
                let mut metal = 0.0f32;
                for &r in &ratios {
                    let v = (2.0 * PI * r * pitch_mul * t).sin();
                    metal += if v >= 0.0 { 1.0 } else { -1.0 };
                }
                metal /= ratios.len() as f32;
                let env = (-t * decay).exp();
                out.push((0.55 * metal + 0.65 * hp) * env * attack);
            }
            out
        }
    };
    scale_to_peak(&mut out, target_peak);
    out
}

// ---------------------------------------------------------------------------
// Voice-based ClickMixer shared by Metronome, Practice Rec, and Recording Session
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct ClickVoice {
    sound_idx: usize,
    accent: bool,
    gain: f32,
    /// Frame offset relative to the current sample. Negative values represent
    /// sub-chunk pre-delay (the voice begins playing after `-pos` frames).
    pos: isize,
}

/// Lightweight allocation-free-on-trigger click mixer pre-populated with unit-gain
/// mono waveforms for every `MetronomeSound` preset.
pub struct ClickMixer {
    bank: Vec<(Vec<f32>, Vec<f32>)>,
    voices: Vec<ClickVoice>,
}

impl Default for ClickMixer {
    fn default() -> Self {
        Self::new()
    }
}

impl ClickMixer {
    pub fn new() -> Self {
        let bank = MetronomeSound::ALL
            .iter()
            .map(|&s| (make_click(s, true, 1.0), make_click(s, false, 1.0)))
            .collect();
        Self {
            bank,
            voices: Vec::new(),
        }
    }

    pub fn trigger(&mut self, sound: MetronomeSound, accent: bool, gain: f32) {
        self.trigger_delayed(sound, accent, gain, 0);
    }

    pub fn trigger_delayed(
        &mut self,
        sound: MetronomeSound,
        accent: bool,
        gain: f32,
        delay_frames: usize,
    ) {
        if !gain.is_finite() || gain <= 0.0 {
            return;
        }
        let sound_idx = (sound.as_u8() as usize).min(self.bank.len().saturating_sub(1));
        self.voices.push(ClickVoice {
            sound_idx,
            accent,
            gain,
            pos: -(delay_frames as isize),
        });
    }

    /// Advance all active voices by one frame and return the summed mono sample
    /// scaled by `output_gain`.
    pub fn next_sample(&mut self, output_gain: f32) -> f32 {
        if self.voices.is_empty() {
            return 0.0;
        }
        let safe_gain = if output_gain.is_finite() {
            output_gain
        } else {
            0.0
        };
        let mut sum = 0.0f32;
        self.voices.retain_mut(|v| {
            let (hi, lo) = &self.bank[v.sound_idx];
            let clk = if v.accent { hi } else { lo };
            if v.pos >= 0 && (v.pos as usize) < clk.len() {
                sum += clk[v.pos as usize] * v.gain * safe_gain;
            }
            v.pos += 1;
            v.pos < clk.len() as isize
        });
        sum
    }

    pub fn clear(&mut self) {
        self.voices.clear();
    }

    #[cfg(test)]
    pub fn active_voice_count(&self) -> usize {
        self.voices.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_f32_i16_conversion_clamps_handles_nan_and_roundtrips() {
        assert_eq!(f32_to_i16(0.0), 0);
        assert_eq!(f32_to_i16(f32::NAN), 0);
        assert_eq!(f32_to_i16(f32::INFINITY), 0);
        assert_eq!(f32_to_i16(f32::NEG_INFINITY), 0);
        assert_eq!(f32_to_i16(1.0), i16::MAX);
        assert_eq!(f32_to_i16(2.5), i16::MAX);
        assert_eq!(f32_to_i16(-1.0), i16::MIN);
        assert_eq!(f32_to_i16(-2.5), i16::MIN);

        assert_eq!(i16_to_f32(0), 0.0);
        assert!((i16_to_f32(i16::MAX) - 1.0).abs() < 1e-6);
        assert!((i16_to_f32(i16::MIN) - (-1.0)).abs() < 1e-6);

        for &val in &[-1.0f32, -0.75, -0.25, 0.0, 0.25, 0.5, 0.9, 1.0] {
            let back = i16_to_f32(f32_to_i16(val));
            assert!((back - val).abs() < 1e-4, "val={val} back={back}");
        }
    }

    #[test]
    fn metronome_sound_presets_synthesis_and_bounds() {
        assert_eq!(MetronomeSound::ALL.len(), 5);
        assert_eq!(
            MetronomeSound::from_id("unknown"),
            MetronomeSound::Woodblock
        );
        assert_eq!(MetronomeSound::from_id(""), MetronomeSound::Woodblock);
        assert_eq!(MetronomeSound::from_id("hi-hat"), MetronomeSound::HiHat);

        let wb_hi = make_woodblock_click(true, 1.0);
        let wb_lo = make_woodblock_click(false, 1.0);
        assert_eq!(wb_hi.len(), (0.042 * SAMPLE_RATE as f32) as usize);
        assert_eq!(wb_lo.len(), wb_hi.len());

        let mut normalized_accents: Vec<Vec<f32>> = Vec::new();
        let mut spectral_signatures: Vec<(f32, f32, f32)> = Vec::new();
        let max_gain = 6.0f32;

        for &sound in MetronomeSound::ALL {
            assert_eq!(MetronomeSound::from_id(sound.id()), sound);
            assert_eq!(MetronomeSound::from_u8(sound.as_u8()), sound);
            assert!(!sound.label().is_empty());

            let hi = make_click(sound, true, 1.0);
            let lo = make_click(sound, false, 1.0);
            assert!(
                hi.len() >= (0.020 * SAMPLE_RATE as f32) as usize,
                "{} too short",
                sound.label()
            );
            assert!(
                lo.len() >= (0.020 * SAMPLE_RATE as f32) as usize,
                "{} regular too short",
                sound.label()
            );

            assert!(
                hi.iter().all(|s| s.is_finite()),
                "{} hi has non-finite",
                sound.label()
            );
            assert!(
                lo.iter().all(|s| s.is_finite()),
                "{} lo has non-finite",
                sound.label()
            );

            let hi_pk = hi.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            let lo_pk = lo.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            assert!(
                hi_pk > 0.05 && lo_pk > 0.03,
                "{} too quiet: hi={}, lo={}",
                sound.label(),
                hi_pk,
                lo_pk
            );
            assert!(
                hi_pk > lo_pk * 1.15,
                "{} accent not clearly louder than regular: {} vs {}",
                sound.label(),
                hi_pk,
                lo_pk
            );
            assert!(
                hi_pk * max_gain <= SOFT_CLAMP_LIMIT && lo_pk * max_gain <= SOFT_CLAMP_LIMIT,
                "{} clips at 6x gain: hi={}, lo={}",
                sound.label(),
                hi_pk * max_gain,
                lo_pk * max_gain
            );

            let min_n = hi.len().min(lo.len());
            let mut diff_energy = 0.0f32;
            for i in 0..min_n {
                let d = hi[i] / hi_pk - lo[i] / lo_pk;
                diff_energy += d * d;
            }
            assert!(
                diff_energy / min_n as f32 > 0.01,
                "{} accent/regular too similar",
                sound.label()
            );

            let norm: Vec<f32> = hi.iter().map(|s| s / hi_pk).collect();
            let zc = norm
                .windows(2)
                .filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0))
                .count() as f32
                / norm.len() as f32;
            let rms = (norm.iter().map(|s| s * s).sum::<f32>() / norm.len() as f32).sqrt();
            let dur_ms = hi.len() as f32 * 1000.0 / SAMPLE_RATE as f32;
            normalized_accents.push(norm);
            spectral_signatures.push((zc, rms, dur_ms));
        }

        for i in 0..normalized_accents.len() {
            for j in (i + 1)..normalized_accents.len() {
                let a = &normalized_accents[i];
                let b = &normalized_accents[j];
                let n = a.len().min(b.len());
                let dot: f32 = (0..n).map(|k| a[k] * b[k]).sum();
                let na = (0..n).map(|k| a[k] * a[k]).sum::<f32>().sqrt();
                let nb = (0..n).map(|k| b[k] * b[k]).sum::<f32>().sqrt();
                let cos = (dot / (na * nb).max(1e-6)).abs();
                let (za, _, _) = spectral_signatures[i];
                let (zb, _, _) = spectral_signatures[j];
                assert!(
                    cos < 0.65 || (za - zb).abs() > 0.02,
                    "presets {} and {} too similar (cos={:.3}, zcr={:.4} vs {:.4})",
                    MetronomeSound::ALL[i].label(),
                    MetronomeSound::ALL[j].label(),
                    cos,
                    za,
                    zb
                );
            }
        }
    }

    #[test]
    fn click_mixer_handles_delay_overlap_live_gain_and_retirement() {
        let mut mixer = ClickMixer::new();
        assert_eq!(mixer.active_voice_count(), 0);
        assert_eq!(mixer.next_sample(1.0), 0.0);

        // Non-positive or non-finite trigger gains are ignored.
        mixer.trigger(MetronomeSound::Woodblock, true, 0.0);
        mixer.trigger(MetronomeSound::Woodblock, true, -0.5);
        mixer.trigger(MetronomeSound::Woodblock, true, f32::NAN);
        assert_eq!(mixer.active_voice_count(), 0);

        // Delayed voice emits exact silence until delay elapses, then matches make_click.
        let expected = make_click(MetronomeSound::Digital, true, ACCENT_BEAT_GAIN);
        let delay = 5usize;
        mixer.trigger_delayed(MetronomeSound::Digital, true, ACCENT_BEAT_GAIN, delay);
        for _ in 0..delay {
            assert_eq!(mixer.next_sample(1.0), 0.0);
        }
        let s0 = mixer.next_sample(2.0);
        assert!((s0 - expected[0] * 2.0).abs() < 1e-6);

        // Overlapping a second voice sums cleanly and both retire after playback.
        let expected_cb = make_click(MetronomeSound::Cowbell, false, REGULAR_BEAT_GAIN);
        mixer.trigger(MetronomeSound::Cowbell, false, REGULAR_BEAT_GAIN);
        assert_eq!(mixer.active_voice_count(), 2);
        let mixed = mixer.next_sample(1.0);
        assert!((mixed - (expected[1] + expected_cb[0])).abs() < 1e-6);

        for _ in 0..(expected.len().max(expected_cb.len()) + 4) {
            let _ = mixer.next_sample(1.0);
        }
        assert_eq!(mixer.active_voice_count(), 0);

        mixer.trigger(MetronomeSound::HiHat, true, 1.0);
        assert_eq!(mixer.active_voice_count(), 1);
        mixer.clear();
        assert_eq!(mixer.active_voice_count(), 0);
    }
}
