use serde_json::Value;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return PathBuf::from(p);
        }
        if let (Some(drive), Some(path)) = (
            std::env::var_os("HOMEDRIVE").filter(|v| !v.is_empty()),
            std::env::var_os("HOMEPATH").filter(|v| !v.is_empty()),
        ) {
            let mut joined = drive;
            joined.push(path);
            return PathBuf::from(joined);
        }
        std::env::temp_dir()
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    }
}

pub fn runtime_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local).join("Maple").join("run");
        }
        std::env::temp_dir().join("maple-run")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    }
}

pub fn songs_dir_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/songs")
}

pub fn songs_file_path() -> PathBuf {
    songs_dir_path().join("songs.json")
}

pub fn state_file_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local).join("Maple").join("state.json");
        }
        home_dir().join("AppData/Local/Maple/state.json")
    }
    #[cfg(not(windows))]
    {
        home_dir().join(".local/share/bias-guide/state.json")
    }
}

pub fn instrument_profiles_file_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local)
                .join("Maple")
                .join("instrument_profiles.json");
        }
        home_dir().join("AppData/Local/Maple/instrument_profiles.json")
    }
    #[cfg(not(windows))]
    {
        home_dir().join(".local/share/bias-guide/instrument_profiles.json")
    }
}

pub fn pending_bundle_dir_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local).join("Maple").join("pending-bundle");
        }
        home_dir().join("AppData/Local/Maple/pending-bundle")
    }
    #[cfg(not(windows))]
    {
        home_dir().join(".local/share/bias-guide/pending-bundle")
    }
}

pub fn playalong_dir_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/playalong")
}

pub fn licks_dir_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/licks")
}

pub fn licks_file_path() -> PathBuf {
    licks_dir_path().join("licks.json")
}

pub fn recall_dir_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/recalls")
}

pub fn exports_dir_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/exports")
}

fn expand_home_path(raw: &str, home: &Path) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = if trimmed == "$HOME" {
        return Some(home.to_path_buf());
    } else if let Some(rest) = trimmed.strip_prefix("$HOME/") {
        return Some(home.join(rest));
    } else if let Some(rest) = trimmed.strip_prefix("${HOME}/") {
        return Some(home.join(rest));
    } else {
        PathBuf::from(trimmed)
    };
    if expanded.is_absolute() {
        Some(expanded)
    } else {
        None
    }
}

/// Parses `XDG_DOWNLOAD_DIR` from XDG `user-dirs.dirs` file content.
pub fn parse_xdg_download_dir(content: &str, home: &Path) -> Option<PathBuf> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(val) = trimmed.strip_prefix("XDG_DOWNLOAD_DIR=") {
            return expand_home_path(val, home);
        }
    }
    None
}

/// Resolves the user's Downloads directory from explicit inputs (testable seam).
pub fn resolve_downloads_dir_with(
    home: &Path,
    xdg_download_env: Option<&str>,
    xdg_config_home: Option<&Path>,
) -> PathBuf {
    if let Some(raw) = xdg_download_env
        && let Some(p) = expand_home_path(raw, home)
    {
        return p;
    }
    if let Some(cfg_home) = xdg_config_home {
        let user_dirs = cfg_home.join("user-dirs.dirs");
        if let Ok(content) = fs::read_to_string(&user_dirs)
            && let Some(p) = parse_xdg_download_dir(&content, home)
        {
            return p;
        }
    }
    home.join("Downloads")
}

/// Resolves the user's OS Downloads directory, honoring `XDG_DOWNLOAD_DIR` and
/// `~/.config/user-dirs.dirs` on Linux with fallback to `<home>/Downloads`.
pub fn downloads_dir_path() -> PathBuf {
    let home = home_dir();
    let xdg_env = std::env::var("XDG_DOWNLOAD_DIR").ok();
    #[cfg(windows)]
    {
        resolve_downloads_dir_with(&home, xdg_env.as_deref(), None)
    }
    #[cfg(not(windows))]
    {
        let cfg_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        resolve_downloads_dir_with(&home, xdg_env.as_deref(), Some(&cfg_home))
    }
}

pub fn resolve_bundled_tool(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let exe_name = if name.ends_with(".exe") {
            name.to_string()
        } else {
            format!("{name}.exe")
        };
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            for candidate in [dir.join(&exe_name), dir.join("bin").join(&exe_name)] {
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        PathBuf::from(exe_name)
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(name)
    }
}

