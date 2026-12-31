#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Validate the package copy of recomplauncher.json against the RecompLauncher SDK.

The manifest is checked against the bundled verbatim copy of the official Draft-07 schema
(`tools/recomplauncher.schema.json`, from
https://raw.githubusercontent.com/elripalda/RecompLauncher/main/docs/recomplauncher.schema.json,
RecompLauncher is GPL-3.0-or-later, retrieved 2026-12-25, SHA-256
7becf93f9b37b9800c6c42853322b843d27b9a934dc68d77af0e7e66087f94f4). The evaluator below implements
every keyword the bundled schema uses and refuses to load it if an unsupported keyword appears.

The schema allows one cross-platform `start.program` list. RecompLauncher starts the first existing
entry made for the running system: a `.exe`, `.cmd` or `.bat` on Windows, anything else on Linux.
For an unpacked Linux AppImage, an `.AppImage` entry that is not a file in the folder starts the
top-level `AppRun` instead.

This tool checks the manifest in the actual staged package, not only the source tree. It accepts a
package directory, release zip or release tar, validates the SDK manifest contract, resolves
`start.program` the way RecompLauncher does, and fails when the selected startup target is missing,
wrong for the platform, or not executable.

For a launcher-only package, which has no engine and cannot run, pass `--forbid-manifest`: the
manifest must be absent, because RecompLauncher would otherwise offer the package as an
installable backup.

  python tools/check_recomplauncher.py --dir target/pkg/EmblemWeave-v0.1.48 \\
      --platform windows --expect-program EmblemWeave.exe
  python tools/check_recomplauncher.py --dir target/pkg/EmblemWeave-v0.1.48.AppDir \\
      --platform linux-appimage
  python tools/check_recomplauncher.py --tar EmblemWeave-v0.1.48-linux-x64.tar.gz \\
      --platform linux --expect-program EmblemWeave
  python tools/check_recomplauncher.py --zip EmblemWeave-v0.1.48-windows-x64.zip \\
      --platform windows --expect-program EmblemWeave.exe
  python tools/check_recomplauncher.py --tar EmblemWeave-v0.1.48-linux-x64-launcher.tar.gz \\
      --forbid-manifest
"""

from __future__ import annotations

import argparse
import json
import os
import re
import stat
import sys
import tarfile
import zipfile
from pathlib import Path

MANIFEST_NAME = "recomplauncher.json"
SCHEMA_PATH = Path(__file__).resolve().with_name("recomplauncher.schema.json")
PLATFORMS = ("windows", "linux", "linux-appimage")
WINDOWS_PROGRAM_SUFFIXES = (".exe", ".cmd", ".bat")
DRIVE = re.compile(r"^[A-Za-z]:")
IDENTIFIER = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")

# Keywords used by the bundled Draft-07 schema. The evaluator implements all of them; loading a
# schema with any other keyword fails instead of silently skipping a constraint.
SUPPORTED_SCHEMA_KEYS = frozenset({
    "$id", "$ref", "$schema",
    "additionalProperties", "allOf", "anyOf", "const", "contains", "default", "definitions",
    "deprecated", "deprecationMessage", "description", "else", "enum", "examples",
    "exclusiveMaximum", "exclusiveMinimum", "if", "items", "maxItems", "maxLength", "maximum",
    "minItems", "minLength", "minimum", "not", "oneOf", "pattern", "properties", "propertyNames",
    "required", "then", "title", "type", "uniqueItems",
})
_SCHEMA: dict | None = None


class ManifestError(Exception):
    """The package's recomplauncher.json is missing, invalid or cannot launch."""


