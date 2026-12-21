//! Linux launch support: run the Windows engine through Proton, umu-run or
//! Wine, and add the game to Steam as a non-Steam shortcut.
//!
//! The launcher itself is native Linux. The engine is still `fefw.exe`; this
//! module is the compatibility path that lets a Linux user play the same build
//! without installing Visual Studio, PowerShell or `winget`. It is deliberately
//! separate from the Windows launch in `engine::play`, so the production
//! Windows path keeps its exact command line and environment.
//!
//! Parts of the Steam binary-KeyValues handling are adapted from
//! metrist38/fefw-recomp (GPL-3.0-or-later), then changed for EmblemWeave's
//! paths and launch options. See docs/LINUX_PORT_STATUS.md.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The name Steam shows in the library and in Game Mode.
pub const APP_NAME: &str = "Fire Emblem: Fortune's Weave (EmblemWeave)";
/// The launcher's own non-Steam shortcut name. It is separate from the game
/// shortcut so either can be added or removed without touching the other.
pub const LAUNCHER_APP_NAME: &str = "EmblemWeave Launcher";

// ---------------------------------------------------------------------------
// Native Linux build and executable
// ---------------------------------------------------------------------------

/// The native build needs the same tools the shell script does. Checking them
/// here keeps the launcher from offering a build that would fail at the first
/// `cmake` call; the reason names what is missing.
pub fn native_toolchain_available() -> bool {
    ["clang", "clang++", "cmake", "ninja", "bash"]
        .iter()
        .all(|t| find_on_path(t).is_some())
        && find_on_path("python3")
            .or_else(|| find_on_path("python"))
            .is_some()
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(':') // Linux only; this module is cfg(target_os = "linux").
        .map(|d| Path::new(d).join(name))
        .find(|p| is_executable_file(p))
}

fn python_for(root: &Path) -> Result<PathBuf, String> {
    // The lifter has its own dependencies (lz4, capstone). Prefer the venv the
    // documented setup creates; a system python without them fails during the
    // first lift, long after the build looked healthy.
    for candidate in ["tools/.venv/bin/python", "recomp/.venv/bin/python"] {
        let p = root.join(candidate);
        if p.is_file() {
            return Ok(p);
        }
    }
    find_on_path("python3")
        .or_else(|| find_on_path("python"))
        .ok_or_else(|| "Python 3 is not on PATH; install it and try again.".into())
}

