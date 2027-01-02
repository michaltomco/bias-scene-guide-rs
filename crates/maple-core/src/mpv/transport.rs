use super::clamp_speed;
use super::transpose_af_spec;
use super::worker::{MpvSpawnConfig, MpvTransport};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn format_windows_pipe_name(pid: u32, seq: u64) -> String {
    format!(r"\\.\pipe\maple-mpv-{pid}-{seq}")
}

pub(super) fn build_mpv_args(cfg: &MpvSpawnConfig, ipc_endpoint: &str, ao: &str) -> Vec<String> {
    let mut args = vec![
        "--no-video".to_string(),
        "--no-terminal".to_string(),
        "--idle=yes".to_string(),
        "--keep-open=yes".to_string(),
        format!("--ao={ao}"),
        "--audio-buffer=0.05".to_string(),
        "--audio-client-name=Maple".to_string(),
        "--audio-pitch-correction=yes".to_string(),
        format!("--speed={:.4}", clamp_speed(cfg.speed)),
        format!("--volume={:.1}", cfg.volume),
        format!("--input-ipc-server={ipc_endpoint}"),
    ];
    if cfg.muted {
        args.push("--mute=yes".to_string());
    }
    if let Some(af) = transpose_af_spec(cfg.transpose) {
        args.push(format!("--af={af}"));
    }
    args
}

#[cfg(unix)]
pub(super) struct UnixSocketMpvTransport {
    sock_path: PathBuf,
    proc: Option<Child>,
    stream: Option<BufReader<UnixStream>>,
    next_request_id: u64,
    spawn_err_logged: bool,
    startup_timeout_logged: bool,
    disconnect_logged: bool,
    #[cfg(test)]
    alive_override: Option<bool>,
}

#[cfg(unix)]
impl UnixSocketMpvTransport {
    pub(super) fn new(sock_path: PathBuf) -> Self {
        Self {
            sock_path,
            proc: None,
            stream: None,
            next_request_id: 1,
            spawn_err_logged: false,
            startup_timeout_logged: false,
            disconnect_logged: false,
            #[cfg(test)]
            alive_override: None,
        }
    }

    #[cfg(test)]
    fn with_alive_override(sock_path: PathBuf, alive: bool) -> Self {
        let mut t = Self::new(sock_path);
        t.alive_override = Some(alive);
        t
    }

    fn alloc_request_id(&mut self) -> u64 {
        let id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        id
    }

    fn ensure_connected(&mut self, timeout: Duration) -> Result<(), std::io::Error> {
        if self.stream.is_none() {
            let s = UnixStream::connect(&self.sock_path)?;
            s.set_read_timeout(Some(timeout))?;
            s.set_write_timeout(Some(timeout))?;
            self.stream = Some(BufReader::new(s));
        }
        Ok(())
    }

    fn send_once(
        &mut self,
        payload: &[u8],
        req_id: u64,
        deadline: Instant,
    ) -> Result<Option<Value>, std::io::Error> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.stream = None;
            return Ok(None);
        }
        self.ensure_connected(remaining)?;
        let reader = self.stream.as_mut().unwrap();
        reader.get_ref().set_write_timeout(Some(remaining))?;
        reader.get_mut().write_all(payload)?;
        reader.get_mut().flush()?;

        let mut line = String::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.stream = None;
                return Ok(None);
            }
            reader.get_ref().set_read_timeout(Some(remaining))?;
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "mpv IPC socket closed",
                ));
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v.get("event").is_some() {
                    continue;
                }
                if v.get("request_id").and_then(|x| x.as_u64()) == Some(req_id) {
                    return Ok(Some(v));
                }
            }
        }
    }
}

