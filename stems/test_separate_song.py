import contextlib
import io
import json
import math
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

STEMS_DIR = Path(__file__).resolve().parent
if str(STEMS_DIR) not in sys.path:
    sys.path.insert(0, str(STEMS_DIR))

import separate_song
from separate_song import (
    _handle_sigterm,
    load_full_audio,
    parse_args,
    register_song,
    resolve_reseparate_source,
)


def _has_real_audio_deps() -> bool:
    if shutil.which("ffmpeg") is None:
        return False
    try:
        import numpy  # noqa: F401
        import soundfile  # noqa: F401
    except ImportError:
        return False
    return True


def _has_real_dsp_deps() -> bool:
    try:
        import numpy  # noqa: F401
        import scipy.signal  # noqa: F401
        import soundfile  # noqa: F401
    except ImportError:
        return False
    return True


class TestRegisterSongSchema(unittest.TestCase):
    def _expected_tracks(self, slug: str) -> dict[str, str]:
        return {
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

    def test_existing_song_without_timelines_gets_canonical_timelines_object(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp)
            reg_path = out_dir / "songs.json"
            reg_path.write_text(
                json.dumps(
                    {
                        "preset_links": {},
                        "songs": [
                            {
                                "slug": "demo",
                                "title": "Old Title",
                                "match": ["demo"],
                                "duration": 100.0,
                                "tracks": {},
                            }
                        ],
                    }
                )
            )

            register_song(out_dir, "demo", "New Title", 123.456, ["demo", "new title"])

            saved = json.loads(reg_path.read_text())
            song = saved["songs"][0]
            self.assertEqual(song["title"], "New Title")
            self.assertEqual(song["duration"], 123.46)
            self.assertEqual(song["tracks"], self._expected_tracks("demo"))
            self.assertEqual(song["timelines"], {"bass": [], "guitar": []})
            self.assertNotIn("timeline", song)

    def test_existing_song_with_timelines_preserves_them(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp)
            reg_path = out_dir / "songs.json"
            existing_timelines = {
                "bass": [{"time": 1.5, "scene": 2}],
                "guitar": [{"time": 3.0, "scene": 3}],
            }
            reg_path.write_text(
                json.dumps(
                    {
                        "preset_links": {},
                        "songs": [
                            {
                                "slug": "demo",
                                "title": "Demo",
                                "match": ["demo"],
                                "duration": 50.0,
                                "tracks": {},
                                "timelines": existing_timelines,
                            }
                        ],
                    }
                )
            )

            register_song(out_dir, "demo", "", 60.0, None)

            song = json.loads(reg_path.read_text())["songs"][0]
            self.assertEqual(song["timelines"], existing_timelines)
            self.assertNotIn("timeline", song)

    def test_existing_song_with_legacy_timeline_preserves_it(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp)
            reg_path = out_dir / "songs.json"
            legacy = [{"time": 2.0, "scene": 1}]
            reg_path.write_text(
                json.dumps(
                    {
                        "preset_links": {},
                        "songs": [
                            {
                                "slug": "demo",
                                "title": "Demo",
                                "match": ["demo"],
                                "duration": 50.0,
                                "tracks": {},
                                "timeline": legacy,
                            }
                        ],
                    }
                )
            )

            register_song(out_dir, "demo", "", 60.0, None)

            song = json.loads(reg_path.read_text())["songs"][0]
            self.assertEqual(song["timeline"], legacy)
            self.assertNotIn("timelines", song)

    def test_new_song_gets_canonical_timelines_object(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp)
            register_song(out_dir, "fresh-song", "Band - Fresh Song", 200.5, None)

            saved = json.loads((out_dir / "songs.json").read_text())
            self.assertEqual(len(saved["songs"]), 1)
            song = saved["songs"][0]
            self.assertEqual(song["slug"], "fresh-song")
            self.assertEqual(song["match"], ["band - fresh song"])
            self.assertEqual(song["tracks"], self._expected_tracks("fresh-song"))
            self.assertEqual(song["timelines"], {"bass": [], "guitar": []})
            self.assertNotIn("timeline", song)


class TestLoadFullAudioAndSignals(unittest.TestCase):
    def _make_fake_sf(self, info_side_effect=None, info_value=None, read_side_effect=None):
        class FakeSoundFileError(RuntimeError):
            pass

        class FakeLibsndfileError(FakeSoundFileError):
            pass

        fake_data = [0.0] * 16
        sf = types.SimpleNamespace(
            SoundFileError=FakeSoundFileError,
            LibsndfileError=FakeLibsndfileError,
            info=mock.Mock(side_effect=info_side_effect, return_value=info_value),
            read=mock.Mock(side_effect=read_side_effect, return_value=(fake_data, 48000)),
        )
        return sf, FakeLibsndfileError, fake_data

    def test_direct_48k_stereo_skips_ffmpeg(self) -> None:
        info = types.SimpleNamespace(samplerate=48000, channels=2)
        sf, _, fake_data = self._make_fake_sf(info_value=info)
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(separate_song, "sf", sf),
            mock.patch.object(separate_song, "run") as run_mock,
        ):
            out = load_full_audio(Path(tmp) / "ok.flac", Path(tmp))
            self.assertIs(out, fake_data)
            run_mock.assert_not_called()
            sf.read.assert_called_once()

    def test_info_libsndfile_error_falls_back_to_ffmpeg_and_cleans_up(self) -> None:
        sf, libsnd_err, fake_data = self._make_fake_sf()
        sf.info.side_effect = libsnd_err("Format not recognised")
        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            conv = tmp_root / "_decoded_48k.wav"

            def fake_run(cmd):
                conv.write_bytes(b"wav")

            with (
                mock.patch.object(separate_song, "sf", sf),
                mock.patch.object(separate_song, "run", side_effect=fake_run) as run_mock,
            ):
                out = load_full_audio(tmp_root / "src.webm", tmp_root)
                self.assertIs(out, fake_data)
                cmd = run_mock.call_args.args[0]
                self.assertEqual(cmd[0], "ffmpeg")
                self.assertIn("-vn", cmd)
                self.assertIn("-ar", cmd)
                self.assertIn("48000", cmd)
                self.assertIn("-ac", cmd)
                self.assertIn("2", cmd)
                self.assertIn("pcm_f32le", cmd)
                self.assertFalse(conv.exists())

    def test_non_48k_or_mono_falls_back_to_ffmpeg_and_cleans_up(self) -> None:
        info = types.SimpleNamespace(samplerate=44100, channels=1)
        sf, _, fake_data = self._make_fake_sf(info_value=info)
        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            conv = tmp_root / "_decoded_48k.wav"

            def fake_run(cmd):
                conv.write_bytes(b"wav")

            with (
                mock.patch.object(separate_song, "sf", sf),
                mock.patch.object(separate_song, "run", side_effect=fake_run) as run_mock,
            ):
                out = load_full_audio(tmp_root / "mono.wav", tmp_root)
                self.assertIs(out, fake_data)
                run_mock.assert_called_once()
                self.assertFalse(conv.exists())

    def test_read_libsndfile_error_falls_back_to_ffmpeg(self) -> None:
        info = types.SimpleNamespace(samplerate=48000, channels=2)
        sf, libsnd_err, fake_data = self._make_fake_sf(info_value=info)
        sf.read.side_effect = [libsnd_err("Corrupt header"), (fake_data, 48000)]
        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            conv = tmp_root / "_decoded_48k.wav"

            def fake_run(cmd):
                conv.write_bytes(b"wav")

            with (
                mock.patch.object(separate_song, "sf", sf),
                mock.patch.object(separate_song, "run", side_effect=fake_run) as run_mock,
            ):
                out = load_full_audio(tmp_root / "bad.flac", tmp_root)
                self.assertIs(out, fake_data)
                run_mock.assert_called_once()
                self.assertFalse(conv.exists())

    @unittest.skipUnless(_has_real_dsp_deps(), "requires numpy, scipy, and soundfile")
    def test_hot_audio_is_returned_unclamped(self) -> None:
        import numpy as real_np
        import soundfile as real_sf

        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            hot_wav = tmp_root / "hot.wav"
            hot = real_np.full((256, 2), 1.2, dtype=real_np.float32)
            real_sf.write(str(hot_wav), hot, 48000, subtype="FLOAT")
            with (
                mock.patch.object(separate_song, "sf", real_sf),
                mock.patch.object(separate_song, "np", real_np),
            ):
                out = load_full_audio(hot_wav, tmp_root)
            real_np.testing.assert_allclose(out, hot)

    def test_handle_sigterm_raises_system_exit(self) -> None:
        with self.assertRaises(SystemExit) as ctx:
            _handle_sigterm(signal.SIGTERM, None)
        self.assertEqual(ctx.exception.code, 128 + signal.SIGTERM)

    @unittest.skipUnless(_has_real_audio_deps(), "requires soundfile, numpy, and ffmpeg")
    def test_real_webm_opus_decode_via_ffmpeg(self) -> None:
        import numpy as real_np
        import soundfile as real_sf

        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            webm = tmp_root / "src.webm"
            subprocess.run(
                [
                    "ffmpeg", "-y", "-hide_banner", "-loglevel", "error",
                    "-f", "lavfi", "-i", "sine=frequency=440:duration=0.2",
                    "-ac", "2", "-c:a", "libopus",
                    str(webm),
                ],
                check=True,
            )
            with (
                mock.patch.object(separate_song, "sf", real_sf),
                mock.patch.object(separate_song, "np", real_np),
            ):
                data = load_full_audio(webm, tmp_root)
            self.assertEqual(data.ndim, 2)
            self.assertEqual(data.shape[1], 2)
            self.assertGreater(data.shape[0], 0)
            self.assertEqual(data.dtype, real_np.float32)
            self.assertTrue(real_np.all(real_np.isfinite(data)))
            self.assertFalse((tmp_root / "_decoded_48k.wav").exists())


