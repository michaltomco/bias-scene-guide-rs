#!/usr/bin/env bash
# Shared Cargo build-environment resolution for scripts/check and scripts/capture-ui.
# Pure Bash built-ins are preferred so minimal-PATH test fixtures work cleanly.

maple_setup_cargo_env() {
  if [[ -z "${RUSTC_WRAPPER+x}" && -z "${CARGO_BUILD_RUSTC_WRAPPER+x}" ]] && command -v sccache >/dev/null 2>&1; then
    export RUSTC_WRAPPER=sccache
  fi

  if [[ "${OSTYPE:-}" == linux* && "${HOSTTYPE:-}" == x86_64 ]] \
    && [[ -z "${CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS+x}" \
      && -z "${RUSTFLAGS+x}" \
      && -z "${CARGO_ENCODED_RUSTFLAGS+x}" \
      && -z "${CARGO_BUILD_RUSTFLAGS+x}" ]]; then
    if command -v mold >/dev/null 2>&1; then
      export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=mold"
    elif command -v ld.lld >/dev/null 2>&1 || command -v lld >/dev/null 2>&1; then
      export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=lld"
    fi
  fi

  # Linked worktrees intentionally leave CARGO_TARGET_DIR unset (per-worktree
  # target/) to prevent concurrent worktree build/test races; sccache shares
  # compiled dependency artifacts safely across worktrees when installed.
}

maple_print_rustc_wrapper() {
  if [[ -n "${RUSTC_WRAPPER+x}" ]]; then
    printf '%s\n' "$RUSTC_WRAPPER"
  else
    printf '<unset>\n'
  fi
}

maple_print_linux_rustflags() {
  if [[ -n "${CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS+x}" ]]; then
    printf '%s\n' "$CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS"
  else
    printf '<unset>\n'
  fi
}

maple_print_target_dir() {
  if [[ -n "${CARGO_TARGET_DIR+x}" ]]; then
    printf '%s\n' "$CARGO_TARGET_DIR"
  else
    printf '<unset>\n'
  fi
}

maple_resolve_target_dir() {
  local repo_root="$1"
  if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    printf '%s\n' "$CARGO_TARGET_DIR"
  elif [[ -n "${CARGO_BUILD_TARGET_DIR:-}" ]]; then
    printf '%s\n' "$CARGO_BUILD_TARGET_DIR"
  else
    printf '%s/target\n' "$repo_root"
  fi
}
