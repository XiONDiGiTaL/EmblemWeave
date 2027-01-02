#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Summarise a folded sampling-profiler output (`NXRT_PROF_SAMPLE_OUT`).

    python -I tools/perf/prof_report.py prof_samples.folded
    python -I tools/perf/prof_report.py prof_samples.folded --label BENCH --top 15 --json report.json
    python -I tools/perf/prof_report.py prof_samples.folded --thread nvn-render

The folded file is written by the in-process sampling profiler in `[prof] sample_hz` mode:
`<label>;<thread>;<outermost>;...;<leaf> <weight>`.  Lines starting with `#` are the
profiler's own header and running summary; they are ignored.  `[wait]` as the leaf
marks a sample where the thread was blocked in the kernel.

Shares are calculated over running (not waiting) weight.  `--label` restricts the
report to one scene label, such as `BENCH` from `@log SCENE start BENCH`.
"""
from __future__ import annotations

import argparse
import collections
import json
import sys
from pathlib import Path

SCHEMA = 1


def parse_folded(path: Path, label_filter: str | None = None):
    """Return (samples, labels, threads) parsed from a folded file.

    samples: dict with running, waiting, total weights
    labels: dict label -> {running, waiting, total}
    threads: dict thread -> {"running", "waiting", "self": Counter, "inclusive": Counter}
    """
    samples = {"running": 0, "waiting": 0, "total": 0}
    labels = collections.defaultdict(lambda: {"running": 0, "waiting": 0, "total": 0})
    threads = collections.defaultdict(
        lambda: {"running": 0, "waiting": 0, "self": collections.Counter(), "inclusive": collections.Counter()}
    )
    with path.open(encoding="utf-8", errors="replace") as handle:
        for raw in handle:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            stack, sep, weight_text = line.rpartition(" ")
            if not sep:
                continue
            try:
                weight = int(weight_text)
            except ValueError:
                continue
            parts = stack.split(";")
            if len(parts) < 3:
                continue
            label, thread = parts[0], parts[1]
            if label_filter is not None and label != label_filter:
                continue
            frames = parts[2:]
            waiting = frames[-1] == "[wait]"
            samples["total"] += weight
            labels[label]["total"] += weight
            threads[thread]["running" if not waiting else "waiting"] += weight
            labels[label]["running" if not waiting else "waiting"] += weight
            if waiting:
                samples["waiting"] += weight
                continue
            samples["running"] += weight
            threads[thread]["self"][frames[-1]] += weight
            for frame in set(frames):
                threads[thread]["inclusive"][frame] += weight
    return samples, labels, threads


def _top(counter: collections.Counter, denominator: int, limit: int | None = None):
    rows = []
    for name, weight in sorted(counter.items(), key=lambda item: (-item[1], item[0])):
        rows.append({
            "frame": name,
            "weight": weight,
            "pct": round(100.0 * weight / denominator, 2) if denominator else 0.0,
        })
        if limit is not None and len(rows) >= limit:
            break
    return rows


def build_report(path: Path, label_filter: str | None = None, top: int = 20, thread_filter: str | None = None):
    samples, labels, threads = parse_folded(path, label_filter)
    running_total = samples["running"]
    selected_threads = {
        name: data for name, data in threads.items()
        if not thread_filter or thread_filter in name
    }
    all_self = collections.Counter()
    all_inclusive = collections.Counter()
    thread_rows = []
    for name, data in sorted(
        selected_threads.items(), key=lambda item: (-(item[1]["running"] + item[1]["waiting"]), item[0])
    ):
        all_self.update(data["self"])
        all_inclusive.update(data["inclusive"])
        total = data["running"] + data["waiting"]
        thread_rows.append({
            "thread": name,
            "running": data["running"],
            "waiting": data["waiting"],
            "total": total,
            "wait_pct": round(100.0 * data["waiting"] / total, 2) if total else 0.0,
            "top_self": _top(data["self"], data["running"], top),
            "top_inclusive": _top(data["inclusive"], data["running"], top),
        })
    selected_running = sum(data["running"] for data in selected_threads.values())
    selected_waiting = sum(data["waiting"] for data in selected_threads.values())
    return {
        "schema": SCHEMA,
        "folded": str(path),
        "label_filter": label_filter,
        "thread_filter": thread_filter,
        "samples": {
            "running": selected_running,
            "waiting": selected_waiting,
            "total": selected_running + selected_waiting,
            "wait_pct": round(100.0 * selected_waiting / (selected_running + selected_waiting), 2)
            if (selected_running + selected_waiting) else 0.0,
        },
        "all_samples": samples,
        "labels": dict(sorted(labels.items())),
        "threads": thread_rows,
        "top_self": _top(all_self, selected_running or running_total, top),
        "top_inclusive": _top(all_inclusive, selected_running or running_total, top),
    }


def render_text(report) -> str:
    lines = []
    s = report["samples"]
    scope = f"label={report['label_filter']!r}" if report["label_filter"] is not None else "all labels"
    if report["thread_filter"]:
        scope += f", thread~{report['thread_filter']!r}"
    lines.append(f"profile: {report['folded']} ({scope})")
    lines.append(
        f"samples: {s['running']} running, {s['waiting']} waiting "
        f"({s['wait_pct']:.2f}% waiting) of {s['total']}"
    )
    if report["labels"]:
        label_bits = [
            f"{label or '(none)'}: {data['running']} running / {data['waiting']} waiting"
            for label, data in sorted(report["labels"].items())
        ]
        lines.append("labels: " + "; ".join(label_bits))
    lines.append("")
    lines.append("Threads (top 8 by weight):")
    lines.append(f"  {'thread':<22} {'running':>10} {'waiting':>10} {'wait %':>8}")
    for row in report["threads"][:8]:
        lines.append(
            f"  {row['thread'][:22]:<22} {row['running']:>10} {row['waiting']:>10} {row['wait_pct']:>7.1f}%"
        )
    lines.append("")
    lines.append("Top self frames (all listed threads):")
    lines.append(f"  {'%':>6} {'weight':>10}  frame")
    for row in report["top_self"]:
        lines.append(f"  {row['pct']:>5.2f}% {row['weight']:>10}  {row['frame']}")
    lines.append("")
    lines.append("Top inclusive frames (all listed threads):")
    lines.append(f"  {'%':>6} {'weight':>10}  frame")
    for row in report["top_inclusive"]:
        lines.append(f"  {row['pct']:>5.2f}% {row['weight']:>10}  {row['frame']}")
    return "\n".join(lines) + "\n"


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("folded", type=Path, help="folded stack file written by the sampling profiler")
    parser.add_argument("--label", default=None, help="only include stacks with this @log SCENE label (e.g. BENCH)")
    parser.add_argument("--thread", default=None, help="only include threads whose name contains this text")
    parser.add_argument("--top", type=int, default=20, help="number of frames per table (default 20)")
    parser.add_argument("--json", type=Path, default=None, help="write the report as JSON")
    args = parser.parse_args(argv)
    if not args.folded.exists():
        print(f"prof_report: folded file does not exist: {args.folded}", file=sys.stderr)
        return 2
    report = build_report(args.folded, args.label, max(1, args.top), args.thread)
    if args.json:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        args.json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    sys.stdout.write(render_text(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
