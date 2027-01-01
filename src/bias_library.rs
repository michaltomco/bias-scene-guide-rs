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
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "bias_lib_test_{}_{}_{}",
                name,
                std::process::id(),
                seq
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn library(&self) -> BiasLibrary {
            let root = self.path();
            BiasLibrary::new(
                root.join("GlobalPresets"),
                root.join("midi.json"),
                root.join("BIAS_FX2.settings"),
            )
        }

        fn write_file(&self, rel: &str, contents: &str) -> PathBuf {
            let p = self.path().join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).expect("create parent");
            }
            fs::write(&p, contents).expect("write file");
            p
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn test_paths_send_sync_and_ai_bank_instrument() {
        assert_send_sync::<BiasLibrary>();

        let base = std::env::temp_dir().join("maple_bias_paths");
        let gp = base.join("gp");
        let midi = base.join("midi.json");
        let settings = base.join("BIAS_FX2.settings");
        let lib = BiasLibrary::new(gp.clone(), midi.clone(), settings.clone());
        assert_eq!(lib.global_presets_dir(), gp.as_path());
        assert_eq!(lib.midi_path(), midi.as_path());
        assert_eq!(lib.settings_path(), settings.as_path());

        let def = BiasLibrary::default_paths();
        assert!(def.global_presets_dir().ends_with("BIAS_FX2/GlobalPresets"));
        assert!(def.midi_path().ends_with("BIAS_FX2/midi.json"));
        assert!(def.settings_path().ends_with("BIAS_FX2.settings"));
        assert!(std::ptr::eq(BiasLibrary::global(), BiasLibrary::global()));

        assert_eq!(ai_bank_instrument("AI Bass"), Some("bass"));
        assert_eq!(ai_bank_instrument("  ai guitar  "), Some("guitar"));
        assert_eq!(ai_bank_instrument("Rock"), None);
    }

    #[test]
    fn test_deterministic_bank_and_preset_order_with_first_seen_uuid_dedup() {
        let dir = TestDir::new("order_dedup");
        let bank_json = json!({
            "Favorites": [],
            "LiveBanks": [
                { "bank_folder": "bank-z", "bank_name": "AI Bass", "is_factory": false, "extra": 42 },
                { "bank_folder": "bank-a", "bank_name": "Factory Rock", "is_factory": true }
            ]
        });
        dir.write_file("GlobalPresets/bank.json", &bank_json.to_string());
        dir.write_file(
            "GlobalPresets/bank-z/preset.json",
            &json!({
                "LivePresets": [
                    { "preset_name": "Zed First", "preset_uuid": "uuid-2" },
                    { "preset_name": "Alpha Second", "preset_uuid": "uuid-1" },
                    { "preset_name": "Dup In Same Bank", "preset_uuid": "uuid-2" }
                ]
            })
            .to_string(),
        );
        dir.write_file(
            "GlobalPresets/bank-a/preset.json",
            &json!({
                "LivePresets": [
                    { "preset_name": "Dup Across Bank", "preset_uuid": "uuid-1" },
                    { "preset_name": "Factory Only", "preset_uuid": "uuid-3" }
                ]
            })
            .to_string(),
        );

        let lib = dir.library();
        let banks = lib.list_banks();
        assert_eq!(banks.len(), 2);
        assert_eq!(banks[0].folder, "bank-z");
        assert_eq!(banks[0].name, "AI Bass");
        assert!(!banks[0].is_factory);
        assert_eq!(banks[0].raw.get("extra").and_then(|v| v.as_i64()), Some(42));
        assert_eq!(banks[0].presets.len(), 3);
        assert_eq!(banks[1].folder, "bank-a");
        assert_eq!(banks[1].name, "Factory Rock");
        assert!(banks[1].is_factory);

        let presets = lib.list_presets();
        assert_eq!(
            presets,
            vec![
                PresetInfo {
                    name: "Zed First".to_string(),
                    uuid: "uuid-2".to_string(),
                    bank: "AI Bass".to_string(),
                },
                PresetInfo {
                    name: "Alpha Second".to_string(),
                    uuid: "uuid-1".to_string(),
                    bank: "AI Bass".to_string(),
                },
                PresetInfo {
                    name: "Factory Only".to_string(),
                    uuid: "uuid-3".to_string(),
                    bank: "Factory Rock".to_string(),
                },
            ]
        );
    }

    fn set_file_mtime_secs(path: &Path, secs: i64) {
        let file = fs::File::options()
            .write(true)
            .open(path)
            .expect("open for set_modified");
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64);
        file.set_modified(t).expect("set_modified failed");
    }

    #[test]
    fn test_missing_files_cache_not_found_and_invalidate_on_creation() {
        let dir = TestDir::new("not_found");
        let lib = dir.library();

        // bank.json cleanly absent: returns empty, does not create dir/files
        assert!(lib.list_banks().is_empty());
        assert!(lib.list_presets().is_empty());
        assert!(!lib.global_presets_dir().exists());

        // Creating bank.json with a bank whose preset.json is absent invalidates NotFound cache
        let bank_path = dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "LiveBanks": [{ "bank_folder": "b1", "bank_name": "AI Bass" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&bank_path, 1_700_000_001);
        let banks = lib.list_banks();
        assert_eq!(banks.len(), 1);
        assert!(banks[0].presets.is_empty());
        assert!(lib.list_presets().is_empty());

        // Creating preset.json invalidates the bank's NotFound cache entry
        let p_path = dir.write_file(
            "GlobalPresets/b1/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "Clean", "preset_uuid": "u1" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&p_path, 1_700_000_002);
        let presets = lib.list_presets();
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].uuid, "u1");
    }

    #[test]
    fn test_mtime_cache_invalidation_on_bank_and_preset_change() {
        let dir = TestDir::new("mtime_invalidate");
        let bank_path = dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "LiveBanks": [{ "bank_folder": "b1", "bank_name": "AI Bass" }]
            })
            .to_string(),
        );
        let p_path = dir.write_file(
            "GlobalPresets/b1/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "V1", "preset_uuid": "u1" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&bank_path, 1_700_000_010);
        set_file_mtime_secs(&p_path, 1_700_000_010);

        let lib = dir.library();
        assert_eq!(lib.list_presets()[0].name, "V1");

        // Update preset.json with identical mtime -> cache hit returns V1
        dir.write_file(
            "GlobalPresets/b1/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "V2", "preset_uuid": "u1" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&p_path, 1_700_000_010);
        assert_eq!(lib.list_presets()[0].name, "V1");

        // Bump preset.json mtime -> cache invalidates and returns V2
        set_file_mtime_secs(&p_path, 1_700_000_011);
        assert_eq!(lib.list_presets()[0].name, "V2");

        // Add a second bank and bump bank.json mtime -> cache invalidates
        let p2_path = dir.write_file(
            "GlobalPresets/b2/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "Lead", "preset_uuid": "u2" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&p2_path, 1_700_000_012);
        dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "LiveBanks": [
                    { "bank_folder": "b1", "bank_name": "AI Bass" },
                    { "bank_folder": "b2", "bank_name": "AI Guitar" }
                ]
            })
            .to_string(),
        );
        set_file_mtime_secs(&bank_path, 1_700_000_012);
        let presets = lib.list_presets();
        assert_eq!(presets.len(), 2);
        assert_eq!(presets[1].name, "Lead");
        assert_eq!(presets[1].bank, "AI Guitar");
    }

    #[test]
    fn test_corrupt_json_not_cached_and_recovers_with_same_mtime() {
        let dir = TestDir::new("corrupt_recovery");
        let bank_path = dir.write_file("GlobalPresets/bank.json", "{not valid json");
        set_file_mtime_secs(&bank_path, 1_700_000_020);

        let lib = dir.library();
        assert!(lib.list_presets().is_empty());

        // Fix bank.json with the exact same mtime -> must recover because error was not cached
        dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "LiveBanks": [
                    { "bank_folder": "good", "bank_name": "AI Bass" },
                    { "bank_folder": "bad", "bank_name": "AI Guitar" }
                ]
            })
            .to_string(),
        );
        set_file_mtime_secs(&bank_path, 1_700_000_020);
        let good_p = dir.write_file(
            "GlobalPresets/good/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "Good", "preset_uuid": "ug" }]
            })
            .to_string(),
        );
        let bad_p = dir.write_file("GlobalPresets/bad/preset.json", "{corrupt");
        set_file_mtime_secs(&good_p, 1_700_000_020);
        set_file_mtime_secs(&bad_p, 1_700_000_020);

        // Good bank still loads; corrupt sibling returns empty presets and prevents caching
        let first = lib.list_presets();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].uuid, "ug");

        // Fix bad preset.json with identical mtime -> must recover immediately
        dir.write_file(
            "GlobalPresets/bad/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "Recovered", "preset_uuid": "ub" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&bad_p, 1_700_000_020);

        let second = lib.list_presets();
        assert_eq!(second.len(), 2);
        assert_eq!(second[1].uuid, "ub");
        assert_eq!(second[1].name, "Recovered");
    }

    #[test]
    fn test_parse_midi_program_changes_filters_valid_entries() {
        let raw = json!({
            "program_change": {
                "0": [{ "behavior": "preset.goto", "preset_id": "p-zero" }],
                "127": [{ "behavior": "preset.goto", "preset_id": "p-max" }],
                "128": [{ "behavior": "preset.goto", "preset_id": "p-too-high" }],
                "-1": [{ "behavior": "preset.goto", "preset_id": "p-neg" }],
                "not-a-num": [{ "behavior": "preset.goto", "preset_id": "p-nan" }],
                "5": [
                    { "behavior": "bank.next", "preset_id": "p-wrong-behavior" },
                    { "behavior": "preset.goto", "preset_id": "" },
                    { "behavior": "preset.goto", "preset_id": "p-five" }
                ],
                "6": "not-an-array"
            }
        });
        let parsed = parse_midi_program_changes(&raw);
        assert_eq!(
            parsed,
            HashMap::from([
                ("p-zero".to_string(), 0u8),
                ("p-max".to_string(), 127u8),
                ("p-five".to_string(), 5u8),
            ])
        );
        assert!(parse_midi_program_changes(&json!({})).is_empty());
    }

    #[test]
    fn test_scene_cc_and_preset_pc_defaults_overrides_mtime_and_corrupt_recovery() {
        let dir = TestDir::new("midi_cc_pc");
        let lib = dir.library();
        let default_cc = HashMap::from([(1, 0u8), (2, 1), (3, 2), (4, 3)]);

        // Missing midi.json quietly returns safe defaults
        assert_eq!(lib.load_scene_cc_map(), default_cc);
        assert!(lib.load_preset_pc_map().is_empty());

        // Valid midi.json overrides scene CCs and loads preset PCs
        let midi_path = dir.write_file(
            "midi.json",
            &json!({
                "control_number": {
                    "21": ["switch.scene1"],
                    "22": ["switch.scene3"],
                    "99": ["switch.scene5"],
                    "128": ["switch.scene2"],
                    "bad": ["switch.scene4"]
                },
                "program_change": {
                    "7": [{ "behavior": "preset.goto", "preset_id": "u1" }]
                }
            })
            .to_string(),
        );
        set_file_mtime_secs(&midi_path, 1_700_000_100);
        assert_eq!(
            lib.load_scene_cc_map(),
            HashMap::from([(1, 21u8), (2, 1), (3, 22), (4, 3)])
        );
        assert_eq!(
            lib.load_preset_pc_map(),
            HashMap::from([("u1".to_string(), 7u8)])
        );

        // Same mtime and identical byte length/inode serves cached values
        dir.write_file(
            "midi.json",
            &json!({
                "control_number": {
                    "30": ["switch.scene1"],
                    "31": ["switch.scene3"],
                    "99": ["switch.scene5"],
                    "128": ["switch.scene2"],
                    "bad": ["switch.scene4"]
                },
                "program_change": {
                    "9": [{ "behavior": "preset.goto", "preset_id": "u2" }]
                }
            })
            .to_string(),
        );
        set_file_mtime_secs(&midi_path, 1_700_000_100);
        assert_eq!(
            lib.load_scene_cc_map(),
            HashMap::from([(1, 21u8), (2, 1), (3, 22), (4, 3)])
        );
        assert_eq!(
            lib.load_preset_pc_map(),
            HashMap::from([("u1".to_string(), 7u8)])
        );

        // Bumping mtime invalidates both caches
        set_file_mtime_secs(&midi_path, 1_700_000_101);
        assert_eq!(
            lib.load_scene_cc_map(),
            HashMap::from([(1, 30u8), (2, 1), (3, 31), (4, 3)])
        );
        assert_eq!(
            lib.load_preset_pc_map(),
            HashMap::from([("u2".to_string(), 9u8)])
        );

        // Corrupt midi.json returns defaults and does NOT poison either cache
        dir.write_file("midi.json", "{not valid json");
        set_file_mtime_secs(&midi_path, 1_700_000_102);
        assert_eq!(lib.load_scene_cc_map(), default_cc);
        assert!(lib.load_preset_pc_map().is_empty());

        // Fixing midi.json with identical mtime recovers immediately
        dir.write_file(
            "midi.json",
            &json!({
                "control_number": { "40": ["switch.scene4"] },
                "program_change": {
                    "12": [{ "behavior": "preset.goto", "preset_id": "u-rec" }]
                }
            })
            .to_string(),
        );
        set_file_mtime_secs(&midi_path, 1_700_000_102);
        assert_eq!(
            lib.load_scene_cc_map(),
            HashMap::from([(1, 0u8), (2, 1), (3, 2), (4, 40)])
        );
        assert_eq!(
            lib.load_preset_pc_map(),
            HashMap::from([("u-rec".to_string(), 12u8)])
        );
    }

    fn encode_juce_base64(data: &[u8]) -> String {
        let mut out = format!("{}.", data.len());
        let mut i = 0;
        while i < data.len() {
            let chunk = &data[i..(i + 3).min(data.len())];
            let mut bits: u32 = 0;
            for (k, &b) in chunk.iter().enumerate() {
                bits |= (b as u32) << (8 * k);
            }
            for j in 0..(chunk.len() + 1) {
                out.push(JUCE_B64_ALPHA[((bits >> (6 * j)) & 0x3f) as usize] as char);
            }
            i += 3;
        }
        out
    }

    #[test]
    fn test_decode_juce_base64() {
        let encoded = encode_juce_base64(b"Hi!");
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
    fn test_resolve_bias_scene_priority_and_corrupt_fallback() {
        let dir = TestDir::new("resolve_scene");
        let lib = dir.library();

        // Neither data.json nor BIAS_FX2.settings exists -> quietly defaults to 1
        assert_eq!(lib.resolve_bias_scene("missing-uuid"), 1);
        assert_eq!(lib.resolve_bias_scene(""), 1);

        // Write BIAS_FX2.settings with slot 2 (-> scene 3)
        let encoded_slot2 = encode_juce_base64(br#"{"scenes":{"latestEditedSceneSlot":2}}"#);
        dir.write_file(
            "BIAS_FX2.settings",
            &format!(r#"<VALUE name="filterState" val="{encoded_slot2}"/>"#),
        );
        assert_eq!(lib.resolve_bias_scene("missing-uuid"), 3);

        // Preset data.json with slot 3 (-> scene 4) takes priority over BIAS_FX2.settings
        dir.write_file(
            "GlobalPresets/bank-a/u1/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 3 } }).to_string(),
        );
        assert_eq!(lib.resolve_bias_scene("u1"), 4);

        // Corrupt data.json falls back to BIAS_FX2.settings (-> scene 3)
        dir.write_file("GlobalPresets/bank-a/u-bad/data.json", "{corrupt");
        assert_eq!(lib.resolve_bias_scene("u-bad"), 3);

        // Out-of-range slot in data.json falls back to BIAS_FX2.settings (-> scene 3)
        dir.write_file(
            "GlobalPresets/bank-a/u-oob/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 9 } }).to_string(),
        );
        assert_eq!(lib.resolve_bias_scene("u-oob"), 3);

        // Corrupt BIAS_FX2.settings falls back to 1
        dir.write_file(
            "BIAS_FX2.settings",
            r#"<VALUE name="filterState" val="bad"/>"#,
        );
        assert_eq!(lib.resolve_bias_scene("missing-uuid"), 1);
        // Valid data.json still wins even when BIAS_FX2.settings is corrupt
        assert_eq!(lib.resolve_bias_scene("u1"), 4);
    }

    #[test]
    fn test_strict_read_bank_file_and_bank_presets() {
        let dir = TestDir::new("strict_reads");
        let lib = dir.library();

        // Missing bank.json returns Ok(None), not Err
        assert_eq!(lib.read_bank_file().unwrap(), None);
        assert_eq!(lib.read_bank_presets("b1", "AI Bass").unwrap(), None);

        // Corrupt bank.json returns Err
        dir.write_file("GlobalPresets/bank.json", "{not valid json");
        let err = lib.read_bank_file().unwrap_err();
        assert!(err.contains("bank.json"), "got: {err}");

        // Valid JSON missing LiveBanks array returns Err
        dir.write_file(
            "GlobalPresets/bank.json",
            &json!({ "Favorites": [] }).to_string(),
        );
        let err = lib.read_bank_file().unwrap_err();
        assert!(err.contains("LiveBanks"), "got: {err}");

        // Valid bank.json returns raw value and parsed banks
        dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "Favorites": [{ "preset_uuid": "fav-1" }],
                "LiveBanks": [
                    { "bank_folder": "b1", "bank_name": "AI Bass", "is_factory": false },
                    { "bank_folder": "fac", "bank_name": "Factory", "is_factory": true }
                ]
            })
            .to_string(),
        );
        let bank_file = lib.read_bank_file().unwrap().expect("bank file present");
        assert_eq!(
            bank_file
                .raw
                .get("Favorites")
                .and_then(|v| v.as_array())
                .map(|a| a.len()),
            Some(1)
        );
        assert_eq!(bank_file.banks.len(), 2);
        assert_eq!(bank_file.banks[0].folder, "b1");
        assert_eq!(bank_file.banks[0].name, "AI Bass");
        assert!(!bank_file.banks[0].is_factory);
        assert!(bank_file.banks[1].is_factory);

        // Missing preset.json returns Ok(None)
        assert_eq!(lib.read_bank_presets("b1", "AI Bass").unwrap(), None);

        // Corrupt preset.json returns Err
        dir.write_file("GlobalPresets/b1/preset.json", "{corrupt");
        let err = lib.read_bank_presets("b1", "AI Bass").unwrap_err();
        assert!(err.contains("preset.json"), "got: {err}");

        // Missing LivePresets array returns Err
        dir.write_file("GlobalPresets/b1/preset.json", &json!({}).to_string());
        let err = lib.read_bank_presets("b1", "AI Bass").unwrap_err();
        assert!(err.contains("LivePresets"), "got: {err}");

        // Valid preset.json returns ordered PresetInfo vec
        dir.write_file(
            "GlobalPresets/b1/preset.json",
            &json!({
                "LivePresets": [
                    { "preset_name": "One", "preset_uuid": "u1" },
                    { "preset_name": "Two", "preset_uuid": "u2" }
                ]
            })
            .to_string(),
        );
        let presets = lib
            .read_bank_presets("b1", "AI Bass")
            .unwrap()
            .expect("preset file present");
        assert_eq!(
            presets,
            vec![
                PresetInfo {
                    name: "One".to_string(),
                    uuid: "u1".to_string(),
                    bank: "AI Bass".to_string(),
                },
                PresetInfo {
                    name: "Two".to_string(),
                    uuid: "u2".to_string(),
                    bank: "AI Bass".to_string(),
                },
            ]
        );
    }

    fn snapshot_tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        fn walk(base: &Path, cur: &Path, out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
            let mut entries: Vec<_> = fs::read_dir(cur)
                .expect("read dir")
                .map(|e| e.expect("dir entry").path())
                .collect();
            entries.sort();
            for p in entries {
                let rel = p.strip_prefix(base).expect("strip prefix").to_path_buf();
                if p.is_dir() {
                    out.push((rel, None));
                    walk(base, &p, out);
                } else {
                    out.push((rel, Some(fs::read(&p).expect("read file"))));
                }
            }
        }
        let mut out = Vec::new();
        if root.exists() {
            walk(root, root, &mut out);
        }
        out
    }

    #[test]
    fn test_read_only_invariant_when_absent_and_present() {
        // Absent: none of GlobalPresets/, midi.json, or BIAS_FX2.settings are created.
        let empty = TestDir::new("readonly_absent");
        let empty_lib = empty.library();
        assert!(empty_lib.list_banks().is_empty());
        assert!(empty_lib.list_presets().is_empty());
        assert_eq!(
            empty_lib.load_scene_cc_map(),
            HashMap::from([(1, 0u8), (2, 1), (3, 2), (4, 3)])
        );
        assert!(empty_lib.load_preset_pc_map().is_empty());
        assert_eq!(empty_lib.resolve_bias_scene("u1"), 1);
        assert!(!empty_lib.global_presets_dir().exists());
        assert!(!empty_lib.midi_path().exists());
        assert!(!empty_lib.settings_path().exists());

        // Present: recursive file listing and byte contents are unchanged across all reads.
        let dir = TestDir::new("readonly_present");
        dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "LiveBanks": [{ "bank_folder": "b1", "bank_name": "AI Bass", "is_factory": false }]
            })
            .to_string(),
        );
        dir.write_file(
            "GlobalPresets/b1/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "P1", "preset_uuid": "u1" }]
            })
            .to_string(),
        );
        dir.write_file(
            "GlobalPresets/b1/u1/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 2 } }).to_string(),
        );
        dir.write_file(
            "midi.json",
            &json!({
                "control_number": { "21": ["switch.scene1"] },
                "program_change": {
                    "3": [{ "behavior": "preset.goto", "preset_id": "u1" }]
                }
            })
            .to_string(),
        );
        let encoded_slot1 = encode_juce_base64(br#"{"scenes":{"latestEditedSceneSlot":1}}"#);
        dir.write_file(
            "BIAS_FX2.settings",
            &format!(r#"<VALUE name="filterState" val="{encoded_slot1}"/>"#),
        );

        let before = snapshot_tree(dir.path());
        let lib = dir.library();
        assert_eq!(lib.list_banks().len(), 1);
        assert_eq!(lib.list_presets().len(), 1);
        assert_eq!(lib.load_scene_cc_map().get(&1), Some(&21));
        assert_eq!(lib.load_preset_pc_map().get("u1"), Some(&3));
        assert_eq!(lib.resolve_bias_scene("u1"), 3);
        assert_eq!(lib.resolve_bias_scene("missing"), 2);

        let after = snapshot_tree(dir.path());
        assert_eq!(before, after);
    }

    #[test]
    fn test_same_mtime_fingerprint_cache_invalidation() {
        let dir = TestDir::new("fp_invalidate");
        let bank_path = dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "LiveBanks": [{ "bank_folder": "b1", "bank_name": "AI Bass" }]
            })
            .to_string(),
        );
        let p_path = dir.write_file(
            "GlobalPresets/b1/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "V1", "preset_uuid": "u1" }]
            })
            .to_string(),
        );
        let midi_path = dir.write_file(
            "midi.json",
            &json!({
                "control_number": { "21": ["switch.scene1"] },
                "program_change": {
                    "7": [{ "behavior": "preset.goto", "preset_id": "u1" }]
                }
            })
            .to_string(),
        );
        set_file_mtime_secs(&bank_path, 1_700_000_200);
        set_file_mtime_secs(&p_path, 1_700_000_200);
        set_file_mtime_secs(&midi_path, 1_700_000_200);

        let lib = dir.library();
        assert_eq!(lib.list_presets()[0].name, "V1");
        assert_eq!(lib.load_scene_cc_map().get(&1), Some(&21));
        assert_eq!(lib.load_preset_pc_map().get("u1"), Some(&7));

        // Same mtime, different byte length on preset.json -> must invalidate
        dir.write_file(
            "GlobalPresets/b1/preset.json",
            &json!({
                "LivePresets": [{ "preset_name": "LongerNameV2", "preset_uuid": "u1" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&p_path, 1_700_000_200);
        assert_eq!(lib.list_presets()[0].name, "LongerNameV2");

        // Same mtime, different byte length on bank.json -> must invalidate
        dir.write_file(
            "GlobalPresets/bank.json",
            &json!({
                "LiveBanks": [{ "bank_folder": "b1", "bank_name": "AI Bass Renamed" }]
            })
            .to_string(),
        );
        set_file_mtime_secs(&bank_path, 1_700_000_200);
        assert_eq!(lib.list_banks()[0].name, "AI Bass Renamed");

        // Same mtime, different byte length on midi.json -> must invalidate
        dir.write_file(
            "midi.json",
            &json!({
                "control_number": { "33": ["switch.scene1"], "34": ["switch.scene2"] },
                "program_change": {
                    "15": [{ "behavior": "preset.goto", "preset_id": "u1" }]
                }
            })
            .to_string(),
        );
        set_file_mtime_secs(&midi_path, 1_700_000_200);
        assert_eq!(lib.load_scene_cc_map().get(&1), Some(&33));
        assert_eq!(lib.load_preset_pc_map().get("u1"), Some(&15));

        // On unix: same mtime AND identical byte length via atomic rename (new inode) -> must invalidate
        #[cfg(unix)]
        {
            let tmp = dir.write_file(
                "GlobalPresets/b1/preset.json.tmp",
                &json!({
                    "LivePresets": [{ "preset_name": "LongerNameV3", "preset_uuid": "u1" }]
                })
                .to_string(),
            );
            set_file_mtime_secs(&tmp, 1_700_000_200);
            crate::util::atomic_replace_file(&tmp, &p_path).expect("atomic replace preset.json");
            set_file_mtime_secs(&p_path, 1_700_000_200);
            assert_eq!(lib.list_presets()[0].name, "LongerNameV3");
        }
    }

    #[test]
    fn test_read_preset_scene_sorted_order_and_corrupt_first_folder_fallback() {
        let dir = TestDir::new("scene_sorted_fallback");
        let lib = dir.library();

        // Corrupt JSON in lexicographically earlier folder falls through to valid later folder
        dir.write_file("GlobalPresets/01-corrupt/u1/data.json", "{corrupt");
        dir.write_file(
            "GlobalPresets/02-valid/u1/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 2 } }).to_string(),
        );
        assert_eq!(lib.read_preset_scene("u1"), Some(3));

        // Unreadable data.json (directory) in earlier folder falls through to valid later folder
        fs::create_dir_all(dir.path().join("GlobalPresets/00-unreadable/u2/data.json"))
            .expect("create unreadable dir");
        dir.write_file(
            "GlobalPresets/01-valid/u2/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 1 } }).to_string(),
        );
        assert_eq!(lib.read_preset_scene("u2"), Some(2));

        // Out-of-range slot in earlier folder falls through to valid later folder
        dir.write_file(
            "GlobalPresets/01-badslot/u3/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 9 } }).to_string(),
        );
        dir.write_file(
            "GlobalPresets/02-valid/u3/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 0 } }).to_string(),
        );
        assert_eq!(lib.read_preset_scene("u3"), Some(1));

        // Two valid folders: deterministically picks lexicographically first bank folder
        dir.write_file(
            "GlobalPresets/bank-b/u4/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 3 } }).to_string(),
        );
        dir.write_file(
            "GlobalPresets/bank-a/u4/data.json",
            &json!({ "scenes": { "latestEditedSceneSlot": 1 } }).to_string(),
        );
        assert_eq!(lib.read_preset_scene("u4"), Some(2));
    }

    #[test]
    fn test_find_plain_dry_preset() {
        let mk = |name: &str, uuid: &str| PresetInfo {
            name: name.to_string(),
            uuid: uuid.to_string(),
            bank: "AI Bass".to_string(),
        };
        let empty: Vec<PresetInfo> = vec![];
        assert!(find_plain_dry_preset(&empty).is_none());

        let only_other = vec![mk(
            "Justin Chancellor",
            "09F278F7-0000-0000-0000-000000000000",
        )];
        assert!(find_plain_dry_preset(&only_other).is_none());

        let by_uuid_lower = vec![mk(
            "Custom Name",
            &PLAIN_DRY_PRESET_UUID.to_ascii_lowercase(),
        )];
        assert_eq!(
            find_plain_dry_preset(&by_uuid_lower).map(|p| p.uuid.as_str()),
            Some(PLAIN_DRY_PRESET_UUID.to_ascii_lowercase().as_str())
        );

        let by_name = vec![mk("Dry DI", "11111111-1111-1111-1111-111111111111")];
        assert_eq!(
            find_plain_dry_preset(&by_name).map(|p| p.name.as_str()),
            Some("Dry DI")
        );

        let both = vec![
            mk("Plain Dry DI", "22222222-2222-2222-2222-222222222222"),
            mk("Renamed Dry", PLAIN_DRY_PRESET_UUID),
        ];
        assert_eq!(
            find_plain_dry_preset(&both).map(|p| p.uuid.as_str()),
            Some(PLAIN_DRY_PRESET_UUID)
        );
    }
}
