//! Lightweight launcher extensions.
//!
//! EmblemWeave's first extension layer is deliberately small and safe. It is
//! inspired by the useful parts of a plugin manager (discovery, metadata,
//! enable/disable, persistent preferences, dependency checks, error isolation
//! and clean removal) without importing a plugin runtime, a JavaScript engine,
//! a network store or executable loading.
//!
//! There are two kinds of entries:
//!
//! - **Built-in modules** that expose launcher features the user can switch
//!   off: `controller-navigation`, `handheld-profiles`, `steam-integration`
//!   and `gamescope-helper`. Disabling one hides or stops that feature without
//!   touching game code, saves or engine files.
//! - **User extension packs**: declarative JSON files in
//!   `<data folder>/extensions/<id>.json`. They cannot execute code. They add
//!   named profile patches for the existing Graphics and Performance settings.
//!   Unknown keys, invalid values, incompatible API versions, duplicate ids
//!   and missing dependencies are rejected per entry, so one bad file never
//!   stops the launcher or affects another entry.
//!
//! Each load writes a small log to `<data folder>/logs/extensions.log` with
//! what was enabled, disabled, skipped or rejected. Nothing here starts a
//! process or daemon, and removal deletes only the user's own JSON file.

use crate::config::{Graphics, Performance};
use crate::device::{DeviceProfile, KNOWN_REQUIREMENTS};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Extension manifest API understood by this launcher.
pub const API_VERSION: u32 = 1;

pub const CONTROLLER_NAV: &str = "controller-navigation";
pub const HANDHELD_PROFILES: &str = "handheld-profiles";
pub const STEAM_INTEGRATION: &str = "steam-integration";
pub const GAMESCOPE_HELPER: &str = "gamescope-helper";

/// Saved enable/disable state. Absent ids are enabled, so a fresh config has
/// every built-in module on and a newly installed pack starts enabled.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionPrefs {
    pub disabled: Vec<String>,
}

impl ExtensionPrefs {
    pub fn is_enabled(&self, id: &str) -> bool {
        !self.disabled.iter().any(|d| d == id)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        self.disabled.retain(|d| d != id);
        if !enabled {
            self.disabled.push(id.to_string());
        }
        self.normalize();
    }

    /// Keep the list sorted, unique and free of empty ids so config diffs and
    /// tests stay deterministic.
    pub fn normalize(&mut self) {
        self.disabled.retain(|d| !d.trim().is_empty());
        self.disabled.sort();
        self.disabled.dedup();
    }
}

/// A user extension manifest. `#[serde(deny_unknown_fields)]` makes typos and
/// unsupported capabilities a clear per-entry error instead of silently
/// ignoring them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub profiles: Vec<ExtensionProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub patch: ProfilePatch,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfilePatch {
    pub graphics: GraphicsPatch,
    pub performance: PerformancePatch,
}

/// The Graphics fields an extension may suggest. It is intentionally a subset
/// of the engine's settings: no save paths, mods, controls or audio.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GraphicsPatch {
    pub resolution: Option<String>,
    pub display_mode: Option<String>,
    pub vsync: Option<bool>,
    pub frame_limit: Option<u32>,
    pub render_scale: Option<f32>,
    pub upscaling: Option<String>,
    pub sharpening: Option<String>,
    pub quality: Option<String>,
    pub scene_scale: Option<u32>,
    pub astc_quality: Option<String>,
    pub frame_gen: Option<String>,
    pub compile_threads: Option<u32>,
    pub compile_priority: Option<String>,
    pub compile_eco: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PerformancePatch {
    pub controller: Option<bool>,
    pub mode: Option<String>,
    pub target_fps: Option<u32>,
    pub adaptive_mip: Option<bool>,
    pub max_mip_bias: Option<f32>,
    pub staging_ring_mb: Option<u32>,
    pub pool_upload_ms: Option<u32>,
    pub tex_prep: Option<bool>,
    pub tex_prep_threads: Option<u32>,
    pub tex_prep_mb: Option<u32>,
    pub residency: Option<String>,
    pub residency_percent: Option<u32>,
    pub lean_draws: Option<bool>,
    pub prewarm: Option<bool>,
    pub gpl: Option<bool>,
}

impl ProfilePatch {
    pub fn is_empty(&self) -> bool {
        self.graphics == GraphicsPatch::default() && self.performance == PerformancePatch::default()
    }

