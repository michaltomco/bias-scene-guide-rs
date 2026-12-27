## Agent skills

### Issue tracker

GitHub Issues on `michaltomco/bias-scene-guide-rs` via `gh`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five canonical labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.

## Development

- **Checks**: Run `./scripts/check` (`RUSTFLAGS="-D warnings" cargo check --all-targets` + `cargo test`) before committing.
- **UI map**: When reading or editing `src/ui.rs`, consult `docs/ui-map.md` first for section anchors instead of scanning the file linearly.

## UI rules

### Floating toolbar dropdown alignment

- **Left-side toolbar dropdowns** (`Sound`, `Transpose`, `BiasSound`, `Metronome`, `Tuner`) MUST align their **left edge** to the anchor button's left edge (`DropdownAlign::Start`, GTK `Align::Start` + `margin_start`) and expand rightward.
- **Right-side toolbar dropdowns** (`Edit` [Scene], `Looper`) MUST align their **right edge** to the anchor button's right edge (`DropdownAlign::End`, GTK `Align::End` + `margin_end`) and expand leftward — never approximate right-edge alignment via `Align::Start` + `margin_start`.
