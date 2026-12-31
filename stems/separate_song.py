#!/usr/bin/env python3
"""Download audio (or reuse full.flac) and render 9 lossless Audio Mixes on GPU.

Uses the isolated uv virtualenv at ~/.local/share/bias-stems/.venv with the
verified Phase 2 3-stage SOTA separation pipeline (--quality sota, default):
  Stage 1 (Vocals scrub on full):
    - BS-Roformer-Viperx-1297 (overlap=4) + MelBand Roformer Kim FT2 Bleedless (overlap=4)
    - 50/50 waveform average -> vocals; no_vocals = full - vocals
  Stage 2 (Bass & Drums on vocal-scrubbed no_vocals):
    - SubRoformer Base 4-stem (native 48 kHz, overlap=4) + BS-Roformer 4-stem (overlap=4)
    - bass  = Gaussian-smoothed soft-max complex STFT blend (power=3.0, sigma=(1.0, 1.5))
    - drums = 50/50 waveform average
    - no_bass = full - bass, no_drums = full - drums
  Stage 3 (Guitar on harmonic_no_bass = no_vocals - bass - drums):
    - becruily/mel-band-roformer-guitar (overlap=4) + BS-Roformer-SW (overlap=4)
    - guitar = 50/50 waveform average
    - no_guitar = full - guitar

Fast mode (--quality fast) runs single-model passes at overlap=2:
  - Viperx-1297 vocals -> SubRoformer 48 kHz bass/drums -> BS-Roformer-SW guitar

Produces 16-bit 48 kHz stereo FLAC files in <out-dir>/<slug>/:
  - full.flac
  - bass.flac, no_bass.flac
  - guitar.flac, no_guitar.flac
  - vocals.flac, no_vocals.flac
  - drums.flac, no_drums.flac
and optionally registers/updates <out-dir>/songs.json (resolving symlinks so
live links into maple/data/songs.json stay intact).
"""

from __future__ import annotations

import argparse
import gc
import json
import math
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# Set allocator behavior before importing torch to avoid fragmentation on long songs.
os.environ.setdefault("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")

VENV_DIR = Path.home() / ".local/share/bias-stems/.venv"
VENV_PY = VENV_DIR / "bin/python"
DEFAULT_OUT = Path.home() / "Documents/BIAS-FX2/songs"
DEFAULT_MODEL_DIR = Path.home() / ".local/share/bias-stems/models"
SAMPLE_RATE = 48000
LOSSY_FULL_EXTS = ("opus", "m4a", "mp3")

VOC_VIPERX_CKPT = "model_bs_roformer_ep_317_sdr_12.9755.ckpt"
VOC_KIM_FT2_CKPT = "mel_band_roformer_kim_ft2_bleedless_unwa.ckpt"


def ensure_venv() -> None:
    try:
        import numpy  # noqa: F401
        import omegaconf  # noqa: F401
        import scipy.signal  # noqa: F401
        import soundfile  # noqa: F401
        import torch  # noqa: F401
        from audio_separator.separator import Separator  # noqa: F401
    except ImportError:
        if VENV_PY.exists() and Path(sys.executable).resolve() != VENV_PY.resolve():
            os.execv(str(VENV_PY), [str(VENV_PY), __file__, *sys.argv[1:]])
        raise


# Heavy GPU/audio imports are loaded lazily inside main() so stdlib helpers
# such as register_song() stay importable and testable under plain python3.
np = None
sf = None
torch = None
Separator = None
MSSTModel = None
resample_array = None
smooth_softmax_stft = None


def _load_audio_deps() -> None:
    global np, sf, torch, Separator, MSSTModel, resample_array, smooth_softmax_stft
    ensure_venv()
    # Ensure sibling module msst_runner.py is importable from any working directory.
    script_dir = str(Path(__file__).resolve().parent)
    if script_dir not in sys.path:
        sys.path.insert(0, script_dir)
    import numpy as _np
    import soundfile as _sf
    import torch as _torch
    from audio_separator.separator import Separator as _Separator
    from msst_runner import (
        MSSTModel as _MSSTModel,
        resample_array as _resample_array,
        smooth_softmax_stft as _smooth_softmax_stft,
    )

    np = _np
    sf = _sf
    torch = _torch
    Separator = _Separator
    MSSTModel = _MSSTModel
    resample_array = _resample_array
    smooth_softmax_stft = _smooth_softmax_stft