    /// Apply the patch's present fields and normalize the result through the
    /// same validation the config loader uses.
    pub fn apply(&self, g: &mut Graphics, p: &mut Performance) {
        let g_patch = &self.graphics;
        if let Some(v) = &g_patch.resolution {
            g.resolution = v.clone();
        }
        if let Some(v) = &g_patch.display_mode {
            g.display_mode = v.clone();
        }
        if let Some(v) = g_patch.vsync {
            g.vsync = v;
        }
        if let Some(v) = g_patch.frame_limit {
            g.frame_limit = v;
        }
        if let Some(v) = g_patch.render_scale {
            g.render_scale = v;
        }
        if let Some(v) = &g_patch.upscaling {
            g.upscaling = v.clone();
        }
        if let Some(v) = &g_patch.sharpening {
            g.sharpening = v.clone();
        }
        if let Some(v) = &g_patch.quality {
            g.quality = v.clone();
        }
        if let Some(v) = g_patch.scene_scale {
            g.scene_scale = v;
        }
        if let Some(v) = &g_patch.astc_quality {
            g.astc_quality = v.clone();
        }
        if let Some(v) = &g_patch.frame_gen {
            g.frame_gen = v.clone();
        }
        if let Some(v) = g_patch.compile_threads {
            g.compile_threads = v;
        }
        if let Some(v) = &g_patch.compile_priority {
            g.compile_priority = v.clone();
        }
        if let Some(v) = g_patch.compile_eco {
            g.compile_eco = v;
        }
        g.normalize();

        let p_patch = &self.performance;
        if let Some(v) = p_patch.controller {
            p.controller = v;
        }
        if let Some(v) = &p_patch.mode {
            p.mode = v.clone();
        }
        if let Some(v) = p_patch.target_fps {
            p.target_fps = v;
        }
        if let Some(v) = p_patch.adaptive_mip {
            p.adaptive_mip = v;
        }
        if let Some(v) = p_patch.max_mip_bias {
            p.max_mip_bias = v;
        }
        if let Some(v) = p_patch.staging_ring_mb {
            p.staging_ring_mb = v;
        }
        if let Some(v) = p_patch.pool_upload_ms {
            p.pool_upload_ms = v;
        }
        if let Some(v) = p_patch.tex_prep {
            p.tex_prep = v;
        }
        if let Some(v) = p_patch.tex_prep_threads {
            p.tex_prep_threads = v;
        }
        if let Some(v) = p_patch.tex_prep_mb {
            p.tex_prep_mb = v;
        }
        if let Some(v) = &p_patch.residency {
            p.residency = v.clone();
        }
        if let Some(v) = p_patch.residency_percent {
            p.residency_percent = v;
        }
        if let Some(v) = p_patch.lean_draws {
            p.lean_draws = v;
        }
        if let Some(v) = p_patch.prewarm {
            p.prewarm = v;
        }
        if let Some(v) = p_patch.gpl {
            p.gpl = v;
        }
        p.normalize();
    }
}

const RESOLUTIONS: &[&str] = &[
    "Native display",
    "1280 × 720",
    "1920 × 1080",
    "2560 × 1440",
    "3840 × 2160",
];
const DISPLAY_MODES: &[&str] = &["Windowed", "Borderless window", "Exclusive fullscreen"];
const UPSCALERS: &[&str] = &[
    "Off",
    "FSR 1.0",
    "FSR 4.1.2",
    "FSR 3.1",
    "NVIDIA Image Scaling",
    "MAKO (spatial)",
    "DLSS",
    "DLAA",
    "XeSS",
];
const SHARPENING: &[&str] = &["Off", "Low", "Default", "High"];
const QUALITIES: &[&str] = &["Original", "Enhanced"];
const ASTC_QUALITIES: &[&str] = &["High", "Fast", "Uncompressed"];
const FRAME_GEN: &[&str] = &["Off", "DLSS Frame Generation", "FSR 3 Frame Generation"];
const COMPILE_PRIORITIES: &[&str] = &["Below normal", "Normal", "Idle"];
const PERF_MODES: &[&str] = &[
    "Automatic",
    "Conservative",
    "Balanced",
    "Aggressive",
    "Manual",
];
const RESIDENCY: &[&str] = &["Automatic", "On", "Off"];

fn check_choice(field: &str, value: &str, allowed: &[&str]) -> Result<(), String> {
    if allowed.iter().any(|a| a.eq_ignore_ascii_case(value.trim())) {
        Ok(())
    } else {
        Err(format!(
            "{field} is \"{value}\"; expected one of {}",
            allowed.join(", ")
        ))
    }
}

