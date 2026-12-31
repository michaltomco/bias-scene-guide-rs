// Shared audio I/O seam consumed by TunerEngine now and by Practice Recording / Recall Buffer next.
#![allow(dead_code)]

use std::collections::HashSet;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHUNK_FRAMES: usize = 768; // 16 ms at 48 kHz
pub const LOW_LATENCY_PIPE_SZ_BYTES: i32 = 4096; // 10.67 ms max stereo f32 pipe buffer
pub const BIAS_STREAM_NAME: &str = "BIAS FX 2_x64";
pub const MAX_INSTRUMENT_PCT: f64 = 150.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSinkInfo {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub is_focusrite: bool,
    pub is_default: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InstrumentVolume {
    pub percent: f64,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InstrumentAudioState {
    Unavailable,
    Available { id: u32, volume: InstrumentVolume },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PlaybackProfile {
    #[default]
    Standard,
    LowLatency,
}

impl PlaybackProfile {
    pub fn latency_arg(self) -> &'static str {
        match self {
            PlaybackProfile::Standard => "--latency=16ms",
            PlaybackProfile::LowLatency => "--latency=10ms",
        }
    }

    pub fn pipe_size_bytes(self) -> Option<i32> {
        match self {
            PlaybackProfile::Standard => None,
            PlaybackProfile::LowLatency => Some(LOW_LATENCY_PIPE_SZ_BYTES),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureSource {
    DryDiMono { override_port: String },
    WetBiasStereo,
}

impl CaptureSource {
    pub fn channels(&self) -> u8 {
        match self {
            CaptureSource::DryDiMono { .. } => 1,
            CaptureSource::WetBiasStereo => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BiasPortStatus {
    Ready { out_1: String, out_2: String },
    SuppressedReamp,
    Unavailable,
}

impl BiasPortStatus {
    fn unavailable_reason(&self) -> &'static str {
        match self {
            BiasPortStatus::SuppressedReamp => "BIAS FX 2 paused during offline re-amp",
            BiasPortStatus::Unavailable => "BIAS FX 2 output ports (out_1/out_2) unavailable",
            BiasPortStatus::Ready { .. } => "BIAS FX 2 output ports ready",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CaptureEvent {
    Frames(Arc<[f32]>),
    PortLost(String),
    Eof,
}

pub trait CaptureStream: Send {
    fn next_event(&mut self) -> CaptureEvent;
    fn stop_handle(&self) -> Arc<dyn Fn() + Send + Sync>;
    fn stop(&mut self);
}

pub trait AudioCapture: Send + Sync {
    fn open_capture(
        &self,
        source: CaptureSource,
        chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String>;

    fn probe_bias_ports(&self) -> BiasPortStatus;
}

pub trait PlaybackStream: Send {
    fn write_frames(&mut self, interleaved_stereo: &[f32]) -> Result<(), String>;
    fn finish(&mut self);
    fn stop(&mut self);
}

pub trait AudioPlayback: Send + Sync {
    fn open_playback(
        &self,
        chunk_frames: usize,
        profile: PlaybackProfile,
    ) -> Result<Box<dyn PlaybackStream>, String>;
}

pub fn is_reamp_port(port: &str) -> bool {
    port.starts_with("reamp_play_") || port.starts_with("reamp_rec_")
}

pub fn is_bias_in(port: &str) -> bool {
    port.contains("BIAS FX 2") && port.ends_with(":in_1")
}

pub fn is_bias_out1(port: &str) -> bool {
    port.contains("BIAS FX 2") && port.ends_with(":out_1")
}

pub fn is_bias_out2(port: &str) -> bool {
    port.contains("BIAS FX 2") && port.ends_with(":out_2")
}

pub fn resolve_di_input_port(out_ports: &[&str], override_port: &str) -> Result<String, String> {
    let ov = override_port.trim();
    if !ov.is_empty()
        && let Some(&p) = out_ports.iter().find(|&&p| p == ov)
    {
        return Ok(p.to_string());
    }
    if let Some(&p) = out_ports
        .iter()
        .find(|&&p| p.contains("Scarlett") && p.contains("Mic1__source:capture_MONO"))
    {
        return Ok(p.to_string());
    }
    if let Some(&p) = out_ports
        .iter()
        .find(|&&p| p.contains("Scarlett") && p.contains("capture_MONO"))
    {
        return Ok(p.to_string());
    }
    Err(
        "Focusrite Scarlett Mic1 capture_MONO port not found.\nCheck that your Focusrite interface is plugged in (or set a custom DI Input Port in Settings)."
            .to_string(),
    )
}

pub fn parse_pw_links(stdout: &str) -> HashSet<(String, String)> {
    let mut links = HashSet::new();
    let mut cur: Option<&str> = None;

    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }
        if !line.starts_with(char::is_whitespace) {
            cur = Some(line.trim());
        } else if let Some(port) = cur {
            let trimmed = line.trim();
            if let Some(dst) = trimmed.strip_prefix("|->") {
                let dst = dst.trim();
                if !dst.is_empty() {
                    links.insert((port.to_string(), dst.to_string()));
                }
            } else if let Some(src) = trimmed.strip_prefix("|<-") {
                let src = src.trim();
                if !src.is_empty() {
                    links.insert((src.to_string(), port.to_string()));
                }
            }
        }
    }

    links
}

pub trait PipeWireGraph: Send + Sync {
    fn list_output_ports(&self) -> Result<Vec<String>, String>;
    fn list_input_ports(&self) -> Result<Vec<String>, String>;
    fn list_links(&self) -> Result<HashSet<(String, String)>, String>;
    fn connect_link(&self, src: &str, dst: &str) -> Result<(), String>;
    fn disconnect_link(&self, src: &str, dst: &str) -> Result<(), String>;

    fn supports_link_routing(&self) -> bool {
        true
    }

    fn find_di_input_port(&self, override_port: &str) -> Result<String, String> {
        let out_ports = self.list_output_ports()?;
        let refs: Vec<&str> = out_ports.iter().map(String::as_str).collect();
        resolve_di_input_port(&refs, override_port)
    }

    fn detect_bias_wet_ports(&self) -> BiasPortStatus {
        let Ok(out_ports) = self.list_output_ports() else {
            return BiasPortStatus::Unavailable;
        };
        if let Ok(in_ports) = self.list_input_ports()
            && in_ports.iter().any(|p| is_reamp_port(p))
        {
            return BiasPortStatus::SuppressedReamp;
        }
        let refs: Vec<&str> = out_ports.iter().map(String::as_str).collect();
        discover_bias_ports(&refs)
    }

    fn has_reamp_ports(&self) -> bool {
        let outs = self.list_output_ports().unwrap_or_default();
        let ins = self.list_input_ports().unwrap_or_default();
        outs.iter().chain(ins.iter()).any(|p| is_reamp_port(p))
    }
}

pub trait AudioSinkControl: Send + Sync {
    fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String>;
    fn query_default_sink(&self) -> Option<String>;
    fn set_default_sink(&self, sink_name: &str) -> Result<(), String>;
}

pub trait InstrumentAudio: Send + Sync {
    fn query_bias_audio(&self) -> InstrumentAudioState;
    fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String>;
    fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String>;

    fn is_bias_process_running(&self) -> bool {
        matches!(
            self.query_bias_audio(),
            InstrumentAudioState::Available { .. }
        )
    }
}

pub fn is_focusrite_name(name_or_desc: &str) -> bool {
    let lower = name_or_desc.to_ascii_lowercase();
    lower.contains("scarlett") || lower.contains("focusrite")
}

pub fn short_sink_label(sink: &AudioSinkInfo) -> String {
    if sink.is_focusrite || is_focusrite_name(&sink.name) || is_focusrite_name(&sink.description) {
        if sink.description.contains("2i2") || sink.name.contains("2i2") {
            return "Focusrite Scarlett".to_string();
        }
        return "Focusrite".to_string();
    }

    let desc = sink.description.trim();
    if let (Some(open), Some(close)) = (desc.rfind('['), desc.rfind(']'))
        && close > open + 1
    {
        let bracketed = desc[open + 1..close].trim();
        if !bracketed.is_empty() {
            if desc.to_ascii_lowercase().contains("hdmi")
                || sink.name.to_ascii_lowercase().contains("hdmi")
            {
                return format!("HDMI ({bracketed})");
            }
            return bracketed.to_string();
        }
    }

    let lower_name = sink.name.to_ascii_lowercase();
    let lower_desc = desc.to_ascii_lowercase();
    if lower_desc.contains("kef") || lower_name.contains("kef") {
        let cleaned = desc
            .replace("Analog Stereo", "")
            .replace("Digital Stereo", "")
            .trim()
            .to_string();
        if !cleaned.is_empty() {
            return cleaned;
        }
        return "KEF LSX II LT".to_string();
    }

    if lower_name.contains("iec958")
        || lower_desc.contains("iec958")
        || lower_desc.contains("s/pdif")
    {
        return "Digital (IEC958)".to_string();
    }

    let mut label = if desc.is_empty() {
        sink.name.clone()
    } else {
        desc.to_string()
    };
    for noise in [
        "High Definition Audio Controller",
        "Digital Stereo (HDMI)",
        "Digital Stereo (IEC958)",
        "Digital Stereo",
        "Analog Stereo",
        "Headphones / Line 1-2",
    ] {
        label = label.replace(noise, "");
    }
    let collapsed = label.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        sink.name.clone()
    } else {
        collapsed
    }
}

pub fn parse_pactl_sinks_json(json_str: &str, default_sink: &str) -> Vec<AudioSinkInfo> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json_str) else {
        return Vec::new();
    };
    let default_trimmed = default_sink.trim();
    let mut sinks = Vec::new();

    for item in items {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let ports = item
            .get("ports")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if !ports.is_empty()
            && ports
                .iter()
                .all(|p| p.get("availability").and_then(Value::as_str) == Some("not available"))
        {
            continue;
        }

        let index = item.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("properties")
                    .and_then(|props| props.get("device.description"))
                    .and_then(Value::as_str)
            })
            .unwrap_or(name)
            .to_string();
        let is_focusrite = is_focusrite_name(name) || is_focusrite_name(&description);
        let is_default = !default_trimmed.is_empty() && name == default_trimmed;

        sinks.push(AudioSinkInfo {
            index,
            name: name.to_string(),
            description,
            is_focusrite,
            is_default,
        });
    }

    sinks.sort_by(|a, b| {
        b.is_focusrite
            .cmp(&a.is_focusrite)
            .then_with(|| b.is_default.cmp(&a.is_default))
            .then_with(|| {
                short_sink_label(a)
                    .to_ascii_lowercase()
                    .cmp(&short_sink_label(b).to_ascii_lowercase())
            })
    });
    sinks
}

fn strip_tree_prefix(line: &str) -> &str {
    line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '├' | '└' | '─'))
}

pub fn find_stream_id(wpctl_status: &str, stream_name: &str) -> Option<u32> {
    let mut in_audio = false;
    let mut in_streams = false;
    for raw_line in wpctl_status.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !raw_line.starts_with(char::is_whitespace)
            && !matches!(trimmed.chars().next(), Some('│' | '├' | '└'))
        {
            in_audio = trimmed == "Audio";
            in_streams = false;
            continue;
        }
        if !in_audio {
            continue;
        }
        let body = strip_tree_prefix(raw_line).trim();
        if body.ends_with(':') {
            in_streams = body == "Streams:";
            continue;
        }
        if !in_streams {
            continue;
        }
        let entry = body.strip_prefix('*').map(str::trim_start).unwrap_or(body);
        let Some((id_str, rest)) = entry.split_once('.') else {
            continue;
        };
        let Ok(id) = id_str.trim().parse::<u32>() else {
            continue;
        };
        let name = rest.split(" [").next().unwrap_or(rest).trim();
        if name == stream_name {
            return Some(id);
        }
    }
    None
}

pub fn clamp_instrument_pct(pct: f64) -> f64 {
    if !pct.is_finite() {
        0.0
    } else {
        pct.clamp(0.0, MAX_INSTRUMENT_PCT)
    }
}

pub fn parse_volume(wpctl_get_volume: &str) -> Option<InstrumentVolume> {
    let rest = wpctl_get_volume.trim().strip_prefix("Volume:")?.trim();
    let num_str = rest.split_whitespace().next()?;
    let linear = num_str.parse::<f64>().ok()?;
    if !linear.is_finite() {
        return None;
    }
    let percent = clamp_instrument_pct((linear * 100.0).round());
    let muted = rest.contains("[MUTED]");
    Some(InstrumentVolume { percent, muted })
}

pub fn parse_instrument_state(
    wpctl_status: &str,
    wpctl_get_volume: Option<&str>,
) -> InstrumentAudioState {
    let Some(id) = find_stream_id(wpctl_status, BIAS_STREAM_NAME) else {
        return InstrumentAudioState::Unavailable;
    };
    let Some(vol_out) = wpctl_get_volume else {
        return InstrumentAudioState::Unavailable;
    };
    let Some(volume) = parse_volume(vol_out) else {
        return InstrumentAudioState::Unavailable;
    };
    InstrumentAudioState::Available { id, volume }
}

pub fn format_wpctl_volume(pct: f64) -> String {
    format!("{:.2}", clamp_instrument_pct(pct) / 100.0)
}

pub fn discover_bias_ports(out_ports: &[&str]) -> BiasPortStatus {
    if out_ports.iter().any(|p| is_reamp_port(p)) {
        return BiasPortStatus::SuppressedReamp;
    }
    let out_1 = out_ports.iter().copied().find(|p| is_bias_out1(p));
    let out_2 = out_ports.iter().copied().find(|p| is_bias_out2(p));
    match (out_1, out_2) {
        (Some(o1), Some(o2)) => BiasPortStatus::Ready {
            out_1: o1.to_string(),
            out_2: o2.to_string(),
        },
        _ => BiasPortStatus::Unavailable,
    }
}

// ---------------------------------------------------------------------------
// CaptureHubCore: shared ref-counted lazy stream hub with serialized open
// ---------------------------------------------------------------------------

struct CaptureHubInner<E, S> {
    next_id: u64,
    subscribers: Vec<(u64, mpsc::Sender<E>)>,
    worker_running: bool,
    worker_stop: Option<Arc<AtomicBool>>,
    active_stream_stop: Option<Arc<dyn Fn() + Send + Sync>>,
    extra: S,
}

impl<E: Clone, S> CaptureHubInner<E, S> {
    fn push_subscriber(&mut self, tx: mpsc::Sender<E>) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.subscribers.push((id, tx));
        id
    }

    fn remove_subscriber(&mut self, id: u64) {
        self.subscribers.retain(|(sid, _)| *sid != id);
    }

    fn start_worker(&mut self) -> Arc<AtomicBool> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        self.worker_running = true;
        self.worker_stop = Some(stop_flag.clone());
        stop_flag
    }

    fn broadcast(&mut self, event: E) {
        self.subscribers
            .retain(|(_, tx)| tx.send(event.clone()).is_ok());
    }

    fn install_stream_stop(
        &mut self,
        stop_flag: &Arc<AtomicBool>,
        cancel: Arc<dyn Fn() + Send + Sync>,
    ) -> bool {
        if stop_flag.load(Ordering::Acquire) {
            return false;
        }
        self.active_stream_stop = Some(cancel);
        true
    }

    fn rollback_open(&mut self, id: u64, stop_flag: &Arc<AtomicBool>) {
        self.remove_subscriber(id);
        if self
            .worker_stop
            .as_ref()
            .is_some_and(|f| Arc::ptr_eq(f, stop_flag))
        {
            self.worker_running = false;
            self.worker_stop = None;
            self.active_stream_stop = None;
        }
    }

    fn finish_worker(&mut self, stop_flag: &Arc<AtomicBool>) {
        if self
            .worker_stop
            .as_ref()
            .is_some_and(|f| Arc::ptr_eq(f, stop_flag))
        {
            self.worker_running = false;
            self.worker_stop = None;
            self.active_stream_stop = None;
        }
    }
}

