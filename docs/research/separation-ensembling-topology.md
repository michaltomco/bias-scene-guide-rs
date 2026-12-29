# Separation Ensembling, Pipeline Topology, and Asymmetric Rendering

**Ticket**: [fretline#128](https://github.com/michaltomco/fretline/issues/128) (Parent map: [#124](https://github.com/michaltomco/fretline/issues/124) — Audio Mix Separation Quality — SOTA Pipeline, Loud-Section Clarity & Portable Export)
**Branch**: `research/separation-ensembling-topology`
**Scope**: Pipeline topology (direct full-mix vs. cascaded subtraction), ensembling algorithms, asymmetric `Isolated <Instrument>` vs. `No <Instrument>` rendering, phase coherence (including live 3-band EQ re-blending), and inference-time boosters within a generous `SOTA` budget (up to ~1 hour/Song on RTX 3080 Ti).

---

## Executive Summary & Local Codebase Grounding

Fretline's current **SOTA** separation pipeline (`--quality sota` in [`stems/separate_song.py`](../../stems/separate_song.py) and [`stems/msst_runner.py`](../../stems/msst_runner.py)) runs a **3-stage cascaded subtraction** at `overlap=4`, `batch_size=1`, `48 kHz` output (with rational polyphase resampling `160/147` / `147/160` for `44.1 kHz` checkpoints), and pins ZFTurbo's `Music-Source-Separation-Training` (MSST) checkout at commit `7782c26`:

| Stage | Input Signal | Models (all `overlap=4` in SOTA) | Ensemble Rule | Derived `No <Instrument>` |
| :--- | :--- | :--- | :--- | :--- |
| **1 — Vocals** | `full` (48 kHz) | `BS-Roformer-Viperx-1297` + `MelBand Roformer Kim FT2 Bleedless` (via `audio-separator`) | 50/50 waveform avg (`avg_pair`) | `no_vocals = full - vocals` |
| **2 — Bass & Drums** | `no_vocals` (subtracted) | `sub_roformer_4stem` (native 48 kHz) + `bs_roformer_4stem` (44.1 kHz) | Bass: `smooth_softmax_stft(power=3.0, n_fft=4096, hop=1024, sigma=(1.0, 1.5))`; Drums: 50/50 waveform avg | `no_bass = full - bass`; `no_drums = full - drums` |
| **3 — Guitar** | `harmonic_no_bass = no_vocals - bass - drums` (doubly subtracted) | `bs_roformer_sw` + `becruily_guitar` (both 44.1 kHz) | 50/50 waveform avg (`avg_pair`) | `no_guitar = full - guitar` |

**Core architectural constraints** from [`ADR 0002`](../adr/0002-pre-rendered-audio-mixes-and-private-separator.md) and [`ADR 0004`](../adr/0004-integrated-stem-separator-worker.md):
- `Full` is always the untouched original recording (scaled down before inference only if `peak > 0.999` to prevent clipping).
- Every `No <Instrument>` mix is currently exact waveform subtraction `full - <instrument>`, guaranteeing `no_<inst> + <inst> == full` bit-for-bit (up to 16-bit FLAC quantization) and allowing different models per **Instrument** without cross-model summing artifacts.
- Fretline's Python worker runs locally in `~/.local/share/bias-stems/.venv` with MSST at `~/.local/share/bias-stems/msst` (`7782c26`).

**Headline findings**:
1. **Cascaded subtraction introduces progressive domain shift**: feeding `no_vocals` (and especially `no_vocals - bass - drums`) into models trained on *clean full mixtures* exposes them to out-of-domain vocal-subtraction residuals, phase-smearing from upstream STFT masking, and missing-stem masking priors. In loud/dense rock sections, this compounds error in Stage 3 (`guitar`). Direct full-mix inference avoids compounding domain shift and should be A/B-tested directly against Stage 2/3 cascading.
2. **Ensembling rule choice is asymmetric-capable**: in ZFTurbo's MSST `ensemble.py` (`7782c26`), `avg_wave` is consistently best or tied in objective SDR when models are of similar quality; `avg_fft` is comparable for phase-coherent ensembles; `min_fft` reduces bleed (conservative/bleedless); `max_fft` preserves fullness at the cost of bleed; `median_fft` rejects single-model outliers for **≥ 3 models**. Fretline's `smooth_softmax_stft` is a phase-preserving convex combination of complex STFT bins weighted by Gaussian-smoothed magnitudes, avoiding hard `max_spec` chirping—but when constituent models disagree in phase (e.g., 44.1 kHz vs. 48 kHz or different STFT windows), convex complex averaging attenuates magnitude.
3. **Asymmetric rendering vs. live 3-band EQ re-blending**:
   - Strictly **phase-coherent** live blending (`No <Instrument> + α · Isolated <Instrument>`) requires the exact complement invariant $N = F - S$. Breaking that invariant with two separate models ($N_{\text{agg}} = F - S_{\text{agg}}$ and $S_{\text{cons}}$) leaves a non-zero residual gap $S_{\text{agg}} - S_{\text{cons}}$ and risks **genuine comb filtering / phase cancellation** wherever the two pipelines disagree in phase.
   - Even with exact $N = F - S$, inserting a **minimum-phase IIR 3-band EQ** on `Isolated` rotates phase around crossover/boost frequencies, causing minor phase interaction against any bleed residual $-\epsilon$ inside $N$. Using a **linear-phase FIR 3-band EQ** (latency-matched to $N$) keeps the blend strictly comb-filter-free.
   - If standalone playback remains the only mode (never summing `No + Isolated` live), asymmetric rendering (`bleedless`/`min_fft` for `Isolated`, `fullness`/`max_fft` or dual-pass subtraction for `No <Instrument>`) is strictly stronger per track.
4. **Best-ROI inference-time boosters for a ~1-hour `SOTA` budget**:
   - **High ROI**: `bigshifts` (time-shifted cyclic averaging in MSST `utils/model_utils.py`), **`use_tta`** (channel swap + polarity inversion averaging — 3× runtime, proven SDR boost with zero phase distortion), and **`num_overlap=8`** (smooths boundary transitions with diminishing returns past 8).
   - **Low / negative ROI for distorted rock**: **inference-time `pitch_shift`** (phase vocoder/resampler introduces transient smearing and pre-echo on palm-muted guitars, snare hits, and distorted upper harmonics; better reserved for *training* augmentation).
   - **Targeted post-processing**: dedicated de-bleed / dereverb / denoise refinement passes (RoFormer checkpoints) can clean `Isolated` stems further, provided they do not alter timing/latency or break the complement invariant when re-blending.

---

## 1. Direct Full-Mix vs. Cascaded Subtraction

### What Fretline Currently Does

In [`stems/separate_song.py`](../../stems/separate_song.py):
- **Stage 1** runs on untouched `full` (`full.wav`).
- **Stage 2** (`sub_roformer_4stem`, `bs_roformer_4stem`) runs on `no_vocals = full - vocals`.
- **Stage 3** (`bs_roformer_sw`, `becruily_guitar`) runs on `harmonic_no_bass = no_vocals - bass - drums`.

### Domain-Shift Analysis

| Aspect | Direct Full-Mix Inference | Cascaded Subtraction (Current 3-Stage) |
| :--- | :--- | :--- |
| **Input distribution vs. training distribution** | **Matched.** Standard 4-stem (`sub_roformer_4stem`, `bs_roformer_4stem`), 6-stem (`bs_roformer_sw`), and guitar-specialist models are trained on full mixtures containing vocals, drums, bass, and guitars. | **Shifted.** Feeding `no_vocals` removes the vocal spectral mask prior; feeding `no_vocals - bass - drums` leaves subtraction residuals (phase-mismatched vocal sibilants, kick/snare transient holes, cymbal hash) that never appear in real training mixtures. |
| **Error propagation** | Independent per stage/model. A bad vocal estimate does **not** corrupt bass, drums, or guitar. | **Compounding.** Vocal bleed left in `no_vocals` can be misinterpreted as guitar/snare upper mids; over-subtracted vocal harmonics create spectral notches in Stage 2/3 that RoFormer self-attention interprets as real content boundaries. |
| **Phase & transient integrity** | Each model sees the coherent original mixture phase and intact drum/guitar attack transients. | Subtraction introduces localized phase cancellations around loud overlaps (e.g., vocals + distorted guitar + cymbals). High-frequency air and snare/pick transients can suffer hollowing or ringing. |
| **Instrument separation capacity** | Binary models (vocal/instrumental) retain maximum SDR because network capacity is focused on one split. Multi-stem models must partition capacity across overlapping mid-range instruments (guitar vs. keys vs. upper bass harmonics vs. snare). | Stripping vocals *first* removes the primary mid-range competitor to lead/rhythm guitar. When Stage 1 is near-perfect (modern BS/MelBand RoFormers achieve very high vocal SDR), Stage 2/3 can *sometimes* show lower vocal bleed—at the cost of subtraction artifacts. |
| **Compute cost** | Same or lower if a multi-stem pass emits multiple stems at once (`bass` + `drums` + `guitar` from one forward pass). | Strictly sequential stages; every upstream change invalidates downstream caches. |

**Key research takeaway**:
- **Never assume** cascading is free or strictly superior for `bass`, `drums`, or `guitar`. In particular, **Stage 3 doubly-subtracted input (`no_vocals - bass - drums`)** creates the largest domain shift because three separate model estimates (and two different ensemble rules: `avg_pair` for vocals/drums and `smooth_softmax_stft` for bass) have been subtracted before guitar inference ever runs.
- **Test in A/B (#127)**: Compare (a) current 3-stage cascade, (b) **direct full-mix** inference for Stage 2 (`bass`/`drums`) and Stage 3 (`guitar`), and (c) **single-stage vocal-scrub only** (Stage 2 & Stage 3 both reading `no_vocals`, skipping the `no_vocals - bass - drums` double subtraction).

Sources:
- Local Fretline pipeline: [`stems/separate_song.py`](../../stems/separate_song.py) (Stages 1–3).
- [BS-RoFormer paper — Lu et al., arXiv:2309.02612](https://arxiv.org/abs/2309.02612) (trained on full mixtures with complex-valued band-split masks).
- [Mel-Band RoFormer paper — Wang et al., arXiv:2310.01809](https://arxiv.org/abs/2310.01809) (overlapping Mel-scale subbands trained on full mixtures).
- [MVSEP](https://mvsep.com/) community/documentation discussions on binary vs. multi-stem separation and phase-corrected inversion.

---

## 2. Ensembling Algorithms

### MSST `ensemble.py` (Exact Grounding at Commit `7782c26`)

In `~/.local/share/bias-stems/msst/ensemble.py` (and documented in `~/.local/share/bias-stems/msst/docs/ensemble.md`), ZFTurbo implements 8 ensembling modes over `pred_track` of shape `(num_models, channels, length)`. All `*_fft` modes use `librosa.stft(..., n_fft=2048, hop_length=1024)` and reconstruct via `librosa.istft(..., hop_length=1024, length=final_length)`:

| Algorithm | Domain | Formula / Selection Rule | Weights Used? | Primary Behavior & Trade-offs |
| :--- | :--- | :--- | :--- | :--- |
| `avg_wave` | Time (1D) | $\frac{\sum_i w_i x_i}{\sum_i w_i}$ | Yes | Lowest artifact risk; MSST docs explicitly note: *"In my experiments `avg_wave` was always better or equal in SDR score comparing with other methods."* Works reliably even with 2 models. |
| `median_wave` | Time (1D) | $\text{median}_i(x_i)$ per sample | No | Rejects outlier samples when **≥ 3** models are ensembled; degenerates to `avg_wave` for 2 models. |
| `min_wave` | Time (1D) | $\arg\min_i |x_i|$ per sample | No | Aggressive sample-wise attenuation; introduces harsh distortion/chopping on polyphonic material. Rarely used. |
| `max_wave` | Time (1D) | $\arg\max_i |x_i|$ per sample | No | Boosts peaks and noise/bleed indiscriminately. Rarely used. |
| `avg_fft` | STFT (2D complex) | $\frac{\sum_i w_i Z_i}{\sum_i w_i}$ | Yes | Equivalent to `avg_wave` for linear STFTs with identical windowing when weights are constant, but note MSST uses `n_fft=2048, hop=1024` (50% overlap Hann) and librosa defaults. |
| `median_fft` | STFT (2D complex) | $\text{median}_i(\text{complex } Z_i)$* | No | Outlier-resistant for **≥ 3** models; suppresses artifacts hallucinated by a single rogue checkpoint without shrinking consensus energy. |
| `min_fft` | STFT (2D complex) | `lambda_min(..., key=np.abs)` | No | **Conservative / bleedless.** Picks the complex bin with smallest magnitude across models. Aggressively suppresses vocal/cymbal bleed in stems, but can sound thinner or slightly watery ("chirpy") on rapid bin switching. |
| `max_fft` | STFT (2D complex) | `absmax(..., axis=0)` | No | **Aggressive / fullness.** Picks the complex bin with largest magnitude across models. Preserves subtle harmonics and body, but passes through bleed from whichever model leaked most. |

*\*Note on implementation detail*: In MSST `ensemble.py` line 111, `median_fft` calls `np.median(pred_track, axis=0)` directly on the complex array (NumPy orders complex numbers lexicographically by real part then imaginary part, **not** by magnitude). For true magnitude-based median selection, one should compute median magnitude or take the median-magnitude bin explicitly, or smooth magnitudes first.

### Fretline's Current `smooth_softmax_stft`

In [`stems/msst_runner.py`](../../stems/msst_runner.py) (`smooth_softmax_stft`, lines 173–233):
- Uses `scipy.signal.stft` / `istft` with `n_fft=4096, hop=1024` (75% overlap Hann window, COLA-compliant at 48 kHz; `85.3 ms` window, `21.3 ms` hop).
- Smooths each model's magnitude spectrogram with a 2D Gaussian filter `sigma=(1.0, 1.5)` (frequency bins, time frames).
- Computes soft weights $w_a = \frac{(m_a + \varepsilon)^p}{(m_a + \varepsilon)^p + (m_b + \varepsilon)^p}$ with `power=3.0`.
- Outputs complex convex combination $Z = w_a Z_a + (1 - w_a) Z_b$.

**Strengths & subtle limitation**:
- **Strength**: Eliminates the watery/chirpy bin-switching artifacts of hard `max_fft` / `min_fft` while favoring the stronger low-end/harmonic bass estimate.
- **Limitation**: Because `Z` is a linear combination of **complex** bins $Z_a$ and $Z_b$, whenever the two models have a phase discrepancy $\Delta \theta(t, f)$ (for example, `sub_roformer_4stem` at native 48 kHz vs. `bs_roformer_4stem` resampled 44.1→48 kHz), vector addition shrinks $|Z|$ by $\cos(\Delta \theta / 2)$ in transition regions where $w_a \approx 0.5$. Conversely, a negative power (e.g., `power=-3.0`) would turn the same smooth weighting into a **soft-min** bleedless blender—worth exposing as an experiment in #127.

### Frequency-Band / Weighted Ensembling

- **Weighted averaging** (`avg_wave` / `avg_fft` with non-equal weights) is well-supported in MSST `ensemble.py` (`--weights`) and MVSEP ensembles. MSST docs caution: *"It's better to ensemble models which are of equal quality — in this case it will give gain. If one of model is bad — it will reduce overall quality."*
- **Frequency-band crossover ensembling** (e.g., blending Model A for `< 150 Hz` and Model B for `> 150 Hz` with a smooth linear-phase crossover) is directly relevant to **bass** and **guitar**:
  - For **bass**: native 48 kHz / sub-bass-strong checkpoints often win fundamentals (`30–120 Hz`), while harmonic/mid-focused checkpoints can separate distorted bass growl (`400 Hz–3 kHz`) from rhythm guitar more cleanly.
  - Because crossover masks depend **only on frequency** (not instantaneous bin magnitude), they avoid time-varying watery switching completely. Using a zero-phase/linear-phase crossover preserves phase coherence with `Full` when summed across stems.

### Multichannel Wiener Filtering (MWF) / Soft Masking

- **What it is**: Classic statistical post-processing (Nugraha et al., 2016; reference Python implementation `norbert` by Liutkus & Stöter, used in `open-unmix`). Given complex mixture STFT $X(t,f) \in \mathbb{C}^C$ and estimated source power spectrograms $v_j(t,f)$ (plus spatial covariance matrices $R_j(f) \in \mathbb{C}^{C \times C}$ updated via Expectation-Maximization), MWF computes a spatial filter $W_j(t,f) = v_j R_j (\sum_k v_k R_k)^{-1}$ so that $\hat{S}_j = W_j X$.
- **Why it helps magnitude-only models**: Older networks (`open-unmix`) predict magnitude spectrograms only and discard phase; copying raw mixture phase causes spatial smearing and comb artifacts. MWF exploits inter-channel stereo covariance to restore spatial image and guarantees **mixture additivity**: $\sum_j \hat{S}_j(t,f) = X(t,f)$.
- **Why it is lower priority for modern RoFormers**:
  1. BS-RoFormer and Mel-Band RoFormer **already predict complex-valued masks** (real + imaginary components) directly in STFT space, so they do not discard phase like magnitude-only DNNs.
  2. Applying an EM-based MWF *post-hoc* requires simultaneous estimates of **all** sources partitioning the mix (e.g. vocals + bass + drums + guitar + other). Using MWF with mismatched/incomplete stems or overly blurry power estimates causes bleed and "musical noise" in dense rock sections.
  3. **Exception worth noting**: A **generalized soft ratio mask** (IRM-style power-ratio mask derived from an ensemble of full-mix models) guarantees exact additivity ($\sum_j S_j = F$) without iterative EM instabilities. However, if Fretline derives `No <Instrument> = Full - <Instrument>`, single-stem subtraction already preserves exact additivity per instrument.

Sources:
- Local MSST checkout `7782c26`: `~/.local/share/bias-stems/msst/ensemble.py`, `~/.local/share/bias-stems/msst/docs/ensemble.md`.
- [Liutkus & Stöter — `norbert` multichannel Wiener filtering](https://sigsep.github.io/norbert/).
- [Open-Unmix / `umx` — PyTorch docs on differentiable MWF post-processing](https://github.com/sigsep/open-unmix-pytorch).
- [Nugraha, Liutkus & Vincent (2016) — Multichannel Audio Source Separation With Deep Neural Networks](https://hal.science/hal-01264178).
- [MVSEP ensemble documentation / algorithms](https://mvsep.com/).

---

## 3. Asymmetric Rendering (`Isolated` vs. `No <Instrument>`) & Phase Coherence Math

### Why Asymmetric Objectives Exist in MVSEP

On MVSEP benchmarks, separation quality is tracked on two competing axes:
- **Bleedless** (low leakage from *other* instruments into the target stem) — ideal for **`Isolated <Instrument>`**, where hearing rival guitar/cymbal/vocal bleed breaks transcription and ear training.
- **Fullness** (preserving all energy, transients, and harmonic tail of the *non-target* backing mix) — ideal for **`No <Instrument>`** (or removing the target *aggressively* so no ghost of the played instrument remains in the backing track).

In practice, MVSEP users pair:
- **Conservative / bleedless** ensemble (e.g., `min_fft`, soft-min STFT, or bleedless checkpoints like Kim FT2 Bleedless) for **`Isolated <Instrument>`**.
- **Aggressive / fullness** ensemble (e.g., `max_fft`, fullness checkpoints, or dual-pass removal) for **`No <Instrument>`**.

### Exact Mathematical Impact on Phase Coherence & Live 3-Band EQ Blending

Let $F(t)$ be the untouched `Full` mix, $S(t)$ be `Isolated <Instrument>`, and $N(t)$ be `No <Instrument>`. Consider a future Fretline live playback mode that blends `Isolated` back into `No <Instrument>` with optional scalar gain $\alpha \in [0, 1]$ and a 3-band EQ filter $H(\omega)$ on `Isolated`:

$$Y(t) = N(t) + \alpha \cdot (h * S)(t)$$

#### Case 1 — Symmetric Exact Waveform Complement (Current Fretline Invariant)
$$N(t) = F(t) - S(t)$$
Write the true signal as $F = S_{\text{true}} + R_{\text{true}}$ and the separation estimate as $S = S_{\text{true}} + \epsilon$, where $\epsilon$ is bleed/estimation error (positive for leaked other instruments, negative for dropped target energy). Then:
$$N(t) = R_{\text{true}}(t) - \epsilon(t)$$

Now apply blend $Y(t) = N(t) + \alpha (h * S)(t)$:
- **Flat EQ ($H(\omega) = 1$)**:
  $$Y(t) = F(t) + (\alpha - 1) S(t)$$
  - At $\alpha = 1$: $Y(t) = F(t)$ **identically** (zero comb filtering, zero residual error — bit-for-bit modulo 16-bit FLAC quantization).
  - For $0 < \alpha < 1$: $Y(t) = \alpha S_{\text{true}} + R_{\text{true}} + (\alpha - 1)\epsilon$ — smooth, monotonic attenuation of the instrument with **zero** phase cancellation.
- **With a 3-band Linear-Phase FIR EQ ($H_{\text{LP}}(\omega) \in \mathbb{R}_{\ge 0}$, latency-matched to $N$)**:
  $$Y(\omega) = R_{\text{true}}(\omega) + \alpha H_{\text{LP}}(\omega) S_{\text{true}}(\omega) + \big(\alpha H_{\text{LP}}(\omega) - 1\big)\epsilon(\omega)$$
  - Because $\arg H_{\text{LP}}(\omega) = 0$ at every frequency (after compensating the FIR group delay $(M-1)/2$ samples on $N(t)$), **no phase rotation occurs** and blending stays **strictly comb-filter-free** at all EQ settings.
- **With a 3-band Minimum-Phase IIR EQ (e.g., standard `mpv`/FFmpeg biquads)**:
  - $H_{\text{IIR}}(\omega) = |H(\omega)| e^{j\phi(\omega)}$ introduces non-zero phase shift $\phi(\omega) \neq 0$ around crossover/shelf/bell frequencies.
  - Because $S_{\text{true}}$ is absent from $N$ (to the extent separation succeeded), the true instrument does **not** comb-filter against itself—**but** any error/bleed residual $\epsilon$ appears in *both* $N$ (with sign $-1$) and $S$ (with sign $+H_{\text{IIR}}$). The resulting transfer factor on bleed is $\alpha |H(\omega)| e^{j\phi(\omega)} - 1$, which creates frequency-dependent ripple/phasing on leaked energy near steep filter slopes. Keep Q gentle or prefer linear-phase FIR if blending live.

#### Case 2 — Asymmetric Two-Pipeline Rendering ($N_{\text{agg}} \neq F - S_{\text{cons}}$)
Suppose `Isolated` uses a conservative model/ensemble $S_{\text{cons}} = S_{\text{true}} - d + \epsilon_c$ (low bleed $\epsilon_c$, possibly drops some target energy $d$), while `No <Instrument>` subtracts an aggressive model/ensemble $N_{\text{agg}} = F - S_{\text{agg}}$, where $S_{\text{agg}} = S_{\text{true}} + e$ (removes extra energy $e$).

Then summing them gives:
$$N_{\text{agg}}(t) + S_{\text{cons}}(t) = F(t) - \big(S_{\text{agg}}(t) - S_{\text{cons}}(t)\big) = F(t) - (d + e - \epsilon_c)$$

Two concrete failures appear when re-blending live:
1. **Non-null residual / "hole" at $\alpha = 1$**: $N_{\text{agg}} + S_{\text{cons}}$ can **never** reconstruct `Full`; missing energy $d + e$ stays scooped out.
2. **Genuine comb-filtering & phase cancellation**: if $S_{\text{cons}}$ and $S_{\text{agg}}$ were produced by different models, different sample rates (`44.1 kHz` vs `48 kHz`), or different STFT/window parameters, their error terms and band transitions carry uncorrelated phase offsets $\Delta\theta(t,f)$, causing audible hollowness/comb-filtering wherever $\Delta\theta$ approaches $\pi$.

#### Case 3 — `invert_using_spec` vs. Waveform Subtraction
In `python-audio-separator`, `invert_using_spec=True` derives the secondary stem by subtracting in the spectrogram domain rather than waveform domain. Note the crucial distinction:
- **Complex** STFT subtraction ($N_{\text{spec}} = F_{\text{spec}} - S_{\text{spec}}$) with matched COLA windows is mathematically equivalent to time-domain `full - stem` ($N + S = F$).
- **Magnitude-only** spectral subtraction ($|N| = \max(0, |F| - |S|), \angle N = \angle F$) **breaks** exact complement whenever $\angle S \neq \angle F$, preventing null cancellation with `Full`.

### Design Recommendation for Fretline

- **If Fretline adds live `No + α · EQ(Isolated)` blending**: keep `no_<inst> = full - <inst>` strictly (exact waveform complement) and use a **latency-matched linear-phase 3-band EQ** on the blended `Isolated` signal.
- **If standalone one-mix-at-a-time playback remains sufficient** (or Fretline stores an optional companion bleedless track only for transcription/solo listening): asymmetric rendering (`min_fft`/bleedless for `Isolated`, `max_fft`/aggressive or dual-pass subtraction for `No <Instrument>`) is safe and strictly optimizes each listening context independently.

Sources:
- [`ADR 0002`](../adr/0002-pre-rendered-audio-mixes-and-private-separator.md) (exact subtraction invariant).
- [`python-audio-separator` README / `Separator(invert_using_spec=...)`](https://github.com/nomadkaraoke/python-audio-separator).

---

## 4. Inference-Time Boosters for a Generous `SOTA` Budget (~1 Hour/Song on RTX 3080 Ti)

### Grounding in MSST (`7782c26`) and `audio-separator`

In `~/.local/share/bias-stems/msst/utils/model_utils.py`, three inference-time quality mechanisms are built in:
1. **`num_overlap` + linear fade windowing** (`demix`, lines 211–263, and `_getWindowingArray`, lines 558–591):
   - `fade_size = chunk_size // 10`, `step = chunk_size // num_overlap`, `border = chunk_size - step`, reflect-padded edges.
   - Linear fade-in/out over the first/last 10% of each chunk, normalized by accumulated `counter`.
2. **`bigshifts_wrapper`** (`utils/model_utils.py`, lines 122–159):
   - Shifts the whole mix circularly by `shift = x * (len // bigshifts)` for `x in range(bigshifts)`, runs `demix` on each shifted copy, unshifts, and **averages** the results across passes.
   - Eliminates fixed chunk-boundary phase alignment bias (even at a given `num_overlap`, chunk boundaries fall at completely different musical bars/transients on each shift).
3. **`apply_tta`** (`utils/model_utils.py`, lines 486–540):
   - Runs **3× passes**: original mix, **channel-swapped** mix (`mix[::-1]`, unswapped back), and **polarity-inverted** mix (`-1.0 * mix`, negated back), then averages all three.
   - Cancels model left/right stereo bias and polarity-dependent nonlinear artifacts inside transformer blocks/activation functions.

### Booster Evaluation Table

| Booster | Runtime Multiplier | Quality Impact (SDR / Artifacts) | Phase / Transient Safety (Distorted Rock) | Recommendation for `SOTA` |
| :--- | :--- | :--- | :--- | :--- |
| **`num_overlap = 8`** (up from 4) | ~2× vs. `overlap=4` | Modest gain (~0.02–0.05 dB SDR reported on MVSEP/community benchmarks); smooths boundary transitions and pulsing bleed. Diminishing returns past 8. | **Completely safe.** Pure overlap-add averaging in time domain. | **Include in A/B (#127)** — cheap relative to 1-hour budget. |
| **`use_tta` (L/R swap + polarity invert)** | 3× per model | Reliable incremental SDR boost and reduced stereo/harmonic variance; zero extra model downloads. | **Completely safe.** Exact linear symmetries; inversion cancels nonlinear bias without smearing transients. | **Strong candidate** for `SOTA` (especially Stage 1 vocals & Stage 3 guitar). |
| **`bigshifts` (e.g., 2–4)** | 2–4× per model | Reduces chunk-boundary errors by shifting where window edges land across the song. Overlaps partially in purpose with very high `num_overlap`. | **Completely safe.** Exact cyclic shift/unshift averaging. | **Include in A/B (#127)** (`bigshifts=2` or `3` vs. `overlap=8`). |
| **`chunk_size` / `segment_size` tuning** | ~1× (higher VRAM) | Matches model's **training** context length. Altering `chunk_size` away from training size on RoPE models (`BS-Roformer` / `MelBand Roformer`) can degrade stability or cause leakage. | Risk of attention instability if mismatched with training window. | **Keep model native `chunk_size`** unless checkpoint docs explicitly endorse larger values (e.g. "big" models). |
| **Inference-time `pitch_shift`** (`mdxc_params["pitch_shift"]`) | 1–2× | Occasionally helps outlier extreme-register vocals (very deep bass or very high falsetto). | **Hurts distorted rock.** Phase vocoder / pitch shifting introduces pre-echo, transient smearing on pick attacks/snare hits, and phase distortion across dense upper harmonics. | **Skip for `guitar`/`drums`/`bass`**; reserve only for training augmentation or outlier vocal rescue tests. |
| **Multi-pass de-bleed / dereverb / denoise (RoFormer)** | +1 pass per stem | Can noticeably strip residual cymbal/room reverb from `Isolated` vocals or guitar. Note: removing reverb *from* `Isolated` pushes that reverb into `No <Instrument>` if derived via `full - stem`! | Good when matched at 48 kHz/44.1 kHz, but alters natural decay/tail if overly aggressive. | **Test selectively on `Isolated` only** (be mindful of reverb moving to `No <Instrument>` if using `full - stem`). |

**Note on `torch.compile` and `--half` (pure fp16)**:
In MSST `utils/model_utils.py` (`half_model`, lines 66–99), rotary embeddings (`RotaryEmbedding`) **must stay in `fp32`** (`bf16` breaks rotary angles for positions > ~1000, and `fp16` loses ~0.015 dB). Pure fp16 network + fp32 STFT/iSTFT/RoPE saves VRAM and speeds up inference slightly, freeing headroom inside the 1-hour budget to spend compute on `use_tta` + `overlap=8` + stronger ensembles instead.

Sources:
- Local MSST checkout `7782c26`: `~/.local/share/bias-stems/msst/utils/model_utils.py` (`bigshifts_wrapper`, `apply_tta`, `demix`, `_getWindowingArray`, `half_model`).
- [`python-audio-separator` `mdxc_params` docs](https://github.com/nomadkaraoke/python-audio-separator) (`overlap`, `segment_size`, `pitch_shift`).
- [MVSEP](https://mvsep.com/) inference parameter guidance (diminishing returns past `overlap=4–8`).

---

## Recommendations for Ticket #127 (Candidate Pipelines to A/B Test)

To get maximum signal without wasting GPU time, ticket #127 should structure its A/B matrix across four orthogonal axes on **loud/dense rock sections**:

1. **Topology axis**:
   - Current 3-stage cascade (`full → no_vocals → no_vocals - bass - drums`).
   - Direct full-mix inference for Stage 2 (`bass`/`drums`) and Stage 3 (`guitar`).
   - Hybrid single-stage vocal-scrub (`no_vocals` fed into *both* Stage 2 and Stage 3, eliminating Stage 3's double subtraction).
2. **Ensembling axis**:
   - `avg_wave` (MSST baseline, highest SDR baseline).
   - `smooth_softmax_stft` with positive `power` (soft-max) vs. negative `power` (soft-min / bleedless).
   - Frequency-band linear-phase crossover for `bass` (sub fundamentals vs. mid-range growl) and `guitar`.
   - `median_fft` (magnitude-ordered) if **≥ 3** checkpoints are ensembled for a stem.
3. **Asymmetric rendering axis**:
   - Compare strict `no_<inst> = full - <inst>` (required for future live linear-phase EQ blending) vs. standalone asymmetric pairs (`bleedless`/`min_fft` for `Isolated`, `fullness`/aggressive removal for `No <Instrument>`).
4. **Inference booster axis** (inside the ~1-hour `SOTA` budget):
   - Baseline (`overlap=4`, no TTA) vs. `overlap=8` vs. `use_tta=True` (3× L/R + polarity) vs. `bigshifts=2..3`.
   - Verify whether pure `fp16` with `fp32` RoPE matches `autocast` quality while freeing time for TTA/extra ensemble members.
