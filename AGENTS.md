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

- **Checks**: Use `./scripts/check --check` for fast typechecks, `./scripts/check --test <filter>` for targeted Rust TDD runs, `./scripts/check --stems-test [filter]` for `stems/` Python tests (prefers `~/.local/share/bias-stems/.venv/bin/python`), and `./scripts/check` (or `--fix-fmt`) before pushing (fresh clones: `git config core.hooksPath .githooks`).

## UI Design System & Guardrails

- **Before modifying `src/ui/`, `src/icons.rs`, `src/theme.rs`, or `src/toolbar_dropdowns.rs`**: read `docs/agents/ui-design-system.md` for layout, UI kit, and visual verification (`./scripts/capture-ui`) rules.
- **Stop-and-Ask Amendment Rule**: Never silently modify `clippy.toml`, `scripts/check-guardrails`, `src/ui/css.rs` selectors, or add variants to `UiClass`, `UiState`, `UiIcon`, `ButtonVariant`, or `ThemeColor` to pass checks — stop, explain the constraint, and wait for explicit user approval.
