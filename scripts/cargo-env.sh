#!/usr/bin/env bash
# Shared Cargo build-environment resolution for scripts/check and scripts/capture-ui.
# Pure Bash built-ins are preferred so minimal-PATH test fixtures work cleanly.

fretline_setup_cargo_env() {
  if [[ -z "${RUSTC_WRAPPER+x}" && -z "${CARGO_BUILD_RUSTC_WRAPPER+x}" ]] && command -v sccache >/dev/null 2>&1; then
    export RUSTC_WRAPPER=sccache
  fi

  if [[ -z "${CARGO_TARGET_DIR+x}" && -z "${CARGO_BUILD_TARGET_DIR+x}" ]] && command -v git >/dev/null 2>&1; then
    local git_dir git_common_dir
    git_dir="$(git rev-parse --path-format=absolute --git-dir 2>/dev/null || true)"
    git_common_dir="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
    if [[ -n "$git_dir" && -n "$git_common_dir" && "$git_dir" != "$git_common_dir" && "${git_common_dir##*/}" == ".git" ]]; then
      export CARGO_TARGET_DIR="${git_common_dir%/*}/target"
    fi
  fi
}

fretline_print_rustc_wrapper() {
  if [[ -n "${RUSTC_WRAPPER+x}" ]]; then
    printf '%s\n' "$RUSTC_WRAPPER"
  else
    printf '<unset>\n'
  fi
}

fretline_print_target_dir() {
  if [[ -n "${CARGO_TARGET_DIR+x}" ]]; then
    printf '%s\n' "$CARGO_TARGET_DIR"
  else
    printf '<unset>\n'
  fi
}

fretline_resolve_target_dir() {
  local repo_root="$1"
  if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    printf '%s\n' "$CARGO_TARGET_DIR"
  elif [[ -n "${CARGO_BUILD_TARGET_DIR:-}" ]]; then
    printf '%s\n' "$CARGO_BUILD_TARGET_DIR"
  else
    printf '%s/target\n' "$repo_root"
  fi
}
