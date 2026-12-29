# Loud-Section DSP Audit of Current Audio Mixes & Source-Separation Headroom

**Ticket:** [#129](https://github.com/michaltomco/fretline/issues/129) (Parent map: [#124](https://github.com/michaltomco/fretline/issues/124))  
**Date:** 2026-12-29  
**Scope:** Read-only objective audit of all 36 local Audio Mix FLAC files under `~/Documents/BIAS-FX2/songs/` (`forty-six-and-2`, `my-medicine`, `pneuma`, `schism`), code audit of `stems/separate_song.py`, `stems/msst_runner.py`, installed MSST `utils/model_utils.py`, and `audio-separator`'s `MDXCSeparator`, plus primary DSP/MSS literature guidance.

---

## Executive Summary

1. **Silent per-file gain mismatch (`write_flac_16`'s `pk > 0.999` clamp) is actively corrupting 3 of 4 songs.** Because `load_full_audio()` only leaves `0.30 dB` of headroom (`0.966` linear) on `full.flac`, loud transients routinely push subtracted `no_<instrument>` mixes and separated `drums.flac` above `0 dBFS`. `write_flac_16()` then silently attenuates **only the offending file** to `-0.300 dBFS` without applying a shared gain factor across all 9 mixes:
   - `forty-six-and-2`: `no_bass.flac` attenuated **`-1.0879 dB`** (12 overshoot windows, peak `+0.788 dBFS`), `no_guitar.flac` attenuated **`-0.4057 dB`**, `drums.flac` attenuated **`-0.4281 dB`**.
   - `pneuma`: `no_bass.flac` attenuated **`-0.9225 dB`** (9 overshoot windows, peak `+0.622 dBFS`), `no_vocals.flac` attenuated **`-0.4262 dB`**, `drums.flac` attenuated **`-0.3722 dB`**.
   - `schism`: `drums.flac` attenuated **`-0.3945 dB`**, and both `no_bass.flac` (`+0.043 dBTP`) and `no_vocals.flac` (`+0.005 dBTP`) exceed `0 dBTP` inter-sample true peak even though sample peaks stayed just below `0.999`.
   - `my-medicine` (`full.flac` peaks at `-2.570 dBFS`): **0 files scaled down**, and every `Full == Isolated + No` pair reconstructs to **`-126.4` to `-127.5 dBFS`** (pure 16-bit rounding floor).
2. **Inter-mix phase lag and DC offset are clean.** Every `Isolated` and `No <Instrument>` mix across all 4 songs has **`lag = 0` samples** relative to `full.flac`, and DC offsets are negligible (`1.3e-6` to `5.7e-5`, below `-85 dBFS`).
3. **Additional hidden gain-mutation path inside `audio-separator`.** `MDXCSeparator` calls `spec_utils.normalize(..., max_peak=self.normalization_threshold)` on **both** the input mix and each output stem even when `normalization_threshold=1.0`. Any separated vocal stem spiking above `1.0` is silently attenuated before `separate_song.py` receives it, breaking unity-gain subtraction `no_vocals = full - vocals`.
4. **Two distinct causes of `Full - (B+G+V+D)` divergence.**
   - *Loud passages* show higher absolute residual energy (`r = +0.211` to `+0.579` across songs) as crest factor collapses to `9.0–11.6 dB` (`my-medicine`'s 6–20 kHz residual jumps `+8.6 dB` relative to full in the loud quartile).
   - *Quiet Tool bridge sections* (`pneuma` `6:55–7:40`, `schism` `4:10–4:40`) show the worst **relative** 4-stem residual (`-8.7` to `-10.6 dB` rel) because Stage 3's guitar models reject non-guitar harmonic/ambient/percussion elements, leaving an orphaned "other" residual that is omitted from all 4 isolated stems.
5. **SubRoformer context & precision trade-offs in current pipeline.** `sub_roformer_4stem` uses a native 48 kHz sample rate (zero resampling), but its YAML configures `chunk_size = 96000` (**2.0 s**) — 4× to 6.7× shorter than the 8–13.35 s chunks of the 44.1 kHz RoFormer models — and `msst_runner.py` defaults it to `bfloat16` autocast despite MSST's own warning regarding RoPE precision under `bf16`.

---

## 1. Local Audio Mixes Audit

All measurements were computed read-only with `~/.local/share/bias-stems/.venv/bin/python` using `soundfile` (`float64` decode) and `scipy.signal.resample_poly(..., 4, 1)` for 4× oversampled approximate true-peak detection (per [ITU-R BS.1770](https://www.itu.int/rec/R-REC-BS.1770)). All 36 files are **48,000 Hz, 2-channel, `PCM_16` FLAC**, with **0 exact full-scale clipped samples** (hard clipping was avoided by `write_flac_16`'s attenuation, at the cost of hidden inter-mix gain errors).

### 1.1 Per-File Summary (Flagged Anomalies & Baseline Levels)

| Song | Mix | Duration (s) | Size (MB) | Sample Peak (dBFS) | 4× True Peak (dBTP) | RMS (dBFS) | Crest (dB) | DC Offset | Flag |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| `forty-six-and-2` | `full` | 364.588 | 36.98 | -0.300 | -0.269 | -13.749 | 13.45 | 5.68e-05 | `SCALED_DOWN` |
| `forty-six-and-2` | `bass` | 364.588 | 16.56 | -1.753 | -1.747 | -17.689 | 15.94 | 2.89e-05 | — |
| `forty-six-and-2` | `no_bass` | 364.588 | 35.53 | -0.300 | -0.295 | -17.761 | 17.46 | 2.47e-05 | **`SCALED_DOWN` (-1.09 dB)** |
| `forty-six-and-2` | `guitar` | 364.588 | 21.69 | -2.012 | -2.006 | -20.630 | 18.62 | 5.40e-06 | — |
| `forty-six-and-2` | `no_guitar` | 364.588 | 34.87 | -0.300 | -0.284 | -15.708 | 15.41 | 4.91e-05 | **`SCALED_DOWN` (-0.41 dB)** |
| `forty-six-and-2` | `vocals` | 364.588 | 14.10 | -3.880 | -3.662 | -27.146 | 23.27 | 3.00e-06 | — |
| `forty-six-and-2` | `no_vocals` | 364.588 | 35.48 | -0.165 | -0.141 | -14.009 | 13.84 | 5.38e-05 | — |
| `forty-six-and-2` | `drums` | 364.588 | 29.67 | -0.300 | -0.295 | -20.605 | 20.30 | 6.00e-06 | **`SCALED_DOWN` (-0.43 dB)** |
| `forty-six-and-2` | `no_drums` | 364.588 | 28.78 | -0.781 | -0.740 | -15.099 | 14.32 | 5.05e-05 | — |
| `my-medicine` | `full` | 209.932 | 22.70 | -2.570 | -2.038 | -14.644 | 12.07 | 1.83e-05 | — |
| `my-medicine` | `bass` | 209.932 | 4.90 | -6.942 | -6.928 | -26.490 | 19.55 | 6.40e-06 | — |
| `my-medicine` | `no_bass` | 209.932 | 22.77 | -2.656 | -2.052 | -15.045 | 12.39 | 1.25e-05 | — |
| `my-medicine` | `guitar` | 209.932 | 12.04 | -4.229 | -4.216 | -21.582 | 17.35 | 3.00e-06 | — |
| `my-medicine` | `no_guitar` | 209.932 | 21.94 | -1.746 | -1.741 | -16.086 | 14.34 | 1.53e-05 | — |
| `my-medicine` | `vocals` | 209.932 | 14.54 | -3.501 | -3.454 | -18.904 | 15.40 | 6.20e-06 | — |
| `my-medicine` | `no_vocals` | 209.932 | 20.95 | -1.657 | -1.651 | -17.002 | 15.35 | 1.22e-05 | — |
| `my-medicine` | `drums` | 209.932 | 18.19 | -1.704 | -1.497 | -20.576 | 18.87 | 9.30e-06 | — |
| `my-medicine` | `no_drums` | 209.932 | 18.08 | -2.433 | -2.428 | -16.263 | 13.83 | 2.31e-05 | — |
| `pneuma` | `full` | 714.757 | 63.37 | -0.300 | -0.295 | -16.169 | 15.87 | 3.00e-06 | `SCALED_DOWN` |
| `pneuma` | `bass` | 714.757 | 25.01 | -5.524 | -5.505 | -21.465 | 15.94 | 1.16e-05 | — |
| `pneuma` | `no_bass` | 714.757 | 60.98 | -0.300 | -0.295 | -18.857 | 18.56 | 7.70e-06 | **`SCALED_DOWN` (-0.92 dB)** |
| `pneuma` | `guitar` | 714.757 | 40.48 | -1.906 | -1.900 | -22.321 | 20.42 | 1.30e-06 | — |
| `pneuma` | `no_guitar` | 714.757 | 57.15 | -0.614 | -0.606 | -17.752 | 17.14 | 2.70e-06 | — |
| `pneuma` | `vocals` | 714.757 | 15.70 | -3.041 | -2.980 | -30.824 | 27.78 | 1.50e-06 | — |
| `pneuma` | `no_vocals` | 714.757 | 61.45 | -0.300 | -0.295 | -16.808 | 16.51 | 3.90e-06 | **`SCALED_DOWN` (-0.43 dB)** |
| `pneuma` | `drums` | 714.757 | 45.99 | -0.300 | -0.295 | -21.195 | 20.89 | 5.80e-06 | **`SCALED_DOWN` (-0.37 dB)** |
| `pneuma` | `no_drums` | 714.757 | 52.67 | -0.440 | -0.432 | -18.287 | 17.85 | 9.10e-06 | — |
| `schism` | `full` | 405.056 | 41.05 | -0.300 | -0.295 | -15.341 | 15.04 | 4.39e-05 | `SCALED_DOWN` |
| `schism` | `bass` | 405.056 | 16.69 | -2.805 | -2.799 | -20.552 | 17.75 | 6.50e-06 | — |
| `schism` | `no_bass` | 405.056 | 40.54 | -0.043 | **+0.043** | -17.598 | 17.56 | 3.74e-05 | **`TP > 0 dBTP`** |
| `schism` | `guitar` | 405.056 | 24.53 | -3.002 | -2.990 | -21.199 | 18.20 | 1.30e-05 | — |
| `schism` | `no_guitar` | 405.056 | 38.10 | -0.266 | -0.260 | -17.511 | 17.25 | 3.09e-05 | — |
| `schism` | `vocals` | 405.056 | 19.15 | -3.972 | -3.947 | -27.119 | 23.15 | 2.40e-06 | — |
| `schism` | `no_vocals` | 405.056 | 38.56 | -0.022 | **+0.005** | -15.727 | 15.71 | 4.15e-05 | **`TP > 0 dBTP`** |
| `schism` | `drums` | 405.056 | 29.45 | -0.300 | -0.295 | -22.516 | 22.22 | 1.30e-05 | **`SCALED_DOWN` (-0.39 dB)** |
| `schism` | `no_drums` | 405.056 | 33.19 | -0.929 | -0.922 | -16.685 | 15.76 | 5.31e-05 | — |

### 1.2 Pairwise Reconstruction Residual, Scalar Gain Mismatch & Phase Lag

Comparing stored `(isolated, no_instrument)` pairs against `full.flac` and checking the best-fit scalar gain `g` proves the mismatches are **pure whole-track scalar attenuation** by `write_flac_16()` (fit residual drops to the 16-bit quantization floor, `-98.3` to `-99.5 dBFS`):

| Song | Pair | `RMS(Full - (Iso+No))` (dBFS) | Rel to Full (dB) | `max(|Full - Iso|)` (dBFS) | Exact Attenuated Gain (dB) | Fit Residual (dBFS) | 2 s Windows > 0 dBFS | Lag (samples) |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| `forty-six-and-2` | `bass` | **-35.26** | -21.51 | **+0.788** | `no_bass`: **-1.0879** | -98.63 | 12 | (0, 0, 0) |
| `forty-six-and-2` | `guitar` | **-42.12** | -28.37 | **+0.105** | `no_guitar`: **-0.4057** | -98.32 | 2 | (0, 0, 0) |
| `forty-six-and-2` | `vocals` | -122.25 | -108.50 | -0.165 | 0.0000 | -122.25 | 0 | (0, 0, 0) |
| `forty-six-and-2` | `drums` | **-46.53** | -32.79 | `drums`: **+0.128** | `drums`: **-0.4281** | -98.47 | — | (0, 0, 0) |
| `my-medicine` | `bass` | -127.49 | -112.84 | -2.656 | 0.0000 | -127.49 | 0 | (0, 0, 0) |
| `my-medicine` | `guitar` | -126.83 | -112.19 | -1.746 | 0.0000 | -126.83 | 0 | (0, 0, 0) |
| `my-medicine` | `vocals` | -126.43 | -111.78 | -1.657 | 0.0000 | -126.43 | 0 | (0, 0, 0) |
| `my-medicine` | `drums` | -126.92 | -112.27 | -2.433 | 0.0000 | -126.92 | 0 | (0, 0, 0) |
| `pneuma` | `bass` | **-37.87** | -21.70 | **+0.622** | `no_bass`: **-0.9225** | -98.57 | 9 | (0, 0, 0) |
| `pneuma` | `guitar` | -127.50 | -111.33 | -0.614 | 0.0000 | -127.50 | 0 | (0, 0, 0) |
| `pneuma` | `vocals` | **-42.78** | -26.61 | **+0.126** | `no_vocals`: **-0.4262** | -99.49 | 1 | (0, 0, 0) |
| `pneuma` | `drums` | **-48.37** | -32.20 | `drums`: **+0.072** | `drums`: **-0.3722** | -98.72 | — | (0, 0, 0) |
| `schism` | `bass` | -127.52 | -112.18 | -0.043 | 0.0000 | -127.52 | 0 | (0, 0, 0) |
| `schism` | `guitar` | -126.96 | -111.62 | -0.266 | 0.0000 | -126.96 | 0 | (0, 0, 0) |
| `schism` | `vocals` | -122.37 | -107.03 | -0.022 | 0.0000 | -122.37 | 0 | (0, 0, 0) |
| `schism` | `drums` | **-49.17** | -33.83 | `drums`: **+0.094** | `drums`: **-0.3945** | -98.88 | — | (0, 0, 0) |

**Why `drums.flac` scaled on all three Tool songs:** `write_flac_16(song_dir / "drums.flac", drums_data)` scaled the array written to disk while `_drums.npy` kept the **unscaled** waveform used to compute `no_drums = full - drums` and Stage 3's `harmonic_no_bass`. Consequently, switching from `Full` to `Isolated Drums` or `No Bass` shifts perceived loudness by `0.37–1.09 dB` instantly.

---

## 2. Loud-Section vs. Quiet-Section Analysis & Benchmark Timestamps

Non-overlapping 5 s windows were analyzed across all active passages (`full_rms > -40 dBFS`), comparing the quietest quartile against the loudest quartile for `sum4 = bass + guitar + vocals + drums` and `res4 = full - sum4`.

### 2.1 Integrated 4-Stem Sum & Quartile Comparison

| Song | `full` RMS | `sum4` RMS | `res4` RMS (dBFS) | `res4` Rel (dB) | Quiet Q `full` / `crest` / `res4_rel` | Loud Q `full` / `crest` / `res4_rel` | `r(full, res4_rms)` | `r(full, res4_rel)` |
|---|---:|---:|---:|---:|---|---|---:|---:|
| `forty-six-and-2` | -13.75 | -13.86 | -45.27 | -31.53 | -19.33 / 15.19 / -31.99 | -11.63 / **10.62** / -31.60 | **+0.554** | -0.058 |
| `my-medicine` | -14.64 | -14.65 | -50.53 | -35.88 | -22.93 / 16.39 / -44.39 | -12.55 / **9.48** / -40.85 | **+0.579** | -0.009 |
| `pneuma` | -16.17 | -16.34 | -40.05 | -23.89 | -24.61 / 15.18 / -25.06 | -12.98 / **11.99** / -32.30 | **+0.373** | -0.212 |
| `schism` | -15.34 | -15.48 | -40.27 | -24.93 | -21.85 / 14.95 / -27.02 | -12.60 / **11.70** / -33.04 | **+0.211** | -0.242 |

### 2.2 Spectral-Band Residual Divergence (`res4 / full`, dB)

| Song | Quartile | Sub (20–120 Hz) | Low-Mid (120–500 Hz) | Mid (500 Hz–2 kHz) | Hi-Mid (2–6 kHz) | High (6–20 kHz) |
|---|---|---:|---:|---:|---:|---:|
| `forty-six-and-2` | Quiet | -32.20 | -37.09 | -35.64 | -40.18 | -23.86 |
| `forty-six-and-2` | Loud | **-29.66** | **-35.86** | -36.35 | **-36.75** | -27.41 |
| `my-medicine` | Quiet | -42.47 | -50.20 | -51.68 | -45.50 | -50.20 |
| `my-medicine` | Loud | -51.96 | -50.89 | -55.72 | -50.90 | **-41.60** |
| `pneuma` | Quiet | -28.14 | -29.09 | -25.21 | -24.67 | **-16.28** |
| `pneuma` | Loud | -30.99 | -33.66 | -38.89 | -34.88 | -27.80 |
| `schism` | Quiet | -33.42 | -31.27 | -27.14 | -31.47 | **-21.98** |
| `schism` | Loud | -32.24 | -34.49 | -38.65 | -37.20 | -28.08 |

**Interpretation:**
- On dense rock/metal choruses (`forty-six-and-2`, `my-medicine`), `res4` stays strongly correlated with loudness (`r = +0.55` to `+0.58`), and high-frequency (`my-medicine` 6–20 kHz: **`+8.6 dB` worse**) or sub/hi-mid (`forty-six-and-2`: **`+2.5` to `+3.4 dB` worse**) residuals expand as crest factor compresses below `11 dB`.
- On `pneuma` and `schism`, the **largest relative residuals** occur during sparse ambient/synth/percussion bridge sections because Stage 3 extracts `guitar` from `harmonic_no_bass = no_vocals - bass - drums` without retaining an `other` stem in the 4-stem sum — so any synth, feedback, or odd percussion rejected by the guitar ensemble disappears from `sum4` (and stays inside `no_bass`, `no_guitar`, `no_drums`, `no_vocals`).

### 2.3 Key Timestamps for Downstream A/B Benchmarking

| Song | Peak Loud / Dense Passage (5 s) | Worst `no_*` Overshoot (2 s) | Worst `res4` Residual (5 s) |
|---|---|---|---|
| `forty-six-and-2` | **`4:45–4:50`** (`-11.02 dBFS`, crest `10.05 dB`), `5:05–5:25` (`-11.12 dBFS`) | `no_bass`: **`2:24.00`** (`+0.788 dBFS`), `2:20.00` (`+0.570`), `5:12.00` (`+0.522`); `no_guitar`: `4:40.00` (`+0.105`) | `1:45–1:50` (`-40.18 dBFS`, `-21.85 dB` rel) and `4:45–4:50` (`-40.46 dBFS`) |
| `my-medicine` | **`2:25–2:45`** (`-12.24` to `-12.46 dBFS`, crest **`8.95–9.41 dB`**) | None (clean headroom) | **`1:25–1:30`** (`-39.44 dBFS`, `-26.36 dB` rel), `0:50–0:55` (`-42.94 dBFS`), `1:45–1:55` (`-44.08 dBFS`) |
| `pneuma` | **`10:45–11:10`** (`-11.27` to `-11.97 dBFS`, crest `10.48–11.62 dB`) | `no_bass`: **`10:52.00`** (`+0.622 dBFS`), `9:54.00` (`+0.576`), `11:06.00` (`+0.478`); `no_vocals`: `10:28.00` (`+0.126`) | Ambient bridge **`6:55–7:15`** (`-31.24 dBFS`, `-10.57 dB` rel), `7:40–7:45` (`-32.33 dBFS`) |
| `schism` | **`6:25–6:40`** (`-11.49` to `-11.83 dBFS`, crest `10.54–11.09 dB`) | `no_bass` TP `+0.043 dBTP`, `no_vocals` TP `+0.005 dBTP`; `drums` `+0.094 dBFS` | Ambient bridge **`4:10–4:30`** (`-31.05 dBFS`, **`-8.73 dB` rel**), `4:40–4:45` (`-31.63 dBFS`) |

---

## 3. Code-Level DSP Audit of Current Pipeline

Direct inspection of `stems/separate_song.py`, `stems/msst_runner.py`, `~/.local/share/bias-stems/msst/utils/model_utils.py`, and `audio-separator`'s `MDXCSeparator` surfaced six concrete DSP issues or trade-offs:

1. **Per-file attenuation instead of shared gain factor (`stems/separate_song.py:139-160`).** `write_flac_16()` checks `if pk > 0.999` per output file and multiplies by `0.966 / pk`. Even worse, `drums.flac` is written scaled while `_drums.npy` remains unscaled for Stage 2/3 subtraction.
2. **Insufficient pre-inference headroom (`stems/separate_song.py:175-178`).** `load_full_audio()` scales `full` only to `-0.30 dBFS` (`0.966`). Subtracting a slightly out-of-phase bass, vocal, or guitar stem or isolating a punchy drum transient regularly produces `+0.1` to `+0.8 dBFS` overshoots.
3. **Silent output normalization inside `audio-separator` (`mdxc_separator.py:352,393-418`, `spec_utils.py:100-125`).** Passing `normalization_threshold=1.0` does **not** disable peak scaling; `spec_utils.normalize()` scales down any array with `maxv > 1.0` without reporting the scale factor back to `separate_song.py`.
4. **Chunk windowing mismatch & short SubRoformer context.**
   - MSST's `demix()` (`model_utils.py:216-265, 558-590`) uses a **trapezoidal linear ramp** (`fade_size = chunk_size // 10`) with `reflect` border padding.
   - `audio-separator`'s `MDXCSeparator` (`mdxc_separator.py:80-89`) uses a **periodic Hann window + `1e-5` floor** (`signal.windows.hann(chunk_size, sym=False) + 1e-5`).
   - Actual model YAML configs:

   | Model Config | Sample Rate | `chunk_size` | Duration (s) | STFT `n_fft` / `hop` |
   |---|---:|---:|---:|---|
   | `subroformer_base_4stem.yaml` | 48,000 Hz | 96,000 | **2.00 s** | patch / hop 8 |
   | `model_bs_roformer_ep_317_sdr_12.9755.yaml` (Viperx-1297) | 44,100 Hz | 352,800 | 8.00 s | 2048 / 441 |
   | `config_mel_band_roformer_kim_ft_unwa.yaml` | 44,100 Hz | 485,100 | 11.00 s | 2048 / 441 |
   | `config_bs_roformer_384_8_2_485100.yaml` | 44,100 Hz | 485,100 | 11.00 s | 2048 / 441 |
   | `config_guitar_becruily.yaml` | 44,100 Hz | 485,100 | 11.00 s | 2048 / 441 |
   | `BS-Roformer-SW.yaml` | 44,100 Hz | 588,800 | 13.35 s | 2048 / 512 |

5. **`bfloat16` autocast vs. RoPE precision (`msst_runner.py:61-78` vs. `model_utils.py:76-78`).** MSST's own `half_model()` docstring warns that rotary embedding angles lose precision in fp16 and produce `"totally broken output in bf16"`. While `torch.autocast` keeps some elementwise ops in fp32, `sub_roformer_4stem` and `scformer_moises` default to `bfloat16`; verifying `float16` vs `float32` on `sub_roformer_4stem` is worthwhile in downstream A/B testing.
6. **16-bit undithered FLAC output & `resample_poly` edge defaults.**
   - `write_flac_16()` writes `PCM_16` directly from `float32` with no dither (truncation/rounding noise floor ~`-96 dB`, though well below music content; cascades accumulate slightly across Stage 1–3 intermediate disk writes, avoided here only because `.npy` intermediates stay `float32`).
   - `resample_array()` (`msst_runner.py:165-182`) uses exact rational `signal.resample_poly(..., 147, 160)` / `(160, 147)` with default `padtype='constant'` (zero-padding beyond edges) and hard slice/zero-pad to `target_len`.

---

## 4. Primary DSP & Source-Separation Literature Guidance

- **Pre-inference gain staging & 32-bit float intermediates:** Source-separation architectures such as BS-RoFormer ([Lu et al., arXiv:2309.02612](https://arxiv.org/abs/2309.02612)) and Mel-Band RoFormer ([Wang et al., arXiv:2310.01809](https://arxiv.org/abs/2310.01809)) operate on normalized floating-point STFT/waveform representations where clipped inputs bake irreversible distortion into extracted stems. Keeping **-3 to -6 dBFS** peak headroom prior to inference and keeping all inter-stage buffers in **32-bit float** prevents internal clipping and avoids cascading subtraction overshoots.
- **Exact rational polyphase resampling (`147/160`):** `scipy.signal.resample_poly` implements a zero-phase polyphase FIR resampler (default `('kaiser', 5.0)` window). Because its default `padtype='constant'` assumes zero-valued boundaries, non-zero audio edges experience brief FIR filter transients; reflection padding (`np.pad(..., mode='reflect')` + trim) or `padtype='line'` mitigates edge ringing ([SciPy `resample_poly` documentation](https://docs.scipy.org/doc/scipy/reference/generated/scipy.signal.resample_poly.html)).
- **True-peak headroom (ITU-R BS.1770):** [ITU-R BS.1770](https://www.itu.int/rec/R-REC-BS.1770) specifies 4× oversampled inter-sample true-peak detection because sample peaks below `0 dBFS` can still reconstruct above `0 dBTP` in DACs and lossy encoders (observed empirically on `schism`'s `no_bass.flac` at `+0.043 dBTP` and `no_vocals.flac` at `+0.005 dBTP`). Targeting **`-1.0 dBTP` to `-1.5 dBTP`** via a **single shared gain factor** across all 9 mixes eliminates both inter-sample clipping and inter-mix loudness jumps.
- **16-bit vs. 24-bit FLAC:** Consumer playback of final mixes is transparent in 16-bit (~96 dB dynamic range), while 24-bit FLAC (~144 dB dynamic range) eliminates quantization concerns during DSP/practice loops and retains clean low-level reverb tails. Because lossless export sizing is a downstream ticket in map #124, `PCM_24` vs `PCM_16` (with TPDF dither) should be weighed against storage budget.
- **Chunk overlap & boundary windowing:** MSST ([ZFTurbo/Music-Source-Separation-Training](https://github.com/ZFTurbo/Music-Source-Separation-Training)) uses overlapping sliding chunks (`step = chunk_size // num_overlap`) weighted by a window that sums smoothly during overlap-add so chunk boundaries fall in the center of adjacent windows. Increasing `num_overlap` (e.g., 4–8) reduces boundary modulation artifacts on dense material, especially for models with short chunks like `sub_roformer_4stem` (2.0 s).

---

## 5. Concrete Recommendations

1. **Apply a single shared gain factor across all 9 mixes (never per-file `write_flac_16` scaling).** Compute all 9 mixes in `float32`, find the **global maximum 4× true peak** across `full`, all 4 isolated stems, and all 4 `no_<instrument>` mixes, and if it exceeds `-1.0 dBTP` (or `-1.5 dBTP`), scale **all 9 arrays identically** before encoding. This guarantees:
   - Exact `Full == Isolated + No` reconstruction down to the codec quantization floor
   - Zero perceived loudness jump when toggling mixes in Fretline
   - Zero inter-sample true-peak clipping (`<= -1.0 dBTP`)
2. **Pre-scale hot inputs to `-3.0 dBFS` (not `-0.30 dBFS`) before Stage 1.** Gives `audio-separator` headroom so `spec_utils.normalize(max_peak=1.0)` never silently rescales a vocal stem relative to `full`. Even better: scale `full_data` back up only via the single shared final gain factor, or pass `normalization_threshold=1.0` on a `-3.0 dBFS` (or `-6.0 dBFS`) input so peaks never reach `1.0` inside `MDXCSeparator`.
3. **Never write a scaled `drums.flac` while subtracting unscaled `_drums.npy`.** Keep the disk encode strictly at the end (or reuse the exact unscaled float array in memory/disk until the shared final gain pass).
4. **Harden `resample_array()` boundaries** with reflection padding + exact trim (or `padtype='line'`).
5. **Benchmark `sub_roformer_4stem` precision (`float16`/`float32` vs `bfloat16`) and longer-context alternatives** in the downstream A/B test ticket (#127), focusing on the exact loud and ambient-bridge timestamps documented in Section 2.3.
6. **Evaluate `PCM_24` vs dithered `PCM_16`** alongside portable export sizing later in map #124.
