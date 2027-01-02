# Building from source

For development. Players should use the zip on the Releases page instead. You need:

- Visual Studio 2022 Build Tools or newer, with "Desktop development with C++" (found with vswhere)
- LLVM 23 or newer (`clang-cl`), in `C:\Program Files\LLVM\bin`, or named by `NX_LLVM` (its bin folder) or `NX_TOOLCHAIN` (a folder with `llvm\bin`)
- CMake 3.25+, Ninja, Git, [uv](https://docs.astral.sh/uv/) (it fetches Python 3.13), .NET 10 SDK, PowerShell 7 (or Windows PowerShell)
- optional: NASM 2.14+ (faster movie decoding; on PATH, or `NX_TOOLCHAIN\bin`), sccache

## By hand, from a clean checkout

From the repository root, in a normal command prompt (the scripts set up the Visual Studio environment themselves):

```
:: 1. Python environment
uv venv tools\.venv --python 3.13
uv pip install --python tools\.venv -r recomp\requirements.txt

:: 2. your dump's ExeFS into game\dump\exefs (main written uncompressed; the dump itself is only read)
tools\.venv\Scripts\python -I tools\nso\prepare_exefs.py --exefs <dump-folder>\updates\131072\exefs

:: 3. lift and compile the six modules into work\build\weavecore
::    (NX_JOBS = compile processes; EmblemWeave chooses from CPU and free RAM, a direct call uses CPUs - 2, at most 16)
recomp\scripts\build_game.cmd fortunesweave

:: 4. texture transcoder sources (optional, recommended), then weavecore.exe
pwsh -File tools\textures\scripts\fetch_third_party.ps1
pwsh -File game-build\scripts\build_weavecore.ps1

:: 5. the shader translator: the pinned sources, then the harness
git clone --filter=blob:none --no-checkout https://git.ryujinx.app/ryubing/ryujinx.git work\refs\ryubing
git -C work\refs\ryubing checkout a82350bb774f70fcbd41c9987bf67a3775409963
pwsh -File tools\shaders\scripts\setup_ryujinx.ps1 -Ryubing work\refs\ryubing
dotnet build tools\shaders\harness\SpirvHarness.csproj -c Release

:: 6. the shaders of your romfs, translated to SPIR-V
tools\.venv\Scripts\python -I tools\shaders\ampere\extract_corpus.py --romfs <dump-folder>\updates\131072\romfs ^
    --main game\dump\exefs\main --exefs game\dump\exefs --out work\shaders\corpus --jobs 8
dotnet tools\shaders\build\bin\Release\net10.0\spirv_harness.dll --batch work\shaders\corpus --out work\shaders\spirv --jobs 8
tools\.venv\Scripts\python -I tools\shaders\scripts\validate_cache.py ^
    --cache work\shaders\spirv --spirv-val "%VULKAN_SDK%\Bin\spirv-val.exe" --jobs 8
```

The validation command checks every emitted `.spv` and fails on a missing,
extra, invalid, or duplicate module; it is not a sampling step.

Then make a run folder with a `emblemweave.ini` and start `weavecore.exe` there:

```ini
[log]
path = weavecore.log
[fs]
exefs = <engine-checkout>/game/dump/exefs
romfs = <dump-folder>/updates/131072/romfs
save_dir = save
[nvn]
shader_cache = <engine-checkout>/work/shaders/spirv
bc7_cache = <engine-checkout>/work/bc7_cache
[dlss]
upscaler = taau
[fortunesweave]
fps60 = 1
output = 1440p
render_ratio = 1.0
```

The toolchain can live anywhere: `NX_LLVM` (clang-cl's folder) for the lift, `NX_LLVM_BIN`, `NX_CMAKE_BIN`, `NX_NINJA_BIN`, `NX_VCVARS`
or one `NX_TOOLCHAIN` folder for the runtime (see `runtime\scripts\env.cmd`), and `-DNXRT_NASM=<nasm.exe>` for NASM.

Runtime tests: `pwsh -File runtime\scripts\build.ps1 -Test`.

FSR 4.1.2 / 3.1 and FSR 3 frame generation in a source build: put AMD's DLLs in `upscalers\fsr` next to `weavecore.exe` or in the run folder (or name the folder in
`[upscale] fsr_dll`): `amd_fidelityfx_upscaler_vk.dll` and `amd_fidelityfx_loader_vk.dll` from `Kits/FidelityFX/signedbin` of the
[FSR SDK](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK) tag v2.4.0 for upscaling, and `amd_fidelityfx_vk.dll` from
`PrebuiltSignedDLL` of tag v1.1.4 for frame generation. `game-build\scripts\make-release.ps1` downloads the same files (sha256 and AMD
signature checked) into the release package; they are never committed.

## Repository layout

| Folder | What |
|---|---|
| `recomp/` | nxrecomp, the AArch64 to C++ lifter (Python), its CMake glue and the per-game config (`recomp/games/fortunesweave`) |
| `runtime/` | the host runtime: kernel and services, NVN2 on Vulkan, audio, input, movies (`runtime/games/fortunesweave`: this game's hooks) |
| `game-build/` | builds `weavecore.exe` from the runtime and the lifted libraries |
| `tools/` | `nso/` (dump preparation), `shaders/` (Maxwell/Ampere shader translator), `textures/` (ASTC to BC7), `tiling/` |

Generated files stay in `game/` and `work/`, which are git-ignored and must never be committed.
