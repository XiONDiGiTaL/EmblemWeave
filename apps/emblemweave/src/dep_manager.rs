//! Linux dependency management: one inventory with live detection, managed user-local installs, system
//! package-manager installs through polkit, integrity checks, rollback, logging and progress.
//!
//! Everything here runs without a terminal window. Ordinary commands go through `Command::new` with
//! `stdin` closed and stdout/stderr captured; output is written to `{data}/logs/dependencies.log` and
//! only a short, actionable summary reaches the interface. Managed tools live under `{data}/tools`
//! and are installed from a staging folder and verified before they replace anything. System packages
//! are installed only through the distribution's own package manager (with package signatures checked
//! by that package manager), asking for authorization through polkit's desktop prompt, never a shell.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

const SPIRV_MIN: (u32, u32, u32) = (1, 4, 290);
const SPIRV_MIN_LABEL: &str = "1.4.290 (or 2023.1+)";
const PYTHON_MIN: (u32, u32, u32) = (3, 10, 0);
const PY_PACKAGES: [&str; 4] = ["capstone", "lz4", "zbic", "zstandard"];
const ARCH_API: &str = "https://archlinux.org/packages/extra/x86_64/spirv-tools/json/";
const ARCH_MIRROR: &str = "https://geo.mirror.pkgbuild.com";
const USER_AGENT: &str = concat!("EmblemWeave/", env!("CARGO_PKG_VERSION"));
const CURL_MISSING: &str = "curl is required for downloads and updates, but it was not found on PATH. Install curl with your package manager (the Dependencies page can do this), then try again.";

// ---------------------------------------------------------------------------
// Inventory
// ---------------------------------------------------------------------------

/// How a dependency is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Required,
    Conditional,
    Optional,
    DevOnly,
}

impl Need {
    pub fn label(self) -> &'static str {
        match self {
            Need::Required => "Required",
            Need::Conditional => "Conditional",
            Need::Optional => "Optional",
            Need::DevOnly => "Development only",
        }
    }
}

/// How the launcher can provide the dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// Downloaded and installed for this user under `{data}/tools`; no root.
    Managed,
    /// Installed by the distribution's package manager, with authorization through polkit.
    System,
    /// Ships inside this release.
    Bundled,
    /// Needs a manual step (for example a GPU driver).
    Manual,
}

/// One dependency in the Linux inventory.
#[derive(Debug, Clone)]
pub struct Dep {
    pub id: &'static str,
    pub name: &'static str,
    pub purpose: &'static str,
    pub need: Need,
    pub need_note: &'static str,
    pub min: Option<&'static str>,
    pub install: InstallKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Missing,
    Outdated,
    Incomplete,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Ready => "Installed",
            State::Missing => "Missing",
            State::Outdated => "Outdated",
            State::Incomplete => "Incomplete",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Status {
    pub state: State,
    pub installed: bool,
    pub version: Option<String>,
    pub meets_min: Option<bool>,
    pub update: String,
    pub detail: String,
    /// What to do about a problem, in one sentence. Empty when the dependency is ready.
    pub why: String,
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub dep: Dep,
    pub status: Status,
}

impl Row {
    pub fn ok(&self) -> bool {
        self.status.state == State::Ready
    }

    /// Required and not working: the launcher cannot do the dependent work.
    pub fn blocking(&self) -> bool {
        self.dep.need == Need::Required && !self.ok()
    }

    pub fn installable(&self) -> bool {
        matches!(self.dep.install, InstallKind::Managed | InstallKind::System)
    }

    /// Text of the row's main action button, or `""` when it has none.
    pub fn action_label(&self) -> &'static str {
        match (&self.dep.install, self.status.state) {
            (InstallKind::Managed, State::Ready) => "Repair",
            (InstallKind::Managed, State::Outdated) => "Update",
            (InstallKind::Managed, State::Incomplete) => "Repair",
            (InstallKind::Managed, State::Missing) => "Install",
            (InstallKind::System, State::Outdated) => "Update",
            (InstallKind::System, State::Incomplete) => "Repair",
            (InstallKind::System, State::Missing) => "Install",
            _ => "",
        }
    }
}

const ORDER: [&str; 16] = [
    "python",
    "python-packages",
    "curl",
    "spirv-tools",
    "shader-translator",
    "vulkan-loader",
    "vulkan-driver",
    "vulkan-validation-layer",
    "bash",
    "clang",
    "cmake",
    "ninja",
    "git",
    "rust",
    "dotnet",
    "unicorn",
];

fn dep_def(id: &str) -> Option<Dep> {
    let (name, purpose, need, need_note, min, install) = match id {
        "python" => (
            "Python 3 runtime",
            "Runs EmblemWeave's shader and game-preparation tools.",
            Need::Required,
            "Needed for shader preparation and native builds.",
            Some("3.10"),
            InstallKind::System,
        ),
        "python-packages" => (
            "Python packages (capstone, lz4, zbic, zstandard)",
            "Libraries EmblemWeave's tools import to decode the game and translate shaders.",
            Need::Required,
            "Needed for shader preparation and native builds.",
            None,
            InstallKind::Managed,
        ),
        "curl" => (
            "curl",
            "Transfers HTTPS downloads for updates, mods, shader tools and the Vulkan layer.",
            Need::Required,
            "Needed for downloads and updates; most desktop Linux systems include it.",
            None,
            InstallKind::System,
        ),
        "spirv-tools" => (
            "spirv-val (SPIRV-Tools)",
            "Validates compiled shaders before the engine loads them.",
            Need::Required,
            "Needed before shaders are built or translated.",
            Some(SPIRV_MIN_LABEL),
            InstallKind::Managed,
        ),
        "shader-translator" => (
            "Shader translator (spirv_harness)",
            "Translates the game's shaders into SPIR-V for the native engine.",
            Need::Required,
            "Bundled with this release; nothing to download.",
            None,
            InstallKind::Bundled,
        ),
        "vulkan-loader" => (
            "Vulkan loader (libvulkan.so.1)",
            "Loads the Vulkan graphics driver the game renders through.",
            Need::Required,
            "Needed to start the game window.",
            None,
            InstallKind::System,
        ),
        "vulkan-driver" => (
            "Vulkan 1.3 graphics driver",
            "Renders the game through Mesa RADV, Intel ANV or the NVIDIA driver.",
            Need::Required,
            "Needed to start the game window.",
            Some("1.3"),
            InstallKind::Manual,
        ),
        "vulkan-validation-layer" => (
            "Vulkan validation layer (optional)",
            "Khronos validation layer for diagnosing rendering problems.",
            Need::Optional,
            "Optional diagnostic tool; not needed to play.",
            None,
            InstallKind::Managed,
        ),
        "bash" => (
            "bash",
            "Shell used by the native engine build script.",
            Need::Conditional,
            "Only for rebuilding the engine from source; the packaged engine runs without it.",
            Some("4.0"),
            InstallKind::System,
        ),
        "clang" => (
            "clang / clang++",
            "C/C++ compiler used when rebuilding the native engine from source.",
            Need::Conditional,
            "Only for rebuilding the engine from source; the packaged engine runs without it.",
            Some("16"),
            InstallKind::System,
        ),
        "cmake" => (
            "CMake",
            "Generates the build files for a source rebuild of the engine.",
            Need::Conditional,
            "Only for rebuilding the engine from source; the packaged engine runs without it.",
            Some("3.20"),
            InstallKind::System,
        ),
        "ninja" => (
            "Ninja",
            "Runs the compiled build steps for a source rebuild of the engine.",
            Need::Conditional,
            "Only for rebuilding the engine from source; the packaged engine runs without it.",
            Some("1.10"),
            InstallKind::System,
        ),
        "git" => (
            "Git",
            "Fetches source checkouts and runs packaging and release tools.",
            Need::DevOnly,
            "Only for source development and release packaging; not needed to run EmblemWeave.",
            None,
            InstallKind::Manual,
        ),
        "rust" => (
            "Rust toolchain (cargo, rustc)",
            "Builds the EmblemWeave launcher from source.",
            Need::DevOnly,
            "Only for building the launcher from source; not needed to run EmblemWeave.",
            None,
            InstallKind::Manual,
        ),
        "dotnet" => (
            ".NET SDK 10",
            "Rebuilds the shader translator from source.",
            Need::DevOnly,
            "Only for rebuilding the shader translator from source; the release includes the prebuilt translator.",
            Some("10"),
            InstallKind::Manual,
        ),
        "unicorn" => (
            "Unicorn Engine (Python)",
            "Runs independent CPU verification tests for developers.",
            Need::DevOnly,
            "Only for development verification tests; not needed to play or build the game.",
            None,
            InstallKind::Manual,
        ),
        _ => return None,
    };
    Some(Dep {
        id: ORDER
            .iter()
            .find(|x| **x == id)
            .copied()
            .unwrap_or("python"),
        name,
        purpose,
        need,
        need_note,
        min,
        install,
    })
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn data_dir() -> Result<PathBuf, String> {
    crate::config::Config::dir().ok_or_else(|| crate::platform::NO_DATA_DIR.to_string())
}

fn cache_dir() -> Result<PathBuf, String> {
    let dir = data_dir()?.join("cache").join("deps");
    fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    Ok(dir)
}

fn tools_dir() -> Result<PathBuf, String> {
    let dir = data_dir()?.join("tools");
    fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    Ok(dir)
}

fn managed_spirv_dir() -> Option<PathBuf> {
    Some(data_dir().ok()?.join("tools").join("spirv-tools"))
}

fn managed_spirv_bin() -> Option<PathBuf> {
    Some(managed_spirv_dir()?.join("bin").join("spirv-val"))
}

fn managed_pyenv() -> Option<PathBuf> {
    Some(data_dir().ok()?.join("tools").join("pyenv"))
}

/// Where dependency logs go: `{data}/logs/dependencies.log`.
pub fn log_path() -> Option<PathBuf> {
    let dir = data_dir().ok()?.join("logs");
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("dependencies.log"))
}

/// Append one line to the dependency log. Never fails an operation.
pub fn log_line(text: &str) {
    let line = format!("[{}] {text}\n", now_secs());
    if let Some(path) = log_path() {
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

fn path_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for extra in [
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/local/sbin",
        "/usr/sbin",
        "/sbin",
    ] {
        let p = PathBuf::from(extra);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    dirs
}

fn executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn find_program(name: &str) -> Option<PathBuf> {
    for dir in path_dirs() {
        let p = dir.join(name);
        if executable_file(&p) {
            return Some(p);
        }
    }
    None
}

fn parse_version_tuple(text: &str) -> Option<(u32, u32, u32)> {
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == '.') {
                i += 1;
            }
            let token: String = bytes[start..i].iter().collect();
            let token = token.trim_matches('.');
            let mut parts = token.split('.');
            let a = parts.next().and_then(|p| p.parse::<u32>().ok());
            let b = parts
                .next()
                .and_then(|p| p.parse::<u32>().ok())
                .unwrap_or(0);
            let c = parts
                .next()
                .and_then(|p| p.parse::<u32>().ok())
                .unwrap_or(0);
            if let Some(a) = a {
                return Some((a, b, c));
            }
        } else {
            i += 1;
        }
    }
    None
}

/// The first version-looking token, for display ("3.14.10", "23.1.7").
fn first_version_text(text: &str) -> Option<String> {
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            cur.push(ch);
        } else if !cur.is_empty() {
            let trimmed = cur.trim_matches('.').to_string();
            if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return Some(trimmed);
            }
            cur.clear();
        }
    }
    let trimmed = cur.trim_matches('.').to_string();
    if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        Some(trimmed)
    } else {
        None
    }
}

fn meets(version: (u32, u32, u32), min: (u32, u32, u32)) -> bool {
    version >= min
}

fn io_err(context: &str, e: std::io::Error) -> String {
    format!("{context}: {e}")
}

/// Removes a staging folder when its install returns early, so a failed step leaves no half-built tool behind.
struct CleanupDir(PathBuf);

impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Command execution with captured output
// ---------------------------------------------------------------------------

struct CmdOut {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl CmdOut {
    fn all(&self) -> String {
        let mut out = String::new();
        if !self.stdout.trim().is_empty() {
            out.push_str(self.stdout.trim_end());
        }
        if !self.stderr.trim().is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(self.stderr.trim_end());
        }
        out
    }

    fn tail(&self, n: usize) -> String {
        let all = self.all();
        let lines: Vec<&str> = all.lines().filter(|l| !l.trim().is_empty()).collect();
        let start = lines.len().saturating_sub(n);
        lines[start..].join(" | ")
    }
}

fn drain_pipe<T: Read + Send + 'static>(mut pipe: T) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

/// Run a program directly (never through a shell), capture stdout/stderr, and kill it if it runs past `timeout`.
fn run_program(
    program: &Path,
    args: &[OsString],
    envs: &[(&str, &str)],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<CmdOut, String> {
    let label = program
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| program.display().to_string());
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not run {label}: {e}"))?;
    let out_reader = child.stdout.take().map(drain_pipe);
    let err_reader = child.stderr.take().map(drain_pipe);
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = out_reader {
                        let _ = h.join();
                    }
                    if let Some(h) = err_reader {
                        let _ = h.join();
                    }
                    return Err(format!(
                        "{label} took longer than {} seconds and was stopped",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = out_reader {
                    let _ = h.join();
                }
                if let Some(h) = err_reader {
                    let _ = h.join();
                }
                return Err(format!("could not wait for {label}: {e}"));
            }
        }
    };
    let stdout = out_reader
        .and_then(|h| h.join().ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let stderr = err_reader
        .and_then(|h| h.join().ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    Ok(CmdOut {
        success: status.success(),
        code: status.code(),
        stdout,
        stderr,
    })
}

fn os(s: &str) -> OsString {
    OsString::from(s)
}

fn os_path(p: &Path) -> OsString {
    p.as_os_str().to_os_string()
}

fn log_output(log: &mut dyn FnMut(&str), label: &str, out: &CmdOut) {
    log(&format!("{label}: exit {}", out.code.unwrap_or(-1)));
    for line in out
        .stdout
        .lines()
        .chain(out.stderr.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(400)
    {
        log(line);
    }
}

// ---------------------------------------------------------------------------
// Python runtime and packages
// ---------------------------------------------------------------------------

fn python_base() -> Option<(PathBuf, String, (u32, u32, u32))> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    // The launcher-managed standalone runtime is preferred when it exists: it is what provisioning uses
    // when the host has no suitable system Python.
    if let Some(data) = data_dir().ok() {
        let managed = data
            .join("tools")
            .join("python")
            .join("bin")
            .join("python3");
        if managed.is_file() {
            candidates.push(managed);
        }
    }
    for name in ["python3", "python"] {
        if let Some(path) = find_program(name) {
            candidates.push(path);
        }
    }
    let mut seen = Vec::new();
    for path in candidates {
        if seen.contains(&path) {
            continue;
        }
        seen.push(path.clone());
        let Ok(out) = run_program(
            &path,
            &[os("--version")],
            &[],
            None,
            Duration::from_secs(10),
        ) else {
            continue;
        };
        if !out.success {
            continue;
        }
        let text = out.all();
        let Some(version) = parse_version_tuple(&text) else {
            continue;
        };
        let display = first_version_text(&text)
            .unwrap_or_else(|| format!("{}.{}.{}", version.0, version.1, version.2));
        return Some((path, display, version));
    }
    None
}

fn venv_ready(python: &Path) -> bool {
    run_program(
        python,
        &[os("-c"), os("import venv, ensurepip")],
        &[],
        None,
        Duration::from_secs(15),
    )
    .map(|o| o.success)
    .unwrap_or(false)
}

fn python_import_versions(python: &Path) -> Option<Vec<(String, String)>> {
    const SCRIPT: &str = "import importlib.metadata as m, capstone, lz4, zbic, zstandard\nfor n in ('capstone', 'lz4', 'zbic', 'zstandard'):\n    print(n + '=' + m.version(n))";
    let out = run_program(
        python,
        &[os("-I"), os("-c"), os(SCRIPT)],
        &[("PYTHONNOUSERSITE", "1")],
        None,
        Duration::from_secs(25),
    )
    .ok()?;
    if !out.success {
        return None;
    }
    let mut versions = Vec::new();
    for line in out.stdout.lines() {
        let line = line.trim();
        if let Some((name, version)) = line.split_once('=') {
            if PY_PACKAGES.contains(&name) {
                versions.push((name.to_string(), version.trim().to_string()));
            }
        }
    }
    if versions.len() == PY_PACKAGES.len() {
        Some(versions)
    } else {
        None
    }
}

fn versions_line(versions: &[(String, String)]) -> String {
    versions
        .iter()
        .map(|(n, v)| format!("{n} {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn wheels_dir() -> Option<PathBuf> {
    let root = crate::engine::root()?;
    let p = root.join("wheels");
    p.is_dir().then_some(p)
}

/// Versions of the wheels shipped inside this package, read from their file names.
fn bundled_wheel_versions(wheels: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(entries) = fs::read_dir(wheels) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".whl") {
            continue;
        }
        let mut parts = name.split('-');
        let (Some(pkg), Some(version)) = (parts.next(), parts.next()) else {
            continue;
        };
        let normalized = pkg.to_ascii_lowercase().replace(['_', '.'], "-");
        if PY_PACKAGES.contains(&normalized.as_str()) {
            out.insert(normalized, version.to_string());
        }
    }
    out
}

fn python_update_note(versions: &[(String, String)]) -> String {
    let Some(wheels) = wheels_dir() else {
        return "Up to date".into();
    };
    let bundled = bundled_wheel_versions(&wheels);
    let mut updates = Vec::new();
    for (name, installed) in versions {
        let Some(wheel) = bundled.get(name) else {
            continue;
        };
        match (parse_version_tuple(installed), parse_version_tuple(wheel)) {
            (Some(a), Some(b)) if b > a => updates.push(format!("{name} {wheel}")),
            _ => {}
        }
    }
    if updates.is_empty() {
        "Up to date".into()
    } else {
        format!("Update available (bundled: {})", updates.join(", "))
    }
}

fn detect_python() -> Status {
    let Some((path, display, version)) = python_base() else {
        return Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: "No Python 3 interpreter was found on PATH, in the standard system folders or in the launcher's tools folder.".into(),
            why: "Press Install, or let the launcher prepare its ZBIC environment (Decode main module or EmblemWeave --provision-zbic). On Linux the launcher downloads its own pinned Python runtime when no suitable system Python exists; installing Python 3.10+ is optional.".into(),
            path: None,
        };
    };
    if !meets(version, PYTHON_MIN) {
        return Status {
            state: State::Outdated,
            installed: true,
            version: Some(display.clone()),
            meets_min: Some(false),
            update: "Update required".into(),
            detail: format!("Python {display} at {} is older than 3.10.", path.display()),
            why: "Install Python 3.10 or newer with your distribution's package manager.".into(),
            path: Some(path),
        };
    }
    if !venv_ready(&path) {
        return Status {
            state: State::Incomplete,
            installed: true,
            version: Some(display.clone()),
            meets_min: Some(true),
            update: "—".into(),
            detail: format!(
                "Python {display} is installed at {}, but it cannot create virtual environments (venv/ensurepip is missing).",
                path.display()
            ),
            why: "Install the python3-venv package (Debian/Ubuntu) or the distribution's equivalent, then recheck.".into(),
            path: Some(path),
        };
    }
    let managed = data_dir()
        .ok()
        .is_some_and(|d| path.starts_with(d.join("tools")));
    Status {
        state: State::Ready,
        installed: true,
        version: Some(display.clone()),
        meets_min: Some(true),
        update: if managed {
            "Managed by the launcher"
        } else {
            "System managed"
        }
        .into(),
        detail: format!(
            "{}Python {display} at {}",
            if managed { "Launcher-managed " } else { "" },
            path.display()
        ),
        why: String::new(),
        path: Some(path),
    }
}

