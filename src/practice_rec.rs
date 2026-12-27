//! Pure-Rust Play-mode Practice Recording engine, rolling 3-pass store,
//! single-clock 48 kHz stereo `BackingSource` seam, and live A/B review mixer.
//!
//! Domain, DSP, and session state logic contain zero `gtk4`, `libc`, or direct
//! `std::process::Command` usage; `ffmpeg` is isolated behind `FfmpegBackingSource`.

use crate::audio_io::{
    AudioPlayback, BiasPortStatus, PlaybackProfile, PlaybackStream, WetAudioHub, WetEvent,
    WetSubscription,
};
use crate::audio_settings::AudioMixSettings;
use crate::practice_groove::{analyze_groove_stereo, GrooveAnalysis};
use crate::prefs::clamp_practice_latency_ms;
use crate::rec_audio::WaveformPeaks;
use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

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
pub const TEMP_FILE_PREFIX: &str = "fretline-practice-pass-";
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

    pub fn is_unity(&self) -> bool {
        (self.speed - 1.0).abs() < 1e-4 && self.transpose == 0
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

#[inline]
fn f32_to_i16(s: f32) -> i16 {
    if !s.is_finite() {
        0
    } else {
        (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
    }
}

#[inline]
fn i16_to_f32(s: i16) -> f32 {
    s as f32 / 32768.0
}

// ---------------------------------------------------------------------------
// Bounded pass storage (<= 60 s RAM i16 stereo; > 60 s RAII temp PCM file)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassStorageKind {
    Ram,
    TempFile,
}

pub fn practice_temp_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// Remove stale practice pass temp files left behind by crashed sessions.
pub fn sweep_stale_temp_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with(TEMP_FILE_PREFIX)
            && (name_str.ends_with(".pcm") || name_str.ends_with(".wav"))
            && fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

pub struct TempPassFile {
    path: PathBuf,
}

impl TempPassFile {
    fn create_in_dir(dir: &Path) -> Result<(Self, File), String> {
        fs::create_dir_all(dir)
            .map_err(|e| format!("create practice temp dir {}: {e}", dir.display()))?;
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            "{}{}-{}.pcm",
            TEMP_FILE_PREFIX,
            std::process::id(),
            seq
        ));
        let file = File::create(&path)
            .map_err(|e| format!("create practice temp file {}: {e}", path.display()))?;
        Ok((Self { path }, file))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempPassFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub enum PassAudio {
    Ram(Vec<i16>),
    TempFile { file: TempPassFile, frames: usize },
}

impl PassAudio {
    #[allow(dead_code)]
    pub fn from_stereo_f32(samples: &[f32]) -> Result<Self, String> {
        Self::from_stereo_f32_in_dir(samples, &practice_temp_dir())
    }

    pub fn from_stereo_f32_in_dir(samples: &[f32], dir: &Path) -> Result<Self, String> {
        let frames = samples.len() / CHANNELS;
        let usable = frames * CHANNELS;
        if frames <= RAM_STORAGE_MAX_FRAMES {
            let mut pcm = Vec::with_capacity(usable);
            for &s in &samples[..usable] {
                pcm.push(f32_to_i16(s));
            }
            Ok(PassAudio::Ram(pcm))
        } else {
            let (temp, mut file) = TempPassFile::create_in_dir(dir)?;
            let mut bytes = Vec::with_capacity(16384);
            for chunk in samples[..usable].chunks(4096) {
                bytes.clear();
                for &s in chunk {
                    bytes.extend_from_slice(&f32_to_i16(s).to_le_bytes());
                }
                file.write_all(&bytes)
                    .map_err(|e| format!("write practice temp file: {e}"))?;
            }
            file.flush()
                .map_err(|e| format!("flush practice temp file: {e}"))?;
            Ok(PassAudio::TempFile { file: temp, frames })
        }
    }

    pub fn frames(&self) -> usize {
        match self {
            PassAudio::Ram(v) => v.len() / CHANNELS,
            PassAudio::TempFile { frames, .. } => *frames,
        }
    }

    pub fn duration_s(&self) -> f64 {
        self.frames() as f64 / SAMPLE_RATE as f64
    }

    pub fn storage_kind(&self) -> PassStorageKind {
        match self {
            PassAudio::Ram(_) => PassStorageKind::Ram,
            PassAudio::TempFile { .. } => PassStorageKind::TempFile,
        }
    }

    #[allow(dead_code)]
    pub fn temp_path(&self) -> Option<&Path> {
        match self {
            PassAudio::Ram(_) => None,
            PassAudio::TempFile { file, .. } => Some(file.path()),
        }
    }

    /// Reads up to `max_frames` interleaved stereo frames starting at `start_frame`.
    pub fn read_frames_f32(
        &self,
        start_frame: usize,
        max_frames: usize,
        out: &mut Vec<f32>,
    ) -> Result<usize, String> {
        out.clear();
        let total = self.frames();
        if start_frame >= total || max_frames == 0 {
            return Ok(0);
        }
        let count = (total - start_frame).min(max_frames);
        match self {
            PassAudio::Ram(pcm) => {
                let s0 = start_frame * CHANNELS;
                let s1 = s0 + count * CHANNELS;
                out.reserve(count * CHANNELS);
                for &s in &pcm[s0..s1] {
                    out.push(i16_to_f32(s));
                }
                Ok(count)
            }
            PassAudio::TempFile { file, .. } => {
                let mut f = File::open(file.path())
                    .map_err(|e| format!("open practice temp file: {e}"))?;
                let byte_offset = (start_frame * CHANNELS * 2) as u64;
                f.seek(SeekFrom::Start(byte_offset))
                    .map_err(|e| format!("seek practice temp file: {e}"))?;
                let byte_len = count * CHANNELS * 2;
                let mut buf = vec![0u8; byte_len];
                f.read_exact(&mut buf)
                    .map_err(|e| format!("read practice temp file: {e}"))?;
                out.reserve(count * CHANNELS);
                for pair in buf.as_chunks::<2>().0 {
                    let sample = i16::from_le_bytes([pair[0], pair[1]]);
                    out.push(i16_to_f32(sample));
                }
                Ok(count)
            }
        }
    }

    pub fn to_stereo_f32(&self) -> Result<Vec<f32>, String> {
        let mut out = Vec::new();
        self.read_frames_f32(0, self.frames(), &mut out)?;
        Ok(out)
    }
}

pub fn compute_waveform_peaks_f32(stereo_interleaved: &[f32], bins: usize) -> WaveformPeaks {
    let frames = stereo_interleaved.len() / CHANNELS;
    if frames == 0 || bins == 0 {
        return WaveformPeaks {
            peaks: vec![0.0; bins],
            rms: vec![0.0; bins],
        };
    }
    let mut peaks = vec![0.0f32; bins];
    let mut rms = vec![0.0f32; bins];
    let mut max_pk = 1e-6f32;
    for b in 0..bins {
        let f0 = (b * frames) / bins;
        let f1 = (((b + 1) * frames) / bins).max(f0 + 1).min(frames);
        let mut pk = 0.0f32;
        let mut sum_sq = 0.0f64;
        let mut n = 0usize;
        for f in f0..f1 {
            let l = stereo_interleaved[f * 2];
            let r = stereo_interleaved[f * 2 + 1];
            let mono = 0.5 * (l + r);
            let mag = l.abs().max(r.abs());
            if mag > pk {
                pk = mag;
            }
            sum_sq += (mono as f64) * (mono as f64);
            n += 1;
        }
        peaks[b] = pk;
        rms[b] = if n > 0 {
            (sum_sq / n as f64).sqrt() as f32
        } else {
            0.0
        };
        if pk > max_pk {
            max_pk = pk;
        }
    }
    for b in 0..bins {
        peaks[b] = (peaks[b] / max_pk).clamp(0.0, 1.0);
        rms[b] = (rms[b] / max_pk).clamp(0.0, 1.0);
    }
    WaveformPeaks { peaks, rms }
}

// ---------------------------------------------------------------------------
// Rolling 3-pass store (ephemeral per active Song)
// ---------------------------------------------------------------------------

pub struct PracticePass {
    pub id: u64,
    pub label: String,
    pub scope: PracticeScope,
    pub locked: LockedPlaybackSettings,
    pub latency_offset_ms: i32,
    #[allow(dead_code)]
    pub duration_s: f64,
    pub frames: usize,
    pub peaks: WaveformPeaks,
    pub groove: GrooveAnalysis,
    pub audio: PassAudio,
}

impl PracticePass {
    #[allow(clippy::too_many_arguments)] // single pass-builder constructor with explicit inputs
    pub fn build(
        id: u64,
        label: String,
        scope: PracticeScope,
        locked: LockedPlaybackSettings,
        latency_offset_ms: i32,
        stereo_f32: &[f32],
        beat_times_song_s: &[f64],
        temp_dir: &Path,
    ) -> Result<Self, String> {
        let clamped_lat = clamp_practice_latency_ms(latency_offset_ms);
        let audio = PassAudio::from_stereo_f32_in_dir(stereo_f32, temp_dir)?;
        let frames = audio.frames();
        let duration_s = audio.duration_s();
        let peaks = compute_waveform_peaks_f32(stereo_f32, DEFAULT_WAVEFORM_BINS);
        let groove = analyze_groove_stereo(
            stereo_f32,
            beat_times_song_s,
            scope.start_s(),
            scope.end_s(),
            locked.speed,
            clamped_lat,
        );
        Ok(Self {
            id,
            label,
            scope,
            locked,
            latency_offset_ms: clamped_lat,
            duration_s,
            frames,
            peaks,
            groove,
            audio,
        })
    }

    pub fn set_latency_offset_ms(
        &mut self,
        offset_ms: i32,
        beat_times_song_s: &[f64],
    ) -> Result<(), String> {
        let clamped = clamp_practice_latency_ms(offset_ms);
        let pcm = self.audio.to_stereo_f32()?;
        self.latency_offset_ms = clamped;
        self.groove = analyze_groove_stereo(
            &pcm,
            beat_times_song_s,
            self.scope.start_s(),
            self.scope.end_s(),
            self.locked.speed,
            clamped,
        );
        Ok(())
    }

    pub fn auto_align_latency(&mut self, beat_times_song_s: &[f64]) -> Result<Option<i32>, String> {
        let Some(auto_ms) = self.groove.auto_latency_ms else {
            return Ok(None);
        };
        self.set_latency_offset_ms(auto_ms, beat_times_song_s)?;
        Ok(Some(auto_ms))
    }
}

pub struct PracticePassStore {
    passes: Vec<PracticePass>,
    next_id: u64,
    active_song: Option<String>,
    selected_id: Option<u64>,
}

impl Default for PracticePassStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PracticePassStore {
    pub fn new() -> Self {
        Self {
            passes: Vec::new(),
            next_id: 1,
            active_song: None,
            selected_id: None,
        }
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn relabel(&mut self) {
        for (i, pass) in self.passes.iter_mut().enumerate() {
            pass.label = format!("Pass {}", i + 1);
        }
    }

    pub fn push(&mut self, pass: PracticePass) -> u64 {
        let id = pass.id;
        self.passes.push(pass);
        while self.passes.len() > MAX_PASSES {
            // Drops oldest pass immediately, cleaning up any temp PCM file.
            self.passes.remove(0);
        }
        self.relabel();
        self.selected_id = Some(id);
        id
    }

    pub fn clear(&mut self) {
        self.passes.clear();
        self.selected_id = None;
    }

    pub fn on_song_switch(&mut self, slug: &str) {
        if self.active_song.as_deref() != Some(slug) {
            self.clear();
            self.active_song = Some(slug.to_string());
        }
    }

    pub fn passes(&self) -> &[PracticePass] {
        &self.passes
    }

    pub fn len(&self) -> usize {
        self.passes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.passes.is_empty()
    }

    pub fn selected_id(&self) -> Option<u64> {
        self.selected_id
    }

    pub fn selected(&self) -> Option<&PracticePass> {
        let id = self.selected_id?;
        self.passes.iter().find(|p| p.id == id)
    }

    pub fn selected_mut(&mut self) -> Option<&mut PracticePass> {
        let id = self.selected_id?;
        self.passes.iter_mut().find(|p| p.id == id)
    }

    pub fn select_by_id(&mut self, id: u64) -> bool {
        if self.passes.iter().any(|p| p.id == id) {
            self.selected_id = Some(id);
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Single-clock 48 kHz stereo BackingSource seam
// ---------------------------------------------------------------------------

pub trait BackingSource: Send {
    /// Reads interleaved stereo f32 frames into `out`.
    /// Returns the number of stereo frames written (`0` at EOF).
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String>;
    fn seek_frame(&mut self, frame: usize) -> Result<(), String>;
    #[allow(dead_code)]
    fn current_frame(&self) -> usize;
}

pub trait BackingSourceFactory: Send + Sync {
    fn open(
        &self,
        mix_mode: &str,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
    ) -> Result<Box<dyn BackingSource>, String>;
}

#[cfg(test)]
pub struct FakeBackingSource {
    pcm: Vec<f32>,
    cursor_frame: usize,
}

#[cfg(test)]
impl FakeBackingSource {
    pub fn new(pcm: Vec<f32>) -> Self {
        Self {
            pcm,
            cursor_frame: 0,
        }
    }
}

#[cfg(test)]
impl BackingSource for FakeBackingSource {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let max_frames = out.len() / CHANNELS;
        let total_frames = self.pcm.len() / CHANNELS;
        if self.cursor_frame >= total_frames || max_frames == 0 {
            return Ok(0);
        }
        let n = (total_frames - self.cursor_frame).min(max_frames);
        let s0 = self.cursor_frame * CHANNELS;
        let s1 = s0 + n * CHANNELS;
        out[..n * CHANNELS].copy_from_slice(&self.pcm[s0..s1]);
        self.cursor_frame += n;
        Ok(n)
    }

    fn seek_frame(&mut self, frame: usize) -> Result<(), String> {
        let total_frames = self.pcm.len() / CHANNELS;
        self.cursor_frame = frame.min(total_frames);
        Ok(())
    }

    fn current_frame(&self) -> usize {
        self.cursor_frame
    }
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
pub struct BackingOpenRecord {
    pub mix_mode: String,
    pub start_s: f64,
    pub duration_s: f64,
    pub locked: LockedPlaybackSettings,
}

#[cfg(test)]
#[derive(Clone, Default)]
pub struct FakeBackingSourceFactory {
    mixes: Arc<std::sync::Mutex<BTreeMap<String, Vec<f32>>>>,
    opens: Arc<std::sync::Mutex<Vec<BackingOpenRecord>>>,
}

#[cfg(test)]
impl FakeBackingSourceFactory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_mix(&self, mode: &str, stereo_pcm: Vec<f32>) {
        self.mixes
            .lock()
            .unwrap()
            .insert(mode.to_string(), stereo_pcm);
    }

    pub fn open_history(&self) -> Vec<BackingOpenRecord> {
        self.opens.lock().unwrap().clone()
    }
}

#[cfg(test)]
impl BackingSourceFactory for FakeBackingSourceFactory {
    fn open(
        &self,
        mix_mode: &str,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
    ) -> Result<Box<dyn BackingSource>, String> {
        self.opens.lock().unwrap().push(BackingOpenRecord {
            mix_mode: mix_mode.to_string(),
            start_s,
            duration_s,
            locked,
        });
        let pcm = self
            .mixes
            .lock()
            .unwrap()
            .get(mix_mode)
            .cloned()
            .ok_or_else(|| format!("unknown fake mix mode: {mix_mode}"))?;
        Ok(Box::new(FakeBackingSource::new(pcm)))
    }
}

/// Chunk-streaming FLAC `BackingSource` for unity playback (`Speed == 100%`, `Transpose == 0`).
pub struct ClaxonBackingSource {
    path: PathBuf,
    base_start_frame: u64,
    end_frame: u64,
    cursor_frame: usize,
    channels: usize,
    scale: f32,
    reader: claxon::FlacReader<File>,
    pending: Vec<f32>,
    pending_pos: usize,
    abs_frame: u64,
}

impl ClaxonBackingSource {
    pub fn open(path: &Path, start_s: f64, duration_s: f64) -> Result<Self, String> {
        let reader = claxon::FlacReader::open(path)
            .map_err(|e| format!("open FLAC {}: {e}", path.display()))?;
        let info = reader.streaminfo();
        if info.sample_rate != SAMPLE_RATE {
            return Err(format!(
                "Expected {} Hz FLAC, got {} Hz in {}",
                SAMPLE_RATE,
                info.sample_rate,
                path.display()
            ));
        }
        let channels = info.channels as usize;
        if channels != 1 && channels != 2 {
            return Err(format!(
                "Unsupported channel count {} in {}",
                channels,
                path.display()
            ));
        }
        if info.bits_per_sample != 16 && info.bits_per_sample != 24 {
            return Err(format!(
                "Unsupported bit depth {} in {}",
                info.bits_per_sample,
                path.display()
            ));
        }
        let scale = 1.0f32 / (1i64 << (info.bits_per_sample - 1)) as f32;
        let base_start_frame = (start_s.max(0.0) * SAMPLE_RATE as f64).round() as u64;
        let span_frames = (duration_s.max(0.0) * SAMPLE_RATE as f64).round() as u64;
        let end_frame = if span_frames > 0 {
            base_start_frame.saturating_add(span_frames)
        } else {
            info.samples.unwrap_or(u64::MAX)
        };
        Ok(Self {
            path: path.to_path_buf(),
            base_start_frame,
            end_frame,
            cursor_frame: 0,
            channels,
            scale,
            reader,
            pending: Vec::new(),
            pending_pos: 0,
            abs_frame: 0,
        })
    }

    fn refill(&mut self, target_abs_frame: u64) -> Result<bool, String> {
        self.pending.clear();
        self.pending_pos = 0;
        if self.abs_frame >= self.end_frame {
            return Ok(false);
        }
        let mut buf = Vec::new();
        loop {
            let mut blocks = self.reader.blocks();
            match blocks.read_next_or_eof(buf) {
                Ok(Some(block)) => {
                    let b_len = block.duration() as u64;
                    let b_end = self.abs_frame + b_len;
                    if b_end > target_abs_frame && self.abs_frame < self.end_frame {
                        let s0 = target_abs_frame.saturating_sub(self.abs_frame) as usize;
                        let s1 = (self.end_frame - self.abs_frame).min(b_len) as usize;
                        if self.channels == 1 {
                            let c0 = block.channel(0);
                            for &s in &c0[s0..s1] {
                                let v = (s as f32 * self.scale).clamp(-1.0, 1.0);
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
                        self.abs_frame = b_end;
                        return Ok(!self.pending.is_empty());
                    }
                    self.abs_frame = b_end;
                    buf = block.into_buffer();
                    if self.abs_frame >= self.end_frame {
                        return Ok(false);
                    }
                }
                Ok(None) => return Ok(false),
                Err(e) => return Err(format!("decode FLAC {}: {e}", self.path.display())),
            }
        }
    }
}

impl BackingSource for ClaxonBackingSource {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let want_frames = out.len() / CHANNELS;
        let mut written = 0usize;
        while written < want_frames {
            let avail_frames = (self.pending.len() - self.pending_pos) / CHANNELS;
            if avail_frames == 0 {
                let target = self.base_start_frame.saturating_add(
                    self.cursor_frame.saturating_add(written) as u64,
                );
                if !self.refill(target)? {
                    break;
                }
                continue;
            }
            let take = avail_frames.min(want_frames - written);
            let dst0 = written * CHANNELS;
            let src0 = self.pending_pos;
            out[dst0..dst0 + take * CHANNELS]
                .copy_from_slice(&self.pending[src0..src0 + take * CHANNELS]);
            self.pending_pos += take * CHANNELS;
            written += take;
        }
        self.cursor_frame += written;
        Ok(written)
    }

    fn seek_frame(&mut self, frame: usize) -> Result<(), String> {
        let reader = claxon::FlacReader::open(&self.path)
            .map_err(|e| format!("reopen FLAC {}: {e}", self.path.display()))?;
        self.reader = reader;
        self.pending.clear();
        self.pending_pos = 0;
        self.abs_frame = 0;
        self.cursor_frame = frame;
        Ok(())
    }

    fn current_frame(&self) -> usize {
        self.cursor_frame
    }
}

/// Real file-backed factory selecting `ClaxonBackingSource` at unity speed/transpose
/// and `FfmpegBackingSource` (`rubberband`) whenever speed or transpose is modified.
pub struct FileBackingSourceFactory {
    tracks: BTreeMap<String, PathBuf>,
}

impl FileBackingSourceFactory {
    pub fn new(tracks: BTreeMap<String, PathBuf>) -> Self {
        Self { tracks }
    }
}

impl BackingSourceFactory for FileBackingSourceFactory {
    fn open(
        &self,
        mix_mode: &str,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
    ) -> Result<Box<dyn BackingSource>, String> {
        let path = self
            .tracks
            .get(mix_mode)
            .ok_or_else(|| format!("Audio Mix FLAC not found for mode '{mix_mode}'"))?;
        if locked.is_unity() {
            Ok(Box::new(ClaxonBackingSource::open(
                path, start_s, duration_s,
            )?))
        } else {
            Ok(Box::new(FfmpegBackingSource::open(
                path, start_s, duration_s, locked,
            )?))
        }
    }
}

// ---------------------------------------------------------------------------
// Practice Session state machine (capture lifecycle, BIAS drop recovery, review)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineState {
    Idle,
    CountIn {
        silent: bool,
        remaining_frames: usize,
    },
    Capturing {
        scope_is_loop: bool,
        pass_index: usize,
        frames_captured: usize,
    },
    BiasUnavailable {
        message: String,
    },
    Reviewing {
        paused: bool,
        frame: usize,
        total_frames: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureStopReason {
    UserStopped,
    SongEnded,
    BiasDisconnected,
    SongSwitched,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PracticeEvent {
    StateChanged(EngineState),
    CountInTick {
        beat_index: usize,
        accent: bool,
        silent: bool,
    },
    CountInComplete,
    MetronomeTick {
        time_s: f64,
        accent: bool,
    },
    Playhead {
        song_pos_s: f64,
        pass_frame: usize,
    },
    SceneCue {
        song_pos_s: f64,
    },
    PassCompleted {
        pass_id: u64,
        label: String,
        frames: usize,
        storage: PassStorageKind,
    },
    CaptureStopped {
        reason: CaptureStopReason,
        saved_passes: usize,
    },
    BiasStatusBanner {
        message: Option<String>,
    },
    ReviewFrame {
        frame: usize,
        total_frames: usize,
        song_pos_s: f64,
    },
    ReviewEnded,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct CaptureConfig {
    pub song_slug: String,
    pub song_duration_s: f64,
    pub scope: PracticeScope,
    pub playhead_s: f64,
    pub locked: LockedPlaybackSettings,
    pub mix_mode: String,
    pub latency_offset_ms: i32,
    pub beat_times_song_s: Vec<f64>,
    pub count_in_frames: usize,
    pub count_in_beat_frames: usize,
    pub silent_count_in: bool,
}

struct ActiveCapture {
    config: CaptureConfig,
    resolved_scope: PracticeScope,
    target_pass_frames: usize,
    count_in_remaining: usize,
    count_in_next_beat_idx: usize,
    in_progress_pcm: Vec<f32>,
    completed_this_capture: usize,
    next_beat_idx: usize,
    last_scene_cue_s: f64,
}

struct ActiveReview {
    pass_id: u64,
    scope: PracticeScope,
    locked: LockedPlaybackSettings,
    mix_mode: String,
    backing: Box<dyn BackingSource>,
    cursor_frame: usize,
    total_frames: usize,
    paused: bool,
    scratch_mix: Vec<f32>,
    scratch_rec: Vec<f32>,
    scratch_out: Vec<f32>,
}

pub struct PracticeSession {
    store: PracticePassStore,
    state: EngineState,
    mixer: MixerParams,
    temp_dir: PathBuf,
    active_capture: Option<ActiveCapture>,
    active_review: Option<ActiveReview>,
}

impl Default for PracticeSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PracticeSession {
    pub fn new() -> Self {
        Self::with_temp_dir(practice_temp_dir())
    }

    pub fn with_temp_dir(temp_dir: PathBuf) -> Self {
        Self {
            store: PracticePassStore::new(),
            state: EngineState::Idle,
            mixer: MixerParams::default(),
            temp_dir,
            active_capture: None,
            active_review: None,
        }
    }

    pub fn state(&self) -> &EngineState {
        &self.state
    }

    pub fn store(&self) -> &PracticePassStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut PracticePassStore {
        &mut self.store
    }

    pub fn mixer(&self) -> &MixerParams {
        &self.mixer
    }

    pub fn mixer_mut(&mut self) -> &mut MixerParams {
        &mut self.mixer
    }

    /// Hook for Speed Ramp: returns `true` while Count-In or capture is active.
    pub fn speed_lock_active(&self) -> bool {
        self.active_capture.is_some()
    }

    /// Hook for Speed Ramp: returns the locked playback speed during capture.
    pub fn locked_speed(&self) -> Option<f64> {
        self.active_capture
            .as_ref()
            .map(|c| c.config.locked.speed)
    }

    #[allow(dead_code)]
    pub fn locked_settings(&self) -> Option<LockedPlaybackSettings> {
        self.active_capture.as_ref().map(|c| c.config.locked)
    }

    #[allow(dead_code)]
    pub fn bias_banner(&self) -> Option<&str> {
        match &self.state {
            EngineState::BiasUnavailable { message } => Some(message.as_str()),
            _ => None,
        }
    }

    pub fn clear_passes(&mut self) {
        self.active_review = None;
        self.store.clear();
        if matches!(self.state, EngineState::Reviewing { .. }) {
            self.state = EngineState::Idle;
        }
    }

    pub fn on_song_switch(&mut self, slug: &str) -> Vec<PracticeEvent> {
        let mut events = Vec::new();
        if self.active_capture.is_some() {
            events.extend(self.finalize_capture(CaptureStopReason::SongSwitched, false));
        }
        if self.active_review.is_some() {
            self.active_review = None;
            events.push(PracticeEvent::ReviewEnded);
        }
        self.store.on_song_switch(slug);
        if !matches!(self.state, EngineState::BiasUnavailable { .. }) {
            self.state = EngineState::Idle;
            events.push(PracticeEvent::StateChanged(self.state.clone()));
        }
        events
    }

    pub fn start_capture(&mut self, mut config: CaptureConfig) -> Vec<PracticeEvent> {
        let mut events = Vec::new();
        self.active_review = None;
        self.store.on_song_switch(&config.song_slug);
        config.locked = LockedPlaybackSettings::clamped(config.locked.speed, config.locked.transpose);

        let resolved_scope = match &config.scope {
            PracticeScope::Loop {
                start_s,
                end_s,
                label,
            } => PracticeScope::Loop {
                start_s: start_s.max(0.0),
                end_s: (*end_s).max(*start_s),
                label: label.clone(),
            },
            PracticeScope::FullSong { end_s, .. } => {
                let song_dur = if *end_s > 0.0 {
                    *end_s
                } else {
                    config.song_duration_s
                };
                let start_s = resolve_full_song_start_s(config.playhead_s, song_dur);
                PracticeScope::FullSong {
                    start_s,
                    end_s: song_dur.max(start_s),
                }
            }
        };

        let span_song_s = resolved_scope.duration_s();
        let wall_s = span_song_s / config.locked.speed;
        let target_pass_frames = (wall_s * SAMPLE_RATE as f64).round().max(1.0) as usize;

        let next_beat_idx = config
            .beat_times_song_s
            .iter()
            .position(|&t| t >= resolved_scope.start_s() - 1e-6)
            .unwrap_or(config.beat_times_song_s.len());

        let initial_state = if config.count_in_frames > 0 {
            EngineState::CountIn {
                silent: config.silent_count_in,
                remaining_frames: config.count_in_frames,
            }
        } else {
            EngineState::Capturing {
                scope_is_loop: resolved_scope.is_loop(),
                pass_index: 0,
                frames_captured: 0,
            }
        };

        let count_in_frames = config.count_in_frames;
        let silent_count_in = config.silent_count_in;
        let last_scene_cue_s = resolved_scope.start_s();
        self.active_capture = Some(ActiveCapture {
            config,
            resolved_scope,
            target_pass_frames,
            count_in_remaining: count_in_frames,
            count_in_next_beat_idx: 0,
            in_progress_pcm: Vec::new(),
            completed_this_capture: 0,
            next_beat_idx,
            last_scene_cue_s,
        });

        self.state = initial_state.clone();
        events.push(PracticeEvent::StateChanged(initial_state));
        if count_in_frames > 0 {
            events.push(PracticeEvent::CountInTick {
                beat_index: 0,
                accent: true,
                silent: silent_count_in,
            });
            if let Some(cap) = self.active_capture.as_mut() {
                cap.count_in_next_beat_idx = 1;
            }
        } else {
            events.push(PracticeEvent::SceneCue {
                song_pos_s: last_scene_cue_s,
            });
        }
        events
    }

    pub fn stop_capture(&mut self) -> Vec<PracticeEvent> {
        if self.active_capture.is_none() {
            return Vec::new();
        }
        self.finalize_capture(CaptureStopReason::UserStopped, true)
    }

    /// Feed a `WetEvent` from `WetAudioHub` into the state machine.
    pub fn process_wet_event(&mut self, event: WetEvent) -> Vec<PracticeEvent> {
        match event {
            WetEvent::Frames(frames) => self.ingest_wet_frames(&frames),
            WetEvent::PortLost(_reason) => self.handle_bias_unavailable(),
            WetEvent::StatusChanged(BiasPortStatus::Unavailable) => self.handle_bias_unavailable(),
            WetEvent::StatusChanged(BiasPortStatus::Ready { .. }) => {
                if matches!(self.state, EngineState::BiasUnavailable { .. }) {
                    self.state = EngineState::Idle;
                    vec![
                        PracticeEvent::BiasStatusBanner { message: None },
                        PracticeEvent::StateChanged(EngineState::Idle),
                    ]
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn handle_bias_unavailable(&mut self) -> Vec<PracticeEvent> {
        let mut events = Vec::new();
        if self.active_capture.is_some() {
            // Preserve completed passes; salvage >= 1.0 s in-progress pass in Full Song or Pass 1.
            events.extend(self.finalize_capture(CaptureStopReason::BiasDisconnected, true));
        }
        let msg = BIAS_UNAVAILABLE_BANNER.to_string();
        if self.state != (EngineState::BiasUnavailable { message: msg.clone() }) {
            self.state = EngineState::BiasUnavailable {
                message: msg.clone(),
            };
            events.push(PracticeEvent::BiasStatusBanner { message: Some(msg) });
            events.push(PracticeEvent::StateChanged(self.state.clone()));
        }
        events
    }

    fn ingest_wet_frames(&mut self, interleaved_stereo: &[f32]) -> Vec<PracticeEvent> {
        let Some(cap) = self.active_capture.as_mut() else {
            return Vec::new();
        };
        let mut events = Vec::new();
        let total_in_frames = interleaved_stereo.len() / CHANNELS;
        let mut offset = 0usize;

        // 1. Sample-counted Count-In phase (never captured into pass PCM).
        if cap.count_in_remaining > 0 {
            let consume = cap.count_in_remaining.min(total_in_frames - offset);
            let elapsed_before = cap.config.count_in_frames - cap.count_in_remaining;
            cap.count_in_remaining -= consume;
            offset += consume;
            let elapsed_after = elapsed_before + consume;

            if cap.config.count_in_beat_frames > 0 {
                while cap.count_in_next_beat_idx * cap.config.count_in_beat_frames < elapsed_after
                    && cap.count_in_next_beat_idx * cap.config.count_in_beat_frames
                        < cap.config.count_in_frames
                {
                    events.push(PracticeEvent::CountInTick {
                        beat_index: cap.count_in_next_beat_idx,
                        accent: cap.count_in_next_beat_idx == 0,
                        silent: cap.config.silent_count_in,
                    });
                    cap.count_in_next_beat_idx += 1;
                }
            }

            if cap.count_in_remaining == 0 {
                let start_s = cap.resolved_scope.start_s();
                events.push(PracticeEvent::CountInComplete);
                events.push(PracticeEvent::SceneCue { song_pos_s: start_s });
                self.state = EngineState::Capturing {
                    scope_is_loop: cap.resolved_scope.is_loop(),
                    pass_index: cap.completed_this_capture,
                    frames_captured: 0,
                };
                events.push(PracticeEvent::StateChanged(self.state.clone()));
            } else {
                self.state = EngineState::CountIn {
                    silent: cap.config.silent_count_in,
                    remaining_frames: cap.count_in_remaining,
                };
            }
        }

        // 2. Capture phase.
        while offset < total_in_frames {
            let Some(cap) = self.active_capture.as_mut() else {
                break;
            };
            let cur_frames = cap.in_progress_pcm.len() / CHANNELS;
            let rem_in_pass = cap.target_pass_frames.saturating_sub(cur_frames);
            let avail = total_in_frames - offset;
            let take = avail.min(rem_in_pass.max(1));

            let s0 = offset * CHANNELS;
            let s1 = s0 + take * CHANNELS;
            cap.in_progress_pcm
                .extend_from_slice(&interleaved_stereo[s0..s1]);
            offset += take;

            let new_frames = cap.in_progress_pcm.len() / CHANNELS;
            let song_pos_s = cap.resolved_scope.start_s()
                + (new_frames as f64 / SAMPLE_RATE as f64) * cap.config.locked.speed;

            // Sample-counted metronome tick hooks.
            while cap.next_beat_idx < cap.config.beat_times_song_s.len() {
                let bt = cap.config.beat_times_song_s[cap.next_beat_idx];
                if bt <= song_pos_s + 1e-6 && bt < cap.resolved_scope.end_s() + 1e-6 {
                    events.push(PracticeEvent::MetronomeTick {
                        time_s: bt,
                        accent: cap.next_beat_idx == 0,
                    });
                    cap.next_beat_idx += 1;
                } else {
                    break;
                }
            }

            events.push(PracticeEvent::Playhead {
                song_pos_s,
                pass_frame: new_frames,
            });
            cap.last_scene_cue_s = song_pos_s;

            if new_frames >= cap.target_pass_frames {
                let is_loop = cap.resolved_scope.is_loop();
                let ev = self.commit_in_progress_pass(None);
                events.extend(ev);
                if is_loop {
                    if let Some(cap) = self.active_capture.as_mut() {
                        cap.next_beat_idx = cap
                            .config
                            .beat_times_song_s
                            .iter()
                            .position(|&t| t >= cap.resolved_scope.start_s() - 1e-6)
                            .unwrap_or(cap.config.beat_times_song_s.len());
                        events.push(PracticeEvent::SceneCue {
                            song_pos_s: cap.resolved_scope.start_s(),
                        });
                        self.state = EngineState::Capturing {
                            scope_is_loop: true,
                            pass_index: cap.completed_this_capture,
                            frames_captured: 0,
                        };
                    }
                } else {
                    events.extend(self.finalize_capture(CaptureStopReason::SongEnded, false));
                    break;
                }
            } else {
                self.state = EngineState::Capturing {
                    scope_is_loop: cap.resolved_scope.is_loop(),
                    pass_index: cap.completed_this_capture,
                    frames_captured: new_frames,
                };
            }
        }

        events
    }

    fn commit_in_progress_pass(&mut self, override_end_s: Option<f64>) -> Vec<PracticeEvent> {
        let Some(cap) = self.active_capture.as_mut() else {
            return Vec::new();
        };
        let pcm = std::mem::take(&mut cap.in_progress_pcm);
        let frames = pcm.len() / CHANNELS;
        if frames == 0 {
            return Vec::new();
        }
        let scope = match &cap.resolved_scope {
            PracticeScope::Loop {
                start_s,
                end_s,
                label,
            } => PracticeScope::Loop {
                start_s: *start_s,
                end_s: override_end_s.unwrap_or(*end_s),
                label: label.clone(),
            },
            PracticeScope::FullSong { start_s, end_s } => PracticeScope::FullSong {
                start_s: *start_s,
                end_s: override_end_s.unwrap_or(*end_s),
            },
        };
        let locked = cap.config.locked;
        let lat = cap.config.latency_offset_ms;
        let beats = cap.config.beat_times_song_s.clone();
        cap.completed_this_capture += 1;

        let id = self.store.alloc_id();
        match PracticePass::build(
            id,
            format!("Pass {}", self.store.len() + 1),
            scope,
            locked,
            lat,
            &pcm,
            &beats,
            &self.temp_dir,
        ) {
            Ok(pass) => {
                let storage = pass.audio.storage_kind();
                let frames = pass.frames;
                self.store.push(pass);
                let label = self
                    .store
                    .passes()
                    .last()
                    .map(|p| p.label.clone())
                    .unwrap_or_default();
                vec![PracticeEvent::PassCompleted {
                    pass_id: id,
                    label,
                    frames,
                    storage,
                }]
            }
            Err(err) => vec![PracticeEvent::Error(err)],
        }
    }

    fn finalize_capture(
        &mut self,
        reason: CaptureStopReason,
        allow_partial_salvage: bool,
    ) -> Vec<PracticeEvent> {
        let mut events = Vec::new();
        let should_salvage = if allow_partial_salvage {
            self.active_capture.as_ref().is_some_and(|cap| {
                let frames = cap.in_progress_pcm.len() / CHANNELS;
                if frames < MIN_SAVED_PASS_FRAMES {
                    return false;
                }
                if cap.resolved_scope.is_loop() {
                    // Discard trailing partial wrap once >= 1 full pass exists; keep >= 1.0 s in Pass 1.
                    cap.completed_this_capture == 0
                } else {
                    true
                }
            })
        } else {
            false
        };

        if should_salvage {
            let override_end_s = self.active_capture.as_ref().map(|cap| {
                let frames = cap.in_progress_pcm.len() / CHANNELS;
                cap.resolved_scope.start_s()
                    + (frames as f64 / SAMPLE_RATE as f64) * cap.config.locked.speed
            });
            events.extend(self.commit_in_progress_pass(override_end_s));
        }

        let saved_passes = self
            .active_capture
            .take()
            .map(|c| c.completed_this_capture)
            .unwrap_or(0);

        if reason != CaptureStopReason::BiasDisconnected {
            self.state = EngineState::Idle;
            events.push(PracticeEvent::StateChanged(EngineState::Idle));
        }
        events.push(PracticeEvent::CaptureStopped {
            reason,
            saved_passes,
        });
        events
    }

    // -----------------------------------------------------------------------
    // Live A/B Review Mixer
    // -----------------------------------------------------------------------

    pub fn start_review(
        &mut self,
        mix_mode: &str,
        factory: &dyn BackingSourceFactory,
    ) -> Result<Vec<PracticeEvent>, String> {
        if self.active_capture.is_some() {
            return Err("cannot start review while capturing".to_string());
        }
        let pass = self
            .store
            .selected()
            .ok_or_else(|| "no recorded pass selected".to_string())?;
        let backing = factory.open(
            mix_mode,
            pass.scope.start_s(),
            pass.scope.duration_s(),
            pass.locked,
        )?;
        let total_frames = pass.frames;
        let state = EngineState::Reviewing {
            paused: false,
            frame: 0,
            total_frames,
        };
        self.active_review = Some(ActiveReview {
            pass_id: pass.id,
            scope: pass.scope.clone(),
            locked: pass.locked,
            mix_mode: mix_mode.to_string(),
            backing,
            cursor_frame: 0,
            total_frames,
            paused: false,
            scratch_mix: Vec::new(),
            scratch_rec: Vec::new(),
            scratch_out: Vec::new(),
        });
        self.state = state.clone();
        Ok(vec![PracticeEvent::StateChanged(state)])
    }

    pub fn stop_review(&mut self) -> Vec<PracticeEvent> {
        if self.active_review.take().is_none() {
            return Vec::new();
        }
        if !matches!(self.state, EngineState::BiasUnavailable { .. }) {
            self.state = EngineState::Idle;
        }
        vec![
            PracticeEvent::ReviewEnded,
            PracticeEvent::StateChanged(self.state.clone()),
        ]
    }

    pub fn set_review_paused(&mut self, paused: bool) -> Vec<PracticeEvent> {
        let Some(rev) = self.active_review.as_mut() else {
            return Vec::new();
        };
        rev.paused = paused;
        self.state = EngineState::Reviewing {
            paused,
            frame: rev.cursor_frame,
            total_frames: rev.total_frames,
        };
        vec![PracticeEvent::StateChanged(self.state.clone())]
    }

    pub fn seek_review(&mut self, frame: usize) -> Result<Vec<PracticeEvent>, String> {
        let Some(rev) = self.active_review.as_mut() else {
            return Err("review is not active".to_string());
        };
        let clamped = frame.min(rev.total_frames);
        rev.backing.seek_frame(clamped)?;
        rev.cursor_frame = clamped;
        self.state = EngineState::Reviewing {
            paused: rev.paused,
            frame: clamped,
            total_frames: rev.total_frames,
        };
        let song_pos_s = rev.scope.start_s()
            + (clamped as f64 / SAMPLE_RATE as f64) * rev.locked.speed;
        Ok(vec![
            PracticeEvent::ReviewFrame {
                frame: clamped,
                total_frames: rev.total_frames,
                song_pos_s,
            },
            PracticeEvent::StateChanged(self.state.clone()),
        ])
    }

    /// Seamlessly swap Audio Mix at the current review playhead frame using
    /// the active pass's locked `(speed, transpose)`.
    pub fn hot_swap_mix(
        &mut self,
        new_mix_mode: &str,
        factory: &dyn BackingSourceFactory,
    ) -> Result<(), String> {
        let Some(rev) = self.active_review.as_mut() else {
            return Err("review is not active".to_string());
        };
        let mut new_backing = factory.open(
            new_mix_mode,
            rev.scope.start_s(),
            rev.scope.duration_s(),
            rev.locked,
        )?;
        new_backing.seek_frame(rev.cursor_frame)?;
        rev.backing = new_backing;
        rev.mix_mode = new_mix_mode.to_string();
        Ok(())
    }

    /// Mix and write up to `chunk_frames` of review audio into `playback`.
    pub fn step_review(
        &mut self,
        playback: &mut dyn PlaybackStream,
        chunk_frames: usize,
    ) -> Result<Vec<PracticeEvent>, String> {
        let Some(rev) = self.active_review.as_mut() else {
            return Ok(Vec::new());
        };
        if rev.paused || chunk_frames == 0 {
            return Ok(Vec::new());
        }
        let pass = self
            .store
            .passes()
            .iter()
            .find(|p| p.id == rev.pass_id)
            .ok_or_else(|| "active review pass no longer exists".to_string())?;

        let rem = rev.total_frames.saturating_sub(rev.cursor_frame);
        if rem == 0 {
            if rev.scope.is_loop() && rev.total_frames > 0 {
                rev.cursor_frame = 0;
                rev.backing.seek_frame(0)?;
            } else {
                return Ok(self.stop_review());
            }
        }

        let want = chunk_frames.min(rev.total_frames - rev.cursor_frame);
        rev.scratch_mix.resize(want * CHANNELS, 0.0);
        let got_mix = rev.backing.read_frames(&mut rev.scratch_mix[..want * CHANNELS])?;
        if got_mix < want {
            for s in &mut rev.scratch_mix[got_mix * CHANNELS..want * CHANNELS] {
                *s = 0.0;
            }
        }
        let got_rec = pass
            .audio
            .read_frames_f32(rev.cursor_frame, want, &mut rev.scratch_rec)?;

        rev.scratch_out.clear();
        rev.scratch_out.reserve(want * CHANNELS);
        for f in 0..want {
            let ml = rev.scratch_mix[f * 2];
            let mr = rev.scratch_mix[f * 2 + 1];
            let (rl, rr) = if f < got_rec {
                (rev.scratch_rec[f * 2], rev.scratch_rec[f * 2 + 1])
            } else {
                (0.0, 0.0)
            };
            let (ol, or) = mix_frame_pair(ml, mr, rl, rr, &self.mixer);
            rev.scratch_out.push(ol);
            rev.scratch_out.push(or);
        }

        playback.write_frames(&rev.scratch_out)?;
        rev.cursor_frame += want;

        let mut events = Vec::new();
        let song_pos_s = rev.scope.start_s()
            + (rev.cursor_frame as f64 / SAMPLE_RATE as f64) * rev.locked.speed;
        events.push(PracticeEvent::ReviewFrame {
            frame: rev.cursor_frame,
            total_frames: rev.total_frames,
            song_pos_s,
        });

        if rev.cursor_frame >= rev.total_frames {
            if rev.scope.is_loop() {
                rev.cursor_frame = 0;
                rev.backing.seek_frame(0)?;
                self.state = EngineState::Reviewing {
                    paused: false,
                    frame: 0,
                    total_frames: rev.total_frames,
                };
            } else {
                events.extend(self.stop_review());
            }
        } else {
            self.state = EngineState::Reviewing {
                paused: false,
                frame: rev.cursor_frame,
                total_frames: rev.total_frames,
            };
        }

        Ok(events)
    }

    pub fn review_cursor_frame(&self) -> Option<usize> {
        self.active_review.as_ref().map(|r| r.cursor_frame)
    }

    #[allow(dead_code)]
    pub fn review_mix_mode(&self) -> Option<&str> {
        self.active_review.as_ref().map(|r| r.mix_mode.as_str())
    }
}

// ---------------------------------------------------------------------------
// High-level PracticeRecEngine wiring WetAudioHub + AudioPlayback + Backing
// ---------------------------------------------------------------------------

struct ActiveCaptureBacking {
    source: Box<dyn BackingSource>,
    scratch: Vec<f32>,
    is_loop: bool,
    target_pass_frames: usize,
    pass_frame: usize,
}

pub struct PracticeRecEngine {
    wet_hub: WetAudioHub,
    playback: Arc<dyn AudioPlayback>,
    backing_factory: Arc<dyn BackingSourceFactory>,
    audio_settings: Arc<AudioMixSettings>,
    subscription: Option<WetSubscription>,
    playback_stream: Option<Box<dyn PlaybackStream>>,
    capture_backing: Option<ActiveCaptureBacking>,
    session: PracticeSession,
}

impl Drop for PracticeRecEngine {
    fn drop(&mut self) {
        self.stop_playback_and_backing();
    }
}

impl PracticeRecEngine {
    pub fn new(
        wet_hub: WetAudioHub,
        playback: Arc<dyn AudioPlayback>,
        backing_factory: Arc<dyn BackingSourceFactory>,
        audio_settings: Arc<AudioMixSettings>,
    ) -> Self {
        let mut session = PracticeSession::new();
        session.mixer_mut().master_volume = audio_settings.master_volume();
        session.mixer_mut().master_muted = audio_settings.is_master_muted();
        Self {
            wet_hub,
            playback,
            backing_factory,
            audio_settings,
            subscription: None,
            playback_stream: None,
            capture_backing: None,
            session,
        }
    }

    #[cfg(test)]
    pub fn audio_settings(&self) -> &Arc<AudioMixSettings> {
        &self.audio_settings
    }

    fn sync_master_from_settings(&mut self) {
        let vol = self.audio_settings.master_volume();
        let muted = self.audio_settings.is_master_muted();
        let m = self.session.mixer_mut();
        m.master_volume = vol;
        m.master_muted = muted;
    }

    fn stop_playback_and_backing(&mut self) {
        self.capture_backing = None;
        if let Some(mut s) = self.playback_stream.take() {
            s.stop();
        }
    }

    fn pump_backing_for_wet_chunk(&mut self, mut total_frames: usize) -> Vec<PracticeEvent> {
        if total_frames == 0 {
            return Vec::new();
        }
        let (Some(stream), Some(backing)) =
            (self.playback_stream.as_mut(), self.capture_backing.as_mut())
        else {
            return Vec::new();
        };
        let mut errors = Vec::new();

        // Handle Count-In portion before capture starts.
        if let EngineState::CountIn {
            silent,
            remaining_frames,
        } = *self.session.state()
        {
            let ci_frames = total_frames.min(remaining_frames);
            if ci_frames > 0 {
                let sample_len = ci_frames * CHANNELS;
                backing.scratch.resize(sample_len, 0.0);
                if silent {
                    backing.scratch[..sample_len].fill(0.0);
                } else {
                    match backing.source.read_frames(&mut backing.scratch[..sample_len]) {
                        Ok(got) => {
                            if got < ci_frames {
                                backing.scratch[got * CHANNELS..sample_len].fill(0.0);
                            }
                        }
                        Err(e) => {
                            backing.scratch[..sample_len].fill(0.0);
                            errors.push(PracticeEvent::Error(e));
                        }
                    }
                }
                if let Err(e) = stream.write_frames(&backing.scratch[..sample_len]) {
                    errors.push(PracticeEvent::Error(e));
                }
                total_frames -= ci_frames;
                if ci_frames == remaining_frames && !silent {
                    // Rewind pre-roll backing to frame 0 so capture starts cleanly at start_s.
                    if let Err(e) = backing.source.seek_frame(0) {
                        errors.push(PracticeEvent::Error(e));
                    }
                }
            }
        }

        // Handle Capturing portion (aligned to single clock + loop wrap).
        while total_frames > 0 {
            let rem = backing.target_pass_frames.saturating_sub(backing.pass_frame);
            if rem == 0 {
                if backing.is_loop {
                    if let Err(e) = backing.source.seek_frame(0) {
                        errors.push(PracticeEvent::Error(e));
                        break;
                    }
                    backing.pass_frame = 0;
                    continue;
                } else {
                    break;
                }
            }
            let take = total_frames.min(rem);
            let sample_len = take * CHANNELS;
            backing.scratch.resize(sample_len, 0.0);
            match backing.source.read_frames(&mut backing.scratch[..sample_len]) {
                Ok(got) => {
                    if got < take {
                        backing.scratch[got * CHANNELS..sample_len].fill(0.0);
                    }
                }
                Err(e) => {
                    backing.scratch[..sample_len].fill(0.0);
                    errors.push(PracticeEvent::Error(e));
                }
            }
            if let Err(e) = stream.write_frames(&backing.scratch[..sample_len]) {
                errors.push(PracticeEvent::Error(e));
                break;
            }
            backing.pass_frame += take;
            total_frames -= take;
            if backing.pass_frame >= backing.target_pass_frames && backing.is_loop {
                if let Err(e) = backing.source.seek_frame(0) {
                    errors.push(PracticeEvent::Error(e));
                    break;
                }
                backing.pass_frame = 0;
            }
        }

        errors
    }

    pub fn session(&self) -> &PracticeSession {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut PracticeSession {
        &mut self.session
    }

    pub fn speed_lock_active(&self) -> bool {
        self.session.speed_lock_active()
    }

    pub fn locked_speed(&self) -> Option<f64> {
        self.session.locked_speed()
    }

    pub fn start_capture(&mut self, config: CaptureConfig) -> Result<Vec<PracticeEvent>, String> {
        self.stop_playback_and_backing();
        if self.subscription.is_none() {
            match self.wet_hub.subscribe() {
                Ok(sub) => self.subscription = Some(sub),
                Err(_) => {
                    return Ok(self.session.process_wet_event(WetEvent::StatusChanged(
                        BiasPortStatus::Unavailable,
                    )));
                }
            }
        }

        let locked = LockedPlaybackSettings::clamped(config.locked.speed, config.locked.transpose);
        let (start_s, end_s, is_loop) = match &config.scope {
            PracticeScope::Loop { start_s, end_s, .. } => {
                let s = start_s.max(0.0);
                let e = (*end_s).max(s);
                (s, e, true)
            }
            PracticeScope::FullSong { end_s, .. } => {
                let song_dur = if *end_s > 0.0 {
                    *end_s
                } else {
                    config.song_duration_s
                };
                let s = resolve_full_song_start_s(config.playhead_s, song_dur);
                (s, song_dur.max(s), false)
            }
        };
        let duration_s = (end_s - start_s).max(0.0);
        let target_pass_frames = ((duration_s / locked.speed) * SAMPLE_RATE as f64)
            .round()
            .max(1.0) as usize;

        let source = match self
            .backing_factory
            .open(&config.mix_mode, start_s, duration_s, locked)
        {
            Ok(s) => s,
            Err(e) => {
                self.subscription = None;
                return Err(e);
            }
        };
        let stream = match self
            .playback
            .open_playback(crate::audio_io::CHUNK_FRAMES, PlaybackProfile::Standard)
        {
            Ok(s) => s,
            Err(e) => {
                self.subscription = None;
                return Err(e);
            }
        };

        self.capture_backing = Some(ActiveCaptureBacking {
            source,
            scratch: Vec::new(),
            is_loop,
            target_pass_frames,
            pass_frame: 0,
        });
        self.playback_stream = Some(stream);
        Ok(self.session.start_capture(config))
    }

    pub fn stop_capture(&mut self) -> Vec<PracticeEvent> {
        let events = self.session.stop_capture();
        self.stop_playback_and_backing();
        self.subscription = None;
        events
    }

    pub fn start_review(&mut self, mix_mode: &str) -> Result<Vec<PracticeEvent>, String> {
        self.stop_playback_and_backing();
        let stream = self
            .playback
            .open_playback(crate::audio_io::CHUNK_FRAMES, PlaybackProfile::Standard)?;
        let events = self
            .session
            .start_review(mix_mode, self.backing_factory.as_ref())?;
        self.playback_stream = Some(stream);
        Ok(events)
    }

    pub fn hot_swap_mix(&mut self, new_mix_mode: &str) -> Result<(), String> {
        self.session
            .hot_swap_mix(new_mix_mode, self.backing_factory.as_ref())
    }

    pub fn step_review(&mut self, chunk_frames: usize) -> Result<Vec<PracticeEvent>, String> {
        self.sync_master_from_settings();
        let Some(stream) = self.playback_stream.as_mut() else {
            return Ok(Vec::new());
        };
        let events = self.session.step_review(stream.as_mut(), chunk_frames)?;
        if events.iter().any(|e| matches!(e, PracticeEvent::ReviewEnded))
            && let Some(mut s) = self.playback_stream.take() {
                s.stop();
            }
        Ok(events)
    }

    pub fn stop_review(&mut self) -> Vec<PracticeEvent> {
        if let Some(mut s) = self.playback_stream.take() {
            s.stop();
        }
        self.session.stop_review()
    }

    pub fn drain_wet_events(&mut self) -> Vec<PracticeEvent> {
        let mut raw = Vec::new();
        if let Some(sub) = &self.subscription {
            while let Ok(ev) = sub.try_recv() {
                raw.push(ev);
            }
        }
        let mut out = Vec::new();
        for ev in raw {
            if let WetEvent::Frames(ref frames) = ev {
                let n_frames = frames.len() / CHANNELS;
                out.extend(self.pump_backing_for_wet_chunk(n_frames));
            }
            let evs = self.session.process_wet_event(ev);
            let stopped = evs
                .iter()
                .any(|e| matches!(e, PracticeEvent::CaptureStopped { .. }));
            out.extend(evs);
            if stopped {
                self.stop_playback_and_backing();
            }
        }
        out
    }

    pub fn on_song_switch(&mut self, slug: &str) -> Vec<PracticeEvent> {
        self.subscription = None;
        self.stop_playback_and_backing();
        self.session.on_song_switch(slug)
    }
}

// ---------------------------------------------------------------------------
// Isolated ffmpeg adapter for speed/transpose-scaled BackingSource
// ---------------------------------------------------------------------------

pub struct FfmpegBackingSource {
    path: PathBuf,
    start_s: f64,
    duration_s: f64,
    locked: LockedPlaybackSettings,
    child: Option<std::process::Child>,
    stdout: Option<std::process::ChildStdout>,
    cursor_frame: usize,
    raw_buf: Vec<u8>,
}

impl FfmpegBackingSource {
    pub fn open(
        path: &Path,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
    ) -> Result<Self, String> {
        let mut src = Self {
            path: path.to_path_buf(),
            start_s: start_s.max(0.0),
            duration_s: duration_s.max(0.0),
            locked: LockedPlaybackSettings::clamped(locked.speed, locked.transpose),
            child: None,
            stdout: None,
            cursor_frame: 0,
            raw_buf: Vec::new(),
        };
        src.spawn_from_offset(0)?;
        Ok(src)
    }

    fn spawn_from_offset(&mut self, offset_frame: usize) -> Result<(), String> {
        self.stop_child();
        let wall_offset_s = offset_frame as f64 / SAMPLE_RATE as f64;
        let song_offset_s = self.start_s + wall_offset_s * self.locked.speed;
        let rem_song_s = if self.duration_s > 0.0 {
            (self.duration_s - wall_offset_s * self.locked.speed).max(0.0)
        } else {
            0.0
        };
        let pitch = 2.0f64.powf(self.locked.transpose as f64 / 12.0);
        let filter = format!("rubberband=tempo={:.6}:pitch={:.6}", self.locked.speed, pitch);

        let mut cmd = std::process::Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        if song_offset_s > 0.0 {
            cmd.args(["-ss", &format!("{song_offset_s:.6}")]);
        }
        if rem_song_s > 0.0 {
            cmd.args(["-t", &format!("{rem_song_s:.6}")]);
        }
        cmd.arg("-i")
            .arg(&self.path)
            .args([
                "-af",
                &filter,
                "-f",
                "f32le",
                "-ac",
                "2",
                "-ar",
                &SAMPLE_RATE.to_string(),
                "pipe:1",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("spawn ffmpeg rubberband: {e}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg stdout unavailable".to_string())?;
        self.child = Some(child);
        self.stdout = Some(stdout);
        self.cursor_frame = offset_frame;
        Ok(())
    }

    fn stop_child(&mut self) {
        self.stdout = None;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl BackingSource for FfmpegBackingSource {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let Some(stdout) = self.stdout.as_mut() else {
            return Ok(0);
        };
        let want_bytes = (out.len() / CHANNELS) * CHANNELS * 4;
        if want_bytes == 0 {
            return Ok(0);
        }
        self.raw_buf.resize(want_bytes, 0);
        let mut total_read = 0usize;
        while total_read < want_bytes {
            match stdout.read(&mut self.raw_buf[total_read..]) {
                Ok(0) => break,
                Ok(n) => total_read += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("read ffmpeg stdout: {e}")),
            }
        }
        let frames = total_read / (CHANNELS * 4);
        for (i, sample) in out.iter_mut().enumerate().take(frames * CHANNELS) {
            let b = i * 4;
            *sample = f32::from_le_bytes([
                self.raw_buf[b],
                self.raw_buf[b + 1],
                self.raw_buf[b + 2],
                self.raw_buf[b + 3],
            ]);
        }
        self.cursor_frame += frames;
        Ok(frames)
    }

    fn seek_frame(&mut self, frame: usize) -> Result<(), String> {
        self.spawn_from_offset(frame)
    }

    fn current_frame(&self) -> usize {
        self.cursor_frame
    }
}

impl Drop for FfmpegBackingSource {
    fn drop(&mut self) {
        self.stop_child();
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::{FakeAudioIo, CHUNK_FRAMES};

    fn mk_temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "fretline-practice-rec-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn burst_stereo(frames: usize, value: f32) -> Vec<f32> {
        vec![value; frames * CHANNELS]
    }

    fn loop_config(slug: &str, start_s: f64, end_s: f64) -> CaptureConfig {
        CaptureConfig {
            song_slug: slug.to_string(),
            song_duration_s: 120.0,
            scope: PracticeScope::Loop {
                start_s,
                end_s,
                label: "Verse".to_string(),
            },
            playhead_s: start_s,
            locked: LockedPlaybackSettings::default(),
            mix_mode: "no_bass".to_string(),
            latency_offset_ms: 0,
            beat_times_song_s: vec![start_s, start_s + 0.5, start_s + 1.0, start_s + 1.5],
            count_in_frames: 0,
            count_in_beat_frames: 0,
            silent_count_in: false,
        }
    }

    #[test]
    fn mixer_equal_power_crossfade_solo_mute_and_soft_clamp() {
        let mut m = MixerParams::default();
        assert_eq!(m.ab_balance, 50);
        assert_eq!(m.solo_mode, SoloMode::Both);

        let (mg, rg) = m.effective_gains();
        let expected_mid = std::f32::consts::FRAC_1_SQRT_2;
        assert!((mg - expected_mid).abs() < 1e-4);
        assert!((rg - expected_mid).abs() < 1e-4);
        assert!((mg * mg + rg * rg - 1.0).abs() < 1e-4);

        m.set_solo_mode(SoloMode::Mix);
        assert_eq!(m.effective_gains(), (1.0, 0.0));
        m.set_solo_mode(SoloMode::Rec);
        assert_eq!(m.effective_gains(), (0.0, 1.0));

        // Dragging slider clears solo back to Both.
        m.set_ab_balance(25);
        assert_eq!(m.solo_mode, SoloMode::Both);
        assert_eq!(m.ab_balance, 25);
        let (mg25, rg25) = m.effective_gains();
        assert!((mg25 * mg25 + rg25 * rg25 - 1.0).abs() < 1e-4);
        assert!(mg25 > rg25);

        // Mute Rec independently zeroes rec gain without moving slider.
        m.set_mute_rec(true);
        let (mg_m, rg_m) = m.effective_gains();
        assert!((mg_m - mg25).abs() < 1e-6);
        assert_eq!(rg_m, 0.0);
        assert_eq!(m.ab_balance, 25);

        // Master volume scales both gains; master mute zeroes both.
        m.set_mute_rec(false);
        m.master_volume = 0.5;
        let (mg_v, rg_v) = m.effective_gains();
        assert!((mg_v - mg25 * 0.5).abs() < 1e-6);
        assert!((rg_v - rg25 * 0.5).abs() < 1e-6);
        m.master_muted = true;
        assert_eq!(m.effective_gains(), (0.0, 0.0));

        // Soft-clamp caps mixed output to [-0.98, 0.98].
        let (ol, or) = mix_frame_pair(1.0, -1.0, 1.0, -1.0, &MixerParams::default());
        assert_eq!(ol, SOFT_CLAMP_LIMIT);
        assert_eq!(or, -SOFT_CLAMP_LIMIT);
    }

    #[test]
    fn storage_uses_ram_up_to_60s_and_raii_temp_file_above_60s_plus_sweep() {
        let dir = mk_temp_dir("storage");

        // <= 60 s uses RAM (no temp file).
        let short_audio = PassAudio::from_stereo_f32_in_dir(&vec![0.25f32; 200], &dir).unwrap();
        assert_eq!(short_audio.storage_kind(), PassStorageKind::Ram);
        assert!(short_audio.temp_path().is_none());
        let mut read_buf = Vec::new();
        assert_eq!(short_audio.read_frames_f32(10, 5, &mut read_buf).unwrap(), 5);
        assert_eq!(read_buf.len(), 10);

        // > 60 s (61 s = 2,928,000 frames) uses RAII temp PCM file and deletes on drop.
        let long_frames = (61 * SAMPLE_RATE) as usize;
        let long_pcm = vec![0.125f32; long_frames * CHANNELS];
        let temp_path = {
            let long_audio = PassAudio::from_stereo_f32_in_dir(&long_pcm, &dir).unwrap();
            assert_eq!(long_audio.storage_kind(), PassStorageKind::TempFile);
            let p = long_audio.temp_path().unwrap().to_path_buf();
            assert!(p.exists());
            let mut slice = Vec::new();
            assert_eq!(
                long_audio
                    .read_frames_f32(long_frames - 4, 4, &mut slice)
                    .unwrap(),
                4
            );
            assert!((slice[0] - 0.125).abs() < 1e-3);
            p
        };
        assert!(!temp_path.exists(), "temp pass file must be deleted on Drop");

        // Startup stale sweep removes orphaned fretline-practice-pass-*.pcm files only.
        let stale = dir.join(format!("{TEMP_FILE_PREFIX}999-1.pcm"));
        let keep = dir.join("other-file.pcm");
        fs::write(&stale, b"stale").unwrap();
        fs::write(&keep, b"keep").unwrap();
        assert_eq!(sweep_stale_temp_files(&dir), 1);
        assert!(!stale.exists());
        assert!(keep.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rolling_3_pass_eviction_and_song_switch_clear() {
        let dir = mk_temp_dir("rolling");
        let mut session = PracticeSession::with_temp_dir(dir.clone());
        let cfg = loop_config("song-a", 10.0, 12.0); // 2 s loop = 96_000 frames
        session.start_capture(cfg);
        assert!(session.speed_lock_active());
        assert_eq!(session.locked_speed(), Some(1.0));

        let pass_frames = 2 * SAMPLE_RATE as usize;
        for i in 1..=4 {
            let pcm = burst_stereo(pass_frames, 0.1 * i as f32);
            let evs = session.process_wet_event(WetEvent::Frames(Arc::from(pcm)));
            assert!(evs
                .iter()
                .any(|e| matches!(e, PracticeEvent::PassCompleted { .. })));
        }

        // Only latest 3 passes retained, relabeled Pass 1..Pass 3, monotonic IDs 2, 3, 4.
        assert_eq!(session.store().len(), 3);
        let ids: Vec<u64> = session.store().passes().iter().map(|p| p.id).collect();
        let labels: Vec<&str> = session
            .store()
            .passes()
            .iter()
            .map(|p| p.label.as_str())
            .collect();
        assert_eq!(ids, vec![2, 3, 4]);
        assert_eq!(labels, vec!["Pass 1", "Pass 2", "Pass 3"]);
        assert_eq!(session.store().selected_id(), Some(4));

        // Song switch stops capture and clears ephemeral passes.
        session.on_song_switch("song-b");
        assert!(!session.speed_lock_active());
        assert!(session.store().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loop_partial_pass_salvaged_only_in_pass_1_and_discarded_after_full_pass() {
        let dir = mk_temp_dir("salvage");
        let mut session = PracticeSession::with_temp_dir(dir.clone());

        // Case 1: Stop during Pass 1 with 1.2 s (>= 1.0 s) -> salvaged.
        session.start_capture(loop_config("s", 0.0, 2.0));
        session.process_wet_event(WetEvent::Frames(Arc::from(burst_stereo(
            (1.2 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))));
        session.stop_capture();
        assert_eq!(session.store().len(), 1);
        assert!(session.store().passes()[0].duration_s >= 1.19);

        // Case 2: 1 full pass + 1.2 s partial wrap -> partial discarded.
        session.clear_passes();
        session.start_capture(loop_config("s", 0.0, 2.0));
        session.process_wet_event(WetEvent::Frames(Arc::from(burst_stereo(
            (3.2 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))));
        session.stop_capture();
        assert_eq!(session.store().len(), 1);
        assert!((session.store().passes()[0].duration_s - 2.0).abs() < 0.01);

        // Case 3: Stop during Pass 1 with 0.5 s (< 1.0 s) -> discarded.
        session.clear_passes();
        session.start_capture(loop_config("s", 0.0, 2.0));
        session.process_wet_event(WetEvent::Frames(Arc::from(burst_stereo(
            (0.5 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))));
        session.stop_capture();
        assert!(session.store().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_song_scope_resets_near_end_and_stops_at_end_or_user_stop() {
        assert_eq!(resolve_full_song_start_s(119.5, 120.0), 0.0);
        assert_eq!(resolve_full_song_start_s(42.0, 120.0), 42.0);
        assert_eq!(resolve_full_song_start_s(-3.0, 120.0), 0.0);

        let dir = mk_temp_dir("fullsong");
        let mut session = PracticeSession::with_temp_dir(dir.clone());
        let cfg = CaptureConfig {
            song_slug: "full".to_string(),
            song_duration_s: 10.0,
            scope: PracticeScope::FullSong {
                start_s: 0.0,
                end_s: 10.0,
            },
            playhead_s: 7.0,
            locked: LockedPlaybackSettings::default(),
            mix_mode: "full".to_string(),
            latency_offset_ms: 0,
            beat_times_song_s: vec![7.0, 8.0, 9.0],
            count_in_frames: 0,
            count_in_beat_frames: 0,
            silent_count_in: false,
        };
        session.start_capture(cfg);
        let evs = session.process_wet_event(WetEvent::Frames(Arc::from(burst_stereo(
            (3.0 * SAMPLE_RATE as f64) as usize,
            0.3,
        ))));
        assert!(evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::CaptureStopped { reason: CaptureStopReason::SongEnded, .. })));
        assert_eq!(session.store().len(), 1);
        assert_eq!(
            session.store().passes()[0].scope,
            PracticeScope::FullSong {
                start_s: 7.0,
                end_s: 10.0,
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mid_capture_bias_disconnect_salvages_without_dry_fallback_and_rearms() {
        let dir = mk_temp_dir("bias-drop");
        let mut session = PracticeSession::with_temp_dir(dir.clone());
        session.start_capture(loop_config("s", 0.0, 2.0));

        // Complete Pass 1 and record 1.2 s of Pass 2 before disconnect.
        session.process_wet_event(WetEvent::Frames(Arc::from(burst_stereo(
            (3.2 * SAMPLE_RATE as f64) as usize,
            0.2,
        ))));
        let drop_evs = session.process_wet_event(WetEvent::PortLost("BIAS exited".to_string()));
        assert_eq!(session.bias_banner(), Some(BIAS_UNAVAILABLE_BANNER));
        assert!(!session.speed_lock_active());
        assert_eq!(session.store().len(), 1);
        assert!(drop_evs.iter().any(|e| matches!(
            e,
            PracticeEvent::BiasStatusBanner { message: Some(m) } if m == BIAS_UNAVAILABLE_BANNER
        )));

        // Reconnect clears banner and returns to Idle.
        let rec_evs =
            session.process_wet_event(WetEvent::StatusChanged(BiasPortStatus::Ready {
                out_1: "BIAS FX 2_x64:out_1".to_string(),
                out_2: "BIAS FX 2_x64:out_2".to_string(),
            }));
        assert_eq!(session.state(), &EngineState::Idle);
        assert_eq!(session.bias_banner(), None);
        assert!(rec_evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::BiasStatusBanner { message: None })));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn count_in_emits_clock_ticks_without_capturing_pre_roll() {
        let dir = mk_temp_dir("countin");
        let mut session = PracticeSession::with_temp_dir(dir.clone());
        let mut cfg = loop_config("s", 5.0, 7.0);
        cfg.count_in_frames = SAMPLE_RATE as usize; // 1 s count-in
        cfg.count_in_beat_frames = (SAMPLE_RATE / 2) as usize;
        cfg.silent_count_in = true;

        let start_evs = session.start_capture(cfg);
        assert!(matches!(
            session.state(),
            EngineState::CountIn { silent: true, .. }
        ));
        assert!(start_evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::CountInTick { beat_index: 0, silent: true, .. })));

        // Feed 1 s count-in + 2 s loop = 3 s total; captured pass must be exactly 2 s.
        let evs = session.process_wet_event(WetEvent::Frames(Arc::from(burst_stereo(
            (3 * SAMPLE_RATE) as usize,
            0.25,
        ))));
        assert!(evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::CountInComplete)));
        assert!(evs
            .iter()
            .any(|e| matches!(e, PracticeEvent::SceneCue { .. })));
        assert_eq!(session.store().len(), 1);
        assert!((session.store().passes()[0].duration_s - 2.0).abs() < 0.001);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn end_to_end_fake_audio_io_capture_review_and_live_mix_hot_swap() {
        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
        let factory = Arc::new(FakeBackingSourceFactory::new());
        let frames = SAMPLE_RATE as usize * 2; // 2 s
        factory.insert_mix("no_bass", burst_stereo(frames, 0.4));
        factory.insert_mix("full", burst_stereo(frames, 0.8));

        let settings = Arc::new(AudioMixSettings::new(1.0, 60.0, false));
        let mut engine = PracticeRecEngine::new(hub, fake_io.clone(), factory.clone(), settings);
        let mut cfg = loop_config("demo", 10.0, 12.0);
        cfg.locked = LockedPlaybackSettings::clamped(0.75, -2);
        engine.start_capture(cfg).unwrap();
        assert_eq!(engine.locked_speed(), Some(0.75));

        let wall_frames = ((2.0 / 0.75) * SAMPLE_RATE as f64).round() as usize;
        fake_io.push_frames(burst_stereo(wall_frames, 0.2));
        // Poll until worker forwards frames into engine.
        for _ in 0..50 {
            let _ = engine.drain_wet_events();
            if !engine.session().store().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(engine.session().store().len(), 1);
        engine.stop_capture();

        // Start review with Solo Mix and verify output matches no_bass (0.4).
        let review_offset = fake_io.playback_frames().len();
        engine.session_mut().mixer_mut().set_solo_mode(SoloMode::Mix);
        engine.start_review("no_bass").unwrap();
        engine.step_review(16).unwrap();
        assert_eq!(engine.session().review_cursor_frame(), Some(16));

        // Hot-swap Audio Mix mid-review at frame 16 using locked (0.75, -2).
        engine.hot_swap_mix("full").unwrap();
        assert_eq!(engine.session().review_mix_mode(), Some("full"));
        engine.step_review(16).unwrap();
        assert_eq!(engine.session().review_cursor_frame(), Some(32));

        let history = factory.open_history();
        assert_eq!(history.len(), 3); // 1 capture open + 2 review opens
        assert_eq!(history[2].mix_mode, "full");
        assert_eq!(history[2].locked, LockedPlaybackSettings::clamped(0.75, -2));

        let played = fake_io.playback_frames();
        let review_played = &played[review_offset..];
        assert_eq!(review_played.len(), 32 * CHANNELS);
        assert!((review_played[0] - 0.4).abs() < 1e-4);
        assert!((review_played[16 * CHANNELS] - 0.8).abs() < 1e-4);

        engine.stop_review();
    }

    #[test]
    fn capture_opens_backing_and_playback_pumps_frames_and_silences_silent_count_in() {
        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
        let factory = Arc::new(FakeBackingSourceFactory::new());
        let frames = SAMPLE_RATE as usize * 2;
        factory.insert_mix("no_bass", burst_stereo(frames, 0.35));

        let settings = Arc::new(AudioMixSettings::new(1.0, 60.0, false));
        let mut engine = PracticeRecEngine::new(hub, fake_io.clone(), factory.clone(), settings);
        let mut cfg = loop_config("ci-test", 4.0, 6.0);
        cfg.count_in_frames = 64;
        cfg.count_in_beat_frames = 32;
        cfg.silent_count_in = true;

        engine.start_capture(cfg).unwrap();
        assert_eq!(factory.open_history().len(), 1);
        assert_eq!(factory.open_history()[0].mix_mode, "no_bass");
        assert!((factory.open_history()[0].start_s - 4.0).abs() < 1e-6);
        assert_eq!(fake_io.open_playback_count(), 1);
        assert!(engine.playback_stream.is_some());
        assert!(engine.capture_backing.is_some());

        // Push 64 silent count-in frames + 32 capturing frames = 96 frames total.
        fake_io.push_frames(burst_stereo(96, 0.1));
        for _ in 0..50 {
            let _ = engine.drain_wet_events();
            if fake_io.playback_frames().len() >= 96 * CHANNELS {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let played = fake_io.playback_frames();
        assert_eq!(played.len(), 96 * CHANNELS);
        // Silent count-in frames must be muted (0.0).
        assert!(
            played[..64 * CHANNELS].iter().all(|&s| s == 0.0),
            "expected muted backing during silent count-in"
        );
        // Capture frames must contain backing PCM (0.35).
        assert!(
            played[64 * CHANNELS..96 * CHANNELS]
                .iter()
                .all(|&s| (s - 0.35).abs() < 1e-5),
            "expected backing PCM during capture"
        );

        engine.stop_capture();
        assert!(engine.playback_stream.is_none());
        assert!(engine.capture_backing.is_none());
    }

    #[test]
    fn simulate_port_loss_during_capture_closes_playback_cleanly() {
        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
        let factory = Arc::new(FakeBackingSourceFactory::new());
        factory.insert_mix("no_bass", burst_stereo(SAMPLE_RATE as usize * 2, 0.5));

        let settings = Arc::new(AudioMixSettings::new(1.0, 60.0, false));
        let mut engine = PracticeRecEngine::new(hub, fake_io.clone(), factory, settings);
        engine.start_capture(loop_config("drop-test", 0.0, 2.0)).unwrap();
        assert!(engine.playback_stream.is_some());
        assert!(engine.capture_backing.is_some());

        fake_io.simulate_port_loss("BIAS FX 2 disappeared");
        let mut saw_banner = false;
        for _ in 0..50 {
            let evs = engine.drain_wet_events();
            if evs.iter().any(|e| {
                matches!(
                    e,
                    PracticeEvent::BiasStatusBanner { message: Some(_) }
                )
            }) {
                saw_banner = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(saw_banner, "expected BiasStatusBanner on port loss");
        assert!(engine.playback_stream.is_none());
        assert!(engine.capture_backing.is_none());
    }

    #[test]
    fn groove_recalculates_on_manual_nudge_and_auto_align() {
        let dir = mk_temp_dir("groove-nudge");
        let frames = SAMPLE_RATE as usize * 2; // 2 s
        let mut pcm = vec![0.0f32; frames * CHANNELS];
        let beat_times = vec![0.2, 0.7, 1.2, 1.7];
        // Place crisp bursts 30 ms late relative to each beat.
        for &bt in &beat_times {
            let start = ((bt + 0.030) * SAMPLE_RATE as f64).round() as usize;
            for i in 0..480 {
                let idx = (start + i) * CHANNELS;
                if idx + 1 < pcm.len() {
                    let s = 0.7 * (i as f32 * 0.25).sin();
                    pcm[idx] = s;
                    pcm[idx + 1] = s;
                }
            }
        }
        let mut pass = PracticePass::build(
            1,
            "Pass 1".to_string(),
            PracticeScope::Loop {
                start_s: 0.0,
                end_s: 2.0,
                label: "Groove".to_string(),
            },
            LockedPlaybackSettings::default(),
            0,
            &pcm,
            &beat_times,
            &dir,
        )
        .unwrap();

        assert!(pass.groove.matched_count >= 3);
        let raw_avg = pass.groove.avg_ms;
        assert!(raw_avg > 15.0, "expected late avg delta, got {raw_avg}");

        // Manual latency nudge shifts corrected avg delta immediately.
        pass.set_latency_offset_ms(10, &beat_times).unwrap();
        assert_eq!(pass.latency_offset_ms, 10);
        assert!((pass.groove.avg_ms - (raw_avg - 10.0)).abs() < 1.0);

        // Auto alignment pulls median latency close to 0 ms.
        let applied = pass.auto_align_latency(&beat_times).unwrap();
        assert!(applied.is_some());
        assert!(pass.groove.avg_ms.abs() < 5.0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn practice_review_observes_live_audio_mix_settings_updates() {
        let fake_io = Arc::new(FakeAudioIo::ready_bias());
        let hub = WetAudioHub::new(fake_io.clone(), CHUNK_FRAMES);
        let factory = Arc::new(FakeBackingSourceFactory::new());
        let frames = SAMPLE_RATE as usize * 2;
        factory.insert_mix("no_bass", burst_stereo(frames, 0.8));

        let settings = Arc::new(AudioMixSettings::new(1.0, 60.0, false));
        let mut engine = PracticeRecEngine::new(hub, fake_io.clone(), factory, settings.clone());
        assert!(Arc::ptr_eq(engine.audio_settings(), &settings));

        // Seed a captured pass.
        let cfg = loop_config("vol-test", 0.0, 2.0);
        engine.start_capture(cfg).unwrap();
        fake_io.push_frames(burst_stereo(frames, 0.2));
        for _ in 0..50 {
            let _ = engine.drain_wet_events();
            if !engine.session().store().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(engine.session().store().len(), 1);
        engine.stop_capture();

        engine.session_mut().mixer_mut().set_solo_mode(SoloMode::Mix);
        engine.start_review("no_bass").unwrap();

        // Full volume: 0.8 * 1.0 = 0.8
        let off0 = fake_io.playback_frames().len();
        engine.step_review(16).unwrap();
        let p0 = fake_io.playback_frames();
        assert!(p0[off0..].iter().all(|&s| (s - 0.8).abs() < 1e-5));

        // Halve master volume via shared AudioMixSettings: 0.8 * 0.5 = 0.4
        settings.set_master_volume(0.5);
        let off1 = fake_io.playback_frames().len();
        engine.step_review(16).unwrap();
        let p1 = fake_io.playback_frames();
        assert!(p1[off1..].iter().all(|&s| (s - 0.4).abs() < 1e-5));

        // Mute via shared AudioMixSettings: 0.0
        settings.set_master_muted(true);
        let off2 = fake_io.playback_frames().len();
        engine.step_review(16).unwrap();
        let p2 = fake_io.playback_frames();
        assert!(p2[off2..].iter().all(|&s| s == 0.0));

        // Unmute via shared AudioMixSettings: restores 0.4
        settings.set_master_muted(false);
        let off3 = fake_io.playback_frames().len();
        engine.step_review(16).unwrap();
        let p3 = fake_io.playback_frames();
        assert!(p3[off3..].iter().all(|&s| (s - 0.4).abs() < 1e-5));
    }
}
