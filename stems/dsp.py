#!/usr/bin/env python3
"""Pure NumPy/SciPy/soundfile DSP primitives, finalizer, and 5-Hard-Gate verifier.

Zero PyTorch or audio-separator imports so CI can run the full DSP test suite
on CPU without CUDA dependencies.
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
from typing import Any

import numpy as np
import soundfile as sf
from scipy import ndimage, signal

SAMPLE_RATE = 48000
MODEL_SR_44K = 44100
PRE_SCALE_DBFS = -3.0
PRE_SCALE_LIN = 10.0 ** (PRE_SCALE_DBFS / 20.0)
TARGET_TP_DBTP = -1.01
TARGET_TP_LIN = 0.999 * (10.0 ** (-1.0 / 20.0))

INSTRUMENTS = ("bass", "guitar", "vocals", "drums")
MIX_ORDER = (
    "full",
    "bass",
    "no_bass",
    "guitar",
    "no_guitar",
    "vocals",
    "no_vocals",
    "drums",
    "no_drums",
)


def dbfs(val: float) -> float:
    """Convert linear amplitude to dBFS, floored at -120.0."""
    return -120.0 if val <= 1e-6 else float(20.0 * math.log10(val))


def rms_db(x: np.ndarray) -> float:
    """Compute RMS level of an array in dBFS."""
    arr = np.asarray(x)
    if arr.size == 0:
        return -120.0
    return dbfs(float(np.sqrt(np.mean(arr.astype(np.float64) ** 2))))


def peak_val(x: np.ndarray) -> float:
    """Return peak absolute sample value."""
    arr = np.asarray(x)
    return float(np.max(np.abs(arr))) if arr.size else 0.0


def avg_wave(*arrays: np.ndarray) -> np.ndarray:
    """Average waveforms in float64 precision and return float32."""
    if not arrays:
        raise ValueError("Pass at least one array to avg_wave")
    shape0 = np.asarray(arrays[0]).shape
    acc = np.zeros(shape0, dtype=np.float64)
    for a in arrays:
        arr = np.asarray(a)
        if arr.shape != shape0:
            raise ValueError(f"Shape mismatch: {arr.shape} != {shape0}")
        acc += arr.astype(np.float64)
    return (acc / float(len(arrays))).astype(np.float32)


def resample_array(
    x: np.ndarray,
    sr_in: int,
    sr_out: int,
    target_len: int | None = None,
) -> np.ndarray:
    """Boundary-hardened linear-phase rational polyphase resampler along axis 0."""
    if sr_in <= 0 or sr_out <= 0:
        raise ValueError(f"Sample rates must be positive: sr_in={sr_in}, sr_out={sr_out}")
    arr = np.asarray(x, dtype=np.float32)
    if arr.size == 0 or sr_in == sr_out:
        out = arr.astype(np.float32, copy=False)
    elif sr_in == SAMPLE_RATE and sr_out == MODEL_SR_44K:
        out = signal.resample_poly(arr, 147, 160, axis=0, padtype="line").astype(np.float32)
    elif sr_in == MODEL_SR_44K and sr_out == SAMPLE_RATE:
        out = signal.resample_poly(arr, 160, 147, axis=0, padtype="line").astype(np.float32)
    else:
        g = math.gcd(sr_out, sr_in)
        out = signal.resample_poly(
            arr, sr_out // g, sr_in // g, axis=0, padtype="line"
        ).astype(np.float32)

    if target_len is not None:
        if len(out) > target_len:
            out = out[:target_len]
        elif len(out) < target_len:
            pad_shape = (target_len - len(out),) + out.shape[1:]
            pad = np.zeros(pad_shape, dtype=np.float32)
            out = np.concatenate([out, pad], axis=0)
    return out


def _validate_stft_inputs(arrays: list[np.ndarray] | tuple[np.ndarray, ...], min_count: int) -> tuple[int, int]:
    if len(arrays) < min_count:
        raise ValueError(f"Pass at least {min_count} arrays")
    first = np.asarray(arrays[0])
    if first.ndim != 2:
        raise ValueError(f"Expected 2D (samples, channels) arrays, got shape {first.shape}")
    for a in arrays[1:]:
        arr = np.asarray(a)
        if arr.shape != first.shape:
            raise ValueError(f"Shape mismatch: {arr.shape} != {first.shape}")
    return first.shape[0], first.shape[1]


def _istft_to_len(
    z: np.ndarray,
    win: np.ndarray,
    n_fft: int,
    hop: int,
    sr: int,
    target_len: int,
) -> np.ndarray:
    _, rec = signal.istft(
        z,
        fs=sr,
        window=win,
        nperseg=n_fft,
        noverlap=n_fft - hop,
        input_onesided=True,
        boundary=True,
    )
    if len(rec) >= target_len:
        return rec[:target_len].astype(np.float32)
    out = np.zeros(target_len, dtype=np.float32)
    out[: len(rec)] = rec.astype(np.float32)
    return out


STFT_BLOCK_SECONDS = 30.0


def _stft_blend_channel_blocked(
    arrays: list[np.ndarray] | tuple[np.ndarray, ...],
    ch: int,
    target_len: int,
    win: np.ndarray,
    n_fft: int,
    hop: int,
    sr: int,
    halo_samples: int,
    block_samples: int,
    blend_fn,
) -> np.ndarray:
    """Apply a channel-wise STFT blend in overlapped time blocks to bound host RAM."""
    if target_len <= block_samples:
        slices = [np.asarray(a, dtype=np.float32)[:, ch] for a in arrays]
        return blend_fn(slices, target_len)

    out = np.empty(target_len, dtype=np.float32)
    # Align block boundaries and halo to exact multiples of hop so every STFT
    # frame lands on the identical sample grid as the full-signal STFT.
    step = max(hop, (block_samples // hop) * hop)
    halo = max(hop, ((halo_samples + hop - 1) // hop) * hop)
    for start in range(0, target_len, step):
        end = min(target_len, start + step)
        blk_start = max(0, start - halo)
        blk_end = min(target_len, end + halo)
        slices = [np.asarray(a[blk_start:blk_end, ch], dtype=np.float32) for a in arrays]
        blk_out = blend_fn(slices, blk_end - blk_start)
        keep_start = start - blk_start
        keep_end = keep_start + (end - start)
        out[start:end] = blk_out[keep_start:keep_end]
    return out


def smooth_softmax_stft_n(
    arrays: list[np.ndarray] | tuple[np.ndarray, ...],
    power: float = 3.0,
    n_fft: int = 4096,
    hop: int = 1024,
    sigma: tuple[float, float] = (1.0, 1.5),
    sr: int = SAMPLE_RATE,
    _block_samples: int | None = None,
) -> np.ndarray:
    """Numerically stabilized log-space N-way Gaussian-smoothed soft-max STFT blend."""
    target_len, n_ch = _validate_stft_inputs(arrays, min_count=2)
    win = np.hanning(n_fft).astype(np.float32)
    eps = 1e-7
    block_samples = (
        int(_block_samples)
        if _block_samples is not None
        else max(4 * n_fft, int(round(STFT_BLOCK_SECONDS * sr)))
    )
    halo_samples = max(4 * n_fft, (int(math.ceil(4.0 * max(sigma))) + 4) * hop + n_fft)
    out = np.empty((target_len, n_ch), dtype=np.float32)

    def _blend(slices: list[np.ndarray], blk_len: int) -> np.ndarray:
        zs = [
            signal.stft(
                s,
                fs=sr,
                window=win,
                nperseg=n_fft,
                noverlap=n_fft - hop,
                boundary="zeros",
                padded=True,
            )[2]
            for s in slices
        ]
        log_ws = [
            power
            * np.log(
                np.maximum(ndimage.gaussian_filter(np.abs(z).astype(np.float64), sigma=sigma), 0.0)
                + eps
            )
            for z in zs
        ]
        log_w_stack = np.stack(log_ws, axis=0)
        log_w_stack -= np.max(log_w_stack, axis=0, keepdims=True)
        ws = np.exp(log_w_stack)
        ws /= np.sum(ws, axis=0, keepdims=True)
        z_out = np.zeros_like(zs[0], dtype=np.complex64)
        for k, z in enumerate(zs):
            z_out += ws[k].astype(np.float32) * z
        return _istft_to_len(z_out, win, n_fft, hop, sr, blk_len)

    for ch in range(n_ch):
        out[:, ch] = _stft_blend_channel_blocked(
            arrays, ch, target_len, win, n_fft, hop, sr, halo_samples, block_samples, _blend
        )
    if not np.all(np.isfinite(out)):
        raise ValueError("Non-finite value in smooth_softmax_stft_n")
    return out


def smooth_softmax_stft(
    a: np.ndarray,
    b: np.ndarray,
    power: float = 3.0,
    n_fft: int = 4096,
    hop: int = 1024,
    sigma: tuple[float, float] = (1.0, 1.5),
    sr: int = SAMPLE_RATE,
) -> np.ndarray:
    """Two-way Gaussian-smoothed soft-max complex STFT blend."""
    return smooth_softmax_stft_n(
        [a, b], power=power, n_fft=n_fft, hop=hop, sigma=sigma, sr=sr
    )


def median_fft_magnitude(
    *arrays: np.ndarray,
    n_fft: int = 4096,
    hop: int = 1024,
    sr: int = SAMPLE_RATE,
    _block_samples: int | None = None,
) -> np.ndarray:
    """True magnitude-ordered odd-N complex STFT median (avoids lexicographic np.median)."""
    target_len, n_ch = _validate_stft_inputs(arrays, min_count=3)
    if len(arrays) % 2 == 0:
        raise ValueError(f"Pass an odd number >= 3 arrays, got {len(arrays)}")
    win = np.hanning(n_fft).astype(np.float32)
    mid = len(arrays) // 2
    block_samples = (
        int(_block_samples)
        if _block_samples is not None
        else max(4 * n_fft, int(round(STFT_BLOCK_SECONDS * sr)))
    )
    halo_samples = 4 * n_fft
    out = np.empty((target_len, n_ch), dtype=np.float32)

    def _blend(slices: list[np.ndarray], blk_len: int) -> np.ndarray:
        zs = [
            signal.stft(
                s,
                fs=sr,
                window=win,
                nperseg=n_fft,
                noverlap=n_fft - hop,
                boundary="zeros",
                padded=True,
            )[2]
            for s in slices
        ]
        stack = np.stack(zs, axis=0)
        order = np.argsort(np.abs(stack), axis=0)
        z_med = np.take_along_axis(stack, order[mid : mid + 1], axis=0)[0]
        return _istft_to_len(z_med, win, n_fft, hop, sr, blk_len)

    for ch in range(n_ch):
        out[:, ch] = _stft_blend_channel_blocked(
            arrays, ch, target_len, win, n_fft, hop, sr, halo_samples, block_samples, _blend
        )
    return out


def true_peak_4x(x: np.ndarray) -> float:
    """Estimate 4x-oversampled inter-sample true peak amplitude."""
    arr = np.asarray(x, dtype=np.float32)
    if arr.size == 0:
        return 0.0
    up = signal.resample_poly(arr, 4, 1, axis=0, padtype="line")
    return float(np.max(np.abs(up)))


def prescale_audio(full: np.ndarray) -> tuple[np.ndarray, float]:
    """Linearly pre-scale inputs peaking above PRE_SCALE_LIN (-3.0 dBFS)."""
    arr = np.asarray(full, dtype=np.float32)
    pk = peak_val(arr)
    if pk > PRE_SCALE_LIN:
        pre_scale = float(PRE_SCALE_LIN / pk)
        work_full = (arr * pre_scale).astype(np.float32)
    else:
        pre_scale = 1.0
        work_full = arr.astype(np.float32, copy=False)
    return work_full, pre_scale


def tpdf_dither_16(
    x: np.ndarray,
    rng: np.random.Generator | None = None,
) -> np.ndarray:
    """Apply 1-LSB triangular PDF dither for PCM_16 quantization and clamp safely."""
    gen = np.random.default_rng() if rng is None else rng
    arr = np.asarray(x, dtype=np.float64)
    dither = (gen.random(arr.shape) - gen.random(arr.shape)) / 32768.0
    return np.clip(arr + dither, -1.0, 32767.0 / 32768.0).astype(np.float32)


def write_flac_16_dithered(
    path: Path | str,
    data: np.ndarray,
    sr: int = SAMPLE_RATE,
    rng: np.random.Generator | None = None,
) -> dict[str, Any]:
    """Atomically write TPDF-dithered PCM_16 FLAC and return stats read back from disk."""
    dest = Path(path)
    dest.parent.mkdir(parents=True, exist_ok=True)
    dithered = tpdf_dither_16(data, rng=rng)
    tmp = dest.with_suffix(".tmp.flac")
    tmp.unlink(missing_ok=True)
    try:
        sf.write(str(tmp), dithered, sr, format="FLAC", subtype="PCM_16")
        tmp.replace(dest)
    except Exception:
        tmp.unlink(missing_ok=True)
        raise

    disk, disk_sr = sf.read(str(dest), dtype="float32", always_2d=True)
    pk = peak_val(disk)
    tp = true_peak_4x(disk)
    return {
        "duration": round(len(disk) / disk_sr, 3),
        "peak_dbfs": round(dbfs(pk), 2),
        "true_peak_dbtp": round(dbfs(tp), 2),
        "rms_dbfs": round(rms_db(disk), 2),
        "clips": int(np.sum(np.abs(disk) >= 0.9999)),
        "size_mb": round(dest.stat().st_size / (1024 * 1024), 2),
    }


def finalize_mixes_from_npy(
    song_dir: Path | str,
    mix_npy_paths: dict[str, Path | str],
    pre_scale: float,
    sr: int = SAMPLE_RATE,
    rng: np.random.Generator | None = None,
) -> tuple[dict[str, dict[str, Any]], dict[str, Any]]:
    """Two-pass streaming finalizer applying one shared <= TARGET_TP_LIN gain across all mixes."""
    if not mix_npy_paths:
        raise ValueError("mix_npy_paths must not be empty")
    if pre_scale <= 0.0:
        raise ValueError(f"pre_scale must be positive, got {pre_scale}")

    out_dir = Path(song_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    ordered_keys = [k for k in MIX_ORDER if k in mix_npy_paths] + [
        k for k in mix_npy_paths if k not in MIX_ORDER
    ]

    # Pass 1: stream each .npy, undo pre_scale, find global max 4x true peak.
    global_tp = 0.0
    for name in ordered_keys:
        arr = np.load(str(mix_npy_paths[name])).astype(np.float64, copy=False)
        nominal = (arr / pre_scale).astype(np.float32)
        tp = true_peak_4x(nominal)
        if tp > global_tp:
            global_tp = tp
        del arr, nominal

    shared_gain = float(TARGET_TP_LIN / global_tp) if global_tp > TARGET_TP_LIN else 1.0
    scale_factor = shared_gain / pre_scale

    # Pass 2: apply the single shared gain identically and write dithered PCM_16 FLACs atomically.
    gen = np.random.default_rng() if rng is None else rng
    mix_stats: dict[str, dict[str, Any]] = {}
    for name in ordered_keys:
        arr = np.load(str(mix_npy_paths[name])).astype(np.float64, copy=False)
        scaled = (arr * scale_factor).astype(np.float32)
        del arr
        mix_stats[name] = write_flac_16_dithered(
            out_dir / f"{name}.flac", scaled, sr=sr, rng=gen
        )
        del scaled

    max_tp_after_dbtp = max(v["true_peak_dbtp"] for v in mix_stats.values())
    telemetry = {
        "pre_scale": float(pre_scale),
        "pre_scale_db": round(dbfs(pre_scale), 4),
        "shared_gain": shared_gain,
        "shared_gain_db": round(dbfs(shared_gain), 4),
        "global_tp_before_dbtp": round(dbfs(global_tp), 2),
        "max_true_peak_dbtp": round(max_tp_after_dbtp, 2),
    }
    return mix_stats, telemetry


def lag_samples(ref: np.ndarray, sig: np.ndarray, max_lag: int = 2048) -> int:
    """Return signed sample lag of sig relative to ref via FFT cross-correlation."""
    if rms_db(sig) < -80.0 or rms_db(ref) < -80.0:
        return 0
    r_arr = np.asarray(ref, dtype=np.float64)
    s_arr = np.asarray(sig, dtype=np.float64)
    r = r_arr.mean(axis=1) if r_arr.ndim == 2 else r_arr
    s = s_arr.mean(axis=1) if s_arr.ndim == 2 else s_arr
    r = r - np.mean(r)
    s = s - np.mean(s)
    eff_max_lag = min(max_lag, len(r) - 1, len(s) - 1)
    if eff_max_lag <= 0 or float(np.dot(r, r)) <= 1e-18 or float(np.dot(s, s)) <= 1e-18:
        return 0
    n = 1 << int(math.ceil(math.log2(len(r) + len(s))))
    cc = np.fft.irfft(np.fft.rfft(s, n=n) * np.conj(np.fft.rfft(r, n=n)), n=n)
    win = np.concatenate([cc[-eff_max_lag:], cc[: eff_max_lag + 1]])
    return int(np.argmax(np.abs(win))) - eff_max_lag


def _fit_gain_db(gain: float) -> float:
    return 120.0 if gain <= 0.0 else float(20.0 * math.log10(gain))


def _pair_best_fit_gain_db(
    full: np.ndarray,
    iso: np.ndarray,
    no_iso: np.ndarray,
) -> float:
    """Estimate worst scalar gain mismatch (dB) between full and (iso, no_iso)."""
    full_f = full.astype(np.float64).ravel()
    iso_f = iso.astype(np.float64).ravel()
    no_f = no_iso.astype(np.float64).ravel()
    recon_f = iso_f + no_f

    candidates: list[float] = []
    if rms_db(recon_f) > -60.0 and rms_db(full_f) > -60.0:
        rr = float(np.dot(recon_f, recon_f))
        if rr > 1e-18:
            g_sum = float(np.dot(full_f, recon_f) / rr)
            candidates.append(_fit_gain_db(g_sum))

    if rms_db(iso_f) > -60.0 and rms_db(no_f) > -60.0:
        a = float(np.dot(iso_f, iso_f))
        b = float(np.dot(no_f, no_f))
        c = float(np.dot(iso_f, no_f))
        det = a * b - c * c
        if det > 1e-6 * a * b:
            rhs1 = float(np.dot(iso_f, full_f))
            rhs2 = float(np.dot(no_f, full_f))
            g_iso = (b * rhs1 - c * rhs2) / det
            g_no = (-c * rhs1 + a * rhs2) / det
            candidates.append(_fit_gain_db(g_iso))
            candidates.append(_fit_gain_db(g_no))

    if not candidates:
        return 0.0
    return max(candidates, key=abs)


def verify_song_mixes(
    song_dir: Path | str,
    expected_duration: float | None = None,
) -> dict[str, Any]:
    """Read all 9 persisted FLACs from disk and validate all 5 Hard Gates."""
    root = Path(song_dir)
    failures: list[str] = []
    missing_files: list[str] = []
    mixes_meta: dict[str, dict[str, Any]] = {}
    arrays: dict[str, np.ndarray] = {}
    max_tp_lin = 0.0
    total_clips = 0
    sample_counts: set[int] = set()
    sample_rates: set[int] = set()
    channel_counts: set[int] = set()

    for name in MIX_ORDER:
        filename = f"{name}.flac"
        path = root / filename
        if not path.is_file():
            missing_files.append(filename)
            failures.append(f"Missing {filename}")
            continue
        try:
            arr, sr = sf.read(str(path), dtype="float32", always_2d=True)
        except Exception as exc:
            failures.append(f"Failed to read {filename}: {exc}")
            continue
        arrays[name] = arr
        sample_counts.add(len(arr))
        sample_rates.add(int(sr))
        channel_counts.add(int(arr.shape[1]))
        if sr != SAMPLE_RATE:
            failures.append(f"{filename} sample rate {sr} != {SAMPLE_RATE}")
        if arr.shape[1] != 2:
            failures.append(f"{filename} channel count {arr.shape[1]} != 2")
        pk = peak_val(arr)
        tp = true_peak_4x(arr)
        if tp > max_tp_lin:
            max_tp_lin = tp
        clips = int(np.sum(np.abs(arr) >= 0.9999))
        total_clips += clips
        mixes_meta[name] = {
            "sample_rate": int(sr),
            "channels": int(arr.shape[1]),
            "sample_count": int(len(arr)),
            "duration_s": round(len(arr) / sr, 3),
            "peak_dbfs": round(dbfs(pk), 2),
            "true_peak_dbtp": round(dbfs(tp), 2),
            "rms_dbfs": round(rms_db(arr), 2),
            "clips": clips,
            "size_mb": round(path.stat().st_size / (1024 * 1024), 2),
        }

    pairs: dict[str, dict[str, Any]] = {}
    max_abs_lag = 0
    max_residual_db = -120.0
    max_gain_mismatch_db = 0.0
    shapes_ok = (
        not missing_files
        and len(arrays) == len(MIX_ORDER)
        and len(sample_counts) == 1
        and sample_rates == {SAMPLE_RATE}
        and channel_counts == {2}
    )

    duration_s = round(next(iter(sample_counts)) / SAMPLE_RATE, 3) if len(sample_counts) == 1 else None
    duration_ok = True
    if expected_duration is not None:
        if duration_s is None or abs(duration_s - expected_duration) > 0.05:
            duration_ok = False
            failures.append(
                f"Duration {duration_s}s differs from expected {expected_duration}s by > 0.05s"
            )
    if not shapes_ok:
        if len(sample_counts) > 1:
            failures.append(f"Mismatched sample counts across mixes: {sorted(sample_counts)}")

    gate1_lag_ok = len(arrays) == len(MIX_ORDER)
    gate2_complement_ok = len(arrays) == len(MIX_ORDER) and len(sample_counts) == 1
    gate5_gain_ok = len(arrays) == len(MIX_ORDER) and len(sample_counts) == 1

    if "full" in arrays and len(sample_counts) == 1:
        full_arr = arrays["full"]
        full_rms = rms_db(full_arr)
        for inst in INSTRUMENTS:
            no_name = f"no_{inst}"
            if inst not in arrays or no_name not in arrays:
                gate1_lag_ok = False
                gate2_complement_ok = False
                gate5_gain_ok = False
                continue
            iso_arr = arrays[inst]
            no_arr = arrays[no_name]
            recon = iso_arr.astype(np.float64) + no_arr.astype(np.float64)
            residual_db = rms_db(full_arr.astype(np.float64) - recon)
            lag_recon = lag_samples(full_arr, recon)
            checked_lags = [lag_recon]
            if rms_db(no_arr) >= -60.0:
                checked_lags.append(lag_samples(full_arr, no_arr))
            iso_rms = rms_db(iso_arr)
            if iso_rms > -80.0 and iso_rms >= full_rms - 35.0:
                checked_lags.append(lag_samples(full_arr, iso_arr))
            inst_lag = max(checked_lags, key=abs)
            gain_db = _pair_best_fit_gain_db(full_arr, iso_arr, no_arr)

            max_abs_lag = max(max_abs_lag, abs(inst_lag))
            max_residual_db = max(max_residual_db, residual_db)
            max_gain_mismatch_db = max(max_gain_mismatch_db, abs(gain_db))

            if inst_lag != 0:
                gate1_lag_ok = False
                failures.append(f"Gate 1 lag failure for {inst}: {inst_lag} samples")
            if residual_db > -90.0:
                gate2_complement_ok = False
                failures.append(
                    f"Gate 2 complement residual for {inst}: {residual_db:.2f} dBFS (> -90.0)"
                )
            if abs(gain_db) > 0.01:
                gate5_gain_ok = False
                failures.append(
                    f"Gate 5 loudness mismatch for {inst}: {gain_db:+.4f} dB (|delta| > 0.01)"
                )

            pairs[inst] = {
                "lag_samples": inst_lag,
                "complement_residual_db": round(residual_db, 2),
                "best_fit_gain_db": round(gain_db, 4),
            }

    max_tp_dbtp_raw = dbfs(max_tp_lin)
    gate3_no_clips_ok = len(arrays) == len(MIX_ORDER) and total_clips == 0
    gate4_true_peak_ok = len(arrays) == len(MIX_ORDER) and max_tp_dbtp_raw <= -1.0
    gate5_ok = shapes_ok and duration_ok and gate5_gain_ok

    if len(arrays) == len(MIX_ORDER) and not gate3_no_clips_ok:
        failures.append(f"Gate 3 clip failure: {total_clips} samples >= 0.9999")
    if len(arrays) == len(MIX_ORDER) and not gate4_true_peak_ok:
        failures.append(f"Gate 4 true-peak failure: {max_tp_dbtp_raw:.2f} dBTP (> -1.0)")

    gates = {
        "gate1_lag_ok": gate1_lag_ok,
        "gate2_complement_ok": gate2_complement_ok,
        "gate3_no_clips_ok": gate3_no_clips_ok,
        "gate4_true_peak_ok": gate4_true_peak_ok,
        "gate5_loudness_and_duration_ok": gate5_ok,
    }
    passed = all(gates.values()) and not missing_files and not failures

    return {
        "song_dir": str(root),
        "passed": passed,
        "sample_rate": SAMPLE_RATE if sample_rates == {SAMPLE_RATE} else None,
        "sample_count": next(iter(sample_counts)) if len(sample_counts) == 1 else None,
        "duration_s": duration_s,
        "expected_duration_s": expected_duration,
        "missing_files": missing_files,
        "gates": gates,
        "max_abs_lag": max_abs_lag,
        "max_complement_residual_db": round(max_residual_db, 2),
        "total_clips": total_clips,
        "max_true_peak_dbtp": round(max_tp_dbtp_raw, 2),
        "max_gain_mismatch_db": round(max_gain_mismatch_db, 4),
        "pairs": pairs,
        "mixes": mixes_meta,
        "failures": failures,
    }


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Maple DSP utilities and 5-Hard-Gate song verifier")
    ap.add_argument(
        "--verify-song",
        nargs="+",
        type=Path,
        required=True,
        help="One or more song directories containing the 9 FLAC Audio Mixes",
    )
    ap.add_argument(
        "--expected-duration",
        type=float,
        default=None,
        help="Expected song duration in seconds (checked against each song)",
    )
    args = ap.parse_args(argv)

    reports = [
        verify_song_mixes(song_dir, expected_duration=args.expected_duration)
        for song_dir in args.verify_song
    ]
    if len(reports) == 1:
        output: dict[str, Any] = reports[0]
        all_ok = bool(reports[0]["passed"])
    else:
        all_ok = all(bool(r["passed"]) for r in reports)
        output = {"passed": all_ok, "songs": reports}
    print(json.dumps(output, indent=2), flush=True)
    return 0 if all_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
