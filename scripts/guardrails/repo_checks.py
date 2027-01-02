"""Doc-pointer, stems/ Python, and capture-surface parity guardrails."""

from __future__ import annotations

import ast
import pathlib
import re

from .rust_scan import (
    ScanContext,
    find_matching_delimiter,
    skip_rust_literal,
    strip_rust_comments,
)

BACKTICK_RE = re.compile(r"`([^`\n]+)`")
MD_LINK_RE = re.compile(r"\[[^\]]*\]\(([^)\n]+)\)")
DOCS_DIR_RE = re.compile(r"^docs/(?:[^/\s]+/)+$")
CODE_PATH_PREFIXES = ("src/", "crates/", "scripts/", ".githooks/", ".github/")
CODE_PATH_SKIP_CHARS = frozenset("<>*[]")
URL_SCHEME_RE = re.compile(r"^(?:https?://|mailto:)", re.IGNORECASE)

STEMS_DSP_FORBIDDEN_IMPORTS = {"torch", "audio_separator", "msst_runner"}

CAPTURE_OPEN_MATCH_RE = re.compile(
    r"capture\.open_surface\.as_deref\(\)\s*\{\s*match\s+surface\s*\{"
)
CAPTURE_SURFACE_FLAG_RE = re.compile(r"^\s*--surface\b")
CAPTURE_OPTION_START_RE = re.compile(r"^\s*-{1,2}[A-Za-z]")


def extract_doc_pointers(text: str) -> list[str]:
    candidates = []
    seen = set()
    raw_targets = []
    for m in MD_LINK_RE.finditer(text):
        raw_targets.append(m.group(1))
    for m in BACKTICK_RE.finditer(text):
        raw_targets.append(m.group(1))

    for raw in raw_targets:
        target = raw.strip().split("#", 1)[0].strip()
        if not target:
            continue
        if URL_SCHEME_RE.match(target):
            continue
        if any(ch in CODE_PATH_SKIP_CHARS for ch in target) or "..." in target:
            continue
        if any(ch.isspace() for ch in target):
            continue
        while target.startswith("./"):
            target = target[2:]
        if not target:
            continue
        is_md = target.endswith(".md")
        is_docs_dir = bool(DOCS_DIR_RE.match(target))
        is_code_path = target.startswith(CODE_PATH_PREFIXES)
        if (is_md or is_docs_dir or is_code_path) and target not in seen:
            seen.add(target)
            candidates.append(target)
    return candidates


