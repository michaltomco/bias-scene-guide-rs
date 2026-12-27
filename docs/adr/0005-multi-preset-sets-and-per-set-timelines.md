# Multi-Preset Sets as virtual 1..16 Scene rigs with per-Set timelines

BIAS FX 2 hard-caps each **Preset** at four **Scenes**, which is too few for multi-section **Songs** such as *Pneuma*. We represent an ordered group of 2–4 **Presets** as a single black-box **Preset Set** exposing continuous **Scenes** (`1`–`16`) via serialized MIDI switching (`Program Change` → ~200 ms settle → `Control Change` only across **Preset** boundaries), auto-grouped from a `(1/N)`…`(N/N)` BIAS FX 2 naming convention alongside manual definitions in `songs.json`, with each **Preset Set** owning a customizable copy of the **Song**'s official timeline that can be reset to or promoted back to the **Song** default.

## Considered Options

- **Explicit two-part addressing (`P1·1..P2·4` / `A1..B4`)**: Rejected because continuous `1..N` numbering hides BIAS FX 2's 4-**Scene** ceiling behind the same seamless mental model already used for 4-**Scene** **Songs**.
- **Single shared Song-level timeline with no per-Set overrides**: Rejected because different **Preset Sets** and single **Presets** for the same **Song** can have different **Scene** counts and transition timestamps; copying the **Song**'s official timeline on creation with reset and save-as-default controls keeps a canonical default without breaking competing setups.
- **Mutating BIAS FX 2's live `GlobalPresets/` from `bias-scene-guide-rs` or symlinking bank folders into git**: Rejected because BIAS FX 2 under Proton/Wine writes binary thumbnails and performs atomic saves that break symlinks; `bias-scene-guide-rs` stays read-only toward `GlobalPresets/` while `./sync-data export` / `restore` continues version-controlling preset JSONs in `data/presets/`.
- **Unsynchronized `Program Change` + `Control Change` threads**: Rejected because BIAS FX 2 needs a brief load window after a `Program Change` before honoring a **Scene** `Control Change`; a single serialized MIDI worker cancels stale pending switches and skips `Program Change` when staying within the same **Preset**.

## Consequences

- Multi-**Preset** rigs follow `Band - Song - <Model> <Effort> (1/N)`…`(N/N)` inside BIAS FX 2 and appear in the **Song** picker as one selectable **Preset Set** without `(1/N)` suffixes (showing an aggregate `Sync MIDI` indicator if any member lacks a MIDI Program Change mapping).
- Switching **Scenes** across member **Presets** preserves the **Preset Set**'s preferred **Tabs** **Part**.
- **Recording Mode** scales up to 16 **Recording Loops** with Chromium-tab-group-style drag-and-drop grouping (many-to-one **Recording Loop** → **Scene**, preserving multiple sections' **Main Takes** for offline tone-matching) and treats empty loops as implicitly skipped with a dimmed indicator.
- Physical footswitch (`FBV Express Mk II`) multi-**Preset** mapping is explicitly deferred out of scope for v1.
