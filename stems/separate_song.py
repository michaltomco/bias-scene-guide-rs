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
LOSSY_FULL_EXTS = ("opus", "m4a", "mp3")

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
dsp = None
torch = None
Separator = None
MSSTModel = None


def _ensure_script_dir() -> None:
    script_dir = str(Path(__file__).resolve().parent)
    if script_dir not in sys.path:
        sys.path.insert(0, script_dir)


def _load_dsp_deps() -> None:
    global np, sf, dsp
    _ensure_script_dir()
    import dsp as _dsp
    import numpy as _np
    import soundfile as _sf

    np = _np
    sf = _sf
    dsp = _dsp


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
    for inst in dsp.INSTRUMENTS:
        iso_arr, _ = sf.read(str(song_dir / f"{inst}.flac"), dtype="float32", always_2d=True)
        no_arr, _ = sf.read(str(song_dir / f"no_{inst}.flac"), dtype="float32", always_2d=True)
        res_db = dsp.rms_db(full_f64 - (iso_arr.astype(np.float64) + no_arr.astype(np.float64)))
        if res_db > max_res:
            max_res = res_db
        del iso_arr, no_arr
    return round(max_res, 2)


def _commit_staged_flacs(staged_dir: Path, song_dir: Path) -> None:
    """Atomically replace all 9 finalized FLACs into song_dir while deferring SIGTERM."""
    sigterm_received = False

    def _defer_sigterm(_signum: int, _frame: object) -> None:
        nonlocal sigterm_received
        sigterm_received = True

    prev = signal.signal(signal.SIGTERM, _defer_sigterm)
    try:
        for name in dsp.MIX_ORDER:
            (staged_dir / f"{name}.flac").replace(song_dir / f"{name}.flac")
    finally:
        signal.signal(signal.SIGTERM, prev)
    if sigterm_received:
        raise SystemExit(128 + signal.SIGTERM)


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
                found = dsp.resample_array(raw, sr_in, SAMPLE_RATE, target_len=target_len)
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


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description="Locked 3-stage SOTA GPU Audio Mix separator for Maple")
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


def _stage_mix_pair(
    tmp_root: Path,
    mix_npy_paths: dict[str, Path],
    full_data: np.ndarray,
    inst: str,
    iso_data: np.ndarray,
) -> Path:
    iso_npy = save_tmp_npy(tmp_root / f"_mix_{inst}.npy", iso_data)
    mix_npy_paths[inst] = iso_npy
    no_iso = (full_data - iso_data).astype(np.float32)
    mix_npy_paths[f"no_{inst}"] = save_tmp_npy(tmp_root / f"_mix_no_{inst}.npy", no_iso)
    return iso_npy


def _run_msst_pass(
    model_key: str,
    audio: np.ndarray,
    keep_stems: set[str],
    model_dir: Path,
    overlap: int,
) -> dict[str, np.ndarray]:
    with MSSTModel(model_key, model_dir=model_dir, num_overlap=overlap) as m:
        stems = m.separate_array(audio, keep_stems=keep_stems)
    free_gpu()
    return stems


