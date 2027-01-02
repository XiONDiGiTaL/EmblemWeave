//! Unified mod manifest reader and compatibility classification.
//!
//! `read` turns the optional metadata at a mod folder's root into one
//! [`Manifest`]. `emblemweave.json` is the unified manifest: it keeps the
//! launcher's existing keys (`title`, `author`, `version`, `description`,
//! `source`) and accepts the optional compatibility keys below. `plugin.json`
//! is read as a legacy fallback for fields the unified manifest does not
//! state. A package with neither file gets folder-name metadata, so no mod is
//! forced to carry a manifest.
//!
//! `classify` and `classify_with_layout` combine that manifest with the
//! package detection in [`crate::modclass::Report`]. They never change what is
//! installed: the existing package detection still decides that. The result
//! names one compatibility class and gives the reasons for it.
//!
//! The reader does not write either file. Unknown keys stay on disk (the
//! launcher's own `write_info` keeps them), and a malformed or partly malformed
//! manifest is ignored with a note instead of failing the package.

use crate::modclass::{Part, Report};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::Path;

/// The unified manifest file at a mod folder's root.
pub const MANIFEST_FILE: &str = "emblemweave.json";
/// The legacy plugin manifest read as a fallback.
pub const LEGACY_PLUGIN_FILE: &str = "plugin.json";

/// Where the metadata came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    /// Read from `emblemweave.json`.
    EmblemWeave,
    /// Read from `plugin.json` only.
    Plugin,
    /// Synthesized from the folder name; no manifest was present.
    #[default]
    Folder,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::EmblemWeave => MANIFEST_FILE,
            Source::Plugin => LEGACY_PLUGIN_FILE,
            Source::Folder => "folder name",
        }
    }
}

/// The unified view of a mod's metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    /// The project or download page, when the manifest names one.
    pub source_url: String,
    /// Game versions or build IDs the mod states it supports. `*` or `any`
    /// accepts every host version. Empty means "not stated".
    pub supported_game_versions: Vec<String>,
    /// API versions the mod accepts, as `namespace:version` or
    /// `namespace:min-max` tokens (for example `nxmod:2-6`, `nxp:1`). Empty
    /// means "not stated".
    pub supported_api_versions: Vec<String>,
    /// Host platforms the package targets (`windows`, `linux` or `any`).
    /// Empty means "not stated".
    pub target_platforms: Vec<String>,
    /// Host runtimes the package accepts (for example `emblemweave`). A list
    /// is a set of alternatives: at least one must match the host. Empty means
    /// "not stated".
    pub required_runtimes: Vec<String>,
    /// Other mods (IDs or names) that must be active.
    pub dependencies: Vec<String>,
    /// Other mods (IDs or names) that must not be active.
    pub conflicts: Vec<String>,
    /// Host capabilities the mod requires (for example `nxp.notice`).
    pub required_capabilities: Vec<String>,
    /// Parts the manifest declares the package contains: `romfs`, `code` and
    /// `patch` are checked against package detection. Other entries are
    /// informational.
    pub package_contents: Vec<String>,
    pub installation_instructions: String,
    pub origin: Source,
    /// Reader warnings: malformed files, ignored field types and fields this
    /// reader does not parse. Not package errors.
    pub notes: Vec<String>,
}

/// The identities of the mods currently installed and enabled under `root`:
/// each enabled top-level folder name plus the `id` and display name its
/// manifest states. Disabled folders (`-` or `_` prefix) are left out. Used as
/// `Host::active_mods` so dependency and conflict checks see the real set; the
/// launcher's preview can then name missing dependencies instead of skipping
/// the check.
pub fn active_mod_identities(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for e in entries.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name.is_empty()
            || name.starts_with('-')
            || name.starts_with('_')
            || name.starts_with('.')
        {
            continue;
        }
        out.push(name);
        let m = read(&e.path());
        if !m.id.trim().is_empty() {
            out.push(m.id.trim().to_string());
        }
        if !m.name.trim().is_empty() {
            out.push(m.name.trim().to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// What the host offers, for checking a manifest's requirements. Fields that
/// are not known are left empty or `None`; the classifier then says that the
/// check was skipped instead of guessing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// `windows`, `linux`, or another `std::env::consts::OS` name.
    pub platform: String,
    /// Game versions the host knows (for example `131072`).
    pub game_versions: Vec<String>,
    /// Current `main` build ID, when the game is extracted.
    pub game_build: Option<String>,
    /// API ranges or versions the host provides. `namespace:min-max` and
    /// `namespace:version` tokens are understood.
    pub api_versions: Vec<String>,
    /// Host runtimes this host provides (for example `emblemweave`).
    pub runtimes: Vec<String>,
    /// Capabilities the host advertises. `None` means the host did not report
    /// its capabilities, so required capabilities are not checked.
    pub capabilities: Option<Vec<String>>,
    /// IDs and names of the mods that are active. `None` means the host did
    /// not list them, so dependencies and conflicts are not checked.
    pub active_mods: Option<Vec<String>>,
}

impl Host {
    /// The EmblemWeave host facts known without reading a game folder: the
    /// current platform, the runtime's own NxModApi table range (version 7
    /// with the append-only older versions) and NXP version 1, the host id and
    /// the capabilities the runtime serves. Game version/build and active mods
    /// are left unknown; a caller fills them in when it has them.
    pub fn current() -> Host {
        Host {
            platform: if cfg!(windows) {
                "windows".to_string()
            } else if cfg!(target_os = "linux") {
                "linux".to_string()
            } else {
                std::env::consts::OS.to_string()
            },
            game_versions: Vec::new(),
            game_build: None,
            api_versions: vec!["nxmod:1-7".to_string(), "nxp:1".to_string()],
            runtimes: vec!["emblemweave".to_string()],
            capabilities: Some(vec![
                "nxp.host".to_string(),
                "nxp.nxmod".to_string(),
                "nxp.notice".to_string(),
                "nxp.graphics".to_string(),
            ]),
            active_mods: None,
        }
    }
}

/// The seven compatibility classes, from directly usable to needing a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Direct,
    AssetAdaptation,
    PatchConversion,
    ApiLayer,
    RuntimeHookAdaptation,
    Partial,
    Incompatible,
}

impl Class {
    pub fn label(self) -> &'static str {
        match self {
            Class::Direct => "Directly compatible",
            Class::AssetAdaptation => "Needs filesystem or asset adaptation",
            Class::PatchConversion => "Needs patch conversion",
            Class::ApiLayer => "Needs an API compatibility layer",
            Class::RuntimeHookAdaptation => "Needs runtime hook adaptation",
            Class::Partial => "Partially compatible",
            Class::Incompatible => "Fundamentally incompatible without porting",
        }
    }
}

