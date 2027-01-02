#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Long-session WeaveCore soak harness.

The real run drives the existing gameplay suite for a chosen duration with repeated
scene transitions and the audio batch loads those transitions trigger. The runtime
`[diag] soak_csv` sampler (enabled through NXRT_DIAG_SOAK_CSV) writes the JSONL
file with process memory, frame times and every registered gauge, including
`nvn.resid.*`, `nvn.texprep.*`, `audio.*` and `nvn.shaders.cache_incomplete`.

Use --synthetic-smoke to test the harness and its analysis without a game or GPU.
The synthetic mode writes the same JSONL shape as the runtime sampler.
"""
from __future__ import annotations

import argparse
import json
import math
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_CASE = HERE / "cases" / "soak_15cycles.json"
DEFAULT_SUITE = HERE / "gameplay_suite.py"


def _mean(values):
    return sum(values) / len(values) if values else 0.0


def _slope_per_hour(samples):
    """Least-squares slope of bytes (or any value) per hour against t in seconds."""
    if len(samples) < 3:
        return 0.0
    n = len(samples)
    mt = _mean([s[0] for s in samples])
    mv = _mean([s[1] for s in samples])
    den = sum((t - mt) ** 2 for t, _ in samples)
    if den <= 0:
        return 0.0
    num = sum((t - mt) * (v - mv) for t, v in samples)
    return (num / den) * 3600.0


def _first_last_halves(values):
    if len(values) < 4:
        return _mean(values), _mean(values)
    mid = len(values) // 2
    return _mean(values[:mid]), _mean(values[mid:])


def analyze(path: Path, max_growth_mb: float = 256.0, max_slope_mb_h: float = 32.0) -> dict:
    rows = []
    bad_lines = 0
    with open(path, "r", encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                rows.append(json.loads(line))
            except json.JSONDecodeError:
                bad_lines += 1
    if not rows:
        return {"ok": False, "reason": "soak file has no valid JSON lines", "lines": 0, "bad_lines": bad_lines}

    times = []
    ws_mb = []
    vram_pct = []
    demotions = []
    warnings = []
    prep_calls = []
    prep_repeats = []
    bc5 = []
    shader_missing = []
    scenes = set()
    for r in rows:
        t = r.get("t", r.get("t_ms", 0))
        if "t_ms" in r and "t" not in r:
            t = t / 1000.0
        times.append(float(t))
        if "ws" in r:
            ws_mb.append(float(r["ws"]) / (1024.0 * 1024.0))
        elif "rss_bytes" in r:
            ws_mb.append(float(r["rss_bytes"]) / (1024.0 * 1024.0))
        if "vram_percent" in r:
            vram_pct.append(float(r["vram_percent"]))
        elif "vma.pressure_percent" in r:
            vram_pct.append(float(r["vma.pressure_percent"]))
        if "nvn.resid.demotions" in r:
            demotions.append(float(r["nvn.resid.demotions"]))
        if "nvn.resid.telemetry_warnings" in r:
            warnings.append(float(r["nvn.resid.telemetry_warnings"]))
        if "nvn.texprep.calls" in r:
            prep_calls.append(float(r["nvn.texprep.calls"]))
        if "nvn.texprep.unchanged_repeats" in r:
            prep_repeats.append(float(r["nvn.texprep.unchanged_repeats"]))
        if "nvn.texprep.bc5_fallbacks" in r:
            bc5.append(float(r["nvn.texprep.bc5_fallbacks"]))
        if "nvn.shaders.cache_incomplete" in r:
            shader_missing.append(float(r["nvn.shaders.cache_incomplete"]))
        if isinstance(r.get("scene"), str):
            scenes.add(r["scene"])

    pairs = list(zip(times, ws_mb)) if ws_mb else []
    slope_mb_h = _slope_per_hour(pairs) / (1024.0 * 1024.0)
    first_mb = ws_mb[0] if ws_mb else 0.0
    last_mb = ws_mb[-1] if ws_mb else 0.0
    peak_mb = max(ws_mb) if ws_mb else 0.0
    growth_mb = last_mb - first_mb
    first_half, last_half = _first_last_halves(ws_mb)
    demotion_growth = (demotions[-1] - demotions[0]) if len(demotions) >= 2 else 0.0
    prep_growth = (prep_calls[-1] - prep_calls[0]) if len(prep_calls) >= 2 else 0.0
    repeat_growth = (prep_repeats[-1] - prep_repeats[0]) if len(prep_repeats) >= 2 else 0.0
    flat = abs(growth_mb) <= max_growth_mb and abs(slope_mb_h) <= max_slope_mb_h
    result = {
        "ok": bool(ws_mb) and flat,
        "lines": len(rows),
        "bad_lines": bad_lines,
        "duration_s": (times[-1] - times[0]) if len(times) >= 2 else 0.0,
        "rss_first_mb": round(first_mb, 2),
        "rss_last_mb": round(last_mb, 2),
        "rss_peak_mb": round(peak_mb, 2),
        "rss_growth_mb": round(growth_mb, 2),
        "rss_first_half_mean_mb": round(first_half, 2),
        "rss_last_half_mean_mb": round(last_half, 2),
        "rss_slope_mb_per_hour": round(slope_mb_h, 3),
        "vram_percent_mean": round(_mean(vram_pct), 2) if vram_pct else None,
        "vram_percent_max": round(max(vram_pct), 2) if vram_pct else None,
        "demotion_total": round(demotion_growth, 2),
        "residency_warnings": round(warnings[-1], 2) if warnings else 0,
        "texprep_calls": round(prep_growth, 2),
        "texprep_unchanged_repeats": round(repeat_growth, 2),
        "texprep_bc5_fallbacks": round(bc5[-1], 2) if bc5 else 0,
        "shader_cache_incomplete": round(shader_missing[-1], 2) if shader_missing else 0,
        "scenes_seen": sorted(scenes)[:64],
        "flat": flat,
        "criteria": {
            "max_growth_mb": max_growth_mb,
            "max_slope_mb_per_hour": max_slope_mb_h,
            "rule": "flat when total RSS growth and slope stay inside both limits",
        },
    }
    if not flat:
        result["reason"] = "RSS curve is not flat inside the configured limits"
    return result


def build_long_case(template: Path, cycles: int, out_path: Path) -> dict:
    """Repeats the soak cycle of a case in one process, keeping its title/load steps once."""
    cases = json.loads(template.read_text(encoding="utf-8"))
    if not cases:
        raise SystemExit("case template is empty")
    case = dict(cases[0])
    steps = list(case["steps"])
    start = next((i for i, s in enumerate(steps) if s.get("mark") == "soak_start"), None)
    close = next((i for i in range(len(steps) - 1, -1, -1) if "close" in steps[i]), None)
    if start is None or close is None or close <= start:
        raise SystemExit("case template needs a soak_start mark and a later close step")
    prefix = steps[: start + 1]
    cycle = steps[start + 1 : close]
    suffix = steps[close:]
    if cycles < 1:
        cycles = 1
    extended = list(prefix)
    for c in range(cycles):
        block = []
        for s in cycle:
            item = dict(s)
            if "mark" in item:
                item["mark"] = f"{item['mark']}_cycle{c + 1}"
            block.append(item)
        block.insert(0, {"mark": f"audio_batch_load_{c + 1}"})
        block.append({"mark": f"scene_transition_{c + 1}"})
        extended.extend(block)
    extended.extend(suffix)
    case["id"] = f"SOAK_LONG_{cycles}cycles"
    case["steps"] = extended
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps([case], indent=1), encoding="utf-8")
    return {"cycles": cycles, "steps": len(extended), "template": str(template)}


def run_real(args) -> int:
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    case_path = out / "soak_case.json"
    # One 15-cycle template pass is about 35 s per cycle; target the requested duration.
    cycles = args.cycles or max(1, math.ceil(args.duration_s / 35.0 / 15.0))
    meta = build_long_case(Path(args.cases), cycles, case_path)
    runtime_jsonl = out / "runtime_soak.jsonl"
    suite_out = out / "suite"
    env = os.environ.copy()
    env["NXRT_DIAG_SOAK_CSV"] = str(runtime_jsonl)
    env["NXRT_DIAG_SOAK_INTERVAL_S"] = str(max(0.5, args.interval_s))
    cmd = [
        sys.executable,
        str(Path(args.gameplay_suite)),
        "--cases", str(case_path),
        "--install", args.install,
        "--saves", args.saves,
        "--out", str(suite_out),
    ]
    meta.update({
        "mode": "real",
        "install": args.install,
        "duration_target_s": args.duration_s,
        "soak_interval_s": args.interval_s,
        "runtime_jsonl": str(runtime_jsonl),
        "events": {"scene_transitions": cycles, "audio_batch_loads": cycles},
        "started_unix": time.time(),
    })
    (out / "soak_meta.json").write_text(json.dumps(meta, indent=1), encoding="utf-8")
    print(f"soak: {cycles} cycles, runtime sampler -> {runtime_jsonl}", flush=True)
    started = time.time()
    proc = subprocess.run(cmd, env=env)
    meta["suite_exit"] = proc.returncode
    meta["elapsed_s"] = time.time() - started
    analysis = analyze(runtime_jsonl, args.max_growth_mb, args.max_slope_mb_h) if runtime_jsonl.exists() else {
        "ok": False, "reason": "runtime soak file was not written"
    }
    meta["analysis"] = analysis
    (out / "soak_analysis.json").write_text(json.dumps(analysis, indent=1), encoding="utf-8")
    (out / "soak_meta.json").write_text(json.dumps(meta, indent=1), encoding="utf-8")
    print(json.dumps(analysis, indent=1), flush=True)
    return 0 if proc.returncode == 0 and analysis.get("ok") else 1


def synthetic_smoke(args) -> int:
    """Synthetic smoke: flat RSS, bounded caches, scene transitions and audio batch loads."""
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    jsonl = out / "synthetic_soak.jsonl"
    scenes = ["hub", "menu", "battle_transition", "map", "cinematic"]
    rows = int(args.duration_s / max(0.5, args.interval_s))
    rows = max(rows, 30)
    with open(jsonl, "w", encoding="utf-8") as fh:
        for i in range(rows):
            t = i * args.interval_s
            scene = scenes[(i // 4) % len(scenes)]
            # Flat working set with small jitter; bounded caches and periodic audio batches.
            ws_mb = 4200.0 + 6.0 * math.sin(i / 7.0)
            rec = {
                "t": round(t, 1),
                "frame": i * 600,
                "ws": int(ws_mb * 1024 * 1024),
                "private": int((ws_mb + 900.0) * 1024 * 1024),
                "handles": 1200 + (i % 5),
                "threads": 84,
                "nvn.resid.demotions": max(0, (i - 20) // 30),
                "nvn.resid.telemetry_warnings": 0,
                "nvn.texprep.calls": i * 12,
                "nvn.texprep.unchanged_repeats": (i // 5) * 3,
                "nvn.texprep.bc5_fallbacks": i // 8,
                "nvn.shaders.cache_incomplete": 0,
                "vma.pressure_percent": 58 + (i % 6),
                "audio.underruns": 0,
                "scene": scene,
                "audio_batches_loaded": 1 + i // 4,
            }
            fh.write(json.dumps(rec) + "\n")
    analysis = analyze(jsonl, args.max_growth_mb, args.max_slope_mb_h)
    (out / "synthetic_analysis.json").write_text(json.dumps(analysis, indent=1), encoding="utf-8")
    print(json.dumps(analysis, indent=1), flush=True)
    return 0 if analysis.get("ok") else 1


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--duration-s", type=float, default=7200.0)
    ap.add_argument("--interval-s", type=float, default=10.0)
    ap.add_argument("--cycles", type=int, default=0, help="override generated long-case cycles")
    ap.add_argument("--cases", default=str(DEFAULT_CASE))
    ap.add_argument("--gameplay-suite", default=str(DEFAULT_SUITE))
    ap.add_argument("--install", default=r"D:\EmblemWeave-dev\install")
    ap.add_argument("--saves", default=r"D:\EmblemWeave-dev\tmp\qa\saves")
    ap.add_argument("--max-growth-mb", type=float, default=256.0)
    ap.add_argument("--max-slope-mb-h", type=float, default=32.0)
    ap.add_argument("--synthetic-smoke", action="store_true")
    args = ap.parse_args()
    if args.synthetic_smoke:
        return synthetic_smoke(args)
    return run_real(args)


if __name__ == "__main__":
    sys.exit(main())
