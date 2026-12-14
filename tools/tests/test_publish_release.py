"""The publish decision: what a re-run of the publish job may touch."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
sys.path.insert(0, str(TOOLS))

_spec = importlib.util.spec_from_file_location("publish_release", TOOLS / "publish_release.py")
publish_release = importlib.util.module_from_spec(_spec)
# A dataclass asks sys.modules for its own module, so the module is registered before it runs.
sys.modules["publish_release"] = publish_release
_spec.loader.exec_module(publish_release)

ZIP = "dist/EmblemWeave-v0.1.47-windows-x64.zip"
LAUNCHER = "dist/EmblemWeave-v0.1.47-linux-x64-launcher.tar.gz"
TRANSLATOR = "dist/emblemweave-shader-translator-linux-x64.tar.gz"
MANIFEST = "dist/release-manifest.json"
SUMS = "dist/SHA256SUMS"
FILES = [ZIP, LAUNCHER, TRANSLATOR, MANIFEST, SUMS]
NAMES = [Path(path).name for path in FILES]
LINUX = "EmblemWeave-v0.1.47-linux-x64.tar.gz"
LINUX_MANIFEST = "release-manifest-linux.json"


def decide(state, on_release=(), has_sums=False, already=False, refresh=False, files=FILES):
    return publish_release.decide(
        state=state,
        files=list(files),
        on_release=list(on_release),
        has_release_sums=has_sums,
        sums_already_names_uploads=already,
        refresh_notes=refresh,
    )


class MissingReleaseTests(unittest.TestCase):
    def test_a_new_release_is_created_as_a_draft_with_every_file(self):
        plan = decide("missing")
        self.assertTrue(plan.creates)
        self.assertTrue(plan.write_notes)
        self.assertEqual([Path(p).name for p in plan.uploads], NAMES)
        self.assertFalse(plan.clobber)
        self.assertFalse(plan.merge_sums)
        self.assertFalse(plan.upload_sums)


class DraftTests(unittest.TestCase):
    def test_a_draft_has_its_files_replaced_with_clobber(self):
        plan = decide("draft", on_release=NAMES, has_sums=True)
        self.assertFalse(plan.creates)
        self.assertTrue(plan.write_notes)
        self.assertFalse(plan.clobber is False)
        self.assertEqual(len(plan.uploads), len(FILES))
        self.assertTrue(plan.merge_sums)

    def test_a_draft_without_a_checksum_file_uploads_its_own(self):
        plan = decide("draft", on_release=[n for n in NAMES if n != "SHA256SUMS"])
        self.assertFalse(plan.merge_sums)
        self.assertIn("no checksum file yet", " ".join(plan.messages))


class LiveReleaseTests(unittest.TestCase):
    def test_a_live_release_with_every_file_is_left_alone(self):
        plan = decide("published", on_release=NAMES + [LINUX, LINUX_MANIFEST], has_sums=True, already=True)
        self.assertFalse(plan.write_notes)
        self.assertEqual(plan.uploads, [])
        self.assertFalse(plan.clobber)
        self.assertFalse(plan.upload_sums)
        self.assertIn("nothing is uploaded", " ".join(plan.messages))

    def test_a_live_release_keeps_its_title_and_notes_unless_refresh_is_asked(self):
        self.assertTrue(decide("published", on_release=NAMES, has_sums=True).write_notes is False)
        self.assertTrue(decide("published", on_release=NAMES, has_sums=True, refresh=True).write_notes)

    def test_only_the_missing_file_is_added_without_clobber(self):
        on_release = [n for n in NAMES if n != "release-manifest.json"] + [LINUX, LINUX_MANIFEST]
        plan = decide("published", on_release=on_release, has_sums=True)
        self.assertEqual([Path(p).name for p in plan.uploads], ["release-manifest.json"])
        self.assertFalse(plan.clobber)

    def test_the_checksum_file_is_updated_when_it_does_not_name_the_added_file(self):
        on_release = [n for n in NAMES if n != "release-manifest.json"] + [LINUX, LINUX_MANIFEST]
        plan = decide("published", on_release=on_release, has_sums=True, already=False)
        self.assertTrue(plan.upload_sums)

    def test_the_checksum_file_is_left_when_it_already_names_the_added_file(self):
        on_release = [n for n in NAMES if n != "release-manifest.json"] + [LINUX, LINUX_MANIFEST]
        plan = decide("published", on_release=on_release, has_sums=True, already=True)
        self.assertFalse(plan.upload_sums)
        self.assertIn("already names the added file", " ".join(plan.messages))

    def test_a_live_release_without_a_checksum_file_takes_this_runs_copy(self):
        on_release = [n for n in NAMES if n not in ("release-manifest.json", "SHA256SUMS")]
        plan = decide("published", on_release=on_release, has_sums=False)
        self.assertFalse(plan.upload_sums)
        self.assertIn("no checksum file", " ".join(plan.messages))

    def test_a_missing_checksum_file_is_uploaded_as_this_job_wrote_it(self):
        on_release = [n for n in NAMES if n != "SHA256SUMS"]
        plan = decide("published", on_release=on_release, has_sums=False)
        self.assertIn(SUMS, plan.uploads)
        self.assertFalse(plan.upload_sums)

    def test_no_archive_is_ever_uploaded_again_on_a_live_release(self):
        on_release = NAMES + [LINUX, LINUX_MANIFEST]
        plan = decide("published", on_release=on_release, has_sums=True)
        for path in plan.uploads:
            self.assertNotIn(Path(path).name, NAMES[:3])


class RuleTests(unittest.TestCase):
    def test_an_unknown_state_is_refused(self):
        with self.assertRaises(publish_release.ReleaseError):
            decide("archived")

    def test_no_files_is_refused(self):
        with self.assertRaises(publish_release.ReleaseError):
            decide("missing", files=[])

    def test_two_files_with_one_name_are_refused(self):
        with self.assertRaises(publish_release.ReleaseError):
            decide("missing", files=[ZIP, "other/" + Path(ZIP).name])

    def test_lines_compare_without_their_order(self):
        self.assertTrue(publish_release.same_lines("a\nb\n", "b\na\n"))
        self.assertFalse(publish_release.same_lines("a\nb\n", "a\nc\n"))


class MergeTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.base = Path(self._tmp.name)
        self.dist = self.base / "dist"
        self.dist.mkdir()
        self.zip = self.dist / "EmblemWeave-v0.1.47-windows-x64.zip"
        self.zip.write_bytes(b"zip")
        self.sums = self.dist / "SHA256SUMS"
        self.sums.write_text("", encoding="ascii")
        self.keep = self.base / "SHA256SUMS.on-release"

    def tearDown(self):
        self._tmp.cleanup()

    def test_only_the_uploaded_name_gets_a_new_line(self):
        old_zip = "a" * 64
        released_archive = "b" * 64
        self.keep.write_text(
            f"{old_zip} *EmblemWeave-v0.1.47-windows-x64.zip\n"
            f"{released_archive} *{LINUX}\n",
            encoding="ascii",
        )
        publish_release.merged_into(self.sums, self.keep, [str(self.zip)])
        text = self.sums.read_text(encoding="ascii")
        self.assertIn(f"{released_archive} *{LINUX}", text)
        self.assertNotIn(old_zip, text)
        self.assertIn(f"{publish_release.release_sums.sha256_file(self.zip)} *EmblemWeave-v0.1.47-windows-x64.zip", text)

    def test_an_unuploaded_archive_keeps_the_release_line(self):
        released_zip = "a" * 64
        self.keep.write_text(f"{released_zip} *EmblemWeave-v0.1.47-windows-x64.zip\n", encoding="ascii")
        self.zip.write_bytes(b"a different build")
        publish_release.merged_into(self.sums, self.keep, [])
        self.assertIn(released_zip, self.sums.read_text(encoding="ascii"))

    def test_a_draft_merges_every_file_this_run_rebuilt(self):
        inputs = publish_release.sums_inputs(state="draft", files=FILES, on_release=NAMES)
        self.assertEqual([Path(p).name for p in inputs], [n for n in NAMES if n != "SHA256SUMS"])

    def test_a_live_release_merges_only_the_files_it_adds(self):
        on_release = [n for n in NAMES if n != "release-manifest.json"]
        inputs = publish_release.sums_inputs(state="published", files=FILES, on_release=on_release)
        self.assertEqual([Path(p).name for p in inputs], ["release-manifest.json"])

    def test_a_draft_that_already_has_every_file_gets_fresh_hashes(self):
        old_zip = "a" * 64
        released_archive = "b" * 64
        self.keep.write_text(
            f"{old_zip} *EmblemWeave-v0.1.47-windows-x64.zip\n"
            f"{released_archive} *{LINUX}\n",
            encoding="ascii",
        )
        files = [str(self.zip), str(self.dist / "SHA256SUMS")]
        inputs = publish_release.sums_inputs(state="draft", files=files, on_release=["EmblemWeave-v0.1.47-windows-x64.zip", "SHA256SUMS"])
        publish_release.merged_into(self.sums, self.keep, inputs)
        text = self.sums.read_text(encoding="ascii")
        self.assertNotIn(old_zip, text, "the draft's old line for a file this run rebuilt is replaced")
        self.assertIn(f"{publish_release.release_sums.sha256_file(self.zip)} *EmblemWeave-v0.1.47-windows-x64.zip", text)
        self.assertIn(f"{released_archive} *{LINUX}", text, "the Linux line the release carries stays")

    def test_local_files_lists_archives_manifest_and_checksums(self):
        dist = self.base / "other-dist"
        dist.mkdir()
        for name in ("a.zip", "b.tar.gz", "release-manifest.json", "SHA256SUMS"):
            (dist / name).write_bytes(b"x")
        names = [Path(path).name for path in publish_release.local_files(dist)]
        self.assertEqual(names, ["a.zip", "b.tar.gz", "release-manifest.json", "SHA256SUMS"])


if __name__ == "__main__":
    unittest.main()
