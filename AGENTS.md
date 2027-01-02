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

- **Inner loop**: `./scripts/check --fast [-p <pkg>]` (`fmt --check`, guardrails, `clippy -D warnings`); `./scripts/check --test [-p <pkg>] [filter]` for targeted Rust TDD; `./scripts/test-guardrails [filter]` and `./scripts/check --stems-test [filter]` for Python suites.
- **Headless core**: `env -u DISPLAY -u WAYLAND_DISPLAY ./scripts/check --test -p maple-core [filter]` and `./scripts/check --fast -p maple-core` run without a display server or `xvfb-run`.
- **Full suite & flags**: Run `./scripts/check --fix-fmt` (implementers) or `./scripts/check` (check-only; also run by `.githooks/pre-push` — fresh clones: `git config core.hooksPath .githooks`). See `./scripts/check --help` for all flags, `--workspace` defaults, and `MAPLE_USE_CARGO_TEST=1`.
- **CI & worktrees**: Watch CI runs compactly with `gh run watch <run-id> --exit-status --compact -i 30` and inspect failed jobs with `gh run view <run-id> --log-failed` (or `--job <job-id> --log-failed`). Prune stale merged sibling worktrees after landing changes with `git worktree remove <path>` and `git worktree prune`.

## UI Design System & Guardrails

- **Before modifying `src/ui/`, `src/icons.rs`, `crates/maple-core/src/theme.rs`, or `crates/maple-core/src/toolbar_dropdowns.rs`**: read `docs/agents/ui-design-system.md` for layout, UI kit, and visual verification (`./scripts/capture-ui`) rules.
- **Stop-and-Ask Amendment Rule**: Never silently modify `clippy.toml`, `scripts/check-guardrails`, `scripts/guardrails/`, `src/ui/css.rs` selectors, or add variants to `UiClass`, `UiState`, `UiIcon`, `ButtonVariant`, or `ThemeColor` to pass checks — stop, explain the constraint, and wait for explicit user approval.