fn detect_python_packages() -> Status {
    let env = managed_pyenv();
    if let Some(env) = &env {
        let python = env.join("bin").join("python");
        if let Some(versions) = python_import_versions(&python) {
            return Status {
                state: State::Ready,
                installed: true,
                version: Some(versions_line(&versions)),
                meets_min: Some(true),
                update: python_update_note(&versions),
                detail: format!(
                    "Launcher-managed environment {} imports capstone, lz4, zbic and zstandard ({}).",
                    env.display(),
                    versions_line(&versions)
                ),
                why: String::new(),
                path: Some(python),
            };
        }
    }
    // A system or documented Python that already has all four packages is valid too; the launcher reuses it.
    let mut tried = Vec::new();
    for name in ["python3", "python"] {
        if let Some(py) = find_program(name) {
            if tried.contains(&py) {
                continue;
            }
            if let Some(versions) = python_import_versions(&py) {
                return Status {
                    state: State::Ready,
                    installed: true,
                    version: Some(versions_line(&versions)),
                    meets_min: Some(true),
                    update: python_update_note(&versions),
                    detail: format!(
                        "System Python at {} already has all four packages ({}). Install or Repair also creates the launcher-managed environment.",
                        py.display(),
                        versions_line(&versions)
                    ),
                    why: String::new(),
                    path: Some(py),
                };
            }
            tried.push(py);
        }
    }
    let env_label = env
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "{data}/tools/pyenv".into());
    if python_base().is_none() {
        return Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: "The launcher's Python runtime is not prepared yet.".into(),
            why: "Press Install or Decode main module: the launcher prepares Python and these packages automatically, with no manual Python or pip install.".into(),
            path: None,
        };
    }
    let managed_python_exists = env
        .as_ref()
        .map(|p| p.join("bin").join("python").is_file())
        .unwrap_or(false);
    if managed_python_exists {
        Status {
            state: State::Incomplete,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: format!(
                "The launcher-managed environment at {env_label} is incomplete or does not import all four packages."
            ),
            why: "Repair rebuilds the environment in a staging folder, checks the imports, then replaces the old one; a failed repair keeps the working copy.".into(),
            path: env.map(|p| p.join("bin").join("python")),
        }
    } else {
        Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: format!(
                "capstone, lz4, zbic and zstandard are not available in the launcher-managed environment ({env_label}) or the system Python."
            ),
            why: "Install creates the managed environment from Python 3 and installs the four packages (from the package's verified wheels, or PyPI over HTTPS).".into(),
            path: None,
        }
    }
}

/// Check the SHA-256 of every wheel in a bundled wheels folder against its `SHA256SUMS`.
fn verify_bundled_wheels(wheels: &Path) -> Result<usize, String> {
    let sums_path = wheels.join("SHA256SUMS");
    let text = fs::read_to_string(&sums_path).map_err(|e| {
        format!(
            "the bundled wheels in {} have no readable SHA256SUMS ({e}); refusing to install unverified bundled packages",
            wheels.display()
        )
    })?;
    let mut pinned: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let name = name.trim_start_matches('*');
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            pinned.insert(name.to_string(), hash.to_ascii_lowercase());
        }
    }
    let mut verified = 0;
    for entry in fs::read_dir(wheels).map_err(|e| io_err("reading bundled wheels", e))? {
        let entry = entry.map_err(|e| io_err("reading bundled wheels", e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".whl") {
            continue;
        }
        let Some(expected) = pinned.get(&name) else {
            return Err(format!(
                "the bundled wheel {name} is not listed in SHA256SUMS, so it cannot be verified"
            ));
        };
        let got = sha256_file(&entry.path())?;
        if &got != expected {
            return Err(format!(
                "the bundled wheel {name} does not match its pinned SHA-256 (got {got}, expected {expected})"
            ));
        }
        verified += 1;
    }
    Ok(verified)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| io_err(&format!("reading {}", path.display()), e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 1 << 16];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| io_err(&format!("reading {}", path.display()), e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>())
}

fn install_python_packages(
    progress: &mut dyn FnMut(&str, Option<f32>),
    log: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let Some((base, base_display, base_version)) = python_base() else {
        return Err("Python 3 was not found. Install Python 3 first, then retry.".into());
    };
    if !meets(base_version, PYTHON_MIN) {
        return Err(format!(
            "Python {base_display} is older than 3.10. Install a newer Python 3 first."
        ));
    }
    if !venv_ready(&base) {
        return Err(format!(
            "Python {base_display} at {} cannot create virtual environments (venv/ensurepip is missing). Install the python3-venv package, then retry.",
            base.display()
        ));
    }
    let tools = tools_dir()?;
    let stamp = format!("{}-{}", std::process::id(), now_secs());
    let staging = tools.join(format!(".pyenv-staging-{stamp}"));
    let target = tools.join("pyenv");
    let backup = tools.join(format!(".pyenv-old-{stamp}"));
    let _ = fs::remove_dir_all(&staging);
    let _cleanup = CleanupDir(staging.clone());
    progress(
        "Creating the launcher's managed Python environment…",
        Some(0.05),
    );
    log(&format!(
        "python venv: {} -m venv {}",
        base.display(),
        staging.display()
    ));
    let venv = run_program(
        &base,
        &[os("-m"), os("venv"), os_path(&staging)],
        &[("PYTHONNOUSERSITE", "1")],
        None,
        Duration::from_secs(180),
    )?;
    log_output(log, "python venv", &venv);
    if !venv.success {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!(
            "Python could not create the managed environment: {}",
            venv.tail(4)
        ));
    }
    let python = staging.join("bin").join("python");
    if !executable_file(&python) {
        let _ = fs::remove_dir_all(&staging);
        return Err("Python's venv command finished without producing bin/python.".into());
    }
    let pip_args = [os("-m"), os("pip"), os("--version")];
    let mut pip_ok = run_program(&python, &pip_args, &[], None, Duration::from_secs(30))
        .map(|o| o.success)
        .unwrap_or(false);
    if !pip_ok {
        log("pip is missing in the new environment; trying ensurepip");
        let out = run_program(
            &python,
            &[os("-m"), os("ensurepip"), os("--upgrade")],
            &[("PYTHONNOUSERSITE", "1")],
            None,
            Duration::from_secs(120),
        )?;
        log_output(log, "ensurepip", &out);
        pip_ok = run_program(&python, &pip_args, &[], None, Duration::from_secs(30))
            .map(|o| o.success)
            .unwrap_or(false);
    }
    if !pip_ok {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!(
            "The Python environment at {} has no pip or ensurepip. Install the python3-venv package for this Python, then retry.",
            base.display()
        ));
    }

    let pip_env = [
        ("PIP_DISABLE_PIP_VERSION_CHECK", "1"),
        ("PYTHONNOUSERSITE", "1"),
        ("PIP_NO_INPUT", "1"),
    ];
    let packages: Vec<OsString> = PY_PACKAGES.iter().map(|p| os(p)).collect();
    let mut installed_from_wheels = false;
    let mut wheel_count = 0usize;
    if let Some(wheels) = wheels_dir() {
        if wheels.join("SHA256SUMS").is_file() {
            progress("Checking the bundled Python wheels…", Some(0.12));
            let verified = verify_bundled_wheels(&wheels)?;
            wheel_count = verified;
            log(&format!(
                "bundled wheels: {verified} file(s) verified against SHA256SUMS in {}",
                wheels.display()
            ));
            progress(
                "Installing Python packages from the bundled wheels…",
                Some(0.2),
            );
            let mut args = vec![
                os("-m"),
                os("pip"),
                os("install"),
                os("--no-index"),
                os("--find-links"),
                os_path(&wheels),
                os("--only-binary=:all:"),
                os("--no-input"),
                os("--disable-pip-version-check"),
            ];
            args.extend(packages.iter().cloned());
            log(&format!(
                "pip install (bundled wheels): {} -m pip install --no-index --find-links {} --only-binary=:all: {}",
                python.display(),
                wheels.display(),
                PY_PACKAGES.join(" ")
            ));
            let out = run_program(&python, &args, &pip_env, None, Duration::from_secs(600))?;
            log_output(log, "pip install bundled", &out);
            installed_from_wheels = out.success;
            if !installed_from_wheels {
                log("the bundled wheels do not fit this Python (or failed to install); trying the package index over HTTPS");
            }
        } else if bundled_wheel_versions(&wheels).is_empty() {
            // no wheels at all
        } else {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "The bundled wheels in {} have no SHA256SUMS, so they cannot be verified. Reinstall this EmblemWeave package, or remove the wheels folder to install from PyPI over HTTPS.",
                wheels.display()
            ));
        }
    }
    if !installed_from_wheels {
        progress(
            "Installing Python packages from PyPI over HTTPS…",
            Some(0.25),
        );
        let mut args = vec![
            os("-m"),
            os("pip"),
            os("install"),
            os("--no-input"),
            os("--disable-pip-version-check"),
            os("--retries"),
            os("3"),
        ];
        args.extend(packages.iter().cloned());
        log(&format!(
            "pip install (package index): {} -m pip install {}",
            python.display(),
            PY_PACKAGES.join(" ")
        ));
        let out = run_program(&python, &args, &pip_env, None, Duration::from_secs(900))?;
        log_output(log, "pip install index", &out);
        if !out.success {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "pip could not install capstone, lz4, zbic and zstandard: {}",
                out.tail(5)
            ));
        }
    }
    progress("Checking the new Python environment…", Some(0.92));
    let Some(versions) = python_import_versions(&python) else {
        let _ = fs::remove_dir_all(&staging);
        return Err(
            "The Python packages were installed, but the new environment still cannot import capstone, lz4, zbic and zstandard. The existing environment was not replaced."
                .into(),
        );
    };
    log(&format!(
        "staged environment imports: {}",
        versions_line(&versions)
    ));

    // Swap only after the staging environment is verified; keep the old environment until the new one is in place.
    let had_old = target.exists();
    if had_old {
        if backup.exists() {
            let _ = fs::remove_dir_all(&backup);
        }
        fs::rename(&target, &backup).map_err(|e| {
            let _ = fs::remove_dir_all(&staging);
            format!(
                "could not move the existing environment {} out of the way: {e}",
                target.display()
            )
        })?;
    }
    if let Err(e) = fs::rename(&staging, &target) {
        if had_old {
            let _ = fs::rename(&backup, &target);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(format!(
            "could not put the new environment at {}: {e}; the previous environment was kept",
            target.display()
        ));
    }
    if had_old {
        if let Err(e) = fs::remove_dir_all(&backup) {
            log(&format!(
                "the previous environment could not be removed from {}: {e}",
                backup.display()
            ));
        }
    }
    let final_python = target.join("bin").join("python");
    let Some(final_versions) = python_import_versions(&final_python) else {
        return Err(format!(
            "{} was installed but does not import all four packages; run Repair again",
            final_python.display()
        ));
    };
    let source = if installed_from_wheels {
        format!("bundled wheels ({wheel_count} file(s), SHA-256 verified)")
    } else {
        "PyPI over HTTPS (TLS)".to_string()
    };
    record_install(
        "python-packages",
        serde_json::json!({
            "version": versions_line(&final_versions),
            "path": final_python,
            "source": source,
            "installed_at": now_secs(),
        }),
    );
    progress("Python packages installed and verified.", Some(1.0));
    Ok(format!(
        "Python packages ({})",
        versions_line(&final_versions)
    ))
}

// ---------------------------------------------------------------------------
// spirv-val (SPIRV-Tools)
// ---------------------------------------------------------------------------

fn spirv_version_from_output(text: &str) -> Option<(String, (u32, u32, u32))> {
    let lower = text.to_ascii_lowercase();
    let at = lower.find("spirv-tools")?;
    let rest = text[at + "spirv-tools".len()..].trim_start();
    let rest = rest
        .strip_prefix('v')
        .or_else(|| rest.strip_prefix('V'))
        .unwrap_or(rest);
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    let display = if token.is_empty() {
        // "SPIRV-Tools v2026.5" handled above; anything else means an unreadable version line.
        String::new()
    } else {
        token.trim_matches('-').to_string()
    };
    let tuple = parse_version_tuple(&display)?;
    Some((display, tuple))
}

