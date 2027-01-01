use std::process::Command;

fn maple_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_maple"))
}

fn assert_help_stdout(stdout: &str) {
    for expected in [
        "separate",
        "tab-info",
        "tab-sync",
        "audio",
        "export",
        "import",
        "--record",
        "--sync-export",
        "--sync-restore",
        "--sync-midi",
        "-h",
        "--help",
        "maple <subcommand> --help",
    ] {
        assert!(
            stdout.contains(expected),
            "expected help output to contain `{expected}`, got:\n{stdout}"
        );
    }
    assert!(
        !stdout.contains("--capture-"),
        "help output must omit internal --capture-* flags"
    );
    assert!(
        !stdout.contains("--install-bundle-presets"),
        "help output must omit internal --install-bundle-presets flag"
    );
}

#[test]
fn help_flags_exit_zero_and_print_usage() {
    for flag in ["--help", "-h", "help"] {
        let out = maple_bin().arg(flag).output().expect("run maple help");
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected exit 0 for `maple {flag}`, stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_help_stdout(&stdout);
        assert!(
            out.stderr.is_empty(),
            "expected empty stderr for `maple {flag}`, got: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn invalid_args_exit_two_with_error_and_help_hint() {
    for bad in ["--unknown", "bogus"] {
        let out = maple_bin().arg(bad).output().expect("run maple bad arg");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for `maple {bad}`, stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stdout.is_empty(),
            "expected empty stdout for `maple {bad}`, got: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("error:") && stderr.contains("--help"),
            "expected error and `--help` hint in stderr for `maple {bad}`, got:\n{stderr}"
        );
    }
}

#[cfg(unix)]
mod unix_lock_tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::os::unix::io::AsRawFd;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDirGuard(PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn help_and_invalid_args_bypass_active_single_instance_lock() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "maple-cli-lock-test-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp runtime dir");
        let _guard = TempDirGuard(dir.clone());

        let lock_path = dir.join("maple.lock");
        let lock_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .expect("open lockfile");
        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, 0, "acquire exclusive flock on maple.lock");

        let help_out = maple_bin()
            .env("XDG_RUNTIME_DIR", &dir)
            .arg("--help")
            .output()
            .expect("run maple --help under lock");
        assert_eq!(help_out.status.code(), Some(0));
        let help_stdout = String::from_utf8_lossy(&help_out.stdout);
        let help_stderr = String::from_utf8_lossy(&help_out.stderr);
        assert_help_stdout(&help_stdout);
        assert!(
            !help_stderr.to_ascii_lowercase().contains("already running"),
            "help must bypass GUI lock, stderr:\n{help_stderr}"
        );

        let bad_out = maple_bin()
            .env("XDG_RUNTIME_DIR", &dir)
            .arg("--unknown")
            .output()
            .expect("run maple --unknown under lock");
        assert_eq!(bad_out.status.code(), Some(2));
        let bad_stderr = String::from_utf8_lossy(&bad_out.stderr);
        assert!(bad_out.stdout.is_empty());
        assert!(bad_stderr.contains("error:") && bad_stderr.contains("--help"));
        assert!(
            !bad_stderr.to_ascii_lowercase().contains("already running"),
            "usage error must bypass GUI lock, stderr:\n{bad_stderr}"
        );

        drop(lock_file);
    }
}
