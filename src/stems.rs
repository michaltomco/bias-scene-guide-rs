use crate::sync_data::resolve_repo_dir;
use crate::util::home_dir;
use std::io::{BufReader, Read};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StemQuality {
    Sota,
    Fast,
}

impl StemQuality {
    pub fn as_str(&self) -> &'static str {
        match self {
            StemQuality::Sota => "sota",
            StemQuality::Fast => "fast",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StemSource {
    Url(String),
    LocalFile(PathBuf),
    Reseparate,
}

#[derive(Clone, Debug)]
pub struct StemJobSpec {
    pub source: StemSource,
    pub slug: String,
    pub title: String,
    pub quality: StemQuality,
    pub register: bool,
}

#[derive(Clone, Debug)]
pub enum StemEvent {
    Progress {
        fraction: f64,
        stage: String,
    },
    LogLine(String),
    Finished {
        slug: String,
        title: String,
        ok: bool,
        cancelled: bool,
        message: String,
    },
}

pub fn slugify(raw: &str) -> String {
    let expanded = raw.replace('&', " and ");
    let mut out = String::with_capacity(expanded.len());
    let mut prev_dash = true;
    for ch in expanded.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

pub fn validate_slug(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Slug cannot be empty.".to_string());
    }
    if s.starts_with('-') || s.ends_with('-') {
        return Err("Slug cannot start or end with '-'.".to_string());
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("Slug may only contain lowercase letters, digits, and '-'.".to_string());
    }
    Ok(s.to_string())
}

pub fn parse_progress_line(line: &str) -> Option<(f64, String)> {
    let rest = line.trim().strip_prefix("@@PROGRESS ")?;
    let mut parts = rest.splitn(2, ' ');
    let pct_str = parts.next()?.trim();
    let label = parts.next().unwrap_or("").trim().to_string();
    let val: f64 = pct_str.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some((val.clamp(0.0, 1.0), label))
}

fn resolve_separator_script_in(repo_dir: &Path) -> Result<PathBuf, String> {
    let script = repo_dir.join("stems/separate_song.py");
    if script.is_file() {
        Ok(script)
    } else {
        Err(format!(
            "Could not locate stems/separate_song.py under {}.",
            repo_dir.display()
        ))
    }
}

pub fn resolve_separator_script() -> Result<PathBuf, String> {
    let repo_dir = resolve_repo_dir()?;
    resolve_separator_script_in(&repo_dir)
}

pub fn resolve_python_bin() -> PathBuf {
    #[cfg(windows)]
    {
        let venv_py = home_dir().join(".local/share/bias-stems/.venv/Scripts/python.exe");
        if venv_py.is_file() {
            venv_py
        } else {
            PathBuf::from("python.exe")
        }
    }
    #[cfg(not(windows))]
    {
        let venv_py = home_dir().join(".local/share/bias-stems/.venv/bin/python");
        if venv_py.is_file() {
            venv_py
        } else {
            PathBuf::from("python3")
        }
    }
}

pub fn build_command(spec: &StemJobSpec, with_progress: bool) -> Result<Command, String> {
    let slug = validate_slug(&spec.slug)?;
    let script = resolve_separator_script()?;
    let py = resolve_python_bin();

    let mut cmd = Command::new(py);
    cmd.arg(script);
    cmd.env("PYTHONUNBUFFERED", "1");
    cmd.env("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True");

    match &spec.source {
        StemSource::Url(url) => {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                return Err("Please enter a YouTube URL or video ID.".to_string());
            }
            cmd.arg("--url").arg(trimmed);
        }
        StemSource::LocalFile(path) => {
            if !path.is_file() {
                return Err(format!("Input file not found: {}", path.display()));
            }
            cmd.arg("--input").arg(path);
        }
        StemSource::Reseparate => {
            cmd.arg("--reseparate");
        }
    }

    cmd.arg("--slug").arg(&slug);
    let title = spec.title.trim();
    if !title.is_empty() {
        cmd.arg("--title").arg(title);
    }
    cmd.arg("--quality").arg(spec.quality.as_str());
    if spec.register {
        cmd.arg("--register");
    }
    if with_progress {
        cmd.arg("--progress");
    }
    Ok(cmd)
}

pub fn cmd_separate(raw_args: &[String]) -> i32 {
    let script = match resolve_separator_script() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let py = resolve_python_bin();
    let status = Command::new(py)
        .arg(script)
        .args(raw_args)
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: failed to launch separator: {e}");
            1
        }
    }
}

struct RunningStemJob {
    pid: u32,
    cancelled: Arc<AtomicBool>,
    slug: String,
}

#[derive(Clone, Default)]
pub struct StemRunner {
    inner: Arc<Mutex<Option<RunningStemJob>>>,
}

fn spawn_output_reader<R: Read + Send + 'static>(
    reader: R,
    emit: Arc<dyn Fn(StemEvent) + Send + Sync>,
    last_err: Arc<Mutex<String>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut br = BufReader::new(reader);
        let mut buf = [0u8; 4096];
        let mut line_bytes = Vec::with_capacity(256);

        let flush_line = |bytes: &mut Vec<u8>| {
            if bytes.is_empty() {
                return;
            }
            let text = String::from_utf8_lossy(bytes).trim().to_string();
            bytes.clear();
            if text.is_empty() {
                return;
            }
            if let Some((fraction, stage)) = parse_progress_line(&text) {
                emit(StemEvent::Progress { fraction, stage });
            } else {
                if let Ok(mut g) = last_err.lock() {
                    *g = text.clone();
                }
                emit(StemEvent::LogLine(text));
            }
        };

        while let Ok(n) = br.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' || b == b'\r' {
                    flush_line(&mut line_bytes);
                } else {
                    line_bytes.push(b);
                }
            }
        }
        flush_line(&mut line_bytes);
    })
}

