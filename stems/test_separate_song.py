import json
import sys
import tempfile
import unittest
from pathlib import Path

STEMS_DIR = Path(__file__).resolve().parent
if str(STEMS_DIR) not in sys.path:
    sys.path.insert(0, str(STEMS_DIR))

from separate_song import register_song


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


if __name__ == "__main__":
    unittest.main()
