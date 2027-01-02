#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run a repeatable performance baseline for the current engine on Windows or Linux.

A baseline has three parts:

  info   host OS/baseboard/CPU/memory/GPU/display refresh, Vulkan driver and renderer details,
         source revision and dirty state, runtime source tree hash, and the SHA-256 of each
         executable used.
  micro  repeats of the synthetic CPU component benchmark (`nxrt_tests aether_bench`) and
         the NVN 3,000-draw replay benchmark (`nxrt_gfx_tests gfx_nvn_scene_stress`).
  scene  fresh run folders staged from a warm template, each captured through the existing
         `scene_bench.py capture` tool (frame pacing, CPU, GPU, VRAM, pipeline cache).
         The default `script` mode uses the Windows-only test tooling and BENCH markers;
         `wall` mode uses a fixed wall window (log seconds) without script markers so the
         same report works on native Linux, where [test] script tooling is not built.
         With `--sampler-hz`, sampling-profiler folded stacks are summarised through
         `prof_report.py`; Linux wall mode passes the wall window and label to the
         engine (`NXRT_PROF_SAMPLE_WALL_START/END`, `NXRT_PROF_SAMPLE_LABEL`).

Example (Windows; run from engine/weavecore):

  python -I tools/perf/baseline_bench.py \\
    --label win-rx7900xt --out-dir ../../work/bench/baseline-2027-01-01/win \\
    --project-root . --repo-root ../.. \\
    --nxrt-tests D:/EmblemWeave-dev/runtime-build/release/nxrt_tests.exe \\
    --gfx-tests D:/EmblemWeave-dev/runtime-build/release/nxrt_gfx_tests.exe \\
    --micro-repeats 3 \\
    --scene-exe D:/EmblemWeave-dev/tmp/ew-perf-build/weavecore.exe \\
    --scene-template ../../work/bench/spin-stats --scene-route ../../work/bench/spin-stats/profile.nxs \\
    --scene-repeats 3 --sampler-hz 0

Example (Linux/WSL without scripted test tooling; fixed 45-75 s wall window, 85 s limit):

  cc -shared -fPIC -O2 tools/perf/csv_linebuf.c -o ../../work/bench/csv-linebuf.so -ldl
  LD_PRELOAD=$PWD/../../work/bench/csv-linebuf.so python3 -I tools/perf/baseline_bench.py \\
    --label linux-wsl-llvmpipe --out-dir ../../work/bench/baseline-2027-01-01/linux-wsl \\
    --project-root . --repo-root ../.. \\
    --nxrt-tests /root/ew-build/runtime-head/nxrt_tests \\
    --gfx-tests /root/ew-build/runtime-gfx-head/nxrt_gfx_tests \\
    --micro-repeats 3 --scene-mode wall --scene-max-seconds 85 \\
    --scene-wall-start 45 --scene-wall-end 75 \\
    --scene-exe /root/ew-native/build/game/weavecore \\
    --scene-template /root/ew-native/run --scene-repeats 3 --scene-tag linux-scene

Add `--sampler-hz 200 --sampler-label BENCH` to capture folded stacks over the same wall window.

The Linux deadline path ends weavecore with `_Exit(124)`, which skips stdio flushes; `csv_linebuf.c`
line-buffers `.csv` files opened for writing so the wall window rows are present. The capture is
still successful when the report's `capture.exit_code` is 124. See docs/SCENE_BENCHMARK.md.

The output directory gets host.json, micro.json, scene.json and baseline.json.  Raw
scene folders, CSV files, logs and folded stacks stay in that output directory.
A run with `--scene-repeats 0` records only info and micro results.  This tool does not
change the engine or its settings; the template's fixed config and warm caches are staged
unchanged except for `save_dir` (fresh copy of the save) and `[log] path = benchmark.log`
(so the capture log stays in the staged run folder).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

SCHEMA = 1
SCENE_STRESS_RE = re.compile(
    r"(\d+) frames of (\d+) draws: replay ([0-9.]+) ms per frame "
    r"\(([0-9.]+) us per draw\), wall ([0-9.]+) ms per frame, "
    r"draws counted (\d+), descriptor sets (\d+)"
)
LOCAL_TIME = lambda: datetime.now(timezone.utc).isoformat(timespec="seconds")


class BaselineError(RuntimeError):
    pass


def _sha256_file(path: Path):
    try:
        digest = hashlib.sha256()
        with path.open("rb") as handle:
            for chunk in iter(lambda: handle.read(1024 * 1024), b""):
                digest.update(chunk)
        return digest.hexdigest()
    except OSError:
        return None


def _tree_sha256(root: Path, entries: list[str]):
    """Hash a stable set of source files (relative path + file bytes), skipping build folders."""
    digest = hashlib.sha256()
    files: list[Path] = []
    for entry in entries:
        path = root / entry
        if path.is_file():
            files.append(path)
        elif path.is_dir():
            files.extend(
                p for p in path.rglob("*")
                if p.is_file() and not any(part in {"__pycache__", ".git", "build", "work"} for part in p.parts)
            )
    for path in sorted(files, key=lambda p: p.relative_to(root).as_posix()):
        rel = path.relative_to(root).as_posix()
        digest.update(rel.encode("utf-8"))
        digest.update(b"\0")
        digest.update((_sha256_file(path) or "").encode("ascii"))
        digest.update(b"\n")
    return {"sha256": digest.hexdigest(), "files": len(files)}