def _run_sota_pipeline(
    tmp_root: Path,
    full_npy: Path,
    work_full: np.ndarray,
    mix_npy_paths: dict[str, Path],
    target_len: int,
    model_dir: Path,
    overlap: int,
    progress: bool,
) -> float:
    work_full_wav = tmp_root / "_work_full.wav"
    sf.write(str(work_full_wav), work_full, SAMPLE_RATE, subtype="FLOAT")
    del work_full
    gc.collect()

    sep_dir = tmp_root / "stems"
    sep_dir.mkdir(parents=True, exist_ok=True)

    # --- Stage 1: Vocals scrub on work_full ---
    print(f"\n[Stage 1] Vocals scrub (overlap={overlap})...", flush=True)
    t_s1 = time.time()
    emit_progress(progress, 0.08, "Stage 1/3 — Vocals 1/2 (gabox)")
    voc_1 = extract_vocals_asep(
        VOC_GABOX_CKPT, work_full_wav, model_dir, sep_dir, target_len, overlap
    )
    print(f"  gabox vocals RMS: {dsp.rms_db(voc_1):.2f} dBFS", flush=True)
    voc_1_npy = save_tmp_npy(tmp_root / "_voc1.npy", voc_1)
    del voc_1
    free_gpu()

    emit_progress(progress, 0.18, "Stage 1/3 — Vocals 2/2 (big_beta6x)")
    voc_2 = extract_vocals_asep(
        VOC_BIG_BETA6X_CKPT, work_full_wav, model_dir, sep_dir, target_len, overlap
    )
    print(f"  big_beta6x vocals RMS: {dsp.rms_db(voc_2):.2f} dBFS", flush=True)
    work_full_wav.unlink(missing_ok=True)

    emit_progress(progress, 0.28, "Stage 1/3 — Blending vocals & No Vocals")
    voc_1 = load_tmp_npy(voc_1_npy)
    vocals_data = dsp.avg_wave(voc_1, voc_2)
    del voc_1, voc_2
    voc_1_npy.unlink(missing_ok=True)
    _stage_mix_pair(tmp_root, mix_npy_paths, load_tmp_npy(full_npy), "vocals", vocals_data)
    no_voc_npy = mix_npy_paths["no_vocals"]
    print(
        f"  Final vocals RMS: {dsp.rms_db(vocals_data):.2f} dBFS | "
        f"no_vocals RMS: {dsp.rms_db(load_tmp_npy(no_voc_npy)):.2f} dBFS ({time.time() - t_s1:.1f}s)",
        flush=True,
    )
    del vocals_data
    free_gpu()

    # --- Stage 2: Bass & Drums on no_vocals ---
    print(f"\n[Stage 2] Bass & Drums on no_vocals (overlap={overlap})...", flush=True)
    t_s2 = time.time()
    stage2_specs = (
        (0.32, "Stage 2/3 — Bass & Drums 1/3 (SubRoformer 48 kHz)", "sub_roformer_4stem", "SubRoformer 48k", "sub"),
        (0.42, "Stage 2/3 — Bass & Drums 2/3 (BS-Roformer 4-stem)", "bs_roformer_4stem", "BS-Roformer 4-stem", "bs4"),
        (0.52, "Stage 2/3 — Bass & Drums 3/3 (BS-Roformer-SW)", "bs_roformer_sw", "BS-Roformer-SW", "sw"),
    )
    bass_npys: list[Path] = []
    drums_npys: list[Path] = []
    for pct, label, model_key, log_name, tag in stage2_specs:
        emit_progress(progress, pct, label)
        stems = _run_msst_pass(
            model_key, load_tmp_npy(no_voc_npy), {"bass", "drums"}, model_dir, overlap
        )
        bass_arr = stems.pop("bass")
        drums_arr = stems.pop("drums")
        del stems
        print(
            f"  {log_name} bass RMS: {dsp.rms_db(bass_arr):.2f} dBFS | "
            f"drums RMS: {dsp.rms_db(drums_arr):.2f} dBFS",
            flush=True,
        )
        bass_npys.append(save_tmp_npy(tmp_root / f"_bass_{tag}.npy", bass_arr))
        drums_npys.append(save_tmp_npy(tmp_root / f"_drums_{tag}.npy", drums_arr))
        del bass_arr, drums_arr

    emit_progress(progress, 0.62, "Stage 2/3 — Blending bass & drums")
    drums_data = dsp.avg_wave(*(load_tmp_npy(p) for p in drums_npys))
    for p in drums_npys:
        p.unlink(missing_ok=True)
    drums_npy = _stage_mix_pair(
        tmp_root, mix_npy_paths, load_tmp_npy(full_npy), "drums", drums_data
    )
    drums_final_rms = dsp.rms_db(drums_data)
    del drums_data
    gc.collect()

    bass_data = dsp.smooth_softmax_stft_n(
        [load_tmp_npy(p) for p in bass_npys],
        power=3.0,
        n_fft=4096,
        hop=1024,
        sigma=(1.0, 1.5),
    )
    for p in bass_npys:
        p.unlink(missing_ok=True)
    bass_npy = _stage_mix_pair(
        tmp_root, mix_npy_paths, load_tmp_npy(full_npy), "bass", bass_data
    )
    bass_final_rms = dsp.rms_db(bass_data)
    del bass_data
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
    del harmonic_no_bass

    stage3_specs = (
        (0.66, "Stage 3/3 — Guitar 1/3 (BS-Roformer-SW)", "bs_roformer_sw", "BS-Roformer-SW", "sw"),
        (0.75, "Stage 3/3 — Guitar 2/3 (becruily Guitar)", "becruily_guitar", "becruily Guitar", "bg"),
        (0.83, "Stage 3/3 — Guitar 3/3 (MVSEP Mega 53)", "mvsep_mega_53", "MVSEP Mega 53", "mega"),
    )
    guitar_npys: list[Path] = []
    for pct, label, model_key, log_name, tag in stage3_specs:
        emit_progress(progress, pct, label)
        stems = _run_msst_pass(
            model_key, load_tmp_npy(harm_npy), {"guitar"}, model_dir, overlap
        )
        gtr_arr = stems.pop("guitar") if "guitar" in stems else next(iter(stems.values()))
        del stems
        print(f"  {log_name} guitar RMS: {dsp.rms_db(gtr_arr):.2f} dBFS", flush=True)
        guitar_npys.append(save_tmp_npy(tmp_root / f"_gtr_{tag}.npy", gtr_arr))
        del gtr_arr
    harm_npy.unlink(missing_ok=True)

    emit_progress(progress, 0.91, "Stage 3/3 — Blending guitar")
    guitar_data = dsp.median_fft_magnitude(
        *(load_tmp_npy(p) for p in guitar_npys),
        n_fft=4096,
        hop=1024,
    )
    for p in guitar_npys:
        p.unlink(missing_ok=True)
    _stage_mix_pair(tmp_root, mix_npy_paths, load_tmp_npy(full_npy), "guitar", guitar_data)
    print(f"  Final guitar RMS: {dsp.rms_db(guitar_data):.2f} dBFS ({time.time() - t_s3:.1f}s)", flush=True)
    del guitar_data
    free_gpu()
    return 0.94


