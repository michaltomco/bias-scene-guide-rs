use crate::song_catalog::parse_midi_program_changes;
use crate::util::{bias_lib_dir, home_dir, midi_file_path, mtime_secs};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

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
                    if let Some(cc) = cc_w().get(&sc).copied() {
                        if still_current() {
                            sink_w(MidiMessage::SceneCC { scene: sc, cc });
                        }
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
                            if wait_remaining(&mut settle_deadline) {
                                if let Some(sc) = target.local_scene {
                                    emit_scene(sc);
                                }
                            }
                        } else if let Some(pc) = pc_w().get(&target.preset_uuid).copied() {
                            if still_current() {
                                sink_w(MidiMessage::ProgramChange(pc));
                                last_preset = Some(target.preset_uuid.clone());
                                {
                                    let mut st = sh.lock.lock().unwrap();
                                    st.last_dispatched_preset = last_preset.clone();
                                }
                                settle_deadline = Some(Instant::now() + settle_delay);
                                if wait_remaining(&mut settle_deadline) {
                                    if let Some(sc) = target.local_scene {
                                        emit_scene(sc);
                                    }
                                }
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
                Arc::new(load_preset_pc_map),
                Arc::new(load_scene_cc_map),
                Arc::new(dispatch_aseqsend),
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

    #[cfg(test)]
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

static CC_CACHE: Mutex<(Option<u64>, Option<HashMap<i32, u8>>)> = Mutex::new((None, None));
static PC_CACHE: Mutex<(Option<u64>, Option<HashMap<String, u8>>)> = Mutex::new((None, None));

pub fn load_scene_cc_map() -> HashMap<i32, u8> {
    let p = midi_file_path();
    let mt = mtime_secs(&p);
    if let Ok(guard) = CC_CACHE.lock() {
        if guard.0 == mt {
            if let Some(ref map) = guard.1 {
                return map.clone();
            }
        }
    }
    let mut cc_map = HashMap::from([(1, 0u8), (2, 1), (3, 2), (4, 3)]);
    if let Ok(text) = fs::read_to_string(&p) {
        if let Ok(raw) = serde_json::from_str::<Value>(&text) {
            if let Some(cn) = raw.get("control_number").and_then(|v| v.as_object()) {
                for (cc_str, actions) in cn {
                    let Ok(cc) = cc_str.parse::<i32>() else {
                        continue;
                    };
                    if !(0..=127).contains(&cc) {
                        continue;
                    }
                    let Some(arr) = actions.as_array() else {
                        continue;
                    };
                    for act in arr {
                        if let Some(s) = act.as_str() {
                            if let Some(num_s) = s.strip_prefix("switch.scene") {
                                if let Ok(sc) = num_s.parse::<i32>() {
                                    if (1..=4).contains(&sc) {
                                        cc_map.insert(sc, cc as u8);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Ok(mut guard) = CC_CACHE.lock() {
        *guard = (mt, Some(cc_map.clone()));
    }
    cc_map
}

pub fn load_preset_pc_map() -> HashMap<String, u8> {
    let p = midi_file_path();
    let mt = mtime_secs(&p);
    if let Ok(guard) = PC_CACHE.lock() {
        if guard.0 == mt {
            if let Some(ref map) = guard.1 {
                return map.clone();
            }
        }
    }
    let pc_map = fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|raw| parse_midi_program_changes(&raw))
        .unwrap_or_default();
    if let Ok(mut guard) = PC_CACHE.lock() {
        *guard = (mt, Some(pc_map.clone()));
    }
    pc_map
}

pub fn send_target(target: SwitchTarget) -> bool {
    MidiSwitcher::global().switch_to(target)
}

pub fn send_scene_midi(scene_num: i32) {
    MidiSwitcher::global().send_scene(scene_num);
}

pub fn send_preset_midi(preset_uuid: &str) -> bool {
    if preset_uuid.is_empty() {
        return false;
    }
    MidiSwitcher::global().switch_to(SwitchTarget {
        preset_uuid: preset_uuid.to_string(),
        local_scene: None,
    })
}

const JUCE_B64_ALPHA: &[u8; 64] =
    b".ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+";

pub fn decode_juce_base64(val: &str) -> Option<Vec<u8>> {
    let (_, b64) = val.split_once('.')?;
    let mut table = [255u8; 128];
    for (idx, &ch) in JUCE_B64_ALPHA.iter().enumerate() {
        table[ch as usize] = idx as u8;
    }
    let bytes = b64.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut i = 0usize;
    while i < bytes.len() {
        let end = (i + 4).min(bytes.len());
        let chunk = &bytes[i..end];
        if chunk.len() < 2 {
            break;
        }
        let mut bits: u32 = 0;
        for (j, &c) in chunk.iter().enumerate() {
            let v = if (c as usize) < 128 {
                table[c as usize]
            } else {
                255
            };
            if v == 255 {
                return None;
            }
            bits |= (v as u32) << (6 * j);
        }
        for k in 0..(chunk.len() - 1) {
            out.push(((bits >> (8 * k)) & 0xff) as u8);
        }
        i += 4;
    }
    Some(out)
}

pub fn extract_latest_edited_scene_slot(text: &str) -> Option<i32> {
    let needle = "latestEditedSceneSlot";
    let mut search = text;
    while let Some(pos) = search.find(needle) {
        let after = &search[pos + needle.len()..];
        let trimmed = after.trim_start_matches(|c: char| c == '\\' || c == '"' || c.is_whitespace());
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let num_start = after_colon.trim_start();
            let digits: String = num_start
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(slot) = digits.parse::<i32>() {
                if (0..=3).contains(&slot) {
                    return Some(slot + 1);
                }
            }
        }
        search = after;
    }
    None
}

pub fn read_preset_scene(preset_uuid: &str) -> Option<i32> {
    let uuid = preset_uuid.trim();
    if uuid.is_empty() {
        return None;
    }
    let lib = bias_lib_dir();
    let entries = fs::read_dir(&lib).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let data_path = p.join(uuid).join("data.json");
        if !data_path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&data_path).ok()?;
        let val: Value = serde_json::from_str(&text).ok()?;
        let slot = val
            .get("scenes")?
            .get("latestEditedSceneSlot")?
            .as_i64()?;
        if (0..=3).contains(&slot) {
            return Some((slot + 1) as i32);
        }
        return None;
    }
    None
}

fn read_bias_settings_scene() -> Option<i32> {
    let path = home_dir().join(
        "Games/bias-fx2/drive_c/users/steamuser/AppData/Roaming/PositiveGrid/BIAS_FX2.settings",
    );
    let xml = fs::read_to_string(&path).ok()?;
    let marker = r#"name="filterState""#;
    let idx = xml.find(marker)?;
    let after_marker = &xml[idx + marker.len()..];
    let val_marker = r#"val=""#;
    let v_start = after_marker.find(val_marker)? + val_marker.len();
    let v_rest = &after_marker[v_start..];
    let v_end = v_rest.find('"')?;
    let decoded = decode_juce_base64(&v_rest[..v_end])?;
    let text = String::from_utf8_lossy(&decoded);
    extract_latest_edited_scene_slot(&text)
}

pub fn resolve_bias_scene(preset_uuid: &str) -> i32 {
    read_preset_scene(preset_uuid)
        .or_else(read_bias_settings_scene)
        .unwrap_or(1)
}

pub fn parse_aseqdump_cc_line(line: &str) -> Option<(u8, u8)> {
    if !line.contains("Control change") {
        return None;
    }
    let ctrl_idx = line.find("controller ")?;
    let ctrl_rest = &line[ctrl_idx + "controller ".len()..];
    let ctrl_digits: String = ctrl_rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let val_idx = line.find("value ")?;
    let val_rest = &line[val_idx + "value ".len()..];
    let val_digits: String = val_rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let ctrl = ctrl_digits.parse::<u8>().ok()?;
    let val = val_digits.parse::<u8>().ok()?;
    Some((ctrl, val))
}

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

pub fn start_footswitch_scene_watcher(on_scene: impl Fn(i32) + Send + 'static) {
    std::thread::spawn(move || loop {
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
                if let Some((cc, val)) = parse_aseqdump_cc_line(&line) {
                    if val > 0 {
                        let map = load_scene_cc_map();
                        if let Some((&sc, _)) = map.iter().find(|&(_, &mapped_cc)| mapped_cc == cc) {
                            on_scene(sc);
                        }
                    }
                }
            }
        }
        let _ = child.wait();
        std::thread::sleep(Duration::from_secs(3));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_juce_base64() {
        // Encode "Hi!" (0x48, 0x69, 0x21) in JUCE little-endian 6-bit alphabet
        let data = b"Hi!";
        let bits = (data[0] as u32) | ((data[1] as u32) << 8) | ((data[2] as u32) << 16);
        let mut encoded = String::from("3.");
        for j in 0..4 {
            encoded.push(JUCE_B64_ALPHA[((bits >> (6 * j)) & 0x3f) as usize] as char);
        }
        assert_eq!(decode_juce_base64(&encoded), Some(b"Hi!".to_vec()));
        assert_eq!(decode_juce_base64("no-dot"), None);
    }

    #[test]
    fn test_extract_latest_edited_scene_slot() {
        assert_eq!(
            extract_latest_edited_scene_slot(r#"{"scenes":{"latestEditedSceneSlot":0}}"#),
            Some(1)
        );
        assert_eq!(
            extract_latest_edited_scene_slot(r#"latestEditedSceneSlot\" : 2,\n\"slot"#),
            Some(3)
        );
        assert_eq!(
            extract_latest_edited_scene_slot(r#"{"latestEditedSceneSlot":3}"#),
            Some(4)
        );
        assert_eq!(
            extract_latest_edited_scene_slot(r#"{"latestEditedSceneSlot":4}"#),
            None
        );
        assert_eq!(extract_latest_edited_scene_slot("nothing here"), None);
    }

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
    fn test_resolve_bias_scene_range() {
        let sc = resolve_bias_scene("00000000-0000-0000-0000-000000000000");
        assert!((1..=4).contains(&sc));
    }

    #[test]
    fn test_midi_switcher_serialized_cross_preset_intra_cancel_and_missing_pc() {
        use std::sync::{Arc, Mutex};
        use std::time::Instant;

        let pc_map = HashMap::from([
            ("p1".to_string(), 10u8),
            ("p2".to_string(), 11u8),
        ]);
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
            assert_eq!(log.len(), 2, "stale CC for scene 1 must be cancelled: {log:?}");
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
        assert!(events.lock().unwrap().is_empty(), "missing PC must emit nothing");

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
            assert_eq!(log.len(), 1, "only p1 PC may have gone out, never stale or wrong CC: {log:?}");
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
