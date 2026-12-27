# Many-to-many Preset links and copy-on-reuse Preset Sets

BIAS FX 2 **Presets** are often reused across multiple **Songs** (such as songs by the same band), yet tweaking a **Preset Set**'s member **Presets** or order for one **Song** must not break another **Song** that originally used it. We therefore allow many-to-many **Song** ↔ **Preset** links in the **Song Catalog**, keep **Preset Sets** owned per-**Song** with copy-on-reuse across **Songs**, key preferred **Tabs** **Part** preferences by `(song_slug, preset_or_set_key)`, and keep BIAS FX 2's `GlobalPresets/` strictly read-only.

## Considered Options

- **Single-Song Preset ownership**: Dropped because musicians routinely reuse the same BIAS FX 2 **Presets** across multiple **Songs**; blocking or silently stealing links broke multi-**Song** workflows.
- **Live-shared top-level Preset Sets across Songs**: Rejected because renaming, reordering, swapping a member **Preset**, or deleting a shared **Preset Set** for one **Song** would silently mutate or break other **Songs** relying on it.
- **Duplicating BIAS FX 2 Preset files on disk inside `GlobalPresets/`**: Rejected to preserve [ADR 0005](0005-multi-preset-sets-and-per-set-timelines.md)'s read-only `GlobalPresets/` invariant; duplicating amp/pedal tone presets remains inside BIAS FX 2.

## Consequences

- `preset_links` maps each **Preset** UUID to one or more **Song** slugs (reading both legacy single-string and array formats); connecting a **Preset** to a **Song** is additive, and unlinking removes only that **Song**'s link.
- Copying any manual or auto-grouped **Preset Set** from another **Song** creates an independent **Song**-owned **Preset Set** pre-filled with the same member **Presets** and the target **Song**'s own **Scene Change Timestamps**.
- `preset_tab_parts` keys preferred **Part** by `(song_slug, preset_or_set_key)` with automatic read fallback to legacy bare keys so existing preferences continue working.
