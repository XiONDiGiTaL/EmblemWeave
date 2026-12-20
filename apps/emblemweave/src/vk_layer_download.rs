//! Quiet, user-level download of missing known Vulkan layers.
//!
//! For a layer whose library is missing, or a known layer whose manifest is
//! missing, the launcher asks the distribution's normal package tools which
//! package carries it, downloads the package without root, extracts only the
//! matching manifest and library, and saves copies under the XDG Vulkan layer
//! folder. Existing manifests and system files are never changed. Arch packages
//! are checked against the pacman keyring before they are unpacked.

use crate::process;
use crate::vk_layers;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub layer: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    NothingMissing,
    Finished {
        installed: Vec<String>,
        failures: Vec<Failure>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub running: bool,
    pub outcome: Option<Outcome>,
}

static STATE: OnceLock<Mutex<Snapshot>> = OnceLock::new();

fn lock_state() -> std::sync::MutexGuard<'static, Snapshot> {
    STATE
        .get_or_init(|| Mutex::new(Snapshot::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn status() -> Snapshot {
    lock_state().clone()
}

pub fn is_known_layer(name: &str) -> bool {
    matches!(
        name,
        "VK_LAYER_KHRONOS_validation" | "VK_LAYER_MESA_device_select" | "VK_LAYER_MESA_overlay"
    )
}

fn push_unique(targets: &mut Vec<String>, name: &str) {
    if !targets.iter().any(|existing| existing == name) {
        targets.push(name.to_string());
    }
}

/// Choose which layers one click should repair. Broken manifests are included,
/// and the two core layers are also fetched when their manifests are absent.
fn install_targets(
    report: &vk_layers::Report,
    filter: Option<&str>,
) -> (Vec<String>, Option<Failure>) {
    let mut targets = Vec::new();
    if let Some(name) = filter {
        if report
            .layers
            .iter()
            .any(|l| l.name == name && !l.library_missing)
        {
            return (targets, None);
        }
        let known = is_known_layer(name)
            || report
                .layers
                .iter()
                .any(|l| l.name == name && l.library_missing);
        if known {
            push_unique(&mut targets, name);
            return (targets, None);
        }
        return (
            targets,
            Some(Failure {
                layer: name.into(),
                message: "No download source is known for this layer on this Linux distribution."
                    .into(),
            }),
        );
    }
    for layer in &report.layers {
        if layer.library_missing {
            push_unique(&mut targets, &layer.name);
        }
    }
    for name in ["VK_LAYER_KHRONOS_validation", "VK_LAYER_MESA_device_select"] {
        let present = report
            .layers
            .iter()
            .any(|l| l.name == name && !l.library_missing);
        if !present {
            push_unique(&mut targets, name);
        }
    }
    (targets, None)
}

/// Start a background download. `layer` limits the work to one layer; `None`
/// repairs every detected layer whose library or manifest is missing.
pub fn start(layer: Option<String>) -> Result<(), String> {
    {
        let mut state = lock_state();
        if state.running {
            return Err("another Vulkan layer download is already running".into());
        }
        state.running = true;
        state.outcome = None;
    }
    let spawned = std::thread::Builder::new()
        .name("vk-layer-download".into())
        .spawn(move || {
            let outcome = run_install(layer.as_deref());
            vk_layers::invalidate_cache();
            let mut state = lock_state();
            state.running = false;
            state.outcome = Some(outcome);
        });
    if let Err(e) = spawned {
        lock_state().running = false;
        return Err(format!("the download thread did not start: {e}"));
    }
    Ok(())
}

/// Run the same work on the calling thread. Used by the console switch.
pub fn download_now(layer: Option<&str>) -> Outcome {
    let outcome = run_install(layer);
    vk_layers::invalidate_cache();
    outcome
}

fn run_install(filter: Option<&str>) -> Outcome {
    let report = vk_layers::scan(&BTreeMap::new());
    let (targets, immediate_failure) = install_targets(&report, filter);
    if let Some(failure) = immediate_failure {
        return Outcome::Finished {
            installed: Vec::new(),
            failures: vec![failure],
        };
    }
    if targets.is_empty() {
        return Outcome::NothingMissing;
    }
    let family = detect_family();
    let data_home = match user_data_home() {
        Ok(path) => path,
        Err(e) => {
            return Outcome::Finished {
                installed: Vec::new(),
                failures: targets
                    .into_iter()
                    .map(|layer| Failure {
                        layer,
                        message: e.clone(),
                    })
                    .collect(),
            }
        }
    };
    let mut installed = Vec::new();
    let mut failures = Vec::new();
    for layer in targets {
        let Some(family) = family else {
            failures.push(Failure {
                layer,
                message: "No supported package manager was found (pacman, apt-get, dnf or zypper)."
                    .into(),
            });
            continue;
        };
        match install_layer(family, &layer, &data_home) {
            Ok(()) => installed.push(layer),
            Err(message) => failures.push(Failure { layer, message }),
        }
    }
    Outcome::Finished {
        installed,
        failures,
    }
}

fn user_data_home() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home).join(".local/share"));
    }
    Err("the user data folder is not set (HOME and XDG_DATA_HOME are empty)".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Arch,
    Debian,
    Fedora,
    Suse,
}

