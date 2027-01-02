# SPDX-License-Identifier: GPL-3.0-or-later
"""Focused tests for baseline_bench.py. Run: python -m unittest discover tools/perf -p 'test_baseline_bench.py'"""
import os
import sys
import tempfile
import unittest
from argparse import Namespace
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import baseline_bench as baseline


STRESS_OUTPUT = """[ RUN  ] gfx_nvn_scene_stress.draw_throughput
    30 frames of 3000 draws: replay 1.92 ms per frame (0.64 us per draw), wall 15.01 ms per frame, draws counted 90000, descriptor sets 0
[  OK  ] gfx_nvn_scene_stress.draw_throughput
SUMMARY gfx_nvn_scene_stress: 1 passed, 0 failed, 0 skipped (of 1)
"""


class BaselineBenchTests(unittest.TestCase):
    def test_parse_scene_stress_reads_replay_and_wall(self):
        parsed = baseline.parse_scene_stress(STRESS_OUTPUT)
        self.assertIsNotNone(parsed)
        self.assertEqual(parsed["frames"], 30)
        self.assertEqual(parsed["draws_per_frame"], 3000)
        self.assertAlmostEqual(parsed["replay_ms_per_frame"], 1.92)
        self.assertAlmostEqual(parsed["replay_us_per_draw"], 0.64)
        self.assertAlmostEqual(parsed["wall_ms_per_frame"], 15.01)
        self.assertEqual(parsed["draws_counted"], 90000)
        self.assertIsNone(baseline.parse_scene_stress("SKIP: work/shader_cache not found"))

    def test_stage_scene_copies_warm_state_and_rewrites_save_dir(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            template = root / "template"
            template.mkdir()
            (template / "emblemweave.ini").write_text("[log]\npath = /old/weavecore.log\n[fs]\nsave_dir = old/save\n[nvn]\nprewarm = 1\n", encoding="utf-8")
            (template / "controls.ini").write_text("[display]\nfps_cap = 0\n", encoding="utf-8")
            (template / "pipeline_cache.bin").write_bytes(b"cache")
            (template / "pipeline_keys.bin").write_bytes(b"keys")
            (template / "save").mkdir()
            (template / "save" / "Auto").write_bytes(b"save")
            route = template / "profile.nxs"
            route.write_text("@sleep 1000\n@log BENCH start\n@log BENCH end\n", encoding="utf-8")
            out = root / "staged"
            baseline.stage_scene(template, out, route)
            ini = (out / "emblemweave.ini").read_text(encoding="utf-8")
            self.assertIn(f"save_dir = {out.resolve().as_posix()}/save", ini)
            self.assertIn("path = benchmark.log", ini)
            self.assertNotIn("/old/weavecore.log", ini)
            self.assertIn("prewarm = 1", ini)
            self.assertEqual((out / "save" / "Auto").read_bytes(), b"save")
            self.assertEqual((out / "pipeline_cache.bin").read_bytes(), b"cache")
            self.assertTrue((out / "profile.nxs").exists())
            # Wall mode stages no route and still patches the log path for the run folder.
            wall_out = root / "staged-wall"
            baseline.stage_scene(template, wall_out, None)
            self.assertFalse((wall_out / "profile.nxs").exists())
            self.assertIn("path = benchmark.log", (wall_out / "emblemweave.ini").read_text(encoding="utf-8"))

    def test_sampler_env_wall_window_and_label(self):
        args = Namespace(sampler_hz=200, scene_wall_start=45.0, scene_wall_end=75.0, sampler_label="BENCH")
        run_dir = Path("/tmp/run-1")
        folded = f"NXRT_PROF_SAMPLE_OUT={run_dir / 'prof_samples.folded'}"
        self.assertEqual(baseline.sampler_env(Namespace(sampler_hz=0), run_dir, True), [])
        self.assertEqual(
            baseline.sampler_env(args, run_dir, False),
            ["NXRT_PROF_SAMPLE_HZ=200", folded],
        )
        self.assertEqual(
            baseline.sampler_env(args, run_dir, True),
            ["NXRT_PROF_SAMPLE_HZ=200", folded,
             "NXRT_PROF_SAMPLE_WALL_START=45.0", "NXRT_PROF_SAMPLE_WALL_END=75.0",
             "NXRT_PROF_SAMPLE_LABEL=BENCH"],
        )
        args.sampler_label = ""
        self.assertNotIn("NXRT_PROF_SAMPLE_LABEL=", "\n".join(baseline.sampler_env(args, run_dir, True)))

    def test_stage_scene_rejects_template_without_save_dir(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            template = root / "template"
            template.mkdir()
            (template / "emblemweave.ini").write_text("[fs]\n", encoding="utf-8")
            (template / "controls.ini").write_text("[display]\n", encoding="utf-8")
            route = root / "route.nxs"
            route.write_text("@log BENCH start\n@log BENCH end\n", encoding="utf-8")
            with self.assertRaises(baseline.BaselineError):
                baseline.stage_scene(template, root / "staged", route)

    def test_parse_vulkan_summary_reads_driver_and_renderer_details(self):
        output = """Vulkan Instance Version: 1.4.363

Devices:
========
GPU0:
	apiVersion         = 1.4.367
	driverVersion      = 2.0.424
	vendorID           = 0x1002
	deviceID           = 0x744c
	deviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU
	deviceName         = AMD Radeon RX 7900 XT
	driverID           = DRIVER_ID_AMD_PROPRIETARY
	driverName         = AMD proprietary driver
	driverInfo         = 26.12.1 (LLPC)
"""
        devices = baseline._parse_vulkan_summary(output)
        self.assertEqual(len(devices), 1)
        self.assertEqual(devices[0]["deviceName"], "AMD Radeon RX 7900 XT")
        self.assertEqual(devices[0]["deviceType"], "PHYSICAL_DEVICE_TYPE_DISCRETE_GPU")
        self.assertEqual(devices[0]["driverName"], "AMD proprietary driver")
        self.assertEqual(devices[0]["driverVersion"], "2.0.424")
        self.assertEqual(devices[0]["driverInfo"], "26.12.1 (LLPC)")
        self.assertEqual(baseline._parse_vulkan_instance_version(output), "1.4.363")

    def test_windows_displays_extract_refresh_and_resolution(self):
        gpus = [
            {"Name": "Virtual", "CurrentRefreshRate": None,
             "CurrentHorizontalResolution": None, "CurrentVerticalResolution": None},
            {"Name": "AMD Radeon RX 7900 XT", "CurrentRefreshRate": "180",
             "CurrentHorizontalResolution": 2560, "CurrentVerticalResolution": 1440,
             "MinRefreshRate": 23, "MaxRefreshRate": 180},
        ]
        displays = baseline._windows_displays(gpus)
        self.assertEqual(len(displays), 1)
        self.assertEqual(displays[0]["name"], "AMD Radeon RX 7900 XT")
        self.assertEqual(displays[0]["refresh_hz"], 180)
        self.assertEqual(displays[0]["width"], 2560)
        self.assertEqual(displays[0]["height"], 1440)
        self.assertEqual(baseline._max_refresh_hz(displays), 180)
        self.assertEqual(
            baseline._clean_baseboard({"manufacturer": " MSI ", "product": "MAG B550", "version": None}),
            {"manufacturer": "MSI", "product": "MAG B550"},
        )

    def test_linux_display_and_baseboard_parsers(self):
        xrandr = """Screen 0: minimum 8 x 8, current 2560 x 1440, maximum 32767 x 32767
DP-1 connected primary 2560x1440+0+0 (normal left inverted right) 597mm x 336mm
   2560x1440     180.00*+ 165.00 60.00
HDMI-1 disconnected (normal left inverted right)
"""
        displays = baseline._parse_xrandr_query(xrandr)
        self.assertEqual(len(displays), 1)
        self.assertEqual(displays[0]["name"], "DP-1")
        self.assertEqual(displays[0]["refresh_hz"], 180)
        self.assertEqual(baseline._parse_xdpyinfo_size("  dimensions:    2560x1440 pixels"), (2560, 1440))
        weston = baseline._parse_wslg_weston_log(
            "rdp_monitor_refresh_rate: 30000\nrdp_monitor_refresh_rate: 60000\n"
            "Head mode change:rdp-0 NEW width:0, height:0\n"
            "DesktopWidth:2560, DesktopHeight:1440\n"
        )
        self.assertEqual(weston["refresh_hz"], 60)
        self.assertEqual((weston["width"], weston["height"]), (2560, 1440))
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "board_vendor").write_text("MSI\n", encoding="utf-8")
            (root / "board_name").write_text("MAG B550 TOMAHAWK (MS-7C91)\n", encoding="utf-8")
            (root / "board_version").write_text("2.0\n", encoding="utf-8")
            board = baseline._linux_baseboard([root])
            self.assertEqual(board["manufacturer"], "MSI")
            self.assertEqual(board["product"], "MAG B550 TOMAHAWK (MS-7C91)")
            self.assertEqual(board["version"], "2.0")
        dmi = baseline._parse_dmidecode_baseboard(
            "Base Board Information\n\tManufacturer: Micro-Star International Co., Ltd.\n"
            "\tProduct Name: MAG B550 TOMAHAWK (MS-7C91)\n\tVersion: 2.0\n"
        )
        self.assertEqual(dmi["manufacturer"], "Micro-Star International Co., Ltd.")
        self.assertEqual(dmi["product"], "MAG B550 TOMAHAWK (MS-7C91)")
        self.assertEqual(
            baseline._clean_vulkan_drivers([
                {"adapter": "AMD Radeon RX 7900 XT", "library": "./amdvlk64.dll",
                 "json": " C:\\Windows\\amd-vulkan64.json ", "api_version": "1.4.367"},
            ]),
            [{"adapter": "AMD Radeon RX 7900 XT", "library": "./amdvlk64.dll",
              "json": "C:\\Windows\\amd-vulkan64.json", "api_version": "1.4.367"}],
        )


if __name__ == "__main__":
    unittest.main()
