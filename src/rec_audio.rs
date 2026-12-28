use crate::gp_parser::PlaybackSlot;
use std::f32::consts::PI;
use std::fs;
use std::io::Write;
use std::path::Path;

pub const SR: u32 = 48_000;
pub const REC_CHUNK_FRAMES: usize = 768; // 16 ms at 48 kHz

#[derive(Clone, Debug, PartialEq)]
pub struct TakeStats {
    pub duration: f64,
    pub peak_dbfs: f64,
    pub act_rms_dbfs: f64,
    pub clips: usize,
}

#[derive(Clone, Debug)]
pub struct WaveformPeaks {
    pub peaks: Vec<f32>,
    pub rms: Vec<f32>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct PreparedSlotLayout {
    pub prefix_frames: usize,
    pub total_frames: usize,
    pub entry_frame: usize,
    pub entry_s: f64,
    pub orig_entry_s: f64,
    pub prefix_s: f64,
    pub total_s: f64,
    pub riff_frames: usize,
    pub riff_s: f64,
    pub bpm: f64,
    pub beat_s: f64,
    pub countin_overlay: Vec<f32>,
    pub riff_overlay: Vec<f32>,
    pub countin_times: Vec<f64>,
    pub riff_beat_times: Vec<f64>,
    pub sound: MetronomeSound,
}

pub fn slice_slots_for_window(
    slots: &[PlaybackSlot],
    start_s: f64,
    end_s: f64,
) -> Vec<PlaybackSlot> {
    slots
        .iter()
        .filter(|s| s.end_time > start_s + 0.05 && s.start_time < end_s - 0.05)
        .enumerate()
        .map(|(i, s)| {
            let mut c = s.clone();
            c.slot_idx = i;
            c
        })
        .collect()
}

pub fn load_flac_window_stereo_f32(
    path: &Path,
    start_s: f64,
    duration_s: f64,
) -> Result<Vec<f32>, String> {
    let mut reader = claxon::FlacReader::open(path)
        .map_err(|e| format!("open FLAC {}: {}", path.display(), e))?;
    let info = reader.streaminfo();
    if info.sample_rate != SR {
        return Err(format!(
            "Expected {} Hz FLAC, got {} Hz in {}",
            SR,
            info.sample_rate,
            path.display()
        ));
    }
    let ch = info.channels as usize;
    if ch != 1 && ch != 2 {
        return Err(format!(
            "Unsupported channel count {} in {}",
            ch,
            path.display()
        ));
    }
    let bps = info.bits_per_sample;
    if bps != 16 && bps != 24 {
        return Err(format!(
            "Unsupported bit depth {} in {}",
            bps,
            path.display()
        ));
    }
    let scale = 1.0f32 / (1i64 << (bps - 1)) as f32;
    let start_frame = (start_s.max(0.0) * SR as f64).round() as u64;
    let target_frames = (duration_s.max(0.5) * SR as f64).round() as usize;
    let end_frame = start_frame + target_frames as u64;

    let mut out = Vec::with_capacity(target_frames * 2);
    let mut blocks = reader.blocks();
    let mut buf = Vec::new();
    let mut cur_frame: u64 = 0;

    loop {
        match blocks.read_next_or_eof(buf) {
            Ok(Some(block)) => {
                let b_len = block.duration() as u64;
                let b_end = cur_frame + b_len;
                if b_end > start_frame && cur_frame < end_frame {
                    let s0 = start_frame.saturating_sub(cur_frame) as usize;
                    let s1 = (end_frame - cur_frame).min(b_len) as usize;
                    if ch == 1 {
                        let c0 = block.channel(0);
                        for &sample in &c0[s0..s1] {
                            let v = (sample as f32 * scale).clamp(-1.0, 1.0);
                            out.push(v);
                            out.push(v);
                        }
                    } else {
                        let c0 = block.channel(0);
                        let c1 = block.channel(1);
                        for i in s0..s1 {
                            out.push((c0[i] as f32 * scale).clamp(-1.0, 1.0));
                            out.push((c1[i] as f32 * scale).clamp(-1.0, 1.0));
                        }
                    }
                }
                cur_frame = b_end;
                buf = block.into_buffer();
                if cur_frame >= end_frame {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => return Err(format!("decode FLAC {}: {}", path.display(), e)),
        }
    }
    if out.is_empty() {
        return Err(format!(
            "No audio frames decoded from {} at {:.2}s",
            path.display(),
            start_s
        ));
    }
    Ok(out)
}

struct WavFmt {
    audio_format: u16,
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
    data_offset: usize,
    data_size: usize,
}

fn parse_wav_header(bytes: &[u8], path: &Path) -> Result<WavFmt, String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(format!("Invalid WAV header in {}", path.display()));
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    let mut data_info: Option<(usize, usize)> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let payload = pos + 8;
        if payload > bytes.len() {
            break;
        }
        let avail = size.min(bytes.len() - payload);
        if id == b"fmt " && avail >= 16 {
            let af = u16::from_le_bytes([bytes[payload], bytes[payload + 1]]);
            let ch = u16::from_le_bytes([bytes[payload + 2], bytes[payload + 3]]);
            let sr = u32::from_le_bytes([
                bytes[payload + 4],
                bytes[payload + 5],
                bytes[payload + 6],
                bytes[payload + 7],
            ]);
            let bps = u16::from_le_bytes([bytes[payload + 14], bytes[payload + 15]]);
            fmt = Some((af, ch, sr, bps));
        } else if id == b"data" {
            data_info = Some((payload, avail));
        }
        let step = size + (size & 1);
        pos = payload.saturating_add(step);
    }
    let (audio_format, channels, sample_rate, bits_per_sample) =
        fmt.ok_or_else(|| format!("Missing fmt chunk in {}", path.display()))?;
    let (data_offset, data_size) =
        data_info.ok_or_else(|| format!("Missing data chunk in {}", path.display()))?;
    Ok(WavFmt {
        audio_format,
        channels,
        sample_rate,
        bits_per_sample,
        data_offset,
        data_size,
    })
}

pub fn probe_wav_duration(path: &Path) -> Result<f64, String> {
    let bytes = fs::read(path).map_err(|e| format!("read WAV {}: {}", path.display(), e))?;
    let hdr = parse_wav_header(&bytes, path)?;
    let frame_bytes = (hdr.channels as usize) * ((hdr.bits_per_sample as usize) / 8);
    if frame_bytes == 0 || hdr.sample_rate == 0 {
        return Err(format!("Invalid WAV format in {}", path.display()));
    }
    Ok((hdr.data_size / frame_bytes) as f64 / hdr.sample_rate as f64)
}

pub fn load_wav_stereo_f32(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read WAV {}: {}", path.display(), e))?;
    let hdr = parse_wav_header(&bytes, path)?;
    if hdr.sample_rate != SR {
        return Err(format!(
            "Expected {} Hz WAV, got {} Hz in {}",
            SR,
            hdr.sample_rate,
            path.display()
        ));
    }
    let ch = hdr.channels as usize;
    if ch == 0 {
        return Err(format!("Zero channels in {}", path.display()));
    }
    let bps = hdr.bits_per_sample;
    let sw = (bps / 8) as usize;
    if sw == 0 {
        return Err(format!("Invalid sample width in {}", path.display()));
    }
    let frame_bytes = ch * sw;
    let data = &bytes[hdr.data_offset..hdr.data_offset + hdr.data_size];
    let n_frames = data.len() / frame_bytes;
    let mut out = Vec::with_capacity(n_frames * 2);

    let decode_sample = |s: &[u8]| -> Result<f32, String> {
        match (hdr.audio_format, bps) {
            (1, 16) => Ok(i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0),
            (1, 24) => {
                let raw = (s[0] as i32) | ((s[1] as i32) << 8) | ((s[2] as i32) << 16);
                let signed = if raw & 0x80_0000 != 0 {
                    raw | !0xff_ffff
                } else {
                    raw
                };
                Ok(signed as f32 / 8_388_608.0)
            }
            (1, 32) => Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0),
            (3, 32) => Ok(f32::from_le_bytes([s[0], s[1], s[2], s[3]]).clamp(-1.0, 1.0)),
            (af, b) => Err(format!(
                "Unsupported WAV format={} bits={} in {}",
                af,
                b,
                path.display()
            )),
        }
    };

