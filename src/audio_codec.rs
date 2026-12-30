//! Pure-domain PCM audio codec trait, native FLAC/WAV fast-paths, and waveform peak binning.
//!
//! Defines the unified `AudioCodec`, `PcmStream`, and `AudioDecodeSpec` seam covering
//! duration probing, streaming PCM decoding, windowed decoding, streaming waveform
//! binning, and WAV/FLAC encoding. Owns 48 kHz mono/stereo FLAC decoding (windowed
//! and streaming), FLAC/WAV duration probing, seek-based RIFF/WAVE parsing (16/24/32-bit
//! PCM and 32-bit IEEE float), and mono/stereo 16-bit RIFF/WAVE & FLAC encoding.
//! Zero `gtk4`, `libc`, or subprocess calls.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const SAMPLE_RATE: u32 = 48_000;
pub const STREAM_CHUNK_FRAMES: usize = 768;
#[cfg(test)]
const STEREO_CHUNK_SAMPLES: usize = STREAM_CHUNK_FRAMES * 2;

/// Specification for streaming PCM decoding through [`AudioCodec`].
#[derive(Clone, Debug, PartialEq)]
pub struct AudioDecodeSpec {
    pub path: PathBuf,
    pub start_s: Option<f64>,
    pub duration_s: Option<f64>,
    pub sample_rate: u32,
    pub channels: u16,
    pub speed: f64,
    pub transpose_semitones: i32,
    pub audio_filter: Option<String>,
}

impl AudioDecodeSpec {
    /// Default unity decode spec: full file at 48 kHz interleaved stereo `f32`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            start_s: None,
            duration_s: None,
            sample_rate: SAMPLE_RATE,
            channels: 2,
            speed: 1.0,
            transpose_semitones: 0,
            audio_filter: None,
        }
    }

    pub fn with_range(mut self, start_s: Option<f64>, duration_s: Option<f64>) -> Self {
        self.start_s = start_s;
        self.duration_s = duration_s;
        self
    }

    pub fn with_sample_rate(mut self, sample_rate: u32) -> Self {
        self.sample_rate = sample_rate.max(1);
        self
    }

    // Exercised in tests; non-stereo production callers migrate in #190.
    #[allow(dead_code)]
    pub fn with_channels(mut self, channels: u16) -> Self {
        self.channels = channels.max(1);
        self
    }

    pub fn with_speed_and_transpose(mut self, speed: f64, transpose_semitones: i32) -> Self {
        self.speed = speed.clamp(0.5, 1.5);
        self.transpose_semitones = transpose_semitones.clamp(-12, 12);
        self
    }

    /// True when playback speed is 1.0x and Transpose is 0 semitones.
    pub fn is_unity(&self) -> bool {
        (self.speed - 1.0).abs() < 1e-4 && self.transpose_semitones == 0
    }

    /// Effective audio filter string, synthesizing a `rubberband` filter when
    /// speed/Transpose is non-unity and no explicit filter was provided.
    pub fn effective_audio_filter(&self) -> Option<String> {
        if let Some(ref filter) = self.audio_filter
            && !filter.is_empty()
        {
            return Some(filter.clone());
        }
        if self.is_unity() {
            return None;
        }
        let speed = self.speed.clamp(0.5, 1.5);
        let pitch = 2.0f64.powf(self.transpose_semitones as f64 / 12.0);
        Some(format!("rubberband=tempo={speed:.6}:pitch={pitch:.6}"))
    }
}

/// Streaming interleaved `f32` PCM reader yielded by [`AudioCodec::open_stream`].
pub trait PcmStream: Send {
    /// Fill `out` with up to `out.len() / channels` interleaved frames, returning
    /// the number of frames written (`0` indicates EOF).
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String>;

    /// Read the next chunk of up to `chunk_frames` stereo frames, returning `None` at EOF.
    fn next_chunk(&mut self, chunk_frames: usize) -> Result<Option<Vec<f32>>, String> {
        let frames = if chunk_frames == 0 {
            STREAM_CHUNK_FRAMES
        } else {
            chunk_frames
        };
        let mut buf = vec![0.0f32; frames * 2];
        let got = self.read_frames(&mut buf)?;
        if got == 0 {
            return Ok(None);
        }
        buf.truncate(got * 2);
        Ok(Some(buf))
    }
}

/// Unified Audio Mix codec seam owning duration probing, streaming PCM decoding,
/// windowed decoding, streaming waveform binning, and WAV/FLAC encoding.
pub trait AudioCodec: Send + Sync {
    /// Probe total duration in seconds for an audio file.
    fn probe_duration_s(&self, path: &Path) -> Result<f64, String>;

    /// Open a streaming PCM decoder matching `spec`.
    fn open_stream(&self, spec: &AudioDecodeSpec) -> Result<Box<dyn PcmStream>, String>;

    /// Decode a window of an audio file into interleaved stereo 48 kHz `f32`.
    fn decode_window_stereo_f32(
        &self,
        path: &Path,
        start_s: f64,
        duration_s: f64,
    ) -> Result<Vec<f32>, String>;

    /// Extract normalized overview waveform peaks without buffering full-song PCM.
    fn compute_waveform_peaks(
        &self,
        path: &Path,
        duration_hint_s: f64,
        bins: usize,
    ) -> Result<WaveformPeaks, String>;

    /// Encode 16-bit signed PCM samples into a RIFF/WAVE byte buffer.
    // Exercised in tests; production encoding callers migrate onto AudioCodec in #190.
    #[allow(dead_code)]
    fn encode_wav_pcm16(&self, samples_i16: &[i16], channels: u16, sample_rate: u32) -> Vec<u8> {
        encode_wav_pcm16(samples_i16, channels, sample_rate)
    }

    /// Encode 16-bit signed PCM samples (mono or interleaved stereo) into FLAC bytes.
    // Exercised in tests; production encoding callers migrate onto AudioCodec in #190.
    #[allow(dead_code)]
    fn encode_flac_pcm16(
        &self,
        samples_i16: &[i16],
        channels: u16,
        sample_rate: u32,
    ) -> Result<Vec<u8>, String> {
        encode_flac_pcm16(samples_i16, channels, sample_rate)
    }
}

/// Normalized waveform envelope bins in `[0.0, 1.0]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaveformPeaks {
    pub peaks: Vec<f32>,
    pub rms: Vec<f32>,
}

