#!/usr/bin/env python3
"""Reusable ZFTurbo MSST GPU inference runner for BIAS Stems.

Wraps models from ~/.local/share/bias-stems/msst behind a single context
manager that handles:
  - Atomic download of YAML configs and checkpoints into ~/.local/share/bias-stems/models/
  - Exact rational polyphase resampling (48k <-> 44.1k, or zero resampling for 48k models)
  - Unity-gain peak protection (scale down before inference if peak > 1.0, scale back after)
  - PyTorch 2.14 checkpoint loading (weights_only=False, wrapper/prefix unwrapping)
  - Safe CUDA AMP (bfloat16 default with fallback to float16/float32) & VRAM cleanup
"""

from __future__ import annotations

import argparse
import gc
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import soundfile as sf

try:
    import torch
except ImportError:  # pragma: no cover - allows zero-PyTorch CI imports of registry/re-exports
    torch = None

_SCRIPT_DIR = str(Path(__file__).resolve().parent)
if _SCRIPT_DIR not in sys.path:
    sys.path.insert(0, _SCRIPT_DIR)

from dsp import (  # noqa: E402
    MODEL_SR_44K,
    SAMPLE_RATE,
    lag_samples,
    resample_array,
    rms_db,
    smooth_softmax_stft as smooth_softmax_stft,
    smooth_softmax_stft_n as smooth_softmax_stft_n,
)

MSST_DIR = Path.home() / ".local/share/bias-stems/msst"
DEFAULT_MODEL_DIR = Path.home() / ".local/share/bias-stems/models"


def _ensure_msst_path() -> None:
    s = str(MSST_DIR)
    if s not in sys.path:
        sys.path.insert(0, s)


@dataclass(frozen=True)
class ModelSpec:
    key: str
    model_type: str
    yaml_filename: str
    ckpt_filename: str
    yaml_url: str | None
    ckpt_url: str | None
    default_overlap: int = 4
    default_amp_dtype: str = "bfloat16"


MODEL_REGISTRY: dict[str, ModelSpec] = {
    "sub_roformer_4stem": ModelSpec(
        key="sub_roformer_4stem",
        model_type="sub_roformer",
        yaml_filename="subroformer_base_4stem.yaml",
        ckpt_filename="sub_roformer_base_4stem.ckpt",
        yaml_url="https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.23/subroformer_base_4stem.yaml",
        ckpt_url="https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.23/sub_roformer_base_4stem.ckpt",
        default_overlap=4,
        default_amp_dtype="float16",
    ),
    "bs_roformer_4stem": ModelSpec(
        key="bs_roformer_4stem",
        model_type="bs_roformer",
        yaml_filename="config_bs_roformer_384_8_2_485100.yaml",
        ckpt_filename="model_bs_roformer_ep_17_sdr_9.6568.ckpt",
        yaml_url="https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.12/config_bs_roformer_384_8_2_485100.yaml",
        ckpt_url="https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.12/model_bs_roformer_ep_17_sdr_9.6568.ckpt",
        default_overlap=4,
        default_amp_dtype="float16",
    ),
    "becruily_guitar": ModelSpec(
        key="becruily_guitar",
        model_type="mel_band_roformer",
        yaml_filename="config_guitar_becruily.yaml",
        ckpt_filename="becruily_guitar.ckpt",
        yaml_url="https://huggingface.co/becruily/mel-band-roformer-guitar/resolve/main/config_guitar_becruily.yaml",
        ckpt_url="https://huggingface.co/becruily/mel-band-roformer-guitar/resolve/main/becruily_guitar.ckpt",
        default_overlap=4,
        default_amp_dtype="float16",
    ),
    "mvsep_mega_53": ModelSpec(
        key="mvsep_mega_53",
        model_type="bs_roformer",
        yaml_filename="mvsep_mega_model_bs_roformer_53_stems.yaml",
        ckpt_filename="mvsep_mega_model_bs_roformer_53_stems_v1.ckpt",
        yaml_url="https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.21/mvsep_mega_model_bs_roformer_53_stems.yaml",
        ckpt_url="https://github.com/ZFTurbo/Music-Source-Separation-Training/releases/download/v1.0.21/mvsep_mega_model_bs_roformer_53_stems_v1.ckpt",
        default_overlap=4,
        default_amp_dtype="float16",
    ),
    "bs_roformer_sw": ModelSpec(
        key="bs_roformer_sw",
        model_type="bs_roformer",
        yaml_filename="BS-Roformer-SW.yaml",
        ckpt_filename="BS-Roformer-SW.ckpt",
        yaml_url="https://github.com/nomadkaraoke/python-audio-separator/releases/download/model-configs/BS-Roformer-SW.yaml",
        ckpt_url="https://github.com/nomadkaraoke/python-audio-separator/releases/download/model-configs/BS-Roformer-SW.ckpt",
        default_overlap=4,
        default_amp_dtype="float16",
    ),
}


