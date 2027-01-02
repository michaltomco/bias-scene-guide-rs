//! Thin process-spawning `ffmpeg`/`ffprobe` adapter implementing [`AudioCodec`].
//!
//! Every spawned child process configures Linux parent-death termination
//! (`PR_SET_PDEATHSIG` -> `SIGTERM`) before `exec` and propagates non-zero exit
//! statuses on EOF.

use crate::audio_codec::{
    self, AudioCodec, AudioDecodeSpec, FlacStereoStream, PcmStream, SAMPLE_RATE,
    STREAM_CHUNK_FRAMES, WavStereoStream,
};
use crate::song_bundle::{AudioMetadataTags, BundleAudioTranscoder, BundleBitrate, BundleFormat};
use crate::util::{
    configure_background_command, configure_parent_death_sigterm, resolve_bundled_tool,
};
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};

#[cfg(all(test, unix))]
thread_local! {
    static FAKE_FFMPEG_BIN: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

fn resolve_ffmpeg_bin() -> std::path::PathBuf {
    #[cfg(all(test, unix))]
    if let Some(path) = FAKE_FFMPEG_BIN.with(|slot| slot.borrow().clone()) {
        return path;
    }
    resolve_bundled_tool("ffmpeg")
}

fn format_ffmpeg_exit_err(status: std::process::ExitStatus, stderr_text: &str) -> String {
    let detail = stderr_text.trim();
    if detail.is_empty() {
        format!("ffmpeg exited with {status}")
    } else {
        format!("ffmpeg exited with {status}: {detail}")
    }
}

fn path_ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Streaming `ffmpeg` decoder yielding interleaved `f32` PCM.
pub struct FfmpegPcmStream {
    child: Option<Child>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    channels: usize,
    byte_tail: Vec<u8>,
    pending: Vec<f32>,
    pending_pos: usize,
    eof: bool,
}

impl FfmpegPcmStream {
    pub fn open_spec(spec: &AudioDecodeSpec) -> Result<Self, String> {
        let channels = spec.channels.max(1);
        let sample_rate = spec.sample_rate.max(1);
        let mut cmd = Command::new(resolve_ffmpeg_bin());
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
        if let Some(filter) = spec.effective_audio_filter() {
            cmd.args(["-af", &filter]);
        }
        cmd.args([
            "-f",
            "f32le",
            "-ac",
            &channels.to_string(),
            "-ar",
            &sample_rate.to_string(),
            "pipe:1",
        ])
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
            channels: channels as usize,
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
                return Err(format_ffmpeg_exit_err(status, &stderr_text));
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

            // Preserve any partial frame tail across read boundaries.
            let frame_bytes = self.channels * 4;
            let mut combined = std::mem::take(&mut self.byte_tail);
            combined.extend_from_slice(&raw[..n]);
            let full_bytes = (combined.len() / frame_bytes) * frame_bytes;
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
        let ch = self.channels;
        let want_frames = out.len() / ch;
        let mut written = 0usize;
        while written < want_frames {
            if self.pending_pos >= self.pending.len() {
                self.refill()?;
                if self.pending_pos >= self.pending.len() {
                    break;
                }
            }
            let avail = (self.pending.len() - self.pending_pos) / ch;
            let take = avail.min(want_frames - written);
            let src_start = self.pending_pos;
            let src_end = src_start + take * ch;
            let dst_start = written * ch;
            let dst_end = dst_start + take * ch;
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
        let mut buf = vec![0.0f32; frames * self.channels];
        let got = self.read_frames(&mut buf)?;
        if got == 0 {
            return Ok(None);
        }
        buf.truncate(got * self.channels);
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

impl PcmStream for FfmpegPcmStream {
    fn read_frames(&mut self, out: &mut [f32]) -> Result<usize, String> {
        FfmpegPcmStream::read_frames(self, out)
    }

    fn next_chunk(&mut self, chunk_frames: usize) -> Result<Option<Vec<f32>>, String> {
        FfmpegPcmStream::next_chunk(self, chunk_frames)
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
    configure_parent_death_sigterm(&mut cmd);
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

/// Production [`AudioCodec`] combining pure-Rust native FLAC/WAV fast-paths with
/// bundled `ffmpeg`/`ffprobe` fallbacks over the single shared streaming pipe.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemAudioCodec;

impl AudioCodec for SystemAudioCodec {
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

    fn open_stream(&self, spec: &AudioDecodeSpec) -> Result<Box<dyn PcmStream>, String> {
        let can_use_native = spec.is_unity()
            && spec.sample_rate == SAMPLE_RATE
            && spec.channels == 2
            && spec.audio_filter.is_none();
        if can_use_native {
            let ext = path_ext_lower(&spec.path);
            if ext == "flac" {
                if spec.start_s.is_some() || spec.duration_s.is_some() {
                    if let Ok(stream) = FlacStereoStream::open(
                        &spec.path,
                        spec.start_s.unwrap_or(0.0),
                        spec.duration_s.unwrap_or(0.0),
                    ) {
                        return Ok(Box::new(stream));
                    }
                } else if let Some(stream) = FlacStereoStream::try_open_48k_stereo(&spec.path)? {
                    return Ok(Box::new(stream));
                }
            } else if ext == "wav"
                && spec.start_s.is_none()
                && spec.duration_s.is_none()
                && let Some(stream) = WavStereoStream::try_open_48k_stereo(&spec.path)?
            {
                return Ok(Box::new(stream));
            }
        }
        Ok(Box::new(FfmpegPcmStream::open_spec(spec)?))
    }

    fn decode_window_stereo_f32(
        &self,
        path: &Path,
        start_s: f64,
        duration_s: f64,
    ) -> Result<Vec<f32>, String> {
        match path_ext_lower(path).as_str() {
            "flac" => audio_codec::decode_flac_window_stereo_f32(path, start_s, duration_s),
            "wav" => audio_codec::decode_wav_window_stereo_f32(path, start_s, duration_s),
            _ => {
                let start = start_s.max(0.0);
                let dur = duration_s.max(0.5);
                let target_frames = (dur * SAMPLE_RATE as f64).round() as usize;
                let spec = AudioDecodeSpec::new(path)
                    .with_range(if start > 0.0 { Some(start) } else { None }, Some(dur));
                let mut stream = FfmpegPcmStream::open_spec(&spec)?;
                let mut out = Vec::with_capacity(target_frames * 2);
                while let Some(chunk) = stream.next_chunk(STREAM_CHUNK_FRAMES)? {
                    out.extend_from_slice(&chunk);
                }
                out.truncate(target_frames * 2);
                if out.is_empty() {
                    return Err(format!(
                        "No audio frames decoded from {} at {start:.2}s",
                        path.display()
                    ));
                }
                Ok(out)
            }
        }
    }

    fn compute_waveform_peaks(
        &self,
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
}

fn decode_waveform_via_ffmpeg(
    path: &Path,
    duration_hint_s: f64,
    bins: usize,
) -> Result<audio_codec::WaveformPeaks, String> {
    let spec = AudioDecodeSpec::new(path).with_sample_rate(OVERVIEW_SAMPLE_RATE);
    let mut stream = FfmpegPcmStream::open_spec(&spec)?;
    let est_frames = if duration_hint_s.is_finite() && duration_hint_s > 0.0 {
        (duration_hint_s * OVERVIEW_SAMPLE_RATE as f64).round() as u64
    } else {
        0
    };
    let mut binner = audio_codec::StreamingWaveformBinner::new(bins, est_frames);
    while let Some(chunk) = stream.next_chunk(4096)? {
        binner.push_interleaved_stereo(&chunk);
    }
    Ok(binner.finish())
}

/// Extract normalized overview waveform peaks from an audio file without buffering
/// full-song PCM in memory. Uses 8 kHz bundled `ffmpeg` streaming first, with
/// pure-Rust FLAC/WAV fallbacks if `ffmpeg` is unavailable.
#[cfg(test)]
pub fn compute_audio_file_waveform_peaks(
    path: &Path,
    duration_hint_s: f64,
    bins: usize,
) -> Result<audio_codec::WaveformPeaks, String> {
    SystemAudioCodec.compute_waveform_peaks(path, duration_hint_s, bins)
}

/// Production [`BundleAudioTranscoder`] spawning bundled `ffmpeg` with
/// Linux parent-death `SIGTERM` cleanup (`PR_SET_PDEATHSIG`).
#[derive(Clone, Copy, Debug, Default)]
pub struct FfmpegBundleTranscoder;

impl BundleAudioTranscoder for FfmpegBundleTranscoder {
    fn transcode(
        &self,
        input_path: &Path,
        output_path: &Path,
        format: BundleFormat,
        bitrate: &BundleBitrate,
        tags: &AudioMetadataTags,
    ) -> Result<(), String> {
        bitrate.validate_for(format)?;

        let mut cmd = Command::new(resolve_ffmpeg_bin());
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(input_path)
            .arg("-vn");

        match format {
            BundleFormat::M4a => {
                let BundleBitrate::Kbps(kbps) = bitrate else {
                    return Err("M4A format requires a numeric kbps bitrate.".to_string());
                };
                cmd.args([
                    "-c:a",
                    "aac",
                    "-b:a",
                    &format!("{kbps}k"),
                    "-movflags",
                    "+faststart",
                ]);
            }
            BundleFormat::Opus => {
                let BundleBitrate::Kbps(kbps) = bitrate else {
                    return Err("Opus format requires a numeric kbps bitrate.".to_string());
                };
                cmd.args(["-c:a", "libopus", "-b:a", &format!("{kbps}k"), "-vbr", "on"]);
            }
            BundleFormat::Mp3 => {
                cmd.args(["-c:a", "libmp3lame"]);
                match bitrate {
                    BundleBitrate::Mp3Vbr(q) => {
                        cmd.args(["-q:a", &q.to_string()]);
                    }
                    BundleBitrate::Kbps(kbps) => {
                        cmd.args(["-b:a", &format!("{kbps}k")]);
                    }
                }
            }
        }
        cmd.args(["-ar", "48000", "-ac", "2"]);

        cmd.args([
            "-metadata",
            &format!("title={}", tags.title),
            "-metadata",
            &format!("album={}", tags.album),
            "-metadata",
            &format!("track={}", tags.track),
        ])
        .arg(output_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

        configure_parent_death_sigterm(&mut cmd);
        configure_background_command(&mut cmd);

        let out = cmd
            .output()
            .map_err(|e| format!("ffmpeg failed to launch: {e}"))?;
        if !out.status.success() {
            let detail = String::from_utf8_lossy(&out.stderr);
            return Err(format_ffmpeg_exit_err(out.status, &detail));
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
pub(crate) use tests::with_fake_ffmpeg;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::practice_rec::{BackingTracks, LockedPlaybackSettings};
    #[cfg(unix)]
    use std::collections::BTreeMap;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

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
    struct FakeFfmpegGuard {
        prev_bin: Option<PathBuf>,
        bin_dir: PathBuf,
    }

    #[cfg(unix)]
    impl Drop for FakeFfmpegGuard {
        fn drop(&mut self) {
            FAKE_FFMPEG_BIN.with(|slot| {
                *slot.borrow_mut() = self.prev_bin.take();
            });
            let _ = fs::remove_dir_all(&self.bin_dir);
        }
    }

    #[cfg(unix)]
    pub(crate) fn with_fake_ffmpeg<T>(script_body: &str, f: impl FnOnce() -> T) -> T {
        let bin_dir = tmp_dir("bin");
        let ffmpeg_path = bin_dir.join("ffmpeg");
        fs::write(&ffmpeg_path, script_body).expect("write fake ffmpeg");
        let mut perms = fs::metadata(&ffmpeg_path).expect("stat").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&ffmpeg_path, perms).expect("chmod");

        let prev_bin = FAKE_FFMPEG_BIN.with(|slot| slot.borrow_mut().replace(ffmpeg_path));
        let _restore = FakeFfmpegGuard { prev_bin, bin_dir };
        f()
    }

    #[cfg(unix)]
    fn write_test_flac(path: &Path, frames: usize) {
        use flacenc::component::BitRepr;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = (((i as f64) * 0.05).sin() * 16_000.0) as i32;
            samples.push(v);
            samples.push(-v);
        }
        let cfg = flacenc::config::Encoder::default();
        let verified = flacenc::error::Verify::into_verified(cfg).expect("verify config");
        let source =
            flacenc::source::MemSource::from_samples(&samples, 2, 16, SAMPLE_RATE as usize);
        let stream =
            flacenc::encode_with_fixed_block_size(&verified, source, 1024).expect("encode flac");
        let mut sink = flacenc::bitsink::ByteSink::new();
        stream.write(&mut sink).expect("serialize flac");
        fs::write(path, sink.as_slice()).expect("write flac");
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
            let mut stream = FfmpegPcmStream::open_spec(&AudioDecodeSpec::new("dummy.mp3"))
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
    fn system_audio_codec_and_backing_tracks_route_wav_flac_and_ffmpeg() {
        let dir = tmp_dir("seams");
        let wav_path = dir.join("clip.wav");
        let wav_bytes = audio_codec::encode_wav_stereo_i16(&[16_384, -16_384, 0, 0], SAMPLE_RATE);
        fs::write(&wav_path, &wav_bytes).expect("write wav");

        let codec = SystemAudioCodec;
        let dur = codec.probe_duration_s(&wav_path).expect("probe wav dur");
        assert!((dur - 2.0 / SAMPLE_RATE as f64).abs() < 1e-9);
        let mut reader = codec
            .open_stream(&AudioDecodeSpec::new(&wav_path))
            .expect("open wav reader");
        let chunk = reader
            .next_chunk(STREAM_CHUNK_FRAMES)
            .expect("read wav")
            .expect("some");
        assert_eq!(chunk.len(), 4);
        assert!((chunk[0] - 0.5).abs() < 1e-4);
        assert!((chunk[1] + 0.5).abs() < 1e-4);

        // Non-native extension falls back to fake ffmpeg via SystemAudioCodec
        // and non-unity BackingTracks passes rubberband filter + seek_frame.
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
            let mut mp3_reader = codec
                .open_stream(&AudioDecodeSpec::new(&fake_mp3))
                .expect("open mp3 via ffmpeg");
            let c = mp3_reader
                .next_chunk(STREAM_CHUNK_FRAMES)
                .expect("chunk")
                .expect("some");
            assert_eq!(c, vec![0.125, -0.125]);

            let mut tracks = BTreeMap::new();
            tracks.insert("full".to_string(), fake_mp3);
            let backing = BackingTracks::new(tracks, Arc::new(SystemAudioCodec));
            let mut src = backing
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
            let mut stream = FfmpegPcmStream::open_spec(&AudioDecodeSpec::new("bad.mp3"))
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

    #[cfg(unix)]
    #[test]
    fn file_backing_factory_routes_unity_non_flac_to_ffmpeg_without_rubberband() {
        let dir = tmp_dir("unity-non-flac");
        let fake_script = r#"#!/usr/bin/env python3
import struct, sys
args = " ".join(sys.argv[1:])
if "rubberband=" in args:
    sys.stderr.write(f"unexpected rubberband filter at unity: {args}\n")
    sys.exit(55)
if "-ss 0.250000" in args:
    sys.stdout.buffer.write(struct.pack("<2f", 0.75, -0.75))
else:
    sys.stdout.buffer.write(struct.pack("<2f", 0.25, -0.25))
sys.stdout.buffer.flush()
"#;
        with_fake_ffmpeg(fake_script, || {
            for ext in ["m4a", "opus", "mp3"] {
                let path = dir.join(format!("full.{ext}"));
                fs::write(&path, b"fake").expect("write fake audio");
                let mut tracks = BTreeMap::new();
                tracks.insert("full".to_string(), path);
                let backing = BackingTracks::new(tracks, Arc::new(SystemAudioCodec));
                let mut src = backing
                    .open("full", 0.0, 2.0, LockedPlaybackSettings::clamped(1.0, 0))
                    .expect("open unity non-flac backing");
                let mut buf = vec![0.0f32; 2];
                assert_eq!(src.read_frames(&mut buf).expect("read initial"), 1);
                assert_eq!(buf, vec![0.25, -0.25]);
                src.seek_frame((SAMPLE_RATE / 4) as usize)
                    .expect("seek unity non-flac");
                assert_eq!(src.read_frames(&mut buf).expect("read after seek"), 1);
                assert_eq!(buf, vec![0.75, -0.75]);
            }
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn file_backing_factory_keeps_unity_flac_on_native_stream() {
        let dir = tmp_dir("unity-flac");
        let flac_path = dir.join("full.flac");
        write_test_flac(&flac_path, 4800);
        let fail_ffmpeg = r#"#!/usr/bin/env bash
echo "ffmpeg must not be called for unity flac" >&2
exit 99
"#;
        with_fake_ffmpeg(fail_ffmpeg, || {
            let mut tracks = BTreeMap::new();
            tracks.insert("full".to_string(), flac_path);
            let backing = BackingTracks::new(tracks, Arc::new(SystemAudioCodec));
            let mut src = backing
                .open("full", 0.0, 0.1, LockedPlaybackSettings::clamped(1.0, 0))
                .expect("open unity flac backing");
            let mut buf = vec![0.0f32; 16];
            let got = src.read_frames(&mut buf).expect("read native flac");
            assert_eq!(got, 8);
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn decode_audio_window_uses_native_flac_and_wav_without_ffmpeg() {
        let dir = tmp_dir("window-native");
        let flac_path = dir.join("song.flac");
        write_test_flac(&flac_path, SAMPLE_RATE as usize);
        let wav_path = dir.join("song.wav");
        let mut wav_samples = Vec::with_capacity(SAMPLE_RATE as usize * 2);
        for i in 0..SAMPLE_RATE as usize {
            let v = if i < (SAMPLE_RATE / 2) as usize {
                8_192i16
            } else {
                16_384i16
            };
            wav_samples.push(v);
            wav_samples.push(-v);
        }
        fs::write(
            &wav_path,
            audio_codec::encode_wav_stereo_i16(&wav_samples, SAMPLE_RATE),
        )
        .expect("write wav");

        let fail_ffmpeg = r#"#!/usr/bin/env bash
echo "ffmpeg must not be called for flac or wav" >&2
exit 99
"#;
        with_fake_ffmpeg(fail_ffmpeg, || {
            let flac_win = SystemAudioCodec
                .decode_window_stereo_f32(&flac_path, 0.25, 0.5)
                .expect("native flac window");
            assert_eq!(flac_win.len(), (SAMPLE_RATE / 2) as usize * 2);

            let wav_win = SystemAudioCodec
                .decode_window_stereo_f32(&wav_path, 0.5, 0.5)
                .expect("native wav window");
            assert_eq!(wav_win.len(), (SAMPLE_RATE / 2) as usize * 2);
            assert!((wav_win[0] - 0.5).abs() < 1e-3, "got {}", wav_win[0]);
            assert!((wav_win[1] + 0.5).abs() < 1e-3, "got {}", wav_win[1]);

            let past_eof = SystemAudioCodec
                .decode_window_stereo_f32(&wav_path, 5.0, 0.5)
                .expect_err("expected error past EOF");
            assert!(past_eof.contains("No audio frames decoded"), "{past_eof}");
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn decode_audio_window_falls_back_to_ffmpeg_and_propagates_errors() {
        let dir = tmp_dir("window-ffmpeg");
        let fake_script = r#"#!/usr/bin/env python3
import struct, sys
args = sys.argv[1:]
if "-ss" not in args or "1.250000" not in args or "-t" not in args or "0.500000" not in args:
    sys.stderr.write(f"unexpected args: {args}\n")
    sys.exit(44)
# Emit slightly more than 0.5s to verify truncation to target_frames * 2.
frames = 24000 + 10
data = struct.pack("<2f", 0.3, -0.3) * frames
sys.stdout.buffer.write(data)
sys.stdout.buffer.flush()
"#;
        with_fake_ffmpeg(fake_script, || {
            for ext in ["m4a", "opus", "mp3"] {
                let p = dir.join(format!("full.{ext}"));
                fs::write(&p, b"fake").expect("write fake");
                let win = SystemAudioCodec
                    .decode_window_stereo_f32(&p, 1.25, 0.2)
                    .expect("ffmpeg window decode");
                assert_eq!(win.len(), (SAMPLE_RATE / 2) as usize * 2);
                assert!((win[0] - 0.3).abs() < 1e-6);
                assert!((win[1] + 0.3).abs() < 1e-6);
            }
        });

        let empty_script = "#!/usr/bin/env bash\nexit 0\n";
        with_fake_ffmpeg(empty_script, || {
            let p = dir.join("empty.m4a");
            fs::write(&p, b"fake").expect("write fake");
            let err = SystemAudioCodec
                .decode_window_stereo_f32(&p, 0.0, 0.5)
                .expect_err("expected empty output error");
            assert!(err.contains("No audio frames decoded"), "{err}");
        });

        let fail_script = "#!/usr/bin/env bash\necho \"bad codec\" >&2\nexit 9\n";
        with_fake_ffmpeg(fail_script, || {
            let p = dir.join("bad.opus");
            fs::write(&p, b"fake").expect("write fake");
            let err = SystemAudioCodec
                .decode_window_stereo_f32(&p, 0.0, 0.5)
                .expect_err("expected non-zero exit error");
            assert!(err.contains("bad codec"), "{err}");
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn system_audio_codec_waveform_uses_shared_pipe_and_bundled_resolver() {
        let dir = tmp_dir("sys-codec-wf");
        let m4a_path = dir.join("song.m4a");
        fs::write(&m4a_path, b"fake").expect("write fake");
        let script = r#"#!/usr/bin/env python3
import struct, sys
args = sys.argv[1:]
if "-ar" not in args or "8000" not in args or "-ac" not in args or "2" not in args:
    sys.stderr.write(f"unexpected waveform args: {args}\n")
    sys.exit(43)
# First half silent, second half loud, split across non-aligned byte boundary.
data = struct.pack("<8f", 0.0, 0.0, 0.0, 0.0, 0.8, -0.8, 0.8, -0.8)
sys.stdout.buffer.write(data[:3])
sys.stdout.buffer.flush()
sys.stdout.buffer.write(data[3:])
sys.stdout.buffer.flush()
"#;
        with_fake_ffmpeg(script, || {
            let peaks = SystemAudioCodec
                .compute_waveform_peaks(&m4a_path, 0.01, 2)
                .expect("waveform via shared ffmpeg pipe");
            assert_eq!(peaks.peaks.len(), 2);
            assert!(peaks.peaks[0] < 0.01);
            assert!((peaks.peaks[1] - 1.0).abs() < 1e-6);
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn ffmpeg_bundle_transcoder_passes_exact_codec_bitrate_metadata_and_pdeathsig() {
        let dir = tmp_dir("bundle-transcode");
        let input = dir.join("full.flac");
        fs::write(&input, b"fake-flac").expect("write input");
        let args_log = dir.join("args.json");
        let script = format!(
            r#"#!/usr/bin/env python3
import ctypes, json, signal, sys
libc = ctypes.CDLL("libc.so.6")
sig = ctypes.c_int(0)
rc = libc.prctl(2, ctypes.byref(sig))
if rc != 0 or sig.value != int(signal.SIGTERM):
    sys.stderr.write(f"expected PDEATHSIG={{int(signal.SIGTERM)}}, got {{sig.value}}\n")
    sys.exit(42)
with open({:?}, "w") as f:
    json.dump(sys.argv[1:], f)
out_path = sys.argv[-1]
with open(out_path, "wb") as out:
    out.write(b"encoded")
"#,
            args_log.to_string_lossy().to_string()
        );
        let tags = AudioMetadataTags {
            title: "Pneuma (Full)".to_string(),
            album: "Pneuma".to_string(),
            track: "1/3".to_string(),
        };
        let tc = FfmpegBundleTranscoder;
        let read_args = || -> Vec<String> {
            serde_json::from_str(&fs::read_to_string(&args_log).expect("read args")).unwrap()
        };

        with_fake_ffmpeg(&script, || {
            let m4a_out = dir.join("full.m4a");
            tc.transcode(
                &input,
                &m4a_out,
                BundleFormat::M4a,
                &BundleBitrate::Kbps(192),
                &tags,
            )
            .expect("transcode m4a");
            let m4a_args = read_args();
            for expected in [
                "-vn",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-movflags",
                "+faststart",
                "title=Pneuma (Full)",
                "album=Pneuma",
                "track=1/3",
            ] {
                assert!(
                    m4a_args.iter().any(|a| a == expected),
                    "missing '{expected}' in {m4a_args:?}"
                );
            }

            let opus_out = dir.join("full.opus");
            tc.transcode(
                &input,
                &opus_out,
                BundleFormat::Opus,
                &BundleBitrate::Kbps(128),
                &tags,
            )
            .expect("transcode opus");
            let opus_args = read_args();
            for expected in [
                "-vn",
                "-c:a",
                "libopus",
                "-b:a",
                "128k",
                "-vbr",
                "on",
                "-ar",
                "48000",
                "-ac",
                "2",
                "title=Pneuma (Full)",
            ] {
                assert!(
                    opus_args.iter().any(|a| a == expected),
                    "missing '{expected}' in {opus_args:?}"
                );
            }

            let mp3_vbr_out = dir.join("full-vbr.mp3");
            tc.transcode(
                &input,
                &mp3_vbr_out,
                BundleFormat::Mp3,
                &BundleBitrate::Mp3Vbr(2),
                &tags,
            )
            .expect("transcode mp3 vbr");
            let mp3_vbr_args = read_args();
            for expected in [
                "-c:a",
                "libmp3lame",
                "-q:a",
                "2",
                "-ar",
                "48000",
                "-ac",
                "2",
            ] {
                assert!(
                    mp3_vbr_args.iter().any(|a| a == expected),
                    "missing '{expected}' in {mp3_vbr_args:?}"
                );
            }

            let mp3_cbr_out = dir.join("full-cbr.mp3");
            tc.transcode(
                &input,
                &mp3_cbr_out,
                BundleFormat::Mp3,
                &BundleBitrate::Kbps(256),
                &tags,
            )
            .expect("transcode mp3 cbr");
            let mp3_cbr_args = read_args();
            for expected in [
                "-c:a",
                "libmp3lame",
                "-b:a",
                "256k",
                "-ar",
                "48000",
                "-ac",
                "2",
            ] {
                assert!(
                    mp3_cbr_args.iter().any(|a| a == expected),
                    "missing '{expected}' in {mp3_cbr_args:?}"
                );
            }
        });

        let fail_script = "#!/usr/bin/env bash\necho \"encoder boom\" >&2\nexit 12\n";
        with_fake_ffmpeg(fail_script, || {
            let err = tc
                .transcode(
                    &input,
                    &dir.join("fail.m4a"),
                    BundleFormat::M4a,
                    &BundleBitrate::Kbps(192),
                    &tags,
                )
                .expect_err("expected transcode failure");
            assert!(err.contains("encoder boom"), "got: {err}");
        });

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn with_fake_ffmpeg_does_not_leak_override_to_concurrent_threads() {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let script = "#!/usr/bin/env bash\necho \"thread-a-fake-leak\" >&2\nexit 77\n";

        let handle = std::thread::spawn(move || {
            with_fake_ffmpeg(script, || {
                ready_tx.send(()).expect("signal ready");
                done_rx.recv().expect("wait done");
            });
        });

        ready_rx.recv().expect("wait thread a inside guard");
        let mut stream = FfmpegPcmStream::open_spec(&AudioDecodeSpec::new("nonexistent-input.mp3"))
            .expect("spawn ffmpeg on thread b");
        let mut out = vec![0.0f32; 8];
        let err = stream
            .read_frames(&mut out)
            .expect_err("expected ffmpeg error on nonexistent input");
        done_tx.send(()).expect("release thread a");
        handle.join().expect("join thread a");

        assert!(
            !err.contains("thread-a-fake-leak"),
            "concurrent thread saw another thread's fake ffmpeg: {err}"
        );
    }
}
