//! Thin process-spawning `ffmpeg`/`ffprobe` adapter backing the existing
//! `LickAudioDecoder` and `BackingSourceFactory` seams.
//!
//! Every spawned child process configures Linux parent-death termination
//! (`PR_SET_PDEATHSIG` -> `SIGTERM`) before `exec` and propagates non-zero exit
//! statuses on EOF.

use crate::audio_codec::{
    self, FlacStereoStream, SAMPLE_RATE, STREAM_CHUNK_FRAMES, WavStereoStream,
};
use crate::lick_library::{LickAudioDecoder, PcmChunkReader};
use crate::practice_rec::{BackingSource, BackingSourceFactory, LockedPlaybackSettings};
use crate::util::{
    configure_background_command, configure_parent_death_sigterm, resolve_bundled_tool,
};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};

fn path_ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Specification for spawning a piped stereo 48 kHz `f32le` `ffmpeg` decoder.
#[derive(Clone, Debug)]
pub struct FfmpegDecodeSpec {
    pub path: PathBuf,
    pub start_s: Option<f64>,
    pub duration_s: Option<f64>,
    pub audio_filter: Option<String>,
}

/// Streaming `ffmpeg` decoder yielding interleaved stereo 48 kHz `f32` PCM.
pub struct FfmpegPcmStream {
    child: Option<Child>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    byte_tail: Vec<u8>,
    pending: Vec<f32>,
    pending_pos: usize,
    eof: bool,
}