def _run_fast_pipeline(
    tmp_root: Path,
    work_full: np.ndarray,
    mix_npy_paths: dict[str, Path],
    model_dir: Path,
    overlap: int,
    progress: bool,
) -> float:
    print(f"\n[Fast] Single-pass BS-Roformer-SW (overlap={overlap})...", flush=True)
    t_fast = time.time()
    emit_progress(progress, 0.10, "Fast pass — Separating 4 stems (BS-Roformer-SW)")
    stems = _run_msst_pass(
        "bs_roformer_sw", work_full, set(dsp.INSTRUMENTS), model_dir, overlap
    )
    for inst in ("vocals", "bass", "drums", "guitar"):
        iso = stems.pop(inst)
        _stage_mix_pair(tmp_root, mix_npy_paths, work_full, inst, iso)
        print(f"  Fast {inst} RMS: {dsp.rms_db(iso):.2f} dBFS", flush=True)
        del iso
    del stems
    print(f"  Fast pass finished ({time.time() - t_fast:.1f}s)", flush=True)
    return 0.85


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
            src_file, is_lossy = resolve_reseparate_source(song_dir, force_lossy=args.force_lossy)
            if is_lossy:
                print(
                    f"WARNING: --force-lossy enabled; re-separating from lossy source {src_file} "
                    "(quality may degrade compared to lossless full.flac)",
                    flush=True,
                )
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
        orig_peak_db = dsp.dbfs(dsp.peak_val(full_data))
        orig_rms_db = dsp.rms_db(full_data)
        work_full, pre_scale = dsp.prescale_audio(full_data)
        del full_data
        print(
            f"Loaded {args.slug}: {target_len / SAMPLE_RATE:.2f}s | "
            f"peak={orig_peak_db:.2f} dBFS | rms={orig_rms_db:.2f} dBFS | "
            f"pre_scale={dsp.dbfs(pre_scale):.4f} dB",
            flush=True,
        )
        full_npy = save_tmp_npy(tmp_root / "_mix_full.npy", work_full)
        mix_npy_paths: dict[str, Path] = {"full": full_npy}

        if args.quality == "sota":
            pipeline_name = "sota-3stage-cascade"
            finalize_pct = _run_sota_pipeline(
                tmp_root, full_npy, work_full, mix_npy_paths, target_len, args.model_dir, overlap, args.progress
            )
            del work_full
        else:
            pipeline_name = "fast-single-pass-sw"
            finalize_pct = _run_fast_pipeline(
                tmp_root, work_full, mix_npy_paths, args.model_dir, overlap, args.progress
            )
            del work_full

        emit_progress(args.progress, finalize_pct, "Finalizing 9 dithered FLAC Audio Mixes (shared gain)")
        staged_dir = tmp_root / "final_flacs"
        staged_dir.mkdir(parents=True, exist_ok=True)
        mixes, dsp_telemetry = dsp.finalize_mixes_from_npy(
            staged_dir, mix_npy_paths, pre_scale=pre_scale, sr=SAMPLE_RATE
        )
        max_complement_residual_db = compute_max_complement_residual_db(staged_dir)
        _commit_staged_flacs(staged_dir, song_dir)

        # Ensure deterministic key ordering in summary
        mixes = {k: mixes[k] for k in dsp.MIX_ORDER}

        summary = {
            "slug": args.slug,
            "quality": args.quality,
            "pipeline": pipeline_name,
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