fn run_spirv_version(
    bin: &Path,
    lib_dir: Option<&Path>,
) -> Result<(String, (u32, u32, u32)), String> {
    let lib_path = lib_dir.map(|l| l.display().to_string());
    let envs: Vec<(&str, &str)> = match lib_path.as_deref() {
        Some(lib) => vec![("LD_LIBRARY_PATH", lib)],
        None => Vec::new(),
    };
    let out = run_program(
        bin,
        &[os("--version")],
        &envs,
        None,
        Duration::from_secs(15),
    )?;
    let text = out.all();
    if !out.success {
        return Err(format!(
            "{} --version failed: {}",
            bin.display(),
            out.tail(3)
        ));
    }
    if !text.to_ascii_lowercase().contains("spirv-tools") {
        return Err(format!(
            "{} did not identify itself as SPIRV-Tools: {}",
            bin.display(),
            out.tail(2)
        ));
    }
    spirv_version_from_output(&text).ok_or_else(|| {
        format!(
            "{} printed an unrecognized version line: {}",
            bin.display(),
            out.tail(2)
        )
    })
}

fn spirv_override_candidates() -> Vec<(&'static str, PathBuf, bool)> {
    // (label, path, configured explicitly)
    let mut out = Vec::new();
    for (var, label) in [
        ("SPIRV_VAL", "SPIRV_VAL"),
        ("NXRT_SPIRV_VAL", "NXRT_SPIRV_VAL"),
    ] {
        if let Ok(value) = std::env::var(var) {
            let value = value.trim();
            if !value.is_empty() {
                out.push((label, PathBuf::from(value), true));
            }
        }
    }
    out
}

fn detect_spirv(online: bool) -> Status {
    // A broken SPIRV_VAL/NXRT_SPIRV_VAL is reported, but it never hides a working launcher-managed or PATH
    // validator: otherwise Install All Required could reinstall the managed copy and the row would stay broken
    // because the bad override is still the first thing the check sees.
    let mut failures: Vec<String> = Vec::new();
    let mut ignored_overrides: Vec<String> = Vec::new();
    let mut broken_path: Option<PathBuf> = None;
    let mut configured: Vec<(&'static str, PathBuf)> = Vec::new();
    for (label, path, _) in spirv_override_candidates() {
        let problem = if !executable_file(&path) {
            Some("it is not an executable file".to_string())
        } else if let Err(e) = run_spirv_version(&path, None) {
            Some(e)
        } else {
            None
        };
        if let Some(problem) = problem {
            let note = format!(
                "{label} is set to {}, but it is not a working spirv-val executable ({problem})",
                path.display()
            );
            ignored_overrides.push(note.clone());
            failures.push(note);
            if broken_path.is_none() {
                broken_path = Some(path);
            }
            continue;
        }
        configured.push((label, path));
    }
    let ignored_note = if ignored_overrides.is_empty() {
        String::new()
    } else {
        format!(
            "; ignored broken override: {}",
            ignored_overrides.join("; ")
        )
    };
    let managed = managed_spirv_bin();
    let mut candidates: Vec<(&'static str, PathBuf, Option<PathBuf>)> = Vec::new();
    for (label, path) in configured {
        candidates.push((label, path, None));
    }
    if let Some(bin) = managed.as_ref() {
        if bin.is_file() {
            candidates.push((
                "launcher-managed",
                bin.clone(),
                managed_spirv_dir().map(|d| d.join("lib")),
            ));
        }
    }
    if let Ok(sdk) = std::env::var("VULKAN_SDK") {
        let sdk = sdk.trim();
        if !sdk.is_empty() {
            let p = PathBuf::from(sdk).join("bin").join("spirv-val");
            if executable_file(&p) {
                candidates.push(("VULKAN_SDK", p, None));
            }
        }
    }
    if let Some(p) = find_program("spirv-val") {
        if !candidates.iter().any(|(_, existing, _)| *existing == p) {
            candidates.push(("PATH", p, None));
        }
    }
    if candidates.is_empty() {
        if !ignored_overrides.is_empty() {
            return Status {
                state: State::Incomplete,
                installed: false,
                version: None,
                meets_min: Some(false),
                update: "—".into(),
                detail: format!("{}.", ignored_overrides.join("; ")),
                why: "Fix or clear the broken override, or install the launcher-managed spirv-val under {data}/tools/spirv-tools; Install All Required does not rely on a broken override.".into(),
                path: broken_path,
            };
        }
        let managed_label = managed
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "{data}/tools/spirv-tools/bin/spirv-val".into());
        return Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: format!(
                "spirv-val was not found (checked SPIRV_VAL, NXRT_SPIRV_VAL, VULKAN_SDK, PATH and the managed copy at {managed_label})."
            ),
            why: "Install downloads the official Arch Linux spirv-tools package for this user and verifies its package signature; no root password is needed.".into(),
            path: None,
        };
    }
    let mut outdated: Option<Status> = None;
    for (label, path, lib) in &candidates {
        match run_spirv_version(path, lib.as_deref()) {
            Ok((display, tuple)) => {
                if !meets(tuple, SPIRV_MIN) {
                    if outdated.is_none() {
                        outdated = Some(Status {
                            state: State::Outdated,
                            installed: true,
                            version: Some(display.clone()),
                            meets_min: Some(false),
                            update: "Update available".into(),
                            detail: format!(
                                "spirv-val {display} ({label}, {}) is older than {SPIRV_MIN_LABEL}.{ignored_note}",
                                path.display()
                            ),
                            why: "Update installs a current, signed spirv-tools package for this user under {data}/tools/spirv-tools.".into(),
                            path: Some(path.clone()),
                        });
                    }
                    continue;
                }
                let update = spirv_update_note(*label, online, &mut |msg| log_line(msg));
                let why = if ignored_overrides.is_empty() {
                    String::new()
                } else {
                    format!(
                        "The broken override was ignored for this check; fix or clear it, or keep relying on the working spirv-val at {}.",
                        path.display()
                    )
                };
                return Status {
                    state: State::Ready,
                    installed: true,
                    version: Some(display.clone()),
                    meets_min: Some(true),
                    update,
                    detail: format!(
                        "spirv-val {display} ({label}) at {}{ignored_note}",
                        path.display()
                    ),
                    why,
                    path: Some(path.clone()),
                };
            }
            Err(e) => failures.push(format!("{label}: {e}")),
        }
    }
    if let Some(status) = outdated {
        return status;
    }
    let first_path = candidates
        .first()
        .map(|(_, p, _)| p.clone())
        .or(broken_path);
    let detail = if failures.is_empty() {
        "spirv-val was found but could not be checked.".to_string()
    } else {
        format!(
            "spirv-val was found but could not run: {}",
            failures.join("; ")
        )
    };
    Status {
        state: State::Incomplete,
        installed: false,
        version: None,
        meets_min: Some(false),
        update: "—".into(),
        detail,
        why: "Repair installs a working, signed spirv-tools package for this user under {data}/tools/spirv-tools; the existing files stay untouched if it fails.".into(),
        path: first_path,
    }
}

/// `update` text for a working spirv-val. The Arch package version is only comparable with the Arch package
/// database/API version, so other installations honestly say "not checked" instead of guessing.
fn spirv_update_note(label: &str, online: bool, log: &mut dyn FnMut(&str)) -> String {
    let arch_installed = installed_spirv_arch_version();
    if arch_installed.is_none() && label != "launcher-managed" {
        return if label == "PATH" || label == "VULKAN_SDK" {
            "Managed by the system or SDK".into()
        } else {
            "Up to date".into()
        };
    }
    if !online {
        return "Up to date".into();
    }
    match arch_latest_spirv_pkg(log) {
        Ok(pkg) => match arch_installed {
            Some(installed) if installed == pkg.version => "Up to date".into(),
            Some(installed) => format!("Update available: {} (installed {installed})", pkg.version),
            None => "Up to date".into(),
        },
        Err(e) => {
            log(&format!("update check for spirv-tools failed: {e}"));
            "Update check unavailable".into()
        }
    }
}

fn installed_spirv_arch_version() -> Option<String> {
    if let Some(v) = installed_record("spirv-tools").and_then(|r| {
        r.get("arch_version")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    }) {
        return Some(v);
    }
    let pacman = find_program("pacman")?;
    let out = run_program(
        &pacman,
        &[os("-Q"), os("spirv-tools")],
        &[],
        None,
        Duration::from_secs(10),
    )
    .ok()?;
    if !out.success {
        return None;
    }
    let line = out.stdout.lines().next()?.trim();
    let mut parts = line.split_whitespace();
    let _name = parts.next()?;
    parts.next().map(str::to_string)
}

#[derive(Debug, Clone)]
struct ArchPkg {
    version: String,
    filename: String,
    url: String,
    sig_url: String,
    compressed_size: Option<u64>,
}

fn parse_arch_pkg(body: &str) -> Result<ArchPkg, String> {
    let v: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| format!("the Arch package API answered with something unexpected: {e}"))?;
    let pkgver = v
        .get("pkgver")
        .and_then(|x| x.as_str())
        .ok_or("the Arch package API answer has no pkgver")?;
    let pkgrel = v
        .get("pkgrel")
        .and_then(|x| x.as_str())
        .ok_or("the Arch package API answer has no pkgrel")?;
    let repo = v.get("repo").and_then(|x| x.as_str()).unwrap_or("extra");
    let filename = v
        .get("filename")
        .and_then(|x| x.as_str())
        .ok_or("the Arch package API answer has no filename")?;
    if filename.contains('/')
        || filename.contains("..")
        || filename.contains('\\')
        || !filename.ends_with(".pkg.tar.zst")
    {
        return Err(format!(
            "unexpected package file name from the Arch API: {filename}"
        ));
    }
    if !repo
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "unexpected repository name from the Arch API: {repo}"
        ));
    }
    let epoch = v.get("epoch").and_then(|x| x.as_u64()).unwrap_or(0);
    let version = if epoch > 0 {
        format!("{epoch}:{pkgver}-{pkgrel}")
    } else {
        format!("{pkgver}-{pkgrel}")
    };
    let url = format!("{ARCH_MIRROR}/{repo}/os/x86_64/{filename}");
    Ok(ArchPkg {
        sig_url: format!("{url}.sig"),
        url,
        version,
        filename: filename.to_string(),
        compressed_size: v.get("compressed_size").and_then(|x| x.as_u64()),
    })
}

fn fetch_text(url: &str, timeout: u64) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err("the request address is not an HTTPS URL".into());
    }
    if find_program("curl").is_none() {
        return Err(CURL_MISSING.into());
    }
    let max = timeout.to_string();
    let out = run_program(
        Path::new("curl"),
        &[
            os("-fsSL"),
            os("--proto"),
            os("=https"),
            os("--proto-redir"),
            os("=https"),
            os("--max-time"),
            os(max.as_str()),
            os("-A"),
            os(USER_AGENT),
            os(url),
        ],
        &[],
        None,
        Duration::from_secs(timeout + 8),
    )?;
    if !out.success {
        return Err(format!("download failed: {}", out.tail(2)));
    }
    Ok(out.stdout)
}

fn arch_latest_spirv_pkg(_log: &mut dyn FnMut(&str)) -> Result<ArchPkg, String> {
    let body = fetch_text(ARCH_API, 20)?;
    parse_arch_pkg(&body)
}

static ARCH_LATEST: OnceLock<Mutex<Option<Result<ArchPkg, String>>>> = OnceLock::new();

fn arch_latest_cached(log: &mut dyn FnMut(&str)) -> Result<ArchPkg, String> {
    let slot = ARCH_LATEST.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = guard.as_ref() {
        return cached.clone();
    }
    let fresh = arch_latest_spirv_pkg(log);
    *guard = Some(fresh.clone());
    fresh
}

fn download_with_progress(
    url: &str,
    dest: &Path,
    expected: Option<u64>,
    label: &str,
    progress: &mut dyn FnMut(f32, String),
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(format!("{label}: the download address is not an HTTPS URL"));
    }
    if find_program("curl").is_none() {
        return Err(format!("{label}: {CURL_MISSING}"));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| io_err("creating the download folder", e))?;
    }
    let part = dest.with_file_name(format!(
        "{}.part",
        dest.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "download".into())
    ));
    let _ = fs::remove_file(&part);
    log(&format!("download: {label} from {url}"));
    progress(0.0, format!("Downloading {label}…"));
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsSL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--retry",
        "3",
        "--retry-delay",
        "2",
        "--connect-timeout",
        "20",
        "--max-time",
        "900",
        "--max-filesize",
        "268435456",
        "-A",
        USER_AGENT,
    ])
    .arg("-o")
    .arg(&part)
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not run curl: {e}"))?;
    let err_reader = child.stderr.take().map(drain_pipe);
    let started = Instant::now();
    let mut last_fraction = -1.0f32;
    let mut last_line = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() > Duration::from_secs(960) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&part);
                    if let Some(h) = err_reader {
                        let _ = h.join();
                    }
                    return Err(format!(
                        "{label}: the download took longer than 15 minutes and was stopped"
                    ));
                }
                if let Some(total) = expected.filter(|t| *t > 0) {
                    if let Ok(meta) = fs::metadata(&part) {
                        let fraction = (meta.len() as f32 / total as f32).clamp(0.0, 1.0);
                        if fraction - last_fraction >= 0.01
                            || last_line.elapsed() > Duration::from_millis(500)
                        {
                            last_fraction = fraction;
                            last_line = Instant::now();
                            progress(
                                fraction,
                                format!(
                                    "Downloading {label}… {:.1} of {:.1} MB",
                                    meta.len() as f64 / 1e6,
                                    total as f64 / 1e6
                                ),
                            );
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&part);
                if let Some(h) = err_reader {
                    let _ = h.join();
                }
                return Err(format!("could not wait for curl: {e}"));
            }
        }
    };
    let stderr = err_reader
        .and_then(|h| h.join().ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    if !status.success() {
        let _ = fs::remove_file(&part);
        let detail = stderr.trim();
        return Err(format!(
            "{label}: the download failed{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        ));
    }
    let size = fs::metadata(&part)
        .map_err(|e| io_err(&format!("reading {}", part.display()), e))?
        .len();
    if let Some(total) = expected {
        if size != total {
            let _ = fs::remove_file(&part);
            return Err(format!(
                "{label}: the download is incomplete ({size} of {total} bytes arrived); nothing was installed"
            ));
        }
    }
    if size == 0 {
        let _ = fs::remove_file(&part);
        return Err(format!("{label}: the download produced an empty file"));
    }
    fs::rename(&part, dest).map_err(|e| io_err(&format!("saving {}", dest.display()), e))?;
    progress(1.0, format!("Downloaded {label}"));
    log(&format!(
        "download: {label} saved to {} ({size} bytes)",
        dest.display()
    ));
    Ok(())
}

fn verify_arch_signature(
    signature: &Path,
    package: &Path,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let Some(key) = find_program("pacman-key") else {
        return Err(
            "pacman-key is not available, so the Arch package signature cannot be verified; refusing to install an unverified package"
                .into(),
        );
    };
    let out = run_program(
        &key,
        &[os("--verify"), os_path(signature), os_path(package)],
        &[("LC_ALL", "C"), ("LANG", "C")],
        None,
        Duration::from_secs(30),
    )?;
    log_output(log, "pacman-key --verify", &out);
    let text = out.all();
    if !out.success || !text.contains("Good signature") || text.contains("BAD signature") {
        let detail = text
            .lines()
            .map(str::trim)
            .filter(|l| {
                l.contains("gpg:")
                    || l.to_ascii_lowercase().contains("signature")
                    || l.contains("error")
            })
            .collect::<Vec<_>>()
            .join(" ");
        return Err(if detail.is_empty() {
            "the package signature did not verify; nothing was installed".into()
        } else {
            format!("the package signature did not verify ({detail}); nothing was installed")
        });
    }
    Ok(())
}

/// Extract an Arch `.pkg.tar.zst` into `dest`, allowing only relative paths and relative symlinks inside `dest`.
fn extract_package(archive: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| io_err("creating the extraction folder", e))?;
    let file = fs::File::open(archive)
        .map_err(|e| io_err(&format!("opening {}", archive.display()), e))?;
    let decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|e| format!("reading {}: {e}", archive.display()))?;
    let mut tar = tar::Archive::new(decoder);
    let entries = tar
        .entries()
        .map_err(|e| format!("listing the package: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("reading the package: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("reading a package path: {e}"))?
            .into_owned();
        if path.is_absolute()
            || path.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err("the package contains an unsafe path; refusing to extract it".into());
        }
        let out = dest.join(&path);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(&out).map_err(|e| io_err("extracting the package", e))?;
        } else if kind.is_file() {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| io_err("extracting the package", e))?;
            }
            let mut target =
                fs::File::create(&out).map_err(|e| io_err("extracting the package", e))?;
            std::io::copy(&mut entry, &mut target)
                .map_err(|e| io_err("extracting the package", e))?;
            if let Some(mode) = entry.header().mode().ok() {
                let _ = fs::set_permissions(&out, fs::Permissions::from_mode(mode & 0o777));
            }
        } else if kind.is_symlink() {
            let Some(link) = entry
                .link_name()
                .map_err(|e| format!("reading a package link: {e}"))?
            else {
                continue;
            };
            if link.is_absolute()
                || link.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                return Err(
                    "the package contains a link that leaves its tree; refusing to extract it"
                        .into(),
                );
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| io_err("extracting the package", e))?;
            }
            let _ = fs::remove_file(&out);
            std::os::unix::fs::symlink(&link, &out)
                .map_err(|e| format!("extracting the package link {}: {e}", out.display()))?;
        }
    }
    Ok(())
}

