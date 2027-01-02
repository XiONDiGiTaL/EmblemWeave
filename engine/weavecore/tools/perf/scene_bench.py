#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Repeatable real-scene benchmark capture for the NVN runtime.

The benchmark is a fixed scripted route around one fixed save.  It does not add a profiler: it turns on the
runtime's existing instrumentation and reduces it to one JSON plus a readable Markdown report.

  python -I tools/perf/scene_bench.py capture --run-dir work/bench/dagsion --exe Game/weavecore.exe \\
      --script work/bench/dagsion/hub.nxs --tag dagsion-hub --max-seconds 120

  python -I tools/perf/scene_bench.py report --run-dir work/bench/dagsion

  python -I tools/perf/scene_bench.py compare --baseline before.json --candidate after.json \\
      --md-out compare.md --json-out compare.json

The compare command checks a candidate report against a baseline. A metric is only flagged as a regression when
its change is worse than both the per-metric tolerance (percent of the baseline plus an absolute floor), so
run-to-run noise does not count as a regression. It exits 1 on a regression (use --no-fail to always exit 0).

The route must contain two `@log` markers, by default `@log BENCH start` and `@log BENCH end`.  Everything
between them is measured; loading, the title screen and the warm-up before the first marker are not.

On a platform without scripted test tooling (native Linux: test scripts are a Windows-only build), pass
`--wall-start` and `--wall-end` in log seconds instead of `--script`.  The same report is built from the
fixed wall window, with `capture.capture_mode = "wall"` and no marker fields.

  python -I tools/perf/scene_bench.py capture --run-dir /root/run --exe /root/weavecore \\
      --max-seconds 85 --wall-start 45 --wall-end 75 --tag linux-wall

What is measured:
  frame pacing   one line per present in frame_csv: frame intervals, p50/p95/p99/p99.9/max, 1% and 0.1% lows
  CPU            the hitch budget's render-thread work and CPU distributions, plus renderer.csv's per-frame
                 render-thread total and replay time
  GPU            nvn.gpustats: GPU ms/frame average, p50/p90/p99/max and draws/frame
  VRAM           renderer.csv: total, device-local, host-visible and peak MB
  pipeline cache renderer.csv counters (hits, misses, builds, links, prewarm) plus the cache file/log lines

The frame CSV's time zero is the log line `frame csv ...: its time 0 is the time of this line`; the tool uses
that line's log timestamp to align frame_csv with the marker times. Renderer CSV rows are also selected by
time from that origin (their `timestamp_s`), not by `rt_frames` against presented frame numbers.