def download_atomic(url: str, dest: Path) -> Path:
    """Download URL to dest atomically using curl -fSL."""
    if dest.is_file() and dest.stat().st_size > 0:
        return dest
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".tmp")
    tmp.unlink(missing_ok=True)
    print(f"Downloading {dest.name} ...", flush=True)
    try:
        subprocess.run(
            ["curl", "-fSL", "--retry", "3", "--retry-delay", "2", "-o", str(tmp), url],
            check=True,
        )
        if tmp.stat().st_size == 0:
            raise RuntimeError(f"Downloaded empty file from {url}")
        tmp.replace(dest)
    except Exception:
        tmp.unlink(missing_ok=True)
        raise
    mb = dest.stat().st_size / (1024 * 1024)
    print(f"  saved {dest.name} ({mb:.1f} MB)", flush=True)
    return dest


def ensure_model_files(model_key: str, model_dir: Path = DEFAULT_MODEL_DIR) -> tuple[ModelSpec, Path, Path]:
    if model_key not in MODEL_REGISTRY:
        raise KeyError(f"Unknown MSST model '{model_key}'. Available: {sorted(MODEL_REGISTRY)}")
    spec = MODEL_REGISTRY[model_key]
    yaml_path = model_dir / spec.yaml_filename
    ckpt_path = model_dir / spec.ckpt_filename
    if not yaml_path.is_file():
        if not spec.yaml_url:
            raise FileNotFoundError(f"Missing local config: {yaml_path}")
        download_atomic(spec.yaml_url, yaml_path)
    if not ckpt_path.is_file():
        if not spec.ckpt_url:
            raise FileNotFoundError(f"Missing local checkpoint: {ckpt_path}")
        download_atomic(spec.ckpt_url, ckpt_path)
    return spec, yaml_path, ckpt_path


def _clean_state_dict(raw_ckpt: object) -> dict:
    _ensure_msst_path()
    from utils.model_utils import strip_compile_prefix, unwrap_release_checkpoint

    sd = raw_ckpt
    if isinstance(sd, dict):
        if "state" in sd:
            sd = sd["state"]
        if "state_dict" in sd:
            sd = sd["state_dict"]
        if "model_state_dict" in sd:
            sd = sd["model_state_dict"]
    sd = unwrap_release_checkpoint(sd)
    sd = strip_compile_prefix(sd)
    if isinstance(sd, dict) and any(k.startswith("module.") for k in sd):
        sd = {k[len("module.") :] if k.startswith("module.") else k: v for k, v in sd.items()}
    return sd


class _SelectStemsWrapper:
    """Slice multi-stem model output (B, S, C, T) to kept stem indices on-device before demix accumulation."""

    def __init__(self, inner: object, indices: list[int]) -> None:
        self._inner = inner
        self._indices = indices

    def __call__(self, x: object) -> object:
        out = self._inner(x)
        if getattr(out, "ndim", 0) == 4 and out.shape[1] > len(self._indices):
            return out[:, self._indices]
        return out


