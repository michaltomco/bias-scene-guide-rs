use crate::song_store::{track_title, ALL_TRACK_MODES};
use crate::util::runtime_dir;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct MpvState {
    proc: Option<Child>,
    load_gen: u64,
    loaded_slug: String,
    tracks: BTreeMap<String, String>,
    mode_aid: HashMap<String, i64>,
    mode: String,
    volume: f64,
    muted: bool,
    playing: bool,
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
    pub pos_mono: Option<Instant>,
}

#[derive(Clone)]
pub struct MpvPlayer {
    sock_path: PathBuf,
    state: Arc<Mutex<MpvState>>,
    wake: Arc<(Mutex<bool>, Condvar)>,
}

impl MpvPlayer {
    pub fn new() -> Self {
        let sock_path = runtime_dir().join("bias-guide-mpv.sock");
        let state = Arc::new(Mutex::new(MpvState {
            proc: None,
            load_gen: 0,
            loaded_slug: String::new(),
            tracks: BTreeMap::new(),
            mode_aid: HashMap::from([("full".to_string(), 1)]),
            mode: "full".to_string(),
            volume: 50.0,
            muted: false,
            playing: false,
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
            sock_path,
            state,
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

    fn alive_locked(st: &mut MpvState) -> bool {
        match st.proc.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(None) => true,
                _ => false,
            },
            None => false,
        }
    }

    fn ensure_proc(&self) -> bool {
        {
            let mut st = self.state.lock().unwrap();
            if Self::alive_locked(&mut st) && self.sock_path.exists() {
                return true;
            }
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
                &format!("--volume={:.1}", st.volume),
                &format!("--input-ipc-server={}", self.sock_path.to_string_lossy()),
            ]);
            if st.muted {
                cmd.arg("--mute=yes");
            }
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            match cmd.spawn() {
                Ok(child) => st.proc = Some(child),
                Err(_) => return false,
            }
        }
        for _ in 0..40 {
            if self.sock_path.exists() {
                if self.ipc(&json!(["get_property", "mpv-version"]), 200).is_some() {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn ipc(&self, command: &Value, timeout_ms: u64) -> Option<Value> {
        let mut s = UnixStream::connect(&self.sock_path).ok()?;
        let t = Duration::from_millis(timeout_ms);
        let _ = s.set_read_timeout(Some(t));
        let _ = s.set_write_timeout(Some(t));
        let payload = format!("{}\n", json!({ "command": command }));
        s.write_all(payload.as_bytes()).ok()?;
        let mut reader = BufReader::new(s);
        let mut line = String::new();
        while reader.read_line(&mut line).ok()? > 0 {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v.get("event").is_none() {
                    return Some(v);
                }
            }
            line.clear();
        }
        None
    }

    pub fn snapshot(&self) -> MpvSnapshot {
        let st = self.state.lock().unwrap();
        MpvSnapshot {
            playing: st.playing,
            pos: st.pos,
            duration: st.duration,
            mode: st.mode.clone(),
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

    pub fn load_song(&self, slug: &str, tracks: BTreeMap<String, String>, fallback_duration: f64) {
        let (load_gen, target_vol, target_mute) = {
            let mut st = self.state.lock().unwrap();
            if st.loaded_slug == slug && st.tracks == tracks && Self::alive_locked(&mut st) {
                return;
            }
            st.load_gen += 1;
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
            if !st.tracks.contains_key(&st.mode) {
                st.mode = if st.tracks.contains_key("full") {
                    "full".to_string()
                } else {
                    st.tracks.keys().next().cloned().unwrap_or_else(|| "full".to_string())
                };
            }
            (st.load_gen, st.volume, st.muted)
        };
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
        let alive = {
            let mut st = self.state.lock().unwrap();
            if !st.ready {
                return;
            }
            st.playing = true;
            st.pos_mono = Instant::now();
            st.has_pos_mono = true;
            Self::alive_locked(&mut st)
        };
        if alive {
            self.signal_poll();
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "pause", false]), 300);
            });
        }
    }

    pub fn play_from(&self, sec: f64) {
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
            st.playing = true;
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
                    this.ipc(&json!(["set_property", "pause", false]), 300);
                }
                {
                    let mut st = this.state.lock().unwrap();
                    st.seek_inflight = st.seek_inflight.saturating_sub(1);
                }
                this.signal_poll();
            });
        }
    }

    pub fn pause_at(&self, sec: f64) {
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
            st.playing = false;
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
                    this.ipc(&json!(["set_property", "pause", true]), 300);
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

    #[allow(dead_code)]
    pub fn set_file_loop(&self, enabled: bool) {
        let alive = {
            let mut st = self.state.lock().unwrap();
            st.loop_file = enabled;
            Self::alive_locked(&mut st)
        };
        if alive {
            let this = self.clone();
            let val = if enabled { "inf" } else { "no" };
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "loop-file", val]), 300);
            });
        }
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
        let alive = {
            let mut st = self.state.lock().unwrap();
            st.seek_target = None;
            st.seek_guard_until = None;
            st.loop_a = None;
            st.loop_b = None;
            st.loop_file = keep_file_loop;
            Self::alive_locked(&mut st)
        };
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
        let alive = {
            let mut st = self.state.lock().unwrap();
            st.volume = val;
            Self::alive_locked(&mut st)
        };
        if alive {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "volume", val]), 300);
            });
        }
    }

    pub fn toggle_mute(&self) -> bool {
        let (m, alive) = {
            let mut st = self.state.lock().unwrap();
            st.muted = !st.muted;
            (st.muted, Self::alive_locked(&mut st))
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
        let alive = {
            let mut st = self.state.lock().unwrap();
            st.muted = muted;
            Self::alive_locked(&mut st)
        };
        if alive {
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["set_property", "mute", muted]), 300);
            });
        }
        muted
    }

    fn poll_once(&self) {
        let (alive, seq_before) = {
            let mut st = self.state.lock().unwrap();
            (st.ready && Self::alive_locked(&mut st), st.seek_seq)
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
            let this = self.clone();
            std::thread::spawn(move || {
                this.ipc(&json!(["seek", a, "absolute", "exact"]), 300);
                this.ipc(&json!(["set_property", "pause", false]), 300);
            });
        }
    }

    pub fn stop_and_close(&self) {
        let proc_opt = {
            let mut st = self.state.lock().unwrap();
            st.shutdown = true;
            st.load_gen += 1;
            st.ready = false;
            st.playing = false;
            st.proc.take()
        };
        self.signal_poll();
        if let Some(mut child) = proc_opt {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = self.ipc(&json!(["quit"]), 250);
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
        let _ = std::fs::remove_file(&self.sock_path);
    }
}
