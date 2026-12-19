//! Vulkan layer discovery, conflict detection and per-game activation.
//!
//! EmblemWeave reads the manifests the loader would read (user XDG folders,
//! system folders and `VK_ADD_LAYER_PATH`/`VK_LAYER_PATH`), reports what is
//! installed, and builds per-process environment variables for the next game
//! launch. A layer switched off here stays installed for every other
//! application; a layer switched on is enabled only for the child process.
//! The optional downloader in `vk_layer_download` adds missing known layers as
//! user-level copies; it never removes or rewrites existing manifests or
//! system files.
//!
//! The loader's own rules are followed: an implicit layer is active unless its
//! `disable_environment` is set (and, when it declares `enable_environment`,
//! only while that is set); an explicit layer is active only when the
//! application or `VK_INSTANCE_LAYERS` asks for it. `VK_LOADER_LAYERS_DISABLE`
//! is used for layers that do not declare a disable variable.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How the user wants one layer handled for the next game launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Leave the loader's normal decision alone.
    Auto,
    /// Force the layer on for the game process only.
    On,
    /// Force the layer off for the game process only.
    Off,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Auto => "Auto",
            Mode::On => "On",
            Mode::Off => "Off",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::On => "on",
            Mode::Off => "off",
        }
    }

    pub fn parse(word: &str) -> Option<Mode> {
        match word.trim().to_ascii_lowercase().as_str() {
            "" | "auto" | "default" => Some(Mode::Auto),
            "on" | "1" | "true" | "enable" | "enabled" => Some(Mode::On),
            "off" | "0" | "false" | "disable" | "disabled" => Some(Mode::Off),
            _ => None,
        }
    }
}

/// What a layer is for. The category drives conflict checks and the UI text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    PostProcess,
    Overlay,
    Diagnostics,
    Capture,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::PostProcess => "Post-processing",
            Kind::Overlay => "Overlay",
            Kind::Diagnostics => "Diagnostics",
            Kind::Capture => "Capture",
            Kind::Other => "Other",
        }
    }
}

/// One layer manifest the loader can see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub name: String,
    pub description: String,
    pub kind: Kind,
    /// `implicit` or `explicit`.
    pub layer_type: String,
    pub manifest: PathBuf,
    pub library: Option<PathBuf>,
    pub library_missing: bool,
    pub enable_environment: BTreeMap<String, String>,
    pub disable_environment: BTreeMap<String, String>,
    /// True when the loader would load it with the current environment and no
    /// application request. Explicit layers are false here.
    pub active_by_default: bool,
    /// True when the layer is active for the next launch with the current
    /// environment and the user's per-game mode.
    pub active: bool,
    /// Why it is active or not, for the UI.
    pub state: String,
}

/// One conflict or warning found in the installed layer set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub severity: Severity,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Error,
}

/// The complete scan result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub layers: Vec<Layer>,
    pub conflicts: Vec<Conflict>,
    pub gamescope: bool,
}

/// Known layer names and descriptions. Matching is case-insensitive and
/// substring-based so vendor manifest renames still land in the right bucket.
fn classify(name: &str, description: &str, library: &str) -> (Kind, &'static str) {
    let hay = format!("{name} {description} {library}").to_ascii_lowercase();
    if hay.contains("reshade") {
        return (Kind::PostProcess, "ReShade");
    }
    if hay.contains("vkbasalt") {
        return (Kind::PostProcess, "vkBasalt");
    }
    if hay.contains("vkshade") {
        return (Kind::PostProcess, "vkShade");
    }
    if hay.contains("mako") {
        return (Kind::PostProcess, "MAKO");
    }
    if hay.contains("mangohud") || hay.contains("mangoapp") {
        return (Kind::Overlay, "MangoHud");
    }
    if hay.contains("steam_overlay") || hay.contains("steam overlay") {
        return (Kind::Overlay, "Steam overlay");
    }
    if hay.contains("obs") && hay.contains("hook") {
        return (Kind::Capture, "OBS game capture");
    }
    if hay.contains("validation")
        || hay.contains("api_dump")
        || hay.contains("gfxreconstruct")
        || hay.contains("renderdoc")
    {
        return (Kind::Diagnostics, "Vulkan diagnostics");
    }
    (Kind::Other, "")
}