struct CaptureHubCore<E, S> {
    open_lock: Mutex<()>,
    inner: Mutex<CaptureHubInner<E, S>>,
}

impl<E, S> CaptureHubCore<E, S> {
    fn new(extra: S) -> Self {
        Self {
            open_lock: Mutex::new(()),
            inner: Mutex::new(CaptureHubInner {
                next_id: 1,
                subscribers: Vec::new(),
                worker_running: false,
                worker_stop: None,
                active_stream_stop: None,
                extra,
            }),
        }
    }

    fn lock_open(&self) -> std::sync::MutexGuard<'_, ()> {
        self.open_lock.lock().unwrap()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CaptureHubInner<E, S>> {
        self.inner.lock().unwrap()
    }

    fn subscriber_count(&self) -> usize {
        self.lock().subscribers.len()
    }

    fn make_subscription(
        self: &Arc<Self>,
        id: u64,
        rx: mpsc::Receiver<E>,
        on_empty: Option<fn(&mut S)>,
    ) -> HubSubscription<E, S> {
        HubSubscription {
            id,
            rx,
            core: self.clone(),
            on_empty,
        }
    }
}

struct HubSubscription<E, S> {
    id: u64,
    rx: mpsc::Receiver<E>,
    core: Arc<CaptureHubCore<E, S>>,
    on_empty: Option<fn(&mut S)>,
}

impl<E, S> Drop for HubSubscription<E, S> {
    fn drop(&mut self) {
        let stop_to_call = {
            let mut inner = self.core.lock();
            inner.subscribers.retain(|(sid, _)| *sid != self.id);
            if inner.subscribers.is_empty() {
                if let Some(flag) = inner.worker_stop.take() {
                    flag.store(true, Ordering::Release);
                }
                inner.worker_running = false;
                if let Some(on_empty) = self.on_empty {
                    on_empty(&mut inner.extra);
                }
                inner.active_stream_stop.take()
            } else {
                None
            }
        };
        if let Some(cancel) = stop_to_call {
            cancel();
        }
    }
}

// ---------------------------------------------------------------------------
// WetAudioHub: ref-counted lazy single WetBiasStereo stream with fan-out
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum WetEvent {
    Frames(Arc<[f32]>),
    PortLost(String),
    StatusChanged(BiasPortStatus),
}

struct WetHubState {
    status: BiasPortStatus,
    status_epoch: u64,
    probe_in_flight: bool,
    probe_requested_again: bool,
}

#[derive(Clone)]
pub struct WetAudioHub {
    capture: Arc<dyn AudioCapture>,
    chunk_frames: usize,
    poll_interval: Duration,
    frame_seq: Arc<AtomicU64>,
    core: Arc<CaptureHubCore<WetEvent, WetHubState>>,
}

impl WetAudioHub {
    pub fn new(capture: Arc<dyn AudioCapture>, chunk_frames: usize) -> Self {
        Self::with_poll_interval(capture, chunk_frames, Duration::from_millis(250))
    }

    pub fn with_poll_interval(
        capture: Arc<dyn AudioCapture>,
        chunk_frames: usize,
        poll_interval: Duration,
    ) -> Self {
        let hub = Self {
            capture,
            chunk_frames: chunk_frames.max(1),
            poll_interval,
            frame_seq: Arc::new(AtomicU64::new(0)),
            core: Arc::new(CaptureHubCore::new(WetHubState {
                status: BiasPortStatus::Unavailable,
                status_epoch: 0,
                probe_in_flight: false,
                probe_requested_again: false,
            })),
        };
        hub.spawn_probe_async();
        hub
    }

    pub fn frame_seq(&self) -> u64 {
        self.frame_seq.load(Ordering::Acquire)
    }