pub fn local_timestamp_parts() -> (i32, u32, u32, u32, u32, u32) {
    #[cfg(unix)]
    {
        let t = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe {
            libc::localtime_r(&t, &mut tm);
        }
        (
            tm.tm_year + 1900,
            (tm.tm_mon + 1) as u32,
            tm.tm_mday as u32,
            tm.tm_hour as u32,
            tm.tm_min as u32,
            tm.tm_sec as u32,
        )
    }
    #[cfg(windows)]
    {
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        (
            st.wYear as i32,
            st.wMonth as u32,
            st.wDay as u32,
            st.wHour as u32,
            st.wMinute as u32,
            st.wSecond as u32,
        )
    }
}

pub fn local_timestamp_ymd_hm() -> String {
    let (y, mo, d, h, mi, _) = local_timestamp_parts();
    format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}")
}

pub fn local_timestamp_compact() -> String {
    let (y, mo, d, h, mi, s) = local_timestamp_parts();
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

pub fn local_timestamp_hms() -> String {
    let (_, _, _, h, mi, s) = local_timestamp_parts();
    format!("{h:02}:{mi:02}:{s:02}")
}

/// Formats Unix epoch seconds as UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`)
/// using Howard Hinnant's civil-from-days algorithm.
pub fn format_unix_secs_iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3_600;
    let min = (sod % 3_600) / 60;
    let sec = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

pub fn utc_timestamp_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_secs_iso(secs)
}

pub fn atomic_replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        use windows::core::PCWSTR;
        let mut src_w: Vec<u16> = src.as_os_str().encode_wide().collect();
        src_w.push(0);
        let mut dst_w: Vec<u16> = dst.as_os_str().encode_wide().collect();
        dst_w.push(0);
        let res = unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if res.is_ok() {
            return Ok(());
        }
        // Fallback if MoveFileExW failed on a locked/cross-volume path.
        if dst.exists() {
            let _ = fs::remove_file(dst);
        }
        fs::rename(src, dst)
    }
    #[cfg(not(windows))]
    {
        fs::rename(src, dst)
    }
}

#[allow(dead_code)] // Consumed by Practice Routine UI wiring in follow-up ticket #110.
pub fn routines_file_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/routines.json")
}

#[allow(dead_code)] // Consumed by Playlist UI wiring in follow-up ticket #110.
pub fn playlists_file_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/playlists.json")
}

#[cfg(any(unix, test))]
pub fn ctl_sock_path() -> PathBuf {
    runtime_dir().join("maple-ctl.sock")
}

/// Configure a child process to receive `SIGTERM` if the parent process exits on Linux.
pub fn configure_parent_death_sigterm(cmd: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    // SAFETY: `prctl(PR_SET_PDEATHSIG, SIGTERM)` is async-signal-safe and takes no pointers.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cmd;
}

/// Configure a helper child process to run without a console window on Windows
/// and terminate with its parent on Linux.
pub fn configure_background_command(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        configure_parent_death_sigterm(cmd);
    }
}

