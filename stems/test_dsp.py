import json
import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import soundfile as sf

STEMS_DIR = Path(__file__).resolve().parent
if str(STEMS_DIR) not in sys.path:
    sys.path.insert(0, str(STEMS_DIR))


class TestDspIsolationAndHelpers(unittest.TestCase):
    def test_import_dsp_does_not_import_torch_or_audio_separator(self) -> None:
        code = (
            f"import sys; sys.path.insert(0, {str(STEMS_DIR)!r}); "
            "import dsp; "
            "assert 'torch' not in sys.modules, 'torch imported'; "
            "assert 'audio_separator' not in sys.modules, 'audio_separator imported'; "
            "assert 'msst_runner' not in sys.modules, 'msst_runner imported'; "
            "print('OK')"
        )
        proc = subprocess.run(
            [sys.executable, "-c", code],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr or proc.stdout)
        self.assertEqual(proc.stdout.strip(), "OK")

    def test_constants_match_spec(self) -> None:
        import dsp

        self.assertEqual(dsp.SAMPLE_RATE, 48000)
        self.assertEqual(dsp.MODEL_SR_44K, 44100)
        self.assertEqual(dsp.PRE_SCALE_DBFS, -3.0)
        self.assertAlmostEqual(dsp.PRE_SCALE_LIN, 10.0 ** (-3.0 / 20.0), places=12)
        self.assertEqual(dsp.TARGET_TP_DBTP, -1.01)
        self.assertAlmostEqual(
            dsp.TARGET_TP_LIN, 0.999 * (10.0 ** (-1.0 / 20.0)), places=12
        )
        self.assertEqual(dsp.INSTRUMENTS, ("bass", "guitar", "vocals", "drums"))
        self.assertEqual(
            dsp.MIX_ORDER,
            (
                "full",
                "bass",
                "no_bass",
                "guitar",
                "no_guitar",
                "vocals",
                "no_vocals",
                "drums",
                "no_drums",
            ),
        )

    def test_dbfs_rms_db_peak_val_and_avg_wave(self) -> None:
        import dsp

        self.assertAlmostEqual(dsp.dbfs(1.0), 0.0, places=9)
        self.assertAlmostEqual(dsp.dbfs(0.5), -6.0205999, places=5)
        self.assertEqual(dsp.dbfs(0.0), -120.0)
        self.assertEqual(dsp.dbfs(1e-7), -120.0)

        t = np.arange(48000, dtype=np.float64) / 48000.0
        sine = np.sin(2.0 * math.pi * 1000.0 * t).astype(np.float32)
        self.assertAlmostEqual(dsp.rms_db(sine), -3.0103, places=3)
        self.assertEqual(dsp.rms_db(np.zeros((0, 2), dtype=np.float32)), -120.0)

        self.assertAlmostEqual(dsp.peak_val(np.array([-0.8, 0.3], dtype=np.float32)), 0.8, places=6)
        self.assertEqual(dsp.peak_val(np.zeros((0, 2), dtype=np.float32)), 0.0)

        # Accumulates in float64 so huge cancelling offsets retain precision
        a = np.full((4, 2), 1e8 + 1.0, dtype=np.float64)
        b = np.full((4, 2), -1e8 + 3.0, dtype=np.float64)
        avg = dsp.avg_wave(a, b)
        self.assertEqual(avg.dtype, np.float32)
        np.testing.assert_allclose(avg, np.full((4, 2), 2.0, dtype=np.float32), atol=1e-6)

        with self.assertRaises(ValueError):
            dsp.avg_wave()
        with self.assertRaises(ValueError):
            dsp.avg_wave(np.zeros((4, 2), dtype=np.float32), np.zeros((5, 2), dtype=np.float32))


