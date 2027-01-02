"""Maple static guardrails package."""

from __future__ import annotations

import pathlib

from .repo_checks import (
    check_capture_surface_parity,
    check_doc_pointers,
    check_guardrails_python_syntax,
    check_stems_dsp_zero_torch,
    check_stems_python_syntax,
)
from .rust_checks import (
    PURE_DOMAIN_MODULES,
    check_cfg_unix_dead_code,
    check_cfg_unix_imports,
    check_cfg_unix_test_helpers,
    check_inner_clippy_allows,
    check_outer_clippy_allows,
    check_pure_domain_modules,
    check_recording_ui_borrow_mut_rebuilds,
    check_spawn_parent_death,
    check_ui_playback_dispatch_seam,
    check_ui_refcell_borrow_across_handle,
    check_ungated_unix_test_paths,
    check_windows_needless_return,
)
from .rust_scan import ScanContext
from .ui_checks import (
    check_banned_unicode_ui_glyphs,
    check_css_color_purity,
    check_disallowed_methods_lock,
    check_glossary_avoid_terms,
    check_help_spec_click_filler,
    check_ui_copy_limits,
)

__all__ = ["PURE_DOMAIN_MODULES", "run_all_checks"]


def run_all_checks(repo_root: pathlib.Path) -> list[str]:
    """Run all static guardrails against `repo_root` and return diagnostic strings."""
    root = repo_root.resolve()
    ctx = ScanContext(root)
    errors: list[str] = []

    check_pure_domain_modules(root, PURE_DOMAIN_MODULES, errors, ctx=ctx)
    check_inner_clippy_allows(root, errors, ctx=ctx)
    check_outer_clippy_allows(root, errors, ctx=ctx)
    check_spawn_parent_death(root, errors, ctx=ctx)
    check_cfg_unix_dead_code(root, errors, ctx=ctx)
    check_cfg_unix_imports(root, errors, ctx=ctx)
    check_cfg_unix_test_helpers(root, errors, ctx=ctx)
    check_windows_needless_return(root, errors, ctx=ctx)
    check_ungated_unix_test_paths(root, errors, ctx=ctx)
    check_ui_refcell_borrow_across_handle(root, errors, ctx=ctx)
    check_ui_playback_dispatch_seam(root, errors, ctx=ctx)
    check_recording_ui_borrow_mut_rebuilds(root, errors, ctx=ctx)
    check_doc_pointers(root, errors)
    check_css_color_purity(root, errors, ctx=ctx)
    check_banned_unicode_ui_glyphs(root, errors, ctx=ctx)
    check_disallowed_methods_lock(root, errors, ctx=ctx)
    check_help_spec_click_filler(root, errors, ctx=ctx)
    check_ui_copy_limits(root, errors, ctx=ctx)
    check_glossary_avoid_terms(root, errors, ctx=ctx)
    check_stems_python_syntax(root, errors)
    check_guardrails_python_syntax(root, errors)
    check_stems_dsp_zero_torch(root, errors)
    check_capture_surface_parity(root, errors, ctx=ctx)
    return errors
