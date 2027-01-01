#!/usr/bin/env python3
"""Compile lifted C++ shards (nxrecomp output) into wasm64 objects for the paged web runtime.

Usage: compile_lifted.py <lift-dir> <obj-dir> [--jobs N] [--extra "-DFOO -DBAR"]
The shards are compiled with -DNX_GUEST_PAGED so guest memory accesses go through the 64 KiB chunk page
table (nx_guest_read/write/host) instead of native identity pointers. Existing non-empty objects are kept
(--force rebuilds every file).
"""
import concurrent.futures
import os
import pathlib
import shutil
import subprocess
import sys
import time

def main():
    args = sys.argv[1:]
    if len(args) < 2:
        print(__doc__)
        return 2
    src = pathlib.Path(args[0]).resolve()
    obj = pathlib.Path(args[1]).resolve()
    jobs = 6
    extra = ""
    force = False
    i = 2
    while i < len(args):
        if args[i] == "--jobs" and i + 1 < len(args):
            jobs = int(args[i + 1]); i += 2
        elif args[i] == "--extra" and i + 1 < len(args):
            extra = args[i + 1]; i += 2
        elif args[i] == "--force":
            force = True; i += 1
        else:
            print("unknown argument", args[i]); return 2
    repo = pathlib.Path(__file__).resolve().parents[2]
    inc = repo / "engine" / "fefw-recomp" / "recomp" / "include"
    work = repo / "work"
    emsdk_root = os.environ.get("EMSDK") or os.path.join(os.path.expanduser("~"), "emsdk")
    emsdk_env = os.environ.get("EMSDK_ENV") or os.path.join(emsdk_root, "emsdk_env.bat")
    if force and obj.exists():
        shutil.rmtree(obj)
    obj.mkdir(parents=True, exist_ok=True)
    # Largest files first: module_<name>.cpp (function + symbol tables) is by far the biggest TU, so start it early
    # instead of making it the long pole after every shard has finished.
    files = sorted(src.glob("*.cpp"), key=lambda f: (-f.stat().st_size, f.name))
    if not files:
        print("no .cpp files in", src); return 1

    if os.path.exists(emsdk_env):
        raw_env = subprocess.run(f'call "{emsdk_env}" >nul 2>&1 && set', shell=True, capture_output=True, text=True)
        raw_out = raw_env.stdout
    else:
        raw_out = ""
    env = {}
    for k, v in os.environ.items():
        env[k.upper()] = v
    for line in raw_out.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            if k:
                env[k.upper()] = v
    emxx = shutil.which("em++", path=env.get("PATH", "")) or os.path.join(emsdk_root, "upstream", "emscripten", "em++.exe")
    if not emxx or not pathlib.Path(emxx).exists():
        print("em++ not found; set EMSDK or EMSDK_ENV to your Emscripten SDK"); return 1
    extra_flags = extra.split() if extra else []
    # Hot main shards that run on the game's job-worker threads are compiled with an inlined single-chunk guest
    # memory fast path (-DNX_INLINE_MEM): the worker threads are lock/convoy partners of the main thread, and inlining
    # these five shards cut worker CPU enough to lift dense frames from ~15.5 to ~19-20 fps and free page/GPU time.
    inline_names = set()
    shard_list = repo / "web" / "c1" / "inline_mem_shards.txt"
    if shard_list.exists():
        # Entries are shard stems (main merge, used when compiling lift-main-sites) or "module:stem" (e.g. sdk:c_003d)
        # for the other lifted modules. Job-worker-time shards of both main and sdk get the inline guest-memory fast path.
        want_module = "lift-main-sites" if src.name == "lift-main-sites" else src.name
        for x in shard_list.read_text(encoding="utf-8").split():
            x = x.strip()
            if not x or x.startswith("#"):
                continue
            if ":" in x:
                mod, stem = x.split(":", 1)
                if mod == want_module:
                    inline_names.add(stem)
            elif src.name == "lift-main-sites":
                inline_names.add(x)

    def compile_one(f: pathlib.Path):
        o = obj / (f.stem + ".o")
        if o.exists() and o.stat().st_size > 0 and not force:
            return (f.name, 0.0, True, o.stat().st_size, "")
        shard_flags = ["-DNX_INLINE_MEM"] if f.stem in inline_names else []
        cmd = [
            emxx, "-std=c++20", "-O3", "-msimd128", "-fno-exceptions", "-fno-rtti", "-fno-strict-aliasing", "-ffp-contract=off",
            "-sMEMORY64=1", "-pthread", "-DNX_GUEST_PAGED", "-DNX_INLINE_INDIRECT", *shard_flags, *extra_flags,
            f"-I{inc}", "-c", str(f), "-o", str(o),
        ]
        t0 = time.time()
        p = subprocess.run(cmd, capture_output=True, text=True, env=env)
        err = (p.stdout + p.stderr)[-1200:]
        if p.returncode != 0 and "-msimd128" in cmd:
            # LLVM/WebAssembly backend bug (e.g. "Cannot select ... CONVERT_LOW_S" in auto-vectorized code): first retry
            # with the auto-vectorizers off (keeps the explicit SIMD intrinsics in neon.h), then fall back to a scalar
            # build without SIMD if that still fails. Either way the shard links with the SIMD ones.
            note = err.splitlines()[-1][:120] if err else ""
            p2 = subprocess.run(cmd + ["-fno-vectorize", "-fno-slp-vectorize"], capture_output=True, text=True, env=env)
            if p2.returncode == 0 and o.exists():
                print(f"no-vectorize-fallback {f.name}: {note}", flush=True)
            else:
                cmd3 = [a for a in cmd if a != "-msimd128"]
                p2 = subprocess.run(cmd3, capture_output=True, text=True, env=env)
                if p2.returncode == 0 and o.exists():
                    print(f"scalar-fallback {f.name}: {note}", flush=True)
            p = p2
            err = (p2.stdout + p2.stderr)[-1200:]
        if p.returncode == 0 and o.exists():
            o.touch()
        return (f.name, time.time() - t0, p.returncode == 0, o.stat().st_size if o.exists() else 0, err)

    t0 = time.time()
    done = 0
    total_bytes = 0
    failures = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as ex:
        for name, secs, ok, size, err in ex.map(compile_one, files):
            done += 1
            total_bytes += size
            if not ok:
                failures.append((name, err))
                print(f"FAIL {name}: {err}", flush=True)
            if done % 10 == 0 or done == len(files):
                print(f"[{done}/{len(files)}] elapsed={time.time()-t0:.0f}s objects={total_bytes/1048576:.1f} MB", flush=True)
    print(f"LIFTED_COMPILE_DONE src={src} obj={obj} elapsed={time.time()-t0:.1f}s failures={len(failures)} objects={total_bytes/1048576:.1f} MB", flush=True)
    return 1 if failures else 0

if __name__ == "__main__":
    sys.exit(main())
