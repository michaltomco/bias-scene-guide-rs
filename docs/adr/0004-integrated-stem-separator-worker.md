# Integrated stem separator worker in `bias-scene-guide-rs`

We moved the GPU Audio Mix separator (`separate_song.py` and `msst_runner.py`) into `stems/` inside the public `bias-scene-guide-rs` repository and added a Rust orchestrator (`src/stems.rs`), CLI subcommand (`separate`), and GTK4 **Separate Audio Mixes** dialog. This supersedes the separate-private-repository decision in [ADR 0002](0002-pre-rendered-audio-mixes-and-private-separator.md) while keeping pre-rendered 16-bit 48 kHz FLAC **Audio Mixes** and local-only model weights/audio.

## Context

- Users wanted one repository and one app for play-along, live **Tabs**, dry DI recording, and creating/re-separating **Audio Mixes**.
- The Phase 2 3-stage SOTA separation pipeline runs ~99% inside PyTorch/CUDA kernels across 6 RoFormer checkpoints (`SubRoformer`, `BS-Roformer`, `MelBand Roformer`). Rewriting model inference in pure Rust or ONNX would add heavy maintenance cost with negligible runtime speedup.

## Decision

- House `stems/separate_song.py` and `stems/msst_runner.py` inside `bias-scene-guide-rs` so the repository remains the single home for the app.
- Keep Rust (`src/stems.rs`) as the orchestrator: validates inputs, spawns the Python CUDA worker inside its own process group (`setpgid`) for clean cancellation (`SIGTERM` to the group), parses machine-readable `@@PROGRESS` lines, streams logs to the GTK4 dialog, and triggers live `songs.json` cache reloads on completion.
- Keep model weights (`~/.local/share/bias-stems/models/`), Python venv (`~/.local/share/bias-stems/.venv/`), MSST checkout (`~/.local/share/bias-stems/msst/`), and audio files (`~/Documents/BIAS-FX2/songs/`) outside git.

## Consequences

- `bias-scene-guide-rs` stays public and lightweight (zero new Cargo dependencies); local audio files and optional `--url` downloads run strictly on the user's machine.
- Upgrading separation models remains a small Python config change in `stems/msst_runner.py` without recompiling or re-porting RoFormer architectures in Rust.