/// Why the first build cannot make the Python environment the lifter needs, or `None` when it can. The build
/// makes that environment and installs the packages; the toolchain check reads the same answer, so it never
/// names a problem the build handles, and it still names a real one before the build starts.
pub fn lifter_setup_problem() -> Option<String> {
    let Some(root) = crate::engine::root() else {
        return Some(
            "the engine folder engine/fefw-recomp is missing beside the launcher; unpack the archive whole".into(),
        );
    };
    let base = match python_for(&root) {
        Ok(base) => base,
        Err(e) => return Some(e),
    };
    if crate::config::Config::dir().is_none() {
        return Some(crate::platform::NO_DATA_DIR.into());
    }
    // `python -m venv` without ensurepip makes an environment with no pip, and the package install then fails.
    let can = Command::new(&base)
        .args(["-c", "import venv, ensurepip"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if can {
        None
    } else {
        Some(format!(
            "{} cannot make a Python environment: install python3-venv and try again",
            base.display()
        ))
    }
}

/// The folder of Python wheels a package can carry, so the first build installs them with no network. `None`
/// when the archive ships none; the install then asks the package index, as before.
fn lifter_wheels_dir(root: &Path) -> Option<PathBuf> {
    let dir = root.join("wheels");
    dir.is_dir().then_some(dir)
}

/// The pip command that installs the player requirements into `python`. `offline` names a wheel folder: pip then
/// reads only that folder, so a wheel built for another Python version fails there instead of using the network.
fn pip_install_command(
    python: &Path,
    requirements: &Path,
    fallback: &[&str],
    offline: Option<&Path>,
) -> Command {
    let mut cmd = Command::new(python);
    cmd.args([
        "-m",
        "pip",
        "install",
        "--quiet",
        "--disable-pip-version-check",
    ]);
    if let Some(dir) = offline {
        cmd.arg("--no-index").arg("--find-links").arg(dir);
    }
    if requirements.is_file() {
        cmd.arg("-r").arg(requirements);
    } else {
        cmd.args(fallback);
    }
    cmd
}

/// Install the packages the lifter and the shader tools import. A package that carries wheels installs them with
/// no network. When those wheels do not fit this Python (a wheel is built for one Python version), the install
/// falls back to the package index, so the build still runs on a machine that has network.
fn install_player_packages(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    python: &Path,
    fallback: &[&str],
    label: &str,
) -> Result<(), String> {
    let requirements = root.join("recomp/requirements-player.txt");
    if let Some(wheels) = lifter_wheels_dir(root) {
        ctx.log(format!(
            "installing the build's Python packages from the wheels in {}",
            wheels.display()
        ));
        let mut cmd = pip_install_command(python, &requirements, fallback, Some(&wheels));
        match run_logged(ctx, label, &mut cmd) {
            Ok(()) => return Ok(()),
            Err(error) if error == "canceled" || ctx.canceled() => return Err("canceled".into()),
            Err(error) => ctx.log(format!(
                "{error}; the package's wheels do not fit this Python, so the install uses the package index"
            )),
        }
    }
    let mut cmd = pip_install_command(python, &requirements, fallback, None);
    run_logged(ctx, label, &mut cmd)
}

/// A Python the lifter can run. A package carries the build sources and `recomp/requirements-player.txt`
/// but no environment, so this makes one in the launcher's data folder and installs the four packages the
/// lifter imports (capstone, lz4, zbic, zstandard) on the first build. The same environment serves the
/// shader tools, so a clean extraction of a package can build the game with no setup step.
fn lifter_python(ctx: &crate::jobs::Ctx, root: &Path) -> Result<PathBuf, String> {
    const IMPORTS: &str = "import capstone, lz4, zbic, zstandard";
    fn usable(python: &Path) -> bool {
        Command::new(python)
            .args(["-I", "-c", IMPORTS])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    if let Ok(documented) = python_for(root) {
        if usable(&documented) {
            return Ok(documented);
        }
    }
    let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let env = data.join("tools/pyenv");
    let python = env.join("bin/python");
    if usable(&python) {
        return Ok(python);
    }
    let base = python_for(root)?;
    if !python.is_file() {
        ctx.log(format!(
            "making the Python environment the build needs: {}",
            env.display()
        ));
        let mut cmd = Command::new(&base);
        cmd.arg("-m").arg("venv").arg(&env);
        run_logged(ctx, "python venv", &mut cmd).map_err(|e| {
            if e == "canceled" {
                e
            } else {
                format!(
                    "{e}. The build needs a Python environment it can fill; install python3-venv and try again"
                )
            }
        })?;
    }
    install_player_packages(
        ctx,
        root,
        &python,
        &["capstone", "lz4", "zbic", "zstandard"],
        "install the build's Python packages",
    )?;
    if !usable(&python) {
        return Err(format!(
            "{} cannot import capstone, lz4, zbic and zstandard after the install; the lifter needs all four",
            python.display()
        ));
    }
    Ok(python)
}

/// A Python the decode bridge can run. The bridge only needs `zbic`; the
/// launcher uses its managed environment in the data folder, installing the
/// packaged wheels when present, so decoding works on a clean Linux package.
pub(crate) fn decode_python(ctx: &crate::jobs::Ctx) -> Result<PathBuf, String> {
    const IMPORTS: &str = "import zbic";
    fn usable(python: &Path) -> bool {
        Command::new(python)
            .args(["-I", "-c", IMPORTS])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    let root = crate::engine::root().ok_or_else(|| {
        "the engine folder engine/fefw-recomp is missing beside the launcher; unpack the archive whole".to_string()
    })?;
    if let Ok(documented) = python_for(&root) {
        if usable(&documented) {
            return Ok(documented);
        }
    }
    let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let env = data.join("tools/pyenv");
    let python = env.join("bin/python");
    if usable(&python) {
        return Ok(python);
    }
    let base = python_for(&root)?;
    if !python.is_file() {
        ctx.log(format!(
            "making the Python environment the decoder needs: {}",
            env.display()
        ));
        let mut cmd = Command::new(&base);
        cmd.arg("-m").arg("venv").arg(&env);
        run_logged(ctx, "python venv", &mut cmd).map_err(|e| {
            if e == "canceled" {
                e
            } else {
                format!(
                    "{e}. The decoder needs a Python environment it can fill; install python3-venv and try again"
                )
            }
        })?;
    }
    install_player_packages(
        ctx,
        &root,
        &python,
        &["zbic"],
        "install the decoder's Python package",
    )?;
    if !usable(&python) {
        return Err(format!(
            "{} cannot import zbic after the install; the decoder needs the zbic package",
            python.display()
        ));
    }
    Ok(python)
}

/// Shader preparation also runs prepare_exefs.py, which needs zbic to decompress main before
/// extracting shaders. The launcher's managed environment is preferred over a system Python:
/// it is the one the launcher fills itself, even when Python is not on PATH.
const SHADER_PYTHON_IMPORTS: &str = "import lz4.block, zstandard, zbic";
const SHADER_PYTHON_PACKAGES: [&str; 3] = ["lz4", "zstandard", "zbic"];

fn shader_python_usable(python: &Path) -> bool {
    Command::new(python)
        .args(["-I", "-c", SHADER_PYTHON_IMPORTS])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn managed_shader_python(env: Option<&Path>) -> Option<PathBuf> {
    let python = env?.join("bin/python");
    shader_python_usable(&python).then_some(python)
}

/// A Python the shader extractor can run. It imports `lz4.block`, `zstandard` and `zbic`;
/// a bare `python3` has none of them. The managed environment in the launcher's data folder
/// is used when complete; otherwise the documented Python is tried, and a managed environment
/// is made and filled with the player requirements so a packaged install can read the shaders.
fn shader_python(ctx: &crate::jobs::Ctx, root: &Path) -> Result<PathBuf, String> {
    let env = crate::config::Config::dir().map(|data| data.join("tools/pyenv"));
    if let Some(python) = managed_shader_python(env.as_deref()) {
        return Ok(python);
    }
    let documented = python_for(root)?;
    if shader_python_usable(&documented) {
        return Ok(documented);
    }
    let env = env.ok_or(crate::platform::NO_DATA_DIR)?;
    let python = env.join("bin/python");
    if !python.is_file() {
        ctx.log(format!(
            "making a Python environment for the shader tools: {}",
            env.display()
        ));
        let mut cmd = Command::new(&documented);
        cmd.arg("-m").arg("venv").arg(&env);
        run_logged(ctx, "python venv", &mut cmd).map_err(|e| {
            if e == "canceled" {
                e
            } else {
                format!(
                    "{e}. Shader preparation needs lz4, zstandard and zbic; install python3-venv and try again"
                )
            }
        })?;
    }
    install_player_packages(
        ctx,
        root,
        &python,
        &SHADER_PYTHON_PACKAGES,
        "install the shader tools' Python packages",
    )?;
    if !shader_python_usable(&python) {
        return Err(format!(
            "{} cannot import lz4, zstandard and zbic after installation",
            python.display()
        ));
    }
    Ok(python)
}

/// Where the native build leaves its executable. Kept under the launcher's data
/// folder so a launcher update does not delete a build the user just made.
pub fn native_exe() -> Option<PathBuf> {
    Some(crate::config::Config::dir()?.join("build/native-fefw/game/fefw"))
}

/// Whether a path is a Linux executable rather than the Windows `fefw.exe`.
/// The first four bytes are enough to keep the two launch paths apart.
pub fn is_native_exe(path: &Path) -> bool {
    use std::io::Read as _;
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == *b"\x7fELF"
}

/// Copy one child output stream into the job log, one line at a time, on its own
/// thread so a long build cannot fill the pipe while the waiter polls for cancel.
fn log_reader<R: std::io::Read + Send + 'static>(
    pipe: R,
    ctx: crate::jobs::Ctx,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        for line in std::io::BufReader::new(pipe).lines() {
            let Ok(line) = line else { break };
            if !line.trim().is_empty() {
                ctx.log(line);
            }
        }
    })
}

/// Run one build or tool command with its output streamed to the job log while it
/// runs, so a long configure, compile or download shows live progress and Cancel
/// stops the whole process tree immediately instead of after the command ends.
fn run_logged(ctx: &crate::jobs::Ctx, label: &str, cmd: &mut Command) -> Result<(), String> {
    if ctx.canceled() {
        return Err("canceled".into());
    }
    ctx.log(format!("{label}: {cmd:?}"));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Own process group: kill_tree sends its signal to the group and to every
        // descendant, so cmake, ninja and the compiler processes stop together.
        cmd.process_group(0);
        #[cfg(target_os = "linux")]
        unsafe {
            cmd.pre_exec(|| {
                // If the launcher exits mid-command, stop the command with it.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("{label}: {e}"))?;
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(log_reader(out, ctx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(log_reader(err, ctx.clone()));
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if ctx.canceled() {
                    crate::engine::kill_tree(child.id(), &mut |m| ctx.log(m));
                    let _ = child.wait();
                    for reader in readers {
                        let _ = reader.join();
                    }
                    return Err("canceled".into());
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                for reader in readers {
                    let _ = reader.join();
                }
                return Err(format!("{label}: waiting failed: {e}"));
            }
        }
    };
    for reader in readers {
        let _ = reader.join();
    }
    if status.success() {
        Ok(())
    } else {
        Err(format!("{label} failed with {status}"))
    }
}

/// The `{data}` folder RecompLauncher started this copy with, when it did. Launcher caches go under
/// `{data}/cache` in that mode so they stay with the game's data and never sit in the replaceable install folder.
fn launcher_data() -> Option<PathBuf> {
    crate::platform::launcher_data_from(&|k| std::env::var(k).ok())
}

/// The native build writes the same two shader directories the Windows build
/// uses: the extracted corpus and the SPIR-V cache the run configuration names.
/// Under RecompLauncher both live in `{data}/cache/shaders`.
pub fn shader_paths(root: &Path) -> (PathBuf, PathBuf) {
    let base = shader_dir(root);
    (base.join("corpus"), base.join("spirv"))
}

pub(crate) fn shader_dir(root: &Path) -> PathBuf {
    if let Some(data) = launcher_data() {
        return data.join("cache/shaders");
    }
    crate::engine::output_root(root).join("work/shaders")
}

/// Where the runtime keeps its BC7 texture cache: `{data}/cache/bc7` under RecompLauncher, otherwise the
/// engine's `work/bc7_cache` folder.
pub fn bc7_cache_dir(root: &Path) -> PathBuf {
    if let Some(data) = launcher_data() {
        return data.join("cache").join("bc7");
    }
    crate::engine::output_root(root).join("work/bc7_cache")
}

/// The translator the native build runs. A release ships the self-contained
/// Linux ELF; a source build publishes it on first use, so a native build never
/// depends on a cache translated by another platform.
struct ShaderHarness {
    program: PathBuf,
    /// A framework-dependent `spirv_harness.dll` runs through `dotnet`; the
    /// published Linux ELF runs directly.
    through_dotnet: bool,
    built_here: bool,
}

/// Whether the Ryujinx sources the harness project references are staged. They
/// live under git-ignored `third_party/`, so a fresh checkout has the project
/// files but not the sources they point at.
fn translator_sources_staged(root: &Path) -> bool {
    let base = root
        .join("tools")
        .join("shaders")
        .join("third_party")
        .join("ryubing");
    [
        "Directory.Build.props",
        "Directory.Packages.props",
        "global.json",
        "nuget.config",
        "src/Ryujinx.Common/Ryujinx.Common.csproj",
        "src/Spv.Generator/Spv.Generator.csproj",
        "src/Ryujinx.Graphics.Shader/Ryujinx.Graphics.Shader.csproj",
    ]
    .iter()
    .all(|p| base.join(p).is_file())
}

/// Mark the native translator executable. Archives keep the bit, but a copy
/// made through a Windows filesystem (a zip, or this repository's Windows
/// checkout) does not, and the kernel refuses to start it without the bit.
fn make_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)
            .map_err(|e| format!("reading {}: {e}", path.display()))?
            .permissions();
        if perms.mode() & 0o111 == 0 {
            perms.set_mode(perms.mode() | 0o111);
            std::fs::set_permissions(path, perms)
                .map_err(|e| format!("marking {} executable: {e}", path.display()))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Prefer the tools the launcher manages under `{data}/tools` and keep the user's own PATH/LD_LIBRARY_PATH.
/// Every process that runs `spirv-val`, `validate_cache.py` or the shader translator gets this environment,
/// so a managed `spirv-val` works without changing the user's shell or touching system folders.
pub(crate) fn apply_managed_tool_env(cmd: &mut Command) {
    let Some(data) = crate::config::Config::dir() else {
        return;
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in [
        data.join("tools").join("spirv-tools").join("bin"),
        data.join("tools").join("pyenv").join("bin"),
    ] {
        if dir.is_dir() {
            dirs.push(dir);
        }
    }
    if !dirs.is_empty() {
        let mut path = std::ffi::OsString::new();
        for dir in &dirs {
            path.push(dir.as_os_str());
            path.push(":");
        }
        if let Some(old) = std::env::var_os("PATH") {
            path.push(old);
        }
        cmd.env("PATH", path);
    }
    let lib = data.join("tools").join("spirv-tools").join("lib");
    if lib.is_dir() {
        let mut value = std::ffi::OsString::from(lib.as_os_str());
        if let Some(old) = std::env::var_os("LD_LIBRARY_PATH") {
            if !old.is_empty() {
                value.push(":");
                value.push(old);
            }
        }
        cmd.env("LD_LIBRARY_PATH", value);
    }
}

/// Use the validator's own SDK, environment and PATH lookup for preflight. The launcher-managed
/// `spirv-val` and Python environment are put first on PATH, so a verified user-local install is found
/// without system changes; an explicit `SPIRV_VAL` / `NXRT_SPIRV_VAL` / `VULKAN_SDK` still wins.
pub(crate) fn check_shader_validator(root: &Path) -> Result<PathBuf, String> {
    let mut cmd = Command::new(python_for(root)?);
    apply_managed_tool_env(&mut cmd);
    let output = cmd
        .current_dir(root)
        .args([
            "-I",
            "tools/shaders/scripts/validate_cache.py",
            "--check-validator",
        ])
        .output()
        .map_err(|e| format!("checking spirv-val: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&output.stdout).trim(),
    ))
}

fn shader_harness(ctx: &crate::jobs::Ctx, root: &Path) -> Result<ShaderHarness, String> {
    check_shader_validator(root)?;
    if let Some(exe) = crate::engine::bundled_harness_in(root) {
        make_executable(&exe)?;
        return Ok(ShaderHarness {
            program: exe,
            through_dotnet: false,
            built_here: false,
        });
    }
    let dll = root
        .join("tools")
        .join("shaders")
        .join("build")
        .join("bin")
        .join("Release")
        .join("net10.0")
        .join("spirv_harness.dll");
    if dll.is_file() {
        if find_on_path("dotnet").is_none() {
            return Err(
                "the shader translator was built here, but `dotnet` is not on PATH to run it. \
                 Install the .NET 10 SDK, or unpack the release's shader-translator-linux-x64 \
                 archive into tools/shaders/prebuilt/linux-x64/."
                    .into(),
            );
        }
        return Ok(ShaderHarness {
            program: dll,
            through_dotnet: true,
            built_here: false,
        });
    }

    build_linux_harness(ctx, root)?;
    let exe = root
        .join("tools")
        .join("shaders")
        .join("prebuilt")
        .join("linux-x64")
        .join("spirv_harness");
    if !exe.is_file() {
        return Err(format!(
            "the shader translator build finished without producing {}",
            exe.display()
        ));
    }
    make_executable(&exe)?;
    Ok(ShaderHarness {
        program: exe,
        through_dotnet: false,
        built_here: true,
    })
}

/// Publish the same self-contained Linux translator the release workflow
/// builds. `dotnet publish` can use the staged Ryujinx sources; when they are
/// absent the pinned checkout is cloned and the POSIX setup script copies it
/// into `third_party/` exactly as the PowerShell script does on Windows.
fn build_linux_harness(ctx: &crate::jobs::Ctx, root: &Path) -> Result<(), String> {
    let shaders = root.join("tools").join("shaders");
    if !translator_sources_staged(root) {
        crate::engine::ensure_translator_refs(ctx, root)?;
        let setup = shaders.join("scripts").join("setup_ryujinx.sh");
        if !setup.is_file() {
            return Err(format!(
                "the shader translator needs its Ryujinx sources, but the staging script is missing: {}",
                setup.display()
            ));
        }
        let refs = root.join("work").join("refs").join("ryubing");
        let mut stage = Command::new("bash");
        stage.current_dir(root).arg(&setup).arg(&refs);
        run_logged(ctx, "stage shader translator sources", &mut stage)?;
    }

    let dotnet = find_on_path("dotnet").ok_or_else(|| {
        "the shader translator is not in tools/shaders/prebuilt/linux-x64, and building it needs \
         the .NET 10 SDK (`dotnet`) on PATH. Install it, or unpack the release's \
         shader-translator-linux-x64 archive into tools/shaders/prebuilt/linux-x64/."
            .to_string()
    })?;
    let project = shaders.join("harness").join("SpirvHarness.csproj");
    if !project.is_file() {
        return Err(format!(
            "the shader translator project is missing: {}",
            project.display()
        ));
    }
    let out = shaders.join("prebuilt").join("linux-x64");
    std::fs::create_dir_all(&out).map_err(|e| format!("creating {}: {e}", out.display()))?;
    ctx.log(format!(
        "no shader translator is bundled; publishing the Linux translator into {}",
        out.display()
    ));
    let mut cmd = Command::new(dotnet);
    cmd.current_dir(root)
        .arg("publish")
        .arg(&project)
        .arg("-c")
        .arg("Release")
        .arg("-r")
        .arg("linux-x64")
        .arg("--self-contained")
        .arg("true")
        .arg("-p:PublishSingleFile=true")
        .arg("-p:IncludeNativeLibrariesForSelfExtract=true")
        .arg("-p:EnableCompressionInSingleFile=true")
        .arg("-p:DebugType=None")
        .arg("-o")
        .arg(&out);
    if let Err(e) = run_logged(ctx, "publish shader translator", &mut cmd) {
        // A killed publish can leave a truncated single-file binary behind;
        // remove it so the next build does not mistake it for a usable one.
        let _ = std::fs::remove_file(out.join("spirv_harness"));
        if e == "canceled" || ctx.canceled() {
            return Err("canceled".into());
        }
        return Err(format!(
            "building the Linux shader translator failed: {e}. It needs the .NET 10 SDK; check `dotnet --list-sdks`."
        ));
    }
    let exe = out.join("spirv_harness");
    if !exe.is_file() {
        return Err(format!(
            "`dotnet publish` finished without producing {}",
            exe.display()
        ));
    }
    make_executable(&exe)?;
    ctx.log(format!(
        "published the shader translator: {}",
        exe.display()
    ));
    Ok(())
}

/// Extract the shader corpus once per RomFS. The extractor also writes the
/// runtime's `programs.bin` beside the cache, so the engine's shader preparation
/// has a program list even on a machine that never ran the Windows launcher.
fn ensure_shader_corpus(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    exefs: &Path,
    main: &Path,
    romfs: &Path,
    python: &Path,
) -> Result<PathBuf, String> {
    let (corpus, _) = shader_paths(root);
    let unique = corpus.join("unique.tsv");
    let stamp = corpus.join(".romfs");
    let programs = shader_dir(root).join("programs.bin");
    let romfs_id = crate::engine::shader_source_id(romfs);
    let current = unique.is_file()
        && programs.is_file()
        && std::fs::read_to_string(&stamp)
            .map(|t| t.trim() == romfs_id)
            .unwrap_or(false);
    if current {
        return Ok(corpus);
    }

    let extractor = root
        .join("tools")
        .join("shaders")
        .join("ampere")
        .join("extract_corpus.py");
    if !extractor.is_file() {
        return Err(format!(
            "the shader corpus extractor is missing: {}",
            extractor.display()
        ));
    }
    // Only the extractor needs a directory. Invalidate the old stamp
    // before overwriting the corpus in case extraction is interrupted.
    let romfs = stage_shader_archives(ctx, root, romfs)?;
    if stamp.exists() {
        std::fs::remove_file(&stamp).map_err(|e| format!("removing {}: {e}", stamp.display()))?;
    }
    ctx.log(format!(
        "extracting the shader corpus from {} with {}",
        romfs.display(),
        python.display()
    ));
    let mut cmd = Command::new(python);
    cmd.current_dir(root)
        .arg("-I")
        .arg(&extractor)
        .arg("--romfs")
        .arg(romfs)
        .arg("--main")
        .arg(&main)
        .arg("--exefs")
        .arg(exefs)
        .arg("--out")
        .arg(&corpus)
        .arg("--jobs")
        .arg(shader_jobs().to_string())
        .arg("--programs-bin")
        .arg(&programs);
    run_logged(ctx, "extract shader corpus", &mut cmd)?;
    if !unique.is_file() {
        return Err(format!(
            "the shader extractor finished without writing {}",
            unique.display()
        ));
    }
    if !programs.is_file() {
        return Err(format!(
            "the shader extractor finished without writing the runtime program list {}",
            programs.display()
        ));
    }
    std::fs::write(&stamp, &romfs_id).map_err(|e| format!("writing {}: {e}", stamp.display()))?;
    Ok(corpus)
}

/// The most worker processes the shader tools get, however many cores a machine has.
/// Past this the translator gains nothing: it then waits on the same disk and memory,
/// and every worker costs a copy of the corpus state on a small machine.
const SHADER_JOB_LIMIT: usize = 16;

/// How many worker processes the shader tools get: the cores minus one, so the
/// launcher and the desktop keep a core, never below 4, never above
/// [`SHADER_JOB_LIMIT`]. A 16-core machine runs 15 instead of the old 4.
fn shader_jobs() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1).clamp(4, SHADER_JOB_LIMIT))
        .unwrap_or(4)
}

/// Translate every missing block and check the cache the way the Windows build
/// does: a `.spv` file alone is not enough, because a run that stopped before
/// writing `results.tsv` leaves a cache the game cannot use.
fn translate_shaders(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    exefs: &Path,
    main: &Path,
    romfs: &Path,
    harness: &ShaderHarness,
    python: &Path,
) -> Result<crate::engine::ShaderReport, String> {
    // The runtime needs the overlay even when the shader cache is current.
    crate::engine::romfs_folder_for_play(root, romfs, ctx)?;
    let corpus = ensure_shader_corpus(ctx, root, exefs, main, romfs, python)?;
    let (_, spirv) = shader_paths(root);
    std::fs::create_dir_all(&spirv).map_err(|e| format!("creating {}: {e}", spirv.display()))?;
    let mut report = crate::engine::shader_report(&corpus, &spirv)?;
    if report.expected == 0 {
        return Err(format!(
            "{} lists no shader blocks, so the dump could not be read for shaders. The game cannot draw without them.",
            corpus.join("unique.tsv").display()
        ));
    }
    ctx.fraction(report.translated as f32 / report.expected as f32);
    let mut last = usize::MAX;
    for attempt in 1..=3 {
        if report.missing.is_empty() {
            break;
        }
        ctx.log(format!(
            "translating {} of {} shader blocks (attempt {attempt}/3)",
            report.missing.len(),
            report.expected
        ));
        let program = if harness.through_dotnet {
            "dotnet".to_string()
        } else {
            harness.program.to_string_lossy().into_owned()
        };
        let mut cmd = Command::new(program);
        if harness.through_dotnet {
            cmd.arg(&harness.program);
        }
        cmd.current_dir(root)
            .arg("--batch")
            .arg(&corpus)
            .arg("--out")
            .arg(&spirv)
            .arg("--jobs")
            .arg(shader_jobs().to_string())
            .arg("--no-val");
        if let Err(e) = run_logged(ctx, "translate shaders", &mut cmd) {
            ctx.log(format!("translator attempt {attempt} ended early: {e}"));
        }
        if ctx.canceled() {
            return Err("Build canceled.".into());
        }
        report = crate::engine::shader_report(&corpus, &spirv)?;
        ctx.fraction(report.translated as f32 / report.expected as f32);
        if report.missing.is_empty() || report.missing.len() >= last {
            break;
        }
        last = report.missing.len();
    }
    if !report.missing.is_empty() {
        let first: Vec<&str> = report.missing.iter().take(5).map(String::as_str).collect();
        return Err(format!(
            "{} of {} shaders still have no SPIR-V (first: {}). Without them the game links no program and presents black frames. The translator's report is {}.",
            report.missing.len(),
            report.expected,
            first.join(", "),
            spirv.join("results.tsv").display()
        ));
    }
    // A .spv beside a supported results.tsv row is not enough: a stale or
    // malformed module can still be present. Validate the complete cache, not
    // a sample, so the native build cannot install a partially valid cache.
    validate_shader_cache(ctx, root, &spirv, python)?;
    Ok(report)
}

/// Check every module in a cache with `spirv-val`: a stale or malformed file beside a supported
/// results.tsv row still makes the picture wrong, so the whole cache is checked, not a sample.
fn validate_shader_cache(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    spirv: &Path,
    python: &Path,
) -> Result<(), String> {
    let validator = root.join("tools/shaders/scripts/validate_cache.py");
    if !validator.is_file() {
        return Err(format!(
            "The shader cache validator is missing: {}",
            validator.display()
        ));
    }
    let mut cmd = Command::new(python);
    apply_managed_tool_env(&mut cmd);
    cmd.current_dir(root)
        .arg("-I")
        .arg(&validator)
        .arg("--cache")
        .arg(spirv)
        .arg("--jobs")
        .arg(shader_jobs().to_string());
    run_logged(ctx, "validate shaders", &mut cmd).map_err(|e| {
        if e == "canceled" || ctx.canceled() {
            "canceled".to_string()
        } else {
            format!(
                "{e}; the complete cache validation failed (see {}).",
                spirv.join("validation-summary.txt").display()
            )
        }
    })
}

/// Copy a folder tree with hard links where the file system allows them, so a corpus of 12 000
/// blocks costs no second copy of its data.
fn link_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    let entries =
        std::fs::read_dir(from).map_err(|e| format!("reading {}: {e}", from.display()))?;
    for entry in entries.flatten() {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if src.is_dir() {
            link_tree(&src, &dst)?;
        } else if std::fs::hard_link(&src, &dst).is_err() {
            std::fs::copy(&src, &dst)
                .map_err(|e| format!("copying {} to {}: {e}", src.display(), dst.display()))?;
        }
    }
    Ok(())
}

/// A corpus folder holding only the blocks `missing` names. The block files are hard links, and
/// `unique.tsv` is the list the translator walks, so the run touches nothing that is already
/// in the cache.
fn pending_corpus(corpus: &Path, missing: &[String]) -> Result<(PathBuf, PathBuf), String> {
    let base = corpus
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", corpus.display()))?;
    let pending = base.join("pending");
    let out = base.join("pending-out");
    for dir in [&pending, &out] {
        let _ = std::fs::remove_dir_all(dir);
    }
    link_tree(corpus, &pending)?;
    let unique = corpus.join("unique.tsv");
    let text = std::fs::read_to_string(&unique)
        .map_err(|e| format!("reading {}: {e}", unique.display()))?;
    let wanted: std::collections::HashSet<&str> = missing.iter().map(String::as_str).collect();
    let mut kept = String::new();
    if let Some(header) = text.lines().next() {
        kept.push_str(header);
        kept.push('\n');
    }
    for line in text.lines().skip(1) {
        if line
            .split('\t')
            .next()
            .is_some_and(|hash| wanted.contains(hash))
        {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    // The link would share the inode with the real corpus, and writing through it would replace
    // the complete list with this subset.
    let target = pending.join("unique.tsv");
    std::fs::remove_file(&target).map_err(|e| format!("replacing {}: {e}", target.display()))?;
    std::fs::write(&target, kept).map_err(|e| format!("writing {}: {e}", target.display()))?;
    Ok((pending, out))
}

/// Put what a pending run produced into the real cache: its modules, and its rows of results.tsv.
/// Answers how many modules were added.
fn absorb_translation(from: &Path, spirv: &Path) -> Result<usize, String> {
    let mut added = 0;
    let entries =
        std::fs::read_dir(from).map_err(|e| format!("reading {}: {e}", from.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "spv") {
            let dst = spirv.join(entry.file_name());
            std::fs::copy(&path, &dst)
                .map_err(|e| format!("copying {} to {}: {e}", path.display(), dst.display()))?;
            added += 1;
        }
    }
    let report = from.join("results.tsv");
    let rows = std::fs::read_to_string(&report)
        .map_err(|e| format!("reading {}: {e}", report.display()))?;
    let target = spirv.join("results.tsv");
    let mut existing = std::fs::read_to_string(&target).unwrap_or_default();
    let header = rows.lines().next().unwrap_or_default().to_string();
    if existing.trim().is_empty() {
        existing = format!("{header}\n");
    } else if !existing.ends_with('\n') {
        existing.push('\n');
    }
    let known: std::collections::HashSet<String> = existing
        .lines()
        .skip(1)
        .filter_map(|l| l.split('\t').next())
        .map(str::to_string)
        .collect();
    for line in rows.lines().skip(1) {
        let Some(hash) = line.split('\t').next() else {
            continue;
        };
        if !known.contains(hash) {
            existing.push_str(line);
            existing.push('\n');
        }
    }
    std::fs::write(&target, existing).map_err(|e| format!("writing {}: {e}", target.display()))?;
    Ok(added)
}

/// Translate only the blocks the cache has no module for, for the repair the launcher offers
/// after a run whose log said draws had no translated shader. The translator resumes from its
/// journal, so the blocks already in the cache are not translated again. Answers the blocks the
/// dump has, those missing before, and those still missing after.
pub fn translate_missing_shaders(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    exefs: &Path,
    romfs: &Path,
) -> Result<(usize, usize, usize), String> {
    use crate::jobs::StageStatus;
    if !shader_tools_available(root) {
        return Err(format!(
            "this install has no shader tools: the corpus extractor, the cache validator and the translator are not under {}; a package carries them",
            root.join("tools/shaders").display()
        ));
    }
    let python = shader_python(ctx, root)?;
    ctx.start(0);
    let prepared = prepare_exefs(ctx, root, exefs, &python)?;
    let harness = shader_harness(ctx, root)?;
    // The runtime needs the overlay even when the shader cache is current.
    crate::engine::romfs_folder_for_play(root, romfs, ctx)?;
    let corpus = ensure_shader_corpus(ctx, root, exefs, &prepared.join("main"), romfs, &python)?;
    let (_, spirv) = shader_paths(root);
    let before = crate::engine::shader_report(&corpus, &spirv)?;
    if before.expected == 0 {
        return Err(format!(
            "{} lists no shader blocks, so the dump could not be read for shaders. The game cannot draw without them.",
            corpus.join("unique.tsv").display()
        ));
    }
    ctx.end(
        0,
        StageStatus::Done,
        format!(
            "{} of {} shader blocks have no translated shader",
            before.missing.len(),
            before.expected
        ),
    );
    if before.missing.is_empty() {
        ctx.end(1, StageStatus::Skipped, "nothing is missing");
        ctx.end(
            2,
            StageStatus::Skipped,
            format!("the cache holds all {} blocks", before.expected),
        );
        return Ok((before.expected, 0, 0));
    }
    ctx.start(1);
    // Only the missing blocks go to the translator: a corpus of just those hashes, with the block
    // files hard-linked, so the thousands already in the cache are not translated again.
    ctx.log(format!(
        "translating {} of {} blocks; the other {} are already in the cache",
        before.missing.len(),
        before.expected,
        before.translated
    ));
    let (pending, out) = pending_corpus(&corpus, &before.missing)?;
    let program = if harness.through_dotnet {
        "dotnet".to_string()
    } else {
        harness.program.to_string_lossy().into_owned()
    };
    let mut cmd = Command::new(program);
    if harness.through_dotnet {
        cmd.arg(&harness.program);
    }
    cmd.current_dir(root)
        .arg("--batch")
        .arg(&pending)
        .arg("--out")
        .arg(&out)
        .arg("--jobs")
        .arg(shader_jobs().to_string())
        .arg("--no-val");
    let ran = run_logged(ctx, "translate the missing shaders", &mut cmd);
    // A canceled or failed translator can leave partial modules behind. Never copy them
    // into the live cache, and remove the staging folders on every exit path.
    if ctx.canceled() || matches!(&ran, Err(e) if e == "canceled" || e == "Build canceled.") {
        let _ = std::fs::remove_dir_all(&pending);
        let _ = std::fs::remove_dir_all(&out);
        return Err("Build canceled.".into());
    }
    let absorbed = if ran.is_ok() {
        absorb_translation(&out, &spirv)
    } else {
        Ok(0)
    };
    let _ = std::fs::remove_dir_all(&pending);
    let _ = std::fs::remove_dir_all(&out);
    let added = absorbed?;
    ran?;
    ctx.end(
        1,
        StageStatus::Done,
        format!(
            "{added} module(s) written for the {} blocks that were missing",
            before.missing.len()
        ),
    );
    ctx.start(2);
    let after = crate::engine::shader_report(&corpus, &spirv)?;
    validate_shader_cache(ctx, root, &spirv, &python)?;
    ctx.end(
        2,
        StageStatus::Done,
        format!(
            "{} of {} translated, {} still missing",
            after.translated,
            after.expected,
            after.missing.len()
        ),
    );
    Ok((after.expected, before.missing.len(), after.missing.len()))
}

/// Whether this checkout holds the recompiler's sources. A packaged install ships the engine
/// executable and the shader tools, not the lifter, so there the game code cannot be built.
pub fn recomp_sources(root: &Path) -> bool {
    root.join("recomp/scripts/build_game.sh").is_file()
}

/// Whether this install can translate the dump's shaders: the corpus extractor, the cache
/// validator, and a translator that can run (a published ELF, or its sources with `dotnet`).
pub fn shader_tools_available(root: &Path) -> bool {
    root.join("tools/shaders/ampere/extract_corpus.py")
        .is_file()
        && root
            .join("tools/shaders/scripts/validate_cache.py")
            .is_file()
        && (crate::engine::bundled_harness_in(root).is_some()
            || root
                .join("tools/shaders/harness/SpirvHarness.csproj")
                .is_file())
}

fn stage_shader_archives(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    romfs: &Path,
) -> Result<PathBuf, String> {
    let (romfs_dir, copied) = crate::engine::shader_romfs(root, romfs)?;
    if let Some((files, bytes)) = copied {
        ctx.log(format!(
            "copied {files} shader archives ({:.1} GiB) out of the package: the shader extractor walks a folder, and a .nup or .nx is a file",
            bytes as f64 / (1024.0 * 1024.0 * 1024.0)
        ));
    }
    Ok(romfs_dir)
}

/// The ExeFS the engine reads: the dump's modules with `main` written uncompressed. A compressed
/// `main` is why a first start can exit in under a second, so it is prepared before the first
/// Play as well as during a build. A package ships a prepared copy; this keeps it and only runs
/// the tool when that copy is missing or came from a different ExeFS.
fn prepare_exefs(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    exefs: &Path,
    python: &Path,
) -> Result<PathBuf, String> {
    let prepared = crate::engine::prepared_exefs(root);
    let tool = root.join("tools/nso/prepare_exefs.py");
    if !tool.is_file() || (prepared.join("main").is_file() && !stale_exefs(root, exefs)) {
        return Ok(if prepared.join("main").is_file() {
            prepared
        } else {
            exefs.to_path_buf()
        });
    }
    std::fs::create_dir_all(&prepared)
        .map_err(|e| format!("creating {}: {e}", prepared.display()))?;
    let mut cmd = Command::new(python);
    cmd.current_dir(root)
        .arg(&tool)
        .arg("--exefs")
        .arg(exefs)
        .arg("--out")
        .arg(&prepared);
    run_logged(ctx, "prepare ExeFS", &mut cmd)?;
    if !prepared.join("main").is_file() {
        return Err(format!(
            "the ExeFS preparation finished without writing {}",
            prepared.join("main").display()
        ));
    }
    Ok(prepared)
}

/// Whether the prepared `main` came from a different ExeFS than the one chosen now. The
/// preparation tool writes `source.txt` beside it; a package ships the copy without one, and
/// that copy is used as it is.
fn stale_exefs(root: &Path, exefs: &Path) -> bool {
    match std::fs::read_to_string(crate::engine::prepared_exefs(root).join("source.txt")) {
        Ok(text) => {
            // prepare_exefs.py writes the source path and the NSO build ID
            // on separate lines. Older stamps contain only the path.
            let mut lines = text.lines();
            let source = exefs.to_string_lossy().replace('\\', "/");
            lines.next() != Some(source.as_str())
                || lines.next().is_some_and(|id| {
                    crate::patches::main_build_id(&exefs.join("main")).as_deref() != Some(id)
                })
        }
        Err(_) => false,
    }
}

/// Whether the uncompressed `main` the engine reads still has to be made here.
pub fn needs_prepared_main(root: &Path, exefs: &Path) -> bool {
    if !root.join("tools/nso/prepare_exefs.py").is_file() {
        return false;
    }
    if !crate::engine::lifted_main(root).is_file() {
        return true;
    }
    stale_exefs(root, exefs)
}

/// Game Setup stores the selection in game_root. The individual paths
/// are optional overrides, so fill only the gaps in this launch's copy.
pub fn use_detected_paths(config: &mut crate::config::Config, game: &crate::gamedata::GameData) {
    let paths = &mut config.paths;
    if paths.exefs.trim().is_empty() {
        if let Some(exefs) = &game.exefs {
            paths.exefs = exefs.display().to_string();
        }
    }
    if paths.romfs.trim().is_empty() {
        if let Some(romfs) = &game.romfs {
            paths.romfs = romfs.display().to_string();
        }
    }
}

/// Command-line launches without --game have no Game Setup detection result.
pub fn resolve_saved_game(config: &mut crate::config::Config) {
    let paths = &config.paths;
    if !paths.game_root.trim().is_empty()
        && (paths.exefs.trim().is_empty() || paths.romfs.trim().is_empty())
    {
        let game = crate::gamedata::detect_with(paths, &mut |_, _| {}, &|| false);
        use_detected_paths(config, &game);
        if let Some(dlc) = game.dlc {
            config.paths.dlc = dlc.display().to_string();
        }
    }
}

/// The first Play on a fresh install: the uncompressed `main` the engine reads, and the SPIR-V
/// cache it draws with. Both are made from the user's own dump, so a start after this draws its
/// picture instead of exiting in a second or presenting black frames.
pub fn prepare_first_play(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    exefs: &Path,
    romfs: &Path,
    dlc: Option<&Path>,
) -> Result<usize, String> {
    use crate::jobs::StageStatus;
    if !shader_tools_available(root) {
        return Err(format!(
            "this install has no shader tools: the corpus extractor, the cache validator and the translator are not under {}; a package carries them",
            root.join("tools/shaders").display()
        ));
    }
    let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let python = shader_python(ctx, root)?;

    ctx.start(0);
    let prepared = prepare_exefs(ctx, root, exefs, &python)?;
    ctx.end(0, StageStatus::Done, format!("{}", prepared.display()));

    ctx.start(1);
    let harness = shader_harness(ctx, root)?;
    ctx.end(
        1,
        StageStatus::Done,
        format!("using {}", harness.program.display()),
    );

    ctx.start(2);
    let report = translate_shaders(
        ctx,
        root,
        exefs,
        &prepared.join("main"),
        romfs,
        &harness,
        &python,
    )?;
    ctx.end(
        2,
        StageStatus::Done,
        format!(
            "{} shaders translated{}",
            report.expected,
            report.failed_summary()
        ),
    );

    ctx.start(3);
    let run_dir = data.join("play");
    let mut config = crate::config::Config::default();
    config.paths.exefs = prepared.display().to_string();
    config.paths.romfs = romfs.display().to_string();
    if let Some(dlc) = dlc {
        config.paths.dlc = dlc.display().to_string();
    }
    ensure_run_config_native(root, &run_dir, &config)?;
    ctx.end(
        3,
        StageStatus::Done,
        format!("{}", run_dir.join("fefw.ini").display()),
    );
    Ok(report.expected)
}

/// The shader half of a build, for an install that has the shader tools and a built engine but
/// no recompiler sources: extract the dump's shader corpus, translate it into the SPIR-V cache
/// the engine reads, validate the whole cache, and write the run configuration. The five stages
/// that compile the game are reported as skipped, with the engine they would have produced.
pub fn build_shaders_only(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    exefs: &Path,
    romfs: &Path,
    dlc: Option<&Path>,
) -> Result<crate::jobs::JobResult, String> {
    use crate::jobs::StageStatus;
    let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
    if !shader_tools_available(root) {
        return Err(format!(
            "this install has no shader tools: the corpus extractor, the cache validator and the translator are not under {}; a package carries them",
            root.join("tools/shaders").display()
        ));
    }
    if !exefs.is_dir() && !exefs.join("main").is_file() {
        return Err(format!(
            "Choose the ExeFS folder on Game Setup before building: {} is not there.",
            exefs.display()
        ));
    }
    // Nothing is compiled here, so the engine the package already has is the one the shaders
    // are translated for. Without it the cache would have no reader.
    let exe = crate::engine::game_exe(root);
    if !exe.is_file() {
        return Err(format!(
            "this install has no built engine ({} is missing), so a shader cache would have nothing to draw with",
            exe.display()
        ));
    }
    let python = shader_python(ctx, root)?;
    for (i, _) in [
        "Python environment",
        "Prepare the ExeFS",
        "Recompile the game code",
        "Texture transcoders",
        "Build fefw.exe",
    ]
    .iter()
    .enumerate()
    {
        ctx.start(i);
        let detail = match i {
            0 => format!("python3: {}", python.display()),
            _ => format!(
                "not needed: the package carries the built engine ({})",
                exe.display()
            ),
        };
        ctx.end(i, StageStatus::Skipped, detail);
    }

    // The extractor reads the whole ExeFS for its compute blocks, and one `main`. The package's
    // prepared copy is already decompressed; the dump's own `main` can be ZBIC-compressed, which
    // the extractor cannot read, so the prepared one is preferred and the dump is the fallback.
    let prepared = crate::engine::prepared_exefs(root);
    let main_for_corpus = if prepared.join("main").is_file() {
        prepared.join("main")
    } else {
        exefs.join("main")
    };

    ctx.start(5);
    let harness = shader_harness(ctx, root)?;
    ctx.end(
        5,
        StageStatus::Done,
        format!("using {}", harness.program.display()),
    );

    ctx.start(6);
    let report = translate_shaders(ctx, root, exefs, &main_for_corpus, romfs, &harness, &python)?;
    ctx.end(
        6,
        StageStatus::Done,
        format!(
            "{} shaders translated{}",
            report.expected,
            report.failed_summary()
        ),
    );

    ctx.start(7);
    let run_dir = data.join("play");
    let mut config = crate::config::Config::default();
    config.paths.exefs = exefs.display().to_string();
    config.paths.romfs = romfs.display().to_string();
    if let Some(dlc) = dlc {
        config.paths.dlc = dlc.display().to_string();
    }
    ensure_run_config_native(root, &run_dir, &config)?;
    ctx.end(
        7,
        StageStatus::Done,
        format!("{}", run_dir.join("fefw.ini").display()),
    );
    Ok(crate::jobs::JobResult::Engine(run_dir))
}

/// Compile the lifted modules and the native executable, then write the paths
/// the executable reads. This is the launcher equivalent of
/// `recomp/scripts/build_game.sh`; the script is reused rather than copied so a
/// change to the build has one owner.
pub fn build_native(
    ctx: &crate::jobs::Ctx,
    root: &Path,
    exefs: &Path,
    romfs: &Path,
    dlc: Option<&Path>,
    forced_cpu: Option<crate::cpu::Variant>,
) -> Result<crate::jobs::JobResult, String> {
    use crate::jobs::StageStatus;
    let data = crate::config::Config::dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let build = data.join("build/native-fefw");
    // A native build can take hours before reaching shader translation.
    check_shader_validator(root)?;
    let game_build = build.join("game");
    std::fs::create_dir_all(&game_build)
        .map_err(|e| format!("creating {}: {e}", game_build.display()))?;
    let python = lifter_python(ctx, root)?;
    let script = root.join("recomp/scripts/build_game.sh");
    if !script.is_file() {
        return Err(format!(
            "The engine build script is missing: {}",
            script.display()
        ));
    }
    if !native_build_inputs_ok(&exefs, &romfs) {
        return Err(
            "Choose a game package or extracted ExeFS and RomFS folders on Game Setup before building."
                .into(),
        );
    }

    ctx.start(0);
    ctx.end(
        0,
        StageStatus::Done,
        format!("python3: {}", python.display()),
    );

    ctx.start(1);
    let prepare = root.join("tools/nso/prepare_exefs.py");
    // The lifter reads the launcher-owned copy at game/dump/exefs. Never write
    // the prepared main over the user's dump: that would replace their NSO with
    // an uncompressed image and make the next prepare fail.
    let prepared_exefs = crate::engine::prepared_exefs(root);
    if prepare.is_file() {
        std::fs::create_dir_all(&prepared_exefs)
            .map_err(|e| format!("creating {}: {e}", prepared_exefs.display()))?;
        let mut cmd = Command::new(&python);
        cmd.current_dir(root)
            .arg(&prepare)
            .arg("--exefs")
            .arg(exefs)
            .arg("--out")
            .arg(&prepared_exefs);
        run_logged(ctx, "prepare ExeFS", &mut cmd)?;
        ctx.end(1, StageStatus::Done, "ExeFS prepared");
    } else {
        return Err(format!(
            "The ExeFS preparation tool is missing: {}",
            prepare.display()
        ));
    }

    // Hook sites code mods bring (sites.rs): main is lifted with main.sites
    // plus theirs, exactly as in the Windows build. A mod's .sites files are
    // merged before the build so the native engine gets the same site list.
    let mods_dir = data.join("play").join("mods");
    let output = crate::engine::output_root(root);
    let sites = crate::engine::sites_path(&output);
    let (site_list, mod_sites) = crate::sites::prepare_at(root, &mods_dir, &sites)?;
    if mod_sites.is_empty() {
        ctx.log("hook sites: main.sites (no installed mod adds any)");
    } else {
        let from: std::collections::BTreeSet<&str> = mod_sites
            .iter()
            .map(|s| s.from.split(':').next().unwrap_or(""))
            .collect();
        ctx.log(format!(
            "hook sites: main.sites plus {} from mods ({})",
            mod_sites.len(),
            from.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if let Some(note) = crate::sites::wrong_build_note(root, &crate::mods::list(&mods_dir)) {
        ctx.log(format!("hook sites: {note}"));
    }

    ctx.start(2);
    let mut cmd = Command::new("bash");
    apply_managed_tool_env(&mut cmd);
    cmd.current_dir(root)
        .arg(&script)
        .arg("fefw")
        .env("NX_BUILD", &build)
        .env("NX_GAME_BUILD", &game_build)
        .env("NX_PYTHON", &python)
        .env("FEFW_SITES", &site_list)
        .env(
            "FEFW_CPU_VARIANT",
            forced_cpu.map(|c| c.key()).unwrap_or("fma"),
        );
    if output != root {
        cmd.env("FEFW_EXEFS", &prepared_exefs)
            .env("FEFW_GEN", output.join("work/lift/fefw"));
    }
    run_logged(ctx, "native build", &mut cmd)?;
    if ctx.canceled() {
        return Err("Build canceled.".into());
    }
    ctx.end(2, StageStatus::Done, "lifted modules compiled");

    ctx.start(3);
    ctx.end(
        3,
        StageStatus::Done,
        "ASTC to BC7 transcoder built from source",
    );
    ctx.start(4);
    let exe = game_build.join("fefw");
    if !exe.is_file() {
        return Err(format!(
            "The native build finished without producing {}",
            exe.display()
        ));
    }
    ctx.end(4, StageStatus::Done, format!("{}", exe.display()));
    if let Err(e) = crate::sites::stamp(root, &site_list) {
        ctx.log(format!(
            "the built game's site list could not be written: {e}"
        ));
    }

    ctx.start(5);
    let harness = shader_harness(ctx, root)?;
    let detail = if harness.built_here {
        format!("published {}", harness.program.display())
    } else if harness.through_dotnet {
        format!(
            "using the translator built here: {}",
            harness.program.display()
        )
    } else {
        format!("using {}", harness.program.display())
    };
    ctx.end(5, StageStatus::Done, detail);

    ctx.start(6);
    let report = translate_shaders(
        ctx,
        root,
        &prepared_exefs,
        &prepared_exefs.join("main"),
        &romfs,
        &harness,
        &python,
    )?;
    let detail = format!(
        "{} shaders translated{}",
        report.expected,
        report.failed_summary()
    );
    ctx.end(6, StageStatus::Done, detail);

    ctx.start(7);
    let run_dir = data.join("play");
    let mut config = crate::config::Config::default();
    config.paths.exefs = prepared_exefs.display().to_string();
    config.paths.romfs = romfs.display().to_string();
    if let Some(dlc) = dlc {
        config.paths.dlc = dlc.display().to_string();
    }
    ensure_run_config_native(root, &run_dir, &config)?;
    ctx.end(
        7,
        StageStatus::Done,
        format!("{}", run_dir.join("fefw.ini").display()),
    );
    Ok(crate::jobs::JobResult::Engine(run_dir))
}

// ---------------------------------------------------------------------------
// Runner discovery
// ---------------------------------------------------------------------------

/// Split a runner setting the way a shell would, without running a shell.
/// Spaces separate; single and double quotes group; a backslash escapes the
/// next character (inside double quotes only before `"`, `\`, `$` and `` ` ``).
pub fn words(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut any) = (Vec::new(), String::new(), false);
    let mut quote: Option<char> = None;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => cur.push(c),
            (q, '\\') => {
                match it.next() {
                    Some(n) if q.is_none() || matches!(n, '"' | '\\' | '$' | '`') => cur.push(n),
                    Some(n) => {
                        cur.push('\\');
                        cur.push(n);
                    }
                    None => cur.push('\\'),
                }
                any = true;
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Whether `name` is on PATH as an executable file, not merely a document that happens to share its name.
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| is_executable_file(&d.join(name))))
}

/// The `NAME=value` words that precede the runner program, as a shell allows.
fn split_assignments(runner: &[String]) -> (Vec<(String, String)>, &[String]) {
    let n = runner
        .iter()
        .take_while(|w| {
            w.split_once('=')
                .is_some_and(|(k, _)| !k.is_empty() && !k.contains('/'))
        })
        .count();
    let assignments = runner[..n]
        .iter()
        .filter_map(|w| {
            w.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect();
    (assignments, &runner[n..])
}

/// The values of `"key" "value"` lines in a Valve KeyValues file.
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let quoted = format!("\"{key}\"");
    text.lines()
        .filter_map(|l| l.trim().strip_prefix(quoted.as_str()))
        .filter_map(|rest| {
            rest.trim()
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
        })
        .map(|v| v.replace("\\\\", "\\"))
        .collect()
}

/// The user's Steam root and every library folder it lists. `None` without a
/// Steam install, so the error names the thing that is missing.
pub fn steam_libraries() -> Option<(PathBuf, Vec<PathBuf>)> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    for r in [
        ".local/share/Steam",
        ".steam/steam",
        ".steam/root",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ] {
        let Ok(root) = std::fs::canonicalize(home.join(r)) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) else {
            continue;
        };
        let mut libs: Vec<PathBuf> = Vec::new();
        for lib in std::iter::once(root.clone())
            .chain(vdf_values(&text, "path").into_iter().map(PathBuf::from))
        {
            let Ok(lib) = std::fs::canonicalize(lib) else {
                continue;
            };
            if lib.join("steamapps").is_dir() && !libs.contains(&lib) {
                libs.push(lib);
            }
        }
        return Some((root, libs));
    }
    None
}

/// Proton Experimental first, then the newest numbered Proton Steam installed.
/// `PROTON_DIR` names a Proton folder by hand for testing.
fn pick_proton(libs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PROTON_DIR").map(PathBuf::from) {
        return p.join("proton").is_file().then_some(p);
    }
    let rank = |name: &str| -> (u8, Vec<u32>) {
        if name.contains("Experimental") {
            return (2, vec![]);
        }
        let nums: Vec<u32> = name
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|x| x.parse().ok())
            .collect();
        (u8::from(!nums.is_empty()), nums)
    };
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for lib in libs {
        let Ok(rd) = std::fs::read_dir(lib.join("steamapps/common")) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("Proton") && e.path().join("proton").is_file() {
                found.push((name, e.path()));
            }
        }
    }
    found
        .into_iter()
        .max_by_key(|(n, _)| rank(n))
        .map(|(_, p)| p)
}

/// Steam's Proton as runner words, including the Steam Linux Runtime entry
/// point when the Proton manifest asks for one. A manually started game has to
/// set the same `STEAM_COMPAT_*` variables Steam would set.
fn steam_proton() -> Option<Vec<String>> {
    let (root, libs) = steam_libraries()?;
    let pdir = pick_proton(&libs)?;
    let s = |p: &Path| p.to_string_lossy().into_owned();
    // Under RecompLauncher the prefix lives in its data folder, so it moves and uninstalls with the game.
    let data = proton_prefix_from(
        crate::platform::launcher_data_from(&|k| std::env::var(k).ok()),
        &|k| std::env::var(k).ok(),
    )?;
    std::fs::create_dir_all(&data).ok()?;
    let mut runner = vec![
        format!("STEAM_COMPAT_DATA_PATH={}", s(&data)),
        format!("STEAM_COMPAT_CLIENT_INSTALL_PATH={}", s(&root)),
    ];
    let manifest = std::fs::read_to_string(pdir.join("toolmanifest.vdf")).unwrap_or_default();
    if let Some(appid) = vdf_values(&manifest, "require_tool_appid").first() {
        for lib in &libs {
            let acf =
                std::fs::read_to_string(lib.join(format!("steamapps/appmanifest_{appid}.acf")))
                    .unwrap_or_default();
            let Some(dir) = vdf_values(&acf, "installdir").into_iter().next() else {
                continue;
            };
            let entry = lib
                .join("steamapps/common")
                .join(&dir)
                .join("_v2-entry-point");
            if entry.is_file() {
                runner.extend([s(&entry), "--verb=waitforexitandrun".into(), "--".into()]);
                break;
            }
        }
    }
    runner.extend([s(&pdir.join("proton")), "waitforexitandrun".into()]);
    Some(runner)
}

/// The folder that holds this game's Proton prefix. Under RecompLauncher it is the game's data folder, so the prefix
/// moves and uninstalls with the game; otherwise it stays in the per-user data folder as before.
fn proton_prefix_from(
    launcher_data: Option<PathBuf>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    if let Some(data) = launcher_data {
        return Some(data.join("proton"));
    }
    env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|p| p.join("EmblemWeave").join("proton"))
}

