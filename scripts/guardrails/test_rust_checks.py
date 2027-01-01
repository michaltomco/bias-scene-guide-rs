"""Tests for Rust architectural, Clippy-allow, spawn-safety, and cfg(unix) checks."""

from __future__ import annotations

import unittest

from guardrails.test_support import TempRepoTestCase, write_file


class TestRustChecks(TempRepoTestCase):
    def test_pure_domain_comment_only_passes(self) -> None:
        repo = self.make_repo("comment-only")
        self.assert_checks_pass(repo)

    def test_pure_domain_forbidden_dependencies_fail(self) -> None:
        cases = [
            (
                "bad-gtk",
                "src/prefs.rs",
                "pub fn bad() {\n    let _ = gtk4::Application::default();\n}\n",
                ("src/prefs.rs", ":2:", "gtk4::"),
            ),
            (
                "bad-libc",
                "src/toolbar_dropdowns.rs",
                "pub fn bad() -> i32 {\n    unsafe { libc::getpid() }\n}\n",
                ("src/toolbar_dropdowns.rs", ":2:", "libc::"),
            ),
            (
                "bad-proc",
                "src/practice_groove.rs",
                'pub fn bad() {\n    let _ = std::process::Command::new("ls");\n}\n',
                ("src/practice_groove.rs", ":11:", "std::process::Command"),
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
            ok_repo / "src/prefs.rs",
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
            bad_repo / "src/prefs.rs",
            """pub fn bad_after_quote_char() {
    let _q = '"';
    let _ = gtk4::Application::default();
}
""",
        )
        self.assert_checks_fail(bad_repo, "src/prefs.rs", ":3:", "gtk4::")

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
            ok_repo / "src/hypr.rs",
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


if __name__ == "__main__":
    unittest.main()
