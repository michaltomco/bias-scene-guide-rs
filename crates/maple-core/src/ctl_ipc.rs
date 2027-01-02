//! Shared single-instance control IPC protocol and `maple reload` CLI helpers.
//!
//! Uses a newline-delimited JSON protocol over a Unix domain socket on Linux
//! (`util::ctl_sock_path()`) and a named pipe on Windows (`WINDOWS_CTL_PIPE`).

#[cfg(unix)]
use crate::util;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Named pipe path used for single-instance control IPC on Windows.
pub const WINDOWS_CTL_PIPE: &str = r"\\.\pipe\maple-ctl";

/// Commands accepted by the running Maple desktop instance over control IPC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CtlIpcCommand {
    Record {
        slug: Option<String>,
        explicit_dir: Option<PathBuf>,
    },
    BiasOutput {
        sink: String,
    },
    Reload {
        slug: Option<String>,
    },
}

fn normalize_optional_slug(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Encode a `record` control IPC JSON line (including trailing `\n`).
pub fn encode_record_line(slug: Option<&str>, explicit_dir: Option<&Path>) -> String {
    let payload = json!({
        "cmd": "record",
        "slug": normalize_optional_slug(slug),
        "dir": explicit_dir.map(|p| p.to_string_lossy().to_string()),
    });
    format!("{payload}\n")
}

/// Encode a `bias_output` control IPC JSON line (including trailing `\n`).
pub fn encode_bias_output_line(sink: &str) -> String {
    let payload = json!({
        "cmd": "bias_output",
        "sink": sink,
    });
    format!("{payload}\n")
}

/// Encode a `reload` control IPC JSON line (including trailing `\n`).
pub fn encode_reload_line(slug: Option<&str>) -> String {
    let payload = json!({
        "cmd": "reload",
        "slug": normalize_optional_slug(slug),
    });
    format!("{payload}\n")
}

/// Parse a single control IPC JSON line.
///
/// Missing, `null`, empty, or whitespace-only `"slug"` fields normalize to `None`.
/// Blank lines, malformed JSON, and unknown `"cmd"` values return `None`.
pub fn parse_ctl_ipc_line(line: &str) -> Option<CtlIpcCommand> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let v = serde_json::from_str::<Value>(trimmed).ok()?;
    match v.get("cmd").and_then(Value::as_str)? {
        "record" => {
            let slug = normalize_optional_slug(v.get("slug").and_then(Value::as_str));
            let explicit_dir = v
                .get("dir")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            Some(CtlIpcCommand::Record { slug, explicit_dir })
        }
        "bias_output" => {
            let sink = v
                .get("sink")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(CtlIpcCommand::BiasOutput { sink })
        }
        "reload" => {
            let slug = normalize_optional_slug(v.get("slug").and_then(Value::as_str));
            Some(CtlIpcCommand::Reload { slug })
        }
        _ => None,
    }
}

#[cfg(unix)]
pub fn send_ctl_ipc_line_to(path: &Path, line: &str) -> std::io::Result<()> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(path)?;
    stream.write_all(line.as_bytes())
}

#[cfg(unix)]
pub fn send_ctl_ipc_line(line: &str) -> std::io::Result<()> {
    send_ctl_ipc_line_to(&util::ctl_sock_path(), line)
}

#[cfg(windows)]
pub fn send_ctl_ipc_line_to(pipe_name: &str, line: &str) -> std::io::Result<()> {
    let mut pipe = std::fs::OpenOptions::new().write(true).open(pipe_name)?;
    pipe.write_all(line.as_bytes())
}

#[cfg(windows)]
pub fn send_ctl_ipc_line(line: &str) -> std::io::Result<()> {
    send_ctl_ipc_line_to(WINDOWS_CTL_PIPE, line)
}

/// Send a `reload` command to the running Maple instance over control IPC.
pub fn send_reload(slug: Option<&str>) -> std::io::Result<()> {
    let line = encode_reload_line(slug);
    send_ctl_ipc_line(&line)
}

/// Best-effort reload notification that silently ignores all IPC errors and
/// never writes to stdout or stderr.
pub fn notify_reload_best_effort(slug: Option<&str>) {
    let _ = send_reload(slug);
}

/// Parsed arguments for `maple reload`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadCliAction {
    Help,
    Run {
        slug: Option<String>,
        if_running: bool,
    },
}

