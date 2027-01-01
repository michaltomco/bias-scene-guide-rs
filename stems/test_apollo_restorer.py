import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

import numpy as np

STEMS_DIR = Path(__file__).resolve().parent
if str(STEMS_DIR) not in sys.path:
    sys.path.insert(0, str(STEMS_DIR))

import msst_runner


class TestApolloRegistryAndResolution(unittest.TestCase):
    def test_import_apollo_restorer_does_not_import_torch(self) -> None:
        code = (
            f"import sys\nsys.path.insert(0, {str(STEMS_DIR)!r})\n"
            "import apollo_restorer\n"
            "assert 'torch' not in sys.modules, 'torch imported'\n"
            "assert 'audio_separator' not in sys.modules, 'audio_separator imported'\n"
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

    def test_experimental_registry_isolated_from_production_registry(self) -> None:
        import apollo_restorer

        self.assertNotIn("apollo", msst_runner.MODEL_REGISTRY)
        self.assertEqual(len(msst_runner.MODEL_REGISTRY), 5)
        self.assertIn("apollo", apollo_restorer.EXPERIMENTAL_RESTORATION_REGISTRY)

        spec = apollo_restorer.EXPERIMENTAL_RESTORATION_REGISTRY["apollo"]
        self.assertIsInstance(spec, apollo_restorer.RestorationModelSpec)
        self.assertEqual(spec.key, "apollo")
        self.assertEqual(spec.model_type, "apollo")
        self.assertEqual(spec.chunk_size, 132300)
        self.assertEqual(spec.sample_rate, 44100)
        self.assertEqual(spec.target_output_key, "restored")
        self.assertEqual(spec.yaml_filename, "config_apollo.yaml")
        self.assertEqual(spec.ckpt_filename, "apollo_pytorch_model.bin")
        self.assertEqual(
            spec.yaml_url,
            "https://raw.githubusercontent.com/ZFTurbo/Music-Source-Separation-Training/main/configs/config_apollo.yaml",
        )
        self.assertEqual(
            spec.ckpt_url,
            "https://huggingface.co/JusperLee/Apollo/resolve/main/pytorch_model.bin",
        )
        self.assertEqual(spec.default_overlap, 4)
        self.assertEqual(spec.default_amp_dtype, "float16")

    def test_resolve_files_explicit_overrides_and_fail_fast(self) -> None:
        import apollo_restorer

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "custom_apollo.yaml"
            ckpt = root / "apollo_model_uni.ckpt"
            cfg.write_text("model_type: apollo\n", encoding="utf-8")
            ckpt.write_bytes(b"fake-ckpt")

            spec, resolved_cfg, resolved_ckpt = apollo_restorer.resolve_apollo_files(
                "apollo",
                model_dir=root / "models",
                config_path=cfg,
                ckpt_path=ckpt,
            )
            self.assertEqual(spec.key, "apollo")
            self.assertEqual(resolved_cfg, cfg)
            self.assertEqual(resolved_ckpt, ckpt)

            with self.assertRaisesRegex(FileNotFoundError, "checkpoint"):
                apollo_restorer.resolve_apollo_files(
                    "apollo",
                    model_dir=root / "models",
                    config_path=cfg,
                    ckpt_path=root / "missing.ckpt",
                )

            with self.assertRaisesRegex(FileNotFoundError, "config"):
                apollo_restorer.resolve_apollo_files(
                    "apollo",
                    model_dir=root / "models",
                    config_path=root / "missing.yaml",
                    ckpt_path=ckpt,
                )

            with self.assertRaises(KeyError):
                apollo_restorer.resolve_apollo_files("unknown_model")

    def test_resolve_files_prefers_local_msst_config_and_downloads_missing(self) -> None:
        import apollo_restorer

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            model_dir = root / "models"
            msst_dir = root / "msst"
            local_cfg = msst_dir / "configs" / "config_apollo.yaml"
            local_cfg.parent.mkdir(parents=True, exist_ok=True)
            local_cfg.write_text("local msst config\n", encoding="utf-8")

            downloaded: list[tuple[str, Path]] = []

            def fake_download(url: str, dest: Path) -> Path:
                downloaded.append((url, dest))
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_bytes(b"downloaded")
                return dest

            with (
                mock.patch.object(apollo_restorer, "MSST_DIR", msst_dir),
                mock.patch.object(msst_runner, "download_atomic", side_effect=fake_download),
            ):
                spec, resolved_cfg, resolved_ckpt = apollo_restorer.resolve_apollo_files(
                    "apollo", model_dir=model_dir
                )

            self.assertEqual(resolved_cfg, local_cfg)
            self.assertEqual(resolved_ckpt, model_dir / spec.ckpt_filename)
            self.assertEqual(len(downloaded), 1)
            self.assertEqual(downloaded[0][0], spec.ckpt_url)
            self.assertEqual(downloaded[0][1], model_dir / spec.ckpt_filename)


class TestApolloRestorer(unittest.TestCase):
    def _make_fake_torch(
        self,
        *,
        cuda_available: bool = False,
        oom_exc: type[BaseException] = MemoryError,
    ) -> tuple[types.SimpleNamespace, mock.Mock]:
        empty_cache = mock.Mock()
        fake_torch = types.SimpleNamespace(
            cuda=types.SimpleNamespace(
                is_available=lambda: cuda_available,
                empty_cache=empty_cache,
                OutOfMemoryError=oom_exc,
            ),
            backends=types.SimpleNamespace(
                cudnn=types.SimpleNamespace(benchmark=False)
            ),
            device=lambda device_str: types.SimpleNamespace(
                type=str(device_str).split(":", 1)[0]
            ),
            load=mock.Mock(return_value={"state_dict": {"module.w": 1}}),
        )
        return fake_torch, empty_cache

    def test_init_missing_override_fails_fast_without_torch(self) -> None:
        import apollo_restorer

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with mock.patch.object(apollo_restorer, "torch", None):
                with self.assertRaisesRegex(FileNotFoundError, "config"):
                    apollo_restorer.ApolloRestorer(config_path=root / "missing.yaml")
                with self.assertRaisesRegex(FileNotFoundError, "checkpoint"):
                    apollo_restorer.ApolloRestorer(ckpt_path=root / "missing.ckpt")

    def test_instantiation_without_torch_raises_import_error(self) -> None:
        import apollo_restorer

        with mock.patch.object(apollo_restorer, "torch", None):
            with mock.patch.dict(sys.modules, {"torch": None}):
                with self.assertRaisesRegex(ImportError, "PyTorch"):
                    apollo_restorer.ApolloRestorer()

    def test_enter_configures_apollo_chunk_size_and_exit_cleans_gpu(self) -> None:
        import apollo_restorer

        fake_config = types.SimpleNamespace(
            training=types.SimpleNamespace(
                model_type="apollo",
                use_amp=True,
                amp_dtype="float16",
                target_instrument="restored",
            ),
            audio=types.SimpleNamespace(sample_rate=44100, chunk_size=441000),
            inference=types.SimpleNamespace(num_overlap=2, batch_size=4, chunk_size=441000),
        )
        fake_model = mock.MagicMock()
        fake_model.load_state_dict.return_value = ([], [])

        captured: dict[str, object] = {}

        def fake_get_model(model_type: str, yaml_path: str):
            captured["model_type"] = model_type
            captured["yaml_path"] = yaml_path
            return fake_model, fake_config

        fake_utils_settings = types.ModuleType("utils.settings")
        fake_utils_settings.get_model_from_config = fake_get_model
        fake_utils_model_utils = types.ModuleType("utils.model_utils")
        fake_utils_model_utils.unwrap_release_checkpoint = lambda sd: sd
        fake_utils_model_utils.strip_compile_prefix = lambda sd: sd
        fake_utils = types.ModuleType("utils")
        fake_utils.settings = fake_utils_settings
        fake_utils.model_utils = fake_utils_model_utils

        fake_torch, empty_cache = self._make_fake_torch(cuda_available=True)
        spec = apollo_restorer.EXPERIMENTAL_RESTORATION_REGISTRY["apollo"]

        with (
            mock.patch.object(
                apollo_restorer,
                "resolve_apollo_files",
                return_value=(spec, Path("/fake/apollo.yaml"), Path("/fake/apollo.ckpt")),
            ),
            mock.patch.object(apollo_restorer, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {
                    "utils": fake_utils,
                    "utils.settings": fake_utils_settings,
                    "utils.model_utils": fake_utils_model_utils,
                },
            ),
        ):
            restorer = apollo_restorer.ApolloRestorer(device="cuda:0", num_overlap=6)
            with restorer as loaded:
                self.assertEqual(captured["model_type"], "apollo")
                self.assertEqual(captured["yaml_path"], str(Path("/fake/apollo.yaml")))
                self.assertEqual(loaded.model_type, "apollo")
                self.assertEqual(loaded.model_sr, 44100)
                self.assertEqual(loaded.config.inference.chunk_size, 132300)
                self.assertEqual(loaded.config.inference.batch_size, 1)
                self.assertEqual(loaded.config.inference.num_overlap, 6)
                self.assertTrue(loaded.config.training.use_amp)
                self.assertEqual(loaded.config.training.amp_dtype, "float16")
                fake_torch.load.assert_called_once_with(
                    str(Path("/fake/apollo.ckpt")),
                    weights_only=False,
                    map_location="cpu",
                )
                fake_model.load_state_dict.assert_called_once_with({"w": 1}, strict=False)
                fake_model.eval.assert_called_once()
                fake_model.to.assert_called_once()

            self.assertIsNone(restorer.model)
            self.assertIsNone(restorer.config)
            fake_model.cpu.assert_called_once()
            empty_cache.assert_called_once()

    def test_restore_array_resampling_length_and_unity_gain_peak_protection(self) -> None:
        import apollo_restorer

        seen_inputs: list[np.ndarray] = []

        def fake_demix(config, model, mix_ct, device, model_type=None, pbar=False):
            seen_inputs.append(mix_ct.copy())
            return {"restored": mix_ct * 0.5}

        fake_utils_model_utils = types.ModuleType("utils.model_utils")
        fake_utils_model_utils.demix = fake_demix
        fake_utils = types.ModuleType("utils")
        fake_utils.model_utils = fake_utils_model_utils

        fake_torch, _ = self._make_fake_torch(cuda_available=False)

        with (
            mock.patch.object(apollo_restorer, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {"utils": fake_utils, "utils.model_utils": fake_utils_model_utils},
            ),
        ):
            restorer = apollo_restorer.ApolloRestorer(device="cpu", use_amp=False)
            restorer.model = object()
            restorer.model_sr = 44100
            restorer.model_type = "apollo"
            restorer.config = types.SimpleNamespace(
                training=types.SimpleNamespace(
                    use_amp=False,
                    amp_dtype="float16",
                    target_instrument=None,
                )
            )

            # Use an odd 48 kHz length and peak > 1.0 to test exact round-trip + scaling.
            n = 12345
            t = np.arange(n, dtype=np.float64) / 48000.0
            tone = (1.5 * np.sin(2.0 * np.pi * 440.0 * t)).astype(np.float32)
            audio = np.stack([tone, tone], axis=1)

            out = restorer(audio, 48000)

        self.assertEqual(out.shape, (n, 2))
        self.assertEqual(out.dtype, np.float32)
        self.assertTrue(np.all(np.isfinite(out)))
        self.assertEqual(len(seen_inputs), 1)
        # Input resampled to 44.1 kHz and attenuated to <= ~0.966 peak before demix.
        expected_44k = int(round(n * 147 / 160))
        self.assertLessEqual(abs(seen_inputs[0].shape[1] - expected_44k), 1)
        self.assertLessEqual(float(np.max(np.abs(seen_inputs[0]))), 0.99)
        # Scaled back by inverse gain: interior amplitude should be ~0.75 (half of 1.5).
        interior_peak = float(np.max(np.abs(out[1000:-1000])))
        self.assertAlmostEqual(interior_peak, 0.75, delta=0.05)

    def test_restore_array_amp_fallback_oom_and_key_priority(self) -> None:
        import apollo_restorer

        class FakeOOM(RuntimeError):
            pass

        attempts: list[tuple[bool, str]] = []

        def fallback_demix(config, model, mix_ct, device, model_type=None, pbar=False):
            attempts.append((bool(config.training.use_amp), str(config.training.amp_dtype)))
            if len(attempts) < 3:
                raise RuntimeError("amp unsupported")
            return {"other": np.zeros_like(mix_ct), "Target": np.full_like(mix_ct, 0.2)}

        fake_utils_model_utils = types.ModuleType("utils.model_utils")
        fake_utils_model_utils.demix = fallback_demix
        fake_utils = types.ModuleType("utils")
        fake_utils.model_utils = fake_utils_model_utils
        fake_torch, empty_cache = self._make_fake_torch(cuda_available=True, oom_exc=FakeOOM)

        with (
            mock.patch.object(apollo_restorer, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {"utils": fake_utils, "utils.model_utils": fake_utils_model_utils},
            ),
        ):
            restorer = apollo_restorer.ApolloRestorer(device="cuda:0", use_amp=True, amp_dtype="float16")
            restorer.model = object()
            restorer.model_sr = 48000
            restorer.model_type = "apollo"
            restorer.config = types.SimpleNamespace(
                training=types.SimpleNamespace(
                    use_amp=True,
                    amp_dtype="float16",
                    target_instrument="Target",
                )
            )
            audio = np.zeros((480, 2), dtype=np.float32)
            out = restorer.restore_array(audio)

        self.assertEqual(attempts[:2], [(True, "float16"), (True, "bfloat16")])
        self.assertFalse(attempts[2][0])
        self.assertEqual(empty_cache.call_count, 2)
        np.testing.assert_allclose(out, 0.2, atol=1e-6)

        # OOM must re-raise immediately without retrying AMP fallbacks.
        oom_attempts = 0

        def oom_demix(config, model, mix_ct, device, model_type=None, pbar=False):
            nonlocal oom_attempts
            oom_attempts += 1
            raise FakeOOM("out of memory")

        fake_utils_model_utils.demix = oom_demix
        with (
            mock.patch.object(apollo_restorer, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {"utils": fake_utils, "utils.model_utils": fake_utils_model_utils},
            ),
        ):
            restorer.config.training.use_amp = True
            restorer.config.training.amp_dtype = "float16"
            with self.assertRaises(FakeOOM):
                restorer.restore_array(audio)
        self.assertEqual(oom_attempts, 1)
        self.assertTrue(restorer.config.training.use_amp)
        self.assertEqual(restorer.config.training.amp_dtype, "float16")

        # Total failure across all AMP fallbacks must restore original config values.
        def always_fail_demix(config, model, mix_ct, device, model_type=None, pbar=False):
            raise RuntimeError("all modes failed")

        fake_utils_model_utils.demix = always_fail_demix
        with (
            mock.patch.object(apollo_restorer, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {"utils": fake_utils, "utils.model_utils": fake_utils_model_utils},
            ),
        ):
            restorer.config.training.use_amp = True
            restorer.config.training.amp_dtype = "float16"
            with self.assertRaisesRegex(RuntimeError, "all modes failed"):
                restorer.restore_array(audio)
        self.assertTrue(restorer.config.training.use_amp)
        self.assertEqual(restorer.config.training.amp_dtype, "float16")


class TestRestoreMixApolloWiring(unittest.TestCase):
    def test_missing_apollo_overrides_fail_fast_before_detection(self) -> None:
        import restore_mix

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "apollo.yaml"
            ckpt = root / "apollo.ckpt"
            cfg.write_text("model_type: apollo\n", encoding="utf-8")
            ckpt.write_bytes(b"fake")

            with mock.patch.object(
                restore_mix, "load_canonical_instrument_mixes"
            ) as load_mock:
                with self.assertRaisesRegex(FileNotFoundError, "checkpoint"):
                    restore_mix.run_restoration(
                        song_dir=root / "does-not-exist",
                        mode="restore",
                        apollo_ckpt=root / "missing.ckpt",
                        apollo_config=cfg,
                    )
                load_mock.assert_not_called()

                with self.assertRaisesRegex(FileNotFoundError, "config"):
                    restore_mix.run_restoration(
                        song_dir=root / "does-not-exist",
                        mode="restore",
                        apollo_ckpt=ckpt,
                        apollo_config=root / "missing.yaml",
                    )
                load_mock.assert_not_called()

    def test_cli_restore_uses_lazy_apollo_with_overrides(self) -> None:
        import io
        import json
        from contextlib import redirect_stdout

        import apollo_restorer
        import restore_mix
        from test_restore_mix import _make_clean_song_mixes, _sha256_map, _write_song_dir

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mixes = _make_clean_song_mixes(duration_s=6.0)
            s0, s1 = int(2.0 * 48000), int(3.5 * 48000)
            mixes["no_guitar"][s0:s1] *= 0.05
            song_dir = _write_song_dir(root / "song", mixes)
            hashes_before = _sha256_map(song_dir)
            out_dir = root / "out"
            report_path = root / "report.json"
            ckpt = root / "apollo_uni.ckpt"
            cfg = root / "apollo_uni.yaml"
            model_dir = root / "models"
            ckpt.write_bytes(b"ckpt")
            cfg.write_text("model_type: apollo\n", encoding="utf-8")

            events: list[tuple[str, object]] = []

            class FakeApolloRestorer:
                def __init__(
                    self,
                    *,
                    model_dir,
                    ckpt_path,
                    config_path,
                    num_overlap,
                    device,
                ) -> None:
                    events.append(
                        (
                            "init",
                            {
                                "model_dir": Path(model_dir),
                                "ckpt_path": Path(ckpt_path),
                                "config_path": Path(config_path),
                                "num_overlap": num_overlap,
                                "device": device,
                            },
                        )
                    )

                def __enter__(self):
                    events.append(("enter", None))
                    return self

                def __exit__(self, exc_type, exc, tb) -> None:
                    events.append(("exit", None))

                def __call__(self, audio: np.ndarray, sr: int) -> np.ndarray:
                    events.append(("call", (audio.shape, sr)))
                    return audio.copy()

            buf = io.StringIO()
            with (
                mock.patch.object(apollo_restorer, "ApolloRestorer", FakeApolloRestorer),
                redirect_stdout(buf),
            ):
                rc = restore_mix.main(
                    [
                        str(song_dir),
                        "--mode",
                        "restore",
                        "--instruments",
                        "guitar",
                        "--output-dir",
                        str(out_dir),
                        "--report",
                        str(report_path),
                        "--apollo-ckpt",
                        str(ckpt),
                        "--apollo-config",
                        str(cfg),
                        "--apollo-model-dir",
                        str(model_dir),
                        "--apollo-overlap",
                        "6",
                        "--apollo-device",
                        "cpu",
                    ]
                )

            self.assertEqual(rc, 0)
            report = json.loads(buf.getvalue())
            guitar_res = report["results"]["guitar"]
            self.assertEqual(guitar_res["status"], "restored")
            self.assertTrue(guitar_res["verification"]["passed"])
            self.assertTrue((out_dir / "no_guitar.restored.flac").is_file())
            self.assertEqual(_sha256_map(song_dir), hashes_before)
            self.assertEqual(events[0][0], "init")
            self.assertEqual(
                events[0][1],
                {
                    "model_dir": model_dir,
                    "ckpt_path": ckpt,
                    "config_path": cfg,
                    "num_overlap": 6,
                    "device": "cpu",
                },
            )
            self.assertEqual(events[1][0], "enter")
            self.assertEqual(events[-1][0], "exit")
            self.assertTrue(any(e[0] == "call" for e in events))

    def test_detect_only_and_noop_restore_never_import_apollo_or_torch(self) -> None:
        from test_restore_mix import _make_clean_song_mixes, _write_song_dir

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            clean_dir = _write_song_dir(root / "clean", _make_clean_song_mixes(duration_s=6.0))
            hole_mixes = _make_clean_song_mixes(duration_s=6.0)
            hole_mixes["no_guitar"][int(2.0 * 48000) : int(3.5 * 48000)] *= 0.05
            hole_dir = _write_song_dir(root / "hole", hole_mixes)

            for label, song_dir, mode in (
                ("detect-only", hole_dir, "detect-only"),
                ("noop-restore", clean_dir, "restore"),
            ):
                code = (
                    f"import io, sys\nfrom contextlib import redirect_stdout\n"
                    f"sys.path.insert(0, {str(STEMS_DIR)!r})\n"
                    "import restore_mix\n"
                    "with redirect_stdout(io.StringIO()):\n"
                    f"    rc = restore_mix.main([{str(song_dir)!r}, '--mode', {mode!r}, '--instruments', 'guitar'])\n"
                    "assert rc == 0, f'rc={rc}'\n"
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
                self.assertEqual(
                    proc.returncode, 0, msg=f"{label}: {proc.stderr or proc.stdout}"
                )
                self.assertEqual(proc.stdout.strip(), "OK", msg=label)


if __name__ == "__main__":
    unittest.main()