fn install_spirv_tools(
    progress: &mut dyn FnMut(&str, Option<f32>),
    log: &mut dyn FnMut(&str),
) -> Result<String, String> {
    if find_program("pacman-key").is_none() {
        return Err(
            "the user-local spirv-tools download uses the signed Arch Linux package and needs pacman-key to verify it; on this distribution use the system package instead".into(),
        );
    }
    let tools = tools_dir()?;
    let work = cache_dir()?.join(format!("spirv-tools-{}-{}", std::process::id(), now_secs()));
    fs::create_dir_all(&work).map_err(|e| io_err("creating the download cache folder", e))?;
    let result = (|| -> Result<String, String> {
        progress("Looking up the current spirv-tools package…", Some(0.03));
        let pkg = arch_latest_cached(log)?;
        log(&format!(
            "spirv-tools: Arch package {} ({} bytes)",
            pkg.filename,
            pkg.compressed_size.unwrap_or(0)
        ));
        let archive = work.join(&pkg.filename);
        download_with_progress(
            &pkg.url,
            &archive,
            pkg.compressed_size,
            "the spirv-tools package",
            &mut |fraction, line| progress(&line, Some(0.05 + 0.55 * fraction)),
            log,
        )?;
        let signature = work.join(format!("{}.sig", pkg.filename));
        download_with_progress(
            &pkg.sig_url,
            &signature,
            None,
            "the spirv-tools package signature",
            &mut |_, _| {},
            log,
        )?;
        progress("Verifying the Arch Linux package signature…", Some(0.65));
        verify_arch_signature(&signature, &archive, log)?;
        progress("Extracting spirv-val and its library…", Some(0.72));
        let tree = work.join("tree");
        extract_package(&archive, &tree)?;
        let tree_canonical =
            fs::canonicalize(&tree).map_err(|e| io_err("reading the extracted package", e))?;
        let bin_src = tree.join("usr/bin/spirv-val");
        if !bin_src.is_file() {
            return Err("the package does not contain usr/bin/spirv-val".into());
        }
        let stamp = format!("{}-{}", std::process::id(), now_secs());
        let staging = tools.join(format!(".spirv-tools-staging-{stamp}"));
        let target = tools.join("spirv-tools");
        let backup = tools.join(format!(".spirv-tools-old-{stamp}"));
        let _ = fs::remove_dir_all(&staging);
        let _cleanup = CleanupDir(staging.clone());
        fs::create_dir_all(staging.join("bin"))
            .map_err(|e| io_err("creating the staging folder", e))?;
        fs::create_dir_all(staging.join("lib"))
            .map_err(|e| io_err("creating the staging folder", e))?;
        fs::copy(&bin_src, staging.join("bin").join("spirv-val"))
            .map_err(|e| io_err("copying spirv-val into staging", e))?;
        fs::set_permissions(
            staging.join("bin").join("spirv-val"),
            fs::Permissions::from_mode(0o755),
        )
        .map_err(|e| io_err("marking spirv-val executable", e))?;
        let lib_dir = tree.join("usr/lib");
        let mut copied_libs = 0usize;
        if let Ok(entries) = fs::read_dir(&lib_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with("libSPIRV-Tools") || !name.contains(".so") {
                    continue;
                }
                // Resolve links inside the extracted tree so the managed folder holds plain files.
                let Ok(resolved) = fs::canonicalize(entry.path()) else {
                    continue;
                };
                if !resolved.starts_with(&tree_canonical) || !resolved.is_file() {
                    continue;
                }
                fs::copy(&resolved, staging.join("lib").join(&name))
                    .map_err(|e| io_err("copying the SPIRV-Tools library into staging", e))?;
                copied_libs += 1;
            }
        }
        if copied_libs == 0 {
            return Err("the package does not contain a libSPIRV-Tools shared library".into());
        }
        progress("Checking the staged validator…", Some(0.85));
        let staged_bin = staging.join("bin").join("spirv-val");
        let (staged_version, staged_tuple) =
            run_spirv_version(&staged_bin, Some(&staging.join("lib"))).map_err(|e| {
                format!("the staged spirv-val did not run on this system ({e}); the existing installation was kept")
            })?;
        log(&format!("staged spirv-val version: {staged_version}"));
        if !meets(staged_tuple, SPIRV_MIN) {
            return Err(format!(
                "the downloaded spirv-val {staged_version} is older than {SPIRV_MIN_LABEL}; the package mirror may be out of date. The existing installation was kept."
            ));
        }

        let had_old = target.exists();
        if had_old {
            if backup.exists() {
                let _ = fs::remove_dir_all(&backup);
            }
            fs::rename(&target, &backup).map_err(|e| {
                let _ = fs::remove_dir_all(&staging);
                format!(
                    "could not move the existing spirv-tools folder {} out of the way: {e}",
                    target.display()
                )
            })?;
        }
        if let Err(e) = fs::rename(&staging, &target) {
            if had_old {
                let _ = fs::rename(&backup, &target);
            }
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "could not put spirv-tools at {}: {e}; the existing installation was kept",
                target.display()
            ));
        }
        let final_bin = target.join("bin").join("spirv-val");
        let verified =
            run_spirv_version(&final_bin, Some(&target.join("lib"))).and_then(|(v, t)| {
                if meets(t, SPIRV_MIN) {
                    Ok(v)
                } else {
                    Err(format!(
                        "the installed spirv-val {v} is older than {SPIRV_MIN_LABEL}"
                    ))
                }
            });
        let final_version = match verified {
            Ok(v) => v,
            Err(e) => {
                // The new copy did not verify after the swap: put the previous install back.
                let _ = fs::remove_dir_all(&target);
                if had_old {
                    let _ = fs::rename(&backup, &target);
                }
                return Err(format!("{e}; the existing installation was kept"));
            }
        };
        if had_old {
            if let Err(e) = fs::remove_dir_all(&backup) {
                log(&format!(
                    "the previous spirv-tools folder could not be removed from {}: {e}",
                    backup.display()
                ));
            }
        }
        record_install(
            "spirv-tools",
            serde_json::json!({
                "version": final_version,
                "arch_version": pkg.version,
                "path": final_bin,
                "source": pkg.url,
                "integrity": "Arch package signature verified with pacman-key; download SHA-256 archived in log",
                "installed_at": now_secs(),
            }),
        );
        progress("spirv-val installed and verified.", Some(1.0));
        Ok(format!("spirv-val {final_version}"))
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

// ---------------------------------------------------------------------------
// Vulkan: loader, driver, optional validation layer
// ---------------------------------------------------------------------------

fn find_library(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("LD_LIBRARY_PATH") {
        dirs.extend(std::env::split_paths(&v));
    }
    for extra in [
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib64",
        "/usr/lib",
        "/lib/x86_64-linux-gnu",
        "/lib64",
        "/lib",
    ] {
        dirs.push(PathBuf::from(extra));
    }
    for dir in dirs {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn detect_vulkan_loader() -> Status {
    match find_library("libvulkan.so.1") {
        Some(path) => Status {
            state: State::Ready,
            installed: true,
            version: None,
            meets_min: Some(true),
            update: "System managed".into(),
            detail: format!("libvulkan.so.1 at {}", path.display()),
            why: String::new(),
            path: Some(path),
        },
        None => Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: "libvulkan.so.1 was not found in the standard library folders.".into(),
            why: "Install the Vulkan loader package for your distribution (for example vulkan-icd-loader on Arch, libvulkan1 on Debian/Ubuntu).".into(),
            path: None,
        },
    }
}

const VULKAN_ICD_SYSTEM_DIRS: [&str; 2] = ["/usr/local/etc/vulkan/icd.d", "/etc/vulkan/icd.d"];

#[derive(Debug, Clone, PartialEq, Eq)]
struct IcdInfo {
    file: String,
    path: PathBuf,
    api_version: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct IcdScan {
    manifests: Vec<IcdInfo>,
    ignored: Vec<String>,
    searched: Vec<PathBuf>,
    override_var: Option<&'static str>,
}

fn env_nonempty(env: &dyn Fn(&str) -> Option<OsString>, key: &str) -> Option<OsString> {
    env(key).filter(|v| !v.is_empty())
}

fn push_icd_path(out: &mut Vec<PathBuf>, path: PathBuf) {
    if !out.contains(&path) {
        out.push(path);
    }
}

fn icd_env_dirs(
    env: &dyn Fn(&str) -> Option<OsString>,
    key: &str,
    fallback: &str,
    suffix: &str,
    out: &mut Vec<PathBuf>,
) {
    let raw = env_nonempty(env, key).unwrap_or_else(|| OsString::from(fallback));
    for base in std::env::split_paths(&raw).filter(|p| !p.as_os_str().is_empty()) {
        push_icd_path(out, base.join(suffix));
    }
}

// The loader's driver manifest search order on Linux: user configuration, configuration
// directories, installations outside the distribution, user data, then data directories.
fn icd_default_dirs(env: &dyn Fn(&str) -> Option<OsString>, system_dirs: &[&str]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let config_home = env_nonempty(env, "XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env_nonempty(env, "HOME").map(|h| PathBuf::from(h).join(".config")));
    if let Some(home) = config_home {
        push_icd_path(&mut dirs, home.join("vulkan/icd.d"));
    }
    icd_env_dirs(
        env,
        "XDG_CONFIG_DIRS",
        "/etc/xdg",
        "vulkan/icd.d",
        &mut dirs,
    );
    for dir in system_dirs {
        push_icd_path(&mut dirs, PathBuf::from(dir));
    }
    let data_home = env_nonempty(env, "XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env_nonempty(env, "HOME").map(|h| PathBuf::from(h).join(".local/share")));
    if let Some(home) = data_home {
        push_icd_path(&mut dirs, home.join("vulkan/icd.d"));
    }
    icd_env_dirs(
        env,
        "XDG_DATA_DIRS",
        "/usr/local/share:/usr/share",
        "vulkan/icd.d",
        &mut dirs,
    );
    dirs
}

fn icd_manifests_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e == "json")
        })
        .collect();
    files.sort();
    files
}

fn icd_library_path(manifest: &Path, library_path: &str) -> Option<PathBuf> {
    let raw = Path::new(library_path);
    if raw.is_absolute() {
        return raw.is_file().then(|| raw.to_path_buf());
    }
    if library_path.contains('/') {
        let relative = manifest
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(raw);
        return relative.is_file().then_some(relative);
    }
    // Mesa and NVIDIA manifests commonly name the library without a directory; the loader
    // passes that name to dlopen, which uses the runtime library search path. A library next
    // to the manifest is also accepted for self-contained user installs.
    let beside = manifest
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(raw);
    if beside.is_file() {
        return Some(beside);
    }
    find_library(library_path)
}

fn load_icd_manifest(path: &Path) -> Result<IcdInfo, String> {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let text =
        fs::read_to_string(path).map_err(|e| format!("{file}: cannot read manifest ({e})"))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{file}: invalid JSON ({e})"))?;
    let icd = value.get("ICD");
    let library_path = icd
        .and_then(|i| i.get("library_path"))
        .and_then(|p| p.as_str())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| format!("{file}: missing ICD.library_path"))?;
    if icd_library_path(path, library_path).is_none() {
        return Err(format!(
            "{file}: library_path {library_path} does not exist"
        ));
    }
    let api_version = icd
        .and_then(|i| i.get("api_version"))
        .or_else(|| value.get("api_version"))
        .and_then(|a| a.as_str())
        .map(str::to_string);
    Ok(IcdInfo {
        file,
        path: path.to_path_buf(),
        api_version,
    })
}

fn add_icd_entry(path: &Path, candidates: &mut Vec<PathBuf>, ignored: &mut Vec<String>) {
    if path.is_file() {
        candidates.push(path.to_path_buf());
    } else if path.is_dir() {
        candidates.extend(icd_manifests_in_dir(path));
    } else {
        ignored.push(format!("{}: not found", path.display()));
    }
}

fn vulkan_icd_scan_with(env: &dyn Fn(&str) -> Option<OsString>, system_dirs: &[&str]) -> IcdScan {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut ignored: Vec<String> = Vec::new();
    let mut searched: Vec<PathBuf> = Vec::new();
    // VK_DRIVER_FILES replaces the default driver search. VK_ICD_FILENAMES is the older
    // spelling and is ignored when VK_DRIVER_FILES is present. With either set, the loader
    // also ignores VK_ADD_DRIVER_FILES.
    let override_pair = env("VK_DRIVER_FILES")
        .map(|raw| ("VK_DRIVER_FILES", raw))
        .or_else(|| env("VK_ICD_FILENAMES").map(|raw| ("VK_ICD_FILENAMES", raw)));
    let override_var = override_pair.as_ref().map(|(name, _)| *name);
    if let Some((_, raw)) = override_pair {
        for entry in std::env::split_paths(&raw).filter(|p| !p.as_os_str().is_empty()) {
            push_icd_path(&mut searched, entry.clone());
            add_icd_entry(&entry, &mut candidates, &mut ignored);
        }
    } else {
        if let Some(raw) = env_nonempty(env, "VK_ADD_DRIVER_FILES") {
            for entry in std::env::split_paths(&raw).filter(|p| !p.as_os_str().is_empty()) {
                push_icd_path(&mut searched, entry.clone());
                add_icd_entry(&entry, &mut candidates, &mut ignored);
            }
        }
        for dir in icd_default_dirs(env, system_dirs) {
            push_icd_path(&mut searched, dir.clone());
            candidates.extend(icd_manifests_in_dir(&dir));
        }
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut manifests = Vec::new();
    for path in candidates {
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            continue;
        }
        match load_icd_manifest(&path) {
            Ok(info) => manifests.push(info),
            Err(issue) => ignored.push(issue),
        }
    }
    IcdScan {
        manifests,
        ignored,
        searched,
        override_var,
    }
}

fn vulkan_icds() -> IcdScan {
    vulkan_icd_scan_with(&|key| std::env::var_os(key), &VULKAN_ICD_SYSTEM_DIRS)
}

