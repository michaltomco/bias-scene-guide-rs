//! Proactive Linux Focusrite Scarlett ALSA `INST`/`AIR` hardware control.
//!
//! Strictly NEVER reads or modifies `48V` phantom power (`Phantom Power`),
//! `Direct Monitor`, or analog gain knobs. On Windows or non-Focusrite devices,
//! acts as a silent no-op.

use crate::instrument_detection::FocusriteAlsaState;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusriteSnapshot {
    pub state: Option<FocusriteAlsaState>,
    pub last_error: Option<String>,
}

pub trait FocusriteControl: Send + Sync {
    fn read_state(&self, channel: u8) -> Result<Option<FocusriteAlsaState>, String>;
    fn enable_inst_and_air(&self, channel: u8) -> Result<Option<FocusriteAlsaState>, String>;
}

/// Resolve the Scarlett input channel number (`1`, `2`, ...) from a PipeWire DI port name.
pub fn resolve_focusrite_channel(di_port: &str) -> u8 {
    let lower = di_port.to_ascii_lowercase();
    if lower.contains("mic2") || lower.contains("line_in_2") || lower.contains("capture_aux1") {
        return 2;
    }
    if lower.contains("mic3") || lower.contains("line_in_3") || lower.contains("capture_aux2") {
        return 3;
    }
    if lower.contains("mic4") || lower.contains("line_in_4") || lower.contains("capture_aux3") {
        return 4;
    }
    1
}

/// Extract the ALSA card index for a Focusrite Scarlett capture interface from `arecord -l`.
#[cfg(any(unix, test))]
pub fn parse_arecord_scarlett_card(stdout: &str) -> Option<u32> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("card ") else {
            continue;
        };
        let lower = trimmed.to_ascii_lowercase();
        if !lower.contains("scarlett") && !lower.contains("focusrite") {
            continue;
        }
        let num_str = rest.split(':').next()?.trim();
        if let Ok(card) = num_str.parse::<u32>() {
            return Some(card);
        }
    }
    None
}

/// Parse `amixer -c <card> scontents` output for `Line In <channel> Level` (`Inst`/`Line`)
/// and `Line In <channel> Air` (`on`/`off`). Ignores all phantom power controls.
#[cfg(any(unix, test))]
pub fn parse_amixer_scontents(stdout: &str, channel: u8) -> Option<FocusriteAlsaState> {
    let level_hdr = format!("Simple mixer control 'Line In {channel} Level'");
    let air_hdr = format!("Simple mixer control 'Line In {channel} Air'");

    let mut in_level = false;
    let mut in_air = false;
    let mut inst: Option<bool> = None;
    let mut air: Option<bool> = None;

    for line in stdout.lines() {
        if line.starts_with("Simple mixer control ") {
            in_level = line.starts_with(&level_hdr);
            in_air = line.starts_with(&air_hdr);
            continue;
        }
        let trimmed = line.trim();
        if in_level && let Some(rest) = trimmed.strip_prefix("Item0:") {
            let val = rest.trim().trim_matches('\'').to_ascii_lowercase();
            inst = Some(val == "inst");
        }
        if in_air && trimmed.starts_with("Mono:") {
            let lower = trimmed.to_ascii_lowercase();
            if lower.contains("[on]") {
                air = Some(true);
            } else if lower.contains("[off]") {
                air = Some(false);
            }
        }
    }

    match (inst, air) {
        (Some(inst), Some(air)) => Some(FocusriteAlsaState { channel, inst, air }),
        _ => None,
    }
}

/// Compare the calibrated ALSA `INST`/`AIR` snapshot with the live hardware state.
pub fn check_alsa_mismatch(
    expected: Option<&FocusriteAlsaState>,
    live: Option<&FocusriteAlsaState>,
) -> Option<String> {
    let (exp, cur) = (expected?, live?);
    if exp.channel != cur.channel {
        return None;
    }
    let mut diffs = Vec::new();
    if exp.inst != cur.inst {
        diffs.push(format!(
            "INST is {} (calibrated {})",
            if cur.inst { "on" } else { "off" },
            if exp.inst { "on" } else { "off" }
        ));
    }
    if exp.air != cur.air {
        diffs.push(format!(
            "AIR is {} (calibrated {})",
            if cur.air { "on" } else { "off" },
            if exp.air { "on" } else { "off" }
        ));
    }
    if diffs.is_empty() {
        None
    } else {
        Some(diffs.join(", "))
    }
}

#[derive(Clone, Default)]
pub struct SystemFocusriteControl;

impl SystemFocusriteControl {
    pub fn new() -> Self {
        Self
    }