def check_doc_pointers(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    agents_md = repo_root / "AGENTS.md"
    if not agents_md.is_file():
        out_errors.append("AGENTS.md: missing agent entry guide")
        return
    docs_to_check = [agents_md]
    coding_standards = repo_root / "CODING_STANDARDS.md"
    if coding_standards.is_file():
        docs_to_check.append(coding_standards)
    agents_docs_dir = repo_root / "docs/agents"
    if agents_docs_dir.is_dir():
        docs_to_check.extend(sorted(agents_docs_dir.glob("*.md")))
    for doc_path in docs_to_check:
        rel_doc = doc_path.relative_to(repo_root).as_posix()
        content = doc_path.read_text(encoding="utf-8")
        for pointer in extract_doc_pointers(content):
            if doc_path != agents_md and "/" not in pointer:
                continue
            if not (repo_root / pointer).exists():
                out_errors.append(f"{rel_doc}: missing doc pointer '{pointer}'")


def _check_python_dir_syntax(
    repo_root: pathlib.Path, rel_dir: str, out_errors: list[str]
) -> None:
    target_dir = repo_root / rel_dir
    if not target_dir.is_dir():
        return
    for path in sorted(target_dir.rglob("*.py")):
        if "__pycache__" in path.parts:
            continue
        rel = path.relative_to(repo_root).as_posix()
        try:
            ast.parse(path.read_text(encoding="utf-8"), filename=rel)
        except SyntaxError as exc:
            out_errors.append(f"{rel}:{exc.lineno or 1}: Python syntax error: {exc.msg}")


def check_stems_python_syntax(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    _check_python_dir_syntax(repo_root, "stems", out_errors)


def check_guardrails_python_syntax(
    repo_root: pathlib.Path, out_errors: list[str]
) -> None:
    _check_python_dir_syntax(repo_root, "scripts/guardrails", out_errors)


def check_stems_dsp_zero_torch(repo_root: pathlib.Path, out_errors: list[str]) -> None:
    dsp_path = repo_root / "stems/dsp.py"
    if not dsp_path.is_file():
        return
    try:
        tree = ast.parse(dsp_path.read_text(encoding="utf-8"), filename="stems/dsp.py")
    except SyntaxError:
        return
    for node in ast.walk(tree):
        candidates: list[str] = []
        if isinstance(node, ast.Import):
            candidates = [alias.name.split(".", 1)[0] for alias in node.names]
        elif isinstance(node, ast.ImportFrom):
            root_mod = (node.module or "").split(".", 1)[0]
            if root_mod:
                candidates = [root_mod]
            elif node.level > 0:
                candidates = [alias.name for alias in node.names]
        for mod in candidates:
            if mod in STEMS_DSP_FORBIDDEN_IMPORTS:
                out_errors.append(
                    f"stems/dsp.py:{node.lineno}: forbidden import '{mod}' "
                    f"in zero-PyTorch module stems/dsp.py"
                )


def _parse_capture_ui_surfaces(capture_path: pathlib.Path) -> tuple[list[str], str | None]:
    text = capture_path.read_text(encoding="utf-8")
    lines = text.splitlines()
    block_lines: list[str] = []
    in_flag = False
    for line in lines:
        if not in_flag:
            if CAPTURE_SURFACE_FLAG_RE.search(line):
                in_flag = True
                block_lines.append(line)
        else:
            if not line.strip() or CAPTURE_OPTION_START_RE.match(line):
                break
            block_lines.append(line)
    if not block_lines:
        return [], "scripts/capture-ui: could not find --surface help block in usage()"
    block = " ".join(part.strip() for part in block_lines)
    m = re.search(r"\([^)]*;([^)]*)\)", block)
    if not m:
        return [], "scripts/capture-ui: could not find '; <surfaces>)' list in --surface help text"
    raw_list = m.group(1)
    surfaces = [item.strip() for item in raw_list.split(",") if item.strip()]
    if not surfaces:
        return [], "scripts/capture-ui: --surface help list is empty"
    return surfaces, None


def _parse_run_rs_capture_arms(
    run_rs_path: pathlib.Path, *, ctx: ScanContext | None = None
) -> tuple[list[list[str]], str | None]:
    src = (
        ctx.stripped(run_rs_path)
        if ctx is not None
        else strip_rust_comments(run_rs_path.read_text(encoding="utf-8"))
    )
    m = CAPTURE_OPEN_MATCH_RE.search(src)
    if not m:
        return [], "src/ui/run.rs: could not find `capture.open_surface.as_deref() { match surface {` block"
    open_brace = m.end() - 1
    end_brace = find_matching_delimiter(src, open_brace, "{", "}")
    body = src[open_brace + 1 : end_brace]
    arms: list[list[str]] = []
    n = len(body)

    def _scan_to_terminator(start: int, terminator: str) -> int:
        depth = 0
        j = start
        while j < n:
            sk = skip_rust_literal(body, j)
            if sk > j:
                j = sk
                continue
            ch = body[j]
            if ch in "([{":
                depth += 1
            elif ch in ")]}":
                depth = max(0, depth - 1)
            elif depth == 0 and body.startswith(terminator, j):
                return j
            j += 1
        return -1

    i = 0
    while i < n:
        while i < n and (body[i].isspace() or body[i] == ","):
            i += 1
        if i >= n:
            break
        pat_start = i
        arrow_pos = _scan_to_terminator(i, "=>")
        if arrow_pos < 0:
            break
        pattern = body[pat_start:arrow_pos].strip()
        if pattern != "_":
            names = [m_lit.group(1) for m_lit in re.finditer(r'"([^"]+)"', pattern)]
            if names:
                arms.append(names)
        i = arrow_pos + 2
        while i < n and body[i].isspace():
            i += 1
        if i < n and body[i] == "{":
            i = find_matching_delimiter(body, i, "{", "}")
        else:
            comma_pos = _scan_to_terminator(i, ",")
            i = comma_pos + 1 if comma_pos >= 0 else n
    if not arms:
        return [], "src/ui/run.rs: no --capture-open match arms found"
    return arms, None


def check_capture_surface_parity(
    repo_root: pathlib.Path, out_errors: list[str], *, ctx: ScanContext | None = None
) -> None:
    capture_path = repo_root / "scripts/capture-ui"
    run_rs_path = repo_root / "src/ui/run.rs"
    has_capture = capture_path.is_file()
    has_run_rs = run_rs_path.is_file()
    if not has_capture and not has_run_rs:
        return
    if not has_capture:
        out_errors.append(
            "scripts/capture-ui: missing file required for capture-surface parity check "
            "(src/ui/run.rs is present)"
        )
        return
    if not has_run_rs:
        out_errors.append(
            "src/ui/run.rs: missing file required for capture-surface parity check "
            "(scripts/capture-ui is present)"
        )
        return

    advertised, cap_err = _parse_capture_ui_surfaces(capture_path)
    if cap_err:
        out_errors.append(cap_err)
        return
    arms, run_err = _parse_run_rs_capture_arms(run_rs_path, ctx=ctx)
    if run_err:
        out_errors.append(run_err)
        return

    advertised_set = set(advertised)
    all_known = {name for arm in arms for name in arm}
    for arm in arms:
        if not any(name in advertised_set for name in arm):
            canonical = arm[0]
            out_errors.append(
                f"scripts/capture-ui: missing capture surface '{canonical}' "
                f"from --surface help list (defined in src/ui/run.rs)"
            )
    for name in advertised:
        if name not in all_known:
            out_errors.append(
                f"scripts/capture-ui: stale capture surface '{name}' "
                f"in --surface help list (no matching --capture-open arm in src/ui/run.rs)"
            )
