# SOTA 2025–2026 Local Separation Models (RTX 3080 Ti, 12 GB VRAM)

> Research ticket [#130](https://github.com/michaltomco/fretline/issues/130) — part of the audio separation quality investigation (map [#124](https://github.com/michaltomco/fretline/issues/124)).
> Focus: open-source 2025–2026 checkpoints for **Vocals**, **Bass**, **Drums**, and **Guitar** (especially heavily distorted rock/metal) that run locally on an **NVIDIA GeForce RTX 3080 Ti (12,288 MiB VRAM, driver 620.85.02)** within Fretline's `stems/msst_runner.py` (MSST `7782c26`) and `audio-separator 0.49.2` stack.

## Executive Summary

Fretline's current Phase 2 3-stage pipeline (`stems/separate_song.py`) already uses strong checkpoints, but several **2025–2026 upgrades and currently-unused local weights** offer meaningful quality headroom within 12 GB VRAM (where up to ~1 hour/song is acceptable for `--quality sota`):

1. **Vocals / Instrumental scrub (Stage 1)** — Current pair (`BS-Roformer-Viperx-1297` + `MelBand Roformer Kim FT2 Bleedless`) is strong for clean vocals, but **newer 2025–2026 vocal/instrumental checkpoints already supported in `audio-separator 0.49.2`** deserve A/B testing on dense rock/metal mixes:
   - `bs_roformer_vocals_resurrection_unwa.ckpt` / `bs_roformer_vocals_revive_v3e_unwa.ckpt` (bleedless & restoration focus)
   - `melband_roformer_big_beta4.ckpt` (12.52 dB vocal SDR in `audio-separator`), `melband_roformer_big_beta5e.ckpt` (12.35 dB), `melband_roformer_big_beta6x.ckpt`
   - `bs_roformer_vocals_gabox.ckpt` (17.21 dB **instrumental** SDR, 28.26 dB SIR in `audio-separator` — noteworthy when our primary goal in Stage 1 is a clean `no_vocals` subtraction residue)
   - `model_bs_polarformer_float16.ckpt` (MSST `v1.0.20`, 11.00 dB Multisong vocal SDR, ~100 MB FP16 / 51M params) — **compatibility note:** `bs_polarformer` / PoPE is *not* present in local MSST `7782c26` `utils/settings.py`; check YAML `model_type` or update MSST before adding to `MODEL_REGISTRY`.
   - For heavily reverberant/ambient rock vocals: optional dereverb/denoise passes (`dereverb_mel_band_roformer_anvuew_sdr_19.1729.ckpt`, `denoise_mel_band_roformer_aufr33_sdr_27.9959.ckpt`, `mel_band_roformer_bleed_suppressor_v1.ckpt`).
2. **Bass (Stage 2)** — Current pair (`SubRoformer Base 4-stem` native 48 kHz + `BS-Roformer 4-stem`) leaves **two strong local weights unused**:
   - `scnet_xl_ihf` (`model_scnet_ep_36_sdr_10.0891.ckpt`, already on disk) — **11.94 dB Multisong bass SDR** (+0.86 dB over `BS-Roformer 4-stem`'s 11.08 dB) and **9.23 dB MUSDB18HQ bass SDR** (+0.75 dB). On MVSEP's dedicated Bass algorithm, SCNet XL hits **13.81 dB Multisong** vs 12.49 dB for BS-Roformer.
   - `scformer_moises` (`scformer_fp16_musdb_moises_sdr_9.3759.ckpt`, already on disk) — trained on MUSDB+Moises; MVSEP reports **15.50 dB Multisong bass SDR** for its flagship SC-Former variant (note: the open Small/Moises checkpoint is smaller than MVSEP's private server model, so A/B locally rather than assuming parity).
   - Keep `SubRoformer Base 4-stem` (`sub_roformer_base_4stem.ckpt`): it is the **only native 48 kHz model** in the local stack (zero polyphase resampling error into Fretline's 48 kHz output format).
3. **Drums (Stage 2)** — `BS-Roformer-SW` (MVSEP Drums: **14.11 dB** Multisong SDR) and `SCNet XL IHF` (**11.58 dB** Multisong 4-stem; MVSEP dedicated Drums: **13.42 dB**) both outperform `BS-Roformer 4-stem` (**11.29 dB** Multisong 4-stem) on raw drum separation. Note that Fretline currently runs `BS-Roformer-SW` only in Stage 3 (after drums are subtracted!), so its drum stem is never used in Stage 2. Adding `scnet_xl_ihf` (and optionally `BS-Roformer-SW` on `no_vocals`) directly strengthens Stage 2 drums.
4. **Guitar (Stage 3)** — Guitar remains the hardest stem (~9.05 dB SDR for `BS-Roformer-SW` on MVSEP's Guitar benchmark; distorted rock/metal smears harmonics across 1.5–5 kHz into vocals, snare wires, and bass upper harmonics). Current pair (`BS-Roformer-SW` + `becruily/mel-band-roformer-guitar`) is already near the open-source frontier. Key candidates to test:
   - **`mvsep_mega_53`** (already on disk, 1.3 GB, `chunk_size=441000`): exposes *separate* `electric-guitar`, `acoustic-guitar`, and `guitar` stems among 53 outputs — untested for Stage 3 electric/distorted guitar isolation.
   - **`becruily/bs-roformer-piano-guitar`**: sibling specialized model worth checking alongside `becruily_guitar`.
   - **`BS-Roformer-SW`** fixed checkpoint (`BS-ROFO-SW-Fixed` mirrors on HuggingFace) — already local; note it has **no download URL** in `MODEL_REGISTRY` (`yaml_url=None, ckpt_url=None`), which is a reproducibility gap to fix.
5. **Fast mode (`--quality fast`)** — Current single-pass stack (`Viperx-1297` -> `SubRoformer 48 kHz` -> `BS-Roformer-SW`) is solid and keeps zero resampling on Stage 2; swapping `BS-Roformer-SW` to run on `no_vocals` could optionally drop Stage 2 `SubRoformer` only if speed matters more than 48 kHz native bass/drums.

---

## Current Local Stack Inventory

Verified directly on the host machine (`~/.local/share/bias-stems/models/`, MSST commit `7782c26`, `audio-separator 0.49.2`):

| Role in `separate_song.py` | Checkpoint / Key | Native SR | Chunk Size | Overlap (`sota`/`fast`) | On Disk | Status |
|---|---|---:|---:|---:|---|---|
| Stage 1 Vocals | `model_bs_roformer_ep_317_sdr_12.9755.ckpt` (Viperx-1297) | 44,100 Hz | 352,800 (8 s) | 4 / 2 | 610 MB | Active (`audio-separator`) |
| Stage 1 Vocals | `mel_band_roformer_kim_ft2_bleedless_unwa.ckpt` | 44,100 Hz | 485,100 (11 s) | 4 / — | 871 MB | Active (`audio-separator`) |
| Stage 2 Bass/Drums | `sub_roformer_base_4stem.ckpt` (`sub_roformer_4stem`) | **48,000 Hz** | 96,000 (2 s) | 4 / 2 | 198 MB | Active (MSST) |
| Stage 2 Bass/Drums | `model_bs_roformer_ep_17_sdr_9.6568.ckpt` (`bs_roformer_4stem`) | 44,100 Hz | 485,100 (11 s) | 4 / — | 503 MB | Active (MSST) |
| Stage 3 Guitar | `BS-Roformer-SW.ckpt` (`bs_roformer_sw`) | 44,100 Hz | 588,800 (13.35 s) | 4 / 2 | 668 MB | Active (MSST, no URL in registry) |
| Stage 3 Guitar | `becruily_guitar.ckpt` (`becruily_guitar`) | 44,100 Hz | 485,100 (11 s) | 4 / — | 44 MB | Active (MSST) |
| Unused local | `model_scnet_ep_36_sdr_10.0891.ckpt` (`scnet_xl_ihf`) | 44,100 Hz | 485,100 (11 s) | default 4 | 205 MB | In `MODEL_REGISTRY`, unused |
| Unused local | `scformer_fp16_musdb_moises_sdr_9.3759.ckpt` (`scformer_moises`) | 44,100 Hz | 352,800 (8 s) | default 4 | 39 MB | In `MODEL_REGISTRY`, unused |
| Unused local | `mvsep_mega_model_bs_roformer_53_stems_v1.ckpt` (`mvsep_mega_53`) | 44,100 Hz | 441,000 (10 s) | default 2 | 1.3 GB | In `MODEL_REGISTRY`, unused |
| Unused local | `htdemucs_ft` (4× `.th`), `hdemucs_mmi` (`.th`) | 44,100 Hz | — | — | ~484 MB | Legacy Demucs fallback |

**Local runtime compatibility (`stems/msst_runner.py` & MSST `7782c26`):**
- Supported `model_type` values in local `utils/settings.py`: `bs_roformer`, `bs_roformer_official`, `mel_band_roformer`, `mel_roformer_official`, `sub_roformer`, `sc_former_fission`, `scnet`, `scnet_masked`, `scnet_tran`, `scnet_unofficial`, `htdemucs`, `mdx23c`, `bs_mamba2`, `bs_conformer`, `mel_band_conformer`, `dr_roformer`, `dbs_bs_roformer`, `dbs_mel_roformer`, `vit_mel_roformer`, `apollo`, `bandit`, `bandit_v2`, `dttnet`, `deformer`, `stem_fission`, `moises_light`.
- **Not present in MSST `7782c26`:** `bs_polarformer` / PoPE layers (grep for `polar` across `msst/models/` and `msst/utils/` returns no PolarFormer module).
- **AMP defaults:** `msst_runner.py` uses `bfloat16` default (with automatic `float16` → `float32` fallback), `batch_size=1`, and `PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True`. RTX 3080 Ti (Ampere SM86) natively supports both `fp16` and `bf16` Tensor Cores.

---

## 1. Vocals & Instrumental / Bleedless / Dereverb

In Fretline's 3-stage cascade, Stage 1 computes `no_vocals = full - vocals` and feeds it to Stages 2 and 3. Therefore **both** high **instrumental fullness/SDR** (no vocal holes or hollowed guitar/cymbals) and **vocal bleedless** (no residual vocals leaking into `harmonic_no_bass`) matter equally.

### Benchmark Comparison (Primary Sources)

| Model / Checkpoint | Source | Vocals SDR (dB) | Instrumental SDR (dB) | SIR / SAR (Vocals) | Notes |
|---|---|---:|---:|---|---|
| **BS-Roformer-Viperx-1297** (`model_bs_roformer_ep_317_sdr_12.9755.ckpt`) | MSST / `audio-separator` | 10.87 (Multisong) / 11.77 (asep) | 16.45 (asep) | 27.40 / 12.68 | Current Stage 1 model #1; `dim=512, depth=12` |
| **BS-Roformer-Viperx-1296** (`model_bs_roformer_ep_368_sdr_12.9628.ckpt`) | `audio-separator` | 12.10 (asep) | 16.31 (asep) | 28.16 / 12.98 | Higher vocal SIR than 1297; slightly lower inst SDR |
| **MelBand Roformer Kim** (`vocals_mel_band_roformer.ckpt`) | MSST / `audio-separator` | 10.98 (Multisong) / 12.60 (asep) | — | 25.58 / 13.44 | Base for unwa FT/FT2/FT3 series |
| **MelBand Roformer Kim FT** (`mel_band_roformer_kim_ft_unwa.ckpt`) | `audio-separator` | 12.44 (asep) | — | 26.50 / 13.17 | Slightly higher SIR than base Kim |
| **MelBand Roformer Kim FT2 Bleedless** (`mel_band_roformer_kim_ft2_bleedless_unwa.ckpt`) | `audio-separator` | — | — | — | Current Stage 1 model #2; tuned to minimize vocal bleed |
| **MelBand Roformer Big Beta 4 FT** (`melband_roformer_big_beta4.ckpt`) | `audio-separator` | 12.52 (asep) | — | 23.85 / 12.77 | Larger MelBand model by unwa |
| **MelBand Roformer Big Beta 5e FT** (`melband_roformer_big_beta5e.ckpt`) | `audio-separator` | 12.35 (asep) | — | 23.80 / 12.80 | Higher ISR (16.27) |
| **MelBand Roformer Big Beta 6 / 6X** (`melband_roformer_big_beta6x.ckpt`) | `audio-separator` | — | — | — | Latest Big Beta line by unwa; no cached asep score |
| **BS-Roformer Vocals by Gabox** (`bs_roformer_vocals_gabox.ckpt`) | `audio-separator` | 9.38 (asep) | **17.21 (asep)** | 25.32 / 9.33 | Standout inst SDR/SIR (28.26 inst SIR) |
| **BS-Roformer Vocals Resurrection** (`bs_roformer_vocals_resurrection_unwa.ckpt`) | `audio-separator` / unwa | — | — | — | 2025–2026 restoration/cleanliness fine-tune of Viperx-style BS-Roformer |
| **BS-Roformer Vocals Revive V2 / V3e** (`bs_roformer_vocals_revive_v3e_unwa.ckpt`) | `audio-separator` / unwa | — | — | — | High bleedless vocal restoration series |
| **MelBand Roformer Big SYHFT V1** (`MelBandRoformerBigSYHFTV1.ckpt`) | `audio-separator` | 12.26 (asep) | — | 26.07 / 12.83 | Strong vocal SDR & SIR |
| **BS PolarFormer FP16** (`model_bs_polarformer_float16.ckpt`) | MSST `v1.0.20` | **11.00 (Multisong)** | — | — | 51M params, 60 bands, 44.1 kHz, PoPE embeddings (~100 MB). *Needs MSST update check.* |
| **HTDemucs4 FT Vocals** (`04573f0d-f3cf25b2.th`) | MSST / `audio-separator` | 8.38 (Multisong) / 10.79 (asep) | — | 18.86 / 10.00 | Legacy baseline; ~2.5 dB behind Roformers |

**Specialized Bleedless / Dereverb / Denoise checkpoints (all in `audio-separator 0.49.2`):**
- **Vocal Dereverb:** `dereverb_mel_band_roformer_anvuew_sdr_19.1729.ckpt` (also `less_aggressive` variant `sdr_18.8050`), `dereverb-echo_mel_band_roformer_sdr_13.4843_v2.ckpt` (Sucial), `deverb_bs_roformer_8_384dim_10depth.ckpt`.
- **Denoise / Debleed:** `denoise_mel_band_roformer_aufr33_sdr_27.9959.ckpt` (+ `aggr` variant), `mel_band_roformer_bleed_suppressor_v1.ckpt` (unwa-97chris), `mel_band_roformer_denoise_debleed_gabox.ckpt`.
- **Instrumental-targeted Gabox / becruily / unwa line:** `mel_band_roformer_instrumental_bleedless_v1..v3_gabox.ckpt`, `mel_band_roformer_instrumental_fullness_v1..v4_gabox.ckpt`, `mel_band_roformer_instrumental_fv8b_gabox.ckpt`, `mel_band_roformer_instrumental_fvx_gabox.ckpt`, `bs_roformer_instrumental_resurrection_unwa.ckpt`, `bs_roformer_instrumental_resurrection_gabox.ckpt`, `mel_band_roformer_instrumental_becruily.ckpt` (15.36 inst SDR in asep).
- **Note on MVSEP proprietary leaderboard leaders:** MVSEP's live Multisong/Synth leaderboards list *BS Roformer 124 bands* (~14.5+ SDR on synth/multisong) as server-side leaders; those 124-band weights are **not** publicly released in MSST `7782c26` or `audio-separator 0.49.2`.

**Key takeaway for Stage 1:** Note that `vocals.flac` and `no_vocals.flac` are linked by subtraction (`no_vocals = full - vocals`). **Warning:** high-fullness / restoration models (like `Resurrection`) can slightly alter vocal reverb tails or phase in loud rock mixes, which affects the subtracted `no_vocals`. Always benchmark both vocal bleed *and* instrumental residue distortion before replacing `Viperx-1297` or `Kim FT2 Bleedless`.

---

## 2. Bass

Bass separation determines low-end note clarity, sub-bass retention, and whether kick drums leak into `bass.flac`.

### Benchmark Comparison (Primary Sources)

| Model / Checkpoint | Architecture / SR | MUSDB18HQ Bass SDR | Multisong Bass SDR | MSST Release / Compatibility |
|---|---|---:|---:|---|
| **SC-Former (MVSEP server variant)** | SCNet + RoFormer dual-path | 11.86 dB | **15.50 dB** | MVSEP benchmark (flagship variant; private weights) |
| **BS-Roformer Multi / SW** (`BS-Roformer-SW.ckpt`) | BS-Roformer 6-stem, 44.1 kHz | — | **14.62 dB** | Active locally (currently Stage 3 only) |
| **MVSep Bass: SCNet XL** (dedicated bass model) | SCNet XL | — | **13.81 dB** | MVSEP dedicated bass benchmark (`Other`: 17.93 dB) |
| **MVSep Bass: BS-Roformer** (dedicated) | BS-Roformer | — | 12.49 dB | MVSEP dedicated bass benchmark (`Other`: 16.59 dB) |
| **HTDemucs4 FT Bass** (`d12395a8-e57c48e6.th`) | Hybrid Transformer, 44.1 kHz | 12.02 dB (asep) | 11.96 dB | On disk (legacy) |
| **SCNet XL IHF** (`model_scnet_ep_36_sdr_10.0891.ckpt`) | SCNet XL, 44.1 kHz | **9.23 dB** | **11.94 dB** | **On disk, unused** (`v1.0.15`) |
| **SCNet XL** (`model_scnet_ep_54_sdr_9.8051.ckpt`) | SCNet XL, 44.1 kHz | 9.23 dB | 11.87 dB | `v1.0.13` |
| **SCNet Masked XL IHF** (`model_scnet_masked_ep_111_sdr_9.8286.ckpt`) | SCNet Masked, 44.1 kHz | 8.91 dB | 11.57 dB | `v1.0.17` |
| **SC-Former Small** (`scformer_fp16_musdb_only_sdr_9.0584.ckpt`) | SC-Former, 44.1 kHz | 8.54 dB | 11.14 dB | `v1.0.24` (local has `scformer_moises` Moises-augmented ckpt) |
| **BS-Roformer 4-stem** (`model_bs_roformer_ep_17_sdr_9.6568.ckpt`) | BS-Roformer 4-stem, 44.1 kHz | 8.48 dB | 11.08 dB | **Currently active** in Stage 2 (`v1.0.12`) |
| **SubRoformer Base 4-stem** (`sub_roformer_base_4stem.ckpt`) | Subband + RoFormer, **48 kHz** | — | — | **Currently active** in Stage 2 (`v1.0.23`), only native 48 kHz model |

**Key takeaway for Stage 2 Bass:**
- `SubRoformer Base 4-stem` (`sub_roformer_base_4stem.ckpt`, `dim=576`, `subband_n_bands=118`, `n_layers=12`, `chunk_size=96000` / 2 s, **native 48 kHz**) is uniquely valuable because it avoids 48 kHz ↔ 44.1 kHz polyphase resampling.
- However, replacing or augmenting `BS-Roformer 4-stem` (11.08 dB Multisong bass) with **`SCNet XL IHF`** (11.94 dB Multisong bass, **already on disk**) — and benchmarking `BS-Roformer-SW` run on `no_vocals` (14.62 dB Multisong bass) — is the single clearest, zero-download upgrade available for bass.
- **Architectural diversity bonus:** Ensembling a **sparse-compression CNN+RNN** (`SCNet XL IHF`) with a **subband Transformer** (`SubRoformer 48 kHz`) reduces correlated failure modes on distorted bass + kick overlap more than pairing two RoFormers. (MVSEP's own top bass ensemble explicitly pairs `SCNet XL + BS Roformer SW`.)

---

## 3. Drums

### Benchmark Comparison (Primary Sources)

| Model / Checkpoint | Architecture / SR | MUSDB18HQ Drums SDR | Multisong Drums SDR | Notes |
|---|---|---:|---:|---|
| **MVSep Drums Ensemble** (MelBand + SCNet XL + BS Roformer SW) | 3-model ensemble | — | **14.35 dB** | MVSEP dedicated drums leaderboard top |
| **BS-Roformer-SW** (`BS-Roformer-SW.ckpt`) | BS-Roformer 6-stem, 44.1 kHz | — | **14.11 dB** (MVSEP Drums) | **On disk**, currently unused in Stage 2! |
| **SCNet XL** (MVSep Drums dedicated) | SCNet XL | — | 13.42 dB | Dedicated drums model |
| **SCNet Large** (MVSep Drums dedicated) | SCNet Large | — | 13.01 dB | Dedicated drums model |
| **MelBand Roformer** (MVSep Drums dedicated) | MelBand Roformer | — | 12.76 dB | Dedicated drums model |
| **SCNet XL IHF** (`model_scnet_ep_36_sdr_10.0891.ckpt`) | SCNet XL 4-stem, 44.1 kHz | **11.81 dB** | **11.58 dB** | **On disk, unused** (`v1.0.15`) |
| **BS-Roformer 4-stem** (`model_bs_roformer_ep_17_sdr_9.6568.ckpt`) | BS-Roformer 4-stem, 44.1 kHz | 11.61 dB | 11.29 dB | **Currently active** in Stage 2 (`v1.0.12`) |
| **HTDemucs4 FT Drums** (`f7e0c4bc-ba3fe64a.th`) | Hybrid Transformer, 44.1 kHz | 10.02 dB (asep) | 11.13 dB | On disk (legacy) |
| **SC-Former Small** (`scformer_fp16_musdb_only_sdr_9.0584.ckpt`) | SC-Former, 44.1 kHz | 10.45 dB | 10.84 dB | `v1.0.24` |

**Sub-kit DrumSep (optional future use, not needed for Fretline's 9 mixes):**
If drum kit stems (kick/snare/toms/hh/cymbals) are ever wanted, MSST `docs/pretrained_models.md` recommends `drumsep_5stems_mdx23c_jarredou.ckpt` (kick **16.66**, snare **11.53**, toms **12.33**, hh **4.04**, cymbals **6.36**), and `audio-separator 0.49.2` includes `MDX23C-DrumSep-aufr33-jarredou.ckpt`. Newer MVSEP DrumSep leaders use BS-Roformer 5/10-stem and SCNet XL DrumSep variants (kick >18–19 dB SDR).

**Key takeaway for Stage 2 Drums:** Running `BS-Roformer-SW` on `no_vocals` (instead of waiting for Stage 3) unlocks a **+2.8 dB** Multisong drum model already sitting on disk (14.11 dB vs `bs_roformer_4stem`'s 11.29 dB), and pairing it with `scnet_xl_ihf` + `sub_roformer_4stem` mirrors MVSEP's top ensemble topology.

---

## 4. Guitar (Including Heavily Distorted Rock / Metal)

Guitar is consistently the hardest of Fretline's four stems because distorted guitars generate dense broadband harmonics (1.5–5 kHz) that overlap directly with vocals, snare wires, cymbals, and bass overtones. Under heavy brickwall limiting, binary/soft time-frequency masking produces watery "bubbling"/phasiness and robotic chirping when attention rapidly toggles masks.

### Benchmark Comparison & Candidates

| Model / Checkpoint | Source / SR | Stems | Guitar SDR / Notes | Compatibility |
|---|---|---|---|---|
| **BS-Roformer-SW** (`BS-Roformer-SW.ckpt`) | `jarredou/BS-ROFO-SW-Fixed` mirrors, 44.1 kHz | 6 (`bass, drums, other, vocals, guitar, piano`) | **~9.05 dB SDR** (MVSEP Guitar benchmark; `Other` ~16.02 dB). Active locally in Stage 3. | MSST `bs_roformer` (no URL in `MODEL_REGISTRY` yet) |
| **`guitar-distill` MSST** | MVSEP Guitar Leaderboard (2026) | Guitar | **~9.03–9.15 dB SDR** (distilled from SW-Satolep teacher). Watch for public open checkpoint release. | MVSEP leaderboard entry |
| **becruily Guitar** (`becruily_guitar.ckpt`) | `huggingface.co/becruily/mel-band-roformer-guitar`, 44.1 kHz | 1 (`Guitar`) | ~5.05 dB SDR on MVSEP/custom split (note: different benchmark split from SW's 9.05 dB — do not compare directly without A/B on the same tracks). Active locally (`dim=256, depth=4`, 44 MB). | MSST `mel_band_roformer` |
| **becruily Piano/Guitar** | `huggingface.co/becruily/bs-roformer-piano-guitar`, 44.1 kHz | Piano / Guitar | Sibling BS-Roformer specialized for piano & guitar separation; useful when rock tracks have dense keys/organ alongside guitar. | Needs download + YAML check |
| **MVSEP Mega 53-stem** (`mvsep_mega_model_bs_roformer_53_stems_v1.ckpt`) | MSST `v1.0.21`, 44.1 kHz | **53 stems**, incl. `electric-guitar`, `acoustic-guitar`, `guitar`, `bass`, `double-bass`, `drums`, `lead-vocal`, `back-vocal`, `vocal` | **1.3 GB on disk, untested.** Separates electric vs acoustic guitar explicitly — promising for distorted rock/metal guitar isolation or Stage 3 ensembling. | MSST `bs_roformer`, `chunk_size=441000` (configured for 12 GB GPU) |
| **HTDemucs4 6-stem** (`5c90dfd2-34c22ccb.th`) | Facebook Demucs / `audio-separator`, 44.1 kHz | 6 (`bass, drums, vocals, other, piano, guitar`) | Weak guitar isolation vs RoFormers (known bleed/artifacts on dense rock). Legacy fallback only. | `audio-separator` / MSST |

**Known rock/metal failure modes for Stage 3 guitar:**
1. **Harmonic smear in 1.5–5 kHz:** Distorted rhythm guitars share spectrum with rock/metal vocals (screams, grit) and snare crack. Any vocal bleed left after Stage 1 gets pulled into `guitar.flac`.
2. **Brickwall limiting / compression:** Smudged transients cause SubRoformer/BS-Roformer masks to "pump" or chatter during dense choruses. (Check ticket #129/#131 for DSP/loud-section diagnostics.)
3. **Subtract-cascade error accumulation:** Currently Stage 3 runs on `harmonic_no_bass = no_vocals - bass - drums`. That removes bass/drum interference cleanly **when Stage 1+2 are accurate**, but any bass/drum *over-subtraction* leaves phase-inverted ghosts of kick/snare/bass harmonics inside `harmonic_no_bass`. Testing `BS-Roformer-SW` directly on `no_vocals` (or comparing `full` vs `harmonic_no_bass`) avoids compounding errors.

---

## 5. VRAM, Sample Rate & Runtime Notes (RTX 3080 Ti, 12 GB)

- **Native sample rates:** Only **`SubRoformer Base 4-stem`** (`48,000 Hz`) matches Fretline's 48 kHz output natively. Every other model listed (`Viperx-1297`, `Kim FT2`, `BS-Roformer 4-stem`, `BS-Roformer-SW`, `becruily_guitar`, `SCNet XL IHF`, `SC-Former Moises`, `MVSEP Mega 53`, `BS PolarFormer`) operates natively at **44,100 Hz** and relies on `msst_runner.py`'s exact rational polyphase resampler (`147/160` and `160/147`).
- **12 GB VRAM fit:**
  - All active checkpoints (`Viperx-1297`, `Kim FT2`, `SubRoformer`, `BS-Roformer 4-stem`, `BS-Roformer-SW`, `becruily_guitar`) run at `batch_size=1` with `overlap=4` in FP16/BF16 comfortably inside 12 GB.
  - **`mvsep_mega_53` (1.3 GB ckpt, 53 stems):** `msst_runner.py` explicitly overrides `config.inference.chunk_size = 441000` (10 s) to fit within 12 GB VRAM, using `default_overlap=2` and `float16` AMP.
  - **`sub_roformer_4stem`:** tiny `chunk_size=96000` (2 s), 198 MB checkpoint — very low VRAM, fast inference.
  - **`scnet_xl_ihf` (205 MB) & `scformer_moises` (39 MB):** compact weights; comfortable at `overlap=4` in FP16/BF16 inside 12 GB.
  - **`BS PolarFormer FP16` (~100 MB, 51M params):** very low VRAM footprint once runtime compatibility is confirmed.
- **Runtime headroom:** Because `--quality sota` allows up to ~1 hour/song, increasing ensemble size (e.g., 3 models per stage) or raising `overlap=4` → `overlap=8` on Roformers is well within the compute budget on an RTX 3080 Ti.

---

## 6. Download URLs & Compatibility Summary

### Direct URLs (Verified Primary Sources)

| Model | Config URL | Weights URL |
|---|---|---|
| `scnet_xl_ihf` (MSST `v1.0.15`) | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.15/config_musdb18_scnet_xl_more_wide_v5.yaml` | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.15/model_scnet_ep_36_sdr_10.0891.ckpt` |
| `sub_roformer_4stem` (MSST `v1.0.23`) | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.23/subroformer_base_4stem.yaml` | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.23/sub_roformer_base_4stem.ckpt` |
| `scformer_moises` (MSST `v1.0.24`) | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.24/scformer_fp16_musdb_moises_sdr_9.3759.yaml` | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.24/scformer_fp16_musdb_moises_sdr_9.3759.ckpt` |
| `mvsep_mega_53` (MSST `v1.0.21`) | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.21/mvsep_mega_model_bs_roformer_53_stems.yaml` | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.21/mvsep_mega_model_bs_roformer_53_stems_v1.ckpt` |
| `bs_roformer_4stem` (MSST `v1.0.12`) | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.12/config_bs_roformer_384_8_2_485100.yaml` | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.12/model_bs_roformer_ep_17_sdr_9.6568.ckpt` |
| `becruily_guitar` (HuggingFace) | `https://huggingface.co/becruily/mel-band-roformer-guitar/resolve/main/config_guitar_becruily.yaml` | `https://huggingface.co/becruily/mel-band-roformer-guitar/resolve/main/becruily_guitar.ckpt` |
| `BS PolarFormer FP16` (MSST `v1.0.20` — *needs MSST compat check*) | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.20/model_bs_polarformer_float16.yaml` | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.20/model_bs_polarformer_float16.ckpt` |
| `KimberleyJSN MelBand` (HuggingFace) | `https://raw.githubusercontent.com/ZFTurbo/Music-Source-Separation-Training/main/configs/KimberleyJensen/config_vocals_mel_band_roformer_kj.yaml` | `https://huggingface.co/KimberleyJSN/melbandroformer/resolve/main/MelBandRoformer.ckpt` |
| `Viperx-1297` (UVR releases) | `https://raw.githubusercontent.com/ZFTurbo/Music-Source-Separation-Training/main/configs/viperx/model_bs_roformer_ep_317_sdr_12.9755.yaml` | `https://github.com/TRvlvr/model_repo/releases/download/all_public_uvr_models/model_bs_roformer_ep_317_sdr_12.9755.ckpt` |
| `anvuew Dereverb` (HuggingFace) | `https://huggingface.co/anvuew/dereverb_mel_band_roformer/resolve/main/dereverb_mel_band_roformer_anvuew.yaml` | `https://huggingface.co/anvuew/dereverb_mel_band_roformer/resolve/main/dereverb_mel_band_roformer_anvuew_sdr_19.1729.ckpt` |
| `aufr33 Denoise` (MSST `v.1.0.7`) | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v.1.0.7/model_mel_band_roformer_denoise.yaml` | `https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v.1.0.7/denoise_mel_band_roformer_aufr33_sdr_27.9959.ckpt` |
| `BS-Roformer-SW` | Local only (`BS-Roformer-SW.yaml`) — HuggingFace mirrors exist under `BS-ROFO-SW-Fixed` (`enerjazzer` / `HamJewel`, originally `jarredou`). | Add verified mirror URL to `MODEL_REGISTRY` if automating fresh installs. |

All `audio-separator 0.49.2` models listed in Section 1 (`bs_roformer_vocals_resurrection_unwa.ckpt`, `bs_roformer_vocals_revive_v3e_unwa.ckpt`, `bs_roformer_vocals_gabox.ckpt`, `melband_roformer_big_beta4/5e/6x.ckpt`, `mel_band_roformer_bleed_suppressor_v1.ckpt`, etc.) auto-download by filename via `Separator.load_model(model_filename=...)`.

---

## Recommended A/B Test Shortlist

1. **Zero-download wins (already on disk):**
   - Stage 2: Swap/add `scnet_xl_ihf` (+1.9× diverse architecture vs RoFormer) alongside `sub_roformer_4stem` (48 kHz native); test `bs_roformer_sw` run on `no_vocals` so its 14.11 dB drums and 14.62 dB bass contribute directly.
   - Stage 2: Benchmark `scformer_moises` vs `bs_roformer_4stem` on bass/drums.
   - Stage 3: Benchmark `mvsep_mega_53` (`electric-guitar` + `acoustic-guitar` + `guitar`) vs `BS-Roformer-SW` + `becruily_guitar` on distorted rock/metal choruses.
2. **High-signal `audio-separator 0.49.2` downloads for Stage 1:**
   - Test `bs_roformer_vocals_gabox.ckpt` (17.21 dB inst SDR), `bs_roformer_vocals_resurrection_unwa.ckpt`, `bs_roformer_vocals_revive_v3e_unwa.ckpt`, and `melband_roformer_big_beta6x.ckpt` (or `big_beta4`).
3. **Optional guitar add-on:**
   - Test `becruily/bs-roformer-piano-guitar` on guitar+keys rock mixes.
4. **Defer until verified:**
   - `BS PolarFormer FP16` (`v1.0.20`): requires checking whether MSST `7782c26` supports its YAML/PoPE layer or whether an MSST upgrade is needed.

## Primary Sources

- Local repository: `stems/separate_song.py`, `stems/msst_runner.py`
- Local MSST checkout (`~/.local/share/bias-stems/msst`, commit `7782c26`): `docs/pretrained_models.md`, `docs/mel_roformer_experiments.md`, `utils/settings.py`
- Local installed `audio-separator 0.49.2`: `audio-separator --list_models --list_format=json`
- Local model configs (`~/.local/share/bias-stems/models/*.yaml`) and `download_checks.json`
- MVSEP official pages & leaderboards: [mvsep.com](https://mvsep.com) (Multisong, Bass, Drums, DrumSep, Guitar, SC-Former, BS-Roformer-SW)
- ZFTurbo MSST releases: [github.com/ZFTurbo/Music-Source-Separation-Training/releases](https://github.com/ZFTurbo/Music-Source-Separation-Training/releases)
- HuggingFace model cards: `becruily/mel-band-roformer-guitar`, `becruily/bs-roformer-piano-guitar`, `anvuew/dereverb_mel_band_roformer`, `KimberleyJSN/melbandroformer`, `BS-ROFO-SW-Fixed` mirrors