/// Compute normalized waveform peak and RMS bins from interleaved stereo `f32` PCM.
///
/// Channel-reduction semantics:
/// - **Peak** per frame is `max(|L|, |R|)`, preserving out-of-phase stereo peaks.
/// - **RMS** per frame is mono downmix `0.5 * (L + R)` accumulated in `f64`.
/// - When the global maximum peak exceeds `1e-6`, both `peaks` and `rms` are
///   normalized by `max_peak` and clamped to `[0.0, 1.0]`.
/// - `bins == 0` returns empty vectors; empty audio with `bins > 0` returns zeros.
pub fn compute_waveform_peaks(stereo_interleaved: &[f32], bins: usize) -> WaveformPeaks {
    if bins == 0 {
        return WaveformPeaks::default();
    }
    let total_frames = stereo_interleaved.len() / 2;
    if total_frames == 0 {
        return WaveformPeaks {
            peaks: vec![0.0; bins],
            rms: vec![0.0; bins],
        };
    }

    let mut peaks = vec![0.0f32; bins];
    let mut rms = vec![0.0f32; bins];
    let mut max_pk = 0.0f32;

    for b in 0..bins {
        let f0 = (b as u64 * total_frames as u64 / bins as u64) as usize;
        let f1 = (((b + 1) as u64 * total_frames as u64 / bins as u64) as usize)
            .max(f0 + 1)
            .min(total_frames);
        let mut pk = 0.0f32;
        let mut sum_sq = 0.0f64;
        let count = f1.saturating_sub(f0);
        for f in f0..f1 {
            let l = stereo_interleaved[f * 2];
            let r = stereo_interleaved[f * 2 + 1];
            let frame_pk = l.abs().max(r.abs());
            if frame_pk > pk {
                pk = frame_pk;
            }
            let mono = 0.5 * (l + r) as f64;
            sum_sq += mono * mono;
        }
        peaks[b] = pk;
        if count > 0 {
            rms[b] = (sum_sq / count as f64).sqrt() as f32;
        }
        if pk > max_pk {
            max_pk = pk;
        }
    }

    if max_pk > 1e-6 {
        let inv = 1.0 / max_pk;
        for p in &mut peaks {
            *p = (*p * inv).clamp(0.0, 1.0);
        }
        for r in &mut rms {
            *r = (*r * inv).clamp(0.0, 1.0);
        }
    }

    WaveformPeaks { peaks, rms }
}

struct SubBlock {
    start_frame: u64,
    count: u64,
    peak: f32,
    sum_sq: f64,
}

/// Memory-bounded streaming waveform binner computing normalized peak/RMS bins
/// without buffering full-song PCM in memory.
pub struct StreamingWaveformBinner {
    bins: usize,
    sub_frames: u64,
    max_blocks: usize,
    blocks: Vec<SubBlock>,
    total_frames: u64,
    cur_start: u64,
    cur_count: u64,
    cur_peak: f32,
    cur_sum_sq: f64,
}

impl StreamingWaveformBinner {
    pub fn new(bins: usize, estimated_total_frames: u64) -> Self {
        let max_blocks = (bins.saturating_mul(8)).max(64);
        let sub_frames = if bins == 0 {
            1
        } else if estimated_total_frames > 0 {
            (estimated_total_frames / max_blocks as u64).clamp(1, 256)
        } else {
            1
        };
        Self {
            bins,
            sub_frames,
            max_blocks,
            blocks: Vec::new(),
            total_frames: 0,
            cur_start: 0,
            cur_count: 0,
            cur_peak: 0.0,
            cur_sum_sq: 0.0,
        }
    }

    fn compact_blocks(&mut self) {
        let mut merged = Vec::with_capacity(self.blocks.len().div_ceil(2));
        let mut it = std::mem::take(&mut self.blocks).into_iter();
        while let Some(a) = it.next() {
            if let Some(b) = it.next() {
                merged.push(SubBlock {
                    start_frame: a.start_frame,
                    count: a.count + b.count,
                    peak: a.peak.max(b.peak),
                    sum_sq: a.sum_sq + b.sum_sq,
                });
            } else {
                merged.push(a);
            }
        }
        self.blocks = merged;
        self.sub_frames = self.sub_frames.saturating_mul(2);
    }

    pub fn push_interleaved_stereo(&mut self, stereo: &[f32]) {
        if self.bins == 0 {
            return;
        }
        for &[l, r] in stereo.as_chunks::<2>().0 {
            let frame_pk = l.abs().max(r.abs());
            if frame_pk > self.cur_peak {
                self.cur_peak = frame_pk;
            }
            let mono = 0.5 * (l + r) as f64;
            self.cur_sum_sq += mono * mono;
            self.cur_count += 1;
            self.total_frames += 1;
            if self.cur_count >= self.sub_frames {
                self.blocks.push(SubBlock {
                    start_frame: self.cur_start,
                    count: self.cur_count,
                    peak: self.cur_peak,
                    sum_sq: self.cur_sum_sq,
                });
                self.cur_start = self.total_frames;
                self.cur_count = 0;
                self.cur_peak = 0.0;
                self.cur_sum_sq = 0.0;
                if self.blocks.len() >= self.max_blocks {
                    self.compact_blocks();
                }
            }
        }
    }

    pub fn finish(mut self) -> WaveformPeaks {
        if self.cur_count > 0 {
            self.blocks.push(SubBlock {
                start_frame: self.cur_start,
                count: self.cur_count,
                peak: self.cur_peak,
                sum_sq: self.cur_sum_sq,
            });
        }
        if self.bins == 0 {
            return WaveformPeaks::default();
        }
        if self.total_frames == 0 || self.blocks.is_empty() {
            return WaveformPeaks {
                peaks: vec![0.0; self.bins],
                rms: vec![0.0; self.bins],
            };
        }
        let mut peaks = vec![0.0f32; self.bins];
        let mut rms = vec![0.0f32; self.bins];
        let mut max_pk = 0.0f32;
        let mut j = 0usize;
        for b in 0..self.bins {
            let f0 = (b as u64 * self.total_frames) / self.bins as u64;
            let f1 = (((b + 1) as u64 * self.total_frames) / self.bins as u64)
                .max(f0 + 1)
                .min(self.total_frames);
            while j < self.blocks.len() && self.blocks[j].start_frame + self.blocks[j].count <= f0 {
                j += 1;
            }
            let mut pk = 0.0f32;
            let mut sum_sq = 0.0f64;
            let mut cnt = 0u64;
            let mut k = j;
            while k < self.blocks.len() && self.blocks[k].start_frame < f1 {
                let blk = &self.blocks[k];
                if blk.peak > pk {
                    pk = blk.peak;
                }
                sum_sq += blk.sum_sq;
                cnt += blk.count;
                k += 1;
            }
            peaks[b] = pk;
            if cnt > 0 {
                rms[b] = (sum_sq / cnt as f64).sqrt() as f32;
            }
            if pk > max_pk {
                max_pk = pk;
            }
        }
        if max_pk > 1e-6 {
            let inv = 1.0 / max_pk;
            for p in &mut peaks {
                *p = (*p * inv).clamp(0.0, 1.0);
            }
            for r in &mut rms {
                *r = (*r * inv).clamp(0.0, 1.0);
            }
        }
        WaveformPeaks { peaks, rms }
    }
}

/// Probe total duration in seconds from a FLAC file's STREAMINFO header.
pub fn probe_flac_duration_s(path: &Path) -> Result<f64, String> {
    let reader = claxon::FlacReader::open(path)
        .map_err(|e| format!("FLAC open error {}: {e}", path.display()))?;
    let info = reader.streaminfo();
    let samples = info
        .samples
        .ok_or_else(|| "FLAC streaminfo missing total sample count".to_string())?;
    if info.sample_rate == 0 {
        return Err("FLAC streaminfo has 0 Hz sample rate".to_string());
    }
    Ok(samples as f64 / info.sample_rate as f64)
}

