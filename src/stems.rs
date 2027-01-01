use crate::ffmpeg_decoder::FfmpegBundleTranscoder;
use crate::song_bundle::{
    self, BundleAudioTranscoder, BundleFormat, ExportOptions, ExportResult, ProgressCallback,
};
use crate::song_catalog::SongCatalog;
use crate::sync_data::resolve_repo_dir;
use crate::util::{self, home_dir};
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
    pub export_portable: bool,
    pub portable_format: BundleFormat,
    pub force_lossy: bool,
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
        export_path: Option<PathBuf>,
        export_warning: Option<String>,
    },
    TitleFetched {
        generation: u64,
        video_id: String,
        result: Result<String, String>,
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

fn is_valid_youtube_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn extract_youtube_video_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_valid_youtube_id(trimmed) {
        return Some(trimmed.to_string());
    }

    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let after_scheme = if without_fragment.len() >= 8
        && without_fragment[..8].eq_ignore_ascii_case("https://")
    {
        &without_fragment[8..]
    } else if without_fragment.len() >= 7 && without_fragment[..7].eq_ignore_ascii_case("http://") {
        &without_fragment[7..]
    } else {
        without_fragment
    };

    let (authority_and_path, query) = match after_scheme.split_once('?') {
        Some((before, q)) => (before, q),
        None => (after_scheme, ""),
    };
    let (authority, path) = match authority_and_path.split_once('/') {
        Some((auth, rest)) => (auth, rest),
        None => (authority_and_path, ""),
    };
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    if host == "youtu.be" || host == "www.youtu.be" {
        let seg = path.split('/').next().unwrap_or("");
        return is_valid_youtube_id(seg).then(|| seg.to_string());
    }

    if matches!(
        host.as_str(),
        "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "music.youtube.com"
            | "youtube-nocookie.com"
            | "www.youtube-nocookie.com"
    ) {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("v=")
                && is_valid_youtube_id(val)
            {
                return Some(val.to_string());
            }
        }
        let mut segments = path.split('/').filter(|s| !s.is_empty());
        if let (Some(prefix), Some(id)) = (segments.next(), segments.next())
            && matches!(prefix, "shorts" | "embed" | "live" | "v")
            && is_valid_youtube_id(id)
        {
            return Some(id.to_string());
        }
    }

    None
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_youtube_boilerplate_tag(raw_tag: &str) -> bool {
    let norm = collapse_whitespace(raw_tag).to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "official video"
            | "official music video"
            | "official audio"
            | "official lyric video"
            | "official lyrics video"
            | "official lyrics"
            | "official visualizer"
            | "official hd video"
            | "official 4k video"
            | "official mv"
            | "official m/v"
            | "official track"
            | "official"
            | "music video"
            | "lyric video"
            | "lyrics video"
            | "lyrics"
            | "with lyrics"
            | "audio"
            | "audio only"
            | "visualizer"
            | "mv"
            | "m/v"
            | "hd"
            | "hq"
            | "4k"
            | "hd 1080p"
            | "1080p"
            | "720p"
            | "full song"
            | "full audio"
            | "video"
            | "explicit"
            | "clean"
    )
}

