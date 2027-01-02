#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Drive an installed weavecore build through real window input for QA cases.

A case is a JSON object:

    {"id": "S01_hub_baseline", "save": "S01_hub_ch4_dagsion", "steps": [...]}

``save`` names a folder under the save library; its ``Auto`` file is copied to
the game's ``Auto`` slot before the launch (the slot that was there before the
suite is kept and put back at the end).  Steps run in order:

    {"wait": 12.8}                     wait until 12.8 s after the launch
    {"rel": 3.0}                       sleep 3.0 s
    {"click": [648, 379]}              left click, window pixels
    {"key": "0D", "after": 0.9}        key press (VK hex), hold 70 ms, then wait
    {"hold": "57", "ms": 3500}         key held down
    {"taps": "44", "count": 16, "down": 70, "gap": 130}
    {"wheel": [808, 300, -3]}          mouse wheel notches at window pixels
    {"until": "fs: save data opened", "timeout": 8}   wait for a log line
    {"mark": "loaded"}                 record the wall time and a log-time mark
    {"shot": "name", "preview": true}  PNG (+ JPG preview) of the game window
    {"close": true}                    WM_CLOSE, wait for exit

The driver samples the game process (working set, private bytes, handles,
threads) every second and starts ``gpu_sampler.ps1`` beside it.  Results go to
``--out``: ``<id>.json`` (meta), ``<id>.log`` (weavecore.log of the run), ``<id>_procs.csv``,
``<id>_gpu.csv`` and shots in ``shots/``.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import re
import shutil
import subprocess
import sys
import time
from ctypes import wintypes
from pathlib import Path

DEFAULT_INSTALL = r"Z:\EW-Accept\r2-34f9c701\EmblemWeave-v0.1.48-beta.2"
ACCOUNT = r"data\save\account\0100000000000000706d635257464546\000"
SHOT_SCRIPT = r"D:\EmblemWeave-dev\tmp\choreless\drive\shot.ps1"

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
psapi = ctypes.WinDLL("psapi", use_last_error=True)

user32.MapVirtualKeyW.argtypes = [wintypes.UINT, wintypes.UINT]
user32.MapVirtualKeyW.restype = wintypes.UINT
user32.keybd_event.argtypes = [wintypes.BYTE, wintypes.BYTE, wintypes.DWORD, ctypes.c_void_p]
user32.mouse_event.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p]


class RECT(ctypes.Structure):
    _fields_ = [("L", ctypes.c_long), ("T", ctypes.c_long), ("R", ctypes.c_long), ("B", ctypes.c_long)]


class PMC(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("PageFaultCount", wintypes.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
        ("PrivateUsage", ctypes.c_size_t),
    ]


class THREADENTRY32(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("cntUsage", wintypes.DWORD),
        ("th32ThreadID", wintypes.DWORD),
        ("th32OwnerProcessID", wintypes.DWORD),
        ("tpBasePri", wintypes.LONG),
        ("tpDeltaPri", wintypes.LONG),
        ("dwFlags", wintypes.DWORD),
    ]


ENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)


def find_game_window() -> int:
    found = []

    def cb(h, _l):
        if user32.IsWindowVisible(h):
            buf = ctypes.create_unicode_buffer(256)
            user32.GetWindowTextW(h, buf, 256)
            if "Fire Emblem" in buf.value:
                found.append(h)
        return True

    user32.EnumWindows(ENUMPROC(cb), 0)
    return found[0] if found else 0


def window_rect(h) -> RECT:
    r = RECT()
    user32.GetWindowRect(h, ctypes.byref(r))
    return r


def focus(h) -> None:
    if user32.GetForegroundWindow() != h:
        fg_pid = wintypes.DWORD()
        fg_thread = user32.GetWindowThreadProcessId(user32.GetForegroundWindow(), ctypes.byref(fg_pid))
        my_thread = kernel32.GetCurrentThreadId()
        user32.AttachThreadInput(fg_thread, my_thread, True)
        user32.ShowWindow(h, 9)
        user32.BringWindowToTop(h)
        user32.SetForegroundWindow(h)
        user32.AttachThreadInput(fg_thread, my_thread, False)
        time.sleep(0.25)


