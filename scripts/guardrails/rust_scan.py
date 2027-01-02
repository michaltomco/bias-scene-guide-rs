"""Shared Rust lexing, literal-skipping, span helpers, and per-run ScanContext."""

from __future__ import annotations

import bisect
import pathlib
import re
import tomllib

CFG_TEST_RE = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]")
FN_DEF_PREFIX_RE = re.compile(r"\bfn\s+$")
NON_UI_MACRO_CALL_RE = re.compile(
    r"\b(?:eprintln|println|eprint|print|panic|unreachable|todo|unimplemented|"
    r"assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|debug_assert_ne)!\s*[\(\[{]$"
)
IMPL_OR_TRAIT_RE = re.compile(
    r"(?:pub(?:\s*\([^)]*\))?\s+)?(?:unsafe\s+)?(?:impl|trait)\b"
)

_LITERAL_START_CHARS = frozenset(('"', "'", "r", "b", "c"))
RUST_LITERAL_TOKEN = r"""(?<!\w)(?:[bc]?r#*"|[bc]["'])"""
_STRIP_TOKEN_RE = re.compile(r'//|/\*|"|\'|(?<!\w)[bc]?r#*"')
_BLOCK_COMMENT_TOKEN_RE = re.compile(r"/\*|\*/")
_STR_ESCAPE_OR_END_RE = re.compile(r'[\\"]')
_FIELD_DECL_RE = re.compile(
    r"(?:pub(?:\s*\([^)]*\))?\s+)?[A-Za-z_][A-Za-z0-9_]*\s*:"
)
_CFG_SPAN_TOKEN_RE = re.compile(rf"""[(){{}},;"']|{RUST_LITERAL_TOKEN}""")
_IMPL_HEADER_TOKEN_RE = re.compile(rf"""[();{{"']|{RUST_LITERAL_TOKEN}""")
_EXTRACT_LIT_TOKEN_RE = re.compile(rf"""["']|{RUST_LITERAL_TOKEN}""")
_ATTR_OR_MACRO_TOKEN_RE = re.compile(rf"""#!\[|#\[|!|["']|{RUST_LITERAL_TOKEN}""")
_PARSE_ARGS_TOKEN_RE = re.compile(rf"""[()\[\]{{}},"']|{RUST_LITERAL_TOKEN}""")
_PATH_ATTR_RE = re.compile(r"""#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]""")
_EXT_MOD_DECL_RE = re.compile(
    r"(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;"
)
_DELIM_RE_CACHE: dict[tuple[str, str], re.Pattern[str]] = {}


def _mask_keep_newlines(seg: str) -> str:
    """Replace non-newline characters in `seg` with spaces."""
    if "\n" not in seg:
        return " " * len(seg)
    return "\n".join(" " * len(line) for line in seg.split("\n"))


def _delim_regex(open_ch: str, close_ch: str) -> re.Pattern[str]:
    key = (open_ch, close_ch)
    pat = _DELIM_RE_CACHE.get(key)
    if pat is None:
        pat = re.compile(
            f'[{re.escape(open_ch)}{re.escape(close_ch)}"\']|{RUST_LITERAL_TOKEN}'
        )
        _DELIM_RE_CACHE[key] = pat
    return pat


