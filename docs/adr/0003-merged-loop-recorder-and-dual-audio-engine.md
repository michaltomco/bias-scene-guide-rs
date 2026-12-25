# Merge loop recording into BIAS Scene Guide with a dual mpv and pw-cat audio engine

We merged dry DI loop recording directly into `bias-scene-guide-rs` as a **Record** drawer rather than maintaining a separate recorder application, while keeping a dual audio engine: `mpv` for full-song play-along and `pw-cat` + `pw-link` PCM streaming for recording and **Take** auditioning. This eliminates duplicated **Song**, **Audio Mix**, **Tabs**, MIDI, and Hyprland code while still giving sample-counted loop wraps, procedural **Count-In**/metronome mixing, and isolated dry DI capture.

## Considered Options

- **Separate standalone Rust recorder app**: Rejected because it would duplicate the **Song** picker, **Audio Mix** switcher, **Tabs** canvas, MIDI **Scene** switching, and Hyprland BIAS FX 2 toggle that already live in `bias-scene-guide-rs`.
- **Single `mpv` audio engine**: Rejected because `mpv` cannot mix procedural woodblock **Count-In**/metronome clicks live, prepend silent lead-in when **Recording Start** is shorter than the **Count-In**, or synchronize capture-locked loop wraps against dry DI input.
- **Native `pipewire-rs` FFI streams**: Deferred because `pw-cat` + `pw-link` matches the existing `record_di.py` / `reamp.py` tooling, supports ~16 ms live **Audio Mix** swaps, and avoids real-time-thread FFI boilerplate.

## Consequences

- Unified **Audio Mix**, **Volume**, **AUTO** MIDI **Scene** switching, **Tabs**, and BIAS FX 2 window controls work across both Play and Record modes.
- `mpv` automatically pauses whenever the **Record** drawer plays a preview or records a **Take**, so only one engine drives output at a time.
- Existing on-disk contracts (`~/Documents/BIAS-FX2/playalong/<slug>/metronome.json` and `takes/scene_XX/{take_NNN,main}.{f32,wav}` + `manifest.json`) remain compatible with `reamp.py` and the `add-song` workflow.