def _run(cmd: list[str], cwd: Path, env: dict | None = None, timeout: float = 120.0):
    try:
        proc = subprocess.run(
            cmd, cwd=str(cwd), env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, encoding="utf-8", errors="replace", timeout=timeout,
        )
        return proc.returncode, proc.stdout
    except subprocess.TimeoutExpired as exc:
        return 124, (exc.stdout or "") + "\nTIMEOUT\n"
    except OSError as exc:
        return 127, f"could not run {cmd[0]}: {exc}\n"


def _write_json(path: Path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2, sort_keys=True, allow_nan=False) + "\n", encoding="utf-8")


def _git(repo_root: Path, *args):
    code, out = _run(["git", "-C", str(repo_root), *args], repo_root, timeout=20)
    return out.strip() if code == 0 else None


def _parse_vulkan_summary(text: str):
    devices = []
    for match in re.finditer(r"GPU\d+:\s*\n((?:\s+\S+\s*=.*\n?)+)", text):
        device = {}
        for line in match.group(1).splitlines():
            key, sep, value = line.strip().partition("=")
            if sep:
                device[key.strip()] = value.strip()
        if device:
            devices.append(device)
    return devices


def _parse_vulkan_instance_version(text: str):
    match = re.search(r"^Vulkan Instance Version:\s*(\S+)", text, re.MULTILINE)
    return match.group(1) if match else None


def _find_vulkaninfo():
    path = shutil.which("vulkaninfo")
    if path:
        return path
    if sys.platform.startswith("win"):
        candidate = Path(os.environ.get("SystemRoot", "C:/Windows")) / "System32" / "vulkaninfo.exe"
        if candidate.is_file():
            return str(candidate)
    return None


def _vulkan_summary_info():
    result = {"instance_version": None, "devices": []}
    exe = _find_vulkaninfo()
    if not exe:
        return result
    code, out = _run([exe, "--summary"], Path.cwd(), timeout=30)
    if code != 0:
        return result
    result["instance_version"] = _parse_vulkan_instance_version(out)
    result["devices"] = _parse_vulkan_summary(out)
    return result


def _number_or_none(value):
    if isinstance(value, bool) or value is None:
        return None
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return int(value) if value.is_integer() else value
    try:
        number = float(value)
    except (TypeError, ValueError):
        return None
    return int(number) if number.is_integer() else number


def _int_or_none(value):
    number = _number_or_none(value)
    return int(number) if number is not None else None


def _clean_baseboard(data):
    if not isinstance(data, dict):
        return None
    board = {}
    for key in ("manufacturer", "product", "version"):
        value = data.get(key)
        if isinstance(value, str):
            value = value.strip()
        if value not in (None, ""):
            board[key] = value
    return board or None


def _clean_vulkan_drivers(data):
    if isinstance(data, dict):
        data = [data]
    drivers = []
    for item in data or []:
        if not isinstance(item, dict):
            continue
        driver = {}
        for key in ("adapter", "json", "library", "api_version"):
            value = item.get(key)
            if isinstance(value, str):
                value = value.strip()
            if value not in (None, ""):
                driver[key] = value
        if driver:
            drivers.append(driver)
    return drivers


def _max_refresh_hz(displays):
    rates = [d["refresh_hz"] for d in displays if isinstance(d.get("refresh_hz"), (int, float))]
    return max(rates) if rates else None


def _windows_displays(gpus):
    if isinstance(gpus, dict):
        gpus = [gpus]
    displays = []
    for gpu in gpus or []:
        if not isinstance(gpu, dict):
            continue
        refresh = _number_or_none(gpu.get("CurrentRefreshRate"))
        width = _int_or_none(gpu.get("CurrentHorizontalResolution"))
        height = _int_or_none(gpu.get("CurrentVerticalResolution"))
        if refresh is None and width is None and height is None:
            continue
        displays.append({
            "name": gpu.get("Name"),
            "refresh_hz": refresh,
            "width": width,
            "height": height,
            "min_refresh_hz": _number_or_none(gpu.get("MinRefreshRate")),
            "max_refresh_hz": _number_or_none(gpu.get("MaxRefreshRate")),
            "source": "Win32_VideoController",
        })
    return displays


def _parse_xrandr_query(text: str):
    displays = []
    current = None
    for line in text.splitlines():
        if not line.strip():
            continue
        if not line[0].isspace():
            match = re.match(r"^(\S+)\s+(connected|disconnected)\b(.*)$", line)
            current = None
            if not match or match.group(2) != "connected":
                continue
            geometry = re.search(r"\b(\d+)x(\d+)\+(-?\d+)\+(-?\d+)", match.group(3))
            current = {
                "name": match.group(1),
                "width": int(geometry.group(1)) if geometry else None,
                "height": int(geometry.group(2)) if geometry else None,
                "refresh_hz": None,
                "source": "xrandr",
            }
            displays.append(current)
        elif current is not None:
            mode = re.match(r"^\s+(\d+)x(\d+)\s+.*$", line)
            if not mode:
                continue
            starred = re.search(r"(\d+(?:\.\d+)?)\*", line)
            if starred:
                rate = _number_or_none(starred.group(1))
                current["width"] = int(mode.group(1))
                current["height"] = int(mode.group(2))
                current["refresh_hz"] = rate
    return displays