fn os_release() -> (String, String) {
    let text = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let mut id = String::new();
    let mut like = String::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_ascii_lowercase();
        match key.trim() {
            "ID" => id = value,
            "ID_LIKE" => like = value,
            _ => {}
        }
    }
    (id, like)
}

fn tool_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
        .unwrap_or(false)
}

fn has_family_tools(family: Family, has: &dyn Fn(&str) -> bool) -> bool {
    match family {
        Family::Arch => has("pacman") && has("pacman-key") && has("curl"),
        Family::Debian => has("apt-get") && has("dpkg-deb"),
        Family::Fedora => has("dnf") && has("rpm2cpio") && (has("bsdtar") || has("cpio")),
        Family::Suse => has("zypper") && has("rpm2cpio") && (has("bsdtar") || has("cpio")),
    }
}

fn family_for_env(id: &str, like: &str, has: &dyn Fn(&str) -> bool) -> Option<Family> {
    let ids = format!("{id} {like}");
    let declared = if ids.contains("arch")
        || ids.contains("manjaro")
        || ids.contains("endeavouros")
        || ids.contains("garuda")
    {
        Some(Family::Arch)
    } else if ids.contains("debian")
        || ids.contains("ubuntu")
        || ids.contains("linuxmint")
        || ids.contains("elementary")
        || ids.contains("kali")
        || ids.contains("pop")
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
    } else {
        None
    };
    let mut order = Vec::new();
    if let Some(family) = declared {
        order.push(family);
    }
    for family in [Family::Arch, Family::Debian, Family::Fedora, Family::Suse] {
        if !order.contains(&family) {
            order.push(family);
        }
    }
    order.into_iter().find(|f| has_family_tools(*f, has))
}

fn detect_family() -> Option<Family> {
    let (id, like) = os_release();
    family_for_env(&id, &like, &|name| tool_exists(name))
}

fn package_candidates(family: Family, layer: &str) -> &'static [&'static str] {
    match layer {
        "VK_LAYER_KHRONOS_validation" => match family {
            Family::Arch => &["vulkan-validation-layers"],
            Family::Debian => &["vulkan-validationlayers"],
            Family::Fedora => &["vulkan-validation-layers"],
            Family::Suse => &["vulkan-validationlayers", "vulkan-validation-layers"],
        },
        "VK_LAYER_MESA_device_select" => match family {
            Family::Arch => &["vulkan-mesa-implicit-layers"],
            Family::Debian | Family::Fedora => &["mesa-vulkan-drivers"],
            Family::Suse => &["Mesa-vulkan-device-select"],
        },
        "VK_LAYER_MESA_overlay" => match family {
            Family::Arch => &["vulkan-mesa-layers"],
            Family::Debian | Family::Fedora => &["mesa-vulkan-drivers"],
            Family::Suse => &[],
        },
        _ => &[],
    }
}

fn install_layer(family: Family, layer: &str, data_home: &Path) -> Result<(), String> {
    let candidates = package_candidates(family, layer);
    if candidates.is_empty() {
        return Err(
            "No download source is known for this layer on this Linux distribution.".into(),
        );
    }
    let mut errors = Vec::new();
    for package in candidates {
        let staged = match family {
            Family::Arch => fetch_arch_package(package, layer),
            Family::Debian => fetch_deb_package(package, layer),
            Family::Fedora | Family::Suse => fetch_rpm_package(family, package, layer),
        };
        match staged.and_then(|staged| install_staged(&staged, data_home)) {
            Ok(()) => return Ok(()),
            Err(e) => errors.push(e),
        }
    }
    Err(errors.join("; "))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Result<Self, String> {
        let base = std::env::temp_dir();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for attempt in 0..32 {
            let path = base.join(format!(
                "emblemweave-{label}-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("could not make a temporary folder: {e}")),
            }
        }
        Err("could not make a temporary folder".into())
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn curl_fetch(url: &str, dest: &Path, max_secs: u64) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("the package mirror did not give an HTTPS address".into());
    }
    let max = max_secs.to_string();
    let mut command = Command::new("curl");
    process::hidden(&mut command);
    command.args([
        "-fsSL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-filesize",
        "536870912",
        "--max-time",
        &max,
        "--retry",
        "2",
        "--retry-delay",
        "1",
        "-A",
        concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
        "-o",
    ]);
    command.arg(dest).arg(url);
    let output = command
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if error.is_empty() {
            "download failed".into()
        } else {
            format!("download failed: {error}")
        });
    }
    if !dest.is_file() {
        return Err("the download produced no file".into());
    }
    Ok(())
}