/// The classification and its explanation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compatibility {
    pub class: Class,
    /// One-line reason for the class.
    pub summary: String,
    /// The evidence: detected parts, satisfied checks, skipped checks,
    /// adaptations, and blockers.
    pub reasons: Vec<String>,
}

/// Read the manifest from a mod folder. Without a manifest, the folder name
/// (without a leading `_` or `-`) becomes the ID and display name.
pub fn read(folder: &Path) -> Manifest {
    let fallback = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mod".to_string());
    read_named(folder, &fallback)
}

/// Read the manifest with an explicit fallback name (for example the title
/// the import already chose from an archive).
pub fn read_named(folder: &Path, fallback_name: &str) -> Manifest {
    let mut notes = Vec::new();
    let primary = read_object(folder, MANIFEST_FILE, &mut notes);
    let plugin = read_object(folder, LEGACY_PLUGIN_FILE, &mut notes);

    let fallback = fallback_name.trim().trim_start_matches(['_', '-']).trim();
    let fallback = if fallback.is_empty() { "mod" } else { fallback };

    let name = string_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["title", "name"],
        &mut notes,
    )
    .unwrap_or_else(|| fallback.to_string());
    let id = string_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["id", "mod_id"],
        &mut notes,
    )
    .unwrap_or_else(|| fallback.to_string());
    let author = list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["author", "authors"],
        &mut notes,
    )
    .join(", ");
    let version = string_field(primary.as_ref(), plugin.as_ref(), &["version"], &mut notes)
        .unwrap_or_default();
    let description = string_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["description"],
        &mut notes,
    )
    .unwrap_or_default();
    let source_url = string_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["source", "homepage"],
        &mut notes,
    )
    .unwrap_or_default();

    let supported_game_versions = dedup_ci(list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["supported_game_version", "supported_game_versions"],
        &mut notes,
    ));
    let mut supported_api_versions = normalized(list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["supported_api_versions", "supported_api_version"],
        &mut notes,
    ));
    if supported_api_versions.is_empty() {
        supported_api_versions = plugin_api(plugin.as_ref(), &mut notes);
    }
    let mut target_platforms = normalized(list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["target_platform", "target_platforms"],
        &mut notes,
    ));
    if target_platforms.is_empty() {
        target_platforms = plugin_platforms(plugin.as_ref(), &mut notes);
    }
    let required_runtimes = normalized(list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["required_runtime", "required_runtimes", "hosts"],
        &mut notes,
    ));
    let dependencies = dedup_ci(list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["dependencies"],
        &mut notes,
    ));
    let conflicts = dedup_ci(list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["conflicts"],
        &mut notes,
    ));
    let required_capabilities = normalized(list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["required_capabilities", "requires_capabilities"],
        &mut notes,
    ));
    let package_contents = dedup_ci(
        list_field(
            primary.as_ref(),
            plugin.as_ref(),
            &["package_contents"],
            &mut notes,
        )
        .into_iter()
        .map(|s| normalize_part(&s))
        .collect(),
    );
    let installation_instructions = list_field(
        primary.as_ref(),
        plugin.as_ref(),
        &["installation_instructions", "install_instructions"],
        &mut notes,
    )
    .join("\n");

    if primary.is_none() && plugin.is_none() && folder.join("mod.toml").is_file() {
        notes.push(
            "mod.toml is package metadata but this reader does not parse TOML; use emblemweave.json for unified manifest fields"
                .to_string(),
        );
    }

    let origin = if primary.is_some() {
        Source::EmblemWeave
    } else if plugin.is_some() {
        Source::Plugin
    } else {
        Source::Folder
    };

    Manifest {
        id,
        name,
        author,
        version,
        description,
        source_url,
        supported_game_versions,
        supported_api_versions,
        target_platforms,
        required_runtimes,
        dependencies,
        conflicts,
        required_capabilities,
        package_contents,
        installation_instructions,
        origin,
        notes,
    }
}

/// Classify a manifest against the existing package detection and the host.
/// Use [`classify_with_layout`] when package detection also recorded layout
/// adaptations or the platform of the detected code libraries.
pub fn classify(manifest: &Manifest, report: &Report, host: &Host) -> Compatibility {
    classify_with_layout(manifest, report, host, &[], &[])
}