def _parse_xdpyinfo_size(text: str):
    match = re.search(r"dimensions:\s*(\d+)x(\d+)\s+pixels", text)
    return (int(match.group(1)), int(match.group(2))) if match else None


def _parse_wslg_weston_log(text: str):
    refresh = None
    rates = [int(v) for v in re.findall(r"rdp_monitor_refresh_rate:\s*(\d+)", text) if int(v) > 0]
    if rates:
        raw = rates[-1]
        refresh = _number_or_none(raw / 1000.0 if raw >= 1000 else float(raw))
    sizes = [(int(w), int(h)) for w, h in
             re.findall(r"DesktopWidth:\s*(\d+),\s*DesktopHeight:\s*(\d+)", text)
             if int(w) > 0 and int(h) > 0]
    if not sizes:
        sizes = [(int(w), int(h)) for w, h in
                 re.findall(r"Head mode change:\S+\s+NEW\s+width:(\d+),\s*height:(\d+)", text)
                 if int(w) > 0 and int(h) > 0]
    width = height = None
    if sizes:
        width, height = sizes[-1]
    if refresh is None and width is None and height is None:
        return None
    return {
        "name": "WSLg",
        "width": width,
        "height": height,
        "refresh_hz": refresh,
        "source": "/mnt/wslg/weston.log",
    }


def _read_text_trim(path: Path):
    try:
        value = path.read_text(encoding="utf-8", errors="replace").strip()
        return value or None
    except OSError:
        return None


def _parse_dmidecode_baseboard(text: str):
    board = {}
    for key, label in (("manufacturer", "Manufacturer"), ("product", "Product Name"), ("version", "Version")):
        match = re.search(rf"^\s*{label}:\s*(.+)$", text, re.MULTILINE | re.IGNORECASE)
        if match:
            board[key] = match.group(1)
    return _clean_baseboard(board)


def _linux_baseboard(roots=None):
    use_dmidecode = roots is None
    for root in roots or (Path("/sys/class/dmi/id"), Path("/sys/devices/virtual/dmi/id")):
        board = {
            "manufacturer": _read_text_trim(root / "board_vendor"),
            "product": _read_text_trim(root / "board_name") or _read_text_trim(root / "product_name"),
            "version": _read_text_trim(root / "board_version"),
        }
        cleaned = _clean_baseboard(board)
        if cleaned:
            return cleaned
    if use_dmidecode and shutil.which("dmidecode"):
        code, out = _run(["dmidecode", "-t", "baseboard"], Path.cwd(), timeout=10)
        if code == 0:
            board = _parse_dmidecode_baseboard(out)
            if board:
                return board
    return None


def _linux_displays():
    xrandr = shutil.which("xrandr")
    if xrandr:
        code, out = _run([xrandr, "--query"], Path.cwd(), timeout=10)
        if code == 0:
            displays = _parse_xrandr_query(out)
            if displays:
                return displays
    width = height = None
    xdpyinfo = shutil.which("xdpyinfo")
    if xdpyinfo:
        code, out = _run([xdpyinfo], Path.cwd(), timeout=10)
        if code == 0:
            size = _parse_xdpyinfo_size(out)
            if size:
                width, height = size
    weston = None
    try:
        weston = _parse_wslg_weston_log(
            Path("/mnt/wslg/weston.log").read_text(encoding="utf-8", errors="replace")
        )
    except OSError:
        pass
    if weston:
        if (not weston.get("width") or not weston.get("height")) and width is not None and height is not None:
            weston["width"], weston["height"] = width, height
        return [weston]
    if width is not None and height is not None:
        return [{
            "name": "X11 display",
            "width": width,
            "height": height,
            "refresh_hz": None,
            "source": "xdpyinfo",
        }]
    return []


def _windows_host_info():
    script = (
        "$ErrorActionPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; "
        "$o=Get-CimInstance Win32_OperatingSystem; $c=Get-CimInstance Win32_Processor | Select-Object -First 1; "
        "$s=Get-CimInstance Win32_ComputerSystem; $b=Get-CimInstance Win32_BaseBoard | Select-Object -First 1; "
        "$vd=@(Get-ItemProperty 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}\\0*' "
        "-ErrorAction SilentlyContinue | Where-Object { $_.VulkanDriverName } | ForEach-Object { "
        "$j=$_.VulkanDriverName; $lib=$null; $api=$null; "
        "try { $d=Get-Content -LiteralPath $j -Raw | ConvertFrom-Json; $lib=$d.ICD.library_path; $api=$d.ICD.api_version } catch {}; "
        "[pscustomobject]@{adapter=$_.DriverDesc; json=$j; library=$lib; api_version=$api} }); "
        "$g=@(Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,AdapterRAM,"
        "CurrentRefreshRate,CurrentHorizontalResolution,CurrentVerticalResolution,MinRefreshRate,MaxRefreshRate); "
        "[pscustomobject]@{os=$o.Caption; version=$o.Version; build=$o.BuildNumber; cpu=$c.Name; "
        "cores=$c.NumberOfCores; logical=$c.NumberOfLogicalProcessors; max_clock_mhz=$c.MaxClockSpeed; "
        "memory_bytes=$s.TotalPhysicalMemory; "
        "baseboard=[pscustomobject]@{manufacturer=$b.Manufacturer; product=$b.Product; version=$b.Version}; "
        "vulkan_drivers=$vd; gpus=$g} | ConvertTo-Json -Depth 5 -Compress"
    )
    code, out = _run(["powershell.exe", "-NoProfile", "-Command", script], Path.cwd(), timeout=30)
    data = None
    if code == 0:
        try:
            data = json.loads(out)
        except ValueError:
            data = None
    if not isinstance(data, dict):
        data = {"powershell_error": out.strip()[:500]}
    if isinstance(data.get("gpus"), dict):
        data["gpus"] = [data["gpus"]]
    elif data.get("gpus") is None:
        data["gpus"] = []
    if "baseboard" in data:
        data["baseboard"] = _clean_baseboard(data.get("baseboard"))
    data["vulkan_drivers"] = _clean_vulkan_drivers(data.get("vulkan_drivers"))
    displays = _windows_displays(data.get("gpus"))
    data["displays"] = displays
    data["display_refresh_hz"] = _max_refresh_hz(displays)
    vulkan = _vulkan_summary_info()
    data["vulkan_devices"] = vulkan["devices"]
    data["vulkan_instance_version"] = vulkan["instance_version"]
    return data