    fn spawn_probe_async(&self) {
        let start_epoch = {
            let mut inner = self.core.lock();
            if inner.extra.probe_in_flight {
                inner.extra.probe_requested_again = true;
                return;
            }
            inner.extra.probe_in_flight = true;
            inner.extra.probe_requested_again = false;
            inner.extra.status_epoch
        };
        let capture = self.capture.clone();
        let core_ref = self.core.clone();
        thread::spawn(move || {
            let mut epoch = start_epoch;
            loop {
                let latest = capture.probe_bias_ports();
                let (stream_to_stop, reprobe) = {
                    let mut inner = core_ref.lock();
                    let stop = if inner.extra.status_epoch == epoch && inner.extra.status != latest
                    {
                        let became_non_ready = !matches!(latest, BiasPortStatus::Ready { .. });
                        inner.extra.status = latest.clone();
                        inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                        inner.broadcast(WetEvent::StatusChanged(latest));
                        if became_non_ready && inner.worker_running {
                            inner.active_stream_stop.take()
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if inner.extra.probe_requested_again {
                        inner.extra.probe_requested_again = false;
                        epoch = inner.extra.status_epoch;
                        (stop, true)
                    } else {
                        inner.extra.probe_in_flight = false;
                        (stop, false)
                    }
                };
                if let Some(cancel) = stream_to_stop {
                    cancel();
                }
                if !reprobe {
                    break;
                }
            }
        });
    }

    pub fn subscriber_count(&self) -> usize {
        self.core.subscriber_count()
    }

    pub fn bias_port_status(&self) -> BiasPortStatus {
        self.core.lock().extra.status.clone()
    }

    pub fn refresh_bias_status(&self) -> BiasPortStatus {
        self.spawn_probe_async();
        self.core.lock().extra.status.clone()
    }

    pub fn subscribe(&self) -> Result<WetSubscription, String> {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;

        let id = {
            let mut inner = self.core.lock();
            let id = inner.push_subscriber(tx);

            if !inner.worker_running {
                let status = self.capture.probe_bias_ports();
                inner.extra.status = status.clone();
                inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                if !matches!(status, BiasPortStatus::Ready { .. }) {
                    inner.remove_subscriber(id);
                    return Err(status.unavailable_reason().to_string());
                }
                stop_flag_opt = Some(inner.start_worker());
                should_spawn = true;
            } else if !matches!(inner.extra.status, BiasPortStatus::Ready { .. }) {
                let status = inner.extra.status.clone();
                inner.remove_subscriber(id);
                return Err(status.unavailable_reason().to_string());
            }
            id
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            match self
                .capture
                .open_capture(CaptureSource::WetBiasStereo, self.chunk_frames)
            {
                Ok(stream) => {
                    let cancel = stream.stop_handle();
                    let installed = {
                        let mut inner = self.core.lock();
                        inner.install_stream_stop(&stop_flag, cancel.clone())
                    };
                    if !installed {
                        cancel();
                        let mut inner = self.core.lock();
                        inner.rollback_open(id, &stop_flag);
                        return Err("Capture cancelled".to_string());
                    }
                    self.spawn_worker(Some(stream), stop_flag);
                }
                Err(err) => {
                    let mut inner = self.core.lock();
                    inner.rollback_open(id, &stop_flag);
                    return Err(err);
                }
            }
        }

        Ok(WetSubscription {
            sub: self.core.make_subscription(id, rx, None),
        })
    }

    /// Subscribe permanently until dropped, even when BIAS FX 2 ports are currently
    /// unavailable or suppressed for offline re-amp. Automatically connects when ports
    /// become ready and pauses/resumes across restarts and re-amp cycles.
    pub fn subscribe_persistent(&self) -> WetSubscription {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;
        let mut initial_status_opt: Option<BiasPortStatus> = None;

        let id = {
            let mut inner = self.core.lock();
            if !inner.worker_running {
                let status = self.capture.probe_bias_ports();
                inner.extra.status = status.clone();
                inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                let stop_flag = inner.start_worker();
                let _ = tx.send(WetEvent::StatusChanged(status.clone()));
                let id = inner.push_subscriber(tx);
                stop_flag_opt = Some(stop_flag);
                initial_status_opt = Some(status);
                should_spawn = true;
                id
            } else {
                let _ = tx.send(WetEvent::StatusChanged(inner.extra.status.clone()));
                inner.push_subscriber(tx)
            }
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            let initial_status = initial_status_opt.unwrap_or(BiasPortStatus::Unavailable);
            let initial_stream = if matches!(initial_status, BiasPortStatus::Ready { .. }) {
                match self
                    .capture
                    .open_capture(CaptureSource::WetBiasStereo, self.chunk_frames)
                {
                    Ok(stream) => {
                        let cancel = stream.stop_handle();
                        let installed = {
                            let mut inner = self.core.lock();
                            inner.install_stream_stop(&stop_flag, cancel.clone())
                        };
                        if !installed {
                            cancel();
                            None
                        } else {
                            Some(stream)
                        }
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            self.spawn_worker(initial_stream, stop_flag);
        }

        WetSubscription {
            sub: self.core.make_subscription(id, rx, None),
        }
    }

    fn spawn_worker(
        &self,
        initial_stream: Option<Box<dyn CaptureStream>>,
        stop_flag: Arc<AtomicBool>,
    ) {
        let capture = self.capture.clone();
        let chunk_frames = self.chunk_frames;
        let poll_interval = self.poll_interval;
        let core_ref = self.core.clone();
        let frame_seq = self.frame_seq.clone();
        let hub_for_probe = self.clone();

        thread::spawn(move || {
            let mut active_stream: Option<Box<dyn CaptureStream>> = initial_stream;
            let mut last_probe = Instant::now();

            while !stop_flag.load(Ordering::Acquire) {
                if let Some(mut stream) = active_stream.take() {
                    match stream.next_event() {
                        CaptureEvent::Frames(frames) => {
                            if stop_flag.load(Ordering::Acquire) {
                                stream.stop();
                                break;
                            }
                            let added_frames = (frames.len() / 2) as u64;
                            frame_seq.fetch_add(added_frames, Ordering::Release);
                            let mut inner = core_ref.lock();
                            inner.broadcast(WetEvent::Frames(frames));
                            if inner.subscribers.is_empty() {
                                drop(inner);
                                stream.stop();
                                break;
                            }
                            drop(inner);
                            if last_probe.elapsed() >= poll_interval {
                                last_probe = Instant::now();
                                hub_for_probe.spawn_probe_async();
                            }
                            active_stream = Some(stream);
                        }
                        CaptureEvent::PortLost(reason) => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            inner.extra.status = BiasPortStatus::Unavailable;
                            inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                            inner.broadcast(WetEvent::PortLost(reason));
                            inner.broadcast(WetEvent::StatusChanged(BiasPortStatus::Unavailable));
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                        CaptureEvent::Eof => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let status = capture.probe_bias_ports();
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            match status {
                                BiasPortStatus::SuppressedReamp => {
                                    if inner.extra.status != BiasPortStatus::SuppressedReamp {
                                        inner.extra.status = BiasPortStatus::SuppressedReamp;
                                        inner.extra.status_epoch =
                                            inner.extra.status_epoch.saturating_add(1);
                                        inner.broadcast(WetEvent::StatusChanged(
                                            BiasPortStatus::SuppressedReamp,
                                        ));
                                    }
                                }
                                BiasPortStatus::Unavailable => {
                                    inner.extra.status = BiasPortStatus::Unavailable;
                                    inner.extra.status_epoch =
                                        inner.extra.status_epoch.saturating_add(1);
                                    inner.broadcast(WetEvent::PortLost(
                                        "BIAS FX 2 stream ended".to_string(),
                                    ));
                                    inner.broadcast(WetEvent::StatusChanged(
                                        BiasPortStatus::Unavailable,
                                    ));
                                }
                                BiasPortStatus::Ready { .. } => {}
                            }
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                    }
                } else {
                    // Waiting for BIAS FX 2 ports to reappear without falling back to dry DI.
                    let slice = poll_interval.min(Duration::from_millis(50));
                    let deadline = Instant::now() + poll_interval;
                    while Instant::now() < deadline {
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }
                        let rem = deadline.saturating_duration_since(Instant::now());
                        thread::sleep(rem.min(slice));
                    }
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    let has_subs = !core_ref.lock().subscribers.is_empty();
                    if !has_subs {
                        break;
                    }
                    let status = capture.probe_bias_ports();
                    last_probe = Instant::now();
                    match status {
                        BiasPortStatus::Ready { .. } => {
                            match capture.open_capture(CaptureSource::WetBiasStereo, chunk_frames) {
                                Ok(new_stream) => {
                                    let cancel = new_stream.stop_handle();
                                    let mut inner = core_ref.lock();
                                    if inner.subscribers.is_empty()
                                        || !inner.install_stream_stop(&stop_flag, cancel.clone())
                                    {
                                        drop(inner);
                                        cancel();
                                        let mut s = new_stream;
                                        s.stop();
                                        break;
                                    }
                                    inner.extra.status = status.clone();
                                    inner.extra.status_epoch =
                                        inner.extra.status_epoch.saturating_add(1);
                                    inner.broadcast(WetEvent::StatusChanged(status));
                                    active_stream = Some(new_stream);
                                }
                                Err(_) => {
                                    // Retry on next poll interval.
                                }
                            }
                        }
                        other => {
                            let mut inner = core_ref.lock();
                            if inner.extra.status != other {
                                inner.extra.status = other.clone();
                                inner.extra.status_epoch =
                                    inner.extra.status_epoch.saturating_add(1);
                                inner.broadcast(WetEvent::StatusChanged(other));
                            }
                        }
                    }
                }
            }

            if let Some(mut s) = active_stream {
                s.stop();
            }
            core_ref.lock().finish_worker(&stop_flag);
        });
    }
}

pub struct WetSubscription {
    sub: HubSubscription<WetEvent, WetHubState>,
}

impl WetSubscription {
    pub fn recv(&self) -> Result<WetEvent, mpsc::RecvError> {
        self.sub.rx.recv()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<WetEvent, mpsc::RecvTimeoutError> {
        self.sub.rx.recv_timeout(timeout)
    }

    pub fn try_recv(&self) -> Result<WetEvent, mpsc::TryRecvError> {
        self.sub.rx.try_recv()
    }

    pub fn receiver(&self) -> &mpsc::Receiver<WetEvent> {
        &self.sub.rx
    }
}

// ---------------------------------------------------------------------------
// DryDiHub: ref-counted lazy single DryDiMono stream with fan-out
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum DryDiEvent {
    Frames(Arc<[f32]>),
    PortLost(String),
    Unavailable(String),
    Eof,
    Reconnected,
}

struct DryDiHubState {
    active_override_port: String,
    port_change_requested: bool,
    last_error: Option<String>,
}

fn dry_di_on_empty(state: &mut DryDiHubState) {
    state.last_error = None;
    state.port_change_requested = false;
}

#[derive(Clone)]
pub struct DryDiHub {
    capture: Arc<dyn AudioCapture>,
    chunk_frames: usize,
    override_port: Arc<Mutex<String>>,
    poll_interval: Duration,
    core: Arc<CaptureHubCore<DryDiEvent, DryDiHubState>>,
}

impl DryDiHub {
    pub fn new(
        capture: Arc<dyn AudioCapture>,
        chunk_frames: usize,
        override_port: Arc<Mutex<String>>,
    ) -> Self {
        Self::with_poll_interval(
            capture,
            chunk_frames,
            override_port,
            Duration::from_millis(500),
        )
    }

    pub fn with_poll_interval(
        capture: Arc<dyn AudioCapture>,
        chunk_frames: usize,
        override_port: Arc<Mutex<String>>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            capture,
            chunk_frames: chunk_frames.max(1),
            override_port,
            poll_interval,
            core: Arc::new(CaptureHubCore::new(DryDiHubState {
                active_override_port: String::new(),
                port_change_requested: false,
                last_error: None,
            })),
        }
    }

    pub fn subscriber_count(&self) -> usize {
        self.core.subscriber_count()
    }

    fn current_override_port(&self) -> String {
        self.override_port
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Update the configured DI input port. If a stream is currently open on a different
    /// port, cancel it so the background worker reopens on the new port immediately.
    pub fn set_override_port(&self, port: String) {
        if let Ok(mut g) = self.override_port.lock() {
            *g = port.clone();
        }
        let stop_to_call = {
            let mut inner = self.core.lock();
            if inner.worker_running && inner.extra.active_override_port != port {
                inner.extra.port_change_requested = true;
                inner.active_stream_stop.take()
            } else {
                None
            }
        };
        if let Some(cancel) = stop_to_call {
            cancel();
        }
    }

    /// Immediate-open subscription for `TunerEngine` and `LoopRecorderEngine`.
    /// Opens a single shared `DryDiMono` stream when the first subscriber attaches,
    /// returning an `Err` immediately if the capture device cannot be opened.
    pub fn subscribe(&self) -> Result<DryDiSubscription, String> {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;

        let id = {
            let mut inner = self.core.lock();
            if !inner.worker_running {
                stop_flag_opt = Some(inner.start_worker());
                should_spawn = true;
                inner.push_subscriber(tx)
            } else if let Some(ref err) = inner.extra.last_error {
                return Err(err.clone());
            } else {
                inner.push_subscriber(tx)
            }
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            let ov = self.current_override_port();
            match self.capture.open_capture(
                CaptureSource::DryDiMono {
                    override_port: ov.clone(),
                },
                self.chunk_frames,
            ) {
                Ok(stream) => {
                    let cancel = stream.stop_handle();
                    let installed = {
                        let mut inner = self.core.lock();
                        if inner.install_stream_stop(&stop_flag, cancel.clone()) {
                            inner.extra.active_override_port = ov;
                            inner.extra.last_error = None;
                            inner.extra.port_change_requested = false;
                            true
                        } else {
                            false
                        }
                    };
                    if !installed {
                        cancel();
                        let mut inner = self.core.lock();
                        inner.rollback_open(id, &stop_flag);
                        return Err("Capture cancelled".to_string());
                    }
                    self.spawn_worker(Some(stream), stop_flag, false);
                }
                Err(err) => {
                    let mut inner = self.core.lock();
                    inner.rollback_open(id, &stop_flag);
                    inner.extra.last_error = Some(err.clone());
                    return Err(err);
                }
            }
        }

        Ok(DryDiSubscription {
            sub: self.core.make_subscription(id, rx, Some(dry_di_on_empty)),
        })
    }

    /// Persistent subscription for `InstrumentDetector`. Emits `Unavailable(reason)` when
    /// the device cannot be opened (e.g., Windows exclusive ASIO or interface unplugged),
    /// retries every `poll_interval`, and emits `Reconnected` + `Frames` on recovery.
    pub fn subscribe_persistent(&self) -> DryDiSubscription {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;

        let id = {
            let mut inner = self.core.lock();
            if !inner.worker_running {
                stop_flag_opt = Some(inner.start_worker());
                should_spawn = true;
                inner.push_subscriber(tx)
            } else {
                if let Some(ref err) = inner.extra.last_error {
                    let _ = tx.send(DryDiEvent::Unavailable(err.clone()));
                }
                inner.push_subscriber(tx)
            }
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            let ov = self.current_override_port();
            let (initial_stream, started_unavailable) = match self.capture.open_capture(
                CaptureSource::DryDiMono {
                    override_port: ov.clone(),
                },
                self.chunk_frames,
            ) {
                Ok(stream) => {
                    let cancel = stream.stop_handle();
                    let installed = {
                        let mut inner = self.core.lock();
                        if inner.install_stream_stop(&stop_flag, cancel.clone()) {
                            inner.extra.active_override_port = ov;
                            inner.extra.last_error = None;
                            inner.extra.port_change_requested = false;
                            true
                        } else {
                            false
                        }
                    };
                    if !installed {
                        cancel();
                        (None, false)
                    } else {
                        (Some(stream), false)
                    }
                }
                Err(err) => {
                    let mut inner = self.core.lock();
                    inner.extra.last_error = Some(err.clone());
                    inner.broadcast(DryDiEvent::Unavailable(err));
                    (None, true)
                }
            };
            self.spawn_worker(initial_stream, stop_flag, started_unavailable);
        }

        DryDiSubscription {
            sub: self.core.make_subscription(id, rx, Some(dry_di_on_empty)),
        }
    }

    fn spawn_worker(
        &self,
        initial_stream: Option<Box<dyn CaptureStream>>,
        stop_flag: Arc<AtomicBool>,
        mut was_unavailable: bool,
    ) {
        let capture = self.capture.clone();
        let chunk_frames = self.chunk_frames;
        let poll_interval = self.poll_interval;
        let core_ref = self.core.clone();
        let hub_ref = self.clone();

        thread::spawn(move || {
            let mut active_stream: Option<Box<dyn CaptureStream>> = initial_stream;

            while !stop_flag.load(Ordering::Acquire) {
                if let Some(mut stream) = active_stream.take() {
                    match stream.next_event() {
                        CaptureEvent::Frames(frames) => {
                            if stop_flag.load(Ordering::Acquire) {
                                stream.stop();
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.broadcast(DryDiEvent::Frames(frames));
                            if inner.subscribers.is_empty() {
                                drop(inner);
                                stream.stop();
                                break;
                            }
                            active_stream = Some(stream);
                        }
                        CaptureEvent::PortLost(reason) => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            if inner.extra.port_change_requested {
                                inner.extra.port_change_requested = false;
                            } else {
                                inner.extra.last_error = Some(reason.clone());
                                was_unavailable = true;
                                inner.broadcast(DryDiEvent::PortLost(reason));
                            }
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                        CaptureEvent::Eof => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            if inner.extra.port_change_requested {
                                inner.extra.port_change_requested = false;
                                if inner.subscribers.is_empty() {
                                    break;
                                }
                                continue;
                            }
                            let reason = "DI capture stream ended".to_string();
                            inner.extra.last_error = Some(reason);
                            was_unavailable = true;
                            inner.broadcast(DryDiEvent::Eof);
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                    }
                } else {
                    let port_changed = core_ref.lock().extra.port_change_requested;
                    if !port_changed {
                        let slice = poll_interval.min(Duration::from_millis(50));
                        let deadline = Instant::now() + poll_interval;
                        while Instant::now() < deadline {
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            if core_ref.lock().extra.port_change_requested {
                                break;
                            }
                            let rem = deadline.saturating_duration_since(Instant::now());
                            thread::sleep(rem.min(slice));
                        }
                    }
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    if core_ref.lock().subscribers.is_empty() {
                        break;
                    }
                    let ov = hub_ref.current_override_port();
                    match capture.open_capture(
                        CaptureSource::DryDiMono {
                            override_port: ov.clone(),
                        },
                        chunk_frames,
                    ) {
                        Ok(new_stream) => {
                            let cancel = new_stream.stop_handle();
                            let mut inner = core_ref.lock();
                            if inner.subscribers.is_empty()
                                || !inner.install_stream_stop(&stop_flag, cancel.clone())
                            {
                                drop(inner);
                                cancel();
                                let mut s = new_stream;
                                s.stop();
                                break;
                            }
                            inner.extra.active_override_port = ov;
                            inner.extra.last_error = None;
                            inner.extra.port_change_requested = false;
                            if was_unavailable {
                                was_unavailable = false;
                                inner.broadcast(DryDiEvent::Reconnected);
                            }
                            active_stream = Some(new_stream);
                        }
                        Err(err) => {
                            let mut inner = core_ref.lock();
                            inner.extra.port_change_requested = false;
                            let changed = inner.extra.last_error.as_deref() != Some(err.as_str());
                            inner.extra.last_error = Some(err.clone());
                            was_unavailable = true;
                            if changed {
                                inner.broadcast(DryDiEvent::Unavailable(err));
                            }
                        }
                    }
                }
            }

            if let Some(mut s) = active_stream {
                s.stop();
            }
            core_ref.lock().finish_worker(&stop_flag);
        });
    }
}

pub struct DryDiSubscription {
    sub: HubSubscription<DryDiEvent, DryDiHubState>,
}

impl DryDiSubscription {
    pub fn recv_timeout(&self, timeout: Duration) -> Result<DryDiEvent, mpsc::RecvTimeoutError> {
        self.sub.rx.recv_timeout(timeout)
    }
}

// ---------------------------------------------------------------------------
// FakeAudioIo: deterministic in-memory test adapter
// ---------------------------------------------------------------------------

struct FakeState {
    bias_status: BiasPortStatus,
    open_capture_count: usize,
    opened_sources: Vec<CaptureSource>,
    active_capture_txs: Vec<mpsc::Sender<CaptureEvent>>,
    pending_events: Vec<CaptureEvent>,
    playback_frames: Vec<f32>,
    active_stream_stops: u64,
    open_playback_count: usize,
    playback_finish_count: u64,
    playback_stop_count: u64,
    opened_playback_profiles: Vec<PlaybackProfile>,
    output_ports: Vec<String>,
    input_ports: Vec<String>,
    links: HashSet<(String, String)>,
    sinks: Vec<AudioSinkInfo>,
    default_sink: Option<String>,
    bias_audio_state: InstrumentAudioState,
    bias_process_running: Option<bool>,
    query_bias_audio_calls: usize,
    volume_calls: Vec<(u32, f64)>,
    mute_calls: Vec<(u32, bool)>,
    fail_next_set_volume: Option<String>,
    fail_next_set_mute: Option<String>,
}

#[derive(Clone)]
pub struct FakeAudioIo {
    state: Arc<Mutex<FakeState>>,
    seq: Arc<AtomicU64>,
}

impl FakeAudioIo {
    pub fn new(initial_bias_status: BiasPortStatus) -> Self {
        let output_ports = match &initial_bias_status {
            BiasPortStatus::Ready { out_1, out_2 } => vec![out_1.clone(), out_2.clone()],
            BiasPortStatus::SuppressedReamp => vec!["reamp_play_test:output_MONO".to_string()],
            BiasPortStatus::Unavailable => Vec::new(),
        };
        Self {
            state: Arc::new(Mutex::new(FakeState {
                bias_status: initial_bias_status,
                open_capture_count: 0,
                opened_sources: Vec::new(),
                active_capture_txs: Vec::new(),
                pending_events: Vec::new(),
                playback_frames: Vec::new(),
                active_stream_stops: 0,
                open_playback_count: 0,
                playback_finish_count: 0,
                playback_stop_count: 0,
                opened_playback_profiles: Vec::new(),
                output_ports,
                input_ports: Vec::new(),
                links: HashSet::new(),
                sinks: Vec::new(),
                default_sink: None,
                bias_audio_state: InstrumentAudioState::Unavailable,
                bias_process_running: None,
                query_bias_audio_calls: 0,
                volume_calls: Vec::new(),
                mute_calls: Vec::new(),
                fail_next_set_volume: None,
                fail_next_set_mute: None,
            })),
            seq: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn ready_bias() -> Self {
        Self::new(BiasPortStatus::Ready {
            out_1: "BIAS FX 2_x64:out_1".to_string(),
            out_2: "BIAS FX 2_x64:out_2".to_string(),
        })
    }

    pub fn push_frames(&self, frames: Vec<f32>) {
        let ev = CaptureEvent::Frames(Arc::from(frames));
        self.push_event(ev);
    }

    pub fn push_eof(&self) {
        self.push_event(CaptureEvent::Eof);
    }

    pub fn simulate_port_loss(&self, reason: impl Into<String>) {
        let reason = reason.into();
        let mut st = self.state.lock().unwrap();
        st.bias_status = BiasPortStatus::Unavailable;
        st.output_ports
            .retain(|p| !is_bias_out1(p) && !is_bias_out2(p));
        let ev = CaptureEvent::PortLost(reason);
        st.active_capture_txs
            .retain(|tx| tx.send(ev.clone()).is_ok());
    }

    pub fn simulate_reconnect(&self, out_1: impl Into<String>, out_2: impl Into<String>) {
        let out_1 = out_1.into();
        let out_2 = out_2.into();
        let mut st = self.state.lock().unwrap();
        st.output_ports
            .retain(|p| !is_bias_out1(p) && !is_bias_out2(p) && !is_reamp_port(p));
        st.output_ports.push(out_1.clone());
        st.output_ports.push(out_2.clone());
        st.bias_status = BiasPortStatus::Ready { out_1, out_2 };
    }

    pub fn simulate_reamp_start(&self) {
        let mut st = self.state.lock().unwrap();
        st.bias_status = BiasPortStatus::SuppressedReamp;
        if !st.output_ports.iter().any(|p| is_reamp_port(p)) {
            st.output_ports
                .push("reamp_play_test:output_MONO".to_string());
        }
        st.active_capture_txs
            .retain(|tx| tx.send(CaptureEvent::Eof).is_ok());
    }

    pub fn simulate_reamp_end(&self, out_1: impl Into<String>, out_2: impl Into<String>) {
        let out_1 = out_1.into();
        let out_2 = out_2.into();
        let mut st = self.state.lock().unwrap();
        st.output_ports
            .retain(|p| !is_bias_out1(p) && !is_bias_out2(p) && !is_reamp_port(p));
        st.input_ports.retain(|p| !is_reamp_port(p));
        st.output_ports.push(out_1.clone());
        st.output_ports.push(out_2.clone());
        st.bias_status = BiasPortStatus::Ready { out_1, out_2 };
    }

    pub fn set_output_ports(&self, ports: Vec<String>) {
        self.state.lock().unwrap().output_ports = ports;
    }

    pub fn set_input_ports(&self, ports: Vec<String>) {
        self.state.lock().unwrap().input_ports = ports;
    }

    pub fn set_links(&self, links: HashSet<(String, String)>) {
        self.state.lock().unwrap().links = links;
    }

    pub fn links(&self) -> HashSet<(String, String)> {
        self.state.lock().unwrap().links.clone()
    }

    pub fn set_sinks(&self, sinks: Vec<AudioSinkInfo>) {
        self.state.lock().unwrap().sinks = sinks;
    }

    pub fn set_default_sink_state(&self, sink: Option<String>) {
        self.state.lock().unwrap().default_sink = sink;
    }

    pub fn default_sink(&self) -> Option<String> {
        self.state.lock().unwrap().default_sink.clone()
    }

    pub fn set_bias_audio_state(&self, state: InstrumentAudioState) {
        self.state.lock().unwrap().bias_audio_state = state;
    }

    pub fn set_bias_process_running(&self, running: Option<bool>) {
        self.state.lock().unwrap().bias_process_running = running;
    }

    pub fn query_bias_audio_calls(&self) -> usize {
        self.state.lock().unwrap().query_bias_audio_calls
    }

    pub fn volume_calls(&self) -> Vec<(u32, f64)> {
        self.state.lock().unwrap().volume_calls.clone()
    }

    pub fn mute_calls(&self) -> Vec<(u32, bool)> {
        self.state.lock().unwrap().mute_calls.clone()
    }

    pub fn fail_next_set_volume(&self, err: impl Into<String>) {
        self.state.lock().unwrap().fail_next_set_volume = Some(err.into());
    }

    pub fn fail_next_set_mute(&self, err: impl Into<String>) {
        self.state.lock().unwrap().fail_next_set_mute = Some(err.into());
    }

    pub fn open_capture_count(&self) -> usize {
        self.state.lock().unwrap().open_capture_count
    }

    pub fn open_playback_count(&self) -> usize {
        self.state.lock().unwrap().open_playback_count
    }

    pub fn opened_playback_profiles(&self) -> Vec<PlaybackProfile> {
        self.state.lock().unwrap().opened_playback_profiles.clone()
    }

    pub fn playback_finish_count(&self) -> u64 {
        self.state.lock().unwrap().playback_finish_count
    }

    pub fn playback_stop_count(&self) -> u64 {
        self.state.lock().unwrap().playback_stop_count
    }

    pub fn stop_count(&self) -> u64 {
        self.state.lock().unwrap().active_stream_stops
    }

    pub fn opened_sources(&self) -> Vec<CaptureSource> {
        self.state.lock().unwrap().opened_sources.clone()
    }

    pub fn playback_frames(&self) -> Vec<f32> {
        self.state.lock().unwrap().playback_frames.clone()
    }

    fn push_event(&self, ev: CaptureEvent) {
        let mut st = self.state.lock().unwrap();
        if st.active_capture_txs.is_empty() {
            st.pending_events.push(ev);
        } else {
            st.active_capture_txs
                .retain(|tx| tx.send(ev.clone()).is_ok());
        }
    }
}

struct FakeCaptureStream {
    rx: mpsc::Receiver<CaptureEvent>,
    tx_wake: mpsc::Sender<CaptureEvent>,
    stopped: Arc<AtomicBool>,
    cleaned: bool,
    state: Arc<Mutex<FakeState>>,
    _id: u64,
}

impl CaptureStream for FakeCaptureStream {
    fn next_event(&mut self) -> CaptureEvent {
        if self.stopped.load(Ordering::Acquire) {
            return CaptureEvent::Eof;
        }
        match self.rx.recv() {
            Ok(ev) => ev,
            Err(_) => CaptureEvent::Eof,
        }
    }

    fn stop_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        let stopped = self.stopped.clone();
        let tx_wake = self.tx_wake.clone();
        Arc::new(move || {
            stopped.store(true, Ordering::Release);
            let _ = tx_wake.send(CaptureEvent::Eof);
        })
    }

    fn stop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if !self.cleaned {
            self.cleaned = true;
            let mut st = self.state.lock().unwrap();
            st.active_stream_stops += 1;
        }
    }
}

impl Drop for FakeCaptureStream {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AudioCapture for FakeAudioIo {
    fn open_capture(
        &self,
        source: CaptureSource,
        _chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String> {
        let (tx, rx) = mpsc::channel();
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.state.lock().unwrap();
            if matches!(source, CaptureSource::WetBiasStereo)
                && !matches!(st.bias_status, BiasPortStatus::Ready { .. })
            {
                return Err(st.bias_status.unavailable_reason().to_string());
            }
            st.open_capture_count += 1;
            st.opened_sources.push(source);
            let pending: Vec<CaptureEvent> = std::mem::take(&mut st.pending_events);
            for ev in pending {
                let _ = tx.send(ev);
            }
            st.active_capture_txs.push(tx.clone());
        }
        Ok(Box::new(FakeCaptureStream {
            rx,
            tx_wake: tx,
            stopped: Arc::new(AtomicBool::new(false)),
            cleaned: false,
            state: self.state.clone(),
            _id: id,
        }))
    }

    fn probe_bias_ports(&self) -> BiasPortStatus {
        self.state.lock().unwrap().bias_status.clone()
    }
}

struct FakePlaybackStream {
    state: Arc<Mutex<FakeState>>,
    stopped: bool,
}

impl PlaybackStream for FakePlaybackStream {
    fn write_frames(&mut self, interleaved_stereo: &[f32]) -> Result<(), String> {
        if self.stopped {
            return Err("playback stream stopped".to_string());
        }
        self.state
            .lock()
            .unwrap()
            .playback_frames
            .extend_from_slice(interleaved_stereo);
        Ok(())
    }

    fn finish(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.state.lock().unwrap().playback_finish_count += 1;
        }
    }

    fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.state.lock().unwrap().playback_stop_count += 1;
        }
    }
}

impl AudioPlayback for FakeAudioIo {
    fn open_playback(
        &self,
        _chunk_frames: usize,
        profile: PlaybackProfile,
    ) -> Result<Box<dyn PlaybackStream>, String> {
        let mut st = self.state.lock().unwrap();
        st.open_playback_count += 1;
        st.opened_playback_profiles.push(profile);
        Ok(Box::new(FakePlaybackStream {
            state: self.state.clone(),
            stopped: false,
        }))
    }
}

impl PipeWireGraph for FakeAudioIo {
    fn list_output_ports(&self) -> Result<Vec<String>, String> {
        Ok(self.state.lock().unwrap().output_ports.clone())
    }

    fn list_input_ports(&self) -> Result<Vec<String>, String> {
        Ok(self.state.lock().unwrap().input_ports.clone())
    }

    fn list_links(&self) -> Result<HashSet<(String, String)>, String> {
        Ok(self.state.lock().unwrap().links.clone())
    }

    fn connect_link(&self, src: &str, dst: &str) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .links
            .insert((src.to_string(), dst.to_string()));
        Ok(())
    }

    fn disconnect_link(&self, src: &str, dst: &str) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .links
            .remove(&(src.to_string(), dst.to_string()));
        Ok(())
    }
}

impl AudioSinkControl for FakeAudioIo {
    fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String> {
        Ok(self.state.lock().unwrap().sinks.clone())
    }

    fn query_default_sink(&self) -> Option<String> {
        self.state.lock().unwrap().default_sink.clone()
    }

    fn set_default_sink(&self, sink_name: &str) -> Result<(), String> {
        let target = sink_name.trim();
        if target.is_empty() {
            return Err("empty sink name".to_string());
        }
        let mut st = self.state.lock().unwrap();
        st.default_sink = Some(target.to_string());
        for s in &mut st.sinks {
            s.is_default = s.name == target;
        }
        Ok(())
    }
}

impl InstrumentAudio for FakeAudioIo {
    fn query_bias_audio(&self) -> InstrumentAudioState {
        let mut st = self.state.lock().unwrap();
        st.query_bias_audio_calls += 1;
        st.bias_audio_state
    }

    fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        let clamped = clamp_instrument_pct(pct);
        st.volume_calls.push((id, clamped));
        if let Some(err) = st.fail_next_set_volume.take() {
            return Err(err);
        }
        if let InstrumentAudioState::Available {
            id: cur_id,
            ref mut volume,
        } = st.bias_audio_state
            && cur_id == id
        {
            volume.percent = clamped;
            return Ok(());
        }
        Err(format!("stream {id} not found"))
    }

    fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.mute_calls.push((id, muted));
        if let Some(err) = st.fail_next_set_mute.take() {
            return Err(err);
        }
        if let InstrumentAudioState::Available {
            id: cur_id,
            ref mut volume,
        } = st.bias_audio_state
            && cur_id == id
        {
            volume.muted = muted;
            return Ok(());
        }
        Err(format!("stream {id} not found"))
    }

