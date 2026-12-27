## Agent skills

### Issue tracker

GitHub Issues on `michaltomco/fretline` via `gh`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five canonical labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.

## Development

- **Checks**: Run `./scripts/check` before pushing (fresh clones: `git config core.hooksPath .githooks`).
- **`src/ui/` layout**: Split into cohesive submodules (`mod.rs`, `css.rs`, `dropdowns.rs`, `timeline.rs`, `songs_dialog.rs`, `stem_dialog.rs`, `edit_drawer.rs`, `looper.rs`, `practice_rec.rs`, `tabs_drawer.rs`, `transport.rs`, `tuner_view.rs`, `recording.rs`, `build_player.rs`, `run.rs`).

## UI rules

### Floating toolbar dropdown alignment

- **Left-side toolbar dropdowns** (`Sound`, `Transpose`, `BiasSound`, `Metronome`, `Tuner`) MUST align their **left edge** to the anchor button's left edge (`DropdownAlign::Start`, GTK `Align::Start` + `margin_start`) and expand rightward.
- **Right-side toolbar dropdowns** (`Edit` [Scene], `Looper`, `Practice`) MUST align their **right edge** to the anchor button's right edge (`DropdownAlign::End`, GTK `Align::End` + `margin_end`) and expand leftward — never approximate right-edge alignment via `Align::Start` + `margin_start`.