/// Whether a compatibility runner (Steam's Proton, `umu-run` or Wine) is present.
///
/// Finding Proton reads Steam's library folders, so the answer is remembered until
/// [`refresh_runtime`] is asked to look again. Setup asks on every frame while its guide is open.
pub fn runtime_available() -> bool {
    let mut cache = RUNTIME_RUNNER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = *cache {
        return found;
    }
    let setting = std::env::var("EMBLEMWEAVE_LINUX_RUNNER").unwrap_or_default();
    let found = runner(&setting).is_ok();
    *cache = Some(found);
    found
}

/// Look for a compatibility runner again, after the player says they installed one.
pub fn refresh_runtime() {
    *RUNTIME_RUNNER.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

static RUNTIME_RUNNER: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// The command words that start `fefw.exe` on this machine. An explicit setting
/// wins; otherwise Steam's Proton, then `umu-run`, then `wine`.
pub fn runner(setting: &str) -> Result<Vec<String>, String> {
    let configured = words(setting);
    if !configured.is_empty() {
        return Ok(configured);
    }
    if let Some(proton) = steam_proton() {
        return Ok(proton);
    }
    for name in ["umu-run", "wine"] {
        if on_path(name) {
            return Ok(vec![name.to_string()]);
        }
    }
    Err("fefw.exe is a Windows program. On Linux it needs Proton, umu-run or Wine. Install Steam and Proton \
         Experimental (Library → Tools), install umu-launcher, or install Wine; then press Play again."
        .into())
}

fn is_umu(runner: &[String]) -> bool {
    let (_, words) = split_assignments(runner);
    words
        .first()
        .is_some_and(|w| Path::new(w).file_name().is_some_and(|n| n == "umu-run"))
}

/// A host path written so the Windows runtime inside Wine can open it. Proton
/// maps `/` to `Z:`, so every run-folder path is handed over in that form.
pub fn wine_path(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("Z:{s}")
    } else {
        s
    }
}