fn detect_vulkan_driver_scan(scan: IcdScan) -> Status {
    let searched = scan
        .searched
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let searched_note = if searched.is_empty() {
        "the Vulkan loader search paths".to_string()
    } else {
        searched
    };
    let ignored_note = if scan.ignored.is_empty() {
        String::new()
    } else {
        format!(" Ignored: {}.", scan.ignored.join("; "))
    };
    if scan.manifests.is_empty() {
        if !scan.ignored.is_empty() {
            return Status {
                state: State::Incomplete,
                installed: false,
                version: None,
                meets_min: Some(false),
                update: "System managed".into(),
                detail: format!(
                    "No usable Vulkan driver manifest was found.{} Searched: {searched_note}.",
                    ignored_note
                ),
                why: "Fix or remove the unusable manifest, check VK_DRIVER_FILES, VK_ICD_FILENAMES and VK_ADD_DRIVER_FILES, or reinstall your GPU's Vulkan driver. EmblemWeave does not install or replace graphics drivers.".into(),
                path: None,
            };
        }
        if let Some(var) = scan.override_var.filter(|_| scan.searched.is_empty()) {
            return Status {
                state: State::Incomplete,
                installed: false,
                version: None,
                meets_min: Some(false),
                update: "System managed".into(),
                detail: format!(
                    "{var} is set to an empty list, so the Vulkan loader will not search for any driver manifests."
                ),
                why: format!(
                    "Unset {var} or set it to a Vulkan driver manifest file or directory, then recheck."
                ),
                path: None,
            };
        }
        return Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "System managed".into(),
            detail: format!("No Vulkan driver manifest was found. Searched: {searched_note}."),
            why: "Install your GPU's Vulkan driver (Mesa RADV via vulkan-radeon, Intel ANV via vulkan-intel, or the NVIDIA driver) with your distribution's tools. EmblemWeave does not install or replace graphics drivers.".into(),
            path: None,
        };
    }
    let mut names = Vec::new();
    let mut best: Option<(String, (u32, u32, u32))> = None;
    let mut best_path: Option<PathBuf> = None;
    let mut best_ties = 0usize;
    for icd in &scan.manifests {
        let version = icd.api_version.as_deref().and_then(parse_version_tuple);
        names.push(match &icd.api_version {
            Some(api) => format!("{} (Vulkan {api})", icd.file),
            None => icd.file.clone(),
        });
        if let Some(v) = version {
            match best.as_ref().map(|(_, known)| *known) {
                Some(known) if v > known => {
                    best = Some((icd.api_version.clone().unwrap_or_default(), v));
                    best_path = Some(icd.path.clone());
                    best_ties = 1;
                }
                Some(known) if v == known => best_ties += 1,
                None => {
                    best = Some((icd.api_version.clone().unwrap_or_default(), v));
                    best_path = Some(icd.path.clone());
                    best_ties = 1;
                }
                _ => {}
            }
        }
    }
    // A path is only attached when one manifest has the highest version; otherwise
    // the status is about the set of manifests, not an active driver.
    let selected_path = if best_ties == 1 { best_path } else { None };
    let detail = format!("Driver manifests: {}{}", names.join(", "), ignored_note);
    match best {
        Some((display, version)) if version >= (1, 3, 0) => Status {
            state: State::Ready,
            installed: true,
            version: Some(display),
            meets_min: Some(true),
            update: "System managed".into(),
            detail,
            why: String::new(),
            path: selected_path,
        },
        Some((display, _)) => Status {
            state: State::Outdated,
            installed: true,
            version: Some(display.clone()),
            meets_min: Some(false),
            update: "Driver update required".into(),
            detail: format!("{detail}. The driver reports Vulkan {display}, older than 1.3."),
            why: "Update your GPU driver with your distribution's package manager. EmblemWeave does not replace graphics drivers.".into(),
            path: selected_path,
        },
        None => Status {
            state: State::Incomplete,
            installed: true,
            version: None,
            meets_min: Some(false),
            update: "System managed".into(),
            detail: format!("{detail}, but none reports a readable api_version."),
            why: "Update your GPU driver so it reports Vulkan 1.3 or newer.".into(),
            path: None,
        },
    }
}

fn detect_vulkan_driver() -> Status {
    detect_vulkan_driver_scan(vulkan_icds())
}

fn layer_manifests() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![
        PathBuf::from("/usr/share/vulkan/explicit_layer.d"),
        PathBuf::from("/etc/vulkan/explicit_layer.d"),
    ];
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.insert(0, PathBuf::from(data).join("vulkan/explicit_layer.d"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.insert(
            0,
            PathBuf::from(home).join(".local/share/vulkan/explicit_layer.d"),
        );
    }
    if let Some(extra) = std::env::var_os("VK_LAYER_PATH") {
        for p in std::env::split_paths(&extra) {
            dirs.insert(0, p);
        }
    }
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            if text.contains("VK_LAYER_KHRONOS_validation")
                || entry
                    .file_name()
                    .to_string_lossy()
                    .contains("VK_LAYER_KHRONOS_validation")
            {
                out.push(path);
            }
        }
    }
    out
}

fn detect_vulkan_layer() -> Status {
    let manifests = layer_manifests();
    if let Some(path) = manifests.first() {
        return Status {
            state: State::Ready,
            installed: true,
            version: Some("installed".into()),
            meets_min: Some(true),
            update: "Up to date".into(),
            detail: format!("VK_LAYER_KHRONOS_validation manifest at {}", path.display()),
            why: String::new(),
            path: Some(path.clone()),
        };
    }
    Status {
        state: State::Missing,
        installed: false,
        version: None,
        meets_min: None,
        update: "—".into(),
        detail: "The Vulkan validation layer VK_LAYER_KHRONOS_validation is not installed.".into(),
        why: "Optional: Install downloads the matching distribution package for this user into ~/.local/share/vulkan/explicit_layer.d and verifies its package signature.".into(),
        path: None,
    }
}

// ---------------------------------------------------------------------------
// Toolchain (conditional: only for source rebuilds)
// ---------------------------------------------------------------------------

fn tool_version(programs: &[&str], version_args: &[&str], min: Option<(u32, u32, u32)>) -> Status {
    let mut paths = Vec::new();
    for name in programs {
        match find_program(name) {
            Some(p) => paths.push((name, p)),
            None => {
                return Status {
                    state: State::Missing,
                    installed: false,
                    version: None,
                    meets_min: min.map(|_| false),
                    update: "—".into(),
                    detail: format!("{} was not found on PATH or in the standard system folders.", programs.join(" / ")),
                    why: "Install installs it with your distribution's package manager after a polkit authorization prompt; it is only needed to rebuild the engine from source.".into(),
                    path: None,
                };
            }
        }
    }
    let (_, path) = &paths[0];
    let args: Vec<OsString> = version_args.iter().map(|a| os(a)).collect();
    let Ok(out) = run_program(path, &args, &[], None, Duration::from_secs(10)) else {
        return Status {
            state: State::Incomplete,
            installed: true,
            version: None,
            meets_min: min.map(|_| false),
            update: "—".into(),
            detail: format!(
                "{} was found at {} but its version could not be read.",
                programs[0],
                path.display()
            ),
            why: "Repair reinstalls it through the system package manager.".into(),
            path: Some(path.clone()),
        };
    };
    let text = out.all();
    let Some(version) = parse_version_tuple(&text) else {
        return Status {
            state: State::Incomplete,
            installed: true,
            version: None,
            meets_min: min.map(|_| false),
            update: "—".into(),
            detail: format!(
                "{} at {} printed no readable version: {}",
                programs[0],
                path.display(),
                out.tail(2)
            ),
            why: "Repair reinstalls it through the system package manager.".into(),
            path: Some(path.clone()),
        };
    };
    let display = first_version_text(&text)
        .unwrap_or_else(|| format!("{}.{}.{}", version.0, version.1, version.2));
    if let Some(min) = min {
        if !meets(version, min) {
            return Status {
                state: State::Outdated,
                installed: true,
                version: Some(display.clone()),
                meets_min: Some(false),
                update: "Update required".into(),
                detail: format!(
                    "{} {display} at {} is older than {}.{}.{}.",
                    programs[0],
                    path.display(),
                    min.0,
                    min.1,
                    min.2
                ),
                why: "Update it with your distribution's package manager.".into(),
                path: Some(path.clone()),
            };
        }
    }
    Status {
        state: State::Ready,
        installed: true,
        version: Some(display.clone()),
        meets_min: Some(true),
        update: "System managed".into(),
        detail: format!("{} {display} at {}", programs[0], path.display()),
        why: String::new(),
        path: Some(path.clone()),
    }
}

// ---------------------------------------------------------------------------
// Development-only tools: detected for the inventory, never installed by the launcher
// ---------------------------------------------------------------------------

/// A development-only tool that the inventory names but the launcher never installs or updates. Detection is a
/// plain PATH lookup and version read; a missing tool stays Missing and points to a manual install.
fn manual_tool_status(
    programs: &[&str],
    version_args: &[&str],
    min: Option<(u32, u32, u32)>,
    hint: &str,
) -> Status {
    let mut found: Option<(String, PathBuf)> = None;
    for name in programs {
        if let Some(path) = find_program(name) {
            found = Some(((*name).to_string(), path));
            break;
        }
    }
    let Some((name, path)) = found else {
        return Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: min.map(|_| false),
            update: "—".into(),
            detail: format!("{} was not found on PATH.", programs.join(" / ")),
            why: format!(
                "Development only: {hint} EmblemWeave does not install or update it, and it is not needed to run EmblemWeave."
            ),
            path: None,
        };
    };
    let args: Vec<OsString> = version_args.iter().map(|a| os(a)).collect();
    let Ok(out) = run_program(&path, &args, &[], None, Duration::from_secs(10)) else {
        return Status {
            state: State::Incomplete,
            installed: true,
            version: None,
            meets_min: min.map(|_| false),
            update: "—".into(),
            detail: format!(
                "{name} was found at {} but its version could not be read.",
                path.display()
            ),
            why: format!("Development only: {hint} EmblemWeave does not repair it."),
            path: Some(path),
        };
    };
    let text = out.all();
    let Some(version) = parse_version_tuple(&text) else {
        return Status {
            state: State::Incomplete,
            installed: true,
            version: None,
            meets_min: min.map(|_| false),
            update: "—".into(),
            detail: format!(
                "{name} at {} printed no readable version: {}",
                path.display(),
                out.tail(2)
            ),
            why: format!("Development only: {hint} EmblemWeave does not repair it."),
            path: Some(path),
        };
    };
    let display = first_version_text(&text)
        .unwrap_or_else(|| format!("{}.{}.{}", version.0, version.1, version.2));
    if let Some(min) = min {
        if !meets(version, min) {
            return Status {
                state: State::Outdated,
                installed: true,
                version: Some(display.clone()),
                meets_min: Some(false),
                update: "Update required".into(),
                detail: format!(
                    "{name} {display} at {} is older than {}.{}.{}.",
                    path.display(),
                    min.0,
                    min.1,
                    min.2
                ),
                why: format!("Development only: {hint} EmblemWeave does not update it."),
                path: Some(path.clone()),
            };
        }
    }
    Status {
        state: State::Ready,
        installed: true,
        version: Some(display.clone()),
        meets_min: Some(true),
        update: "System managed".into(),
        detail: format!("{name} {display} at {}", path.display()),
        why: String::new(),
        path: Some(path.clone()),
    }
}

fn detect_python_unicorn() -> Status {
    let python = managed_pyenv()
        .map(|env| env.join("bin").join("python"))
        .filter(|p| executable_file(p))
        .or_else(|| find_program("python3"));
    let Some(python) = python else {
        return Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: "Python 3 was not found, so the Unicorn Engine module could not be checked.".into(),
            why: "Development only: install Unicorn for Python with `python3 -m pip install unicorn`; it is only for independent CPU verification tests.".into(),
            path: None,
        };
    };
    let out = run_program(
        &python,
        &[os("-c"), os("import unicorn; print(unicorn.__version__)")],
        &[("PYTHONNOUSERSITE", "1")],
        None,
        Duration::from_secs(15),
    );
    let parsed = out.ok().filter(|o| o.success).and_then(|o| {
        parse_version_tuple(&o.stdout).map(|v| {
            let display =
                first_version_text(&o.stdout).unwrap_or_else(|| format!("{}.{}.{}", v.0, v.1, v.2));
            (display, v)
        })
    });
    match parsed {
        Some((display, _)) => Status {
            state: State::Ready,
            installed: true,
            version: Some(display.clone()),
            meets_min: Some(true),
            update: "Not managed by EmblemWeave".into(),
            detail: format!("unicorn {display} importable from {}", python.display()),
            why: String::new(),
            path: Some(python),
        },
        None => Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: format!("{} does not import a Unicorn Engine module.", python.display()),
            why: "Development only: install Unicorn for Python with `python3 -m pip install unicorn`; it is only for independent CPU verification tests and is not needed to play or build the game.".into(),
            path: None,
        },
    }
}

// ---------------------------------------------------------------------------
// Detection entry point and row cache
// ---------------------------------------------------------------------------

fn detect(id: &str, online: bool) -> Status {
    match id {
        "python" => detect_python(),
        "python-packages" => detect_python_packages(),
        "curl" => tool_version(&["curl"], &["--version"], None),
        "spirv-tools" => detect_spirv(online),
        "shader-translator" => detect_shader_translator(),
        "vulkan-loader" => detect_vulkan_loader(),
        "vulkan-driver" => detect_vulkan_driver(),
        "vulkan-validation-layer" => detect_vulkan_layer(),
        "bash" => tool_version(&["bash"], &["--version"], Some((4, 0, 0))),
        "clang" => tool_version(&["clang", "clang++"], &["--version"], Some((16, 0, 0))),
        "cmake" => tool_version(&["cmake"], &["--version"], Some((3, 20, 0))),
        "ninja" => tool_version(&["ninja"], &["--version"], Some((1, 10, 0))),
        "git" => manual_tool_status(
            &["git"],
            &["--version"],
            None,
            "install Git with your package manager or toolchain manager.",
        ),
        "rust" => manual_tool_status(
            &["cargo", "rustc"],
            &["--version"],
            None,
            "install the Rust toolchain with rustup or your package manager.",
        ),
        "dotnet" => manual_tool_status(
            &["dotnet"],
            &["--version"],
            Some((10, 0, 0)),
            "install the .NET 10 SDK with your package manager or from Microsoft.",
        ),
        "unicorn" => detect_python_unicorn(),
        _ => Status {
            state: State::Missing,
            installed: false,
            version: None,
            meets_min: None,
            update: "—".into(),
            detail: "Unknown dependency.".into(),
            why: String::new(),
            path: None,
        },
    }
}

fn detect_shader_translator() -> Status {
    let Some(root) = crate::engine::root() else {
        return Status {
            state: State::Incomplete,
            installed: false,
            version: None,
            meets_min: Some(false),
            update: "Bundled".into(),
            detail: "The engine folder engine/fefw-recomp is missing beside the launcher.".into(),
            why: "Reinstall or unpack the complete EmblemWeave package; the translator ships inside it.".into(),
            path: None,
        };
    };
    match crate::engine::bundled_harness_in(&root) {
        Some(path) => Status {
            state: State::Ready,
            installed: true,
            version: Some("bundled".into()),
            meets_min: Some(true),
            update: "Bundled".into(),
            detail: format!("Bundled with this release at {}", path.display()),
            why: String::new(),
            path: Some(path),
        },
        None => Status {
            state: State::Incomplete,
            installed: false,
            version: None,
            meets_min: Some(false),
            update: "Bundled".into(),
            detail: format!(
                "The shader translator is missing from {}/tools/shaders/prebuilt/linux-x64/spirv_harness.",
                root.display()
            ),
            why: "Reinstall or unpack the complete EmblemWeave package; the translator is built into it and has no separate download.".into(),
            path: None,
        },
    }
}

static ROWS: OnceLock<Mutex<Option<Vec<Row>>>> = OnceLock::new();
static CHECKING: AtomicBool = AtomicBool::new(false);

fn rows_slot() -> &'static Mutex<Option<Vec<Row>>> {
    ROWS.get_or_init(|| Mutex::new(None))
}

fn compute_rows(online: bool) -> Vec<Row> {
    ORDER
        .iter()
        .filter_map(|id| {
            let dep = dep_def(id)?;
            let status = detect(id, online);
            Some(Row { dep, status })
        })
        .collect()
}

fn store_rows(rows: Vec<Row>) -> Vec<Row> {
    *rows_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(rows.clone());
    rows
}

/// Run every check now (on the calling thread) and cache the answer. `online` also asks the Arch package API
/// whether a newer spirv-tools package exists.
pub fn refresh_rows(online: bool) -> Vec<Row> {
    store_rows(compute_rows(online))
}

/// The cached inventory. The first call checks everything locally; later calls reuse the cache until a refresh.
pub fn cached_rows() -> Vec<Row> {
    if let Some(rows) = rows_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        return rows.clone();
    }
    refresh_rows(false)
}

/// Start a background recheck that includes the online update lookup. Returns false when one is already running.
pub fn start_refresh() -> bool {
    if CHECKING.swap(true, Ordering::SeqCst) {
        return false;
    }
    let spawned = std::thread::Builder::new()
        .name("ew-deps-check".into())
        .spawn(|| {
            let rows = compute_rows(true);
            store_rows(rows);
            CHECKING.store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        CHECKING.store(false, Ordering::SeqCst);
        return false;
    }
    true
}

pub fn is_checking() -> bool {
    CHECKING.load(Ordering::SeqCst)
}

// ---------------------------------------------------------------------------
// System package manager integration (polkit authorization, never a terminal or shell)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Arch,
    Debian,
    Fedora,
    Suse,
    Void,
    Alpine,
}