fn drain_pipe<T: Read + Send + 'static>(mut pipe: T) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

fn run_with_timeout(command: &mut Command, label: &str, seconds: u64) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not run {label}: {e}"))?;
    let mut out_reader = child.stdout.take().map(drain_pipe);
    let mut err_reader = child.stderr.take().map(drain_pipe);
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(handle) = out_reader.take() {
                        let _ = handle.join();
                    }
                    if let Some(handle) = err_reader.take() {
                        let _ = handle.join();
                    }
                    return Err(format!("{label} took longer than {seconds} seconds"));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = out_reader.take() {
                    let _ = handle.join();
                }
                if let Some(handle) = err_reader.take() {
                    let _ = handle.join();
                }
                return Err(format!("could not wait for {label}: {e}"));
            }
        }
    };
    let stdout = out_reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = err_reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn output_text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn last_line(output: &Output) -> String {
    output_text(output)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .next_back()
        .unwrap_or("no error text")
        .to_string()
}

fn verify_arch_signature_with(
    program: &Path,
    signature: &Path,
    package: &Path,
) -> Result<(), String> {
    let mut command = Command::new(program);
    process::hidden(&mut command);
    command
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env_remove("LANGUAGE");
    command.arg("--verify").arg(signature).arg(package);
    let output = run_with_timeout(&mut command, "pacman-key", 30)?;
    let text = output_text(&output);
    if !output.status.success()
        || !text.contains("Good signature")
        || text.contains("BAD signature")
    {
        let detail = text
            .lines()
            .map(str::trim)
            .filter(|line| {
                line.contains("gpg:") || line.contains("signature") || line.contains("error")
            })
            .collect::<Vec<_>>()
            .join(" ");
        return Err(if detail.is_empty() {
            "the package signature did not verify".into()
        } else {
            format!("the package signature did not verify: {detail}")
        });
    }
    Ok(())
}

fn verify_arch_signature(signature: &Path, package: &Path) -> Result<(), String> {
    verify_arch_signature_with(Path::new("pacman-key"), signature, package)
}

fn extract_tar_zst(archive: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("could not make an unpack folder: {e}"))?;
    let file = File::open(archive).map_err(|e| format!("could not open the package: {e}"))?;
    let decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|e| format!("could not read the package: {e}"))?;
    let mut tar = tar::Archive::new(decoder);
    let entries = tar
        .entries()
        .map_err(|e| format!("could not list the package: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("could not read the package: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("could not read a package path: {e}"))?
            .into_owned();
        if path.is_absolute()
            || path.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::RootDir
                )
            })
        {
            return Err("the package contains an unsafe path".into());
        }
        let out = dest.join(&path);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(&out).map_err(|e| format!("could not unpack the package: {e}"))?;
        } else if kind.is_file() {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("could not unpack the package: {e}"))?;
            }
            let mut target =
                File::create(&out).map_err(|e| format!("could not unpack the package: {e}"))?;
            io::copy(&mut entry, &mut target)
                .map_err(|e| format!("could not unpack the package: {e}"))?;
        }
    }
    Ok(())
}

fn fetch_arch_package(package: &str, target: &str) -> Result<StagedLayer, String> {
    let work = TempDir::new("vk-arch")?;
    let empty_cache = work.path().join("empty-cache");
    fs::create_dir_all(&empty_cache)
        .map_err(|e| format!("could not make a package cache folder: {e}"))?;
    let mut command = Command::new("pacman");
    process::hidden(&mut command);
    command
        .args(["-Sp", "--print-format", "%l", "--cachedir"])
        .arg(&empty_cache)
        .arg(package);
    let output = run_with_timeout(&mut command, "pacman", 30)?;
    if !output.status.success() {
        return Err(format!(
            "pacman could not find {package}: {}",
            last_line(&output)
        ));
    }
    let url = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("https://"))
        .map(str::to_string)
        .ok_or_else(|| format!("pacman gave no HTTPS download address for {package}"))?;
    let file_name = url
        .rsplit('/')
        .next()
        .filter(|name| name.ends_with(".pkg.tar.zst"))
        .ok_or_else(|| format!("unexpected package address for {package}"))?
        .to_string();
    let package_path = work.path().join(&file_name);
    curl_fetch(&url, &package_path, 180)?;
    let signature_path = work.path().join(format!("{file_name}.sig"));
    curl_fetch(&format!("{url}.sig"), &signature_path, 60)?;
    verify_arch_signature(&signature_path, &package_path)?;
    let tree = work.path().join("tree");
    extract_tar_zst(&package_path, &tree)?;
    stage_layer_from_tree(&tree, target).map_err(|e| format!("package {package}: {e}"))
}

