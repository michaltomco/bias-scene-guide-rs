# Fretline

Fast, native Rust + GTK4 + Cairo guitar & bass practice studio with first-class BIAS FX 2 integration on Linux/Wayland (Hyprland + PipeWire).

## Features

- **Play-along player**: Instant switching across up to 9 pre-rendered 48 kHz FLAC **Audio Mixes** (`Full`, `No <Instrument>`, and `Isolated <Instrument>` for `Bass`, `Guitar`, `Vocals`, and `Drums`) via `mpv`.
- **Integrated Audio Mix Separator (`stems/` + in-app dialog)**: Rust-orchestrated Phase 2 3-stage SOTA GPU pipeline (`stems/separate_song.py` + `stems/msst_runner.py`) supporting YouTube URLs (optional `yt-dlp`), local audio files, and re-separation from an existing `full.flac`, with live stage progress and automatic `songs.json` reload.
- **Scene Change Timestamps & MIDI AUTO switching**: Interactive **Playback Timeline** with colored **Scene** spans, floating **Looper** dropdown, and automatic MIDI CC/PC switching to BIAS FX 2.
- **Transpose, Loop speed & Tuner**: Pitch-preserving **Transpose** (`-12` to `+12` semitones, shifting fretted **Part** tuning labels on the **Tab Timeline**), **Loop** speed (`0.5×`–`1.5×`) while a **Loop** is active, and a built-in chromatic **Tuner** with reference-pitch control and automatic BIAS FX 2 mute/restore.
- **Metronome, Loop Count-In & BIAS FX 2 Instrument volume**: 5 metronome sound styles with global volume control, **Loop** **Count-In** / **Silent Count-In**, and live BIAS FX 2 **Instrument** volume and mute control.
- **Live Guitar Pro Tabs**: Pure-Rust `.gp`/`.gpx`/`.gp5`/`.gp4`/`.gp3` parser and zero-allocation per-row cached Cairo `TabCanvas` with piecewise **Sync Anchors** and smooth frame-clock **Playhead**.
- **Integrated Dry DI Loop Recorder (`Record` drawer)**: Per-**Scene** **Recording Loops** (`S1`–`S4`) sliced directly from the **Song**'s 48 kHz FLAC **Audio Mixes** (with legacy `NN_*.wav` fallback), cached Cairo waveform with draggable **Recording Start**, procedural woodblock **Count-In** and metronome clicks, live **Audio Mix** switching, compact slot-sliced **Tabs** strip, PipeWire (`pw-cat` + `pw-link`) dry DI capture from Focusrite Scarlett Mic1 (or custom port in Settings), and **Take** auditioning/promotion with `reamp.py`-compatible output under `~/Documents/BIAS-FX2/playalong/<slug>/`.
- **Integrated BIAS FX 2 control**: Hyprland Unix-socket launch/hide/show toggle (`special:bias-bg`).

## Requirements

- Linux / Wayland (GTK 4.10+, Cairo, PangoCairo)
- `mpv` (with PipeWire audio output and `librubberband` filter support for **Transpose** and **Loop** speed)
- `wpctl` (WirePlumber CLI, for live BIAS FX 2 **Instrument** volume and mute control)
- `aseqsend` (optional, for MIDI scene/preset switching)
- `pw-cat` / `pw-link` (PipeWire, for recording/auditioning)
- Optional for **Audio Mix** separation: NVIDIA CUDA GPU, Python venv at `~/.local/share/bias-stems/.venv` (PyTorch CUDA, `audio-separator`, `omegaconf`, `loralib`, `soundfile`, `scipy`), ZFTurbo MSST checkout at `~/.local/share/bias-stems/msst`, `ffmpeg`, and `yt-dlp` (only for `--url`)

## Build & Run

```bash
cargo build --release
./fretline
```

To jump straight into the **Record** drawer for a **Song** (or forward to an already-running instance over IPC):

```bash
./fretline --record <slug-or-playalong-dir>
```

To separate or re-separate a **Song**'s 9 lossless 48 kHz FLAC **Audio Mixes** from the CLI (or open **Songs → + Add / Separate Song** in the app):

```bash
./fretline separate --url "<url>" --slug "<slug>" --title "<Band - Song>" --register
./fretline separate --input "/path/to/song.flac" --slug "<slug>" --title "<Band - Song>" --register
./fretline separate --reseparate --slug "<slug>" [--quality fast]
```

Model checkpoints live outside git in `~/.local/share/bias-stems/models/`.

## Sync Data

Metadata (`songs.json`, `midi.json`, and custom BIAS FX 2 preset JSONs) is stored under `data/` and synced via:

```bash
./sync-data export
./sync-data restore
./sync-data sync-midi [--live] [--force]
```

Audio mixes (`.flac`, `.wav`, `.f32`) and imported Guitar Pro **Tabs** live locally under `~/Documents/BIAS-FX2/` and are gitignored. Local data and state paths (`~/Documents/BIAS-FX2/`, `~/.local/share/bias-guide/`, and `~/.local/share/bias-stems/`) remain unchanged for compatibility.

## License

MIT License — see [LICENSE](LICENSE).
