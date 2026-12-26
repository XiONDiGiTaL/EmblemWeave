#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Turn a gameplay run's fefw.log (and its driver artifacts) into measurements.

    python tools/qa/analyze_gameplay_log.py RUN.log [--meta RUN.json] [--gpu RUN_gpu.csv]
                                         [--procs RUN_procs.csv] [--json OUT.json]

The play window runs from the first ``nvn.census: loaded N:`` line (the map
finished loading) to the ``close`` mark in the meta file (or the last log
line).  ``--from-mark NAME`` / ``--to-mark NAME`` pick other window marks that
the case recorded.
"""

from __future__ import annotations

import argparse
import json
import re
import statistics as st
import sys
from pathlib import Path

RE_LINE = re.compile(r"^\[\s*([0-9.]+)\s+(\w)\s+t(\d+) (\S+)\] (.*)$")
RE_FPS = re.compile(r"^gfx: fps ([0-9.]+), present pass GPU ([0-9.]+) ms avg")
RE_WIN = re.compile(r"^hitch: (\d+) frames in ([0-9.]+) s: mean ([0-9.]+) fps, 1% low ([0-9.]+) fps, worst ([0-9.]+) ms, (\d+) over")
RE_FRAME = re.compile(r"^hitch: frame (\d+) took ([0-9.]+) ms \(t=([0-9.]+) s\); during it: (.*)")
RE_FOOT = re.compile(r"memory: footprint ([0-9.]+) GB \(peak ([0-9.]+) GB")
RE_SYS = re.compile(r"memory: system: RAM ([0-9.]+) GB free of ([0-9.]+) GB, commit ([0-9.]+) GB free of ([0-9.]+) GB(?:; video memory: ([0-9.]+) GB in use of a ([0-9.]+) GB budget.*driver allocations ([0-9.]+) GB)?")
RE_AUDIO = re.compile(r"audio: sink xaudio2: queue avg ([0-9.]+) ms \(([0-9.]+)\.\.([0-9.]+) ms\), underruns \+(\d+) \((\d+)\), dropped \+(\d+), written (\d+) frames/s")
RE_CPU = re.compile(r"budget: cpu % of one core over ([0-9.]+) s: process (\d+), machine busy (\d+)% of (\d+) processors \| (.*)$")
RE_CENSUS_LOADED = re.compile(r"^nvn\.census: loaded (\d+): game pools: all (\d+) / (\d+) MiB \(([+-]\d+) / ([+-]\d+)\).*")
RE_CENSUS_VID = re.compile(r"^nvn\.census: loaded (\d+): video memory: images (\d+) / (\d+) MiB, buffers (\d+) / (\d+) MiB")
RE_LOAD_END = re.compile(r"^nvn\.replay: loading end \(present (\d+), (\d+) draws\)")
RE_LOAD_START = re.compile(r"^nvn\.replay: loading start \(present (\d+), (\d+) draws\)")


def pct(rows, key, p):
    xs = sorted(r[key] for r in rows)
    if not xs:
        return None
    k = min(len(xs) - 1, max(0, int(round((p / 100.0) * (len(xs) - 1)))))
    return xs[k]


def analyze(log_path: Path, meta: dict | None, gpu_csv: Path | None, procs_csv: Path | None, frm: str, to: str) -> dict:
    fps, wins, frames, foot, sysm, audio, cpu, cen, cen_vid, loads = [], [], [], [], [], [], [], [], [], []
    errors, events, guest_threads = [], [], set()
    severity = {}
    last_t = 0.0
    for line in open(log_path, encoding="utf-8", errors="replace"):
        m = RE_LINE.match(line.rstrip("\n"))
        if not m:
            if "error" in line.lower() or "crash" in line.lower():
                errors.append(line.strip()[:200])
            continue
        t, sev, msg = float(m.group(1)), m.group(2), m.group(5)
        last_t = t
        severity[sev] = severity.get(sev, 0) + 1
        if sev == "E":
            errors.append(f"{t:.2f} {msg[:200]}")
        mm = RE_FPS.match(msg)
        if mm:
            fps.append({"t": t, "fps": float(mm.group(1)), "gpu_ms": float(mm.group(2))})
            continue
        mm = RE_WIN.match(msg)
        if mm:
            wins.append({"t": t, "frames": int(mm.group(1)), "span": float(mm.group(2)), "mean": float(mm.group(3)), "low1": float(mm.group(4)), "worst": float(mm.group(5)), "over": int(mm.group(6))})
            continue
        mm = RE_FRAME.match(msg)
        if mm:
            during = mm.group(4)
            fields = re.findall(r"([a-z_]+) ([+-]?\d+(?:\.\d+)?)", during)
            top = sorted(((k, float(v)) for k, v in fields if abs(float(v)) > 0), key=lambda kv: -abs(kv[1]))[:6]
            rep = re.search(r"render thread ms: idle ([0-9.]+), replay ([0-9.]+)", msg)
            frames.append({"t": t, "ms": float(mm.group(2)), "cause": ", ".join(f"{k} {v:+g}" for k, v in top), "replay_ms": float(rep.group(2)) if rep else None})
            continue
        mm = RE_FOOT.search(msg)
        if mm:
            foot.append({"t": t, "gb": float(mm.group(1)), "peak": float(mm.group(2))})
            continue
        mm = RE_SYS.search(msg)
        if mm:
            sysm.append({"t": t, "ram_free": float(mm.group(1)), "ram_total": float(mm.group(2)), "commit_free": float(mm.group(3)),
                         "vram": float(mm.group(5)) if mm.group(5) else None, "vram_budget": float(mm.group(6)) if mm.group(6) else None,
                         "driver_alloc": float(mm.group(7)) if mm.group(7) else None})
            continue
        mm = RE_AUDIO.search(msg)
        if mm:
            audio.append({"t": t, "qavg": float(mm.group(1)), "qmin": float(mm.group(2)), "qmax": float(mm.group(3)),
                          "underruns": int(mm.group(4)), "dropped": int(mm.group(6)), "written": int(mm.group(7))})
            continue
        mm = RE_CPU.search(msg)
        if mm:
            rest = mm.group(5)
            rm = re.search(r"nvn-render (\d+)", rest)
            gm = re.search(r"main (\d+)", rest)
            cpu.append({"t": t, "span": float(mm.group(1)), "process": int(mm.group(2)), "machine": int(mm.group(3)),
                        "cpus": int(mm.group(4)), "render": int(rm.group(1)) if rm else 0, "main": int(gm.group(1)) if gm else 0})
            continue
        mm = RE_CENSUS_LOADED.match(msg)
        if mm:
            cen.append({"n": int(mm.group(1)), "t": t, "pools": int(mm.group(2)), "pools_peak": int(mm.group(3)), "d_pools": int(mm.group(4)), "d_peak": int(mm.group(5))})
            continue
        mm = RE_CENSUS_VID.match(msg)
        if mm:
            cen_vid.append({"n": int(mm.group(1)), "t": t, "images": int(mm.group(2)), "images_peak": int(mm.group(3))})
            continue
        mm = RE_LOAD_END.match(msg)
        if mm:
            loads.append({"t": t, "kind": "end", "draws": int(mm.group(2))})
            continue
        mm = RE_LOAD_START.match(msg)
        if mm:
            loads.append({"t": t, "kind": "start", "draws": int(mm.group(2))})
            continue
        if msg.startswith("threads: guest-"):
            guest_threads.add(msg.split(" is ", 1)[0])
        if any(k in msg for k in ("fs: save data opened", "fs: save data", "platform: the window was closed", "play: ending the process", "nxmod_shutdown", "mods: TrinityCore/Trinity.dll: stopped", "units: unit list walk", "units: heap scan: looking", "movie: ", "Save", "save ")):
            events.append((t, msg[:140]))

    # Marks recorded by the driver are wall-clock seconds since launch t0; the log clock starts at process start.
    marks = {}
    if meta and meta.get("result", {}).get("marks"):
        marks = {k: float(v) for k, v in meta["result"]["marks"].items()}

    def log_time_of(mark: str):
        return marks.get(mark)

    t_loaded = cen[0]["t"] if cen else None
    opens = [t for t, msg in events if "fs: save data opened" in msg]
    # The load's own save read is the last one before the map census (the title also reads save data at boot).
    t_open = None
    if t_loaded is not None:
        earlier = [t for t in opens if t < t_loaded - 0.3]
        t_open = earlier[-1] if earlier else None
    elif opens:
        t_open = opens[-1]
    a = log_time_of(frm) if frm and frm != "auto" else t_loaded
    b = log_time_of(to) if to and to != "auto" else marks.get("close", last_t)
    if a is None:
        a = 0.0
    if b is None or b < a:
        b = last_t

    def win(rows):
        return [r for r in rows if a <= r["t"] <= b]

    wfps, wwins, wframes, wfoot, wsys, waudio, wcpu = (win(fps), win(wins), win(frames), win(foot), win(sysm), win(audio), win(cpu))
    # Short windows (under 30 s) can hold no 30-s memory line: fall back to the whole log for memory.
    if not wfoot:
        wfoot = foot[-6:]
    if not wsys:
        wsys = [s for s in sysm if s["t"] >= a - 15][:6] or sysm[-3:]
    load_frames = [f for f in frames if t_open is not None and t_open <= f["t"] <= (t_loaded or (t_open + 15))]
    res = {
        "log": str(log_path),
        "duration_s": round(last_t, 1),
        "t_save_open": t_open,
        "t_loaded": t_loaded,
        "load_s": round(t_loaded - t_open, 2) if (t_open is not None and t_loaded is not None) else None,
        "window": [round(a, 1), round(b, 1)],
        "load": {
            "loading_ends": sum(1 for l in loads if l["kind"] == "end"),
            "max_draws": max((l["draws"] for l in loads if l["kind"] == "end"), default=0),
            "hitch_frames": len(load_frames),
            "max_hitch_ms": max((f["ms"] for f in load_frames), default=0.0),
            "max_hitch_t": max(load_frames, key=lambda f: f["ms"])["t"] if load_frames else None,
        },
        "play": {
            "from": round(a, 1), "to": round(b, 1),
            "fps_lines": len(wfps),
            "fps_min": min((r["fps"] for r in wfps), default=None),
            "fps_median": st.median([r["fps"] for r in wfps]) if wfps else None,
            "fps_at60": sum(1 for r in wfps if 59.5 <= r["fps"] <= 60.5),
            "windows": len(wwins),
            "win_mean_min": min((r["mean"] for r in wwins), default=None),
            "win_mean_median": st.median([r["mean"] for r in wwins]) if wwins else None,
            "win_low1_min": min((r["low1"] for r in wwins), default=None),
            "win_low1_median": st.median([r["low1"] for r in wwins]) if wwins else None,
            "win_worst_max": max((r["worst"] for r in wwins), default=None),
            "win_worst_median": st.median([r["worst"] for r in wwins]) if wwins else None,
            "windows_below_59": sum(1 for r in wwins if r["mean"] < 59.0),
            "frames": sum(r["frames"] for r in wwins),
            "hitch_frame_lines": len(wframes),
            "spikes": [{"t": f["t"], "ms": f["ms"], "cause": f["cause"]} for f in sorted(wframes, key=lambda f: -f["ms"])[:12]],
        },
        "memory": {
            "footprint_first": wfoot[0]["gb"] if wfoot else None, "footprint_last": wfoot[-1]["gb"] if wfoot else None,
            "footprint_peak": max((r["peak"] for r in foot), default=None),
            "footprint_max": max((r["gb"] for r in wfoot), default=None),
            "ram_free_first": wsys[0]["ram_free"] if wsys else None, "ram_free_last": wsys[-1]["ram_free"] if wsys else None,
            "ram_free_min": min((r["ram_free"] for r in wsys), default=None),
            "vram_first": next((r["vram"] for r in wsys if r["vram"] is not None), None),
            "vram_last": next((r["vram"] for r in reversed(wsys) if r["vram"] is not None), None),
            "vram_max": max((r["vram"] for r in wsys if r["vram"] is not None), default=None),
            "vram_budget": wsys[-1]["vram_budget"] if wsys else None,
            "driver_alloc_last": wsys[-1]["driver_alloc"] if wsys else None,
            "samples": len(wfoot),
        },
        "census": {
            "loads": len(cen),
            "first_pools": cen[0]["pools"] if cen else None, "last_pools": cen[-1]["pools"] if cen else None,
            "first_images": cen_vid[0]["images"] if cen_vid else None, "last_images": cen_vid[-1]["images"] if cen_vid else None,
            "deltas_pools": [c["d_pools"] for c in cen], "deltas_images": [c["d_images"] if "d_images" in c else None for c in cen],
            "series": [{"n": c["n"], "t": c["t"], "pools_mib": c["pools"], "d_pools": c["d_pools"]} for c in cen],
        },
        "audio": {
            "lines": len(waudio),
            "queue_min": min((r["qavg"] for r in waudio), default=None), "queue_max": max((r["qavg"] for r in waudio), default=None),
            "underruns": audio[-1]["underruns"] if audio else None, "dropped": audio[-1]["dropped"] if audio else None,
            "written_min": min((r["written"] for r in waudio), default=None), "written_max": max((r["written"] for r in waudio), default=None),
            "gaps_over_15s": sum(1 for x, y in zip(waudio, waudio[1:]) if y["t"] - x["t"] > 15.0),
        },
        "cpu": {
            "samples": len(wcpu),
            "process_mean": round(st.mean([r["process"] for r in wcpu]), 1) if wcpu else None,
            "process_max": max((r["process"] for r in wcpu), default=None),
            "machine_mean": round(st.mean([r["machine"] for r in wcpu]), 1) if wcpu else None,
            "machine_max": max((r["machine"] for r in wcpu), default=None),
            "cpus": wcpu[-1]["cpus"] if wcpu else None,
            "render_mean": round(st.mean([r["render"] for r in wcpu]), 1) if wcpu else None,
            "main_mean": round(st.mean([r["main"] for r in wcpu]), 1) if wcpu else None,
        },
        "gpu": {
            "present_ms_mean": round(st.mean([r["gpu_ms"] for r in wfps]), 3) if wfps else None,
            "present_ms_max": max((r["gpu_ms"] for r in wfps), default=None),
        },
        "errors": {"count": len(errors), "severity": severity, "samples": errors[:6]},
        "shutdown": {
            "window_closed_line": any("the window was closed: ending the game" in msg for _, msg in events),
            "pass_line": any("ending the process (pass)" in msg for _, msg in events),
            "mods_stopped": any("stopped" in msg and "Trinity" in msg for _, msg in events),
        },
        "guest_threads_named": len(guest_threads),
        "events": {"units_walk": [f"{t:.2f} {msg}" for t, msg in events if "unit" in msg][:6],
                   "save_lines": [f"{t:.2f} {msg}" for t, msg in events if "save" in msg.lower()][:10]},
    }
    # VRAM delta across the run, from the census video memory lines.
    if len(cen_vid) >= 1:
        res["census"]["deltas_images"] = [c["images"] for c in cen_vid]
    if gpu_csv and gpu_csv.exists():
        vals = []
        for i, line in enumerate(gpu_csv.read_text(encoding="ascii", errors="replace").splitlines()):
            if i == 0 or "," not in line:
                continue
            try:
                t, v = line.split(",")[:2]
                if a - 1.0 <= float(t) <= b + 1.0:
                    vals.append(float(v))
            except ValueError:
                pass
        if vals:
            res["gpu"].update({"util_mean": round(st.mean(vals), 1), "util_max": max(vals), "util_p95": pct([{"v": v} for v in vals], "v", 95), "util_samples": len(vals)})
    if procs_csv and procs_csv.exists():
        rows = []
        for i, line in enumerate(procs_csv.read_text(encoding="ascii", errors="replace").splitlines()):
            if i == 0 or "," not in line:
                continue
            p = line.split(",")
            try:
                rows.append({"t": float(p[0]), "ws": float(p[1]), "priv": float(p[2]), "handles": int(p[3]), "threads": int(p[4])})
            except (ValueError, IndexError):
                pass
        wr = [r for r in rows if a <= r["t"] <= b + 5 and r["threads"] > 5]
        if wr:
            res["process"] = {
                "samples": len(wr),
                "ws_first": wr[0]["ws"], "ws_last": wr[-1]["ws"], "ws_max": max(r["ws"] for r in wr),
                "priv_first": wr[0]["priv"], "priv_last": wr[-1]["priv"], "priv_max": max(r["priv"] for r in wr),
                "handles_first": wr[0]["handles"], "handles_last": wr[-1]["handles"], "handles_max": max(r["handles"] for r in wr),
                "threads_first": wr[0]["threads"], "threads_last": wr[-1]["threads"], "threads_max": max(r["threads"] for r in wr),
            }
    return res


def fmt(v, nd=1, unit=""):
    if v is None:
        return "n/a"
    if isinstance(v, float):
        return f"{v:.{nd}f}{unit}"
    return f"{v}{unit}"


def report(r: dict) -> str:
    p, m, au, c, g, ld = r["play"], r["memory"], r["audio"], r["cpu"], r["gpu"], r["load"]
    out = []
    out.append(f"log {Path(r['log']).name}: {r['duration_s']} s; save opened t={fmt(r['t_save_open'], 2)} s, map loaded t={fmt(r['t_loaded'], 2)} s (load {fmt(r['load_s'], 2)} s)")
    out.append(f"  load: {ld['loading_ends']} loading-end line(s), up to {ld['max_draws']} draws; {ld['hitch_frames']} hitch frames, max {fmt(ld['max_hitch_ms'])} ms" + (f" at t={ld['max_hitch_t']:.2f} s" if ld['max_hitch_t'] else ""))
    out.append(f"  play window {p['from']}–{p['to']} s: {p['fps_lines']} fps lines ({p['fps_at60']} at 60.0, min {fmt(p['fps_min'])}); {p['windows']} 10-s windows ({p['windows_below_59']} below 59 fps), {p['frames']} frames")
    out.append(f"  window fps: mean min {fmt(p['win_mean_min'], 2)}, median {fmt(p['win_mean_median'], 2)}; 1% low min {fmt(p['win_low1_min'])}, median {fmt(p['win_low1_median'])}; worst frame median {fmt(p['win_worst_median'])} ms, max {fmt(p['win_worst_max'])} ms")
    if p["spikes"]:
        out.append("  spikes (>= the hitch threshold): " + "; ".join(f"t={s['t']:.2f} s {s['ms']:.1f} ms [{s['cause']}]" for s in p["spikes"][:6]))
    out.append(f"  memory: footprint {fmt(m['footprint_first'], 2)} → {fmt(m['footprint_last'], 2)} GB (max {fmt(m['footprint_max'], 2)}, peak {fmt(m['footprint_peak'], 2)}); RAM free {fmt(m['ram_free_first'], 1)} → {fmt(m['ram_free_last'], 1)} GB (min {fmt(m['ram_free_min'], 1)})")
    out.append(f"  video memory in use: {fmt(m['vram_first'], 2)} → {fmt(m['vram_last'], 2)} GB (max {fmt(m['vram_max'], 2)} of {fmt(m['vram_budget'], 1)} GB budget; driver allocations {fmt(m['driver_alloc_last'], 2)} GB)")
    if r.get("process"):
        q = r["process"]
        out.append(f"  process: working set {q['ws_first']} → {q['ws_last']} MB (max {q['ws_max']}), private {q['priv_first']} → {q['priv_last']} MB, handles {q['handles_first']} → {q['handles_last']} (max {q['handles_max']}), threads {q['threads_first']} → {q['threads_last']} (max {q['threads_max']})")
    ce = r["census"]
    out.append(f"  map loads (census): {ce['loads']}; guest pools {ce['first_pools']} → {ce['last_pools']} MiB; per-load delta {ce['deltas_pools']}; images {ce['first_images']} → {ce['last_images']} MiB")
    out.append(f"  audio: {au['lines']} sink lines, queue {fmt(au['queue_min'])}–{fmt(au['queue_max'])} ms, underruns {au['underruns']}, dropped {au['dropped']}, written {au['written_min']}–{au['written_max']} frames/s, gaps >15 s: {au['gaps_over_15s']}")
    out.append(f"  cpu: {c['samples']} samples; process {fmt(c['process_mean'])}% of one core (max {c['process_max']}%), machine busy {fmt(c['machine_mean'])}% (max {c['machine_max']}%) of {c['cpus']} cpus; render thread {fmt(c['render_mean'])}%, main {fmt(c['main_mean'])}%")
    out.append(f"  gpu: present pass {fmt(g['present_ms_mean'], 3)} ms mean (max {fmt(g['present_ms_max'], 3)}); 3D engine utilization {fmt(g.get('util_mean', 0), 1)}% mean, {fmt(g.get('util_max', 0), 1)}% max, p95 {fmt(g.get('util_p95', 0), 1)}% ({g.get('util_samples', 0)} samples)")
    sd = r["shutdown"]
    out.append(f"  errors: {r['errors']['count']} (severity counts {r['errors']['severity']}); clean shutdown: window {sd['window_closed_line']}, pass {sd['pass_line']}, mods stopped {sd['mods_stopped']}")
    for e in r["errors"]["samples"]:
        out.append("    E: " + e)
    return "\n".join(out)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("log")
    ap.add_argument("--meta", default=None)
    ap.add_argument("--gpu", default=None)
    ap.add_argument("--procs", default=None)
    ap.add_argument("--from-mark", dest="frm", default="auto")
    ap.add_argument("--to-mark", dest="to", default="auto")
    ap.add_argument("--json", default=None)
    ap.add_argument("--brief", action="store_true")
    args = ap.parse_args()
    meta = json.loads(Path(args.meta).read_text(encoding="utf-8")) if args.meta and Path(args.meta).exists() else None
    r = analyze(Path(args.log), meta, Path(args.gpu) if args.gpu else None, Path(args.procs) if args.procs else None, args.frm, args.to)
    print(report(r))
    if args.json:
        Path(args.json).write_text(json.dumps(r, indent=1), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
