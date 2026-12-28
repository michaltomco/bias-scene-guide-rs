//! Platform adapter implementing `LickAudioDecoder`.
//!
//! Uses pure-Rust `claxon::FlacReader` for 48 kHz mono/stereo `.flac` and a pure-Rust
//! RIFF PCM (`16/24/32-bit`) / IEEE `f32` reader for 48 kHz mono/stereo `.wav`.
//! Falls back to `ffmpeg` / `ffprobe` (with `PR_SET_PDEATHSIG(SIGTERM)`) for other
//! formats, sample rates, or compressed WAV files.

use crate::audio_io::{CHUNK_FRAMES, SAMPLE_RATE};
use crate::lick_library::{LickAudioDecoder, PcmChunkReader};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

const STEREO_CHUNK_SAMPLES: usize = CHUNK_FRAMES * 2;

#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultLickAudioDecoder;

impl LickAudioDecoder for DefaultLickAudioDecoder {
    fn probe_duration_s(&self, path: &Path) -> Result<f64, String> {
        let ext = path_ext_lower(path);
        if ext == "flac"
            && let Ok(d) = probe_flac_duration_s(path)
        {
            return Ok(d);
        }
        if ext == "wav"
            && let Ok(d) = probe_wav_duration_s(path)
        {
            return Ok(d);
        }
        probe_ffprobe_duration_s(path)
    }

    fn open_pcm_48k_stereo(&self, path: &Path) -> Result<Box<dyn PcmChunkReader>, String> {
        let ext = path_ext_lower(path);
        if ext == "flac"
            && let Some(reader) = try_open_flac_48k_stereo(path)?
        {
            return Ok(reader);
        }
        if ext == "wav"
            && let Some(reader) = try_open_wav_48k_stereo(path)?
        {
            return Ok(reader);
        }
        open_ffmpeg_48k_stereo(path)
    }
}

fn path_ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

