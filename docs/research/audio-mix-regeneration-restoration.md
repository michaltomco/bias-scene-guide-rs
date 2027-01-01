# Experimental Regeneration and Restoration of Separated Audio Mixes

**Ticket**: [michaltomco/maple#212](https://github.com/michaltomco/maple/issues/212)  
**Date**: 2027-01-01  
**Target Hardware**: Local NVIDIA RTX 3080 Ti (**12 GB VRAM**), Linux, Python `3.12.14`, PyTorch `2.14.1+cu126`, `torchaudio 2.11.0+cu126`, `audio-separator 0.49.2`, MSST checkout `7782c26` (no paid cloud APIs)  
**Status**: Complete (AFK research — no weights downloaded, no GPU inference run, no production code modified)

> **Prerequisite — Post-`#184` Baseline First**: Before prototyping any regeneration or restoration pass below, re-separate the 4 local **Songs** using the merged `#184` `SOTA` 3-stage cascade (`stems/separate_song.py`, `overlap=4`) to establish the clean post-SOTA baseline. Evaluating repair models against pre-SOTA artifacts risks optimizing for problems the current cascade already eliminated.

---

## Executive Summary

- **Non-generative / hybrid restoration beats pure generative regeneration for practice accuracy.** On dense rock/metal **Songs**, open-weight generative inpainting models risk hallucinating chords, palm mutes, snare hits, or timing drift; for guitar and bass practice against **Tabs**, note fidelity and `lag = 0` alignment matter more than filling every spectral gap plausibly.
- **Most restoration checkpoints in the wild target the wrong degradation.** Models like **Apollo** (`JusperLee/Apollo` and community universal variants) and **AudioSR** / **FlashSR** were trained on **MP3/codec compression and bandwidth truncation**, not **separation-induced spectral holes** (phase-cancellation notches and subtracted overlapping harmonics). Applying them blindly full-track risks smearing transients or inventing high-frequency fuzz.
- **Local MSST (`7782c26`) already ships native `apollo` architecture support** (`models/look2hear/models/apollo.py`, `configs/config_apollo.yaml`), and the local model cache (`~/.local/share/bias-stems/models/`) already holds several vocal/bleedless RoFormer checkpoints (`bs_roformer_vocals_revive_v3e_unwa.ckpt`, `bs_roformer_vocals_resurrection_unwa.ckpt`, `mel_band_roformer_kim_ft2_bleedless_unwa.ckpt`) alongside the `SOTA` cascade weights.
- **Automatic inconsistency detection + cross-faded wet/dry gating is the highest-leverage prerequisite.** Comparing `No <Instrument>` against `Full` and `Isolated <Instrument>` frame-by-frame (subtraction-depth ratio, spectral-hole deficit, phase-cancellation bins) lets any experimental repair pass leave clean sections **100% bit-identical** while targeting only hollowed passages.
- **Coexist with ADR 0002 via sidecar experimental files (Option A) or gated sidecar repair (Option B).** Because `#147` dropped live playback blending of `Isolated <Instrument>` into `No <Instrument>`, ADR 0002's strict `No <Instrument> = Full - Isolated <Instrument>` guarantee primarily protects zero inter-mix loudness jump, `lag = 0` phase-aligned switching, and an untouched `Full` mix. Any restoration/regeneration prototype should emit sidecar files (e.g., `no_guitar.restored.flac`) gated through the shared `-1.0 dBTP` true-peak finalizer rather than overwriting canonical FLACs.
- **Top 3 Prototype Candidates** for blind A/B against the `#184` `SOTA` baseline: (1) **DSP Spectral-Hole Detector + Cross-Faded Wet/Dry Gating** (foundation, zero VRAM), (2) **Apollo (Universal / `config_apollo.yaml`)** run strictly through gated wet/dry blending on hollowed `No <Instrument>` segments (tests whether non-generative band-split restoration helps separation holes), and (3) **ACE-Step 1.5 `repaint` mode** (Base/Turbo, 48 kHz stereo, MIT) strictly as a high-ceiling generative experiment on severely dropped short windows (`<= 15–30 s`).

---

## Local Environment Grounding (Read-Only Snapshot)

Observed directly on the local host without modifying files or installing packages:

- **Venv (`~/.local/share/bias-stems/.venv`)**: Python `3.12.14`, `torch==2.14.1+cu126` (CUDA available), `torchaudio==2.11.0+cu126`, `torchvision==0.29.2`, `audio-separator==0.49.2`, `librosa==1.0.1`, `numpy==2.5.5`, `scipy==1.18.1`, `soundfile==0.14.0`, `omegaconf==2.4.0`, `einops==0.8.2`, `rotary-embedding-torch==0.6.5`, `julius==0.2.8`, `onnxruntime-gpu==1.32.0`, `onnx2torch-py313==1.6.0`.
  - *Notable absences*: `transformers`, `diffusers`, `safetensors`, `huggingface_hub`, `pytorch-lightning`, `encodec`, `descript-audio-codec` are **not** installed in the separation venv. Running generative models (ACE-Step 1.5, VampNet, AudioSR, FlashSR, JASCO) would require a **separate isolated venv** so the locked `SOTA` separation environment stays untouched.
- **MSST checkout (`~/.local/share/bias-stems/msst`)**: Commit `7782c26` (`Merge pull request #308 from nonpapfif/fix-masked-loss-single-element`).
  - Contains `models/look2hear/models/apollo.py` and `configs/config_apollo.yaml` (`sr: 44100`, `chunk_size: 132300` / `3.0 s`, `num_channels: 2`, `win: 20`, `feature_dim: 256`, `layer: 6`, `target_instrument: 'restored'`).
  - Note: `pyproject.toml` lists optional extra `apollo = ["pytorch-lightning"]` for training/wrapper convenience; `MSST`'s inference path in `utils/settings.py` instantiates `BaseModel.apollo(**config.model)` directly and documents `apollo` in `docs/pretrained_models.md` and `docs/compatibility.md`.
- **Cached weights (`~/.local/share/bias-stems/models/`, 7.8 GB total)**:
  - Active `SOTA` / `Fast` cascade: `bs_roformer_vocals_gabox.ckpt` (610 MB), `melband_roformer_big_beta6x.ckpt` (1.6 GB), `sub_roformer_base_4stem.ckpt` (198 MB), `model_bs_roformer_ep_17_sdr_9.6568.ckpt` (503 MB), `BS-Roformer-SW.ckpt` (668 MB), `becruily_guitar.ckpt` (44 MB), `mvsep_mega_model_bs_roformer_53_stems_v1.ckpt` (1.3 GB).
  - Extra local weights already on disk (not used by `SOTA`): `bs_roformer_vocals_revive_v3e_unwa.ckpt` (610 MB), `bs_roformer_vocals_resurrection_unwa.ckpt` (196 MB), `mel_band_roformer_kim_ft2_bleedless_unwa.ckpt` (871 MB), `model_bs_roformer_ep_317_sdr_12.9755.ckpt` (610 MB), `model_scnet_ep_36_sdr_10.0891.ckpt` (205 MB), `scformer_fp16_musdb_moises_sdr_9.3759.ckpt` (39 MB), plus HTDemucs/Demucs3 `.th` weights.
  - **Not** currently cached: Apollo weights (`pytorch_model.bin` / universal checkpoint), `dereverb_mel_band_roformer`, `denoise_mel_band_roformer`, or any generative model weights.
- **Canonical DSP floor (`stems/dsp.py`, `stems/separate_song.py`, ADR 0002, ADR 0004)**:
  - `SAMPLE_RATE = 48000`, `MODEL_SR_44K = 44100`, rational polyphase resampling (`147/160` and `160/147`).
  - `PRE_SCALE_DBFS = -3.0` linear pre-scaling before separation.
  - Strict exact complement `no_<inst> = full - <inst>` in `float32`.
  - Two-pass shared 4×-oversampled true-peak finalizer targeting `TARGET_TP_DBTP = -1.01` (`<= -1.0 dBTP`), written atomically as TPDF-dithered `PCM_16` stereo FLAC (`~260–420 MB` per **Song**).
  - 5 Hard Gates enforced by `dsp.verify_song_mixes`: (1) `lag == 0`, (2) complement residual `<= -90.0 dBFS`, (3) zero clips, (4) max true peak `<= -1.0 dBTP`, (5) identical sample count/rate/channels, duration within `0.05 s`, and loudness mismatch `|delta| <= 0.01 dB`.

---

## 1. Conditional Generative Regeneration & Inpainting

Generative models synthesize new audio conditioned on surrounding context, remaining **Stems**, or text/symbolic prompts. Below is the verified open-weight status of candidate families relevant to regenerating hollowed `No <Instrument>` passages:

| Model | Open Weights? | License (Weights) | Native Rate / Channels | Max Window / Inpainting Support | Suitability for Rock/Metal Backing Repair |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **ACE-Step 1.5** (`ACE-Music/ACE-Step-1.5`) | **Yes** | **MIT** | **48 kHz stereo** | Up to **10 min** (LM-planned); native **`repaint`** (time-window inpainting), `lego` (additive instrument layer), `complete`, and `extract` task modes | **Strongest open-weight generative option.** Native 48 kHz stereo matches Maple with zero resampling; `repaint` preserves unmasked context while regenerating a flagged span. High hallucination risk on tight palm-muted riffs, odd meters, and exact chord voicings. Base/smaller variants run in `<4 GB` VRAM with offloading; XL (4B DiT) needs `>=12 GB` (often INT4/INT8 quantized). |
| **VampNet** (`hugofloresgarcia/vampnet`) | **Yes** | **CC BY-NC-SA 4.0** | **44.1 kHz** (via Descript Audio Codec) | Bidirectional masked acoustic token modeling; native **inpainting** & outpainting on short clips (window-based) | Moderate flexibility for short gap filling, but DAC tokenization degrades high-gain guitar distortion/cymbal air and can drift rhythmically/harmonically on dense metal. Non-commercial license. |
| **Stable Audio Open 1.0** (`stabilityai/stable-audio-open-1.0`) | **Yes** | Stability AI Community License | **44.1 kHz stereo** | Up to **47 s**; text-to-audio natively (inpainting requires custom latent masking / community pipelines, not out-of-the-box stem conditioning) | Poor audio-context lock for exact backing-track repair without custom audio-to-audio/inpainting scaffolding. Better suited for ambient texture than tight drum/bass/guitar sync. |
| **MusicGen-Stem** (`facebook/musicgen-stem-6cb` / `7cb`) | **Yes** | **CC-BY-NC 4.0** (code: MIT) | **32 kHz mono** per stem | Autoregressive parallel token streams (bass, drums, other) | **Unsuitable** for hi-fi Maple **Audio Mixes**: 32 kHz mono caps upper harmonics at 16 kHz and loses stereo guitar/cymbal imaging; autoregressive generation drifts off exact `Full` timing. |
| **JASCO** (`facebook/jasco-*`, 400M / 1B) | **Yes** | **CC-BY-NC 4.0** (code: MIT) | **32 kHz** (AudioCraft EnCodec) | Flow-matching conditioned on text + chords + drums (+ melody) | Better rhythmic/harmonic control than vanilla MusicGen, but **32 kHz** ceiling and lack of raw waveform context preservation make it weak for seamlessly patching a 48 kHz rock/metal **Audio Mix**. |
| **MusicLDM** (`ucsd-reach/musicldm`) | **Yes** | **CC-BY-NC-SA 4.0** | **16 kHz** | Latent diffusion + HiFi-GAN vocoder | **Unusable** for 48 kHz guitar/bass practice due to 16 kHz sample rate (8 kHz Nyquist wipes out guitar bite and cymbals). |
| **StemGen** (Parker et al., ICASSP 2024) | **No** | N/A | Paper/demo only | Audio-conditioned stem generation | **Blocked** — original model code and pre-trained weights were not publicly released by the authors. (Unrelated repos named `stemgen` on GitHub are NI Stem packagers or tracker renderers.) |
| **Diff-A-Riff** (Sony CSL Paris) | **No** | N/A | 48 kHz pseudo-stereo (paper) | Accompaniment generation from audio context | **Blocked** — code, datasets, and weights withheld from public release; only `SonyCSLParis/diffariff-companion` demo/docs exist. |
| **JEN-1 / JEN-1 Composer** (Jen Music AI) | **No** | N/A | 48 kHz stereo (paper) | Omnidirectional multi-track diffusion | **Blocked** — official weights are proprietary; only unofficial community PyTorch reimplementations exist. |

### Key Generative Assessment for Rock & Metal Practice

1. **Timing / Groove / Tone Lock**: None of the open-weight generative models guarantee sample-accurate (`lag = 0`) groove preservation or exact distortion timbre matching inside a dense mix. Even **ACE-Step 1.5 `repaint`** regenerates inside a latent space (DCAE/VAE) that can subtly shift phase, transient snap, and room tone relative to untouched FLAC samples.
2. **Hallucination Risk**: On complex or odd-meter rock/metal passages (e.g., polyrhythmic bass/drums, rapid palm-muted guitar chugs, layered double-tracked rhythms), generative completion tends to simplify rhythms, substitute generic chord tones, or invent fills/snare hits that clash with **Tabs** and the user's own playing.
3. **Where Generative Helps**: Only as an **experimental opt-in fallback** on short windows (`~2–15 s`) where an aggressive separation completely muted a secondary instrument and exact note transcription is secondary to musical continuity.

---

## 2. Targeted Neural Restoration & Spectral-Hole Repair (Hybrid / Non-Generative)

Unlike generative models, non-generative / hybrid restoration models map a degraded waveform directly to a cleaner waveform without inventing new musical notes.

### Crucial Distinction: Codec Restoration vs. Separation-Hole Repair

This distinction governs what each model can realistically fix:

| Degradation Type | Physical Cause | Typical Training Data | Effect on Separated `No <Instrument>` |
| :--- | :--- | :--- | :--- |
| **Codec / Bandwidth Degradation** | Lossy MP3/AAC quantization, low-pass cutoff (e.g., 32–128 kbps), pre-echo, high-frequency smearing | Paired lossless tracks degraded with MP3/AAC/low-pass filters (e.g., **Apollo**, **AudioSR**, **FlashSR**, **AP-BWE**) | **Mixed to harmful if applied full-track.** Can add pleasant upper-harmonic sheen if `Full` started lossy, but has **never seen** time-varying frequency notches carved out by subtractive separation masks. On dense cymbals/guitars it may sharpen hiss or smooth pick transients. |
| **Separation-Induced Artifacts** | Overlapping harmonics stolen by `Isolated <Instrument>`, phase-cancellation notches, musical noise, vocal/drum bleed | Paired raw/unprocessed **Stems** vs. degraded/mixed signals (**MSR / RawStems**, **DiCoSe**), or fine-tuned RoFormer **bleed/dereverb/denoise** checkpoints | **Directly targets the failure mode.** Learns what real residual instruments sound like in the presence of leakage, hollowing, and phase error. Currently much less mature as open-weight off-the-shelf checkpoints than vocal separators. |

### Specific Restoration Families Evaluated

#### A. Apollo (`JusperLee/Apollo` & Community Checkpoints)
- **Paper / Repo**: *Apollo: Band-sequence Modeling for High-Quality Audio Restoration* ([arXiv:2409.08514](https://arxiv.org/abs/2409.08514)), [`JusperLee/Apollo`](https://github.com/JusperLee/Apollo). License: **CC BY-SA 4.0**.
- **Architecture**: Frequency band-split module → band-sequence modeling → band reconstruction trained adversarially (GAN) on MUSDB18-HQ and MoisesDB compressed with lossy codecs. Operates at **44.1 kHz stereo** (`chunk_size: 132300` / `3.0 s` in MSST's `config_apollo.yaml`).
- **Community Universal / Vocal Checkpoints**: Community contributors (including **Lew**'s universal/vocal super-resolution checkpoints, mirrored as `apollo_model_uni.ckpt` / `apollo_model_v2.ckpt` in repos such as `patriotyk/Apollo` and `Sucial/MSST-WebUI`, and referenced on MVSEP) broaden Apollo beyond single-bitrate MP3s to general music restoration. Exact training recipes and redistribution licenses for community fine-tunes should be verified directly in the host repo's model card before bundling or shipping.
- **Fit for Maple**: Native support already exists in local MSST (`7782c26`). Because it processes short `3.0 s` chunks at 44.1 kHz, VRAM is well under 12 GB and runtime is fast. However, because Apollo is trained on codec loss (not separation holes), it should be tested **strictly with wet/dry gating** on hollowed mid/high segments to verify whether it rebuilds timbre or merely adds synthetic harmonic gloss.

#### B. RoFormer / Mel-Band RoFormer Cleanup, De-Bleed, De-Reverb, Denoise
Community checkpoints in MSST (`docs/pretrained_models.md`) and Hugging Face (`pcunwa`, `anvuew`, `aufr33`, `GaboxR67`, `Sucial`, `jarredou`) target specific artifact classes:
- **Bleed Suppression**: `Mel-Band Roformer Bleed Suppressor v1` by `unwa` / `97chris` (`mbr_bleed_supressor_unwa_97chris.ckpt`, stems `Bleed` / `Instrumental`). Targets residual vocal/instrument leakage left behind in an instrumental mix — useful if **bleed** is the problem, **not** if notes were hollowed out (it can make holes worse if applied aggressively).
- **Dereverberation / De-Echo**: `anvuew/dereverb_mel_band_roformer` (`dereverb_mel_band_roformer_anvuew_sdr_19.1729.ckpt`), `Sucial/Dereverb-Echo_Mel_Band_Roformer` (`dereverb-echo_mel_band_roformer_sdr_10.0169.ckpt`). Useful for drying out washed-out vocal reverb tails, **not** for filling missing guitar/bass body.
- **Denoise**: `aufr33` Mel-Band RoFormer Denoise (`denoise_mel_band_roformer_aufr33_sdr_27.9959.ckpt` and aggressive variant in MSST v1.0.7 releases). Targets broadband hiss/noise; again, risky on distorted rock guitar where fizz shares spectrum with hiss.
- **Vocal Fullness / Bleedless Fine-Tunes Already Cached Locally**: `bs_roformer_vocals_revive_v3e_unwa.ckpt` (`pcunwa/BS-Roformer-Revive`, tuned for vocal fullness), `bs_roformer_vocals_resurrection_unwa.ckpt` (`pcunwa/BS-Roformer-Resurrection`), and `mel_band_roformer_kim_ft2_bleedless_unwa.ckpt` (`pcunwa/Kim-Mel-Band-Roformer-FT`, tuned for minimal bleed). These are **Stage 1 separation alternatives**, not post-hoc `No <Instrument>` spectral-hole restorers — testing them belongs in a Stage 1 comparison if vocal-scrubbing is the root cause of a hollowed `No Vocals` or downstream `No Guitar`.

#### C. Bandwidth Extension & Super-Resolution (AudioSR, FlashSR, AP-BWE)
- **AudioSR** ([`haoheliu/versatile_audio_super_resolution`](https://github.com/haoheliu/versatile_audio_super_resolution), **MIT**): Latent diffusion super-resolution to **48 kHz**, `~4–6 GB` minimum VRAM. Designed to extrapolate missing high frequencies from low-sample-rate inputs (`>= 8 kHz`). Poor match for full-bandwidth 48 kHz FLAC **Audio Mixes** that have localized mid-range holes rather than a uniform low-pass cutoff.
- **FlashSR** ([`jakeoneijk/FlashSR_Inference`](https://github.com/jakeoneijk/FlashSR_Inference); community redistributions like `YatharthS/FlashSR` / `laion/FlashSR_One-step_Versatile_Audio_Super-resolution`): Single-step distilled diffusion to **48 kHz stereo**, much faster than multi-step AudioSR. Same caveat: trained for bandwidth extension, not subtractive separation notches.
- **AP-BWE** (Hugging Face mirrors `rsxdalv/AP-BWE`, `mhavo/ap-bwe-onnx`, **MIT**): Efficient GAN predicting parallel amplitude and phase to **48 kHz**, **speech-focused (monophonic)**. Poor match for stereo rock/metal backing mixes.

#### D. Emerging Separation-Aware Restoration Research (2025–2026)
- **Music Source Restoration (`MSR`) / `RawStems`** ([arXiv:2505.21827](https://arxiv.org/abs/2505.21827), [`yongyizang/music-source-restoration`](https://github.com/yongyizang/music-source-restoration), [`yongyizang/RawStems`](https://huggingface.co/datasets/yongyizang/RawStems)): Formalizes recovering unprocessed, undegraded stems from mixed/mastered/compressed audio (baseline `U-Former` combining U-Net + RoFormer). **Watch closely** for future rock/metal **Audio Mix** upgrades, because it explicitly models production degradation rather than assuming clean linear sums. Not yet a drop-in MSST checkpoint for Maple's `No <Instrument>` patch pass.
- **DiCoSe** (*Improving Source Extraction with Diffusion and Consistency Models*, [arXiv:2412.06965](https://arxiv.org/abs/2412.06965), [`Russell-Izadi-Bose/DiCoSe`](https://github.com/Russell-Izadi-Bose/DiCoSe)): Architecture-agnostic diffusion/consistency post-processing refiner trained directly to heal incomplete reconstructions and leakage left by deterministic separators. Conceptually the exact right paradigm for ticket #212, though not yet packaged as a plug-and-play 48 kHz music checkpoint in MSST / `audio-separator`.
- **RESTORE** (*REal-time Steerable Music resTORation and bandwidth Extension via stem disentanglement*, [arXiv:2609.28683](https://arxiv.org/abs/2609.28683), [`MelissaChen15/restore`](https://github.com/MelissaChen15/restore)): Expands HTDemucs into 6 semantic stems (vocals, music, broadband hiss, transient clicks/pops, residual, high-frequency extension). Tailored to historical/78rpm shellac degradation rather than modern separated rock mixes, though its steerable residual/extension design is a useful blueprint for Maple's wet/dry gating.

---

## 3. Automatic Inconsistency Detection (No Ground-Truth Stems)

Because Maple operates on arbitrary local **Songs** without ground-truth multitracks, detecting hollowed passages must rely on **self-referencing DSP proxies** comparing `Full`, `Isolated <Instrument>`, and `No <Instrument>` (all already sample-aligned at `lag = 0` in `48 kHz` `float32`).

### Recommended Frame-Level Feature Set

Compute STFTs (`n_fft=4096, hop=1024`, matching `stems/dsp.py` — `21.3 ms` hop, `11.7 Hz` bin resolution) over **Full**, **Isolated**, and **No** across musically meaningful sub-bands (e.g., Sub `20–80 Hz`, Bass/Low-Mid `80–250 Hz`, Body `250–1000 Hz`, Presence `1–4 kHz`, Air/Cymbals `4–16 kHz`):

1. **Subtraction-Depth Ratio / Band-Energy Deficit (`D_b(t)`)**:
   - `D_b(t) = 10 * log10( (E_no,b(t) + eps) / (E_full,b(t) + eps) )`
   - *What it catches*: Aggressive "ducking" where subtracting `Isolated <Instrument>` hollowed out a frequency band in `No <Instrument>`. Because a band can legitimately go silent if only the target **Instrument** is playing there, combine with onset/flux or cross-band context so intentional solo passages are not misflagged.
2. **Phase-Cancellation / Over-Subtraction Indicator (`C_b(t)`)**:
   - Compute frame-level complex correlation or energy non-additivity: `E_iso,b(t) + E_no,b(t) > E_full,b(t)` (excess energy created when `Isolated` and `No` partially cancel in-phase or out-of-phase).
   - *What it catches*: Severe time-frequency bins where a separation mask over-estimated `Isolated` and inverted phase into `No <Instrument>`, producing hollow comb-filtered timbre.
3. **Residual-Ratio / Mask-Collapse Proxy**:
   - Track the fraction of STFT bins in a frame where `|No(f,t)| / (|Full(f,t)| + eps)` drops sharply below the local 30-second rolling median in active bands (`E_full > -45 dBFS`).
   - *What it catches*: Localized mask collapse ("underwater" chirps, sudden mid-band dropouts) that broadband RMS alone misses.
4. **Multi-Band Spectral Flux, Crest Factor, and Spectral Flatness Divergence**:
   - Sudden spikes in **spectral flatness** (noise-like swishing from musical noise) or drops in **crest factor** (smeared drum/pick transients) in `No <Instrument>` relative to `Full` identify damaged sections even when total RMS looks normal.
5. **Loudness / Timbre Divergence** (optional sanity metric):
   - Short-term LUFS or K-weighted RMS delta + spectral centroid shift between adjacent clean and suspect frames to rank the **top N worst segments** in a **Song** for human blind A/B inspection.

### Practical Gating & Wet/Dry Blending Strategy

Even a strong detector produces false positives around single frames or transitions. Protect clean passages so they remain **100% bit-identical** to the canonical `#184` `SOTA` FLAC:

- **Dual-threshold hysteresis**: Open a repair gate when the composite anomaly score exceeds `T_high` (e.g., 90th percentile or `-12 dB` abnormal deficit + phase-cancellation trigger); keep it open until the score stays below `T_low < T_high` (prevents rapid chattering).
- **Minimum segment duration & pad**: Merge gaps `< 150 ms` and discard isolated spikes `< 250 ms`; pad accepted segments by `100–200 ms` on each side so model context spans the transition.
- **Raised-cosine / Hann cross-fade (`50–150 ms`)**: Blend `dry * (1 - w(t)) + wet * w(t)` only inside padded flagged windows, forcing `w(t) == 0.0` identically everywhere else.
- **RMS / Loudness matching inside the wet window**: Gain-match the repaired segment's RMS to its clean boundary neighbors (within bounded clamp, e.g., `±3 dB`) before running the global `-1.01 dBTP` true-peak finalizer.

---

## 4. Trade-offs vs. ADR 0002 & ADR 0004

### What Exact Complement Still Protects After `#147`

Note that `#147` **dropped live playback blending** of `Isolated <Instrument>` into `No <Instrument>`. Consequently, ADR 0002's strict exact-complement identity (`No <Instrument> = Full - Isolated <Instrument>`, residual `<= -90 dBFS`) primarily guarantees:

1. **Zero inter-mix loudness jump** (`|delta| <= 0.01 dB`, Gate 5) when switching between `Full`, `No <Instrument>`, and `Isolated <Instrument>`.
2. **Sample-accurate phase alignment (`lag = 0`, Gate 1)** across all 9 **Audio Mixes** during playback switching and timeline scrubbing.
3. **Untouched `Full` mix** (no separation, vocoder, or generative re-summing artifacts on the original recording).

Any restoration or regeneration pass applied only to `No <Instrument>` inherently **breaks Gate 2** (`complement_residual_db <= -90 dBFS`) because it modifies `No <Instrument>` without adding the opposite change to `Isolated <Instrument>`.

### Risk Matrix on Dense Rock & Metal

- **Timing / Phase (`lag = 0`)**: Generative models (ACE-Step 1.5, VampNet) can introduce fractional-sample or multi-millisecond timing drift through VAE/codec encode-decode round-trips. Non-generative band-split models (Apollo) require strict verification of zero-sample latency padding after `48k → 44.1k → 48k` rational resampling (`resample_array` in `stems/dsp.py`).
- **Musical Hallucination**: A wrong note or phantom snare hit inside a practice backing track actively misleads a bassist/guitarist learning against **Tabs**.
- **Loudness Consistency**: All modified mixes **must** still pass through `dsp.finalize_mixes_from_npy` (or equivalent shared true-peak pass) so `max_true_peak_dbtp <= -1.0 dBTP` and zero clips (Gates 3 & 4) remain enforced.

### Coexistence Options

| Option | Design | ADR 0002 Impact | Verdict |
| :--- | :--- | :--- | :--- |
| **Option A — Opt-in sidecar files** | Keep all 9 canonical FLACs untouched; emit experimental sidecar (e.g., `no_guitar.restored.flac`) alongside the **Song** for blind A/B or an opt-in experimental toggle. | **Zero violation.** Canonical 5 Hard Gates stay green; `Full` untouched. | **Recommended for prototyping.** Safe, reversible, clean A/B comparison. |
| **Option B — Gated localized sidecar repair** | Same sidecar isolation as Option A, but modifies *only* detector-flagged segments with `50–150 ms` Hann cross-fades. Clean regions stay bit-identical. | **Zero violation** while sidecar; explicitly documented Gate 2 deviation if ever promoted as a user-selectable mix. | **Recommended target architecture** if a restoration candidate passes blind A/B. |
| **Option C — Full-track replacement** | Overwrite canonical `no_<inst>.flac` with full-track restored/regenerated audio. | **Violates ADR 0002** Gate 2 (and risks degrading clean passages, breaking `lag = 0`, or adding hallucination across the whole **Song**). | **Rejected** for default pipeline. |

---

## 5. Local RTX 3080 Ti (12 GB VRAM) Feasibility & Top 3 Prototype Candidates

### Comparison Table

> **Estimate Transparency**: Runtime and VRAM figures not directly measured on this host are explicitly marked **(est.)** based on architecture/chunk specs and published model cards. No GPU inference was executed for this ticket.

| Model / Technique | Category | Open Weights & License | Sample Rate / Stereo | Local Compatibility (`torch 2.14.1+cu126`, `msst@7782c26`, `audio-sep 0.49.2`) | Est. VRAM (`<= 12 GB`?) | Est. Runtime / 6-min **Song** | Rock/Metal Strengths & Failure Modes |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **DSP Anomaly Detector + Hann Wet/Dry Gate** (`stems/dsp.py` extension) | Non-generative (DSP) | Repo code (no weights) | **48 kHz stereo** (native) | **Immediate** — pure NumPy/SciPy already in venv | **0 GB** (CPU) | **~5–15 s** (est.) | Zero artifacts, preserves clean sections bit-identically. Cannot fix holes alone — must pair with a repair pass. |
| **Apollo** (`JusperLee/Apollo` + community universal ckpt) | Hybrid / Non-generative (GAN band-split) | **Yes** — CC BY-SA 4.0 (official); verify community fine-tune cards | **44.1 kHz stereo** (needs `147/160` resample) | **Native in MSST** (`model_type: apollo`, `config_apollo.yaml`); needs weight download only | **~2–5 GB** (est., `3.0 s` chunk) | **~1–3 min** (est., full track); **<30 s** (gated) | Fast, no note hallucinations. **Risk**: trained on MP3/codec loss, not separation holes — may add synthetic high-freq sheen or smear snare/cymbal transients. |
| **ACE-Step 1.5** (`ACE-Music/ACE-Step-1.5`, `repaint` mode) | Generative (LM + DiT flow-matching) | **Yes** — **MIT** | **48 kHz stereo** (native) | **Separate venv needed** (`transformers`/`diffusers` not in `bias-stems/.venv`) | **<4 GB** base (offloaded) / **~10–12 GB** XL quantized (est.) | **~1–4 min** (est., gated short windows) | Best generative fidelity & native 48 kHz stereo. **Risk**: high hallucination risk on tight rock/metal riffs, odd meters, and palm-muted chugs; VAE phase drift. |
| **Mel-Band RoFormer Bleed Suppressor** (`unwa` / `97chris`) | Non-generative (mask/separator) | **Yes** (HF mirror; verify card license) | **44.1 kHz stereo** | **Direct** via MSST / `audio-separator` | **~2–4 GB** (est.) | **~1–2 min** (est.) | Cleans residual bleed/leakage well. **Does not fill spectral holes** — can thin out an already hollowed `No <Instrument>`. |
| **AudioSR** (`haoheliu/versatile_audio_super_resolution`) | Generative (latent diffusion BWE) | **Yes** — **MIT** | **48 kHz** (upsampling) | **Separate venv needed** | **4–6 GB min** (documented) | **~5–15 min** (est., full track) | Restores missing highs above cutoff. **Poor fit**: targets uniform bandwidth truncation, not mid-band separation notches. |
| **FlashSR** (`jakeoneijk/FlashSR_Inference`) | Generative (1-step distilled BWE) | **Yes** (check Apache-2.0 / research terms per fork) | **48 kHz stereo** | **Separate venv needed** | **~4–6 GB** (est.) | **~30–90 s** (est.) | Much faster than AudioSR. Same caveat: wrong degradation prior for mid-band separation holes. |
| **VampNet** (`hugofloresgarcia/vampnet`) | Generative (masked DAC tokens) | **Yes** — CC BY-NC-SA 4.0 | **44.1 kHz** (DAC codec) | **Separate venv needed** | **~4–8 GB** (est.) | **~2–6 min** (est., gated windows) | Native bidirectional inpainting. **Risk**: DAC degrades high-gain guitar distortion/cymbals; non-commercial license. |
| **MusicGen-Stem / JASCO** | Generative (EnCodec AR / Flow) | **Yes** — CC-BY-NC 4.0 | **32 kHz** (Stem: mono) | **Separate venv needed** | **~8–12+ GB** (est.) | N/A | **Poor fit**: 32 kHz ceiling (+ mono on MusicGen-Stem) breaks practice fidelity and timing lock. |

### Ranked Top 3 Prototype Candidates (Blind A/B vs. `#184` `SOTA` Baseline)

After re-separating the 4 local **Songs** with the merged `#184` `SOTA` pipeline:

1. **Candidate 1 (Foundation — Required First): Self-Referencing DSP Anomaly Detector + Hann Wet/Dry Gate**
   - **Implementation**: Pure NumPy/SciPy prototype script (zero downloads, zero GPU VRAM) operating on `full.flac`, `<inst>.flac`, and `no_<inst>.flac`.
   - **Target Problem**: Pinpoint muted secondary parts, band-energy deficits, and phase-cancellation bins across the 4 post-SOTA **Songs**, and guarantee clean passages stay bit-identical (`100%` untouched).
   - **Pass/Fail Criteria**:
     - Flags sections human ears identify as hollowed/ducked in >= 3 of 4 **Songs** (spot-check top 5 flagged windows per **Song**).
     - Produces clean `50–150 ms` Hann cross-fades with zero clicks/pops and `w(t) == 0.0` outside flagged windows.

2. **Candidate 2 (Lowest-Risk Repair Pass): Apollo (`JusperLee/Apollo` + Universal Fine-Tune via Local MSST)**
   - **Exact Checkpoints / Repo**: Official `JusperLee/Apollo` (`pytorch_model.bin` with MSST `configs/config_apollo.yaml`, `model_type: apollo`) and, if licensed/verified on its Hugging Face card, community universal variant (`apollo_model_uni.ckpt` from `patriotyk/Apollo` / `Sucial/MSST-WebUI`).
   - **Target Problem**: Test whether non-generative band-split restoration rebuilds hollowed mid/high timbre on the **Candidate 1 flagged segments** without inventing notes or shifting timing.
   - **Pass/Fail Criteria** (blind A/B sidecar `no_<inst>.apollo_gated.flac` vs. `#184` `SOTA` `no_<inst>.flac`):
     - Zero audible hallucinated notes or rhythmic shifts.
     - Verified `lag = 0` alignment relative to `Full` across untouched and repaired boundaries.
     - `max_true_peak_dbtp <= -1.0 dBTP` and zero clips after shared finalizer.
     - Preferred over `#184` `SOTA` in blind listening on **>= 2/3** of flagged hollowed segments with **zero** objectionable sheen/transient-smear regression on cymbals or snare.

3. **Candidate 3 (High-Ceiling Generative Experiment): ACE-Step 1.5 `repaint` Mode**
   - **Exact Repo / Mode**: [`ACE-Music/ACE-Step-1.5`](https://github.com/ACE-Music/ACE-Step-1.5) (MIT), run in a **separate isolated Python venv** (do not mutate `~/.local/share/bias-stems/.venv`), using `task_type=repaint` strictly on the **2–3 worst flagged segments** (`2–15 s` windows) where secondary parts were nearly muted.
   - **Target Problem**: Severely muted secondary parts that no non-generative model can recover.
   - **Pass/Fail Criteria** (blind A/B sidecar vs. `#184` `SOTA`):
     - Fits within `<= 12 GB` VRAM on RTX 3080 Ti (base or quantized XL checkpoint).
     - No jarring groove drift, wrong chord/bass root, or tone-change seam at cross-fade boundaries.
     - Expected outcome: likely too hallucinatory for default rock/metal practice, so pass bar is strictly **opt-in experimental recovery** for severely damaged sections only.

*Explicitly Deferred*: **AudioSR / FlashSR / AP-BWE** (wrong degradation prior — bandwidth truncation rather than separation holes), **MusicGen-Stem / JASCO / MusicLDM** (sample-rate/mono limits), and **StemGen / Diff-A-Riff / JEN-1** (closed weights). Revisit **MSR (`U-Former` / `RawStems`)** and **DiCoSe** when plug-and-play 48 kHz music restoration checkpoints mature.

---

## Sources & Primary Citations

### Local Primary Sources
- [GLOSSARY.md](file:///home/mito/Projects/maple-research-audio-regeneration/GLOSSARY.md) — Canonical Maple domain terminology.
- [0002-pre-rendered-audio-mixes-and-private-separator.md](file:///home/mito/Projects/maple-research-audio-regeneration/docs/adr/0002-pre-rendered-audio-mixes-and-private-separator.md) — Pre-rendered 16-bit 48 kHz FLAC **Audio Mixes**, exact-complement subtraction, and `-1.0 dBTP` shared headroom staging.
- [0004-integrated-stem-separator-worker.md](file:///home/mito/Projects/maple-research-audio-regeneration/docs/adr/0004-integrated-stem-separator-worker.md) — `SOTA` 3-stage cascade, `Fast` tier, 12 GB VRAM guardrails, and checkpoint pinning.
- [separate_song.py](file:///home/mito/Projects/maple-research-audio-regeneration/stems/separate_song.py), [msst_runner.py](file:///home/mito/Projects/maple-research-audio-regeneration/stems/msst_runner.py), [dsp.py](file:///home/mito/Projects/maple-research-audio-regeneration/stems/dsp.py) — Active worker, model registry, DSP primitives, and 5-Hard-Gate verifier.
- Local MSST checkout `~/.local/share/bias-stems/msst/` (`7782c26`): `docs/pretrained_models.md`, `configs/config_apollo.yaml`, `models/look2hear/models/apollo.py`.
- Local venv `~/.local/share/bias-stems/.venv` & model cache `~/.local/share/bias-stems/models/` (read-only inspection).

### External Primary Sources
- **ACE-Step 1.5**: [ACE-Music/ACE-Step-1.5 (GitHub)](https://github.com/ACE-Music/ACE-Step-1.5), [ACE-Music/Ace-Step1.5 (Hugging Face)](https://huggingface.co/ACE-Music/Ace-Step1.5) — MIT license, 48 kHz stereo, up to 10 min, `repaint` / `lego` / `complete` / `extract` task modes, VRAM notes.
- **VampNet**: [hugofloresgarcia/vampnet (GitHub)](https://github.com/hugofloresgarcia/vampnet) — Descript Audio Codec (`44.1 kHz`), masked acoustic token inpainting, CC BY-NC-SA 4.0 weights.
- **Stable Audio Open 1.0**: [Stability-AI/stable-audio-tools (GitHub)](https://github.com/Stability-AI/stable-audio-tools), [stabilityai/stable-audio-open-1.0 (Hugging Face)](https://huggingface.co/stabilityai/stable-audio-open-1.0) — 44.1 kHz stereo, 47 s max, Stability AI Community License.
- **MusicGen-Stem & JASCO**: [facebookresearch/audiocraft (GitHub)](https://github.com/facebookresearch/audiocraft), [MusicGen-Stem (HF)](https://huggingface.co/facebook/musicgen-stem-6cb), [JASCO (HF)](https://huggingface.co/facebook/jasco-chords-drums-400M) — 32 kHz EnCodec, MIT code / CC-BY-NC 4.0 weights.
- **MusicLDM**: [ucsd-reach/musicldm (Hugging Face)](https://huggingface.co/ucsd-reach/musicldm) — 16 kHz, CC-BY-NC-SA 4.0.
- **Closed-weight generative references**: StemGen (Parker et al., ICASSP 2024; demo page only, no official open weights), Diff-A-Riff ([SonyCSLParis/diffariff-companion](https://github.com/SonyCSLParis/diffariff-companion) — companion docs/demos only, no weights), JEN-1 / JEN-1 Composer (Jen Music AI; official weights proprietary, unofficial community PyTorch reimplementations only).
- **Apollo**: [arXiv:2409.08514](https://arxiv.org/abs/2409.08514), [JusperLee/Apollo (GitHub)](https://github.com/JusperLee/Apollo), MSST `configs/config_apollo.yaml` & `docs/pretrained_models.md` — CC BY-SA 4.0, 44.1 kHz stereo band-split GAN restoration.
- **AudioSR**: [haoheliu/versatile_audio_super_resolution (GitHub)](https://github.com/haoheliu/versatile_audio_super_resolution) — MIT, 48 kHz latent diffusion BWE, 4–6 GB min VRAM.
- **FlashSR**: [jakeoneijk/FlashSR_Inference (GitHub)](https://github.com/jakeoneijk/FlashSR_Inference), [laion/FlashSR_One-step_Versatile_Audio_Super-resolution (HF)](https://huggingface.co/laion/FlashSR_One-step_Versatile_Audio_Super-resolution) — 1-step distilled 48 kHz stereo BWE.
- **AP-BWE**: [rsxdalv/AP-BWE (Hugging Face)](https://huggingface.co/rsxdalv/AP-BWE), [mhavo/ap-bwe-onnx (Hugging Face)](https://huggingface.co/mhavo/ap-bwe-onnx) — MIT, 48 kHz speech-focused mono BWE.
- **RoFormer cleanup checkpoints**: `pcunwa/BS-Roformer-Revive`, `pcunwa/BS-Roformer-Resurrection`, `pcunwa/Kim-Mel-Band-Roformer-FT`, `anvuew/dereverb_mel_band_roformer`, `Sucial/Dereverb-Echo_Mel_Band_Roformer`, `unwa`/`97chris` bleed suppressor (`noblebarkrr/mvsepless_resources`), `aufr33` denoise (MSST v1.0.7 releases).
- **2025–2026 separation-aware restoration literature**: *Music Source Restoration* ([arXiv:2505.21827](https://arxiv.org/abs/2505.21827), [`yongyizang/music-source-restoration`](https://github.com/yongyizang/music-source-restoration), [`yongyizang/RawStems`](https://huggingface.co/datasets/yongyizang/RawStems)); *DiCoSe* ([arXiv:2412.06965](https://arxiv.org/abs/2412.06965), [`Russell-Izadi-Bose/DiCoSe`](https://github.com/Russell-Izadi-Bose/DiCoSe)); *RESTORE* ([arXiv:2609.28683](https://arxiv.org/abs/2609.28683), [`MelissaChen15/restore`](https://github.com/MelissaChen15/restore)).
