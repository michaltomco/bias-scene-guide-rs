"""Rust architectural, Clippy-allow, spawn-safety, and cfg(unix) parity checks."""

from __future__ import annotations

import pathlib
import re
from typing import NamedTuple

from .rust_scan import (
    blank_spans,
    find_cfg_item_spans,
    find_matching_delimiter,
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
    "src/tab_info.rs",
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
