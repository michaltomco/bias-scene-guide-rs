use crate::song_catalog::{track_title, ALL_TRACK_MODES};
use crate::util::runtime_dir;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const MIN_SPEED: f64 = 0.5;
pub const MAX_SPEED: f64 = 1.5;
pub const DEFAULT_SPEED: f64 = 1.0;

pub const MIN_TRANSPOSE: i32 = -12;
pub const MAX_TRANSPOSE: i32 = 12;
pub const DEFAULT_TRANSPOSE: i32 = 0;

pub fn clamp_speed(speed: f64) -> f64 {
    if speed.is_finite() {
        speed.clamp(MIN_SPEED, MAX_SPEED)
    } else {
        DEFAULT_SPEED
    }
}

pub fn clamp_transpose(semitones: i32) -> i32 {
    semitones.clamp(MIN_TRANSPOSE, MAX_TRANSPOSE)
}

pub fn transpose_pitch_scale(semitones: i32) -> f64 {
    2.0_f64.powf(clamp_transpose(semitones) as f64 / 12.0)
}

pub fn transpose_af_spec(semitones: i32) -> Option<String> {
    let s = clamp_transpose(semitones);
    if s == DEFAULT_TRANSPOSE {
        None
    } else {
        Some(format!(
            "@transpose:rubberband=engine=finer:formant=preserved:pitch-scale={:.8}",
            transpose_pitch_scale(s)
        ))
    }
}

fn transpose_ipc_cmd(semitones: i32) -> Value {
    match transpose_af_spec(semitones) {
        Some(spec) => json!(["af", "add", spec]),
        None => json!(["af", "remove", "@transpose"]),
    }
}

struct MpvSpawnConfig {
    speed: f64,
    volume: f64,
    muted: bool,
    transpose: i32,
}

trait MpvTransport: Send {
    fn is_alive(&mut self) -> bool;
    fn ensure_started(&mut self, cfg: &MpvSpawnConfig) -> bool;
    fn send(&mut self, command: &Value, timeout_ms: u64) -> Option<Value>;
    fn shutdown(&mut self);
}

struct UnixSocketMpvTransport {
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

impl UnixSocketMpvTransport {
    fn new(sock_path: PathBuf) -> Self {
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

    fn ensure_started(&mut self, cfg: &MpvSpawnConfig) -> bool {
        if self.is_alive() && self.sock_path.exists() {
            return true;
        }
        self.stream = None;
        let _ = std::fs::remove_file(&self.sock_path);
        let mut cmd = Command::new("mpv");
        cmd.args([
            "--no-video",
            "--no-terminal",
            "--idle=yes",
            "--keep-open=yes",
            "--ao=pipewire",
            "--audio-buffer=0.05",
            "--audio-client-name=BIAS Scene Guide",
            "--audio-pitch-correction=yes",
            &format!("--speed={:.4}", clamp_speed(cfg.speed)),
            &format!("--volume={:.1}", cfg.volume),
            &format!("--input-ipc-server={}", self.sock_path.to_string_lossy()),
        ]);
        if cfg.muted {
            cmd.arg("--mute=yes");
        }
        if let Some(af) = transpose_af_spec(cfg.transpose) {
            cmd.arg(format!("--af={af}"));
        }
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
                && self.send(&json!(["get_property", "mpv-version"]), 200).is_some()
            {
                self.startup_timeout_logged = false;
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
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
        let payload = format!(
            "{}\n",
            json!({ "command": command, "request_id": req_id })
        );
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
                        eprintln!(
                            "mpv: IPC disconnect on {}: {err}",
                            self.sock_path.display()
                        );
                        self.disconnect_logged = true;
                    }
                    return None;
                }
            }
        }
        None
    }

    fn shutdown(&mut self) {
        if let Some(mut child) = self.proc.take() {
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
        }
        self.stream = None;
        let _ = std::fs::remove_file(&self.sock_path);
    }
}

struct MpvState {
    load_gen: u64,
    loaded_slug: String,
    tracks: BTreeMap<String, String>,
    mode_aid: HashMap<String, i64>,
    mode: String,
    volume: f64,
    muted: bool,
    speed: f64,
    transpose: i32,
    transpose_seq: u64,
    playing: bool,
    pause_seq: u64,
    pos: f64,
    pos_mono: Instant,
    has_pos_mono: bool,
    duration: f64,
    ready: bool,
    seek_inflight: usize,
    seek_seq: u64,
    seek_target: Option<f64>,
    seek_guard_until: Option<Instant>,
    loop_a: Option<f64>,
    loop_b: Option<f64>,
    loop_file: bool,
    shutdown: bool,
}

#[derive(Clone, Debug)]
pub struct MpvSnapshot {
    pub playing: bool,
    pub pos: f64,
    pub duration: f64,
    pub mode: String,
    pub speed: f64,
    pub pos_mono: Option<Instant>,
}

impl MpvSnapshot {
    pub fn extrapolated_pos(&self) -> f64 {
        match self.pos_mono {
            Some(m) if self.playing => {
                self.pos + m.elapsed().as_secs_f64().clamp(0.0, 0.25) * clamp_speed(self.speed)
            }
            _ => self.pos,
        }
    }
}