/// Decode a window of a 48 kHz mono or stereo FLAC file into interleaved stereo `f32`.
///
/// Enforces a minimum window duration of `0.5s` (matching dry DI Recording Session
/// backing decode semantics) and returns an error if zero frames are decoded.
pub fn decode_flac_window_stereo_f32(
    path: &Path,
    start_s: f64,
    duration_s: f64,
) -> Result<Vec<f32>, String> {
    let mut reader =
        claxon::FlacReader::open(path).map_err(|e| format!("open FLAC {}: {e}", path.display()))?;
    let info = reader.streaminfo();
    if info.sample_rate != SAMPLE_RATE {
        return Err(format!(
            "Expected {SAMPLE_RATE} Hz FLAC, got {} Hz in {}",
            info.sample_rate,
            path.display()
        ));
    }
    let ch = info.channels as usize;
    if ch != 1 && ch != 2 {
        return Err(format!(
            "Unsupported channel count {ch} in {}",
            path.display()
        ));
    }
    let bps = info.bits_per_sample;
    if !(8..=32).contains(&bps) {
        return Err(format!("Unsupported bit depth {bps} in {}", path.display()));
    }
    let scale = 1.0f32 / (1_u64 << (bps - 1)) as f32;
    let start_frame = (start_s.max(0.0) * SAMPLE_RATE as f64).round() as u64;
    let target_frames = (duration_s.max(0.5) * SAMPLE_RATE as f64).round() as usize;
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
            Err(e) => return Err(format!("decode FLAC {}: {e}", path.display())),
        }
    }

    if out.is_empty() {
        return Err(format!(
            "No audio frames decoded from {} at {start_s:.2}s",
            path.display()
        ));
    }
    Ok(out)
}

/// Streaming 48 kHz mono/stereo FLAC decoder yielding interleaved stereo `f32`.
pub struct FlacStereoStream {
    path: std::path::PathBuf,
    reader: claxon::FlacReader<File>,
    channels: usize,
    scale: f32,
    start_frame: u64,
    end_frame: u64,
    cur_src_frame: u64,
    read_frame: usize,
    block_buf: Vec<i32>,
    pending: Vec<f32>,
    pending_pos: usize,
    eof: bool,
}

impl FlacStereoStream {
    /// Open a FLAC stream starting at `start_s`. If `duration_s <= 0.0`, reads to EOF.
    pub fn open(path: &Path, start_s: f64, duration_s: f64) -> Result<Self, String> {
        let reader = claxon::FlacReader::open(path)
            .map_err(|e| format!("open FLAC {}: {e}", path.display()))?;
        let info = reader.streaminfo();
        if info.sample_rate != SAMPLE_RATE {
            return Err(format!(
                "Expected {SAMPLE_RATE} Hz FLAC, got {} Hz in {}",
                info.sample_rate,
                path.display()
            ));
        }
        if !matches!(info.channels, 1 | 2) {
            return Err(format!(
                "Unsupported channel count {} in {}",
                info.channels,
                path.display()
            ));
        }
        if !(8..=32).contains(&info.bits_per_sample) {
            return Err(format!(
                "Unsupported bit depth {} in {}",
                info.bits_per_sample,
                path.display()
            ));
        }
        let start_frame = (start_s.max(0.0) * SAMPLE_RATE as f64).round() as u64;
        let max_total = info.samples.unwrap_or(u64::MAX);
        let end_frame = if duration_s > 0.0 {
            let span = (duration_s * SAMPLE_RATE as f64).round() as u64;
            start_frame.saturating_add(span).min(max_total)
        } else {
            max_total
        };
        Ok(Self {
            path: path.to_path_buf(),
            reader,
            channels: info.channels as usize,
            scale: 1.0f32 / (1_u64 << (info.bits_per_sample - 1)) as f32,
            start_frame,
            end_frame,
            cur_src_frame: 0,
            read_frame: 0,
            block_buf: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
            eof: false,
        })
    }

    /// Try to open a 48 kHz mono/stereo FLAC stream. Returns `Ok(None)` when the
    /// file is unreadable, not valid FLAC, or not 48 kHz mono/stereo so callers
    /// can fall back to `ffmpeg`.
    pub fn try_open_48k_stereo(path: &Path) -> Result<Option<Self>, String> {
        let reader = match claxon::FlacReader::open(path) {
            Ok(r) => r,
            Err(_) => return Ok(None),
        };
        let info = reader.streaminfo();
        if info.sample_rate != SAMPLE_RATE
            || !matches!(info.channels, 1 | 2)
            || !(8..=32).contains(&info.bits_per_sample)
        {
            return Ok(None);
        }
        let max_total = info.samples.unwrap_or(u64::MAX);
        Ok(Some(Self {
            path: path.to_path_buf(),
            reader,
            channels: info.channels as usize,
            scale: 1.0f32 / (1_u64 << (info.bits_per_sample - 1)) as f32,
            start_frame: 0,
            end_frame: max_total,
            cur_src_frame: 0,
            read_frame: 0,
            block_buf: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
            eof: false,
        }))
    }

    fn refill(&mut self) -> Result<(), String> {
        if self.eof {
            return Ok(());
        }
        self.pending.clear();
        self.pending_pos = 0;

        let mut blocks = self.reader.blocks();
        let mut buf = std::mem::take(&mut self.block_buf);
        loop {
            if self.cur_src_frame >= self.end_frame {
                self.eof = true;
                self.block_buf = buf;
                return Ok(());
            }
            match blocks.read_next_or_eof(buf) {
                Ok(Some(block)) => {
                    let b_len = block.duration() as u64;
                    let b_end = self.cur_src_frame + b_len;
                    if b_end > self.start_frame && self.cur_src_frame < self.end_frame {
                        let s0 = self.start_frame.saturating_sub(self.cur_src_frame) as usize;
                        let s1 = (self.end_frame - self.cur_src_frame).min(b_len) as usize;
                        if self.channels == 1 {
                            let c0 = block.channel(0);
                            for &sample in &c0[s0..s1] {
                                let v = (sample as f32 * self.scale).clamp(-1.0, 1.0);
                                self.pending.push(v);
                                self.pending.push(v);
                            }
                        } else {
                            let c0 = block.channel(0);
                            let c1 = block.channel(1);
                            for i in s0..s1 {
                                self.pending
                                    .push((c0[i] as f32 * self.scale).clamp(-1.0, 1.0));
                                self.pending
                                    .push((c1[i] as f32 * self.scale).clamp(-1.0, 1.0));
                            }
                        }
                        self.cur_src_frame = b_end;
                        self.block_buf = block.into_buffer();
                        return Ok(());
                    }
                    self.cur_src_frame = b_end;
                    buf = block.into_buffer();
                }
                Ok(None) => {
                    self.eof = true;
                    self.block_buf = Vec::new();
                    return Ok(());
                }
                Err(e) => {
                    self.block_buf = Vec::new();
                    return Err(format!("decode FLAC {}: {e}", self.path.display()));
                }
            }
        }
    }

