use serde_json::Value;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn songs_dir_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/songs")
}

pub fn songs_file_path() -> PathBuf {
    songs_dir_path().join("songs.json")
}

pub fn state_file_path() -> PathBuf {
    home_dir().join(".local/share/bias-guide/state.json")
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

pub fn local_timestamp_ymd_hm() -> String {
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&t, &mut tm);
    }
    format!(
        "{:04}-{:02}-{:02}_{:02}{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

#[allow(dead_code)] // Consumed by Practice Routine UI wiring in follow-up ticket #110.
pub fn routines_file_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/routines.json")
}

#[allow(dead_code)] // Consumed by Playlist UI wiring in follow-up ticket #110.
pub fn playlists_file_path() -> PathBuf {
    home_dir().join("Documents/BIAS-FX2/playlists.json")
}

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
}

pub fn mtime_secs(p: &Path) -> Option<u64> {
    fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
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
    fs::rename(&tmp, &target)?;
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
}