/// The reverse, for paths read out of an INI file.
pub fn host_path(p: &str) -> Option<PathBuf> {
    let p = p.trim().replace('\\', "/");
    if let Some(rest) = p.strip_prefix("Z:").or_else(|| p.strip_prefix("z:")) {
        return Some(PathBuf::from(rest));
    }
    p.starts_with('/').then(|| PathBuf::from(p))
}

/// Folders outside the Steam Linux Runtime container that the game reads. Proton
/// 8 and newer share only the home folder, `/mnt`, `/media`, `/run/media` and
/// Steam's libraries, so a dump kept elsewhere is invisible without
/// `STEAM_COMPAT_MOUNTS`. A path containing `:` cannot be passed.
pub fn container_mounts(dirs: &[PathBuf], home: Option<&Path>) -> Option<String> {
    let shared = ["/mnt", "/media", "/run/media"];
    let mut out: Vec<&Path> = Vec::new();
    for d in dirs {
        let s = d.to_string_lossy();
        if !s.starts_with('/')
            || s.contains(':')
            || shared.iter().any(|p| d.starts_with(p))
            || home.is_some_and(|h| d.starts_with(h))
        {
            continue;
        }
        // A folder already covered by a listed parent needs no second mount;
        // a new parent replaces the children it covers.
        if out.iter().any(|k| d.starts_with(k)) {
            continue;
        }
        out.retain(|k| !k.starts_with(d));
        out.push(d);
    }
    (!out.is_empty()).then(|| {
        out.iter()
            .map(|d| d.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":")
    })
}

/// The host folders named by a run configuration.
fn ini_dirs(ini: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(ini).unwrap_or_default();
    let mut section = String::new();
    let mut dirs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let wanted = matches!(
            (section.as_str(), key.as_str()),
            ("fs", "exefs")
                | ("fs", "romfs")
                | ("fs", "romfs_overlay")
                | ("fs", "mods")
                | ("aoc", "dir")
        );
        if wanted {
            if let Some(p) = host_path(value) {
                dirs.push(p);
            }
        }
    }
    dirs
}

// ---------------------------------------------------------------------------
// Run configuration
// ---------------------------------------------------------------------------