/// Usage text printed by `maple reload --help`.
pub fn format_reload_usage() -> String {
    [
        "Usage: maple reload [slug] [--if-running]",
        "",
        "Notify a running Maple instance to reload the Song Catalog and Tabs.",
        "",
        "Arguments:",
        "  [slug]            Scope active-Song Tabs reload to a single Song slug",
        "",
        "Options:",
        "  --if-running      Exit 0 quietly when no Maple instance is listening",
        "  -h, --help        Show this help message and exit",
        "",
        "Exit codes:",
        "  0                 Reload delivered (or skipped quietly with --if-running)",
        "  1                 No running Maple instance reachable",
        "  2                 Invalid arguments",
        "",
    ]
    .join("\n")
}

/// Parse arguments passed after `maple reload` (or `maple --reload`).
pub fn parse_reload_args(args: &[String]) -> Result<ReloadCliAction, String> {
    let mut slug: Option<String> = None;
    let mut slug_seen = false;
    let mut if_running = false;

    for raw in args {
        let arg = raw.as_str();
        match arg {
            "-h" | "--help" => return Ok(ReloadCliAction::Help),
            "--if-running" => if_running = true,
            _ if arg.starts_with('-') => {
                return Err(format!("unknown flag `{arg}`"));
            }
            _ => {
                if slug_seen {
                    return Err(format!("unexpected extra argument `{arg}`"));
                }
                slug_seen = true;
                slug = normalize_optional_slug(Some(arg));
            }
        }
    }

    Ok(ReloadCliAction::Run { slug, if_running })
}

/// Dependency-injected runner for `maple reload` CLI handling.
pub fn run_reload_cli_with(
    args: &[String],
    send: impl FnOnce(Option<&str>) -> std::io::Result<()>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    match parse_reload_args(args) {
        Ok(ReloadCliAction::Help) => {
            let _ = write!(stdout, "{}", format_reload_usage());
            0
        }
        Err(msg) => {
            let _ = writeln!(stderr, "error: {msg}");
            let _ = writeln!(stderr, "Run `maple reload --help` for usage.");
            2
        }
        Ok(ReloadCliAction::Run { slug, if_running }) => match send(slug.as_deref()) {
            Ok(()) => 0,
            Err(_) if if_running => 0,
            Err(e) => {
                let _ = writeln!(stderr, "error: no running Maple instance reachable ({e})");
                1
            }
        },
    }
}