class TestResampleArray(unittest.TestCase):
    def test_48k_44k_round_trip_preserves_sine_and_length(self) -> None:
        import dsp

        n = 48000
        t = np.arange(n, dtype=np.float64) / 48000.0
        src = np.stack(
            [
                0.5 * np.sin(2.0 * math.pi * 440.0 * t),
                0.25 * np.sin(2.0 * math.pi * 880.0 * t),
            ],
            axis=1,
        ).astype(np.float32)

        down = dsp.resample_array(src, 48000, 44100)
        up = dsp.resample_array(down, 44100, 48000, target_len=n)

        self.assertEqual(up.shape, src.shape)
        self.assertEqual(up.dtype, np.float32)
        # Interior samples should closely match the original sine with zero shift.
        np.testing.assert_allclose(up[200:-200], src[200:-200], atol=1e-3)

    def test_boundary_line_padding_keeps_dc_flat_at_edges(self) -> None:
        import dsp

        dc = np.full((4800, 2), 0.5, dtype=np.float32)
        down = dsp.resample_array(dc, 48000, 44100)
        up = dsp.resample_array(down, 44100, 48000, target_len=len(dc))
        # padtype="line" prevents zero-pad ringing/dip at the start and end edges
        # (within resample_poly's ~4e-4 Kaiser FIR ripple).
        np.testing.assert_allclose(up, dc, atol=1e-3)

    def test_general_ratio_trim_pad_1d_and_invalid_sr(self) -> None:
        import dsp

        sig_1d = np.full((1600,), 0.25, dtype=np.float32)
        up = dsp.resample_array(sig_1d, 32000, 48000)
        self.assertEqual(up.ndim, 1)
        self.assertEqual(len(up), 2400)
        np.testing.assert_allclose(up, 0.25, atol=1e-3)

        trimmed = dsp.resample_array(sig_1d, 48000, 48000, target_len=1000)
        self.assertEqual(trimmed.shape, (1000,))

        padded = dsp.resample_array(sig_1d, 48000, 48000, target_len=2000)
        self.assertEqual(padded.shape, (2000,))
        np.testing.assert_allclose(padded[1600:], 0.0)

        with self.assertRaises(ValueError):
            dsp.resample_array(sig_1d, 0, 48000)
        with self.assertRaises(ValueError):
            dsp.resample_array(sig_1d, 48000, -1)


class TestSmoothSoftmaxStft(unittest.TestCase):
    def test_3way_blend_preserves_strong_tone(self) -> None:
        import dsp

        n = 16384
        t = np.arange(n, dtype=np.float64) / 48000.0
        tone = (0.6 * np.sin(2.0 * math.pi * 200.0 * t)).astype(np.float32)
        strong = np.stack([tone, tone], axis=1)
        weak = strong * 0.05
        silent = np.zeros_like(strong)

        blended = dsp.smooth_softmax_stft_n([strong, weak, silent], power=3.0)
        self.assertEqual(blended.shape, strong.shape)
        self.assertEqual(blended.dtype, np.float32)
        self.assertTrue(np.all(np.isfinite(blended)))
        # With power=3.0, the strong estimate dominates almost completely in the interior.
        np.testing.assert_allclose(blended[2048:-2048], strong[2048:-2048], atol=2e-3)

    def test_identical_inputs_reconstruct_and_two_way_alias_matches(self) -> None:
        import dsp

        n = 12288
        t = np.arange(n, dtype=np.float64) / 48000.0
        a = np.stack(
            [
                0.4 * np.sin(2.0 * math.pi * 300.0 * t),
                0.3 * np.sin(2.0 * math.pi * 500.0 * t),
            ],
            axis=1,
        ).astype(np.float32)
        b = (0.2 * a).astype(np.float32)

        same = dsp.smooth_softmax_stft_n([a, a, a])
        np.testing.assert_allclose(same[2048:-2048], a[2048:-2048], atol=1e-4)

        pair_n = dsp.smooth_softmax_stft_n([a, b], power=3.0)
        pair_2 = dsp.smooth_softmax_stft(a, b, power=3.0)
        np.testing.assert_allclose(pair_2, pair_n, atol=1e-6)

    def test_silent_inputs_with_extreme_powers_remain_finite(self) -> None:
        import dsp

        z = np.zeros((8192, 2), dtype=np.float32)
        for p in (-3.0, 6.0):
            out = dsp.smooth_softmax_stft_n([z, z, z], power=p)
            self.assertTrue(np.all(np.isfinite(out)))

    def test_validation_errors(self) -> None:
        import dsp

        a = np.zeros((8192, 2), dtype=np.float32)
        b = np.zeros((4096, 2), dtype=np.float32)
        with self.assertRaises(ValueError):
            dsp.smooth_softmax_stft_n([a])
        with self.assertRaises(ValueError):
            dsp.smooth_softmax_stft_n([a, b])
        with self.assertRaises(ValueError):
            dsp.smooth_softmax_stft_n([np.zeros((8192,), dtype=np.float32), np.zeros((8192,), dtype=np.float32)])

    def test_chunked_matches_single_block(self) -> None:
        import dsp

        rng = np.random.default_rng(123)
        n = 120000  # 2.5 s @ 48 kHz -> multiple 1 s blocks
        a = (0.3 * rng.standard_normal((n, 2))).astype(np.float32)
        b = (0.3 * rng.standard_normal((n, 2))).astype(np.float32)
        c = (0.3 * rng.standard_normal((n, 2))).astype(np.float32)

        single = dsp.smooth_softmax_stft_n([a, b, c], _block_samples=10_000_000)
        chunked = dsp.smooth_softmax_stft_n([a, b, c], _block_samples=48000)
        self.assertEqual(chunked.shape, single.shape)
        self.assertTrue(np.all(np.isfinite(chunked)))
        diff = float(np.max(np.abs(chunked - single)))
        self.assertLess(diff, 1e-5, f"chunked softmax mismatch: {diff}")


