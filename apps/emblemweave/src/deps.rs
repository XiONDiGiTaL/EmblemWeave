//! The dependency registry: one definition per thing the launcher needs.
//!
//! Every place that talks about a dependency reads it here: the Requirements
//! page, the Overview line, the installer script, the diagnostics report, and the
//! table in `README.md` and `docs/TROUBLESHOOTING.md` (a test keeps those two in
//! step with this list). A user is therefore never told to install something the
//! release already carries: the shader translator is checked first, and when the
//! zip carries it, the .NET SDK is not needed and says so.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a dependency is needed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Reading the dump: the ZBIC bridge.
    Decode,
    /// The launcher's own recompiler (lifted C compiled by a C compiler).
    Recompile,
    /// Building the game through the engine.
    Build,
    /// Building or running the shader translator.
    Translate,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Decode => "Decode",
            Stage::Recompile => "Recompilation",
            Stage::Build => "Build the game",
            Stage::Translate => "Shaders",
        }
    }
}

/// How a dependency is found. The matching code in `detect` is the only place
/// that knows a concrete path or command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detect {
    VsCpp,
    WindowsSdk,
    Clang,
    /// A Linux clang/clang++ pair, with no clang-cl or lld-link.
    ClangUnix,
    Cmake,
    Ninja,
    Nasm,
    Git,
    Pwsh,
    Uv,
    DotnetSdk,
    DotnetRuntime,
    Translator,
    Python,
    /// The lifter's Python packages in the interpreter the Linux build will actually use.
    PythonReqs,
    Zbic,
    /// The prebuilt runtime (`weavecore.dll` and its import library) a release package carries.
    PlayerRuntime,
    /// The managed Zig compiler that builds the lifted game code in a player build.
    Zig,
    CCompiler,
    /// The shell that runs `recomp/scripts/build_game.sh` on Linux.
    Bash,
    /// The system libdav1d development files the native Linux game links.
    Dav1d,
    #[cfg(target_os = "linux")]
    SpirvVal,
}