/// Top-level CLI entrypoint for `maple reload`.
pub fn cmd_reload(args: &[String]) -> i32 {
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    run_reload_cli_with(args, send_reload, &mut stdout, &mut stderr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::ErrorKind;

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn encode_and_parse_reload_line_round_trip() {
        let with_slug = encode_reload_line(Some("kin"));
        assert!(with_slug.ends_with('\n'));
        assert_eq!(
            parse_ctl_ipc_line(&with_slug),
            Some(CtlIpcCommand::Reload {
                slug: Some("kin".to_string())
            })
        );

        let without_slug = encode_reload_line(None);
        assert_eq!(
            parse_ctl_ipc_line(&without_slug),
            Some(CtlIpcCommand::Reload { slug: None })
        );

        let trimmed_slug = encode_reload_line(Some("  pneuma  "));
        assert_eq!(
            parse_ctl_ipc_line(&trimmed_slug),
            Some(CtlIpcCommand::Reload {
                slug: Some("pneuma".to_string())
            })
        );
    }

    #[test]
    fn parse_ctl_ipc_line_handles_missing_empty_null_slug_and_bad_lines() {
        assert_eq!(
            parse_ctl_ipc_line(r#"{"cmd":"reload"}"#),
            Some(CtlIpcCommand::Reload { slug: None })
        );
        assert_eq!(
            parse_ctl_ipc_line(r#"{"cmd":"reload","slug":null}"#),
            Some(CtlIpcCommand::Reload { slug: None })
        );
        assert_eq!(
            parse_ctl_ipc_line(r#"{"cmd":"reload","slug":""}"#),
            Some(CtlIpcCommand::Reload { slug: None })
        );
        assert_eq!(
            parse_ctl_ipc_line(r#"{"cmd":"reload","slug":"   "}"#),
            Some(CtlIpcCommand::Reload { slug: None })
        );
        assert_eq!(parse_ctl_ipc_line(""), None);
        assert_eq!(parse_ctl_ipc_line("   \n"), None);
        assert_eq!(parse_ctl_ipc_line("{not json"), None);
        assert_eq!(parse_ctl_ipc_line(r#"{"cmd":"unknown"}"#), None);
        assert_eq!(parse_ctl_ipc_line(r#"{"slug":"kin"}"#), None);
    }

    #[test]
    fn encode_and_parse_record_and_bias_output_lines() {
        let dir = std::env::temp_dir().join("takes");
        let rec = encode_record_line(Some("kin"), Some(&dir));
        assert_eq!(
            parse_ctl_ipc_line(&rec),
            Some(CtlIpcCommand::Record {
                slug: Some("kin".to_string()),
                explicit_dir: Some(dir),
            })
        );
        let bias = encode_bias_output_line("alsa_output.test");
        assert_eq!(
            parse_ctl_ipc_line(&bias),
            Some(CtlIpcCommand::BiasOutput {
                sink: "alsa_output.test".to_string()
            })
        );
    }

    #[test]
    fn parse_reload_args_accepts_slug_if_running_and_help() {
        assert_eq!(
            parse_reload_args(&[]),
            Ok(ReloadCliAction::Run {
                slug: None,
                if_running: false
            })
        );
        assert_eq!(
            parse_reload_args(&strs(&["kin"])),
            Ok(ReloadCliAction::Run {
                slug: Some("kin".to_string()),
                if_running: false
            })
        );
        assert_eq!(
            parse_reload_args(&strs(&["--if-running"])),
            Ok(ReloadCliAction::Run {
                slug: None,
                if_running: true
            })
        );
        assert_eq!(
            parse_reload_args(&strs(&["kin", "--if-running"])),
            Ok(ReloadCliAction::Run {
                slug: Some("kin".to_string()),
                if_running: true
            })
        );
        assert_eq!(
            parse_reload_args(&strs(&["--if-running", "kin"])),
            Ok(ReloadCliAction::Run {
                slug: Some("kin".to_string()),
                if_running: true
            })
        );
        assert_eq!(
            parse_reload_args(&strs(&["--help"])),
            Ok(ReloadCliAction::Help)
        );
        assert_eq!(parse_reload_args(&strs(&["-h"])), Ok(ReloadCliAction::Help));
    }

    #[test]
    fn parse_reload_args_rejects_unknown_flags_and_extra_args() {
        assert!(parse_reload_args(&strs(&["--unknown"])).is_err());
        assert!(parse_reload_args(&strs(&["kin", "extra"])).is_err());
        assert!(parse_reload_args(&strs(&["--if-running", "a", "b"])).is_err());
        assert!(parse_reload_args(&strs(&["", "extra"])).is_err());
        assert!(parse_reload_args(&strs(&["", ""])).is_err());
        assert!(parse_reload_args(&strs(&["   ", "extra"])).is_err());
    }

    #[test]
    fn run_reload_cli_with_exit_codes_and_output() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let sent = RefCell::new(None);
        let code = run_reload_cli_with(
            &strs(&["kin"]),
            |slug| {
                *sent.borrow_mut() = slug.map(str::to_string);
                Ok(())
            },
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert_eq!(sent.borrow().as_deref(), Some("kin"));
        assert!(out.is_empty());
        assert!(err.is_empty());

        // Not running without --if-running -> exit 1 with stderr message.
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_reload_cli_with(
            &[],
            |_| Err(std::io::Error::new(ErrorKind::ConnectionRefused, "refused")),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let err_text = String::from_utf8(err).unwrap();
        assert!(
            err_text.contains("no running Maple instance"),
            "unexpected stderr: {err_text}"
        );

        // Not running with --if-running -> exit 0 quietly.
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_reload_cli_with(
            &strs(&["--if-running"]),
            |_| Err(std::io::Error::new(ErrorKind::NotFound, "missing")),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(out.is_empty());
        assert!(err.is_empty());

        // Usage error -> exit 2 with stderr message.
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_reload_cli_with(&strs(&["a", "b"]), |_| Ok(()), &mut out, &mut err);
        assert_eq!(code, 2);
        assert!(out.is_empty());
        assert!(!err.is_empty());

        // Help -> exit 0 with usage on stdout.
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_reload_cli_with(&strs(&["--help"]), |_| Ok(()), &mut out, &mut err);
        assert_eq!(code, 0);
        let out_text = String::from_utf8(out).unwrap();
        assert!(out_text.contains("maple reload [slug] [--if-running]"));
        assert!(err.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_send_and_parse_round_trip() {
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(format!(
            "maple-ctl-ipc-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sock_path = dir.join("maple-ctl.sock");
        // Bind synchronously before spawning the accept thread so connect cannot race.
        let listener = UnixListener::bind(&sock_path).unwrap();

        let accept_handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            line
        });

        let line = encode_reload_line(Some("kin"));
        send_ctl_ipc_line_to(&sock_path, &line).unwrap();
        let received = accept_handle.join().unwrap();
        assert_eq!(
            parse_ctl_ipc_line(&received),
            Some(CtlIpcCommand::Reload {
                slug: Some("kin".to_string())
            })
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
