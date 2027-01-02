"""Rust architectural, Clippy-allow, spawn-safety, and cfg(unix) parity checks."""

from __future__ import annotations

import pathlib
import re
from collections.abc import Callable
from typing import NamedTuple

from .rust_scan import (
    CFG_TEST_RE,
    FN_DEF_PREFIX_RE,
    RUST_LITERAL_TOKEN,
    ScanContext,
    blank_spans,
    extract_single_string_literal,
    find_cfg_item_spans,
    find_matching_delimiter,
    is_free_call,
    is_in_spans,
    parse_call_args,
    preceding_outer_attrs_text,
    skip_rust_literal,
)

# Explicit, extensible list of pure-domain modules forbidden from depending on
# GTK4, raw libc, or direct OS command spawning.
PURE_DOMAIN_MODULES: tuple[str, ...] = (
    "crates/maple-core/src/app_state.rs",
    "crates/maple-core/src/audio_codec.rs",
    "crates/maple-core/src/audio_settings.rs",
    "crates/maple-core/src/count_in.rs",
    "crates/maple-core/src/instrument_detection.rs",
    "crates/maple-core/src/lick_library.rs",
    "crates/maple-core/src/playback_coordinator.rs",
    "crates/maple-core/src/practice_groove.rs",
    "crates/maple-core/src/practice_rec.rs",
    "crates/maple-core/src/practice_routine.rs",
    "crates/maple-core/src/prefs.rs",
    "crates/maple-core/src/rec_controller.rs",
    "crates/maple-core/src/recall_buffer.rs",
    "crates/maple-core/src/repertoire.rs",
    "crates/maple-core/src/retune.rs",
    "crates/maple-core/src/setup_session.rs",
    "crates/maple-core/src/song_bundle.rs",
    "crates/maple-core/src/tab_info.rs",
    "crates/maple-core/src/tab_sync.rs",
    "crates/maple-core/src/tab_timing.rs",
    "crates/maple-core/src/tabs_session.rs",
    "crates/maple-core/src/tabs_sourcing.rs",
    "crates/maple-core/src/theme.rs",
    "crates/maple-core/src/toolbar_dropdowns.rs",
    "crates/maple-core/src/tuner_session.rs",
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
    "crates/maple-core/src/hypr.rs",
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
CFG_ALL_TEST_UNIX_RE = re.compile(
    r"#\s*\[\s*cfg\s*\(\s*all\s*\(\s*(?:test\s*,\s*unix|unix\s*,\s*test)\s*\)\s*\)\s*\]"
)
CFG_UNIX_OR_ALL_TEST_UNIX_RE = re.compile(
    r"#\s*\[\s*cfg\s*\(\s*(?:unix|all\s*\(\s*(?:test\s*,\s*unix|unix\s*,\s*test)\s*\))\s*\)\s*\]"
)
TEST_ATTR_RE = re.compile(r"#\s*\[\s*(?:[A-Za-z_][A-Za-z0-9_]*::)*test\s*\]")
ITEM_DEF_RE = re.compile(
    r"(?:^[ \t]*)(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?"
    r"(?:fn|struct|enum|const|static|mod|type)\s+([A-Za-z_][A-Za-z0-9_]*)\b",
    re.MULTILINE,
)
USE_STMT_RE = re.compile(
    r"(?:^[ \t]*)(?:pub(?:\s*\([^)]*\))?\s+)?use\s+",
    re.MULTILINE,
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
ALLOW_UNUSED_IMPORTS_ATTR_RE = re.compile(
    r"#\s*\[\s*(?:allow|cfg_attr)\s*\([^]]*\bunused_imports\b[^]]*\)\s*\]"
)
MODULE_ALLOW_UNUSED_IMPORTS_RE = re.compile(
    r"#\s*!\s*\[\s*allow\s*\([^)]*\bunused_imports\b[^)]*\)\s*\]"
)
USE_DECL_RE = re.compile(r"^[ \t]*(pub(?:\s*\([^)]*\))?\s+)?use\s+([^;]+);", re.MULTILINE)


_IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


class _FileScanInfo(NamedTuple):
    rel: str
    prod: str
    non_unix: str
    non_unix_idents: frozenset[str]
    unix_spans: list[tuple[int, int]]
    impl_trait_spans: list[tuple[int, int]]
    allows_dead: bool


def _has_ident_ref(text: str, name_re: re.Pattern[str], *, ignore_methods: bool) -> bool:
    """Return True if `name_re` matches in `text` (excluding `.name` / `fn name` when `ignore_methods`)."""
    for m in name_re.finditer(text):
        if ignore_methods:
            j = m.start() - 1
            while j >= 0 and text[j].isspace():
                j -= 1
            if j >= 0 and text[j] == ".":
                continue
            if FN_DEF_PREFIX_RE.search(text, max(0, m.start() - 32), m.start()):
                continue
        return True
    return False


class _BorrowGuard(NamedTuple):
    guard: str
    handle: str
    method: str
    line: int


LET_BORROW_RE = re.compile(
    r"\blet\s+(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*(?::[^=;]+)?=\s*"
    r"(?:&\s*(?:mut\s+)?)?([A-Za-z_][A-Za-z0-9_]*)\s*\.\s*(borrow_mut|borrow)\s*\(\s*\)\s*;"
)
DROP_CALL_RE = re.compile(
    r"(?:(?:std|core)::mem::)?drop\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)"
)
CALL_NAME_RE = re.compile(r"([A-Za-z_][A-Za-z0-9_]*)\s*$")
NON_CALL_KEYWORDS = frozenset(
    {
        "if",
        "else",
        "while",
        "for",
        "match",
        "return",
        "let",
        "fn",
        "struct",
        "enum",
        "type",
        "where",
        "in",
        "as",
        "ref",
        "mut",
        "pub",
        "impl",
        "trait",
        "const",
        "static",
        "unsafe",
        "async",
        "move",
        "loop",
        "break",
        "continue",
        "mod",
        "use",
        "crate",
        "super",
        "drop",
    }
)
SAFE_CLONE_CALL_RE = re.compile(r"(?:(?:std|alloc)::rc::)?Rc::clone\s*$")

RECORDING_UI_REBUILD_HELPERS: frozenset[str] = frozenset(
    {
        "rebuild_rec_takes",
        "rebuild_rec_takes_inner",
        "rebuild_rec_slot_pills",
        "rebuild_rec_slot_pills_inner",
        "sync_rec_slot_entries",
        "sync_rec_slot_entries_inner",
        "refresh_rec_tabs",
        "refresh_rec_tabs_inner",
        "refresh_rec_tabs_borrowed",
        "select_rec_slot",
        "select_rec_slot_inner",
        "refresh_rec_controls_app",
        "refresh_rec_layout_app",
        "refresh_rec_layout",
        "refresh_rec_btn_app",
        "set_rec_scene_picker_open",
        "set_rec_status_app",
        "load_rec_slots_for_song",
        "clear_box",
    }
)
RECORDING_UI_BOX_CLEAR_METHODS: frozenset[str] = frozenset({"remove_all"})
DEFERRED_CALLBACK_FREE_CALLS: frozenset[str] = frozenset(
    {
        "idle_add_local",
        "idle_add_local_once",
        "timeout_add_local",
        "timeout_add_local_once",
    }
)
DEFERRED_CALLBACK_METHODS: frozenset[str] = frozenset({"add_tick_callback"})


def check_pure_domain_modules(
    repo_root: pathlib.Path,
    modules: list[str] | tuple[str, ...],
    out_errors: list[str],
    *,
    ctx: ScanContext | None = None,
) -> None:
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for rel in modules:
        cand = repo_root / rel
        matched: list[pathlib.Path] = []
        seen: set[pathlib.Path] = set()
        if cand.is_file():
            resolved = cand.resolve()
            if resolved not in seen:
                seen.add(resolved)
                matched.append(cand)
        dir_cand = cand.with_suffix("") if cand.suffix == ".rs" else cand
        if dir_cand.is_dir():
            for sub in sorted(dir_cand.rglob("*.rs")):
                resolved = sub.resolve()
                if resolved not in seen:
                    seen.add(resolved)
                    matched.append(sub)
        if not matched:
            out_errors.append(f"{rel}: missing pure-domain module")
            continue
        for path in matched:
            path_rel = path.relative_to(repo_root).as_posix()
            stripped = scan.stripped(path)
            for line_no, line in enumerate(stripped.splitlines(), start=1):
                for pattern in FORBIDDEN_PATTERNS:
                    match = pattern.search(line)
                    if match:
                        out_errors.append(
                            f"{path_rel}:{line_no}: forbidden dependency '{match.group(0)}' in pure-domain module"
                        )
                        break


def check_inner_clippy_allows(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in scan.iter_rs_files("src"):
        rel = path.relative_to(repo_root).as_posix()
        masked = scan.masked(path)
        for match in INNER_CLIPPY_ALLOW_RE.finditer(masked):
            line_no = scan.line_no(masked, match.start())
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


def check_outer_clippy_allows(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in scan.iter_rs_files("src"):
        rel = path.relative_to(repo_root).as_posix()
        masked = scan.masked(path)
        raw_lines: list[str] | None = None
        for match in OUTER_CLIPPY_ALLOW_RE.finditer(masked):
            if raw_lines is None:
                raw_lines = scan.read_lines(path)
            start_line = scan.line_no(masked, match.start())
            end_line = scan.line_no(masked, match.end() - 1)
            if not has_outer_allow_justification(raw_lines, start_line, end_line):
                snippet = " ".join(match.group(0).split())
                out_errors.append(
                    f"{rel}:{start_line}: outer Clippy allow attribute '{snippet}' requires a brief justification comment"
                )


def check_spawn_parent_death(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in scan.iter_rs_files("src"):
        rel = path.relative_to(repo_root).as_posix()
        if rel in DETACHED_SPAWN_FILES:
            continue
        prod_src = scan.masked_prod(path)
        first_spawn = SPAWN_CALL_RE.search(prod_src)
        if not first_spawn:
            continue
        if (
            "PR_SET_PDEATHSIG" in prod_src
            or "configure_parent_death_sigterm" in prod_src
        ):
            continue
        line_no = scan.line_no(prod_src, first_spawn.start())
        out_errors.append(
            f"{rel}:{line_no}: subprocess .spawn() missing PR_SET_PDEATHSIG cleanup "
            f"(call crate::util::configure_parent_death_sigterm(&mut cmd) or add to DETACHED_SPAWN_FILES)"
        )


def _preceding_outer_attrs(source: str, pos: int) -> str:
    """Return the contiguous outer `#[...]` attributes immediately preceding `pos`."""
    _, attrs = preceding_outer_attrs_text(source, pos)
    return attrs


def _has_cfg_gate_attr(attrs: str) -> bool:
    for m in re.finditer(r"#\s*\[\s*cfg\s*\(", attrs):
        end = find_matching_delimiter(attrs, m.end() - 1, "(", ")")
        inner = attrs[m.end() : end - 1]
        if re.search(r"\b(?:unix|windows|test)\b", inner):
            return True
    return bool(ALLOW_DEAD_CODE_ATTR_RE.search(attrs))


def check_cfg_unix_dead_code(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Flag un-gated helpers only referenced from `#[cfg(unix)]` production blocks (and tests)."""
    scan = ctx if ctx is not None else ScanContext(repo_root)
    files = scan.iter_rs_files("src")
    if not files:
        return
    file_info: list[_FileScanInfo] = []
    for path in files:
        rel = path.relative_to(repo_root).as_posix()
        prod = scan.masked_prod(path)
        unix_spans = scan.cfg_spans(prod, CFG_UNIX_RE)
        non_unix = blank_spans(prod, unix_spans)
        non_unix_idents = frozenset(_IDENT_RE.findall(non_unix))
        impl_trait_spans = scan.impl_or_trait_spans(prod)
        allows_dead = bool(MODULE_ALLOW_DEAD_CODE_RE.search(prod))
        file_info.append(
            _FileScanInfo(
                rel, prod, non_unix, non_unix_idents, unix_spans, impl_trait_spans, allows_dead
            )
        )

    all_unix_text = "\n".join(
        info.prod[s:e] for info in file_info for s, e in info.unix_spans
    )
    if not all_unix_text:
        return
    all_unix_idents = frozenset(_IDENT_RE.findall(all_unix_text))

    for info in file_info:
        if info.allows_dead:
            continue
        for match in FN_DEF_RE.finditer(info.non_unix):
            name = match.group(1)
            if name == "main" or name not in all_unix_idents:
                continue
            attrs = _preceding_outer_attrs(info.non_unix, match.start())
            if _has_cfg_gate_attr(attrs):
                continue
            is_free_fn = not is_in_spans(match.start(), info.impl_trait_spans)
            name_re = re.compile(r"\b" + re.escape(name) + r"\b")
            if not _has_ident_ref(all_unix_text, name_re, ignore_methods=is_free_fn):
                continue
            other_in_file = info.non_unix[: match.start()] + info.non_unix[match.end() :]
            if _has_ident_ref(other_in_file, name_re, ignore_methods=is_free_fn):
                continue
            if any(
                name in other.non_unix_idents
                and _has_ident_ref(other.non_unix, name_re, ignore_methods=is_free_fn)
                for other in file_info
                if other.rel != info.rel
            ):
                continue
            line_no = scan.line_no(info.non_unix, match.start(1))
            out_errors.append(
                f"{info.rel}:{line_no}: helper fn '{name}' is only referenced from cfg(unix) blocks "
                f"(and tests); gate it with #[cfg(unix)] or #[cfg(any(unix, test))]"
            )


def _extract_use_imported_names(tree: str) -> list[str]:
    """Return local identifiers imported by a Rust `use` path expression (skipping `*`)."""
    ident_re = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
    names: list[str] = []

    def _split_top_level(text: str) -> list[str]:
        parts: list[str] = []
        depth = 0
        start = 0
        for idx, ch in enumerate(text):
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth = max(0, depth - 1)
            elif ch == "," and depth == 0:
                parts.append(text[start:idx])
                start = idx + 1
        parts.append(text[start:])
        return parts

    def _add_ident(ident: str) -> None:
        if ident != "_" and ident_re.fullmatch(ident):
            names.append(ident)

    def _walk(prefix: str, expr: str) -> None:
        item = expr.strip()
        if not item:
            return
        if "{" in item:
            brace_open = item.index("{")
            brace_close = find_matching_delimiter(item, brace_open, "{", "}")
            sub_prefix = item[:brace_open].strip().rstrip(":")
            if prefix and sub_prefix:
                full_prefix = f"{prefix}::{sub_prefix}"
            else:
                full_prefix = sub_prefix or prefix
            inner = item[brace_open + 1 : brace_close - 1]
            for part in _split_top_level(inner):
                _walk(full_prefix, part)
            return
        if item == "*":
            return
        alias_m = re.search(r"\bas\s+([A-Za-z_][A-Za-z0-9_]*)\s*$", item)
        if alias_m:
            _add_ident(alias_m.group(1))
            return
        if item == "self":
            if prefix:
                _add_ident(prefix.rsplit("::", 1)[-1].strip())
            return
        _add_ident(item.rsplit("::", 1)[-1].strip())

    _walk("", tree)
    return names


def _check_scope_unix_imports(
    rel: str,
    scope_src: str,
    base_offset: int,
    full_masked: str,
    out_errors: list[str],
    *,
    scan: ScanContext,
    unix_spans: list[tuple[int, int]] | None = None,
) -> None:
    if MODULE_ALLOW_UNUSED_IMPORTS_RE.search(scope_src):
        return
    if unix_spans is None:
        unix_spans = scan.cfg_spans(scope_src, CFG_UNIX_RE)
    if not unix_spans:
        return
    unix_text = "\n".join(scope_src[s:e] for s, e in unix_spans)
    non_unix = blank_spans(scope_src, unix_spans)

    for match in USE_DECL_RE.finditer(non_unix):
        if match.group(1):
            # pub / pub(...) use re-exports may be used externally.
            continue
        attrs = _preceding_outer_attrs(non_unix, match.start())
        if _has_cfg_gate_attr(attrs) or ALLOW_UNUSED_IMPORTS_ATTR_RE.search(attrs):
            continue
        names = _extract_use_imported_names(match.group(2))
        if not names:
            continue
        other_non_unix = non_unix[: match.start()] + non_unix[match.end() :]
        unix_only: list[str] = []
        for sym in names:
            sym_re = re.compile(r"\b" + re.escape(sym) + r"\b")
            if sym_re.search(unix_text) and not sym_re.search(other_non_unix):
                unix_only.append(sym)
        if not unix_only:
            continue
        line_no = scan.line_no(full_masked, base_offset + match.start(2))
        syms = ", ".join(unix_only)
        out_errors.append(
            f"{rel}:{line_no}: un-gated import ({syms}) is only referenced inside cfg(unix) blocks; "
            f"gate it with #[cfg(unix)]"
        )


def check_cfg_unix_imports(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Flag un-gated private `use` imports only referenced inside `#[cfg(unix)]` blocks."""
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in scan.iter_rs_files("src"):
        rel = path.relative_to(repo_root).as_posix()
        masked = scan.masked(path)

        if scan.is_sibling_test_file(path):
            if not scan.is_unix_gated_test_file(path):
                _check_scope_unix_imports(rel, masked, 0, masked, out_errors, scan=scan)
            continue

        # 1. Production scope (outside #[cfg(test)] items).
        prod = scan.masked_prod(path)
        _check_scope_unix_imports(
            rel,
            prod,
            0,
            masked,
            out_errors,
            scan=scan,
            unix_spans=scan.cfg_spans(prod, CFG_UNIX_RE),
        )

        # 2. Non-unix-gated #[cfg(test)] module scopes.
        for s, e in scan.cfg_spans(masked, CFG_TEST_RE):
            chunk = masked[s:e]
            mod_pos = chunk.find("mod ")
            if mod_pos < 0:
                continue
            outer_attrs = _preceding_outer_attrs(masked, s)
            if _has_unix_gate_attr(outer_attrs) or _has_unix_gate_attr(chunk[:mod_pos]):
                continue
            brace_open = chunk.find("{", mod_pos)
            if brace_open < 0:
                continue
            brace_close = find_matching_delimiter(chunk, brace_open, "{", "}")
            body_start = s + brace_open + 1
            body = masked[body_start : s + brace_close - 1]
            _check_scope_unix_imports(rel, body, body_start, masked, out_errors, scan=scan)


def _has_unix_gate_attr(attrs: str) -> bool:
    for m in re.finditer(r"#\s*\[\s*cfg\s*\(", attrs):
        end = find_matching_delimiter(attrs, m.end() - 1, "(", ")")
        inner = attrs[m.end() : end - 1]
        if re.search(r"\bunix\b", inner) and not re.search(r"\bnot\s*\(\s*unix\s*\)", inner):
            return True
    return False


def _collect_unix_helper_names(text: str, out: set[str]) -> None:
    for m in ITEM_DEF_RE.finditer(text):
        name = m.group(1)
        if name == "main":
            continue
        attrs = _preceding_outer_attrs(text, m.start())
        if TEST_ATTR_RE.search(attrs):
            continue
        out.add(name)


def _find_referenced_helpers(
    text: str,
    gated_helpers: list[str],
    gated_helper_set: frozenset[str],
    helper_patterns: dict[str, re.Pattern[str]],
) -> list[str]:
    present = gated_helper_set.intersection(_IDENT_RE.findall(text))
    if not present:
        return []
    return [
        name
        for name in gated_helpers
        if name in present
        and _has_ident_ref(text, helper_patterns[name], ignore_methods=True)
    ]


def check_cfg_unix_test_helpers(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Flag un-gated test `use` re-exports or `#[test]` fns referencing `#[cfg(unix)]` test helpers."""
    scan = ctx if ctx is not None else ScanContext(repo_root)
    files = scan.iter_rs_files("src")
    if not files:
        return

    file_masked: list[tuple[str, str, list[tuple[int, int]], bool]] = []
    unix_test_helpers: set[str] = set()
    ungated_defs: set[str] = set()

    for path in files:
        rel = path.relative_to(repo_root).as_posix()
        masked = scan.masked(path)
        if scan.is_sibling_test_file(path):
            is_unix = scan.is_unix_gated_test_file(path)
            cfg_test_spans = [(0, len(masked))] if masked else []
            file_masked.append((rel, masked, cfg_test_spans, is_unix))
            if is_unix:
                _collect_unix_helper_names(masked, unix_test_helpers)
            else:
                unix_spans = find_cfg_item_spans(masked, CFG_UNIX_OR_ALL_TEST_UNIX_RE)
                non_unix_region = blank_spans(masked, unix_spans)
                for m in ITEM_DEF_RE.finditer(non_unix_region):
                    ungated_defs.add(m.group(1))
                for us, ue in unix_spans:
                    _collect_unix_helper_names(masked[us:ue], unix_test_helpers)
            continue

        cfg_test_spans = scan.cfg_spans(masked, CFG_TEST_RE, allow_field=True)
        file_masked.append((rel, masked, cfg_test_spans, False))

        # Production non-unix defs satisfy cross-platform name lookups.
        prod = scan.masked_prod(path)
        prod_non_unix = blank_spans(prod, scan.cfg_spans(prod, CFG_UNIX_RE))
        prod_non_unix = blank_spans(
            prod_non_unix, scan.cfg_spans(prod_non_unix, CFG_ALL_TEST_UNIX_RE)
        )
        for m in ITEM_DEF_RE.finditer(prod_non_unix):
            ungated_defs.add(m.group(1))

        # Collect helpers from top-level #[cfg(all(test, unix))] items.
        for us, ue in scan.cfg_spans(prod, CFG_ALL_TEST_UNIX_RE):
            _collect_unix_helper_names(prod[us:ue], unix_test_helpers)

        # Collect helpers (and non-unix defs) inside #[cfg(test)] regions.
        for ts, te in cfg_test_spans:
            region = masked[ts:te]
            if _has_unix_gate_attr(_preceding_outer_attrs(masked, ts)):
                _collect_unix_helper_names(region, unix_test_helpers)
                continue
            unix_spans = find_cfg_item_spans(region, CFG_UNIX_OR_ALL_TEST_UNIX_RE)
            non_unix_region = blank_spans(region, unix_spans)
            for m in ITEM_DEF_RE.finditer(non_unix_region):
                ungated_defs.add(m.group(1))
            for us, ue in unix_spans:
                _collect_unix_helper_names(region[us:ue], unix_test_helpers)

    gated_helpers = sorted(unix_test_helpers - ungated_defs)
    if not gated_helpers:
        return
    gated_helper_set = frozenset(gated_helpers)
    helper_patterns = {
        name: re.compile(r"\b" + re.escape(name) + r"\b") for name in gated_helpers
    }

    for rel, masked, cfg_test_spans, is_unix_file in file_masked:
        if is_unix_file:
            continue
        for ts, te in cfg_test_spans:
            if _has_unix_gate_attr(_preceding_outer_attrs(masked, ts)):
                continue
            region = masked[ts:te]
            unix_spans = find_cfg_item_spans(region, CFG_UNIX_OR_ALL_TEST_UNIX_RE)
            non_unix_region = blank_spans(region, unix_spans)

            # 1. Un-gated `use` imports / re-exports referencing Unix-only test helpers.
            for um in USE_STMT_RE.finditer(non_unix_region):
                semi = non_unix_region.find(";", um.end())
                if semi < 0:
                    continue
                stmt = non_unix_region[um.start() : semi + 1]
                for name in _find_referenced_helpers(
                    stmt, gated_helpers, gated_helper_set, helper_patterns
                ):
                    line_no = scan.line_no(masked, ts + um.start())
                    out_errors.append(
                        f"{rel}:{line_no}: un-gated test 'use' references #[cfg(unix)] test "
                        f"helper '{name}'; gate it with #[cfg(unix)] or #[cfg(all(test, unix))]"
                    )

            # 2. Un-gated `#[test]` functions referencing Unix-only test helpers.
            for s, e in find_cfg_item_spans(region, TEST_ATTR_RE):
                if is_in_spans(s, unix_spans):
                    continue
                fn_match = FN_DEF_RE.search(region, s, e)
                if not fn_match:
                    continue
                fn_name = fn_match.group(1)
                preceding = _preceding_outer_attrs(region, s)
                between = region[s : fn_match.start()]
                if _has_unix_gate_attr(preceding + "\n" + between):
                    continue
                test_text = region[s:e]
                inner_unix = find_cfg_item_spans(test_text, CFG_UNIX_OR_ALL_TEST_UNIX_RE)
                ungated_test_text = blank_spans(test_text, inner_unix)
                for name in _find_referenced_helpers(
                    ungated_test_text, gated_helpers, gated_helper_set, helper_patterns
                ):
                    line_no = scan.line_no(masked, ts + fn_match.start(1))
                    out_errors.append(
                        f"{rel}:{line_no}: un-gated #[test] fn '{fn_name}' references "
                        f"#[cfg(unix)] test helper '{name}'; gate it with #[cfg(unix)] or "
                        f"#[cfg(all(test, unix))]"
                    )


def _arg_passes_handle(arg: str, handle: str) -> bool:
    if handle not in arg:
        return False
    pattern = re.compile(
        r"^(?:&\s*(?:mut\s+)?)?"
        + re.escape(handle)
        + r"(?:\s*\.\s*(?:clone|borrow|borrow_mut)\s*\(\s*\))?$"
    )
    return bool(pattern.match(arg))


def _is_fn_def_header(src: str, name_start: int) -> bool:
    return bool(FN_DEF_PREFIX_RE.search(src[max(0, name_start - 32) : name_start]))


_BORROW_SCAN_TOKEN_RE = re.compile(
    rf"""#!\[|#\[|[{{}}("']|(?<!\w)(?:let\b|drop\b|std::mem::drop\b|core::mem::drop\b)|{RUST_LITERAL_TOKEN}"""
)


def _scan_scoped_borrow_calls(
    prod: str,
    start: int,
    end: int,
    *,
    methods: frozenset[str],
    defer_callbacks: bool,
    on_call: Callable[[str, int, bool, list[_BorrowGuard]], None],
) -> None:
    scopes: list[list[_BorrowGuard]] = [[]]
    active_count = 0
    i = start
    search = _BORROW_SCAN_TOKEN_RE.search
    while i < end:
        match = search(prod, i, end)
        if match is None:
            break
        pos = match.start()
        tok = match.group(0)
        if tok == "#[" or tok == "#![":
            open_idx = pos + (2 if tok == "#![" else 1)
            i = min(find_matching_delimiter(prod, open_idx, "[", "]"), end)
            continue
        if tok == "{":
            scopes.append([])
            i = pos + 1
            continue
        if tok == "}":
            if len(scopes) > 1:
                active_count -= len(scopes.pop())
            i = pos + 1
            continue
        if tok == "let":
            m = LET_BORROW_RE.match(prod, pos, end)
            if m:
                guard, handle, method = m.group(1), m.group(2), m.group(3)
                if method in methods and guard != "_":
                    line_no = prod.count("\n", 0, m.start()) + 1
                    scopes[-1].append(_BorrowGuard(guard, handle, method, line_no))
                    active_count += 1
                i = m.end()
                continue
            i = pos + 3
            continue
        if tok in ("drop", "std::mem::drop", "core::mem::drop"):
            if active_count:
                dm = DROP_CALL_RE.match(prod, pos, end)
                if dm and not prod[max(0, pos - 16) : pos].rstrip().endswith("."):
                    target = dm.group(1)
                    for scope in reversed(scopes):
                        for idx in range(len(scope) - 1, -1, -1):
                            if scope[idx].guard == target:
                                scope.pop(idx)
                                active_count -= 1
                                break
                        else:
                            continue
                        break
                    i = dm.end()
                    continue
            i = match.end()
            continue
        if tok == "(":
            if active_count:
                win_start = max(start, pos - 128)
                name_m = CALL_NAME_RE.search(prod, win_start, pos)
                if name_m:
                    call_name = name_m.group(1)
                    is_macro = prod[max(start, pos - 32) : pos].rstrip().endswith("!")
                    if (
                        not is_macro
                        and call_name not in NON_CALL_KEYWORDS
                        and not _is_fn_def_header(prod, name_m.start(1))
                    ):
                        prev_j = name_m.start(1) - 1
                        while prev_j >= start and prod[prev_j].isspace():
                            prev_j -= 1
                        is_method = prev_j >= start and prod[prev_j] == "."
                        is_deferred = defer_callbacks and (
                            (not is_method and call_name in DEFERRED_CALLBACK_FREE_CALLS)
                            or (
                                is_method
                                and (
                                    call_name in DEFERRED_CALLBACK_METHODS
                                    or call_name.startswith("connect_")
                                )
                            )
                        )
                        if is_deferred:
                            close_paren = find_matching_delimiter(prod, pos, "(", ")")
                            inner_end = (
                                min(close_paren - 1, end)
                                if close_paren > pos + 1 and prod[close_paren - 1] == ")"
                                else min(close_paren, end)
                            )
                            _scan_scoped_borrow_calls(
                                prod,
                                pos + 1,
                                inner_end,
                                methods=methods,
                                defer_callbacks=defer_callbacks,
                                on_call=on_call,
                            )
                            i = min(close_paren, end)
                            continue
                        active_guards: list[_BorrowGuard] = [
                            g for scope in scopes for g in scope
                        ]
                        on_call(call_name, pos, is_method, active_guards)
            i = pos + 1
            continue
        sk = skip_rust_literal(prod, pos)
        i = min(sk, end) if sk > pos else pos + 1


def _scan_ui_refcell_source(rel: str, prod: str, out_errors: list[str]) -> None:
    def _on_call(
        call_name: str,
        open_paren_idx: int,
        _is_method: bool,
        active_guards: list[_BorrowGuard],
    ) -> None:
        if SAFE_CLONE_CALL_RE.search(prod, max(0, open_paren_idx - 64), open_paren_idx):
            return
        args = parse_call_args(prod, open_paren_idx)
        for _arg_offset, arg_text in args:
            for guard in active_guards:
                if _arg_passes_handle(arg_text, guard.handle):
                    call_line = prod.count("\n", 0, open_paren_idx) + 1
                    out_errors.append(
                        f"{rel}:{call_line}: handle '{guard.handle}' passed to "
                        f"'{call_name}(...)' while '{guard.guard}' holds "
                        f"{guard.handle}.{guard.method}() from line {guard.line}; "
                        f"scope the borrow or drop({guard.guard}) before calling"
                    )
                    break

    _scan_scoped_borrow_calls(
        prod,
        0,
        len(prod),
        methods=frozenset({"borrow", "borrow_mut"}),
        defer_callbacks=False,
        on_call=_on_call,
    )


def check_ui_refcell_borrow_across_handle(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Reject passing a borrowed RefCell handle into a call while its borrow guard is alive."""
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in scan.iter_rs_files("src/ui"):
        rel = path.relative_to(repo_root).as_posix()
        prod = scan.masked_prod(path)
        _scan_ui_refcell_source(rel, prod, out_errors)


UI_PLAYBACK_HANDLE_RE = re.compile(r"\.\s*playback\s*\.\s*handle\s*\(")


def check_ui_playback_dispatch_seam(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Reject direct `.playback.handle(...)` calls outside `src/ui/playback.rs`."""
    ui_dir = repo_root / "src" / "ui"
    if not ui_dir.is_dir():
        return
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in sorted(ui_dir.rglob("*.rs")):
        rel = path.relative_to(repo_root).as_posix()
        if rel == "src/ui/playback.rs":
            continue
        if path.name == "tests.rs" or path.name.endswith("_tests.rs"):
            continue
        prod = scan.masked_prod(path)
        for match in UI_PLAYBACK_HANDLE_RE.finditer(prod):
            line = prod.count("\n", 0, match.start()) + 1
            out_errors.append(
                f"{rel}:{line}: direct '.playback.handle(...)' call outside src/ui/playback.rs; "
                "dispatch through dispatch_playback(app, intent) or a.dispatch_playback(intent) "
                "in src/ui/playback.rs"
            )


def check_recording_ui_borrow_mut_rebuilds(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Reject Recording Mode UI rebuild or box-clearing calls while a borrow_mut guard is live."""
    targets: list[pathlib.Path] = []
    rec_file = repo_root / "src" / "ui" / "recording.rs"
    if rec_file.is_file():
        targets.append(rec_file)
    rec_dir = repo_root / "src" / "ui" / "recording"
    if rec_dir.is_dir():
        targets.extend(sorted(rec_dir.rglob("*.rs")))
    if not targets:
        return
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in targets:
        rel = path.relative_to(repo_root).as_posix()
        prod = scan.masked_prod(path)

        def _on_call(
            call_name: str,
            open_paren_idx: int,
            is_method: bool,
            active_guards: list[_BorrowGuard],
            *,
            _rel: str = rel,
            _prod: str = prod,
        ) -> None:
            if (not is_method and call_name in RECORDING_UI_REBUILD_HELPERS) or (
                is_method and call_name in RECORDING_UI_BOX_CLEAR_METHODS
            ):
                call_line = _prod.count("\n", 0, open_paren_idx) + 1
                guard = active_guards[-1]
                out_errors.append(
                    f"{_rel}:{call_line}: Recording Mode helper '{call_name}(...)' called while "
                    f"'{guard.guard}' holds {guard.handle}.{guard.method}() from line {guard.line}; "
                    f"scope/drop '{guard.guard}' or defer the rebuild"
                )

        _scan_scoped_borrow_calls(
            prod,
            0,
            len(prod),
            methods=frozenset({"borrow_mut"}),
            defer_callbacks=True,
            on_call=_on_call,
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


def check_windows_needless_return(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Flag needless trailing `return ...;` statements inside `#[cfg(windows)]` blocks/fns."""
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in scan.iter_rs_files("src"):
        rel = path.relative_to(repo_root).as_posix()
        masked = scan.masked(path)
        checked_braces: set[int] = set()
        for span_start, span_end in scan.cfg_spans(masked, CFG_WINDOWS_RE):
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
                    line_no = scan.line_no(masked, stmt_start)
                    out_errors.append(
                        f"{rel}:{line_no}: needless trailing return inside cfg(windows) block; "
                        f"remove 'return' and the trailing ';'"
                    )


def _leading_outer_attrs_in_span(source: str, start: int, limit: int) -> str:
    """Return contiguous outer `#[...]` attributes starting at `start`."""
    _, attrs = _skip_leading_outer_attrs(source, start, limit)
    return attrs


def check_ungated_unix_test_paths(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    """Flag un-gated Unix root-path literals passed to PathBuf::from/Path::new/Some in tests."""
    scan = ctx if ctx is not None else ScanContext(repo_root)
    for path in scan.iter_rs_files("src"):
        rel = path.relative_to(repo_root).as_posix()
        stripped = scan.stripped(path)
        if scan.is_sibling_test_file(path):
            if scan.is_unix_gated_test_file(path):
                continue
            test_spans = [(0, len(stripped))]
            is_sibling = True
        else:
            test_spans = scan.cfg_spans(stripped, CFG_TEST_RE, allow_field=True)
            is_sibling = False
        for span_start, span_end in test_spans:
            if not is_sibling:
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
                line_no = scan.line_no(stripped, span_start + arg_offset)
                out_errors.append(
                    f"{rel}:{line_no}: un-gated Unix root-path literal '{lit}' in #[cfg(test)]; "
                    f"derive platform-absolute paths from std::env::temp_dir() or gate the test with #[cfg(unix)]"
                )