def strip_rust_comments(source: str, mask_literals: bool = False) -> str:
    """Replace Rust comments (and optionally literal interiors) with spaces, preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(source)
    search = _STRIP_TOKEN_RE.search
    find_block = _BLOCK_COMMENT_TOKEN_RE.search
    find_str = _STR_ESCAPE_OR_END_RE.search

    while i < n:
        match = search(source, i)
        if match is None:
            out.append(source[i:])
            break

        start = match.start()
        if start > i:
            out.append(source[i:start])

        tok = match.group(0)

        # Line comment: //, ///, //!
        if tok == "//":
            nl = source.find("\n", start + 2)
            if nl < 0:
                break
            i = nl
            continue

        # Block comment: /* ... */ (supports Rust nesting)
        if tok == "/*":
            depth = 1
            pos = start + 2
            while depth > 0:
                bm = find_block(source, pos)
                if bm is None:
                    nl_count = source.count("\n", pos)
                    if nl_count:
                        out.append("\n" * nl_count)
                    pos = n
                    break
                nl_count = source.count("\n", pos, bm.start())
                if nl_count:
                    out.append("\n" * nl_count)
                if bm.group(0) == "/*":
                    depth += 1
                else:
                    depth -= 1
                pos = bm.end()
            out.append(" ")
            i = pos
            continue

        # Char / byte-char literal: 'a', '\'', '"', b'"', b'\''
        if tok == "'":
            if start + 1 < n and source[start + 1] == "\\":
                k = start + 3
                limit = min(n, start + 12)
                while k < limit and source[k] not in ("\n", "'"):
                    k += 1
                if k < limit and source[k] == "'":
                    if mask_literals:
                        out.append("'")
                        out.append(" " * (k - (start + 1)))
                        out.append("'")
                    else:
                        out.append(source[start : k + 1])
                    i = k + 1
                    continue
            elif start + 2 < n and source[start + 1] != "\n" and source[start + 2] == "'":
                if mask_literals:
                    out.append("' '")
                else:
                    out.append(source[start : start + 3])
                i = start + 3
                continue
            out.append("'")
            i = start + 1
            continue

        # Normal string literal: "..." (also handles b"..." and c"..." interiors)
        if tok == '"':
            out.append('"')
            pos = start + 1
            while pos < n:
                sm = find_str(source, pos)
                if sm is None:
                    tail = source[pos:]
                    out.append(_mask_keep_newlines(tail) if mask_literals else tail)
                    pos = n
                    break
                s_pos = sm.start()
                if s_pos > pos:
                    seg = source[pos:s_pos]
                    out.append(_mask_keep_newlines(seg) if mask_literals else seg)
                if sm.group(0) == "\\" and s_pos + 1 < n:
                    if mask_literals:
                        out.append(" \n" if source[s_pos + 1] == "\n" else "  ")
                    else:
                        out.append(source[s_pos : s_pos + 2])
                    pos = s_pos + 2
                    continue
                if sm.group(0) == '"':
                    out.append('"')
                    pos = s_pos + 1
                    break
                # Trailing backslash at EOF
                out.append(" " if mask_literals else "\\")
                pos = n
            i = pos
            continue

        # Raw string literal: r"...", r#"..."#, br"...", br#"..."#, cr"...", cr#"..."#
        prefix_len = 1 if tok[0] == "r" else 2
        hashes = len(tok) - prefix_len - 1
        end_delim = '"' + ("#" * hashes)
        out.append(tok)
        body_start = match.end()
        end_pos = source.find(end_delim, body_start)
        if end_pos < 0:
            tail = source[body_start:]
            out.append(_mask_keep_newlines(tail) if mask_literals else tail)
            i = n
        else:
            body = source[body_start:end_pos]
            if body:
                out.append(_mask_keep_newlines(body) if mask_literals else body)
            out.append(end_delim)
            i = end_pos + len(end_delim)

    return "".join(out)


def skip_rust_literal(src: str, i: int) -> int:
    """If a Rust string/raw-string/char literal starts at `i`, return end offset; else -1."""
    ch = src[i]
    if ch not in _LITERAL_START_CHARS:
        return -1

    n = len(src)
    nxt = src[i + 1] if i + 1 < n else ""
    at_boundary = i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")

    # Raw string literal: r"...", r#"..."#, br"...", br#"..."#, cr"...", cr#"..."#
    raw_prefix_len = 0
    if at_boundary:
        if ch == "r":
            raw_prefix_len = 1
        elif ch in ("b", "c") and nxt == "r":
            raw_prefix_len = 2
    if raw_prefix_len:
        j = i + raw_prefix_len
        while j < n and src[j] == "#":
            j += 1
        if j < n and src[j] == '"':
            end_delim = '"' + ("#" * (j - (i + raw_prefix_len)))
            k = src.find(end_delim, j + 1)
            return k + len(end_delim) if k >= 0 else n

    # Char / byte-char literal: 'a', '\'', '"', b'"', b'\''
    char_q = -1
    if ch == "'":
        char_q = i
    elif ch == "b" and nxt == "'" and at_boundary:
        char_q = i + 1
    if char_q >= 0:
        if char_q + 1 < n and src[char_q + 1] == "\\":
            k = char_q + 3
            limit = min(n, char_q + 12)
            while k < limit and src[k] not in ("\n", "'"):
                k += 1
            if k < limit and src[k] == "'":
                return k + 1
        elif char_q + 2 < n and src[char_q + 1] != "\n" and src[char_q + 2] == "'":
            return char_q + 3

    # Normal string literal: "...", b"...", c"..."
    str_q = -1
    if ch == '"':
        str_q = i
    elif ch in ("b", "c") and nxt == '"' and at_boundary:
        str_q = i + 1
    if str_q >= 0:
        find_str = _STR_ESCAPE_OR_END_RE.search
        k = str_q + 1
        while k < n:
            sm = find_str(src, k)
            if sm is None:
                return n
            s_pos = sm.start()
            if sm.group(0) == "\\" and s_pos + 1 < n:
                k = s_pos + 2
                continue
            if sm.group(0) == '"':
                return s_pos + 1
            return n
        return n

    return -1


def find_matching_delimiter(src: str, open_idx: int, open_ch: str, close_ch: str) -> int:
    """Given `src[open_idx] == open_ch`, return offset just past its matching `close_ch`."""
    j = open_idx + 1
    depth = 1
    search = _delim_regex(open_ch, close_ch).search
    while depth > 0:
        match = search(src, j)
        if match is None:
            return len(src)
        pos = match.start()
        ch = src[pos]
        if ch == open_ch:
            depth += 1
            j = pos + 1
        elif ch == close_ch:
            depth -= 1
            j = pos + 1
        else:
            sk = skip_rust_literal(src, pos)
            j = sk if sk > pos else pos + 1
    return j


def blank_spans(source: str, spans: list[tuple[int, int]]) -> str:
    """Replace each `(start, end)` span with spaces, preserving newlines."""
    if not spans:
        return source
    ordered = sorted(spans)
    parts: list[str] = []
    pos = 0
    for start, end in ordered:
        if end <= pos:
            continue
        if start > pos:
            parts.append(source[pos:start])
        seg_start = max(start, pos)
        parts.append(_mask_keep_newlines(source[seg_start:end]))
        pos = end
    if pos < len(source):
        parts.append(source[pos:])
    return "".join(parts)


def find_cfg_item_spans(
    source: str, pattern: re.Pattern[str], *, allow_field: bool = False
) -> list[tuple[int, int]]:
    """Return `(start, end)` byte spans for items (or optionally struct fields) matching `pattern`."""
    spans: list[tuple[int, int]] = []
    n = len(source)
    pos = 0
    token_search = _CFG_SPAN_TOKEN_RE.search
    while True:
        match = pattern.search(source, pos)
        if not match:
            break
        start = match.start()
        i = match.end()
        while i < n:
            while i < n and source[i].isspace():
                i += 1
            if source.startswith("#[", i):
                i = find_matching_delimiter(source, i + 1, "[", "]")
            else:
                break
        is_field = allow_field and _FIELD_DECL_RE.match(source, i) is not None
        brace_depth = 0
        paren_depth = 0
        while i < n:
            tm = token_search(source, i)
            if tm is None:
                i = n
                break
            t_pos = tm.start()
            ch = source[t_pos]
            if ch == "(":
                paren_depth += 1
                i = t_pos + 1
            elif ch == ")":
                paren_depth = max(0, paren_depth - 1)
                i = t_pos + 1
            elif ch == "{":
                brace_depth += 1
                i = t_pos + 1
            elif ch == "}":
                if is_field and brace_depth == 0 and paren_depth == 0:
                    i = t_pos
                    break
                brace_depth -= 1
                if brace_depth <= 0 and paren_depth == 0:
                    i = t_pos + 1
                    break
                i = t_pos + 1
            elif ch == ",":
                if is_field and brace_depth == 0 and paren_depth == 0:
                    i = t_pos + 1
                    break
                i = t_pos + 1
            elif ch == ";":
                if brace_depth == 0 and paren_depth == 0:
                    i = t_pos + 1
                    break
                i = t_pos + 1
            else:
                sk = skip_rust_literal(source, t_pos)
                i = sk if sk > t_pos else t_pos + 1
        spans.append((start, min(i, n)))
        pos = i
    return spans


def strip_cfg_test_items(source: str) -> str:
    """Replace each `#[cfg(test)]`-annotated item with spaces, preserving newlines."""
    return blank_spans(source, find_cfg_item_spans(source, CFG_TEST_RE, allow_field=True))


def find_impl_or_trait_spans(source: str) -> list[tuple[int, int]]:
    """Return `(open_brace, close_end)` byte spans for item-level `impl` and `trait` bodies."""
    spans: list[tuple[int, int]] = []
    n = len(source)
    token_search = _IMPL_HEADER_TOKEN_RE.search
    for match in IMPL_OR_TRAIT_RE.finditer(source):
        # Ignore type-position `impl Trait` (`x: impl Read`, `-> impl Iterator`, etc.).
        j = match.start() - 1
        while j >= 0 and source[j].isspace():
            j -= 1
        if j >= 0 and source[j] not in (";", "{", "}", "]"):
            continue
        i = match.end()
        paren_depth = 0
        while i < n:
            tm = token_search(source, i)
            if tm is None:
                break
            t_pos = tm.start()
            ch = source[t_pos]
            if ch == "(":
                paren_depth += 1
                i = t_pos + 1
            elif ch == ")":
                paren_depth = max(0, paren_depth - 1)
                i = t_pos + 1
            elif ch == ";":
                if paren_depth == 0:
                    break
                i = t_pos + 1
            elif ch == "{":
                if paren_depth == 0:
                    end = find_matching_delimiter(source, t_pos, "{", "}")
                    spans.append((t_pos, end))
                    break
                i = t_pos + 1
            else:
                sk = skip_rust_literal(source, t_pos)
                i = sk if sk > t_pos else t_pos + 1
    return spans


def extract_rust_string_literals(source: str):
    """Yield `(start_offset, end_offset, content)` for normal and raw string literals."""
    i = 0
    n = len(source)
    search = _EXTRACT_LIT_TOKEN_RE.search
    while i < n:
        match = search(source, i)
        if match is None:
            return
        pos = match.start()
        ch = source[pos]
        if ch in ("b", "c", "'"):
            sk = skip_rust_literal(source, pos)
            i = sk if sk > pos else pos + 1
            continue
        if ch == "r":
            tok = match.group(0)
            body_start = match.end()
            hashes = len(tok) - 2
            end_delim = '"' + ("#" * hashes)
            k = source.find(end_delim, body_start)
            if k >= 0:
                yield (pos, k + len(end_delim), source[body_start:k])
                i = k + len(end_delim)
                continue
            yield (pos, n, source[body_start:])
            return
        if ch == '"':
            sk = skip_rust_literal(source, pos)
            if sk > pos:
                yield (pos, sk, source[pos + 1 : sk - 1])
                i = sk
                continue
        i = pos + 1


def compute_attribute_and_macro_spans(src: str) -> list[tuple[int, int]]:
    """Return `(start, end)` byte spans for Rust attributes and non-UI diagnostic/assert macros."""
    spans: list[tuple[int, int]] = []
    n = len(src)
    i = 0
    search = _ATTR_OR_MACRO_TOKEN_RE.search
    while i < n:
        match = search(src, i)
        if match is None:
            break
        pos = match.start()
        tok = match.group(0)
        if tok == "#[" or tok == "#![":
            open_idx = pos + (2 if tok == "#![" else 1)
            j = find_matching_delimiter(src, open_idx, "[", "]")
            spans.append((pos, j))
            i = j
            continue
        if tok == "!":
            if pos + 1 < n:
                k = pos + 1
                while k < n and src[k].isspace():
                    k += 1
                if k < n and src[k] in "([{":
                    prefix = src[max(0, pos - 24) : k + 1]
                    if NON_UI_MACRO_CALL_RE.search(prefix):
                        open_ch = src[k]
                        close_ch = {"(": ")", "[": "]", "{": "}"}[open_ch]
                        j = find_matching_delimiter(src, k, open_ch, close_ch)
                        spans.append((k, j))
                        i = j
                        continue
            i = pos + 1
            continue
        sk = skip_rust_literal(src, pos)
        i = sk if sk > pos else pos + 1
    return spans


def is_in_spans(offset: int, spans: list[tuple[int, int]]) -> bool:
    return any(start <= offset < end for start, end in spans)


def is_match_arm_pattern_literal(src: str, lit_start: int, lit_end: int) -> bool:
    after = src[lit_end:].lstrip()
    if after.startswith("=>") or after.startswith("|"):
        return True
    before = src[:lit_start].rstrip()
    return before.endswith("|")


def parse_call_args(src: str, open_paren_idx: int) -> list[tuple[int, str]]:
    """Split a Rust call's `(...)` argument list into `(start_offset, stripped_text)` tuples."""
    end_idx = find_matching_delimiter(src, open_paren_idx, "(", ")")
    inner_end = end_idx - 1
    args: list[tuple[int, str]] = []

    def _append_arg(start: int, end: int) -> None:
        raw_seg = src[start:end]
        lead = len(raw_seg) - len(raw_seg.lstrip())
        stripped = raw_seg.strip()
        if stripped:
            args.append((start + lead, stripped))

    paren_depth = 0
    bracket_depth = 0
    brace_depth = 0
    seg_start = open_paren_idx + 1
    i = seg_start
    search = _PARSE_ARGS_TOKEN_RE.search
    while i < inner_end:
        match = search(src, i, inner_end)
        if match is None:
            break
        pos = match.start()
        ch = src[pos]
        if ch == "(":
            paren_depth += 1
            i = pos + 1
        elif ch == ")":
            paren_depth = max(0, paren_depth - 1)
            i = pos + 1
        elif ch == "[":
            bracket_depth += 1
            i = pos + 1
        elif ch == "]":
            bracket_depth = max(0, bracket_depth - 1)
            i = pos + 1
        elif ch == "{":
            brace_depth += 1
            i = pos + 1
        elif ch == "}":
            brace_depth = max(0, brace_depth - 1)
            i = pos + 1
        elif ch == ",":
            if paren_depth == 0 and bracket_depth == 0 and brace_depth == 0:
                _append_arg(seg_start, pos)
                seg_start = pos + 1
            i = pos + 1
        else:
            sk = skip_rust_literal(src, pos)
            i = sk if sk > pos else pos + 1
    _append_arg(seg_start, inner_end)
    return args