/// Classify a manifest with the layout adaptations (for example `g0-data/ is
/// installed as romfs/`) and the code-library platforms (`windows`, `linux`)
/// that package detection recorded.
pub fn classify_with_layout(
    manifest: &Manifest,
    report: &Report,
    host: &Host,
    layout_adaptations: &[String],
    code_platforms: &[String],
) -> Compatibility {
    let mut reasons = vec![format!("detected {}", report.summary())];
    let mut blockers = Vec::new();
    let mut partials = Vec::new();

    if !report.installable() {
        if report.unsupported.is_empty() {
            blockers.push("no supported package part was detected".to_string());
        } else {
            blockers.extend(report.unsupported.iter().cloned());
        }
    } else {
        for unsupported in &report.unsupported {
            partials.push(format!("not installed: {unsupported}"));
        }
    }

    if report.installable() {
        for part in ["romfs", "code", "patch"] {
            if manifest.package_contents.iter().any(|c| c == part) && !has_part(report, part) {
                partials.push(format!(
                    "the manifest declares {part} content, but package detection found no {part} part"
                ));
            }
        }
    }

    let host_platform = host.platform.trim();
    if report.has(Part::Code) && !code_platforms.is_empty() {
        if host_platform.is_empty() {
            reasons.push(
                "detected code platform was not checked: host did not name its platform"
                    .to_string(),
            );
        } else if !code_platforms
            .iter()
            .any(|p| p == "any" || p.eq_ignore_ascii_case(host_platform))
        {
            let detail = format!(
                "code libraries target {}; this host is {}",
                code_platforms.join(", "),
                host_platform
            );
            if report.has(Part::RomFs) {
                partials.push(format!("{detail}; only the RomFS content can be used"));
            } else {
                blockers.push(detail);
            }
        }
    }
    if !manifest.target_platforms.is_empty()
        && !manifest.target_platforms.iter().any(|p| {
            p == "any"
                || p == "*"
                || (!host_platform.is_empty() && p.eq_ignore_ascii_case(host_platform))
        })
    {
        blockers.push(format!(
            "targets {}; this host is {}",
            manifest.target_platforms.join(", "),
            if host_platform.is_empty() {
                "unknown"
            } else {
                host_platform
            }
        ));
    }

    if !manifest.supported_game_versions.is_empty() {
        let mut checked = false;
        let mut matched = false;
        let mut unchecked = false;
        for want in &manifest.supported_game_versions {
            if want == "*" || want.eq_ignore_ascii_case("any") {
                matched = true;
                break;
            }
            if is_build_id(want) {
                match host.game_build.as_deref() {
                    Some(have) => {
                        checked = true;
                        if want.eq_ignore_ascii_case(have) {
                            matched = true;
                            break;
                        }
                    }
                    None => unchecked = true,
                }
            } else if host.game_versions.is_empty() {
                unchecked = true;
            } else {
                checked = true;
                if host
                    .game_versions
                    .iter()
                    .any(|have| have.eq_ignore_ascii_case(want))
                {
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            if checked {
                let mut host_games: Vec<&str> =
                    host.game_versions.iter().map(String::as_str).collect();
                if let Some(build) = host.game_build.as_deref() {
                    host_games.push(build);
                }
                blockers.push(format!(
                    "supports game {}; this host has {}",
                    manifest.supported_game_versions.join(", "),
                    host_games.join(", ")
                ));
            } else if unchecked {
                reasons.push(
                    "supported game version was not checked: host did not name the matching game version or build"
                        .to_string(),
                );
            }
        }
    }

    if !manifest.required_runtimes.is_empty() {
        if host.runtimes.is_empty() {
            reasons.push(format!(
                "required runtime ({}) was not checked: host did not name a runtime",
                manifest.required_runtimes.join(", ")
            ));
        } else if !manifest.required_runtimes.iter().any(|want| {
            host.runtimes
                .iter()
                .any(|have| have.eq_ignore_ascii_case(want))
        }) {
            blockers.push(format!(
                "requires runtime {}; this host provides {}",
                manifest.required_runtimes.join(", "),
                host.runtimes.join(", ")
            ));
        }
    }

    let mut uses_compat_api = false;
    if !manifest.supported_api_versions.is_empty() {
        if host.api_versions.is_empty() {
            reasons.push(format!(
                "supported API versions ({}) were not checked: host did not name its APIs",
                manifest.supported_api_versions.join(", ")
            ));
        } else {
            let matched: Vec<&String> = manifest
                .supported_api_versions
                .iter()
                .filter(|want| {
                    host.api_versions
                        .iter()
                        .any(|have| api_supported(want, have))
                })
                .collect();
            if matched.is_empty() {
                blockers.push(format!(
                    "supports API {}; this host provides {}",
                    manifest.supported_api_versions.join(", "),
                    host.api_versions.join(", ")
                ));
            } else {
                uses_compat_api = matched
                    .iter()
                    .all(|v| v.starts_with("nxp:") || v.starts_with("trinity:"));
            }
        }
    }

    if !manifest.required_capabilities.is_empty() {
        match &host.capabilities {
            None => reasons.push(format!(
                "required capabilities ({}) were not checked: host did not list its capabilities",
                manifest.required_capabilities.join(", ")
            )),
            Some(have) => {
                let missing: Vec<&String> = manifest
                    .required_capabilities
                    .iter()
                    .filter(|want| !have.iter().any(|got| got.eq_ignore_ascii_case(want)))
                    .collect();
                if !missing.is_empty() {
                    blockers.push(format!(
                        "needs capability {} that this host does not advertise",
                        join(&missing)
                    ));
                }
            }
        }
    }

    if !manifest.dependencies.is_empty() || !manifest.conflicts.is_empty() {
        match &host.active_mods {
            None => {
                if !manifest.dependencies.is_empty() {
                    reasons.push(format!(
                        "dependencies ({}) were not checked: host did not list active mods",
                        manifest.dependencies.join(", ")
                    ));
                }
                if !manifest.conflicts.is_empty() {
                    reasons.push(format!(
                        "conflicts ({}) were not checked: host did not list active mods",
                        manifest.conflicts.join(", ")
                    ));
                }
            }
            Some(active) => {
                let active: BTreeSet<String> = active
                    .iter()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect();
                let missing: Vec<&String> = manifest
                    .dependencies
                    .iter()
                    .filter(|d| !active.contains(&d.trim().to_ascii_lowercase()))
                    .collect();
                if !missing.is_empty() {
                    blockers.push(format!(
                        "needs dependency {} which is not active",
                        join(&missing)
                    ));
                }
                let clashing: Vec<&String> = manifest
                    .conflicts
                    .iter()
                    .filter(|c| active.contains(&c.trim().to_ascii_lowercase()))
                    .collect();
                if !clashing.is_empty() {
                    blockers.push(format!("conflicts with active mod {}", join(&clashing)));
                }
            }
        }
    }

    let mut patch_mismatch: Option<(String, String)> = None;
    if report.has(Part::Patch) {
        match (report.build.as_deref(), host.game_build.as_deref()) {
            (Some(want), Some(have)) if !want.eq_ignore_ascii_case(have) => {
                patch_mismatch = Some((want.to_string(), have.to_string()));
            }
            (Some(want), None) => reasons.push(format!(
                "patch names game build {want}; host game build was not supplied"
            )),
            (None, _) => reasons.push(
                "a patch names no game build; the build's patcher decides whether it applies"
                    .to_string(),
            ),
            _ => {}
        }
    }

    let class;
    let summary;
    if !blockers.is_empty() {
        class = Class::Incompatible;
        summary = format!("cannot run as declared: {}", blockers[0]);
        reasons.extend(blockers);
    } else if !partials.is_empty() {
        class = Class::Partial;
        summary = partials[0].clone();
        reasons.extend(partials);
    } else if let Some((want, have)) = patch_mismatch {
        let patch = format!("the patch is for game build {want}; this game is {have}");
        if report.has(Part::RomFs) || report.has(Part::Code) {
            class = Class::Partial;
            summary = format!("{patch}; the other parts can be installed");
            reasons.push(format!("{patch}; the other parts can be installed"));
        } else {
            class = Class::PatchConversion;
            summary = format!("{patch}; it needs conversion to build {have}");
            reasons.push(summary.clone());
        }
    } else {
        let mut adaptations: Vec<(Class, String)> = Vec::new();
        if report.has(Part::Code)
            && report
                .components
                .iter()
                .any(|c| c.part == Part::Code && c.needs_build)
        {
            adaptations.push((
                Class::RuntimeHookAdaptation,
                "code ships hook sites; the game build must merge them before the hooks work"
                    .to_string(),
            ));
        }
        if uses_compat_api && report.has(Part::Code) {
            adaptations.push((
                Class::ApiLayer,
                "code uses the NXP/Trinity compatibility API".to_string(),
            ));
        }
        for adaptation in layout_adaptations {
            adaptations.push((Class::AssetAdaptation, adaptation.clone()));
        }
        if adaptations.is_empty() {
            class = Class::Direct;
            summary =
                "all detected parts and checked manifest requirements are supported by this host"
                    .to_string();
        } else {
            class = adaptations[0].0;
            summary = adaptations[0].1.clone();
            reasons.extend(adaptations.into_iter().map(|(_, why)| why));
        }
    }

    Compatibility {
        class,
        summary,
        reasons,
    }
}

fn has_part(report: &Report, part: &str) -> bool {
    match part {
        "romfs" => report.has(Part::RomFs),
        "code" => report.has(Part::Code),
        "patch" => report.has(Part::Patch),
        _ => true,
    }
}

/// A 32- or 40-hex-digit token is a game build ID, not an update version.
fn is_build_id(token: &str) -> bool {
    let token = token.trim();
    (token.len() == 32 || token.len() == 40) && token.chars().all(|c| c.is_ascii_hexdigit())
}

fn join(items: &[&String]) -> String {
    items
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn read_object(folder: &Path, name: &str, notes: &mut Vec<String>) -> Option<Map<String, Value>> {
    let path = folder.join(name);
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(obj)) => Some(obj),
            Ok(_) => {
                notes.push(format!("{name} is not a JSON object and was ignored"));
                None
            }
            Err(e) => {
                notes.push(format!("{name} is not valid JSON and was ignored ({e})"));
                None
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            notes.push(format!("{name} could not be read and was ignored ({e})"));
            None
        }
    }
}

type Object = Map<String, Value>;

fn sources<'a>(
    primary: Option<&'a Object>,
    plugin: Option<&'a Object>,
) -> impl Iterator<Item = (&'a Object, &'static str)> {
    primary
        .map(|o| (o, MANIFEST_FILE))
        .into_iter()
        .chain(plugin.map(|o| (o, LEGACY_PLUGIN_FILE)))
}

