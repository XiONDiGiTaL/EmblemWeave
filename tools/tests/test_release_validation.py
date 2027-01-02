#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for the release archive, manifest and install verifiers.

Run with the standard library only:

    python -m unittest discover -s tools/tests -v
"""

from __future__ import annotations

import re
import stat
import sys
import tarfile
import tempfile
import unittest
import warnings
import zipfile
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import check_release  # noqa: E402
import release_manifest  # noqa: E402
import verify_archive  # noqa: E402
import verify_engine_tree  # noqa: E402
import verify_install  # noqa: E402

VERSION = "0.1.40"
PREFIX = f"EmblemWeave-v{VERSION}/"
GOOD_VERSIONS = ("0.1.48", "0.1.48-beta.1", "0.1.48-rc.2")
BAD_VERSIONS = ("", "0.1.48-", "0.1.48-beta..1", "0.1.48-beta/1", "v0.1.48")


def make_zip(path: Path, entries: list[tuple[str, bytes]]) -> Path:
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", UserWarning)
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
            for name, data in entries:
                z.writestr(name, data)
    return path


def release_zip(path: Path, extra: list[tuple[str, bytes]] | None = None) -> Path:
    entries = [
        (PREFIX, b""),
        (PREFIX + "EmblemWeave.exe", b"launcher"),
        (PREFIX + "portable.txt", b""),
        (PREFIX + "docs/PACKAGE.md", b"# package\n"),
        (PREFIX + "engine/weavecore/runtime/CMakeLists.txt", b"# cmake\n"),
    ]
    entries.extend((PREFIX + name, data) for name, data in (extra or []))
    return make_zip(path, entries)


class ArchiveNameTests(unittest.TestCase):
    def test_safe_release_path(self):
        self.assertEqual(verify_archive.problems_for_name(PREFIX + "docs/PACKAGE.md", "z"), [])

    def test_unsafe_paths(self):
        cases = [
            "../escape.txt",
            "/absolute.txt",
            "C:/drive.txt",
            "a\\backslash.txt",
            "a//empty.txt",
            "a/./dot.txt",
            "CON",
            "con.txt",
            "COM1.log",
            "trailing.",
            "trailing ",
            "colon:stream",
            "question?.txt",
            "less<than.txt",
            "pipe|name.txt",
            "nul.txt",
        ]
        for name in cases:
            with self.subTest(name=name):
                self.assertTrue(verify_archive.problems_for_name(name, "z"), name)

    def test_unicode_name_is_safe(self):
        self.assertEqual(verify_archive.problems_for_name(PREFIX + "docs/caf\u00e9.md", "z"), [])


class ArchiveZipTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_duplicate_exact_entry_is_rejected(self):
        path = make_zip(self.root / "dup.zip", [("a.txt", b"one"), ("a.txt", b"two")])
        problems, _, _ = verify_archive.check_zip(str(path), "", [])
        self.assertTrue(any("duplicate archive entry" in p for p in problems), problems)

    def test_case_collision_is_rejected(self):
        path = make_zip(self.root / "case.zip", [("A.txt", b"one"), ("a.txt", b"two")])
        problems, _, _ = verify_archive.check_zip(str(path), "", [])
        self.assertTrue(any("case folding" in p for p in problems), problems)

    def test_unicode_normalization_collision_is_rejected(self):
        path = make_zip(self.root / "unicode.zip", [("caf\u00e9.txt", b"one"), ("cafe\u0301.txt", b"two")])
        problems, _, _ = verify_archive.check_zip(str(path), "", [])
        self.assertTrue(any("Unicode normalization" in p for p in problems), problems)

    def test_required_file_is_required(self):
        path = release_zip(self.root / "ok.zip")
        problems, _, _ = verify_archive.check_zip(str(path), "", [PREFIX + "missing.txt"])
        self.assertTrue(any("required file" in p for p in problems), problems)

    def test_traversal_is_not_extracted(self):
        path = make_zip(self.root / "traversal.zip", [("../escape.txt", b"bad")])
        out = self.root / "out"
        problems, _, _ = verify_archive.check_zip(str(path), str(out), [])
        self.assertTrue(any("walks up" in p for p in problems), problems)
        self.assertFalse((self.root / "escape.txt").exists())
        self.assertFalse((out / ".." / "escape.txt").exists())

    def test_symlink_entry_is_rejected(self):
        path = self.root / "link.zip"
        with zipfile.ZipFile(path, "w") as z:
            info = zipfile.ZipInfo("link")
            info.external_attr = (stat.S_IFLNK | 0o777) << 16
            z.writestr(info, "target")
        problems, _, _ = verify_archive.check_zip(str(path), "", [])
        self.assertTrue(any("symbolic link" in p for p in problems), problems)

    def test_empty_archive_is_rejected(self):
        path = self.root / "empty.zip"
        zipfile.ZipFile(path, "w").close()
        problems, _, _ = verify_archive.check_zip(str(path), "", [])
        self.assertTrue(any("empty" in p for p in problems), problems)


class ManifestTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def manifest(self, zip_path: Path) -> dict:
        return release_manifest.create_manifest(
            zip_path,
            VERSION,
            source_commit="abc123",
            source_dirty=False,
            created_utc="2026-11-22T00:00:00Z",
        )

    def test_round_trip_lists_every_file(self):
        path = release_zip(self.root / "ok.zip")
        manifest = self.manifest(path)
        self.assertEqual(manifest["kind"], release_manifest.KIND)
        self.assertEqual(manifest["source"]["commit"], "abc123")
        self.assertEqual(manifest["archive"]["files"], 4)
        self.assertEqual(manifest["archive"]["prefix"], PREFIX)
        self.assertEqual(release_manifest.verify_manifest(path, manifest), [])
        paths = {item["path"] for item in manifest["files"]}
        self.assertIn(PREFIX + "EmblemWeave.exe", paths)
        self.assertNotIn(PREFIX, paths)

    def test_wrong_archive_hash_is_reported(self):
        path = release_zip(self.root / "ok.zip")
        manifest = self.manifest(path)
        manifest["archive"]["sha256"] = "0" * 64
        problems = release_manifest.verify_manifest(path, manifest)
        self.assertTrue(any("sha256 is" in p for p in problems), problems)

    def test_changed_file_is_reported(self):
        path = release_zip(self.root / "ok.zip")
        manifest = self.manifest(path)
        release_zip(path, [("EmblemWeave.exe", b"different")])
        problems = release_manifest.verify_manifest(path, manifest)
        self.assertTrue(any("EmblemWeave.exe" in p and "sha256" in p for p in problems), problems)

    def test_extra_file_is_reported(self):
        path = release_zip(self.root / "ok.zip")
        manifest = self.manifest(path)
        release_zip(path, [("docs/EXTRA.md", b"extra")])
        problems = release_manifest.verify_manifest(path, manifest)
        self.assertTrue(any("not in the manifest" in p for p in problems), problems)

    def test_missing_file_is_reported(self):
        path = release_zip(self.root / "ok.zip")
        manifest = self.manifest(path)
        make_zip(
            path,
            [
                (PREFIX, b""),
                (PREFIX + "EmblemWeave.exe", b"launcher"),
                (PREFIX + "portable.txt", b""),
                (PREFIX + "docs/PACKAGE.md", b"# package\n"),
            ],
        )
        problems = release_manifest.verify_manifest(path, manifest)
        self.assertTrue(any("missing from the archive" in p for p in problems), problems)

    def test_wrong_prefix_is_refused(self):
        path = make_zip(self.root / "wrong.zip", [("EmblemWeave-v0.1.39/EmblemWeave.exe", b"launcher")])
        with self.assertRaises(release_manifest.ManifestError):
            release_manifest.create_manifest(path, VERSION, source_dirty=False)

    def test_unsafe_zip_is_refused(self):
        path = make_zip(self.root / "bad.zip", [("../escape.txt", b"bad")])
        with self.assertRaises(release_manifest.ManifestError):
            release_manifest.create_manifest(path, VERSION, source_dirty=False)

    def test_manifest_file_round_trip(self):
        path = release_zip(self.root / "ok.zip")
        manifest = self.manifest(path)
        out = self.root / "release-manifest.json"
        release_manifest._write_json(str(out), manifest)
        loaded = release_manifest.load_manifest(out)
        self.assertEqual(release_manifest.verify_manifest(path, loaded), [])

    def test_prerelease_version_round_trip(self):
        version = "0.1.48-beta.1"
        prefix = f"EmblemWeave-v{version}/"
        path = make_zip(
            self.root / "beta.zip",
            [
                (prefix, b""),
                (prefix + "EmblemWeave.exe", b"launcher"),
                (prefix + "portable.txt", b""),
                (prefix + "docs/PACKAGE.md", b"# package\n"),
                (prefix + "engine/weavecore/runtime/CMakeLists.txt", b"# cmake\n"),
            ],
        )
        manifest = release_manifest.create_manifest(
            path, version, source_commit="abc123", source_dirty=False
        )
        self.assertEqual(manifest["version"], version)
        self.assertEqual(manifest["archive"]["prefix"], prefix)
        self.assertEqual(release_manifest.verify_manifest(path, manifest), [])

    def test_malformed_versions_are_refused(self):
        path = release_zip(self.root / "ok.zip")
        for bad in BAD_VERSIONS:
            with self.subTest(version=bad):
                with self.assertRaises(release_manifest.ManifestError):
                    release_manifest.create_manifest(path, bad, source_dirty=False)

    def test_package_release_guard_accepts_prerelease_versions(self):
        script = (TOOLS / "package_release.ps1").read_text(encoding="utf-8")
        match = re.search(r"if \(\$Version -notmatch '([^']+)'\)", script)
        self.assertIsNotNone(match)
        pattern = match.group(1)
        for version in GOOD_VERSIONS:
            with self.subTest(version=version):
                self.assertIsNotNone(re.fullmatch(pattern, version))
                self.assertIsNotNone(release_manifest.VERSION_RE.fullmatch(version))
                self.assertIsNotNone(check_release.SEMVER.fullmatch(version))
        for bad in BAD_VERSIONS:
            with self.subTest(version=bad):
                self.assertIsNone(re.fullmatch(pattern, bad))
                self.assertIsNone(release_manifest.VERSION_RE.fullmatch(bad))
                self.assertIsNone(check_release.SEMVER.fullmatch(bad))


class ReleaseValidationWorkflowTests(unittest.TestCase):
    def workflow(self, name):
        return (TOOLS.parent / ".github" / "workflows" / name).read_text(encoding="utf-8")

    def test_development_package_is_validated_as_candidate(self):
        workflow = self.workflow("release-validation.yml")
        self.assertIn("$cargoVersion -ne $publishedVersion", workflow)
        self.assertIn("$pkgArgs += '-Candidate'", workflow)

    def test_package_job_builds_the_bundled_runtime_before_packaging(self):
        workflow = self.workflow("release-validation.yml")
        release = self.workflow("release.yml")
        # package_release.ps1 refuses to pack without weavecore.dll; the validation job must
        # build it with the pinned LLVM and texture sources, as release.yml does.
        runtime_build = "-Target weavecore_rt -BuildDir build/rtdll -CMakeArgs '-DWEAVECORE_RT_DLL=ON'"
        self.assertIn(runtime_build, release)
        self.assertIn(runtime_build, workflow)
        self.assertIn("llvm-23.1.5-win64-v4", workflow)
        self.assertIn("fetch_third_party.ps1", workflow)
        self.assertIn("-RuntimeDir', 'engine/weavecore/game-build/weavecore/build/rtdll'", workflow)
        self.assertLess(
            workflow.index("Build the prebuilt game runtime (weavecore.dll)"),
            workflow.index("Build the Windows release zip"),
        )


class InstallTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.zip = release_zip(self.root / "ok.zip")
        self.manifest = release_manifest.create_manifest(
            self.zip, VERSION, source_commit="abc123", source_dirty=False
        )
        self.extract = self.root / "extract"
        problems, _, _ = verify_archive.check_zip(str(self.zip), str(self.extract), [])
        self.assertEqual(problems, [])
        self.install = self.extract / f"EmblemWeave-v{VERSION}"

    def tearDown(self):
        self.tmp.cleanup()

    def test_matching_install_passes(self):
        failures, warnings = verify_install.verify_install(self.install, self.manifest)
        self.assertEqual(failures, [])
        self.assertEqual(warnings, [])

    def test_user_data_is_not_a_mismatch(self):
        (self.install / "data").mkdir()
        (self.install / "data" / "save.sav").write_bytes(b"save")
        (self.install / "upscalers").mkdir()
        (self.install / "upscalers" / "dlss.dll").write_bytes(b"dll")
        for engine_dir in ("fefw-recomp", "weavecore"):
            (self.install / "engine" / engine_dir / "work").mkdir(parents=True)
            (self.install / "engine" / engine_dir / "work" / "decoded.bin").write_bytes(b"game")
        (self.install / "engine" / "weavecore" / "game-build" / "weavecore" / "build").mkdir(parents=True)
        (self.install / "engine" / "weavecore" / "game-build" / "weavecore" / "build" / "weavecore.exe").write_bytes(b"built")
        (self.install / "release-manifest.json").write_bytes(b"kept beside the install")
        (self.install / "SHA256SUMS").write_bytes(b"checksums")
        failures, warnings = verify_install.verify_install(self.install, self.manifest, strict=True)
        self.assertEqual(failures, [])
        self.assertEqual(warnings, [])

    def test_tampered_release_file_fails(self):
        (self.install / "EmblemWeave.exe").write_bytes(b"other")
        failures, _ = verify_install.verify_install(self.install, self.manifest)
        self.assertTrue(any("EmblemWeave.exe" in f and "sha256" in f for f in failures), failures)

    def test_unknown_extra_is_a_warning_unless_strict(self):
        (self.install / "docs" / "STALE.md").write_bytes(b"old")
        failures, warnings = verify_install.verify_install(self.install, self.manifest)
        self.assertEqual(failures, [])
        self.assertTrue(any("STALE.md" in w for w in warnings), warnings)
        failures, _ = verify_install.verify_install(self.install, self.manifest, strict=True)
        self.assertTrue(any("STALE.md" in f for f in failures), failures)

    def test_missing_release_file_fails(self):
        (self.install / "docs" / "PACKAGE.md").unlink()
        failures, _ = verify_install.verify_install(self.install, self.manifest)
        self.assertTrue(any("missing docs/PACKAGE.md" in f for f in failures), failures)


class EngineTreeTests(unittest.TestCase):
    def test_relative_list_excludes_fetched_and_github_trees(self):
        paths = [
            verify_engine_tree.ENGINE_PREFIX + "runtime/CMakeLists.txt",
            verify_engine_tree.ENGINE_PREFIX + "game-build/weavecore/CMakeLists.txt",
            verify_engine_tree.ENGINE_PREFIX + ".github/ISSUE_TEMPLATE/bug.yml",
            verify_engine_tree.ENGINE_PREFIX + "tools/shaders/third_party/x",
            verify_engine_tree.ENGINE_PREFIX + "tools/shaders/prebuilt/linux-x64/x",
            verify_engine_tree.ENGINE_PREFIX + "tools/textures/third_party/x",
            verify_engine_tree.ENGINE_PREFIX + "tools/download/x",
            verify_engine_tree.ENGINE_PREFIX + "game/x",
            verify_engine_tree.ENGINE_PREFIX + "work/x",
        ]
        self.assertEqual(
            verify_engine_tree.package_paths(paths),
            ["game-build/weavecore/CMakeLists.txt", "runtime/CMakeLists.txt"],
        )

    def test_relative_path_rejects_escape(self):
        with self.assertRaises(verify_engine_tree.EngineTreeError):
            verify_engine_tree.relative_paths([verify_engine_tree.ENGINE_PREFIX + "../escape"])

    def test_weavecore_engine_directory_is_accepted(self):
        prefix = verify_engine_tree.normalize_engine_dir("engine\\weavecore")
        self.assertEqual(prefix, "engine/weavecore/")
        paths = [
            prefix + "runtime/CMakeLists.txt",
            prefix + "game-build/weavecore/CMakeLists.txt",
            prefix + "work/generated.bin",
        ]
        self.assertEqual(
            verify_engine_tree.package_paths(paths, prefix),
            ["game-build/weavecore/CMakeLists.txt", "runtime/CMakeLists.txt"],
        )
        with self.assertRaises(verify_engine_tree.EngineTreeError):
            verify_engine_tree.normalize_engine_dir("engine/somewhere-else")

    def test_matching_tree_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "runtime").mkdir()
            (root / "runtime" / "a.cpp").write_bytes(b"source")
            self.assertEqual(verify_engine_tree.verify_tree(root, ["runtime/a.cpp"]), [])

    def test_untracked_file_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "local.obj").write_bytes(b"object")
            problems = verify_engine_tree.verify_tree(root, [])
            self.assertTrue(any("untracked" in p and "local.obj" in p for p in problems), problems)

    def test_missing_tracked_file_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            problems = verify_engine_tree.verify_tree(Path(tmp), ["runtime/a.cpp"])
            self.assertTrue(any("missing" in p and "runtime/a.cpp" in p for p in problems), problems)

    def test_allowed_generated_translator_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "spirv_harness.exe").write_bytes(b"translator")
            self.assertEqual(verify_engine_tree.verify_tree(root, [], ["spirv_harness.exe"]), [])

    def test_default_allowances_include_translator_notices(self):
        allowed = set(verify_engine_tree.DEFAULT_ALLOWED)
        for name in (
            "tools/shaders/prebuilt/win-x64/spirv_harness.exe",
            "tools/shaders/prebuilt/win-x64/LICENSE.Ryujinx.MIT.txt",
            "tools/shaders/prebuilt/win-x64/DOTNET-LICENSE.txt",
            "tools/shaders/prebuilt/win-x64/DOTNET-THIRD-PARTY-NOTICES.txt",
        ):
            self.assertIn(name, allowed)


class LauncherStampTests(unittest.TestCase):
    """An archive is traced to a commit by reading the launcher's stamp after the fact."""

    SHA = "1f306b4ef477ddbca7f06b7b84d212c1dc4b2b54"

    def tar(self, tmp: str, launcher: bytes | None) -> str:
        path = str(Path(tmp) / "EmblemWeave-v9.9.9-linux-x64.tar.gz")
        body = launcher if launcher is not None else b"\x7fELF" + f"ew-build-commit:{self.SHA}".encode()
        with tarfile.open(path, "w:gz") as t:
            info = tarfile.TarInfo("EmblemWeave-v9.9.9-linux-x64/EmblemWeave")
            info.size = len(body)
            info.mode = 0o755
            import io

            t.addfile(info, io.BytesIO(body))
        return path

    def test_the_stamp_is_read_from_the_packed_launcher(self):
        with tempfile.TemporaryDirectory() as tmp:
            problem, stamp = verify_archive.launcher_stamp_problem(self.tar(tmp, None))
            self.assertIsNone(problem)
            self.assertEqual(stamp, self.SHA)

    def test_a_short_expected_commit_matches(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = self.tar(tmp, None)
            problem, stamp = verify_archive.launcher_stamp_problem(path, self.SHA[:12])
            self.assertIsNone(problem)
            self.assertEqual(stamp, self.SHA)

    def test_a_different_expected_commit_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            problem, _ = verify_archive.launcher_stamp_problem(self.tar(tmp, None), "0" * 40)
            self.assertIsNotNone(problem)
            self.assertIn(self.SHA, problem)
            self.assertIn("expected commit", problem)

    def test_a_launcher_without_a_stamp_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            problem, stamp = verify_archive.launcher_stamp_problem(
                self.tar(tmp, b"\x7fELF" + b"\0" * 200)
            )
            self.assertIsNotNone(problem)
            self.assertIn("no ew-build-commit stamp", problem)
            self.assertIsNone(stamp)

    def test_a_windows_zip_has_no_native_launcher(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = make_zip(Path(tmp) / "EmblemWeave-v9.9.9-windows-x64.zip", [(PREFIX + "EmblemWeave.exe", b"MZ")])
            problem, stamp = verify_archive.launcher_stamp_problem(str(path))
            self.assertIsNone(problem)
            self.assertIsNone(stamp)


if __name__ == "__main__":
    unittest.main()