This is intentionally only a measurement tool.  It does not change `nvn_replay.cpp` and leaves `rt_check` off
because it is a correctness check, not a benchmark setting.
"""
from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import os
import re
import shutil
import statistics
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

SCHEMA = 1
DEFAULT_START_MARKER = "BENCH start"
DEFAULT_END_MARKER = "BENCH end"
DEFAULT_LOG_NAME = "benchmark.log"
LOG_TIME_RE = re.compile(r"^\[\s*([0-9]+(?:\.[0-9]+)?)\s+")
GPU_RE = re.compile(
    r"(\d+) frames: GPU ms/frame avg ([0-9.]+) p50 ([0-9.]+) p90 ([0-9.]+) p99 ([0-9.]+) max ([0-9.]+)"
    r".*?per frame: draws ([0-9.]+),"
)
RSTATS_RE = re.compile(r"(\d+) frames: replay ([0-9.]+) ms/frame .*?([0-9.]+) draws/frame")
HITCH_RE = re.compile(
    r"render thread ms:\s*work p50\s*([0-9.]+)\s+p95\s*([0-9.]+)\s+p99\s*([0-9.]+)\s+max\s*([0-9.]+)"
)
HITCH_CPU_RE = re.compile(
    r";\s*cpu p50\s*([0-9.]+)\s+p95\s*([0-9.]+)\s+p99\s*([0-9.]+)\s+max\s*([0-9.]+)"
)
PIPE_KEYS_RE = re.compile(
    r"keys known (\d+) \((\d+) from the file, (\d+) new\), (\d+) still to build"
)
PIPE_BG_RE = re.compile(
    r"background builds (\d+) \((\d+)\): whole (\d+), parts (\d+), upgrades (\d+)"
)
PIPE_DEFERRED_RE = re.compile(r"draws deferred (\d+) \((\d+)\), linked at the draw (\d+) \((\d+)\), built whole at the draw (\d+) \((\d+)\)")
CACHE_LOADED_RE = re.compile(r"pipeline cache loaded: (\d+) bytes from (.*?) in ([0-9.]+) ms")
CACHE_REJECTED_RE = re.compile(r"pipeline cache rejected the (\d+) bytes from (.*?) \(([0-9.]+) ms\)")
CACHE_EMPTY_RE = re.compile(r"pipeline cache: empty, created in ([0-9.]+) ms \((.*?)\)")
FRAME_CSV_ORIGIN = "frame csv"


class BenchError(RuntimeError):
    pass


# --------------------------------------------------------------------------- small helpers

def _read_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except OSError as e:
        raise BenchError(f"cannot read {path}: {e}") from e


def _float(value, default=None):
    try:
        return float(value)
    except (TypeError, ValueError):
        return default


def _sha256(path: Path):
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except OSError:
        return None


def _median(values):
    return statistics.median(values) if values else None


def _mean(values):
    return sum(values) / len(values) if values else None


def _percentile(values, q: float):
    """Linear-interpolated percentile, q in [0, 1]."""
    if not values:
        return None
    s = sorted(values)
    if len(s) == 1:
        return s[0]
    pos = (len(s) - 1) * q
    lo = int(math.floor(pos))
    hi = int(math.ceil(pos))
    if lo == hi:
        return s[lo]
    return s[lo] + (s[hi] - s[lo]) * (pos - lo)


def _round(value, digits=3):
    return None if value is None else round(float(value), digits)


def _looks_like_time(line: str):
    m = LOG_TIME_RE.match(line)
    return float(m.group(1)) if m else None


def read_log(path: Path):
    lines = _read_text(path).splitlines()
    entries = [(t, line) for line in lines if (t := _looks_like_time(line)) is not None]
    return lines, entries


def find_marker(entries, marker: str, which: str):
    for t, line in entries:
        if marker in line:
            return t, line
    raise BenchError(
        f"log has no {which} marker {marker!r}; add `@log {marker}` to the route "
        f"(and keep the same text passed to --start-marker/--end-marker)"
    )


def frame_csv_origin(entries):
    for t, line in entries:
        if FRAME_CSV_ORIGIN in line and "its time 0" in line:
            return t
    raise BenchError(
        "frame_csv is on but its `frame csv ...: its time 0` log line is missing; "
        "enable [nvn] frame_csv (the capture command does this) and use a windowed run"
    )


def _summarize(values):
    if not values:
        return {"count": 0, "mean": None, "p50": None, "p95": None, "p99": None, "max": None}
    return {
        "count": len(values),
        "mean": _round(_mean(values)),
        "p50": _round(_percentile(values, 0.50)),
        "p95": _round(_percentile(values, 0.95)),
        "p99": _round(_percentile(values, 0.99)),
        "p99.9": _round(_percentile(values, 0.999)),
        "max": _round(max(values)),
    }


def frame_stats(frame_ms):
    """Frame-interval distribution and the usual 1% / 0.1% lows."""
    out = {
        "intervals": len(frame_ms),
        "frame_ms": _summarize(frame_ms),
        "mean_fps": None,
        "fps_1pct_low": None,
        "fps_0_1pct_low": None,
        "frame_ms_1pct_low": None,
        "frame_ms_0_1pct_low": None,
        "frames_1pct_low": 0,
        "frames_0_1pct_low": 0,
        "threshold_ms_1pct_low": None,
        "threshold_ms_0_1pct_low": None,
    }
    if not frame_ms:
        return out
    s = sorted(frame_ms)
    mean_ms = sum(s) / len(s)
    out["mean_fps"] = _round(1000.0 / mean_ms) if mean_ms > 0 else None
    for pct, key in ((0.01, "1pct"), (0.001, "0_1pct")):
        count = max(1, int(math.ceil(len(s) * pct)))
        worst = s[-count:]
        avg = sum(worst) / count
        out[f"frames_{key}_low"] = count
        out[f"frame_ms_{key}_low"] = _round(avg)
        out[f"fps_{key}_low"] = _round(1000.0 / avg) if avg > 0 else None
        out[f"threshold_ms_{key}_low"] = _round(worst[0])
    return out


# --------------------------------------------------------------------------- frame CSV

def read_frame_rows(path: Path, origin_s: float, start_s: float, end_s: float):
    try:
        f = path.open(newline="", encoding="utf-8", errors="replace")
    except OSError as e:
        raise BenchError(f"cannot read frame CSV {path}: {e}") from e
    with f:
        reader = csv.DictReader(f)
        if not reader.fieldnames or "start_ms" not in reader.fieldnames:
            raise BenchError(f"{path} is not a frame_csv (no start_ms column)")
        rows = []
        for row in reader:
            start_ms = _float(row.get("start_ms"))
            if start_ms is None:
                continue
            t = origin_s + start_ms / 1000.0
            if start_s <= t <= end_s:
                rows.append(row)
    if len(rows) < 2:
        raise BenchError(
            f"only {len(rows)} present(s) between the markers in {path}; "
            "move the markers or run the scene longer"
        )
    return rows


def frame_section(rows):
    starts = [_float(r.get("start_ms")) for r in rows]
    starts = [x for x in starts if x is not None]
    intervals = [b - a for a, b in zip(starts, starts[1:]) if b > a]
    present = [_float(r.get("present_call_ms")) for r in rows]
    present = [x for x in present if x is not None]
    wait = [_float(r.get("wait_ms")) for r in rows]
    wait = [x for x in wait if x is not None]
    game_fps = [_float(r.get("game_fps")) for r in rows]
    game_fps = [x for x in game_fps if x is not None]
    section = frame_stats(intervals)
    section.update(
        {
            "presents": len(rows),
            "duration_s": _round(sum(intervals) / 1000.0),
            "present_call_ms": _summarize(present),
            "limiter_wait_ms": _summarize(wait),
            "game_fps_reported": _summarize(game_fps),
        }
    )
    return section


# --------------------------------------------------------------------------- renderer CSV

def read_renderer_rows(path: Path):
    if not path.exists():
        return []
    try:
        f = path.open(newline="", encoding="utf-8", errors="replace")
    except OSError as e:
        raise BenchError(f"cannot read renderer CSV {path}: {e}") from e
    with f:
        reader = csv.DictReader(f)
        if not reader.fieldnames or "rt_frames" not in reader.fieldnames or "timestamp_s" not in reader.fieldnames:
            return []
        rows = []
        for row in reader:
            if _float(row.get("rt_frames")) is None or _float(row.get("timestamp_s")) is None:
                continue
            rows.append(row)
    rows.sort(key=lambda r: _float(r.get("timestamp_s"), 0.0))
    return rows


def renderer_window(rows, start_s: float, end_s: float):
    """Select the `renderer.csv` rows that bracket a window in seconds after its first row.

    Row 0 is written on the first present, the same event that sets frame CSV time zero. Window
    selection uses `timestamp_s`, never `rt_frames`: `rt_frames` is a cumulative render-thread frame
    count, not a presented frame number.
    """
    rows = [r for r in rows if _float(r.get("timestamp_s")) is not None]
    if not rows:
        return []
    rows.sort(key=lambda r: _float(r.get("timestamp_s"), 0.0))
    t0 = _float(rows[0].get("timestamp_s"))
    start_t = t0 + start_s
    end_t = t0 + end_s
    i0 = 0
    i1 = len(rows) - 1
    for i, row in enumerate(rows):
        t = _float(row.get("timestamp_s"), 0.0)
        if t <= start_t:
            i0 = i
        if t >= end_t:
            i1 = i
            break
    if i1 <= i0:
        i0 = max(0, i0 - 1)
        i1 = min(len(rows) - 1, i1 + 1)
    return rows[i0:i1 + 1]


def _row_float(row, key, default=0.0):
    value = _float(row.get(key), None)
    return default if value is None else value


def _delta(rows, key):
    return _row_float(rows[-1], key) - _row_float(rows[0], key)


def _per_frame(rows, key):
    frames = _row_float(rows[-1], "rt_frames") - _row_float(rows[0], "rt_frames")
    if frames <= 0:
        return None
    return _delta(rows, key) / frames


def renderer_section(rows, start_s, end_s):
    usable = bool(rows) and any(_float(r.get("timestamp_s")) is not None for r in rows)
    out = {
        "available": usable,
        "rows": len(rows),
        "frames": None,
        "render_cpu_ms_per_frame": None,
        "replay_ms_per_frame": None,
        "pipeline_ms_per_frame": None,
        "present_ms_per_frame": None,
        "gpu_wait_ms_per_frame": None,
        "limiter_ms_per_frame": None,
        "vram": {
            "total_mb_last": None,
            "total_mb_peak": None,
            "dev_local_mb_last": None,
            "host_visible_mb_last": None,
            "allocs": None,
        },
        "pipeline_cache": {
            "hits": None,
            "misses": None,
            "hit_rate": None,
            "created": None,
            "failed": None,
            "linked_from_parts": None,
            "prewarm_taken": None,
            "prewarm_waited": None,
        },
    }
    if not usable:
        return out
    win = renderer_window(rows, start_s, end_s)
    if len(win) < 2:
        # A very short capture may fit inside one one-second row; use the whole file as the delta base.
        win = rows
    out["frames"] = _row_float(win[-1], "rt_frames") - _row_float(win[0], "rt_frames")
    out["render_cpu_ms_per_frame"] = _round(_per_frame(win, "rt_frame_cpu_ms"))
    out["replay_ms_per_frame"] = _round(_per_frame(win, "rt_replay_ms"))
    out["pipeline_ms_per_frame"] = _round(_per_frame(win, "rt_pipeline_ms"))
    out["present_ms_per_frame"] = _round(_per_frame(win, "rt_present_ms"))
    out["gpu_wait_ms_per_frame"] = _round(_per_frame(win, "rt_gpu_wait_ms"))
    out["limiter_ms_per_frame"] = _round(_per_frame(win, "rt_limiter_ms"))

    v = out["vram"]
    v["total_mb_last"] = _round(_row_float(win[-1], "gpu_total_mb"))
    v["dev_local_mb_last"] = _round(_row_float(win[-1], "gpu_dev_local_mb"))
    v["host_visible_mb_last"] = _round(_row_float(win[-1], "gpu_host_vis_mb"))
    v["total_mb_peak"] = _round(max(_row_float(r, "gpu_total_mb") for r in win))
    v["peak_mb"] = _round(max(_row_float(r, "gpu_peak_mb") for r in win))
    v["allocs"] = int(_row_float(win[-1], "gpu_allocs"))

    pc = out["pipeline_cache"]
    pc["hits"] = int(_delta(win, "pipe_cache_hits"))
    pc["misses"] = int(_delta(win, "pipe_cache_misses"))
    total = pc["hits"] + pc["misses"]
    pc["hit_rate"] = _round(pc["hits"] / total) if total > 0 else None
    pc["created"] = int(_delta(win, "pipe_gfx_created"))
    pc["failed"] = int(_delta(win, "pipe_gfx_failed"))
    pc["linked_from_parts"] = int(_delta(win, "pipe_linked_parts"))
    pc["prewarm_taken"] = int(_delta(win, "pipe_prewarm_taken"))
    pc["prewarm_waited"] = int(_delta(win, "pipe_prewarm_waited"))
    return out


# --------------------------------------------------------------------------- log metrics

def log_section(entries, start_s, end_s):
    gpu = []
    rstats = []
    hitch = []
    hitch_cpu = []
    pipe_keys = None
    pipe_bg = None
    pipe_deferred = None
    prewarm = None
    cache = {"file": None, "loaded_bytes": None, "load_ms": None, "status": "not logged"}

    for t, line in entries:
        if t is None:
            continue
        m = GPU_RE.search(line)
        if m and start_s <= t <= end_s:
            gpu.append(
                {
                    "frames": int(m.group(1)),
                    "avg_ms": float(m.group(2)),
                    "p50_ms": float(m.group(3)),
                    "p90_ms": float(m.group(4)),
                    "p99_ms": float(m.group(5)),
                    "max_ms": float(m.group(6)),
                    "draws": float(m.group(7)),
                }
            )
        m = RSTATS_RE.search(line)
        if m and start_s <= t <= end_s:
            rstats.append({"frames": int(m.group(1)), "replay_ms": float(m.group(2)), "draws": float(m.group(3))})
        m = HITCH_RE.search(line)
        if m and start_s <= t <= end_s:
            hitch.append({"p50": float(m.group(1)), "p95": float(m.group(2)), "p99": float(m.group(3)), "max": float(m.group(4))})
            cm = HITCH_CPU_RE.search(line)
            if cm:
                hitch_cpu.append({"p50": float(cm.group(1)), "p95": float(cm.group(2)), "p99": float(cm.group(3)), "max": float(cm.group(4))})
        m = PIPE_KEYS_RE.search(line)
        if m:
            pipe_keys = {
                "known": int(m.group(1)),
                "from_file": int(m.group(2)),
                "new": int(m.group(3)),
                "still_to_build": int(m.group(4)),
            }
        m = PIPE_BG_RE.search(line)
        if m:
            pipe_bg = {
                "total": int(m.group(1)),
                "session": int(m.group(2)),
                "whole": int(m.group(3)),
                "parts": int(m.group(4)),
                "upgrades": int(m.group(5)),
            }
        m = PIPE_DEFERRED_RE.search(line)
        if m:
            pipe_deferred = {
                "deferred": int(m.group(1)),
                "deferred_session": int(m.group(2)),
                "linked_at_draw": int(m.group(3)),
                "linked_at_draw_session": int(m.group(4)),
                "built_whole_at_draw": int(m.group(5)),
                "built_whole_at_draw_session": int(m.group(6)),
            }
        m = CACHE_LOADED_RE.search(line)
        if m:
            cache.update(file=m.group(2), loaded_bytes=int(m.group(1)), load_ms=float(m.group(3)), status="loaded")
        m = CACHE_REJECTED_RE.search(line)
        if m:
            cache.update(file=m.group(2), loaded_bytes=0, load_ms=float(m.group(3)), status="rejected")
        m = CACHE_EMPTY_RE.search(line)
        if m:
            cache.update(file=m.group(2), loaded_bytes=0, load_ms=float(m.group(1)), status="empty")
        if "prewarm so far:" in line:
            pm = re.search(
                r"prewarm so far: (\d+) recorded, (\d+) loaded, (\d+) queued \((\d+) moved ahead\), "
                r"(\d+) built ahead \((\d+) failed\), (\d+) taken by draws \((\d+) waited ([0-9.]+) ms\)",
                line,
            )
            if pm:
                prewarm = {
                    "recorded": int(pm.group(1)),
                    "loaded": int(pm.group(2)),
                    "queued": int(pm.group(3)),
                    "moved_ahead": int(pm.group(4)),
                    "built_ahead": int(pm.group(5)),
                    "failed": int(pm.group(6)),
                    "taken": int(pm.group(7)),
                    "waited": int(pm.group(8)),
                    "wait_ms": float(pm.group(9)),
                }

    gpu_frames = sum(x["frames"] for x in gpu)
    gpu_section = {
        "windows": len(gpu),
        "avg_ms": _round(sum(x["avg_ms"] * x["frames"] for x in gpu) / gpu_frames) if gpu_frames else None,
        "p50_ms": _round(_median([x["p50_ms"] for x in gpu])),
        "p90_ms": _round(_median([x["p90_ms"] for x in gpu])),
        "p99_ms": _round(_median([x["p99_ms"] for x in gpu])),
        "max_ms": _round(max((x["max_ms"] for x in gpu), default=None)),
        "draws_per_frame": _round(_median([x["draws"] for x in gpu])),
    }
    hitch_section = {
        "windows": len(hitch),
        "work_p50_ms": _round(_median([x["p50"] for x in hitch])),
        "work_p95_ms": _round(_median([x["p95"] for x in hitch])),
        "work_p99_ms": _round(_median([x["p99"] for x in hitch])),
        "work_max_ms": _round(max((x["max"] for x in hitch), default=None)),
        "cpu_p50_ms": _round(_median([x["p50"] for x in hitch_cpu])),
        "cpu_p95_ms": _round(_median([x["p95"] for x in hitch_cpu])),
        "cpu_p99_ms": _round(_median([x["p99"] for x in hitch_cpu])),
        "cpu_max_ms": _round(max((x["max"] for x in hitch_cpu), default=None)),
    }
    rstats_section = {
        "windows": len(rstats),
        "replay_ms": _round(_median([x["replay_ms"] for x in rstats])),
        "draws_per_frame": _round(_median([x["draws"] for x in rstats])),
    }
    return gpu_section, hitch_section, rstats_section, cache, pipe_keys, pipe_bg, pipe_deferred, prewarm


# --------------------------------------------------------------------------- report

def build_report(run_dir: Path, log_path: Path, frame_path: Path, renderer_path: Path, tag: str,
                 start_marker: str, end_marker: str, capture_meta=None, wall_start=None, wall_end=None):
    lines, entries = read_log(log_path)
    wall_mode = wall_start is not None or wall_end is not None
    if wall_mode:
        if wall_start is None or wall_end is None:
            raise BenchError("a wall window needs both wall_start and wall_end")
        start_s, end_s = float(wall_start), float(wall_end)
        if end_s <= start_s:
            raise BenchError(f"wall end is at {end_s:.3f}s, before wall start at {start_s:.3f}s")
        start_line, end_line = "", ""
    else:
        start_s, start_line = find_marker(entries, start_marker, "start")
        end_s, end_line = find_marker(entries, end_marker, "end")
        if end_s <= start_s:
            raise BenchError(f"end marker is at {end_s:.3f}s, before start marker at {start_s:.3f}s")

    origin_s = frame_csv_origin(entries)
    frame_rows = read_frame_rows(frame_path, origin_s, start_s, end_s)
    frame = frame_section(frame_rows)
    frame["start_s"] = _round(start_s)
    frame["end_s"] = _round(end_s)
    frame["capture_s"] = _round(end_s - start_s)
    frame["frame_csv_origin_s"] = _round(origin_s)

    presents = [_float(r.get("present")) for r in frame_rows if _float(r.get("present")) is not None]
    start_frame = min(presents) if presents else 0
    end_frame = max(presents) if presents else 0
    renderer_rows = read_renderer_rows(renderer_path)
    # frame CSV time zero is the first present; renderer.csv row 0 is also written on the first present.
    renderer = renderer_section(renderer_rows, start_s - origin_s, end_s - origin_s)

    gpu, hitch, rstats, cache, pipe_keys, pipe_bg, pipe_deferred, prewarm = log_section(entries, start_s, end_s)

    # The cache path/log line may be before the start marker; report the file that belongs to this run.
    cache_path = cache.get("file")
    if not cache_path:
        cache_path = str(run_dir / "pipeline_cache.bin")
    cp = Path(cache_path)
    if not cp.is_absolute():
        cp = run_dir / cp
    cache["file"] = str(cp)
    cache["file_bytes"] = cp.stat().st_size if cp.exists() else None
    cache["hits"] = renderer["pipeline_cache"]["hits"]
    cache["misses"] = renderer["pipeline_cache"]["misses"]
    cache["hit_rate"] = renderer["pipeline_cache"]["hit_rate"]
    cache["created"] = renderer["pipeline_cache"]["created"]
    cache["failed"] = renderer["pipeline_cache"]["failed"]
    cache["linked_from_parts"] = renderer["pipeline_cache"]["linked_from_parts"]
    cache["prewarm_taken"] = renderer["pipeline_cache"]["prewarm_taken"]
    cache["prewarm_waited"] = renderer["pipeline_cache"]["prewarm_waited"]
    cache["keys"] = pipe_keys
    cache["background_builds"] = pipe_bg
    cache["deferred_draws"] = pipe_deferred
    cache["prewarm_log"] = prewarm

    report = {
        "schema": SCHEMA,
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "tag": tag,
        "run_dir": str(run_dir),
        "capture": {
            "capture_mode": "wall" if wall_mode else "markers",
            "start_marker": None if wall_mode else start_marker,
            "end_marker": None if wall_mode else end_marker,
            "start_marker_line": start_line.strip()[:300],
            "end_marker_line": end_line.strip()[:300],
            "wall_start_s": _round(start_s) if wall_mode else None,
            "wall_end_s": _round(end_s) if wall_mode else None,
            "start_s": _round(start_s),
            "end_s": _round(end_s),
            "duration_s": _round(end_s - start_s),
            "frame_range": [start_frame, end_frame],
        },
        "frame": frame,
        "cpu": {
            "render_thread": hitch,
            "renderer": {
                "frames": renderer["frames"],
                "render_cpu_ms_per_frame": renderer["render_cpu_ms_per_frame"],
                "replay_ms_per_frame": renderer["replay_ms_per_frame"],
                "pipeline_ms_per_frame": renderer["pipeline_ms_per_frame"],
                "present_ms_per_frame": renderer["present_ms_per_frame"],
                "gpu_wait_ms_per_frame": renderer["gpu_wait_ms_per_frame"],
                "limiter_ms_per_frame": renderer["limiter_ms_per_frame"],
            },
            "nvn_replay": rstats,
        },
        "gpu": gpu,
        "vram": renderer["vram"],
        "pipeline_cache": cache,
        "sources": {
            "log": str(log_path),
            "frame_csv": str(frame_path),
            "renderer_csv": str(renderer_path),
        },
    }
    if capture_meta:
        report["capture"].update(capture_meta)
    return report


def _fmt(value, digits=2, suffix=""):
    if value is None:
        return "n/a"
    if isinstance(value, bool):
        return "yes" if value else "no"
    if isinstance(value, (int, float)):
        return f"{value:.{digits}f}{suffix}"
    return str(value)


def render_markdown(report):
    f = report["frame"]
    c = report["cpu"]
    rt = c["renderer"]
    h = c["render_thread"]
    g = report["gpu"]
    v = report["vram"]
    pc = report["pipeline_cache"]
    cap = report["capture"]
    lines = [
        f"# Scene benchmark: {report['tag']}",
        "",
        f"- Run directory: `{report['run_dir']}`",
        f"- Capture: {_fmt(cap['start_s'], 3)} s to {_fmt(cap['end_s'], 3)} s "
        f"({_fmt(cap['duration_s'], 3)} s, frames {cap['frame_range'][0]}..{cap['frame_range'][1]})",
        f"- Log: `{report['sources']['log']}`",
        f"- Frame CSV: `{report['sources']['frame_csv']}`",
        "",
        "## Frame pacing",
        "",
        "| Metric | Value |",
        "|---|---:|",
        f"| Presents captured | {f['presents']} |",
        f"| Intervals | {f['intervals']} |",
        f"| Mean FPS | {_fmt(f['mean_fps'])} |",
        f"| 1% low FPS | {_fmt(f['fps_1pct_low'])} |",
        f"| 0.1% low FPS | {_fmt(f['fps_0_1pct_low'])} |",
        f"| 1% low frame time | {_fmt(f['frame_ms_1pct_low'], 3, ' ms')} |",
        f"| 0.1% low frame time | {_fmt(f['frame_ms_0_1pct_low'], 3, ' ms')} |",
        f"| Frame time p50 / p95 / p99 / p99.9 / max | {_fmt(f['frame_ms']['p50'], 3)} / {_fmt(f['frame_ms']['p95'], 3)} / "
        f"{_fmt(f['frame_ms']['p99'], 3)} / {_fmt(f['frame_ms']['p99.9'], 3)} / {_fmt(f['frame_ms']['max'], 3)} ms |",
        f"| Present call p50 / p99 | {_fmt(f['present_call_ms']['p50'], 3)} / {_fmt(f['present_call_ms']['p99'], 3)} ms |",
        f"| Limiter wait p50 / p99 | {_fmt(f['limiter_wait_ms']['p50'], 3)} / {_fmt(f['limiter_wait_ms']['p99'], 3)} ms |",
        "",
        "The 1% and 0.1% lows are the mean of the slowest ceil(N / 100) and ceil(N / 1000) frame intervals; "
        "the FPS values are 1000 / that mean. Frame intervals are consecutive `start_ms` values, so they include "
        "the limiter wait. Present call time is the renderer's present work and is reported separately.",
        "",
        "## CPU",
        "",
        "| Metric | Value |",
        "|---|---:|",
        f"| Render-thread work p50 / p95 / p99 / max | {_fmt(h['work_p50_ms'], 3)} / {_fmt(h['work_p95_ms'], 3)} / "
        f"{_fmt(h['work_p99_ms'], 3)} / {_fmt(h['work_max_ms'], 3)} ms |",
        f"| Render-thread CPU p50 / p95 / p99 / max | {_fmt(h['cpu_p50_ms'], 3)} / {_fmt(h['cpu_p95_ms'], 3)} / "
        f"{_fmt(h['cpu_p99_ms'], 3)} / {_fmt(h['cpu_max_ms'], 3)} ms |",
        f"| Render CPU total per frame | {_fmt(rt['render_cpu_ms_per_frame'], 3, ' ms')} |",
        f"| Replay per frame | {_fmt(rt['replay_ms_per_frame'], 3, ' ms')} |",
        f"| nvn.rstats replay per frame | {_fmt(c['nvn_replay']['replay_ms'], 3, ' ms')} |",
        f"| Draws per frame (GPU line) | {_fmt(g['draws_per_frame'], 1)} |",
        f"| Hitch budget windows | {h['windows']} |",
        "",
        "`render thread work` is the hitch budget's render-thread distribution. `render CPU total per frame` and "
        "`replay per frame` are deltas of the cumulative `renderer.csv` counters over the capture; they include "
        "the whole per-frame render work, including pipeline and upload time.",
        "",
        "## GPU",
        "",
        "| Metric | Value |",
        "|---|---:|",
        f"| GPU ms/frame avg | {_fmt(g['avg_ms'], 3)} |",
        f"| GPU p50 / p90 / p99 / max | {_fmt(g['p50_ms'], 3)} / {_fmt(g['p90_ms'], 3)} / {_fmt(g['p99_ms'], 3)} / {_fmt(g['max_ms'], 3)} ms |",
        f"| Windows | {g['windows']} |",
        "",
        "GPU time is the sum of each submission's first-to-last timestamp; the present's own command buffer is not included.",
        "",
        "## VRAM",
        "",
        "| Metric | Value |",
        "|---|---:|",
        f"| Total MB (last) | {_fmt(v['total_mb_last'], 1)} |",
        f"| Total MB (peak in capture) | {_fmt(v['total_mb_peak'], 1)} |",
        f"| GPU peak MB (reported) | {_fmt(v.get('peak_mb'), 1)} |",
        f"| Device-local MB (last) | {_fmt(v['dev_local_mb_last'], 1)} |",
        f"| Host-visible MB (last) | {_fmt(v['host_visible_mb_last'], 1)} |",
        f"| Allocations (last) | {_fmt(v['allocs'], 0)} |",
        "",
        "## Pipeline cache",
        "",
        "| Metric | Value |",
        "|---|---:|",
        f"| Cache file | `{pc['file']}` |",
        f"| Cache file bytes | {_fmt(pc['file_bytes'], 0)} |",
        f"| Loaded bytes | {_fmt(pc['loaded_bytes'], 0)} |",
        f"| Load time | {_fmt(pc['load_ms'], 1, ' ms')} |",
        f"| Status | {pc['status']} |",
        f"| Pipeline-cache hits / misses | {_fmt(pc['hits'], 0)} / {_fmt(pc['misses'], 0)} |",
        f"| Hit rate | {_fmt(pc['hit_rate'] * 100 if pc['hit_rate'] is not None else None, 1, '%')} |",
        f"| Graphics pipelines created / failed | {_fmt(pc['created'], 0)} / {_fmt(pc['failed'], 0)} |",
        f"| Linked from parts | {_fmt(pc['linked_from_parts'], 0)} |",
        f"| Prewarm taken / waited | {_fmt(pc['prewarm_taken'], 0)} / {_fmt(pc['prewarm_waited'], 0)} |",
    ]
    keys = pc.get("keys")
    if keys:
        lines.append(f"| Keys known (from file / new / to build) | {keys['known']} ({keys['from_file']} / {keys['new']} / {keys['still_to_build']}) |")
    bg = pc.get("background_builds")
    if bg:
        lines.append(f"| Background builds (whole / parts / upgrades) | {bg['total']} ({bg['whole']} / {bg['parts']} / {bg['upgrades']}) |")
    lines += [
        "",
        "## Reproduce",
        "",
        "```text",
        "python -I tools/perf/scene_bench.py report --run-dir " + report["run_dir"],
        "```",
        "",
        "The capture command and marker times are in `benchmark.json`; keep the route and save fixed when comparing runs.",
        "",
    ]
    return "\n".join(lines)


def write_report(report, run_dir: Path, json_out: Path | None, md_out: Path | None):
    json_path = json_out if json_out is not None else (run_dir / "benchmark.json")
    md_path = md_out if md_out is not None else (run_dir / "benchmark.md")
    json_path.parent.mkdir(parents=True, exist_ok=True)
    md_path.parent.mkdir(parents=True, exist_ok=True)
    json_path.write_text(json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n", encoding="utf-8")
    md_path.write_text(render_markdown(report), encoding="utf-8")
    return json_path, md_path


# --------------------------------------------------------------------------- capture

def _patch_controls(path: Path, fps_cap, vsync, size):
    if fps_cap is None and vsync is None and not size:
        return
    if not path.exists():
        raise BenchError(f"{path} is missing; cannot apply --fps-cap/--vsync/--size")
    backup = path.with_name(path.name + ".scene-bench-orig")
    if not backup.exists():
        shutil.copyfile(path, backup)
    # Patch the current file, not the backup: a second run with a different cap must win, and edits made between
    # runs should not be silently discarded.
    text = path.read_text(encoding="utf-8", errors="replace")
    updates = []
    if fps_cap is not None:
        updates.append(("fps_cap", str(fps_cap)))
    if vsync is not None:
        updates.append(("vsync", str(int(vsync))))
    if size:
        w, h = size.lower().split("x", 1)
        updates += [("width", w), ("height", h)]
    for key, value in updates:
        line = f"{key} = {value}"
        if re.search(r"(?m)^\s*%s\s*=" % re.escape(key), text):
            text = re.sub(r"(?m)^\s*%s\s*=.*$" % re.escape(key), line, text, count=1)
        elif re.search(r"(?m)^\s*\[display\]\s*$", text):
            text = re.sub(r"(?m)^(\s*\[display\]\s*)$", r"\1\n" + line, text, count=1)
        else:
            text += "\n[display]\n" + line + "\n"
    path.write_text(text, encoding="utf-8")


def capture(args):
    run_dir = Path(args.run_dir).expanduser().resolve()
    exe = Path(args.exe).expanduser()
    if not exe.is_absolute():
        exe = (Path.cwd() / exe).resolve()
    script = Path(args.script).expanduser() if args.script else None
    if script is not None and not script.is_absolute():
        script = (Path.cwd() / script).resolve()
    check_paths = [(exe, "executable"), (run_dir, "run directory")]
    if script is not None and (not args.wall_start and not args.wall_end):
        check_paths.insert(1, (script, "route script"))
    for path, what in check_paths:
        if not path.exists():
            raise BenchError(f"{what} does not exist: {path}")
    if not run_dir.is_dir():
        raise BenchError(f"run directory is not a directory: {run_dir}")
    if not (run_dir / "emblemweave.ini").exists():
        raise BenchError(f"run directory has no emblemweave.ini: {run_dir}")
    wall_mode = args.wall_start is not None or args.wall_end is not None
    if wall_mode:
        if args.wall_start is None or args.wall_end is None:
            raise BenchError("wall mode needs both --wall-start and --wall-end")
        if args.wall_end <= args.wall_start:
            raise BenchError(f"--wall-end ({args.wall_end}) must be after --wall-start ({args.wall_start})")
        script = None
    else:
        if not script:
            raise BenchError("a script route is required unless --wall-start/--wall-end are given")
        route_text = script.read_text(encoding="utf-8", errors="replace")
        for marker in (args.start_marker, args.end_marker):
            if f"@log {marker}" not in route_text:
                raise BenchError(f"route {script} has no `@log {marker}` marker")
    if args.base_controls:
        base = Path(args.base_controls).expanduser().resolve()
        if not base.exists():
            raise BenchError(f"base controls.ini does not exist: {base}")
        target = run_dir / "controls.ini"
        if base != target.resolve():
            shutil.copyfile(base, target)
    _patch_controls(run_dir / "controls.ini", args.fps_cap, args.vsync, args.size)

    log_path = run_dir / args.log_name
    frame_path = run_dir / args.frame_csv
    renderer_path = run_dir / args.renderer_csv
    for path in (log_path, frame_path, renderer_path):
        path.parent.mkdir(parents=True, exist_ok=True)
        try:
            path.unlink()
        except FileNotFoundError:
            pass
    testout = run_dir / "testout"
    testout.mkdir(exist_ok=True)

    env = dict(os.environ)
    env.update({
        "NXRT_LOG_LEVEL": "info",
        "NXRT_BOOT_GFX": "window",
        "NXRT_NVN_REPLAY_STATS": str(args.replay_stats),
        "NXRT_NVN_FRAME_CSV": str(frame_path),
        "NXRT_NVN_RENDER_PREP": "0",
        "NXRT_NVN_RT_CHECK": "0",
        "NXRT_NVN_LEAN_AB": "0",
        "NXRT_NVN_OUT_PROG_AB": "0",
        "NXRT_PROF_RENDERER_PROFILING": "1",
        "NXRT_PROF_RENDERER_CSV": str(renderer_path),
        "NXRT_PROF_GPU_STATS": str(args.gpu_stats),
        "NXRT_PROF_GPU_PASSES": "0",
    })
    if not wall_mode:
        env.update({
            "NXRT_TEST_SCRIPT": str(script),
            "NXRT_TEST_OUT": str(testout),
            "NXRT_TEST_FRAME_SOURCE": args.frame_source,
            "NXRT_TEST_WALL_TIMEOUT_S": str(args.max_seconds + args.timeout_pad),
            "NXRT_TEST_DETERMINISTIC": "0",
        })
    if args.regions:
        env["NXRT_TEST_REGIONS"] = str(Path(args.regions).expanduser().resolve())
    if args.romfs:
        env["NXRT_FS_ROMFS"] = str(Path(args.romfs).expanduser().resolve())
    if args.save_dir:
        env["NXRT_FS_SAVE_DIR"] = str(Path(args.save_dir).expanduser().resolve())
    if args.bc7_cache:
        env["NXRT_NVN_BC7_CACHE"] = str(Path(args.bc7_cache).expanduser().resolve())
    if args.pipeline_cache:
        env["NXRT_NVN_PIPELINE_CACHE"] = str(Path(args.pipeline_cache).expanduser().resolve())
    for item in args.env:
        if "=" not in item:
            raise BenchError(f"--env expects KEY=VALUE, got {item!r}")
        k, v = item.split("=", 1)
        env[k] = v

    cmd = [str(exe), "--log", str(log_path), "--max-seconds", str(args.max_seconds)]
    if args.link:
        cmd += ["--link", args.link]
    cmd += args.arg
    out_path = run_dir / "run.out"
    print(f"running {exe.name} in {run_dir}")
    print(f"  log {log_path.name}, frames {frame_path.name}, renderer {renderer_path.name}")
    with out_path.open("w", encoding="utf-8", errors="replace") as out:
        p = subprocess.Popen(cmd, cwd=str(run_dir), env=env, stdout=out, stderr=subprocess.STDOUT)
        try:
            rc = p.wait(timeout=args.max_seconds + args.timeout_pad + 30)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
            rc = 124
    print(f"process exit {rc}")
    if not log_path.exists():
        raise BenchError(f"no log was written: {log_path}")
    try:
        report = build_report(
            run_dir, log_path, frame_path, renderer_path, args.tag or run_dir.name,
            args.start_marker, args.end_marker,
            capture_meta={
                "command": cmd,
                "exit_code": rc,
                "exe": str(exe),
                "script": str(script) if script else None,
                "route_sha256": _sha256(script) if script else None,
                "emblemweave_ini_sha256": _sha256(run_dir / "emblemweave.ini"),
                "controls_sha256": _sha256(run_dir / "controls.ini"),
                "max_seconds": args.max_seconds,
                "fps_cap": args.fps_cap,
                "vsync": args.vsync,
                "size": args.size or None,
                "replay_stats": args.replay_stats,
                "gpu_stats": args.gpu_stats,
                "frame_source": args.frame_source if not wall_mode else None,
                "wall_start_s": args.wall_start if wall_mode else None,
                "wall_end_s": args.wall_end if wall_mode else None,
            },
            wall_start=args.wall_start if wall_mode else None,
            wall_end=args.wall_end if wall_mode else None,
        )
    except BenchError:
        print(f"run.out tail ({out_path}):", file=sys.stderr)
        try:
            tail = out_path.read_text(encoding="utf-8", errors="replace").splitlines()[-20:]
            print("\n".join(tail), file=sys.stderr)
        except OSError:
            pass
        raise
    json_path, md_path = write_report(report, run_dir, args.json_out, args.md_out)
    print(f"wrote {json_path}")
    print(f"wrote {md_path}")
    print(f"frames {report['frame']['intervals']} | mean {_fmt(report['frame']['mean_fps'])} fps | "
          f"1% low {_fmt(report['frame']['fps_1pct_low'])} | 0.1% low {_fmt(report['frame']['fps_0_1pct_low'])}")
    return 0


REPORT_CAPTURE_KEYS = (
    "start_marker", "end_marker", "start_marker_line", "end_marker_line",
    "start_s", "end_s", "duration_s", "frame_range",
)


def _existing_capture_meta(report_path: Path):
    """Return non-marker capture fields from an existing report, or None when unreadable."""
    try:
        old = json.loads(report_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    capture = old.get("capture") if isinstance(old, dict) else None
    if not isinstance(capture, dict):
        return None
    preserved = {k: v for k, v in capture.items() if k not in REPORT_CAPTURE_KEYS}
    return preserved or None


def report_cmd(args):
    run_dir = Path(args.run_dir).expanduser().resolve()
    log_path = Path(args.log).expanduser() if args.log else run_dir / args.log_name
    frame_path = Path(args.frames).expanduser() if args.frames else run_dir / args.frame_csv
    renderer_path = Path(args.renderer).expanduser() if args.renderer else run_dir / args.renderer_csv
    for path, what in ((log_path, "log"), (frame_path, "frame CSV")):
        if not path.exists():
            raise BenchError(f"{what} does not exist: {path}")
    json_out = args.json_out if args.json_out is not None else run_dir / "benchmark.json"
    capture_meta = _existing_capture_meta(json_out)
    default_json = run_dir / "benchmark.json"
    if capture_meta is None and json_out.resolve() != default_json.resolve():
        # Re-parsing to a fresh file should still keep the capture metadata from the run folder's report.
        capture_meta = _existing_capture_meta(default_json)
    report = build_report(run_dir, log_path, frame_path, renderer_path, args.tag or run_dir.name,
                          args.start_marker, args.end_marker, capture_meta=capture_meta,
                          wall_start=args.wall_start, wall_end=args.wall_end)
    json_path, md_path = write_report(report, run_dir, args.json_out, args.md_out)
    print(render_markdown(report))
    print(f"wrote {json_path}")
    print(f"wrote {md_path}")
    return 0


# --------------------------------------------------------------------------- regression compare

# metric: dotted path into a report; better: which direction is an improvement; pct + abs: tolerance.
COMPARE_METRICS = [
    {"key": "frame.mean_fps", "label": "Mean FPS", "unit": "fps", "better": "higher", "pct": 5.0, "abs": 0.5},
    {"key": "frame.fps_1pct_low", "label": "1% low FPS", "unit": "fps", "better": "higher", "pct": 8.0, "abs": 0.5},
    {"key": "frame.fps_0_1pct_low", "label": "0.1% low FPS", "unit": "fps", "better": "higher", "pct": 10.0, "abs": 0.5},
    {"key": "frame.frame_ms.p99", "label": "P99 frame time", "unit": "ms", "better": "lower", "pct": 10.0, "abs": 0.5},
    {"key": "frame.frame_ms.p50", "label": "P50 frame time", "unit": "ms", "better": "lower", "pct": 5.0, "abs": 0.25},
    {"key": "cpu.render_thread.work_p99_ms", "label": "Render thread work P99", "unit": "ms", "better": "lower", "pct": 10.0, "abs": 0.25},
    {"key": "cpu.renderer.render_cpu_ms_per_frame", "label": "Render CPU per frame", "unit": "ms", "better": "lower", "pct": 10.0, "abs": 0.25},
    {"key": "cpu.renderer.replay_ms_per_frame", "label": "Replay per frame", "unit": "ms", "better": "lower", "pct": 10.0, "abs": 0.25},
    {"key": "cpu.nvn_replay.replay_ms", "label": "nvn.rstats replay", "unit": "ms", "better": "lower", "pct": 10.0, "abs": 0.25},
    {"key": "gpu.avg_ms", "label": "GPU ms/frame", "unit": "ms", "better": "lower", "pct": 10.0, "abs": 0.25},
    {"key": "vram.total_mb_peak", "label": "VRAM total peak", "unit": "MB", "better": "lower", "pct": 10.0, "abs": 16.0},
    {"key": "vram.peak_mb", "label": "VRAM GPU peak", "unit": "MB", "better": "lower", "pct": 10.0, "abs": 16.0},
    {"key": "pipeline_cache.hit_rate", "label": "Pipeline cache hit rate", "unit": "", "better": "higher", "pct": 3.0, "abs": 0.02},
]


def _metric_value(report, path):
    cur = report
    for part in path.split("."):
        if not isinstance(cur, dict) or part not in cur:
            return None
        cur = cur[part]
    if isinstance(cur, bool) or not isinstance(cur, (int, float)):
        return None
    value = float(cur)
    if not math.isfinite(value):   # NaN or infinity is not a measurement: treat as missing
        return None
    return value


def _tolerance_spec(spec, tolerances):
    """Return (pct, abs_floor) for one metric after applying a tolerance override mapping."""
    pct, floor = float(spec["pct"]), float(spec["abs"])
    if not isinstance(tolerances, dict):
        raise BenchError("tolerances must be a JSON object mapping metric keys to {pct, abs} or 'default'")
    for layer_name, layer in (("default", tolerances.get("default")), (spec["key"], tolerances.get(spec["key"]))):
        if layer is None:
            continue
        if not isinstance(layer, dict):
            raise BenchError(f"tolerance for {layer_name} must be an object with optional pct and abs")
        pct = float(layer.get("pct", pct))
        floor = float(layer.get("abs", floor))
    if pct < 0 or floor < 0:
        raise BenchError(f"tolerance for {spec['key']} must not be negative")
    return pct, floor


def compare_reports(baseline, candidate, tolerances=None):
    """Compare two scene_bench report dictionaries with noise tolerances.

    Per metric the allowed change is |baseline| * pct / 100 + abs. A worse change beyond that is a
    regression; a better change beyond it is an improvement; anything inside it is unchanged. Metrics
    missing in either report are listed as missing and do not fail the comparison.
    """
    if not isinstance(baseline, dict) or not isinstance(candidate, dict):
        raise BenchError("compare needs two report JSON objects")
    rows = []
    regressions, improvements = [], []
    for spec in COMPARE_METRICS:
        pct, floor = _tolerance_spec(spec, tolerances or {})
        b = _metric_value(baseline, spec["key"])
        c = _metric_value(candidate, spec["key"])
        row = {
            "key": spec["key"], "label": spec["label"], "unit": spec["unit"], "better": spec["better"],
            "baseline": b, "candidate": c, "delta": None, "delta_pct": None,
            "tolerance": None, "tolerance_pct": pct, "tolerance_abs": floor, "status": "missing",
        }
        if b is None or c is None:
            rows.append(row)
            continue
        delta = c - b
        tolerance = abs(b) * pct / 100.0 + floor
        worse = delta < 0.0 if spec["better"] == "higher" else delta > 0.0
        if abs(delta) <= tolerance:
            status = "unchanged"
        elif worse:
            status = "regressed"
            regressions.append(spec["key"])
        else:
            status = "improved"
            improvements.append(spec["key"])
        row.update({
            "delta": _round(delta),
            "delta_pct": _round(delta / abs(b) * 100.0) if b != 0 else None,
            "tolerance": _round(tolerance),
            "status": status,
        })
        rows.append(row)
    compared = [r for r in rows if r["status"] != "missing"]
    if not compared:
        verdict = "no-data"
    elif regressions:
        verdict = "regression"
    elif improvements:
        verdict = "improvement"
    else:
        verdict = "unchanged"
    return {
        "schema": 1,
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "baseline_tag": baseline.get("tag"),
        "candidate_tag": candidate.get("tag"),
        "verdict": verdict,
        "regressions": regressions,
        "improvements": improvements,
        "metrics": rows,
    }


def render_compare_markdown(result):
    base_tag = result.get("baseline_tag") or "baseline"
    cand_tag = result.get("candidate_tag") or "candidate"
    lines = [
        f"# Scene benchmark comparison: {base_tag} -> {cand_tag}",
        "",
        f"- Verdict: **{result['verdict']}** ({len(result['regressions'])} regressed, "
        f"{len(result['improvements'])} improved)",
        f"- Generated: {result.get('generated_at', '')}",
        "",
        "| Metric | Baseline | Candidate | Change | Tolerance | Status |",
        "|---|---:|---:|---:|---:|---|",
    ]
    for r in result["metrics"]:
        unit = f" {r['unit']}" if r["unit"] else ""
        if r["status"] == "missing":
            lines.append(f"| {r['label']} | {_fmt(r['baseline'], 2)} | {_fmt(r['candidate'], 2)} | n/a | n/a | missing |")
            continue
        change = f"{r['delta']:+.2f}{unit}"
        if r["delta_pct"] is not None:
            change += f" ({r['delta_pct']:+.1f}%)"
        lines.append(
            f"| {r['label']} | {_fmt(r['baseline'], 2)}{unit} | {_fmt(r['candidate'], 2)}{unit} | {change} | "
            f"±{r['tolerance']:.2f}{unit} | {r['status']} |"
        )
    if result["regressions"]:
        lines += ["", "Regressed metrics: " + ", ".join(f"`{k}`" for k in result["regressions"])]
    if result["improvements"]:
        lines += ["", "Improved metrics: " + ", ".join(f"`{k}`" for k in result["improvements"])]
    lines += [
        "",
        "Tolerance is the allowed change without a verdict: baseline magnitude x percent + absolute floor. "
        "A status of unchanged means the change is within run-to-run noise for that metric, not that the runs are identical.",
    ]
    return "\n".join(lines)


def _load_report(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except OSError as e:
        raise BenchError(f"cannot read report {path}: {e}") from e
    except json.JSONDecodeError as e:
        raise BenchError(f"report {path} is not valid JSON: {e}") from e


def compare_cmd(args):
    baseline = _load_report(Path(args.baseline).expanduser())
    candidate = _load_report(Path(args.candidate).expanduser())
    tolerances = {}
    if args.tolerances:
        tolerances = _load_report(Path(args.tolerances).expanduser())
        if not isinstance(tolerances, dict):
            raise BenchError("--tolerances must contain a JSON object")
    result = compare_reports(baseline, candidate, tolerances)
    text = render_compare_markdown(result)
    print(text)
    if args.json_out:
        out = Path(args.json_out).expanduser()
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        print(f"wrote {out}")
    if args.md_out:
        out = Path(args.md_out).expanduser()
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text + "\n", encoding="utf-8")
        print(f"wrote {out}")
    if result["verdict"] == "regression":
        print(f"regression: {len(result['regressions'])} metric(s) worse than tolerance", file=sys.stderr)
        return 0 if args.no_fail else 1
    return 0


# --------------------------------------------------------------------------- CLI

def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)

    def common(p):
        p.add_argument("--run-dir", required=True, help="prepared run folder holding emblemweave.ini/controls.ini and caches")
        p.add_argument("--log-name", default=DEFAULT_LOG_NAME)
        p.add_argument("--frame-csv", default="frames.csv")
        p.add_argument("--renderer-csv", default="renderer.csv")
        p.add_argument("--start-marker", default=DEFAULT_START_MARKER)
        p.add_argument("--end-marker", default=DEFAULT_END_MARKER)
        p.add_argument("--wall-start", type=float, default=None,
                       help="fixed window start in log seconds; replaces route markers (for platforms without scripted test tooling)")
        p.add_argument("--wall-end", type=float, default=None,
                       help="fixed window end in log seconds; must be used with --wall-start")
        p.add_argument("--tag", default="")
        p.add_argument("--json-out", type=Path, default=None)
        p.add_argument("--md-out", type=Path, default=None)

    cap = sub.add_parser("capture", help="run the game with benchmark instrumentation, then report")
    common(cap)
    cap.add_argument("--exe", required=True)
    cap.add_argument("--script", default="", help="fixed nxs route with BENCH start/end @log markers (omit in --wall-start/--wall-end mode)")
    cap.add_argument("--max-seconds", type=int, default=180, help="process wall limit; the route normally exits first")
    cap.add_argument("--timeout-pad", type=int, default=30)
    cap.add_argument("--fps-cap", type=int, default=None, help="patch controls.ini fps_cap (0 = uncapped)")
    cap.add_argument("--vsync", action="store_const", const=1, default=None, help="patch controls.ini vsync = 1")
    cap.add_argument("--size", default="", help="patch controls.ini width/height, e.g. 1920x1080")
    cap.add_argument("--base-controls", default="", help="copy this controls.ini into the run folder before patching")
    cap.add_argument("--replay-stats", type=int, default=60)
    cap.add_argument("--gpu-stats", type=int, default=60)
    cap.add_argument("--frame-source", default="tick")
    cap.add_argument("--regions", default="")
    cap.add_argument("--romfs", default="")
    cap.add_argument("--save-dir", default="")
    cap.add_argument("--bc7-cache", default="")
    cap.add_argument("--pipeline-cache", default="")
    cap.add_argument("--link", default="rtld", help="boot linker argument; empty string to omit")
    cap.add_argument("--arg", action="append", default=[], help="extra executable argument")
    cap.add_argument("--env", action="append", default=[], help="extra environment KEY=VALUE")
    cap.set_defaults(func=capture)

    rep = sub.add_parser("report", help="re-parse an existing capture without running the game")
    common(rep)
    rep.add_argument("--log", default="")
    rep.add_argument("--frames", default="")
    rep.add_argument("--renderer", default="")
    rep.set_defaults(func=report_cmd)

    cmp_p = sub.add_parser("compare", help="compare a candidate report with a baseline and flag regressions beyond tolerance")
    cmp_p.add_argument("--baseline", required=True, help="baseline report JSON (from capture or report)")
    cmp_p.add_argument("--candidate", required=True, help="candidate report JSON")
    cmp_p.add_argument("--tolerances", default="", help="JSON file overriding tolerance: {\"default\": {pct, abs}, \"metric.key\": {pct, abs}}")
    cmp_p.add_argument("--json-out", type=Path, default=None)
    cmp_p.add_argument("--md-out", type=Path, default=None)
    cmp_p.add_argument("--no-fail", action="store_true", help="exit 0 even when a regression is found")
    cmp_p.set_defaults(func=compare_cmd)

    args = ap.parse_args(argv)
    try:
        return args.func(args)
    except BenchError as e:
        print(f"scene_bench: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