#[cfg(unix)]
impl MpvTransport for UnixSocketMpvTransport {
    fn is_alive(&mut self) -> bool {
        #[cfg(test)]
        if let Some(alive) = self.alive_override {
            return alive;
        }
        match self.proc.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn ensure_started(
        &mut self,
        cfg: &MpvSpawnConfig,
        wait_interruptible: &dyn Fn(Duration) -> bool,
    ) -> bool {
        if self.is_alive() && self.sock_path.exists() {
            return true;
        }
        self.stream = None;
        let _ = std::fs::remove_file(&self.sock_path);
        let mut cmd = Command::new("mpv");
        let ipc_str = self.sock_path.to_string_lossy();
        cmd.args(build_mpv_args(cfg, &ipc_str, "pipewire"));
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        match cmd.spawn() {
            Ok(child) => {
                self.proc = Some(child);
                self.spawn_err_logged = false;
            }
            Err(err) => {
                if !self.spawn_err_logged {
                    eprintln!("mpv: failed to spawn process: {err}");
                    self.spawn_err_logged = true;
                }
                return false;
            }
        }
        for _ in 0..40 {
            if self.sock_path.exists()
                && self
                    .send(&json!(["get_property", "mpv-version"]), 200)
                    .is_some()
            {
                self.startup_timeout_logged = false;
                return true;
            }
            if wait_interruptible(Duration::from_millis(50)) {
                return false;
            }
        }
        if !self.startup_timeout_logged {
            eprintln!(
                "mpv: timed out waiting for IPC socket at {}",
                self.sock_path.display()
            );
            self.startup_timeout_logged = true;
        }
        false
    }

    fn send(&mut self, command: &Value, timeout_ms: u64) -> Option<Value> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let req_id = self.alloc_request_id();
        let payload = format!("{}\n", json!({ "command": command, "request_id": req_id }));
        for attempt in 0..2 {
            match self.send_once(payload.as_bytes(), req_id, deadline) {
                Ok(Some(v)) => {
                    self.disconnect_logged = false;
                    return Some(v);
                }
                Ok(None) => return None,
                Err(err) => {
                    self.stream = None;
                    if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
                        return None;
                    }
                    if attempt == 0 && self.is_alive() {
                        continue;
                    }
                    if self.is_alive() && !self.disconnect_logged {
                        eprintln!("mpv: IPC disconnect on {}: {err}", self.sock_path.display());
                        self.disconnect_logged = true;
                    }
                    return None;
                }
            }
        }
        None
    }

    fn shutdown(&mut self) {
        let owned_proc = if let Some(mut child) = self.proc.take() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = self.send(&json!(["quit"]), 250);
                for _ in 0..15 {
                    if !matches!(child.try_wait(), Ok(None)) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            true
        } else {
            false
        };
        self.stream = None;
        if owned_proc {
            let _ = std::fs::remove_file(&self.sock_path);
        }
    }
}

#[cfg(windows)]
pub(super) struct NamedPipeMpvTransport {
    pipe_name: String,
    proc: Option<Child>,
    pipe: Option<BufReader<std::fs::File>>,
    next_request_id: u64,
    spawn_err_logged: bool,
    startup_timeout_logged: bool,
    disconnect_logged: bool,
}

#[cfg(windows)]
impl NamedPipeMpvTransport {
    pub(super) fn new(pipe_name: String) -> Self {
        Self {
            pipe_name,
            proc: None,
            pipe: None,
            next_request_id: 1,
            spawn_err_logged: false,
            startup_timeout_logged: false,
            disconnect_logged: false,
        }
    }

    fn alloc_request_id(&mut self) -> u64 {
        let id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        id
    }

    fn ensure_connected(&mut self) -> Result<(), std::io::Error> {
        if self.pipe.is_none() {
            let f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.pipe_name)?;
            self.pipe = Some(BufReader::new(f));
        }
        Ok(())
    }

    fn send_once(
        &mut self,
        payload: &[u8],
        req_id: u64,
        deadline: Instant,
    ) -> Result<Option<Value>, std::io::Error> {
        if Instant::now() >= deadline {
            self.pipe = None;
            return Ok(None);
        }
        self.ensure_connected()?;
        let reader = self.pipe.as_mut().unwrap();
        reader.get_mut().write_all(payload)?;
        reader.get_mut().flush()?;

        let mut line = String::new();
        loop {
            if Instant::now() >= deadline {
                self.pipe = None;
                return Ok(None);
            }
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "mpv IPC pipe closed",
                ));
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v.get("event").is_some() {
                    continue;
                }
                if v.get("request_id").and_then(|x| x.as_u64()) == Some(req_id) {
                    return Ok(Some(v));
                }
            }
        }
    }
}