fn os_release_ids() -> (String, String) {
    let text = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let (mut id, mut like) = (String::new(), String::new());
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let value = v
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_ascii_lowercase();
        match k.trim() {
            "ID" => id = value,
            "ID_LIKE" => like = value,
            _ => {}
        }
    }
    (id, like)
}

fn family_for_env(id: &str, like: &str, has: &dyn Fn(&str) -> bool) -> Option<Family> {
    let ids = format!("{id} {like}");
    let declared = if ids.contains("arch")
        || ids.contains("manjaro")
        || ids.contains("endeavouros")
        || ids.contains("garuda")
        || ids.contains("cachyos")
    {
        Some(Family::Arch)
    } else if ids.contains("debian")
        || ids.contains("ubuntu")
        || ids.contains("linuxmint")
        || ids.contains("pop")
        || ids.contains("elementary")
        || ids.contains("kali")
    {
        Some(Family::Debian)
    } else if ids.contains("fedora")
        || ids.contains("rhel")
        || ids.contains("centos")
        || ids.contains("rocky")
        || ids.contains("almalinux")
        || ids.contains("nobara")
    {
        Some(Family::Fedora)
    } else if ids.contains("suse") || ids.contains("sles") {
        Some(Family::Suse)
    } else if ids.contains("void") {
        Some(Family::Void)
    } else if ids.contains("alpine") {
        Some(Family::Alpine)
    } else {
        None
    };
    let manager = |family: Family| match family {
        Family::Arch => has("pacman"),
        Family::Debian => has("apt-get"),
        Family::Fedora => has("dnf") || has("yum"),
        Family::Suse => has("zypper"),
        Family::Void => has("xbps-install"),
        Family::Alpine => has("apk"),
    };
    let mut order = Vec::new();
    if let Some(f) = declared {
        order.push(f);
    }
    for f in [
        Family::Arch,
        Family::Debian,
        Family::Fedora,
        Family::Suse,
        Family::Void,
        Family::Alpine,
    ] {
        if !order.contains(&f) {
            order.push(f);
        }
    }
    order.into_iter().find(|f| manager(*f))
}

fn detect_family() -> Option<Family> {
    let (id, like) = os_release_ids();
    family_for_env(&id, &like, &|name| find_program(name).is_some())
}

fn package_names(id: &str, family: Family) -> &'static [&'static str] {
    match (id, family) {
        ("python", Family::Arch) => &["python"],
        ("python", Family::Debian) => &["python3", "python3-venv"],
        ("python", _) => &["python3"],
        ("spirv-tools", Family::Void) => &["SPIRV-Tools"],
        ("spirv-tools", _) => &["spirv-tools"],
        ("vulkan-loader", Family::Arch) => &["vulkan-icd-loader"],
        ("vulkan-loader", Family::Debian | Family::Suse) => &["libvulkan1"],
        ("vulkan-loader", _) => &["vulkan-loader"],
        ("vulkan-validation-layer", Family::Arch) => &["vulkan-validation-layers"],
        ("vulkan-validation-layer", Family::Debian | Family::Suse) => &["vulkan-validationlayers"],
        ("vulkan-validation-layer", _) => &["vulkan-validation-layers"],
        ("bash", _) => &["bash"],
        ("clang", _) => &["clang"],
        ("cmake", _) => &["cmake"],
        ("ninja", Family::Debian | Family::Fedora) => &["ninja-build"],
        ("ninja", _) => &["ninja"],
        ("curl", _) => &["curl"],
        _ => &[],
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SystemPlan {
    program: String,
    args: Vec<String>,
}

fn system_plan_for(family: Family, packages: &[&str]) -> SystemPlan {
    let mut args: Vec<String> = Vec::new();
    let program;
    match family {
        Family::Arch => {
            program = "pacman".into();
            args.extend(["-S", "--needed", "--noconfirm"].map(String::from));
        }
        Family::Debian => {
            // `env` keeps DEBIAN_FRONTEND set through pkexec, which strips the caller's environment.
            program = "env".into();
            args.extend(
                [
                    "DEBIAN_FRONTEND=noninteractive",
                    "apt-get",
                    "install",
                    "-y",
                    "--no-install-recommends",
                ]
                .map(String::from),
            );
        }
        Family::Fedora => {
            program = if find_program("dnf").is_some() {
                "dnf".into()
            } else {
                "yum".into()
            };
            args.extend(["install", "-y"].map(String::from));
        }
        Family::Suse => {
            program = "zypper".into();
            args.extend(["--non-interactive", "install"].map(String::from));
        }
        Family::Void => {
            program = "xbps-install".into();
            args.extend(["-Sy"].map(String::from));
        }
        Family::Alpine => {
            program = "apk".into();
            args.push("add".into());
        }
    }
    args.extend(packages.iter().map(|p| p.to_string()));
    SystemPlan { program, args }
}

fn install_system_packages(
    id: &str,
    progress: &mut dyn FnMut(&str, Option<f32>),
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let Some(family) = detect_family() else {
        return Err(format!(
            "No supported package manager was found (pacman, apt-get, dnf, zypper, xbps-install or apk). Install {} with your distribution's tools, then recheck.",
            dep_def(id).map(|d| d.name).unwrap_or(id)
        ));
    };
    let packages = package_names(id, family);
    if packages.is_empty() {
        return Err(format!(
            "No package name is known for {id} on this distribution."
        ));
    }
    let plan = system_plan_for(family, packages);
    let root = unsafe { libc::geteuid() } == 0;
    let mut args: Vec<OsString> = Vec::new();
    let program: PathBuf;
    if root {
        program = find_program(&plan.program).unwrap_or_else(|| PathBuf::from(&plan.program));
        args.extend(plan.args.iter().map(|a| os(a)));
        log(&format!(
            "system install (root): {} {}",
            program.display(),
            plan.args.join(" ")
        ));
    } else {
        let Some(pkexec) = find_program("pkexec") else {
            return Err(format!(
                "Installing {} needs administrator rights, and polkit's pkexec was not found. Run the equivalent command yourself (for example: {} {}), then press Recheck.",
                packages.join(" "),
                plan.program,
                plan.args.join(" ")
            ));
        };
        let real = find_program(&plan.program).unwrap_or_else(|| PathBuf::from(&plan.program));
        program = pkexec;
        args.push(os_path(&real));
        args.extend(plan.args.iter().map(|a| os(a)));
        log(&format!(
            "system install (polkit prompt): {} {} {}",
            program.display(),
            real.display(),
            plan.args.join(" ")
        ));
    }
    progress(
        &format!(
            "Waiting for authorization and the package manager to install {}…",
            packages.join(", ")
        ),
        Some(0.2),
    );
    let out = run_program(&program, &args, &[], None, Duration::from_secs(1800))?;
    log_output(log, "package manager", &out);
    if !out.success {
        let code = out.code.unwrap_or(-1);
        if !root && code == 126 {
            return Err("Authorization was canceled or not granted; nothing was installed.".into());
        }
        if !root && code == 127 {
            return Err(
                "The system package manager could not be started with administrator rights (polkit refused or no authentication agent is running); nothing was installed.".into(),
            );
        }
        return Err(format!(
            "The package manager could not install {}: {}",
            packages.join(", "),
            out.tail(4)
        ));
    }
    progress(
        "Package manager finished; verifying the installation…",
        Some(0.85),
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Installation orchestration
// ---------------------------------------------------------------------------

fn record_path() -> Option<PathBuf> {
    let dir = data_dir().ok()?.join("tools");
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("dependencies.json"))
}

/// Record what the launcher installed and verified. Merged into `{data}/tools/dependencies.json`.
pub fn record_install(id: &str, value: serde_json::Value) {
    let Some(path) = record_path() else {
        return;
    };
    let mut doc: serde_json::Map<String, serde_json::Value> = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    doc.insert(id.to_string(), value);
    if let Ok(text) = serde_json::to_string_pretty(&serde_json::Value::Object(doc)) {
        let _ = fs::write(&path, text + "\n");
    }
}

pub fn installed_record(id: &str) -> Option<serde_json::Value> {
    let path = record_path()?;
    let text = fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get(id).cloned()
}

fn install_dep(
    id: &str,
    progress: &mut dyn FnMut(&str, Option<f32>),
    log: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let Some(dep) = dep_def(id) else {
        return Err(format!("unknown dependency {id}"));
    };
    log(&format!("=== installing {} ({id}) ===", dep.name));
    let summary = match id {
        "python-packages" => install_python_packages(progress, log)?,
        "spirv-tools" => {
            if find_program("pacman-key").is_some() {
                match install_spirv_tools(progress, log) {
                    Ok(summary) => summary,
                    Err(managed_err) => {
                        log(&format!(
                            "managed spirv-tools install failed: {managed_err}; trying the system package manager"
                        ));
                        progress("Managed download failed; trying the system package instead…", Some(0.05));
                        install_system_packages(id, progress, log).map_err(|system_err| {
                            format!("{managed_err} The system package install also failed: {system_err}")
                        })?;
                        let status = detect(id, false);
                        if status.state != State::Ready {
                            return Err(format!(
                                "{} was installed, but {id} still does not pass its check: {}",
                                dep.name, status.detail
                            ));
                        }
                        record_install(
                            id,
                            serde_json::json!({
                                "version": status.version,
                                "source": "system package manager",
                                "installed_at": now_secs(),
                            }),
                        );
                        status.version.unwrap_or_else(|| dep.name.to_string())
                    }
                }
            } else {
                install_system_packages(id, progress, log)?;
                let status = detect(id, false);
                if status.state != State::Ready {
                    return Err(format!(
                        "{} was installed, but {id} still does not pass its check: {}",
                        dep.name, status.detail
                    ));
                }
                record_install(
                    id,
                    serde_json::json!({
                        "version": status.version,
                        "source": "system package manager",
                        "installed_at": now_secs(),
                    }),
                );
                status.version.unwrap_or_else(|| dep.name.to_string())
            }
        }
        "vulkan-validation-layer" => {
            progress("Installing the Vulkan validation layer for this user…", Some(0.1));
            let outcome = crate::vk_layer_download::download_now(Some("VK_LAYER_KHRONOS_validation"));
            match outcome {
                crate::vk_layer_download::Outcome::NothingMissing => {
                    log("the Vulkan validation layer is already present");
                }
                crate::vk_layer_download::Outcome::Finished { installed, failures } => {
                    for name in &installed {
                        log(&format!("installed Vulkan layer {name}"));
                    }
                    if !failures.is_empty() {
                        let detail = failures
                            .iter()
                            .map(|f| format!("{}: {}", f.layer, f.message))
                            .collect::<Vec<_>>()
                            .join("; ");
                        return Err(format!(
                            "The Vulkan validation layer could not be installed: {detail}"
                        ));
                    }
                }
            }
            let status = detect(id, false);
            if status.state != State::Ready {
                return Err(format!(
                    "The Vulkan validation layer was downloaded, but no manifest is usable yet: {}",
                    status.detail
                ));
            }
            record_install(
                id,
                serde_json::json!({
                    "version": "installed",
                    "source": "distribution package via vk_layer_download",
                    "installed_at": now_secs(),
                }),
            );
            "VK_LAYER_KHRONOS_validation".to_string()
        }
        "shader-translator" => {
            return Err(
                "The shader translator is bundled inside the EmblemWeave package and has no separate download; reinstall or unpack the complete package."
                    .into(),
            )
        }
        "vulkan-driver" => {
            return Err(
                "EmblemWeave does not install graphics drivers. Install your GPU's Vulkan 1.3 driver with your distribution's tools, then recheck."
                    .into(),
            )
        }
        _ if dep.install == InstallKind::System => {
            install_system_packages(id, progress, log)?;
            let status = detect(id, false);
            if status.state != State::Ready {
                return Err(format!(
                    "{} was installed, but it still does not pass its check: {}",
                    dep.name, status.detail
                ));
            }
            record_install(
                id,
                serde_json::json!({
                    "version": status.version,
                    "path": status.path,
                    "source": "system package manager",
                    "installed_at": now_secs(),
                }),
            );
            match status.version {
                Some(v) => format!("{} {v}", dep.name),
                None => dep.name.to_string(),
            }
        }
        _ => return Err(format!("{} cannot be installed by the launcher.", dep.name)),
    };
    Ok(summary)
}

fn run_install_ids(
    ids: &[String],
    progress: &mut dyn FnMut(&str, Option<f32>),
    log: &mut dyn FnMut(&str),
) -> Result<Vec<String>, String> {
    let mut summaries = Vec::new();
    let total = ids.len().max(1) as f32;
    for (index, id) in ids.iter().enumerate() {
        let base = index as f32 / total;
        let span = 1.0 / total;
        let name = dep_def(id).map(|d| d.name).unwrap_or(id.as_str());
        progress(&format!("Preparing {name}…"), Some(base));
        let mut sub = |line: &str, fraction: Option<f32>| {
            let overall = match fraction {
                Some(f) => Some((base + span * f.clamp(0.0, 1.0)).clamp(0.0, 1.0)),
                None => Some(base),
            };
            progress(line, overall);
        };
        let summary = install_dep(id, &mut sub, log)?;
        log(&format!("verified: {summary}"));
        summaries.push(summary);
    }
    progress(
        "All selected dependencies are installed and verified.",
        Some(1.0),
    );
    Ok(summaries)
}

// ---------------------------------------------------------------------------
// Background job state for the interface
// ---------------------------------------------------------------------------

struct ActiveJob {
    label: String,
    line: String,
    fraction: Option<f32>,
    started: Instant,
}

/// Held while a dependency operation runs: a second launcher window, or a CLI install in another process, is
/// refused instead of installing the same dependency at the same time. A lock whose owning process is gone is
/// removed, so a crashed install cannot block every later attempt.
#[derive(Debug)]
struct InstallLock {
    path: PathBuf,
}

impl InstallLock {
    fn acquire() -> Result<Self, String> {
        let path = tools_dir()?.join(".install.lock");
        Self::acquire_at(path)
    }

    fn acquire_at(path: PathBuf) -> Result<Self, String> {
        for _attempt in 0..2 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "{}", std::process::id());
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let pid = fs::read_to_string(&path)
                        .ok()
                        .and_then(|t| t.trim().parse::<u32>().ok());
                    let alive = pid.is_some_and(|p| Path::new(&format!("/proc/{p}")).exists());
                    if !alive {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    return Err(format!(
                        "Another EmblemWeave dependency operation is already running (lock file {}). Wait for it to finish before starting another.",
                        path.display()
                    ));
                }
                Err(e) => {
                    return Err(format!("creating {}: {e}", path.display()));
                }
            }
        }
        Err(format!(
            "could not lock {} because another operation kept taking it; try again",
            path.display()
        ))
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Debug, Clone)]
pub struct JobView {
    pub label: String,
    pub line: String,
    pub fraction: Option<f32>,
    pub elapsed: Duration,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub ok: bool,
    pub summary: String,
    /// The latest progress/error lines; the complete output is in `{data}/logs/dependencies.log`.
    pub details: Vec<String>,
}

static JOB: OnceLock<Mutex<Option<ActiveJob>>> = OnceLock::new();
static OUTCOME: OnceLock<Mutex<Option<Outcome>>> = OnceLock::new();

fn job_slot() -> &'static Mutex<Option<ActiveJob>> {
    JOB.get_or_init(|| Mutex::new(None))
}

fn outcome_slot() -> &'static Mutex<Option<Outcome>> {
    OUTCOME.get_or_init(|| Mutex::new(None))
}

pub fn job() -> Option<JobView> {
    let guard = job_slot().lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map(|j| JobView {
        label: j.label.clone(),
        line: j.line.clone(),
        fraction: j.fraction,
        elapsed: j.started.elapsed(),
    })
}