class TestMedianFftMagnitude(unittest.TestCase):
    def test_selects_magnitude_median_not_lexicographic_median(self) -> None:
        import dsp

        n = 16384
        t = np.arange(n, dtype=np.float64) / 48000.0
        base = np.sin(2.0 * math.pi * 468.75 * t).astype(np.float32)  # exact FFT bin for n_fft=4096 @ 48k
        # Lexicographic ordering by real/complex value would pick +0.1 (between -0.5 and +1.0).
        # Magnitude ordering (0.1 < 0.5 < 1.0) must pick -0.5 with inverted phase.
        a = np.stack([0.1 * base, 0.1 * base], axis=1)
        b = np.stack([-0.5 * base, -0.5 * base], axis=1)
        c = np.stack([1.0 * base, 1.0 * base], axis=1)

        med = dsp.median_fft_magnitude(a, b, c, n_fft=4096, hop=1024, sr=48000)
        self.assertEqual(med.shape, b.shape)
        self.assertEqual(med.dtype, np.float32)
        np.testing.assert_allclose(med[2048:-2048], b[2048:-2048], atol=1e-3)

    def test_rejects_even_or_fewer_than_three_arrays(self) -> None:
        import dsp

        x = np.zeros((8192, 2), dtype=np.float32)
        with self.assertRaises(ValueError):
            dsp.median_fft_magnitude(x, x)
        with self.assertRaises(ValueError):
            dsp.median_fft_magnitude(x, x, x, x)

    def test_chunked_matches_single_block(self) -> None:
        import dsp

        rng = np.random.default_rng(456)
        n = 120000  # 2.5 s @ 48 kHz -> multiple 1 s blocks
        a = (0.3 * rng.standard_normal((n, 2))).astype(np.float32)
        b = (0.3 * rng.standard_normal((n, 2))).astype(np.float32)
        c = (0.3 * rng.standard_normal((n, 2))).astype(np.float32)

        single = dsp.median_fft_magnitude(a, b, c, _block_samples=10_000_000)
        chunked = dsp.median_fft_magnitude(a, b, c, _block_samples=48000)
        self.assertEqual(chunked.shape, single.shape)
        self.assertTrue(np.all(np.isfinite(chunked)))
        diff = float(np.max(np.abs(chunked - single)))
        self.assertLess(diff, 1e-5, f"chunked median mismatch: {diff}")


class TestTruePeakAndPrescale(unittest.TestCase):
    def test_true_peak_4x_detects_intersample_peak(self) -> None:
        import dsp

        # fs/4 square-ish alternation [+, +, -, -, ...] reconstructs sqrt(2) * 0.8 ≈ 1.131.
        pattern = np.array([0.8, 0.8, -0.8, -0.8], dtype=np.float32)
        wave = np.tile(pattern, 256)[:, None]
        wave = np.repeat(wave, 2, axis=1)
        tp = dsp.true_peak_4x(wave)
        self.assertGreater(tp, 1.1)
        self.assertAlmostEqual(tp, 0.8 * math.sqrt(2.0), delta=0.05)
        self.assertEqual(dsp.true_peak_4x(np.zeros((0, 2), dtype=np.float32)), 0.0)

    def test_prescale_audio_scales_hot_input_and_leaves_quiet_untouched(self) -> None:
        import dsp

        hot = np.full((128, 2), 1.0, dtype=np.float32)
        work_hot, pre_scale = dsp.prescale_audio(hot)
        self.assertAlmostEqual(pre_scale, dsp.PRE_SCALE_LIN, places=6)
        self.assertAlmostEqual(dsp.peak_val(work_hot), dsp.PRE_SCALE_LIN, places=6)
        self.assertEqual(work_hot.dtype, np.float32)

        quiet = np.full((128, 2), 0.25, dtype=np.float32)
        work_quiet, pre_scale_q = dsp.prescale_audio(quiet)
        self.assertEqual(pre_scale_q, 1.0)
        np.testing.assert_array_equal(work_quiet, quiet)