    pub fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let want_frames = out.len() / 2;
        let mut written = 0usize;
        while written < want_frames {
            if self.pending_pos >= self.pending.len() {
                self.refill()?;
                if self.pending_pos >= self.pending.len() {
                    break;
                }
            }
            let avail = (self.pending.len() - self.pending_pos) / 2;
            let take = avail.min(want_frames - written);
            let src_start = self.pending_pos;
            let src_end = src_start + take * 2;
            let dst_start = written * 2;
            let dst_end = dst_start + take * 2;
            out[dst_start..dst_end].copy_from_slice(&self.pending[src_start..src_end]);
            self.pending_pos = src_end;
            written += take;
            self.read_frame += take;
        }
        Ok(written)
    }

    pub fn next_chunk(&mut self, chunk_frames: usize) -> Result<Option<Vec<f32>>, String> {
        let frames = if chunk_frames == 0 {
            STREAM_CHUNK_FRAMES
        } else {
            chunk_frames
        };
        let mut buf = vec![0.0f32; frames * 2];
        let got = self.read_frames(&mut buf)?;
        if got == 0 {
            return Ok(None);
        }
        buf.truncate(got * 2);
        Ok(Some(buf))
    }

    #[cfg(test)]
    pub fn seek_frame(&mut self, frame: usize) -> Result<(), String> {
        let target_src = self.start_frame.saturating_add(frame as u64);
        let reader = claxon::FlacReader::open(&self.path)
            .map_err(|e| format!("reopen FLAC {}: {e}", self.path.display()))?;
        self.reader = reader;
        self.cur_src_frame = 0;
        self.pending.clear();
        self.pending_pos = 0;
        self.eof = false;
        self.read_frame = 0;

        let mut skip = target_src.saturating_sub(self.start_frame) as usize;
        let mut scratch = vec![0.0f32; STEREO_CHUNK_SAMPLES];
        while skip > 0 {
            let chunk_frames = skip.min(STREAM_CHUNK_FRAMES);
            let got = self.read_frames(&mut scratch[..chunk_frames * 2])?;
            if got == 0 {
                break;
            }
            skip -= got;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn current_frame(&self) -> usize {
        self.read_frame
    }
}

impl PcmStream for FlacStereoStream {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        FlacStereoStream::read_frames(self, out)
    }

    fn next_chunk(&mut self, chunk_frames: usize) -> Result<Option<Vec<f32>>, String> {
        FlacStereoStream::next_chunk(self, chunk_frames)
    }
}

#[derive(Clone, Copy, Debug)]
struct WavHeader {
    audio_format: u16, // 1 = PCM, 3 = IEEE float
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
    data_offset: u64,
    data_len: u64,
}

fn parse_wav_header<R: Read + Seek>(reader: &mut R) -> Result<WavHeader, String> {
    let mut riff = [0u8; 12];
    reader
        .read_exact(&mut riff)
        .map_err(|e| format!("WAV header read failed: {e}"))?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err("Not a RIFF/WAVE file".to_string());
    }

    let mut fmt_info: Option<(u16, u16, u32, u16)> = None;
    let mut data_info: Option<(u64, u64)> = None;
    let mut hdr = [0u8; 8];
    while reader.read_exact(&mut hdr).is_ok() {
        let id = &hdr[0..4];
        let size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
        let chunk_start = reader.stream_position().unwrap_or(0);
        if id == b"fmt " && size >= 16 {
            let mut fmt = [0u8; 16];
            reader
                .read_exact(&mut fmt)
                .map_err(|e| format!("WAV fmt read failed: {e}"))?;
            let audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
            let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            let bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
            fmt_info = Some((audio_format, channels, sample_rate, bits_per_sample));
        } else if id == b"data" {
            data_info = Some((chunk_start, size));
        }
        let next = chunk_start + size + (size & 1);
        reader
            .seek(SeekFrom::Start(next))
            .map_err(|e| format!("WAV seek failed: {e}"))?;
        if fmt_info.is_some() && data_info.is_some() {
            break;
        }
    }

    let (audio_format, channels, sample_rate, bits_per_sample) =
        fmt_info.ok_or_else(|| "WAV missing fmt chunk".to_string())?;
    let (data_offset, data_len) = data_info.ok_or_else(|| "WAV missing data chunk".to_string())?;
    Ok(WavHeader {
        audio_format,
        channels,
        sample_rate,
        bits_per_sample,
        data_offset,
        data_len,
    })
}

#[inline]
fn decode_wav_sample(audio_format: u16, bits_per_sample: u16, bytes: &[u8]) -> f32 {
    match (audio_format, bits_per_sample) {
        (1, 16) => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32_768.0,
        (1, 24) => {
            let raw =
                ((bytes[2] as i8 as i32) << 16) | ((bytes[1] as i32) << 8) | (bytes[0] as i32);
            raw as f32 / 8_388_608.0
        }
        (1, 32) => {
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0
        }
        (3, 32) => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).clamp(-1.0, 1.0),
        _ => 0.0,
    }
}

/// Probe total duration in seconds from a RIFF/WAVE file header without reading audio data.
pub fn probe_wav_duration_s(path: &Path) -> Result<f64, String> {
    let mut file = File::open(path).map_err(|e| format!("WAV open failed: {e}"))?;
    let fmt = parse_wav_header(&mut file)?;
    if fmt.channels == 0 || fmt.sample_rate == 0 || fmt.bits_per_sample == 0 {
        return Err("WAV has invalid format parameters".to_string());
    }
    let bytes_per_sample = (fmt.bits_per_sample / 8) as u64;
    let bytes_per_frame = bytes_per_sample * fmt.channels as u64;
    if bytes_per_frame == 0 {
        return Err("WAV has 0 bytes per frame".to_string());
    }
    let frames = fmt.data_len / bytes_per_frame;
    Ok(frames as f64 / fmt.sample_rate as f64)
}