pub fn mtime_secs(p: &Path) -> Option<u64> {
    fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFingerprint {
    pub modified: Option<std::time::SystemTime>,
    pub len: u64,
    #[cfg(unix)]
    pub dev: u64,
    #[cfg(unix)]
    pub ino: u64,
}

impl FileFingerprint {
    /// Returns `Ok(None)` when `path` does not exist, or `Err` on other metadata errors.
    pub fn try_of_path(path: &Path) -> std::io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(meta) => {
                let modified = meta.modified().ok();
                let len = meta.len();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    Ok(Some(Self {
                        modified,
                        len,
                        dev: meta.dev(),
                        ino: meta.ino(),
                    }))
                }
                #[cfg(not(unix))]
                {
                    Ok(Some(Self { modified, len }))
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Best-effort fingerprint returning `None` if `path` is missing or unreadable.
    pub fn of_path(path: &Path) -> Option<Self> {
        Self::try_of_path(path).ok().flatten()
    }
}

pub fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '(' || *c == ')')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub fn fmt_time(sec: f64) -> String {
    let s = (sec.round().max(0.0)) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn fmt_time_cs(sec: f64) -> String {
    let cs = ((sec * 100.0).round().max(0.0)) as u64;
    let mins = cs / 6000;
    let rem = cs % 6000;
    format!("{}:{:02}.{:02}", mins, rem / 100, rem % 100)
}

pub fn parse_time(text: &str, max_dur: f64) -> Option<f64> {
    let s = text.trim();
    if s.is_empty() {
        return None;
    }
    let val = if let Some((ms, ss)) = s.split_once(':') {
        if ss.contains(':') {
            return None;
        }
        let mins: i64 = ms.parse().ok()?;
        let secs: f64 = ss.parse().ok()?;
        if mins < 0 || !secs.is_finite() || secs < 0.0 || secs >= 60.0 {
            return None;
        }
        mins as f64 * 60.0 + secs
    } else {
        s.parse::<f64>().ok()?
    };
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let clamped = if max_dur > 0.0 { val.min(max_dur) } else { val };
    Some((clamped * 100.0).round() / 100.0)
}

pub fn fmt_offset(sec: f64) -> String {
    let val = if sec.abs() < 1e-4 { 0.0 } else { sec };
    format!("{:+.2}s", val)
}

pub fn parse_offset(text: &str) -> Option<f64> {
    let s = text
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches('s')
        .trim()
        .to_string();
    if s.is_empty() {
        return None;
    }
    let val: f64 = s.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some((val.clamp(-600.0, 600.0) * 100.0).round() / 100.0)
}

pub fn read_json_optional(path: &Path, label: &str) -> Result<Option<Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!("Failed to read {label} {}: {e}", path.display()));
        }
    };
    serde_json::from_str::<Value>(&text)
        .map(Some)
        .map_err(|e| format!("Failed to parse {label} {}: {e}", path.display()))
}

pub fn atomic_write_json(path: &Path, val: &Value) -> std::io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = target.with_extension("tmp.json");
    let mut text = serde_json::to_string_pretty(val)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    text.push('\n');
    fs::write(&tmp, text)?;
    atomic_replace_file(&tmp, &target)?;
    Ok(())
}

/// Approximate difflib.SequenceMatcher ratio using longest contiguous matching blocks.
#[allow(dead_code)]
pub fn seq_ratio(a: &str, b: &str) -> f64 {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let total = ab.len() + bb.len();
    if total == 0 {
        return 1.0;
    }
    let matches = count_matches(ab, bb);
    (2.0 * matches as f64) / total as f64
}

