import json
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
    build_arg_parser,
    load_full_audio,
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
            mock.patch.object(separate_song, "peak_val", return_value=0.5),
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
                mock.patch.object(separate_song, "peak_val", return_value=0.5),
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
                mock.patch.object(separate_song, "peak_val", return_value=0.5),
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
                mock.patch.object(separate_song, "peak_val", return_value=0.5),
            ):
                out = load_full_audio(tmp_root / "bad.flac", tmp_root)
                self.assertIs(out, fake_data)
                run_mock.assert_called_once()
                self.assertFalse(conv.exists())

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
        ap = build_arg_parser()
        default_args = ap.parse_args(["--reseparate", "--slug", "demo"])
        self.assertFalse(default_args.force_lossy)
        forced_args = ap.parse_args(["--reseparate", "--slug", "demo", "--force-lossy"])
        self.assertTrue(forced_args.force_lossy)


if __name__ == "__main__":
    unittest.main()
