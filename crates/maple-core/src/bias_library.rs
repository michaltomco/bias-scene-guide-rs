use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

use crate::util::{FileFingerprint, home_dir, read_json_optional};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetInfo {
    pub name: String,
    pub uuid: String,
    pub bank: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BankInfo {
    pub folder: String,
    pub name: String,
    pub is_factory: bool,
    pub raw: Value,
    pub presets: Vec<PresetInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BankFile {
    pub raw: Value,
    pub banks: Vec<BankInfo>,
}

fn parse_bank_entry(b: &Value) -> Option<BankInfo> {
    let folder = b.get("bank_folder").and_then(|v| v.as_str())?;
    let name = b
        .get("bank_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let is_factory = b
        .get("is_factory")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(BankInfo {
        folder: folder.to_string(),
        name,
        is_factory,
        raw: b.clone(),
        presets: Vec::new(),
    })
}

fn parse_live_presets(pval: &Value, bank_name: &str) -> Option<Vec<PresetInfo>> {
    let items = pval.get("LivePresets").and_then(|v| v.as_array())?;
    let mut presets = Vec::with_capacity(items.len());
    for item in items {
        let Some(pname) = item.get("preset_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(puuid) = item.get("preset_uuid").and_then(|v| v.as_str()) else {
            continue;
        };
        presets.push(PresetInfo {
            name: pname.to_string(),
            uuid: puuid.to_string(),
            bank: bank_name.to_string(),
        });
    }
    Some(presets)
}

type LibrarySig = (
    Option<FileFingerprint>,
    Vec<(String, Option<FileFingerprint>)>,
);

struct CachedLibrary {
    sig: LibrarySig,
    banks: Vec<BankInfo>,
}

pub const PLAIN_DRY_PRESET_UUID: &str = "E7A4C2B0-1D8F-4A92-9E3B-6C5F0D2A1B8E";

pub fn find_plain_dry_preset(presets: &[PresetInfo]) -> Option<&PresetInfo> {
    presets
        .iter()
        .find(|p| p.uuid.eq_ignore_ascii_case(PLAIN_DRY_PRESET_UUID))
        .or_else(|| {
            presets.iter().find(|p| {
                matches!(
                    p.name.trim().to_ascii_lowercase().as_str(),
                    "plain dry di" | "plain dry" | "dry di"
                )
            })
        })
}

pub fn ai_bank_instrument(bank_name: &str) -> Option<&'static str> {
    match bank_name.trim().to_ascii_lowercase().as_str() {
        "ai bass" => Some("bass"),
        "ai guitar" => Some("guitar"),
        _ => None,
    }
}

pub fn parse_midi_program_changes(raw_midi: &Value) -> HashMap<String, u8> {
    let mut out = HashMap::new();
    let Some(pc_map) = raw_midi.get("program_change").and_then(|v| v.as_object()) else {
        return out;
    };
    for (pc_str, actions) in pc_map {
        let Ok(pc) = pc_str.parse::<i32>() else {
            continue;
        };
        if !(0..=127).contains(&pc) {
            continue;
        }
        let Some(arr) = actions.as_array() else {
            continue;
        };
        for act in arr {
            if act.get("behavior").and_then(|v| v.as_str()) == Some("preset.goto")
                && let Some(pid) = act.get("preset_id").and_then(|v| v.as_str())
                && !pid.is_empty()
            {
                out.insert(pid.to_string(), pc as u8);
            }
        }
    }
    out
}

pub fn is_bias_process_running() -> bool {
    #[cfg(unix)]
    {
        Command::new("pgrep")
            .args(["-fi", r"BIAS FX 2_x64\.exe"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|st| st.success())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        find_bias_process_id().is_some()
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

#[cfg(windows)]
pub fn find_bias_process_id() -> Option<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = None;
    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case("BIAS FX 2_x64.exe") {
                found = Some(entry.th32ProcessID);
                break;
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snap);
    }
    found
}

fn default_scene_cc_map() -> HashMap<i32, u8> {
    HashMap::from([(1, 0u8), (2, 1), (3, 2), (4, 3)])
}

fn parse_scene_cc_map(raw_midi: &Value) -> HashMap<i32, u8> {
    let mut cc_map = default_scene_cc_map();
    let Some(cn) = raw_midi.get("control_number").and_then(|v| v.as_object()) else {
        return cc_map;
    };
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
            if let Some(s) = act.as_str()
                && let Some(num_s) = s.strip_prefix("switch.scene")
                && let Ok(sc) = num_s.parse::<i32>()
                && (1..=4).contains(&sc)
            {
                cc_map.insert(sc, cc as u8);
            }
        }
    }
    cc_map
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
        let trimmed =
            after.trim_start_matches(|c: char| c == '\\' || c == '"' || c.is_whitespace());
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let num_start = after_colon.trim_start();
            let digits: String = num_start
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(slot) = digits.parse::<i32>()
                && (0..=3).contains(&slot)
            {
                return Some(slot + 1);
            }
        }
        search = after;
    }
    None
}