fn count_matches(a: &[u8], b: &[u8]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let (mut best_i, mut best_j, mut best_len) = (0usize, 0usize, 0usize);
    let mut prev = vec![0usize; b.len() + 1];
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ai) in a.iter().enumerate() {
        for (j, &bj) in b.iter().enumerate() {
            if ai == bj {
                let v = prev[j] + 1;
                curr[j + 1] = v;
                if v > best_len {
                    best_len = v;
                    best_i = i + 1 - v;
                    best_j = j + 1 - v;
                }
            } else {
                curr[j + 1] = 0;
            }
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    if best_len == 0 {
        return 0;
    }
    best_len
        + count_matches(&a[..best_i], &b[..best_j])
        + count_matches(&a[best_i + best_len..], &b[best_j + best_len..])
}

/// Polls `pred` immediately and then every 5 ms until it returns `true` or `timeout` elapses.
/// Performs one final check after the deadline before returning `false`.
#[cfg(test)]
pub(crate) fn wait_until(timeout: std::time::Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if pred() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctl_sock_path_uses_maple_name() {
        assert_eq!(
            ctl_sock_path().file_name().and_then(|n| n.to_str()),
            Some("maple-ctl.sock")
        );
    }

    #[test]
    fn exports_dir_and_iso_timestamp() {
        assert!(exports_dir_path().ends_with("Documents/BIAS-FX2/exports"));
        assert_eq!(format_unix_secs_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_unix_secs_iso(1_735_689_600), "2025-01-01T00:00:00Z");
        assert_eq!(format_unix_secs_iso(1_709_164_799), "2024-02-28T23:59:59Z");
        assert_eq!(format_unix_secs_iso(1_709_164_800), "2024-02-29T00:00:00Z");
        assert_eq!(format_unix_secs_iso(1_767_225_599), "2025-12-31T23:59:59Z");
    }

    #[test]
    fn file_fingerprint_detects_missing_and_content_change() {
        let dir = std::env::temp_dir().join(format!(
            "maple-fp-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.json");

        assert_eq!(FileFingerprint::try_of_path(&file).unwrap(), None);
        assert_eq!(FileFingerprint::of_path(&file), None);

        fs::write(&file, b"{\"a\":1}").unwrap();
        let fp1 = FileFingerprint::of_path(&file).expect("existing file fingerprint");
        assert_eq!(fp1.len, 7);
        assert_eq!(
            FileFingerprint::try_of_path(&file).unwrap(),
            Some(fp1.clone())
        );

        fs::write(&file, b"{\"a\":12}").unwrap();
        let fp2 = FileFingerprint::of_path(&file).expect("updated file fingerprint");
        assert_ne!(fp1, fp2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn downloads_dir_resolves_env_user_dirs_and_fallback() {
        let home = std::env::temp_dir().join("maple_dl_home");
        let custom_dl = home.join("custom-dl");
        let custom_dl_str = custom_dl.to_string_lossy().into_owned();
        let mnt_dl = home.join("mnt-fast-downloads");
        let unique = format!(
            "maple_dl_cfg_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let cfg_home = std::env::temp_dir().join(unique);
        let _ = fs::create_dir_all(&cfg_home);

        // Explicit XDG_DOWNLOAD_DIR env override (absolute and $HOME expansion).
        assert_eq!(
            resolve_downloads_dir_with(&home, Some(&custom_dl_str), Some(&cfg_home)),
            custom_dl
        );
        assert_eq!(
            resolve_downloads_dir_with(&home, Some("$HOME/My Downloads"), Some(&cfg_home)),
            home.join("My Downloads")
        );

        // user-dirs.dirs parsing with comments, spaces, and $HOME expansion.
        fs::write(
            cfg_home.join("user-dirs.dirs"),
            "# comment\n# XDG_DOWNLOAD_DIR=\"$HOME/Wrong\"\nXDG_DOWNLOAD_DIR=\"$HOME/Custom DL\"\n",
        )
        .unwrap();
        assert_eq!(
            resolve_downloads_dir_with(&home, None, Some(&cfg_home)),
            home.join("Custom DL")
        );

        // Absolute path in user-dirs.dirs.
        let user_dirs_abs = format!("XDG_DOWNLOAD_DIR=\"{}\"\n", mnt_dl.display());
        assert_eq!(parse_xdg_download_dir(&user_dirs_abs, &home), Some(mnt_dl));

        // Malformed values ignored -> fallback to $HOME/Downloads.
        assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"\"", &home), None);
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"relative/path\"", &home),
            None
        );
        fs::write(
            cfg_home.join("user-dirs.dirs"),
            "XDG_DOWNLOAD_DIR=\"relative/oops\"\n",
        )
        .unwrap();
        assert_eq!(
            resolve_downloads_dir_with(&home, None, Some(&cfg_home)),
            home.join("Downloads")
        );

        // Missing config file -> fallback to $HOME/Downloads.
        let _ = fs::remove_dir_all(&cfg_home);
        assert_eq!(
            resolve_downloads_dir_with(&home, None, Some(&cfg_home)),
            home.join("Downloads")
        );
    }

    #[test]
    fn wait_until_returns_true_immediately_without_sleeping() {
        let mut calls = 0usize;
        let ok = wait_until(std::time::Duration::ZERO, || {
            calls += 1;
            true
        });
        assert!(ok);
        assert_eq!(calls, 1);
    }

    #[test]
    fn wait_until_polls_until_eventual_success() {
        let mut calls = 0usize;
        let ok = wait_until(std::time::Duration::from_millis(200), || {
            calls += 1;
            calls >= 3
        });
        assert!(ok);
        assert_eq!(calls, 3);
    }

    #[test]
    fn wait_until_returns_false_after_bounded_timeout() {
        let timeout = std::time::Duration::from_millis(25);
        let start = std::time::Instant::now();
        let mut calls = 0usize;
        let ok = wait_until(timeout, || {
            calls += 1;
            false
        });
        let elapsed = start.elapsed();
        assert!(!ok);
        assert!(calls >= 2, "expected multiple polls, got {calls}");
        assert!(elapsed >= timeout, "returned too early: {elapsed:?}");
        assert!(
            elapsed < std::time::Duration::from_millis(250),
            "exceeded bounded timeout by too much: {elapsed:?}"
        );
    }
}