class MSSTModel:
    """Context manager to load one MSST model on CUDA and free VRAM cleanly."""

    def __init__(
        self,
        model_key: str,
        model_dir: Path = DEFAULT_MODEL_DIR,
        num_overlap: int | None = None,
        use_amp: bool = True,
        amp_dtype: str | None = None,
        device: str | None = None,
        pbar: bool = False,
    ) -> None:
        if torch is None:
            raise ImportError("PyTorch is required to instantiate MSSTModel")
        self.model_key = model_key
        self.model_dir = Path(model_dir)
        self.num_overlap = num_overlap
        self.use_amp = use_amp
        self.amp_dtype = amp_dtype
        self.device_str = device or ("cuda:0" if torch.cuda.is_available() else "cpu")
        self.pbar = pbar

        self.spec: ModelSpec | None = None
        self.config = None
        self.model: torch.nn.Module | None = None
        self.model_type: str = ""
        self.model_sr: int = MODEL_SR_44K
        self.device = torch.device(self.device_str)

    def __enter__(self) -> "MSSTModel":
        _ensure_msst_path()
        from utils.settings import get_model_from_config

        spec, yaml_path, ckpt_path = ensure_model_files(self.model_key, self.model_dir)
        self.spec = spec

        torch.backends.cudnn.benchmark = True
        model, config = get_model_from_config(spec.model_type, str(yaml_path))
        self.model_type = str(getattr(config.training, "model_type", spec.model_type))
        self.model_sr = int(getattr(config.audio, "sample_rate", MODEL_SR_44K))

        if not hasattr(config, "inference") or config.inference is None:
            from ml_collections import ConfigDict
            config.inference = ConfigDict()
        config.inference.num_overlap = int(
            self.num_overlap if self.num_overlap is not None else spec.default_overlap
        )
        config.inference.batch_size = 1
        # Lock 5.0 s chunk size for Mega 53-stem as a 12 GB VRAM guardrail
        if self.model_key == "mvsep_mega_53":
            config.inference.chunk_size = 220500
        # Ensure training.use_amp and training.amp_dtype match our request
        use_amp_eff = bool(self.use_amp and self.device.type == "cuda")
        config.training.use_amp = use_amp_eff
        config.training.amp_dtype = self.amp_dtype or spec.default_amp_dtype

        raw_ckpt = torch.load(str(ckpt_path), weights_only=False, map_location="cpu")
        sd = _clean_state_dict(raw_ckpt)
        del raw_ckpt

        # Some older checkpoints store extra buffers or omit non-persistent caches.
        missing, unexpected = model.load_state_dict(sd, strict=False)
        del sd
        if missing:
            print(f"  [{self.model_key}] missing keys ({len(missing)}): {missing[:5]}", flush=True)
        if unexpected:
            print(f"  [{self.model_key}] unexpected keys ({len(unexpected)}): {unexpected[:5]}", flush=True)

        model.eval()
        model.to(self.device)
        self.model = model
        self.config = config
        print(
            f"Loaded {self.model_key} (type={self.model_type}, sr={self.model_sr}, "
            f"overlap={config.inference.num_overlap}, amp={config.training.use_amp}/{config.training.amp_dtype})",
            flush=True,
        )
        return self

    def __exit__(self, exc_type, exc, tb) -> None:
        if self.model is not None:
            try:
                self.model.cpu()
            except Exception:
                pass
            del self.model
            self.model = None
        self.config = None
        gc.collect()
        if torch.cuda.is_available():
            torch.cuda.empty_cache()

    def separate_array(
        self,
        audio_48k: np.ndarray,
        keep_stems: set[str] | None = None,
    ) -> dict[str, np.ndarray]:
        """Separate (N, 2) float32 48 kHz audio -> dict[stem_name_lower, (N, 2) float32 48 kHz].

        If keep_stems is given, only those lowercased stem names are resampled and
        returned, cutting peak RAM sharply on long songs.
        """
        _ensure_msst_path()
        from utils.model_utils import demix

        if self.model is None or self.config is None:
            raise RuntimeError("MSSTModel must be used inside a 'with' block")

        arr = np.asarray(audio_48k, dtype=np.float32)
        if arr.ndim == 1:
            arr = np.stack([arr, arr], axis=1)
        elif arr.shape[1] == 1:
            arr = np.concatenate([arr, arr], axis=1)
        target_len = arr.shape[0]

        # Unity-gain safety: keep peak <= 1.0 before model input
        pk = float(np.max(np.abs(arr))) if arr.size else 0.0
        if pk > 1.0:
            scale_in = 0.966 / pk
            arr_in = (arr * scale_in).astype(np.float32)
            scale_back = pk / 0.966
        else:
            arr_in = arr
            scale_back = 1.0

        mix_sr = resample_array(arr_in, SAMPLE_RATE, self.model_sr)
        mix_ct = mix_sr.T.copy()  # MSST expects (channels, time)

        attempts: list[tuple[bool, str]] = []
        primary = (bool(self.config.training.use_amp), str(self.config.training.amp_dtype))
        attempts.append(primary)
        if primary[0] and self.device.type == "cuda":
            alt = "float16" if primary[1] == "bfloat16" else "bfloat16"
            attempts.append((True, alt))
            attempts.append((False, "float32"))

        want = {s.strip().lower() for s in keep_stems} if keep_stems is not None else None
        target_inst = getattr(self.config.training, "target_instrument", None)
        orig_instruments = list(getattr(self.config.training, "instruments", []) or [])
        demix_model: object = self.model
        filtered_instruments = orig_instruments
        if want is not None and not target_inst and len(orig_instruments) > 1:
            keep_indices = [
                i for i, name in enumerate(orig_instruments) if str(name).strip().lower() in want
            ]
            if 0 < len(keep_indices) < len(orig_instruments):
                demix_model = _SelectStemsWrapper(self.model, keep_indices)
                filtered_instruments = [orig_instruments[i] for i in keep_indices]

        last_err: Exception | None = None
        waveforms = None
        try:
            self.config.training.instruments = filtered_instruments
            for use_amp_try, dtype_try in attempts:
                self.config.training.use_amp = use_amp_try
                if dtype_try in ("float16", "bfloat16"):
                    self.config.training.amp_dtype = dtype_try
                try:
                    waveforms = demix(
                        self.config,
                        demix_model,
                        mix_ct,
                        self.device,
                        model_type=self.model_type,
                        pbar=self.pbar,
                    )
                    break
                except torch.cuda.OutOfMemoryError:
                    raise
                except Exception as e:
                    last_err = e
                    print(
                        f"  [{self.model_key}] demix failed with amp={use_amp_try}/{dtype_try}: "
                        f"{type(e).__name__}: {e}; trying fallback...",
                        flush=True,
                    )
                    if torch.cuda.is_available():
                        torch.cuda.empty_cache()
        finally:
            self.config.training.instruments = orig_instruments

        if waveforms is None:
            assert last_err is not None
            raise last_err

        del mix_sr, mix_ct
        if arr_in is not arr:
            del arr_in

        out: dict[str, np.ndarray] = {}
        for k in list(waveforms.keys()):
            v = waveforms.pop(k)
            key_l = k.strip().lower()
            if want is not None and key_l not in want:
                del v
                continue
            stem_tc = np.asarray(v, dtype=np.float32).T  # (time, channels)
            del v
            stem_48k = resample_array(stem_tc, self.model_sr, SAMPLE_RATE, target_len=target_len)
            del stem_tc
            if scale_back != 1.0:
                stem_48k = (stem_48k * scale_back).astype(np.float32)
            out[key_l] = stem_48k
        del waveforms
        gc.collect()
        return out