def _linux_host_info():
    info = {}
    try:
        info["os_release"] = Path("/etc/os-release").read_text(encoding="utf-8", errors="replace").strip().splitlines()
    except OSError:
        info["os_release"] = []
    try:
        cpu = Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="replace")
        match = re.search(r"^model name\s*:\s*(.+)$", cpu, re.MULTILINE)
        info["cpu_model"] = match.group(1).strip() if match else None
        info["logical_cpus"] = len(re.findall(r"^processor\s*:", cpu, re.MULTILINE))
    except OSError:
        info["cpu_model"] = None
    try:
        mem = Path("/proc/meminfo").read_text(encoding="utf-8", errors="replace")
        match = re.search(r"^MemTotal:\s*(\d+)\s*kB", mem, re.MULTILINE)
        info["memory_bytes"] = int(match.group(1)) * 1024 if match else None
    except OSError:
        info["memory_bytes"] = None
    info["wsl_distro"] = os.environ.get("WSL_DISTRO_NAME")
    info["baseboard"] = _linux_baseboard()
    displays = _linux_displays()
    info["displays"] = displays
    info["display_refresh_hz"] = _max_refresh_hz(displays)
    vulkan = _vulkan_summary_info()
    info["vulkan_devices"] = vulkan["devices"]
    info["vulkan_instance_version"] = vulkan["instance_version"]
    return info


def host_info(project_root: Path, repo_root: Path):
    info = {
        "platform": sys.platform,
        "system": platform.system(),
        "release": platform.release(),
        "version": platform.version(),
        "machine": platform.machine(),
        "python": platform.python_version(),
        "logical_cpus_python": os.cpu_count(),
    }
    if sys.platform.startswith("win"):
        info["windows"] = _windows_host_info()
    elif sys.platform.startswith("linux"):
        info["linux"] = _linux_host_info()
    info["source"] = {
        "repo_root": str(repo_root),
        "commit": _git(repo_root, "rev-parse", "HEAD"),
        "status_short": _git(repo_root, "status", "--short"),
    }
    status = info["source"]["status_short"]
    info["source"]["status_short"] = status
    info["source"]["dirty"] = bool(status.strip()) if status is not None else None
    info["source"]["dirty_entries"] = (
        len([line for line in status.splitlines() if line.strip()]) if status is not None else None
    )
    info["source"]["runtime_tree"] = _tree_sha256(
        project_root,
        ["runtime/CMakeLists.txt", "runtime/include", "runtime/src", "runtime/games",
         "game-build/weavecore/CMakeLists.txt", "game-build/weavecore/src"],
    )
    return info


def binary_info(path: Path | None):
    if path is None:
        return None
    path = path.resolve()
    if not path.exists():
        return {"path": str(path), "exists": False}
    stat = path.stat()
    return {
        "path": str(path),
        "exists": True,
        "bytes": stat.st_size,
        "mtime_utc": datetime.fromtimestamp(stat.st_mtime, timezone.utc).isoformat(timespec="seconds"),
        "sha256": _sha256_file(path),
    }


def parse_scene_stress(output: str):
    match = SCENE_STRESS_RE.search(output)
    if not match:
        return None
    frames, draws, replay_ms, us_per_draw, wall_ms, counted, descriptor_sets = match.groups()
    return {
        "frames": int(frames),
        "draws_per_frame": int(draws),
        "replay_ms_per_frame": float(replay_ms),
        "replay_us_per_draw": float(us_per_draw),
        "wall_ms_per_frame": float(wall_ms),
        "draws_counted": int(counted),
        "descriptor_sets": int(descriptor_sets),
    }


def _median_field(rows, key):
    values = [row[key] for row in rows if isinstance(row.get(key), (int, float))]
    return statistics.median(values) if values else None