fn known_label(name: &str, description: &str, library: &str) -> Option<&'static str> {
    let (_, label) = classify(name, description, library);
    (!label.is_empty()).then_some(label)
}

fn env_map(value: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(obj) = value.and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                out.insert(k.clone(), s.to_string());
            } else if let Some(b) = v.as_bool() {
                out.insert(k.clone(), if b { "1" } else { "0" }.to_string());
            } else if let Some(n) = v.as_i64() {
                out.insert(k.clone(), n.to_string());
            }
        }
    }
    out
}

fn expand_library(manifest_dir: &Path, raw: &str) -> String {
    raw.replace("${ORIGIN}", &manifest_dir.display().to_string())
        .replace("$ORIGIN", &manifest_dir.display().to_string())
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut i, mut j) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while i < t.len() {
        if j < p.len() && (p[j] == b'?' || p[j] == t[i]) {
            i += 1;
            j += 1;
        } else if j < p.len() && p[j] == b'*' {
            star = Some(j);
            j += 1;
            mark = i;
        } else if let Some(s) = star {
            j = s + 1;
            mark += 1;
            i = mark;
        } else {
            return false;
        }
    }
    while j < p.len() && p[j] == b'*' {
        j += 1;
    }
    j == p.len()
}

fn add_ld_so_conf(path: &Path, seen_conf: &mut BTreeSet<PathBuf>, dirs: &mut Vec<PathBuf>) {
    if !seen_conf.insert(path.to_path_buf()) {
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let base = path.parent().unwrap_or_else(|| Path::new("/etc"));
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("include ") {
            let pattern = rest.trim();
            if pattern.is_empty() {
                continue;
            }
            let full = if Path::new(pattern).is_absolute() {
                PathBuf::from(pattern)
            } else {
                base.join(pattern)
            };
            let parent = full.parent().unwrap_or(base);
            let Some(pat) = full.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Ok(entries) = std::fs::read_dir(parent) else {
                continue;
            };
            let mut files: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| glob_match(pat, name))
                })
                .collect();
            files.sort();
            for file in files {
                add_ld_so_conf(&file, seen_conf, dirs);
            }
        } else {
            let dir = if Path::new(line).is_absolute() {
                PathBuf::from(line)
            } else {
                base.join(line)
            };
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
}

