"""Shared Rust lexing, literal-skipping, and span helpers for static guardrails."""

from __future__ import annotations

import re

CFG_TEST_RE = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]")
FN_DEF_PREFIX_RE = re.compile(r"\bfn\s+$")
NON_UI_MACRO_CALL_RE = re.compile(
    r"\b(?:eprintln|println|eprint|print|panic|unreachable|todo|unimplemented|"
    r"assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|debug_assert_ne)!\s*[\(\[{]$"
)


def strip_rust_comments(source: str, mask_literals: bool = False) -> str:
    """Replace Rust comments (and optionally literal interiors) with spaces, preserving newlines."""
    out = []
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""

        # Line comment: //, ///, //!
        if ch == "/" and nxt == "/":
            i += 2
            while i < n and source[i] != "\n":
                i += 1
            continue

        # Block comment: /* ... */ (supports Rust nesting)
        if ch == "/" and nxt == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if source[i] == "/" and i + 1 < n and source[i + 1] == "*":
                    depth += 1
                    i += 2
                elif source[i] == "*" and i + 1 < n and source[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if source[i] == "\n":
                        out.append("\n")
                    i += 1
            out.append(" ")
            continue

        # Raw string literal: r"...", r#"..."#, br"...", br#"..."#, cr"...", cr#"..."#
        at_boundary = i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_")
        raw_prefix_len = 0
        if at_boundary:
            if ch == "r":
                raw_prefix_len = 1
            elif ch in ("b", "c") and nxt == "r":
                raw_prefix_len = 2
        if raw_prefix_len:
            j = i + raw_prefix_len
            while j < n and source[j] == "#":
                j += 1
            if j < n and source[j] == '"':
                hashes = j - (i + raw_prefix_len)
                end_delim = '"' + ("#" * hashes)
                out.append(source[i : j + 1])
                i = j + 1
                while i < n:
                    if source.startswith(end_delim, i):
                        out.append(end_delim)
                        i += len(end_delim)
                        break
                    if mask_literals and source[i] != "\n":
                        out.append(" ")
                    else:
                        out.append(source[i])
                    i += 1
                continue

        # Char / byte-char literal: 'a', '\'', '"', b'"', b'\''
        char_q = -1
        if ch == "'":
            char_q = i
        elif ch == "b" and nxt == "'" and at_boundary:
            char_q = i + 1
        if char_q >= 0:
            if char_q + 1 < n and source[char_q + 1] == "\\":
                k = char_q + 3
                limit = min(n, char_q + 12)
                while k < limit and source[k] not in ("\n", "'"):
                    k += 1
                if k < limit and source[k] == "'":
                    if mask_literals:
                        out.append(source[i : char_q + 1])
                        out.append(" " * (k - (char_q + 1)))
                        out.append("'")
                    else:
                        out.append(source[i : k + 1])
                    i = k + 1
                    continue
            elif char_q + 2 < n and source[char_q + 1] != "\n" and source[char_q + 2] == "'":
                if mask_literals:
                    out.append(source[i : char_q + 1])
                    out.append(" ")
                    out.append("'")
                else:
                    out.append(source[i : char_q + 3])
                i = char_q + 3
                continue

        # Normal string literal: "..." (also handles b"..." and c"..." interiors)
        if ch == '"':
            out.append(ch)
            i += 1
            while i < n:
                c = source[i]
                if c == "\\" and i + 1 < n:
                    if mask_literals:
                        out.append(" ")
                        out.append("\n" if source[i + 1] == "\n" else " ")
                    else:
                        out.append(c)
                        out.append(source[i + 1])
                    i += 2
                    continue
                i += 1
                if c == '"':
                    out.append(c)
                    break
                if mask_literals and c != "\n":
                    out.append(" ")
                else:
                    out.append(c)
            continue

        out.append(ch)
        i += 1

    return "".join(out)


def skip_rust_literal(src: str, i: int) -> int:
    """If a Rust string/raw-string/char literal starts at `i`, return end offset; else -1."""
    n = len(src)
    ch = src[i]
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
        k = str_q + 1
        while k < n:
            if src[k] == "\\" and k + 1 < n:
                k += 2
                continue
            if src[k] == '"':
                return k + 1
            k += 1
        return n

    return -1


def find_matching_delimiter(src: str, open_idx: int, open_ch: str, close_ch: str) -> int:
    """Given `src[open_idx] == open_ch`, return offset just past its matching `close_ch`."""
    n = len(src)
    j = open_idx + 1
    depth = 1
    while j < n and depth > 0:
        sk = skip_rust_literal(src, j)
        if sk > j:
            j = sk
            continue
        if src[j] == open_ch:
            depth += 1
        elif src[j] == close_ch:
            depth -= 1
        j += 1
    return j


def blank_spans(source: str, spans: list[tuple[int, int]]) -> str:
    """Replace each `(start, end)` span with spaces, preserving newlines."""
    if not spans:
        return source
    chars = list(source)
    for start, end in spans:
        for k in range(start, end):
            if chars[k] != "\n":
                chars[k] = " "
    return "".join(chars)


def find_cfg_item_spans(
    source: str, pattern: re.Pattern[str], *, allow_field: bool = False
) -> list[tuple[int, int]]:
    """Return `(start, end)` byte spans for items (or optionally struct fields) matching `pattern`."""
    spans: list[tuple[int, int]] = []
    n = len(source)
    pos = 0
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
        is_field = allow_field and bool(
            re.match(
                r"(?:pub(?:\s*\([^)]*\))?\s+)?[A-Za-z_][A-Za-z0-9_]*\s*:",
                source[i:],
            )
        )
        brace_depth = 0
        paren_depth = 0
        while i < n:
            sk = skip_rust_literal(source, i)
            if sk > i:
                i = sk
                continue
            ch = source[i]
            if ch == "(":
                paren_depth += 1
            elif ch == ")":
                paren_depth = max(0, paren_depth - 1)
            elif ch == "{":
                brace_depth += 1
            elif ch == "}":
                if is_field and brace_depth == 0 and paren_depth == 0:
                    break
                brace_depth -= 1
                if brace_depth <= 0 and paren_depth == 0:
                    i += 1
                    break
            elif ch == "," and is_field and brace_depth == 0 and paren_depth == 0:
                i += 1
                break
            elif ch == ";" and brace_depth == 0 and paren_depth == 0:
                i += 1
                break
            i += 1
        spans.append((start, min(i, n)))
        pos = i
    return spans


def strip_cfg_test_items(source: str) -> str:
    """Replace each `#[cfg(test)]`-annotated item with spaces, preserving newlines."""
    return blank_spans(source, find_cfg_item_spans(source, CFG_TEST_RE, allow_field=True))


IMPL_OR_TRAIT_RE = re.compile(
    r"(?:pub(?:\s*\([^)]*\))?\s+)?(?:unsafe\s+)?(?:impl|trait)\b"
)


def find_impl_or_trait_spans(source: str) -> list[tuple[int, int]]:
    """Return `(open_brace, close_end)` byte spans for item-level `impl` and `trait` bodies."""
    spans: list[tuple[int, int]] = []
    n = len(source)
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
            sk = skip_rust_literal(source, i)
            if sk > i:
                i = sk
                continue
            ch = source[i]
            if ch == "(":
                paren_depth += 1
            elif ch == ")":
                paren_depth = max(0, paren_depth - 1)
            elif ch == ";" and paren_depth == 0:
                break
            elif ch == "{" and paren_depth == 0:
                end = find_matching_delimiter(source, i, "{", "}")
                spans.append((i, end))
                break
            i += 1
    return spans


def extract_rust_string_literals(source: str):
    """Yield `(start_offset, end_offset, content)` for normal and raw string literals."""
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""
        at_boundary = i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_")

        if at_boundary and ch in ("b", "c"):
            if nxt == '"' or nxt == "'" or (nxt == "r" and i + 2 < n and source[i + 2] in ('"', "#")):
                sk = skip_rust_literal(source, i)
                if sk > i:
                    i = sk
                    continue
        if ch == "'":
            sk = skip_rust_literal(source, i)
            if sk > i:
                i = sk
                continue

        if at_boundary and ch == "r":
            j = i + 1
            while j < n and source[j] == "#":
                j += 1
            if j < n and source[j] == '"':
                hashes = j - (i + 1)
                end_delim = '"' + ("#" * hashes)
                k = source.find(end_delim, j + 1)
                if k >= 0:
                    yield (i, k + len(end_delim), source[j + 1 : k])
                    i = k + len(end_delim)
                    continue
                yield (i, n, source[j + 1 :])
                return

        if ch == '"':
            sk = skip_rust_literal(source, i)
            if sk > i:
                yield (i, sk, source[i + 1 : sk - 1])
                i = sk
                continue

        i += 1


def compute_attribute_and_macro_spans(src: str) -> list[tuple[int, int]]:
    """Return `(start, end)` byte spans for Rust attributes and non-UI diagnostic/assert macros."""
    spans = []
    n = len(src)
    i = 0
    while i < n:
        sk = skip_rust_literal(src, i)
        if sk > i:
            i = sk
            continue
        if src.startswith("#[", i) or src.startswith("#![", i):
            open_idx = i + (2 if src[i + 1] == "!" else 1)
            j = find_matching_delimiter(src, open_idx, "[", "]")
            spans.append((i, j))
            i = j
            continue
        if src[i] == "!" and i + 1 < n:
            k = i + 1
            while k < n and src[k].isspace():
                k += 1
            if k < n and src[k] in "([{":
                prefix = src[max(0, i - 24) : k + 1]
                if NON_UI_MACRO_CALL_RE.search(prefix):
                    open_ch = src[k]
                    close_ch = {"(": ")", "[": "]", "{": "}"}[open_ch]
                    j = find_matching_delimiter(src, k, open_ch, close_ch)
                    spans.append((k, j))
                    i = j
                    continue
        i += 1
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
    while i < inner_end:
        sk = skip_rust_literal(src, i)
        if sk > i:
            i = sk
            continue
        ch = src[i]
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
        elif ch == "," and paren_depth == 0 and bracket_depth == 0 and brace_depth == 0:
            _append_arg(seg_start, i)
            seg_start = i + 1
        i += 1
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
    before = src[:match_start].rstrip()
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