class TestParseArgs(unittest.TestCase):
    def test_quality_defaults_set_overlap(self) -> None:
        sota_args = separate_song.parse_args(["--reseparate", "--slug", "demo"])
        self.assertEqual(sota_args.quality, "sota")
        self.assertEqual(sota_args.overlap, 4)

        fast_args = separate_song.parse_args(
            ["--reseparate", "--slug", "demo", "--quality", "fast"]
        )
        self.assertEqual(fast_args.quality, "fast")
        self.assertEqual(fast_args.overlap, 2)

    def test_explicit_overlap_overrides_defaults(self) -> None:
        sota_args = separate_song.parse_args(
            ["--reseparate", "--slug", "demo", "--quality", "sota", "--overlap", "6"]
        )
        self.assertEqual(sota_args.overlap, 6)

        fast_args = separate_song.parse_args(
            ["--reseparate", "--slug", "demo", "--quality", "fast", "--overlap", "3"]
        )
        self.assertEqual(fast_args.overlap, 3)

    def test_invalid_overlap_and_disallowed_flags_fail(self) -> None:
        for bad in (["--overlap", "0"], ["--overlap", "-1"], ["--bigshifts", "2"], ["--tta"]):
            with (
                mock.patch("sys.stderr"),
                self.assertRaises(SystemExit) as ctx,
            ):
                separate_song.parse_args(["--reseparate", "--slug", "demo", *bad])
            self.assertNotEqual(ctx.exception.code, 0)


