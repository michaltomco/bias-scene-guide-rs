use crate::song_catalog::{track_title, ALL_TRACK_MODES};
use crate::util::runtime_dir;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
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
    fn ensure_started(
        &mut self,
        cfg: &MpvSpawnConfig,
        wait_interruptible: &dyn Fn(Duration) -> bool,
    ) -> bool;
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

const POST_SEEK_GUARD_MS: u64 = 450;
const POST_SEEK_STALE_TOLERANCE_SEC: f64 = 0.75;
const POLL_INTERVAL_PLAYING_MS: u64 = 80;
const POLL_INTERVAL_PAUSED_MS: u64 = 250;

struct PendingLoad {
    load_gen: u64,
    tracks: BTreeMap<String, String>,
    fallback_duration: f64,
}

#[derive(Clone, Debug, PartialEq)]
enum TransportAction {
    SetAbLoop {
        a: f64,
        b: f64,
        autoplay: bool,
        seek: bool,
    },
    ClearAbLoop {
        keep_file_loop: bool,
    },
    Seek {
        target: f64,
    },
    SeekAndSetPaused {
        target: f64,
        paused: bool,
    },
    SetPaused {
        paused: bool,
    },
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
    playing: bool,
    pos: f64,
    pos_mono: Instant,
    has_pos_mono: bool,
    duration: f64,
    alive: bool,
    ready: bool,
    loading: bool,
    seek_target: Option<f64>,
    seek_guard_until: Option<Instant>,
    loop_a: Option<f64>,
    loop_b: Option<f64>,
    loop_file: bool,

    dirty_volume: bool,
    dirty_mute: bool,
    dirty_speed: bool,
    dirty_transpose: bool,
    dirty_mode: bool,

    pending_load: Option<PendingLoad>,
    actions: VecDeque<TransportAction>,

    worker_busy: bool,
    force_poll: bool,
    poll_seq: u64,
    crash_logged: bool,
    shutdown: bool,
}

impl MpvState {
    fn record_seek(&mut self, sec: f64) -> f64 {
        let target = if self.duration > 0.0 {
            sec.clamp(0.0, (self.duration - 0.1).max(0.0))
        } else {
            sec.max(0.0)
        };
        self.pos = target;
        self.pos_mono = Instant::now();
        self.has_pos_mono = true;
        self.seek_target = Some(target);
        self.seek_guard_until = Some(Instant::now() + Duration::from_millis(POST_SEEK_GUARD_MS));
        target
    }
}

fn has_runnable_dirty(st: &MpvState) -> bool {
    (st.alive && (st.dirty_volume || st.dirty_mute || st.dirty_speed || st.dirty_transpose))
        || (st.ready && st.dirty_mode)
}

fn has_runnable_actions(st: &MpvState) -> bool {
    st.ready && !st.actions.is_empty()
}

fn push_action(actions: &mut VecDeque<TransportAction>, next: TransportAction) {
    match (&next, actions.back_mut()) {
        (
            TransportAction::SetAbLoop {
                a,
                b,
                autoplay,
                seek,
            },
            Some(TransportAction::SetAbLoop {
                a: prev_a,
                b: prev_b,
                autoplay: prev_autoplay,
                seek: prev_seek,
            }),
        ) => {
            *prev_a = *a;
            *prev_b = *b;
            *prev_autoplay = *prev_autoplay || *autoplay;
            *prev_seek = *prev_seek || *seek;
        }
        (
            TransportAction::ClearAbLoop { .. },
            Some(back @ TransportAction::ClearAbLoop { .. }),
        )
        | (
            TransportAction::ClearAbLoop { .. },
            Some(back @ TransportAction::SetAbLoop { .. }),
        ) => {
            *back = next;
        }
        (TransportAction::Seek { .. }, Some(back @ TransportAction::Seek { .. })) => {
            *back = next;
        }
        (
            TransportAction::SeekAndSetPaused { .. },
            Some(back @ TransportAction::SeekAndSetPaused { .. }),
        ) => {
            *back = next;
        }
        (TransportAction::SetPaused { .. }, Some(back @ TransportAction::SetPaused { .. })) => {
            *back = next;
        }
        _ => {
            actions.push_back(next);
        }
    }
}

struct SharedMpv {
    state: Mutex<MpvState>,
    cvar: Condvar,
}