impl FfmpegPcmStream {
    pub fn open(spec: &FfmpegDecodeSpec) -> Result<Self, String> {
        let mut cmd = Command::new(resolve_bundled_tool("ffmpeg"));
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        if let Some(start_s) = spec.start_s
            && start_s > 0.0
        {
            cmd.args(["-ss", &format!("{start_s:.6}")]);
        }
        if let Some(duration_s) = spec.duration_s
            && duration_s > 0.0
        {
            cmd.args(["-t", &format!("{duration_s:.6}")]);
        }
        cmd.arg("-i").arg(&spec.path);
        if let Some(ref filter) = spec.audio_filter
            && !filter.is_empty()
        {
            cmd.args(["-af", filter]);
        }
        cmd.args(["-f", "f32le", "-ac", "2", "-ar", "48000", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_parent_death_sigterm(&mut cmd);
        configure_background_command(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("ffmpeg failed to launch: {e}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg stdout pipe missing".to_string())?;
        let stderr = child.stderr.take();
        Ok(Self {
            child: Some(child),
            stdout: Some(stdout),
            stderr,
            byte_tail: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
            eof: false,
        })
    }

    fn finish_child_and_check_status(&mut self) -> Result<(), String> {
        self.stdout.take();
        let mut stderr_text = String::new();
        if let Some(mut se) = self.stderr.take() {
            let _ = se.read_to_string(&mut stderr_text);
        }
        if let Some(mut child) = self.child.take() {
            let status = child
                .wait()
                .map_err(|e| format!("ffmpeg wait failed: {e}"))?;
            if !status.success() {
                let detail = stderr_text.trim();
                return if detail.is_empty() {
                    Err(format!("ffmpeg exited with {status}"))
                } else {
                    Err(format!("ffmpeg exited with {status}: {detail}"))
                };
            }
        }
        Ok(())
    }

    fn refill(&mut self) -> Result<(), String> {
        if self.eof {
            return Ok(());
        }
        self.pending.clear();
        self.pending_pos = 0;

        let mut raw = vec![0u8; STREAM_CHUNK_FRAMES * 2 * 4];
        loop {
            let n = {
                let Some(ref mut stdout) = self.stdout else {
                    self.eof = true;
                    return Ok(());
                };
                loop {
                    match stdout.read(&mut raw) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) => return Err(format!("ffmpeg read error: {e}")),
                    }
                }
            };

            if n == 0 {
                self.eof = true;
                self.finish_child_and_check_status()?;
                return Ok(());
            }

            // Preserve any partial 8-byte stereo frame tail across read boundaries.
            let mut combined = std::mem::take(&mut self.byte_tail);
            combined.extend_from_slice(&raw[..n]);
            let full_bytes = (combined.len() / 8) * 8;
            if full_bytes > 0 {
                self.pending.reserve(full_bytes / 4);
                for chunk in combined[..full_bytes].as_chunks::<4>().0 {
                    self.pending
                        .push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
            }
            if full_bytes < combined.len() {
                self.byte_tail = combined[full_bytes..].to_vec();
            }
            if !self.pending.is_empty() {
                return Ok(());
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

    fn stop_child(&mut self) {
        self.stdout.take();
        self.stderr.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for FfmpegPcmStream {
    fn drop(&mut self) {
        self.stop_child();
    }
}

/// Probe duration in seconds using `ffprobe` with parent-death cleanup.
pub fn probe_ffprobe_duration_s(path: &Path) -> Result<f64, String> {
    let mut cmd = Command::new(resolve_bundled_tool("ffprobe"));
    cmd.args([
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
    ])
    .arg(path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let out = cmd
        .output()
        .map_err(|e| format!("ffprobe failed to launch: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("ffprobe failed: {}", stderr.trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let dur: f64 = text
        .trim()
        .parse()
        .map_err(|e| format!("ffprobe returned invalid duration {text:?}: {e}"))?;
    if !dur.is_finite() || dur < 0.0 {
        return Err(format!("ffprobe returned invalid duration {dur}"));
    }
    Ok(dur)
}

const OVERVIEW_SAMPLE_RATE: u32 = 8_000;

fn decode_waveform_via_ffmpeg(
    path: &Path,
    duration_hint_s: f64,
    bins: usize,
) -> Result<audio_codec::WaveformPeaks, String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-f", "f32le", "-ac", "2", "-ar", "8000", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("ffmpeg waveform launch failed: {e}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ffmpeg waveform stdout missing".to_string())?;
    let mut stderr = child.stderr.take();

    let est_frames = if duration_hint_s.is_finite() && duration_hint_s > 0.0 {
        (duration_hint_s * OVERVIEW_SAMPLE_RATE as f64).round() as u64
    } else {
        0
    };
    let mut binner = audio_codec::StreamingWaveformBinner::new(bins, est_frames);
    let mut raw = vec![0u8; 32 * 1024];
    let mut byte_tail: Vec<u8> = Vec::new();
    let mut samples: Vec<f32> = Vec::new();

    loop {
        let n = loop {
            match stdout.read(&mut raw) {
                Ok(n) => break n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("ffmpeg waveform read error: {e}"));
                }
            }
        };
        if n == 0 {
            break;
        }
        let slice = if byte_tail.is_empty() {
            &raw[..n]
        } else {
            byte_tail.extend_from_slice(&raw[..n]);
            byte_tail.as_slice()
        };
        let full_bytes = (slice.len() / 8) * 8;
        samples.clear();
        samples.reserve(full_bytes / 4);
        for &chunk in slice[..full_bytes].as_chunks::<4>().0 {
            samples.push(f32::from_le_bytes(chunk));
        }
        binner.push_interleaved_stereo(&samples);
        if full_bytes < slice.len() {
            let rem = slice[full_bytes..].to_vec();
            byte_tail = rem;
        } else {
            byte_tail.clear();
        }
    }

    drop(stdout);
    let mut stderr_text = String::new();
    if let Some(ref mut se) = stderr {
        let _ = se.read_to_string(&mut stderr_text);
    }
    let status = child
        .wait()
        .map_err(|e| format!("ffmpeg waveform wait failed: {e}"))?;
    if !status.success() {
        let detail = stderr_text.trim();
        return if detail.is_empty() {
            Err(format!("ffmpeg waveform exited with {status}"))
        } else {
            Err(format!("ffmpeg waveform exited with {status}: {detail}"))
        };
    }
    Ok(binner.finish())
}

/// Extract normalized overview waveform peaks from an audio file without buffering
/// full-song PCM in memory. Uses 8 kHz `ffmpeg` decoding first, with pure-Rust
/// FLAC/WAV fallbacks if `ffmpeg` is unavailable.
pub fn compute_audio_file_waveform_peaks(
    path: &Path,
    duration_hint_s: f64,
    bins: usize,
) -> Result<audio_codec::WaveformPeaks, String> {
    if bins == 0 {
        return Ok(audio_codec::WaveformPeaks::default());
    }
    match decode_waveform_via_ffmpeg(path, duration_hint_s, bins) {
        Ok(peaks) => Ok(peaks),
        Err(ffmpeg_err) => {
            let ext = path_ext_lower(path);
            if ext == "flac"
                && let Ok(Some(mut stream)) = FlacStereoStream::try_open_48k_stereo(path)
            {
                let est = if duration_hint_s.is_finite() && duration_hint_s > 0.0 {
                    (duration_hint_s * SAMPLE_RATE as f64).round() as u64
                } else {
                    0
                };
                let mut binner = audio_codec::StreamingWaveformBinner::new(bins, est);
                while let Some(chunk) = stream.next_chunk(STREAM_CHUNK_FRAMES)? {
                    binner.push_interleaved_stereo(&chunk);
                }
                return Ok(binner.finish());
            }
            if ext == "wav"
                && let Ok(pcm) = audio_codec::decode_wav_stereo_f32(path)
            {
                return Ok(audio_codec::compute_waveform_peaks(&pcm, bins));
            }
            Err(ffmpeg_err)
        }
    }
}

/// Consolidated `LickAudioDecoder` adapter using pure-Rust `audio_codec` first
/// and falling back to parent-death-safe `ffmpeg` / `ffprobe`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CodecLickAudioDecoder;

impl LickAudioDecoder for CodecLickAudioDecoder {
    fn probe_duration_s(&self, path: &Path) -> Result<f64, String> {
        let ext = path_ext_lower(path);
        if ext == "flac"
            && let Ok(d) = audio_codec::probe_flac_duration_s(path)
        {
            return Ok(d);
        }
        if ext == "wav"
            && let Ok(d) = audio_codec::probe_wav_duration_s(path)
        {
            return Ok(d);
        }
        probe_ffprobe_duration_s(path)
    }

    fn open_pcm_48k_stereo(&self, path: &Path) -> Result<Box<dyn PcmChunkReader>, String> {
        let ext = path_ext_lower(path);
        if ext == "flac"
            && let Some(stream) = FlacStereoStream::try_open_48k_stereo(path)?
        {
            return Ok(Box::new(FlacChunkAdapter(stream)));
        }
        if ext == "wav"
            && let Some(stream) = WavStereoStream::try_open_48k_stereo(path)?
        {
            return Ok(Box::new(WavChunkAdapter(stream)));
        }
        let stream = FfmpegPcmStream::open(&FfmpegDecodeSpec {
            path: path.to_path_buf(),
            start_s: None,
            duration_s: None,
            audio_filter: None,
        })?;
        Ok(Box::new(FfmpegChunkAdapter(stream)))
    }
}

struct FlacChunkAdapter(FlacStereoStream);
impl PcmChunkReader for FlacChunkAdapter {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String> {
        self.0.next_chunk(STREAM_CHUNK_FRAMES)
    }
}

struct WavChunkAdapter(WavStereoStream);
impl PcmChunkReader for WavChunkAdapter {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String> {
        self.0.next_chunk(STREAM_CHUNK_FRAMES)
    }
}

struct FfmpegChunkAdapter(FfmpegPcmStream);
impl PcmChunkReader for FfmpegChunkAdapter {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String> {
        self.0.next_chunk(STREAM_CHUNK_FRAMES)
    }
}

struct FlacBackingSource(FlacStereoStream);
impl BackingSource for FlacBackingSource {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        self.0.read_frames(out)
    }

    fn seek_frame(&mut self, frame: usize) -> Result<(), String> {
        self.0.seek_frame(frame)
    }

    fn current_frame(&self) -> usize {
        self.0.current_frame()
    }
}

struct FfmpegBackingSource {
    path: PathBuf,
    start_s: f64,
    duration_s: f64,
    locked: LockedPlaybackSettings,
    stream: FfmpegPcmStream,
    current_frame: usize,
}

impl FfmpegBackingSource {
    fn open(
        path: &Path,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
    ) -> Result<Self, String> {
        let stream = Self::spawn_from_offset(path, start_s, duration_s, locked, 0.0)?;
        Ok(Self {
            path: path.to_path_buf(),
            start_s: start_s.max(0.0),
            duration_s: duration_s.max(0.0),
            locked,
            stream,
            current_frame: 0,
        })
    }

    fn spawn_from_offset(
        path: &Path,
        start_s: f64,
        duration_s: f64,
        locked: LockedPlaybackSettings,
        stream_offset_s: f64,
    ) -> Result<FfmpegPcmStream, String> {
        let speed = locked.speed.clamp(0.5, 1.5);
        let pitch = 2.0f64.powf(locked.transpose as f64 / 12.0);
        let song_offset_s = (start_s + stream_offset_s * speed).max(0.0);
        let rem_song_s = if duration_s > 0.0 {
            let r = duration_s - stream_offset_s * speed;
            if r <= 0.0 {
                return FfmpegPcmStream::open(&FfmpegDecodeSpec {
                    path: path.to_path_buf(),
                    start_s: Some(song_offset_s),
                    duration_s: Some(0.001),
                    audio_filter: Some(format!("rubberband=tempo={speed:.6}:pitch={pitch:.6}")),
                });
            }
            Some(r)
        } else {
            None
        };
        FfmpegPcmStream::open(&FfmpegDecodeSpec {
            path: path.to_path_buf(),
            start_s: Some(song_offset_s),
            duration_s: rem_song_s,
            audio_filter: Some(format!("rubberband=tempo={speed:.6}:pitch={pitch:.6}")),
        })
    }
}

impl BackingSource for FfmpegBackingSource {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let got = self.stream.read_frames(out)?;
        self.current_frame += got;
        Ok(got)
    }

    fn seek_frame(&mut self, frame: usize) -> Result<(), String> {
        let offset_s = frame as f64 / SAMPLE_RATE as f64;
        let next = Self::spawn_from_offset(
            &self.path,
            self.start_s,
            self.duration_s,
            self.locked,
            offset_s,
        )?;
        self.stream = next;
        self.current_frame = frame;
        Ok(())
    }

    fn current_frame(&self) -> usize {
        self.current_frame
    }
}

/// Production `BackingSourceFactory` delegating unity playback to pure-Rust
/// `FlacStereoStream` and speed/Transpose playback to parent-death-safe `ffmpeg`.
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
            .or_else(|| self.tracks.get("full"))
            .ok_or_else(|| format!("audio mix '{mix_mode}' not available"))?;
        if locked.is_unity() {
            Ok(Box::new(FlacBackingSource(FlacStereoStream::open(
                path, start_s, duration_s,
            )?)))
        } else {
            Ok(Box::new(FfmpegBackingSource::open(
                path, start_s, duration_s, locked,
            )?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    static PATH_LOCK: Mutex<()> = Mutex::new(());

    fn tmp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!(
            "maple-ffmpeg-test-{}-{nanos}-{name}",
            std::process::id()
        ));
        fs::create_dir_all(&d).expect("mkdir");
        d
    }

    #[cfg(unix)]
    fn with_fake_ffmpeg<T>(script_body: &str, f: impl FnOnce() -> T) -> T {
        let _guard = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let bin_dir = tmp_dir("bin");
        let ffmpeg_path = bin_dir.join("ffmpeg");
        fs::write(&ffmpeg_path, script_body).expect("write fake ffmpeg");
        let mut perms = fs::metadata(&ffmpeg_path).expect("stat").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&ffmpeg_path, perms).expect("chmod");

        let old_path = std::env::var_os("PATH");
        let new_path = match old_path {
            Some(ref old) => {
                let mut p = bin_dir.as_os_str().to_os_string();
                p.push(":");
                p.push(old);
                p
            }
            None => bin_dir.as_os_str().to_os_string(),
        };
        // SAFETY: serialized by PATH_LOCK for the duration of this test helper.
        unsafe {
            std::env::set_var("PATH", &new_path);
        }
        let result = f();
        // SAFETY: serialized by PATH_LOCK; restores original PATH.
        unsafe {
            if let Some(old) = old_path {
                std::env::set_var("PATH", old);
            } else {
                std::env::remove_var("PATH");
            }
        }
        let _ = fs::remove_dir_all(&bin_dir);
        result
    }

    #[cfg(unix)]
    #[test]
    fn ffmpeg_stream_decodes_f32le_framing_and_verifies_pdeathsig_sigterm() {
        let script = r#"#!/usr/bin/env python3
import ctypes, signal, struct, sys
libc = ctypes.CDLL("libc.so.6")
sig = ctypes.c_int(0)
rc = libc.prctl(2, ctypes.byref(sig))
if rc != 0 or sig.value != int(signal.SIGTERM):
    sys.stderr.write(f"expected PDEATHSIG={int(signal.SIGTERM)}, got {sig.value} (rc={rc})\n")
    sys.exit(42)
# Write 3 stereo frames in split chunks to test partial-frame buffering.
data = struct.pack("<6f", 0.25, -0.25, 0.5, -0.5, 0.75, -0.75)
sys.stdout.buffer.write(data[:5])
sys.stdout.buffer.flush()
sys.stdout.buffer.write(data[5:])
sys.stdout.buffer.flush()
"#;
        with_fake_ffmpeg(script, || {
            let mut stream = FfmpegPcmStream::open(&FfmpegDecodeSpec {
                path: PathBuf::from("dummy.mp3"),
                start_s: None,
                duration_s: None,
                audio_filter: None,
            })
            .expect("open fake ffmpeg");
            let mut out = vec![0.0f32; 8];
            let got = stream.read_frames(&mut out).expect("read frames");
            assert_eq!(got, 3);
            assert_eq!(&out[..6], &[0.25, -0.25, 0.5, -0.5, 0.75, -0.75]);
            assert_eq!(stream.read_frames(&mut out).expect("eof"), 0);
        });
    }

    #[cfg(unix)]
    #[test]
    fn codec_lick_decoder_and_file_backing_factory_route_wav_flac_and_ffmpeg() {
        let dir = tmp_dir("seams");
        let wav_path = dir.join("clip.wav");
        let wav_bytes = audio_codec::encode_wav_stereo_i16(&[16_384, -16_384, 0, 0], SAMPLE_RATE);
        fs::write(&wav_path, &wav_bytes).expect("write wav");

        let decoder = CodecLickAudioDecoder;
        let dur = decoder.probe_duration_s(&wav_path).expect("probe wav dur");
        assert!((dur - 2.0 / SAMPLE_RATE as f64).abs() < 1e-9);
        let mut reader = decoder
            .open_pcm_48k_stereo(&wav_path)
            .expect("open wav reader");
        let chunk = reader.next_chunk().expect("read wav").expect("some");
        assert_eq!(chunk.len(), 4);
        assert!((chunk[0] - 0.5).abs() < 1e-4);
        assert!((chunk[1] + 0.5).abs() < 1e-4);

        // Non-native extension falls back to fake ffmpeg via CodecLickAudioDecoder
        // and non-unity FileBackingSourceFactory passes rubberband filter + seek_frame.
        let fake_script = r#"#!/usr/bin/env python3
import struct, sys
args = " ".join(sys.argv[1:])
if "rubberband=" in args and "-ss 0.500000" in args:
    sys.stdout.buffer.write(struct.pack("<2f", 0.5, -0.5))
else:
    sys.stdout.buffer.write(struct.pack("<2f", 0.125, -0.125))
sys.stdout.buffer.flush()
"#;
        with_fake_ffmpeg(fake_script, || {
            let fake_mp3 = dir.join("clip.mp3");
            fs::write(&fake_mp3, b"fake").expect("write fake mp3");
            let mut mp3_reader = decoder
                .open_pcm_48k_stereo(&fake_mp3)
                .expect("open mp3 via ffmpeg");
            let c = mp3_reader.next_chunk().expect("chunk").expect("some");
            assert_eq!(c, vec![0.125, -0.125]);

            let mut tracks = BTreeMap::new();
            tracks.insert("full".to_string(), fake_mp3);
            let factory = FileBackingSourceFactory::new(tracks);
            let mut src = factory
                .open("full", 0.0, 4.0, LockedPlaybackSettings::clamped(1.0, 2))
                .expect("open non-unity backing");
            let mut buf = vec![0.0f32; 2];
            assert_eq!(src.read_frames(&mut buf).expect("read initial"), 1);
            assert_eq!(buf, vec![0.125, -0.125]);
            src.seek_frame((SAMPLE_RATE / 2) as usize)
                .expect("seek non-unity");
            assert_eq!(src.read_frames(&mut buf).expect("read after seek"), 1);
            assert_eq!(buf, vec![0.5, -0.5]);
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn ffmpeg_stream_propagates_non_zero_exit_error() {
        let script = r#"#!/usr/bin/env bash
echo "boom: corrupt input" >&2
exit 7
"#;
        with_fake_ffmpeg(script, || {
            let mut stream = FfmpegPcmStream::open(&FfmpegDecodeSpec {
                path: PathBuf::from("bad.mp3"),
                start_s: None,
                duration_s: None,
                audio_filter: None,
            })
            .expect("spawn fake ffmpeg");
            let mut out = vec![0.0f32; 16];
            let err = stream
                .read_frames(&mut out)
                .expect_err("expected error on non-zero exit");
            assert!(
                err.contains("corrupt input"),
                "expected stderr detail in '{err}'"
            );
        });
    }

    #[test]
    fn compute_audio_file_waveform_peaks_decodes_wav_and_normalizes() {
        let _guard = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tmp_dir("wf-peaks");
        let wav_path = dir.join("tone.wav");
        let mut samples = Vec::with_capacity(4800 * 2);
        for i in 0..4800 {
            let v = if i < 1200 {
                0
            } else {
                (((i as f64) * 0.08).sin() * 20_000.0) as i16
            };
            samples.push(v);
            samples.push(v);
        }
        fs::write(
            &wav_path,
            audio_codec::encode_wav_stereo_i16(&samples, SAMPLE_RATE),
        )
        .expect("write wav");
        let peaks = compute_audio_file_waveform_peaks(&wav_path, 0.1, 32).expect("wf peaks");
        assert_eq!(peaks.peaks.len(), 32);
        assert_eq!(peaks.rms.len(), 32);
        let max_p = peaks.peaks.iter().copied().fold(0.0f32, f32::max);
        assert!(max_p > 0.9, "expected normalized peak > 0.9, got {max_p}");
        assert!(peaks.peaks[0] < 0.05, "expected leading silence");
        let _ = fs::remove_dir_all(&dir);
    }
}