def send_key(vk_hex: str, hold_ms: int = 70) -> None:
    vk = int(vk_hex, 16)
    sc = user32.MapVirtualKeyW(vk, 0)
    user32.keybd_event(vk, sc, 0, None)
    time.sleep(hold_ms / 1000.0)
    user32.keybd_event(vk, sc, 2, None)


def proc_metrics(pid: int):
    h = kernel32.OpenProcess(0x0410, False, pid)
    if not h:
        return None
    ws = priv = 0
    handles = wintypes.DWORD()
    threads = 0
    try:
        pmc = PMC()
        pmc.cb = ctypes.sizeof(PMC)
        if psapi.GetProcessMemoryInfo(h, ctypes.byref(pmc), pmc.cb):
            ws = pmc.WorkingSetSize
            priv = pmc.PrivateUsage
        kernel32.GetProcessHandleCount(h, ctypes.byref(handles))
        snap = kernel32.CreateToolhelp32Snapshot(0x4, 0)
        if snap != wintypes.HANDLE(-1).value:
            te = THREADENTRY32()
            te.dwSize = ctypes.sizeof(THREADENTRY32)
            ok = kernel32.Thread32First(snap, ctypes.byref(te))
            while ok:
                if te.th32OwnerProcessID == pid:
                    threads += 1
                ok = kernel32.Thread32Next(snap, ctypes.byref(te))
            kernel32.CloseHandle(snap)
    finally:
        kernel32.CloseHandle(h)
    return ws / 1048576.0, priv / 1048576.0, handles.value, threads