def run(cmd: list[str], cwd: Path | None = None) -> None:
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=cwd, check=True)


def _handle_sigterm(signum: int, _frame: object) -> None:
    raise SystemExit(128 + signum)


def emit_progress(enabled: bool, pct: float, label: str) -> None:
    if enabled:
        print(f"@@PROGRESS {pct:.3f} {label}", flush=True)


def dbfs(val: float) -> float:
    return -120.0 if val <= 1e-6 else float(20.0 * math.log10(val))


def rms_db(x: np.ndarray) -> float:
    if x.size == 0:
        return -120.0
    return dbfs(float(np.sqrt(np.mean(x.astype(np.float64) ** 2))))


def peak_val(x: np.ndarray) -> float:
    return float(np.max(np.abs(x))) if x.size else 0.0


def avg_pair(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    return ((a.astype(np.float64) + b.astype(np.float64)) * 0.5).astype(np.float32)


def free_gpu() -> None:
    gc.collect()
    if torch.cuda.is_available():
        torch.cuda.empty_cache()


def write_flac_16(path: Path, data: np.ndarray, sr: int = SAMPLE_RATE) -> dict:
    pk = peak_val(data)
    clips = int(np.sum(np.abs(data) >= 0.9999))
    rms = rms_db(data)
    out = data.astype(np.float32, copy=False)
    scaled = False
    if pk > 0.999:
        out = out * (0.966 / pk)
        pk = peak_val(out)
        clips = 0
        scaled = True
    tmp = path.with_suffix(".tmp.flac")
    sf.write(str(tmp), out, sr, format="FLAC", subtype="PCM_16")
    tmp.replace(path)
    return {
        "duration": round(len(out) / sr, 3),
        "peak_dbfs": round(dbfs(pk), 2),
        "rms_dbfs": round(rms, 2),
        "clips": clips,
        "scaled_down": scaled,
        "size_mb": round(path.stat().st_size / (1024 * 1024), 2),
    }


def load_full_audio(src_file: Path, tmp_root: Path) -> np.ndarray:
    soundfile_err = getattr(sf, "SoundFileError", RuntimeError)
    info = None
    try:
        info = sf.info(str(src_file))
    except soundfile_err as exc:
        print(f"soundfile could not inspect {src_file.name} ({exc}); decoding via ffmpeg", flush=True)

    full_data = None
    if info is not None and info.samplerate == SAMPLE_RATE and info.channels == 2:
        try:
            full_data, _ = sf.read(str(src_file), dtype="float32", always_2d=True)
        except soundfile_err as exc:
            print(f"soundfile could not read {src_file.name} ({exc}); decoding via ffmpeg", flush=True)

    if full_data is None:
        conv = tmp_root / "_decoded_48k.wav"
        try:
            run([
                "ffmpeg", "-y", "-hide_banner", "-loglevel", "warning",
                "-i", str(src_file), "-vn",
                "-ar", str(SAMPLE_RATE), "-ac", "2", "-c:a", "pcm_f32le",
                str(conv),
            ])
            full_data, _ = sf.read(str(conv), dtype="float32", always_2d=True)
        finally:
            conv.unlink(missing_ok=True)

    if len(full_data) == 0:
        raise RuntimeError(f"Decoded audio is empty: {src_file}")

    pk = peak_val(full_data)
    if pk > 0.999:
        print(f"Scaling full input down from peak {dbfs(pk):.2f} dBFS to -0.30 dBFS for unity-gain separation", flush=True)
        full_data = (full_data * (0.966 / pk)).astype(np.float32)
    return full_data


def extract_vocals_asep(
    model_filename: str,
    input_wav: Path,
    model_dir: Path,
    sep_dir: Path,
    target_len: int,
    overlap: int,
) -> np.ndarray:
    """Run one audio-separator vocal model and return (target_len, 2) float32 48 kHz vocals."""
    sub_dir = sep_dir / f"voc_{re.sub(r'[^a-z0-9]+', '_', model_filename.lower())}"
    sub_dir.mkdir(parents=True, exist_ok=True)
    sep = Separator(
        model_file_dir=str(model_dir),
        output_dir=str(sub_dir),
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
        sep.load_model(model_filename=model_filename)
        produced = sep.separate(str(input_wav))
        found: np.ndarray | None = None
        raw_names: list[str] = []
        for item in produced:
            p = Path(item)
            if not p.is_absolute():
                p = sub_dir / p
            m = re.search(r"\(([^)]+)\)", p.name)
            sname = m.group(1).strip().lower() if m else p.stem.lower()
            raw_names.append(sname)
            if sname in ("vocals", "vocal"):
                raw, sr_in = sf.read(str(p), dtype="float32", always_2d=True)
                found = resample_array(raw, sr_in, SAMPLE_RATE, target_len=target_len)
            p.unlink(missing_ok=True)
        if found is None:
            raise RuntimeError(f"Expected vocals stem from {model_filename}, got {raw_names}")
        return found
    finally:
        del sep
        shutil.rmtree(sub_dir, ignore_errors=True)
        free_gpu()


def register_song(out_dir: Path, slug: str, title: str, duration: float, match: list[str] | None) -> None:
    reg_path = (out_dir / "songs.json").resolve()
    if reg_path.exists():
        reg = json.loads(reg_path.read_text())
    else:
        reg_path.parent.mkdir(parents=True, exist_ok=True)
        reg = {"preset_links": {}, "songs": []}
    reg.setdefault("preset_links", {})
    songs = reg.setdefault("songs", [])
    existing = next((s for s in songs if s.get("slug") == slug), None)
    tracks = {
        "full": f"{slug}/full.flac",
        "no_bass": f"{slug}/no_bass.flac",
        "bass": f"{slug}/bass.flac",
        "no_guitar": f"{slug}/no_guitar.flac",
        "guitar": f"{slug}/guitar.flac",
        "no_vocals": f"{slug}/no_vocals.flac",
        "vocals": f"{slug}/vocals.flac",
        "no_drums": f"{slug}/no_drums.flac",
        "drums": f"{slug}/drums.flac",
    }
    if existing:
        if title:
            existing["title"] = title
        existing["duration"] = round(duration, 2)
        existing["tracks"] = tracks
        if match:
            existing["match"] = match
        if "timelines" not in existing and "timeline" not in existing:
            existing["timelines"] = {"bass": [], "guitar": []}
    else:
        display_title = title or slug
        default_match = match or [re.sub(r"\s+", " ", display_title.lower()).strip()]
        songs.append({
            "slug": slug,
            "title": display_title,
            "match": default_match,
            "duration": round(duration, 2),
            "tracks": tracks,
            "timelines": {"bass": [], "guitar": []},
        })
    tmp = reg_path.with_suffix(".tmp.json")
    tmp.write_text(json.dumps(reg, indent=2) + "\n")
    tmp.replace(reg_path)
    print(f"Updated {reg_path} for '{slug}' ({duration:.2f}s)", flush=True)


def save_tmp_npy(path: Path, arr: np.ndarray) -> Path:
    np.save(str(path), arr.astype(np.float32, copy=False))
    return path


def load_tmp_npy(path: Path) -> np.ndarray:
    return np.load(str(path)).astype(np.float32, copy=False)


def resolve_reseparate_source(song_dir: Path, force_lossy: bool = False) -> tuple[Path, bool]:
    """Select the source file for --reseparate, guarding against accidental lossy re-separation."""
    flac_path = song_dir / "full.flac"
    if flac_path.is_file():
        return flac_path, False
    for ext in LOSSY_FULL_EXTS:
        cand = song_dir / f"full.{ext}"
        if cand.is_file():
            if not force_lossy:
                raise SystemExit(
                    f"--reseparate detected lossy source {cand} (no full.flac found). "
                    "Re-separating from lossy audio degrades separation quality. "
                    "Supply a lossless file/URL (--input / --url) or re-run with --force-lossy."
                )
            return cand, True
    raise SystemExit(f"--reseparate requested, but {flac_path} does not exist")


def build_arg_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description="Phase 2 3-stage SOTA GPU Audio Mix separator for Maple")
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--url", help="YouTube URL or video ID to download via yt-dlp")
    src.add_argument("--input", type=Path, help="Local audio file path")
    src.add_argument("--reseparate", action="store_true", help="Reuse existing <out-dir>/<slug>/full.flac")
    ap.add_argument(
        "--force-lossy",
        action="store_true",
        help="Allow --reseparate from a lossy full.{opus,m4a,mp3} source when full.flac is absent",
    )
    ap.add_argument("--slug", required=True, help="Output folder slug (e.g. pneuma)")
    ap.add_argument("--title", default="", help="Display title for songs.json (e.g. 'Tool - Pneuma')")
    ap.add_argument("--match", nargs="*", help="Lowercase title match prefixes for songs.json")
    ap.add_argument("--out-dir", type=Path, default=DEFAULT_OUT)
    ap.add_argument("--model-dir", type=Path, default=DEFAULT_MODEL_DIR)
    ap.add_argument(
        "--quality",
        choices=("sota", "fast"),
        default="sota",
        help="sota = full 3-stage Phase 2 ensembles at overlap=4 (default); fast = single-model overlap=2",
    )
    ap.add_argument("--register", action="store_true", help="Register/update entry in songs.json")
    ap.add_argument("--progress", action="store_true", help="Emit machine-readable @@PROGRESS markers")
    ap.add_argument("--keep-tmp", action="store_true", help="Keep temporary working directory")
    return ap


def main() -> int:
    ap = build_arg_parser()
    args = ap.parse_args()
    _load_audio_deps()
    signal.signal(signal.SIGTERM, _handle_sigterm)

    t0 = time.time()
    song_dir = args.out_dir / args.slug
    song_dir.mkdir(parents=True, exist_ok=True)
    args.model_dir.mkdir(parents=True, exist_ok=True)
    overlap = 4 if args.quality == "sota" else 2

    tmp_root = Path(tempfile.mkdtemp(prefix=f"bias_sep_{args.slug}_", dir=str(song_dir)))
    try:
        emit_progress(args.progress, 0.02, "Preparing / downloading audio")
        if args.reseparate:
            src_file, is_lossy = resolve_reseparate_source(song_dir, force_lossy=args.force_lossy)
            if is_lossy:
                print(
                    f"WARNING: --force-lossy enabled; re-separating from lossy source {src_file} "
                    "(quality may degrade compared to lossless full.flac)",
                    flush=True,
                )
            print(f"Reseparating from existing {src_file} (quality={args.quality})", flush=True)
        elif args.url:
            url = args.url if args.url.startswith("http") else f"https://www.youtube.com/watch?v={args.url}"
            dl_tmpl = str(tmp_root / "src.%(ext)s")
            run(["yt-dlp", "-f", "bestaudio", "--no-playlist", "-o", dl_tmpl, url])
            srcs = [
                p for p in tmp_root.glob("src.*")
                if p.is_file() and p.suffix not in (".part", ".ytdl")
            ]
            if not srcs:
                raise SystemExit("yt-dlp did not produce an audio file")
            src_file = srcs[0]
        else:
            src_file = args.input.expanduser().resolve()
            if not src_file.is_file():
                raise SystemExit(f"Input file not found: {src_file}")

        emit_progress(args.progress, 0.06, "Loading 48 kHz audio & writing full.flac")
        full_data = load_full_audio(src_file, tmp_root)
        target_len = len(full_data)
        print(
            f"Loaded {args.slug}: {target_len / SAMPLE_RATE:.2f}s | "
            f"peak={dbfs(peak_val(full_data)):.2f} dBFS | rms={rms_db(full_data):.2f} dBFS",
            flush=True,
        )
        full_wav = tmp_root / "_full.wav"
        sf.write(str(full_wav), full_data, SAMPLE_RATE, subtype="FLOAT")
        mixes: dict[str, dict] = {}
        mixes["full"] = write_flac_16(song_dir / "full.flac", full_data)
        full_npy = save_tmp_npy(tmp_root / "_full.npy", full_data)
        del full_data
        gc.collect()

        sep_dir = tmp_root / "stems"
        sep_dir.mkdir(parents=True, exist_ok=True)

        # --- Stage 1: Vocals scrub on full ---
        print(f"\n[Stage 1] Vocals scrub (quality={args.quality}, overlap={overlap})...", flush=True)
        t_s1 = time.time()
        emit_progress(args.progress, 0.10, "Stage 1/3 — Vocals (Viperx-1297)")
        voc_1 = extract_vocals_asep(VOC_VIPERX_CKPT, full_wav, args.model_dir, sep_dir, target_len, overlap)
        print(f"  Viperx-1297 vocals RMS: {rms_db(voc_1):.2f} dBFS", flush=True)
        if args.quality == "sota":
            voc_1_npy = save_tmp_npy(tmp_root / "_voc1.npy", voc_1)
            del voc_1
            gc.collect()
            emit_progress(args.progress, 0.25, "Stage 1/3 — Vocals (Kim FT2 Bleedless)")
            voc_2 = extract_vocals_asep(VOC_KIM_FT2_CKPT, full_wav, args.model_dir, sep_dir, target_len, overlap)
            print(f"  Kim FT2 Bleedless vocals RMS: {rms_db(voc_2):.2f} dBFS", flush=True)
            voc_1 = load_tmp_npy(voc_1_npy)
            vocals_data = avg_pair(voc_1, voc_2)
            del voc_1, voc_2
            voc_1_npy.unlink(missing_ok=True)
        else:
            vocals_data = voc_1
            del voc_1
        full_wav.unlink(missing_ok=True)
        emit_progress(args.progress, 0.40, "Stage 1/3 — Writing vocals & no_vocals")
        mixes["vocals"] = write_flac_16(song_dir / "vocals.flac", vocals_data)
        full_data = load_tmp_npy(full_npy)
        no_vocals_data = (full_data - vocals_data).astype(np.float32)
        del full_data, vocals_data
        mixes["no_vocals"] = write_flac_16(song_dir / "no_vocals.flac", no_vocals_data)
        no_voc_npy = save_tmp_npy(tmp_root / "_no_vocals.npy", no_vocals_data)
        print(
            f"  Final vocals RMS: {mixes['vocals']['rms_dbfs']:.2f} dBFS | "
            f"no_vocals RMS: {mixes['no_vocals']['rms_dbfs']:.2f} dBFS ({time.time() - t_s1:.1f}s)",
            flush=True,
        )
        del no_vocals_data
        free_gpu()

        # --- Stage 2: Bass & Drums on vocal-scrubbed no_vocals ---
        print(f"\n[Stage 2] Bass & Drums on no_vocals (quality={args.quality}, overlap={overlap})...", flush=True)
        t_s2 = time.time()
        emit_progress(args.progress, 0.44, "Stage 2/3 — Bass & Drums (SubRoformer 48 kHz)")
        no_vocals_data = load_tmp_npy(no_voc_npy)
        with MSSTModel("sub_roformer_4stem", model_dir=args.model_dir, num_overlap=overlap) as m:
            sub_stems = m.separate_array(no_vocals_data, keep_stems={"bass", "drums"})
        del no_vocals_data
        bass_sub = sub_stems.pop("bass")
        drums_sub = sub_stems.pop("drums")
        del sub_stems
        bass_sub_rms = rms_db(bass_sub)
        drums_sub_rms = rms_db(drums_sub)
        bass_sub_npy = save_tmp_npy(tmp_root / "_bass_sub.npy", bass_sub)
        drums_sub_npy = save_tmp_npy(tmp_root / "_drums_sub.npy", drums_sub)
        del bass_sub, drums_sub
        free_gpu()
        print(
            f"  SubRoformer 48k bass RMS: {bass_sub_rms:.2f} dBFS | "
            f"drums RMS: {drums_sub_rms:.2f} dBFS",
            flush=True,
        )

        if args.quality == "sota":
            emit_progress(args.progress, 0.60, "Stage 2/3 — Bass & Drums (BS-Roformer 4-stem)")
            no_vocals_data = load_tmp_npy(no_voc_npy)
            with MSSTModel("bs_roformer_4stem", model_dir=args.model_dir, num_overlap=overlap) as m:
                bs4_stems = m.separate_array(no_vocals_data, keep_stems={"bass", "drums"})
            del no_vocals_data
            bass_bs4 = bs4_stems.pop("bass")
            drums_bs4 = bs4_stems.pop("drums")
            del bs4_stems
            print(
                f"  BS-Roformer 4-stem bass RMS: {rms_db(bass_bs4):.2f} dBFS | "
                f"drums RMS: {rms_db(drums_bs4):.2f} dBFS",
                flush=True,
            )
            emit_progress(args.progress, 0.74, "Stage 2/3 — Blending bass & writing mixes")
            drums_sub = load_tmp_npy(drums_sub_npy)
            drums_data = avg_pair(drums_sub, drums_bs4)
            del drums_sub, drums_bs4
            drums_sub_npy.unlink(missing_ok=True)
            drums_npy = save_tmp_npy(tmp_root / "_drums.npy", drums_data)
            mixes["drums"] = write_flac_16(song_dir / "drums.flac", drums_data)
            del drums_data
            gc.collect()

            bass_sub = load_tmp_npy(bass_sub_npy)
            bass_data = smooth_softmax_stft(
                bass_sub, bass_bs4, power=3.0, n_fft=4096, hop=1024, sigma=(1.0, 1.5)
            )
            del bass_sub, bass_bs4
            bass_sub_npy.unlink(missing_ok=True)
        else:
            emit_progress(args.progress, 0.74, "Stage 2/3 — Blending bass & writing mixes")
            bass_data = load_tmp_npy(bass_sub_npy)
            bass_sub_npy.unlink(missing_ok=True)
            drums_npy = drums_sub_npy
            mixes["drums"] = write_flac_16(song_dir / "drums.flac", load_tmp_npy(drums_npy))
        free_gpu()

        mixes["bass"] = write_flac_16(song_dir / "bass.flac", bass_data)
        bass_npy = save_tmp_npy(tmp_root / "_bass.npy", bass_data)
        full_data = load_tmp_npy(full_npy)
        no_bass_data = (full_data - bass_data).astype(np.float32)
        del bass_data
        mixes["no_bass"] = write_flac_16(song_dir / "no_bass.flac", no_bass_data)
        del no_bass_data
        drums_data = load_tmp_npy(drums_npy)
        no_drums_data = (full_data - drums_data).astype(np.float32)
        del full_data, drums_data
        mixes["no_drums"] = write_flac_16(song_dir / "no_drums.flac", no_drums_data)
        del no_drums_data
        print(
            f"  Final bass RMS: {mixes['bass']['rms_dbfs']:.2f} dBFS | "
            f"drums RMS: {mixes['drums']['rms_dbfs']:.2f} dBFS ({time.time() - t_s2:.1f}s)",
            flush=True,
        )
        gc.collect()

        # --- Stage 3: Guitar on harmonic_no_bass = no_vocals - bass - drums ---
        print(f"\n[Stage 3] Guitar on harmonic_no_bass (quality={args.quality}, overlap={overlap})...", flush=True)
        t_s3 = time.time()
        harmonic_no_bass = load_tmp_npy(no_voc_npy)
        no_voc_npy.unlink(missing_ok=True)
        harmonic_no_bass -= load_tmp_npy(bass_npy)
        bass_npy.unlink(missing_ok=True)
        harmonic_no_bass -= load_tmp_npy(drums_npy)
        drums_npy.unlink(missing_ok=True)
        harm_npy = save_tmp_npy(tmp_root / "_harm.npy", harmonic_no_bass)

        emit_progress(args.progress, 0.78, "Stage 3/3 — Guitar (BS-Roformer-SW)")
        with MSSTModel("bs_roformer_sw", model_dir=args.model_dir, num_overlap=overlap) as m:
            sw_stems = m.separate_array(harmonic_no_bass, keep_stems={"guitar"})
        del harmonic_no_bass
        guitar_sw = sw_stems.pop("guitar")
        del sw_stems
        guitar_sw_rms = rms_db(guitar_sw)
        free_gpu()
        print(f"  BS-Roformer-SW guitar RMS: {guitar_sw_rms:.2f} dBFS", flush=True)

        if args.quality == "sota":
            guitar_sw_npy = save_tmp_npy(tmp_root / "_gtr_sw.npy", guitar_sw)
            del guitar_sw
            gc.collect()
            emit_progress(args.progress, 0.88, "Stage 3/3 — Guitar (becruily Guitar)")
            harmonic_no_bass = load_tmp_npy(harm_npy)
            with MSSTModel("becruily_guitar", model_dir=args.model_dir, num_overlap=overlap) as m:
                bg_stems = m.separate_array(harmonic_no_bass, keep_stems={"guitar"})
            del harmonic_no_bass
            harm_npy.unlink(missing_ok=True)
            guitar_bg = bg_stems.get("guitar", next(iter(bg_stems.values())))
            del bg_stems
            print(f"  becruily Guitar guitar RMS: {rms_db(guitar_bg):.2f} dBFS", flush=True)
            guitar_sw = load_tmp_npy(guitar_sw_npy)
            guitar_data = avg_pair(guitar_bg, guitar_sw)
            del guitar_bg, guitar_sw
            guitar_sw_npy.unlink(missing_ok=True)
        else:
            harm_npy.unlink(missing_ok=True)
            guitar_data = guitar_sw
            del guitar_sw
        free_gpu()

        emit_progress(args.progress, 0.96, "Stage 3/3 — Writing guitar & no_guitar")
        mixes["guitar"] = write_flac_16(song_dir / "guitar.flac", guitar_data)
        full_data = load_tmp_npy(full_npy)
        full_npy.unlink(missing_ok=True)
        no_guitar_data = (full_data - guitar_data).astype(np.float32)
        del full_data, guitar_data
        mixes["no_guitar"] = write_flac_16(song_dir / "no_guitar.flac", no_guitar_data)
        del no_guitar_data
        print(f"  Final guitar RMS: {mixes['guitar']['rms_dbfs']:.2f} dBFS ({time.time() - t_s3:.1f}s)", flush=True)

        # Ensure deterministic key ordering in summary
        mixes = {k: mixes[k] for k in ("full", "bass", "no_bass", "guitar", "no_guitar", "vocals", "no_vocals", "drums", "no_drums")}

        summary = {
            "slug": args.slug,
            "quality": args.quality,
            "pipeline": "phase2-3stage-sota" if args.quality == "sota" else "phase2-3stage-fast",
            "format": "FLAC PCM_16 48000 Hz stereo",
            "elapsed_s": round(time.time() - t0, 1),
            "total_size_mb": round(sum(v["size_mb"] for v in mixes.values()), 2),
            "mixes": mixes,
        }
        print(json.dumps(summary, indent=2), flush=True)

        if args.register:
            register_song(args.out_dir, args.slug, args.title, mixes["full"]["duration"], args.match)
        emit_progress(args.progress, 1.00, "Complete")
    finally:
        if not args.keep_tmp and tmp_root.exists():
            shutil.rmtree(tmp_root, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
