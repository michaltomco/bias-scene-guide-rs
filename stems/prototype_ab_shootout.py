#!/usr/bin/env python3
"""PROTOTYPE (wayfinder #125): A/B separation shootout & stem-cache harness.

Throwaway prototype script for map #124 / ticket #125:
  - Runs candidate separation pipelines on the wayfinder-124 benchmark clips.
  - Applies the unified DSP & headroom floor locked in #127:
      1. Pre-scale hot inputs to -3.0 dBFS before Stage 1.
      2. Boundary-hardened resampling (resample_poly padtype='line' + exact trim).
      3. Strict exact waveform complement No <Instrument> = Full - Isolated.
      4. Single shared 4x-oversampled true-peak gain factor (<= -1.01 dBTP)
         applied identically across all rendered Audio Mixes of a clip.
      5. Lossless PCM_24 48 kHz stereo FLAC outputs.
  - Caches raw float32 stems in ~/.local/share/bias-stems/benchmarks/wayfinder-124/shootout/stem_cache
    so blend sweeps and topology comparisons avoid redundant GPU passes.
  - Evaluates Hard Gates 1-5 and 5-band spectral diagnostics from written FLACs.
  - Emits deterministic-seed per-clip randomized blind mappings for the audition UI.

Do NOT promote directly to production; fold validated decisions into stems/ after #125.
"""

from __future__ import annotations

import argparse
import gc
import json
import math
import os
import random
import re
import shutil
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, Callable

# Set allocator behavior before importing torch to avoid fragmentation.
os.environ.setdefault("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")

VENV_DIR = Path.home() / ".local/share/bias-stems/.venv"
VENV_PY = VENV_DIR / "bin/python"
BENCH_ROOT = Path.home() / ".local/share/bias-stems/benchmarks/wayfinder-124"
SHOOTOUT_ROOT = BENCH_ROOT / "shootout"
STEM_CACHE_DIR = SHOOTOUT_ROOT / "stem_cache"
RENDERS_DIR = SHOOTOUT_ROOT / "renders"
REPORTS_DIR = SHOOTOUT_ROOT / "reports"
MODEL_DIR = Path.home() / ".local/share/bias-stems/models"
MSST_DIR = Path.home() / ".local/share/bias-stems/msst"

SAMPLE_RATE = 48000
MODEL_SR_44K = 44100
PRE_SCALE_DBFS = -3.0
PRE_SCALE_LIN = 10.0 ** (PRE_SCALE_DBFS / 20.0)  # ~0.70794578
TARGET_TP_DBTP = -1.01
TARGET_TP_LIN = 0.999 * (10.0 ** (-1.0 / 20.0))  # <= -1.01 dBTP with safety margin

SPECTRAL_BANDS = [
    ("20-120Hz", 20.0, 120.0),
    ("120-500Hz", 120.0, 500.0),
    ("500-2kHz", 500.0, 2000.0),
    ("2k-6kHz", 2000.0, 6000.0),
    ("6k-20kHz", 6000.0, 20000.0),
]

STAGE1_DEFAULT_CLIPS = [
    "forty-six-and-2__loud_climax",
    "my-medicine__loud_chorus",
    "periphery-marigold__loud",
    "the-weeknd-blinding-lights__loud",
]

PASS1_DEFAULT_CLIPS = [
    "pneuma__loud_climax",
    "pneuma__ambient_bridge",
    "forty-six-and-2__loud_climax",
    "periphery-marigold__loud",
    "daft-punk-get-lucky__loud",
    "john-mayer-neon__loud",
    "the-weeknd-blinding-lights__loud",
]

SCFORMER_SPOT_CHECK_CLIPS = [
    "pneuma__loud_climax",
    "periphery-marigold__loud",
    "daft-punk-get-lucky__loud",
]

ALL_INSTRUMENTS = ["bass", "guitar", "vocals", "drums"]

PASS1_SOTA_CANDIDATES: list[dict[str, Any]] = [
    {
        "id": "ref0_raw",
        "label": "Ref 0: Current Phase 2 (raw, untouched)",
        "tier": "sota",
        "is_raw_control": True,
    },
    {
        "id": "baseline_a",
        "label": "Baseline A: Current Phase 2 + Unified DSP floor",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "cand_b_vocal_scrub",
        "label": "Candidate B: Single-Stage Vocal-Scrub (3-model avg_wave)",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "cand_c_direct_full",
        "label": "Candidate C: Direct Full-Mix (3-model avg_wave)",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "cand_d_3stage_cascade",
        "label": "Candidate D: Upgraded 3-Stage Cascade (3-model avg_wave)",
        "tier": "sota",
        "is_raw_control": False,
    },
]

PASS1_FAST_CANDIDATES: list[dict[str, Any]] = [
    {
        "id": "fast0_current_dsp",
        "label": "Fast-0: Current Fast (Viperx -> SubRoformer -> SW, ov=2) + DSP",
        "tier": "fast",
        "is_raw_control": False,
    },
    {
        "id": "fast1_vocal_scrub",
        "label": "Fast-1: 2-Model Vocal-Scrub (Big Beta 6X -> SW, ov=2) + DSP",
        "tier": "fast",
        "is_raw_control": False,
    },
    {
        "id": "fast2_direct_sw",
        "label": "Fast-2: 1-Model Direct Full-Mix (SW only, ov=2) + DSP",
        "tier": "fast",
        "is_raw_control": False,
    },
]

VOCAL_CHECKPOINTS: dict[str, dict[str, str]] = {
    "viperx_1297": {
        "ckpt": "model_bs_roformer_ep_317_sdr_12.9755.ckpt",
        "label": "BS-Roformer Viperx-1297",
    },
    "kim_ft2": {
        "ckpt": "mel_band_roformer_kim_ft2_bleedless_unwa.ckpt",
        "label": "MelBand Roformer Kim FT2 Bleedless",
    },
    "gabox": {
        "ckpt": "bs_roformer_vocals_gabox.ckpt",
        "label": "BS-Roformer Vocals Gabox",
    },
    "big_beta6x": {
        "ckpt": "melband_roformer_big_beta6x.ckpt",
        "label": "MelBand Roformer Big Beta 6X",
    },
    "resurrection": {
        "ckpt": "bs_roformer_vocals_resurrection_unwa.ckpt",
        "label": "BS-Roformer Vocals Resurrection (unwa)",
    },
    "revive_v3e": {
        "ckpt": "bs_roformer_vocals_revive_v3e_unwa.ckpt",
        "label": "BS-Roformer Vocals Revive V3e (unwa)",
    },
}

STAGE1_CANDIDATES: list[dict[str, Any]] = [
    {
        "id": "s1_baseline_viperx_kim",
        "label": "Baseline pair: Viperx-1297 + Kim FT2 Bleedless (avg)",
        "models": ["viperx_1297", "kim_ft2"],
        "tier": "sota",
    },
    {
        "id": "s1_gabox",
        "label": "Single: BS-Roformer Vocals Gabox",
        "models": ["gabox"],
        "tier": "fast_or_sota",
    },
    {
        "id": "s1_big_beta6x",
        "label": "Single: MelBand Roformer Big Beta 6X",
        "models": ["big_beta6x"],
        "tier": "fast_or_sota",
    },
    {
        "id": "s1_resurrection",
        "label": "Single: BS-Roformer Vocals Resurrection",
        "models": ["resurrection"],
        "tier": "fast_or_sota",
    },
    {
        "id": "s1_revive_v3e",
        "label": "Single: BS-Roformer Vocals Revive V3e",
        "models": ["revive_v3e"],
        "tier": "fast_or_sota",
    },
    {
        "id": "s1_pair_gabox_beta6x",
        "label": "Pair: Gabox + Big Beta 6X (avg)",
        "models": ["gabox", "big_beta6x"],
        "tier": "sota",
    },
    {
        "id": "s1_pair_gabox_resurrection",
        "label": "Pair: Gabox + Resurrection (avg)",
        "models": ["gabox", "resurrection"],
        "tier": "sota",
    },
    {
        "id": "s1_pair_beta6x_resurrection",
        "label": "Pair: Big Beta 6X + Resurrection (avg)",
        "models": ["big_beta6x", "resurrection"],
        "tier": "sota",
    },
]


def ensure_venv() -> None:
    try:
        import numpy  # noqa: F401
        import scipy.signal  # noqa: F401
        import soundfile  # noqa: F401
        import torch  # noqa: F401
        from audio_separator.separator import Separator  # noqa: F401
    except ImportError:
        if VENV_PY.exists() and Path(sys.executable).resolve() != VENV_PY.resolve():
            os.execv(str(VENV_PY), [str(VENV_PY), __file__, *sys.argv[1:]])
        raise


np: Any = None
sf: Any = None
torch: Any = None
ndimage: Any = None
signal: Any = None
Separator: Any = None
MSSTModel: Any = None
smooth_softmax_stft: Any = None


def _load_deps() -> None:
    global np, sf, torch, ndimage, signal, Separator, MSSTModel, smooth_softmax_stft
    ensure_venv()
    script_dir = str(Path(__file__).resolve().parent)
    if script_dir not in sys.path:
        sys.path.insert(0, script_dir)
    import numpy as _np
    import soundfile as _sf
    import torch as _torch
    from scipy import ndimage as _ndimage, signal as _signal
    from audio_separator.separator import Separator as _Separator
    from msst_runner import MSSTModel as _MSSTModel, smooth_softmax_stft as _smooth_softmax_stft

    np = _np
    sf = _sf
    torch = _torch
    ndimage = _ndimage
    signal = _signal
    Separator = _Separator
    MSSTModel = _MSSTModel
    smooth_softmax_stft = _smooth_softmax_stft


# ---------------------------------------------------------------------------
# DSP & Metrics Helpers
# ---------------------------------------------------------------------------

def dbfs(val: float) -> float:
    return -120.0 if val <= 1e-6 else float(20.0 * math.log10(val))


def rms_db(x: np.ndarray) -> float:
    if x.size == 0:
        return -120.0
    return dbfs(float(np.sqrt(np.mean(x.astype(np.float64) ** 2))))


def peak_val(x: np.ndarray) -> float:
    return float(np.max(np.abs(x))) if x.size else 0.0


