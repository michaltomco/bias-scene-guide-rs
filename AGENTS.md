## Agent skills

### Issue tracker

GitHub Issues on `michaltomco/fretline` via `gh`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five canonical labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.

### Coding standards

For code review and standards audits, read `CODING_STANDARDS.md` (review-only judgement rules not enforced by `./scripts/check`).

## Development

- **Checks**: Use `./scripts/check --check` for fast typechecks, `./scripts/check --test <filter>` for targeted TDD runs, and `./scripts/check` (or `--fix-fmt`) before pushing (fresh clones: `git config core.hooksPath .githooks`).
- **`src/ui/` layout**: Split into cohesive submodules under `src/ui/`; inspect the directory directly rather than caching filenames here.

## UI Design System & Guardrails

- **When modifying `src/ui/`, `src/icons.rs`, `src/theme.rs`, or `src/toolbar_dropdowns.rs`**: read `docs/agents/ui-design-system.md` (and `docs/adr/0007-ui-design-system-and-agent-enforcement.md`) before editing.
- **Stop-and-Ask Amendment Rule**: Never silently modify `clippy.toml`, `scripts/check-guardrails`, `src/ui/css.rs` selectors, or add variants to `UiClass`, `UiState`, `UiIcon`, `ButtonVariant`, or `ThemeColor` just to make a feature compile or pass checks. Stop, explain which constraint was hit and why, and wait for explicit user approval of a Design System amendment.
- **Visual verification**: Whenever modifying `src/ui/`, `src/icons.rs`, `src/theme.rs`, or `src/toolbar_dropdowns.rs`, run `./scripts/capture-ui` (`--components` for widget/theme changes; `--theme dark,light` batching / `--no-build` for multi-capture sweeps across wide `1260×780` + compact `560×720`) and visually inspect the generated PNGs in `target/ui-snapshots/`.