#[cfg(windows)]
impl MpvTransport for NamedPipeMpvTransport {
    fn is_alive(&mut self) -> bool {
        match self.proc.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn ensure_started(
        &mut self,
        cfg: &MpvSpawnConfig,
        wait_interruptible: &dyn Fn(Duration) -> bool,
    ) -> bool {
        if self.is_alive() && self.pipe.is_some() {
            return true;
        }
        self.pipe = None;
        let mpv_bin = crate::util::resolve_bundled_tool("mpv");
        let mut cmd = Command::new(mpv_bin);
        cmd.args(build_mpv_args(cfg, &self.pipe_name, "wasapi"));
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::util::configure_background_command(&mut cmd);
        match cmd.spawn() {
            Ok(child) => {
                self.proc = Some(child);
                self.spawn_err_logged = false;
            }
            Err(err) => {
                if !self.spawn_err_logged {
                    eprintln!("mpv: failed to spawn process: {err}");
                    self.spawn_err_logged = true;
                }
                return false;
            }
        }
        for _ in 0..40 {
            if self
                .send(&json!(["get_property", "mpv-version"]), 200)
                .is_some()
            {
                self.startup_timeout_logged = false;
                return true;
            }
            if wait_interruptible(Duration::from_millis(50)) {
                return false;
            }
        }
        if !self.startup_timeout_logged {
            eprintln!("mpv: timed out waiting for IPC pipe at {}", self.pipe_name);
            self.startup_timeout_logged = true;
        }
        false
    }

    fn send(&mut self, command: &Value, timeout_ms: u64) -> Option<Value> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let req_id = self.alloc_request_id();
        let payload = format!("{}\n", json!({ "command": command, "request_id": req_id }));
        for attempt in 0..2 {
            match self.send_once(payload.as_bytes(), req_id, deadline) {
                Ok(Some(v)) => {
                    self.disconnect_logged = false;
                    return Some(v);
                }
                Ok(None) => return None,
                Err(err) => {
                    self.pipe = None;
                    if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
                        return None;
                    }
                    if attempt == 0 && self.is_alive() {
                        continue;
                    }
                    if self.is_alive() && !self.disconnect_logged {
                        eprintln!("mpv: IPC disconnect on {}: {err}", self.pipe_name);
                        self.disconnect_logged = true;
                    }
                    return None;
                }
            }
        }
        None
    }

    fn shutdown(&mut self) {
        if let Some(mut child) = self.proc.take()
            && matches!(child.try_wait(), Ok(None))
        {
            let _ = self.send(&json!(["quit"]), 250);
            for _ in 0..15 {
                if !matches!(child.try_wait(), Ok(None)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        self.pipe = None;
    }
}

#[cfg(test)]
mod arg_tests {
    use super::*;

    #[test]
    fn windows_pipe_name_and_args_match_expected_format() {
        let pipe = format_windows_pipe_name(4242, 7);
        assert_eq!(pipe, r"\\.\pipe\maple-mpv-4242-7");
        let cfg = MpvSpawnConfig {
            speed: 1.0,
            volume: 80.0,
            muted: true,
            transpose: 2,
        };
        let win_args = build_mpv_args(&cfg, &pipe, "wasapi");
        assert!(win_args.contains(&"--ao=wasapi".to_string()));
        assert!(win_args.contains(&"--mute=yes".to_string()));
        assert!(win_args.contains(&format!("--input-ipc-server={pipe}")));
        assert!(win_args.iter().any(|a| a.starts_with("--af=@transpose:")));

        let linux_args = build_mpv_args(&cfg, "/tmp/maple.sock", "pipewire");
        assert!(linux_args.contains(&"--ao=pipewire".to_string()));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn test_temp_sock(name: &str) -> (PathBuf, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("maple-mpv-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("mpv.sock");
        (dir, sock)
    }

    #[test]
    fn test_unix_transport_correlates_request_id_across_async_events() {
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (dir, sock) = test_temp_sock("transport-correlate");
        let listener = UnixListener::bind(&sock).unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();

        let srv = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept persistent connection");
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(s.try_clone().unwrap());

            // Command 1: interleave async events and a stale request_id before the real reply.
            let mut line1 = String::new();
            reader.read_line(&mut line1).unwrap();
            let req1: Value = serde_json::from_str(&line1).unwrap();
            let id1 = req1["request_id"].as_u64().expect("request_id present");
            s.write_all(b"{\"event\":\"property-change\",\"name\":\"time-pos\",\"data\":1.25}\n")
                .unwrap();
            s.write_all(b"{\"event\":\"audio-reconfig\"}\n").unwrap();
            s.write_all(
                format!(
                    "{{\"request_id\":{},\"error\":\"success\",\"data\":\"stale\"}}\n",
                    id1 + 99
                )
                .as_bytes(),
            )
            .unwrap();
            s.write_all(
                format!("{{\"request_id\":{id1},\"error\":\"success\",\"data\":\"first\"}}\n")
                    .as_bytes(),
            )
            .unwrap();

            // Command 2: must reuse the same persistent connection with a strictly larger request_id.
            let mut line2 = String::new();
            reader.read_line(&mut line2).unwrap();
            let req2: Value = serde_json::from_str(&line2).unwrap();
            let id2 = req2["request_id"].as_u64().expect("request_id present");
            assert!(id2 > id1, "expected monotonic request_id: {id2} <= {id1}");
            s.write_all(
                format!("{{\"request_id\":{id2},\"error\":\"success\",\"data\":\"second\"}}\n")
                    .as_bytes(),
            )
            .unwrap();
        });

        let mut t = UnixSocketMpvTransport::with_alive_override(sock, true);
        let r1 = t
            .send(&json!(["get_property", "mpv-version"]), 500)
            .expect("reply 1");
        assert_eq!(r1["data"], json!("first"));

        let r2 = t
            .send(&json!(["get_property", "pause"]), 500)
            .expect("reply 2");
        assert_eq!(r2["data"], json!("second"));

        assert_eq!(
            accepts.load(Ordering::SeqCst),
            1,
            "transport should reuse one persistent socket connection"
        );
        srv.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_unix_transport_reconnects_once_and_retries_on_eof() {
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (dir, sock) = test_temp_sock("transport-eof-retry");
        let listener = UnixListener::bind(&sock).unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();

        let srv = std::thread::spawn(move || {
            // Connection 1: answer cmd 1, then close to trigger EOF on cmd 2.
            let (mut s1, _) = listener.accept().expect("accept 1");
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            let mut r1 = BufReader::new(s1.try_clone().unwrap());
            let mut l1 = String::new();
            r1.read_line(&mut l1).unwrap();
            let req1: Value = serde_json::from_str(&l1).unwrap();
            let id1 = req1["request_id"].as_u64().unwrap();
            s1.write_all(
                format!("{{\"request_id\":{id1},\"error\":\"success\",\"data\":\"one\"}}\n")
                    .as_bytes(),
            )
            .unwrap();
            drop(r1);
            drop(s1);

            // Connection 2: receive retried cmd 2 and answer it, then close.
            let (mut s2, _) = listener.accept().expect("accept 2");
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            let mut r2 = BufReader::new(s2.try_clone().unwrap());
            let mut l2 = String::new();
            r2.read_line(&mut l2).unwrap();
            let req2: Value = serde_json::from_str(&l2).unwrap();
            let id2 = req2["request_id"].as_u64().unwrap();
            assert_eq!(req2["command"], json!(["get_property", "volume"]));
            s2.write_all(
                format!("{{\"request_id\":{id2},\"error\":\"success\",\"data\":55.0}}\n")
                    .as_bytes(),
            )
            .unwrap();
            drop(r2);
            drop(s2);

            // Connection 3: retry for cmd 3 also immediately EOFs; transport must stop without opening conn 4.
            let (s3, _) = listener.accept().expect("accept 3");
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            drop(s3);
        });

        let mut t = UnixSocketMpvTransport::with_alive_override(sock, true);
        let r1 = t
            .send(&json!(["get_property", "mpv-version"]), 500)
            .expect("cmd 1 reply");
        assert_eq!(r1["data"], json!("one"));

        // Cmd 2 hits EOF on conn 1, reconnects to conn 2, retries once, succeeds.
        let r2 = t
            .send(&json!(["get_property", "volume"]), 500)
            .expect("cmd 2 retried reply");
        assert_eq!(r2["data"], json!(55.0));

        // Cmd 3 hits EOF on conn 2, retries once on conn 3 which also EOFs, returns None.
        let r3 = t.send(&json!(["get_property", "mute"]), 500);
        assert!(r3.is_none(), "expected None after retry also hits EOF");

        srv.join().unwrap();
        assert_eq!(
            accepts.load(Ordering::SeqCst),
            3,
            "expected exactly 1 reconnect-and-retry per command"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_unix_transport_drops_socket_on_timeout_without_retry_and_recovers() {
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc;

        let (dir, sock) = test_temp_sock("transport-timeout-drop");
        let listener = UnixListener::bind(&sock).unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let loadfile_count = Arc::new(AtomicUsize::new(0));
        let loadfile_srv = loadfile_count.clone();
        let (done_tx, done_rx) = mpsc::channel();

        let srv = std::thread::spawn(move || {
            // Connection 1: read slow loadfile command and intentionally do not reply before timeout.
            let (s1, _) = listener.accept().expect("accept 1");
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            let mut r1 = BufReader::new(s1.try_clone().unwrap());
            let mut l1 = String::new();
            r1.read_line(&mut l1).unwrap();
            let req1: Value = serde_json::from_str(&l1).unwrap();
            if req1["command"][0] == json!("loadfile") {
                loadfile_srv.fetch_add(1, Ordering::SeqCst);
            }
            // Wait until the client has timed out and moved on to connection 2.
            let (mut s2, _) = listener.accept().expect("accept 2");
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            let mut r2 = BufReader::new(s2.try_clone().unwrap());
            let mut l2 = String::new();
            r2.read_line(&mut l2).unwrap();
            let req2: Value = serde_json::from_str(&l2).unwrap();
            let id2 = req2["request_id"].as_u64().unwrap();
            assert_eq!(req2["command"], json!(["get_property", "volume"]));
            s2.write_all(
                format!("{{\"request_id\":{id2},\"error\":\"success\",\"data\":70.0}}\n")
                    .as_bytes(),
            )
            .unwrap();
            let _ = done_rx.recv_timeout(Duration::from_secs(2));
            drop(s1);
            drop(s2);
        });

        let mut t = UnixSocketMpvTransport::with_alive_override(sock, true);
        let r1 = t.send(&json!(["loadfile", "/tmp/song.wav", "replace"]), 80);
        assert!(r1.is_none(), "expected timeout to return None");
        assert!(
            t.stream.is_none(),
            "expected stale socket to be dropped after read timeout"
        );
        assert_eq!(
            accepts.load(Ordering::SeqCst),
            1,
            "read timeout must not trigger a reconnect/retry"
        );
        assert_eq!(
            loadfile_count.load(Ordering::SeqCst),
            1,
            "slow command must not be duplicated on read timeout"
        );

        let r2 = t
            .send(&json!(["get_property", "volume"]), 500)
            .expect("subsequent command should recover on fresh socket");
        assert_eq!(r2["data"], json!(70.0));
        assert_eq!(accepts.load(Ordering::SeqCst), 2);
        let _ = done_tx.send(());
        srv.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_unix_transport_shutdown_unspawned_preserves_existing_socket() {
        let (dir, sock) = test_temp_sock("transport-shutdown-unspawned");
        std::fs::write(&sock, b"live-socket-sentinel").unwrap();
        let mut t = UnixSocketMpvTransport::new(sock.clone());
        t.shutdown();
        assert!(
            sock.exists(),
            "shutdown on unspawned transport must not unlink an existing socket"
        );
        assert_eq!(std::fs::read(&sock).unwrap(), b"live-socket-sentinel");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
