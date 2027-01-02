# System requirements

| Component | Requirement |
| --- | --- |
| Operating system | Windows 10/11 x86-64 or Linux x86-64. Windows x86-64 and native Linux x86-64 are official distribution targets; EmblemWeave 0.1.48 plans the Windows package and the Linux x86-64 AppImage. macOS is unsupported. See [platform status](PLATFORMS.md). |
| Graphics | A GPU with a Vulkan 1.3 driver. Upscalers are optional and need their vendor files (see [Upscaling](USAGE.md#upscaling)) |
| Processor | x86-64 with SSE4.2, POPCNT and CMPXCHG16B: Intel Nehalem (2008) or AMD Bulldozer (2011) and newer. FMA3 + AVX (Intel Haswell 2013, AMD Piledriver 2012) get the faster build |
| Memory | 8 GB minimum, 16 GB recommended |
| Storage | About 30 GB for the extracted game data, plus space for build output |
| Game | Your own legally obtained copy of *Fire Emblem: Fortune's Weave* |

The engine builds the game's lifted code for one of three processor targets. The launcher probes the CPU and chooses:
`v3` (AVX2 + BMI2 + FMA3) on newer processors, `fma` (FMA3 + AVX) where AVX2/BMI2 are unavailable, or `compat`
(SSE4.2 + POPCNT, with `fma`/`fmaf` as correctly rounded library calls). Sandy Bridge, Ivy Bridge and Xeon E5 v1/v2 fall in
the `compat` group. A processor without SSE4.2, POPCNT or CMPXCHG16B (Core 2, Phenom II and older) cannot run the game: the
launcher refuses to build for it, and an existing build moved to such a PC stops with exit code 4 and a message naming the
missing features in `weavecore_fatal.txt` instead of an illegal-instruction crash. The Diagnostics page shows the brand, the
detected instruction sets and the target the next build will use.

On Windows, release packages carry the prebuilt game runtime (`weavecore.dll`, compiled when the release was made) and the
launcher downloads, verifies and manages its pinned Zig compiler and Python automatically. A player builds the game
from their dump without installing Visual Studio, the Windows SDK, LLVM, CMake, Ninja or NASM. Visual Studio C++
Build Tools and the Windows SDK are needed only by a developer build from a source checkout (the rows marked "source
builds only" below); that build uses the carried LLVM, CMake, Ninja and NASM toolchain and the pinned CMake source
archives. The dependency table below is the Windows detection matrix; it does not apply to Linux. On Linux, the Requirements page
checks the native clang/CMake/Ninja toolchain, the launcher provisions Python automatically, and the page manages
supported user-local and system dependencies through the distribution package manager. See
[Linux build requirements](LINUX_BUILD.md).

The launcher prepares its ZBIC decoder and other Python packages automatically on both platforms: it creates a
managed environment at `{data}/tools/pyenv` from the package's `SHA256SUMS`-verified wheels or from the pinned
`zbic` wheel (size and SHA-256 checked), tests imports and a ZBIC compress/decompress roundtrip in a staging folder,
then swaps it in. On Linux, if no system Python 3.10+ with `venv` is usable, it downloads a pinned
python-build-standalone CPython 3.12.16 runtime to `{data}/tools/python`. No manual Python, pip or `zbic` install is
needed; `EmblemWeave --provision-status` and `logs/dependencies.log` show the state and the details.

<!-- requirements:start -->
| Dependency | Needed for | Version | Missing it |
| --- | --- | --- | --- |
| Game runtime | Build the game | any | weavecore.dll and its import library, compiled when the release was made and shipped in the release zip. The launcher copies it beside weavecore.exe after a player build, so nothing is compiled against Visual Studio or the Windows SDK. |
| Zig compiler (player build) | Build the game | 0.17.0 | `EmblemWeave downloads Zig 0.17.0 into engine\weavecore\tools and checks its pinned SHA-256 automatically; no separate install is needed.` |
| Visual Studio C++ tools | Build the game (source builds only) | 2022 (17) or newer | `winget install --id Microsoft.VisualStudio.2022.BuildTools --exact --source winget --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended" --accept-package-agreements --accept-source-agreements` |
| Windows 10/11 SDK | Build the game (source builds only) | 10.0 | `Add Windows 11 SDK under Individual components in the Visual Studio Installer, or install the standalone SDK, then press Check again.` |
| LLVM (clang-cl and lld-link) | Build the game (source builds only) | 23 | `winget install --id LLVM.LLVM --exact --source winget --accept-package-agreements --accept-source-agreements` |
| CMake | Build the game (source builds only) | 3.25 | `winget install --id Kitware.CMake --exact --source winget --accept-package-agreements --accept-source-agreements` |
| Ninja | Build the game (source builds only) | any | `winget install --id Ninja-build.Ninja --exact --source winget --accept-package-agreements --accept-source-agreements` |
| NASM | Build the game (source builds only) | 2.14 | `winget install --id NASM.NASM --exact --source winget --accept-package-agreements --accept-source-agreements` |
| Git | Build the game (optional) | any | `winget install --id Git.Git --exact --source winget --accept-package-agreements --accept-source-agreements` |
| PowerShell 7 | Build the game (optional) | 7 | `winget install --id Microsoft.PowerShell --exact --source winget --accept-package-agreements --accept-source-agreements` |
| uv | Build the game (optional) | any | `winget install --id astral-sh.uv --exact --source winget --accept-package-agreements --accept-source-agreements` |
| .NET 10 SDK | Build the game (only without the bundled translator) | 10 | `winget install --id Microsoft.DotNet.SDK.10 --exact --source winget --accept-package-agreements --accept-source-agreements` |
| .NET runtime | Shaders (optional) | 10 | Only runs a translator that was built here without being published as one executable. The bundled one carries its own runtime. |
| Shader translator | Shaders | any | Turns the game's shaders into SPIR-V. The release zip carries it, published with its own .NET runtime. |
| Python | Decode, Build the game | 3.9 | `The launcher downloads and installs its own Python 3.12 automatically when needed; no separate Python install is required.` |
| zbic (Python package) | Decode, Build the game | 1.0.1 | `The launcher downloads and installs zbic automatically into its managed Python environment, verifies the wheel's SHA-256, and tests a compress/decompress roundtrip.` |
| C compiler | Recompilation (optional) | any | `Only the launcher's experimental recompiler (ew-lift) uses a C compiler; the game build uses managed Zig in release-player builds or clang-cl in developer source builds. Install zig or clang only to run the experimental pipeline.` |
<!-- requirements:end -->

The .NET 10 SDK is **not** needed for normal packaged use: release packages carry the shader translator published
with its own runtime. The native Linux build uses the Linux ELF translator from `tools/shaders/prebuilt/<platform>/`
or publishes it from source when needed. A Steam Deck can use the native Linux package; Steam Deck gameplay is
confirmed by a player report for the 0.1.47 Linux release (issue #7, 18 December 2026). The Windows-through-Proton
route is optional compatibility mode, not a requirement. See [Steam Deck guidance](STEAMDECK.md).

To build the launcher from source you also need the tools listed in [Building from source](BUILDING.md#building-from-source).
