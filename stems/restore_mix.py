#!/usr/bin/env python3
"""Self-referencing STFT spectral-hole detector and gated restoration CLI.

Uses pure NumPy/SciPy/soundfile for detection, blending, and verification.
PyTorch and apollo_restorer are imported lazily only when ``--mode restore``
finds anomaly windows and no custom restorer is supplied.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import signal as _stdlib_signal
import tempfile
import threading
from collections.abc import Callable, Sequence
from contextlib import ExitStack
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

import dsp
import numpy as np
import soundfile as sf
from scipy import ndimage, signal

SUB_BANDS: tuple[tuple[str, float, float], ...] = (
    ("sub", 20.0, 80.0),
    ("bass_low_mid", 80.0, 250.0),
    ("body", 250.0, 1000.0),
    ("presence", 1000.0, 4000.0),
    ("air", 4000.0, 16000.0),
)

_EPS = 1e-12

RestorerFn = Callable[[np.ndarray, int], np.ndarray]

__all__ = [
    "SUB_BANDS",
    "DetectionConfig",
    "RestoreConfig",
    "RestorerFn",
    "AnomalyWindow",
    "DetectionResult",
    "load_canonical_instrument_mixes",
    "detect_spectral_holes",
    "match_segment_rms",
    "blend_restored_segments",
    "write_restored_sidecar_atomic",
    "verify_restored_sidecar",
    "run_restoration",
    "parse_args",
    "main",
    "dsp",
]


@dataclass(frozen=True)
class DetectionConfig:
    """Configuration for the self-referencing STFT spectral-hole detector."""

    n_fft: int = 4096
    hop: int = 1024
    active_threshold_dbfs: float = -45.0
    rolling_window_s: float = 30.0
    t_high: float = 0.60
    t_low: float = 0.35
    min_gap_ms: float = 150.0
    min_duration_ms: float = 250.0
    pad_ms: float = 150.0

    def __post_init__(self) -> None:
        if self.n_fft <= 0:
            raise ValueError(f"n_fft must be positive, got {self.n_fft}")
        if self.hop <= 0 or self.hop > self.n_fft:
            raise ValueError(
                f"hop must be in (0, n_fft], got hop={self.hop}, n_fft={self.n_fft}"
            )
        if self.rolling_window_s <= 0.0:
            raise ValueError(
                f"rolling_window_s must be positive, got {self.rolling_window_s}"
            )
        if not (0.0 < self.t_low < self.t_high <= 1.0):
            raise ValueError(
                f"Expected 0 < t_low < t_high <= 1.0, got t_low={self.t_low}, t_high={self.t_high}"
            )
        if self.min_gap_ms < 0.0:
            raise ValueError(f"min_gap_ms must be >= 0, got {self.min_gap_ms}")
        if self.min_duration_ms < 0.0:
            raise ValueError(
                f"min_duration_ms must be >= 0, got {self.min_duration_ms}"
            )
        if self.pad_ms < 0.0:
            raise ValueError(f"pad_ms must be >= 0, got {self.pad_ms}")

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass(frozen=True)
class RestoreConfig:
    """Configuration for wet/dry Hann cross-fading, RMS matching, and true-peak target."""

    crossfade_ms: float = 100.0
    rms_match_max_db: float = 3.0
    rms_neighbor_ms: float = 200.0
    target_tp_dbtp: float = dsp.TARGET_TP_DBTP

    def __post_init__(self) -> None:
        if self.crossfade_ms < 0.0:
            raise ValueError(
                f"crossfade_ms must be >= 0, got {self.crossfade_ms}"
            )
        if self.rms_match_max_db < 0.0:
            raise ValueError(
                f"rms_match_max_db must be >= 0, got {self.rms_match_max_db}"
            )
        if self.rms_neighbor_ms <= 0.0:
            raise ValueError(
                f"rms_neighbor_ms must be > 0, got {self.rms_neighbor_ms}"
            )
        if not math.isfinite(self.target_tp_dbtp) or self.target_tp_dbtp > 0.0:
            raise ValueError(
                f"target_tp_dbtp must be finite and <= 0.0, got {self.target_tp_dbtp}"
            )

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass(frozen=True)
class AnomalyWindow:
    """One padded, shaped anomaly window returned by detect_spectral_holes."""

    start_sample: int
    end_sample: int
    raw_start_sample: int
    raw_end_sample: int
    start_s: float
    end_s: float
    duration_s: float
    peak_score: float
    mean_score: float
    worst_band: str
    indicators: dict[str, float]

    def to_dict(self) -> dict[str, Any]:
        return {
            "start_sample": int(self.start_sample),
            "end_sample": int(self.end_sample),
            "raw_start_sample": int(self.raw_start_sample),
            "raw_end_sample": int(self.raw_end_sample),
            "start_s": round(float(self.start_s), 4),
            "end_s": round(float(self.end_s), 4),
            "duration_s": round(float(self.duration_s), 4),
            "peak_score": round(float(self.peak_score), 4),
            "mean_score": round(float(self.mean_score), 4),
            "worst_band": self.worst_band,
            "indicators": {k: round(float(v), 4) for k, v in self.indicators.items()},
        }


@dataclass(frozen=True)
class DetectionResult:
    """Per-Instrument anomaly detection summary."""

    sample_rate: int
    sample_count: int
    duration_s: float
    active_frames: int
    total_frames: int
    coverage_pct: float
    max_score: float
    windows: list[AnomalyWindow]
    config: dict[str, Any]

    def to_dict(self) -> dict[str, Any]:
        return {
            "sample_rate": int(self.sample_rate),
            "sample_count": int(self.sample_count),
            "duration_s": round(float(self.duration_s), 4),
            "active_frames": int(self.active_frames),
            "total_frames": int(self.total_frames),
            "coverage_pct": round(float(self.coverage_pct), 4),
            "max_score": round(float(self.max_score), 4),
            "window_count": len(self.windows),
            "windows": [w.to_dict() for w in self.windows],
            "config": dict(self.config),
        }


def _normalize_instruments(instruments: Sequence[str] | None) -> list[str]:
    if instruments is None:
        return list(dsp.INSTRUMENTS)
    selected: list[str] = []
    seen: set[str] = set()
    for raw in instruments:
        name = raw.strip().lower()
        if name not in dsp.INSTRUMENTS:
            raise ValueError(
                f"Invalid instrument {raw!r}; expected a subset of {dsp.INSTRUMENTS}"
            )
        if name not in seen:
            selected.append(name)
            seen.add(name)
    if not selected:
        raise ValueError(
            f"At least one instrument must be selected from {dsp.INSTRUMENTS}"
        )
    return selected


def _read_canonical_flac(path: Path) -> tuple[np.ndarray, int]:
    if not path.is_file():
        raise FileNotFoundError(f"Missing required canonical FLAC: {path}")
    arr, sr = sf.read(str(path), dtype="float32", always_2d=True)
    if int(sr) != dsp.SAMPLE_RATE:
        raise ValueError(
            f"{path.name} sample rate {sr} Hz != required {dsp.SAMPLE_RATE} Hz"
        )
    if arr.shape[1] != 2:
        raise ValueError(f"{path.name} channel count {arr.shape[1]} != required 2")
    return arr, int(sr)


def load_canonical_instrument_mixes(
    song_dir: Path | str,
    instruments: Sequence[str] | None = None,
) -> tuple[np.ndarray, dict[str, tuple[np.ndarray, np.ndarray]]]:
    """Validate and load canonical 48 kHz stereo FLAC mixes for target instruments.

    Raises FileNotFoundError if any required canonical FLAC is missing and
    ValueError for invalid instrument names, wrong sample rate/channels, or
    mismatched sample counts.
    """
    root = Path(song_dir)
    if not root.is_dir():
        raise FileNotFoundError(f"Song directory does not exist: {root}")
    selected = _normalize_instruments(instruments)

    full, _ = _read_canonical_flac(root / "full.flac")
    expected_len = len(full)
    per_instrument: dict[str, tuple[np.ndarray, np.ndarray]] = {}

    for inst in selected:
        iso, _ = _read_canonical_flac(root / f"{inst}.flac")
        if len(iso) != expected_len:
            raise ValueError(
                f"{inst}.flac sample count {len(iso)} != full.flac sample count {expected_len}"
            )
        no_iso, _ = _read_canonical_flac(root / f"no_{inst}.flac")
        if len(no_iso) != expected_len:
            raise ValueError(
                f"no_{inst}.flac sample count {len(no_iso)} != full.flac sample count {expected_len}"
            )
        per_instrument[inst] = (iso, no_iso)

    return full, per_instrument


def _stereo_stft_power(
    arr: np.ndarray,
    sr: int,
    win: np.ndarray,
    n_fft: int,
    hop: int,
) -> tuple[np.ndarray, np.ndarray]:
    """Compute stereo-averaged one-sided PSD power spectrogram (F, T)."""
    freqs = np.empty(0, dtype=np.float64)
    p_acc: np.ndarray | None = None
    n_ch = arr.shape[1]
    for ch in range(n_ch):
        freqs, _, z = signal.stft(
            arr[:, ch].astype(np.float32, copy=False),
            fs=sr,
            window=win,
            nperseg=n_fft,
            noverlap=n_fft - hop,
            boundary="zeros",
            padded=True,
            scaling="psd",
        )
        p_ch = (np.abs(z).astype(np.float64)) ** 2
        if p_acc is None:
            p_acc = p_ch
        else:
            p_acc += p_ch
    assert p_acc is not None
    return freqs, p_acc / float(n_ch)


def _rolling_median_1d(values: np.ndarray, win_frames: int) -> np.ndarray:
    """Compute a 1D rolling median, falling back to global median for short inputs."""
    n = len(values)
    if n == 0:
        return values.copy()
    if n <= win_frames:
        return np.full(n, float(np.median(values)), dtype=np.float64)
    odd_win = max(3, int(win_frames) | 1)
    return ndimage.median_filter(values, size=odd_win, mode="nearest")


def _rolling_median_bins(matrix: np.ndarray, win_frames: int) -> np.ndarray:
    """Fast local rolling median along axis 1 for (F, T) bin matrices."""
    n_bins, n_frames = matrix.shape
    if n_frames == 0:
        return matrix.copy()
    if n_frames <= win_frames:
        return np.repeat(np.median(matrix, axis=1, keepdims=True), n_frames, axis=1)

    step = max(1, win_frames // 16)
    idx = np.arange(0, n_frames, step)
    if idx[-1] != n_frames - 1:
        idx = np.append(idx, n_frames - 1)
    sub = matrix[:, idx]
    odd_win = max(3, int(round(win_frames / float(step))) | 1)
    sub_med = ndimage.median_filter(sub, size=(1, odd_win), mode="nearest")

    full_x = np.arange(n_frames, dtype=np.float64)
    sub_x = idx.astype(np.float64)
    out = np.empty_like(matrix, dtype=np.float64)
    for b in range(n_bins):
        out[b] = np.interp(full_x, sub_x, sub_med[b])
    return out


def _ramp(x: np.ndarray, lo: float, hi: float) -> np.ndarray:
    """Linearly map [lo, hi] onto [0.0, 1.0] with hard clipping."""
    return np.clip((x - lo) / (hi - lo), 0.0, 1.0)


def _hysteresis_segments(
    scores: np.ndarray,
    t_low: float,
    t_high: float,
) -> list[tuple[int, int]]:
    """Convert per-frame scores into inclusive (start_frame, end_frame) raw segments."""
    segments: list[tuple[int, int]] = []
    in_seg = False
    start = 0
    for i, val in enumerate(scores):
        if not in_seg:
            if val >= t_high:
                in_seg = True
                start = i
        elif val < t_low:
            segments.append((start, i - 1))
            in_seg = False
    if in_seg:
        segments.append((start, len(scores) - 1))
    return segments


def _shape_windows(
    raw_frame_segs: list[tuple[int, int]],
    scores: np.ndarray,
    indicators: dict[str, np.ndarray],
    band_scores: np.ndarray,
    n_samples: int,
    sr: int,
    cfg: DetectionConfig,
) -> list[AnomalyWindow]:
    """Merge short gaps, drop short spikes, pad boundaries, and clamp to song bounds."""
    if not raw_frame_segs or n_samples == 0:
        return []

    hop = cfg.hop
    min_gap_samples = int(round(cfg.min_gap_ms * sr / 1000.0))
    min_dur_samples = int(round(cfg.min_duration_ms * sr / 1000.0))
    pad_samples = int(round(cfg.pad_ms * sr / 1000.0))

    raw_samples = [
        (max(0, fs * hop), min(n_samples, (fe + 1) * hop)) for fs, fe in raw_frame_segs
    ]

    # Step 1: merge consecutive raw segments separated by < min_gap_ms.
    merged_raw: list[tuple[int, int]] = [raw_samples[0]]
    for rs, re in raw_samples[1:]:
        ps, pe = merged_raw[-1]
        if rs - pe < min_gap_samples:
            merged_raw[-1] = (ps, max(pe, re))
        else:
            merged_raw.append((rs, re))

    # Step 2: drop isolated spikes shorter than min_duration_ms.
    accepted_raw = [(rs, re) for rs, re in merged_raw if (re - rs) >= min_dur_samples]
    if not accepted_raw:
        return []

    # Step 3: pad accepted windows and clamp to [0, n_samples], then merge overlaps.
    padded_entries: list[tuple[int, int, int, int]] = []
    for rs, re in accepted_raw:
        ps = max(0, rs - pad_samples)
        pe = min(n_samples, re + pad_samples)
        if not padded_entries:
            padded_entries.append((ps, pe, rs, re))
        else:
            prev_ps, prev_pe, prev_rs, prev_re = padded_entries[-1]
            if ps <= prev_pe:
                padded_entries[-1] = (
                    prev_ps,
                    max(prev_pe, pe),
                    min(prev_rs, rs),
                    max(prev_re, re),
                )
            else:
                padded_entries.append((ps, pe, rs, re))

    n_frames = len(scores)
    band_names = [b[0] for b in SUB_BANDS]
    windows: list[AnomalyWindow] = []
    for ps, pe, rs, re in padded_entries:
        f_start = max(0, min(n_frames - 1, rs // hop))
        f_end = max(f_start + 1, min(n_frames, int(math.ceil(re / float(hop)))))
        win_scores = scores[f_start:f_end]
        band_means = np.mean(band_scores[:, f_start:f_end], axis=1)
        worst_idx = int(np.argmax(band_means))
        ind_summary = {
            name: float(np.mean(arr[f_start:f_end]))
            for name, arr in indicators.items()
        }
        windows.append(
            AnomalyWindow(
                start_sample=ps,
                end_sample=pe,
                raw_start_sample=rs,
                raw_end_sample=re,
                start_s=ps / float(sr),
                end_s=pe / float(sr),
                duration_s=(pe - ps) / float(sr),
                peak_score=float(np.max(win_scores)),
                mean_score=float(np.mean(win_scores)),
                worst_band=band_names[worst_idx],
                indicators=ind_summary,
            )
        )
    return windows


def detect_spectral_holes(
    full: np.ndarray,
    iso: np.ndarray,
    no_iso: np.ndarray,
    sr: int = dsp.SAMPLE_RATE,
    config: DetectionConfig | None = None,
) -> DetectionResult:
    """Detect hollowed, ducked, or phase-canceling passages using pure STFT DSP."""
    cfg = DetectionConfig() if config is None else config
    if sr <= 0:
        raise ValueError(f"Sample rate must be positive, got {sr}")

    full_arr = np.asarray(full, dtype=np.float32)
    iso_arr = np.asarray(iso, dtype=np.float32)
    no_arr = np.asarray(no_iso, dtype=np.float32)
    if full_arr.ndim != 2 or iso_arr.shape != full_arr.shape or no_arr.shape != full_arr.shape:
        raise ValueError(
            f"Expected matching 2D (samples, channels) arrays, got "
            f"full={full_arr.shape}, iso={iso_arr.shape}, no_iso={no_arr.shape}"
        )

    n_samples = len(full_arr)
    if n_samples == 0:
        return DetectionResult(
            sample_rate=sr,
            sample_count=0,
            duration_s=0.0,
            active_frames=0,
            total_frames=0,
            coverage_pct=0.0,
            max_score=0.0,
            windows=[],
            config=cfg.to_dict(),
        )

    win = np.hanning(cfg.n_fft).astype(np.float32)
    freqs, p_full = _stereo_stft_power(full_arr, sr, win, cfg.n_fft, cfg.hop)
    _, p_iso = _stereo_stft_power(iso_arr, sr, win, cfg.n_fft, cfg.hop)
    _, p_no = _stereo_stft_power(no_arr, sr, win, cfg.n_fft, cfg.hop)

    n_frames = p_full.shape[1]
    df = float(sr) / float(cfg.n_fft)

    # Parseval frame mean-square power from one-sided PSD.
    if p_full.shape[0] > 2:
        frame_ms = df * (p_full[0] + 2.0 * np.sum(p_full[1:-1], axis=0) + p_full[-1])
    else:
        frame_ms = df * np.sum(p_full, axis=0)
    frame_rms_dbfs = 10.0 * np.log10(np.maximum(frame_ms, _EPS))
    active_mask = frame_rms_dbfs > cfg.active_threshold_dbfs

    win_frames = max(3, int(round(cfg.rolling_window_s * sr / cfg.hop)))
    n_bands = len(SUB_BANDS)

    e_full = np.zeros((n_bands, n_frames), dtype=np.float64)
    e_iso = np.zeros((n_bands, n_frames), dtype=np.float64)
    e_no = np.zeros((n_bands, n_frames), dtype=np.float64)
    for b_idx, (_, f_lo, f_hi) in enumerate(SUB_BANDS):
        if b_idx == n_bands - 1:
            b_mask = (freqs >= f_lo) & (freqs <= f_hi)
        else:
            b_mask = (freqs >= f_lo) & (freqs < f_hi)
        if np.any(b_mask):
            e_full[b_idx] = np.sum(p_full[b_mask], axis=0)
            e_iso[b_idx] = np.sum(p_iso[b_mask], axis=0)
            e_no[b_idx] = np.sum(p_no[b_mask], axis=0)

    # Legitimate solo damping: when Full ≈ Iso cleanly with low No energy and no cancellation.
    e_full_tot = np.sum(e_full, axis=0)
    e_iso_tot = np.sum(e_iso, axis=0)
    e_no_tot = np.sum(e_no, axis=0)
    iso_share = e_iso_tot / (e_full_tot + _EPS)
    no_share = e_no_tot / (e_full_tot + _EPS)
    excess_ratio_tot = (e_iso_tot + e_no_tot) / (e_full_tot + _EPS)
    iso_ok = _ramp(iso_share, 0.80, 0.92)
    no_ok = _ramp(0.12 - no_share, 0.0, 0.06)
    phase_ok = _ramp(1.40 - excess_ratio_tot, 0.0, 0.25)
    solo_conf = iso_ok * no_ok * phase_ok
    non_solo_weight = 1.0 - solo_conf

    band_active = (
        10.0 * np.log10(np.maximum(df * e_full, _EPS))
        > (cfg.active_threshold_dbfs - 15.0)
    )

    # Indicator 1: Sub-band subtraction-depth deficit vs. local rolling baseline.
    deficit_per_band = np.zeros((n_bands, n_frames), dtype=np.float64)
    for b_idx in range(n_bands):
        ratio_db = 10.0 * np.log10((e_no[b_idx] + _EPS) / (e_full[b_idx] + _EPS))
        base_db = _rolling_median_1d(ratio_db, win_frames)
        drop_db = np.maximum(0.0, base_db - ratio_db)
        score_b = _ramp(drop_db, 3.0, 12.0)
        deficit_per_band[b_idx] = np.where(band_active[b_idx], score_b, 0.0)
    deficit = np.max(deficit_per_band, axis=0) * non_solo_weight

    # Indicator 2: Phase-cancellation / over-subtraction non-additivity (never solo-damped).
    phase_per_band = np.zeros((n_bands, n_frames), dtype=np.float64)
    for b_idx in range(n_bands):
        excess_db = np.maximum(
            0.0,
            10.0
            * np.log10(
                (e_iso[b_idx] + e_no[b_idx] + _EPS) / (e_full[b_idx] + _EPS)
            ),
        )
        score_b = _ramp(excess_db, 1.5, 6.0)
        phase_per_band[b_idx] = np.where(band_active[b_idx], score_b, 0.0)
    band_phase_score = np.max(phase_per_band, axis=0)

    # Frequency bins covering musical range [20 Hz, 16 kHz].
    music_mask = (freqs >= 20.0) & (freqs <= 16000.0)
    pf_m = p_full[music_mask]
    pi_m = p_iso[music_mask]
    pn_m = p_no[music_mask]
    frame_peak_bin = np.maximum(np.max(pf_m, axis=0, keepdims=True), _EPS)
    active_bins = (pf_m > 1e-4 * frame_peak_bin) & (pf_m > 1e-10)
    active_bin_counts = np.maximum(np.sum(active_bins, axis=0), 1)

    bin_excess = active_bins & ((pi_m + pn_m) > 2.0 * pf_m)
    bin_excess_frac = np.sum(bin_excess, axis=0) / active_bin_counts
    bin_phase_score = _ramp(bin_excess_frac, 0.05, 0.35)
    phase_excess = np.maximum(band_phase_score, bin_phase_score)

    # Indicator 3: Mask-collapse residual ratio against local rolling median.
    bin_ratio = (pn_m + _EPS) / (pf_m + _EPS)
    bin_ratio_base = _rolling_median_bins(bin_ratio, win_frames)
    collapsed_bins = active_bins & (bin_ratio < 0.25 * bin_ratio_base)
    collapsed_frac = np.sum(collapsed_bins, axis=0) / active_bin_counts
    mask_collapse = _ramp(collapsed_frac, 0.08, 0.45) * non_solo_weight

    # Indicator 4: Spectral flatness spike & crest-factor drop in No relative to Full.
    sfm_full = np.zeros(n_frames, dtype=np.float64)
    sfm_no = np.zeros(n_frames, dtype=np.float64)
    crest_full_db = np.zeros(n_frames, dtype=np.float64)
    crest_no_db = np.zeros(n_frames, dtype=np.float64)

    for t in range(n_frames):
        if not active_mask[t]:
            continue
        m = active_bins[:, t]
        if int(np.sum(m)) < 2:
            continue
        f_vals = np.maximum(pf_m[m, t], _EPS)
        n_vals = np.maximum(pn_m[m, t], _EPS)
        f_mean = float(np.mean(f_vals))
        n_mean = float(np.mean(n_vals))
        sfm_full[t] = float(math.exp(np.mean(np.log(f_vals)))) / (f_mean + _EPS)
        sfm_no[t] = float(math.exp(np.mean(np.log(n_vals)))) / (n_mean + _EPS)
        crest_full_db[t] = 10.0 * math.log10(float(np.max(f_vals)) / (f_mean + _EPS))
        crest_no_db[t] = 10.0 * math.log10(float(np.max(n_vals)) / (n_mean + _EPS))

    sfm_score = _ramp(sfm_no - sfm_full, 0.10, 0.45)
    crest_score = _ramp(crest_full_db - crest_no_db, 2.5, 10.0)
    flatness_crest = np.maximum(sfm_score, crest_score) * non_solo_weight

    # Composite score: catches phase cancellation, single-band deficits, or multi-indicator holes.
    hole_score = np.maximum(
        0.75 * deficit,
        0.55 * deficit + 0.30 * mask_collapse + 0.15 * flatness_crest,
    )
    composite = np.clip(np.maximum(phase_excess, hole_score), 0.0, 1.0)
    composite = np.where(active_mask, composite, 0.0)

    band_scores = np.maximum(
        phase_per_band,
        deficit_per_band * non_solo_weight[None, :],
    )

    raw_segs = _hysteresis_segments(composite, cfg.t_low, cfg.t_high)
    indicators = {
        "deficit": deficit,
        "phase_excess": phase_excess,
        "mask_collapse": mask_collapse,
        "flatness_crest": flatness_crest,
    }
    windows = _shape_windows(raw_segs, composite, indicators, band_scores, n_samples, sr, cfg)

    covered_samples = sum(w.end_sample - w.start_sample for w in windows)
    coverage_pct = 100.0 * covered_samples / float(n_samples)
    max_score = float(np.max(composite)) if n_frames else 0.0

    return DetectionResult(
        sample_rate=sr,
        sample_count=n_samples,
        duration_s=n_samples / float(sr),
        active_frames=int(np.sum(active_mask)),
        total_frames=n_frames,
        coverage_pct=coverage_pct,
        max_score=max_score,
        windows=windows,
        config=cfg.to_dict(),
    )


def _build_flagged_mask(n_samples: int, windows: Sequence[AnomalyWindow]) -> np.ndarray:
    mask = np.zeros(n_samples, dtype=bool)
    for w in windows:
        start = max(0, min(n_samples, int(w.start_sample)))
        end = max(start, min(n_samples, int(w.end_sample)))
        if end > start:
            mask[start:end] = True
    return mask


_SILENCE_FLOOR_DBFS = -60.0


def match_segment_rms(
    wet_segment: np.ndarray,
    canonical_no: np.ndarray,
    start_sample: int,
    end_sample: int,
    sr: int = dsp.SAMPLE_RATE,
    max_db: float = 3.0,
    neighbor_ms: float = 200.0,
    *,
    _flagged_mask: np.ndarray | None = None,
) -> tuple[np.ndarray, float]:
    """Scale wet_segment RMS toward unflagged canonical neighbors, clamped to ±max_db.

    Returns ``(wet_segment, 0.0)`` when neighbor or wet audio is silent (``<= -60 dBFS``)
    or when no unflagged neighbor samples exist.
    """
    wet = np.asarray(wet_segment, dtype=np.float32)
    if max_db == 0.0 or len(wet) == 0:
        return wet, 0.0

    n_samples = len(canonical_no)
    start = max(0, min(n_samples, int(start_sample)))
    end = max(start, min(n_samples, int(end_sample)))
    n_len = max(1, int(round(neighbor_ms * sr / 1000.0)))
    chunks: list[np.ndarray] = []

    left_start = max(0, start - n_len)
    if start > left_start:
        left_slice = canonical_no[left_start:start]
        if _flagged_mask is not None:
            left_ok = ~_flagged_mask[left_start:start]
            if np.any(left_ok):
                chunks.append(left_slice[left_ok])
        else:
            chunks.append(left_slice)

    right_end = min(n_samples, end + n_len)
    if right_end > end:
        right_slice = canonical_no[end:right_end]
        if _flagged_mask is not None:
            right_ok = ~_flagged_mask[end:right_end]
            if np.any(right_ok):
                chunks.append(right_slice[right_ok])
        else:
            chunks.append(right_slice)

    if not chunks:
        return wet, 0.0

    ref = np.concatenate(chunks, axis=0)
    ref_db = dsp.rms_db(ref)
    wet_db = dsp.rms_db(wet)
    if ref_db <= _SILENCE_FLOOR_DBFS or wet_db <= _SILENCE_FLOOR_DBFS:
        return wet, 0.0

    delta_db = float(max(-max_db, min(max_db, ref_db - wet_db)))
    gain = float(10.0 ** (delta_db / 20.0))
    return (wet * np.float32(gain)).astype(np.float32), delta_db


def _hann_window_weights(seg_len: int, fade_samples: int) -> np.ndarray:
    """Build per-sample wet weights in [0, 1] with raised-cosine edge fades."""
    weights = np.ones(seg_len, dtype=np.float32)
    if fade_samples <= 0 or seg_len <= 0:
        return weights
    f = min(int(fade_samples), seg_len // 2)
    if f <= 0:
        return weights
    idx = np.arange(f, dtype=np.float64)
    fade_in = (0.5 * (1.0 - np.cos(math.pi * idx / float(f)))).astype(np.float32)
    weights[:f] = fade_in
    weights[seg_len - f :] = fade_in[::-1]
    return weights


def blend_restored_segments(
    canonical_no: np.ndarray,
    windows: Sequence[AnomalyWindow],
    restorer: RestorerFn,
    sr: int = dsp.SAMPLE_RATE,
    config: RestoreConfig | None = None,
) -> tuple[np.ndarray, list[dict[str, Any]]]:
    """Invoke restorer strictly on padded flagged windows with Hann fades and RMS match."""
    cfg = RestoreConfig() if config is None else config
    canonical = np.asarray(canonical_no, dtype=np.float32)
    if canonical.ndim != 2:
        raise ValueError(
            f"Expected 2D (samples, channels) canonical array, got shape {canonical.shape}"
        )

    repaired = canonical.copy()
    if not windows:
        return repaired, []

    n_samples = len(canonical)
    flagged_mask = _build_flagged_mask(n_samples, windows)
    desired_fade = int(round(cfg.crossfade_ms * sr / 1000.0))
    stats: list[dict[str, Any]] = []

    for w in windows:
        start = max(0, min(n_samples, int(w.start_sample)))
        end = max(start, min(n_samples, int(w.end_sample)))
        seg_len = end - start
        if seg_len <= 0:
            continue

        dry_seg = canonical[start:end].copy()
        wet_raw = np.asarray(restorer(dry_seg.copy(), sr), dtype=np.float32)
        if wet_raw.shape != dry_seg.shape:
            raise ValueError(
                f"Restorer returned shape {wet_raw.shape}, expected {dry_seg.shape}"
            )
        if not np.all(np.isfinite(wet_raw)):
            raise ValueError("Restorer returned non-finite audio samples")

        wet_matched, rms_match_db = match_segment_rms(
            wet_raw,
            canonical,
            start,
            end,
            sr=sr,
            max_db=cfg.rms_match_max_db,
            neighbor_ms=cfg.rms_neighbor_ms,
            _flagged_mask=flagged_mask,
        )
        eff_fade = min(desired_fade, seg_len // 2)
        wet_w = _hann_window_weights(seg_len, eff_fade)[:, None]
        repaired[start:end] = (
            wet_w * wet_matched + (np.float32(1.0) - wet_w) * dry_seg
        ).astype(np.float32)

        stats.append(
            {
                "start_sample": start,
                "end_sample": end,
                "rms_match_db": round(rms_match_db, 4),
                "applied_rms_gain": round(float(10.0 ** (rms_match_db / 20.0)), 6),
                "crossfade_samples": int(eff_fade),
            }
        )

    return repaired, stats


def _float32_to_pcm16(arr: np.ndarray) -> np.ndarray:
    """Convert clipped [-1.0, 32767/32768] float32 samples to int16 PCM."""
    return np.clip(np.rint(arr.astype(np.float64) * 32768.0), -32768.0, 32767.0).astype(
        np.int16
    )


def write_restored_sidecar_atomic(
    dest_path: Path | str,
    repaired_f32: np.ndarray,
    canonical_no_path: Path | str,
    windows: Sequence[AnomalyWindow],
    sr: int = dsp.SAMPLE_RATE,
    target_tp_dbtp: float = dsp.TARGET_TP_DBTP,
    rng: np.random.Generator | None = None,
) -> dict[str, Any]:
    """Finalize repaired audio to <= target_tp_dbtp and atomically write PCM_16 FLAC.

    When no global true-peak attenuation is needed (global_gain == 1.0), TPDF
    dither is applied ONLY inside flagged [ps:pe) slices and exact canonical int16
    samples are copied verbatim for every unflagged sample.
    """
    dest = Path(dest_path)
    can_path = Path(canonical_no_path)
    dest.parent.mkdir(parents=True, exist_ok=True)
    gen = np.random.default_rng() if rng is None else rng

    target_tp_lin = float(10.0 ** (target_tp_dbtp / 20.0))
    tp = dsp.true_peak_4x(repaired_f32)
    global_gain = float(target_tp_lin / tp) if tp > target_tp_lin else 1.0

    if global_gain == 1.0:
        canonical_i16, can_sr = sf.read(str(can_path), dtype="int16", always_2d=True)
        if int(can_sr) != sr or canonical_i16.shape != repaired_f32.shape:
            raise ValueError(
                f"Canonical {can_path.name} shape/rate "
                f"{canonical_i16.shape}@{can_sr} != repaired {repaired_f32.shape}@{sr}"
            )
        out_i16 = canonical_i16.copy()
        n_samples = len(repaired_f32)
        for w in windows:
            ps = max(0, min(n_samples, int(w.start_sample)))
            pe = max(ps, min(n_samples, int(w.end_sample)))
            if pe > ps:
                dithered_slice = dsp.tpdf_dither_16(repaired_f32[ps:pe], rng=gen)
                out_i16[ps:pe] = _float32_to_pcm16(dithered_slice)
        payload: np.ndarray = out_i16
    else:
        scaled = (repaired_f32.astype(np.float64) * global_gain).astype(np.float32)
        payload = _float32_to_pcm16(dsp.tpdf_dither_16(scaled, rng=gen))

    fd, tmp_name = tempfile.mkstemp(
        prefix=f".{dest.name}.",
        suffix=".tmp.flac",
        dir=str(dest.parent),
    )
    os.close(fd)
    tmp_path = Path(tmp_name)

    prev_sigterm: Any = None
    installed_handler = False
    if threading.current_thread() is threading.main_thread():
        def _on_sigterm(signum: int, _frame: Any) -> None:
            tmp_path.unlink(missing_ok=True)
            raise SystemExit(128 + signum)

        prev_sigterm = _stdlib_signal.getsignal(_stdlib_signal.SIGTERM)
        _stdlib_signal.signal(_stdlib_signal.SIGTERM, _on_sigterm)
        installed_handler = True

    try:
        sf.write(str(tmp_path), payload, sr, format="FLAC", subtype="PCM_16")
        with open(tmp_path, "rb") as fh:
            os.fsync(fh.fileno())
        tmp_path.replace(dest)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise
    finally:
        if installed_handler:
            _stdlib_signal.signal(_stdlib_signal.SIGTERM, prev_sigterm)

    return {
        "sidecar_path": str(dest),
        "global_gain": float(global_gain),
        "global_gain_db": round(dsp.dbfs(global_gain), 4),
        "pre_true_peak_dbtp": round(dsp.dbfs(tp), 4),
        "target_tp_dbtp": float(target_tp_dbtp),
        "dithered_flagged_only": global_gain == 1.0,
    }


def verify_restored_sidecar(
    sidecar_path: Path | str,
    song_dir: Path | str,
    instrument: str,
    windows: Sequence[AnomalyWindow],
    global_gain: float = 1.0,
) -> dict[str, Any]:
    """Verify an experimental restored sidecar FLAC against canonical Song mixes."""
    root = Path(song_dir)
    sidecar = Path(sidecar_path)
    failures: list[str] = []

    if instrument not in dsp.INSTRUMENTS:
        raise ValueError(
            f"Invalid instrument {instrument!r}; expected one of {dsp.INSTRUMENTS}"
        )

    full_arr, full_sr = _read_canonical_flac(root / "full.flac")
    iso_arr, _ = _read_canonical_flac(root / f"{instrument}.flac")
    can_no_path = root / f"no_{instrument}.flac"
    can_no_f32, _ = _read_canonical_flac(can_no_path)
    can_no_i16, _ = sf.read(str(can_no_path), dtype="int16", always_2d=True)

    if not sidecar.is_file():
        return {
            "passed": False,
            "format_ok": False,
            "lag_ok": False,
            "no_clips_ok": False,
            "true_peak_ok": False,
            "outside_windows_ok": False,
            "sidecar_path": str(sidecar),
            "sample_rate": None,
            "channels": None,
            "sample_count": None,
            "lag_samples": None,
            "clips": None,
            "true_peak_dbtp": None,
            "global_gain": round(float(global_gain), 8),
            "global_gain_db": round(dsp.dbfs(float(global_gain)), 4),
            "outside_window_max_diff": None,
            "flagged_complement_residual_db": None,
            "failures": [f"Missing sidecar FLAC: {sidecar}"],
        }

    sc_f32, sc_sr = sf.read(str(sidecar), dtype="float32", always_2d=True)
    sc_i16, _ = sf.read(str(sidecar), dtype="int16", always_2d=True)

    sc_sr_int = int(sc_sr)
    sc_ch = int(sc_f32.shape[1])
    sc_len = int(len(sc_f32))

    format_ok = (sc_sr_int == full_sr) and (sc_ch == 2) and (sc_len == len(full_arr))
    if sc_sr_int != full_sr:
        failures.append(f"Sidecar sample rate {sc_sr_int} != {full_sr}")
    if sc_ch != 2:
        failures.append(f"Sidecar channel count {sc_ch} != 2")
    if sc_len != len(full_arr):
        failures.append(
            f"Sidecar sample count {sc_len} != full.flac sample count {len(full_arr)}"
        )

    clips = int(np.sum(np.abs(sc_f32) >= 0.9999))
    no_clips_ok = clips == 0
    if not no_clips_ok:
        failures.append(f"Clip failure: {clips} samples >= 0.9999")

    tp_lin = dsp.true_peak_4x(sc_f32)
    tp_dbtp = dsp.dbfs(tp_lin)
    true_peak_ok = tp_dbtp <= -1.0
    if not true_peak_ok:
        failures.append(f"True-peak failure: {tp_dbtp:.2f} dBTP (> -1.0)")

    lag: int | None = None
    lag_ok = False
    outside_windows_ok = False
    outside_max_diff: float | None = None
    flagged_complement_residual_db: float | None = None

    if format_ok:
        lag = dsp.lag_samples(full_arr, sc_f32)
        lag_ok = lag == 0
        if not lag_ok:
            failures.append(f"Lag failure relative to full.flac: {lag} samples")

        flagged_mask = _build_flagged_mask(sc_len, windows)
        unflagged_mask = ~flagged_mask

        if not np.any(unflagged_mask):
            outside_windows_ok = True
            outside_max_diff = 0.0
        elif global_gain == 1.0:
            outside_windows_ok = bool(
                np.array_equal(sc_i16[unflagged_mask], can_no_i16[unflagged_mask])
            )
            diff = np.abs(
                sc_f32[unflagged_mask].astype(np.float64)
                - can_no_f32[unflagged_mask].astype(np.float64)
            )
            outside_max_diff = float(np.max(diff))
            if not outside_windows_ok:
                failures.append(
                    "Outside-window bit-identity failure relative to canonical "
                    f"no_{instrument}.flac (max_diff={outside_max_diff:.6f})"
                )
        else:
            expected = can_no_f32[unflagged_mask].astype(np.float64) * float(global_gain)
            diff = np.abs(sc_f32[unflagged_mask].astype(np.float64) - expected)
            outside_max_diff = float(np.max(diff))
            outside_windows_ok = outside_max_diff <= 1e-4
            if not outside_windows_ok:
                failures.append(
                    "Outside-window linear-gain proportionality failure "
                    f"(max_diff={outside_max_diff:.6f} > 1e-4)"
                )

        if np.any(flagged_mask):
            recon_in = (
                iso_arr[flagged_mask].astype(np.float64)
                + sc_f32[flagged_mask].astype(np.float64)
            )
            full_in = full_arr[flagged_mask].astype(np.float64)
            # Informational Gate 2 complement deviation inside flagged windows (non-failing).
            flagged_complement_residual_db = round(dsp.rms_db(full_in - recon_in), 2)

    passed = format_ok and lag_ok and no_clips_ok and true_peak_ok and outside_windows_ok

    return {
        "passed": passed,
        "format_ok": format_ok,
        "lag_ok": lag_ok,
        "no_clips_ok": no_clips_ok,
        "true_peak_ok": true_peak_ok,
        "outside_windows_ok": outside_windows_ok,
        "sidecar_path": str(sidecar),
        "sample_rate": sc_sr_int,
        "channels": sc_ch,
        "sample_count": sc_len,
        "lag_samples": lag,
        "clips": clips,
        "true_peak_dbtp": round(tp_dbtp, 2),
        "global_gain": round(float(global_gain), 8),
        "global_gain_db": round(dsp.dbfs(float(global_gain)), 4),
        "outside_window_max_diff": (
            None if outside_max_diff is None else round(outside_max_diff, 8)
        ),
        "flagged_complement_residual_db": flagged_complement_residual_db,
        "failures": failures,
    }


def _write_json_atomic(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    data = json.dumps(payload, indent=2, sort_keys=True) + "\n"
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=str(path.parent))
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        tmp_path.replace(path)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise


# Intentional duplicate of apollo_restorer._validate_override_paths to avoid importing it during detect-only or clean restore runs.
def _validate_apollo_overrides(
    apollo_config: Path | str | None,
    apollo_ckpt: Path | str | None,
) -> None:
    if apollo_config is not None:
        cfg_path = Path(apollo_config)
        if not cfg_path.is_file():
            raise FileNotFoundError(f"Apollo config override not found: {cfg_path}")
    if apollo_ckpt is not None:
        ckpt_path = Path(apollo_ckpt)
        if not ckpt_path.is_file():
            raise FileNotFoundError(f"Apollo checkpoint override not found: {ckpt_path}")


def run_restoration(
    song_dir: Path | str,
    instruments: Sequence[str] | None = None,
    mode: str = "detect-only",
    output_dir: Path | str | None = None,
    report_path: Path | str | None = None,
    detection_config: DetectionConfig | None = None,
    restore_config: RestoreConfig | None = None,
    restorer: RestorerFn | None = None,
    apollo_config: Path | str | None = None,
    apollo_ckpt: Path | str | None = None,
    apollo_model_dir: Path | str | None = None,
    apollo_overlap: int | None = None,
    apollo_device: str | None = None,
) -> dict[str, Any]:
    """Run spectral-hole detection and optional gated sidecar restoration."""
    if mode not in ("detect-only", "restore"):
        raise ValueError(
            f"Unsupported mode {mode!r}; expected 'detect-only' or 'restore'"
        )

    _validate_apollo_overrides(apollo_config=apollo_config, apollo_ckpt=apollo_ckpt)

    root = Path(song_dir)
    dest_dir = root if output_dir is None else Path(output_dir)
    det_cfg = DetectionConfig() if detection_config is None else detection_config
    res_cfg = RestoreConfig() if restore_config is None else restore_config
    full, per_instrument = load_canonical_instrument_mixes(root, instruments)

    # Run detection first across all target instruments so clean runs avoid any restorer work.
    detections: dict[str, DetectionResult] = {}
    for inst, (iso, no_iso) in per_instrument.items():
        detections[inst] = detect_spectral_holes(
            full, iso, no_iso, sr=dsp.SAMPLE_RATE, config=det_cfg
        )

    any_flagged = any(bool(det.windows) for det in detections.values())
    inst_reports: dict[str, Any] = {}
    all_passed = True
    with ExitStack() as stack:
        active_restorer: RestorerFn | None = restorer
        if mode == "restore" and any_flagged and active_restorer is None:
            import apollo_restorer

            apollo = apollo_restorer.ApolloRestorer(
                model_dir=(
                    apollo_restorer.DEFAULT_MODEL_DIR
                    if apollo_model_dir is None
                    else apollo_model_dir
                ),
                config_path=apollo_config,
                ckpt_path=apollo_ckpt,
                num_overlap=apollo_overlap,
                device=apollo_device,
            )
            active_restorer = stack.enter_context(apollo)

        for inst, (_, no_iso) in per_instrument.items():
            det = detections[inst]
            det_dict = det.to_dict()

            if mode == "detect-only":
                inst_reports[inst] = {
                    "status": "detected",
                    "coverage_pct": det_dict["coverage_pct"],
                    "window_count": det_dict["window_count"],
                    "max_score": det_dict["max_score"],
                    "windows": det_dict["windows"],
                    "detection": det_dict,
                }
                continue

            if not det.windows:
                inst_reports[inst] = {
                    "status": "no-op",
                    "sidecar_path": None,
                    "coverage_pct": 0.0,
                    "window_count": 0,
                    "max_score": det_dict["max_score"],
                    "windows": [],
                    "detection": det_dict,
                    "restoration": None,
                    "verification": None,
                }
                continue

            assert active_restorer is not None
            repaired, segment_stats = blend_restored_segments(
                canonical_no=no_iso,
                windows=det.windows,
                restorer=active_restorer,
                sr=dsp.SAMPLE_RATE,
                config=res_cfg,
            )
            sidecar_path = dest_dir / f"no_{inst}.restored.flac"
            finalize_meta = write_restored_sidecar_atomic(
                dest_path=sidecar_path,
                repaired_f32=repaired,
                canonical_no_path=root / f"no_{inst}.flac",
                windows=det.windows,
                sr=dsp.SAMPLE_RATE,
                target_tp_dbtp=res_cfg.target_tp_dbtp,
            )
            verification = verify_restored_sidecar(
                sidecar_path=sidecar_path,
                song_dir=root,
                instrument=inst,
                windows=det.windows,
                global_gain=finalize_meta["global_gain"],
            )
            if not verification["passed"]:
                all_passed = False
            inst_reports[inst] = {
                "status": "restored",
                "sidecar_path": str(sidecar_path),
                "coverage_pct": det_dict["coverage_pct"],
                "window_count": det_dict["window_count"],
                "max_score": det_dict["max_score"],
                "windows": det_dict["windows"],
                "detection": det_dict,
                "restoration": {
                    **finalize_meta,
                    "segments": segment_stats,
                },
                "verification": verification,
            }

    report: dict[str, Any] = {
        "song_dir": str(root),
        "mode": mode,
        "passed": all_passed,
        "sample_rate": dsp.SAMPLE_RATE,
        "sample_count": int(len(full)),
        "duration_s": round(len(full) / float(dsp.SAMPLE_RATE), 4),
        "instruments": list(per_instrument.keys()),
        "results": inst_reports,
    }

    if report_path is not None:
        _write_json_atomic(Path(report_path), report)

    return report


def _parse_instruments_arg(raw_values: list[str] | None) -> list[str] | None:
    if not raw_values:
        return None
    tokens: list[str] = []
    for item in raw_values:
        for part in item.split(","):
            stripped = part.strip()
            if stripped:
                tokens.append(stripped)
    return tokens or None


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(
        description=(
            "Maple experimental spectral-hole detector and gated restoration CLI "
            "(lazy Apollo loading in restore mode)"
        )
    )
    ap.add_argument(
        "song_dir",
        type=Path,
        help="Path to a Song directory containing canonical 48 kHz stereo FLAC Audio Mixes",
    )
    ap.add_argument(
        "--mode",
        choices=("detect-only", "restore"),
        default="detect-only",
        help="Execution mode (default: detect-only)",
    )
    ap.add_argument(
        "--output-dir",
        type=Path,
        default=None,
        help="Optional output directory for restored sidecar FLACs (default: song_dir)",
    )
    ap.add_argument(
        "--instruments",
        nargs="+",
        default=None,
        help="Target instruments (subset of bass, guitar, vocals, drums; comma or space separated)",
    )
    ap.add_argument(
        "--report",
        type=Path,
        default=None,
        help="Optional path to save the deterministic JSON report atomically",
    )
    ap.add_argument("--n-fft", type=int, default=DetectionConfig.n_fft)
    ap.add_argument("--hop", type=int, default=DetectionConfig.hop)
    ap.add_argument(
        "--active-threshold-dbfs",
        type=float,
        default=DetectionConfig.active_threshold_dbfs,
    )
    ap.add_argument(
        "--rolling-window-s",
        type=float,
        default=DetectionConfig.rolling_window_s,
    )
    ap.add_argument("--t-high", type=float, default=DetectionConfig.t_high)
    ap.add_argument("--t-low", type=float, default=DetectionConfig.t_low)
    ap.add_argument("--min-gap-ms", type=float, default=DetectionConfig.min_gap_ms)
    ap.add_argument(
        "--min-duration-ms",
        type=float,
        default=DetectionConfig.min_duration_ms,
    )
    ap.add_argument("--pad-ms", type=float, default=DetectionConfig.pad_ms)
    ap.add_argument(
        "--crossfade-ms",
        type=float,
        default=RestoreConfig.crossfade_ms,
    )
    ap.add_argument(
        "--rms-match-max-db",
        type=float,
        default=RestoreConfig.rms_match_max_db,
    )
    ap.add_argument(
        "--rms-neighbor-ms",
        type=float,
        default=RestoreConfig.rms_neighbor_ms,
    )
    ap.add_argument(
        "--apollo-config",
        type=Path,
        default=None,
        help="Optional local Apollo YAML config path override",
    )
    ap.add_argument(
        "--apollo-ckpt",
        type=Path,
        default=None,
        help="Optional local Apollo checkpoint path override",
    )
    ap.add_argument(
        "--apollo-model-dir",
        type=Path,
        default=None,
        help="Optional model cache directory for default Apollo files",
    )
    ap.add_argument(
        "--apollo-overlap",
        type=int,
        default=None,
        help="Optional overlap factor for Apollo MSST demix inference",
    )
    ap.add_argument(
        "--apollo-device",
        type=str,
        default=None,
        help="Optional PyTorch device override for Apollo (e.g. cuda:0, cpu)",
    )
    return ap.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    det_cfg = DetectionConfig(
        n_fft=args.n_fft,
        hop=args.hop,
        active_threshold_dbfs=args.active_threshold_dbfs,
        rolling_window_s=args.rolling_window_s,
        t_high=args.t_high,
        t_low=args.t_low,
        min_gap_ms=args.min_gap_ms,
        min_duration_ms=args.min_duration_ms,
        pad_ms=args.pad_ms,
    )
    res_cfg = RestoreConfig(
        crossfade_ms=args.crossfade_ms,
        rms_match_max_db=args.rms_match_max_db,
        rms_neighbor_ms=args.rms_neighbor_ms,
    )
    instruments = _parse_instruments_arg(args.instruments)
    report = run_restoration(
        song_dir=args.song_dir,
        instruments=instruments,
        mode=args.mode,
        output_dir=args.output_dir,
        report_path=args.report,
        detection_config=det_cfg,
        restore_config=res_cfg,
        apollo_config=args.apollo_config,
        apollo_ckpt=args.apollo_ckpt,
        apollo_model_dir=args.apollo_model_dir,
        apollo_overlap=args.apollo_overlap,
        apollo_device=args.apollo_device,
    )
    print(json.dumps(report, indent=2, sort_keys=True), flush=True)
    return 0 if report.get("passed", True) else 1


if __name__ == "__main__":
    raise SystemExit(main())
