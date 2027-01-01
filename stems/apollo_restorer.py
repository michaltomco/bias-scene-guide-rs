#!/usr/bin/env python3
"""Isolated experimental MSST Apollo restoration backend for BIAS Stems.

Keeps experimental restoration models strictly separated from the locked
5-model production registry in ``msst_runner.MODEL_REGISTRY`` (ADR 0004).
Safe to import without PyTorch or MSST installed; heavy dependencies are
only required when instantiating and entering ``ApolloRestorer``.
"""

from __future__ import annotations

import gc
import sys
from dataclasses import dataclass
from pathlib import Path

import numpy as np

_SCRIPT_DIR = str(Path(__file__).resolve().parent)
if _SCRIPT_DIR not in sys.path:
    sys.path.insert(0, _SCRIPT_DIR)

from dsp import MODEL_SR_44K, SAMPLE_RATE, resample_array  # noqa: E402

torch = None


def _get_torch():
    """Lazily import torch so importing apollo_restorer never triggers PyTorch load."""
    global torch
    if torch is not None:
        return torch
    try:
        import torch as _torch
    except ImportError as exc:  # pragma: no cover - allows zero-PyTorch CI imports
        raise ImportError("PyTorch is required to instantiate ApolloRestorer") from exc
    torch = _torch
    return torch


MSST_DIR = Path.home() / ".local/share/bias-stems/msst"
DEFAULT_MODEL_DIR = Path.home() / ".local/share/bias-stems/models"


def _ensure_msst_path() -> None:
    s = str(MSST_DIR)
    if s not in sys.path:
        sys.path.insert(0, s)


@dataclass(frozen=True)
class RestorationModelSpec:
    """Metadata for an experimental restoration model outside production registry."""

    key: str
    model_type: str
    sample_rate: int
    chunk_size: int
    target_output_key: str
    yaml_filename: str
    ckpt_filename: str
    yaml_url: str | None
    ckpt_url: str | None
    default_overlap: int = 4
    default_amp_dtype: str = "float16"


EXPERIMENTAL_RESTORATION_REGISTRY: dict[str, RestorationModelSpec] = {
    "apollo": RestorationModelSpec(
        key="apollo",
        model_type="apollo",
        sample_rate=44100,
        chunk_size=132300,
        target_output_key="restored",
        yaml_filename="config_apollo.yaml",
        ckpt_filename="apollo_pytorch_model.bin",
        yaml_url="https://raw.githubusercontent.com/ZFTurbo/Music-Source-Separation-Training/main/configs/config_apollo.yaml",
        ckpt_url="https://huggingface.co/JusperLee/Apollo/resolve/main/pytorch_model.bin",
        default_overlap=4,
        default_amp_dtype="float16",
    ),
}


def _validate_override_paths(
    config_path: Path | str | None,
    ckpt_path: Path | str | None,
) -> None:
    if config_path is not None:
        cfg = Path(config_path)
        if not cfg.is_file():
            raise FileNotFoundError(f"Apollo config override not found: {cfg}")
    if ckpt_path is not None:
        ckpt = Path(ckpt_path)
        if not ckpt.is_file():
            raise FileNotFoundError(f"Apollo checkpoint override not found: {ckpt}")


def resolve_apollo_files(
    model_key: str = "apollo",
    model_dir: Path | str = DEFAULT_MODEL_DIR,
    config_path: Path | str | None = None,
    ckpt_path: Path | str | None = None,
) -> tuple[RestorationModelSpec, Path, Path]:
    """Resolve config and checkpoint paths for an experimental restoration model.

    Explicit ``config_path`` or ``ckpt_path`` overrides fail fast with
    ``FileNotFoundError`` when missing. When omitted, checks ``model_dir`` (and
    ``MSST_DIR / 'configs'`` for the YAML config) before downloading defaults
    via ``msst_runner.download_atomic``.
    """
    if model_key not in EXPERIMENTAL_RESTORATION_REGISTRY:
        raise KeyError(
            f"Unknown experimental restoration model '{model_key}'. "
            f"Available: {sorted(EXPERIMENTAL_RESTORATION_REGISTRY)}"
        )
    spec = EXPERIMENTAL_RESTORATION_REGISTRY[model_key]
    base_dir = Path(model_dir)

    _validate_override_paths(config_path=config_path, ckpt_path=ckpt_path)

    if config_path is not None:
        resolved_yaml = Path(config_path)
    else:
        model_yaml = base_dir / spec.yaml_filename
        msst_yaml = MSST_DIR / "configs" / spec.yaml_filename
        if model_yaml.is_file():
            resolved_yaml = model_yaml
        elif msst_yaml.is_file():
            resolved_yaml = msst_yaml
        else:
            if not spec.yaml_url:
                raise FileNotFoundError(f"Missing local config: {model_yaml}")
            import msst_runner

            resolved_yaml = msst_runner.download_atomic(spec.yaml_url, model_yaml)

    if ckpt_path is not None:
        resolved_ckpt = Path(ckpt_path)
    else:
        model_ckpt = base_dir / spec.ckpt_filename
        if model_ckpt.is_file():
            resolved_ckpt = model_ckpt
        else:
            if not spec.ckpt_url:
                raise FileNotFoundError(f"Missing local checkpoint: {model_ckpt}")
            import msst_runner

            resolved_ckpt = msst_runner.download_atomic(spec.ckpt_url, model_ckpt)

    return spec, resolved_yaml, resolved_ckpt