fn probe_flac_duration_s(path: &Path) -> Result<f64, String> {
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

fn try_open_flac_48k_stereo(path: &Path) -> Result<Option<Box<dyn PcmChunkReader>>, String> {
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
    Ok(Some(Box::new(FlacPcmReader {
        reader,
        channels: info.channels as usize,
        scale: 1.0 / (1_u64 << (info.bits_per_sample - 1)) as f32,
        pending: Vec::new(),
        eof: false,
    })))
}

struct FlacPcmReader {
    reader: claxon::FlacReader<File>,
    channels: usize,
    scale: f32,
    pending: Vec<f32>,
    eof: bool,
}

impl PcmChunkReader for FlacPcmReader {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String> {
        while self.pending.len() < STEREO_CHUNK_SAMPLES && !self.eof {
            let mut block_reader = self.reader.blocks();
            match block_reader.read_next_or_eof(Vec::new()) {
                Ok(Some(block)) => {
                    let frames = block.duration() as usize;
                    if self.channels == 1 {
                        for f in 0..frames {
                            let s =
                                (block.sample(0, f as u32) as f32 * self.scale).clamp(-1.0, 1.0);
                            self.pending.push(s);
                            self.pending.push(s);
                        }
                    } else {
                        for f in 0..frames {
                            let l =
                                (block.sample(0, f as u32) as f32 * self.scale).clamp(-1.0, 1.0);
                            let r =
                                (block.sample(1, f as u32) as f32 * self.scale).clamp(-1.0, 1.0);
                            self.pending.push(l);
                            self.pending.push(r);
                        }
                    }
                }
                Ok(None) => {
                    self.eof = true;
                }
                Err(e) => return Err(format!("FLAC decode error: {e}")),
            }
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        let take = self.pending.len().min(STEREO_CHUNK_SAMPLES);
        let chunk: Vec<f32> = self.pending.drain(..take).collect();
        Ok(Some(chunk))
    }
}

#[derive(Clone, Copy, Debug)]
struct WavFormat {
    audio_format: u16, // 1 = PCM, 3 = IEEE float
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
    data_offset: u64,
    data_len: u64,
}

fn parse_wav_header(file: &mut File) -> Result<WavFormat, String> {
    let mut riff = [0u8; 12];
    file.read_exact(&mut riff)
        .map_err(|e| format!("WAV header read failed: {e}"))?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err("Not a RIFF/WAVE file".to_string());
    }

    let mut fmt_info: Option<(u16, u16, u32, u16)> = None;
    let mut data_info: Option<(u64, u64)> = None;
    let mut hdr = [0u8; 8];
    while file.read_exact(&mut hdr).is_ok() {
        let id = &hdr[0..4];
        let size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
        let chunk_start = file.stream_position().unwrap_or(0);
        if id == b"fmt " && size >= 16 {
            let mut fmt = [0u8; 16];
            file.read_exact(&mut fmt)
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
        file.seek(SeekFrom::Start(next))
            .map_err(|e| format!("WAV seek failed: {e}"))?;
        if fmt_info.is_some() && data_info.is_some() {
            break;
        }
    }

    let (audio_format, channels, sample_rate, bits_per_sample) =
        fmt_info.ok_or_else(|| "WAV missing fmt chunk".to_string())?;
    let (data_offset, data_len) = data_info.ok_or_else(|| "WAV missing data chunk".to_string())?;
    Ok(WavFormat {
        audio_format,
        channels,
        sample_rate,
        bits_per_sample,
        data_offset,
        data_len,
    })
}

fn probe_wav_duration_s(path: &Path) -> Result<f64, String> {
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

fn try_open_wav_48k_stereo(path: &Path) -> Result<Option<Box<dyn PcmChunkReader>>, String> {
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
    Ok(Some(Box::new(WavPcmReader {
        reader: BufReader::new(file),
        fmt,
        remaining_bytes: fmt.data_len,
    })))
}

struct WavPcmReader {
    reader: BufReader<File>,
    fmt: WavFormat,
    remaining_bytes: u64,
}

impl WavPcmReader {
    fn decode_sample(&self, bytes: &[u8]) -> f32 {
        match (self.fmt.audio_format, self.fmt.bits_per_sample) {
            (1, 16) => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32768.0,
            (1, 24) => {
                let raw =
                    ((bytes[2] as i8 as i32) << 16) | ((bytes[1] as i32) << 8) | (bytes[0] as i32);
                raw as f32 / 8_388_608.0
            }
            (1, 32) => {
                i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32
                    / 2_147_483_648.0
            }
            (3, 32) => {
                f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).clamp(-1.0, 1.0)
            }
            _ => 0.0,
        }
    }
}

impl PcmChunkReader for WavPcmReader {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String> {
        let bps = (self.fmt.bits_per_sample / 8) as usize;
        let ch = self.fmt.channels as usize;
        let frame_bytes = bps * ch;
        let max_frames =
            (self.remaining_bytes / frame_bytes as u64).min(CHUNK_FRAMES as u64) as usize;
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
            let l = self.decode_sample(&raw[base..base + bps]);
            let r = if ch == 1 {
                l
            } else {
                self.decode_sample(&raw[base + bps..base + 2 * bps])
            };
            out.push(l);
            out.push(r);
        }
        Ok(Some(out))
    }
}

fn probe_ffprobe_duration_s(path: &Path) -> Result<f64, String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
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

fn open_ffmpeg_48k_stereo(path: &Path) -> Result<Box<dyn PcmChunkReader>, String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "f32le", "-ac", "2", "-ar", "48000", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Ensure child dies with parent process.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("ffmpeg failed to launch: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ffmpeg stdout pipe missing".to_string())?;
    Ok(Box::new(FfmpegPcmReader { child, stdout }))
}

struct FfmpegPcmReader {
    child: Child,
    stdout: ChildStdout,
}