type CcMapCache = Option<(Option<FileFingerprint>, HashMap<i32, u8>)>;
type PcMapCache = Option<(Option<FileFingerprint>, HashMap<String, u8>)>;

pub struct BiasLibrary {
    global_presets_dir: PathBuf,
    midi_path: PathBuf,
    settings_path: PathBuf,
    cache: Mutex<Option<CachedLibrary>>,
    cc_cache: Mutex<CcMapCache>,
    pc_cache: Mutex<PcMapCache>,
}

impl BiasLibrary {
    pub fn new(global_presets_dir: PathBuf, midi_path: PathBuf, settings_path: PathBuf) -> Self {
        Self {
            global_presets_dir,
            midi_path,
            settings_path,
            cache: Mutex::new(None),
            cc_cache: Mutex::new(None),
            pc_cache: Mutex::new(None),
        }
    }

    pub fn default_paths() -> Self {
        #[cfg(windows)]
        {
            let home = home_dir();
            let appdata = std::env::var_os("APPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData/Roaming"));
            let global_presets_dir = home.join("Documents/PositiveGrid/BIAS_FX2/GlobalPresets");
            let midi_path = home.join("Documents/PositiveGrid/BIAS_FX2/midi.json");
            let settings_path = appdata.join("PositiveGrid/BIAS_FX2.settings");
            Self::new(global_presets_dir, midi_path, settings_path)
        }
        #[cfg(not(windows))]
        {
            let bias_root = home_dir().join("Games/bias-fx2/drive_c/users/steamuser");
            let global_presets_dir =
                bias_root.join("Documents/PositiveGrid/BIAS_FX2/GlobalPresets");
            let midi_path = bias_root.join("Documents/PositiveGrid/BIAS_FX2/midi.json");
            let settings_path = bias_root.join("AppData/Roaming/PositiveGrid/BIAS_FX2.settings");
            Self::new(global_presets_dir, midi_path, settings_path)
        }
    }

    pub fn global() -> &'static BiasLibrary {
        static INSTANCE: OnceLock<BiasLibrary> = OnceLock::new();
        INSTANCE.get_or_init(Self::default_paths)
    }

    pub fn global_presets_dir(&self) -> &Path {
        &self.global_presets_dir
    }

    pub fn midi_path(&self) -> &Path {
        &self.midi_path
    }

    #[allow(dead_code)]
    pub fn settings_path(&self) -> &Path {
        &self.settings_path
    }

    pub fn invalidate_cache(&self) {
        if let Ok(mut g) = self.cache.lock() {
            *g = None;
        }
        if let Ok(mut g) = self.cc_cache.lock() {
            *g = None;
        }
        if let Ok(mut g) = self.pc_cache.lock() {
            *g = None;
        }
    }

    fn cache_matches(&self, bank_fp: &Option<FileFingerprint>) -> Option<Vec<BankInfo>> {
        let guard = self.cache.lock().ok()?;
        let cached = guard.as_ref()?;
        if cached.sig.0 != *bank_fp {
            return None;
        }
        for (folder, expected_fp) in &cached.sig.1 {
            let pf = self.global_presets_dir.join(folder).join("preset.json");
            match FileFingerprint::try_of_path(&pf) {
                Ok(actual_fp) if actual_fp == *expected_fp => {}
                _ => return None,
            }
        }
        Some(cached.banks.clone())
    }

    pub fn read_bank_file(&self) -> Result<Option<BankFile>, String> {
        let bank_path = self.global_presets_dir.join("bank.json");
        let Some(raw) = read_json_optional(&bank_path, "BIAS bank file")? else {
            return Ok(None);
        };
        let Some(raw_banks) = raw.get("LiveBanks").and_then(|v| v.as_array()) else {
            return Err(format!(
                "BIAS bank file {} is missing LiveBanks array",
                bank_path.display()
            ));
        };
        let banks = raw_banks.iter().filter_map(parse_bank_entry).collect();
        Ok(Some(BankFile { raw, banks }))
    }

    pub fn read_bank_presets(
        &self,
        bank_folder: &str,
        bank_name: &str,
    ) -> Result<Option<Vec<PresetInfo>>, String> {
        let pf = self
            .global_presets_dir
            .join(bank_folder)
            .join("preset.json");
        let Some(pval) = read_json_optional(&pf, "BIAS preset file")? else {
            return Ok(None);
        };
        parse_live_presets(&pval, bank_name)
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "BIAS preset file {} is missing LivePresets array",
                    pf.display()
                )
            })
    }

    pub fn list_banks(&self) -> Vec<BankInfo> {
        let bank_path = self.global_presets_dir.join("bank.json");
        let bank_fp = match FileFingerprint::try_of_path(&bank_path) {
            Ok(fp) => fp,
            Err(e) => {
                eprintln!(
                    "warning: failed to stat BIAS bank file {}: {e}",
                    bank_path.display()
                );
                if let Ok(mut guard) = self.cache.lock() {
                    *guard = None;
                }
                return Vec::new();
            }
        };

        if let Some(hit) = self.cache_matches(&bank_fp) {
            return hit;
        }

        let Some(bfp) = bank_fp else {
            if let Ok(mut guard) = self.cache.lock() {
                *guard = Some(CachedLibrary {
                    sig: (None, Vec::new()),
                    banks: Vec::new(),
                });
            }
            return Vec::new();
        };

        let raw_text = match fs::read_to_string(&bank_path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if let Ok(mut guard) = self.cache.lock() {
                    *guard = None;
                }
                return Vec::new();
            }
            Err(e) => {
                eprintln!(
                    "warning: failed to read BIAS bank file {}: {e}",
                    bank_path.display()
                );
                if let Ok(mut guard) = self.cache.lock() {
                    *guard = None;
                }
                return Vec::new();
            }
        };

        let raw_val = match serde_json::from_str::<Value>(&raw_text) {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "warning: failed to parse BIAS bank file {}: {e}",
                    bank_path.display()
                );
                if let Ok(mut guard) = self.cache.lock() {
                    *guard = None;
                }
                return Vec::new();
            }
        };

        let Some(raw_banks) = raw_val.get("LiveBanks").and_then(|v| v.as_array()) else {
            eprintln!(
                "warning: BIAS bank file {} is missing LiveBanks array",
                bank_path.display()
            );
            if let Ok(mut guard) = self.cache.lock() {
                *guard = None;
            }
            return Vec::new();
        };

        let mut had_error = false;
        let mut bank_sigs = Vec::with_capacity(raw_banks.len());
        let mut banks = Vec::with_capacity(raw_banks.len());

        for b in raw_banks {
            let Some(mut bank) = parse_bank_entry(b) else {
                continue;
            };
            let pf = self
                .global_presets_dir
                .join(&bank.folder)
                .join("preset.json");

            match FileFingerprint::try_of_path(&pf) {
                Ok(None) => {
                    bank_sigs.push((bank.folder.clone(), None));
                }
                Ok(Some(pfp)) => {
                    bank_sigs.push((bank.folder.clone(), Some(pfp)));
                    match fs::read_to_string(&pf) {
                        Ok(ptxt) => match serde_json::from_str::<Value>(&ptxt) {
                            Ok(pval) => match parse_live_presets(&pval, &bank.name) {
                                Some(presets) => {
                                    bank.presets = presets;
                                }
                                None => {
                                    eprintln!(
                                        "warning: BIAS preset file {} is missing LivePresets array",
                                        pf.display()
                                    );
                                    had_error = true;
                                }
                            },
                            Err(e) => {
                                eprintln!(
                                    "warning: failed to parse BIAS preset file {}: {e}",
                                    pf.display()
                                );
                                had_error = true;
                            }
                        },
                        Err(e) if e.kind() == ErrorKind::NotFound => {
                            had_error = true;
                        }
                        Err(e) => {
                            eprintln!(
                                "warning: failed to read BIAS preset file {}: {e}",
                                pf.display()
                            );
                            had_error = true;
                        }
                    }
                }
                Err(e) => {
                    eprintln!(
                        "warning: failed to stat BIAS preset file {}: {e}",
                        pf.display()
                    );
                    had_error = true;
                }
            }

            banks.push(bank);
        }

        if let Ok(mut guard) = self.cache.lock() {
            if had_error {
                *guard = None;
            } else {
                *guard = Some(CachedLibrary {
                    sig: (Some(bfp), bank_sigs),
                    banks: banks.clone(),
                });
            }
        }

        banks
    }

    pub fn list_presets(&self) -> Vec<PresetInfo> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for bank in self.list_banks() {
            for preset in bank.presets {
                if seen.insert(preset.uuid.clone()) {
                    out.push(preset);
                }
            }
        }
        out
    }

    fn load_midi_cached<T: Clone>(
        &self,
        cache: &Mutex<Option<(Option<FileFingerprint>, T)>>,
        default_val: impl Fn() -> T,
        parse: impl Fn(&Value) -> T,
    ) -> T {
        let fp = match FileFingerprint::try_of_path(&self.midi_path) {
            Ok(m) => m,
            Err(e) => {
                eprintln!(
                    "warning: failed to stat BIAS MIDI file {}: {e}",
                    self.midi_path.display()
                );
                if let Ok(mut guard) = cache.lock() {
                    *guard = None;
                }
                return default_val();
            }
        };

        if let Ok(guard) = cache.lock()
            && let Some((ref cached_fp, ref val)) = *guard
            && *cached_fp == fp
        {
            return val.clone();
        }

        let Some(file_fp) = fp else {
            let val = default_val();
            if let Ok(mut guard) = cache.lock() {
                *guard = Some((None, val.clone()));
            }
            return val;
        };

        let text = match fs::read_to_string(&self.midi_path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if let Ok(mut guard) = cache.lock() {
                    *guard = None;
                }
                return default_val();
            }
            Err(e) => {
                eprintln!(
                    "warning: failed to read BIAS MIDI file {}: {e}",
                    self.midi_path.display()
                );
                if let Ok(mut guard) = cache.lock() {
                    *guard = None;
                }
                return default_val();
            }
        };

        let raw = match serde_json::from_str::<Value>(&text) {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "warning: failed to parse BIAS MIDI file {}: {e}",
                    self.midi_path.display()
                );
                if let Ok(mut guard) = cache.lock() {
                    *guard = None;
                }
                return default_val();
            }
        };

        let val = parse(&raw);
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((Some(file_fp), val.clone()));
        }
        val
    }

    pub fn load_scene_cc_map(&self) -> HashMap<i32, u8> {
        self.load_midi_cached(&self.cc_cache, default_scene_cc_map, parse_scene_cc_map)
    }

    pub fn load_preset_pc_map(&self) -> HashMap<String, u8> {
        self.load_midi_cached(&self.pc_cache, HashMap::new, parse_midi_program_changes)
    }

    pub fn read_preset_scene(&self, preset_uuid: &str) -> Option<i32> {
        let uuid = preset_uuid.trim();
        if uuid.is_empty() {
            return None;
        }
        let entries = match fs::read_dir(&self.global_presets_dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            Err(e) => {
                eprintln!(
                    "warning: failed to read BIAS GlobalPresets dir {}: {e}",
                    self.global_presets_dir.display()
                );
                return None;
            }
        };
        let mut bank_dirs = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(ent) => ent,
                Err(e) => {
                    eprintln!(
                        "warning: failed to read entry in BIAS GlobalPresets dir {}: {e}",
                        self.global_presets_dir.display()
                    );
                    continue;
                }
            };
            let p = entry.path();
            if p.is_dir() {
                bank_dirs.push(p);
            }
        }
        bank_dirs.sort();
        for p in bank_dirs {
            let data_path = p.join(uuid).join("data.json");
            let text = match fs::read_to_string(&data_path) {
                Ok(t) => t,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => {
                    eprintln!(
                        "warning: failed to read BIAS preset data file {}: {e}",
                        data_path.display()
                    );
                    continue;
                }
            };
            let val: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!(
                        "warning: failed to parse BIAS preset data file {}: {e}",
                        data_path.display()
                    );
                    continue;
                }
            };
            let Some(slot) = val
                .get("scenes")
                .and_then(|s| s.get("latestEditedSceneSlot"))
                .and_then(|v| v.as_i64())
            else {
                continue;
            };
            if (0..=3).contains(&slot) {
                return Some((slot + 1) as i32);
            }
        }
        None
    }

    fn read_bias_settings_scene(&self) -> Option<i32> {
        let xml = match fs::read_to_string(&self.settings_path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            Err(e) => {
                eprintln!(
                    "warning: failed to read BIAS settings file {}: {e}",
                    self.settings_path.display()
                );
                return None;
            }
        };
        let marker = r#"name="filterState""#;
        let idx = xml.find(marker)?;
        let after_marker = &xml[idx + marker.len()..];
        let val_marker = r#"val=""#;
        let v_start = after_marker.find(val_marker)? + val_marker.len();
        let v_rest = &after_marker[v_start..];
        let v_end = v_rest.find('"')?;
        let Some(decoded) = decode_juce_base64(&v_rest[..v_end]) else {
            eprintln!(
                "warning: failed to decode filterState in BIAS settings file {}",
                self.settings_path.display()
            );
            return None;
        };
        let text = String::from_utf8_lossy(&decoded);
        extract_latest_edited_scene_slot(&text)
    }

    pub fn resolve_bias_scene(&self, preset_uuid: &str) -> i32 {
        self.read_preset_scene(preset_uuid)
            .or_else(|| self.read_bias_settings_scene())
            .unwrap_or(1)
    }
}

#[cfg(test)]
#[path = "bias_library_tests.rs"]
mod tests;
