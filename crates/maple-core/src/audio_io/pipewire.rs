#[cfg(unix)]
use std::collections::HashSet;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use super::{
    AudioCapture, AudioPlayback, AudioSinkControl, AudioSinkInfo, BIAS_STREAM_NAME, BiasPortStatus,
    CaptureEvent, CaptureSource, CaptureStream, InstrumentAudio, InstrumentAudioState,
    PipeWireGraph, PlaybackProfile, PlaybackStream, SAMPLE_RATE, find_stream_id,
    format_wpctl_volume, parse_instrument_state, parse_pactl_sinks_json, parse_pw_links,
};

// ---------------------------------------------------------------------------
// PipeWireAudioIo: Linux adapter using pw-cat + pw-link
// ---------------------------------------------------------------------------

#[cfg(unix)]
static PW_NODE_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(unix)]
fn pw_link_stdout(arg: &str) -> Result<String, String> {
    let out = Command::new("pw-link")
        .arg(arg)
        .output()
        .map_err(|e| format!("failed to run pw-link: {}", e))?;
    if !out.status.success() {
        return Err(format!("pw-link {} failed; is PipeWire running?", arg));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(unix)]
fn run_pw_link_out(arg: &str) -> Option<String> {
    pw_link_stdout(arg).ok()
}

#[cfg(unix)]
fn find_node_input_ports(node_name: &str, expected: usize) -> Option<Vec<String>> {
    let prefix = format!("{}:", node_name);
    for _ in 0..60 {
        if let Some(text) = run_pw_link_out("-i") {
            let mut ports: Vec<String> = text
                .lines()
                .map(str::trim)
                .filter(|p| p.starts_with(&prefix))
                .map(|p| p.to_string())
                .collect();
            if ports.len() >= expected {
                ports.sort();
                return Some(ports);
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
}

#[cfg(unix)]
fn pick_stereo_capture_ports(ports: &[String]) -> Option<(String, String)> {
    let fl = ports
        .iter()
        .find(|p| p.ends_with(":input_FL") || p.ends_with(":capture_FL") || p.ends_with(":in_1"));
    let fr = ports
        .iter()
        .find(|p| p.ends_with(":input_FR") || p.ends_with(":capture_FR") || p.ends_with(":in_2"));
    match (fl, fr) {
        (Some(l), Some(r)) => Some((l.clone(), r.clone())),
        _ if ports.len() >= 2 => Some((ports[0].clone(), ports[1].clone())),
        _ => None,
    }
}

#[derive(Clone, Default)]
pub struct PipeWireAudioIo;

impl PipeWireAudioIo {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(unix)]
struct PipeWireCaptureStream {
    source: CaptureSource,
    stdout: Option<ChildStdout>,
    child: Option<Child>,
    child_pid: Arc<Mutex<Option<u32>>>,
    stopped: Arc<AtomicBool>,
    linked: Vec<(String, String)>,
    raw_buf: Vec<u8>,
    channels: usize,
    chunk_frames: usize,
}

#[cfg(unix)]
impl CaptureStream for PipeWireCaptureStream {
    fn next_event(&mut self) -> CaptureEvent {
        if self.stopped.load(Ordering::Acquire) {
            return CaptureEvent::Eof;
        }
        let Some(ref mut stdout) = self.stdout else {
            return CaptureEvent::Eof;
        };
        if stdout.read_exact(&mut self.raw_buf).is_err() {
            if self.stopped.load(Ordering::Acquire) {
                return CaptureEvent::Eof;
            }
            if matches!(self.source, CaptureSource::WetBiasStereo) {
                match PipeWireAudioIo.probe_bias_ports() {
                    BiasPortStatus::SuppressedReamp => return CaptureEvent::Eof,
                    BiasPortStatus::Unavailable => {
                        return CaptureEvent::PortLost(
                            "BIAS FX 2 output ports (out_1/out_2) disconnected".to_string(),
                        );
                    }
                    BiasPortStatus::Ready { .. } => {}
                }
            }
            return CaptureEvent::Eof;
        }
        if self.stopped.load(Ordering::Acquire) {
            return CaptureEvent::Eof;
        }
        let n_samples = self.chunk_frames * self.channels;
        let mut samples = Vec::with_capacity(n_samples);
        for i in 0..n_samples {
            let b = i * 4;
            samples.push(f32::from_le_bytes([
                self.raw_buf[b],
                self.raw_buf[b + 1],
                self.raw_buf[b + 2],
                self.raw_buf[b + 3],
            ]));
        }
        CaptureEvent::Frames(Arc::from(samples))
    }

    fn stop_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        let stopped = self.stopped.clone();
        let child_pid = self.child_pid.clone();
        Arc::new(move || {
            stopped.store(true, Ordering::Release);
            if let Some(pid) = *child_pid.lock().unwrap() {
                unsafe {
                    libc::kill(pid as i32, libc::SIGTERM);
                }
            }
        })
    }

    fn stop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        *self.child_pid.lock().unwrap() = None;
        self.stdout = None;
        for (src, dst) in self.linked.drain(..) {
            let _ = Command::new("pw-link").args(["-d", &src, &dst]).status();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(unix)]
impl Drop for PipeWireCaptureStream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(unix)]
impl AudioCapture for PipeWireAudioIo {
    fn open_capture(
        &self,
        source: CaptureSource,
        chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String> {
        let chunk_frames = chunk_frames.max(1);
        let channels = source.channels() as usize;
        let link_targets: Vec<String> = match &source {
            CaptureSource::DryDiMono { override_port } => {
                vec![self.find_di_input_port(override_port)?]
            }
            CaptureSource::WetBiasStereo => match self.probe_bias_ports() {
                BiasPortStatus::Ready { out_1, out_2 } => vec![out_1, out_2],
                status => return Err(status.unavailable_reason().to_string()),
            },
        };

        let seq = PW_NODE_SEQ.fetch_add(1, Ordering::Relaxed);
        let node_name = format!("maple_cap_{}_{}", std::process::id(), seq);

        let mut cmd = Command::new("pw-cat");
        cmd.args([
            "--record",
            "--raw",
            "--format=f32",
            &format!("--rate={}", SAMPLE_RATE),
            &format!("--channels={}", channels),
            "--latency=16ms",
            "-P",
            &format!(
                "node.name={} stream.capture.sink=false node.autoconnect=false",
                node_name
            ),
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn pw-cat: {}", e))?;
        let pid = child.id();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "pw-cat stdout unavailable".to_string())?;

        let cleanup_child = |mut c: Child| {
            let _ = c.kill();
            let _ = c.wait();
        };

        let Some(ports) = find_node_input_ports(&node_name, channels) else {
            cleanup_child(child);
            return Err("Timed out waiting for PipeWire capture port.".to_string());
        };

        let mut linked: Vec<(String, String)> = Vec::new();
        let unlink_all = |links: Vec<(String, String)>| {
            for (src, dst) in links {
                let _ = Command::new("pw-link").args(["-d", &src, &dst]).status();
            }
        };

        let pairs: Vec<(String, String)> = if channels == 1 {
            vec![(link_targets[0].clone(), ports[0].clone())]
        } else {
            let Some((in_fl, in_fr)) = pick_stereo_capture_ports(&ports) else {
                cleanup_child(child);
                return Err("Timed out waiting for PipeWire stereo capture ports.".to_string());
            };
            vec![
                (link_targets[0].clone(), in_fl),
                (link_targets[1].clone(), in_fr),
            ]
        };

        for (src, dst) in pairs {
            let status = Command::new("pw-link")
                .args([&src, &dst])
                .status()
                .map_err(|e| format!("failed to run pw-link: {}", e));
            match status {
                Ok(st) if st.success() => {
                    linked.push((src, dst));
                }
                Ok(_) => {
                    unlink_all(linked);
                    cleanup_child(child);
                    return Err(format!("pw-link {} {} failed", src, dst));
                }
                Err(e) => {
                    unlink_all(linked);
                    cleanup_child(child);
                    return Err(e);
                }
            }
        }

        Ok(Box::new(PipeWireCaptureStream {
            source,
            stdout: Some(stdout),
            child: Some(child),
            child_pid: Arc::new(Mutex::new(Some(pid))),
            stopped: Arc::new(AtomicBool::new(false)),
            linked,
            raw_buf: vec![0u8; chunk_frames * channels * 4],
            channels,
            chunk_frames,
        }))
    }

    fn probe_bias_ports(&self) -> BiasPortStatus {
        self.detect_bias_wet_ports()
    }
}

#[cfg(unix)]
impl PipeWireGraph for PipeWireAudioIo {
    fn list_output_ports(&self) -> Result<Vec<String>, String> {
        Ok(pw_link_stdout("-o")?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect())
    }

    fn list_input_ports(&self) -> Result<Vec<String>, String> {
        Ok(pw_link_stdout("-i")?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect())
    }

    fn list_links(&self) -> Result<HashSet<(String, String)>, String> {
        Ok(parse_pw_links(&pw_link_stdout("-l")?))
    }

    fn connect_link(&self, src: &str, dst: &str) -> Result<(), String> {
        let status = Command::new("pw-link")
            .args([src, dst])
            .status()
            .map_err(|e| format!("failed to run pw-link: {}", e))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("pw-link {} {} failed", src, dst))
        }
    }

    fn disconnect_link(&self, src: &str, dst: &str) -> Result<(), String> {
        let status = Command::new("pw-link")
            .args(["-d", src, dst])
            .status()
            .map_err(|e| format!("failed to run pw-link: {}", e))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("pw-link -d {} {} failed", src, dst))
        }
    }
}

#[cfg(unix)]
impl AudioSinkControl for PipeWireAudioIo {
    fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String> {
        let out = Command::new("pactl")
            .env("LC_ALL", "C")
            .args(["-f", "json", "list", "sinks"])
            .output()
            .map_err(|e| format!("failed to run pactl: {e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!("pactl list sinks failed: {}", stderr.trim()));
        }
        let json_str = String::from_utf8_lossy(&out.stdout);
        let default_sink = self.query_default_sink().unwrap_or_default();
        Ok(parse_pactl_sinks_json(&json_str, &default_sink))
    }

    fn query_default_sink(&self) -> Option<String> {
        let out = Command::new("pactl")
            .arg("get-default-sink")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if name.is_empty() { None } else { Some(name) }
    }

    fn set_default_sink(&self, sink_name: &str) -> Result<(), String> {
        let target = sink_name.trim();
        if target.is_empty() {
            return Err("empty sink name".to_string());
        }
        let out = Command::new("pactl")
            .args(["set-default-sink", target])
            .output()
            .map_err(|e| format!("failed to run pactl: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "pactl set-default-sink {} failed: {}",
                target,
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

#[cfg(unix)]
impl InstrumentAudio for PipeWireAudioIo {
    fn query_bias_audio(&self) -> InstrumentAudioState {
        let Ok(status_out) = Command::new("wpctl").arg("status").output() else {
            return InstrumentAudioState::Unavailable;
        };
        if !status_out.status.success() {
            return InstrumentAudioState::Unavailable;
        }
        let status_txt = String::from_utf8_lossy(&status_out.stdout);
        let Some(id) = find_stream_id(&status_txt, BIAS_STREAM_NAME) else {
            return InstrumentAudioState::Unavailable;
        };
        let Ok(vol_out) = Command::new("wpctl")
            .args(["get-volume", &id.to_string()])
            .output()
        else {
            return InstrumentAudioState::Unavailable;
        };
        if !vol_out.status.success() {
            return InstrumentAudioState::Unavailable;
        }
        let vol_txt = String::from_utf8_lossy(&vol_out.stdout);
        parse_instrument_state(&status_txt, Some(&vol_txt))
    }

    fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String> {
        let out = Command::new("wpctl")
            .args(["set-volume", &id.to_string(), &format_wpctl_volume(pct)])
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }

    fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String> {
        let flag = if muted { "1" } else { "0" };
        let out = Command::new("wpctl")
            .args(["set-mute", &id.to_string(), flag])
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
}

#[cfg(unix)]
struct PipeWirePlaybackStream {
    stdin: Option<ChildStdin>,
    child: Option<Child>,
    byte_buf: Vec<u8>,
    stopped: bool,
}

#[cfg(unix)]
impl PlaybackStream for PipeWirePlaybackStream {
    fn write_frames(&mut self, interleaved_stereo: &[f32]) -> Result<(), String> {
        if self.stopped {
            return Err("playback stream stopped".to_string());
        }
        let Some(ref mut stdin) = self.stdin else {
            return Err("playback stdin unavailable".to_string());
        };
        self.byte_buf.clear();
        self.byte_buf.reserve(interleaved_stereo.len() * 4);
        for &s in interleaved_stereo {
            self.byte_buf.extend_from_slice(&s.to_le_bytes());
        }
        stdin
            .write_all(&self.byte_buf)
            .map_err(|e| format!("pw-cat playback write failed: {}", e))
    }

    fn finish(&mut self) {
        self.stopped = true;
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
        }
    }

    fn stop(&mut self) {
        self.stopped = true;
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(unix)]
impl Drop for PipeWirePlaybackStream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(unix)]
impl AudioPlayback for PipeWireAudioIo {
    fn open_playback(
        &self,
        chunk_frames: usize,
        profile: PlaybackProfile,
    ) -> Result<Box<dyn PlaybackStream>, String> {
        let seq = PW_NODE_SEQ.fetch_add(1, Ordering::Relaxed);
        let node_name = format!("maple_play_{}_{}", std::process::id(), seq);

        let mut cmd = Command::new("pw-cat");
        cmd.args([
            "--playback",
            "--raw",
            "--format=f32",
            &format!("--rate={}", SAMPLE_RATE),
            "--channels=2",
            profile.latency_arg(),
            "-P",
            &format!("node.name={} node.autoconnect=true", node_name),
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn pw-cat playback: {}", e))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "pw-cat stdin unavailable".to_string())?;
        if let Some(pipe_sz) = profile.pipe_size_bytes() {
            unsafe {
                libc::fcntl(stdin.as_raw_fd(), libc::F_SETPIPE_SZ, pipe_sz);
            }
        }

        Ok(Box::new(PipeWirePlaybackStream {
            stdin: Some(stdin),
            child: Some(child),
            byte_buf: Vec::with_capacity(chunk_frames.max(1) * 2 * 4),
            stopped: false,
        }))
    }
}
