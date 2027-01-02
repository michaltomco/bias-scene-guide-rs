"""Tests for CLI entrypoint, doc pointers, stems/ Python, and capture-surface parity."""

from __future__ import annotations

import pathlib
import unittest

from guardrails.test_support import (
    CHECK_GUARDRAILS,
    TempRepoTestCase,
    run_cmd,
    write_file,
)


class TestRepoChecks(TempRepoTestCase):
    def _write_capture_surface_fixture(
        self, repo: pathlib.Path, help_surfaces: str, match_arms: str
    ) -> None:
        write_file(
            repo / "scripts/capture-ui",
            f"""#!/usr/bin/env bash
usage() {{
  cat <<'USAGE'
Usage: ./scripts/capture-ui [OPTIONS]
  --surface, --surfaces <list>      Surface(s), repeated or comma-separated (use none/main
                                    for the default main window; {help_surfaces})
  --tabs-collapsed                  Collapse the Tabs drawer
USAGE
}}
""",
        )
        write_file(
            repo / "src/ui/run.rs",
            f"""fn run(capture: CaptureOptions) {{
    if let Some(surface) = capture.open_surface.as_deref() {{
        match surface {{
{match_arms}
            _ => {{}}
        }}
    }}
}}
""",
        )

    def test_live_repo_cli_passes(self) -> None:
        proc = run_cmd([CHECK_GUARDRAILS])
        self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
        self.assertEqual(proc.stdout + proc.stderr, "")

    def test_list_pure_domain_modules_is_deterministic(self) -> None:
        first = run_cmd([CHECK_GUARDRAILS, "--list-pure-domain-modules"])
        second = run_cmd([CHECK_GUARDRAILS, "--list-pure-domain-modules"])
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertTrue(first.stdout.strip())
        self.assertEqual(first.stdout, second.stdout)

    def test_invalid_target_root_exits_nonzero(self) -> None:
        missing = self.tmpdir / "does-not-exist"
        proc = run_cmd([CHECK_GUARDRAILS, missing])
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("target root does not exist", proc.stderr)

    def test_run_all_checks_does_not_serve_stale_cache_across_calls(self) -> None:
        repo_a = self.make_repo("cache-iso-a")
        self.assert_checks_pass(repo_a)

        # Mutate an existing file in place to introduce a violation.
        target_a = repo_a / "crates/maple-core/src/practice_groove.rs"
        original_a = target_a.read_text(encoding="utf-8")
        write_file(target_a, original_a + "\nuse gtk4::Widget;\n")
        self.assert_checks_fail(repo_a, "crates/maple-core/src/practice_groove.rs", "gtk4::")

        # Restore the file and confirm a fresh call in the same process sees the fix.
        write_file(target_a, original_a)
        self.assert_checks_pass(repo_a)

        # Run against a distinct temp repo in the same process.
        repo_b = self.make_repo("cache-iso-b")
        self.assert_checks_pass(repo_b)
        write_file(repo_b / "src/inner_allow.rs", "#![allow(clippy::too_many_arguments)]\n")
        self.assert_checks_fail(repo_b, "src/inner_allow.rs", "inner Clippy allow")

        # Re-check repo_a to confirm repo_b's results did not bleed over.
        self.assert_checks_pass(repo_a)

    def test_doc_pointers_valid_and_dead(self) -> None:
        ok_repo = self.make_repo("doc-ok")
        write_file(ok_repo / "scripts/check", "#!/usr/bin/env bash\nexit 0\n")
        (ok_repo / "scripts/guardrails").mkdir(parents=True, exist_ok=True)
        (ok_repo / "src/ui").mkdir(parents=True, exist_ok=True)
        write_file(
            ok_repo / "CODING_STANDARDS.md",
            "Use `crates/maple-core/src/prefs.rs`, `scripts/guardrails/`, and `src/ui/`.\n"
            "Ignore `src/*.rs`, `scripts/<tool>`, `crates/...`, and `src/foo bar`.\n",
        )
        write_file(
            ok_repo / "docs/agents/guide.md",
            "See `./scripts/check` and `docs/agents/guide.md#section`.\n",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("doc-bad")
        agents = bad_repo / "AGENTS.md"
        write_file(agents, agents.read_text(encoding="utf-8") + "\nSee `docs/ui-map.md` for layout.\n")
        self.assert_checks_fail(bad_repo, "docs/ui-map.md")

        bad_code_repo = self.make_repo("doc-bad-code")
        agents = bad_code_repo / "AGENTS.md"
        write_file(agents, agents.read_text(encoding="utf-8") + "\nEdit `src/theme.rs`.\n")
        write_file(
            bad_code_repo / "CODING_STANDARDS.md",
            "Check `src/audio_io.rs` for seams.\n",
        )
        write_file(
            bad_code_repo / "docs/agents/ui-design-system.md",
            "Tokens live in `src/toolbar_dropdowns.rs`.\n",
        )
        self.assert_checks_fail(
            bad_code_repo,
            "AGENTS.md: missing doc pointer 'src/theme.rs'",
            "CODING_STANDARDS.md: missing doc pointer 'src/audio_io.rs'",
            "docs/agents/ui-design-system.md: missing doc pointer 'src/toolbar_dropdowns.rs'",
        )

    def test_stems_python_syntax_and_zero_torch(self) -> None:
        ok_repo = self.make_repo("stems-ok")
        write_file(ok_repo / "stems/__pycache__/ignored.py", "def broken(\n")
        write_file(
            ok_repo / "stems/dsp.py",
            '''"""Pure DSP module mentioning torch, audio_separator, and msst_runner in docstrings."""
# import torch
# from audio_separator.separator import Separator
# import msst_runner
MSG = "Zero torch / audio_separator / msst_runner imports"
''',
        )
        self.assert_checks_pass(ok_repo)

        syntax_repo = self.make_repo("stems-syntax-bad")
        write_file(syntax_repo / "stems/broken.py", "def ok():\n    return (1 + 2\n")
        self.assert_checks_fail(syntax_repo, "stems/broken.py:2:", "Python syntax error")

        guardrails_syntax_repo = self.make_repo("guardrails-syntax-bad")
        write_file(
            guardrails_syntax_repo / "scripts/guardrails/broken.py",
            "def bad():\n    return (1 + 2\n",
        )
        self.assert_checks_fail(
            guardrails_syntax_repo,
            "scripts/guardrails/broken.py:2:",
            "Python syntax error",
        )

        import_repo = self.make_repo("stems-import-bad")
        write_file(
            import_repo / "stems/dsp.py",
            """import torch

def lazy():
    from audio_separator.separator import Separator
    from . import msst_runner
    return Separator, msst_runner
""",
        )
        self.assert_checks_fail(
            import_repo,
            "stems/dsp.py:1:",
            "forbidden import 'torch'",
            "stems/dsp.py:4:",
            "forbidden import 'audio_separator'",
            "stems/dsp.py:5:",
            "forbidden import 'msst_runner'",
        )

    def test_capture_surface_parity(self) -> None:
        ok_repo = self.make_repo("cap-surface-ok")
        self._write_capture_surface_fixture(
            ok_repo,
            "songs, separate, settings",
            """            "songs" => open_songs(),
            "separate" | "stem-dialog" => open_stem(),
            "settings" | "app-settings" => {
                match flag {
                    true => open_a(),
                    false => open_b(),
                }
            }""",
        )
        self.assert_checks_pass(ok_repo)

        alias_repo = self.make_repo("cap-surface-alias")
        self._write_capture_surface_fixture(
            alias_repo,
            "songs, separate, stem-dialog",
            """            "songs" => open_songs(),
            "separate" | "stem-dialog" => open_stem(),""",
        )
        self.assert_checks_pass(alias_repo)

        missing_repo = self.make_repo("cap-surface-missing")
        self._write_capture_surface_fixture(
            missing_repo,
            "songs",
            """            "songs" => open_songs(),
            "instrument-detection" => open_detect(),""",
        )
        self.assert_checks_fail(missing_repo, "instrument-detection", "missing")

        stale_repo = self.make_repo("cap-surface-stale")
        self._write_capture_surface_fixture(
            stale_repo,
            "songs, ghost-surface",
            '            "songs" => open_songs(),',
        )
        self.assert_checks_fail(stale_repo, "ghost-surface", "stale")

        one_file_repo = self.make_repo("cap-surface-one-file")
        write_file(
            one_file_repo / "src/ui/run.rs",
            """fn run(capture: CaptureOptions) {
    if let Some(surface) = capture.open_surface.as_deref() {
        match surface {
            "songs" => open_songs(),
            _ => {}
        }
    }
}
""",
        )
        self.assert_checks_fail(one_file_repo, "scripts/capture-ui")


if __name__ == "__main__":
    unittest.main()
