"""UI design-system, copy-limit, HelpSpec, and glossary guardrails."""

from __future__ import annotations

import pathlib
import re

from .rust_scan import (
    compute_attribute_and_macro_spans,
    extract_rust_string_literals,
    extract_single_string_literal,
    find_matching_delimiter,
    is_in_spans,
    is_match_arm_pattern_literal,
    iter_free_call_args,
    strip_cfg_test_items,
    strip_rust_comments,
)

AMENDMENT_MSG = (
    "stop and ask the user to approve a Design System amendment instead of "
    "adding #[allow], raw colors, Unicode UI glyphs, or new CSS classes."
)

CSS_BLOCK_COMMENT_RE = re.compile(r"/\*.*?\*/", re.DOTALL)
CSS_COLOR_MIX_RE = re.compile(r"\bcolor-mix\s*\((?:[^()]|\([^()]*\))*\)", re.IGNORECASE)
CSS_HEX_RE = re.compile(r"#[0-9a-fA-F]{3,8}\b")
CSS_FUNC_RE = re.compile(
    r"(?<![A-Za-z0-9_-])(?:rgba?|hsla?|shade|alpha|mix)\s*\(", re.IGNORECASE
)
CSS_DEFINE_COLOR_RE = re.compile(r"@define-color\b", re.IGNORECASE)
CSS_NAMED_COLORS_RE = re.compile(
    r"(?<![A-Za-z0-9_-])("
    r"black|white|red|green|blue|gray|grey|yellow|orange|purple|pink|"
    r"cyan|magenta|brown|silver|gold|navy|teal|olive|maroon|lime|aqua|fuchsia"
    r")(?![A-Za-z0-9_-])",
    re.IGNORECASE,
)

