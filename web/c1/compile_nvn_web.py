#!/usr/bin/env python3
"""Compile the NVN front end (the api_*.cpp entry points, no-GPU stub back end, pure helpers) for the
paged wasm64 runtime.

The NVN entry points run in Chrome through the same HLE thunks as native; on wasm the GPU back end is the
stub (`nvn_gpu_stub.cpp`) until the WebGPU back end replaces it. Pointers crossing a thunk are translated
through the 64 KiB page table (`nvn_web_mem.h`), decoded structs / guest texel memory use guest accessors, and
C++ exceptions use the wasm EH ABI (`-fwasm-exceptions`) so guest thread exit unwinds correctly.

Outputs `work/web-c1/nvn-web-obj/*.o` (linked by `run_nxrt_lifted_boot.ps1`).
Usage: compile_nvn_web.py [--jobs N] [--force]
"""
import concurrent.futures
import os
import pathlib
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.request

VOLK_URL = "https://raw.githubusercontent.com/zeux/volk/vulkan-sdk-1.4.363.0/volk.h"
VK_HEADERS_URL = "https://github.com/KhronosGroup/Vulkan-Headers/archive/refs/tags/vulkan-sdk-1.4.363.0.tar.gz"

NVN_SOURCES = [
    "api_blend_color", "api_builders", "api_cmd_state", "api_cmd_work", "api_cmdbuf", "api_depth_poly_ms",
    "api_device", "api_memory", "api_program", "api_sampler", "api_texture", "api_texture_builder", "api_vertex",
    "nvn_loader", "nvn_abi", "nvn_objects", "nvn_gpu_webgpu", "nvn_format", "nvn_texture_layout", "nvn_shaders",
    "nvn_spirv_patch", "nvn_cmd_handles", "nvn_enums", "nvn_register", "nvn_texture_registry", "nvn_texdata",
    "nvn_texup", "nvn_tex_patch", "nvn_astc_alpha", "nvn_tex_edit", "nvn_tex_override", "api_dlss",
]

# ASTC -> BC7 transcoder (tools/textures, portable C++ variants) built from source for wasm: real a2b + ARM astcenc decoder + bc7e C++.
A2B_ASTC_FILES = [
    "averages_and_directions", "block_sizes", "color_quantize", "color_unquantize", "compress_symbolic", "compute_variance",
    "decompress_symbolic", "diagnostic_trace", "entry", "find_best_partitioning", "ideal_endpoints_and_weights", "image",
    "integer_sequence", "mathlib", "mathlib_softfloat", "partition_tables", "percentile_tables", "pick_best_endpoint_format",
    "quantization", "symbolic_physical", "weight_align", "weight_quant_xfer_tables",
]


def ensure_vulkan_headers(work: pathlib.Path) -> None:
    volk = work / "volk.h"
    vkh = work / "vulkan-headers"
    if not volk.exists():
        print("fetching volk.h ...", flush=True)
        urllib.request.urlretrieve(VOLK_URL, volk)
    if not (vkh / "include" / "vulkan" / "vulkan.h").exists():
        print("fetching Vulkan-Headers ...", flush=True)
        tgz = work / "vkheaders.tar.gz"
        urllib.request.urlretrieve(VK_HEADERS_URL, tgz)
        tmp = work / "vkheaders-extract"
        if tmp.exists():
            shutil.rmtree(tmp)
        tmp.mkdir(parents=True)
        with tarfile.open(tgz) as tf:
            tf.extractall(tmp)
        src = next(tmp.glob("Vulkan-Headers-*"))
        if vkh.exists():
            shutil.rmtree(vkh)
        shutil.move(str(src), str(vkh))
        shutil.rmtree(tmp)
        tgz.unlink()