fn check_range<T: PartialOrd + std::fmt::Display>(
    field: &str,
    value: T,
    min: T,
    max: T,
) -> Result<(), String> {
    if value >= min && value <= max {
        Ok(())
    } else {
        Err(format!("{field} is {value}; expected {min}..={max}"))
    }
}

fn valid_slug(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn validate_patch(patch: &ProfilePatch) -> Result<(), String> {
    if patch.is_empty() {
        return Err("profile patch has no settings".into());
    }
    let g = &patch.graphics;
    if let Some(v) = &g.resolution {
        check_choice("graphics.resolution", v, RESOLUTIONS)?;
    }
    if let Some(v) = &g.display_mode {
        check_choice("graphics.display_mode", v, DISPLAY_MODES)?;
    }
    if let Some(v) = g.frame_limit {
        check_range("graphics.frame_limit", v, 24, 360)?;
    }
    if let Some(v) = g.render_scale {
        if !v.is_finite() {
            return Err("graphics.render_scale must be a finite number".into());
        }
        check_range("graphics.render_scale", v, 0.5_f32, 2.0_f32)?;
    }
    if let Some(v) = &g.upscaling {
        check_choice("graphics.upscaling", v, UPSCALERS)?;
    }
    if let Some(v) = &g.sharpening {
        check_choice("graphics.sharpening", v, SHARPENING)?;
    }
    if let Some(v) = &g.quality {
        check_choice("graphics.quality", v, QUALITIES)?;
    }
    if let Some(v) = g.scene_scale {
        check_range("graphics.scene_scale", v, 25, 100)?;
    }
    if let Some(v) = &g.astc_quality {
        check_choice("graphics.astc_quality", v, ASTC_QUALITIES)?;
    }
    if let Some(v) = &g.frame_gen {
        check_choice("graphics.frame_gen", v, FRAME_GEN)?;
    }
    if let Some(v) = g.compile_threads {
        check_range("graphics.compile_threads", v, 0, 64)?;
    }
    if let Some(v) = &g.compile_priority {
        check_choice("graphics.compile_priority", v, COMPILE_PRIORITIES)?;
    }
    let p = &patch.performance;
    if let Some(v) = &p.mode {
        check_choice("performance.mode", v, PERF_MODES)?;
    }
    if let Some(v) = p.target_fps {
        check_range("performance.target_fps", v, 24, 360)?;
    }
    if let Some(v) = p.max_mip_bias {
        if !v.is_finite() {
            return Err("performance.max_mip_bias must be a finite number".into());
        }
        check_range("performance.max_mip_bias", v, 0.25_f32, 2.0_f32)?;
    }
    if let Some(v) = p.staging_ring_mb {
        check_range("performance.staging_ring_mb", v, 16, 1024)?;
    }
    if let Some(v) = p.pool_upload_ms {
        check_range("performance.pool_upload_ms", v, 1, 24)?;
    }
    if let Some(v) = p.tex_prep_threads {
        check_range("performance.tex_prep_threads", v, 0, 8)?;
    }
    if let Some(v) = p.tex_prep_mb {
        check_range("performance.tex_prep_mb", v, 128, 4096)?;
    }
    if let Some(v) = &p.residency {
        check_choice("performance.residency", v, RESIDENCY)?;
    }
    if let Some(v) = p.residency_percent {
        check_range("performance.residency_percent", v, 50, 100)?;
    }
    Ok(())
}

/// Validate a user manifest after parsing. API compatibility is checked
/// separately so the UI can say "built for API 2" instead of "invalid".
pub fn validate_manifest(m: &ExtensionManifest) -> Result<(), String> {
    if !valid_slug(&m.id, 48) {
        return Err("id must use lowercase letters, digits, '-' or '_' (max 48)".into());
    }
    if m.name.trim().is_empty() || m.name.chars().count() > 80 {
        return Err("name must be 1-80 characters".into());
    }
    if m.version.trim().is_empty()
        || m.version.len() > 32
        || !m.version.chars().next().is_some_and(|c| c.is_ascii_digit())
        || !m
            .version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return Err(
            "version must start with a digit and use letters, digits, '.', '-' or '+'".into(),
        );
    }
    if m.api_version != API_VERSION {
        return Err(format!(
            "API version {} is not supported (this launcher supports {API_VERSION})",
            m.api_version
        ));
    }
    for req in &m.requires {
        if !KNOWN_REQUIREMENTS.contains(&req.as_str()) {
            return Err(format!(
                "unknown requirement \"{req}\"; known: {}",
                KNOWN_REQUIREMENTS.join(", ")
            ));
        }
    }
    if m.profiles.is_empty() {
        return Err("extension must provide at least one profile".into());
    }
    let mut ids = Vec::new();
    for profile in &m.profiles {
        if !valid_slug(&profile.id, 48) {
            return Err(
                "profile id must use lowercase letters, digits, '-' or '_' (max 48)".into(),
            );
        }
        if ids.contains(&profile.id) {
            return Err(format!("profile id \"{}\" is repeated", profile.id));
        }
        ids.push(profile.id.clone());
        if profile.name.trim().is_empty() || profile.name.chars().count() > 80 {
            return Err(format!(
                "profile \"{}\" needs a name (1-80 characters)",
                profile.id
            ));
        }
        validate_patch(&profile.patch).map_err(|e| format!("profile \"{}\": {e}", profile.id))?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Builtin,
    User(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Enabled,
    Disabled,
    Unavailable(Vec<String>),
    Incompatible(u32),
    Invalid(String),
}

impl State {
    pub fn label(&self) -> &'static str {
        match self {
            State::Enabled => "Enabled",
            State::Disabled => "Disabled",
            State::Unavailable(_) => "Needs a dependency",
            State::Incompatible(_) => "Version not supported",
            State::Invalid(_) => "Error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub id: String,
    pub manifest: Option<ExtensionManifest>,
    pub source: Source,
    pub state: State,
}

impl Entry {
    pub fn name(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|m| m.name.as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(&self.id)
    }

    pub fn is_enabled(&self) -> bool {
        self.state == State::Enabled
    }

    pub fn user_path(&self) -> Option<&Path> {
        match &self.source {
            Source::User(path) => Some(path.as_path()),
            Source::Builtin => None,
        }
    }

    pub fn profiles(&self) -> &[ExtensionProfile] {
        self.manifest
            .as_ref()
            .map(|m| m.profiles.as_slice())
            .unwrap_or(&[])
    }
}

fn builtin_manifest(id: &str, name: &str, description: &str) -> ExtensionManifest {
    ExtensionManifest {
        id: id.into(),
        name: name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        api_version: API_VERSION,
        author: "EmblemWeave".into(),
        description: description.into(),
        requires: Vec::new(),
        profiles: Vec::new(),
    }
}

pub fn builtins() -> Vec<ExtensionManifest> {
    vec![
        builtin_manifest(
            CONTROLLER_NAV,
            "Controller navigation",
            "Reads the connected gamepad for the launcher's focus navigation, Confirm/Back, shoulder page changes and Start/Menu. Turning it off leaves keyboard, mouse and touch controls active.",
        ),
        builtin_manifest(
            HANDHELD_PROFILES,
            "Handheld performance profiles",
            "Adds the Battery Efficiency, Balanced, Performance and Maximum Performance presets on the Handheld page. They change only existing graphics and performance settings and keep a restore snapshot.",
        ),
        builtin_manifest(
            STEAM_INTEGRATION,
            "Steam integration",
            "Detects Steam, Gaming Mode and Gamescope, shows launch options and adds or removes EmblemWeave's own non-Steam shortcuts through the existing user-approved Steam workflow.",
        ),
        builtin_manifest(
            GAMESCOPE_HELPER,
            "Gamescope helper",
            "Reports whether Gamescope is already the session compositor and suggests a desktop-only launch option when the gamescope tool is installed. It never nests Gamescope inside Gaming Mode.",
        ),
    ]
}

#[derive(Debug, Clone)]
pub struct Registry {
    pub entries: Vec<Entry>,
    pub data_root: Option<PathBuf>,
    pub scan_error: Option<String>,
    pub log: Vec<String>,
}

impl Registry {
    pub fn extensions_dir(&self) -> Option<PathBuf> {
        self.data_root.as_ref().map(|d| d.join("extensions"))
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.data_root
            .as_ref()
            .map(|d| d.join("logs").join("extensions.log"))
    }

    /// Scan built-ins and the user extension folder. The function never fails:
    /// problems become visible entries or log lines while valid entries load.
    pub fn discover(
        data_root: Option<PathBuf>,
        prefs: &ExtensionPrefs,
        profile: &DeviceProfile,
    ) -> Registry {
        let mut entries = Vec::new();
        let mut log = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for manifest in builtins() {
            let id = manifest.id.clone();
            let state = if prefs.is_enabled(&id) {
                State::Enabled
            } else {
                State::Disabled
            };
            log.push(format!(
                "{} built-in {id} {}",
                state_tag(&state),
                manifest.version
            ));
            seen.push(id.clone());
            entries.push(Entry {
                id,
                manifest: Some(manifest),
                source: Source::Builtin,
                state,
            });
        }

        let dir = data_root.as_ref().map(|d| d.join("extensions"));
        let mut scan_error = None;
        if let Some(dir) = &dir {
            match std::fs::read_dir(dir) {
                Ok(read) => {
                    let mut files: Vec<PathBuf> = read
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| {
                            p.is_file()
                                && p.extension()
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                        })
                        .collect();
                    files.sort();
                    for path in files {
                        let stem = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("extension")
                            .to_string();
                        let text = match std::fs::read_to_string(&path) {
                            Ok(t) => t,
                            Err(e) => {
                                let msg = format!("cannot read {}: {e}", path.display());
                                log.push(format!("[error] {stem}: {msg}"));
                                entries.push(Entry {
                                    id: stem,
                                    manifest: None,
                                    source: Source::User(path),
                                    state: State::Invalid(msg),
                                });
                                continue;
                            }
                        };
                        let manifest: ExtensionManifest = match serde_json::from_str(&text) {
                            Ok(m) => m,
                            Err(e) => {
                                let msg = format!("invalid JSON: {e}");
                                log.push(format!("[error] {stem}: {msg}"));
                                entries.push(Entry {
                                    id: stem,
                                    manifest: None,
                                    source: Source::User(path),
                                    state: State::Invalid(msg),
                                });
                                continue;
                            }
                        };
                        let id = manifest.id.clone();
                        let state = if manifest.api_version != API_VERSION {
                            State::Incompatible(manifest.api_version)
                        } else if stem != id {
                            State::Invalid(format!(
                                "file name must match the id (expected {id}.json)"
                            ))
                        } else if seen.contains(&id) {
                            State::Invalid(format!(
                                "id \"{id}\" is already registered by another extension"
                            ))
                        } else if let Err(e) = validate_manifest(&manifest) {
                            State::Invalid(e)
                        } else {
                            let missing: Vec<String> = manifest
                                .requires
                                .iter()
                                .filter(|r| !profile.satisfies(r))
                                .cloned()
                                .collect();
                            if !missing.is_empty() {
                                State::Unavailable(missing)
                            } else if !prefs.is_enabled(&id) {
                                State::Disabled
                            } else {
                                State::Enabled
                            }
                        };
                        match &state {
                            State::Invalid(msg) => {
                                log.push(format!("[error] {id}: {msg}"));
                            }
                            State::Incompatible(api) => {
                                log.push(format!(
                                    "[skip] {id}: API version {api}, supported {API_VERSION}"
                                ));
                            }
                            State::Unavailable(missing) => {
                                log.push(format!("[skip] {id}: missing {}", missing.join(", ")));
                            }
                            State::Disabled => {
                                log.push(format!(
                                    "[off] user {id} {} (disabled)",
                                    manifest.version
                                ));
                            }
                            State::Enabled => {
                                log.push(format!("[ok] user {id} {}", manifest.version));
                            }
                        }
                        if matches!(state, State::Enabled | State::Disabled) && !seen.contains(&id)
                        {
                            seen.push(id.clone());
                        }
                        entries.push(Entry {
                            id,
                            manifest: Some(manifest),
                            source: Source::User(path),
                            state,
                        });
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    let msg = format!("cannot read {}: {e}", dir.display());
                    log.push(format!("[error] extensions folder: {msg}"));
                    scan_error = Some(msg);
                }
            }
        }

        let registry = Registry {
            entries,
            data_root,
            scan_error,
            log,
        };
        registry.write_log();
        registry
    }

    pub fn reload(&mut self, prefs: &ExtensionPrefs, profile: &DeviceProfile) {
        let data_root = self.data_root.clone();
        *self = Registry::discover(data_root, prefs, profile);
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.entries
            .iter()
            .find(|e| e.id == id && matches!(e.source, Source::Builtin))
            .is_some_and(Entry::is_enabled)
    }

    pub fn enabled_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_enabled()).count()
    }

    pub fn error_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| {
                matches!(
                    e.state,
                    State::Invalid(_) | State::Incompatible(_) | State::Unavailable(_)
                )
            })
            .count()
    }

    /// Write the latest discovery log. Logging is best-effort and never
    /// changes the outcome of discovery.
    pub fn write_log(&self) {
        let Some(path) = self.log_path() else {
            return;
        };
        let Some(dir) = path.parent() else {
            return;
        };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut text = format!("# EmblemWeave extensions @ unix {seconds}\n");
        for line in &self.log {
            text.push_str(line);
            text.push('\n');
        }
        let tmp = path.with_extension("log.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    /// Remove one user extension file. Built-ins cannot be removed, and the
    /// path is checked to stay inside the extensions folder with the expected
    /// file name before deleting.
    pub fn remove_user(
        &mut self,
        id: &str,
        prefs: &mut ExtensionPrefs,
        profile: &DeviceProfile,
    ) -> Result<String, String> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.id == id && matches!(e.source, Source::User(_)))
            .cloned()
            .ok_or_else(|| "Only user extension packs can be removed.".to_string())?;
        let path = entry
            .user_path()
            .ok_or_else(|| "Only user extension packs can be removed.".to_string())?
            .to_path_buf();
        let Some(dir) = self.extensions_dir() else {
            return Err("The launcher's data folder is not available.".into());
        };
        let valid_name = path.parent() == Some(dir.as_path())
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            && path.file_stem().is_some_and(|s| !s.is_empty());
        if !valid_name {
            return Err(
                "The extension path is outside the extensions folder; it was not removed.".into(),
            );
        }
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| format!("Could not remove {}: {e}", path.display()))?;
        }
        prefs.disabled.retain(|d| d != id);
        prefs.normalize();
        self.reload(prefs, profile);
        self.log
            .push(format!("[removed] user {id}: {}", path.display()));
        self.write_log();
        Ok(format!("Removed extension {}.", entry.name()))
    }
}

