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

- **Authoritative files**: `src/theme.rs` (tokens & `ThemeColor`), `src/ui/kit/` (typed widgets, `UiClass`/`UiState`/`UiIcon`, delayed help & `SheetHost`), `src/ui/css.rs` (token-only component CSS), `src/toolbar_dropdowns.rs` (overlay state machine, alignment & policy), and `docs/adr/0007-ui-design-system-and-agent-enforcement.md`.
- **Floating toolbar dropdown alignment**:
  - **Left-side toolbar dropdowns** MUST align their **left edge** to the anchor button's left edge (`DropdownAlign::Start`, GTK `Align::Start` + `margin_start`) and expand rightward.
  - **Right-side toolbar dropdowns** MUST align their **right edge** to the anchor button's right edge (`DropdownAlign::End`, GTK `Align::End` + `margin_end`) and expand leftward — never approximate right-edge alignment via `Align::Start` + `margin_start`.
- **Floating sub-dropdown menus** (inside popovers, e.g. BIAS Presets, BIAS Output, Tab Parts):
  - Mount on `card_overlay` *after* parent popovers (`UiClass::PopoverFrame`) so they float above without pushing sibling rows down.
  - Use `BtnAction` trigger buttons (`TextBody` + optional `TextMono`/`TextMuted` + `UiIcon::ChevronDown`), switching all child text & chevron to `--on-accent` when active.
  - Use `UiClass::BtnCardRow` (`500 11px sans-serif`, `4px` vertical row spacing, `--accent` selected outline) for every option row — matching the BIAS Presets dropdown look.
  - Mirror alignment with the parent side (`DropdownAlign::Start` expanding rightward on left-side controls; `DropdownAlign::End` expanding leftward on right-side controls).
  - Never call `set_visible(...)` while holding an `App` `RefCell` borrow (extract handles, drop borrow, then toggle visibility).
- **Power & `−`/`+` controls**:
  - Use one canonical `28×28` `BtnFlatIcon` + `UiIcon::Power` design placed on the side closest to its toolbar anchor (leftmost on left-side popovers, rightmost on right-side popovers).
  - Render `−`/`+` stepper buttons compact (`18×18`, `.btn-flat-icon.is-compact` / `.loop-nudge`, `Align::Center`) while keeping the `−`/`+` glyph at full size.
- **Stop-and-Ask Amendment Rule**: Never silently modify `clippy.toml`, `scripts/check-guardrails`, `src/ui/css.rs` selectors, or add variants to `UiClass`, `UiState`, `UiIcon`, `ButtonVariant`, or `ThemeColor` just to make a feature compile or pass checks. Stop, explain which constraint was hit and why, and wait for explicit user approval of a Design System amendment.
- **Visual verification**: Whenever modifying `src/ui/`, `src/icons.rs`, `src/theme.rs`, or `src/toolbar_dropdowns.rs`, run `./scripts/capture-ui` (`--components` for widget/theme changes; full-window wide `1260×780` + compact `560×720` for layout/toolbar/overlay changes) and visually inspect the generated PNGs in `target/ui-snapshots/`.
