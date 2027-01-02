# SPDX-License-Identifier: GPL-3.0-or-later
"""Focused tests for scene_bench.py. Run: python -m unittest discover tools/perf -p 'test_scene_bench.py'"""
import copy
import csv
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import scene_bench as bench


FRAME_HEADER = [
    "present", "start_ms", "end_ms", "wait_ms", "game_fps", "present_call_ms", "reflex_sleep_ms",
]
RENDERER_HEADER = [
    "frame", "timestamp_s", "rt_frames", "rt_frame_cpu_ms", "rt_replay_ms", "rt_pipeline_ms", "rt_present_ms",
    "rt_gpu_wait_ms", "rt_limiter_ms", "gpu_total_mb", "gpu_dev_local_mb", "gpu_host_vis_mb",
    "gpu_peak_mb", "gpu_allocs", "pipe_cache_hits", "pipe_cache_misses", "pipe_gfx_created",
    "pipe_gfx_failed", "pipe_linked_parts", "pipe_prewarm_taken", "pipe_prewarm_waited",
]


def write_fixture(root: Path, *, markers=True):
    log = root / "benchmark.log"
    log.write_text(
        "\n".join([
            "[  0.000000 I t1 nvn] frame csv frames.csv: its time 0 is the time of this line",
            "[  1.000000 I t1 test] BENCH start" if markers else "[  1.000000 I t1 test] something else",
            "[  1.100000 I t1 hitch] budget: 60 frames, median 16.67 ms | render thread ms: work p50 2.0 p95 3.0 p99 4.0 max 9.0; "
            "cpu p50 2.5 p95 3.5 p99 4.5 max 10.0; GPU/swapchain waits p50 0.1 p95 0.1 p99 0.1 max 0.2; limiter p50 14.2; idle p50 0.0",
            "[  1.200000 I t1 nvn.gpustats] 60 frames: GPU ms/frame avg 8.00 p50 7.00 p90 9.00 p99 10.00 max 12.00 | "
            "per frame: draws 100.0, passes 4.0, pass breaks 0.0, dispatches 0.0, clears 0.0, copies 0.0, submits 1.0, "
            "full barriers 1.0 (game barriers 1.0, of them left out 0.0), image barriers 0.0, texture uploads 0.0, "
            "dispatch barriers left out 0.0",
            "[  1.200000 I t1 nvn.rstats] 60 frames: replay 2.50 ms/frame = draw setup 1.00 + call 1.00 + out 0.50 + "
            "dispatch 0.00 + rest 0.00 | 100 draws/frame",
            "[  2.500000 I t1 test] BENCH end" if markers else "[  2.500000 I t1 test] something else",
            "[  3.000000 I t1 nvn.pipe] pipelines, last 30 s (session): draws deferred 1 (2), linked at the draw 3 (4), "
            "built whole at the draw 5 (6); background builds 7 (8): whole 1, parts 2, upgrades 3; "
            "keys known 10 (8 from the file, 2 new), 0 still to build",
            "[  3.000000 I t1 nvn.pipe] pipeline cache loaded: 4096 bytes from pipeline_cache.bin in 1.2 ms",
            "[  3.100000 I t1 nvn.pipe] prewarm so far: 10 recorded, 8 loaded, 2 queued (1 moved ahead), "
            "1 built ahead (0 failed), 3 taken by draws (1 waited 2.5 ms)",
        ]) + "\n",
        encoding="utf-8",
    )

    (root / "pipeline_cache.bin").write_bytes(b"x" * 4096)

    frames = root / "frames.csv"
    with frames.open("w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(FRAME_HEADER)
        start = 1000.0
        for i in range(100):
            if i == 50:
                start += 100.0  # one slow frame inside the marker window
            w.writerow([100 + i, f"{start:.3f}", f"{start + 5:.3f}", "11.000", "60.00", "5.000", "0.000"])
            start += 16.667

    renderer = root / "renderer.csv"
    with renderer.open("w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(RENDERER_HEADER)
        # Row 0 is written at frame CSV time zero; the bench window is 1.0-2.5 s after that origin.
        w.writerow([0, "1000.000", 100, 0, 0, 0, 0, 0, 0, 200, 150, 50, 250, 10, 0, 0, 0, 0, 0, 0, 0])
        w.writerow([1, "1003.000", 200, 1000, 500, 100, 50, 20, 10, 300, 220, 80, 450, 20, 10, 2, 3, 0, 4, 5, 2])
    return log, frames, renderer


class SceneBenchTests(unittest.TestCase):
    def test_frame_stats_lows_use_the_slowest_frames(self):
        values = [16.0] * 999 + [1000.0]
        stats = bench.frame_stats(values)
        self.assertEqual(stats["frames_1pct_low"], 10)
        self.assertEqual(stats["frames_0_1pct_low"], 1)
        self.assertAlmostEqual(stats["frame_ms_0_1pct_low"], 1000.0)
        self.assertAlmostEqual(stats["fps_0_1pct_low"], 1.0)
        self.assertLess(stats["fps_1pct_low"], 10.0)
        self.assertAlmostEqual(stats["frame_ms"]["max"], 1000.0)
        self.assertGreaterEqual(stats["frame_ms"]["p99.9"], 16.0)

    def test_report_reads_every_instrumentation_source(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            log, frames, renderer = write_fixture(root)
            report = bench.build_report(root, log, frames, renderer, "fixture", "BENCH start", "BENCH end")
            self.assertEqual(report["tag"], "fixture")
            self.assertGreater(report["frame"]["intervals"], 50)
            self.assertLess(report["frame"]["fps_1pct_low"], 20.0)
            self.assertGreater(report["frame"]["fps_1pct_low"], 0.0)
            self.assertEqual(report["gpu"]["windows"], 1)
            self.assertAlmostEqual(report["gpu"]["avg_ms"], 8.0)
            self.assertAlmostEqual(report["gpu"]["draws_per_frame"], 100.0)
            self.assertAlmostEqual(report["cpu"]["render_thread"]["work_p50_ms"], 2.0)
            self.assertAlmostEqual(report["cpu"]["renderer"]["render_cpu_ms_per_frame"], 10.0)
            self.assertAlmostEqual(report["cpu"]["nvn_replay"]["replay_ms"], 2.5)
            self.assertAlmostEqual(report["vram"]["total_mb_peak"], 300.0)
            self.assertAlmostEqual(report["vram"]["total_mb_last"], 300.0)
            self.assertEqual(report["pipeline_cache"]["hits"], 10)
            self.assertEqual(report["pipeline_cache"]["misses"], 2)
            self.assertAlmostEqual(report["pipeline_cache"]["hit_rate"], 10 / 12, places=3)
            self.assertEqual(report["pipeline_cache"]["created"], 3)
            self.assertEqual(report["pipeline_cache"]["keys"]["known"], 10)
            self.assertEqual(report["pipeline_cache"]["background_builds"]["upgrades"], 3)
            self.assertEqual(report["pipeline_cache"]["prewarm_log"]["taken"], 3)
            self.assertEqual(report["pipeline_cache"]["loaded_bytes"], 4096)
            self.assertEqual(report["pipeline_cache"]["status"], "loaded")
            self.assertGreater(report["pipeline_cache"]["file_bytes"], 0)

    def test_renderer_window_selects_by_time_not_rt_frames(self):
        rows = [
            {"frame": "0", "timestamp_s": "1000.000", "rt_frames": "17", "rt_frame_cpu_ms": "10"},
            {"frame": "1", "timestamp_s": "1001.000", "rt_frames": "240", "rt_frame_cpu_ms": "11"},
            {"frame": "2", "timestamp_s": "1002.000", "rt_frames": "515", "rt_frame_cpu_ms": "12"},
            {"frame": "3", "timestamp_s": "1003.000", "rt_frames": "770", "rt_frame_cpu_ms": "13"},
            {"frame": "4", "timestamp_s": "1004.000", "rt_frames": "1010", "rt_frame_cpu_ms": "14"},
            {"frame": "5", "timestamp_s": "1005.000", "rt_frames": "1280", "rt_frame_cpu_ms": "15"},
        ]
        # A 1.5-3.5 s bench window is bracketed by rows 1..4 (timestamps 1001..1004).
        win = bench.renderer_window(rows, 1.5, 3.5)
        self.assertEqual([r["frame"] for r in win], ["1", "2", "3", "4"])
        self.assertEqual(bench.renderer_section(rows, 1.5, 3.5)["frames"], 1010 - 240)
        # A window ending after the last row still includes that last row.
        tail = bench.renderer_window(rows, 4.0, 9.0)
        self.assertEqual([r["frame"] for r in tail], ["4", "5"])
        # Changing rt_frames must not move the selection: it is not a presented frame number.
        other = [dict(r, rt_frames=str(int(r["rt_frames"]) * 100)) for r in rows]
        self.assertEqual([r["frame"] for r in bench.renderer_window(other, 1.5, 3.5)], ["1", "2", "3", "4"])

    def test_report_renders_bench_window_with_nonzero_frame_csv_origin(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            log = root / "benchmark.log"
            log.write_text(
                "\n".join([
                    "[ 10.000000 I t1 nvn] frame csv frames.csv: its time 0 is the time of this line",
                    "[ 20.000000 I t1 test] BENCH start",
                    "[ 22.500000 I t1 test] BENCH end",
                ]) + "\n",
                encoding="utf-8",
            )
            frames = root / "frames.csv"
            with frames.open("w", newline="", encoding="utf-8") as f:
                w = csv.writer(f)
                w.writerow(FRAME_HEADER)
                for i in range(60):
                    # Times are relative to the log origin at 10 s; 10.0-12.36 s maps to log 20.0-22.36 s.
                    start = 10000.0 + i * 40.0
                    w.writerow([i + 1, f"{start:.3f}", f"{start + 5:.3f}", "11.000", "60.00", "5.000", "0.000"])
            renderer = root / "renderer.csv"
            with renderer.open("w", newline="", encoding="utf-8") as f:
                w = csv.DictWriter(f, fieldnames=RENDERER_HEADER)
                w.writeheader()
                for i in range(15):
                    row = {name: 0 for name in RENDERER_HEADER}
                    row.update({
                        # Row 0 is at the 10 s log origin; the 20.0-22.5 s bench window is relative 10.0-12.5 s.
                        "frame": i, "timestamp_s": f"{5000.0 + i:.3f}",
                        "rt_frames": 100000 + i * 700, "rt_frame_cpu_ms": i * 100,
                        "gpu_total_mb": 100 + i * 10, "gpu_dev_local_mb": 50 + i * 5,
                        "gpu_host_vis_mb": 20 + i * 2, "gpu_peak_mb": 150 + i * 10, "gpu_allocs": 10 + i,
                        "pipe_cache_hits": i * 10, "pipe_cache_misses": i, "pipe_gfx_created": i * 2,
                    })
                    w.writerow(row)
            report = bench.build_report(root, log, frames, renderer, "fixture", "BENCH start", "BENCH end")
            # Rows 10..13 bracket the 10.0-12.5 s window after the origin; rows 10..13 have rt_frames 107000..109100.
            self.assertEqual(report["cpu"]["renderer"]["frames"], 2100)
            self.assertAlmostEqual(report["cpu"]["renderer"]["render_cpu_ms_per_frame"], 300 / 2100, places=3)
            self.assertAlmostEqual(report["vram"]["total_mb_peak"], 230.0)
            self.assertEqual(report["pipeline_cache"]["hits"], 30)
            self.assertEqual(report["pipeline_cache"]["misses"], 3)
            self.assertEqual(report["pipeline_cache"]["created"], 6)

    def test_report_writes_json_and_markdown(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            log, frames, renderer = write_fixture(root)
            report = bench.build_report(root, log, frames, renderer, "fixture", "BENCH start", "BENCH end")
            jp, mp = bench.write_report(report, root, None, None)
            self.assertTrue(jp.exists())
            self.assertTrue(mp.exists())
            loaded = json.loads(jp.read_text(encoding="utf-8"))
            self.assertEqual(loaded["schema"], bench.SCHEMA)
            text = mp.read_text(encoding="utf-8")
            self.assertIn("1% low FPS", text)
            self.assertIn("Pipeline cache", text)

    def test_report_preserves_capture_metadata_when_rerun(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            log, frames, renderer = write_fixture(root)
            report = bench.build_report(root, log, frames, renderer, "fixture", "BENCH start", "BENCH end")
            report["capture"].update({
                "exe": "D:\\tmp\\weavecore.exe",
                "command": ["weavecore.exe", "--max-seconds", "112"],
                "max_seconds": 112,
                "route_sha256": "abc123",
                "start_marker_line": "stale marker line",
            })
            jp = root / "benchmark.json"
            jp.write_text(json.dumps(report), encoding="utf-8")
            code = bench.main(["report", "--run-dir", str(root)])
            self.assertEqual(code, 0)
            loaded = json.loads(jp.read_text(encoding="utf-8"))
            self.assertEqual(loaded["capture"]["exe"], "D:\\tmp\\weavecore.exe")
            self.assertEqual(loaded["capture"]["command"], ["weavecore.exe", "--max-seconds", "112"])
            self.assertEqual(loaded["capture"]["route_sha256"], "abc123")
            self.assertNotEqual(loaded["capture"]["start_marker_line"], "stale marker line")
            self.assertIn("BENCH start", loaded["capture"]["start_marker_line"])

    def test_report_to_fresh_json_out_keeps_capture_metadata(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            log, frames, renderer = write_fixture(root, markers=False)
            report = bench.build_report(root, log, frames, renderer, "wall-fixture", "", "",
                                        wall_start=1.0, wall_end=2.5)
            report["capture"].update({
                "exe": "D:\\tmp\\weavecore.exe",
                "command": ["weavecore.exe", "--max-seconds", "85"],
                "max_seconds": 85,
                "exit_code": 124,
            })
            (root / "benchmark.json").write_text(json.dumps(report), encoding="utf-8")
            fresh = root / "fresh" / "wall.json"
            code = bench.main([
                "report", "--run-dir", str(root), "--wall-start", "1", "--wall-end", "2.5",
                "--json-out", str(fresh),
            ])
            self.assertEqual(code, 0)
            loaded = json.loads(fresh.read_text(encoding="utf-8"))
            self.assertEqual(loaded["capture"]["capture_mode"], "wall")
            self.assertEqual(loaded["capture"]["exe"], "D:\\tmp\\weavecore.exe")
            self.assertEqual(loaded["capture"]["command"], ["weavecore.exe", "--max-seconds", "85"])
            self.assertEqual(loaded["capture"]["max_seconds"], 85)
            self.assertEqual(loaded["capture"]["exit_code"], 124)

    def test_patch_controls_uses_the_current_file_on_a_second_run(self):
        with tempfile.TemporaryDirectory() as td:
            controls = Path(td) / "controls.ini"
            controls.write_text("[display]\nfps_cap = 60\nvsync = 0\n", encoding="utf-8")
            bench._patch_controls(controls, 0, None, "1920x1080")
            self.assertIn("fps_cap = 0", controls.read_text(encoding="utf-8"))
            bench._patch_controls(controls, 30, 1, "1280x720")
            text = controls.read_text(encoding="utf-8")
            self.assertIn("fps_cap = 30", text)
            self.assertIn("vsync = 1", text)
            self.assertIn("width = 1280", text)
            self.assertIn("height = 720", text)
            backup = Path(td) / "controls.ini.scene-bench-orig"
            self.assertIn("fps_cap = 60", backup.read_text(encoding="utf-8"))

    def _report(self, root: Path):
        log, frames, renderer = write_fixture(root)
        return bench.build_report(root, log, frames, renderer, "fixture", "BENCH start", "BENCH end")

    def test_compare_ignores_noise_and_flags_regressions_and_improvements(self):
        with tempfile.TemporaryDirectory() as td:
            base = self._report(Path(td))
            # Small changes inside the default tolerance are unchanged, not regressions.
            noisy = copy.deepcopy(base)
            noisy["tag"] = "noisy"
            noisy["frame"]["mean_fps"] *= 0.98
            noisy["gpu"]["avg_ms"] *= 1.03
            result = bench.compare_reports(base, noisy)
            self.assertEqual(result["verdict"], "unchanged", result["regressions"])
            self.assertEqual(result["regressions"], [])
            self.assertEqual(result["baseline_tag"], "fixture")
            self.assertEqual(result["candidate_tag"], "noisy")
            self.assertTrue(all(r["status"] != "missing" for r in result["metrics"]))

            # Real regressions: lower FPS, higher GPU time and a worse pipeline hit rate.
            worse = copy.deepcopy(base)
            worse["tag"] = "worse"
            worse["frame"]["mean_fps"] *= 0.70
            worse["frame"]["fps_1pct_low"] *= 0.50
            worse["gpu"]["avg_ms"] = base["gpu"]["avg_ms"] * 1.5
            worse["pipeline_cache"]["hit_rate"] = base["pipeline_cache"]["hit_rate"] * 0.5
            result = bench.compare_reports(base, worse)
            self.assertEqual(result["verdict"], "regression")
            for key in ("frame.mean_fps", "frame.fps_1pct_low", "gpu.avg_ms", "pipeline_cache.hit_rate"):
                self.assertIn(key, result["regressions"])
            row = next(r for r in result["metrics"] if r["key"] == "gpu.avg_ms")
            self.assertEqual(row["status"], "regressed")
            self.assertAlmostEqual(row["delta"], 4.0, places=2)
            self.assertAlmostEqual(row["tolerance"], 8.0 * 0.10 + 0.25, places=2)
            text = bench.render_compare_markdown(result)
            self.assertIn("regression", text)
            self.assertIn("GPU ms/frame", text)

            # A tolerance override (per metric and default) can absorb a change that is expected for a build.
            relaxed = bench.compare_reports(base, worse, {"gpu.avg_ms": {"pct": 100.0}})
            self.assertNotIn("gpu.avg_ms", relaxed["regressions"])
            self.assertIn("frame.mean_fps", relaxed["regressions"])
            everything = bench.compare_reports(base, worse, {"default": {"pct": 200.0}})
            self.assertEqual(everything["verdict"], "unchanged")
            with self.assertRaises(bench.BenchError):
                bench.compare_reports(base, worse, {"gpu.avg_ms": {"pct": -1.0}})

            # Fewer is better: a drop in GPU time and P99 frame time is an improvement, not a regression.
            better = copy.deepcopy(base)
            better["tag"] = "better"
            better["gpu"]["avg_ms"] = base["gpu"]["avg_ms"] * 0.5
            better["frame"]["frame_ms"]["p99"] = base["frame"]["frame_ms"]["p99"] * 0.7
            result = bench.compare_reports(base, better)
            self.assertEqual(result["verdict"], "improvement")
            self.assertIn("gpu.avg_ms", result["improvements"])
            self.assertIn("frame.frame_ms.p99", result["improvements"])
            self.assertEqual(result["regressions"], [])

            # A metric absent from an older report is listed as missing and does not cause a verdict.
            sparse = {"tag": "old", "frame": {"mean_fps": base["frame"]["mean_fps"]}}
            result = bench.compare_reports(base, sparse)
            row = next(r for r in result["metrics"] if r["key"] == "gpu.avg_ms")
            self.assertEqual(row["status"], "missing")
            self.assertNotIn("gpu.avg_ms", result["regressions"])
            self.assertEqual(bench.compare_reports({}, {"tag": "x"})["verdict"], "no-data")

            # NaN and infinity are not measurements: they are missing, never an improvement.
            for bad in (float("nan"), float("inf"), float("-inf")):
                broken = copy.deepcopy(base)
                broken["gpu"]["avg_ms"] = bad
                result = bench.compare_reports(base, broken)
                row = next(r for r in result["metrics"] if r["key"] == "gpu.avg_ms")
                self.assertEqual(row["status"], "missing", repr(bad))
                self.assertNotIn("gpu.avg_ms", result["improvements"])
                self.assertNotIn("gpu.avg_ms", result["regressions"])
                self.assertEqual(result["verdict"], "unchanged", repr(bad))

    def test_compare_cli_writes_outputs_and_exit_codes(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            base = self._report(root)
            worse = copy.deepcopy(base)
            worse["tag"] = "worse"
            worse["frame"]["mean_fps"] *= 0.5
            base_path = root / "base.json"
            worse_path = root / "worse.json"
            base_path.write_text(json.dumps(base), encoding="utf-8")
            worse_path.write_text(json.dumps(worse), encoding="utf-8")
            jp, mp = root / "out" / "compare.json", root / "out" / "compare.md"
            code = bench.main([
                "compare", "--baseline", str(base_path), "--candidate", str(worse_path),
                "--json-out", str(jp), "--md-out", str(mp),
            ])
            self.assertEqual(code, 1)
            result = json.loads(jp.read_text(encoding="utf-8"))
            self.assertEqual(result["verdict"], "regression")
            self.assertIn("frame.mean_fps", result["regressions"])
            self.assertIn("regressed", mp.read_text(encoding="utf-8"))

            # --no-fail keeps CI logs green when a regression is informational.
            code = bench.main([
                "compare", "--baseline", str(base_path), "--candidate", str(worse_path), "--no-fail",
            ])
            self.assertEqual(code, 0)
            # Identical reports pass without a regression.
            code = bench.main(["compare", "--baseline", str(base_path), "--candidate", str(base_path)])
            self.assertEqual(code, 0)

            # A per-metric tolerance file is read by the CLI.
            tol = root / "tol.json"
            tol.write_text(json.dumps({"frame.mean_fps": {"pct": 80.0}}), encoding="utf-8")
            code = bench.main([
                "compare", "--baseline", str(base_path), "--candidate", str(worse_path),
                "--tolerances", str(tol), "--no-fail",
            ])
            self.assertEqual(code, 0)
            code = bench.main(["compare", "--baseline", str(root / "missing.json"), "--candidate", str(worse_path)])
            self.assertEqual(code, 2)

    def test_wall_window_report_needs_no_markers(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            log, frames, renderer = write_fixture(root, markers=False)
            report = bench.build_report(
                root, log, frames, renderer, "fixture", "BENCH start", "BENCH end",
                wall_start=1.0, wall_end=2.5, capture_meta={"exit_code": 0},
            )
            self.assertEqual(report["capture"]["capture_mode"], "wall")
            self.assertEqual(report["capture"]["wall_start_s"], 1.0)
            self.assertEqual(report["capture"]["wall_end_s"], 2.5)
            self.assertEqual(report["capture"]["start_marker"], None)
            self.assertGreater(report["frame"]["intervals"], 50)
            self.assertAlmostEqual(report["gpu"]["avg_ms"], 8.0)
            self.assertAlmostEqual(report["cpu"]["nvn_replay"]["replay_ms"], 2.5)
            self.assertAlmostEqual(report["cpu"]["renderer"]["render_cpu_ms_per_frame"], 10.0)
            with self.assertRaises(bench.BenchError):
                bench.build_report(root, log, frames, renderer, "fixture", "BENCH start", "BENCH end",
                                   wall_start=2.5, wall_end=1.0)

    def test_missing_marker_is_named(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            log, frames, renderer = write_fixture(root, markers=False)
            with self.assertRaises(bench.BenchError) as caught:
                bench.build_report(root, log, frames, renderer, "fixture", "BENCH start", "BENCH end")
            self.assertIn("BENCH start", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
