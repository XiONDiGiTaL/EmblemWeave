# MinGW-w64 feasibility for removing Visual Studio and the Windows SDK

> **Historical decision record (reviewed 2027-01-01).** This page records the analysis and decision at the time it was written. Current status lives in [STATUS.md](STATUS.md), [PLATFORMS.md](PLATFORMS.md), and [ROADMAP.md](ROADMAP.md); where this page and those disagree, those win.

## Verdict

A fully portable MinGW-w64 build is **not a drop-in replacement** for the current Windows toolchain. The developer build
from a source checkout stays on LLVM `clang-cl` + `lld-link` with Visual Studio C++ headers/libraries and the Windows SDK.
Player builds no longer compile the engine at all: release packages carry the runtime (`weavecore.dll`) compiled at release
time, and `game-build/release/weavecore_build.py --emblemweave` compiles only the lifted game code with the managed Zig
compiler (`zig c++ -target x86_64-windows-gnu`) against the prebuilt runtime import library. The launcher carries LLVM,
CMake, Ninja, NASM and Python for source builds; Visual Studio C++ Build Tools and the Windows SDK remain external only
there.

The rest of this page records the known blockers and the isolated experimental configuration. No MinGW build has been
validated: neither MinGW-w64 nor llvm-mingw is part of the supported toolchain, so there is no compile or gameplay
result to claim.

## Compatibility review

- `engine/weavecore/recomp/cmake/clang-cl.cmake` and `NxRecomp.cmake`.
- `engine/weavecore/runtime/CMakeLists.txt` and `runtime/cmake/*.cmake`.
- `engine/weavecore/game-build/weavecore/CMakeLists.txt`.
- Windows-only runtime sources (`src/diag`, `src/services`, `src/gfx`) and `#pragma comment(lib, ...)` uses.
- `apps/emblemweave/src/toolchain.rs`, `deps.rs`, `portable.rs` and `toolchain_manager.rs`.
- `docs/LINUX_BUILD_PIPELINE.md` and `docs/LINUX.md` for the existing POSIX port.

## Current build facts that block a MinGW swap

### 1. CMake and compiler flags are built around the MSVC frontend

- `recomp/cmake/clang-cl.cmake` hard-codes `clang-cl.exe`, `lld-link.exe`, `llvm-rc.exe`, `llvm-mt.exe`, and sets
  `CMAKE_MSVC_RUNTIME_LIBRARY` to static `/MT`.
- `recomp/cmake/NxRecomp.cmake` uses `if(MSVC)` for the lifted C++ flags (`/O2`, `/w`, `/EHs-c-`, `/GR-`, `/GS-`,
  `/clang:-ffp-contract=off`, `-mcx16`). Its `else()` branch emits Linux/POSIX flags and assumes a non-Windows ELF
  target unless a new Windows-GNU branch is added.
- `runtime/CMakeLists.txt` uses `CMAKE_CXX_COMPILER_FRONTEND_VARIANT STREQUAL "MSVC"` for warning and exception flags
  (`/EHsc`, `/W3`, `/wd4100`). A MinGW/clang `--target=x86_64-w64-windows-gnu` build enters the `GNU|Clang` branch and
  receives Linux-only flags and `_GNU_SOURCE`.
- `game-build/weavecore/CMakeLists.txt` uses `if(MSVC)` for link options (`/MAP`, `/STACK`, `/HIGHENTROPYVA`, `/OPT:REF`,
  `/OPT:ICF`) and the `.rc` resource compiler. A MinGW build needs `windres`/`llvm-rc` handling and equivalent linker
  flags (`-Wl,--stack,...`, map/ICF options, manifest resource).

### 2. MSVC-only headers and pragmas in the runtime

The runtime uses Microsoft C++ and Win32 toolchain assumptions directly:

- `#pragma comment(lib, ...)` in `runtime/src/diag/symbols.cpp`, `runtime/src/gfx/extras/temporal_dlss.cpp`,
  `runtime/src/gfx/extras/win_display.cpp`, `runtime/src/gfx/extras/win_display_state.cpp`, and
  `runtime/src/gfx/nvn/nvn_cmdq.cpp`. GNU-style linkers ignore these; every library must become an explicit
  `target_link_libraries` entry for MinGW.
- `runtime/src/gfx/extras/win_display.cpp` includes `<wrl/client.h>` for `Microsoft::WRL::ComPtr`. MinGW-w64 does not
  provide the full MSVC WRL surface, so these COM pointers need a portable wrapper or raw `IUnknown` handling.
