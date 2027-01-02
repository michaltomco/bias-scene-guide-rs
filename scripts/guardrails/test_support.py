"""Shared fixtures and subprocess helpers for guardrail unit and harness tests."""

from __future__ import annotations

import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

from guardrails import PURE_DOMAIN_MODULES, run_all_checks

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
CHECK_GUARDRAILS = REPO_ROOT / "scripts/check-guardrails"
CHECK_SCRIPT = REPO_ROOT / "scripts/check"
CAPTURE_SCRIPT = REPO_ROOT / "scripts/capture-ui"
CARGO_ENV_SCRIPT = REPO_ROOT / "scripts/cargo-env.sh"


def write_file(path: pathlib.Path, content: str, *, executable: bool = False) -> pathlib.Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")
    if executable:
        path.chmod(0o755)
    return path


def make_valid_repo(repo_root: pathlib.Path) -> pathlib.Path:
    """Create a minimal valid repository fixture passing all guardrails."""
    (repo_root / "src").mkdir(parents=True, exist_ok=True)
    (repo_root / "docs/agents").mkdir(parents=True, exist_ok=True)
    (repo_root / "docs/adr").mkdir(parents=True, exist_ok=True)
    write_file(
        repo_root / "AGENTS.md",
        """# Agent Guide

See `docs/agents/domain.md` and `docs/adr/` and [GLOSSARY](GLOSSARY.md).
Ignore https://example.com/nope.md and `<placeholder>.md`.
""",
    )
    write_file(repo_root / "GLOSSARY.md", "")
    write_file(repo_root / "docs/agents/domain.md", "")
    for rel in PURE_DOMAIN_MODULES:
        write_file(repo_root / rel, "")
    write_file(
        repo_root / "crates/maple-core/src/practice_groove.rs",
        """//! Pure-Rust groove analysis DSP.
//! Zero `gtk4`, `libc`, or `std::process::Command` dependencies.
/// Also mentions `gtk4::Widget` and `libc::c_int` in doc comments.
// Line comment mentioning std::process::Command.
/* Block comment mentioning
   gtk4::Application and libc::open and process::Command */
pub fn ok() -> i32 {
    42
}
""",
    )
    return repo_root


def run_cmd(
    args: list[str | os.PathLike[str]],
    *,
    env: dict[str, str] | None = None,
    cwd: pathlib.Path | None = None,
    input: str | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(a) for a in args],
        env=env,
        cwd=str(cwd) if cwd is not None else None,
        input=input,
        text=True,
        capture_output=True,
        check=False,
    )


def make_minimal_bin(base_dir: pathlib.Path, tools: tuple[str, ...] = ("bash", "env", "dirname", "readlink")) -> pathlib.Path:
    bin_dir = base_dir / "empty-bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    for tool in tools:
        found = shutil.which(tool)
        if found is None:
            raise RuntimeError(f"required tool not found in PATH: {tool}")
        target = bin_dir / tool
        if not target.exists():
            target.symlink_to(found)
    return bin_dir


def base_env(*drop: str, **updates: str) -> dict[str, str]:
    env = os.environ.copy()
    env.pop("PYTHONPATH", None)
    for key in drop:
        env.pop(key, None)
    env.update(updates)
    return env


class TempRepoTestCase(unittest.TestCase):
    """Base test case providing a cleaned-up temporary directory per test class/method."""

    def setUp(self) -> None:
        self._tmpdir_obj = tempfile.TemporaryDirectory()
        self.tmpdir = pathlib.Path(self._tmpdir_obj.name)

    def tearDown(self) -> None:
        self._tmpdir_obj.cleanup()

    def make_repo(self, name: str) -> pathlib.Path:
        return make_valid_repo(self.tmpdir / name)

    def assert_checks_pass(self, repo_root: pathlib.Path) -> None:
        errors = run_all_checks(repo_root)
        self.assertEqual(errors, [], "expected zero guardrail errors, got:\n" + "\n".join(errors))

    def assert_checks_fail(self, repo_root: pathlib.Path, *needles: str) -> str:
        errors = run_all_checks(repo_root)
        self.assertTrue(errors, f"expected guardrail errors containing {needles!r}, got none")
        joined = "\n".join(errors)
        for needle in needles:
            self.assertIn(needle, joined)
        return joined