/// Decode an entire 48 kHz WAV file (16/24/32-bit PCM or 32-bit IEEE float) into
/// interleaved stereo `f32`. Mono is upmixed `(v, v)`; 2+ channels take channels 0 and 1.
pub fn decode_wav_stereo_f32(path: &Path) -> Result<Vec<f32>, String> {
    let mut file = File::open(path).map_err(|e| format!("read WAV {}: {e}", path.display()))?;
    let fmt = parse_wav_header(&mut file).map_err(|e| format!("{}: {e}", path.display()))?;
    if fmt.sample_rate != SAMPLE_RATE {
        return Err(format!(
            "Expected {SAMPLE_RATE} Hz WAV, got {} Hz in {}",
            fmt.sample_rate,
            path.display()
        ));
    }
    let supported = match fmt.audio_format {
        1 => matches!(fmt.bits_per_sample, 16 | 24 | 32),
        3 => fmt.bits_per_sample == 32,
        _ => false,
    };
    if !supported || fmt.channels == 0 {
        return Err(format!(
            "Unsupported WAV format ({}, {}ch, {}bit) in {}",
            fmt.audio_format,
            fmt.channels,
            fmt.bits_per_sample,
            path.display()
        ));
    }
    file.seek(SeekFrom::Start(fmt.data_offset))
        .map_err(|e| format!("WAV data seek failed: {e}"))?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
    let avail_len = fmt.data_len.min(file_len.saturating_sub(fmt.data_offset));
    let mut raw = vec![0u8; avail_len as usize];
    let mut read_total = 0usize;
    while read_total < raw.len() {
        match file.read(&mut raw[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(e) => return Err(format!("read WAV {}: {e}", path.display())),
        }
    }
    let bps = (fmt.bits_per_sample / 8) as usize;
    let ch = fmt.channels as usize;
    let frame_bytes = bps * ch;
    let frames = read_total / frame_bytes;
    let mut out = Vec::with_capacity(frames * 2);
    for f in 0..frames {
        let base = f * frame_bytes;
        let l = decode_wav_sample(
            fmt.audio_format,
            fmt.bits_per_sample,
            &raw[base..base + bps],
        );
        let r = if ch >= 2 {
            decode_wav_sample(
                fmt.audio_format,
                fmt.bits_per_sample,
                &raw[base + bps..base + 2 * bps],
            )
        } else {
            l
        };
        out.push(l);
        out.push(r);
    }
    Ok(out)
}

/// Decode a window of a 48 kHz WAV file into interleaved stereo `f32`.
///
/// Enforces a minimum window duration of `0.5s` (matching dry DI Recording Session
/// backing decode semantics) and returns an error if zero frames are decoded.
pub fn decode_wav_window_stereo_f32(
    path: &Path,
    start_s: f64,
    duration_s: f64,
) -> Result<Vec<f32>, String> {
    let pcm = decode_wav_stereo_f32(path)?;
    let total_frames = pcm.len() / 2;
    let start_frame = (start_s.max(0.0) * SAMPLE_RATE as f64).round() as usize;
    let target_frames = (duration_s.max(0.5) * SAMPLE_RATE as f64).round() as usize;
    if start_frame >= total_frames || target_frames == 0 {
        return Err(format!(
            "No audio frames decoded from {} at {start_s:.2}s",
            path.display()
        ));
    }
    let end_frame = (start_frame + target_frames).min(total_frames);
    Ok(pcm[start_frame * 2..end_frame * 2].to_vec())
}

/// Streaming 48 kHz mono/stereo RIFF/WAVE decoder yielding interleaved stereo `f32`.
pub struct WavStereoStream {
    reader: BufReader<File>,
    fmt: WavHeader,
    remaining_bytes: u64,
    pending: Vec<f32>,
    pending_pos: usize,
}

impl WavStereoStream {
    /// Try to open a 48 kHz mono/stereo WAV stream (16/24/32-bit PCM or 32-bit IEEE float).
    /// Returns `Ok(None)` for unreadable, compressed, or non-48 kHz files.
    pub fn try_open_48k_stereo(path: &Path) -> Result<Option<Self>, String> {
        let mut file = match File::open(path) {
            Ok(f) => f,
            Err(_) => return Ok(None),
        };
        let fmt = match parse_wav_header(&mut file) {
            Ok(f) => f,
            Err(_) => return Ok(None),
        };
        let supported = match fmt.audio_format {
            1 => matches!(fmt.bits_per_sample, 16 | 24 | 32),
            3 => fmt.bits_per_sample == 32,
            _ => false,
        };
        if !supported || fmt.sample_rate != SAMPLE_RATE || !matches!(fmt.channels, 1 | 2) {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(fmt.data_offset))
            .map_err(|e| format!("WAV data seek failed: {e}"))?;
        Ok(Some(Self {
            reader: BufReader::new(file),
            fmt,
            remaining_bytes: fmt.data_len,
            pending: Vec::new(),
            pending_pos: 0,
        }))
    }

    pub fn next_chunk(&mut self, chunk_frames: usize) -> Result<Option<Vec<f32>>, String> {
        let bps = (self.fmt.bits_per_sample / 8) as usize;
        let ch = self.fmt.channels as usize;
        let frame_bytes = bps * ch;
        let want = if chunk_frames == 0 {
            STREAM_CHUNK_FRAMES
        } else {
            chunk_frames
        };
        let max_frames = (self.remaining_bytes / frame_bytes as u64).min(want as u64) as usize;
        if max_frames == 0 {
            return Ok(None);
        }
        let mut raw = vec![0u8; max_frames * frame_bytes];
        let mut read_total = 0;
        while read_total < raw.len() {
            match self.reader.read(&mut raw[read_total..]) {
                Ok(0) => break,
                Ok(n) => read_total += n,
                Err(e) => return Err(format!("WAV read error: {e}")),
            }
        }
        let actual_frames = read_total / frame_bytes;
        if actual_frames == 0 {
            self.remaining_bytes = 0;
            return Ok(None);
        }
        self.remaining_bytes = self
            .remaining_bytes
            .saturating_sub((actual_frames * frame_bytes) as u64);

        let mut out = Vec::with_capacity(actual_frames * 2);
        for f in 0..actual_frames {
            let base = f * frame_bytes;
            let l = decode_wav_sample(
                self.fmt.audio_format,
                self.fmt.bits_per_sample,
                &raw[base..base + bps],
            );
            let r = if ch == 1 {
                l
            } else {
                decode_wav_sample(
                    self.fmt.audio_format,
                    self.fmt.bits_per_sample,
                    &raw[base + bps..base + 2 * bps],
                )
            };
            out.push(l);
            out.push(r);
        }
        Ok(Some(out))
    }

    pub fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let want_frames = out.len() / 2;
        let mut written = 0usize;
        while written < want_frames {
            if self.pending_pos >= self.pending.len() {
                match self.next_chunk(STREAM_CHUNK_FRAMES)? {
                    Some(chunk) => {
                        self.pending = chunk;
                        self.pending_pos = 0;
                    }
                    None => break,
                }
            }
            let avail = (self.pending.len() - self.pending_pos) / 2;
            let take = avail.min(want_frames - written);
            let src_start = self.pending_pos;
            let src_end = src_start + take * 2;
            let dst_start = written * 2;
            let dst_end = dst_start + take * 2;
            out[dst_start..dst_end].copy_from_slice(&self.pending[src_start..src_end]);
            self.pending_pos = src_end;
            written += take;
        }
        Ok(written)
    }
}

impl PcmStream for WavStereoStream {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        WavStereoStream::read_frames(self, out)
    }

    fn next_chunk(&mut self, chunk_frames: usize) -> Result<Option<Vec<f32>>, String> {
        if self.pending_pos < self.pending.len() {
            let take_samples = (chunk_frames.max(1) * 2).min(self.pending.len() - self.pending_pos);
            let chunk = self.pending[self.pending_pos..self.pending_pos + take_samples].to_vec();
            self.pending_pos += take_samples;
            return Ok(Some(chunk));
        }
        WavStereoStream::next_chunk(self, chunk_frames)
    }
}