    fn is_bias_process_running(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.bias_process_running.unwrap_or_else(|| {
            matches!(st.bias_audio_state, InstrumentAudioState::Available { .. })
        })
    }
}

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

#[cfg(unix)]
pub type PlatformAudioIo = PipeWireAudioIo;

#[cfg(windows)]
pub type PlatformAudioIo = win_audio::WindowsAudioIo;

#[cfg(windows)]
pub use win_audio::{WindowsAudioIo, list_windows_input_devices, list_windows_output_devices};

#[cfg(windows)]
pub mod win_audio {
    use super::*;
    use crate::bias_library::{find_bias_process_id, is_bias_process_running};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::collections::VecDeque;
    use windows::Win32::Media::Audio::{
        IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
        MMDeviceEnumerator, eConsole, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::core::Interface;

    const WINDOWS_ROUTING_UNSUPPORTED: &str =
        "Switch audio output devices in Windows Sound settings or BIAS FX 2 Audio Settings.";

    fn ensure_com() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn with_bias_session_volume<T>(
        f: impl FnOnce(u32, &ISimpleAudioVolume) -> Result<T, String>,
    ) -> Result<T, String> {
        let target_pid =
            find_bias_process_id().ok_or_else(|| "BIAS FX 2 is not running".to_string())?;
        ensure_com();
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| e.to_string())?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|e| e.to_string())?;
            let manager: IAudioSessionManager2 = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| e.to_string())?;
            let sessions = manager.GetSessionEnumerator().map_err(|e| e.to_string())?;
            let count = sessions.GetCount().map_err(|e| e.to_string())?;
            for i in 0..count {
                let Ok(ctrl) = sessions.GetSession(i) else {
                    continue;
                };
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let Ok(pid) = ctrl2.GetProcessId() else {
                    continue;
                };
                if pid == target_pid
                    && let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>()
                {
                    return f(pid, &vol);
                }
            }
        }
        Err("Unavailable (ASIO mode or no active WASAPI session)".to_string())
    }

    #[derive(Clone, Default)]
    pub struct WindowsAudioIo;

    impl WindowsAudioIo {
        pub fn new() -> Self {
            Self
        }
    }

    pub fn list_windows_input_devices() -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devs) = host.input_devices() else {
            return Vec::new();
        };
        devs.filter_map(|d| d.name().ok()).collect()
    }

    pub fn list_windows_output_devices() -> Vec<AudioSinkInfo> {
        let host = cpal::default_host();
        let default_name = host
            .default_output_device()
            .and_then(|d| d.name().ok())
            .unwrap_or_default();
        let Ok(devs) = host.output_devices() else {
            return Vec::new();
        };
        devs.enumerate()
            .filter_map(|(idx, d)| {
                let name = d.name().ok()?;
                let is_focusrite = is_focusrite_name(&name);
                let is_default = !default_name.is_empty() && name == default_name;
                Some(AudioSinkInfo {
                    index: idx as u32,
                    description: name.clone(),
                    name,
                    is_focusrite,
                    is_default,
                })
            })
            .collect()
    }

    fn pick_input_device(override_port: &str) -> Result<cpal::Device, String> {
        let host = cpal::default_host();
        let pref = override_port.trim().to_ascii_lowercase();
        if let Ok(devs) = host.input_devices() {
            let list: Vec<cpal::Device> = devs.collect();
            if !pref.is_empty()
                && let Some(d) = list.iter().find(|d| {
                    d.name()
                        .map(|n| n.to_ascii_lowercase().contains(&pref))
                        .unwrap_or(false)
                })
            {
                return Ok(d.clone());
            }
            if let Some(d) = list
                .iter()
                .find(|d| d.name().map(|n| is_focusrite_name(&n)).unwrap_or(false))
            {
                return Ok(d.clone());
            }
        }
        host.default_input_device()
            .ok_or_else(|| "No Windows audio input device found".to_string())
    }

    enum PlaybackCmd {
        Stop,
    }

    struct CpalPlaybackStream {
        ring: Arc<Mutex<VecDeque<f32>>>,
        cmd_tx: mpsc::Sender<PlaybackCmd>,
        stopped: bool,
    }

    impl PlaybackStream for CpalPlaybackStream {
        fn write_frames(&mut self, interleaved_stereo: &[f32]) -> Result<(), String> {
            if self.stopped {
                return Ok(());
            }
            let max_samples = SAMPLE_RATE as usize * 2; // 0.5s cap
            let mut g = self
                .ring
                .lock()
                .map_err(|_| "playback ring poisoned".to_string())?;
            while g.len() > max_samples && !self.stopped {
                drop(g);
                thread::sleep(Duration::from_millis(2));
                g = self
                    .ring
                    .lock()
                    .map_err(|_| "playback ring poisoned".to_string())?;
            }
            g.extend(interleaved_stereo.iter().copied());
            Ok(())
        }

        fn finish(&mut self) {
            if self.stopped {
                return;
            }
            for _ in 0..100 {
                let empty = self.ring.lock().map(|g| g.is_empty()).unwrap_or(true);
                if empty {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            self.stop();
        }

        fn stop(&mut self) {
            self.stopped = true;
            let _ = self.cmd_tx.send(PlaybackCmd::Stop);
            if let Ok(mut g) = self.ring.lock() {
                g.clear();
            }
        }
    }

    impl Drop for CpalPlaybackStream {
        fn drop(&mut self) {
            self.stop();
        }
    }

    impl AudioPlayback for WindowsAudioIo {
        fn open_playback(
            &self,
            _chunk_frames: usize,
            _profile: PlaybackProfile,
        ) -> Result<Box<dyn PlaybackStream>, String> {
            let ring = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(
                SAMPLE_RATE as usize,
            )));
            let ring_thread = ring.clone();
            let (cmd_tx, cmd_rx) = mpsc::channel::<PlaybackCmd>();
            let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();

            thread::spawn(move || {
                let host = cpal::default_host();
                let Some(device) = host.default_output_device() else {
                    let _ = init_tx.send(Err("No Windows audio output device found".to_string()));
                    return;
                };
                let supported = match device.default_output_config() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = init_tx.send(Err(format!("WASAPI output config error: {e}")));
                        return;
                    }
                };
                let out_ch = supported.channels() as usize;
                let out_sr = supported.sample_rate().0 as f64;
                let ratio = SAMPLE_RATE as f64 / out_sr.max(1.0);
                let ring_cb = ring_thread;
                let mut src_pos: f64 = 0.0;
                let mut cur_l = 0.0f32;
                let mut cur_r = 0.0f32;
                let mut next_l = 0.0f32;
                let mut next_r = 0.0f32;
                let mut have_pair = false;

                let config: cpal::StreamConfig = supported.into();
                let stream = match device.build_output_stream(
                    &config,
                    move |data: &mut [f32], _| {
                        let Ok(mut g) = ring_cb.lock() else {
                            data.fill(0.0);
                            return;
                        };
                        for frame in data.chunks_mut(out_ch.max(1)) {
                            if !have_pair {
                                if g.len() >= 4 {
                                    cur_l = g.pop_front().unwrap_or(0.0);
                                    cur_r = g.pop_front().unwrap_or(0.0);
                                    next_l = g.pop_front().unwrap_or(cur_l);
                                    next_r = g.pop_front().unwrap_or(cur_r);
                                    have_pair = true;
                                } else {
                                    frame.fill(0.0);
                                    continue;
                                }
                            }
                            let frac = src_pos as f32;
                            let l = cur_l + (next_l - cur_l) * frac;
                            let r = cur_r + (next_r - cur_r) * frac;
                            if out_ch == 1 {
                                frame[0] = 0.5 * (l + r);
                            } else {
                                frame[0] = l;
                                frame[1] = r;
                                for extra in &mut frame[2..] {
                                    *extra = 0.0;
                                }
                            }
                            src_pos += ratio;
                            while src_pos >= 1.0 {
                                src_pos -= 1.0;
                                cur_l = next_l;
                                cur_r = next_r;
                                if g.len() >= 2 {
                                    next_l = g.pop_front().unwrap_or(0.0);
                                    next_r = g.pop_front().unwrap_or(0.0);
                                } else {
                                    have_pair = false;
                                    src_pos = 0.0;
                                    break;
                                }
                            }
                        }
                    },
                    |err| eprintln!("[wasapi-out] stream error: {err}"),
                    None,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ =
                            init_tx.send(Err(format!("failed to build WASAPI output stream: {e}")));
                        return;
                    }
                };
                if let Err(e) = stream.play() {
                    let _ = init_tx.send(Err(format!("failed to start WASAPI output stream: {e}")));
                    return;
                }
                let _ = init_tx.send(Ok(()));
                let _ = cmd_rx.recv();
                let _ = stream.pause();
            });

            init_rx
                .recv()
                .map_err(|_| "WASAPI output thread exited during init".to_string())??;

            Ok(Box::new(CpalPlaybackStream {
                ring,
                cmd_tx,
                stopped: false,
            }))
        }
    }

    struct ChannelCaptureStream {
        rx: mpsc::Receiver<CaptureEvent>,
        stopped: Arc<AtomicBool>,
        stop_fn: Arc<dyn Fn() + Send + Sync>,
    }

    impl CaptureStream for ChannelCaptureStream {
        fn next_event(&mut self) -> CaptureEvent {
            self.rx.recv().unwrap_or(CaptureEvent::Eof)
        }

        fn stop_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
            self.stop_fn.clone()
        }

        fn stop(&mut self) {
            (self.stop_fn)();
        }
    }

    impl Drop for ChannelCaptureStream {
        fn drop(&mut self) {
            self.stopped.store(true, Ordering::Release);
        }
    }

    fn spawn_cpal_mono_capture(
        override_port: String,
        chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String> {
        let device = pick_input_device(&override_port)?;
        let supported = device
            .default_input_config()
            .map_err(|e| format!("WASAPI input config error: {e}"))?;
        let in_ch = supported.channels() as usize;
        let in_sr = supported.sample_rate().0 as f64;
        let config: cpal::StreamConfig = supported.into();

        let (tx, rx) = mpsc::channel::<CaptureEvent>();
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_fn = stopped.clone();
        let stop_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            stopped_fn.store(true, Ordering::Release);
        });

        let stopped_thread = stopped.clone();
        thread::spawn(move || {
            let chunk = chunk_frames.max(64);
            let mut acc = Vec::with_capacity(chunk);
            let mut src_pos = 0.0f64;
            let step = in_sr / SAMPLE_RATE as f64;
            let mut last_sample = 0.0f32;
            let tx_cb = tx.clone();
            let stopped_cb = stopped_thread.clone();

            let stream_res = device.build_input_stream(
                &config,
                move |data: &[f32], _| {
                    if stopped_cb.load(Ordering::Acquire) {
                        return;
                    }
                    for frame in data.chunks(in_ch.max(1)) {
                        let s = frame[0];
                        while src_pos <= 1.0 {
                            let frac = src_pos.clamp(0.0, 1.0) as f32;
                            acc.push(last_sample + (s - last_sample) * frac);
                            if acc.len() >= chunk {
                                let out: Arc<[f32]> = Arc::from(acc.as_slice());
                                acc.clear();
                                if tx_cb.send(CaptureEvent::Frames(out)).is_err() {
                                    stopped_cb.store(true, Ordering::Release);
                                    return;
                                }
                            }
                            src_pos += step;
                        }
                        src_pos -= 1.0;
                        last_sample = s;
                    }
                },
                {
                    let tx_e = tx.clone();
                    let stopped_e = stopped_thread.clone();
                    move |err| {
                        stopped_e.store(true, Ordering::Release);
                        let _ = tx_e.send(CaptureEvent::PortLost(err.to_string()));
                    }
                },
                None,
            );

            match stream_res {
                Ok(stream) => {
                    if let Err(e) = stream.play() {
                        let _ = tx.send(CaptureEvent::PortLost(e.to_string()));
                        return;
                    }
                    while !stopped_thread.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(20));
                    }
                    let _ = stream.pause();
                    let _ = tx.send(CaptureEvent::Eof);
                }
                Err(e) => {
                    let _ = tx.send(CaptureEvent::PortLost(e.to_string()));
                }
            }
        });

        Ok(Box::new(ChannelCaptureStream {
            rx,
            stopped,
            stop_fn,
        }))
    }

    #[windows::core::implement(
        windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler
    )]
    struct LoopbackHandler {
        done: Arc<(
            Mutex<Option<Result<windows::Win32::Media::Audio::IAudioClient, String>>>,
            std::sync::Condvar,
        )>,
    }

    impl windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler_Impl
        for LoopbackHandler_Impl
    {
        fn ActivateCompleted(
            &self,
            activateoperation: Option<
                &windows::Win32::Media::Audio::IActivateAudioInterfaceAsyncOperation,
            >,
        ) -> windows::core::Result<()> {
            use windows::Win32::Media::Audio::IAudioClient;
            use windows::core::Interface;
            let res = (|| {
                let op =
                    activateoperation.ok_or_else(|| "missing activation operation".to_string())?;
                let mut hr = windows::core::HRESULT(0);
                let mut unk = None;
                unsafe { op.GetActivateResult(&mut hr, &mut unk) }.map_err(|e| e.to_string())?;
                if hr.is_err() {
                    return Err(format!("WASAPI loopback activate failed: {hr:?}"));
                }
                let obj = unk.ok_or_else(|| "missing IUnknown audio client".to_string())?;
                obj.cast::<IAudioClient>().map_err(|e| e.to_string())
            })();
            let (lk, cv) = &*self.done;
            if let Ok(mut g) = lk.lock() {
                *g = Some(res);
                cv.notify_all();
            }
            Ok(())
        }
    }

    fn spawn_wasapi_process_loopback(
        chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String> {
        let target_pid =
            find_bias_process_id().ok_or_else(|| "BIAS FX 2 is not running".to_string())?;
        let (tx, rx) = mpsc::channel::<CaptureEvent>();
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_fn = stopped.clone();
        let stop_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            stopped_fn.store(true, Ordering::Release);
        });
        let stopped_thread = stopped.clone();

        thread::spawn(move || {
            use windows::Win32::Media::Audio::{
                AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
                AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
                ActivateAudioInterfaceAsync, IActivateAudioInterfaceCompletionHandler,
                IAudioCaptureClient, IAudioClient,
                PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
            };
            use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
            use windows::Win32::System::Variant::VT_BLOB;
            use windows::core::Interface;

            const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;

            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }

            let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
                ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
                Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                    ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                        TargetProcessId: target_pid,
                        ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                    },
                },
            };

            #[repr(C)]
            struct RawBlobPropVariant {
                vt: u16,
                reserved1: u16,
                reserved2: u16,
                reserved3: u16,
                cb_size: u32,
                pad: u32,
                p_blob_data: *mut u8,
            }
            let raw_pv = RawBlobPropVariant {
                vt: VT_BLOB.0,
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
                cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                pad: 0,
                p_blob_data: &mut params as *mut _ as *mut u8,
            };

            let done = Arc::new((Mutex::new(None), std::sync::Condvar::new()));
            let handler: IActivateAudioInterfaceCompletionHandler =
                LoopbackHandler { done: done.clone() }.into();

            // Passing a stack-backed `VT_BLOB` avoids `PropVariantClear` on stack memory;
            // `params` and `raw_pv` remain live through the async activation wait below.
            let activate_res = unsafe {
                ActivateAudioInterfaceAsync(
                    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                    &IAudioClient::IID,
                    Some((&raw_pv as *const RawBlobPropVariant).cast()),
                    &handler,
                )
            };
            if let Err(e) = activate_res {
                let _ = tx.send(CaptureEvent::PortLost(format!(
                    "WASAPI loopback unavailable: {e}"
                )));
                return;
            }

            let client = {
                let (lk, cv) = &*done;
                let g = lk.lock().unwrap();
                let (mut g, _) = cv
                    .wait_timeout_while(g, Duration::from_secs(3), |opt| opt.is_none())
                    .unwrap();
                match g.take() {
                    Some(Ok(c)) => c,
                    Some(Err(e)) => {
                        let _ = tx.send(CaptureEvent::PortLost(e));
                        return;
                    }
                    None => {
                        let _ = tx.send(CaptureEvent::PortLost(
                            "WASAPI loopback activation timed out".to_string(),
                        ));
                        return;
                    }
                }
            };

            let wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
                nChannels: 2,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * 2 * 4,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if let Err(e) = unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    200_000, // 20 ms
                    0,
                    &wfx,
                    None,
                )
            } {
                let _ = tx.send(CaptureEvent::PortLost(format!(
                    "WASAPI loopback init failed: {e}"
                )));
                return;
            }
            let capture: IAudioCaptureClient = match unsafe { client.GetService() } {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(CaptureEvent::PortLost(format!(
                        "WASAPI capture client failed: {e}"
                    )));
                    return;
                }
            };
            if let Err(e) = unsafe { client.Start() } {
                let _ = tx.send(CaptureEvent::PortLost(format!(
                    "WASAPI loopback start failed: {e}"
                )));
                return;
            }

            let chunk_samples = chunk_frames.max(64) * 2;
            let mut acc: Vec<f32> = Vec::with_capacity(chunk_samples);
            while !stopped_thread.load(Ordering::Acquire) {
                if find_bias_process_id() != Some(target_pid) {
                    let _ = tx.send(CaptureEvent::PortLost(
                        "BIAS FX 2 process exited".to_string(),
                    ));
                    break;
                }
                let mut had_data = false;
                loop {
                    let Ok(packet_frames) = (unsafe { capture.GetNextPacketSize() }) else {
                        break;
                    };
                    if packet_frames == 0 {
                        break;
                    }
                    let mut buf_ptr: *mut u8 = std::ptr::null_mut();
                    let mut frames_avail: u32 = 0;
                    let mut pkt_flags: u32 = 0;
                    if unsafe {
                        capture.GetBuffer(
                            &mut buf_ptr,
                            &mut frames_avail,
                            &mut pkt_flags,
                            None,
                            None,
                        )
                    }
                    .is_err()
                    {
                        break;
                    }
                    had_data = true;
                    let total = frames_avail as usize * 2;
                    if (pkt_flags & 0x2) != 0 || buf_ptr.is_null() {
                        // AUDCLNT_BUFFERFLAGS_SILENT
                        acc.resize(acc.len() + total, 0.0);
                    } else {
                        let samples =
                            unsafe { std::slice::from_raw_parts(buf_ptr as *const f32, total) };
                        acc.extend_from_slice(samples);
                    }
                    let _ = unsafe { capture.ReleaseBuffer(frames_avail) };
                    while acc.len() >= chunk_samples {
                        let out: Arc<[f32]> = Arc::from(&acc[..chunk_samples]);
                        acc.drain(..chunk_samples);
                        if tx.send(CaptureEvent::Frames(out)).is_err() {
                            stopped_thread.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
                if !had_data {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            unsafe {
                let _ = client.Stop();
            }
            let _ = tx.send(CaptureEvent::Eof);
        });

        Ok(Box::new(ChannelCaptureStream {
            rx,
            stopped,
            stop_fn,
        }))
    }

    impl AudioCapture for WindowsAudioIo {
        fn open_capture(
            &self,
            source: CaptureSource,
            chunk_frames: usize,
        ) -> Result<Box<dyn CaptureStream>, String> {
            match source {
                CaptureSource::DryDiMono { override_port } => {
                    spawn_cpal_mono_capture(override_port, chunk_frames)
                }
                CaptureSource::WetBiasStereo => spawn_wasapi_process_loopback(chunk_frames),
            }
        }

        fn probe_bias_ports(&self) -> BiasPortStatus {
            match self.query_bias_audio() {
                InstrumentAudioState::Available { .. } => BiasPortStatus::Ready {
                    out_1: "WASAPI Loopback L".to_string(),
                    out_2: "WASAPI Loopback R".to_string(),
                },
                InstrumentAudioState::Unavailable => BiasPortStatus::Unavailable,
            }
        }
    }

    impl PipeWireGraph for WindowsAudioIo {
        fn supports_link_routing(&self) -> bool {
            false
        }

        fn list_output_ports(&self) -> Result<Vec<String>, String> {
            Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
        }

        fn list_input_ports(&self) -> Result<Vec<String>, String> {
            Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
        }

        fn list_links(&self) -> Result<HashSet<(String, String)>, String> {
            Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
        }

        fn connect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
            Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
        }

        fn disconnect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
            Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
        }
    }

    impl AudioSinkControl for WindowsAudioIo {
        fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String> {
            Ok(list_windows_output_devices())
        }

        fn query_default_sink(&self) -> Option<String> {
            list_windows_output_devices()
                .into_iter()
                .find(|s| s.is_default)
                .map(|s| s.name)
        }

        fn set_default_sink(&self, _sink_name: &str) -> Result<(), String> {
            Err("Switching default Windows audio output from Maple is not supported yet; use Windows Sound settings.".to_string())
        }
    }

    impl InstrumentAudio for WindowsAudioIo {
        fn query_bias_audio(&self) -> InstrumentAudioState {
            with_bias_session_volume(|pid, vol| unsafe {
                let level = vol.GetMasterVolume().map_err(|e| e.to_string())?;
                let muted = vol.GetMute().map_err(|e| e.to_string())?.as_bool();
                let percent = clamp_instrument_pct((level.clamp(0.0, 1.0) as f64 * 100.0).round());
                Ok(InstrumentAudioState::Available {
                    id: pid,
                    volume: InstrumentVolume { percent, muted },
                })
            })
            .unwrap_or(InstrumentAudioState::Unavailable)
        }

        fn set_stream_volume(&self, _id: u32, pct: f64) -> Result<(), String> {
            let level = (clamp_instrument_pct(pct) / 100.0).clamp(0.0, 1.0) as f32;
            with_bias_session_volume(|_, vol| unsafe {
                vol.SetMasterVolume(level, std::ptr::null())
                    .map_err(|e| e.to_string())
            })
        }

        fn set_stream_mute(&self, _id: u32, muted: bool) -> Result<(), String> {
            with_bias_session_volume(|_, vol| unsafe {
                vol.SetMute(muted, std::ptr::null())
                    .map_err(|e| e.to_string())
            })
        }

        fn is_bias_process_running(&self) -> bool {
            is_bias_process_running()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_bias_ports_detects_ready_partial_missing_and_reamp_exclusion() {
        let ready = discover_bias_ports(&[
            "Scarlett:capture_MONO",
            "BIAS FX 2_x64:out_1",
            "BIAS FX 2_x64:out_2",
        ]);
        assert_eq!(
            ready,
            BiasPortStatus::Ready {
                out_1: "BIAS FX 2_x64:out_1".to_string(),
                out_2: "BIAS FX 2_x64:out_2".to_string(),
            }
        );

        let partial = discover_bias_ports(&["BIAS FX 2_x64:out_1"]);
        assert_eq!(partial, BiasPortStatus::Unavailable);

        let missing = discover_bias_ports(&["Scarlett:capture_MONO"]);
        assert_eq!(missing, BiasPortStatus::Unavailable);

        let reamp_play = discover_bias_ports(&[
            "reamp_play_123:output_FL",
            "BIAS FX 2_x64:out_1",
            "BIAS FX 2_x64:out_2",
        ]);
        assert_eq!(reamp_play, BiasPortStatus::SuppressedReamp);

        let reamp_rec = discover_bias_ports(&[
            "reamp_rec_456:input_FL",
            "BIAS FX 2_x64:out_1",
            "BIAS FX 2_x64:out_2",
        ]);
        assert_eq!(reamp_rec, BiasPortStatus::SuppressedReamp);
    }

    #[test]
    fn wet_hub_lazy_refcounted_lifecycle_and_zero_jitter_fanout() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        let hub = WetAudioHub::new(fake.clone(), CHUNK_FRAMES);

        // No stream opened before first subscriber.
        assert_eq!(fake.open_capture_count(), 0);
        assert_eq!(hub.subscriber_count(), 0);

        let sub1 = hub.subscribe().expect("first subscribe");
        assert_eq!(fake.open_capture_count(), 1);
        assert_eq!(hub.subscriber_count(), 1);
        assert_eq!(fake.opened_sources(), vec![CaptureSource::WetBiasStereo]);

        // Second subscriber attaches immediately with zero extra open_capture calls.
        let sub2 = hub.subscribe().expect("second subscribe");
        assert_eq!(fake.open_capture_count(), 1);
        assert_eq!(hub.subscriber_count(), 2);

        let chunk = vec![0.25f32, -0.25, 0.5, -0.5];
        fake.push_frames(chunk.clone());

        let ev1 = sub1
            .recv_timeout(Duration::from_secs(1))
            .expect("sub1 receives chunk");
        let ev2 = sub2
            .recv_timeout(Duration::from_secs(1))
            .expect("sub2 receives chunk");
        assert_eq!(ev1, WetEvent::Frames(Arc::from(chunk.clone())));
        assert_eq!(ev2, WetEvent::Frames(Arc::from(chunk)));
        assert_eq!(hub.frame_seq(), 2);

        // Dropping one subscriber keeps stream alive.
        drop(sub1);
        assert_eq!(hub.subscriber_count(), 1);
        let chunk2 = vec![0.1f32, 0.2];
        fake.push_frames(chunk2.clone());
        let ev2b = sub2
            .recv_timeout(Duration::from_secs(1))
            .expect("sub2 still receives after sub1 drops");
        assert_eq!(ev2b, WetEvent::Frames(Arc::from(chunk2)));
        assert_eq!(hub.frame_seq(), 3);

        // Dropping the last subscriber stops the stream cleanly.
        drop(sub2);
        assert_eq!(hub.subscriber_count(), 0);
        thread::sleep(Duration::from_millis(50));
        assert!(fake.stop_count() >= 1);
    }

    #[test]
    fn wet_hub_reports_port_loss_without_dry_di_fallback_and_reconnects() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        let hub =
            WetAudioHub::with_poll_interval(fake.clone(), CHUNK_FRAMES, Duration::from_millis(20));

        let sub = hub.subscribe().expect("subscribe");
        fake.simulate_port_loss("BIAS FX 2 exited");

        let ev_loss = sub
            .recv_timeout(Duration::from_secs(1))
            .expect("port loss event");
        assert_eq!(ev_loss, WetEvent::PortLost("BIAS FX 2 exited".to_string()));
        let ev_unavail = sub
            .recv_timeout(Duration::from_secs(1))
            .expect("status unavailable event");
        assert_eq!(
            ev_unavail,
            WetEvent::StatusChanged(BiasPortStatus::Unavailable)
        );
        assert_eq!(hub.bias_port_status(), BiasPortStatus::Unavailable);

        // Must never have opened a DryDiMono fallback stream.
        assert!(
            fake.opened_sources()
                .iter()
                .all(|s| matches!(s, CaptureSource::WetBiasStereo))
        );

        // Simulate BIAS FX 2 coming back online.
        fake.simulate_reconnect("BIAS FX 2_x64:out_1", "BIAS FX 2_x64:out_2");
        let ev_ready = sub
            .recv_timeout(Duration::from_secs(1))
            .expect("reconnect ready event");
        assert_eq!(
            ev_ready,
            WetEvent::StatusChanged(BiasPortStatus::Ready {
                out_1: "BIAS FX 2_x64:out_1".to_string(),
                out_2: "BIAS FX 2_x64:out_2".to_string(),
            })
        );
        assert_eq!(fake.open_capture_count(), 2);

        // Frames resume on the reopened wet stream.
        let resumed = vec![0.4f32, -0.4];
        fake.push_frames(resumed.clone());
        let ev_frames = sub
            .recv_timeout(Duration::from_secs(1))
            .expect("resumed frames");
        assert_eq!(ev_frames, WetEvent::Frames(Arc::from(resumed)));
    }

    #[test]
    fn wet_hub_rejects_subscribe_when_bias_unavailable() {
        let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
        let hub = WetAudioHub::new(fake.clone(), CHUNK_FRAMES);
        assert!(hub.subscribe().is_err());
        assert_eq!(fake.open_capture_count(), 0);
        assert_eq!(hub.subscriber_count(), 0);
    }

    #[test]
    fn fake_audio_io_captures_playback_frames() {
        let fake = FakeAudioIo::ready_bias();
        let mut pb = fake
            .open_playback(CHUNK_FRAMES, PlaybackProfile::Standard)
            .expect("open playback");
        pb.write_frames(&[0.1, -0.1, 0.2, -0.2])
            .expect("write frames");
        pb.stop();
        assert_eq!(fake.open_playback_count(), 1);
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::Standard]
        );
        assert_eq!(fake.playback_frames(), vec![0.1, -0.1, 0.2, -0.2]);
        assert!(pb.write_frames(&[0.3, 0.3]).is_err());
    }

    #[test]
    fn playback_profile_latency_and_pipe_sizing() {
        assert_eq!(PlaybackProfile::Standard.latency_arg(), "--latency=16ms");
        assert_eq!(PlaybackProfile::Standard.pipe_size_bytes(), None);
        assert_eq!(PlaybackProfile::LowLatency.latency_arg(), "--latency=10ms");
        assert_eq!(PlaybackProfile::LowLatency.pipe_size_bytes(), Some(4096));

        let fake = FakeAudioIo::ready_bias();
        let _s1 = fake
            .open_playback(CHUNK_FRAMES, PlaybackProfile::Standard)
            .expect("open standard");
        let _s2 = fake
            .open_playback(240, PlaybackProfile::LowLatency)
            .expect("open low latency");
        assert_eq!(
            fake.opened_playback_profiles(),
            vec![PlaybackProfile::Standard, PlaybackProfile::LowLatency]
        );
    }

    const TEST_MIC1: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic1__source:capture_MONO";
    const TEST_MIC2: &str = "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic2__source:capture_MONO";
    const TEST_BIAS_IN: &str = "BIAS FX 2_x64:in_1";
    const TEST_BIAS_OUT1: &str = "BIAS FX 2_x64:out_1";
    const TEST_BIAS_OUT2: &str = "BIAS FX 2_x64:out_2";

    #[test]
    fn graph_honors_valid_di_override_and_falls_back_to_scarlett() {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        let custom = "custom_interface:capture_MONO";
        fake.set_output_ports(vec![
            TEST_MIC2.to_string(),
            TEST_MIC1.to_string(),
            custom.to_string(),
        ]);

        // Valid override is honored.
        assert_eq!(
            fake.find_di_input_port(custom).expect("valid override"),
            custom
        );

        // Missing override falls back to Scarlett Mic1 capture_MONO.
        assert_eq!(
            fake.find_di_input_port("missing_port:capture_MONO")
                .expect("missing override fallback"),
            TEST_MIC1
        );

        // Empty override picks Scarlett Mic1 capture_MONO.
        assert_eq!(
            fake.find_di_input_port("").expect("empty override"),
            TEST_MIC1
        );

        // When Mic1 is absent, falls back to any Scarlett capture_MONO.
        fake.set_output_ports(vec![TEST_MIC2.to_string()]);
        assert_eq!(
            fake.find_di_input_port("").expect("scarlett fallback"),
            TEST_MIC2
        );

        // When no Scarlett or matching override exists, returns an error.
        fake.set_output_ports(vec!["other:out_1".to_string()]);
        assert!(fake.find_di_input_port("missing:cap").is_err());
    }

    #[test]
    fn graph_detects_bias_wet_stereo_ports_and_reamp_ports() {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake.set_output_ports(vec![
            TEST_MIC1.to_string(),
            TEST_BIAS_OUT1.to_string(),
            TEST_BIAS_OUT2.to_string(),
        ]);
        fake.set_input_ports(vec![TEST_BIAS_IN.to_string()]);

        assert!(!fake.has_reamp_ports());
        assert_eq!(
            fake.detect_bias_wet_ports(),
            BiasPortStatus::Ready {
                out_1: TEST_BIAS_OUT1.to_string(),
                out_2: TEST_BIAS_OUT2.to_string(),
            }
        );

        // Reamp output port suppresses BIAS wet port detection.
        fake.set_output_ports(vec![
            TEST_BIAS_OUT1.to_string(),
            TEST_BIAS_OUT2.to_string(),
            "reamp_play_99:output_MONO".to_string(),
        ]);
        assert!(fake.has_reamp_ports());
        assert_eq!(
            fake.detect_bias_wet_ports(),
            BiasPortStatus::SuppressedReamp
        );

        // Reamp input port is also detected and suppresses BIAS wet port detection.
        fake.set_output_ports(vec![TEST_BIAS_OUT1.to_string(), TEST_BIAS_OUT2.to_string()]);
        fake.set_input_ports(vec![
            TEST_BIAS_IN.to_string(),
            "reamp_rec_99:input_FL".to_string(),
        ]);
        assert!(fake.has_reamp_ports());
        assert_eq!(
            fake.detect_bias_wet_ports(),
            BiasPortStatus::SuppressedReamp
        );
    }

    #[test]
    fn graph_input_only_reamp_port_suppresses_bias_ready() {
        let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
        fake.set_output_ports(vec![TEST_BIAS_OUT1.to_string(), TEST_BIAS_OUT2.to_string()]);
        fake.set_input_ports(vec!["reamp_rec_42:input_FL".to_string()]);

        assert!(fake.has_reamp_ports());
        assert_eq!(
            fake.detect_bias_wet_ports(),
            BiasPortStatus::SuppressedReamp
        );
    }

    #[test]
    fn wet_hub_persistent_subscribe_handles_nobias_frame_seq_and_reamp_cycle() {
        let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
        let hub =
            WetAudioHub::with_poll_interval(fake.clone(), CHUNK_FRAMES, Duration::from_millis(20));

        // Persistent subscriber attaches cleanly even while BIAS FX 2 is not running.
        let sub = hub.subscribe_persistent();
        assert_eq!(hub.subscriber_count(), 1);
        assert_eq!(fake.open_capture_count(), 0);
        assert_eq!(hub.frame_seq(), 0);
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            WetEvent::StatusChanged(BiasPortStatus::Unavailable)
        );

        // BIAS FX 2 launches -> hub connects automatically.
        fake.simulate_reconnect(TEST_BIAS_OUT1, TEST_BIAS_OUT2);
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            WetEvent::StatusChanged(BiasPortStatus::Ready {
                out_1: TEST_BIAS_OUT1.to_string(),
                out_2: TEST_BIAS_OUT2.to_string(),
            })
        );
        assert_eq!(fake.open_capture_count(), 1);

        // Frames advance monotonic frame_seq by stereo frame count (len / 2).
        let chunk = vec![0.1f32, -0.1, 0.2, -0.2, 0.3, -0.3];
        fake.push_frames(chunk.clone());
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            WetEvent::Frames(Arc::from(chunk))
        );
        assert_eq!(hub.frame_seq(), 3);

        // Mid-stream re-amp pauses cleanly without emitting PortLost.
        fake.simulate_reamp_start();
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            WetEvent::StatusChanged(BiasPortStatus::SuppressedReamp)
        );
        assert_eq!(hub.bias_port_status(), BiasPortStatus::SuppressedReamp);

        // Non-persistent subscribe() is rejected during offline re-amp.
        assert!(hub.subscribe().is_err());

        // Ending re-amp resumes capture and keeps frame_seq monotonic.
        fake.simulate_reamp_end(TEST_BIAS_OUT1, TEST_BIAS_OUT2);
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            WetEvent::StatusChanged(BiasPortStatus::Ready {
                out_1: TEST_BIAS_OUT1.to_string(),
                out_2: TEST_BIAS_OUT2.to_string(),
            })
        );
        assert_eq!(fake.open_capture_count(), 2);

        let chunk2 = vec![0.4f32, -0.4, 0.5, -0.5];
        fake.push_frames(chunk2.clone());
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            WetEvent::Frames(Arc::from(chunk2))
        );
        assert_eq!(hub.frame_seq(), 5);

        // Dropping the last persistent subscriber stops the stream cleanly.
        drop(sub);
        assert_eq!(hub.subscriber_count(), 0);
        thread::sleep(Duration::from_millis(60));
        assert!(fake.stop_count() >= 2);
    }

    #[test]
    fn wet_hub_probes_bias_status_asynchronously_without_blocking() {
        struct GatedProbeAudioIo {
            status: Arc<Mutex<BiasPortStatus>>,
            probe_started: mpsc::Sender<()>,
            release_rx: Arc<Mutex<mpsc::Receiver<()>>>,
        }

        impl AudioCapture for GatedProbeAudioIo {
            fn open_capture(
                &self,
                _source: CaptureSource,
                _chunk_frames: usize,
            ) -> Result<Box<dyn CaptureStream>, String> {
                Err("unused".to_string())
            }

            fn probe_bias_ports(&self) -> BiasPortStatus {
                let _ = self.probe_started.send(());
                let _ = self.release_rx.lock().unwrap().recv();
                self.status.lock().unwrap().clone()
            }
        }

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(BiasPortStatus::Ready {
            out_1: TEST_BIAS_OUT1.to_string(),
            out_2: TEST_BIAS_OUT2.to_string(),
        }));
        let gated = Arc::new(GatedProbeAudioIo {
            status: status.clone(),
            probe_started: started_tx,
            release_rx: Arc::new(Mutex::new(release_rx)),
        });

        // Construction must not block on probe_bias_ports().
        let hub = WetAudioHub::new(gated, CHUNK_FRAMES);
        assert_eq!(hub.bias_port_status(), BiasPortStatus::Unavailable);
        started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("background probe started on construction");

        // refresh_bias_status() must return cached state immediately without blocking.
        assert_eq!(hub.refresh_bias_status(), BiasPortStatus::Unavailable);

        // Release the initial probe and wait for async status update.
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let expected_ready = BiasPortStatus::Ready {
            out_1: TEST_BIAS_OUT1.to_string(),
            out_2: TEST_BIAS_OUT2.to_string(),
        };
        while std::time::Instant::now() < deadline {
            if hub.bias_port_status() == expected_ready {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(hub.bias_port_status(), expected_ready);

        // Flip underlying status to Unavailable; refresh returns cached Ready immediately,
        // then updates asynchronously once the probe finishes.
        *status.lock().unwrap() = BiasPortStatus::Unavailable;
        assert_eq!(hub.refresh_bias_status(), expected_ready);
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            if hub.bias_port_status() == BiasPortStatus::Unavailable {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(hub.bias_port_status(), BiasPortStatus::Unavailable);
    }

    #[test]
    fn parse_pw_links_handles_both_directions() {
        let sample = format!(
            "{TEST_MIC1}\n  |-> {TEST_BIAS_IN}\nalsa_output.spk:playback_FL\n  |<- {TEST_BIAS_OUT1}\n  |<- Maple:output_FL\n"
        );
        let links = parse_pw_links(&sample);
        assert!(links.contains(&(TEST_MIC1.to_string(), TEST_BIAS_IN.to_string())));
        assert!(links.contains(&(
            TEST_BIAS_OUT1.to_string(),
            "alsa_output.spk:playback_FL".to_string()
        )));
        assert!(links.contains(&(
            "Maple:output_FL".to_string(),
            "alsa_output.spk:playback_FL".to_string()
        )));
        assert_eq!(links.len(), 3);
    }

    #[test]
    fn fake_audio_io_graph_connect_disconnect_and_list() {
        let fake = FakeAudioIo::ready_bias();
        fake.set_output_ports(vec![
            TEST_MIC1.to_string(),
            TEST_BIAS_OUT1.to_string(),
            TEST_BIAS_OUT2.to_string(),
        ]);
        fake.set_input_ports(vec![TEST_BIAS_IN.to_string()]);

        assert_eq!(fake.list_output_ports().unwrap().len(), 3);
        assert_eq!(
            fake.list_input_ports().unwrap(),
            vec![TEST_BIAS_IN.to_string()]
        );
        assert!(fake.list_links().unwrap().is_empty());

        fake.connect_link(TEST_MIC1, TEST_BIAS_IN).unwrap();
        let links = fake.list_links().unwrap();
        assert_eq!(links.len(), 1);
        assert!(links.contains(&(TEST_MIC1.to_string(), TEST_BIAS_IN.to_string())));

        fake.disconnect_link(TEST_MIC1, TEST_BIAS_IN).unwrap();
        assert!(fake.list_links().unwrap().is_empty());
    }

    #[test]
    fn dry_di_hub_shares_single_stream_and_tears_down_on_last_drop() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
        let hub = DryDiHub::with_poll_interval(
            fake.clone(),
            CHUNK_FRAMES,
            port,
            Duration::from_millis(20),
        );

        assert_eq!(fake.open_capture_count(), 0);
        assert_eq!(hub.subscriber_count(), 0);

        let sub1 = hub.subscribe().expect("first dry subscriber");
        let sub2 = hub.subscribe().expect("second dry subscriber");
        assert_eq!(fake.open_capture_count(), 1);
        assert_eq!(hub.subscriber_count(), 2);
        assert_eq!(
            fake.opened_sources(),
            vec![CaptureSource::DryDiMono {
                override_port: "Scarlett:capture_MONO".to_string(),
            }]
        );

        let chunk = vec![0.1f32, -0.2, 0.3, -0.4];
        fake.push_frames(chunk.clone());
        assert_eq!(
            sub1.recv_timeout(Duration::from_secs(1)).unwrap(),
            DryDiEvent::Frames(Arc::from(chunk.clone()))
        );
        assert_eq!(
            sub2.recv_timeout(Duration::from_secs(1)).unwrap(),
            DryDiEvent::Frames(Arc::from(chunk))
        );

        // Dropping one subscriber keeps the shared stream open.
        drop(sub1);
        assert_eq!(hub.subscriber_count(), 1);
        let chunk2 = vec![0.5f32, -0.5];
        fake.push_frames(chunk2.clone());
        assert_eq!(
            sub2.recv_timeout(Duration::from_secs(1)).unwrap(),
            DryDiEvent::Frames(Arc::from(chunk2))
        );

        // Dropping the last subscriber stops the underlying stream.
        drop(sub2);
        assert_eq!(hub.subscriber_count(), 0);
        thread::sleep(Duration::from_millis(50));
        assert!(fake.stop_count() >= 1);
    }

    #[test]
    fn dry_di_hub_persistent_handles_unavailable_and_reconnects() {
        struct FailThenOkCapture {
            fail: Arc<AtomicBool>,
            inner: Arc<FakeAudioIo>,
        }

        impl AudioCapture for FailThenOkCapture {
            fn open_capture(
                &self,
                source: CaptureSource,
                chunk_frames: usize,
            ) -> Result<Box<dyn CaptureStream>, String> {
                if self.fail.load(Ordering::Acquire) {
                    return Err("exclusive ASIO active".to_string());
                }
                self.inner.open_capture(source, chunk_frames)
            }

            fn probe_bias_ports(&self) -> BiasPortStatus {
                self.inner.probe_bias_ports()
            }
        }

        let inner = Arc::new(FakeAudioIo::ready_bias());
        let fail = Arc::new(AtomicBool::new(true));
        let cap = Arc::new(FailThenOkCapture {
            fail: fail.clone(),
            inner: inner.clone(),
        });
        let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
        let hub = DryDiHub::with_poll_interval(cap, CHUNK_FRAMES, port, Duration::from_millis(20));

        let sub = hub.subscribe_persistent();
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            DryDiEvent::Unavailable("exclusive ASIO active".to_string())
        );

        // Immediate subscribe() fails while unavailable.
        assert!(hub.subscribe().is_err());

        // Device recovers -> Reconnected + Frames.
        fail.store(false, Ordering::Release);
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            DryDiEvent::Reconnected
        );
        let chunk = vec![0.01f32, -0.01];
        inner.push_frames(chunk.clone());
        assert_eq!(
            sub.recv_timeout(Duration::from_secs(1)).unwrap(),
            DryDiEvent::Frames(Arc::from(chunk))
        );
        assert_eq!(inner.open_capture_count(), 1);
    }

    #[test]
    fn dry_di_hub_set_override_port_reopens_stream_on_new_port() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        let port = Arc::new(Mutex::new("port-a".to_string()));
        let hub = DryDiHub::with_poll_interval(
            fake.clone(),
            CHUNK_FRAMES,
            port,
            Duration::from_millis(20),
        );

        let _sub = hub.subscribe().expect("subscribe port-a");
        assert_eq!(fake.open_capture_count(), 1);

        hub.set_override_port("port-b".to_string());
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if fake.open_capture_count() >= 2 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            fake.opened_sources(),
            vec![
                CaptureSource::DryDiMono {
                    override_port: "port-a".to_string(),
                },
                CaptureSource::DryDiMono {
                    override_port: "port-b".to_string(),
                },
            ]
        );
    }

    struct GatedFailOnceCapture {
        inner: Arc<FakeAudioIo>,
        open_calls: std::sync::atomic::AtomicUsize,
        entered_tx: mpsc::Sender<()>,
        release_rx: Mutex<mpsc::Receiver<()>>,
        fail_first_only: bool,
    }

    impl AudioCapture for GatedFailOnceCapture {
        fn open_capture(
            &self,
            source: CaptureSource,
            chunk_frames: usize,
        ) -> Result<Box<dyn CaptureStream>, String> {
            let call = self.open_calls.fetch_add(1, Ordering::AcqRel);
            if call == 0 {
                let _ = self.entered_tx.send(());
                let _ = self.release_rx.lock().unwrap().recv();
                return Err("transient open failure".to_string());
            }
            if !self.fail_first_only {
                return Err("persistent open failure".to_string());
            }
            self.inner.open_capture(source, chunk_frames)
        }

        fn probe_bias_ports(&self) -> BiasPortStatus {
            self.inner.probe_bias_ports()
        }
    }

    #[test]
    fn wet_hub_concurrent_subscribe_open_failure_never_orphans_second_subscriber() {
        let inner = Arc::new(FakeAudioIo::ready_bias());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let cap = Arc::new(GatedFailOnceCapture {
            inner: inner.clone(),
            open_calls: std::sync::atomic::AtomicUsize::new(0),
            entered_tx,
            release_rx: Mutex::new(release_rx),
            fail_first_only: true,
        });
        let hub = WetAudioHub::with_poll_interval(cap, CHUNK_FRAMES, Duration::from_millis(20));

        let hub1 = hub.clone();
        let t1 = thread::spawn(move || hub1.subscribe());
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first subscribe entered open_capture");

        let hub2 = hub.clone();
        let (t2_done_tx, t2_done_rx) = mpsc::channel();
        let t2 = thread::spawn(move || {
            let res = hub2.subscribe();
            let _ = t2_done_tx.send(());
            res
        });

        // Release the first failing open_capture once the second thread has had a chance to run.
        // With serialized open_capture, t2 cannot complete before t1 releases open_lock.
        let t2_finished_early = t2_done_rx.recv_timeout(Duration::from_millis(40)).is_ok();
        release_tx.send(()).unwrap();

        let r1 = t1.join().expect("t1 joined");
        let r2 = t2.join().expect("t2 joined");

        assert!(r1.is_err(), "first subscribe should fail");
        assert!(
            !t2_finished_early,
            "second subscribe must wait for first open_capture to settle"
        );
        let sub2 = r2.expect("second subscribe should retry and succeed");
        assert_eq!(hub.subscriber_count(), 1);
        assert_eq!(inner.open_capture_count(), 1);

        let chunk = vec![0.25f32, -0.25];
        inner.push_frames(chunk.clone());
        assert_eq!(
            sub2.recv_timeout(Duration::from_secs(1))
                .expect("sub2 must receive frames from live worker"),
            WetEvent::Frames(Arc::from(chunk))
        );
    }

    const SAMPLE_WPCTL_STATUS: &str = r#"PipeWire 'pipewire-0' [1.6.12, mito@omarchy, cookie:1243357446]
 └─ Clients:
        32. WirePlumber                         [1.6.12, mito@omarchy, pid:1416]
       130. wine64-preloader                    [1.4.2, mito@omarchy, pid:1745463]