def run_micro(args, out_dir: Path):
    project_root = Path(args.project_root).resolve()
    result = {
        "project_root": str(project_root),
        "aether_bench": None,
        "replay_stress": None,
    }
    if args.nxrt_tests:
        exe = Path(args.nxrt_tests).resolve()
        if not exe.exists():
            raise BaselineError(f"nxrt_tests does not exist: {exe}")
        repeats = []
        for index in range(1, args.micro_repeats + 1):
            report_path = out_dir / f"aether-{index}.json"
            log_path = out_dir / f"aether-{index}.log"
            env = dict(os.environ)
            env["NXRT_AETHER_BENCH_JSON"] = str(report_path)
            code, output = _run([str(exe), "aether_bench"], project_root, env, timeout=120)
            log_path.write_text(output, encoding="utf-8", errors="replace")
            report = None
            if report_path.exists():
                try:
                    report = json.loads(report_path.read_text(encoding="utf-8"))
                except ValueError:
                    report = None
            repeats.append({
                "index": index,
                "exit_code": code,
                "log": str(log_path),
                "report_json": str(report_path) if report_path.exists() else None,
                "report": report,
            })
        ok = [r for r in repeats if r["exit_code"] == 0 and r["report"]]
        medians = {}
        if ok:
            for section in ("conflict_cache", "spread_cache"):
                medians[section] = {}
                for layout in ("direct", "two_way", "four_way"):
                    rows = [r["report"].get(section, {}).get(layout, {}) for r in ok]
                    medians[section][layout] = {
                        "ns_per_lookup_median": _median_field(rows, "ns_per_lookup"),
                        "hit_rate": _median_field(rows, "hit_rate"),
                    }
            oracle_rows = [r["report"].get("oracle", {}) for r in ok]
            medians["oracle_ns_per_frame_median"] = _median_field(oracle_rows, "ns_per_frame")
        result["aether_bench"] = {
            "exe": binary_info(exe),
            "command": [str(exe), "aether_bench"],
            "repeats": repeats,
            "passed": sum(1 for r in repeats if r["exit_code"] == 0),
            "medians": medians,
        }
    if args.gfx_tests:
        exe = Path(args.gfx_tests).resolve()
        if not exe.exists():
            raise BaselineError(f"nxrt_gfx_tests does not exist: {exe}")
        repeats = []
        for index in range(1, args.micro_repeats + 1):
            log_path = out_dir / f"scene-stress-{index}.log"
            code, output = _run([str(exe), "gfx_nvn_scene_stress"], project_root, timeout=300)
            log_path.write_text(output, encoding="utf-8", errors="replace")
            metrics = parse_scene_stress(output)
            skipped = "SKIP:" in output
            repeats.append({
                "index": index,
                "exit_code": code,
                "skipped": skipped,
                "log": str(log_path),
                "metrics": metrics,
            })
        ok = [r["metrics"] for r in repeats if r["exit_code"] == 0 and r["metrics"]]
        medians = {}
        if ok:
            for key in ("replay_ms_per_frame", "replay_us_per_draw", "wall_ms_per_frame"):
                medians[key] = _median_field(ok, key)
        result["replay_stress"] = {
            "exe": binary_info(exe),
            "command": [str(exe), "gfx_nvn_scene_stress"],
            "repeats": repeats,
            "passed": sum(1 for r in repeats if r["exit_code"] == 0 and r["metrics"]),
            "medians": medians,
        }
    return result


def _set_ini_key(text: str, section: str, key: str, value: str) -> str:
    """Set key = value inside one INI section, appending the section/key when absent."""
    lines = text.splitlines()
    in_section = False
    section_end = None
    key_line = None
    for index, line in enumerate(lines):
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            if in_section:
                section_end = index
                break
            in_section = stripped[1:-1].strip().lower() == section.lower()
            section_end = index + 1
        elif in_section:
            section_end = index + 1
            if re.match(rf"^\s*{re.escape(key)}\s*=", line):
                key_line = index
                break
    if key_line is not None:
        lines[key_line] = f"{key} = {value}"
    elif section_end is not None and in_section:
        lines.insert(section_end, f"{key} = {value}")
    else:
        if lines and lines[-1].strip():
            lines.append("")
        lines += [f"[{section}]", f"{key} = {value}"]
    return "\n".join(lines) + "\n"


def stage_scene(template: Path, run_dir: Path, route: Path | None):
    template = template.resolve()
    run_dir = run_dir.resolve()
    if not (template / "emblemweave.ini").exists() or not (template / "controls.ini").exists():
        raise BaselineError(f"scene template needs emblemweave.ini and controls.ini: {template}")
    if run_dir.exists():
        shutil.rmtree(run_dir)
    run_dir.mkdir(parents=True)
    for name in ("emblemweave.ini", "controls.ini", "pipeline_cache.bin", "pipeline_keys.bin",
                 "pipeline_keys.usage.bin", "shader_order.txt"):
        source = template / name
        if source.exists():
            shutil.copy2(source, run_dir / name)
    for name in ("save", "bc7_cache"):
        source = template / name
        if source.exists():
            shutil.copytree(source, run_dir / name)
    if route is not None:
        shutil.copy2(route.resolve(), run_dir / route.name)
    save_dir = (run_dir / "save").resolve().as_posix()
    ini = run_dir / "emblemweave.ini"
    text = ini.read_text(encoding="utf-8", errors="replace")
    if re.search(r"(?m)^\s*save_dir\s*=", text):
        text = re.sub(r"(?m)^\s*save_dir\s*=.*$", f"save_dir = {save_dir}", text, count=1)
    else:
        raise BaselineError(f"{ini} has no save_dir entry to point at the staged save")
    text = _set_ini_key(text, "log", "path", "benchmark.log")
    ini.write_text(text, encoding="utf-8")
    return run_dir


