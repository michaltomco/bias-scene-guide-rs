# Coding Standards

Review-only rules for judgement calls not enforced by `./scripts/check`.

1. **Atomic multi-field persistence**: Update related fields in `songs.json` or `metronome.json` within a single atomic write. When an action mutates a primary file (`metronome.json`) and mirrors metadata into a secondary file (`manifest.json`), abort before updating the secondary file if the primary write fails, and persist any unpersisted siblings when bootstrapping a new `metronome.json`.
2. **Surface persistence errors**: Log (`eprintln!`) or display inline errors when disk writes or preset linking fail; avoid silently discarding `Result`s (`let _ = ...` or `let Ok(...) = ... else { return; }`).
3. **Derive playback & MIDI flags after state transition**: Compute flags such as `will_auto_switch` and Recording Loop seeding inputs from the newly active Song / Preset Set markers rather than pre-switch state.
4. **Glossary-aligned user-facing strings**: Labels, tooltips, and placeholders use canonical terms from `GLOSSARY.md` (e.g. `loop` not `slot`, `Preset Set` / `Set` not `Rig`).
5. **Toolbar dropdown alignment**: Preserve `DropdownAlign::Start` for left-side dropdowns and `DropdownAlign::End` (`Align::End` + `margin_end`) for right-side dropdowns (`Edit`, `Looper`), as documented in `AGENTS.md`.
6. **Read-only BIAS FX 2 `GlobalPresets/`**: Never mutate BIAS FX 2's `GlobalPresets/` directly from the app (`docs/adr/0005-multi-preset-sets-and-per-set-timelines.md`), and never silently re-link a Preset owned by another Song.