def main() -> int:
    args = sys.argv[1:]
    jobs = 8
    force = False
    prof = False
    i = 0
    while i < len(args):
        if args[i] == "--jobs" and i + 1 < len(args):
            jobs = int(args[i + 1]); i += 2
        elif args[i] == "--force":
            force = True; i += 1
        elif args[i] == "--prof":
            prof = True; i += 1
        else:
            print("unknown argument", args[i]); return 2
    repo = pathlib.Path(__file__).resolve().parents[2]
    work = repo / "work" / "web-c1"
    work.mkdir(parents=True, exist_ok=True)
    ensure_vulkan_headers(work)
    out = work / "nvn-web-obj"
    out.mkdir(parents=True, exist_ok=True)
    nvn = repo / "engine/fefw-recomp/runtime/src/gfx/nvn"
    emsdk_root = os.environ.get("EMSDK") or os.path.join(os.path.expanduser("~"), "emsdk")
    emsdk_env = os.environ.get("EMSDK_ENV") or os.path.join(emsdk_root, "emsdk_env.bat")
    if os.path.exists(emsdk_env):
        raw = subprocess.run(f'call "{emsdk_env}" >nul 2>&1 && set', shell=True, capture_output=True, text=True)
        raw_out = raw.stdout
    else:
        raw_out = ""
    env = {k.upper(): v for k, v in os.environ.items()}
    for line in raw_out.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            if k:
                env[k.upper()] = v
    emxx = shutil.which("em++", path=env.get("PATH", "")) or os.path.join(emsdk_root, "upstream", "emscripten", "em++.exe")
    if not emxx or not pathlib.Path(emxx).exists():
        print("em++ not found; set EMSDK or EMSDK_ENV to your Emscripten SDK"); return 1
    inc = [
        repo / "engine/fefw-recomp/runtime/include",
        repo / "engine/fefw-recomp/recomp/include",
        repo / "engine/fefw-recomp/runtime/src/gfx",
        repo / "engine/fefw-recomp/runtime/src/gfx/nvn",
        repo / "engine/fefw-recomp/runtime/src/gfx/nvn/third_party",
        repo / "engine/fefw-recomp/tools/tiling/include",
        repo / "engine/fefw-recomp/tools/textures/include",
        work / "cmake-runtime64/_deps/sdl3-src/include",
        work / "cmake-runtime64/_deps/zstd-src/lib",
        work / "vulkan-headers/include",
        work,
    ]
    srcs = [nvn / (n + ".cpp") for n in NVN_SOURCES]
    srcs += [repo / "web/c1/nvn_web_shim.cpp", repo / "engine/fefw-recomp/tools/tiling/src/tegra_tiling.cpp",
             repo / "engine/fefw-recomp/runtime/src/gfx/nvn/nvn_bc1.cpp"]
    tex = repo / "engine/fefw-recomp/tools/textures"
    astc = tex / "third_party/astc-encoder/Source"
    astc_defs = ["-DA2B_BC7E_CPP", "-DA2B_ASTC_STATIC", '-DA2B_ASTC_STATIC_ISA="static"', "-DASTCENC_DECOMPRESS_ONLY",
                 "-DASTCENC_NEON=0", "-DASTCENC_SVE=0", "-DASTCENC_SSE=0", "-DASTCENC_AVX=0", "-DASTCENC_POPCNT=0",
                 "-DASTCENC_F16C=0", "-DASTCENC_X86_GATHERS=0"]
    jobs_list = [dict(src=s, defs=[], incs=[], extra=[]) for s in srcs]
    jobs_list.append(dict(src=tex / "src/a2b.cpp", defs=astc_defs, incs=[tex / "include", tex / "src", astc], extra=["-w"]))
    jobs_list.append(dict(src=tex / "src/bc7e_cpp.cpp", defs=[], incs=[tex / "src"], extra=["-w"]))
    jobs_list.append(dict(src=repo / "web/c1/bc7e_cpp_web_dispatch.cpp", defs=[], incs=[tex / "src"], extra=[]))
    for f in A2B_ASTC_FILES:
        jobs_list.append(dict(src=astc / ("astcenc_%s.cpp" % f), defs=astc_defs, incs=[astc], extra=["-w"]))
    stale = out / "nvn_gpu_stub.o"
    if stale.exists():
        stale.unlink()    # replaced by nvn_gpu_webgpu.o; run_nxrt_lifted_boot.ps1 links every .o in this folder
    stale = out / "nvn_a2b_off.o"
    if stale.exists():
        stale.unlink()    # replaced by the real astc2bc7 sources

    def comp(job):
        src = job["src"]
        o = out / (src.stem + ".o")
        if not force and o.exists() and o.stat().st_size > 0 and o.stat().st_mtime >= src.stat().st_mtime:
            return src.name, 0, "", True
        cmd = [emxx, "-std=c++20", "-O3", "-msimd128", "-fwasm-exceptions", "-fno-rtti", "-fno-strict-aliasing",
               "-ffp-contract=off", "-sMEMORY64=1", "-pthread", "-DNX_GUEST_PAGED"] + (["-DNX_WEB_PROF=1"] if prof else []) + job["defs"] + \
              ["--use-port=emdawnwebgpu"] + [f"-I{d}" for d in inc] + [f"-I{d}" for d in job["incs"]] + job["extra"] + \
              ["-c", str(src), "-o", str(o)]
        p = subprocess.run(cmd, capture_output=True, text=True, env=env)
        return src.name, p.returncode, (p.stdout + p.stderr)[-1500:], False

    t0 = time.time()
    fails = 0
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as ex:
        for name, rc, err, skipped in ex.map(comp, jobs_list):
            if rc != 0:
                fails += 1
                print("FAIL", name); print(err[:1200])
            elif not skipped:
                print("ok  ", name)
    print(f"COMPILE NVN WEB DONE: {len(jobs_list)} sources, {fails} failures, {time.time() - t0:.1f}s -> {out}")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