    for f in 0..n_frames {
        let base = f * frame_bytes;
        let l = decode_sample(&data[base..base + sw])?;
        let r = if ch >= 2 {
            decode_sample(&data[base + sw..base + 2 * sw])?
        } else {
            l
        };
        out.push(l);
        out.push(r);
    }
    Ok(out)
}

pub fn load_mono_f32(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read f32 {}: {}", path.display(), e))?;
    let n = bytes.len() / 4;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let b = i * 4;
        out.push(f32::from_le_bytes([
            bytes[b],
            bytes[b + 1],
            bytes[b + 2],
            bytes[b + 3],
        ]));
    }
    Ok(out)
}

pub fn compute_take_stats(mono: &[f32]) -> TakeStats {
    if mono.is_empty() {
        return TakeStats {
            duration: 0.0,
            peak_dbfs: -99.0,
            act_rms_dbfs: -99.0,
            clips: 0,
        };
    }
    let mut max_abs = 0.0f64;
    let mut clips = 0usize;
    for &s in mono {
        let a = (s as f64).abs();
        if a > max_abs {
            max_abs = a;
        }
        if a >= 0.999 {
            clips += 1;
        }
    }
    let peak_dbfs = 20.0 * (max_abs + 1e-12).log10();

    let win = (0.1 * SR as f64) as usize;
    let hop = win / 2;
    let mut rms_sum = 0.0f64;
    let mut rms_cnt = 0usize;
    let mut i = 0usize;
    while i < mono.len().saturating_sub(win).max(1) {
        let end = (i + win).min(mono.len());
        if end > i {
            let mut sq = 0.0f64;
            for &s in &mono[i..end] {
                let d = s as f64;
                sq += d * d;
            }
            let r = (sq / (end - i) as f64 + 1e-12).sqrt();
            if 20.0 * r.log10() > -55.0 {
                rms_sum += r;
                rms_cnt += 1;
            }
        }
        i += hop.max(1);
    }
    let act_rms_dbfs = if rms_cnt > 0 {
        20.0 * ((rms_sum / rms_cnt as f64) + 1e-12).log10()
    } else {
        -99.0
    };
    let round1 = |v: f64| (v * 10.0).round() / 10.0;
    let round3 = |v: f64| (v * 1000.0).round() / 1000.0;
    TakeStats {
        duration: round3(mono.len() as f64 / SR as f64),
        peak_dbfs: round1(peak_dbfs),
        act_rms_dbfs: round1(act_rms_dbfs),
        clips,
    }
}