def extract_single_string_literal(arg: str) -> str | None:
    """If `arg` is a single normal or raw Rust string literal, return its inner content."""
    s = arg.strip()
    if not s:
        return None
    if s[0] == "r":
        j = 1
        while j < len(s) and s[j] == "#":
            j += 1
        if j < len(s) and s[j] == '"':
            end_delim = '"' + ("#" * (j - 1))
            if s.endswith(end_delim) and skip_rust_literal(s, 0) == len(s):
                return s[j + 1 : len(s) - len(end_delim)]
        return None
    if s[0] == '"' and skip_rust_literal(s, 0) == len(s):
        return s[1:-1]
    return None


def is_free_call(src: str, match_start: int) -> bool:
    """Return True if the identifier at `match_start` is not a `fn` definition or `.method()` call."""
    before = src[max(0, match_start - 32) : match_start].rstrip()
    if before.endswith("."):
        return False
    if FN_DEF_PREFIX_RE.search(before):
        return False
    return True


def iter_free_call_args(prod_src: str, pattern: re.Pattern[str]):
    """Yield parsed `(start_offset, stripped_text)` arg lists for free calls matching `pattern`."""
    for match in pattern.finditer(prod_src):
        if not is_free_call(prod_src, match.start()):
            continue
        yield parse_call_args(prod_src, match.end() - 1)