def smoke_test(model_keys: list[str], clip_path: Path, start_s: float, dur_s: float, overlap: int | None) -> int:
    if torch is None:
        raise ImportError("PyTorch is required to run smoke_test")
    start = int(round(start_s * SAMPLE_RATE))
    stop = int(round((start_s + dur_s) * SAMPLE_RATE))
    audio, sr = sf.read(str(clip_path), start=start, stop=stop, dtype="float32", always_2d=True)
    assert sr == SAMPLE_RATE
    print(f"Smoke test clip: {clip_path} [{start_s}..{start_s+dur_s}s] len={len(audio)} rms={rms_db(audio):.2f} dB", flush=True)

    for key in model_keys:
        print(f"\n--- Smoke test: {key} ---", flush=True)
        try:
            with MSSTModel(key, num_overlap=overlap) as m:
                stems = m.separate_array(audio)
                total = np.zeros_like(audio)
                non_silent = []
                for name, arr in sorted(stems.items()):
                    assert arr.shape == audio.shape, f"Shape mismatch {arr.shape} != {audio.shape}"
                    assert np.all(np.isfinite(arr)), f"Non-finite output in {key}:{name}"
                    r = rms_db(arr)
                    total += arr
                    if r > -55.0:
                        non_silent.append((name, r))
                lag_sum = lag_samples(audio, total)
                diff_db = rms_db(audio - total)
                print(
                    f"  total stems={len(stems)} sum_rms={rms_db(total):.2f} dB "
                    f"diff(full-sum)={diff_db:.2f} dB lag(sum)={lag_sum}",
                    flush=True,
                )
                for name, r in sorted(non_silent, key=lambda t: t[1], reverse=True):
                    print(f"    {name:20s} rms={r:6.2f} dB lag={lag_samples(audio, stems[name])}", flush=True)
        except torch.cuda.OutOfMemoryError as e:
            print(f"  OOM in {key}: {e}", flush=True)
            gc.collect()
            torch.cuda.empty_cache()
        except Exception as e:
            print(f"  ERROR in {key}: {type(e).__name__}: {e}", flush=True)
            return 1
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="MSST runner helper / downloader / smoke tester")
    ap.add_argument("--download", nargs="*", help="Model keys to download (or 'all')")
    ap.add_argument("--smoke-test", nargs="*", help="Model keys to smoke-test (or 'all')")
    ap.add_argument("--clip", type=Path, default=Path.home() / "Documents/BIAS-FX2/songs/my-medicine/full.flac")
    ap.add_argument("--start", type=float, default=65.0)
    ap.add_argument("--duration", type=float, default=5.0)
    ap.add_argument("--overlap", type=int, default=None)
    args = ap.parse_args()

    def expand(keys: list[str] | None) -> list[str]:
        if not keys:
            return []
        if keys == ["all"]:
            return list(MODEL_REGISTRY.keys())
        return keys

    for key in expand(args.download):
        ensure_model_files(key)

    smoke_keys = expand(args.smoke_test)
    if smoke_keys:
        return smoke_test(smoke_keys, args.clip, args.start, args.duration, args.overlap)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
