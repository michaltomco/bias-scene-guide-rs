"""Tests for Rust architectural, Clippy-allow, spawn-safety, and cfg(unix) checks."""

from __future__ import annotations

import unittest

from guardrails.test_support import (
    CHECK_GUARDRAILS,
    TempRepoTestCase,
    run_cmd,
    write_file,
)


class TestRustChecks(TempRepoTestCase):
    def test_pure_domain_comment_only_passes(self) -> None:
        repo = self.make_repo("comment-only")
        self.assert_checks_pass(repo)

    def test_pure_domain_forbidden_dependencies_fail(self) -> None:
        cases = [
            (
                "bad-gtk",
                "crates/maple-core/src/prefs.rs",
                "pub fn bad() {\n    let _ = gtk4::Application::default();\n}\n",
                ("crates/maple-core/src/prefs.rs", ":2:", "gtk4::"),
            ),
            (
                "bad-libc",
                "crates/maple-core/src/toolbar_dropdowns.rs",
                "pub fn bad() -> i32 {\n    unsafe { libc::getpid() }\n}\n",
                ("crates/maple-core/src/toolbar_dropdowns.rs", ":2:", "libc::"),
            ),
            (
                "bad-proc",
                "crates/maple-core/src/practice_groove.rs",
                'pub fn bad() {\n    let _ = std::process::Command::new("ls");\n}\n',
                ("crates/maple-core/src/practice_groove.rs", ":11:", "std::process::Command"),
            ),
        ]
        for name, rel, snippet, expected in cases:
            with self.subTest(name=name):
                repo = self.make_repo(name)
                path = repo / rel
                existing = path.read_text(encoding="utf-8") if path.exists() else ""
                write_file(path, existing + snippet)
                self.assert_checks_fail(repo, *expected)

    def test_pure_domain_raw_byte_and_char_literals(self) -> None:
        ok_repo = self.make_repo("raw-byte-ok")
        write_file(
            ok_repo / "crates/maple-core/src/prefs.rs",
            """pub fn ok_literals() {
    let _b = br"x"; // gtk4::Application comment after raw byte string
    let _br = br#"hello"#; // libc::getpid comment after hashed raw byte string
    let _q = '"';
    let _bq = b'"';
    let _e = '\\'';
}
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("char-bad-gtk")
        write_file(
            bad_repo / "crates/maple-core/src/prefs.rs",
            """pub fn bad_after_quote_char() {
    let _q = '"';
    let _ = gtk4::Application::default();
}
""",
        )
        self.assert_checks_fail(bad_repo, "crates/maple-core/src/prefs.rs", ":3:", "gtk4::")

    def test_inner_clippy_allow_positive_and_negative(self) -> None:
        ok_repo = self.make_repo("clippy-allow-ok")
        write_file(
            ok_repo / "src/main.rs",
            """#![allow(dead_code)]
//! Doc comment mentioning #![allow(clippy::too_many_arguments)]
/// Outer doc comment mentioning #![allow(clippy::needless_return)]
// Line comment mentioning #![allow(clippy::all)]
/* Block comment mentioning
   #![allow(clippy::complexity)]
   /* nested #![allow(clippy::style)] */
*/
#[allow(clippy::too_many_arguments)] // valid outer allow with justification
pub fn ok_outer_allow() {
    let _s = "#![allow(clippy::too_many_arguments)]";
    let _b = b"#![allow(clippy::too_many_arguments)]";
    let _c = c"#![allow(clippy::too_many_arguments)]";
    let _r = r"#![allow(clippy::too_many_arguments)]";
    let _rh = r#"
        #![allow(clippy::too_many_arguments)]
    "#;
    let _br = br#"#![allow(clippy::too_many_arguments)]"#;
    let _cr = cr#"#![allow(clippy::too_many_arguments)]"#;
    let _ch = '"';
    let _bch = b'"';
    let _esc = '\\'';
}
""",
        )
        write_file(
            ok_repo / "src/ui/nested.rs",
            """#![allow(dead_code, reason = "clippy::too_many_arguments")]
#[allow(dead_code, clippy::needless_return)] // valid outer allow with justification
pub fn nested_ok() {}
""",
        )
        self.assert_checks_pass(ok_repo)

        cases = [
            (
                "top",
                "src/main.rs",
                "#![allow(clippy::too_many_arguments)]\nfn main() {}\n",
                ("src/main.rs:1:", "clippy::too_many_arguments"),
            ),
            (
                "nested",
                "src/ui/nested.rs",
                '// leading comment\nlet _ = r#"line 1\nline 2"#;\n#![allow(clippy::needless_return)]\n',
                ("src/ui/nested.rs:4:", "clippy::needless_return"),
            ),
            (
                "spaced",
                "src/lib.rs",
                "# ! [ allow ( clippy :: style ) ]\npub fn f() {}\n",
                ("src/lib.rs:1:", "clippy"),
            ),
            (
                "multiline",
                "src/lib.rs",
                "#![\n    allow(\n        dead_code,\n        clippy::too_many_arguments,\n    )\n]\npub fn f() {}\n",
                ("src/lib.rs:1:", "clippy::too_many_arguments"),
            ),
            (
                "multilint",
                "src/lib.rs",
                "#![allow(dead_code, clippy::all)]\npub fn f() {}\n",
                ("src/lib.rs:1:", "clippy::all"),
            ),
        ]
        for name, rel, content, expected in cases:
            with self.subTest(name=name):
                repo = self.make_repo(f"clippy-allow-{name}")
                write_file(repo / rel, content)
                self.assert_checks_fail(repo, *expected)

    def test_outer_clippy_allow_justification(self) -> None:
        ok_repo = self.make_repo("outer-clippy-ok")
        write_file(
            ok_repo / "src/lib.rs",
            """#[allow(dead_code)]
pub fn non_clippy_ok() {}

#[allow(clippy::too_many_arguments)] // same-line justification
pub fn same_line_ok() {}

#[allow(clippy::too_many_arguments)] /* same-line block justification */
pub fn same_line_block_ok() {}

// preceding-line justification
#[allow(clippy::too_many_arguments)]
pub fn preceding_line_ok() {}

/* preceding-line block justification */
#[allow(clippy::too_many_arguments)]
pub fn preceding_block_ok() {}

#[allow(
    dead_code,
    clippy::too_many_arguments,
)] // multiline same-line trailing justification
pub fn multiline_ok() {}