pub fn outcome() -> Option<Outcome> {
    outcome_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn dismiss_outcome() {
    *outcome_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn set_job_line(line: &str, fraction: Option<f32>) {
    let mut guard = job_slot().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(job) = guard.as_mut() {
        job.line = line.to_string();
        job.fraction = fraction;
    }
}

/// Resolve a target expression (`required`, `optional`, `all`, or comma-separated ids) to the ids that need work.
/// Explicit ids are always accepted for installable dependencies (so an explicit id can repair a working copy).
fn resolve_targets(spec: &str) -> Result<Vec<String>, String> {
    let rows = compute_rows(false);
    let tokens: Vec<&str> = spec
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("no dependencies were named".into());
    }
    let mut ids: Vec<String> = Vec::new();
    let mut push = |id: &str| {
        if !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
    };
    for token in tokens {
        match token {
            "required" | "all-required" => {
                for row in &rows {
                    if row.dep.need == Need::Required && row.installable() && !row.ok() {
                        push(row.dep.id);
                    }
                }
            }
            "optional" => {
                for row in &rows {
                    if row.dep.need == Need::Optional && row.installable() && !row.ok() {
                        push(row.dep.id);
                    }
                }
            }
            "all" => {
                for row in &rows {
                    if row.dep.need != Need::DevOnly && row.installable() && !row.ok() {
                        push(row.dep.id);
                    }
                }
            }
            other => {
                let Some(row) = rows.iter().find(|r| r.dep.id == other) else {
                    let known = ORDER.join(", ");
                    return Err(format!("unknown dependency {other}; known ids: {known}"));
                };
                if !row.installable() {
                    return Err(format!(
                        "{} is not installed by a button download: {}",
                        row.dep.name,
                        if row.status.why.is_empty() {
                            "it ships with the package or needs a manual step"
                        } else {
                            &row.status.why
                        }
                    ));
                }
                push(row.dep.id);
            }
        }
    }
    if ids.is_empty() {
        return Err(
            "Nothing to install: every selected dependency is already installed and working."
                .into(),
        );
    }
    Ok(ids)
}

fn ids_label(ids: &[String]) -> String {
    ids.iter()
        .map(|id| dep_def(id).map(|d| d.name).unwrap_or(id.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Start installing the selected dependencies in the background. Returns a short status line, or an error when a
/// job is already running or nothing needs work. Concurrent operations are refused so the same dependency is
/// never installed twice at once.
pub fn start_install(spec: &str) -> Result<String, String> {
    let lock = InstallLock::acquire()?;
    {
        let guard = job_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = guard.as_ref() {
            return Err(format!(
                "A dependency operation is already running ({}). Wait for it to finish before starting another.",
                job.label
            ));
        }
    }
    let ids = resolve_targets(spec)?;
    let label = if spec.trim() == "required" || spec.trim() == "all-required" {
        "Install All Required".to_string()
    } else {
        format!("Installing {}", ids_label(&ids))
    };
    log_line(&format!("=== job start: {label} ({}) ===", ids.join(", ")));
    *job_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(ActiveJob {
        label: label.clone(),
        line: format!("Preparing to install {}…", ids_label(&ids)),
        fraction: Some(0.0),
        started: Instant::now(),
    });
    *outcome_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
    let thread_ids = ids.clone();
    let spawned = std::thread::Builder::new()
        .name("ew-deps-install".into())
        .spawn(move || {
            let _lock = lock;
            let mut details: Vec<String> = Vec::new();
            let result = run_install_ids(
                &thread_ids,
                &mut |line, fraction| {
                    set_job_line(line, fraction);
                    log_line(line);
                    if details.last().map(|l| l.as_str()) != Some(line) {
                        details.push(line.to_string());
                        if details.len() > 14 {
                            details.remove(0);
                        }
                    }
                },
                &mut |line| log_line(line),
            );
            let rows = refresh_rows(false);
            let outcome = match result {
                Ok(summaries) => {
                    let summary = format!("Installed and verified: {}.{}", summaries.join(", "), {
                        let manual: Vec<&str> = rows
                            .iter()
                            .filter(|r| r.blocking() && !r.installable())
                            .map(|r| r.dep.name)
                            .collect();
                        if manual.is_empty() {
                            String::new()
                        } else {
                            format!(" Still needs a manual step: {}.", manual.join(", "))
                        }
                    });
                    log_line(&summary);
                    Outcome {
                        ok: true,
                        summary,
                        details,
                    }
                }
                Err(e) => {
                    log_line(&format!("ERROR: {e}"));
                    details.push(format!("Error: {e}"));
                    Outcome {
                        ok: false,
                        summary: e,
                        details,
                    }
                }
            };
            *outcome_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
            *job_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
        });
    if let Err(e) = spawned {
        *job_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
        log_line(&format!("could not start the dependency job: {e}"));
        return Err(format!(
            "The dependency operation could not be started: {e}"
        ));
    }
    Ok(format!("Installing {} in the background…", ids_label(&ids)))
}

// ---------------------------------------------------------------------------
// Small public probes used by other modules
// ---------------------------------------------------------------------------

/// The validator status for the Requirements registry (`deps.rs`) on Linux.
pub fn spirv_status() -> Status {
    detect_spirv(false)
}

// ---------------------------------------------------------------------------
// Console interface
// ---------------------------------------------------------------------------

fn rows_json(rows: &[Row]) -> String {
    let list: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "id": r.dep.id,
                "name": r.dep.name,
                "purpose": r.dep.purpose,
                "need": r.dep.need.label(),
                "need_note": r.dep.need_note,
                "min_version": r.dep.min,
                "install_method": match r.dep.install {
                    InstallKind::Managed => "managed",
                    InstallKind::System => "system-package-manager",
                    InstallKind::Bundled => "bundled",
                    InstallKind::Manual => "manual",
                },
                "installed": r.status.installed,
                "state": r.status.state.label(),
                "version": r.status.version,
                "meets_minimum": r.status.meets_min,
                "update_status": r.status.update,
                "detail": r.status.detail,
                "resolution": r.status.why,
                "path": r.status.path,
                "action": r.action_label(),
            })
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::Value::Array(list)).unwrap_or_else(|_| "[]".into())
}

fn print_table(rows: &[Row]) {
    println!(
        "{:<24} {:<14} {:<12} {:<26} {:<10} {}",
        "DEPENDENCY", "NEED", "STATE", "DETECTED", "UPDATE", "DETAIL"
    );
    for r in rows {
        let version = r.status.version.as_deref().unwrap_or("—");
        let version_short: String = if version.chars().count() > 24 {
            format!("{}…", version.chars().take(23).collect::<String>())
        } else {
            version.to_string()
        };
        let state = match &r.status.meets_min {
            Some(false) if r.status.state == State::Ready => "Installed",
            _ => r.status.state.label(),
        };
        println!(
            "{:<24} {:<14} {:<12} {:<26} {:<10} {}",
            r.dep.id,
            r.dep.need.label(),
            state,
            if r.status.installed {
                version_short
            } else {
                "—".into()
            },
            r.status.update,
            r.status.detail
        );
        if !r.status.why.is_empty() {
            println!("{:<24} -> {}", "", r.status.why);
        }
    }
}

fn cli_install_target(args: &[String]) -> Option<String> {
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if arg == "--deps-install" {
            if let Some(next) = iter.peek() {
                if !next.starts_with("--") {
                    return iter.next().cloned();
                }
            }
            return Some(String::new());
        }
        if let Some(rest) = arg.strip_prefix("--deps-install=") {
            return Some(rest.to_string());
        }
        if arg == "--deps-install-all-required" {
            return Some("required".into());
        }
    }
    None
}