/// Set one INI key, preserving every other line and section.
fn set_ini_key(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let header = format!("[{section}]");
    let Some(start) = lines
        .iter()
        .position(|l| l.trim().eq_ignore_ascii_case(&header))
    else {
        lines.push(String::new());
        lines.push(header);
        lines.push(format!("{key} = {value}"));
        return lines.join("\n");
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map(|n| start + 1 + n)
        .unwrap_or(lines.len());
    let prefix = format!("{key} =");
    if let Some(line) = lines[start + 1..end]
        .iter_mut()
        .find(|l| l.trim_start().to_ascii_lowercase().starts_with(&prefix))
    {
        *line = format!("{key} = {value}");
    } else {
        lines.insert(end, format!("{key} = {value}"));
    }
    lines.join("\n")
}

/// Write the runtime's own `fefw.ini` when the folder has a Windows-built
/// `fefw.exe` but no configuration yet. Linux releases carry a prebuilt engine;
/// the player only chooses the dump, so the launcher can lay out the run folder
/// without running the Windows build.
pub fn ensure_run_config(
    root: &Path,
    dir: &Path,
    config: &crate::config::Config,
) -> Result<(), String> {
    ensure_run_config_with(
        root,
        dir,
        config,
        wine_path,
        "The Windows engine reads these paths inside Proton.",
        // Proton keeps the section heap: `[memory] heap_section = auto` already picks private memory under Wine.
        false,
    )
}

/// The native executable reads Linux paths directly, so no `Z:` translation is
/// involved. The file layout is otherwise identical to the Proton one.
pub fn ensure_run_config_native(
    root: &Path,
    dir: &Path,
    config: &crate::config::Config,
) -> Result<(), String> {
    ensure_run_config_with(
        root,
        dir,
        config,
        |p| p.display().to_string(),
        "Written by EmblemWeave for the native Linux engine.",
        config.graphics.heap_import_private,
    )?;
    // The native engine boots `<exefs>/main` unless `[fs] main` names a file, and a
    // retail dump's `main` is ZBIC-compressed, which its NSO loader refuses. The
    // build's prepare step leaves an uncompressed copy for the lifter at
    // game/dump/exefs/main, so the run configuration points at that copy.
    let prepared = crate::engine::lifted_main(root);
    if prepared.is_file() {
        let ini = dir.join("fefw.ini");
        let text =
            std::fs::read_to_string(&ini).map_err(|e| format!("reading {}: {e}", ini.display()))?;
        let patched = set_ini_key(&text, "fs", "main", &prepared.display().to_string());
        if patched != text {
            let tmp = dir.join("fefw.ini.tmp");
            std::fs::write(&tmp, patched).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, &ini).map_err(|e| format!("replacing {}: {e}", ini.display()))?;
        }
    }
    Ok(())
}

pub(crate) fn current_romfs(root: &Path, romfs: &Path) -> bool {
    let (corpus, _) = shader_paths(root);
    std::fs::read_to_string(corpus.join(".romfs"))
        .is_ok_and(|id| id == crate::engine::shader_source_id(romfs))
}

fn runtime_romfs(path: &Path) -> bool {
    path.is_dir()
        || (path.is_file() && (ew_format::nup::Nup::is_nup(path) || ew_format::nx::is_nx(path)))
}

fn native_build_inputs_ok(exefs: &Path, romfs: &Path) -> bool {
    exefs.is_dir() && runtime_romfs(romfs)
}

fn runtime_overlay(root: &Path, romfs: &Path) -> Option<PathBuf> {
    let overlay = crate::engine::output_root(root).join("work/romfs-overlay");
    (romfs.is_file() && overlay.is_dir() && crate::gamedata::overlay_is_current(romfs, &overlay))
        .then_some(overlay)
}

fn ensure_run_config_with(
    root: &Path,
    dir: &Path,
    config: &crate::config::Config,
    style: fn(&Path) -> String,
    note: &str,
    memory_private: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let ini = dir.join("fefw.ini");
    if ini.is_file() {
        return rewrite_ini_paths_with(root, dir, config, style, memory_private);
    }
    let exefs = PathBuf::from(config.paths.exefs.trim());
    let romfs = PathBuf::from(config.paths.romfs.trim());
    if !exefs.is_dir() || !runtime_romfs(&romfs) {
        return Err("Choose your extracted game folder on Game Setup first: the run configuration needs ExeFS and RomFS."
            .into());
    }
    let save = crate::config::Config::save_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    std::fs::create_dir_all(&save).map_err(|e| format!("creating {}: {e}", save.display()))?;
    let mods = dir.join("mods");
    std::fs::create_dir_all(&mods).map_err(|e| format!("creating {}: {e}", mods.display()))?;
    let dlc_path = PathBuf::from(config.paths.dlc.trim());
    let dlc = dlc_path
        .is_dir()
        .then(|| style(&dlc_path))
        .unwrap_or_default();
    let dlc_exclude = dlc_path
        .is_dir()
        .then(|| crate::dlc::disabled_ids_any(&dlc_path).join(","))
        .unwrap_or_default();
    let (_, spirv_cache) = shader_paths(root);
    let text = format!(
        "; Written by EmblemWeave on Linux. {note}\n\
         [log]\npath = fefw.log\n\
         [fs]\nexefs = {}\nromfs = {}\n{}save_dir = {}\nmods = {}\n\
         [aoc]\ndir = {}\nexclude = {}\n\
         [nvn]\nshader_cache = {}\nbc7_cache = {}\n\
         [upscale]\nmode = off\n\
         [dlss]\nupscaler = auto\n\
         [diag]\nwatchdog_seconds = 30\n\
         [fatal]\nreport_path = {}\n\
         [fefw]\nfps60 = 1\n\
         [memory]\nheap_import_private = {}\n\
         [engine]\nbuilt_by = {}\n",
        style(&exefs),
        style(&romfs),
        runtime_overlay(root, &romfs)
            .map(|p| format!("romfs_overlay = {}\n", style(&p)))
            .unwrap_or_default(),
        style(&save),
        style(&mods),
        dlc,
        dlc_exclude,
        style(&spirv_cache),
        style(&bc7_cache_dir(root)),
        style(&dir.join("fefw_fatal.txt")),
        if memory_private { 1 } else { 0 },
        env!("CARGO_PKG_VERSION"),
    );
    let tmp = dir.join("fefw.ini.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &ini).map_err(|e| format!("replacing {}: {e}", ini.display()))
}

/// Rewrite the path keys of an existing run configuration. A folder copied from
/// Windows carries `C:/Users/...` and `D:/...` paths; they do not exist inside
/// the Proton prefix. Host folders chosen in the launcher are authoritative, so
/// they are written in `Z:` form before every launch.
pub fn rewrite_ini_paths(
    root: &Path,
    dir: &Path,
    config: &crate::config::Config,
) -> Result<(), String> {
    rewrite_ini_paths_with(root, dir, config, wine_path, false)
}

/// The native build writes real Linux paths. It shares the key handling with
/// the Proton rewrite so both modes agree on which settings the launcher owns.
pub fn rewrite_ini_paths_native(
    root: &Path,
    dir: &Path,
    config: &crate::config::Config,
) -> Result<(), String> {
    rewrite_ini_paths_with(
        root,
        dir,
        config,
        |p| p.display().to_string(),
        config.graphics.heap_import_private,
    )
}

fn rewrite_ini_paths_with(
    root: &Path,
    dir: &Path,
    config: &crate::config::Config,
    style: fn(&Path) -> String,
    memory_private: bool,
) -> Result<(), String> {
    let ini = dir.join("fefw.ini");
    let Ok(mut text) = std::fs::read_to_string(&ini) else {
        return Ok(());
    };
    let exefs = PathBuf::from(config.paths.exefs.trim());
    let romfs = PathBuf::from(config.paths.romfs.trim());
    if exefs.is_dir() {
        text = set_ini_key(&text, "fs", "exefs", &style(&exefs));
    }
    if runtime_romfs(&romfs) {
        text = set_ini_key(&text, "fs", "romfs", &style(&romfs));
        if let Some(overlay) = runtime_overlay(root, &romfs) {
            text = set_ini_key(&text, "fs", "romfs_overlay", &style(&overlay));
        } else {
            text = crate::engine::clear_managed_overlay(
                text,
                &style(&crate::engine::output_root(root).join("work/romfs-overlay")),
            );
        }
    }
    let dlc = PathBuf::from(config.paths.dlc.trim());
    if dlc.is_dir() {
        text = set_ini_key(&text, "aoc", "dir", &style(&dlc));
        let exclude = crate::dlc::disabled_ids_any(&dlc).join(",");
        text = set_ini_key(&text, "aoc", "exclude", &exclude);
    }
    if let Some(save) = crate::config::Config::save_dir() {
        std::fs::create_dir_all(&save).ok();
        text = set_ini_key(&text, "fs", "save_dir", &style(&save));
    }
    let mods = dir.join("mods");
    std::fs::create_dir_all(&mods).ok();
    text = set_ini_key(&text, "fs", "mods", &style(&mods));
    text = set_ini_key(&text, "nvn", "shader_cache", &style(&shader_paths(root).1));
    text = set_ini_key(&text, "nvn", "bc7_cache", &style(&bc7_cache_dir(root)));
    // The native engine's heap backing: the launcher owns this key, so a folder whose ini was written by an older
    // build gets the setting the page shows instead of the engine's default.
    text = set_ini_key(
        &text,
        "memory",
        "heap_import_private",
        if memory_private { "1" } else { "0" },
    );
    // The POSIX runtime's default fatal-report path is beside the executable, which is
    // read-only inside an AppImage or RecompLauncher AppDir. Keep the report in the run
    // folder where the launcher's crash reporting reads it.
    text = set_ini_key(
        &text,
        "fatal",
        "report_path",
        &style(&dir.join("fefw_fatal.txt")),
    );
    std::fs::write(&ini, text).map_err(|e| format!("writing {}: {e}", ini.display()))
}

// ---------------------------------------------------------------------------
// Launch
// ---------------------------------------------------------------------------

/// Build the command that starts `fefw.exe` through `runner`. Leading
/// `NAME=value` words become environment variables; the first other word is the
/// program.
pub fn exe_command(
    exe: &Path,
    dir: &Path,
    runner: &[String],
    extra_env: &[(String, String)],
) -> Command {
    let (assignments, words) = split_assignments(runner);
    let mut cmd = match words.split_first() {
        None => Command::new(exe),
        Some((program, args)) => {
            let mut c = Command::new(program);
            c.args(args).arg(exe);
            c
        }
    };
    cmd.envs(assignments);
    cmd.envs(extra_env.iter().map(|(k, v)| (k, v)));
    cmd.current_dir(dir);
    cmd
}

/// Start the game. The caller keeps the returned child so the existing
/// first-frame watcher in `engine::play` can report a black window or a crash.
pub fn start(
    exe: &Path,
    dir: &Path,
    launcher_root: &Path,
    config: &crate::config::Config,
) -> Result<Child, String> {
    let setting = std::env::var("EMBLEMWEAVE_LINUX_RUNNER").unwrap_or_default();
    let runner = runner(&setting)?;
    let ini = dir.join("fefw.ini");
    let mut cmd = exe_command(exe, dir, &runner, &[]);
    cmd.arg("--ini").arg(wine_path(&ini));
    cmd.env("NXRT_LAUNCHER_DIR", wine_path(launcher_root))
        .env("NXRT_DIAG_WATCHDOG_SECONDS", "30")
        .env("NXRT_GFX_LOG_FPS", "1")
        .env("DISABLE_VK_LAYER_reshade_1", "1")
        .env("DISABLE_VK_LAYER_reshade", "1");
    for (key, value) in crate::engine::launch_env(config) {
        cmd.env(key, value);
    }
    if is_umu(&runner) && std::env::var_os("GAMEID").is_none() {
        cmd.env("GAMEID", "0");
    }
    if std::env::var_os("STEAM_COMPAT_MOUNTS").is_none() {
        let mut dirs = ini_dirs(&ini);
        dirs.push(dir.to_path_buf());
        dirs.push(launcher_root.to_path_buf());
        if let Some(mounts) = container_mounts(
            &dirs,
            std::env::var_os("HOME").map(PathBuf::from).as_deref(),
        ) {
            cmd.env("STEAM_COMPAT_MOUNTS", mounts);
        }
    }
    cmd.stdin(Stdio::null());
    cmd.spawn().map_err(|e| {
        format!(
            "starting {} through {}: {e}. Install Proton, umu-run or Wine, or set EMBLEMWEAVE_LINUX_RUNNER to the runner command.",
            exe.display(),
            runner.join(" ")
        )
    })
}

// ---------------------------------------------------------------------------
// Steam shortcuts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Map(Vec<(Vec<u8>, Node)>),
    Str(Vec<u8>),
    Int(u32),
    Float([u8; 4]),
    U64(u64),
}

fn cstr<'a>(d: &'a [u8], i: &mut usize) -> Result<&'a [u8], String> {
    let end = d[*i..]
        .iter()
        .position(|&b| b == 0)
        .ok_or("shortcuts.vdf: unterminated string")?
        + *i;
    let s = &d[*i..end];
    *i = end + 1;
    Ok(s)
}

fn take<const N: usize>(d: &[u8], i: &mut usize) -> Result<[u8; N], String> {
    let b: [u8; N] = d
        .get(*i..*i + N)
        .ok_or("shortcuts.vdf: cut short")?
        .try_into()
        .unwrap();
    *i += N;
    Ok(b)
}

fn parse_map(d: &[u8], i: &mut usize) -> Result<Vec<(Vec<u8>, Node)>, String> {
    let mut out = Vec::new();
    loop {
        let t = *d.get(*i).ok_or("shortcuts.vdf: cut short")?;
        *i += 1;
        if t == 0x08 {
            return Ok(out);
        }
        let key = cstr(d, i)?.to_vec();
        let value = match t {
            0x00 => Node::Map(parse_map(d, i)?),
            0x01 => Node::Str(cstr(d, i)?.to_vec()),
            0x02 => Node::Int(u32::from_le_bytes(take::<4>(d, i)?)),
            0x03 => Node::Float(take::<4>(d, i)?),
            0x07 => Node::U64(u64::from_le_bytes(take::<8>(d, i)?)),
            other => return Err(format!("shortcuts.vdf: unknown field type 0x{other:02x}")),
        };
        out.push((key, value));
    }
}

pub fn parse(d: &[u8]) -> Result<Vec<(Vec<u8>, Node)>, String> {
    let mut i = 0;
    let top = parse_map(d, &mut i)?;
    if i != d.len() {
        return Err("shortcuts.vdf: data after the end".into());
    }
    Ok(top)
}

fn write_map(out: &mut Vec<u8>, map: &[(Vec<u8>, Node)]) {
    for (key, value) in map {
        let kind = match value {
            Node::Map(_) => 0x00,
            Node::Str(_) => 0x01,
            Node::Int(_) => 0x02,
            Node::Float(_) => 0x03,
            Node::U64(_) => 0x07,
        };
        out.push(kind);
        out.extend_from_slice(key);
        out.push(0);
        match value {
            Node::Map(m) => write_map(out, m),
            Node::Str(s) => {
                out.extend_from_slice(s);
                out.push(0);
            }
            Node::Int(n) => out.extend_from_slice(&n.to_le_bytes()),
            Node::Float(b) => out.extend_from_slice(b),
            Node::U64(n) => out.extend_from_slice(&n.to_le_bytes()),
        }
    }
    out.push(0x08);
}

pub fn write(top: &[(Vec<u8>, Node)]) -> Vec<u8> {
    let mut out = Vec::new();
    write_map(&mut out, top);
    out
}

fn get<'a>(map: &'a [(Vec<u8>, Node)], key: &str) -> Option<&'a Node> {
    map.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key.as_bytes()))
        .map(|(_, v)| v)
}

fn set(map: &mut Vec<(Vec<u8>, Node)>, key: &str, value: Node) {
    match map
        .iter_mut()
        .find(|(k, _)| k.eq_ignore_ascii_case(key.as_bytes()))
    {
        Some(e) => e.1 = value,
        None => map.push((key.as_bytes().to_vec(), value)),
    }
}