def build_line_offsets(text: str) -> list[int]:
    """Return sorted byte offsets of every `\\n` in `text`."""
    offsets: list[int] = []
    pos = text.find("\n")
    while pos >= 0:
        offsets.append(pos)
        pos = text.find("\n", pos + 1)
    return offsets


def discover_workspace_member_dirs(repo_root: pathlib.Path) -> list[pathlib.Path]:
    """Return sorted resolved Cargo workspace member directories (excluding `repo_root`)."""
    cargo_toml = repo_root / "Cargo.toml"
    if not cargo_toml.is_file():
        return []
    try:
        data = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return []
    workspace = data.get("workspace")
    if not isinstance(workspace, dict):
        return []
    members = workspace.get("members")
    if not isinstance(members, list):
        return []

    root_resolved = repo_root.resolve()
    found: set[pathlib.Path] = set()
    for entry in members:
        if not isinstance(entry, str) or not entry.strip():
            continue
        pattern = entry.strip()
        if any(ch in pattern for ch in "*?["):
            candidates = repo_root.glob(pattern)
        else:
            candidates = (repo_root / pattern,)
        for cand in candidates:
            if not cand.is_dir():
                continue
            resolved = cand.resolve()
            if resolved == root_resolved:
                continue
            if (resolved / "Cargo.toml").is_file() or (resolved / "src").is_dir():
                found.add(resolved)
    return sorted(found)