#[derive(Clone)]
pub struct MpvPlayer {
    transport: Arc<Mutex<UnixSocketMpvTransport>>,
    proc_alive: Arc<AtomicBool>,
    state: Arc<Mutex<MpvState>>,
    transpose_ipc_lock: Arc<Mutex<()>>,
    wake: Arc<(Mutex<bool>, Condvar)>,
}

impl MpvPlayer {
    pub fn new() -> Self {
        let sock_path = runtime_dir().join("bias-guide-mpv.sock");
        let transport = Arc::new(Mutex::new(UnixSocketMpvTransport::new(sock_path)));
        let proc_alive = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(MpvState {
            load_gen: 0,
            loaded_slug: String::new(),
            tracks: BTreeMap::new(),
            mode_aid: HashMap::from([("full".to_string(), 1)]),
            mode: "full".to_string(),
            volume: 50.0,
            muted: false,
            speed: DEFAULT_SPEED,
            transpose: DEFAULT_TRANSPOSE,
            transpose_seq: 0,
            playing: false,
            pause_seq: 0,
            pos: 0.0,
            pos_mono: Instant::now(),
            has_pos_mono: false,
            duration: 0.0,
            ready: false,
            seek_inflight: 0,
            seek_seq: 0,
            seek_target: None,
            seek_guard_until: None,
            loop_a: None,
            loop_b: None,
            loop_file: false,
            shutdown: false,
        }));
        let wake = Arc::new((Mutex::new(false), Condvar::new()));
        let p = Self {
            transport,
            proc_alive,
            state,
            transpose_ipc_lock: Arc::new(Mutex::new(())),
            wake,
        };
        let p_poll = p.clone();
        std::thread::spawn(move || p_poll.poll_loop());
        p
    }

    fn signal_poll(&self) {
        let (lk, cv) = &*self.wake;
        if let Ok(mut g) = lk.lock() {
            *g = true;
            cv.notify_all();
        }
    }

    fn wait_poll(&self, dur: Duration) {
        let (lk, cv) = &*self.wake;
        if let Ok(g) = lk.lock() {
            let (mut g, _) = cv.wait_timeout_while(g, dur, |w| !*w).unwrap();
            *g = false;
        }
    }

    fn poll_loop(&self) {
        loop {
            let (ready, playing, shutdown) = {
                let st = self.state.lock().unwrap();
                (st.ready, st.playing, st.shutdown)
            };
            if shutdown {
                return;
            }
            let wait_d = if ready && playing {
                Duration::from_millis(80)
            } else {
                Duration::from_millis(250)
            };
            self.wait_poll(wait_d);
            let (ready, shutdown) = {
                let st = self.state.lock().unwrap();
                (st.ready, st.shutdown)
            };
            if shutdown {
                return;
            }
            if ready {
                self.poll_once();
            }
        }
    }

    fn is_alive(&self) -> bool {
        self.proc_alive.load(Ordering::Acquire)
    }

    fn refresh_alive(&self) -> bool {
        let alive = self.transport.lock().unwrap().is_alive();
        self.proc_alive.store(alive, Ordering::Release);
        alive
    }

    fn ensure_proc(&self) -> bool {
        let cfg = {
            let st = self.state.lock().unwrap();
            MpvSpawnConfig {
                speed: st.speed,
                volume: st.volume,
                muted: st.muted,
                transpose: st.transpose,
            }
        };
        let ok = self.transport.lock().unwrap().ensure_started(&cfg);
        self.proc_alive.store(ok, Ordering::Release);
        ok
    }

    fn ipc(&self, command: &Value, timeout_ms: u64) -> Option<Value> {
        self.transport.lock().unwrap().send(command, timeout_ms)
    }

    pub fn snapshot(&self) -> MpvSnapshot {
        let st = self.state.lock().unwrap();
        MpvSnapshot {
            playing: st.playing,
            pos: st.pos,
            duration: st.duration,
            mode: st.mode.clone(),
            speed: clamp_speed(st.speed),
            pos_mono: if st.has_pos_mono {
                Some(st.pos_mono)
            } else {
                None
            },
        }
    }

    pub fn volume(&self) -> f64 {
        self.state.lock().unwrap().volume
    }

    pub fn muted(&self) -> bool {
        self.state.lock().unwrap().muted
    }

    pub fn speed(&self) -> f64 {
        clamp_speed(self.state.lock().unwrap().speed)
    }

    pub fn transpose(&self) -> i32 {
        clamp_transpose(self.state.lock().unwrap().transpose)
    }

    pub fn set_transpose(&self, semitones: i32) {
        let val = clamp_transpose(semitones);
        let alive = self.is_alive();
        let seq = {
            let mut st = self.state.lock().unwrap();
            if clamp_transpose(st.transpose) == val {
                return;
            }
            st.transpose = val;
            st.transpose_seq += 1;
            st.transpose_seq
        };
        if alive {
            let this = self.clone();
            std::thread::spawn(move || {
                let _ipc_guard = this.transpose_ipc_lock.lock().unwrap();
                let current = {
                    let st = this.state.lock().unwrap();
                    if st.transpose_seq != seq {
                        return;
                    }
                    clamp_transpose(st.transpose)
                };
                this.ipc(&transpose_ipc_cmd(current), 300);
            });
        }
    }

    pub fn set_speed(&self, speed: f64) {
        let val = clamp_speed(speed);
        let alive = self.is_alive();
        let changed = {
            let mut st = self.state.lock().unwrap();
            let old = clamp_speed(st.speed);
            if (old - val).abs() <= 1e-4 {
                return;
            }
            if st.playing && st.has_pos_mono {
                let dt = st.pos_mono.elapsed().as_secs_f64().clamp(0.0, 0.25);
                st.pos += dt * old;
                st.pos_mono = Instant::now();
            }
            st.speed = val;
            true
        };
        if changed && alive {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "audio-pitch-correction", true]), 300);
                this.ipc(&json!(["set_property", "speed", val]), 300);
            });
            self.signal_poll();
        }
    }

    pub fn load_song(&self, slug: &str, tracks: BTreeMap<String, String>, fallback_duration: f64) {
        let was_alive = self.is_alive();
        let (load_gen, target_vol, target_mute, should_spawn) = {
            let mut st = self.state.lock().unwrap();
            if st.loaded_slug == slug && st.tracks == tracks && was_alive {
                return;
            }
            st.load_gen += 1;
            st.loaded_slug = slug.to_string();
            st.tracks = tracks.clone();
            st.ready = false;
            st.playing = false;
            st.pause_seq += 1;
            st.pos = 0.0;
            st.pos_mono = Instant::now();
            st.has_pos_mono = true;
            st.duration = fallback_duration;
            st.seek_target = None;
            st.seek_guard_until = None;
            st.loop_a = None;
            st.loop_b = None;
            st.loop_file = false;
            st.speed = DEFAULT_SPEED;
            st.transpose = DEFAULT_TRANSPOSE;
            st.transpose_seq += 1;
            if !st.tracks.contains_key(&st.mode) {
                st.mode = if st.tracks.contains_key("full") {
                    "full".to_string()
                } else {
                    st.tracks.keys().next().cloned().unwrap_or_else(|| "full".to_string())
                };
            }
            (st.load_gen, st.volume, st.muted, !tracks.is_empty() || was_alive)
        };
        if !should_spawn {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            if !this.ensure_proc() {
                return;
            }
            if this.state.lock().unwrap().load_gen != load_gen {
                return;
            }
            this.ipc(&json!(["set_property", "pause", true]), 300);
            this.ipc(&json!(["set_property", "ab-loop-a", "no"]), 300);
            this.ipc(&json!(["set_property", "ab-loop-b", "no"]), 300);
            this.ipc(&json!(["set_property", "loop-file", "no"]), 300);
            this.ipc(&json!(["set_property", "volume", target_vol]), 300);
            this.ipc(&json!(["set_property", "mute", target_mute]), 300);
            this.ipc(&json!(["set_property", "audio-pitch-correction", true]), 300);
            this.ipc(&json!(["set_property", "speed", DEFAULT_SPEED]), 300);
            {
                let _ipc_guard = this.transpose_ipc_lock.lock().unwrap();
                let current_transpose = {
                    let st = this.state.lock().unwrap();
                    if st.load_gen != load_gen {
                        return;
                    }
                    clamp_transpose(st.transpose)
                };
                this.ipc(&transpose_ipc_cmd(current_transpose), 300);
            }
            let Some(full_path) = tracks.get("full").or_else(|| tracks.values().next()) else {
                return;
            };
            this.ipc(&json!(["loadfile", full_path, "replace"]), 1500);
            let mut dur = fallback_duration;
            for _ in 0..40 {
                if this.state.lock().unwrap().load_gen != load_gen {
                    return;
                }
                if let Some(res) = this.ipc(&json!(["get_property", "duration"]), 250) {
                    if res.get("error").and_then(|v| v.as_str()) == Some("success") {
                        if let Some(d) = res.get("data").and_then(|v| v.as_f64()) {
                            if d > 0.0 {
                                dur = d;
                                break;
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let mut aid_map = HashMap::from([("full".to_string(), 1i64)]);
            let mut next_aid = 2i64;
            for &mk in ALL_TRACK_MODES {
                if mk == "full" {
                    continue;
                }
                let Some(path) = tracks.get(mk) else {
                    continue;
                };
                if this.state.lock().unwrap().load_gen != load_gen {
                    return;
                }
                this.ipc(&json!(["audio-add", path, "auto", track_title(mk)]), 1500);
                aid_map.insert(mk.to_string(), next_aid);
                next_aid += 1;
            }
            let aid = {
                let mut st = this.state.lock().unwrap();
                if st.load_gen != load_gen {
                    return;
                }
                st.duration = dur;
                st.mode_aid = aid_map;
                if !st.mode_aid.contains_key(&st.mode) {
                    st.mode = "full".to_string();
                }
                let aid = *st.mode_aid.get(&st.mode).unwrap_or(&1);
                st.ready = true;
                st.pos_mono = Instant::now();
                st.has_pos_mono = true;
                aid
            };
            this.signal_poll();
            this.ipc(&json!(["set_property", "aid", aid]), 300);
            this.ipc(&json!(["set_property", "pause", true]), 300);
        });
    }

    pub fn set_mode(&self, mode: &str) {
        let aid = {
            let mut st = self.state.lock().unwrap();
            if !st.tracks.contains_key(mode) {
                return;
            }
            st.mode = mode.to_string();
            if st.ready {
                st.mode_aid.get(mode).copied()
            } else {
                None
            }
        };
        if let Some(a) = aid {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "aid", a]), 300);
            });
        }
    }

    pub fn toggle_play(&self) {
        let (want_play, seek_to) = {
            let mut st = self.state.lock().unwrap();
            if !st.ready {
                return;
            }
            let want = !st.playing;
            let mut seek_to = None;
            if want {
                if let (Some(a), Some(b)) = (st.loop_a, st.loop_b) {
                    if st.pos < a - 0.25 || st.pos >= b - 0.15 {
                        seek_to = Some(a);
                        st.pos = a;
                        st.pos_mono = Instant::now();
                        st.has_pos_mono = true;
                    }
                } else if st.duration > 1.0 && st.pos >= st.duration - 0.5 {
                    seek_to = Some(0.0);
                    st.pos = 0.0;
                    st.pos_mono = Instant::now();
                    st.has_pos_mono = true;
                }
            }
            if let Some(s) = seek_to {
                st.seek_target = Some(s);
                st.seek_guard_until = Some(Instant::now() + Duration::from_millis(450));
                st.seek_seq += 1;
            }
            st.playing = want;
            st.pause_seq += 1;
            (want, seek_to)
        };
        if seek_to.is_none() {
            self.signal_poll();
        }
        let this = self.clone();
        std::thread::spawn(move || {
            if let Some(s) = seek_to {
                this.ipc(&json!(["seek", s, "absolute", "exact"]), 300);
            }
            this.ipc(&json!(["set_property", "pause", !want_play]), 300);
            if seek_to.is_some() {
                this.signal_poll();
            }
        });
    }

    pub fn pause(&self) {
        let was_playing = {
            let mut st = self.state.lock().unwrap();
            if !st.ready || !st.playing {
                return;
            }
            st.playing = false;
            st.pause_seq += 1;
            true
        };
        if was_playing {
            self.signal_poll();
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "pause", true]), 300);
            });
        }
    }

    pub fn resume(&self) {
        let alive = self.is_alive();
        {
            let mut st = self.state.lock().unwrap();
            if !st.ready {
                return;
            }
            st.playing = true;
            st.pause_seq += 1;
            st.pos_mono = Instant::now();
            st.has_pos_mono = true;
        }
        if alive {
            self.signal_poll();
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "pause", false]), 300);
            });
        }
    }

    fn seek_and_set_paused(&self, sec: f64, paused: bool) {
        let (ready, seq, target) = {
            let mut st = self.state.lock().unwrap();
            let target = if st.duration > 0.0 {
                sec.clamp(0.0, (st.duration - 0.1).max(0.0))
            } else {
                sec.max(0.0)
            };
            st.pos = target;
            st.pos_mono = Instant::now();
            st.has_pos_mono = true;
            st.seek_target = Some(target);
            st.seek_guard_until = Some(Instant::now() + Duration::from_millis(450));
            st.seek_seq += 1;
            st.playing = !paused;
            st.pause_seq += 1;
            let seq = st.seek_seq;
            if st.ready {
                st.seek_inflight += 1;
            }
            (st.ready, seq, target)
        };
        if ready {
            let this = self.clone();
            std::thread::spawn(move || {
                if this.state.lock().unwrap().seek_seq == seq {
                    if paused {
                        this.ipc(&json!(["set_property", "pause", true]), 300);
                        this.ipc(&json!(["seek", target, "absolute", "exact"]), 300);
                    } else {
                        this.ipc(&json!(["seek", target, "absolute", "exact"]), 300);
                        this.ipc(&json!(["set_property", "pause", false]), 300);
                    }
                }
                {
                    let mut st = this.state.lock().unwrap();
                    st.seek_inflight = st.seek_inflight.saturating_sub(1);
                }
                this.signal_poll();
            });
        }
    }

    pub fn play_from(&self, sec: f64) {
        self.seek_and_set_paused(sec, false);
    }

    pub fn pause_at(&self, sec: f64) {
        self.seek_and_set_paused(sec, true);
    }

    pub fn set_ab_loop(&self, start: f64, end: f64, autoplay: bool, seek: bool) {
        let (ready, seq, a, b) = {
            let mut st = self.state.lock().unwrap();
            let a = start.max(0.0);
            let mut b = end;
            if st.duration > 0.0 {
                b = b.min((a + 0.1).max(st.duration - 0.15));
            }
            st.loop_a = Some(a);
            st.loop_b = Some(b);
            st.loop_file = false;
            if seek {
                st.pos = a;
                st.pos_mono = Instant::now();
                st.has_pos_mono = true;
                st.seek_target = Some(a);
                st.seek_guard_until = Some(Instant::now() + Duration::from_millis(450));
            }
            if autoplay {
                st.playing = true;
                st.pause_seq += 1;
            }
            st.seek_seq += 1;
            let seq = st.seek_seq;
            if st.ready && seek {
                st.seek_inflight += 1;
            }
            (st.ready, seq, a, b)
        };
        if !seek {
            self.signal_poll();
        }
        if ready {
            let this = self.clone();
            std::thread::spawn(move || {
                if this.state.lock().unwrap().seek_seq == seq {
                    this.ipc(&json!(["set_property", "loop-file", "no"]), 300);
                    this.ipc(&json!(["set_property", "ab-loop-a", "no"]), 300);
                    this.ipc(&json!(["set_property", "ab-loop-b", "no"]), 300);
                    if seek {
                        this.ipc(&json!(["seek", a, "absolute", "exact"]), 300);
                    }
                    this.ipc(&json!(["set_property", "ab-loop-a", a]), 300);
                    this.ipc(&json!(["set_property", "ab-loop-b", b]), 300);
                    this.ipc(&json!(["set_property", "ab-loop-count", "inf"]), 300);
                    if autoplay {
                        this.ipc(&json!(["set_property", "pause", false]), 300);
                    }
                }
                if seek {
                    {
                        let mut st = this.state.lock().unwrap();
                        st.seek_inflight = st.seek_inflight.saturating_sub(1);
                    }
                    this.signal_poll();
                }
            });
        }
    }

    pub fn clear_ab_loop(&self, keep_file_loop: bool) {
        let alive = self.is_alive();
        {
            let mut st = self.state.lock().unwrap();
            st.seek_target = None;
            st.seek_guard_until = None;
            st.loop_a = None;
            st.loop_b = None;
            st.loop_file = keep_file_loop;
        }
        if alive {
            let this = self.clone();
            let lf = if keep_file_loop { "inf" } else { "no" };
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "ab-loop-a", "no"]), 300);
                this.ipc(&json!(["set_property", "ab-loop-b", "no"]), 300);
                this.ipc(&json!(["set_property", "loop-file", lf]), 300);
            });
        }
    }

    pub fn seek(&self, sec: f64) {
        let (ready, seq, target) = {
            let mut st = self.state.lock().unwrap();
            let target = if st.duration > 0.0 {
                sec.clamp(0.0, (st.duration - 0.1).max(0.0))
            } else {
                sec.max(0.0)
            };
            st.pos = target;
            st.pos_mono = Instant::now();
            st.has_pos_mono = true;
            st.seek_target = Some(target);
            st.seek_guard_until = Some(Instant::now() + Duration::from_millis(450));
            st.seek_seq += 1;
            let seq = st.seek_seq;
            if st.ready {
                st.seek_inflight += 1;
            }
            (st.ready, seq, target)
        };
        if ready {
            let this = self.clone();
            std::thread::spawn(move || {
                if this.state.lock().unwrap().seek_seq == seq {
                    this.ipc(&json!(["seek", target, "absolute", "exact"]), 300);
                }
                {
                    let mut st = this.state.lock().unwrap();
                    st.seek_inflight = st.seek_inflight.saturating_sub(1);
                }
                this.signal_poll();
            });
        }
    }

    pub fn set_volume(&self, pct: f64) {
        let val = pct.clamp(0.0, 100.0);
        let alive = self.is_alive();
        {
            let mut st = self.state.lock().unwrap();
            st.volume = val;
        }
        if alive {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "volume", val]), 300);
            });
        }
    }

    pub fn toggle_mute(&self) -> bool {
        let alive = self.is_alive();
        let m = {
            let mut st = self.state.lock().unwrap();
            st.muted = !st.muted;
            st.muted
        };
        if alive {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "mute", m]), 300);
            });
        }
        m
    }

    pub fn set_mute(&self, muted: bool) -> bool {
        let alive = self.is_alive();
        {
            let mut st = self.state.lock().unwrap();
            st.muted = muted;
        }
        if alive {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "mute", muted]), 300);
            });
        }
        muted
    }

    fn poll_once(&self) {
        let proc_alive = self.refresh_alive();
        let (alive, seq_before, pause_seq_before) = {
            let st = self.state.lock().unwrap();
            (st.ready && proc_alive, st.seek_seq, st.pause_seq)
        };
        if !alive {
            return;
        }
        let pos_r = self.ipc(&json!(["get_property", "time-pos"]), 120);
        let t_sample = Instant::now();
        let pause_r = self.ipc(&json!(["get_property", "pause"]), 120);
        let eof_r = self.ipc(&json!(["get_property", "eof-reached"]), 120);

        let mut wrap_loop_a = None;
        {
            let mut st = self.state.lock().unwrap();
            if st.seek_inflight == 0 && st.seek_seq == seq_before {
                if let Some(ref r) = pos_r {
                    if r.get("error").and_then(|v| v.as_str()) == Some("success") {
                        if let Some(d) = r.get("data").and_then(|v| v.as_f64()) {
                            let stale = match (st.seek_guard_until, st.seek_target) {
                                (Some(until), Some(tgt)) if Instant::now() < until => {
                                    (d - tgt).abs() > 0.75
                                }
                                _ => false,
                            };
                            if !stale {
                                st.seek_guard_until = None;
                                st.seek_target = None;
                                st.pos = d;
                                st.pos_mono = t_sample;
                                st.has_pos_mono = true;
                            }
                        }
                    }
                }
            }
            if st.pause_seq == pause_seq_before {
                if let Some(ref r) = pause_r {
                    if r.get("error").and_then(|v| v.as_str()) == Some("success") {
                        if let Some(paused) = r.get("data").and_then(|v| v.as_bool()) {
                            st.playing = !paused;
                        }
                    }
                }
                if let Some(ref r) = eof_r {
                    if r.get("error").and_then(|v| v.as_str()) == Some("success")
                        && r.get("data").and_then(|v| v.as_bool()) == Some(true)
                    {
                        if let (Some(a), true) = (st.loop_a, st.playing) {
                            st.pos = a;
                            st.pos_mono = Instant::now();
                            st.has_pos_mono = true;
                            wrap_loop_a = Some(a);
                        } else {
                            st.playing = false;
                        }
                    }
                }
            }
        }
        if let Some(a) = wrap_loop_a {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["seek", a, "absolute", "exact"]), 300);
                this.ipc(&json!(["set_property", "pause", false]), 300);
            });
        }
    }

    pub fn stop_and_close(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.shutdown = true;
            st.load_gen += 1;
            st.ready = false;
            st.playing = false;
            st.pause_seq += 1;
        }
        self.signal_poll();
        self.proc_alive.store(false, Ordering::Release);
        self.transport.lock().unwrap().shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_speed_bounds_and_non_finite() {
        assert_eq!(clamp_speed(1.0), 1.0);
        assert_eq!(clamp_speed(0.2), MIN_SPEED);
        assert_eq!(clamp_speed(2.5), MAX_SPEED);
        assert_eq!(clamp_speed(f64::NAN), DEFAULT_SPEED);
        assert_eq!(clamp_speed(f64::INFINITY), DEFAULT_SPEED);
    }

    #[test]
    fn test_extrapolated_pos_scales_with_speed_and_stops_when_paused() {
        let base_mono = Instant::now() - Duration::from_millis(100);
        let mk = |playing: bool, speed: f64| MpvSnapshot {
            playing,
            pos: 10.0,
            duration: 100.0,
            mode: "full".to_string(),
            speed,
            pos_mono: Some(base_mono),
        };
        let p_paused = mk(false, 1.5).extrapolated_pos();
        assert!((p_paused - 10.0).abs() < 1e-9);

        let p_half = mk(true, 0.5).extrapolated_pos() - 10.0;
        let p_one = mk(true, 1.0).extrapolated_pos() - 10.0;
        let p_fast = mk(true, 1.5).extrapolated_pos() - 10.0;
        assert!(p_half < p_one && p_one < p_fast);
        assert!((p_half / p_one - 0.5).abs() < 0.05);
        assert!((p_fast / p_one - 1.5).abs() < 0.05);
    }

    #[test]
    fn test_clamp_transpose_bounds() {
        assert_eq!(clamp_transpose(0), DEFAULT_TRANSPOSE);
        assert_eq!(clamp_transpose(-12), MIN_TRANSPOSE);
        assert_eq!(clamp_transpose(12), MAX_TRANSPOSE);
        assert_eq!(clamp_transpose(-20), MIN_TRANSPOSE);
        assert_eq!(clamp_transpose(25), MAX_TRANSPOSE);
        assert_eq!(clamp_transpose(-3), -3);
        assert_eq!(clamp_transpose(5), 5);
    }

    #[test]
    fn test_transpose_pitch_scale_values() {
        assert_eq!(transpose_pitch_scale(-12), 0.5);
        assert_eq!(transpose_pitch_scale(0), 1.0);
        assert_eq!(transpose_pitch_scale(12), 2.0);
        assert_eq!(transpose_pitch_scale(-99), 0.5);
        assert_eq!(transpose_pitch_scale(99), 2.0);
        assert!((transpose_pitch_scale(1) - 2.0_f64.powf(1.0 / 12.0)).abs() < 1e-12);
        assert!((transpose_pitch_scale(-1) - 2.0_f64.powf(-1.0 / 12.0)).abs() < 1e-12);
        assert!((transpose_pitch_scale(7) - 2.0_f64.powf(7.0 / 12.0)).abs() < 1e-12);
    }

    #[test]
    fn test_transpose_af_spec_bypass_and_rubberband_params() {
        assert_eq!(transpose_af_spec(0), None);
        assert_eq!(
            transpose_af_spec(-1),
            Some("@transpose:rubberband=engine=finer:formant=preserved:pitch-scale=0.94387431".to_string())
        );
        assert_eq!(
            transpose_af_spec(12),
            Some("@transpose:rubberband=engine=finer:formant=preserved:pitch-scale=2.00000000".to_string())
        );
        assert_eq!(
            transpose_af_spec(-24),
            Some("@transpose:rubberband=engine=finer:formant=preserved:pitch-scale=0.50000000".to_string())
        );
    }

    #[test]
    fn test_transpose_coexists_with_speed_and_resets_on_load_song() {
        let p = MpvPlayer::new();
        assert_eq!(p.transpose(), DEFAULT_TRANSPOSE);
        assert_eq!(p.speed(), DEFAULT_SPEED);

        p.set_speed(0.75);
        p.set_transpose(-2);
        assert_eq!(p.speed(), 0.75);
        assert_eq!(p.transpose(), -2);

        p.set_speed(1.25);
        assert_eq!(p.speed(), 1.25);
        assert_eq!(p.transpose(), -2);

        p.set_transpose(30);
        assert_eq!(p.transpose(), MAX_TRANSPOSE);
        assert_eq!(p.speed(), 1.25);

        p.load_song("next-song", BTreeMap::new(), 120.0);
        assert_eq!(p.transpose(), DEFAULT_TRANSPOSE);
        assert_eq!(p.speed(), DEFAULT_SPEED);
        p.stop_and_close();
    }

    fn test_temp_sock(name: &str) -> (PathBuf, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "bias-guide-mpv-{name}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("mpv.sock");
        (dir, sock)
    }

    fn make_mock_player(sock_path: PathBuf) -> MpvPlayer {
        let p = MpvPlayer::new();
        let child = Command::new("sleep")
            .arg("10")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dummy child");
        let mut tr = p.transport.lock().unwrap();
        tr.sock_path = sock_path;
        tr.proc = Some(child);
        tr.stream = None;
        drop(tr);
        p.proc_alive.store(true, Ordering::Release);
        p
    }

    fn mock_reply(req: &Value, error: &str, data: Value) -> String {
        let mut obj = serde_json::Map::new();
        obj.insert("error".to_string(), json!(error));
        obj.insert("data".to_string(), data);
        if let Some(id) = req.get("request_id").cloned() {
            obj.insert("request_id".to_string(), id);
        }
        format!("{}\n", Value::Object(obj))
    }

    #[test]
    fn test_set_transpose_ipc_serialized_latest_wins() {
        use std::os::unix::net::UnixListener;
        use std::sync::mpsc;

        let (dir, sock) = test_temp_sock("serialize");
        let listener = UnixListener::bind(&sock).unwrap();
        let p = make_mock_player(sock.clone());

        let (first_seen_tx, first_seen_rx) = mpsc::channel();
        let (release_first_tx, release_first_rx) = mpsc::channel();
        let (zero_seen_tx, zero_seen_rx) = mpsc::channel();
        let received: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let rec_srv = received.clone();

        let srv = std::thread::spawn(move || {
            let mut idx = 0usize;
            for stream in listener.incoming() {
                let mut s = match stream {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let mut reader = BufReader::new(s.try_clone().unwrap());
                let mut quit = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let cmd = val.get("command").cloned().unwrap_or(Value::Null);
                    let is_quit = cmd == json!(["quit"]);
                    if !is_quit {
                        rec_srv.lock().unwrap().push(cmd.clone());
                    }
                    if idx == 0 {
                        let _ = first_seen_tx.send(());
                        let _ = release_first_rx.recv_timeout(Duration::from_secs(2));
                    }
                    idx += 1;
                    let resp = mock_reply(&val, "success", Value::Null);
                    let _ = s.write_all(resp.as_bytes());
                    if cmd == json!(["af", "remove", "@transpose"]) {
                        let _ = zero_seen_tx.send(());
                    }
                    if is_quit {
                        quit = true;
                        break;
                    }
                }
                if quit {
                    break;
                }
            }
        });

        // First update blocks inside the mock server.
        p.set_transpose(1);
        first_seen_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first transpose IPC should arrive");

        // Rapid burst while the first IPC call is still in flight.
        p.set_transpose(2);
        p.set_transpose(3);
        p.set_transpose(4);
        p.set_transpose(0);
        // Allow burst threads to spawn and wait behind the serialized IPC lock.
        std::thread::sleep(Duration::from_millis(50));

        // Release first IPC call; only the latest value (0) should follow.
        release_first_tx.send(()).unwrap();
        zero_seen_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("final reset IPC should arrive");
        // Give any superseded threads a chance to erroneously send stale values.
        std::thread::sleep(Duration::from_millis(50));

        p.stop_and_close();
        let _ = srv.join();
        let _ = std::fs::remove_dir_all(&dir);

        let cmds = received.lock().unwrap().clone();
        assert_eq!(
            cmds,
            vec![
                json!(["af", "add", transpose_af_spec(1).unwrap()]),
                json!(["af", "remove", "@transpose"]),
            ],
            "expected only initial +1 and final reset, got: {cmds:?}"
        );
    }

    #[test]
    fn test_load_song_does_not_clobber_newer_transpose() {
        use std::os::unix::net::UnixListener;
        use std::sync::mpsc;

        let (dir, sock) = test_temp_sock("load-clobber");
        let listener = UnixListener::bind(&sock).unwrap();
        let p = make_mock_player(sock.clone());

        let (speed_seen_tx, speed_seen_rx) = mpsc::channel();
        let (release_speed_tx, release_speed_rx) = mpsc::channel();
        let (loadfile_seen_tx, loadfile_seen_rx) = mpsc::channel();
        let af_cmds: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let af_srv = af_cmds.clone();

        let srv = std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = match stream {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let mut reader = BufReader::new(s.try_clone().unwrap());
                let mut quit = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let cmd = val.get("command").cloned().unwrap_or(Value::Null);
                    let is_quit = cmd == json!(["quit"]);
                    if cmd.get(0).and_then(|v| v.as_str()) == Some("af") {
                        af_srv.lock().unwrap().push(cmd.clone());
                    }
                    if cmd == json!(["set_property", "speed", DEFAULT_SPEED]) {
                        let _ = speed_seen_tx.send(());
                        let _ = release_speed_rx.recv_timeout(Duration::from_secs(2));
                    }
                    let resp = if cmd == json!(["get_property", "duration"]) {
                        mock_reply(&val, "success", json!(10.0))
                    } else {
                        mock_reply(&val, "success", Value::Null)
                    };
                    let _ = s.write_all(resp.as_bytes());
                    if cmd.get(0).and_then(|v| v.as_str()) == Some("loadfile") {
                        let _ = loadfile_seen_tx.send(());
                    }
                    if is_quit {
                        quit = true;
                        break;
                    }
                }
                if quit {
                    break;
                }
            }
        });

        let mut tracks = BTreeMap::new();
        tracks.insert("full".to_string(), "/tmp/fake.wav".to_string());
        p.load_song("song-a", tracks, 10.0);

        // Pause load_song right before it sends its transpose IPC command.
        speed_seen_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("load_song should send speed property");

        // User transposes to +3 while load_song is in flight.
        p.set_transpose(3);
        release_speed_tx.send(()).unwrap();

        loadfile_seen_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("load_song should proceed to loadfile");
        std::thread::sleep(Duration::from_millis(50));

        assert_eq!(p.transpose(), 3);
        p.stop_and_close();
        let _ = srv.join();
        let _ = std::fs::remove_dir_all(&dir);

        let recorded = af_cmds.lock().unwrap().clone();
        assert!(!recorded.is_empty(), "expected at least one af command");
        assert!(
            recorded.iter().all(|c| *c == json!(["af", "add", transpose_af_spec(3).unwrap()])),
            "load_song clobbered newer transpose with stale af command: {recorded:?}"
        );
    }

    #[test]
    fn test_poll_once_ignores_stale_pause_after_state_transitions() {
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;

        // Helper runs a single stale-poll scenario where the mock server holds
        // `get_property pause`, the caller performs `transition`, then the server
        // replies with `stale_pause`.
        let run_case = |name: &str,
                        initial_playing: bool,
                        stale_pause: bool,
                        expected_playing: bool,
                        transition: &dyn Fn(&MpvPlayer)| {
            let (dir, sock) = test_temp_sock(name);
            let listener = UnixListener::bind(&sock).unwrap();
            let p = make_mock_player(sock.clone());
            {
                let mut st = p.state.lock().unwrap();
                st.ready = true;
                st.playing = initial_playing;
                st.pos = 10.0;
                st.duration = 60.0;
            }

            let (pause_seen_tx, pause_seen_rx) = mpsc::channel();
            let (release_pause_tx, release_pause_rx) = mpsc::channel();
            let blocked_once = Arc::new(AtomicBool::new(false));
            let blocked_srv = blocked_once.clone();

            let srv = std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut s = match stream {
                        Ok(s) => s,
                        Err(_) => break,
                    };
                    let mut reader = BufReader::new(s.try_clone().unwrap());
                    let mut quit = false;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        let Ok(val) = serde_json::from_str::<Value>(&line) else {
                            continue;
                        };
                        let cmd = val.get("command").cloned().unwrap_or(Value::Null);
                        let is_quit = cmd == json!(["quit"]);
                        let resp = if cmd == json!(["get_property", "pause"]) {
                            if !blocked_srv.swap(true, Ordering::SeqCst) {
                                let _ = pause_seen_tx.send(());
                                let _ = release_pause_rx.recv_timeout(Duration::from_secs(2));
                                mock_reply(&val, "success", json!(stale_pause))
                            } else {
                                // Subsequent polls return the caller's latest expected state.
                                mock_reply(&val, "success", json!(!expected_playing))
                            }
                        } else if cmd == json!(["get_property", "time-pos"]) {
                            mock_reply(&val, "success", json!(10.0))
                        } else if cmd == json!(["get_property", "eof-reached"]) {
                            mock_reply(&val, "success", json!(false))
                        } else {
                            mock_reply(&val, "success", Value::Null)
                        };
                        let _ = s.write_all(resp.as_bytes());
                        if is_quit {
                            quit = true;
                            break;
                        }
                    }
                    if quit {
                        break;
                    }
                }
            });

            let p_poll = p.clone();
            let poll_th = std::thread::spawn(move || p_poll.poll_once());

            pause_seen_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("poll_once should query pause property");

            transition(&p);
            assert_eq!(
                p.snapshot().playing,
                expected_playing,
                "{name}: transition should update playing state immediately"
            );

            release_pause_tx.send(()).unwrap();
            poll_th.join().unwrap();

            let actual = p.snapshot().playing;
            p.stop_and_close();
            let _ = srv.join();
            let _ = std::fs::remove_dir_all(&dir);

            assert_eq!(
                actual, expected_playing,
                "{name}: stale pause={stale_pause} poll clobbered playing state"
            );
        };

        run_case("resume-vs-stale-pause", false, true, true, &|p| p.resume());
        run_case("pause-vs-stale-unpause", true, false, false, &|p| p.pause());
        run_case("toggle-play-vs-stale-pause", false, true, true, &|p| {
            p.toggle_play()
        });
        run_case("load-song-vs-stale-unpause", true, false, false, &|p| {
            let mut tracks = BTreeMap::new();
            tracks.insert("full".to_string(), "/tmp/fake.wav".to_string());
            p.load_song("song-b", tracks, 30.0);
        });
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
}