fn string_of(map: &[(Vec<u8>, Node)], key: &str) -> String {
    match get(map, key) {
        Some(Node::Str(s)) => String::from_utf8_lossy(s).into_owned(),
        _ => String::new(),
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// The id Steam derives for a non-Steam shortcut. It keys the shortcut's
/// artwork and compatibility settings.
pub fn shortcut_id(exe_quoted: &str, name: &str) -> u32 {
    crc32(format!("{exe_quoted}{name}").as_bytes()) | 0x8000_0000
}

fn quoted(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

fn is_ours(entry: &[(Vec<u8>, Node)], exe: &Path) -> bool {
    string_of(entry, "Exe").trim().trim_matches('"') == exe.to_string_lossy()
}

/// `%command% --ini fefw.ini`: the shortcut starts in the run folder, so the
/// runtime finds its configuration without a Windows path in the launch options.
pub fn shortcut_launch_options() -> String {
    "%command% --ini fefw.ini".into()
}

fn upsert(top: &mut Vec<(Vec<u8>, Node)>, exe: &Path, start_dir: &Path) -> Result<bool, String> {
    upsert_named(top, APP_NAME, exe, start_dir, &shortcut_launch_options())
}

/// Add or refresh one shortcut, identified by its executable path, without
/// matching unrelated entries with a different name. Returns true when an
/// existing entry was updated.
fn upsert_named(
    top: &mut Vec<(Vec<u8>, Node)>,
    name: &str,
    exe: &Path,
    start_dir: &Path,
    options: &str,
) -> Result<bool, String> {
    if top.is_empty() {
        top.push((b"shortcuts".to_vec(), Node::Map(vec![])));
    }
    let Some(Node::Map(list)) = top
        .iter_mut()
        .find(|(k, _)| k.eq_ignore_ascii_case(b"shortcuts"))
        .map(|(_, v)| v)
    else {
        return Err("shortcuts.vdf has no shortcuts list".into());
    };
    let exe_q = quoted(exe);
    if let Some((_, Node::Map(entry))) = list
        .iter_mut()
        .find(|(_, v)| matches!(v, Node::Map(e) if is_ours(e, exe)))
    {
        set(entry, "AppName", Node::Str(name.as_bytes().to_vec()));
        set(entry, "Exe", Node::Str(exe_q.into_bytes()));
        set(entry, "StartDir", Node::Str(quoted(start_dir).into_bytes()));
        set(
            entry,
            "LaunchOptions",
            Node::Str(options.as_bytes().to_vec()),
        );
        return Ok(true);
    }
    let index = (0..)
        .map(|n: usize| n.to_string())
        .find(|n| !list.iter().any(|(k, _)| k == n.as_bytes()))
        .unwrap();
    let s = |v: &str| Node::Str(v.as_bytes().to_vec());
    let entry = vec![
        (b"appid".to_vec(), Node::Int(shortcut_id(&exe_q, name))),
        (b"AppName".to_vec(), s(name)),
        (b"Exe".to_vec(), s(&exe_q)),
        (b"StartDir".to_vec(), s(&quoted(start_dir))),
        (b"icon".to_vec(), s("")),
        (b"ShortcutPath".to_vec(), s("")),
        (b"LaunchOptions".to_vec(), s(options)),
        (b"IsHidden".to_vec(), Node::Int(0)),
        (b"AllowDesktopConfig".to_vec(), Node::Int(1)),
        (b"AllowOverlay".to_vec(), Node::Int(1)),
        (b"OpenVR".to_vec(), Node::Int(0)),
        (b"Devkit".to_vec(), Node::Int(0)),
        (b"DevkitGameID".to_vec(), s("")),
        (b"DevkitOverrideAppID".to_vec(), Node::Int(0)),
        (b"LastPlayTime".to_vec(), Node::Int(0)),
        (b"FlatpakAppID".to_vec(), s("")),
        (b"tags".to_vec(), Node::Map(vec![])),
    ];
    list.push((index.into_bytes(), Node::Map(entry)));
    Ok(false)
}

/// Remove entries whose executable matches `exe`, then renumber the shortcut
/// keys so the file stays in the 0..n form Steam itself writes. Other entries
/// are kept byte-for-byte. Returns true when something was removed.
fn remove_named(top: &mut Vec<(Vec<u8>, Node)>, exe: &Path) -> Result<bool, String> {
    let Some(Node::Map(list)) = top
        .iter_mut()
        .find(|(k, _)| k.eq_ignore_ascii_case(b"shortcuts"))
        .map(|(_, v)| v)
    else {
        return Ok(false);
    };
    let before = list.len();
    list.retain(|(_, v)| !matches!(v, Node::Map(e) if is_ours(e, exe)));
    if list.len() == before {
        return Ok(false);
    }
    for (index, (key, _)) in list.iter_mut().enumerate() {
        *key = index.to_string().into_bytes();
    }
    Ok(true)
}

/// The Steam accounts on this computer.
fn accounts(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root.join("userdata"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n != "0" && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    v.sort();
    v
}

fn steam_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|e| {
        e.file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
            .is_some()
            && std::fs::read_to_string(e.path().join("comm"))
                .map(|c| c.trim() == "steam")
                .unwrap_or(false)
    })
}

fn steam_command(flatpak: bool) -> Command {
    if flatpak {
        let mut c = Command::new("flatpak");
        c.args(["run", "com.valvesoftware.Steam"]);
        c
    } else {
        Command::new("steam")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShortcutChange {
    Added,
    Updated,
    Removed,
    Unchanged,
}

#[derive(Debug, Default)]
struct ShortcutSummary {
    accounts: usize,
    added: usize,
    updated: usize,
    removed: usize,
    unchanged: usize,
    failed: Vec<String>,
}

/// Change one `shortcuts.vdf` file in place with a single backup and a temp
/// file + rename. An unknown layout is refused without writing anything.
fn apply_to_shortcuts_file(
    path: &Path,
    exe: &Path,
    start_dir: &Path,
    name: &str,
    options: &str,
    remove: bool,
) -> Result<ShortcutChange, String> {
    let old = std::fs::read(path).ok();
    let mut top = match &old {
        Some(d) => {
            let top = parse(d)?;
            if write(&top) != *d {
                return Err(format!(
                    "{} has a layout the launcher does not know; it was left unchanged.",
                    path.display()
                ));
            }
            top
        }
        None => vec![],
    };
    let change = if remove {
        if remove_named(&mut top, exe)? {
            ShortcutChange::Removed
        } else {
            return Ok(ShortcutChange::Unchanged);
        }
    } else if upsert_named(&mut top, name, exe, start_dir, options)? {
        ShortcutChange::Updated
    } else {
        ShortcutChange::Added
    };
    let backup = path.with_extension("vdf.emblemweave-backup");
    if let (Some(d), false) = (&old, backup.exists()) {
        std::fs::write(&backup, d)
            .map_err(|e| format!("cannot back up {}: {e}", path.display()))?;
    }
    let tmp = path.with_extension("vdf.tmp");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    std::fs::write(&tmp, write(&top))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    Ok(change)
}

/// Apply one shortcut change to every signed-in account. Steam keeps
/// `shortcuts.vdf` in memory, so a running Steam is asked to quit first and is
/// started again afterwards (unless EMBLEMWAVE_NO_STEAM_RESTART is set).
fn change_shortcuts(
    root: &Path,
    exe: &Path,
    start_dir: &Path,
    name: &str,
    options: &str,
    remove: bool,
    empty_accounts_message: &str,
) -> Result<ShortcutSummary, String> {
    let accts = accounts(root);
    if accts.is_empty() {
        return Err(empty_accounts_message.to_string());
    }
    let flatpak = root.starts_with("/home") && root.to_string_lossy().contains(".var/app/");
    let was_running = steam_running();
    if was_running {
        let _ = steam_command(flatpak)
            .arg("-shutdown")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let started = Instant::now();
        while steam_running() {
            if started.elapsed() > Duration::from_secs(45) {
                return Err("Steam did not close. Quit it from its menu and try again.".into());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    let mut summary = ShortcutSummary {
        accounts: accts.len(),
        ..Default::default()
    };
    for account in &accts {
        match apply_to_shortcuts_file(
            &account.join("config/shortcuts.vdf"),
            exe,
            start_dir,
            name,
            options,
            remove,
        ) {
            Ok(ShortcutChange::Added) => summary.added += 1,
            Ok(ShortcutChange::Updated) => summary.updated += 1,
            Ok(ShortcutChange::Removed) => summary.removed += 1,
            Ok(ShortcutChange::Unchanged) => summary.unchanged += 1,
            Err(e) => summary.failed.push(e),
        }
    }
    if was_running && std::env::var_os("EMBLEMWEAVE_NO_STEAM_RESTART").is_none() {
        let mut c = steam_command(flatpak);
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = c.spawn();
    }
    Ok(summary)
}

/// Add the game to every Steam account as a non-Steam game. The file can be the
/// native Linux engine (`release/fefw`), which Steam starts directly, or
/// `fefw.exe`, which Steam starts with Proton; either way the shortcut makes
/// Game Mode work without a terminal. Steam holds `shortcuts.vdf` in memory, so
/// it must be closed while the file changes; a running Steam is asked to quit.
pub fn add_to_steam(exe: &Path, start_dir: &Path) -> Result<String, String> {
    if !exe.is_file() {
        return Err("the game is not built yet: there is no game executable to add".into());
    }
    let native = is_native_exe(exe);
    if [exe.to_string_lossy(), start_dir.to_string_lossy()]
        .iter()
        .any(|p| p.contains('"'))
    {
        return Err("The game's folder has a \" in its path, which a Steam shortcut cannot hold. Move it to a folder without one."
            .into());
    }
    let (root, _) = steam_libraries()
        .ok_or("Steam was not found (no ~/.steam/steam or ~/.local/share/Steam).")?;
    let summary = change_shortcuts(
        &root,
        exe,
        start_dir,
        APP_NAME,
        &shortcut_launch_options(),
        false,
        "Steam has no signed-in account on this PC yet. Start Steam and sign in once, then press Add to Steam.",
    )?;
    if !summary.failed.is_empty() {
        let done = summary.updated + summary.added;
        let head = if done == 0 {
            "Not added to Steam".to_string()
        } else {
            format!("Added for {done} of {} Steam accounts", summary.accounts)
        };
        return Err(format!("{head}: {}", summary.failed.join(" ")));
    }
    let starts = if native {
        "Steam starts the native Linux engine directly"
    } else {
        "Steam runs fefw.exe with Proton"
    };
    if summary.added == 0 {
        Ok(format!(
            "{APP_NAME} was already in Steam; its shortcut now starts {starts} from the run folder."
        ))
    } else {
        Ok(format!(
            "Added {APP_NAME} to Steam. {starts}; it is now available in Desktop Mode and Game Mode."
        ))
    }
}

/// The launcher's shortcut launch option. `--handheld` makes the shortcut open
/// the controller-first layout even if Steam's environment does not identify
/// the session; removing that flag from the shortcut's Steam properties lets
/// the saved Auto/On/Off mode decide instead.
pub fn launcher_shortcut_launch_options() -> String {
    "%command% --handheld".into()
}

/// Add the running launcher to every signed-in Steam account as a non-Steam
/// application. This is the same explicit, reversible workflow as the game
/// shortcut: the user presses a button, Steam is restarted while the file is
/// written, and a backup is kept beside `shortcuts.vdf`.
pub fn add_launcher_to_steam(exe: &Path, start_dir: &Path) -> Result<String, String> {
    if !exe.is_file() {
        return Err("the launcher executable was not found; nothing was changed".into());
    }
    if [exe.to_string_lossy(), start_dir.to_string_lossy()]
        .iter()
        .any(|p| p.contains('"'))
    {
        return Err("The launcher's folder has a quote character in its path, which a Steam shortcut cannot hold. Move it to a folder without one."
            .into());
    }
    let (root, _) = steam_libraries()
        .ok_or("Steam was not found (no ~/.steam/steam or ~/.local/share/Steam).")?;
    let summary = change_shortcuts(
        &root,
        exe,
        start_dir,
        LAUNCHER_APP_NAME,
        &launcher_shortcut_launch_options(),
        false,
        "Steam has no signed-in account on this PC yet. Start Steam and sign in once, then try again.",
    )?;
    if !summary.failed.is_empty() {
        let done = summary.updated + summary.added;
        let head = if done == 0 {
            "Not added to Steam".to_string()
        } else {
            format!("Added for {done} of {} Steam accounts", summary.accounts)
        };
        return Err(format!("{head}: {}", summary.failed.join(" ")));
    }
    if summary.added == 0 {
        Ok(format!(
            "{LAUNCHER_APP_NAME} was already in Steam; its shortcut now starts the launcher in handheld mode from {}. Remove --handheld from its Steam launch options to use the saved Auto/On/Off mode instead.",
            start_dir.display()
        ))
    } else {
        Ok(format!(
            "Added {LAUNCHER_APP_NAME} to Steam. It starts the launcher with --handheld so it opens ready for a controller in Desktop Mode and Game Mode; the game shortcut stays separate."
        ))
    }
}

/// Remove the launcher's own shortcut from every signed-in Steam account. The
/// game shortcut and the rest of the user's library are untouched. Returns a
/// normal message when the shortcut was already absent.
pub fn remove_launcher_from_steam(exe: &Path) -> Result<String, String> {
    let (root, _) = steam_libraries()
        .ok_or("Steam was not found (no ~/.steam/steam or ~/.local/share/Steam).")?;
    let start_dir = exe.parent().unwrap_or(exe);
    let summary = change_shortcuts(
        &root,
        exe,
        start_dir,
        LAUNCHER_APP_NAME,
        "",
        true,
        "Steam has no signed-in account on this PC yet. Start Steam and sign in once, then try again.",
    )?;
    if !summary.failed.is_empty() {
        let done = summary.removed;
        let head = if done == 0 {
            "Not removed from Steam".to_string()
        } else {
            format!("Removed from {done} of {} Steam accounts", summary.accounts)
        };
        return Err(format!("{head}: {}", summary.failed.join(" ")));
    }
    if summary.removed == 0 {
        Ok(format!(
            "{LAUNCHER_APP_NAME} was not in Steam; nothing changed."
        ))
    } else {
        Ok(format!(
            "Removed {LAUNCHER_APP_NAME} from {} Steam account{}. The game shortcut, if added, is unchanged.",
            summary.removed,
            if summary.removed == 1 { "" } else { "s" }
        ))
    }
}

/// Read-only check for whether the launcher shortcut exists in any account.
/// Used by the Handheld page to label the add/remove button without closing
/// Steam or changing a file.
pub fn launcher_shortcut_present(exe: &Path) -> bool {
    let Some((root, _)) = steam_libraries() else {
        return false;
    };
    accounts(&root).into_iter().any(|account| {
        let Ok(data) = std::fs::read(account.join("config/shortcuts.vdf")) else {
            return false;
        };
        let Ok(top) = parse(&data) else {
            return false;
        };
        let Some(Node::Map(list)) = get(&top, "shortcuts") else {
            return false;
        };
        list.iter()
            .any(|(_, value)| matches!(value, Node::Map(entry) if is_ours(entry, exe)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_uses_detected_package_paths_and_keeps_explicit_overrides() {
        let mut config = crate::config::Config::default();
        let game = crate::gamedata::GameData {
            exefs: Some("/work/exefs".into()),
            romfs: Some("/game.nup".into()),
            ..Default::default()
        };
        use_detected_paths(&mut config, &game);
        assert_eq!(config.paths.exefs, "/work/exefs");
        assert_eq!(config.paths.romfs, "/game.nup");
        config.paths.exefs = "/custom/exefs".into();
        config.paths.romfs = "/custom/romfs".into();
        use_detected_paths(&mut config, &game);
        assert_eq!(config.paths.exefs, "/custom/exefs");
        assert_eq!(config.paths.romfs, "/custom/romfs");
    }

    #[test]
    fn play_without_game_arg_resolves_the_saved_folder() {
        let root = tempfile::tempdir().unwrap();
        let exefs = root.path().join("exefs");
        let romfs = root.path().join("romfs");
        std::fs::create_dir(&exefs).unwrap();
        std::fs::create_dir(&romfs).unwrap();
        let mut config = crate::config::Config::default();
        config.paths.game_root = root.path().display().to_string();
        resolve_saved_game(&mut config);
        assert_eq!(Path::new(&config.paths.exefs), exefs);
        assert_eq!(Path::new(&config.paths.romfs), romfs);
    }

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn a_package_with_wheels_installs_them_with_no_network() {
        let root = tempfile::tempdir().unwrap();
        let requirements = root.path().join("recomp/requirements-player.txt");
        std::fs::create_dir_all(requirements.parent().unwrap()).unwrap();
        std::fs::write(&requirements, "capstone\nlz4\n").unwrap();
        let python = Path::new("/usr/bin/python3");
        let args = |cmd: &Command| -> Vec<String> {
            cmd.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };

        // No wheel folder: the install asks the package index, as before.
        assert!(lifter_wheels_dir(root.path()).is_none());
        let online = pip_install_command(python, &requirements, &["lz4"], None);
        let online = args(&online);
        assert!(!online.iter().any(|a| a == "--no-index"), "{online:?}");
        assert!(online.iter().any(|a| a == "-r"), "{online:?}");

        // A wheel folder: pip reads only that folder, so the build needs no network.
        let wheels = root.path().join("wheels");
        std::fs::create_dir_all(&wheels).unwrap();
        std::fs::write(wheels.join("capstone-5.0.9-py3-none-any.whl"), b"").unwrap();
        assert_eq!(lifter_wheels_dir(root.path()), Some(wheels.clone()));
        let offline = pip_install_command(python, &requirements, &["lz4"], Some(&wheels));
        let offline = args(&offline);
        assert!(offline.iter().any(|a| a == "--no-index"), "{offline:?}");
        let at = offline
            .iter()
            .position(|a| a == "--find-links")
            .expect("find-links");
        assert_eq!(offline[at + 1], wheels.to_string_lossy(), "{offline:?}");
    }

    #[test]
    fn the_proton_prefix_follows_the_launcher_and_keeps_the_old_location_otherwise() {
        let launcher = proton_prefix_from(
            Some(PathBuf::from("/games/Emblem Weave/recompdata")),
            &env_of(&[("XDG_DATA_HOME", "/home/x/data"), ("HOME", "/home/x")]),
        );
        assert_eq!(
            launcher,
            Some(PathBuf::from("/games/Emblem Weave/recompdata/proton")),
            "the launcher's data folder must win over XDG_DATA_HOME"
        );

        let xdg = proton_prefix_from(
            None,
            &env_of(&[("XDG_DATA_HOME", "/home/x/data"), ("HOME", "/home/x")]),
        );
        assert_eq!(xdg, Some(PathBuf::from("/home/x/data/EmblemWeave/proton")));

        let home = proton_prefix_from(None, &env_of(&[("HOME", "/home/x")]));
        assert_eq!(
            home,
            Some(PathBuf::from("/home/x/.local/share/EmblemWeave/proton"))
        );

        // A relative XDG_DATA_HOME is ignored, as it was before this change.
        let relative = proton_prefix_from(
            None,
            &env_of(&[("XDG_DATA_HOME", "relative"), ("HOME", "/home/x")]),
        );
        assert_eq!(
            relative,
            Some(PathBuf::from("/home/x/.local/share/EmblemWeave/proton"))
        );

        assert_eq!(proton_prefix_from(None, &env_of(&[])), None);
    }

    #[test]
    fn a_runner_setting_is_split_into_words() {
        assert_eq!(
            words(r#"  env WINEPREFIX=/p  wine "#),
            ["env", "WINEPREFIX=/p", "wine"]
        );
        assert_eq!(
            words(r#""/s/Proton - Experimental/proton" waitforexitandrun"#),
            ["/s/Proton - Experimental/proton", "waitforexitandrun"]
        );
        assert_eq!(words(r#"/a\ b/wine '' x"#), ["/a b/wine", "", "x"]);
        assert_eq!(words(r#""C:\games" "a\"b""#), [r"C:\games", r#"a"b"#]);
    }

    #[test]
    fn host_paths_are_written_for_wine() {
        assert_eq!(
            wine_path(Path::new("/home/deck/Games/fefw")),
            "Z:/home/deck/Games/fefw"
        );
        assert_eq!(
            host_path("Z:/home/deck/x").unwrap(),
            PathBuf::from("/home/deck/x")
        );
        assert_eq!(
            host_path("z:\\home\\deck\\x").unwrap(),
            PathBuf::from("/home/deck/x")
        );
        assert_eq!(host_path("C:/Users/x"), None);
    }

    #[test]
    fn known_crc() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    /// A package carries the shader tools and the engine, not the recompiler: the shader half of
    /// the build is the one that can run there, and it is offered only when both are present.
    #[test]
    fn a_package_is_offered_the_shader_build_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(!recomp_sources(root), "an empty tree has no recompiler");
        assert!(!shader_tools_available(root), "nor shader tools yet");

        for rel in [
            "tools/shaders/ampere/extract_corpus.py",
            "tools/shaders/scripts/validate_cache.py",
        ] {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"#shader tool\n").unwrap();
        }
        assert!(
            !shader_tools_available(root),
            "the extractor and the validator are not enough without a translator"
        );

        let harness = root.join("tools/shaders/prebuilt/linux-x64/spirv_harness");
        std::fs::create_dir_all(harness.parent().unwrap()).unwrap();
        std::fs::write(&harness, b"ELF").unwrap();
        assert!(
            shader_tools_available(root),
            "the published translator completes the set"
        );
        assert!(
            !recomp_sources(root),
            "a package still has no recompiler sources"
        );

        let script = root.join("recomp/scripts/build_game.sh");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, b"#!/bin/sh\n").unwrap();
        assert!(recomp_sources(root), "a checkout has the recompiler");
    }

    #[test]
    fn mounted_appimage_keeps_preparation_outside_the_engine() {
        // Use a child so the mount marker and cached data directory cannot affect other tests.
        const CHILD: &str = "EW_TEST_APPIMAGE_DATA";
        let Some(dir) = std::env::var_os(CHILD) else {
            let tmp = tempfile::tempdir().unwrap();
            let mount = tmp.path().join("mount");
            let mounted_exe = mount.join("usr/bin/emblemweave");
            std::fs::create_dir_all(mounted_exe.parent().unwrap()).unwrap();
            std::fs::copy(std::env::current_exe().unwrap(), &mounted_exe).unwrap();
            let status = Command::new(&mounted_exe)
                .arg("mounted_appimage_keeps_preparation_outside_the_engine")
                .env(CHILD, tmp.path())
                .env("APPDIR", &mount)
                .env(crate::updater::APPIMAGE_MOUNT_MARKER, "1")
                .env_remove("RECOMPLAUNCHER_DATA")
                .env("XDG_CONFIG_HOME", tmp.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        };
        let dir = PathBuf::from(dir);
        let root = dir.join("mount/engine/fefw-recomp");
        let data = dir.join("EmblemWeave");
        let tool = root.join("tools/nso/prepare_exefs.py");
        std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
        std::fs::write(tool, b"").unwrap();
        let source = dir.join("dump/exefs");
        assert!(needs_prepared_main(&root, &source));
        let prepared = crate::engine::prepared_exefs(&root);
        assert!(prepared.starts_with(&data));
        std::fs::create_dir_all(&prepared).unwrap();
        std::fs::write(prepared.join("main"), b"NSO0").unwrap();
        std::fs::write(prepared.join("source.txt"), source.display().to_string()).unwrap();
        assert!(!needs_prepared_main(&root, &source));
        assert!(shader_dir(&root).starts_with(&data));
        assert!(bc7_cache_dir(&root).starts_with(&data));
        let external = dir.join("external");
        assert_eq!(crate::engine::output_root(&external), external);
    }

    /// The first start prepares the uncompressed `main` only when it is missing or came from a
    /// different ExeFS; a package's own prepared copy is used as it is.
    #[test]
    fn the_prepared_main_is_made_only_when_it_is_needed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exefs = root.join("dump/exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        std::fs::write(exefs.join("main"), b"NSO0").unwrap();

        assert!(
            !needs_prepared_main(root, &exefs),
            "without the preparation tool there is nothing this copy can do"
        );

        let tool = root.join("tools/nso/prepare_exefs.py");
        std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
        std::fs::write(&tool, b"#prepare\n").unwrap();
        assert!(
            needs_prepared_main(root, &exefs),
            "a copy with no prepared main needs one"
        );

        let prepared = root.join("game/dump/exefs");
        std::fs::create_dir_all(&prepared).unwrap();
        std::fs::write(prepared.join("main"), b"NSO0").unwrap();
        assert!(
            !needs_prepared_main(root, &exefs),
            "a prepared copy without a stamp is a package's own and is used as it is"
        );

        std::fs::write(prepared.join("source.txt"), exefs.display().to_string()).unwrap();
        assert!(
            !needs_prepared_main(root, &exefs),
            "the same ExeFS is current"
        );
        let mut main = [0u8; 0x60];
        main[..4].copy_from_slice(b"NSO0");
        std::fs::write(exefs.join("main"), main).unwrap();
        std::fs::write(
            prepared.join("source.txt"),
            format!("{}\n{}\n", exefs.display(), "00".repeat(20)),
        )
        .unwrap();
        assert!(!needs_prepared_main(root, &exefs));
        main[0x40] = 1;
        std::fs::write(exefs.join("main"), main).unwrap();
        assert!(
            needs_prepared_main(root, &exefs),
            "new build at the same path"
        );
        std::fs::write(prepared.join("source.txt"), "/somewhere/else/exefs").unwrap();
        assert!(
            needs_prepared_main(root, &exefs),
            "a prepared copy from another ExeFS is stale"
        );
    }

    #[cfg(unix)]
    fn fake_python(path: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_path_buf()
    }

    /// PR #171: the managed environment wins over a system Python, and every candidate must
    /// import zbic as well as lz4 and zstandard. A system Python with only lz4/zstandard is the
    /// failure reported for shader preparation and must not be selected.
    #[cfg(unix)]
    #[test]
    fn shader_python_prefers_the_managed_environment_and_requires_zbic() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join("data/tools/pyenv");
        std::fs::create_dir_all(env.join("bin")).unwrap();
        let full = "case \"$3\" in *lz4.block*zstandard*zbic*) exit 0;; *) exit 1;; esac";
        let old =
            "case \"$3\" in *zbic*) exit 1;; *lz4.block*zstandard*) exit 0;; *) exit 1;; esac";
        let managed = fake_python(&env.join("bin/python"), full);
        assert!(shader_python_usable(&managed));
        assert_eq!(managed_shader_python(Some(&env)), Some(managed));

        let partial = fake_python(&dir.path().join("system-python"), old);
        assert!(
            !shader_python_usable(&partial),
            "lz4 and zstandard without zbic must be rejected"
        );
        assert!(shader_python_usable(&fake_python(
            &dir.path().join("full-system-python"),
            full
        )));

        // An incomplete managed environment is skipped, never treated as usable.
        let incomplete = dir.path().join("incomplete/tools/pyenv");
        std::fs::create_dir_all(incomplete.join("bin")).unwrap();
        fake_python(&incomplete.join("bin/python"), old);
        assert_eq!(managed_shader_python(Some(&incomplete)), None);
        assert_eq!(managed_shader_python(None), None);

        // The fallback package list repairs an environment created without player requirements.
        assert_eq!(SHADER_PYTHON_IMPORTS, "import lz4.block, zstandard, zbic");
        assert!(SHADER_PYTHON_PACKAGES.contains(&"zbic"));
    }

    /// PR #172: native Game Setup accepts the same RomFS folders and .nup/.nx game packages as
    /// Play, while ExeFS still has to be an extracted folder.
    #[test]
    fn native_build_accepts_game_packages_and_extracted_folders() {
        let dir = tempfile::tempdir().unwrap();
        let exefs = dir.path().join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let romfs = dir.path().join("romfs");
        std::fs::create_dir_all(&romfs).unwrap();
        assert!(native_build_inputs_ok(&exefs, &romfs));

        let nup = dir.path().join("game.nup");
        std::fs::write(&nup, b"NUP\x01").unwrap();
        let nx = dir.path().join("game.nx");
        std::fs::write(&nx, b"NXAR").unwrap();
        assert!(runtime_romfs(&nup));
        assert!(runtime_romfs(&nx));
        assert!(native_build_inputs_ok(&exefs, &nup));
        assert!(native_build_inputs_ok(&exefs, &nx));

        let plain = dir.path().join("plain.bin");
        std::fs::write(&plain, b"not a package").unwrap();
        assert!(!runtime_romfs(&plain));
        assert!(!native_build_inputs_ok(&exefs, &plain));
        assert!(!native_build_inputs_ok(&exefs, &dir.path().join("missing")));
        // Package input does not relax the ExeFS directory check.
        assert!(!native_build_inputs_ok(&nup, &nup));
    }

    #[test]
    fn the_translator_is_made_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("spirv_harness");
        std::fs::write(&exe, b"#! /bin/sh\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o644)).unwrap();
        make_executable(&exe).unwrap();
        assert_ne!(
            std::fs::metadata(&exe).unwrap().permissions().mode() & 0o111,
            0
        );
    }

    #[test]
    fn a_shortcut_round_trips_and_is_not_duplicated() {
        let exe = Path::new("/home/deck/Games/fefw.exe");
        let mut top = vec![];
        assert!(!upsert(&mut top, exe, Path::new("/home/deck/play")).unwrap());
        let bytes = write(&top);
        assert_eq!(&bytes[..14], b"\x00shortcuts\x00\x000\x00");
        let mut back = parse(&bytes).unwrap();
        assert_eq!(write(&back), bytes);
        assert!(upsert(&mut back, exe, Path::new("/home/deck/other")).unwrap());
        let Some(Node::Map(list)) = get(&back, "shortcuts") else {
            panic!()
        };
        assert_eq!(list.len(), 1);
        let Node::Map(entry) = &list[0].1 else {
            panic!()
        };
        assert_eq!(string_of(entry, "StartDir"), "\"/home/deck/other\"");
        assert_eq!(
            string_of(entry, "LaunchOptions"),
            "%command% --ini fefw.ini"
        );
        assert!(matches!(get(entry, "appid"), Some(Node::Int(id)) if id & 0x8000_0000 != 0));
    }

    #[test]
    fn launcher_shortcut_is_separate_and_removal_leaves_the_game_shortcut() {
        let launcher = Path::new("/home/deck/Apps/EmblemWeave/EmblemWeave");
        let game = Path::new("/home/deck/Games/fefw");
        let mut top = vec![];
        assert!(!upsert(&mut top, game, Path::new("/home/deck/play")).unwrap());
        assert_eq!(launcher_shortcut_launch_options(), "%command% --handheld");
        assert!(!upsert_named(
            &mut top,
            LAUNCHER_APP_NAME,
            launcher,
            Path::new("/home/deck/Apps/EmblemWeave"),
            &launcher_shortcut_launch_options()
        )
        .unwrap());
        let bytes = write(&top);
        let mut back = parse(&bytes).unwrap();
        assert_eq!(write(&back), bytes);
        let Some(Node::Map(list)) = get(&back, "shortcuts") else {
            panic!()
        };
        assert_eq!(list.len(), 2, "game and launcher are separate entries");
        let values: Vec<(String, String, String)> = list
            .iter()
            .filter_map(|(_, v)| match v {
                Node::Map(e) => Some((
                    string_of(e, "AppName"),
                    string_of(e, "LaunchOptions"),
                    string_of(e, "Exe"),
                )),
                _ => None,
            })
            .collect();
        assert!(values.iter().any(|(n, o, e)| n == LAUNCHER_APP_NAME
            && o == "%command% --handheld"
            && e.contains("EmblemWeave")));
        assert!(values
            .iter()
            .any(|(n, o, _)| n == APP_NAME && o == "%command% --ini fefw.ini"));
        // Refreshing the launcher entry updates in place, never duplicates it.
        assert!(upsert_named(
            &mut back,
            LAUNCHER_APP_NAME,
            launcher,
            Path::new("/home/deck/Apps/EmblemWeave"),
            &launcher_shortcut_launch_options()
        )
        .unwrap());
        let Some(Node::Map(list)) = get(&back, "shortcuts") else {
            panic!()
        };
        assert_eq!(list.len(), 2);
        // Removing the launcher entry renumbers and keeps the game entry.
        assert!(remove_named(&mut back, launcher).unwrap());
        let written = write(&back);
        let reparsed = parse(&written).unwrap();
        assert_eq!(write(&reparsed), written);
        let Some(Node::Map(list)) = get(&reparsed, "shortcuts") else {
            panic!()
        };
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, b"0".to_vec());
        let Node::Map(entry) = &list[0].1 else {
            panic!()
        };
        assert_eq!(string_of(entry, "AppName"), APP_NAME);
        assert!(!remove_named(&mut back, launcher).unwrap(), "already gone");
    }

    #[test]
    fn shortcut_file_change_keeps_a_backup_and_refuses_unknown_layouts() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config/shortcuts.vdf");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let game = Path::new("/home/deck/Games/fefw");
        let launcher = Path::new("/home/deck/Apps/EmblemWeave/EmblemWeave");
        assert_eq!(
            apply_to_shortcuts_file(
                &path,
                game,
                Path::new("/home/deck/play"),
                APP_NAME,
                &shortcut_launch_options(),
                false
            )
            .unwrap(),
            ShortcutChange::Added
        );
        assert_eq!(
            apply_to_shortcuts_file(
                &path,
                launcher,
                Path::new("/home/deck/Apps/EmblemWeave"),
                LAUNCHER_APP_NAME,
                &launcher_shortcut_launch_options(),
                false
            )
            .unwrap(),
            ShortcutChange::Added
        );
        let backup = path.with_extension("vdf.emblemweave-backup");
        assert!(
            backup.is_file(),
            "second write keeps a backup of the original"
        );
        let backup_bytes = std::fs::read(&backup).unwrap();
        assert_eq!(parse(&backup_bytes).unwrap().len(), 1);
        assert_eq!(
            apply_to_shortcuts_file(
                &path,
                launcher,
                Path::new("/home/deck/Apps/EmblemWeave"),
                LAUNCHER_APP_NAME,
                &launcher_shortcut_launch_options(),
                true
            )
            .unwrap(),
            ShortcutChange::Removed
        );
        let remaining = parse(&std::fs::read(&path).unwrap()).unwrap();
        let Some(Node::Map(list)) = get(&remaining, "shortcuts") else {
            panic!()
        };
        assert_eq!(list.len(), 1);
        assert_eq!(
            std::fs::read(&backup).unwrap(),
            backup_bytes,
            "backup is not overwritten"
        );
        assert_eq!(
            apply_to_shortcuts_file(
                &path,
                launcher,
                Path::new("/home/deck/Apps/EmblemWeave"),
                LAUNCHER_APP_NAME,
                "",
                true
            )
            .unwrap(),
            ShortcutChange::Unchanged
        );

        // A file with an unknown layout is refused and left byte-for-byte as it was.
        let odd = tmp.path().join("odd.vdf");
        std::fs::write(&odd, b"not a shortcuts.vdf").unwrap();
        assert!(apply_to_shortcuts_file(
            &odd,
            launcher,
            tmp.path(),
            LAUNCHER_APP_NAME,
            &launcher_shortcut_launch_options(),
            false
        )
        .is_err());
        assert_eq!(std::fs::read(&odd).unwrap(), b"not a shortcuts.vdf");
    }

    #[test]
    fn folders_outside_the_container_are_mounted() {
        let p = |s: &str| PathBuf::from(s);
        let home = p("/home/me");
        let dirs = [
            p("/home/me/fefw"),
            p("/cracks/ROMs/FEFW/romfs"),
            p("/cracks/ROMs/FEFW/exefs"),
            p("/cracks/ROMs"),
            p("/mnt/sd/x"),
            p("/run/media/me/sd"),
        ];
        assert_eq!(
            container_mounts(&dirs, Some(&home)).as_deref(),
            Some("/cracks/ROMs")
        );
        assert_eq!(
            container_mounts(&[p("/home/me/a"), p("/media/b"), p("/a:b")], Some(&home)),
            None
        );
        assert_eq!(
            container_mounts(&[p("/games/r"), p("/srv/d")], None).as_deref(),
            Some("/games/r:/srv/d")
        );
    }

    #[test]
    fn the_run_configuration_is_rewritten_for_wine() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("engine");
        let dump = dir.path().join("dump");
        std::fs::create_dir_all(dump.join("exefs")).unwrap();
        std::fs::create_dir_all(dump.join("romfs")).unwrap();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let ini = run.join("fefw.ini");
        std::fs::write(&ini, "[fs]\nexefs = C:/old/exefs\nromfs = C:/old/romfs\nsave_dir = C:/old/save\nmods = mods\n").unwrap();
        let mut config = crate::config::Config::default();
        config.paths.exefs = dump.join("exefs").display().to_string();
        config.paths.romfs = dump.join("romfs").display().to_string();
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(text.contains("C:/old/exefs"));
        rewrite_ini_paths(&root, &run, &config).unwrap();
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(text.contains(&format!("exefs = Z:{}", dump.join("exefs").display())));
        assert!(!text.contains("C:/old/exefs"));
        assert!(text.contains("mods = Z:"));
        assert!(
            text.contains(&format!(
                "report_path = Z:{}",
                run.join("fefw_fatal.txt").display()
            )),
            "the fatal report stays in the run folder: {text}"
        );
    }

    /// A retail dump's `main` is ZBIC-compressed and the native NSO loader refuses it, so the run configuration names
    /// the uncompressed copy the build's prepare step leaves for the lifter.
    #[test]
    fn the_native_run_configuration_points_at_the_uncompressed_main() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("engine");
        let dump = dir.path().join("dump");
        std::fs::create_dir_all(dump.join("exefs")).unwrap();
        std::fs::create_dir_all(dump.join("romfs")).unwrap();
        let prepared_dir = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&prepared_dir).unwrap();
        let prepared = prepared_dir.join("main");
        std::fs::write(&prepared, b"NSO0").unwrap();
        let mut config = crate::config::Config::default();
        config.paths.exefs = dump.join("exefs").display().to_string();
        config.paths.romfs = dump.join("romfs").display().to_string();

        let run = dir.path().join("play");
        ensure_run_config_native(&root, &run, &config).unwrap();
        let text = std::fs::read_to_string(run.join("fefw.ini")).unwrap();
        assert!(
            text.contains(&format!("main = {}", prepared.display())),
            "the ini names the uncompressed main: {text}"
        );
        assert!(
            text.contains(&format!(
                "[fatal]\nreport_path = {}",
                run.join("fefw_fatal.txt").display()
            )),
            "the fatal report lands in the run folder: {text}"
        );
        assert_eq!(
            text.matches("report_path = ").count(),
            1,
            "one fatal key: {text}"
        );

        // Play rewrites the ini on every launch: the key must not be added twice.
        ensure_run_config_native(&root, &run, &config).unwrap();
        let again = std::fs::read_to_string(run.join("fefw.ini")).unwrap();
        assert_eq!(again.matches("main = ").count(), 1, "one key only: {again}");
    }

    /// The native run configuration carries the heap backing the Graphics page shows, both when the launcher writes
    /// the file from scratch and when it rewrites one an older build left behind. Without the key the engine keeps
    /// its section heap, which AMD's Linux driver cannot import: 4-7 fps instead of 60.
    #[test]
    fn the_native_run_configuration_carries_the_private_heap_setting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("engine");
        let dump = dir.path().join("dump");
        std::fs::create_dir_all(dump.join("exefs")).unwrap();
        std::fs::create_dir_all(dump.join("romfs")).unwrap();
        let mut config = crate::config::Config::default();
        config.paths.exefs = dump.join("exefs").display().to_string();
        config.paths.romfs = dump.join("romfs").display().to_string();

        // A fresh run folder: the file the build writes.
        let fresh = dir.path().join("fresh");
        ensure_run_config_native(&root, &fresh, &config).unwrap();
        let text = std::fs::read_to_string(fresh.join("fefw.ini")).unwrap();
        assert!(
            text.contains("[memory]\nheap_import_private = 1"),
            "the fresh ini names the setting: {text}"
        );

        // An ini from an older build: Play rewrites it with the value the page shows.
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let ini = run.join("fefw.ini");
        std::fs::write(&ini, "[fs]\nexefs = /old/exefs\nromfs = /old/romfs\n").unwrap();
        rewrite_ini_paths_native(&root, &run, &config).unwrap();
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(
            text.contains("heap_import_private = 1"),
            "an existing ini gets the key: {text}"
        );

        // Turning the setting off is written too, so the engine goes back to its section heap.
        config.graphics.heap_import_private = false;
        rewrite_ini_paths_native(&root, &run, &config).unwrap();
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(
            text.contains("heap_import_private = 0"),
            "the key follows the page: {text}"
        );
    }

    /// Native Linux validation for the DLC import, run configuration and
    /// exclusion path: import two packs, disable one, write the native ini,
    /// then toggle it and prove Play rewrites `[aoc] exclude` without a rebuild.
    /// The Proton configuration uses `Z:` paths with the same pack on disk.
    #[test]
    fn native_linux_dlc_import_run_config_and_exclusion() {
        const BASE: u64 = 0x0100_7EF0_1F8A_F000;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("engine");
        let dump = dir.path().join("dump");
        let exefs = dump.join("exefs");
        let romfs = dump.join("romfs");
        std::fs::create_dir_all(&exefs).unwrap();
        std::fs::create_dir_all(&romfs).unwrap();

        // A folder of two packs, like an extracted add-on dump.
        let source = dir.path().join("source");
        for id in ["04007ef01f8af001", "04007ef01f8af002"] {
            let pack = source.join(id).join("0").join("romfs");
            std::fs::create_dir_all(&pack).unwrap();
            std::fs::write(pack.join("data.bin"), id).unwrap();
        }
        let dlc = dir.path().join("dlc");
        let plan = crate::dlc::inspect(&source, BASE).expect("the folder holds add-on packs");
        assert_eq!(plan.items.len(), 2);
        let progress: crate::dlc::Progress =
            std::sync::Arc::new(std::sync::Mutex::new((0, 0, String::new())));
        let report = crate::dlc::apply(&plan, &dlc, BASE, &progress).expect("the packs import");
        assert_eq!(report.added.len(), 2);
        let packs = crate::dlc::scan(&dlc, BASE);
        assert_eq!(packs.len(), 2);
        let first = packs
            .iter()
            .find(|p| p.id == "04007EF01F8AF001")
            .expect("the first pack is registered");
        crate::dlc::set_enabled(&dlc, BASE, first, false).unwrap();
        let retained = first.romfs().join("data.bin");
        assert!(retained.is_file(), "a disabled pack keeps its files");

        let mut config = crate::config::Config::default();
        config.paths.exefs = exefs.display().to_string();
        config.paths.romfs = romfs.display().to_string();
        config.paths.dlc = dlc.display().to_string();
        let dlc_str = dlc.display().to_string();
        let aoc_value = |text: &str, key: &str| {
            let prefix = format!("{key} = ");
            text.lines()
                .find_map(|l| l.strip_prefix(&prefix).map(|v| v.trim().to_string()))
        };

        // Fresh native run configuration: Linux paths, one disabled pack listed.
        let run = dir.path().join("play-native");
        ensure_run_config_native(&root, &run, &config).unwrap();
        let ini = run.join("fefw.ini");
        let text = std::fs::read_to_string(&ini).unwrap();
        assert_eq!(aoc_value(&text, "dir").as_deref(), Some(dlc_str.as_str()));
        assert_eq!(
            aoc_value(&text, "exclude").as_deref(),
            Some("04007EF01F8AF001")
        );
        assert!(
            ini_dirs(&ini).contains(&dlc),
            "the mount list finds the DLC folder"
        );

        // Re-enabling the pack clears the exclusion on the next Play, and a
        // second disable adds it back. No rebuild is involved.
        crate::dlc::set_enabled(&dlc, BASE, first, true).unwrap();
        rewrite_ini_paths_native(&root, &run, &config).unwrap();
        let text = std::fs::read_to_string(&ini).unwrap();
        assert_eq!(aoc_value(&text, "exclude").as_deref(), Some(""));
        crate::dlc::set_enabled(&dlc, BASE, first, false).unwrap();
        rewrite_ini_paths_native(&root, &run, &config).unwrap();
        let text = std::fs::read_to_string(&ini).unwrap();
        assert_eq!(
            aoc_value(&text, "exclude").as_deref(),
            Some("04007EF01F8AF001")
        );
        assert_eq!(text.matches("[aoc]").count(), 1, "one aoc section: {text}");

        // An existing Windows-style run configuration is corrected too: stale
        // paths and an obsolete exclusion are replaced, not appended.
        let stale = dir.path().join("play-stale");
        std::fs::create_dir_all(&stale).unwrap();
        let stale_ini = stale.join("fefw.ini");
        std::fs::write(
            &stale_ini,
            "[fs]\nexefs = C:/old/exefs\nromfs = C:/old/romfs\n\
             [aoc]\ndir = C:/old/dlc\nexclude = 04007EF01F8AF002\n",
        )
        .unwrap();
        rewrite_ini_paths_native(&root, &stale, &config).unwrap();
        let text = std::fs::read_to_string(&stale_ini).unwrap();
        assert_eq!(aoc_value(&text, "dir").as_deref(), Some(dlc_str.as_str()));
        assert_eq!(
            aoc_value(&text, "exclude").as_deref(),
            Some("04007EF01F8AF001")
        );
        assert_eq!(
            text.matches("exclude = ").count(),
            1,
            "no duplicate key: {text}"
        );

        // The Proton run configuration carries the same DLC folder as Z: and
        // hides the same pack; the mount helper maps it back to the host path.
        let proton = dir.path().join("play-proton");
        ensure_run_config(&root, &proton, &config).unwrap();
        let proton_ini = proton.join("fefw.ini");
        let text = std::fs::read_to_string(&proton_ini).unwrap();
        assert_eq!(
            aoc_value(&text, "dir").as_deref(),
            Some(wine_path(&dlc).as_str())
        );
        assert_eq!(
            aoc_value(&text, "exclude").as_deref(),
            Some("04007EF01F8AF001")
        );
        assert!(ini_dirs(&proton_ini).contains(&dlc));
        assert!(retained.is_file(), "the excluded pack remains on disk");
    }

    #[test]
    fn run_logged_streams_output_and_cancels_the_whole_command_tree() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("sleep.pid");
        let script = format!("sleep 30 & echo $! > '{}'; wait", pidfile.display());
        let ctx = crate::jobs::console(&["build"]);
        let worker_ctx = ctx.clone();
        let handle = std::thread::spawn(move || {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", &script]);
            run_logged(&worker_ctx, "test command", &mut cmd)
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut grandchild = String::new();
        while Instant::now() < deadline && grandchild.is_empty() {
            grandchild = std::fs::read_to_string(&pidfile).unwrap_or_default();
            if grandchild.is_empty() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let grandchild: u32 = grandchild.trim().parse().expect("sleep pid written");
        ctx.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let result = handle.join().expect("run_logged thread");
        assert_eq!(result.unwrap_err(), "canceled");
        let stopped = crate::engine::linux_process_stopped;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !stopped(grandchild) {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            stopped(grandchild),
            "grandchild {grandchild} survived cancellation"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_non_executable_file_on_path_is_not_a_tool() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("emblemweave-test-tool");
        std::fs::write(&tool, "not a program").unwrap();
        assert!(!is_executable_file(&tool), "a plain file is not executable");
        let mut perms = std::fs::metadata(&tool).unwrap().permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&tool, perms).unwrap();
        assert!(!is_executable_file(&tool));
        let mut perms = std::fs::metadata(&tool).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&tool, perms).unwrap();
        assert!(is_executable_file(&tool));
        let mut perms = std::fs::metadata(&tool).unwrap().permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&tool, perms).unwrap();
        assert!(
            !is_executable_file(&tool),
            "removing the executable bit makes it unusable as a tool"
        );
        assert!(
            !is_executable_file(dir.path()),
            "a directory is not an executable tool"
        );
    }
}
