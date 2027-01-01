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
    check_ui_refcell_borrow_across_handle,
    check_ungated_unix_test_paths,
    check_windows_needless_return,
)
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
    errors: list[str] = []

    check_pure_domain_modules(root, PURE_DOMAIN_MODULES, errors)
    check_inner_clippy_allows(root, errors)
    check_outer_clippy_allows(root, errors)
    check_spawn_parent_death(root, errors)
    check_cfg_unix_dead_code(root, errors)
    check_cfg_unix_imports(root, errors)
    check_cfg_unix_test_helpers(root, errors)
    check_windows_needless_return(root, errors)
    check_ungated_unix_test_paths(root, errors)
    check_ui_refcell_borrow_across_handle(root, errors)
    check_recording_ui_borrow_mut_rebuilds(root, errors)
    check_doc_pointers(root, errors)
    check_css_color_purity(root, errors)
    check_banned_unicode_ui_glyphs(root, errors)
    check_disallowed_methods_lock(root, errors)
    check_help_spec_click_filler(root, errors)
    check_ui_copy_limits(root, errors)
    check_glossary_avoid_terms(root, errors)
    check_stems_python_syntax(root, errors)
    check_guardrails_python_syntax(root, errors)
    check_stems_dsp_zero_torch(root, errors)
    check_capture_surface_parity(root, errors)
    return errors