fn string_field(
    primary: Option<&Object>,
    plugin: Option<&Object>,
    keys: &[&str],
    notes: &mut Vec<String>,
) -> Option<String> {
    for (obj, label) in sources(primary, plugin) {
        for key in keys {
            let Some(value) = obj.get(*key) else { continue };
            match value {
                Value::String(s) if !s.trim().is_empty() => return Some(s.trim().to_string()),
                Value::Number(n) => return Some(n.to_string()),
                _ => notes.push(format!(
                    "{label}: {key} must be a non-empty string and was ignored"
                )),
            }
        }
    }
    None
}

fn list_field(
    primary: Option<&Object>,
    plugin: Option<&Object>,
    keys: &[&str],
    notes: &mut Vec<String>,
) -> Vec<String> {
    for (obj, label) in sources(primary, plugin) {
        for key in keys {
            let Some(value) = obj.get(*key) else { continue };
            let mut out = Vec::new();
            match value {
                Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_string()),
                Value::Array(items) => {
                    let mut bad = false;
                    for item in items {
                        match item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                            Some(s) => out.push(s.to_string()),
                            None => bad = true,
                        }
                    }
                    if bad {
                        notes.push(format!(
                            "{label}: some entries in {key} are not non-empty strings and were ignored"
                        ));
                    }
                }
                _ => {
                    notes.push(format!(
                        "{label}: {key} must be a string or list of strings and was ignored"
                    ));
                    continue;
                }
            }
            return out;
        }
    }
    Vec::new()
}

