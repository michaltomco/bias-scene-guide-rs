"""Rust architectural, Clippy-allow, spawn-safety, and cfg(unix) parity checks."""

from __future__ import annotations

import pathlib
import re
from typing import NamedTuple

from .rust_scan import (
    CFG_TEST_RE,
    blank_spans,
    extract_single_string_literal,
    find_cfg_item_spans,
    find_matching_delimiter,
    is_free_call,
    parse_call_args,
    skip_rust_literal,
    strip_cfg_test_items,
    strip_rust_comments,
)

# Explicit, extensible list of pure-domain modules forbidden from depending on
# GTK4, raw libc, or direct OS command spawning.
PURE_DOMAIN_MODULES: tuple[str, ...] = (
    "src/audio_codec.rs",
    "src/audio_settings.rs",
    "src/instrument_detection.rs",
    "src/lick_library.rs",
    "src/playback_coordinator.rs",
    "src/practice_groove.rs",
    "src/practice_rec.rs",
    "src/practice_routine.rs",
    "src/prefs.rs",
    "src/rec_controller.rs",
    "src/recall_buffer.rs",
    "src/repertoire.rs",
    "src/retune.rs",
    "src/setup_session.rs",
    "src/song_bundle.rs",
    "src/tab_sync.rs",
    "src/tabs_session.rs",
    "src/tabs_sourcing.rs",
    "src/theme.rs",
    "src/toolbar_dropdowns.rs",
)

FORBIDDEN_PATTERNS = [
    re.compile(r"\bgtk4::"),
    re.compile(r"\buse\s+(?:::)?gtk4(?:\s|;|::|\{)"),
    re.compile(r"\bextern\s+crate\s+gtk4\b"),
    re.compile(r"\blibc::"),
    re.compile(r"\buse\s+(?:::)?libc(?:\s|;|::|\{)"),
    re.compile(r"\bextern\s+crate\s+libc\b"),
    re.compile(r"\bstd::process::Command\b"),
    re.compile(r"\bprocess::Command\b"),
    re.compile(r"\buse\s+(?:::)?std::process(?:\s|;|::|\{)"),
]

INNER_CLIPPY_ALLOW_RE = re.compile(
    r"#\s*!\s*\[\s*allow\s*\([^)]*\bclippy\s*::[^)]*\)\s*\]"
)
OUTER_CLIPPY_ALLOW_RE = re.compile(
    r"#\s*\[\s*allow\s*\([^)]*\bclippy\s*::[^)]*\)\s*\]"
)

DETACHED_SPAWN_FILES = {
    "src/hypr.rs",
    "src/ui/tabs_drawer.rs",
}
SPAWN_CALL_RE = re.compile(r"\.\s*spawn\s*\(\s*\)")

CFG_UNIX_RE = re.compile(r"#\s*\[\s*cfg\s*\(\s*unix\s*\)\s*\]")
CFG_UNIX_ITEM_RE = re.compile(
    r"#\s*\[\s*cfg\s*\(\s*(?:unix|all\s*\([^)]*\bunix\b[^)]*\)|not\s*\(\s*windows\s*\))\s*\)\s*\]"
)
UNIX_TEST_PATH_CALL_RE = re.compile(
    r"\b(?:(?:std::path::)?(?:PathBuf::from|Path::new)|(?:Option::)?Some)\s*\("
)
UNIX_ROOT_PATH_RE = re.compile(r"^/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._+@~ -]*)*$")
CFG_WINDOWS_RE = re.compile(r"#\s*\[\s*cfg\s*\(\s*windows\s*\)\s*\]")
LEADING_RETURN_RE = re.compile(r"\breturn\b")
BLOCK_STMT_START_RE = re.compile(
    r"(?:if|else|match|for|while|loop|unsafe|async|fn|struct|enum|impl|mod|const|type)\b"
)
MODULE_ALLOW_DEAD_CODE_RE = re.compile(
    r"#\s*!\s*\[\s*allow\s*\([^)]*\bdead_code\b[^)]*\)\s*\]"
)
FN_DEF_RE = re.compile(
    r"(?:^[ \t]*)(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*[<\(]",
    re.MULTILINE,
)
ALLOW_DEAD_CODE_ATTR_RE = re.compile(
    r"#\s*\[\s*(?:allow|cfg_attr)\s*\([^]]*\bdead_code\b[^]]*\)\s*\]"
)


