import hashlib
import json
import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import numpy as np
import soundfile as sf

STEMS_DIR = Path(__file__).resolve().parent
if str(STEMS_DIR) not in sys.path:
    sys.path.insert(0, str(STEMS_DIR))


def _make_clean_song_mixes(duration_s: float = 8.0, sr: int = 48000) -> dict[str, np.ndarray]:
    """Build deterministic multi-band stereo 48 kHz mixes summing cleanly to full."""
    n = int(round(duration_s * sr))
    t = np.arange(n, dtype=np.float64) / float(sr)
    rng = np.random.default_rng(272)

    # Rich, steady harmonic backing across sub, bass_low_mid, body, presence, and air.
    sub = 0.08 * np.sin(2.0 * math.pi * 55.0 * t)
    low_mid = 0.10 * np.sin(2.0 * math.pi * 140.0 * t)
    body = 0.10 * np.sin(2.0 * math.pi * 440.0 * t) + 0.06 * np.sin(2.0 * math.pi * 660.0 * t)
    presence = 0.07 * np.sin(2.0 * math.pi * 1760.0 * t) + 0.04 * np.sin(2.0 * math.pi * 2800.0 * t)
    air = 0.03 * np.sin(2.0 * math.pi * 6500.0 * t) + 0.015 * rng.standard_normal(n)

    def stereo(mono: np.ndarray, offset: float = 0.0) -> np.ndarray:
        r = np.roll(mono, int(round(offset * sr)))
        return np.stack([mono, r], axis=1).astype(np.float32)

    guitar = stereo(0.55 * body + 0.45 * presence, offset=0.0002)
    bass = stereo(0.85 * sub + 0.70 * low_mid, offset=0.0001)
    vocals = stereo(0.35 * body + 0.35 * presence + 0.15 * np.sin(2.0 * math.pi * 520.0 * t), offset=0.0003)
    drums = stereo(0.55 * sub + 0.35 * low_mid + 0.85 * air, offset=0.00015)

    full = (bass + guitar + vocals + drums).astype(np.float32)
    # Keep headroom well below -1 dBTP so PCM_16 FLAC writes never clip.
    peak = float(np.max(np.abs(full)))
    if peak > 0.65:
        scale = 0.65 / peak
        full = (full * scale).astype(np.float32)
        bass = (bass * scale).astype(np.float32)
        guitar = (guitar * scale).astype(np.float32)
        vocals = (vocals * scale).astype(np.float32)
        drums = (drums * scale).astype(np.float32)

    return {
        "full": full,
        "bass": bass,
        "no_bass": (full - bass).astype(np.float32),
        "guitar": guitar,
        "no_guitar": (full - guitar).astype(np.float32),
        "vocals": vocals,
        "no_vocals": (full - vocals).astype(np.float32),
        "drums": drums,
        "no_drums": (full - drums).astype(np.float32),
    }


def _write_song_dir(root: Path, mixes: dict[str, np.ndarray], sr: int = 48000) -> Path:
    root.mkdir(parents=True, exist_ok=True)
    for name, arr in mixes.items():
        sf.write(str(root / f"{name}.flac"), arr, sr, format="FLAC", subtype="PCM_16")
    return root


class TestRestoreMixIsolationAndConfig(unittest.TestCase):
    def test_import_restore_mix_does_not_import_torch_or_msst(self) -> None:
        code = (
            f"import sys\nsys.path.insert(0, {str(STEMS_DIR)!r})\n"
            "import restore_mix\n"
            "for mod in ('torch', 'audio_separator', 'msst_runner', 'apollo_restorer'):\n"
            "    assert mod not in sys.modules, f'{mod} imported'\n"
            "print('OK')\n"
        )
        proc = subprocess.run(
            [sys.executable, "-c", code],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr or proc.stdout)
        self.assertEqual(proc.stdout.strip(), "OK")

    def test_sub_bands_and_detection_config_validation(self) -> None:
        import restore_mix

        self.assertEqual(
            restore_mix.SUB_BANDS,
            (
                ("sub", 20.0, 80.0),
                ("bass_low_mid", 80.0, 250.0),
                ("body", 250.0, 1000.0),
                ("presence", 1000.0, 4000.0),
                ("air", 4000.0, 16000.0),
            ),
        )
        cfg = restore_mix.DetectionConfig()
        self.assertEqual(cfg.n_fft, 4096)
        self.assertEqual(cfg.hop, 1024)
        self.assertEqual(cfg.active_threshold_dbfs, -45.0)
        self.assertEqual(cfg.rolling_window_s, 30.0)
        self.assertLess(cfg.t_low, cfg.t_high)
        self.assertEqual(cfg.min_gap_ms, 150.0)
        self.assertEqual(cfg.min_duration_ms, 250.0)
        self.assertEqual(cfg.pad_ms, 150.0)

        with self.assertRaises(ValueError):
            restore_mix.DetectionConfig(t_low=0.6, t_high=0.6)
        with self.assertRaises(ValueError):
            restore_mix.DetectionConfig(t_low=0.7, t_high=0.5)
        with self.assertRaises(ValueError):
            restore_mix.DetectionConfig(t_low=0.0, t_high=0.5)


