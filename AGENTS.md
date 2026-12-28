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

## UI rules

### Floating toolbar dropdown alignment

- **Left-side toolbar dropdowns** MUST align their **left edge** to the anchor button's left edge (`DropdownAlign::Start`, GTK `Align::Start` + `margin_start`) and expand rightward.
- **Right-side toolbar dropdowns** MUST align their **right edge** to the anchor button's right edge (`DropdownAlign::End`, GTK `Align::End` + `margin_end`) and expand leftward — never approximate right-edge alignment via `Align::Start` + `margin_start`.
- The authoritative dropdown inventory lives in `src/toolbar_dropdowns.rs` and its unit tests.
