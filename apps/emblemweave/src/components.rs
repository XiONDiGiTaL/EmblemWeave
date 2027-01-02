//! Feature & Optimization Center: one catalog of every optional enhancement
//! EmblemWeave manages, the hardware capability detector that evaluates it, and
//! the state each component has on disk today.
//!
//! The catalog is the single place where compatibility rules live: a component
//! names the operating systems, GPU families, Vulkan capabilities and driver
//! releases it needs, and `assess` turns those rules plus the detected hardware
//! and the installed files into one status. Nothing here downloads or installs
//! by itself. The installers stay where they were: `upscalers` (AMD, NVIDIA and
//! Intel DLLs), `video_hw` (FFmpeg + D3D11VA runtime) and `engine` (ReShade).
//! The catalog only says which of them a component uses, so one page can start
//! the same jobs the Graphics page starts and never duplicates their logic.
//!
//! Hardware facts come from the Vulkan enumeration in `gpu` (vendor ID, device
//! ID, driver version, API version, extensions, memory heaps), `labb::probe_cpu`
//! and `memory::snapshot`. Marketing names are never the only input: the GPU
//! architecture is read from the PCI device ID, and the XeSS and FSR rules use
//! Vulkan API versions and extensions as well.

use crate::config::Config;
use crate::pages::Page;
use crate::upscalers::Vendor;
use std::collections::BTreeMap;

/// Where a component runs. The launcher has one binary per platform, so the
/// OS check compares against the host it was compiled for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Os {
    Windows,
    Linux,
}

impl Os {
    pub fn label(self) -> &'static str {
        match self {
            Os::Windows => "Windows",
            Os::Linux => "Linux",
        }
    }
}

pub fn host_os() -> Os {
    if cfg!(windows) {
        Os::Windows
    } else {
        Os::Linux
    }
}

/// The sections of the Feature & Optimization Center. Every component belongs
/// to exactly one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    Upscaling,
    FrameGeneration,
    Graphics,
    Video,
    Performance,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::Upscaling,
        Category::FrameGeneration,
        Category::Graphics,
        Category::Video,
        Category::Performance,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Upscaling => "Upscaling & Image Reconstruction",
            Category::FrameGeneration => "Frame Generation",
            Category::Graphics => "Graphics Enhancements & ReShade",
            Category::Video => "Video Playback & Media Decoding",
            Category::Performance => "Performance Enhancements",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Category::Upscaling => {
                "Temporal and spatial upscalers. The runtime feeds them motion vectors, depth, jitter and camera data; a vendor DLL on its own does nothing."
            }
            Category::FrameGeneration => {
                "Generated frames between rendered ones. Each technology is judged on its own hardware, driver and API requirements, not by its upscaler."
            }
            Category::Graphics => {
                "Post-processing layers, shader effects and presets. Visual enhancements can cost frame rate; they are not performance optimizations."
            }
            Category::Video => {
                "The game's cutscenes are AV1. The built-in dav1d decoder needs nothing; these components add the optional FFmpeg path and GPU decode."
            }
            Category::Performance => {
                "Improvements built into EmblemWeave itself. Every switch maps to a key the runtime reads, and the Performance Lab measures before and after."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GpuVendor {
    Amd,
    Nvidia,
    Intel,
    Other,
}

impl GpuVendor {
    /// PCI vendor IDs assigned by PCI-SIG.
    pub fn from_id(id: u32) -> GpuVendor {
        match id {
            0x1002 => GpuVendor::Amd,
            0x10DE => GpuVendor::Nvidia,
            0x8086 => GpuVendor::Intel,
            _ => GpuVendor::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GpuVendor::Amd => "AMD",
            GpuVendor::Nvidia => "NVIDIA",
            GpuVendor::Intel => "Intel",
            GpuVendor::Other => "another vendor",
        }
    }
}

/// The GPU family that decides vendor feature support. It comes from the PCI
/// device ID; the marketing name is only used to separate GeForce RTX cards
/// from GeForce GTX cards, which share Turing device IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Arch {
    AmdRdna4,
    AmdRdna3,
    AmdRdna2,
    AmdRdna1,
    AmdOlder,
    NvidiaBlackwell,
    NvidiaAda,
    NvidiaAmpere,
    NvidiaTuring,
    NvidiaOlder,
    IntelArc,
    IntelIrisXe,
    IntelOther,
    Unknown,
}

impl Arch {
    pub fn label(self) -> &'static str {
        match self {
            Arch::AmdRdna4 => "RDNA 4 (Radeon RX 9000)",
            Arch::AmdRdna3 => "RDNA 3 (Radeon RX 7000)",
            Arch::AmdRdna2 => "RDNA 2 (Radeon RX 6000)",
            Arch::AmdRdna1 => "RDNA (Radeon RX 5000)",
            Arch::AmdOlder => "older or unidentified AMD GPU",
            Arch::NvidiaBlackwell => "Blackwell (GeForce RTX 50)",
            Arch::NvidiaAda => "Ada (GeForce RTX 40)",
            Arch::NvidiaAmpere => "Ampere (GeForce RTX 30)",
            Arch::NvidiaTuring => "Turing (GeForce RTX 20 / GTX 16)",
            Arch::NvidiaOlder => "older or unidentified NVIDIA GPU",
            Arch::IntelArc => "Intel Arc",
            Arch::IntelIrisXe => "Intel Xe / Iris Xe integrated graphics",
            Arch::IntelOther => "older or unidentified Intel GPU",
            Arch::Unknown => "unknown GPU family",
        }
    }

    /// Device-ID ranges for the families the compatibility rules care about.
    /// AMD: Navi 31/32/33 are 0x7440–0x749F, Navi 21–24 are 0x73A0–0x73FF and
    /// 0x7420–0x743F, Navi 48 (RX 9000) is 0x7550 and Navi 44 is 0x7590.
    /// NVIDIA: AD10x (RTX 40) is 0x2680–0x28FF, GA10x (RTX 30) is
    /// 0x2200–0x25FF, TU10x/TU11x (RTX 20, GTX 16) is 0x1E00–0x1FFF and
    /// 0x2180–0x21FF, GB20x (RTX 50) is 0x2B85–0x2FFF.
    /// Intel: DG2/Arc A is 0x5690–0x56FF, Battlemage/Arc B is 0x2000-based
    /// 0xE200–0xE2FF. Xe-LP and Xe-LPG integrated graphics: Tiger Lake/Iris Xe
    /// 0x9A40–0x9AFF, Alder/Raptor Lake 0x4680–0x46FF, Rocket Lake
    /// 0x4C80–0x4CFF, DG1 0x4900–0x49FF, Meteor Lake 0x7D40–0x7DFF, Lunar
    /// Lake 0x6400–0x64FF.
    pub fn from_pci(vendor: GpuVendor, device_id: u32, name: &str) -> Arch {
        let lower = name.to_ascii_lowercase();
        match vendor {
            GpuVendor::Amd => match device_id {
                0x7500..=0x75FF => Arch::AmdRdna4,
                0x7440..=0x749F => Arch::AmdRdna3,
                0x73A0..=0x73FF | 0x7420..=0x743F => Arch::AmdRdna2,
                0x7310..=0x737F => Arch::AmdRdna1,
                _ => Arch::AmdOlder,
            },
            GpuVendor::Nvidia => match device_id {
                0x2B00..=0x2FFF => Arch::NvidiaBlackwell,
                0x2680..=0x28FF => Arch::NvidiaAda,
                0x2200..=0x25FF => Arch::NvidiaAmpere,
                0x1E00..=0x1FFF | 0x2180..=0x21FF => Arch::NvidiaTuring,
                _ => Arch::NvidiaOlder,
            },
            GpuVendor::Intel => match device_id {
                0x5690..=0x56FF | 0xE200..=0xE2FF => Arch::IntelArc,
                0x9A40..=0x9AFF
                | 0x4680..=0x46FF
                | 0x4C80..=0x4CFF
                | 0x4900..=0x49FF
                | 0x7D40..=0x7DFF
                | 0x6400..=0x64FF => Arch::IntelIrisXe,
                _ if lower.contains("arc") => Arch::IntelArc,
                _ if lower.contains("iris") && lower.contains("xe") => Arch::IntelIrisXe,
                _ => Arch::IntelOther,
            },
            GpuVendor::Other => Arch::Unknown,
        }
    }
}

fn parse_vulkan(api: &str) -> (u32, u32, u32) {
    let version = api.trim().rsplit(' ').next().unwrap_or("");
    let mut parts = version.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

fn parse_dotted(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

/// One Vulkan device, reduced to the facts compatibility depends on.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Gpu {
    pub name: String,
    pub vendor: GpuVendor,
    pub vendor_id: u32,
    pub device_id: u32,
    pub arch: Arch,
    pub kind: String,
    pub vram_mb: u64,
    /// The driver string exactly as `gpu` reports it.
    pub driver: String,
    /// Vulkan API version as `gpu` reports it, e.g. `Vulkan 1.3.280`.
    pub api: String,
    /// The same API version parsed as (major, minor, patch).
    pub vulkan: (u32, u32, u32),
    pub extensions: Vec<String>,
    /// True for the adapter the engine will open with the current config.
    pub active: bool,
    /// The driver advertises `VK_KHR_video_decode_av1`.
    pub av1_decode: bool,
}

impl Gpu {
    pub fn from_profile(p: &crate::gpu::Profile, active: bool) -> Gpu {
        let vendor = GpuVendor::from_id(p.vendor_id);
        Gpu {
            name: p.device.name.clone(),
            vendor,
            vendor_id: p.vendor_id,
            device_id: p.device_id,
            arch: Arch::from_pci(vendor, p.device_id, &p.device.name),
            kind: p.device.kind.to_string(),
            vram_mb: p.device.vram_mb,
            driver: p.driver.clone(),
            api: p.api_version.clone(),
            vulkan: parse_vulkan(&p.api_version),
            extensions: p.extensions.clone(),
            active,
            av1_decode: p.device.av1_decode,
        }
    }

    pub fn has_extension(&self, name: &str) -> bool {
        self.extensions.iter().any(|e| e.eq_ignore_ascii_case(name))
    }

    /// GLSL/Vulkan 1.2 or newer.
    pub fn vulkan_at_least(&self, major: u32, minor: u32) -> bool {
        (self.vulkan.0, self.vulkan.1) >= (major, minor)
    }

    /// DLSS Super Resolution needs an RTX card: Turing and newer with RT
    /// cores. GeForce GTX 16 cards share Turing device IDs but lack them.
    pub fn supports_dlss_sr(&self) -> bool {
        if self.vendor != GpuVendor::Nvidia {
            return false;
        }
        match self.arch {
            Arch::NvidiaAmpere | Arch::NvidiaAda | Arch::NvidiaBlackwell => true,
            Arch::NvidiaTuring => self.name.to_ascii_lowercase().contains("rtx"),
            _ => false,
        }
    }
}

/// An AMD Software: Adrenalin Edition release from text like `26.10.1`.
/// AMD releases are numbered 24.x–99.x with a month 1..=12; other numbers (a
/// Vulkan driver version such as `64.13.16`, a Windows display driver version
/// such as `32.0.32031.5009`) are not Adrenalin releases.
pub fn parse_adrenalin(text: &str) -> Option<(u32, u32, u32)> {
    let v = parse_dotted(text)?;
    ((24..=99).contains(&v.0) && (1..=12).contains(&v.1)).then_some(v)
}

/// Read the Adrenalin release of the active AMD GPU. AMD's Vulkan driver
/// string does not carry the Adrenalin release, so Windows reads it from the
/// display driver's registry entry (`RadeonSoftwareVersion`), matched to the
/// adapter name when the machine has more than one AMD entry. The result is
/// read once per adapter name: adapter names are matched against separate
/// registry entries, so one cached answer must not stand for another GPU.
#[cfg(windows)]
fn read_adrenalin(gpu_name: &str) -> Option<(u32, u32, u32)> {
    read_adrenalin_cached(gpu_name, || read_adrenalin_uncached(gpu_name))
}

#[cfg(not(windows))]
fn read_adrenalin(gpu_name: &str) -> Option<(u32, u32, u32)> {
    let _ = gpu_name;
    None
}

/// Cache one registry answer per normalized adapter name. The fetch runs
/// outside the lock so a slow `reg.exe` query cannot block another adapter.
#[cfg(any(windows, test))]
fn read_adrenalin_cached(
    gpu_name: &str,
    fetch: impl FnOnce() -> Option<(u32, u32, u32)>,
) -> Option<(u32, u32, u32)> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Option<(u32, u32, u32)>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = gpu_name.trim().to_ascii_lowercase();
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .copied()
    {
        return hit;
    }
    let value = fetch();
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, value);
    value
}

#[cfg(windows)]
const DISPLAY_CLASS_KEY: &str =
    r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// Run `reg query KEY /s /v NAME` without a console window and return the
/// (subkey, data) pairs.
#[cfg(windows)]
fn reg_values(key: &str, value: &str) -> Option<Vec<(String, String)>> {
    let out = crate::process::new_hidden("reg.exe")
        .args(["query", key, "/s", "/v", value])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_reg_output(
        &String::from_utf8_lossy(&out.stdout),
        value,
    ))
}

#[cfg(windows)]
fn read_adrenalin_uncached(gpu_name: &str) -> Option<(u32, u32, u32)> {
    let versions = reg_values(DISPLAY_CLASS_KEY, "RadeonSoftwareVersion")?;
    if versions.is_empty() {
        return None;
    }
    let descs = reg_values(DISPLAY_CLASS_KEY, "DriverDesc").unwrap_or_default();
    pick_adrenalin(&versions, &descs, gpu_name)
}

/// Pick the Adrenalin release for one adapter from the display-class registry
/// values. `versions` and `descs` are (subkey, value) lists from
/// `RadeonSoftwareVersion` and `DriverDesc`.
#[cfg(any(windows, test))]
fn pick_adrenalin(
    versions: &[(String, String)],
    descs: &[(String, String)],
    gpu_name: &str,
) -> Option<(u32, u32, u32)> {
    let wanted = gpu_name.trim().to_ascii_lowercase();
    for (key, value) in versions {
        let Some(version) = parse_adrenalin(value) else {
            continue;
        };
        let desc = descs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, d)| d.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if !wanted.is_empty()
            && !desc.is_empty()
            && (desc == wanted || wanted.contains(&desc) || desc.contains(&wanted))
        {
            return Some(version);
        }
    }
    // One Radeon Software version on the machine: it belongs to the active AMD GPU.
    let mut parsed: Vec<(u32, u32, u32)> = versions
        .iter()
        .filter_map(|(_, v)| parse_adrenalin(v))
        .collect();
    parsed.sort_unstable();
    parsed.dedup();
    (parsed.len() == 1).then_some(parsed[0])
}

/// Parse `reg query /s /v NAME` output into (subkey, data) pairs. A block
/// starts with a line that begins with `HKEY_`; value lines read
/// `    NAME    REG_SZ    data`.
#[cfg(any(windows, test))]
fn parse_reg_output(text: &str, value: &str) -> Vec<(String, String)> {
    let mut key = String::new();
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("HKEY_") {
            key = line.to_string();
            continue;
        }
        if key.is_empty() || line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        if words.next() != Some(value) {
            continue;
        }
        let _kind = words.next();
        let data = words.collect::<Vec<_>>().join(" ");
        out.push((key.clone(), data));
    }
    out
}

/// The machine the Feature Center evaluates components for.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Hardware {
    pub os: Os,
    pub os_name: String,
    pub arch: &'static str,
    pub gpus: Vec<Gpu>,
    pub active_gpu: Option<usize>,
    pub cpu: String,
    pub cpu_logical: usize,
    pub memory_mb: Option<u64>,
    /// AMD Software: Adrenalin Edition release of the active AMD GPU, from the
    /// display driver entry on Windows. `None` on other vendors and platforms
    /// and when no AMD display driver entry is present.
    pub adrenalin: Option<(u32, u32, u32)>,
}