def _preceding_outer_attrs_text(source: str, pos: int) -> tuple[int, str]:
    """Return `(start_offset, attrs_text)` for contiguous outer `#[...]` attrs before `pos`."""
    idx = pos
    spans: list[tuple[int, int]] = []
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
        spans.append((j - 1, idx))
        idx = j - 1
    if not spans:
        return pos, ""
    spans.reverse()
    return spans[0][0], "\n".join(source[s:e] for s, e in spans)


def _has_unix_cfg_attr(attrs: str) -> bool:
    for m in re.finditer(r"#\s*\[\s*cfg\s*\(", attrs):
        end = find_matching_delimiter(attrs, m.end() - 1, "(", ")")
        inner = attrs[m.end() : end - 1]
        if re.search(r"\bunix\b", inner) and not re.search(r"\bnot\s*\(\s*unix\s*\)", inner):
            return True
    return False


def _iter_external_mod_decls(masked: str, stripped: str):
    """Yield `(mod_name, path_attr_or_none, raw_outer_attrs)` for `mod name;` declarations."""
    for match in _EXT_MOD_DECL_RE.finditer(masked):
        attr_start, _ = _preceding_outer_attrs_text(masked, match.start())
        attrs = stripped[attr_start : match.start()]
        path_m = _PATH_ATTR_RE.search(attrs)
        path_attr = path_m.group(1) if path_m else None
        yield match.group(1), path_attr, attrs