class TestTpdfDitherAndWriteFlac(unittest.TestCase):
    def test_tpdf_dither_is_deterministic_bounded_and_has_1lsb_spread(self) -> None:
        import dsp

        silence = np.zeros((100000, 2), dtype=np.float32)
        d1 = dsp.tpdf_dither_16(silence, rng=np.random.default_rng(42))
        d2 = dsp.tpdf_dither_16(silence, rng=np.random.default_rng(42))
        np.testing.assert_array_equal(d1, d2)
        self.assertEqual(d1.dtype, np.float32)
        self.assertAlmostEqual(float(np.mean(d1)), 0.0, delta=1e-6)
        # Variance of (u1 - u2) where u1, u2 ~ U(0, 1) is 1/6; std = sqrt(1/6) / 32768.
        expected_std = math.sqrt(1.0 / 6.0) / 32768.0
        self.assertAlmostEqual(float(np.std(d1)), expected_std, delta=expected_std * 0.05)

        extreme = np.array([[1.5, -1.5], [1.0, -1.0]], dtype=np.float32)
        clamped = dsp.tpdf_dither_16(extreme, rng=np.random.default_rng(7))
        self.assertLessEqual(float(np.max(clamped)), 32767.0 / 32768.0)
        self.assertGreaterEqual(float(np.min(clamped)), -1.0)

    def test_write_flac_16_dithered_is_atomic_pcm16_and_returns_stats(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            out_path = Path(tmp) / "sub" / "demo.flac"
            t = np.arange(4800, dtype=np.float64) / 48000.0
            tone = (0.25 * np.sin(2.0 * math.pi * 440.0 * t)).astype(np.float32)
            stereo = np.stack([tone, tone], axis=1)

            stats = dsp.write_flac_16_dithered(
                out_path, stereo, sr=48000, rng=np.random.default_rng(99)
            )
            self.assertTrue(out_path.is_file())
            self.assertFalse(out_path.with_suffix(".tmp.flac").exists())

            info = sf.info(str(out_path))
            self.assertEqual(info.format, "FLAC")
            self.assertEqual(info.subtype, "PCM_16")
            self.assertEqual(info.samplerate, 48000)
            self.assertEqual(info.channels, 2)
            self.assertEqual(info.frames, 4800)

            self.assertAlmostEqual(stats["duration"], 0.1, places=3)
            self.assertEqual(stats["clips"], 0)
            self.assertIn("peak_dbfs", stats)
            self.assertIn("true_peak_dbtp", stats)
            self.assertIn("rms_dbfs", stats)
            self.assertIn("size_mb", stats)


def _make_synthetic_9_mixes(
    n: int = 24000,
    hot_no_bass: bool = False,
    quiet_scale: float = 1.0,
) -> dict[str, np.ndarray]:
    rng = np.random.default_rng(2026)
    t = np.arange(n, dtype=np.float64) / 48000.0
    env = 0.5 + 0.5 * np.sin(2.0 * math.pi * 3.0 * t + 0.4)
    bass = (
        np.stack(
            [0.22 * np.sin(2.0 * math.pi * 80.0 * t), 0.22 * np.sin(2.0 * math.pi * 82.0 * t)],
            axis=1,
        )
        * env[:, None]
        + 0.04 * rng.standard_normal((n, 2))
    ) * quiet_scale
    guitar = (
        np.stack(
            [0.20 * np.sin(2.0 * math.pi * 330.0 * t), 0.20 * np.sin(2.0 * math.pi * 335.0 * t)],
            axis=1,
        )
        * env[:, None]
        + 0.04 * rng.standard_normal((n, 2))
    ) * quiet_scale
    vocals = (
        np.stack(
            [0.14 * np.sin(2.0 * math.pi * 660.0 * t), 0.14 * np.sin(2.0 * math.pi * 665.0 * t)],
            axis=1,
        )
        * env[:, None]
        + 0.03 * rng.standard_normal((n, 2))
    ) * quiet_scale
    drums = (
        np.stack(
            [0.18 * np.sin(2.0 * math.pi * 120.0 * t), 0.18 * np.sin(2.0 * math.pi * 125.0 * t)],
            axis=1,
        )
        * env[:, None]
        + 0.04 * rng.standard_normal((n, 2))
    ) * quiet_scale
    if hot_no_bass:
        # Opposite-phase bass boosts no_bass = full - bass well past 0 dBTP.
        bass = -bass * 1.4
    full = (bass + guitar + vocals + drums).astype(np.float32)
    if hot_no_bass:
        # Boost full so no_bass = full - bass clearly overshoots +1.0 dBTP.
        full = (full * 0.9 + np.stack([0.6 * np.sin(2.0 * math.pi * 1000.0 * t)] * 2, axis=1)).astype(np.float32)
    mixes = {
        "full": full.astype(np.float32),
        "bass": bass.astype(np.float32),
        "no_bass": (full - bass).astype(np.float32),
        "guitar": guitar.astype(np.float32),
        "no_guitar": (full - guitar).astype(np.float32),
        "vocals": vocals.astype(np.float32),
        "no_vocals": (full - vocals).astype(np.float32),
        "drums": drums.astype(np.float32),
        "no_drums": (full - drums).astype(np.float32),
    }
    return mixes


class TestFinalizeMixesFromNpy(unittest.TestCase):
    def test_hot_mix_applies_one_shared_gain_across_all_nine_mixes(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            npy_dir = root / "npy"
            song_dir = root / "song"
            npy_dir.mkdir()
            raw_mixes = _make_synthetic_9_mixes(hot_no_bass=True)
            work_full, pre_scale = dsp.prescale_audio(raw_mixes["full"])
            self.assertLess(pre_scale, 1.0)

            npy_paths: dict[str, Path] = {}
            for name, arr in raw_mixes.items():
                p = npy_dir / f"{name}.npy"
                np.save(str(p), (arr * pre_scale).astype(np.float32))
                npy_paths[name] = p

            mix_stats, telemetry = dsp.finalize_mixes_from_npy(
                song_dir, npy_paths, pre_scale=pre_scale, sr=48000, rng=np.random.default_rng(1)
            )
            self.assertEqual(set(mix_stats.keys()), set(dsp.MIX_ORDER))
            self.assertLess(telemetry["shared_gain"], 1.0)
            self.assertLess(telemetry["shared_gain_db"], 0.0)
            self.assertLessEqual(telemetry["max_true_peak_dbtp"], -1.0)

            # Every mix including full was scaled by the exact same shared_gain.
            full_disk, _ = sf.read(str(song_dir / "full.flac"), dtype="float32", always_2d=True)
            expected_full = raw_mixes["full"] * telemetry["shared_gain"]
            np.testing.assert_allclose(full_disk, expected_full, atol=2.0 / 32768.0)

    def test_quiet_mix_never_amplifies(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            npy_dir = root / "npy"
            song_dir = root / "song"
            npy_dir.mkdir()
            raw_mixes = _make_synthetic_9_mixes(quiet_scale=0.25)
            npy_paths: dict[str, Path] = {}
            for name, arr in raw_mixes.items():
                p = npy_dir / f"{name}.npy"
                np.save(str(p), arr)
                npy_paths[name] = p

            _, telemetry = dsp.finalize_mixes_from_npy(
                song_dir, npy_paths, pre_scale=1.0, sr=48000, rng=np.random.default_rng(2)
            )
            self.assertEqual(telemetry["shared_gain"], 1.0)
            self.assertEqual(telemetry["shared_gain_db"], 0.0)
            self.assertEqual(telemetry["pre_scale_db"], 0.0)


def _write_finalized_song(
    root: Path,
    name: str = "song",
    n: int = 24000,
    silent_vocals: bool = False,
) -> Path:
    import dsp

    npy_dir = root / f"{name}_npy"
    song_dir = root / name
    npy_dir.mkdir(parents=True, exist_ok=True)
    raw = _make_synthetic_9_mixes(n=n, quiet_scale=0.5)
    if silent_vocals:
        raw["vocals"] = np.zeros_like(raw["vocals"])
        raw["no_vocals"] = raw["full"].copy()
    npy_paths = {}
    for k, arr in raw.items():
        p = npy_dir / f"{k}.npy"
        np.save(str(p), arr)
        npy_paths[k] = p
    dsp.finalize_mixes_from_npy(song_dir, npy_paths, pre_scale=1.0, sr=48000, rng=np.random.default_rng(123))
    return song_dir


class TestLagVerifyAndCli(unittest.TestCase):
    def test_lag_samples_detects_aligned_delayed_leading_and_silent(self) -> None:
        import dsp

        rng = np.random.default_rng(11)
        ref = rng.standard_normal((8192, 2)).astype(np.float32) * 0.1
        self.assertEqual(dsp.lag_samples(ref, ref), 0)

        delayed = np.concatenate([np.zeros((17, 2), dtype=np.float32), ref[:-17]], axis=0)
        self.assertEqual(dsp.lag_samples(ref, delayed), 17)

        leading = np.concatenate([ref[11:], np.zeros((11, 2), dtype=np.float32)], axis=0)
        self.assertEqual(dsp.lag_samples(ref, leading), -11)

        silent = np.zeros_like(ref)
        self.assertEqual(dsp.lag_samples(ref, silent), 0)
        self.assertEqual(dsp.lag_samples(silent, ref), 0)

    def test_verify_song_mixes_passes_valid_song_including_silent_vocals(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            song_dir = _write_finalized_song(Path(tmp), silent_vocals=True)
            report = dsp.verify_song_mixes(song_dir, expected_duration=0.5)
            self.assertTrue(report["passed"], msg=report["failures"])
            self.assertEqual(report["failures"], [])
            self.assertEqual(report["max_abs_lag"], 0)
            self.assertLessEqual(report["max_complement_residual_db"], -90.0)
            self.assertEqual(report["total_clips"], 0)
            self.assertLessEqual(report["max_true_peak_dbtp"], -1.0)
            self.assertLessEqual(report["max_gain_mismatch_db"], 0.01)

    def test_verify_song_mixes_fails_gate1_lag(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            song_dir = _write_finalized_song(Path(tmp))
            no_bass, sr = sf.read(str(song_dir / "no_bass.flac"), dtype="float32", always_2d=True)
            shifted = np.concatenate([np.zeros((12, 2), dtype=np.float32), no_bass[:-12]], axis=0)
            sf.write(str(song_dir / "no_bass.flac"), shifted, sr, format="FLAC", subtype="PCM_16")

            report = dsp.verify_song_mixes(song_dir)
            self.assertFalse(report["passed"])
            self.assertFalse(report["gates"]["gate1_lag_ok"])

    def test_verify_song_mixes_fails_gate2_complement_residual(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            song_dir = _write_finalized_song(Path(tmp))
            no_gtr, sr = sf.read(str(song_dir / "no_guitar.flac"), dtype="float32", always_2d=True)
            rng = np.random.default_rng(5)
            noisy = np.clip(no_gtr + rng.standard_normal(no_gtr.shape).astype(np.float32) * 0.005, -0.9, 0.9)
            sf.write(str(song_dir / "no_guitar.flac"), noisy, sr, format="FLAC", subtype="PCM_16")

            report = dsp.verify_song_mixes(song_dir)
            self.assertFalse(report["passed"])
            self.assertFalse(report["gates"]["gate2_complement_ok"])

    def test_verify_song_mixes_fails_gate3_clips(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            song_dir = _write_finalized_song(Path(tmp))
            drums, sr = sf.read(str(song_dir / "drums.flac"), dtype="float32", always_2d=True)
            drums[100, 0] = -1.0
            sf.write(str(song_dir / "drums.flac"), drums, sr, format="FLAC", subtype="PCM_16")

            report = dsp.verify_song_mixes(song_dir)
            self.assertFalse(report["passed"])
            self.assertFalse(report["gates"]["gate3_no_clips_ok"])
            self.assertGreater(report["total_clips"], 0)

    def test_verify_song_mixes_fails_gate4_true_peak_even_below_full_scale(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            song_dir = _write_finalized_song(Path(tmp), n=4096)
            pattern = np.array([0.85, 0.85, -0.85, -0.85], dtype=np.float32)
            wave = np.repeat(np.tile(pattern, 1024)[:, None], 2, axis=1)
            sf.write(str(song_dir / "drums.flac"), wave, 48000, format="FLAC", subtype="PCM_16")

            report = dsp.verify_song_mixes(song_dir)
            self.assertFalse(report["passed"])
            self.assertFalse(report["gates"]["gate4_true_peak_ok"])
            self.assertGreater(report["max_true_peak_dbtp"], -1.0)

    def test_verify_song_mixes_fails_gate5_loudness_duration_and_missing(self) -> None:
        import dsp

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # (a) attenuate no_bass by -0.5 dB
            s1 = _write_finalized_song(root, name="gain_no_bass")
            nb, sr = sf.read(str(s1 / "no_bass.flac"), dtype="float32", always_2d=True)
            sf.write(str(s1 / "no_bass.flac"), nb * (10.0 ** (-0.5 / 20.0)), sr, format="FLAC", subtype="PCM_16")
            r1 = dsp.verify_song_mixes(s1)
            self.assertFalse(r1["passed"])
            self.assertFalse(r1["gates"]["gate5_loudness_and_duration_ok"])
            self.assertGreater(r1["max_gain_mismatch_db"], 0.1)

            # (b) attenuate smaller drums stem by -0.4 dB (2-param LS fit must catch it)
            s2 = _write_finalized_song(root, name="gain_drums")
            dr, sr = sf.read(str(s2 / "drums.flac"), dtype="float32", always_2d=True)
            sf.write(str(s2 / "drums.flac"), dr * (10.0 ** (-0.4 / 20.0)), sr, format="FLAC", subtype="PCM_16")
            r2 = dsp.verify_song_mixes(s2)
            self.assertFalse(r2["passed"])
            self.assertFalse(r2["gates"]["gate5_loudness_and_duration_ok"])
            self.assertGreater(abs(r2["pairs"]["drums"]["best_fit_gain_db"]), 0.2)

            # (c) mismatched sample count
            s3 = _write_finalized_song(root, name="bad_len")
            voc, sr = sf.read(str(s3 / "vocals.flac"), dtype="float32", always_2d=True)
            sf.write(str(s3 / "vocals.flac"), voc[:-100], sr, format="FLAC", subtype="PCM_16")
            r3 = dsp.verify_song_mixes(s3)
            self.assertFalse(r3["passed"])
            self.assertFalse(r3["gates"]["gate5_loudness_and_duration_ok"])

            # (d) expected_duration mismatch
            s4 = _write_finalized_song(root, name="bad_dur")
            r4 = dsp.verify_song_mixes(s4, expected_duration=1.25)
            self.assertFalse(r4["passed"])
            self.assertFalse(r4["gates"]["gate5_loudness_and_duration_ok"])

            # (e) missing file
            s5 = _write_finalized_song(root, name="missing_file")
            (s5 / "vocals.flac").unlink()
            r5 = dsp.verify_song_mixes(s5)
            self.assertFalse(r5["passed"])
            self.assertIn("vocals.flac", r5["missing_files"])

    def test_cli_verify_song_exit_codes_and_json_output(self) -> None:
        dsp_py = STEMS_DIR / "dsp.py"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            good = _write_finalized_song(root, name="good")
            bad = _write_finalized_song(root, name="bad")
            (bad / "bass.flac").unlink()

            ok_proc = subprocess.run(
                [sys.executable, str(dsp_py), "--verify-song", str(good)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(ok_proc.returncode, 0, msg=ok_proc.stderr or ok_proc.stdout)
            ok_data = json.loads(ok_proc.stdout)
            self.assertTrue(ok_data["passed"])

            fail_proc = subprocess.run(
                [sys.executable, str(dsp_py), "--verify-song", str(bad)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(fail_proc.returncode, 0)
            fail_data = json.loads(fail_proc.stdout)
            self.assertFalse(fail_data["passed"])

            multi_proc = subprocess.run(
                [sys.executable, str(dsp_py), "--verify-song", str(good), str(bad)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(multi_proc.returncode, 0)
            multi_data = json.loads(multi_proc.stdout)
            self.assertFalse(multi_data["passed"])
            self.assertEqual(len(multi_data["songs"]), 2)
            self.assertTrue(multi_data["songs"][0]["passed"])
            self.assertFalse(multi_data["songs"][1]["passed"])


if __name__ == "__main__":
    unittest.main()
