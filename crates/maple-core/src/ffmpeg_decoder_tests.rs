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
    let source = flacenc::source::MemSource::from_samples(&samples, 2, 16, SAMPLE_RATE as usize);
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
