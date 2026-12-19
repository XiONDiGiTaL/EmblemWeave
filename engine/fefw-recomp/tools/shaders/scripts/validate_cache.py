#!/usr/bin/env python3
"""Validate every SPIR-V file in a translated shader cache.

A cache build is complete only when every supported row of results.tsv has its
<hash>.spv, no extra <hash>.spv exists, and spirv-val accepts every emitted
module. This checks the whole cache; it never samples.

Usage:
  python -I validate_cache.py --cache work/shaders/spirv \
      [--spirv-val C:\\VulkanSDK\\...\\Bin\\spirv-val.exe] \
      [--target-env vulkan1.3] [--jobs 8]

The validator is found from --spirv-val, SPIRV_VAL, NXRT_SPIRV_VAL,
VULKAN_SDK/Bin, or PATH. A missing validator is a setup error, not a pass.

Writes <cache>/validation-summary.txt and <cache>/validation-failures.tsv.
Exit status: 0 all modules pass; 1 any missing, extra, invalid-status, or
spirv-val failure; 2 setup or usage error.
"""
import argparse
import concurrent.futures
import os
import pathlib
import shutil
import subprocess
import sys

SUPPORTED_STATUSES = {"ok", "ok-retry"}
INVALID_STATUS = "invalid"


def resolve_validator(explicit):
    names = ["spirv-val.exe", "spirv-val"] if os.name == "nt" else ["spirv-val"]
    candidates = []
    if explicit:
        candidates.append(pathlib.Path(explicit))
        found = shutil.which(explicit)
        if found:
            candidates.append(pathlib.Path(found))
    for variable in ("SPIRV_VAL", "NXRT_SPIRV_VAL"):
        value = os.environ.get(variable)
        if value:
            candidates.append(pathlib.Path(value))
            found = shutil.which(value)
            if found:
                candidates.append(pathlib.Path(found))
    sdk = os.environ.get("VULKAN_SDK")
    if sdk:
        for name in names:
            candidates.append(pathlib.Path(sdk) / "Bin" / name)
            candidates.append(pathlib.Path(sdk) / "bin" / name)
    for name in names:
        found = shutil.which(name)
        if found:
            candidates.append(pathlib.Path(found))
    for candidate in candidates:
        try:
            if candidate.is_file() and (os.name == "nt" or os.access(candidate, os.X_OK)):
                return candidate
        except OSError:
            continue
    return None


def read_results(cache):
    path = cache / "results.tsv"
    if not path.is_file():
        raise RuntimeError(f"missing {path}")
    expected = {}
    invalid_rows = {}
    unsupported = 0
    duplicates = []
    with path.open("r", encoding="utf-8", errors="replace", newline="") as stream:
        header = stream.readline().rstrip("\r\n").split("\t")
        try:
            hash_col = header.index("hash")
            stage_col = header.index("stage")
            status_col = header.index("status")
        except ValueError as exc:
            raise RuntimeError(f"{path} has no hash/stage/status columns") from exc
        for line in stream:
            fields = line.rstrip("\r\n").split("\t")
            if len(fields) <= max(hash_col, stage_col, status_col):
                continue
            shader_hash = fields[hash_col].strip()
            stage = fields[stage_col].strip()
            status = fields[status_col].strip()
            if not shader_hash:
                continue
            if shader_hash in expected or shader_hash in invalid_rows:
                duplicates.append(shader_hash)
                continue
            if status in SUPPORTED_STATUSES:
                expected[shader_hash] = stage
            elif status == INVALID_STATUS:
                invalid_rows[shader_hash] = stage
            elif status != "unsupported":
                invalid_rows[shader_hash] = f"{stage} ({status})"
            else:
                unsupported += 1
    return expected, invalid_rows, unsupported, duplicates


def validate_one(validator, target_env, path):
    try:
        result = subprocess.run(
            [str(validator), "--target-env", target_env, str(path)],
            capture_output=True,
            text=True,
            errors="replace",
        )
    except OSError as exc:
        return f"spawn-error: {exc}"
    output = (result.stdout or "") + (result.stderr or "")
    if result.returncode == 0:
        return ""
    return f"exit {result.returncode}: {output.strip()}"


def flatten(text):
    return " ".join(text.replace("\t", " ").split())


