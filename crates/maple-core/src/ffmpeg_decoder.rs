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
#[path = "ffmpeg_decoder_tests.rs"]
mod tests;