impl StemRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    #[allow(dead_code)]
    pub fn active_slug(&self) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|j| j.slug.clone()))
    }

    pub fn start(
        &self,
        spec: StemJobSpec,
        emit: Arc<dyn Fn(StemEvent) + Send + Sync>,
    ) -> Result<(), String> {
        let slug = validate_slug(&spec.slug)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "Stem runner lock poisoned".to_string())?;
        if guard.is_some() {
            return Err("A stem separation job is already running.".to_string());
        }

        let mut cmd = build_command(&spec, true)?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Put Python + any child processes (yt-dlp, ffmpeg) in their own process group for clean cancel.
        #[cfg(unix)]
        unsafe {
            cmd.pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            });
        }
        crate::util::configure_parent_death_sigterm(&mut cmd);
        crate::util::configure_background_command(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to start separator process: {e}"))?;
        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let cancelled = Arc::new(AtomicBool::new(false));
        *guard = Some(RunningStemJob {
            pid,
            cancelled: cancelled.clone(),
            slug: slug.clone(),
        });
        drop(guard);

        let last_err = Arc::new(Mutex::new(String::new()));
        let t_out = stdout.map(|r| spawn_output_reader(r, emit.clone(), last_err.clone()));
        let t_err = stderr.map(|r| spawn_output_reader(r, emit.clone(), last_err.clone()));
        let inner = self.inner.clone();
        let title = spec.title.clone();

        thread::spawn(move || {
            let status = child.wait();
            if let Some(t) = t_out {
                let _ = t.join();
            }
            if let Some(t) = t_err {
                let _ = t.join();
            }
            if let Ok(mut g) = inner.lock()
                && g.as_ref().map(|j| j.pid) == Some(pid)
            {
                *g = None;
            }
            let was_cancelled = cancelled.load(Ordering::Acquire);
            let (ok, message) = if was_cancelled {
                (false, "Separation cancelled.".to_string())
            } else {
                match status {
                    Ok(s) if s.success() => (
                        true,
                        format!("Finished separating '{slug}' (9 lossless 48 kHz Audio Mixes)."),
                    ),
                    Ok(s) => {
                        let tail = last_err.lock().map(|g| g.clone()).unwrap_or_default();
                        let code = s
                            .code()
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "signal".to_string());
                        if tail.is_empty() {
                            (false, format!("Separation failed (exit {code})."))
                        } else {
                            (false, format!("Separation failed (exit {code}): {tail}"))
                        }
                    }
                    Err(e) => (false, format!("Failed waiting on separator: {e}")),
                }
            };
            emit(StemEvent::Finished {
                slug,
                title,
                ok,
                cancelled: was_cancelled,
                message,
            });
        });

        Ok(())
    }

    pub fn cancel(&self) {
        let info = self
            .inner
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|j| (j.pid, j.cancelled.clone())));
        if let Some((pid, cancelled)) = info {
            cancelled.store(true, Ordering::Release);
            #[cfg(unix)]
            unsafe {
                libc::kill(-(pid as i32), libc::SIGTERM);
            }
            #[cfg(windows)]
            {
                let mut cmd = Command::new("taskkill");
                cmd.args(["/T", "/F", "/PID", &pid.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                crate::util::configure_parent_death_sigterm(&mut cmd);
                crate::util::configure_background_command(&mut cmd);
                let _ = cmd.status();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slugify() {
        assert_eq!(slugify("Tool - Pneuma"), "tool-pneuma");
        assert_eq!(slugify("Forty Six & 2"), "forty-six-and-2");
        assert_eq!(slugify("  My   Medicine!!  "), "my-medicine");
        assert_eq!(slugify("---"), "");
    }

    #[test]
    fn test_validate_slug() {
        assert_eq!(
            validate_slug("forty-six-and-2"),
            Ok("forty-six-and-2".to_string())
        );
        assert!(validate_slug("").is_err());
        assert!(validate_slug("-bad").is_err());
        assert!(validate_slug("bad-").is_err());
        assert!(validate_slug("Bad_Slug").is_err());
        assert!(validate_slug("has space").is_err());
    }

    #[test]
    fn test_parse_progress_line() {
        assert_eq!(
            parse_progress_line("@@PROGRESS 0.440 Stage 2/3 — Bass & Drums"),
            Some((0.44, "Stage 2/3 — Bass & Drums".to_string()))
        );
        assert_eq!(
            parse_progress_line("@@PROGRESS 1.500 Done"),
            Some((1.0, "Done".to_string()))
        );
        assert_eq!(
            parse_progress_line("@@PROGRESS -0.100 Start"),
            Some((0.0, "Start".to_string()))
        );
        assert_eq!(parse_progress_line("regular log line"), None);
        assert_eq!(parse_progress_line("@@PROGRESS notanumber nope"), None);
    }

    #[test]
    fn test_resolve_separator_script_exists() {
        let p = resolve_separator_script().expect("separator script should be found");
        assert!(p.is_file());
    }

    #[test]
    fn test_resolve_separator_script_in_repo_dir_and_missing_error() {
        let tmp = std::env::temp_dir().join(format!("bias_stems_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("stems")).unwrap();

        let err = resolve_separator_script_in(&tmp)
            .expect_err("should fail when stems/separate_song.py is absent");
        assert!(err.contains("separate_song.py"), "unexpected error: {err}");

        let script = tmp.join("stems/separate_song.py");
        std::fs::write(&script, "# test\n").unwrap();
        assert_eq!(resolve_separator_script_in(&tmp), Ok(script));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