def _reject_duplicate_keys(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise ValueError(f"duplicate property {key!r}")
        out[key] = value
    return out


def _assert_supported_schema(node, where: str = "$") -> None:
    if not isinstance(node, dict):
        raise ManifestError(f"bundled RecompLauncher schema at {where} is not an object")
    unknown = sorted(set(node) - SUPPORTED_SCHEMA_KEYS)
    if unknown:
        raise ManifestError(
            f"bundled RecompLauncher schema at {where} uses unsupported keyword {unknown[0]!r}; "
            "update tools/check_recomplauncher.py before packaging"
        )
    for field in ("properties", "definitions"):
        children = node.get(field, {})
        if isinstance(children, dict):
            for name, child in children.items():
                _assert_supported_schema(child, f"{where}.{field}.{name}")
    items = node.get("items")
    if isinstance(items, dict):
        _assert_supported_schema(items, f"{where}.items")
    elif isinstance(items, list):
        for index, child in enumerate(items):
            _assert_supported_schema(child, f"{where}.items[{index}]")
    for field in ("additionalProperties", "propertyNames", "not", "if", "then", "else", "contains"):
        child = node.get(field)
        if isinstance(child, dict):
            _assert_supported_schema(child, f"{where}.{field}")
    for field in ("allOf", "anyOf", "oneOf"):
        children = node.get(field)
        if isinstance(children, list):
            for index, child in enumerate(children):
                _assert_supported_schema(child, f"{where}.{field}[{index}]")


def _schema() -> dict:
    global _SCHEMA
    if _SCHEMA is None:
        try:
            data = SCHEMA_PATH.read_bytes()
            schema = json.loads(data.decode("utf-8-sig"), object_pairs_hook=_reject_duplicate_keys)
        except (OSError, ValueError) as error:
            raise ManifestError(f"cannot load bundled RecompLauncher schema {SCHEMA_PATH}: {error}") from error
        _assert_supported_schema(schema)
        _SCHEMA = schema
    return _SCHEMA


def _resolve_ref(ref, root: dict) -> dict:
    if not isinstance(ref, str) or not ref.startswith("#/"):
        raise ManifestError(f"bundled RecompLauncher schema has an unsupported $ref {ref!r}")
    node = root
    for raw in ref[2:].split("/"):
        part = raw.replace("~1", "/").replace("~0", "~")
        if not isinstance(node, dict) or part not in node:
            raise ManifestError(f"bundled RecompLauncher schema has a broken $ref {ref!r}")
        node = node[part]
    if not isinstance(node, dict):
        raise ManifestError(f"bundled RecompLauncher schema $ref {ref!r} is not a schema")
    return node


def _json_equal(left, right) -> bool:
    if isinstance(left, bool) or isinstance(right, bool):
        return type(left) is type(right) and left == right
    if isinstance(left, (int, float)) and isinstance(right, (int, float)):
        return left == right
    if isinstance(left, dict) and isinstance(right, dict):
        return left.keys() == right.keys() and all(_json_equal(left[k], right[k]) for k in left)
    if isinstance(left, list) and isinstance(right, list):
        return len(left) == len(right) and all(_json_equal(a, b) for a, b in zip(left, right))
    return type(left) is type(right) and left == right


def _matches_type(value, kind: str) -> bool:
    if kind == "object":
        return isinstance(value, dict)
    if kind == "array":
        return isinstance(value, list)
    if kind == "string":
        return isinstance(value, str)
    if kind == "integer":
        return type(value) is int
    if kind == "number":
        return type(value) in (int, float)
    if kind == "boolean":
        return type(value) is bool
    if kind == "null":
        return value is None
    return False


def _key_path(path: str, key: str) -> str:
    return f"{path}.{key}" if IDENTIFIER.match(key) else f"{path}[{key!r}]"


def _sub_errors(instance, schema: dict, root: dict, path: str, depth: int) -> list[str]:
    errors: list[str] = []
    _validate_instance(instance, schema, root, path, errors, depth + 1)
    return errors


def _validate_instance(instance, schema: dict, root: dict, path: str, errors: list[str], depth: int) -> None:
    if depth > 96:
        errors.append(f"{path}: schema validation is nested too deeply")
        return
    if "$ref" in schema:
        _validate_instance(instance, _resolve_ref(schema["$ref"], root), root, path, errors, depth + 1)
        return
    if "type" in schema:
        wanted = schema["type"]
        kinds = wanted if isinstance(wanted, list) else [wanted]
        if not any(_matches_type(instance, kind) for kind in kinds):
            shown = " or ".join(kinds) if isinstance(wanted, list) else str(wanted)
            errors.append(f"{path}: expected {shown}")
            return
    if "const" in schema and not _json_equal(instance, schema["const"]):
        errors.append(f"{path}: must equal {schema['const']!r}")
    if "enum" in schema and not any(_json_equal(instance, option) for option in schema["enum"]):
        errors.append(f"{path}: must be one of {schema['enum']!r}")
    for child in schema.get("allOf", []):
        _validate_instance(instance, child, root, path, errors, depth + 1)
    if "anyOf" in schema:
        if not any(not _sub_errors(instance, child, root, path, depth) for child in schema["anyOf"]):
            errors.append(f"{path}: does not match any allowed shape")
    if "oneOf" in schema:
        matches = sum(1 for child in schema["oneOf"] if not _sub_errors(instance, child, root, path, depth))
        if matches != 1:
            errors.append(f"{path}: must match exactly one allowed shape")
    if "not" in schema and not _sub_errors(instance, schema["not"], root, path, depth):
        errors.append(f"{path}: matches a forbidden shape")
    if "if" in schema:
        branch = schema.get("then") if not _sub_errors(instance, schema["if"], root, path, depth) else schema.get("else")
        if isinstance(branch, dict):
            _validate_instance(instance, branch, root, path, errors, depth + 1)
    if isinstance(instance, str):
        if "minLength" in schema and len(instance) < schema["minLength"]:
            errors.append(f"{path}: must be at least {schema['minLength']} character(s) long")
        if "maxLength" in schema and len(instance) > schema["maxLength"]:
            errors.append(f"{path}: must be at most {schema['maxLength']} character(s) long")
        if "pattern" in schema:
            try:
                matched = re.search(schema["pattern"], instance) is not None
            except re.error as error:
                raise ManifestError(f"bundled RecompLauncher schema has an invalid pattern: {error}") from error
            if not matched:
                errors.append(f"{path}: does not match pattern {schema['pattern']!r}")
    if type(instance) in (int, float):
        if "minimum" in schema and instance < schema["minimum"]:
            errors.append(f"{path}: must be at least {schema['minimum']}")
        if "maximum" in schema and instance > schema["maximum"]:
            errors.append(f"{path}: must be at most {schema['maximum']}")
        if "exclusiveMinimum" in schema and instance <= schema["exclusiveMinimum"]:
            errors.append(f"{path}: must be greater than {schema['exclusiveMinimum']}")
        if "exclusiveMaximum" in schema and instance >= schema["exclusiveMaximum"]:
            errors.append(f"{path}: must be less than {schema['exclusiveMaximum']}")
    if isinstance(instance, list):
        if "minItems" in schema and len(instance) < schema["minItems"]:
            errors.append(f"{path}: must have at least {schema['minItems']} item(s)")
        if "maxItems" in schema and len(instance) > schema["maxItems"]:
            errors.append(f"{path}: must have at most {schema['maxItems']} item(s)")
        if schema.get("uniqueItems"):
            for index, item in enumerate(instance):
                if any(_json_equal(item, earlier) for earlier in instance[:index]):
                    errors.append(f"{path}[{index}]: duplicates another item")
        if "items" in schema:
            items = schema["items"]
            if isinstance(items, dict):
                for index, item in enumerate(instance):
                    _validate_instance(item, items, root, f"{path}[{index}]", errors, depth + 1)
            elif isinstance(items, list):
                for index, (item, child) in enumerate(zip(instance, items)):
                    _validate_instance(item, child, root, f"{path}[{index}]", errors, depth + 1)
        if "contains" in schema:
            if not any(not _sub_errors(item, schema["contains"], root, f"{path}[{index}]", depth)
                       for index, item in enumerate(instance)):
                errors.append(f"{path}: has no item matching the required shape")
    if isinstance(instance, dict):
        for required in schema.get("required", []):
            if required not in instance:
                errors.append(f"{path}: missing required property {required!r}")
        properties = schema.get("properties", {})
        for key, child in properties.items():
            if key in instance:
                _validate_instance(instance[key], child, root, _key_path(path, key), errors, depth + 1)
        if "propertyNames" in schema:
            for key in instance:
                name_errors = _sub_errors(key, schema["propertyNames"], root, f"{path} property name {key!r}", depth)
                if name_errors:
                    errors.extend(name_errors)
        if "additionalProperties" in schema:
            extras = [key for key in instance if key not in properties]
            if schema["additionalProperties"] is False:
                for key in extras:
                    errors.append(f"{_key_path(path, key)}: unexpected property {key!r}")
            elif isinstance(schema["additionalProperties"], dict):
                for key in extras:
                    _validate_instance(instance[key], schema["additionalProperties"], root, _key_path(path, key), errors, depth + 1)


def normalize_program_path(raw, label: str) -> str:
    """Return a safe release-relative program path, or raise ManifestError."""
    if not isinstance(raw, str):
        raise ManifestError(f"{label} must be a string")
    if not raw or raw != raw.strip():
        raise ManifestError(f"{label} must be a non-empty relative path without surrounding spaces")
    if any(ord(c) < 32 for c in raw):
        raise ManifestError(f"{label} contains a control character")
    if "\\" in raw:
        raise ManifestError(f"{label} uses backslashes; release paths use '/'")
    if raw.startswith("/") or raw.startswith("~") or DRIVE.match(raw):
        raise ManifestError(f"{label} is an absolute or home-relative path: {raw!r}")
    parts = raw.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise ManifestError(f"{label} is not a normalized relative path inside the release: {raw!r}")
    return "/".join(parts)


def validate_manifest(doc, source: str = MANIFEST_NAME) -> None:
    """Validate a manifest object against the official SDK schema and package start policy."""
    if not isinstance(doc, dict):
        raise ManifestError(f"{source}: the manifest must be a JSON object")
    root = _schema()
    errors: list[str] = []
    _validate_instance(doc, root, root, "$", errors, 0)
    if errors:
        detail = "; ".join(errors[:4])
        if len(errors) > 4:
            detail += f"; ... ({len(errors)} errors total)"
        raise ManifestError(f"{source}: does not conform to the RecompLauncher schema: {detail}")
    if "start" not in doc:
        raise ManifestError(f"{source}: start is required so RecompLauncher knows what to launch")
    for index, raw in enumerate(doc["start"]["program"]):
        normalize_program_path(raw, f"{source}: start.program[{index}]")


def parse_manifest(data: bytes, source: str = MANIFEST_NAME) -> dict:
    """Decode and validate manifest bytes (UTF-8 JSON, optional BOM)."""
    try:
        text = data.decode("utf-8-sig")
    except UnicodeDecodeError as error:
        raise ManifestError(f"{source}: manifest is not UTF-8: {error}") from error
    try:
        doc = json.loads(text, object_pairs_hook=_reject_duplicate_keys)
    except ValueError as error:
        raise ManifestError(f"{source}: manifest is not valid JSON: {error}") from error
    validate_manifest(doc, source)
    return doc


class _DirectoryContents:
    def __init__(self, root: Path):
        self.root = root
        if not root.is_dir():
            raise ManifestError(f"{root}: package directory does not exist")
        if not (root / MANIFEST_NAME).is_file():
            raise ManifestError(f"{root / MANIFEST_NAME}: missing required {MANIFEST_NAME} at the package root")

    def manifest_name(self) -> str:
        return str(self.root / MANIFEST_NAME)

    def manifest_bytes(self) -> bytes:
        try:
            return (self.root / MANIFEST_NAME).read_bytes()
        except OSError as error:
            raise ManifestError(f"{self.root / MANIFEST_NAME}: cannot read manifest: {error}") from error

    def is_file(self, rel: str) -> bool:
        return self.root.joinpath(*rel.split("/")).is_file()

    def mode(self, rel: str) -> int | None:
        if os.name == "nt":
            return None
        try:
            return stat.S_IMODE(self.root.joinpath(*rel.split("/")).stat().st_mode)
        except OSError:
            return None


def _scan_archive(archive: Path, visit) -> None:
    """Call visit(name, mode, read) for each file entry in a zip or tar archive."""
    if archive.name.lower().endswith(".zip"):
        try:
            with zipfile.ZipFile(archive) as z:
                for info in z.infolist():
                    if info.is_dir():
                        continue
                    mode_bits = (info.external_attr >> 16) & 0o777
                    visit(info.filename, mode_bits or None, lambda i=info: z.read(i))
        except (zipfile.BadZipFile, OSError) as error:
            raise ManifestError(f"{archive}: not a readable zip archive: {error}") from error
    else:
        try:
            with tarfile.open(archive, "r:*") as tar:
                for member in tar.getmembers():
                    if not member.isfile():
                        continue

                    def read(m=member) -> bytes:
                        stream = tar.extractfile(m)
                        if stream is None:
                            raise OSError("archive entry cannot be read")
                        return stream.read()

                    visit(member.name, member.mode & 0o777, read)
        except (tarfile.TarError, OSError) as error:
            raise ManifestError(f"{archive}: not a readable tar archive: {error}") from error


class _ArchiveContents:
    def __init__(self, archive: Path):
        self.archive = archive
        if not archive.is_file():
            raise ManifestError(f"{archive}: release archive does not exist")
        candidates: list[tuple[str, bytes]] = []
        files: dict[str, int | None] = {}
        _scan_archive(
            archive,
            lambda name, mode, read: self._note_file(files, candidates, name, mode, read),
        )
        if not candidates:
            raise ManifestError(
                f"{archive}: release archive has no {MANIFEST_NAME} at its root or inside one top folder"
            )
        if len(candidates) > 1:
            names = ", ".join(name for name, _ in candidates)
            raise ManifestError(f"{archive}: release archive has more than one package {MANIFEST_NAME}: {names}")
        self._manifest_name, self._manifest_bytes = candidates[0]
        prefix = self._manifest_name.rsplit("/", 1)[0] if "/" in self._manifest_name else ""
        if prefix:
            start = prefix + "/"
            self._files = {name[len(start):]: mode for name, mode in files.items() if name.startswith(start)}
        else:
            self._files = files

    def _note_file(self, files, candidates, name: str, mode: int | None, data_reader) -> None:
        if name.startswith("./"):
            name = name[2:]
        if not name:
            return
        if name in files:
            raise ManifestError(f"{self.archive}: duplicate archive entry {name!r}")
        files[name] = mode
        if name.rsplit("/", 1)[-1] == MANIFEST_NAME and name.count("/") <= 1:
            try:
                candidates.append((name, data_reader()))
            except (OSError, RuntimeError, tarfile.TarError, zipfile.BadZipFile) as error:
                raise ManifestError(f"{self.archive}: cannot read {name}: {error}") from error

    def manifest_name(self) -> str:
        return self._manifest_name

    def manifest_bytes(self) -> bytes:
        return self._manifest_bytes

    def is_file(self, rel: str) -> bool:
        return rel in self._files

    def mode(self, rel: str) -> int | None:
        return self._files.get(rel)


def _validate_contents(contents, platform: str, expected_program: str = "") -> str:
    if platform == "appimage":
        platform = "linux-appimage"
    if platform not in PLATFORMS:
        raise ManifestError(f"unknown platform {platform!r}; expected one of {', '.join(PLATFORMS)}")
    source = contents.manifest_name()
    doc = parse_manifest(contents.manifest_bytes(), source)
    program = doc["start"]["program"]

    resolved: list[tuple[str, str]] = []
    for index, raw in enumerate(program):
        norm = normalize_program_path(raw, f"{source}: start.program[{index}]")
        candidate = norm
        if platform == "linux-appimage" and norm.lower().endswith(".appimage") and not contents.is_file(norm):
            own = norm[: -len(".AppImage")] + "/AppRun"
            if contents.is_file(own):
                candidate = own
            elif contents.is_file("AppRun"):
                candidate = "AppRun"
        resolved.append((candidate, raw))

    present = [item for item in resolved if contents.is_file(item[0])]
    if not present:
        listed = ", ".join(repr(raw) for raw in program)
        raise ManifestError(f"{source}: none of start.program ({listed}) exists in the package")

    if platform == "windows":
        preferred = [item for item in present if item[0].lower().endswith(WINDOWS_PROGRAM_SUFFIXES)]
        if not preferred:
            raise ManifestError(
                f"{source}: no Windows startup executable (.exe, .cmd or .bat) from start.program exists in the package"
            )
    else:
        preferred = [item for item in present if not item[0].lower().endswith(WINDOWS_PROGRAM_SUFFIXES)]
        if not preferred:
            raise ManifestError(
                f"{source}: no native Linux startup executable from start.program exists in the package; "
                "only Windows programs are present"
            )
    chosen, chosen_raw = preferred[0]

    if platform == "linux-appimage" and chosen != "AppRun":
        raise ManifestError(
            f"{source}: Linux AppImage startup resolves to {chosen!r}, not AppRun; "
            "name an .AppImage entry so RecompLauncher starts the unpacked AppImage through AppRun"
        )
    if platform in ("linux", "linux-appimage"):
        mode = contents.mode(chosen)
        if mode is not None and not (mode & 0o111):
            raise ManifestError(f"{source}: startup target {chosen!r} is not executable (mode {oct(mode)})")
    if expected_program:
        expected = normalize_program_path(expected_program, "expected program")
        if platform == "linux-appimage" and expected.lower().endswith(".appimage"):
            expected = "AppRun"
        if chosen != expected:
            raise ManifestError(
                f"{source}: RecompLauncher would start {chosen!r} (from {chosen_raw!r}), not the expected {expected!r}"
            )
    return chosen


def check_directory(directory: Path, platform: str, expected_program: str = "") -> str:
    """Validate a staged package directory and return the selected startup target."""
    return _validate_contents(_DirectoryContents(Path(directory)), platform, expected_program)


def check_zip(path: Path, platform: str = "windows", expected_program: str = "") -> str:
    """Validate a release zip and return the selected startup target."""
    archive = Path(path)
    if not archive.name.lower().endswith(".zip"):
        raise ManifestError(f"{archive}: not a .zip release archive")
    return _validate_contents(_ArchiveContents(archive), platform, expected_program)


def check_tar(path: Path, platform: str = "linux", expected_program: str = "") -> str:
    """Validate a release tar/tar.gz archive and return the selected startup target."""
    archive = Path(path)
    if archive.name.lower().endswith(".zip"):
        raise ManifestError(f"{archive}: not a tar release archive")
    return _validate_contents(_ArchiveContents(archive), platform, expected_program)


def check_directory_has_no_manifest(directory: Path) -> None:
    """Refuse a launcher-only package directory that carries recomplauncher.json.

    RecompLauncher treats a package that carries recomplauncher.json as an installable
    backup. A package without an engine cannot run, so it must not carry the manifest.
    """
    root = Path(directory)
    if not root.is_dir():
        raise ManifestError(f"{root}: package directory does not exist")
    found = sorted(
        path.relative_to(root).as_posix()
        for path in root.rglob("*")
        if path.name.lower() == MANIFEST_NAME and (path.is_file() or path.is_symlink())
    )
    if found:
        raise ManifestError(
            f"{root}: a package without an engine must not carry {MANIFEST_NAME} "
            f"(found {', '.join(found)}); RecompLauncher would treat it as an installable backup"
        )


def check_archive_has_no_manifest(archive: Path) -> None:
    """Refuse a launcher-only zip or tar archive that carries recomplauncher.json."""
    path = Path(archive)
    if not path.is_file():
        raise ManifestError(f"{path}: release archive does not exist")
    found: list[str] = []

    def note(name: str, _mode: int | None, _read) -> None:
        if name.replace("\\", "/").rstrip("/").rsplit("/", 1)[-1].lower() == MANIFEST_NAME:
            found.append(name)

    _scan_archive(path, note)
    if found:
        raise ManifestError(
            f"{path}: a package without an engine must not carry {MANIFEST_NAME} "
            f"(found {', '.join(sorted(found))}); RecompLauncher would treat it as an installable backup"
        )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--dir", type=Path, help="staged package directory (release root or AppDir)")
    source.add_argument("--zip", type=Path, help="release zip archive")
    source.add_argument("--tar", type=Path, help="release tar or tar.gz archive")
    parser.add_argument(
        "--platform",
        choices=(*PLATFORMS, "appimage"),
        help="package platform; required unless --forbid-manifest is given",
    )
    parser.add_argument("--expect-program", default="", help="startup program the package must select")
    parser.add_argument(
        "--forbid-manifest",
        action="store_true",
        help="fail when the package carries recomplauncher.json (use it for a launcher-only archive)",
    )
    args = parser.parse_args(argv)
    if args.forbid_manifest:
        if args.expect_program:
            parser.error("--expect-program cannot be used with --forbid-manifest")
    elif not args.platform:
        parser.error("--platform is required unless --forbid-manifest is used")
    try:
        if args.forbid_manifest:
            if args.dir is not None:
                check_directory_has_no_manifest(args.dir)
                source_name = str(args.dir)
            elif args.zip is not None:
                check_archive_has_no_manifest(args.zip)
                source_name = str(args.zip)
            else:
                check_archive_has_no_manifest(args.tar)
                source_name = str(args.tar)
            print(f"check_recomplauncher: {source_name} has no {MANIFEST_NAME}; RecompLauncher cannot install it")
            return 0
        if args.dir is not None:
            target = check_directory(args.dir, args.platform, args.expect_program)
            source_name = str(args.dir / MANIFEST_NAME)
        elif args.zip is not None:
            target = check_zip(args.zip, args.platform, args.expect_program)
            source_name = str(args.zip)
        else:
            target = check_tar(args.tar, args.platform, args.expect_program)
            source_name = str(args.tar)
    except ManifestError as error:
        print(f"check_recomplauncher: {error}", file=sys.stderr)
        return 1
    print(f"check_recomplauncher: {source_name} starts {target} on {args.platform}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
