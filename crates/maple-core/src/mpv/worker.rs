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

fn ipc_data_array(res: Option<&Value>) -> Option<&[Value]> {
    res.and_then(|r| r.get("data"))
        .and_then(|d| d.as_array())
        .map(Vec::as_slice)
}

fn is_audio_track_external(track: &Value, expected_external: bool) -> bool {
    track.get("type").and_then(|v| v.as_str()) == Some("audio")
        && (track.get("external").and_then(|v| v.as_bool()) == Some(true)) == expected_external
}

fn playlist_entry_is_playing(playlist_res: Option<&Value>, entry_id: i64) -> bool {
    ipc_data_array(playlist_res).is_some_and(|entries| {
        entries.iter().any(|e| {
            e.get("id").and_then(|v| v.as_i64()) == Some(entry_id)
                && e.get("playing").and_then(|v| v.as_bool()) == Some(true)
        })
    })
}

fn track_list_has_internal_audio(track_list_res: Option<&Value>) -> bool {
    ipc_data_array(track_list_res)
        .is_some_and(|tracks| tracks.iter().any(|t| is_audio_track_external(t, false)))
}

fn resolve_mode_aids_from_track_list(
    track_list_res: Option<&Value>,
    loaded_stems: &[(String, String)],
) -> Option<HashMap<String, i64>> {
    let tracks = ipc_data_array(track_list_res)?;
    if tracks.is_empty() {
        return None;
    }

    let mut map = HashMap::new();
    for t in tracks {
        if is_audio_track_external(t, false)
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
                is_audio_track_external(t, true)
                    && t.get("external-filename").and_then(|v| v.as_str()) == Some(path.as_str())
            })
            .or_else(|| {
                tracks.iter().find(|t| {
                    is_audio_track_external(t, true)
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
        if ready_to_check_duration && is_load_preempted(shared, load.load_gen) {
            return;
        }
        if ready_to_check_duration
            && let Some(res) = transport.send(&json!(["get_property", "duration"]), 250)
            && res.get("error").and_then(|v| v.as_str()) == Some("success")
            && let Some(d) = res.get("data").and_then(|v| v.as_f64())
            && d > 0.0
        {
            if expected_entry_id.is_some() && is_load_preempted(shared, load.load_gen) {
                return;
            }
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
#[path = "worker_tests.rs"]
mod tests;