fn state_tag(state: &State) -> &'static str {
    match state {
        State::Enabled => "[ok]",
        State::Disabled => "[off]",
        State::Unavailable(_) => "[skip]",
        State::Incompatible(_) => "[skip]",
        State::Invalid(_) => "[error]",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn profile_with_steam(steam: bool) -> DeviceProfile {
        let mut p = DeviceProfile::default();
        p.steam_installed = steam;
        p
    }

    fn write_manifest(dir: &Path, manifest: &serde_json::Value) -> PathBuf {
        let id = manifest["id"].as_str().unwrap();
        let path = dir.join(format!("{id}.json"));
        fs::write(&path, serde_json::to_string_pretty(manifest).unwrap()).unwrap();
        path
    }

    fn valid_manifest(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "name": "Handheld Night Mode",
            "version": "1.0.0",
            "api_version": 1,
            "author": "Player",
            "description": "A quiet test profile.",
            "requires": ["linux"],
            "profiles": [{
                "id": "night",
                "name": "Night Battery",
                "description": "30 fps with a smaller render scale.",
                "patch": {
                    "graphics": {
                        "frame_limit": 30,
                        "render_scale": 0.7,
                        "upscaling": "FSR 1.0",
                        "sharpening": "low"
                    },
                    "performance": {
                        "mode": "Conservative",
                        "target_fps": 30,
                        "adaptive_mip": true,
                        "max_mip_bias": 1.0
                    }
                }
            }]
        })
    }

    #[test]
    fn builtins_load_enabled_and_respect_persisted_disable() {
        let prefs = ExtensionPrefs::default();
        let reg = Registry::discover(None, &prefs, &DeviceProfile::default());
        assert_eq!(reg.entries.len(), 4);
        assert!(reg.is_enabled(CONTROLLER_NAV));
        assert!(reg.is_enabled(HANDHELD_PROFILES));
        assert!(reg.is_enabled(STEAM_INTEGRATION));
        assert!(reg.is_enabled(GAMESCOPE_HELPER));
        assert_eq!(reg.enabled_count(), 4);
        assert_eq!(reg.error_count(), 0);

        let mut prefs = ExtensionPrefs::default();
        prefs.set_enabled(CONTROLLER_NAV, false);
        let reg = Registry::discover(None, &prefs, &DeviceProfile::default());
        assert!(!reg.is_enabled(CONTROLLER_NAV));
        assert!(reg.is_enabled(HANDHELD_PROFILES));
        let entry = reg.entries.iter().find(|e| e.id == CONTROLLER_NAV).unwrap();
        assert_eq!(entry.state, State::Disabled);
    }

    #[test]
    fn user_pack_is_discovered_and_patch_round_trips_through_normalize() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dir = root.join("extensions");
        fs::create_dir_all(&dir).unwrap();
        let path = write_manifest(&dir, &valid_manifest("night-pack"));
        let prefs = ExtensionPrefs::default();
        let reg = Registry::discover(Some(root.clone()), &prefs, &DeviceProfile::default());
        let entry = reg.entries.iter().find(|e| e.id == "night-pack").unwrap();
        assert_eq!(entry.state, State::Enabled);
        assert_eq!(entry.source, Source::User(path.clone()));
        assert_eq!(entry.profiles().len(), 1);

        let mut g = Graphics::default();
        let mut p = Performance::default();
        entry.profiles()[0].patch.apply(&mut g, &mut p);
        assert_eq!(g.frame_limit, 30);
        assert!((g.render_scale - 0.7).abs() < 0.0001);
        assert_eq!(g.upscaling, "FSR 1.0");
        assert_eq!(g.sharpening, "Low", "normalize canonicalizes the spelling");
        assert_eq!(p.mode, "Conservative");
        assert_eq!(p.target_fps, 30);
        assert!(p.adaptive_mip);
        assert!((p.max_mip_bias - 1.0).abs() < 0.0001);
        assert!(root.join("logs/extensions.log").is_file());
        let log = fs::read_to_string(root.join("logs/extensions.log")).unwrap();
        assert!(log.contains("[ok] user night-pack 1.0.0"));
        assert!(log.contains("built-in controller-navigation"));
    }

    #[test]
    fn malformed_or_invalid_entries_do_not_block_valid_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dir = root.join("extensions");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("broken.json"), "{ not json").unwrap();
        fs::write(dir.join("unknown.json"), r#"{"id":"unknown","name":"X","version":"1.0.0","api_version":1,"profiles":[],"extra":1}"#).unwrap();
        write_manifest(&dir, &valid_manifest("good-pack"));

        let prefs = ExtensionPrefs::default();
        let reg = Registry::discover(Some(root), &prefs, &DeviceProfile::default());
        let broken = reg.entries.iter().find(|e| e.id == "broken").unwrap();
        assert!(matches!(&broken.state, State::Invalid(msg) if msg.contains("invalid JSON")));
        assert!(broken.manifest.is_none());
        let unknown = reg.entries.iter().find(|e| e.id == "unknown").unwrap();
        assert!(matches!(&unknown.state, State::Invalid(_)));
        let good = reg.entries.iter().find(|e| e.id == "good-pack").unwrap();
        assert_eq!(good.state, State::Enabled);
        assert_eq!(reg.error_count(), 2);
        assert_eq!(reg.enabled_count(), 5);
    }

    #[test]
    fn incompatible_api_and_missing_dependency_are_reported_per_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dir = root.join("extensions");
        fs::create_dir_all(&dir).unwrap();
        let mut future = valid_manifest("future-pack");
        future["api_version"] = serde_json::json!(2);
        write_manifest(&dir, &future);
        let mut needs_steam = valid_manifest("steam-pack");
        needs_steam["requires"] = serde_json::json!(["steam", "controller"]);
        write_manifest(&dir, &needs_steam);

        let prefs = ExtensionPrefs::default();
        let reg = Registry::discover(Some(root.clone()), &prefs, &profile_with_steam(false));
        let future_entry = reg.entries.iter().find(|e| e.id == "future-pack").unwrap();
        assert_eq!(future_entry.state, State::Incompatible(2));
        let steam_entry = reg.entries.iter().find(|e| e.id == "steam-pack").unwrap();
        assert_eq!(
            steam_entry.state,
            State::Unavailable(vec!["steam".into(), "controller".into()])
        );
        assert!(!steam_entry.is_enabled());
        // No Steam means the user's steam pack does not apply; the launcher
        // still runs and shows the reason.
        let log = fs::read_to_string(root.join("logs/extensions.log")).unwrap();
        assert!(log.contains("API version 2"));
        assert!(log.contains("missing steam, controller"));
    }

    #[test]
    fn dependency_satisfied_profile_becomes_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dir = root.join("extensions");
        fs::create_dir_all(&dir).unwrap();
        let mut manifest = valid_manifest("deck-pack");
        manifest["requires"] = serde_json::json!(["steam_deck"]);
        write_manifest(&dir, &manifest);

        let mut deck = DeviceProfile::default();
        deck.is_steam_deck = true;
        deck.is_handheld = true;
        let reg = Registry::discover(Some(root), &ExtensionPrefs::default(), &deck);
        let entry = reg.entries.iter().find(|e| e.id == "deck-pack").unwrap();
        assert_eq!(entry.state, State::Enabled);
    }

    #[test]
    fn duplicate_ids_and_wrong_file_names_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dir = root.join("extensions");
        fs::create_dir_all(&dir).unwrap();
        // Same id as a built-in, but the file name matches it.
        let mut clash = valid_manifest(CONTROLLER_NAV);
        clash["name"] = serde_json::json!("Impostor");
        write_manifest(&dir, &clash);
        // Valid manifest, wrong file name.
        let wrong = valid_manifest("right-name");
        fs::write(
            dir.join("other-name.json"),
            serde_json::to_string(&wrong).unwrap(),
        )
        .unwrap();

        let reg = Registry::discover(
            Some(root),
            &ExtensionPrefs::default(),
            &DeviceProfile::default(),
        );
        let clash_entry = reg
            .entries
            .iter()
            .find(|e| e.id == CONTROLLER_NAV && matches!(e.source, Source::User(_)))
            .unwrap();
        assert!(
            matches!(&clash_entry.state, State::Invalid(msg) if msg.contains("already registered"))
        );
        let wrong_entry = reg.entries.iter().find(|e| e.id == "right-name").unwrap();
        assert!(
            matches!(&wrong_entry.state, State::Invalid(msg) if msg.contains("file name must match"))
        );
        // The built-in entry is still enabled even though a user file collided.
        assert!(reg.is_enabled(CONTROLLER_NAV));
    }

    #[test]
    fn invalid_patch_values_are_rejected_with_a_clear_reason() {
        let mut manifest = valid_manifest("bad-values");
        manifest["profiles"][0]["patch"]["graphics"]["render_scale"] = serde_json::json!(9.0);
        manifest["profiles"][0]["patch"]["graphics"]["upscaling"] = serde_json::json!("Magic");
        let parsed: ExtensionManifest = serde_json::from_value(manifest).unwrap();
        let err = validate_manifest(&parsed).unwrap_err();
        assert!(err.contains("render_scale"), "{err}");
        // Unknown keys are rejected by serde, before validation.
        let unknown_key = serde_json::json!({
            "id": "typo-pack", "name": "Typo", "version": "1.0.0", "api_version": 1,
            "profiles": [{"id": "p", "name": "P", "patch": {"graphics": {"framelimit": 30}}}]
        });
        let parsed: Result<ExtensionManifest, _> = serde_json::from_value(unknown_key);
        assert!(parsed.is_err());
    }

    #[test]
    fn user_pack_disable_roundtrips_through_prefs_and_removal_deletes_only_that_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dir = root.join("extensions");
        fs::create_dir_all(&dir).unwrap();
        let pack_path = write_manifest(&dir, &valid_manifest("remove-me"));
        let keep_path = write_manifest(&dir, &valid_manifest("keep-me"));
        let mut prefs = ExtensionPrefs::default();
        prefs.set_enabled("remove-me", false);
        let mut reg = Registry::discover(Some(root.clone()), &prefs, &DeviceProfile::default());
        assert!(!reg
            .entries
            .iter()
            .find(|e| e.id == "remove-me")
            .unwrap()
            .is_enabled());

        let msg = reg
            .remove_user("remove-me", &mut prefs, &DeviceProfile::default())
            .unwrap();
        assert!(msg.contains("Handheld Night Mode"));
        assert!(!pack_path.exists());
        assert!(keep_path.exists());
        assert!(reg.entries.iter().all(|e| e.id != "remove-me"));
        assert!(!prefs.disabled.iter().any(|d| d == "remove-me"));
        let log = fs::read_to_string(root.join("logs/extensions.log")).unwrap();
        assert!(log.contains("[removed] user remove-me"));
        // Built-ins are not removable.
        assert!(reg
            .remove_user(CONTROLLER_NAV, &mut prefs, &DeviceProfile::default())
            .is_err());
    }

    #[test]
    fn user_pack_with_uppercase_json_extension_can_be_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dir = root.join("extensions");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("upper-pack.JSON");
        fs::write(
            &path,
            serde_json::to_string(&valid_manifest("upper-pack")).unwrap(),
        )
        .unwrap();
        let mut prefs = ExtensionPrefs::default();
        let mut reg = Registry::discover(Some(root), &prefs, &DeviceProfile::default());
        let entry = reg
            .entries
            .iter()
            .find(|e| e.id == "upper-pack")
            .expect("uppercase .JSON pack discovered");
        assert!(matches!(entry.state, State::Enabled));
        reg.remove_user("upper-pack", &mut prefs, &DeviceProfile::default())
            .unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn prefs_normalize_dedup_and_sort() {
        let mut prefs = ExtensionPrefs {
            disabled: vec!["b".into(), "a".into(), "b".into(), " ".into()],
        };
        prefs.normalize();
        assert_eq!(prefs.disabled, vec!["a", "b"]);
        prefs.set_enabled("a", true);
        assert_eq!(prefs.disabled, vec!["b"]);
    }
}