def _extract_restored_waveform(waveforms: dict, target_instrument: str | None) -> np.ndarray:
    if not waveforms:
        raise RuntimeError("Apollo demix returned empty waveforms dict")
    lowered = {str(k).strip().lower(): k for k in waveforms}
    if "restored" in lowered:
        key = lowered["restored"]
    elif target_instrument and str(target_instrument).strip().lower() in lowered:
        key = lowered[str(target_instrument).strip().lower()]
    elif len(waveforms) == 1:
        key = next(iter(waveforms.keys()))
    else:
        raise RuntimeError(
            "Apollo demix output missing 'restored' key; got keys: "
            f"{sorted(str(k) for k in waveforms)}"
        )
    return np.asarray(waveforms[key], dtype=np.float32)


def _ensure_stereo(arr: np.ndarray) -> np.ndarray:
    """Coerce mono (N,) or (N, 1) arrays to stereo (N, 2)."""
    if arr.ndim == 1:
        return np.stack([arr, arr], axis=1)
    if arr.shape[1] == 1:
        return np.concatenate([arr, arr], axis=1)
    return arr


class ApolloRestorer:
    """Context manager to load experimental MSST Apollo and restore 48 kHz segments."""

    def __init__(
        self,
        model_key: str = "apollo",
        model_dir: Path | str = DEFAULT_MODEL_DIR,
        ckpt_path: Path | str | None = None,
        config_path: Path | str | None = None,
        num_overlap: int | None = None,
        use_amp: bool = True,
        amp_dtype: str | None = None,
        device: str | None = None,
        pbar: bool = False,
    ) -> None:
        _validate_override_paths(config_path=config_path, ckpt_path=ckpt_path)
        torch_mod = _get_torch()
        self.model_key = model_key
        self.model_dir = Path(model_dir)
        self.ckpt_path = Path(ckpt_path) if ckpt_path is not None else None
        self.config_path = Path(config_path) if config_path is not None else None
        self.num_overlap = num_overlap
        self.use_amp = use_amp
        self.amp_dtype = amp_dtype
        self.device_str = device or ("cuda:0" if torch_mod.cuda.is_available() else "cpu")
        self.pbar = pbar

        self.spec: RestorationModelSpec | None = None
        self.config = None
        self.model = None
        self.model_type: str = ""
        self.model_sr: int = MODEL_SR_44K
        self.device = torch_mod.device(self.device_str)

    def __enter__(self) -> "ApolloRestorer":
        torch_mod = _get_torch()
        _ensure_msst_path()
        import msst_runner
        from utils.settings import get_model_from_config

        spec, yaml_path, ckpt_path = resolve_apollo_files(
            self.model_key,
            model_dir=self.model_dir,
            config_path=self.config_path,
            ckpt_path=self.ckpt_path,
        )
        self.spec = spec

        torch_mod.backends.cudnn.benchmark = True
        model, config = get_model_from_config(spec.model_type, str(yaml_path))
        self.model_type = str(getattr(config.training, "model_type", spec.model_type))
        self.model_sr = int(getattr(config.audio, "sample_rate", spec.sample_rate))

        if not hasattr(config, "inference") or config.inference is None:
            from ml_collections import ConfigDict

            config.inference = ConfigDict()
        config.inference.num_overlap = int(
            self.num_overlap if self.num_overlap is not None else spec.default_overlap
        )
        config.inference.batch_size = 1
        # Enforce 3.0 s Apollo chunk size (132300 @ 44.1 kHz) as a 12 GB VRAM guardrail.
        config.inference.chunk_size = int(spec.chunk_size)

        use_amp_eff = bool(self.use_amp and self.device.type == "cuda")
        config.training.use_amp = use_amp_eff
        config.training.amp_dtype = self.amp_dtype or spec.default_amp_dtype

        raw_ckpt = torch_mod.load(str(ckpt_path), weights_only=False, map_location="cpu")
        sd = msst_runner._clean_state_dict(raw_ckpt)
        del raw_ckpt

        missing, unexpected = model.load_state_dict(sd, strict=False)
        del sd
        if missing:
            print(
                f"  [{self.model_key}] missing keys ({len(missing)}): {missing[:5]}",
                flush=True,
            )
        if unexpected:
            print(
                f"  [{self.model_key}] unexpected keys ({len(unexpected)}): {unexpected[:5]}",
                flush=True,
            )

        model.eval()
        model.to(self.device)
        self.model = model
        self.config = config
        print(
            f"Loaded experimental {self.model_key} (type={self.model_type}, sr={self.model_sr}, "
            f"chunk={config.inference.chunk_size}, overlap={config.inference.num_overlap}, "
            f"amp={config.training.use_amp}/{config.training.amp_dtype})",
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
        if torch is not None and torch.cuda.is_available():
            torch.cuda.empty_cache()

    def restore_array(
        self,
        audio_48k: np.ndarray,
        sr: int = SAMPLE_RATE,
    ) -> np.ndarray:
        """Restore (N, 2) float32 48 kHz audio -> (N, 2) float32 48 kHz audio."""
        if sr != SAMPLE_RATE:
            raise ValueError(
                f"Expected {SAMPLE_RATE} Hz input audio, got {sr} Hz"
            )
        if self.model is None or self.config is None:
            raise RuntimeError("ApolloRestorer must be used inside a 'with' block")

        torch_mod = _get_torch()
        _ensure_msst_path()
        from utils.model_utils import demix

        arr = _ensure_stereo(np.asarray(audio_48k, dtype=np.float32))
        target_len = arr.shape[0]
        if target_len == 0:
            return arr.copy()

        # Unity-gain safety: keep peak <= 1.0 before model input.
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

        orig_use_amp = self.config.training.use_amp
        orig_amp_dtype = self.config.training.amp_dtype
        last_err: Exception | None = None
        waveforms = None
        for use_amp_try, dtype_try in attempts:
            self.config.training.use_amp = use_amp_try
            if dtype_try in ("float16", "bfloat16"):
                self.config.training.amp_dtype = dtype_try
            try:
                waveforms = demix(
                    self.config,
                    self.model,
                    mix_ct,
                    self.device,
                    model_type=self.model_type,
                    pbar=self.pbar,
                )
                break
            except torch_mod.cuda.OutOfMemoryError:
                self.config.training.use_amp = orig_use_amp
                self.config.training.amp_dtype = orig_amp_dtype
                raise
            except Exception as exc:
                last_err = exc
                print(
                    f"  [{self.model_key}] demix failed with amp={use_amp_try}/{dtype_try}: "
                    f"{type(exc).__name__}: {exc}; trying fallback...",
                    flush=True,
                )
                if torch_mod.cuda.is_available():
                    torch_mod.cuda.empty_cache()

        if waveforms is None:
            self.config.training.use_amp = orig_use_amp
            self.config.training.amp_dtype = orig_amp_dtype
            assert last_err is not None
            raise last_err

        target_inst = getattr(self.config.training, "target_instrument", None)
        restored_ct = _extract_restored_waveform(waveforms, target_inst)
        del waveforms, mix_sr, mix_ct
        if arr_in is not arr:
            del arr_in

        restored_tc = _ensure_stereo(restored_ct.T)

        restored_48k = resample_array(
            restored_tc, self.model_sr, SAMPLE_RATE, target_len=target_len
        )
        if scale_back != 1.0:
            restored_48k = (restored_48k * scale_back).astype(np.float32)
        if not np.all(np.isfinite(restored_48k)):
            raise RuntimeError("Apollo restoration produced non-finite samples")
        gc.collect()
        return restored_48k.astype(np.float32, copy=False)

    def __call__(
        self,
        audio_48k: np.ndarray,
        sample_rate: int = SAMPLE_RATE,
    ) -> np.ndarray:
        return self.restore_array(audio_48k, sr=sample_rate)
