use crate::song_catalog::PresetInfo;
use crate::util::{bias_lib_dir, home_dir, mtime_secs, norm, runtime_dir};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const BIAS_BG_WS: &str = "special:bias-bg";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiasWinState {
    Stopped,
    Visible,
    Hidden,
}

type IndexSig = (Option<u64>, Vec<(String, Option<u64>)>);
static INDEX_CACHE: Mutex<Option<(IndexSig, HashMap<String, Vec<PresetInfo>>)>> = Mutex::new(None);

pub fn index_presets() -> HashMap<String, Vec<PresetInfo>> {
    let lib = bias_lib_dir();
    let bank_file = lib.join("bank.json");
    let bm = mtime_secs(&bank_file);
    let Ok(raw_bytes) = fs::read_to_string(&bank_file) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<Value>(&raw_bytes) else {
        return HashMap::new();
    };
    let Some(banks) = raw.get("LiveBanks").and_then(|v| v.as_array()) else {
        return HashMap::new();
    };
    let sig_banks: Vec<(String, Option<u64>)> = banks
        .iter()
        .filter_map(|b| {
            let folder = b.get("bank_folder").and_then(|v| v.as_str())?;
            let pf = lib.join(folder).join("preset.json");
            Some((folder.to_string(), mtime_secs(&pf)))
        })
        .collect();
    let sig = (bm, sig_banks);
    if let Ok(guard) = INDEX_CACHE.lock() {
        if let Some((ref old_sig, ref map)) = *guard {
            if *old_sig == sig {
                return map.clone();
            }
        }
    }
    let mut result: HashMap<String, Vec<PresetInfo>> = HashMap::new();
    for b in banks {
        let Some(folder) = b.get("bank_folder").and_then(|v| v.as_str()) else {
            continue;
        };
        let bname = b.get("bank_name").and_then(|v| v.as_str()).unwrap_or("");
        let pf = lib.join(folder).join("preset.json");
        let Ok(ptxt) = fs::read_to_string(&pf) else {
            continue;
        };
        let Ok(pval) = serde_json::from_str::<Value>(&ptxt) else {
            continue;
        };
        let Some(presets) = pval.get("LivePresets").and_then(|v| v.as_array()) else {
            continue;
        };
        for item in presets {
            let Some(pname) = item.get("preset_name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(puuid) = item.get("preset_uuid").and_then(|v| v.as_str()) else {
                continue;
            };
            result.entry(norm(pname)).or_default().push(PresetInfo {
                name: pname.to_string(),
                uuid: puuid.to_string(),
                bank: bname.to_string(),
            });
        }
    }
    if let Ok(mut guard) = INDEX_CACHE.lock() {
        *guard = Some((sig, result.clone()));
    }
    result
}

pub fn all_presets_list() -> Vec<PresetInfo> {
    let mut seen = HashMap::new();
    for list in index_presets().into_values() {
        for p in list {
            seen.entry(p.uuid.clone()).or_insert(p);
        }
    }
    seen.into_values().collect()
}