// Line comment mentioning #[allow(clippy::all)]
/* Block comment mentioning #[allow(clippy::style)] */
pub fn comments_and_strings_ok() {
    let _s = "#[allow(clippy::too_many_arguments)]";
    let _r = r#"#[allow(clippy::needless_return)]"#;
}
""",
        )
        self.assert_checks_pass(ok_repo)

        cases = [
            (
                "bare",
                "#[allow(clippy::too_many_arguments)]\npub fn missing_comment() {}\n",
                ("src/lib.rs:1:", "clippy::too_many_arguments"),
            ),
            (
                "doc",
                "/// Doc comment only, not a justification comment.\n#[allow(clippy::too_many_arguments)]\npub fn doc_comment_only() {}\n",
                ("src/lib.rs:2:", "clippy::too_many_arguments"),
            ),
            (
                "empty",
                "//\n#[allow(clippy::too_many_arguments)]\npub fn empty_comment() {}\n",
                ("src/lib.rs:2:", "clippy::too_many_arguments"),
            ),
            (
                "multiline",
                "#[allow(\n    dead_code,\n    clippy::too_many_arguments,\n)]\npub fn multiline_missing() {}\n",
                ("src/lib.rs:1:", "clippy::too_many_arguments"),
            ),
        ]
        for name, content, expected in cases:
            with self.subTest(name=name):
                repo = self.make_repo(f"outer-clippy-{name}")
                write_file(repo / "src/lib.rs", content)
                self.assert_checks_fail(repo, *expected)

    def test_spawn_parent_death_guardrail(self) -> None:
        ok_repo = self.make_repo("spawn-ok")
        write_file(
            ok_repo / "src/helper.rs",
            """pub fn run() {
    let mut cmd = std::process::Command::new("ffmpeg");
    crate::util::configure_parent_death_sigterm(&mut cmd);
    let _ = cmd.spawn();
}
pub fn thread_spawn() {
    std::thread::Builder::new().spawn(move || {}).ok();
}
#[cfg(test)]
mod tests {
    #[test]
    fn test_only_spawn() {
        let _ = std::process::Command::new("true").spawn();
    }
}
""",
        )
        write_file(
            ok_repo / "crates/maple-core/src/hypr.rs",
            """pub fn detached() {
    let _ = std::process::Command::new("bias").spawn();
}
""",
        )
        write_file(
            ok_repo / "src/test_only_spawn.rs",
            """#[cfg(test)]
fn early_test_spawn() {
    let _ = std::process::Command::new("true").spawn();
}

pub fn prod_without_spawn() -> i32 {
    42
}