impl PcmChunkReader for FfmpegPcmReader {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String> {
        let byte_cap = STEREO_CHUNK_SAMPLES * 4;
        let mut buf = vec![0u8; byte_cap];
        let mut read_total = 0;
        while read_total < buf.len() {
            match self.stdout.read(&mut buf[read_total..]) {
                Ok(0) => break,
                Ok(n) => read_total += n,
                Err(e) => return Err(format!("ffmpeg read error: {e}")),
            }
        }
        let samples = read_total / 4;
        if samples == 0 {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(samples);
        for chunk in buf[..samples * 4].as_chunks::<4>().0 {
            out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(Some(out))
    }
}

impl Drop for FfmpegPcmReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            "fretline-lick-audio-{}-{nanos}-{name}",
            std::process::id()
        ))
    }

    fn write_wav(
        path: &Path,
        audio_format: u16,
        channels: u16,
        sample_rate: u32,
        bits_per_sample: u16,
        pcm_data: &[u8],
    ) {
        let mut f = File::create(path).unwrap();
        let byte_rate = sample_rate * channels as u32 * (bits_per_sample / 8) as u32;
        let block_align = channels * (bits_per_sample / 8);
        let riff_size = 36u32 + pcm_data.len() as u32;
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&audio_format.to_le_bytes()).unwrap();
        f.write_all(&channels.to_le_bytes()).unwrap();
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&byte_rate.to_le_bytes()).unwrap();
        f.write_all(&block_align.to_le_bytes()).unwrap();
        f.write_all(&bits_per_sample.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&(pcm_data.len() as u32).to_le_bytes()).unwrap();
        f.write_all(pcm_data).unwrap();
    }

    #[test]
    fn wav_16bit_mono_probe_and_decode_upmixes_to_stereo() {
        let p = tmp_path("mono16.wav");
        let frames = 4800usize; // 0.1s at 48 kHz
        let mut data = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            data.extend_from_slice(&16384_i16.to_le_bytes()); // +0.5
        }
        write_wav(&p, 1, 1, 48_000, 16, &data);

        let dec = DefaultLickAudioDecoder;
        let dur = dec.probe_duration_s(&p).unwrap();
        assert!((dur - 0.1).abs() < 1e-6);

        let mut reader = dec.open_pcm_48k_stereo(&p).unwrap();
        let mut samples = Vec::new();
        while let Some(chunk) = reader.next_chunk().unwrap() {
            samples.extend(chunk);
        }
        assert_eq!(samples.len(), frames * 2);
        assert!((samples[0] - 0.5).abs() < 1e-4);
        assert!((samples[1] - 0.5).abs() < 1e-4);
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn wav_f32_stereo_and_24bit_pcm_decode() {
        let p_f32 = tmp_path("stereo_f32.wav");
        let mut data = Vec::new();
        for _ in 0..100 {
            data.extend_from_slice(&0.25_f32.to_le_bytes());
            data.extend_from_slice(&(-0.75_f32).to_le_bytes());
        }
        write_wav(&p_f32, 3, 2, 48_000, 32, &data);

        let dec = DefaultLickAudioDecoder;
        let mut r = dec.open_pcm_48k_stereo(&p_f32).unwrap();
        let c = r.next_chunk().unwrap().unwrap();
        assert_eq!(c.len(), 200);
        assert!((c[0] - 0.25).abs() < 1e-6);
        assert!((c[1] + 0.75).abs() < 1e-6);
        let _ = fs::remove_file(&p_f32);

        let p_24 = tmp_path("stereo_24.wav");
        let mut d24 = Vec::new();
        // +0x400000 = +0.5, -0x400000 = -0.5
        for _ in 0..10 {
            d24.extend_from_slice(&[0x00, 0x00, 0x40]);
            d24.extend_from_slice(&[0x00, 0x00, 0xC0]);
        }
        write_wav(&p_24, 1, 2, 48_000, 24, &d24);
        let mut r24 = dec.open_pcm_48k_stereo(&p_24).unwrap();
        let c24 = r24.next_chunk().unwrap().unwrap();
        assert_eq!(c24.len(), 20);
        assert!((c24[0] - 0.5).abs() < 1e-5);
        assert!((c24[1] + 0.5).abs() < 1e-5);
        let _ = fs::remove_file(&p_24);
    }

    #[test]
    fn flac_48k_mono_probe_and_decode_via_claxon_if_ffmpeg_present() {
        let wav_p = tmp_path("src_for_flac.wav");
        let flac_p = tmp_path("test_mono48.flac");
        let frames = 4800usize;
        let mut data = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            data.extend_from_slice(&16384_i16.to_le_bytes());
        }
        write_wav(&wav_p, 1, 1, 48_000, 16, &data);

        let encoded = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&wav_p)
            .arg(&flac_p)
            .status();
        let _ = fs::remove_file(&wav_p);
        if encoded.is_ok_and(|s| s.success()) {
            let dec = DefaultLickAudioDecoder;
            let dur = dec.probe_duration_s(&flac_p).unwrap();
            assert!((dur - 0.1).abs() < 1e-3);
            let mut r = dec.open_pcm_48k_stereo(&flac_p).unwrap();
            let mut all = Vec::new();
            while let Some(ch) = r.next_chunk().unwrap() {
                all.extend(ch);
            }
            assert_eq!(all.len(), frames * 2);
            assert!((all[0] - 0.5).abs() < 1e-3);
            assert!((all[1] - 0.5).abs() < 1e-3);
        }
        let _ = fs::remove_file(&flac_p);
    }
}