/// Folders the dynamic linker searches for a bare `library_path` name, in
/// addition to the manifest's own folder. The Vulkan loader passes such a name
/// to `dlopen`, so Arch and Debian manifests normally name a `.so` that lives
/// in `/usr/lib*`, not beside the JSON file.
fn library_search_dirs(env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path) = env.get("LD_LIBRARY_PATH") {
        for part in path.split(instance_layers_sep()).filter(|s| !s.is_empty()) {
            let dir = PathBuf::from(part);
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    let mut seen_conf = BTreeSet::new();
    add_ld_so_conf(Path::new("/etc/ld.so.conf"), &mut seen_conf, &mut dirs);
    for standard in [
        "/usr/local/lib",
        "/usr/local/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/lib",
        "/lib64",
    ] {
        let dir = PathBuf::from(standard);
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    for root in ["/usr/lib", "/lib"] {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut multiarch: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with("-linux-gnu"))
            })
            .collect();
        multiarch.sort();
        for dir in multiarch {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

fn resolve_library(manifest_dir: &Path, raw: &str, search_dirs: &[PathBuf]) -> Option<PathBuf> {
    if raw.trim().is_empty() {
        return None;
    }
    let expanded = expand_library(manifest_dir, raw);
    let path = PathBuf::from(&expanded);
    if path.is_absolute() {
        return path.is_file().then_some(path);
    }
    if expanded.contains('/') || expanded.contains('\\') {
        let candidate = manifest_dir.join(path);
        return candidate.is_file().then_some(candidate);
    }
    let local = manifest_dir.join(&path);
    if local.is_file() {
        return Some(local);
    }
    for dir in search_dirs {
        let candidate = dir.join(&path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// The loader decides whether a layer is implicit by the folder its manifest
/// sits in, not by `layer.type` (which is normally `GLOBAL` for both kinds).
fn layer_type_for(manifest_dir: &Path, declared: &str) -> String {
    let folder = manifest_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if folder == "implicit_layer.d" {
        "implicit".into()
    } else if folder == "explicit_layer.d" {
        "explicit".into()
    } else if declared == "implicit" || declared == "explicit" {
        declared.to_string()
    } else {
        "explicit".into()
    }
}

/// Parse one manifest. Returns `None` for a file that is not a layer manifest
/// (for example a JSON file with no `layer` object).
fn parse_manifest_with_search(path: &Path, text: &str, search_dirs: &[PathBuf]) -> Option<Layer> {
    let root: Value = serde_json::from_str(text).ok()?;
    let layer = root.get("layer")?;
    let name = layer.get("name")?.as_str()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let description = layer
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let declared = layer
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let raw_lib = layer
        .get("library_path")
        .and_then(Value::as_str)
        .unwrap_or("");
    let manifest_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let layer_type = layer_type_for(manifest_dir, &declared);
    let resolved = resolve_library(manifest_dir, raw_lib, search_dirs);
    let library_missing = resolved.is_none();
    let library = resolved.or_else(|| {
        if raw_lib.trim().is_empty() {
            None
        } else {
            let expanded = expand_library(manifest_dir, raw_lib);
            let path = PathBuf::from(&expanded);
            if path.is_absolute() || raw_lib.contains('/') || raw_lib.contains("$ORIGIN") {
                Some(path)
            } else {
                // Show the bare soname the manifest asked for, not a made-up
                // path beside the manifest.
                Some(PathBuf::from(raw_lib))
            }
        }
    });
    let enable_environment = env_map(layer.get("enable_environment"));
    let disable_environment = env_map(layer.get("disable_environment"));
    let (kind, _) = classify(
        &name,
        &description,
        &library
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
    );
    Some(Layer {
        name,
        description,
        kind,
        layer_type,
        manifest: path.to_path_buf(),
        library,
        library_missing,
        enable_environment,
        disable_environment,
        active_by_default: false,
        active: false,
        state: String::new(),
    })
}

fn env_matches(env: &BTreeMap<String, String>, key: &str, want: &str) -> bool {
    env.get(key).is_some_and(|v| v == want)
}

/// The loader's disable switches for a layer: the manifest's own
/// Separator the Vulkan loader uses for `VK_INSTANCE_LAYERS` (the OS path separator).
fn instance_layers_sep() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}

/// `disable_environment`, plus `VK_LOADER_LAYERS_DISABLE` entries.
fn disabled_by_env(layer: &Layer, env: &BTreeMap<String, String>) -> bool {
    if layer
        .disable_environment
        .iter()
        .any(|(k, v)| env_matches(env, k, v))
    {
        return true;
    }
    if let Some(list) = env.get("VK_LOADER_LAYERS_DISABLE") {
        for item in list.split(',') {
            let item = item.trim();
            if item == layer.name || item == "~all~" {
                return true;
            }
        }
    }
    false
}

fn enabled_by_env(layer: &Layer, env: &BTreeMap<String, String>) -> bool {
    if layer
        .enable_environment
        .iter()
        .any(|(k, v)| env_matches(env, k, v))
    {
        return true;
    }
    if let Some(list) = env.get("VK_INSTANCE_LAYERS") {
        if list
            .split(instance_layers_sep())
            .any(|s| s.trim() == layer.name)
        {
            return true;
        }
    }
    if let Some(list) = env.get("VK_LOADER_LAYERS_ENABLE") {
        if list.split(',').any(|s| s.trim() == layer.name) {
            return true;
        }
    }
    false
}

fn mode_for(modes: &BTreeMap<String, String>, name: &str) -> Mode {
    modes
        .get(name)
        .and_then(|w| Mode::parse(w))
        .unwrap_or(Mode::Auto)
}

/// Apply the loader rules and the user's per-game mode to one layer.
fn resolve_state(layer: &mut Layer, env: &BTreeMap<String, String>, mode: Mode) {
    let implicit = layer.layer_type == "implicit";
    let env_disabled = disabled_by_env(layer, env);
    let env_enabled = enabled_by_env(layer, env);
    let enable_required = !layer.enable_environment.is_empty();
    let default_on = implicit && !env_disabled && (!enable_required || env_enabled);
    layer.active_by_default = default_on;
    layer.active = match mode {
        Mode::On => !layer.library_missing,
        Mode::Off => false,
        Mode::Auto => default_on && !layer.library_missing,
    };
    layer.state = if layer.library_missing {
        "manifest found, library missing".to_string()
    } else if mode == Mode::Off {
        "off for this game".to_string()
    } else if mode == Mode::On {
        "on for this game".to_string()
    } else if layer.active {
        "active".to_string()
    } else if implicit && env_disabled {
        "disabled by environment".to_string()
    } else if implicit && enable_required && !env_enabled {
        "waiting for its enable variable".to_string()
    } else if implicit {
        "implicit, inactive".to_string()
    } else {
        "explicit, not requested".to_string()
    };
}

/// Scan the given manifest folders with the given environment. Pure enough for
/// tests: no process environment or real home folder is read here.
pub fn scan_in(
    manifest_dirs: &[PathBuf],
    env: &BTreeMap<String, String>,
    modes: &BTreeMap<String, String>,
) -> Report {
    let mut layers = Vec::new();
    let mut seen_manifests = BTreeSet::new();
    let search_dirs = library_search_dirs(env);
    for dir in manifest_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            })
            .collect();
        files.sort();
        for path in files {
            let key = path.canonicalize().unwrap_or_else(|_| path.clone());
            if !seen_manifests.insert(key) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(mut layer) = parse_manifest_with_search(&path, &text, &search_dirs) {
                let mode = mode_for(modes, &layer.name);
                resolve_state(&mut layer, env, mode);
                layers.push(layer);
            }
        }
    }
    layers.sort_by(|a, b| a.name.cmp(&b.name).then(a.manifest.cmp(&b.manifest)));
    // A broken system manifest and a complete user-level copy for the same
    // layer name are normal after the downloader repairs a missing library.
    // Hide the broken copy when the loader has a usable one to use instead.
    let usable: BTreeMap<String, usize> =
        layers
            .iter()
            .filter(|l| !l.library_missing)
            .fold(BTreeMap::new(), |mut counts, l| {
                *counts.entry(l.name.clone()).or_insert(0) += 1;
                counts
            });
    layers.retain(|l| !l.library_missing || usable.get(&l.name).copied().unwrap_or(0) == 0);

    let mut conflicts = Vec::new();
    let mut by_name: BTreeMap<&str, Vec<&Layer>> = BTreeMap::new();
    for l in &layers {
        by_name.entry(l.name.as_str()).or_default().push(l);
    }
    for (name, group) in &by_name {
        if group.len() > 1 {
            conflicts.push(Conflict {
                severity: Severity::Warning,
                title: format!("Duplicate layer manifest: {name}"),
                detail: format!(
                    "{} manifests declare this layer ({}). The loader uses one of them; remove or move the extra manifest if the wrong library loads.",
                    group.len(),
                    group
                        .iter()
                        .map(|l| l.manifest.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }
    }
    for l in &layers {
        if l.library_missing {
            conflicts.push(Conflict {
                severity: Severity::Error,
                title: format!("{} has no library", l.name),
                detail: format!(
                    "The manifest {} names {}, which was not found in the layer folder or the library search paths. The loader will skip or reject this layer.",
                    l.manifest.display(),
                    l.library
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "(no library_path)".into())
                ),
            });
        }
    }
    let active_post: Vec<&Layer> = layers
        .iter()
        .filter(|l| l.kind == Kind::PostProcess && l.active)
        .collect();
    if active_post.len() > 1 {
        conflicts.push(Conflict {
            severity: Severity::Warning,
            title: "More than one post-processing layer is active".into(),
            detail: format!(
                "{} are active for the next launch. Their order is the loader's manifest order, and two post-processing layers can fight over the same image. Keep one on and switch the others off for this game.",
                active_post
                    .iter()
                    .map(|l| format!("{} ({})", l.name, known_label(&l.name, &l.description, "").unwrap_or("post-processing")))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    }
    let active_overlay = layers.iter().any(|l| {
        l.kind == Kind::Overlay && l.active && l.name.to_ascii_lowercase().contains("steam")
    });
    if active_overlay && !active_post.is_empty() {
        conflicts.push(Conflict {
            severity: Severity::Warning,
            title: "Steam overlay and a post-processing layer are both active".into(),
            detail: "Steam's overlay layer and ReShade/vkBasalt/vkShade can interfere with each other's swapchain hooks. If the overlay or effects disappear, switch one off for this game and test again.".into(),
        });
    }
    let gamescope = env.contains_key("GAMESCOPE_WAYLAND_DISPLAY")
        || env
            .get("XDG_CURRENT_DESKTOP")
            .is_some_and(|v| v.to_ascii_lowercase().contains("gamescope"));
    Report {
        layers,
        conflicts,
        gamescope,
    }
}

/// The manifest folders the Vulkan loader reads, in the order the loader
/// searches them, plus `VK_ADD_LAYER_PATH`/`VK_LAYER_PATH` entries.
pub fn manifest_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    if let Some(path) = std::env::var_os("VK_ADD_LAYER_PATH") {
        for part in std::env::split_paths(&path) {
            push(part);
        }
    }
    if let Some(path) = std::env::var_os("VK_LAYER_PATH") {
        for part in std::env::split_paths(&path) {
            push(part);
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let xdg_data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let xdg_config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".config")));
    if let Some(d) = &xdg_data {
        push(d.join("vulkan/implicit_layer.d"));
        push(d.join("vulkan/explicit_layer.d"));
    }
    if let Some(d) = &xdg_config {
        push(d.join("vulkan/implicit_layer.d"));
        push(d.join("vulkan/explicit_layer.d"));
    }
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for part in data_dirs.split(':').filter(|s| !s.is_empty()) {
        push(PathBuf::from(part).join("vulkan/implicit_layer.d"));
        push(PathBuf::from(part).join("vulkan/explicit_layer.d"));
    }
    push(PathBuf::from("/etc/vulkan/implicit_layer.d"));
    push(PathBuf::from("/etc/vulkan/explicit_layer.d"));
    dirs
}

fn process_env() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

struct Cache {
    at: Instant,
    report: Report,
}

static CACHE: OnceLock<Mutex<Option<Cache>>> = OnceLock::new();

/// Cached scan for the UI (five seconds). The launch path calls [`scan`]
/// directly so it always uses the current environment.
pub fn cached(modes: &BTreeMap<String, String>) -> Report {
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = guard.as_ref() {
        if c.at.elapsed() < Duration::from_secs(5) {
            // Re-apply the modes to the cached layers without re-reading files.
            let mut report = c.report.clone();
            let env = process_env();
            for l in &mut report.layers {
                resolve_state(l, &env, mode_for(modes, &l.name));
            }
            return report;
        }
    }
    let report = scan(modes);
    *guard = Some(Cache {
        at: Instant::now(),
        report: report.clone(),
    });
    report
}

/// Scan the real loader folders with the current process environment.
pub fn scan(modes: &BTreeMap<String, String>) -> Report {
    scan_in(&manifest_dirs(), &process_env(), modes)
}

/// Drop the short UI cache after the layer files change.
pub fn invalidate_cache() {
    if let Some(lock) = CACHE.get() {
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Environment variables for the next game process that implement the user's
/// per-game layer choices. Nothing here changes the system or another process.
pub fn launch_env(report: &Report, modes: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let inherited = process_env();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut enable: Vec<String> = inherited
        .get("VK_INSTANCE_LAYERS")
        .map(|list| {
            list.split(instance_layers_sep())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut disable: Vec<String> = inherited
        .get("VK_LOADER_LAYERS_DISABLE")
        .map(|list| {
            list.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut add_paths: Vec<PathBuf> = std::env::var_os("VK_ADD_LAYER_PATH")
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default();
    let mut changed_paths = false;
    for layer in &report.layers {
        let mode = mode_for(modes, &layer.name);
        match mode {
            Mode::Auto => {}
            Mode::On => {
                if layer.library_missing {
                    continue;
                }
                disable.retain(|name| name != &layer.name);
                if !enable.contains(&layer.name) {
                    enable.push(layer.name.clone());
                }
                if let Some(dir) = layer.manifest.parent() {
                    if !add_paths.iter().any(|p| p == dir) {
                        add_paths.push(dir.to_path_buf());
                        changed_paths = true;
                    }
                }
                // A manifest's own disable variable would otherwise win over
                // VK_INSTANCE_LAYERS; clear it for this child only.
                for key in layer.disable_environment.keys() {
                    out.push((key.clone(), "0".into()));
                }
            }
            Mode::Off => {
                enable.retain(|name| name != &layer.name);
                if !layer.disable_environment.is_empty() {
                    for (key, value) in &layer.disable_environment {
                        out.push((key.clone(), value.clone()));
                    }
                } else if !disable.contains(&layer.name) {
                    disable.push(layer.name.clone());
                }
            }
        }
    }
    if !enable.is_empty() {
        out.push((
            "VK_INSTANCE_LAYERS".into(),
            enable.join(&instance_layers_sep().to_string()),
        ));
    }
    if !disable.is_empty() {
        out.push(("VK_LOADER_LAYERS_DISABLE".into(), disable.join(",")));
    }
    if changed_paths {
        if let Ok(joined) = std::env::join_paths(&add_paths) {
            out.push((
                "VK_ADD_LAYER_PATH".into(),
                joined.to_string_lossy().into_owned(),
            ));
        }
    }
    out
}

/// A short summary for the Graphics page header.
pub fn summary(report: &Report) -> String {
    let active = report.layers.iter().filter(|l| l.active).count();
    let errors = report
        .conflicts
        .iter()
        .filter(|c| c.severity == Severity::Error)
        .count();
    let warnings = report.conflicts.len() - errors;
    if report.layers.is_empty() {
        "No Vulkan layers found in the user or system layer folders.".into()
    } else if errors + warnings == 0 {
        format!(
            "{} layer manifest(s), {} active for the next launch, no conflicts.",
            report.layers.len(),
            active
        )
    } else {
        format!(
            "{} layer manifest(s), {} active, {} error(s), {} warning(s).",
            report.layers.len(),
            active,
            errors,
            warnings
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ew-vk-layers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_manifest(
        dir: &Path,
        file: &str,
        name: &str,
        kind: &str,
        lib: &str,
        extra: &str,
    ) -> PathBuf {
        let path = dir.join(file);
        let text = format!(
            "{{\"file_format_version\":\"1.0.0\",\"layer\":{{\"name\":\"{name}\",\"type\":\"{kind}\",\"library_path\":\"{lib}\",\"description\":\"{name} layer\"{extra}}}}}"
        );
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn parses_manifest_and_marks_missing_library() {
        let dir = scratch("parse");
        let lib = dir.join("libvkbasalt.so");
        std::fs::write(&lib, b"not a real library").unwrap();
        write_manifest(
            &dir,
            "vkbasalt.json",
            "VK_LAYER_VKBASALT_post_processing",
            "implicit",
            "libvkbasalt.so",
            "",
        );
        write_manifest(
            &dir,
            "missing.json",
            "VK_LAYER_reshade_1",
            "implicit",
            "libreshade.so",
            "",
        );
        let report = scan_in(&[dir], &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(report.layers.len(), 2);
        let basalt = report
            .layers
            .iter()
            .find(|l| l.name.contains("VKBASALT"))
            .unwrap();
        assert_eq!(basalt.kind, Kind::PostProcess);
        assert!(basalt.active);
        assert!(!basalt.library_missing);
        let reshade = report
            .layers
            .iter()
            .find(|l| l.name.contains("reshade"))
            .unwrap();
        assert!(reshade.library_missing);
        assert!(!reshade.active);
        assert!(report
            .conflicts
            .iter()
            .any(|c| c.severity == Severity::Error && c.title.contains("reshade")));
    }

    #[test]
    fn enable_and_disable_environment_follow_the_loader() {
        let dir = scratch("env");
        std::fs::write(dir.join("lib.so"), b"x").unwrap();
        write_manifest(
            &dir,
            "a.json",
            "VK_LAYER_VKBASALT_post_processing",
            "implicit",
            "lib.so",
            ",\"enable_environment\":{\"ENABLE_VKBASALT\":\"1\"},\"disable_environment\":{\"DISABLE_VKBASALT\":\"1\"}",
        );
        let mut env = BTreeMap::new();
        let r = scan_in(std::slice::from_ref(&dir), &env, &BTreeMap::new());
        assert!(!r.layers[0].active, "enable_environment must be set");
        env.insert("ENABLE_VKBASALT".into(), "1".into());
        let r = scan_in(std::slice::from_ref(&dir), &env, &BTreeMap::new());
        assert!(r.layers[0].active);
        env.insert("DISABLE_VKBASALT".into(), "1".into());
        let r = scan_in(&[dir], &env, &BTreeMap::new());
        assert!(!r.layers[0].active);
    }

    #[test]
    fn duplicate_and_competing_post_layers_are_reported() {
        let dir = scratch("conflict");
        std::fs::write(dir.join("a.so"), b"x").unwrap();
        std::fs::write(dir.join("b.so"), b"x").unwrap();
        write_manifest(
            &dir,
            "a.json",
            "VK_LAYER_VKBASALT_post_processing",
            "implicit",
            "a.so",
            "",
        );
        write_manifest(
            &dir,
            "b.json",
            "VK_LAYER_VKSHADE_post_processing",
            "implicit",
            "b.so",
            "",
        );
        write_manifest(
            &dir,
            "c.json",
            "VK_LAYER_VKBASALT_post_processing",
            "implicit",
            "a.so",
            "",
        );
        let r = scan_in(&[dir], &BTreeMap::new(), &BTreeMap::new());
        assert!(r
            .conflicts
            .iter()
            .any(|c| c.title.contains("Duplicate layer manifest")));
        assert!(r
            .conflicts
            .iter()
            .any(|c| c.title.contains("More than one post-processing")));
    }

    #[test]
    fn per_game_modes_build_child_only_environment() {
        let dir = scratch("modes");
        std::fs::write(dir.join("a.so"), b"x").unwrap();
        std::fs::write(dir.join("b.so"), b"x").unwrap();
        write_manifest(
            &dir,
            "basalt.json",
            "VK_LAYER_VKBASALT_post_processing",
            "implicit",
            "a.so",
            ",\"disable_environment\":{\"DISABLE_VKBASALT\":\"1\"}",
        );
        write_manifest(
            &dir,
            "shade.json",
            "VK_LAYER_VKSHADE_post_processing",
            "implicit",
            "b.so",
            "",
        );
        let mut modes = BTreeMap::new();
        modes.insert("VK_LAYER_VKBASALT_post_processing".into(), "off".into());
        modes.insert("VK_LAYER_VKSHADE_post_processing".into(), "on".into());
        let r = scan_in(std::slice::from_ref(&dir), &BTreeMap::new(), &modes);
        let env = launch_env(&r, &modes);
        assert!(env.iter().any(|(k, v)| k == "DISABLE_VKBASALT" && v == "1"));
        assert!(env
            .iter()
            .any(|(k, v)| k == "VK_INSTANCE_LAYERS" && v.contains("VK_LAYER_VKSHADE")));
        assert!(env
            .iter()
            .any(|(k, v)| k == "VK_ADD_LAYER_PATH" && v.contains(&dir.display().to_string())));
        let basalt = r
            .layers
            .iter()
            .find(|l| l.name.contains("VKBASALT"))
            .unwrap();
        assert!(!basalt.active);
        let shade = r
            .layers
            .iter()
            .find(|l| l.name.contains("VKSHADE"))
            .unwrap();
        assert!(shade.active);
    }

    #[test]
    fn explicit_layer_is_not_active_until_requested() {
        let dir = scratch("explicit");
        std::fs::write(dir.join("a.so"), b"x").unwrap();
        write_manifest(&dir, "a.json", "VK_LAYER_example", "explicit", "a.so", "");
        let r = scan_in(
            std::slice::from_ref(&dir),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(!r.layers[0].active);
        assert_eq!(r.layers[0].state, "explicit, not requested");
        let mut modes = BTreeMap::new();
        modes.insert("VK_LAYER_example".into(), "on".into());
        let r = scan_in(&[dir], &BTreeMap::new(), &modes);
        assert!(r.layers[0].active);
    }

    #[test]
    fn bare_library_name_resolves_in_loader_search_paths() {
        let dir = scratch("bare-manifest");
        let libdir = scratch("bare-lib");
        std::fs::write(libdir.join("libew_test_layer.so"), b"x").unwrap();
        write_manifest(
            &dir,
            "layer.json",
            "VK_LAYER_EW_test_bare",
            "GLOBAL",
            "libew_test_layer.so",
            "",
        );
        let mut env = BTreeMap::new();
        env.insert("LD_LIBRARY_PATH".into(), libdir.display().to_string());
        let r = scan_in(std::slice::from_ref(&dir), &env, &BTreeMap::new());
        let layer = r
            .layers
            .iter()
            .find(|l| l.name == "VK_LAYER_EW_test_bare")
            .unwrap();
        assert!(!layer.library_missing);
        assert_eq!(
            layer.library.as_deref(),
            Some(libdir.join("libew_test_layer.so").as_path())
        );
        assert!(r.conflicts.is_empty());
    }

    #[test]
    fn manifest_folder_decides_implicit_layer_despite_global_type() {
        let root = scratch("folder-kind");
        let implicit = root.join("implicit_layer.d");
        let explicit = root.join("explicit_layer.d");
        std::fs::create_dir_all(&implicit).unwrap();
        std::fs::create_dir_all(&explicit).unwrap();
        std::fs::write(implicit.join("libdev.so"), b"x").unwrap();
        std::fs::write(explicit.join("libval.so"), b"x").unwrap();
        write_manifest(
            &implicit,
            "device.json",
            "VK_LAYER_MESA_device_select",
            "GLOBAL",
            "libdev.so",
            "",
        );
        write_manifest(
            &explicit,
            "validation.json",
            "VK_LAYER_KHRONOS_validation",
            "GLOBAL",
            "libval.so",
            "",
        );
        let r = scan_in(&[implicit, explicit], &BTreeMap::new(), &BTreeMap::new());
        let device = r
            .layers
            .iter()
            .find(|l| l.name == "VK_LAYER_MESA_device_select")
            .unwrap();
        let validation = r
            .layers
            .iter()
            .find(|l| l.name == "VK_LAYER_KHRONOS_validation")
            .unwrap();
        assert_eq!(device.layer_type, "implicit");
        assert!(device.active_by_default);
        assert!(device.active);
        assert_eq!(validation.layer_type, "explicit");
        assert!(!validation.active_by_default);
        assert!(!validation.active);
    }

    #[test]
    fn complete_user_copy_hides_broken_duplicate() {
        let root = scratch("user-repair");
        let system = root.join("system/explicit_layer.d");
        let user = root.join("user/explicit_layer.d");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(user.join("libVkLayer_example.so"), b"x").unwrap();
        write_manifest(
            &system,
            "VkLayer_example.json",
            "VK_LAYER_EW_example",
            "GLOBAL",
            "libVkLayer_example.so",
            "",
        );
        write_manifest(
            &user,
            "VkLayer_example.json",
            "VK_LAYER_EW_example",
            "GLOBAL",
            "libVkLayer_example.so",
            "",
        );
        let r = scan_in(&[user, system], &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(r.layers.len(), 1);
        assert!(!r.layers[0].library_missing);
        assert!(r.conflicts.is_empty());
    }
}
