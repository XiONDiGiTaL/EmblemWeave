//! RomFS mods: the game's `mods` folder, importing archives and folders, and
//! GameBanana.
//!
//! The engine lays every `<mods>/<name>/romfs` over the game's RomFS when the
//! game starts. A mod folder whose name starts with `_` is skipped, which is
//! how a mod is switched off. A mod's `exefs/` (or, for native Linux builds,
//! `lib/`) may hold code mods: native libraries the engine loads at start
//! (`runtime/include/nxrt/mod_api.h`) and the hook sites they need (`*.sites`,
//! built in by Build the game; see `sites.rs`).
//! `exefs/` patches (`.ips`, `.ips32`, `.pchtxt`) are applied to the launcher's
//! uncompressed copy of `main` before lifting and compiling; see `patches.rs`.
//! They are never applied to the user's dump or to the built Windows exe.
//!
//! Archives are unpacked with Windows' own `tar.exe` (libarchive), which reads
//! zip, 7z and rar. GameBanana is read through its public API with Windows'
//! own `curl.exe`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What EmblemWeave records about a mod it installed, in `emblemweave.json`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Info {
    pub title: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub gamebanana_id: Option<u64>,
    /// The GameBanana file this copy came from, so an update check can tell
    /// a newer upload from the one installed (authors often re-upload under
    /// the same version number).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<u64>,
    /// That file's name as uploaded. A page can hold two mods; their files'
    /// names keep them apart (`family`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_name: String,
    /// When GameBanana received that file (Unix seconds).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub file_date: u64,
    /// When the launcher installed this copy (Unix seconds).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub installed: u64,
    /// The variant picked when the download offered several (one per platform, say),
    /// or the translation variant a recognized patch was installed as, so a later
    /// rename of the folder or title still says which one it is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub variant: String,
    /// The newest upload the user chose to skip (its GameBanana date): no
    /// update is offered until a newer one appears.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skip_update: u64,
    /// Never offer updates for this copy: a personal port or a mod edited
    /// by hand that shares a GameBanana page with the original.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_updates: bool,
    /// The settings-looking files the download shipped (path in lower case →
    /// SHA-256), so an update can tell a default the user never touched from
    /// one they changed. `None` for a copy installed before this was
    /// recorded; an empty map for a download that shipped no settings files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipped: Option<std::collections::BTreeMap<String, String>>,
    /// The top-level folders and files installed besides `romfs` and `exefs` (`Choice::extras`).
    /// They are the mod's own data, not content: the Mods page, the site scan and the patch scan
    /// never look inside them (`find_named`). Launcher-owned: a manifest in a download cannot set it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write `info` into a mod's `emblemweave.json`, keeping any keys an author
/// or another tool put there that this launcher does not know.
pub fn write_info(folder: &Path, info: &Info) -> Result<(), String> {
    let file = folder.join("emblemweave.json");
    let mut v: serde_json::Value = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let ours = serde_json::to_value(info).map_err(|e| e.to_string())?;
    let obj = v.as_object_mut().expect("an object");
    // Fields that are now empty are dropped, so a cleared skip really clears.
    for k in [
        "file_id",
        "file_name",
        "file_date",
        "installed",
        "variant",
        "skip_update",
        "no_updates",
        "shipped",
        "extras",
    ] {
        obj.remove(k);
    }
    if let Some(o) = ours.as_object() {
        for (k, x) in o {
            obj.insert(k.clone(), x.clone());
        }
    }
    std::fs::write(&file, serde_json::to_string_pretty(&v).unwrap_or_default())
        .map_err(|e| format!("writing {}: {e}", file.display()))
}

/// A `plugin.json`, as Trinity's plugin layer and the NXP loaders write it.
/// Only the fields the Mods page can state as fact are kept: an unknown key
/// is ignored rather than guessed at.
#[derive(Debug, Clone, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// Present when the plugin is built against the NXP ABI (Trinity's plugin
    /// layer): `{"min": 1, "max": 4}`.
    pub abi: Option<Abi>,
    pub hosts: Vec<String>,
    pub capabilities: Vec<String>,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Abi {
    pub min: u32,
    pub max: u32,
}

/// What a folder under `mods/` actually holds. Derived from the files present,
/// never from the folder's name or a GameBanana title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// RomFS content the engine lays over the game's files.
    RomFs,
    /// An ExeFS code mod: a native library (and optionally `.sites`) the runtime loads.
    Code,
    /// `.ips` / `.ips32` / `.pchtxt` patches, applied when the game is built.
    Patch,
    /// More than one of the above in one folder.
    Combined,
    /// A component the launcher itself ships and the runtime needs: Trinity Core.
    Runtime,
    /// Manifests or loose files but no RomFS, code or patch payload.
    MetadataOnly,
    /// No files at all.
    Empty,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::RomFs => "RomFS",
            Kind::Code => "Code mod",
            Kind::Patch => "Patch",
            Kind::Combined => "RomFS + code",
            Kind::Runtime => "Runtime component",
            Kind::MetadataOnly => "Metadata only",
            Kind::Empty => "Empty folder",
        }
    }

    /// Whether the engine can load something from this folder.
    pub fn playable(self) -> bool {
        matches!(
            self,
            Kind::RomFs | Kind::Code | Kind::Patch | Kind::Combined | Kind::Runtime
        )
    }

    /// What a folder holds, from what the scanner found in it. A folder with
    /// only manifests is metadata, not a broken mod: authors ship one beside a
    /// RomFS tree, and an interrupted download can leave one behind.
    pub fn of(romfs: bool, code: bool, patches: bool, manifests: bool) -> Kind {
        match (romfs, code, patches) {
            (true, false, false) => Kind::RomFs,
            (false, true, false) => Kind::Code,
            (false, false, true) => Kind::Patch,
            (true, true, true)
            | (true, true, false)
            | (true, false, true)
            | (false, true, true) => Kind::Combined,
            (false, false, false) if manifests => Kind::MetadataOnly,
            (false, false, false) => Kind::Empty,
        }
    }
}

/// How a code mod talks to the runtime, when its own files say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// The NXP layer: a `plugin.json` with an ABI, Trinity identities or `nxp.*` interfaces.
    Trinity,
    /// The runtime's own NxModApi: the library exports `nxmod_init` / `nxmod_early`.
    NxMod,
    /// A library whose API nothing in the folder declares.
    Unknown,
}

impl Api {
    pub fn label(self) -> &'static str {
        match self {
            Api::Trinity => "Trinity / NXP",
            Api::NxMod => "NxModApi",
            Api::Unknown => "API not declared",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mod {
    pub path: PathBuf,
    pub name: String,
    pub enabled: bool,
    pub info: Info,
    pub files: usize,
    pub has_romfs: bool,
    pub has_exefs: bool,
    /// `exefs/` or `lib/` holds a code mod: a `.dll`, `.so` or `.sites`.
    pub has_code: bool,
    /// `exefs/` holds `.ips` / `.ips32` / `.pchtxt` patches.
    pub has_patches: bool,
    /// The `plugin.json` found at the folder's top, when it has one.
    pub plugin: Option<Plugin>,
    /// What the folder contains, from its files.
    pub kind: Kind,
    /// How its library talks to the runtime, when it has one.
    pub api: Api,
    /// `plugin.json` at the top of the folder (metadata, not necessarily a plugin).
    pub has_plugin_manifest: bool,
    /// `emblemweave.json` at the top of the folder.
    pub has_mod_manifest: bool,
    /// When this copy was installed: the recorded time, else the time its
    /// `emblemweave.json` was written (mods installed before it was recorded).
    pub installed_at: u64,
}

impl Mod {
    /// Trinity Core itself, recognized by the manifest identity the bundle
    /// installs (`org.xion.trinity.core`) or, for an older copy without the id,
    /// by the name it declares. A third-party mod is never matched by its
    /// folder name alone.
    pub fn is_trinity_core(&self) -> bool {
        let Some(p) = &self.plugin else { return false };
        p.id.eq_ignore_ascii_case("org.xion.trinity.core")
            || (p.name.eq_ignore_ascii_case("Trinity Core") && self.has_code)
    }

    /// A code mod that depends on Trinity Core's bridge rather than being it.
    pub fn uses_trinity(&self) -> bool {
        !self.is_trinity_core()
            && self.has_code
            && (self.api == Api::Trinity
                || self.plugin.as_ref().is_some_and(|p| {
                    p.dependencies.iter().any(|d| {
                        let d = d.to_ascii_lowercase();
                        d.contains("trinity") || d == "nxp" || d == "nxp.nxmod"
                    })
                }))
    }

    /// The version to show: the plugin manifest's, else the launcher's record.
    pub fn version(&self) -> &str {
        self.plugin
            .as_ref()
            .map(|p| p.version.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.info.version)
    }
}

/// The runtime environment switch Mod safe mode passes to the game process.
/// The runtime reads `NXRT_FS_DLL_MODS` before `[fs] dll_mods` in `emblemweave.ini`, so
/// this disables code-mod library loading for one child only. Mod folders, names,
/// order, archive handling and `emblemweave.ini` are not changed.
pub const SAFE_MODE_ENV: (&str, &str) = ("NXRT_FS_DLL_MODS", "0");

/// One-line label for the active launch mode, shared by the UI and reports.
pub fn mod_safe_mode_label(on: bool) -> &'static str {
    if on {
        "Mod safe mode: on (no code mods load; RomFS mods and built patches stay active)"
    } else {
        "Mod safe mode: off (enabled code mods load as usual)"
    }
}

/// Enabled code mods that Mod safe mode skips. This only reads the installed
/// list; it never renames, removes or reorders a mod folder.
pub fn safe_mode_skips(list: &[Mod]) -> Vec<&Mod> {
    list.iter().filter(|m| m.has_code && m.enabled).collect()
}

/// Whether the bytes of a code library name the runtime's NxModApi entry points
/// or an `nxp.*` interface. PE export names and ELF dynamic strings are stored
/// as plain ASCII in the image, so this is evidence from the file itself, not a
/// guess from its name.
pub fn dll_api(bytes: &[u8]) -> (bool, bool) {
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    (
        has(b"nxmod_init") || has(b"nxmod_early"),
        has(b"nxp.") || has(b"trinity_plugin"),
    )
}

fn read_dlls(exefs: &[PathBuf]) -> (bool, bool) {
    const CAP: u64 = 8 * 1024 * 1024;
    let mut nxmod = false;
    let mut nxp = false;
    for dir in exefs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if !kind(&e).is_some_and(|t| t.is_file())
                || !p
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("dll") || x.eq_ignore_ascii_case("so"))
            {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&p) else {
                continue;
            };
            if meta.len() > CAP {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&p) {
                let (n, x) = dll_api(&bytes);
                nxmod |= n;
                nxp |= x;
            }
        }
    }
    (nxmod, nxp)
}

/// The `exefs` folders of a mod (up to three folders deep), including an
/// emulator-style `exefs_patches` folder kept by a manually installed mod.
pub fn exefs_dirs(path: &Path) -> Vec<PathBuf> {
    let mut x = Vec::new();
    let skip = extras_of(path);
    find_named(path, "exefs", 3, &skip, &mut x);
    find_named(path, "exefs_patches", 3, &skip, &mut x);
    x.sort();
    x.dedup();
    x
}

/// Whether a code library the host would load cannot run on this build: a
/// Windows `exefs/*.dll` imports [`crate::compat::UNSHIPPED_RUNTIME_DLL`],
/// which a single-executable developer build does not ship (the runtime is
/// linked into weavecore.exe). A player build carries `weavecore.dll` beside
/// `weavecore.exe` (`player_build::runtime`), so the DLL can load there. On a Linux
/// host a `.so` the runtime loads is not blocked by a Windows DLL left beside
/// it; a mod that has only the DLL is.
pub fn uses_unshipped_runtime_dll(path: &Path) -> bool {
    let has = |dir: &Path, ext: &str| {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries.flatten().any(|e| {
                    kind(&e).is_some_and(|t| t.is_file())
                        && e.path()
                            .extension()
                            .is_some_and(|x| x.eq_ignore_ascii_case(ext))
                })
            })
            .unwrap_or(false)
    };
    let exefs = exefs_dirs(path);
    let dll_imports = exefs.iter().any(|dir| {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries.flatten().any(|e| {
                    let p = e.path();
                    kind(&e).is_some_and(|t| t.is_file())
                        && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll"))
                        && crate::compat::pe_imports_unshipped_runtime(&p)
                })
            })
            .unwrap_or(false)
    });
    if !dll_imports {
        return false;
    }
    if cfg!(windows) {
        // A player build ships weavecore.dll in engine/weavecore/tools/build and copies it beside weavecore.exe, exporting the
        // names these mod DLLs import (call_indirect, guest_trap, stx_diag, ...). Only a single-executable developer build
        // without that payload cannot load them.
        return !crate::engine::root()
            .is_some_and(|root| crate::player_build::runtime(&root).is_some());
    }
    // On Linux the runtime loads `.so` code mods and ignores a Windows DLL left beside one.
    !exefs.iter().any(|d| has(d, "so")) && lib_dirs(path).is_empty()
}

/// Whether a `lib` folder holds a native Linux `.so` code mod: a `.so` that
/// carries one of the runtime's entry-point names. A game data folder named
/// `lib` with an ordinary shared library is not a code mod.
fn lib_has_code(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|d| {
            d.flatten().any(|e| {
                kind(&e).is_some_and(|t| t.is_file())
                    && e.path()
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("so"))
                    && std::fs::metadata(e.path()).is_ok_and(|m| m.len() <= 8 * 1024 * 1024)
                    && std::fs::read(e.path())
                        .ok()
                        .is_some_and(|b| crate::modclass::dll_has_entry(&b))
            })
        })
        .unwrap_or(false)
}

/// The `lib` folders of a mod that hold a native Linux `.so` code mod. The
/// walk stops at `romfs/` and `exefs/`: a game data folder named `lib` is not
/// a code mod.
pub fn lib_dirs(path: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, depth: usize, skip: &[String], out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if !kind(&e).is_some_and(|t| t.is_dir()) {
                continue;
            }
            let low = e.file_name().to_string_lossy().to_ascii_lowercase();
            if low == "lib" {
                if lib_has_code(&p) {
                    out.push(p);
                }
            } else if depth > 0
                && low != "romfs"
                && low != "exefs"
                && !skip.iter().any(|s| s.eq_ignore_ascii_case(&low))
            {
                walk(&p, depth - 1, &[], out);
            }
        }
    }
    let mut x = Vec::new();
    walk(path, 3, &extras_of(path), &mut x);
    x
}

/// The extras the launcher installed in a mod folder (`Info::extras`), read from its manifest.
/// Content is never looked for in them. A copy installed before extras were recorded has no
/// `extras` list: its other top-level entries beside `romfs` and `exefs` are its data, so an
/// update can still keep them. A bare RomFS folder has neither at its top and keeps none.
fn extras_of(folder: &Path) -> Vec<String> {
    let manifest = std::fs::read_to_string(folder.join("emblemweave.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let Some(manifest) = manifest else {
        return Vec::new();
    };
    if let Some(extras) = manifest.get("extras").and_then(|e| e.as_array()) {
        return extras
            .iter()
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect();
    }
    // An installed copy always has the launcher's manifest; an unzipped folder without one is
    // looked through as before, even when it has a `romfs` folder.
    if !folder.join("romfs").is_dir() && !folder.join("exefs").is_dir() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let Some(t) = kind(&e) else { continue };
        let n = e.file_name().to_string_lossy().into_owned();
        let low = n.to_lowercase();
        if n.starts_with('.')
            || low == "__macosx"
            || low == "romfs"
            || low == "exefs"
            || low == "exefs_patches"
            || (low == "lib" && lib_has_code(&folder.join("lib")))
            || low == "plugin.json"
            || low == "emblemweave.json"
        {
            continue;
        }
        if t.is_dir() || t.is_file() {
            out.push(n);
        }
    }
    out.sort();
    out
}

fn exefs_has(dir: &Path, exts: &[&str]) -> bool {
    std::fs::read_dir(dir)
        .map(|d| {
            d.flatten().any(|e| {
                let p = e.path();
                kind(&e).is_some_and(|t| t.is_file())
                    && p.extension().is_some_and(|x| {
                        exts.iter()
                            .any(|w| x.to_string_lossy().eq_ignore_ascii_case(w))
                    })
            })
        })
        .unwrap_or(false)
}

/// Patch files may sit in a subfolder of `exefs/`; `patches::inspect` walks
/// that tree, so installation and the Mods page must see the same files.
fn exefs_has_patches(dir: &Path) -> bool {
    exefs_has(dir, &["ips", "ips32", "pchtxt"])
        || std::fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .filter(|e| kind(e).is_some_and(|t| t.is_dir()))
                    .any(|e| exefs_has_patches(&e.path()))
            })
            .unwrap_or(false)
}

/// An `exefs` folder that holds a file the launcher never installs: an
/// executable, a script, or a library (which may lack an entry point).
fn exefs_has_unsupported(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|d| {
            d.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                let ext = n.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
                e.path().is_file() && (ext == "dll" || crate::modclass::is_executable(ext))
            })
        })
        .unwrap_or(false)
}

/// An `exefs` folder that holds a code mod for this engine (a native library or hook sites).
pub fn is_code_exefs(dir: &Path) -> bool {
    exefs_has(dir, &["dll", "so", "sites"])
}

pub fn dir() -> Option<PathBuf> {
    crate::engine::run_dir().map(|d| d.join("mods"))
}

/// Where removed mods go (outside the mods folder, so the engine never sees them).
pub fn removed_dir() -> Option<PathBuf> {
    crate::engine::run_dir().map(|d| d.join("mods-removed"))
}

/// A directory entry's kind without following it: symbolic links and
/// junctions (reparse points that name another place) are skipped by every
/// walk, so a mod cannot reach outside its own folder.
fn kind(e: &std::fs::DirEntry) -> Option<std::fs::FileType> {
    e.file_type().ok().filter(|t| !t.is_symlink())
}

/// `skip`: top-level folders of `root` not to look in (an installed mod's extras).
fn find_named(root: &Path, name: &str, depth: usize, skip: &[String], out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if kind(&e).is_some_and(|t| t.is_dir()) {
            if p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
            {
                out.push(p);
            } else if depth > 0
                && !skip
                    .iter()
                    .any(|s| e.file_name().to_string_lossy().eq_ignore_ascii_case(s))
            {
                find_named(&p, name, depth - 1, &[], out);
            }
        }
    }
}

pub fn list(mods: &Path) -> Vec<Mod> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(mods) else {
        return out;
    };
    for e in entries.flatten() {
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        let folder = e.file_name().to_string_lossy().into_owned();
        // `.partial-…` is an install being built; the engine skips dot folders too.
        if folder.starts_with('.') {
            continue;
        }
        let enabled = !(folder.starts_with('_') || folder.starts_with('-'));
        let name = folder.trim_start_matches(['_', '-']).to_string();
        let info = std::fs::read_to_string(path.join("emblemweave.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| Info {
                title: name.clone(),
                ..Info::default()
            });
        let (mut r, mut x) = (Vec::new(), Vec::new());
        let extras = extras_of(&path);
        find_named(&path, "romfs", 3, &extras, &mut r);
        find_named(&path, "exefs", 3, &extras, &mut x);
        find_named(&path, "exefs_patches", 3, &extras, &mut x);
        x.sort();
        x.dedup();
        let l = lib_dirs(&path);
        let has_code = x.iter().any(|d| is_code_exefs(d)) || !l.is_empty();
        let has_patches = x.iter().any(|d| exefs_has_patches(d));
        let has_plugin_manifest = path.join("plugin.json").is_file();
        let has_mod_manifest = path.join("emblemweave.json").is_file();
        let plugin = std::fs::read_to_string(path.join("plugin.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Plugin>(&t).ok())
            .filter(|p| !p.id.is_empty() || !p.name.is_empty() || !p.version.is_empty());
        let (nxmod, nxp) = if has_code {
            let (a, b) = read_dlls(&x);
            let (c, d) = read_dlls(&l);
            (a || c, b || d)
        } else {
            (false, false)
        };
        let api = if plugin.as_ref().is_some_and(|p| {
            p.abi.is_some()
                || p.id.to_ascii_lowercase().contains("trinity")
                || p.capabilities
                    .iter()
                    .any(|c| c.to_ascii_lowercase().starts_with("nxp."))
        }) || nxp
        {
            Api::Trinity
        } else if nxmod {
            Api::NxMod
        } else {
            Api::Unknown
        };
        let mut kind = Kind::of(
            !r.is_empty(),
            has_code,
            has_patches,
            has_plugin_manifest || has_mod_manifest,
        );
        if plugin.as_ref().is_some_and(|p| {
            p.id.eq_ignore_ascii_case("org.xion.trinity.core")
                || (p.name.eq_ignore_ascii_case("Trinity Core") && has_code)
        }) {
            kind = Kind::Runtime;
        }
        let written = std::fs::metadata(path.join("emblemweave.json"))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let installed_at = if info.installed > 0 {
            info.installed
        } else {
            written
        };
        out.push(Mod {
            files: crate::saves::summary(&path).0,
            path,
            name,
            enabled,
            info,
            has_romfs: !r.is_empty(),
            has_exefs: !x.is_empty(),
            has_code,
            has_patches,
            plugin,
            kind,
            api,
            has_plugin_manifest,
            has_mod_manifest,
            installed_at,
        });
    }
    // Case-insensitive folder order, the order the runtime lays RomFS overlays and starts code mods in; names that differ only
    // by case fall back to their bytes, as the runtime's installed_mods() does, so ties never depend on the file system's order.
    out.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

pub fn set_enabled(m: &Mod, on: bool) -> Result<PathBuf, String> {
    let parent = m.path.parent().ok_or("no parent folder")?;
    let to = parent.join(if on {
        m.name.clone()
    } else {
        format!("_{}", m.name)
    });
    if to == m.path {
        return Ok(to);
    }
    std::fs::rename(&m.path, &to).map_err(|e| format!("renaming {}: {e}", m.path.display()))?;
    Ok(to)
}

/// Move a mod out of the mods folder into `mods-removed`.
pub fn remove(m: &Mod) -> Result<PathBuf, String> {
    let bin = removed_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    move_aside(&m.path, &bin, &m.name)
}

/// Move `folder` into `bin` as `name`, or `name (2)`, `name (3)`… when taken.
fn move_aside(folder: &Path, bin: &Path, name: &str) -> Result<PathBuf, String> {
    move_aside_io(folder, bin, name).map_err(|e| format!("moving {}: {e}", folder.display()))
}

fn move_aside_io(folder: &Path, bin: &Path, name: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(bin)?;
    let mut to = bin.join(name);
    let mut n = 1;
    while to.exists() {
        n += 1;
        to = bin.join(format!("{name} ({n})"));
    }
    rename_retry(folder, &to)?;
    Ok(to)
}

/// Another process may have a file in the folder open: Windows' sharing
/// violation (32), or access denied (5), which a rename of a folder whose
/// files are open also gives.
fn in_use(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32) | Some(5))
}

/// A file that two or more switched-on mods each replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The file inside the RomFS, as `Graphics/Character/x.bin`.
    pub file: String,
    /// The mods that replace it, in the order the engine lays them down.
    pub mods: Vec<String>,
}

/// The folder a mod's files sit in, `romfs` or an older `g0-data` overlay.
/// A file inside it is `romfs_root(m).join(relative path)` with the game's
/// case-insensitive spelling, which `modweave::resolve_ci` resolves.
pub fn romfs_root(m: &Mod) -> Option<PathBuf> {
    romfs_of(m)
}

fn romfs_of(m: &Mod) -> Option<PathBuf> {
    let mut found = Vec::new();
    find_named(&m.path, "romfs", 3, &extras_of(&m.path), &mut found);
    if found.is_empty() {
        // A mod installed before `analyze` learned the recomp layout can still have its overlay in `g0-data/`.
        find_named(&m.path, "g0-data", 3, &extras_of(&m.path), &mut found);
    }
    found.into_iter().min()
}

fn walk_rel(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let Some(t) = kind(&e) else { continue };
        if t.is_dir() {
            walk_rel(&p, base, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            // The engine's file system ignores case, so two spellings of one
            // path are one file.
            out.push(rel.to_string_lossy().replace('\\', "/").to_lowercase());
        }
    }
}

/// Every file that two or more switched-on mods replace, with the mods that
/// replace it. The engine's overlay order decides which one wins; this says
/// which files are decided that way.
pub fn conflicts(list: &[Mod]) -> Vec<Conflict> {
    use std::collections::BTreeMap;
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in list.iter().filter(|m| m.enabled) {
        let Some(root) = romfs_of(m) else { continue };
        let mut files = Vec::new();
        walk_rel(&root, &root, &mut files);
        // Two spellings of one path inside one mod are one file to the game: count the mod once, in a stable order.
        files.sort();
        files.dedup();
        for f in files {
            seen.entry(f).or_default().push(m.info.title.clone());
        }
    }
    seen.into_iter()
        .filter(|(_, mods)| mods.len() > 1)
        .map(|(file, mods)| Conflict { file, mods })
        .collect()
}

/// Switch mods on or off so the set that is on matches `want` (mod names
/// without the `_` a switched-off one carries). One that cannot be renamed
/// does not stop the rest. Returns how many changed and what failed.
pub fn apply_profile(list: &[Mod], want: &[String]) -> (usize, Vec<String>) {
    let mut changed = 0;
    let mut failed = Vec::new();
    for m in list {
        // The bundled runtime component is not the player's to switch: a profile
        // that does not name it (every profile saved before it shipped) would
        // otherwise switch Trinity Core off and break the mods that need it.
        if m.kind == Kind::Runtime {
            continue;
        }
        let on = want.iter().any(|w| w.eq_ignore_ascii_case(&m.name));
        if on != m.enabled {
            match set_enabled(m, on) {
                Ok(_) => changed += 1,
                Err(e) => failed.push(e),
            }
        }
    }
    (changed, failed)
}

/// A folder name safe on Windows.
pub fn clean_name(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let t = t
        .trim()
        .trim_matches('.')
        .trim_start_matches(['_', '-'])
        .trim()
        .to_string();
    // Windows refuses a name that ends in a dot or a space, and cutting at 80 can leave one.
    let t: String = t
        .chars()
        .take(80)
        .collect::<String>()
        .trim_end_matches(['.', ' '])
        .to_string();
    if t.is_empty() {
        return "mod".into();
    }
    // `CON`, `NUL`, `COM1`… are devices on Windows, with or without an extension.
    let (stem, rest) = t.split_at(t.find('.').unwrap_or(t.len()));
    if is_device(stem) {
        format!("{stem}_{rest}")
    } else {
        t
    }
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn system_tool(name: &str) -> PathBuf {
    #[cfg(not(windows))]
    {
        // A Unix launcher must use its own tar/curl: under WSL `tar.exe` resolves
        // to the Windows binary, which cannot write a `/tmp` path.
        return PathBuf::from(name.trim_end_matches(".exe"));
    }
    #[cfg(windows)]
    {
        let sys = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let p = sys.join("System32").join(name);
        if p.is_file() {
            p
        } else {
            PathBuf::from(name)
        }
    }
}

fn has_extension(archive: &Path, want: &str) -> bool {
    archive
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(want))
}

/// Whether a ZIP or a 7z has to be read with a crate rather than `tar`.
/// Windows' `tar.exe` is bsdtar, which reads both; a Unix launcher gets its own
/// `tar`, which is GNU tar and reads only tar. That is why a downloaded `.zip`
/// or `.7z` used to fail on Linux before anything was unpacked.
fn read_by_crate(archive: &Path, want: &str) -> bool {
    !cfg!(windows) && has_extension(archive, want)
}

fn zip_by_crate(archive: &Path) -> bool {
    read_by_crate(archive, "zip")
}

fn seven_zip_by_crate(archive: &Path) -> bool {
    read_by_crate(archive, "7z")
}

/// A RAR is read by the `rar-reader` crate on every system, so one reader
/// serves both and the Windows `tar.exe` build no longer decides whether a RAR
/// opens.
fn rar_by_crate(archive: &Path) -> bool {
    has_extension(archive, "rar")
}

fn unpack(archive: &Path, to: &Path) -> Result<(), String> {
    if zip_by_crate(archive) {
        return unpack_zip(archive, to);
    }
    if seven_zip_by_crate(archive) {
        return unpack_7z(archive, to);
    }
    if rar_by_crate(archive) {
        return unpack_rar(archive, to);
    }
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let out = hidden(
        Command::new(system_tool("tar.exe"))
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(to),
    )
    .output()
    .map_err(|e| format!("running tar: {e}"))?;
    if !out.status.success() && !only_unreadable_names(&String::from_utf8_lossy(&out.stderr)) {
        return Err(format!(
            "could not unpack {}: {}",
            archive.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// A mod download is small; these stop a compressed bomb, or an archive wrongly packed by its author, before it fills
/// the disk. They apply to every archive that goes through [`prepare`], whether it was picked, dropped or downloaded.
pub const MAX_ARCHIVE_ENTRIES: u64 = 60_000;
pub const MAX_ARCHIVE_BYTES: u64 = 8 << 30;

fn tar_listing(archive: &Path, flag: &str) -> Result<String, String> {
    let out = hidden(Command::new(system_tool("tar.exe")).arg(flag).arg(archive))
        .output()
        .map_err(|e| format!("reading the list of files in {}: {e}", archive.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{} is not an archive this build can read: {}",
            archive.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What an archive lists, checked before anything is written: names that would land outside the staging folder (an
/// absolute path, a drive letter, a `..` part), entries that are links rather than files, and the number of entries and
/// their total size. `tar.exe` refuses the path cases itself; checking them here makes the refusal a message the page
/// shows, and adds the limits it has no opinion about.
pub fn check_listing(names: &str, verbose: &str) -> Result<(), String> {
    let mut entries = 0u64;
    for name in names.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        entries += 1;
        if entries > MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "it holds more than {MAX_ARCHIVE_ENTRIES} files, which is not a mod"
            ));
        }
        EntryChecks::path(name)?;
    }
    let mut bytes = 0u64;
    for line in verbose.lines().filter(|l| !l.trim().is_empty()) {
        let mut fields = line.split_whitespace();
        let mode = fields.next().unwrap_or("");
        if mode.starts_with('l') || mode.starts_with('h') {
            return Err(format!(
                "\"{}\" is a link, not a file: mod archives hold plain files and folders",
                line.split_whitespace().last().unwrap_or(line)
            ));
        }
        if let Some(size) = line
            .split_whitespace()
            .nth(4)
            .and_then(|s| s.parse::<u64>().ok())
        {
            bytes = bytes.saturating_add(size);
            if bytes > MAX_ARCHIVE_BYTES {
                return Err(EntryChecks::too_big());
            }
        }
    }
    Ok(())
}

/// A ZIP read with the `zip` crate: the checks [`EntryChecks`] makes for every
/// reader, from the archive's own directory.
fn check_zip(archive: &Path) -> Result<(), String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| format!("it is not an archive this build can read: {e}"))?;
    let mut checks = EntryChecks::default();
    for i in 0..zip.len() {
        let entry = zip
            .by_index(i)
            .map_err(|e| format!("reading an archive entry: {e}"))?;
        let name = entry
            .name()
            .map(|n| n.into_owned())
            .map_err(|e| format!("reading an archive entry name: {e}"))?;
        checks.check(&name, entry.size())?;
        if entry.is_symlink() || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(format!(
                "\"{name}\" is a link, not a file: mod archives hold plain files and folders"
            ));
        }
    }
    Ok(())
}

/// Unpack a ZIP read by [`check_zip`], writing only inside `to`. The declared
/// size is checked before each entry is written, so a header that claims more
/// than a mod may hold is refused before it fills the disk.
fn unpack_zip(archive: &Path, to: &Path) -> Result<(), String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| {
        format!(
            "{} is not an archive this build can read: {e}",
            archive.display()
        )
    })?;
    let mut unpack = Unpack::start(to)?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("reading an archive entry: {e}"))?;
        let name = entry
            .name()
            .map(|n| n.into_owned())
            .map_err(|e| format!("reading an archive entry name: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(format!(
                "\"{name}\" points outside the folder it is unpacked into"
            ));
        };
        if entry.is_dir() {
            unpack.folder(&rel).map_err(|e| e.to_string())?;
            continue;
        }
        unpack.fits(entry.size())?;
        let dest = to.join(&rel);
        unpack
            .place(&rel)
            .map_err(|e| format!("creating {}: {e}", dest.display()))?;
        let mut out = std::fs::File::create(&dest)
            .map_err(|e| format!("creating {}: {e}", dest.display()))?;
        let declared = entry.size();
        let n = copy_capped(&mut entry, &mut out, declared, &name)?;
        unpack.wrote(n)?;
    }
    Ok(())
}

/// Read one archive entry into its file without ever writing past the size
/// the archive declared for it.
fn copy_capped(
    reader: &mut dyn std::io::Read,
    out: &mut dyn std::io::Write,
    limit: u64,
    label: &str,
) -> Result<u64, String> {
    let mut limited = std::io::Read::take(&mut *reader, limit.saturating_add(1));
    let n = std::io::copy(&mut limited, out).map_err(|e| format!("extracting {label}: {e}"))?;
    if n > limit {
        return Err(format!("{label} is larger than its declared size"));
    }
    Ok(n)
}

fn is_7z_symlink(entry: &sevenz_rust2::ArchiveEntry) -> bool {
    entry.has_windows_attributes && (entry.windows_attributes >> 16) & 0o170000 == 0o120000
}

/// A 7z read with the crate the add-on pack reader already uses: the checks
/// [`EntryChecks`] makes for every reader, from the archive header, so nothing
/// is unpacked before the names are known.
fn check_7z(archive: &Path) -> Result<(), String> {
    let reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty())
        .map_err(|e| format!("it is not an archive this build can read: {e}"))?;
    let mut checks = EntryChecks::default();
    for entry in &reader.archive().files {
        checks.check(&entry.name, entry.size)?;
        if is_7z_symlink(entry) {
            return Err(format!(
                "\"{}\" is a link, not a file: mod archives hold plain files and folders",
                entry.name
            ));
        }
    }
    Ok(())
}

/// Unpack a 7z read by [`check_7z`], writing only inside `to`. A bad name stops
/// the walk at once: `EntryDecision::Stop` leaves the rest of the archive
/// unread, and nothing is left half written outside the staging folder.
fn unpack_7z(archive: &Path, to: &Path) -> Result<(), String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let mut reader = sevenz_rust2::ArchiveReader::new(file, sevenz_rust2::Password::empty())
        .map_err(|e| {
            format!(
                "{} is not an archive this build can read: {e}",
                archive.display()
            )
        })?;
    let mut unpack = Unpack::start(to)?;
    let mut failure: Option<String> = None;
    let walked = reader.for_each_entries_with_decision(|entry, input| {
        use sevenz_rust2::EntryDecision;
        if failure.is_some() {
            return Ok(EntryDecision::Stop);
        }
        if is_7z_symlink(entry) {
            failure = Some(format!(
                "\"{}\" is a link, not a file: mod archives hold plain files and folders",
                entry.name
            ));
            return Ok(EntryDecision::Stop);
        }
        let rel = match EntryChecks::path(&entry.name) {
            Ok(rel) => rel,
            Err(e) => {
                failure = Some(e);
                return Ok(EntryDecision::Stop);
            }
        };
        if entry.is_directory() {
            if let Err(e) = unpack.folder(&rel) {
                failure = Some(e.to_string());
                return Ok(EntryDecision::Stop);
            }
            return Ok(EntryDecision::Continue);
        }
        if let Err(e) = unpack.fits(entry.size) {
            failure = Some(e);
            return Ok(EntryDecision::Stop);
        }
        let dest = to.join(&rel);
        let copied = unpack
            .place(&rel)
            .and_then(|_| std::fs::File::create(&dest))
            .map_err(|e| format!("extracting {}: {e}", entry.name))
            .and_then(|mut out| copy_capped(input, &mut out, entry.size, &entry.name));
        match copied {
            Ok(n) => match unpack.wrote(n) {
                Ok(()) => Ok(EntryDecision::Continue),
                Err(e) => {
                    failure = Some(e);
                    Ok(EntryDecision::Stop)
                }
            },
            Err(e) => {
                failure = Some(e);
                Ok(EntryDecision::Stop)
            }
        }
    });
    if let Some(e) = failure {
        return Err(e);
    }
    walked.map_err(|e| format!("reading 7z: {e}"))
}

/// What every archive reader checks before anything is written, so the ZIP, 7z
/// and RAR paths cannot drift apart: a name is relative and has no `..` part, an
/// archive holds no more than [`MAX_ARCHIVE_ENTRIES`] entries and unpacks to no
/// more than [`MAX_ARCHIVE_BYTES`].
#[derive(Default)]
struct EntryChecks {
    entries: u64,
    bytes: u64,
}

impl EntryChecks {
    /// One entry's name, as a path under the staging folder. The archive chooses
    /// the name, so an absolute path, a drive letter and a `..` part are refused
    /// before anything is created.
    fn path(name: &str) -> Result<PathBuf, String> {
        let text = name.replace('\\', "/");
        if text.starts_with('/') || (text.len() >= 2 && text.as_bytes()[1] == b':') {
            return Err(format!(
                "\"{name}\" is an absolute path, not a file inside the mod"
            ));
        }
        let mut rel = PathBuf::new();
        for part in text.split('/').filter(|p| !p.is_empty() && *p != ".") {
            if part == ".." {
                return Err(format!(
                    "\"{name}\" points outside the folder it is unpacked into"
                ));
            }
            if !portable_name(part) {
                return Err(format!(
                    "\"{name}\" contains a name Windows cannot use: \"{part}\""
                ));
            }
            rel.push(part);
        }
        Ok(rel)
    }

    /// Check one entry: its name, its unpacked size, and how many entries have
    /// been seen so far.
    fn check(&mut self, name: &str, size: u64) -> Result<PathBuf, String> {
        self.entries += 1;
        if self.entries > MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "it holds more than {MAX_ARCHIVE_ENTRIES} files, which is not a mod"
            ));
        }
        let rel = Self::path(name)?;
        self.bytes = self.bytes.saturating_add(size);
        if self.bytes > MAX_ARCHIVE_BYTES {
            return Err(Self::too_big());
        }
        Ok(rel)
    }

    fn too_big() -> String {
        format!(
            "it unpacks to more than {} GiB, which is not a mod",
            MAX_ARCHIVE_BYTES >> 30
        )
    }
}

/// The writes the three unpack paths share: the staging folder, the folders an
/// entry needs above it, and the running total that stops a compressed bomb.
/// Each reader still words a failed write itself, so a message keeps naming its
/// format: the ZIP and RAR paths say `creating <path>`, the 7z path says
/// `extracting <entry>`.
struct Unpack {
    to: PathBuf,
    written: u64,
}

impl Unpack {
    fn start(to: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        Ok(Self {
            to: to.to_path_buf(),
            written: 0,
        })
    }

    /// The folder an entry names, made on its own.
    fn folder(&self, rel: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(self.to.join(rel))
    }

    /// The place one file is written to, with the folders above it made first.
    fn place(&self, rel: &Path) -> std::io::Result<PathBuf> {
        let dest = self.to.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(dest)
    }

    /// Refuse an entry whose declared size would pass the cap, before it is
    /// written.
    fn fits(&self, size: u64) -> Result<(), String> {
        if self.written.saturating_add(size) > MAX_ARCHIVE_BYTES {
            return Err(EntryChecks::too_big());
        }
        Ok(())
    }

    /// Count what an entry wrote, and refuse the archive once the total passes
    /// the cap.
    fn wrote(&mut self, n: u64) -> Result<(), String> {
        self.written = self.written.saturating_add(n);
        if self.written > MAX_ARCHIVE_BYTES {
            return Err(EntryChecks::too_big());
        }
        Ok(())
    }
}

/// The bounds `rar-reader` applies while it reads headers and data. They match
/// [`EntryChecks`] so a compressed bomb is refused before it reaches the
/// staging folder.
fn rar_limits() -> rar_reader::Limits {
    let mut limits = rar_reader::Limits::default();
    limits.max_entries = MAX_ARCHIVE_ENTRIES as u32;
    limits.max_entry_size = MAX_ARCHIVE_BYTES;
    limits.max_total_size = MAX_ARCHIVE_BYTES;
    limits
}

/// A RAR read with the `rar-reader` crate on every system: the checks
/// [`EntryChecks`] makes for every reader, from the archive header.
fn check_rar(archive: &Path) -> Result<(), String> {
    let rar = rar_reader::Archive::open_path(archive, rar_limits())
        .map_err(|e| format!("it is not an archive this build can read: {e}"))?;
    let mut checks = EntryChecks::default();
    for entry in rar.entries() {
        let rel = checks.check(&entry.name, entry.size)?;
        if entry.is_link() {
            return Err(format!(
                "\"{}\" is a link, not a file: mod archives hold plain files and folders",
                rel.display()
            ));
        }
        if entry.encrypted {
            return Err(format!(
                "\"{}\" is encrypted, and a mod archive is read without a password",
                rel.display()
            ));
        }
    }
    Ok(())
}

/// Unpack a RAR read by [`check_rar`], writing only inside `to`. A name, link,
/// encrypted entry or write that fails stops extraction at once and is removed
/// from the staging folder.
fn unpack_rar(archive: &Path, to: &Path) -> Result<(), String> {
    let mut rar = rar_reader::Archive::open_path(archive, rar_limits()).map_err(|e| {
        format!(
            "{} is not an archive this build can read: {e}",
            archive.display()
        )
    })?;
    let mut unpack = Unpack::start(to)?;
    let total = std::rc::Rc::new(std::cell::Cell::new(0u64));
    for index in 0..rar.entries().len() {
        let entry = rar.entries()[index].clone();
        let rel = EntryChecks::path(&entry.name)?;
        if entry.is_link() {
            return Err(format!(
                "\"{}\" is a link, not a file: mod archives hold plain files and folders",
                rel.display()
            ));
        }
        if entry.encrypted {
            return Err(format!(
                "\"{}\" is encrypted, and a mod archive is read without a password",
                rel.display()
            ));
        }
        // A RAR lists its folders as entries of their own. Make the folder
        // instead of letting a later file create a parent path by accident.
        if entry.is_dir() {
            unpack
                .folder(&rel)
                .map_err(|e| format!("creating {}: {e}", to.join(&rel).display()))?;
            continue;
        }
        if !entry.is_file() {
            return Err(format!(
                "\"{}\" is not a regular file or folder",
                rel.display()
            ));
        }
        unpack.fits(entry.size)?;
        let dest = to.join(&rel);
        let file = unpack
            .place(&rel)
            .and_then(|_| std::fs::File::create(&dest))
            .map_err(|e| format!("creating {}: {e}", dest.display()))?;
        let mut writer = BoundedWriter::new(file, entry.size, total.clone(), MAX_ARCHIVE_BYTES);
        let extracted = rar
            .extract(index, &mut writer)
            .map_err(|e| format!("reading RAR: {e}"))
            .and_then(|n| {
                std::io::Write::flush(&mut writer)
                    .map_err(|e| format!("extracting {}: {e}", entry.name))?;
                unpack.wrote(n)
            });
        if let Err(e) = extracted {
            drop(writer);
            let _ = std::fs::remove_file(&dest);
            return Err(e);
        }
    }
    Ok(())
}

/// A writer for one archive entry that refuses to write more than the entry
/// declared or more than the whole archive may expand to.
struct BoundedWriter<W: std::io::Write> {
    inner: W,
    entry_written: u64,
    entry_limit: u64,
    total_written: std::rc::Rc<std::cell::Cell<u64>>,
    total_limit: u64,
}

impl<W: std::io::Write> BoundedWriter<W> {
    fn new(
        inner: W,
        entry_limit: u64,
        total_written: std::rc::Rc<std::cell::Cell<u64>>,
        total_limit: u64,
    ) -> Self {
        Self {
            inner,
            entry_written: 0,
            entry_limit,
            total_written,
            total_limit,
        }
    }
}

impl<W: std::io::Write> std::io::Write for BoundedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let len = buf.len() as u64;
        if self.entry_written.saturating_add(len) > self.entry_limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "entry is larger than its declared size",
            ));
        }
        if self.total_written.get().saturating_add(len) > self.total_limit {
            return Err(std::io::Error::other(EntryChecks::too_big()));
        }
        let n = self.inner.write(buf)?;
        self.entry_written = self.entry_written.saturating_add(n as u64);
        self.total_written
            .set(self.total_written.get().saturating_add(n as u64));
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// The two listings `tar.exe` gives for an archive, checked by [`check_listing`].
fn check_archive(archive: &Path) -> Result<(), String> {
    if zip_by_crate(archive) {
        return check_zip(archive).map_err(|e| {
            format!(
                "{}: {e}",
                archive.file_name().unwrap_or_default().to_string_lossy()
            )
        });
    }
    if seven_zip_by_crate(archive) {
        return check_7z(archive).map_err(|e| {
            format!(
                "{}: {e}",
                archive.file_name().unwrap_or_default().to_string_lossy()
            )
        });
    }
    if rar_by_crate(archive) {
        return check_rar(archive).map_err(|e| {
            format!(
                "{}: {e}",
                archive.file_name().unwrap_or_default().to_string_lossy()
            )
        });
    }
    let names = tar_listing(archive, "-tf")?;
    let verbose = tar_listing(archive, "-tvf")?;
    check_listing(&names, &verbose).map_err(|e| {
        format!(
            "{}: {e}",
            archive.file_name().unwrap_or_default().to_string_lossy()
        )
    })
}

/// Whether the reader [`prepare`] will use can list this archive here. A ZIP,
/// 7z and RAR each have their own reader on the systems that need one, so the
/// question only reaches `tar` for a 7z on Windows, where `tar.exe` is bsdtar:
/// a build of it without 7z support cannot read one. A fixture test asks this
/// first and says SKIP, rather than turning a job red over a fixture the
/// launcher would also refuse.
fn reader_lists(archive: &Path) -> bool {
    if zip_by_crate(archive) || seven_zip_by_crate(archive) || rar_by_crate(archive) {
        return true;
    }
    tar_listing(archive, "-tf").is_ok()
}

/// Windows' `tar.exe` (bsdtar) cannot create an entry whose name it cannot read
/// (the Chinese README and bug-report files in a zip packed on a CJK system) and
/// exits 1 after extracting everything else. When that is all it complains about,
/// the unpack succeeded: the skipped entries have no usable name anyway.
fn only_unreadable_names(stderr: &str) -> bool {
    let mut skipped = 0;
    for line in stderr.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.contains("Archive entry has empty or unreadable filename")
            && line.ends_with("skipping")
        {
            skipped += 1;
        } else if !line.contains("Error exit delayed from previous errors") {
            return false;
        }
    }
    skipped > 0
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let (s, d) = (e.path(), to.join(e.file_name()));
        let Some(t) = kind(&e) else { continue };
        if t.is_dir() {
            copy_tree(&s, &d)?;
        } else if t.is_file() {
            std::fs::copy(&s, &d).map_err(|e| format!("copying {}: {e}", s.display()))?;
        }
    }
    Ok(())
}

/// Top-level RomFS folders of this game, used to recognize a mod packed
/// without a `romfs` folder.
const ROMFS_TOP: &[&str] = &[
    "Animation",
    "Character",
    "Effect",
    "Font",
    "GameData",
    "Graphics",
    "Layout",
    "Map",
    "Movie",
    "Msg",
    "Sound",
    "Shader",
];

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub mods: Vec<String>,
    /// A mod with only hook sites or a native library and no RomFS.
    pub exefs_only: bool,
    /// A mod with only ExeFS patches and no RomFS or code.
    pub patch_only: bool,
    /// A mod brought hook sites or patches: the game needs building again before they take effect.
    pub needs_build: bool,
    /// The variants installed were optional parts of one mod, not variants
    /// that exclude each other (`Prepared::exclusive`): every one is
    /// switched on.
    pub parts: bool,
    /// An update: where the copy it replaced was moved, and how many of
    /// that copy's settings files were carried over.
    pub replaced: Option<(PathBuf, usize)>,
    /// `.ini` settings files kept as the user had them, with the sections
    /// and keys the new version added merged in with their defaults: the
    /// file (path inside the mod) and what was added (`Section/key`).
    pub merged: Vec<(String, Vec<String>)>,
    /// Other settings files kept as the user had them where the new version
    /// ships its own: its default is beside the user's as `<name>.new`.
    pub new_beside: Vec<String>,
    /// Settings files the old download shipped and the user changed that
    /// the new version no longer ships (renamed or dropped): the user's
    /// copy was kept in the mod folder, where the mod may not read it.
    pub dropped: Vec<String>,
    /// The new copy was installed switched off because this mod, already on,
    /// is the same one (the same GameBanana mod, or a code mod with a library of
    /// the same name): two copies switched on would both load.
    pub off_for: Option<String>,
    /// The new copy was installed switched off because it cannot work here:
    /// its patch names another game build.
    pub off_reason: Option<String>,
}

/// One thing a download can install: a `romfs` and/or an `exefs` from one
/// folder. A download that offers several (one per platform, or a light
/// and a dark theme) has one `Choice` each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What tells it apart from the other choices (the folder name that
    /// differs), empty when there is only one.
    pub label: String,
    pub romfs: Option<PathBuf>,
    pub exefs: Option<PathBuf>,
    /// Other `exefs`-like folders that belong to the same choice (for example
    /// `exefs/` code beside an emulator `exefs_patches/` folder): their files
    /// install into the same `exefs/` folder.
    pub extra_exefs: Vec<PathBuf>,
    /// How well it fits this PC build, from its folder names: above zero
    /// for EmblemWeave / recomp / PC builds, below zero for console or
    /// emulator builds.
    pub fit: i32,
    pub files: usize,
    /// Its files, relative and in lower case (`romfs/msg/a`, `exefs/x.dll`):
    /// variants that share one replace each other (`Prepared::exclusive`).
    pub paths: Vec<String>,
    /// What else the mod's folder holds besides `romfs` and `exefs` (its own data
    /// folders, README, LICENSE, source, manifest): copied with it by `build_folder`.
    /// See `extra_entries`.
    pub extras: Vec<PathBuf>,
    /// Why its extras cannot be installed (a name, a case collision, a limit). Kept with the
    /// choice, so that the other choices of the download still install; `build_folder` fails with it.
    pub extras_error: Option<String>,
    /// What the choice holds, from its files: the preview and the install use
    /// this one answer, so a package is classified once.
    pub report: crate::modclass::Report,
    /// Patch files the install-time preflight rejected (syntax, size): shown in
    /// the review so a broken patch is visible before the game build refuses it.
    pub patch_issues: Vec<String>,
    /// Layout adaptations package detection applied for this choice (`g0-data/`
    /// or a bare RomFS folder as `romfs/`, `lib/` or `exefs_patches/` as `exefs/`).
    pub layout_adaptations: Vec<String>,
    /// Platforms of the accepted native code libraries (`windows` for a `.dll`,
    /// `linux` for an `.so`). Empty when the choice has no native library.
    pub code_platforms: Vec<String>,
}

/// A download or folder unpacked and looked at, before anything is written
/// to the mods folder. `discard` removes the unpacked copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The unpacked copy, removed by `discard` (none for a folder installed in place).
    pub stage: Option<PathBuf>,
    pub info: Info,
    pub choices: Vec<Choice>,
    /// The download has an `exefs` but nothing this engine can use.
    pub unusable_exefs: bool,
    pub patch_only: bool,
    pub exefs_only: bool,
    /// Pairs of choices that ship a file at the same path with different content
    /// (light/dark variants of one file): they replace each other. Pairs that
    /// share only byte-identical files (two map packs carrying the same textures)
    /// do not: both can be on.
    pub clashes: Vec<(usize, usize)>,
    /// The unified manifest metadata read for each choice, in `choices` order.
    pub manifests: Vec<crate::modmanifest::Manifest>,
    /// The compatibility classification for each choice, in `choices` order.
    pub compatibility: Vec<crate::modmanifest::Compatibility>,
}

impl Prepared {
    pub fn discard(&self) {
        if let Some(s) = &self.stage {
            let _ = std::fs::remove_dir_all(s);
        }
    }

    /// The choice to preselect: the best fit, the first on a tie.
    pub fn recommended(&self) -> usize {
        let mut best = 0;
        for (i, c) in self.choices.iter().enumerate() {
            if c.fit > self.choices[best].fit {
                best = i;
            }
        }
        best
    }

    /// The choice an update should take: the variant installed before, or
    /// the only one. A copy installed before variants were recorded is
    /// matched by its name, which carried the variant's folder. `None` means
    /// the user has to choose.
    pub fn same_variant(&self, info: &Info) -> Option<usize> {
        if self.choices.len() == 1 {
            return Some(0);
        }
        if !info.variant.is_empty() {
            return self
                .choices
                .iter()
                .position(|c| c.label.eq_ignore_ascii_case(&info.variant));
        }
        // Installed by this launcher with no variant: the download had one, now several. An
        // install time alone does not say so: Skip records one on a copy from an older launcher.
        if info.installed > 0 && (info.file_id.is_some() || info.shipped.is_some()) {
            return None;
        }
        let t = info.title.to_lowercase();
        let hits: Vec<usize> = (0..self.choices.len())
            .filter(|&i| {
                !self.choices[i].label.is_empty()
                    && t.contains(&self.choices[i].label.to_lowercase())
            })
            .collect();
        if hits.len() == 1 {
            Some(hits[0])
        } else {
            None
        }
    }

    /// The download's variants are builds of one mod for different platforms
    /// (Switch, emulator, PC, Obelisk, recomp…), which exclude each other,
    /// rather than optional parts to install together: two or more of them
    /// name a platform. One that alone names one (`PC portraits` beside
    /// `Main`) is a part.
    pub fn platform_builds(&self) -> bool {
        named_platforms(self.choices.iter()) >= 2
    }

    /// The picked variants exclude each other, so only one of them may be on:
    /// they are platform builds (two or more name a platform), or two of them
    /// share a file (`romfs/…` or `exefs/…` at the same relative path), as a
    /// light and a dark theme of the same files do. Only variants whose
    /// files are all different are optional parts, all switched on.
    pub fn exclusive(&self, picks: &[usize]) -> bool {
        let chosen: Vec<&Choice> = picks.iter().filter_map(|&i| self.choices.get(i)).collect();
        if chosen.len() < 2 {
            return false;
        }
        if named_platforms(chosen.iter().copied()) >= 2 {
            return true;
        }
        self.clashes
            .iter()
            .any(|(a, b)| picks.contains(a) && picks.contains(b))
    }
}

/// Whether two files hold the same bytes: sizes first, then fixed-size chunks,
/// so a large shared game file is never read into memory whole.
fn same_bytes(x: &Path, y: &Path) -> bool {
    use std::io::Read;
    let (Ok(mx), Ok(my)) = (std::fs::metadata(x), std::fs::metadata(y)) else {
        return false;
    };
    if mx.len() != my.len() {
        return false;
    }
    let (Ok(mut fx), Ok(mut fy)) = (std::fs::File::open(x), std::fs::File::open(y)) else {
        return false;
    };
    let (mut bx, mut by) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = match fx.read(&mut bx) {
            Ok(0) => return true,
            Ok(n) => n,
            Err(_) => return false,
        };
        if fy.read_exact(&mut by[..n]).is_err() || bx[..n] != by[..n] {
            return false;
        }
    }
}

/// Which pairs of choices ship a file at one path with different bytes.
fn find_clashes(choices: &[Choice]) -> Vec<(usize, usize)> {
    let file_of = |c: &Choice, rel: &str| -> Option<PathBuf> {
        // `paths` are lower case; find the real file by walking the same folder.
        let (top, rest) = rel.split_once('/')?;
        let bases: Vec<&Path> = if top == "romfs" {
            c.romfs.iter().map(PathBuf::as_path).collect()
        } else {
            c.exefs
                .iter()
                .chain(c.extra_exefs.iter())
                .map(PathBuf::as_path)
                .collect()
        };
        for base in bases {
            let mut cur = base.to_path_buf();
            let mut found = true;
            for part in rest.split('/') {
                let hit = std::fs::read_dir(&cur).ok().and_then(|d| {
                    d.flatten()
                        .find(|e| e.file_name().to_string_lossy().to_lowercase() == part)
                });
                match hit {
                    Some(e) => cur = e.path(),
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            if found {
                return Some(cur);
            }
        }
        None
    };
    let mut out = Vec::new();
    for a in 0..choices.len() {
        for b in a + 1..choices.len() {
            let (pa, pb) = (&choices[a].paths, &choices[b].paths);
            let shared: Vec<&String> = pa.iter().filter(|p| pb.binary_search(p).is_ok()).collect();
            // Two copies of one code mod would both load and register their hooks twice,
            // so any shared exefs file keeps the pair exclusive, whatever its bytes.
            let differ = shared.iter().any(|rel| {
                rel.starts_with("exefs/")
                    || match (file_of(&choices[a], rel), file_of(&choices[b], rel)) {
                        (Some(x), Some(y)) => !same_bytes(&x, &y),
                        _ => true,
                    }
            });
            if differ {
                out.push((a, b));
            }
        }
    }
    out
}

/// How many of these variants name a platform, by folder names.
fn named_platforms<'a>(choices: impl Iterator<Item = &'a Choice>) -> usize {
    choices
        .filter(|c| c.fit != 0 || platform_label(&c.label))
        .count()
}

/// A variant's folder name that names a platform: anything `fit` scores,
/// and the bare platform words it leaves alone because they are ordinary
/// words in mod names too (`Switch`, `Windows`).
pub fn platform_label(label: &str) -> bool {
    let l = label.to_lowercase();
    fit(&l) != 0
        || l.split(|c: char| !c.is_alphanumeric()).any(|w| {
            matches!(
                w,
                "switch" | "nx" | "console" | "windows" | "win64" | "linux" | "steam" | "desktop"
            )
        })
}

/// How well a file or folder name fits the engine this launcher uses. Mod
/// pages often carry a Switch / emulator build beside the PC one, and the
/// source code beside the mod; native Linux also prefers `.so` / Linux builds
/// over Windows `.dll` builds.
pub fn fit(text: &str) -> i32 {
    fit_for(text, crate::engine::native_engine())
}

/// [`fit`] for one engine target, split out so tests can name both without a
/// built engine.
fn fit_for(text: &str, native_linux: bool) -> i32 {
    let t = text.to_lowercase();
    // Whole words, so "Weapon Switch", "NPC" or "Sweden" do not count.
    let words: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    let mut n = 0;
    for (w, score) in [
        ("emblemweave", 3),
        ("recomp", 2),
        ("recomps", 2),
        ("recompiled", 2),
        ("obelisk", 2),
        ("pc", 2),
        ("dll", 1),
        ("atmosphere", -3),
        ("layeredfs", -3),
        ("emulator", -3),
        ("emulators", -3),
        ("emu", -3),
        ("emus", -3),
        ("yuzu", -3),
        ("ryujinx", -3),
        ("eden", -2),
        ("sudachi", -3),
        ("citron", -3),
        ("nro", -2),
    ] {
        if has(w) {
            n += score;
        }
    }
    // A `.so` library is decisive for the native Linux engine; a bare word
    // "so" in a description must not count.
    let has_so = t.match_indices(".so").any(|(i, m)| {
        t.as_bytes()
            .get(i + m.len())
            .is_none_or(|c| !c.is_ascii_alphanumeric())
    });
    if native_linux {
        if has_so {
            n += 2;
        }
        if has("linux") {
            n += 2;
        }
    }
    // Phrases that only name a platform: "(Switch)", "for Switch", "Windows build".
    let pair = |a: &str, b: &str| words.windows(2).any(|w| w[0] == a && w[1] == b);
    let bracketed = |w: &str| {
        let chars: Vec<char> = t.chars().collect();
        let wc: Vec<char> = w.chars().collect();
        (0..chars.len().saturating_sub(wc.len() - 1)).any(|i| {
            chars[i..].starts_with(&wc)
                && i > 0
                && chars[i - 1] == '('
                && chars.get(i + wc.len()).is_none_or(|c| !c.is_alphanumeric())
        })
    };
    if bracketed("switch") || pair("nintendo", "switch") || pair("for", "switch") {
        n -= 2;
    }
    if t.contains("contents/0") {
        n -= 2;
    }
    if !native_linux && (bracketed("windows") || pair("for", "windows") || pair("windows", "build"))
    {
        n += 2;
    }
    n
}

/// Look at an unpacked download (or a folder) and list what it can install.
/// Syntax and size problems in the patch files under one choice's `exefs`
/// or `exefs_patches` folder. The build still checks the patch against the
/// game's build ID and main size; these checks need neither.
fn patch_file_issues(exefs: &Path) -> Vec<String> {
    let mut names = Vec::new();
    walk_rel_cased(exefs, exefs, &mut names);
    names.sort();
    let mut issues = Vec::new();
    for rel in names {
        let Some(ext) = Path::new(&rel)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        if !crate::modclass::PATCH_EXTENSIONS
            .iter()
            .any(|e| e.eq_ignore_ascii_case(&ext))
        {
            continue;
        }
        if let Err(e) = crate::patches::validate_patch_file(&exefs.join(&rel)) {
            issues.push(format!("{rel}: {e}"));
            if issues.len() == 8 {
                issues.push("further patch problems are not listed".into());
                break;
            }
        }
    }
    issues
}

/// `modclass::classify` names a patch's game build from its file name. A `.pchtxt`
/// can declare it in its `@nsobid-…` header instead, so fold those declarations in:
/// a patch for another game build is then installed switched off, and a mod with
/// patches for several builds stays on because its build cannot be told apart.
fn apply_pchtxt_builds(
    report: &mut crate::modclass::Report,
    paths: &[String],
    exefs_sources: &[&Path],
) {
    let mut builds: Vec<String> = report.build.iter().cloned().collect();
    for path in paths {
        let lower = path.to_ascii_lowercase();
        let Some(rel) = lower.strip_prefix("exefs/") else {
            continue;
        };
        if !rel.ends_with(".pchtxt") {
            continue;
        }
        let Some(id) = exefs_sources.iter().find_map(|dir| {
            find_file_ci(dir, rel)
                .and_then(|file| std::fs::read(file).ok())
                .and_then(|bytes| crate::modclass::build_from_pchtxt(&bytes))
        }) else {
            continue;
        };
        // A 32-digit name is the short form of the 40-digit build ID its header
        // can carry; keep those as one build so it is not mistaken for two.
        if !builds
            .iter()
            .any(|b| crate::retranslation::same_build(b, &id))
        {
            builds.push(id);
        }
    }
    builds.sort();
    match builds.len() {
        0 => {}
        1 => report.build = builds.pop(),
        _ => {
            report.build = None;
            let note = format!("the patches name several builds: {}", builds.join(", "));
            if !report.notes.iter().any(|n| n == &note) {
                report.notes.push(note);
            }
        }
    }
}

pub fn analyze(staged: &Path) -> Result<(Vec<Choice>, bool, bool, bool), String> {
    let mut romfs = Vec::new();
    find_named(staged, "romfs", 4, &[], &mut romfs);
    if romfs.is_empty() {
        // A mod packed for fefw-recomp's own folder layout wraps its overlay in `g0-data/` (the name of the game image's
        // root folder) instead of `romfs/`. Its contents are the overlay, exactly as a romfs folder's are, so it is
        // installed as `<mod>/romfs` and the runtime needs no second convention (Firebird's Weave, GameBanana 750206,
        // whose 24 MB of GameData/Layout/Msg/plans sat beside a DLL that did load: the mod was code-only on install and
        // every data-driven menu and feature it brings was dropped).
        find_named(staged, "g0-data", 4, &[], &mut romfs);
    }
    romfs.sort();
    if romfs.is_empty() {
        // A folder whose top level looks like the game's RomFS.
        let mut root = staged.to_path_buf();
        for _ in 0..3 {
            let looks = std::fs::read_dir(&root)
                .map(|d| {
                    d.flatten().any(|e| {
                        ROMFS_TOP
                            .iter()
                            .any(|t| e.file_name().to_string_lossy().eq_ignore_ascii_case(t))
                    })
                })
                .unwrap_or(false);
            if looks {
                romfs.push(root.clone());
                break;
            }
            let subdirs: Vec<PathBuf> = std::fs::read_dir(&root)
                .map(|d| {
                    d.flatten()
                        .filter(|e| kind(e).is_some_and(|t| t.is_dir()))
                        .map(|e| e.path())
                        .collect()
                })
                .unwrap_or_default();
            if subdirs.len() != 1 {
                break;
            }
            root = subdirs[0].clone();
        }
    }
    let mut exefs = Vec::new();
    find_named(staged, "exefs", 4, &[], &mut exefs);
    // Emulator LayeredFS packages keep patches under `exefs_patches/` (usually
    // in a patchset subfolder). They install under `exefs/` like any other patch.
    find_named(staged, "exefs_patches", 4, &[], &mut exefs);
    // Native Linux packages may put their code mod in `lib/*.so` (the layout
    // Trinity's Linux payload uses). Install it under `exefs/`, where the
    // runtime loads `.so` files on every platform layout.
    exefs.extend(lib_dirs(staged));
    exefs.sort();
    exefs.dedup();
    let code: Vec<PathBuf> = exefs.iter().filter(|e| is_code_exefs(e)).cloned().collect();
    let patches: Vec<PathBuf> = exefs
        .iter()
        .filter(|e| exefs_has_patches(e))
        .cloned()
        .collect();
    // An `exefs` with only an executable or a DLL without an entry point is
    // looked at too, so the review can say it is not installed.
    let content: Vec<PathBuf> = exefs
        .iter()
        .filter(|e| is_code_exefs(e) || exefs_has_patches(e) || exefs_has_unsupported(e))
        .cloned()
        .collect();
    if romfs.is_empty() && content.is_empty() {
        if !exefs.is_empty() {
            return Ok((Vec::new(), true, false, false));
        }
        return Err("no romfs folder, patches or game files were found in it".into());
    }
    let patch_only = romfs.is_empty() && code.is_empty() && !patches.is_empty();
    let exefs_only = romfs.is_empty() && patches.is_empty() && !code.is_empty();
    // What each mod is made of: its romfs and/or all exefs-like folders from the same folder.
    let mut units: Vec<(Option<PathBuf>, Option<PathBuf>, Vec<PathBuf>)> = if romfs.is_empty() {
        content
            .iter()
            .map(|x| (None, Some(x.clone()), Vec::new()))
            .collect()
    } else {
        romfs
            .iter()
            .map(|r| {
                let mut paired = content.iter().filter(|x| pairs(r, x));
                let first = paired.next().cloned();
                let rest = paired.cloned().collect();
                (Some(r.clone()), first, rest)
            })
            .collect()
    };
    if !romfs.is_empty() {
        for x in &content {
            let paired = romfs.iter().any(|r| pairs(r, x));
            if !paired {
                units.push((None, Some(x.clone()), Vec::new()));
            }
        }
    }
    // Each choice's folder below the download, as path parts.
    let parts: Vec<Vec<String>> = units
        .iter()
        .map(|(r, x, _)| {
            let key = r
                .as_ref()
                .or(x.as_ref())
                .expect("a unit has a romfs or an exefs");
            let wrapped = key.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                // `romfs/` and the recomp layout's `g0-data/` are wrappers around a mod folder; a bare RomFS folder
                // (Graphics/, Msg/…) is its own home.
                n.eq_ignore_ascii_case("romfs") || n.eq_ignore_ascii_case("g0-data")
            });
            let home = if romfs.iter().any(|q| Some(q) == r.as_ref()) && !wrapped {
                key.clone()
            } else {
                key.parent().map(Path::to_path_buf).unwrap_or_default()
            };
            home.strip_prefix(staged)
                .map(|p| {
                    p.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    let labels = labels(&parts);
    // The folder each choice's `romfs` and `exefs` sit in: what else it holds belongs to the mod.
    // A bare RomFS folder (Graphics/, Msg/…) is game data, not a mod folder: it has no other content.
    let homes: Vec<Option<PathBuf>> = units
        .iter()
        .map(|(r, x, _)| match (r, x) {
            (Some(r), _)
                if !r
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("romfs")) =>
            {
                None
            }
            (Some(p), _) | (None, Some(p)) => p.parent().map(Path::to_path_buf),
            (None, None) => None,
        })
        .collect();
    // Another choice inside a choice's folder (a pack, a nested sample) makes it unclear whose the
    // other files are: such a choice installs only what its manifest declares (`declared_extras`).
    let ambiguous: Vec<bool> = homes
        .iter()
        .enumerate()
        .map(|(i, h)| {
            h.as_ref().is_some_and(|h| {
                units.iter().enumerate().any(|(j, (r, x, extra))| {
                    j != i && r.iter().chain(x).chain(extra).any(|p| p.starts_with(h))
                })
            })
        })
        .collect();
    let choices = units
        .into_iter()
        .zip(labels)
        .zip(parts)
        .zip(homes.into_iter().zip(ambiguous))
        .map(
            |((((r, x, extra_exefs), label), parts), (home, ambiguous))| {
                let layout_adaptations =
                    detected_layout_adaptations(r.as_deref(), x.as_deref(), &extra_exefs);
                let mut dirs: Vec<(&Path, &str)> = Vec::new();
                if let Some(r) = r.as_deref() {
                    dirs.push((r, "romfs"));
                }
                for d in x.iter().chain(extra_exefs.iter()) {
                    dirs.push((d.as_path(), "exefs"));
                }
                let mut names = Vec::new();
                let mut paths = Vec::new();
                for (d, top) in dirs {
                    let at = names.len();
                    walk_rel(d, d, &mut names);
                    paths.extend(names[at..].iter().map(|n| format!("{top}/{n}")));
                }
                paths.sort();
                paths.dedup();
                // An NRO plugin only runs on an emulator's plugin loader.
                let nro = if names.iter().any(|n| n.ends_with(".nro"))
                    && !names
                        .iter()
                        .any(|n| n.ends_with(".dll") || n.ends_with(".so"))
                {
                    -3
                } else {
                    0
                };
                let (extras, extras_error) = match home.map(|h| extra_entries(&h, ambiguous)) {
                    Some(Ok(e)) => (e, None),
                    Some(Err(e)) => (Vec::new(), Some(e)),
                    None => (Vec::new(), None),
                };
                let exefs_sources: Vec<&Path> = x
                    .iter()
                    .chain(extra_exefs.iter())
                    .map(PathBuf::as_path)
                    .collect();
                let mut report = crate::modclass::classify(&paths, &|p| {
                    let rel = p.strip_prefix("exefs/").unwrap_or(p);
                    exefs_sources.iter().any(|dir| {
                        find_file_ci(dir, rel)
                            .and_then(|f| std::fs::read(f).ok())
                            .is_some_and(|b| crate::modclass::dll_has_entry(&b))
                    })
                });
                apply_pchtxt_builds(&mut report, &paths, &exefs_sources);
                let code_platforms = detected_code_platforms(&paths, &report);
                let mut patch_issues = Vec::new();
                for d in &exefs_sources {
                    patch_issues.extend(patch_file_issues(d));
                }
                if patch_issues.len() > 8 {
                    patch_issues.truncate(8);
                    patch_issues.push("further patch problems are not listed".into());
                }
                Choice {
                    fit: fit(&parts.join("/")) + nro,
                    label,
                    romfs: r,
                    exefs: x,
                    extra_exefs,
                    files: names.len(),
                    paths,
                    extras,
                    extras_error,
                    report,
                    patch_issues,
                    layout_adaptations,
                    code_platforms,
                }
            },
        )
        .collect::<Vec<_>>();
    if choices.is_empty() || choices.iter().all(|c| !c.report.installable()) {
        let why = choices
            .iter()
            .flat_map(|c| c.report.unsupported.iter())
            .next()
            .cloned()
            .unwrap_or_else(|| "no romfs folder, patches or game files were found in it".into());
        return Err(format!("nothing installable: {why}"));
    }
    Ok((choices, false, patch_only, exefs_only))
}

/// An `exefs` belongs with a `romfs` beside it, or inside a bare RomFS
/// folder (one that holds `Graphics/`, `Msg/`… itself).
fn pairs(romfs: &Path, exefs: &Path) -> bool {
    exefs.parent() == romfs.parent() || exefs.parent() == Some(romfs)
}

/// Short names that tell the choices apart: the first folder in which their
/// paths differ (`Emulators`, `Obelisk Chamber (PC recomp)`), more of the
/// path only where that is not enough. One choice needs no name.
fn labels(parts: &[Vec<String>]) -> Vec<String> {
    if parts.len() < 2 {
        return vec![String::new(); parts.len()];
    }
    let mut common = 0;
    while parts.iter().all(|p| p.len() > common)
        && parts
            .iter()
            .all(|p| p[common].eq_ignore_ascii_case(&parts[0][common]))
    {
        common += 1;
    }
    let first: Vec<String> = parts
        .iter()
        .map(|p| p.get(common).cloned().unwrap_or_default())
        .collect();
    let mut out: Vec<String> = first
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let unique = first.iter().filter(|g| g.eq_ignore_ascii_case(f)).count() == 1;
            let label = if unique && !f.is_empty() {
                f.clone()
            } else {
                parts[i][common.min(parts[i].len())..].join(" / ")
            };
            if label.is_empty() {
                "main".to_string()
            } else {
                label
            }
        })
        .collect();
    // Whatever is still the same gets a number, so every choice has its own name.
    for i in 1..out.len() {
        let base = out[i].clone();
        let mut n = 1;
        while out[..i].iter().any(|o| o.eq_ignore_ascii_case(&out[i])) {
            n += 1;
            out[i] = format!("{base} ({n})");
        }
    }
    out
}

/// Installs and updates run on worker threads; this keeps two of them from
/// picking the same folder name at once.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn free_name(mods: &Path, want: &str) -> String {
    let mut name = want.to_string();
    let mut n = 1;
    while mods.join(&name).exists()
        || mods.join(format!("_{name}")).exists()
        || mods.join(format!("-{name}")).exists()
    {
        n += 1;
        name = format!("{want} ({n})");
    }
    name
}

/// The code library file names in an `exefs` or `lib` folder, lowercase. Two
/// code mods that ship the same one are most likely two copies of one mod.
fn dll_names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .filter(|e| kind(e).is_some_and(|t| t.is_file()))
                .map(|e| e.file_name().to_string_lossy().to_lowercase())
                .filter(|n| n.ends_with(".dll") || n.ends_with(".so"))
                .collect()
        })
        .unwrap_or_default()
}

/// A switched-on mod in `mods` that a new copy would load beside: the same
/// file of the same GameBanana mod, else a code mod with a library of the same
/// name. Its title. The page id alone is not enough, as a page can hold two
/// mods: the file names must be of one family too (`family`), unless either
/// copy's file is not known.
fn already_on(mods: &Path, gb: Option<u64>, file_name: &str, dlls: &[String]) -> Option<String> {
    let fam = family(file_name);
    let mut same_code = None;
    for e in std::fs::read_dir(mods).ok()?.flatten() {
        let folder = e.file_name().to_string_lossy().into_owned();
        if !kind(&e).is_some_and(|t| t.is_dir()) || folder.starts_with(['.', '_', '-']) {
            continue;
        }
        let path = e.path();
        let info: Option<Info> = std::fs::read_to_string(path.join("emblemweave.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let same_mod = gb.is_some()
            && info.as_ref().is_some_and(|i| {
                let theirs = family(&i.file_name);
                i.gamebanana_id == gb && (fam.is_empty() || theirs.is_empty() || theirs == fam)
            });
        let same_dll = !dlls.is_empty()
            && exefs_dirs(&path)
                .iter()
                .chain(lib_dirs(&path).iter())
                .any(|x| dll_names(x).iter().any(|n| dlls.contains(n)));
        let title = || {
            info.clone()
                .map(|i| i.title)
                .filter(|t| !t.is_empty())
                .unwrap_or(folder.clone())
        };
        if same_mod {
            return Some(title());
        }
        if same_dll && same_code.is_none() {
            same_code = Some(title());
        }
    }
    same_code
}

/// Code mods switched on together that ship a library of the same name: both
/// load, most likely two copies of one mod. One entry per library, as
/// `exefs/<name>.dll`, `exefs/<name>.so` or `lib/<name>.so`.
pub fn code_clashes(list: &[Mod]) -> Vec<Conflict> {
    use std::collections::BTreeMap;
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in list.iter().filter(|m| m.enabled && m.has_code) {
        let mut names: Vec<String> = exefs_dirs(&m.path)
            .iter()
            .flat_map(|x| dll_names(x).into_iter().map(|n| format!("exefs/{n}")))
            .chain(
                lib_dirs(&m.path)
                    .iter()
                    .flat_map(|x| dll_names(x).into_iter().map(|n| format!("lib/{n}"))),
            )
            .collect();
        names.sort();
        names.dedup();
        for n in names {
            seen.entry(n).or_default().push(m.info.title.clone());
        }
    }
    seen.into_iter()
        .filter(|(_, mods)| mods.len() > 1)
        .map(|(file, mods)| Conflict { file, mods })
        .collect()
}

/// Most files and bytes of extras one mod may bring. Archives are unpacked without a limit here, so
/// these keep what is copied into `mods/` (and read again for settings hashes) in proportion to a
/// code mod's data folder and its source; a mod that needs more is unzipped into `mods/` by hand.
const MAX_EXTRA_FILES: usize = 10_000;
const MAX_EXTRA_BYTES: u64 = 256 * 1024 * 1024;
/// Longest path inside an extra folder: `mods/<name>/` takes up to 80 more, and Windows tools
/// (and many mods' own DLLs) still stop at 260.
const MAX_EXTRA_PATH: usize = 150;

/// A name that is a device on Windows with or without an extension (`CON`, `NUL`, `COM1`...).
fn is_device(stem: &str) -> bool {
    let up = stem.trim_end().to_ascii_uppercase();
    matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((up.starts_with("COM") || up.starts_with("LPT"))
            && up.len() == 4
            && up.as_bytes()[3].is_ascii_digit()
            && up.as_bytes()[3] != b'0')
}

/// Whether a file or folder name can exist on Windows as written, as `clean_name` makes sure of for
/// the folders the launcher names itself: none of `<>:"/\|?*` (a `:` would be a stream), no control
/// characters, no trailing dot or space, no device name.
fn portable_name(n: &str) -> bool {
    !n.is_empty()
        && !n
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        && !n.ends_with(['.', ' '])
        && !is_device(n.split_at(n.find('.').unwrap_or(n.len())).0)
}

/// What extras bring so far, against `MAX_EXTRA_FILES` / `MAX_EXTRA_BYTES`.
#[derive(Default)]
struct Tally {
    files: usize,
    bytes: u64,
}

impl Tally {
    fn add(&mut self, rel: &str, len: u64) -> Result<(), String> {
        self.files += 1;
        self.bytes += len;
        if self.files > MAX_EXTRA_FILES || self.bytes > MAX_EXTRA_BYTES {
            return Err(format!(
                "{rel}: the files beside romfs and exefs are more than the installer takes ({MAX_EXTRA_FILES} files, {} MiB); unzip this mod into the mods folder by hand",
                MAX_EXTRA_BYTES >> 20
            ));
        }
        Ok(())
    }
}

/// Checks one folder of an extra (links and special files are left out, as every walk here does):
/// portable names, no two names that differ only in case (they would be one file on Windows), a
/// path that is not too long, and the totals. Walks the whole tree.
fn check_extra_dir(dir: &Path, rel: &str, tally: &mut Tally) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for e in std::fs::read_dir(dir)
        .map_err(|e| format!("{rel}: {e}"))?
        .flatten()
    {
        let Some(t) = kind(&e) else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let at = format!("{rel}/{name}");
        if !t.is_dir() && !t.is_file() {
            continue;
        }
        if !portable_name(&name) || at.chars().count() > MAX_EXTRA_PATH {
            return Err(format!("{at}: this name or path cannot be installed (not a valid Windows file name, or too long)"));
        }
        if !seen.insert(name.to_lowercase()) {
            return Err(format!(
                "{at}: another file or folder beside it has the same name in a different case"
            ));
        }
        if t.is_dir() {
            check_extra_dir(&e.path(), &at, tally)?;
        } else {
            tally.add(&at, e.metadata().map(|m| m.len()).unwrap_or(0))?;
        }
    }
    Ok(())
}

/// The folders and files a mod's manifest names in `"data"` (top-level names beside its `romfs`),
/// when it has that list: an author's own statement of what belongs to the mod.
fn declared_extras(home: &Path) -> Option<Vec<String>> {
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join("emblemweave.json")).ok()?).ok()?;
    Some(
        v.get("data")?
            .as_array()?
            .iter()
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect(),
    )
}

/// What of a mod's folder is installed besides its `romfs` and `exefs`: the other top-level files and
/// folders of the folder that directly holds them (never of a folder above it), such as a code mod's
/// own data folder, README, LICENSE, source. The game and the Mods page read only `romfs`, `exefs` and
/// the manifest, but a code mod that reads its own folder at run time (a library loading `<mod>/data/...`)
/// works only if the folder is still there.
///
/// Left out: hidden entries (`.git`...), `__MACOSX`, links and special files, a folder named like the
/// manifest, and `plugin.json` (the Mods page reads it at a mod's root to tell a runtime component
/// from a mod; a download cannot bring one). When the manifest has a `"data"` list only those entries
/// (and the manifest) are taken; with `ambiguous` (another choice of the download lies inside this
/// folder) and no list only the manifest. A problem in what is taken (a name Windows cannot have,
/// names that differ only in case, too long a path, more than the limits) fails the install with a
/// message naming the entry.
fn extra_entries(home: &Path, ambiguous: bool) -> Result<Vec<PathBuf>, String> {
    let declared = declared_extras(home);
    let listing = std::fs::read_dir(home)
        .map(|d| d.flatten().collect::<Vec<_>>())
        .unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    let mut tally = Tally::default();
    let mut out = Vec::new();
    for e in &listing {
        let Some(t) = kind(e) else { continue };
        let n = e.file_name().to_string_lossy().into_owned();
        let low = n.to_lowercase();
        let manifest = low == "emblemweave.json" && t.is_file();
        let skip = n.starts_with('.')
            || n == "__MACOSX"
            || low == "romfs"
            || low == "exefs"
            || low == "exefs_patches"
            || (low == "lib" && t.is_dir() && lib_has_code(&e.path()))
            || low == "plugin.json"
            || (low == "emblemweave.json" && !manifest)
            || !(t.is_dir() || t.is_file());
        if skip {
            continue;
        }
        let wanted = manifest
            || match &declared {
                Some(list) => list.iter().any(|d| d.eq_ignore_ascii_case(&n)),
                None => !ambiguous,
            };
        if !wanted {
            continue;
        }
        if !portable_name(&n) || n.chars().count() > MAX_EXTRA_PATH {
            return Err(format!(
                "{n}: this name cannot be installed (not a valid Windows file name)"
            ));
        }
        if !seen.insert(low) {
            return Err(format!(
                "{n}: another file or folder beside it has the same name in a different case"
            ));
        }
        if t.is_dir() {
            check_extra_dir(&e.path(), &n, &mut tally)?;
        } else {
            tally.add(&n, e.metadata().map(|m| m.len()).unwrap_or(0))?;
        }
        out.push(e.path());
    }
    out.sort();
    Ok(out)
}

/// The names the extras are installed under, for `Info::extras`: the manifest is the launcher's own.
fn extra_names(c: &Choice) -> Vec<String> {
    c.extras
        .iter()
        .filter_map(|e| e.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| !n.eq_ignore_ascii_case("emblemweave.json"))
        .collect()
}

/// A file below `dir` whose relative path matches `rel`, ignoring case: the
/// classification works on lower-case paths, and a Linux file system is not.
fn find_file_ci(dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.strip_prefix(dir).is_ok_and(|r| {
                r.to_string_lossy()
                    .replace('\\', "/")
                    .eq_ignore_ascii_case(rel)
            }) {
                return Some(p);
            }
        }
    }
    None
}

/// Whether an `exefs` file is copied with the mod: a native library with a mod
/// entry point, hook sites, a supported patch, or the mod's own settings. An
/// executable, a script or a library without an entry point is not.
fn installable_exefs_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if ext == "dll" || ext == "so" {
        return std::fs::read(path)
            .ok()
            .is_some_and(|b| crate::modclass::dll_has_entry(&b));
    }
    !crate::modclass::is_executable(ext)
}

fn copy_supported_exefs(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let (s, d) = (e.path(), to.join(e.file_name()));
        let Some(t) = kind(&e) else { continue };
        if t.is_dir() {
            copy_supported_exefs(&s, &d)?;
        } else if t.is_file() && installable_exefs_file(&s) {
            std::fs::copy(&s, &d).map_err(|e| format!("copying {}: {e}", s.display()))?;
        }
    }
    Ok(())
}

fn build_folder(c: &Choice, folder: &Path) -> Result<bool, String> {
    if let Some(e) = &c.extras_error {
        return Err(e.clone());
    }
    let mut exefs_sources: Vec<&Path> = Vec::new();
    if let Some(x) = c.exefs.as_deref() {
        exefs_sources.push(x);
    }
    exefs_sources.extend(c.extra_exefs.iter().map(PathBuf::as_path));
    if let Some(r) = &c.romfs {
        copy_tree(r, &folder.join("romfs"))?;
        // A bare RomFS folder may hold the mod's exefs sources too: they are not game data.
        for x in &exefs_sources {
            if x.parent() == Some(r.as_path()) {
                let _ = std::fs::remove_dir_all(
                    folder.join("romfs").join(x.file_name().unwrap_or_default()),
                );
            }
        }
    }
    let patches = exefs_sources.iter().any(|x| exefs_has_patches(x));
    let mut sites = false;
    for x in exefs_sources {
        // Only the parts the preview called supported are copied: a stray
        // executable or an unknown DLL stays in the package, not in the mod.
        copy_supported_exefs(x, &folder.join("exefs"))?;
        sites |= exefs_has(x, &["sites"]);
    }
    for e in &c.extras {
        let Some(name) = e.file_name() else { continue };
        let to = folder.join(name);
        // Looked at again here, without following links: the walk that chose it was earlier.
        match std::fs::symlink_metadata(e) {
            Ok(m) if m.is_dir() => copy_tree(e, &to)?,
            Ok(m) if m.is_file() => {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
                std::fs::copy(e, &to).map_err(|x| format!("copying {}: {x}", e.display()))?;
            }
            _ => {}
        }
    }
    // A DLL that imports the runtime DLL this build does not ship cannot load,
    // so its hook sites need no build and sites.rs leaves them out of it;
    // ExeFS patches still need one.
    Ok(patches || (sites && !uses_unshipped_runtime_dll(folder)))
}

/// Install the picked choices into `mods`. Variants that exclude each other
/// (`Prepared::exclusive`: platform builds, or variants sharing a file): one is switched on, the recommended one (`Prepared::recommended`,
/// the variant the dialog preselects) when it is picked, else the first
/// picked; it is installed first and named first in `Installed::mods`, and
/// any others are installed switched off.
/// Optional parts (variants whose files are all different) are all switched on.
/// Each is built in a `.partial-…` folder
/// (which the engine and `list` skip) and renamed into place, so a failed
/// install leaves nothing half copied; on an error every folder this call
/// made is removed again.
pub fn finish(p: &Prepared, picks: &[usize], mods: &Path) -> Result<Installed, String> {
    if p.unusable_exefs {
        return Ok(Installed {
            mods: Vec::new(),
            exefs_only: true,
            patch_only: false,
            needs_build: false,
            parts: false,
            replaced: None,
            merged: Vec::new(),
            new_beside: Vec::new(),
            dropped: Vec::new(),
            off_for: None,
            off_reason: None,
        });
    }
    std::fs::create_dir_all(mods).map_err(|e| e.to_string())?;
    let mut partials: Vec<PathBuf> = Vec::new();
    let mut placed: Vec<PathBuf> = Vec::new();
    let r = finish_into(p, picks, mods, &mut partials, &mut placed);
    if r.is_err() {
        for d in partials.iter().chain(&placed) {
            let _ = std::fs::remove_dir_all(d);
        }
    }
    r
}

fn finish_into(
    p: &Prepared,
    picks: &[usize],
    mods: &Path,
    partials: &mut Vec<PathBuf>,
    placed: &mut Vec<PathBuf>,
) -> Result<Installed, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = clean_name(&p.info.title);
    // Optional parts of one mod are all switched on; of variants that exclude each other only one,
    // built first: the recommended variant (the one the dialog preselects) when it was picked, else
    // the first picked.
    let parts = picks.len() > 1 && !p.exclusive(picks);
    let mut picks = picks.to_vec();
    if !parts {
        if let Some(at) = picks.iter().position(|&i| i == p.recommended()) {
            let rec = picks.remove(at);
            picks.insert(0, rec);
        }
    }
    let mut needs_build = false;
    let mut built = Vec::new();
    for &i in &picks {
        let c = p
            .choices
            .get(i)
            .ok_or("that choice is not in the download")?;
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let partial = mods.join(format!(".partial-{stamp}-{}-{n}", std::process::id()));
        partials.push(partial.clone());
        needs_build |= build_folder(c, &partial)?;
        built.push((c, partial));
    }
    // Only naming and the renames need the lock: two installs never pick one name.
    let _w = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    // A second copy of a mod that is on (Install again, the same link, another file of its family)
    // comes in switched off. Only mods there before this install count: the variants it places
    // below share its page and file, and never switch each other off.
    let dlls = built
        .first()
        .map(|(_, partial)| dll_names(&partial.join("exefs")))
        .unwrap_or_default();
    let off_for = already_on(mods, p.info.gamebanana_id, &p.info.file_name, &dlls);
    // A patch names the build it was made for. When this game is another
    // build, the copy is installed switched off: switching it on would only
    // make the build refuse the patch.
    let game = crate::engine::root()
        .and_then(|r| crate::patches::main_build_id(&crate::engine::lifted_main(&r)));
    let mut off_reason: Option<String> = None;
    let mut names = Vec::new();
    for (n, (c, partial)) in built.into_iter().enumerate() {
        let want = if c.label.is_empty() || p.choices.len() < 2 {
            base.clone()
        } else {
            clean_name(&format!("{base} - {}", c.label))
        };
        let name = free_name(mods, &want);
        let mismatch = match (c.report.build.as_deref(), game.as_deref()) {
            (Some(b), Some(g)) if !crate::retranslation::same_build(b, g) => {
                Some(format!("its patch is for game build {b}; this game is {g}"))
            }
            _ => None,
        };
        if off_reason.is_none() {
            off_reason = mismatch.clone();
        }
        let folder = mods.join(
            if (n == 0 || parts) && off_for.is_none() && mismatch.is_none() {
                name.clone()
            } else {
                format!("_{name}")
            },
        );
        let mut info = p.info.clone();
        info.title = name.clone();
        // A recognized translation keeps the variant it was installed as, so a
        // later rename of its folder or title does not lose it.
        info.variant = crate::retranslation::variant_to_record(c, &p.info)
            .map(|v| v.label().to_string())
            .unwrap_or_else(|| c.label.clone());
        info.installed = now();
        info.shipped = Some(shipped_settings(&partial));
        info.extras = extra_names(c);
        // The mod's own emblemweave.json came over with its other files: keys this launcher does not
        // know stay (as in an update), the ones it records are written.
        write_info(&partial, &info)?;
        rename_retry(&partial, &folder)
            .map_err(|e| format!("moving {} into place: {e}", folder.display()))?;
        partials.retain(|x| x != &partial);
        placed.push(folder);
        names.push(name);
    }
    Ok(Installed {
        mods: names,
        exefs_only: p.exefs_only,
        patch_only: p.patch_only,
        needs_build,
        parts,
        replaced: None,
        merged: Vec::new(),
        new_beside: Vec::new(),
        dropped: Vec::new(),
        off_for,
        off_reason,
    })
}

/// Files a mod keeps its settings in. An update carries them over from the
/// copy it replaces, so the user's choices survive. Code, game data and
/// manifests never count, whatever they are called.
fn is_settings(rel: &str) -> bool {
    let l = rel.to_lowercase();
    let name = l.rsplit('/').next().unwrap_or(&l);
    // A mod's description of itself, in whatever format: the new version's is the right one. A
    // `.new` / `.old` copy beside a settings file is not the one the mod reads.
    if name.ends_with(".new") || name.ends_with(".old") {
        return false;
    }
    if matches!(name, "emblemweave.json" | "mod.toml")
        || name.starts_with("plugin.")
        || name.starts_with("manifest.")
    {
        return false;
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if matches!(
        ext,
        "dll"
            | "sites"
            | "ips"
            | "ips32"
            | "pchtxt"
            | "nro"
            | "nso"
            | "exe"
            | "pdb"
            | "bin"
            | "zst"
            | "msbt"
            | "bfres"
            | "zip"
            | "md"
            | "lua"
            | "py"
            | "js"
            | "dat"
            | "pak"
            | "so"
            | "wasm"
            | "cpp"
            | "h"
    ) {
        return false;
    }
    let named = name.contains("settings") || name.contains("config") || name.contains("favorite");
    match ext {
        "ini" | "cfg" | "toml" | "conf" | "settings" => true,
        "json" | "txt" | "yaml" | "yml" | "tsv" | "csv" => named,
        // `native_appearance.settings.favorite-characters` and the like.
        _ => named && (ext.contains('-') || ext.len() > 5),
    }
}

/// A mod's settings files, for the Mods page's Settings button: the files an
/// update carries over, sorted, each followed by the new version's default
/// an update put beside it (`<file>.new`), if there is one. Never an `.old`
/// copy, a `.new` one of no settings file, or a manifest.
pub fn settings_of(folder: &Path) -> Vec<String> {
    let mut files = settings_files(folder);
    files.sort_by_key(|f| f.to_lowercase());
    files
        .into_iter()
        .flat_map(|f| {
            let new = format!("{f}.new");
            let beside = folder.join(&new).is_file().then_some(new);
            std::iter::once(f).chain(beside)
        })
        .collect()
}

/// The settings files a mod folder could carry over: settings-looking, and
/// not game data (`romfs/`) or source code (`src/`). Paths as written.
fn settings_files(folder: &Path) -> Vec<String> {
    let mut files = Vec::new();
    // Game data and source code are never walked: a RomFS tree can hold thousands of files.
    let Ok(entries) = std::fs::read_dir(folder) else {
        return files;
    };
    for e in entries.flatten() {
        let Some(t) = kind(&e) else { continue };
        let name = e.file_name().to_string_lossy().to_lowercase();
        if t.is_dir() && name != "romfs" && name != "src" {
            walk_rel_cased(&e.path(), folder, &mut files);
        } else if t.is_file() {
            files.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    let mut files: Vec<String> = files
        .into_iter()
        .filter(|rel| {
            let lower = rel.to_lowercase();
            !lower.starts_with("romfs/") && !lower.starts_with("src/") && is_settings(rel)
        })
        .collect();
    // `read_dir` order is filesystem-defined: NTFS and ext4 list the same
    // folder differently, and the update report and the settings list would
    // then name a mod's files in a different order on each platform.
    files.sort();
    files
}

fn sha256_file(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| sha256_bytes(&b))
}

fn sha256_bytes(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    ew_format::hex(Sha256::digest(b))
}

/// What a freshly built copy shipped of its settings files, for `Info::shipped`.
fn shipped_settings(folder: &Path) -> std::collections::BTreeMap<String, String> {
    settings_files(folder)
        .into_iter()
        .filter_map(|rel| Some((rel.to_lowercase(), sha256_file(&folder.join(&rel))?)))
        .collect()
}

/// Carry the old copy's settings into the new one. `shipped` is what the
/// old copy's download shipped (`Info::shipped`): a file is carried when the
/// download did not ship it (the mod wrote it at run time) or the user
/// changed it; an untouched default gives way to the new version's. With no
/// record (a copy installed before they were kept) every settings file is
/// carried. A carried file the new version ships with other contents is
/// never just copied over it, or its new options would be lost: an `.ini` is
/// merged (`merge_ini`), any other file stays the user's with the new
/// default beside it as `<name>.new`. A file the old download shipped, the
/// user changed and the new one no longer ships (renamed or dropped) is
/// carried too, but listed apart: the new version may not read it.
fn carry_settings(
    old: &Path,
    new: &Path,
    shipped: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<Carried, String> {
    let mut c = Carried::default();
    for rel in settings_files(old) {
        let mine = std::fs::read(old.join(&rel)).map_err(|e| format!("keeping {rel}: {e}"))?;
        let to = new.join(&rel);
        let theirs = std::fs::read(&to).ok();
        if theirs.as_ref() == Some(&mine) {
            continue;
        }
        let was = shipped.and_then(|s| s.get(&rel.to_lowercase()));
        if was.is_some_and(|h| sha256_bytes(&mine) == *h) {
            continue;
        }
        let write = |to: &Path, bytes: &[u8]| -> Result<(), String> {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(to, bytes).map_err(|e| format!("keeping {rel}: {e}"))
        };
        let Some(theirs) = theirs else {
            if was.is_some() {
                c.dropped.push(rel.clone());
            } else {
                c.kept += 1;
            }
            write(&to, &mine)?;
            continue;
        };
        c.kept += 1;
        let ini = rel.to_lowercase().ends_with(".ini");
        match ini.then(|| merge_ini(&mine, &theirs)).flatten() {
            Some((text, added)) => {
                write(&to, &text)?;
                if !added.is_empty() {
                    c.merged.push((rel.clone(), added));
                }
            }
            None => {
                write(&new.join(format!("{rel}.new")), &theirs)?;
                write(&to, &mine)?;
                c.new_beside.push(rel.clone());
            }
        }
    }
    Ok(c)
}

/// The old copy's files in the folders and files it was installed with (`Info::extras`) that the new
/// version does not ship, put into the new copy: what a code mod wrote there at run time (state, caches).
/// A file the new version ships replaces the old one; one only the old copy has stays, also when an
/// older version shipped it, as the installer does not record file by file what a version shipped.
/// Returns the names of the old extras, which the new copy records.
fn carry_extras(
    old: &Path,
    new: &Path,
    shipped: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<Vec<String>, String> {
    type Shipped<'a> = Option<&'a std::collections::BTreeMap<String, String>>;
    // A settings default the old download shipped and the user left alone, which the new one no
    // longer ships, is known to be stale (`carry_settings` drops it too).
    fn stale(file: &Path, old: &Path, shipped: Shipped) -> bool {
        let rel = file
            .strip_prefix(old)
            .map(|r| r.to_string_lossy().replace('\\', "/").to_lowercase())
            .unwrap_or_default();
        shipped
            .and_then(|s| s.get(&rel))
            .is_some_and(|h| sha256_file(file).as_ref() == Some(h))
    }
    // A file that cannot be kept fails the update: the old copy is still in place then.
    fn keep(from: &Path, to: &Path) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("keeping {}: {e}", from.display());
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
        std::fs::copy(from, to).map(|_| ()).map_err(failed)
    }
    // A name or path the launcher itself wrote into a manifest is a top-level file or folder of
    // the mod, never `..` or a path: an edited manifest must not read or write outside it.
    fn safe(n: &str) -> bool {
        portable_name(n)
    }
    // The entries of `dir`, by lower-case name, so a name that differs only in case uses the
    // spelling already there. Without that, Linux would get both `data` and `Data` where Windows
    // has one folder. Built once per directory: a mod may bring thousands of files.
    fn target_names(dir: &Path) -> Result<std::collections::HashMap<String, PathBuf>, String> {
        let mut out = std::collections::HashMap::new();
        let entries =
            std::fs::read_dir(dir).map_err(|e| format!("keeping {}: {e}", dir.display()))?;
        for e in entries {
            let e = e.map_err(|e| format!("keeping {}: {e}", dir.display()))?;
            out.insert(e.file_name().to_string_lossy().to_lowercase(), e.path());
        }
        Ok(out)
    }
    fn target(dir: &Path, name: &str) -> Result<PathBuf, String> {
        let exact = dir.join(name);
        if std::fs::symlink_metadata(&exact).is_ok() {
            return Ok(exact);
        }
        Ok(target_names(dir)?
            .get(&name.to_lowercase())
            .cloned()
            .unwrap_or(exact))
    }
    fn walk(from: &Path, to: &Path, old: &Path, shipped: Shipped) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("keeping {}: {e}", from.display());
        // An empty folder is part of the mod too: make it even when it holds no file.
        std::fs::create_dir_all(to).map_err(failed)?;
        let mut known = target_names(to)?;
        let entries = std::fs::read_dir(from).map_err(failed)?;
        for e in entries {
            let e = e.map_err(failed)?;
            let Some(t) = kind(&e) else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let d = known
                .get(&name.to_lowercase())
                .cloned()
                .unwrap_or_else(|| to.join(&name));
            if t.is_dir() {
                walk(&e.path(), &d, old, shipped)?;
            } else if t.is_file() {
                if d.is_dir() {
                    return Err(format!(
                        "keeping {}: the new copy has a folder where the old copy has a file",
                        e.path().display()
                    ));
                }
                if std::fs::symlink_metadata(&d).is_err() && !stale(&e.path(), old, shipped) {
                    keep(&e.path(), &d)?;
                }
            }
            known.insert(name.to_lowercase(), d);
        }
        Ok(())
    }
    let names = extras_of(old);
    for n in &names {
        if !safe(n) {
            return Err(format!("emblemweave.json lists {n:?}, which is not a file or folder name in the mod folder"));
        }
        let from = old.join(n);
        let to = target(new, n)?;
        match std::fs::symlink_metadata(&from) {
            Ok(m) if m.file_type().is_symlink() => {}
            Ok(m) if m.is_dir() => walk(&from, &to, old, shipped)?,
            Ok(m) if m.is_file() && std::fs::symlink_metadata(&to).is_ok() && to.is_dir() => {
                return Err(format!(
                    "keeping {}: the new copy has a folder where the old copy has a file",
                    from.display()
                ));
            }
            Ok(m)
                if m.is_file()
                    && std::fs::symlink_metadata(&to).is_err()
                    && !stale(&from, old, shipped) =>
            {
                keep(&from, &to)?
            }
            Ok(_) => {}
            // The user removed it, or the mod never installed it: nothing to keep.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("keeping {}: {e}", from.display())),
        }
    }
    Ok(names)
}

/// The new copy's emblemweave.json (the download's own) over the old copy's: keys an author or the
/// user put in the old one stay, those the download has come from the download (`needs`, `license`...).
/// The launcher's own fields are written over both by `write_info`.
fn merge_manifest(old: &Path, new: &Path) {
    let read = |d: &Path| {
        std::fs::read_to_string(d.join("emblemweave.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
    };
    let Some(mut merged) = read(old) else { return };
    merged.extend(read(new).unwrap_or_default());
    let _ = std::fs::write(
        new.join("emblemweave.json"),
        serde_json::to_string_pretty(&merged).unwrap_or_default(),
    );
}

/// What `carry_settings` carried over.
#[derive(Debug, Default)]
struct Carried {
    kept: usize,
    merged: Vec<(String, Vec<String>)>,
    new_beside: Vec<String>,
    dropped: Vec<String>,
}

/// One line of an `.ini`, as `merge_ini` reads it.
#[derive(Debug, PartialEq, Eq)]
enum IniLine {
    /// `[Name]`: the name as written (never empty).
    Section(String),
    /// `key = value`: the key as written.
    Key(String),
    /// `;` or `#`.
    Comment,
    Blank,
    /// Anything else, kept as it is.
    Other,
}

fn ini_line(line: &str) -> IniLine {
    let t = line.trim_start_matches('\u{feff}').trim();
    if t.is_empty() {
        IniLine::Blank
    } else if t.starts_with(';') || t.starts_with('#') {
        IniLine::Comment
    } else if let Some(name) = t
        .strip_prefix('[')
        .and_then(|r| r.find(']').map(|i| r[..i].trim()))
    {
        // `[]` names no section: a malformed line, kept as it is.
        if name.is_empty() {
            IniLine::Other
        } else {
            IniLine::Section(name.to_string())
        }
    } else if let Some((k, _)) = t.split_once('=').filter(|(k, _)| !k.trim().is_empty()) {
        IniLine::Key(k.trim().to_string())
    } else {
        IniLine::Other
    }
}

/// A section of the new version's `.ini`: its name as written ("" before the
/// first header), the comment lines above its header and the header, and the
/// lines after the header.
struct IniSection {
    name: String,
    head: Vec<String>,
    body: Vec<String>,
}

/// Merge the new version's `.ini` into the user's. The user's file stays as
/// it is (values, comments, order, keys they added or the new version
/// removed, each line's own line ending); every key only the new file has is
/// added with its default at the end of its section, with the comment lines
/// just above it in the new file, and every section only the new file has
/// goes at the end of the file with the comment lines just above its header.
/// Names match in any case (Unicode lower case), keys before the first
/// header form a section of their own, and `[]` is no header. Added lines
/// take the line ending most of the user's file uses; the user's byte order
/// mark stays at the start, the new file's is dropped. Returns the merged
/// file and what was added (`Section/key`, or `Section` for a section with
/// no keys), or `None` when either file is not UTF-8 text or ends a line
/// with a carriage return alone.
fn merge_ini(mine: &[u8], theirs: &[u8]) -> Option<(Vec<u8>, Vec<String>)> {
    let utf16 = |b: &[u8]| b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]);
    if utf16(mine) || utf16(theirs) {
        return None;
    }
    let original = mine;
    let (mine, theirs) = (
        std::str::from_utf8(mine).ok()?,
        std::str::from_utf8(theirs).ok()?,
    );
    let lone_cr = |t: &str| {
        t.match_indices('\r')
            .any(|(i, _)| !t[i + 1..].starts_with('\n'))
    };
    if lone_cr(mine) || lone_cr(theirs) {
        return None;
    }
    let bom = mine.starts_with('\u{feff}');
    let mine = mine.strip_prefix('\u{feff}').unwrap_or(mine);
    let theirs = theirs.strip_prefix('\u{feff}').unwrap_or(theirs);
    // The user's lines, each with its own line ending ("" for a last line without one).
    let lines: Vec<(&str, &str)> = mine
        .split_inclusive('\n')
        .map(|l| match l.strip_suffix("\r\n") {
            Some(t) => (t, "\r\n"),
            None => l.strip_suffix('\n').map_or((l, ""), |t| (t, "\n")),
        })
        .collect();
    let crlf = lines.iter().filter(|(_, e)| *e == "\r\n").count();
    let eol = if crlf * 2 > lines.iter().filter(|(_, e)| !e.is_empty()).count() {
        "\r\n"
    } else {
        "\n"
    };

    // The user's sections, by lower-case name: their keys, and the line new keys go after.
    let mut keys: std::collections::HashMap<String, std::collections::HashSet<String>> =
        Default::default();
    let mut after: std::collections::HashMap<String, usize> = Default::default();
    let mut comments: std::collections::HashSet<&str> = Default::default();
    let mut first_header = None;
    let mut current = String::new();
    keys.insert(String::new(), Default::default());
    for (i, (l, _)) in lines.iter().enumerate() {
        match ini_line(l) {
            IniLine::Section(name) => {
                first_header.get_or_insert(i);
                current = name.to_lowercase();
                keys.entry(current.clone()).or_default();
                after.insert(current.clone(), i);
            }
            IniLine::Key(k) => {
                keys.entry(current.clone())
                    .or_default()
                    .insert(k.to_lowercase());
                after.insert(current.clone(), i);
            }
            IniLine::Comment => {
                comments.insert(l.trim());
            }
            _ => {}
        }
    }
    // Keys before the first header with none in the user's file go above the comments over that header.
    let top = {
        let mut at = first_header.unwrap_or(lines.len());
        while at > 0 && ini_line(lines[at - 1].0) == IniLine::Comment {
            at -= 1;
        }
        at
    };

    // The new file, section by section; a name that comes back joins its first section.
    let mut sections: Vec<IniSection> = vec![IniSection {
        name: String::new(),
        head: Vec::new(),
        body: Vec::new(),
    }];
    for l in theirs.lines() {
        let l = l.to_string();
        match ini_line(&l) {
            IniLine::Section(name) => {
                let last = sections
                    .last_mut()
                    .expect("the section before the first header");
                let mut head = Vec::new();
                while last
                    .body
                    .last()
                    .is_some_and(|b| ini_line(b) == IniLine::Comment)
                {
                    head.insert(0, last.body.pop().expect("a comment line"));
                }
                head.push(l);
                sections.push(IniSection {
                    name,
                    head,
                    body: Vec::new(),
                });
            }
            _ => sections.last_mut().expect("a section").body.push(l),
        }
    }
    let mut merged: Vec<IniSection> = Vec::new();
    for s in sections {
        match merged
            .iter_mut()
            .find(|m| m.name.to_lowercase() == s.name.to_lowercase())
        {
            Some(m) => m.body.extend(s.body),
            None => merged.push(s),
        }
    }

    let mut added = Vec::new();
    // Lines to add before user line `i` (`lines.len()`: at the end of the file).
    let mut inserts: std::collections::BTreeMap<usize, Vec<String>> = Default::default();
    let mut tail: Vec<String> = Vec::new();
    let label = |section: &str, key: &str| {
        if section.is_empty() {
            key.to_string()
        } else {
            format!("{section}/{key}")
        }
    };
    for s in merged {
        let lower = s.name.to_lowercase();
        if let Some(have) = keys.get_mut(&lower) {
            for (j, l) in s.body.iter().enumerate() {
                if let IniLine::Key(k) = ini_line(l) {
                    if have.insert(k.to_lowercase()) {
                        added.push(label(&s.name, &k));
                        let at = after.get(&lower).map(|a| a + 1).unwrap_or(top);
                        let to = inserts.entry(at).or_default();
                        // The comment lines right above the key describe it: they come along,
                        // unless the user's file has them all already (they deleted only the key).
                        let mut from = j;
                        while from > 0 && ini_line(&s.body[from - 1]) == IniLine::Comment {
                            from -= 1;
                        }
                        if !s.body[from..j].iter().all(|c| comments.contains(c.trim())) {
                            to.extend(s.body[from..j].iter().cloned());
                        }
                        to.push(l.clone());
                    }
                }
            }
            continue;
        }
        // A section the user's file does not have: as the new file writes it, each key once.
        let mut seen = std::collections::HashSet::new();
        let mut body: Vec<String> = s
            .body
            .into_iter()
            .filter(|l| match ini_line(l) {
                IniLine::Key(k) => seen.insert(k.to_lowercase()),
                _ => true,
            })
            .collect();
        while body.last().is_some_and(|l| ini_line(l) == IniLine::Blank) {
            body.pop();
        }
        let named: Vec<String> = body
            .iter()
            .filter_map(|l| {
                if let IniLine::Key(k) = ini_line(l) {
                    Some(label(&s.name, &k))
                } else {
                    None
                }
            })
            .collect();
        if named.is_empty() {
            added.push(s.name.clone());
        }
        added.extend(named);
        let last = tail
            .last()
            .map(String::as_str)
            .or(lines.last().map(|l| l.0));
        if last.is_some_and(|l| ini_line(l) != IniLine::Blank) {
            tail.push(String::new());
        }
        tail.extend(s.head);
        tail.extend(body);
    }
    if added.is_empty() {
        return Some((original.to_vec(), added));
    }
    let mut out: Vec<(String, &str)> = Vec::with_capacity(lines.len() + tail.len() + added.len());
    for (i, (l, e)) in lines.iter().enumerate() {
        if let Some(v) = inserts.remove(&i) {
            out.extend(v.into_iter().map(|x| (x, eol)));
        }
        out.push((l.to_string(), e));
    }
    if let Some(v) = inserts.remove(&lines.len()) {
        out.extend(v.into_iter().map(|x| (x, eol)));
    }
    out.extend(tail.into_iter().map(|x| (x, eol)));
    // A last line without a line ending gets one once lines follow it; the file still ends as the user's did.
    let open_end = !mine.is_empty() && !mine.ends_with('\n');
    let mut text = String::from(if bom { "\u{feff}" } else { "" });
    let n = out.len();
    for (i, (l, e)) in out.into_iter().enumerate() {
        text.push_str(&l);
        if i + 1 < n || !open_end {
            text.push_str(if e.is_empty() { eol } else { e });
        }
    }
    Some((text.into_bytes(), added))
}

/// The game is running: its mods' libraries are locked and their files in use.
/// Tests never ask the real process list.
fn game_running() -> bool {
    !cfg!(test) && crate::platform::game_running()
}

/// A rename, tried a few times: on Windows an indexer or a virus scanner can
/// hold a just-written folder for a moment.
///
/// A rename cannot cross a filesystem boundary at all (`EXDEV`): the mods folder
/// may sit on another drive from the launcher's data folder, and a test's
/// `/tmp` staging is a RAM disk. Then the folder is copied, the copy is renamed
/// into place under the destination's own filesystem, and the source is removed
/// last, so the destination still appears in one step and never half written.
fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..4 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
                return move_across(from, to)
            }
            Err(e) => last = Some(e),
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err(last.expect("tried at least once"))
}

/// A move onto another filesystem, where a rename is refused: copy beside the
/// destination under a temporary name, rename that into place (one step on the
/// destination's filesystem), then remove the source.
fn move_across(from: &Path, to: &Path) -> std::io::Result<()> {
    let parent = to
        .parent()
        .ok_or_else(|| std::io::Error::other(format!("{} has no folder", to.display())))?;
    std::fs::create_dir_all(parent)?;
    let name = to
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mod".into());
    let staging = parent.join(format!(".{name}.moving"));
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_file(&staging);
    copy_tree(from, &staging).map_err(std::io::Error::other)?;
    if let Err(e) = std::fs::rename(&staging, to) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    if from.is_dir() {
        std::fs::remove_dir_all(from)?;
    } else {
        std::fs::remove_file(from)?;
    }
    Ok(())
}

fn walk_rel_cased(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let Some(t) = kind(&e) else { continue };
        if t.is_dir() {
            walk_rel_cased(&p, base, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// Replace an installed mod with choice `pick` of a newer download. The
/// folder keeps its name (and so its place in the load order and whether it
/// is on), the mod's settings files are carried over, and the old copy is
/// moved to `mods-removed` rather than deleted.
pub fn finish_update(p: &Prepared, pick: usize, old: &Mod) -> Result<Installed, String> {
    let bin = removed_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    finish_update_into(p, pick, old, &bin)
}

fn finish_update_into(
    p: &Prepared,
    pick: usize,
    old: &Mod,
    bin: &Path,
) -> Result<Installed, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if p.unusable_exefs {
        return Err("the new download has nothing this engine can use".into());
    }
    let c = p
        .choices
        .get(pick)
        .ok_or("that choice is not in the download")?;
    let mods = old.path.parent().ok_or("no parent folder")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Built in the mods folder beside the copy it replaces, so the final rename stays in one folder;
    // the engine and `list` skip dot folders.
    let fresh = mods.join(format!(
        ".partial-update-{stamp}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&fresh);
    let mut keep = false;
    let r = place_update(p, c, old, bin, &fresh, &mut keep);
    if r.is_err() && !keep {
        let _ = std::fs::remove_dir_all(&fresh);
    }
    r
}

/// Where the installed copy is now: it may have been switched on or off since the update started.
fn current_path(old: &Mod) -> Result<PathBuf, String> {
    [
        old.name.clone(),
        format!("_{}", old.name),
        format!("-{}", old.name),
    ]
    .iter()
    .map(|n| old.path.with_file_name(n))
    .find(|p| p.is_dir())
    .ok_or_else(|| format!("{} is no longer in the mods folder", old.name))
}

/// The installed copy is still at `was`, where its settings and
/// emblemweave.json were read from: switched on or off in the meantime, the
/// new copy would carry what it read from a folder that has moved.
fn still_at(old: &Mod, was: &Path) -> Result<PathBuf, String> {
    let now = current_path(old)?;
    if now != was {
        return Err(format!(
            "{} was switched on or off during the update; try again",
            old.name
        ));
    }
    Ok(now)
}

#[cfg(test)]
thread_local! {
    /// Run by `place_update` just before it takes WRITING, so a test can change the mods folder there.
    static BEFORE_LOCK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}

fn place_update(
    p: &Prepared,
    c: &Choice,
    old: &Mod,
    bin: &Path,
    fresh: &Path,
    keep: &mut bool,
) -> Result<Installed, String> {
    let needs_build = build_folder(c, fresh)?;
    // Recorded before the old settings come over: what this download itself ships.
    let shipped = shipped_settings(fresh);
    let path = current_path(old)?;
    let carried = carry_settings(&path, fresh, old.info.shipped.as_ref())?;
    // What the mod made at run time inside the folders it was installed with stays.
    let kept_extras = carry_extras(&path, fresh, old.info.shipped.as_ref())?;
    merge_manifest(&path, fresh);
    let mut info = p.info.clone();
    info.extras = extra_names(c);
    for n in kept_extras {
        if fresh.join(&n).exists() && !info.extras.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
            info.extras.push(n);
        }
    }
    // The installed name stays: profiles and the load order refer to it.
    info.title = old.info.title.clone();
    info.variant = crate::retranslation::variant_to_record(c, &p.info)
        .map(|v| v.label().to_string())
        .unwrap_or_else(|| c.label.clone());
    info.installed = now();
    info.skip_update = 0;
    info.no_updates = false;
    info.shipped = Some(shipped);
    write_info(fresh, &info)?;
    // The game may have started while the download ran: its DLLs would be locked half way through the move.
    if game_running() {
        return Err("Close the game to update".into());
    }
    let hint = |e: &std::io::Error| {
        if in_use(e) || game_running() {
            ". If the game is running, close it first: the running game keeps its library loaded"
        } else {
            ""
        }
    };
    #[cfg(test)]
    if let Some(f) = BEFORE_LOCK.with(|h| h.borrow_mut().take()) {
        f();
    }
    // Only finding the folder and the renames need the lock: two jobs never move one folder at once.
    let _w = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    // It may have started while this job waited for the lock, too.
    if game_running() {
        return Err("Close the game to update".into());
    }
    let path = still_at(old, &path)?;
    let label = if old.info.version.is_empty() {
        format!("{} (before update)", old.name)
    } else {
        format!(
            "{} {} (before update)",
            old.name,
            clean_name(&old.info.version)
        )
    };
    let backup = move_aside_io(&path, bin, &label)
        .map_err(|e| format!("moving {}: {e}{}", path.display(), hint(&e)))?;
    if let Err(e) = rename_retry(fresh, &path) {
        // Put the old copy back so the mod is not lost.
        return Err(match rename_retry(&backup, &path) {
            Ok(()) => format!(
                "could not put the new copy in place ({e}); the old copy is back{}",
                hint(&e)
            ),
            Err(_) => {
                // Neither copy is in place: keep both where the user can find them, not in a hidden folder.
                let label = if p.info.version.is_empty() {
                    format!("{} (new, not installed)", old.name)
                } else {
                    format!(
                        "{} {} (new, not installed)",
                        old.name,
                        clean_name(&p.info.version)
                    )
                };
                let new = match move_aside_io(fresh, bin, &label) {
                    Ok(to) => to,
                    Err(_) => {
                        *keep = true;
                        fresh.to_path_buf()
                    }
                };
                format!("could not put the new copy in place ({e}); the new copy is in {} and the old copy is in {}{}", new.display(), backup.display(), hint(&e))
            }
        });
    }
    Ok(Installed {
        mods: vec![old.info.title.clone()],
        exefs_only: p.exefs_only,
        patch_only: p.patch_only,
        needs_build,
        parts: false,
        replaced: Some((backup, carried.kept)),
        merged: carried.merged,
        new_beside: carried.new_beside,
        dropped: carried.dropped,
        off_for: None,
        off_reason: None,
    })
}

/// The installed copy a re-import replaces: the same name, ignoring case and
/// the `_` of a switched-off copy.
pub fn existing_match(p: &Prepared, installed: &[Mod]) -> Option<Mod> {
    existing_by_name(&p.info.title, installed)
}

/// The installed copy a mod installed under `name` replaces, ignoring case and
/// the `_` of a switched-off copy. The review reads the name the user typed,
/// not the one the package came with.
pub fn existing_by_name(name: &str, installed: &[Mod]) -> Option<Mod> {
    let want = clean_name(name).to_lowercase();
    if want.is_empty() {
        return None;
    }
    installed
        .iter()
        .find(|m| m.name.to_lowercase() == want)
        .cloned()
}

/// The files a choice would share with the mods that are on: the mod's name
/// and how many of its game files the choice replaces.
pub fn shared_with(c: &Choice, installed: &[Mod]) -> Vec<(String, usize)> {
    use std::collections::HashSet;
    let mine: HashSet<&String> = c.paths.iter().filter(|p| p.starts_with("romfs/")).collect();
    let mut out = Vec::new();
    for m in installed.iter().filter(|m| m.enabled) {
        let Some(root) = romfs_root(m) else { continue };
        let mut files = Vec::new();
        walk_rel(&root, &root, &mut files);
        let n = files
            .iter()
            .filter(|f| mine.contains(&format!("romfs/{f}")))
            .count();
        if n > 0 {
            out.push((m.name.clone(), n));
        }
    }
    out
}

/// Install the mod in `staged` (an unpacked archive or a folder) into `mods`.
/// Every `romfs` folder found becomes a mod; when there are several (an
/// archive offering variants), they are installed as `finish` installs them:
/// platform builds with only the recommended one switched on, optional parts
/// all switched on.
/// A code mod's `exefs` (a native library or hook sites) next to a `romfs` goes with it;
/// a code mod without a `romfs` is a mod of its own. The Mods page asks
/// which variant to install instead (`prepare` + `finish`).
#[cfg(test)]
pub fn install_from(staged: &Path, mods: &Path, info: &Info) -> Result<Installed, String> {
    let p = prepare_dir(staged, None, info.clone())?;
    let all: Vec<usize> = (0..p.choices.len()).collect();
    finish(&p, &all, mods)
}

/// Layout adaptations package detection applied for one choice, in stable
/// order, for the compatibility explanation.
fn detected_layout_adaptations(
    romfs: Option<&Path>,
    exefs: Option<&Path>,
    extra_exefs: &[PathBuf],
) -> Vec<String> {
    let mut out = Vec::new();
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    if let Some(romfs) = romfs {
        match name(romfs).as_str() {
            "romfs" => {}
            "g0-data" => out.push("g0-data/ is installed as romfs/".to_string()),
            _ => out.push("a bare RomFS folder is installed as romfs/".to_string()),
        }
    }
    for path in exefs
        .into_iter()
        .chain(extra_exefs.iter().map(PathBuf::as_path))
    {
        match name(path).as_str() {
            "exefs_patches" => out.push("exefs_patches/ is installed as exefs/".to_string()),
            "lib" => out.push("lib/*.so is installed as exefs/".to_string()),
            _ => {}
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Platforms of the native code libraries package detection accepted. A
/// library the report lists as unsupported (no entry point) is not counted,
/// so hook sites beside it do not inherit a foreign platform.
fn detected_code_platforms(paths: &[String], report: &crate::modclass::Report) -> Vec<String> {
    if !report.has(crate::modclass::Part::Code) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for path in paths {
        let low = path.to_ascii_lowercase();
        let platform = if low.starts_with("exefs/") && low.ends_with(".dll") {
            "windows"
        } else if (low.starts_with("exefs/") || low.starts_with("lib/")) && low.ends_with(".so") {
            "linux"
        } else {
            continue;
        };
        let prefix = format!("{low}:");
        let rejected = report
            .unsupported
            .iter()
            .any(|u| u.to_ascii_lowercase().starts_with(&prefix));
        if !rejected {
            out.push(platform.to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The folder that holds a choice's manifest: its `emblemweave.json` when the
/// package has one, else the folder above its `romfs`/`exefs`/`lib` source
/// (or a bare RomFS folder). Falls back to the package root.
fn choice_manifest_home(c: &Choice, package_root: &Path) -> PathBuf {
    for extra in &c.extras {
        if extra
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("emblemweave.json"))
        {
            if let Some(parent) = extra.parent() {
                return parent.to_path_buf();
            }
        }
    }
    for path in c
        .romfs
        .iter()
        .chain(c.exefs.iter())
        .chain(c.extra_exefs.iter())
    {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(
            name.as_str(),
            "romfs" | "g0-data" | "exefs" | "exefs_patches" | "lib"
        ) {
            if let Some(parent) = path.parent() {
                return parent.to_path_buf();
            }
        }
    }
    for path in &c.romfs {
        if path != package_root && path.starts_with(package_root) {
            return path.clone();
        }
    }
    package_root.to_path_buf()
}

fn prepare_dir(dir: &Path, stage: Option<PathBuf>, info: Info) -> Result<Prepared, String> {
    let (choices, unusable_exefs, patch_only, exefs_only) = analyze(dir)?;
    let clashes = find_clashes(&choices);
    let mut host = crate::modmanifest::Host::current();
    host.game_build = crate::engine::root()
        .and_then(|root| crate::patches::main_build_id(&crate::engine::lifted_main(&root)));
    if let Some(mods_dir) = crate::mods::dir() {
        host.active_mods = Some(crate::modmanifest::active_mod_identities(&mods_dir));
    }
    let mut manifests = Vec::with_capacity(choices.len());
    let mut compatibility = Vec::with_capacity(choices.len());
    for choice in &choices {
        let home = choice_manifest_home(choice, dir);
        let choice_manifest = if info.title.trim().is_empty() {
            crate::modmanifest::read(&home)
        } else {
            crate::modmanifest::read_named(&home, &info.title)
        };
        compatibility.push(
            if choice.layout_adaptations.is_empty() && choice.code_platforms.is_empty() {
                crate::modmanifest::classify(&choice_manifest, &choice.report, &host)
            } else {
                crate::modmanifest::classify_with_layout(
                    &choice_manifest,
                    &choice.report,
                    &host,
                    &choice.layout_adaptations,
                    &choice.code_platforms,
                )
            },
        );
        manifests.push(choice_manifest);
    }
    Ok(Prepared {
        stage,
        info,
        choices,
        unusable_exefs,
        patch_only,
        exefs_only,
        clashes,
        manifests,
        compatibility,
    })
}

fn staging() -> Result<PathBuf, String> {
    let run = crate::engine::run_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    staging_under(&run)
}

/// A staging folder under the given run folder, or under the launcher's own when
/// the caller did not name one.
fn staged_here(root: Option<&Path>) -> Result<PathBuf, String> {
    match root {
        Some(run) => staging_under(run),
        None => staging(),
    }
}

/// The staging folder inside a given run folder.
///
/// `prepare` is the one caller that can name the folder itself, so a test that
/// checks where an archive stages does not have to change the process-wide data
/// folder that every other test in the binary shares.
fn staging_under(run: &std::path::Path) -> Result<PathBuf, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = run.join("mods-incoming");
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // Unique per download, even for several started in the same instant
    // (Update all) or by two copies of the launcher.
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = base.join(format!("{stamp}-{}-{n}", std::process::id()));
        match std::fs::create_dir(&d) {
            Ok(()) => return Ok(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Mark an unpacked download as still wanted, so `clean_incoming` in another
/// copy of the launcher leaves it alone while its question waits.
pub fn keep_stage(p: &Prepared) {
    if let Some(s) = &p.stage {
        let _ = std::fs::write(s.join("waiting"), now().to_string());
    }
}

/// Remove unpacked downloads left in `mods-incoming` by a launcher that was
/// closed while it waited for a choice, and `.partial-…` installs left in
/// the mods folder by one that was closed mid-copy. Only folders older than
/// an hour go, so a download in progress in another copy of the launcher is
/// left alone; a `.partial-…` install or update is kept for a day. A folder whose
/// name carries the id of a launcher still running (another copy, whose
/// question may wait for days) is never removed; when the process list
/// cannot be read, no folder carrying another launcher's id is. It walks
/// folders and reads the process list: call it off the UI thread.
pub fn clean_incoming() {
    let Some(run) = crate::engine::run_dir() else {
        return;
    };
    let own = std::process::id();
    let live = crate::cheats::process::pids().map(|mut l| {
        l.push(own);
        l
    });
    clean_in(&run, std::time::SystemTime::now(), live.as_deref(), own);
}

/// The launcher process that made a stage or `.partial-…` folder: its names
/// are `<stamp>-<pid>-<n>` (`.partial-update-…` for an update).
fn stage_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(".partial-").unwrap_or(name);
    let rest = rest.strip_prefix("update-").unwrap_or(rest);
    rest.split('-').nth(1)?.parse().ok()
}

/// `live` is the running processes, `None` when they are unknown: then
/// every folder made by another launcher (`own` is this one) is kept, and
/// only folders without an id, or with this launcher's, follow the age rule.
fn clean_in(run: &Path, now: std::time::SystemTime, live: Option<&[u32]>, own: u32) {
    let alive = |e: &std::fs::DirEntry| {
        stage_pid(&e.file_name().to_string_lossy()).is_some_and(|pid| match live {
            Some(live) => live.contains(&pid),
            None => pid != own,
        })
    };
    let hour_ago = now - std::time::Duration::from_secs(3600);
    let day_ago = now - std::time::Duration::from_secs(24 * 3600);
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if let Ok(entries) = std::fs::read_dir(run.join("mods-incoming")) {
        for e in entries.flatten() {
            let p = e.path();
            if !kind(&e).is_some_and(|t| t.is_dir()) || alive(&e) {
                continue;
            }
            let newest = [modified(&p), modified(&p.join("waiting"))]
                .into_iter()
                .flatten()
                .max();
            if newest.is_some_and(|t| t < hour_ago) {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(run.join("mods")) {
        for e in entries.flatten() {
            let p = e.path();
            let partial = e.file_name().to_string_lossy().starts_with(".partial-");
            if partial
                && kind(&e).is_some_and(|t| t.is_dir())
                && !alive(&e)
                && modified(&p).is_some_and(|t| t < day_ago)
            {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
}

/// The one folder an unpacked archive holds, when it holds nothing else: the
/// name the mod is known by.
fn single_top_folder(staged: &Path) -> Option<String> {
    let entries: Vec<_> = std::fs::read_dir(staged).ok()?.flatten().collect();
    let dirs: Vec<_> = entries.iter().filter(|e| e.path().is_dir()).collect();
    if entries.len() == 1 && dirs.len() == 1 {
        return dirs[0].file_name().to_str().map(|s| s.to_string());
    }
    None
}

/// Unpack an archive (.zip, .7z, .rar) or look at a folder, ready for `finish`.
pub fn prepare(source: &Path, info: Info) -> Result<Prepared, String> {
    prepare_in(None, source, info)
}

/// `prepare` with the launcher's data folder given, so a test can check where a
/// package stages without changing the folder every other test shares.
pub(crate) fn prepare_under(root: &Path, source: &Path, info: Info) -> Result<Prepared, String> {
    prepare_in(Some(root), source, info)
}

fn prepare_in(root: Option<&Path>, source: &Path, mut info: Info) -> Result<Prepared, String> {
    // Whether the name is this file's, which a package's own top folder names better.
    let defaulted = info.title.is_empty();
    if info.title.is_empty() {
        info.title = source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mod".into());
    }
    if source.is_dir() {
        return prepare_dir(source, None, info);
    }
    let ext = source
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if crate::modclass::PATCH_EXTENSIONS.contains(&ext.as_str()) {
        // A patch picked or dropped on its own is a package with one part:
        // the same `exefs` layout every patch mod uses.
        let stage = staged_here(root)?;
        let unpacked = stage.join("unpacked");
        let exefs = unpacked.join("exefs");
        let name = source
            .file_name()
            .map(|n| n.to_owned())
            .unwrap_or_else(|| "patch".into());
        let r = std::fs::create_dir_all(&exefs)
            .map_err(|e| e.to_string())
            .and_then(|_| {
                std::fs::copy(source, exefs.join(&name))
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .and_then(|_| prepare_dir(&unpacked, Some(stage.clone()), info));
        if r.is_err() {
            let _ = std::fs::remove_dir_all(&stage);
        }
        return r;
    }
    if !source.is_file() {
        return Err(format!("{} is not a file or a folder", source.display()));
    }
    let stage = staged_here(root)?;
    let unpacked = stage.join("unpacked");
    let r = check_archive(source)
        .and_then(|_| unpack(source, &unpacked))
        .and_then(|_| {
            // A download's file name is not the mod's name: an archive with one
            // top folder (`FEFW-UNBURGER-No-Honorifics/`) is named by it.
            if defaulted {
                if let Some(name) = single_top_folder(&unpacked) {
                    info.title = name;
                }
            }
            prepare_dir(&unpacked, Some(stage.clone()), info)
        });
    if r.is_err() {
        let _ = std::fs::remove_dir_all(&stage);
    }
    r
}

// ---------------------------------------------------------------- GameBanana

/// Fire Emblem: Fortune's Weave on GameBanana.
pub const GAMEBANANA_GAME: u64 = 26274;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GbMod {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub author: String,
    /// The author's GameBanana profile, when the page names one.
    #[serde(default)]
    pub author_url: String,
    pub version: String,
    /// A short, readable summary built from the page text (HTML removed).
    #[serde(default)]
    pub description: String,
    /// The first preview image, at GameBanana's 530-pixel size.
    #[serde(default)]
    pub thumbnail: String,
    /// Every preview image URL the page offers, in page order.
    #[serde(default)]
    pub images: Vec<String>,
    pub likes: u64,
    pub url: String,
    /// The last modification timestamp GameBanana reports for the submission.
    /// `None` when the field is absent, zero, or not a readable timestamp.
    #[serde(default)]
    pub updated_at: Option<u64>,
    /// When the submission was first uploaded (Unix seconds), when readable.
    #[serde(default)]
    pub submitted_at: Option<u64>,
    /// GameBanana's root category name, when the listing carries one.
    #[serde(default)]
    pub category: String,
    /// GameBanana's subcategory name, when the listing carries one.
    #[serde(default)]
    pub subcategory: String,
    /// Whether GameBanana marks the submission as featured.
    #[serde(default)]
    pub featured: bool,
}

/// The GameBanana submission models this browser can show. Only the models
/// the configured game actually lists are offered by the UI.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum GbType {
    #[default]
    Mod,
    Tool,
    Sound,
}

impl GbType {
    pub fn model(self) -> &'static str {
        match self {
            GbType::Mod => "Mod",
            GbType::Tool => "Tool",
            GbType::Sound => "Sound",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GbType::Mod => "Mods",
            GbType::Tool => "Tools",
            GbType::Sound => "Sounds",
        }
    }

    pub fn from_model(model: &str) -> Option<Self> {
        match model {
            "Mod" => Some(GbType::Mod),
            "Tool" => Some(GbType::Tool),
            "Sound" => Some(GbType::Sound),
            _ => None,
        }
    }
}

/// Which submission types the game lists, with the counts GameBanana's game
/// profile reports. Built from the profile response, never a fixed list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GbTypeInfo {
    pub kind: GbType,
    pub item_count: u64,
}

/// One root category from the game's GameBanana profile.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GbCategory {
    pub id: u64,
    pub name: String,
    pub item_count: u64,
    pub subcategory_count: u64,
}

/// One subcategory below a root category.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GbSubcategory {
    pub id: u64,
    pub name: String,
    pub item_count: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CachedSubcategories {
    #[serde(default)]
    pub fetched: u64,
    #[serde(default)]
    pub items: Vec<GbSubcategory>,
}

/// Category, type and subcategory metadata for the configured game, cached on
/// disk. Subcategories are stored by root category id and fetched lazily.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GbMeta {
    #[serde(default)]
    pub game: u64,
    #[serde(default)]
    pub fetched: u64,
    #[serde(default)]
    pub categories: Vec<GbCategory>,
    #[serde(default)]
    pub types: Vec<GbTypeInfo>,
    #[serde(default)]
    pub subcategories: std::collections::BTreeMap<u64, CachedSubcategories>,
}

impl GbMeta {
    pub fn is_fresh(&self) -> bool {
        now().saturating_sub(self.fetched) < GB_META_TTL
    }
}

/// Sort aliases confirmed against GameBanana's `/apiv11/Mod/ListFilterConfig`
/// and the `/apiv11/{model}/Index` endpoints. The API has no ascending
/// "least recently updated" alias, so that option is not offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GbSort {
    #[default]
    Newest,
    RecentlyUpdated,
    Oldest,
    MostDownloaded,
    MostLiked,
    MostViewed,
    Alphabetical,
    ReverseAlphabetical,
}

impl GbSort {
    pub const ALL: [GbSort; 8] = [
        GbSort::Newest,
        GbSort::RecentlyUpdated,
        GbSort::Oldest,
        GbSort::MostDownloaded,
        GbSort::MostLiked,
        GbSort::MostViewed,
        GbSort::Alphabetical,
        GbSort::ReverseAlphabetical,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GbSort::Newest => "Newest (uploaded)",
            GbSort::RecentlyUpdated => "Recently updated",
            GbSort::Oldest => "Oldest (uploaded)",
            GbSort::MostDownloaded => "Most downloaded",
            GbSort::MostLiked => "Most liked",
            GbSort::MostViewed => "Most viewed",
            GbSort::Alphabetical => "A-Z",
            GbSort::ReverseAlphabetical => "Z-A",
        }
    }

    pub fn alias(self) -> &'static str {
        match self {
            GbSort::Newest => "Generic_Newest",
            GbSort::RecentlyUpdated => "Generic_LatestModified",
            GbSort::Oldest => "Generic_Oldest",
            GbSort::MostDownloaded => "Generic_MostDownloaded",
            GbSort::MostLiked => "Generic_MostLiked",
            GbSort::MostViewed => "Generic_MostViewed",
            GbSort::Alphabetical => "Generic_Alphabetically",
            GbSort::ReverseAlphabetical => "Generic_ReverseAlphabetically",
        }
    }
}

/// Preset last-updated windows. GameBanana's list endpoints do not accept a
/// server-side date filter, so a selected window filters the scanned result
/// pages locally using each record's last-modified timestamp.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GbUpdatedWithin {
    #[default]
    Any,
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

impl GbUpdatedWithin {
    pub const ALL: [GbUpdatedWithin; 6] = [
        GbUpdatedWithin::Any,
        GbUpdatedWithin::Day,
        GbUpdatedWithin::Week,
        GbUpdatedWithin::Month,
        GbUpdatedWithin::Quarter,
        GbUpdatedWithin::Year,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GbUpdatedWithin::Any => "Any date",
            GbUpdatedWithin::Day => "Updated in 24 hours",
            GbUpdatedWithin::Week => "Updated in 7 days",
            GbUpdatedWithin::Month => "Updated in 30 days",
            GbUpdatedWithin::Quarter => "Updated in 90 days",
            GbUpdatedWithin::Year => "Updated in the last year",
        }
    }

    pub fn seconds(self) -> Option<u64> {
        match self {
            GbUpdatedWithin::Any => None,
            GbUpdatedWithin::Day => Some(86_400),
            GbUpdatedWithin::Week => Some(604_800),
            GbUpdatedWithin::Month => Some(2_592_000),
            GbUpdatedWithin::Quarter => Some(7_776_000),
            GbUpdatedWithin::Year => Some(31_536_000),
        }
    }
}

/// One GameBanana listing query. Filters that the API accepts server-side are
/// sent in the request; search and last-updated windows scan pages locally
/// with a bounded, clearly reported scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GbQuery {
    pub kind: GbType,
    pub page: u32,
    pub category: Option<u64>,
    pub subcategory: Option<u64>,
    pub search: String,
    pub sort: GbSort,
    pub updated: GbUpdatedWithin,
    pub featured: bool,
}

impl Default for GbQuery {
    fn default() -> Self {
        Self {
            kind: GbType::Mod,
            page: 1,
            category: None,
            subcategory: None,
            search: String::new(),
            sort: GbSort::Newest,
            updated: GbUpdatedWithin::Any,
            featured: false,
        }
    }
}

/// One page of GameBanana results, with what is known about the count.
/// `total` is `None` when a bounded local scan could not reach the end of the
/// server result set, so a partial count is never reported as complete.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GbPage {
    pub mods: Vec<GbMod>,
    pub total: Option<usize>,
    pub has_more: bool,
    pub page: u32,
    /// GameBanana's own record count for the server query, when returned.
    pub server_total: Option<usize>,
    /// Set when a local scan stopped at its page cap before reading all matches.
    pub notice: Option<String>,
    /// For a locally filtered scan, all matches read (up to the scan cap), so
    /// the UI can page through them without repeating the same requests.
    pub all_matches: Option<Vec<GbMod>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GbFile {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub url: String,
    pub description: String,
    /// The version the author gave this file, often empty.
    pub version: String,
    /// When it was uploaded (Unix seconds).
    pub date: u64,
    /// The author marked it as an old version.
    pub archived: bool,
    /// The MD5 GameBanana publishes for this file, when it publishes one.
    pub md5: String,
}

impl GbFile {
    /// The mod's source code, offered beside the mod ("SOURCE CODE ONLY"; not required
    /// to play): nothing to install.
    pub fn source_only(&self) -> bool {
        let name = self.name.to_lowercase();
        let desc = self.description.to_lowercase();
        let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&name);
        let src_word = desc
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "src" || w == "sources");
        let desc_says = (desc.contains("source code") || desc.contains("source only") || src_word)
            && (desc.contains("only")
                || desc.contains("not required")
                || desc.contains("not needed"));
        desc_says
            || [
                "source-only",
                "source_only",
                "sourceonly",
                "source-code",
                "source_code",
                "sourcecode",
            ]
            .iter()
            .any(|w| name.contains(w))
            || ["-src", "_src", "-source", "_source"]
                .iter()
                .any(|w| stem.ends_with(w))
    }

    /// A current download of the mod itself: not an old version, not source code.
    pub fn playable(&self) -> bool {
        !self.archived && !self.source_only()
    }

    /// How well it fits this PC build (see `fit`), from its name and description.
    pub fn fit(&self) -> i32 {
        fit(&format!("{} {}", self.name, self.description))
    }
}

/// The part of a file name that stays the same from one upload to the next:
/// `pleasenomoreclicking-v200-main-mod.zip` and `…-v210-…` are both
/// `pleasenomoreclicking`. Pages that hold two mods keep them apart this way.
pub fn family(file_name: &str) -> String {
    let l = file_name.to_lowercase();
    let mut stem = l.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or(l);
    // GameBanana adds `_<5 hex>` to a name it has seen before (`quicksave-100_6e177`).
    if let Some((head, tail)) = stem.rsplit_once('_') {
        if tail.len() == 5
            && tail.chars().all(|c| c.is_ascii_hexdigit())
            && tail.chars().any(|c| c.is_ascii_digit())
            && !head.is_empty()
        {
            stem = head.to_string();
        }
    }
    let mut out = String::new();
    let chars: Vec<char> = stem.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_digit() {
            break;
        }
        // `v` right before a version number belongs to the version.
        if c == 'v'
            && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())
            && (i == 0 || !chars[i - 1].is_alphanumeric())
        {
            break;
        }
        out.push(c);
    }
    out.trim_matches(|c: char| !c.is_alphanumeric()).to_string()
}

/// The file to install from a mod's files: the current downloads only,
/// preferring the same file family as `like` (the file installed before),
/// then the best fit for this PC build, then the newest.
pub fn pick(files: &[GbFile], like: &str) -> Option<usize> {
    let fam = if like.is_empty() {
        String::new()
    } else {
        family(like)
    };
    let same = |f: &GbFile| !fam.is_empty() && family(&f.name) == fam;
    let family_left = files.iter().any(|f| f.playable() && same(f));
    files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.playable() && (!family_left || same(f)))
        .max_by_key(|(_, f)| (f.fit().signum(), f.date))
        .map(|(i, _)| i)
}

/// A newer upload of an installed mod, if GameBanana has one: a current
/// download uploaded after the installed one (or, for a mod installed
/// before files were recorded, after it was installed), from the same file
/// family when that is known, and not skipped by the user. Console and
/// emulator builds are only offered when there is nothing else.
pub fn update_for(m: &Mod, files: &[GbFile]) -> Option<GbFile> {
    newer_uploads(m, files)
        .into_iter()
        .max_by_key(|f| (f.fit().signum(), f.date))
}

/// The current uploads newer than the installed copy that could be its
/// update. Only the installed file's family while that family is still on
/// the page (a page can hold two mods), and no console / emulator build in
/// place of a PC one.
fn newer_uploads(m: &Mod, files: &[GbFile]) -> Vec<GbFile> {
    let since = if m.info.file_date > 0 {
        m.info.file_date
    } else {
        m.installed_at
    };
    if since == 0 || m.info.no_updates {
        return Vec::new();
    }
    let fam = family(&m.info.file_name);
    let fam_alive = !fam.is_empty() && files.iter().any(|f| f.playable() && family(&f.name) == fam);
    let pc = m.info.file_name.is_empty() || fit(&m.info.file_name) >= 0;
    let any_pc = files.iter().any(|g| g.playable() && g.fit() >= 0);
    files
        .iter()
        .filter(|f| {
            f.playable()
                && f.date > since
                && Some(f.id) != m.info.file_id
                && f.date > m.info.skip_update
        })
        .filter(|f| !fam_alive || family(&f.name) == fam)
        .filter(|f| !(pc && any_pc && f.fit() < 0))
        .cloned()
        .collect()
}

/// What sets a file apart from others of its family once the version is
/// gone: `mymod-v2-optional-addon.zip` is `optional addon`, the main file
/// `main mod`, `quicksave-100_33510.zip` nothing.
fn file_kind(file_name: &str) -> String {
    let l = file_name.to_lowercase();
    let mut stem = l
        .rsplit_once('.')
        .map(|(s, _)| s.to_string())
        .unwrap_or(l.clone());
    if let Some((head, tail)) = stem.rsplit_once('_') {
        if tail.len() == 5
            && tail.chars().all(|c| c.is_ascii_hexdigit())
            && tail.chars().any(|c| c.is_ascii_digit())
        {
            stem = head.to_string();
        }
    }
    let fam = family(file_name);
    let rest = stem.strip_prefix(&fam).unwrap_or(&stem);
    rest.split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            !w.is_empty()
                && !w.chars().all(|c| c.is_ascii_digit())
                && !(w.starts_with('v') && w[1..].chars().all(|c| c.is_ascii_digit()))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The launcher can't tell which newer upload is this mod's update, so the
/// user picks the file: the installed file is unknown (installed before
/// files were recorded) or gone from the page while the page holds more
/// than one mod, or several newer uploads of the family differ in what they
/// are (the main mod and an add-on).
pub fn update_needs_choice(m: &Mod, files: &[GbFile]) -> bool {
    let newer = newer_uploads(m, files);
    if newer.is_empty() {
        return false;
    }
    let fam = family(&m.info.file_name);
    let fam_alive = !fam.is_empty() && files.iter().any(|f| f.playable() && family(&f.name) == fam);
    if !fam_alive {
        let mut fams: Vec<String> = files
            .iter()
            .filter(|f| f.playable())
            .map(|f| family(&f.name))
            .collect();
        fams.sort();
        fams.dedup();
        if fams.len() > 1 {
            return true;
        }
    }
    let mut kinds: Vec<String> = newer.iter().map(|f| file_kind(&f.name)).collect();
    kinds.sort();
    kinds.dedup();
    kinds.len() > 1
}

/// The largest mod download the launcher will fetch. GameBanana's mod
/// uploads are far smaller; this only stops a broken or hostile response
/// from filling memory and disk.
const MAX_DOWNLOAD_BYTES: usize = 512 * 1024 * 1024;
const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    fetch_within(url, 600, MAX_DOWNLOAD_BYTES)
}

/// A preview image, size-capped. Only GameBanana's image hosts are accepted so
/// a page field cannot turn the launcher into a generic URL fetcher.
pub fn fetch_image(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://images.gamebanana.com/")
        && !url.starts_with("https://gamebanana.com/")
    {
        return Err("that preview image is not on a GameBanana host".into());
    }
    fetch_within(url, 20, MAX_IMAGE_BYTES)
}

fn fetch_within(url: &str, secs: u32, max_bytes: usize) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("downloads must use HTTPS".into());
    }
    let secs = secs.to_string();
    let max_bytes_text = max_bytes.to_string();
    let out = hidden(Command::new(system_tool("curl.exe")).args([
        "-sSfL",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "15",
        "--max-time",
        &secs,
        "--max-filesize",
        &max_bytes_text,
        "-A",
        "EmblemWeave",
        url,
    ]))
    .output()
    .map_err(|e| format!("running curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if err.contains("Maximum file size exceeded") || err.contains("(63)") {
            return Err(format!(
                "the download is larger than the {} MiB limit",
                max_bytes >> 20
            ));
        }
        return Err(format!("download failed: {err}"));
    }
    if out.stdout.len() > max_bytes {
        return Err(format!(
            "the download is larger than the {} MiB limit",
            max_bytes >> 20
        ));
    }
    Ok(out.stdout)
}

pub(crate) fn json(url: &str) -> Result<serde_json::Value, String> {
    serde_json::from_slice(&fetch_within(url, 45, MAX_JSON_BYTES)?)
        .map_err(|e| format!("GameBanana answered with something unexpected: {e}"))
}

fn s(v: &serde_json::Value, k: &str) -> String {
    v.get(k)
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string()
}

/// How long fetched category and subcategory metadata is reused before it is
/// refreshed from GameBanana, unless the user presses Refresh categories.
const GB_META_TTL: u64 = 86_400;
/// Cards shown per page. GameBanana accepts up to 50 records per request.
pub const GB_LIST_PER_PAGE: u32 = 15;
const GB_SCAN_PER_PAGE: u32 = 50;
/// Safety cap for a local scan (search or last-updated filtering): at most
/// 1,000 records. If the server has more, the result says the scan was partial
/// instead of presenting it as complete.
const GB_SCAN_MAX_PAGES: u32 = 20;

static GB_CACHE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug, Default)]
struct GbIndexPage {
    mods: Vec<GbMod>,
    raw_count: usize,
    total: usize,
    per_page: u32,
}

fn ts_field(v: &serde_json::Value, key: &str) -> Option<u64> {
    let n = v.get(key)?;
    let value = n
        .as_u64()
        .or_else(|| n.as_i64().filter(|x| *x > 0).map(|x| x as u64))?;
    // Zero is "not set"; reject values beyond the year 3000 as malformed.
    (value > 0 && value <= 32_503_680_000).then_some(value)
}

fn check_gb_error(v: &serde_json::Value) -> Result<(), String> {
    if let Some(code) = v.get("_sErrorCode").and_then(|x| x.as_str()) {
        let detail = gb_error_detail(v).unwrap_or_default();
        return Err(format!("GameBanana rejected the request: {code}{detail}"));
    }
    if v.is_object() || v.is_array() {
        Ok(())
    } else {
        Err("GameBanana answered with something unexpected".into())
    }
}

fn gb_error_detail(v: &serde_json::Value) -> Option<String> {
    fn find(v: &serde_json::Value) -> Option<String> {
        if let Some(obj) = v.as_object() {
            if let Some(msg) = obj.get("_sErrorMessage").and_then(|x| x.as_str()) {
                if !msg.trim().is_empty() {
                    return Some(msg.trim().to_string());
                }
            }
            for child in obj.values() {
                if let Some(found) = find(child) {
                    return Some(found);
                }
            }
        } else if let Some(arr) = v.as_array() {
            for child in arr {
                if let Some(found) = find(child) {
                    return Some(found);
                }
            }
        }
        None
    }
    find(v).map(|m| format!(" ({m})"))
}

fn parse_gb_record(r: &serde_json::Value, requested: GbType) -> Option<GbMod> {
    if r.get("_bHasFiles")
        .and_then(|b| b.as_bool())
        .is_some_and(|has| !has)
    {
        return None;
    }
    let id = r
        .get("_idRow")
        .and_then(|x| x.as_u64())
        .filter(|id| *id > 0)?;
    let name = s(r, "_sName");
    if name.trim().is_empty() {
        return None;
    }
    let model = s(r, "_sModelName");
    let kind = if model.is_empty() {
        requested.model().to_string()
    } else {
        model
    };
    let mut url = s(r, "_sProfileUrl");
    if url.is_empty() {
        let segment = match kind.as_str() {
            "Tool" => "tools",
            "Sound" => "sounds",
            _ => "mods",
        };
        url = format!("https://gamebanana.com/{segment}/{id}");
    }
    let author = r
        .get("_aSubmitter")
        .map(|a| s(a, "_sName"))
        .unwrap_or_default();
    let author_url = r
        .pointer("/_aSubmitter/_sProfileUrl")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string();
    let category = r
        .get("_aRootCategory")
        .map(|c| s(c, "_sName"))
        .unwrap_or_default();
    let subcategory = r
        .get("_aSubCategory")
        .map(|c| s(c, "_sName"))
        .unwrap_or_default();
    Some(GbMod {
        id,
        kind,
        name,
        author,
        author_url,
        version: s(r, "_sVersion"),
        likes: r.get("_nLikeCount").and_then(|x| x.as_u64()).unwrap_or(0),
        url,
        updated_at: ts_field(r, "_tsDateModified").or_else(|| ts_field(r, "_tsDateUpdated")),
        submitted_at: ts_field(r, "_tsDateAdded"),
        category,
        subcategory,
        featured: r
            .get("_bWasFeatured")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        ..GbMod::default()
    })
}

fn parse_gb_index(v: &serde_json::Value, requested: GbType) -> Result<GbIndexPage, String> {
    check_gb_error(v)?;
    let obj = v
        .as_object()
        .ok_or_else(|| "GameBanana answered with something unexpected".to_string())?;
    let metadata = obj.get("_aMetadata").and_then(|m| m.as_object());
    let records = obj.get("_aRecords").and_then(|r| r.as_array());
    if metadata.is_none() && records.is_none() {
        return Err("GameBanana answered without a result list".into());
    }
    let mods: Vec<GbMod> = records
        .map(|list| {
            list.iter()
                .filter_map(|r| parse_gb_record(r, requested))
                .collect()
        })
        .unwrap_or_default();
    let raw_count = records.map(|list| list.len()).unwrap_or(0);
    let total = metadata
        .and_then(|m| m.get("_nRecordCount"))
        .and_then(|x| x.as_u64())
        .map(|n| n as usize)
        .unwrap_or(raw_count);
    let per_page = metadata
        .and_then(|m| m.get("_nPerpage"))
        .and_then(|x| x.as_u64())
        .unwrap_or(GB_LIST_PER_PAGE as u64) as u32;
    Ok(GbIndexPage {
        mods,
        raw_count,
        total,
        per_page: per_page.max(1),
    })
}

fn gb_index_url(q: &GbQuery, page: u32, per_page: u32) -> String {
    let page = page.max(1);
    let per_page = per_page.clamp(1, 50);
    let mut url = format!(
        "https://gamebanana.com/apiv11/{}/Index?_nPage={page}&_nPerpage={per_page}&_sSort={}&_aFilters%5BGeneric_Game%5D={GAMEBANANA_GAME}",
        q.kind.model(),
        q.sort.alias()
    );
    if q.kind == GbType::Mod {
        if let Some(id) = q.subcategory.or(q.category).filter(|id| *id > 0) {
            url.push_str(&format!("&_aFilters%5BGeneric_Category%5D={id}"));
        }
    }
    if q.featured {
        url.push_str("&_aFilters%5BGeneric_WasFeatured%5D=true");
    }
    url
}

/// Apply the filters GameBanana's list endpoint cannot express server-side.
/// The server order is preserved; `now` is passed in so tests are deterministic.
fn filter_gb_records(mods: Vec<GbMod>, q: &GbQuery, now: u64) -> Vec<GbMod> {
    let terms: Vec<String> = q
        .search
        .split_whitespace()
        .map(|term| term.to_lowercase())
        .collect();
    let cutoff = q.updated.seconds().map(|secs| now.saturating_sub(secs));
    mods.into_iter()
        .filter(|m| {
            if q.featured && !m.featured {
                return false;
            }
            if let Some(cutoff) = cutoff {
                if !m.updated_at.is_some_and(|ts| ts >= cutoff) {
                    return false;
                }
            }
            if terms.is_empty() {
                return true;
            }
            let haystack = format!(
                "{} {} {} {} {} {}",
                m.name, m.author, m.version, m.category, m.subcategory, m.kind
            )
            .to_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect()
}

/// Query GameBanana's Index endpoint for one page with all active filters.
/// Filters supported by the endpoint (type, category/subcategory, featured,
/// sort, pagination) are sent in the URL. Search and last-updated windows scan
/// pages locally, up to [`GB_SCAN_MAX_PAGES`], and report any truncation.
pub fn gb_query(q: &GbQuery) -> Result<GbPage, String> {
    gb_query_with(q, now(), |url| json(url))
}

fn gb_query_with<F>(q: &GbQuery, now: u64, fetch: F) -> Result<GbPage, String>
where
    F: Fn(&str) -> Result<serde_json::Value, String>,
{
    let page = q.page.max(1);
    let local = !q.search.trim().is_empty() || q.updated != GbUpdatedWithin::Any;
    if !local {
        let url = gb_index_url(q, page, GB_LIST_PER_PAGE);
        let v = fetch(&url)?;
        let parsed = parse_gb_index(&v, q.kind)?;
        let has_more = (page as u64).saturating_mul(parsed.per_page as u64) < parsed.total as u64;
        return Ok(GbPage {
            mods: parsed.mods,
            total: Some(parsed.total),
            has_more,
            page,
            server_total: Some(parsed.total),
            notice: None,
            all_matches: None,
        });
    }
    let mut all = Vec::new();
    let mut scanned = 0usize;
    let mut server_total = 0usize;
    let mut complete = false;
    for p in 1..=GB_SCAN_MAX_PAGES {
        let url = gb_index_url(q, p, GB_SCAN_PER_PAGE);
        let v = fetch(&url)?;
        let parsed = parse_gb_index(&v, q.kind)?;
        server_total = parsed.total;
        scanned += parsed.raw_count;
        let got = parsed.mods.len();
        all.extend(parsed.mods);
        if server_total == 0
            || scanned >= server_total
            || got == 0
            || (p as u64).saturating_mul(parsed.per_page as u64) >= server_total as u64
        {
            complete = true;
            break;
        }
    }
    let matches = filter_gb_records(all, q, now);
    let start = ((page - 1) as usize).saturating_mul(GB_LIST_PER_PAGE as usize);
    let mods: Vec<GbMod> = matches
        .iter()
        .skip(start)
        .take(GB_LIST_PER_PAGE as usize)
        .cloned()
        .collect();
    let has_more = start + mods.len() < matches.len();
    let notice = (!complete).then(|| {
        format!(
            "GameBanana reports {server_total} matching records; this view scanned the first {scanned}, so matches after them are not included. Narrow the type, category, or search to see the rest."
        )
    });
    Ok(GbPage {
        mods,
        total: complete.then_some(matches.len()),
        has_more,
        page,
        server_total: Some(server_total),
        notice,
        all_matches: Some(matches),
    })
}

/// One page of the game's Mod submissions, newest first. Kept as the simple
/// entry point for the tour and the existing live test.
pub fn gb_list(page: u32) -> Result<(Vec<GbMod>, bool), String> {
    let q = GbQuery {
        page,
        ..GbQuery::default()
    };
    let p = gb_query(&q)?;
    Ok((p.mods, p.has_more))
}

fn gb_meta_cache_path() -> Option<PathBuf> {
    crate::config::Config::dir().map(|dir| dir.join("gamebanana-meta-cache.json"))
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct GbMetaCache {
    #[serde(default)]
    games: std::collections::BTreeMap<u64, GbMeta>,
}

fn read_gb_meta_cache_at(path: &Path) -> GbMetaCache {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_gb_meta_cache_at(path: &Path, cache: &GbMetaCache) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string(cache).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn cached_meta_at(path: &Path, game: u64, allow_stale: bool, now: u64) -> Option<GbMeta> {
    let meta = read_gb_meta_cache_at(path).games.remove(&game)?;
    (allow_stale || now.saturating_sub(meta.fetched) < GB_META_TTL).then_some(meta)
}

fn remember_meta_at(path: &Path, meta: &GbMeta, clear_subcategories: bool) -> Result<(), String> {
    let mut cache = read_gb_meta_cache_at(path);
    let mut saved = meta.clone();
    if clear_subcategories {
        saved.subcategories.clear();
    }
    cache.games.insert(meta.game, saved);
    write_gb_meta_cache_at(path, &cache)
}

fn cached_subcategories_at(
    path: &Path,
    game: u64,
    category: u64,
    allow_stale: bool,
    now: u64,
) -> Option<Vec<GbSubcategory>> {
    let cache = read_gb_meta_cache_at(path);
    let entry = cache.games.get(&game)?.subcategories.get(&category)?;
    (allow_stale || now.saturating_sub(entry.fetched) < GB_META_TTL).then(|| entry.items.clone())
}

fn remember_subcategories_at(
    path: &Path,
    game: u64,
    category: u64,
    items: &[GbSubcategory],
    fetched: u64,
) -> Result<(), String> {
    let mut cache = read_gb_meta_cache_at(path);
    let entry = cache.games.entry(game).or_insert_with(|| GbMeta {
        game,
        ..GbMeta::default()
    });
    entry.subcategories.insert(
        category,
        CachedSubcategories {
            fetched,
            items: items.to_vec(),
        },
    );
    write_gb_meta_cache_at(path, &cache)
}

/// Cached category/type metadata for `game`, when present. Fresh entries are
/// returned without network access; stale entries only when `allow_stale`.
pub fn cached_gb_meta(game: u64, allow_stale: bool) -> Option<GbMeta> {
    let path = gb_meta_cache_path()?;
    let _guard = GB_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    cached_meta_at(&path, game, allow_stale, now())
}

/// Parse the game's profile response into category and submission-type metadata.
/// Names and ids come from GameBanana; malformed entries are skipped instead of
/// inventing labels. A profile without either category or section data is an
/// error so the UI can explain that metadata is unavailable.
pub fn parse_gb_meta(game: u64, v: &serde_json::Value, fetched: u64) -> Result<GbMeta, String> {
    check_gb_error(v)?;
    let obj = v
        .as_object()
        .ok_or_else(|| "GameBanana answered with something unexpected".to_string())?;
    if !obj.contains_key("_aModRootCategories") && !obj.contains_key("_aSections") {
        return Err("GameBanana did not return category metadata for this game".into());
    }
    let mut categories = Vec::new();
    if let Some(list) = obj.get("_aModRootCategories").and_then(|x| x.as_array()) {
        for c in list {
            let Some(id) = c
                .get("_idRow")
                .and_then(|x| x.as_u64())
                .filter(|id| *id > 0)
            else {
                continue;
            };
            let name = s(c, "_sName").trim().to_string();
            if name.is_empty() {
                continue;
            }
            if categories.iter().any(|cat: &GbCategory| cat.id == id) {
                continue;
            }
            categories.push(GbCategory {
                id,
                name,
                item_count: c.get("_nItemCount").and_then(|x| x.as_u64()).unwrap_or(0),
                subcategory_count: c
                    .get("_nCategoryCount")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0),
            });
        }
    }
    let mut types = Vec::new();
    let mut mod_count: Option<u64> = None;
    let mut tool_count = 0u64;
    let mut sound_count = 0u64;
    if let Some(sections) = obj.get("_aSections").and_then(|x| x.as_array()) {
        for section in sections {
            let model = s(section, "_sModelName");
            let count = section
                .get("_nItemCount")
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            match model.as_str() {
                "Mod" => {
                    mod_count = Some(mod_count.unwrap_or(0).max(count));
                }
                "Tool" => tool_count = tool_count.max(count),
                "Sound" => sound_count = sound_count.max(count),
                _ => {}
            }
        }
    }
    let category_total: u64 = categories.iter().map(|c| c.item_count).sum();
    types.push(GbTypeInfo {
        kind: GbType::Mod,
        item_count: mod_count.unwrap_or(category_total),
    });
    if tool_count > 0 {
        types.push(GbTypeInfo {
            kind: GbType::Tool,
            item_count: tool_count,
        });
    }
    if sound_count > 0 {
        types.push(GbTypeInfo {
            kind: GbType::Sound,
            item_count: sound_count,
        });
    }
    Ok(GbMeta {
        game,
        fetched,
        categories,
        types,
        subcategories: std::collections::BTreeMap::new(),
    })
}

/// Fetch the game's profile metadata from GameBanana and update the cache.
/// A fresh category fetch clears old subcategory entries because the category
/// structure may have changed; the UI reloads subcategories for the selection.
pub fn fetch_gb_meta(game: u64) -> Result<GbMeta, String> {
    let v = json(&format!(
        "https://gamebanana.com/apiv11/Game/{game}/ProfilePage"
    ))?;
    let meta = parse_gb_meta(game, &v, now())?;
    if let Some(path) = gb_meta_cache_path() {
        let _guard = GB_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = remember_meta_at(&path, &meta, true);
    }
    Ok(meta)
}

fn category_id_from_url(url: &str) -> Option<u64> {
    let t = url.trim().trim_end_matches('/');
    for marker in ["/mods/cats/", "/tools/cats/", "/cats/"] {
        if let Some(i) = t.find(marker) {
            let tail = &t[i + marker.len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(id) = digits.parse::<u64>() {
                if id > 0 {
                    return Some(id);
                }
            }
        }
    }
    None
}

/// Parse `/apiv11/ModCategory/{id}/SubCategories`, which returns an array.
/// Subcategory entries carry their id in `_sUrl`; `_idRow` is also accepted
/// when a response includes it.
pub fn parse_gb_subcategories(v: &serde_json::Value) -> Result<Vec<GbSubcategory>, String> {
    check_gb_error(v)?;
    let list = v
        .as_array()
        .ok_or_else(|| "GameBanana returned an unexpected subcategory list".to_string())?;
    let mut out = Vec::new();
    for item in list {
        let name = s(item, "_sName").trim().to_string();
        if name.is_empty() {
            continue;
        }
        let id = item
            .get("_idRow")
            .and_then(|x| x.as_u64())
            .filter(|id| *id > 0)
            .or_else(|| category_id_from_url(&s(item, "_sUrl")));
        let Some(id) = id else { continue };
        if out.iter().any(|sub: &GbSubcategory| sub.id == id) {
            continue;
        }
        out.push(GbSubcategory {
            id,
            name,
            item_count: item
                .get("_nItemCount")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
        });
    }
    Ok(out)
}

pub fn fetch_gb_subcategories(category: u64) -> Result<Vec<GbSubcategory>, String> {
    let v = json(&format!(
        "https://gamebanana.com/apiv11/ModCategory/{category}/SubCategories"
    ))?;
    parse_gb_subcategories(&v)
}

/// Subcategories for a root category, using the disk cache unless `refresh` is
/// true or the cached entry is stale. Each category has one cached request.
pub fn gb_subcategories(category: u64, refresh: bool) -> Result<Vec<GbSubcategory>, String> {
    let path = gb_meta_cache_path();
    if !refresh {
        if let Some(path) = &path {
            let _guard = GB_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(items) =
                cached_subcategories_at(path, GAMEBANANA_GAME, category, false, now())
            {
                return Ok(items);
            }
        }
    }
    let items = fetch_gb_subcategories(category)?;
    if let Some(path) = &path {
        let _guard = GB_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = remember_subcategories_at(path, GAMEBANANA_GAME, category, &items, now());
    }
    Ok(items)
}

/// The mod id in a GameBanana link (`https://gamebanana.com/mods/738457`).
pub fn gb_id(link: &str) -> Option<u64> {
    let t = link.trim().trim_end_matches('/');
    if let Ok(n) = t.parse() {
        return Some(n);
    }
    let i = t.find("/mods/")?;
    t[i + 6..]
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

const GB_DETAIL_PROPS: &str =
    "_sName,_aFiles,_aSubmitter,_sVersion,_sProfileUrl,_sText,_aPreviewMedia";
const GB_CARD_PROPS: &str = "_sName,_aSubmitter,_sVersion,_sProfileUrl,_sText,_aPreviewMedia";

/// Plain text from a GameBanana page body: tags and entities removed, whitespace
/// collapsed. The body is untrusted text and is only ever shown as text.
fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in html.chars() {
        if in_tag {
            if ch == '>' {
                if tag.starts_with("br") || tag.starts_with("p") || tag.starts_with("li") {
                    out.push('\n');
                }
                tag.clear();
                in_tag = false;
            } else if tag.len() < 16 {
                tag.push(ch);
            }
        } else if ch == '<' {
            in_tag = true;
            tag.clear();
        } else {
            out.push(ch);
        }
    }
    for (from, to) in [
        ("&nbsp;", " "),
        ("&amp;", "&"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&apos;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&#8217;", "'"),
        ("&#8211;", "-"),
    ] {
        out = out.replace(from, to);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn preview_images(v: &serde_json::Value) -> Vec<String> {
    let Some(images) = v
        .pointer("/_aPreviewMedia/_aImages")
        .and_then(|x| x.as_array())
    else {
        return Vec::new();
    };
    images
        .iter()
        .filter_map(|image| {
            let base = s(image, "_sBaseUrl");
            let file = ["_sFile530", "_sFile", "_sFile220", "_sFile100"]
                .iter()
                .map(|key| s(image, key))
                .find(|name| !name.is_empty())?;
            (!base.is_empty()).then(|| {
                format!(
                    "{}/{}",
                    base.trim_end_matches('/'),
                    file.trim_start_matches('/')
                )
            })
        })
        .collect()
}

fn parse_gb_mod(id: u64, v: &serde_json::Value) -> Result<GbMod, String> {
    if v.get("_sName").is_none() {
        return Err(format!(
            "mod {id} was not found (it may have been removed or made private)"
        ));
    }
    let images = preview_images(v);
    Ok(GbMod {
        id,
        kind: "Mod".into(),
        name: s(v, "_sName"),
        author: v
            .get("_aSubmitter")
            .map(|a| s(a, "_sName"))
            .unwrap_or_default(),
        author_url: v
            .pointer("/_aSubmitter/_sProfileUrl")
            .map(|x| x.as_str().unwrap_or_default().to_string())
            .unwrap_or_default(),
        version: s(v, "_sVersion"),
        description: plain_text(&s(v, "_sText")),
        thumbnail: images.first().cloned().unwrap_or_default(),
        images,
        likes: v.get("_nLikeCount").and_then(|x| x.as_u64()).unwrap_or(0),
        url: s(v, "_sProfileUrl"),
        updated_at: ts_field(v, "_tsDateModified").or_else(|| ts_field(v, "_tsDateUpdated")),
        submitted_at: ts_field(v, "_tsDateAdded"),
        category: v
            .get("_aRootCategory")
            .map(|c| s(c, "_sName"))
            .unwrap_or_default(),
        subcategory: v
            .get("_aSubCategory")
            .map(|c| s(c, "_sName"))
            .unwrap_or_default(),
        featured: v
            .get("_bWasFeatured")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
    })
}

pub fn gb_mod(id: u64) -> Result<(GbMod, Vec<GbFile>), String> {
    let v = json(&format!(
        "https://gamebanana.com/apiv11/Mod/{id}?_csvProperties={GB_DETAIL_PROPS}"
    ))?;
    let m = parse_gb_mod(id, &v)?;
    let files = v
        .get("_aFiles")
        .and_then(|f| f.as_array())
        .map(|a| {
            a.iter()
                .map(|f| GbFile {
                    id: f.get("_idRow").and_then(|x| x.as_u64()).unwrap_or(0),
                    name: s(f, "_sFile"),
                    size: f.get("_nFilesize").and_then(|x| x.as_u64()).unwrap_or(0),
                    url: s(f, "_sDownloadUrl"),
                    description: s(f, "_sDescription"),
                    version: s(f, "_sVersion"),
                    date: f.get("_tsDateAdded").and_then(|x| x.as_u64()).unwrap_or(0),
                    archived: f
                        .get("_bIsArchived")
                        .and_then(|x| x.as_bool())
                        .unwrap_or(false),
                    md5: s(f, "_sMd5Checksum").to_ascii_lowercase(),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((m, files))
}

/// The card-sized metadata for one mod: no file list, so a preview for an
/// installed mod does not fetch the whole download table it already has.
pub fn gb_info(id: u64) -> Result<GbMod, String> {
    let v = json(&format!(
        "https://gamebanana.com/apiv11/Mod/{id}?_csvProperties={GB_CARD_PROPS}"
    ))?;
    parse_gb_mod(id, &v)
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct InfoCache {
    entries: std::collections::BTreeMap<u64, CachedInfo>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct CachedInfo {
    fetched: u64,
    m: GbMod,
}

fn info_cache_path() -> Option<PathBuf> {
    crate::config::Config::dir().map(|dir| dir.join("mod-info-cache.json"))
}

fn read_info_cache() -> InfoCache {
    info_cache_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// A card cached less than a day ago. Older entries are still returned when
/// `allow_stale`, so an offline launcher keeps the last known page instead of
/// showing nothing.
pub fn cached_info(id: u64, allow_stale: bool) -> Option<GbMod> {
    let cached = read_info_cache().entries.remove(&id)?;
    let now = now();
    (allow_stale || now.saturating_sub(cached.fetched) < 86_400).then_some(cached.m)
}

/// Record a page read for the next launcher start. A failed write is not fatal:
/// the card is still shown from memory this session.
pub fn remember_info(m: &GbMod) {
    let Some(path) = info_cache_path() else {
        return;
    };
    let mut cache = read_info_cache();
    cache.entries.insert(
        m.id,
        CachedInfo {
            fetched: now(),
            m: m.clone(),
        },
    );
    // Keep the cache bounded; an old mod's card can be fetched again.
    while cache.entries.len() > 512 {
        let Some(oldest) = cache
            .entries
            .iter()
            .min_by_key(|(_, v)| v.fetched)
            .map(|(k, _)| *k)
        else {
            break;
        };
        cache.entries.remove(&oldest);
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(&cache) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// The decoded previews the engine's own Mods tab draws, one file per GameBanana mod id.
pub fn thumbs_dir() -> Option<PathBuf> {
    crate::config::Config::dir().map(|dir| dir.join("mod-thumbs"))
}

/// Keep a decoded preview for the engine, which has no image decoder of its own:
/// raw RGBA8 rows from the top after a 12-byte header (`EWTH`, width, height,
/// little-endian). The engine reads exactly what this page already draws, so a
/// preview is downloaded and decoded once, here. A failed write is not fatal.
pub fn remember_thumb(id: u64, width: u32, height: u32, rgba: &[u8]) {
    if id == 0 || width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
        return;
    }
    let Some(dir) = thumbs_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut out = Vec::with_capacity(12 + rgba.len());
    out.extend_from_slice(b"EWTH");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(rgba);
    let path = dir.join(format!("{id}.ewthumb"));
    let tmp = dir.join(format!("{id}.ewthumb.tmp"));
    if std::fs::write(&tmp, &out).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Compare the downloaded bytes with the MD5 GameBanana publishes for the
/// file, before anything is written or unpacked. GameBanana publishes one for
/// nearly every mod file, so a missing or unreadable value is refused the way
/// the ReWeaver download refuses one: an archive nobody can check must not
/// reach the game. A checksum that does not match stops the install too.
fn verify_md5(bytes: &[u8], published: &str, name: &str) -> Result<(), String> {
    if published.len() != 32 || !published.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!(
            "GameBanana did not publish a readable MD5 checksum for {name}, so EmblemWeave will not install it unverified"
        ));
    }
    use md5::{Digest, Md5};
    let found = crate::manifest::hex_bytes(&Md5::digest(bytes));
    if !found.eq_ignore_ascii_case(published) {
        return Err(format!(
            "{name} does not match the MD5 GameBanana publishes ({found} instead of {published}); refusing to install it"
        ));
    }
    Ok(())
}

/// Download one of a mod's files and unpack it, ready for `finish`.
pub fn gb_prepare(m: &GbMod, file: &GbFile) -> Result<Prepared, String> {
    if !file.url.starts_with("https://gamebanana.com/") {
        return Err("that download is not on gamebanana.com".into());
    }
    let stage = staging()?;
    let archive = stage.join(clean_name(&file.name));
    let r = fetch(&file.url).and_then(|bytes| {
        verify_md5(&bytes, &file.md5, &file.name)?;
        std::fs::write(&archive, bytes).map_err(|e| e.to_string())?;
        check_archive(&archive)?;
        let unpacked = stage.join("unpacked");
        unpack(&archive, &unpacked)?;
        let _ = std::fs::remove_file(&archive);
        let info = Info {
            title: m.name.clone(),
            source: m.url.clone(),
            author: m.author.clone(),
            version: if file.version.is_empty() {
                m.version.clone()
            } else {
                file.version.clone()
            },
            gamebanana_id: Some(m.id),
            file_id: Some(file.id).filter(|&i| i > 0),
            file_name: file.name.clone(),
            file_date: file.date,
            ..Info::default()
        };
        prepare_dir(&unpacked, Some(stage.clone()), info)
    });
    match r {
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage);
            if file.source_only() {
                Err(format!(
                    "{e} ({} is the mod's source code, not the mod)",
                    file.name
                ))
            } else {
                Err(e)
            }
        }
        ok => ok,
    }
}

/// Download one of a mod's files and install every variant in it.
#[cfg(test)]
pub fn gb_install(m: &GbMod, file: &GbFile, mods: &Path) -> Result<Installed, String> {
    let p = gb_prepare(m, file)?;
    let all: Vec<usize> = (0..p.choices.len()).collect();
    let r = finish(&p, &all, mods);
    p.discard();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ew-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A DLL the runtime would load: it carries an entry point name.
    fn dll_bytes() -> &'static [u8] {
        b"MZ\0\0nxp_get_plugin\0\0"
    }

    fn write(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        // A DLL is a code mod only when it exports an entry point: the
        // fixtures carry the name the runtime looks for.
        let body: &[u8] = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
            b"MZ\0\0nxp_get_plugin\0\0"
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("so")) {
            b"\x7fELF\0\0nxmod_init\0\0"
        } else {
            b"x"
        };
        std::fs::write(p, body).unwrap();
    }

    /// Firebird's Weave (GameBanana 750206) packs its overlay as `g0-data/` beside `exefs/`, the folder layout of
    /// fefw-recomp itself. Both halves are installed, the overlay as `<mod>/romfs` so the runtime mounts it. Before this
    /// the mod installed as a code-only mod, and its 24 MB of GameData, Layout, Msg and plans never reached the game.
    #[test]
    fn mod_safe_mode_skips_enabled_code_mods_and_leaves_folders_and_order_alone() {
        let root = temp("safe-mode");
        let mods = root.join("mods");
        // A RomFS-only mod, an enabled code mod, a disabled code mod and the
        // bundled runtime component. Safe mode must skip code mods only and
        // keep every folder name, enabled state and deterministic order.
        write(&mods.join("Data Only/romfs/data.bin"));
        write(&mods.join("Code On/exefs/CodeOn.dll"));
        write(&mods.join("_Code Off/exefs/CodeOff.dll"));
        write(&mods.join("Trinity Core/exefs/TrinityCore.dll"));
        std::fs::write(
            mods.join("Trinity Core/plugin.json"),
            r#"{"id":"org.xion.trinity.core","name":"Trinity Core"}"#,
        )
        .unwrap();

        let before = list(&mods);
        let names: Vec<&str> = before.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Code Off", "Code On", "Data Only", "Trinity Core"],
            "the normal deterministic name order"
        );
        let skipped: Vec<&str> = safe_mode_skips(&before)
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(
            skipped,
            vec!["Code On", "Trinity Core"],
            "only enabled code mods are skipped; the disabled code mod and RomFS mod are not renamed"
        );
        assert!(before.iter().find(|m| m.name == "Code On").unwrap().enabled);
        assert!(
            !before
                .iter()
                .find(|m| m.name == "Code Off")
                .unwrap()
                .enabled
        );
        assert!(mods.join("Code On/exefs/CodeOn.dll").is_file());
        assert!(mods.join("_Code Off/exefs/CodeOff.dll").is_file());
        assert!(mods.join("Trinity Core").is_dir());
        assert_eq!(
            safe_mode_skips(&before)
                .iter()
                .map(|m| m.path.clone())
                .collect::<Vec<_>>(),
            before
                .iter()
                .filter(|m| m.has_code && m.enabled)
                .map(|m| m.path.clone())
                .collect::<Vec<_>>(),
            "safe mode is a launch flag, not a folder rewrite"
        );
        assert_eq!(
            list(&mods)
                .iter()
                .map(|m| (m.name.clone(), m.enabled, m.path.clone()))
                .collect::<Vec<_>>(),
            before
                .iter()
                .map(|m| (m.name.clone(), m.enabled, m.path.clone()))
                .collect::<Vec<_>>(),
            "asking what safe mode skips leaves the mod set and order unchanged"
        );
        assert_eq!(SAFE_MODE_ENV, ("NXRT_FS_DLL_MODS", "0"));
        assert!(mod_safe_mode_label(true).contains("on"));
        assert!(mod_safe_mode_label(false).contains("off"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_download_that_matches_the_published_md5_is_accepted() {
        verify_md5(b"abc", "900150983cd24fb0d6963f7d28e17f72", "mod.zip")
            .expect("the bytes match the published MD5");
    }

    #[test]
    fn a_download_that_does_not_match_the_published_md5_is_refused() {
        let err = verify_md5(b"tampered", "900150983cd24fb0d6963f7d28e17f72", "mod.zip")
            .expect_err("a changed archive must be refused");
        assert!(err.contains("does not match the MD5"), "{err}");
        assert!(err.contains("refusing to install"), "{err}");
    }

    #[test]
    fn a_download_with_no_published_md5_is_refused() {
        for published in ["", "not-a-hash"] {
            let err = verify_md5(b"abc", published, "mod.zip")
                .expect_err("an unverifiable archive must be refused");
            assert!(
                err.contains("did not publish a readable MD5 checksum"),
                "{err}"
            );
            assert!(err.contains("will not install it unverified"), "{err}");
        }
    }

    #[test]
    fn a_mod_packed_in_g0_data_keeps_its_overlay() {
        let root = temp("g0data");
        let staged = root.join("staged");
        write(&staged.join("mods/Firebird's Weave/exefs/G0.dll"));
        write(&staged.join("mods/Firebird's Weave/exefs/G0.sites"));
        write(&staged.join("mods/Firebird's Weave/g0-data/GameData/Person.bin"));
        write(&staged.join("mods/Firebird's Weave/g0-data/Msg/EUen/System.msbt.zst"));
        write(&staged.join("mods/Firebird's Weave/g0-data/Layout/CommonMenu.arc.zst"));
        write(&staged.join("mods/Firebird's Weave/g0-data/plans/Common.arc.g0ap"));
        // The archive's other top-level folders are not mods of their own.
        write(&staged.join("optional/source/EnableRmap.cs"));

        let mods = root.join("mods");
        let inst = install_from(
            &staged,
            &mods,
            &Info {
                title: "Firebird's Weave".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(
            inst.mods,
            vec!["Firebird's Weave".to_string()],
            "one mod, not one per top-level folder"
        );
        assert!(
            !inst.exefs_only && !inst.patch_only,
            "it has RomFS content as well as code: {inst:?}"
        );
        assert!(inst.needs_build, "its .sites need the game built again");

        let dir = mods.join("Firebird's Weave");
        assert!(
            dir.join("romfs/GameData/Person.bin").is_file(),
            "the g0-data overlay is installed as romfs"
        );
        assert!(dir.join("romfs/Msg/EUen/System.msbt.zst").is_file());
        assert!(dir.join("romfs/Layout/CommonMenu.arc.zst").is_file());
        assert!(dir.join("romfs/plans/Common.arc.g0ap").is_file());
        assert!(dir.join("exefs/G0.dll").is_file() && dir.join("exefs/G0.sites").is_file());

        // The pages see one RomFS + code mod, so its files count as replaced ones.
        let m = list(&mods)
            .into_iter()
            .find(|m| m.name == "Firebird's Weave")
            .expect("listed");
        assert_eq!(romfs_of(&m), Some(dir.join("romfs")));
        assert!(m.has_code, "the DLL makes it a code mod");

        // A mod installed before this rule keeps its overlay in g0-data/ and is still found.
        let legacy = mods.join("Legacy Firebird");
        write(&legacy.join("g0-data/GameData/Person.bin"));
        write(&legacy.join("exefs/G0.dll"));
        let old = list(&mods)
            .into_iter()
            .find(|m| m.name == "Legacy Firebird")
            .expect("listed");
        assert_eq!(romfs_of(&old), Some(legacy.join("g0-data")));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The real download, installed the way the Mods menu installs it: `EW_FIREBIRD_PACKAGE` names the extracted
    /// `fortunesweave_hn406_mod_10005_recomp.zip` (GameBanana 750206, MD5 619d3e371d011a431abb15bc3b89ce49). Ignored by default:
    /// it needs the package on disk. Its archive holds `mods/FEFW_HN406_Mod/{exefs,g0-data}`, `source/` and a fixes
    /// archive, so this also checks that the extra top-level folders do not become mods of their own.
    #[test]
    #[ignore]
    fn real_firebird_package_installs_with_its_overlay() {
        let Ok(pkg) = std::env::var("EW_FIREBIRD_PACKAGE") else {
            return;
        };
        let pkg = PathBuf::from(pkg);
        let root = temp("firebird-real");
        // A live check can name the folder the launcher reads (`EW_FIREBIRD_MODS`), so the same installer that runs on a
        // temp folder can be pointed at `play/mods` without a second install path.
        let live = std::env::var("EW_FIREBIRD_MODS")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from);
        let mods = live.clone().unwrap_or_else(|| root.join("mods"));
        let inst = install_from(
            &pkg,
            &mods,
            &Info {
                title: "Firebird's Weave".into(),
                ..Info::default()
            },
        )
        .unwrap();
        println!("installed mods: {:?}", inst.mods);
        assert!(
            !inst.exefs_only,
            "its RomFS half is installed too: {inst:?}"
        );
        // The pack is one main mod (the DLL and the overlay beside it) plus the two optional skill packs, which replace the
        // same GameData/Skill.bin and so are variants of each other: only one of those is on.
        let main = inst
            .mods
            .iter()
            .find(|n| !n.contains("skill-data"))
            .expect("the main mod");
        let dir = mods.join(main);
        assert!(
            main.contains("Firebird's Weave"),
            "named after the listing: {main}"
        );
        assert_eq!(
            inst.mods.len(),
            3,
            "the main overlay and the two skill packs: {:?}",
            inst.mods
        );
        // All three replace `resources.bin`, so they are variants of each other to the installer: the main mod is on and
        // the optional skill packs come in switched off, to be turned on one at a time.
        let on: Vec<String> = list(&mods)
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.name)
            .collect();
        if live.is_some() {
            // The live folder holds other mods that were already switched on.
            assert!(
                on.contains(&main),
                "the main mod did not come up switched on: {on:?}"
            );
        } else {
            assert_eq!(on, vec![main.clone()], "only the main mod is on");
        }
        for f in [
            "exefs/G0.dll",
            "exefs/G0.sites",
            "romfs/GameData/Person.bin",
            "romfs/Msg/EUen/System.msbt.zst",
            "romfs/Layout/CommonMenu.arc.zst",
            "romfs/plans/Common.arc.g0ap",
        ] {
            assert!(dir.join(f).is_file(), "{f} was not installed");
        }
        fn bytes(p: &Path) -> u64 {
            std::fs::read_dir(p)
                .map(|d| {
                    d.flatten()
                        .map(|e| match e.file_type() {
                            Ok(t) if t.is_dir() => bytes(&e.path()),
                            _ => e.metadata().map(|m| m.len()).unwrap_or(0),
                        })
                        .sum()
                })
                .unwrap_or(0)
        }
        println!("installed {} bytes into {}", bytes(&dir), dir.display());
        let m = list(&mods).into_iter().find(|m| m.name == *main).unwrap();
        println!(
            "kind {:?}, code {}, romfs {:?}",
            m.kind,
            m.has_code,
            romfs_of(&m)
        );
        assert_eq!(romfs_of(&m), Some(dir.join("romfs")));
        assert!(
            m.has_code,
            "the DLL ships with the overlay, so this is one RomFS + code mod"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn installs_romfs_layouts() {
        let root = temp("layouts");
        let mods = root.join("mods");
        // romfs folder below a top folder
        let a = root.join("a");
        write(&a.join("FortunesWeave-Witch/romfs/Character/x.bin"));
        let r = install_from(
            &a,
            &mods,
            &Info {
                title: "Witch".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(r.mods, vec!["Witch".to_string()]);
        assert!(mods.join("Witch/romfs/Character/x.bin").is_file());
        // bare game folders
        let b = root.join("b");
        write(&b.join("Mod/GameData/Person.bin"));
        install_from(
            &b,
            &mods,
            &Info {
                title: "Recruit".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(mods.join("Recruit/romfs/GameData/Person.bin").is_file());
        // exefs only
        let c = root.join("c");
        write(&c.join("60 FPS/exefs/fps.pchtxt"));
        write(&c.join("60 FPS/exefs/extra/nested.ips"));
        let patch = install_from(
            &c,
            &mods,
            &Info {
                title: "fps".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(
            patch.patch_only && patch.needs_build && !patch.exefs_only,
            "{patch:?}"
        );
        assert!(mods.join("fps/exefs/fps.pchtxt").is_file());
        assert!(
            mods.join("fps/exefs/extra/nested.ips").is_file(),
            "a patch in an exefs subfolder is installed too"
        );
        // platform builds: the second one off
        let d = root.join("d");
        write(&d.join("PC/romfs/Msg/a"));
        write(&d.join("Switch/romfs/Msg/a"));
        let r = install_from(
            &d,
            &mods,
            &Info {
                title: "Theme".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(r.mods.len(), 2);
        let l = list(&mods);
        assert_eq!(
            l.iter()
                .filter(|m| m.name.starts_with("Theme"))
                .filter(|m| m.enabled)
                .count(),
            1
        );
        // toggle
        let w = l.iter().find(|m| m.name == "Witch").unwrap();
        let off = set_enabled(w, false).unwrap();
        assert!(off.ends_with("_Witch"));
        assert!(
            !list(&mods)
                .iter()
                .find(|m| m.name == "Witch")
                .unwrap()
                .enabled
        );
        let _ = std::fs::remove_dir_all(root);
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// A mod's other folders and files (a code mod's data folder, README, LICENSE, source) come with
    /// it; hidden entries and `__MACOSX` do not; the mod's own emblemweave.json keeps the keys the
    /// launcher does not record, and the ones it records are written as before.
    #[test]
    fn a_mods_other_folders_and_files_are_installed_with_it() {
        let root = temp("extras");
        let mods = root.join("mods");
        let a = root.join("a");
        let m = a.join("Chars (Mikel)");
        for f in [
            "romfs/Character/x.bin",
            "exefs/loader.dll",
            "exefs/loader.sites",
            "charloader/delta.jsonl",
            "charloader/data/t.bin",
            "README.md",
            "LICENSE",
            "source/gen.py",
            ".git/config",
        ] {
            write(&m.join(f));
        }
        write(&m.join("__MACOSX/._x"));
        std::fs::write(
            m.join("emblemweave.json"),
            r#"{"title":"Chars (Mikel)","version":"1.1.0","needs":"Loader"}"#,
        )
        .unwrap();
        let r = install_from(
            &a,
            &mods,
            &Info {
                title: "Chars".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(r.mods, vec!["Chars".to_string()]);
        assert!(r.needs_build, "the hook sites still ask for a build");
        let f = mods.join("Chars");
        for k in [
            "romfs/Character/x.bin",
            "exefs/loader.dll",
            "exefs/loader.sites",
            "charloader/delta.jsonl",
            "charloader/data/t.bin",
            "README.md",
            "LICENSE",
            "source/gen.py",
            "emblemweave.json",
        ] {
            assert!(f.join(k).is_file(), "{k} installed");
        }
        assert_eq!(
            entries(&f),
            vec![
                "LICENSE",
                "README.md",
                "charloader",
                "emblemweave.json",
                "exefs",
                "romfs",
                "source"
            ]
        );
        assert_eq!(entries(&mods), vec!["Chars"], "no __MACOSX or .git copied");
        assert!(!f.join("__MACOSX").exists() && !f.join(".git").exists());
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(f.join("emblemweave.json")).unwrap())
                .unwrap();
        assert_eq!(
            v["needs"], "Loader",
            "a key the launcher does not know stays"
        );
        assert_eq!(
            v["title"], "Chars",
            "the installed name is recorded as before"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A mod with only `romfs` and `exefs` (or a bare RomFS folder) installs exactly as before: no extra entries.
    #[test]
    fn a_mod_with_only_romfs_and_exefs_gets_nothing_extra() {
        let root = temp("plain");
        let mods = root.join("mods");
        let a = root.join("a");
        write(&a.join("Plain/romfs/Msg/a"));
        write(&a.join("Plain/exefs/p.pchtxt"));
        install_from(
            &a,
            &mods,
            &Info {
                title: "Plain".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(
            entries(&mods.join("Plain")),
            vec!["emblemweave.json", "exefs", "romfs"]
        );
        let b = root.join("b");
        write(&b.join("Mod/GameData/Person.bin"));
        write(&b.join("Mod/readme.txt"));
        install_from(
            &b,
            &mods,
            &Info {
                title: "Bare".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(
            entries(&mods.join("Bare")),
            vec!["emblemweave.json", "romfs"],
            "a bare RomFS folder is game data: nothing beside it is a mod folder"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// In a download with several mods each gets what is in its own folder. A mod with another mod
    /// inside its folder cannot tell which files are whose: it gets none, unless its manifest lists them.
    #[test]
    fn each_mod_of_a_pack_gets_its_own_other_files_only() {
        let root = temp("packextras");
        let mods = root.join("mods");
        let a = root.join("a");
        write(&a.join("Pack/romfs/Msg/a"));
        write(&a.join("Pack/notes.txt"));
        write(&a.join("Pack/Extra/romfs/Msg/b"));
        write(&a.join("Pack/Extra/data/e.bin"));
        let r = install_from(
            &a,
            &mods,
            &Info {
                title: "Pack".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(r.mods.len(), 2, "{r:?}");
        let mut with_data = 0;
        for n in entries(&mods) {
            let f = mods.join(&n);
            assert!(
                !f.join("Extra").exists(),
                "{n}: the other mod's folder is not nested"
            );
            assert!(
                !f.join("notes.txt").exists(),
                "{n}: the outer mod does not know which files are its own"
            );
            if f.join("data/e.bin").is_file() {
                with_data += 1;
            }
        }
        assert_eq!(with_data, 1, "the inner mod keeps its own data folder");
        // The outer mod's manifest says which are its own.
        std::fs::write(a.join("Pack/emblemweave.json"), r#"{"data":["notes.txt"]}"#).unwrap();
        let mods = root.join("mods2");
        install_from(
            &a,
            &mods,
            &Info {
                title: "Pack".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let with_notes = entries(&mods)
            .into_iter()
            .filter(|n| mods.join(n).join("notes.txt").is_file())
            .count();
        assert_eq!(with_notes, 1, "a declared file comes along");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Only the folder that holds `romfs` lends its other files, never a wrapper above it; a manifest's
    /// `data` list narrows it to what it names.
    #[test]
    fn other_files_come_from_the_mods_own_folder_only() {
        let root = temp("samefolder");
        let mods = root.join("mods");
        let a = root.join("a");
        for f in [
            "Wrapper/Mod/romfs/Msg/a",
            "Wrapper/Mod/data/d.bin",
            "Wrapper/Mod/notes.txt",
            "Wrapper/support/lib.txt",
            "Wrapper/README.md",
        ] {
            write(&a.join(f));
        }
        install_from(
            &a,
            &mods,
            &Info {
                title: "Wrapped".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let f = mods.join("Wrapped");
        assert_eq!(
            entries(&f),
            vec!["data", "emblemweave.json", "notes.txt", "romfs"],
            "nothing from the wrapper level"
        );
        let b = root.join("b");
        for f in [
            "Mod/romfs/Msg/a",
            "Mod/data/d.bin",
            "Mod/notes.txt",
            "Mod/other/o.bin",
        ] {
            write(&b.join(f));
        }
        std::fs::write(
            b.join("Mod/emblemweave.json"),
            r#"{"data":["Data"],"title":"Declared"}"#,
        )
        .unwrap();
        install_from(
            &b,
            &mods,
            &Info {
                title: "Declared".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(
            entries(&mods.join("Declared")),
            vec!["data", "emblemweave.json", "romfs"],
            "only what the manifest lists"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Extras are the mod's data, not content: a `.sites` file or `exefs` inside a copied folder is not
    /// looked at by the Mods page, the site scan or the patch scan, and a `plugin.json` at the root is
    /// not installed, so it cannot make the mod a runtime component.
    #[test]
    fn extras_are_not_content() {
        let root = temp("inert");
        let mods = root.join("mods");
        let a = root.join("a");
        for f in [
            "Wrapper/Mod/romfs/Msg/a",
            "Wrapper/Mod/source/examples/demo/exefs/old.sites",
            "Wrapper/Mod/source/examples/demo/exefs/p.pchtxt",
            "Wrapper/Mod/source/examples/demo/exefs/x.dll",
        ] {
            write(&a.join(f));
        }
        std::fs::write(
            a.join("Wrapper/Mod/plugin.json"),
            r#"{"id":"org.xion.trinity.core","name":"Trinity Core"}"#,
        )
        .unwrap();
        std::fs::write(
            a.join("Wrapper/Mod/emblemweave.json"),
            r#"{"extras":["romfs"]}"#,
        )
        .unwrap();
        install_from(
            &a,
            &mods,
            &Info {
                title: "Inert".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let f = mods.join("Inert");
        assert!(
            f.join("source/examples/demo/exefs/old.sites").is_file(),
            "the folder is installed"
        );
        assert!(
            !f.join("plugin.json").exists(),
            "plugin.json is not installed"
        );
        assert!(exefs_dirs(&f).is_empty());
        assert!(
            crate::sites::collect(&mods, "AA").unwrap().is_empty(),
            "an invalid sample .sites file cannot fail a build"
        );
        let m = list(&mods).remove(0);
        assert_eq!(m.kind, Kind::RomFs);
        assert_eq!(
            m.info.extras,
            vec!["source".to_string()],
            "the launcher's own record, not the manifest's"
        );
        assert_eq!(romfs_of(&m), Some(f.join("romfs")));
        // The same folder unzipped by hand has no record: it is looked through as before.
        std::fs::remove_file(f.join("emblemweave.json")).unwrap();
        assert_eq!(exefs_dirs(&f).len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(target, link).is_ok()
                || Command::new("cmd")
                    .arg("/C")
                    .arg("mklink")
                    .arg("/J")
                    .arg(link)
                    .arg(target)
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false)
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    /// Links are left out at the top and inside extra folders; a folder named like the manifest is
    /// left out, the manifest itself comes; Unicode names install.
    #[test]
    fn extras_skip_links_and_reserved_names_and_keep_unicode() {
        let root = temp("extralinks");
        let mods = root.join("mods");
        let a = root.join("a");
        let outside = root.join("outside");
        write(&outside.join("secret.txt"));
        for f in [
            "Mod/romfs/Msg/a",
            "Mod/data/real.bin",
            "Mod/Données/日本語.txt",
            "Mod/emblemweave.json/inner.txt",
        ] {
            write(&a.join(f));
        }
        let linked = link_dir(&outside, &a.join("Mod/data/inside"))
            & link_dir(&outside, &a.join("Mod/toplink"));
        install_from(
            &a,
            &mods,
            &Info {
                title: "Links".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let f = mods.join("Links");
        assert!(f.join("data/real.bin").is_file() && f.join("Données/日本語.txt").is_file());
        assert!(
            f.join("emblemweave.json").is_file(),
            "the manifest is the launcher's file, not the download's folder"
        );
        assert!(
            !f.join("data/inside").exists() && !f.join("toplink").exists(),
            "no link is followed (made: {linked})"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Names, case collisions, long paths and the size limits fail the install with a message.
    #[test]
    fn extras_are_checked() {
        for ok in ["README.md", "Données", "日本語.txt", "a b.ini"] {
            assert!(portable_name(ok), "{ok}");
        }
        for bad in [
            "a:b",
            "x.",
            "x ",
            "con",
            "NUL.txt",
            "a|b",
            "q?",
            "tab\there",
            "",
        ] {
            assert!(!portable_name(bad), "{bad:?}");
        }
        let mut t = Tally::default();
        assert!(t.add("a", MAX_EXTRA_BYTES).is_ok());
        assert!(t.add("b", 1).unwrap_err().starts_with("b: "));
        let mut t = Tally {
            files: MAX_EXTRA_FILES,
            bytes: 0,
        };
        assert!(t.add("c", 0).is_err());
        let root = temp("checks");
        let home = root.join("Mod");
        write(&home.join("romfs/a"));
        let long = format!("{0}/{0}/{0}/f.txt", "d".repeat(60));
        write(&home.join("data").join(&long));
        let e = extra_entries(&home, false).unwrap_err();
        assert!(e.contains("too long"), "{e}");
        std::fs::remove_dir_all(home.join("data")).unwrap();
        // Two spellings of one name: only a case-sensitive file system can hold them.
        write(&home.join("Data/a.bin"));
        write(&home.join("data/b.bin"));
        if std::fs::read_dir(&home).unwrap().count() == 3 {
            let e = extra_entries(&home, false).unwrap_err();
            assert!(e.contains("different case"), "{e}");
            std::fs::remove_dir_all(home.join("data")).unwrap();
        }
        write(&home.join("Cases/x.bin"));
        write(&home.join("Cases/X.bin"));
        if std::fs::read_dir(home.join("Cases")).unwrap().count() == 2 {
            assert!(extra_entries(&home, false)
                .unwrap_err()
                .contains("different case"));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// A variant whose extras cannot be installed does not stop the other variants of the download:
    /// the problem stays with its choice and fails only an install that picks it, leaving nothing.
    #[test]
    fn bad_extras_fail_only_their_own_choice() {
        let root = temp("badvariant");
        let mods = root.join("mods");
        let gift = root.join("gift");
        write(&gift.join("PC/romfs/Msg/a"));
        write(&gift.join("PC/data/ok.bin"));
        write(&gift.join("Switch/romfs/Msg/a"));
        write(
            &gift
                .join("Switch/data")
                .join(format!("{0}/{0}/{0}/f.txt", "d".repeat(60))),
        );
        let p = prepare_dir(
            &gift,
            None,
            Info {
                title: "Gift".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let at = |l: &str| p.choices.iter().position(|c| c.label == l).unwrap();
        assert!(p.choices[at("PC")].extras_error.is_none());
        let e = finish(&p, &[at("Switch")], &mods).unwrap_err();
        assert!(e.contains("too long"), "{e}");
        assert!(
            list(&mods).is_empty(),
            "nothing is left of the failed install"
        );
        finish(&p, &[at("PC")], &mods).unwrap();
        assert!(list(&mods)[0].path.join("data/ok.bin").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// An update replaces the files the new version ships, keeps what only the old copy has in the
    /// folders it was installed with (state a code mod wrote there), and merges the manifest: the
    /// download's own keys (`needs`, `license`) from the new one, the launcher's from the launcher.
    #[test]
    fn an_update_keeps_what_the_mod_made_in_its_folders() {
        let root = temp("updextras");
        let mods = root.join("mods");
        let a = root.join("a");
        for f in [
            "Chars/romfs/Msg/a",
            "Chars/charloader/delta.jsonl",
            "Chars/charloader/gone.txt",
            "Chars/README.md",
            "Chars/settings.ini",
        ] {
            write(&a.join(f));
        }
        std::fs::write(
            a.join("Chars/emblemweave.json"),
            r#"{"needs":"Loader 1","license":"GPL-3"}"#,
        )
        .unwrap();
        install_from(
            &a,
            &mods,
            &Info {
                title: "Chars".into(),
                version: "1.0.0".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let f = mods.join("Chars");
        write(&f.join("charloader/state.dat"));
        write(&f.join("charloader/cache/c.bin"));
        let mut m: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(f.join("emblemweave.json")).unwrap())
                .unwrap();
        m["note"] = "mine".into();
        std::fs::write(f.join("emblemweave.json"), m.to_string()).unwrap();
        let old = list(&mods).remove(0);
        let n = root.join("n");
        std::fs::create_dir_all(n.join("Chars/charloader")).unwrap();
        std::fs::create_dir_all(n.join("Chars/romfs/Msg")).unwrap();
        std::fs::write(n.join("Chars/romfs/Msg/a"), "new").unwrap();
        std::fs::write(n.join("Chars/charloader/delta.jsonl"), "new").unwrap();
        std::fs::write(n.join("Chars/README.md"), "new").unwrap();
        std::fs::write(
            n.join("Chars/emblemweave.json"),
            r#"{"needs":"Loader 2","license":"MIT","extras":["romfs"],"no_updates":true}"#,
        )
        .unwrap();
        let p = prepare_dir(
            &n,
            None,
            Info {
                title: "Chars".into(),
                version: "1.1.0".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish_update_into(&p, 0, &old, &root.join("bin")).unwrap();
        let read = |k: &str| std::fs::read_to_string(f.join(k)).unwrap();
        assert_eq!(
            read("charloader/delta.jsonl"),
            "new",
            "a shipped file is replaced"
        );
        assert_eq!(read("README.md"), "new");
        assert!(
            f.join("charloader/state.dat").is_file() && f.join("charloader/cache/c.bin").is_file(),
            "run-time files stay"
        );
        assert!(
            f.join("charloader/gone.txt").is_file(),
            "a file only the old copy has stays, shipped or not"
        );
        assert!(
            !f.join("settings.ini").exists(),
            "an untouched settings default the new version dropped does not come back"
        );
        let v: serde_json::Value = serde_json::from_str(&read("emblemweave.json")).unwrap();
        assert_eq!(
            (
                v["needs"].as_str(),
                v["license"].as_str(),
                v["note"].as_str()
            ),
            (Some("Loader 2"), Some("MIT"), Some("mine"))
        );
        assert_eq!(v["version"], "1.1.0");
        assert_eq!(
            v["extras"],
            serde_json::json!(["README.md", "charloader"]),
            "the launcher's record wins over the download's"
        );
        assert!(v.get("no_updates").is_none(), "so do its other fields");
        assert!(list(&mods)[0]
            .info
            .extras
            .contains(&"charloader".to_string()));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A manifest's `extras` names are file or folder names, not paths: an edited one cannot
    /// reach a file outside the mod folder when an update carries its extras.
    #[test]
    fn a_manifest_extra_cannot_escape_the_mod_folder() {
        let root = temp("extraescape");
        let old = root.join("old");
        let new = root.join("new");
        write(&old.join("romfs/Msg/a"));
        write(&root.join("outside/secret.txt"));
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("emblemweave.json"), r#"{"extras":["../outside"]}"#).unwrap();
        let e = carry_extras(&old, &new, None).unwrap_err();
        assert!(e.contains("not a file or folder name"), "{e}");
        assert!(!new.join("outside").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A copy installed before `Info::extras` was recorded has no list. Its other top-level
    /// entries beside `romfs` and `exefs` are the mod's data, so an update keeps them.
    #[test]
    fn an_update_keeps_extras_of_a_copy_installed_before_they_were_recorded() {
        let root = temp("legacyextras");
        let mods = root.join("mods");
        let installed = mods.join("Chars");
        write(&installed.join("romfs/Msg/a"));
        write(&installed.join("charloader/state.dat"));
        std::fs::write(
            installed.join("emblemweave.json"),
            r#"{"title":"Chars","version":"1.0.0"}"#,
        )
        .unwrap();
        let old = list(&mods).remove(0);
        assert!(
            old.info.extras.is_empty(),
            "the old manifest records no extras"
        );
        let n = root.join("n");
        write(&n.join("Chars/romfs/Msg/a"));
        std::fs::write(
            n.join("Chars/emblemweave.json"),
            r#"{"title":"Chars","version":"2.0.0"}"#,
        )
        .unwrap();
        let p = prepare_dir(
            &n,
            None,
            Info {
                title: "Chars".into(),
                version: "2.0.0".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish_update_into(&p, 0, &old, &root.join("bin")).unwrap();
        assert!(
            installed.join("charloader/state.dat").is_file(),
            "the run-time file is kept"
        );
        assert!(
            list(&mods)[0]
                .info
                .extras
                .contains(&"charloader".to_string()),
            "the new manifest records it"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// An update keeps empty extra folders, and merges an old extra whose spelling differs only in
    /// case into the new version's folder instead of creating two folders on Linux.
    #[test]
    fn an_update_keeps_empty_extra_folders_and_folds_a_case_variant() {
        let root = temp("extracase");
        let mods = root.join("mods");
        let a = root.join("a");
        write(&a.join("Gift/romfs/Msg/a"));
        std::fs::create_dir_all(a.join("Gift/charloader/cache")).unwrap();
        std::fs::write(a.join("Gift/emblemweave.json"), r#"{"title":"Gift"}"#).unwrap();
        install_from(
            &a,
            &mods,
            &Info {
                title: "Gift".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let old = list(&mods).remove(0);
        let n = root.join("n");
        write(&n.join("Gift/romfs/Msg/a"));
        write(&n.join("Gift/CharLoader/new.bin"));
        std::fs::write(n.join("Gift/emblemweave.json"), r#"{"title":"Gift"}"#).unwrap();
        let p = prepare_dir(
            &n,
            None,
            Info {
                title: "Gift".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish_update_into(&p, 0, &old, &root.join("bin")).unwrap();
        let f = mods.join("Gift");
        let names = entries(&f);
        let extra = names
            .iter()
            .find(|n| n.eq_ignore_ascii_case("charloader"))
            .expect("the extra folder");
        assert_eq!(
            names
                .iter()
                .filter(|n| n.eq_ignore_ascii_case("charloader"))
                .count(),
            1,
            "{names:?}"
        );
        assert!(
            f.join(extra).join("cache").is_dir(),
            "the empty old folder is kept"
        );
        assert!(f.join(extra).join("new.bin").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// An extra that is a file in the old copy and a folder in the new one cannot be merged
    /// silently: the update fails before the old copy is moved aside.
    #[test]
    fn an_update_stops_when_an_extra_changes_between_file_and_folder() {
        let root = temp("extraconflict");
        let mods = root.join("mods");
        let a = root.join("a");
        write(&a.join("Gift/romfs/Msg/a"));
        write(&a.join("Gift/data"));
        std::fs::write(a.join("Gift/emblemweave.json"), r#"{"title":"Gift"}"#).unwrap();
        install_from(
            &a,
            &mods,
            &Info {
                title: "Gift".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let old = list(&mods).remove(0);
        let n = root.join("n");
        write(&n.join("Gift/romfs/Msg/a"));
        write(&n.join("Gift/data/new.bin"));
        std::fs::write(n.join("Gift/emblemweave.json"), r#"{"title":"Gift"}"#).unwrap();
        let p = prepare_dir(
            &n,
            None,
            Info {
                title: "Gift".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let e = finish_update_into(&p, 0, &old, &root.join("bin")).unwrap_err();
        assert!(e.contains("folder where the old copy has a file"), "{e}");
        let f = mods.join("Gift");
        assert!(
            f.join("data").is_file() && !f.join("data/new.bin").exists(),
            "the old copy is still in place"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Builds of a mod for different platforms exclude each other: of several
    /// picked only the recommended one is switched on, or the first picked
    /// when the recommended one is not among them. Optional parts of one mod
    /// are all switched on.
    #[test]
    fn platform_builds_switch_on_one_optional_parts_all() {
        for l in [
            "Switch",
            "Emulators",
            "Obelisk",
            "PC",
            "Switch (LayeredFS)",
            "Obelisk Chamber (PC recomp)",
            "Yuzu / Ryujinx",
            "Windows",
        ] {
            assert!(platform_label(l), "{l}");
        }
        for l in [
            "main",
            "Light",
            "Dark theme",
            "Extra portraits",
            "Optional voice pack",
        ] {
            assert!(!platform_label(l), "{l}");
        }
        let root = temp("parts");
        let mods = root.join("mods");
        let gift = root.join("gift");
        write(&gift.join("Emulators/romfs/Msg/a"));
        write(&gift.join("Obelisk Chamber (PC recomp)/romfs/Msg/a"));
        write(&gift.join("Switch/romfs/Msg/a"));
        let p = prepare_dir(
            &gift,
            None,
            Info {
                title: "Gift".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(p.platform_builds());
        let at = |l: &str| p.choices.iter().position(|c| c.label == l).unwrap();
        let (emu, obelisk, switch) = (
            at("Emulators"),
            at("Obelisk Chamber (PC recomp)"),
            at("Switch"),
        );
        assert_eq!(p.recommended(), obelisk);
        let mut all = vec![emu, obelisk, switch];
        all.sort();
        let r = finish(&p, &all, &mods).unwrap();
        assert!(!r.parts);
        assert_eq!(
            r.mods[0], "Gift - Obelisk Chamber (PC recomp)",
            "the one switched on is named first: {r:?}"
        );
        let on: Vec<String> = list(&mods)
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.name)
            .collect();
        assert_eq!(
            on,
            vec!["Gift - Obelisk Chamber (PC recomp)".to_string()],
            "platform builds: the recommended one on, the rest off"
        );
        assert_eq!(list(&mods).len(), 3);
        // The recommended one not picked: the first picked is on.
        let mods2 = root.join("mods2");
        let mut two = vec![switch, emu];
        two.sort();
        let r = finish(&p, &two, &mods2).unwrap();
        let first = format!("Gift - {}", p.choices[two[0]].label);
        assert_eq!(r.mods[0], first);
        let on: Vec<String> = list(&mods2)
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.name)
            .collect();
        assert_eq!(
            on,
            vec![first],
            "without the recommended one, the first picked on"
        );
        let addon = root.join("addon");
        write(&addon.join("Main/romfs/Msg/a"));
        write(&addon.join("Extra portraits/romfs/Character/b"));
        let p = prepare_dir(
            &addon,
            None,
            Info {
                title: "Addon".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(!p.platform_builds());
        let r = finish(&p, &[0, 1], &mods).unwrap();
        assert!(r.parts);
        let on: Vec<String> = list(&mods)
            .into_iter()
            .filter(|m| m.enabled && m.name.starts_with("Addon"))
            .map(|m| m.name)
            .collect();
        assert_eq!(on.len(), 2, "optional parts are all switched on: {on:?}");
        // One part alone is not reported as parts.
        let r = finish(&p, &[1], &mods).unwrap();
        assert!(!r.parts);
        // One variant alone naming a platform, with files of its own: still a part.
        let pc = root.join("pc");
        write(&pc.join("Main/romfs/Msg/a"));
        write(&pc.join("PC portraits/romfs/Character/b"));
        let p = prepare_dir(
            &pc,
            None,
            Info {
                title: "Portraits".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(!p.platform_builds());
        assert!(!p.exclusive(&[0, 1]));
        let mods3 = root.join("mods3");
        let r = finish(&p, &[0, 1], &mods3).unwrap();
        assert!(r.parts);
        assert_eq!(
            list(&mods3).iter().filter(|m| m.enabled).count(),
            2,
            "disjoint files: both on"
        );
        // Variants that replace the same files exclude each other: one on.
        let theme = root.join("theme");
        write(&theme.join("Light/romfs/Msg/a"));
        // The same file with different content (a light and a dark version of it).
        std::fs::create_dir_all(theme.join("Dark/romfs/Msg")).unwrap();
        std::fs::write(theme.join("Dark/romfs/Msg/a"), "dark").unwrap();
        let p = prepare_dir(
            &theme,
            None,
            Info {
                title: "Theme".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(!p.platform_builds());
        assert!(p.exclusive(&[0, 1]));
        let mods4 = root.join("mods4");
        let r = finish(&p, &[1, 0], &mods4).unwrap();
        assert!(!r.parts);
        let want = format!("Theme - {}", p.choices[p.recommended()].label);
        assert_eq!(r.mods[0], want);
        let on: Vec<String> = list(&mods4)
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.name)
            .collect();
        assert_eq!(
            on,
            vec![want],
            "the same files: the recommended one on, the other off"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Several files picked from one page each go into their own folder:
    /// switched on when their families differ, the second of one family off
    /// (a second copy). The variants of one install share its page and file
    /// and never switch each other off.
    #[test]
    fn several_files_of_one_page_and_their_variants() {
        let root = temp("twofiles");
        let mods = root.join("mods");
        let fetch = |i: usize, dll: &str, file: &str| {
            let d = root.join(format!("dl{i}"));
            write(&d.join("TurnControl/exefs").join(dll));
            let info = Info {
                title: "Turn Control".into(),
                gamebanana_id: Some(742827),
                file_name: file.into(),
                ..Info::default()
            };
            prepare_dir(&d, None, info).unwrap()
        };
        let r = finish(
            &fetch(0, "turn_control.dll", "turncontrol-030-emblemweave.zip"),
            &[0],
            &mods,
        )
        .unwrap();
        assert_eq!(r.off_for, None);
        let r = finish(&fetch(1, "speed_up.dll", "speedup-v1.zip"), &[0], &mods).unwrap();
        assert_eq!(
            r.off_for, None,
            "another family from the same page comes in on: {r:?}"
        );
        let r = finish(
            &fetch(2, "turn_control_emu.dll", "turncontrol-030-emulator.zip"),
            &[0],
            &mods,
        )
        .unwrap();
        assert_eq!(
            r.off_for.as_deref(),
            Some("Turn Control"),
            "the same family again is a second copy: {r:?}"
        );
        let mut l: Vec<(String, bool)> = list(&mods)
            .into_iter()
            .map(|m| (m.name, m.enabled))
            .collect();
        l.sort();
        assert_eq!(
            l,
            vec![
                ("Turn Control".to_string(), true),
                ("Turn Control (2)".to_string(), true),
                ("Turn Control (3)".to_string(), false)
            ]
        );
        // Optional parts of one file, all picked: all on, though they share the page and the file.
        let parts = root.join("parts");
        write(&parts.join("Main/romfs/Msg/a"));
        write(&parts.join("Extra portraits/romfs/Character/b"));
        let info = Info {
            title: "Portraits".into(),
            gamebanana_id: Some(5),
            file_name: "portraits-v1.zip".into(),
            ..Info::default()
        };
        let p = prepare_dir(&parts, None, info).unwrap();
        let r = finish(&p, &[0, 1], &mods).unwrap();
        assert!(r.parts && r.off_for.is_none(), "{r:?}");
        assert_eq!(
            list(&mods)
                .iter()
                .filter(|m| m.enabled && m.name.starts_with("Portraits"))
                .count(),
            2
        );
        // Installed again: a second copy, every part off.
        let r = finish(&p, &[0, 1], &mods).unwrap();
        assert_eq!(
            r.off_for.as_deref().map(|t| t.starts_with("Portraits")),
            Some(true),
            "{r:?}"
        );
        assert_eq!(
            list(&mods)
                .iter()
                .filter(|m| m.enabled && m.name.starts_with("Portraits"))
                .count(),
            2
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Two mods that ship the same file are reported, and switched-off ones
    /// are not counted.
    #[test]
    fn finds_shared_files() {
        let root = temp("conflicts");
        let mods = root.join("mods");
        write(&mods.join("Alpha/romfs/Graphics/hair.bin"));
        write(&mods.join("Alpha/romfs/Msg/story.txt"));
        write(&mods.join("Beta/romfs/Graphics/Hair.bin"));
        write(&mods.join("_Off/romfs/Graphics/hair.bin"));
        let installed = list(&mods);
        let c = conflicts(&installed);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].file, "graphics/hair.bin");
        let mut who = c[0].mods.clone();
        who.sort();
        assert_eq!(who, vec!["Alpha".to_string(), "Beta".to_string()]);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Shared-file conflicts are listed in the order the engine layers the mods
    /// (folder name, ignoring case), not in title order; a mod that lists a path
    /// twice with different spellings is still one mod.
    #[test]
    fn conflicts_follow_folder_order_not_title_order() {
        let root = temp("conflict-order");
        let mods = root.join("mods");
        write(&mods.join("Alpha/romfs/Data/Item.bin"));
        write(&mods.join("beta/romfs/Data/Item.bin"));
        write(&mods.join("Gamma/romfs/Data/Item.bin"));
        std::fs::write(
            mods.join("Alpha/emblemweave.json"),
            serde_json::to_string(&Info {
                title: "Zeta title".into(),
                ..Info::default()
            })
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            mods.join("Gamma/emblemweave.json"),
            serde_json::to_string(&Info {
                title: "Aardvark title".into(),
                ..Info::default()
            })
            .unwrap(),
        )
        .unwrap();
        let installed = list(&mods);
        let c = conflicts(&installed);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].file, "data/item.bin");
        // Engine order is folder order: Alpha, beta, Gamma; titles do not reorder the layers.
        assert_eq!(
            c[0].mods,
            vec![
                "Zeta title".to_string(),
                "beta".to_string(),
                "Aardvark title".to_string()
            ]
        );
        // The launcher's installed list is in the same order; on a case-sensitive file system names that differ only by
        // case also sort by their bytes, never by the order the folder was listed in.
        let names: Vec<String> = list(&mods).into_iter().map(|m| m.name).collect();
        assert_eq!(names, vec!["Alpha", "beta", "Gamma"]);
        #[cfg(not(windows))]
        {
            write(&mods.join("BETA/romfs/Data/Other.bin"));
            let names: Vec<String> = list(&mods).into_iter().map(|m| m.name).collect();
            assert_eq!(names, vec!["Alpha", "BETA", "beta", "Gamma"]);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// A second copy of a mod that is on, by GameBanana id or by a code mod's
    /// DLL name, is installed switched off and says which copy is on; the
    /// Conflicts card lists code mods with the same DLL switched on together.
    #[test]
    fn a_second_copy_of_an_on_mod_comes_in_off() {
        let root = temp("second-copy");
        let mods = root.join("mods");
        write(&mods.join("Turn Control/exefs/turn_control.dll"));
        let info = Info {
            title: "Turn Control".into(),
            gamebanana_id: Some(7),
            ..Info::default()
        };
        std::fs::write(
            mods.join("Turn Control/emblemweave.json"),
            serde_json::to_string(&info).unwrap(),
        )
        .unwrap();
        // The same GameBanana mod, though its DLL has another name.
        let a = root.join("a");
        write(&a.join("TC/exefs/turn_control_v2.dll"));
        let r = install_from(&a, &mods, &info).unwrap();
        assert_eq!(r.off_for.as_deref(), Some("Turn Control"), "{r:?}");
        assert!(mods
            .join("_Turn Control (2)/exefs/turn_control_v2.dll")
            .is_file());
        // Another copy of the same GameBanana mod is named before a code mod that only shares the DLL.
        write(&mods.join("A Local Build/exefs/turn_control_v2.dll"));
        let r = install_from(&a, &mods, &info).unwrap();
        assert_eq!(r.off_for.as_deref(), Some("Turn Control"), "{r:?}");
        std::fs::remove_dir_all(mods.join("A Local Build")).unwrap();
        std::fs::remove_dir_all(mods.join("_Turn Control (3)")).unwrap();
        // A code mod from elsewhere with the same DLL name.
        let b = root.join("b");
        write(&b.join("Copy/exefs/Turn_Control.dll"));
        let r = install_from(
            &b,
            &mods,
            &Info {
                title: "Copy".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(r.off_for.as_deref(), Some("Turn Control"));
        assert!(mods.join("_Copy/exefs/Turn_Control.dll").is_file());
        // Anything else still comes in switched on.
        let c = root.join("c");
        write(&c.join("Other/exefs/other.dll"));
        let r = install_from(
            &c,
            &mods,
            &Info {
                title: "Other".into(),
                gamebanana_id: Some(8),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(r.off_for, None);
        assert!(mods.join("Other/exefs/other.dll").is_file());
        // Nothing clashes while the copies are off; switched on, they do.
        assert!(code_clashes(&list(&mods)).is_empty());
        let copy = list(&mods).into_iter().find(|m| m.name == "Copy").unwrap();
        set_enabled(&copy, true).unwrap();
        let c = code_clashes(&list(&mods));
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].file, "exefs/turn_control.dll");
        let mut who = c[0].mods.clone();
        who.sort();
        assert_eq!(who, vec!["Copy".to_string(), "Turn Control".to_string()]);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A page can hold two mods: a download from the page of a mod that is on
    /// only comes in switched off when it is a copy of the same file family,
    /// or ships a DLL of the same name.
    #[test]
    fn a_second_copy_is_told_apart_by_its_file() {
        let root = temp("second-copy-family");
        let mods = root.join("mods");
        write(&mods.join("Turn Control/exefs/turn_control.dll"));
        let on = Info {
            title: "Turn Control".into(),
            gamebanana_id: Some(7),
            file_name: "turncontrol-v100.zip".into(),
            ..Info::default()
        };
        std::fs::write(
            mods.join("Turn Control/emblemweave.json"),
            serde_json::to_string(&on).unwrap(),
        )
        .unwrap();
        // Same page, another family: a mod of its own, switched on.
        let a = root.join("a");
        write(&a.join("Speed/exefs/speed.dll"));
        let info = Info {
            title: "Speed".into(),
            gamebanana_id: Some(7),
            file_name: "speedup-v1.zip".into(),
            ..Info::default()
        };
        let r = install_from(&a, &mods, &info).unwrap();
        assert_eq!(r.off_for, None, "{r:?}");
        assert!(mods.join("Speed/exefs/speed.dll").is_file());
        // Same page, same family (a newer upload): a second copy, off.
        let b = root.join("b");
        write(&b.join("TC/exefs/turn_control_v2.dll"));
        let info = Info {
            title: "Turn Control".into(),
            gamebanana_id: Some(7),
            file_name: "turncontrol-v110_6e177.zip".into(),
            ..Info::default()
        };
        let r = install_from(&b, &mods, &info).unwrap();
        assert_eq!(r.off_for.as_deref(), Some("Turn Control"), "{r:?}");
        assert!(mods
            .join("_Turn Control (2)/exefs/turn_control_v2.dll")
            .is_file());
        // Same page, another family, but the same DLL: still a copy, off.
        let c = root.join("c");
        write(&c.join("Fork/exefs/Turn_Control.dll"));
        let info = Info {
            title: "Fork".into(),
            gamebanana_id: Some(7),
            file_name: "tcfork-v1.zip".into(),
            ..Info::default()
        };
        let r = install_from(&c, &mods, &info).unwrap();
        assert_eq!(r.off_for.as_deref(), Some("Turn Control"), "{r:?}");
        assert!(mods.join("_Fork/exefs/Turn_Control.dll").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A profile is a whole set: applying it leaves exactly its mods on.
    #[test]
    fn a_profile_switches_the_set_on() {
        let root = temp("profile");
        let mods = root.join("mods");
        write(&mods.join("Alpha/romfs/a.bin"));
        write(&mods.join("_Beta/romfs/b.bin"));
        write(&mods.join("Gamma/romfs/c.bin"));
        let mut installed = list(&mods);
        // A mod removed since the list was read fails; the rest still switch.
        let mut gone = installed[0].clone();
        gone.name = "Aardvark".into();
        gone.path = mods.join("Aardvark");
        installed.insert(0, gone);
        let (changed, failed) = apply_profile(&installed, &["Beta".to_string()]);
        assert_eq!(changed, 3, "Alpha and Gamma off, Beta on");
        assert_eq!(failed.len(), 1, "{failed:?}");
        let after = list(&mods);
        let on = |n: &str| after.iter().find(|m| m.name == n).unwrap().enabled;
        assert!(!on("Alpha"));
        assert!(on("Beta"));
        assert!(!on("Gamma"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A download with one folder per platform offers each as a choice,
    /// named by the folder that differs, with the PC build recommended.
    #[test]
    fn a_download_with_platform_folders_offers_choices() {
        let root = temp("choices");
        let d = root.join("gift");
        write(&d.join("README.txt"));
        write(&d.join("Obelisk Chamber (PC recomp)/mods/GiftGuide/romfs/Msg/EUen/Item.msbt.zst"));
        write(&d.join("Emulators/GiftGuide/romfs/Msg/EUen/Item.msbt.zst"));
        write(&d.join(
            "Switch (LayeredFS)/atmosphere/contents/04007EF01F8AE000/romfs/Msg/EUen/Item.msbt.zst",
        ));
        let p = prepare(
            &d,
            Info {
                title: "Gift Guide".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let mut labels: Vec<&str> = p.choices.iter().map(|c| c.label.as_str()).collect();
        labels.sort();
        assert_eq!(
            labels,
            vec![
                "Emulators",
                "Obelisk Chamber (PC recomp)",
                "Switch (LayeredFS)"
            ]
        );
        assert_eq!(
            p.choices[p.recommended()].label,
            "Obelisk Chamber (PC recomp)"
        );
        let was = |variant: &str, title: &str, installed: u64, file_id: Option<u64>| Info {
            variant: variant.into(),
            title: title.into(),
            installed,
            file_id,
            ..Info::default()
        };
        assert_eq!(
            p.same_variant(&was("obelisk chamber (pc recomp)", "", 1, Some(3))),
            Some(p.recommended())
        );
        assert_eq!(p.same_variant(&was("", "Gift Guide", 0, None)), None);
        // Installed by an older launcher, the variant only in the name.
        assert_eq!(
            p.same_variant(&was(
                "",
                "Gift Guide - Obelisk Chamber (PC recomp)_mods",
                0,
                None
            )),
            Some(p.recommended())
        );
        assert_eq!(
            p.same_variant(&was(
                "",
                "Gift Guide - Obelisk Chamber (PC recomp)_mods",
                5,
                Some(3)
            )),
            None,
            "a recorded install without a variant asks"
        );
        // Skip wrote an install time on an older copy: still matched by its name.
        assert_eq!(
            p.same_variant(&was(
                "",
                "Gift Guide - Obelisk Chamber (PC recomp)_mods",
                5,
                None
            )),
            Some(p.recommended())
        );
        // Only the picked one is installed, and it is on.
        let mods = root.join("mods");
        let r = finish(&p, &[p.recommended()], &mods).unwrap();
        assert_eq!(
            r.mods,
            vec!["Gift Guide - Obelisk Chamber (PC recomp)".to_string()]
        );
        let l = list(&mods);
        assert_eq!(l.len(), 1);
        assert!(l[0].enabled);
        assert_eq!(l[0].info.variant, "Obelisk Chamber (PC recomp)");
        assert!(l[0].installed_at > 0);
        // A single mod needs no name of its own.
        let one = root.join("one");
        write(&one.join("TurnControl/exefs/turn_control.dll"));
        write(&one.join("TurnControl/src/turn_control.cpp"));
        let p = prepare(
            &one,
            Info {
                title: "Turn Control".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(p.choices.len(), 1);
        assert_eq!(p.choices[0].label, "");
        let r = finish(&p, &[0], &mods).unwrap();
        assert_eq!(r.mods, vec!["Turn Control".to_string()]);
        assert!(
            r.exefs_only && !r.mods.is_empty(),
            "a code-only mod is installed"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tar_complaints_about_unreadable_names_are_not_a_failed_unpack() {
        let skip = "tar.exe: Archive entry has empty or unreadable filename ... skipping\r\n";
        let late = "tar.exe: Error exit delayed from previous errors\r\n";
        assert!(only_unreadable_names(&format!("{skip}{skip}{late}")));
        assert!(
            !only_unreadable_names(""),
            "no complaint at all is not this case"
        );
        assert!(!only_unreadable_names(&format!(
            "{skip}tar.exe: Truncated input file (needed 5 bytes, only 0 available)\r\n{late}"
        )));
        assert!(!only_unreadable_names(
            "tar.exe: Error opening archive: Unrecognized archive format\r\n"
        ));
    }

    #[test]
    fn identical_shared_files_do_not_make_parts_exclusive() {
        let root = temp("shared-identical");
        let d = root.join("pack");
        // Two map packs carry the same texture (byte-identical), two skill packs a different file of one name.
        for m in ["MapsA", "MapsB"] {
            std::fs::create_dir_all(d.join(m).join("romfs/Map")).unwrap();
            std::fs::write(d.join(m).join("romfs/Map/tex.bin"), "same").unwrap();
            std::fs::write(d.join(m).join(format!("romfs/Map/{m}.bin")), m).unwrap();
        }
        for m in ["ThemeLight", "ThemeDark"] {
            std::fs::create_dir_all(d.join(m).join("romfs/Layout")).unwrap();
            std::fs::write(d.join(m).join("romfs/Layout/skin.bin"), m).unwrap();
        }
        // Two code mods shipping the same (byte-identical) DLL: both on would load it twice.
        for m in ["CodeA", "CodeB"] {
            std::fs::create_dir_all(d.join(m).join("exefs")).unwrap();
            std::fs::write(d.join(m).join("exefs/hook.dll"), "same").unwrap();
        }
        let p = prepare_dir(
            &d,
            None,
            Info {
                title: "Pack".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let at = |n: &str| p.choices.iter().position(|c| c.label == n).unwrap();
        assert!(
            !p.exclusive(&[at("MapsA"), at("MapsB")]),
            "identical shared files: both can be on"
        );
        assert!(
            p.exclusive(&[at("CodeA"), at("CodeB")]),
            "a shared exefs file stays exclusive even when identical"
        );
        assert!(
            p.exclusive(&[at("ThemeLight"), at("ThemeDark")]),
            "same path, different bytes: they replace each other"
        );
        let mods = root.join("mods");
        let r = finish(&p, &[at("MapsA"), at("MapsB")], &mods).unwrap();
        assert!(r.parts);
        assert!(list(&mods).iter().all(|m| m.enabled));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Write a ZIP with the crate, so the test needs no `tar`.
    fn write_zip_at(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(bytes).unwrap();
        }
        zw.finish().unwrap();
    }

    /// A downloaded `.zip` is read on every platform: Windows' `tar.exe` is
    /// bsdtar, and anywhere else the launcher reads it with the `zip` crate,
    /// because its own `tar` is GNU tar and reads no ZIP.
    #[test]
    fn a_zip_is_read_on_every_platform() {
        let root = temp("zip-read");
        let path = root.join("bigger_bonuses.zip");
        write_zip_at(
            &path,
            &[("Bigger Bonuses/romfs/GameData/Variable.bin", b"a game file")],
        );
        let p = prepare(&path, Info::default()).unwrap();
        assert_eq!(
            p.info.title, "Bigger Bonuses",
            "named by its one top folder"
        );
        assert_eq!(p.choices.len(), 1);
        assert_eq!(p.choices[0].report.summary(), "RomFS: 1 game file");
        p.discard();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A ZIP that names `..` is refused before anything is written, as a `tar`
    /// archive is: the entry would land outside the staging folder.
    #[test]
    fn a_zip_that_points_outside_is_refused() {
        let root = temp("zip-escape");
        let path = root.join("escape.zip");
        write_zip_at(&path, &[("../escape.txt", b"no")]);
        let err = prepare(&path, Info::default()).unwrap_err();
        assert!(err.contains("points outside"), "{err}");
        assert!(!root.join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Skip a fixture test when this build's reader cannot list the archive.
    /// The line goes straight to stderr, because the harness captures `println!`.
    fn skips(fixture: &Path) -> bool {
        if reader_lists(fixture) {
            return false;
        }
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr(),
            "SKIP: this build's tar cannot list {}, so the fixture test cannot run",
            fixture.display()
        );
        true
    }

    /// Write a 7z with the crate, so the test needs no external tool.
    fn write_7z_at(path: &Path, entries: &[(&str, &[u8])]) {
        let mut w = sevenz_rust2::ArchiveWriter::new(std::fs::File::create(path).unwrap()).unwrap();
        for (name, bytes) in entries {
            let entry = sevenz_rust2::ArchiveEntry::new_file(name);
            w.push_archive_entry(entry, Some(std::io::Cursor::new(bytes.to_vec())))
                .unwrap();
        }
        w.finish().unwrap();
    }

    /// A downloaded `.7z` is read on every platform: Windows' `tar.exe` is
    /// bsdtar, and anywhere else the launcher reads it with the crate the
    /// add-on pack reader uses, because its own `tar` reads no 7z.
    #[test]
    fn a_7z_is_read_on_every_platform() {
        let root = temp("7z-read");
        let path = root.join("bigger_bonuses.7z");
        write_7z_at(
            &path,
            &[("Bigger Bonuses/romfs/GameData/Variable.bin", b"a game file")],
        );
        if skips(&path) {
            let _ = std::fs::remove_dir_all(root);
            return;
        }
        let p = prepare(&path, Info::default()).unwrap();
        assert_eq!(
            p.info.title, "Bigger Bonuses",
            "named by its one top folder"
        );
        assert_eq!(p.choices[0].report.summary(), "RomFS: 1 game file");
        p.discard();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A `.7z` that names `..` is refused before anything is written.
    #[test]
    fn a_7z_that_points_outside_is_refused() {
        let root = temp("7z-escape");
        let path = root.join("escape.7z");
        write_7z_at(&path, &[("../escape.txt", b"no")]);
        let err = prepare(&path, Info::default()).unwrap_err();
        assert!(err.contains("points outside"), "{err}");
        assert!(!root.join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A 7z that marks an entry as a symbolic link is refused like a ZIP or
    /// RAR link, before anything is unpacked.
    #[test]
    fn a_7z_link_entry_is_refused() {
        let root = temp("7z-link");
        let path = root.join("link.7z");
        let mut w =
            sevenz_rust2::ArchiveWriter::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut entry = sevenz_rust2::ArchiveEntry::new_file("Mod/romfs/link");
        entry.has_windows_attributes = true;
        entry.windows_attributes = 0x8000 | (0o120777u32 << 16);
        w.push_archive_entry(entry, Some(std::io::Cursor::new(b"/etc/passwd".to_vec())))
            .unwrap();
        w.finish().unwrap();
        let err = prepare(&path, Info::default()).unwrap_err();
        assert!(err.contains("is a link"), "{err}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Archive reads stop at the declared entry size and total cap, even when
    /// an archive declares a size that does not match its data.
    #[test]
    fn archive_writes_stop_at_the_declared_size() {
        use std::io::Write;
        let mut out = Vec::new();
        let mut src = std::io::Cursor::new(vec![b'x'; 64]);
        let err = copy_capped(&mut src, &mut out, 8, "a.bin").unwrap_err();
        assert!(err.contains("larger than its declared size"), "{err}");
        assert_eq!(out.len(), 9, "only one byte past the limit is written");

        let mut out = Vec::new();
        let mut src = std::io::Cursor::new(vec![b'x'; 8]);
        assert_eq!(copy_capped(&mut src, &mut out, 8, "a.bin").unwrap(), 8);

        let total = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let mut writer = BoundedWriter::new(Vec::new(), 4, total.clone(), 8);
        writer.write_all(b"abcd").unwrap();
        let err = writer.write_all(b"e").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(writer.inner.len(), 4);
        assert_eq!(total.get(), 4);
    }

    /// A RAR read through `prepare` from a checked-in fixture, the way the ZIP
    /// and 7z tests work: no RAR writer and no archive from this machine.
    /// `tests/fixtures/mods/rar-small.rar` holds one `romfs/GameData/Variable.bin`
    /// in a top folder. It is packed as RAR 4 and 311 bytes long, and the same
    /// `rar-reader` reader opens it on Windows and on Linux.
    #[test]
    fn a_rar_fixture_is_read_through_prepare() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mods/rar-small.rar");
        if skips(&path) {
            return;
        }
        let p = prepare(&path, Info::default()).unwrap();
        assert_eq!(p.info.title, "Small RAR", "named by its one top folder");
        assert_eq!(p.choices.len(), 1);
        assert_eq!(p.choices[0].report.summary(), "RomFS: 1 game file");
        p.discard();
    }

    /// A RAR that holds a symbolic link is refused before anything is unpacked,
    /// whether it uses a RAR 4 Unix symlink or a RAR 5 redirection. Both
    /// fixtures hold one regular game file first and the link second, so the
    /// reader has to check every header before it starts extraction.
    #[test]
    fn a_rar_link_entry_is_refused_before_extraction() {
        for name in ["rar-link.rar", "rar-redirection.rar"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/mods")
                .join(name);
            let err = prepare(&path, Info::default()).unwrap_err();
            assert!(err.contains(name), "{err}");
            assert!(err.contains("Link Mod"), "{err}");
            assert!(err.contains("is a link"), "{err}");
        }
    }

    /// The guard the two fixture tests use: an archive this build's `tar` cannot
    /// list is reported as unreadable, which is what makes the test say SKIP. A
    /// RAR never asks `tar`, on any system.
    #[test]
    fn a_file_the_reader_cannot_list_is_reported() {
        let root = temp("reader-lists");
        let broken = root.join("broken.tar");
        std::fs::write(&broken, b"not a tar").unwrap();
        assert!(!reader_lists(&broken), "tar cannot list it");
        assert!(
            reader_lists(&root.join("small.rar")),
            "a RAR has its own reader and never asks tar"
        );
        assert!(skips(&broken), "the fixture tests skip on it, with a line");
        let _ = std::fs::remove_dir_all(root);
    }

    /// The one set of checks the ZIP, 7z and RAR readers share: a relative name
    /// without `..`, no more than the entry count and the unpacked size allowed.
    #[test]
    fn entry_checks_refuse_what_every_reader_must() {
        let mut checks = EntryChecks::default();
        assert_eq!(
            checks.check("romfs\\GameData\\Variable.bin", 4).unwrap(),
            Path::new("romfs/GameData/Variable.bin")
        );
        assert!(checks
            .check("/etc/passwd", 1)
            .unwrap_err()
            .contains("absolute path"));
        assert!(checks
            .check("C:/windows/system32", 1)
            .unwrap_err()
            .contains("absolute path"));
        assert!(checks
            .check("romfs/../../outside.bin", 1)
            .unwrap_err()
            .contains("points outside"));
        for bad in [
            "romfs/CON",
            "romfs/NUL.txt",
            "romfs/COM1",
            "romfs/trailing.",
            "romfs/trailing ",
            "romfs/a:b",
            "romfs/a|b",
            "romfs/a?b",
        ] {
            let err = EntryChecks::default().check(bad, 1).unwrap_err();
            assert!(err.contains("Windows cannot use"), "{bad}: {err}");
        }

        let mut size = EntryChecks::default();
        assert!(size.check("a", MAX_ARCHIVE_BYTES).is_ok());
        assert!(size.check("b", 1).unwrap_err().contains("GiB"));

        let mut count = EntryChecks::default();
        for _ in 0..MAX_ARCHIVE_ENTRIES {
            count.check("a", 0).unwrap();
        }
        assert!(count
            .check("b", 0)
            .unwrap_err()
            .contains("more than 60000 files"));
    }

    /// A file named `.rar` reaches the RAR reader and its refusal names the
    /// file, rather than failing with a `tar` complaint about the header.
    #[test]
    fn a_file_that_is_not_a_rar_is_refused_by_name() {
        let root = temp("rar-reader");
        let path = root.join("appearance_editoruniversal_wardrobe.rar");
        std::fs::write(&path, b"Rar!\x1a\x07\x01\x00 not really").unwrap();
        let err = prepare(&path, Info::default()).unwrap_err();
        assert!(
            err.contains("appearance_editoruniversal_wardrobe.rar"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Real archive (RNC_ZIP = the content zip): bsdtar skips its four non-ASCII-named entries and exits 1.
    #[test]
    #[ignore]
    fn unpack_real_rnc_zip() {
        let Ok(zip) = std::env::var("RNC_ZIP") else {
            return;
        };
        let root = temp("rnc-zip");
        unpack(Path::new(&zip), &root.join("u")).unwrap();
        assert!(root.join("u/WEAVECORE_Edelgard_Mod/romfs").is_dir());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Repro of the RNC FortunesWeave Mod Pack 2.6.1 install (set RNC_CONTENT / RNC_RECOMP to the unpacked zips).
    #[test]
    #[ignore]
    fn repro_rnc_pack_install() {
        let (Ok(content), Ok(recomp)) = (std::env::var("RNC_CONTENT"), std::env::var("RNC_RECOMP"))
        else {
            return;
        };
        let root = temp("rnc-repro");
        let mods = root.join("mods");
        for (dir, title, file_name) in [
            (
                &recomp,
                "RNC FortunesWeave Mod Pack - fortunesweave runtimepatcher",
                "weavecore_runtimepatcher_v261_recomp.zip",
            ),
            (
                &content,
                "RNC FortunesWeave Mod Pack - rnc fortunesweave mod pack",
                "rnc_fortunesweave_mod_pack_v261_content_mods.zip",
            ),
        ] {
            let info = Info {
                title: title.into(),
                gamebanana_id: Some(747352),
                file_name: file_name.into(),
                ..Info::default()
            };
            let p = prepare_dir(Path::new(dir), None, info).unwrap();
            println!(
                "{file_name}: {} choice(s), platform_builds={}, recommended={}",
                p.choices.len(),
                p.platform_builds(),
                p.recommended()
            );
            for c in &p.choices {
                println!(
                    "  label={:?} fit={} files={} romfs={} exefs={}",
                    c.label,
                    c.fit,
                    c.files,
                    c.romfs.is_some(),
                    c.exefs.is_some()
                );
            }
            let all: Vec<usize> = (0..p.choices.len()).collect();
            println!("  exclusive(all)={}", p.exclusive(&all));
            let r = finish(&p, &all, &mods).unwrap();
            println!(
                "  installed {:?} parts={} off_for={:?}",
                r.mods, r.parts, r.off_for
            );
        }
        let mut names: Vec<String> = std::fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for n in &names {
            println!("FOLDER {n}");
        }
        // The RuntimePatcher plus all ten content folders, every one switched on
        // (a folder switched off is installed with a leading `_`).
        assert_eq!(names.len(), 11, "{names:?}");
        assert!(names.iter().all(|n| !n.starts_with('_')), "{names:?}");
        assert!(
            names
                .iter()
                .any(|n| n.ends_with("fortunesweave runtimepatcher")),
            "{names:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    fn file(id: u64, name: &str, desc: &str, date: u64, archived: bool) -> GbFile {
        GbFile {
            id,
            name: name.into(),
            description: desc.into(),
            date,
            archived,
            ..GbFile::default()
        }
    }

    /// Old versions and source code are not offered as the download; the
    /// PC build wins over the emulator one.
    #[test]
    fn picks_the_current_pc_download() {
        let f = vec![
            file(
                1,
                "nativeappearance-v300-main-mod.zip",
                "F8 Appearance Editor MAIN MOD - Download this to play",
                300,
                false,
            ),
            file(
                2,
                "appearance_editoruniversal_wardrobe.rar",
                "old version  F8 Appearance Editor MAIN MOD",
                200,
                true,
            ),
            file(
                3,
                "nativeappearance-v300-source-only.zip",
                "SOURCE CODE ONLY — Not required to play.",
                301,
                false,
            ),
        ];
        assert!(f[2].source_only() && !f[0].source_only());
        assert_eq!(pick(&f, ""), Some(0));
        let t = vec![
            file(10, "turncontrol-010-emblemweave.zip", ".dll mod", 100, true),
            file(
                11,
                "turncontrol-010-emulator.zip",
                "atmosphere for emus",
                100,
                false,
            ),
            file(
                12,
                "turncontrol-030-menu-update.zip",
                "for recomps",
                90,
                false,
            ),
        ];
        assert_eq!(pick(&t, ""), Some(2));
        assert_eq!(
            family("pleasenomoreclicking-v200-main-mod.zip"),
            "pleasenomoreclicking"
        );
        assert_eq!(family("quicksave-100_33510.zip"), "quicksave");
        assert_eq!(
            family("rnc_fortunesweave_qol_v130.zip"),
            "rnc_fortunesweave_qol"
        );
        // A page with two mods: the installed one's family decides.
        let two = vec![
            file(
                20,
                "pleasenomoreclicking-v210-main-mod.zip",
                "MAIN MOD",
                500,
                false,
            ),
            file(
                21,
                "manualstacking-v120-main-mod.zip",
                "MAIN MOD",
                600,
                false,
            ),
        ];
        assert_eq!(
            pick(&two, "pleasenomoreclicking-v200-main-mod.zip"),
            Some(0)
        );
        assert_eq!(pick(&two, "manualstacking-v110-main-mod.zip"), Some(1));
        assert_eq!(family("mymod_e61a7.zip"), "mymod");
        assert_eq!(family("mymod_a1b2c.zip"), "mymod");
        // Ordinary words are not platforms.
        assert_eq!(fit("Weapon Switch v2"), 0);
        assert_eq!(fit("NPC portraits"), 0);
        assert_eq!(fit("Dialogue Windows"), 0);
        assert!(
            fit("Switch (LayeredFS)") < 0
                && fit("for recomps") > 0
                && fit("atmosphere for emus") < 0
        );
        // Native Linux prefers Linux/.so builds over Windows/.dll builds;
        // the Windows engine keeps preferring Windows builds.
        assert!(
            fit_for("Gift - Linux.so", true) > fit_for("Gift - Windows.dll", true),
            "native Linux picks the .so build"
        );
        assert!(
            fit_for("Gift - Windows build", false) > fit_for("Gift - Linux build", false),
            "the Windows engine picks the Windows build"
        );
        assert_eq!(fit_for("I am so happy", true), 0);
        assert_eq!(fit_for("solutions", true), 0);
        assert!(!file(
            9,
            "light-source-shadows.zip",
            "Optional add-on, not required to play",
            1,
            false
        )
        .source_only());
        assert!(file(9, "mod-src.zip", "", 1, false).source_only());
    }

    /// Settings travel with an update; code never does.
    #[test]
    fn only_settings_files_are_carried() {
        for keep in [
            "settings.ini",
            "exefs/turn.cfg",
            "native_appearance.settings.favorite-characters",
            "config.json",
            "exefs/x.toml",
        ] {
            assert!(is_settings(keep), "{keep}");
        }
        for skip in [
            "plugin.toml",
            "exefs/plugin.ini",
            "manifest.cfg",
            "exefs/manifest.toml",
            "mod.toml",
            "plugin.json",
            "exefs/config_loader.lua",
            "config.dat",
            "settings.py",
            "exefs/config_menu.dll",
            "exefs/settings_ui.sites",
            "configpatch.ips",
            "README.md",
            "emblemweave.json",
            "manifest.json",
            "names.tsv",
            "LICENSE",
            "settings.ini.new",
            "exefs/turn.cfg.old",
            "config.json.new",
        ] {
            assert!(!is_settings(skip), "{skip}");
        }
    }

    /// The Settings button lists a mod's settings files, each with the new
    /// default an update put beside it, never other copies or manifests.
    #[test]
    fn the_settings_button_lists_only_settings_files() {
        let root = temp("settings-of");
        let m = root.join("M");
        for f in [
            "exefs/settings.ini",
            "exefs/settings.ini.new",
            "exefs/gone.cfg.new",
            "exefs/turn.cfg.old",
            "exefs/m.dll",
            "exefs/plugin.toml",
            "emblemweave.json",
            "manifest.json",
            "romfs/config.ini",
            "src/config.toml",
            "Config.json",
            "README.md",
        ] {
            write(&m.join(f));
        }
        assert_eq!(
            settings_of(&m),
            vec![
                "Config.json".to_string(),
                "exefs/settings.ini".to_string(),
                "exefs/settings.ini.new".to_string()
            ]
        );
        let none = root.join("N");
        write(&none.join("exefs/n.dll"));
        write(&none.join("romfs/GameData/settings.ini"));
        assert!(
            settings_of(&none).is_empty(),
            "no Settings button for a mod without settings files"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A newer upload of the other mod on a shared page is not an update.
    #[test]
    fn an_update_stays_in_its_family() {
        let files = vec![
            file(
                1,
                "pleasenomoreclicking-v200-main-mod.zip",
                "MAIN MOD",
                100,
                false,
            ),
            file(
                2,
                "manualstacking-v120-main-mod.zip",
                "MAIN MOD",
                300,
                false,
            ),
            file(3, "thirdmod-v1.zip", "MAIN MOD", 300, false),
            file(4, "gg-v2-switch.zip", "atmosphere for emus", 400, false),
        ];
        let nmc = installed(Some(1), "pleasenomoreclicking-v200-main-mod.zip", 100, 150);
        assert_eq!(update_for(&nmc, &files), None);
        // Installed before files were recorded on a page with several mods: the user picks.
        let legacy = installed(None, "", 0, 150);
        assert!(update_needs_choice(&legacy, &files));
        assert!(!update_needs_choice(&nmc, &files));
        let only_a = vec![
            file(1, "amod-v1.zip", "", 100, false),
            file(2, "bmod-v1.zip", "", 50, false),
            file(5, "amod-v2.zip", "", 300, false),
        ];
        assert!(
            update_needs_choice(&installed(None, "", 0, 150), &only_a),
            "a legacy copy of B must not take A's upload silently"
        );
        // The installed file was renamed away on a page with two mods.
        let renamed = installed(Some(7), "bmod-old-v1.zip", 100, 150);
        assert!(update_needs_choice(&renamed, &only_a));
        // A main file and an add-on of one family.
        let addon = vec![
            file(1, "mymod-v1-main.zip", "", 100, false),
            file(2, "mymod-v2-main.zip", "", 300, false),
            file(3, "mymod-v2-optional-addon.zip", "", 301, false),
        ];
        assert!(update_needs_choice(
            &installed(Some(1), "mymod-v1-main.zip", 100, 150),
            &addon
        ));
        assert_eq!(file_kind("quicksave-100_33510.zip"), "");
        // One family, one kind: no question.
        let qs = vec![
            file(1, "quicksave-100_6e177.zip", "", 100, true),
            file(2, "quicksave-100_33510.zip", "", 200, false),
        ];
        assert!(!update_needs_choice(
            &installed(Some(1), "quicksave-100_6e177.zip", 100, 150),
            &qs
        ));
        assert!(
            fit("Hotkey for switching units") == 0
                && fit("(Weapon Switch)") == 0
                && fit("New (windowskin") == 0
        );
        assert!(!file(
            9,
            "x.zip",
            "Recompiled from source; only works on PC",
            1,
            false
        )
        .source_only());
        assert_eq!(family("facade_added.zip"), "facade_added");
        // A console build is never offered in place of a PC one.
        let gg = installed(Some(9), "gg-v1.zip", 100, 150);
        assert_eq!(update_for(&gg, &files), None);
    }

    /// A bare RomFS folder with an exefs inside is one mod, its code out of romfs.
    #[test]
    fn a_bare_romfs_folder_keeps_its_exefs_together() {
        let root = temp("bare");
        let d = root.join("d");
        write(&d.join("Mod/GameData/Person.bin"));
        write(&d.join("Mod/exefs/x.dll"));
        let p = prepare(
            &d,
            Info {
                title: "Bare".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(p.choices.len(), 1, "{:?}", p.choices);
        assert_eq!(
            labels(&[
                vec!["a".into(), "x".into()],
                vec!["a".into(), "x".into()],
                vec!["a".into(), "x".into()]
            ])
            .len(),
            3
        );
        let l = labels(&[vec!["x".into()], vec!["x".into()], vec!["x".into()]]);
        assert!(l[0] != l[1] && l[1] != l[2] && l[0] != l[2], "{l:?}");
        let mods = root.join("mods");
        finish(&p, &[0], &mods).unwrap();
        assert!(mods.join("Bare/exefs/x.dll").is_file());
        assert!(!mods.join("Bare/romfs/exefs").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    fn installed(file_id: Option<u64>, file_name: &str, file_date: u64, installed_at: u64) -> Mod {
        Mod {
            path: PathBuf::new(),
            name: "x".into(),
            enabled: true,
            info: Info {
                title: "x".into(),
                file_id,
                file_name: file_name.into(),
                file_date,
                gamebanana_id: Some(1),
                ..Info::default()
            },
            files: 1,
            has_romfs: false,
            has_exefs: true,
            has_code: true,
            has_patches: false,
            plugin: None,
            kind: Kind::Code,
            api: Api::Unknown,
            has_plugin_manifest: false,
            has_mod_manifest: false,
            installed_at,
        }
    }

    /// An update is a newer current upload, even under the same version.
    #[test]
    fn finds_updates() {
        let files = vec![
            file(1, "quicksave-100_6e177.zip", "for recomps only", 100, true),
            file(2, "quicksave-100_33510.zip", "recomps only", 200, false),
        ];
        let old = installed(Some(1), "quicksave-100_6e177.zip", 100, 150);
        assert_eq!(update_for(&old, &files).map(|f| f.id), Some(2));
        let current = installed(Some(2), "quicksave-100_33510.zip", 200, 250);
        assert_eq!(update_for(&current, &files), None);
        // Installed before files were recorded: newer than the install time.
        assert_eq!(
            update_for(&installed(None, "", 0, 150), &files).map(|f| f.id),
            Some(2)
        );
        assert_eq!(update_for(&installed(None, "", 0, 250), &files), None);
        // Skipped.
        let mut skipped = installed(Some(1), "quicksave-100_6e177.zip", 100, 150);
        skipped.info.skip_update = 200;
        assert_eq!(update_for(&skipped, &files), None);
        let mut port = installed(None, "", 0, 150);
        port.info.no_updates = true;
        assert_eq!(update_for(&port, &files), None);
        // Source code uploads are not updates.
        let src = vec![file(
            3,
            "x-v2-source-only.zip",
            "SOURCE CODE ONLY",
            900,
            false,
        )];
        assert_eq!(update_for(&old, &src), None);
    }

    /// An update keeps the folder (and so on/off and the load order), keeps
    /// the user's settings, and moves the old copy aside.
    #[test]
    fn an_update_replaces_in_place_and_keeps_settings() {
        let root = temp("update");
        let mods = root.join("mods");
        write(&mods.join("_Quick Save/exefs/quick_save.dll"));
        std::fs::write(mods.join("_Quick Save/settings.ini"), "slot=3").unwrap();
        std::fs::write(mods.join("_Quick Save/exefs/turn.cfg"), "t=5").unwrap();
        std::fs::write(mods.join("_Quick Save/exefs/quick.ini"), "a=5\n").unwrap();
        write(&mods.join("_Quick Save/exefs/old_only.dll"));
        write_info(
            &mods.join("_Quick Save"),
            &Info {
                title: "Quick Save".into(),
                version: "1.0.0".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let old = list(&mods).remove(0);
        let new = root.join("new");
        std::fs::create_dir_all(new.join("QuickSave/exefs")).unwrap();
        std::fs::write(new.join("QuickSave/exefs/quick_save.dll"), dll_bytes()).unwrap();
        std::fs::write(new.join("QuickSave/settings.ini"), "slot=1").unwrap();
        std::fs::write(new.join("QuickSave/exefs/turn.cfg"), "t=2").unwrap();
        std::fs::write(new.join("QuickSave/exefs/quick.ini"), "a=1\nb=2\n").unwrap();
        let p = prepare_dir(
            &new,
            None,
            Info {
                title: "Quicksave".into(),
                version: "1.0.1".into(),
                file_id: Some(7),
                ..Info::default()
            },
        )
        .unwrap();
        let r = finish_update_into(&p, 0, &old, &root.join("bin")).unwrap();
        let (backup, kept) = r.replaced.clone().unwrap();
        // No record of what 1.0.0 shipped: every settings file is the user's. The .ini 1.0.1 ships too
        // is merged; turn.cfg keeps the user's copy, with the new default beside it.
        assert_eq!(kept, 3);
        assert_eq!(
            r.merged,
            vec![("exefs/quick.ini".to_string(), vec!["b".to_string()])]
        );
        assert_eq!(r.new_beside, vec!["exefs/turn.cfg".to_string()]);
        assert!(
            backup.join("exefs/old_only.dll").is_file(),
            "the old copy is kept aside"
        );
        let l = list(&mods);
        assert_eq!(l.len(), 1);
        assert!(!l[0].enabled, "a switched-off mod stays off");
        assert_eq!(l[0].info.title, "Quick Save", "the installed name stays");
        assert_eq!(l[0].info.version, "1.0.1");
        assert_eq!(l[0].info.file_id, Some(7));
        assert_eq!(
            std::fs::read(mods.join("_Quick Save/exefs/quick_save.dll")).unwrap(),
            dll_bytes()
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("_Quick Save/settings.ini")).unwrap(),
            "slot=3",
            "the user's settings survive"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("_Quick Save/exefs/turn.cfg")).unwrap(),
            "t=5",
            "the user's copy stays"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("_Quick Save/exefs/turn.cfg.new")).unwrap(),
            "t=2",
            "the new default is beside it"
        );
        assert!(!mods.join("_Quick Save/exefs/turn.cfg.old").exists());
        assert_eq!(
            std::fs::read_to_string(mods.join("_Quick Save/exefs/quick.ini")).unwrap(),
            "a=5\nb=2\n",
            "a legacy .ini is merged"
        );
        assert_eq!(
            l[0].info
                .shipped
                .as_ref()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec![
                "exefs/quick.ini".to_string(),
                "exefs/turn.cfg".to_string(),
                "settings.ini".to_string()
            ],
            "the update records what it shipped (settings.ini beside the exefs too)"
        );
        assert!(
            !mods.join("_Quick Save/exefs/old_only.dll").exists(),
            "files the new version dropped go"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// With a record of what the download shipped, an update keeps what the
    /// user changed or the mod wrote, and lets an untouched default go.
    #[test]
    fn an_update_carries_only_changed_or_created_settings() {
        let root = temp("carry");
        let mods = root.join("mods");
        let v1 = root.join("v1");
        std::fs::create_dir_all(v1.join("M/exefs")).unwrap();
        std::fs::write(v1.join("M/exefs/m.dll"), dll_bytes()).unwrap();
        std::fs::write(v1.join("M/exefs/settings.ini"), "a=1").unwrap();
        std::fs::write(v1.join("M/exefs/turn.cfg"), "t=1").unwrap();
        let p = prepare_dir(
            &v1,
            None,
            Info {
                title: "M".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish(&p, &[0], &mods).unwrap();
        let old = list(&mods).remove(0);
        assert_eq!(
            old.info.shipped.as_ref().map(|s| s.len()),
            Some(2),
            "{:?}",
            old.info.shipped
        );
        // The user edits one file and the mod writes another at run time; settings.ini stays as shipped.
        std::fs::write(mods.join("M/exefs/turn.cfg"), "t=9").unwrap();
        std::fs::write(
            mods.join("M/exefs/native_appearance.settings.favorite-characters"),
            "lyn",
        )
        .unwrap();
        let v2 = root.join("v2");
        std::fs::create_dir_all(v2.join("M/exefs")).unwrap();
        std::fs::write(v2.join("M/exefs/m.dll"), dll_bytes()).unwrap();
        std::fs::write(v2.join("M/exefs/settings.ini"), "a=2").unwrap();
        std::fs::write(v2.join("M/exefs/turn.cfg"), "t=2").unwrap();
        let p = prepare_dir(
            &v2,
            None,
            Info {
                title: "M".into(),
                version: "2".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let r = finish_update_into(&p, 0, &old, &root.join("bin")).unwrap();
        assert_eq!(r.replaced.as_ref().unwrap().1, 2);
        assert_eq!(
            r.new_beside,
            vec!["exefs/turn.cfg".to_string()],
            "the changed file the new version ships differently"
        );
        assert!(r.merged.is_empty());
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/settings.ini")).unwrap(),
            "a=2",
            "an untouched default gives way to the new one"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/turn.cfg")).unwrap(),
            "t=9",
            "the user's edit is carried"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/turn.cfg.new")).unwrap(),
            "t=2",
            "with the new default beside it"
        );
        assert!(
            !mods.join("M/exefs/settings.ini.new").exists(),
            "an untouched default has nothing beside it"
        );
        assert_eq!(
            std::fs::read_to_string(
                mods.join("M/exefs/native_appearance.settings.favorite-characters")
            )
            .unwrap(),
            "lyn",
            "a file made at run time is carried"
        );
        assert!(!mods.join("M/exefs/settings.ini.old").exists());
        let now = list(&mods).remove(0);
        assert_eq!(
            now.info
                .shipped
                .as_ref()
                .and_then(|s| s.get("exefs/settings.ini")),
            sha256_file(&v2.join("M/exefs/settings.ini")).as_ref(),
            "the record is the new download's"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A download that shipped no settings files still records that (an empty
    /// record, not none): a settings.ini the mod wrote at run time is the
    /// user's, kept over the one the next version ships.
    #[test]
    fn an_empty_record_still_counts_as_a_record() {
        let root = temp("empty-record");
        let mods = root.join("mods");
        let v1 = root.join("v1");
        write(&v1.join("M/exefs/m.dll"));
        let p = prepare_dir(
            &v1,
            None,
            Info {
                title: "M".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish(&p, &[0], &mods).unwrap();
        let old = list(&mods).remove(0);
        assert_eq!(
            old.info.shipped,
            Some(Default::default()),
            "an empty record is written"
        );
        std::fs::write(mods.join("M/exefs/settings.ini"), "mine").unwrap();
        let v2 = root.join("v2");
        write(&v2.join("M/exefs/m.dll"));
        std::fs::write(v2.join("M/exefs/settings.ini"), "default").unwrap();
        let p = prepare_dir(
            &v2,
            None,
            Info {
                title: "M".into(),
                version: "2".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let r = finish_update_into(&p, 0, &old, &root.join("bin")).unwrap();
        assert_eq!(r.replaced.as_ref().unwrap().1, 1);
        assert!(
            r.merged.is_empty() && r.new_beside.is_empty() && r.dropped.is_empty(),
            "{r:?}"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/settings.ini")).unwrap(),
            "mine",
            "no key to add: the user's file as it was"
        );
        assert!(
            !mods.join("M/exefs/settings.ini.old").exists()
                && !mods.join("M/exefs/settings.ini.new").exists()
        );
        // Nothing of the update is left beside the mod, and a failed one leaves nothing either.
        assert_eq!(std::fs::read_dir(&mods).unwrap().count(), 1);
        let mut gone = list(&mods).remove(0);
        gone.name = "Elsewhere".into();
        gone.path = mods.join("Elsewhere");
        assert!(finish_update_into(&p, 0, &gone, &root.join("bin")).is_err());
        assert_eq!(
            std::fs::read_dir(&mods).unwrap().count(),
            1,
            "no .partial-update folder is left"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// The new version's `.ini` is merged into the user's: their values,
    /// comments, order and extra keys stay, new keys and sections are added.
    #[test]
    fn an_ini_merge_adds_what_the_new_version_has() {
        let mine = "; my comment\r\ntop=1\r\n[Controls]\r\nHold_Key = F5   ; mine\r\nmy_key=1\r\nold_key=2\r\n[UI]\r\n; ui comment\r\ntheme=dark\r\n";
        let theirs = "top=0\nglob_new=7\n[controls]\nhold_key=F1\nnew_key=3\n[Ui]\ntheme=light\nscale=2\n; Audio settings\n[Audio]\nvolume=5\nvolume=6\n[Empty]\n";
        let (text, added) = merge_ini(mine.as_bytes(), theirs.as_bytes()).unwrap();
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "; my comment\r\ntop=1\r\nglob_new=7\r\n[Controls]\r\nHold_Key = F5   ; mine\r\nmy_key=1\r\nold_key=2\r\nnew_key=3\r\n[UI]\r\n; ui comment\r\ntheme=dark\r\nscale=2\r\n\r\n; Audio settings\r\n[Audio]\r\nvolume=5\r\n\r\n[Empty]\r\n"
        );
        assert_eq!(
            added,
            vec![
                "glob_new",
                "controls/new_key",
                "Ui/scale",
                "Audio/volume",
                "Empty"
            ]
        );
        // Nothing new: the user's file, byte for byte.
        let (same, none) =
            merge_ini(mine.as_bytes(), "[CONTROLS]\nHOLD_KEY=1\n".as_bytes()).unwrap();
        assert_eq!((same.as_slice(), none.len()), (mine.as_bytes(), 0));
        // A byte order mark and a missing last line ending stay; a global key goes above the comments over the first section.
        let (text, _) = merge_ini("\u{feff}a=1".as_bytes(), b"a=2\nb=3\n").unwrap();
        assert_eq!(String::from_utf8(text).unwrap(), "\u{feff}a=1\nb=3");
        let (text, _) =
            merge_ini(b"; head\n[S]\nx=1\nodd line\n", b"g=1\n[S]\nx=2\ny=2\n").unwrap();
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "g=1\n; head\n[S]\nx=1\ny=2\nodd line\n"
        );
        // Not UTF-8, or UTF-16: no merge.
        assert!(merge_ini(b"a=\xff\n", b"a=1\nb=2\n").is_none());
        assert!(merge_ini(b"\xff\xfea\x00=\x001\x00", b"a=1\nb=2\n").is_none());
        assert!(merge_ini(b"a=1\n", b"\xfe\xff\x00a").is_none());
    }

    /// Merging keeps the user's byte order mark first and drops the new
    /// file's, keeps each line's own line ending (added lines take the one
    /// most of the file uses), matches section names in any case and brings a
    /// new key's comment lines along.
    #[test]
    fn an_ini_merge_keeps_boms_line_endings_and_comments() {
        let merge = |mine: &str, theirs: &str| {
            merge_ini(mine.as_bytes(), theirs.as_bytes())
                .map(|(t, a)| (String::from_utf8(t).unwrap(), a))
        };
        // The user's byte order mark stays first, above a global key added at the top.
        assert_eq!(
            merge("\u{feff}[S]\nk=1\n", "g=1\n[S]\nk=1\n"),
            Some(("\u{feff}g=1\n[S]\nk=1\n".to_string(), vec!["g".to_string()]))
        );
        // The new file's goes nowhere, whether its first line is a new key or a new section.
        assert_eq!(
            merge("a=1\n", "\u{feff}b=2\na=1\n").unwrap().0,
            "a=1\nb=2\n"
        );
        assert_eq!(
            merge("a=1\n", "\u{feff}[New]\nx=1\n"),
            Some(("a=1\n\n[New]\nx=1\n".to_string(), vec!["New/x".to_string()]))
        );
        assert_eq!(
            merge("\u{feff}a=1\n", "\u{feff}[New]\nx=1\n").unwrap().0,
            "\u{feff}a=1\n\n[New]\nx=1\n"
        );
        assert_eq!(
            merge("\u{feff}[S]\na=1\n", "\u{feff}[S]\na=1\nb=2\n")
                .unwrap()
                .0,
            "\u{feff}[S]\na=1\nb=2\n"
        );
        // Mixed line endings: each line keeps its own, added ones take the most used.
        assert_eq!(
            merge(
                "a=1\r\n[S]\nx=1\r\ny=1\n[T]\r\nz=1\r\n",
                "a=1\nb=2\n[S]\nx=1\nw=2\n[T]\nz=1\n"
            )
            .unwrap()
            .0,
            "a=1\r\nb=2\r\n[S]\nx=1\r\ny=1\nw=2\r\n[T]\r\nz=1\r\n"
        );
        assert_eq!(
            merge("a=1\n[S]\nx=1\r\n", "[S]\nx=1\r\ny=2\r\n").unwrap().0,
            "a=1\n[S]\nx=1\r\ny=2\n"
        );
        // A carriage return alone: not merged (the new default goes beside it).
        assert_eq!(merge("a=1\rb=1\n", "a=1\nc=2\n"), None);
        assert_eq!(merge("a=1\n", "a=1\rc=2\n"), None);
        // Section names in any case, beyond ASCII too; `[]` is no header.
        assert_eq!(
            merge("[Ö]\na=1\n", "[ö]\na=1\nb=2\n"),
            Some(("[Ö]\na=1\nb=2\n".to_string(), vec!["ö/b".to_string()]))
        );
        assert_eq!(
            merge("x=1\n", "[Ö]\na=1\n[ö]\nb=2\n"),
            Some((
                "x=1\n\n[Ö]\na=1\nb=2\n".to_string(),
                vec!["Ö/a".to_string(), "Ö/b".to_string()]
            ))
        );
        assert_eq!(
            merge("[S]\nx=1\n[]\ny=1\n", "z=1\n[S]\nx=1\ny=1\n")
                .unwrap()
                .0,
            "z=1\n[S]\nx=1\n[]\ny=1\n"
        );
        // The comment lines right above a new key come with it; not across a blank line, and not twice.
        assert_eq!(
            merge(
                "[S]\nx=1\n",
                "[S]\nx=1\n; speed, 1 to 4\n; 2 is the default\nspeed=2\nother=1\n"
            )
            .unwrap()
            .0,
            "[S]\nx=1\n; speed, 1 to 4\n; 2 is the default\nspeed=2\nother=1\n"
        );
        assert_eq!(
            merge("[S]\nx=1\n", "[S]\nx=1\n; about x\n\nfar=1\n")
                .unwrap()
                .0,
            "[S]\nx=1\nfar=1\n"
        );
        assert_eq!(
            merge(
                "[S]\n; speed, 1 to 4\nx=1\n",
                "[S]\n; speed, 1 to 4\nspeed=2\nx=1\n"
            )
            .unwrap()
            .0,
            "[S]\n; speed, 1 to 4\nx=1\nspeed=2\n"
        );
        assert_eq!(
            merge("a=1\n[S]\n", "# b help\nb=2\n[S]\n").unwrap().0,
            "a=1\n# b help\nb=2\n[S]\n"
        );
    }

    /// An update merges a changed `.ini`, puts the new default of any other
    /// changed file beside it, and records the new version's shipped files,
    /// so the next update still sees the user's changes.
    #[test]
    fn an_update_merges_ini_and_puts_other_defaults_beside() {
        let root = temp("merge");
        let mods = root.join("mods");
        let version = |n: &str, ini: &str, json: &str| {
            let d = root.join(format!("v{n}"));
            std::fs::create_dir_all(d.join("M/exefs")).unwrap();
            std::fs::write(d.join("M/exefs/m.dll"), dll_bytes()).unwrap();
            std::fs::write(d.join("M/exefs/settings.ini"), ini).unwrap();
            std::fs::write(d.join("M/exefs/config.json"), json).unwrap();
            prepare_dir(
                &d,
                None,
                Info {
                    title: "M".into(),
                    version: n.into(),
                    ..Info::default()
                },
            )
            .unwrap()
        };
        finish(&version("1", "[A]\nk=1\n", "{\"a\":1}"), &[0], &mods).unwrap();
        std::fs::write(mods.join("M/exefs/settings.ini"), "[A]\nk=9\nmy_key=1\n").unwrap();
        std::fs::write(mods.join("M/exefs/config.json"), "{\"a\":5}").unwrap();
        let v2 = version("2", "[A]\nk=1\nnew=2\n[B]\nz=0\n", "{\"a\":2}");
        let r = finish_update_into(&v2, 0, &list(&mods).remove(0), &root.join("bin")).unwrap();
        assert_eq!(r.replaced.as_ref().unwrap().1, 2);
        assert_eq!(
            r.merged,
            vec![(
                "exefs/settings.ini".to_string(),
                vec!["A/new".to_string(), "B/z".to_string()]
            )]
        );
        assert_eq!(r.new_beside, vec!["exefs/config.json".to_string()]);
        let ini = mods.join("M/exefs/settings.ini");
        assert_eq!(
            std::fs::read_to_string(&ini).unwrap(),
            "[A]\nk=9\nmy_key=1\nnew=2\n\n[B]\nz=0\n"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/config.json")).unwrap(),
            "{\"a\":5}"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/config.json.new")).unwrap(),
            "{\"a\":2}"
        );
        let now = list(&mods).remove(0);
        let shipped = now.info.shipped.clone().unwrap();
        assert_eq!(
            shipped.get("exefs/settings.ini"),
            sha256_file(&root.join("v2/M/exefs/settings.ini")).as_ref(),
            "the record is the new download's"
        );
        assert_ne!(
            shipped.get("exefs/settings.ini"),
            sha256_file(&ini).as_ref()
        );
        assert!(
            !shipped.contains_key("exefs/config.json.new"),
            "a .new copy is not a settings file"
        );
        // The same files again: the merged file is still the user's.
        let r = finish_update_into(
            &version("3", "[A]\nk=1\nnew=2\n[B]\nz=0\n", "{\"a\":2}"),
            0,
            &now,
            &root.join("bin"),
        )
        .unwrap();
        assert!(r.merged.is_empty(), "nothing new to add");
        assert_eq!(
            std::fs::read_to_string(&ini).unwrap(),
            "[A]\nk=9\nmy_key=1\nnew=2\n\n[B]\nz=0\n"
        );
        // An .ini that is not UTF-8 is not merged: the new default goes beside it.
        std::fs::write(&ini, b"[A]\nk=\xff\n").unwrap();
        let r = finish_update_into(
            &version("4", "[A]\nk=1\nnew=3\n", "{\"a\":2}"),
            0,
            &list(&mods).remove(0),
            &root.join("bin"),
        )
        .unwrap();
        assert_eq!(
            r.new_beside,
            vec![
                "exefs/config.json".to_string(),
                "exefs/settings.ini".to_string()
            ]
        );
        assert_eq!(std::fs::read(&ini).unwrap(), b"[A]\nk=\xff\n");
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/settings.ini.new")).unwrap(),
            "[A]\nk=1\nnew=3\n"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A mod switched off while its update was being built is not replaced:
    /// the settings came from the folder it had before.
    #[test]
    fn an_update_stops_when_the_mod_was_switched_during_it() {
        let root = temp("switched");
        let mods = root.join("mods");
        let v1 = root.join("v1");
        write(&v1.join("M/exefs/m.dll"));
        let p = prepare_dir(
            &v1,
            None,
            Info {
                title: "M".into(),
                version: "1".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish(&p, &[0], &mods).unwrap();
        let old = list(&mods).remove(0);
        let v2 = root.join("v2");
        write(&v2.join("M/exefs/m.dll"));
        let p = prepare_dir(
            &v2,
            None,
            Info {
                title: "M".into(),
                version: "2".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let (from, to) = (mods.join("M"), mods.join("_M"));
        BEFORE_LOCK
            .with(|h| *h.borrow_mut() = Some(Box::new(move || std::fs::rename(from, to).unwrap())));
        let e = finish_update_into(&p, 0, &old, &root.join("bin")).unwrap_err();
        assert_eq!(e, "M was switched on or off during the update; try again");
        assert!(
            mods.join("_M/exefs/m.dll").is_file(),
            "the switched-off copy stays"
        );
        assert_eq!(
            std::fs::read_dir(&mods).unwrap().count(),
            1,
            "the new copy is cleaned up"
        );
        assert!(!root.join("bin").exists(), "nothing was set aside");
        assert!(still_at(&old, &mods.join("_M")).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A settings file the user changed that the new version no longer ships
    /// is kept, and named apart from the settings carried over.
    #[test]
    fn a_settings_file_the_new_version_dropped_is_named() {
        let root = temp("dropped");
        let mods = root.join("mods");
        let v1 = root.join("v1");
        write(&v1.join("M/exefs/m.dll"));
        std::fs::write(v1.join("M/exefs/turn.cfg"), "t=1").unwrap();
        let p = prepare_dir(
            &v1,
            None,
            Info {
                title: "M".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish(&p, &[0], &mods).unwrap();
        let old = list(&mods).remove(0);
        std::fs::write(mods.join("M/exefs/turn.cfg"), "t=9").unwrap();
        std::fs::write(mods.join("M/exefs/favorites.settings"), "lyn").unwrap();
        let v2 = root.join("v2");
        write(&v2.join("M/exefs/m.dll"));
        std::fs::write(v2.join("M/exefs/turn_control.toml"), "t=2").unwrap();
        let p = prepare_dir(
            &v2,
            None,
            Info {
                title: "M".into(),
                version: "2".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let r = finish_update_into(&p, 0, &old, &root.join("bin")).unwrap();
        assert_eq!(r.dropped, vec!["exefs/turn.cfg".to_string()]);
        assert_eq!(
            r.replaced.as_ref().unwrap().1,
            1,
            "only the file the mod wrote counts as kept settings"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("M/exefs/turn.cfg")).unwrap(),
            "t=9",
            "the user's copy stays in the mod folder"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Emulator LayeredFS packages keep patches in `exefs_patches/` (often one
    /// patchset folder deeper) beside `romfs/`. The pair installs as one mod,
    /// the patches land under `exefs/`, and the patcher inspects them there.
    #[test]
    fn emulator_exefs_patches_layout_installs_and_is_inspected() {
        let root = temp("emulator-patches");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let staged = root.join("staged");
        write(&staged.join("atmosphere/contents/0100ABCDEF123000/romfs/GameData/Test.bin"));
        let patch_rel =
            format!("atmosphere/contents/0100ABCDEF123000/exefs_patches/MyPatch/{id}.pchtxt");
        let patch_path = staged.join(&patch_rel);
        std::fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        std::fs::write(
            &patch_path,
            format!("@nsobid-{id}\n@flag offset_shift 0x100\n1000 AA BB\n"),
        )
        .unwrap();
        let (choices, unusable, patch_only, exefs_only) = analyze(&staged).unwrap();
        assert!(!unusable && !patch_only && !exefs_only, "{choices:?}");
        assert_eq!(choices.len(), 1, "{choices:?}");
        let c = &choices[0];
        assert!(c.romfs.is_some());
        assert!(c
            .exefs
            .as_ref()
            .is_some_and(|p| p.ends_with("exefs_patches")));
        assert!(c.patch_issues.is_empty(), "{:?}", c.patch_issues);
        assert!(c.report.installable(), "{:?}", c.report);

        let mods = root.join("mods");
        let installed = install_from(
            &staged,
            &mods,
            &Info {
                title: "Emu Patch".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(installed.needs_build, "{installed:?}");
        // The patch names a build, not the current one; the install switches it
        // off. Switch the folder on for the enabled-only inspect pass.
        let mut folder = std::fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap();
        if let Some(on) = folder
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix('_'))
            .map(str::to_string)
        {
            let target = folder.with_file_name(on);
            std::fs::rename(&folder, &target).unwrap();
            folder = target;
        }
        assert!(folder.join("romfs/GameData/Test.bin").is_file());
        assert!(folder.join(format!("exefs/MyPatch/{id}.pchtxt")).is_file());
        let listed = list(&mods);
        assert!(listed[0].has_patches, "{:?}", listed[0]);
        assert!(listed[0].enabled);
        let ins = crate::patches::inspect(&mods, Some(id.into()), Some(0x2000));
        assert!(ins.errors().is_empty(), "{:?}", ins.errors());
        assert_eq!(ins.patches.len(), 1, "{:?}", ins.patches);
        assert!(ins.patches[0].file.contains("MyPatch"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A manually installed emulator-layout patch folder is listed and read by
    /// the patcher without being rewritten first.
    #[test]
    fn an_installed_emulator_patch_folder_is_listed_and_inspected() {
        let root = temp("manual-emulator-patches");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let mods = root.join("mods");
        let path = mods.join(format!("Manual Emu/exefs_patches/Set/{id}.ips"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut ips = b"PATCH".to_vec();
        ips.extend_from_slice(&[0x00, 0x01, 0x20, 0x00, 0x02, 0xAA, 0xBB]);
        ips.extend_from_slice(b"EOF");
        std::fs::write(&path, ips).unwrap();
        let listed = list(&mods);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].has_patches, "{:?}", listed[0]);
        assert!(!listed[0].has_code, "patches are not code");
        assert_eq!(exefs_dirs(&listed[0].path).len(), 1);
        let ins = crate::patches::inspect(&mods, Some(id.into()), Some(0x1000));
        assert!(ins.errors().is_empty(), "{:?}", ins.errors());
        assert_eq!(ins.patches.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A `.pchtxt` header names the build the patch targets, so a patch whose file
    /// name does not carry the build ID still installs switched off on another build.
    #[test]
    fn a_pchtxt_header_names_its_patch_mod_build() {
        let root = temp("pchtxt-build");
        let staged = root.join("staged");
        let exefs = staged.join("Patch/exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let other = "1111222233334444555566667777888899990000";
        std::fs::write(
            exefs.join("other.pchtxt"),
            format!("@nsobid-{other}\n@flag offset_shift 0x100\n1000 90\n"),
        )
        .unwrap();
        let (choices, _, _, _) = analyze(&staged).unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].report.build.as_deref(), Some(other));

        std::fs::write(
            exefs.join("current.pchtxt"),
            "@nsobid-DB93B0125F4850601D61C3EDDE012F8EB2ECFE77\n@flag offset_shift 0x100\n1000 90\n",
        )
        .unwrap();
        let (choices, _, _, _) = analyze(&staged).unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(
            choices[0].report.build, None,
            "two builds leave the choice on for the build check"
        );
        assert!(
            choices[0]
                .report
                .notes
                .iter()
                .any(|n| n.contains("several builds")),
            "{:?}",
            choices[0].report.notes
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A 32-digit patch name and its 40-digit `@nsobid` header are the same build.
    #[test]
    fn a_short_named_pchtxt_matches_its_long_header_build() {
        let root = temp("pchtxt-short-name");
        let staged = root.join("staged");
        let exefs = staged.join("Patch/exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let short = "11112222333344445555666677778888";
        let long = format!("{short}99990000");
        std::fs::write(
            exefs.join(format!("{short}.pchtxt")),
            format!("@nsobid-{long}\n@flag offset_shift 0x100\n1000 90\n"),
        )
        .unwrap();
        let (choices, _, _, _) = analyze(&staged).unwrap();
        assert_eq!(choices.len(), 1);
        let build = choices[0]
            .report
            .build
            .as_deref()
            .expect("the filename and header name one build");
        assert!(crate::retranslation::same_build(build, &long));
        assert!(!crate::retranslation::same_build(
            build,
            "DB93B0125F4850601D61C3EDDE012F8EB2ECFE77"
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A malformed patch is shown in the review as a patch problem; the build
    /// still refuses it later, and the mod remains installable for other content.
    #[test]
    fn invalid_patch_is_reported_in_the_review_without_blocking_install() {
        let root = temp("bad-patch");
        let staged = root.join("staged");
        std::fs::create_dir_all(staged.join("exefs")).unwrap();
        std::fs::write(staged.join("exefs/broken.ips"), b"not a patch").unwrap();
        let (choices, _, _, _) = analyze(&staged).unwrap();
        assert_eq!(choices.len(), 1);
        assert!(!choices[0].patch_issues.is_empty(), "{:?}", choices[0]);
        assert!(choices[0].patch_issues[0].contains("broken.ips"));
        let mods = root.join("mods");
        install_from(
            &staged,
            &mods,
            &Info {
                title: "Broken".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(std::fs::read_dir(&mods).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A package with both `exefs/` code and an emulator `exefs_patches/` folder
    /// combines them into one choice; neither half is dropped.
    #[test]
    fn hybrid_romfs_code_and_emulator_patches_install_together() {
        let root = temp("hybrid-patches");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567";
        let staged = root.join("staged");
        write(&staged.join("Hybrid/romfs/GameData/Test.bin"));
        write(&staged.join("Hybrid/exefs/Code.so"));
        let patch = staged.join(format!("Hybrid/exefs_patches/Set/{id}.pchtxt"));
        std::fs::create_dir_all(patch.parent().unwrap()).unwrap();
        std::fs::write(
            &patch,
            format!("@nsobid-{id}\n@flag offset_shift 0x100\nF00 AA BB\n"),
        )
        .unwrap();
        let (choices, unusable, patch_only, exefs_only) = analyze(&staged).unwrap();
        assert!(!unusable && !patch_only && !exefs_only, "{choices:?}");
        assert_eq!(choices.len(), 1, "{choices:?}");
        let c = &choices[0];
        assert!(c.romfs.is_some());
        assert!(c.exefs.as_ref().is_some_and(|p| p.ends_with("exefs")));
        assert_eq!(c.extra_exefs.len(), 1, "{:?}", c.extra_exefs);
        assert!(c.extra_exefs[0].ends_with("exefs_patches"));
        assert!(c.patch_issues.is_empty(), "{:?}", c.patch_issues);
        assert!(
            c.paths.iter().any(|p| p == "exefs/code.so"),
            "{:?}",
            c.paths
        );
        assert!(
            c.paths
                .iter()
                .any(|p| p.starts_with("exefs/set/") && p.ends_with(".pchtxt")),
            "{:?}",
            c.paths
        );
        assert!(c.report.installable(), "{:?}", c.report);

        let mods = root.join("mods");
        let installed = install_from(
            &staged,
            &mods,
            &Info {
                title: "Hybrid".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(installed.needs_build, "{installed:?}");
        let mut folder = std::fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap();
        if let Some(on) = folder
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix('_'))
            .map(str::to_string)
        {
            let target = folder.with_file_name(on);
            std::fs::rename(&folder, &target).unwrap();
            folder = target;
        }
        assert!(folder.join("romfs/GameData/Test.bin").is_file());
        assert!(folder.join("exefs/Code.so").is_file());
        assert!(folder.join(format!("exefs/Set/{id}.pchtxt")).is_file());
        let listed = list(&mods);
        assert!(
            listed[0].has_code && listed[0].has_patches,
            "{:?}",
            listed[0]
        );
        let ins = crate::patches::inspect(&mods, Some(id.into()), Some(0x2000));
        assert!(ins.errors().is_empty(), "{:?}", ins.errors());
        assert_eq!(ins.patches.len(), 1, "{:?}", ins.patches);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A failed install leaves nothing behind, and a folder being built is never listed.
    #[test]
    fn a_failed_install_leaves_nothing() {
        let root = temp("atomic");
        let mods = root.join("mods");
        let d = root.join("d");
        write(&d.join("A/romfs/Msg/a.msbt"));
        let p = prepare_dir(
            &d,
            None,
            Info {
                title: "A".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert!(finish(&p, &[0, 7], &mods).is_err());
        assert_eq!(
            std::fs::read_dir(&mods).unwrap().count(),
            0,
            "no partial or placed folder is left"
        );
        write(&mods.join(".partial-1/romfs/Msg/a.msbt"));
        write(&mods.join("-Off/romfs/Msg/a.msbt"));
        assert_eq!(
            list(&mods)
                .iter()
                .map(|m| m.name.clone())
                .collect::<Vec<_>>(),
            vec!["Off".to_string()]
        );
        assert_eq!(
            free_name(&mods, "Off"),
            "Off (2)",
            "a '-' switched-off mod holds its name"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A junction inside a mod is never followed: a patch or DLL it points at does not count.
    #[cfg(windows)]
    #[test]
    fn links_inside_a_mod_are_not_followed() {
        let root = temp("links");
        write(&root.join("elsewhere").join("x.ips"));
        write(&root.join("elsewhere").join("inner").join("y.dll"));
        let exefs = root.join("M").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let link = |at: &Path, to: &Path| {
            let ok = Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(at)
                .arg(to)
                .output()
                .is_ok_and(|o| o.status.success());
            assert!(ok, "mklink /J {}", at.display());
        };
        link(&exefs.join("sub"), &root.join("elsewhere"));
        assert!(
            !exefs_has_patches(&exefs),
            "a patch behind a junction is not the mod's"
        );
        // A folder that holds only a junction is not a single RomFS subfolder to descend into.
        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        write(&root.join("game").join("Graphics").join("a.bin"));
        link(&bare.join("only"), &root.join("game"));
        assert!(analyze(&bare).is_err(), "{:?}", analyze(&bare));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Old stages and `.partial-…` folders go, unless the launcher that made them still runs.
    #[test]
    fn cleaning_leaves_a_running_launchers_folders() {
        let root = temp("clean");
        for d in [
            "mods-incoming/100-4242-0",
            "mods-incoming/100-777-1",
            "mods/.partial-100-4242-0",
            "mods/.partial-100-777-0",
            "mods/Keep",
        ] {
            write(&root.join(d).join("x"));
        }
        assert_eq!(stage_pid("100-4242-3"), Some(4242));
        assert_eq!(stage_pid(".partial-100-4242-3"), Some(4242));
        assert_eq!(stage_pid(".partial-update-100-4242-3"), Some(4242));
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3 * 24 * 3600);
        clean_in(&root, later, Some(&[4242, 1]), 1);
        assert!(
            root.join("mods-incoming/100-4242-0").is_dir(),
            "a live launcher's waiting download stays"
        );
        assert!(root.join("mods/.partial-100-4242-0").is_dir());
        assert!(
            !root.join("mods-incoming/100-777-1").exists(),
            "a closed launcher's old download goes"
        );
        assert!(!root.join("mods/.partial-100-777-0").exists());
        assert!(root.join("mods/Keep").is_dir());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Without a process list every other launcher's folder is kept; unnamed ones and this launcher's still age out.
    #[test]
    fn cleaning_keeps_other_launchers_folders_when_the_process_list_is_unknown() {
        let root = temp("clean-unknown");
        for d in [
            "mods-incoming/100-4242-0",
            "mods-incoming/100-1-0",
            "mods-incoming/old-download",
            "mods/.partial-100-4242-0",
            "mods/.partial-100-1-0",
            "mods/.partial-x",
            "mods/Keep",
        ] {
            write(&root.join(d).join("x"));
        }
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3 * 24 * 3600);
        clean_in(&root, later, None, 1);
        assert!(
            root.join("mods-incoming/100-4242-0").is_dir(),
            "another launcher's download may still be wanted"
        );
        assert!(root.join("mods/.partial-100-4242-0").is_dir());
        assert!(
            !root.join("mods-incoming/100-1-0").exists(),
            "this launcher's own old folder follows the age rule"
        );
        assert!(!root.join("mods/.partial-100-1-0").exists());
        assert!(
            !root.join("mods-incoming/old-download").exists(),
            "a name without an id follows the age rule"
        );
        assert!(!root.join("mods/.partial-x").exists());
        assert!(root.join("mods/Keep").is_dir());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn folder_names_are_safe_on_windows() {
        assert_eq!(clean_name("CON"), "CON_");
        assert_eq!(clean_name("nul.txt"), "nul_.txt");
        assert_eq!(clean_name("Com3"), "Com3_");
        assert_eq!(clean_name("COM0"), "COM0");
        assert_eq!(clean_name("Console"), "Console");
        let long = format!("{}. x", "a".repeat(79));
        assert_eq!(clean_name(&long), "a".repeat(79));
        assert_eq!(clean_name(" ... "), "mod");
    }

    /// Unknown keys in emblemweave.json survive a rewrite.
    #[test]
    fn write_info_keeps_unknown_keys() {
        let root = temp("info");
        std::fs::write(
            root.join("emblemweave.json"),
            r#"{"title":"T","description":"keep me","skip_update":5}"#,
        )
        .unwrap();
        write_info(
            &root,
            &Info {
                title: "T".into(),
                ..Info::default()
            },
        )
        .unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("emblemweave.json")).unwrap())
                .unwrap();
        assert_eq!(v["description"], "keep me");
        assert!(v.get("skip_update").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reads_gamebanana_links() {
        assert_eq!(gb_id("https://gamebanana.com/mods/738457"), Some(738457));
        assert_eq!(gb_id("gamebanana.com/mods/737235/"), Some(737235));
        assert_eq!(gb_id("737235"), Some(737235));
        assert_eq!(gb_id("https://example.com"), None);
    }

    #[test]
    fn gamebanana_page_details_become_a_readable_card() {
        let page = serde_json::json!({
            "_sName": "NoOutlines",
            "_sText": "<b>Removes Outlines</b>&nbsp;by modifying shaders.<br><br>Back up first.",
            "_sVersion": "2",
            "_sProfileUrl": "https://gamebanana.com/mods/739555",
            "_aSubmitter": {
                "_sName": "pandavova",
                "_sProfileUrl": "https://gamebanana.com/members/2470309"
            },
            "_aPreviewMedia": {
                "_aImages": [{
                    "_sBaseUrl": "https://images.gamebanana.com/img/ss/mods",
                    "_sFile": "full.jpg",
                    "_sFile530": "530-90.jpg"
                }]
            }
        });
        let m = parse_gb_mod(739555, &page).unwrap();
        assert_eq!(m.name, "NoOutlines");
        assert_eq!(m.author, "pandavova");
        assert_eq!(m.author_url, "https://gamebanana.com/members/2470309");
        assert_eq!(
            m.description,
            "Removes Outlines by modifying shaders. Back up first."
        );
        assert_eq!(
            m.thumbnail,
            "https://images.gamebanana.com/img/ss/mods/530-90.jpg"
        );
        assert_eq!(m.images.len(), 1);
    }

    /// Reads real mod pages and downloads (network): what the Mods page
    /// would offer for them.
    #[test]
    #[ignore]
    fn live_gamebanana_choices() {
        for id in [743665u64, 742827, 745602, 743199, 743629, 744008, 739111] {
            let (m, files) = gb_mod(id).unwrap();
            let playable: Vec<&str> = files
                .iter()
                .filter(|f| f.playable())
                .map(|f| f.name.as_str())
                .collect();
            let pick = pick(&files, "").map(|i| files[i].name.clone());
            println!(
                "{id} {}: {} files, current {playable:?}, pick {pick:?}",
                m.name,
                files.len()
            );
            if let Some(name) = pick {
                let f = files.iter().find(|f| f.name == name).unwrap();
                let root = temp(&format!("live-{id}"));
                std::fs::write(root.join("a.zip"), fetch(&f.url).unwrap()).unwrap();
                unpack(&root.join("a.zip"), &root.join("u")).unwrap();
                let p = prepare_dir(
                    &root.join("u"),
                    None,
                    Info {
                        title: m.name.clone(),
                        ..Info::default()
                    },
                )
                .unwrap();
                let labels: Vec<String> = p
                    .choices
                    .iter()
                    .map(|c| format!("{}[fit {}]", c.label, c.fit))
                    .collect();
                println!("    choices {labels:?} recommended {}", p.recommended());
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }

    /// A real update (network): an old Quick Save upload installed, the
    /// newer one found and put in its place with the settings kept.
    #[test]
    #[ignore]
    fn live_gamebanana_update() {
        let root = temp("live-update");
        let mods = root.join("mods");
        let (m, files) = gb_mod(745602).unwrap();
        let old = files
            .iter()
            .filter(|f| f.archived)
            .min_by_key(|f| f.date)
            .unwrap()
            .clone();
        let stage = root.join("stage");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::write(stage.join("a.zip"), fetch(&old.url).unwrap()).unwrap();
        unpack(&stage.join("a.zip"), &stage.join("u")).unwrap();
        let info = Info {
            title: m.name.clone(),
            gamebanana_id: Some(m.id),
            file_id: Some(old.id),
            file_name: old.name.clone(),
            file_date: old.date,
            version: old.version.clone(),
            ..Info::default()
        };
        let p = prepare_dir(&stage.join("u"), None, info).unwrap();
        finish(&p, &[0], &mods).unwrap();
        let installed = list(&mods).remove(0);
        std::fs::write(installed.path.join("settings.ini"), "mine").unwrap();
        let f = update_for(&installed, &files).expect("a newer upload");
        println!("installed {} -> update {}", old.name, f.name);
        let root2 = root.join("stage2");
        std::fs::create_dir_all(&root2).unwrap();
        std::fs::write(root2.join("b.zip"), fetch(&f.url).unwrap()).unwrap();
        unpack(&root2.join("b.zip"), &root2.join("u")).unwrap();
        let info = Info {
            title: m.name.clone(),
            gamebanana_id: Some(m.id),
            file_id: Some(f.id),
            file_name: f.name.clone(),
            file_date: f.date,
            ..Info::default()
        };
        let p = prepare_dir(&root2.join("u"), Some(root2.clone()), info).unwrap();
        let i = p.same_variant(&installed.info).unwrap();
        let r = finish_update_into(&p, i, &installed, &root.join("bin")).unwrap();
        println!("{r:?}");
        let after = list(&mods).remove(0);
        assert_eq!(after.info.file_id, Some(f.id));
        assert_eq!(
            std::fs::read_to_string(after.path.join("settings.ini")).unwrap(),
            "mine"
        );
        assert_eq!(update_for(&after, &files), None);
        let _ = std::fs::remove_dir_all(root);
    }

    /// The reported ultrawide mod (GameBanana 737498) is four `.pchtxt` code
    /// patches, not RomFS content: EmblemWeave must install each pack as a patch
    /// mod that applies when the game is built, not call it an empty folder.
    #[test]
    #[ignore]
    fn live_gamebanana_ultrawide_patch_pack() {
        let root = temp("uw-pack");
        let mods = root.join("mods");
        let (m, files) = gb_mod(737498).unwrap();
        let f = files
            .iter()
            .find(|f| f.name.contains("43-18") && !f.archived)
            .or_else(|| files.iter().find(|f| f.name.contains("43-18")))
            .expect("the 21:9 pack")
            .clone();
        println!("{} file {} ({:?})", m.name, f.name, f.version);
        let p = gb_prepare(&m, &f).unwrap();
        assert_eq!(
            p.choices.len(),
            4,
            "four folders: required, HUD, edges, dialogue"
        );
        let picks: Vec<usize> = (0..p.choices.len()).collect();
        finish(&p, &picks, &mods).unwrap();
        p.discard();
        let l = list(&mods);
        assert_eq!(l.len(), 4);
        for m in &l {
            assert!(m.has_patches, "{} holds only .pchtxt patches", m.name);
            assert!(!m.has_romfs);
            assert_eq!(m.kind, Kind::Patch, "{}: {:?}", m.name, m.kind);
            assert!(m.kind.playable());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// Installs a real mod from GameBanana (network).
    #[test]
    #[ignore]
    fn live_gamebanana_install() {
        let (feed, _) = gb_list(1).unwrap();
        assert!(!feed.is_empty());
        let mods = temp("gb");
        let (m, files) = gb_mod(737235).unwrap();
        println!(
            "{} by {}: {:?}",
            m.name,
            m.author,
            files.iter().map(|f| &f.name).collect::<Vec<_>>()
        );
        let r = gb_install(&m, &files[0], &mods).unwrap();
        println!("{r:?}");
        let l = list(&mods);
        assert!(l[0].has_romfs && l[0].enabled);
        assert_eq!(l[0].info.gamebanana_id, Some(737235));
        let _ = std::fs::remove_dir_all(mods);
    }

    /// Real GameBanana discovery metadata and filtered queries (network).
    #[test]
    #[ignore]
    fn live_gamebanana_discovery_filters() {
        let profile = json(&format!(
            "https://gamebanana.com/apiv11/Game/{GAMEBANANA_GAME}/ProfilePage"
        ))
        .unwrap();
        let meta = parse_gb_meta(GAMEBANANA_GAME, &profile, now()).unwrap();
        assert!(!meta.categories.is_empty(), "game has categories");
        assert!(meta.types.iter().any(|t| t.kind == GbType::Mod));
        let cat = meta
            .categories
            .iter()
            .find(|c| c.item_count > 0)
            .expect("a non-empty category")
            .clone();
        let q = GbQuery {
            category: Some(cat.id),
            sort: GbSort::MostLiked,
            ..GbQuery::default()
        };
        let page = gb_query(&q).unwrap();
        assert!(!page.mods.is_empty());
        assert!(page.mods.iter().all(|m| m.category == cat.name));
        assert_eq!(page.total, Some(cat.item_count as usize));
        println!(
            "{}: {} mods, first {}",
            cat.name,
            page.total.unwrap(),
            page.mods[0].name
        );
        if meta.types.iter().any(|t| t.kind == GbType::Tool) {
            let tools = gb_query(&GbQuery {
                kind: GbType::Tool,
                ..GbQuery::default()
            })
            .unwrap();
            assert!(!tools.mods.is_empty());
            assert!(tools.mods.iter().all(|m| m.kind == "Tool"));
            println!(
                "tools: {}",
                tools.mods.iter().map(|m| &m.name).collect::<Vec<_>>().len()
            );
        }
        let search = GbQuery {
            search: "Playable".into(),
            updated: GbUpdatedWithin::Year,
            sort: GbSort::MostLiked,
            ..GbQuery::default()
        };
        let found = gb_query(&search).unwrap();
        assert!(!found.mods.is_empty());
        assert!(found
            .mods
            .iter()
            .all(|m| m.name.to_lowercase().contains("playable")));
        assert!(found.total.is_some(), "small result set scans completely");
        println!(
            "search+date: total {:?}, first {}",
            found.total, found.mods[0].name
        );
        if let Some(cat) = meta.categories.iter().find(|c| c.subcategory_count > 0) {
            let subs = fetch_gb_subcategories(cat.id).unwrap();
            assert_eq!(subs.len() as u64, cat.subcategory_count);
            println!("{}: {} subcategories", cat.name, subs.len());
        }
    }

    // --- classification ---------------------------------------------------------------------------------------------------------

    /// Every layout the Mods page must tell apart, built with the real folder
    /// shape each mod ships.
    #[test]
    fn classifies_real_package_layouts() {
        let root = temp("kinds");
        let mods = root.join("mods");
        let put = |rel: &str| {
            let p = mods.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            let body: &[u8] = if rel.ends_with(".dll") {
                dll_bytes()
            } else {
                b"x"
            };
            std::fs::write(p, body).unwrap();
        };
        put("RomFS Mod/romfs/GameData/Job.bin");
        put("Code Mod/exefs/quick_save.dll");
        put("Patch Mod/exefs/patches/patch.pchtxt");
        put("Both/romfs/a.bin");
        put("Both/exefs/x.dll");
        put("Manifest Only/plugin.json");
        std::fs::create_dir_all(mods.join("Blank")).unwrap();
        // A nested wrapper folder (the shape an archive with one top folder makes).
        put("Wrapped/Wrapped Mod/romfs/a.bin");

        let l = list(&mods);
        let kind = |n: &str| l.iter().find(|m| m.name == n).unwrap().kind;
        assert_eq!(kind("RomFS Mod"), Kind::RomFs);
        assert_eq!(kind("Code Mod"), Kind::Code);
        assert_eq!(kind("Patch Mod"), Kind::Patch);
        assert_eq!(kind("Both"), Kind::Combined);
        assert_eq!(kind("Manifest Only"), Kind::MetadataOnly);
        assert_eq!(kind("Blank"), Kind::Empty);
        assert_eq!(kind("Wrapped"), Kind::RomFs);
        assert!(l
            .iter()
            .all(|m| m.kind.playable() == !matches!(m.kind, Kind::MetadataOnly | Kind::Empty)));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A download with only notes in it is refused and says why; one whose
    /// `exefs` holds nothing the engine can load is marked unusable instead of
    /// being installed as an empty mod.
    #[test]
    fn refuses_a_download_with_nothing_to_install() {
        let root = temp("incomplete");
        let notes = root.join("Notes");
        std::fs::create_dir_all(notes.join("Ultrawide 3440")).unwrap();
        std::fs::write(notes.join("Ultrawide 3440/read me.txt"), b"hello").unwrap();
        let e = prepare_dir(&notes, None, Info::default()).unwrap_err();
        assert!(e.contains("no romfs folder, patches or game files"), "{e}");

        let exefs = root.join("Exefs");
        std::fs::create_dir_all(exefs.join("exefs")).unwrap();
        std::fs::write(exefs.join("exefs/read me.txt"), b"hello").unwrap();
        let p = prepare_dir(&exefs, None, Info::default()).unwrap();
        assert!(p.unusable_exefs);
        assert!(p.choices.is_empty(), "nothing to offer, not an empty mod");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Mod downloads must use HTTPS; the shared fetch helper refuses plain
    /// HTTP before curl is started.
    #[test]
    fn mod_downloads_refuse_plain_http() {
        let err = fetch_within("http://127.0.0.1:1/mod.zip", 1, 1024).unwrap_err();
        assert!(err.contains("HTTPS"), "{err}");
        let err = fetch_image("http://images.gamebanana.com/img.png").unwrap_err();
        assert!(err.contains("not on a GameBanana host"), "{err}");
    }

    /// An archive's listing is checked before anything is written: a name that would land outside the staging folder, a
    /// link instead of a file, too many entries, or more bytes than a mod can hold.
    #[test]
    fn an_archives_listing_is_checked_before_it_is_unpacked() {
        let ok = "Mod/romfs/Character/CD.bin\nMod/README.md\n";
        let ok_verbose = "-rw-r--r--  0 0 0 10 Jan  1 00:00 Mod/romfs/Character/CD.bin\n-rw-r--r--  0 0 0 90 Jan  1 00:00 Mod/README.md\n";
        assert_eq!(check_listing(ok, ok_verbose), Ok(()));
        for (listing, why) in [
            ("../escape.txt\n", "points outside the folder"),
            ("Mod/../../escape.txt\n", "points outside the folder"),
            ("/etc/passwd\n", "absolute path"),
            ("C:\\Windows\\win.ini\n", "absolute path"),
            ("Mod/CON\n", "Windows cannot use"),
        ] {
            let e = check_listing(listing, "").unwrap_err();
            assert!(e.contains(why), "{listing}: {e}");
        }
        let link = "lrwxrwxrwx  0 0 0 9 Jan  1 00:00 Mod/passwd -> /etc/passwd\n";
        assert!(
            check_listing("Mod/passwd\n", link)
                .unwrap_err()
                .contains("is a link"),
            "a symlink entry is refused"
        );
        let big = format!(
            "-rw-r--r--  0 0 0 {} Jan  1 00:00 big.bin\n",
            MAX_ARCHIVE_BYTES + 1
        );
        assert!(check_listing("big.bin\n", &big)
            .unwrap_err()
            .contains("unpacks to more than"));
        let many = "a\n".repeat(MAX_ARCHIVE_ENTRIES as usize + 1);
        assert!(check_listing(&many, "").unwrap_err().contains("more than"));
    }

    /// The platform's tar: Windows ships bsdtar as `tar.exe`, which writes a zip
    /// from the suffix; Unix has plain `tar` (GNU tar), which writes a .tar.gz.
    fn tar_tool() -> PathBuf {
        if cfg!(windows) {
            system_tool("tar.exe")
        } else {
            PathBuf::from("tar")
        }
    }

    /// An archive with no manifest is named by its one top folder, not by the
    /// download's file name.
    #[test]
    fn an_archive_takes_its_top_folder_for_its_name() {
        let root = temp("archive-name");
        let pack = root.join("Nice Mod");
        std::fs::create_dir_all(pack.join("romfs/Msg")).unwrap();
        std::fs::write(pack.join("romfs/Msg/a.msbt.zst"), b"x").unwrap();
        #[cfg(windows)]
        let archive = root.join("nice-mod-1.2.zip");
        #[cfg(not(windows))]
        let archive = root.join("nice-mod-1.2.tar.gz");
        let mut tar = std::process::Command::new(tar_tool());
        #[cfg(windows)]
        tar.arg("-a");
        #[cfg(not(windows))]
        tar.arg("-z");
        let made = tar
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&root)
            .arg("Nice Mod")
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        let p = prepare(&archive, Info::default()).unwrap();
        assert_eq!(p.info.title, "Nice Mod", "the top folder names the mod");
        let mods = root.join("mods");
        finish(&p, &[0], &mods).unwrap();
        p.discard();
        assert!(mods.join("Nice Mod/romfs/Msg/a.msbt.zst").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A real archive takes the same path a dropped file does: read, listed, unpacked into staging, looked at, installed.
    #[test]
    fn an_archive_on_disk_installs() {
        let root = temp("archive-install");
        let pack = root.join("Portraits");
        std::fs::create_dir_all(pack.join("romfs").join("Character")).unwrap();
        std::fs::write(
            pack.join("romfs").join("Character").join("CD_962d.bin"),
            b"portrait",
        )
        .unwrap();
        std::fs::write(
            pack.join("emblemweave.json"),
            br#"{"title":"Portraits","version":"1.0"}"#,
        )
        .unwrap();
        // Windows' bsdtar writes a zip from the suffix with `-a`; GNU tar on Linux
        // only writes the compressions it knows, so the fixture is a .tar.gz there.
        #[cfg(windows)]
        let archive = root.join("portraits-v1.zip");
        #[cfg(not(windows))]
        let archive = root.join("portraits-v1.tar.gz");
        let mut tar = std::process::Command::new(tar_tool());
        #[cfg(windows)]
        tar.arg("-a");
        #[cfg(not(windows))]
        tar.arg("-z");
        let made = tar
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&root)
            .arg("Portraits")
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        assert_eq!(
            check_archive(&archive),
            Ok(()),
            "a plain archive passes the listing checks"
        );

        let mods = root.join("mods");
        let p = prepare(&archive, Info::default()).unwrap();
        let picks: Vec<usize> = (0..p.choices.len()).collect();
        finish(&p, &picks, &mods).unwrap();
        p.discard();
        let folders: Vec<PathBuf> = std::fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(folders.len(), 1, "one mod folder: {folders:?}");
        assert!(
            folders[0]
                .join("romfs")
                .join("Character")
                .join("CD_962d.bin")
                .is_file(),
            "its RomFS is installed"
        );
        assert!(folders[0].join("emblemweave.json").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A DLL with no manifest still counts as a code mod, and its API is
    /// unknown rather than assumed.
    #[test]
    fn a_bare_dll_is_code_with_an_unknown_api() {
        let root = temp("bare-dll");
        let mods = root.join("mods");
        std::fs::create_dir_all(mods.join("Bare/exefs")).unwrap();
        std::fs::write(mods.join("Bare/exefs/bare.dll"), b"MZ not really a dll").unwrap();
        let m = list(&mods).remove(0);
        assert_eq!(m.kind, Kind::Code);
        assert_eq!(m.api, Api::Unknown);
        assert!(!m.uses_trinity());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The bundled Trinity Core, recognized by the identity its manifest
    /// carries, is a runtime component and not an ordinary content mod.
    #[test]
    fn recognises_the_bundled_trinity_core() {
        let root = temp("trinity-core");
        let mods = root.join("mods");
        let folder = mods.join("TrinityCore");
        std::fs::create_dir_all(folder.join("exefs")).unwrap();
        std::fs::write(folder.join("exefs/Trinity.dll"), b"MZ").unwrap();
        std::fs::write(
            folder.join("plugin.json"),
            r#"{"schema":1,"id":"org.xion.trinity.core","name":"Trinity Core","version":"0.2.0",
                "abi":{"min":1,"max":1},"hosts":["emblemweave"],"capabilities":["nxp.ui"]}"#,
        )
        .unwrap();
        let m = list(&mods).remove(0);
        assert!(m.is_trinity_core());
        assert_eq!(m.kind, Kind::Runtime);
        assert_eq!(m.kind.label(), "Runtime component");
        assert_eq!(m.version(), "0.2.0");
        assert!(!m.uses_trinity(), "the core is not a dependent mod");
        let _ = std::fs::remove_dir_all(root);
    }

    /// A third-party plugin on the NXP layer is told apart from the core, and
    /// from a mod that merely sits in a folder called TrinityCore.
    #[test]
    fn a_third_party_nxp_plugin_is_not_the_core() {
        let root = temp("nxp-mod");
        let mods = root.join("mods");
        let folder = mods.join("Turn Control");
        std::fs::create_dir_all(folder.join("exefs")).unwrap();
        std::fs::write(folder.join("exefs/turn.dll"), b"MZ").unwrap();
        std::fs::write(
            folder.join("plugin.json"),
            r#"{"id":"org.example.turn","name":"Turn Control","version":"2.0.0","abi":{"min":1,"max":2},
                "capabilities":["nxp.settings"],"dependencies":["trinity"]}"#,
        )
        .unwrap();
        let m = list(&mods).remove(0);
        assert!(!m.is_trinity_core());
        assert!(m.uses_trinity());
        assert_eq!(m.api, Api::Trinity);
        assert_eq!(m.kind, Kind::Code);
        // A folder named like the core, with a DLL, but no manifest identity is
        // not the core: the name alone proves nothing.
        let fake = mods.join("TrinityCore");
        std::fs::create_dir_all(fake.join("exefs")).unwrap();
        std::fs::write(fake.join("exefs/Trinity.dll"), b"MZ").unwrap();
        let fake = list(&mods)
            .into_iter()
            .find(|m| m.name == "TrinityCore")
            .unwrap();
        assert!(!fake.is_trinity_core());
        assert_eq!(fake.kind, Kind::Code);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Loading a mod profile never switches the bundled runtime component off.
    #[test]
    fn a_profile_leaves_the_runtime_component_alone() {
        let root = temp("profile-runtime");
        let mods = root.join("mods");
        let core = mods.join("TrinityCore");
        std::fs::create_dir_all(core.join("exefs")).unwrap();
        std::fs::write(core.join("exefs/Trinity.dll"), b"MZ").unwrap();
        std::fs::write(
            core.join("plugin.json"),
            r#"{"id":"org.xion.trinity.core","name":"Trinity Core"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(mods.join("Other/romfs")).unwrap();
        std::fs::write(mods.join("Other/romfs/a.bin"), b"x").unwrap();
        let before = list(&mods);
        assert!(before.iter().any(|m| m.is_trinity_core() && m.enabled));
        // A profile that names only the other mod.
        let (changed, failed) = apply_profile(&before, &["Other".to_string()]);
        assert_eq!((changed, failed.len()), (0, 0));
        let after = list(&mods);
        assert!(
            after.iter().any(|m| m.is_trinity_core() && m.enabled),
            "Trinity Core stays on"
        );
        assert!(after.iter().any(|m| m.name == "Other" && m.enabled));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A DLL's export names are read from its bytes: NxModApi entry points and
    /// nxp interfaces are evidence, not a guess from the file name.
    #[test]
    fn reads_the_api_from_the_dll() {
        assert_eq!(dll_api(b"text nxmod_init more"), (true, false));
        assert_eq!(dll_api(b"nxp.nxmod"), (false, true));
        assert_eq!(dll_api(b"nxmod_init nxp.ui"), (true, true));
        assert_eq!(dll_api(b"MZ nothing here"), (false, false));
    }

    /// Runs real GameBanana downloads through `prepare` + `finish`, the way
    /// the Mods page does. Off unless `EW_MOD_PACKAGES` names a folder of
    /// archives, so a normal test run never depends on downloaded files.
    #[test]
    fn real_packages_install() {
        let Ok(dir) = std::env::var("EW_MOD_PACKAGES") else {
            return;
        };
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")))
            .collect();
        files.sort();
        let root = temp("real-packages");
        let mut ok = 0;
        let mut failed: Vec<(String, String)> = Vec::new();
        for zip in &files {
            let name = zip.file_name().unwrap().to_string_lossy().into_owned();
            let lower = name.to_lowercase();
            if lower.contains("source") || lower.contains("-src") {
                println!("SKIP {name}: source only, the launcher never offers it for install");
                continue;
            }
            let mods = root.join(&name).join("mods");
            let p = match prepare(zip, Info::default()) {
                Ok(p) => p,
                Err(e) => {
                    println!("RESULT {name} FAIL prepare: {e}");
                    failed.push((name, e));
                    continue;
                }
            };
            let all: Vec<usize> = (0..p.choices.len()).collect();
            let picks: Vec<usize> = if all.len() < 2 {
                all
            } else if p.exclusive(&all) {
                vec![p.recommended()]
            } else {
                all
            };
            let labels: Vec<String> = picks
                .iter()
                .map(|&i| format!("{}#{}", p.choices[i].label, p.choices[i].files))
                .collect();
            println!(
                "PREPARE {name}: choices={} picks={labels:?} platform_builds={} patch_only={} exefs_only={} unusable_exefs={}",
                p.choices.len(),
                p.platform_builds(),
                p.patch_only,
                p.exefs_only,
                p.unusable_exefs
            );
            let r = finish(&p, &picks, &mods);
            p.discard();
            match r {
                Ok(inst) => {
                    let names: Vec<String> = inst.mods.clone();
                    let listed: Vec<String> = list(&mods)
                        .into_iter()
                        .map(|m| format!("{}:{}", m.name, if m.enabled { "on" } else { "off" }))
                        .collect();
                    println!(
                        "RESULT {name} OK installed={names:?} listed={listed:?} needs_build={} parts={} off_for={:?}",
                        inst.needs_build, inst.parts, inst.off_for
                    );
                    ok += 1;
                }
                Err(e) => {
                    println!("RESULT {name} FAIL finish: {e}");
                    failed.push((name, e));
                }
            }
        }
        println!("SUMMARY ok={ok} failed={} of {}", failed.len(), files.len());
        let _ = std::fs::remove_dir_all(&root);
        assert!(failed.is_empty(), "failed to install: {failed:?}");
    }

    // --- source-independent import ---------------------------------------------------------------

    /// A patch picked on its own is a package of one part: it installs as a
    /// patch mod, switched on, and asks for a build.
    #[test]
    fn a_patch_file_on_its_own_installs() {
        let root = temp("patch-file");
        let file = root.join("DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips");
        std::fs::write(&file, b"IPS32").unwrap();
        let p = prepare(&file, Info::default()).unwrap();
        assert_eq!(p.choices.len(), 1);
        assert_eq!(p.choices[0].report.kind_label(), "Patch");
        assert_eq!(
            p.choices[0].report.build.as_deref(),
            Some("DB93B0125F4850601D61C3EDDE012F8EB2ECFE77")
        );
        let mods = root.join("mods");
        let r = finish(&p, &[0], &mods).unwrap();
        p.discard();
        assert!(r.patch_only && r.needs_build);
        let l = list(&mods);
        assert_eq!(l.len(), 1);
        assert!(l[0].enabled, "a valid patch is switched on");
        assert_eq!(l[0].kind, Kind::Patch);
        assert!(mods
            .join(&l[0].name)
            .join("exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips")
            .is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A package with game files and a patch is one combined mod: both parts
    /// are installed, and the mod is on.
    #[test]
    fn a_combined_package_installs_both_parts() {
        let root = temp("combined");
        let pack = root.join("Pack");
        std::fs::create_dir_all(pack.join("romfs/Msg")).unwrap();
        std::fs::create_dir_all(pack.join("exefs")).unwrap();
        std::fs::write(pack.join("romfs/Msg/a.msbt.zst"), b"x").unwrap();
        std::fs::write(
            pack.join("exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips"),
            b"IPS32",
        )
        .unwrap();
        let p = prepare(&pack, Info::default()).unwrap();
        assert_eq!(p.choices[0].report.kind_label(), "RomFS + code");
        let mods = root.join("mods");
        let r = finish(&p, &[0], &mods).unwrap();
        assert!(r.needs_build);
        let l = list(&mods);
        assert_eq!(l.len(), 1);
        assert!(l[0].enabled);
        assert_eq!(l[0].kind, Kind::Combined);
        assert!(mods.join(&l[0].name).join("romfs/Msg/a.msbt.zst").is_file());
        assert!(mods
            .join(&l[0].name)
            .join("exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips")
            .is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A folder of notes and a manifest is not a mod: it is refused, not
    /// installed as an empty one.
    #[test]
    fn a_package_with_nothing_installable_is_refused() {
        let root = temp("unknown");
        let pack = root.join("Notes");
        std::fs::create_dir_all(pack.join("docs")).unwrap();
        std::fs::write(pack.join("docs/readme.md"), b"hi").unwrap();
        std::fs::write(pack.join("plugin.json"), b"{}").unwrap();
        assert!(prepare(&pack, Info::default()).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// An arbitrary DLL is not a code mod: without an entry point it is
    /// refused, and the error says why.
    #[test]
    fn a_dll_without_an_entry_point_is_refused() {
        let root = temp("bad-dll");
        let pack = root.join("Tool");
        std::fs::create_dir_all(pack.join("exefs")).unwrap();
        std::fs::write(pack.join("exefs/random.dll"), b"MZ not a mod").unwrap();
        let e = prepare(&pack, Info::default()).unwrap_err();
        assert!(e.contains("no mod entry point"), "{e}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// A native Linux `.so` with an entry point installs as a code mod and is
    /// read back as NxModApi, just like a Windows DLL.
    #[test]
    fn a_so_code_mod_installs_and_is_listed() {
        let root = temp("so-mod");
        let pack = root.join("Native");
        write(&pack.join("exefs/Native.so"));
        let p = prepare(&pack, Info::default()).unwrap();
        assert_eq!(p.choices[0].report.kind_label(), "Code mod");
        let mods = root.join("mods");
        finish(&p, &[0], &mods).unwrap();
        assert!(mods.join("Native/exefs/Native.so").is_file());
        let l = list(&mods);
        assert_eq!(l.len(), 1);
        assert!(l[0].has_code);
        assert_eq!(l[0].api, Api::NxMod);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A `.so` without an entry point is refused, not installed as a code mod.
    #[test]
    fn a_so_without_an_entry_point_is_refused() {
        let root = temp("bad-so");
        let pack = root.join("Tool");
        std::fs::create_dir_all(pack.join("exefs")).unwrap();
        std::fs::write(pack.join("exefs/random.so"), b"\x7fELF not a mod").unwrap();
        let e = prepare(&pack, Info::default()).unwrap_err();
        assert!(e.contains("no mod entry point"), "{e}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// The Linux Trinity layout (`lib/libTrinity.so`) is recognized as a code
    /// mod even though it has no `exefs/` folder.
    #[test]
    fn a_lib_so_mod_is_listed_as_code() {
        let root = temp("lib-so");
        let mods = root.join("mods");
        write(&mods.join("TrinityCore/lib/libTrinity.so"));
        let l = list(&mods);
        assert_eq!(l.len(), 1);
        assert!(l[0].has_code);
        assert_eq!(l[0].api, Api::NxMod);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A package that ships `lib/*.so` installs it under `exefs/`, where the
    /// runtime loads native code mods, and does not duplicate it as an extra.
    #[test]
    fn a_lib_so_package_installs_as_code() {
        let root = temp("lib-package");
        let pack = root.join("Native");
        write(&pack.join("lib/Native.so"));
        let p = prepare(&pack, Info::default()).unwrap();
        assert_eq!(p.choices[0].report.kind_label(), "Code mod");
        let mods = root.join("mods");
        finish(&p, &[0], &mods).unwrap();
        assert!(mods.join("Native/exefs/Native.so").is_file());
        assert!(!mods.join("Native/lib").exists());
        let l = list(&mods);
        assert_eq!(l.len(), 1);
        assert!(l[0].has_code);
        let _ = std::fs::remove_dir_all(root);
    }

    /// An executable beside a valid overlay is listed as unsupported and is
    /// not copied into the mod.
    #[test]
    fn an_executable_in_a_package_is_not_installed() {
        let root = temp("exe");
        let pack = root.join("Pack");
        std::fs::create_dir_all(pack.join("romfs/Msg")).unwrap();
        std::fs::create_dir_all(pack.join("exefs")).unwrap();
        std::fs::write(pack.join("romfs/Msg/a.msbt.zst"), b"x").unwrap();
        std::fs::write(pack.join("exefs/setup.exe"), b"MZ").unwrap();
        let p = prepare(&pack, Info::default()).unwrap();
        assert!(p.choices[0]
            .report
            .unsupported
            .iter()
            .any(|u| u.contains("setup.exe")));
        let mods = root.join("mods");
        finish(&p, &[0], &mods).unwrap();
        let l = list(&mods);
        assert!(!mods.join(&l[0].name).join("exefs/setup.exe").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A package with the name of an installed mod is that mod's update: the
    /// review finds it, and the install replaces the copy instead of adding a
    /// second one.
    #[test]
    fn a_reimport_replaces_the_copy_of_the_same_name() {
        let root = temp("reimport");
        let mods = root.join("mods");
        let v1 = root.join("v1");
        std::fs::create_dir_all(v1.join("romfs/Msg")).unwrap();
        std::fs::write(v1.join("romfs/Msg/a.msbt.zst"), b"one").unwrap();
        let p = prepare_dir(
            &v1,
            None,
            Info {
                title: "Portraits".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish(&p, &[0], &mods).unwrap();
        let old = list(&mods).remove(0);
        let v2 = root.join("v2");
        std::fs::create_dir_all(v2.join("romfs/Msg")).unwrap();
        std::fs::write(v2.join("romfs/Msg/a.msbt.zst"), b"two").unwrap();
        let p = prepare_dir(
            &v2,
            None,
            Info {
                title: "Portraits".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(
            existing_match(&p, std::slice::from_ref(&old)).map(|m| m.name),
            Some("Portraits".to_string())
        );
        finish_update(&p, 0, &old).unwrap();
        let l = list(&mods);
        assert_eq!(l.len(), 1, "no second copy");
        assert_eq!(
            std::fs::read(mods.join(&l[0].name).join("romfs/Msg/a.msbt.zst")).unwrap(),
            b"two"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// The name field decides what a re-import replaces: the same package
    /// renamed to an installed mod's name is that mod's update, and a blank
    /// name matches nothing.
    #[test]
    fn the_edited_name_finds_the_installed_copy() {
        let root = temp("name-match");
        let mods = root.join("mods");
        let a = root.join("a");
        std::fs::create_dir_all(a.join("romfs/Msg")).unwrap();
        std::fs::write(a.join("romfs/Msg/a.msbt.zst"), b"x").unwrap();
        let p = prepare_dir(
            &a,
            None,
            Info {
                title: "Portraits".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish(&p, &[0], &mods).unwrap();
        let installed = list(&mods);
        assert_eq!(
            existing_by_name("portraits", &installed).map(|m| m.name),
            Some("Portraits".to_string())
        );
        assert_eq!(
            existing_by_name("_Portraits", &installed).map(|m| m.name),
            Some("Portraits".to_string())
        );
        assert!(existing_by_name("Something Else", &installed).is_none());
        assert!(existing_by_name("  ", &installed).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The review names the mod whose files a choice would replace.
    #[test]
    fn the_review_names_the_mod_a_choice_would_replace_files_of() {
        let root = temp("shared");
        let mods = root.join("mods");
        let a = root.join("a");
        std::fs::create_dir_all(a.join("romfs/Msg")).unwrap();
        std::fs::write(a.join("romfs/Msg/a.msbt.zst"), b"one").unwrap();
        let p = prepare_dir(
            &a,
            None,
            Info {
                title: "A".into(),
                ..Info::default()
            },
        )
        .unwrap();
        finish(&p, &[0], &mods).unwrap();
        let installed = list(&mods);
        let b = root.join("b");
        std::fs::create_dir_all(b.join("romfs/Msg")).unwrap();
        std::fs::write(b.join("romfs/Msg/a.msbt.zst"), b"two").unwrap();
        std::fs::write(b.join("romfs/Msg/b.msbt.zst"), b"two").unwrap();
        let p = prepare_dir(
            &b,
            None,
            Info {
                title: "B".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(
            shared_with(&p.choices[0], &installed),
            vec![("A".to_string(), 1)]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    fn gb_record(id: u64, name: &str, author: &str, modified: Option<i64>) -> serde_json::Value {
        let mut r = serde_json::json!({
            "_idRow": id,
            "_sModelName": "Mod",
            "_sName": name,
            "_sProfileUrl": format!("https://gamebanana.com/mods/{id}"),
            "_aSubmitter": {
                "_sName": author,
                "_sProfileUrl": format!("https://gamebanana.com/members/{id}")
            },
            "_aRootCategory": {"_sName": "QoL"},
            "_bHasFiles": true,
            "_bWasFeatured": false,
            "_tsDateAdded": 1_700_000_000u64,
        });
        if let Some(ts) = modified {
            r["_tsDateModified"] = serde_json::json!(ts);
        }
        r
    }

    fn gb_index_json(
        total: usize,
        perpage: usize,
        records: Vec<serde_json::Value>,
    ) -> serde_json::Value {
        serde_json::json!({
            "_aMetadata": {"_nRecordCount": total, "_nPerpage": perpage},
            "_aRecords": records,
        })
    }

    #[test]
    fn gamebanana_categories_types_and_changes_come_from_profile_data() {
        let profile = serde_json::json!({
            "_aModRootCategories": [
                {"_idRow": 51069, "_sName": "Other/Misc", "_nItemCount": 46, "_nCategoryCount": 0},
                {"_idRow": 51343, "_sName": "QoL", "_nItemCount": 21, "_nCategoryCount": 2},
                {"_idRow": 0, "_sName": "Bad id"},
                {"_idRow": 77, "_sName": "  "}
            ],
            "_aSections": [
                {"_sModelName": "Tool", "_nItemCount": 2},
                {"_sModelName": "Sound", "_nItemCount": 0},
                {"_sModelName": "Question", "_nItemCount": 9},
                {"_sModelName": "Mod", "_nItemCount": 70}
            ]
        });
        let meta = parse_gb_meta(GAMEBANANA_GAME, &profile, 1234).unwrap();
        assert_eq!(meta.game, GAMEBANANA_GAME);
        assert_eq!(meta.fetched, 1234);
        assert_eq!(
            meta.categories,
            vec![
                GbCategory {
                    id: 51069,
                    name: "Other/Misc".into(),
                    item_count: 46,
                    subcategory_count: 0,
                },
                GbCategory {
                    id: 51343,
                    name: "QoL".into(),
                    item_count: 21,
                    subcategory_count: 2,
                },
            ]
        );
        assert_eq!(
            meta.types,
            vec![
                GbTypeInfo {
                    kind: GbType::Mod,
                    item_count: 70,
                },
                GbTypeInfo {
                    kind: GbType::Tool,
                    item_count: 2,
                },
            ],
            "only Mod and Tool are relevant to this game; Sound has no items and Question is not shown"
        );

        // GameBanana can rename, add or remove categories without a code release.
        let changed = serde_json::json!({
            "_aModRootCategories": [
                {"_idRow": 51343, "_sName": "Quality of Life", "_nItemCount": 25, "_nCategoryCount": 3}
            ],
            "_aSections": [
                {"_sModelName": "Sound", "_nItemCount": 4}
            ]
        });
        let meta2 = parse_gb_meta(GAMEBANANA_GAME, &changed, 5678).unwrap();
        assert_eq!(meta2.categories[0].name, "Quality of Life");
        assert_eq!(meta2.categories[0].item_count, 25);
        assert_eq!(meta2.categories[0].subcategory_count, 3);
        assert_eq!(
            meta2.types,
            vec![
                GbTypeInfo {
                    kind: GbType::Mod,
                    item_count: 25,
                },
                GbTypeInfo {
                    kind: GbType::Sound,
                    item_count: 4,
                },
            ],
            "Tool disappeared from this profile and is not carried over stale"
        );

        // Missing fields are skipped, not filled with guessed labels.
        let sparse = serde_json::json!({
            "_aModRootCategories": [{"_sName": "No id"}, {"_idRow": 9}]
        });
        let sparse = parse_gb_meta(GAMEBANANA_GAME, &sparse, 1).unwrap();
        assert!(sparse.categories.is_empty());
        assert_eq!(sparse.types[0].kind, GbType::Mod);
        assert_eq!(sparse.types[0].item_count, 0);
        let err = parse_gb_meta(
            GAMEBANANA_GAME,
            &serde_json::json!({"_sName": "No metadata"}),
            1,
        )
        .unwrap_err();
        assert!(err.contains("category metadata"), "{err}");
        let api_err = parse_gb_meta(
            GAMEBANANA_GAME,
            &serde_json::json!({"_sErrorCode": "INPUT_ERRORS", "_aErrorData": {"_sErrorMessage": "Bad game"}}),
            1,
        )
        .unwrap_err();
        assert!(
            api_err.contains("INPUT_ERRORS") && api_err.contains("Bad game"),
            "{api_err}"
        );
    }

    #[test]
    fn subcategories_are_read_from_the_category_endpoint_payload() {
        let list = serde_json::json!([
            {"_sName": "Sub A", "_sUrl": "https://gamebanana.com/mods/cats/28367", "_nItemCount": 5},
            {"_idRow": 99, "_sName": "Sub B", "_nItemCount": 2},
            {"_sName": "No id", "_sUrl": "https://gamebanana.com/mods/cats/none"},
            {"_sUrl": "https://gamebanana.com/mods/cats/123"},
            {"_sName": "Sub A duplicate", "_sUrl": "https://gamebanana.com/mods/cats/28367"}
        ]);
        let subs = parse_gb_subcategories(&list).unwrap();
        assert_eq!(
            subs,
            vec![
                GbSubcategory {
                    id: 28367,
                    name: "Sub A".into(),
                    item_count: 5,
                },
                GbSubcategory {
                    id: 99,
                    name: "Sub B".into(),
                    item_count: 2,
                },
            ]
        );
        assert!(parse_gb_subcategories(&serde_json::json!([]))
            .unwrap()
            .is_empty());
        let err = parse_gb_subcategories(&serde_json::json!({
            "_sErrorCode": "NOT_FOUND",
            "_aErrorData": {"_sErrorMessage": "No category"}
        }))
        .unwrap_err();
        assert!(
            err.contains("NOT_FOUND") && err.contains("No category"),
            "{err}"
        );
        assert!(parse_gb_subcategories(&serde_json::json!({"x": 1})).is_err());
    }

    #[test]
    fn index_query_uses_supported_server_aliases_and_filters() {
        let q = GbQuery {
            kind: GbType::Mod,
            page: 2,
            category: Some(51343),
            subcategory: Some(28367),
            search: "ignored by endpoint".into(),
            sort: GbSort::MostLiked,
            updated: GbUpdatedWithin::Any,
            featured: true,
        };
        let url = gb_index_url(&q, 2, 15);
        assert!(url.starts_with("https://gamebanana.com/apiv11/Mod/Index?"));
        assert!(url.contains("_nPage=2&_nPerpage=15&_sSort=Generic_MostLiked"));
        assert!(url.contains("_aFilters%5BGeneric_Game%5D=26274"));
        assert!(url.contains("_aFilters%5BGeneric_Category%5D=28367"));
        assert!(
            !url.contains("51343"),
            "the subcategory replaces the root filter"
        );
        assert!(url.contains("_aFilters%5BGeneric_WasFeatured%5D=true"));
        assert!(!url.contains("ignored"), "search is filtered locally");

        let mut tool = q.clone();
        tool.kind = GbType::Tool;
        let tool_url = gb_index_url(&tool, 1, 15);
        assert!(tool_url.contains("/Tool/Index?"));
        assert!(
            !tool_url.contains("Generic_Category"),
            "tool categories are hidden"
        );

        let aliases: Vec<&str> = GbSort::ALL.iter().map(|s| s.alias()).collect();
        assert_eq!(
            aliases,
            vec![
                "Generic_Newest",
                "Generic_LatestModified",
                "Generic_Oldest",
                "Generic_MostDownloaded",
                "Generic_MostLiked",
                "Generic_MostViewed",
                "Generic_Alphabetically",
                "Generic_ReverseAlphabetically",
            ]
        );
        assert_ne!(
            GbSort::Newest.alias(),
            GbSort::RecentlyUpdated.alias(),
            "uploaded and updated are distinct sorts"
        );
        assert!(!aliases.iter().any(|a| a.contains("OldestModified")));
    }

    #[test]
    fn index_pagination_keeps_filters_and_handles_empty_and_error_results() {
        let fetch = |url: &str| {
            let records = if url.contains("_nPage=2") {
                vec![gb_record(2, "Two", "B", Some(1_800_000_000))]
            } else {
                vec![gb_record(1, "One", "A", Some(1_800_000_000))]
            };
            Ok(gb_index_json(20, 15, records))
        };
        let q = GbQuery {
            page: 2,
            category: Some(51343),
            sort: GbSort::RecentlyUpdated,
            featured: true,
            ..GbQuery::default()
        };
        let page = gb_query_with(&q, 1_800_000_000, fetch).unwrap();
        assert_eq!(page.page, 2);
        assert_eq!(page.mods[0].name, "Two");
        assert_eq!(page.total, Some(20));
        assert!(!page.has_more);
        let urls = format!("{:?}", gb_index_url(&q, 2, 15));
        assert!(urls.contains("_nPage=2") && urls.contains("Generic_Category%5D=51343"));

        let empty = gb_query_with(&GbQuery::default(), 1, |_| {
            Ok(gb_index_json(0, 15, Vec::new()))
        })
        .unwrap();
        assert!(empty.mods.is_empty());
        assert_eq!(empty.total, Some(0));
        assert!(!empty.has_more);
        assert!(empty.notice.is_none());

        let err = gb_query_with(&GbQuery::default(), 1, |_| {
            Ok(serde_json::json!({
                "_sErrorCode": "INPUT_ERRORS",
                "_aErrorData": {"_aFilters": {"_sErrorMessage": "Invalid filter value"}}
            }))
        })
        .unwrap_err();
        assert!(
            err.contains("INPUT_ERRORS") && err.contains("Invalid filter value"),
            "{err}"
        );
        let malformed = gb_query_with(&GbQuery::default(), 1, |_| {
            Ok(serde_json::json!({"unexpected": true}))
        })
        .unwrap_err();
        assert!(malformed.contains("without a result list"), "{malformed}");
        let offline = gb_query_with(&GbQuery::default(), 1, |_| Err("offline".into())).unwrap_err();
        assert_eq!(offline, "offline");
    }

    #[test]
    fn last_updated_filter_uses_modified_time_and_skips_missing_or_invalid_timestamps() {
        let now = 1_800_000_000u64;
        let mut recent = gb_record(1, "Recent", "Alice", Some((now - 3600) as i64));
        recent["_bWasFeatured"] = serde_json::json!(true);
        let mut invalid = gb_record(2, "Invalid", "Bob", None);
        invalid["_tsDateModified"] = serde_json::json!("not-a-number");
        invalid["_tsDateUpdated"] = serde_json::json!(-5);
        invalid["_tsDateAdded"] = serde_json::json!(0);
        let mut fallback = gb_record(3, "Fallback", "Cara", None);
        fallback["_tsDateUpdated"] = serde_json::json!(now - 7200);
        let month = gb_record(4, "Month", "Dan", Some((now - 30 * 86_400 + 60) as i64));
        let mut old = gb_record(5, "Old", "Eve", Some((now - 40 * 86_400) as i64));
        old["_tsDateAdded"] = serde_json::json!(now - 100);
        let missing = gb_record(6, "Missing", "Finn", None);
        let records = vec![recent, invalid, fallback, month, old, missing];
        let parsed = parse_gb_index(&gb_index_json(6, 50, records.clone()), GbType::Mod).unwrap();
        assert_eq!(parsed.mods[0].updated_at, Some(now - 3600));
        assert_eq!(
            parsed.mods[1].updated_at, None,
            "invalid timestamps become missing"
        );
        assert_eq!(parsed.mods[1].submitted_at, None);
        assert_eq!(
            parsed.mods[2].updated_at,
            Some(now - 7200),
            "updated is a fallback"
        );
        assert_eq!(parsed.mods[5].updated_at, None);

        let week = GbQuery {
            updated: GbUpdatedWithin::Week,
            ..GbQuery::default()
        };
        let page =
            gb_query_with(&week, now, |_| Ok(gb_index_json(6, 50, records.clone()))).unwrap();
        assert_eq!(
            page.mods
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Recent", "Fallback"],
            "old modified dates are excluded even when the upload date is recent"
        );
        assert_eq!(page.total, Some(2));
        let month = GbQuery {
            updated: GbUpdatedWithin::Month,
            ..GbQuery::default()
        };
        let page =
            gb_query_with(&month, now, |_| Ok(gb_index_json(6, 50, records.clone()))).unwrap();
        assert_eq!(
            page.mods
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Recent", "Fallback", "Month"]
        );
        assert_eq!(page.total, Some(3));
    }

    #[test]
    fn filter_combinations_scan_pages_and_pagination_preserves_them() {
        let now = 1_800_000_000u64;
        let day = 86_400u64;
        let make = |id: u64, name: &str, author: &str, days_ago: u64, featured: bool| {
            let mut r = gb_record(id, name, author, Some((now - days_ago * day) as i64));
            r["_bWasFeatured"] = serde_json::json!(featured);
            r
        };
        let r1 = make(1, "Fortunes Weave", "Alice", 10, true);
        let r2 = make(2, "Weave Tool", "Bob", 10, false);
        let r3 = make(3, "Another Weave", "Alice", 50, true);
        let r4 = make(4, "Third Weave", "Carol", 10, true);
        let seen = std::sync::Mutex::new(Vec::new());
        let fetch = |url: &str| {
            seen.lock().unwrap().push(url.to_string());
            let records = if url.contains("_nPage=2") {
                vec![r3.clone(), r4.clone()]
            } else {
                vec![r1.clone(), r2.clone()]
            };
            Ok(gb_index_json(4, 2, records))
        };
        let q = GbQuery {
            category: Some(51343),
            search: "weave".into(),
            sort: GbSort::MostLiked,
            updated: GbUpdatedWithin::Month,
            featured: true,
            ..GbQuery::default()
        };
        let page = gb_query_with(&q, now, fetch).unwrap();
        assert_eq!(
            page.mods
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Fortunes Weave", "Third Weave"]
        );
        assert_eq!(page.total, Some(2), "pagination scanned both server pages");
        assert_eq!(page.server_total, Some(4));
        assert!(!page.has_more);
        assert!(page.notice.is_none());
        let urls = seen.into_inner().unwrap();
        assert_eq!(urls.len(), 2);
        for url in &urls {
            assert!(url.contains("_aFilters%5BGeneric_Game%5D=26274"));
            assert!(url.contains("_aFilters%5BGeneric_Category%5D=51343"));
            assert!(url.contains("_sSort=Generic_MostLiked"));
            assert!(url.contains("_aFilters%5BGeneric_WasFeatured%5D=true"));
            assert!(!url.contains("weave"), "search remains local");
        }
        assert!(urls[0].contains("_nPage=1") && urls[1].contains("_nPage=2"));

        let items: Vec<serde_json::Value> = (0..18)
            .map(|i| {
                gb_record(
                    i + 1,
                    &format!("Item {i:02}"),
                    "Tester",
                    Some((now - 60) as i64),
                )
            })
            .collect();
        let mut list_q = GbQuery {
            category: Some(51343),
            search: "item".into(),
            sort: GbSort::MostViewed,
            ..GbQuery::default()
        };
        let p1 = gb_query_with(&list_q, now, |url| {
            assert!(url.contains("_aFilters%5BGeneric_Category%5D=51343"));
            Ok(gb_index_json(18, 50, items.clone()))
        })
        .unwrap();
        assert_eq!(p1.mods.len(), 15);
        assert_eq!(p1.total, Some(18));
        assert!(p1.has_more);
        list_q.page = 2;
        let p2 = gb_query_with(&list_q, now, |url| {
            assert!(url.contains("_aFilters%5BGeneric_Category%5D=51343"));
            Ok(gb_index_json(18, 50, items.clone()))
        })
        .unwrap();
        assert_eq!(p2.mods.len(), 3);
        assert_eq!(p2.mods[0].name, "Item 15");
        assert!(!p2.has_more);
        assert_eq!(p2.total, Some(18));
    }

    #[test]
    fn bounded_local_scan_reports_truncation_instead_of_pretending_it_is_complete() {
        let now = 1_800_000_000u64;
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let fetch = |_url: &str| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let records: Vec<serde_json::Value> = (0..50)
                .map(|i| {
                    gb_record(
                        i + 1,
                        &format!("Recent {i}"),
                        "Tester",
                        Some((now - 60) as i64),
                    )
                })
                .collect();
            Ok(gb_index_json(2000, 50, records))
        };
        let q = GbQuery {
            updated: GbUpdatedWithin::Day,
            ..GbQuery::default()
        };
        let page = gb_query_with(&q, now, fetch).unwrap();
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::Relaxed),
            GB_SCAN_MAX_PAGES as usize,
            "the scan stops at its page cap"
        );
        assert_eq!(page.mods.len(), 15);
        assert_eq!(
            page.total, None,
            "partial scans do not publish an exact count"
        );
        assert_eq!(page.server_total, Some(2000));
        assert!(page.has_more);
        let notice = page.notice.unwrap();
        assert!(notice.contains("scanned the first 1000"), "{notice}");
        assert!(notice.contains("not included"), "{notice}");
    }

    #[test]
    fn listing_rows_handle_missing_and_invalid_metadata() {
        let mut row_without_url = gb_record(10, "No URL", "Author", None);
        row_without_url
            .as_object_mut()
            .unwrap()
            .remove("_sProfileUrl");
        row_without_url
            .as_object_mut()
            .unwrap()
            .remove("_aRootCategory");
        row_without_url["_sModelName"] = serde_json::json!("Tool");
        row_without_url["_nLikeCount"] = serde_json::json!("many");
        row_without_url["_tsDateModified"] = serde_json::json!(0);
        row_without_url["_tsDateAdded"] = serde_json::json!(99_999_999_999_999u64);
        let mut no_files = gb_record(11, "No files", "Author", Some(1_800_000_000));
        no_files["_bHasFiles"] = serde_json::json!(false);
        let no_name = serde_json::json!({"_idRow": 12, "_bHasFiles": true});
        let no_id = serde_json::json!({"_sName": "No id", "_bHasFiles": true});
        let page = parse_gb_index(
            &gb_index_json(4, 50, vec![row_without_url, no_files, no_name, no_id]),
            GbType::Tool,
        )
        .unwrap();
        assert_eq!(page.raw_count, 4);
        assert_eq!(page.mods.len(), 1);
        let m = &page.mods[0];
        assert_eq!(m.id, 10);
        assert_eq!(m.kind, "Tool");
        assert_eq!(m.url, "https://gamebanana.com/tools/10");
        assert_eq!(m.author_url, "https://gamebanana.com/members/10");
        assert_eq!(m.likes, 0);
        assert_eq!(m.category, "");
        assert_eq!(m.updated_at, None);
        assert_eq!(m.submitted_at, None, "out-of-range timestamp is invalid");
        assert!(!m.featured);
    }

    #[test]
    fn category_metadata_cache_reuses_fresh_entries_and_refreshes_changed_structure() {
        let root = temp("gb-meta-cache");
        let path = root.join("gamebanana-meta-cache.json");
        let mut meta = GbMeta {
            game: GAMEBANANA_GAME,
            fetched: 1_000_000,
            categories: vec![GbCategory {
                id: 1,
                name: "Old Name".into(),
                item_count: 5,
                subcategory_count: 2,
            }],
            types: vec![GbTypeInfo {
                kind: GbType::Mod,
                item_count: 5,
            }],
            subcategories: std::collections::BTreeMap::new(),
        };
        remember_meta_at(&path, &meta, true).unwrap();
        remember_subcategories_at(
            &path,
            GAMEBANANA_GAME,
            1,
            &[GbSubcategory {
                id: 10,
                name: "Sub".into(),
                item_count: 2,
            }],
            1_000_000,
        )
        .unwrap();
        let fresh = cached_meta_at(&path, GAMEBANANA_GAME, false, 1_000_000 + 3600).unwrap();
        assert_eq!(fresh.categories[0].name, "Old Name");
        assert!(cached_meta_at(&path, GAMEBANANA_GAME, false, 1_000_000 + GB_META_TTL).is_none());
        assert!(cached_meta_at(&path, GAMEBANANA_GAME, true, 1_000_000 + GB_META_TTL).is_some());
        assert!(
            cached_subcategories_at(&path, GAMEBANANA_GAME, 1, false, 1_000_000 + 3600).is_some()
        );
        assert!(
            cached_subcategories_at(&path, GAMEBANANA_GAME, 1, false, 1_000_000 + GB_META_TTL)
                .is_none()
        );

        // Refresh categories: changed structure replaces the old one and drops
        // subcategory entries because they belong to the old structure.
        meta.fetched = 1_000_000 + GB_META_TTL;
        meta.categories[0].name = "New Name".into();
        meta.categories[0].subcategory_count = 0;
        remember_meta_at(&path, &meta, true).unwrap();
        let refreshed = cached_meta_at(&path, GAMEBANANA_GAME, false, meta.fetched).unwrap();
        assert_eq!(refreshed.categories[0].name, "New Name");
        assert!(refreshed.subcategories.is_empty());
        assert!(cached_subcategories_at(&path, GAMEBANANA_GAME, 1, true, meta.fetched).is_none());

        // A corrupt cache file is ignored, not fatal.
        std::fs::write(&path, "not json").unwrap();
        assert!(cached_meta_at(&path, GAMEBANANA_GAME, true, meta.fetched).is_none());
        remember_meta_at(&path, &meta, true).unwrap();
        assert!(cached_meta_at(&path, GAMEBANANA_GAME, true, meta.fetched).is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A native library for another platform is not "directly compatible":
    /// the prepared package classifies it from detected code, and --preview
    /// prints that class and reason.
    #[test]
    fn prepare_classifies_foreign_code_and_preview_shows_it() {
        let root = temp("manifest-foreign-code");
        let staged = root.join("staged");
        let foreign = if cfg!(windows) {
            "Foreign/exefs/foreign.so"
        } else {
            "Foreign/exefs/foreign.dll"
        };
        write(&staged.join(foreign));
        let p = prepare_dir(
            &staged,
            None,
            Info {
                title: "Foreign Mod".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(p.manifests.len(), 1);
        assert_eq!(p.compatibility.len(), 1);
        assert_eq!(p.manifests[0].origin, crate::modmanifest::Source::Folder);
        assert_eq!(p.manifests[0].name, "Foreign Mod");
        assert_eq!(
            p.compatibility[0].class,
            crate::modmanifest::Class::Incompatible,
            "{:?}",
            p.compatibility[0]
        );
        assert!(
            p.compatibility[0].summary.contains("code libraries target"),
            "{:?}",
            p.compatibility[0]
        );
        let text = crate::preview_text(&p);
        assert!(
            text.contains("Fundamentally incompatible without porting"),
            "{text}"
        );
        assert!(
            text.contains("manifest: Foreign Mod (folder name)"),
            "{text}"
        );
        assert!(text.contains("code libraries target"), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// A manifest beside a g0-data overlay is read at the choice's folder and
    /// the layout adaptation package detection recorded is classified.
    #[test]
    fn prepare_reads_manifest_and_classifies_detected_layout_adaptation() {
        let root = temp("manifest-g0-prep");
        let pkg = root.join("Packed");
        write(&pkg.join("g0-data/GameData/Person.bin"));
        std::fs::write(
            pkg.join("emblemweave.json"),
            r#"{
                "id": "me.example.g0",
                "title": "G0 Manifest",
                "author": "Tester",
                "description": "g0 overlay",
                "target_platform": "any",
                "package_contents": ["romfs"],
                "installation_instructions": "Install it."
            }"#,
        )
        .unwrap();
        let p = prepare_dir(&root, None, Info::default()).unwrap();
        assert_eq!(p.manifests.len(), 1);
        assert_eq!(
            p.manifests[0].origin,
            crate::modmanifest::Source::EmblemWeave
        );
        assert_eq!(p.manifests[0].name, "G0 Manifest");
        assert_eq!(
            p.compatibility[0].class,
            crate::modmanifest::Class::AssetAdaptation,
            "{:?}",
            p.compatibility[0]
        );
        let text = crate::preview_text(&p);
        assert!(
            text.contains("manifest: me.example.g0 (emblemweave.json)"),
            "{text}"
        );
        assert!(text.contains("name: G0 Manifest"), "{text}");
        assert!(
            text.contains("Needs filesystem or asset adaptation"),
            "{text}"
        );
        assert_eq!(
            text.matches("g0-data/ is installed as romfs/").count(),
            1,
            "the summary reason is not printed twice: {text}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Each choice keeps its own manifest and classification; --preview does
    /// not print the first choice's manifest name for the second choice.
    #[test]
    fn prepare_keeps_a_manifest_for_each_choice() {
        let root = temp("manifest-choices");
        for (dir, id, title) in [
            ("Pack/Alpha", "me.alpha", "Alpha Manifest"),
            ("Pack/Beta", "me.beta", "Beta Manifest"),
        ] {
            write(&root.join(dir).join("romfs/a.bin"));
            std::fs::write(
                root.join(dir).join("emblemweave.json"),
                format!(r#"{{"id":"{id}","title":"{title}"}}"#),
            )
            .unwrap();
        }
        let p = prepare_dir(
            &root,
            None,
            Info {
                title: "Pack".into(),
                ..Info::default()
            },
        )
        .unwrap();
        assert_eq!(p.choices.len(), 2);
        assert_eq!(p.manifests.len(), 2);
        assert_eq!(p.compatibility.len(), 2);
        let names: Vec<&str> = p.manifests.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"Alpha Manifest"), "{names:?}");
        assert!(names.contains(&"Beta Manifest"), "{names:?}");
        let text = crate::preview_text(&p);
        assert!(
            text.contains("manifest: Alpha Manifest (emblemweave.json)"),
            "{text}"
        );
        assert!(
            text.contains("manifest: Beta Manifest (emblemweave.json)"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