fn fetch_deb_package(package: &str, target: &str) -> Result<StagedLayer, String> {
    let work = TempDir::new("vk-deb")?;
    let mut command = Command::new("apt-get");
    process::hidden(&mut command);
    command
        .current_dir(work.path())
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args([
            "-qq",
            "-o",
            "Acquire::Retries=2",
            "-o",
            "Acquire::https::Timeout=30",
            "-o",
            "Acquire::http::Timeout=30",
            "download",
            package,
        ]);
    let output = run_with_timeout(&mut command, "apt-get", 240)?;
    if !output.status.success() {
        return Err(format!(
            "apt-get could not download {package}: {}",
            last_line(&output)
        ));
    }
    let mut debs: Vec<PathBuf> = fs::read_dir(work.path())
        .map_err(|e| format!("could not list the download folder: {e}"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("deb"))
        })
        .collect();
    debs.sort();
    let deb = debs
        .into_iter()
        .next()
        .ok_or_else(|| format!("apt-get downloaded no package file for {package}"))?;
    let tree = work.path().join("tree");
    fs::create_dir_all(&tree).map_err(|e| format!("could not make an unpack folder: {e}"))?;
    let mut unpack = Command::new("dpkg-deb");
    process::hidden(&mut unpack);
    unpack.arg("-x").arg(&deb).arg(&tree);
    let unpacked = run_with_timeout(&mut unpack, "dpkg-deb", 120)?;
    if !unpacked.status.success() {
        return Err(format!(
            "could not unpack {package}: {}",
            last_line(&unpacked)
        ));
    }
    stage_layer_from_tree(&tree, target).map_err(|e| format!("package {package}: {e}"))
}

fn fetch_rpm_package(family: Family, package: &str, target: &str) -> Result<StagedLayer, String> {
    let work = TempDir::new("vk-rpm")?;
    match family {
        Family::Fedora => {
            let mut command = Command::new("dnf");
            process::hidden(&mut command);
            command
                .args(["-q", "download", "--destdir"])
                .arg(work.path())
                .arg(package);
            let output = run_with_timeout(&mut command, "dnf", 240)?;
            if !output.status.success() {
                let mut retry = Command::new("dnf");
                process::hidden(&mut retry);
                retry
                    .args(["-q", "download", "--downloaddir"])
                    .arg(work.path())
                    .arg(package);
                let retried = run_with_timeout(&mut retry, "dnf", 240)?;
                if !retried.status.success() {
                    return Err(format!(
                        "dnf could not download {package}: {}",
                        last_line(&retried)
                    ));
                }
            }
        }
        Family::Suse => {
            let cache = work.path().join("cache");
            fs::create_dir_all(&cache)
                .map_err(|e| format!("could not make a package cache folder: {e}"))?;
            let mut command = Command::new("zypper");
            process::hidden(&mut command);
            command
                .args(["--non-interactive", "--pkg-cache-dir"])
                .arg(&cache)
                .args(["download", package]);
            let output = run_with_timeout(&mut command, "zypper", 240)?;
            if !output.status.success() {
                return Err(format!(
                    "zypper could not download {package}: {}",
                    last_line(&output)
                ));
            }
        }
        _ => return Err("unsupported RPM package manager".into()),
    }
    let rpm = find_rpm(work.path())
        .ok_or_else(|| format!("the package manager downloaded no RPM file for {package}"))?;
    let tree = work.path().join("tree");
    fs::create_dir_all(&tree).map_err(|e| format!("could not make an unpack folder: {e}"))?;
    extract_rpm(&rpm, &tree)?;
    stage_layer_from_tree(&tree, target).map_err(|e| format!("package {package}: {e}"))
}

fn find_rpm(root: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .map(|e| e.into_path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("rpm"))
        })
        .collect();
    files.sort();
    files.into_iter().next()
}

fn extract_rpm(rpm: &Path, dest: &Path) -> Result<(), String> {
    let mut rpm2cpio = Command::new("rpm2cpio");
    process::hidden(&mut rpm2cpio);
    rpm2cpio
        .arg(rpm)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut producer = rpm2cpio
        .spawn()
        .map_err(|e| format!("could not run rpm2cpio: {e}"))?;
    let stdout = producer
        .stdout
        .take()
        .ok_or_else(|| "rpm2cpio gave no output pipe".to_string())?;
    let mut extractor = if tool_exists("bsdtar") {
        let mut command = Command::new("bsdtar");
        process::hidden(&mut command);
        command.arg("-xf").arg("-").arg("-C").arg(dest);
        command
    } else if tool_exists("cpio") {
        let mut command = Command::new("cpio");
        process::hidden(&mut command);
        command.current_dir(dest).args(["-idmu", "--quiet"]);
        command
    } else {
        let _ = producer.kill();
        let _ = producer.wait();
        return Err("rpm2cpio is present but neither bsdtar nor cpio is installed".into());
    };
    extractor
        .stdin(Stdio::from(stdout))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let extracted = extractor
        .output()
        .map_err(|e| format!("could not unpack the RPM: {e}"))?;
    let produced = producer
        .wait_with_output()
        .map_err(|e| format!("rpm2cpio failed: {e}"))?;
    if !produced.status.success() {
        return Err(format!("rpm2cpio failed: {}", last_line(&produced)));
    }
    if !extracted.status.success() {
        return Err(format!(
            "could not unpack the RPM: {}",
            last_line(&extracted)
        ));
    }
    Ok(())
}

