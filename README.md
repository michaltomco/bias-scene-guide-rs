# BIAS Scene Guide (Rust)

Fast, native Rust + GTK4 + Cairo play-along guide and dry DI loop recorder for BIAS FX 2 on Linux/Wayland (Hyprland + PipeWire).

## Features

- **Play-along player**: Instant switching across up to 9 pre-rendered 48 kHz FLAC **Audio Mixes** (`Full`, `No <Instrument>`, and `Isolated <Instrument>` for `Bass`, `Guitar`, `Vocals`, and `Drums`) via `mpv`.
- **Scene Change Timestamps & MIDI AUTO switching**: Interactive Cairo timeline with colored scene spans, numbered switch badges, inline editor, floating **Looper** dropdown, and automatic MIDI CC/PC switching to BIAS FX 2.
- **Live Guitar Pro Tabs**: Pure-Rust `.gp`/`.gpx`/`.gp5`/`.gp4`/`.gp3` parser and zero-allocation per-row cached Cairo `TabCanvas` with piecewise **Sync Anchors** and smooth frame-clock **Playhead**.
- **Integrated Dry DI Loop Recorder (`Record` drawer)**: Per-**Scene** **Recording Loops** (`S1`–`S4`) sliced directly from the **Song**'s 48 kHz FLAC **Audio Mixes** (with legacy `NN_*.wav` fallback), cached Cairo waveform with draggable **Recording Start**, procedural woodblock **Count-In** and metronome clicks, live **Audio Mix** switching, compact slot-sliced **Tabs** strip, PipeWire (`pw-cat` + `pw-link`) dry DI capture from Focusrite Scarlett Mic1 (or custom port in Settings), and **Take** auditioning/promotion with `reamp.py`-compatible output under `~/Documents/BIAS-FX2/playalong/<slug>/`.
- **Integrated BIAS FX 2 control**: Hyprland Unix-socket launch/hide/show toggle (`special:bias-bg`).

## Requirements

- Linux / Wayland (GTK 4.10+, Cairo, PangoCairo)
- `mpv` (with PipeWire audio output)
- `aseqsend` (optional, for MIDI scene/preset switching)
- `pw-cat` / `pw-link` (PipeWire, for recording/auditioning)

## Build & Run

```bash
cargo build --release
./bias-scene-guide-rs
```

To jump straight into the **Record** drawer for a **Song** (or forward to an already-running instance over IPC):

```bash
./bias-scene-guide-rs --record <slug-or-playalong-dir>
```

## Sync Data

Metadata (`songs.json`, `midi.json`, and custom BIAS FX 2 preset JSONs) is stored under `data/` and synced via:

```bash
./sync-data export
./sync-data restore
./sync-data sync-midi [--live] [--force]
```

Audio mixes (`.flac`, `.wav`, `.f32`) and imported Guitar Pro tab files live locally under `~/Documents/BIAS-FX2/` and are gitignored.

## License

MIT License — see [LICENSE](LICENSE).
