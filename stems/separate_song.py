#!/usr/bin/env python3
"""Download audio (or reuse full.flac) and render 9 lossless Audio Mixes on GPU.

Uses the isolated uv virtualenv at ~/.local/share/bias-stems/.venv with the
locked ADR 0002 / ADR 0004 separation pipelines sharing the Unified DSP Floor
(-3.0 dBFS pre-scale, boundary-hardened 147/160 rational resampling, strict
Full - Isolated complement, single shared <= -1.01 dBTP gain, TPDF-dithered
PCM_16 48 kHz FLAC):

SOTA (--quality sota, default, overlap=4, 8 passes):
  Stage 1 (Vocals scrub on pre-scaled work_full):
    - bs_roformer_vocals_gabox + melband_roformer_big_beta6x (audio-separator)
    - 50/50 avg_wave -> vocals; no_vocals = work_full - vocals
  Stage 2 (Bass & Drums on no_vocals):
    - sub_roformer_4stem (float16) + bs_roformer_4stem (float16) + bs_roformer_sw (float16)
    - bass  = 3-model smooth_softmax_stft_n(power=3.0, n_fft=4096, hop=1024, sigma=(1.0, 1.5))
    - drums = 3-model avg_wave
  Stage 3 (Guitar on harmonic_no_bass = no_vocals - bass - drums):
    - bs_roformer_sw + becruily_guitar + mvsep_mega_53 (chunk_size=220500)
    - guitar = 3-model median_fft_magnitude(n_fft=4096, hop=1024)

Fast (--quality fast, overlap=2, 1 pass):
  - Single-pass bs_roformer_sw directly on work_full (vocals, bass, drums, guitar)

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

VOC_GABOX_CKPT = "bs_roformer_vocals_gabox.ckpt"
VOC_BIG_BETA6X_CKPT = "melband_roformer_big_beta6x.ckpt"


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
INSTRUMENTS = None
MIX_ORDER = None
avg_wave = None
dbfs = None
rms_db = None
peak_val = None
resample_array = None
smooth_softmax_stft_n = None
median_fft_magnitude = None
prescale_audio = None
finalize_mixes_from_npy = None


def _ensure_script_dir() -> None:
    script_dir = str(Path(__file__).resolve().parent)
    if script_dir not in sys.path:
        sys.path.insert(0, script_dir)


def _load_dsp_deps() -> None:
    global np, sf, INSTRUMENTS, MIX_ORDER, avg_wave, dbfs, rms_db, peak_val
    global resample_array, smooth_softmax_stft_n, median_fft_magnitude
    global prescale_audio, finalize_mixes_from_npy
    _ensure_script_dir()
    import numpy as _np
    import soundfile as _sf
    from dsp import (
        INSTRUMENTS as _INSTRUMENTS,
        MIX_ORDER as _MIX_ORDER,
        avg_wave as _avg_wave,
        dbfs as _dbfs,
        finalize_mixes_from_npy as _finalize_mixes_from_npy,
        median_fft_magnitude as _median_fft_magnitude,
        peak_val as _peak_val,
        prescale_audio as _prescale_audio,
        resample_array as _resample_array,
        rms_db as _rms_db,
        smooth_softmax_stft_n as _smooth_softmax_stft_n,
    )

    np = _np
    sf = _sf
    INSTRUMENTS = _INSTRUMENTS
    MIX_ORDER = _MIX_ORDER
    avg_wave = _avg_wave
    dbfs = _dbfs
    rms_db = _rms_db
    peak_val = _peak_val
    resample_array = _resample_array
    smooth_softmax_stft_n = _smooth_softmax_stft_n
    median_fft_magnitude = _median_fft_magnitude
    prescale_audio = _prescale_audio
    finalize_mixes_from_npy = _finalize_mixes_from_npy


def _load_audio_deps() -> None:
    global torch, Separator, MSSTModel
    ensure_venv()
    _load_dsp_deps()
    import torch as _torch
    from audio_separator.separator import Separator as _Separator
    from msst_runner import MSSTModel as _MSSTModel

    torch = _torch
    Separator = _Separator
    MSSTModel = _MSSTModel


def run(cmd: list[str], cwd: Path | None = None) -> None:
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=cwd, check=True)


def _handle_sigterm(signum: int, _frame: object) -> None:
    raise SystemExit(128 + signum)


def emit_progress(enabled: bool, pct: float, label: str) -> None:
    if enabled:
        print(f"@@PROGRESS {pct:.3f} {label}", flush=True)


def free_gpu() -> None:
    gc.collect()
    if torch is not None and torch.cuda.is_available():
        torch.cuda.empty_cache()


def compute_max_complement_residual_db(song_dir: Path) -> float:
    full_arr, _ = sf.read(str(song_dir / "full.flac"), dtype="float32", always_2d=True)
    full_f64 = full_arr.astype(np.float64)
    del full_arr
    max_res = -120.0
    for inst in INSTRUMENTS:
        iso_arr, _ = sf.read(str(song_dir / f"{inst}.flac"), dtype="float32", always_2d=True)
        no_arr, _ = sf.read(str(song_dir / f"no_{inst}.flac"), dtype="float32", always_2d=True)
        res_db = rms_db(full_f64 - (iso_arr.astype(np.float64) + no_arr.astype(np.float64)))
        if res_db > max_res:
            max_res = res_db
        del iso_arr, no_arr
    return round(max_res, 2)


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


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description="Locked 3-stage SOTA GPU Audio Mix separator for Maple")
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--url", help="YouTube URL or video ID to download via yt-dlp")
    src.add_argument("--input", type=Path, help="Local audio file path")
    src.add_argument("--reseparate", action="store_true", help="Reuse existing <out-dir>/<slug>/full.flac")
    ap.add_argument("--slug", required=True, help="Output folder slug (e.g. pneuma)")
    ap.add_argument("--title", default="", help="Display title for songs.json (e.g. 'Tool - Pneuma')")
    ap.add_argument("--match", nargs="*", help="Lowercase title match prefixes for songs.json")
    ap.add_argument("--out-dir", type=Path, default=DEFAULT_OUT)
    ap.add_argument("--model-dir", type=Path, default=DEFAULT_MODEL_DIR)
    ap.add_argument(
        "--quality",
        choices=("sota", "fast"),
        default="sota",
        help="sota = locked 3-stage cascade at overlap=4 (default); fast = single-pass BS-Roformer-SW at overlap=2",
    )
    ap.add_argument(
        "--overlap",
        type=int,
        default=None,
        help="Override model chunk overlap (>= 1; default: 4 for sota, 2 for fast)",
    )
    ap.add_argument("--register", action="store_true", help="Register/update entry in songs.json")
    ap.add_argument("--progress", action="store_true", help="Emit machine-readable @@PROGRESS markers")
    ap.add_argument("--keep-tmp", action="store_true", help="Keep temporary working directory")
    args = ap.parse_args(argv)
    if args.overlap is not None and args.overlap < 1:
        ap.error("--overlap must be >= 1")
    args.overlap = args.overlap if args.overlap is not None else (4 if args.quality == "sota" else 2)
    return args


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    _load_audio_deps()
    prev_sigterm = signal.signal(signal.SIGTERM, _handle_sigterm)

    t0 = time.time()
    song_dir = args.out_dir / args.slug
    song_dir.mkdir(parents=True, exist_ok=True)
    args.model_dir.mkdir(parents=True, exist_ok=True)
    overlap = args.overlap

    tmp_root = Path(tempfile.mkdtemp(prefix=f"bias_sep_{args.slug}_", dir=str(song_dir)))
    try:
        emit_progress(args.progress, 0.02, "Preparing / downloading audio")
        if args.reseparate:
            src_file = song_dir / "full.flac"
            if not src_file.is_file():
                raise SystemExit(f"--reseparate requested, but {src_file} does not exist")
            print(f"Reseparating from existing {src_file} (quality={args.quality}, overlap={overlap})", flush=True)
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

        emit_progress(args.progress, 0.05, "Loading 48 kHz audio & pre-scaling")
        full_data = load_full_audio(src_file, tmp_root)
        target_len = len(full_data)
        orig_peak_db = dbfs(peak_val(full_data))
        orig_rms_db = rms_db(full_data)
        work_full, pre_scale = prescale_audio(full_data)
        del full_data
        print(
            f"Loaded {args.slug}: {target_len / SAMPLE_RATE:.2f}s | "
            f"peak={orig_peak_db:.2f} dBFS | rms={orig_rms_db:.2f} dBFS | "
            f"pre_scale={dbfs(pre_scale):.4f} dB",
            flush=True,
        )
        full_npy = save_tmp_npy(tmp_root / "_mix_full.npy", work_full)
        mix_npy_paths: dict[str, Path] = {"full": full_npy}

        if args.quality == "sota":
            work_full_wav = tmp_root / "_work_full.wav"
            sf.write(str(work_full_wav), work_full, SAMPLE_RATE, subtype="FLOAT")
            del work_full
            gc.collect()

            sep_dir = tmp_root / "stems"
            sep_dir.mkdir(parents=True, exist_ok=True)

            # --- Stage 1: Vocals scrub on work_full ---
            print(f"\n[Stage 1] Vocals scrub (overlap={overlap})...", flush=True)
            t_s1 = time.time()
            emit_progress(args.progress, 0.08, "Stage 1/3 — Vocals 1/2 (gabox)")
            voc_1 = extract_vocals_asep(
                VOC_GABOX_CKPT, work_full_wav, args.model_dir, sep_dir, target_len, overlap
            )
            print(f"  gabox vocals RMS: {rms_db(voc_1):.2f} dBFS", flush=True)
            voc_1_npy = save_tmp_npy(tmp_root / "_voc1.npy", voc_1)
            del voc_1
            free_gpu()

            emit_progress(args.progress, 0.18, "Stage 1/3 — Vocals 2/2 (big_beta6x)")
            voc_2 = extract_vocals_asep(
                VOC_BIG_BETA6X_CKPT, work_full_wav, args.model_dir, sep_dir, target_len, overlap
            )
            print(f"  big_beta6x vocals RMS: {rms_db(voc_2):.2f} dBFS", flush=True)
            work_full_wav.unlink(missing_ok=True)

            emit_progress(args.progress, 0.28, "Stage 1/3 — Blending vocals & computing no_vocals")
            voc_1 = load_tmp_npy(voc_1_npy)
            vocals_data = avg_wave(voc_1, voc_2)
            del voc_1, voc_2
            voc_1_npy.unlink(missing_ok=True)
            mix_npy_paths["vocals"] = save_tmp_npy(tmp_root / "_mix_vocals.npy", vocals_data)
            no_vocals_data = (load_tmp_npy(full_npy) - vocals_data).astype(np.float32)
            no_voc_npy = save_tmp_npy(tmp_root / "_mix_no_vocals.npy", no_vocals_data)
            mix_npy_paths["no_vocals"] = no_voc_npy
            print(
                f"  Final vocals RMS: {rms_db(vocals_data):.2f} dBFS | "
                f"no_vocals RMS: {rms_db(no_vocals_data):.2f} dBFS ({time.time() - t_s1:.1f}s)",
                flush=True,
            )
            del vocals_data, no_vocals_data
            free_gpu()

            # --- Stage 2: Bass & Drums on no_vocals ---
            print(f"\n[Stage 2] Bass & Drums on no_vocals (overlap={overlap})...", flush=True)
            t_s2 = time.time()
            emit_progress(args.progress, 0.32, "Stage 2/3 — Bass & Drums 1/3 (SubRoformer 48 kHz)")
            no_vocals_data = load_tmp_npy(no_voc_npy)
            with MSSTModel("sub_roformer_4stem", model_dir=args.model_dir, num_overlap=overlap) as m:
                sub_stems = m.separate_array(no_vocals_data, keep_stems={"bass", "drums"})
            del no_vocals_data
            bass_sub = sub_stems.pop("bass")
            drums_sub = sub_stems.pop("drums")
            del sub_stems
            print(
                f"  SubRoformer 48k bass RMS: {rms_db(bass_sub):.2f} dBFS | "
                f"drums RMS: {rms_db(drums_sub):.2f} dBFS",
                flush=True,
            )
            bass_sub_npy = save_tmp_npy(tmp_root / "_bass_sub.npy", bass_sub)
            drums_sub_npy = save_tmp_npy(tmp_root / "_drums_sub.npy", drums_sub)
            del bass_sub, drums_sub
            free_gpu()

            emit_progress(args.progress, 0.42, "Stage 2/3 — Bass & Drums 2/3 (BS-Roformer 4-stem)")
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
            bass_bs4_npy = save_tmp_npy(tmp_root / "_bass_bs4.npy", bass_bs4)
            drums_bs4_npy = save_tmp_npy(tmp_root / "_drums_bs4.npy", drums_bs4)
            del bass_bs4, drums_bs4
            free_gpu()

            emit_progress(args.progress, 0.52, "Stage 2/3 — Bass & Drums 3/3 (BS-Roformer-SW)")
            no_vocals_data = load_tmp_npy(no_voc_npy)
            with MSSTModel("bs_roformer_sw", model_dir=args.model_dir, num_overlap=overlap) as m:
                sw2_stems = m.separate_array(no_vocals_data, keep_stems={"bass", "drums"})
            del no_vocals_data
            bass_sw = sw2_stems.pop("bass")
            drums_sw = sw2_stems.pop("drums")
            del sw2_stems
            print(
                f"  BS-Roformer-SW bass RMS: {rms_db(bass_sw):.2f} dBFS | "
                f"drums RMS: {rms_db(drums_sw):.2f} dBFS",
                flush=True,
            )
            free_gpu()

            emit_progress(args.progress, 0.62, "Stage 2/3 — Blending bass & drums")
            drums_data = avg_wave(load_tmp_npy(drums_sub_npy), load_tmp_npy(drums_bs4_npy), drums_sw)
            del drums_sw
            drums_sub_npy.unlink(missing_ok=True)
            drums_bs4_npy.unlink(missing_ok=True)
            drums_npy = save_tmp_npy(tmp_root / "_mix_drums.npy", drums_data)
            mix_npy_paths["drums"] = drums_npy
            no_drums_data = (load_tmp_npy(full_npy) - drums_data).astype(np.float32)
            mix_npy_paths["no_drums"] = save_tmp_npy(tmp_root / "_mix_no_drums.npy", no_drums_data)
            drums_final_rms = rms_db(drums_data)
            del drums_data, no_drums_data
            gc.collect()

            bass_data = smooth_softmax_stft_n(
                [load_tmp_npy(bass_sub_npy), load_tmp_npy(bass_bs4_npy), bass_sw],
                power=3.0,
                n_fft=4096,
                hop=1024,
                sigma=(1.0, 1.5),
            )
            del bass_sw
            bass_sub_npy.unlink(missing_ok=True)
            bass_bs4_npy.unlink(missing_ok=True)
            bass_npy = save_tmp_npy(tmp_root / "_mix_bass.npy", bass_data)
            mix_npy_paths["bass"] = bass_npy
            no_bass_data = (load_tmp_npy(full_npy) - bass_data).astype(np.float32)
            mix_npy_paths["no_bass"] = save_tmp_npy(tmp_root / "_mix_no_bass.npy", no_bass_data)
            bass_final_rms = rms_db(bass_data)
            del bass_data, no_bass_data
            print(
                f"  Final bass RMS: {bass_final_rms:.2f} dBFS | "
                f"drums RMS: {drums_final_rms:.2f} dBFS ({time.time() - t_s2:.1f}s)",
                flush=True,
            )
            free_gpu()

            # --- Stage 3: Guitar on harmonic_no_bass = no_vocals - bass - drums ---
            print(f"\n[Stage 3] Guitar on harmonic_no_bass (overlap={overlap})...", flush=True)
            t_s3 = time.time()
            harmonic_no_bass = (
                load_tmp_npy(no_voc_npy) - load_tmp_npy(bass_npy) - load_tmp_npy(drums_npy)
            ).astype(np.float32)
            harm_npy = save_tmp_npy(tmp_root / "_harm.npy", harmonic_no_bass)

            emit_progress(args.progress, 0.66, "Stage 3/3 — Guitar 1/3 (BS-Roformer-SW)")
            with MSSTModel("bs_roformer_sw", model_dir=args.model_dir, num_overlap=overlap) as m:
                sw_stems = m.separate_array(harmonic_no_bass, keep_stems={"guitar"})
            del harmonic_no_bass
            guitar_sw = sw_stems.pop("guitar")
            del sw_stems
            print(f"  BS-Roformer-SW guitar RMS: {rms_db(guitar_sw):.2f} dBFS", flush=True)
            guitar_sw_npy = save_tmp_npy(tmp_root / "_gtr_sw.npy", guitar_sw)
            del guitar_sw
            free_gpu()

            emit_progress(args.progress, 0.75, "Stage 3/3 — Guitar 2/3 (becruily Guitar)")
            harmonic_no_bass = load_tmp_npy(harm_npy)
            with MSSTModel("becruily_guitar", model_dir=args.model_dir, num_overlap=overlap) as m:
                bg_stems = m.separate_array(harmonic_no_bass, keep_stems={"guitar"})
            del harmonic_no_bass
            guitar_bg = bg_stems.get("guitar", next(iter(bg_stems.values())))
            del bg_stems
            print(f"  becruily Guitar guitar RMS: {rms_db(guitar_bg):.2f} dBFS", flush=True)
            guitar_bg_npy = save_tmp_npy(tmp_root / "_gtr_bg.npy", guitar_bg)
            del guitar_bg
            free_gpu()

            emit_progress(args.progress, 0.83, "Stage 3/3 — Guitar 3/3 (MVSEP Mega 53)")
            harmonic_no_bass = load_tmp_npy(harm_npy)
            with MSSTModel("mvsep_mega_53", model_dir=args.model_dir, num_overlap=overlap) as m:
                mega_stems = m.separate_array(harmonic_no_bass, keep_stems={"guitar"})
            del harmonic_no_bass
            harm_npy.unlink(missing_ok=True)
            guitar_mega = mega_stems.pop("guitar")
            del mega_stems
            print(f"  MVSEP Mega 53 guitar RMS: {rms_db(guitar_mega):.2f} dBFS", flush=True)
            free_gpu()

            emit_progress(args.progress, 0.91, "Stage 3/3 — Blending guitar")
            guitar_data = median_fft_magnitude(
                load_tmp_npy(guitar_sw_npy),
                load_tmp_npy(guitar_bg_npy),
                guitar_mega,
                n_fft=4096,
                hop=1024,
            )
            del guitar_mega
            guitar_sw_npy.unlink(missing_ok=True)
            guitar_bg_npy.unlink(missing_ok=True)
            mix_npy_paths["guitar"] = save_tmp_npy(tmp_root / "_mix_guitar.npy", guitar_data)
            no_guitar_data = (load_tmp_npy(full_npy) - guitar_data).astype(np.float32)
            mix_npy_paths["no_guitar"] = save_tmp_npy(tmp_root / "_mix_no_guitar.npy", no_guitar_data)
            print(f"  Final guitar RMS: {rms_db(guitar_data):.2f} dBFS ({time.time() - t_s3:.1f}s)", flush=True)
            del guitar_data, no_guitar_data
            free_gpu()
            finalize_pct = 0.94
        else:
            # --- Fast tier: single-pass BS-Roformer-SW on work_full ---
            print(f"\n[Fast] Single-pass BS-Roformer-SW (overlap={overlap})...", flush=True)
            t_fast = time.time()
            emit_progress(args.progress, 0.10, "Fast pass — Separating 4 stems (BS-Roformer-SW)")
            with MSSTModel("bs_roformer_sw", model_dir=args.model_dir, num_overlap=overlap) as m:
                stems = m.separate_array(work_full, keep_stems={"vocals", "bass", "drums", "guitar"})
            for inst in ("vocals", "bass", "drums", "guitar"):
                iso = stems.pop(inst)
                mix_npy_paths[inst] = save_tmp_npy(tmp_root / f"_mix_{inst}.npy", iso)
                no_iso = (work_full - iso).astype(np.float32)
                mix_npy_paths[f"no_{inst}"] = save_tmp_npy(tmp_root / f"_mix_no_{inst}.npy", no_iso)
                print(f"  Fast {inst} RMS: {rms_db(iso):.2f} dBFS", flush=True)
                del iso, no_iso
            del work_full, stems
            free_gpu()
            print(f"  Fast pass finished ({time.time() - t_fast:.1f}s)", flush=True)
            finalize_pct = 0.85

        emit_progress(args.progress, finalize_pct, "Finalizing 9 dithered FLAC Audio Mixes (shared gain)")
        mixes, dsp_telemetry = finalize_mixes_from_npy(
            song_dir, mix_npy_paths, pre_scale=pre_scale, sr=SAMPLE_RATE
        )
        max_complement_residual_db = compute_max_complement_residual_db(song_dir)

        # Ensure deterministic key ordering in summary
        mixes = {k: mixes[k] for k in MIX_ORDER}

        summary = {
            "slug": args.slug,
            "quality": args.quality,
            "pipeline": "sota-3stage-cascade" if args.quality == "sota" else "fast-single-pass-sw",
            "overlap": overlap,
            "format": "FLAC PCM_16 48000 Hz stereo (TPDF dithered)",
            "elapsed_s": round(time.time() - t0, 1),
            "pre_scale_db": dsp_telemetry["pre_scale_db"],
            "shared_gain_db": dsp_telemetry["shared_gain_db"],
            "max_true_peak_dbtp": dsp_telemetry["max_true_peak_dbtp"],
            "max_complement_residual_db": max_complement_residual_db,
            "total_size_mb": round(sum(v["size_mb"] for v in mixes.values()), 2),
            "mixes": mixes,
        }
        print(json.dumps(summary, indent=2), flush=True)

        if args.register:
            register_song(args.out_dir, args.slug, args.title, mixes["full"]["duration"], args.match)
        emit_progress(args.progress, 1.00, "Complete")
    finally:
        signal.signal(signal.SIGTERM, prev_sigterm)
        if not args.keep_tmp and tmp_root.exists():
            shutil.rmtree(tmp_root, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
