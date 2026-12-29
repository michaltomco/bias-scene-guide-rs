# Pre-rendered Audio Mixes and private separator repository

> _Note: The separate-private-repository decision below is superseded by [ADR 0004](0004-integrated-stem-separator-worker.md); pre-rendered 16-bit 48 kHz FLAC **Audio Mixes** and exact-complement subtraction remain in force with unified headroom gain staging (amended via [#146](https://github.com/michaltomco/fretline/issues/146))._

Fretline consumes up to 9 pre-rendered 16-bit 48 kHz FLAC **Audio Mixes** (`PCM_16` with 1-LSB TPDF dither) per **Song** (`Full`, plus `Isolated <Instrument>` and `No <Instrument>` for `Bass`, `Guitar`, `Vocals`, and `Drums`) from the user's local song directory, while song downloading and multi-model separation originally lived in a separate private repository (`bias-stems`, later integrated per [ADR 0004](0004-integrated-stem-separator-worker.md)). Before separation, inputs peaking above `-3.0 dBFS` are linearly pre-scaled to `-3.0 dBFS` in `float32` (preventing model clipping and silent internal peak-normalization) and restored before output. Each `No <Instrument>` mix is computed as strict exact-complement subtraction (`Full - Isolated <Instrument>`) in `float32`, and if any of the 9 mixes exceeds `-1.0 dBTP` (4×-oversampled true peak), one single shared linear attenuation factor (`<= 1.0`, targeting `<= -1.01 dBTP`) is applied identically across all 9 mixes including `Full`. This keeps `Full` as the unprocessed original recording (no separation or re-summing artifacts) while letting each **Instrument** use its best separation ensemble with zero inter-mix loudness jump and sample-accurate phase coherence (`lag = 0`).

## Considered Options

- **Live stem mixing in `mpv`**: Rejected because summing separated **Stems** does not reproduce the unprocessed `Full` mix identically (especially across a multi-model cascade) and does not provide standalone backing/isolated files on disk.
- **Per-file peak clamping (`pk > 0.999`)**: Replaced after the loud-section DSP audit ([#129](https://github.com/michaltomco/fretline/issues/129)) showed per-file scaling silently attenuated offending mixes by `0.37–1.09 dB`, breaking exact complement and causing loudness jumps when switching **Audio Mixes**.
- **Asymmetric `Isolated` vs. `No <Instrument>` rendering**: Rejected after blind A/B listening ([#125](https://github.com/michaltomco/fretline/issues/125)) showed it degraded Guitar (`3.00` vs. `3.88`) and Tool Bass (`2/4` vs. `4/4`) while breaking exact complement (`-29.93 dB` residual).
- **24-bit FLAC (`PCM_24`)**: Rejected because `PCM_24` inflates per-**Song** storage by `2.85×` (`~750 MB–1.2 GB` per **Song**) for a quantization floor improvement (`-144 dBFS` vs. `-93 dBFS` dithered `PCM_16`) well below separation artifacts.
- **Housing separation scripts inside `bias-scene-guide`**: Originally rejected, later superseded by [ADR 0004](0004-integrated-stem-separator-worker.md).

## Consequences

- `Full` is always the unprocessed original recording (no separation or re-summing artifacts), scaled at most by the single shared linear attenuation factor required to keep all 9 mixes `<= -1.0 dBTP` with `0.00 dB` inter-mix loudness mismatch and zero inter-sample clipping.
- Strict `No <Instrument> = Full - Isolated <Instrument>` preserves sample-accurate phase alignment (`lag = 0`, `<= -90 dBFS` `PCM_16` quantization residual), allowing different separation ensembles per **Instrument** and enabling comb-filter-free live playback blending of `Isolated <Instrument>` into `No <Instrument>`.
- Storage remains ~`260–420 MB` per **Song** in dithered 16-bit 48 kHz FLAC (natively decoded by Rust `claxon` and `mpv`); public users can still bring their own local **Audio Mixes**.