Audio
 ├─ Devices:
 │      61. Scarlett 2i2 3rd Gen                [alsa]
 │  
 ├─ Sinks:
 │  *   45. Scarlett 2i2 3rd Gen Headphones / Line 1-2 [vol: 0.95]
 │  
 ├─ Sources:
 │      44. Scarlett 2i2 3rd Gen 0              [vol: 1.00]
 │  
 ├─ Filters:
 │    - filter-chain-1424-8
 │      49. atr4750_lowcut.capture              [Stream/Input/Audio]
 │  
 └─ Streams:
       126. BIAS FX 2_x64                                               
            108. out_1           > Scarlett 2i2 USB:playback_FL	[active]
            131. in_1            < Scarlett 2i2 USB:capture_MONO	[active]
            142. out_2           > Scarlett 2i2 USB:playback_FR	[active]
       167. Maple                                            
             84. output_FR       > Scarlett 2i2 USB:playback_FR	[init]
            179. output_FL       > Scarlett 2i2 USB:playback_FL	[init]

Video
 ├─ Devices:
 └─ Streams:
       999. BIAS FX 2_x64

Settings
 └─ Default Configured Devices:
"#;

    #[test]
    fn finds_bias_stream_id_in_audio_streams_section() {
        assert_eq!(
            find_stream_id(SAMPLE_WPCTL_STATUS, BIAS_STREAM_NAME),
            Some(126)
        );
    }

    #[test]
    fn stream_id_returns_none_when_absent_or_only_in_video() {
        let video_only = r#"Audio
 ├─ Sinks:
 │  *   45. Scarlett 2i2 3rd Gen [vol: 0.95]
 └─ Streams:
       167. Maple
Video
 └─ Streams:
       999. BIAS FX 2_x64
"#;
        assert_eq!(find_stream_id(video_only, BIAS_STREAM_NAME), None);
        assert_eq!(find_stream_id(SAMPLE_WPCTL_STATUS, "BIAS FX 2"), None);
    }

    #[test]
    fn parses_stream_id_with_default_marker_and_vol_suffix() {
        let status = r#"Audio
 └─ Streams:
    *   42. BIAS FX 2_x64  [vol: 1.25]
"#;
        assert_eq!(find_stream_id(status, BIAS_STREAM_NAME), Some(42));
    }

    #[test]
    fn parses_and_clamps_wpctl_volume_and_mute_state() {
        assert_eq!(
            parse_volume("Volume: 1.00\n"),
            Some(InstrumentVolume {
                percent: 100.0,
                muted: false
            })
        );
        assert_eq!(
            parse_volume("Volume: 1.25"),
            Some(InstrumentVolume {
                percent: 125.0,
                muted: false
            })
        );
        assert_eq!(
            parse_volume("Volume: 1.50"),
            Some(InstrumentVolume {
                percent: 150.0,
                muted: false
            })
        );
        assert_eq!(
            parse_volume("Volume: 2.10"),
            Some(InstrumentVolume {
                percent: 150.0,
                muted: false
            })
        );
        assert_eq!(
            parse_volume("Volume: -0.25"),
            Some(InstrumentVolume {
                percent: 0.0,
                muted: false
            })
        );
        assert_eq!(
            parse_volume("Volume: 0.55 [MUTED]\n"),
            Some(InstrumentVolume {
                percent: 55.0,
                muted: true
            })
        );
        assert_eq!(parse_volume(""), None);
        assert_eq!(parse_volume("Node not found"), None);
        assert_eq!(parse_volume("Volume: NaN"), None);
    }

    #[test]
    fn parses_instrument_state_available_and_unavailable() {
        assert_eq!(
            parse_instrument_state(SAMPLE_WPCTL_STATUS, Some("Volume: 1.25 [MUTED]\n")),
            InstrumentAudioState::Available {
                id: 126,
                volume: InstrumentVolume {
                    percent: 125.0,
                    muted: true
                },
            }
        );
        assert_eq!(
            parse_instrument_state(SAMPLE_WPCTL_STATUS, None),
            InstrumentAudioState::Unavailable
        );
        assert_eq!(
            parse_instrument_state(SAMPLE_WPCTL_STATUS, Some("bad output")),
            InstrumentAudioState::Unavailable
        );
        assert_eq!(
            parse_instrument_state("Audio\n └─ Streams:\n", Some("Volume: 1.00")),
            InstrumentAudioState::Unavailable
        );
    }

    #[test]
    fn formats_wpctl_volume_clamped_to_150_percent() {
        assert_eq!(format_wpctl_volume(-10.0), "0.00");
        assert_eq!(format_wpctl_volume(0.0), "0.00");
        assert_eq!(format_wpctl_volume(100.0), "1.00");
        assert_eq!(format_wpctl_volume(125.0), "1.25");
        assert_eq!(format_wpctl_volume(150.0), "1.50");
        assert_eq!(format_wpctl_volume(200.0), "1.50");
        assert_eq!(format_wpctl_volume(f64::NAN), "0.00");
    }

    #[test]
    fn dry_di_hub_concurrent_subscribe_open_failure_never_orphans_second_subscriber() {
        let inner = Arc::new(FakeAudioIo::ready_bias());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let cap = Arc::new(GatedFailOnceCapture {
            inner: inner.clone(),
            open_calls: std::sync::atomic::AtomicUsize::new(0),
            entered_tx,
            release_rx: Mutex::new(release_rx),
            fail_first_only: true,
        });
        let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
        let hub = DryDiHub::with_poll_interval(cap, CHUNK_FRAMES, port, Duration::from_millis(20));

        let hub1 = hub.clone();
        let t1 = thread::spawn(move || hub1.subscribe());
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first subscribe entered open_capture");

        let hub2 = hub.clone();
        let (t2_done_tx, t2_done_rx) = mpsc::channel();
        let t2 = thread::spawn(move || {
            let res = hub2.subscribe();
            let _ = t2_done_tx.send(());
            res
        });

        let t2_finished_early = t2_done_rx.recv_timeout(Duration::from_millis(40)).is_ok();
        release_tx.send(()).unwrap();

        let r1 = t1.join().expect("t1 joined");
        let r2 = t2.join().expect("t2 joined");

        assert!(r1.is_err(), "first subscribe should fail");
        assert!(
            !t2_finished_early,
            "second subscribe must wait for first open_capture to settle"
        );
        let sub2 = r2.expect("second subscribe should retry and succeed");
        assert_eq!(hub.subscriber_count(), 1);
        assert_eq!(inner.open_capture_count(), 1);

        let chunk = vec![0.15f32, -0.15];
        inner.push_frames(chunk.clone());
        assert_eq!(
            sub2.recv_timeout(Duration::from_secs(1))
                .expect("sub2 must receive frames from live worker"),
            DryDiEvent::Frames(Arc::from(chunk))
        );
    }
}
