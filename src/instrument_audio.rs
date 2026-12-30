#![cfg_attr(all(windows, not(test)), allow(dead_code))]
#[cfg(unix)]
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

pub const BIAS_STREAM_NAME: &str = "BIAS FX 2_x64";
pub const MAX_INSTRUMENT_PCT: f64 = 150.0;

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

#[cfg(unix)]
pub fn query_bias_audio() -> InstrumentAudioState {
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

#[cfg(unix)]
pub fn set_stream_volume(id: u32, pct: f64) -> Result<(), String> {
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

#[cfg(unix)]
pub fn set_stream_mute(id: u32, muted: bool) -> Result<(), String> {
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

#[cfg(windows)]
mod win_audio_mixer {
    use super::{InstrumentAudioState, InstrumentVolume};
    use crate::bias_library::find_bias_process_id;
    use windows::Win32::Media::Audio::{
        IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
        MMDeviceEnumerator, eConsole, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::core::Interface;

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

    pub fn query_bias_audio() -> InstrumentAudioState {
        with_bias_session_volume(|pid, vol| unsafe {
            let level = vol.GetMasterVolume().map_err(|e| e.to_string())?;
            let muted = vol.GetMute().map_err(|e| e.to_string())?.as_bool();
            let percent = (level.clamp(0.0, 1.0) * 100.0).round() as f64;
            Ok(InstrumentAudioState::Available {
                id: pid,
                volume: InstrumentVolume { percent, muted },
            })
        })
        .unwrap_or(InstrumentAudioState::Unavailable)
    }

    pub fn set_stream_volume(_id: u32, pct: f64) -> Result<(), String> {
        let level = (pct / 100.0).clamp(0.0, 1.0) as f32;
        with_bias_session_volume(|_, vol| unsafe {
            vol.SetMasterVolume(level, std::ptr::null())
                .map_err(|e| e.to_string())
        })
    }

    pub fn set_stream_mute(_id: u32, muted: bool) -> Result<(), String> {
        with_bias_session_volume(|_, vol| unsafe {
            vol.SetMute(muted, std::ptr::null())
                .map_err(|e| e.to_string())
        })
    }
}

#[cfg(windows)]
pub use win_audio_mixer::{query_bias_audio, set_stream_mute, set_stream_volume};

struct PendingOps {
    refresh: bool,
    set_volume: Option<f64>,
    set_mute: Option<bool>,
    known_id: Option<u32>,
}

#[derive(Clone)]
pub struct InstrumentAudioWorker {
    inner: Arc<(Mutex<PendingOps>, Condvar)>,
}

impl InstrumentAudioWorker {
    pub fn new<F>(on_state: F) -> Self
    where
        F: Fn(InstrumentAudioState) + Send + 'static,
    {
        let inner = Arc::new((
            Mutex::new(PendingOps {
                refresh: false,
                set_volume: None,
                set_mute: None,
                known_id: None,
            }),
            Condvar::new(),
        ));
        let worker_inner = inner.clone();
        thread::spawn(move || {
            let (lock, cvar) = &*worker_inner;
            loop {
                let (mut refresh, set_vol, set_mute, mut known_id) = {
                    let mut p = lock.lock().unwrap();
                    while !p.refresh && p.set_volume.is_none() && p.set_mute.is_none() {
                        p = cvar.wait(p).unwrap();
                    }
                    let taken = (
                        p.refresh,
                        p.set_volume.take(),
                        p.set_mute.take(),
                        p.known_id,
                    );
                    p.refresh = false;
                    taken
                };

                if set_vol.is_some() || set_mute.is_some() {
                    if known_id.is_none() {
                        if let InstrumentAudioState::Available { id, .. } = query_bias_audio() {
                            known_id = Some(id);
                            lock.lock().unwrap().known_id = Some(id);
                        } else {
                            refresh = true;
                        }
                    }
                    if let Some(id) = known_id {
                        if let Some(muted) = set_mute
                            && set_stream_mute(id, muted).is_err()
                        {
                            refresh = true;
                        }
                        if let Some(pct) = set_vol
                            && set_stream_volume(id, pct).is_err()
                        {
                            refresh = true;
                        }
                    }
                }

                if refresh {
                    let st = query_bias_audio();
                    let next_id = match st {
                        InstrumentAudioState::Available { id, .. } => Some(id),
                        InstrumentAudioState::Unavailable => None,
                    };
                    lock.lock().unwrap().known_id = next_id;
                    on_state(st);
                }
            }
        });
        Self { inner }
    }

    pub fn request_refresh(&self) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().refresh = true;
        cvar.notify_one();
    }

    pub fn request_set_volume(&self, pct: f64) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().set_volume = Some(clamp_instrument_pct(pct));
        cvar.notify_one();
    }

    pub fn request_set_mute(&self, muted: bool) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().set_mute = Some(muted);
        cvar.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
