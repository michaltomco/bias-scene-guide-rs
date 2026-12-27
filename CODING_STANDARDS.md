# Coding Standards

Review-only rules for judgement calls not enforced by `./scripts/check`.

1. **Atomic multi-field persistence**: Update related fields in `songs.json` or `metronome.json` within a single atomic write. When an action mutates a primary file (`metronome.json`) and mirrors metadata into a secondary file (`manifest.json`), abort before updating the secondary file if the primary write fails, and persist any unpersisted siblings when bootstrapping a new `metronome.json`.
2. **Surface persistence errors**: Log (`eprintln!`) or display inline errors when disk writes or preset linking fail; avoid silently discarding `Result`s (`let _ = ...` or `let Ok(...) = ... else { return; }`).
3. **Derive playback & MIDI flags after state transition**: Compute flags such as `will_auto_switch` and Recording Loop seeding inputs from the newly active Song / Preset Set **Scene Change Timestamps** rather than pre-switch state.
4. **Glossary-aligned user-facing strings**: Labels, tooltips, and placeholders use canonical terms from `GLOSSARY.md` (e.g. **Recording Loop** / `loop` rather than `Recording slot` / `slot`, and **Preset Set** rather than `Rig`).
5. **Toolbar dropdown alignment**: Follow the single source of truth in `AGENTS.md` (`DropdownAlign::Start` vs `DropdownAlign::End`).
6. **Read-only BIAS FX 2 `GlobalPresets/` & additive M:N Preset links**: Treat BIAS FX 2's `GlobalPresets/` as read-only from the app (`docs/adr/0005-multi-preset-sets-and-per-set-timelines.md`), link **Presets** additively across **Songs** without removing existing **Song** links, and copy **Preset Sets** per-**Song** rather than mutating another **Song**'s setup (`docs/adr/0006-many-to-many-preset-links-and-copy-on-reuse-preset-sets.md`).