class TestLoadCanonicalMixes(unittest.TestCase):
    def test_loads_default_all_four_and_subset(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            song_dir = _write_song_dir(Path(tmp) / "song", _make_clean_song_mixes(duration_s=1.0))

            full, mixes = restore_mix.load_canonical_instrument_mixes(song_dir, None)
            self.assertEqual(full.shape, (48000, 2))
            self.assertEqual(full.dtype, np.float32)
            self.assertEqual(list(mixes.keys()), ["bass", "guitar", "vocals", "drums"])
            for iso, no_iso in mixes.values():
                self.assertEqual(iso.shape, (48000, 2))
                self.assertEqual(no_iso.shape, (48000, 2))

            full2, sub = restore_mix.load_canonical_instrument_mixes(song_dir, ["guitar", "bass"])
            self.assertEqual(full2.shape, (48000, 2))
            self.assertEqual(list(sub.keys()), ["guitar", "bass"])

    def test_fails_fast_on_invalid_instrument_missing_file_and_mismatch(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # Invalid instrument name / empty list
            s_ok = _write_song_dir(root / "ok", _make_clean_song_mixes(duration_s=0.5))
            with self.assertRaises(ValueError):
                restore_mix.load_canonical_instrument_mixes(s_ok, [])
            with self.assertRaises(ValueError):
                restore_mix.load_canonical_instrument_mixes(s_ok, ["synth"])

            # Missing full.flac
            s_no_full = _write_song_dir(root / "no_full", _make_clean_song_mixes(duration_s=0.5))
            (s_no_full / "full.flac").unlink()
            with self.assertRaises(FileNotFoundError):
                restore_mix.load_canonical_instrument_mixes(s_no_full, ["guitar"])

            # Missing no_guitar.flac
            s_no_gtr = _write_song_dir(root / "no_gtr", _make_clean_song_mixes(duration_s=0.5))
            (s_no_gtr / "no_guitar.flac").unlink()
            with self.assertRaises(FileNotFoundError):
                restore_mix.load_canonical_instrument_mixes(s_no_gtr, ["guitar"])

            # Mismatched sample count
            s_len = _write_song_dir(root / "bad_len", _make_clean_song_mixes(duration_s=0.5))
            arr, sr = sf.read(str(s_len / "no_guitar.flac"), dtype="float32", always_2d=True)
            sf.write(str(s_len / "no_guitar.flac"), arr[:-100], sr, format="FLAC", subtype="PCM_16")
            with self.assertRaises(ValueError):
                restore_mix.load_canonical_instrument_mixes(s_len, ["guitar"])

            # Wrong sample rate
            s_sr = _write_song_dir(root / "bad_sr", _make_clean_song_mixes(duration_s=0.5))
            arr, _ = sf.read(str(s_sr / "guitar.flac"), dtype="float32", always_2d=True)
            sf.write(str(s_sr / "guitar.flac"), arr, 44100, format="FLAC", subtype="PCM_16")
            with self.assertRaises(ValueError):
                restore_mix.load_canonical_instrument_mixes(s_sr, ["guitar"])

            # Mono channel count
            s_ch = _write_song_dir(root / "bad_ch", _make_clean_song_mixes(duration_s=0.5))
            arr, sr = sf.read(str(s_ch / "guitar.flac"), dtype="float32", always_2d=True)
            sf.write(str(s_ch / "guitar.flac"), arr[:, :1], sr, format="FLAC", subtype="PCM_16")
            with self.assertRaises(ValueError):
                restore_mix.load_canonical_instrument_mixes(s_ch, ["guitar"])


class TestDetectSpectralHoles(unittest.TestCase):
    def test_clean_mix_and_silence_produce_zero_false_positives(self) -> None:
        import restore_mix

        mixes = _make_clean_song_mixes(duration_s=8.0)
        res = restore_mix.detect_spectral_holes(
            mixes["full"], mixes["guitar"], mixes["no_guitar"]
        )
        self.assertEqual(res.windows, [], msg=f"Unexpected windows: {res.windows}")
        self.assertEqual(res.coverage_pct, 0.0)
        self.assertLess(res.max_score, 0.35)

        silent = np.zeros_like(mixes["full"])
        res_silent = restore_mix.detect_spectral_holes(silent, silent, silent)
        self.assertEqual(res_silent.active_frames, 0)
        self.assertEqual(res_silent.windows, [])
        self.assertEqual(res_silent.max_score, 0.0)

    def test_legitimate_solo_passage_produces_zero_false_positives(self) -> None:
        import restore_mix

        sr = 48000
        mixes = _make_clean_song_mixes(duration_s=8.0, sr=sr)
        full = mixes["full"].copy()
        iso = mixes["guitar"].copy()
        no_iso = mixes["no_guitar"].copy()

        # Replace 3.0s..5.5s with a clean legitimate solo: Full ≈ Iso, No ≈ 0.
        s0, s1 = int(3.0 * sr), int(5.5 * sr)
        t = np.arange(s1 - s0, dtype=np.float64) / float(sr)
        solo_mono = (
            0.22 * np.sin(2.0 * math.pi * 440.0 * t)
            + 0.14 * np.sin(2.0 * math.pi * 660.0 * t)
            + 0.10 * np.sin(2.0 * math.pi * 1320.0 * t)
        ).astype(np.float32)
        solo = np.stack([solo_mono, solo_mono], axis=1)
        full[s0:s1] = solo
        iso[s0:s1] = solo * 0.98
        no_iso[s0:s1] = solo * 0.02

        res = restore_mix.detect_spectral_holes(full, iso, no_iso, sr=sr)
        self.assertEqual(res.windows, [], msg=f"Solo falsely flagged: {res.windows}")
        self.assertEqual(res.coverage_pct, 0.0)

    def test_detects_synthetic_spectral_hole_dropout_within_tight_tolerance(self) -> None:
        import restore_mix

        sr = 48000
        mixes = _make_clean_song_mixes(duration_s=10.0, sr=sr)
        full = mixes["full"].copy()
        iso = mixes["guitar"].copy()
        no_iso = mixes["no_guitar"].copy()

        # Inject a 2.0s severe ducking / spectral hole from 4.0s to 6.0s in no_guitar
        # while iso does NOT cleanly take over (genuine hollowed dropout).
        hole_start, hole_end = 4.0, 6.0
        s0, s1 = int(hole_start * sr), int(hole_end * sr)
        no_iso[s0:s1] *= 0.06

        cfg = restore_mix.DetectionConfig(pad_ms=150.0)
        res = restore_mix.detect_spectral_holes(full, iso, no_iso, sr=sr, config=cfg)

        self.assertEqual(len(res.windows), 1, msg=f"Expected 1 window, got {res.windows}")
        win = res.windows[0]
        raw_start_s = win.raw_start_sample / float(sr)
        raw_end_s = win.raw_end_sample / float(sr)
        self.assertAlmostEqual(raw_start_s, hole_start, delta=0.15)
        self.assertAlmostEqual(raw_end_s, hole_end, delta=0.15)
        self.assertAlmostEqual(win.start_s, hole_start - 0.15, delta=0.15)
        self.assertAlmostEqual(win.end_s, hole_end + 0.15, delta=0.15)
        self.assertGreaterEqual(win.peak_score, cfg.t_high)
        self.assertGreater(win.indicators["deficit"], 0.6)
        self.assertGreater(res.coverage_pct, 18.0)
        self.assertLess(res.coverage_pct, 26.0)

    def test_detects_synthetic_phase_cancellation_over_subtraction(self) -> None:
        import restore_mix

        sr = 48000
        mixes = _make_clean_song_mixes(duration_s=10.0, sr=sr)
        full = mixes["full"].copy()
        iso = mixes["guitar"].copy()
        no_iso = mixes["no_guitar"].copy()

        # Inject strong inverted-phase cancellation over 3.0s..5.0s:
        # iso + no_iso still equals full, but E_iso + E_no >> E_full!
        p_start, p_end = 3.0, 5.0
        s0, s1 = int(p_start * sr), int(p_end * sr)
        t = np.arange(s1 - s0, dtype=np.float64) / float(sr)
        cancel_mono = (0.35 * np.sin(2.0 * math.pi * 1200.0 * t)).astype(np.float32)
        cancel = np.stack([cancel_mono, cancel_mono], axis=1)
        iso[s0:s1] += cancel
        no_iso[s0:s1] -= cancel

        res = restore_mix.detect_spectral_holes(full, iso, no_iso, sr=sr)
        self.assertEqual(len(res.windows), 1, msg=f"Expected 1 window, got {res.windows}")
        win = res.windows[0]
        raw_start_s = win.raw_start_sample / float(sr)
        raw_end_s = win.raw_end_sample / float(sr)
        self.assertAlmostEqual(raw_start_s, p_start, delta=0.15)
        self.assertAlmostEqual(raw_end_s, p_end, delta=0.15)
        self.assertGreater(win.indicators["phase_excess"], 0.7)
        self.assertEqual(win.worst_band, "presence")

    def test_detects_single_sub_band_body_dropout(self) -> None:
        import restore_mix
        from scipy import signal

        sr = 48000
        mixes = _make_clean_song_mixes(duration_s=10.0, sr=sr)
        full = mixes["full"].copy()
        iso = mixes["guitar"].copy()
        no_iso = mixes["no_guitar"].copy()

        # Hollow ONLY the "body" sub-band (250-1000 Hz) in no_guitar from 4.0s to 6.0s,
        # leaving sub, bass_low_mid, presence, and air untouched.
        hole_start, hole_end = 4.0, 6.0
        s0, s1 = int(hole_start * sr), int(hole_end * sr)
        sos = signal.butter(6, [250.0, 1000.0], btype="bandstop", fs=sr, output="sos")
        filtered = signal.sosfiltfilt(sos, no_iso, axis=0).astype(np.float32)
        no_iso[s0:s1] = filtered[s0:s1]

        cfg = restore_mix.DetectionConfig(pad_ms=150.0)
        res = restore_mix.detect_spectral_holes(full, iso, no_iso, sr=sr, config=cfg)

        self.assertEqual(len(res.windows), 1, msg=f"Expected 1 window, got {res.windows}")
        win = res.windows[0]
        raw_start_s = win.raw_start_sample / float(sr)
        raw_end_s = win.raw_end_sample / float(sr)
        self.assertAlmostEqual(raw_start_s, hole_start, delta=0.15)
        self.assertAlmostEqual(raw_end_s, hole_end, delta=0.15)
        self.assertEqual(win.worst_band, "body")
        self.assertGreaterEqual(win.peak_score, cfg.t_high)
        self.assertGreater(win.indicators["deficit"], 0.7)

    def test_detect_spectral_holes_gap_merge_spike_reject_and_edge_clamp(self) -> None:
        import restore_mix

        sr = 48000
        mixes = _make_clean_song_mixes(duration_s=8.0, sr=sr)
        full = mixes["full"].copy()
        iso = mixes["guitar"].copy()
        no_iso = mixes["no_guitar"].copy()
        n_samples = len(full)

        # 1) Start boundary dropout (0.0s..0.8s) -> padded start must clamp to 0.
        no_iso[0 : int(0.8 * sr)] *= 0.05
        # 2) Isolated brief spike (2.5s..2.62s = 120 ms < 250 ms) -> must be rejected.
        no_iso[int(2.5 * sr) : int(2.62 * sr)] *= 0.05
        # 3) Two dropouts separated by 80 ms (< 150 ms) -> must merge into one window.
        no_iso[int(4.0 * sr) : int(4.4 * sr)] *= 0.05
        no_iso[int(4.48 * sr) : int(4.9 * sr)] *= 0.05
        # 4) End boundary dropout (7.2s..8.0s) -> padded end must clamp to n_samples.
        no_iso[int(7.2 * sr) : n_samples] *= 0.05

        cfg = restore_mix.DetectionConfig(
            min_gap_ms=150.0,
            min_duration_ms=250.0,
            pad_ms=150.0,
        )
        res = restore_mix.detect_spectral_holes(full, iso, no_iso, sr=sr, config=cfg)

        self.assertEqual(len(res.windows), 3, msg=f"Expected 3 windows, got {res.windows}")
        self.assertEqual(res.windows[0].start_sample, 0)
        self.assertAlmostEqual(res.windows[0].raw_end_sample / float(sr), 0.8, delta=0.15)
        self.assertAlmostEqual(res.windows[1].raw_start_sample / float(sr), 4.0, delta=0.15)
        self.assertAlmostEqual(res.windows[1].raw_end_sample / float(sr), 4.9, delta=0.15)
        self.assertAlmostEqual(res.windows[2].raw_start_sample / float(sr), 7.2, delta=0.15)
        self.assertEqual(res.windows[2].end_sample, n_samples)


class TestHysteresisAndWindowShaping(unittest.TestCase):
    def test_hysteresis_gap_merging_spike_rejection_and_padding_clamping(self) -> None:
        import restore_mix

        sr = 48000
        hop = 1024
        n_samples = int(4.0 * sr)

        # Build a synthetic score trace directly via the shaping/hysteresis helper boundary.
        # 1) Hysteresis: rises above t_high=0.60, stays between t_low=0.35 and t_high=0.60,
        #    must stay in one continuous segment until dropping below t_low.
        scores = np.zeros(100, dtype=np.float64)
        scores[10:15] = 0.75
        scores[15:25] = 0.45
        scores[25:30] = 0.70
        segs = restore_mix._hysteresis_segments(scores, t_low=0.35, t_high=0.60)
        self.assertEqual(segs, [(10, 29)])

        # 2) Gap merging (< 150 ms) & spike rejection (< 250 ms) & edge clamping [0, n_samples].
        # At hop=1024, sr=48000 -> 1 frame = 21.33 ms.
        # - Two segments near start separated by 4 frames (~85 ms < 150 ms) -> merged & clamped at 0.
        # - Isolated spike of 6 frames (~128 ms < 250 ms) -> discarded.
        # - Final segment ending near song end -> padded & clamped to n_samples.
        frame_scores = np.zeros(int(math.ceil(n_samples / hop)), dtype=np.float64)
        raw_segs = [(2, 10), (14, 24), (80, 85), (160, 184)]
        for fs, fe in raw_segs:
            frame_scores[fs : fe + 1] = 0.85

        indicators = {
            "deficit": frame_scores.copy(),
            "phase_excess": np.zeros_like(frame_scores),
            "mask_collapse": frame_scores * 0.8,
            "flatness_crest": frame_scores * 0.4,
        }
        band_scores = np.zeros((len(restore_mix.SUB_BANDS), len(frame_scores)), dtype=np.float64)
        band_scores[2] = frame_scores  # "body"

        cfg = restore_mix.DetectionConfig(
            min_gap_ms=150.0,
            min_duration_ms=250.0,
            pad_ms=200.0,
        )
        windows = restore_mix._shape_windows(
            raw_segs, frame_scores, indicators, band_scores, n_samples, sr, cfg
        )
        self.assertEqual(len(windows), 2)
        # First merged window padded back from 2*hop (42.7 ms) by 200 ms -> clamped to 0.
        self.assertEqual(windows[0].start_sample, 0)
        self.assertEqual(windows[0].raw_start_sample, 2 * hop)
        self.assertEqual(windows[0].raw_end_sample, 25 * hop)
        self.assertEqual(windows[0].worst_band, "body")
        # Second window padded past n_samples -> clamped to n_samples.
        self.assertEqual(windows[1].end_sample, n_samples)

        # With larger min_gap_ms=0, the two early segments (9 frames ~192ms, 11 frames ~235ms)
        # are NOT merged and both are rejected as < 250ms spikes!
        cfg_strict = restore_mix.DetectionConfig(
            min_gap_ms=0.0,
            min_duration_ms=250.0,
            pad_ms=100.0,
        )
        windows_strict = restore_mix._shape_windows(
            raw_segs, frame_scores, indicators, band_scores, n_samples, sr, cfg_strict
        )
        self.assertEqual(len(windows_strict), 1)
        self.assertEqual(windows_strict[0].raw_start_sample, 160 * hop)


def _sha256_map(song_dir: Path) -> dict[str, str]:
    result: dict[str, str] = {}
    for p in sorted(song_dir.glob("*.flac")):
        result[p.name] = hashlib.sha256(p.read_bytes()).hexdigest()
    return result


class TestDetectOnlyCliAndOrchestrator(unittest.TestCase):
    def test_run_restoration_detect_only_deterministic_and_preserves_canonical_flacs(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=8.0)
            s0, s1 = int(3.0 * 48000), int(4.5 * 48000)
            mixes["no_guitar"][s0:s1] *= 0.05
            song_dir = _write_song_dir(root / "song", mixes)
            hashes_before = _sha256_map(song_dir)

            report_path = root / "reports" / "detect.json"
            r1 = restore_mix.run_restoration(
                song_dir,
                instruments=["guitar", "bass"],
                mode="detect-only",
                report_path=report_path,
            )
            r2 = restore_mix.run_restoration(
                song_dir,
                instruments=["guitar", "bass"],
                mode="detect-only",
            )
            self.assertEqual(r1, r2)
            self.assertEqual(r1["mode"], "detect-only")
            self.assertEqual(r1["instruments"], ["guitar", "bass"])
            self.assertEqual(r1["results"]["guitar"]["window_count"], 1)
            self.assertEqual(r1["results"]["bass"]["window_count"], 0)
            self.assertGreater(r1["results"]["guitar"]["coverage_pct"], 0.0)
            self.assertTrue(report_path.is_file())
            self.assertEqual(json.loads(report_path.read_text(encoding="utf-8")), r1)
            self.assertEqual(list(report_path.parent.glob("*.tmp")), [])

            hashes_after = _sha256_map(song_dir)
            self.assertEqual(hashes_after, hashes_before)

            with self.assertRaises(ValueError):
                restore_mix.run_restoration(song_dir, mode="unknown-mode")

    def test_cli_detect_only_subprocess_zero_torch_and_json_report(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=6.0)
            s0, s1 = int(2.0 * 48000), int(3.2 * 48000)
            mixes["no_guitar"][s0:s1] *= 0.05
            song_dir = _write_song_dir(root / "song", mixes)
            report_path = root / "out.json"
            hashes_before = _sha256_map(song_dir)

            # Run CLI in subprocess with torch blocked and verify no forbidden imports.
            code = (
                f"import sys\n"
                f"sys.path.insert(0, {str(STEMS_DIR)!r})\n"
                "import restore_mix\n"
                f"rc = restore_mix.main([{str(song_dir)!r}, '--mode', 'detect-only', "
                f"'--instruments', 'guitar,bass', '--report', {str(report_path)!r}, "
                "'--pad-ms', '120'])\n"
                "assert rc == 0\n"
                "for mod in ('torch', 'audio_separator', 'msst_runner', 'apollo_restorer'):\n"
                "    assert mod not in sys.modules, f'{mod} imported'\n"
            )
            proc = subprocess.run(
                [sys.executable, "-c", code],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr or proc.stdout)
            stdout_data = json.loads(proc.stdout)
            file_data = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(stdout_data, file_data)
            self.assertEqual(stdout_data["instruments"], ["guitar", "bass"])
            self.assertEqual(stdout_data["results"]["guitar"]["window_count"], 1)
            self.assertEqual(_sha256_map(song_dir), hashes_before)

    def test_cli_parse_args_defaults_and_flags(self) -> None:
        import restore_mix

        args = restore_mix.parse_args(["/tmp/fake-song"])
        self.assertEqual(args.song_dir, Path("/tmp/fake-song"))
        self.assertEqual(args.mode, "detect-only")
        self.assertIsNone(args.instruments)
        self.assertIsNone(args.report)
        self.assertEqual(args.t_high, 0.60)
        self.assertEqual(args.t_low, 0.35)
        self.assertEqual(args.min_gap_ms, 150.0)
        self.assertEqual(args.min_duration_ms, 250.0)
        self.assertEqual(args.pad_ms, 150.0)

    def test_cli_fails_fast_on_missing_flac_and_sample_count_mismatch(self) -> None:
        script_path = STEMS_DIR / "restore_mix.py"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            # Missing canonical FLAC (no_guitar.flac deleted)
            missing_dir = _write_song_dir(root / "missing", _make_clean_song_mixes(duration_s=0.5))
            (missing_dir / "no_guitar.flac").unlink()
            proc_missing = subprocess.run(
                [sys.executable, str(script_path), str(missing_dir), "--instruments", "guitar"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc_missing.returncode, 0)
            self.assertIn("no_guitar.flac", proc_missing.stderr)

            # Mismatched sample count
            mismatch_dir = _write_song_dir(root / "mismatch", _make_clean_song_mixes(duration_s=0.5))
            arr, sr = sf.read(str(mismatch_dir / "no_guitar.flac"), dtype="float32", always_2d=True)
            sf.write(
                str(mismatch_dir / "no_guitar.flac"),
                arr[:-120],
                sr,
                format="FLAC",
                subtype="PCM_16",
            )
            proc_mismatch = subprocess.run(
                [sys.executable, str(script_path), str(mismatch_dir), "--instruments", "guitar"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc_mismatch.returncode, 0)
            self.assertIn("sample count", proc_mismatch.stderr)


class TestGatedRestoration(unittest.TestCase):
    def test_restore_config_validation_and_empty_windows_skips_restorer(self) -> None:
        import restore_mix

        cfg = restore_mix.RestoreConfig()
        self.assertEqual(cfg.crossfade_ms, 100.0)
        self.assertEqual(cfg.rms_match_max_db, 3.0)
        self.assertEqual(cfg.rms_neighbor_ms, 200.0)
        self.assertEqual(cfg.target_tp_dbtp, restore_mix.dsp.TARGET_TP_DBTP)

        with self.assertRaises(ValueError):
            restore_mix.RestoreConfig(crossfade_ms=-1.0)
        with self.assertRaises(ValueError):
            restore_mix.RestoreConfig(rms_match_max_db=-0.5)
        with self.assertRaises(ValueError):
            restore_mix.RestoreConfig(rms_neighbor_ms=0.0)
        with self.assertRaises(ValueError):
            restore_mix.RestoreConfig(target_tp_dbtp=0.5)

        canonical = np.ones((4800, 2), dtype=np.float32) * 0.1
        called = False

        def fail_if_called(audio: np.ndarray, sr: int) -> np.ndarray:
            nonlocal called
            called = True
            return audio

        repaired, stats = restore_mix.blend_restored_segments(
            canonical, [], fail_if_called, sr=48000, config=cfg
        )
        self.assertFalse(called)
        self.assertEqual(stats, [])
        self.assertTrue(np.array_equal(repaired, canonical))

    def test_match_segment_rms_clamps_extreme_gains_and_skips_silence(self) -> None:
        import restore_mix

        sr = 48000
        n = 3 * sr
        t = np.arange(n, dtype=np.float64) / float(sr)
        sig = (0.20 * np.sin(2.0 * math.pi * 440.0 * t)).astype(np.float32)
        canonical = np.stack([sig, sig], axis=1)
        s0, s1 = sr, 2 * sr
        dry_seg = canonical[s0:s1].copy()

        # 10x louder wet (+20 dB) clamped to -3.0 dB.
        matched_loud, db_loud = restore_mix.match_segment_rms(
            dry_seg * 10.0, canonical, s0, s1, sr=sr, max_db=3.0, neighbor_ms=200.0
        )
        self.assertAlmostEqual(db_loud, -3.0, places=3)
        self.assertAlmostEqual(
            restore_mix.dsp.rms_db(matched_loud) - restore_mix.dsp.rms_db(dry_seg * 10.0),
            -3.0,
            places=2,
        )

        # 0.1x quieter wet (-20 dB) clamped to +3.0 dB.
        matched_quiet, db_quiet = restore_mix.match_segment_rms(
            dry_seg * 0.1, canonical, s0, s1, sr=sr, max_db=3.0, neighbor_ms=200.0
        )
        self.assertAlmostEqual(db_quiet, 3.0, places=3)
        self.assertAlmostEqual(
            restore_mix.dsp.rms_db(matched_quiet) - restore_mix.dsp.rms_db(dry_seg * 0.1),
            3.0,
            places=2,
        )

        # Silent neighbor (<= -60 dBFS) returns wet unchanged with 0.0 dB.
        silent_can = np.zeros_like(canonical)
        out_s1, db_s1 = restore_mix.match_segment_rms(
            dry_seg, silent_can, s0, s1, sr=sr, max_db=3.0, neighbor_ms=200.0
        )
        self.assertEqual(db_s1, 0.0)
        self.assertTrue(np.array_equal(out_s1, dry_seg))

        # Silent wet (<= -60 dBFS) returns wet unchanged with 0.0 dB.
        silent_wet = np.zeros_like(dry_seg)
        out_s2, db_s2 = restore_mix.match_segment_rms(
            silent_wet, canonical, s0, s1, sr=sr, max_db=3.0, neighbor_ms=200.0
        )
        self.assertEqual(db_s2, 0.0)
        self.assertTrue(np.array_equal(out_s2, silent_wet))

    def test_invokes_restorer_only_on_windows_with_hann_fade_and_rms_clamp(self) -> None:
        import restore_mix

        sr = 48000
        n = 4 * sr
        t = np.arange(n, dtype=np.float64) / float(sr)
        sig = (0.20 * np.sin(2.0 * math.pi * 440.0 * t)).astype(np.float32)
        canonical = np.stack([sig, sig], axis=1)

        s0, s1 = int(1.0 * sr), int(2.0 * sr)
        win = restore_mix.AnomalyWindow(
            start_sample=s0,
            end_sample=s1,
            raw_start_sample=s0 + 7200,
            raw_end_sample=s1 - 7200,
            start_s=1.0,
            end_s=2.0,
            duration_s=1.0,
            peak_score=0.9,
            mean_score=0.8,
            worst_band="body",
            indicators={"deficit": 0.8},
        )

        # Verify raised-cosine window boundary invariants directly.
        w = restore_mix._hann_window_weights(s1 - s0, 4800)
        self.assertEqual(float(w[0]), 0.0)
        self.assertEqual(float(w[-1]), 0.0)

        seen_calls: list[tuple[tuple[int, int], int]] = []

        def loud_restorer(audio: np.ndarray, rate: int) -> np.ndarray:
            seen_calls.append((audio.shape, rate))
            # Return 10x louder audio (+20 dB): must be clamped down to -3.0 dB vs neighbor.
            return (audio * 10.0).astype(np.float32)

        cfg = restore_mix.RestoreConfig(crossfade_ms=100.0, rms_match_max_db=3.0, rms_neighbor_ms=200.0)
        repaired, stats = restore_mix.blend_restored_segments(
            canonical, [win], loud_restorer, sr=sr, config=cfg
        )

        self.assertEqual(seen_calls, [((s1 - s0, 2), sr)])
        self.assertEqual(len(stats), 1)
        # Unflagged samples must be strictly identical verbatim.
        self.assertTrue(np.array_equal(repaired[:s0], canonical[:s0]))
        self.assertTrue(np.array_equal(repaired[s1:], canonical[s1:]))
        # Wet gain vs +20 dB louder output must be clamped strictly to -3.0 dB (not -20 dB).
        self.assertAlmostEqual(stats[0]["rms_match_db"], -3.0, places=3)
        # Smooth Hann edges: zero click/step discontinuity across boundaries.
        edge_in_step = float(np.max(np.abs(repaired[s0] - repaired[s0 - 1])))
        edge_out_step = float(np.max(np.abs(repaired[s1] - repaired[s1 - 1])))
        max_natural_step = float(np.max(np.abs(np.diff(canonical, axis=0)))) * 1.5
        self.assertLessEqual(edge_in_step, max_natural_step)
        self.assertLessEqual(edge_out_step, max_natural_step)

        # Bad restorer outputs (wrong shape / NaN) must fail fast.
        with self.assertRaises(ValueError):
            restore_mix.blend_restored_segments(
                canonical, [win], lambda a, r: a[:-1], sr=sr, config=cfg
            )
        with self.assertRaises(ValueError):
            restore_mix.blend_restored_segments(
                canonical,
                [win],
                lambda a, r: np.full_like(a, np.nan),
                sr=sr,
                config=cfg,
            )

    def test_narrow_window_scales_crossfade_safely(self) -> None:
        import restore_mix

        sr = 48000
        canonical = np.full((sr, 2), 0.1, dtype=np.float32)
        s0, s1 = 10000, 10200  # 200 samples (~4.17 ms) << 100 ms crossfade
        win = restore_mix.AnomalyWindow(
            start_sample=s0,
            end_sample=s1,
            raw_start_sample=s0,
            raw_end_sample=s1,
            start_s=s0 / sr,
            end_s=s1 / sr,
            duration_s=200 / sr,
            peak_score=0.9,
            mean_score=0.8,
            worst_band="body",
            indicators={"deficit": 0.8},
        )
        repaired, stats = restore_mix.blend_restored_segments(
            canonical,
            [win],
            lambda a, r: np.full_like(a, 0.2),
            sr=sr,
            config=restore_mix.RestoreConfig(crossfade_ms=100.0),
        )
        self.assertEqual(stats[0]["crossfade_samples"], 100)
        self.assertTrue(np.array_equal(repaired[:s0], canonical[:s0]))
        self.assertTrue(np.array_equal(repaired[s1:], canonical[s1:]))


class TestSidecarFinalizeAndVerify(unittest.TestCase):
    def _make_song_with_hole(
        self, root: Path, duration_s: float = 4.0
    ) -> tuple[Path, dict[str, np.ndarray], object]:
        import restore_mix

        sr = 48000
        mixes = _make_clean_song_mixes(duration_s=duration_s, sr=sr)
        s0, s1 = int(1.0 * sr), int(2.2 * sr)
        mixes["no_guitar"][s0:s1] *= 0.05
        song_dir = _write_song_dir(root / "song", mixes, sr=sr)
        win = restore_mix.AnomalyWindow(
            start_sample=s0,
            end_sample=s1,
            raw_start_sample=s0 + 7200,
            raw_end_sample=s1 - 7200,
            start_s=1.0,
            end_s=2.2,
            duration_s=1.2,
            peak_score=0.9,
            mean_score=0.8,
            worst_band="body",
            indicators={"deficit": 0.8},
        )
        return song_dir, mixes, win

    def test_bit_identical_outside_windows_when_no_attenuation_needed(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            song_dir, _, win = self._make_song_with_hole(root)
            canonical_f32, _ = sf.read(str(song_dir / "no_guitar.flac"), dtype="float32", always_2d=True)
            canonical_i16, _ = sf.read(str(song_dir / "no_guitar.flac"), dtype="int16", always_2d=True)

            repaired, _ = restore_mix.blend_restored_segments(
                canonical_f32,
                [win],
                lambda a, r: (a * 1.1).astype(np.float32),
                sr=48000,
            )
            sidecar = root / "no_guitar.restored.flac"
            meta = restore_mix.write_restored_sidecar_atomic(
                dest_path=sidecar,
                repaired_f32=repaired,
                canonical_no_path=song_dir / "no_guitar.flac",
                windows=[win],
                sr=48000,
                rng=np.random.default_rng(1),
            )
            self.assertEqual(meta["global_gain"], 1.0)
            self.assertTrue(meta["dithered_flagged_only"])
            self.assertTrue(sidecar.is_file())
            self.assertEqual(list(root.glob("*.tmp*")), [])

            sidecar_i16, sr = sf.read(str(sidecar), dtype="int16", always_2d=True)
            self.assertEqual(sr, 48000)
            self.assertTrue(np.array_equal(sidecar_i16[: win.start_sample], canonical_i16[: win.start_sample]))
            self.assertTrue(np.array_equal(sidecar_i16[win.end_sample :], canonical_i16[win.end_sample :]))

            ver = restore_mix.verify_restored_sidecar(
                sidecar_path=sidecar,
                song_dir=song_dir,
                instrument="guitar",
                windows=[win],
                global_gain=meta["global_gain"],
            )
            self.assertTrue(ver["passed"], msg=f"Verification failed: {ver}")
            self.assertTrue(ver["format_ok"])
            self.assertTrue(ver["lag_ok"])
            self.assertTrue(ver["no_clips_ok"])
            self.assertTrue(ver["true_peak_ok"])
            self.assertTrue(ver["outside_windows_ok"])
            self.assertEqual(ver["lag_samples"], 0)
            self.assertEqual(ver["clips"], 0)
            self.assertLessEqual(ver["true_peak_dbtp"], -1.0)
            self.assertEqual(ver["outside_window_max_diff"], 0.0)
            self.assertIsNotNone(ver["flagged_complement_residual_db"])

    def test_true_peak_attenuation_and_linear_gain_verification(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            song_dir, _, win = self._make_song_with_hole(root)
            canonical_f32, _ = sf.read(str(song_dir / "no_guitar.flac"), dtype="float32", always_2d=True)

            # Inject a hot peak inside the flagged window (exceeding -1.0 dBTP)
            # while staying phase-aligned with full.flac.
            full_f32, _ = sf.read(str(song_dir / "full.flac"), dtype="float32", always_2d=True)
            repaired = canonical_f32.copy()
            repaired[win.start_sample : win.end_sample] = (
                full_f32[win.start_sample : win.end_sample] * 2.5
            )
            self.assertGreater(restore_mix.dsp.true_peak_4x(repaired), restore_mix.dsp.TARGET_TP_LIN)

            sidecar = root / "no_guitar.restored.flac"
            meta = restore_mix.write_restored_sidecar_atomic(
                dest_path=sidecar,
                repaired_f32=repaired,
                canonical_no_path=song_dir / "no_guitar.flac",
                windows=[win],
                sr=48000,
                rng=np.random.default_rng(2),
            )
            self.assertLess(meta["global_gain"], 1.0)
            self.assertFalse(meta["dithered_flagged_only"])

            ver = restore_mix.verify_restored_sidecar(
                sidecar_path=sidecar,
                song_dir=song_dir,
                instrument="guitar",
                windows=[win],
                global_gain=meta["global_gain"],
            )
            self.assertTrue(ver["passed"], msg=f"Verification failed: {ver}")
            self.assertTrue(ver["true_peak_ok"])
            self.assertTrue(ver["no_clips_ok"])
            self.assertTrue(ver["outside_windows_ok"])
            self.assertLessEqual(ver["true_peak_dbtp"], -1.0)
            self.assertEqual(ver["clips"], 0)
            self.assertLessEqual(ver["outside_window_max_diff"], 1e-4)

    def test_tiny_true_peak_overshoot_preserves_unrounded_global_gain(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            song_dir, _, win = self._make_song_with_hole(root)
            canonical_f32, _ = sf.read(
                str(song_dir / "no_guitar.flac"), dtype="float32", always_2d=True
            )
            repaired = canonical_f32.copy()
            sidecar = root / "no_guitar.restored.flac"
            target_tp_lin = float(10.0 ** (restore_mix.dsp.TARGET_TP_DBTP / 20.0))
            tiny_overshoot = target_tp_lin + 1e-9

            with mock.patch.object(
                restore_mix.dsp, "true_peak_4x", return_value=tiny_overshoot
            ):
                meta = restore_mix.write_restored_sidecar_atomic(
                    dest_path=sidecar,
                    repaired_f32=repaired,
                    canonical_no_path=song_dir / "no_guitar.flac",
                    windows=[win],
                    sr=48000,
                    rng=np.random.default_rng(7),
                )

            self.assertLess(meta["global_gain"], 1.0)
            self.assertEqual(round(meta["global_gain"], 8), 1.0)
            self.assertFalse(meta["dithered_flagged_only"])

            ver = restore_mix.verify_restored_sidecar(
                sidecar_path=sidecar,
                song_dir=song_dir,
                instrument="guitar",
                windows=[win],
                global_gain=meta["global_gain"],
            )
            self.assertTrue(ver["passed"], msg=f"Verification failed: {ver}")
            self.assertTrue(ver["outside_windows_ok"])

    def test_verify_catches_lag_clip_peak_and_unflagged_mutation(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            song_dir, _, win = self._make_song_with_hole(root)
            canonical_f32, _ = sf.read(str(song_dir / "no_guitar.flac"), dtype="float32", always_2d=True)

            # 1) Lag violation (shifted by 12 samples).
            lagged = np.roll(canonical_f32, 12, axis=0)
            p_lag = root / "lag.flac"
            sf.write(str(p_lag), lagged, 48000, format="FLAC", subtype="PCM_16")
            v_lag = restore_mix.verify_restored_sidecar(p_lag, song_dir, "guitar", [win], 1.0)
            self.assertFalse(v_lag["passed"])
            self.assertFalse(v_lag["lag_ok"])
            self.assertNotEqual(v_lag["lag_samples"], 0)

            # 2) Clip & true-peak violation.
            clipped = canonical_f32.copy()
            clipped[win.start_sample : win.start_sample + 20] = 1.0
            p_clip = root / "clip.flac"
            sf.write(str(p_clip), clipped, 48000, format="FLAC", subtype="PCM_16")
            v_clip = restore_mix.verify_restored_sidecar(p_clip, song_dir, "guitar", [win], 1.0)
            self.assertFalse(v_clip["passed"])
            self.assertFalse(v_clip["no_clips_ok"])
            self.assertFalse(v_clip["true_peak_ok"])
            self.assertGreater(v_clip["clips"], 0)
            self.assertGreater(v_clip["true_peak_dbtp"], -1.0)

            # 3) Outside-window bit-identity violation.
            mutated = canonical_f32.copy()
            mutated[100, 0] += 0.01
            p_mut = root / "mut.flac"
            sf.write(str(p_mut), mutated, 48000, format="FLAC", subtype="PCM_16")
            v_mut = restore_mix.verify_restored_sidecar(p_mut, song_dir, "guitar", [win], 1.0)
            self.assertFalse(v_mut["passed"])
            self.assertFalse(v_mut["outside_windows_ok"])

            # 4) Informational Gate 2 complement residual inside flagged window does not fail.
            inside_changed = canonical_f32.copy()
            inside_changed[win.start_sample : win.end_sample] = 0.0
            p_in = root / "inside_zero.flac"
            sf.write(str(p_in), inside_changed, 48000, format="FLAC", subtype="PCM_16")
            v_in = restore_mix.verify_restored_sidecar(p_in, song_dir, "guitar", [win], 1.0)
            self.assertTrue(v_in["passed"], msg=f"Unexpected failure: {v_in}")
            self.assertIsNotNone(v_in["flagged_complement_residual_db"])


class TestEndToEndRestoreMode(unittest.TestCase):
    def test_restore_mode_writes_verified_sidecar_skips_clean_and_preserves_canonical_gates(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=8.0)
            s0, s1 = int(3.0 * 48000), int(4.5 * 48000)
            # Only guitar has a spectral hole; bass is clean and must be a no-op.
            mixes["no_guitar"][s0:s1] *= 0.05
            song_dir = _write_song_dir(root / "song", mixes)
            hashes_before = _sha256_map(song_dir)

            output_dir = root / "sidecars"
            report_path = root / "reports" / "restore.json"
            calls = 0

            def fake_restorer(audio: np.ndarray, sr: int) -> np.ndarray:
                nonlocal calls
                calls += 1
                self.assertEqual(sr, 48000)
                return (audio * 1.15).astype(np.float32)

            report = restore_mix.run_restoration(
                song_dir=song_dir,
                instruments=["guitar", "bass"],
                mode="restore",
                output_dir=output_dir,
                report_path=report_path,
                restorer=fake_restorer,
            )

            self.assertEqual(report["mode"], "restore")
            self.assertTrue(report["passed"])
            self.assertEqual(calls, 1)
            self.assertTrue(report_path.is_file())

            gtr = report["results"]["guitar"]
            self.assertEqual(gtr["status"], "restored")
            self.assertIsNotNone(gtr["sidecar_path"])
            sidecar_path = Path(gtr["sidecar_path"])
            self.assertEqual(sidecar_path, output_dir / "no_guitar.restored.flac")
            self.assertTrue(sidecar_path.is_file())
            self.assertIsNotNone(gtr["restoration"])
            self.assertTrue(gtr["verification"]["passed"], msg=f"{gtr['verification']}")
            self.assertTrue(gtr["verification"]["outside_windows_ok"])

            bass = report["results"]["bass"]
            self.assertEqual(bass["status"], "no-op")
            self.assertIsNone(bass["sidecar_path"])
            self.assertEqual(bass["window_count"], 0)
            self.assertFalse((output_dir / "no_bass.restored.flac").exists())

            # All 9 canonical FLACs remain byte-for-byte untouched.
            self.assertEqual(_sha256_map(song_dir), hashes_before)
            # Verify canonical 5-Hard-Gate preservation on a clean song (zero lag by construction).
            sr = 48000
            n = 4 * sr
            t = np.arange(n, dtype=np.float64) / float(sr)
            sub = (0.08 * np.sin(2.0 * math.pi * 55.0 * t)).astype(np.float32)
            body = (0.08 * np.sin(2.0 * math.pi * 440.0 * t)).astype(np.float32)
            vox = (0.06 * np.sin(2.0 * math.pi * 880.0 * t)).astype(np.float32)
            air = (0.04 * np.sin(2.0 * math.pi * 6500.0 * t)).astype(np.float32)
            def st(m: np.ndarray) -> np.ndarray:
                return np.stack([m, m], axis=1)
            b, g, v, d = st(sub), st(body), st(vox), st(air)
            f = (b + g + v + d).astype(np.float32)
            clean_mixes = {
                "full": f,
                "bass": b,
                "no_bass": (f - b).astype(np.float32),
                "guitar": g,
                "no_guitar": (f - g).astype(np.float32),
                "vocals": v,
                "no_vocals": (f - v).astype(np.float32),
                "drums": d,
                "no_drums": (f - d).astype(np.float32),
            }
            clean_dir = _write_song_dir(root / "clean", clean_mixes, sr=sr)
            clean_hashes = _sha256_map(clean_dir)
            r_clean = restore_mix.run_restoration(
                clean_dir,
                mode="restore",
                restorer=lambda a, sr: (_ for _ in ()).throw(
                    AssertionError("should not be called")
                ),
            )
            self.assertTrue(r_clean["passed"])
            self.assertTrue(all(val["status"] == "no-op" for val in r_clean["results"].values()))
            self.assertEqual(_sha256_map(clean_dir), clean_hashes)
            gate_report = restore_mix.dsp.verify_song_mixes(clean_dir)
            self.assertTrue(gate_report["passed"], msg=f"{gate_report['failures']}")

    def test_mid_run_restorer_failure_leaves_no_partial_sidecar_or_tmp(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=6.0)
            s0, s1 = int(2.0 * 48000), int(3.5 * 48000)
            mixes["no_guitar"][s0:s1] *= 0.05
            song_dir = _write_song_dir(root / "song", mixes)
            hashes_before = _sha256_map(song_dir)

            def boom(audio: np.ndarray, sr: int) -> np.ndarray:
                raise RuntimeError("simulated GPU crash")

            with self.assertRaises(RuntimeError):
                restore_mix.run_restoration(
                    song_dir=song_dir,
                    instruments=["guitar"],
                    mode="restore",
                    restorer=boom,
                )

            self.assertFalse((song_dir / "no_guitar.restored.flac").exists())
            self.assertEqual(list(song_dir.glob("*.tmp*")), [])
            self.assertEqual(_sha256_map(song_dir), hashes_before)

    def test_cli_parse_args_supports_restore_flags(self) -> None:
        import restore_mix

        args = restore_mix.parse_args(
            [
                "/tmp/fake-song",
                "--mode",
                "restore",
                "--output-dir",
                "/tmp/out",
                "--crossfade-ms",
                "80",
                "--rms-match-max-db",
                "2.5",
                "--rms-neighbor-ms",
                "250",
            ]
        )
        self.assertEqual(args.mode, "restore")
        self.assertEqual(args.output_dir, Path("/tmp/out"))
        self.assertEqual(args.crossfade_ms, 80.0)
        self.assertEqual(args.rms_match_max_db, 2.5)
        self.assertEqual(args.rms_neighbor_ms, 250.0)

    def test_cli_exits_nonzero_when_report_passed_is_false(self) -> None:
        import restore_mix
        from unittest import mock

        fake_report = {"mode": "restore", "passed": False, "results": {}}
        with mock.patch.object(restore_mix, "run_restoration", return_value=fake_report):
            rc = restore_mix.main(["/tmp/fake-song", "--mode", "restore"])
        self.assertEqual(rc, 1)

    def test_sigterm_during_sidecar_write_cleans_up_temp_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=2.0)
            song_dir = _write_song_dir(root / "song", mixes)
            can_path = song_dir / "no_guitar.flac"
            sidecar = root / "no_guitar.restored.flac"

            code = (
                f"import signal, sys\n"
                f"from pathlib import Path\n"
                f"sys.path.insert(0, {str(STEMS_DIR)!r})\n"
                "import restore_mix, soundfile as sf\n"
                f"can_path = Path({str(can_path)!r})\n"
                f"sidecar = Path({str(sidecar)!r})\n"
                "can_f32, _ = sf.read(str(can_path), dtype='float32', always_2d=True)\n"
                "real_write = sf.write\n"
                "def write_then_sigterm(path, *args, **kwargs):\n"
                "    real_write(path, *args, **kwargs)\n"
                "    signal.raise_signal(signal.SIGTERM)\n"
                "restore_mix.sf.write = write_then_sigterm\n"
                "restore_mix.write_restored_sidecar_atomic(sidecar, can_f32, can_path, [], sr=48000)\n"
            )
            proc = subprocess.run(
                [sys.executable, "-c", code],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertFalse(sidecar.exists())
            self.assertEqual(list(root.glob("*.tmp*")), [])

    def test_full_restore_pipeline_subprocess_zero_torch_isolation(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=6.0)
            s0, s1 = int(2.0 * 48000), int(3.2 * 48000)
            mixes["no_guitar"][s0:s1] *= 0.05
            song_dir = _write_song_dir(root / "song", mixes)
            out_dir = root / "out"

            code = (
                f"import sys\n"
                f"sys.path.insert(0, {str(STEMS_DIR)!r})\n"
                "import restore_mix\n"
                f"rep = restore_mix.run_restoration({str(song_dir)!r}, instruments=['guitar'], "
                f"mode='restore', output_dir={str(out_dir)!r}, "
                "restorer=lambda a, sr: (a * 1.1).astype('float32'))\n"
                "assert rep['passed'] is True, rep\n"
                "assert rep['results']['guitar']['status'] == 'restored'\n"
                "for mod in ('torch', 'audio_separator', 'msst_runner', 'apollo_restorer'):\n"
                "    assert mod not in sys.modules, f'{mod} imported'\n"
                "print('OK')\n"
            )
            proc = subprocess.run(
                [sys.executable, "-c", code],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr or proc.stdout)
            self.assertEqual(proc.stdout.strip(), "OK")

    def test_restore_mode_lazy_loads_apollo_when_anomalies_present(self) -> None:
        import apollo_restorer
        import restore_mix
        from unittest import mock

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=6.0)
            s0, s1 = int(2.0 * 48000), int(3.5 * 48000)
            mixes["no_guitar"][s0:s1] *= 0.05
            song_dir = _write_song_dir(root / "song", mixes)

            class FakeApollo:
                def __init__(self, **kwargs) -> None:
                    self.kwargs = kwargs

                def __enter__(self):
                    return self

                def __exit__(self, exc_type, exc, tb) -> None:
                    return None

                def __call__(self, audio: np.ndarray, sr: int) -> np.ndarray:
                    return audio.copy()

            with mock.patch.object(apollo_restorer, "ApolloRestorer", FakeApollo):
                rep = restore_mix.run_restoration(
                    song_dir=song_dir,
                    instruments=["guitar"],
                    mode="restore",
                    restorer=None,
                )
            self.assertTrue(rep["passed"])
            self.assertEqual(rep["results"]["guitar"]["status"], "restored")


if __name__ == "__main__":
    unittest.main()
