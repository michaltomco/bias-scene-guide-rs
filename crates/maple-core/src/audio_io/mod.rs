// Shared audio I/O seam consumed by TunerEngine now and by Practice Recording / Recall Buffer next.
#![allow(dead_code)]

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;

mod fake;
mod hub;
mod pipewire;
#[cfg(windows)]
pub mod win_audio;

pub use fake::FakeAudioIo;
pub use hub::{DryDiEvent, DryDiHub, DryDiSubscription, WetAudioHub, WetEvent, WetSubscription};
pub use pipewire::PipeWireAudioIo;

#[cfg(unix)]
pub type PlatformAudioIo = PipeWireAudioIo;

#[cfg(windows)]
pub type PlatformAudioIo = win_audio::WindowsAudioIo;

#[cfg(test)]
mod tests;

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
