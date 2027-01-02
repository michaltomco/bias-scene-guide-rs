## Agent skills

### Issue tracker

GitHub Issues on `michaltomco/maple` via `gh`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five canonical labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.

### Coding standards

For code review and standards audits, read `CODING_STANDARDS.md` (review-only judgement rules not enforced by `./scripts/check`).

## Development

- **Checks**: `--check`, `--fast`, `--test`, and full check default to `--workspace` whenever no `-p`/`--package` selector is passed. Use `./scripts/check --check [-p <pkg>]` for fast typechecks, `./scripts/check --fast [-p <pkg>]` for rapid Rust inner-loop verification (`fmt --check`, `check-guardrails`, and locked `clippy -D warnings`), `./scripts/check --test [-p <pkg>] <filter>` for targeted Rust TDD runs (auto-detects `cargo-nextest` when on `PATH`; set `MAPLE_USE_CARGO_TEST=1` to force `cargo test --locked`), `./scripts/test-guardrails [filter]` for guardrail Python tests, `./scripts/check --stems-test [filter]` for `stems/` Python tests (prefers `~/.local/share/bias-stems/.venv/bin/python`), `./scripts/check --fix-fmt` as the default full-check invocation for implementers, and `./scripts/check` for the check-only full suite. For headless non-GTK inner loops, run `env -u DISPLAY -u WAYLAND_DISPLAY ./scripts/check --test -p maple-core [filter]` and `./scripts/check --fast -p maple-core` — targeting only `maple-core` skips display-server checks and `xvfb-run` wrapping, while full-workspace and `-p maple` tests keep `xvfb-run`. `.githooks/pre-push` automatically runs the full check suite on push (fresh clones: `git config core.hooksPath .githooks`).
- **CI & worktrees**: Watch CI runs compactly with `gh run watch <run-id> --exit-status --compact -i 30` and inspect failed jobs with `gh run view <run-id> --log-failed` (or `--job <job-id> --log-failed`). Prune stale merged sibling worktrees after landing changes with `git worktree remove <path>` and `git worktree prune`.

## UI Design System & Guardrails

- **Before modifying `src/ui/`, `src/icons.rs`, `src/theme.rs`, or `src/toolbar_dropdowns.rs`**: read `docs/agents/ui-design-system.md` for layout, UI kit, and visual verification (`./scripts/capture-ui`) rules.
- **Stop-and-Ask Amendment Rule**: Never silently modify `clippy.toml`, `scripts/check-guardrails`, `scripts/guardrails/`, `src/ui/css.rs` selectors, or add variants to `UiClass`, `UiState`, `UiIcon`, `ButtonVariant`, or `ThemeColor` to pass checks — stop, explain the constraint, and wait for explicit user approval.
