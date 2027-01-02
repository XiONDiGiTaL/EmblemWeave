#!/usr/bin/env python3
"""Build the curated baseline evidence folder from raw captures (ignored work directory)."""
from __future__ import annotations

import argparse
import copy
import hashlib
import json
import shutil
from datetime import datetime, timezone
from pathlib import Path

REPO = Path(__file__).resolve().parents[4]
DEFAULT_BASELINE = "baseline-2027-01-01"
DEFAULT_TOOLS_DIR = REPO / "engine/weavecore/tools/perf"


def parse_args(argv=None):
    parser = argparse.ArgumentParser(
        description="Build the curated baseline evidence folder from raw captures."
    )
    parser.add_argument("--baseline", default=DEFAULT_BASELINE,
                        help=f"baseline name (default: {DEFAULT_BASELINE})")
    parser.add_argument("--config", type=Path,
                        help="baseline metadata JSON (default: tools/perf/baseline-evidence-<date>.json)")
    parser.add_argument("--raw-dir", type=Path,
                        help="raw capture directory (default: work/bench/<baseline>)")
    parser.add_argument("--out-dir", type=Path,
                        help="evidence output directory (default: docs/evidence/performance/<baseline>)")
    parser.add_argument("--tools-dir", type=Path,
                        help="perf tools directory (default: engine/weavecore/tools/perf)")
    parser.add_argument("--template-dir", type=Path,
                        help="Windows scene template directory (default: work/bench/spin-stats)")
    parser.add_argument("--csv-so", type=Path,
                        help="compiled csv_linebuf preload helper (default: work/bench/csv-linebuf.so)")
    parser.add_argument("--expect-win-scene-repeats", type=int,
                        help="override expected passed Windows scene repeats")
    parser.add_argument("--expect-sampler-repeats", type=int,
                        help="override expected passed sampler repeats")
    parser.add_argument("--expect-linux-scene-repeats", type=int,
                        help="override expected passed Linux scene repeats")
    return parser.parse_args(argv)


def resolve_repo_path(value: Path | None, default: Path) -> Path:
    if value is None:
        return default
    path = value.expanduser()
    return path if path.is_absolute() else REPO / path


def display_path(path: Path) -> str:
    try:
        return path.relative_to(REPO).as_posix()
    except ValueError:
        return str(path)