fn plugin_api(plugin: Option<&Object>, notes: &mut Vec<String>) -> Vec<String> {
    let Some(value) = plugin.and_then(|o| o.get("abi")) else {
        return Vec::new();
    };
    let Some(abi) = value.as_object() else {
        notes.push("plugin.json: abi must be an object and was ignored".to_string());
        return Vec::new();
    };
    let min = abi
        .get("min")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let max = abi
        .get("max")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    match (min, max) {
        (Some(min), Some(max)) if min <= max => {
            if min == max {
                vec![format!("nxp:{min}")]
            } else {
                vec![format!("nxp:{min}-{max}")]
            }
        }
        _ => {
            notes.push(
                "plugin.json: abi must give integer min and max with min <= max and was ignored"
                    .to_string(),
            );
            Vec::new()
        }
    }
}

fn plugin_platforms(plugin: Option<&Object>, notes: &mut Vec<String>) -> Vec<String> {
    let Some(value) = plugin.and_then(|o| o.get("entry")) else {
        return Vec::new();
    };
    let Some(entry) = value.as_object() else {
        notes.push("plugin.json: entry must be an object and was ignored".to_string());
        return Vec::new();
    };
    let mut out: Vec<String> = entry
        .iter()
        .filter_map(|(key, value)| {
            let low = key.to_ascii_lowercase();
            (value.is_string() && matches!(low.as_str(), "windows" | "linux" | "macos"))
                .then_some(low)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn dedup_ci(items: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    items
        .into_iter()
        .filter(|s| seen.insert(s.to_ascii_lowercase()))
        .collect()
}

fn normalized(items: Vec<String>) -> Vec<String> {
    dedup_ci(
        items
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

fn normalize_part(part: &str) -> String {
    let low = part.trim().to_ascii_lowercase();
    match low.as_str() {
        "romfs" | "game files" | "g0-data" => "romfs".to_string(),
        "code" | "exefs" | "lib" => "code".to_string(),
        "patch" | "patches" => "patch".to_string(),
        _ => low,
    }
}

/// Whether a host API token covers what the manifest declares. Ranges in
/// either token overlap when their namespaces match.
fn api_supported(declared: &str, have: &str) -> bool {
    match (api_range(declared), api_range(have)) {
        (Some((dn, d0, d1)), Some((hn, h0, h1))) => {
            dn.eq_ignore_ascii_case(hn) && d0 <= h1 && h0 <= d1
        }
        _ => declared.trim().eq_ignore_ascii_case(have.trim()),
    }
}

fn api_range(token: &str) -> Option<(&str, u32, u32)> {
    let (namespace, version) = token.trim().split_once(':')?;
    if namespace.is_empty() || version.is_empty() {
        return None;
    }
    if let Some((a, b)) = version.split_once('-') {
        let a: u32 = a.trim().parse().ok()?;
        let b: u32 = b.trim().parse().ok()?;
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        Some((namespace, lo, hi))
    } else {
        let n: u32 = version.trim().parse().ok()?;
        Some((namespace, n, n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modclass;

    fn classify_paths(paths: &[&str], dll_ok: bool) -> Report {
        let paths: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        modclass::classify(&paths, &|_| dll_ok)
    }

    fn host() -> Host {
        Host {
            platform: "windows".to_string(),
            game_versions: vec!["131072".to_string()],
            game_build: Some("BUILD-A".to_string()),
            api_versions: vec!["nxmod:1-7".to_string(), "nxp:1".to_string()],
            runtimes: vec!["emblemweave".to_string()],
            capabilities: Some(vec!["nxp.notice".to_string(), "nxp.graphics".to_string()]),
            active_mods: Some(Vec::new()),
        }
    }

    fn read_in(dir: &Path, name: &str, body: &str) -> Manifest {
        std::fs::write(dir.join(name), body).unwrap();
        read(dir)
    }

    #[test]
    fn existing_emblemweave_fields_are_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let m = read_in(
            dir.path(),
            MANIFEST_FILE,
            r#"{
                "title": "Old Mod",
                "author": "Someone",
                "version": "1.0.0",
                "description": "Kept from before the unified fields",
                "source": "https://example.test/old",
                "gamebanana_id": 123,
                "no_updates": true
            }"#,
        );
        assert_eq!(m.origin, Source::EmblemWeave);
        let folder = dir.path().file_name().unwrap().to_string_lossy();
        assert_eq!(
            m.id, folder,
            "an old manifest without id falls back to the folder name"
        );
        assert_eq!(m.name, "Old Mod");
        assert_eq!(m.author, "Someone");
        assert_eq!(m.version, "1.0.0");
        assert_eq!(m.description, "Kept from before the unified fields");
        assert_eq!(m.source_url, "https://example.test/old");
        assert!(m.supported_game_versions.is_empty());
        assert!(m.notes.is_empty(), "{:?}", m.notes);
    }

    #[test]
    fn all_unified_fields_are_read_and_normalized() {
        let dir = tempfile::tempdir().unwrap();
        let m = read_in(
            dir.path(),
            MANIFEST_FILE,
            r#"{
                "id": "me.example.unified",
                "name": "Unified Mod",
                "authors": ["Ada", "Ben"],
                "version": "2.1",
                "description": "A unified manifest",
                "supported_game_version": ["131072", "1.1.1"],
                "supported_api_versions": ["NXMod:3-7", "NXP:1"],
                "target_platform": ["Windows", "Linux"],
                "required_runtime": "EmblemWeave",
                "dependencies": ["org.example.core"],
                "conflicts": ["other.mod"],
                "required_capabilities": ["nxp.notice", "nxp.graphics"],
                "package_contents": ["RomFS", "g0-data", "exefs", "patch", "notes.txt"],
                "installation_instructions": ["Unzip the archive.", "Drop it on the Mods page."],
                "source": "https://example.test/unified"
            }"#,
        );
        assert_eq!(m.origin, Source::EmblemWeave);
        assert_eq!(m.id, "me.example.unified");
        assert_eq!(m.name, "Unified Mod");
        assert_eq!(m.author, "Ada, Ben");
        assert_eq!(m.version, "2.1");
        assert_eq!(m.description, "A unified manifest");
        assert_eq!(m.supported_game_versions, ["131072", "1.1.1"]);
        assert_eq!(m.supported_api_versions, ["nxmod:3-7", "nxp:1"]);
        assert_eq!(m.target_platforms, ["windows", "linux"]);
        assert_eq!(m.required_runtimes, ["emblemweave"]);
        assert_eq!(m.dependencies, ["org.example.core"]);
        assert_eq!(m.conflicts, ["other.mod"]);
        assert_eq!(m.required_capabilities, ["nxp.notice", "nxp.graphics"]);
        assert_eq!(m.package_contents, ["romfs", "code", "patch", "notes.txt"]);
        assert_eq!(
            m.installation_instructions,
            "Unzip the archive.\nDrop it on the Mods page."
        );
        assert_eq!(m.source_url, "https://example.test/unified");
        assert!(m.notes.is_empty(), "{:?}", m.notes);
    }

    #[test]
    fn plugin_json_is_a_legacy_manifest_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let m = read_in(
            dir.path(),
            LEGACY_PLUGIN_FILE,
            r#"{
                "schema": 1,
                "id": "org.example.plugin",
                "name": "Plugin Mod",
                "version": "1.2.3",
                "description": "NXP plugin",
                "authors": ["Alice", "Bob"],
                "homepage": "https://example.test/plugin",
                "abi": {"min": 1, "max": 4},
                "hosts": ["EmblemWeave", "fefw-recomp"],
                "entry": {"windows": "Plugin.dll", "linux": "libPlugin.so"},
                "dependencies": ["org.example.core"],
                "capabilities": ["nxp.notice"]
            }"#,
        );
        assert_eq!(m.origin, Source::Plugin);
        assert_eq!(m.id, "org.example.plugin");
        assert_eq!(m.name, "Plugin Mod");
        assert_eq!(m.author, "Alice, Bob");
        assert_eq!(m.version, "1.2.3");
        assert_eq!(m.description, "NXP plugin");
        assert_eq!(m.source_url, "https://example.test/plugin");
        assert_eq!(m.supported_api_versions, ["nxp:1-4"]);
        assert_eq!(m.target_platforms.len(), 2);
        assert!(m.target_platforms.contains(&"windows".to_string()));
        assert!(m.target_platforms.contains(&"linux".to_string()));
        assert_eq!(m.required_runtimes, ["emblemweave", "fefw-recomp"]);
        assert_eq!(m.dependencies, ["org.example.core"]);
        assert!(
            m.required_capabilities.is_empty(),
            "plugin capabilities describe the plugin, not a requirement"
        );
        assert!(m.notes.is_empty(), "{:?}", m.notes);
    }

    #[test]
    fn emblemweave_fields_override_plugin_metadata() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(LEGACY_PLUGIN_FILE),
            r#"{
                "id": "org.example.plugin",
                "name": "Plugin Name",
                "version": "1.0",
                "description": "From plugin",
                "authors": ["Plugin Author"],
                "abi": {"min": 1, "max": 1},
                "entry": {"windows": "Plugin.dll"}
            }"#,
        )
        .unwrap();
        let m = read_in(
            dir.path(),
            MANIFEST_FILE,
            r#"{
                "title": "Local Name",
                "author": "Local Author",
                "version": "2.0",
                "target_platform": "linux"
            }"#,
        );
        assert_eq!(m.origin, Source::EmblemWeave);
        assert_eq!(m.id, "org.example.plugin", "id falls back to plugin.json");
        assert_eq!(m.name, "Local Name");
        assert_eq!(m.author, "Local Author");
        assert_eq!(m.version, "2.0");
        assert_eq!(m.description, "From plugin");
        assert_eq!(m.supported_api_versions, ["nxp:1"]);
        assert_eq!(m.target_platforms, ["linux"], "stated fields win");
        assert!(m.notes.is_empty(), "{:?}", m.notes);
    }

    #[test]
    fn a_folder_without_a_manifest_uses_its_name_and_notes_mod_toml() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("_My Mod");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.toml"), "name = \"Other\"").unwrap();
        let m = read(&folder);
        assert_eq!(m.origin, Source::Folder);
        assert_eq!(m.id, "My Mod");
        assert_eq!(m.name, "My Mod");
        assert!(m.author.is_empty() && m.version.is_empty());
        assert!(m
            .notes
            .iter()
            .any(|n| n.contains("mod.toml") && n.contains("does not parse TOML")));
        let named = read_named(&folder, "Archive Title");
        assert_eq!(named.name, "Archive Title");
        assert_eq!(named.id, "Archive Title");
    }

    #[test]
    fn invalid_manifest_json_is_ignored_with_a_note_and_plugin_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MANIFEST_FILE), "{ not json").unwrap();
        std::fs::write(
            dir.path().join(LEGACY_PLUGIN_FILE),
            r#"{"id": "org.example.plugin", "name": "Plugin Mod", "abi": {"min": 1, "max": 1}}"#,
        )
        .unwrap();
        let m = read(dir.path());
        assert_eq!(m.origin, Source::Plugin);
        assert_eq!(m.name, "Plugin Mod");
        assert!(
            m.notes
                .iter()
                .any(|n| n.contains("emblemweave.json") && n.contains("not valid JSON")),
            "{:?}",
            m.notes
        );
    }

    #[test]
    fn wrong_field_types_and_bad_plugin_abi_are_ignored_with_notes() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Fallback Name");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(MANIFEST_FILE),
            r#"{
                "title": true,
                "dependencies": 3,
                "package_contents": [1, "romfs"],
                "supported_api_versions": []
            }"#,
        )
        .unwrap();
        std::fs::write(
            folder.join(LEGACY_PLUGIN_FILE),
            r#"{"abi": {"min": 4, "max": 1}, "entry": "not an object"}"#,
        )
        .unwrap();
        let m = read(&folder);
        assert_eq!(m.name, "Fallback Name");
        assert_eq!(m.package_contents, ["romfs"]);
        assert!(m.supported_api_versions.is_empty());
        assert!(m.target_platforms.is_empty());
        assert_eq!(m.origin, Source::EmblemWeave);
        for expected in [
            "title must be a non-empty string",
            "dependencies must be a string or list of strings",
            "some entries in package_contents",
            "abi must give integer min and max",
            "entry must be an object",
        ] {
            assert!(
                m.notes.iter().any(|n| n.contains(expected)),
                "missing note {expected:?}: {:?}",
                m.notes
            );
        }
    }

    #[test]
    fn a_romfs_package_with_satisfied_requirements_is_direct() {
        let m = Manifest {
            id: "me.romfs".to_string(),
            name: "RomFS".to_string(),
            package_contents: vec!["romfs".to_string()],
            target_platforms: vec!["windows".to_string()],
            supported_game_versions: vec!["131072".to_string()],
            required_runtimes: vec!["emblemweave".to_string()],
            dependencies: vec!["org.example.core".to_string()],
            conflicts: vec!["other.mod".to_string()],
            required_capabilities: vec!["nxp.notice".to_string()],
            ..Manifest::default()
        };
        let mut h = host();
        h.active_mods = Some(vec!["org.example.core".to_string()]);
        let report = classify_paths(&["romfs/Msg/Chapter.msbt.zst"], false);
        let result = classify(&m, &report, &h);
        assert_eq!(result.class, Class::Direct, "{result:?}");
        assert!(result.reasons[0].contains("detected RomFS"));
        assert!(result.summary.contains("supported by this host"));
    }

    #[test]
    fn layout_adaptations_are_classified_as_asset_adaptation() {
        let report = classify_paths(&["romfs/data.bin"], false);
        let result = classify_with_layout(
            &Manifest::default(),
            &report,
            &host(),
            &["g0-data/ is installed as romfs/".to_string()],
            &[],
        );
        assert_eq!(result.class, Class::AssetAdaptation);
        assert!(result.summary.contains("g0-data/"), "{result:?}");
        assert!(result.reasons.iter().any(|r| r.contains("g0-data/")));
    }

    #[test]
    fn code_for_another_platform_is_incompatible_or_partial_beside_romfs() {
        let mut linux = host();
        linux.platform = "linux".to_string();
        let dll = classify_paths(&["exefs/mod.dll"], true);
        let result = classify_with_layout(
            &Manifest::default(),
            &dll,
            &linux,
            &[],
            &["windows".to_string()],
        );
        assert_eq!(result.class, Class::Incompatible, "{result:?}");
        assert!(result.summary.contains("code libraries target windows"));

        let mixed = classify_paths(&["romfs/data.bin", "exefs/mod.dll"], true);
        let result = classify_with_layout(
            &Manifest::default(),
            &mixed,
            &linux,
            &[],
            &["windows".to_string()],
        );
        assert_eq!(result.class, Class::Partial, "{result:?}");
        assert!(result
            .summary
            .contains("only the RomFS content can be used"));

        let native = classify_with_layout(
            &Manifest::default(),
            &dll,
            &host(),
            &[],
            &["windows".to_string()],
        );
        assert_eq!(native.class, Class::Direct, "{native:?}");
    }

    #[test]
    fn code_hook_sites_need_runtime_hook_adaptation() {
        let report = classify_paths(&["exefs/mod.sites"], false);
        let result = classify(&Manifest::default(), &report, &host());
        assert_eq!(result.class, Class::RuntimeHookAdaptation, "{result:?}");
        assert!(result.summary.contains("hook sites"), "{result:?}");
    }

    #[test]
    fn nxp_code_needs_the_api_compatibility_layer() {
        let m = Manifest {
            supported_api_versions: vec!["nxp:1".to_string()],
            ..Manifest::default()
        };
        let report = classify_paths(&["exefs/plugin.dll"], true);
        let result = classify(&m, &report, &host());
        assert_eq!(result.class, Class::ApiLayer, "{result:?}");
        assert!(result.summary.contains("NXP"), "{result:?}");
        assert!(result
            .reasons
            .iter()
            .any(|r| r.contains("compatibility API")));
    }

    #[test]
    fn a_patch_for_another_build_needs_conversion_or_is_partial() {
        let build = "DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";
        let patch = format!("exefs/{build}.ips");
        let only_patch = classify_paths(&[&patch], false);
        let result = classify(&Manifest::default(), &only_patch, &host());
        assert_eq!(result.class, Class::PatchConversion, "{result:?}");
        assert!(result.summary.contains(build) && result.summary.contains("BUILD-A"));

        let combined = classify_paths(&["romfs/data.bin", &patch], false);
        let result = classify(&Manifest::default(), &combined, &host());
        assert_eq!(result.class, Class::Partial, "{result:?}");
        assert!(result.summary.contains("other parts can be installed"));
    }

    #[test]
    fn unsupported_files_are_partial_beside_a_part_and_incompatible_alone() {
        let mixed = classify_paths(&["romfs/data.bin", "exefs/plugin.nro"], false);
        let result = classify(&Manifest::default(), &mixed, &host());
        assert_eq!(result.class, Class::Partial, "{result:?}");
        assert!(result.reasons.iter().any(|r| r.contains("not installed:")));
        assert!(result.reasons.iter().any(|r| r.contains("NRO")));

        let nro_only = classify_paths(&["exefs/plugin.nro"], false);
        let result = classify(&Manifest::default(), &nro_only, &host());
        assert_eq!(result.class, Class::Incompatible, "{result:?}");
        assert!(result.summary.starts_with("cannot run as declared:"));
        assert!(result.summary.contains("NRO"), "{result:?}");
    }

    #[test]
    fn unmet_manifest_requirements_are_blockers() {
        let m = Manifest {
            target_platforms: vec!["switch".to_string()],
            supported_game_versions: vec!["999".to_string()],
            supported_api_versions: vec!["nxmod:8".to_string()],
            required_runtimes: vec!["other-host".to_string()],
            required_capabilities: vec!["nxp.private".to_string()],
            dependencies: vec!["org.example.core".to_string()],
            conflicts: vec!["other.mod".to_string()],
            ..Manifest::default()
        };
        let mut h = host();
        h.active_mods = Some(vec!["other.mod".to_string()]);
        let report = classify_paths(&["romfs/data.bin"], false);
        let result = classify(&m, &report, &h);
        assert_eq!(result.class, Class::Incompatible, "{result:?}");
        for expected in [
            "targets switch",
            "supports game 999",
            "supports API nxmod:8",
            "requires runtime other-host",
            "needs capability nxp.private",
            "needs dependency org.example.core",
            "conflicts with active mod other.mod",
        ] {
            assert!(
                result.reasons.iter().any(|r| r.contains(expected)),
                "missing reason {expected:?}: {:?}",
                result.reasons
            );
        }
    }

    #[test]
    fn unknown_host_facts_are_not_guessed() {
        let m = Manifest {
            supported_game_versions: vec!["131072".to_string()],
            required_capabilities: vec!["nxp.notice".to_string()],
            dependencies: vec!["org.example.core".to_string()],
            conflicts: vec!["other.mod".to_string()],
            ..Manifest::default()
        };
        let h = Host {
            platform: "windows".to_string(),
            game_versions: Vec::new(),
            game_build: None,
            api_versions: vec!["nxmod:1-7".to_string()],
            runtimes: vec!["emblemweave".to_string()],
            capabilities: None,
            active_mods: None,
        };
        let report = classify_paths(&["romfs/data.bin"], false);
        let result = classify(&m, &report, &h);
        assert_eq!(result.class, Class::Direct, "{result:?}");
        for expected in [
            "supported game version was not checked",
            "required capabilities (nxp.notice) were not checked",
            "dependencies (org.example.core) were not checked",
            "conflicts (other.mod) were not checked",
        ] {
            assert!(
                result.reasons.iter().any(|r| r.contains(expected)),
                "missing note {expected:?}: {:?}",
                result.reasons
            );
        }

        // A build ID and an update version are different facts: an unknown
        // update version is skipped even when the host build is known.
        let mut build_only = host();
        build_only.game_versions.clear();
        build_only.game_build = Some("DB93B0125F4850601D61C3EDDE012F8EB2ECFE77".to_string());
        let by_version = Manifest {
            supported_game_versions: vec!["131072".to_string()],
            ..Manifest::default()
        };
        let result = classify(&by_version, &report, &build_only);
        assert_eq!(result.class, Class::Direct, "{result:?}");
        assert!(result
            .reasons
            .iter()
            .any(|r| r.contains("supported game version was not checked")));

        let matched_build = Manifest {
            supported_game_versions: vec!["DB93B0125F4850601D61C3EDDE012F8EB2ECFE77".to_string()],
            ..Manifest::default()
        };
        assert_eq!(
            classify(&matched_build, &report, &build_only).class,
            Class::Direct
        );
        let wrong_build = Manifest {
            supported_game_versions: vec!["1111111111111111111111111111111111111111".to_string()],
            ..Manifest::default()
        };
        let result = classify(&wrong_build, &report, &build_only);
        assert_eq!(result.class, Class::Incompatible, "{result:?}");
        assert!(result.reasons.iter().any(|r| r.contains("supports game")));
    }

    #[test]
    fn api_ranges_and_declared_contents_are_checked() {
        let m = Manifest {
            supported_api_versions: vec!["nxmod:2-6".to_string()],
            package_contents: vec!["romfs".to_string(), "code".to_string()],
            ..Manifest::default()
        };
        let romfs = classify_paths(&["romfs/data.bin"], false);
        let result = classify(&m, &romfs, &host());
        assert_eq!(result.class, Class::Partial, "{result:?}");
        assert!(result.reasons.iter().any(|r| r.contains("declares code")));

        let mut ok = m.clone();
        ok.package_contents = vec!["romfs".to_string()];
        let result = classify(&ok, &romfs, &host());
        assert_eq!(result.class, Class::Direct, "{result:?}");

        ok.supported_api_versions = vec!["nxmod:8".to_string()];
        let result = classify(&ok, &romfs, &host());
        assert_eq!(result.class, Class::Incompatible, "{result:?}");
        assert!(result
            .reasons
            .iter()
            .any(|r| r.contains("supports API nxmod:8")));
    }

    #[test]
    fn active_mod_identities_include_enabled_folders_ids_and_names() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("Good Mod");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(
            good.join(MANIFEST_FILE),
            r#"{"id":"org.example.good","title":"Good Title","version":"2.0"}"#,
        )
        .unwrap();
        let off = dir.path().join("_Off Mod");
        std::fs::create_dir_all(&off).unwrap();
        std::fs::write(
            off.join(MANIFEST_FILE),
            r#"{"id":"org.example.off","title":"Off Title"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("Bare Folder")).unwrap();
        let ids = active_mod_identities(dir.path());
        for want in ["Good Mod", "org.example.good", "Good Title", "Bare Folder"] {
            assert!(ids.iter().any(|s| s == want), "missing {want:?}: {ids:?}");
        }
        assert!(
            !ids.iter()
                .any(|s| s.contains("Off") || s.contains("org.example.off")),
            "{ids:?}"
        );
    }
}