/// How to install a dependency, when the launcher can do more than describe it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// A `winget` line, safe to run in the installer script.
    Winget(&'static str),
    /// A command that installs it inside something already present (pip).
    Command(&'static str),
    /// Wording only: the fix needs a person in a GUI.
    Manual(&'static str),
    /// Installed by the launcher's built-in dependency provisioner on a background thread, with no console window.
    Provisioned(&'static str),
}

impl Install {
    pub fn line(self) -> &'static str {
        match self {
            Install::Winget(l)
            | Install::Command(l)
            | Install::Manual(l)
            | Install::Provisioned(l) => l,
        }
    }
    /// Whether the installer script may run it unattended.
    pub fn runnable(self) -> bool {
        matches!(self, Install::Winget(_) | Install::Command(_))
    }
}

/// Whether the stage needs it at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Every build needs it.
    Always,
    /// Only when the release does not carry the shader translator.
    OnlyWhenUnbundled,
    /// Only the developer/source build uses it; a player build from a release does not.
    SourceOnly,
    /// Nice to have: reported, but never blocks a build.
    Optional,
}

/// One dependency.
#[derive(Debug, Clone, Copy)]
pub struct Dep {
    /// Stable identifier, used by the CLI and by tests.
    pub key: &'static str,
    pub name: &'static str,
    /// The minimum version that works, as text for people; `min_parts` is the
    /// same requirement for the comparison.
    pub min: Option<&'static str>,
    pub min_parts: &'static [u32],
    pub detect: Detect,
    pub install: Option<Install>,
    pub need: Need,
    pub stages: &'static [Stage],
    /// One line: what it is for, in the words the interface shows.
    pub note: &'static str,
}

/// Where a person installs the Windows SDK when the Visual Studio installer did not bring it.
pub const WINDOWS_SDK_URL: &str = "https://learn.microsoft.com/en-us/windows/apps/windows-sdk/";

/// The one manual step for the native Linux toolchain. Every Linux row uses it, so `manual_fixes` can
/// print it once instead of repeating the same paragraph for clang, CMake, Ninja, Python and bash.
pub const LINUX_TOOLS_HINT: &str = "Install the native build tools with your distribution's package manager. \
Fedora/Bazzite: sudo dnf install clang clang-tools-extra lld cmake ninja-build python3 bash spirv-tools dav1d-devel (on an immutable \
Bazzite image use sudo rpm-ostree install ... and reboot). Debian/Ubuntu: sudo apt install clang lld cmake \
ninja-build python3 bash spirv-tools libdav1d-dev. Arch: sudo pacman -S clang lld cmake ninja python bash spirv-tools dav1d. Then press Check again.";

/// The registry. Order is the order the Requirements page and the docs show:
/// the toolchain first, then the build's own helpers, then what decoding and
/// the translator need.
pub static DEPS: &[Dep] = &[
    Dep {
        key: "runtime",
        name: "Game runtime",
        min: None,
        min_parts: &[],
        detect: Detect::PlayerRuntime,
        install: None,
        need: Need::Always,
        stages: &[Stage::Build],
        note: "weavecore.dll and its import library, compiled when the release was made and shipped in the release zip. The launcher copies it beside weavecore.exe after a player build, so nothing is compiled against Visual Studio or the Windows SDK.",
    },
    Dep {
        key: "zig",
        name: "Zig compiler (player build)",
        min: Some("0.17.0"),
        min_parts: &[0, 17],
        detect: Detect::Zig,
        install: Some(Install::Provisioned(
            "EmblemWeave downloads Zig 0.17.0 into engine\\weavecore\\tools and checks its pinned SHA-256 automatically; no separate install is needed.",
        )),
        need: Need::Always,
        stages: &[Stage::Build],
        note: "Compiles the lifted game code from your dump against the prebuilt runtime. Only the player build uses it; a source build compiles with clang-cl from the carried toolchain.",
    },
    Dep {
        key: "vs",
        name: "Visual Studio C++ tools",
        min: Some("2022 (17) or newer"),
        min_parts: &[17],
        detect: Detect::VsCpp,
        install: Some(Install::Winget(crate::engine::VS_INSTALL)),
        need: Need::SourceOnly,
        stages: &[Stage::Build],
        note: "The MSVC standard library and libraries that clang-cl compiles against, used only by the developer build from a source checkout. Build Tools is enough; no IDE is needed. Release packages build the game with their bundled runtime and Zig instead.",
    },
    Dep {
        key: "sdk",
        name: "Windows 10/11 SDK",
        min: Some("10.0"),
        min_parts: &[10],
        detect: Detect::WindowsSdk,
        install: Some(Install::Manual("Add Windows 11 SDK under Individual components in the Visual Studio Installer, or install the standalone SDK, then press Check again.")),
        need: Need::SourceOnly,
        stages: &[Stage::Build],
        note: "The Windows headers and import libraries, used only by the developer build from a source checkout. Comes with the Visual Studio line above; an SDK on another drive is found through the registry entry the SDK installer writes and through Visual Studio.",
    },
    Dep {
        key: "clang",
        name: "LLVM (clang-cl and lld-link)",
        min: Some("23"),
        min_parts: &[23],
        detect: Detect::Clang,
        install: Some(Install::Winget("winget install --id LLVM.LLVM --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::SourceOnly,
        stages: &[Stage::Build],
        note: "Compiles the engine with Microsoft's headers in a developer build; lld-link is its linker. Release packages use their bundled runtime and Zig instead.",
    },
    Dep {
        key: "cmake",
        name: "CMake",
        min: Some("3.25"),
        min_parts: &[3, 25],
        detect: Detect::Cmake,
        install: Some(Install::Winget("winget install --id Kitware.CMake --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::SourceOnly,
        stages: &[Stage::Build],
        note: "Generates the build files the engine compiles from in a developer build. Not used by the player build.",
    },
    Dep {
        key: "ninja",
        name: "Ninja",
        min: None,
        min_parts: &[],
        detect: Detect::Ninja,
        install: Some(Install::Winget("winget install --id Ninja-build.Ninja --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::SourceOnly,
        stages: &[Stage::Build],
        note: "Runs one compiler per core over the generated build files in a developer build. Not used by the player build.",
    },
    Dep {
        key: "nasm",
        name: "NASM",
        min: Some("2.14"),
        min_parts: &[2, 14],
        detect: Detect::Nasm,
        install: Some(Install::Winget("winget install --id NASM.NASM --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::SourceOnly,
        stages: &[Stage::Build],
        note: "Assembles the AV1 decoder's x86-64 code in a developer build, which every 1440p cutscene needs to keep up. Without it that build falls back to C only, at several times the decode time and below 30 fps (issue #101). The player build links its prebuilt runtime and does not use it.",
    },
    Dep {
        key: "git",
        name: "Git",
        min: None,
        min_parts: &[],
        detect: Detect::Git,
        install: Some(Install::Winget("winget install --id Git.Git --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::Optional,
        stages: &[Stage::Build],
        note: "Not needed: the build downloads its pinned sources as archives (tools\\textures\\scripts\\fetch_third_party.ps1), so nothing calls Git.",
    },
    Dep {
        key: "pwsh",
        name: "PowerShell 7",
        min: Some("7"),
        min_parts: &[7],
        detect: Detect::Pwsh,
        install: Some(Install::Winget("winget install --id Microsoft.PowerShell --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::Optional,
        stages: &[Stage::Build],
        note: "Runs the engine's scripts. Without it the Windows PowerShell that ships with Windows runs them; none of them needs syntax only 7 understands.",
    },
    Dep {
        key: "uv",
        name: "uv",
        min: None,
        min_parts: &[],
        detect: Detect::Uv,
        install: Some(Install::Winget("winget install --id astral-sh.uv --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::Optional,
        stages: &[Stage::Build],
        note: "Not needed: without it the Python environment is made with Python and pip. Installing it only makes the first build faster.",
    },
    Dep {
        key: "dotnet-sdk",
        name: ".NET 10 SDK",
        min: Some("10"),
        min_parts: &[10],
        detect: Detect::DotnetSdk,
        install: Some(Install::Winget("winget install --id Microsoft.DotNet.SDK.10 --exact --source winget --accept-package-agreements --accept-source-agreements")),
        need: Need::OnlyWhenUnbundled,
        stages: &[Stage::Build],
        note: "Builds the shader translator from source. Not needed when the release carries the translator, which has its own runtime.",
    },
    Dep {
        key: "dotnet-runtime",
        name: ".NET runtime",
        min: Some("10"),
        min_parts: &[10],
        detect: Detect::DotnetRuntime,
        // Nothing is ever asked for here: the bundled translator carries its
        // own runtime, and a translator built from source is published
        // self-contained. The row exists so the page can say which case applies.
        install: None,
        need: Need::Optional,
        stages: &[Stage::Translate],
        note: "Only runs a translator that was built here without being published as one executable. The bundled one carries its own runtime.",
    },
    Dep {
        key: "translator",
        name: "Shader translator",
        min: None,
        min_parts: &[],
        detect: Detect::Translator,
        install: None,
        need: Need::Always,
        stages: &[Stage::Translate],
        note: "Turns the game's shaders into SPIR-V. The release zip carries it, published with its own .NET runtime.",
    },
    Dep {
        key: "python",
        name: "Python",
        min: Some("3.9"),
        min_parts: &[3, 9],
        detect: Detect::Python,
        install: Some(Install::Provisioned(
            "The launcher downloads and installs its own Python 3.12 automatically when needed; no separate Python install is required.",
        )),
        need: Need::Always,
        stages: &[Stage::Decode, Stage::Build],
        note: "Makes tools\\.venv and runs the ZBIC bridge and the lifter. The launcher carries a full Python 3.12 with venv, ensurepip and pip and fetches it automatically; Repair restores it if a file is missing.",
    },
    Dep {
        key: "zbic",
        name: "zbic (Python package)",
        min: Some("1.0.1"),
        min_parts: &[1, 0, 1],
        detect: Detect::Zbic,
        // Installed by provision.rs into the launcher-managed environment, from the package's verified wheels or the
        // pinned wheel with its SHA-256 checked. Never a system `py -m pip install` that the launcher does not use.
        install: Some(Install::Provisioned(
            "The launcher downloads and installs zbic automatically into its managed Python environment, verifies the wheel's SHA-256, and tests a compress/decompress roundtrip.",
        )),
        need: Need::Always,
        stages: &[Stage::Decode, Stage::Build],
        note: "Decompresses ZBIC segments in the launcher-managed Python environment; created automatically on first start or when you press Decode main module.",
    },
    Dep {
        key: "cc",
        name: "C compiler",
        min: None,
        min_parts: &[],
        detect: Detect::CCompiler,
        install: Some(Install::Manual(
            "Only the launcher's experimental recompiler (ew-lift) uses a C compiler; the game build uses managed Zig in release-player builds or clang-cl in developer source builds. Install zig or clang only to run the experimental pipeline.",
        )),
        need: Need::Optional,
        stages: &[Stage::Recompile],
        note: "Compiles the C the launcher's experimental recompiler emits. Not used to build the game, so this is optional.",
    },
];

/// The native Linux build's registry. It deliberately does not contain Visual Studio, the Windows SDK,
/// NASM, zbic or the launcher's own Windows C compiler: none of them is used by `build_game.sh` on Linux.
/// The Windows registry above stays the source of the published Windows requirements table.
pub static LINUX_DEPS: &[Dep] = &[
    Dep {
        key: "clang",
        name: "Clang and Clang++",
        min: Some("18"),
        min_parts: &[18],
        detect: Detect::ClangUnix,
        install: Some(Install::Manual(LINUX_TOOLS_HINT)),
        need: Need::Always,
        stages: &[Stage::Build],
        note: "Compiles the native runtime, the lifted game modules and the Linux shader tools. clang++ from the same install is required.",
    },
    Dep {
        key: "cmake",
        name: "CMake",
        min: Some("3.25"),
        min_parts: &[3, 25],
        detect: Detect::Cmake,
        install: Some(Install::Manual(LINUX_TOOLS_HINT)),
        need: Need::Always,
        stages: &[Stage::Build],
        note: "Generates the native build files.",
    },
    Dep {
        key: "ninja",
        name: "Ninja",
        min: None,
        min_parts: &[],
        detect: Detect::Ninja,
        install: Some(Install::Manual(LINUX_TOOLS_HINT)),
        need: Need::Always,
        stages: &[Stage::Build],
        note: "Runs one compiler per core over the generated build files.",
    },
    Dep {
        key: "bash",
        name: "Bash",
        min: None,
        min_parts: &[],
        detect: Detect::Bash,
        install: Some(Install::Manual(LINUX_TOOLS_HINT)),
        need: Need::Always,
        stages: &[Stage::Build],
        note: "Runs the native build script. It is present on normal desktop distributions.",
    },
    Dep {
        key: "python",
        name: "Python 3",
        min: Some("3.9"),
        min_parts: &[3, 9],
        detect: Detect::Python,
        install: Some(Install::Manual(LINUX_TOOLS_HINT)),
        need: Need::Always,
        stages: &[Stage::Build, Stage::Decode],
        note: "Prepares the ExeFS and runs the lifter that produces the native game modules. The launcher's provisioner supplies its own Python runtime when the system has no usable Python 3.10+ with venv.",
    },
    Dep {
        key: "python-reqs",
        name: "Python lifter packages",
        min: None,
        min_parts: &[],
        detect: Detect::PythonReqs,
        install: Some(Install::Provisioned(
            "The launcher creates its managed Python environment automatically on first start, Decode main module or Play, from the package's verified wheels or its pinned verified downloads.",
        )),
        need: Need::Always,
        stages: &[Stage::Build, Stage::Decode],
        note: "capstone, lz4, zbic and zstandard are imported by the lifter and the dump preparation scripts. The launcher installs them into its managed environment automatically; unicorn and pyelftools are test-only and stay in recomp/requirements.txt.",
    },
    Dep {
        key: "dav1d",
        name: "dav1d development files",
        min: None,
        min_parts: &[],
        detect: Detect::Dav1d,
        install: Some(Install::Manual(LINUX_TOOLS_HINT)),
        need: Need::Always,
        stages: &[Stage::Build],
        note: "System libdav1d headers and library for native Linux AV1 movie decoding. The runtime links libdav1d when NXRT_DAV1D=ON.",
    },
    #[cfg(target_os = "linux")]
    Dep {
        key: "spirv-val",
        name: "SPIR-V validator",
        min: None,
        min_parts: &[],
        detect: Detect::SpirvVal,
        install: Some(Install::Manual(LINUX_TOOLS_HINT)),
        need: Need::Always,
        stages: &[Stage::Build, Stage::Translate],
        note: "Checks the translated shaders. Set SPIRV_VAL to use a custom spirv-val executable.",
    },
    Dep {
        key: "translator",
        name: "Shader translator",
        min: None,
        min_parts: &[],
        detect: Detect::Translator,
        install: None,
        need: Need::Always,
        stages: &[Stage::Translate],
        note: "Turns the game's shaders into SPIR-V. Releases carry a Linux build; building it from source needs the .NET SDK.",
    },
];

/// The registry this host actually uses. The Requirements page, the setup guide and the pre-build checks
/// all read this, so a Linux launcher cannot report Visual Studio or the Windows SDK as missing.
pub fn active() -> &'static [Dep] {
    if cfg!(target_os = "linux") {
        LINUX_DEPS
    } else {
        DEPS
    }
}

/// What was found for one dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Ready {
        version: String,
        path: Option<PathBuf>,
    },
    /// Found, but older than the minimum: named with both numbers.
    TooOld {
        found: String,
        path: Option<PathBuf>,
    },
    Missing,
    /// Present at an acceptable version, but unable to do the job the build asks of it (a Python without `venv` or
    /// `ensurepip`). Kept separate from `TooOld` because the version is fine and the fix is different: replace or
    /// repair the install, not upgrade it.
    Incomplete {
        found: String,
        path: Option<PathBuf>,
        why: String,
    },
    /// The check could not run at all (its discovery tool is missing from a
    /// broken install, or failed), so nothing is known about the dependency.
    /// Distinct from `Missing` and `Incomplete`, which are answers.
    CheckFailed {
        why: String,
    },
    /// Not needed in this configuration, with the reason (the bundled translator).
    NotNeeded {
        why: &'static str,
    },
    /// The build provides this itself on its first run, so it is not a fault to fix now: the launcher makes the
    /// Python environment and installs the lifter packages into it. A real problem (no Python to make the
    /// environment with, no engine folder) is `Incomplete`/`Missing` instead.
    FirstBuild {
        why: String,
    },
}

/// Whether a detected path is one of the release's own copies, in `engine/weavecore/tools\bin`.
fn carried(path: &Path) -> bool {
    crate::portable::bin_dir().is_some_and(|bin| path.starts_with(&bin))
}

/// The Python the build will use: the carried interpreter first, then a system one. The build's own venv is not a
/// candidate for *making* the venv; it is the thing being made. Used by the Python row and by the build stage, so both
/// name the same interpreter.
pub fn build_python() -> Option<Py> {
    pythons().into_iter().find(|p| !is_engine_venv(&p.program))
}

/// The Python inside the engine's own `tools/.venv` on this platform.
fn engine_venv_python(root: &Path) -> PathBuf {
    if cfg!(windows) {
        root.join("tools")
            .join(".venv")
            .join("Scripts")
            .join("python.exe")
    } else {
        root.join("tools").join(".venv").join("bin").join("python")
    }
}

/// Whether a candidate is the engine's own `tools/.venv` interpreter. A venv can run Python, but it must not
/// stand in for the interpreter that creates or repairs itself, and it is not one of the PC's installs for the
/// first-run fetch.
fn is_engine_venv(program: &Path) -> bool {
    crate::engine::root().is_some_and(|root| same_path(program, &engine_venv_python(&root)))
}

/// The probe the build needs before it can create `tools/.venv`: the venv module, ensurepip (which supplies the venv's
/// pip) and ssl for pip's HTTPS. The embeddable 3.12 distribution fails this with `No module named venv`, while its
/// `--version` looks perfect; that is why a version check is not enough.
const PYTHON_BUILD_PROBE: &str =
    "import sys, venv, ensurepip, ssl; print('%d.%d.%d' % sys.version_info[:3])";

/// Ask the interpreter the build would invoke whether it can do the build's Python work. Returns its version, or the
/// interpreter's own error line (for example `No module named venv`) so the Requirements row can say what is wrong.
pub fn python_capabilities_for(py: &Py) -> Result<String, String> {
    python_probe(&py.program, &py.leading)
}

fn python_probe(program: &Path, leading: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(leading)
        .args(["-I", "-c", PYTHON_BUILD_PROBE])
        .env("PATH", crate::toolchain::tool_path())
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .env("PYTHONNOUSERSITE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd
        .output()
        .map_err(|e| format!("could not start {}: {e}", program.display()))?;
    if out.status.success() {
        let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Ok(if version.is_empty() {
            "unknown version".into()
        } else {
            version
        });
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let detail = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("the interpreter printed no reason")
        .trim()
        .to_string();
    Err(detail)
}

/// Whether a Python the PC owns (not the carried copy) can make the venv. The carried copy is downloaded by
/// [`crate::portable`], so it must never excuse its own replacement: a stale carried interpreter with no `venv` would
/// otherwise be kept for ever.
pub fn system_python_ready() -> bool {
    // A `tools/bin/python.exe` whose stamp does not match the current piece is an old carried interpreter. It shadows
    // the PC's Python on PATH, so it must be replaced even when a system Python could do the job; otherwise the build
    // would keep selecting the stale copy.
    if crate::portable::bin_dir().is_some_and(|bin| bin.join("python.exe").is_file()) {
        return false;
    }
    pythons()
        .into_iter()
        .filter(|p| !carried(&p.program) && !is_engine_venv(&p.program))
        .any(|p| compare(&p.version, &[3, 9]) && python_capabilities_for(&p).is_ok())
}

impl Status {
    pub fn ok(&self) -> bool {
        matches!(
            self,
            Status::Ready { .. } | Status::NotNeeded { .. } | Status::FirstBuild { .. }
        )
    }
    pub fn label(&self) -> &'static str {
        match self {
            // A tool the release carries itself is not "installed": it travels with the zip, its version is pinned by the
            // release, and it is found before anything on the PC (`toolchain::tool_path` puts `tools\bin` first).
            Status::Ready { path: Some(p), .. } if carried(p) => "Carried",
            // The prebuilt game runtime travels inside the release zip as `weavecore.dll`.
            Status::Ready { path: Some(p), .. }
                if p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("weavecore.dll")) =>
            {
                "Bundled"
            }
            Status::Ready { .. } => "Installed",
            Status::TooOld { .. } => "Too old",
            Status::Missing => "Missing",
            Status::Incomplete { .. } => "Incomplete",
            Status::CheckFailed { .. } => "Check failed",
            Status::NotNeeded { .. } => "Not needed",
            Status::FirstBuild { .. } => "First build",
        }
    }
    /// The detected version, or why there is none.
    pub fn detail(&self) -> String {
        match self {
            Status::Ready { version, path } => match path {
                Some(p) if carried(p) => {
                    format!("{version} carried in tools\\bin ({})", p.display())
                }
                Some(p) => format!("{version} at {}", p.display()),
                None => version.clone(),
            },
            Status::TooOld { found, path } => match path {
                Some(p) => format!("{found} at {}", p.display()),
                None => found.clone(),
            },
            Status::Missing => "not found".into(),
            Status::Incomplete { found, path, why } => match path {
                Some(p) => format!("{found} at {} cannot build: {why}", p.display()),
                None => format!("{found} cannot build: {why}"),
            },
            Status::CheckFailed { why } => format!("could not check: {why}"),
            Status::NotNeeded { why } => (*why).to_string(),
            Status::FirstBuild { why } => why.clone(),
        }
    }
}

/// One row of the report.
#[derive(Debug, Clone)]
pub struct Row {
    pub dep: &'static Dep,
    pub status: Status,
    /// Whether this stage cannot run without it in the current configuration.
    pub required: bool,
}

impl Row {
    /// Whether this row stops a build: required and not usable.
    pub fn blocking(&self) -> bool {
        self.required && !self.status.ok()
    }
}

/// The sentence the Overview shows, e.g. "2 build dependencies are missing:
/// LLVM (clang-cl and lld-link), NASM."
pub fn summary(rows: &[Row]) -> String {
    let bad: Vec<&str> = rows
        .iter()
        .filter(|r| r.blocking())
        .map(|r| r.dep.name)
        .collect();
    match bad.len() {
        0 => "Every dependency the current configuration needs was found.".into(),
        1 => format!("{} needs attention before it can run.", bad[0]),
        n => format!("{n} dependencies need attention: {}.", bad.join(", ")),
    }
}

/// The rows that stop their stage.
pub fn blocking(rows: &[Row]) -> Vec<&Row> {
    rows.iter().filter(|r| r.blocking()).collect()
}

pub fn row<'a>(rows: &'a [Row], key: &str) -> Option<&'a Row> {
    rows.iter().find(|r| r.dep.key == key)
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// The PATH the build itself uses: the environment `vcvars64.bat` sets, with the
/// launcher's tool folders in front. A check made against the launcher's own
/// PATH would find compilers the build will not use.
fn search_path() -> String {
    // Exactly the PATH `toolchain::resolve` hands the build: the launcher's own
    // tool folders, then what `vcvars64.bat` set. A check made against the
    // launcher's inherited PATH would find tools the build never sees, and miss
    // the ones it does. A player build never runs `vcvars64.bat` or probes Visual Studio and the Windows SDK:
    // its search uses the carried tools and the usual install folders only.
    search_path_with(
        crate::player_build::player_mode(),
        || {
            crate::toolchain::dev_env()
                .ok()
                .and_then(|dev| {
                    dev.env
                        .iter()
                        .find(|(k, _)| k == "PATH")
                        .map(|(_, v)| v.clone())
                })
                .unwrap_or_default()
        },
        crate::toolchain::tool_path,
    )
}

/// The build's PATH from the launcher's tool folders and the `vcvars` PATH. A player build never reads the
/// `vcvars` environment: its PATH is the launcher's tool folders alone.
fn search_path_with(
    player: bool,
    vcvars: impl FnOnce() -> String,
    tools: impl FnOnce() -> String,
) -> String {
    let vcvars = if player { String::new() } else { vcvars() };
    let tools = tools();
    if vcvars.is_empty() {
        tools
    } else {
        format!("{tools}{}{vcvars}", crate::toolchain::PATH_SEPARATOR)
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dirs.iter().any(|d| same_path(d, &dir)) {
        dirs.push(dir);
    }
}

/// The directories in the PATH the build uses, in lookup order and without
/// duplicates. This is what [`ProgramSearch`] reports and what every detection
/// checks; keeping one list means a diagnostic cannot say one thing while the
/// detector does another.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in crate::toolchain::path_dirs(&search_path()) {
        push_unique_dir(&mut dirs, dir);
    }
    dirs
}

/// The executable names Windows resolves through `PATHEXT`, in the order the
/// Windows loader uses. On other platforms a program is named exactly.
fn executable_names(exe: &str) -> Vec<String> {
    let mut names = vec![exe.to_string()];
    if Path::new(exe).extension().is_none() && cfg!(windows) {
        for ext in ["com", "exe", "bat", "cmd"] {
            names.push(format!("{exe}.{ext}"));
        }
    }
    names
}

/// One program lookup, with the exact directories and file names it tries.
/// Keeping the list also lets `--check-toolchain` print the search instead of
/// saying only "not found" (#147).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProgramSearch {
    names: Vec<String>,
    directories: Vec<PathBuf>,
    /// A path from `NXRT_NASM`, checked before PATH and installer folders.
    explicit: Option<PathBuf>,
}

impl ProgramSearch {
    fn new(exe: &str, directories: Vec<PathBuf>) -> Self {
        Self {
            names: executable_names(exe),
            directories,
            explicit: None,
        }
    }

    fn with_explicit(mut self, path: PathBuf) -> Self {
        self.explicit = Some(path);
        self
    }

    fn find(&self) -> Option<PathBuf> {
        if let Some(path) = &self.explicit {
            if path.is_file() {
                return Some(path.clone());
            }
        }
        for dir in &self.directories {
            for name in &self.names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    fn describe(&self, label: &str) -> String {
        let mut out = format!(
            "{label} search:\n  executable names: {}\n  directories ({}):\n",
            self.names.join(", "),
            self.directories.len()
        );
        if let Some(path) = &self.explicit {
            out.push_str(&format!("  configured (NXRT_NASM): {}\n", path.display()));
        }
        for dir in &self.directories {
            out.push_str(&format!("    {}\n", dir.display()));
        }
        out
    }
}

/// PATH-style lookup. `Command` resolves `cmake` to `cmake.exe` on its own;
/// `Path::is_file` does not, so the extensions are tried here.
fn which(exe: &str) -> Option<PathBuf> {
    ProgramSearch::new(exe, search_dirs()).find()
}

/// The executable and every directory the NASM check tries. The directories
/// are the build PATH plus the common installer layouts even when they do not
/// exist yet, so installing NASM and pressing Check again does not require a
/// launcher restart.
fn nasm_search() -> ProgramSearch {
    let mut dirs = search_dirs();
    for dir in crate::toolchain::nasm_install_dirs() {
        push_unique_dir(&mut dirs, dir);
    }
    let search = ProgramSearch::new("nasm", dirs);
    match crate::toolchain::configured_nasm() {
        Some(path) => search.with_explicit(path),
        None => search,
    }
}

/// The NASM executable the build would run and the version it reports, or None when it does not answer.
fn nasm_version() -> Option<(String, PathBuf)> {
    let path = nasm_search().find()?;
    let text = run(&path, &["-v"])?;
    Some((first_version(&text)?, path))
}

/// Whether NASM is present at the version the engine needs. The build warning and the Requirements row use this same
/// lookup, so an explicit `NXRT_NASM` cannot make one say installed while the other says missing. A NASM older than
/// 2.14 is not usable: dav1d's assembly needs it.
pub fn nasm_available() -> bool {
    nasm_version().is_some_and(|(version, _)| compare(&version, &[2, 14]))
}

/// Whether a NASM the PC owns can be used, so the carried 1.5 MB copy is not downloaded over it. The carried copy must
/// not count here: it is what this check decides whether to install.
pub fn system_nasm_ready() -> bool {
    nasm_version().is_some_and(|(version, path)| !carried(&path) && compare(&version, &[2, 14]))
}

/// The full NASM diagnostic printed by `--check-toolchain`: every executable
/// name, every directory in lookup order, and the result (or the install line
/// to use when none of them contains NASM).
pub fn nasm_search_report() -> String {
    let search = nasm_search();
    let mut out = search.describe("NASM");
    match search.find() {
        Some(path) => {
            let version = run(&path, &["-v"]).and_then(|text| first_version(&text));
            out.push_str(&format!(
                "  result: found at {}{}\n",
                path.display(),
                version.map(|v| format!(" (version {v})")).unwrap_or_else(|| " (version could not be read)".into())
            ));
        }
        None => out.push_str(
            "  result: not found in any of those directories\n  install: winget install --id NASM.NASM --exact --source winget --accept-package-agreements --accept-source-agreements\n",
        ),
    }
    out
}

fn run(program: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("PATH", search_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The first version-looking token in a `--version` output (`cmake version
/// 4.4.4`, `ninja 1.13.2`, `nasm 2.16`), so one parser covers those tools.
pub fn first_version(text: &str) -> Option<String> {
    text.lines()
        .flat_map(|l| l.split_whitespace())
        .filter_map(|t| {
            // `git version 2.47.1.windows.1` and `NASM version 2.16.01 compiled
            // on ...`: the leading numeric part is the version; a build suffix
            // after it is the distributor's, not comparable across installs.
            let t = t.trim_end_matches(',').trim_start_matches('v');
            let end = t
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(t.len());
            let head = t[..end].trim_end_matches('.');
            crate::toolchain::version_parts(head).map(|_| head.to_string())
        })
        .next()
}

/// Compare what was found with a minimum. An empty minimum always passes.
pub fn compare(found: &str, min: &[u32]) -> bool {
    if min.is_empty() {
        return true;
    }
    let Some(got) = crate::toolchain::version_parts(found) else {
        return false;
    };
    let n = got.len().max(min.len());
    for i in 0..n {
        let a = got.get(i).copied().unwrap_or(0);
        let b = min.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    true
}

/// The .NET SDK majors in `dotnet --list-sdks`.
pub fn parse_dotnet_sdks(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|v| crate::toolchain::version_parts(v).is_some())
        .max_by(|a, b| crate::toolchain::version_parts(a).cmp(&crate::toolchain::version_parts(b)))
        .map(str::to_string)
}

/// The newest `Microsoft.NETCore.App` version in `dotnet --list-runtimes`.
pub fn parse_dotnet_runtimes(text: &str) -> Option<String> {
    text.lines()
        .filter(|l| l.starts_with("Microsoft.NETCore.App "))
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter(|v| crate::toolchain::version_parts(v).is_some())
        .max_by(|a, b| crate::toolchain::version_parts(a).cmp(&crate::toolchain::version_parts(b)))
        .map(str::to_string)
}

/// Every Python the build could use, most preferred first: the carried interpreter, the
/// engine's environment, then `python`, `py -3` and `python3`. `python` and `py` commonly
/// resolve to different installs, so each is asked its version; the build and the Python
/// row filter out the engine's own environment when choosing what creates it.
#[derive(Clone)]
pub struct Py {
    pub program: PathBuf,
    pub leading: Vec<&'static str>,
    pub version: String,
}

pub fn pythons() -> Vec<Py> {
    let mut out: Vec<Py> = Vec::new();
    let mut candidates: Vec<(PathBuf, Vec<&'static str>)> = Vec::new();
    if let Some(root) = crate::engine::root() {
        if cfg!(windows) {
            // The interpreter the Windows release carries, before any the PC has: it is the one the translator runs.
            for carried in [
                crate::portable::bin_dir_for(&root).join("python.exe"),
                root.join("tools").join("bin").join("python.exe"),
            ] {
                if carried.is_file() {
                    candidates.push((carried, Vec::new()));
                }
            }
            let venv = root
                .join("tools")
                .join(".venv")
                .join("Scripts")
                .join("python.exe");
            if venv.is_file() {
                candidates.push((venv, Vec::new()));
            }
        } else {
            // A Windows `python.exe` cannot run on a native Linux host, even when a shared/cross-used engine
            // folder still has one in tools/bin. Use the lifter venvs the Linux setup creates, then the system.
            for venv in ["tools/.venv/bin/python", "recomp/.venv/bin/python"] {
                let path = root.join(venv);
                if path.is_file() {
                    candidates.push((path, Vec::new()));
                }
            }
        }
    }
    if cfg!(not(windows)) {
        // The environment `linux::lifter_python` makes in the launcher's data folder on the first build of a
        // package that carries no venv. After that first build this check reports it, not a system Python.
        if let Some(path) = crate::config::Config::dir().map(|d| d.join("tools/pyenv/bin/python")) {
            if path.is_file() {
                candidates.push((path, Vec::new()));
            }
        }
    }
    if cfg!(windows) {
        candidates.push((PathBuf::from("python"), Vec::new()));
        candidates.push((PathBuf::from("py"), vec!["-3"]));
        candidates.push((PathBuf::from("python3"), Vec::new()));
    } else {
        candidates.push((PathBuf::from("python3"), Vec::new()));
        candidates.push((PathBuf::from("python"), Vec::new()));
    }
    for (program, leading) in candidates {
        let mut args = leading.clone();
        args.extend(["-c", "import sys;print('%d.%d.%d' % sys.version_info[:3])"]);
        let Some(text) = run(&program, &args) else {
            continue;
        };
        let Some(version) = first_version(&text) else {
            continue;
        };
        if out
            .iter()
            .any(|p| p.version == version && p.program == program)
        {
            continue;
        }
        out.push(Py {
            program,
            leading,
            version,
        });
    }
    out
}

fn status_for(found: Option<(String, Option<PathBuf>)>, min: &[u32]) -> Status {
    match found {
        Some((version, path)) if compare(&version, min) => Status::Ready { version, path },
        Some((version, path)) => Status::TooOld {
            found: version,
            path,
        },
        None => Status::Missing,
    }
}

fn versioned(exe: &str, args: &[&str]) -> Option<(String, Option<PathBuf>)> {
    let path = which(exe)?;
    let text = run(&path, args)?;
    let version = first_version(&text)?;
    Some((version, Some(path)))
}

/// The Visual Studio C++ tools row. Ready needs a complete MSVC toolset; a
/// newer install without the C++ workload, an incomplete toolset, a too-old
/// install and a failed survey each get their own answer.
fn vs_status(tc: &crate::toolchain::Toolchain) -> Status {
    if let (Some(vs), Some(msvc)) = (&tc.vs, &tc.msvc) {
        if msvc.is_complete() {
            return Status::Ready {
                version: format!("{} (MSVC {})", vs.version, msvc.version),
                path: Some(vs.path.clone()),
            };
        }
        return Status::Incomplete {
            found: format!("Visual Studio {} with MSVC {}", vs.version, msvc.version),
            path: Some(vs.path.clone()),
            why: format!(
                "the MSVC toolset is incomplete; missing {}. Open Visual Studio Installer, modify this install, and repair or add \"Desktop development with C++\"",
                msvc.missing().join(", ")
            ),
        };
    }
    if let Some(vs) = &tc.vs {
        return Status::Incomplete {
            found: format!("Visual Studio {}", vs.version),
            path: Some(vs.path.clone()),
            why: "no MSVC toolset was found under `VC\\Tools\\MSVC`. Open Visual Studio Installer, modify this install, and add \"Desktop development with C++\"".into(),
        };
    }
    if let Some(vs) = tc
        .vs_without_cpp
        .iter()
        .find(|i| i.major >= crate::toolchain::MIN_VS_MAJOR)
    {
        let problem =
            crate::toolchain::cpp_tools_problem(&vs.path).unwrap_or("the C++ workload is missing");
        let older = tc
            .vs_all
            .first()
            .map(|old| {
                format!(
                    " The C++ tools found in Visual Studio {} are older than 2022 (17).",
                    old.version
                )
            })
            .unwrap_or_default();
        return Status::Incomplete {
            found: format!("Visual Studio {}", vs.version),
            path: Some(vs.path.clone()),
            why: format!(
                "it is installed, but the C++ tools are missing ({problem}).{older} Open Visual Studio Installer, modify this install, and add \"Desktop development with C++\""
            ),
        };
    }
    if let Some(old) = tc.vs_all.first() {
        if old.version.trim().is_empty() {
            return Status::CheckFailed {
                why: format!(
                    "`vswhere.exe` could not read the version of the Visual Studio install at {}; repair the Visual Studio Installer",
                    old.path.display()
                ),
            };
        }
        return Status::TooOld {
            found: old.version.clone(),
            path: Some(old.path.clone()),
        };
    }
    if let Some(vs) = tc.vs_without_cpp.first() {
        let problem =
            crate::toolchain::cpp_tools_problem(&vs.path).unwrap_or("the C++ workload is missing");
        return Status::Incomplete {
            found: format!("Visual Studio {}", vs.version),
            path: Some(vs.path.clone()),
            why: format!(
                "it is older than 2022 (17) and has no C++ tools ({problem}); install Visual Studio 2022 Build Tools with \"Desktop development with C++\""
            ),
        };
    }
    if let Some(why) = &tc.vs_error {
        return Status::CheckFailed { why: why.clone() };
    }
    Status::Missing
}

/// The Windows 10/11 SDK row. The SDK `vcvars` names is the one the build's
/// `INCLUDE` and `LIB` point at, so it decides when there is one; otherwise the
/// scan of the registered SDK roots answers.
fn sdk_status(named: Option<crate::toolchain::Sdk>, scan: &crate::toolchain::SdkScan) -> Status {
    if let Some(sdk) = named {
        return if sdk.is_complete() {
            Status::Ready {
                version: sdk.version,
                path: Some(sdk.include),
            }
        } else {
            let found = format!("Windows SDK {}", sdk.version);
            let why = format!(
                "the SDK Visual Studio selected is incomplete; missing {}. Repair or add the Windows 11 SDK in Visual Studio Installer",
                sdk.missing().join(", ")
            );
            Status::Incomplete {
                found,
                path: Some(sdk.include),
                why,
            }
        };
    }
    if let Some(sdk) = scan.ready.first() {
        return Status::Ready {
            version: sdk.version.clone(),
            path: Some(sdk.include.clone()),
        };
    }
    if let Some(sdk) = scan.incomplete.first() {
        return Status::Incomplete {
            found: format!("Windows SDK {}", sdk.version),
            path: Some(sdk.include.clone()),
            why: format!(
                "the SDK installation is incomplete; missing {}. Repair or add the Windows 11 SDK in Visual Studio Installer, or install it from {}",
                sdk.missing().join(", "),
                WINDOWS_SDK_URL
            ),
        };
    }
    if let Some(why) = &scan.root_error {
        return Status::CheckFailed {
            why: format!(
                "the Windows SDK registry entry could not be read ({why}), so only the default Windows Kits folders were searched; repair or reinstall the Windows SDK"
            ),
        };
    }
    Status::Missing
}

/// A probe that looks ready is not enough for the row: `vcvars64.bat` is what
/// names the toolset and SDK the build will use, and a broken install fails
/// there. `env` is the result of reading it; a row that is already not ready
/// keeps its own answer.
fn vs_ready_with_env(
    status: Status,
    env: Result<(), String>,
    tc: &crate::toolchain::Toolchain,
) -> Status {
    if status.ok() {
        if let Err(why) = env {
            if let (Some(vs), Some(msvc)) = (&tc.vs, &tc.msvc) {
                return Status::Incomplete {
                    found: format!("Visual Studio {} with MSVC {}", vs.version, msvc.version),
                    path: Some(vs.path.clone()),
                    why,
                };
            }
        }
    }
    status
}

fn detect(dep: &'static Dep, bundled: Option<&Path>) -> Status {
    match dep.detect {
        Detect::PlayerRuntime => {
            let Some(root) = crate::engine::root() else {
                return Status::Incomplete {
                    found: "the engine folder".into(),
                    path: None,
                    why: "engine/weavecore was not found, so the bundled runtime cannot be located".into(),
                };
            };
            if let Some(rt) = crate::player_build::runtime(&root) {
                let mb = std::fs::metadata(&rt.dll).map(|m| m.len() as f64 / 1e6).unwrap_or(0.0);
                Status::Ready {
                    version: format!("prebuilt for this release ({mb:.0} MB)"),
                    path: Some(rt.dll),
                }
            } else if crate::player_build::payload_started(&root) {
                let why = crate::player_build::payload_problem(&root)
                    .err()
                    .unwrap_or_else(|| "a file of the payload is missing".into());
                Status::Incomplete {
                    found: "the bundled runtime".into(),
                    path: Some(root.join("tools").join("build")),
                    why: format!("{why}. Extract the release zip again to restore it"),
                }
            } else {
                Status::NotNeeded {
                    why: "this source checkout builds the runtime from source with the developer toolchain; release packages bundle it",
                }
            }
        }
        Detect::Zig => match crate::engine::root().and_then(|r| crate::player_build::zig(&r)) {
            Some(path) => Status::Ready {
                version: crate::player_build::ZIG_VERSION.into(),
                path: Some(path),
            },
            None => Status::FirstBuild {
                why: format!(
                    "EmblemWeave downloads Zig {} automatically when it is first needed (about {} MB); no separate install is needed.",
                    crate::player_build::ZIG_VERSION,
                    crate::player_build::ZIG_BYTES / 1_000_000
                ),
            },
        },
        Detect::VsCpp => {
            let tc = crate::toolchain::probe();
            let status = vs_status(&tc);
            let env = if status.ok() {
                crate::toolchain::dev_env().map(|_| ())
            } else {
                Ok(())
            };
            vs_ready_with_env(status, env, &tc)
        }
        Detect::WindowsSdk => {
            // The SDK the build gets is the one `vcvars` selects, which may sit
            // on another drive. When there is no Visual Studio to ask, the scan
            // of the registered SDK roots still says whether an SDK is installed.
            let named = crate::toolchain::dev_env()
                .ok()
                .and_then(|dev| crate::toolchain::sdk_named_by(&dev.vars));
            let scan = if named.is_some() {
                crate::toolchain::SdkScan::default()
            } else {
                crate::toolchain::sdk_scan()
            };
            sdk_status(named, &scan)
        }
        Detect::ClangUnix => {
            let cc = versioned("clang", &["--version"]);
            let cxx = versioned("clang++", &["--version"]);
            match (cc, cxx) {
                (Some((version, path)), Some(_)) => {
                    status_for(Some((version, path)), dep.min_parts)
                }
                (Some((version, path)), None) => Status::TooOld {
                    found: format!("{version} (clang++ is not on PATH)"),
                    path,
                },
                _ => Status::Missing,
            }
        }
        Detect::Clang => {
            let tc = crate::toolchain::probe();
            match &tc.clang {
                Some(c) if c.major < crate::toolchain::MIN_CLANG_MAJOR => Status::TooOld {
                    found: c.version.clone(),
                    path: Some(c.exe.clone()),
                },
                Some(c) if c.lld_link().is_none() => Status::TooOld {
                    found: format!("{} (no lld-link)", c.version),
                    path: Some(c.exe.clone()),
                },
                Some(c) => Status::Ready {
                    version: c.version.clone(),
                    path: Some(c.exe.clone()),
                },
                None => Status::Missing,
            }
        }
        Detect::Cmake => status_for(versioned("cmake", &["--version"]), dep.min_parts),
        Detect::Ninja => status_for(versioned("ninja", &["--version"]), dep.min_parts),
        Detect::Nasm => {
            let found = nasm_version().map(|(version, path)| (version, Some(path)));
            status_for(found, dep.min_parts)
        }
        Detect::Git => status_for(versioned("git", &["--version"]), dep.min_parts),
        Detect::Pwsh => status_for(
            versioned(
                "pwsh",
                &[
                    "-NoProfile",
                    "-Command",
                    "$PSVersionTable.PSVersion.ToString()",
                ],
            ),
            dep.min_parts,
        ),
        Detect::Uv => status_for(versioned("uv", &["--version"]), dep.min_parts),
        Detect::DotnetSdk => {
            let Some(dotnet) = which("dotnet.exe") else {
                return Status::Missing;
            };
            let Some(text) = run(&dotnet, &["--list-sdks"]) else {
                return Status::TooOld {
                    found: "dotnet is present but --list-sdks failed (a runtime without the CLI)"
                        .into(),
                    path: Some(dotnet),
                };
            };
            match parse_dotnet_sdks(&text) {
                Some(v) => status_for(Some((v, Some(dotnet))), dep.min_parts),
                None => Status::Missing,
            }
        }
        Detect::DotnetRuntime => {
            let Some(dotnet) = which("dotnet.exe") else {
                return Status::Missing;
            };
            let text = run(&dotnet, &["--list-runtimes"]).unwrap_or_default();
            status_for(
                parse_dotnet_runtimes(&text).map(|v| (v, Some(dotnet))),
                dep.min_parts,
            )
        }
        Detect::Translator => match bundled {
            Some(exe) => Status::Ready {
                version: "bundled with this release (carries its own .NET runtime)".into(),
                path: Some(exe.to_path_buf()),
            },
            None => match crate::engine::root() {
                Some(root) => {
                    let dll = root
                        .join("tools")
                        .join("shaders")
                        .join("build")
                        .join("bin")
                        .join("Release")
                        .join("net10.0")
                        .join("spirv_harness.dll");
                    if dll.is_file() {
                        Status::Ready {
                            version: "built here; runs through dotnet".into(),
                            path: Some(dll),
                        }
                    } else {
                        Status::Missing
                    }
                }
                None => Status::Missing,
            },
        },
        Detect::Python => {
            // The interpreter the release carries wins over a newer one installed on the PC: the build's packages were
            // pinned against it. A carried interpreter that cannot make a venv is reported, not silently skipped: it
            // shadows anything on PATH, so the build would use it and fail.
            let all: Vec<Py> = pythons()
                .into_iter()
                .filter(|p| !is_engine_venv(&p.program))
                .collect();
            let carried_py = all.iter().find(|p| carried(&p.program)).cloned();
            if let Some(p) = carried_py {
                let name = p.program.to_string_lossy().into_owned();
                let path = which(&name).unwrap_or_else(|| p.program.clone());
                if !compare(&p.version, dep.min_parts) {
                    return Status::TooOld {
                        found: p.version,
                        path: Some(path),
                    };
                }
                return match python_capabilities_for(&p) {
                    Ok(version) => Status::Ready {
                        version,
                        path: Some(path),
                    },
                    Err(why) => Status::Incomplete {
                        found: p.version,
                        path: Some(path),
                        why: format!(
                            "{why}. {}",
                            if cfg!(windows) {
                                "Run EmblemWeave.exe --fetch-tools (or Repair on Overview) to replace the carried Python, then press Check again"
                            } else {
                                "Install Python 3 with the venv and pip modules, then press Check again"
                            }
                        ),
                    },
                };
            }
            // Nothing carried: the newest system interpreter that can do the job wins. A version that is fine but
            // incomplete is reported instead of `Missing`, so the row names the actual problem.
            let mut candidates = all;
            candidates.sort_by(|a, b| {
                crate::toolchain::version_parts(&b.version)
                    .cmp(&crate::toolchain::version_parts(&a.version))
            });
            let mut problem: Option<Status> = None;
            for p in candidates {
                let name = p.program.to_string_lossy().into_owned();
                let path = which(&name).unwrap_or_else(|| p.program.clone());
                if !compare(&p.version, dep.min_parts) {
                    problem.get_or_insert(Status::TooOld {
                        found: p.version,
                        path: Some(path),
                    });
                    continue;
                }
                match python_capabilities_for(&p) {
                    Ok(version) => {
                        return Status::Ready {
                            version,
                            path: Some(path),
                        }
                    }
                    Err(why) => {
                        problem.get_or_insert(Status::Incomplete {
                            found: p.version,
                            path: Some(path),
                            why: format!(
                                "{why}. {}",
                                if cfg!(windows) {
                                    "Run EmblemWeave.exe --fetch-tools (or press Repair on Overview) to restore the carried Python 3.12; the launcher downloads it automatically"
                                } else {
                                    "The launcher downloads its own Python runtime when no system Python can create a virtual environment; press Decode main module or run EmblemWeave --provision-zbic to provision it"
                                }
                            ),
                        });
                    }
                }
            }
            problem.unwrap_or(Status::Missing)
        }
        Detect::Zbic => {
            // Ask the dependency provisioner: it knows every interpreter the launcher and the build use, checks the
            // package version and the ZBIC roundtrip, and reports an existing but broken or outdated environment.
            match crate::provision::zbic_detect() {
                Some(Ok((version, path))) => Status::Ready {
                    version,
                    path: Some(path),
                },
                Some(Err(why)) => Status::Incomplete {
                    found: "the launcher-managed Python environment".into(),
                    path: None,
                    why,
                },
                None => Status::Missing,
            }
        }
        Detect::CCompiler => match crate::jobs::cc_command() {
            Some(cmd) => Status::Ready {
                version: cmd.join(" "),
                path: None,
            },
            None => Status::Missing,
        },
        #[cfg(target_os = "linux")]
        Detect::SpirvVal => {
            // The Linux dependency manager knows every place a validator may live: SPIRV_VAL / NXRT_SPIRV_VAL,
            // VULKAN_SDK, the launcher-managed copy under {data}/tools and PATH. The registry reports its verdict.
            let status = crate::dep_manager::spirv_status();
            match status.state {
                crate::dep_manager::State::Ready => Status::Ready {
                    version: status.version.unwrap_or_else(|| "installed".into()),
                    path: status.path,
                },
                crate::dep_manager::State::Outdated => Status::TooOld {
                    found: format!("spirv-val {}", status.version.unwrap_or_default()),
                    path: status.path,
                },
                crate::dep_manager::State::Missing => Status::Incomplete {
                    found: "spirv-val".into(),
                    path: None,
                    why: if status.why.is_empty() {
                        status.detail
                    } else {
                        status.why
                    },
                },
                crate::dep_manager::State::Incomplete => Status::Incomplete {
                    found: "spirv-val".into(),
                    path: status.path,
                    why: if status.detail.is_empty() {
                        status.why
                    } else {
                        status.detail
                    },
                },
            }
        }
        Detect::Bash => status_for(versioned("bash", &["--version"]), dep.min_parts),
        Detect::Dav1d => {
            let found = versioned("pkg-config", &["--modversion", "dav1d"]).or_else(|| {
                Path::new("/usr/include/dav1d/dav1d.h")
                    .is_file()
                    .then(|| ("installed".to_string(), None))
            });
            status_for(found, dep.min_parts)
        }
        Detect::PythonReqs => {
            // `build_game.sh` uses tools/.venv when it is executable and otherwise falls back to python3, so check
            // only the interpreter it would select. A system Python with the packages must not hide a broken venv.
            let Some(py) = pythons().into_iter().next() else {
                return Status::Missing;
            };
            let mut args = py.leading.clone();
            args.extend([
                "-c",
                "import capstone, lz4, zbic, zstandard; print('lifter packages import')",
            ]);
            match run(&py.program, &args) {
                Some(_) => Status::Ready {
                    version: "lifter packages import".into(),
                    path: Some(py.program),
                },
                None => {
                    #[cfg(target_os = "linux")]
                    {
                        // A package carries no environment: the first build makes one in the launcher's data
                        // folder and installs the packages into it. Say that instead of calling the build
                        // broken, and keep the real failure when the environment cannot be made.
                        if let Some(problem) = crate::linux::lifter_setup_problem() {
                            return Status::Incomplete {
                                found: "the lifter environment".into(),
                                path: Some(py.program.clone()),
                                why: problem,
                            };
                        }
                        let env = crate::config::Config::dir()
                            .map(|d| d.join("tools/pyenv"))
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "the launcher's data folder".into());
                        Status::FirstBuild {
                            why: format!(
                                "The first build makes {env} and installs capstone, lz4, zbic and zstandard into it."
                            ),
                        }
                    }
                    #[cfg(not(target_os = "linux"))]
                    Status::Missing
                }
            }
        }
    }
}

/// Whether this dependency is needed in the current configuration. A bundled
/// translator is the case that matters: it removes the .NET SDK requirement.
pub fn needed(dep: &Dep, bundled: bool) -> bool {
    match dep.need {
        Need::Always => true,
        Need::OnlyWhenUnbundled => !bundled,
        // A source build needs it; check() clears it when the prebuilt player runtime is in this engine tree.
        Need::SourceOnly => true,
        Need::Optional => false,
    }
}

/// Ask every dependency. The translator is resolved first, so the rows that
/// depend on it (the .NET SDK, the runtime) are judged with it in hand.
///
/// The persistent Windows PATH is re-read first: a running process keeps the
/// PATH it was started with, so a folder an installer appended in the meantime
/// is only visible through the registry (#147). The `vcvars` environment is read
/// again as well, so a Visual Studio or SDK installed while the launcher is open
/// changes the SDK row on the next check.
pub fn check() -> Vec<Row> {
    crate::toolchain::refresh_installed_path();
    crate::toolchain::refresh_dev_env();
    let bundled = crate::engine::bundled_harness();
    // A release package carries the prebuilt runtime under tools/build: the launcher then builds the game with Zig
    // and Python only. A checkout without it (or with only part of it) keeps the developer toolchain rows.
    let player = crate::player_build::player_mode();
    active()
        .iter()
        .map(|dep| {
            row_state(dep, bundled.is_some(), player, || {
                detect(dep, bundled.as_deref())
            })
        })
        .collect()
}

/// One row's required flag and status for the current configuration. A player build (release package with the prebuilt
/// runtime) neither requires nor probes the source-only tools (Visual Studio, the Windows SDK, LLVM, CMake, Ninja,
/// NASM); its own rows are the bundled runtime and the managed Zig compiler. `detect` is skipped for every row whose
/// status is already settled, so a player build never runs `vswhere` or `vcvars64.bat`.
fn row_state(
    dep: &'static Dep,
    bundled: bool,
    player: bool,
    detect: impl FnOnce() -> Status,
) -> Row {
    let source_only = dep.need == Need::SourceOnly;
    let player_row = matches!(dep.detect, Detect::PlayerRuntime | Detect::Zig);
    let required = if player_row {
        player
    } else if source_only {
        !player && needed(dep, bundled)
    } else {
        needed(dep, bundled)
    };
    let status = if source_only && player {
        Status::NotNeeded {
            why: "the release builds the game with its bundled runtime and Zig; this is only needed for a source checkout",
        }
    } else if dep.detect == Detect::Zig && !player {
        Status::NotNeeded {
            why: "a source checkout builds the game with clang-cl from the carried toolchain; Zig is only the player build's compiler",
        }
    } else if dep.detect == Detect::DotnetRuntime && !required {
        Status::NotNeeded {
            why: "the bundled translator carries its own runtime",
        }
    } else if dep.detect == Detect::DotnetSdk && bundled {
        Status::NotNeeded {
            why: "the release carries the shader translator, so nothing is built with .NET here",
        }
    } else {
        detect()
    };
    Row {
        dep,
        status,
        required,
    }
}

/// The last report, if one has been computed. The page draws from this so a
/// frame never waits for `vswhere`, `dotnet` and a `vcvars` run.
pub fn cached() -> Option<Vec<Row>> {
    CACHE.lock().ok().and_then(|c| c.clone())
}

/// Number of required rows that block a build, without cloning the whole report.
pub fn cached_blocking_count() -> Option<usize> {
    CACHE.lock().ok().and_then(|c| {
        c.as_ref()
            .map(|rows| rows.iter().filter(|r| r.blocking()).count())
    })
}

/// Compute the report again. This is what "Check again" calls, and it is the
/// only way the page changes its mind: nothing needs a launcher restart, because
/// every detector looks in the folders a fresh install lands in and the
/// persistent Windows PATH is re-read first.
pub fn refresh() -> Vec<Row> {
    let rows = check();
    if let Ok(mut c) = CACHE.lock() {
        *c = Some(rows.clone());
    }
    rows
}

/// Compute the report once, for the background thread that warms it at start-up.
pub fn warm() {
    let _ = refresh();
}

static CACHE: std::sync::Mutex<Option<Vec<Row>>> = std::sync::Mutex::new(None);

/// The rows that stop a particular stage.
pub fn blocking_for(rows: &[Row], stage: Stage) -> Vec<&Row> {
    rows.iter()
        .filter(|r| r.blocking() && r.dep.stages.contains(&stage))
        .collect()
}

/// The install lines for everything that blocks, in registry order. Winget lines
/// and pip commands are returned; wording-only fixes are not, and the caller
/// shows them as text.
pub fn install_lines(rows: &[Row]) -> Vec<String> {
    let mut out = Vec::new();
    for row in blocking(rows) {
        if let Some(install) = row.dep.install {
            let line = install.line().to_string();
            if install.runnable() && !out.contains(&line) {
                out.push(line);
            }
        }
    }
    out
}

/// The changes a person has to make by hand, for the rows that block and have no
/// runnable install line.
pub fn manual_fixes(rows: &[Row]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for text in blocking(rows)
        .into_iter()
        .filter_map(|r| match r.dep.install {
            Some(Install::Manual(text)) => Some(text.to_string()),
            Some(Install::Provisioned(_)) => None,
            None => Some(format!("{}: {}", r.dep.name, r.dep.note)),
            _ => None,
        })
    {
        if !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Documentation, from the same registry
// ---------------------------------------------------------------------------

/// The markdown table in `README.md` and `docs/TROUBLESHOOTING.md`. A test
/// compares those files with this text, so the docs cannot describe a different
/// set of requirements than the launcher checks.
pub fn markdown() -> String {
    markdown_for(DEPS)
}

/// The table for the host actually running the command. `--print-requirements` on Linux lists the native
/// toolchain rather than the Windows one. The checked-in docs keep using [`markdown`] because they describe
/// the Windows release.
pub fn active_markdown() -> String {
    markdown_for(active())
}

fn markdown_for(deps: &[Dep]) -> String {
    let mut s = String::from(
        "| Dependency | Needed for | Version | Missing it |\n| --- | --- | --- | --- |\n",
    );
    for dep in deps {
        let needed_for = if dep.need == Need::Optional {
            format!(
                "{} (optional)",
                dep.stages
                    .iter()
                    .map(|s| s.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else if dep.need == Need::OnlyWhenUnbundled {
            format!(
                "{} (only without the bundled translator)",
                dep.stages
                    .iter()
                    .map(|s| s.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else if dep.need == Need::SourceOnly {
            format!(
                "{} (source builds only)",
                dep.stages
                    .iter()
                    .map(|s| s.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            dep.stages
                .iter()
                .map(|s| s.label())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let version = dep.min.unwrap_or("any");
        let missing = match dep.install {
            Some(i) => format!("`{}`", i.line()),
            None => dep.note.to_string(),
        };
        s.push_str(&format!(
            "| {} | {needed_for} | {version} | {missing} |\n",
            dep.name
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    /// The packages the build installs itself are a note, not a fault: a check that called them missing sent
    /// the player looking for an install step the build already does.
    #[test]
    fn the_first_build_row_does_not_block() {
        // The lifter-package row exists in the Linux registry only. The rule this test covers is the same on
        // both platforms, so it reads the row from the list that declares it instead of the host's list.
        let dep = LINUX_DEPS
            .iter()
            .chain(DEPS.iter())
            .find(|d| d.key == "python-reqs")
            .unwrap();
        let status = Status::FirstBuild {
            why: "installed on the first build".into(),
        };
        assert!(status.ok());
        assert_eq!(status.label(), "First build");
        assert!(!Row {
            dep,
            status: status.clone(),
            required: true,
        }
        .blocking());
        // A real problem in the same row still stops the build and carries its reason.
        let broken = Status::Incomplete {
            found: "the lifter environment".into(),
            path: None,
            why: "python3-venv is not installed".into(),
        };
        assert!(!broken.ok());
        assert!(Row {
            dep,
            status: broken,
            required: true,
        }
        .blocking());
    }

    use super::*;

    fn dep(key: &str) -> &'static Dep {
        DEPS.iter().find(|d| d.key == key).unwrap()
    }

    /// The requirements doc and the troubleshooting guide carry this table verbatim, so a
    /// registry change that is not written into both is a failing test rather
    /// than a release whose docs describe something else.
    #[test]
    fn the_docs_tables_match_the_registry() {
        let want = markdown();
        let start = "<!-- requirements:start -->";
        let end = "<!-- requirements:end -->";
        for rel in [
            "../../docs/REQUIREMENTS.md",
            "../../docs/TROUBLESHOOTING.md",
        ] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let open = text
                .find(start)
                .unwrap_or_else(|| panic!("{rel} has no {start}"));
            let close = text[open..]
                .find(end)
                .expect("unterminated requirements block")
                + open;
            // A Windows checkout with `core.autocrlf` gives this file CRLF line endings; the table generated from the registry
            // never has them, and the comparison is about content, not endings.
            let block = text[open + start.len()..close].replace("\r\n", "\n");
            let have = block.trim_start_matches(['\r', '\n']).trim_end();
            assert_eq!(
                have,
                want.trim_end(),
                "{rel} lists different requirements than the registry; run `EmblemWeave.exe --print-requirements` and put its output between the markers"
            );
        }
    }

    #[test]
    fn a_bundled_translator_removes_the_dotnet_requirement() {
        assert!(
            needed(dep("translator"), true),
            "the translator itself is always needed"
        );
        assert!(
            !needed(dep("dotnet-sdk"), true),
            "a bundled translator must not require the SDK"
        );
        assert!(
            needed(dep("dotnet-sdk"), false),
            "without one, the SDK builds it"
        );
        assert!(
            !needed(dep("dotnet-runtime"), true),
            "the bundled one carries its runtime"
        );
        assert!(
            !needed(dep("dotnet-runtime"), false),
            "a published build does not need it either"
        );
        assert!(
            needed(dep("python"), true),
            "decoding needs Python either way"
        );
        // Nothing in the registry can install the translator on a player's behalf,
        // so no install line may ask for it.
        assert_eq!(dep("translator").install, None);
    }

    #[test]
    fn versions_compare_by_number_not_by_text() {
        assert!(compare("23.1.5", &[23]));
        assert!(!compare("22.1.8", &[23]));
        assert!(compare("10.0.28000.0", &[10]));
        assert!(!compare("3.20.5", &[3, 25]));
        assert!(compare("3.25.0", &[3, 25]));
        assert!(compare("4.4.4", &[3, 25]));
        assert!(!compare("1.9.9", &[2, 14]), "NASM 1 is older than 2.14");
        assert!(compare("anything", &[]), "no minimum means any version");
        assert!(!compare("not a version", &[1]));
    }

    /// #147 needs an answer that can be read from a report, not one that requires guessing which folders the
    /// launcher tried. The test checks the same structure that drives detection: every name and every directory appears
    /// in the report, and the first present candidate is the one returned.
    #[test]
    fn nasm_search_reports_every_directory_and_executable_name() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing");
        // An installer directory with spaces is the shape that used to be split
        // by naive PATH handling.
        let found_dir = temp.path().join("Program Files").join("NASM");
        std::fs::create_dir_all(&found_dir).unwrap();
        let found = found_dir.join(if cfg!(windows) { "nasm.exe" } else { "nasm" });
        std::fs::write(&found, b"").unwrap();

        let search = ProgramSearch::new("nasm", vec![missing.clone(), found_dir.clone()]);
        assert_eq!(search.find(), Some(found));
        let report = search.describe("NASM");
        for dir in [&missing, &found_dir] {
            assert!(report.contains(&dir.display().to_string()), "{report}");
        }
        for name in &search.names {
            assert!(report.contains(name), "{report}");
        }
        assert!(report.contains("directories (2)"), "{report}");

        #[cfg(windows)]
        assert_eq!(
            search.names,
            ["nasm", "nasm.com", "nasm.exe", "nasm.bat", "nasm.cmd"]
        );
    }

    /// #147: the old launcher filtered the known NASM folders when its tool PATH
    /// was first built, so a NASM installed while the launcher was open was not
    /// found by **Check again**. A search built from the folder list must see a
    /// candidate that appears later.
    #[test]
    fn nasm_search_sees_an_install_that_appears_after_startup() {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("Program Files").join("NASM");
        let search = ProgramSearch::new("nasm", vec![install.clone()]);
        assert_eq!(search.find(), None, "the folder does not exist yet");

        std::fs::create_dir_all(&install).unwrap();
        let exe = install.join(if cfg!(windows) { "nasm.exe" } else { "nasm" });
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(
            search.find(),
            Some(exe),
            "without restarting, the new install is visible"
        );
    }

    /// #147 follow-up: an installer appends its folder to the persistent PATH,
    /// which a running process does not inherit. That folder has to be searched
    /// by **Check again**, not only the known installer layouts.
    #[test]
    fn nasm_is_found_in_a_path_folder_added_after_startup() {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("Program Files").join("NASM");
        std::fs::create_dir_all(&install).unwrap();
        let exe = install.join(if cfg!(windows) { "nasm.exe" } else { "nasm" });
        std::fs::write(&exe, b"").unwrap();

        // The process PATH is stale: it names neither the new folder nor any
        // known installer layout. The fresh folder comes from the registry read.
        let inherited = temp.path().join("old-path").display().to_string();
        let installed = vec![install.display().to_string()];
        let path = crate::toolchain::build_path(&[], &installed, &inherited);
        let search = ProgramSearch::new("nasm", crate::toolchain::path_dirs(&path));
        assert_eq!(
            search.find(),
            Some(exe),
            "the folder added after startup is searched"
        );
    }

    /// The explicit override is what a person can use when NASM is outside every
    /// folder the installer layouts know about. It must win over a stale PATH,
    /// and the diagnostic must name it.
    #[test]
    fn nasm_search_prefers_an_explicit_executable() {
        let temp = tempfile::tempdir().unwrap();
        let explicit_dir = temp.path().join("Custom Tools");
        std::fs::create_dir_all(&explicit_dir).unwrap();
        let explicit = explicit_dir.join(if cfg!(windows) { "nasm.exe" } else { "nasm" });
        std::fs::write(&explicit, b"").unwrap();

        let search = ProgramSearch::new("nasm", Vec::new()).with_explicit(explicit.clone());
        assert_eq!(search.find(), Some(explicit.clone()));
        let report = search.describe("NASM");
        assert!(report.contains("configured (NXRT_NASM)"), "{report}");
        assert!(report.contains(&explicit.display().to_string()), "{report}");
    }

    #[test]
    fn a_missing_explicit_nasm_falls_back_to_a_real_install() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing NASM.exe");
        let real_dir = temp.path().join("real NASM");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real = real_dir.join(if cfg!(windows) { "nasm.exe" } else { "nasm" });
        std::fs::write(&real, b"").unwrap();

        let search = ProgramSearch::new("nasm", vec![real_dir.clone()]).with_explicit(missing);
        assert_eq!(search.find(), Some(real));
        assert!(search.describe("NASM").contains("configured (NXRT_NASM)"));
    }

    /// A present executable that cannot answer is not a working NASM. This is
    /// the detection layer's version check, not a file-existence shortcut.
    #[test]
    fn a_nasm_that_cannot_answer_the_version_probe_is_not_ready() {
        let temp = tempfile::tempdir().unwrap();
        let absent = ProgramSearch::new("nasm", vec![temp.path().join("empty")]);
        assert_eq!(
            absent.find(),
            None,
            "a genuinely missing NASM must stay missing"
        );

        let broken = temp
            .path()
            .join(if cfg!(windows) { "nasm.exe" } else { "nasm" });
        std::fs::write(&broken, b"not an executable").unwrap();
        let search = ProgramSearch::new("nasm", vec![temp.path().to_path_buf()]);
        assert_eq!(search.find(), Some(broken.clone()));
        assert_eq!(
            run(&broken, &["-v"]),
            None,
            "the failed version probe must be visible"
        );
    }

    #[test]
    fn the_first_version_is_read_from_the_usual_outputs() {
        assert_eq!(
            first_version("cmake version 4.4.4").as_deref(),
            Some("4.4.4")
        );
        assert_eq!(first_version("1.13.2").as_deref(), Some("1.13.2"));
        assert_eq!(
            first_version("NASM version 2.16.01 compiled on Apr 17 2023").as_deref(),
            Some("2.16.01")
        );
        assert_eq!(
            first_version("git version 2.47.1.windows.1").as_deref(),
            Some("2.47.1")
        );
        assert_eq!(first_version("no digits here"), None);
    }

    #[test]
    fn dotnet_sdk_and_runtime_lists_are_read_separately() {
        let sdks = "\
8.0.404 [C:\\Program Files\\dotnet\\sdk]
10.0.100 [C:\\Program Files\\dotnet\\sdk]
9.0.203 [C:\\Program Files\\dotnet\\sdk]
";
        assert_eq!(parse_dotnet_sdks(sdks).as_deref(), Some("10.0.100"));
        // A runtime-only install lists no SDKs, which is what made the old check take `dotnet.exe` for an SDK.
        assert_eq!(parse_dotnet_sdks(""), None);
        let runtimes = "\
Microsoft.AspNetCore.App 10.0.0 [C:\\Program Files\\dotnet\\shared\\Microsoft.AspNetCore.App]
Microsoft.NETCore.App 8.0.11 [C:\\Program Files\\dotnet\\shared\\Microsoft.NETCore.App]
Microsoft.NETCore.App 10.0.0 [C:\\Program Files\\dotnet\\shared\\Microsoft.NETCore.App]
";
        assert_eq!(parse_dotnet_runtimes(runtimes).as_deref(), Some("10.0.0"));
        assert_eq!(
            parse_dotnet_runtimes("Microsoft.NETCore.App 8.0.11 [x]").as_deref(),
            Some("8.0.11")
        );
    }

    #[test]
    fn a_status_says_what_is_wrong_and_what_is_installed() {
        let ready = Status::Ready {
            version: "4.4.4".into(),
            path: Some(PathBuf::from("C:\\CMake\\bin\\cmake.exe")),
        };
        assert!(ready.ok());
        assert_eq!(ready.label(), "Installed");
        assert!(ready.detail().contains("4.4.4"));
        let old = Status::TooOld {
            found: "3.20.5".into(),
            path: None,
        };
        assert!(!old.ok());
        assert_eq!(old.label(), "Too old");
        let missing = Status::Missing;
        assert_eq!(missing.detail(), "not found");
        let incomplete = Status::Incomplete {
            found: "3.12.8".into(),
            path: Some(PathBuf::from("C:\\EmblemWeave\\tools\\bin\\python.exe")),
            why: "No module named venv".into(),
        };
        assert!(
            !incomplete.ok(),
            "a version that cannot build must not count as ready"
        );
        assert_eq!(incomplete.label(), "Incomplete");
        assert!(
            incomplete.detail().contains("No module named venv"),
            "{}",
            incomplete.detail()
        );
        assert!(
            incomplete.detail().contains("python.exe"),
            "the path is named: {}",
            incomplete.detail()
        );
        let skipped = Status::NotNeeded {
            why: "the release carries the shader translator",
        };
        assert!(skipped.ok(), "not needed must not block anything");
        assert_eq!(skipped.label(), "Not needed");
    }

    #[test]
    fn the_summary_names_the_rows_that_block_and_nothing_else() {
        let rows = vec![
            Row {
                dep: dep("clang"),
                status: Status::Missing,
                required: true,
            },
            Row {
                dep: dep("dotnet-sdk"),
                status: Status::Missing,
                required: false,
            },
            Row {
                dep: dep("cmake"),
                status: Status::Ready {
                    version: "4.4.4".into(),
                    path: None,
                },
                required: true,
            },
        ];
        assert_eq!(
            blocking(&rows).len(),
            1,
            "only the required missing row blocks"
        );
        let text = summary(&rows);
        assert!(text.contains("LLVM (clang-cl and lld-link)"), "{text}");
        assert!(!text.contains("CMake"), "{text}");
        assert!(
            !text.contains(".NET"),
            "an unbundled row must not be reported: {text}"
        );
    }

    #[test]
    fn the_docs_table_lists_every_dependency_once() {
        let table = markdown();
        for dep in DEPS {
            assert_eq!(
                table.matches(&format!("| {} |", dep.name)).count(),
                1,
                "{} appears once",
                dep.name
            );
        }
        assert!(
            table.contains("only without the bundled translator"),
            "the .NET SDK's condition is in the table"
        );
        assert!(table.contains("`winget install --id LLVM.LLVM"));
    }

    /// The native Linux build must never be blocked by a Windows-only component. This is the regression
    /// that made a fresh Linux install show Visual Studio, the Windows SDK and NASM as missing.
    #[test]
    fn the_linux_registry_uses_native_tools_only() {
        let names: Vec<&str> = LINUX_DEPS.iter().map(|d| d.name).collect();
        for windows_only in ["Visual Studio", "Windows", "NASM", "PowerShell", ".NET"] {
            assert!(
                !names.iter().any(|name| name.contains(windows_only)),
                "the Linux registry still asks for {windows_only}: {names:?}"
            );
        }
        for key in [
            "clang",
            "cmake",
            "ninja",
            "bash",
            "python",
            "python-reqs",
            "dav1d",
            #[cfg(target_os = "linux")]
            "spirv-val",
            "translator",
        ] {
            assert!(
                LINUX_DEPS.iter().any(|d| d.key == key),
                "the Linux registry is missing {key}"
            );
        }
    }

    /// No Linux row may show a Windows installer command, shell name or executable path anywhere the
    /// Requirements page renders it (name, install instruction or note).
    #[test]
    fn the_linux_registry_never_offers_windows_installers() {
        for dep in LINUX_DEPS {
            let mut text = format!("{} {}", dep.name, dep.note);
            if let Some(install) = dep.install {
                text.push(' ');
                text.push_str(install.line());
            }
            for windows_only in [
                "winget",
                "PowerShell",
                "python.exe",
                "%APPDATA%",
                "EmblemWeave.exe",
            ] {
                assert!(
                    !text.contains(windows_only),
                    "the Linux row {} still mentions {windows_only}: {text}",
                    dep.key
                );
            }
        }
    }

    /// The engine venv has a different interpreter path on Unix, so the Linux Python row must not
    /// mistake `tools/.venv/bin/python` for a system interpreter that can create the venv itself.
    #[test]
    fn the_engine_venv_path_matches_the_host_layout() {
        let root = Path::new("/tmp/emblemweave-engine");
        let venv = engine_venv_python(root);
        if cfg!(windows) {
            assert_eq!(venv, root.join("tools/.venv/Scripts/python.exe"));
        } else {
            assert_eq!(venv, root.join("tools/.venv/bin/python"));
        }
        assert!(same_path(&venv, &engine_venv_python(root)));
        assert!(!same_path(Path::new("/usr/bin/python3"), &venv));
    }

    #[test]
    fn a_player_build_search_path_never_reads_the_visual_studio_environment() {
        let mut probed = false;
        let path = search_path_with(
            true,
            || {
                probed = true;
                r"C:\VS\bin".into()
            },
            || r"C:\tools".into(),
        );
        assert!(
            !probed,
            "a player build must not run vcvars64.bat or probe Visual Studio and the Windows SDK"
        );
        assert_eq!(path, r"C:\tools");
        // A source checkout still appends the vcvars PATH.
        let path = search_path_with(false, || r"C:\VS\bin".into(), || r"C:\tools".into());
        assert_eq!(
            path,
            format!(
                r"C:\tools{}{}",
                crate::toolchain::PATH_SEPARATOR,
                r"C:\VS\bin"
            )
        );
    }

    #[test]
    fn a_player_build_skips_source_only_tools_and_requires_the_bundled_runtime() {
        // Visual Studio and the Windows SDK are not required and not even probed in a player build.
        let mut probed = false;
        let vs = row_state(dep("vs"), true, true, || {
            probed = true;
            Status::Missing
        });
        assert!(
            !probed,
            "a player build must not run the Visual Studio probe"
        );
        assert!(!vs.required && !vs.blocking());
        assert!(matches!(vs.status, Status::NotNeeded { .. }));
        // The same row blocks a source build when the tool is missing.
        let vs_source = row_state(dep("vs"), true, false, || Status::Missing);
        assert!(vs_source.required && vs_source.blocking());
        // The bundled runtime is genuinely required: a partial payload blocks the build.
        let runtime = row_state(dep("runtime"), true, true, || Status::Incomplete {
            found: "the bundled runtime".into(),
            path: None,
            why: "weavecore.lib is missing".into(),
        });
        assert!(runtime.required && runtime.blocking());
        // Zig is fetched automatically, so it never blocks on its own; a source build does not use it at all.
        let zig = row_state(dep("zig"), true, true, || Status::FirstBuild {
            why: "downloaded automatically".into(),
        });
        assert!(zig.required && !zig.blocking());
        let zig_source = row_state(dep("zig"), true, false, || Status::Missing);
        assert!(!zig_source.required && !zig_source.blocking());
        assert!(matches!(zig_source.status, Status::NotNeeded { .. }));
        // A missing source-only tool does not block the player build stage; it does block the source build.
        assert!(blocking_for(&[vs], Stage::Build).is_empty());
        assert_eq!(blocking_for(&[vs_source], Stage::Build).len(), 1);
        assert_eq!(blocking_for(&[runtime], Stage::Build).len(), 1);
    }

    #[test]
    fn the_active_registry_is_the_one_for_this_host() {
        if cfg!(target_os = "linux") {
            assert_eq!(active().len(), LINUX_DEPS.len());
            assert_eq!(active()[0].key, "clang");
        } else {
            assert_eq!(active().len(), DEPS.len());
            assert_eq!(active()[0].key, "runtime");
            assert_eq!(
                row(&check(), "vs").map(|r| r.dep.need),
                Some(Need::SourceOnly)
            );
        }
    }

    /// Every Linux row sharing one package-manager instruction must not print that paragraph five times.
    #[test]
    fn the_linux_install_hint_is_shown_once() {
        let rows: Vec<Row> = LINUX_DEPS
            .iter()
            .filter(|d| d.key != "python-reqs" && d.key != "translator")
            .map(|dep| Row {
                dep,
                status: Status::Missing,
                required: true,
            })
            .collect();
        let fixes = manual_fixes(&rows);
        assert_eq!(
            fixes.len(),
            1,
            "one package-manager instruction, not one per tool: {fixes:?}"
        );
        assert!(fixes[0].contains("clang"), "{}", fixes[0]);
    }

    #[test]
    fn install_lines_are_runnable_and_deduplicated() {
        let rows = vec![
            Row {
                dep: dep("clang"),
                status: Status::Missing,
                required: true,
            },
            Row {
                dep: dep("cmake"),
                status: Status::Missing,
                required: true,
            },
            Row {
                dep: dep("zbic"),
                status: Status::Missing,
                required: true,
            },
            Row {
                dep: dep("sdk"),
                status: Status::Missing,
                required: true,
            },
            Row {
                dep: dep("dotnet-sdk"),
                status: Status::Missing,
                required: false,
            },
        ];
        let lines = install_lines(&rows);
        assert!(lines.iter().any(|l| l.contains("LLVM.LLVM")), "{lines:?}");
        // zbic is installed by the launcher's provisioner, never with a system `py` that the launcher does not use.
        assert!(
            !lines.iter().any(|l| l.contains("pip install zbic")),
            "{lines:?}"
        );
        assert!(
            matches!(dep("zbic").install, Some(Install::Provisioned(_))),
            "the zbic row is installed by the launcher's provisioner"
        );
        assert!(
            !manual_fixes(&rows)
                .iter()
                .any(|m| m.to_lowercase().contains("zbic")),
            "the zbic row is not a manual step: {:?}",
            manual_fixes(&rows)
        );
        assert!(
            !lines.iter().any(|l| l.contains("DotNet.SDK")),
            "an unrequired row is not installed: {lines:?}"
        );
        // The SDK is installed through the Visual Studio Installer, so its fix is
        // wording rather than a command.
        assert!(
            manual_fixes(&rows).iter().any(|m| m.contains("SDK")),
            "{:?}",
            manual_fixes(&rows)
        );
    }

    fn toolset_fixture(
        dir: &std::path::Path,
        version: &str,
        complete: bool,
    ) -> crate::toolchain::Msvc {
        let dir = dir.join("VC").join("Tools").join("MSVC").join(version);
        std::fs::create_dir_all(dir.join("include")).unwrap();
        std::fs::write(dir.join("include").join("bit"), "").unwrap();
        if complete {
            std::fs::create_dir_all(dir.join("lib").join("x64")).unwrap();
            std::fs::write(dir.join("lib").join("x64").join("libcmt.lib"), "").unwrap();
            std::fs::create_dir_all(dir.join("bin").join("Hostx64").join("x64")).unwrap();
            std::fs::write(
                dir.join("bin").join("Hostx64").join("x64").join("cl.exe"),
                "",
            )
            .unwrap();
        }
        crate::toolchain::Msvc {
            version: version.to_string(),
            dir,
        }
    }

    fn sdk_fixture(dir: &std::path::Path, version: &str, complete: bool) -> crate::toolchain::Sdk {
        let include = dir.join("Include").join(version);
        let lib = dir.join("Lib").join(version);
        std::fs::create_dir_all(include.join("um")).unwrap();
        std::fs::write(include.join("um").join("windows.h"), "").unwrap();
        if complete {
            std::fs::create_dir_all(include.join("ucrt")).unwrap();
            std::fs::write(include.join("ucrt").join("stdio.h"), "").unwrap();
            std::fs::create_dir_all(lib.join("um").join("x64")).unwrap();
            std::fs::write(lib.join("um").join("x64").join("kernel32.lib"), "").unwrap();
            std::fs::create_dir_all(lib.join("ucrt").join("x64")).unwrap();
            std::fs::write(lib.join("ucrt").join("x64").join("libucrt.lib"), "").unwrap();
        }
        crate::toolchain::Sdk {
            version: version.to_string(),
            include,
            lib,
        }
    }

    #[test]
    fn a_failed_tool_check_is_not_reported_as_ready_or_missing() {
        let status = Status::CheckFailed {
            why: "vswhere.exe failed: access denied".into(),
        };
        assert!(!status.ok());
        assert_eq!(status.label(), "Check failed");
        assert_eq!(
            status.detail(),
            "could not check: vswhere.exe failed: access denied"
        );
        assert!(Row {
            dep: dep("vs"),
            status,
            required: true,
        }
        .blocking());
    }

    #[test]
    fn visual_studio_rows_name_ready_incomplete_too_old_and_failed_checks() {
        let temp = tempfile::tempdir().unwrap();
        let vs_dir = temp.path().join("VS");

        // A complete install (Community, Professional, Enterprise or Build Tools): one complete toolset is enough.
        let complete = toolset_fixture(&vs_dir, "14.44.35207", true);
        std::fs::create_dir_all(vs_dir.join("VC").join("Auxiliary").join("Build")).unwrap();
        std::fs::write(
            vs_dir
                .join("VC")
                .join("Auxiliary")
                .join("Build")
                .join("vcvars64.bat"),
            "",
        )
        .unwrap();
        let install = crate::toolchain::VsInstall {
            path: vs_dir.clone(),
            version: "17.14.38010.16".into(),
            major: 17,
        };
        let ready = vs_status(&crate::toolchain::Toolchain {
            vs: Some(install.clone()),
            vs_all: vec![install],
            msvc: Some(complete),
            ..Default::default()
        });
        assert!(ready.ok(), "{ready:?}");
        assert!(
            ready.detail().contains("17.14.38010.16 (MSVC 14.44.35207)"),
            "{}",
            ready.detail()
        );

        // A toolset whose libraries or compiler did not install is incomplete: not ready, and not "too old".
        let broken_dir = temp.path().join("BrokenVS");
        let partial = toolset_fixture(&broken_dir, "14.52.37025", false);
        let broken_install = crate::toolchain::VsInstall {
            path: broken_dir.clone(),
            version: "18.13.12514.329".into(),
            major: 18,
        };
        let broken = vs_status(&crate::toolchain::Toolchain {
            vs: Some(broken_install.clone()),
            vs_all: vec![broken_install],
            msvc: Some(partial),
            ..Default::default()
        });
        assert_eq!(broken.label(), "Incomplete", "{broken:?}");
        assert!(
            broken.detail().contains("libcmt.lib") && broken.detail().contains("cl.exe"),
            "{}",
            broken.detail()
        );

        // Visual Studio 2022 installed without the C++ workload: Incomplete names the install and the workload to add.
        let empty_vs = temp.path().join("NoWorkload");
        std::fs::create_dir_all(&empty_vs).unwrap();
        let no_workload = crate::toolchain::VsInstall {
            path: empty_vs,
            version: "17.14.38010.16".into(),
            major: 17,
        };
        let incomplete = vs_status(&crate::toolchain::Toolchain {
            vs_without_cpp: vec![no_workload],
            ..Default::default()
        });
        assert_eq!(incomplete.label(), "Incomplete", "{incomplete:?}");
        assert!(
            incomplete.detail().contains("17.14.38010.16")
                && incomplete.detail().contains("Desktop development with C++"),
            "{}",
            incomplete.detail()
        );

        // A newer Visual Studio without C++ is named even when an older one has the tools.
        let mixed = vs_status(&crate::toolchain::Toolchain {
            vs_all: vec![crate::toolchain::VsInstall {
                path: temp.path().join("OldVS"),
                version: "16.11.38010.14".into(),
                major: 16,
            }],
            vs_without_cpp: vec![crate::toolchain::VsInstall {
                path: temp.path().join("NewNoWorkload"),
                version: "17.14.38010.16".into(),
                major: 17,
            }],
            ..Default::default()
        });
        assert_eq!(mixed.label(), "Incomplete", "{mixed:?}");
        assert!(
            mixed.detail().contains("older than 2022"),
            "{}",
            mixed.detail()
        );

        // Only a 2019 install with C++ tools: too old.
        let too_old = vs_status(&crate::toolchain::Toolchain {
            vs_all: vec![crate::toolchain::VsInstall {
                path: temp.path().join("VS2019"),
                version: "16.11.38010.14".into(),
                major: 16,
            }],
            ..Default::default()
        });
        assert_eq!(too_old.label(), "Too old", "{too_old:?}");

        // A survey that could not run is a failed check, not a missing install.
        let failed = vs_status(&crate::toolchain::Toolchain {
            vs_error: Some("vswhere.exe failed: access denied".into()),
            ..Default::default()
        });
        assert_eq!(failed.label(), "Check failed", "{failed:?}");

        // Nothing at all: missing.
        assert_eq!(
            vs_status(&crate::toolchain::Toolchain::default()).label(),
            "Missing"
        );
    }

    #[test]
    fn windows_sdk_rows_name_ready_incomplete_and_absent_sdks() {
        let temp = tempfile::tempdir().unwrap();
        let complete = sdk_fixture(temp.path(), "10.0.28000.0", true);

        let ready = sdk_status(
            None,
            &crate::toolchain::SdkScan {
                ready: vec![complete.clone()],
                ..Default::default()
            },
        );
        assert!(ready.ok(), "{ready:?}");
        assert!(
            ready.detail().contains("10.0.28000.0"),
            "{}",
            ready.detail()
        );

        // The SDK vcvars names decides when there is one, even if the folder scan is empty.
        let named = sdk_status(Some(complete), &crate::toolchain::SdkScan::default());
        assert!(named.ok(), "{named:?}");

        // An SDK folder without the ucrt or x64 libraries is incomplete, not installed.
        let partial = sdk_fixture(temp.path(), "10.0.26100.0", false);
        let named_incomplete = sdk_status(Some(partial), &crate::toolchain::SdkScan::default());
        assert_eq!(
            named_incomplete.label(),
            "Incomplete",
            "{named_incomplete:?}"
        );
        assert!(
            named_incomplete.detail().contains("kernel32.lib"),
            "{}",
            named_incomplete.detail()
        );

        let scanned_incomplete = sdk_status(
            None,
            &crate::toolchain::SdkScan {
                incomplete: vec![sdk_fixture(temp.path(), "10.0.19041.0", false)],
                ..Default::default()
            },
        );
        assert_eq!(
            scanned_incomplete.label(),
            "Incomplete",
            "{scanned_incomplete:?}"
        );

        let missing = sdk_status(None, &crate::toolchain::SdkScan::default());
        assert_eq!(missing.label(), "Missing");
    }

    #[test]
    fn a_failed_sdk_registry_read_is_a_failed_check_not_missing() {
        let status = sdk_status(
            None,
            &crate::toolchain::SdkScan {
                root_error: Some("access denied".into()),
                ..Default::default()
            },
        );
        assert_eq!(status.label(), "Check failed", "{status:?}");
        assert!(status.detail().contains("registry"), "{}", status.detail());
    }

    #[test]
    fn a_ready_probe_still_needs_vcvars_to_work() {
        let temp = tempfile::tempdir().unwrap();
        let vs = temp.path().join("VS");
        let msvc = toolset_fixture(&vs, "14.44.35207", true);
        let install = crate::toolchain::VsInstall {
            path: vs,
            version: "17.14.38010.16".into(),
            major: 17,
        };
        let tc = crate::toolchain::Toolchain {
            vs: Some(install.clone()),
            vs_all: vec![install],
            msvc: Some(msvc),
            ..Default::default()
        };
        let ready = vs_status(&tc);
        assert!(ready.ok(), "{ready:?}");
        // Files in place, but vcvars64.bat cannot set up the environment: not ready.
        let broken = vs_ready_with_env(
            ready.clone(),
            Err("`vcvars64.bat` did not set up a C++ environment".into()),
            &tc,
        );
        assert_eq!(broken.label(), "Incomplete", "{broken:?}");
        assert!(
            broken.detail().contains("vcvars64.bat"),
            "{}",
            broken.detail()
        );
        assert!(vs_ready_with_env(ready.clone(), Ok(()), &tc).ok());
        // A row that is not ready keeps its own answer even when vcvars also fails.
        let none = crate::toolchain::Toolchain::default();
        let missing = vs_status(&none);
        let still_missing =
            vs_ready_with_env(missing.clone(), Err("no Visual Studio".into()), &none);
        assert_eq!(still_missing.label(), missing.label());
    }

    #[test]
    fn an_install_whose_version_cannot_be_read_is_a_failed_check_not_too_old() {
        let status = vs_status(&crate::toolchain::Toolchain {
            vs_all: vec![crate::toolchain::VsInstall {
                path: PathBuf::from(r"C:\VS\Unknown"),
                version: String::new(),
                major: 0,
            }],
            ..Default::default()
        });
        assert_eq!(status.label(), "Check failed", "{status:?}");
        assert!(
            status.detail().contains("could not read the version"),
            "{}",
            status.detail()
        );
    }
}