pub fn save_mono_f32_and_wav(
    f32_path: &Path,
    wav_path: &Path,
    mono: &[f32],
) -> Result<TakeStats, String> {
    if let Some(parent) = f32_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }
    if let Some(parent) = wav_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }

    let tmp_f32 = f32_path.with_extension("f32.tmp");
    {
        let mut buf = Vec::with_capacity(mono.len() * 4);
        for &s in mono {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        fs::write(&tmp_f32, &buf).map_err(|e| format!("write {}: {}", tmp_f32.display(), e))?;
    }
    fs::rename(&tmp_f32, f32_path).map_err(|e| format!("rename {}: {}", f32_path.display(), e))?;

    let tmp_wav = wav_path.with_extension("wav.tmp");
    {
        let data_bytes = (mono.len() * 2) as u32;
        let riff_size = 36u32.saturating_add(data_bytes);
        let mut f = fs::File::create(&tmp_wav)
            .map_err(|e| format!("create {}: {}", tmp_wav.display(), e))?;
        let mut hdr = [0u8; 44];
        hdr[0..4].copy_from_slice(b"RIFF");
        hdr[4..8].copy_from_slice(&riff_size.to_le_bytes());
        hdr[8..12].copy_from_slice(b"WAVE");
        hdr[12..16].copy_from_slice(b"fmt ");
        hdr[16..20].copy_from_slice(&16u32.to_le_bytes());
        hdr[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
        hdr[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
        hdr[24..28].copy_from_slice(&SR.to_le_bytes());
        hdr[28..32].copy_from_slice(&(SR * 2).to_le_bytes());
        hdr[32..34].copy_from_slice(&2u16.to_le_bytes());
        hdr[34..36].copy_from_slice(&16u16.to_le_bytes());
        hdr[36..40].copy_from_slice(b"data");
        hdr[40..44].copy_from_slice(&data_bytes.to_le_bytes());
        f.write_all(&hdr)
            .map_err(|e| format!("write wav hdr: {}", e))?;

        let mut pcm = Vec::with_capacity(mono.len() * 2);
        for &s in mono {
            let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
            pcm.extend_from_slice(&v.to_le_bytes());
        }
        f.write_all(&pcm)
            .map_err(|e| format!("write wav data: {}", e))?;
    }
    fs::rename(&tmp_wav, wav_path).map_err(|e| format!("rename {}: {}", wav_path.display(), e))?;

    Ok(compute_take_stats(mono))
}

pub fn detect_entry_and_bpm(stereo_interleaved: &[f32]) -> (f64, f64) {
    let n_frames = stereo_interleaved.len() / 2;
    let hop = 240usize; // 5 ms
    let n_hops = n_frames / hop;
    if n_hops < 200 {
        return (0.0, 110.0);
    }
    let mut mono = Vec::with_capacity(n_hops * hop);
    for i in 0..(n_hops * hop) {
        mono.push(0.5 * (stereo_interleaved[i * 2] + stereo_interleaved[i * 2 + 1]));
    }
    let mut env = vec![0.0f32; n_hops];
    let mut max_env = 0.0f32;
    for (h, env_slot) in env.iter_mut().enumerate().take(n_hops) {
        let base = h * hop;
        let mut sq = 0.0f32;
        for &s in &mono[base..base + hop] {
            sq += s * s;
        }
        let r = (sq / hop as f32).sqrt();
        *env_slot = r;
        if r > max_env {
            max_env = r;
        }
    }
    let thr = 0.15 * if max_env > 0.0 { max_env } else { 1.0 };
    let entry_s = env
        .iter()
        .position(|&v| v > thr)
        .map(|idx| (idx * hop) as f64 / SR as f64)
        .unwrap_or(0.0);

    let mut att = vec![0.0f32; n_hops];
    let mut prev = mono[0];
    for (h, att_slot) in att.iter_mut().enumerate().take(n_hops) {
        let base = h * hop;
        let mut sq = 0.0f32;
        for &s in &mono[base..base + hop] {
            let d = s - prev;
            prev = s;
            sq += d * d;
        }
        *att_slot = (sq / hop as f32).sqrt();
    }
    let mut da = Vec::with_capacity(n_hops.saturating_sub(1));
    for h in 1..n_hops {
        da.push((att[h] - att[h - 1]).max(0.0));
    }
    let start_h = (((entry_s + 0.2) * SR as f64) / hop as f64) as usize;
    let start_h = start_h.min(da.len().saturating_sub(1));
    let seg = &da[start_h..];
    if seg.len() < ((2.0 * SR as f64) / hop as f64) as usize {
        return (((entry_s * 1000.0).round() / 1000.0), 110.0);
    }
    let lo = ((0.35 * SR as f64) / hop as f64) as usize;
    let hi = (((0.85 * SR as f64) / hop as f64) as usize).min(seg.len().saturating_sub(1));
    if hi <= lo {
        return (((entry_s * 1000.0).round() / 1000.0), 110.0);
    }
    let mut best_lag = lo;
    let mut best_ac = f32::NEG_INFINITY;
    for lag in lo..hi {
        let mut sum = 0.0f32;
        let limit = seg.len() - lag;
        for i in 0..limit {
            sum += seg[i] * seg[i + lag];
        }
        if sum > best_ac {
            best_ac = sum;
            best_lag = lag;
        }
    }
    let bpm = (60.0 / ((best_lag * hop) as f64 / SR as f64) * 10.0).round() / 10.0;
    (
        ((entry_s * 1000.0).round() / 1000.0),
        bpm.clamp(50.0, 220.0),
    )
}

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
    let sr = SR as f32;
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

pub fn compute_waveform_bins(stereo_interleaved: &[f32], bins: usize) -> WaveformPeaks {
    let n_frames = stereo_interleaved.len() / 2;
    let bins = bins.max(1);
    let mut peaks = vec![0.0f32; bins];
    let mut rms = vec![0.0f32; bins];
    if n_frames == 0 {
        return WaveformPeaks { peaks, rms };
    }
    let mut max_pk = 0.0f32;
    for b in 0..bins {
        let i0 = (b * n_frames) / bins;
        let i1 = (((b + 1) * n_frames) / bins).max(i0 + 1).min(n_frames);
        let mut pk = 0.0f32;
        let mut sq = 0.0f32;
        for f in i0..i1 {
            let m = 0.5 * (stereo_interleaved[f * 2] + stereo_interleaved[f * 2 + 1]);
            let a = m.abs();
            if a > pk {
                pk = a;
            }
            sq += m * m;
        }
        peaks[b] = pk;
        rms[b] = (sq / (i1 - i0) as f32).sqrt();
        if pk > max_pk {
            max_pk = pk;
        }
    }
    if max_pk > 1e-6 {
        let inv = 1.0 / max_pk;
        for p in &mut peaks {
            *p *= inv;
        }
        for r in &mut rms {
            *r *= inv;
        }
    }
    WaveformPeaks { peaks, rms }
}

pub fn render_click_overlays(
    total_frames: usize,
    countin_times: &[f64],
    riff_beat_times: &[f64],
    sound: MetronomeSound,
) -> (Vec<f32>, Vec<f32>) {
    let hi_ci = make_click(sound, true, 1.0);
    let lo_ci = make_click(sound, false, 1.0);
    let hi_rf = make_click(sound, true, 0.68);
    let lo_rf = make_click(sound, false, 0.58);

    let mut countin_overlay = vec![0.0f32; total_frames * 2];
    for (k, &ts) in countin_times.iter().enumerate() {
        let idx = (ts * SR as f64).round() as isize;
        let clk = if k == 0 { &hi_ci } else { &lo_ci };
        if idx >= 0 && (idx as usize) + clk.len() < total_frames {
            let start = idx as usize;
            for (j, &s) in clk.iter().enumerate() {
                let o = (start + j) * 2;
                countin_overlay[o] += s;
                countin_overlay[o + 1] += s;
            }
        }
    }

    let mut riff_overlay = vec![0.0f32; total_frames * 2];
    for (k, &ts) in riff_beat_times.iter().enumerate() {
        let idx = (ts * SR as f64).round() as usize;
        let clk = if k % 4 == 0 { &hi_rf } else { &lo_rf };
        if idx + clk.len() >= total_frames {
            break;
        }
        for (j, &s) in clk.iter().enumerate() {
            let o = (idx + j) * 2;
            riff_overlay[o] += s;
            riff_overlay[o + 1] += s;
        }
    }

    (countin_overlay, riff_overlay)
}

pub fn rebuild_slot_overlays(
    layout: &PreparedSlotLayout,
    sound: MetronomeSound,
) -> PreparedSlotLayout {
    let (countin_overlay, riff_overlay) = render_click_overlays(
        layout.total_frames,
        &layout.countin_times,
        &layout.riff_beat_times,
        sound,
    );
    let mut updated = layout.clone();
    updated.countin_overlay = countin_overlay;
    updated.riff_overlay = riff_overlay;
    updated.sound = sound;
    updated
}

pub fn prepare_slot_timing(
    raw_frames: usize,
    orig_entry_s: f64,
    bpm: f64,
    count_in_beats: usize,
    sound: MetronomeSound,
) -> PreparedSlotLayout {
    let bpm = bpm.clamp(30.0, 260.0);
    let beat_s = 60.0 / bpm;
    let orig_entry_s = orig_entry_s.max(0.0);
    let need_lead_s = count_in_beats as f64 * beat_s + 0.04;
    let prefix_s = (need_lead_s - orig_entry_s).max(0.0);
    let prefix_frames = (prefix_s * SR as f64).round() as usize;
    let total_frames = raw_frames.saturating_add(prefix_frames).max(1);
    let entry_frame = ((orig_entry_s + prefix_s) * SR as f64)
        .round()
        .clamp(0.0, (total_frames - 1) as f64) as usize;
    let entry_s = entry_frame as f64 / SR as f64;
    let total_s = total_frames as f64 / SR as f64;
    let riff_frames = total_frames.saturating_sub(entry_frame);
    let riff_s = riff_frames as f64 / SR as f64;

    let max_click_len = make_click(sound, true, 1.0)
        .len()
        .max(make_click(sound, false, 1.0).len());

    let mut countin_times = Vec::new();
    for k in (-(count_in_beats as isize))..0 {
        let ts = entry_s + k as f64 * beat_s;
        let idx = (ts * SR as f64).round() as isize;
        let clk_len = if k == -(count_in_beats as isize) {
            make_click(sound, true, 1.0).len()
        } else {
            make_click(sound, false, 1.0).len()
        };
        if idx >= 0 && (idx as usize) + clk_len < total_frames {
            countin_times.push(ts);
        }
    }

    let mut riff_beat_times = Vec::new();
    let mut k = 0usize;
    loop {
        let ts = entry_s + k as f64 * beat_s;
        let idx = (ts * SR as f64).round() as usize;
        if idx + max_click_len >= total_frames {
            break;
        }
        riff_beat_times.push(ts);
        k += 1;
    }

    let (countin_overlay, riff_overlay) =
        render_click_overlays(total_frames, &countin_times, &riff_beat_times, sound);

    PreparedSlotLayout {
        prefix_frames,
        total_frames,
        entry_frame,
        entry_s,
        orig_entry_s,
        prefix_s,
        total_s,
        riff_frames,
        riff_s,
        bpm,
        beat_s,
        countin_overlay,
        riff_overlay,
        countin_times,
        riff_beat_times,
        sound,
    }
}

pub fn pad_backing_with_prefix(
    raw_stereo: &[f32],
    prefix_frames: usize,
    total_frames: usize,
) -> Vec<f32> {
    let mut out = vec![0.0f32; total_frames * 2];
    let dst_start = prefix_frames.min(total_frames) * 2;
    let max_copy = out.len().saturating_sub(dst_start);
    let copy_len = raw_stereo.len().min(max_copy);
    out[dst_start..dst_start + copy_len].copy_from_slice(&raw_stereo[..copy_len]);
    out
}

#[allow(dead_code)]
pub fn build_take_preview_stereo(
    take_mono: &[f32],
    mix_backing: Option<(&[f32], usize, f32)>,
) -> Vec<f32> {
    let n = take_mono.len();
    let mut out = Vec::with_capacity(n * 2);
    for (i, &s) in take_mono.iter().enumerate() {
        let boosted = (s * 2.8).tanh() * 0.90;
        let (mut l, mut r) = (boosted, boosted);
        if let Some((backing, offset_frame, vol)) = mix_backing {
            let b_idx = (offset_frame + i) * 2;
            if b_idx + 1 < backing.len() {
                let g = 0.55 * vol;
                l += backing[b_idx] * g;
                r += backing[b_idx + 1] * g;
            }
        }
        out.push(l.clamp(-0.98, 0.98));
        out.push(r.clamp(-0.98, 0.98));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_make_woodblock_click_and_prefix_padding() {
        let hi = make_woodblock_click(true, 1.0);
        let lo = make_woodblock_click(false, 1.0);
        assert_eq!(hi.len(), (0.042 * SR as f32) as usize);
        assert_eq!(lo.len(), hi.len());
        let hi_pk = hi.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        let lo_pk = lo.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(hi_pk > lo_pk);

        // At 120 BPM (0.5s/beat), 4 beats need 2.04s Count-In; Recording Start at 0.5s requires ~1.54s prefix
        let raw_frames = SR as usize * 10;
        let layout = prepare_slot_timing(raw_frames, 0.5, 120.0, 4, MetronomeSound::Woodblock);
        assert!(layout.prefix_s > 1.5 && layout.prefix_s < 1.6);
        assert_eq!(layout.countin_times.len(), 4);
        assert_eq!(layout.total_frames, raw_frames + layout.prefix_frames);
        let raw = vec![0.25f32; raw_frames * 2];
        let padded = pad_backing_with_prefix(&raw, layout.prefix_frames, layout.total_frames);
        assert_eq!(padded.len(), layout.total_frames * 2);
        assert_eq!(padded[0], 0.0);
        assert!((padded[layout.prefix_frames * 2] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_metronome_sound_presets_synthesis_and_bounds() {
        assert_eq!(MetronomeSound::ALL.len(), 5);
        assert_eq!(
            MetronomeSound::from_id("unknown"),
            MetronomeSound::Woodblock
        );
        assert_eq!(MetronomeSound::from_id(""), MetronomeSound::Woodblock);
        assert_eq!(MetronomeSound::from_id("hi-hat"), MetronomeSound::HiHat);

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
                hi.len() >= (0.020 * SR as f32) as usize,
                "{} too short",
                sound.label()
            );
            assert!(
                lo.len() >= (0.020 * SR as f32) as usize,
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
                hi_pk * max_gain <= 0.98 && lo_pk * max_gain <= 0.98,
                "{} clips at 6x gain: hi={}, lo={}",
                sound.label(),
                hi_pk * max_gain,
                lo_pk * max_gain
            );

            // Distinctness between accent and regular waveform shape/energy.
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

            // Timbre signature: (zero-crossing rate, RMS/peak crest inverse, length in ms).
            let norm: Vec<f32> = hi.iter().map(|s| s / hi_pk).collect();
            let zc = norm
                .windows(2)
                .filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0))
                .count() as f32
                / norm.len() as f32;
            let rms = (norm.iter().map(|s| s * s).sum::<f32>() / norm.len() as f32).sqrt();
            let dur_ms = hi.len() as f32 * 1000.0 / SR as f32;
            normalized_accents.push(norm);
            spectral_signatures.push((zc, rms, dur_ms));
        }

        // Every pair of presets must be timbrally distinct (low max cosine / clear L2 delta).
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

        // Slot overlays reflect selected preset and stay bounded at max gain.
        let raw_frames = SR as usize * 6;
        let wb = prepare_slot_timing(raw_frames, 0.5, 120.0, 4, MetronomeSound::Woodblock);
        let hh = prepare_slot_timing(raw_frames, 0.5, 120.0, 4, MetronomeSound::HiHat);
        assert_ne!(wb.countin_overlay, hh.countin_overlay);
        assert_ne!(wb.riff_overlay, hh.riff_overlay);
        let wb_rebuilt = rebuild_slot_overlays(&wb, MetronomeSound::HiHat);
        assert_eq!(wb_rebuilt.countin_overlay, hh.countin_overlay);
        assert_eq!(wb_rebuilt.riff_overlay, hh.riff_overlay);
        let ci_pk = hh
            .countin_overlay
            .iter()
            .map(|s| s.abs())
            .fold(0.0f32, f32::max);
        let rf_pk = hh
            .riff_overlay
            .iter()
            .map(|s| s.abs())
            .fold(0.0f32, f32::max);
        assert!(ci_pk * max_gain <= 0.98 && rf_pk * max_gain <= 0.98);
    }

    #[test]
    fn test_save_and_load_wav_roundtrip_and_stats() {
        let dir = std::env::temp_dir().join(format!("bias_rec_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let f32_p = dir.join("take.f32");
        let wav_p = dir.join("take.wav");
        let mut mono = Vec::with_capacity(SR as usize);
        for i in 0..SR as usize {
            let t = i as f32 / SR as f32;
            mono.push(0.5 * (2.0 * PI * 110.0 * t).sin());
        }
        mono[100] = 1.0; // 1 clip
        let stats = save_mono_f32_and_wav(&f32_p, &wav_p, &mono).expect("save");
        assert!((stats.duration - 1.0).abs() < 0.002);
        assert!(stats.peak_dbfs > -0.2);
        assert!(stats.act_rms_dbfs > -10.0 && stats.act_rms_dbfs < -7.0);
        assert_eq!(stats.clips, 1);

        let loaded_f32 = load_mono_f32(&f32_p).expect("load f32");
        assert_eq!(loaded_f32.len(), mono.len());
        let loaded_wav = load_wav_stereo_f32(&wav_p).expect("load wav");
        assert_eq!(loaded_wav.len(), mono.len() * 2);
        assert!((loaded_wav[1000 * 2] - mono[1000]).abs() < 1e-3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_detect_entry_and_bpm() {
        let total = SR as usize * 8;
        let mut stereo = vec![0.0f32; total * 2];
        // Click bursts starting at 1.0s every 0.5s (120 BPM)
        for beat in 0..12 {
            let start = SR as usize + beat * (SR as usize / 2);
            for j in 0..1200 {
                if start + j < total {
                    let v = 0.8
                        * (-(j as f32) / 200.0).exp()
                        * (2.0 * PI * 220.0 * j as f32 / SR as f32).sin();
                    stereo[(start + j) * 2] = v;
                    stereo[(start + j) * 2 + 1] = v;
                }
            }
        }
        let (entry_s, bpm) = detect_entry_and_bpm(&stereo);
        assert!((entry_s - 1.0).abs() < 0.08, "entry_s={}", entry_s);
        assert!((bpm - 120.0).abs() < 4.0, "bpm={}", bpm);
    }

    #[test]
    fn test_build_take_preview_alignment() {
        let take = vec![0.0f32; 100];
        let mut backing = vec![0.0f32; 400];
        backing[120 * 2] = 0.5;
        backing[120 * 2 + 1] = 0.5;
        // offset = 100 -> frame 20 of take aligns with frame 120 of backing
        let out = build_take_preview_stereo(&take, Some((&backing, 100, 1.0)));
        assert!((out[20 * 2] - 0.5 * 0.55).abs() < 1e-4);
        assert_eq!(out[0], 0.0);
    }

    #[test]
    fn test_slice_slots_for_window() {
        let mk = |idx, s, e| PlaybackSlot {
            slot_idx: idx,
            measure_idx: idx,
            bar_number: (idx + 1) as i32,
            pass_num: 1,
            beat_quarters: 4.0,
            nominal_duration: 2.0,
            start_time: s,
            end_time: e,
        };
        let slots = vec![
            mk(0, 0.0, 2.0),
            mk(1, 2.0, 4.0),
            mk(2, 4.0, 6.0),
            mk(3, 6.0, 8.0),
        ];
        let sliced = slice_slots_for_window(&slots, 2.0, 6.0);
        assert_eq!(sliced.len(), 2);
        assert_eq!(sliced[0].slot_idx, 0);
        assert_eq!(sliced[0].bar_number, 2);
        assert_eq!(sliced[1].slot_idx, 1);
        assert_eq!(sliced[1].bar_number, 3);
    }

    #[test]
    fn test_real_flac_window_decode() {
        let p = Path::new("/home/mito/Documents/BIAS-FX2/songs/my-medicine/full.flac");
        if p.is_file() {
            let win = load_flac_window_stereo_f32(p, 48.225, 2.0).expect("decode flac window");
            assert_eq!(win.len(), SR as usize * 2 * 2);
            let pk = win.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            assert!(pk > 0.01);
        }
    }
}
