use crate::song_store::parse_midi_program_changes;
use crate::util::{midi_file_path, mtime_secs};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::process::{Command, Stdio};
use std::sync::Mutex;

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

pub fn send_scene_midi(scene_num: i32) {
    let Some(cc) = load_scene_cc_map().get(&scene_num).copied() else {
        return;
    };
    std::thread::spawn(move || {
        let _ = Command::new("/usr/bin/aseqsend")
            .args(["-p", "Midi Through:0", &format!("B0 {:02X} 7F", cc)])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

pub fn send_preset_midi(preset_uuid: &str) -> bool {
    let Some(pc) = load_preset_pc_map().get(preset_uuid).copied() else {
        return false;
    };
    std::thread::spawn(move || {
        let _ = Command::new("/usr/bin/aseqsend")
            .args(["-p", "Midi Through:0", &format!("C0 {:02X}", pc)])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
    true
}
