use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use crate::util::home_dir;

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

type LibrarySig = (Option<u64>, Vec<(String, Option<u64>)>);

struct CachedLibrary {
    sig: LibrarySig,
    banks: Vec<BankInfo>,
}

fn file_mtime_state(path: &Path) -> io::Result<Option<u64>> {
    match fs::metadata(path) {
        Ok(meta) => {
            let nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as u64);
            Ok(nanos)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn ai_bank_instrument(bank_name: &str) -> Option<&'static str> {
    match bank_name.trim().to_ascii_lowercase().as_str() {
        "ai bass" => Some("bass"),
        "ai guitar" => Some("guitar"),
        _ => None,
    }
}

pub fn is_bias_process_running() -> bool {
    Command::new("pgrep")
        .args(["-fi", r"BIAS FX 2_x64\.exe"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|st| st.success())
        .unwrap_or(false)
}

pub struct BiasLibrary {
    global_presets_dir: PathBuf,
    // Read-only paths consumed by MIDI/settings resolution (#40) and sync-data (#41).
    #[allow(dead_code)]
    midi_path: PathBuf,
    #[allow(dead_code)]
    settings_path: PathBuf,
    cache: Mutex<Option<CachedLibrary>>,
}

impl BiasLibrary {
    pub fn new(global_presets_dir: PathBuf, midi_path: PathBuf, settings_path: PathBuf) -> Self {
        Self {
            global_presets_dir,
            midi_path,
            settings_path,
            cache: Mutex::new(None),
        }
    }

    pub fn default_paths() -> Self {
        let bias_root = home_dir().join("Games/bias-fx2/drive_c/users/steamuser");
        let global_presets_dir = bias_root.join("Documents/PositiveGrid/BIAS_FX2/GlobalPresets");
        let midi_path = bias_root.join("Documents/PositiveGrid/BIAS_FX2/midi.json");
        let settings_path = bias_root.join("AppData/Roaming/PositiveGrid/BIAS_FX2.settings");
        Self::new(global_presets_dir, midi_path, settings_path)
    }

    pub fn global() -> &'static BiasLibrary {
        static INSTANCE: OnceLock<BiasLibrary> = OnceLock::new();
        INSTANCE.get_or_init(Self::default_paths)
    }

    #[allow(dead_code)]
    pub fn global_presets_dir(&self) -> &Path {
        &self.global_presets_dir
    }

    #[allow(dead_code)]
    pub fn midi_path(&self) -> &Path {
        &self.midi_path
    }

    #[allow(dead_code)]
    pub fn settings_path(&self) -> &Path {
        &self.settings_path
    }

    fn cache_matches(&self, bank_mtime: Option<u64>) -> Option<Vec<BankInfo>> {
        let guard = self.cache.lock().ok()?;
        let cached = guard.as_ref()?;
        if cached.sig.0 != bank_mtime {
            return None;
        }
        for (folder, expected_pm) in &cached.sig.1 {
            let pf = self.global_presets_dir.join(folder).join("preset.json");
            match file_mtime_state(&pf) {
                Ok(actual_pm) if actual_pm == *expected_pm => {}
                _ => return None,
            }
        }
        Some(cached.banks.clone())
    }

    pub fn list_banks(&self) -> Vec<BankInfo> {
        let bank_path = self.global_presets_dir.join("bank.json");
        let bank_mtime = match file_mtime_state(&bank_path) {
            Ok(m) => m,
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

        if let Some(hit) = self.cache_matches(bank_mtime) {
            return hit;
        }

        let Some(bm) = bank_mtime else {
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
            let Some(folder) = b.get("bank_folder").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = b
                .get("bank_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let is_factory = b
                .get("is_factory")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let pf = self.global_presets_dir.join(folder).join("preset.json");
            let mut presets = Vec::new();

            match file_mtime_state(&pf) {
                Ok(None) => {
                    bank_sigs.push((folder.to_string(), None));
                }
                Ok(Some(pm)) => {
                    bank_sigs.push((folder.to_string(), Some(pm)));
                    match fs::read_to_string(&pf) {
                        Ok(ptxt) => match serde_json::from_str::<Value>(&ptxt) {
                            Ok(pval) => match pval.get("LivePresets").and_then(|v| v.as_array()) {
                                Some(items) => {
                                    for item in items {
                                        let Some(pname) =
                                            item.get("preset_name").and_then(|v| v.as_str())
                                        else {
                                            continue;
                                        };
                                        let Some(puuid) =
                                            item.get("preset_uuid").and_then(|v| v.as_str())
                                        else {
                                            continue;
                                        };
                                        presets.push(PresetInfo {
                                            name: pname.to_string(),
                                            uuid: puuid.to_string(),
                                            bank: name.clone(),
                                        });
                                    }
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

            banks.push(BankInfo {
                folder: folder.to_string(),
                name,
                is_factory,
                raw: b.clone(),
                presets,
            });
        }

        if let Ok(mut guard) = self.cache.lock() {
            if had_error {
                *guard = None;
            } else {
                *guard = Some(CachedLibrary {
                    sig: (Some(bm), bank_sigs),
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

        let lib = BiasLibrary::new(
            PathBuf::from("/tmp/gp"),
            PathBuf::from("/tmp/midi.json"),
            PathBuf::from("/tmp/BIAS_FX2.settings"),
        );
        assert_eq!(lib.global_presets_dir(), Path::new("/tmp/gp"));
        assert_eq!(lib.midi_path(), Path::new("/tmp/midi.json"));
        assert_eq!(lib.settings_path(), Path::new("/tmp/BIAS_FX2.settings"));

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
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c_path = CString::new(path.as_os_str().as_bytes()).expect("c path");
        let ts = libc::timespec {
            tv_sec: secs,
            tv_nsec: 0,
        };
        let times = [ts, ts];
        let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) };
        assert_eq!(rc, 0, "utimensat failed for {}", path.display());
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
}