def _scene_summary(report: dict):
    frame = report.get("frame", {})
    cpu = report.get("cpu", {})
    gpu = report.get("gpu", {})
    vram = report.get("vram", {})
    cache = report.get("pipeline_cache", {})
    capture = report.get("capture", {})
    return {
        "capture": {key: capture.get(key) for key in
                    ("capture_mode", "wall_start_s", "wall_end_s", "start_s", "end_s", "duration_s",
                     "frame_range", "exit_code", "max_seconds", "script", "route_sha256",
                     "emblemweave_ini_sha256", "controls_sha256")},
        "frame": {key: frame.get(key) for key in
                  ("mean_fps", "fps_1pct_low", "fps_0_1pct_low", "presents", "intervals")},
        "frame_ms": frame.get("frame_ms", {}),
        "cpu": {
            "render_thread": cpu.get("render_thread", {}),
            "renderer": cpu.get("renderer", {}),
            "nvn_replay": cpu.get("nvn_replay", {}),
        },
        "gpu": {key: gpu.get(key) for key in ("avg_ms", "p50_ms", "p99_ms", "max_ms", "draws_per_frame")},
        "vram": {key: vram.get(key) for key in
                 ("total_mb_peak", "total_mb_last", "dev_local_mb_last", "host_visible_mb_last", "peak_mb")},
        "pipeline_cache": {key: cache.get(key) for key in
                           ("status", "file_bytes", "loaded_bytes", "load_ms", "hits", "misses", "hit_rate",
                            "created", "failed", "linked_from_parts", "prewarm_taken", "prewarm_waited",
                            "keys", "background_builds")},
    }


def _scene_median(repeats):
    metrics = {
        "frame.mean_fps": lambda r: r["report"].get("frame", {}).get("mean_fps"),
        "frame.fps_1pct_low": lambda r: r["report"].get("frame", {}).get("fps_1pct_low"),
        "frame.fps_0_1pct_low": lambda r: r["report"].get("frame", {}).get("fps_0_1pct_low"),
        "frame.frame_ms.p50": lambda r: r["report"].get("frame", {}).get("frame_ms", {}).get("p50"),
        "frame.frame_ms.p99": lambda r: r["report"].get("frame", {}).get("frame_ms", {}).get("p99"),
        "cpu.render_thread.work_p99_ms": lambda r: r["report"].get("cpu", {}).get("render_thread", {}).get("work_p99_ms"),
        "cpu.renderer.render_cpu_ms_per_frame": lambda r: r["report"].get("cpu", {}).get("renderer", {}).get("render_cpu_ms_per_frame"),
        "cpu.renderer.replay_ms_per_frame": lambda r: r["report"].get("cpu", {}).get("renderer", {}).get("replay_ms_per_frame"),
        "cpu.nvn_replay.replay_ms": lambda r: r["report"].get("cpu", {}).get("nvn_replay", {}).get("replay_ms"),
        "gpu.avg_ms": lambda r: r["report"].get("gpu", {}).get("avg_ms"),
        "gpu.draws_per_frame": lambda r: r["report"].get("gpu", {}).get("draws_per_frame"),
        "vram.total_mb_peak": lambda r: r["report"].get("vram", {}).get("total_mb_peak"),
        "pipeline_cache.hit_rate": lambda r: r["report"].get("pipeline_cache", {}).get("hit_rate"),
        "pipeline_cache.prewarm_waited": lambda r: r["report"].get("pipeline_cache", {}).get("prewarm_waited"),
    }
    medians = {}
    for key, getter in metrics.items():
        values = []
        for item in repeats:
            value = getter(item)
            if isinstance(value, (int, float)):
                values.append(value)
        medians[key] = statistics.median(values) if values else None
    return medians


def sampler_env(args, run_dir: Path, wall_mode: bool) -> list[str]:
    """Environment overrides that enable the sampling profiler for one scene run."""
    if not args.sampler_hz:
        return []
    env = [
        f"NXRT_PROF_SAMPLE_HZ={args.sampler_hz}",
        f"NXRT_PROF_SAMPLE_OUT={run_dir / 'prof_samples.folded'}",
    ]
    if wall_mode:
        env += [
            f"NXRT_PROF_SAMPLE_WALL_START={args.scene_wall_start}",
            f"NXRT_PROF_SAMPLE_WALL_END={args.scene_wall_end}",
        ]
        if args.sampler_label:
            env += [f"NXRT_PROF_SAMPLE_LABEL={args.sampler_label}"]
    return env