def _resolve_mod_file(
    parent_path: pathlib.Path, mod_name: str, path_attr: str | None
) -> pathlib.Path | None:
    parent_dir = parent_path.parent
    parent_stem = parent_path.stem
    if path_attr is not None:
        rel_p = pathlib.Path(path_attr)
        candidates = [parent_dir / rel_p]
        if parent_stem not in ("mod", "lib", "main"):
            candidates.append(parent_dir / parent_stem / rel_p)
    else:
        candidates = [
            parent_dir / f"{mod_name}.rs",
            parent_dir / mod_name / "mod.rs",
            parent_dir / parent_stem / f"{mod_name}.rs",
            parent_dir / parent_stem / mod_name / "mod.rs",
        ]
    for cand in candidates:
        if cand.is_file():
            return cand.resolve()
    return None


class ScanContext:
    """Per-invocation cache of file discovery, text views, spans, and line offsets."""

    def __init__(self, repo_root: pathlib.Path) -> None:
        self.repo_root = repo_root
        self._member_dirs: list[pathlib.Path] | None = None
        self._sibling_test_files: dict[pathlib.Path, bool] | None = None
        self._rs_files: dict[str, list[pathlib.Path]] = {}
        self._raw: dict[pathlib.Path, str] = {}
        self._raw_lines: dict[pathlib.Path, list[str]] = {}
        self._stripped: dict[pathlib.Path, str] = {}
        self._masked: dict[pathlib.Path, str] = {}
        self._stripped_prod: dict[pathlib.Path, str] = {}
        self._masked_prod: dict[pathlib.Path, str] = {}
        self._line_offsets: dict[int, tuple[str, list[int]]] = {}
        self._cfg_spans: dict[tuple[int, str, bool], tuple[str, list[tuple[int, int]]]] = {}
        self._impl_trait_spans: dict[int, tuple[str, list[tuple[int, int]]]] = {}

    def workspace_member_dirs(self) -> list[pathlib.Path]:
        if self._member_dirs is None:
            self._member_dirs = discover_workspace_member_dirs(self.repo_root)
        return self._member_dirs

    def workspace_src_dirs(self) -> list[pathlib.Path]:
        src_dirs: list[pathlib.Path] = []
        root_src = self.repo_root / "src"
        if root_src.is_dir():
            src_dirs.append(root_src)
        for member in self.workspace_member_dirs():
            member_src = member / "src"
            if member_src.is_dir():
                src_dirs.append(member_src)
        return src_dirs

    def iter_rs_files(self, rel_dir: str = "src") -> list[pathlib.Path]:
        cached = self._rs_files.get(rel_dir)
        if cached is not None:
            return cached
        if rel_dir == "src":
            seen: set[pathlib.Path] = set()
            files: list[pathlib.Path] = []
            for src_dir in self.workspace_src_dirs():
                for path in sorted(src_dir.rglob("*.rs")):
                    resolved = path.resolve()
                    if resolved not in seen:
                        seen.add(resolved)
                        files.append(path)
            files.sort(key=lambda p: p.relative_to(self.repo_root).as_posix())
        else:
            target_dir = self.repo_root / rel_dir
            files = sorted(target_dir.rglob("*.rs")) if target_dir.is_dir() else []
        self._rs_files[rel_dir] = files
        return files

    def read_text(self, path: pathlib.Path) -> str:
        cached = self._raw.get(path)
        if cached is not None:
            return cached
        text = path.read_text(encoding="utf-8")
        self._raw[path] = text
        return text

    def read_lines(self, path: pathlib.Path) -> list[str]:
        cached = self._raw_lines.get(path)
        if cached is not None:
            return cached
        lines = self.read_text(path).splitlines()
        self._raw_lines[path] = lines
        return lines

    def stripped(self, path: pathlib.Path) -> str:
        cached = self._stripped.get(path)
        if cached is not None:
            return cached
        text = strip_rust_comments(self.read_text(path), mask_literals=False)
        self._stripped[path] = text
        return text

    def masked(self, path: pathlib.Path) -> str:
        cached = self._masked.get(path)
        if cached is not None:
            return cached
        text = strip_rust_comments(self.read_text(path), mask_literals=True)
        self._masked[path] = text
        return text

    def _ensure_sibling_test_files(self) -> dict[pathlib.Path, bool]:
        if self._sibling_test_files is not None:
            return self._sibling_test_files
        result: dict[pathlib.Path, bool] = {}
        queue: list[pathlib.Path] = []
        for path in self.iter_rs_files("src"):
            masked = self.masked(path)
            stripped = self.stripped(path)
            for mod_name, path_attr, attrs in _iter_external_mod_decls(masked, stripped):
                if not CFG_TEST_RE.search(attrs):
                    continue
                target = _resolve_mod_file(path, mod_name, path_attr)
                if target is None:
                    continue
                unix_gated = _has_unix_cfg_attr(attrs)
                prev = result.get(target)
                if prev is None:
                    result[target] = unix_gated
                    queue.append(target)
                elif prev and not unix_gated:
                    result[target] = False
                    queue.append(target)

        idx = 0
        while idx < len(queue):
            test_path = queue[idx]
            idx += 1
            parent_unix = result[test_path]
            try:
                masked = self.masked(test_path)
                stripped = self.stripped(test_path)
            except OSError:
                continue
            for mod_name, path_attr, attrs in _iter_external_mod_decls(masked, stripped):
                target = _resolve_mod_file(test_path, mod_name, path_attr)
                if target is None:
                    continue
                sub_unix = parent_unix or _has_unix_cfg_attr(attrs)
                prev = result.get(target)
                if prev is None:
                    result[target] = sub_unix
                    queue.append(target)
                elif prev and not sub_unix:
                    result[target] = False
                    queue.append(target)

        self._sibling_test_files = result
        return result

    def is_sibling_test_file(self, path: pathlib.Path) -> bool:
        return path.resolve() in self._ensure_sibling_test_files()

    def is_unix_gated_test_file(self, path: pathlib.Path) -> bool:
        return self._ensure_sibling_test_files().get(path.resolve(), False)

    def stripped_prod(self, path: pathlib.Path) -> str:
        cached = self._stripped_prod.get(path)
        if cached is not None:
            return cached
        if self.is_sibling_test_file(path):
            text = _mask_keep_newlines(self.stripped(path))
        else:
            text = strip_cfg_test_items(self.stripped(path))
        self._stripped_prod[path] = text
        return text

    def masked_prod(self, path: pathlib.Path) -> str:
        cached = self._masked_prod.get(path)
        if cached is not None:
            return cached
        if self.is_sibling_test_file(path):
            text = _mask_keep_newlines(self.masked(path))
        else:
            text = strip_cfg_test_items(self.masked(path))
        self._masked_prod[path] = text
        return text

    def cfg_spans(
        self, text: str, pattern: re.Pattern[str], *, allow_field: bool = False
    ) -> list[tuple[int, int]]:
        key = (id(text), pattern.pattern, allow_field)
        cached = self._cfg_spans.get(key)
        if cached is not None and cached[0] is text:
            return cached[1]
        spans = find_cfg_item_spans(text, pattern, allow_field=allow_field)
        self._cfg_spans[key] = (text, spans)
        return spans

    def impl_or_trait_spans(self, text: str) -> list[tuple[int, int]]:
        key = id(text)
        cached = self._impl_trait_spans.get(key)
        if cached is not None and cached[0] is text:
            return cached[1]
        spans = find_impl_or_trait_spans(text)
        self._impl_trait_spans[key] = (text, spans)
        return spans

    def line_no(self, text: str, offset: int) -> int:
        key = id(text)
        cached = self._line_offsets.get(key)
        if cached is not None and cached[0] is text:
            offsets = cached[1]
        else:
            offsets = build_line_offsets(text)
            self._line_offsets[key] = (text, offsets)
        return bisect.bisect_left(offsets, offset) + 1
