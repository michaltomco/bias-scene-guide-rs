import sys
import types
import unittest
from pathlib import Path
from unittest import mock

STEMS_DIR = Path(__file__).resolve().parent
if str(STEMS_DIR) not in sys.path:
    sys.path.insert(0, str(STEMS_DIR))

import dsp
import msst_runner


class TestMsstRunnerHardening(unittest.TestCase):
    def test_model_registry_has_exact_five_production_models(self) -> None:
        self.assertEqual(
            set(msst_runner.MODEL_REGISTRY.keys()),
            {
                "sub_roformer_4stem",
                "bs_roformer_4stem",
                "bs_roformer_sw",
                "becruily_guitar",
                "mvsep_mega_53",
            },
        )
        self.assertNotIn("scnet_xl_ihf", msst_runner.MODEL_REGISTRY)
        self.assertNotIn("scformer_moises", msst_runner.MODEL_REGISTRY)

    def test_bs_roformer_sw_urls_are_pinned(self) -> None:
        spec = msst_runner.MODEL_REGISTRY["bs_roformer_sw"]
        self.assertEqual(
            spec.yaml_url,
            "https://github.com/nomadkaraoke/python-audio-separator/releases/download/model-configs/BS-Roformer-SW.yaml",
        )
        self.assertEqual(
            spec.ckpt_url,
            "https://github.com/nomadkaraoke/python-audio-separator/releases/download/model-configs/BS-Roformer-SW.ckpt",
        )

    def test_sub_roformer_4stem_defaults_to_float16(self) -> None:
        spec = msst_runner.MODEL_REGISTRY["sub_roformer_4stem"]
        self.assertEqual(spec.default_amp_dtype, "float16")

    def test_mvsep_mega_53_defaults_to_overlap_4(self) -> None:
        spec = msst_runner.MODEL_REGISTRY["mvsep_mega_53"]
        self.assertEqual(spec.default_overlap, 4)

    def test_reexports_are_identical_to_dsp_module(self) -> None:
        self.assertIs(msst_runner.resample_array, dsp.resample_array)
        self.assertIs(msst_runner.smooth_softmax_stft, dsp.smooth_softmax_stft)
        self.assertIs(msst_runner.smooth_softmax_stft_n, dsp.smooth_softmax_stft_n)

    def test_mvsep_mega_53_locks_chunk_size_220500_on_enter(self) -> None:
        fake_config = types.SimpleNamespace(
            training=types.SimpleNamespace(model_type="bs_roformer", use_amp=True, amp_dtype="float16"),
            audio=types.SimpleNamespace(sample_rate=44100, chunk_size=441000),
            inference=types.SimpleNamespace(num_overlap=2, batch_size=1, chunk_size=441000),
        )
        fake_model = mock.MagicMock()
        fake_model.load_state_dict.return_value = ([], [])

        fake_utils_settings = types.ModuleType("utils.settings")
        fake_utils_settings.get_model_from_config = lambda model_type, yaml_path: (fake_model, fake_config)

        fake_utils_model_utils = types.ModuleType("utils.model_utils")
        fake_utils_model_utils.unwrap_release_checkpoint = lambda sd: sd
        fake_utils_model_utils.strip_compile_prefix = lambda sd: sd

        fake_utils = types.ModuleType("utils")
        fake_utils.settings = fake_utils_settings
        fake_utils.model_utils = fake_utils_model_utils

        fake_torch = types.SimpleNamespace(
            cuda=types.SimpleNamespace(is_available=lambda: False),
            backends=types.SimpleNamespace(cudnn=types.SimpleNamespace(benchmark=False)),
            device=lambda device_str: types.SimpleNamespace(
                type=str(device_str).split(":", 1)[0]
            ),
            load=mock.Mock(return_value={}),
        )

        spec = msst_runner.MODEL_REGISTRY["mvsep_mega_53"]
        with (
            mock.patch.object(
                msst_runner,
                "ensure_model_files",
                return_value=(spec, Path("/fake/mega.yaml"), Path("/fake/mega.ckpt")),
            ),
            mock.patch.object(msst_runner, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {
                    "utils": fake_utils,
                    "utils.settings": fake_utils_settings,
                    "utils.model_utils": fake_utils_model_utils,
                },
            ),
        ):
            runner = msst_runner.MSSTModel("mvsep_mega_53", device="cpu", use_amp=False)
            with runner as loaded:
                self.assertEqual(loaded.config.inference.chunk_size, 220500)
                self.assertEqual(loaded.config.inference.num_overlap, 4)
                fake_torch.load.assert_called_once_with(
                    str(Path("/fake/mega.ckpt")),
                    weights_only=False,
                    map_location="cpu",
                )

    def test_select_stems_wrapper_slices_4d_and_passes_3d(self) -> None:
        import numpy as np

        tensor_4d = np.arange(2 * 53 * 2 * 4, dtype=np.float32).reshape(2, 53, 2, 4)
        wrapper = msst_runner._SelectStemsWrapper(lambda x: x, [20])
        sliced = wrapper(tensor_4d)
        self.assertEqual(sliced.shape, (2, 1, 2, 4))
        np.testing.assert_array_equal(sliced, tensor_4d[:, [20]])

        tensor_3d = np.ones((2, 2, 4), dtype=np.float32)
        self.assertIs(wrapper(tensor_3d), tensor_3d)

    def test_separate_array_wraps_multi_stem_and_restores_instruments(self) -> None:
        import numpy as np

        orig_instruments = ["bass", "drums", "guitar", "vocals"]
        captured: dict[str, object] = {}

        def fake_demix(config, model, mix_ct, device, model_type=None, pbar=False):
            captured["model"] = model
            captured["instruments"] = list(config.training.instruments)
            return {"guitar": np.full((2, mix_ct.shape[1]), 0.25, dtype=np.float32)}

        fake_utils_model_utils = types.ModuleType("utils.model_utils")
        fake_utils_model_utils.demix = fake_demix
        fake_utils = types.ModuleType("utils")
        fake_utils.model_utils = fake_utils_model_utils

        fake_torch = types.SimpleNamespace(
            cuda=types.SimpleNamespace(
                is_available=lambda: False,
                OutOfMemoryError=RuntimeError,
                empty_cache=lambda: None,
            ),
            device=lambda s: types.SimpleNamespace(type="cpu"),
        )

        with (
            mock.patch.object(msst_runner, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {"utils": fake_utils, "utils.model_utils": fake_utils_model_utils},
            ),
        ):
            runner = msst_runner.MSSTModel("mvsep_mega_53", device="cpu", use_amp=False)
            runner.model = object()
            runner.model_sr = 48000
            runner.model_type = "bs_roformer"
            runner.config = types.SimpleNamespace(
                training=types.SimpleNamespace(
                    use_amp=False,
                    amp_dtype="float16",
                    target_instrument=None,
                    instruments=list(orig_instruments),
                )
            )
            audio = np.zeros((480, 2), dtype=np.float32)
            out = runner.separate_array(audio, keep_stems={"guitar"})

        self.assertIsInstance(captured["model"], msst_runner._SelectStemsWrapper)
        self.assertEqual(captured["instruments"], ["guitar"])
        self.assertEqual(runner.config.training.instruments, orig_instruments)
        self.assertEqual(list(out.keys()), ["guitar"])
        self.assertEqual(out["guitar"].shape, audio.shape)

    def test_separate_array_restores_instruments_on_exception_and_skips_single_target(self) -> None:
        import numpy as np

        orig_instruments = ["bass", "drums", "guitar"]

        def failing_demix(config, model, mix_ct, device, model_type=None, pbar=False):
            raise RuntimeError("boom")

        fake_utils_model_utils = types.ModuleType("utils.model_utils")
        fake_utils_model_utils.demix = failing_demix
        fake_utils = types.ModuleType("utils")
        fake_utils.model_utils = fake_utils_model_utils

        fake_torch = types.SimpleNamespace(
            cuda=types.SimpleNamespace(
                is_available=lambda: False,
                OutOfMemoryError=MemoryError,
                empty_cache=lambda: None,
            ),
            device=lambda s: types.SimpleNamespace(type="cpu"),
        )

        raw_model = object()
        audio = np.zeros((480, 2), dtype=np.float32)

        with (
            mock.patch.object(msst_runner, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {"utils": fake_utils, "utils.model_utils": fake_utils_model_utils},
            ),
        ):
            runner = msst_runner.MSSTModel("mvsep_mega_53", device="cpu", use_amp=False)
            runner.model = raw_model
            runner.model_sr = 48000
            runner.model_type = "bs_roformer"
            runner.config = types.SimpleNamespace(
                training=types.SimpleNamespace(
                    use_amp=False,
                    amp_dtype="float16",
                    target_instrument=None,
                    instruments=list(orig_instruments),
                )
            )
            with self.assertRaisesRegex(RuntimeError, "boom"):
                runner.separate_array(audio, keep_stems={"guitar"})
        self.assertEqual(runner.config.training.instruments, orig_instruments)

        captured: dict[str, object] = {}

        def single_demix(config, model, mix_ct, device, model_type=None, pbar=False):
            captured["model"] = model
            return {"Guitar": np.zeros((2, mix_ct.shape[1]), dtype=np.float32)}

        fake_utils_model_utils.demix = single_demix
        runner.config.training.target_instrument = "Guitar"
        runner.config.training.instruments = ["Guitar", "Other"]

        with (
            mock.patch.object(msst_runner, "torch", fake_torch),
            mock.patch.dict(
                sys.modules,
                {"utils": fake_utils, "utils.model_utils": fake_utils_model_utils},
            ),
        ):
            runner.separate_array(audio, keep_stems={"guitar"})
        self.assertIs(captured["model"], raw_model)


if __name__ == "__main__":
    unittest.main()