BANNED_UI_GLYPHS = "×✕▶■⏸●☰★☆✎✓↺↻⟳▴▾▸↑↓←→⊘⚡🔔⚙🔊🔇♪♫"
BANNED_UI_GLYPHS_SET = set(BANNED_UI_GLYPHS)
STRING_LITERAL_RE = re.compile(r'r#*"(?:.|\n)*?"#*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'')

DISALLOWED_METHODS_ALLOW_RE = re.compile(
    r"#\s*\[\s*allow\s*\([^)]*\bclippy\s*::\s*disallowed_methods\b[^)]*\)\s*\]"
)
MOD_DECL_RE = re.compile(r"^(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
PERMANENT_DISALLOWED_FILES = {
    "src/theme.rs",
    "src/ui/run.rs",
    "src/ui/css.rs",
    "src/ui/kit/mod.rs",
    "src/ui/kit/classes.rs",
    "src/ui/kit/buttons.rs",
    "src/ui/kit/switch.rs",
    "src/ui/kit/sheet.rs",
    "src/ui/kit/help.rs",
}

HELP_SPEC_RE = re.compile(r"\bHelpSpec\s*\{")
HELP_CLICK_FILLER_RE = re.compile(
    r"(?<![A-Za-z0-9_-])click\s+(?!(?:sound|audio|beats?|volume)\b)",
    re.IGNORECASE,
)

SWITCH_ROW_CALL_RE = re.compile(r"\bswitch_row\s*\(")
ACTION_BTN_CALL_RE = re.compile(r"\baction_btn\s*\(")
ACTION_BTN_VARIANT_RE = re.compile(r"\bButtonVariant::(Action|Ghost|Danger)\b")
MAX_SWITCH_ROW_WORDS = 5
MAX_ACTION_BTN_CHARS = 16

GLOSSARY_AVOID_LINE_RE = re.compile(r"^\s*_Avoid_:\s*(.+?)\s*$")
GLOSSARY_AMBIGUOUS_SINGLE_WORDS = {
    "copy",
    "mode",
    "pass",
    "queue",
    "range",
    "recording",
    "clip",
}
GLOSSARY_SKIP_FILES = {
    "src/ui/css.rs",
    "src/ui/kit/classes.rs",
}


def extract_component_css(rs_source: str) -> str:
    """Extract the string body of `COMPONENT_CSS` from `src/ui/css.rs`."""
    m = re.search(r'const\s+COMPONENT_CSS\s*:\s*&str\s*=\s*r#"(.*?)"#;', rs_source, re.DOTALL)
    if m:
        return m.group(1)
    m = re.search(
        r'const\s+COMPONENT_CSS\s*:\s*&str\s*=\s*"((?:\\.|[^"\\])*)"\s*;',
        rs_source,
        re.DOTALL,
    )
    if m:
        return m.group(1)
    return ""


def check_css_color_purity(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    css_rs = repo_root / "src/ui/css.rs"
    if not css_rs.is_file():
        return
    raw = css_rs.read_text(encoding="utf-8")
    css = extract_component_css(raw)
    if not css:
        return
    stripped = CSS_BLOCK_COMMENT_RE.sub("", css)

    for label, pattern in (
        ("raw hex color", CSS_HEX_RE),
        ("raw color function", CSS_FUNC_RE),
        ("deprecated @define-color", CSS_DEFINE_COLOR_RE),
    ):
        for m in pattern.finditer(stripped):
            line_no = stripped.count("\n", 0, m.start()) + 1
            out_errors.append(
                f"src/ui/css.rs:{line_no}: forbidden {label} '{m.group(0)}' — {AMENDMENT_MSG}"
            )

    def mask_color_mix(match: re.Match[str]) -> str:
        inner = match.group(0)
        return re.sub(r"\b(?:black|white)\b", "     ", inner, flags=re.IGNORECASE)

    without_mix_bw = CSS_COLOR_MIX_RE.sub(mask_color_mix, stripped)
    for prop in re.finditer(r":([^;{}]+)", without_mix_bw):
        val = prop.group(1)
        for m in CSS_NAMED_COLORS_RE.finditer(val):
            line_no = without_mix_bw.count("\n", 0, prop.start() + 1 + m.start()) + 1
            out_errors.append(
                f"src/ui/css.rs:{line_no}: forbidden named CSS color '{m.group(0)}' — {AMENDMENT_MSG}"
            )


def check_banned_unicode_ui_glyphs(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    ui_dir = repo_root / "src/ui"
    if not ui_dir.is_dir():
        return
    for path in sorted(ui_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        no_comments = strip_rust_comments(raw, mask_literals=False)
        prod_src = strip_cfg_test_items(no_comments)
        for m in STRING_LITERAL_RE.finditer(prod_src):
            lit = m.group(0)
            for idx, ch in enumerate(lit):
                if ch in BANNED_UI_GLYPHS_SET:
                    line_no = prod_src.count("\n", 0, m.start() + idx) + 1
                    out_errors.append(
                        f"{rel}:{line_no}: banned Unicode UI glyph '{ch}' in UI literal (use UiIcon) — {AMENDMENT_MSG}"
                    )
                    break


def check_disallowed_methods_lock(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    """Enforce that `#[allow(clippy::disallowed_methods)]` only appears in permanent seam files."""
    src_dir = repo_root / "src"
    if not src_dir.is_dir():
        return
    for path in sorted(src_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        masked = strip_rust_comments(raw, mask_literals=True)
        lines = masked.splitlines()
        for match in DISALLOWED_METHODS_ALLOW_RE.finditer(masked):
            start_line = masked.count("\n", 0, match.start()) + 1
            if rel in PERMANENT_DISALLOWED_FILES:
                continue
            if rel == "src/ui/mod.rs":
                next_line = ""
                for idx in range(start_line, len(lines)):
                    cand = lines[idx].strip()
                    if cand and not cand.startswith("#["):
                        next_line = cand
                        break
                mm = MOD_DECL_RE.match(next_line)
                if mm and mm.group(1) == "kit":
                    continue
            out_errors.append(
                f"{rel}:{start_line}: unauthorized #[allow(clippy::disallowed_methods)] — {AMENDMENT_MSG}"
            )


def check_help_spec_click_filler(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    ui_dir = repo_root / "src/ui"
    if not ui_dir.is_dir():
        return
    for path in sorted(ui_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        no_comments = strip_rust_comments(raw, mask_literals=False)
        prod_src = strip_cfg_test_items(no_comments)
        for match in HELP_SPEC_RE.finditer(prod_src):
            block_start = match.start()
            block_end = find_matching_delimiter(prod_src, match.end() - 1, "{", "}")
            block = prod_src[block_start:block_end]
            for lit_start, _lit_end, content in extract_rust_string_literals(block):
                if HELP_CLICK_FILLER_RE.search(content):
                    line_no = prod_src.count("\n", 0, block_start + lit_start) + 1
                    out_errors.append(
                        f"{rel}:{line_no}: delayed-help HelpSpec copy contains 'Click ...' filler "
                        f"(use direct musician-facing present tense without 'Click ...')"
                    )


def _count_label_words(label: str) -> int:
    """Count whitespace-separated tokens containing at least one alphanumeric character."""
    return sum(1 for tok in label.split() if any(ch.isalnum() for ch in tok))


def check_ui_copy_limits(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    ui_dir = repo_root / "src/ui"
    if not ui_dir.is_dir():
        return
    for path in sorted(ui_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        no_comments = strip_rust_comments(raw, mask_literals=False)
        prod_src = strip_cfg_test_items(no_comments)

        for args in iter_free_call_args(prod_src, SWITCH_ROW_CALL_RE):
            if not args:
                continue
            arg_start, arg_text = args[0]
            label = extract_single_string_literal(arg_text)
            if label is None:
                continue
            word_count = _count_label_words(label)
            if word_count > MAX_SWITCH_ROW_WORDS:
                line_no = prod_src.count("\n", 0, arg_start) + 1
                out_errors.append(
                    f"{rel}:{line_no}: switch_row label '{label}' has {word_count} words "
                    f"(max {MAX_SWITCH_ROW_WORDS})"
                )

        for args in iter_free_call_args(prod_src, ACTION_BTN_CALL_RE):
            if len(args) < 3:
                continue
            vm = ACTION_BTN_VARIANT_RE.search(args[2][1])
            if not vm:
                continue
            variant = vm.group(1)
            arg_start, arg_text = args[0]
            label = extract_single_string_literal(arg_text)
            if label is None:
                continue
            char_len = len(label)
            if char_len > MAX_ACTION_BTN_CHARS:
                line_no = prod_src.count("\n", 0, arg_start) + 1
                out_errors.append(
                    f"{rel}:{line_no}: action_btn ({variant}) label '{label}' has {char_len} chars "
                    f"(max {MAX_ACTION_BTN_CHARS})"
                )


def parse_glossary_avoid_terms(repo_root: pathlib.Path) -> list[str]:
    glossary = repo_root / "GLOSSARY.md"
    if not glossary.is_file():
        return []
    seen = set()
    terms = []
    for line in glossary.read_text(encoding="utf-8").splitlines():
        m = GLOSSARY_AVOID_LINE_RE.match(line)
        if not m:
            continue
        for raw_term in m.group(1).split(","):
            term = raw_term.strip().strip("`*_")
            if not term:
                continue
            low = term.lower()
            if low in GLOSSARY_AMBIGUOUS_SINGLE_WORDS or low in seen:
                continue
            seen.add(low)
            terms.append(term)
    terms.sort(key=lambda t: (-len(t), t.lower()))
    return terms


def check_glossary_avoid_terms(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    terms = parse_glossary_avoid_terms(repo_root)
    if not terms:
        return
    patterns = [
        (term, re.compile(r"(?<![A-Za-z0-9_])" + re.escape(term) + r"(?![A-Za-z0-9_])", re.IGNORECASE))
        for term in terms
    ]
    ui_dir = repo_root / "src/ui"
    if not ui_dir.is_dir():
        return
    for path in sorted(ui_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        if rel in GLOSSARY_SKIP_FILES:
            continue
        raw = path.read_text(encoding="utf-8")
        no_comments = strip_rust_comments(raw, mask_literals=False)
        prod_src = strip_cfg_test_items(no_comments)
        skip_spans = compute_attribute_and_macro_spans(prod_src)
        for lit_start, lit_end, content in extract_rust_string_literals(prod_src):
            if is_in_spans(lit_start, skip_spans):
                continue
            if is_match_arm_pattern_literal(prod_src, lit_start, lit_end):
                continue
            if content.startswith("/") or content.startswith(".") or "://" in content:
                continue
            for term, pat in patterns:
                if pat.search(content):
                    line_no = prod_src.count("\n", 0, lit_start) + 1
                    out_errors.append(
                        f"{rel}:{line_no}: avoided glossary term '{term}' in UI string literal "
                        f"(use canonical term from GLOSSARY.md)"
                    )
                    break