impl Hardware {
    pub fn active(&self) -> Option<&Gpu> {
        self.active_gpu.and_then(|i| self.gpus.get(i))
    }
}

/// Build a hardware report from enumerated Vulkan profiles. Uses the same
/// active-adapter rule as the Performance Lab, so both pages name the same GPU.
pub fn from_profiles(config: &Config, profiles: &[crate::gpu::Profile]) -> Hardware {
    let active_gpu = crate::labb::active_profile(config, profiles);
    let gpus: Vec<Gpu> = profiles
        .iter()
        .enumerate()
        .map(|(i, p)| Gpu::from_profile(p, Some(i) == active_gpu))
        .collect();
    let adrenalin = active_gpu
        .and_then(|i| gpus.get(i))
        .filter(|g| g.vendor == GpuVendor::Amd)
        .and_then(|g| read_adrenalin(&g.name).or_else(|| parse_adrenalin(&g.driver)));
    let cpu = crate::labb::probe_cpu();
    let memory = crate::memory::snapshot();
    Hardware {
        os: host_os(),
        os_name: crate::labb::os_label(),
        arch: std::env::consts::ARCH,
        gpus,
        active_gpu,
        cpu: cpu.brand,
        cpu_logical: cpu.logical,
        memory_mb: memory.total_mb,
        adrenalin,
    }
}

/// The cached hardware report for the window. `None` while the Vulkan scan
/// (which runs on a worker thread) has not finished its first pass.
pub fn detect(config: &Config) -> Option<Hardware> {
    crate::gpu::cached_profiles().map(|profiles| from_profiles(config, &profiles))
}

/// Enumerate the Vulkan devices now, on the calling thread. Used by
/// `--components` and tests; the window uses `detect` instead so the UI thread
/// never loads the Vulkan loader.
pub fn detect_now(config: &Config) -> Hardware {
    from_profiles(config, &crate::gpu::profiles())
}

/// The installable or configurable facts a component has on disk and in the
/// launch configuration. Kept separate from the evaluator so the rules can be
/// tested with any combination.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileFacts {
    pub ready: bool,
    pub any_present: bool,
    pub mismatched: bool,
    pub verified: usize,
    pub total: usize,
    /// Index into `vendor.releases()` when one complete verified release is
    /// installed; `None` when files are missing, partial or unverified.
    pub release: Option<usize>,
}

impl FileFacts {
    pub fn of(status: &crate::upscalers::VendorStatus) -> FileFacts {
        FileFacts {
            ready: status.ready(),
            any_present: status.any_present(),
            mismatched: !status.mismatched().is_empty(),
            verified: status.verified(),
            total: status.files.len(),
            release: status.release,
        }
    }
}

/// One backend's lines in the last game run's `weavecore.log`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackendRun {
    /// Last line that shows the backend initialised.
    pub ok: Option<String>,
    /// Last line that shows the backend was not used or failed.
    pub problem: Option<String>,
    /// True when `problem` was written after `ok`.
    pub problem_last: bool,
    /// True when `weavecore.log` was written after the installed files of this backend.
    pub fresh: bool,
}

fn short_log_line(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() > 150 {
        let mut out: String = line.chars().take(147).collect();
        out.push_str("...");
        out
    } else {
        line.to_string()
    }
}

impl BackendRun {
    fn saw_ok(&mut self, line: &str) {
        self.ok = Some(short_log_line(line));
        self.problem_last = false;
    }
    fn saw_problem(&mut self, line: &str) {
        self.problem = Some(short_log_line(line));
        self.problem_last = true;
    }
    /// The last game run used this backend, nothing after it reported a
    /// failure, and the log is newer than the installed files.
    pub fn confirmed(&self) -> bool {
        self.fresh && self.ok.is_some() && !(self.problem.is_some() && self.problem_last)
    }
}

/// What the last game run's own log (`weavecore.log` in the run folder) says about
/// the upscaling and frame-generation backends. The runtime writes these lines
/// with the `fsr3`, `xess`, `dlss` and `framegen` tags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunLog {
    pub found: bool,
    /// Age of the log file when it was read.
    pub age_secs: Option<u64>,
    pub fsr: BackendRun,
    pub xess: BackendRun,
    pub dlss: BackendRun,
    pub fsr_fg: BackendRun,
    pub dlss_fg: BackendRun,
}

/// Read the backend lines out of `weavecore.log` text. Split from the file read so
/// tests can use sample logs in the runtime's line format.
pub fn parse_run_log(text: &str) -> RunLog {
    let mut run = RunLog {
        found: !text.trim().is_empty(),
        ..RunLog::default()
    };
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let Some(pos) = line.find("] ") else {
            continue;
        };
        let rest = &line[pos + 2..];
        let Some(colon) = rest.find(": ") else {
            continue;
        };
        let tag = &rest[..colon];
        let msg = rest[colon + 2..].trim();
        let m = msg.to_ascii_lowercase();
        match tag {
            "fsr3" => {
                if m.contains("context made:") {
                    run.fsr.saw_ok(msg);
                } else if m.contains("not available")
                    || m.contains("fsr off")
                    || m.contains("failed")
                    || m.contains("refused")
                    || m.contains("could not")
                    || m.contains("lacks")
                    || m.contains("does not export the fidelityfx api")
                {
                    run.fsr.saw_problem(msg);
                }
            }
            "xess" => {
                if m.contains("initialised in")
                    || m.contains("context made and its pipelines built")
                {
                    run.xess.saw_ok(msg);
                } else if m.contains("xess off")
                    || m.contains("not available")
                    || m.contains("cannot run")
                    || m.contains("lacks")
                    || m.contains("failed")
                    || m.contains("refused")
                {
                    run.xess.saw_problem(msg);
                }
            }
            "dlss" => {
                // The runtime also writes its Frame Generation diagnostics
                // under this tag; those belong to the Frame Generation card.
                if m.starts_with("dlss frame generation off")
                    || m.starts_with("dlss-g unavailable")
                    || m.starts_with("dlss-g state unavailable")
                {
                    run.dlss_fg.saw_problem(msg);
                } else if m.contains("model preset") {
                    run.dlss.saw_ok(msg);
                } else if m.contains("dlss off")
                    || m.contains("not usable")
                    || m.contains("not available")
                    || m.contains("failed")
                    || m.contains("no valid nvidia signature")
                    || m.contains("not loaded")
                    || m.contains("could not run")
                    || m.contains("dlss is not supported")
                    || m.contains("dlss needs streamline from the start")
                {
                    run.dlss.saw_problem(msg);
                }
            }
            "framegen" => {
                if m.starts_with("fsr 3 frame generation on at frame")
                    || m.starts_with("fsr 3 frame generation swapchain")
                {
                    run.fsr_fg.saw_ok(msg);
                } else if m.contains("dlss frame generation available (") && !m.contains("kept off")
                {
                    run.dlss_fg.saw_ok(msg);
                } else if m.contains("frame_gen = fsr3, but")
                    || m.starts_with("fsr 3 frame generation off at frame")
                    || (m.contains("fsr 3 frame generation")
                        && (m.contains("not made")
                            || m.contains("failed")
                            || m.contains("not usable")
                            || m.contains("needs 4 queues")
                            || m.contains("swapchain was not remade")
                            || m.contains("no replacement swapchain functions")))
                {
                    run.fsr_fg.saw_problem(msg);
                } else if m.contains("frame_gen = dlss, but")
                    || m.starts_with("dlss frame generation off")
                    || m.contains("dlss frame generation is not supported")
                    || m.contains("dlss-g unavailable")
                    || m.contains("dlss-g state unavailable")
                    || m.contains("sldlssgsetoptions failed")
                    || m.contains("slreflexsetoptions failed")
                {
                    run.dlss_fg.saw_problem(msg);
                }
            }
            _ => {}
        }
    }
    run
}

fn run_log_path() -> Option<std::path::PathBuf> {
    crate::engine::run_dir().map(|d| d.join("weavecore.log"))
}

/// Read the run folder's `weavecore.log`. A missing or unreadable file is an empty
/// report: nothing is claimed from a log that is not there.
fn read_run_log() -> RunLog {
    let Some(path) = run_log_path() else {
        return RunLog::default();
    };
    let Ok(meta) = std::fs::metadata(&path) else {
        return RunLog::default();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return RunLog::default();
    };
    let mut run = parse_run_log(&text);
    run.age_secs = meta
        .modified()
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .map(|d| d.as_secs());
    run
}

/// True when `weavecore.log` was written after the newest installed pinned file of
/// `vendor` in `root`. An older log describes another set of files, so it does
/// not confirm the current install.
fn log_after_install(
    log: Option<&std::path::Path>,
    root: Option<&std::path::Path>,
    vendor: crate::upscalers::Vendor,
) -> bool {
    let (Some(log), Some(root)) = (log, root) else {
        return false;
    };
    let Ok(log_time) = std::fs::metadata(log).and_then(|m| m.modified()) else {
        return false;
    };
    let dir = root.join(vendor.dir());
    let mut newest: Option<std::time::SystemTime> = None;
    for rel in vendor.releases() {
        for f in rel.files {
            if let Ok(t) = std::fs::metadata(dir.join(f.name)).and_then(|m| m.modified()) {
                newest = Some(newest.map_or(t, |n| n.max(t)));
            }
        }
    }
    newest.is_some_and(|n| log_time >= n)
}

/// Everything the evaluator reads besides the hardware: installed files and
/// the launcher's own selections. `collect` fills it from the live modules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub fsr: FileFacts,
    pub dlss: FileFacts,
    pub dlss_fg: FileFacts,
    pub xess: FileFacts,
    /// The FFmpeg 8.1 movie runtime is installed. This is the same check the
    /// Graphics page's video card uses (`engine::sdk().ffmpeg`).
    pub ffmpeg_runtime: bool,
    pub reshade_installed: bool,
    pub reshade_logged: bool,
    pub re_shade: bool,
    pub upscaling: String,
    pub dlss_upscaler: String,
    pub frame_gen: String,
    pub video_decoder_ffmpeg: bool,
    pub video_hwaccel: bool,
    pub controller: bool,
    pub shader_precompile: bool,
    /// `Some(enabled)` while a game is running and its perf_status.json is
    /// fresh; `None` when no game is running.
    pub live_controller: Option<bool>,
    /// A game is running and its perf_status.json is fresh.
    pub game_running: bool,
    /// Backend lines from the last game run's `weavecore.log`.
    pub log: RunLog,
    /// Components whose last installation attempt failed, with the message.
    pub failures: BTreeMap<String, String>,
}

/// Read the live evidence from the existing modules. Cached files in
/// `upscalers` and `engine` keep repeated calls cheap.
pub fn collect(config: &Config) -> Evidence {
    let files = crate::upscalers::statuses();
    let sdk = crate::engine::sdk();
    let reshade = crate::engine::reshade_status();
    let live = crate::performance::runtime_status();
    let game_running = live.is_some();
    let log_path = run_log_path();
    let upscaler_root = crate::engine::upscalers_dir();
    let mut log = read_run_log();
    let fsr_fresh = log_after_install(
        log_path.as_deref(),
        upscaler_root.as_deref(),
        crate::upscalers::Vendor::Fsr,
    );
    let dlss_fresh = log_after_install(
        log_path.as_deref(),
        upscaler_root.as_deref(),
        crate::upscalers::Vendor::Dlss,
    );
    let xess_fresh = log_after_install(
        log_path.as_deref(),
        upscaler_root.as_deref(),
        crate::upscalers::Vendor::Xess,
    );
    log.fsr.fresh = fsr_fresh;
    log.fsr_fg.fresh = fsr_fresh;
    log.dlss.fresh = dlss_fresh;
    log.dlss_fg.fresh = dlss_fresh;
    log.xess.fresh = xess_fresh;
    Evidence {
        fsr: FileFacts::of(&files.fsr),
        dlss: FileFacts::of(&files.dlss),
        dlss_fg: FileFacts::of(&files.dlss_fg),
        xess: FileFacts::of(&files.xess),
        ffmpeg_runtime: cfg!(windows) && sdk.ffmpeg.is_some(),
        reshade_installed: reshade.installed,
        reshade_logged: reshade.logged,
        re_shade: config.graphics.re_shade,
        upscaling: config.graphics.upscaling.clone(),
        dlss_upscaler: config.graphics.dlss_upscaler.clone(),
        frame_gen: config.graphics.frame_gen.clone(),
        video_decoder_ffmpeg: config
            .graphics
            .video_decoder
            .to_ascii_lowercase()
            .contains("ffmpeg"),
        video_hwaccel: config.graphics.video_hwaccel,
        controller: config.performance.controller,
        shader_precompile: config.graphics.shader_precompile,
        live_controller: live.as_ref().map(|s| s.enabled),
        game_running,
        log,
        failures: BTreeMap::new(),
    }
}

/// The GPU rule a component declares. All vendor and driver assumptions are
/// defined here and in the catalog, never in the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GpuRule {
    /// No GPU capability gate (native runtime features).
    Native,
    /// Spatial upscalers compiled into the engine.
    SpatialUpscaling,
    /// FidelityFX upscaling: FSR Upscaling 4.1.2 on RDNA 2/3/4 with
    /// Adrenalin 26.10.1 or later, FSR 3.1.6 on other Vulkan 1.2 GPUs.
    FsrUpscaling,
    /// FSR 3.1 Frame Generation: Radeon RX 5000 (RDNA) or equivalent.
    FsrFrameGen,
    /// DLSS Super Resolution: GeForce RTX 20 series or newer.
    DlssUpscaling,
    /// DLSS Frame Generation: GeForce RTX 40 series or newer.
    DlssFrameGen,
    /// XeSS Super Resolution: Intel Iris Xe / Arc, or another vendor's GPU
    /// with the Vulkan features XeSS asks for.
    XessUpscaling,
    /// ReShade Vulkan layer: any Vulkan GPU.
    Reshade,
    /// FFmpeg + D3D11VA movie runtime: any GPU, AV1 decode optional.
    VideoDecode,
}

/// How the launcher installs or configures a component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The existing pinned vendor-file job (`jobs::upscalers`).
    Upscaler(Vendor),
    /// The existing pinned FFmpeg/D3D11VA job (`jobs::video_runtime`).
    VideoRuntime,
    /// ReShade: the official setup on Windows, an installed layer on Linux.
    Reshade,
    /// Built into EmblemWeave; configured through its settings page.
    Native,
    /// No working implementation in EmblemWeave.
    None,
}

/// How far the EmblemWeave integration of a component has come. Reported in
/// the details so nobody reads "installed" as "works in game".
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// The runtime loads and uses it; the launcher manages its files.
    RuntimeIntegrated,
    /// The runtime reads files the launcher manages; verified separately.
    LauncherManaged,
    /// Present in the catalog for an honest answer, but not integrated.
    NotIntegrated,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::RuntimeIntegrated => "Runtime integration implemented",
            Stage::LauncherManaged => "Launcher-managed files",
            Stage::NotIntegrated => "Not integrated in EmblemWeave",
        }
    }
}

/// Where the component is switched on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Control {
    Graphics,
    Performance,
    None,
}

impl Control {
    pub fn page(self) -> Option<Page> {
        match self {
            Control::Graphics => Some(Page::Graphics),
            Control::Performance => Some(Page::Performance),
            Control::None => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Control::Graphics => "Configure in Graphics",
            Control::Performance => "Configure in Performance",
            Control::None => "",
        }
    }
}

/// The launcher switch a component card shows. The manifest owns which switch
/// belongs to which component, so the page does not match on ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    None,
    LoadReshade,
    PerformanceController,
    ShaderPrecompile,
}

