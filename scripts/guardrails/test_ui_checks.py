"""Tests for UI design-system, copy-limit, HelpSpec, and glossary guardrails."""

from __future__ import annotations

import shutil
import unittest

from guardrails.test_support import REPO_ROOT, TempRepoTestCase, write_file


class TestUiChecks(TempRepoTestCase):
    def test_css_color_purity(self) -> None:
        ok_repo = self.make_repo("css-ok")
        write_file(
            ok_repo / "src/ui/css.rs",
            """pub(super) const COMPONENT_CSS: &str = r#"
/* Comment mentioning #ff0000 and rgba(0,0,0,1) should be ignored */
.btn-action {
  background: transparent;
  color: var(--fg);
}
.btn-action:active {
  background: color-mix(in srgb, var(--surface-hover) 88%, black);
  border-color: color-mix(in srgb, var(--accent) 45%, white);
}
"#;
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("css-bad-hex")
        write_file(
            bad_repo / "src/ui/css.rs",
            """pub(super) const COMPONENT_CSS: &str = r#"
.btn-action {
  color: #ea9e24;
  background: rgba(0, 0, 0, 0.4);
  border-color: red;
}
@define-color foo #111111;
"#;
""",
        )
        self.assert_checks_fail(
            bad_repo,
            "raw hex color",
            "raw color function",
            "@define-color",
            "named CSS color",
        )

    def test_banned_unicode_ui_glyphs(self) -> None:
        ok_repo = self.make_repo("glyph-ok")
        write_file(
            ok_repo / "src/ui/new_panel.rs",
            """#[cfg(test)]
fn early_test_helper() -> &'static str {
    "☰ 1/2 ▾"
}