def run_scene(args, out_dir: Path, scene_bench: Path, prof_report: Path):
    project_root = Path(args.project_root).resolve()
    wall_mode = args.scene_mode == "wall"
    template = Path(args.scene_template).expanduser()
    route = Path(args.scene_route).expanduser() if args.scene_route else None
    exe = Path(args.scene_exe).expanduser()
    if not exe.is_absolute():
        exe = (Path.cwd() / exe).resolve()
    if not exe.exists():
        raise BaselineError(f"scene executable does not exist: {exe}")
    if not template.exists():
        raise BaselineError(f"scene template directory does not exist: {template}")
    if not wall_mode and (route is None or not route.exists()):
        raise BaselineError(f"scene route does not exist: {route}")
    if wall_mode:
        if args.scene_wall_start is None or args.scene_wall_end is None:
            raise BaselineError("wall scene mode needs --scene-wall-start and --scene-wall-end")
        if args.scene_wall_end <= args.scene_wall_start:
            raise BaselineError("scene wall end must be after wall start")
        if args.scene_wall_end > args.scene_max_seconds:
            raise BaselineError("scene wall end must not exceed --scene-max-seconds")
    repeats = []
    for index in range(1, args.scene_repeats + 1):
        tag = f"{args.scene_tag}-{index}" if args.scene_repeats > 1 else args.scene_tag
        run_dir = out_dir / "runs" / tag
        stage_scene(template, run_dir, None if wall_mode else route)
        cmd = [
            sys.executable, "-I", str(scene_bench), "capture",
            "--run-dir", str(run_dir), "--exe", str(exe),
            "--tag", tag,
            "--max-seconds", str(args.scene_max_seconds), "--timeout-pad", "30",
            "--link", "rtld", "--replay-stats", str(args.scene_replay_stats),
            "--gpu-stats", str(args.scene_gpu_stats),
        ]
        if wall_mode:
            cmd += ["--wall-start", str(args.scene_wall_start), "--wall-end", str(args.scene_wall_end)]
        else:
            cmd += ["--script", str(run_dir / route.name)]
        if args.scene_size:
            cmd += ["--size", args.scene_size]
        if args.scene_fps_cap is not None:
            cmd += ["--fps-cap", str(args.scene_fps_cap)]
        if args.scene_vsync:
            cmd += ["--vsync"]
        env_overrides = list(args.scene_env or [])
        env_overrides += sampler_env(args, run_dir, wall_mode)
        for item in env_overrides:
            if "=" not in item:
                raise BaselineError(f"--scene-env expects KEY=VALUE, got {item!r}")
            cmd += ["--env", item]
        capture_log = out_dir / f"{tag}-capture.log"
        code, output = _run(cmd, Path.cwd(), timeout=args.scene_max_seconds + 90)
        capture_log.write_text(output, encoding="utf-8", errors="replace")
        report_path = run_dir / "benchmark.json"
        report = None
        if report_path.exists():
            try:
                report = json.loads(report_path.read_text(encoding="utf-8"))
            except ValueError:
                report = None
        item = {
            "index": index,
            "tag": tag,
            "run_dir": str(run_dir),
            "capture_exit_code": code,
            "capture_log": str(capture_log),
            "benchmark_json": str(report_path) if report_path.exists() else None,
            "report": report,
            "summary": _scene_summary(report) if report else None,
        }
        folded = run_dir / "prof_samples.folded"
        if args.sampler_hz and folded.exists():
            report_json = run_dir / "prof-report.json"
            prof_cmd = [
                sys.executable, "-I", str(prof_report), str(folded),
                "--top", "15", "--json", str(report_json),
            ]
            if args.sampler_label:
                prof_cmd += ["--label", args.sampler_label]
            prof_code, prof_out = _run(prof_cmd, Path.cwd(), timeout=120)
            item["sampler"] = {
                "folded": str(folded),
                "report_json": str(report_json),
                "exit_code": prof_code,
                "top_self": [],
                "top_inclusive": [],
                "samples": None,
            }
            if report_json.exists():
                try:
                    prof = json.loads(report_json.read_text(encoding="utf-8"))
                    item["sampler"]["samples"] = prof.get("samples")
                    item["sampler"]["top_self"] = prof.get("top_self", [])[:15]
                    item["sampler"]["top_inclusive"] = prof.get("top_inclusive", [])[:15]
                except ValueError:
                    pass
        repeats.append(item)
    ok = [r for r in repeats if r["report"] is not None and r["capture_exit_code"] == 0]
    return {
        "exe": binary_info(exe),
        "template": str(template.resolve()),
        "route": str(route.resolve()) if route is not None else None,
        "route_sha256": _sha256_file(route.resolve()) if route is not None else None,
        "command_template": "scene_bench.py capture",
        "mode": args.scene_mode,
        "wall_window_s": [args.scene_wall_start, args.scene_wall_end] if wall_mode else None,
        "max_seconds": args.scene_max_seconds,
        "replay_stats": args.scene_replay_stats,
        "gpu_stats": args.scene_gpu_stats,
        "size": args.scene_size or None,
        "fps_cap": args.scene_fps_cap,
        "vsync": bool(args.scene_vsync),
        "sampler_hz": args.sampler_hz,
        "sampler_label": args.sampler_label,
        "env": list(args.scene_env or []),
        "repeats": repeats,
        "passed": len(ok),
        "medians": _scene_median(ok),
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--label", required=True, help="name for this baseline record")
    parser.add_argument("--out-dir", type=Path, required=True, help="directory for baseline records and captures")
    parser.add_argument("--project-root", default=str(Path(__file__).resolve().parents[2]),
                        help="engine/weavecore folder (holds runtime/ and work/)")
    parser.add_argument("--repo-root", default=None, help="repository root for git metadata")
    parser.add_argument("--nxrt-tests", default=None, help="path to nxrt_tests executable")
    parser.add_argument("--gfx-tests", default=None, help="path to nxrt_gfx_tests executable")
    parser.add_argument("--micro-repeats", type=int, default=3)
    parser.add_argument("--scene-exe", default=None, help="path to weavecore executable")
    parser.add_argument("--scene-template", default=None, help="warm run folder with emblemweave.ini, controls.ini, save and caches")
    parser.add_argument("--scene-mode", choices=("script", "wall"), default="script",
                        help="script: Windows-only BENCH markers; wall: fixed log-time window (Linux)")
    parser.add_argument("--scene-route", default=None, help="scripted .nxs route with BENCH markers (script mode)")
    parser.add_argument("--scene-repeats", type=int, default=3)
    parser.add_argument("--scene-tag", default="scene")
    parser.add_argument("--scene-wall-start", type=float, default=45.0, help="wall window start in log seconds")
    parser.add_argument("--scene-wall-end", type=float, default=75.0, help="wall window end in log seconds")
    parser.add_argument("--scene-max-seconds", type=int, default=112)
    parser.add_argument("--scene-replay-stats", type=int, default=30)
    parser.add_argument("--scene-gpu-stats", type=int, default=30)
    parser.add_argument("--scene-size", default="", help="forwarded --size (e.g. 1920x1080)")
    parser.add_argument("--scene-fps-cap", type=int, default=None)
    parser.add_argument("--scene-vsync", action="store_true")
    parser.add_argument("--scene-env", action="append", default=[], help="forwarded --env KEY=VALUE")
    parser.add_argument("--sampler-hz", type=int, default=0, help="sampling profiler Hz (0 = off)")
    parser.add_argument("--sampler-label", default="BENCH", help="label to summarise from folded stacks (wall mode passes it as NXRT_PROF_SAMPLE_LABEL)")
    parser.add_argument("--skip-micro", action="store_true")
    parser.add_argument("--skip-scene", action="store_true")
    args = parser.parse_args(argv)
    if args.micro_repeats < 0 or args.scene_repeats < 0:
        parser.error("repeat counts must be non-negative")
    project_root = Path(args.project_root).expanduser().resolve()
    repo_root = Path(args.repo_root).expanduser().resolve() if args.repo_root else project_root
    out_dir = args.out_dir.expanduser().resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    if not args.skip_micro and not (args.nxrt_tests or args.gfx_tests):
        parser.error("give --nxrt-tests and/or --gfx-tests, or pass --skip-micro")
    if not args.skip_scene and args.scene_repeats > 0:
        if not (args.scene_exe and args.scene_template):
            parser.error("scene capture needs --scene-exe and --scene-template, or pass --skip-scene")
        if args.scene_mode == "script" and not args.scene_route:
            parser.error("script scene capture needs --scene-route, or use --scene-mode wall")

    tool_dir = Path(__file__).resolve().parent
    scene_bench = tool_dir / "scene_bench.py"
    prof_report = tool_dir / "prof_report.py"
    host = host_info(project_root, repo_root)
    host["label"] = args.label
    host["generated_at"] = LOCAL_TIME()
    host["binaries"] = {
        "nxrt_tests": binary_info(Path(args.nxrt_tests)) if args.nxrt_tests else None,
        "nxrt_gfx_tests": binary_info(Path(args.gfx_tests)) if args.gfx_tests else None,
        "weavecore": binary_info(Path(args.scene_exe)) if args.scene_exe else None,
    }
    _write_json(out_dir / "host.json", host)

    baseline = {"schema": SCHEMA, "label": args.label, "generated_at": LOCAL_TIME(), "host": host, "micro": None, "scene": None}
    if not args.skip_micro and args.micro_repeats > 0:
        micro = run_micro(args, out_dir)
        _write_json(out_dir / "micro.json", micro)
        baseline["micro"] = micro
    if not args.skip_scene and args.scene_repeats > 0:
        scene = run_scene(args, out_dir, scene_bench, prof_report)
        _write_json(out_dir / "scene.json", scene)
        baseline["scene"] = scene
    _write_json(out_dir / "baseline.json", baseline)
    counts = []
    if baseline["micro"]:
        if baseline["micro"]["aether_bench"]:
            counts.append(f"aether {baseline['micro']['aether_bench']['passed']}/{args.micro_repeats}")
        if baseline["micro"]["replay_stress"]:
            counts.append(f"replay {baseline['micro']['replay_stress']['passed']}/{args.micro_repeats}")
    if baseline["scene"]:
        counts.append(f"scene {baseline['scene']['passed']}/{args.scene_repeats}")
    print(f"wrote {out_dir / 'baseline.json'}: " + ", ".join(counts))
    ok = True
    if baseline["micro"]:
        ok &= baseline["micro"]["aether_bench"] is None or baseline["micro"]["aether_bench"]["passed"] == args.micro_repeats
        ok &= baseline["micro"]["replay_stress"] is None or baseline["micro"]["replay_stress"]["passed"] == args.micro_repeats
    if baseline["scene"]:
        ok &= baseline["scene"]["passed"] == args.scene_repeats
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