/// One component's manifest. Every field is data: the evaluator and the page
/// read it instead of repeating a compatibility assumption.
#[derive(Clone, Copy, Debug)]
pub struct Component {
    pub id: &'static str,
    pub name: &'static str,
    pub category: Category,
    /// One plain sentence for the card.
    pub summary: &'static str,
    /// Technical detail, expanded on request.
    pub details: &'static str,
    pub publisher: &'static str,
    /// Authoritative download source (or "built in").
    pub source: &'static str,
    pub license: &'static str,
    pub os: &'static [Os],
    pub gpu: GpuRule,
    /// The requirement in one line, shown in details.
    pub requires: &'static str,
    /// What this project has actually verified, in one line.
    pub validated: &'static str,
    pub depends: &'static [&'static str],
    pub conflicts: &'static [&'static str],
    pub action: Action,
    pub stage: Stage,
    /// The package version offered today.
    pub version: &'static str,
    pub control: Control,
    /// The configuration switch shown on the card, when the component has one.
    pub switch: Switch,
    /// Why the component is not integrated; empty when it is.
    pub unavailable: &'static str,
}

const WINDOWS: &[Os] = &[Os::Windows];
const ANY_OS: &[Os] = &[Os::Windows, Os::Linux];

/// The catalog. Order inside a category is the order the page shows.
pub const CATALOG: &[Component] = &[
    Component {
        id: "fsr-upscaling",
        name: "AMD FSR Upscaling",
        category: Category::Upscaling,
        summary: "AMD's FidelityFX temporal upscaler: FSR Upscaling 4.1.2 on supported Radeon GPUs, FSR 3.1.6 on other Vulkan GPUs.",
        details: "The runtime loads AMD's signed FidelityFX DLLs at run time from upscalers\\fsr: the SDK 2.4.0 loader pair (amd_fidelityfx_loader_vk.dll and amd_fidelityfx_upscaler_vk.dll) for FSR Upscaling 4.1.2, which falls back to FSR 3.1.6 on GPUs and drivers AMD does not list, and amd_fidelityfx_vk.dll from SDK 1.1.4 for FSR 3.1 Frame Generation. The loader selects the provider generation. The runtime's temporal pass supplies colour, depth, motion vectors, jitter and camera data, so the DLL alone does not enable upscaling: choose FSR 4.1.2 or FSR 3.1 in Graphics or the F1 Upscaling tab.",
        publisher: "AMD (GPUOpen)",
        source: "AMD FidelityFX SDK v2.4.0 and v1.1.4 signed DLLs, github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK",
        license: "AMD FidelityFX SDK licence. The DLLs are not redistributed with EmblemWeave; the launcher fetches them from AMD's public repository and checks pinned SHA-256 digests.",
        os: WINDOWS,
        gpu: GpuRule::FsrUpscaling,
        requires: "Windows x64, Vulkan 1.2. FSR Upscaling 4.1.2: Radeon RX 9000/7000/6000 (RDNA 4/3/2) or select Ryzen AI processors, and AMD Software: Adrenalin Edition 26.10.1 or later for the Vulkan path. Other GPUs receive FSR 3.1.6 from the FidelityFX API.",
        validated: "FSR Upscaling 4.1.2 verified on an RX 7900 XT with Adrenalin 26.10.1 (FidelityFX SDK 2.4 Vulkan). Other Radeon generations are not yet run in this project.",
        depends: &[],
        conflicts: &[],
        action: Action::Upscaler(Vendor::Fsr),
        stage: Stage::RuntimeIntegrated,
        version: "FidelityFX SDK 2.4.0 + 1.1.4 (3 DLLs)",
        switch: Switch::None,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "dlss-upscaling",
        name: "NVIDIA DLSS Super Resolution",
        category: Category::Upscaling,
        summary: "NVIDIA's temporal upscaler and DLAA through Streamline on GeForce RTX GPUs.",
        details: "Streamline 2.14.16 files in upscalers\\streamline (sl.interposer.dll, sl.common.dll, sl.dlss.dll, nvngx_dlss.dll). When DLSS or DLAA starts, Streamline owns instance, device and swapchain creation; the runtime feeds it colour, depth, motion vectors and jitter and takes its output before the tone map. Choose DLSS or DLAA in Graphics or the F1 Upscaling tab.",
        publisher: "NVIDIA",
        source: "NVIDIA Streamline SDK v2.14.16 release archive (github.com/NVIDIA-RTX/Streamline), pinned SHA-256",
        license: "NVIDIA Streamline SDK licence. The DLLs are not redistributed with EmblemWeave; the launcher fetches the official archive and checks pinned SHA-256 digests.",
        os: WINDOWS,
        gpu: GpuRule::DlssUpscaling,
        requires: "Windows x64, Vulkan 1.2, NVIDIA GeForce RTX 20 series or newer (RTX 20/30/40/50). GeForce GTX 10 and GTX 16 cards do not support DLSS.",
        validated: "Integrated through Streamline; not yet verified on this project's NVIDIA hardware.",
        depends: &[],
        conflicts: &[],
        action: Action::Upscaler(Vendor::Dlss),
        stage: Stage::RuntimeIntegrated,
        version: "Streamline 2.14.16 (4 DLLs)",
        switch: Switch::None,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "xess-upscaling",
        name: "Intel XeSS Super Resolution",
        category: Category::Upscaling,
        summary: "Intel's temporal upscaler: XMX on Intel Arc, DP4a on Intel Iris Xe and other vendors' GPUs.",
        details: "libxess.dll from XeSS SDK 3.0.2 in upscalers\\xess, with the Microsoft Visual C++ 2015-2022 runtime 14.40 or newer. XeSS is not Intel-only: its cross-vendor path runs on other vendors' GPUs through DP4a. The runtime asks libxess which Vulkan instance and device extensions it needs at device creation; if the GPU or driver lacks any, the game keeps its own upscaler and logs why. Choose XeSS in Graphics or the F1 Upscaling tab.",
        publisher: "Intel",
        source: "Intel XeSS SDK v3.0.2 release (github.com/intel/xess), pinned SHA-256",
        license: "Intel Simplified Software License. The DLL is not redistributed with EmblemWeave; the launcher fetches it from Intel's public repository and checks the pinned SHA-256 digest.",
        os: WINDOWS,
        gpu: GpuRule::XessUpscaling,
        requires: "Windows x64, Vulkan 1.1. Intel Iris Xe or Intel Arc, or another vendor's GPU with shaderIntegerDotProduct, shaderStorageReadWithoutFormat and VK_EXT_mutable_descriptor_type; DP4a is recommended.",
        validated: "Integrated through libxess 3.0.2; not yet verified on this project's hardware. XeSS runs through its XMX or DP4a path depending on the GPU.",
        depends: &[],
        conflicts: &[],
        action: Action::Upscaler(Vendor::Xess),
        stage: Stage::RuntimeIntegrated,
        version: "XeSS SDK 3.0.2 (1 DLL)",
        switch: Switch::None,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "native-spatial",
        name: "Spatial upscalers (built in)",
        category: Category::Upscaling,
        summary: "FSR 1.0, NVIDIA Image Scaling and MAKO spatial upscaling compiled into the engine; no download, any Vulkan GPU.",
        details: "AMD FSR 1.0, NVIDIA Image Scaling 1.0.3 (up to 2x per side; FSR 1 beyond that) and the MAKO spatial scaler (one dispatch, any scale). They need no vendor DLLs and no motion vectors, and work on Windows and the native Linux runtime. Choose one in Graphics or the F1 Upscaling tab; FSR 1.0 is the runtime's fallback when a selected vendor DLL is missing.",
        publisher: "EmblemWeave runtime",
        source: "Built in. Nothing is downloaded.",
        license: "GPL-3.0-or-later (engine); the FSR 1.0 and NVIDIA Image Scaling shaders keep their upstream licences, MAKO is adapted from the MAKO layer (GPL-3.0-or-later).",
        os: ANY_OS,
        gpu: GpuRule::SpatialUpscaling,
        requires: "Any Vulkan GPU. Windows x64 or the native Linux runtime.",
        validated: "Compiled into both Windows and Linux builds; FSR 1.0 is the fallback when a vendor upscaler's files are absent.",
        depends: &[],
        conflicts: &[],
        action: Action::Native,
        stage: Stage::RuntimeIntegrated,
        version: "Built in",
        switch: Switch::None,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "fsr-framegen",
        name: "AMD FSR 3 Frame Generation",
        category: Category::FrameGeneration,
        summary: "Inserts an interpolated frame between rendered frames through the FidelityFX Vulkan API.",
        details: "FSR 3.1 Frame Generation from amd_fidelityfx_vk.dll (FidelityFX SDK 1.1.4), part of the same download as FSR Upscaling. It consumes the camera motion field the temporal pass builds from the G-buffer and presents generated frames between the rendered ones; choose FSR 3 Frame Generation in Graphics or the F1 menu. AMD FSR Frame Generation 4 (SDK 2.4, Radeon RX 9000) is not integrated: the runtime loads the v1.1.4 provider for frame generation. Generated frames add latency and can show artifacts around fast motion, UI edges and disocclusion; pair the mode with a frame cap you can hold.",
        publisher: "AMD (GPUOpen)",
        source: "AMD FidelityFX SDK v1.1.4 signed DLL, github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK (same package as FSR Upscaling)",
        license: "AMD FidelityFX SDK licence. Not redistributed; fetched from AMD's public repository with a pinned SHA-256 digest.",
        os: WINDOWS,
        gpu: GpuRule::FsrFrameGen,
        requires: "Windows x64, Vulkan 1.2, Radeon RX 5000 series (RDNA) or newer, or an equivalent Vulkan GPU with typed UAV load and R16G16B16A16_UNORM support. The FSR Upscaling package supplies the DLL.",
        validated: "FSR 3.1 Frame Generation validated on an RX 7900 XT (Adrenalin 26.10.1, FidelityFX SDK 1.1.4): 60 rendered fps presented as 120 fps at 2560 x 1440. Other AMD GPUs and drivers are not yet run; other vendors are not officially listed.",
        depends: &["fsr-upscaling"],
        conflicts: &["dlss-framegen"],
        action: Action::Upscaler(Vendor::Fsr),
        stage: Stage::RuntimeIntegrated,
        version: "FidelityFX SDK 1.1.4 (amd_fidelityfx_vk.dll)",
        switch: Switch::None,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "dlss-framegen",
        name: "NVIDIA DLSS Frame Generation",
        category: Category::FrameGeneration,
        summary: "Streamline frame generation on GeForce RTX 40 and 50 series GPUs.",
        details: "Adds sl.dlss_g.dll, sl.reflex.dll, sl.pcl.dll, nvngx_dlssg.dll and NvLowLatencyVk.dll next to the four DLSS files in upscalers\\streamline; the download includes all nine. It needs hardware-accelerated GPU scheduling in Windows and an RTX 40 class GPU. Choose DLSS Frame Generation in Graphics or the F1 menu. Generated frames add latency; pair the mode with a frame cap you can hold.",
        publisher: "NVIDIA",
        source: "NVIDIA Streamline SDK v2.14.16 release archive (github.com/NVIDIA-RTX/Streamline), pinned SHA-256",
        license: "NVIDIA Streamline SDK licence. Not redistributed; fetched from the official archive with pinned SHA-256 digests.",
        os: WINDOWS,
        gpu: GpuRule::DlssFrameGen,
        requires: "Windows 11 x64, Vulkan 1.2, NVIDIA GeForce RTX 40 series (Ada) or newer, hardware-accelerated GPU scheduling enabled.",
        validated: "Implemented in the runtime; untested on this project's hardware (needs an RTX 40 class GPU).",
        depends: &["dlss-upscaling"],
        conflicts: &["fsr-framegen"],
        action: Action::Upscaler(Vendor::DlssFg),
        stage: Stage::RuntimeIntegrated,
        version: "Streamline 2.14.16 (9 DLLs with DLSS)",
        switch: Switch::None,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "xess-framegen",
        name: "Intel XeSS Frame Generation",
        category: Category::FrameGeneration,
        summary: "Not available in EmblemWeave: XeSS Frame Generation needs DirectX 12 and is not integrated.",
        details: "XeSS Frame Generation is a separate SDK capability from XeSS Super Resolution. It needs Intel XMX hardware (or, in current SDKs, DirectX 12 on some other GPUs) and hooks the DirectX 12 swapchain. The EmblemWeave runtime renders with Vulkan and has no XeSS Frame Generation integration, inputs or validation. This entry exists so the Feature Center gives an explicit answer instead of hiding the technology.",
        publisher: "Intel",
        source: "No package. Not integrated.",
        license: "Intel Simplified Software License (XeSS SDK); nothing is downloaded.",
        os: ANY_OS,
        gpu: GpuRule::Native,
        requires: "Intel Arc (XMX) and DirectX 12; EmblemWeave renders with Vulkan.",
        validated: "Not integrated. No runtime code, configuration or test exists for it in EmblemWeave.",
        depends: &[],
        conflicts: &[],
        action: Action::None,
        stage: Stage::NotIntegrated,
        version: "Not available",
        switch: Switch::None,
        control: Control::None,
        unavailable: "XeSS Frame Generation is a DirectX 12 swapchain feature; EmblemWeave renders with Vulkan and has no integration for it. No package is offered and nothing is downloaded.",
    },
    Component {
        id: "reshade",
        name: "ReShade",
        category: Category::Graphics,
        summary: "Post-processing layer for ReShade effects and presets: shader folders, ReShade.ini and the F3/F4 preset hotkeys.",
        details: "Windows: the launcher downloads the current ReShade full add-on setup from reshade.me and runs its Vulkan install for this build's weavecore.exe; you review the effects in the setup program, then the Load ReShade switch keeps this build on its allow-list. Shader effects, shader folders and presets are managed on the Graphics page (Add-on effects and presets), including native effects and ReShade.ini presets. Linux: the layer is provided by your distribution or ReShade's Linux build as an implicit Vulkan layer; EmblemWeave only switches it on or off for this game process. ReShade effects are visual enhancements: many cost frame rate, and depth-based effects depend on the depth buffer the engine exposes.",
        publisher: "ReShade (crosire)",
        source: "reshade.me official full add-on setup (Windows); distribution layer on Linux",
        license: "ReShade licence (zlib-style). Shader packs and presets keep their own licences; EmblemWeave does not bundle ReShade.",
        os: ANY_OS,
        gpu: GpuRule::Reshade,
        requires: "Any Vulkan GPU. Windows: the official setup runs with administrator approval for %ProgramData%\\ReShade. Linux: an installed implicit layer (reshade.json with its library present).",
        validated: "Layer, allow-list, overlay and the Load ReShade switch verified with ReShade 6.8.0 (Vulkan) on this build. Individual shader packs and depth-based effects are the user's choice and are not validated by the project.",
        depends: &[],
        conflicts: &[],
        action: Action::Reshade,
        stage: Stage::RuntimeIntegrated,
        version: "Latest ReShade full add-on setup (fetched at install time)",
        switch: Switch::LoadReshade,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "video-decoder",
        name: "Hardware movie decode (FFmpeg + D3D11VA)",
        category: Category::Video,
        summary: "Optional FFmpeg 8.1 runtime that decodes the game's AV1 cutscenes on the GPU through D3D11VA; dav1d stays the built-in default.",
        details: "The release ships the FFmpeg 8.1 shared DLLs in upscalers\\ffmpeg. This component is the pinned D3D11VA runtime (about 97 MB): the launcher downloads it from the project's pinned release commit into upscalers\\ffmpeg, verifies every SHA-256 and stages the files. The engine uses it when Graphics selects FFmpeg (libavcodec) with hardware decode; the launcher's AV1 capability check reads VK_KHR_video_decode_av1 from the selected GPU. Without AV1 decode (or if D3D11VA refuses a movie) FFmpeg falls back to its bundled libdav1d on the CPU, and the engine logs the switch. Timing of the hardware path is not yet measured in game.",
        publisher: "FFmpeg project (pinned shared build)",
        source: "Pinned EmblemWeave release commit (video_hw::FILES), fetched over HTTPS with pinned SHA-256 digests",
        license: "GPL-3.0-or-later (FFmpeg 8.1 shared build). The runtime is downloaded from the project's pinned commit, not from third-party mirrors.",
        os: WINDOWS,
        gpu: GpuRule::VideoDecode,
        requires: "Windows x64. Any GPU; a GPU and driver that advertise VK_KHR_video_decode_av1 enable the D3D11VA fast path, other GPUs fall back to CPU libdav1d.",
        validated: "FFmpeg 8.1 (libavcodec 62, libavutil 60, swresample 6) decoded raw and movie-shaped AV1 packets in software and D3D11VA modes on an RX 7900 XT (Adrenalin 26.10.1). In-game cutscene timing is not measured.",
        depends: &[],
        conflicts: &[],
        action: Action::VideoRuntime,
        stage: Stage::LauncherManaged,
        version: "FFmpeg 8.1 (D3D11VA runtime, 3 DLLs + notes)",
        switch: Switch::None,
        control: Control::Graphics,
        unavailable: "",
    },
    Component {
        id: "adaptive-controller",
        name: "Adaptive Performance Controller",
        category: Category::Performance,
        summary: "The runtime's pressure controller: classifies the frame-time bottleneck and steadies the frame rate within the limits set on the Performance page.",
        details: "Maps to perf.enabled, perf.mode, perf.target_fps, perf.stability, perf.scene_profiles and perf.adaptive_mip in emblemweave.ini. The controller reports its bottleneck, adjustments and spike count in perf_status.json; the Performance page explains each mode and the Performance Lab records before-and-after runs. It adds no synchronization to the frame loop and changes no visual setting beyond the mip-bias range you allow.",
        publisher: "EmblemWeave runtime",
        source: "Built in. Nothing is downloaded.",
        license: "GPL-3.0-or-later (engine).",
        os: ANY_OS,
        gpu: GpuRule::Native,
        requires: "Any Vulkan GPU. The runtime reports whether the controller is enabled in perf_status.json while the game runs.",
        validated: "The runtime writes its state and measurements to perf_status.json; the Performance Lab records repeatable runs on this machine.",
        depends: &[],
        conflicts: &[],
        action: Action::Native,
        stage: Stage::RuntimeIntegrated,
        version: "Built in",
        switch: Switch::PerformanceController,
        control: Control::Performance,
        unavailable: "",
    },
    Component {
        id: "shader-cache",
        name: "Shader precompilation and pipeline cache",
        category: Category::Performance,
        summary: "Compiles shaders before play and reuses the pipeline cache to avoid first-use shader hitches.",
        details: "When shader precompilation is on, the launcher and runtime translate shaders before the game starts instead of on first use. The pipeline cache lives in the game folder and is inspected, backed up and compared on the Performance Lab page. This is a native EmblemWeave mechanism: nothing is downloaded and no system setting is touched.",
        publisher: "EmblemWeave runtime",
        source: "Built in. Nothing is downloaded.",
        license: "GPL-3.0-or-later (engine).",
        os: ANY_OS,
        gpu: GpuRule::Native,
        requires: "Any Vulkan GPU. A build of the game with a shader cache (the launcher prepares it on first start).",
        validated: "Native launcher and runtime mechanism; the Performance Lab reports cache coverage and the shader backlog while the game runs.",
        depends: &[],
        conflicts: &[],
        action: Action::Native,
        stage: Stage::RuntimeIntegrated,
        version: "Built in",
        switch: Switch::ShaderPrecompile,
        control: Control::Graphics,
        unavailable: "",
    },
];