/// Encode 16-bit signed PCM samples into a RIFF/WAVE byte buffer.
pub fn encode_wav_pcm16(samples_i16: &[i16], channels: u16, sample_rate: u32) -> Vec<u8> {
    let ch = channels.max(1);
    let data_bytes = (samples_i16.len() * 2) as u32;
    let byte_rate = sample_rate * ch as u32 * 2;
    let block_align = ch * 2;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&ch.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples_i16 {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Encode interleaved stereo 16-bit PCM samples as a RIFF/WAVE byte buffer.
pub fn encode_wav_stereo_i16(samples_i16: &[i16], sample_rate: u32) -> Vec<u8> {
    encode_wav_pcm16(samples_i16, 2, sample_rate)
}

/// Encode mono `f32` samples as a 16-bit PCM RIFF/WAVE byte buffer.
pub fn encode_wav_mono_f32(mono: &[f32], sample_rate: u32) -> Vec<u8> {
    let i16_samples: Vec<i16> = mono
        .iter()
        .map(|&s| {
            if !s.is_finite() {
                0
            } else {
                (s.clamp(-1.0, 1.0) * 32_767.0) as i16
            }
        })
        .collect();
    encode_wav_pcm16(&i16_samples, 1, sample_rate)
}

/// Encode 16-bit signed PCM samples (mono or interleaved stereo) into FLAC bytes.
// Exercised in tests; production encoding callers migrate onto AudioCodec in #190.
#[allow(dead_code)]
pub fn encode_flac_pcm16(
    samples_i16: &[i16],
    channels: u16,
    sample_rate: u32,
) -> Result<Vec<u8>, String> {
    use flacenc::component::BitRepr;
    let ch = channels as usize;
    if !matches!(ch, 1 | 2) {
        return Err(format!("Unsupported FLAC channel count {ch}"));
    }
    if sample_rate == 0 {
        return Err("FLAC sample rate must be > 0".to_string());
    }
    if !samples_i16.len().is_multiple_of(ch) {
        return Err(format!(
            "FLAC sample buffer length {} is not a multiple of {ch} channels",
            samples_i16.len()
        ));
    }
    let wide: Vec<i32> = samples_i16.iter().map(|&s| s as i32).collect();
    let cfg = flacenc::config::Encoder::default();
    let verified = flacenc::error::Verify::into_verified(cfg)
        .map_err(|(_, e)| format!("FLAC encoder config error: {e:?}"))?;
    let source = flacenc::source::MemSource::from_samples(&wide, ch, 16, sample_rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&verified, source, 1024)
        .map_err(|e| format!("FLAC encode error: {e:?}"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| format!("FLAC serialize error: {e:?}"))?;
    Ok(sink.as_slice().to_vec())
}

#[cfg(test)]
pub(crate) use fake_codec::FakeAudioCodec;

#[cfg(test)]
mod fake_codec {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct FakeTrack {
        stereo_pcm: Vec<f32>,
        sample_rate: u32,
        duration_s: f64,
    }

    #[derive(Default)]
    struct FakeState {
        tracks: BTreeMap<PathBuf, FakeTrack>,
        errors: BTreeMap<PathBuf, String>,
        opened_specs: Vec<AudioDecodeSpec>,
        default_duration_s: Option<f64>,
    }

    /// Pure-domain in-memory [`AudioCodec`] test adapter that records every opened
    /// [`AudioDecodeSpec`] and serves deterministic stereo PCM without filesystem
    /// or subprocess dependencies.
    #[derive(Clone, Default)]
    pub struct FakeAudioCodec {
        state: Arc<Mutex<FakeState>>,
    }

    impl FakeAudioCodec {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn with_default_duration_s(duration_s: f64) -> Self {
            let codec = Self::new();
            codec
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .default_duration_s = Some(duration_s);
            codec
        }

        pub fn insert_stereo_track(
            &self,
            path: impl Into<PathBuf>,
            stereo_pcm: Vec<f32>,
            sample_rate: u32,
        ) {
            let sr = sample_rate.max(1);
            let duration_s = (stereo_pcm.len() / 2) as f64 / sr as f64;
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.tracks.insert(
                path.into(),
                FakeTrack {
                    stereo_pcm,
                    sample_rate: sr,
                    duration_s,
                },
            );
        }

        pub fn insert_error(&self, path: impl Into<PathBuf>, err: impl Into<String>) {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.errors.insert(path.into(), err.into());
        }

        pub fn opened_specs(&self) -> Vec<AudioDecodeSpec> {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .opened_specs
                .clone()
        }

        fn lookup(&self, path: &Path) -> Result<FakeTrack, String> {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(err) = st.errors.get(path) {
                return Err(err.clone());
            }
            st.tracks
                .get(path)
                .cloned()
                .ok_or_else(|| format!("FakeAudioCodec: missing track {}", path.display()))
        }
    }

    struct VecPcmStream {
        pcm: Vec<f32>,
        pos: usize,
    }

    impl PcmStream for VecPcmStream {
        fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
            let want_frames = out.len() / 2;
            let avail_frames = (self.pcm.len().saturating_sub(self.pos)) / 2;
            let take = want_frames.min(avail_frames);
            if take == 0 {
                return Ok(0);
            }
            let src_end = self.pos + take * 2;
            out[..take * 2].copy_from_slice(&self.pcm[self.pos..src_end]);
            self.pos = src_end;
            Ok(take)
        }
    }

    impl AudioCodec for FakeAudioCodec {
        fn probe_duration_s(&self, path: &Path) -> Result<f64, String> {
            {
                let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(err) = st.errors.get(path) {
                    return Err(err.clone());
                }
                if let Some(track) = st.tracks.get(path) {
                    return Ok(track.duration_s);
                }
                if let Some(d) = st.default_duration_s {
                    return Ok(d);
                }
            }
            Err(format!("FakeAudioCodec: missing track {}", path.display()))
        }

        fn open_stream(&self, spec: &AudioDecodeSpec) -> Result<Box<dyn PcmStream>, String> {
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.opened_specs.push(spec.clone());
            }
            let track = self.lookup(&spec.path)?;
            let total_frames = track.stereo_pcm.len() / 2;
            let start_frame = spec
                .start_s
                .map(|s| (s.max(0.0) * track.sample_rate as f64).round() as usize)
                .unwrap_or(0)
                .min(total_frames);
            let end_frame = spec
                .duration_s
                .filter(|&d| d > 0.0)
                .map(|d| {
                    let span = (d * track.sample_rate as f64).round() as usize;
                    start_frame.saturating_add(span).min(total_frames)
                })
                .unwrap_or(total_frames);
            Ok(Box::new(VecPcmStream {
                pcm: track.stereo_pcm[start_frame * 2..end_frame * 2].to_vec(),
                pos: 0,
            }))
        }

        fn decode_window_stereo_f32(
            &self,
            path: &Path,
            start_s: f64,
            duration_s: f64,
        ) -> Result<Vec<f32>, String> {
            let track = self.lookup(path)?;
            let total_frames = track.stereo_pcm.len() / 2;
            let start_frame = (start_s.max(0.0) * track.sample_rate as f64).round() as usize;
            let target_frames = (duration_s.max(0.5) * track.sample_rate as f64).round() as usize;
            if start_frame >= total_frames || target_frames == 0 {
                return Err(format!(
                    "No audio frames decoded from {} at {start_s:.2}s",
                    path.display()
                ));
            }
            let end_frame = (start_frame + target_frames).min(total_frames);
            Ok(track.stereo_pcm[start_frame * 2..end_frame * 2].to_vec())
        }

        fn compute_waveform_peaks(
            &self,
            path: &Path,
            _duration_hint_s: f64,
            bins: usize,
        ) -> Result<WaveformPeaks, String> {
            if bins == 0 {
                return Ok(WaveformPeaks::default());
            }
            let track = self.lookup(path)?;
            let mut binner =
                StreamingWaveformBinner::new(bins, (track.stereo_pcm.len() / 2) as u64);
            binner.push_interleaved_stereo(&track.stereo_pcm);
            Ok(binner.finish())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flacenc::component::BitRepr;
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "maple-audio-codec-{}-{nanos}-{name}",
            std::process::id()
        ))
    }

    fn write_flac_fixture(path: &Path, samples_i16: &[i16], channels: usize) {
        let wide: Vec<i32> = samples_i16.iter().map(|&s| s as i32).collect();
        let cfg = flacenc::config::Encoder::default();
        let verified = flacenc::error::Verify::into_verified(cfg).expect("verify flacenc config");
        let source =
            flacenc::source::MemSource::from_samples(&wide, channels, 16, SAMPLE_RATE as usize);
        let stream =
            flacenc::encode_with_fixed_block_size(&verified, source, 1024).expect("encode flac");
        let mut sink = flacenc::bitsink::ByteSink::new();
        stream.write(&mut sink).expect("serialize flac");
        fs::write(path, sink.as_slice()).expect("write flac fixture");
    }

    fn write_wav_raw(
        path: &Path,
        audio_format: u16,
        channels: u16,
        sample_rate: u32,
        bps: u16,
        extra_chunk: Option<(&[u8; 4], &[u8])>,
        payload: &[u8],
    ) {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // patched below
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&audio_format.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        let byte_rate = sample_rate * channels as u32 * (bps / 8) as u32;
        bytes.extend_from_slice(&byte_rate.to_le_bytes());
        let block_align = channels * (bps / 8);
        bytes.extend_from_slice(&block_align.to_le_bytes());
        bytes.extend_from_slice(&bps.to_le_bytes());
        if let Some((tag, body)) = extra_chunk {
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
            bytes.extend_from_slice(body);
            if body.len() % 2 == 1 {
                bytes.push(0);
            }
        }
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(payload);
        let riff_size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
        let mut f = File::create(path).expect("create wav");
        f.write_all(&bytes).expect("write wav");
    }

    #[test]
    fn flac_mono_and_stereo_probe_window_stream_and_seek() {
        let mono_path = tmp_path("mono.flac");
        let frames = 48_000usize; // 1.0s
        let mono: Vec<i16> = (0..frames)
            .map(|i| ((i as f32 * 0.05).sin() * 16_000.0) as i16)
            .collect();
        write_flac_fixture(&mono_path, &mono, 1);

        let dur = probe_flac_duration_s(&mono_path).expect("probe flac dur");
        assert!((dur - 1.0).abs() < 1e-4);

        let win = decode_flac_window_stereo_f32(&mono_path, 0.25, 0.5).expect("window decode");
        assert_eq!(win.len(), 24_000 * 2);
        // Mono is upmixed symmetrically to L and R.
        assert!((win[0] - win[1]).abs() < 1e-6);

        let mut stream = FlacStereoStream::open(&mono_path, 0.0, 0.0).expect("open stream");
        let mut chunk = vec![0.0f32; 512 * 2];
        let got = stream.read_frames(&mut chunk).expect("read frames");
        assert_eq!(got, 512);
        assert_eq!(stream.current_frame(), 512);
        assert!((chunk[0] - chunk[1]).abs() < 1e-6);

        stream.seek_frame(12_000).expect("seek");
        assert_eq!(stream.current_frame(), 12_000);
        let after_seek = stream.next_chunk(64).expect("next chunk").expect("some");
        assert_eq!(after_seek.len(), 64 * 2);
        let expected_s = mono[12_000] as f32 / 32_768.0;
        assert!((after_seek[0] - expected_s).abs() < 1e-4);

        let _ = fs::remove_file(&mono_path);
    }

    #[test]
    fn wav_16_24_32_pcm_and_f32_decode_probe_and_roundtrip() {
        // 16-bit mono with odd-sized metadata chunk
        let p16 = tmp_path("pcm16.wav");
        let mut payload16 = Vec::new();
        for s in [0i16, 16_384, -16_384, 32_767] {
            payload16.extend_from_slice(&s.to_le_bytes());
        }
        write_wav_raw(
            &p16,
            1,
            1,
            SAMPLE_RATE,
            16,
            Some((b"LIST", b"abc")),
            &payload16,
        );
        let d16 = probe_wav_duration_s(&p16).expect("probe 16");
        assert!((d16 - 4.0 / 48_000.0).abs() < 1e-9);
        let dec16 = decode_wav_stereo_f32(&p16).expect("decode 16");
        assert_eq!(dec16.len(), 8);
        assert!((dec16[2] - 0.5).abs() < 1e-4);
        assert!((dec16[2] - dec16[3]).abs() < 1e-6);
        let _ = fs::remove_file(&p16);

        // 24-bit stereo
        let p24 = tmp_path("pcm24.wav");
        let mut payload24 = Vec::new();
        let half = 4_194_304i32.to_le_bytes();
        let neg_half = (-4_194_304i32).to_le_bytes();
        payload24.extend_from_slice(&half[..3]);
        payload24.extend_from_slice(&neg_half[..3]);
        write_wav_raw(&p24, 1, 2, SAMPLE_RATE, 24, None, &payload24);
        let dec24 = decode_wav_stereo_f32(&p24).expect("decode 24");
        assert_eq!(dec24.len(), 2);
        assert!((dec24[0] - 0.5).abs() < 1e-5);
        assert!((dec24[1] + 0.5).abs() < 1e-5);
        let _ = fs::remove_file(&p24);

        // 32-bit PCM stereo
        let p32 = tmp_path("pcm32.wav");
        let mut payload32 = Vec::new();
        payload32.extend_from_slice(&1_073_741_824i32.to_le_bytes());
        payload32.extend_from_slice(&(-1_073_741_824i32).to_le_bytes());
        write_wav_raw(&p32, 1, 2, SAMPLE_RATE, 32, None, &payload32);
        let dec32 = decode_wav_stereo_f32(&p32).expect("decode 32");
        assert!((dec32[0] - 0.5).abs() < 1e-6);
        assert!((dec32[1] + 0.5).abs() < 1e-6);
        let _ = fs::remove_file(&p32);

        // 32-bit IEEE float stereo (clamps > 1.0)
        let pf = tmp_path("f32.wav");
        let mut payloadf = Vec::new();
        payloadf.extend_from_slice(&1.5f32.to_le_bytes());
        payloadf.extend_from_slice(&(-0.25f32).to_le_bytes());
        write_wav_raw(&pf, 3, 2, SAMPLE_RATE, 32, None, &payloadf);
        let mut stream = WavStereoStream::try_open_48k_stereo(&pf)
            .expect("open f32")
            .expect("supported");
        let chunk = stream.next_chunk(16).expect("chunk").expect("some");
        assert_eq!(chunk, vec![1.0, -0.25]);
        assert!(stream.next_chunk(16).expect("eof").is_none());
        let _ = fs::remove_file(&pf);

        // Mono & stereo 16-bit WAV encode-then-decode roundtrip
        let pm_rt = tmp_path("rt_mono.wav");
        let mono_src = [0.0f32, 0.5, -0.5, 1.0, f32::NAN];
        fs::write(&pm_rt, encode_wav_mono_f32(&mono_src, SAMPLE_RATE)).expect("write mono rt");
        let mono_dec = decode_wav_stereo_f32(&pm_rt).expect("decode mono rt");
        assert_eq!(mono_dec.len(), 10);
        assert!((mono_dec[2] - 0.5).abs() < 1e-3);
        assert!((mono_dec[4] + 0.5).abs() < 1e-3);
        assert!((mono_dec[8]).abs() < 1e-6); // NaN encoded as 0
        let _ = fs::remove_file(&pm_rt);

        let ps_rt = tmp_path("rt_stereo.wav");
        let stereo_src = [16_384i16, -16_384, 0, 32_767];
        fs::write(&ps_rt, encode_wav_stereo_i16(&stereo_src, SAMPLE_RATE))
            .expect("write stereo rt");
        let stereo_dec = decode_wav_stereo_f32(&ps_rt).expect("decode stereo rt");
        assert_eq!(stereo_dec.len(), 4);
        assert!((stereo_dec[0] - 0.5).abs() < 1e-4);
        assert!((stereo_dec[1] + 0.5).abs() < 1e-4);
        let _ = fs::remove_file(&ps_rt);
    }

    #[test]
    fn compute_waveform_peaks_preserves_out_of_phase_stereo_and_normalizes() {
        assert_eq!(
            compute_waveform_peaks(&[1.0, 1.0], 0),
            WaveformPeaks::default()
        );
        let empty = compute_waveform_peaks(&[], 4);
        assert_eq!(empty.peaks, vec![0.0; 4]);
        assert_eq!(empty.rms, vec![0.0; 4]);

        // Out-of-phase stereo (L = +0.5, R = -0.5): peak is preserved (normalized 1.0),
        // while mono downmix RMS is 0.0.
        let out_of_phase = [0.5f32, -0.5, 0.5, -0.5, 0.0, 0.0, 0.0, 0.0];
        let wp = compute_waveform_peaks(&out_of_phase, 2);
        assert_eq!(wp.peaks.len(), 2);
        assert!((wp.peaks[0] - 1.0).abs() < 1e-6);
        assert!((wp.peaks[1] - 0.0).abs() < 1e-6);
        assert!((wp.rms[0]).abs() < 1e-6);
        assert!((wp.rms[1]).abs() < 1e-6);
    }

    #[test]
    fn streaming_waveform_binner_matches_batch_and_handles_edge_cases() {
        let mut b_zero = StreamingWaveformBinner::new(0, 100);
        b_zero.push_interleaved_stereo(&[0.5, 0.5]);
        assert_eq!(b_zero.finish(), WaveformPeaks::default());

        let b_empty = StreamingWaveformBinner::new(4, 0);
        let empty = b_empty.finish();
        assert_eq!(empty.peaks, vec![0.0; 4]);
        assert_eq!(empty.rms, vec![0.0; 4]);

        let frames = 2048usize;
        let mut pcm = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let (l, r) = if i < 512 {
                (0.25, 0.25)
            } else if i < 1024 {
                (0.5, -0.5)
            } else if i < 1536 {
                (0.0, 0.0)
            } else {
                let s = ((i as f32) * 0.1).sin() * 0.4;
                (s, s)
            };
            pcm.push(l);
            pcm.push(r);
        }
        let batch = compute_waveform_peaks(&pcm, 16);
        for est in [frames as u64, 64, 1_000_000] {
            let mut binner = StreamingWaveformBinner::new(16, est);
            for chunk in pcm.chunks(130) {
                binner.push_interleaved_stereo(chunk);
            }
            let streamed = binner.finish();
            assert_eq!(streamed.peaks.len(), 16);
            assert_eq!(streamed.rms.len(), 16);
            for i in 0..16 {
                assert!(
                    (streamed.peaks[i] - batch.peaks[i]).abs() <= 0.02,
                    "est={est} bin={i} peak mismatch: {} vs {}",
                    streamed.peaks[i],
                    batch.peaks[i]
                );
                assert!(
                    (streamed.rms[i] - batch.rms[i]).abs() <= 0.02,
                    "est={est} bin={i} rms mismatch: {} vs {}",
                    streamed.rms[i],
                    batch.rms[i]
                );
            }
        }
    }

    #[test]
    fn fake_audio_codec_and_flac_encoding_roundtrip() {
        let codec = FakeAudioCodec::new();
        let path = PathBuf::from("virtual/full.opus");
        let frames = SAMPLE_RATE as usize; // 1.0s
        let mut pcm = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = if i < frames / 2 { 0.25 } else { 0.75 };
            pcm.push(v);
            pcm.push(-v);
        }
        codec.insert_stereo_track(&path, pcm, SAMPLE_RATE);

        let dur = codec.probe_duration_s(&path).expect("probe fake dur");
        assert!((dur - 1.0).abs() < 1e-6);

        let spec = AudioDecodeSpec::new(&path)
            .with_range(Some(0.5), Some(0.25))
            .with_channels(2)
            .with_speed_and_transpose(0.85, -2);
        assert!(!spec.is_unity());
        assert!(
            spec.effective_audio_filter()
                .is_some_and(|f| f.starts_with("rubberband="))
        );
        let mut stream = codec.open_stream(&spec).expect("open fake stream");
        let chunk = stream.next_chunk(64).expect("chunk").expect("some");
        assert_eq!(chunk.len(), 64 * 2);
        assert!((chunk[0] - 0.75).abs() < 1e-6);
        assert!((chunk[1] + 0.75).abs() < 1e-6);
        assert_eq!(codec.opened_specs().len(), 1);
        assert_eq!(codec.opened_specs()[0], spec);

        let win = codec
            .decode_window_stereo_f32(&path, 0.5, 0.2)
            .expect("fake window");
        assert_eq!(win.len(), (SAMPLE_RATE / 2) as usize * 2);

        let peaks = codec
            .compute_waveform_peaks(&path, 1.0, 8)
            .expect("fake peaks");
        assert_eq!(peaks.peaks.len(), 8);
        assert!(peaks.peaks[0] < peaks.peaks[7]);

        // WAV & FLAC encoding roundtrip through the trait seam.
        let src_i16: Vec<i16> = (0..2048)
            .map(|i| ((i as f32 * 0.05).sin() * 16_000.0) as i16)
            .collect();
        let wav_bytes = codec.encode_wav_pcm16(&src_i16, 2, SAMPLE_RATE);
        let wav_path = tmp_path("codec_roundtrip.wav");
        fs::write(&wav_path, &wav_bytes).expect("write wav");
        let wav_dur = probe_wav_duration_s(&wav_path).expect("probe encoded wav");
        assert!((wav_dur - 1024.0 / SAMPLE_RATE as f64).abs() < 1e-6);
        let _ = fs::remove_file(&wav_path);

        let flac_bytes = codec
            .encode_flac_pcm16(&src_i16, 2, SAMPLE_RATE)
            .expect("encode flac");
        let flac_path = tmp_path("codec_roundtrip.flac");
        fs::write(&flac_path, &flac_bytes).expect("write flac");
        let decoded_dur = probe_flac_duration_s(&flac_path).expect("probe encoded flac");
        assert!((decoded_dur - 1024.0 / SAMPLE_RATE as f64).abs() < 1e-6);
        let _ = fs::remove_file(&flac_path);

        // Error injection.
        let bad = PathBuf::from("virtual/missing.opus");
        codec.insert_error(&bad, "corrupt fixture");
        assert!(
            codec
                .probe_duration_s(&bad)
                .unwrap_err()
                .contains("corrupt fixture")
        );
    }
}