class _FileScanInfo(NamedTuple):
    rel: str
    prod: str
    non_unix: str
    unix_spans: list[tuple[int, int]]
    allows_dead: bool


def check_pure_domain_modules(
    repo_root: pathlib.Path,
    modules: list[str] | tuple[str, ...],
    out_errors: list[str],
) -> None:
    for rel in modules:
        path = repo_root / rel
        if not path.is_file():
            out_errors.append(f"{rel}: missing pure-domain module")
            continue
        raw = path.read_text(encoding="utf-8")
        stripped = strip_rust_comments(raw)
        for line_no, line in enumerate(stripped.splitlines(), start=1):
            for pattern in FORBIDDEN_PATTERNS:
                match = pattern.search(line)
                if match:
                    out_errors.append(
                        f"{rel}:{line_no}: forbidden dependency '{match.group(0)}' in pure-domain module"
                    )
                    break


def check_inner_clippy_allows(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    src_dir = repo_root / "src"
    if not src_dir.is_dir():
        return
    for path in sorted(src_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        masked = strip_rust_comments(raw, mask_literals=True)
        for match in INNER_CLIPPY_ALLOW_RE.finditer(masked):
            line_no = masked.count("\n", 0, match.start()) + 1
            snippet = " ".join(match.group(0).split())
            out_errors.append(
                f"{rel}:{line_no}: forbidden inner Clippy allow attribute '{snippet}'"
            )


def _has_non_doc_comment_text(line: str, preceding: bool = False) -> bool:
    """Return True if `line` contains a non-empty non-doc `//` or `/* ... */` comment."""
    if preceding:
        stripped = line.strip()
        if stripped.startswith("//"):
            if stripped.startswith("///") or stripped.startswith("//!"):
                return False
            return bool(stripped[2:].strip())
        if stripped.startswith("/*"):
            if stripped.startswith("/**") or stripped.startswith("/*!"):
                return False
            inner = stripped[2:]
            end = inner.find("*/")
            if end >= 0:
                inner = inner[:end]
            return bool(inner.strip())
        return False

    i = 0
    n = len(line)
    last_close_bracket = -1
    while i < n:
        ch = line[i]
        if ch == '"':
            i += 1
            while i < n:
                if line[i] == "\\" and i + 1 < n:
                    i += 2
                    continue
                if line[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        if ch == "/" and i + 1 < n and line[i + 1] in ("/", "*"):
            if last_close_bracket < 0:
                return False
            if line[i + 1] == "/":
                if line[i:].startswith("///") or line[i:].startswith("//!"):
                    return False
                return bool(line[i + 2 :].strip())
            if line[i:].startswith("/**") or line[i:].startswith("/*!"):
                return False
            inner = line[i + 2 :]
            end = inner.find("*/")
            if end >= 0:
                inner = inner[:end]
            return bool(inner.strip())
        if ch == "]":
            last_close_bracket = i
        i += 1
    return False


def has_outer_allow_justification(
    raw_lines: list[str], start_line: int, end_line: int
) -> bool:
    """Return True if an outer Clippy allow attribute has a justification comment."""
    if 1 <= end_line <= len(raw_lines):
        if _has_non_doc_comment_text(raw_lines[end_line - 1], preceding=False):
            return True
    if start_line >= 2 and start_line - 2 < len(raw_lines):
        if _has_non_doc_comment_text(raw_lines[start_line - 2], preceding=True):
            return True
    return False


def check_outer_clippy_allows(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    src_dir = repo_root / "src"
    if not src_dir.is_dir():
        return
    for path in sorted(src_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        raw_lines = raw.splitlines()
        masked = strip_rust_comments(raw, mask_literals=True)
        for match in OUTER_CLIPPY_ALLOW_RE.finditer(masked):
            start_line = masked.count("\n", 0, match.start()) + 1
            end_line = masked.count("\n", 0, match.end() - 1) + 1
            if not has_outer_allow_justification(raw_lines, start_line, end_line):
                snippet = " ".join(match.group(0).split())
                out_errors.append(
                    f"{rel}:{start_line}: outer Clippy allow attribute '{snippet}' requires a brief justification comment"
                )


def check_spawn_parent_death(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    src_dir = repo_root / "src"
    if not src_dir.is_dir():
        return
    for path in sorted(src_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        if rel in DETACHED_SPAWN_FILES:
            continue
        raw = path.read_text(encoding="utf-8")
        masked = strip_rust_comments(raw, mask_literals=True)
        prod_src = strip_cfg_test_items(masked)
        first_spawn = SPAWN_CALL_RE.search(prod_src)
        if not first_spawn:
            continue
        if (
            "PR_SET_PDEATHSIG" in prod_src
            or "configure_parent_death_sigterm" in prod_src
        ):
            continue
        line_no = prod_src.count("\n", 0, first_spawn.start()) + 1
        out_errors.append(
            f"{rel}:{line_no}: subprocess .spawn() missing PR_SET_PDEATHSIG cleanup "
            f"(call crate::util::configure_parent_death_sigterm(&mut cmd) or add to DETACHED_SPAWN_FILES)"
        )


def _preceding_outer_attrs(source: str, pos: int) -> str:
    """Return the contiguous outer `#[...]` attributes immediately preceding `pos`."""
    idx = pos
    attrs: list[str] = []
    while idx > 0:
        while idx > 0 and source[idx - 1].isspace():
            idx -= 1
        if idx == 0 or source[idx - 1] != "]":
            break
        depth = 0
        j = idx - 1
        while j >= 0:
            if source[j] == "]":
                depth += 1
            elif source[j] == "[":
                depth -= 1
                if depth == 0:
                    break
            j -= 1
        if j <= 0 or source[j - 1] != "#":
            break
        attrs.append(source[j - 1 : idx])
        idx = j - 1
    return "\n".join(reversed(attrs))


def _has_cfg_gate_attr(attrs: str) -> bool:
    for m in re.finditer(r"#\s*\[\s*cfg\s*\(", attrs):
        end = find_matching_delimiter(attrs, m.end() - 1, "(", ")")
        inner = attrs[m.end() : end - 1]
        if re.search(r"\b(?:unix|windows|test)\b", inner):
            return True
    return bool(ALLOW_DEAD_CODE_ATTR_RE.search(attrs))


def check_cfg_unix_dead_code(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    """Flag un-gated helpers only referenced from `#[cfg(unix)]` production blocks (and tests)."""
    src_dir = repo_root / "src"
    if not src_dir.is_dir():
        return
    file_info: list[_FileScanInfo] = []
    for path in sorted(src_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        masked = strip_rust_comments(raw, mask_literals=True)
        prod = strip_cfg_test_items(masked)
        unix_spans = find_cfg_item_spans(prod, CFG_UNIX_RE)
        non_unix = blank_spans(prod, unix_spans)
        allows_dead = bool(MODULE_ALLOW_DEAD_CODE_RE.search(prod))
        file_info.append(_FileScanInfo(rel, prod, non_unix, unix_spans, allows_dead))

    for info in file_info:
        if info.allows_dead or not info.unix_spans:
            continue
        unix_text = "\n".join(info.prod[s:e] for s, e in info.unix_spans)
        for match in FN_DEF_RE.finditer(info.non_unix):
            name = match.group(1)
            if name == "main":
                continue
            attrs = _preceding_outer_attrs(info.non_unix, match.start())
            if _has_cfg_gate_attr(attrs):
                continue
            name_re = re.compile(r"\b" + re.escape(name) + r"\b")
            if not name_re.search(unix_text):
                continue
            other_in_file = info.non_unix[: match.start()] + info.non_unix[match.end() :]
            if name_re.search(other_in_file):
                continue
            if any(
                name_re.search(other.non_unix)
                for other in file_info
                if other.rel != info.rel
            ):
                continue
            line_no = info.non_unix.count("\n", 0, match.start(1)) + 1
            out_errors.append(
                f"{info.rel}:{line_no}: helper fn '{name}' is only referenced from cfg(unix) blocks "
                f"(and tests); gate it with #[cfg(unix)] or #[cfg(any(unix, test))]"
            )


def _update_delimiter_depths(
    ch: str, brace_depth: int, paren_depth: int, bracket_depth: int
) -> tuple[int, int, int]:
    """Update `(brace_depth, paren_depth, bracket_depth)` for a single delimiter char."""
    if ch == "(":
        paren_depth += 1
    elif ch == ")":
        paren_depth = max(0, paren_depth - 1)
    elif ch == "[":
        bracket_depth += 1
    elif ch == "]":
        bracket_depth = max(0, bracket_depth - 1)
    elif ch == "{":
        brace_depth += 1
    elif ch == "}":
        brace_depth = max(0, brace_depth - 1)
    return brace_depth, paren_depth, bracket_depth


def _find_fn_body_brace(source: str, match_end: int, limit: int) -> int | None:
    """Return the index of the opening `{` of a `fn` body starting from `FN_DEF_RE`'s end."""
    i = match_end - 1
    if i >= limit:
        return None
    if source[i] == "<":
        angle_depth = 1
        i += 1
        while i < limit and angle_depth > 0:
            sk = skip_rust_literal(source, i)
            if sk > i:
                i = sk
                continue
            if source[i] == "<":
                angle_depth += 1
            elif source[i] == ">":
                angle_depth -= 1
            i += 1
        while i < limit and source[i].isspace():
            i += 1
        if i >= limit or source[i] != "(":
            return None
    if source[i] != "(":
        return None
    i = find_matching_delimiter(source, i, "(", ")")
    brace_depth = 0
    paren_depth = 0
    bracket_depth = 0
    while i < limit:
        sk = skip_rust_literal(source, i)
        if sk > i:
            i = sk
            continue
        ch = source[i]
        at_top = paren_depth == 0 and bracket_depth == 0 and brace_depth == 0
        if ch == "{" and at_top:
            return i
        if ch == ";" and at_top:
            return None
        brace_depth, paren_depth, bracket_depth = _update_delimiter_depths(
            ch, brace_depth, paren_depth, bracket_depth
        )
        i += 1
    return None


def _last_top_level_statement(
    source: str, body_start: int, body_end: int
) -> tuple[int, str] | None:
    """Return `(start_offset, stripped_text)` for the last non-empty top-level statement."""
    last_stmt: tuple[int, str] | None = None
    stmt_start = body_start
    brace_depth = 0
    paren_depth = 0
    bracket_depth = 0

    def _record(start: int, end: int) -> None:
        nonlocal last_stmt
        seg = source[start:end]
        stripped = seg.strip()
        if stripped:
            lead = len(seg) - len(seg.lstrip())
            last_stmt = (start + lead, stripped)

    i = body_start
    while i < body_end:
        sk = skip_rust_literal(source, i)
        if sk > i:
            i = sk
            continue
        ch = source[i]
        brace_depth, paren_depth, bracket_depth = _update_delimiter_depths(
            ch, brace_depth, paren_depth, bracket_depth
        )
        at_top = brace_depth == 0 and paren_depth == 0 and bracket_depth == 0
        if ch == "}" and at_top:
            seg_stripped = source[stmt_start : i + 1].lstrip()
            nxt = i + 1
            while nxt < body_end and source[nxt].isspace():
                nxt += 1
            next_is_semi = nxt < body_end and source[nxt] == ";"
            if BLOCK_STMT_START_RE.match(seg_stripped) and not next_is_semi:
                _record(stmt_start, i + 1)
                stmt_start = i + 1
        elif ch == ";" and at_top:
            _record(stmt_start, i + 1)
            stmt_start = i + 1
        i += 1

    _record(stmt_start, body_end)
    return last_stmt


def _skip_leading_outer_attrs(
    source: str, start: int, limit: int
) -> tuple[int, str]:
    """Skip contiguous outer `#[...]` attributes starting at `start` and return `(end_offset, attrs_text)`."""
    i = start
    parts: list[str] = []
    while i < limit:
        while i < limit and source[i].isspace():
            i += 1
        if source.startswith("#[", i):
            end = find_matching_delimiter(source, i + 1, "[", "]")
            parts.append(source[i:end])
            i = end
        else:
            break
    return i, "\n".join(parts)


def check_windows_needless_return(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    """Flag needless trailing `return ...;` statements inside `#[cfg(windows)]` blocks/fns."""
    src_dir = repo_root / "src"
    if not src_dir.is_dir():
        return
    for path in sorted(src_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        masked = strip_rust_comments(raw, mask_literals=True)
        checked_braces: set[int] = set()
        for span_start, span_end in find_cfg_item_spans(masked, CFG_WINDOWS_RE):
            bodies: list[int] = []

            attr_match = CFG_WINDOWS_RE.match(masked, span_start)
            if attr_match:
                i, _ = _skip_leading_outer_attrs(masked, attr_match.end(), span_end)
                if i < span_end and masked[i] == "{":
                    bodies.append(i)

            for fn_match in FN_DEF_RE.finditer(masked, span_start, span_end):
                brace_idx = _find_fn_body_brace(masked, fn_match.end(), span_end)
                if brace_idx is not None:
                    bodies.append(brace_idx)

            for brace_idx in bodies:
                if brace_idx in checked_braces:
                    continue
                checked_braces.add(brace_idx)
                close_idx = find_matching_delimiter(masked, brace_idx, "{", "}")
                last = _last_top_level_statement(masked, brace_idx + 1, close_idx - 1)
                if last is None:
                    continue
                stmt_start, stmt_text = last
                if LEADING_RETURN_RE.match(stmt_text) and stmt_text.endswith(";"):
                    line_no = masked.count("\n", 0, stmt_start) + 1
                    out_errors.append(
                        f"{rel}:{line_no}: needless trailing return inside cfg(windows) block; "
                        f"remove 'return' and the trailing ';'"
                    )


def _leading_outer_attrs_in_span(source: str, start: int, limit: int) -> str:
    """Return contiguous outer `#[...]` attributes starting at `start`."""
    _, attrs = _skip_leading_outer_attrs(source, start, limit)
    return attrs


def check_ungated_unix_test_paths(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    """Flag un-gated Unix root-path literals passed to PathBuf::from/Path::new/Some in tests."""
    src_dir = repo_root / "src"
    if not src_dir.is_dir():
        return
    for path in sorted(src_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        raw = path.read_text(encoding="utf-8")
        stripped = strip_rust_comments(raw, mask_literals=False)
        for span_start, span_end in find_cfg_item_spans(
            stripped, CFG_TEST_RE, allow_field=True
        ):
            outer_attrs = (
                _preceding_outer_attrs(stripped, span_start)
                + "\n"
                + _leading_outer_attrs_in_span(stripped, span_start, span_end)
            )
            if CFG_UNIX_ITEM_RE.search(outer_attrs):
                continue
            span_src = stripped[span_start:span_end]
            unix_subspans = find_cfg_item_spans(
                span_src, CFG_UNIX_ITEM_RE, allow_field=True
            )
            test_src = blank_spans(span_src, unix_subspans)
            for match in UNIX_TEST_PATH_CALL_RE.finditer(test_src):
                if not is_free_call(test_src, match.start()):
                    continue
                args = parse_call_args(test_src, match.end() - 1)
                if len(args) != 1:
                    continue
                arg_offset, arg_text = args[0]
                lit = extract_single_string_literal(arg_text)
                if lit is None or not UNIX_ROOT_PATH_RE.match(lit):
                    continue
                line_no = stripped.count("\n", 0, span_start + arg_offset) + 1
                out_errors.append(
                    f"{rel}:{line_no}: un-gated Unix root-path literal '{lit}' in #[cfg(test)]; "
                    f"derive platform-absolute paths from std::env::temp_dir() or gate the test with #[cfg(unix)]"
                )
