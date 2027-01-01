use crate::bias_library::BiasLibrary;
use std::collections::HashMap;
#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

static MIDI_OUTPUT_PORT_OVERRIDE: OnceLock<Mutex<String>> = OnceLock::new();

#[allow(dead_code)]
pub fn set_midi_output_port(port: String) {
    let lock = MIDI_OUTPUT_PORT_OVERRIDE.get_or_init(|| Mutex::new(String::new()));
    if let Ok(mut g) = lock.lock() {
        *g = port.trim().to_string();
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn configured_midi_output_port() -> String {
    MIDI_OUTPUT_PORT_OVERRIDE
        .get_or_init(|| Mutex::new(String::new()))
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn select_midi_out_port(available: &[String], preferred: &str) -> Option<usize> {
    let pref = preferred.trim().to_ascii_lowercase();
    if !pref.is_empty() {
        if let Some(idx) = available
            .iter()
            .position(|name| name.to_ascii_lowercase() == pref)
        {
            return Some(idx);
        }
        return available
            .iter()
            .position(|name| name.to_ascii_lowercase().contains(&pref));
    }
    for hint in ["maple midi", "loopmidi", "midi through"] {
        if let Some(idx) = available
            .iter()
            .position(|name| name.to_ascii_lowercase().contains(hint))
        {
            return Some(idx);
        }
    }
    None
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_raw_midi_cc(bytes: &[u8]) -> Option<(u8, u8)> {
    if bytes.len() >= 3 && (bytes[0] & 0xF0) == 0xB0 {
        Some((bytes[1] & 0x7F, bytes[2] & 0x7F))
    } else {
        None
    }
}

#[cfg(windows)]
pub fn list_midi_output_ports() -> Vec<String> {
    let Ok(midi_out) = midir::MidiOutput::new("Maple") else {
        return Vec::new();
    };
    midi_out
        .ports()
        .into_iter()
        .filter_map(|p| midi_out.port_name(&p).ok())
        .collect()
}

#[cfg(windows)]
pub fn has_virtual_midi_output_port(preferred: &str) -> bool {
    let ports = list_midi_output_ports();
    select_midi_out_port(&ports, preferred).is_some()
}

pub const DEFAULT_SETTLE_DELAY: Duration = Duration::from_millis(200);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchTarget {
    pub preset_uuid: String,
    pub local_scene: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MidiMessage {
    ProgramChange(u8),
    SceneCC { scene: i32, cc: u8 },
}

enum SwitchCommand {
    Target(SwitchTarget),
    CurrentPresetScene(i32),
}

struct WorkerState {
    seq: u64,
    pending: Option<(u64, SwitchCommand)>,
    busy: bool,
    stop: bool,
    last_dispatched_preset: Option<String>,
}

struct SharedWorker {
    lock: Mutex<WorkerState>,
    cvar: Condvar,
}

pub struct MidiSwitcher {
    shared: Arc<SharedWorker>,
    pc_lookup: Arc<dyn Fn() -> HashMap<String, u8> + Send + Sync>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl MidiSwitcher {
    pub fn new(
        settle_delay: Duration,
        pc_lookup: Arc<dyn Fn() -> HashMap<String, u8> + Send + Sync>,
        cc_lookup: Arc<dyn Fn() -> HashMap<i32, u8> + Send + Sync>,
        sink: Arc<dyn Fn(MidiMessage) + Send + Sync>,
    ) -> Self {
        let shared = Arc::new(SharedWorker {
            lock: Mutex::new(WorkerState {
                seq: 0,
                pending: None,
                busy: false,
                stop: false,
                last_dispatched_preset: None,
            }),
            cvar: Condvar::new(),
        });
        let sh = shared.clone();
        let pc_w = pc_lookup.clone();
        let cc_w = cc_lookup;
        let sink_w = sink;
        let worker = std::thread::spawn(move || {
            let mut last_preset: Option<String> = None;
            let mut settle_deadline: Option<Instant> = None;

            loop {
                let (my_gen, cmd) = {
                    let mut st = sh.lock.lock().unwrap();
                    loop {
                        if let Some(item) = st.pending.take() {
                            st.busy = true;
                            break item;
                        }
                        if st.stop {
                            return;
                        }
                        st = sh.cvar.wait(st).unwrap();
                    }
                };

                let wait_remaining = |deadline: &mut Option<Instant>| -> bool {
                    while let Some(dl) = *deadline {
                        let now = Instant::now();
                        if now >= dl {
                            *deadline = None;
                            return true;
                        }
                        let rem = dl.duration_since(now);
                        let st = sh.lock.lock().unwrap();
                        if st.seq != my_gen || st.stop {
                            return false;
                        }
                        let (st, _) = sh.cvar.wait_timeout(st, rem).unwrap();
                        if st.seq != my_gen || st.stop {
                            return false;
                        }
                    }
                    true
                };

                let still_current = || {
                    let st = sh.lock.lock().unwrap();
                    st.seq == my_gen && !st.stop
                };

                let emit_scene = |sc: i32| {
                    if let Some(cc) = cc_w().get(&sc).copied()
                        && still_current()
                    {
                        sink_w(MidiMessage::SceneCC { scene: sc, cc });
                    }
                };

                match cmd {
                    SwitchCommand::CurrentPresetScene(sc) => {
                        if wait_remaining(&mut settle_deadline) {
                            emit_scene(sc);
                        }
                    }
                    SwitchCommand::Target(target) => {
                        let same_preset =
                            last_preset.as_deref() == Some(target.preset_uuid.as_str());
                        if same_preset {
                            if wait_remaining(&mut settle_deadline)
                                && let Some(sc) = target.local_scene
                            {
                                emit_scene(sc);
                            }
                        } else if let Some(pc) = pc_w().get(&target.preset_uuid).copied()
                            && still_current()
                        {
                            sink_w(MidiMessage::ProgramChange(pc));
                            last_preset = Some(target.preset_uuid.clone());
                            {
                                let mut st = sh.lock.lock().unwrap();
                                st.last_dispatched_preset = last_preset.clone();
                            }
                            settle_deadline = Some(Instant::now() + settle_delay);
                            if wait_remaining(&mut settle_deadline)
                                && let Some(sc) = target.local_scene
                            {
                                emit_scene(sc);
                            }
                        }
                    }
                }

                let mut st = sh.lock.lock().unwrap();
                st.busy = false;
                sh.cvar.notify_all();
            }
        });

        Self {
            shared,
            pc_lookup,
            worker: Some(worker),
        }
    }

    pub fn global() -> &'static MidiSwitcher {
        static GLOBAL: OnceLock<MidiSwitcher> = OnceLock::new();
        GLOBAL.get_or_init(|| {
            MidiSwitcher::new(
                DEFAULT_SETTLE_DELAY,
                Arc::new(|| BiasLibrary::global().load_preset_pc_map()),
                Arc::new(|| BiasLibrary::global().load_scene_cc_map()),
                Arc::new(dispatch_platform_midi),
            )
        })
    }

    pub fn switch_to(&self, target: SwitchTarget) -> bool {
        let same_preset = {
            let st = self.shared.lock.lock().unwrap();
            st.last_dispatched_preset.as_deref() == Some(target.preset_uuid.as_str())
        };
        let has_pc = same_preset || (self.pc_lookup)().contains_key(&target.preset_uuid);
        let mut st = self.shared.lock.lock().unwrap();
        st.seq = st.seq.wrapping_add(1);
        let seq = st.seq;
        st.pending = Some((seq, SwitchCommand::Target(target)));
        self.shared.cvar.notify_all();
        has_pc
    }

    pub fn send_scene(&self, scene_num: i32) {
        let mut st = self.shared.lock.lock().unwrap();
        st.seq = st.seq.wrapping_add(1);
        let seq = st.seq;
        st.pending = Some((seq, SwitchCommand::CurrentPresetScene(scene_num)));
        self.shared.cvar.notify_all();
    }

    pub fn flush(&self) {
        let mut st = self.shared.lock.lock().unwrap();
        while st.pending.is_some() || st.busy {
            st = self.shared.cvar.wait(st).unwrap();
        }
    }
}

impl Drop for MidiSwitcher {
    fn drop(&mut self) {
        {
            let mut st = self.shared.lock.lock().unwrap();
            st.stop = true;
            st.seq = st.seq.wrapping_add(1);
            self.shared.cvar.notify_all();
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

fn dispatch_platform_midi(msg: MidiMessage) {
    #[cfg(unix)]
    dispatch_aseqsend(msg);
    #[cfg(windows)]
    dispatch_winmm(msg);
}

#[cfg(unix)]
fn dispatch_aseqsend(msg: MidiMessage) {
    let payload = match msg {
        MidiMessage::ProgramChange(pc) => format!("C0 {:02X}", pc),
        MidiMessage::SceneCC { cc, .. } => format!("B0 {:02X} 7F", cc),
    };
    let _ = Command::new("/usr/bin/aseqsend")
        .args(["-p", "Midi Through:0", &payload])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
fn dispatch_winmm(msg: MidiMessage) {
    let Ok(midi_out) = midir::MidiOutput::new("Maple") else {
        return;
    };
    let ports = midi_out.ports();
    let names: Vec<String> = ports
        .iter()
        .map(|p| midi_out.port_name(p).unwrap_or_default())
        .collect();
    let pref = configured_midi_output_port();
    let Some(idx) = select_midi_out_port(&names, &pref) else {
        return;
    };
    let Ok(mut conn) = midi_out.connect(&ports[idx], "maple-out") else {
        return;
    };
    let bytes: &[u8] = match msg {
        MidiMessage::ProgramChange(pc) => &[0xC0, pc & 0x7F],
        MidiMessage::SceneCC { cc, .. } => &[0xB0, cc & 0x7F, 0x7F],
    };
    let _ = conn.send(bytes);
}

#[cfg(test)]
thread_local! {
    static CAPTURED_TARGETS: std::cell::RefCell<Option<Vec<SwitchTarget>>> = const { std::cell::RefCell::new(None) };
}

/// Observe UI dispatch without starting the MIDI worker or contacting hardware.
#[cfg(test)]
pub(crate) fn capture_targets(f: impl FnOnce()) -> Vec<SwitchTarget> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CAPTURED_TARGETS.take();
        }
    }
    let _reset = Reset;
    CAPTURED_TARGETS.set(Some(Vec::new()));
    f();
    CAPTURED_TARGETS.take().unwrap()
}

pub fn send_target(target: SwitchTarget) -> bool {
    #[cfg(test)]
    if CAPTURED_TARGETS.with_borrow_mut(|targets| {
        if let Some(targets) = targets {
            targets.push(target.clone());
            return true;
        }
        false
    }) {
        return true;
    }
    MidiSwitcher::global().switch_to(target)
}

pub fn send_scene_midi(scene_num: i32) {
    MidiSwitcher::global().send_scene(scene_num);
}

#[cfg(any(unix, test))]
pub fn parse_aseqdump_cc_line(line: &str) -> Option<(u8, u8)> {
    if !line.contains("Control change") {
        return None;
    }
    let ctrl_idx = line.find("controller ")?;
    let ctrl_rest = &line[ctrl_idx + "controller ".len()..];
    let ctrl_digits: String = ctrl_rest
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let val_idx = line.find("value ")?;
    let val_rest = &line[val_idx + "value ".len()..];
    let val_digits: String = val_rest
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let ctrl = ctrl_digits.parse::<u8>().ok()?;
    let val = val_digits.parse::<u8>().ok()?;
    Some((ctrl, val))
}

#[cfg(unix)]
fn find_footswitch_port() -> Option<String> {
    let out = Command::new("/usr/bin/aseqdump")
        .arg("-l")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fallback: Option<String> = None;
    for line in text.lines() {
        if !line.contains("FBV Express Mk II") {
            continue;
        }
        let port = line.split_whitespace().next()?.trim().to_string();
        if port.is_empty() || !port.contains(':') {
            continue;
        }
        if port.ends_with(":0") || line.contains("MIDI 1") {
            return Some(port);
        }
        if fallback.is_none() {
            fallback = Some(port);
        }
    }
    fallback
}

#[cfg(unix)]
pub fn start_footswitch_scene_watcher(on_scene: impl Fn(i32) + Send + 'static) {
    std::thread::spawn(move || {
        loop {
            let Some(port) = find_footswitch_port() else {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            };
            let mut cmd = Command::new("/usr/bin/aseqdump");
            cmd.args(["-p", &port])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            unsafe {
                cmd.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
            let Ok(mut child) = cmd.spawn() else {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            };
            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    if let Some((cc, val)) = parse_aseqdump_cc_line(&line)
                        && val > 0
                    {
                        let map = BiasLibrary::global().load_scene_cc_map();
                        if let Some((&sc, _)) = map.iter().find(|&(_, &mapped_cc)| mapped_cc == cc)
                        {
                            on_scene(sc);
                        }
                    }
                }
            }
            let _ = child.wait();
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(windows)]
pub fn start_footswitch_scene_watcher(on_scene: impl Fn(i32) + Send + 'static) {
    let cb = Arc::new(Mutex::new(on_scene));
    std::thread::spawn(move || {
        let mut active_conn: Option<(String, midir::MidiInputConnection<()>)> = None;
        loop {
            if let Ok(midi_in) = midir::MidiInput::new("Maple Footswitch") {
                let ports = midi_in.ports();
                let found = ports.into_iter().find_map(|p| {
                    let name = midi_in.port_name(&p).ok()?;
                    if name.to_ascii_lowercase().contains("fbv express mk ii") {
                        Some((name, p))
                    } else {
                        None
                    }
                });
                match (found, active_conn.as_ref().map(|(n, _)| n.as_str())) {
                    (Some((name, port)), Some(cur)) if cur == name => {
                        let _ = port;
                    }
                    (Some((name, port)), _) => {
                        active_conn = None;
                        let cb_w = cb.clone();
                        if let Ok(conn) = midi_in.connect(
                            &port,
                            "maple-footswitch",
                            move |_stamp, message, _| {
                                if let Some((cc, val)) = parse_raw_midi_cc(message)
                                    && val > 0
                                {
                                    let map = BiasLibrary::global().load_scene_cc_map();
                                    if let Some((&sc, _)) =
                                        map.iter().find(|&(_, &mapped_cc)| mapped_cc == cc)
                                        && let Ok(f) = cb_w.lock()
                                    {
                                        f(sc);
                                    }
                                }
                            },
                            (),
                        ) {
                            active_conn = Some((name, conn));
                        }
                    }
                    (None, Some(_)) => {
                        active_conn = None;
                    }
                    (None, None) => {}
                }
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_aseqdump_cc_line() {
        assert_eq!(
            parse_aseqdump_cc_line(" 28:0   Control change          0, controller 2, value 127"),
            Some((2, 127))
        );
        assert_eq!(
            parse_aseqdump_cc_line(" 28:0   Control change          0, controller 0, value 0"),
            Some((0, 0))
        );
        assert_eq!(
            parse_aseqdump_cc_line(" 28:0   Program change          0, program 3"),
            None
        );
    }

    #[test]
    fn test_select_midi_out_port_and_raw_cc() {
        let ports = vec![
            "Microsoft GS Wavetable Synth".to_string(),
            "loopMIDI Port".to_string(),
            "Maple MIDI".to_string(),
        ];
        assert_eq!(select_midi_out_port(&ports, ""), Some(2));
        assert_eq!(select_midi_out_port(&ports, "loopmidi"), Some(1));
        assert_eq!(select_midi_out_port(&ports, "missing"), None);
        assert_eq!(
            select_midi_out_port(&["Microsoft GS Wavetable Synth".to_string()], ""),
            None
        );

        assert_eq!(parse_raw_midi_cc(&[0xB0, 2, 127]), Some((2, 127)));
        assert_eq!(parse_raw_midi_cc(&[0xB3, 1, 0]), Some((1, 0)));
        assert_eq!(parse_raw_midi_cc(&[0xC0, 5]), None);
    }

    #[test]
    fn test_midi_switcher_serialized_cross_preset_intra_cancel_and_missing_pc() {
        use std::sync::{Arc, Mutex};
        use std::time::Instant;

        let pc_map = HashMap::from([("p1".to_string(), 10u8), ("p2".to_string(), 11u8)]);
        let cc_map = HashMap::from([(1, 0u8), (2, 1u8), (3, 2u8), (4, 3u8)]);
        let events: Arc<Mutex<Vec<(Instant, MidiMessage)>>> = Arc::new(Mutex::new(Vec::new()));
        let events_sink = events.clone();
        let settle = Duration::from_millis(60);

        let switcher = MidiSwitcher::new(
            settle,
            Arc::new(move || pc_map.clone()),
            Arc::new(move || cc_map.clone()),
            Arc::new(move |msg| {
                events_sink.lock().unwrap().push((Instant::now(), msg));
            }),
        );

        // 1. Cross-preset switch sends PC -> wait settle -> CC
        let ok = switcher.switch_to(SwitchTarget {
            preset_uuid: "p1".to_string(),
            local_scene: Some(2),
        });
        assert!(ok);
        switcher.flush();
        {
            let log = events.lock().unwrap();
            assert_eq!(log.len(), 2);
            assert_eq!(log[0].1, MidiMessage::ProgramChange(10));
            assert_eq!(log[1].1, MidiMessage::SceneCC { scene: 2, cc: 1 });
            assert!(
                log[1].0.duration_since(log[0].0) >= Duration::from_millis(45),
                "cross-preset CC must wait for settle delay"
            );
        }

        // 2. Intra-preset switch after settle sends instant CC with no PC
        events.lock().unwrap().clear();
        let t0 = Instant::now();
        assert!(switcher.switch_to(SwitchTarget {
            preset_uuid: "p1".to_string(),
            local_scene: Some(4),
        }));
        switcher.flush();
        {
            let log = events.lock().unwrap();
            assert_eq!(log.len(), 1);
            assert_eq!(log[0].1, MidiMessage::SceneCC { scene: 4, cc: 3 });
            assert!(
                log[0].0.duration_since(t0) < Duration::from_millis(35),
                "settled intra-preset switch must be instant"
            );
        }

        // 3. Rapid superseded request during cross-preset settle cancels stale CC
        //    and respects remaining settle before emitting the newest scene CC
        events.lock().unwrap().clear();
        assert!(switcher.switch_to(SwitchTarget {
            preset_uuid: "p2".to_string(),
            local_scene: Some(1),
        }));
        std::thread::sleep(Duration::from_millis(15));
        assert!(switcher.switch_to(SwitchTarget {
            preset_uuid: "p2".to_string(),
            local_scene: Some(3),
        }));
        switcher.flush();
        {
            let log = events.lock().unwrap();
            assert_eq!(
                log.len(),
                2,
                "stale CC for scene 1 must be cancelled: {log:?}"
            );
            assert_eq!(log[0].1, MidiMessage::ProgramChange(11));
            assert_eq!(log[1].1, MidiMessage::SceneCC { scene: 3, cc: 2 });
            assert!(
                log[1].0.duration_since(log[0].0) >= Duration::from_millis(45),
                "intra-preset change during load settle must honor remaining settle window"
            );
        }

        // 4. Missing PC aborts cleanly without sending CC to wrong preset
        events.lock().unwrap().clear();
        let ok_missing = switcher.switch_to(SwitchTarget {
            preset_uuid: "unmapped".to_string(),
            local_scene: Some(2),
        });
        assert!(!ok_missing);
        switcher.flush();
        assert!(
            events.lock().unwrap().is_empty(),
            "missing PC must emit nothing"
        );

        // 5. Missing PC during settle of p1 cancels stale CC of p1 without corrupting active preset (still p1)
        events.lock().unwrap().clear();
        assert!(switcher.switch_to(SwitchTarget {
            preset_uuid: "p1".to_string(),
            local_scene: Some(1),
        }));
        std::thread::sleep(Duration::from_millis(10));
        assert!(!switcher.switch_to(SwitchTarget {
            preset_uuid: "unmapped".to_string(),
            local_scene: Some(4),
        }));
        switcher.flush();
        {
            let log = events.lock().unwrap();
            assert_eq!(
                log.len(),
                1,
                "only p1 PC may have gone out, never stale or wrong CC: {log:?}"
            );
            assert_eq!(log[0].1, MidiMessage::ProgramChange(10));
        }

        // Subsequent settled intra-preset switch on p1 sends only CC (active preset stayed p1)
        events.lock().unwrap().clear();
        assert!(switcher.switch_to(SwitchTarget {
            preset_uuid: "p1".to_string(),
            local_scene: Some(2),
        }));
        switcher.flush();
        {
            let log = events.lock().unwrap();
            assert_eq!(log.len(), 1);
            assert_eq!(log[0].1, MidiMessage::SceneCC { scene: 2, cc: 1 });
        }
    }
}