pub fn find(id: &str) -> Option<&'static Component> {
    CATALOG.iter().find(|c| c.id == id)
}

/// The official releases offered for a component, newest first. Empty for
/// built-in components and components without a versioned package.
pub fn releases_of(spec: &Component) -> &'static [crate::upscalers::Release] {
    match spec.action {
        Action::Upscaler(vendor) => vendor.releases(),
        _ => &[],
    }
}

/// The background job that installs one release of a component, when the
/// launcher owns the files. Video playback has one pinned runtime, so the
/// release index is ignored there.
pub fn install_job(spec: &Component, release: usize) -> Option<crate::jobs::JobKind> {
    match spec.action {
        Action::Upscaler(vendor) => Some(crate::jobs::JobKind::Upscalers { vendor, release }),
        Action::VideoRuntime => Some(crate::jobs::JobKind::VideoRuntime),
        _ => None,
    }
}

/// Remove the launcher-installed files of one component. Only files whose name
/// is in the pinned package and whose SHA-256 matches it are deleted; a file
/// with other contents (another version, a player's own file) stays in place.
/// Returns `None` for components whose files the launcher does not own.
pub fn remove(spec: &Component) -> Option<Result<String, String>> {
    let text = |removed: usize, kept: usize| match (removed, kept) {
        (0, 0) => format!(
            "{}: no installed pinned files were found to remove.",
            spec.name
        ),
        (n, 0) => format!(
            "{}: removed {n} verified file{} from the launcher's folder.",
            spec.name,
            if n == 1 { "" } else { "s" }
        ),
        (n, k) => format!(
            "{}: removed {n} verified file{}; left {k} file{} with different contents in place.",
            spec.name,
            if n == 1 { "" } else { "s" },
            if k == 1 { "" } else { "s" }
        ),
    };
    match spec.action {
        Action::Upscaler(vendor) => {
            Some(crate::upscalers::remove_pinned(vendor).map(|r| text(r.removed, r.kept)))
        }
        Action::VideoRuntime => {
            Some(crate::video_hw::remove_runtime().map(|r| text(r.removed, r.kept)))
        }
        _ => None,
    }
}

/// The compatibility status of one component on one machine. This is the full
/// list the Feature Center can show; every value is produced by `assess`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// All known requirements are satisfied; the component can be installed.
    Compatible,
    /// Files are present and hash-verified; it is not selected for use.
    Installed,
    /// Files are present and it is selected in the launcher's configuration.
    Enabled,
    /// Runtime confirmed it is in use.
    Active,
    /// Hardware or platform cannot support it.
    NotApplicable,
    /// Hardware may support it, but the current renderer, API, driver or game
    /// integration does not.
    UnsupportedConfiguration,
    /// A specific driver requirement is unmet. Where the package has a
    /// documented fallback for older drivers (FSR 3.1.6), it still installs.
    DriverUpdateRequired,
    /// No approved compatible package is available.
    Unavailable,
    /// The last installation did not complete.
    InstallationFailed,
    /// Installed files do not match the pinned hashes.
    VerificationFailed,
    /// A newer or more complete package than the installed files is offered.
    UpdateAvailable,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Compatible => "Compatible",
            Status::Installed => "Installed",
            Status::Enabled => "Enabled",
            Status::Active => "Active",
            Status::NotApplicable => "Not applicable",
            Status::UnsupportedConfiguration => "Unsupported configuration",
            Status::DriverUpdateRequired => "Driver update required",
            Status::Unavailable => "Unavailable",
            Status::InstallationFailed => "Installation failed",
            Status::VerificationFailed => "Verification failed",
            Status::UpdateAvailable => "Update available",
        }
    }

    /// Whether the component is in a state where installing or repairing files
    /// makes sense.
    pub fn installable(self) -> bool {
        matches!(
            self,
            Status::Compatible
                | Status::Installed
                | Status::Enabled
                | Status::Active
                | Status::UpdateAvailable
                | Status::VerificationFailed
                | Status::InstallationFailed
                | Status::DriverUpdateRequired
        )
    }
}

/// The evaluator's answer for one component.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Assessment {
    pub id: &'static str,
    pub name: &'static str,
    pub category: Category,
    pub status: Status,
    pub installed: bool,
    pub enabled: bool,
    pub active: bool,
    pub installed_version: Option<String>,
    /// Index into the component's release list when a complete verified
    /// release is installed (`None` for built-ins and other components).
    pub installed_release: Option<usize>,
    pub available_version: String,
    /// What the status means now, in plain words.
    pub reason: String,
    /// The hardware verdict behind it (compatibility finding).
    pub requirement: String,
    /// What the runtime confirms (or does not confirm yet).
    pub runtime: String,
}

/// The verdict of one GPU rule.
enum Verdict {
    Ready(String),
    NotApplicable(String),
    Unsupported(String),
    DriverUpdate(String),
}

/// AMD's Vulkan FSR 4.1 path: Radeon RX 9000/7000/6000 (RDNA 4/3/2) with Adrenalin
/// 26.10.1 or later. Shared by the component verdict and the Graphics page's note.
const FSR4_MIN_ADRENALIN: (u32, u32, u32) = (26, 10, 1);

fn fsr4_listed_gpu(gpu: &Gpu) -> bool {
    gpu.vendor == GpuVendor::Amd
        && matches!(gpu.arch, Arch::AmdRdna4 | Arch::AmdRdna3 | Arch::AmdRdna2)
}

fn fsr_upscaling(gpu: &Gpu, adrenalin: Option<(u32, u32, u32)>) -> Verdict {
    if !gpu.vulkan_at_least(1, 2) {
        return Verdict::Unsupported(format!(
            "FSR Upscaling needs a Vulkan 1.2 device; this driver reports {}.",
            gpu.api
        ));
    }
    if fsr4_listed_gpu(gpu) {
        let arch = gpu.arch.label();
        match adrenalin {
            Some(v) if v >= FSR4_MIN_ADRENALIN => Verdict::Ready(format!(
                "FSR Upscaling 4.1.2 is officially supported on this {arch} GPU, and AMD Software: Adrenalin Edition {}.{}.{} meets AMD's 26.10.1 requirement for the Vulkan FSR 4.1 path.",
                v.0, v.1, v.2
            )),
            Some(v) => Verdict::DriverUpdate(format!(
                "FSR Upscaling 4.1.2 on Vulkan needs AMD Software: Adrenalin Edition 26.10.1 or later; the detected Adrenalin release is {}.{}.{}. The FidelityFX API selects FSR 3.1.6 instead of 4.1.2: installing now sets up FSR 3.1.6, and updating the driver enables 4.1.2.",
                v.0, v.1, v.2
            )),
            None => Verdict::Ready(format!(
                "FSR Upscaling 4.1.2 is officially supported on this {arch} GPU. It needs AMD Software: Adrenalin Edition 26.10.1 or later for the Vulkan FSR 4.1 path; no Adrenalin release was detected (the Vulkan driver string is {}), so the FidelityFX API selects FSR 3.1.6 if the installed driver is older.",
                gpu.driver
            )),
        }
    } else if gpu.vendor == GpuVendor::Amd {
        Verdict::Ready(format!(
            "AMD lists FSR Upscaling 4.1.2 for Radeon RX 9000/7000/6000 (RDNA 4/3/2) and select Ryzen AI processors only; the FidelityFX API selects FSR 3.1.6 on this {} GPU. FSR 3.1.6 needs typed UAV load and R16G16B16A16_UNORM support (Radeon RX 590 or newer or equivalent).",
            gpu.arch.label()
        ))
    } else {
        Verdict::Ready(format!(
            "AMD lists FSR Upscaling 4.1.2 for Radeon RX 9000/7000/6000 and select Ryzen AI processors only. On this {} GPU the FidelityFX API selects FSR 3.1.6; AMD does not list other vendors for FSR.",
            gpu.vendor.label()
        ))
    }
}

/// A Graphics-page warning when FSR 4.1.2 is selected on hardware AMD does not
/// list for it, or on an Adrenalin release older than its Vulkan path needs.
/// `None` leaves the provider query to the runtime (supported Radeon, or a
/// driver release that could not be read). The user's selection is never changed.
pub fn fsr4_hardware_note(gpu: &Gpu, adrenalin: Option<(u32, u32, u32)>) -> Option<String> {
    if fsr4_listed_gpu(gpu) {
        return match adrenalin {
            Some(v) if v < FSR4_MIN_ADRENALIN => Some(format!(
                "FSR 4.1.2 needs AMD Software: Adrenalin Edition 26.10.1 or later for the Vulkan path; this PC reports {}.{}.{}. The runtime asks the FidelityFX provider and uses FSR 3.1.6 until the driver is updated; your FSR 4.1.2 selection is kept.",
                v.0, v.1, v.2
            )),
            _ => None,
        };
    }
    let reason = match gpu.vendor {
        GpuVendor::Amd => format!("this GPU is {}", gpu.arch.label()),
        _ => format!("the active GPU is {} ({})", gpu.name, gpu.vendor.label()),
    };
    Some(format!(
        "AMD lists FSR 4.1.2 for Radeon RX 9000/7000/6000 (RDNA 4/3/2) and select Ryzen AI processors; {reason}. The runtime asks the FidelityFX provider on the next start and uses FSR 3.1.6 where FSR 4.1.2 is not offered; your FSR 4.1.2 selection is kept."
    ))
}

/// The same warning for the adapter the Graphics configuration selects.
pub fn fsr4_gpu_note(
    graphics: &crate::config::Graphics,
    profiles: &[crate::gpu::Profile],
) -> Option<String> {
    let active = crate::labb::active_profile_for(&graphics.gpu, profiles)?;
    let p = profiles.get(active)?;
    let gpu = Gpu::from_profile(p, true);
    let adrenalin = if gpu.vendor == GpuVendor::Amd {
        read_adrenalin(&gpu.name).or_else(|| parse_adrenalin(&gpu.driver))
    } else {
        None
    };
    fsr4_hardware_note(&gpu, adrenalin)
}

fn fsr_framegen(gpu: &Gpu) -> Verdict {
    if !gpu.vulkan_at_least(1, 2) {
        return Verdict::Unsupported(format!(
            "FSR 3 Frame Generation needs a Vulkan 1.2 device; this driver reports {}.",
            gpu.api
        ));
    }
    let listed = match gpu.vendor {
        GpuVendor::Amd => matches!(
            gpu.arch,
            Arch::AmdRdna1 | Arch::AmdRdna2 | Arch::AmdRdna3 | Arch::AmdRdna4
        ),
        GpuVendor::Nvidia => matches!(
            gpu.arch,
            Arch::NvidiaTuring | Arch::NvidiaAmpere | Arch::NvidiaAda | Arch::NvidiaBlackwell
        ),
        GpuVendor::Intel => matches!(gpu.arch, Arch::IntelArc | Arch::IntelIrisXe),
        GpuVendor::Other => false,
    };
    if !listed {
        return match gpu.vendor {
            GpuVendor::Amd => Verdict::Unsupported(format!(
                "FSR 3 Frame Generation needs a Radeon RX 5000 series (RDNA) or newer GPU; this AMD GPU ({}) is older or not identified.",
                gpu.arch.label()
            )),
            _ => Verdict::Unsupported(format!(
                "FSR 3 Frame Generation needs a Radeon RX 5000 series GPU or an equivalent Vulkan 1.2 GPU with typed UAV load and R16G16B16A16_UNORM support; EmblemWeave cannot confirm this device ({}).",
                gpu.name
            )),
        };
    }
    if gpu.vendor == GpuVendor::Amd {
        Verdict::Ready(format!(
            "FSR 3.1 Frame Generation is implemented for this {} GPU (Radeon RX 5000 series or newer). It consumes the camera motion field the temporal pass builds.",
            gpu.arch.label()
        ))
    } else {
        Verdict::Ready(format!(
            "FSR 3.1 Frame Generation runs through the FidelityFX Vulkan API on this {} GPU. AMD lists the feature for Radeon RX 5000 series and newer or equivalent; other vendors are not officially listed.",
            gpu.vendor.label()
        ))
    }
}