fn hypr_json(cmd: &str) -> Option<Value> {
    if let Ok(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        let sock = runtime_dir().join("hypr").join(sig).join(".socket.sock");
        if let Ok(mut s) = UnixStream::connect(&sock) {
            let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
            let _ = s.set_write_timeout(Some(Duration::from_millis(1500)));
            if s.write_all(format!("j/{}", cmd).as_bytes()).is_ok() {
                let mut buf = Vec::new();
                if s.read_to_end(&mut buf).is_ok() {
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                        return Some(v);
                    }
                }
            }
        }
    }
    let out = Command::new("hyprctl")
        .args([cmd, "-j"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

fn hypr_dispatch(expr: &str) {
    if let Ok(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        let sock = runtime_dir().join("hypr").join(sig).join(".socket.sock");
        if let Ok(mut s) = UnixStream::connect(&sock) {
            let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
            let _ = s.set_write_timeout(Some(Duration::from_millis(1500)));
            if s.write_all(format!("dispatch {}", expr).as_bytes()).is_ok() {
                let mut buf = Vec::new();
                let _ = s.read_to_end(&mut buf);
                return;
            }
        }
    }
    let _ = Command::new("hyprctl")
        .args(["dispatch", expr])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn bias_client_rows() -> Vec<(String, String)> {
    let Some(arr) = hypr_json("clients").and_then(|v| v.as_array().cloned()) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter(|c| {
            c.get("class")
                .and_then(|v| v.as_str())
                .map(|s| s.eq_ignore_ascii_case("bias fx 2_x64.exe"))
                .unwrap_or(false)
        })
        .filter_map(|c| {
            let addr = c.get("address").and_then(|v| v.as_str())?.to_string();
            let ws_name = c
                .get("workspace")
                .and_then(|w| w.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some((addr, ws_name))
        })
        .collect()
}

pub fn query_bias_state() -> BiasWinState {
    let rows = bias_client_rows();
    if rows.is_empty() {
        return BiasWinState::Stopped;
    }
    if rows.iter().any(|(_, ws)| ws == BIAS_BG_WS || ws == "bias-bg") {
        BiasWinState::Hidden
    } else {
        BiasWinState::Visible
    }
}

pub fn is_bias_process_running() -> bool {
    Command::new("pgrep")
        .args(["-fi", r"BIAS FX 2_x64\.exe"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|st| st.success())
        .unwrap_or(false)
}

pub fn launch_bias_fx2() {
    let launcher = home_dir().join(".local/bin/bias-fx2");
    let _ = Command::new(launcher)
        .env("BIAS_NO_GUIDE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[allow(dead_code)]
pub fn launch_bias_fx2_if_stopped() -> bool {
    if query_bias_state() != BiasWinState::Stopped || is_bias_process_running() {
        return false;
    }
    launch_bias_fx2();
    true
}

pub fn hide_bias_fx2() {
    for (addr, ws) in bias_client_rows() {
        if ws != BIAS_BG_WS && ws != "bias-bg" {
            hypr_dispatch(&format!(
                r#"hl.dsp.window.move({{ workspace = "{}", follow = false, window = "address:{}" }})"#,
                BIAS_BG_WS, addr
            ));
        }
    }
}

pub fn show_bias_fx2() {
    let ws_id = hypr_json("activeworkspace")
        .and_then(|v| v.get("id").and_then(|x| x.as_i64()))
        .unwrap_or(1);
    for (addr, _) in bias_client_rows() {
        hypr_dispatch(&format!(
            r#"hl.dsp.window.move({{ workspace = "{}", follow = false, window = "address:{}" }})"#,
            ws_id, addr
        ));
    }
}

pub fn close_bias_fx2() {
    for (addr, _) in bias_client_rows() {
        hypr_dispatch(&format!(
            r#"hl.dsp.window.close({{ window = "address:{}" }})"#,
            addr
        ));
    }
}

const BIAS_WAKE_PREFIXES: &[&str] = &[
    "openwindow>>",
    "closewindow>>",
    "movewindow>>",
    "movewindowv2>>",
    "workspace>>",
    "workspacev2>>",
];

pub fn start_bias_status_watcher(on_state: impl Fn(BiasWinState) + Send + 'static) {
    let wake = Arc::new((Mutex::new(false), Condvar::new()));
    let wake_ev = wake.clone();
    std::thread::spawn(move || loop {
        if let Ok(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
            let sock = runtime_dir().join("hypr").join(sig).join(".socket2.sock");
            if let Ok(s) = UnixStream::connect(&sock) {
                let reader = BufReader::new(s);
                for line in reader.lines().map_while(Result::ok) {
                    if BIAS_WAKE_PREFIXES.iter().any(|p| line.starts_with(p)) {
                        let (lk, cv) = &*wake_ev;
                        if let Ok(mut g) = lk.lock() {
                            *g = true;
                            cv.notify_all();
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });

    std::thread::spawn(move || {
        let mut last = query_bias_state();
        on_state(last);
        loop {
            {
                let (lk, cv) = &*wake;
                if let Ok(g) = lk.lock() {
                    let (mut g, _) = cv
                        .wait_timeout_while(g, Duration::from_secs(2), |w| !*w)
                        .unwrap();
                    *g = false;
                }
            }
            let cur = query_bias_state();
            if cur != last {
                last = cur;
                on_state(cur);
            }
        }
    });
}
