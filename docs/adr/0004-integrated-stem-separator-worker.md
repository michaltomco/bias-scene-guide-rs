# Integrated stem separator worker in Fretline

We house the GPU **Audio Mix** separator (`stems/separate_song.py` and `stems/msst_runner.py`) inside the public Fretline repository alongside a Rust orchestrator (`src/stems.rs`), CLI subcommand (`separate`), and GTK4 **Separate Audio Mixes** dialog. This supersedes the separate-private-repository decision in [ADR 0002](0002-pre-rendered-audio-mixes-and-private-separator.md) while keeping pre-rendered 16-bit 48 kHz FLAC **Audio Mixes** and local-only model weights/audio (pipeline recipes and guardrails updated via [#146](https://github.com/michaltomco/fretline/issues/146)).

## Context

- Users wanted one repository and one app for play-along, live **Tabs**, dry DI recording, and creating/re-separating **Audio Mixes**.
- The listening-verified `SOTA` 3-stage cascade runs ~99% inside PyTorch/CUDA kernels across 8 passes (7 unique RoFormer checkpoints: `bs_roformer_vocals_gabox` + `melband_roformer_big_beta6x` in Stage 1; `sub_roformer_4stem` [`float16`] + `bs_roformer_4stem` + `bs_roformer_sw` in Stage 2; `bs_roformer_sw` + `becruily_guitar` + `mvsep_mega_53` in Stage 3) at `overlap=4` (`~21.4 min` per 6-min **Song** on an RTX 3080 Ti). Rewriting model inference in pure Rust or ONNX would add heavy maintenance cost with negligible runtime speedup.

## Decision

- House `stems/separate_song.py` and `stems/msst_runner.py` inside Fretline so the repository remains the single home for the app.
- Keep Rust (`src/stems.rs`) as the orchestrator: validates inputs, spawns the Python CUDA worker inside its own process group (`setpgid`) for clean cancellation (`SIGTERM` to the group), parses machine-readable `@@PROGRESS` lines, streams logs to the GTK4 dialog, and triggers live `songs.json` cache reloads on completion.
- Lock two user-facing quality tiers sharing the [ADR 0002](0002-pre-rendered-audio-mixes-and-private-separator.md) unified DSP floor (`-3.0 dBFS` pre-scale, boundary-hardened `147/160` rational resampling, strict `Full - Isolated` complement, single shared `<= -1.0 dBTP` gain, dithered `PCM_16` 48 kHz FLAC):
  - **`SOTA`** (default, `overlap=4`, `bigshifts=1`, `use_tta=False`): Stage 1 `gabox + big_beta6x` (50/50 avg via `audio-separator`) → Stage 2 `sub_roformer_4stem` (`float16`) + `bs_roformer_4stem` + `bs_roformer_sw` (3-model `smooth_softmax_stft(power=3.0)` Bass, 3-model `avg_wave` Drums; drops `scnet_xl_ihf` to avoid its `+20 dB` `ComplexHalf` high-frequency hiss) → Stage 3 `bs_roformer_sw` + `becruily_guitar` + `mvsep_mega_53` (parent `guitar` stem, 3-model magnitude-ordered `median_fft`).
  - **`Fast`**: single-pass `bs_roformer_sw` directly on pre-scaled `Full` at `overlap=2` (`~1.0 min` per 6-min **Song**, `2.19 GB` VRAM) as a rapid preview tier.
- Enforce 12 GB VRAM guardrails (`mvsep_mega_53` locked to `chunk_size=220500` / `5.0 s`, `<= 6.66 GB` peak VRAM) and reproducible checkpoint downloads (`BS-Roformer-SW.ckpt` / `BS-Roformer-SW.yaml` pinned to the verified `nomadkaraoke/python-audio-separator` `model-configs` GitHub release mirror; Stage 1 pair auto-fetched via `audio-separator`; remaining checkpoints pinned in `MODEL_REGISTRY`).
- Keep model weights (`~/.local/share/bias-stems/models/`), Python venv (`~/.local/share/bias-stems/.venv/`), MSST checkout (`~/.local/share/bias-stems/msst/`), and audio files (`~/Documents/BIAS-FX2/songs/`) outside git.

## Consequences

- Fretline stays public and lightweight (zero new Cargo dependencies); local audio files and optional `--url` downloads run strictly on the user's machine.
- Upgrading separation models or tuning optional inference flags remains a small Python config change in `stems/msst_runner.py` and `stems/separate_song.py` without recompiling or re-porting RoFormer architectures in Rust.
- Fresh-machine setup can fetch every production checkpoint deterministically without manual local file placement.