fn dlss_upscaling(gpu: &Gpu) -> Verdict {
    if gpu.vendor != GpuVendor::Nvidia {
        return Verdict::NotApplicable(format!(
            "NVIDIA DLSS needs a GeForce RTX 20 series or newer GPU. The active GPU is {} ({}).",
            gpu.name,
            gpu.vendor.label()
        ));
    }
    if !gpu.supports_dlss_sr() {
        return Verdict::NotApplicable(format!(
            "DLSS Super Resolution needs a GeForce RTX 20 series or newer GPU; {} ({}) does not meet that requirement.",
            gpu.name,
            gpu.arch.label()
        ));
    }
    if !gpu.vulkan_at_least(1, 2) {
        return Verdict::Unsupported(format!(
            "DLSS through Streamline needs a Vulkan 1.2 driver; this device reports {}.",
            gpu.api
        ));
    }
    Verdict::Ready(format!(
        "DLSS Super Resolution and DLAA through Streamline are supported on this {} GPU.",
        gpu.arch.label()
    ))
}

fn dlss_framegen(gpu: &Gpu) -> Verdict {
    if gpu.vendor != GpuVendor::Nvidia {
        return Verdict::NotApplicable(format!(
            "NVIDIA DLSS Frame Generation needs a GeForce RTX 40 series or newer GPU. The active GPU is {} ({}).",
            gpu.name,
            gpu.vendor.label()
        ));
    }
    if !matches!(gpu.arch, Arch::NvidiaAda | Arch::NvidiaBlackwell) {
        return Verdict::NotApplicable(format!(
            "DLSS Frame Generation needs a GeForce RTX 40 series (Ada) or newer GPU; {} ({}) does not meet that requirement.",
            gpu.name,
            gpu.arch.label()
        ));
    }
    if !gpu.vulkan_at_least(1, 2) {
        return Verdict::Unsupported(format!(
            "DLSS Frame Generation needs a Vulkan 1.2 driver; this device reports {}.",
            gpu.api
        ));
    }
    Verdict::Ready(format!(
        "DLSS Frame Generation is supported on this {} GPU. It also needs hardware-accelerated GPU scheduling enabled in Windows.",
        gpu.arch.label()
    ))
}

fn xess_upscaling(gpu: &Gpu) -> Verdict {
    if !gpu.vulkan_at_least(1, 1) {
        return Verdict::Unsupported(format!(
            "XeSS Super Resolution needs a Vulkan 1.1 driver; this device reports {}.",
            gpu.api
        ));
    }
    match gpu.vendor {
        GpuVendor::Intel => match gpu.arch {
            Arch::IntelArc => {
                Verdict::Ready("Intel XeSS Super Resolution runs on this Intel Arc GPU through XMX.".into())
            }
            Arch::IntelIrisXe => Verdict::Ready(
                "Intel XeSS Super Resolution runs on this Intel Xe GPU through DP4a/XMX.".into(),
            ),
            _ => Verdict::NotApplicable(format!(
                "XeSS Super Resolution runs on Intel Iris Xe / Arc or newer Intel GPUs. {} is older or not identified.",
                gpu.name
            )),
        },
        _ => {
            let dot = gpu.vulkan_at_least(1, 3) || gpu.has_extension("VK_KHR_shader_integer_dot_product");
            let mutable = gpu.has_extension("VK_EXT_mutable_descriptor_type");
            if dot && mutable {
                Verdict::Ready(format!(
                    "XeSS Super Resolution runs on this {} GPU through its cross-vendor DP4a path (XeSS is not Intel-only).",
                    gpu.vendor.label()
                ))
            } else {
                let mut missing = Vec::new();
                if !dot {
                    missing.push("shaderIntegerDotProduct");
                }
                if !mutable {
                    missing.push("VK_EXT_mutable_descriptor_type");
                }
                Verdict::Unsupported(format!(
                    "XeSS Super Resolution on non-Intel GPUs needs {} on Vulkan, and this driver does not offer it.",
                    missing.join(" and ")
                ))
            }
        }
    }
}

fn verdict(rule: GpuRule, gpu: &Gpu, adrenalin: Option<(u32, u32, u32)>) -> Verdict {
    match rule {
        GpuRule::Native => Verdict::Ready("No GPU capability gate.".into()),
        GpuRule::SpatialUpscaling => {
            if gpu.vulkan.0 >= 1 {
                Verdict::Ready("Compiled into the engine: runs on any Vulkan GPU.".into())
            } else {
                Verdict::Unsupported(format!(
                    "Needs a Vulkan GPU; {} reports {}.",
                    gpu.name, gpu.api
                ))
            }
        }
        GpuRule::FsrUpscaling => fsr_upscaling(gpu, adrenalin),
        GpuRule::FsrFrameGen => fsr_framegen(gpu),
        GpuRule::DlssUpscaling => dlss_upscaling(gpu),
        GpuRule::DlssFrameGen => dlss_framegen(gpu),
        GpuRule::XessUpscaling => xess_upscaling(gpu),
        GpuRule::Reshade => {
            if gpu.vulkan.0 >= 1 {
                Verdict::Ready("ReShade runs as a Vulkan layer on any Vulkan GPU.".into())
            } else {
                Verdict::Unsupported(format!(
                    "ReShade's Vulkan layer needs a Vulkan GPU; {} reports {}.",
                    gpu.name, gpu.api
                ))
            }
        }
        GpuRule::VideoDecode => {
            if gpu.av1_decode {
                Verdict::Ready(format!(
                    "{} advertises VK_KHR_video_decode_av1: D3D11VA can use its hardware AV1 decoder for the game's cutscenes.",
                    gpu.name
                ))
            } else {
                Verdict::Ready(format!(
                    "{} does not advertise VK_KHR_video_decode_av1: the runtime is still compatible, and FFmpeg falls back to its bundled libdav1d decoder on the CPU.",
                    gpu.name
                ))
            }
        }
    }
}

/// What one component has on disk and in the launch configuration.
#[derive(Clone, Debug, Default)]
struct State {
    installed: bool,
    enabled: bool,
    active: bool,
    installed_version: Option<String>,
    runtime: String,
    /// The package is partially present (older or incomplete files).
    partial: bool,
    /// An installed file differs from the pinned hash.
    mismatched: bool,
    /// A verified release older than the recommended one is installed.
    outdated: bool,
    /// Release index when a complete verified release is installed.
    installed_release: Option<usize>,
    verified_line: String,
}

fn file_state(f: FileFacts) -> State {
    State {
        installed: f.ready,
        enabled: false,
        active: false,
        installed_version: f.ready.then(|| format!("{} verified files", f.total)),
        runtime: String::new(),
        partial: f.any_present && !f.ready && !f.mismatched,
        mismatched: f.mismatched,
        outdated: f.ready && f.release.is_some_and(|idx| idx > 0),
        installed_release: if f.ready { f.release } else { None },
        verified_line: format!(
            "{} of {} files match the pinned SHA-256",
            f.verified, f.total
        ),
    }
}

fn when_text(age_secs: Option<u64>) -> String {
    match age_secs {
        Some(s) if s < 60 => format!("{s} s ago"),
        Some(s) if s < 3600 => format!("{} min ago", s / 60),
        Some(s) if s < 86_400 => format!("{} h ago", s / 3600),
        Some(s) => format!("{} days ago", s / 86_400),
        None => "age unknown".into(),
    }
}

/// Plain words for what the last game run's log says about one backend.
fn upscaler_runtime(log: &RunLog, run: &BackendRun, installed: bool) -> String {
    if !installed {
        return "Nothing to load yet.".into();
    }
    let when = when_text(log.age_secs);
    if run.confirmed() {
        if let Some(ok) = &run.ok {
            return format!("Last game run (weavecore.log, {when}): {ok}");
        }
    }
    if !run.fresh && (run.ok.is_some() || run.problem.is_some()) {
        return format!(
            "weavecore.log ({when}) predates the installed files; start the game once to confirm whether this version initializes."
        );
    }
    if run.fresh {
        if let Some(problem) = &run.problem {
            return format!("Last game run (weavecore.log, {when}) reported: {problem}");
        }
    }
    if log.found {
        format!(
            "The last game run (weavecore.log, {when}) has no line that this backend initialized. The F1 Upscaling tab names the backend that runs."
        )
    } else {
        "No game run log (weavecore.log) yet. Start the game once; the log and the F1 Upscaling tab then name the backend that ran.".into()
    }
}

fn facts_release(ev: &Evidence, vendor: Vendor) -> Option<&'static crate::upscalers::Release> {
    let facts = match vendor {
        Vendor::Fsr => ev.fsr,
        Vendor::Dlss => ev.dlss,
        Vendor::DlssFg => ev.dlss_fg,
        Vendor::Xess => ev.xess,
    };
    facts
        .ready
        .then_some(facts.release)
        .flatten()
        .and_then(|idx| vendor.releases().get(idx))
}

const FSR_UPSCALING: &[&str] = &["FSR 4.1.2", "FSR 3.1"];
const SPATIAL_UPSCALING: &[&str] = &["FSR 1.0", "NVIDIA Image Scaling", "MAKO (spatial)"];

fn state(spec: &Component, ev: &Evidence) -> State {
    match spec.action {
        Action::Upscaler(vendor) => {
            let mut s = match vendor {
                Vendor::Fsr => file_state(ev.fsr),
                Vendor::Dlss => file_state(ev.dlss),
                Vendor::DlssFg => file_state(ev.dlss_fg),
                Vendor::Xess => file_state(ev.xess),
            };
            s.enabled = match spec.id {
                "fsr-upscaling" => {
                    FSR_UPSCALING.contains(&ev.upscaling.as_str())
                        || ev.dlss_upscaler == "FSR 4 / 3 (FidelityFX)"
                }
                "fsr-framegen" => ev.frame_gen == "FSR 3 Frame Generation",
                "dlss-upscaling" => {
                    matches!(ev.upscaling.as_str(), "DLSS" | "DLAA") || ev.dlss_upscaler == "DLSS"
                }
                "dlss-framegen" => ev.frame_gen == "DLSS Frame Generation",
                "xess-upscaling" => ev.upscaling == "XeSS" || ev.dlss_upscaler == "XeSS",
                _ => false,
            };
            if let Some(rel) = facts_release(&ev, vendor) {
                s.installed_version = Some(rel.name.to_string());
            }
            let run = match spec.id {
                "fsr-framegen" => &ev.log.fsr_fg,
                "dlss-framegen" => &ev.log.dlss_fg,
                _ => match vendor {
                    Vendor::Fsr => &ev.log.fsr,
                    Vendor::Dlss => &ev.log.dlss,
                    Vendor::DlssFg => &ev.log.dlss_fg,
                    Vendor::Xess => &ev.log.xess,
                },
            };
            s.active = s.enabled && run.confirmed();
            s.runtime = upscaler_runtime(&ev.log, run, s.installed);
            s
        }
        Action::VideoRuntime => {
            let files = crate::video_hw::FILES.len();
            let mut s = file_state(FileFacts {
                ready: ev.ffmpeg_runtime,
                any_present: ev.ffmpeg_runtime,
                mismatched: false,
                verified: usize::from(ev.ffmpeg_runtime) * files,
                total: files,
                release: None,
            });
            s.enabled = ev.ffmpeg_runtime && ev.video_decoder_ffmpeg && ev.video_hwaccel;
            s.installed_version = ev
                .ffmpeg_runtime
                .then(|| "FFmpeg 8.1 (D3D11VA runtime)".to_string());
            s.runtime = "The engine log and the Graphics page's video card name the decoder that ran for each movie.".into();
            s
        }
        Action::Reshade => {
            // Active needs all of: installed, switched on, and a game running
            // with a ReShade log for this build.
            let active =
                ev.reshade_installed && ev.re_shade && ev.reshade_logged && ev.game_running;
            let runtime = if active {
                "The game is running and ReShade has written its log for this build.".into()
            } else if ev.reshade_installed && ev.re_shade && ev.reshade_logged {
                "ReShade has written a log for this build (it loaded at least once). No game is running now, so it is not marked active.".into()
            } else if ev.reshade_installed && ev.re_shade {
                "No ReShade log for this build yet; start the game once to confirm that it loads."
                    .into()
            } else if ev.reshade_installed {
                "Installed, but switched off for this build.".into()
            } else {
                "Not installed; nothing to load.".into()
            };
            State {
                installed: ev.reshade_installed,
                enabled: ev.reshade_installed && ev.re_shade,
                active,
                installed_version: ev
                    .reshade_installed
                    .then(|| "ReShade layer installed".to_string()),
                runtime,
                ..State::default()
            }
        }
        Action::Native => {
            let mut s = State {
                installed: true,
                installed_version: Some("Built in".into()),
                ..State::default()
            };
            match spec.switch {
                Switch::None => {
                    s.enabled = SPATIAL_UPSCALING.contains(&ev.upscaling.as_str());
                    s.runtime = "Compiled into the runtime on this platform.".into();
                }
                Switch::PerformanceController => {
                    s.enabled = ev.controller;
                    s.active = ev.controller && ev.live_controller == Some(true);
                    s.runtime = match ev.live_controller {
                        Some(true) => {
                            "The running game reports the controller enabled in perf_status.json."
                                .into()
                        }
                        Some(false) => {
                            "The running game reports the controller disabled in perf_status.json."
                                .into()
                        }
                        None => {
                            "No running game: start the game to confirm the controller is active."
                                .into()
                        }
                    };
                }
                Switch::ShaderPrecompile => {
                    s.enabled = ev.shader_precompile;
                    s.runtime = "Precompilation runs before each start; the pipeline cache lives in the game folder and is inspected in the Performance Lab.".into();
                }
                Switch::LoadReshade => {}
            }
            s
        }
        Action::None => State::default(),
    }
}