def resample_array_safe(
    x: np.ndarray,
    sr_in: int,
    sr_out: int,
    target_len: int | None = None,
) -> np.ndarray:
    """Boundary-hardened linear-phase rational polyphase resampler."""
    arr = np.asarray(x, dtype=np.float32)
    if arr.ndim == 1:
        arr = arr[:, None]
    if sr_in == sr_out:
        out = arr.astype(np.float32, copy=False)
    elif sr_in == SAMPLE_RATE and sr_out == MODEL_SR_44K:
        out = signal.resample_poly(arr, 147, 160, axis=0, padtype="line").astype(np.float32)
    elif sr_in == MODEL_SR_44K and sr_out == SAMPLE_RATE:
        out = signal.resample_poly(arr, 160, 147, axis=0, padtype="line").astype(np.float32)
    else:
        g = math.gcd(sr_out, sr_in)
        out = signal.resample_poly(arr, sr_out // g, sr_in // g, axis=0, padtype="line").astype(np.float32)
    if target_len is not None:
        if len(out) > target_len:
            out = out[:target_len]
        elif len(out) < target_len:
            pad = np.zeros((target_len - len(out), out.shape[1]), dtype=np.float32)
            out = np.concatenate([out, pad], axis=0)
    return out


def true_peak_4x(x: np.ndarray) -> float:
    if x.size == 0:
        return 0.0
    up = signal.resample_poly(x.astype(np.float32, copy=False), 4, 1, axis=0, padtype="line")
    return float(np.max(np.abs(up)))


def avg_wave(*arrays: np.ndarray) -> np.ndarray:
    acc = np.zeros_like(arrays[0], dtype=np.float64)
    for a in arrays:
        acc += a.astype(np.float64)
    return (acc / float(len(arrays))).astype(np.float32)


def band_rms_db(x: np.ndarray, sr: int = SAMPLE_RATE) -> dict[str, float]:
    """Compute 5-band spectral RMS in dBFS via Hann-windowed rFFT."""
    if x.size == 0:
        return {name: -120.0 for name, _, _ in SPECTRAL_BANDS}
    mono = x.mean(axis=1).astype(np.float64) if x.ndim == 2 else x.astype(np.float64)
    n = len(mono)
    win = np.hanning(n)
    spec = np.fft.rfft(mono * win)
    freqs = np.fft.rfftfreq(n, d=1.0 / sr)
    # Normalize power for Hann window
    power = (np.abs(spec) ** 2) * 2.0 / (np.sum(win ** 2) * n)
    out: dict[str, float] = {}
    for name, f_lo, f_hi in SPECTRAL_BANDS:
        mask = (freqs >= f_lo) & (freqs < f_hi)
        val = float(np.sqrt(np.sum(power[mask]))) if np.any(mask) else 0.0
        out[name] = round(dbfs(val), 2)
    return out


def lag_samples(ref: np.ndarray, sig: np.ndarray, max_lag: int = 2048) -> int:
    if rms_db(sig) < -80.0 or rms_db(ref) < -80.0:
        return 0
    r = ref.mean(axis=1).astype(np.float64)
    s = sig.mean(axis=1).astype(np.float64)
    r -= r.mean()
    s -= s.mean()
    n = 1 << int(math.ceil(math.log2(len(r) + len(s))))
    cc = np.fft.irfft(np.fft.rfft(s, n=n) * np.conj(np.fft.rfft(r, n=n)), n=n)
    win = np.concatenate([cc[-max_lag:], cc[: max_lag + 1]])
    return int(np.argmax(np.abs(win))) - max_lag


def free_gpu() -> None:
    gc.collect()
    if torch.cuda.is_available():
        torch.cuda.empty_cache()


def gpu_free_mb() -> float:
    if not torch.cuda.is_available():
        return 0.0
    free_b, _ = torch.cuda.mem_get_info()
    return free_b / (1024 * 1024)


def load_clip_with_prescale(clip_path: Path) -> tuple[np.ndarray, float]:
    """Load clip as float32 48 kHz stereo and pre-scale hot inputs to -3.0 dBFS."""
    full, sr = sf.read(str(clip_path), dtype="float32", always_2d=True)
    if sr != SAMPLE_RATE:
        full = resample_array_safe(full, sr, SAMPLE_RATE)
    if full.shape[1] == 1:
        full = np.concatenate([full, full], axis=1)
    elif full.shape[1] > 2:
        full = full[:, :2]
    pk = peak_val(full)
    if pk > PRE_SCALE_LIN:
        pre_scale = PRE_SCALE_LIN / pk
    else:
        pre_scale = 1.0
    work_full = (full * pre_scale).astype(np.float32)
    return work_full, pre_scale


def write_mixes_with_shared_gain(
    out_dir: Path,
    work_mixes: dict[str, np.ndarray],
    pre_scale: float,
    instruments: list[str],
    sr: int = SAMPLE_RATE,
) -> tuple[dict[str, dict[str, Any]], dict[str, Any]]:
    """Undo pre_scale, compute ONE global 4x true-peak gain, write PCM_24 FLACs, verify gates."""
    out_dir.mkdir(parents=True, exist_ok=True)
    nominal: dict[str, np.ndarray] = {
        k: (v / pre_scale).astype(np.float32) for k, v in work_mixes.items()
    }
    global_tp = max(true_peak_4x(arr) for arr in nominal.values())
    if global_tp > TARGET_TP_LIN:
        shared_gain = TARGET_TP_LIN / global_tp
    else:
        shared_gain = 1.0
    shared_gain_db = round(dbfs(shared_gain), 4)

    mix_stats: dict[str, dict[str, Any]] = {}
    written: dict[str, np.ndarray] = {}
    for name, arr in nominal.items():
        scaled = (arr * shared_gain).astype(np.float32)
        path = out_dir / f"{name}.flac"
        tmp = path.with_suffix(".tmp.flac")
        sf.write(str(tmp), scaled, sr, format="FLAC", subtype="PCM_24")
        tmp.replace(path)

        # Read back from disk so gates measure the actual persisted FLAC.
        disk_arr, disk_sr = sf.read(str(path), dtype="float32", always_2d=True)
        assert disk_sr == sr
        written[name] = disk_arr
        tp = true_peak_4x(disk_arr)
        mix_stats[name] = {
            "path": str(path),
            "size_mb": round(path.stat().st_size / (1024 * 1024), 3),
            "rms_dbfs": round(rms_db(disk_arr), 2),
            "peak_dbfs": round(dbfs(peak_val(disk_arr)), 2),
            "true_peak_dbtp": round(dbfs(tp), 2),
            "clips": int(np.sum(np.abs(disk_arr) >= 0.999999)),
            "band_rms_dbfs": band_rms_db(disk_arr, sr),
        }

    # Verify complement residual and lag from disk files.
    full_d = written["full"]
    recon_err_dbfs: dict[str, float] = {}
    lags: dict[str, int] = {}
    for inst in instruments:
        iso_k = inst
        no_k = f"no_{inst}"
        if iso_k in written and no_k in written:
            reconstructed = written[iso_k] + written[no_k]
            recon_err_dbfs[inst] = round(rms_db(full_d - reconstructed), 2)
            lags[inst] = lag_samples(full_d, reconstructed)

    res4_stats: dict[str, Any] | None = None
    if all(k in written for k in ("bass", "guitar", "vocals", "drums")):
        res4 = full_d - (written["bass"] + written["guitar"] + written["vocals"] + written["drums"])
        res4_rms = rms_db(res4)
        res4_stats = {
            "rms_dbfs": round(res4_rms, 2),
            "rel_db": round(res4_rms - rms_db(full_d), 2),
            "band_rms_dbfs": band_rms_db(res4, sr),
        }

    max_tp_dbtp = max(v["true_peak_dbtp"] for v in mix_stats.values())
    total_clips = sum(v["clips"] for v in mix_stats.values())
    max_recon = max(recon_err_dbfs.values()) if recon_err_dbfs else -120.0
    max_abs_lag = max((abs(v) for v in lags.values()), default=0)

    gate_info = {
        "pre_scale_db": round(dbfs(pre_scale), 4),
        "global_tp_before_dbtp": round(dbfs(global_tp), 2),
        "shared_gain_db": shared_gain_db,
        "per_file_gain_mismatch_db": 0.0,
        "max_true_peak_dbtp": round(max_tp_dbtp, 2),
        "total_clips": total_clips,
        "recon_err_dbfs": recon_err_dbfs,
        "max_recon_err_dbfs": round(max_recon, 2),
        "lags": lags,
        "max_abs_lag": max_abs_lag,
        "res4": res4_stats,
        "gate1_true_peak_ok": max_tp_dbtp <= -1.0 and total_clips == 0,
        "gate2_complement_ok": max_recon < -90.0 and max_abs_lag == 0,
        "gate3_uniform_gain_ok": True,
    }
    return mix_stats, gate_info


# ---------------------------------------------------------------------------
# Stem Caching & Model Runners
# ---------------------------------------------------------------------------

def _stem_cache_paths(
    clip_id: str,
    input_key: str,
    model_key: str,
    stem_name: str,
    overlap: int = 4,
) -> tuple[Path, Path]:
    cache_tag = model_key if overlap == 4 else f"{model_key}__ov{overlap}"
    base = STEM_CACHE_DIR / clip_id / input_key / cache_tag
    return base / f"{stem_name}.npy", base / "meta.json"


def _save_meta(meta_path: Path, meta: dict[str, Any]) -> None:
    meta_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = meta_path.with_suffix(".tmp.json")
    tmp.write_text(json.dumps(meta, indent=2) + "\n")
    tmp.replace(meta_path)


def run_asep_vocal_cached(
    clip_id: str,
    input_key: str,
    model_key: str,
    work_full: np.ndarray,
    overlap: int = 4,
    force: bool = False,
) -> tuple[np.ndarray, dict[str, Any]]:
    """Run one audio-separator vocal checkpoint with stem caching & VRAM telemetry."""
    ckpt = VOCAL_CHECKPOINTS[model_key]["ckpt"]
    npy_path, meta_path = _stem_cache_paths(clip_id, input_key, model_key, "vocals", overlap=overlap)
    if not force and npy_path.is_file() and meta_path.is_file():
        meta = json.loads(meta_path.read_text())
        if meta.get("overlap") == overlap:
            arr = np.load(str(npy_path)).astype(np.float32, copy=False)
            meta["cache_hit"] = True
            return arr, meta

    target_len = len(work_full)
    npy_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_dir = Path(tempfile.mkdtemp(prefix=f"ab_{model_key}_", dir=str(SHOOTOUT_ROOT)))
    in_wav = tmp_dir / "input.wav"
    sep_dir = tmp_dir / "out"
    sep_dir.mkdir(parents=True, exist_ok=True)
    sf.write(str(in_wav), work_full, SAMPLE_RATE, subtype="FLOAT")

    free_gpu()
    free_before_mb = gpu_free_mb()
    if torch.cuda.is_available():
        torch.cuda.reset_peak_memory_stats()

    t0 = time.time()
    print(f"  [GPU] {clip_id} | {model_key} ({ckpt}) overlap={overlap} free={free_before_mb:.0f} MiB", flush=True)
    sep = Separator(
        model_file_dir=str(MODEL_DIR),
        output_dir=str(sep_dir),
        output_format="WAV",
        normalization_threshold=1.0,
        amplification_threshold=0.0,
        mdxc_params={
            "segment_size": 256,
            "override_model_segment_size": False,
            "batch_size": 1,
            "overlap": overlap,
            "pitch_shift": 0,
        },
    )
    try:
        sep.load_model(model_filename=ckpt)
        produced = sep.separate(str(in_wav))
        vocals_arr: np.ndarray | None = None
        inst_arr: np.ndarray | None = None
        raw_names: list[str] = []
        for item in produced:
            p = Path(item)
            if not p.is_absolute():
                p = sep_dir / p
            m = re.search(r"\(([^)]+)\)", p.name)
            sname = m.group(1).strip().lower() if m else p.stem.lower()
            raw_names.append(sname)
            if sname in ("vocals", "vocal"):
                raw, sr_in = sf.read(str(p), dtype="float32", always_2d=True)
                vocals_arr = resample_array_safe(raw, sr_in, SAMPLE_RATE, target_len=target_len)
            elif sname in ("instrumental", "no vocals", "other"):
                raw, sr_in = sf.read(str(p), dtype="float32", always_2d=True)
                inst_arr = resample_array_safe(raw, sr_in, SAMPLE_RATE, target_len=target_len)
            p.unlink(missing_ok=True)
        if vocals_arr is None and inst_arr is not None:
            print(f"    (derived vocals = input - instrumental for {model_key})", flush=True)
            vocals_arr = (work_full - inst_arr).astype(np.float32)
        if vocals_arr is None:
            raise RuntimeError(f"Expected vocals/instrumental stem from {ckpt}, got {raw_names}")
    finally:
        elapsed_s = round(time.time() - t0, 2)
        peak_alloc_gb = (
            round(torch.cuda.max_memory_allocated() / (1024 ** 3), 3)
            if torch.cuda.is_available()
            else 0.0
        )
        peak_res_gb = (
            round(torch.cuda.max_memory_reserved() / (1024 ** 3), 3)
            if torch.cuda.is_available()
            else 0.0
        )
        del sep
        shutil.rmtree(tmp_dir, ignore_errors=True)
        free_gpu()

    np.save(str(npy_path), vocals_arr.astype(np.float32, copy=False))
    meta = {
        "clip_id": clip_id,
        "input_key": input_key,
        "model_key": model_key,
        "ckpt": ckpt,
        "overlap": overlap,
        "elapsed_s": elapsed_s,
        "peak_vram_alloc_gb": peak_alloc_gb,
        "peak_vram_reserved_gb": peak_res_gb,
        "gpu_free_before_mb": round(free_before_mb, 1),
        "vocals_rms_dbfs": round(rms_db(vocals_arr), 2),
        "raw_stems": raw_names,
        "cache_hit": False,
    }
    _save_meta(meta_path, meta)
    print(
        f"    done {elapsed_s:.1f}s | voc_rms={meta['vocals_rms_dbfs']:.2f} dBFS | "
        f"peak_vram={peak_res_gb:.2f} GB (alloc {peak_alloc_gb:.2f} GB)",
        flush=True,
    )
    return vocals_arr, meta


def run_msst_cached(
    clip_id: str,
    input_key: str,
    model_key: str,
    work_audio: np.ndarray,
    keep_stems: list[str],
    overlap: int = 4,
    amp_dtype: str | None = None,
    use_tta: bool = False,
    bigshifts: int = 1,
    force: bool = False,
) -> tuple[dict[str, np.ndarray], dict[str, Any]]:
    """Run one MSST model (supporting TTA/bigshifts/amp override) with stem caching."""
    cache_tag = model_key
    if amp_dtype:
        cache_tag += f"__{amp_dtype}"
    if overlap != 4:
        cache_tag += f"__ov{overlap}"
    if use_tta:
        cache_tag += "__tta"
    if bigshifts > 1:
        cache_tag += f"__bs{bigshifts}"

    base_dir = STEM_CACHE_DIR / clip_id / input_key / cache_tag
    meta_path = base_dir / "meta.json"
    all_present = all((base_dir / f"{s}.npy").is_file() for s in keep_stems) and meta_path.is_file()
    if not force and all_present:
        stems = {s: np.load(str(base_dir / f"{s}.npy")).astype(np.float32, copy=False) for s in keep_stems}
        meta = json.loads(meta_path.read_text())
        meta["cache_hit"] = True
        return stems, meta

    base_dir.mkdir(parents=True, exist_ok=True)
    free_gpu()
    free_before_mb = gpu_free_mb()
    if torch.cuda.is_available():
        torch.cuda.reset_peak_memory_stats()

    t0 = time.time()
    print(
        f"  [GPU] {clip_id} | {input_key} | {cache_tag} stems={keep_stems} free={free_before_mb:.0f} MiB",
        flush=True,
    )
    use_amp = amp_dtype != "float32"
    eff_amp = amp_dtype if (amp_dtype and amp_dtype != "float32") else None
    with MSSTModel(
        model_key,
        model_dir=MODEL_DIR,
        num_overlap=overlap,
        use_amp=use_amp,
        amp_dtype=eff_amp,
    ) as m:
        if model_key == "mvsep_mega_53":
            # Halve chunk_size (5.0 s = 500 * 441 frames) so 53-stem iSTFT fits comfortably
            # alongside desktop/Fretline/BIAS FX 2 on 12 GB VRAM.
            m.config.inference.chunk_size = 220500
        eff_chunk_size = int(getattr(m.config.inference, "chunk_size", getattr(m.config.audio, "chunk_size", 0)))
        if not use_tta and bigshifts <= 1:
            raw_out = m.separate_array(work_audio, keep_stems=set(keep_stems))
        else:
            if str(MSST_DIR) not in sys.path:
                sys.path.insert(0, str(MSST_DIR))
            from utils.model_utils import apply_tta, bigshifts_wrapper

            target_len = len(work_audio)
            mix_sr = resample_array_safe(work_audio, SAMPLE_RATE, m.model_sr)
            mix_ct = mix_sr.T.copy()
            wf = bigshifts_wrapper(m.config, m.model, mix_ct, m.device, m.model_type, bigshifts=bigshifts)
            if use_tta:
                wf = apply_tta(m.config, m.model, mix_ct, wf, m.device, m.model_type, bigshifts=bigshifts)
            want = {s.lower() for s in keep_stems}
            raw_out = {}
            for k, v in wf.items():
                kl = k.strip().lower()
                if kl in want:
                    stem_tc = np.asarray(v, dtype=np.float32).T
                    raw_out[kl] = resample_array_safe(stem_tc, m.model_sr, SAMPLE_RATE, target_len=target_len)
        actual_use_amp = bool(m.config.training.use_amp)
        actual_amp_dtype = str(m.config.training.amp_dtype) if actual_use_amp else "float32"

    elapsed_s = round(time.time() - t0, 2)
    peak_alloc_gb = (
        round(torch.cuda.max_memory_allocated() / (1024 ** 3), 3)
        if torch.cuda.is_available()
        else 0.0
    )
    peak_res_gb = (
        round(torch.cuda.max_memory_reserved() / (1024 ** 3), 3)
        if torch.cuda.is_available()
        else 0.0
    )
    free_gpu()

    stems: dict[str, np.ndarray] = {}
    for s in keep_stems:
        arr = raw_out[s.lower()]
        np.save(str(base_dir / f"{s}.npy"), arr.astype(np.float32, copy=False))
        stems[s] = arr

    meta = {
        "clip_id": clip_id,
        "input_key": input_key,
        "model_key": model_key,
        "cache_tag": cache_tag,
        "overlap": overlap,
        "chunk_size": eff_chunk_size,
        "amp_dtype": amp_dtype or "default",
        "actual_use_amp": actual_use_amp,
        "actual_amp_dtype": actual_amp_dtype,
        "use_tta": use_tta,
        "bigshifts": bigshifts,
        "elapsed_s": elapsed_s,
        "peak_vram_alloc_gb": peak_alloc_gb,
        "peak_vram_reserved_gb": peak_res_gb,
        "gpu_free_before_mb": round(free_before_mb, 1),
        "stem_rms_dbfs": {s: round(rms_db(arr), 2) for s, arr in stems.items()},
        "cache_hit": False,
    }
    _save_meta(meta_path, meta)
    return stems, meta


# ---------------------------------------------------------------------------
# Blending Helpers (Round 3 CPU sweeps)
# ---------------------------------------------------------------------------

def smooth_softmax_stft_n(
    arrays: list[np.ndarray],
    power: float = 3.0,
    n_fft: int = 4096,
    hop: int = 1024,
    sigma: tuple[float, float] = (1.0, 1.5),
    sr: int = SAMPLE_RATE,
) -> np.ndarray:
    """Numerically stable N-model Gaussian-smoothed soft-max (+p) / soft-min (-p) STFT blend.

    Uses stabilized log-space weights so negative powers never overflow on silent bins.
    """
    assert len(arrays) >= 2, "Pass at least 2 arrays"
    shape0 = arrays[0].shape
    for a in arrays[1:]:
        assert a.shape == shape0, f"Shape mismatch: {a.shape} != {shape0}"
    target_len, n_ch = shape0
    win = np.hanning(n_fft).astype(np.float32)
    eps = 1e-7
    out = np.empty_like(arrays[0], dtype=np.float32)

    for ch in range(n_ch):
        zs = []
        log_ws = []
        for a in arrays:
            _, _, z = signal.stft(
                a[:, ch], fs=sr, window=win, nperseg=n_fft, noverlap=n_fft - hop,
                boundary="zeros", padded=True,
            )
            zs.append(z)
            m = ndimage.gaussian_filter(np.abs(z).astype(np.float64), sigma=sigma)
            log_ws.append(power * np.log(np.maximum(m, 0.0) + eps))
        log_w_stack = np.stack(log_ws, axis=0)  # (K, F, T)
        log_w_stack -= np.max(log_w_stack, axis=0, keepdims=True)
        ws = np.exp(log_w_stack)
        ws /= np.sum(ws, axis=0, keepdims=True)
        z_out = np.zeros_like(zs[0], dtype=np.complex64)
        for k, z in enumerate(zs):
            z_out += ws[k].astype(np.float32) * z
        _, rec = signal.istft(
            z_out, fs=sr, window=win, nperseg=n_fft, noverlap=n_fft - hop,
            input_onesided=True, boundary=True,
        )
        if len(rec) >= target_len:
            out[:, ch] = rec[:target_len].astype(np.float32)
        else:
            out[: len(rec), ch] = rec.astype(np.float32)
            out[len(rec) :, ch] = 0.0
    assert np.all(np.isfinite(out)), "Non-finite value in smooth_softmax_stft_n"
    return out


def linear_phase_bass_crossover(
    low_arr: np.ndarray,
    high_arr: np.ndarray,
    cutoff_hz: float = 150.0,
    numtaps: int = 1025,
    sr: int = SAMPLE_RATE,
) -> np.ndarray:
    """Zero-phase complementary FIR crossover (~150 Hz) summing to exact unity."""
    h_lp = signal.firwin(numtaps, cutoff_hz, fs=sr, window="hann")
    # filtfilt gives zero-phase magnitude-squared response; use complementary
    # subtraction low_lp + (high - high_lp) to guarantee flat response and exact phase.
    low_lp = signal.filtfilt(h_lp, [1.0], low_arr, axis=0)
    high_lp = signal.filtfilt(h_lp, [1.0], high_arr, axis=0)
    return (low_lp + (high_arr - high_lp)).astype(np.float32)


def median_fft_magnitude(
    *arrays: np.ndarray,
    n_fft: int = 4096,
    hop: int = 1024,
    sr: int = SAMPLE_RATE,
) -> np.ndarray:
    """True magnitude-ordered median complex STFT blend (avoids lexicographic np.median)."""
    assert len(arrays) >= 3 and len(arrays) % 2 == 1, "Pass an odd number >= 3 arrays"
    target_len = arrays[0].shape[0]
    n_ch = arrays[0].shape[1]
    win = np.hanning(n_fft).astype(np.float32)
    mid = len(arrays) // 2
    out = np.empty_like(arrays[0], dtype=np.float32)
    for ch in range(n_ch):
        zs = []
        for a in arrays:
            _, _, z = signal.stft(
                a[:, ch], fs=sr, window=win, nperseg=n_fft, noverlap=n_fft - hop,
                boundary="zeros", padded=True,
            )
            zs.append(z)
        stack = np.stack(zs, axis=0)  # (K, F, T)
        mags = np.abs(stack)
        order = np.argsort(mags, axis=0)
        med_idx = order[mid : mid + 1]
        z_med = np.take_along_axis(stack, med_idx, axis=0)[0]
        _, rec = signal.istft(
            z_med, fs=sr, window=win, nperseg=n_fft, noverlap=n_fft - hop,
            input_onesided=True, boundary=True,
        )
        if len(rec) >= target_len:
            out[:, ch] = rec[:target_len].astype(np.float32)
        else:
            out[: len(rec), ch] = rec.astype(np.float32)
            out[len(rec) :, ch] = 0.0
    return out


# ---------------------------------------------------------------------------
# Manifest & Blind Mapping
# ---------------------------------------------------------------------------

def load_manifest() -> dict[str, Any]:
    return json.loads((BENCH_ROOT / "manifest.json").read_text())


def get_clip_info(manifest: dict[str, Any], clip_id: str) -> dict[str, Any]:
    for c in manifest["clips"]:
        if c["clip_id"] == clip_id:
            return c
    raise KeyError(f"Clip '{clip_id}' not found in manifest")


def build_blind_map(
    round_id: str,
    title: str,
    clip_ids: list[str],
    instruments: list[str],
    candidates: list[dict[str, Any]],
    seed: int = 125,
) -> dict[str, Any]:
    """Build deterministic-seed per-clip randomized option slot mapping."""
    rng = random.Random(seed)
    cand_ids = [c["id"] for c in candidates]
    by_clip: dict[str, dict[str, str]] = {}
    for cid in clip_ids:
        shuffled = list(cand_ids)
        rng.shuffle(shuffled)
        by_clip[cid] = {f"opt_{i + 1}": real_id for i, real_id in enumerate(shuffled)}
    return {
        "round_id": round_id,
        "title": title,
        "seed": seed,
        "instruments": instruments,
        "clips": clip_ids,
        "option_slots": [f"opt_{i + 1}" for i in range(len(candidates))],
        "candidates": candidates,
        "per_clip_slot_to_candidate": by_clip,
    }


# ---------------------------------------------------------------------------
# Subcommand: stage1-vocals (Round 1)
# ---------------------------------------------------------------------------

def cmd_stage1_vocals(args: argparse.Namespace) -> int:
    manifest = load_manifest()
    clip_ids = args.clips or STAGE1_DEFAULT_CLIPS
    overlap = args.overlap
    round_id = "stage1_vocals"
    round_dir = RENDERS_DIR / round_id
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    SHOOTOUT_ROOT.mkdir(parents=True, exist_ok=True)

    model_keys = list(VOCAL_CHECKPOINTS.keys())
    print(f"=== Round 1: Stage 1 Vocal Mini-Bakeoff ({len(clip_ids)} clips x {len(model_keys)} models, overlap={overlap}) ===", flush=True)

    # First pass: run / cache all 6 vocal models on each clip
    model_telemetry: dict[str, dict[str, Any]] = {}
    work_full_by_clip: dict[str, tuple[np.ndarray, float, dict[str, Any]]] = {}
    voc_cache: dict[str, dict[str, np.ndarray]] = {}

    for clip_id in clip_ids:
        cinfo = get_clip_info(manifest, clip_id)
        clip_path = Path(cinfo["input_path"])
        work_full, pre_scale = load_clip_with_prescale(clip_path)
        work_full_by_clip[clip_id] = (work_full, pre_scale, cinfo)
        voc_cache[clip_id] = {}
        model_telemetry[clip_id] = {}
        print(f"\n--- Clip: {clip_id} ({cinfo['title']}, {cinfo['duration_s']:.1f}s, pre_scale={dbfs(pre_scale):.2f} dB) ---", flush=True)
        for mkey in model_keys:
            voc_arr, meta = run_asep_vocal_cached(
                clip_id=clip_id,
                input_key="full_prescaled",
                model_key=mkey,
                work_full=work_full,
                overlap=overlap,
                force=args.force,
            )
            voc_cache[clip_id][mkey] = voc_arr
            model_telemetry[clip_id][mkey] = meta

    # Second pass: blend & render the 8 candidates with unified DSP floor
    results: dict[str, dict[str, Any]] = {}
    all_gates_ok = True
    print("\n=== Rendering 8 Stage-1 candidates with unified DSP floor (PCM_24) ===", flush=True)
    for cand in STAGE1_CANDIDATES:
        cid_cand = cand["id"]
        results[cid_cand] = {
            "id": cid_cand,
            "label": cand["label"],
            "models": cand["models"],
            "tier": cand["tier"],
            "clips": {},
        }
        for clip_id in clip_ids:
            work_full, pre_scale, cinfo = work_full_by_clip[clip_id]
            dur_s = float(cinfo["duration_s"])
            voc_list = [voc_cache[clip_id][mk] for mk in cand["models"]]
            vocals_blend = voc_list[0] if len(voc_list) == 1 else avg_wave(*voc_list)
            no_vocals = (work_full - vocals_blend).astype(np.float32)

            out_dir = round_dir / clip_id / cid_cand
            mix_stats, gate_info = write_mixes_with_shared_gain(
                out_dir=out_dir,
                work_mixes={
                    "full": work_full,
                    "vocals": vocals_blend,
                    "no_vocals": no_vocals,
                },
                pre_scale=pre_scale,
                instruments=["vocals"],
            )

            total_elapsed = sum(model_telemetry[clip_id][mk]["elapsed_s"] for mk in cand["models"])
            peak_vram = max(model_telemetry[clip_id][mk]["peak_vram_reserved_gb"] for mk in cand["models"])
            proj_6min_min = total_elapsed * (360.0 / dur_s) / 60.0
            # Note: Stage 1 is only one stage of the full song, so report Stage 1 projected 6-min time.
            gate_info["elapsed_s"] = round(total_elapsed, 2)
            gate_info["peak_vram_gb"] = round(peak_vram, 3)
            gate_info["projected_6min_min"] = round(proj_6min_min, 2)
            gate_info["gate4_vram_ok"] = peak_vram < 11.5
            budget_min = 60.0 if overlap >= 4 else 3.0
            gate_info["gate5_runtime_ok"] = proj_6min_min <= budget_min

            passed_all = (
                gate_info["gate1_true_peak_ok"]
                and gate_info["gate2_complement_ok"]
                and gate_info["gate3_uniform_gain_ok"]
                and gate_info["gate4_vram_ok"]
                and gate_info["gate5_runtime_ok"]
            )
            gate_info["all_gates_ok"] = passed_all
            if not passed_all:
                all_gates_ok = False

            results[cid_cand]["clips"][clip_id] = {
                "mixes": mix_stats,
                "gates": gate_info,
            }

        # Print concise candidate summary
        c_rows = results[cid_cand]["clips"].values()
        g_ok = all(r["gates"]["all_gates_ok"] for r in c_rows)
        avg_voc_rms = sum(r["mixes"]["vocals"]["rms_dbfs"] for r in c_rows) / len(c_rows)
        max_tp = max(r["gates"]["max_true_peak_dbtp"] for r in c_rows)
        max_rec = max(r["gates"]["max_recon_err_dbfs"] for r in c_rows)
        avg_proj = sum(r["gates"]["projected_6min_min"] for r in c_rows) / len(c_rows)
        max_vram = max(r["gates"]["peak_vram_gb"] for r in c_rows)
        print(
            f"  {cid_cand:28s} | gates={'PASS' if g_ok else 'FAIL'} | "
            f"voc_rms={avg_voc_rms:6.2f} dB | max_tp={max_tp:6.2f} dBTP | "
            f"max_recon={max_rec:7.2f} dB | vram={max_vram:.2f} GB | s1_6m={avg_proj:.1f} min",
            flush=True,
        )

    # Compute vocal RMS delta vs baseline pair per clip
    for cid_cand, cdata in results.items():
        for clip_id, r in cdata["clips"].items():
            base_rms = results["s1_baseline_viperx_kim"]["clips"][clip_id]["mixes"]["vocals"]["rms_dbfs"]
            r["vocals_rms_delta_vs_baseline_db"] = round(r["mixes"]["vocals"]["rms_dbfs"] - base_rms, 2)

    blind_map = build_blind_map(
        round_id=round_id,
        title="Round 1 — Stage 1 Vocal Mini-Bakeoff",
        clip_ids=clip_ids,
        instruments=["vocals"],
        candidates=STAGE1_CANDIDATES,
        seed=1251,
    )
    metrics_doc = {
        "round_id": round_id,
        "title": "Round 1 — Stage 1 Vocal Mini-Bakeoff",
        "overlap": overlap,
        "clip_ids": clip_ids,
        "all_gates_ok": all_gates_ok,
        "model_telemetry": model_telemetry,
        "candidates": results,
    }
    (REPORTS_DIR / f"{round_id}_metrics.json").write_text(json.dumps(metrics_doc, indent=2) + "\n")
    (REPORTS_DIR / f"{round_id}_blind_map.json").write_text(json.dumps(blind_map, indent=2) + "\n")
    print(f"\nWrote {REPORTS_DIR / f'{round_id}_metrics.json'}", flush=True)
    print(f"Wrote {REPORTS_DIR / f'{round_id}_blind_map.json'}", flush=True)
    print(f"ALL HARD GATES: {'PASS' if all_gates_ok else 'FAIL'}", flush=True)
    return 0 if all_gates_ok else 1


# ---------------------------------------------------------------------------
# Scaffolded Subcommands for Rounds 2 & 3
# ---------------------------------------------------------------------------

def _measure_existing_mix_dir(
    out_dir: Path,
    instruments: list[str],
    sr: int = SAMPLE_RATE,
) -> tuple[dict[str, dict[str, Any]], dict[str, Any]]:
    """Read already-written FLAC mixes from disk and evaluate Hard Gates 1-3 + diagnostics."""
    mix_names = ["full"] + [x for inst in instruments for x in (inst, f"no_{inst}")]
    mix_stats: dict[str, dict[str, Any]] = {}
    written: dict[str, np.ndarray] = {}
    for name in mix_names:
        path = out_dir / f"{name}.flac"
        disk_arr, disk_sr = sf.read(str(path), dtype="float32", always_2d=True)
        assert disk_sr == sr, f"Unexpected SR {disk_sr} in {path}"
        written[name] = disk_arr
        tp = true_peak_4x(disk_arr)
        mix_stats[name] = {
            "path": str(path),
            "size_mb": round(path.stat().st_size / (1024 * 1024), 3),
            "rms_dbfs": round(rms_db(disk_arr), 2),
            "peak_dbfs": round(dbfs(peak_val(disk_arr)), 2),
            "true_peak_dbtp": round(dbfs(tp), 2),
            "clips": int(np.sum(np.abs(disk_arr) >= 0.999999)),
            "band_rms_dbfs": band_rms_db(disk_arr, sr),
        }

    full_d = written["full"]
    recon_err_dbfs: dict[str, float] = {}
    lags: dict[str, int] = {}
    for inst in instruments:
        reconstructed = written[inst] + written[f"no_{inst}"]
        recon_err_dbfs[inst] = round(rms_db(full_d - reconstructed), 2)
        lags[inst] = lag_samples(full_d, reconstructed)

    res4_stats: dict[str, Any] | None = None
    if all(k in written for k in ALL_INSTRUMENTS):
        res4 = full_d - (written["bass"] + written["guitar"] + written["vocals"] + written["drums"])
        res4_rms = rms_db(res4)
        res4_stats = {
            "rms_dbfs": round(res4_rms, 2),
            "rel_db": round(res4_rms - rms_db(full_d), 2),
            "band_rms_dbfs": band_rms_db(res4, sr),
        }

    max_tp_dbtp = max(v["true_peak_dbtp"] for v in mix_stats.values())
    total_clips = sum(v["clips"] for v in mix_stats.values())
    max_recon = max(recon_err_dbfs.values()) if recon_err_dbfs else -120.0
    max_abs_lag = max((abs(v) for v in lags.values()), default=0)

    # For ref0_raw, check if any file was silently clamped (recon_err worse than -90 dBFS).
    gain_uniform_ok = max_recon < -90.0
    gate_info = {
        "pre_scale_db": 0.0,
        "global_tp_before_dbtp": round(max_tp_dbtp, 2),
        "shared_gain_db": 0.0,
        "per_file_gain_mismatch_db": 0.0 if gain_uniform_ok else None,
        "max_true_peak_dbtp": round(max_tp_dbtp, 2),
        "total_clips": total_clips,
        "recon_err_dbfs": recon_err_dbfs,
        "max_recon_err_dbfs": round(max_recon, 2),
        "lags": lags,
        "max_abs_lag": max_abs_lag,
        "res4": res4_stats,
        "gate1_true_peak_ok": max_tp_dbtp <= -1.0 and total_clips == 0,
        "gate2_complement_ok": max_recon < -90.0 and max_abs_lag == 0,
        "gate3_uniform_gain_ok": gain_uniform_ok,
    }
    return mix_stats, gate_info


def _median(vals: list[float]) -> float:
    s = sorted(vals)
    n = len(s)
    if n == 0:
        return 0.0
    mid = n // 2
    if n % 2 == 1:
        return float(s[mid])
    return float((s[mid - 1] + s[mid]) * 0.5)


def _finalize_round_gates(
    candidates_meta: list[dict[str, Any]],
    results: dict[str, dict[str, Any]],
    budget_min: float,
) -> bool:
    """Evaluate Gate 4 (VRAM) per clip and Gate 5 (runtime) on median 6-min projection."""
    all_non_raw_ok = True
    for cand in candidates_meta:
        cid = cand["id"]
        is_raw = bool(cand.get("is_raw_control", False))
        c_clips = results[cid]["clips"]
        projs = [r["gates"]["projected_6min_min"] for r in c_clips.values()]
        med_6min = round(_median(projs), 2)
        results[cid]["median_projected_6min_min"] = med_6min
        gate5_ok = (True if is_raw else (med_6min <= budget_min))
        for r in c_clips.values():
            g = r["gates"]
            g["gate4_vram_ok"] = g["peak_vram_gb"] < 11.5
            g["gate5_runtime_ok"] = gate5_ok
            g["all_gates_ok"] = (
                g["gate1_true_peak_ok"]
                and g["gate2_complement_ok"]
                and g["gate3_uniform_gain_ok"]
                and g["gate4_vram_ok"]
                and g["gate5_runtime_ok"]
            )
            if not is_raw and not g["all_gates_ok"]:
                all_non_raw_ok = False
        max_tp = max(r["gates"]["max_true_peak_dbtp"] for r in c_clips.values())
        max_rec = max(r["gates"]["max_recon_err_dbfs"] for r in c_clips.values())
        max_vram = max(r["gates"]["peak_vram_gb"] for r in c_clips.values())
        res4_vals = [r["gates"]["res4"]["rel_db"] for r in c_clips.values() if r["gates"].get("res4")]
        avg_res4 = round(sum(res4_vals) / len(res4_vals), 2) if res4_vals else None
        g_ok = all(r["gates"]["all_gates_ok"] for r in c_clips.values())
        tag = "RAW" if is_raw else ("PASS" if g_ok else "FAIL")
        res4_str = f"{avg_res4:6.2f} dB" if avg_res4 is not None else "   n/a  "
        print(
            f"  {cid:24s} | {tag:4s} | max_tp={max_tp:6.2f} dBTP | "
            f"max_recon={max_rec:7.2f} dB | avg_res4={res4_str} | "
            f"vram={max_vram:5.2f} GB | med_6m={med_6min:5.2f} min",
            flush=True,
        )
    return all_non_raw_ok


def cmd_pass1_pipelines(args: argparse.Namespace) -> int:
    """Round 2: Baseline A, Candidates B/C/D, Fast-0/1/2, Mega-53 & SCFormer spot-checks."""
    manifest = load_manifest()
    clip_ids = args.clips or PASS1_DEFAULT_CLIPS
    s1_sota_models = list(args.s1_sota_models)
    s1_fast_model = str(args.s1_fast_model)
    force = bool(args.force)

    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    SHOOTOUT_ROOT.mkdir(parents=True, exist_ok=True)
    sota_dir = RENDERS_DIR / "pass1_sota"
    fast_dir = RENDERS_DIR / "pass1_fast"

    print(
        f"=== Round 2: Pass 1 Topologies ({len(clip_ids)} clips) | "
        f"S1_SOTA={s1_sota_models} | S1_FAST={s1_fast_model} ===",
        flush=True,
    )

    sota_results: dict[str, dict[str, Any]] = {
        c["id"]: {**c, "clips": {}} for c in PASS1_SOTA_CANDIDATES
    }
    fast_results: dict[str, dict[str, Any]] = {
        c["id"]: {**c, "clips": {}} for c in PASS1_FAST_CANDIDATES
    }
    mega53_spot: dict[str, Any] = {}
    scformer_spot: dict[str, Any] = {}

    for idx, clip_id in enumerate(clip_ids, start=1):
        cinfo = get_clip_info(manifest, clip_id)
        dur_s = float(cinfo["duration_s"])
        clip_path = Path(cinfo["input_path"])
        work_full, pre_scale = load_clip_with_prescale(clip_path)
        print(
            f"\n==================== [{idx}/{len(clip_ids)}] {clip_id} "
            f"({cinfo['title']}, {dur_s:.1f}s, pre_scale={dbfs(pre_scale):.2f} dB) ====================",
            flush=True,
        )

        # ---- Ref 0 (raw untouched baseline FLACs) ----
        ref0_src = BENCH_ROOT / "baselines" / "current_sota" / clip_id
        ref0_dst = sota_dir / clip_id / "ref0_raw"
        ref0_dst.mkdir(parents=True, exist_ok=True)
        for name in ["full"] + [x for inst in ALL_INSTRUMENTS for x in (inst, f"no_{inst}")]:
            src_f = ref0_src / f"{name}.flac"
            dst_f = ref0_dst / f"{name}.flac"
            if force or not dst_f.is_file():
                shutil.copy2(src_f, dst_f)
        ref0_mixes, ref0_gates = _measure_existing_mix_dir(ref0_dst, ALL_INSTRUMENTS)
        ref0_gates["elapsed_s"] = float((cinfo.get("render_telemetry") or {}).get("elapsed_s") or 0.0)
        ref0_gates["peak_vram_gb"] = 0.0
        ref0_gates["projected_6min_min"] = round(ref0_gates["elapsed_s"] * (360.0 / dur_s) / 60.0, 2)
        sota_results["ref0_raw"]["clips"][clip_id] = {"mixes": ref0_mixes, "gates": ref0_gates}

        # ---- Baseline A (Current Phase 2 + Unified DSP floor) ----
        print("  -- Baseline A (current Phase 2 + DSP floor) --", flush=True)
        v_vx, m_vx = run_asep_vocal_cached(clip_id, "full_prescaled", "viperx_1297", work_full, overlap=4, force=force)
        v_km, m_km = run_asep_vocal_cached(clip_id, "full_prescaled", "kim_ft2", work_full, overlap=4, force=force)
        voc_a = avg_wave(v_vx, v_km)
        nv_a = (work_full - voc_a).astype(np.float32)

        sub_a, m_sub_a = run_msst_cached(clip_id, "nv_phase2", "sub_roformer_4stem", nv_a, ["bass", "drums"], overlap=4, force=force)
        bs4_a, m_bs4_a = run_msst_cached(clip_id, "nv_phase2", "bs_roformer_4stem", nv_a, ["bass", "drums"], overlap=4, force=force)
        bass_a = smooth_softmax_stft(sub_a["bass"], bs4_a["bass"], power=3.0, n_fft=4096, hop=1024, sigma=(1.0, 1.5))
        drums_a = avg_wave(sub_a["drums"], bs4_a["drums"])

        harm_a = (nv_a - bass_a - drums_a).astype(np.float32)
        sw_a, m_sw_a = run_msst_cached(clip_id, "harm_phase2", "bs_roformer_sw", harm_a, ["guitar"], overlap=4, force=force)
        bec_a, m_bec_a = run_msst_cached(clip_id, "harm_phase2", "becruily_guitar", harm_a, ["guitar"], overlap=4, force=force)
        gtr_a = avg_wave(sw_a["guitar"], bec_a["guitar"])

        mix_a, gates_a = write_mixes_with_shared_gain(
            sota_dir / clip_id / "baseline_a",
            {
                "full": work_full,
                "bass": bass_a, "no_bass": (work_full - bass_a).astype(np.float32),
                "guitar": gtr_a, "no_guitar": (work_full - gtr_a).astype(np.float32),
                "vocals": voc_a, "no_vocals": nv_a,
                "drums": drums_a, "no_drums": (work_full - drums_a).astype(np.float32),
            },
            pre_scale, ALL_INSTRUMENTS,
        )
        metas_a = [m_vx, m_km, m_sub_a, m_bs4_a, m_sw_a, m_bec_a]
        el_a = round(sum(m["elapsed_s"] for m in metas_a), 2)
        gates_a["elapsed_s"] = el_a
        gates_a["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas_a), 3)
        gates_a["projected_6min_min"] = round(el_a * (360.0 / dur_s) / 60.0, 2)
        sota_results["baseline_a"]["clips"][clip_id] = {"mixes": mix_a, "gates": gates_a}
        del v_vx, v_km, voc_a, sub_a, bs4_a, bass_a, drums_a, harm_a, sw_a, bec_a, gtr_a, nv_a
        gc.collect()

        # ---- Stage 1 Winner (shared by B, C, D) ----
        s1_vocs = []
        s1_metas = []
        for mk in s1_sota_models:
            v_arr, v_meta = run_asep_vocal_cached(clip_id, "full_prescaled", mk, work_full, overlap=4, force=force)
            s1_vocs.append(v_arr)
            s1_metas.append(v_meta)
        voc_s1 = s1_vocs[0] if len(s1_vocs) == 1 else avg_wave(*s1_vocs)
        nv_s1 = (work_full - voc_s1).astype(np.float32)
        del s1_vocs
        gc.collect()

        # ---- Candidate B: Single-Stage Vocal-Scrub (3-model avg_wave) ----
        print("  -- Candidate B (Single-Stage Vocal-Scrub) --", flush=True)
        sub_b, m_sub_b = run_msst_cached(clip_id, "nv_s1", "sub_roformer_4stem", nv_s1, ["bass", "drums"], overlap=4, force=force)
        scn_b, m_scn_b = run_msst_cached(clip_id, "nv_s1", "scnet_xl_ihf", nv_s1, ["bass", "drums"], overlap=4, force=force)
        sw_b, m_sw_b = run_msst_cached(clip_id, "nv_s1", "bs_roformer_sw", nv_s1, ["bass", "drums", "guitar"], overlap=4, force=force)
        bec_b, m_bec_b = run_msst_cached(clip_id, "nv_s1", "becruily_guitar", nv_s1, ["guitar"], overlap=4, force=force)
        mega_b, m_mega_b = run_msst_cached(
            clip_id, "nv_s1", "mvsep_mega_53", nv_s1,
            ["guitar", "electric-guitar", "acoustic-guitar"], overlap=4, force=force,
        )

        # Mega-53 spot-check: parent guitar vs electric+acoustic
        eg_plus_ag = (mega_b["electric-guitar"] + mega_b["acoustic-guitar"]).astype(np.float32)
        mg = mega_b["guitar"]
        diff_rms = rms_db(mg - eg_plus_ag)
        corr = (
            float(np.corrcoef(mg.mean(axis=1), eg_plus_ag.mean(axis=1))[0, 1])
            if rms_db(mg) > -90.0 and rms_db(eg_plus_ag) > -90.0
            else 0.0
        )
        mega53_spot[clip_id] = {
            "guitar_rms_dbfs": round(rms_db(mg), 2),
            "electric_rms_dbfs": round(rms_db(mega_b["electric-guitar"]), 2),
            "acoustic_rms_dbfs": round(rms_db(mega_b["acoustic-guitar"]), 2),
            "elec_plus_acou_rms_dbfs": round(rms_db(eg_plus_ag), 2),
            "diff_rms_dbfs": round(diff_rms, 2),
            "corr_parent_vs_sum": round(corr, 4),
        }
        del eg_plus_ag

        bass_b = avg_wave(sub_b["bass"], scn_b["bass"], sw_b["bass"])
        drums_b = avg_wave(sub_b["drums"], scn_b["drums"], sw_b["drums"])
        gtr_b = avg_wave(sw_b["guitar"], bec_b["guitar"], mega_b["guitar"])

        mix_b, gates_b = write_mixes_with_shared_gain(
            sota_dir / clip_id / "cand_b_vocal_scrub",
            {
                "full": work_full,
                "bass": bass_b, "no_bass": (work_full - bass_b).astype(np.float32),
                "guitar": gtr_b, "no_guitar": (work_full - gtr_b).astype(np.float32),
                "vocals": voc_s1, "no_vocals": nv_s1,
                "drums": drums_b, "no_drums": (work_full - drums_b).astype(np.float32),
            },
            pre_scale, ALL_INSTRUMENTS,
        )
        metas_b = [*s1_metas, m_sub_b, m_scn_b, m_sw_b, m_bec_b, m_mega_b]
        el_b = round(sum(m["elapsed_s"] for m in metas_b), 2)
        gates_b["elapsed_s"] = el_b
        gates_b["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas_b), 3)
        gates_b["projected_6min_min"] = round(el_b * (360.0 / dur_s) / 60.0, 2)
        sota_results["cand_b_vocal_scrub"]["clips"][clip_id] = {"mixes": mix_b, "gates": gates_b}

        # ---- SCFormer Moises bass/drums spot-check (3 clips) ----
        if clip_id in SCFORMER_SPOT_CHECK_CLIPS:
            print("  -- Spot-check: scformer_moises on nv_s1 --", flush=True)
            scf_b, m_scf_b = run_msst_cached(clip_id, "nv_s1", "scformer_moises", nv_s1, ["bass", "drums"], overlap=4, force=force)
            scformer_spot[clip_id] = {
                "elapsed_s": m_scf_b["elapsed_s"],
                "peak_vram_gb": m_scf_b["peak_vram_reserved_gb"],
                "bass_rms_dbfs": round(rms_db(scf_b["bass"]), 2),
                "drums_rms_dbfs": round(rms_db(scf_b["drums"]), 2),
                "bass_bands_dbfs": band_rms_db(scf_b["bass"]),
                "sub_bass_bands_dbfs": band_rms_db(sub_b["bass"]),
                "scnet_bass_bands_dbfs": band_rms_db(scn_b["bass"]),
            }
            del scf_b

        del sub_b, scn_b, sw_b, bec_b, mega_b, gtr_b
        gc.collect()

        # ---- Candidate D: Upgraded 3-Stage Cascade (reuses S1 + B bass/drums) ----
        print("  -- Candidate D (Upgraded 3-Stage Cascade) --", flush=True)
        harm_d = (nv_s1 - bass_b - drums_b).astype(np.float32)
        sw_d, m_sw_d = run_msst_cached(clip_id, "harm_s1_b", "bs_roformer_sw", harm_d, ["guitar"], overlap=4, force=force)
        bec_d, m_bec_d = run_msst_cached(clip_id, "harm_s1_b", "becruily_guitar", harm_d, ["guitar"], overlap=4, force=force)
        mega_d, m_mega_d = run_msst_cached(
            clip_id, "harm_s1_b", "mvsep_mega_53", harm_d,
            ["guitar", "electric-guitar", "acoustic-guitar"], overlap=4, force=force,
        )
        gtr_d = avg_wave(sw_d["guitar"], bec_d["guitar"], mega_d["guitar"])
        mix_d, gates_d = write_mixes_with_shared_gain(
            sota_dir / clip_id / "cand_d_3stage_cascade",
            {
                "full": work_full,
                "bass": bass_b, "no_bass": (work_full - bass_b).astype(np.float32),
                "guitar": gtr_d, "no_guitar": (work_full - gtr_d).astype(np.float32),
                "vocals": voc_s1, "no_vocals": nv_s1,
                "drums": drums_b, "no_drums": (work_full - drums_b).astype(np.float32),
            },
            pre_scale, ALL_INSTRUMENTS,
        )
        # In 3-stage cascade, sw runs twice (bass/drums in Stage 2, guitar in Stage 3).
        metas_d = [*s1_metas, m_sub_b, m_scn_b, m_sw_b, m_sw_d, m_bec_d, m_mega_d]
        el_d = round(sum(m["elapsed_s"] for m in metas_d), 2)
        gates_d["elapsed_s"] = el_d
        gates_d["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas_d), 3)
        gates_d["projected_6min_min"] = round(el_d * (360.0 / dur_s) / 60.0, 2)
        sota_results["cand_d_3stage_cascade"]["clips"][clip_id] = {"mixes": mix_d, "gates": gates_d}
        del harm_d, sw_d, bec_d, mega_d, gtr_d, bass_b, drums_b
        gc.collect()

        # ---- Candidate C: Direct Full-Mix (Zero Cascade Propagation) ----
        print("  -- Candidate C (Direct Full-Mix) --", flush=True)
        sub_c, m_sub_c = run_msst_cached(clip_id, "full_prescaled", "sub_roformer_4stem", work_full, ["bass", "drums"], overlap=4, force=force)
        scn_c, m_scn_c = run_msst_cached(clip_id, "full_prescaled", "scnet_xl_ihf", work_full, ["bass", "drums"], overlap=4, force=force)
        sw_c, m_sw_c = run_msst_cached(clip_id, "full_prescaled", "bs_roformer_sw", work_full, ["bass", "drums", "guitar"], overlap=4, force=force)
        bec_c, m_bec_c = run_msst_cached(clip_id, "full_prescaled", "becruily_guitar", work_full, ["guitar"], overlap=4, force=force)
        mega_c, m_mega_c = run_msst_cached(
            clip_id, "full_prescaled", "mvsep_mega_53", work_full,
            ["guitar", "electric-guitar", "acoustic-guitar"], overlap=4, force=force,
        )
        bass_c = avg_wave(sub_c["bass"], scn_c["bass"], sw_c["bass"])
        drums_c = avg_wave(sub_c["drums"], scn_c["drums"], sw_c["drums"])
        gtr_c = avg_wave(sw_c["guitar"], bec_c["guitar"], mega_c["guitar"])
        mix_c, gates_c = write_mixes_with_shared_gain(
            sota_dir / clip_id / "cand_c_direct_full",
            {
                "full": work_full,
                "bass": bass_c, "no_bass": (work_full - bass_c).astype(np.float32),
                "guitar": gtr_c, "no_guitar": (work_full - gtr_c).astype(np.float32),
                "vocals": voc_s1, "no_vocals": nv_s1,
                "drums": drums_c, "no_drums": (work_full - drums_c).astype(np.float32),
            },
            pre_scale, ALL_INSTRUMENTS,
        )
        metas_c = [*s1_metas, m_sub_c, m_scn_c, m_sw_c, m_bec_c, m_mega_c]
        el_c = round(sum(m["elapsed_s"] for m in metas_c), 2)
        gates_c["elapsed_s"] = el_c
        gates_c["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas_c), 3)
        gates_c["projected_6min_min"] = round(el_c * (360.0 / dur_s) / 60.0, 2)
        sota_results["cand_c_direct_full"]["clips"][clip_id] = {"mixes": mix_c, "gates": gates_c}
        del sub_c, scn_c, sw_c, bec_c, mega_c, bass_c, drums_c, gtr_c, voc_s1, nv_s1
        gc.collect()

        # ---- Fast-0 (Current Fast ov=2 + DSP floor) ----
        print("  -- Fast-0 (Viperx -> SubRoformer -> SW, ov=2) --", flush=True)
        vf0, mf0_v = run_asep_vocal_cached(clip_id, "full_prescaled", "viperx_1297", work_full, overlap=2, force=force)
        nv_f0 = (work_full - vf0).astype(np.float32)
        sub_f0, mf0_s = run_msst_cached(clip_id, "nv_fast0", "sub_roformer_4stem", nv_f0, ["bass", "drums"], overlap=2, force=force)
        harm_f0 = (nv_f0 - sub_f0["bass"] - sub_f0["drums"]).astype(np.float32)
        sw_f0, mf0_g = run_msst_cached(clip_id, "harm_fast0", "bs_roformer_sw", harm_f0, ["guitar"], overlap=2, force=force)
        mix_f0, gates_f0 = write_mixes_with_shared_gain(
            fast_dir / clip_id / "fast0_current_dsp",
            {
                "full": work_full,
                "bass": sub_f0["bass"], "no_bass": (work_full - sub_f0["bass"]).astype(np.float32),
                "guitar": sw_f0["guitar"], "no_guitar": (work_full - sw_f0["guitar"]).astype(np.float32),
                "vocals": vf0, "no_vocals": nv_f0,
                "drums": sub_f0["drums"], "no_drums": (work_full - sub_f0["drums"]).astype(np.float32),
            },
            pre_scale, ALL_INSTRUMENTS,
        )
        metas_f0 = [mf0_v, mf0_s, mf0_g]
        el_f0 = round(sum(m["elapsed_s"] for m in metas_f0), 2)
        gates_f0["elapsed_s"] = el_f0
        gates_f0["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas_f0), 3)
        gates_f0["projected_6min_min"] = round(el_f0 * (360.0 / dur_s) / 60.0, 2)
        fast_results["fast0_current_dsp"]["clips"][clip_id] = {"mixes": mix_f0, "gates": gates_f0}
        del vf0, nv_f0, sub_f0, harm_f0, sw_f0
        gc.collect()

        # ---- Fast-1 (2-Model Vocal-Scrub: S1_FAST -> SW, ov=2) ----
        print(f"  -- Fast-1 ({s1_fast_model} -> SW, ov=2) --", flush=True)
        vf1, mf1_v = run_asep_vocal_cached(clip_id, "full_prescaled", s1_fast_model, work_full, overlap=2, force=force)
        nv_f1 = (work_full - vf1).astype(np.float32)
        sw_f1, mf1_s = run_msst_cached(clip_id, "nv_fast1", "bs_roformer_sw", nv_f1, ["bass", "drums", "guitar"], overlap=2, force=force)
        mix_f1, gates_f1 = write_mixes_with_shared_gain(
            fast_dir / clip_id / "fast1_vocal_scrub",
            {
                "full": work_full,
                "bass": sw_f1["bass"], "no_bass": (work_full - sw_f1["bass"]).astype(np.float32),
                "guitar": sw_f1["guitar"], "no_guitar": (work_full - sw_f1["guitar"]).astype(np.float32),
                "vocals": vf1, "no_vocals": nv_f1,
                "drums": sw_f1["drums"], "no_drums": (work_full - sw_f1["drums"]).astype(np.float32),
            },
            pre_scale, ALL_INSTRUMENTS,
        )
        metas_f1 = [mf1_v, mf1_s]
        el_f1 = round(sum(m["elapsed_s"] for m in metas_f1), 2)
        gates_f1["elapsed_s"] = el_f1
        gates_f1["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas_f1), 3)
        gates_f1["projected_6min_min"] = round(el_f1 * (360.0 / dur_s) / 60.0, 2)
        fast_results["fast1_vocal_scrub"]["clips"][clip_id] = {"mixes": mix_f1, "gates": gates_f1}
        del vf1, nv_f1, sw_f1
        gc.collect()

        # ---- Fast-2 (1-Model Direct Full-Mix: SW only, ov=2) ----
        print("  -- Fast-2 (SW direct full-mix, ov=2) --", flush=True)
        sw_f2, mf2 = run_msst_cached(clip_id, "full_prescaled", "bs_roformer_sw", work_full, ["vocals", "bass", "drums", "guitar"], overlap=2, force=force)
        mix_f2, gates_f2 = write_mixes_with_shared_gain(
            fast_dir / clip_id / "fast2_direct_sw",
            {
                "full": work_full,
                "bass": sw_f2["bass"], "no_bass": (work_full - sw_f2["bass"]).astype(np.float32),
                "guitar": sw_f2["guitar"], "no_guitar": (work_full - sw_f2["guitar"]).astype(np.float32),
                "vocals": sw_f2["vocals"], "no_vocals": (work_full - sw_f2["vocals"]).astype(np.float32),
                "drums": sw_f2["drums"], "no_drums": (work_full - sw_f2["drums"]).astype(np.float32),
            },
            pre_scale, ALL_INSTRUMENTS,
        )
        el_f2 = round(mf2["elapsed_s"], 2)
        gates_f2["elapsed_s"] = el_f2
        gates_f2["peak_vram_gb"] = round(mf2["peak_vram_reserved_gb"], 3)
        gates_f2["projected_6min_min"] = round(el_f2 * (360.0 / dur_s) / 60.0, 2)
        fast_results["fast2_direct_sw"]["clips"][clip_id] = {"mixes": mix_f2, "gates": gates_f2}
        del sw_f2, work_full
        gc.collect()

    print("\n=== PASS 1 SOTA SUMMARY (Hard Gates 1-5 on non-raw candidates) ===", flush=True)
    sota_ok = _finalize_round_gates(PASS1_SOTA_CANDIDATES, sota_results, budget_min=60.0)
    print("\n=== PASS 1 FAST SUMMARY (Hard Gates 1-5, budget <= 3.0 min median) ===", flush=True)
    fast_ok = _finalize_round_gates(PASS1_FAST_CANDIDATES, fast_results, budget_min=3.0)

    sota_blind = build_blind_map(
        round_id="pass1_sota",
        title="Round 2A — Pass 1 SOTA Topologies (4 Instruments)",
        clip_ids=clip_ids,
        instruments=ALL_INSTRUMENTS,
        candidates=PASS1_SOTA_CANDIDATES,
        seed=1252,
    )
    fast_blind = build_blind_map(
        round_id="pass1_fast",
        title="Round 2B — Pass 1 Fast Modes (4 Instruments)",
        clip_ids=clip_ids,
        instruments=ALL_INSTRUMENTS,
        candidates=PASS1_FAST_CANDIDATES,
        seed=1253,
    )
    sota_metrics = {
        "round_id": "pass1_sota",
        "title": "Round 2A — Pass 1 SOTA Topologies (4 Instruments)",
        "s1_sota_models": s1_sota_models,
        "clip_ids": clip_ids,
        "all_non_raw_gates_ok": sota_ok,
        "spot_checks": {
            "mvsep_mega_53_guitar_vs_sum": mega53_spot,
            "scformer_moises_vs_sub_scnet": scformer_spot,
        },
        "candidates": sota_results,
    }
    fast_metrics = {
        "round_id": "pass1_fast",
        "title": "Round 2B — Pass 1 Fast Modes (4 Instruments)",
        "s1_fast_model": s1_fast_model,
        "clip_ids": clip_ids,
        "all_non_raw_gates_ok": fast_ok,
        "candidates": fast_results,
    }
    (REPORTS_DIR / "pass1_sota_metrics.json").write_text(json.dumps(sota_metrics, indent=2) + "\n")
    (REPORTS_DIR / "pass1_sota_blind_map.json").write_text(json.dumps(sota_blind, indent=2) + "\n")
    (REPORTS_DIR / "pass1_fast_metrics.json").write_text(json.dumps(fast_metrics, indent=2) + "\n")
    (REPORTS_DIR / "pass1_fast_blind_map.json").write_text(json.dumps(fast_blind, indent=2) + "\n")
    print(f"\nWrote pass1_sota & pass1_fast reports under {REPORTS_DIR}", flush=True)
    print(f"SOTA NON-RAW GATES: {'PASS' if sota_ok else 'FAIL'} | FAST GATES: {'PASS' if fast_ok else 'FAIL'}", flush=True)
    return 0 if (sota_ok and fast_ok) else 1


ROUND3A_DEFAULT_CLIPS = [
    "pneuma__loud_climax",
    "forty-six-and-2__loud_climax",
    "periphery-marigold__loud",
    "daft-punk-get-lucky__loud",
]

ROUND3B_DEFAULT_CLIPS = [
    "pneuma__loud_climax",
    "periphery-marigold__loud",
]

ROUND3_INSTRUMENTS = ["bass", "guitar", "drums"]

ROUND3A_CANDIDATES: list[dict[str, Any]] = [
    {
        "id": "blend_sub_bs4_softmax",
        "label": "Sub+BS4 softmax(+3) bass | Sub+BS4 avg drums | 3-model avg guitar",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "blend_3m_avg",
        "label": "Sub+SCNet+SW avg bass & drums | 3-model avg guitar",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "blend_3m_softmax_med",
        "label": "Sub+SCNet+SW softmax(+3) bass | mag-median drums & guitar",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "blend_xover150_med",
        "label": "150 Hz FIR bass (Sub+SW < 150, SCNet+SW > 150) | med drums | 2m avg gtr",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "blend_sub_bs4_sw_softmax",
        "label": "Sub+BS4+SW softmax(+3) bass (no SCNet) | avg drums | mag-median gtr",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "blend_asym_probe",
        "label": "Asymmetric probe: soft-min(-3) Iso vs Full - soft-max(+3) No",
        "tier": "sota",
        "is_raw_control": True,
        "is_asymmetric_probe": True,
    },
]

ROUND3B_CANDIDATES: list[dict[str, Any]] = [
    {
        "id": "boost0_base_ov4",
        "label": "Base: overlap=4, no TTA, bigshifts=1, sub=bf16",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "boost1_ov8",
        "label": "Booster: overlap=8 (all Stage 2 & 3 models)",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "boost2_tta",
        "label": "Booster: use_tta=True (3x L/R + polarity)",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "boost3_bigshifts2",
        "label": "Booster: bigshifts=2 (2x cyclic shift)",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "boost4_sub_fp16",
        "label": "Precision: sub_roformer_4stem float16",
        "tier": "sota",
        "is_raw_control": False,
    },
    {
        "id": "boost5_sub_fp32",
        "label": "Precision: sub_roformer_4stem float32 (no AMP)",
        "tier": "sota",
        "is_raw_control": False,
    },
]


def _load_s1_voc_pair(clip_id: str, work_full: np.ndarray, force: bool = False) -> tuple[np.ndarray, np.ndarray, list[dict[str, Any]]]:
    v1, m1 = run_asep_vocal_cached(clip_id, "full_prescaled", "gabox", work_full, overlap=4, force=force)
    v2, m2 = run_asep_vocal_cached(clip_id, "full_prescaled", "big_beta6x", work_full, overlap=4, force=force)
    voc = avg_wave(v1, v2)
    nv = (work_full - voc).astype(np.float32)
    return voc, nv, [m1, m2]


def cmd_blend_sweep(args: argparse.Namespace) -> int:
    """Round 3A: Cached-stem blend sweep on winning 3-Stage Cascade + 1 asymmetric probe."""
    manifest = load_manifest()
    clip_ids = args.clips or ROUND3A_DEFAULT_CLIPS
    round_id = "round3a_blends"
    out_root = RENDERS_DIR / round_id
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    SHOOTOUT_ROOT.mkdir(parents=True, exist_ok=True)

    print(f"=== Round 3A: Cached-Stem Blend Sweep ({len(clip_ids)} clips, 6 candidates) ===", flush=True)
    results: dict[str, dict[str, Any]] = {c["id"]: {**c, "clips": {}} for c in ROUND3A_CANDIDATES}

    for idx, clip_id in enumerate(clip_ids, start=1):
        cinfo = get_clip_info(manifest, clip_id)
        dur_s = float(cinfo["duration_s"])
        work_full, pre_scale = load_clip_with_prescale(Path(cinfo["input_path"]))
        print(f"\n--- [{idx}/{len(clip_ids)}] {clip_id} ({cinfo['title']}, {dur_s:.1f}s) ---", flush=True)

        _, nv_s1, s1_metas = _load_s1_voc_pair(clip_id, work_full, force=False)
        sub, m_sub = run_msst_cached(clip_id, "nv_s1", "sub_roformer_4stem", nv_s1, ["bass", "drums"], overlap=4)
        bs4, m_bs4 = run_msst_cached(clip_id, "nv_s1", "bs_roformer_4stem", nv_s1, ["bass", "drums"], overlap=4)
        scn, m_scn = run_msst_cached(clip_id, "nv_s1", "scnet_xl_ihf", nv_s1, ["bass", "drums"], overlap=4)
        sw_s2, m_sw_s2 = run_msst_cached(clip_id, "nv_s1", "bs_roformer_sw", nv_s1, ["bass", "drums", "guitar"], overlap=4)

        # Stage 3 stems cached from Candidate D (harm_s1_b)
        bass_b = avg_wave(sub["bass"], scn["bass"], sw_s2["bass"])
        drums_b = avg_wave(sub["drums"], scn["drums"], sw_s2["drums"])
        harm_d = (nv_s1 - bass_b - drums_b).astype(np.float32)
        sw_g, m_sw_g = run_msst_cached(clip_id, "harm_s1_b", "bs_roformer_sw", harm_d, ["guitar"], overlap=4)
        bec_g, m_bec_g = run_msst_cached(clip_id, "harm_s1_b", "becruily_guitar", harm_d, ["guitar"], overlap=4)
        mega_g, m_mega_g = run_msst_cached(
            clip_id, "harm_s1_b", "mvsep_mega_53", harm_d,
            ["guitar", "electric-guitar", "acoustic-guitar"], overlap=4,
        )

        b_sub, b_bs4, b_scn, b_sw = sub["bass"], bs4["bass"], scn["bass"], sw_s2["bass"]
        d_sub, d_bs4, d_scn, d_sw = sub["drums"], bs4["drums"], scn["drums"], sw_s2["drums"]
        g_sw, g_bec, g_mega = sw_g["guitar"], bec_g["guitar"], mega_g["guitar"]

        g_avg3 = avg_wave(g_sw, g_bec, g_mega)
        g_avg2 = avg_wave(g_sw, g_bec)
        g_med3 = median_fft_magnitude(g_sw, g_bec, g_mega)

        d_avg_sb = avg_wave(d_sub, d_bs4)
        d_avg_3sc = avg_wave(d_sub, d_scn, d_sw)
        d_avg_3bs = avg_wave(d_sub, d_bs4, d_sw)
        d_med_3sc = median_fft_magnitude(d_sub, d_scn, d_sw)
        d_med_3bs = median_fft_magnitude(d_sub, d_bs4, d_sw)

        b_sm_sb = smooth_softmax_stft_n([b_sub, b_bs4], power=3.0)
        b_avg_3sc = bass_b
        b_sm_3sc = smooth_softmax_stft_n([b_sub, b_scn, b_sw], power=3.0)
        b_xover = linear_phase_bass_crossover(avg_wave(b_sub, b_sw), avg_wave(b_scn, b_sw), cutoff_hz=150.0)
        b_sm_3bs = smooth_softmax_stft_n([b_sub, b_bs4, b_sw], power=3.0)

        # Asymmetric probe (soft-min Isolated vs Full - soft-max No)
        b_min_3bs = smooth_softmax_stft_n([b_sub, b_bs4, b_sw], power=-3.0)
        d_min_3bs = smooth_softmax_stft_n([d_sub, d_bs4, d_sw], power=-3.0)
        d_max_3bs = smooth_softmax_stft_n([d_sub, d_bs4, d_sw], power=3.0)
        g_min_3 = smooth_softmax_stft_n([g_sw, g_bec, g_mega], power=-3.0)
        g_max_3 = smooth_softmax_stft_n([g_sw, g_bec, g_mega], power=3.0)

        specs = [
            ("blend_sub_bs4_softmax", b_sm_sb, None, d_avg_sb, None, g_avg3, None, [*s1_metas, m_sub, m_bs4, m_sw_g, m_bec_g, m_mega_g]),
            ("blend_3m_avg", b_avg_3sc, None, d_avg_3sc, None, g_avg3, None, [*s1_metas, m_sub, m_scn, m_sw_s2, m_sw_g, m_bec_g, m_mega_g]),
            ("blend_3m_softmax_med", b_sm_3sc, None, d_med_3sc, None, g_med3, None, [*s1_metas, m_sub, m_scn, m_sw_s2, m_sw_g, m_bec_g, m_mega_g]),
            ("blend_xover150_med", b_xover, None, d_med_3bs, None, g_avg2, None, [*s1_metas, m_sub, m_bs4, m_scn, m_sw_s2, m_sw_g, m_bec_g]),
            ("blend_sub_bs4_sw_softmax", b_sm_3bs, None, d_avg_3bs, None, g_med3, None, [*s1_metas, m_sub, m_bs4, m_sw_s2, m_sw_g, m_bec_g, m_mega_g]),
            ("blend_asym_probe", b_min_3bs, (work_full - b_sm_3bs).astype(np.float32), d_min_3bs, (work_full - d_max_3bs).astype(np.float32), g_min_3, (work_full - g_max_3).astype(np.float32), [*s1_metas, m_sub, m_bs4, m_sw_s2, m_sw_g, m_bec_g, m_mega_g]),
        ]

        for cid, b_iso, b_no, d_iso, d_no, g_iso, g_no, metas in specs:
            work_mixes = {
                "full": work_full,
                "bass": b_iso,
                "no_bass": b_no if b_no is not None else (work_full - b_iso).astype(np.float32),
                "drums": d_iso,
                "no_drums": d_no if d_no is not None else (work_full - d_iso).astype(np.float32),
                "guitar": g_iso,
                "no_guitar": g_no if g_no is not None else (work_full - g_iso).astype(np.float32),
            }
            mix_stats, gates = write_mixes_with_shared_gain(
                out_root / clip_id / cid, work_mixes, pre_scale, ROUND3_INSTRUMENTS,
            )
            el = round(sum(m["elapsed_s"] for m in metas), 2)
            gates["elapsed_s"] = el
            gates["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas), 3)
            gates["projected_6min_min"] = round(el * (360.0 / dur_s) / 60.0, 2)
            results[cid]["clips"][clip_id] = {"mixes": mix_stats, "gates": gates}

    print("\n=== ROUND 3A BLEND SWEEP SUMMARY (non-asym Hard Gates 1-5) ===", flush=True)
    ok = _finalize_round_gates(ROUND3A_CANDIDATES, results, budget_min=60.0)

    print("\n=== BASS 2-6kHz (pick attack) & 6-20kHz (bleed/hiss) DIAGNOSTICS ===", flush=True)
    for cand in ROUND3A_CANDIDATES:
        cid = cand["id"]
        b26 = [results[cid]["clips"][c]["mixes"]["bass"]["band_rms_dbfs"]["2k-6kHz"] for c in clip_ids]
        b620 = [results[cid]["clips"][c]["mixes"]["bass"]["band_rms_dbfs"]["6k-20kHz"] for c in clip_ids]
        print(f"  {cid:26s} | 2k-6k={sum(b26)/len(b26):6.2f} dB {b26} | 6k-20k={sum(b620)/len(b620):6.2f} dB {b620}", flush=True)

    blind_map = build_blind_map(
        round_id=round_id,
        title="Round 3A — Blend Sweep & Asymmetric Probe (3-Stage)",
        clip_ids=clip_ids,
        instruments=ROUND3_INSTRUMENTS,
        candidates=ROUND3A_CANDIDATES,
        seed=1254,
    )
    metrics_doc = {
        "round_id": round_id,
        "title": "Round 3A — Blend Sweep & Asymmetric Probe (3-Stage)",
        "clip_ids": clip_ids,
        "all_non_raw_gates_ok": ok,
        "candidates": results,
    }
    (REPORTS_DIR / f"{round_id}_metrics.json").write_text(json.dumps(metrics_doc, indent=2) + "\n")
    (REPORTS_DIR / f"{round_id}_blind_map.json").write_text(json.dumps(blind_map, indent=2) + "\n")
    print(f"\nWrote {REPORTS_DIR / f'{round_id}_metrics.json'} | NON-ASYM GATES: {'PASS' if ok else 'FAIL'}", flush=True)
    return 0 if ok else 1


def cmd_pass2_boosters(args: argparse.Namespace) -> int:
    """Round 3B: Pass 2 inference booster & SubRoformer precision ablations."""
    manifest = load_manifest()
    clip_ids = args.clips or ROUND3B_DEFAULT_CLIPS
    round_id = "round3b_boosters"
    out_root = RENDERS_DIR / round_id
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    SHOOTOUT_ROOT.mkdir(parents=True, exist_ok=True)

    print(f"=== Round 3B: Pass 2 Inference Booster Ablations ({len(clip_ids)} clips, 6 variants) ===", flush=True)
    results: dict[str, dict[str, Any]] = {c["id"]: {**c, "clips": {}} for c in ROUND3B_CANDIDATES}
    dtype_report: dict[str, Any] = {}
    diff_report: dict[str, Any] = {}

    variant_cfgs = [
        ("boost0_base_ov4",   4, False, 1, None),
        ("boost1_ov8",        8, False, 1, None),
        ("boost2_tta",        4, True,  1, None),
        ("boost3_bigshifts2", 4, False, 2, None),
        ("boost4_sub_fp16",   4, False, 1, "float16"),
        ("boost5_sub_fp32",   4, False, 1, "float32"),
    ]

    for idx, clip_id in enumerate(clip_ids, start=1):
        cinfo = get_clip_info(manifest, clip_id)
        dur_s = float(cinfo["duration_s"])
        work_full, pre_scale = load_clip_with_prescale(Path(cinfo["input_path"]))
        print(f"\n==================== [{idx}/{len(clip_ids)}] {clip_id} ({cinfo['title']}, {dur_s:.1f}s) ====================", flush=True)

        _, nv_s1, s1_metas = _load_s1_voc_pair(clip_id, work_full, force=False)
        dtype_report[clip_id] = {}
        diff_report[clip_id] = {}
        base_stems: dict[str, np.ndarray] | None = None

        # Cache shared Stage 3 stems for precision-only sub_roformer ablations
        shared_s2_bs4: tuple[dict[str, np.ndarray], dict[str, Any]] | None = None

        for cid, ov, tta, bs, sub_amp in variant_cfgs:
            print(f"  -- {cid} (ov={ov}, tta={tta}, bs={bs}, sub_amp={sub_amp or 'bf16'}) --", flush=True)
            sub, m_sub = run_msst_cached(
                clip_id, "nv_s1", "sub_roformer_4stem", nv_s1, ["bass", "drums"],
                overlap=ov, amp_dtype=sub_amp, use_tta=tta, bigshifts=bs,
            )
            dtype_report[clip_id][cid] = {
                "requested_sub_amp": sub_amp or "bfloat16",
                "actual_use_amp": m_sub.get("actual_use_amp"),
                "actual_amp_dtype": m_sub.get("actual_amp_dtype"),
            }

            if sub_amp is not None and shared_s2_bs4 is not None:
                bs4, m_bs4 = shared_s2_bs4
            else:
                bs4, m_bs4 = run_msst_cached(
                    clip_id, "nv_s1", "bs_roformer_4stem", nv_s1, ["bass", "drums"],
                    overlap=ov, use_tta=tta, bigshifts=bs,
                )
                if cid == "boost0_base_ov4":
                    shared_s2_bs4 = (bs4, m_bs4)

            bass = smooth_softmax_stft_n([sub["bass"], bs4["bass"]], power=3.0)
            drums = avg_wave(sub["drums"], bs4["drums"])
            harm = (nv_s1 - bass - drums).astype(np.float32)

            if sub_amp is not None:
                harm_key = f"harm_r3b_{sub_amp}"
            else:
                harm_key = f"harm_r3b_ov{ov}_t{int(tta)}_b{bs}"

            # For fp16/fp32 sub_roformer tests, keep Stage 3 at base settings to isolate sub_roformer precision
            s3_ov = 4 if sub_amp is not None else ov
            s3_tta = False if sub_amp is not None else tta
            s3_bs = 1 if sub_amp is not None else bs

            sw_g, m_sw = run_msst_cached(clip_id, harm_key, "bs_roformer_sw", harm, ["guitar"], overlap=s3_ov, use_tta=s3_tta, bigshifts=s3_bs)
            bec_g, m_bec = run_msst_cached(clip_id, harm_key, "becruily_guitar", harm, ["guitar"], overlap=s3_ov, use_tta=s3_tta, bigshifts=s3_bs)
            mega_g, m_mega = run_msst_cached(clip_id, harm_key, "mvsep_mega_53", harm, ["guitar"], overlap=s3_ov, use_tta=s3_tta, bigshifts=s3_bs)
            gtr = avg_wave(sw_g["guitar"], bec_g["guitar"], mega_g["guitar"])

            cur_stems = {"bass": bass, "drums": drums, "guitar": gtr}
            if cid == "boost0_base_ov4":
                base_stems = {k: v.copy() for k, v in cur_stems.items()}
                diff_report[clip_id][cid] = {k: {"diff_rms_dbfs": -120.0, "rel_db": -120.0} for k in cur_stems}
            else:
                assert base_stems is not None
                diff_report[clip_id][cid] = {
                    k: {
                        "diff_rms_dbfs": round(rms_db(cur_stems[k] - base_stems[k]), 2),
                        "rel_db": round(rms_db(cur_stems[k] - base_stems[k]) - rms_db(base_stems[k]), 2),
                    }
                    for k in cur_stems
                }

            mix_stats, gates = write_mixes_with_shared_gain(
                out_root / clip_id / cid,
                {
                    "full": work_full,
                    "bass": bass, "no_bass": (work_full - bass).astype(np.float32),
                    "drums": drums, "no_drums": (work_full - drums).astype(np.float32),
                    "guitar": gtr, "no_guitar": (work_full - gtr).astype(np.float32),
                },
                pre_scale, ROUND3_INSTRUMENTS,
            )
            metas = [*s1_metas, m_sub, m_bs4, m_sw, m_bec, m_mega]
            el = round(sum(m["elapsed_s"] for m in metas), 2)
            gates["elapsed_s"] = el
            gates["peak_vram_gb"] = round(max(m["peak_vram_reserved_gb"] for m in metas), 3)
            gates["projected_6min_min"] = round(el * (360.0 / dur_s) / 60.0, 2)
            gates["diff_vs_base"] = diff_report[clip_id][cid]
            gates["sub_actual_amp"] = dtype_report[clip_id][cid]
            results[cid]["clips"][clip_id] = {"mixes": mix_stats, "gates": gates}
            del sub, sw_g, bec_g, mega_g, harm, bass, drums, gtr, cur_stems
            gc.collect()

    print("\n=== ROUND 3B BOOSTER ABLATION SUMMARY (Hard Gates 1-5) ===", flush=True)
    ok = _finalize_round_gates(ROUND3B_CANDIDATES, results, budget_min=60.0)

    print("\n=== DIFFERENCE ENERGY VS BASE (rel dB) & SUB_ROFORMER ACTUAL DTYPE ===", flush=True)
    for cid, _, _, _, _ in variant_cfgs:
        parts = []
        for clip_id in clip_ids:
            dr = diff_report[clip_id][cid]
            dt = dtype_report[clip_id][cid]["actual_amp_dtype"]
            parts.append(f"{clip_id.split('__')[0]}[b={dr['bass']['rel_db']},d={dr['drums']['rel_db']},g={dr['guitar']['rel_db']},dt={dt}]")
        print(f"  {cid:20s} | " + " | ".join(parts), flush=True)

    blind_map = build_blind_map(
        round_id=round_id,
        title="Round 3B — Pass 2 Inference Booster Ablations",
        clip_ids=clip_ids,
        instruments=ROUND3_INSTRUMENTS,
        candidates=ROUND3B_CANDIDATES,
        seed=1255,
    )
    metrics_doc = {
        "round_id": round_id,
        "title": "Round 3B — Pass 2 Inference Booster Ablations",
        "clip_ids": clip_ids,
        "all_non_raw_gates_ok": ok,
        "dtype_report": dtype_report,
        "diff_report": diff_report,
        "candidates": results,
    }
    (REPORTS_DIR / f"{round_id}_metrics.json").write_text(json.dumps(metrics_doc, indent=2) + "\n")
    (REPORTS_DIR / f"{round_id}_blind_map.json").write_text(json.dumps(blind_map, indent=2) + "\n")
    print(f"\nWrote {REPORTS_DIR / f'{round_id}_metrics.json'} | ALL GATES: {'PASS' if ok else 'FAIL'}", flush=True)
    return 0 if ok else 1


def main() -> int:
    ap = argparse.ArgumentParser(description="PROTOTYPE (#125): A/B separation shootout harness")
    sub = ap.add_subparsers(dest="cmd", required=True)

    p1 = sub.add_parser("stage1-vocals", help="Run Round 1 Stage 1 Vocal Mini-Bakeoff")
    p1.add_argument("--clips", nargs="*", help="Override clip IDs")
    p1.add_argument("--overlap", type=int, default=4)
    p1.add_argument("--force", action="store_true", help="Ignore stem cache and re-run GPU models")
    p1.set_defaults(func=cmd_stage1_vocals)

    p2 = sub.add_parser("pass1-pipelines", help="Run Round 2 Pass 1 topologies (after Stage 1 winner)")
    p2.add_argument("--clips", nargs="*")
    p2.add_argument("--s1-sota-models", nargs="+", required=True)
    p2.add_argument("--s1-fast-model", required=True)
    p2.add_argument("--force", action="store_true")
    p2.set_defaults(func=cmd_pass1_pipelines)

    p3 = sub.add_parser("blend-sweep", help="Run Round 3A blend sweep & asymmetric probe")
    p3.add_argument("--topology", default="3stage")
    p3.add_argument("--clips", nargs="*")
    p3.set_defaults(func=cmd_blend_sweep)

    p4 = sub.add_parser("pass2-boosters", help="Run Round 3 Pass 2 inference booster ablations")
    p4.add_argument("--clips", nargs="*")
    p4.set_defaults(func=cmd_pass2_boosters)

    args = ap.parse_args()
    _load_deps()
    return int(args.func(args))


if __name__ == "__main__":
    raise SystemExit(main())
