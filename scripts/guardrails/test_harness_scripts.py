"""Subprocess tests for scripts/check, scripts/capture-ui, and .githooks/."""

from __future__ import annotations

import os
import pathlib
import shlex
import shutil
import unittest

from guardrails.test_support import (
    CAPTURE_SCRIPT,
    CARGO_ENV_SCRIPT,
    CHECK_SCRIPT,
    REPO_ROOT,
    TempRepoTestCase,
    base_env,
    make_minimal_bin,
    run_cmd,
    write_file,
)


class TestHarnessScripts(TempRepoTestCase):
    def setUp(self) -> None:
        super().setUp()
        self.empty_bin = make_minimal_bin(self.tmpdir)
        self.stub_bin = self.tmpdir / "stub-bin"
        write_file(self.stub_bin / "sccache", "#!/usr/bin/env bash\nexit 0\n", executable=True)

        self.cargo_stub_bin = self.tmpdir / "cargo-stub-bin"
        write_file(
            self.cargo_stub_bin / "cargo",
            """#!/usr/bin/env bash
if [[ -n "${CARGO_LOG:-}" ]]; then
  printf '%s\\n' "$*" >>"$CARGO_LOG"
fi
if [[ "${CARGO_FAIL_TEST:-0}" == "1" && "${1:-}" == "test" ]]; then
  printf 'failures:\\n    sample_failing_test\\n' >&2
  exit 101
fi
exit 0
""",
            executable=True,
        )
        write_file(self.cargo_stub_bin / "shellcheck", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(self.cargo_stub_bin / "actionlint", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(self.cargo_stub_bin / "ruff", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        self.no_venv_home = self.tmpdir / "no-venv-home"
        self.no_venv_home.mkdir()

    def _make_stub_check_repo(self, name: str) -> pathlib.Path:
        repo = self.tmpdir / name
        (repo / "scripts").mkdir(parents=True, exist_ok=True)
        shutil.copy2(CHECK_SCRIPT, repo / "scripts/check")
        shutil.copy2(CARGO_ENV_SCRIPT, repo / "scripts/cargo-env.sh")
        (repo / "scripts/check").chmod(0o755)
        write_file(repo / "scripts/check-guardrails", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(repo / "scripts/test-guardrails", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        return repo

    def test_sccache_wrapper_precedence(self) -> None:
        path = f"{self.stub_bin}:{os.environ['PATH']}"
        proc = run_cmd([CHECK_SCRIPT, "--print-rustc-wrapper"], env=base_env("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER", PATH=path))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), "sccache")

        proc = run_cmd([CHECK_SCRIPT, "--print-rustc-wrapper"], env=base_env("CARGO_BUILD_RUSTC_WRAPPER", RUSTC_WRAPPER="/custom/wrapper", PATH=path))
        self.assertEqual(proc.stdout.strip(), "/custom/wrapper")

        proc = run_cmd([CHECK_SCRIPT, "--print-rustc-wrapper"], env=base_env("RUSTC_WRAPPER", CARGO_BUILD_RUSTC_WRAPPER="/custom/cargo-wrapper", PATH=path))
        self.assertEqual(proc.stdout.strip(), "<unset>")

        proc = run_cmd([CHECK_SCRIPT, "--print-rustc-wrapper"], env=base_env("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER", PATH=str(self.empty_bin)))
        self.assertEqual(proc.stdout.strip(), "<unset>")

    def test_fast_linux_linker_precedence_overrides_and_platform_scoping(self) -> None:
        rustflags_vars = (
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            "RUSTFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_BUILD_RUSTFLAGS",
        )
        mold_bin = self.tmpdir / "mold-bin"
        ld_lld_bin = self.tmpdir / "ld-lld-bin"
        lld_bin = self.tmpdir / "lld-bin"
        write_file(mold_bin / "mold", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(ld_lld_bin / "ld.lld", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(lld_bin / "lld", "#!/usr/bin/env bash\nexit 0\n", executable=True)

        # 1. Precedence: mold > ld.lld > lld > default (<unset>).
        for label, path, expected in (
            ("mold_preferred_over_lld", f"{mold_bin}:{ld_lld_bin}:{lld_bin}:{self.empty_bin}", "-C link-arg=-fuse-ld=mold"),
            ("mold_only", f"{mold_bin}:{self.empty_bin}", "-C link-arg=-fuse-ld=mold"),
            ("ld_lld_over_lld", f"{ld_lld_bin}:{lld_bin}:{self.empty_bin}", "-C link-arg=-fuse-ld=lld"),
            ("lld_only", f"{lld_bin}:{self.empty_bin}", "-C link-arg=-fuse-ld=lld"),
            ("default_unset", str(self.empty_bin), "<unset>"),
        ):
            with self.subTest(case=label):
                proc = run_cmd(
                    [CHECK_SCRIPT, "--print-linux-rustflags"],
                    env=base_env(*rustflags_vars, PATH=path),
                )
                self.assertEqual(proc.returncode, 0, proc.stderr)
                self.assertEqual(proc.stdout.strip(), expected)

        # 2. Explicit user overrides (non-empty and empty string) are never overwritten.
        mold_path = f"{mold_bin}:{self.empty_bin}"
        proc = run_cmd(
            [CHECK_SCRIPT, "--print-linux-rustflags"],
            env=base_env(
                *rustflags_vars,
                CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=gold",
                PATH=mold_path,
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), "-C link-arg=-fuse-ld=gold")

        proc = run_cmd(
            [CHECK_SCRIPT, "--print-linux-rustflags"],
            env=base_env(
                *rustflags_vars,
                CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="",
                PATH=mold_path,
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), "")

        for var in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS"):
            for value in ("-C opt-level=2", ""):
                with self.subTest(override_var=var, value=value):
                    proc = run_cmd(
                        [CHECK_SCRIPT, "--print-linux-rustflags"],
                        env=base_env(*rustflags_vars, **{var: value}, PATH=mold_path),
                    )
                    self.assertEqual(proc.returncode, 0, proc.stderr)
                    self.assertEqual(proc.stdout.strip(), "<unset>")

        # 3. Non-Linux / non-x86_64 platforms never get Linux linker rustflags.
        for ostype, hosttype in (
            ("msys", "x86_64"),
            ("cygwin", "x86_64"),
            ("darwin23", "arm64"),
            ("linux-gnu", "aarch64"),
        ):
            with self.subTest(ostype=ostype, hosttype=hosttype):
                proc = run_cmd(
                    [
                        "bash",
                        "-c",
                        (
                            f'OSTYPE={shlex.quote(ostype)}; '
                            f'HOSTTYPE={shlex.quote(hosttype)}; '
                            f'source {shlex.quote(str(CARGO_ENV_SCRIPT))}; '
                            'maple_setup_cargo_env; '
                            'maple_print_linux_rustflags'
                        ),
                    ],
                    env=base_env(*rustflags_vars, PATH=mold_path),
                )
                self.assertEqual(proc.returncode, 0, proc.stderr)
                self.assertEqual(proc.stdout.strip(), "<unset>")

        # 4. sccache auto-detection and per-worktree CARGO_TARGET_DIR isolation remain intact with mold.
        combo_path = f"{self.stub_bin}:{mold_bin}:{self.empty_bin}"
        combo_env = base_env(
            *rustflags_vars,
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            PATH=combo_path,
        )
        self.assertEqual(run_cmd([CHECK_SCRIPT, "--print-rustc-wrapper"], env=combo_env).stdout.strip(), "sccache")
        self.assertEqual(run_cmd([CHECK_SCRIPT, "--print-target-dir"], env=combo_env).stdout.strip(), "<unset>")
        self.assertEqual(
            run_cmd([CHECK_SCRIPT, "--print-linux-rustflags"], env=combo_env).stdout.strip(),
            "-C link-arg=-fuse-ld=mold",
        )

    def test_print_test_cmd_display_and_headless(self) -> None:
        proc = run_cmd([CHECK_SCRIPT, "--print-test-cmd"], env=base_env("WAYLAND_DISPLAY", DISPLAY=":0", PATH=str(self.empty_bin)))
        self.assertEqual(proc.stdout.strip(), "cargo test --locked -q")

        proc = run_cmd([CHECK_SCRIPT, "--print-test-cmd"], env=base_env("DISPLAY", WAYLAND_DISPLAY="wayland-0", PATH=str(self.empty_bin)))
        self.assertEqual(proc.stdout.strip(), "cargo test --locked -q")

        xvfb_bin = self.tmpdir / "xvfb-bin"
        write_file(xvfb_bin / "xvfb-run", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        proc = run_cmd([CHECK_SCRIPT, "--print-test-cmd"], env=base_env("DISPLAY", "WAYLAND_DISPLAY", PATH=f"{xvfb_bin}:{self.empty_bin}"))
        self.assertEqual(proc.stdout.strip(), "xvfb-run -a cargo test --locked -q")

        proc = run_cmd([CHECK_SCRIPT, "--print-test-cmd"], env=base_env("DISPLAY", "WAYLAND_DISPLAY", PATH=str(self.empty_bin)))
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("xvfb-run", proc.stderr)
        self.assertIn("xorg-server-xvfb", proc.stderr)

    def test_cargo_nextest_autodetection_opt_out_and_scope_passthrough(self) -> None:
        nextest_bin = self.tmpdir / "nextest-bin"
        write_file(nextest_bin / "cargo-nextest", "#!/usr/bin/env bash\nexit 0\n", executable=True)

        xvfb_bin = self.tmpdir / "nextest-xvfb-bin"
        write_file(xvfb_bin / "xvfb-run", "#!/usr/bin/env bash\nexit 0\n", executable=True)

        # 1. --print-test-cmd auto-detects cargo-nextest (quiet uses --cargo-quiet --status-level fail --show-progress none)
        proc = run_cmd(
            [CHECK_SCRIPT, "--print-test-cmd"],
            env=base_env("WAYLAND_DISPLAY", "MAPLE_USE_CARGO_TEST", DISPLAY=":0", PATH=f"{nextest_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(
            proc.stdout.strip(),
            "cargo nextest run --locked --cargo-quiet --status-level fail --show-progress none",
        )

        # 2. Fallback to cargo test --locked -q when cargo-nextest is absent
        proc = run_cmd(
            [CHECK_SCRIPT, "--print-test-cmd"],
            env=base_env("WAYLAND_DISPLAY", "MAPLE_USE_CARGO_TEST", DISPLAY=":0", PATH=str(self.empty_bin)),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), "cargo test --locked -q")

        # 3. Opt-out env var forces cargo test --locked even when cargo-nextest is on PATH
        proc = run_cmd(
            [CHECK_SCRIPT, "--print-test-cmd"],
            env=base_env(
                "WAYLAND_DISPLAY",
                DISPLAY=":0",
                MAPLE_USE_CARGO_TEST="1",
                PATH=f"{nextest_bin}:{self.empty_bin}",
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), "cargo test --locked -q")

        # 4. Headless xvfb-run -a wrapping for both cargo-nextest and cargo test
        proc = run_cmd(
            [CHECK_SCRIPT, "--print-test-cmd"],
            env=base_env("DISPLAY", "WAYLAND_DISPLAY", "MAPLE_USE_CARGO_TEST", PATH=f"{xvfb_bin}:{nextest_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(
            proc.stdout.strip(),
            "xvfb-run -a cargo nextest run --locked --cargo-quiet --status-level fail --show-progress none",
        )

        proc = run_cmd(
            [CHECK_SCRIPT, "--print-test-cmd"],
            env=base_env("DISPLAY", "WAYLAND_DISPLAY", MAPLE_USE_CARGO_TEST="1", PATH=f"{xvfb_bin}:{nextest_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), "xvfb-run -a cargo test --locked -q")

        # 5. Verbose --test with nextest omits quiet flags and forwards -p <pkg> and filter
        cargo_log = self.tmpdir / "nextest-cargo.log"
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--test", "-p", "maple-core", "my_filter"],
            env=base_env(
                "WAYLAND_DISPLAY",
                "MAPLE_USE_CARGO_TEST",
                DISPLAY=":0",
                CARGO_LOG=str(cargo_log),
                PATH=f"{self.cargo_stub_bin}:{nextest_bin}:{self.empty_bin}",
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8").strip(), "nextest run --locked --show-progress none -p maple-core my_filter")

        # --test with nextest and -p <pkg> without filter
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--test", "-p", "maple-core"],
            env=base_env(
                "WAYLAND_DISPLAY",
                "MAPLE_USE_CARGO_TEST",
                DISPLAY=":0",
                CARGO_LOG=str(cargo_log),
                PATH=f"{self.cargo_stub_bin}:{nextest_bin}:{self.empty_bin}",
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8").strip(), "nextest run --locked --show-progress none -p maple-core")

        # --test with opt-out forces cargo test --locked -p <pkg> filter
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--test", "-p", "maple-core", "my_filter"],
            env=base_env(
                "WAYLAND_DISPLAY",
                DISPLAY=":0",
                MAPLE_USE_CARGO_TEST="1",
                CARGO_LOG=str(cargo_log),
                PATH=f"{self.cargo_stub_bin}:{nextest_bin}:{self.empty_bin}",
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8").strip(), "test --locked -p maple-core my_filter")

        # 6. Full default run uses nextest quiet flags when available
        check_repo = self._make_stub_check_repo("check-nextest-default")
        py_ok_bin = self.tmpdir / "nextest-py-ok-bin"
        write_file(py_ok_bin / "python3", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [check_repo / "scripts/check"],
            env=base_env(
                "CI",
                "WAYLAND_DISPLAY",
                "MAPLE_USE_CARGO_TEST",
                "RUSTC_WRAPPER",
                "CARGO_BUILD_RUSTC_WRAPPER",
                "CARGO_TARGET_DIR",
                "CARGO_BUILD_TARGET_DIR",
                HOME=str(self.no_venv_home),
                DISPLAY=":0",
                CARGO_LOG=str(cargo_log),
                PATH=f"{self.cargo_stub_bin}:{nextest_bin}:{py_ok_bin}:{self.empty_bin}",
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn(
            "nextest run --locked --cargo-quiet --status-level fail --show-progress none --workspace",
            cargo_log.read_text(encoding="utf-8").splitlines(),
        )

        # 7. --check and --fast forward -p <pkg> (in --fast, BEFORE -- -D warnings)
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--check", "-p", "maple-core"],
            env=base_env("WAYLAND_DISPLAY", DISPLAY=":0", CARGO_LOG=str(cargo_log), PATH=f"{self.cargo_stub_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8").strip(), "check --locked --all-targets -p maple-core")

        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [check_repo / "scripts/check", "--fast", "-p", "maple-core"],
            env=base_env(
                "CI",
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "RUSTC_WRAPPER",
                "CARGO_BUILD_RUSTC_WRAPPER",
                "CARGO_TARGET_DIR",
                "CARGO_BUILD_TARGET_DIR",
                HOME=str(self.no_venv_home),
                CARGO_LOG=str(cargo_log),
                PATH=f"{self.cargo_stub_bin}:{self.empty_bin}",
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(
            cargo_log.read_text(encoding="utf-8").splitlines(),
            [
                "fmt --check",
                "clippy --locked --all-targets -p maple-core -- -D warnings",
            ],
        )

    def test_default_check_and_targeted_flags(self) -> None:
        check_repo = self._make_stub_check_repo("check-default-run")
        py_ok_bin = self.tmpdir / "default-py-ok-bin"
        write_file(py_ok_bin / "python3", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        cargo_log = self.tmpdir / "default-cargo.log"
        cargo_log.write_text("", encoding="utf-8")

        env = base_env(
            "CI",
            "WAYLAND_DISPLAY",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            HOME=str(self.no_venv_home),
            DISPLAY=":0",
            CARGO_LOG=str(cargo_log),
            PATH=f"{self.cargo_stub_bin}:{py_ok_bin}:{self.empty_bin}",
        )
        proc = run_cmd([check_repo / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        lines = cargo_log.read_text(encoding="utf-8").splitlines()
        self.assertIn("fmt --check", lines)
        self.assertIn("clippy --locked --workspace --all-targets -- -D warnings", lines)
        self.assertIn("test --locked -q --workspace", lines)

        cargo_log.write_text("", encoding="utf-8")
        fail_proc = run_cmd([check_repo / "scripts/check"], env={**env, "CARGO_FAIL_TEST": "1"})
        self.assertNotEqual(fail_proc.returncode, 0)
        self.assertIn("failures:", fail_proc.stderr + fail_proc.stdout)
        self.assertIn("sample_failing_test", fail_proc.stderr + fail_proc.stdout)

        # --check passes --locked --workspace --all-targets
        check_only_log = self.tmpdir / "check-only.log"
        check_only_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--check"],
            env=base_env("WAYLAND_DISPLAY", DISPLAY=":0", CARGO_LOG=str(check_only_log), PATH=f"{self.cargo_stub_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(check_only_log.read_text(encoding="utf-8").strip(), "check --locked --workspace --all-targets")

        # --test stays verbose (no -q)
        targeted_log = self.tmpdir / "targeted.log"
        targeted_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--test", "my_filter", "--", "--nocapture"],
            env=base_env("WAYLAND_DISPLAY", DISPLAY=":0", CARGO_LOG=str(targeted_log), PATH=f"{self.cargo_stub_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(targeted_log.read_text(encoding="utf-8").strip(), "test --locked --workspace my_filter -- --nocapture")

        xvfb_log_bin = self.tmpdir / "xvfb-log-bin"
        write_file(xvfb_log_bin / "xvfb-run", '#!/usr/bin/env bash\nprintf \'%s\\n\' "$*" >>"$XVFB_LOG"\nexit 0\n', executable=True)
        xvfb_log = self.tmpdir / "targeted-xvfb.log"
        xvfb_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--test", "my_filter"],
            env=base_env("DISPLAY", "WAYLAND_DISPLAY", XVFB_LOG=str(xvfb_log), PATH=f"{xvfb_log_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(xvfb_log.read_text(encoding="utf-8").strip(), "-a cargo test --locked --workspace my_filter")

    def test_linked_worktree_target_dir_and_capture_ui_dry_run(self) -> None:
        wt_main = self.tmpdir / "wt-main"
        wt_linked = self.tmpdir / "wt-linked"
        (wt_main / "scripts").mkdir(parents=True)
        shutil.copy2(CHECK_SCRIPT, wt_main / "scripts/check")
        shutil.copy2(CAPTURE_SCRIPT, wt_main / "scripts/capture-ui")
        shutil.copy2(CARGO_ENV_SCRIPT, wt_main / "scripts/cargo-env.sh")
        (wt_main / "scripts/check").chmod(0o755)
        (wt_main / "scripts/capture-ui").chmod(0o755)

        run_cmd(["git", "-C", wt_main, "init", "-q", "-b", "main"])
        run_cmd(["git", "-C", wt_main, "config", "user.email", "test@example.com"])
        run_cmd(["git", "-C", wt_main, "config", "user.name", "Test"])
        run_cmd(["git", "-C", wt_main, "add", "scripts/"])
        run_cmd(["git", "-C", wt_main, "commit", "-q", "-m", "init"])
        run_cmd(["git", "-C", wt_main, "worktree", "add", "-q", "-b", "test-wt", wt_linked])

        for script in (wt_main / "scripts/check", wt_linked / "scripts/check"):
            self.assertEqual(
                run_cmd([script, "--print-target-dir"], env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR")).stdout.strip(),
                "<unset>",
            )
        self.assertEqual(
            run_cmd([wt_linked / "scripts/check", "--print-target-dir"], env=base_env("CARGO_BUILD_TARGET_DIR", CARGO_TARGET_DIR="/custom/target")).stdout.strip(),
            "/custom/target",
        )
        self.assertEqual(
            run_cmd([wt_linked / "scripts/check", "--print-target-dir"], env=base_env("CARGO_TARGET_DIR", CARGO_BUILD_TARGET_DIR="/custom/cargo-target")).stdout.strip(),
            "<unset>",
        )
        self.assertEqual(
            run_cmd([wt_linked / "scripts/check", "--print-target-dir"], env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", PATH=str(self.empty_bin))).stdout.strip(),
            "<unset>",
        )

        dry_out = self.tmpdir / "nonexistent-dry-run-dir"
        path = f"{self.stub_bin}:{os.environ['PATH']}"
        self.assertEqual(
            run_cmd([CAPTURE_SCRIPT, "--out", dry_out, "--print-rustc-wrapper"], env=base_env("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER", PATH=path)).stdout.strip(),
            "sccache",
        )
        self.assertEqual(
            run_cmd([CAPTURE_SCRIPT, "--out", dry_out, "--print-rustc-wrapper"], env=base_env("CARGO_BUILD_RUSTC_WRAPPER", RUSTC_WRAPPER="/custom/wrapper", PATH=path)).stdout.strip(),
            "/custom/wrapper",
        )
        self.assertEqual(
            run_cmd([CAPTURE_SCRIPT, "--out", dry_out, "--print-rustc-wrapper"], env=base_env("RUSTC_WRAPPER", CARGO_BUILD_RUSTC_WRAPPER="/custom/cargo-wrapper", PATH=path)).stdout.strip(),
            "<unset>",
        )
        self.assertEqual(
            run_cmd([CAPTURE_SCRIPT, "--out", dry_out, "--print-rustc-wrapper"], env=base_env("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER", PATH=str(self.empty_bin))).stdout.strip(),
            "<unset>",
        )

        for script in (wt_main / "scripts/capture-ui", wt_linked / "scripts/capture-ui"):
            self.assertEqual(
                run_cmd([script, "--out", dry_out, "--print-target-dir"], env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR")).stdout.strip(),
                "<unset>",
            )
        self.assertEqual(
            run_cmd([wt_linked / "scripts/capture-ui", "--out", dry_out, "--print-target-dir"], env=base_env("CARGO_BUILD_TARGET_DIR", CARGO_TARGET_DIR="/custom/target")).stdout.strip(),
            "/custom/target",
        )
        self.assertEqual(
            run_cmd([wt_linked / "scripts/capture-ui", "--out", dry_out, "--print-target-dir"], env=base_env("CARGO_TARGET_DIR", CARGO_BUILD_TARGET_DIR="/custom/cargo-target")).stdout.strip(),
            "<unset>",
        )
        self.assertEqual(
            run_cmd([wt_linked / "scripts/capture-ui", "--out", dry_out, "--print-target-dir"], env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", PATH=str(self.empty_bin))).stdout.strip(),
            "<unset>",
        )

        dry_default = run_cmd([wt_linked / "scripts/capture-ui", "--out", dry_out, "--dry-run"], env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"))
        self.assertEqual(dry_default.returncode, 0, dry_default.stderr)
        for needle in (
            "mode=window",
            "build=yes",
            f"bin={wt_linked}/target/debug/maple",
            f"{dry_out}/maple-dark-1260x780.png",
            f"{dry_out}/maple-dark-560x720.png",
        ):
            self.assertIn(needle, dry_default.stdout)

        dry_nobuild = run_cmd(
            [wt_linked / "scripts/capture-ui", "--no-build", "--out", dry_out, "--dry-run"],
            env=base_env("CARGO_TARGET_DIR", CARGO_BUILD_TARGET_DIR="/custom/cargo-target"),
        )
        self.assertIn("build=no", dry_nobuild.stdout)
        self.assertIn("bin=/custom/cargo-target/debug/maple", dry_nobuild.stdout)

        dry_csv = run_cmd(
            [wt_linked / "scripts/capture-ui", "--theme", "dark,light", "--surface", "main,looper,edit", "--size", "1260x780", "--out", dry_out, "--dry-run"],
            env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"),
        )
        expected_csv = "\n".join([
            f"target theme=dark surface=none size=1260x780 out={dry_out}/maple-dark-1260x780.png",
            f"target theme=dark surface=looper size=1260x780 out={dry_out}/maple-dark-1260x780-looper.png",
            f"target theme=dark surface=edit size=1260x780 out={dry_out}/maple-dark-1260x780-edit.png",
            f"target theme=light surface=none size=1260x780 out={dry_out}/maple-light-1260x780.png",
            f"target theme=light surface=looper size=1260x780 out={dry_out}/maple-light-1260x780-looper.png",
            f"target theme=light surface=edit size=1260x780 out={dry_out}/maple-light-1260x780-edit.png",
        ])
        self.assertIn("build=yes", dry_csv.stdout)
        self.assertIn(expected_csv, dry_csv.stdout)

        dry_rep = run_cmd(
            [wt_linked / "scripts/capture-ui", "--theme", "dark", "--theme", "light", "--surface", "looper", "--surface", "edit", "--size", "1260x780", "--size", "560x720", "--out", dry_out, "--dry-run"],
            env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"),
        )
        expected_rep = "\n".join([
            f"target theme=dark surface=looper size=1260x780 out={dry_out}/maple-dark-1260x780-looper.png",
            f"target theme=dark surface=looper size=560x720 out={dry_out}/maple-dark-560x720-looper.png",
            f"target theme=dark surface=edit size=1260x780 out={dry_out}/maple-dark-1260x780-edit.png",
            f"target theme=dark surface=edit size=560x720 out={dry_out}/maple-dark-560x720-edit.png",
            f"target theme=light surface=looper size=1260x780 out={dry_out}/maple-light-1260x780-looper.png",
            f"target theme=light surface=looper size=560x720 out={dry_out}/maple-light-560x720-looper.png",
            f"target theme=light surface=edit size=1260x780 out={dry_out}/maple-light-1260x780-edit.png",
            f"target theme=light surface=edit size=560x720 out={dry_out}/maple-light-560x720-edit.png",
        ])
        self.assertIn(expected_rep, dry_rep.stdout)

        dry_empty = run_cmd(
            [wt_linked / "scripts/capture-ui", "--surface", "", "--size", "1260x780", "--out", dry_out, "--dry-run"],
            env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"),
        )
        self.assertIn(
            f"target theme=dark surface=none size=1260x780 out={dry_out}/maple-dark-1260x780.png",
            dry_empty.stdout,
        )

        dry_components = run_cmd(
            [wt_linked / "scripts/capture-ui", "--components", "--out", dry_out, "--dry-run"],
            env=base_env("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"),
        )
        self.assertIn("mode=components", dry_components.stdout)
        self.assertIn(f"target out={dry_out}/components", dry_components.stdout)

        reject = run_cmd([wt_linked / "scripts/capture-ui", "--components", "--no-build", "--out", dry_out, "--dry-run"])
        self.assertNotEqual(reject.returncode, 0)
        self.assertIn("--no-build", reject.stderr)
        self.assertFalse(dry_out.exists(), "inspection flags must not create output directory")

    def test_shellcheck_flag_and_live_repo(self) -> None:
        sc_pass_bin = self.tmpdir / "sc-pass-bin"
        sc_args_file = self.tmpdir / "sc-args.txt"
        write_file(sc_pass_bin / "shellcheck", '#!/usr/bin/env bash\nprintf \'%s\\n\' "$@" >"$SC_ARGS_FILE"\nexit 0\n', executable=True)

        proc = run_cmd([CHECK_SCRIPT, "--shellcheck"], env=base_env("CI", SC_ARGS_FILE=str(sc_args_file), PATH=f"{sc_pass_bin}:{self.empty_bin}"))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(
            sc_args_file.read_text(encoding="utf-8").splitlines(),
            [
                "-x",
                "-S",
                "warning",
                "scripts/check",
                "scripts/capture-ui",
                "scripts/cargo-env.sh",
                "scripts/check-guardrails",
                "scripts/test-guardrails",
                ".githooks/pre-commit",
                ".githooks/pre-push",
            ],
        )

        sc_fail_bin = self.tmpdir / "sc-fail-bin"
        write_file(sc_fail_bin / "shellcheck", '#!/usr/bin/env bash\necho "SC2086: Double quote to prevent globbing" >&2\nexit 1\n', executable=True)
        fail = run_cmd([CHECK_SCRIPT, "--shellcheck"], env=base_env("CI", PATH=f"{sc_fail_bin}:{self.empty_bin}"))
        self.assertNotEqual(fail.returncode, 0)
        self.assertIn("SC2086", fail.stderr)

        skip = run_cmd([CHECK_SCRIPT, "--shellcheck"], env=base_env("CI", PATH=str(self.empty_bin)))
        self.assertEqual(skip.returncode, 0, skip.stderr)
        self.assertIn("warning: shellcheck not installed", skip.stderr)

        ci_fail = run_cmd([CHECK_SCRIPT, "--shellcheck"], env=base_env(CI="true", PATH=str(self.empty_bin)))
        self.assertNotEqual(ci_fail.returncode, 0)
        self.assertIn("shellcheck", ci_fail.stderr)
        self.assertIn("CI", ci_fail.stderr)

        if shutil.which("shellcheck") or os.environ.get("CI"):
            live = run_cmd([CHECK_SCRIPT, "--shellcheck"])
            self.assertEqual(live.returncode, 0, live.stdout + live.stderr)

    def test_actionlint_flag_and_default_check_integration(self) -> None:
        al_pass_bin = self.tmpdir / "al-pass-bin"
        al_args_file = self.tmpdir / "al-args.txt"
        write_file(
            al_pass_bin / "actionlint",
            '#!/usr/bin/env bash\nprintf \'%s\\n\' "$@" >"$AL_ARGS_FILE"\nexit 0\n',
            executable=True,
        )

        # Stubbed pass: passes exact .github/workflows/ci.yml arg
        proc = run_cmd(
            [CHECK_SCRIPT, "--actionlint"],
            env=base_env("CI", AL_ARGS_FILE=str(al_args_file), PATH=f"{al_pass_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(
            al_args_file.read_text(encoding="utf-8").splitlines(),
            [".github/workflows/ci.yml"],
        )

        # Stubbed lint failure diagnostic
        al_fail_bin = self.tmpdir / "al-fail-bin"
        write_file(
            al_fail_bin / "actionlint",
            '#!/usr/bin/env bash\necho "property \\"msys-location\\" is not defined" >&2\nexit 1\n',
            executable=True,
        )
        fail = run_cmd([CHECK_SCRIPT, "--actionlint"], env=base_env("CI", PATH=f"{al_fail_bin}:{self.empty_bin}"))
        self.assertNotEqual(fail.returncode, 0)
        self.assertIn("msys-location", fail.stderr)

        # Local missing-binary warning (exit 0)
        skip = run_cmd([CHECK_SCRIPT, "--actionlint"], env=base_env("CI", PATH=str(self.empty_bin)))
        self.assertEqual(skip.returncode, 0, skip.stderr)
        self.assertIn("warning: actionlint not installed; skipping GitHub Actions workflow lint", skip.stderr)

        # CI=true missing-binary failure
        ci_fail = run_cmd([CHECK_SCRIPT, "--actionlint"], env=base_env(CI="true", PATH=str(self.empty_bin)))
        self.assertNotEqual(ci_fail.returncode, 0)
        self.assertIn("actionlint", ci_fail.stderr)
        self.assertIn("CI", ci_fail.stderr)

        # Default scripts/check integration in stub repo with .github/workflows/ci.yml
        check_repo = self._make_stub_check_repo("check-actionlint-default")
        write_file(check_repo / ".github/workflows/ci.yml", "name: CI\n")
        py_ok_bin = self.tmpdir / "al-default-py-ok-bin"
        write_file(py_ok_bin / "python3", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        default_args_file = self.tmpdir / "al-default-args.txt"
        default_env = base_env(
            "CI",
            "WAYLAND_DISPLAY",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            HOME=str(self.no_venv_home),
            DISPLAY=":0",
            AL_ARGS_FILE=str(default_args_file),
            PATH=f"{al_pass_bin}:{self.cargo_stub_bin}:{py_ok_bin}:{self.empty_bin}",
        )
        default_proc = run_cmd([check_repo / "scripts/check"], env=default_env)
        self.assertEqual(default_proc.returncode, 0, default_proc.stdout + default_proc.stderr)
        self.assertEqual(
            default_args_file.read_text(encoding="utf-8").splitlines(),
            [".github/workflows/ci.yml"],
        )

        # Default scripts/check fails when actionlint fails
        default_fail_env = {**default_env, "PATH": f"{al_fail_bin}:{self.cargo_stub_bin}:{py_ok_bin}:{self.empty_bin}"}
        default_fail = run_cmd([check_repo / "scripts/check"], env=default_fail_env)
        self.assertNotEqual(default_fail.returncode, 0)
        self.assertIn("msys-location", default_fail.stderr + default_fail.stdout)

        # Live repo run when actionlint is installed or CI is set
        if shutil.which("actionlint") or os.environ.get("CI"):
            live = run_cmd([CHECK_SCRIPT, "--actionlint"])
            self.assertEqual(live.returncode, 0, live.stdout + live.stderr)

    def test_stems_test_flag_and_default_degradation(self) -> None:
        stems_home = self.tmpdir / "stems-home"
        stems_venv_bin = stems_home / ".local/share/bias-stems/.venv/bin"
        stems_py_bin = self.tmpdir / "stems-py-bin"
        stems_log = self.tmpdir / "stems-test.log"

        def _make_stub(target: pathlib.Path, tag: str) -> None:
            write_file(
                target,
                f"""#!/usr/bin/env bash
if [[ "${{1:-}}" == "-c" && $# -eq 2 ]]; then
  exit 0
fi
if [[ "${{1:-}}" == "-c" && $# -gt 2 ]]; then
  shift 2
fi
printf '%s|%s|%s\\n' '{tag}' "${{PYTHONPATH:-}}" "$*" >>"$STEMS_LOG"
if [[ "${{STEMS_FAIL_DISCOVER:-0}}" == "1" && "${{*}}" == *"discover"* ]]; then
  printf 'FAILED (failures=1)\\nsample_stems_failure\\n' >&2
  exit 1
fi
exit 0
""",
                executable=True,
            )

        _make_stub(stems_venv_bin / "python", "venv")
        _make_stub(stems_py_bin / "python3", "sys")

        stems_log.write_text("", encoding="utf-8")
        self.assertEqual(
            run_cmd([CHECK_SCRIPT, "--stems-test"], env=base_env(HOME=str(stems_home), STEMS_LOG=str(stems_log), PATH=f"{stems_py_bin}:{self.empty_bin}")).returncode,
            0,
        )
        self.assertEqual(stems_log.read_text(encoding="utf-8").strip(), "venv|stems|discover -s stems -p test_*.py -v")

        stems_log.write_text("", encoding="utf-8")
        self.assertEqual(
            run_cmd([CHECK_SCRIPT, "--stems-test", "test_dsp.TestResampleArray"], env=base_env(HOME=str(stems_home), STEMS_LOG=str(stems_log), PATH=f"{stems_py_bin}:{self.empty_bin}")).returncode,
            0,
        )
        self.assertEqual(stems_log.read_text(encoding="utf-8").strip(), "venv|stems|-v test_dsp.TestResampleArray")

        stems_log.write_text("", encoding="utf-8")
        self.assertEqual(
            run_cmd([CHECK_SCRIPT, "--stems-test"], env=base_env(HOME=str(self.no_venv_home), STEMS_LOG=str(stems_log), PATH=f"{stems_py_bin}:{self.empty_bin}")).returncode,
            0,
        )
        self.assertEqual(stems_log.read_text(encoding="utf-8").strip(), "sys|stems|discover -s stems -p test_*.py -v")

        miss_py = run_cmd([CHECK_SCRIPT, "--stems-test"], env=base_env(HOME=str(self.no_venv_home), PATH=str(self.empty_bin)))
        self.assertNotEqual(miss_py.returncode, 0)
        self.assertIn("python3", miss_py.stderr)

        # Default scripts/check stems discovery & CI/local degradation
        check_repo = self._make_stub_check_repo("check-stems-run")
        common_env = base_env(
            "CI",
            "WAYLAND_DISPLAY",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            DISPLAY=":0",
            STEMS_LOG=str(stems_log),
        )

        stems_log.write_text("", encoding="utf-8")
        self.assertEqual(
            run_cmd([check_repo / "scripts/check"], env={**common_env, "HOME": str(stems_home), "PATH": f"{self.cargo_stub_bin}:{stems_py_bin}:{self.empty_bin}"}).returncode,
            0,
        )
        self.assertEqual(stems_log.read_text(encoding="utf-8").strip(), "venv|stems|discover -s stems -p test_*.py -v")

        stems_log.write_text("", encoding="utf-8")
        self.assertEqual(
            run_cmd([check_repo / "scripts/check"], env={**common_env, "HOME": str(self.no_venv_home), "PATH": f"{self.cargo_stub_bin}:{stems_py_bin}:{self.empty_bin}"}).returncode,
            0,
        )
        self.assertEqual(stems_log.read_text(encoding="utf-8").strip(), "sys|stems|discover -s stems -p test_*.py -v")

        fail_disc = run_cmd(
            [check_repo / "scripts/check"],
            env={**common_env, "HOME": str(stems_home), "STEMS_FAIL_DISCOVER": "1", "PATH": f"{self.cargo_stub_bin}:{stems_py_bin}:{self.empty_bin}"},
        )
        self.assertNotEqual(fail_disc.returncode, 0)
        self.assertIn("FAILED (failures=1)", fail_disc.stderr + fail_disc.stdout)
        self.assertIn("sample_stems_failure", fail_disc.stderr + fail_disc.stdout)

        # Missing audio deps
        missing_deps_bin = self.tmpdir / "stems-missing-deps-bin"
        write_file(
            missing_deps_bin / "python3",
            """#!/usr/bin/env bash
if [[ "${1:-}" == "-c" && $# -eq 2 ]]; then
  printf 'scipy, soundfile\\n'
  exit 1
fi
if [[ "${1:-}" == "-c" && $# -gt 2 ]]; then
  shift 2
fi
printf 'sys|%s|%s\\n' "${PYTHONPATH:-}" "$*" >>"$STEMS_LOG"
if [[ "${STEMS_FAIL_STDLIB:-0}" == "1" ]]; then
  printf 'FAILED (failures=1)\\nsample_stdlib_failure\\n' >&2
  exit 1
fi
exit 0
""",
            executable=True,
        )
        cargo_log = self.tmpdir / "stems-cargo.log"
        cargo_log.write_text("", encoding="utf-8")
        stems_log.write_text("", encoding="utf-8")
        local_warn = run_cmd(
            [check_repo / "scripts/check"],
            env={**common_env, "HOME": str(self.no_venv_home), "CARGO_LOG": str(cargo_log), "PATH": f"{self.cargo_stub_bin}:{missing_deps_bin}:{self.empty_bin}"},
        )
        self.assertEqual(local_warn.returncode, 0, local_warn.stdout + local_warn.stderr)
        self.assertIn("warning:", local_warn.stdout + local_warn.stderr)
        self.assertIn("scipy, soundfile", local_warn.stdout + local_warn.stderr)
        self.assertEqual(stems_log.read_text(encoding="utf-8").strip(), "sys|stems|-v test_separate_song")
        self.assertIn("test --locked -q", cargo_log.read_text(encoding="utf-8"))

        stdlib_fail = run_cmd(
            [check_repo / "scripts/check"],
            env={**common_env, "HOME": str(self.no_venv_home), "STEMS_FAIL_STDLIB": "1", "PATH": f"{self.cargo_stub_bin}:{missing_deps_bin}:{self.empty_bin}"},
        )
        self.assertNotEqual(stdlib_fail.returncode, 0)
        self.assertIn("sample_stdlib_failure", stdlib_fail.stderr + stdlib_fail.stdout)

        local_no_py = run_cmd(
            [check_repo / "scripts/check"],
            env={**common_env, "HOME": str(self.no_venv_home), "PATH": f"{self.cargo_stub_bin}:{self.empty_bin}"},
        )
        self.assertEqual(local_no_py.returncode, 0, local_no_py.stdout + local_no_py.stderr)
        self.assertIn("warning:", local_no_py.stdout + local_no_py.stderr)
        self.assertIn("python3", local_no_py.stdout + local_no_py.stderr)

        # CI=true fails fast
        stems_log.write_text("", encoding="utf-8")
        ci_miss_deps = run_cmd(
            [check_repo / "scripts/check"],
            env={**common_env, "CI": "true", "HOME": str(self.no_venv_home), "PATH": f"{self.cargo_stub_bin}:{missing_deps_bin}:{self.empty_bin}"},
        )
        self.assertNotEqual(ci_miss_deps.returncode, 0)
        for needle in ("CI", "scipy, soundfile", "numpy"):
            self.assertIn(needle, ci_miss_deps.stderr + ci_miss_deps.stdout)
        self.assertEqual(stems_log.read_text(encoding="utf-8"), "")

        real_py = shutil.which("python3")
        self.assertIsNotNone(real_py)
        real_py_bin = self.tmpdir / "real-py-bin"
        block_deps_dir = self.tmpdir / "block-deps"
        write_file(real_py_bin / "python3", '#!/usr/bin/env bash\nexec "$REAL_PY" "$@"\n', executable=True)
        for mod in ("numpy", "scipy", "soundfile"):
            write_file(block_deps_dir / f"{mod}.py", 'raise ImportError("blocked")\n')

        ci_real = run_cmd(
            [check_repo / "scripts/check"],
            env={
                **common_env,
                "CI": "true",
                "HOME": str(self.no_venv_home),
                "PYTHONPATH": str(block_deps_dir),
                "REAL_PY": str(real_py),
                "PATH": f"{self.cargo_stub_bin}:{real_py_bin}:{self.empty_bin}",
            },
        )
        self.assertNotEqual(ci_real.returncode, 0)
        self.assertIn("CI", ci_real.stderr + ci_real.stdout)
        self.assertIn("numpy, scipy, soundfile", ci_real.stderr + ci_real.stdout)

        ci_no_py = run_cmd(
            [check_repo / "scripts/check"],
            env={**common_env, "CI": "true", "HOME": str(self.no_venv_home), "PATH": f"{self.cargo_stub_bin}:{self.empty_bin}"},
        )
        self.assertNotEqual(ci_no_py.returncode, 0)
        self.assertIn("python3", ci_no_py.stderr + ci_no_py.stdout)
        self.assertIn("CI", ci_no_py.stderr + ci_no_py.stdout)

    def test_stems_zero_torch_blocker(self) -> None:
        real_py = shutil.which("python3")
        self.assertIsNotNone(real_py)
        real_py_bin = self.tmpdir / "zero-torch-py-bin"
        write_file(real_py_bin / "python3", '#!/usr/bin/env bash\nexec "$REAL_PY" "$@"\n', executable=True)

        fake_deps = self.tmpdir / "zero-torch-deps"
        for mod in ("numpy", "scipy", "soundfile"):
            write_file(fake_deps / f"{mod}.py", "OK = True\n")
        write_file(fake_deps / "torch" / "__init__.py", "INSTALLED = True\n")
        write_file(fake_deps / "torch" / "nn.py", "SUBMODULE = True\n")

        check_repo = self._make_stub_check_repo("check-zero-torch-run")
        write_file(
            check_repo / "stems" / "test_unmocked_torch.py",
            """import unittest
import torch

class TestUnmockedTorch(unittest.TestCase):
    def test_import_torch(self):
        self.assertTrue(torch.INSTALLED)
""",
        )
        write_file(
            check_repo / "stems" / "test_unmocked_torch_sub.py",
            """import unittest
import torch.nn

class TestUnmockedTorchSub(unittest.TestCase):
    def test_import_torch_sub(self):
        self.assertTrue(torch.nn.SUBMODULE)
""",
        )
        write_file(
            check_repo / "stems" / "test_safe_torch.py",
            """import sys
import types
import unittest
from unittest import mock

class TestSafeTorch(unittest.TestCase):
    def test_torch_import_raises_module_not_found(self):
        with self.assertRaises(ModuleNotFoundError):
            import torch  # noqa: F401
        with self.assertRaises(ModuleNotFoundError):
            import torch.nn  # noqa: F401

    def test_mocked_torch_in_sys_modules_works(self):
        fake = types.SimpleNamespace(marker="mocked")
        with mock.patch.dict(sys.modules, {"torch": fake}):
            import torch
            self.assertEqual(torch.marker, "mocked")

    def test_scipy_style_sys_modules_check_does_not_crash(self):
        # scipy's array_api_compat inspects sys.modules["torch"] and breaks if None is stored there.
        if "torch" in sys.modules:
            self.assertIsNotNone(sys.modules["torch"])
        mod = sys.modules.get("torch")
        self.assertIsNone(mod)
""",
        )

        env = base_env(
            "CI",
            "WAYLAND_DISPLAY",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            HOME=str(self.no_venv_home),
            DISPLAY=":0",
            REAL_PY=str(real_py),
            PYTHONPATH=str(fake_deps),
            PATH=f"{self.cargo_stub_bin}:{real_py_bin}:{self.empty_bin}",
        )

        # --stems-test blocks import torch and import torch.nn
        for target in ("test_unmocked_torch", "test_unmocked_torch_sub"):
            with self.subTest(mode="--stems-test", target=target):
                proc = run_cmd([check_repo / "scripts/check", "--stems-test", target], env=env)
                self.assertNotEqual(proc.returncode, 0, proc.stdout + proc.stderr)
                self.assertIn("ModuleNotFoundError", proc.stdout + proc.stderr)

        # --stems-test passes when torch is caught, mocked, or inspected via sys.modules.get
        safe_proc = run_cmd([check_repo / "scripts/check", "--stems-test", "test_safe_torch"], env=env)
        self.assertEqual(safe_proc.returncode, 0, safe_proc.stdout + safe_proc.stderr)

        # Full default scripts/check run also blocks unmocked torch imports
        full_fail = run_cmd([check_repo / "scripts/check"], env=env)
        self.assertNotEqual(full_fail.returncode, 0, full_fail.stdout + full_fail.stderr)
        self.assertIn("ModuleNotFoundError", full_fail.stdout + full_fail.stderr)

        # Removing unmocked torch tests lets full default scripts/check pass with safe test
        (check_repo / "stems" / "test_unmocked_torch.py").unlink()
        (check_repo / "stems" / "test_unmocked_torch_sub.py").unlink()
        full_ok = run_cmd([check_repo / "scripts/check"], env=env)
        self.assertEqual(full_ok.returncode, 0, full_ok.stdout + full_ok.stderr)

    def test_pre_commit_hook(self) -> None:
        precommit_src = REPO_ROOT / ".githooks/pre-commit"
        self.assertTrue(os.access(precommit_src, os.X_OK), ".githooks/pre-commit must be executable")

        repo = self.tmpdir / "precommit-repo"
        (repo / ".githooks").mkdir(parents=True)
        (repo / "scripts").mkdir(parents=True)
        (repo / "src/ui").mkdir(parents=True)
        shutil.copy2(precommit_src, repo / ".githooks/pre-commit")
        log = self.tmpdir / "precommit.log"
        write_file(
            repo / "scripts/check-guardrails",
            """#!/usr/bin/env bash
echo "ran" >>"$PRECOMMIT_LOG"
if [[ "${FAIL_GUARDRAILS:-0}" == "1" ]]; then
  echo "guardrail violation" >&2
  exit 1
fi
exit 0
""",
            executable=True,
        )
        run_cmd(["git", "-C", repo, "init", "-q"])
        run_cmd(["git", "-C", repo, "config", "user.email", "test@example.com"])
        run_cmd(["git", "-C", repo, "config", "user.name", "Test"])

        # Unrelated file -> skip
        log.write_text("", encoding="utf-8")
        write_file(repo / "README.md", "hello\n")
        run_cmd(["git", "-C", repo, "add", "README.md"])
        proc = run_cmd([repo / ".githooks/pre-commit"], cwd=repo, env=base_env(PRECOMMIT_LOG=str(log), FAIL_GUARDRAILS="1"))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(log.read_text(encoding="utf-8"), "")

        # GLOSSARY.md -> pass
        run_cmd(["git", "-C", repo, "reset", "-q"])
        log.write_text("", encoding="utf-8")
        write_file(repo / "GLOSSARY.md", "# Glossary\n")
        run_cmd(["git", "-C", repo, "add", "GLOSSARY.md"])
        proc = run_cmd([repo / ".githooks/pre-commit"], cwd=repo, env=base_env(PRECOMMIT_LOG=str(log)))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(log.read_text(encoding="utf-8").strip(), "ran")

        # GLOSSARY.md -> abort on failure
        log.write_text("", encoding="utf-8")
        proc = run_cmd([repo / ".githooks/pre-commit"], cwd=repo, env=base_env(PRECOMMIT_LOG=str(log), FAIL_GUARDRAILS="1"))
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("guardrail violation", proc.stderr)
        self.assertEqual(log.read_text(encoding="utf-8").strip(), "ran")

        # src/ui/ -> trigger and abort on failure
        run_cmd(["git", "-C", repo, "reset", "-q"])
        log.write_text("", encoding="utf-8")
        write_file(repo / "src/ui/view.rs", "pub fn ui() {}\n")
        run_cmd(["git", "-C", repo, "add", "src/ui/view.rs"])
        proc = run_cmd([repo / ".githooks/pre-commit"], cwd=repo, env=base_env(PRECOMMIT_LOG=str(log), FAIL_GUARDRAILS="1"))
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("guardrail violation", proc.stderr)
        self.assertEqual(log.read_text(encoding="utf-8").strip(), "ran")

    def test_fast_check_mode_order_and_failures(self) -> None:
        fast_repo = self.tmpdir / "check-fast-run"
        (fast_repo / "scripts").mkdir(parents=True)
        shutil.copy2(CHECK_SCRIPT, fast_repo / "scripts/check")
        shutil.copy2(CARGO_ENV_SCRIPT, fast_repo / "scripts/cargo-env.sh")
        (fast_repo / "scripts/check").chmod(0o755)
        write_file(
            fast_repo / "scripts/check-guardrails",
            """#!/usr/bin/env bash
[[ -n "${FAST_LOG:-}" ]] && printf 'guardrails\\n' >>"$FAST_LOG"
if [[ "${FAIL_GUARDRAILS:-0}" == "1" ]]; then
  echo "guardrail failure diagnostic" >&2
  exit 1
fi
exit 0
""",
            executable=True,
        )
        write_file(
            fast_repo / "scripts/test-guardrails",
            '#!/usr/bin/env bash\n[[ -n "${FAST_LOG:-}" ]] && printf \'test-guardrails\\n\' >>"$FAST_LOG"\nexit 0\n',
            executable=True,
        )
        fast_bin = self.tmpdir / "fast-stub-bin"
        write_file(
            fast_bin / "cargo",
            """#!/usr/bin/env bash
[[ -n "${FAST_LOG:-}" ]] && printf 'cargo %s\\n' "$*" >>"$FAST_LOG"
if [[ "${FAIL_FMT:-0}" == "1" && "${1:-}" == "fmt" ]]; then
  echo "fmt failure diagnostic" >&2
  exit 1
fi
if [[ "${FAIL_CLIPPY:-0}" == "1" && "${1:-}" == "clippy" ]]; then
  echo "clippy failure diagnostic" >&2
  exit 101
fi
exit 0
""",
            executable=True,
        )
        write_file(fast_bin / "shellcheck", '#!/usr/bin/env bash\n[[ -n "${FAST_LOG:-}" ]] && printf \'shellcheck\\n\' >>"$FAST_LOG"\nexit 0\n', executable=True)
        write_file(fast_bin / "actionlint", '#!/usr/bin/env bash\n[[ -n "${FAST_LOG:-}" ]] && printf \'actionlint\\n\' >>"$FAST_LOG"\nexit 0\n', executable=True)
        write_file(fast_bin / "python3", '#!/usr/bin/env bash\n[[ -n "${FAST_LOG:-}" ]] && printf \'python3\\n\' >>"$FAST_LOG"\nexit 0\n', executable=True)

        fast_log = self.tmpdir / "fast-order.log"
        env = base_env(
            "CI",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            HOME=str(self.no_venv_home),
            FAST_LOG=str(fast_log),
            PATH=f"{fast_bin}:{self.empty_bin}",
        )

        fast_log.write_text("", encoding="utf-8")
        proc = run_cmd([fast_repo / "scripts/check", "--fast"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(
            fast_log.read_text(encoding="utf-8").splitlines(),
            [
                "cargo fmt --check",
                "guardrails",
                "cargo clippy --locked --workspace --all-targets -- -D warnings",
            ],
        )

        for flag, needle in (
            ("FAIL_FMT", "fmt failure diagnostic"),
            ("FAIL_GUARDRAILS", "guardrail failure diagnostic"),
            ("FAIL_CLIPPY", "clippy failure diagnostic"),
        ):
            with self.subTest(flag=flag):
                fast_log.write_text("", encoding="utf-8")
                fail = run_cmd([fast_repo / "scripts/check", "--fast"], env={**env, flag: "1"})
                self.assertNotEqual(fail.returncode, 0)
                self.assertIn(needle, fail.stderr + fail.stdout)

    def _pre_push_env(self, name: str) -> tuple[pathlib.Path, dict[str, str]]:
        py_ok_bin = self.tmpdir / f"{name}-py-ok-bin"
        write_file(py_ok_bin / "python3", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        for tool in ("git", "mktemp", "cp", "mv", "rm"):
            tool_path = shutil.which(tool)
            self.assertIsNotNone(tool_path, f"{tool} must be available for harness tests")
            (py_ok_bin / tool).symlink_to(tool_path)
        cargo_log = self.tmpdir / f"{name}-cargo.log"
        cargo_log.write_text("", encoding="utf-8")
        env = base_env(
            "CI",
            "WAYLAND_DISPLAY",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            HOME=str(self.no_venv_home),
            DISPLAY=":0",
            CARGO_LOG=str(cargo_log),
            PATH=f"{self.cargo_stub_bin}:{py_ok_bin}:{self.empty_bin}",
        )
        return cargo_log, env

    def _init_pre_push_repo(self, name: str) -> tuple[pathlib.Path, pathlib.Path, dict[str, str]]:
        repo = self.tmpdir / name
        (repo / "scripts").mkdir(parents=True)
        (repo / ".githooks").mkdir(parents=True)
        shutil.copy2(CHECK_SCRIPT, repo / "scripts/check")
        shutil.copy2(CARGO_ENV_SCRIPT, repo / "scripts/cargo-env.sh")
        shutil.copy2(REPO_ROOT / ".githooks/pre-push", repo / ".githooks/pre-push")
        (repo / "scripts/check").chmod(0o755)
        (repo / ".githooks/pre-push").chmod(0o755)
        write_file(repo / "scripts/check-guardrails", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(repo / "scripts/test-guardrails", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(repo / "README.md", "initial\n")

        run_cmd(["git", "-C", repo, "init", "-q", "-b", "main"])
        run_cmd(["git", "-C", repo, "config", "user.email", "test@example.com"])
        run_cmd(["git", "-C", repo, "config", "user.name", "Test"])
        run_cmd(["git", "-C", repo, "add", "."])
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "init"])

        cargo_log, env = self._pre_push_env(name)
        return repo, cargo_log, env

    def _cache_path(self, repo: pathlib.Path) -> pathlib.Path:
        raw = run_cmd(["git", "-C", repo, "rev-parse", "--git-common-dir"]).stdout.strip()
        p = pathlib.Path(raw)
        common_dir = p if p.is_absolute() else repo / p
        return common_dir / "maple-verified-trees"

    def _rev(self, repo: pathlib.Path, spec: str) -> str:
        return run_cmd(["git", "-C", repo, "rev-parse", spec]).stdout.strip()

    def test_pre_push_verified_tree_cache_shared_and_pre_commit(self) -> None:
        pre_push_src = REPO_ROOT / ".githooks/pre-push"
        self.assertTrue(os.access(pre_push_src, os.X_OK), ".githooks/pre-push must be executable")

        repo, cargo_log, env = self._init_pre_push_repo("prepush-cache")
        cache = self._cache_path(repo)
        head_a = self._rev(repo, "HEAD")
        tree_a = self._rev(repo, "HEAD^{tree}")

        # 1. Partial modes must NOT write the shared cache.
        for args in (
            ["--check"],
            ["--fast"],
            ["--test", "foo"],
            ["--stems-test"],
            ["--shellcheck"],
            ["--actionlint"],
            ["--ruff"],
        ):
            with self.subTest(partial_args=args):
                proc = run_cmd([repo / "scripts/check", *args], env=env)
                self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
                self.assertFalse(cache.exists(), f"{args} must not write verified-tree cache")

        # 2. Full clean check writes the tree OID into the shared cache.
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd([repo / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("test --locked -q --workspace", cargo_log.read_text(encoding="utf-8").splitlines())
        self.assertTrue(cache.exists(), "full clean check must write verified-tree cache")
        self.assertEqual(cache.read_text(encoding="utf-8").splitlines(), [tree_a])

        # 3. Full --fix-fmt check also records the verified tree OID.
        write_file(repo / "README.md", "fix-fmt\n")
        run_cmd(["git", "-C", repo, "add", "README.md"])
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "fix-fmt"])
        head_fmt = self._rev(repo, "HEAD")
        tree_fmt = self._rev(repo, "HEAD^{tree}")
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd([repo / "scripts/check", "--fix-fmt"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("fmt", cargo_log.read_text(encoding="utf-8").splitlines())
        self.assertEqual(cache.read_text(encoding="utf-8").splitlines(), [tree_a, tree_fmt])

        # 4. Pre-push of matching verified clean ref skips running scripts/check.
        cargo_log.write_text("", encoding="utf-8")
        push_fmt = f"refs/heads/main {head_fmt} refs/heads/main {head_a}\n"
        proc = run_cmd([repo / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=repo, env=env, input=push_fmt)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8"), "")

        # 5. Pre-push with empty stdin checks HEAD^{tree} and skips when cached.
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd([repo / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=repo, env=env, input="")
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8"), "")

        # 6. Multi-ref push containing a delete ref (all-zero local SHA) alongside verified ref still skips.
        cargo_log.write_text("", encoding="utf-8")
        multi_delete = (
            f"refs/heads/main {head_fmt} refs/heads/main {head_a}\n"
            f"(delete) {'0' * 40} refs/heads/old {head_a}\n"
        )
        proc = run_cmd([repo / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=repo, env=env, input=multi_delete)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8"), "")

        # 7. Dirty working tree at push time forces pre-push to run full check even when HEAD^{tree} is cached.
        write_file(repo / "README.md", "dirty-at-push\n")
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd([repo / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=repo, env=env, input=push_fmt)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("test --locked -q --workspace", cargo_log.read_text(encoding="utf-8").splitlines())

        # 8. Linked worktree shares cache and skips without re-running.
        linked = self.tmpdir / "prepush-cache-linked"
        run_cmd(["git", "-C", repo, "worktree", "add", "-q", "-b", "sibling", linked, head_fmt])
        linked_cache = self._cache_path(linked)
        self.assertEqual(cache.resolve(), linked_cache.resolve())

        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd([linked / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=linked, env=env, input=push_fmt)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8"), "")

        # 9. Mixed verified + unverified multi-ref push runs full check; legacy maple-verified-tree is ignored.
        write_file(repo / "README.md", "unverified\n")
        run_cmd(["git", "-C", repo, "add", "README.md"])
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "unverified"])
        head_unv = self._rev(repo, "HEAD")
        tree_unv = self._rev(repo, "HEAD^{tree}")
        legacy_stamp_raw = run_cmd(["git", "-C", repo, "rev-parse", "--git-path", "maple-verified-tree"]).stdout.strip()
        legacy_stamp = pathlib.Path(legacy_stamp_raw) if pathlib.Path(legacy_stamp_raw).is_absolute() else repo / legacy_stamp_raw
        write_file(legacy_stamp, f"{tree_unv}\n")

        cargo_log.write_text("", encoding="utf-8")
        mixed_push = (
            f"refs/heads/main {head_fmt} refs/heads/main {head_a}\n"
            f"refs/heads/other {head_unv} refs/heads/other {'0' * 40}\n"
        )
        proc = run_cmd([repo / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=repo, env=env, input=mixed_push)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("test --locked -q --workspace", cargo_log.read_text(encoding="utf-8").splitlines())
        self.assertIn(tree_unv, cache.read_text(encoding="utf-8").splitlines())

        # 10. Delete-only push skips full check even on a dirty working tree with no cache file.
        write_file(repo / "README.md", "dirty-on-delete-push\n")
        cache.unlink()
        cargo_log.write_text("", encoding="utf-8")
        delete_only = f"(delete) {'0' * 40} refs/heads/old {head_a}\n"
        proc = run_cmd([repo / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=repo, env=env, input=delete_only)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8"), "")

    def test_dirty_tree_pre_commit_oid_and_partial_staging(self) -> None:
        repo, cargo_log, env = self._init_pre_push_repo("prepush-dirty-oid")
        cache = self._cache_path(repo)
        head_init = self._rev(repo, "HEAD")
        tree_init = self._rev(repo, "HEAD^{tree}")

        # Prepare staged, unstaged, and untracked changes.
        write_file(repo / "staged.txt", "staged content\n")
        run_cmd(["git", "-C", repo, "add", "staged.txt"])
        write_file(repo / "README.md", "unstaged edit\n")
        write_file(repo / "untracked.txt", "untracked content\n")

        staged_before = run_cmd(["git", "-C", repo, "diff", "--cached"]).stdout
        status_before = run_cmd(["git", "-C", repo, "status", "--porcelain"]).stdout

        isolated_tmp = self.tmpdir / "dirty-check-tmp"
        isolated_tmp.mkdir()
        proc = run_cmd([repo / "scripts/check"], env={**env, "TMPDIR": str(isolated_tmp)})
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

        # Live index and working tree remain untouched, and no temp files are left behind.
        self.assertEqual(run_cmd(["git", "-C", repo, "diff", "--cached"]).stdout, staged_before)
        self.assertEqual(run_cmd(["git", "-C", repo, "status", "--porcelain"]).stdout, status_before)
        self.assertEqual(list(isolated_tmp.iterdir()), [], "temp index directory must be cleaned up")
        self.assertEqual(
            [p.name for p in cache.parent.iterdir() if p.name.startswith("maple-verified-trees.")],
            [],
            "temp cache files must be cleaned up",
        )

        recorded = cache.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(recorded), 1)
        self.assertNotEqual(recorded[0], tree_init)

        # Stage only a subset (partial staging) -> commit tree misses cache and runs full check.
        # Save the full working tree content, commit only staged.txt first.
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "partial"])
        head_partial = self._rev(repo, "HEAD")
        tree_partial = self._rev(repo, "HEAD^{tree}")
        self.assertNotEqual(tree_partial, recorded[0])

        # Verify in a clean linked worktree pointing at head_partial that pre-push runs full check.
        partial_wt = self.tmpdir / "prepush-partial-wt"
        run_cmd(["git", "-C", repo, "worktree", "add", "-q", "-b", "partial", partial_wt, head_partial])
        cargo_log.write_text("", encoding="utf-8")
        push_partial = f"refs/heads/partial {head_partial} refs/heads/partial {head_init}\n"
        proc = run_cmd([partial_wt / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=partial_wt, env=env, input=push_partial)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("test --locked -q --workspace", cargo_log.read_text(encoding="utf-8").splitlines())

        # Now stage and commit the remaining files from the tested dirty working tree -> matches pre-commit OID and skips!
        run_cmd(["git", "-C", repo, "add", "-A"])
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "full"])
        head_full = self._rev(repo, "HEAD")
        tree_full = self._rev(repo, "HEAD^{tree}")
        self.assertEqual(tree_full, recorded[0])

        cargo_log.write_text("", encoding="utf-8")
        push_full = f"refs/heads/main {head_full} refs/heads/main {head_partial}\n"
        proc = run_cmd([repo / ".githooks/pre-push", "origin", "https://example.invalid/repo.git"], cwd=repo, env=env, input=push_full)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8"), "")

    def test_verified_tree_cache_dedup_and_bound(self) -> None:
        repo, _cargo_log, env = self._init_pre_push_repo("prepush-cache-bound")
        cache = self._cache_path(repo)

        # Seed 64 distinct fake OIDs, verify deduplication moves existing entry to newest and stays bounded at 64.
        seeded = [f"{i:040x}" for i in range(1, 65)]
        write_file(cache, "\n".join(seeded) + "\n")

        # Run full check on clean repo -> adds tree_a, drops oldest (000...001), stays at 64.
        tree_a = self._rev(repo, "HEAD^{tree}")
        proc = run_cmd([repo / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        lines = cache.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(lines), 64)
        self.assertNotIn(seeded[0], lines)
        self.assertEqual(lines[0], seeded[1])
        self.assertEqual(lines[-1], tree_a)

        # New commit pushes tree_b onto cache; re-running on tree_a moves tree_a to newest without duplicating.
        head_a = self._rev(repo, "HEAD")
        write_file(repo / "README.md", "b\n")
        run_cmd(["git", "-C", repo, "add", "README.md"])
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "b"])
        tree_b = self._rev(repo, "HEAD^{tree}")
        proc = run_cmd([repo / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        lines = cache.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(lines), 64)
        self.assertEqual(lines[-2:], [tree_a, tree_b])

        run_cmd(["git", "-C", repo, "checkout", "-q", head_a])
        proc = run_cmd([repo / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        lines = cache.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(lines), 64)
        self.assertEqual(lines.count(tree_a), 1)
        self.assertEqual(lines[-2:], [tree_b, tree_a])

    def test_verified_tree_cache_unborn_and_non_git_degrade_cleanly(self) -> None:
        # 1. Empty unborn branch (exclude scripts/ so status is empty) degrades cleanly without creating cache.
        repo = self.tmpdir / "prepush-unborn"
        (repo / "scripts").mkdir(parents=True)
        shutil.copy2(CHECK_SCRIPT, repo / "scripts/check")
        shutil.copy2(CARGO_ENV_SCRIPT, repo / "scripts/cargo-env.sh")
        (repo / "scripts/check").chmod(0o755)
        write_file(repo / "scripts/check-guardrails", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        write_file(repo / "scripts/test-guardrails", "#!/usr/bin/env bash\nexit 0\n", executable=True)
        run_cmd(["git", "-C", repo, "init", "-q", "-b", "main"])
        run_cmd(["git", "-C", repo, "config", "user.email", "test@example.com"])
        run_cmd(["git", "-C", repo, "config", "user.name", "Test"])
        write_file(repo / ".git/info/exclude", "scripts/\n")

        _cargo_log, env = self._pre_push_env("unborn")
        proc = run_cmd([repo / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        cache = self._cache_path(repo)
        self.assertFalse(cache.exists(), "empty unborn branch must not fail or write cache")

        # 2. Unborn branch with untracked file records that file's exact tree OID cleanly.
        write_file(repo / "hello.txt", "hi\n")
        proc = run_cmd([repo / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertTrue(cache.exists())
        run_cmd(["git", "-C", repo, "add", "hello.txt"])
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "first"])
        self.assertEqual(cache.read_text(encoding="utf-8").splitlines(), [self._rev(repo, "HEAD^{tree}")])

        # 3. Non-Git directory degrades cleanly without failing.
        non_git = self._make_stub_check_repo("check-non-git")
        proc = run_cmd([non_git / "scripts/check"], env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

    def test_test_guardrails_filter_args(self) -> None:
        script = REPO_ROOT / "scripts/test-guardrails"

        # Short module name auto-prefixed with guardrails.
        proc = run_cmd([script, "test_repo_checks.TestRepoChecks.test_list_pure_domain_modules_is_deterministic"])
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("Ran 1 test", proc.stderr)

        # Fully qualified guardrails.* name works directly.
        proc = run_cmd([script, "guardrails.test_repo_checks.TestRepoChecks.test_list_pure_domain_modules_is_deterministic"])
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("Ran 1 test", proc.stderr)

        # -k flag passes through to unittest discover.
        proc = run_cmd([script, "-k", "test_list_pure_domain_modules_is_deterministic"])
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("Ran 1 test", proc.stderr)

        # Bare substring filter auto-routes to unittest discover -k.
        proc = run_cmd([script, "list_pure_domain_modules_is_deterministic"])
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("Ran 1 test", proc.stderr)

    def test_check_help_flag(self) -> None:
        for flag in ("-h", "--help"):
            with self.subTest(flag=flag):
                proc = run_cmd([CHECK_SCRIPT, flag], env=base_env("DISPLAY", "WAYLAND_DISPLAY", PATH=str(self.empty_bin)))
                self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
                for needle in ("--check", "--fast", "--test", "--fix-fmt", "--stems-test", "maple-core", "MAPLE_USE_CARGO_TEST"):
                    self.assertIn(needle, proc.stdout)

    def test_ruff_flag_and_missing_behavior(self) -> None:
        ruff_log = self.tmpdir / "ruff.log"
        ruff_bin = self.tmpdir / "ruff-stub"
        ruff_stub = ruff_bin / "ruff"
        write_file(
            ruff_stub,
            f"""#!/usr/bin/env bash
printf '%s\\n' "$*" >> {shlex.quote(str(ruff_log))}
exit 0
""",
            executable=True,
        )
        # 1. --ruff invokes ruff with scripts/guardrails stems.
        ruff_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--ruff"],
            env=base_env("CI", PATH=f"{ruff_bin}:{self.empty_bin}"),
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        logged = ruff_log.read_text(encoding="utf-8").strip()
        self.assertIn("check", logged)
        self.assertIn("scripts/guardrails", logged)
        self.assertIn("stems", logged)

        # 2. Missing ruff warns locally and exits 0.
        proc = run_cmd(
            [CHECK_SCRIPT, "--ruff"],
            env=base_env("CI", PATH=str(self.empty_bin)),
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("warning: ruff not installed", proc.stderr)

        # 3. Missing ruff fails in CI.
        proc = run_cmd(
            [CHECK_SCRIPT, "--ruff"],
            env=base_env(CI="true", PATH=str(self.empty_bin)),
        )
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("error: ruff is required in CI", proc.stderr)

    def test_check_rejects_new_untracked_files_created_by_tests(self) -> None:
        repo = self._make_stub_check_repo("check-untracked-leak")
        run_cmd(["git", "-C", repo, "init", "-q"])
        run_cmd(["git", "-C", repo, "config", "user.email", "test@example.com"])
        run_cmd(["git", "-C", repo, "config", "user.name", "Test User"])
        run_cmd(["git", "-C", repo, "add", "-A"])
        run_cmd(["git", "-C", repo, "commit", "-q", "-m", "init"])

        leak_bin = self.tmpdir / "leak-cargo-bin"
        write_file(
            leak_bin / "cargo",
            """#!/usr/bin/env bash
if [[ "${1:-}" == "test" ]]; then
  printf 'encoded' > pipe:1
fi
exit 0
""",
            executable=True,
        )
        _cargo_log, base_pre_push_env = self._pre_push_env("leak")
        cache = self._cache_path(repo)
        env = {**base_pre_push_env, "PATH": f"{leak_bin}:{base_pre_push_env['PATH']}"}

        # 1. New untracked file created during tests fails check and skips verified-tree cache.
        proc = run_cmd([repo / "scripts/check"], env=env)
        self.assertNotEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("pipe:1", proc.stderr)
        self.assertFalse(cache.exists(), "leaked untracked file must not populate verified-tree cache")

        # 2. Pre-existing untracked files present before check starts are tolerated.
        (repo / "pipe:1").unlink()
        write_file(repo / "preexisting.txt", "before\n")
        proc_ok = run_cmd([repo / "scripts/check"], env=base_pre_push_env)
        self.assertEqual(proc_ok.returncode, 0, proc_ok.stdout + proc_ok.stderr)
        self.assertTrue(cache.exists())

    def test_workspace_default_injection_and_headless_core_selection(self) -> None:
        cargo_log = self.tmpdir / "ws-cargo.log"
        xvfb_log = self.tmpdir / "ws-xvfb.log"
        xvfb_bin = self.tmpdir / "ws-xvfb-bin"
        write_file(
            xvfb_bin / "xvfb-run",
            '#!/usr/bin/env bash\nprintf \'%s\\n\' "$*" >>"$XVFB_LOG"\nexit 0\n',
            executable=True,
        )
        nextest_bin = self.tmpdir / "ws-nextest-bin"
        write_file(nextest_bin / "cargo-nextest", "#!/usr/bin/env bash\nexit 0\n", executable=True)

        headless_env = base_env(
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "MAPLE_USE_CARGO_TEST",
            CARGO_LOG=str(cargo_log),
            PATH=f"{self.cargo_stub_bin}:{self.empty_bin}",
        )
        xvfb_env = base_env(
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "MAPLE_USE_CARGO_TEST",
            CARGO_LOG=str(cargo_log),
            XVFB_LOG=str(xvfb_log),
            PATH=f"{xvfb_bin}:{self.cargo_stub_bin}:{self.empty_bin}",
        )

        # 1. Headless maple-core selector forms skip xvfb-run and succeed with no display / no xvfb-run.
        for args, expected in (
            (["--test", "-p", "maple-core"], "test --locked -p maple-core"),
            (["--test", "-p", "maple-core", "my_filter"], "test --locked -p maple-core my_filter"),
            (["--test", "-pmaple-core"], "test --locked -pmaple-core"),
            (["--test", "--package", "maple-core"], "test --locked --package maple-core"),
            (["--test", "--package=maple-core"], "test --locked --package=maple-core"),
        ):
            with self.subTest(headless_args=args):
                cargo_log.write_text("", encoding="utf-8")
                proc = run_cmd([CHECK_SCRIPT, *args], env=headless_env)
                self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
                self.assertEqual(cargo_log.read_text(encoding="utf-8").strip(), expected)

        # 2. Headless maple-core with cargo-nextest also skips xvfb-run.
        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [CHECK_SCRIPT, "--test", "-p", "maple-core", "my_filter"],
            env={**headless_env, "PATH": f"{self.cargo_stub_bin}:{nextest_bin}:{self.empty_bin}"},
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(
            cargo_log.read_text(encoding="utf-8").strip(),
            "nextest run --locked --show-progress none -p maple-core my_filter",
        )

        # 3. Full-workspace, -p maple, mixed, and post-'--' selectors retain xvfb-run.
        for args, expected in (
            (["--test"], "-a cargo test --locked --workspace"),
            (["--test", "my_filter"], "-a cargo test --locked --workspace my_filter"),
            (["--test", "-p", "maple"], "-a cargo test --locked -p maple"),
            (["--test", "-pmaple"], "-a cargo test --locked -pmaple"),
            (["--test", "--package", "maple"], "-a cargo test --locked --package maple"),
            (["--test", "--package=maple"], "-a cargo test --locked --package=maple"),
            (["--test", "-p", "maple-core", "-p", "maple"], "-a cargo test --locked -p maple-core -p maple"),
            (["--test", "my_filter", "--", "-p", "maple-core"], "-a cargo test --locked --workspace my_filter -- -p maple-core"),
        ):
            with self.subTest(xvfb_args=args):
                xvfb_log.write_text("", encoding="utf-8")
                proc = run_cmd([CHECK_SCRIPT, *args], env=xvfb_env)
                self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
                self.assertEqual(xvfb_log.read_text(encoding="utf-8").strip(), expected)

        # 4. Without display and without xvfb-run, -p maple fails loudly.
        proc = run_cmd([CHECK_SCRIPT, "--test", "-p", "maple"], env=headless_env)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("xvfb-run", proc.stderr)

        # 5. Default --check, --fast, and full check inject --workspace when no -p/--package is passed.
        check_repo = self._make_stub_check_repo("check-ws-default")
        py_ok_bin = self.tmpdir / "ws-py-ok-bin"
        write_file(py_ok_bin / "python3", "#!/usr/bin/env bash\nexit 0\n", executable=True)

        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd([CHECK_SCRIPT, "--check"], env=headless_env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(cargo_log.read_text(encoding="utf-8").strip(), "check --locked --workspace --all-targets")

        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd([check_repo / "scripts/check", "--fast"], env={**headless_env, "HOME": str(self.no_venv_home)})
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(
            cargo_log.read_text(encoding="utf-8").splitlines(),
            [
                "fmt --check",
                "clippy --locked --workspace --all-targets -- -D warnings",
            ],
        )

        cargo_log.write_text("", encoding="utf-8")
        proc = run_cmd(
            [check_repo / "scripts/check"],
            env=base_env(
                "CI",
                "WAYLAND_DISPLAY",
                "MAPLE_USE_CARGO_TEST",
                "RUSTC_WRAPPER",
                "CARGO_BUILD_RUSTC_WRAPPER",
                "CARGO_TARGET_DIR",
                "CARGO_BUILD_TARGET_DIR",
                HOME=str(self.no_venv_home),
                DISPLAY=":0",
                CARGO_LOG=str(cargo_log),
                PATH=f"{self.cargo_stub_bin}:{py_ok_bin}:{self.empty_bin}",
            ),
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        full_lines = cargo_log.read_text(encoding="utf-8").splitlines()
        self.assertIn("clippy --locked --workspace --all-targets -- -D warnings", full_lines)
        self.assertIn("test --locked -q --workspace", full_lines)


if __name__ == "__main__":
    unittest.main()
