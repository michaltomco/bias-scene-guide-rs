use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiasWinState {
    Stopped,
    Visible,
    Hidden,
}

#[cfg(unix)]
mod unix_impl {
    use super::BiasWinState;
    use crate::bias_library::is_bias_process_running;
    use crate::util::{home_dir, runtime_dir};
    use serde_json::Value;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    pub const BIAS_BG_WS: &str = "special:bias-bg";

    fn hypr_json(cmd: &str) -> Option<Value> {
        if let Ok(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
            let sock = runtime_dir().join("hypr").join(sig).join(".socket.sock");
            if let Ok(mut s) = UnixStream::connect(&sock) {
                let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
                let _ = s.set_write_timeout(Some(Duration::from_millis(1500)));
                if s.write_all(format!("j/{}", cmd).as_bytes()).is_ok() {
                    let mut buf = Vec::new();
                    if s.read_to_end(&mut buf).is_ok()
                        && let Ok(v) = serde_json::from_slice::<Value>(&buf)
                    {
                        return Some(v);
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
        if rows
            .iter()
            .any(|(_, ws)| ws == BIAS_BG_WS || ws == "bias-bg")
        {
            BiasWinState::Hidden
        } else {
            BiasWinState::Visible
        }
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
        std::thread::spawn(move || {
            loop {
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
            }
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
}

#[cfg(windows)]
mod win_impl {
    use super::BiasWinState;
    use crate::bias_library::{find_bias_process_id, is_bias_process_running};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        PostMessageW, SW_MINIMIZE, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE,
    };

    struct EnumCtx {
        pid: u32,
        hwnds: Vec<HWND>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
        let mut win_pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
        }
        if win_pid == ctx.pid {
            let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.unwrap_or_default();
            let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
            if owner.0.is_null() && visible {
                ctx.hwnds.push(hwnd);
            }
        }
        BOOL(1)
    }

    fn bias_hwnds() -> Vec<HWND> {
        let Some(pid) = find_bias_process_id() else {
            return Vec::new();
        };
        let mut ctx = EnumCtx {
            pid,
            hwnds: Vec::new(),
        };
        let ptr = &mut ctx as *mut EnumCtx as isize;
        unsafe {
            let _ = EnumWindows(Some(enum_proc), LPARAM(ptr));
        }
        ctx.hwnds
    }

    pub fn query_bias_state() -> BiasWinState {
        let hwnds = bias_hwnds();
        if hwnds.is_empty() {
            return if is_bias_process_running() {
                BiasWinState::Hidden
            } else {
                BiasWinState::Stopped
            };
        }
        if hwnds.iter().all(|&h| unsafe { IsIconic(h) }.as_bool()) {
            BiasWinState::Hidden
        } else {
            BiasWinState::Visible
        }
    }

    fn resolve_bias_exe() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("MAPLE_BIAS_EXE").filter(|v| !v.is_empty()) {
            let path = PathBuf::from(p);
            if path.is_file() {
                return Some(path);
            }
        }
        let candidates = [
            r"C:\Program Files\BIAS FX 2 Application (64bit)\BIAS FX 2_x64.exe",
            r"C:\Program Files (x86)\BIAS FX 2 Application (64bit)\BIAS FX 2_x64.exe",
            r"C:\Program Files\PositiveGrid\BIAS FX 2\BIAS FX 2_x64.exe",
        ];
        for c in candidates {
            let p = PathBuf::from(c);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    pub fn launch_bias_fx2() {
        let Some(exe) = resolve_bias_exe() else {
            eprintln!("[bias-win] BIAS FX 2 executable not found");
            return;
        };
        let _ = Command::new(exe)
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
        for hwnd in bias_hwnds() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
    }

    pub fn show_bias_fx2() {
        for hwnd in bias_hwnds() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn close_bias_fx2() {
        for hwnd in bias_hwnds() {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn start_bias_status_watcher(on_state: impl Fn(BiasWinState) + Send + 'static) {
        std::thread::spawn(move || {
            let mut last = query_bias_state();
            on_state(last);
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let cur = query_bias_state();
                if cur != last {
                    last = cur;
                    on_state(cur);
                }
            }
        });
    }
}

#[cfg(unix)]
#[allow(unused_imports)]
pub use unix_impl::launch_bias_fx2_if_stopped;
#[cfg(unix)]
pub use unix_impl::{
    close_bias_fx2, hide_bias_fx2, launch_bias_fx2, query_bias_state, show_bias_fx2,
    start_bias_status_watcher,
};

#[cfg(windows)]
#[allow(unused_imports)]
pub use win_impl::launch_bias_fx2_if_stopped;
#[cfg(windows)]
pub use win_impl::{
    close_bias_fx2, hide_bias_fx2, launch_bias_fx2, query_bias_state, show_bias_fx2,
    start_bias_status_watcher,
};

#[allow(dead_code)]
fn _keep_duration_used(_: Duration) {}
