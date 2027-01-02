mod transport;
mod worker;

use crate::util::runtime_dir;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use self::transport::NamedPipeMpvTransport;
#[cfg(unix)]
use self::transport::UnixSocketMpvTransport;
use self::worker::{MpvTransport, worker_loop};

pub const MIN_SPEED: f64 = 0.25;
pub const SONG_MIN_SPEED: f64 = 0.5;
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
    eof_seq: u64,
    eof_latched: bool,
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
        self.eof_latched = false;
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
        (TransportAction::ClearAbLoop { .. }, Some(back @ TransportAction::ClearAbLoop { .. }))
        | (TransportAction::ClearAbLoop { .. }, Some(back @ TransportAction::SetAbLoop { .. })) => {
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
    #[allow(dead_code)] // Consumed by Playlist auto-next wiring in follow-up ticket #110.
    pub eof_seq: u64,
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
        #[cfg(unix)]
        {
            let sock_path = runtime_dir().join("maple-mpv.sock");
            Self::with_transport(Box::new(UnixSocketMpvTransport::new(sock_path)))
        }
        #[cfg(windows)]
        {
            let _ = runtime_dir();
            let pipe_name = self::transport::format_windows_pipe_name(std::process::id(), 1);
            Self::with_transport(Box::new(NamedPipeMpvTransport::new(pipe_name)))
        }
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
                eof_seq: 0,
                eof_latched: false,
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
            eof_seq: st.eof_seq,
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
        st.eof_latched = false;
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

    #[allow(dead_code)] // Retained until #102 removes legacy transport helpers.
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
            push_action(
                &mut st.actions,
                TransportAction::SetPaused { paused: !want },
            );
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
        push_action(
            &mut st.actions,
            TransportAction::SetPaused { paused: false },
        );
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
        st.eof_latched = false;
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
        st.eof_latched = false;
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

    #[allow(dead_code)] // Retained until #102 removes legacy transport helpers.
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

impl Default for MpvPlayer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_speed_bounds_and_non_finite() {
        assert_eq!(clamp_speed(1.0), 1.0);
        assert_eq!(clamp_speed(0.25), 0.25);
        assert_eq!(clamp_speed(0.2), MIN_SPEED);
        assert_eq!(clamp_speed(1.5), MAX_SPEED);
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
            eof_seq: 0,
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
            Some(
                "@transpose:rubberband=engine=finer:formant=preserved:pitch-scale=0.94387431"
                    .to_string()
            )
        );
        assert_eq!(
            transpose_af_spec(12),
            Some(
                "@transpose:rubberband=engine=finer:formant=preserved:pitch-scale=2.00000000"
                    .to_string()
            )
        );
        assert_eq!(
            transpose_af_spec(-24),
            Some(
                "@transpose:rubberband=engine=finer:formant=preserved:pitch-scale=0.50000000"
                    .to_string()
            )
        );
    }
}