class Run:
    def __init__(self, case, install: Path, out: Path, shot_script: Path | None):
        self.case = case
        self.id = case["id"]
        self.install = install
        self.play = install / "data" / "play"
        self.exe = install / "engine" / "weavecore" / "game-build" / "weavecore" / "build" / "release" / "weavecore.exe"
        self.ini = self.play / "emblemweave.ini"
        self.log = self.play / "weavecore.log"
        self.out = out
        self.shots = out / "shots"
        self.shot_script = shot_script
        self.hwnd = 0
        self.proc = None
        self.t0 = 0.0
        self.scan = 0
        self.marks = []
        self.meta = {"id": self.id, "case": case, "samples": []}

    def log_text(self, start: int = 0) -> str:
        try:
            with open(self.log, "rb") as f:
                f.seek(start)
                return f.read().decode("utf-8", "replace")
        except OSError:
            return ""

    def sample(self):
        if not self.proc or self.proc.poll() is not None:
            return
        m = proc_metrics(self.proc.pid)
        if m:
            self.meta["samples"].append([round(time.time() - self.t0, 2), round(m[0], 1), round(m[1], 1), m[2], m[3]])

    def sleep(self, seconds: float):
        end = time.time() + seconds
        while True:
            now = time.time()
            if now >= end:
                break
            self.sample()
            time.sleep(min(0.5, max(0.02, end - now)))

    def sync_scan(self):
        """Later ``until`` steps look only at log lines written after this input."""
        try:
            self.scan = os.path.getsize(self.log)
        except OSError:
            self.scan = 0

    def launch(self):
        for p in subprocess.run(["powershell.exe", "-NoProfile", "-Command", "Get-Process weavecore -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id"], capture_output=True, text=True).stdout.split():
            subprocess.run(["taskkill", "/F", "/PID", p], capture_output=True)
        time.sleep(1.5)
        if self.log.exists():
            shutil.move(str(self.log), str(self.log) + ".prev")
        freeze = self.play / "weavecore_freeze.txt"
        if freeze.exists():
            freeze.unlink()
        self.t0 = time.time()
        self.proc = subprocess.Popen([str(self.exe), "--ini", str(self.ini)], cwd=str(self.play))
        self.meta["t0_wall"] = self.t0
        self.meta["pid"] = self.proc.pid
        # GPU utilization sampler beside the game.
        gpu_csv = self.out / f"{self.id}_gpu.csv"
        self.stop_file = self.out / f"{self.id}_gpu.stop"
        if self.stop_file.exists():
            self.stop_file.unlink()
        sampler = Path(__file__).with_name("gpu_sampler.ps1")
        self.sampler = subprocess.Popen(
            ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(sampler), "-Out", str(gpu_csv), "-StopFile", str(self.stop_file)],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=0x08000000,
        )

    def shot(self, name: str, preview: bool):
        if not self.shot_script or not self.shot_script.exists():
            return
        png = self.shots / f"{self.id}_{name}.png"
        subprocess.run(["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(self.shot_script), "-Out", str(png)], capture_output=True, text=True)

    def wait_exit(self, timeout: float = 25.0) -> bool:
        end = time.time() + timeout
        while time.time() < end:
            self.sample()
            if self.proc.poll() is not None:
                return True
            time.sleep(0.2)
        return False

    def run(self):
        os.makedirs(self.shots, exist_ok=True)
        self.launch()
        closed = False
        result = {"ok": True, "steps_done": 0}
        try:
            for step in self.case["steps"]:
                if "wait" in step:
                    self.sleep(max(0.0, self.t0 + float(step["wait"]) - time.time()))
                elif "rel" in step:
                    self.sleep(float(step["rel"]))
                elif "till_window" in step:
                    end = time.time() + float(step.get("timeout", 20))
                    while time.time() < end and not self.hwnd:
                        self.hwnd = find_game_window()
                        if not self.hwnd:
                            time.sleep(0.2)
                elif "click" in step:
                    if not self.hwnd:
                        self.hwnd = find_game_window()
                    self.sync_scan()
                    if self.hwnd:
                        focus(self.hwnd)
                        r = window_rect(self.hwnd)
                        x, y = step["click"]
                        user32.SetCursorPos(r.L + int(x), r.T + int(y))
                        time.sleep(0.18)
                        user32.mouse_event(0x0002, 0, 0, 0, None)
                        time.sleep(0.07)
                        user32.mouse_event(0x0004, 0, 0, 0, None)
                        time.sleep(0.4)
                    else:
                        result["ok"] = False
                        result.setdefault("problems", []).append("no game window for click")
                elif "key" in step:
                    if not self.hwnd:
                        self.hwnd = find_game_window()
                    self.sync_scan()
                    if self.hwnd:
                        focus(self.hwnd)
                        send_key(step["key"], int(step.get("hold", 70)))
                        self.sleep(float(step.get("after", 0.5)))
                elif "hold" in step:
                    self.sync_scan()
                    if self.hwnd:
                        focus(self.hwnd)
                        vk = int(step["hold"], 16)
                        sc = user32.MapVirtualKeyW(vk, 0)
                        user32.keybd_event(vk, sc, 0, None)
                        self.sleep(int(step["ms"]) / 1000.0)
                        user32.keybd_event(vk, sc, 2, None)
                        self.sleep(float(step.get("after", 0.1)))
                elif "taps" in step:
                    if not self.hwnd:
                        self.hwnd = find_game_window()
                    self.sync_scan()
                    if self.hwnd:
                        focus(self.hwnd)
                        down = int(step.get("down", 70)) / 1000.0
                        gap = int(step.get("gap", 130)) / 1000.0
                        for _ in range(int(step["count"])):
                            send_key(step["taps"], int(step.get("down", 70)))
                            self.sleep(gap - down if gap > down else gap)
                        self.sleep(float(step.get("after", 0.2)))
                elif "wheel" in step:
                    if self.hwnd:
                        focus(self.hwnd)
                        r = window_rect(self.hwnd)
                        x, y, n = step["wheel"]
                        user32.SetCursorPos(r.L + int(x), r.T + int(y))
                        time.sleep(0.15)
                        for _ in range(abs(int(n))):
                            user32.mouse_event(0x0800, 0, 0, (120 if n > 0 else -120) & 0xFFFFFFFF, None)
                            time.sleep(0.12)
                        self.sleep(float(step.get("after", 0.4)))
                elif "until" in step:
                    pat = re.compile(step["until"])
                    end = time.time() + float(step.get("timeout", 15))
                    hit = None
                    while time.time() < end:
                        txt = self.log_text(self.scan)
                        m = pat.search(txt)
                        if m:
                            hit = m.group(0)
                            self.scan += len(txt[: m.end()].encode("utf-8", "replace"))
                            break
                        self.sleep(0.2)
                    if hit is None:
                        result["ok"] = False
                        result.setdefault("problems", []).append("until timed out: " + step["until"])
                        break
                elif "mark" in step:
                    self.marks.append([step["mark"], round(time.time() - self.t0, 3)])
                    result.setdefault("marks", {})[step["mark"]] = round(time.time() - self.t0, 3)
                elif "shot" in step:
                    self.shot(step["shot"], bool(step.get("preview", True)))
                elif "close" in step:
                    self.marks.append(["close", round(time.time() - self.t0, 3)])
                    result.setdefault("marks", {})["close"] = round(time.time() - self.t0, 3)
                    if self.hwnd:
                        user32.PostMessageW(self.hwnd, 0x0010, 0, 0)
                    closed = self.wait_exit()
                    result["closed_by_window"] = closed
                else:
                    result["ok"] = False
                    result.setdefault("problems", []).append("unknown step: " + json.dumps(step))
                    break
                result["steps_done"] += 1
        finally:
            if not closed and self.proc.poll() is None:
                result.setdefault("problems", []).append("case ended with the game still running; closed")
                if self.hwnd:
                    user32.PostMessageW(self.hwnd, 0x0010, 0, 0)
                closed = self.wait_exit()
                result["closed_by_window"] = closed
            try:
                self.stop_file.touch()
                self.sampler.wait(timeout=5)
            except Exception:
                pass
            if self.proc.poll() is None:
                self.proc.kill()
        # Collect the artifacts.
        if self.log.exists():
            shutil.copyfile(self.log, self.out / f"{self.id}.log")
        with open(self.out / f"{self.id}_procs.csv", "w", encoding="ascii") as f:
            f.write("t_s,working_set_mb,private_mb,handles,threads\n")
            for row in self.meta["samples"]:
                f.write(",".join(str(v) for v in row) + "\n")
        self.meta["result"] = result
        self.meta["ended_at"] = time.time()
        self.meta["duration_s"] = round(time.time() - self.t0, 2)
        self.meta["exit_code"] = self.proc.returncode
        self.meta["freeze_file"] = (self.play / "weavecore_freeze.txt").exists()
        with open(self.out / f"{self.id}.json", "w", encoding="utf-8") as f:
            json.dump(self.meta, f, indent=1)
        return result


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--cases", required=True, help="JSON file with a list of cases")
    ap.add_argument("--install", default=DEFAULT_INSTALL)
    ap.add_argument("--saves", default=r"D:\EmblemWeave-dev\tmp\qa\saves")
    ap.add_argument("--out", default=r"D:\EmblemWeave-dev\tmp\qa\runs")
    ap.add_argument("--only", default="", help="comma separated case ids")
    ap.add_argument("--shot-script", default=SHOT_SCRIPT)
    ap.add_argument("--keep-auto", action="store_true", help="do not touch the installed Auto slot")
    args = ap.parse_args()

    install = Path(args.install)
    account = install / ACCOUNT
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    cases = json.loads(Path(args.cases).read_text(encoding="utf-8"))
    if args.only:
        want = set(args.only.split(","))
        cases = [c for c in cases if c["id"] in want]
    backup = out / "_auto_before_suite"
    if not backup.exists():
        backup.mkdir(parents=True, exist_ok=True)
        for f in ("Auto", "Auto.bak"):
            if (account / f).exists():
                shutil.copyfile(account / f, backup / f)
    summary = []
    try:
        for case in cases:
            if case.get("save") and not args.keep_auto:
                src = Path(args.saves) / case["save"] / "Auto"
                if not src.exists():
                    print(f"{case['id']}: save {src} is missing", flush=True)
                    summary.append({"id": case["id"], "ok": False, "problems": ["missing save"]})
                    continue
                shutil.copyfile(src, account / "Auto")
            r = Run(case, install, out, Path(args.shot_script) if args.shot_script else None)
            res = r.run()
            summary.append({"id": case["id"], **{k: res.get(k) for k in ("ok", "steps_done", "closed_by_window", "marks", "problems")},
                            "duration_s": r.meta.get("duration_s")})
            print(f"{case['id']}: ok={res.get('ok')} steps={res.get('steps_done')}/{len(case['steps'])} closed={res.get('closed_by_window')} dur={r.meta.get('duration_s')}s marks={res.get('marks')} problems={res.get('problems')}", flush=True)
    finally:
        for f in ("Auto", "Auto.bak"):
            if (backup / f).exists() and not args.keep_auto:
                shutil.copyfile(backup / f, account / f)
        with open(out / "_suite_summary.json", "w", encoding="utf-8") as fh:
            json.dump(summary, fh, indent=1)
    return 0 if all(s.get("ok") for s in summary) else 1


if __name__ == "__main__":
    sys.exit(main())