struct MpvInner {
    shared: Arc<SharedMpv>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl MpvInner {
    fn shutdown_and_join(&self) {
        {
            let mut st = self.shared.state.lock().unwrap();
            st.shutdown = true;
            st.load_gen += 1;
            st.ready = false;
            st.playing = false;
            st.loading = false;
            st.pending_load = None;
            st.actions.clear();
            st.dirty_volume = false;
            st.dirty_mute = false;
            st.dirty_speed = false;
            st.dirty_transpose = false;
            st.dirty_mode = false;
            st.force_poll = false;
            self.shared.cvar.notify_all();
        }
        let handle = self.worker.lock().unwrap().take();
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}

impl Drop for MpvInner {
    fn drop(&mut self) {
        self.shutdown_and_join();
    }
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
    inner: Arc<MpvInner>,
}

impl MpvPlayer {
    pub fn new() -> Self {
        let sock_path = runtime_dir().join("bias-guide-mpv.sock");
        Self::with_transport(Box::new(UnixSocketMpvTransport::new(sock_path)))
    }

    fn with_transport(mut transport: Box<dyn MpvTransport>) -> Self {
        let shared = Arc::new(SharedMpv {
            state: Mutex::new(MpvState {
                load_gen: 0,
                loaded_slug: String::new(),
                tracks: BTreeMap::new(),
                mode_aid: HashMap::from([("full".to_string(), 1)]),
                mode: "full".to_string(),
                volume: 50.0,
                muted: false,
                speed: DEFAULT_SPEED,
                transpose: DEFAULT_TRANSPOSE,
                playing: false,
                pos: 0.0,
                pos_mono: Instant::now(),
                has_pos_mono: false,
                duration: 0.0,
                alive: false,
                ready: false,
                loading: false,
                seek_target: None,
                seek_guard_until: None,
                loop_a: None,
                loop_b: None,
                loop_file: false,
                dirty_volume: false,
                dirty_mute: false,
                dirty_speed: false,
                dirty_transpose: false,
                dirty_mode: false,
                pending_load: None,
                actions: VecDeque::new(),
                worker_busy: false,
                force_poll: false,
                poll_seq: 0,
                crash_logged: false,
                shutdown: false,
            }),
            cvar: Condvar::new(),
        });

        let sh_worker = shared.clone();
        let handle = std::thread::spawn(move || {
            worker_loop(sh_worker, transport.as_mut());
        });

        Self {
            inner: Arc::new(MpvInner {
                shared,
                worker: Mutex::new(Some(handle)),
            }),
        }
    }

    #[cfg(test)]
    fn flush(&self) {
        let mut st = self.inner.shared.state.lock().unwrap();
        while !st.shutdown
            && (st.worker_busy
                || st.pending_load.is_some()
                || has_runnable_dirty(&st)
                || has_runnable_actions(&st)
                || st.force_poll)
        {
            st = self.inner.shared.cvar.wait(st).unwrap();
        }
    }

    #[cfg(test)]
    fn trigger_poll(&self) {
        let mut st = self.inner.shared.state.lock().unwrap();
        if st.shutdown || !st.ready {
            return;
        }
        let target_seq = st.poll_seq.wrapping_add(1);
        st.force_poll = true;
        self.inner.shared.cvar.notify_all();
        while !st.shutdown && st.ready && st.poll_seq < target_seq {
            st = self.inner.shared.cvar.wait(st).unwrap();
        }
    }

    pub fn snapshot(&self) -> MpvSnapshot {
        let st = self.inner.shared.state.lock().unwrap();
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
        self.inner.shared.state.lock().unwrap().volume
    }

    pub fn muted(&self) -> bool {
        self.inner.shared.state.lock().unwrap().muted
    }

    pub fn speed(&self) -> f64 {
        clamp_speed(self.inner.shared.state.lock().unwrap().speed)
    }

    pub fn transpose(&self) -> i32 {
        clamp_transpose(self.inner.shared.state.lock().unwrap().transpose)
    }

    pub fn set_transpose(&self, semitones: i32) {
        let val = clamp_transpose(semitones);
        let mut st = self.inner.shared.state.lock().unwrap();
        if clamp_transpose(st.transpose) == val {
            return;
        }
        st.transpose = val;
        if st.alive || st.loading {
            st.dirty_transpose = true;
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn set_speed(&self, speed: f64) {
        let val = clamp_speed(speed);
        let mut st = self.inner.shared.state.lock().unwrap();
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
        if st.alive || st.loading {
            st.dirty_speed = true;
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn load_song(&self, slug: &str, tracks: BTreeMap<String, String>, fallback_duration: f64) {
        let mut st = self.inner.shared.state.lock().unwrap();
        if st.loaded_slug == slug && st.tracks == tracks && st.alive {
            return;
        }
        st.load_gen += 1;
        let load_gen = st.load_gen;
        st.loaded_slug = slug.to_string();
        st.tracks = tracks.clone();
        st.ready = false;
        st.playing = false;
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
        st.dirty_speed = false;
        st.dirty_transpose = false;
        st.dirty_mode = false;
        st.actions.clear();
        if !st.tracks.contains_key(&st.mode) {
            st.mode = if st.tracks.contains_key("full") {
                "full".to_string()
            } else {
                st.tracks
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| "full".to_string())
            };
        }
        if tracks.is_empty() && !st.alive {
            st.pending_load = None;
            st.loading = false;
            return;
        }
        st.loading = !tracks.is_empty();
        st.pending_load = Some(PendingLoad {
            load_gen,
            tracks,
            fallback_duration,
        });
        self.inner.shared.cvar.notify_all();
    }

    pub fn set_mode(&self, mode: &str) {
        let mut st = self.inner.shared.state.lock().unwrap();
        if !st.tracks.contains_key(mode) {
            return;
        }
        st.mode = mode.to_string();
        if st.ready || st.loading {
            st.dirty_mode = true;
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn toggle_play(&self) {
        let mut st = self.inner.shared.state.lock().unwrap();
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
            st.seek_guard_until = Some(Instant::now() + Duration::from_millis(POST_SEEK_GUARD_MS));
            push_action(
                &mut st.actions,
                TransportAction::SeekAndSetPaused {
                    target: s,
                    paused: !want,
                },
            );
        } else {
            push_action(&mut st.actions, TransportAction::SetPaused { paused: !want });
        }
        st.playing = want;
        self.inner.shared.cvar.notify_all();
    }

    pub fn pause(&self) {
        let mut st = self.inner.shared.state.lock().unwrap();
        if !st.ready || !st.playing {
            return;
        }
        st.playing = false;
        push_action(&mut st.actions, TransportAction::SetPaused { paused: true });
        self.inner.shared.cvar.notify_all();
    }

    pub fn resume(&self) {
        let mut st = self.inner.shared.state.lock().unwrap();
        if !st.ready {
            return;
        }
        st.playing = true;
        st.pos_mono = Instant::now();
        st.has_pos_mono = true;
        push_action(&mut st.actions, TransportAction::SetPaused { paused: false });
        self.inner.shared.cvar.notify_all();
    }

    fn seek_and_set_paused(&self, sec: f64, paused: bool) {
        let mut st = self.inner.shared.state.lock().unwrap();
        let target = st.record_seek(sec);
        st.playing = !paused;
        if st.ready || st.loading {
            push_action(
                &mut st.actions,
                TransportAction::SeekAndSetPaused { target, paused },
            );
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn play_from(&self, sec: f64) {
        self.seek_and_set_paused(sec, false);
    }

    pub fn pause_at(&self, sec: f64) {
        self.seek_and_set_paused(sec, true);
    }

    pub fn set_ab_loop(&self, start: f64, end: f64, autoplay: bool, seek: bool) {
        let mut st = self.inner.shared.state.lock().unwrap();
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
            st.seek_guard_until = Some(Instant::now() + Duration::from_millis(POST_SEEK_GUARD_MS));
        }
        if autoplay {
            st.playing = true;
        }
        if st.ready || st.loading {
            push_action(
                &mut st.actions,
                TransportAction::SetAbLoop {
                    a,
                    b,
                    autoplay,
                    seek,
                },
            );
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn clear_ab_loop(&self, keep_file_loop: bool) {
        let mut st = self.inner.shared.state.lock().unwrap();
        st.seek_target = None;
        st.seek_guard_until = None;
        st.loop_a = None;
        st.loop_b = None;
        st.loop_file = keep_file_loop;
        if st.ready || st.loading {
            push_action(
                &mut st.actions,
                TransportAction::ClearAbLoop { keep_file_loop },
            );
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn seek(&self, sec: f64) {
        let mut st = self.inner.shared.state.lock().unwrap();
        let target = st.record_seek(sec);
        if st.ready || st.loading {
            push_action(&mut st.actions, TransportAction::Seek { target });
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn set_volume(&self, pct: f64) {
        let val = pct.clamp(0.0, 100.0);
        let mut st = self.inner.shared.state.lock().unwrap();
        st.volume = val;
        if st.alive || st.loading {
            st.dirty_volume = true;
            self.inner.shared.cvar.notify_all();
        }
    }

    pub fn toggle_mute(&self) -> bool {
        let mut st = self.inner.shared.state.lock().unwrap();
        st.muted = !st.muted;
        let m = st.muted;
        if st.alive || st.loading {
            st.dirty_mute = true;
            self.inner.shared.cvar.notify_all();
        }
        m
    }

    pub fn set_mute(&self, muted: bool) -> bool {
        let mut st = self.inner.shared.state.lock().unwrap();
        st.muted = muted;
        if st.alive || st.loading {
            st.dirty_mute = true;
            self.inner.shared.cvar.notify_all();
        }
        muted
    }

    pub fn stop_and_close(&self) {
        self.inner.shutdown_and_join();
    }
}

enum WorkerTask {
    Shutdown,
    Load(PendingLoad),
    DirtyProps,
    Action(TransportAction),
    Poll,
}

fn handle_unexpected_exit(shared: &SharedMpv) {
    let mut st = shared.state.lock().unwrap();
    if !st.shutdown {
        st.alive = false;
        st.ready = false;
        st.playing = false;
        st.loading = false;
        st.actions.clear();
        if !st.crash_logged {
            eprintln!("mpv: process exited unexpectedly");
            st.crash_logged = true;
        }
    }
    shared.cvar.notify_all();
}

fn next_poll_deadline(playing: bool) -> Instant {
    let interval = if playing {
        POLL_INTERVAL_PLAYING_MS
    } else {
        POLL_INTERVAL_PAUSED_MS
    };
    Instant::now() + Duration::from_millis(interval)
}

fn worker_loop(shared: Arc<SharedMpv>, transport: &mut dyn MpvTransport) {
    let mut next_poll_at = Instant::now();

    loop {
        let task = {
            let mut st = shared.state.lock().unwrap();
            loop {
                if st.shutdown {
                    st.worker_busy = false;
                    break WorkerTask::Shutdown;
                }
                if let Some(load) = st.pending_load.take() {
                    st.worker_busy = true;
                    break WorkerTask::Load(load);
                }
                if has_runnable_dirty(&st) {
                    st.worker_busy = true;
                    break WorkerTask::DirtyProps;
                }
                if has_runnable_actions(&st) {
                    if let Some(action) = st.actions.pop_front() {
                        st.worker_busy = true;
                        break WorkerTask::Action(action);
                    }
                }
                if st.ready {
                    let now = Instant::now();
                    if st.force_poll || now >= next_poll_at {
                        st.force_poll = false;
                        st.worker_busy = true;
                        break WorkerTask::Poll;
                    }
                    let wait = next_poll_at.saturating_duration_since(now);
                    st.worker_busy = false;
                    shared.cvar.notify_all();
                    let (new_st, _) = shared.cvar.wait_timeout(st, wait).unwrap();
                    st = new_st;
                } else {
                    st.force_poll = false;
                    st.worker_busy = false;
                    shared.cvar.notify_all();
                    st = shared.cvar.wait(st).unwrap();
                }
            }
        };

        match task {
            WorkerTask::Shutdown => {
                transport.shutdown();
                let mut st = shared.state.lock().unwrap();
                st.alive = false;
                st.ready = false;
                st.playing = false;
                st.worker_busy = false;
                shared.cvar.notify_all();
                return;
            }
            WorkerTask::Load(load) => {
                worker_load_song(&shared, transport, load);
                let playing = shared.state.lock().unwrap().playing;
                next_poll_at = next_poll_deadline(playing);
            }
            WorkerTask::DirtyProps => {
                worker_flush_dirty_props(&shared, transport);
            }
            WorkerTask::Action(action) => {
                worker_exec_action(&shared, transport, action);
            }
            WorkerTask::Poll => {
                worker_poll_once(&shared, transport);
                let mut st = shared.state.lock().unwrap();
                st.poll_seq = st.poll_seq.wrapping_add(1);
                next_poll_at = next_poll_deadline(st.playing);
            }
        }

        let mut st = shared.state.lock().unwrap();
        st.worker_busy = false;
        shared.cvar.notify_all();
    }
}

fn is_load_preempted(shared: &SharedMpv, load_gen: u64) -> bool {
    let st = shared.state.lock().unwrap();
    st.shutdown || st.load_gen != load_gen
}

fn take_prop_for_load<T>(
    shared: &SharedMpv,
    load_gen: u64,
    read_and_clear: impl FnOnce(&mut MpvState) -> T,
) -> Option<T> {
    let mut st = shared.state.lock().unwrap();
    if st.shutdown || st.load_gen != load_gen {
        return None;
    }
    Some(read_and_clear(&mut st))
}

fn worker_load_song(shared: &SharedMpv, transport: &mut dyn MpvTransport, load: PendingLoad) {
    if load.tracks.is_empty() {
        if transport.is_alive() {
            let (speed, transpose) = {
                let mut st = shared.state.lock().unwrap();
                if st.shutdown || st.load_gen != load.load_gen {
                    return;
                }
                st.dirty_speed = false;
                st.dirty_transpose = false;
                (clamp_speed(st.speed), clamp_transpose(st.transpose))
            };
            transport.send(&json!(["set_property", "pause", true]), 300);
            transport.send(&json!(["set_property", "ab-loop-a", "no"]), 300);
            transport.send(&json!(["set_property", "ab-loop-b", "no"]), 300);
            transport.send(&json!(["set_property", "loop-file", "no"]), 300);
            transport.send(&json!(["set_property", "audio-pitch-correction", true]), 300);
            transport.send(&json!(["set_property", "speed", speed]), 300);
            transport.send(&transpose_ipc_cmd(transpose), 300);
        }
        let alive = transport.is_alive();
        let mut st = shared.state.lock().unwrap();
        if st.load_gen == load.load_gen {
            st.alive = alive;
            st.loading = false;
        }
        return;
    }

    let cfg = {
        let st = shared.state.lock().unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return;
        }
        MpvSpawnConfig {
            speed: clamp_speed(st.speed),
            volume: st.volume,
            muted: st.muted,
            transpose: clamp_transpose(st.transpose),
        }
    };

    let wait_interruptible = |dur: Duration| -> bool {
        let st = shared.state.lock().unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return true;
        }
        let (st, _) = shared.cvar.wait_timeout(st, dur).unwrap();
        st.shutdown || st.load_gen != load.load_gen
    };

    if !transport.ensure_started(&cfg, &wait_interruptible) {
        let mut st = shared.state.lock().unwrap();
        if st.load_gen == load.load_gen {
            st.alive = false;
            st.ready = false;
            st.playing = false;
            st.loading = false;
            st.actions.clear();
        }
        return;
    }
    {
        let mut st = shared.state.lock().unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return;
        }
        st.alive = true;
        st.crash_logged = false;
    }

    transport.send(&json!(["set_property", "pause", true]), 300);
    transport.send(&json!(["set_property", "ab-loop-a", "no"]), 300);
    transport.send(&json!(["set_property", "ab-loop-b", "no"]), 300);
    transport.send(&json!(["set_property", "loop-file", "no"]), 300);

    // Read each continuous property from latest desired state right before sending
    // and clear its dirty flag at read time so concurrent updates are never clobbered.
    let Some(vol) = take_prop_for_load(shared, load.load_gen, |st| {
        st.dirty_volume = false;
        st.volume
    }) else {
        return;
    };
    transport.send(&json!(["set_property", "volume", vol]), 300);

    let Some(muted) = take_prop_for_load(shared, load.load_gen, |st| {
        st.dirty_mute = false;
        st.muted
    }) else {
        return;
    };
    transport.send(&json!(["set_property", "mute", muted]), 300);

    let Some(speed) = take_prop_for_load(shared, load.load_gen, |st| {
        st.dirty_speed = false;
        clamp_speed(st.speed)
    }) else {
        return;
    };
    transport.send(&json!(["set_property", "audio-pitch-correction", true]), 300);
    transport.send(&json!(["set_property", "speed", speed]), 300);

    let Some(transpose) = take_prop_for_load(shared, load.load_gen, |st| {
        st.dirty_transpose = false;
        clamp_transpose(st.transpose)
    }) else {
        return;
    };
    transport.send(&transpose_ipc_cmd(transpose), 300);

    let Some(full_path) = load.tracks.get("full").or_else(|| load.tracks.values().next()) else {
        let mut st = shared.state.lock().unwrap();
        if st.load_gen == load.load_gen {
            st.loading = false;
            st.actions.clear();
        }
        return;
    };
    if is_load_preempted(shared, load.load_gen) {
        return;
    }
    transport.send(&json!(["loadfile", full_path, "replace"]), 1500);

    let mut dur = load.fallback_duration;
    for _ in 0..40 {
        if is_load_preempted(shared, load.load_gen) {
            return;
        }
        if let Some(res) = transport.send(&json!(["get_property", "duration"]), 250) {
            if res.get("error").and_then(|v| v.as_str()) == Some("success") {
                if let Some(d) = res.get("data").and_then(|v| v.as_f64()) {
                    if d > 0.0 {
                        dur = d;
                        break;
                    }
                }
            }
        }
        let st = shared.state.lock().unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return;
        }
        let (st, _) = shared
            .cvar
            .wait_timeout(st, Duration::from_millis(50))
            .unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return;
        }
    }

    let mut aid_map = HashMap::from([("full".to_string(), 1i64)]);
    let mut next_aid = 2i64;
    for &mk in ALL_TRACK_MODES {
        if mk == "full" {
            continue;
        }
        let Some(path) = load.tracks.get(mk) else {
            continue;
        };
        if is_load_preempted(shared, load.load_gen) {
            return;
        }
        transport.send(&json!(["audio-add", path, "auto", track_title(mk)]), 1500);
        aid_map.insert(mk.to_string(), next_aid);
        next_aid += 1;
    }

    let aid = {
        let mut st = shared.state.lock().unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return;
        }
        st.duration = dur;
        st.mode_aid = aid_map;
        if !st.mode_aid.contains_key(&st.mode) {
            st.mode = "full".to_string();
        }
        st.dirty_mode = false;
        *st.mode_aid.get(&st.mode).unwrap_or(&1)
    };
    transport.send(&json!(["set_property", "aid", aid]), 300);
    transport.send(&json!(["set_property", "pause", true]), 300);

    if !transport.is_alive() {
        handle_unexpected_exit(shared);
        return;
    }

    let mut st = shared.state.lock().unwrap();
    if st.shutdown || st.load_gen != load.load_gen {
        return;
    }
    st.ready = true;
    st.loading = false;
    st.pos_mono = Instant::now();
    st.has_pos_mono = true;
    shared.cvar.notify_all();
}

fn worker_flush_dirty_props(shared: &SharedMpv, transport: &mut dyn MpvTransport) {
    if !transport.is_alive() {
        handle_unexpected_exit(shared);
        return;
    }

    let (vol, muted, speed, transpose, mode_aid) = {
        let mut st = shared.state.lock().unwrap();
        let vol = if st.alive && st.dirty_volume {
            st.dirty_volume = false;
            Some(st.volume)
        } else {
            None
        };
        let muted = if st.alive && st.dirty_mute {
            st.dirty_mute = false;
            Some(st.muted)
        } else {
            None
        };
        let speed = if st.alive && st.dirty_speed {
            st.dirty_speed = false;
            Some(clamp_speed(st.speed))
        } else {
            None
        };
        let transpose = if st.alive && st.dirty_transpose {
            st.dirty_transpose = false;
            Some(clamp_transpose(st.transpose))
        } else {
            None
        };
        let mode_aid = if st.ready && st.dirty_mode {
            st.dirty_mode = false;
            st.mode_aid.get(&st.mode).copied()
        } else {
            None
        };
        (vol, muted, speed, transpose, mode_aid)
    };

    if let Some(v) = vol {
        transport.send(&json!(["set_property", "volume", v]), 300);
    }
    if let Some(m) = muted {
        transport.send(&json!(["set_property", "mute", m]), 300);
    }
    if let Some(s) = speed {
        transport.send(&json!(["set_property", "audio-pitch-correction", true]), 300);
        transport.send(&json!(["set_property", "speed", s]), 300);
    }
    if let Some(t) = transpose {
        transport.send(&transpose_ipc_cmd(t), 300);
    }
    if let Some(a) = mode_aid {
        transport.send(&json!(["set_property", "aid", a]), 300);
    }
}

fn worker_exec_action(
    shared: &SharedMpv,
    transport: &mut dyn MpvTransport,
    action: TransportAction,
) {
    if !transport.is_alive() {
        handle_unexpected_exit(shared);
        return;
    }

    match action {
        TransportAction::SetAbLoop {
            a,
            b,
            autoplay,
            seek,
        } => {
            transport.send(&json!(["set_property", "loop-file", "no"]), 300);
            transport.send(&json!(["set_property", "ab-loop-a", "no"]), 300);
            transport.send(&json!(["set_property", "ab-loop-b", "no"]), 300);
            if seek {
                transport.send(&json!(["seek", a, "absolute", "exact"]), 300);
            }
            transport.send(&json!(["set_property", "ab-loop-a", a]), 300);
            transport.send(&json!(["set_property", "ab-loop-b", b]), 300);
            transport.send(&json!(["set_property", "ab-loop-count", "inf"]), 300);
            if autoplay {
                transport.send(&json!(["set_property", "pause", false]), 300);
            }
        }
        TransportAction::ClearAbLoop { keep_file_loop } => {
            let lf = if keep_file_loop { "inf" } else { "no" };
            transport.send(&json!(["set_property", "ab-loop-a", "no"]), 300);
            transport.send(&json!(["set_property", "ab-loop-b", "no"]), 300);
            transport.send(&json!(["set_property", "loop-file", lf]), 300);
        }
        TransportAction::Seek { target } => {
            transport.send(&json!(["seek", target, "absolute", "exact"]), 300);
        }
        TransportAction::SeekAndSetPaused { target, paused } => {
            if paused {
                transport.send(&json!(["set_property", "pause", true]), 300);
                transport.send(&json!(["seek", target, "absolute", "exact"]), 300);
            } else {
                transport.send(&json!(["seek", target, "absolute", "exact"]), 300);
                transport.send(&json!(["set_property", "pause", false]), 300);
            }
        }
        TransportAction::SetPaused { paused } => {
            transport.send(&json!(["set_property", "pause", paused]), 300);
        }
    }
}

fn worker_poll_once(shared: &SharedMpv, transport: &mut dyn MpvTransport) {
    if !transport.is_alive() {
        handle_unexpected_exit(shared);
        return;
    }
    let load_gen_before = {
        let st = shared.state.lock().unwrap();
        if st.shutdown || !st.ready || st.pending_load.is_some() || !st.actions.is_empty() {
            return;
        }
        st.load_gen
    };

    let pos_r = transport.send(&json!(["get_property", "time-pos"]), 120);
    let t_sample = Instant::now();
    let pause_r = transport.send(&json!(["get_property", "pause"]), 120);
    let eof_r = transport.send(&json!(["get_property", "eof-reached"]), 120);

    let mut wrap_loop_a = None;
    {
        let mut st = shared.state.lock().unwrap();
        if st.shutdown
            || st.load_gen != load_gen_before
            || !st.ready
            || st.pending_load.is_some()
            || !st.actions.is_empty()
        {
            return;
        }
        if let Some(ref r) = pos_r {
            if r.get("error").and_then(|v| v.as_str()) == Some("success") {
                if let Some(d) = r.get("data").and_then(|v| v.as_f64()) {
                    let stale = match (st.seek_guard_until, st.seek_target) {
                        (Some(until), Some(tgt)) if Instant::now() < until => {
                            (d - tgt).abs() > POST_SEEK_STALE_TOLERANCE_SEC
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
    if let Some(a) = wrap_loop_a {
        transport.send(&json!(["seek", a, "absolute", "exact"]), 300);
        transport.send(&json!(["set_property", "pause", false]), 300);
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

    struct FakeMpvState {
        alive: bool,
        ensure_started_ok: bool,
        ensure_started_calls: usize,
        shutdown_calls: usize,
        commands: Vec<Value>,
        duration_replies: VecDeque<Option<Value>>,
        default_duration: f64,
        time_pos: f64,
        pause: bool,
        eof_reached: bool,
        on_ensure_started:
            Option<Box<dyn FnMut(&dyn Fn(Duration) -> bool, &mut FakeMpvState) -> Option<bool> + Send>>,
        on_send: Option<Box<dyn FnMut(&Value, &mut FakeMpvState) -> Option<Option<Value>> + Send>>,
    }

    impl FakeMpvState {
        fn new() -> Self {
            Self {
                alive: false,
                ensure_started_ok: true,
                ensure_started_calls: 0,
                shutdown_calls: 0,
                commands: Vec::new(),
                duration_replies: VecDeque::new(),
                default_duration: 120.0,
                time_pos: 0.0,
                pause: true,
                eof_reached: false,
                on_ensure_started: None,
                on_send: None,
            }
        }
    }

    struct FakeMpvTransport {
        state: Arc<Mutex<FakeMpvState>>,
    }

    impl MpvTransport for FakeMpvTransport {
        fn is_alive(&mut self) -> bool {
            self.state.lock().unwrap().alive
        }

        fn ensure_started(
            &mut self,
            _cfg: &MpvSpawnConfig,
            wait_interruptible: &dyn Fn(Duration) -> bool,
        ) -> bool {
            let hook = {
                let mut st = self.state.lock().unwrap();
                st.ensure_started_calls += 1;
                st.on_ensure_started.take()
            };
            if let Some(mut f) = hook {
                let mut st_local = FakeMpvState::new();
                st_local.alive = self.state.lock().unwrap().alive;
                st_local.ensure_started_ok = self.state.lock().unwrap().ensure_started_ok;
                let res = f(wait_interruptible, &mut st_local);
                let mut st = self.state.lock().unwrap();
                st.on_ensure_started = Some(f);
                st.alive = st_local.alive;
                if let Some(ok) = res {
                    return ok;
                }
            }
            let mut st = self.state.lock().unwrap();
            if st.ensure_started_ok {
                st.alive = true;
                true
            } else {
                st.alive = false;
                false
            }
        }

        fn send(&mut self, command: &Value, _timeout_ms: u64) -> Option<Value> {
            let hook = {
                let mut st = self.state.lock().unwrap();
                st.commands.push(command.clone());
                st.on_send.take()
            };
            if let Some(mut f) = hook {
                let mut st_local = FakeMpvState::new();
                // Swap live fields so hook can inspect without holding the mutex across waits.
                {
                    let st = self.state.lock().unwrap();
                    st_local.alive = st.alive;
                    st_local.ensure_started_ok = st.ensure_started_ok;
                    st_local.default_duration = st.default_duration;
                    st_local.time_pos = st.time_pos;
                    st_local.pause = st.pause;
                    st_local.eof_reached = st.eof_reached;
                }
                let hook_res = f(command, &mut st_local);
                let mut st = self.state.lock().unwrap();
                st.on_send = Some(f);
                st.alive = st_local.alive;
                if let Some(resp) = hook_res {
                    return resp;
                }
            }

            let mut st = self.state.lock().unwrap();
            if command == &json!(["get_property", "duration"]) {
                if let Some(queued) = st.duration_replies.pop_front() {
                    return queued;
                }
                return Some(json!({ "error": "success", "data": st.default_duration }));
            }
            if command == &json!(["get_property", "time-pos"]) {
                return Some(json!({ "error": "success", "data": st.time_pos }));
            }
            if command == &json!(["get_property", "pause"]) {
                return Some(json!({ "error": "success", "data": st.pause }));
            }
            if command == &json!(["get_property", "eof-reached"]) {
                return Some(json!({ "error": "success", "data": st.eof_reached }));
            }
            Some(json!({ "error": "success", "data": Value::Null }))
        }

        fn shutdown(&mut self) {
            let mut st = self.state.lock().unwrap();
            st.shutdown_calls += 1;
            st.alive = false;
        }
    }

    fn make_fake_player() -> (MpvPlayer, Arc<Mutex<FakeMpvState>>) {
        let fake = Arc::new(Mutex::new(FakeMpvState::new()));
        let p = MpvPlayer::with_transport(Box::new(FakeMpvTransport {
            state: fake.clone(),
        }));
        (p, fake)
    }

    fn sample_tracks() -> BTreeMap<String, String> {
        let mut tracks = BTreeMap::new();
        tracks.insert("full".to_string(), "/tmp/full.wav".to_string());
        tracks.insert("no_bass".to_string(), "/tmp/no_bass.wav".to_string());
        tracks.insert("bass".to_string(), "/tmp/bass.wav".to_string());
        tracks
    }

    fn load_ready_song(p: &MpvPlayer, slug: &str) {
        p.load_song(slug, sample_tracks(), 120.0);
        p.flush();
        assert!(p.inner.shared.state.lock().unwrap().ready);
    }

    fn install_one_shot_gate(
        fake: &Arc<Mutex<FakeMpvState>>,
        predicate: impl Fn(&Value) -> bool + Send + 'static,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gated = Arc::new(std::sync::atomic::AtomicBool::new(false));
        fake.lock().unwrap().on_send = Some(Box::new(move |cmd, _| {
            if predicate(cmd) && !gated.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(2));
            }
            None
        }));
        (entered_rx, release_tx)
    }

    #[test]
    fn test_worker_coalesces_property_bursts_latest_wins() {
        let (p, fake) = make_fake_player();

        // While !alive and !ready, property updates must update optimistic state
        // without busy-spinning or sending IPC commands.
        p.set_volume(20.0);
        p.set_volume(80.0);
        p.set_mute(true);
        p.set_speed(0.75);
        p.set_transpose(-2);
        p.flush();
        assert_eq!(p.volume(), 80.0);
        assert!(p.muted());
        assert_eq!(p.speed(), 0.75);
        assert_eq!(p.transpose(), -2);
        assert!(fake.lock().unwrap().commands.is_empty());

        load_ready_song(&p, "song-coalesce");
        fake.lock().unwrap().commands.clear();

        // Gate the worker on the first volume command while firing bursts on all 5 properties.
        let (entered_rx, release_tx) = install_one_shot_gate(&fake, |cmd| {
            cmd[0] == json!("set_property") && cmd[1] == json!("volume")
        });

        p.set_volume(30.0);
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("initial volume IPC should enter worker");

        p.set_volume(40.0);
        p.set_volume(50.0);
        p.set_volume(90.0);
        p.set_mute(false);
        p.set_mute(true);
        p.set_speed(0.8);
        p.set_speed(1.25);
        p.set_transpose(1);
        p.set_transpose(2);
        p.set_transpose(3);
        p.set_transpose(0);
        p.set_mode("no_bass");
        p.set_mode("bass");

        release_tx.send(()).unwrap();
        p.flush();

        let cmds = fake.lock().unwrap().commands.clone();
        let vols: Vec<f64> = cmds
            .iter()
            .filter(|c| c[0] == json!("set_property") && c[1] == json!("volume"))
            .filter_map(|c| c[2].as_f64())
            .collect();
        let mutes: Vec<bool> = cmds
            .iter()
            .filter(|c| c[0] == json!("set_property") && c[1] == json!("mute"))
            .filter_map(|c| c[2].as_bool())
            .collect();
        let speeds: Vec<f64> = cmds
            .iter()
            .filter(|c| c[0] == json!("set_property") && c[1] == json!("speed"))
            .filter_map(|c| c[2].as_f64())
            .collect();
        let afs: Vec<&Value> = cmds.iter().filter(|c| c[0] == json!("af")).collect();
        let aids: Vec<i64> = cmds
            .iter()
            .filter(|c| c[0] == json!("set_property") && c[1] == json!("aid"))
            .filter_map(|c| c[2].as_i64())
            .collect();

        assert_eq!(vols, vec![30.0, 90.0], "volume burst must coalesce to latest");
        assert_eq!(mutes, vec![true], "mute burst must coalesce to latest");
        assert_eq!(speeds, vec![1.25], "speed burst must coalesce to latest");
        assert_eq!(
            afs,
            vec![&json!(["af", "remove", "@transpose"])],
            "transpose burst must coalesce to latest"
        );
        assert_eq!(aids, vec![3], "mode burst must coalesce to latest (bass aid=3)");
        p.stop_and_close();
    }

    #[test]
    fn test_worker_load_song_does_not_clobber_concurrent_property_updates() {
        let (p, fake) = make_fake_player();
        let (pause_rx, release_tx) =
            install_one_shot_gate(&fake, |cmd| cmd == &json!(["set_property", "loop-file", "no"]));

        p.load_song("song-a", sample_tracks(), 60.0);
        pause_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("load_song should reach loop-file reset");

        // Concurrent edits while load_song is in flight must not be clobbered.
        p.set_volume(77.0);
        p.set_mute(true);
        p.set_speed(1.2);
        p.set_transpose(3);
        p.set_mode("bass");
        release_tx.send(()).unwrap();
        p.flush();

        assert_eq!(p.volume(), 77.0);
        assert!(p.muted());
        assert!((p.speed() - 1.2).abs() < 1e-6);
        assert_eq!(p.transpose(), 3);
        assert_eq!(p.snapshot().mode, "bass");

        let cmds = fake.lock().unwrap().commands.clone();
        assert!(cmds.contains(&json!(["set_property", "volume", 77.0])));
        assert!(cmds.contains(&json!(["set_property", "mute", true])));
        assert!(cmds.contains(&json!(["set_property", "speed", 1.2])));
        assert!(cmds.contains(&json!(["af", "add", transpose_af_spec(3).unwrap()])));
        assert!(!cmds.contains(&json!(["af", "remove", "@transpose"])));
        assert!(cmds.contains(&json!(["set_property", "aid", 3])));
        p.stop_and_close();
    }

    #[test]
    fn test_worker_load_song_preempts_inflight_duration_wait() {
        use std::sync::mpsc;

        let (p, fake) = make_fake_player();
        {
            let mut st = fake.lock().unwrap();
            // Return None repeatedly for duration so song-a sits in the 50ms Condvar wait loop.
            for _ in 0..40 {
                st.duration_replies.push_back(None);
            }
        }
        let (dur_tx, dur_rx) = mpsc::channel();
        let seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen_hook = seen.clone();
        fake.lock().unwrap().on_send = Some(Box::new(move |cmd, _| {
            if cmd == &json!(["get_property", "duration"])
                && !seen_hook.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                let _ = dur_tx.send(());
            }
            None
        }));

        let t0 = Instant::now();
        let mut tracks_a = BTreeMap::new();
        tracks_a.insert("full".to_string(), "/tmp/song-a.wav".to_string());
        p.load_song("song-a", tracks_a, 100.0);
        dur_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("song-a should enter duration poll");

        // Clear remaining None replies so song-b resolves duration immediately.
        fake.lock().unwrap().duration_replies.clear();
        let mut tracks_b = BTreeMap::new();
        tracks_b.insert("full".to_string(), "/tmp/song-b.wav".to_string());
        p.load_song("song-b", tracks_b, 80.0);
        p.flush();

        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "expected immediate preemption of song-a duration wait, took {elapsed:?}"
        );
        let cmds = fake.lock().unwrap().commands.clone();
        let loads: Vec<&Value> = cmds.iter().filter(|c| c[0] == json!("loadfile")).collect();
        assert_eq!(
            loads,
            vec![
                &json!(["loadfile", "/tmp/song-a.wav", "replace"]),
                &json!(["loadfile", "/tmp/song-b.wav", "replace"]),
            ]
        );
        assert!(p.inner.shared.state.lock().unwrap().ready);
        p.stop_and_close();
    }

    #[test]
    fn test_worker_empty_tracks_load_song_resets_without_spawning_when_not_alive() {
        let (p, fake) = make_fake_player();
        p.set_speed(1.3);
        p.set_transpose(4);

        // Not alive: empty tracks resets optimistic state without spawning mpv.
        p.load_song("empty-1", BTreeMap::new(), 42.0);
        p.flush();
        assert_eq!(p.speed(), DEFAULT_SPEED);
        assert_eq!(p.transpose(), DEFAULT_TRANSPOSE);
        assert_eq!(fake.lock().unwrap().ensure_started_calls, 0);
        assert!(fake.lock().unwrap().commands.is_empty());

        // Alive: empty tracks pauses and resets loop/speed/transpose without loading a file.
        load_ready_song(&p, "song-live");
        p.set_speed(1.25);
        p.set_transpose(-3);
        p.flush();
        fake.lock().unwrap().commands.clear();
        let spawns_before = fake.lock().unwrap().ensure_started_calls;

        p.load_song("empty-2", BTreeMap::new(), 0.0);
        p.flush();
        assert_eq!(fake.lock().unwrap().ensure_started_calls, spawns_before);
        let cmds = fake.lock().unwrap().commands.clone();
        assert!(cmds.contains(&json!(["set_property", "pause", true])));
        assert!(cmds.contains(&json!(["set_property", "ab-loop-a", "no"])));
        assert!(cmds.contains(&json!(["set_property", "ab-loop-b", "no"])));
        assert!(cmds.contains(&json!(["set_property", "loop-file", "no"])));
        assert!(cmds.contains(&json!(["set_property", "speed", DEFAULT_SPEED])));
        assert!(cmds.contains(&json!(["af", "remove", "@transpose"])));
        assert!(!cmds.iter().any(|c| c[0] == json!("loadfile")));
        p.stop_and_close();
    }

    #[test]
    fn test_worker_causal_ordering_count_in_and_silent_count_in_sequences() {
        let (p, fake) = make_fake_player();
        load_ready_song(&p, "song-count-in");
        fake.lock().unwrap().commands.clear();

        // Pause worker briefly by holding the first command while enqueueing causal sequence.
        let (entered_rx, release_tx) = install_one_shot_gate(&fake, |cmd| {
            cmd == &json!(["set_property", "volume", 65.0])
        });

        p.set_volume(65.0);
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Count-In / Silent Count-In sequence: pause_at -> clear_ab_loop -> resume.
        p.pause_at(12.5);
        p.clear_ab_loop(false);
        p.resume();

        release_tx.send(()).unwrap();
        p.flush();

        let cmds = fake.lock().unwrap().commands.clone();
        let relevant: Vec<&Value> = cmds
            .iter()
            .filter(|c| *c != &json!(["set_property", "volume", 65.0]))
            .collect();
        assert_eq!(
            relevant,
            vec![
                &json!(["set_property", "pause", true]),
                &json!(["seek", 12.5, "absolute", "exact"]),
                &json!(["set_property", "ab-loop-a", "no"]),
                &json!(["set_property", "ab-loop-b", "no"]),
                &json!(["set_property", "loop-file", "no"]),
                &json!(["set_property", "pause", false]),
            ],
            "causal sequence must preserve exact order: {relevant:?}"
        );
        assert!(p.snapshot().playing);
        p.stop_and_close();
    }

    #[test]
    fn test_worker_pre_ready_reconciliation_and_toggle_noop_gating() {
        let (p, fake) = make_fake_player();

        // When no load is in flight and !ready, toggle_play/pause/resume are safe no-ops.
        p.toggle_play();
        p.pause();
        p.resume();
        p.flush();
        assert!(!p.snapshot().playing);
        assert!(fake.lock().unwrap().commands.is_empty());

        // Block during an active load so loop/seek/play_from arrive before ready=true.
        let (entered_rx, release_tx) =
            install_one_shot_gate(&fake, |cmd| cmd[0] == json!("loadfile"));

        p.load_song("song-preready", sample_tracks(), 120.0);
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // While !ready during active load: toggle_play/pause/resume are no-ops,
        // while set_ab_loop and seek are queued and reconciled on readiness.
        p.toggle_play();
        p.resume();
        p.pause();
        assert!(!p.snapshot().playing);
        p.set_ab_loop(10.0, 20.0, true, true);
        p.seek(14.0);
        assert!(p.snapshot().playing);

        release_tx.send(()).unwrap();
        p.flush();

        let cmds = fake.lock().unwrap().commands.clone();
        let after_load_pause = cmds
            .iter()
            .position(|c| c == &json!(["set_property", "aid", 1]))
            .expect("load must select aid");
        let tail = &cmds[after_load_pause..];
        assert!(
            tail.contains(&json!(["set_property", "ab-loop-a", 10.0])),
            "pre-ready set_ab_loop must reconcile after load: {tail:?}"
        );
        assert!(
            tail.contains(&json!(["set_property", "ab-loop-b", 20.0])),
            "pre-ready set_ab_loop must reconcile after load: {tail:?}"
        );
        assert!(
            tail.contains(&json!(["seek", 14.0, "absolute", "exact"])),
            "pre-ready seek must reconcile after load: {tail:?}"
        );
        assert!(p.snapshot().playing);

        // Pre-ready play_from / pause_at must also queue and reconcile on readiness.
        let (p_pf, fake_pf) = make_fake_player();
        let (pf_entered_rx, pf_release_tx) =
            install_one_shot_gate(&fake_pf, |cmd| cmd[0] == json!("loadfile"));
        p_pf.load_song("song-pf", sample_tracks(), 120.0);
        pf_entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        p_pf.play_from(15.0);
        p_pf.pause_at(25.0);
        pf_release_tx.send(()).unwrap();
        p_pf.flush();
        let pf_cmds = fake_pf.lock().unwrap().commands.clone();
        let pf_aid = pf_cmds
            .iter()
            .position(|c| c == &json!(["set_property", "aid", 1]))
            .expect("load must select aid");
        let pf_tail = &pf_cmds[pf_aid..];
        assert!(
            pf_tail.contains(&json!(["seek", 25.0, "absolute", "exact"])),
            "pre-ready pause_at must reconcile after load: {pf_tail:?}"
        );
        assert!(
            !p_pf.snapshot().playing,
            "final pause_at should leave player paused"
        );
        p_pf.stop_and_close();

        // Superseding load_song discards queued pre-ready actions from the earlier load.
        let (p_sup, fake_sup) = make_fake_player();
        let (sup_entered_rx, sup_release_tx) = install_one_shot_gate(&fake_sup, |cmd| {
            cmd == &json!(["loadfile", "/tmp/song-old.wav", "replace"])
        });
        let mut tracks_old = BTreeMap::new();
        tracks_old.insert("full".to_string(), "/tmp/song-old.wav".to_string());
        p_sup.load_song("song-old", tracks_old, 120.0);
        sup_entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        p_sup.set_ab_loop(5.0, 15.0, true, true);
        p_sup.play_from(9.0);
        let mut tracks_new = BTreeMap::new();
        tracks_new.insert("full".to_string(), "/tmp/song-new.wav".to_string());
        p_sup.load_song("song-new", tracks_new, 90.0);
        sup_release_tx.send(()).unwrap();
        p_sup.flush();
        let sup_cmds = fake_sup.lock().unwrap().commands.clone();
        let new_load_idx = sup_cmds
            .iter()
            .position(|c| c == &json!(["loadfile", "/tmp/song-new.wav", "replace"]))
            .expect("new load must run");
        let sup_tail = &sup_cmds[new_load_idx..];
        assert!(
            !sup_tail.contains(&json!(["set_property", "ab-loop-a", 5.0])),
            "superseded load must not replay old ab-loop: {sup_tail:?}"
        );
        assert!(
            !sup_tail.contains(&json!(["seek", 9.0, "absolute", "exact"])),
            "superseded load must not replay old play_from seek: {sup_tail:?}"
        );
        assert!(!p_sup.snapshot().playing);
        p_sup.stop_and_close();

        // Startup failure discards queued pre-ready actions.
        let (p_fail, fake_fail) = make_fake_player();
        fake_fail.lock().unwrap().ensure_started_ok = false;
        p_fail.load_song("song-fail", sample_tracks(), 60.0);
        p_fail.set_ab_loop(1.0, 5.0, true, true);
        p_fail.flush();
        assert!(!p_fail.inner.shared.state.lock().unwrap().ready);
        assert!(p_fail.inner.shared.state.lock().unwrap().actions.is_empty());

        p.stop_and_close();
        p_fail.stop_and_close();
    }

    #[test]
    fn test_worker_poll_discards_stale_replies_across_transitions() {
        let run_case = |name: &str,
                        initial_playing: bool,
                        stale_pause: bool,
                        expected_playing: bool,
                        transition: &dyn Fn(&MpvPlayer)| {
            let (p, fake) = make_fake_player();
            load_ready_song(&p, name);
            {
                let mut st = p.inner.shared.state.lock().unwrap();
                st.playing = initial_playing;
                st.pos = 10.0;
                st.duration = 60.0;
            }
            {
                let mut fst = fake.lock().unwrap();
                fst.time_pos = 10.0;
                fst.pause = stale_pause;
                fst.eof_reached = false;
            }

            let (pause_rx, release_tx) =
                install_one_shot_gate(&fake, |cmd| cmd == &json!(["get_property", "pause"]));

            let p_poll = p.clone();
            let poll_th = std::thread::spawn(move || p_poll.trigger_poll());
            pause_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("poll should query pause");

            transition(&p);
            assert_eq!(
                p.snapshot().playing,
                expected_playing,
                "{name}: transition should update playing immediately"
            );

            release_tx.send(()).unwrap();
            poll_th.join().unwrap();
            p.flush();

            assert_eq!(
                p.snapshot().playing,
                expected_playing,
                "{name}: stale pause={stale_pause} reply must be discarded"
            );
            p.stop_and_close();
        };

        run_case("resume-vs-stale-pause", false, true, true, &|p| p.resume());
        run_case("pause-vs-stale-unpause", true, false, false, &|p| p.pause());
        run_case("toggle-play-vs-stale-pause", false, true, true, &|p| {
            p.toggle_play()
        });
        run_case("load-song-vs-stale-unpause", true, false, false, &|p| {
            let mut tracks = BTreeMap::new();
            tracks.insert("full".to_string(), "/tmp/song-b.wav".to_string());
            p.load_song("song-b", tracks, 30.0);
        });
    }

    #[test]
    fn test_worker_post_seek_guard_filters_stale_time_pos_and_executes_eof_loop_wrap_inline() {
        let (p, fake) = make_fake_player();
        load_ready_song(&p, "song-seek-wrap");

        // Set loop [10, 20] with autoplay+seek -> activates 450ms post-seek guard at 10.0.
        p.set_ab_loop(10.0, 20.0, true, true);
        p.flush();
        fake.lock().unwrap().commands.clear();

        // Stale time-pos (2.0) far from seek target (10.0) must be filtered out during guard.
        {
            let mut fst = fake.lock().unwrap();
            fst.time_pos = 2.0;
            fst.pause = false;
            fst.eof_reached = false;
        }
        p.trigger_poll();
        assert!(
            (p.snapshot().pos - 10.0).abs() < 1e-6,
            "stale pre-seek time-pos must be ignored, got {}",
            p.snapshot().pos
        );

        // Close time-pos (10.2) clears the guard and updates pos.
        fake.lock().unwrap().time_pos = 10.2;
        p.trigger_poll();
        assert!((p.snapshot().pos - 10.2).abs() < 1e-6);

        // EOF while playing inside loop executes seek(loop_a) + pause=false inline on worker.
        fake.lock().unwrap().commands.clear();
        fake.lock().unwrap().eof_reached = true;
        p.trigger_poll();
        assert!(p.snapshot().playing);
        assert!((p.snapshot().pos - 10.0).abs() < 1e-6);
        let cmds = fake.lock().unwrap().commands.clone();
        assert!(cmds.contains(&json!(["seek", 10.0, "absolute", "exact"])));
        assert!(cmds.contains(&json!(["set_property", "pause", false])));
        p.stop_and_close();
    }

    #[test]
    fn test_worker_crash_recovery_clears_state_and_restarts_on_next_load() {
        let (p, fake) = make_fake_player();
        load_ready_song(&p, "song-crash");
        p.resume();
        p.flush();
        assert!(p.snapshot().playing);

        // Simulate unexpected mpv exit.
        fake.lock().unwrap().alive = false;
        p.trigger_poll();

        let snap = p.snapshot();
        assert!(!snap.playing, "unexpected exit must immediately clear playing");
        {
            let st = p.inner.shared.state.lock().unwrap();
            assert!(!st.alive);
            assert!(!st.ready);
        }
        // Extrapolated position must stop advancing once playing is cleared.
        let pos1 = snap.extrapolated_pos();
        std::thread::sleep(Duration::from_millis(20));
        let pos2 = p.snapshot().extrapolated_pos();
        assert!((pos1 - pos2).abs() < 1e-9);

        // Next load_song restarts mpv cleanly.
        let spawns_before = fake.lock().unwrap().ensure_started_calls;
        load_ready_song(&p, "song-recovered");
        assert_eq!(fake.lock().unwrap().ensure_started_calls, spawns_before + 1);
        assert!(p.inner.shared.state.lock().unwrap().alive);
        assert!(p.inner.shared.state.lock().unwrap().ready);
        p.stop_and_close();
    }

    #[test]
    fn test_worker_stop_and_close_idempotent_and_drop_joins() {
        let (p, fake) = make_fake_player();
        load_ready_song(&p, "song-teardown");

        p.stop_and_close();
        p.stop_and_close();
        assert_eq!(
            fake.lock().unwrap().shutdown_calls,
            1,
            "stop_and_close must shut down transport once and be idempotent"
        );
        assert!(
            p.inner.worker.lock().unwrap().is_none(),
            "worker thread handle must be joined and taken"
        );

        let (p2, fake2) = make_fake_player();
        load_ready_song(&p2, "song-drop");
        let handle_clone = p2.clone();
        drop(p2);
        assert_eq!(
            fake2.lock().unwrap().shutdown_calls,
            0,
            "dropping non-last clone must not shut down worker"
        );
        drop(handle_clone);
        assert_eq!(
            fake2.lock().unwrap().shutdown_calls,
            1,
            "dropping last handle must shut down and join worker"
        );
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
    fn test_push_action_set_ab_loop_coalescing_preserves_seek_and_autoplay() {
        let mut actions = VecDeque::new();
        push_action(
            &mut actions,
            TransportAction::SetAbLoop {
                a: 1.0,
                b: 5.0,
                autoplay: true,
                seek: true,
            },
        );
        push_action(
            &mut actions,
            TransportAction::SetAbLoop {
                a: 2.0,
                b: 6.0,
                autoplay: false,
                seek: false,
            },
        );
        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0],
            TransportAction::SetAbLoop {
                a: 2.0,
                b: 6.0,
                autoplay: true,
                seek: true,
            }
        );
    }

    #[test]
    fn test_clear_ab_loop_ignored_when_only_alive_not_ready_or_loading() {
        let (p, fake) = make_fake_player();
        {
            let mut st = p.inner.shared.state.lock().unwrap();
            st.alive = true;
            st.ready = false;
            st.loading = false;
        }
        p.clear_ab_loop(false);
        assert!(
            p.inner.shared.state.lock().unwrap().actions.is_empty(),
            "clear_ab_loop must not queue actions when only alive (not ready or loading)"
        );
        p.flush();
        assert!(fake.lock().unwrap().commands.is_empty());
        p.stop_and_close();
    }

    #[test]
    fn test_worker_load_song_preempts_inflight_startup_wait() {
        use std::sync::mpsc;

        let (p, fake) = make_fake_player();
        let (entered_tx, entered_rx) = mpsc::channel();
        let preempted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let preempted_hook = preempted.clone();
        let first_attempt = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let first_hook = first_attempt.clone();
        fake.lock().unwrap().on_ensure_started = Some(Box::new(move |wait_interruptible, st| {
            if !first_hook.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let _ = entered_tx.send(());
                for _ in 0..40 {
                    if wait_interruptible(Duration::from_millis(50)) {
                        preempted_hook.store(true, std::sync::atomic::Ordering::SeqCst);
                        return Some(false);
                    }
                }
                st.alive = false;
                return Some(false);
            }
            st.alive = true;
            Some(true)
        }));

        let t0 = Instant::now();
        let mut tracks_a = BTreeMap::new();
        tracks_a.insert("full".to_string(), "/tmp/song-a.wav".to_string());
        p.load_song("song-a", tracks_a, 100.0);
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("song-a should enter startup wait");

        let mut tracks_b = BTreeMap::new();
        tracks_b.insert("full".to_string(), "/tmp/song-b.wav".to_string());
        p.load_song("song-b", tracks_b, 80.0);
        p.flush();

        let elapsed = t0.elapsed();
        assert!(
            preempted.load(std::sync::atomic::Ordering::SeqCst),
            "startup wait callback must report preemption when superseded"
        );
        assert!(
            elapsed < Duration::from_millis(500),
            "expected immediate preemption of song-a startup wait, took {elapsed:?}"
        );
        let cmds = fake.lock().unwrap().commands.clone();
        let loads: Vec<&Value> = cmds.iter().filter(|c| c[0] == json!("loadfile")).collect();
        assert_eq!(loads, vec![&json!(["loadfile", "/tmp/song-b.wav", "replace"])]);
        assert!(p.inner.shared.state.lock().unwrap().ready);
        p.stop_and_close();
    }

    #[test]
    fn test_worker_load_song_does_not_mark_ready_if_transport_dies_mid_load() {
        let (p, fake) = make_fake_player();
        fake.lock().unwrap().on_send = Some(Box::new(|cmd, st| {
            if cmd == &json!(["set_property", "aid", 1]) {
                st.alive = false;
            }
            None
        }));
        p.load_song("song-mid-death", sample_tracks(), 60.0);
        p.flush();
        let (ready, alive, loading, actions_empty) = {
            let st = p.inner.shared.state.lock().unwrap();
            (st.ready, st.alive, st.loading, st.actions.is_empty())
        };
        assert!(!ready, "mid-load exit must not mark player ready");
        assert!(!alive, "mid-load exit must mark player not alive");
        assert!(!loading, "mid-load exit must clear loading");
        assert!(actions_empty, "mid-load exit must clear actions");
        p.stop_and_close();
    }
}