pub fn label() -> &'static str {
    "Tune · E♭ / F♯ — ready…"
}
#[cfg(test)]
mod tests {
    #[test]
    fn ignores_test_literals() {
        let _ = "▶";
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("glyph-bad")
        write_file(
            bad_repo / "src/ui/new_panel.rs",
            """pub fn label() -> &'static str {
    "Play ▶"
}
""",
        )
        self.assert_checks_fail(bad_repo, "src/ui/new_panel.rs:2:", "banned Unicode UI glyph")

        midfile_repo = self.make_repo("glyph-midfile-bad")
        write_file(
            midfile_repo / "src/ui/after_test_panel.rs",
            """#[cfg(test)]
fn early_test_helper() -> &'static str {
    "☰ test ▾"
}

pub fn label() -> &'static str {
    "Play ▶"
}
""",
        )
        out = self.assert_checks_fail(
            midfile_repo,
            "src/ui/after_test_panel.rs:7:",
            "banned Unicode UI glyph",
        )
        self.assertNotIn("src/ui/after_test_panel.rs:3:", out)

    def test_disallowed_methods_lock(self) -> None:
        bad_repo = self.make_repo("allow-bad")
        write_file(
            bad_repo / "src/ui/new_panel.rs",
            """// Attempting to bypass design system
#[allow(clippy::disallowed_methods)]
pub fn bad() {}
""",
        )
        self.assert_checks_fail(
            bad_repo,
            "src/ui/new_panel.rs:2:",
            "unauthorized #[allow(clippy::disallowed_methods)]",
        )

        legacy_repo = self.make_repo("legacy-mod-allow")
        write_file(
            legacy_repo / "src/main.rs",
            """#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod icons;
""",
        )
        self.assert_checks_fail(
            legacy_repo,
            "src/main.rs:1:",
            "unauthorized #[allow(clippy::disallowed_methods)]",
        )

        (legacy_repo / "src/main.rs").unlink()
        write_file(
            legacy_repo / "src/ui/mod.rs",
            """#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod legacy_css;
""",
        )
        self.assert_checks_fail(
            legacy_repo,
            "src/ui/mod.rs:1:",
            "unauthorized #[allow(clippy::disallowed_methods)]",
        )

    def test_help_spec_click_filler(self) -> None:
        ok_repo = self.make_repo("help-click-ok")
        write_file(
            ok_repo / "src/ui/sample.rs",
            """#[cfg(test)]
fn early_test_helper() {
    let _ = HelpSpec {
        title: "Test helper",
        shortcut: None,
        body: Some("Click to test"),
    };
}

pub fn prod() {
    let _ = HelpSpec {
        title: "Preset",
        shortcut: None,
        body: Some("Choose a Preset"),
    };
    let _ = HelpSpec {
        title: "BIAS FX 2",
        shortcut: None,
        body: Some("Instrument amp & routing · Right-click shows window"),
    };
    let _ = HelpSpec {
        title: "Metronome",
        shortcut: None,
        body: Some("Click sound & volume"),
    };
    let _ = HelpSpec {
        title: "Mute metronome",
        shortcut: None,
        body: Some("Mute click audio"),
    };
    let _ = HelpSpec {
        title: "Count-In",
        shortcut: None,
        body: Some("Plays click beats before recording starts."),
    };
    let _outside = "Hover any control · Click to run";
    // HelpSpec { title: "X", shortcut: None, body: Some("Click to open") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ignores_test_mod() {
        let _ = HelpSpec {
            title: "X",
            shortcut: None,
            body: Some("Click to test"),
        };
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("help-click-bad")
        write_file(
            bad_repo / "src/ui/sample.rs",
            """#[cfg(test)]
fn early_test_helper() {
    let _ = HelpSpec {
        title: "Ignored",
        shortcut: None,
        body: Some("Click to ignore"),
    };
}

pub fn prod() {
    let _ = HelpSpec {
        title: "Preset",
        shortcut: None,
        body: Some("Click to choose a preset"),
    };
    let _ = HelpSpec {
        title: "Remove",
        shortcut: None,
        body: Some("Click twice to detach"),
    };
}
""",
        )
        self.assert_checks_fail(
            bad_repo,
            "src/ui/sample.rs:14:",
            "src/ui/sample.rs:19:",
            "Click ...",
        )

    def test_dynamic_glossary_avoid_terms(self) -> None:
        glossary_text = """# Test Glossary

_Avoid_: A-B loop, practice loop, range
_Avoid_: Stick click, pre-roll, lead-in
_Avoid_: Recording slot
_Avoid_: wet take
_Avoid_: copy, mode, pass, queue, recording, clip
_Avoid_: widget gizmo
"""
        ok_repo = self.make_repo("glossary-ok")
        write_file(ok_repo / "GLOSSARY.md", glossary_text)
        write_file(
            ok_repo / "src/ui/css.rs",
            """pub(super) const COMPONENT_CSS: &str = r#"
.a-b-loop { color: var(--fg); }
"#;
""",
        )
        write_file(ok_repo / "src/ui/kit/classes.rs", 'pub const CLASS_LEAD_IN: &str = "lead-in";\n')
        write_file(
            ok_repo / "src/ui/sample.rs",
            """#[allow(dead_code, reason = "A-B loop")]
pub fn ok(key: &str) {
    let _ = "Loop range";
    let _ = "Count-In";
    let _ = "Recording Loop";
    let _ = "Practice Recording";
    let _ = "Copy Preset Set";
    let _ = "Help Mode";
    let _ = "New Pass";
    let _ = "Queue (3)";
    let _ = "{} CLIP";
    // A-B loop and Recording slot in comment
    eprintln!("failed to load widget gizmo");
    match key {
        "lead-in" => {}
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ignores_tests() {
        let _ = "A-B loop";
        let _ = "Recording slot";
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("glossary-bad")
        write_file(bad_repo / "GLOSSARY.md", glossary_text)
        write_file(
            bad_repo / "src/ui/sample.rs",
            """pub fn bad() -> [&'static str; 4] {
    [
        "Toggle A-B loop",
        "Adjust lead-in beats",
        "Add Recording slot",
        "Configure Widget Gizmo",
    ]
}
""",
        )
        self.assert_checks_fail(
            bad_repo,
            "src/ui/sample.rs:3:",
            "A-B loop",
            "src/ui/sample.rs:4:",
            "lead-in",
            "src/ui/sample.rs:5:",
            "Recording slot",
            "src/ui/sample.rs:6:",
            "widget gizmo",
        )

    def test_live_glossary_disambiguates_instrument_autoswitch(self) -> None:
        ok_repo = self.make_repo("instrument-autoswitch-ok")
        shutil.copy2(REPO_ROOT / "GLOSSARY.md", ok_repo / "GLOSSARY.md")
        write_file(
            ok_repo / "src/ui/sample.rs",
            'pub fn ok() -> [&\'static str; 2] {\n    ["Auto-switch", "Scene auto-switch"]\n}\n',
        )
        self.assert_checks_pass(ok_repo)

        bad_repo = self.make_repo("instrument-autoswitch-bad")
        shutil.copy2(REPO_ROOT / "GLOSSARY.md", bad_repo / "GLOSSARY.md")
        write_file(
            bad_repo / "src/ui/sample.rs",
            'pub fn bad() -> &\'static str {\n    "Toggle Instrument auto-switch"\n}\n',
        )
        self.assert_checks_fail(bad_repo, "src/ui/sample.rs:2:", "Instrument auto-switch")

    def test_ui_copy_length_guardrails(self) -> None:
        ok_repo = self.make_repo("ui-copy-ok")
        write_file(
            ok_repo / "src/ui/sample.rs",
            """#[cfg(test)]
fn early_test_copy() {
    let _ = switch_row("One two three four five six words", false, None, ctx, |_| {});
    let _ = action_btn("This action label is far too long", None, ButtonVariant::Action, None, ctx);
}

pub fn prod(label: &str) {
    let _ = kit::switch_row("One two three four five", true, None, ctx, |_| {});
    let _ = switch_row("Auto Focusrite INST & AIR", true, None, ctx, |_| {});
    let _ = switch_row("A / B / C / D / E", true, None, ctx, |_| {});
    let _ = switch_row(label, true, None, ctx, |_| {});
    let _ = switch_row(&format!("Dynamic {} {} {} {} {} {}", 1, 2, 3, 4, 5, 6), true, None, ctx, |_| {});
    // switch_row("Ignored comment with six words here", true, None, ctx, |_| {});

    let _ = action_btn("1234567890123456", None, kit::ButtonVariant::Action, None, ctx);
    let _ = action_btn("Cancel", None, ButtonVariant::Ghost, None, ctx);
    let _ = action_btn("Delete Forever!!", None, ButtonVariant::Danger, None, ctx);
    let _ = action_btn("Route to Focusrite Now", None, ButtonVariant::Primary, None, ctx);
    let _ = action_btn("Long Pill Button Label Here", None, ButtonVariant::Pill, None, ctx);
    let _ = action_btn(label, None, ButtonVariant::Action, None, ctx);
    let _ = action_btn(&format!("Very long dynamic label {}", 1), None, ButtonVariant::Ghost, None, ctx);
    // action_btn("Ignored comment action button label", None, ButtonVariant::Action, None, ctx);
}

#[cfg(test)]
mod tests {
    #[test]
    fn ignores_test_copy() {
        let _ = switch_row("Seven words inside test module are allowed", false, None, ctx, |_| {});
        let _ = action_btn("Long danger button in test module", None, ButtonVariant::Danger, None, ctx);
    }
}
""",
        )
        self.assert_checks_pass(ok_repo)

        bad_switch_repo = self.make_repo("ui-copy-bad-switch")
        write_file(
            bad_switch_repo / "src/ui/sample.rs",
            """#[cfg(test)]
fn early_test_switch() {
    let _ = switch_row("Ignored test switch label with six words", false, None, ctx, |_| {});
}

pub fn prod() {
    let _ = kit::switch_row(
        "Launch BIAS FX 2 on start",
        false,
        None,
        ctx,
        |_| {},
    );
}
""",
        )
        out = self.assert_checks_fail(bad_switch_repo, "src/ui/sample.rs:8:", "switch_row", "6 words")
        self.assertNotIn("src/ui/sample.rs:3:", out)

        bad_btn_repo = self.make_repo("ui-copy-bad-btn")
        write_file(
            bad_btn_repo / "src/ui/sample.rs",
            """#[cfg(test)]
fn early_test_btn() {
    let _ = action_btn("Ignored long test button", None, ButtonVariant::Action, None, ctx);
}

pub fn prod() {
    let _ = kit::action_btn(
        "Open Scene Editor",
        Some(UiIcon::Edit),
        kit::ButtonVariant::Action,
        None,
        ctx,
    );
    let _ = action_btn("Discard All Drafts", None, ButtonVariant::Ghost, None, ctx);
    let _ = action_btn("Delete Entire Song", None, ButtonVariant::Danger, None, ctx);
}
""",
        )
        out = self.assert_checks_fail(
            bad_btn_repo,
            "src/ui/sample.rs:8:",
            "Action",
            "17 chars",
            "src/ui/sample.rs:14:",
            "Ghost",
            "18 chars",
            "src/ui/sample.rs:15:",
            "Danger",
            "18 chars",
        )
        self.assertNotIn("src/ui/sample.rs:3:", out)

    def test_workspace_member_disallowed_methods_and_ui_scope(self) -> None:
        repo = self.make_repo("ws-member-ui-rules")
        write_file(
            repo / "Cargo.toml",
            """[workspace]
members = ["crates/maple-core"]

[package]
name = "maple"
""",
        )
        write_file(
            repo / "crates/maple-core/Cargo.toml",
            '[package]\nname = "maple-core"\n',
        )
        write_file(
            repo / "crates/maple-core/src/bad.rs",
            """// Trying to bypass disallowed_methods in a workspace member crate
#[allow(clippy::disallowed_methods)]
pub fn bad() {}
""",
        )
        # Non-UI crate files under crates/*/src/ui/ must not trigger root src/ui checks.
        write_file(
            repo / "crates/maple-core/src/ui/data.rs",
            'pub fn sym() -> &\'static str { "▶" }\n',
        )
        # Root src/ui theme check still runs in a workspace repo.
        write_file(
            repo / "src/ui/css.rs",
            'pub(super) const COMPONENT_CSS: &str = r#"\n.x { color: #123456; }\n"#;\n',
        )
        out = self.assert_checks_fail(
            repo,
            "crates/maple-core/src/bad.rs:2:",
            "unauthorized #[allow(clippy::disallowed_methods)]",
            "src/ui/css.rs:2:",
            "raw hex color",
        )
        self.assertNotIn("crates/maple-core/src/ui/data.rs", out)

    def test_sibling_test_files_ignored_by_prod_ui_checks(self) -> None:
        repo = self.make_repo("sibling-ui-tests-ok")
        write_file(
            repo / "GLOSSARY.md",
            "**Song**\n_Avoid_: track file\n",
        )
        write_file(
            repo / "src/ui/panel.rs",
            """pub fn ok() -> &'static str {
    "Ready"
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
""",
        )
        write_file(
            repo / "src/ui/panel_tests.rs",
            """#[test]
fn ui_prod_checks_skip_sibling_test_file() {
    let _ = "▶";
    let _ = "track file";
    let _ = HelpSpec { title: "Click the button to start" };
    let _ = switch_row("A very long test switch label with many words", false, None, ctx, |_| {});
    let _ = action_btn("Much Too Long For A Button", None, ButtonVariant::Action, None, ctx);
    let g = app.borrow_mut();
    other_fn(app);
    drop(g);
}
""",
        )
        self.assert_checks_pass(repo)


if __name__ == "__main__":
    unittest.main()