fn os_list(os: &[Os]) -> String {
    os.iter()
        .map(|o| o.label())
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Evaluate one component against the hardware and the current evidence.
pub fn assess(spec: &Component, hw: &Hardware, ev: &Evidence) -> Assessment {
    let mut a = Assessment {
        id: spec.id,
        name: spec.name,
        category: spec.category,
        status: Status::Compatible,
        installed: false,
        enabled: false,
        active: false,
        installed_version: None,
        installed_release: None,
        available_version: spec.version.to_string(),
        reason: String::new(),
        requirement: String::new(),
        runtime: String::new(),
    };
    if spec.stage == Stage::NotIntegrated || matches!(spec.action, Action::None) {
        a.status = Status::Unavailable;
        a.reason = if spec.unavailable.is_empty() {
            "No working implementation exists in EmblemWeave.".into()
        } else {
            spec.unavailable.to_string()
        };
        a.requirement = spec.requires.to_string();
        return a;
    }
    if !spec.os.contains(&hw.os) {
        a.status = Status::NotApplicable;
        a.reason = format!("{} is available on {} only.", spec.name, os_list(spec.os));
        a.requirement = spec.requires.to_string();
        return a;
    }
    if !matches!(spec.gpu, GpuRule::Native) {
        let Some(gpu) = hw.active() else {
            a.status = Status::UnsupportedConfiguration;
            a.reason =
                "No Vulkan GPU was detected, so hardware compatibility cannot be confirmed.".into();
            a.requirement = spec.requires.to_string();
            return a;
        };
        match verdict(spec.gpu, gpu, hw.adrenalin) {
            Verdict::Ready(note) => a.requirement = note,
            Verdict::NotApplicable(why) => {
                a.status = Status::NotApplicable;
                a.reason = why.clone();
                a.requirement = why;
                return a;
            }
            Verdict::Unsupported(why) => {
                a.status = Status::UnsupportedConfiguration;
                a.reason = why.clone();
                a.requirement = why;
                return a;
            }
            Verdict::DriverUpdate(why) => {
                a.status = Status::DriverUpdateRequired;
                a.reason = why.clone();
                a.requirement = why;
                return a;
            }
        }
    } else if hw.gpus.is_empty() {
        a.requirement = "No Vulkan GPU was detected; this feature does not depend on one.".into();
    } else if let Some(gpu) = hw.active() {
        a.requirement = format!("Evaluated on {} ({}).", gpu.name, gpu.arch.label());
    }

    let s = state(spec, ev);
    a.installed = s.installed;
    a.enabled = s.enabled;
    a.active = s.active;
    a.installed_version = s.installed_version.clone();
    a.installed_release = s.installed_release;
    a.runtime = s.runtime.clone();

    let fmt_verified = &s.verified_line;
    let is_native = matches!(spec.action, Action::Native);
    let is_reshade = matches!(spec.action, Action::Reshade);

    if let Some(message) = ev.failures.get(spec.id) {
        a.status = Status::InstallationFailed;
        a.reason = message.clone();
        return a;
    }
    if s.mismatched {
        a.status = Status::VerificationFailed;
        a.reason = format!(
            "Installed files do not match the pinned SHA-256 ({fmt_verified}). Choose Repair to replace them with the verified package."
        );
        return a;
    }
    if s.partial {
        a.status = Status::UpdateAvailable;
        a.reason = format!(
            "Older or partial files are installed ({fmt_verified}). Choose Update to install the current pinned package."
        );
        return a;
    }
    if s.outdated {
        a.status = Status::UpdateAvailable;
        a.active = false;
        let installed = s.installed_version.clone().unwrap_or_default();
        let latest = match spec.action {
            Action::Upscaler(vendor) => vendor.releases()[0].name,
            _ => spec.name,
        };
        a.reason = format!(
            "Installed version: {installed}. Latest available: {latest}. Choose Update to install the latest release; the installed files stay in use until the new set is staged and verified."
        );
        return a;
    }
    if !s.installed {
        a.status = Status::Compatible;
        a.reason = match spec.action {
            Action::Upscaler(_) => format!(
                "Not installed. Install downloads the pinned official files over HTTPS, verifies every SHA-256, and stages them in {}\\{}.",
                "upscalers",
                match spec.action {
                    Action::Upscaler(v) => v.dir(),
                    _ => "",
                }
            ),
            Action::VideoRuntime => {
                "Not installed. Install downloads the pinned runtime over HTTPS, verifies every SHA-256, and stages it in upscalers\\ffmpeg.".into()
            }
            Action::Reshade if hw.os == Os::Windows => {
                "Not installed. Install downloads the current ReShade full add-on setup from reshade.me and runs its Vulkan install for this build's weavecore.exe.".into()
            }
            Action::Reshade => {
                "Not installed. On Linux the ReShade Vulkan layer comes from your distribution or ReShade's own Linux build; EmblemWeave turns an installed layer on or off for this game.".into()
            }
            _ => "Not installed.".into(),
        };
        return a;
    }
    if s.active {
        a.status = Status::Active;
        a.reason = if is_reshade {
            "Installed, switched on in EmblemWeave, and ReShade has written a log for this build."
                .into()
        } else if matches!(spec.action, Action::Upscaler(_)) {
            "Installed, switched on in Graphics, and the last game run's weavecore.log reports that this backend initialized.".into()
        } else {
            "Switched on and confirmed by the running game.".into()
        };
        return a;
    }
    if s.enabled {
        a.status = Status::Enabled;
        a.reason = if is_native {
            "Built in and switched on. It applies at the next game start.".into()
        } else if is_reshade {
            "Installed and switched on in EmblemWeave. It applies at the next game start.".into()
        } else if matches!(spec.action, Action::Upscaler(_)) {
            "Installed, hash-verified and selected in Graphics. It applies at the next game start."
                .into()
        } else {
            "Installed, hash-verified and switched on. It applies at the next game start.".into()
        };
        return a;
    }
    a.status = Status::Installed;
    a.reason = if is_native {
        "Built in, switched off. Turn it on to use it.".into()
    } else if is_reshade {
        "Installed; Load ReShade is off in EmblemWeave, so the game does not load it.".into()
    } else if matches!(spec.action, Action::Upscaler(_)) {
        "Installed and hash-verified; not selected. Choose a mode in Graphics or the F1 Upscaling tab to use it.".into()
    } else {
        "Installed and hash-verified; not switched on. Select it on the Graphics page to use it."
            .into()
    };
    a
}

/// Evaluate the whole catalog in catalog order.
pub fn assess_all(hw: &Hardware, ev: &Evidence) -> Vec<Assessment> {
    CATALOG.iter().map(|spec| assess(spec, hw, ev)).collect()
}

/// The machine-readable report printed by `--components json`.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Report {
    pub hardware: Hardware,
    pub components: Vec<Assessment>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{Device, Profile};

    fn profile(
        vendor_id: u32,
        device_id: u32,
        name: &str,
        kind: &'static str,
        exts: &[&str],
    ) -> Profile {
        Profile {
            device: Device {
                name: name.into(),
                kind,
                vram_mb: 20_480,
                av1_decode: exts.iter().any(|e| *e == "VK_KHR_video_decode_av1"),
            },
            vendor: GpuVendor::from_id(vendor_id).label().to_string(),
            vendor_id,
            device_id,
            api_version: "Vulkan 1.3.280".into(),
            driver: "test-driver".into(),
            extensions: exts.iter().map(|e| e.to_string()).collect(),
            heaps: Vec::new(),
        }
    }

    const AMD_EXTS: &[&str] = &[
        "VK_KHR_swapchain",
        "VK_KHR_shader_integer_dot_product",
        "VK_EXT_mutable_descriptor_type",
        "VK_KHR_video_decode_av1",
    ];
    const NVIDIA_EXTS: &[&str] = &[
        "VK_KHR_swapchain",
        "VK_KHR_shader_integer_dot_product",
        "VK_EXT_mutable_descriptor_type",
        "VK_KHR_video_decode_av1",
    ];
    const INTEL_EXTS: &[&str] = &["VK_KHR_swapchain", "VK_EXT_mutable_descriptor_type"];

    fn hardware(os: Os, profiles: &[Profile]) -> Hardware {
        let config = Config::default();
        let mut hw = from_profiles(&config, profiles);
        hw.os = os;
        hw.cpu = "Test CPU".into();
        hw.cpu_logical = 16;
        hw.memory_mb = Some(32_768);
        // Tests that care about the driver release set it explicitly.
        hw.adrenalin = None;
        if os == Os::Linux {
            hw.os_name = "Test Linux".into();
        }
        hw
    }

    fn rx7900xt(os: Os, driver: &str) -> Hardware {
        let mut p = profile(
            0x1002,
            0x744C,
            "AMD Radeon RX 7900 XT",
            "Discrete",
            AMD_EXTS,
        );
        p.driver = driver.into();
        let mut hw = hardware(os, &[p]);
        hw.adrenalin = parse_adrenalin(driver);
        hw
    }

    fn status(hw: &Hardware, ev: &Evidence, id: &str) -> Assessment {
        let spec = find(id).unwrap_or_else(|| panic!("missing component {id}"));
        assess(spec, hw, ev)
    }

    #[test]
    fn catalog_is_consistent() {
        let mut ids = Vec::new();
        for c in CATALOG {
            assert!(!c.id.is_empty() && !c.name.is_empty(), "empty id or name");
            assert!(!c.summary.is_empty(), "{} has no summary", c.id);
            assert!(!c.details.is_empty(), "{} has no details", c.id);
            assert!(!c.requires.is_empty(), "{} has no requirement line", c.id);
            assert!(!c.validated.is_empty(), "{} has no validation line", c.id);
            assert!(!c.publisher.is_empty() && !c.source.is_empty() && !c.license.is_empty());
            assert!(!ids.contains(&c.id), "duplicate component id {}", c.id);
            ids.push(c.id);
            if c.stage == Stage::NotIntegrated || matches!(c.action, Action::None) {
                assert!(
                    !c.unavailable.is_empty(),
                    "{} must say why it is unavailable",
                    c.id
                );
            } else {
                assert!(
                    c.unavailable.is_empty(),
                    "{} is integrated but has an unavailable note",
                    c.id
                );
            }
        }
        for c in CATALOG {
            for dep in c.depends {
                assert!(ids.contains(dep), "{} depends on unknown {dep}", c.id);
                assert!(*dep != c.id, "{} depends on itself", c.id);
            }
            for conflict in c.conflicts {
                assert!(
                    ids.contains(conflict),
                    "{} conflicts with unknown {conflict}",
                    c.id
                );
                if let Some(other) = find(conflict) {
                    assert!(
                        other.conflicts.contains(&c.id),
                        "{} names {conflict} as a conflict, but not the other way round",
                        c.id
                    );
                }
            }
        }
        for cat in Category::ALL {
            assert!(
                CATALOG.iter().any(|c| c.category == cat),
                "category {} has no components",
                cat.label()
            );
        }
    }

    #[test]
    fn rx_7900_xt_with_adrenalin_26_10_1_is_evaluated_from_device_id_and_official_rules() {
        let hw = rx7900xt(Os::Windows, "26.10.1");
        let gpu = hw.active().expect("active GPU");
        assert_eq!(gpu.vendor, GpuVendor::Amd);
        assert_eq!(gpu.vendor_id, 0x1002);
        assert_eq!(gpu.device_id, 0x744C);
        assert_eq!(gpu.arch, Arch::AmdRdna3);
        assert_eq!(gpu.vulkan, (1, 3, 280));

        let ev = Evidence::default();
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(fsr.status, Status::Compatible);
        assert!(fsr.reason.contains("upscalers\\fsr"));
        assert!(fsr.requirement.contains("4.1.2") && fsr.requirement.contains("RDNA 3"));
        assert!(fsr.requirement.contains("26.10.1"));

        let fg = status(&hw, &ev, "fsr-framegen");
        assert_eq!(fg.status, Status::Compatible);

        // DLSS is not applicable: this is not an NVIDIA RTX card.
        let dlss = status(&hw, &ev, "dlss-upscaling");
        assert_eq!(dlss.status, Status::NotApplicable);
        assert!(dlss.reason.contains("RTX 20"));
        assert!(!dlss.status.installable());
        let dlss_fg = status(&hw, &ev, "dlss-framegen");
        assert_eq!(dlss_fg.status, Status::NotApplicable);

        // XeSS is cross-vendor: the DP4a path runs on this Radeon when the
        // Vulkan features XeSS asks for are present.
        let xess = status(&hw, &ev, "xess-upscaling");
        assert_eq!(xess.status, Status::Compatible);
        assert!(xess.requirement.contains("cross-vendor") || xess.requirement.contains("DP4a"));
        assert!(xess.requirement.contains("AMD"));

        // XeSS Frame Generation is not integrated: no install button, clear reason.
        let xess_fg = status(&hw, &ev, "xess-framegen");
        assert_eq!(xess_fg.status, Status::Unavailable);
        assert!(xess_fg.reason.contains("Vulkan"));
        assert!(!xess_fg.status.installable());

        let reshade = status(&hw, &ev, "reshade");
        assert_eq!(reshade.status, Status::Compatible);
        assert!(reshade.requirement.contains("Vulkan layer"));

        let video = status(&hw, &ev, "video-decoder");
        assert_eq!(video.status, Status::Compatible);
        assert!(video.requirement.contains("VK_KHR_video_decode_av1"));
        assert!(video.requirement.contains("hardware"));
    }

    #[test]
    fn older_adrenalin_on_rx_7900_xt_reports_driver_update_required() {
        let hw = rx7900xt(Os::Windows, "25.5.1");
        let ev = Evidence::default();
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(fsr.status, Status::DriverUpdateRequired);
        assert!(fsr.reason.contains("25.5.1"));
        assert!(fsr.reason.contains("26.10.1"));
        assert!(fsr.reason.contains("FSR 3.1.6"));
        // The same package still installs the FSR 3.1.6 fallback on an older driver.
        assert!(fsr.status.installable());
    }

    #[test]
    fn fsr4_hardware_note_covers_unlisted_gpus_and_old_drivers() {
        let supported = rx7900xt(Os::Windows, "26.12.1");
        assert!(fsr4_hardware_note(supported.active().unwrap(), supported.adrenalin).is_none());

        let old = rx7900xt(Os::Windows, "25.5.1");
        let note = fsr4_hardware_note(old.active().unwrap(), old.adrenalin).unwrap();
        assert!(
            note.contains("25.5.1") && note.contains("26.10.1") && note.contains("FSR 3.1.6"),
            "{note}"
        );
        assert!(note.contains("selection is kept"), "{note}");

        let nvidia = hardware(
            Os::Windows,
            &[profile(
                0x10DE,
                0x2684,
                "NVIDIA GeForce RTX 4090",
                "Discrete",
                NVIDIA_EXTS,
            )],
        );
        let note = fsr4_hardware_note(nvidia.active().unwrap(), None).unwrap();
        assert!(
            note.contains("NVIDIA") && note.contains("FSR 3.1.6"),
            "{note}"
        );

        let rdna1 = hardware(
            Os::Windows,
            &[profile(
                0x1002,
                0x731F,
                "AMD Radeon RX 5700 XT",
                "Discrete",
                AMD_EXTS,
            )],
        );
        let note = fsr4_hardware_note(rdna1.active().unwrap(), None).unwrap();
        assert!(
            note.contains("RDNA (Radeon RX 5000)") && note.contains("FSR 3.1.6"),
            "{note}"
        );
    }

    #[test]
    fn non_adrenalin_driver_string_does_not_fake_a_driver_failure() {
        let hw = rx7900xt(Os::Windows, "32.0.32031.5009");
        assert_eq!(hw.adrenalin, None);
        let fsr = status(&hw, &Evidence::default(), "fsr-upscaling");
        assert_eq!(fsr.status, Status::Compatible);
        assert!(fsr.requirement.contains("26.10.1"));
        assert!(fsr.requirement.contains("FSR 3.1.6"));
    }

    #[test]
    fn adrenalin_cache_keeps_one_answer_per_adapter() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let fetch = |value| {
            calls.set(calls.get() + 1);
            Some(value)
        };
        assert_eq!(
            read_adrenalin_cached("Test Adapter A", || fetch((26, 10, 1))),
            Some((26, 10, 1))
        );
        assert_eq!(
            read_adrenalin_cached("Test Adapter B", || fetch((25, 12, 2))),
            Some((25, 12, 2)),
            "a second adapter asks for its own answer"
        );
        assert_eq!(
            read_adrenalin_cached("  TEST ADAPTER A  ", || fetch((99, 1, 1))),
            Some((26, 10, 1)),
            "the same adapter (normalized) reuses its cached answer"
        );
        assert_eq!(calls.get(), 2, "each distinct adapter is queried once");
    }

    #[test]
    fn adrenalin_lookup_picks_the_entry_for_the_named_adapter() {
        let versions = vec![
            ("HKLM\\...\\0000".to_string(), "26.10.1".to_string()),
            ("HKLM\\...\\0001".to_string(), "25.12.2".to_string()),
        ];
        let descs = vec![
            (
                "hklm\\...\\0000".to_string(),
                "AMD Radeon RX 7900 XT".to_string(),
            ),
            (
                "HKLM\\...\\0001".to_string(),
                "AMD Radeon(TM) Graphics".to_string(),
            ),
        ];
        assert_eq!(
            pick_adrenalin(&versions, &descs, " AMD Radeon RX 7900 XT "),
            Some((26, 10, 1))
        );
        assert_eq!(
            pick_adrenalin(&versions, &descs, "AMD Radeon(TM) Graphics"),
            Some((25, 12, 2)),
            "the second adapter must get its own driver entry, not the first adapter's"
        );
        assert_eq!(
            pick_adrenalin(&versions, &descs, "AMD Radeon RX 9070 XT"),
            None,
            "an unmatched adapter must not borrow another driver entry when versions differ"
        );
        let single = vec![(versions[0].0.clone(), "26.10.1".to_string())];
        assert_eq!(
            pick_adrenalin(&single, &descs, "AMD Radeon RX 9070 XT"),
            Some((26, 10, 1)),
            "one installed version is unambiguous"
        );
    }

    #[test]
    fn adrenalin_release_is_compared_with_26_10_1() {
        let ev = Evidence::default();
        for (driver, expected) in [
            ("25.12.1", Status::DriverUpdateRequired),
            ("26.9.9", Status::DriverUpdateRequired),
            ("26.10.1", Status::Compatible),
            ("26.12.1", Status::Compatible),
        ] {
            let hw = rx7900xt(Os::Windows, driver);
            assert_eq!(hw.adrenalin, parse_adrenalin(driver), "{driver}");
            let fsr = status(&hw, &ev, "fsr-upscaling");
            assert_eq!(fsr.status, expected, "{driver}");
            assert!(fsr.status.installable(), "{driver}");
        }
        let hw = rx7900xt(Os::Windows, "26.12.1");
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert!(fsr.requirement.contains("26.12.1"));
        assert!(!fsr.requirement.contains("FSR 3.1.6"));
        // Numbers that are not Adrenalin releases.
        for text in [
            "32.0.32031.5009",
            "64.13.16",
            "Mesa 25.0.1",
            "",
            "26.13.1",
            "26.0.1",
        ] {
            assert_eq!(parse_adrenalin(text), None, "{text}");
        }
    }

    #[test]
    fn switch_manifest_matches_the_three_toggles() {
        for c in CATALOG {
            if c.switch != Switch::None {
                assert!(
                    matches!(c.action, Action::Reshade) || matches!(c.action, Action::Native),
                    "{} has a switch but no configuration source",
                    c.id
                );
            }
            if !matches!(c.action, Action::Reshade) && !matches!(c.action, Action::Native) {
                assert!(
                    c.switch == Switch::None,
                    "{} has a switch but the launcher owns no configuration for it",
                    c.id
                );
            }
        }
        assert_eq!(find("reshade").unwrap().switch, Switch::LoadReshade);
        assert_eq!(
            find("adaptive-controller").unwrap().switch,
            Switch::PerformanceController
        );
        assert_eq!(
            find("shader-cache").unwrap().switch,
            Switch::ShaderPrecompile
        );
        assert_eq!(find("video-decoder").unwrap().switch, Switch::None);
        let removable = CATALOG
            .iter()
            .filter(|c| matches!(c.action, Action::Upscaler(_) | Action::VideoRuntime))
            .count();
        assert_eq!(
            removable, 6,
            "the five vendor packages and the movie runtime are removable"
        );
    }

    #[test]
    fn removal_deletes_only_files_that_match_the_pinned_hash() {
        let dir = std::env::temp_dir().join(format!("ew-remove-test-{}", std::process::id()));
        let xess_dir = dir.join("xess");
        std::fs::create_dir_all(&xess_dir).expect("temp dir");
        // Nothing installed yet.
        let out = crate::upscalers::remove_pinned_in(&xess_dir, crate::upscalers::Vendor::Xess);
        assert_eq!((out.removed, out.kept), (0, 0));
        assert_eq!(out.absent, crate::upscalers::Vendor::Xess.files().len());
        // A file with a pinned name but other contents belongs to the player and stays.
        let user_file = xess_dir.join("libxess.dll");
        std::fs::write(&user_file, b"not the pinned dll").expect("write");
        let out = crate::upscalers::remove_pinned_in(&xess_dir, crate::upscalers::Vendor::Xess);
        assert_eq!((out.removed, out.kept), (0, 1));
        assert!(user_file.is_file());
        let _ = std::fs::remove_dir_all(&dir);

        // The movie runtime follows the same rule.
        let ff = dir.join("ffmpeg");
        std::fs::create_dir_all(&ff).expect("temp dir");
        std::fs::write(ff.join("README.md"), b"player notes").expect("write");
        let out = crate::video_hw::remove_runtime_in(&ff);
        assert_eq!((out.removed, out.kept), (0, 1));
        assert_eq!(out.absent, crate::video_hw::FILES.len() - 1);
        assert!(ff.join("README.md").is_file());
        let _ = std::fs::remove_dir_all(&dir);

        // Components the launcher does not own refuse removal.
        assert!(remove(find("reshade").unwrap()).is_none());
        assert!(remove(find("adaptive-controller").unwrap()).is_none());
    }

    #[test]
    fn fsr_lifecycle_moves_through_installed_enabled_and_verification_states() {
        let hw = rx7900xt(Os::Windows, "26.10.1");
        let mut ev = Evidence::default();

        // Verified files, nothing selected: Installed.
        ev.fsr = FileFacts {
            ready: true,
            any_present: true,
            mismatched: false,
            verified: 3,
            total: 3,
            release: None,
        };
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::Installed);
        assert!(a.installed && !a.enabled && !a.active);

        // Selected as FSR 4.1.2: Enabled.
        ev.upscaling = "FSR 4.1.2".into();
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::Enabled);
        assert!(a.enabled);

        // Frame generation is enabled by its own selection only.
        let fg = status(&hw, &ev, "fsr-framegen");
        assert_eq!(fg.status, Status::Installed);
        ev.frame_gen = "FSR 3 Frame Generation".into();
        let fg = status(&hw, &ev, "fsr-framegen");
        assert_eq!(fg.status, Status::Enabled);

        // One file differs from its pinned hash: Verification failed.
        ev.fsr = FileFacts {
            ready: false,
            any_present: true,
            mismatched: true,
            verified: 2,
            total: 3,
            release: None,
        };
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::VerificationFailed);
        assert!(a.reason.contains("SHA-256"));

        // Only older/partial files: Update available.
        ev.fsr = FileFacts {
            ready: false,
            any_present: true,
            mismatched: false,
            verified: 1,
            total: 3,
            release: None,
        };
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::UpdateAvailable);
        assert!(a.reason.contains("1 of 3"));

        // A failed install that I recorded: Installation failed and retry is offered.
        ev.failures.insert(
            "fsr-upscaling".into(),
            "The download was interrupted.".into(),
        );
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::InstallationFailed);
        assert_eq!(a.reason, "The download was interrupted.");
        assert!(a.status.installable());
    }

    fn run_log_sample() -> &'static str {
        "[  0.100000 I t12116 -] fsr3: context made: FSR 4.1.2, 3840x2160 -> 2560x1440, HDR, inverted depth, auto exposure\n\
         [  0.200000 I t12116 -] xess: XeSS: 3840x2160 -> 2560x1440 (1.50x), quality setting 4, HDR, inverted depth, auto exposure (initialised in 12 ms)\n\
         [  0.300000 I t12116 -] dlss: DLSS: mode Quality, model preset K, 3840x2160 -> 2560x1440 (input range 2560x1440 .. 3840x2160)\n\
         [  0.400000 I t12116 -] framegen: FSR 3 frame generation on at frame 1\n\
         [  0.500000 I t12116 -] framegen: DLSS Frame Generation available (status 0, at most 3 generated frames, minimum size 8)\n"
    }

    #[test]
    fn run_log_parser_reads_backend_lines_per_tag() {
        let run = parse_run_log(run_log_sample());
        assert!(run.found);
        assert!(run.fsr.ok.as_deref().unwrap().contains("FSR 4.1.2"));
        assert!(run.xess.ok.is_some());
        assert!(run.dlss.ok.is_some());
        assert!(run.fsr_fg.ok.as_deref().unwrap().contains("on at frame 1"));
        assert!(run.dlss_fg.ok.as_deref().unwrap().contains("available"));
        assert!(run.fsr.problem.is_none() && run.dlss.problem.is_none());
        // The swapchain line is also a confirmation for FSR frame generation.
        let run = parse_run_log(
            "[  0.9 I t12116 -] framegen: FSR 3 frame generation swapchain 3840x2160, format 44\n",
        );
        assert!(run.fsr_fg.ok.is_some());
        // "Available ... kept off" (frame_gen = 2) is not a confirmation.
        let run = parse_run_log("[  0.9 I t12116 -] framegen: DLSS Frame Generation available (status 0, at most 3 generated frames, minimum size 8): kept off ([dlss] frame_gen = 2)\n");
        assert!(run.dlss_fg.ok.is_none());
        assert!(run.dlss_fg.problem.is_none());
        // Empty or unrelated text claims nothing.
        let empty = parse_run_log("   \n");
        assert!(!empty.found);
        let other = parse_run_log("[  0.1 I t1 -] audio: mixer started\n");
        assert!(other.found && other.fsr.ok.is_none() && other.fsr.problem.is_none());
    }

    #[test]
    fn a_failure_after_initialisation_wins_unless_a_later_line_recovers() {
        let log = "[ 1.0 I t1 -] fsr3: context made: FSR 3.1.6, 3840x2160 -> 2560x1440, HDR, inverted depth, auto exposure\n\
                   [ 2.0 E t1 -] fsr3: ffxDispatch failed (3): FSR off\n";
        let run = parse_run_log(log);
        assert!(run.fsr.ok.is_some());
        assert!(run.fsr.problem.is_some());
        assert!(run.fsr.problem_last);
        let log = "[ 1.0 E t1 -] xess: libxess.dll lacks the XeSS Vulkan entry points: XeSS off\n\
                   [ 2.0 I t1 -] xess: context made and its pipelines built in 41 ms\n";
        let run = parse_run_log(log);
        assert!(run.xess.problem.is_some());
        assert!(!run.xess.problem_last);
        // The DLL exporting no FidelityFX API is an FSR problem line.
        let run = parse_run_log("[ 1.0 E t1 -] fsr3: the DLL does not export the FidelityFX API\n");
        assert!(run.fsr.problem.is_some());
        // FSR frame generation failures from the runtime's own lines.
        for line in [
            "[ 1.0 W t1 -] framegen: FSR 3 frame generation needs 4 queues in the graphics family, it has 1: off\n",
            "[ 1.0 E t1 -] framegen: FSR 3 frame generation context 3840x2160 was not made (3)\n",
            "[ 1.0 E t1 -] framegen: FSR 3 frame generation: LoadLibrary of amd_fidelityfx_vk.dll failed (error 126)\n",
            "[ 1.0 E t1 -] framegen: FSR 3 frame generation: configure failed (2)\n",
            "[ 1.0 I t1 -] framegen: FSR 3 frame generation off at frame 12\n",
            "[ 1.0 W t1 -] framegen: frame_gen = fsr3, but amd_fidelityfx_vk.dll is in none of the upscaler folders\n",
        ] {
            let run = parse_run_log(line);
            assert!(run.fsr_fg.problem.is_some(), "{line}");
            assert!(run.fsr_fg.ok.is_none(), "{line}");
        }
        // DLSS frame generation failures from the runtime's own lines.
        for line in [
            "[ 1.0 E t1 -] framegen: slDLSSGSetOptions failed (-5): frame generation off\n",
            "[ 1.0 W t1 -] framegen: slReflexSetOptions failed (-5): frame generation off\n",
            "[ 1.0 W t1 -] framegen: frame_gen = dlss, but DLSS-G is not usable\n",
        ] {
            let run = parse_run_log(line);
            assert!(run.dlss_fg.problem.is_some(), "{line}");
            assert!(run.fsr_fg.problem.is_none(), "{line}");
        }
        // Under the `dlss` tag the runtime also reports Frame Generation
        // problems; they belong to Frame Generation, not to Super Resolution.
        for line in [
            "[ 1.0 W t1 -] dlss: DLSS Frame Generation off: sl.dlss_g.dll is not usable (missing) (Streamline SDK bin/x64; frame generation needs sl.dlss_g.dll)\n",
            "[ 1.0 W t1 -] dlss: DLSS-G unavailable (slIsFeatureSupported 0): using ordinary presentation\n",
        ] {
            let run = parse_run_log(line);
            assert!(run.dlss_fg.problem.is_some(), "{line}");
            assert!(run.dlss.problem.is_none(), "{line}");
        }
        // Super Resolution problems under the same tag stay with DLSS.
        for line in [
            "[ 1.0 W t1 -] dlss: DLSS selected but sl.dlss.dll is not usable (missing): put the x64 Streamline DLLs\n",
            "[ 1.0 W t1 -] dlss: DLSS is not supported on this GPU / driver (slIsFeatureSupported 0)\n",
            "[ 1.0 E t1 -] dlss: nvngx_dlss.dll has no valid NVIDIA signature: not loaded\n",
        ] {
            let run = parse_run_log(line);
            assert!(run.dlss.problem.is_some(), "{line}");
            assert!(run.dlss_fg.problem.is_none(), "{line}");
        }
    }

    #[test]
    fn log_confirms_active_only_for_a_fresh_log_without_a_later_failure() {
        let hw = rx7900xt(Os::Windows, "26.10.1");
        let mut ev = Evidence::default();
        ev.fsr = FileFacts {
            ready: true,
            any_present: true,
            mismatched: false,
            verified: 3,
            total: 3,
            release: Some(0),
        };
        ev.upscaling = "FSR 4.1.2".into();
        ev.log.found = true;
        ev.log.age_secs = Some(120);
        ev.log.fsr.ok = Some("context made: FSR 4.1.2, 3840x2160 -> 2560x1440".into());

        // Log older than the installed files: not confirmed yet.
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::Enabled);
        assert!(!a.active);
        assert!(a.runtime.contains("predates the installed files"));
        assert_eq!(a.installed_release, Some(0));

        // Fresh log that reports the context: Active, with the log line quoted.
        ev.log.fsr.fresh = true;
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::Active);
        assert!(a.active);
        assert!(a.reason.contains("weavecore.log"));
        assert!(a.runtime.contains("context made: FSR 4.1.2"));
        assert!(a.runtime.contains("2 min ago"));

        // A later failure in the same log: Enabled again, and the failure is shown.
        ev.log.fsr.problem = Some("ffxDispatch failed (3): FSR off".into());
        ev.log.fsr.problem_last = true;
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::Enabled);
        assert!(a.runtime.contains("ffxDispatch failed"));

        // Another backend's failure does not affect FSR.
        ev.log.fsr.problem = None;
        ev.log.dlss.problem =
            Some("nvngx_dlss.dll has no valid NVIDIA signature: not loaded".into());
        ev.log.dlss.problem_last = true;
        ev.log.dlss.fresh = true;
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::Active);

        // No log at all: Enabled, runtime text says so.
        let mut ev2 = Evidence::default();
        ev2.fsr = ev.fsr;
        ev2.upscaling = "FSR 4.1.2".into();
        let a = status(&hw, &ev2, "fsr-upscaling");
        assert_eq!(a.status, Status::Enabled);
        assert!(a.runtime.contains("No game run log"));
    }

    #[test]
    fn an_older_verified_release_is_update_available_even_when_selected() {
        let hw = rx7900xt(Os::Windows, "26.10.1");
        let mut ev = Evidence::default();
        ev.upscaling = "FSR 4.1.2".into();
        ev.fsr = FileFacts {
            ready: true,
            any_present: true,
            mismatched: false,
            verified: 1,
            total: 1,
            release: Some(1),
        };
        ev.log.fsr = BackendRun {
            ok: Some("context made: FSR 3.1.6, 3840x2160 -> 2560x1440".into()),
            fresh: true,
            ..BackendRun::default()
        };
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::UpdateAvailable);
        assert!(!a.active);
        assert_eq!(a.installed_version.as_deref(), Some("FSR 3.1.6 only"));
        assert!(a.reason.contains("FSR 4.1.2 package"));
        assert!(a.status.installable());

        // The recommended release installed: normal Installed/Enabled rules.
        ev.fsr = FileFacts {
            ready: true,
            any_present: true,
            mismatched: false,
            verified: 3,
            total: 3,
            release: Some(0),
        };
        let a = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(a.status, Status::Active);
        assert_eq!(a.installed_version.as_deref(), Some("FSR 4.1.2 package"));
    }

    #[test]
    fn release_lists_and_install_jobs_follow_the_catalog_actions() {
        let fsr = find("fsr-upscaling").unwrap();
        let releases = releases_of(fsr);
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].id, "2.4.0");
        assert_eq!(releases[1].id, "3.1.6");
        assert!(matches!(
            install_job(fsr, 1),
            Some(crate::jobs::JobKind::Upscalers {
                vendor: crate::upscalers::Vendor::Fsr,
                release: 1
            })
        ));
        let dlss = find("dlss-upscaling").unwrap();
        assert_eq!(releases_of(dlss).len(), 2);
        assert!(matches!(
            install_job(dlss, 1),
            Some(crate::jobs::JobKind::Upscalers {
                vendor: crate::upscalers::Vendor::Dlss,
                release: 1
            })
        ));
        assert_eq!(releases_of(find("xess-upscaling").unwrap()).len(), 1);
        assert_eq!(releases_of(find("fsr-framegen").unwrap()).len(), 2);
        assert!(releases_of(find("reshade").unwrap()).is_empty());
        assert!(releases_of(find("adaptive-controller").unwrap()).is_empty());
        assert!(matches!(
            install_job(find("video-decoder").unwrap(), 0),
            Some(crate::jobs::JobKind::VideoRuntime)
        ));
        assert!(install_job(find("reshade").unwrap(), 0).is_none());
        // Every upscaler component has an install job for each of its releases.
        for id in [
            "fsr-upscaling",
            "dlss-upscaling",
            "xess-upscaling",
            "fsr-framegen",
            "dlss-framegen",
        ] {
            let spec = find(id).unwrap();
            for idx in 0..releases_of(spec).len() {
                assert!(install_job(spec, idx).is_some(), "{id} release {idx}");
            }
        }
    }

    #[test]
    fn dlss_rules_follow_nvidia_gpu_generations() {
        let ev = Evidence::default();

        // RTX 4070 (AD104, 0x2786): DLSS SR and Frame Generation are both compatible.
        let mut rtx4070 = profile(
            0x10DE,
            0x2786,
            "NVIDIA GeForce RTX 4070",
            "Discrete",
            NVIDIA_EXTS,
        );
        rtx4070.driver = "590.10".into();
        let hw = hardware(Os::Windows, &[rtx4070]);
        assert_eq!(hw.active().unwrap().arch, Arch::NvidiaAda);
        assert_eq!(
            status(&hw, &ev, "dlss-upscaling").status,
            Status::Compatible
        );
        assert_eq!(status(&hw, &ev, "dlss-framegen").status, Status::Compatible);
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(fsr.status, Status::Compatible);
        assert!(fsr.requirement.contains("FSR 3.1.6"), "{}", fsr.requirement);
        assert_eq!(status(&hw, &ev, "fsr-framegen").status, Status::Compatible);
        assert_eq!(
            status(&hw, &ev, "xess-upscaling").status,
            Status::Compatible
        );

        // RTX 3080 (GA102, 0x2206): DLSS SR yes, Frame Generation no.
        let rtx3080 = profile(
            0x10DE,
            0x2206,
            "NVIDIA GeForce RTX 3080",
            "Discrete",
            NVIDIA_EXTS,
        );
        let hw = hardware(Os::Windows, &[rtx3080]);
        assert_eq!(hw.active().unwrap().arch, Arch::NvidiaAmpere);
        assert_eq!(
            status(&hw, &ev, "dlss-upscaling").status,
            Status::Compatible
        );
        let fg = status(&hw, &ev, "dlss-framegen");
        assert_eq!(fg.status, Status::NotApplicable);
        assert!(fg.reason.contains("RTX 40"));

        // GTX 1660 SUPER (TU116, 0x21C4): same Turing range, but no RT cores.
        let gtx1660 = profile(
            0x10DE,
            0x21C4,
            "NVIDIA GeForce GTX 1660 SUPER",
            "Discrete",
            NVIDIA_EXTS,
        );
        let hw = hardware(Os::Windows, &[gtx1660]);
        assert_eq!(hw.active().unwrap().arch, Arch::NvidiaTuring);
        let dlss = status(&hw, &ev, "dlss-upscaling");
        assert_eq!(dlss.status, Status::NotApplicable);
        assert!(dlss.reason.contains("GTX 1660"));

        // Pascal (GP104, 0x1B80): neither DLSS nor Frame Generation.
        let gtx1080 = profile(
            0x10DE,
            0x1B80,
            "NVIDIA GeForce GTX 1080",
            "Discrete",
            NVIDIA_EXTS,
        );
        let hw = hardware(Os::Windows, &[gtx1080]);
        assert_eq!(hw.active().unwrap().arch, Arch::NvidiaOlder);
        assert_eq!(
            status(&hw, &ev, "dlss-upscaling").status,
            Status::NotApplicable
        );
        assert_eq!(
            status(&hw, &ev, "dlss-framegen").status,
            Status::NotApplicable
        );
    }

    #[test]
    fn intel_arc_runs_xess_through_xmx_and_is_not_offered_dlss() {
        let arc = profile(
            0x8086,
            0xE20B,
            "Intel(R) Arc(TM) B580 Graphics",
            "Discrete",
            INTEL_EXTS,
        );
        let hw = hardware(Os::Windows, &[arc]);
        let gpu = hw.active().unwrap();
        assert_eq!(gpu.arch, Arch::IntelArc);
        let ev = Evidence::default();
        let xess = status(&hw, &ev, "xess-upscaling");
        assert_eq!(xess.status, Status::Compatible);
        assert!(xess.requirement.contains("Intel Arc"));
        assert_eq!(
            status(&hw, &ev, "dlss-upscaling").status,
            Status::NotApplicable
        );
        assert_eq!(
            status(&hw, &ev, "dlss-framegen").status,
            Status::NotApplicable
        );
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(fsr.status, Status::Compatible);
        assert!(fsr.requirement.contains("FSR 3.1.6"));
        assert_eq!(status(&hw, &ev, "fsr-framegen").status, Status::Compatible);

        // An old Intel iGPU (UHD 630, 0x3E9B) is below XeSS's requirement.
        let uhd = profile(
            0x8086,
            0x3E9B,
            "Intel(R) UHD Graphics 630",
            "Integrated",
            &[],
        );
        let hw = hardware(Os::Windows, &[uhd]);
        assert_eq!(hw.active().unwrap().arch, Arch::IntelOther);
        assert_eq!(
            status(&hw, &ev, "xess-upscaling").status,
            Status::NotApplicable
        );

        // Xe-LP integrated graphics (UHD 770, 0x4680) are listed for XeSS SR.
        let uhd770 = profile(
            0x8086,
            0x4680,
            "Intel(R) UHD Graphics 770",
            "Integrated",
            INTEL_EXTS,
        );
        let hw = hardware(Os::Windows, &[uhd770]);
        assert_eq!(hw.active().unwrap().arch, Arch::IntelIrisXe);
        assert_eq!(
            status(&hw, &ev, "xess-upscaling").status,
            Status::Compatible
        );
    }

    #[test]
    fn xess_on_non_intel_needs_the_vulkan_features_intel_lists() {
        let ev = Evidence::default();
        let bare = profile(
            0x1002,
            0x744C,
            "AMD Radeon RX 7900 XT",
            "Discrete",
            &["VK_KHR_swapchain"],
        );
        let hw = hardware(Os::Windows, &[bare]);
        let xess = status(&hw, &ev, "xess-upscaling");
        assert_eq!(xess.status, Status::UnsupportedConfiguration);
        assert!(
            xess.reason.contains("VK_EXT_mutable_descriptor_type"),
            "{}",
            xess.reason
        );

        // With the extension but on Vulkan 1.2 without the dot-product extension:
        let mut v12 = profile(
            0x1002,
            0x744C,
            "AMD Radeon RX 7900 XT",
            "Discrete",
            &["VK_EXT_mutable_descriptor_type"],
        );
        v12.api_version = "Vulkan 1.2.200".into();
        let hw = hardware(Os::Windows, &[v12]);
        let xess = status(&hw, &ev, "xess-upscaling");
        assert_eq!(xess.status, Status::UnsupportedConfiguration);
        assert!(
            xess.reason.contains("shaderIntegerDotProduct"),
            "{}",
            xess.reason
        );
    }

    #[test]
    fn linux_evaluation_uses_the_native_components_and_keeps_windows_dlls_out() {
        let hw = rx7900xt(Os::Linux, "26.10.1");
        let mut ev = Evidence::default();
        ev.upscaling = "FSR 1.0".into();
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(fsr.status, Status::NotApplicable);
        assert!(fsr.reason.contains("Windows only"));
        assert_eq!(
            status(&hw, &ev, "dlss-upscaling").status,
            Status::NotApplicable
        );
        assert_eq!(
            status(&hw, &ev, "xess-upscaling").status,
            Status::NotApplicable
        );
        assert_eq!(
            status(&hw, &ev, "fsr-framegen").status,
            Status::NotApplicable
        );
        assert_eq!(
            status(&hw, &ev, "video-decoder").status,
            Status::NotApplicable
        );

        let spatial = status(&hw, &ev, "native-spatial");
        assert_eq!(spatial.status, Status::Enabled);
        ev.upscaling = "Off".into();
        assert_eq!(status(&hw, &ev, "native-spatial").status, Status::Installed);

        // ReShade on Linux: an installed layer is shared by the system; EmblemWeave only switches it.
        assert_eq!(status(&hw, &ev, "reshade").status, Status::Compatible);
        ev.reshade_installed = true;
        ev.re_shade = true;
        let r = status(&hw, &ev, "reshade");
        assert_eq!(r.status, Status::Enabled);
        ev.reshade_logged = true;
        // A past log alone is not a live confirmation.
        assert_eq!(status(&hw, &ev, "reshade").status, Status::Enabled);
        ev.game_running = true;
        let r = status(&hw, &ev, "reshade");
        assert_eq!(r.status, Status::Active);
    }

    #[test]
    fn native_components_report_enabled_and_runtime_confirmed_active() {
        let hw = rx7900xt(Os::Windows, "26.10.1");
        let mut ev = Evidence::default();
        let c = status(&hw, &ev, "adaptive-controller");
        assert_eq!(c.status, Status::Installed);
        ev.controller = true;
        let c = status(&hw, &ev, "adaptive-controller");
        assert_eq!(c.status, Status::Enabled);
        ev.live_controller = Some(true);
        let c = status(&hw, &ev, "adaptive-controller");
        assert_eq!(c.status, Status::Active);
        assert!(c.runtime.contains("perf_status.json"));
        ev.live_controller = Some(false);
        assert_eq!(
            status(&hw, &ev, "adaptive-controller").status,
            Status::Enabled
        );

        ev.shader_precompile = true;
        assert_eq!(status(&hw, &ev, "shader-cache").status, Status::Enabled);
        ev.shader_precompile = false;
        assert_eq!(status(&hw, &ev, "shader-cache").status, Status::Installed);
    }

    #[test]
    fn reshade_status_uses_the_layer_allow_list_and_log() {
        let hw = rx7900xt(Os::Windows, "26.10.1");
        let mut ev = Evidence::default();
        let r = status(&hw, &ev, "reshade");
        assert_eq!(r.status, Status::Compatible);
        assert!(r.reason.contains("reshade.me"));
        ev.reshade_installed = true;
        assert_eq!(status(&hw, &ev, "reshade").status, Status::Installed);
        ev.re_shade = true;
        assert_eq!(status(&hw, &ev, "reshade").status, Status::Enabled);
        ev.reshade_logged = true;
        assert_eq!(status(&hw, &ev, "reshade").status, Status::Enabled);
        ev.game_running = true;
        assert_eq!(status(&hw, &ev, "reshade").status, Status::Active);
        ev.game_running = false;
        assert_eq!(status(&hw, &ev, "reshade").status, Status::Enabled);
    }

    #[test]
    fn no_gpu_reports_unsupported_for_gpu_gated_components_but_not_native_ones() {
        let hw = hardware(Os::Windows, &[]);
        let ev = Evidence::default();
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert_eq!(fsr.status, Status::UnsupportedConfiguration);
        assert!(fsr.reason.contains("No Vulkan GPU"));
        assert_eq!(
            status(&hw, &ev, "reshade").status,
            Status::UnsupportedConfiguration
        );
        assert!(!fsr.status.installable());
        let c = status(&hw, &ev, "adaptive-controller");
        assert_eq!(c.status, Status::Installed);
    }

    #[test]
    fn multiple_gpus_use_the_active_adapter_not_the_first() {
        let integrated = profile(
            0x8086,
            0x9A49,
            "Intel(R) Iris(R) Xe Graphics",
            "Integrated",
            INTEL_EXTS,
        );
        let discrete = profile(
            0x1002,
            0x744C,
            "AMD Radeon RX 7900 XT",
            "Discrete",
            AMD_EXTS,
        );
        let mut config = Config::default();
        config.graphics.gpu = "Automatic".into();
        let mut hw = from_profiles(&config, &[integrated.clone(), discrete.clone()]);
        // fsr-upscaling is Windows-only; set the OS so the GPU rule runs on every CI host.
        hw.os = Os::Windows;
        assert_eq!(hw.active_gpu, Some(1));
        assert!(hw.gpus[1].active && !hw.gpus[0].active);
        let ev = Evidence::default();
        assert!(status(&hw, &ev, "fsr-upscaling")
            .requirement
            .contains("RDNA 3"));
        assert_eq!(
            status(&hw, &ev, "dlss-upscaling").status,
            Status::NotApplicable
        );

        // Forcing the integrated adapter changes every verdict to that GPU.
        config.graphics.gpu = "Integrated".into();
        let mut hw = from_profiles(&config, &[integrated, discrete]);
        hw.os = Os::Windows;
        assert_eq!(hw.active_gpu, Some(0));
        let fsr = status(&hw, &ev, "fsr-upscaling");
        assert!(
            fsr.requirement.contains("older or unidentified")
                || fsr.requirement.contains("FSR 3.1.6")
        );
    }

    #[test]
    fn report_serialises_for_the_cli_and_every_component_is_present() {
        let hw = rx7900xt(Os::Windows, "26.10.1");
        let ev = Evidence::default();
        let report = Report {
            hardware: hw.clone(),
            components: assess_all(&hw, &ev),
        };
        assert_eq!(report.components.len(), CATALOG.len());
        assert_eq!(report.components.len(), 11);
        let value = serde_json::to_value(&report).expect("report JSON");
        assert_eq!(value["hardware"]["gpus"][0]["device_id"], 0x744C);
        assert_eq!(value["hardware"]["gpus"][0]["arch"], "amd-rdna3");
        let fsr = report
            .components
            .iter()
            .find(|c| c.id == "fsr-upscaling")
            .expect("fsr entry");
        // serde turns the field name into the report key.
        assert_eq!(value["components"][0]["id"], "fsr-upscaling");
        assert_eq!(value["components"][0]["status"], "compatible");
        assert_eq!(fsr.status, Status::Compatible);
    }

    #[test]
    fn every_assessment_carries_a_reason_and_a_requirement() {
        for (os, driver) in [
            (Os::Windows, "26.10.1"),
            (Os::Windows, "25.5.1"),
            (Os::Linux, "26.10.1"),
        ] {
            let hw = rx7900xt(os, driver);
            let ev = Evidence::default();
            for a in assess_all(&hw, &ev) {
                assert!(!a.reason.is_empty(), "{} on {os:?} has no reason", a.id);
                assert!(
                    !a.requirement.is_empty(),
                    "{} on {os:?} has no requirement",
                    a.id
                );
                assert!(!a.available_version.is_empty(), "{} has no version", a.id);
            }
        }
    }
}