#[derive(Debug)]
struct StagedLayer {
    folder: String,
    manifest_file: String,
    manifest: Value,
    library_file: String,
    library: Vec<u8>,
}

fn locate_library_in_tree(tree: &Path, manifest_path: &Path, raw: &str) -> Option<PathBuf> {
    let tree_root = tree.canonicalize().ok()?;
    let raw = raw.trim();
    let manifest_dir = manifest_path.parent()?;
    let candidate = if let Some(rest) = raw
        .strip_prefix("${ORIGIN}")
        .or_else(|| raw.strip_prefix("$ORIGIN"))
    {
        manifest_dir.join(rest.trim_start_matches('/'))
    } else if raw.starts_with('/') {
        tree.join(raw.trim_start_matches('/'))
    } else {
        manifest_dir.join(raw)
    };
    let inside = |path: &Path| {
        path.canonicalize()
            .ok()
            .filter(|canonical| canonical.is_file() && canonical.starts_with(&tree_root))
    };
    if let Some(found) = inside(&candidate) {
        return Some(found);
    }
    let base = Path::new(raw).file_name()?.to_str()?;
    let mut found: Vec<PathBuf> = walkdir::WalkDir::new(tree)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .map(|e| e.into_path())
        .filter_map(|p| inside(&p))
        .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some(base))
        .collect();
    found.sort_by_key(|p| {
        (
            !p.components()
                .any(|c| c.as_os_str() == "lib" || c.as_os_str() == "lib64"),
            p.clone(),
        )
    });
    found.into_iter().next()
}

fn stage_layer_from_tree(tree: &Path, target: &str) -> Result<StagedLayer, String> {
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(tree)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .map(|e| e.into_path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort();
    let mut saw_target = false;
    for manifest_path in files {
        let Some(folder) = manifest_path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|n| *n == "explicit_layer.d" || *n == "implicit_layer.d")
            .map(str::to_string)
        else {
            continue;
        };
        let Ok(text) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(layer) = manifest.get("layer") else {
            continue;
        };
        if layer.get("name").and_then(Value::as_str) != Some(target) {
            continue;
        }
        saw_target = true;
        let raw_lib = layer
            .get("library_path")
            .and_then(Value::as_str)
            .unwrap_or("");
        if raw_lib.trim().is_empty() {
            continue;
        }
        let Some(lib_path) = locate_library_in_tree(tree, &manifest_path, raw_lib) else {
            return Err(format!(
                "its manifest names {raw_lib}, but the package has no such library"
            ));
        };
        let library = fs::read(&lib_path)
            .map_err(|e| format!("could not read the downloaded library: {e}"))?;
        if !library.starts_with(b"\x7fELF") {
            return Err(format!(
                "the downloaded {} is not an ELF shared library",
                lib_path.display()
            ));
        }
        let manifest_file = manifest_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "a package manifest has a non-UTF-8 name".to_string())?
            .to_string();
        let library_file = lib_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "a package library has a non-UTF-8 name".to_string())?
            .to_string();
        if !safe_file_name(&manifest_file) || !safe_file_name(&library_file) {
            return Err("the package has an unsafe manifest or library file name".into());
        }
        return Ok(StagedLayer {
            folder,
            manifest_file,
            manifest,
            library_file,
            library,
        });
    }
    if saw_target {
        Err(format!("the manifest for {target} has no library_path"))
    } else {
        Err(format!(
            "the package does not contain a manifest for {target}"
        ))
    }
}

fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

fn unique_target(folder: &Path, preferred: &str, bytes: &[u8]) -> Result<(PathBuf, bool), String> {
    if !safe_file_name(preferred) {
        return Err("unsafe target file name".into());
    }
    let (stem, extension) = match preferred.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (preferred, String::new()),
    };
    for number in 0..1000 {
        let name = if number == 0 {
            preferred.to_string()
        } else if number == 1 {
            format!("{stem}-emblemweave{extension}")
        } else {
            format!("{stem}-emblemweave{number}{extension}")
        };
        let path = folder.join(name);
        match fs::read(&path) {
            Ok(existing) if existing == bytes => return Ok((path, false)),
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((path, true)),
            Err(e) => return Err(format!("could not read {}: {e}", path.display())),
        }
    }
    Err("could not choose a free file name in the user Vulkan layer folder".into())
}

fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "the target file has no folder".to_string())?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "the target file name is not UTF-8".to_string())?;
    let temp = parent.join(format!(".{name}.tmp.{}", std::process::id()));
    let result = (|| -> Result<(), String> {
        let mut file =
            File::create(&temp).map_err(|e| format!("could not write {}: {e}", temp.display()))?;
        file.write_all(bytes)
            .map_err(|e| format!("could not write {}: {e}", temp.display()))?;
        file.flush()
            .map_err(|e| format!("could not write {}: {e}", temp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temp, fs::Permissions::from_mode(mode))
                .map_err(|e| format!("could not set permissions on {}: {e}", temp.display()))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        fs::rename(&temp, path).map_err(|e| format!("could not save {}: {e}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn install_staged(staged: &StagedLayer, data_home: &Path) -> Result<(), String> {
    let folder = data_home.join("vulkan").join(&staged.folder);
    fs::create_dir_all(&folder)
        .map_err(|e| format!("could not make the user Vulkan layer folder: {e}"))?;
    let (library_path, write_library) =
        unique_target(&folder, &staged.library_file, &staged.library)?;
    if write_library {
        atomic_write(&library_path, &staged.library, 0o644)?;
    }
    let library_text = library_path
        .to_str()
        .ok_or_else(|| "the user Vulkan layer path is not UTF-8".to_string())?
        .to_string();
    let mut manifest = staged.manifest.clone();
    let layer = manifest
        .get_mut("layer")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "the downloaded manifest has no layer object".to_string())?;
    layer.insert("library_path".into(), Value::String(library_text));
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("could not build the user layer manifest: {e}"))?;
    manifest_bytes.push(b'\n');
    let (manifest_path, write_manifest) =
        unique_target(&folder, &staged.manifest_file, &manifest_bytes)?;
    if write_manifest {
        if let Err(e) = atomic_write(&manifest_path, &manifest_bytes, 0o644) {
            if write_library {
                let _ = fs::remove_file(&library_path);
            }
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_layer(name: &str, library_missing: bool) -> vk_layers::Layer {
        vk_layers::Layer {
            name: name.into(),
            description: String::new(),
            kind: vk_layers::Kind::Other,
            layer_type: "explicit".into(),
            manifest: PathBuf::new(),
            library: None,
            library_missing,
            enable_environment: BTreeMap::new(),
            disable_environment: BTreeMap::new(),
            active_by_default: false,
            active: false,
            state: String::new(),
        }
    }

    fn make_synthetic_package(
        root: &Path,
        name: &str,
        folder: &str,
        manifest_file: &str,
        library_file: &str,
    ) -> PathBuf {
        let manifest = serde_json::json!({
            "file_format_version": "1.0.0",
            "layer": {
                "name": name,
                "type": "GLOBAL",
                "library_path": library_file,
                "description": "synthetic test layer"
            }
        });
        let manifest_dir = root.join("src/share/vulkan").join(folder);
        let lib_dir = root.join("src/usr/lib");
        fs::create_dir_all(&manifest_dir).unwrap();
        fs::create_dir_all(&lib_dir).unwrap();
        fs::write(
            manifest_dir.join(manifest_file),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(lib_dir.join(library_file), b"\x7fELF synthetic layer").unwrap();
        let package = root.join("synthetic.pkg.tar.zst");
        let file = File::create(&package).unwrap();
        let encoder = zstd::stream::write::Encoder::new(file, 0).unwrap();
        let mut builder = tar::Builder::new(encoder);
        builder
            .append_dir_all("usr/share/vulkan", root.join("src/share/vulkan"))
            .unwrap();
        builder.append_dir_all("usr/lib", &lib_dir).unwrap();
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();
        package
    }

    #[test]
    fn synthetic_package_extracts_installs_and_scans_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let package = make_synthetic_package(
            tmp.path(),
            "VK_LAYER_EW_synthetic",
            "explicit_layer.d",
            "VkLayer_EW_synthetic.json",
            "libVkLayer_EW_synthetic.so",
        );
        let tree = tmp.path().join("tree");
        extract_tar_zst(&package, &tree).unwrap();
        let staged = stage_layer_from_tree(&tree, "VK_LAYER_EW_synthetic").unwrap();
        assert_eq!(staged.folder, "explicit_layer.d");
        assert_eq!(staged.library_file, "libVkLayer_EW_synthetic.so");
        let data_home = tmp.path().join("data");
        install_staged(&staged, &data_home).unwrap();

        let layer_dir = data_home.join("vulkan").join("explicit_layer.d");
        let manifest_path = layer_dir.join("VkLayer_EW_synthetic.json");
        let value: Value =
            serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        let installed_lib = layer_dir.join("libVkLayer_EW_synthetic.so");
        assert_eq!(
            value.pointer("/layer/library_path").and_then(Value::as_str),
            installed_lib.to_str()
        );
        assert!(fs::read(&installed_lib).unwrap().starts_with(b"\x7fELF"));

        let report = vk_layers::scan_in(
            std::slice::from_ref(&layer_dir),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert_eq!(report.layers.len(), 1);
        assert_eq!(report.layers[0].name, "VK_LAYER_EW_synthetic");
        assert_eq!(report.layers[0].layer_type, "explicit");
        assert!(!report.layers[0].library_missing);
        assert!(!report.layers[0].active);
        assert!(report.conflicts.is_empty());
    }

    #[test]
    fn existing_user_files_are_kept_and_suffixed() {
        let tmp = tempfile::tempdir().unwrap();
        let package = make_synthetic_package(
            tmp.path(),
            "VK_LAYER_EW_keep",
            "implicit_layer.d",
            "VkLayer_EW_keep.json",
            "libVkLayer_EW_keep.so",
        );
        let tree = tmp.path().join("tree");
        extract_tar_zst(&package, &tree).unwrap();
        let staged = stage_layer_from_tree(&tree, "VK_LAYER_EW_keep").unwrap();

        let data_home = tmp.path().join("data");
        let layer_dir = data_home.join("vulkan").join("implicit_layer.d");
        fs::create_dir_all(&layer_dir).unwrap();
        fs::write(
            layer_dir.join("libVkLayer_EW_keep.so"),
            b"custom library bytes",
        )
        .unwrap();
        fs::write(layer_dir.join("VkLayer_EW_keep.json"), b"{\"custom\":true}").unwrap();

        install_staged(&staged, &data_home).unwrap();
        assert_eq!(
            fs::read(layer_dir.join("libVkLayer_EW_keep.so")).unwrap(),
            b"custom library bytes"
        );
        assert_eq!(
            fs::read(layer_dir.join("VkLayer_EW_keep.json")).unwrap(),
            b"{\"custom\":true}"
        );
        let new_manifest = layer_dir.join("VkLayer_EW_keep-emblemweave.json");
        assert!(new_manifest.is_file());
        let value: Value =
            serde_json::from_str(&fs::read_to_string(new_manifest).unwrap()).unwrap();
        let new_library = layer_dir.join("libVkLayer_EW_keep-emblemweave.so");
        assert!(new_library.is_file());
        assert_eq!(
            value.pointer("/layer/library_path").and_then(Value::as_str),
            new_library.to_str()
        );
    }

    #[test]
    fn download_targets_repair_missing_manifests_and_honor_filters() {
        let all_valid = vk_layers::Report {
            layers: vec![
                test_layer("VK_LAYER_KHRONOS_validation", false),
                test_layer("VK_LAYER_MESA_device_select", false),
            ],
            ..Default::default()
        };
        let (targets, failure) = install_targets(&all_valid, None);
        assert!(targets.is_empty());
        assert!(failure.is_none());
        let (targets, _) = install_targets(&all_valid, Some("VK_LAYER_KHRONOS_validation"));
        assert!(targets.is_empty());

        let empty = vk_layers::Report::default();
        let (targets, failure) = install_targets(&empty, None);
        assert_eq!(
            targets,
            vec!["VK_LAYER_KHRONOS_validation", "VK_LAYER_MESA_device_select"]
        );
        assert!(failure.is_none());
        let (targets, _) = install_targets(&empty, Some("VK_LAYER_KHRONOS_validation"));
        assert_eq!(targets, vec!["VK_LAYER_KHRONOS_validation"]);
        let (targets, _) = install_targets(&empty, Some("VK_LAYER_MESA_overlay"));
        assert_eq!(targets, vec!["VK_LAYER_MESA_overlay"]);
        let (targets, failure) = install_targets(&empty, Some("VK_LAYER_UNKNOWN"));
        assert!(targets.is_empty());
        assert!(failure.is_some());

        let validation_missing = vk_layers::Report {
            layers: vec![
                test_layer("VK_LAYER_MESA_device_select", false),
                test_layer("VK_LAYER_KHRONOS_validation", true),
            ],
            ..Default::default()
        };
        let (targets, _) = install_targets(&validation_missing, None);
        assert_eq!(targets, vec!["VK_LAYER_KHRONOS_validation"]);
    }

    #[test]
    fn library_path_cannot_escape_package_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path().join("tree");
        let manifest_dir = tree.join("usr/share/vulkan/explicit_layer.d");
        fs::create_dir_all(&manifest_dir).unwrap();
        fs::write(tmp.path().join("outside.so"), b"\x7fELF outside").unwrap();
        let manifest = serde_json::json!({
            "file_format_version": "1.0.0",
            "layer": {
                "name": "VK_LAYER_EW_escape",
                "type": "GLOBAL",
                "library_path": "../../../../../outside.so"
            }
        });
        fs::write(
            manifest_dir.join("escape.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let error = stage_layer_from_tree(&tree, "VK_LAYER_EW_escape").unwrap_err();
        assert!(error.contains("no such library"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn arch_signature_check_forces_c_locale() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let fake = tmp.path().join("pacman-key");
        fs::write(
            &fake,
            b"#!/bin/sh\nif [ \"$LC_ALL\" = \"C\" ]; then echo 'gpg: Good signature from test' >&2; exit 0; else echo 'gpg: Korrekte Signatur' >&2; exit 1; fi\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let signature = tmp.path().join("pkg.sig");
        let package = tmp.path().join("pkg");
        fs::write(&signature, b"sig").unwrap();
        fs::write(&package, b"pkg").unwrap();
        verify_arch_signature_with(&fake, &signature, &package).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn command_timeout_stops_a_hung_tool() {
        if !tool_exists("sleep") {
            return;
        }
        let mut command = Command::new("sleep");
        command.arg("5");
        let started = Instant::now();
        let error = run_with_timeout(&mut command, "sleep", 1).unwrap_err();
        assert!(error.contains("took longer than 1 seconds"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn package_names_cover_validation_and_mesa_layers() {
        assert_eq!(
            package_candidates(Family::Arch, "VK_LAYER_KHRONOS_validation"),
            &["vulkan-validation-layers"]
        );
        assert_eq!(
            package_candidates(Family::Arch, "VK_LAYER_MESA_device_select"),
            &["vulkan-mesa-implicit-layers"]
        );
        assert_eq!(
            package_candidates(Family::Debian, "VK_LAYER_KHRONOS_validation"),
            &["vulkan-validationlayers"]
        );
        assert_eq!(
            package_candidates(Family::Debian, "VK_LAYER_MESA_device_select"),
            &["mesa-vulkan-drivers"]
        );
        assert_eq!(
            package_candidates(Family::Fedora, "VK_LAYER_KHRONOS_validation"),
            &["vulkan-validation-layers"]
        );
        assert_eq!(
            package_candidates(Family::Fedora, "VK_LAYER_MESA_device_select"),
            &["mesa-vulkan-drivers"]
        );
        assert_eq!(
            package_candidates(Family::Suse, "VK_LAYER_MESA_device_select"),
            &["Mesa-vulkan-device-select"]
        );
        assert!(package_candidates(Family::Arch, "VK_LAYER_UNKNOWN").is_empty());
    }

    #[test]
    fn distro_detection_uses_release_and_tools() {
        let arch = ["pacman", "pacman-key", "curl"];
        let deb = ["apt-get", "dpkg-deb"];
        let has_arch = |name: &str| arch.contains(&name);
        let has_deb = |name: &str| deb.contains(&name);
        assert_eq!(family_for_env("arch", "", &has_arch), Some(Family::Arch));
        assert_eq!(
            family_for_env("ubuntu", "debian", &has_deb),
            Some(Family::Debian)
        );
        assert_eq!(family_for_env("unknown", "", &|_| false), None);
    }

    #[test]
    #[ignore = "downloads Vulkan layer packages from the configured Arch mirrors"]
    fn arch_packages_install_into_a_temporary_home() {
        if !(tool_exists("pacman-key") && tool_exists("curl")) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        for name in ["VK_LAYER_KHRONOS_validation", "VK_LAYER_MESA_device_select"] {
            install_layer(Family::Arch, name, tmp.path()).unwrap();
        }
        let dirs = [
            tmp.path().join("vulkan/explicit_layer.d"),
            tmp.path().join("vulkan/implicit_layer.d"),
        ];
        let report = vk_layers::scan_in(&dirs, &BTreeMap::new(), &BTreeMap::new());
        let validation = report
            .layers
            .iter()
            .find(|l| l.name == "VK_LAYER_KHRONOS_validation")
            .unwrap();
        assert!(!validation.library_missing);
        assert_eq!(validation.layer_type, "explicit");
        let device = report
            .layers
            .iter()
            .find(|l| l.name == "VK_LAYER_MESA_device_select")
            .unwrap();
        assert!(!device.library_missing);
        assert_eq!(device.layer_type, "implicit");
        assert!(report.conflicts.is_empty());
        if tool_exists("vulkaninfo") {
            let mut command = Command::new("vulkaninfo");
            process::hidden(&mut command);
            command
                .arg("--summary")
                .env("XDG_DATA_HOME", tmp.path())
                .env("VK_INSTANCE_LAYERS", "VK_LAYER_KHRONOS_validation")
                .env("VK_LOADER_DEBUG", "layer");
            let output = run_with_timeout(&mut command, "vulkaninfo", 30).unwrap();
            let text = output_text(&output);
            assert!(
                output.status.success(),
                "vulkaninfo failed: {}",
                last_line(&output)
            );
            assert!(
                text.contains("Insert instance layer \"VK_LAYER_KHRONOS_validation\""),
                "vulkaninfo did not insert the validation layer: {}",
                last_line(&output)
            );
            assert!(
                text.contains("Insert instance layer \"VK_LAYER_MESA_device_select\""),
                "vulkaninfo did not insert the device-select layer: {}",
                last_line(&output)
            );
        }
    }
}