#[cfg(test)]
mod tests {
    #[test]
    fn trailing_test_spawn() {
        let _ = std::process::Command::new("true").spawn();
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("spawn-bad")
        write_file(
            bad_repo / "src/worker.rs",
            """pub fn bad() {
    let _ = std::process::Command::new("ffmpeg").spawn();
}
""",
        )
        self.assert_checks_fail(bad_repo, "src/worker.rs:2:", "PR_SET_PDEATHSIG")

        midfile_repo = self.make_repo("spawn-midfile-bad")
        write_file(
            midfile_repo / "src/worker_after_test.rs",
            """#[cfg(test)]
fn test_helper() {
    let mut cmd = std::process::Command::new("true");
    crate::util::configure_parent_death_sigterm(&mut cmd);
    let _ = cmd.spawn();
}

pub fn bad_after_test_helper() {
    let _ = std::process::Command::new("ffmpeg").spawn();
}
""",
        )
        self.assert_checks_fail(midfile_repo, "src/worker_after_test.rs:9:", "PR_SET_PDEATHSIG")

    def test_cfg_unix_dead_code_guardrail(self) -> None:
        ok_repo = self.make_repo("cfg-unix-ok")
        write_file(
            ok_repo / "src/platform_ok.rs",
            """// Comment mentioning ungated_comment_only_helper()
#[cfg(unix)]
fn unix_only_helper() -> i32 {
    1
}

#[cfg(any(unix, test))]
pub fn unix_or_test_helper() -> i32 {
    2
}

pub fn shared_helper() -> i32 {
    3
}

pub fn run() -> i32 {
    let _s = "unix_only_helper";
    #[cfg(unix)]
    {
        return unix_only_helper() + unix_or_test_helper() + shared_helper();
    }
    #[cfg(not(unix))]
    {
        shared_helper()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_call_unix_or_test() {
        assert_eq!(unix_or_test_helper(), 2);
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("cfg-unix-bad")
        write_file(
            bad_repo / "src/platform_bad.rs",
            """pub fn parse_alsa_only(input: &str) -> Option<u32> {
    input.trim().parse().ok()
}

pub fn read_hardware() -> Option<u32> {
    #[cfg(unix)]
    {
        parse_alsa_only("3")
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse_alsa_only("3"), Some(3));
    }
}
""",
        )
        self.assert_checks_fail(bad_repo, "src/platform_bad.rs:1:", "parse_alsa_only")

        cross_repo = self.make_repo("cfg-unix-cross-file")
        write_file(
            cross_repo / "src/helper_mod.rs",
            """pub fn cross_file_shared() -> i32 {
    7
}

pub fn run_here() -> i32 {
    #[cfg(unix)]
    {
        cross_file_shared()
    }
    #[cfg(not(unix))]
    {
        0
    }
}
""",
        )
        write_file(
            cross_repo / "src/caller_mod.rs",
            """pub fn use_shared() -> i32 {
    crate::helper_mod::cross_file_shared()
}
""",
        )
        self.assert_checks_pass(cross_repo)

    def test_cfg_test_struct_field_does_not_swallow_following_items(self) -> None:
        repo = self.make_repo("cfg-test-field")
        write_file(
            repo / "src/platform_field.rs",
            """pub struct Device {
    #[cfg(test)]
    test_only_field: u32,
    pub active: u32,
}

pub fn used_after_cfg_test_field() -> u32 {
    1
}

pub fn test_only_helper() -> u32 {
    2
}

pub fn build_device() -> Device {
    Device {
        #[cfg(test)]
        test_only_field: test_only_helper(),
        active: used_after_cfg_test_field(),
    }
}

pub fn read_hardware() -> u32 {
    #[cfg(unix)]
    {
        used_after_cfg_test_field() + test_only_helper()
    }
    #[cfg(not(unix))]
    {
        0
    }
}
""",
        )
        out = self.assert_checks_fail(repo, "src/platform_field.rs:11:", "test_only_helper")
        self.assertNotIn("used_after_cfg_test_field", out)

    def test_cfg_unix_dead_code_cross_file_without_local_unix_block(self) -> None:
        bad_repo = self.make_repo("cfg-unix-cross-no-local")
        write_file(
            bad_repo / "src/helper_only.rs",
            """pub fn unix_only_cross_helper(input: &str) -> u32 {
    input.len() as u32
}
""",
        )
        write_file(
            bad_repo / "src/platform_caller.rs",
            """pub fn run() -> u32 {
    #[cfg(unix)]
    {
        crate::helper_only::unix_only_cross_helper("abc")
    }
    #[cfg(not(unix))]
    {
        0
    }
}
""",
        )
        self.assert_checks_fail(
            bad_repo, "src/helper_only.rs:1:", "unix_only_cross_helper"
        )

        ok_repo = self.make_repo("cfg-unix-cross-gated")
        write_file(
            ok_repo / "src/helper_only.rs",
            """#[cfg(unix)]
pub fn unix_only_cross_helper(input: &str) -> u32 {
    input.len() as u32
}

#[cfg(any(unix, test))]
pub fn unix_or_test_cross_helper(input: &str) -> u32 {
    input.len() as u32
}
""",
        )
        write_file(
            ok_repo / "src/platform_caller.rs",
            """pub fn run() -> u32 {
    #[cfg(unix)]
    {
        crate::helper_only::unix_only_cross_helper("abc")
            + crate::helper_only::unix_or_test_cross_helper("def")
    }
    #[cfg(not(unix))]
    {
        0
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

    def test_cfg_unix_dead_code_ignores_method_calls_for_free_fns_only(self) -> None:
        bad_repo = self.make_repo("cfg-unix-method-shadow-free")
        write_file(
            bad_repo / "src/free_mod.rs",
            """pub fn take_generic(x: impl std::fmt::Debug) -> usize {
    format!("{x:?}").len()
}

pub fn parse_row(input: &str) -> u32 {
    input.len() as u32
}

pub fn unix_caller() -> u32 {
    #[cfg(unix)]
    {
        parse_row("abc")
    }
    #[cfg(not(unix))]
    {
        0
    }
}
""",
        )
        write_file(
            bad_repo / "src/other_mod.rs",
            """pub struct Scanner;

impl Scanner {
    pub fn parse_row(&self, input: &str) -> u32 {
        input.len() as u32
    }

    pub fn connect(&self) -> u32 {
        1
    }
}

pub fn non_unix_usage(scanner: &Scanner) -> u32 {
    let _ = scanner.parse_row("hello");
    scanner.connect()
}

pub fn unix_connect(scanner: &Scanner) -> u32 {
    #[cfg(unix)]
    {
        scanner.connect()
    }
    #[cfg(not(unix))]
    {
        0
    }
}
""",
        )
        out = self.assert_checks_fail(bad_repo, "src/free_mod.rs:5:", "parse_row")
        self.assertNotIn("connect", out)

        ok_trait_repo = self.make_repo("cfg-unix-trait-method-ok")
        write_file(
            ok_trait_repo / "src/iface.rs",
            """pub trait Connector {
    fn open_pipe(&self) -> u32;
}

pub struct UnixPipe;

impl Connector for UnixPipe {
    fn open_pipe(&self) -> u32 {
        1
    }
}

pub fn run_all(c: &dyn Connector) -> u32 {
    #[cfg(unix)]
    {
        c.open_pipe()
    }
    #[cfg(not(unix))]
    {
        c.open_pipe()
    }
}
""",
        )
        self.assert_checks_pass(ok_trait_repo)

    def test_cfg_unix_test_helpers_guardrail(self) -> None:
        bad_use_repo = self.make_repo("cfg-unix-test-bad-use")
        write_file(
            bad_use_repo / "src/fake_bins.rs",
            """#[cfg(test)]
pub(crate) mod helpers {
    #[cfg(unix)]
    pub(crate) fn write_fake_exec(name: &str) -> String {
        name.to_string()
    }
}
""",
        )
        write_file(
            bad_use_repo / "src/consumer.rs",
            """#[cfg(test)]
mod tests {
    use crate::fake_bins::helpers::write_fake_exec;

    #[test]
    fn uses_fake_exec() {
        let _ = write_fake_exec("ffmpeg");
    }
}
""",
        )
        out = self.assert_checks_fail(
            bad_use_repo,
            "src/consumer.rs:3:",
            "write_fake_exec",
            "src/consumer.rs:6:",
        )
        self.assertIn("use", out)

        bad_reexport_repo = self.make_repo("cfg-unix-test-bad-reexport")
        write_file(
            bad_reexport_repo / "src/fake_bins.rs",
            """#[cfg(test)]
#[cfg(unix)]
pub(crate) fn make_fake_script() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    pub(crate) use super::{make_fake_script};
}
""",
        )
        self.assert_checks_fail(
            bad_reexport_repo, "src/fake_bins.rs:9:", "make_fake_script"
        )

        ok_repo = self.make_repo("cfg-unix-test-ok")
        write_file(
            ok_repo / "src/fake_bins.rs",
            """#[cfg(test)]
pub(crate) mod helpers {
    #[cfg(unix)]
    pub(crate) fn write_fake_exec(name: &str) -> String {
        name.to_string()
    }

    #[cfg(unix)]
    pub(crate) fn with_fallback() -> u32 {
        1
    }

    #[cfg(not(unix))]
    pub(crate) fn with_fallback() -> u32 {
        2
    }
}
""",
        )
        write_file(
            ok_repo / "src/consumer.rs",
            """#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use crate::fake_bins::helpers::write_fake_exec;
    use crate::fake_bins::helpers::with_fallback;

    #[cfg(unix)]
    #[test]
    fn gated_before_test() {
        let _ = write_fake_exec("ffmpeg");
    }

    #[test]
    #[cfg(unix)]
    fn gated_after_test() {
        let _ = write_fake_exec("mpv");
    }

    #[test]
    fn uses_fallback() {
        assert_eq!(with_fallback(), 1);
    }
}

#[cfg(all(test, unix))]
mod unix_only_tests {
    use crate::fake_bins::helpers::write_fake_exec;

    #[test]
    fn works_in_all_test_unix() {
        let _ = write_fake_exec("sox");
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

    def test_ui_refcell_borrow_mut_across_handle_call_fails(self) -> None:
        repo = self.make_repo("ui-refcell-borrow-mut-bad")
        write_file(
            repo / "src/ui/panel.rs",
            """pub fn update(app: &AppHandle) {
    let mut a = app.borrow_mut();
    a.dirty = true;
    refresh_ui(app);
}
""",
        )
        self.assert_checks_fail(
            repo, "src/ui/panel.rs:4:", "borrow_mut", "app"
        )

    def test_ui_refcell_borrow_across_handle_in_enclosing_block_fails(self) -> None:
        repo = self.make_repo("ui-refcell-borrow-nested-bad")
        write_file(
            repo / "src/ui/nested.rs",
            """pub fn update(app: &AppHandle, flag: bool) {
    let a = app.borrow();
    if flag {
        refresh_ui(&app);
    }
    let _ = a.dirty;
}
""",
        )
        self.assert_checks_fail(
            repo, "src/ui/nested.rs:4:", "borrow", "app"
        )

    def test_ui_refcell_borrow_cloned_or_reborrowed_arg_fails(self) -> None:
        for name, call_expr in [
            ("clone-arg", "refresh_ui(app.clone());"),
            ("reborrow-arg", "refresh_ui(&app.borrow_mut());"),
        ]:
            with self.subTest(name=name):
                repo = self.make_repo(f"ui-refcell-{name}-bad")
                write_file(
                    repo / "src/ui/arg.rs",
                    f"""pub fn update(app: &AppHandle) {{
    let a = app.borrow();
    {call_expr}
    let _ = a.dirty;
}}
""",
                )
                self.assert_checks_fail(repo, "src/ui/arg.rs:3:", "app")

    def test_ui_refcell_scoped_and_dropped_borrows_pass(self) -> None:
        repo = self.make_repo("ui-refcell-scoped-ok")
        write_file(
            repo / "src/ui/ok.rs",
            """pub fn scoped(app: &AppHandle) {
    {
        let mut a = app.borrow_mut();
        a.dirty = true;
    }
    refresh_ui(app);
}

pub fn explicit_drop(app: &AppHandle) {
    let mut a = app.borrow_mut();
    a.dirty = true;
    drop(a);
    refresh_ui(app);
}

pub fn std_mem_drop(app: &AppHandle) {
    let a = app.borrow();
    let _ = a.dirty;
    std::mem::drop(a);
    refresh_ui(&app);
}
""",
        )
        self.assert_checks_pass(repo)

    def test_ui_refcell_false_positives_pass(self) -> None:
        repo = self.make_repo("ui-refcell-no-fp")
        write_file(
            repo / "src/ui/clean.rs",
            """pub fn clean(app: &AppHandle) {
    let ctx = app.borrow().kit_ctx();
    refresh_with_ctx(app, &ctx);

    let a = app.borrow();
    a.do_something();
    let other = 42;
    helper_without_handle(other);
    let _app_c = app.clone();
    let _app_rc = Rc::clone(&app);
    // refresh_ui(app);
    let _s = "let mut a = app.borrow_mut(); refresh_ui(app);";
    let _ = a.dirty;
}

#[cfg(test)]
mod tests {
    #[test]
    fn allowed_in_test() {
        let mut a = app.borrow_mut();
        a.dirty = true;
        refresh_ui(app);
    }
}
""",
        )
        self.assert_checks_pass(repo)

    def test_cfg_unix_imports_prod_and_test_module(self) -> None:
        bad_prod = self.make_repo("cfg-unix-imports-prod-bad")
        write_file(
            bad_prod / "src/lib.rs",
            """use std::process::{Command, Stdio};

#[cfg(unix)]
fn run_unix() {
    let _ = Command::new("true").stdout(Stdio::null());
}
""",
        )
        self.assert_checks_fail(
            bad_prod, "src/lib.rs:1:", "Command", "Stdio", "cfg(unix)"
        )

        bad_test = self.make_repo("cfg-unix-imports-test-bad")
        write_file(
            bad_test / "src/lib.rs",
            """#[cfg(test)]
mod tests {
    use std::sync::Arc;

    #[cfg(unix)]
    #[test]
    fn uses_arc_only_on_unix() {
        let _x = Arc::new(1);
    }
}
""",
        )
        self.assert_checks_fail(bad_test, "src/lib.rs:3:", "Arc", "cfg(unix)")

        ok_repo = self.make_repo("cfg-unix-imports-ok")
        write_file(
            ok_repo / "src/lib.rs",
            """#[cfg(unix)]
use std::process::{Command, Stdio};
use std::path::PathBuf;
pub use std::collections::HashMap;

pub fn shared_path() -> PathBuf {
    PathBuf::from(".")
}

pub fn other_path() -> PathBuf {
    shared_path()
}

#[cfg(unix)]
fn run_unix() {
    let _ = Command::new("true").stdout(Stdio::null());
    let _ = shared_path();
    let _ = HashMap::<u8, u8>::new();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[cfg(unix)]
    use std::sync::Arc;

    #[cfg(unix)]
    #[test]
    fn uses_arc_gated() {
        let _x = Arc::new(1);
        let mut buf: Vec<u8> = Vec::new();
        let _ = buf.write_all(b"hi");
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

    def test_is_fn_def_header(self) -> None:
        from guardrails.rust_checks import _is_fn_def_header

        src = "pub fn helper(app: &AppHandle) {}"
        name_start = src.index("helper")
        self.assertTrue(_is_fn_def_header(src, name_start))

        self.assertFalse(_is_fn_def_header("refresh_ui(app);", 0))
        self.assertFalse(_is_fn_def_header("let x = fn_like(app);", 8))


    def test_windows_needless_return_guardrail(self) -> None:
        ok_repo = self.make_repo("win-return-ok")
        write_file(
            ok_repo / "src/win_ok.rs",
            """pub fn direct_block(flag: bool, opt: Option<i32>) -> i32 {
    #[cfg(windows)]
    {
        if flag {
            return 1;
        }
        let Some(v) = opt else {
            return 2;
        };
        let _s = "return 99;";
        let _r = r#"return 100;"#;
        // return 101;
        /* return 102; */
        v
    }
    #[cfg(not(windows))]
    {
        let _ = (flag, opt);
        return 0;
    }
}

#[cfg(windows)]
pub fn early_returns_in_control_flow(x: Option<i32>, xs: &[i32]) -> i32 {
    match x {
        Some(v) => return v,
        None => {}
    }
    for &item in xs {
        if item > 0 {
            return item;
        }
    }
    while xs.is_empty() {
        return 0;
    }
    loop {
        return 3;
    }
}

pub fn non_windows_trailing_return() -> i32 {
    return 42;
}
""",
        )
        self.assert_checks_pass(ok_repo)

        cases = [
            (
                "direct-block",
                """pub fn f(flag: bool) -> i32 {
    #[cfg(windows)]
    {
        if flag {
            return 1;
        }
        return 2;
    }
    #[cfg(not(windows))]
    {
        let _ = flag;
        0
    }
}
""",
                ("src/win_bad.rs:7:", "needless trailing return"),
            ),
            (
                "cfg-fn",
                """#[cfg(windows)]
pub fn win_fn() -> i32 {
    let x = 1;
    return x + 1;
}
""",
                ("src/win_bad.rs:4:", "needless trailing return"),
            ),
            (
                "cfg-mod-fn",
                """#[cfg(windows)]
mod win_mod {
    pub fn helper() -> i32 {
        return 7;
    }
}
""",
                ("src/win_bad.rs:4:", "needless trailing return"),
            ),
            (
                "cfg-impl-fn",
                """pub struct S;

#[cfg(windows)]
impl S {
    pub fn value(&self) -> i32 {
        return 9;
    }
}
""",
                ("src/win_bad.rs:6:", "needless trailing return"),
            ),
            (
                "struct-literal-return",
                """pub struct Foo {
    pub a: i32,
}

#[cfg(windows)]
pub fn make_foo() -> Foo {
    return Foo { a: 1 };
}
""",
                ("src/win_bad.rs:7:", "needless trailing return"),
            ),
        ]
        for name, content, expected in cases:
            with self.subTest(name=name):
                repo = self.make_repo(f"win-return-{name}")
                write_file(repo / "src/win_bad.rs", content)
                self.assert_checks_fail(repo, *expected)

    def test_ungated_unix_test_paths_guardrail(self) -> None:
        ok_repo = self.make_repo("unix-paths-ok")
        write_file(
            ok_repo / "src/paths_ok.rs",
            """use std::path::{Path, PathBuf};

pub fn prod_path() -> PathBuf {
    PathBuf::from("/usr/share/maple")
}

#[cfg(all(test, unix))]
mod all_test_unix_mod {
    use std::path::{Path, PathBuf};

    #[test]
    fn allowed_all_test_unix() {
        let _a = PathBuf::from("/tmp/example");
        let _b = Path::new("/opt/tool");
        let _c = Some("/home/user/.config");
    }
}

#[cfg(unix)]
#[cfg(test)]
mod stacked_unix_mod {
    use std::path::PathBuf;

    #[test]
    fn allowed_stacked_unix() {
        let _a = PathBuf::from("/tmp/stacked");
    }
}

#[cfg(test)]
#[cfg(not(windows))]
mod not_windows_mod {
    use std::path::PathBuf;

    #[test]
    fn allowed_not_windows() {
        let _a = PathBuf::from("/tmp/not-win");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_non_unix_literals_and_temp_dir() {
        let _t = std::env::temp_dir().join("maple-test");
        let _root = Path::new("/");
        let _unc = Path::new("//server/share");
        let _url = Some("https://example.com/foo/bar");
        let _fmt = Some("/songs/{id}/stems");
        let _rel = PathBuf::from("relative/path");
        let _raw_fmt = Some(r#"/items/{name}"#);
        // PathBuf::from("/tmp/in-line-comment")
        /* Path::new("/tmp/in-block-comment") */
        let _plain_str = "/tmp/not-in-constructor";
    }

    #[cfg(unix)]
    #[test]
    fn allowed_inner_cfg_unix_test() {
        let _a = PathBuf::from("/tmp/unix-only");
        let _b = Path::new("/var/log/maple");
        let _c = Some("/etc/maple");
    }

    #[cfg(all(test, unix))]
    #[test]
    fn allowed_inner_cfg_all_unix_test() {
        let _a = PathBuf::from("/tmp/all-unix-only");
    }

    #[cfg(not(windows))]
    #[test]
    fn allowed_inner_cfg_not_windows_test() {
        let _a = PathBuf::from("/tmp/not-win-only");
    }

    #[test]
    fn allowed_method_call_named_some() {
        struct Holder;
        impl Holder {
            fn Some(&self, _p: &str) {}
        }
        Holder.Some("/tmp/method-not-option");
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

        cases = [
            (
                "pathbuf-from",
                """#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    #[test]
    fn bad() {
        let _p = PathBuf::from("/tmp/maple-test");
    }
}
""",
                ("src/paths_bad.rs:6:", "/tmp/maple-test", "temp_dir()"),
            ),
            (
                "path-new",
                """#[cfg(test)]
mod tests {
    use std::path::Path;
    #[test]
    fn bad() {
        let _p = Path::new("/home/mito/.config/maple");
    }
}
""",
                ("src/paths_bad.rs:6:", "/home/mito/.config/maple", "#[cfg(unix)]"),
            ),
            (
                "option-some",
                """#[cfg(test)]
mod tests {
    #[test]
    fn bad() {
        let _p = Some("/var/tmp/song-bundle");
    }
}
""",
                ("src/paths_bad.rs:5:", "/var/tmp/song-bundle", "temp_dir()"),
            ),
            (
                "raw-string",
                """#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    #[test]
    fn bad() {
        let _p = PathBuf::from(r#"/opt/maple/data"#);
    }
}
""",
                ("src/paths_bad.rs:6:", "/opt/maple/data", "#[cfg(unix)]"),
            ),
            (
                "std-path-qualified",
                """#[cfg(test)]
mod tests {
    #[test]
    fn bad() {
        let _p = std::path::PathBuf::from("/usr/local/bin/tool");
    }
}
""",
                ("src/paths_bad.rs:5:", "/usr/local/bin/tool", "temp_dir()"),
            ),
            (
                "after-inner-unix-fn",
                """#[cfg(test)]
mod tests {
    use std::path::Path;

    #[cfg(unix)]
    #[test]
    fn ok() {
        let _p = Path::new("/tmp/ok");
    }

    #[test]
    fn bad() {
        let _p = Path::new("/tmp/still-bad");
    }
}
""",
                ("src/paths_bad.rs:13:", "/tmp/still-bad", "#[cfg(unix)]"),
            ),
        ]
        for name, content, expected in cases:
            with self.subTest(name=name):
                repo = self.make_repo(f"unix-paths-{name}")
                write_file(repo / "src/paths_bad.rs", content)
                self.assert_checks_fail(repo, *expected)

    def test_recording_ui_clear_box_and_remove_all_inside_borrow_mut_fail(self) -> None:
        cases = [
            (
                "clear-box-direct",
                """pub fn update(app: &AppHandle, bx: &gtk4::Box) {
    let mut a = app.borrow_mut();
    a.dirty = true;
    clear_box(bx);
}
""",
                ("src/ui/recording.rs:4:", "clear_box", "borrow_mut", "line 2"),
            ),
            (
                "clear-box-nested",
                """pub fn update(app: &AppHandle, bx: &gtk4::Box, flag: bool) {
    let mut a = app.borrow_mut();
    if flag {
        clear_box(bx);
    }
    a.dirty = true;
}
""",
                ("src/ui/recording.rs:4:", "clear_box", "borrow_mut", "line 2"),
            ),
            (
                "remove-all",
                """pub fn update(app: &AppHandle, list: &gtk4::ListBox) {
    let mut a = app.borrow_mut();
    list.remove_all();
    a.dirty = true;
}
""",
                ("src/ui/recording.rs:3:", "remove_all", "borrow_mut", "line 2"),
            ),
        ]
        for name, content, expected in cases:
            with self.subTest(name=name):
                repo = self.make_repo(f"rec-ui-{name}")
                write_file(repo / "src/ui/recording.rs", content)
                self.assert_checks_fail(repo, *expected)

    def test_recording_ui_rebuild_helpers_inside_borrow_mut_fail(self) -> None:
        cases = [
            ("rebuild_rec_takes", "rebuild_rec_takes(app);"),
            ("rebuild_rec_slot_pills", "rebuild_rec_slot_pills(app);"),
            ("sync_rec_slot_entries", "sync_rec_slot_entries(app);"),
            ("refresh_rec_tabs", "refresh_rec_tabs(app);"),
            ("select_rec_slot", "select_rec_slot(app, 0);"),
            ("refresh_rec_layout_borrowed", "refresh_rec_layout(&a);"),
            ("rebuild_rec_takes_cloned", "rebuild_rec_takes(&app_c);"),
        ]
        for name, call_stmt in cases:
            with self.subTest(name=name):
                repo = self.make_repo(f"rec-ui-helper-{name}")
                write_file(
                    repo / "src/ui/recording.rs",
                    f"""pub fn update(app: &AppHandle) {{
    let app_c = app.clone();
    let mut a = app.borrow_mut();
    {call_stmt}
    a.dirty = true;
}}
""",
                )
                expected_fn = call_stmt.split("(", 1)[0]
                self.assert_checks_fail(
                    repo,
                    "src/ui/recording.rs:4:",
                    expected_fn,
                    "borrow_mut",
                    "line 3",
                )

    def test_recording_ui_nested_borrow_mut_inside_deferred_callback_fails(self) -> None:
        repo = self.make_repo("rec-ui-deferred-nested-bad")
        write_file(
            repo / "src/ui/recording.rs",
            """pub fn update(app: &AppHandle, bx: &gtk4::Box) {
    let app_c = app.clone();
    let bx_c = bx.clone();
    let mut a = app.borrow_mut();
    glib::idle_add_local_once(move || {
        let mut inner = app_c.borrow_mut();
        clear_box(&bx_c);
        inner.dirty = true;
    });
    a.dirty = true;
}
""",
        )
        self.assert_checks_fail(
            repo, "src/ui/recording.rs:7:", "clear_box", "borrow_mut", "line 6"
        )

    def test_recording_ui_scoped_dropped_deferred_and_false_positives_pass(self) -> None:
        repo = self.make_repo("rec-ui-ok")
        write_file(
            repo / "src/ui/recording.rs",
            """fn rebuild_rec_takes(app: &AppHandle) {
    let _ = app;
}

pub fn scoped_ok(app: &AppHandle, bx: &gtk4::Box) {
    {
        let mut a = app.borrow_mut();
        a.dirty = true;
    }
    clear_box(bx);
    rebuild_rec_takes(app);
}

pub fn explicit_drop_ok(app: &AppHandle, bx: &gtk4::Box) {
    let mut a = app.borrow_mut();
    a.dirty = true;
    drop(a);
    rebuild_rec_slot_pills(app);

    let mut b = app.borrow_mut();
    b.dirty = false;
    std::mem::drop(b);
    clear_box(bx);
}

pub fn deferred_ok(app: &AppHandle, btn: &gtk4::Button) {
    let app_c = app.clone();
    let btn_app = app.clone();
    let mut a = app.borrow_mut();
    glib::idle_add_local_once(move || {
        rebuild_rec_takes(&app_c);
    });
    btn.connect_clicked(move |_| rebuild_rec_takes(&btn_app));
    a.dirty = true;
}

pub fn non_borrow_mut_and_vec_remove_ok(app: &AppHandle, bx: &gtk4::Box) {
    app.borrow_mut().dirty = true;
    let _ = app.borrow_mut();
    let a = app.borrow();
    clear_box(bx);
    let _ = a.dirty;
    drop(a);

    let mut items = vec![1, 2, 3];
    let mut m = app.borrow_mut();
    items.remove(0);
    // clear_box(bx);
    let _s = "let mut a = app.borrow_mut(); clear_box(bx);";
    m.dirty = true;
}

#[cfg(test)]
mod tests {
    #[test]
    fn allowed_in_test() {
        let mut a = app.borrow_mut();
        clear_box(bx);
        rebuild_rec_takes(app);
        a.dirty = true;
    }
}
""",
        )
        self.assert_checks_pass(repo)

    def test_recording_ui_borrow_mut_guardrail_cli_boundary(self) -> None:
        bad_repo = self.make_repo("rec-ui-cli-bad")
        write_file(
            bad_repo / "src/ui/recording.rs",
            """pub fn bad(app: &AppHandle, bx: &gtk4::Box) {
    let mut a = app.borrow_mut();
    clear_box(bx);
    a.dirty = true;
}
""",
        )
        bad_res = run_cmd([CHECK_GUARDRAILS, bad_repo])
        self.assertNotEqual(bad_res.returncode, 0)
        self.assertIn("src/ui/recording.rs:3:", bad_res.stderr)
        self.assertIn("clear_box", bad_res.stderr)

        ok_repo = self.make_repo("rec-ui-cli-ok")
        write_file(
            ok_repo / "src/ui/recording.rs",
            """pub fn ok(app: &AppHandle, bx: &gtk4::Box) {
    let app_c = app.clone();
    let mut a = app.borrow_mut();
    glib::idle_add_local_once(move || {
        rebuild_rec_takes(&app_c);
    });
    a.dirty = true;
    drop(a);
    clear_box(bx);
}
""",
        )
        ok_res = run_cmd([CHECK_GUARDRAILS, ok_repo])
        self.assertEqual(ok_res.returncode, 0, msg=ok_res.stderr)

    def test_ui_playback_dispatch_seam(self) -> None:
        bad_repo = self.make_repo("ui-playback-seam-bad")
        write_file(
            bad_repo / "src/ui/looper.rs",
            """pub fn bad(app: &mut App) {
    app.core.playback.handle(PlaybackIntent::CancelLoopCountIn);
}
""",
        )
        write_file(
            bad_repo / "src/ui/recording/takes.rs",
            """pub fn bad_sub(app: &mut App) {
    let _ = app.core.playback.handle(PlaybackIntent::StopRecordingCapture);
}
""",
        )
        bad_res = run_cmd([CHECK_GUARDRAILS, bad_repo])
        self.assertNotEqual(bad_res.returncode, 0)
        self.assertIn("src/ui/looper.rs:2:", bad_res.stderr)
        self.assertIn("src/ui/recording/takes.rs:2:", bad_res.stderr)
        self.assertIn("dispatch_playback", bad_res.stderr)

        ok_repo = self.make_repo("ui-playback-seam-ok")
        write_file(
            ok_repo / "src/ui/playback.rs",
            """pub fn dispatch(app: &mut App, intent: PlaybackIntent) {
    let _ = app.core.playback.handle(intent);
}
""",
        )
        write_file(
            ok_repo / "src/ui/looper.rs",
            """pub fn ok(app: &mut App) {
    // app.core.playback.handle(PlaybackIntent::CancelLoopCountIn);
    let _s = "app.core.playback.handle(x)";
    app.dispatch_playback(PlaybackIntent::CancelLoopCountIn);
}

#[cfg(test)]
mod tests {
    #[test]
    fn allowed_in_inline_test() {
        let _ = app.core.playback.handle(intent);
    }
}
""",
        )
        write_file(
            ok_repo / "src/ui/recording/tests.rs",
            """#[test]
fn allowed_in_sibling_test() {
    let _ = app.core.playback.handle(intent);
}
""",
        )
        ok_res = run_cmd([CHECK_GUARDRAILS, ok_repo])
        self.assertEqual(ok_res.returncode, 0, msg=ok_res.stderr)

    def test_workspace_member_rust_violations_caught(self) -> None:
        repo = self.make_repo("ws-member-rust-violations")
        write_file(
            repo / "Cargo.toml",
            """[workspace]
members = ["crates/*"]

[package]
name = "maple"
""",
        )
        write_file(
            repo / "crates/maple-core/Cargo.toml",
            '[package]\nname = "maple-core"\n',
        )
        write_file(
            repo / "crates/maple-core/src/prefs.rs",
            "pub fn bad() {\n    let _ = gtk4::Application::default();\n}\n",
        )
        write_file(
            repo / "crates/maple-core/src/lib.rs",
            """#![allow(clippy::too_many_arguments)]
#[allow(clippy::needless_return)]
pub fn bad() {}
""",
        )
        write_file(
            repo / "crates/maple-core/src/spawner.rs",
            'pub fn go() {\n    let _ = std::process::Command::new("ls").spawn();\n}\n',
        )
        write_file(
            repo / "crates/maple-core/src/unix_dead.rs",
            """fn unix_only_helper() {}
#[cfg(unix)]
pub fn run() {
    unix_only_helper();
}
""",
        )
        write_file(
            repo / "crates/maple-core/src/unix_imp.rs",
            """use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
pub fn run(p: &PermissionsExt) {}
""",
        )
        write_file(
            repo / "crates/maple-core/src/unix_helper.rs",
            """#[cfg(test)]
mod tests {
    #[cfg(unix)]
    fn unix_helper() {}

    #[test]
    fn bad_test() {
        unix_helper();
    }
}
""",
        )
        write_file(
            repo / "crates/maple-core/src/win.rs",
            """#[cfg(windows)]
pub fn f() -> i32 {
    return 1;
}
""",
        )
        write_file(
            repo / "crates/maple-core/src/test_paths.rs",
            """#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    #[test]
    fn bad_path() {
        let _ = PathBuf::from("/tmp/foo");
    }
}
""",
        )
        self.assert_checks_fail(
            repo,
            "crates/maple-core/src/prefs.rs:2:",
            "gtk4::",
            "crates/maple-core/src/lib.rs:1:",
            "inner Clippy allow",
            "crates/maple-core/src/lib.rs:2:",
            "outer Clippy allow",
            "crates/maple-core/src/spawner.rs:2:",
            "PR_SET_PDEATHSIG",
            "crates/maple-core/src/unix_dead.rs:1:",
            "unix_only_helper",
            "crates/maple-core/src/unix_imp.rs:1:",
            "PermissionsExt",
            "crates/maple-core/src/unix_helper.rs:7:",
            "unix_helper",
            "crates/maple-core/src/win.rs:3:",
            "needless trailing return",
            "crates/maple-core/src/test_paths.rs:6:",
            "/tmp/foo",
        )

    def test_workspace_explicit_member_and_single_crate_fallback(self) -> None:
        ws_repo = self.make_repo("ws-explicit-member")
        write_file(
            ws_repo / "Cargo.toml",
            """[workspace]
members = ["crates/maple-core"]

[package]
name = "maple"
""",
        )
        write_file(
            ws_repo / "crates/maple-core/Cargo.toml",
            '[package]\nname = "maple-core"\n',
        )
        write_file(
            ws_repo / "crates/maple-core/src/bad.rs",
            "#![allow(clippy::all)]\npub fn f() {}\n",
        )
        self.assert_checks_fail(ws_repo, "crates/maple-core/src/bad.rs:1:", "inner Clippy allow")

        single_repo = self.make_repo("single-crate-cargo")
        write_file(single_repo / "Cargo.toml", '[package]\nname = "maple"\n')
        self.assert_checks_pass(single_repo)

    def test_sibling_test_files_skip_prod_checks_and_enforce_test_checks(self) -> None:
        # 1. Valid sibling test files: prod-only violations inside them must NOT fire.
        ok_repo = self.make_repo("sibling-tests-prod-skip")
        write_file(
            ok_repo / "src/alpha.rs",
            """pub fn ok() {}

#[cfg(test)]
#[path = "alpha_tests.rs"]
mod tests;

#[cfg(test)]
#[cfg(unix)]
#[path = "alpha_unix_tests.rs"]
mod unix_tests;
""",
        )
        write_file(
            ok_repo / "src/alpha_tests.rs",
            """use std::process::Command;

#[test]
fn spawns_without_pdeathsig_in_sibling_test() {
    let _ = Command::new("ls").spawn();
}

#[cfg(unix)]
#[test]
fn unix_path_allowed_when_gated() {
    let _ = std::path::PathBuf::from("/tmp/ok");
}
""",
        )
        write_file(
            ok_repo / "src/alpha_unix_tests.rs",
            """#[test]
fn unix_path_allowed_when_parent_decl_is_unix_gated() {
    let _ = std::path::PathBuf::from("/tmp/unix-only");
}
""",
        )
        write_file(
            ok_repo / "src/beta/mod.rs",
            """pub fn ok() {}

#[cfg(test)]
mod tests;
""",
        )
        write_file(
            ok_repo / "src/beta/tests/mod.rs",
            """mod helpers;

#[test]
fn calls_helper() {
    helpers::spawn_helper();
}
""",
        )
        write_file(
            ok_repo / "src/beta/tests/helpers.rs",
            """pub fn spawn_helper() {
    let _ = std::process::Command::new("ls").spawn();
}
""",
        )
        self.assert_checks_pass(ok_repo)

        # 2. Test-only violations inside sibling test files (both #[path = "..."] in either
        # attribute order, mod tests;, and nested submodule) MUST fire.
        bad_repo = self.make_repo("sibling-tests-violations")
        write_file(
            bad_repo / "src/one.rs",
            """pub fn ok() {}

#[path = "one_tests.rs"]
#[cfg(test)]
mod tests;
""",
        )
        write_file(
            bad_repo / "src/one_tests.rs",
            """use std::os::unix::fs::PermissionsExt;

#[cfg(unix)]
fn unix_only_test_helper() {}

#[cfg(unix)]
fn uses_unix_imp(_: &PermissionsExt) {}

#[test]
fn bad_path_and_helper() {
    let _ = std::path::PathBuf::from("/tmp/from-path-attr");
    unix_only_test_helper();
}
""",
        )
        write_file(
            bad_repo / "src/two.rs",
            """pub fn ok() {}

#[cfg(test)]
mod tests;
""",
        )
        write_file(
            bad_repo / "src/two/tests.rs",
            """mod nested;

#[test]
fn bad_path_in_dir_test() {
    let _ = std::path::Path::new("/etc/hosts");
}
""",
        )
        write_file(
            bad_repo / "src/two/nested.rs",
            """#[test]
fn bad_path_in_nested() {
    let _ = Some("/var/tmp/bad");
}
""",
        )
        self.assert_checks_fail(
            bad_repo,
            "src/one_tests.rs:1:",
            "PermissionsExt",
            "src/one_tests.rs:11:",
            "/tmp/from-path-attr",
            "src/one_tests.rs:10:",
            "unix_only_test_helper",
            "src/two/tests.rs:5:",
            "/etc/hosts",
            "src/two/nested.rs:3:",
            "/var/tmp/bad",
        )

    def test_pure_domain_directory_split_module(self) -> None:
        ok_repo = self.make_repo("pure-domain-dir-ok")
        (ok_repo / "crates/maple-core/src/prefs.rs").unlink()
        write_file(
            ok_repo / "crates/maple-core/src/prefs/mod.rs", "mod sub;\npub fn ok() {}\n"
        )
        write_file(
            ok_repo / "crates/maple-core/src/prefs/sub.rs", "pub fn helper() -> i32 { 1 }\n"
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("pure-domain-dir-bad")
        (bad_repo / "crates/maple-core/src/prefs.rs").unlink()
        write_file(bad_repo / "crates/maple-core/src/prefs/mod.rs", "mod sub;\n")
        write_file(
            bad_repo / "crates/maple-core/src/prefs/sub.rs",
            "pub fn bad() {\n    let _ = gtk4::Application::default();\n}\n",
        )
        self.assert_checks_fail(bad_repo, "crates/maple-core/src/prefs/sub.rs:2:", "gtk4::")

        ws_bad_repo = self.make_repo("pure-domain-dir-ws-bad")
        write_file(
            ws_bad_repo / "Cargo.toml",
            '[workspace]\nmembers = ["crates/maple-core"]\n[package]\nname = "maple"\n',
        )
        write_file(
            ws_bad_repo / "crates/maple-core/Cargo.toml",
            '[package]\nname = "maple-core"\n',
        )
        (ws_bad_repo / "crates/maple-core/src/prefs.rs").unlink()
        write_file(ws_bad_repo / "crates/maple-core/src/prefs/mod.rs", "mod sub;\n")
        write_file(
            ws_bad_repo / "crates/maple-core/src/prefs/sub.rs",
            "pub fn bad() {\n    let _ = libc::getpid();\n}\n",
        )
        self.assert_checks_fail(
            ws_bad_repo, "crates/maple-core/src/prefs/sub.rs:2:", "libc::"
        )

        missing_repo = self.make_repo("pure-domain-dir-missing")
        (missing_repo / "crates/maple-core/src/prefs.rs").unlink()
        self.assert_checks_fail(
            missing_repo, "crates/maple-core/src/prefs.rs: missing pure-domain module"
        )

    def test_recording_ui_directory_split_module(self) -> None:
        repo = self.make_repo("recording-ui-dir-bad")
        write_file(
            repo / "src/ui/recording/mod.rs",
            "mod actions;\n\n#[cfg(test)]\nmod tests;\n",
        )
        write_file(
            repo / "src/ui/recording/actions.rs",
            """pub fn bad(app: &AppHandle, bx: &gtk4::Box) {
    let mut a = app.borrow_mut();
    clear_box(bx);
    a.dirty = true;
}
""",
        )
        write_file(
            repo / "src/ui/recording/tests.rs",
            """#[test]
fn allowed_in_sibling_test_file() {
    let mut a = app.borrow_mut();
    clear_box(bx);
    a.dirty = true;
}
""",
        )
        out = self.assert_checks_fail(
            repo,
            "src/ui/recording/actions.rs:3:",
            "clear_box",
        )
        self.assertNotIn("src/ui/recording/tests.rs", out)


if __name__ == "__main__":
    unittest.main()
