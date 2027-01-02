# Troubleshooting

What EmblemWeave needs, and what the launcher means when it stops.

## What it needs

| Need | When | Where it comes from |
| --- | --- | --- |
| Your game files | Game Setup, always | Your own copy of *Fire Emblem: Fortune's Weave*: the base game and its update, a plaintext `.nup`, `.nx`, `.nsp` or `.xci` package, or a folder holding the extracted ExeFS and RomFS |
| A decoded `main` module | Recompilation, always, even when `main` is already uncompressed | **Game Setup > Decode main module**: the launcher writes `text.bin`, `rodata.bin` and `data.bin` to its work folder (`<data>/work/decoded/main`; see the data-root note under [Where the evidence is](#where-the-evidence-is)). It uses its managed Python environment and the `zbic` package; the dump is only read |
| A C compiler | Recompilation only, for the verification stage | `ziglang` (`pip install ziglang`, used as `zig cc`) or LLVM's `clang`, found on `PATH` or in its usual install folder (`C:\Program Files\LLVM\bin`, or the clang Visual Studio installs). Without one the pipeline still lifts the game; it skips the native check |
| A Vulkan 1.3 driver | Play | Your graphics driver. The engine presents through Vulkan and has no other renderer |
| Disk space | Everywhere | About 30 GB for the decoded data, plus build output in the engine checkout |

## Tools for building the game

Only **Overview > Build the game** needs these. A release package player build needs just the prebuilt runtime, the managed Python environment and Zig; the rows marked **source builds only** apply to a developer checkout. Each row is one entry of the launcher's dependency registry: the Requirements page, this table and the pre-build check read the same definition, so they cannot disagree. A bundled translator is not a dependency: the release carries it with its own runtime, and the .NET SDK row applies only to a build that compiles the translator from source.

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

`EmblemWeave.exe --check-toolchain` runs the same checks in a console (exit 0 ready, 1 missing something, 2 the check
itself could not run), and `EmblemWeave.exe --print-requirements` prints the table above.

A release zip carries the prebuilt game runtime in `engine/weavecore/tools/build/` and downloads the pinned Zig
compiler automatically. In that package the `Game runtime` and `Zig compiler (player build)` rows are what the player
build needs; on the Requirements page `Visual Studio C++ tools`, `Windows 10/11 SDK`, `LLVM (clang-cl and lld-link)`,
`CMake`, `Ninja` and `NASM` show as Not needed and are only checked in a source checkout without the prebuilt runtime.
In a release install `--check-toolchain` lists only the player rows and prints the player build receipt; it does not
probe or report Visual Studio, the Windows SDK or the other source-only tools.

### `winget` stops with a certificate error on a debloated Windows image

Windows images that had components removed to slim them down ("debloated" builds) usually leave `winget`'s
`msstore` source unable to reach the Store. Its pinned certificate check then fails with `0x8a15005e`
(`APPINSTALLER_CLI_ERROR_PINNED_CERTIFICATE_MISMATCH`) before anything downloads, whichever `--id` asks for it:

    Failed when searching source: msstore
    An unexpected error occurred while executing the command:
    0x8a15005e : The server certificate did not match any of the expected values.

An install carries on with the packages the working `winget` source found, then asks for `--source` to choose one.
Winget versions word the first line differently (`Failed when opening source(s); try the 'source reset' command if
the problem persists.` appears as well); `0x8a15005e` with that sentence is the part to match. The community
`winget` source does not go through the Store, so name it and the same line works:

    winget install --id LLVM.LLVM --exact --source winget --accept-package-agreements --accept-source-agreements

Every install line the launcher shows and runs names `--source winget` for that reason, so **Overview > Install the
missing build tools** works on such an image too. If a launcher's line does not show the flag, add it and run that
line by hand, then press **Check again** on Requirements (or restart the launcher): an installer's `PATH` change is
only read by a new process. If the Store source is never used on this PC, `winget source remove msstore` drops it
for good; `winget source reset --force` puts the default sources back.

### NASM is installed but the launcher says it is missing

The NASM check looks on the build's `PATH` and in the folders NASM's installer, winget, Chocolatey, Scoop and the common
manual layouts use. `EmblemWeave.exe --check-toolchain` prints every executable name and folder it tried, plus the path
where it found NASM and the version it read. If the folder holding `nasm.exe` is not in that list, set `NXRT_NASM` to the
full path of the executable (or `NXRT_NASM_DIR` to its folder) in the environment that starts the launcher, then press
**Check again**. The launcher also puts that folder on the `PATH` it gives the engine's CMake step, so CMake's
`find_program` sees the same NASM; a NASM outside the standard locations does not have to be copied into one. Pressing
**Check again** is enough after a normal install: the launcher rescans the known folders and re-reads the user and
system `PATH` from Windows, so a folder an installer added while the launcher was open is used without a restart. A
`PATH` set only inside another console window is private to that window; set `NXRT_NASM` and press **Check again**, or
change the PATH where Windows stores it.

### A source build stops at 8 of 9 tools

For a developer/source build, the required entries are Visual Studio C++ tools, the Windows 10/11 SDK, LLVM, CMake, Ninja, NASM, Python, `zbic` and the shader translator; a C compiler is optional and only the experimental ew-lift recompiler uses it. A release package player build does not need these; it uses the prebuilt runtime, managed Python and Zig. The launcher can install seven downloadable developer tools automatically: Visual Studio's C++ tools, LLVM, CMake, Ninja, Python, `zbic` and the C compiler. The release ships the translator bundled, so it is carried rather than installed. That leaves the Windows 10/11 SDK as the one entry the launcher cannot add by itself for a source build.

**A fresh Visual Studio install includes the SDK.** The launcher's Build Tools command installs the C++ workload with
its recommended components, and the Windows 11 SDK is one of them. Let that install finish, restart the launcher, and
press **Check again** before adding anything by hand.

**An existing Build Tools install may not have the SDK.** Having the C++ workload does not guarantee that the SDK was
installed, and the launcher will not modify an existing Visual Studio installation. Add it through Visual Studio
Installer:

1. Open **Visual Studio Installer**.
2. Beside **Visual Studio Build Tools 2022**, choose **Modify**.
3. Open **Individual components**, search for **Windows 11 SDK**, tick the newest one, and choose **Modify**.
4. Close the installer, return to **Requirements**, and press **Check again**. If the launcher is still open while the
   SDK finishes installing, reopening it is the surest way to pick up the new environment.

If Build Tools is not listed, install the standalone SDK from
[Microsoft's Windows SDK page](https://learn.microsoft.com/en-us/windows/apps/windows-sdk/) instead. The optional rows in
the table (Git, PowerShell 7, uv, .NET) do not count toward the nine and do not block the build.

## Running straight from a `.nup`

**Game Setup > Choose .nup…** takes the package as it is: the ExeFS is copied out once (it is small) and the RomFS is read in place, so nothing has to be unpacked into a folder first. The engine serves reads and module loads straight from the package.

A package may store its files as they are or pack each one as a zstd frame. Stored files are read at whatever offset the game asks for, straight from the package. A compressed file cannot be, so it is decompressed the first time the game reads it. The package is never rewritten, and there is no folder to delete: the cost is the decompression itself, and the Game Setup check says how much of the package is packed that way so the first start is not mistaken for a hang.

## Running straight from a `.nsp`

**Game Setup > Choose package…** takes a plaintext `.nsp` too: the unsigned program, control and meta NCAs of a plaintext repack. Nothing in one is encrypted, so the launcher unpacks it itself with no keys and no outside tool - the program NCA's ExeFS and RomFS, and `control.nacp` from the control NCA - into `<data>\work\nsp\<title>-<bytes>`. It records what it wrote in `dump.txt` and then treats that folder exactly like an extracted dump, so the game boots from it and the recompiler reads it. Game Setup shows the unpack while it runs: a bar, the bytes copied of the total, and `Unpacking the package: 8.3 GB of 27.1 GB copied` in the job's line. **Cancel** beside **Detect again** stops it at the next file and deletes the half-written copy, so a partial unpack can never be mistaken for a complete one; nothing else is touched. The unpack is repeated only when the package's size or modification time changes, and the folder can be deleted to reclaim the space.

A retail NSP stays encrypted: its NCAs are sealed with the console's own keys, which this project neither ships nor asks for. The Game Setup check names the first NCA it cannot read. Convert the package to a plaintext one (a plaintext repack is written without keys) or point EmblemWeave at an extracted folder instead.

## Running straight from a `.xci`

**Game Setup > Choose package…** also accepts a plaintext `.xci` game card. EmblemWeave reads the HFS0 root, opens its `secure` partition and unpacks the program and control NCAs into `work\xci\<title>-<bytes>`, then uses that folder like an extracted dump. The unpack, cancellation and `dump.txt` marker work exactly as they do for an `.nsp`.

A retail cartridge stays encrypted: its NCAs are sealed with console keys, which this project neither ships nor asks for. The check names the first NCA it cannot read. Use a decrypted XCI made from your own dump, or point EmblemWeave at an extracted folder.

## Where the evidence is

Fresh release installs are portable, so `<data>` is `data` beside the launcher. A Windows profile install uses `%APPDATA%\EmblemWeave`, a RecompLauncher install uses its `{data}` folder, and a native Linux install uses `$XDG_CONFIG_HOME/EmblemWeave` (default `~/.config/EmblemWeave`).

Every task writes its own file to `<data>\logs`: the launcher's build stamp, the folders it ran from, each stage, and the whole output of every tool it called. **Diagnostics > Activity log > Log files** names the folder and opens it. The game keeps its own log at `<data>\play\weavecore.log`.

A bug report with the failing task's log attached is worth more than any description of the window.

## Messages, and what to do

**Game Setup checks** (the list on the page and in Diagnostics):

| Message | Meaning | Fix |
| --- | --- | --- |
| `Game file: the .nup holds no base game or update` | The file picked is not this game, or only holds DLC | Pick the base game's `.nup` or its `.nsp` |
| `Game file: … .nca is not a plaintext NCA: an encrypted retail package cannot be unpacked` | The `.nsp` or `.xci` still holds encrypted retail NCAs | Use a plaintext `.nup`/`.nsp`/`.xci`, or an extracted dump |
| `Game file: … is encrypted (NCA crypto type …)` | A retail cartridge NCA needs console keys | Use a decrypted `.xci`, a plaintext `.nsp`/`.nup`, or an extracted dump |
| `Game file: unpacked below …: N ExeFS files and M RomFS files (X GB)` | Expected: the package was unpacked once into the work folder | Nothing to fix. Delete that folder to reclaim the space; it is rebuilt on the next Detect |
| `ExeFS: not found; choose the folder that contains your extracted exefs` | The game folder has no `exefs` beside it | Point **Game folder** at the folder that contains `exefs` and `romfs` |
| ``ExeFS: no `main` module in this ExeFS`` | The folder is an ExeFS but not this game's | Pick the update's ExeFS if the base one has no `main` |
| `Game build: matches the dump the engine was tested with (update 131072 …)` | Your ExeFS is the build the engine was tested against | Nothing to fix |
| `Game build: a different build of the game (… differs)` | Another revision of the game | It still recompiles from your modules, but is not the tested build; the tested one is update 131072 |
| `RomFS: not found; the game cannot load its assets without it` | No `romfs` folder | Extract the RomFS beside the ExeFS |
| `RomFS: Fs.bin.zst (the content index the game loads first) is missing` | A partial extraction | Extract the RomFS again, complete |
| `N of M files are zstd-compressed: each is decompressed the first time the game reads it …` | The package keeps some files compressed; the engine decompresses each as it is read | Nothing to fix: the first start is slower, the package is never rewritten, and there is no cache folder to clear |
| `Decoded module: segment sizes do not match the module header; decode again` | The decoded copy is stale or truncated | **Game Setup > Decode again**. The new files replace the old ones only after they validate; a failed decode leaves the old files in place |

**Decoding** (Task: `decode`):

| Message | Meaning | Fix |
| --- | --- | --- |
| `no usable Python runtime is available for the launcher's dependencies …` or the automatic dependency setup did not finish | The launcher found no Python 3.10+ with `venv` on this PC and could not download its pinned Python runtime or verified `zbic` wheel (offline, blocked download or unsupported CPU). Any working environment was kept | Check the network connection, then press **Install** or **Repair** on Requirements (or **Retry** after a failed dependency operation), press **Decode main module** again, or run `EmblemWeave --provision-zbic`. `EmblemWeave --provision-status` shows the managed environment and log path; `logs/dependencies.log` names the failed URL, hash or command. No manual Python, pip or `zbic` install is needed |
| ``the decoder could not use the `zbic` package …`` | The bridge is built into the launcher, but its managed Python environment is missing `zbic` or could not be created | Press **Decode main module** again: the launcher rebuilds `{data}/tools/pyenv` in a staging folder from the package's verified wheels or its pinned verified downloads, checks a ZBIC compress/decompress roundtrip, and swaps it in. No manual Python, pip or `zbic` install is needed. The download address, hash and pip output are in `logs/dependencies.log` |
| `decoded segment validation failed: …` | A generated segment is missing or its size differs from the `main` header | The old decoded files stay in place. Decode again; if it repeats, send the `decode` log |
| `decoded segments already exist … confirm replacement before decoding again` | Old segment files are present and replacement was not confirmed | Confirm **Replace decoded segments?** in the launcher, or cancel to keep the old files |
| `decoding failed; the log has the bridge's own message` | The bridge failed for another reason (a read error, a missing module) | The `decode` log has Python's traceback |

**Recompilation** (Task: `pipeline`):

| Message | Meaning | Fix |
| --- | --- | --- |
| `set the game folder on Game Setup first` | No ExeFS with a `main` module was found | Set up Game Setup |
| `the main module is not decoded` | The pipeline needs the decoded copy | Decode on Game Setup |
| `no C compiler found: install Visual Studio Build Tools …` | Stage 6 was skipped, not failed: the lift is fine, the native check did not run. The launcher looks in LLVM's and Visual Studio's own folders as well as `PATH`, so this means there really is no compiler | Install Visual Studio Build Tools with the C++ workload (the same one the game build needs), `winget install LLVM.LLVM`, or `uv pip install --python tools\.venv ziglang`, then run the pipeline again |
| `` `…` cannot compile the lifted code (app_lift_000.c): <error> `` | The compiler ran and built the generated headers, but refused the first real shard, so the rest were never started. One message with the compiler's own first line replaces the old 117 rejections | The same error line is in the `pipeline` log with everything under it. A missing header means the C++ workload or Windows SDK is absent; anything else is ours: send the log |
| `cxx.h(7,10): fatal error: 'bit' file not found` | The C++ library of the Visual Studio in use predates C++20 and has no `<bit>` header. The build now checks the Visual Studio version before it starts and says this instead of failing on the header | Install 2022 or newer: `winget install --id Microsoft.VisualStudio.2022.BuildTools --exact --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"` |
| `dotnet build failed … sdk-not-found` / exit code `0x8000809b` | The .NET *runtime* is installed, so `dotnet.exe` answers, but there is no 10.x SDK to build the shader translator with. From 0.1.11 the release zip carries the translator published with its own runtime, so this step needs no .NET at all; the message only appears on a copy that has to build it, or for an older zip | Update to the current release, or `winget install Microsoft.DotNet.SDK.10` |
| `` `…` cannot build C: … `` | A compiler was found but cannot compile anything (wrong build, missing SDK) | Install `ziglang`, or a working LLVM `clang`, and run again |
| `N of M shards were rejected by the C compiler: <first error>` | Later shards failed after the first one compiled, so the cause is in the code or the machine, not in the compiler as a whole. It is not a missing game file: every shard came from the decoded module | The log has the whole listing. Send it: this is a launcher bug unless the first error names a missing toolchain file |
| `the compiler rejected N of M shards before finishing, so the cause is systemic (…)` | More than half the shards failed, so it is one cause (a broken compiler, a full disk, a bad include path), not N problems. Compiling stopped instead of repeating it 118 times | The parenthesised text is the compiler's first error. Free some disk, install `ziglang`, and run the pipeline again |
| `needs the native build` | Stage 7 needs stage 6 | Install a C compiler and recompile |
| `the verification program did not compile` | The C compiler built the shards but not the check harness | The `pipeline` log names the compiler and the error |

**Building the game** (Task: `engine`) and **Play**:

| Message | Meaning | Fix |
| --- | --- | --- |
| `the game build needs tools this PC does not have: …` | One or more build tools are absent. The list now includes Visual Studio's C++ tools, which the engine's scripts call through `vcvars64.bat` | Each tool is followed by its install command; install them and press Build the game again. All of them are in the README's prerequisites. **Overview** has an **Install the missing build tools** button that runs those winget lines for you, Visual Studio included; restart the launcher when it finishes |
| `the engine folder engine/weavecore is missing beside the launcher` | The launcher was moved out of the repository, or the folder was deleted | Unpack the repository whole, or set `EW_ENGINE` to a folder that holds `game-build/` |
| `the game is not built yet: run Build the game on Game Setup` (the button is on **Overview**) | `weavecore.exe` is absent | Build the game. If you have just updated, see [Updating without rebuilding the game](#updating-without-rebuilding-the-game-56) first. |
| `pwsh … failed (exit code: 1): <error line>` | A build step failed. The message carries the line that explains it, picked out of the run rather than the summary at the end, so `CMake Generate step failed. Build files cannot be regenerated correctly.` arrives together with the `CMake Error` that caused it | The `engine` log holds the whole output. Send it together with the exported report, which now ends with the tail of the newest log |
| `CMake 3.x is too old: the engine's projects need 3.25 or newer` | CMake is installed but older than the engine's projects ask for. CMake reports that as a generate failure, not as a version problem | `winget upgrade Kitware.CMake` (or `winget install Kitware.CMake`), restart the launcher, press Build the game again |
| `the Python at … cannot create tools\.venv: No module named venv` or Requirements shows **Incomplete** for Python | The carried Python is the old embeddable 3.12 package, which has no `venv` or `ensurepip`; its version looks correct, so an older launcher reused it. The Python stage now probes the capabilities and names this error instead of starting `venv` and failing with a bare traceback | Run `EmblemWeave.exe --fetch-tools` (or **Repair** on Overview) to replace the carried Python with the full 3.12 distribution, then press Build the game again. Do not install a separate Python for this: the carried copy is the one the build uses |
| `Python environment: … failed the probe: …` / `tools\.venv was created but does not pass the Python probe` | A `tools\.venv` left by an older release or another Python install still has a `python.exe`, but that interpreter cannot start (for example `Module use of python311.dll conflicts with this version of Python`), is not the interpreter the launcher started, or its packages are incomplete. The log names the interpreter path, version, the probe result and the recovery | Nothing: the launcher removes **only** the generated engine `tools\.venv` and creates it again before the next step. Do not uninstall other Python versions; they are not used by that environment. If recreation itself fails, run `EmblemWeave.exe --fetch-tools` to restore the carried Python 3.12, then press Build the game again; no separate Python install is needed |
| `Files found` shows `missing` for DLSS, FSR 3 or XeSS (the game's F1 menu, Graphics tab) | The vendor DLLs AMD, NVIDIA and Intel do not let us ship are not in a folder the engine looks in, so it falls back to its own temporal upscaler (#26) | **Graphics > Upscaler files > Download** fetches the official vendor files over HTTPS and verifies every pinned SHA-256 before installing them into `<data>\play\upscalers`; **Look for the files** copies what it finds in Downloads, the Desktop, the launcher folder and the engine folder there; or put them there by hand in `fsr`, `streamline` and `xess`. The runtime also searches `upscalers` or `upscaler` folders beside `weavecore.exe` and in every folder above it, up through the engine checkout, so a copy left in `engine/weavecore/upscaler/fsr` is found too. Restart the game after adding them. A DLL built for another architecture (for example ARM64) is ignored and named under **Graphics > Upscaler files**; replace it with the Windows x64 build |
| `This game folder was built by an earlier release; press Rebuild to update its engine to …` | The engine is compiled from the sources in your copy, so a new launcher next to an old build keeps the old engine | Press **Rebuild** once. The line disappears when the build records the version it was made with |
| `clang++: error: unknown argument: '-clang:-fmacro-prefix-map=…'` or `clang++: error: no such file or directory: '/W3'` | The build folder was configured by an older release for the clang++ driver, and the engine handed it the flags it writes for clang-cl. Its own check for which driver is running was true for both on Windows, which is why this reached clang++ (#25) | Update to 0.1.23 and press Build the game again: the script starts such a folder over, and the flag now goes by the frontend variant. If it repeats, delete `engine\weavecore\game-build\weavecore\build` |
| `the build folder holds a cache CMake cannot reuse` (log line) | An earlier attempt left a CMake cache from another compiler or an older CMake | Nothing to do: the launcher clears that cache and configures once more by itself |
| `no complete Windows SDK was found. Visual Studio's own environment names none, and …\Windows Kits\10 has no version with both …` | Visual Studio's `vcvars64.bat` selected no SDK, and the usual folder has no version with both `um\windows.h` and `um\x64\kernel32.lib`. An SDK on another drive is found through Visual Studio, so this means the workload really is missing | Add **Windows 11 SDK** in Visual Studio Installer (Individual components), or install one from Microsoft's download page |
| `Visual Studio 16.x … is too old` | The newest C++ tools are 2019 (16). Its C++ library has no `<bit>`, which is the `'bit' file not found` failure reports used to show | Install Visual Studio 2022 Build Tools with the C++ workload; the message carries the `winget` line |
| `Visual Studio at … has no MSVC toolset` | The install is there but `VC\Tools\MSVC` is empty: the C++ workload's headers and libraries were never installed | Modify that install in Visual Studio Installer and add "Desktop development with C++" |
| `clang-cl 22.x is older than 23` | LLVM is installed but too old for the code the recompiler generates | `winget upgrade LLVM.LLVM` |
| `lld-link.exe is missing beside …` | LLVM's `bin` folder is incomplete, so every link step would fail | Reinstall LLVM |
| `the toolchain cannot build the smallest test file: compile with … failed` | The pieces were all found but disagree: a header from one install with libraries from another, or an SDK that is only half installed. It is reported before the recompile, not twenty minutes into it | The message carries the compiler's own error line and the `INCLUDE` list it used; adding "Desktop development with C++" or updating LLVM fixes the usual cases |
| `another EmblemWeave build is already running (process N)` | Two builds would compile into the same folders and unpack the same sources | Wait for the other one. If no build is open, end that process, or delete `engine\weavecore\work\build\.build.lock` |
| A build stops with the compiler killed, or Windows becomes unresponsive while it runs | Too many compiler processes for the memory actually free; one lifted translation unit can need well over a gigabyte | The launcher now budgets 1.5 GiB per compiler and leaves 2 GiB for Windows, so a normal build chooses fewer jobs on a small machine. If it still happens, close other memory-heavy programs and set `NX_JOBS` to a lower number before starting the launcher (for example `$env:NX_JOBS = 4`). The job log's `build jobs:` line says what was chosen and why |
| `could not download … after 4 attempts` or `… is incomplete (no CMakeLists.txt); discarding it and fetching again` | A dependency fetch failed or was interrupted; the fetcher never keeps anything it could not verify | Nothing: press Build the game again. The message names the URL and the last error, and the half-written folder was already removed |
| The window closes at once | Usually the Vulkan driver | The launcher now watches the first minute of every launch: a run that exits early, or that has played sound for 90 s without presenting one frame, is reported in the window with the GPU it picked. Read `<data>\play\weavecore.log`; update the graphics driver, try Windowed or Borderless, and a Vulkan 1.3 device is required |
| `GPU DEVICE LOST` in the first seconds on Intel graphics, with `present mode immediate` or `fifo` in the same report | Two Intel driver paths can reset the device: immediate present, and a shader that uses 64-bit floats on a GPU without `shaderFloat64` (issue #72). The second one hangs the GPU and Windows resets it; changing the present mode does not help. It is not a missing game file | The engine guards the present mode automatically (mailbox, else FIFO, on Intel GPUs that are not discrete) and lowers cached 64-bit-float shaders to 32-bit when the device has no `shaderFloat64`. Install the newest Intel graphics driver and rebuild the game; see [The graphics device was lost on Intel graphics](#the-graphics-device-was-lost-on-intel-graphics-72) for the log lines and the remaining fallback |
| Some cinematics drop frames and the voices cut out, while effects keep playing | The usual cause is an incomplete merged RomFS: the base dump or a partial update has the movie and voice files the specific scene reads, but not all of them (issue #70). A `.nup` build derives both halves from one package; a folder build does not | Rebuild from a `.nup` (**Game Setup > Choose .nup…**) if you have one. To compare an extracted folder with a `.nup` without building or playing, run `EmblemWeave.exe --compare-data <game.nup> <folder> report.json`; exit 0 means every ExeFS and RomFS path, size and SHA-256 matches, and exit 2 lists what differs. A complete merged folder has 252,686 files, 82 `Movie/Product/*.webm` files and a populated `Sound/stream` folder. If those counts match and a scene still fails, attach `report.json` and the `movie`/`audio` lines around it to #70 |
| The picture stays black while the sound plays | The shader cache is incomplete, so no draw is recorded and the present pass copies an untouched (black) texture. It ran at 60 fps and the audio worked, which is why this read as a driver problem (issues #12 and #15). Since 0.1.16 the log says so instead of leaving it to be guessed: `nvnProgramSetShaders: no translated shader for block …` for the first few blocks, then one `more programs than this log lists have no translated shader` naming the shader folder | Press **Build the game**: it reports the blocks the corpus expects and the cache holds (`shader_report`), translates only the missing ones (`--only-missing`), and stops with the counts and the first hashes if it still cannot. A cache holding a few files and no `results.tsv` is a translation that was interrupted, not one that finished |
| `N of M shaders still have no SPIR-V (first: …)` | The build checked the corpus (`corpus/unique.tsv`) against the translation report (`spirv/results.tsv`), translated what was missing, and N blocks still have none: every program that uses one fails to link and its draws are skipped | The line names the first five hashes and `spirv/results.tsv`; the `engine` log has the translator's own output. Send both with a diagnostics report |
| ``extract_corpus: no shader archive under …`` | The shader corpus was about to be built from a path that holds no `*.bfsha`/`*.ptcl`/`*.arc`/`*.sarc`/`*.bnsh` archive, which is what a `.nup`/`.nsp` file looks like to a folder walk | Nothing: **Build the game** copies the archives out of the package and builds the corpus from that folder. The message only appears if that copy found none |
| `…fetch_third_party.ps1 cannot be loaded because running scripts is disabled on this system` | PowerShell's execution policy refused the build's own script. Launcher 0.1.9 and older did not pass `-ExecutionPolicy Bypass` | Update the launcher: current builds run their scripts under a bypassed policy, and hand the same preference to any `pwsh` those scripts start |

**Building the game from a folder the tools dislike** (issues #17, #18 and #20):

| Message | Meaning | Fix |
| --- | --- | --- |
| The build fails on a path containing `&`, or on spaces, parentheses or a long folder name | Ninja put an object path on the command line, and `cmd.exe` split an unescaped `&` (issue #38, for example `G:\\Games\\PC Ports & Recomps\\emblemweave`) | Update to 0.1.39 or newer. The launcher builds such a folder through a temporary junction whose name has none of those characters, so the real project and saves stay where they are and CMake cannot write the long spelling back into a generated command; the junction is removed when the build ends. If a junction cannot be made, the build names the character, the path and the remedy instead of reporting a truncated `CMakeFiles\G_\Games\PC_Ports_` path. A release whose `build_game.cmd` and `build_weavecore.ps1` also configure with `CMAKE_NINJA_FORCE_RESPONSE_FILE=ON` fixes the underlying command quoting for every path |
| `this engine folder has no translator at …\\prebuilt\\win-x64\\spirv_harness.exe; building one from source` | Every release zip carries that file. An engine folder without it is not from this release, usually because a new `EmblemWeave.exe` was dropped into an older unzipped folder | Press **Update now** on Overview so the launcher and engine sources move together. If updating by hand, unzip the release into a folder of its own and point the launcher at that. Mixing a launcher from one release with another release's engine folder is what produced the `dav1d` and `control.nacp` messages in #17 |
| `this folder's path cannot be handed to MSBuild (an apostrophe or non-ASCII character in it), so the shader translator is built from … instead` | The path has a `'` (as in "Fortune's Weave") or a non-ASCII character, and MSBuild ends its `@(Item->'…')` quoting there, printing the transform as a file name (`MSB3191`, `MSB3021`) | Nothing to fix: the translator is built from a copy under the launcher's work folder and copied back. The message is there so a slow first build is not mistaken for a hang |
| `apply_patch: source file not found` / the patch step fails | The translator's patch step could not find its input, or a patch did not apply | The input is under `tools\shaders\third_party\ryubing`; the build stages it with `setup_ryujinx.ps1`. Delete `tools\shaders\build` and build again |
| `add_subdirectory given source "…/third_party/dav1d" which is not an existing directory` | The engine folder is from 0.1.15 or older, which did not ship that tree (#17) | Use 0.1.16 or newer. Every release since carries `runtime/third_party/dav1d` |
| `You have changed variables that require your cache to be deleted`, then `clang++: error: unknown argument: '-clang:-fmacro-prefix-map=…'` | 0.1.17 set the resource compiler after CMake had configured, so CMake wiped the cache and configured again with its defaults: Debug, and the `clang++` driver, which does not take a `-clang:` argument | Fixed in the next release. Until then, delete `engine\weavecore\game-build\weavecore\build` and build again |
| `Title metadata: control.nacp not found` | The dump has no `control.nacp`, so the title name and display version are unknown. The build and the game do not need it | Nothing to fix unless you want the version line: extracted `.nsp` dumps keep it at `data\control\control.nacp` |

| `main.npdm is compressed in the .nup`, `... is compressed in the .nup; the game reads RomFS files in place`, or the game exits two seconds after Play | 0.1.19 and older refused any `.nup` that packs some of its files with zstd (#24) | 0.1.20 and newer write those files into `engine\weavecore\work\romfs-overlay` and the engine reads them from there: press Play, which writes them first and then starts the game, or **Check my game folder** on Game Setup if you would rather not start it yet. Neither compiles anything. A compressed ExeFS no longer matters at all |

## An emulator save is not offered

The **Save data** section scans the yuzu NAND layout used by yuzu, suyu, sudachi, Citron, Eden, torzu, Ryujinx-yuzu, lichii and fritchii:

    %APPDATA%\<emulator>\nand\user\save\<save id>\<profile>\<title id>

It looks in both `%APPDATA%` and `%LOCALAPPDATA%`, at `<save id>\<title id>` and at `<save id>\<profile>\<title id>`. A folder with no files is not a save: it is listed as an empty folder, with no Import button, because there is nothing to copy.

- **The folder you can see in Explorer is empty.** Emulators create the title folder before a save is written, and an unused profile stays empty. Look at the other `<save id>` folders and profiles: a console can hold more than one save id, and the real save is often under a different profile. In yuzu and Eden, opening the game once normally makes it write to the profile you launched.
- **Eden.** Eden uses the yuzu NAND layout and is scanned. If `%APPDATA%\eden\nand\user\save` does not exist, Eden has not written a save on this PC yet, so there is nothing to import.
- **Ryujinx.** Ryujinx keeps numbered save folders and resolves them through its own index. EmblemWeave does not read that index, so Ryujinx folders are not scanned. Export or back up the save from Ryujinx, then use **Import from folder** on the exported folder.
- **A save from a console or another PC.** Point **Import from folder** at the folder that directly contains the save files (`000`, `Global`, `Route_*`, or a single `.sav`), or at a ZIP of that folder.

Import copies into EmblemWeave's own save folder (`<data>\save\account\0100000000000000706d635257464546\000` by default) and moves any existing save to `backups` first. It never changes or deletes the emulator's copy.

A save moved back out of `backups\` by hand keeps the launcher's timestamp in its
name (`1795325701-Auto`), and the game opens only `Auto`. That file mounts but the
game sees no autosave. Play copies it to the game's name before starting; the
Saves page shows **Recover** beside it, and
`EmblemWeave.exe --recover-saves` does the same without opening the window. The
original stamped file is left in place. The folder the game reads is
`<save folder>\account\0100000000000000706d635257464546\000`.

- **The game crashes at start or cannot reach the title screen.** A damaged autosave (`000\Auto`) makes the game fail every start. Before Play, the launcher decodes every slot file with the game's zstd decoder and checks its container. A damaged slot is moved unchanged to `backups\` with a `.why.txt` reason beside it. The game then starts without that slot in the same Play, and a notice names the slot, the reason and the backup path once every later check has passed. Play stops only if the file cannot be moved or another Play check fails. Restore older progress from **Saves** if you need it.

## A graphics change crashes or leaves a black screen

The launcher now checks the selected graphics values before every launch. Values outside the engine's documented
range are clamped, a configuration with an impossible combination (for example frame generation without an upscaler)
is repaired before it is written, and a configuration the engine cannot accept stops Play with an explanation instead
of starting the game with stale files. `emblemweave.ini` and `controls.ini` are written through temporary files and rolled
back together; a failed write never leaves half of the old configuration behind.

After three consecutive startup, graphics-initialization or shader-compilation failures, the crash notice offers **Apply Safe
Graphics**. Safe Graphics turns ReShade off for the game, writes conservative defaults, and clears the pipeline and
preload caches. The settings that were active before it are kept separately from the last configuration that actually
presented a frame. **Troubleshooter > Common fixes > Restore graphics from before Safe Graphics** puts them back; the
next Play validates them again. The normal **Reset graphics to safe defaults** path remains available at any time.

If the launcher or the game still stops, open **Troubleshooter > Graphics diagnostics** and use **Copy graphics
diagnostics** or **Save graphics diagnostics**. The text includes every detected Vulkan adapter (vendor, device and
driver identifiers, API version, heaps and budgets), system memory, the complete launcher configuration, the Safe
Graphics recovery snapshot, ReShade state, cache paths and the newest automatic crash report. It is generated locally
and is not uploaded automatically. Review it before attaching it to an issue; the Windows profile path is replaced
with `%USERPROFILE%`.

## Windows HDR stays on after the game closes

EmblemWeave only restores Windows HDR that it enabled itself. HDR you enabled before starting the game is never disabled, and a change you make while the game runs is left alone.

1. Check **F1 > Advanced > Game > Windows display HDR**. **Current Windows HDR state** shows the monitor's state, whether EmblemWeave changed it and the original state. **Restoration capability** shows whether Windows accepted the operation.
2. **Windows 11 24H2 or later** is needed to switch Windows HDR through the public setter. On older Windows EmblemWeave can show the state but cannot change it; it reports the OS refusal instead of claiming success. Use Windows Settings > System > Display > HDR to change it yourself.
3. If the game crashed or was force-killed, the snapshot `<run folder>\emblemweave.ini.display-state` is kept. The launcher runs `weavecore.exe --restore-display --ini <run folder>\emblemweave.ini` after the game exits, and the next launch restores a stale snapshot before starting. You can run that command yourself while the game is closed; it prints `restore-display: done` when the snapshot is resolved.
4. If automatic management is not wanted, set **Windows HDR management** to **Preserve** (the default). This leaves Windows HDR exactly as you configured it.

## The graphics device was lost on Intel graphics (#72)

`GPU DEVICE LOST` in the first seconds of a launch on an Intel GPU (Iris Xe, UHD, Core Ultra or Arc) has two known
causes. It is not a missing game file. The report's `present mode` line does not decide between them: issue #72 first
looked like the immediate present path, but a reporter reproduced the reset with FIFO as well.

1. **Immediate present on Intel's Windows driver.** The engine guards against it: on an Intel GPU that is not discrete,
   an immediate request becomes mailbox (or FIFO when mailbox is unavailable), and `weavecore.log` says so:

   ```
   gfx: the present-mode guard replaced immediate with mailbox: that path can reset the driver (issue #72). ...
   ```

2. **A translated shader that uses 64-bit floats on a GPU without `shaderFloat64`.** In Fortune's Weave this is the
   auto-exposure histogram: four compute shaders do their percentile math in `double`. The driver cannot run them
   without the feature, the dispatch never finishes, and Windows resets the device (TDR). The present mode makes no
   difference here. Since the fix, `create_module()` lowers such a module to 32-bit floats when the device reports no
   `shaderFloat64`: `OpTypeFloat 64` and the `Float64` capability are removed, the float conversions become copies, and
   a constant `PackDouble2x32` becomes the equivalent float constant. `weavecore.log` names each lowered shader:

   ```
   nvn.pipe: shader 09b666147b1b1593 uses 64-bit floats; lowered them to 32-bit for this GPU (no shaderFloat64, issue #72)
   ```

   A module with a shape the lowering does not cover (a vector or struct of doubles, a non-constant
   `PackDouble2x32`, `UnpackDouble2x32`) is left unchanged and the log says so. Rebuild the game after updating, so the
   new `weavecore.exe` carries the lowering; a launcher update alone does not replace a built game.

If it still resets after the rebuild:

1. Install the newest Intel graphics driver.
2. Read the start of `weavecore.log` for `64-bit floats; lowered them to 32-bit` or for the warning that the module has an
   uncovered shape. In the second case run **Set up** again with `WEAVECORE_NO_FLOAT64=1` set, which makes the translator
   emit 32-bit floats for the shaders it translates.
3. If the report is on the immediate-present path, choose **Graphics > Display > Present mode safeguard > Always on**.
   This asks for the guard on every GPU, which also covers an Intel Arc (whose driver reports it as discrete) or a
   driver that names the wrong type. **Automatic** is the engine's own rule; **Off** lets immediate back in. You can also
   set `[gfx] present_guard = on` in `<data>\play\emblemweave.ini` (portable installs: `data\play\emblemweave.ini`),
   or `present_mode = mailbox`. A hand-written `present_mode = immediate` still wins over the guard.

If it still resets, attach `weavecore.log` and the crash report from the run folder to the issue.

## Updating without rebuilding the game (#56)

A release zip carries a new launcher, docs and engine sources; the built game in `engine\weavecore\game-build` is not in it.
A freshly unzipped copy therefore opens with **Build the game**, which reads as though the old build is gone. It is not, and it
does not have to be compiled again.

**The short way: use the launcher's updater.** When a newer release exists, Overview shows **Update available** with **Update
now**; **About > Updates** has the same button. It downloads the release and writes the new launcher, docs and engine sources
over this install, then restarts once. `data\`, the built game, the fetched tools and third-party sources are kept, and
`portable.txt` is left as it is. If the running executable cannot be replaced, the old launcher starts and the reason is in
`logs\update.log`. No release zip has to be downloaded or unpacked by hand. The updater records the existing build as
carried forward, so the restarted launcher opens ready to play and does not offer Repair or Rebuild merely because the
launcher version changed.

**If you update by hand: unzip over the old folder.** Close the launcher, unpack the new release into the same folder, and
start it. The zip replaces `EmblemWeave.exe`, the docs and the engine sources; `data\` stays where it is, so settings, saves,
the decoded modules and the build are all still there.

**A fresh folder** needs these two moved or pointed at:

| Keep | Why |
| --- | --- |
| `data\` | Saves, settings, logs and the decoded modules (portable installs; a profile install keeps them in `<data>`) |
| `engine\` | The engine checkout, its fetched tools and `game-build\weavecore\build\release\weavecore.exe` |

For the engine specifically, nothing has to be moved: **Game Setup > Engine folder > Use another engine folder…** takes the
old copy's `engine\weavecore` (or the old copy itself), records it, and uses the build already there. The choice is written
to `engine.txt` in this copy's settings folder (`data\engine.txt` portably, otherwise `<data>\engine.txt`), and
every later start uses it. Only the engine is shared: if you did not copy `data\`, choose your game data on Game Setup again,
and the old copy keeps its own saves.

**The offer on first start.** A copy with no build of its own looks for one before it asks for a compile: `engine.txt` in its
own settings, in the profile settings folder, and in the `data` folder of every EmblemWeave copy beside it, plus an
`engine\weavecore` under any sibling folder. When it finds one, Overview opens with **A build is already on this PC**, the
folder, and when it was built. **Use this build** points this copy at it and says so in a toast; **Not now** remembers that
folder as declined and stops offering it, without changing anything. Nothing is compiled before you answer. If the new copy
is somewhere else entirely, the Game Setup route above does the same thing.

**What is not touched.** No save, profile, mod, setting or game dump is moved, copied or deleted by any of this. The dump is
only read.

**When a rebuild is needed.** When the engine itself has changed: Overview then says **This game folder came from another
release** and names both versions. Press **Rebuild** beside Play once; the build folder is reused, so only what changed is
compiled, and saves and mods are untouched. The card's **Repair now** does the same after clearing the old runtime build,
which is the right choice if a mixed build is suspected. If that notice is absent, there is nothing to rebuild. Do not copy a
lone `weavecore.exe` into a different engine folder: the executable, the engine sources and the fetched tools go together, and a
mixed folder is what the Repair card exists to fix.

## `PYTHONPATH` and `PYTHONHOME` on Windows

Two Python variables are meant for temporary experiments, but Windows programs and installers sometimes set them permanently. They break a virtual environment because they are inherited by every child process and override the environment's own paths:

python.org's installer does not set either variable (it can add Python to `PATH`, which is harmless here). A value usually comes from one of these:

- an installer or tool that ran `setx PYTHONPATH "..."` or `setx PYTHONHOME "..."`; `setx` writes the value to the user environment (`HKCU\Environment`), so every new program inherits it;
- the **Environment Variables** dialog (System Properties > Advanced), where someone added either name under **User variables** or **System variables**;
- an IDE, notebook, game engine or scientific/ML stack that sets them for its own Python and leaves them behind;
- a shell profile or a `conda activate` / virtual-environment activation script. That kind lasts only for the current window, but the launcher inherits it if it was started from that shell.

A value set in the current window with `set PYTHONPATH=...` is gone when the window closes; a value written with `setx` or the dialog survives restarts. To see which one you have, run the checks below, then look for the name in the registry:

```bat
reg query HKCU\Environment /v PYTHONPATH
reg query HKCU\Environment /v PYTHONHOME
```

(Use `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment` for a system-wide value.) Delete the value in the same place that set it, or use the permanent commands below.

- `PYTHONPATH` prepends another Python's `Lib` and `DLLs` folders to `sys.path`. The engine's `tools\.venv` can then import an extension built for a different Python, which is the `Module use of python311.dll conflicts with this version of Python` failure from issue #43.
- `PYTHONHOME` replaces the virtual environment's `sys.prefix`, so Python looks for its standard library in the other installation.

Check them in the shell that starts the build:

```powershell
$env:PYTHONPATH
$env:PYTHONHOME
```

```bat
echo %PYTHONPATH%
echo %PYTHONHOME%
```

Clear them for the current window:

```powershell
Remove-Item Env:PYTHONPATH -ErrorAction SilentlyContinue
Remove-Item Env:PYTHONHOME -ErrorAction SilentlyContinue
```

```bat
set PYTHONPATH=
set PYTHONHOME=
```

Clear them permanently for your user account (open a new terminal afterwards):

```powershell
[Environment]::SetEnvironmentVariable("PYTHONPATH", $null, "User")
[Environment]::SetEnvironmentVariable("PYTHONHOME", $null, "User")
```

Since 0.1.38 every build step the launcher starts removes both variables and sets `PYTHONNOUSERSITE=1` itself, so an up-to-date launcher does not need this. A manual `build_weavecore.ps1` run, an older release, or another build wrapper can still inherit them. Do not uninstall the other Python; clearing the variables is enough.

## Torch and brazier light breaks up in a dungeon (#29)

The report is a lighting shader that glitches as the camera moves nearer or farther from a torch, not a crash. A still screenshot usually cannot show it, and the two logs attached to #29 now return 404, so the pass involved is not confirmed. Before changing settings, record a five-second clip that includes the distance where it starts, plus **Troubleshooter > Create report bundle**. Then isolate it in this order; none of these steps touches saves, profiles or the built game:

1. **Rule out a stale shader or pipeline cache.** Close the game, delete `engine\weavecore\work\shaders\spirv` and the engine's `pipeline_cache` file, and start it again. The caches are rebuilt; the first frames are slower.
2. **Use the console shadow settings.** In `emblemweave.ini`, set `[fortunesweave] shadow_size = 2048` and `quality = console`. A larger `shadow_size` is sharper but changes the depth precision, so test 2048 before 4096.
3. **A/B the two lighting paths.** In `emblemweave.ini`, set `[nvn] int_fetch_retype = false` for one run (it defaults to `true`; with `false` some local lights can disappear entirely, which is itself useful to report). Then set `[nvn] robust_ubo = false` for one run (it defaults to `true`; the game's lighting compute shaders read past their uniform blocks). Change one key at a time, and put it back after the run.
4. **Check whether HDR or an upscaler is involved.** Repeat with `[gfx] float16_scene = off`, and with the upscaler off. If the glitch only appears with one of them, say which.

If the light is stable with the caches cleared and the console shadow settings, keep those settings; there is nothing else to download. If it still follows the camera at the same distance, attach the clip and the bundle to #29: that points at the clustered light grid or the shadow pass, and the log will show which shaders were built.

## Console windows during the recompilation pipeline

The pipeline compiles the C it emits, one shard per process, using zig's clang (`python -m ziglang cc`), `zig`, or LLVM's
`clang`. The launcher is a GUI program, so a compiler started without `CREATE_NO_WINDOW` gets a console window of its own,
and a large module is hundreds of shards: that is the wall of blank windows in issue #23, and it was a bug in how the
stages started their children, not anything else. Every spawn in `jobs.rs` now sets the flag, so the next release opens
none. They are compiler processes: the launcher's log names the compiler, its version and one line per shard, and the
`Recompilation` page shows the same count.

There is no PHP in this project (no `.php` file, no PHP runtime, no PHP install step), no shell is started to run
anything, nothing in the pipeline touches the network, and the launcher uploads nothing: the only connections it makes are
the ones listed in [SECURITY.md](SECURITY.md), for update checks, mods you ask for, upscaler and tool downloads, and Linux dependency installation. `<data>\logs` holds every command each stage ran, with its whole output, which is what to read instead of the process list.

## Can this PC build the game at all

One command answers that without opening the window and without starting a build:

```powershell
.\EmblemWeave.exe --check-toolchain
```

In a source checkout it prints the Visual Studio install, the MSVC toolset and Windows SDK that `vcvars64.bat`
selects, `clang-cl` and `lld-link`, CMake and Ninja, every `CC`, `CXX`, `INCLUDE`, `LIB` or `VCINSTALLDIR` it is
ignoring, and then compiles and links one small file with that exact environment. Exit code 0 means the build can
start, 1 means a piece is missing or too old (the message says which and what to install), 2 means the pieces are
there but cannot build a file, which is usually one install's headers with another's libraries. In a release install
it prints the requirements rows and the player build receipt (the bundled runtime and Zig); it does not probe Visual
Studio or the Windows SDK, and exit code 0 means the player build can start. It lists only the rows the player build
uses, not the source-only tools.

## When none of this matches

Before sending it, ask the launcher what the log says. This needs no window, no build and no game files:

```powershell
.\EmblemWeave.exe --verify-log                       # the newest log
.\EmblemWeave.exe --verify-log "C:\path\to\some.log"  # a log from another machine
```

It prints the first error in the file with the lines that follow it, the last line, and which automatic repair the
launcher would try - `_deps` fetched half written, or a build folder whose CMake cache belongs to another toolchain. Exit
code 0 means an error was found, 3 means the log has no error line (the step was stopped before it printed one), 2 means
the file could not be read.

Send the newest log from `<data>\logs`, together with the failed stage shown in the status bar and **Diagnostics**. **Diagnostics > Export report** writes the page's measurements to a file next to it.