def sha(path: Path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load(raw: Path, rel: str):
    return json.loads((raw / rel).read_text(encoding="utf-8"))


def file_info(path: Path):
    return {"bytes": path.stat().st_size, "sha256": sha(path)} if path.exists() else None


def compact_repeats(scene):
    return [
        {key: r.get(key) for key in ("index", "tag", "capture_exit_code", "benchmark_json", "summary")}
        for r in scene["repeats"]
    ]


def compact_micro(micro):
    return {
        name: {"command": micro[name]["command"], "repeats": micro[name]["passed"],
               "medians": micro[name]["medians"]}
        for name in ("aether_bench", "replay_stress")
    }


def template_files(root: Path, names):
    out = {}
    for name in names:
        p = root / name
        if p.is_file():
            out[name] = file_info(p)
    return out


def check_passed(name, scene, expected):
    passed = scene.get("passed") if isinstance(scene, dict) else None
    if not isinstance(passed, int) or passed < 1:
        raise SystemExit(f"{name}: no passed repeats in raw capture (passed={passed!r})")
    if expected is not None and passed != expected:
        raise SystemExit(f"{name}: expected {expected} passed repeats, got {passed}")


def main(argv=None):
    args = parse_args(argv)
    suffix = args.baseline[len("baseline-"):] if args.baseline.startswith("baseline-") else args.baseline
    raw = resolve_repo_path(args.raw_dir, REPO / "work/bench" / args.baseline)
    out = resolve_repo_path(args.out_dir, REPO / "docs/evidence/performance" / args.baseline)
    tools_dir = resolve_repo_path(args.tools_dir, DEFAULT_TOOLS_DIR)
    template_dir = resolve_repo_path(args.template_dir, REPO / "work/bench/spin-stats")
    csv_so = resolve_repo_path(args.csv_so, REPO / "work/bench/csv-linebuf.so")
    config_path = resolve_repo_path(args.config, tools_dir / f"baseline-evidence-{suffix}.json")
    if not config_path.is_file():
        raise SystemExit(f"evidence config not found: {config_path}")
    config = json.loads(config_path.read_text(encoding="utf-8"))

    out.mkdir(parents=True, exist_ok=True)

    win_host = load(raw, "win/host.json")
    win_micro = load(raw, "win/micro.json")
    win_scene = load(raw, "win/scene.json")
    sampler_scene = load(raw, "win-sampler/scene.json")
    linux_host = load(raw, "linux-wsl/host.json")
    linux_micro = load(raw, "linux-wsl/micro.json")
    linux_scene = load(raw, "linux-wsl/scene.json")
    linux_baseline = load(raw, "linux-wsl/baseline.json")

    win_cfg = config["windows"]
    sampler_cfg = win_cfg["sampler"]
    sampler_rel = sampler_cfg.get("profile_relpath", "win-sampler/runs/win-sample")
    prof_rel = f"{sampler_rel}/prof-report.json"
    prof = load(raw, prof_rel)

    expected = config.get("expect_passed", {})
    check_passed("win_scene",
                 win_scene,
                 args.expect_win_scene_repeats if args.expect_win_scene_repeats is not None
                 else expected.get("win_scene"))
    check_passed("sampler_scene",
                 sampler_scene,
                 args.expect_sampler_repeats if args.expect_sampler_repeats is not None
                 else expected.get("sampler_scene"))
    check_passed("linux_scene",
                 linux_scene,
                 args.expect_linux_scene_repeats if args.expect_linux_scene_repeats is not None
                 else expected.get("linux_scene"))
    if args.expect_linux_scene_repeats is None and expected.get("linux_baseline_scene") is not None:
        check_passed("linux_baseline_scene", linux_baseline.get("scene", {}),
                     expected.get("linux_baseline_scene"))

    copies = {
        "windows-host.json": "win/host.json",
        "windows-micro.json": "win/micro.json",
        "windows-scene.json": "win/scene.json",
        "windows-sampler-host.json": "win-sampler/host.json",
        "windows-sampler-scene.json": "win-sampler/scene.json",
        "windows-prof-report.json": prof_rel,
        "linux-host.json": "linux-wsl/host.json",
        "linux-micro.json": "linux-wsl/micro.json",
        "linux-scene.json": "linux-wsl/scene.json",
        "linux-baseline.json": "linux-wsl/baseline.json",
    }
    for dst, src in copies.items():
        shutil.copy2(raw / src, out / dst)

    # Machine-readable summary. The raw copies above hold the full reports and per-repeat details.
    win_template_path = display_path(template_dir)
    win_scene_cfg = win_cfg["scene"]
    win_template = {
        "path": win_template_path,
        "files": template_files(template_dir, win_scene_cfg["template_file_names"]),
        "save": copy.deepcopy(win_scene_cfg["template_save"]),
    }
    win_host_cfg = win_cfg.get("host", {})
    win_host_data = {
        "os": win_host["windows"]["os"],
        "version": win_host["windows"]["version"],
        "build": win_host["windows"]["build"],
        "motherboard": win_host_cfg.get("motherboard"),
        "cpu": win_host["windows"]["cpu"].strip(),
        "cores": win_host["windows"]["cores"],
        "logical": win_host["windows"]["logical"],
        "max_clock_mhz": win_host["windows"]["max_clock_mhz"],
        "memory_bytes": win_host["windows"]["memory_bytes"],
        "gpus": win_host["windows"]["gpus"],
        "python": win_host["python"],
    }
    if win_host_data["motherboard"] is None:
        board = win_host["windows"].get("baseboard") or {}
        win_host_data["motherboard"] = " ".join(
            part for part in (board.get("manufacturer"), board.get("product")) if part
        ) or None
    win_host_data.update(copy.deepcopy(win_host_cfg))

    tools = {
        "baseline_bench.py": file_info(tools_dir / "baseline_bench.py"),
        "scene_bench.py": file_info(tools_dir / "scene_bench.py"),
        "prof_report.py": file_info(tools_dir / "prof_report.py"),
        "csv_linebuf.c": file_info(tools_dir / "csv_linebuf.c"),
        "csv_linebuf.so_used_on_linux": file_info(csv_so),
        "baseline-build-win.cmd": file_info(tools_dir / "baseline-build-win.cmd"),
        "reconfigure-baseline-win.cmd": file_info(tools_dir / "reconfigure-baseline-win.cmd"),
        "baseline-stage-wsl.sh": file_info(tools_dir / "baseline-stage-wsl.sh"),
        "baseline-linux-run.sh": file_info(tools_dir / "baseline-linux-run.sh"),
        "build-baseline-evidence.py": file_info(tools_dir / "build-baseline-evidence.py"),
        "evidence-config": file_info(config_path),
    }

    windows_scenario = {
        "name": win_cfg["name"],
        "platform": win_cfg["platform"],
        "host": win_host_data,
        "toolchain": copy.deepcopy(win_cfg["toolchain"]),
        "binaries": win_host["binaries"],
        "micro": compact_micro(win_micro),
        "scene": {
            "template": win_template,
            "route": f"{win_template_path}/profile.nxs{win_scene_cfg['route_suffix']}",
            "route_sha256": win_scene["route_sha256"],
            "capture_mode": win_scene_cfg["capture_mode"],
            "repeats": compact_repeats(win_scene),
            "medians": win_scene["medians"],
            "settings": copy.deepcopy(win_scene_cfg["settings"]),
        },
        "sampler": {
            "scene_repeats": sampler_cfg["scene_repeats"],
            "sampler_hz": sampler_scene["sampler_hz"],
            "sampler_label": sampler_scene["sampler_label"],
            "scene": {"repeats": compact_repeats(sampler_scene), "medians": sampler_scene["medians"]},
            "profiling_note": sampler_cfg["profiling_note"],
            "profiler": {
                "folded_bytes": (raw / sampler_rel / "prof_samples.folded").stat().st_size,
                "samples": prof["samples"],
                "all_samples": prof["all_samples"],
                "labels": {k: v["samples"] if isinstance(v, dict) and "samples" in v else v
                           for k, v in prof["labels"].items()},
                "top_self": prof["top_self"][:15],
                "top_inclusive": prof["top_inclusive"][:15],
                "threads": prof["threads"],
            },
        },
    }

    linux_cfg = config["linux"]
    linux_host_data = {
        "os": [line for line in linux_host["linux"]["os_release"] if line.startswith("PRETTY_NAME=")][0],
        "kernel": linux_host["release"],
        "kernel_version": linux_host["version"],
        "machine": linux_host["machine"],
        "cpu": linux_host["linux"]["cpu_model"],
        "logical_cpus": linux_host["linux"]["logical_cpus"],
        "memory_bytes": linux_host["linux"]["memory_bytes"],
        "wsl_distro": linux_host["linux"]["wsl_distro"],
        "vulkan_devices": linux_host["linux"]["vulkan_devices"],
        "python": linux_host["python"],
    }
    linux_scene_cfg = linux_cfg["scene"]
    linux_scenario = {
        "name": linux_cfg["name"],
        "platform": linux_cfg["platform"],
        "host": linux_host_data,
        "toolchain": copy.deepcopy(linux_cfg["toolchain"]),
        "binaries": linux_host["binaries"],
        "micro": compact_micro(linux_micro),
        "scene": {
            "template": copy.deepcopy(linux_cfg["template"]),
            "route": None,
            "profiling": copy.deepcopy(linux_scene_cfg["profiling"]),
            "capture_mode": linux_scene_cfg["capture_mode"],
            "wall_window_s": linux_scene["wall_window_s"],
            "max_seconds": linux_scene["max_seconds"],
            "repeats": compact_repeats(linux_scene),
            "medians": linux_scene["medians"],
            "settings": copy.deepcopy(linux_scene_cfg["settings"]),
            "command_note": f"Run with LD_PRELOAD of csv_linebuf.c built to {display_path(csv_so)} so frame/renderer CSV rows are flushed before the deadline _Exit(124). Engine exit code 124 is the expected deadline teardown code; scene_bench return code is 0.",
        },
    }

    source = {
        "commit": win_host["source"]["commit"],
        "runtime_tree": win_host["source"]["runtime_tree"],
        "windows_git_dirty": win_host["source"]["dirty"],
        "windows_git_dirty_entries": win_host["source"]["dirty_entries"],
        "linux_git_dirty": linux_host["source"]["dirty"],
    }
    source.update(copy.deepcopy(config["source"]))

    summary = {
        "schema": 1,
        "label": config["label"],
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "purpose": config["purpose"],
        "source": source,
        "tooling": tools,
        "windows": windows_scenario,
        "linux_wsl": linux_scenario,
        "limitations": copy.deepcopy(config["limitations"]),
    }

    summary_path = out / "summary.json"
    summary_path.write_text(json.dumps(summary, indent=2, sort_keys=True, allow_nan=False) + "\n", encoding="utf-8")

    manifest_files = sorted(p for p in out.iterdir() if p.is_file() and p.name != "MANIFEST.sha256")
    manifest = "".join(f"{sha(p)}  {p.name}\n" for p in manifest_files)
    (out / "MANIFEST.sha256").write_text(manifest, encoding="utf-8", newline="\n")
    print(f"wrote {summary_path} ({summary_path.stat().st_size} bytes) and {len(manifest_files)} evidence files")


if __name__ == "__main__":
    main()