def _parse_progress_and_summary(stdout: str) -> tuple[list[tuple[float, str]], dict]:
    progress: list[tuple[float, str]] = []
    for line in stdout.splitlines():
        if line.startswith("@@PROGRESS "):
            rest = line[len("@@PROGRESS ") :]
            pct_str, label = rest.split(" ", 1)
            progress.append((float(pct_str), label))

    decoder = json.JSONDecoder()
    summary = None
    idx = 0
    while True:
        pos = stdout.find("{", idx)
        if pos == -1:
            break
        try:
            obj, _end = decoder.raw_decode(stdout[pos:])
            if isinstance(obj, dict) and "mixes" in obj and "pipeline" in obj:
                summary = obj
                break
        except json.JSONDecodeError:
            pass
        idx = pos + 1
    if summary is None:
        raise AssertionError(f"Could not find JSON summary in stdout:\n{stdout}")
    return progress, summary


@unittest.skipUnless(_has_real_dsp_deps(), "requires numpy, scipy, and soundfile")
class TestPipelineOrchestration(unittest.TestCase):
    def _make_hot_signal(self, n: int = 16384):
        import numpy as np

        rng = np.random.default_rng(2026)
        t = np.arange(n, dtype=np.float64) / 48000.0
        env = 0.5 + 0.5 * np.sin(2.0 * math.pi * 4.0 * t + 0.2)
        voc = (
            np.stack(
                [0.14 * np.sin(2.0 * math.pi * 660.0 * t), 0.14 * np.sin(2.0 * math.pi * 664.0 * t)],
                axis=1,
            )
            * env[:, None]
            + 0.08 * rng.standard_normal((n, 2))
        )
        # Positive bass stays correlated with full at lag 0; full peaking at 1.0
        # exercises both prescale_audio (pre_scale < 1.0) and shared_gain (< 1.0).
        bass = (
            np.stack(
                [0.22 * np.sin(2.0 * math.pi * 80.0 * t), 0.22 * np.sin(2.0 * math.pi * 82.0 * t)],
                axis=1,
            )
            * env[:, None]
            + 0.08 * rng.standard_normal((n, 2))
        )
        drums = (
            np.stack(
                [0.18 * np.sin(2.0 * math.pi * 120.0 * t), 0.18 * np.sin(2.0 * math.pi * 125.0 * t)],
                axis=1,
            )
            * env[:, None]
            + 0.08 * rng.standard_normal((n, 2))
        )
        guitar = (
            np.stack(
                [0.18 * np.sin(2.0 * math.pi * 330.0 * t), 0.18 * np.sin(2.0 * math.pi * 335.0 * t)],
                axis=1,
            )
            * env[:, None]
            + 0.08 * rng.standard_normal((n, 2))
        )
        full = (voc + bass + drums + guitar).astype(np.float32)
        # Boost peak to >= 1.0 so prescale_audio engages (pre_scale < 1.0).
        full = (full + np.stack([0.35 * np.sin(2.0 * math.pi * 1000.0 * t)] * 2, axis=1)).astype(np.float32)
        pk = float(np.max(np.abs(full)))
        full = (full * (1.0 / pk)).astype(np.float32)
        return full, {
            "vocals": voc.astype(np.float32),
            "bass": bass.astype(np.float32),
            "drums": drums.astype(np.float32),
            "guitar": guitar.astype(np.float32),
        }

    def _run_mocked_pipeline(
        self,
        argv: list[str],
        src_stems: dict,
        on_model_enter=None,
        scale_overrides: dict[str, dict[str, float]] | None = None,
    ) -> tuple[int, str, list[dict], list[dict], int]:
        import numpy as np
        import soundfile as sf

        sep_calls: list[dict] = []
        msst_calls: list[dict] = []

        class FakeSeparator:
            def __init__(self, **kwargs) -> None:
                self.kwargs = kwargs
                self.model_filename = None

            def load_model(self, model_filename: str) -> None:
                self.model_filename = model_filename

            def separate(self, input_wav: str) -> list[str]:
                sep_calls.append(
                    {
                        "model_filename": self.model_filename,
                        "normalization_threshold": self.kwargs["normalization_threshold"],
                        "amplification_threshold": self.kwargs["amplification_threshold"],
                        "overlap": self.kwargs["mdxc_params"]["overlap"],
                        "input_wav": input_wav,
                    }
                )
                in_audio, sr = sf.read(input_wav, dtype="float32", always_2d=True)
                out_dir = Path(self.kwargs["output_dir"])
                out_path = out_dir / "track_(Vocals).wav"
                # Return a slight scale factor per model so blending is genuinely exercised.
                scale = 0.9 if self.model_filename == separate_song.VOC_GABOX_CKPT else 1.1
                voc = (src_stems["vocals"][: len(in_audio)] * scale).astype(np.float32)
                sf.write(str(out_path), voc, sr, subtype="FLOAT")
                return [out_path.name]

        class FakeMSSTModel:
            def __init__(self, model_key: str, model_dir=None, num_overlap=None, **_kwargs) -> None:
                self.model_key = model_key
                self.model_dir = model_dir
                self.num_overlap = num_overlap

            def __enter__(self):
                if on_model_enter is not None:
                    on_model_enter(self.model_key)
                return self

            def __exit__(self, exc_type, exc, tb) -> None:
                return None

            def separate_array(self, audio_48k, keep_stems=None):
                want = set(keep_stems) if keep_stems is not None else set(src_stems.keys())
                msst_calls.append(
                    {
                        "model_key": self.model_key,
                        "num_overlap": self.num_overlap,
                        "keep_stems": want,
                        "input_audio": audio_48k.copy(),
                    }
                )
                n = len(audio_48k)
                default_scales = {
                    "sub_roformer_4stem": 0.95,
                    "bs_roformer_4stem": 1.00,
                    "bs_roformer_sw": 1.05,
                    "becruily_guitar": 0.98,
                    "mvsep_mega_53": 1.02,
                }
                overrides = (scale_overrides or {}).get(self.model_key, {})
                return {
                    k: (src_stems[k][:n] * overrides.get(k, default_scales.get(self.model_key, 1.0))).astype(np.float32)
                    for k in want
                }

        buf = io.StringIO()
        real_free_gpu = separate_song.free_gpu
        with (
            mock.patch.object(separate_song, "_load_audio_deps", side_effect=separate_song._load_dsp_deps),
            mock.patch.object(separate_song, "Separator", FakeSeparator),
            mock.patch.object(separate_song, "MSSTModel", FakeMSSTModel),
            mock.patch.object(separate_song, "free_gpu", wraps=real_free_gpu) as free_gpu_mock,
            contextlib.redirect_stdout(buf),
        ):
            rc = separate_song.main(argv)
        return rc, buf.getvalue(), sep_calls, msst_calls, free_gpu_mock.call_count

    def test_sota_end_to_end_orchestration_and_hard_gates(self) -> None:
        import dsp
        import numpy as np
        import soundfile as sf

        full, stems = self._make_hot_signal()
        guitar_scales = {
            "bs_roformer_sw": {"guitar": 1.15},
            "becruily_guitar": {"guitar": 0.80},
            "mvsep_mega_53": {"guitar": 1.02},
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out_dir = root / "songs"
            model_dir = root / "models"
            src_wav = root / "input.wav"
            sf.write(str(src_wav), full, 48000, subtype="FLOAT")

            rc, stdout, sep_calls, msst_calls, free_gpu_calls = self._run_mocked_pipeline(
                [
                    "--input", str(src_wav),
                    "--slug", "demo-sota",
                    "--title", "Band - Demo SOTA",
                    "--out-dir", str(out_dir),
                    "--model-dir", str(model_dir),
                    "--quality", "sota",
                    "--register",
                    "--progress",
                ],
                stems,
                scale_overrides=guitar_scales,
            )
            self.assertEqual(rc, 0)

            # Stage 1 vocal checkpoints & normalization flags
            self.assertEqual(
                [c["model_filename"] for c in sep_calls],
                [separate_song.VOC_GABOX_CKPT, separate_song.VOC_BIG_BETA6X_CKPT],
            )
            for c in sep_calls:
                self.assertEqual(c["normalization_threshold"], 1.0)
                self.assertEqual(c["amplification_threshold"], 0.0)
                self.assertEqual(c["overlap"], 4)

            # Stage 2 & 3 exact MSST sequence and keep_stems
            self.assertEqual(
                [(c["model_key"], c["num_overlap"], c["keep_stems"]) for c in msst_calls],
                [
                    ("sub_roformer_4stem", 4, {"bass", "drums"}),
                    ("bs_roformer_4stem", 4, {"bass", "drums"}),
                    ("bs_roformer_sw", 4, {"bass", "drums"}),
                    ("bs_roformer_sw", 4, {"guitar"}),
                    ("becruily_guitar", 4, {"guitar"}),
                    ("mvsep_mega_53", 4, {"guitar"}),
                ],
            )

            # Verify Stage 2 input is work_full - vocals (with 50/50 avg of 0.9 and 1.1 == 1.0).
            work_full, pre_scale = dsp.prescale_audio(full)
            expected_no_vocals = (work_full - stems["vocals"]).astype(np.float32)
            for c in msst_calls[:3]:
                np.testing.assert_allclose(c["input_audio"], expected_no_vocals, atol=1e-5)

            # Verify Stage 3 input is no_vocals - bass - drums.
            expected_drums = dsp.avg_wave(
                stems["drums"] * 0.95, stems["drums"] * 1.00, stems["drums"] * 1.05
            )
            expected_bass = dsp.smooth_softmax_stft_n(
                [stems["bass"] * 0.95, stems["bass"] * 1.00, stems["bass"] * 1.05],
                power=3.0, n_fft=4096, hop=1024, sigma=(1.0, 1.5),
            )
            expected_harm = (expected_no_vocals - expected_bass - expected_drums).astype(np.float32)
            for c in msst_calls[3:]:
                np.testing.assert_allclose(c["input_audio"], expected_harm, atol=1e-5)

            # free_gpu() called after every pass (at least 8 times).
            self.assertGreaterEqual(free_gpu_calls, 8)

            # Monotonic @@PROGRESS covering all 8 passes + finalization and ending at 1.0
            progress, summary = _parse_progress_and_summary(stdout)
            fractions = [p[0] for p in progress]
            self.assertGreaterEqual(len(fractions), 12)
            self.assertEqual(fractions[-1], 1.0)
            self.assertTrue(all(0.0 <= f <= 1.0 for f in fractions))
            self.assertTrue(all(a < b for a, b in zip(fractions, fractions[1:])))

            # Enriched JSON summary
            self.assertEqual(summary["pipeline"], "sota-3stage-cascade")
            self.assertEqual(summary["overlap"], 4)
            self.assertLess(summary["pre_scale_db"], 0.0)
            self.assertLess(summary["shared_gain_db"], 0.0)
            self.assertLessEqual(summary["max_true_peak_dbtp"], -1.0)
            self.assertLessEqual(summary["max_complement_residual_db"], -90.0)
            self.assertEqual(set(summary["mixes"].keys()), set(dsp.MIX_ORDER))

            # Verify Stage 3 guitar output on disk matches median_fft_magnitude (not avg_wave).
            expected_guitar = dsp.median_fft_magnitude(
                stems["guitar"] * 1.15,
                stems["guitar"] * 0.80,
                stems["guitar"] * 1.02,
                n_fft=4096,
                hop=1024,
            )
            shared_gain = 10.0 ** (summary["shared_gain_db"] / 20.0)
            guitar_disk, _ = sf.read(
                str(out_dir / "demo-sota" / "guitar.flac"), dtype="float32", always_2d=True
            )
            np.testing.assert_allclose(
                guitar_disk,
                (expected_guitar / pre_scale) * shared_gain,
                atol=5e-4,
            )

            # All 5 Hard Gates pass on disk
            song_dir = out_dir / "demo-sota"
            report = dsp.verify_song_mixes(song_dir)
            self.assertTrue(report["passed"], msg=report["failures"])

            # Temp dir cleaned up & songs.json registered
            leftovers = [p for p in song_dir.iterdir() if p.name.startswith("bias_sep_")]
            self.assertEqual(leftovers, [])
            reg = json.loads((out_dir / "songs.json").read_text())
            self.assertEqual(reg["songs"][0]["slug"], "demo-sota")

    def test_fast_end_to_end_orchestration_and_overlap_override(self) -> None:
        import dsp
        import numpy as np
        import soundfile as sf

        full, stems = self._make_hot_signal()
        for extra_args, expected_overlap in (([], 2), (["--overlap", "3"], 3)):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                out_dir = root / "songs"
                model_dir = root / "models"
                src_wav = root / "input.wav"
                sf.write(str(src_wav), full, 48000, subtype="FLOAT")

                rc, stdout, sep_calls, msst_calls, _ = self._run_mocked_pipeline(
                    [
                        "--input", str(src_wav),
                        "--slug", "demo-fast",
                        "--out-dir", str(out_dir),
                        "--model-dir", str(model_dir),
                        "--quality", "fast",
                        "--progress",
                        *extra_args,
                    ],
                    stems,
                )
                self.assertEqual(rc, 0)
                self.assertEqual(sep_calls, [])
                self.assertEqual(len(msst_calls), 1)
                c = msst_calls[0]
                self.assertEqual(c["model_key"], "bs_roformer_sw")
                self.assertEqual(c["num_overlap"], expected_overlap)
                self.assertEqual(c["keep_stems"], {"vocals", "bass", "drums", "guitar"})

                work_full, _ = dsp.prescale_audio(full)
                np.testing.assert_allclose(c["input_audio"], work_full, atol=1e-6)

                progress, summary = _parse_progress_and_summary(stdout)
                fractions = [p[0] for p in progress]
                self.assertEqual(fractions[-1], 1.0)
                self.assertTrue(all(a < b for a, b in zip(fractions, fractions[1:])))
                self.assertEqual(summary["pipeline"], "fast-single-pass-sw")
                self.assertEqual(summary["overlap"], expected_overlap)

                report = dsp.verify_song_mixes(out_dir / "demo-fast")
                self.assertTrue(report["passed"], msg=report["failures"])

    def test_mid_run_failure_leaves_existing_flacs_untouched_and_cleans_tmp(self) -> None:
        import soundfile as sf

        full, stems = self._make_hot_signal(n=4096)

        def raise_runtime(model_key: str) -> None:
            if model_key == "bs_roformer_4stem":
                raise RuntimeError("boom in bs_roformer_4stem")

        def send_sigterm(model_key: str) -> None:
            if model_key == "bs_roformer_4stem":
                os.kill(os.getpid(), signal.SIGTERM)

        for exc_cls, on_enter, check_sigterm in (
            (RuntimeError, raise_runtime, False),
            (SystemExit, send_sigterm, True),
        ):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                out_dir = root / "songs"
                song_dir = out_dir / "demo-fail"
                song_dir.mkdir(parents=True)
                full_path = song_dir / "full.flac"
                vocals_path = song_dir / "vocals.flac"
                sf.write(str(full_path), full * 0.5, 48000, format="FLAC", subtype="PCM_16")
                vocals_path.write_bytes(b"SENTINEL_VOCALS")
                orig_full_bytes = full_path.read_bytes()
                prev_handler = signal.getsignal(signal.SIGTERM)

                with self.assertRaises(exc_cls) as ctx:
                    self._run_mocked_pipeline(
                        [
                            "--reseparate",
                            "--slug", "demo-fail",
                            "--out-dir", str(out_dir),
                            "--model-dir", str(root / "models"),
                            "--quality", "sota",
                        ],
                        stems,
                        on_model_enter=on_enter,
                    )

                if check_sigterm:
                    self.assertEqual(ctx.exception.code, 128 + signal.SIGTERM)
                self.assertEqual(signal.getsignal(signal.SIGTERM), prev_handler)
                self.assertEqual(full_path.read_bytes(), orig_full_bytes)
                self.assertEqual(vocals_path.read_bytes(), b"SENTINEL_VOCALS")
                self.assertEqual(
                    sorted(p.name for p in song_dir.iterdir()),
                    ["full.flac", "vocals.flac"],
                )

    def test_mid_finalization_failure_leaves_existing_flacs_untouched(self) -> None:
        import dsp
        import soundfile as sf

        full, stems = self._make_hot_signal(n=4096)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out_dir = root / "songs"
            song_dir = out_dir / "demo-fin-fail"
            song_dir.mkdir(parents=True)
            full_path = song_dir / "full.flac"
            vocals_path = song_dir / "vocals.flac"
            sf.write(str(full_path), full * 0.5, 48000, format="FLAC", subtype="PCM_16")
            vocals_path.write_bytes(b"SENTINEL_VOCALS")
            orig_full_bytes = full_path.read_bytes()

            real_write = dsp.sf.write
            write_calls = 0

            def flaky_write(*args, **kwargs):
                nonlocal write_calls
                write_calls += 1
                if write_calls == 3:
                    raise OSError("simulated disk full")
                return real_write(*args, **kwargs)

            with (
                mock.patch.object(dsp.sf, "write", side_effect=flaky_write),
                self.assertRaises(OSError),
            ):
                self._run_mocked_pipeline(
                    [
                        "--reseparate",
                        "--slug", "demo-fin-fail",
                        "--out-dir", str(out_dir),
                        "--model-dir", str(root / "models"),
                        "--quality", "fast",
                    ],
                    stems,
                )

            self.assertEqual(write_calls, 3)
            self.assertEqual(full_path.read_bytes(), orig_full_bytes)
            self.assertEqual(vocals_path.read_bytes(), b"SENTINEL_VOCALS")
            self.assertEqual(
                sorted(p.name for p in song_dir.iterdir()),
                ["full.flac", "vocals.flac"],
            )


class TestReseparateLossyGuard(unittest.TestCase):
    def test_reseparate_prefers_lossless_full_flac(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            song_dir = Path(tmp)
            for name in ("full.flac", "full.opus", "full.m4a", "full.mp3"):
                (song_dir / name).write_bytes(b"audio")
            src, is_lossy = resolve_reseparate_source(song_dir, force_lossy=False)
            self.assertEqual(src, song_dir / "full.flac")
            self.assertFalse(is_lossy)

    def test_reseparate_blocks_lossy_by_default(self) -> None:
        for ext in ("opus", "m4a", "mp3"):
            with tempfile.TemporaryDirectory() as tmp:
                song_dir = Path(tmp)
                lossy = song_dir / f"full.{ext}"
                lossy.write_bytes(b"audio")
                with self.assertRaises(SystemExit) as ctx:
                    resolve_reseparate_source(song_dir, force_lossy=False)
                msg = str(ctx.exception)
                self.assertIn(f"full.{ext}", msg)
                self.assertIn("degrades", msg)
                self.assertIn("--force-lossy", msg)

    def test_reseparate_force_lossy_selects_priority_order(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            song_dir = Path(tmp)
            for name in ("full.opus", "full.m4a", "full.mp3"):
                (song_dir / name).write_bytes(b"audio")

            src, is_lossy = resolve_reseparate_source(song_dir, force_lossy=True)
            self.assertEqual(src, song_dir / "full.opus")
            self.assertTrue(is_lossy)

            (song_dir / "full.opus").unlink()
            src, is_lossy = resolve_reseparate_source(song_dir, force_lossy=True)
            self.assertEqual(src, song_dir / "full.m4a")
            self.assertTrue(is_lossy)

            (song_dir / "full.m4a").unlink()
            src, is_lossy = resolve_reseparate_source(song_dir, force_lossy=True)
            self.assertEqual(src, song_dir / "full.mp3")
            self.assertTrue(is_lossy)

    def test_reseparate_missing_all_full_keeps_missing_flac_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            song_dir = Path(tmp)
            for force in (False, True):
                with self.assertRaises(SystemExit) as ctx:
                    resolve_reseparate_source(song_dir, force_lossy=force)
                self.assertIn("full.flac", str(ctx.exception))

    def test_cli_parser_accepts_force_lossy_flag(self) -> None:
        default_args = parse_args(["--reseparate", "--slug", "demo"])
        self.assertFalse(default_args.force_lossy)
        forced_args = parse_args(["--reseparate", "--slug", "demo", "--force-lossy"])
        self.assertTrue(forced_args.force_lossy)


if __name__ == "__main__":
    unittest.main()
