use crate::audio_codec;
use crate::click_audio::{ACCENT_BEAT_GAIN, MetronomeSound, REGULAR_BEAT_GAIN, make_click};
use std::fs;
use std::path::Path;

pub const SR: u32 = audio_codec::SAMPLE_RATE;
pub const REC_CHUNK_FRAMES: usize = audio_codec::STREAM_CHUNK_FRAMES; // 16 ms at 48 kHz

#[derive(Clone, Debug, PartialEq)]
pub struct TakeStats {
    pub duration: f64,
    pub peak_dbfs: f64,
    pub act_rms_dbfs: f64,
    pub clips: usize,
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
    crate::util::atomic_replace_file(&tmp_f32, f32_path)
        .map_err(|e| format!("rename {}: {}", f32_path.display(), e))?;

    let tmp_wav = wav_path.with_extension("wav.tmp");
    let wav_bytes = audio_codec::encode_wav_mono_f32(mono, SR);
    fs::write(&tmp_wav, &wav_bytes).map_err(|e| format!("write {}: {}", tmp_wav.display(), e))?;
    crate::util::atomic_replace_file(&tmp_wav, wav_path)
        .map_err(|e| format!("rename {}: {}", wav_path.display(), e))?;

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

pub fn render_click_overlays(
    total_frames: usize,
    countin_times: &[f64],
    riff_beat_times: &[f64],
    sound: MetronomeSound,
) -> (Vec<f32>, Vec<f32>) {
    let hi_ci = make_click(sound, true, 1.0);
    let lo_ci = make_click(sound, false, 1.0);
    let hi_rf = make_click(sound, true, ACCENT_BEAT_GAIN);
    let lo_rf = make_click(sound, false, REGULAR_BEAT_GAIN);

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
    use std::f32::consts::PI;

    #[test]
    fn test_prefix_padding_and_slot_overlays() {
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

        // Slot overlays reflect selected preset and stay bounded at max gain.
        let max_gain = 6.0f32;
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
        let loaded_wav = audio_codec::decode_wav_stereo_f32(&wav_p).expect("load wav");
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
}