pub fn clean_youtube_title(raw: &str) -> String {
    let fallback = collapse_whitespace(raw);
    if fallback.is_empty() {
        return String::new();
    }

    // Strip bracketed boilerplate segments: (...), [...], 【...】
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '(' => Some(')'),
            '[' => Some(']'),
            '【' => Some('】'),
            _ => None,
        };
        if let Some(c_end) = close {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != c_end {
                j += 1;
            }
            if j < chars.len() {
                let inner: String = chars[i + 1..j].iter().collect();
                if is_youtube_boilerplate_tag(&inner) {
                    out.push(' ');
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    let mut cleaned = collapse_whitespace(&out);
    // Iteratively strip trailing `| <tag>` or `// <tag>` boilerplate segments.
    loop {
        if let Some((head, tail)) = cleaned.rsplit_once('|')
            && is_youtube_boilerplate_tag(tail)
        {
            cleaned = head.trim().to_string();
        } else if let Some((head, tail)) = cleaned.rsplit_once("//")
            && is_youtube_boilerplate_tag(tail)
        {
            cleaned = head.trim().to_string();
        } else {
            break;
        }
    }

    let cleaned = cleaned
        .trim_end_matches(|c: char| c.is_whitespace() || c == '|' || c == '-')
        .trim()
        .to_string();
    if cleaned.is_empty() {
        fallback
    } else {
        cleaned
    }
}

pub fn parse_oembed_title(json_body: &str) -> Result<String, String> {
    let val: serde_json::Value =
        serde_json::from_str(json_body).map_err(|e| format!("Invalid oEmbed JSON: {e}"))?;
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "oEmbed response missing non-empty 'title'.".to_string())?;
    Ok(title.to_string())
}

pub fn fetch_youtube_title_with<O, Y>(
    input: &str,
    fetch_oembed: O,
    fetch_yt_dlp: Y,
) -> Result<String, String>
where
    O: FnOnce(&str) -> Result<String, String>,
    Y: FnOnce(&str) -> Result<String, String>,
{
    let video_id = extract_youtube_video_id(input)
        .ok_or_else(|| "Not a valid YouTube URL or video ID.".to_string())?;
    let oembed_err = match fetch_oembed(&video_id) {
        Ok(raw) if !raw.trim().is_empty() => return Ok(clean_youtube_title(&raw)),
        Ok(_) => "oEmbed returned an empty title".to_string(),
        Err(e) => e,
    };
    let canonical_url = format!("https://www.youtube.com/watch?v={video_id}");
    match fetch_yt_dlp(&canonical_url) {
        Ok(raw) if !raw.trim().is_empty() => Ok(clean_youtube_title(&raw)),
        Ok(_) => Err(format!(
            "oEmbed: {oembed_err}; yt-dlp: returned an empty title"
        )),
        Err(e) => Err(format!("oEmbed: {oembed_err}; yt-dlp: {e}")),
    }
}

fn run_tool_stdout(tool: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(crate::util::resolve_bundled_tool(tool));
    cmd.args(args).stdin(Stdio::null());
    crate::util::configure_background_command(&mut cmd);
    let out = cmd.output().map_err(|e| format!("{tool} failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("{tool} exited with {}", out.status)
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn fetch_oembed_via_curl(video_id: &str) -> Result<String, String> {
    let oembed_url = format!(
        "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={video_id}&format=json"
    );
    let body = run_tool_stdout("curl", &["-fsSL", "--max-time", "5", &oembed_url])?;
    parse_oembed_title(&body)
}

fn fetch_title_via_yt_dlp(canonical_url: &str) -> Result<String, String> {
    let stdout = run_tool_stdout(
        "yt-dlp",
        &[
            "--skip-download",
            "--no-playlist",
            "--no-warnings",
            "--socket-timeout",
            "8",
            "--print",
            "title",
            "--",
            canonical_url,
        ],
    )?;
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "yt-dlp returned no title".to_string())
}

pub fn fetch_youtube_title(input: &str) -> Result<String, String> {
    fetch_youtube_title_with(input, fetch_oembed_via_curl, fetch_title_via_yt_dlp)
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
            if spec.force_lossy {
                cmd.arg("--force-lossy");
            }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeparateCliArgs {
    pub python_args: Vec<String>,
    pub export_portable: bool,
    pub portable_format: BundleFormat,
    pub slug: Option<String>,
    pub out_dir: Option<PathBuf>,
}

/// Intercepts and strips `--export-portable` and `--portable-format` before
/// forwarding the remaining arguments untouched to `stems/separate_song.py`.
pub fn parse_separate_cli_args(raw_args: &[String]) -> Result<SeparateCliArgs, String> {
    let mut python_args = Vec::with_capacity(raw_args.len());
    let mut export_portable = false;
    let mut portable_format = BundleFormat::default();
    let mut slug: Option<String> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut wants_help = false;

    let mut i = 0;
    while i < raw_args.len() {
        let arg = raw_args[i].as_str();
        if matches!(arg, "-h" | "--help") {
            wants_help = true;
            python_args.push(raw_args[i].clone());
        } else if arg == "--export-portable" {
            export_portable = true;
        } else if arg == "--portable-format" {
            let val = raw_args
                .get(i + 1)
                .ok_or_else(|| "Missing value for --portable-format.".to_string())?;
            portable_format = BundleFormat::parse(val)?;
            i += 1;
        } else if let Some(val) = arg.strip_prefix("--portable-format=") {
            portable_format = BundleFormat::parse(val)?;
        } else if arg == "--slug" {
            python_args.push(raw_args[i].clone());
            if let Some(val) = raw_args.get(i + 1) {
                slug = Some(val.clone());
                python_args.push(val.clone());
                i += 1;
            }
        } else if let Some(val) = arg.strip_prefix("--slug=") {
            slug = Some(val.to_string());
            python_args.push(raw_args[i].clone());
        } else if arg == "--out-dir" {
            python_args.push(raw_args[i].clone());
            if let Some(val) = raw_args.get(i + 1) {
                out_dir = Some(PathBuf::from(val));
                python_args.push(val.clone());
                i += 1;
            }
        } else if let Some(val) = arg.strip_prefix("--out-dir=") {
            out_dir = Some(PathBuf::from(val));
            python_args.push(raw_args[i].clone());
        } else {
            python_args.push(raw_args[i].clone());
        }
        i += 1;
    }

    if export_portable && !wants_help {
        let raw_slug = slug
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "--export-portable requires --slug <slug>.".to_string())?;
        validate_slug(raw_slug)?;
    }

    Ok(SeparateCliArgs {
        python_args,
        export_portable,
        portable_format,
        slug,
        out_dir,
    })
}

const EXPORT_PROGRESS_START: f64 = 0.95;

fn scale_separation_progress(fraction: f64, export_portable: bool) -> f64 {
    let clamped = fraction.clamp(0.0, 1.0);
    if export_portable {
        clamped * EXPORT_PROGRESS_START
    } else {
        clamped
    }
}

fn run_post_separate_export_with(
    slug: &str,
    format: BundleFormat,
    songs_dir: &Path,
    exports_dir: &Path,
    transcoder: &dyn BundleAudioTranscoder,
    progress: Option<ProgressCallback<'_>>,
) -> Result<ExportResult, String> {
    let catalog = SongCatalog::new(songs_dir.join("songs.json"), songs_dir.to_path_buf());
    let opts = ExportOptions {
        slug: slug.to_string(),
        format,
        bitrate: format.default_bitrate(),
        instruments: None,
        include_tabs: true,
        zip: true,
        out: None,
    };
    song_bundle::export_bundle(
        &opts,
        songs_dir,
        &catalog,
        exports_dir,
        transcoder,
        progress,
    )
}

pub fn cmd_separate(raw_args: &[String]) -> i32 {
    let parsed = match parse_separate_cli_args(raw_args) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    let script = match resolve_separator_script() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let py = resolve_python_bin();
    let mut cmd = Command::new(py);
    cmd.arg(script)
        .args(&parsed.python_args)
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    crate::util::configure_parent_death_sigterm(&mut cmd);
    let status = cmd.status();
    let exit_code = match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: failed to launch separator: {e}");
            return 1;
        }
    };
    if exit_code != 0 || !parsed.export_portable {
        return exit_code;
    }

    let Some(raw_slug) = parsed.slug.as_deref() else {
        eprintln!("error: lossless separation succeeded, but --export-portable requires --slug.");
        return 1;
    };
    let slug = match validate_slug(raw_slug) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: lossless separation succeeded, but Song Bundle export failed: {e}");
            return 1;
        }
    };
    let songs_dir = parsed.out_dir.unwrap_or_else(util::songs_dir_path);
    let progress = |step: usize, total: usize, msg: &str| {
        eprintln!("[{step}/{total}] {msg}");
    };
    match run_post_separate_export_with(
        &slug,
        parsed.portable_format,
        &songs_dir,
        &util::exports_dir_path(),
        &FfmpegBundleTranscoder,
        Some(&progress),
    ) {
        Ok(res) => {
            println!(
                "Exported Song Bundle '{}' ({} Audio Mix{}) to {}",
                res.slug,
                res.exported_mixes.len(),
                if res.exported_mixes.len() == 1 {
                    ""
                } else {
                    "es"
                },
                res.output_path.display()
            );
            0
        }
        Err(e) => {
            eprintln!(
                "error: lossless Audio Mix separation succeeded for '{slug}' (FLAC files kept intact), \
                 but Song Bundle export failed: {e}"
            );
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
        let export_portable = spec.export_portable;
        let portable_format = spec.portable_format;
        let reader_emit: Arc<dyn Fn(StemEvent) + Send + Sync> = if export_portable {
            let inner_emit = emit.clone();
            Arc::new(move |ev| match ev {
                StemEvent::Progress { fraction, stage } => inner_emit(StemEvent::Progress {
                    fraction: scale_separation_progress(fraction, true),
                    stage,
                }),
                other => inner_emit(other),
            })
        } else {
            emit.clone()
        };
        let t_out = stdout.map(|r| spawn_output_reader(r, reader_emit.clone(), last_err.clone()));
        let t_err = stderr.map(|r| spawn_output_reader(r, reader_emit, last_err.clone()));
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
            let was_cancelled = cancelled.load(Ordering::Acquire);
            let mut export_path: Option<PathBuf> = None;
            let mut export_warning: Option<String> = None;
            let (ok, message) = if was_cancelled {
                (false, "Separation cancelled.".to_string())
            } else {
                match status {
                    Ok(s) if s.success() => {
                        let base_msg = format!(
                            "Finished separating '{slug}' (9 lossless 48 kHz Audio Mixes)."
                        );
                        if export_portable {
                            emit(StemEvent::Progress {
                                fraction: EXPORT_PROGRESS_START,
                                stage: "Exporting Song Bundle...".to_string(),
                            });
                            let export_progress = |step: usize, total: usize, msg: &str| {
                                let frac = EXPORT_PROGRESS_START
                                    + (1.0 - EXPORT_PROGRESS_START)
                                        * (step as f64 / total.max(1) as f64);
                                emit(StemEvent::Progress {
                                    fraction: frac.clamp(EXPORT_PROGRESS_START, 1.0),
                                    stage: msg.to_string(),
                                });
                            };
                            match run_post_separate_export_with(
                                &slug,
                                portable_format,
                                &util::songs_dir_path(),
                                &util::exports_dir_path(),
                                &FfmpegBundleTranscoder,
                                Some(&export_progress),
                            ) {
                                Ok(res) => {
                                    let msg = format!(
                                        "{base_msg} Exported Song Bundle to {}.",
                                        res.output_path.display()
                                    );
                                    export_path = Some(res.output_path);
                                    (true, msg)
                                }
                                Err(e) => {
                                    let warn = format!(
                                        "Song Bundle export failed (lossless Audio Mixes were kept): {e}"
                                    );
                                    let msg = format!("{base_msg} Warning: {warn}");
                                    export_warning = Some(warn);
                                    (true, msg)
                                }
                            }
                        } else {
                            (true, base_msg)
                        }
                    }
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
            if let Ok(mut g) = inner.lock()
                && g.as_ref().map(|j| j.pid) == Some(pid)
            {
                *g = None;
            }
            emit(StemEvent::Finished {
                slug,
                title,
                ok,
                cancelled: was_cancelled,
                message,
                export_path,
                export_warning,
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

    #[test]
    fn test_extract_youtube_video_id_supported_formats() {
        let cases = [
            "https://www.youtube.com/watch?v=dGR65RWwzg8",
            "https://www.youtube.com/watch?v=dGR65RWwzg8&list=RDdGR65RWwzg8&t=42s",
            "http://m.youtube.com/watch?si=abc&v=dGR65RWwzg8",
            "https://music.youtube.com/watch?v=dGR65RWwzg8",
            "https://youtu.be/dGR65RWwzg8?si=xyz",
            "https://www.youtube.com/shorts/dGR65RWwzg8",
            "https://www.youtube.com/embed/dGR65RWwzg8",
            "https://www.youtube.com/live/dGR65RWwzg8",
            "youtube.com/watch?v=dGR65RWwzg8",
            "youtu.be/dGR65RWwzg8",
            "  dGR65RWwzg8  ",
        ];
        for input in cases {
            assert_eq!(
                extract_youtube_video_id(input),
                Some("dGR65RWwzg8".to_string()),
                "failed for input: {input}"
            );
        }
    }

    #[test]
    fn test_extract_youtube_video_id_rejections() {
        let invalid = [
            "",
            "   ",
            "dGR65R",
            "dGR65RWwzg89",
            "dGR65RWwzg$",
            "https://example.com/watch?v=dGR65RWwzg8",
            "https://www.youtube.com/playlist?list=PL1234567890",
        ];
        for input in invalid {
            assert_eq!(
                extract_youtube_video_id(input),
                None,
                "expected None for input: {input}"
            );
        }
    }

    #[test]
    fn test_clean_youtube_title_strips_boilerplate_and_preserves_qualifiers() {
        let cases = [
            (
                "Avril Lavigne - I'm With You (Official Video)",
                "Avril Lavigne - I'm With You",
            ),
            ("Tool - Pneuma (Audio)", "Tool - Pneuma"),
            (
                "Metallica: Master of Puppets (Official Music Video) [HD]",
                "Metallica: Master of Puppets",
            ),
            (
                "Red Hot Chili Peppers - Californication [Official Music Video] | 4K",
                "Red Hot Chili Peppers - Californication",
            ),
            ("Song Title [Official Lyric Video]", "Song Title"),
            ("Song Title | Official Audio", "Song Title"),
            (
                "Daft Punk - Get Lucky (feat. Pharrell Williams) (Official Audio)",
                "Daft Punk - Get Lucky (feat. Pharrell Williams)",
            ),
            (
                "Alice In Chains - Nutshell (MTV Unplugged)",
                "Alice In Chains - Nutshell (MTV Unplugged)",
            ),
            (
                "Tool - Pneuma (Live at Red Rocks) [Official Video]",
                "Tool - Pneuma (Live at Red Rocks)",
            ),
            (
                "Pink Floyd - Time (2011 Remastered Version)",
                "Pink Floyd - Time (2011 Remastered Version)",
            ),
            (
                "Queen - Bohemian Rhapsody (4K Remastered)",
                "Queen - Bohemian Rhapsody (4K Remastered)",
            ),
            (
                "Avril Lavigne - I'm With You (Official 4K Video)",
                "Avril Lavigne - I'm With You",
            ),
            ("(Official Video)", "(Official Video)"),
        ];
        for (raw, expected) in cases {
            assert_eq!(clean_youtube_title(raw), expected, "raw: {raw}");
        }
    }

    #[test]
    fn test_parse_oembed_title_valid_and_errors() {
        let ok_json = r#"{"title":"Avril Lavigne - I\u0027m With You (Official Video)","author_name":"AvrilLavigneVEVO"}"#;
        assert_eq!(
            parse_oembed_title(ok_json),
            Ok("Avril Lavigne - I'm With You (Official Video)".to_string())
        );
        assert!(parse_oembed_title(r#"{"author_name":"Nobody"}"#).is_err());
        assert!(parse_oembed_title(r#"{"title":"   "}"#).is_err());
        assert!(parse_oembed_title("not json").is_err());
    }

    #[test]
    fn test_fetch_youtube_title_with_oembed_success_skips_yt_dlp() {
        let mut yt_dlp_called = false;
        let res = fetch_youtube_title_with(
            "https://youtu.be/dGR65RWwzg8",
            |id| {
                assert_eq!(id, "dGR65RWwzg8");
                Ok("Avril Lavigne - I'm With You (Official Video)".to_string())
            },
            |_| {
                yt_dlp_called = true;
                Ok("Fallback".to_string())
            },
        );
        assert_eq!(res, Ok("Avril Lavigne - I'm With You".to_string()));
        assert!(!yt_dlp_called);
    }

    #[test]
    fn test_fetch_youtube_title_with_oembed_error_falls_back_to_yt_dlp() {
        let res = fetch_youtube_title_with(
            "dGR65RWwzg8",
            |_| Err("oEmbed HTTP 403".to_string()),
            |url| {
                assert_eq!(url, "https://www.youtube.com/watch?v=dGR65RWwzg8");
                Ok("Tool - Pneuma [Official Audio]".to_string())
            },
        );
        assert_eq!(res, Ok("Tool - Pneuma".to_string()));
    }

    #[test]
    fn test_fetch_youtube_title_with_blank_oembed_falls_back_to_yt_dlp() {
        let res = fetch_youtube_title_with(
            "dGR65RWwzg8",
            |_| Ok("   ".to_string()),
            |url| {
                assert_eq!(url, "https://www.youtube.com/watch?v=dGR65RWwzg8");
                Ok("Tool - Lateralus (HD)".to_string())
            },
        );
        assert_eq!(res, Ok("Tool - Lateralus".to_string()));
    }

    #[test]
    fn test_fetch_youtube_title_with_both_fail_reports_both_errors() {
        let err = fetch_youtube_title_with(
            "dGR65RWwzg8",
            |_| Err("oembed down".to_string()),
            |_| Err("yt-dlp missing".to_string()),
        )
        .expect_err("expected failure when both adapters fail");
        assert!(err.contains("oembed down"), "missing oembed error: {err}");
        assert!(
            err.contains("yt-dlp missing"),
            "missing yt-dlp error: {err}"
        );
    }

    #[test]
    fn test_fetch_youtube_title_with_invalid_url_skips_adapters() {
        let called = std::cell::Cell::new(false);
        let err = fetch_youtube_title_with(
            "https://example.com/not-youtube",
            |_| {
                called.set(true);
                Ok("nope".to_string())
            },
            |_| {
                called.set(true);
                Ok("nope".to_string())
            },
        )
        .expect_err("expected error for invalid URL");
        assert!(!called.get());
        assert!(!err.is_empty());
    }

    fn str_vec(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn test_parse_separate_cli_args_extracts_and_strips_portable_flags() {
        let songs_dir = std::env::temp_dir().join("maple-stems-songs");
        let songs_dir_str = songs_dir.to_string_lossy().into_owned();
        let parsed = parse_separate_cli_args(&str_vec(&[
            "--reseparate",
            "--slug",
            "pneuma",
            "--out-dir",
            &songs_dir_str,
            "--force-lossy",
            "--quality",
            "fast",
            "--register",
            "--export-portable",
            "--portable-format",
            "opus",
        ]))
        .expect("valid separate args");
        assert!(parsed.export_portable);
        assert_eq!(parsed.portable_format, BundleFormat::Opus);
        assert_eq!(parsed.slug.as_deref(), Some("pneuma"));
        assert_eq!(parsed.out_dir, Some(songs_dir));
        assert!(!parsed.python_args.iter().any(|a| a == "--export-portable"));
        assert!(!parsed.python_args.iter().any(|a| a == "--portable-format"));
        assert!(parsed.python_args.iter().any(|a| a == "--force-lossy"));
        assert!(parsed.python_args.iter().any(|a| a == "--reseparate"));
        assert!(parsed.python_args.iter().any(|a| a == "--slug"));
        assert!(parsed.python_args.iter().any(|a| a == "--out-dir"));

        let out_dir = std::env::temp_dir().join("maple-stems-out");
        let out_dir_arg = format!("--out-dir={}", out_dir.display());
        let eq_parsed = parse_separate_cli_args(&str_vec(&[
            "--slug=schism",
            &out_dir_arg,
            "--export-portable",
            "--portable-format=mp3",
        ]))
        .expect("valid equals form");
        assert_eq!(eq_parsed.portable_format, BundleFormat::Mp3);
        assert_eq!(eq_parsed.slug.as_deref(), Some("schism"));
        assert_eq!(eq_parsed.out_dir, Some(out_dir));

        assert!(
            parse_separate_cli_args(&str_vec(&[
                "--slug",
                "pneuma",
                "--export-portable",
                "--portable-format",
                "wav"
            ]))
            .is_err()
        );
        assert!(
            parse_separate_cli_args(&str_vec(&["--slug", "pneuma", "--portable-format"])).is_err()
        );
        assert!(parse_separate_cli_args(&str_vec(&["--export-portable"])).is_err());
        assert!(
            parse_separate_cli_args(&str_vec(&["--export-portable", "--slug", "Bad_Slug"]))
                .is_err()
        );
    }

    #[test]
    fn test_build_command_passes_force_lossy_only_for_reseparate_and_never_portable_flags() {
        let base_resep = StemJobSpec {
            source: StemSource::Reseparate,
            slug: "pneuma".to_string(),
            title: "Pneuma".to_string(),
            quality: StemQuality::Fast,
            register: true,
            export_portable: true,
            portable_format: BundleFormat::Opus,
            force_lossy: true,
        };
        let cmd_forced = build_command(&base_resep, true).expect("build forced reseparate");
        let args_forced: Vec<String> = cmd_forced
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args_forced.iter().any(|a| a == "--reseparate"));
        assert!(args_forced.iter().any(|a| a == "--force-lossy"));
        assert!(!args_forced.iter().any(|a| a == "--export-portable"));
        assert!(!args_forced.iter().any(|a| a == "--portable-format"));

        let mut no_force = base_resep.clone();
        no_force.force_lossy = false;
        let args_unforced: Vec<String> = build_command(&no_force, false)
            .expect("build unforced reseparate")
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args_unforced.iter().any(|a| a == "--reseparate"));
        assert!(!args_unforced.iter().any(|a| a == "--force-lossy"));

        let mut url_spec = base_resep;
        url_spec.source = StemSource::Url("https://youtu.be/dGR65RWwzg8".to_string());
        let args_url: Vec<String> = build_command(&url_spec, false)
            .expect("build url spec")
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args_url.iter().any(|a| a == "--url"));
        assert!(!args_url.iter().any(|a| a == "--force-lossy"));
        assert!(!args_url.iter().any(|a| a == "--export-portable"));
    }

    fn cmd_args(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect()
    }

    fn cmd_env_value(cmd: &Command, key: &str) -> Option<String> {
        cmd.get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new(key))
            .and_then(|(_, v)| v.map(|val| val.to_string_lossy().to_string()))
    }

    fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
    }

    #[test]
    fn test_build_command_url_trims_and_sets_env_and_optional_title() {
        let spec_with_title = StemJobSpec {
            source: StemSource::Url("  https://youtu.be/dGR65RWwzg8  ".to_string()),
            slug: "lateralus".to_string(),
            title: "  Tool - Lateralus  ".to_string(),
            quality: StemQuality::Sota,
            register: true,
            export_portable: false,
            portable_format: BundleFormat::default(),
            force_lossy: false,
        };
        let cmd = build_command(&spec_with_title, true).expect("build url command with title");
        let args = cmd_args(&cmd);
        assert_eq!(
            flag_value(&args, "--url"),
            Some("https://youtu.be/dGR65RWwzg8")
        );
        assert_eq!(flag_value(&args, "--slug"), Some("lateralus"));
        assert_eq!(flag_value(&args, "--title"), Some("Tool - Lateralus"));
        assert_eq!(flag_value(&args, "--quality"), Some("sota"));
        assert!(args.iter().any(|a| a == "--register"));
        assert!(args.iter().any(|a| a == "--progress"));
        assert_eq!(
            cmd_env_value(&cmd, "PYTHONUNBUFFERED").as_deref(),
            Some("1")
        );
        assert_eq!(
            cmd_env_value(&cmd, "PYTORCH_CUDA_ALLOC_CONF").as_deref(),
            Some("expandable_segments:True")
        );

        let spec_blank_title = StemJobSpec {
            title: "   \t  ".to_string(),
            register: false,
            ..spec_with_title
        };
        let cmd_blank = build_command(&spec_blank_title, false).expect("build url without title");
        let args_blank = cmd_args(&cmd_blank);
        assert!(!args_blank.iter().any(|a| a == "--title"));
        assert!(!args_blank.iter().any(|a| a == "--register"));
        assert!(!args_blank.iter().any(|a| a == "--progress"));
    }

    #[test]
    fn test_build_command_local_file_and_reseparate_and_quality_flags() {
        let tmp_path = std::env::temp_dir().join(format!(
            "maple-build-cmd-local-{}-{}.flac",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&tmp_path, b"fake-audio").expect("write temp audio file");

        let local_spec = StemJobSpec {
            source: StemSource::LocalFile(tmp_path.clone()),
            slug: "demo-local".to_string(),
            title: "".to_string(),
            quality: StemQuality::Fast,
            register: true,
            export_portable: false,
            portable_format: BundleFormat::default(),
            force_lossy: false,
        };
        let local_res = build_command(&local_spec, false);
        let _ = std::fs::remove_file(&tmp_path);

        let local_cmd = local_res.expect("build local file command");
        let local_args = cmd_args(&local_cmd);
        assert_eq!(
            flag_value(&local_args, "--input"),
            Some(tmp_path.to_str().unwrap())
        );
        assert_eq!(flag_value(&local_args, "--slug"), Some("demo-local"));
        assert_eq!(flag_value(&local_args, "--quality"), Some("fast"));
        assert!(local_args.iter().any(|a| a == "--register"));
        assert!(!local_args.iter().any(|a| a == "--progress"));
        assert!(!local_args.iter().any(|a| a == "--title"));

        let resep_spec = StemJobSpec {
            source: StemSource::Reseparate,
            slug: "demo-resep".to_string(),
            title: "Demo Resep".to_string(),
            quality: StemQuality::Sota,
            register: false,
            export_portable: false,
            portable_format: BundleFormat::default(),
            force_lossy: false,
        };
        let resep_cmd = build_command(&resep_spec, true).expect("build reseparate command");
        let resep_args = cmd_args(&resep_cmd);
        assert!(resep_args.iter().any(|a| a == "--reseparate"));
        assert_eq!(flag_value(&resep_args, "--slug"), Some("demo-resep"));
        assert_eq!(flag_value(&resep_args, "--title"), Some("Demo Resep"));
        assert_eq!(flag_value(&resep_args, "--quality"), Some("sota"));
        assert!(!resep_args.iter().any(|a| a == "--register"));
        assert!(resep_args.iter().any(|a| a == "--progress"));
    }

    #[test]
    fn test_build_command_validation_errors() {
        let base = StemJobSpec {
            source: StemSource::Url("https://youtu.be/dGR65RWwzg8".to_string()),
            slug: "valid-slug".to_string(),
            title: "Valid".to_string(),
            quality: StemQuality::Sota,
            register: true,
            export_portable: false,
            portable_format: BundleFormat::default(),
            force_lossy: false,
        };

        for empty_url in ["", "   \n\t  "] {
            let spec = StemJobSpec {
                source: StemSource::Url(empty_url.to_string()),
                ..base.clone()
            };
            let err = build_command(&spec, false).expect_err("expected error for blank URL");
            assert!(
                err.contains("YouTube URL"),
                "unexpected error for {empty_url:?}: {err}"
            );
        }

        let missing = std::env::temp_dir().join(format!(
            "maple-does-not-exist-{}-{}.flac",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let missing_spec = StemJobSpec {
            source: StemSource::LocalFile(missing.clone()),
            ..base.clone()
        };
        let err =
            build_command(&missing_spec, false).expect_err("expected error for missing local file");
        assert!(
            err.contains("Input file not found"),
            "unexpected missing-file error: {err}"
        );

        for bad_slug in ["", "-leading", "trailing-", "Bad_Slug", "has space"] {
            let spec = StemJobSpec {
                slug: bad_slug.to_string(),
                ..base.clone()
            };
            assert!(
                build_command(&spec, false).is_err(),
                "expected slug validation error for {bad_slug:?}"
            );
        }
    }

    #[test]
    fn test_scale_separation_progress_and_post_separate_export_success_and_non_fatal_failure() {
        assert!((scale_separation_progress(0.0, true) - 0.0).abs() < 1e-9);
        assert!((scale_separation_progress(1.0, true) - 0.95).abs() < 1e-9);
        assert!((scale_separation_progress(1.5, true) - 0.95).abs() < 1e-9);
        assert!((scale_separation_progress(1.0, false) - 1.0).abs() < 1e-9);

        struct MockTranscoder {
            fail: bool,
        }
        impl BundleAudioTranscoder for MockTranscoder {
            fn transcode(
                &self,
                _input_path: &Path,
                output_path: &Path,
                _format: BundleFormat,
                _bitrate: &song_bundle::BundleBitrate,
                _tags: &song_bundle::AudioMetadataTags,
            ) -> Result<(), String> {
                if self.fail {
                    Err("mock encode failure".to_string())
                } else {
                    std::fs::write(output_path, b"audio").map_err(|e| e.to_string())
                }
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "maple-post-sep-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join("demo");
        let exports_dir = dir.join("exports");
        std::fs::create_dir_all(&song_dir).unwrap();
        let full_flac = song_dir.join("full.flac");
        std::fs::write(&full_flac, b"lossless-flac").unwrap();

        let ok = run_post_separate_export_with(
            "demo",
            BundleFormat::M4a,
            &songs_dir,
            &exports_dir,
            &MockTranscoder { fail: false },
            None,
        )
        .expect("post-separate export should succeed");
        assert_eq!(ok.output_path, exports_dir.join("demo-portable.zip"));
        assert!(ok.output_path.is_file());

        let err = run_post_separate_export_with(
            "demo",
            BundleFormat::M4a,
            &songs_dir,
            &exports_dir,
            &MockTranscoder { fail: true },
            None,
        )
        .expect_err("expected mock export failure");
        assert!(err.contains("mock encode failure"), "got: {err}");
        // Lossless FLAC remains untouched on export failure.
        assert_eq!(std::fs::read(&full_flac).unwrap(), b"lossless-flac");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
