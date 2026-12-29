use super::{
    MpvState, POLL_INTERVAL_PAUSED_MS, POLL_INTERVAL_PLAYING_MS, POST_SEEK_STALE_TOLERANCE_SEC,
    PendingLoad, SharedMpv, TransportAction, clamp_speed, clamp_transpose, has_runnable_actions,
    has_runnable_dirty, transpose_ipc_cmd,
};
use crate::song_catalog::{ALL_TRACK_MODES, track_title};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) struct MpvSpawnConfig {
    pub(super) speed: f64,
    pub(super) volume: f64,
    pub(super) muted: bool,
    pub(super) transpose: i32,
}

pub(super) trait MpvTransport: Send {
    fn is_alive(&mut self) -> bool;
    fn ensure_started(
        &mut self,
        cfg: &MpvSpawnConfig,
        wait_interruptible: &dyn Fn(Duration) -> bool,
    ) -> bool;
    fn send(&mut self, command: &Value, timeout_ms: u64) -> Option<Value>;
    fn shutdown(&mut self);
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

pub(super) fn worker_loop(shared: Arc<SharedMpv>, transport: &mut dyn MpvTransport) {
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
                if has_runnable_actions(&st)
                    && let Some(action) = st.actions.pop_front()
                {
                    st.worker_busy = true;
                    break WorkerTask::Action(action);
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

fn playlist_entry_is_playing(playlist_res: Option<&Value>, entry_id: i64) -> bool {
    playlist_res
        .and_then(|r| r.get("data"))
        .and_then(|d| d.as_array())
        .is_some_and(|entries| {
            entries.iter().any(|e| {
                e.get("id").and_then(|v| v.as_i64()) == Some(entry_id)
                    && e.get("playing").and_then(|v| v.as_bool()) == Some(true)
            })
        })
}

fn track_list_has_internal_audio(track_list_res: Option<&Value>) -> bool {
    track_list_res
        .and_then(|r| r.get("data"))
        .and_then(|d| d.as_array())
        .is_some_and(|tracks| {
            tracks.iter().any(|t| {
                t.get("type").and_then(|v| v.as_str()) == Some("audio")
                    && t.get("external").and_then(|v| v.as_bool()) != Some(true)
            })
        })
}

fn resolve_mode_aids_from_track_list(
    track_list_res: Option<&Value>,
    loaded_stems: &[(String, String)],
) -> Option<HashMap<String, i64>> {
    let tracks = track_list_res
        .and_then(|r| r.get("data"))
        .and_then(|d| d.as_array())?;
    if tracks.is_empty() {
        return None;
    }

    let mut map = HashMap::new();
    for t in tracks {
        if t.get("type").and_then(|v| v.as_str()) == Some("audio")
            && t.get("external").and_then(|v| v.as_bool()) != Some(true)
            && let Some(id) = t.get("id").and_then(|v| v.as_i64())
        {
            map.insert("full".to_string(), id);
            break;
        }
    }

    for (mk, path) in loaded_stems {
        let title = track_title(mk);
        let matched = tracks
            .iter()
            .find(|t| {
                t.get("type").and_then(|v| v.as_str()) == Some("audio")
                    && t.get("external").and_then(|v| v.as_bool()) == Some(true)
                    && t.get("external-filename").and_then(|v| v.as_str()) == Some(path.as_str())
            })
            .or_else(|| {
                tracks.iter().find(|t| {
                    t.get("type").and_then(|v| v.as_str()) == Some("audio")
                        && t.get("external").and_then(|v| v.as_bool()) == Some(true)
                        && t.get("title").and_then(|v| v.as_str()) == Some(title)
                })
            });
        if let Some(id) = matched.and_then(|t| t.get("id")).and_then(|v| v.as_i64()) {
            map.insert(mk.clone(), id);
        }
    }

    (!map.is_empty()).then_some(map)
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
            transport.send(
                &json!(["set_property", "audio-pitch-correction", true]),
                300,
            );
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
    transport.send(
        &json!(["set_property", "audio-pitch-correction", true]),
        300,
    );
    transport.send(&json!(["set_property", "speed", speed]), 300);

    let Some(transpose) = take_prop_for_load(shared, load.load_gen, |st| {
        st.dirty_transpose = false;
        clamp_transpose(st.transpose)
    }) else {
        return;
    };
    transport.send(&transpose_ipc_cmd(transpose), 300);

    let Some(full_path) = load
        .tracks
        .get("full")
        .or_else(|| load.tracks.values().next())
    else {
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
    let loadfile_res = transport.send(&json!(["loadfile", full_path, "replace"]), 1500);
    let expected_entry_id = loadfile_res
        .as_ref()
        .and_then(|r| r.pointer("/data/playlist_entry_id"))
        .and_then(|v| v.as_i64());

    let mut dur = load.fallback_duration;
    for _ in 0..80 {
        if is_load_preempted(shared, load.load_gen) {
            return;
        }
        let ready_to_check_duration = match expected_entry_id {
            Some(eid) => {
                let pl = transport.send(&json!(["get_property", "playlist"]), 250);
                playlist_entry_is_playing(pl.as_ref(), eid)
            }
            None => true,
        };
        if ready_to_check_duration
            && let Some(res) = transport.send(&json!(["get_property", "duration"]), 250)
            && res.get("error").and_then(|v| v.as_str()) == Some("success")
            && let Some(d) = res.get("data").and_then(|v| v.as_f64())
            && d > 0.0
        {
            let internal_ready = match expected_entry_id {
                Some(_) => {
                    let tl = transport.send(&json!(["get_property", "track-list"]), 250);
                    track_list_has_internal_audio(tl.as_ref())
                }
                None => true,
            };
            if internal_ready {
                dur = d;
                break;
            }
        }
        let st = shared.state.lock().unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return;
        }
        let (st, _) = shared
            .cvar
            .wait_timeout(st, Duration::from_millis(25))
            .unwrap();
        if st.shutdown || st.load_gen != load.load_gen {
            return;
        }
    }

    let mut aid_map = HashMap::from([("full".to_string(), 1i64)]);
    let mut loaded_stems: Vec<(String, String)> = Vec::new();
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
        loaded_stems.push((mk.to_string(), path.clone()));
        aid_map.insert(mk.to_string(), next_aid);
        next_aid += 1;
    }

    if is_load_preempted(shared, load.load_gen) {
        return;
    }
    let track_list_res = transport.send(&json!(["get_property", "track-list"]), 300);
    if let Some(resolved) =
        resolve_mode_aids_from_track_list(track_list_res.as_ref(), &loaded_stems)
    {
        aid_map = resolved;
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
        *st.mode_aid
            .get(&st.mode)
            .or_else(|| st.mode_aid.get("full"))
            .unwrap_or(&1)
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
        transport.send(
            &json!(["set_property", "audio-pitch-correction", true]),
            300,
        );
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
        if let Some(ref r) = pos_r
            && r.get("error").and_then(|v| v.as_str()) == Some("success")
            && let Some(d) = r.get("data").and_then(|v| v.as_f64())
        {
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
        if let Some(ref r) = pause_r
            && r.get("error").and_then(|v| v.as_str()) == Some("success")
            && let Some(paused) = r.get("data").and_then(|v| v.as_bool())
        {
            st.playing = !paused;
        }
        if let Some(ref r) = eof_r
            && r.get("error").and_then(|v| v.as_str()) == Some("success")
            && let Some(eof_reached) = r.get("data").and_then(|v| v.as_bool())
        {
            if eof_reached {
                if let (Some(a), true) = (st.loop_a, st.playing) {
                    st.pos = a;
                    st.pos_mono = Instant::now();
                    st.has_pos_mono = true;
                    wrap_loop_a = Some(a);
                } else if !st.eof_latched {
                    st.eof_latched = true;
                    st.playing = false;
                    st.eof_seq += 1;
                }
            } else {
                st.eof_latched = false;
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
    use crate::mpv::{
        DEFAULT_SPEED, DEFAULT_TRANSPOSE, MAX_TRANSPOSE, MpvPlayer, push_action, transpose_af_spec,
    };
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::Mutex;

    #[test]
    fn test_transpose_coexists_with_speed_and_resets_on_load_song() {
        let (p, _fake) = make_fake_player();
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

    #[test]
    fn test_speed_quarter_rate_sent_and_preserved_across_ab_loop_changes() {
        let (p, fake) = make_fake_player();
        let tracks = BTreeMap::from([("full".to_string(), "/tmp/lick.flac".to_string())]);
        p.load_song("lick:l1", tracks, 8.0);
        p.flush();

        p.set_speed(0.25);
        p.flush();
        assert_eq!(p.speed(), 0.25);

        p.clear_ab_loop(true);
        p.flush();
        assert_eq!(p.speed(), 0.25);

        p.set_ab_loop(1.0, 4.0, false, false);
        p.flush();
        assert_eq!(p.speed(), 0.25);

        let cmds = fake.lock().unwrap().commands.clone();
        assert!(
            cmds.iter()
                .any(|c| c == &json!(["set_property", "speed", 0.25])),
            "expected speed 0.25 IPC command, got {cmds:?}"
        );
        p.stop_and_close();
    }

    type EnsureStartedHook =
        Box<dyn FnMut(&dyn Fn(Duration) -> bool, &mut FakeMpvState) -> Option<bool> + Send>;
    type SendHook = Box<dyn FnMut(&Value, &mut FakeMpvState) -> Option<Option<Value>> + Send>;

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
        on_ensure_started: Option<EnsureStartedHook>,
        on_send: Option<SendHook>,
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

        assert_eq!(
            vols,
            vec![30.0, 90.0],
            "volume burst must coalesce to latest"
        );
        assert_eq!(mutes, vec![true], "mute burst must coalesce to latest");
        assert_eq!(speeds, vec![1.25], "speed burst must coalesce to latest");
        assert_eq!(
            afs,
            vec![&json!(["af", "remove", "@transpose"])],
            "transpose burst must coalesce to latest"
        );
        assert_eq!(
            aids,
            vec![3],
            "mode burst must coalesce to latest (bass aid=3)"
        );
        p.stop_and_close();
    }

    #[test]
    fn test_worker_load_song_does_not_clobber_concurrent_property_updates() {
        let (p, fake) = make_fake_player();
        let (pause_rx, release_tx) = install_one_shot_gate(&fake, |cmd| {
            cmd == &json!(["set_property", "loop-file", "no"])
        });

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
        let (entered_rx, release_tx) =
            install_one_shot_gate(&fake, |cmd| cmd == &json!(["set_property", "volume", 65.0]));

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
        assert_eq!(
            p.snapshot().eof_seq,
            0,
            "active A-B loop wrap must not increment eof_seq"
        );
        p.stop_and_close();
    }

    #[test]
    fn test_worker_eof_seq_rising_edge_latch_and_resets() {
        let (p, fake) = make_fake_player();
        load_ready_song(&p, "song-eof-1");
        p.resume();
        p.flush();
        assert_eq!(p.snapshot().eof_seq, 0);
        assert!(p.snapshot().playing);

        // Rising edge: eof-reached=true increments eof_seq once and stops playing.
        {
            let mut fst = fake.lock().unwrap();
            fst.pause = false;
            fst.eof_reached = true;
        }
        p.trigger_poll();
        assert_eq!(p.snapshot().eof_seq, 1);
        assert!(!p.snapshot().playing);

        // Staying at eof-reached=true must NOT increment eof_seq again.
        p.trigger_poll();
        assert_eq!(p.snapshot().eof_seq, 1);

        // Clearing eof-reached=false resets the latch, so next true increments eof_seq.
        fake.lock().unwrap().eof_reached = false;
        p.trigger_poll();
        assert_eq!(p.snapshot().eof_seq, 1);
        fake.lock().unwrap().eof_reached = true;
        p.trigger_poll();
        assert_eq!(p.snapshot().eof_seq, 2);

        // seek resets eof_latched.
        p.seek(5.0);
        p.flush();
        fake.lock().unwrap().eof_reached = true;
        p.trigger_poll();
        assert_eq!(p.snapshot().eof_seq, 3);

        // set_ab_loop resets eof_latched (while paused so no wrap occurs).
        p.set_ab_loop(1.0, 10.0, false, false);
        p.flush();
        {
            let mut fst = fake.lock().unwrap();
            fst.pause = true;
            fst.eof_reached = true;
        }
        p.trigger_poll();
        assert_eq!(p.snapshot().eof_seq, 4);

        // load_song resets eof_latched while preserving monotonic eof_seq.
        load_ready_song(&p, "song-eof-2");
        fake.lock().unwrap().eof_reached = true;
        p.trigger_poll();
        assert_eq!(p.snapshot().eof_seq, 5);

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
        assert!(
            !snap.playing,
            "unexpected exit must immediately clear playing"
        );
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
        assert_eq!(
            loads,
            vec![&json!(["loadfile", "/tmp/song-b.wav", "replace"])]
        );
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

    #[test]
    fn test_load_song_waits_for_new_playlist_entry_before_adding_stems() {
        let (p, fake) = make_fake_player();
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let early_audio_add = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let entry_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let audio_adds = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let polls_c = polls.clone();
        let early_c = early_audio_add.clone();
        let ready_c = entry_ready.clone();
        let adds_c = audio_adds.clone();
        fake.lock().unwrap().on_send = Some(Box::new(move |cmd, _| {
            if cmd == &json!(["loadfile", "/tmp/pneuma/full.flac", "replace"]) {
                return Some(Some(json!({
                    "error": "success",
                    "data": { "playlist_entry_id": 2 }
                })));
            }
            if cmd == &json!(["get_property", "playlist"]) {
                let n = polls_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n < 2 {
                    return Some(Some(json!({
                        "error": "success",
                        "data": [{ "id": 1, "playing": true, "current": true }]
                    })));
                }
                ready_c.store(true, std::sync::atomic::Ordering::SeqCst);
                return Some(Some(json!({
                    "error": "success",
                    "data": [{ "id": 2, "playing": true, "current": true }]
                })));
            }
            if cmd == &json!(["get_property", "duration"]) {
                let dur = if ready_c.load(std::sync::atomic::Ordering::SeqCst) {
                    714.76
                } else {
                    364.59
                };
                return Some(Some(json!({
                    "error": "success",
                    "data": dur
                })));
            }
            if cmd == &json!(["get_property", "track-list"]) {
                if ready_c.load(std::sync::atomic::Ordering::SeqCst) {
                    return Some(Some(json!({
                        "error": "success",
                        "data": [{ "id": 1, "type": "audio", "external": false }]
                    })));
                }
                return Some(Some(json!({
                    "error": "success",
                    "data": []
                })));
            }
            if cmd[0] == json!("audio-add") {
                adds_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if !ready_c.load(std::sync::atomic::Ordering::SeqCst) {
                    early_c.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                return Some(Some(json!({ "error": "success", "data": Value::Null })));
            }
            None
        }));

        let mut tracks = BTreeMap::new();
        tracks.insert("full".to_string(), "/tmp/pneuma/full.flac".to_string());
        tracks.insert(
            "no_bass".to_string(),
            "/tmp/pneuma/no_bass.flac".to_string(),
        );
        tracks.insert("bass".to_string(), "/tmp/pneuma/bass.flac".to_string());
        p.load_song("pneuma", tracks, 714.76);
        p.flush();

        assert!(
            !early_audio_add.load(std::sync::atomic::Ordering::SeqCst),
            "must not send audio-add before playlist_entry_id 2 is actively playing"
        );
        assert_eq!(
            audio_adds.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "all stem audio-add commands must be sent after entry 2 becomes ready"
        );
        assert!(
            (p.snapshot().duration - 714.76).abs() < 0.01,
            "duration must come from new song (714.76), got {}",
            p.snapshot().duration
        );
        p.stop_and_close();
    }

    #[test]
    fn test_load_song_maps_mode_aids_from_actual_mpv_track_list() {
        let (p, fake) = make_fake_player();
        let stems_added = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let added_c = stems_added.clone();
        fake.lock().unwrap().on_send = Some(Box::new(move |cmd, _| {
            if cmd[0] == json!("loadfile") {
                return Some(Some(json!({
                    "error": "success",
                    "data": { "playlist_entry_id": 1 }
                })));
            }
            if cmd == &json!(["get_property", "playlist"]) {
                return Some(Some(json!({
                    "error": "success",
                    "data": [{ "id": 1, "playing": true, "current": true }]
                })));
            }
            if cmd[0] == json!("audio-add") {
                added_c.store(true, std::sync::atomic::Ordering::SeqCst);
                return Some(Some(json!({ "error": "success", "data": Value::Null })));
            }
            if cmd == &json!(["get_property", "track-list"]) {
                if added_c.load(std::sync::atomic::Ordering::SeqCst) {
                    return Some(Some(json!({
                        "error": "success",
                        "data": [
                            { "id": 1, "type": "audio", "external": true, "title": "No Guitar", "external-filename": "/tmp/no_guitar.wav" },
                            { "id": 2, "type": "audio", "external": false },
                            { "id": 3, "type": "audio", "external": true, "title": "No Bass", "external-filename": "/tmp/no_bass.wav" },
                            { "id": 4, "type": "audio", "external": true, "title": "Bass", "external-filename": "/tmp/bass.wav" }
                        ]
                    })));
                }
                return Some(Some(json!({
                    "error": "success",
                    "data": [{ "id": 1, "type": "audio", "external": false }]
                })));
            }
            None
        }));

        p.load_song("out-of-order", sample_tracks(), 120.0);
        p.flush();
        p.set_mode("no_bass");
        p.flush();
        p.set_mode("bass");
        p.flush();

        let aids: Vec<i64> = fake
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|c| c[0] == json!("set_property") && c[1] == json!("aid"))
            .filter_map(|c| c[2].as_i64())
            .collect();
        assert_eq!(
            aids,
            vec![2, 3, 4],
            "worker must select full=2, no_bass=3, bass=4 from actual track-list instead of hardcoded 1,2,3"
        );
        p.stop_and_close();
    }
}