/// Console entry point for `--deps-list`, `--deps-json`, `--deps-check` and `--deps-install`.
pub fn cli(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--deps-json");
    let online = args.iter().any(|a| a == "--online");
    if let Some(spec) = cli_install_target(args) {
        if spec.trim().is_empty() {
            eprintln!("usage: EmblemWeave --deps-install <required|optional|all|id[,id...]>");
            return 2;
        }
        let _lock = match InstallLock::acquire() {
            Ok(lock) => lock,
            Err(e) => {
                eprintln!("deps: {e}");
                return 1;
            }
        };
        let ids = match resolve_targets(&spec) {
            Ok(ids) => ids,
            Err(e) => {
                eprintln!("deps: {e}");
                return 1;
            }
        };
        log_line(&format!(
            "=== cli install: {} ({}) ===",
            spec,
            ids.join(", ")
        ));
        let mut last = String::new();
        let mut progress = |line: &str, fraction: Option<f32>| {
            let text = match fraction {
                Some(f) => format!("{:>3.0}% {line}", f * 100.0),
                None => line.to_string(),
            };
            if text != last {
                println!("{text}");
                last = text.clone();
            }
            log_line(line);
        };
        let result = run_install_ids(&ids, &mut progress, &mut |line| log_line(line));
        let rows = refresh_rows(online);
        match result {
            Ok(summaries) => {
                println!("Installed and verified: {}", summaries.join(", "));
                if json {
                    println!("{}", rows_json(&rows));
                } else {
                    print_table(&rows);
                }
                0
            }
            Err(e) => {
                eprintln!("deps: {e}");
                if json {
                    println!("{}", rows_json(&rows));
                } else {
                    print_table(&rows);
                }
                1
            }
        }
    } else if args
        .iter()
        .any(|a| a == "--deps-list" || a == "--deps-json")
    {
        let rows = refresh_rows(online);
        if json {
            println!("{}", rows_json(&rows));
        } else {
            print_table(&rows);
        }
        0
    } else if args
        .iter()
        .any(|a| a == "--deps-check" || a == "--deps-list-check")
    {
        let rows = refresh_rows(online);
        if json {
            println!("{}", rows_json(&rows));
        } else {
            print_table(&rows);
        }
        if rows.iter().any(|r| r.blocking()) {
            1
        } else {
            0
        }
    } else {
        eprintln!("usage: EmblemWeave --deps-list [--json] [--online] | --deps-check [--json] [--online] | --deps-install <target>");
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_text_parses_common_tool_banners() {
        assert_eq!(parse_version_tuple("Python 3.14.10"), Some((3, 14, 10)));
        assert_eq!(
            parse_version_tuple("cmake version 3.31.6"),
            Some((3, 31, 6))
        );
        assert_eq!(parse_version_tuple("1.13.1"), Some((1, 13, 1)));
        assert_eq!(
            parse_version_tuple("clang version 23.1.7"),
            Some((23, 1, 7))
        );
        assert_eq!(parse_version_tuple("no digits here"), None);
        assert_eq!(
            first_version_text("GNU bash, version 5.3.9(1)-release").as_deref(),
            Some("5.3.9")
        );
    }

    #[test]
    fn spirv_version_lines_are_understood_and_compared() {
        let (display, version) = spirv_version_from_output(
            "SPIRV-Tools v2026.5 v2026.5-0-g340b4c41f\nTargets:\n  SPIR-V 1.0",
        )
        .unwrap();
        assert_eq!(display, "2026.5");
        assert_eq!(version, (2026, 5, 0));
        assert!(meets(version, SPIRV_MIN));
        let (display2, version2) = spirv_version_from_output("SPIRV-Tools v1.4.290.0").unwrap();
        assert_eq!(display2, "1.4.290.0");
        assert!(meets(version2, SPIRV_MIN));
        let (_, old) = spirv_version_from_output("SPIRV-Tools v1.4.250.0").unwrap();
        assert!(!meets(old, SPIRV_MIN));
        assert!(spirv_version_from_output("not a validator").is_none());
    }

    #[test]
    fn arch_api_answer_gives_a_pinned_package_address() {
        let body = r#"{
            "pkgname": "spirv-tools", "repo": "extra", "pkgver": "1.4.370.0", "pkgrel": "1",
            "epoch": 1, "filename": "spirv-tools-1:1.4.370.0-1-x86_64.pkg.tar.zst",
            "compressed_size": 2242372
        }"#;
        let pkg = parse_arch_pkg(body).unwrap();
        assert_eq!(pkg.version, "1:1.4.370.0-1");
        assert_eq!(pkg.filename, "spirv-tools-1:1.4.370.0-1-x86_64.pkg.tar.zst");
        assert_eq!(
            pkg.url,
            "https://geo.mirror.pkgbuild.com/extra/os/x86_64/spirv-tools-1:1.4.370.0-1-x86_64.pkg.tar.zst"
        );
        assert_eq!(pkg.sig_url, format!("{}.sig", pkg.url));
        assert_eq!(pkg.compressed_size, Some(2242372));
        assert!(
            parse_arch_pkg(r#"{"pkgver":"1","pkgrel":"1","filename":"../evil.pkg.tar.zst"}"#)
                .is_err()
        );
        assert!(parse_arch_pkg(
            r#"{"pkgver":"1","pkgrel":"1","filename":"a.pkg.tar.zst","repo":"../x"}"#
        )
        .is_err());
        assert!(parse_arch_pkg("not json").is_err());
    }

    #[test]
    fn system_package_plans_use_noninteractive_package_manager_commands() {
        let arch = system_plan_for(Family::Arch, &["spirv-tools"]);
        assert_eq!(arch.program, "pacman");
        assert_eq!(
            arch.args,
            vec!["-S", "--needed", "--noconfirm", "spirv-tools"]
        );
        let deb = system_plan_for(Family::Debian, &["python3", "python3-venv"]);
        assert_eq!(deb.program, "env");
        assert_eq!(
            deb.args,
            vec![
                "DEBIAN_FRONTEND=noninteractive",
                "apt-get",
                "install",
                "-y",
                "--no-install-recommends",
                "python3",
                "python3-venv"
            ]
        );
        let fedora = system_plan_for(Family::Fedora, &["ninja-build"]);
        assert_eq!(fedora.args, vec!["install", "-y", "ninja-build"]);
        assert_eq!(
            package_names("vulkan-loader", Family::Arch),
            &["vulkan-icd-loader"]
        );
        assert_eq!(
            package_names("vulkan-loader", Family::Debian),
            &["libvulkan1"]
        );
        assert_eq!(
            package_names("python", Family::Debian),
            &["python3", "python3-venv"]
        );
        assert_eq!(package_names("ninja", Family::Debian), &["ninja-build"]);
        assert_eq!(
            family_for_env("arch", "", &|n| n == "pacman"),
            Some(Family::Arch)
        );
        assert_eq!(
            family_for_env("ubuntu", "debian", &|n| n == "apt-get"),
            Some(Family::Debian)
        );
        assert_eq!(family_for_env("mystery", "", &|_| false), None);
    }

    #[test]
    fn inventory_classifies_every_row() {
        let ids: Vec<&str> = ORDER.to_vec();
        for id in &ids {
            let dep = dep_def(id).expect("every ordered id has a definition");
            assert_eq!(dep.id, *id);
            assert!(!dep.name.is_empty());
            assert!(!dep.purpose.is_empty());
            assert!(!dep.need_note.is_empty());
        }
        assert_eq!(dep_def("spirv-tools").unwrap().need, Need::Required);
        assert_eq!(
            dep_def("spirv-tools").unwrap().install,
            InstallKind::Managed
        );
        assert_eq!(dep_def("curl").unwrap().need, Need::Required);
        assert_eq!(dep_def("curl").unwrap().install, InstallKind::System);
        assert_eq!(package_names("curl", Family::Debian), &["curl"]);
        assert_eq!(dep_def("clang").unwrap().need, Need::Conditional);
        assert_eq!(
            dep_def("vulkan-validation-layer").unwrap().need,
            Need::Optional
        );
        assert_eq!(dep_def("rust").unwrap().need, Need::DevOnly);
        assert_eq!(dep_def("dotnet").unwrap().need, Need::DevOnly);
        assert_eq!(dep_def("rust").unwrap().install, InstallKind::Manual);
        for need in [
            Need::Required,
            Need::Conditional,
            Need::Optional,
            Need::DevOnly,
        ] {
            assert!(
                ORDER
                    .iter()
                    .any(|id| dep_def(id).is_some_and(|d| d.need == need)),
                "the inventory uses the {need:?} classification"
            );
        }
    }

    #[test]
    fn install_lock_refuses_a_second_holder_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".install.lock");
        let first = InstallLock::acquire_at(path.clone()).unwrap();
        assert!(path.is_file());
        let second = InstallLock::acquire_at(path.clone());
        assert!(second.is_err());
        assert!(second.unwrap_err().contains("already running"));
        drop(first);
        assert!(!path.exists());
        let again = InstallLock::acquire_at(path.clone()).unwrap();
        drop(again);
        // A lock left by a process that no longer exists is taken over instead of blocking forever.
        fs::write(&path, format!("{}\n", u32::MAX)).unwrap();
        let taken = InstallLock::acquire_at(path.clone()).unwrap();
        assert!(path.is_file());
        drop(taken);
        assert!(!path.exists());
    }

    #[test]
    fn bundled_wheel_names_give_package_versions() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "capstone-5.0.9-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl",
            "lz4-4.4.5-cp314-cp314-manylinux2014_x86_64.whl",
            "zbic-1.0.1.post1-cp314-cp314-manylinux2014_x86_64.whl",
            "zstandard-0.26.0-cp314-cp314-manylinux2014_x86_64.whl",
            "not-a-package-1.0-py3-none-any.whl",
        ] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        let versions = bundled_wheel_versions(dir.path());
        assert_eq!(versions.get("capstone").map(String::as_str), Some("5.0.9"));
        assert_eq!(versions.get("lz4").map(String::as_str), Some("4.4.5"));
        assert_eq!(
            versions.get("zbic").map(String::as_str),
            Some("1.0.1.post1")
        );
        assert_eq!(
            versions.get("zstandard").map(String::as_str),
            Some("0.26.0")
        );
        assert_eq!(versions.len(), 4);
    }

    fn touch_file(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"test library").unwrap();
    }

    fn write_icd(dir: &Path, name: &str, api: Option<&str>, library_path: &str) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let mut icd = serde_json::Map::new();
        icd.insert("library_path".into(), serde_json::json!(library_path));
        if let Some(api) = api {
            icd.insert("api_version".into(), serde_json::json!(api));
        }
        let doc = serde_json::json!({
            "file_format_version": "1.0.1",
            "ICD": serde_json::Value::Object(icd),
        });
        let path = dir.join(name);
        fs::write(&path, serde_json::to_string(&doc).unwrap()).unwrap();
        path
    }

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: std::collections::HashMap<String, OsString> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), OsString::from(*value)))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn vulkan_icds_use_driver_override_and_ignore_lower_priority_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk_override.so");
        touch_file(&lib);
        let lib_s = lib.display().to_string();
        let override_dir = root.join("override.d");
        write_icd(&override_dir, "dir_icd.json", Some("1.4.100"), &lib_s);
        let explicit = write_icd(root, "explicit_icd.json", Some("1.3.280"), &lib_s);
        let legacy = write_icd(root, "legacy_icd.json", Some("1.3.100"), &lib_s);
        let added = write_icd(root, "added_icd.json", Some("1.3.100"), &lib_s);
        let xdg = root.join("xdg");
        write_icd(
            &xdg.join("vulkan/icd.d"),
            "default_icd.json",
            Some("1.3.100"),
            &lib_s,
        );
        let driver_files = format!("{}:{}", override_dir.display(), explicit.display());
        let legacy_s = legacy.to_str().unwrap();
        let added_s = added.to_str().unwrap();
        let xdg_s = xdg.to_str().unwrap();
        let env = env_of(&[
            ("VK_DRIVER_FILES", &driver_files),
            ("VK_ICD_FILENAMES", legacy_s),
            ("VK_ADD_DRIVER_FILES", added_s),
            ("XDG_DATA_HOME", xdg_s),
        ]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        let names: Vec<&str> = scan.manifests.iter().map(|i| i.file.as_str()).collect();
        assert_eq!(names, vec!["dir_icd.json", "explicit_icd.json"]);
        assert!(scan.ignored.is_empty(), "{:?}", scan.ignored);
        assert_eq!(scan.searched, vec![override_dir.clone(), explicit.clone()]);
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.state, State::Ready);
        assert_eq!(status.version.as_deref(), Some("1.4.100"));
        assert_eq!(status.path, Some(override_dir.join("dir_icd.json")));
    }

    #[test]
    fn vulkan_icds_use_legacy_filenames_when_driver_files_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk.so");
        touch_file(&lib);
        let lib_s = lib.display().to_string();
        let legacy = write_icd(root, "legacy.json", Some("1.3.280"), &lib_s);
        let added = write_icd(root, "added.json", Some("1.4.0"), &lib_s);
        let xdg = root.join("xdg");
        write_icd(
            &xdg.join("vulkan/icd.d"),
            "default.json",
            Some("1.4.0"),
            &lib_s,
        );
        let legacy_s = legacy.to_str().unwrap();
        let added_s = added.to_str().unwrap();
        let xdg_s = xdg.to_str().unwrap();
        let env = env_of(&[
            ("VK_ICD_FILENAMES", legacy_s),
            ("VK_ADD_DRIVER_FILES", added_s),
            ("XDG_DATA_HOME", xdg_s),
        ]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        let names: Vec<&str> = scan.manifests.iter().map(|i| i.file.as_str()).collect();
        assert_eq!(names, vec!["legacy.json"]);
        assert!(scan.ignored.is_empty(), "{:?}", scan.ignored);
    }

    #[test]
    fn vulkan_icds_follow_loader_search_order_for_added_and_default_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk.so");
        touch_file(&lib);
        let lib_s = lib.display().to_string();
        let add_dir = root.join("add.d");
        let cfg_home = root.join("cfg-home");
        let cfg_dir = root.join("cfg-dir");
        let data_home = root.join("data-home");
        let data_dir = root.join("data-dir");
        write_icd(&add_dir, "add.json", Some("1.3.1"), &lib_s);
        write_icd(
            &cfg_home.join("vulkan/icd.d"),
            "cfg_home.json",
            Some("1.3.2"),
            &lib_s,
        );
        write_icd(
            &cfg_dir.join("vulkan/icd.d"),
            "cfg_dir.json",
            Some("1.3.3"),
            &lib_s,
        );
        write_icd(
            &data_home.join("vulkan/icd.d"),
            "data_home.json",
            Some("1.3.4"),
            &lib_s,
        );
        write_icd(
            &data_dir.join("vulkan/icd.d"),
            "data_dir.json",
            Some("1.3.5"),
            &lib_s,
        );
        let add_s = add_dir.to_str().unwrap();
        let cfg_home_s = cfg_home.to_str().unwrap();
        let cfg_dir_s = cfg_dir.to_str().unwrap();
        let data_home_s = data_home.to_str().unwrap();
        let data_dir_s = data_dir.to_str().unwrap();
        let env = env_of(&[
            ("VK_ADD_DRIVER_FILES", add_s),
            ("XDG_CONFIG_HOME", cfg_home_s),
            ("XDG_CONFIG_DIRS", cfg_dir_s),
            ("XDG_DATA_HOME", data_home_s),
            ("XDG_DATA_DIRS", data_dir_s),
        ]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        let names: Vec<&str> = scan.manifests.iter().map(|i| i.file.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "add.json",
                "cfg_home.json",
                "cfg_dir.json",
                "data_home.json",
                "data_dir.json"
            ]
        );
        assert_eq!(
            scan.searched,
            vec![
                add_dir,
                cfg_home.join("vulkan/icd.d"),
                cfg_dir.join("vulkan/icd.d"),
                data_home.join("vulkan/icd.d"),
                data_dir.join("vulkan/icd.d"),
            ]
        );
    }

    #[test]
    fn vulkan_icd_default_dirs_follow_loader_and_xdg_fallbacks() {
        let env = env_of(&[("HOME", "/home/tester")]);
        let dirs = icd_default_dirs(&env, &["/usr/local/etc/vulkan/icd.d", "/etc/vulkan/icd.d"]);
        let expected = vec![
            PathBuf::from("/home/tester/.config/vulkan/icd.d"),
            PathBuf::from("/etc/xdg/vulkan/icd.d"),
            PathBuf::from("/usr/local/etc/vulkan/icd.d"),
            PathBuf::from("/etc/vulkan/icd.d"),
            PathBuf::from("/home/tester/.local/share/vulkan/icd.d"),
            PathBuf::from("/usr/local/share/vulkan/icd.d"),
            PathBuf::from("/usr/share/vulkan/icd.d"),
        ];
        assert_eq!(dirs, expected);

        let env = env_of(&[
            ("HOME", "/home/tester"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_CONFIG_DIRS", "/etc/xdg:/opt/xdg"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_DATA_DIRS", "/usr/local/share/:/usr/share/:/opt/share"),
        ]);
        let dirs = icd_default_dirs(&env, &["/etc/vulkan/icd.d"]);
        let expected = vec![
            PathBuf::from("/cfg/vulkan/icd.d"),
            PathBuf::from("/etc/xdg/vulkan/icd.d"),
            PathBuf::from("/opt/xdg/vulkan/icd.d"),
            PathBuf::from("/etc/vulkan/icd.d"),
            PathBuf::from("/data/vulkan/icd.d"),
            PathBuf::from("/usr/local/share/vulkan/icd.d"),
            PathBuf::from("/usr/share/vulkan/icd.d"),
            PathBuf::from("/opt/share/vulkan/icd.d"),
        ];
        assert_eq!(dirs, expected);
    }

    #[test]
    fn vulkan_icd_accepts_relative_and_bare_libraries_and_reports_bad_manifests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let rel_dir = root.join("rel.d");
        let rel_lib = rel_dir.join("libs/libvkrel.so");
        touch_file(&rel_lib);
        let rel_manifest = write_icd(&rel_dir, "rel.json", Some("1.4.0"), "libs/libvkrel.so");
        let bare_dir = root.join("bare.d");
        touch_file(&bare_dir.join("libvkbare.so"));
        let bare_manifest = write_icd(&bare_dir, "bare.json", Some("1.3.280"), "libvkbare.so");
        let bad_dir = root.join("bad.d");
        write_icd(&bad_dir, "missing.json", Some("1.4.0"), "libmissing.so");
        fs::write(bad_dir.join("malformed.json"), "{not json").unwrap();
        fs::write(
            bad_dir.join("no-library.json"),
            serde_json::json!({"ICD": {"api_version": "1.4.0"}}).to_string(),
        )
        .unwrap();
        let driver_files = format!(
            "{}:{}:{}:{}",
            rel_manifest.display(),
            bare_manifest.display(),
            bad_dir.join("missing.json").display(),
            bad_dir.join("malformed.json").display()
        );
        let no_library = bad_dir.join("no-library.json").display().to_string();
        let driver_files = format!("{driver_files}:{no_library}");
        let env = env_of(&[("VK_DRIVER_FILES", &driver_files)]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        let names: Vec<&str> = scan.manifests.iter().map(|i| i.file.as_str()).collect();
        assert_eq!(names, vec!["rel.json", "bare.json"]);
        assert_eq!(scan.ignored.len(), 3, "{:?}", scan.ignored);
        assert!(scan
            .ignored
            .iter()
            .any(|i| i.contains("missing.json") && i.contains("does not exist")));
        assert!(scan
            .ignored
            .iter()
            .any(|i| i.contains("malformed.json") && i.contains("invalid JSON")));
        assert!(scan
            .ignored
            .iter()
            .any(|i| i.contains("no-library.json") && i.contains("library_path")));
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.state, State::Ready);
        assert!(status.detail.contains("Driver manifests: rel.json"));
        assert!(status.detail.contains("Ignored:"));
    }

    #[test]
    fn vulkan_icd_missing_override_fails_without_falling_back_to_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk.so");
        touch_file(&lib);
        let xdg = root.join("xdg");
        write_icd(
            &xdg.join("vulkan/icd.d"),
            "default_icd.json",
            Some("1.4.0"),
            &lib.display().to_string(),
        );
        let missing = root.join("does-not-exist");
        let missing_s = missing.to_str().unwrap();
        let xdg_s = xdg.to_str().unwrap();
        let env = env_of(&[("VK_DRIVER_FILES", missing_s), ("XDG_DATA_HOME", xdg_s)]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        assert!(scan.manifests.is_empty());
        assert_eq!(scan.ignored.len(), 1);
        assert!(scan.ignored[0].contains("not found"));
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.state, State::Incomplete);
        assert_eq!(status.installed, false);
        assert!(status.detail.contains("No usable Vulkan driver manifest"));
        assert!(status.detail.contains("does-not-exist"));
        assert!(!status.detail.contains("default_icd.json"));
        assert!(status.why.contains("VK_DRIVER_FILES"));
    }

    #[test]
    fn vulkan_icd_deduplicates_manifest_from_added_and_default_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk.so");
        touch_file(&lib);
        let data_home = root.join("data-home");
        let dir = data_home.join("vulkan/icd.d");
        write_icd(&dir, "one.json", Some("1.4.0"), &lib.display().to_string());
        let dir_s = dir.to_str().unwrap();
        let data_home_s = data_home.to_str().unwrap();
        let none = root.join("none").display().to_string();
        let env = env_of(&[
            ("VK_ADD_DRIVER_FILES", dir_s),
            ("XDG_CONFIG_HOME", &none),
            ("XDG_CONFIG_DIRS", &none),
            ("XDG_DATA_HOME", data_home_s),
            ("XDG_DATA_DIRS", &none),
        ]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        assert_eq!(scan.manifests.len(), 1);
        assert_eq!(scan.manifests[0].file, "one.json");
    }

    #[test]
    fn vulkan_icd_status_reports_outdated_and_unreadable_api_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk.so");
        touch_file(&lib);
        let lib_s = lib.display().to_string();
        let old_dir = root.join("old.d");
        let old = write_icd(&old_dir, "old.json", Some("1.2.200"), &lib_s);
        let old_s = old.to_str().unwrap();
        let env = env_of(&[("VK_DRIVER_FILES", old_s)]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.state, State::Outdated);
        assert_eq!(status.meets_min, Some(false));
        assert_eq!(status.version.as_deref(), Some("1.2.200"));
        assert!(status.detail.contains("older than 1.3"));

        let unknown_dir = root.join("unknown.d");
        let unknown = write_icd(&unknown_dir, "unknown.json", None, &lib_s);
        let unknown_s = unknown.to_str().unwrap();
        let env = env_of(&[("VK_DRIVER_FILES", unknown_s)]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.state, State::Incomplete);
        assert_eq!(status.installed, true);
        assert_eq!(status.meets_min, Some(false));
        assert!(status
            .detail
            .contains("none reports a readable api_version"));
    }

    #[test]
    fn vulkan_icd_empty_override_reports_why_no_driver_is_loaded() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk.so");
        touch_file(&lib);
        let xdg = root.join("xdg");
        write_icd(
            &xdg.join("vulkan/icd.d"),
            "default_icd.json",
            Some("1.4.0"),
            &lib.display().to_string(),
        );
        let xdg_s = xdg.to_str().unwrap();
        let env = env_of(&[("VK_DRIVER_FILES", ""), ("XDG_DATA_HOME", xdg_s)]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        assert!(scan.manifests.is_empty());
        assert!(scan.ignored.is_empty());
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.state, State::Incomplete);
        assert_eq!(status.installed, false);
        assert!(status
            .detail
            .contains("VK_DRIVER_FILES is set to an empty list"));
        assert!(!status.detail.contains("default_icd.json"));
        assert!(status.why.contains("Unset VK_DRIVER_FILES"));
    }

    #[test]
    fn vulkan_icd_path_is_only_set_for_a_unique_best_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lib = root.join("libvk.so");
        touch_file(&lib);
        let lib_s = lib.display().to_string();
        let dir = root.join("icds.d");
        write_icd(&dir, "a.json", Some("1.4.363"), &lib_s);
        let b = write_icd(&dir, "b.json", Some("1.4.363"), &lib_s);
        let dir_s = dir.to_str().unwrap();
        let env = env_of(&[("VK_DRIVER_FILES", dir_s)]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        assert_eq!(scan.manifests.len(), 2);
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.state, State::Ready);
        assert_eq!(status.path, None);
        // With one older manifest and one unique best, the best path is reported.
        let unique_dir = root.join("unique.d");
        write_icd(&unique_dir, "old.json", Some("1.3.280"), &lib_s);
        let best = write_icd(&unique_dir, "best.json", Some("1.4.363"), &lib_s);
        let unique_s = unique_dir.to_str().unwrap();
        let env = env_of(&[("VK_DRIVER_FILES", unique_s)]);
        let scan = vulkan_icd_scan_with(&env, &[]);
        let status = detect_vulkan_driver_scan(scan);
        assert_eq!(status.path.as_deref(), Some(best.as_path()));
        assert_ne!(status.path.as_deref(), Some(b.as_path()));
    }
}
