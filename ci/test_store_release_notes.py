#!/usr/bin/env python3
"""Unit tests for ci/store-release-notes.py.

The App Store and Google Play show these notes to every user who updates, so
they must carry only the lines of the platform being shipped, in each
language the changelog set holds, within each store's length limit: Play
refuses a release whose notes exceed 500 characters, and that refusal stops
the whole upload.
"""

import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "store_release_notes", Path(__file__).with_name("store-release-notes.py")
)
srn = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(srn)

SECTION = """### Added
- [Android, iOS] Show the remaining days on the home screen.

### Changed
- [Windows, macOS, Linux, Android] No change since 1.1.75. This version brings the iOS fix below to
  the App Store.

### Fixed
- [iOS] Close the voucher sheet opened from the out-of-time screen once the voucher is redeemed. It
  stayed open on its form.
- Keep the tunnel up across a network change.
"""


class PlatformItems(unittest.TestCase):
    def test_keeps_the_items_tagged_for_the_platform_and_the_untagged_ones(self):
        self.assertEqual(
            srn.platform_items(SECTION, "ios"),
            [
                "Show the remaining days on the home screen.",
                "Close the voucher sheet opened from the out-of-time screen once the voucher is "
                "redeemed. It stayed open on its form.",
                "Keep the tunnel up across a network change.",
            ],
        )

    def test_joins_continuation_lines_and_drops_other_platforms(self):
        self.assertEqual(
            srn.platform_items(SECTION, "android"),
            [
                "Show the remaining days on the home screen.",
                "No change since 1.1.75. This version brings the iOS fix below to the App Store.",
                "Keep the tunnel up across a network change.",
            ],
        )

    def test_matches_the_platform_tag_whatever_its_case(self):
        self.assertEqual(srn.platform_items("- [IOS] One.\n", "ios"), ["One."])


class Render(unittest.TestCase):
    def test_lists_every_item_when_they_fit(self):
        self.assertEqual(srn.render(["One.", "Two."], 500, "Fallback."), "• One.\n• Two.")

    def test_stops_before_the_item_that_would_cross_the_limit(self):
        notes = srn.render(["A" * 300, "B" * 300], 500, "Fallback.")
        self.assertEqual(notes, "• " + "A" * 300)

    def test_cuts_a_single_oversized_item_on_a_word_within_the_limit(self):
        notes = srn.render(["word " * 200], 500, "Fallback.")
        self.assertLessEqual(len(notes), 500)
        self.assertTrue(notes.endswith("word…"))

    def test_falls_back_when_the_platform_has_no_item(self):
        # The App Store refuses an update with empty notes.
        self.assertEqual(srn.render([], 4000, "Fixes and improvements."), "Fixes and improvements.")


class WriteNotes(unittest.TestCase):
    def changelogs(self, root: Path) -> None:
        (root / "CHANGELOG.md").write_text(
            "# Changelog\n\n## [1.2.0] - 2026-12-20\n### Fixed\n- [iOS] English fix.\n"
            "- [Android] Android only.\n\n## [1.1.0] - 2026-12-01\n### Fixed\n- [iOS] Old.\n",
            encoding="utf-8",
        )
        (root / "CHANGELOG.fr.md").write_text(
            "# Journal\n\n## [1.2.0] - 2026-12-20\n### Corrigé\n- [iOS] Correctif français.\n",
            encoding="utf-8",
        )
        (root / "CHANGELOG.ro.md").write_text(
            "# Jurnal\n\n## [1.1.0] - 2026-12-01\n### Reparat\n- [iOS] Vechi.\n",
            encoding="utf-8",
        )

    def test_writes_one_app_store_file_per_language_that_has_the_version(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.changelogs(root)
            out = root / "notes"
            srn.write_notes(root, "ios", "1.2.0", out, "appstore")
            self.assertEqual(sorted(p.name for p in out.iterdir()), ["en-US.txt", "fr-FR.txt"])
            self.assertEqual((out / "en-US.txt").read_text(encoding="utf-8"), "• English fix.\n")
            self.assertEqual(
                (out / "fr-FR.txt").read_text(encoding="utf-8"), "• Correctif français.\n"
            )

    def test_names_the_play_files_the_way_the_upload_action_reads_them(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.changelogs(root)
            out = root / "whatsnew"
            srn.write_notes(root, "android", "1.2.0", out, "play")
            self.assertEqual(
                sorted(p.name for p in out.iterdir()), ["whatsnew-en-US", "whatsnew-fr-FR"]
            )
            # Sent verbatim, so no trailing newline counts against Play's limit.
            self.assertEqual(
                (out / "whatsnew-en-US").read_text(encoding="utf-8"), "• Android only."
            )
            # The French changelog has no Android line for 1.2.0.
            self.assertEqual(
                (out / "whatsnew-fr-FR").read_text(encoding="utf-8"), srn.FALLBACK["fr"]
            )

    def test_refuses_a_version_the_english_changelog_lacks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.changelogs(root)
            with self.assertRaises(SystemExit):
                srn.write_notes(root, "ios", "9.9.9", root / "notes", "appstore")


class RealChangelog(unittest.TestCase):
    def test_every_released_version_renders_within_the_play_limit(self):
        repo = Path(__file__).resolve().parent.parent
        versions = subprocess.run(
            ["grep", "-o", "-E", r"^## \[[0-9]+\.[0-9]+\.[0-9]+\]", str(repo / "CHANGELOG.md")],
            capture_output=True, text=True, check=True,
        ).stdout.split("\n")[:10]
        for heading in filter(None, versions):
            version = heading[4:-1]
            with tempfile.TemporaryDirectory() as tmp:
                srn.write_notes(repo, "android", version, Path(tmp), "play")
                for note in Path(tmp).iterdir():
                    self.assertLessEqual(len(note.read_text(encoding="utf-8")), 500)


if __name__ == "__main__":
    unittest.main()