def write_reports(cache, validator, version, target_env, expected, files, checked, passed, failures, missing, extra,
                  invalid_rows, unsupported, duplicates):
    failure_path = cache / "validation-failures.tsv"
    with failure_path.open("w", encoding="utf-8", newline="") as stream:
        stream.write("hash\tstage\tkind\tvalidator_exit\tvalidator_output\n")
        for failure in failures:
            stream.write(
                f"{failure['hash']}\t{failure['stage']}\t{failure['kind']}\t{failure['exit']}\t"
                f"{flatten(failure['detail'])}\n"
            )
    stages = {}
    for stage in expected.values():
        stages[stage] = stages.get(stage, 0) + 1
    summary = [
        f"validator: {validator}",
        f"validator_version: {flatten(version)}",
        f"target_env: {target_env}",
        f"supported_results: {len(expected)}",
        f"spv_files: {len(files)}",
        f"checked: {checked}",
        f"passed: {passed}",
        f"failed: {len(failures)}",
        f"missing_spv: {len(missing)}",
        f"extra_spv: {len(extra)}",
        f"invalid_results: {len(invalid_rows)}",
        f"unsupported_results: {unsupported}",
        f"duplicate_results: {len(duplicates)}",
        "stages: " + ", ".join(f"{key} {value}" for key, value in sorted(stages.items())),
    ]
    (cache / "validation-summary.txt").write_text("\n".join(summary) + "\n", encoding="utf-8")
    return summary, failure_path


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check-validator", action="store_true", help="check spirv-val before building")
    mode.add_argument("--cache", type=pathlib.Path, help="cache directory containing results.tsv and *.spv")
    parser.add_argument("--spirv-val", help="spirv-val executable (default: SPIRV_VAL, NXRT_SPIRV_VAL, VULKAN_SDK, PATH)")
    parser.add_argument("--target-env", default="vulkan1.3", help="spirv-val target environment (default: vulkan1.3)")
    parser.add_argument("--jobs", type=int, default=8, help="parallel spirv-val processes (default: 8)")
    args = parser.parse_args(argv)

    validator = resolve_validator(args.spirv_val)
    if validator is None:
        print(
            "ERROR: spirv-val not found. Pass --spirv-val, set SPIRV_VAL or NXRT_SPIRV_VAL, "
            "set VULKAN_SDK, or install spirv-tools and add spirv-val to PATH.",
            file=sys.stderr,
        )
        return 2
    version_result = subprocess.run([str(validator), "--version"], capture_output=True, text=True, errors="replace")
    version = (version_result.stdout or "") + (version_result.stderr or "")
    if version_result.returncode != 0:
        print(f"ERROR: cannot run {validator} --version:\n{version}", file=sys.stderr)
        return 2

    if args.check_validator:
        print(validator)
        return 0

    cache = args.cache.resolve()
    if not cache.is_dir():
        print(f"ERROR: cache directory does not exist: {cache}", file=sys.stderr)
        return 2
    try:
        expected, invalid_rows, unsupported, duplicates = read_results(cache)
    except RuntimeError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2
    if not expected:
        print(f"ERROR: {cache / 'results.tsv'} has no supported rows", file=sys.stderr)
        return 2

    files = sorted(path for path in cache.glob("*.spv") if path.is_file())
    actual = {path.stem for path in files}
    missing = sorted(set(expected) - actual)
    extra = sorted(actual - set(expected))
    failures = []
    for shader_hash in missing:
        failures.append({
            "hash": shader_hash,
            "stage": expected[shader_hash],
            "kind": "missing-spv",
            "exit": "missing",
            "detail": "no .spv emitted for this supported results.tsv row",
        })
    for shader_hash in extra:
        failures.append({
            "hash": shader_hash,
            "stage": "?",
            "kind": "extra-spv",
            "exit": "extra",
            "detail": "no supported results.tsv row for this .spv",
        })
    for shader_hash, stage in invalid_rows.items():
        failures.append({
            "hash": shader_hash,
            "stage": stage,
            "kind": "invalid-result",
            "exit": "invalid-result",
            "detail": "results.tsv marks this block invalid",
        })
    for shader_hash in duplicates:
        failures.append({
            "hash": shader_hash,
            "stage": "?",
            "kind": "duplicate-result",
            "exit": "duplicate-result",
            "detail": "more than one results.tsv row for this hash",
        })

    jobs = max(1, args.jobs)
    checked = 0
    passed = 0
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        futures = {pool.submit(validate_one, validator, args.target_env, path): path for path in files}
        for future in concurrent.futures.as_completed(futures):
            path = futures[future]
            checked += 1
            detail = future.result()
            if detail:
                failures.append({
                    "hash": path.stem,
                    "stage": expected.get(path.stem, "?"),
                    "kind": "spirv-val",
                    "exit": "invalid",
                    "detail": detail,
                })
            else:
                passed += 1

    failures.sort(key=lambda item: (item["hash"], item["kind"]))
    summary, failure_path = write_reports(
        cache, validator, version, args.target_env, expected, files, checked, passed, failures, missing, extra,
        invalid_rows, unsupported, duplicates,
    )
    print("\n".join(summary))
    for failure in failures:
        print(f"FAIL {failure['kind']} {failure['hash']} {failure['stage']}: {failure['detail']}")
    print(f"report: {failure_path}")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
