"""Maple static guardrails package."""

from __future__ import annotations

import pathlib

from .repo_checks import (
    check_capture_surface_parity,
    check_doc_pointers,
    check_stems_dsp_zero_torch,
    check_stems_python_syntax,
)
from .rust_checks import (
    PURE_DOMAIN_MODULES,
    check_cfg_unix_dead_code,
    check_inner_clippy_allows,
    check_outer_clippy_allows,
    check_pure_domain_modules,
    check_spawn_parent_death,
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


def run_all_checks(
    repo_root: pathlib.Path,
    modules: list[str] | tuple[str, ...] | None = None,
) -> list[str]:
    """Run all static guardrails against `repo_root` and return diagnostic strings."""
    root = repo_root.resolve()
    errors: list[str] = []
    target_modules = PURE_DOMAIN_MODULES if modules is None else modules

    check_pure_domain_modules(root, target_modules, errors)
    check_inner_clippy_allows(root, errors)
    check_outer_clippy_allows(root, errors)
    check_spawn_parent_death(root, errors)
    check_cfg_unix_dead_code(root, errors)
    check_doc_pointers(root, errors)
    check_css_color_purity(root, errors)
    check_banned_unicode_ui_glyphs(root, errors)
    check_disallowed_methods_lock(root, errors)
    check_help_spec_click_filler(root, errors)
    check_ui_copy_limits(root, errors)
    check_glossary_avoid_terms(root, errors)
    check_stems_python_syntax(root, errors)
    check_stems_dsp_zero_torch(root, errors)
    check_capture_surface_parity(root, errors)
    return errors