    #[cfg(unix)]
    fn find_scarlett_card() -> Result<Option<u32>, String> {
        use std::process::Command;
        let out = Command::new("arecord")
            .arg("-l")
            .output()
            .map_err(|e| format!("failed to run arecord -l: {e}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        Ok(parse_arecord_scarlett_card(&stdout))
    }

    #[cfg(unix)]
    fn read_card_state(card: u32, channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
        use std::process::Command;
        let out = Command::new("amixer")
            .args(["-c", &card.to_string(), "scontents"])
            .output()
            .map_err(|e| format!("failed to run amixer scontents: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        Ok(parse_amixer_scontents(&stdout, channel))
    }
}

impl FocusriteControl for SystemFocusriteControl {
    fn read_state(&self, channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
        #[cfg(unix)]
        {
            let Some(card) = Self::find_scarlett_card()? else {
                return Ok(None);
            };
            Self::read_card_state(card, channel)
        }
        #[cfg(not(unix))]
        {
            let _ = channel;
            Ok(None)
        }
    }

    fn enable_inst_and_air(&self, channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
        #[cfg(unix)]
        {
            use std::process::Command;
            let Some(card) = Self::find_scarlett_card()? else {
                return Ok(None);
            };
            let card_s = card.to_string();
            let level_ctrl = format!("Line In {channel} Level");
            let air_ctrl = format!("Line In {channel} Air");

            // Never touch Phantom Power (48V).
            let mut errors = Vec::new();
            let level_out = Command::new("amixer")
                .args(["-c", &card_s, "sset", &level_ctrl, "Inst"])
                .output()
                .map_err(|e| format!("failed to set {level_ctrl}: {e}"))?;
            if !level_out.status.success() {
                let err = String::from_utf8_lossy(&level_out.stderr)
                    .trim()
                    .to_string();
                let msg = format!("failed to enable {level_ctrl}: {err}");
                eprintln!("[focusrite] {msg}");
                errors.push(msg);
            }

            let air_out = Command::new("amixer")
                .args(["-c", &card_s, "sset", &air_ctrl, "on"])
                .output()
                .map_err(|e| format!("failed to set {air_ctrl}: {e}"))?;
            if !air_out.status.success() {
                let err = String::from_utf8_lossy(&air_out.stderr).trim().to_string();
                let msg = format!("failed to enable {air_ctrl}: {err}");
                eprintln!("[focusrite] {msg}");
                errors.push(msg);
            }

            if !errors.is_empty() {
                return Err(errors.join("; "));
            }

            Self::read_card_state(card, channel)
        }
        #[cfg(not(unix))]
        {
            let _ = channel;
            Ok(None)
        }
    }
}

enum FocusriteOp {
    Refresh { channel: u8 },
    Enforce { channel: u8 },
}

#[derive(Clone)]
pub struct FocusriteWorker {
    inner: Arc<(Mutex<Vec<FocusriteOp>>, Condvar)>,
}

impl FocusriteWorker {
    pub fn new<F>(on_snapshot: F) -> Self
    where
        F: Fn(FocusriteSnapshot) + Send + 'static,
    {
        Self::with_adapter(Arc::new(SystemFocusriteControl::new()), on_snapshot)
    }

    pub fn with_adapter<F>(adapter: Arc<dyn FocusriteControl>, on_snapshot: F) -> Self
    where
        F: Fn(FocusriteSnapshot) + Send + 'static,
    {
        let inner = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let worker_inner = inner.clone();
        thread::spawn(move || {
            let (lock, cvar) = &*worker_inner;
            loop {
                let ops = {
                    let mut q = lock.lock().unwrap();
                    while q.is_empty() {
                        q = cvar.wait(q).unwrap();
                    }
                    std::mem::take(&mut *q)
                };

                for op in ops {
                    let res = match op {
                        FocusriteOp::Refresh { channel } => adapter.read_state(channel),
                        FocusriteOp::Enforce { channel } => adapter.enable_inst_and_air(channel),
                    };
                    let snap = match res {
                        Ok(state) => FocusriteSnapshot {
                            state,
                            last_error: None,
                        },
                        Err(err) => FocusriteSnapshot {
                            state: None,
                            last_error: Some(err),
                        },
                    };
                    on_snapshot(snap);
                }
            }
        });
        Self { inner }
    }

    pub fn request_refresh(&self, channel: u8) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().push(FocusriteOp::Refresh { channel });
        cvar.notify_one();
    }

    pub fn request_enforce(&self, channel: u8) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().push(FocusriteOp::Enforce { channel });
        cvar.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    const SAMPLE_ARECORD: &str = r#"**** List of CAPTURE Hardware Devices ****
card 1: Generic [HD-Audio Generic], device 0: ALCS1200A Analog [ALCS1200A Analog]
  Subdevices: 1/1
card 3: USB [Scarlett 2i2 USB], device 0: USB Audio [USB Audio]
  Subdevices: 0/1
"#;

    const SAMPLE_AMIXER: &str = r#"Simple mixer control 'Line In 1 Air',0
  Capabilities: cswitch cswitch-joined
  Capture channels: Mono
  Mono: Capture [on]
Simple mixer control 'Line In 1 Level',0
  Capabilities: cenum
  Items: 'Line' 'Inst'
  Item0: 'Inst'
Simple mixer control 'Line In 1-2 Phantom Power',0
  Capabilities: cswitch cswitch-joined
  Capture channels: Mono
  Mono: Capture [off]
Simple mixer control 'Line In 2 Air',0
  Capabilities: cswitch cswitch-joined
  Capture channels: Mono
  Mono: Capture [off]
Simple mixer control 'Line In 2 Level',0
  Capabilities: cenum
  Items: 'Line' 'Inst'
  Item0: 'Line'
"#;

    #[test]
    fn parses_scarlett_card_and_alsa_controls_without_touching_phantom() {
        assert_eq!(parse_arecord_scarlett_card(SAMPLE_ARECORD), Some(3));
        assert_eq!(
            parse_arecord_scarlett_card("card 0: Intel [HDA Intel]"),
            None
        );

        assert_eq!(
            parse_amixer_scontents(SAMPLE_AMIXER, 1),
            Some(FocusriteAlsaState {
                channel: 1,
                inst: true,
                air: true,
            })
        );
        assert_eq!(
            parse_amixer_scontents(SAMPLE_AMIXER, 2),
            Some(FocusriteAlsaState {
                channel: 2,
                inst: false,
                air: false,
            })
        );
        assert_eq!(resolve_focusrite_channel(""), 1);
        assert_eq!(
            resolve_focusrite_channel(
                "alsa_input.usb-Focusrite_Scarlett_2i2.HiFi__Mic2__source:capture_MONO"
            ),
            2
        );
    }

    #[test]
    fn mismatch_reports_inst_and_air_drift() {
        let exp = FocusriteAlsaState {
            channel: 1,
            inst: true,
            air: true,
        };
        let same = exp.clone();
        assert_eq!(check_alsa_mismatch(Some(&exp), Some(&same)), None);

        let drifted = FocusriteAlsaState {
            channel: 1,
            inst: false,
            air: true,
        };
        let msg = check_alsa_mismatch(Some(&exp), Some(&drifted)).expect("mismatch expected");
        assert!(msg.contains("INST is off (calibrated on)"));

        // Non-Focusrite (None) produces no mismatch.
        assert_eq!(check_alsa_mismatch(Some(&exp), None), None);
    }

    #[test]
    fn worker_enforces_and_refreshes_via_injectable_adapter() {
        struct FakeFocusrite {
            state: Mutex<FocusriteAlsaState>,
            enforce_calls: Mutex<Vec<u8>>,
        }

        impl FocusriteControl for FakeFocusrite {
            fn read_state(&self, channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
                let mut s = self.state.lock().unwrap().clone();
                s.channel = channel;
                Ok(Some(s))
            }

            fn enable_inst_and_air(
                &self,
                channel: u8,
            ) -> Result<Option<FocusriteAlsaState>, String> {
                self.enforce_calls.lock().unwrap().push(channel);
                let mut s = self.state.lock().unwrap();
                s.channel = channel;
                s.inst = true;
                s.air = true;
                Ok(Some(s.clone()))
            }
        }

        let fake = Arc::new(FakeFocusrite {
            state: Mutex::new(FocusriteAlsaState {
                channel: 1,
                inst: false,
                air: false,
            }),
            enforce_calls: Mutex::new(Vec::new()),
        });
        let (tx, rx) = mpsc::channel();
        let worker = FocusriteWorker::with_adapter(fake.clone(), move |snap| {
            let _ = tx.send(snap);
        });

        worker.request_refresh(1);
        let s1 = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            s1.state,
            Some(FocusriteAlsaState {
                channel: 1,
                inst: false,
                air: false,
            })
        );

        worker.request_enforce(1);
        let s2 = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            s2.state,
            Some(FocusriteAlsaState {
                channel: 1,
                inst: true,
                air: true,
            })
        );
        assert_eq!(*fake.enforce_calls.lock().unwrap(), vec![1]);
    }
}