- Crash symbolization uses DbgHelp (`dbghelp.h`, `dbghelp.lib`) and expects MSVC CodeView/PDB debug information.
  MinGW emits DWARF or PE/COFF without PDBs by default; stack traces and symbolized crash reports would need a separate
  symbolizer.
- Win32-only services link against XAudio2, WASAPI, DXGI, DbgHelp, Wintrust, Crypt32, `synchronization.lib`,
  `comctl32`, `uxtheme`, `dwmapi`, `ole32`, `shell32`, `user32`, `psapi`, `shlwapi`, and others. Many exist as import
  libraries in mingw-w64, but headers such as `xaudio2.h` and `synchronization.lib` usage must be checked per compiler.

### 3. ABI and prebuilt dependencies

- The engine builds with the static MSVC runtime (`/MT`) so players need no Visual C++ Redistributable. MinGW uses its
  own CRT (`msvcrt`/UCRT) and libgcc/libstdc++ or compiler-rt; mixing objects and static libraries built for MSVC with
  MinGW is not supported.
- `runtime/cmake/media_deps.cmake` takes libvpx from a vcpkg `x64-windows-static` install, which is MSVC ABI and `/MT`.
  A MinGW build would need libvpx built from source with MinGW or must disable `NXRT_LIBVPX` (losing host VP9/VP8
  movie decoding).
- SDL3, zstd, ImGui, Vulkan-Headers, volk and VMA are built from source and are the easiest part to port. dav1d uses
  NASM and works with either ABI once its target is configured.
- The lifted game libraries are COFF static archives. They must be rebuilt with the same ABI and target as the runtime;
  a MinGW experiment cannot link the existing MSVC-built lift.

### 4. Launcher and dependency management assumptions

- `apps/emblemweave/src/toolchain.rs` probes `vswhere`, MSVC toolsets and the Windows SDK, and requires them before a developer/source build. `apps/emblemweave/src/deps.rs` registers Visual Studio and the Windows SDK as source-build-only rows; release player builds use the prebuilt runtime and Zig.
- `apps/emblemweave/src/portable.rs` downloads LLVM's `x86_64-pc-windows-msvc` archive and `clang-cl.cmake` is wired to
  `NX_LLVM`/`clang-cl.exe`. A MinGW path would need a second pinned toolchain family, a different CMake toolchain file,
  and a separate detection and repair path.
- The resource compiler in `game-build/weavecore/CMakeLists.txt` deliberately prefers LLVM's `llvm-rc.exe` because the
  Windows SDK `rc.exe` hung on the preprocessed resource. A MinGW build must confirm `windres` or `llvm-rc` behavior with
  the same `.rc` file and manifest.

## Isolated experimental configuration

The experiment is kept out of production configuration in
`engine/weavecore/tools/experiments/mingw/windows-gnu.experimental.cmake`. It requires an explicitly installed
MinGW-w64 or llvm-mingw compiler and does not change the launcher or the default build.

Example on a machine where the experiment is being developed:

```powershell
$env:MINGW_CC  = 'C:\llvm-mingw\bin\clang.exe'
$env:MINGW_CXX = 'C:\llvm-mingw\bin\clang++.exe'
$env:MINGW_RC  = 'C:\llvm-mingw\bin\llvm-rc.exe'
cmake -S engine/weavecore/game-build/weavecore -B build/mingw-experiment -G Ninja `
  -DCMAKE_TOOLCHAIN_FILE=engine/weavecore/tools/experiments/mingw/windows-gnu.experimental.cmake `
  -DCMAKE_BUILD_TYPE=Release
```

Expect this command to fail at the current blockers listed above. The next useful experiment is intentionally narrow:

1. Add Windows-GNU compiler/link flag branches and explicit system libraries instead of `#pragma comment(lib)`.
2. Replace WRL `ComPtr` in `win_display.cpp` with a small COM pointer wrapper.
3. Build `nxrt` and `fortunesweave_link_check` only, with `NXRT_LIBVPX=OFF`, `NXRT_DAV1D=ON`, `NXRT_BUILD_GFX=OFF` first.
4. Then enable the graphics shell and test SDL3, Vulkan, ImGui and XAudio2.
5. Only after a successful build, validate the actual game: title scene, audio, cutscenes, controller input, mods,
   save loading, normal shutdown and a second launch.
6. Compare binary size, build time and frame rate against the MSVC/clang-cl build before considering a production switch.

Until those steps pass, Visual Studio C++ Build Tools and the Windows SDK stay required for the developer build from a
source checkout, and the launcher keeps guiding the user to the exact missing component instead of presenting an untested
MinGW path. Release packages do not need them: their prebuilt runtime and Zig player build are the supported route for
players.
