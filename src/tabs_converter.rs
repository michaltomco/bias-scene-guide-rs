//! Production external notation converter adapter for optional local conversion
//! of `.ptb`, `.tg`, MusicXML, and MIDI files into `.gp5`/`.gp`.
//!
//! Kept outside the pure-domain `tabs_sourcing` module because it invokes OS
//! subprocesses with bounded timeout and parent-death cleanup.

use crate::tabs_sourcing::{self, ExternalTabConverter, TabConvertError};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(25);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Discovers and executes an optional user-installed external tab converter
/// (e.g. `MAPLE_TAB_CONVERTER`, `tuxguitar-converter`, or `tuxguitar` on `PATH`).
///
/// The executable is invoked as `<bin> --convert <src> --output <out.gp5>`.
/// If a local tool expects different CLI arguments, point `MAPLE_TAB_CONVERTER`
/// at a small wrapper script that adapts them.
#[derive(Clone, Debug)]
pub struct SystemTabConverter {
    binary: Option<PathBuf>,
    label: String,
    timeout: Duration,
}

impl SystemTabConverter {
    pub fn new() -> Self {
        let binary = discover_converter_binary();
        let label = binary
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("TuxGuitar")
            .to_string();
        Self {
            binary,
            label,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    #[cfg(test)]
    pub fn with_binary_and_timeout(binary: Option<PathBuf>, timeout: Duration) -> Self {
        Self {
            binary,
            label: "TestConverter".to_string(),
            timeout,
        }
    }
}

impl Default for SystemTabConverter {
    fn default() -> Self {
        Self::new()
    }
}

fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            if candidate.extension().is_none() {
                for ext in ["exe", "cmd", "bat"] {
                    let with_ext = dir.join(format!("{name}.{ext}"));
                    if is_executable_file(&with_ext) {
                        return Some(with_ext);
                    }
                }
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn discover_converter_binary() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("MAPLE_TAB_CONVERTER").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(explicit);
        if is_executable_file(&p) {
            return Some(p);
        }
    }
    for name in ["tuxguitar-converter", "tuxguitar"] {
        if let Some(found) = find_executable_in_path(name) {
            return Some(found);
        }
    }
    None
}

impl ExternalTabConverter for SystemTabConverter {
    fn converter_name(&self) -> &str {
        &self.label
    }

    fn is_available(&self) -> bool {
        self.binary.is_some()
    }

    fn convert_to_gp(&self, src_path: &Path, out_dir: &Path) -> Result<PathBuf, TabConvertError> {
        let Some(ref bin) = self.binary else {
            return Err(TabConvertError::NotInstalled);
        };
        let out_path = out_dir.join("converted.gp5");

        let mut cmd = Command::new(bin);
        cmd.arg("--convert")
            .arg(src_path)
            .arg("--output")
            .arg(&out_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::util::configure_parent_death_sigterm(&mut cmd);
        crate::util::configure_background_command(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| {
            TabConvertError::Failed(format!("could not start {}: {e}", bin.display()))
        })?;

        // Drain stdout/stderr concurrently so verbose converters cannot deadlock
        // when filling the OS pipe buffer before exit.
        let stdout_handle = child.stdout.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = s.read_to_end(&mut buf);
                buf
            })
        });
        let stderr_handle = child.stderr.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = s.read_to_end(&mut buf);
                buf
            })
        });

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err(TabConvertError::Timeout {
                            timeout_secs: self.timeout.as_secs().max(1),
                        });
                    }
                    std::thread::sleep(POLL_INTERVAL);
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(TabConvertError::Failed(e.to_string()));
                }
            }
        };

        let stdout_bytes = stdout_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr_bytes = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();

        let status = status?;
        if !status.success() {
            let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
            let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
            let detail = if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("exit status {status}")
            };
            return Err(TabConvertError::Failed(detail));
        }
        if out_path.is_file()
            && fs::metadata(&out_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            return Ok(out_path);
        }
        // Fallback: converter may have written another .gp5/.gp file into out_dir.
        if let Ok(rd) = fs::read_dir(out_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                let ext = tabs_sourcing::normalized_extension(&p);
                if matches!(ext.as_str(), "gp5" | "gp")
                    && p.is_file()
                    && fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false)
                {
                    return Ok(p);
                }
            }
        }
        Err(TabConvertError::Failed(
            "converter exited without producing a non-empty .gp5/.gp file".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_binary_reports_unavailable() {
        let conv = SystemTabConverter::with_binary_and_timeout(None, Duration::from_secs(2));
        assert!(!conv.is_available());
        let base = std::env::temp_dir();
        let nonexistent = base.join("nonexistent.ptb");
        let err = conv.convert_to_gp(&nonexistent, &base).unwrap_err();
        assert_eq!(err, TabConvertError::NotInstalled);
    }

    #[cfg(unix)]
    #[test]
    fn unix_fake_script_covers_success_failure_and_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "maple_sys_conv_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("in.ptb");
        fs::write(&src, b"ptb").unwrap();

        let write_script = |name: &str, body: &str| {
            let p = dir.join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            let mut perms = fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&p, perms).unwrap();
            p
        };

        // Success
        let ok_script = write_script("ok.sh", "printf 'GP5-DATA' > \"$4\"");
        let ok_out = dir.join("out_ok");
        fs::create_dir_all(&ok_out).unwrap();
        let ok_conv =
            SystemTabConverter::with_binary_and_timeout(Some(ok_script), Duration::from_secs(5));
        assert!(ok_conv.is_available());
        let produced = ok_conv
            .convert_to_gp(&src, &ok_out)
            .expect("conversion succeeds");
        assert!(produced.is_file());
        assert_eq!(fs::read(&produced).unwrap(), b"GP5-DATA");

        // Failure
        let fail_script = write_script("fail.sh", "echo 'boom' >&2; exit 3");
        let fail_out = dir.join("out_fail");
        fs::create_dir_all(&fail_out).unwrap();
        let fail_conv =
            SystemTabConverter::with_binary_and_timeout(Some(fail_script), Duration::from_secs(5));
        let err = fail_conv.convert_to_gp(&src, &fail_out).unwrap_err();
        assert!(matches!(err, TabConvertError::Failed(msg) if msg.contains("boom")));

        // Timeout
        let slow_script = write_script("slow.sh", "sleep 5");
        let slow_out = dir.join("out_slow");
        fs::create_dir_all(&slow_out).unwrap();
        let slow_conv = SystemTabConverter::with_binary_and_timeout(
            Some(slow_script),
            Duration::from_millis(200),
        );
        let err = slow_conv.convert_to_gp(&src, &slow_out).unwrap_err();
        assert!(matches!(err, TabConvertError::Timeout { .. }));

        // Verbose output (>128KB on stdout and stderr) must not deadlock pipes.
        let verbose_script = write_script(
            "verbose.sh",
            "head -c 131072 /dev/zero | tr '\\0' 'a'\nhead -c 131072 /dev/zero | tr '\\0' 'b' >&2\nprintf 'GP5-BIG' > \"$4\"",
        );
        let verbose_out = dir.join("out_verbose");
        fs::create_dir_all(&verbose_out).unwrap();
        let verbose_conv = SystemTabConverter::with_binary_and_timeout(
            Some(verbose_script),
            Duration::from_secs(5),
        );
        let big = verbose_conv
            .convert_to_gp(&src, &verbose_out)
            .expect("verbose conversion must not deadlock");
        assert_eq!(fs::read(&big).unwrap(), b"GP5-BIG");

        let _ = fs::remove_dir_all(&dir);
    }
}
