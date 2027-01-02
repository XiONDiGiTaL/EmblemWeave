//! Trinity Core updates from the official GitHub release.
//!
//! The launcher already embeds a Trinity payload for first install and repair.
//! This module is the online path: it asks the official Releases API for the
//! latest stable release, downloads the payload the game runtime here can load,
//! verifies the release's `SHA256SUMS`, rejects unsafe archive entries, and
//! stages the new `TrinityCore` folder before replacing the installed one. The
//! previous folder is moved to `mods-removed`, never deleted in place.
//!
//! `[`Payload`]` is the one place that says what the active game runtime installs:
//! the asset suffix (`-windows-x64.zip`, `-linux-x64.tar.gz`), the file inside
//! `TrinityCore` (`exefs/Trinity.dll`, `lib/libTrinity.so`), the kind of file it
//! must be (a PE for the Windows runtime, a 64-bit ELF for the native Linux one)
//! and the archive format. Every step reads it from there: the asset choice, the
//! unpack, the payload check, the checksum, the marker and the install folder.
//! On Linux the active runtime can be native ELF or a Windows engine through
//! Proton, so the payload follows the executable the launcher starts, not the
//! launcher's own build target.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::updater::{self, Asset};

pub const REPO: &str = "XiONDiGiTaL/Trinity";
const API_LATEST: &str = "https://api.github.com/repos/XiONDiGiTaL/Trinity/releases/latest";
const SUM_NAME: &str = "SHA256SUMS";
const META_NAME: &str = "release.json";
const PENDING: &str = ".trinity-pending";
const MARKER_PREFIX: &[u8] = b"TRINITY_CORE:version=";
/// The NXP ABI this EmblemWeave runtime provides to code mods.
pub const HOST_NXP_ABI: u32 = 1;
const CACHE_FILE: &str = "trinity-update-cache.json";
const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 128;
const MARKER: &str = ".emblemweave-trinity.json";

/// What one system installs, in one place: the asset the release carries, the file inside `TrinityCore` that the
/// game runtime loads, the kind of file it must be, and the archive format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Payload {
    /// Ends the release asset name, e.g. `-linux-x64.tar.gz`.
    pub asset_suffix: &'static str,
    /// Where the file sits inside `TrinityCore`, e.g. `lib/libTrinity.so`.
    pub path: &'static str,
    pub kind: FileKind,
    pub archive: ArchiveKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// A code mod the Windows runtime loads: an `MZ` image.
    WindowsPe,
    /// A code mod the native Linux runtime loads: a 64-bit little-endian x86-64 ELF shared object.
    Elf64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    TarGz,
}

pub const WINDOWS_PAYLOAD: Payload = Payload {
    asset_suffix: "-windows-x64.zip",
    path: "exefs/Trinity.dll",
    kind: FileKind::WindowsPe,
    archive: ArchiveKind::Zip,
};

pub const LINUX_PAYLOAD: Payload = Payload {
    asset_suffix: "-linux-x64.tar.gz",
    path: "lib/libTrinity.so",
    kind: FileKind::Elf64,
    archive: ArchiveKind::TarGz,
};

/// The payload for a game backend: `native_linux` is ignored on Windows, where
/// every game runtime is the Windows PE runtime. On Linux a native `weavecore` needs
/// the ELF shared object, while a Windows `weavecore.exe` under Proton, umu-run or
/// Wine needs the PE DLL.
pub fn payload_for(native_linux: bool) -> Payload {
    if cfg!(windows) {
        WINDOWS_PAYLOAD
    } else if native_linux {
        LINUX_PAYLOAD
    } else {
        WINDOWS_PAYLOAD
    }
}

/// The payload the active game backend installs. This follows
/// `engine::native_engine()` (the same choice Play makes), not the launcher OS.
pub fn payload() -> Payload {
    payload_for(crate::engine::native_engine())
}

impl Payload {
    /// The payload file inside a staged or installed `TrinityCore` folder.
    pub fn file(&self, dir: &Path) -> PathBuf {
        dir.join(self.path)
    }

    /// Whether these bytes are the kind of file this system loads, with the reason when they are not.
    pub fn check(&self, bytes: &[u8]) -> Result<(), String> {
        match self.kind {
            FileKind::WindowsPe => {
                if bytes.len() < 0x40 || &bytes[..2] != b"MZ" {
                    return Err("is not a Windows PE".into());
                }
                let pe = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]])
                    as usize;
                if pe > bytes.len().saturating_sub(24) || &bytes[pe..pe + 4] != b"PE\0\0" {
                    return Err("is not a Windows PE".into());
                }
                let machine = u16::from_le_bytes([bytes[pe + 4], bytes[pe + 5]]);
                if machine != 0x8664 {
                    return Err("is not an x86-64 Windows PE".into());
                }
                let characteristics = u16::from_le_bytes([bytes[pe + 22], bytes[pe + 23]]);
                if characteristics & 0x2000 == 0 {
                    return Err("is not a Windows DLL".into());
                }
                let optional = pe + 24;
                if optional + 2 > bytes.len()
                    || u16::from_le_bytes([bytes[optional], bytes[optional + 1]]) != 0x20b
                {
                    return Err("is not a 64-bit Windows PE".into());
                }
                Ok(())
            }
            FileKind::Elf64 => {
                if bytes.len() < 64 || &bytes[..4] != b"\x7fELF" {
                    return Err("is not an ELF file".into());
                }
                if bytes[4] != 2 {
                    return Err("is not a 64-bit ELF file".into());
                }
                if bytes[5] != 1 {
                    return Err("is not a little-endian ELF file".into());
                }
                let kind = u16::from_le_bytes([bytes[16], bytes[17]]);
                let machine = u16::from_le_bytes([bytes[18], bytes[19]]);
                if machine != 0x3e {
                    return Err("is not an x86-64 ELF file".into());
                }
                if kind != 3 {
                    // ET_DYN: a shared object the runtime can load, not an executable.
                    return Err("is not an ELF shared object".into());
                }
                Ok(())
            }
        }
    }

    /// The human-readable payload file name, for messages.
    pub fn name(&self) -> &'static str {
        self.path.rsplit('/').next().unwrap_or(self.path)
    }

    /// Whether these bytes carry the required module export.
    pub fn exports_interface(&self, bytes: &[u8]) -> bool {
        let export = b"trinity_get_interface";
        bytes.windows(export.len()).any(|w| w == export)
    }
}

/// Find and parse the `TRINITY_CORE:version=<semver>;abi=<n>;` marker that the
/// version interface embeds in the binary. Conflicting markers are an error.
pub fn parse_version_marker(bytes: &[u8]) -> Result<Option<(String, u32)>, String> {
    let mut found: Option<(String, u32)> = None;
    let mut from = 0usize;
    while let Some(offset) = bytes[from..]
        .windows(MARKER_PREFIX.len())
        .position(|w| w == MARKER_PREFIX)
    {
        let start = from + offset + MARKER_PREFIX.len();
        let rest = &bytes[start..];
        let end = rest.iter().position(|&b| b == b';').unwrap_or(0);
        if end == 0 {
            return Err("the version marker is truncated".into());
        }
        let version = std::str::from_utf8(&rest[..end])
            .map_err(|_| "the version marker is not text".to_string())?
            .to_string();
        if updater::parse_version(&version).is_none() {
            return Err(format!(
                "the version marker names {version:?}, not a release version"
            ));
        }
        let after = &rest[end..];
        let abi_prefix = b";abi=";
        if !after.starts_with(abi_prefix) {
            return Err("the version marker has no ABI field".into());
        }
        let digits = &after[abi_prefix.len()..];
        let abi_end = digits.iter().position(|&b| b == b';').unwrap_or(0);
        let abi_text = std::str::from_utf8(&digits[..abi_end])
            .map_err(|_| "the version marker ABI is not text".to_string())?;
        let abi: u32 = abi_text
            .parse()
            .map_err(|_| format!("the version marker ABI {abi_text:?} is not a number"))?;
        if abi == 0 {
            return Err("the version marker ABI is zero".into());
        }
        match &found {
            Some((v, a)) if v != &version || *a != abi => {
                return Err("the binary carries conflicting Trinity version markers".into());
            }
            Some(_) => {}
            None => found = Some((version, abi)),
        }
        from = start + end + abi_prefix.len() + abi_end + 1;
        if from >= bytes.len() {
            break;
        }
    }
    Ok(found)
}

/// What the binary bytes themselves say, independent of any manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinaryInfo {
    pub format_ok: bool,
    pub format_error: Option<String>,
    pub has_interface: bool,
    pub has_version_interface: bool,
    pub marker_version: Option<String>,
    pub marker_abi: Option<u32>,
    pub marker_error: Option<String>,
}

impl BinaryInfo {
    /// The release version and ABI as immutable embedded metadata.
    pub fn reported_version(&self) -> Option<(u32, u32, u32)> {
        self.marker_version
            .as_deref()
            .and_then(updater::parse_version)
    }
}

/// Inspect payload bytes for format, required exports and the embedded version
/// marker. This reads the actual file; nothing here trusts a manifest.
pub fn inspect_binary(bytes: &[u8], spec: Payload) -> BinaryInfo {
    let mut info = BinaryInfo {
        has_interface: spec.exports_interface(bytes),
        has_version_interface: bytes
            .windows(b"trinity_version_string".len())
            .any(|w| w == b"trinity_version_string"),
        ..BinaryInfo::default()
    };
    match spec.check(bytes) {
        Ok(()) => info.format_ok = true,
        Err(why) => info.format_error = Some(why),
    }
    match parse_version_marker(bytes) {
        Ok(Some((version, abi))) => {
            info.marker_version = Some(version);
            info.marker_abi = Some(abi);
        }
        Ok(None) => {}
        Err(why) => info.marker_error = Some(why),
    }
    if info.has_version_interface && info.marker_version.is_none() && info.marker_error.is_none() {
        info.marker_error =
            Some("the binary exports the version interface but has no version marker".into());
    }
    info
}

/// Validate one payload binary against an expected release version and NXP ABI
/// range. This is the single binary check shared by online updates, bundled
/// installs and external package staging.
pub(crate) fn validate_binary_payload(
    bytes: &[u8],
    version_text: &str,
    abi_min: u32,
    abi_max: u32,
    spec: Payload,
) -> Result<BinaryInfo, String> {
    if abi_min == 0 || abi_max < abi_min {
        return Err("the payload declares an invalid NXP ABI range".into());
    }
    if !abi_compatible(abi_min, abi_max, HOST_NXP_ABI) {
        return Err(format!(
            "Trinity {version_text} supports NXP ABI {abi_min}–{abi_max}, but this EmblemWeave runtime provides ABI {HOST_NXP_ABI}"
        ));
    }
    let info = inspect_binary(bytes, spec);
    if let Some(why) = &info.format_error {
        return Err(format!("the payload's {} {why}", spec.path));
    }
    if !info.has_interface {
        return Err(format!(
            "the payload's {} does not export trinity_get_interface",
            spec.path
        ));
    }
    if let Some(why) = &info.marker_error {
        return Err(format!(
            "the payload's {} has an invalid version marker: {why}",
            spec.path
        ));
    }
    if let Some(binary_version) = &info.marker_version {
        if updater::parse_version(binary_version) != updater::parse_version(version_text) {
            return Err(format!(
                "the payload's {} reports version {binary_version}, but the release is {version_text}",
                spec.path
            ));
        }
    }
    if let Some(abi) = info.marker_abi {
        if abi < abi_min || abi > abi_max {
            return Err(format!(
                "the payload's {} reports NXP ABI {abi}, outside its declared range {abi_min}–{abi_max}",
                spec.path
            ));
        }
    }
    Ok(info)
}

/// Whether an NXP ABI range can run in a host with `host_abi`.
pub fn abi_compatible(min: u32, max: u32, host_abi: u32) -> bool {
    min > 0 && max >= min && host_abi >= min && host_abi <= max
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: (u32, u32, u32),
    pub published: String,
    pub notes: String,
    pub page: String,
    pub asset: Asset,
    pub sums: Asset,
    /// The official `release.json` asset, when the release carries one.
    pub metadata: Option<Asset>,
    /// The NXP ABI range published in `release.json`, when available.
    pub abi: Option<(u32, u32)>,
}

impl Release {
    pub fn version_text(&self) -> String {
        format!("{}.{}.{}", self.version.0, self.version.1, self.version.2)
    }
}

/// The marker the launcher owns inside `TrinityCore`. It is not part of a
/// release, so an update writes a fresh one after the payload is in place.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Marker {
    pub version: String,
    pub tag: String,
    pub dll_sha256: String,
    pub files: Vec<String>,
    pub last_checked: Option<u64>,
    pub last_update: Option<u64>,
    /// NXP ABI range declared by the installed manifest / observed in the binary.
    pub abi_min: Option<u32>,
    pub abi_max: Option<u32>,
    /// Release version read from the binary's own marker, when it has one.
    pub binary_version: Option<String>,
    /// Where the detected release version came from.
    pub version_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub version: String,
    pub tag: String,
    pub dll_sha256: String,
    pub backup: Option<PathBuf>,
    /// True when the library was in use and the verified update is staged for
    /// the next safe launcher restart instead of replacing the live file.
    pub pending: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Integrity {
    pub version: String,
    pub dll_sha256: String,
    pub recorded_sha256: Option<String>,
    pub ok: bool,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeEvidence {
    pub log: PathBuf,
    pub modified: Option<SystemTime>,
    pub loaded: bool,
    pub initialized: Option<String>,
    pub host_id: Option<String>,
    pub host_api: Option<String>,
    pub registry_online: bool,
    pub panel_registered: bool,
    pub error: Option<String>,
}

/// The state the Mods page reports for the installed copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionState {
    Missing,
    Invalid,
    Incompatible,
    Current,
    Outdated,
    Newer,
}

/// Everything read from the installed folder, with each fact tied to its source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalStatus {
    pub present: bool,
    pub binary_present: bool,
    pub binary_path: PathBuf,
    pub binary_name: String,
    pub format_ok: bool,
    pub has_interface: bool,
    pub has_version_interface: bool,
    pub manifest_version: Option<String>,
    pub binary_version: Option<String>,
    /// The release version used for display and comparison. A binary marker wins
    /// over the manifest when both exist; mismatches are reported as invalid.
    pub version: Option<String>,
    pub version_source: String,
    pub abi_min: Option<u32>,
    pub abi_max: Option<u32>,
    pub binary_abi: Option<u32>,
    pub abi_source: String,
    /// Whether the installed ABI range accepts this EmblemWeave runtime's ABI.
    pub compatible: Option<bool>,
    pub integrity: Integrity,
    /// Problems that make the installation unusable (checksum warnings excluded).
    pub issues: Vec<String>,
    /// Non-fatal notes, such as a missing checksum record on a legacy copy.
    pub notes: Vec<String>,
}

impl LocalStatus {
    pub fn version_tuple(&self) -> Option<(u32, u32, u32)> {
        self.version.as_deref().and_then(updater::parse_version)
    }

    pub fn abi_text(&self) -> String {
        match (self.abi_min, self.abi_max) {
            (Some(min), Some(max)) if min == max => min.to_string(),
            (Some(min), Some(max)) => format!("{min}–{max}"),
            _ => "unknown".into(),
        }
    }

    pub fn valid(&self) -> bool {
        self.present && self.binary_present && self.format_ok && self.issues.is_empty()
    }

    pub fn state(&self, latest: Option<&Release>) -> VersionState {
        if !self.present {
            return VersionState::Missing;
        }
        if !self.valid() {
            return VersionState::Invalid;
        }
        if self.compatible == Some(false) {
            return VersionState::Incompatible;
        }
        match (self.version_tuple(), latest.map(|r| r.version)) {
            (Some(installed), Some(latest)) if installed > latest => VersionState::Newer,
            (Some(installed), Some(latest)) if installed < latest => VersionState::Outdated,
            _ => VersionState::Current,
        }
    }
}

/// A cached latest-release answer, so an offline launcher can still show the
/// last known stable release without calling GitHub on every start.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UpdateCache {
    pub checked_at: Option<u64>,
    /// Last automatic check attempt, successful or not, so offline launchers
    /// do not retry on every launch inside the configured interval.
    pub last_attempt: Option<u64>,
    pub release: Option<CachedRelease>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CachedRelease {
    pub tag: String,
    pub version: (u32, u32, u32),
    pub published: String,
    pub notes: String,
    pub page: String,
    pub asset: CachedAsset,
    pub sums: CachedAsset,
    pub metadata: Option<CachedAsset>,
    pub abi: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CachedAsset {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

impl From<&Asset> for CachedAsset {
    fn from(a: &Asset) -> Self {
        CachedAsset {
            name: a.name.clone(),
            url: a.url.clone(),
            size: a.size,
            sha256: a.sha256.clone(),
        }
    }
}

impl CachedAsset {
    fn to_asset(&self) -> Asset {
        Asset {
            name: self.name.clone(),
            url: self.url.clone(),
            size: self.size,
            sha256: self.sha256.clone(),
        }
    }
}

impl From<&Release> for CachedRelease {
    fn from(r: &Release) -> Self {
        CachedRelease {
            tag: r.tag.clone(),
            version: r.version,
            published: r.published.clone(),
            notes: r.notes.clone(),
            page: r.page.clone(),
            asset: (&r.asset).into(),
            sums: (&r.sums).into(),
            metadata: r.metadata.as_ref().map(Into::into),
            abi: r.abi,
        }
    }
}

impl CachedRelease {
    pub fn to_release(&self) -> Release {
        Release {
            tag: self.tag.clone(),
            version: self.version,
            published: self.published.clone(),
            notes: self.notes.clone(),
            page: self.page.clone(),
            asset: self.asset.to_asset(),
            sums: self.sums.to_asset(),
            metadata: self.metadata.as_ref().map(CachedAsset::to_asset),
            abi: self.abi,
        }
    }
}

/// A verified update staged because its library was in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingInfo {
    pub version: String,
    pub tag: String,
}

/// Where the update metadata cache lives beside the launcher configuration.
pub fn cache_path() -> Option<PathBuf> {
    crate::config::Config::dir().map(|d| d.join(CACHE_FILE))
}

pub fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("emblemweave-trinity-update")
}

/// The official latest stable release from GitHub, for the active game backend
/// only. This does not fetch `release.json`; call [`check_latest`] for the full check.
pub fn latest() -> Result<Release, String> {
    let body = updater::fetch_bytes(API_LATEST, "application/vnd.github+json")?;
    release_from_json(&body)
}

/// Read `release.json` from the release asset, verify its checksum when GitHub
/// published one, check the version and extract the supported NXP ABI range.
pub fn release_metadata_from_json(body: &[u8], release: &Release) -> Result<(u32, u32), String> {
    let value: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| format!("release.json is not JSON: {e}"))?;
    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if updater::parse_version(version) != Some(release.version) {
        return Err(format!(
            "release.json says version {version:?}, but the release is {}",
            release.version_text()
        ));
    }
    if let Some(tag) = value.get("tag").and_then(|v| v.as_str()) {
        if tag != release.tag {
            return Err(format!(
                "release.json names tag {tag:?}, but the release tag is {:?}",
                release.tag
            ));
        }
    }
    let abi = value.get("abi").ok_or("release.json has no ABI range")?;
    let min = abi.get("min").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let max = abi.get("max").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if min == 0 || max < min {
        return Err("release.json declares an invalid NXP ABI range".into());
    }
    let architecture = match payload().kind {
        FileKind::WindowsPe => "windows-x64",
        FileKind::Elf64 => "linux-x64",
    };
    if let Some(arches) = value.get("architectures").and_then(|v| v.as_array()) {
        if !arches.iter().any(|a| a.as_str() == Some(architecture)) {
            return Err(format!("release.json does not list {architecture}"));
        }
    }
    Ok((min, max))
}

fn fetch_release_metadata(release: &mut Release) -> Result<(), String> {
    let Some(meta) = &release.metadata else {
        // Older releases predate release.json; their archive still has to pass
        // the manifest, binary marker and checksum checks before installation.
        return Ok(());
    };
    if !meta.url.starts_with("https://") {
        return Err("the release.json address is not https".into());
    }
    let bytes = updater::fetch_bytes(&meta.url, "application/json")?;
    if let Some(expected) = &meta.sha256 {
        let got = sha256_bytes(&bytes);
        if !got.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "release.json does not match GitHub's published digest: got {got}, expected {expected}"
            ));
        }
    }
    let abi = release_metadata_from_json(&bytes, release)?;
    release.abi = Some(abi);
    Ok(())
}

/// Refuse a release whose archive belongs to the other game backend before it
/// can be downloaded, unpacked or installed over the active payload.
fn ensure_release_matches_payload(release: &Release, spec: Payload) -> Result<(), String> {
    if !release
        .asset
        .name
        .to_ascii_lowercase()
        .ends_with(spec.asset_suffix)
    {
        return Err(format!(
            "the release asset {} does not match the active {} Trinity payload; check for updates again",
            release.asset.name, spec.path
        ));
    }
    Ok(())
}

/// Serialize the latest successful release check beside the config. Best effort:
/// a failed cache write never hides a successful check.
fn write_cache_to(path: &Path, cache: &UpdateCache) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cache).map_err(|e| e.to_string())?;
    atomic_write(path, text.as_bytes())
}

pub fn read_cache_from(path: &Path) -> UpdateCache {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<UpdateCache>(&text).ok())
        .unwrap_or_default()
}

/// The last cached release answer, if one is saved.
pub fn read_cache() -> UpdateCache {
    cache_path()
        .map(|p| read_cache_from(&p))
        .unwrap_or_default()
}

/// True when a check at `checked_at` is still inside the configured interval.
pub fn cache_is_fresh(checked_at: Option<u64>, now: u64, interval_hours: u32) -> bool {
    let Some(checked_at) = checked_at else {
        return false;
    };
    let interval = (interval_hours.clamp(1, 24 * 30) as u64) * 3600;
    now >= checked_at && now - checked_at < interval
}

/// Check and remember the successful check on the installed folder and in the
/// persistent metadata cache. A failure to write either timestamp never hides
/// a successful check.
pub fn check_latest(installed: Option<&Path>) -> Result<Release, String> {
    check_latest_into(installed, cache_path().as_deref())
}

pub fn check_latest_into(
    installed: Option<&Path>,
    cache_file: Option<&Path>,
) -> Result<Release, String> {
    let checked = (|| {
        let mut release = latest()?;
        fetch_release_metadata(&mut release)?;
        Ok::<Release, String>(release)
    })();
    match checked {
        Ok(release) => {
            if let Some(dir) = installed {
                let _ = record_check(dir);
            }
            if let Some(path) = cache_file {
                let cache = UpdateCache {
                    checked_at: Some(now_secs()),
                    last_attempt: Some(now_secs()),
                    release: Some(CachedRelease::from(&release)),
                };
                let _ = write_cache_to(path, &cache);
            }
            Ok(release)
        }
        Err(error) => {
            if let Some(path) = cache_file {
                let mut cache = read_cache_from(path);
                cache.last_attempt = Some(now_secs());
                let _ = write_cache_to(path, &cache);
            }
            Err(error)
        }
    }
}

/// Seconds since the Unix epoch, for cache freshness checks.
pub fn now_unix() -> u64 {
    now_secs()
}

pub fn release_from_json(body: &[u8]) -> Result<Release, String> {
    let value: serde_json::Value = serde_json::from_slice(body)
        .map_err(|e| format!("GitHub answered with something unexpected: {e}"))?;
    if value.get("draft").and_then(|v| v.as_bool()) == Some(true)
        || value.get("prerelease").and_then(|v| v.as_bool()) == Some(true)
    {
        return Err("GitHub returned a draft or pre-release, not the latest stable release".into());
    }
    let tag = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .ok_or("the release has no tag")?
        .to_string();
    // A release candidate or development tag is never installed, even if it
    // was accidentally marked as a stable GitHub release.
    let lower_tag = tag.to_ascii_lowercase();
    if lower_tag.contains("alpha")
        || lower_tag.contains("beta")
        || lower_tag.contains("rc")
        || lower_tag.contains("preview")
        || lower_tag.contains("dev")
        || lower_tag.contains("nightly")
    {
        return Err(format!(
            "the release tag {tag} is a pre-release or development build"
        ));
    }
    let version = updater::parse_version(&tag)
        .ok_or_else(|| format!("the release tag {tag} is not a version"))?;
    let assets = value
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or("the release has no assets")?;
    let mut asset = None;
    let mut sums = None;
    let mut metadata = None;
    for value in assets {
        let Some(parsed) = updater::asset_from_json(value) else {
            continue;
        };
        let name = parsed.name.to_ascii_lowercase();
        if name.ends_with(payload().asset_suffix) && name.starts_with("trinity-") {
            asset = Some(parsed);
        } else if name == SUM_NAME.to_ascii_lowercase() {
            sums = Some(parsed);
        } else if name == META_NAME {
            metadata = Some(parsed);
        }
    }
    let asset = asset.ok_or_else(|| {
        format!(
            "the release has no {} runtime archive",
            payload().asset_suffix.trim_start_matches('-')
        )
    })?;
    let sums = sums.ok_or("the release has no SHA256SUMS file")?;
    for (what, url) in [("runtime archive", &asset.url), ("SHA256SUMS", &sums.url)] {
        if !url.starts_with("https://") {
            return Err(format!("the {what} address is not https"));
        }
    }
    if let Some(meta) = &metadata {
        if !meta.url.starts_with("https://") {
            return Err("the release.json address is not https".into());
        }
    }
    Ok(Release {
        tag,
        version,
        published: value
            .get("published_at")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        notes: value
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        page: value
            .get("html_url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        asset,
        sums,
        metadata,
        abi: None,
    })
}

/// Parse the official `SHA256SUMS` format: `<hex>  <name>`, optionally with a
/// binary-mode `*` before the name. Names are matched case-insensitively.
pub fn parse_sums(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(hash) = fields.next() else { continue };
        let Some(name) = fields.next() else { continue };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = name.trim_start_matches('*');
        if !name.is_empty() {
            out.insert(name.to_ascii_lowercase(), hash.to_ascii_lowercase());
        }
    }
    out
}

/// The archive hash pinned by both the release asset and `SHA256SUMS` must
/// agree. A release with no published hash is never downloaded.
pub fn expected_archive_sha(release: &Release, sums: &str) -> Result<String, String> {
    let published = parse_sums(sums)
        .get(&release.asset.name.to_ascii_lowercase())
        .cloned()
        .ok_or_else(|| {
            format!(
                "SHA256SUMS does not list {}; nothing was downloaded",
                release.asset.name
            )
        })?;
    if let Some(recorded) = &release.asset.sha256 {
        if !recorded.eq_ignore_ascii_case(&published) {
            return Err(format!(
                "the release digest ({recorded}) and SHA256SUMS ({published}) disagree; nothing was downloaded"
            ));
        }
    }
    Ok(published)
}

fn fetch_sums(release: &Release) -> Result<String, String> {
    let bytes = updater::fetch_bytes(&release.sums.url, "text/plain")?;
    if let Some(expected) = &release.sums.sha256 {
        let got = sha256_bytes(&bytes);
        if !got.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "SHA256SUMS itself does not match GitHub's published digest: got {got}, expected {expected}; nothing was downloaded"
            ));
        }
    }
    String::from_utf8(bytes).map_err(|_| "SHA256SUMS is not valid UTF-8".to_string())
}

/// Download the selected archive, verify its size and SHA-256, safely unpack
/// the `TrinityCore/` payload, and return the staged payload root.
pub fn download(release: &Release) -> Result<PathBuf, String> {
    let spec = payload();
    ensure_release_matches_payload(release, spec)?;
    let sums_text = fetch_sums(release)?;
    let expected = expected_archive_sha(release, &sums_text)?;
    let dir = cache_dir().join(format!(
        "{}-{}",
        safe_component(&release.tag),
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let archive = dir.join(format!("release{}", spec.asset_suffix));
    let out = updater::hidden(
        Command::new(updater::system_tool("curl.exe"))
            .args([
                "-sSfL",
                "--proto-redir",
                "=https",
                "--max-time",
                "900",
                "--retry",
                "3",
                "--retry-delay",
                "1",
                "-A",
                concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
                "-o",
            ])
            .arg(&archive)
            .arg(&release.asset.url),
    )
    .output()
    .map_err(|e| format!("running curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "the download failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    unpack_verified(&archive, release, &expected)
}

/// Check a downloaded archive against the published size and SHA-256, then
/// unpack and validate its payload. Every failure returns before the payload
/// folder is created, so a partial or tampered archive never reaches install.
fn unpack_verified(archive: &Path, release: &Release, expected: &str) -> Result<PathBuf, String> {
    if !archive.is_file() {
        return Err(format!("the download is missing: {}", archive.display()));
    }
    if let Some(size) = release.asset.size {
        let got = fs::metadata(archive)
            .map_err(|e| format!("reading the download: {e}"))?
            .len();
        if got != size {
            return Err(format!(
                "the download is incomplete: {got} bytes arrived, the release publishes {size}; nothing was installed"
            ));
        }
    }
    let got = updater::sha256_file(archive)?;
    if !got.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "the download does not match SHA256SUMS: got {got}, expected {expected}; nothing was installed"
        ));
    }
    let spec = payload();
    ensure_release_matches_payload(release, spec)?;
    let staged = archive
        .parent()
        .ok_or("the download has no folder")?
        .join("payload");
    if let Err(e) = extract_archive(archive, &staged, spec)
        .and_then(|_| validate_payload(&staged, release, spec))
    {
        let _ = fs::remove_dir_all(&staged);
        return Err(e);
    }
    Ok(staged)
}

/// Verify a downloaded release archive and install it. `download` uses the
/// same `unpack_verified` step, so a failed download or checksum mismatch
/// returns before the installed folder is renamed, rewritten or backed up.
pub fn install_archive(
    archive: &Path,
    release: &Release,
    expected_sha256: &str,
    target: &Path,
    removed: &Path,
    game_running: bool,
) -> Result<InstallReport, String> {
    let payload = unpack_verified(archive, release, expected_sha256)?;
    install_payload(&payload, target, removed, release, game_running)
}

/// Unpack only the expected `TrinityCore/` tree. Absolute paths, `..`,
/// backslashes, links and files outside the known payload are rejected before
/// anything is written to disk.
fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| format!("the download is not a readable ZIP: {e}"))?;
    if zip.len() > MAX_ENTRIES {
        return Err(format!(
            "the archive has {} entries, more than the {MAX_ENTRIES} a Trinity payload may have",
            zip.len()
        ));
    }
    fs::create_dir_all(dest).map_err(|e| format!("creating {}: {e}", dest.display()))?;
    let mut total = 0u64;
    let mut seen = std::collections::BTreeSet::new();
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|e| format!("reading archive entry {index}: {e}"))?;
        let raw = entry
            .name()
            .map(|n| n.into_owned())
            .map_err(|e| format!("reading archive entry {index} name: {e}"))?;
        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(format!("the archive contains a symbolic link: {raw}"));
        }
        let Some(relative) = payload_entry(&raw)? else {
            continue;
        };
        let key = entry_key(&relative);
        if !seen.insert(key.clone()) {
            return Err(format!("the archive lists {raw} more than once"));
        }
        if entry.is_dir() {
            if !allowed_payload_dir(&key) {
                return Err(format!(
                    "the archive contains an unexpected payload folder: {raw}"
                ));
            }
            let out = dest.join(relative);
            fs::create_dir_all(&out).map_err(|e| format!("creating {}: {e}", out.display()))?;
            continue;
        }
        if !allowed_payload_path(&key) {
            return Err(format!(
                "the archive contains an unexpected payload file: {raw}"
            ));
        }
        let out = dest.join(relative);
        let size = entry.size();
        if size > MAX_ENTRY_BYTES {
            return Err(format!(
                "{raw} is larger than a Trinity payload file may be"
            ));
        }
        total = total
            .checked_add(size)
            .ok_or("the archive size overflows")?;
        if total > MAX_TOTAL_BYTES {
            return Err("the archive expands to more than the Trinity payload limit".into());
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        let mut bytes = Vec::with_capacity(size as usize);
        let mut limited = std::io::Read::take(&mut entry, size.saturating_add(1));
        limited
            .read_to_end(&mut bytes)
            .map_err(|e| format!("reading {raw}: {e}"))?;
        if bytes.len() as u64 > size {
            return Err(format!("{raw} is larger than its declared size"));
        }
        if bytes.len() as u64 != size {
            return Err(format!("{raw} ended before its declared size"));
        }
        fs::write(&out, &bytes).map_err(|e| format!("writing {}: {e}", out.display()))?;
    }
    Ok(())
}

/// Unpack the payload in the format this system's release uses.
fn extract_archive(archive: &Path, dest: &Path, spec: Payload) -> Result<(), String> {
    match spec.archive {
        ArchiveKind::Zip => extract_zip(archive, dest),
        ArchiveKind::TarGz => extract_tar_gz(archive, dest),
    }
}

/// The path an archive entry names inside `TrinityCore`, after every safety rule: no absolute path, no `..`, no
/// backslash or control character, and nothing outside the payload folder. `None` for the payload folder itself.
fn payload_entry(raw: &str) -> Result<Option<PathBuf>, String> {
    if raw.contains('\\') || raw.chars().any(|c| c.is_control()) {
        return Err(format!("the archive contains an unsafe path: {raw}"));
    }
    // The payload names paths relative to TrinityCore, so an absolute one is wrong.
    if raw.starts_with('/') || raw.as_bytes().get(1) == Some(&b':') {
        return Err(format!("the archive contains an absolute path: {raw}"));
    }
    let mut parts = Vec::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::CurDir => {}
            _ => return Err(format!("the archive contains an unsafe path: {raw}")),
        }
    }
    if parts.first().is_none_or(|part| part != "TrinityCore") {
        return Err(format!(
            "the archive contains {raw}, which is outside the TrinityCore payload"
        ));
    }
    let relative: PathBuf = parts[1..].iter().collect();
    Ok((!relative.as_os_str().is_empty()).then_some(relative))
}

/// The key the allowed-path lists and the duplicate check use: relative, forward slashes, lower case.
fn entry_key(relative: &Path) -> String {
    relative
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

/// Unpack a `tar.gz` payload with the same rules as the ZIP path: only the `TrinityCore` tree, no links, no
/// absolute or `..` names, and the same size limits.
fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    fs::create_dir_all(dest).map_err(|e| format!("creating {}: {e}", dest.display()))?;
    let mut total = 0u64;
    let mut seen = std::collections::BTreeSet::new();
    let entries = tar
        .entries()
        .map_err(|e| format!("the download is not a readable tar.gz: {e}"))?;
    for (index, entry) in entries.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(format!(
                "the archive has more than the {MAX_ENTRIES} entries a Trinity payload may have"
            ));
        }
        let mut entry = entry.map_err(|e| format!("reading archive entry {index}: {e}"))?;
        let raw = entry
            .path()
            .map_err(|e| format!("reading archive entry {index} name: {e}"))?
            .to_string_lossy()
            .into_owned();
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            return Err(format!("the archive contains a symbolic link: {raw}"));
        }
        let Some(relative) = payload_entry(&raw)? else {
            continue;
        };
        let key = entry_key(&relative);
        if !seen.insert(key.clone()) {
            return Err(format!("the archive lists {raw} more than once"));
        }
        if kind.is_dir() {
            if !allowed_payload_dir(&key) {
                return Err(format!(
                    "the archive contains an unexpected payload folder: {raw}"
                ));
            }
            let out = dest.join(&relative);
            fs::create_dir_all(&out).map_err(|e| format!("creating {}: {e}", out.display()))?;
            continue;
        }
        if !kind.is_file() {
            return Err(format!("the archive contains an unexpected entry: {raw}"));
        }
        if !allowed_payload_path(&key) {
            return Err(format!(
                "the archive contains an unexpected payload file: {raw}"
            ));
        }
        let size = entry
            .header()
            .size()
            .map_err(|e| format!("reading {raw}: {e}"))?;
        let executable = entry
            .header()
            .mode()
            .map(|mode| mode & 0o111 != 0)
            .unwrap_or(false);
        if size > MAX_ENTRY_BYTES {
            return Err(format!(
                "{raw} is larger than a Trinity payload file may be"
            ));
        }
        total = total
            .checked_add(size)
            .ok_or("the archive size overflows")?;
        if total > MAX_TOTAL_BYTES {
            return Err("the archive expands to more than the Trinity payload limit".into());
        }
        let out = dest.join(&relative);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        let mut bytes = Vec::with_capacity(size as usize);
        let mut limited = std::io::Read::take(&mut entry, size.saturating_add(1));
        limited
            .read_to_end(&mut bytes)
            .map_err(|e| format!("reading {raw}: {e}"))?;
        if bytes.len() as u64 > size {
            return Err(format!("{raw} is larger than its declared size"));
        }
        if bytes.len() as u64 != size {
            return Err(format!("{raw} ended before its declared size"));
        }
        fs::write(&out, &bytes).map_err(|e| format!("writing {}: {e}", out.display()))?;
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            let permissions = fs::Permissions::from_mode(0o755);
            fs::set_permissions(&out, permissions)
                .map_err(|e| format!("marking {} executable: {e}", out.display()))?;
        }
        #[cfg(not(unix))]
        let _ = executable;
    }
    Ok(())
}

fn allowed_payload_path(lower: &str) -> bool {
    matches!(
        lower,
        "plugin.json"
            | "emblemweave.json"
            | "readme.md"
            | "license"
            | "exefs/trinity.dll"
            | "lib/libtrinity.so"
            | "tools/trinity-compat"
            | "examples/notice_demo/plugin.json"
            | "examples/notice_demo/nxpnoticedemo.dll"
            | "examples/notice_demo/libnxpnoticedemo.so"
    ) || lower.starts_with("docs/")
        || lower.starts_with("include/")
        || lower.starts_with("src/")
}

fn allowed_payload_dir(lower: &str) -> bool {
    matches!(
        lower,
        "docs"
            | "include"
            | "src"
            | "exefs"
            | "lib"
            | "tools"
            | "examples"
            | "examples/notice_demo"
    ) || lower.starts_with("docs/")
        || lower.starts_with("include/")
        || lower.starts_with("src/")
        || lower.starts_with("lib/")
}

/// A payload must be the Trinity Core identity, declare the release version
/// and NXP ABI range, carry a valid platform binary with the registry export,
/// and any embedded version marker must agree with the release.
fn validate_payload(dir: &Path, release: &Release, spec: Payload) -> Result<(), String> {
    let payload = dir;
    let text = fs::read_to_string(payload.join("plugin.json"))
        .map_err(|e| format!("the payload has no readable plugin.json: {e}"))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("the payload's plugin.json is not JSON: {e}"))?;
    let id = value.get("id").and_then(|v| v.as_str()).unwrap_or_default();
    if !id.eq_ignore_ascii_case("org.xion.trinity.core") {
        return Err(format!(
            "the payload's plugin.json names {id:?}, not org.xion.trinity.core"
        ));
    }
    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if updater::parse_version(version) != Some(release.version) {
        return Err(format!(
            "the payload says version {version:?}, but the release is {}",
            release.version_text()
        ));
    }
    let min = value
        .get("abi")
        .and_then(|a| a.get("min"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let max = value
        .get("abi")
        .and_then(|a| a.get("max"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    if min == 0 || max < min {
        return Err("the payload declares an invalid NXP ABI range".into());
    }
    if let Some((rmin, rmax)) = release.abi {
        if (min, max) != (rmin, rmax) {
            return Err(format!(
                "the payload declares NXP ABI {min}–{max}, but release.json says {rmin}–{rmax}"
            ));
        }
    }
    if !abi_compatible(min, max, HOST_NXP_ABI) {
        return Err(format!(
            "Trinity {version} supports NXP ABI {min}–{max}, but this EmblemWeave runtime provides ABI {HOST_NXP_ABI}"
        ));
    }
    let file = spec.file(payload);
    let bytes = fs::read(&file).map_err(|e| format!("the payload has no {}: {e}", spec.path))?;
    let expected = release.version_text();
    validate_binary_payload(&bytes, &expected, min, max, spec)?;
    Ok(())
}

/// Build the checksum/version record for a folder that already contains the
/// new payload. The release version is read back from the binary when possible.
fn marker_for(
    dir: &Path,
    release: &Release,
    old_marker: &Marker,
    spec: Payload,
) -> Result<(Marker, String, BinaryInfo), String> {
    let file = spec.file(dir);
    let bytes = fs::read(&file).map_err(|e| format!("reading {}: {e}", spec.path))?;
    let info = inspect_binary(&bytes, spec);
    if !info.format_ok || !info.has_interface || info.marker_error.is_some() {
        return Err(format!(
            "the staged {} did not pass binary validation",
            spec.path
        ));
    }
    if let Some(binary_version) = &info.marker_version {
        if updater::parse_version(binary_version) != Some(release.version) {
            return Err(format!(
                "the staged binary reports version {binary_version}, expected {}",
                release.version_text()
            ));
        }
    }
    let manifest_abi = manifest_abi(dir);
    let version = info
        .marker_version
        .clone()
        .unwrap_or_else(|| release.version_text());
    let dll_sha256 = sha256_hex(&bytes);
    let marker = Marker {
        version: version.clone(),
        tag: release.tag.clone(),
        dll_sha256: dll_sha256.clone(),
        files: files_under(dir)?,
        last_checked: old_marker.last_checked,
        last_update: Some(now_secs()),
        abi_min: manifest_abi.map(|(min, _)| min).or(info.marker_abi),
        abi_max: manifest_abi.map(|(_, max)| max).or(info.marker_abi),
        binary_version: info.marker_version.clone(),
        version_source: Some(if info.marker_version.is_some() {
            "binary marker".into()
        } else {
            "plugin.json manifest".into()
        }),
    };
    Ok((marker, dll_sha256, info))
}

fn check_release_compatibility(release: &Release) -> Result<(), String> {
    if let Some((min, max)) = release.abi {
        if !abi_compatible(min, max, HOST_NXP_ABI) {
            return Err(format!(
                "Trinity {} supports NXP ABI {min}–{max}, but this EmblemWeave runtime provides ABI {HOST_NXP_ABI}; the update was not installed",
                release.version_text()
            ));
        }
    }
    Ok(())
}

/// Install a verified payload over `target`. When the game is running or this
/// launcher already loaded the library, the verified payload is staged under
/// `mods-removed/.trinity-pending` and applied at the next safe launcher start.
/// The folder name is preserved, so a manually disabled `_TrinityCore` stays
/// disabled. Unrelated user files and settings are copied into the new folder.
pub fn install_payload(
    staged: &Path,
    target: &Path,
    removed: &Path,
    release: &Release,
    game_running: bool,
) -> Result<InstallReport, String> {
    let spec = payload();
    ensure_release_matches_payload(release, spec)?;
    validate_payload(staged, release, spec)?;
    check_release_compatibility(release)?;
    let staged_bytes =
        fs::read(spec.file(staged)).map_err(|e| format!("reading staged {}: {e}", spec.path))?;
    let staged_info = inspect_binary(&staged_bytes, spec);
    let current_status = status_of(target);
    if !staged_info.has_version_interface
        && current_status.has_version_interface
        && current_status
            .version_tuple()
            .is_some_and(|v| v >= release.version)
    {
        return Err(format!(
            "the published Trinity {} archive is a legacy payload without the version/ABI interface; refusing to replace the installed verified copy",
            release.version_text()
        ));
    }
    let installed = installed_version(target).or_else(|| current_status.version.clone());
    if let Some(version) = &installed {
        if let Some(parsed) = updater::parse_version(version) {
            if parsed > release.version {
                return Err(format!(
                    "installed Trinity {version} is newer than the release {}; refusing to downgrade",
                    release.version_text()
                ));
            }
        }
    }
    let parent = target
        .parent()
        .ok_or("the TrinityCore folder has no parent")?;
    if target.exists() && !target.is_dir() {
        return Err(format!("{} is not a folder", target.display()));
    }
    let old_marker = read_marker(target).unwrap_or_default();
    let (marker, dll_sha256, _binary) = marker_for(staged, release, &old_marker, spec)?;

    // Never replace a loaded library in place. The verified payload is staged
    // separately and the next launcher start applies it before loading Trinity.
    let in_use = game_running;
    if in_use {
        fs::create_dir_all(removed).map_err(|e| format!("creating {}: {e}", removed.display()))?;
        let pending = removed.join(PENDING);
        let temp = removed.join(format!(".trinity-pending-stage-{}", now_millis()));
        let _ = fs::remove_dir_all(&temp);
        let result = (|| {
            copy_tree(staged, &temp)?;
            write_marker(&temp, &marker)?;
            verify_install_dir_for(&temp, Some(release), spec)?;
            if pending.exists() {
                fs::remove_dir_all(&pending)
                    .map_err(|e| format!("clearing old staged update: {e}"))?;
            }
            rename_retry(&temp, &pending)
        })();
        let _ = fs::remove_dir_all(&temp);
        result?;
        return Ok(InstallReport {
            version: marker.version.clone(),
            tag: release.tag.clone(),
            dll_sha256,
            backup: None,
            pending: true,
        });
    }

    fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    let stamp = now_millis();
    let stage = parent.join(format!(".trinity-update-{stamp}"));
    let new = stage.join("payload");
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    let result = (|| {
        copy_tree(staged, &new)?;
        if target.is_dir() {
            copy_user_files(target, &new)?;
        }
        write_marker(&new, &marker)?;
        verify_install_dir_for(&new, Some(release), spec)?;

        let backup = if target.is_dir() {
            fs::create_dir_all(removed)
                .map_err(|e| format!("creating {}: {e}", removed.display()))?;
            let name = format!(
                "{} before {}",
                target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("TrinityCore"),
                release.tag
            );
            let backup = unique_path(removed, &name);
            rename_retry(target, &backup)?;
            Some(backup)
        } else {
            None
        };

        if let Err(error) = rename_retry(&new, target) {
            if let Some(backup) = &backup {
                let restore = rename_retry(backup, target);
                return Err(match restore {
                    Ok(()) => format!(
                        "the new Trinity folder could not be moved into place ({error}); the previous copy is back"
                    ),
                    Err(restore_error) => format!(
                        "the new Trinity folder could not be moved into place ({error}); the previous copy is kept at {} because restoring it failed ({restore_error})",
                        backup.display()
                    ),
                });
            }
            return Err(format!(
                "could not put the new Trinity folder in place: {error}"
            ));
        }
        if let Err(error) = verify_install_dir_for(target, Some(release), spec) {
            let _ = fs::remove_dir_all(target);
            if let Some(backup) = &backup {
                let _ = rename_retry(backup, target);
            }
            return Err(format!(
                "the installed Trinity payload did not verify: {error}"
            ));
        }
        Ok(InstallReport {
            version: marker.version.clone(),
            tag: release.tag.clone(),
            dll_sha256: dll_sha256.clone(),
            backup,
            pending: false,
        })
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

/// Apply a verified pending update at a safe launcher start. Returns a note
/// when a staged update became active. A bad staged payload is discarded and
/// the installed copy is untouched.
pub fn apply_pending(target: &Path, removed: &Path) -> Result<Option<String>, String> {
    apply_pending_for(target, removed, payload())
}

/// Apply a staged update only when it belongs to the active game backend. A
/// staged copy for the other backend is kept untouched until that backend is
/// active again, so switching runtimes does not destroy a verified update.
fn apply_pending_for(
    target: &Path,
    removed: &Path,
    active: Payload,
) -> Result<Option<String>, String> {
    let pending = removed.join(PENDING);
    if !pending.is_dir() {
        return Ok(None);
    }
    if target.exists() && !target.is_dir() {
        return Err(format!("{} is not a folder", target.display()));
    }
    let marker = match read_marker(&pending) {
        Some(marker) => marker,
        None => {
            let _ = fs::remove_dir_all(&pending);
            return Err(
                "The staged Trinity update had no checksum record and was discarded.".into(),
            );
        }
    };
    let spec = payload_in_folder(&pending).unwrap_or(active);
    if spec != active {
        return Ok(None);
    }
    let file = spec.file(&pending);
    let bytes = match fs::read(&file) {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = fs::remove_dir_all(&pending);
            return Err(format!(
                "The staged Trinity update was incomplete and was discarded ({error})."
            ));
        }
    };
    let info = inspect_binary(&bytes, spec);
    if !info.format_ok || !info.has_interface || info.marker_error.is_some() {
        let _ = fs::remove_dir_all(&pending);
        return Err("The staged Trinity update failed binary validation and was discarded.".into());
    }
    if let Some(binary_version) = &info.marker_version {
        if updater::parse_version(binary_version) != updater::parse_version(&marker.version) {
            let _ = fs::remove_dir_all(&pending);
            return Err("The staged Trinity update's binary version does not match its record and was discarded.".into());
        }
    }
    if marker.marker_checksum_mismatch(&sha256_hex(&bytes)) {
        let _ = fs::remove_dir_all(&pending);
        return Err(
            "The staged Trinity update does not match its recorded checksum and was discarded."
                .into(),
        );
    }
    if let Some((min, max)) = manifest_abi(&pending) {
        if !abi_compatible(min, max, HOST_NXP_ABI) {
            let _ = fs::remove_dir_all(&pending);
            return Err(format!(
                "The staged Trinity {} update needs NXP ABI {min}–{max}; this runtime provides ABI {HOST_NXP_ABI}. It was discarded.",
                marker.version
            ));
        }
    }
    let current = status_of_for(target, active);
    if let (Some(staged), Some(installed)) = (
        updater::parse_version(&marker.version),
        current.version_tuple(),
    ) {
        if installed > staged {
            let _ = fs::remove_dir_all(&pending);
            return Err(format!(
                "The staged Trinity {} update was discarded because Trinity {} is already installed.",
                marker.version, current.version.as_deref().unwrap_or("newer")
            ));
        }
    }
    let parent = target
        .parent()
        .ok_or("the TrinityCore folder has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    fs::create_dir_all(removed).map_err(|e| format!("creating {}: {e}", removed.display()))?;
    let stage = parent.join(format!(".trinity-apply-{}", now_millis()));
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    let result = (|| {
        copy_tree(&pending, &stage)?;
        if target.is_dir() {
            // Keep settings changed since staging, plus user-created files.
            copy_user_files(target, &stage)?;
        }
        verify_install_dir_for(&stage, None, spec)?;
        let backup = if target.is_dir() {
            let name = format!(
                "{} before {}",
                target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("TrinityCore"),
                marker.tag
            );
            let backup = unique_path(removed, &name);
            rename_retry(target, &backup)?;
            Some(backup)
        } else {
            None
        };
        if let Err(error) = rename_retry(&stage, target) {
            if let Some(backup) = &backup {
                let _ = rename_retry(backup, target);
            }
            return Err(format!(
                "the staged Trinity update could not be moved into place: {error}"
            ));
        }
        if let Err(error) = verify_install_dir_for(target, None, spec) {
            let _ = fs::remove_dir_all(target);
            if let Some(backup) = &backup {
                let _ = rename_retry(backup, target);
            }
            return Err(format!("the staged Trinity update did not verify: {error}"));
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&stage);
    match result {
        Ok(()) => {
            let _ = fs::remove_dir_all(&pending);
            Ok(Some(format!(
                "Applied the staged Trinity {} update",
                marker.version
            )))
        }
        Err(error) => {
            // File locks, permissions and disk errors can be transient. Keep
            // the verified staged update so the next safe start can retry it;
            // restore_previous explicitly discards it when the user restores.
            Err(format!(
                "{error}; the staged update is kept for the next safe restart"
            ))
        }
    }
}

/// The staged update waiting for the next launcher restart, if there is one.
pub fn pending_info(removed: &Path) -> Option<PendingInfo> {
    let pending = removed.join(PENDING);
    let marker = read_marker(&pending)?;
    if marker.version.is_empty() || !payload().file(&pending).is_file() {
        return None;
    }
    Some(PendingInfo {
        version: marker.version,
        tag: marker.tag,
    })
}

/// The newest restorable backup from `mods-removed`.
pub fn latest_backup(target: &Path, removed: &Path) -> Option<PathBuf> {
    let prefix = format!(
        "{} before ",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("TrinityCore")
    );
    let mut found: Vec<(SystemTime, PathBuf)> = fs::read_dir(removed)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| {
            let modified = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (modified, e.path())
        })
        .filter(|(_, path)| backup_restorable(path))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    found.into_iter().next().map(|(_, path)| path)
}

/// Which payload spec a marker/folder belongs to. Markers list the owned
/// payload path; file presence covers older markers without that list.
fn payload_in_folder(dir: &Path) -> Option<Payload> {
    let listed = |marker: &Marker, spec: Payload| {
        marker
            .files
            .iter()
            .any(|f| f.replace('\\', "/").eq_ignore_ascii_case(spec.path))
    };
    if let Some(marker) = read_marker(dir) {
        let windows = listed(&marker, WINDOWS_PAYLOAD);
        let linux = listed(&marker, LINUX_PAYLOAD);
        match (windows, linux) {
            (true, false) => return Some(WINDOWS_PAYLOAD),
            (false, true) => return Some(LINUX_PAYLOAD),
            (true, true) => {
                let active = payload();
                if listed(&marker, active) && active.file(dir).is_file() {
                    return Some(active);
                }
            }
            (false, false) => {}
        }
    }
    let windows = WINDOWS_PAYLOAD.file(dir).is_file();
    let linux = LINUX_PAYLOAD.file(dir).is_file();
    match (windows, linux) {
        (true, false) => Some(WINDOWS_PAYLOAD),
        (false, true) => Some(LINUX_PAYLOAD),
        (true, true) => {
            let active = payload();
            active.file(dir).is_file().then_some(active)
        }
        (false, false) => None,
    }
}

fn backup_restorable(dir: &Path) -> bool {
    let status = status_of(dir);
    status.present
        && status.binary_present
        && status.format_ok
        && status.has_interface
        && status.version.is_some()
        && status.compatible != Some(false)
        && status.issues.is_empty()
}

/// Restore the newest working backup from `mods-removed`, preserving the
/// current folder's user settings. Refuses while the game runs or the launcher
/// has the library loaded.
pub fn restore_previous(
    target: &Path,
    removed: &Path,
    game_running: bool,
) -> Result<String, String> {
    if game_running {
        return Err(
            "Close the game and restart EmblemWeave before restoring the previous Trinity Core."
                .into(),
        );
    }
    let backup = latest_backup(target, removed)
        .ok_or("There is no previous working Trinity Core backup to restore.")?;
    let spec = payload();
    // Restoring an older working copy supersedes any staged update; otherwise
    // the next launcher start would apply it and undo the restore.
    let pending = removed.join(PENDING);
    if pending.is_dir() {
        fs::remove_dir_all(&pending)
            .map_err(|e| format!("discarding the staged update before restore: {e}"))?;
    }
    let version = read_marker(&backup)
        .map(|m| m.version)
        .or_else(|| installed_version(&backup))
        .unwrap_or_else(|| "previous version".into());
    let parent = target
        .parent()
        .ok_or("the TrinityCore folder has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    fs::create_dir_all(removed).map_err(|e| format!("creating {}: {e}", removed.display()))?;
    let stage = parent.join(format!(".trinity-restore-{}", now_millis()));
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    let result = (|| {
        copy_tree(&backup, &stage)?;
        if target.is_dir() {
            copy_user_files_overriding(target, &stage)?;
        }
        verify_install_dir_for(&stage, None, spec)?;
        let replaced = if target.is_dir() {
            let path = unique_path(
                removed,
                &format!(
                    "{} before restore {}",
                    target
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("TrinityCore"),
                    now_secs()
                ),
            );
            rename_retry(target, &path)?;
            Some(path)
        } else {
            None
        };
        if let Err(error) = rename_retry(&stage, target) {
            if let Some(previous) = &replaced {
                let _ = rename_retry(previous, target);
            }
            return Err(format!(
                "the previous Trinity Core could not be put in place: {error}"
            ));
        }
        if let Err(error) = verify_install_dir_for(target, None, spec) {
            let _ = fs::remove_dir_all(target);
            if let Some(previous) = &replaced {
                let _ = rename_retry(previous, target);
            }
            return Err(format!("the restored Trinity Core did not verify: {error}"));
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&stage);
    result?;
    Ok(format!("Restored Trinity {version}"))
}

impl Marker {
    fn marker_checksum_mismatch(&self, got: &str) -> bool {
        !self.dll_sha256.is_empty() && !self.dll_sha256.eq_ignore_ascii_case(got)
    }
}

/// Read the actual installed files and report the release version, ABI,
/// platform binary and compatibility. Nothing here trusts a hardcoded value.
pub fn status_of(dir: &Path) -> LocalStatus {
    status_of_for(dir, payload())
}

/// Inspect the installed folder against one explicit payload specification.
pub(crate) fn status_of_for(dir: &Path, spec: Payload) -> LocalStatus {
    let present = dir.is_dir();
    let binary_path = spec.file(dir);
    let mut status = LocalStatus {
        present,
        binary_path: binary_path.clone(),
        binary_name: spec.name().to_string(),
        ..LocalStatus::default()
    };
    let manifest = dir.join("plugin.json");
    let manifest_version = installed_version(dir);
    let manifest_abi = manifest_abi(dir);
    status.manifest_version = manifest_version.clone();

    let mut hard: Vec<String> = Vec::new();
    let mut file_sha = String::new();
    if present && manifest_version.is_none() {
        hard.push("plugin.json is missing or has no version".into());
    }

    let mut binary = None;
    if binary_path.is_file() {
        status.binary_present = true;
        match fs::read(&binary_path) {
            Ok(bytes) => {
                file_sha = sha256_hex(&bytes);
                let info = inspect_binary(&bytes, spec);
                status.format_ok = info.format_ok;
                status.has_interface = info.has_interface;
                status.has_version_interface = info.has_version_interface;
                status.binary_version = info.marker_version.clone();
                status.binary_abi = info.marker_abi;
                if let Some(why) = &info.format_error {
                    hard.push(format!("{} {why}", spec.path));
                }
                if !info.has_interface {
                    hard.push(format!(
                        "{} does not export trinity_get_interface",
                        spec.path
                    ));
                }
                if let Some(why) = &info.marker_error {
                    hard.push(format!(
                        "{} has an invalid version marker: {why}",
                        spec.path
                    ));
                }
                binary = Some(info);
            }
            Err(error) => hard.push(format!("reading {}: {error}", spec.path)),
        }
    } else if present {
        hard.push(format!("{} is missing", spec.path));
    }

    // The binary's own marker wins for detecting the version actually on disk.
    let (version, version_source) = match &status.binary_version {
        Some(version) => (
            Some(version.clone()),
            "binary embedded version marker".to_string(),
        ),
        None => (
            manifest_version.clone(),
            "plugin.json manifest (binary has no version marker)".to_string(),
        ),
    };
    status.version = version;
    status.version_source = version_source;
    if let (Some(shown), Some(from_binary), Some(from_manifest)) = (
        &status.version,
        &status.binary_version,
        &status.manifest_version,
    ) {
        if let (Some(a), Some(b)) = (
            updater::parse_version(from_binary),
            updater::parse_version(from_manifest),
        ) {
            if a != b || shown != from_manifest && updater::parse_version(shown) != Some(b) {
                hard.push(format!(
                    "the binary reports Trinity {from_binary}, but plugin.json says {from_manifest}"
                ));
            }
        }
    }

    // ABI range: manifest for the declared support range, binary marker for
    // what the binary itself reports. They must agree, and the host ABI must fit.
    match (manifest_abi, status.binary_abi) {
        (Some((min, max)), Some(abi)) => {
            status.abi_min = Some(min);
            status.abi_max = Some(max);
            status.abi_source = "plugin.json manifest and binary marker".into();
            if min == 0 || max < min {
                hard.push("plugin.json declares an invalid NXP ABI range".into());
            } else if abi < min || abi > max {
                hard.push(format!(
                    "the binary reports NXP ABI {abi}, outside plugin.json's range {min}–{max}"
                ));
            }
        }
        (Some((min, max)), None) => {
            status.abi_min = Some(min);
            status.abi_max = Some(max);
            status.abi_source = if status.binary_present {
                "plugin.json manifest (binary has no version marker)".into()
            } else {
                "plugin.json manifest".into()
            };
            if min == 0 || max < min {
                hard.push("plugin.json declares an invalid NXP ABI range".into());
            }
        }
        (None, Some(abi)) => {
            status.abi_min = Some(abi);
            status.abi_max = Some(abi);
            status.abi_source = "binary embedded marker".into();
        }
        (None, None) => {
            status.abi_source = "unknown".into();
            if present {
                hard.push("no readable NXP ABI metadata".into());
            }
        }
    }
    status.compatible = match (status.abi_min, status.abi_max) {
        (Some(min), Some(max)) if min > 0 && max >= min => {
            Some(abi_compatible(min, max, HOST_NXP_ABI))
        }
        _ => None,
    };

    // Integrity record and file checksum (from the bytes already read above).
    let marker = read_marker(dir);
    let mut integrity_issues = Vec::new();
    if manifest_version.is_none() {
        integrity_issues.push("plugin.json is missing or has no version".into());
    }
    if !status.binary_present {
        integrity_issues.push(format!("{} is missing", spec.path));
    } else if !status.format_ok {
        if let Some(info) = &binary {
            if let Some(why) = &info.format_error {
                integrity_issues.push(format!("{} {why}", spec.path));
            }
        }
    } else if !status.has_interface {
        integrity_issues.push(format!(
            "{} does not export trinity_get_interface",
            spec.path
        ));
    }
    if let Some(why) = binary.as_ref().and_then(|b| b.marker_error.as_ref()) {
        integrity_issues.push(format!("the version marker is invalid: {why}"));
    }
    let mut checksum_warning = false;
    match &marker {
        None => {
            if present {
                checksum_warning = true;
                status
                    .notes
                    .push("no launcher checksum record yet; reinstall to record one".into());
            }
        }
        Some(marker) => {
            if marker.marker_checksum_mismatch(&file_sha) {
                let issue =
                    "the library does not match the checksum recorded when it was installed"
                        .to_string();
                integrity_issues.push(issue.clone());
                hard.push(issue);
            }
            if !marker.version.is_empty()
                && status
                    .version
                    .as_deref()
                    .is_some_and(|v| v != marker.version)
            {
                let issue = format!(
                    "the checksum record names Trinity {}, but the installed files report {}",
                    marker.version,
                    status.version.as_deref().unwrap_or("unknown")
                );
                integrity_issues.push(issue.clone());
                hard.push(issue);
            }
        }
    }
    status.integrity = Integrity {
        version: manifest_version.unwrap_or_default(),
        dll_sha256: file_sha.clone(),
        recorded_sha256: marker.as_ref().map(|m| m.dll_sha256.clone()),
        ok: !file_sha.is_empty() && integrity_issues.is_empty(),
        issues: integrity_issues,
    };
    // De-duplicate hard issues, keeping order.
    let mut seen = Vec::new();
    for issue in hard {
        if !seen.contains(&issue) {
            seen.push(issue);
        }
    }
    status.issues = seen;
    if checksum_warning && status.notes.is_empty() {
        status
            .notes
            .push("no launcher checksum record yet; reinstall to record one".into());
    }
    status
}

fn manifest_abi(dir: &Path) -> Option<(u32, u32)> {
    let text = fs::read_to_string(dir.join("plugin.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let abi = value.get("abi")?;
    let min = abi.get("min")?.as_u64()?;
    let max = abi.get("max")?.as_u64()?;
    Some((min as u32, max as u32))
}

/// Verify the version, platform binary, embedded marker, ABI and checksum
/// record. A copy made by an older launcher has no record; that is a warning.
pub fn verify_installed(target: &Path) -> Integrity {
    status_of(target).integrity
}

fn verify_install_dir_for(
    dir: &Path,
    release: Option<&Release>,
    spec: Payload,
) -> Result<(), String> {
    let status = status_of_for(dir, spec);
    let version = status
        .version
        .clone()
        .ok_or("the installed folder has no Trinity version")?;
    if let Some(release) = release {
        if updater::parse_version(&version) != Some(release.version) {
            return Err(format!(
                "the installed folder says {version}, expected {}",
                release.version_text()
            ));
        }
    }
    if !status.binary_present {
        return Err(format!("the installed folder has no {}", spec.path));
    }
    if let Some(why) = inspect_issue(&status) {
        return Err(why);
    }
    let marker = read_marker(dir).ok_or("the installed folder has no checksum record")?;
    let got = updater::sha256_file(&spec.file(dir))?;
    if marker.marker_checksum_mismatch(&got) {
        return Err("the installed Trinity file does not match its recorded checksum".into());
    }
    if !marker.version.is_empty() && marker.version != version {
        return Err(format!(
            "the checksum record names {}, but the installed files report {version}",
            marker.version
        ));
    }
    if let Some((min, max)) = status.abi_min.zip(status.abi_max) {
        if !abi_compatible(min, max, HOST_NXP_ABI) {
            return Err(format!(
                "the installed Trinity supports NXP ABI {min}–{max}, but this runtime provides ABI {HOST_NXP_ABI}"
            ));
        }
    } else {
        return Err("the installed Trinity has no readable NXP ABI range".into());
    }
    if let Some(release) = release {
        if let Some((min, max)) = release.abi {
            if !abi_compatible(min, max, HOST_NXP_ABI) {
                return Err(format!(
                    "Trinity {} does not support this runtime's NXP ABI {HOST_NXP_ABI}",
                    release.version_text()
                ));
            }
            if (status.abi_min, status.abi_max) != (Some(min), Some(max)) {
                return Err(format!(
                    "the installed NXP ABI range {} does not match release.json's {min}–{max}",
                    status.abi_text()
                ));
            }
        }
    }
    Ok(())
}

fn inspect_issue(status: &LocalStatus) -> Option<String> {
    let spec = payload();
    if !status.format_ok {
        return Some(format!(
            "the installed {} is not a valid {} file",
            spec.path,
            match spec.kind {
                FileKind::WindowsPe => "Windows PE DLL",
                FileKind::Elf64 => "64-bit x86-64 ELF shared object",
            }
        ));
    }
    if !status.has_interface {
        return Some(format!(
            "the installed {} does not export trinity_get_interface",
            spec.path
        ));
    }
    for issue in &status.issues {
        if issue.contains("does not match")
            || issue.contains("invalid version marker")
            || issue.contains("inconsistent")
            || issue.contains("reports Trinity")
            || issue.contains("reports NXP ABI")
            || issue.contains("requires NXP ABI")
            || issue.contains("no readable NXP ABI")
            || issue.contains("invalid NXP ABI")
        {
            return Some(issue.clone());
        }
    }
    None
}

pub fn installed_version(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("plugin.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("version")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned)
}

pub fn read_marker(dir: &Path) -> Option<Marker> {
    let text = fs::read_to_string(dir.join(MARKER)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_marker(dir: &Path, marker: &Marker) -> Result<(), String> {
    let text = serde_json::to_string_pretty(marker).map_err(|e| e.to_string())?;
    atomic_write(&dir.join(MARKER), text.as_bytes())
}

/// Write the launcher-owned marker from the bundle module.
pub(crate) fn write_marker_public(dir: &Path, marker: &Marker) -> Result<(), String> {
    write_marker(dir, marker)
}

/// Remember a successful check on an installed copy. This is best-effort: a
/// read-only folder must not turn a successful GitHub check into an error.
fn record_check(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut marker = read_marker(dir).unwrap_or_else(|| Marker {
        version: installed_version(dir).unwrap_or_default(),
        dll_sha256: updater::sha256_file(&payload().file(dir)).unwrap_or_default(),
        ..Marker::default()
    });
    marker.last_checked = Some(now_secs());
    write_marker(dir, &marker)
}

/// Parse the game's current log for evidence that Trinity was loaded by the
/// runtime and initialized. A DLL on disk is not evidence of either.
pub fn runtime_evidence() -> Option<RuntimeEvidence> {
    let log = crate::engine::run_dir()?.join("weavecore.log");
    let bytes = fs::read(&log).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut evidence = RuntimeEvidence {
        log: log.clone(),
        modified: fs::metadata(&log).ok().and_then(|m| m.modified().ok()),
        ..RuntimeEvidence::default()
    };
    for line in text.lines() {
        if !(line.contains("TrinityCore") || line.contains("Trinity Core")) {
            continue;
        }
        if line.contains("loaded, starts") || line.contains("code mod started") {
            evidence.loaded = true;
        }
        if line.contains("registry online") {
            evidence.registry_online = true;
        }
        if line.contains("panel registered") {
            evidence.panel_registered = true;
        }
        if let Some((_, tail)) = line.split_once("Trinity Core ") {
            let version = tail.split_whitespace().next().unwrap_or_default();
            if updater::parse_version(version).is_some() {
                evidence.initialized = Some(version.to_string());
            }
            if let Some((_, after)) = tail.split_once(" on ") {
                let host = after.split_whitespace().next().unwrap_or_default();
                if !host.is_empty() {
                    evidence.host_id = Some(host.to_string());
                }
            }
            if let Some((_, after)) = tail.split_once("(nxmod-api-") {
                let api = after.split(')').next().unwrap_or_default();
                if !api.is_empty() {
                    evidence.host_api = Some(format!("nxmod-api-{api}"));
                }
            }
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("failed") || lower.contains("declined") || lower.contains("error") {
            evidence.error = Some(line.trim().to_string());
        }
    }
    Some(evidence)
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    for entry in fs::read_dir(from).map_err(|e| format!("reading {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            return Err(format!("the payload contains a link: {}", path.display()));
        }
        let dst = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&path, &dst)?;
        } else if kind.is_file() {
            fs::copy(&path, &dst)
                .map_err(|e| format!("copying {} to {}: {e}", path.display(), dst.display()))?;
        }
    }
    Ok(())
}

/// Copy the old folder's unowned files into the staged payload. Release files
/// already present in the payload win; the old DLL is never copied.
fn copy_user_files(old: &Path, new: &Path) -> Result<(), String> {
    for entry in fs::read_dir(old).map_err(|e| format!("reading {}: {e}", old.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.eq_ignore_ascii_case(MARKER) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        let dst = new.join(name);
        if kind.is_dir() {
            if name.eq_ignore_ascii_case("exefs") || name.eq_ignore_ascii_case("lib") {
                copy_user_files_special(&path, &dst)?;
            } else {
                copy_user_tree(&path, &dst)?;
            }
        } else if kind.is_file()
            && !dst.exists()
            && !name.eq_ignore_ascii_case("plugin.json")
            && !name.eq_ignore_ascii_case("emblemweave.json")
        {
            fs::copy(&path, &dst).map_err(|e| format!("keeping {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

fn copy_user_tree(from: &Path, to: &Path) -> Result<(), String> {
    for entry in fs::read_dir(from).map_err(|e| format!("reading {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let dst = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            copy_user_tree(&path, &dst)?;
        } else if kind.is_file() && !dst.exists() {
            fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
            fs::copy(&path, &dst).map_err(|e| format!("keeping {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// User-created configuration in `exefs/` or `lib/` is preserved; a loaded
/// library (Windows DLL, Linux shared object, or either Trinity payload name)
/// is release-owned and never copied into the new folder.
fn copy_user_files_special(from: &Path, to: &Path) -> Result<(), String> {
    for entry in fs::read_dir(from).map_err(|e| format!("reading {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let lower = name.to_ascii_lowercase();
        if lower == "trinity.dll" || lower == "libtrinity.so" {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            copy_user_tree(&path, &to.join(name))?;
        } else if kind.is_file() {
            fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
            let dst = to.join(name);
            if !dst.exists() {
                fs::copy(&path, &dst).map_err(|e| format!("keeping {}: {e}", path.display()))?;
            }
        }
    }
    Ok(())
}

/// Copy the current folder's user files into a restored backup, letting the
/// current settings win over the older copy. Release-owned payload files in the
/// backup are kept; only user configuration and extra files are overlaid.
fn copy_user_files_overriding(old: &Path, new: &Path) -> Result<(), String> {
    for entry in fs::read_dir(old).map_err(|e| format!("reading {}: {e}", old.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.eq_ignore_ascii_case(MARKER)
            || name.eq_ignore_ascii_case("plugin.json")
            || name.eq_ignore_ascii_case("emblemweave.json")
        {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        let dst = new.join(name);
        if kind.is_file() {
            let lower = name.to_ascii_lowercase();
            if lower == "trinity.dll" || lower == "libtrinity.so" {
                continue;
            }
            fs::create_dir_all(new).map_err(|e| format!("creating {}: {e}", new.display()))?;
            fs::copy(&path, &dst).map_err(|e| format!("keeping {}: {e}", path.display()))?;
        } else if kind.is_dir() {
            let lower = name.to_ascii_lowercase();
            fs::create_dir_all(&dst).map_err(|e| format!("creating {}: {e}", dst.display()))?;
            if lower == "exefs" || lower == "lib" {
                for child in fs::read_dir(&path).map_err(|e| e.to_string())? {
                    let child = child.map_err(|e| e.to_string())?;
                    let child_path = child.path();
                    let child_name = child.file_name();
                    let Some(child_name) = child_name.to_str() else {
                        continue;
                    };
                    let child_lower = child_name.to_ascii_lowercase();
                    if child_lower == "trinity.dll" || child_lower == "libtrinity.so" {
                        continue;
                    }
                    let ck = child.file_type().map_err(|e| e.to_string())?;
                    if ck.is_file() && !ck.is_symlink() {
                        fs::copy(&child_path, dst.join(child_name))
                            .map_err(|e| format!("keeping {}: {e}", child_path.display()))?;
                    }
                }
            } else {
                copy_tree_overriding(&path, &dst)?;
            }
        }
    }
    Ok(())
}

fn copy_tree_overriding(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    for entry in fs::read_dir(from).map_err(|e| format!("reading {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        let dst = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree_overriding(&path, &dst)?;
        } else if kind.is_file() {
            fs::copy(&path, &dst).map_err(|e| format!("keeping {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

fn files_under(root: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|e| format!("reading {}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                walk(root, &path, out)?;
            } else if kind.is_file() {
                if let Ok(relative) = path.strip_prefix(root) {
                    out.push(relative.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        Ok(())
    }
    walk(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

/// Write a file via a same-folder temporary and replace it. On Unix `rename`
/// atomically replaces the destination; on Windows `MoveFileExW` with
/// replace-existing does the same. The temporary is always cleaned on failure.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or("the destination has no parent folder")?;
    fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temporary = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        now_millis()
    ));
    let result = (|| {
        let mut file = File::create(&temporary)
            .map_err(|e| format!("writing {}: {e}", temporary.display()))?;
        file.write_all(bytes)
            .map_err(|e| format!("writing {}: {e}", temporary.display()))?;
        file.sync_all()
            .map_err(|e| format!("flushing {}: {e}", temporary.display()))?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o644);
            let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(mode));
        }
        replace_file(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(unix)]
fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    fs::rename(from, to).map_err(|e| format!("moving {} to {}: {e}", from.display(), to.display()))
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let wide = |p: &Path| -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let from_w = wide(from);
    let to_w = wide(to);
    let ok = unsafe {
        MoveFileExW(
            from_w.as_ptr(),
            to_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(format!(
            "replacing {}: {}",
            to.display(),
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() {
        fs::remove_file(to).map_err(|e| format!("replacing {}: {e}", to.display()))?;
    }
    fs::rename(from, to).map_err(|e| format!("moving {} to {}: {e}", from.display(), to.display()))
}

fn rename_retry(from: &Path, to: &Path) -> Result<(), String> {
    let mut last = None;
    for _ in 0..5 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) => last = Some(error),
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    Err(format!(
        "moving {} to {}: {}",
        from.display(),
        to.display(),
        last.map(|e| e.to_string()).unwrap_or_default()
    ))
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let mut path = dir.join(name);
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("{name} ({n})"));
    }
    path
}

fn safe_component(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn sha256_bytes(bytes: &[u8]) -> String {
    ew_format::hex(Sha256::digest(bytes))
}

/// SHA-256 hex digest for the bundle module.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    sha256_bytes(bytes)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn release() -> Release {
        Release {
            tag: "v0.3.0".into(),
            version: (0, 3, 0),
            published: "2026-11-30T04:05:50Z".into(),
            notes: "Registry".into(),
            page: "https://github.com/XiONDiGiTaL/Trinity/releases/tag/v0.3.0".into(),
            asset: Asset {
                name: format!("Trinity-v0.3.0{}", payload().asset_suffix),
                url: "https://example.com/a.zip".into(),
                size: Some(42),
                sha256: Some("a".repeat(64)),
            },
            sums: Asset {
                name: "SHA256SUMS".into(),
                url: "https://example.com/SHA256SUMS".into(),
                size: Some(100),
                sha256: None,
            },
            metadata: None,
            abi: None,
        }
    }

    /// A minimal binary of the right platform kind, with the exports and the
    /// embedded version/ABI marker the real release carries.
    fn sample_for(kind: FileKind, version: &str, abi: u32) -> Vec<u8> {
        let mut bytes = match kind {
            FileKind::WindowsPe => {
                let mut pe = vec![0u8; 1024];
                pe[..2].copy_from_slice(b"MZ");
                pe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
                pe[0x80..0x84].copy_from_slice(b"PE\0\0");
                pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes()); // x86-64
                pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // one section
                pe[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes()); // optional header size
                pe[0x96..0x98].copy_from_slice(&0x2022u16.to_le_bytes()); // DLL
                pe[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes()); // PE32+
                pe
            }
            FileKind::Elf64 => {
                let mut elf = vec![0u8; 64];
                elf[..4].copy_from_slice(b"\x7fELF");
                elf[4] = 2; // 64-bit
                elf[5] = 1; // little endian
                elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
                elf[18..20].copy_from_slice(&0x3eu16.to_le_bytes()); // x86-64
                elf
            }
        };
        bytes.extend_from_slice(
            b"trinity_get_interface\0trinity_version_string\0trinity_abi_version\0trinity_version_info\0",
        );
        bytes.extend_from_slice(format!("TRINITY_CORE:version={version};abi={abi};").as_bytes());
        bytes.resize(2048, 0);
        bytes
    }

    fn sample(kind: FileKind) -> Vec<u8> {
        sample_for(kind, "0.3.0", 1)
    }

    /// A legacy binary without the newer version interface/marker (like the
    /// original 0.3.0 Windows DLL); validation falls back to the manifest.
    fn legacy_sample(kind: FileKind) -> Vec<u8> {
        let mut bytes = match kind {
            FileKind::WindowsPe => {
                let mut pe = sample_for(kind, "0.3.0", 1);
                // Remove the marker and version export strings by clearing them.
                for needle in [
                    b"trinity_version_string".as_slice(),
                    b"trinity_abi_version",
                    b"trinity_version_info",
                ] {
                    if let Some(at) = pe.windows(needle.len()).position(|w| w == needle) {
                        for b in &mut pe[at..at + needle.len()] {
                            *b = b'x';
                        }
                    }
                }
                if let Some(at) = pe
                    .windows(b"TRINITY_CORE:version=".len())
                    .position(|w| w == b"TRINITY_CORE:version=")
                {
                    for b in &mut pe[at..at + 24] {
                        *b = b'x';
                    }
                }
                pe
            }
            FileKind::Elf64 => {
                let mut elf = vec![0u8; 64];
                elf[..4].copy_from_slice(b"\x7fELF");
                elf[4] = 2;
                elf[5] = 1;
                elf[16..18].copy_from_slice(&3u16.to_le_bytes());
                elf[18..20].copy_from_slice(&0x3eu16.to_le_bytes());
                elf.extend_from_slice(b"trinity_get_interface");
                elf.resize(2048, 0);
                elf
            }
        };
        bytes
    }

    fn staged_payload(root: &Path, version: &str) -> PathBuf {
        let dir = root.join("payload");
        let file = payload().file(&dir);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(
            dir.join("plugin.json"),
            serde_json::json!({
                "schema": 1,
                "id": "org.xion.trinity.core",
                "name": "Trinity Core",
                "version": version,
                "abi": {"min": 1, "max": 1},
                "entry": {"windows": "Trinity.dll"}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(payload().file(&dir), sample(payload().kind)).unwrap();
        fs::write(dir.join("docs/RELEASE.md"), "notes").unwrap();
        dir
    }

    fn installed(root: &Path, version: &str) -> PathBuf {
        let dir = root.join("mods").join("TrinityCore");
        fs::create_dir_all(payload().file(&dir).parent().unwrap()).unwrap();
        fs::write(
            dir.join("plugin.json"),
            format!(r#"{{"id":"org.xion.trinity.core","version":"{version}"}}"#),
        )
        .unwrap();
        fs::write(payload().file(&dir), b"MZold").unwrap();
        fs::write(dir.join(".nxp-settings.ini"), "trinity.enabled=1\n").unwrap();
        fs::write(dir.join("user-note.txt"), "mine").unwrap();
        dir
    }

    #[test]
    fn selects_the_runtime_asset_for_this_system() {
        let body = br#"{
            "tag_name": "v0.3.0",
            "published_at": "2026-11-30T04:05:50Z",
            "body": "Registry",
            "html_url": "https://github.com/XiONDiGiTaL/Trinity/releases/tag/v0.3.0",
            "assets": [
                {"name":"Trinity-v0.3.0-linux-x64.tar.gz","browser_download_url":"https://example.com/linux","size":1,"digest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                {"name":"SHA256SUMS","browser_download_url":"https://example.com/SHA256SUMS","size":2},
                {"name":"Trinity-v0.3.0-windows-x64.zip","browser_download_url":"https://example.com/win","size":3,"digest":"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
            ]
        }"#;
        let release = release_from_json(body).unwrap();
        assert_eq!(release.version, (0, 3, 0));
        assert_eq!(
            release.asset.name,
            format!("Trinity-v0.3.0{}", payload().asset_suffix)
        );
        assert!(
            release_from_json(body)
                .unwrap()
                .asset
                .name
                .ends_with(payload().asset_suffix),
            "the asset this system installs is the one it can load"
        );
        assert_eq!(release.sums.name, "SHA256SUMS");
        // The digest belongs to the asset the active game backend picks.
        let expected = if payload().kind == FileKind::Elf64 {
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        } else {
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        };
        assert_eq!(release.asset.sha256.as_deref(), Some(expected));
    }

    #[test]
    fn payload_selection_follows_the_game_backend() {
        if cfg!(windows) {
            assert_eq!(payload_for(true), WINDOWS_PAYLOAD);
            assert_eq!(payload_for(false), WINDOWS_PAYLOAD);
        } else {
            assert_eq!(payload_for(true), LINUX_PAYLOAD);
            assert_eq!(payload_for(false), WINDOWS_PAYLOAD);
        }
        let active = payload();
        if cfg!(windows) || !crate::engine::native_engine() {
            assert_eq!(active, WINDOWS_PAYLOAD);
        } else {
            assert_eq!(active, LINUX_PAYLOAD);
        }
    }

    #[test]
    fn rejects_a_release_without_sums_or_runtime_asset() {
        assert!(release_from_json(br#"{"tag_name":"v1.0.0","assets":[]}"#).is_err());
        assert!(release_from_json(br#"{"tag_name":"v1.0.0"}"#).is_err());
        assert!(release_from_json(b"not json").is_err());
    }

    #[test]
    fn sums_are_parsed_and_must_match_the_asset_digest() {
        let text = format!(
            "{}  Trinity-v0.3.0{}\n{} *other.zip\n",
            "a".repeat(64),
            payload().asset_suffix,
            "b".repeat(64)
        );
        let mut release = release();
        release.asset.sha256 = Some("a".repeat(64));
        assert_eq!(
            expected_archive_sha(&release, &text).unwrap(),
            "a".repeat(64)
        );
        release.asset.sha256 = Some("c".repeat(64));
        assert!(expected_archive_sha(&release, &text).is_err());
        assert!(expected_archive_sha(&release, "not a sums file").is_err());
    }

    #[test]
    fn unsafe_or_unexpected_paths_are_rejected() {
        assert!(allowed_payload_path("exefs/trinity.dll"));
        assert!(allowed_payload_path("docs/REGISTRY.md"));
        assert!(allowed_payload_path("lib/libtrinity.so"));
        assert!(allowed_payload_path("tools/trinity-compat"));
        assert!(allowed_payload_path("examples/notice_demo/plugin.json"));
        assert!(allowed_payload_path(
            "examples/notice_demo/nxpnoticedemo.dll"
        ));
        assert!(allowed_payload_path(
            "examples/notice_demo/libnxpnoticedemo.so"
        ));
        assert!(allowed_payload_dir("docs"));
        assert!(allowed_payload_dir("include/trinity"));
        assert!(allowed_payload_dir("lib"));
        assert!(allowed_payload_dir("tools"));
        assert!(allowed_payload_dir("examples/notice_demo"));
        assert!(!allowed_payload_path("exefs/other.dll"));
        assert!(!allowed_payload_path("lib/other.so"));
        assert!(!allowed_payload_path("tools/other"));
        assert!(!allowed_payload_path("examples/other_demo/plugin.json"));
        assert!(!allowed_payload_path("examples/notice_demo/extra.so"));
        assert!(!allowed_payload_path("romfs/evil.bin"));
        assert!(!allowed_payload_path("../outside"));
        assert!(!allowed_payload_dir("romfs"));
        assert!(!allowed_payload_dir("examples/other_demo"));
    }

    #[test]
    fn install_preserves_settings_and_keeps_a_backup() {
        let root = tempfile::tempdir().unwrap();
        let payload = staged_payload(root.path(), "0.3.0");
        let old = installed(root.path(), "0.2.0");
        let removed = root.path().join("mods-removed");
        let report = install_payload(&payload, &old, &removed, &release(), false).unwrap();
        assert_eq!(report.version, "0.3.0");
        assert!(report.backup.unwrap().is_dir());
        assert_eq!(installed_version(&old).as_deref(), Some("0.3.0"));
        assert_eq!(
            fs::read_to_string(old.join(".nxp-settings.ini")).unwrap(),
            "trinity.enabled=1\n"
        );
        assert_eq!(
            fs::read_to_string(old.join("user-note.txt")).unwrap(),
            "mine"
        );
        assert!(old.join("docs/RELEASE.md").is_file());
        assert_eq!(read_marker(&old).unwrap().version, "0.3.0");
        assert!(verify_installed(&old).ok);
    }

    #[test]
    fn refuses_to_downgrade_and_stages_while_the_library_is_in_use() {
        let root = tempfile::tempdir().unwrap();
        let staged = staged_payload(root.path(), "0.3.0");
        let old = installed(root.path(), "9.9.9");
        let removed = root.path().join("mods-removed");
        let error = install_payload(&staged, &old, &removed, &release(), false).unwrap_err();
        assert!(error.contains("newer"), "{error}");

        let other = root.path().join("other");
        let old = installed(&other, "0.2.0");
        let report = install_payload(&staged, &old, &removed, &release(), true).unwrap();
        assert!(report.pending);
        assert_eq!(installed_version(&old).as_deref(), Some("0.2.0"));
        assert_eq!(fs::read(payload().file(&old)).unwrap(), b"MZold");
        assert_eq!(pending_info(&removed).unwrap().version, "0.3.0");
        let note = apply_pending(&old, &removed).unwrap().unwrap();
        assert!(note.contains("0.3.0"), "{note}");
        assert_eq!(installed_version(&old).as_deref(), Some("0.3.0"));
        assert_eq!(
            fs::read_to_string(old.join(".nxp-settings.ini")).unwrap(),
            "trinity.enabled=1\n"
        );
        assert!(pending_info(&removed).is_none());
        assert!(verify_installed(&old).ok);
    }

    #[test]
    fn a_rejected_payload_leaves_the_installed_copy_intact() {
        let root = tempfile::tempdir().unwrap();
        let payload = staged_payload(root.path(), "0.3.0");
        let old = installed(root.path(), "0.2.0");
        let mut next = release();
        next.version = (0, 4, 0);
        next.tag = "v0.4.0".into();
        let error = install_payload(
            &payload,
            &old,
            &root.path().join("mods-removed"),
            &next,
            false,
        )
        .unwrap_err();
        assert!(error.contains("version"), "{error}");
        assert_eq!(installed_version(&old).as_deref(), Some("0.2.0"));
        assert_eq!(
            fs::read_to_string(old.join(".nxp-settings.ini")).unwrap(),
            "trinity.enabled=1\n"
        );
        assert_eq!(
            fs::read_to_string(old.join("user-note.txt")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn integrity_detects_a_changed_dll() {
        let root = tempfile::tempdir().unwrap();
        let staged = staged_payload(root.path(), "0.3.0");
        let target = root.path().join("mods/TrinityCore");
        let removed = root.path().join("mods-removed");
        install_payload(&staged, &target, &removed, &release(), false).unwrap();
        assert!(verify_installed(&target).ok);
        fs::write(payload().file(&target), b"MZtampered").unwrap();
        let integrity = verify_installed(&target);
        assert!(!integrity.ok);
        assert!(integrity.issues.iter().any(|i| i.contains("checksum")));
    }

    /// Live release check. Ignored by default because it uses the network;
    /// run it with `cargo test -p emblemweave trinity_update::tests::live_release -- --ignored`.
    #[test]
    #[ignore = "uses the official GitHub release"]
    fn live_release_downloads_and_installs() {
        let cache_dir = tempfile::tempdir().unwrap();
        let cache_file = cache_dir.path().join("cache.json");
        let release = check_latest_into(None, Some(&cache_file)).unwrap();
        assert!(release.version >= (0, 4, 0));
        assert_eq!(
            release.abi,
            Some((1, 1)),
            "release.json publishes the NXP ABI range"
        );
        let cache = read_cache_from(&cache_file);
        assert_eq!(cache.release.as_ref().unwrap().version, release.version);
        assert!(cache.checked_at.is_some());
        let payload = download(&release).unwrap();
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("mods/TrinityCore");
        let report = install_payload(
            &payload,
            &target,
            &root.path().join("mods-removed"),
            &release,
            false,
        )
        .unwrap();
        assert_eq!(report.version, release.version_text());
        assert!(verify_installed(&target).ok);
        assert!(target.join("docs/REGISTRY.md").is_file());
    }

    fn payload_zip(path: &Path, version: &str) -> String {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        let manifest = serde_json::json!({
            "schema": 1,
            "id": "org.xion.trinity.core",
            "name": "Trinity Core",
            "version": version,
            "abi": {"min": 1, "max": 1},
            "entry": {"windows": "Trinity.dll"}
        })
        .to_string();
        let dll = sample(payload().kind);
        let module = format!("TrinityCore/{}", payload().path);
        for (name, bytes) in [
            ("TrinityCore/plugin.json", manifest.as_bytes()),
            (module.as_str(), dll.as_slice()),
            ("TrinityCore/docs/RELEASE.md", b"notes"),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        updater::sha256_file(path).unwrap()
    }

    /// The installed copy must be byte-identical after a rejected update, with
    /// no backup, staging folder or extracted payload left beside it.
    fn assert_previous_copy_untouched(target: &Path, mods: &Path, removed: &Path) {
        assert_eq!(installed_version(target).as_deref(), Some("0.2.0"));
        assert_eq!(fs::read(payload().file(target)).unwrap(), b"MZold");
        assert_eq!(
            fs::read_to_string(target.join(".nxp-settings.ini")).unwrap(),
            "trinity.enabled=1\n"
        );
        assert_eq!(
            fs::read_to_string(target.join("user-note.txt")).unwrap(),
            "mine"
        );
        assert!(read_marker(target).is_none());
        let names: Vec<String> = fs::read_dir(mods)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["TrinityCore"]);
        assert!(!removed.exists());
    }

    #[test]
    fn a_rejected_payload_removes_the_staged_folder() {
        let root = tempfile::tempdir().unwrap();
        let archive = root
            .path()
            .join(format!("release{}", payload().asset_suffix));
        let sha = released_archive(&archive, "0.4.0");
        let mut rel = release();
        rel.asset.size = None;
        let error = unpack_verified(&archive, &rel, &sha).unwrap_err();
        assert!(error.contains("version"), "{error}");
        assert!(!root.path().join("payload").exists());
    }

    #[test]
    fn a_failed_download_or_checksum_never_touches_the_installed_copy() {
        let root = tempfile::tempdir().unwrap();
        let mods = root.path().join("mods");
        let target = installed(root.path(), "0.2.0");
        let removed = root.path().join("mods-removed");
        let download = root.path().join("download");
        fs::create_dir_all(&download).unwrap();
        let archive = download.join(format!("release{}", payload().asset_suffix));
        let mut release = release();
        release.asset.size = None;

        // The download never produced a file at all.
        let error = install_archive(
            &archive,
            &release,
            &"0".repeat(64),
            &target,
            &removed,
            false,
        )
        .unwrap_err();
        assert!(error.contains("download is missing"), "{error}");
        assert_previous_copy_untouched(&target, &mods, &removed);

        // curl wrote a partial file and the published size catches it.
        fs::write(&archive, b"PK").unwrap();
        let mut sized = release.clone();
        sized.asset.size = Some(42);
        let error = install_archive(&archive, &sized, &"0".repeat(64), &target, &removed, false)
            .unwrap_err();
        assert!(error.contains("incomplete"), "{error}");
        assert_previous_copy_untouched(&target, &mods, &removed);

        // A complete download whose bytes do not match SHA256SUMS.
        fs::write(&archive, b"not the released archive").unwrap();
        let error = install_archive(
            &archive,
            &release,
            &"0".repeat(64),
            &target,
            &removed,
            false,
        )
        .unwrap_err();
        assert!(error.contains("does not match SHA256SUMS"), "{error}");
        assert!(!download.join("payload").exists());
        assert_previous_copy_untouched(&target, &mods, &removed);

        // Control: the same path installs once the archive verifies.
        let expected = released_archive(&archive, "0.3.0");
        let report =
            install_archive(&archive, &release, &expected, &target, &removed, false).unwrap();
        assert_eq!(report.version, "0.3.0");
        assert_eq!(installed_version(&target).as_deref(), Some("0.3.0"));
        assert_eq!(
            fs::read_to_string(target.join(".nxp-settings.ini")).unwrap(),
            "trinity.enabled=1\n"
        );
        assert!(report.backup.unwrap().is_dir());
    }

    #[test]
    fn archive_with_a_traversal_entry_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("bad.zip");
        let file = File::create(&archive).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("TrinityCore/../outside.txt", options)
            .unwrap();
        zip.write_all(b"no").unwrap();
        zip.finish().unwrap();
        let dest = root.path().join("out");
        assert!(extract_zip(&archive, &dest).is_err());
        assert!(!root.path().join("outside.txt").exists());
    }

    /// Small synthetic payloads for the extraction tests.
    fn zip_with(path: &Path, entries: &[(&str, &[u8])], link: Option<&str>) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        if let Some(name) = link {
            let link_opts = zip::write::SimpleFileOptions::default();
            zip.add_symlink(name, "../../outside", link_opts).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn a_normal_payload_extracts_into_nested_folders() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("ok.zip");
        zip_with(
            &archive,
            &[
                ("TrinityCore/plugin.json", b"{}"),
                ("TrinityCore/docs/RELEASE.md", b"notes"),
                (
                    "TrinityCore/examples/notice_demo/plugin.json",
                    b"notice demo",
                ),
                (
                    "TrinityCore/examples/notice_demo/NxpNoticeDemo.dll",
                    b"demo dll",
                ),
            ],
            None,
        );
        let dest = root.path().join("out");
        extract_zip(&archive, &dest).unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("docs/RELEASE.md")).unwrap(),
            "notes"
        );
        assert_eq!(
            fs::read_to_string(dest.join("examples/notice_demo/plugin.json")).unwrap(),
            "notice demo"
        );
        assert!(
            dest.join("examples/notice_demo/NxpNoticeDemo.dll")
                .is_file(),
            "the notice demo is an example payload"
        );
        assert!(
            dest.join("plugin.json").is_file(),
            "the payload root is flattened in"
        );
    }

    #[test]
    fn an_empty_archive_is_accepted() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("empty.zip");
        zip_with(&archive, &[], None);
        let dest = root.path().join("out");
        extract_zip(&archive, &dest).unwrap();
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    #[test]
    fn a_truncated_archive_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("truncated.zip");
        zip_with(
            &archive,
            &[("TrinityCore/exefs/Trinity.dll", &[b'M'; 2048])],
            None,
        );
        let bytes = fs::read(&archive).unwrap();
        fs::write(&archive, &bytes[..bytes.len() - 32]).unwrap();
        assert!(extract_zip(&archive, &root.path().join("out")).is_err());
    }

    #[test]
    fn a_duplicate_entry_name_is_refused_by_the_writer() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("dup.zip");
        let file = File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("TrinityCore/docs/RELEASE.md", options)
            .unwrap();
        zip.write_all(b"one").unwrap();
        assert!(
            zip.start_file("TrinityCore/docs/RELEASE.md", options)
                .is_err(),
            "zip 9 refuses a duplicate name, so a generated payload cannot carry one"
        );
        let _ = zip.finish();
    }

    #[test]
    fn a_symlink_entry_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("link.zip");
        zip_with(
            &archive,
            &[("TrinityCore/plugin.json", b"{}")],
            Some("TrinityCore/docs/link.md"),
        );
        let dest = root.path().join("out");
        let err = extract_zip(&archive, &dest).unwrap_err();
        assert!(err.contains("symbolic link"), "{err}");
        assert!(!dest.join("docs/link.md").exists());
    }

    #[test]
    fn an_entry_over_the_file_limit_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("big.zip");
        let big = vec![0u8; MAX_ENTRY_BYTES as usize + 1];
        zip_with(&archive, &[("TrinityCore/docs/big.md", &big)], None);
        let dest = root.path().join("out");
        let err = extract_zip(&archive, &dest).unwrap_err();
        assert!(err.contains("larger than"), "{err}");
        assert!(
            !dest.join("docs/big.md").exists(),
            "the oversized entry was written"
        );
    }

    /// A release profile, so a payload can be checked for the version it claims.
    fn manifest_with_abi(version: &str, min: u32, max: u32) -> String {
        serde_json::json!({
            "schema": 1,
            "id": "org.xion.trinity.core",
            "name": "Trinity Core",
            "version": version,
            "abi": {"min": min, "max": max},
            "entry": {"windows": "Trinity.dll", "linux": "libTrinity.so"}
        })
        .to_string()
    }

    fn manifest(version: &str) -> String {
        serde_json::json!({
            "schema": 1,
            "id": "org.xion.trinity.core",
            "name": "Trinity Core",
            "version": version,
            "abi": {"min": 1, "max": 1},
            "entry": {"windows": "Trinity.dll", "linux": "libTrinity.so"}
        })
        .to_string()
    }

    #[test]
    fn a_linux_payload_needs_a_64_bit_x86_64_shared_object() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("payload");
        let file = LINUX_PAYLOAD.file(&dir);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(dir.join("plugin.json"), manifest("0.3.0")).unwrap();
        let good = sample(FileKind::Elf64);
        fs::write(&file, &good).unwrap();
        assert!(
            validate_payload(&dir, &release(), LINUX_PAYLOAD).is_ok(),
            "lib/libTrinity.so as a 64-bit ELF is the payload Linux installs"
        );

        // A 32-bit file, another machine, and an executable instead of a shared object each say why.
        let mut elf32 = good.clone();
        elf32[4] = 1;
        fs::write(&file, &elf32).unwrap();
        let error = validate_payload(&dir, &release(), LINUX_PAYLOAD).unwrap_err();
        assert!(error.contains("64-bit"), "{error}");

        let mut arm = good.clone();
        arm[18..20].copy_from_slice(&0xb7u16.to_le_bytes());
        fs::write(&file, &arm).unwrap();
        let error = validate_payload(&dir, &release(), LINUX_PAYLOAD).unwrap_err();
        assert!(error.contains("x86-64"), "{error}");

        let mut exe = good.clone();
        exe[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        fs::write(&file, &exe).unwrap();
        let error = validate_payload(&dir, &release(), LINUX_PAYLOAD).unwrap_err();
        assert!(error.contains("shared object"), "{error}");

        // A Windows DLL in the Linux folder is refused, not installed.
        fs::write(&file, sample(FileKind::WindowsPe)).unwrap();
        let error = validate_payload(&dir, &release(), LINUX_PAYLOAD).unwrap_err();
        assert!(error.contains("ELF"), "{error}");
    }

    #[test]
    fn a_windows_payload_still_needs_a_pe() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("payload");
        let file = WINDOWS_PAYLOAD.file(&dir);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(dir.join("plugin.json"), manifest("0.3.0")).unwrap();
        fs::write(&file, sample(FileKind::WindowsPe)).unwrap();
        assert!(validate_payload(&dir, &release(), WINDOWS_PAYLOAD).is_ok());
        fs::write(&file, sample(FileKind::Elf64)).unwrap();
        let error = validate_payload(&dir, &release(), WINDOWS_PAYLOAD).unwrap_err();
        assert!(error.contains("Windows PE"), "{error}");
    }

    /// The released archive this system installs, in its own format, and its sha256.
    fn released_archive(path: &Path, version: &str) -> String {
        if payload().archive == ArchiveKind::TarGz {
            let bytes = sample(payload().kind);
            let module = format!("TrinityCore/{}", payload().path);
            let profile = manifest(version);
            tar_gz_with(
                path,
                &[
                    ("TrinityCore/plugin.json", profile.as_bytes()),
                    (module.as_str(), bytes.as_slice()),
                    ("TrinityCore/docs/RELEASE.md", b"notes"),
                ],
                None,
            );
            updater::sha256_file(path).unwrap()
        } else {
            payload_zip(path, version)
        }
    }

    /// A `tar.gz` payload for the Linux release, built the way the Trinity packer builds it.
    fn tar_gz_with(path: &Path, entries: &[(&str, &[u8])], link: Option<(&str, &str)>) {
        let entries: Vec<(&str, &[u8], u32)> = entries
            .iter()
            .map(|(name, bytes)| (*name, *bytes, 0o644))
            .collect();
        tar_gz_with_modes(path, &entries, link);
    }

    fn tar_gz_with_modes(path: &Path, entries: &[(&str, &[u8], u32)], link: Option<(&str, &str)>) {
        let file = File::create(path).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, bytes, mode) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(*mode);
            header.set_cksum();
            tar.append_data(&mut header, name, *bytes).unwrap();
        }
        if let Some((name, target)) = link {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            header.set_cksum();
            tar.append_link(&mut header, name, target).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn a_tar_gz_payload_extracts_into_lib_and_validates() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("release.tar.gz");
        let module = format!("TrinityCore/{}", LINUX_PAYLOAD.path);
        let elf = sample(FileKind::Elf64);
        let profile = manifest("0.3.0");
        tar_gz_with_modes(
            &archive,
            &[
                ("TrinityCore/plugin.json", profile.as_bytes(), 0o644),
                (module.as_str(), elf.as_slice(), 0o755),
                ("TrinityCore/docs/RELEASE.md", b"notes", 0o644),
                (
                    "TrinityCore/examples/notice_demo/plugin.json",
                    b"notice demo",
                    0o644,
                ),
                (
                    "TrinityCore/examples/notice_demo/libNxpNoticeDemo.so",
                    b"demo so",
                    0o755,
                ),
                ("TrinityCore/tools/trinity-compat", b"helper", 0o755),
            ],
            None,
        );
        let dest = root.path().join("out");
        extract_archive(&archive, &dest, LINUX_PAYLOAD).unwrap();
        assert!(
            LINUX_PAYLOAD.file(&dest).is_file(),
            "lib/libTrinity.so is unpacked"
        );
        assert!(dest.join("examples/notice_demo/plugin.json").is_file());
        assert!(dest
            .join("examples/notice_demo/libNxpNoticeDemo.so")
            .is_file());
        assert!(dest.join("tools/trinity-compat").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let helper = fs::metadata(dest.join("tools/trinity-compat")).unwrap();
            assert_ne!(
                helper.permissions().mode() & 0o111,
                0,
                "the installed trinity-compat helper keeps its execute bit"
            );
            let docs = fs::metadata(dest.join("docs/RELEASE.md")).unwrap();
            assert_eq!(
                docs.permissions().mode() & 0o111,
                0,
                "regular payload files stay non-executable"
            );
        }
        assert!(validate_payload(&dest, &release(), LINUX_PAYLOAD).is_ok());
    }

    #[test]
    fn a_tar_gz_traversal_or_symlink_is_refused() {
        // The traversal rule itself, since tar's writer refuses to build such an archive.
        let error = payload_entry("TrinityCore/../outside.txt").unwrap_err();
        assert!(error.contains("unsafe path"), "{error}");
        assert!(payload_entry("/etc/passwd").is_err());
        assert!(payload_entry("Other/x.lib").is_err());
        let relative = payload_entry("TrinityCore/lib/libTrinity.so")
            .unwrap()
            .expect("a payload file");
        assert_eq!(entry_key(&relative), "lib/libtrinity.so");

        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("out");
        let linked = root.path().join("link.tar.gz");
        tar_gz_with(
            &linked,
            &[("TrinityCore/plugin.json", b"{}")],
            Some(("TrinityCore/lib/libTrinity.so", "../../outside.so")),
        );
        let error = extract_archive(&linked, &dest, LINUX_PAYLOAD).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
    }
    fn working_installed(root: &Path, version: &str) -> PathBuf {
        let dir = root.join("mods").join("TrinityCore");
        let file = payload().file(&dir);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            dir.join("plugin.json"),
            format!(
                r#"{{"id":"org.xion.trinity.core","version":"{version}","abi":{{"min":1,"max":1}}}}"#
            ),
        )
        .unwrap();
        let bytes = sample_for(payload().kind, version, 1);
        fs::write(&file, &bytes).unwrap();
        fs::write(dir.join(".nxp-settings.ini"), "trinity.enabled=1\n").unwrap();
        fs::write(dir.join("user-note.txt"), "mine").unwrap();
        let marker = Marker {
            version: version.into(),
            tag: format!("v{version}"),
            dll_sha256: sha256_hex(&bytes),
            files: vec!["plugin.json".into(), payload().path.into()],
            last_checked: None,
            last_update: Some(1),
            abi_min: Some(1),
            abi_max: Some(1),
            binary_version: Some(version.into()),
            version_source: Some("binary marker".into()),
        };
        write_marker(&dir, &marker).unwrap();
        dir
    }

    #[test]
    fn binary_inspection_reads_release_abi_and_exports() {
        let bytes = sample_for(FileKind::Elf64, "0.4.2", 1);
        let info = inspect_binary(&bytes, LINUX_PAYLOAD);
        assert!(info.format_ok && info.has_interface && info.has_version_interface);
        assert_eq!(info.marker_version.as_deref(), Some("0.4.2"));
        assert_eq!(info.marker_abi, Some(1));
        assert_eq!(info.reported_version(), Some((0, 4, 2)));
        assert_eq!(
            parse_version_marker(&bytes).unwrap(),
            Some(("0.4.2".into(), 1))
        );
        // Legacy binaries without the version interface are still recognised
        // by format and export; their version comes from the manifest.
        let legacy = legacy_sample(FileKind::Elf64);
        assert!(parse_version_marker(&legacy).unwrap().is_none());
        let legacy_info = inspect_binary(&legacy, LINUX_PAYLOAD);
        assert!(legacy_info.format_ok && legacy_info.has_interface);
        assert!(!legacy_info.has_version_interface);
        // A binary that claims the version interface but has no marker is corrupt.
        let mut fake = legacy.clone();
        fake.extend_from_slice(b"trinity_version_string");
        let fake_info = inspect_binary(&fake, LINUX_PAYLOAD);
        assert!(fake_info.marker_error.is_some());
        // Conflicting markers are refused.
        let mut conflict = bytes.clone();
        conflict.extend_from_slice(b"TRINITY_CORE:version=0.5.0;abi=1;");
        assert!(parse_version_marker(&conflict).is_err());
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("payload");
        fs::create_dir_all(LINUX_PAYLOAD.file(&dir).parent().unwrap()).unwrap();
        fs::write(dir.join("plugin.json"), manifest("0.3.0")).unwrap();
        fs::write(LINUX_PAYLOAD.file(&dir), legacy_sample(FileKind::Elf64)).unwrap();
        assert!(validate_payload(&dir, &release(), LINUX_PAYLOAD).is_ok());
    }

    #[test]
    fn binary_validation_rejects_wrong_architecture_and_corruption() {
        // PE: valid x64 DLL fixture, then wrong machine, non-DLL and bad magic.
        assert!(WINDOWS_PAYLOAD.check(&sample(FileKind::WindowsPe)).is_ok());
        let mut pe = sample(FileKind::WindowsPe);
        let mut arm = pe.clone();
        arm[0x84..0x86].copy_from_slice(&0xaa64u16.to_le_bytes());
        assert!(WINDOWS_PAYLOAD.check(&arm).unwrap_err().contains("x86-64"));
        let mut not_dll = pe.clone();
        not_dll[0x96..0x98].copy_from_slice(&0x0022u16.to_le_bytes());
        assert!(WINDOWS_PAYLOAD.check(&not_dll).unwrap_err().contains("DLL"));
        let mut pe32 = pe.clone();
        pe32[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        assert!(WINDOWS_PAYLOAD.check(&pe32).unwrap_err().contains("64-bit"));
        assert!(WINDOWS_PAYLOAD.check(b"MZ truncated").is_err());
        assert!(WINDOWS_PAYLOAD.check(&b"MZ".repeat(600)).is_err());
        // ELF: wrong class, machine or type, and plain text/corrupt files.
        let elf = sample(FileKind::Elf64);
        let mut elf32 = elf.clone();
        elf32[4] = 1;
        assert!(LINUX_PAYLOAD.check(&elf32).unwrap_err().contains("64-bit"));
        let mut arm = elf.clone();
        arm[18..20].copy_from_slice(&0xb7u16.to_le_bytes());
        assert!(LINUX_PAYLOAD.check(&arm).unwrap_err().contains("x86-64"));
        let mut exe = elf.clone();
        exe[16..18].copy_from_slice(&2u16.to_le_bytes());
        assert!(LINUX_PAYLOAD
            .check(&exe)
            .unwrap_err()
            .contains("shared object"));
        assert!(LINUX_PAYLOAD.check(b"not a module").is_err());
        assert!(LINUX_PAYLOAD.check(&[]).is_err());
        // A binary marker that disagrees with the release version is refused.
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("payload");
        fs::create_dir_all(LINUX_PAYLOAD.file(&dir).parent().unwrap()).unwrap();
        fs::write(dir.join("plugin.json"), manifest("0.3.0")).unwrap();
        fs::write(
            LINUX_PAYLOAD.file(&dir),
            sample_for(FileKind::Elf64, "0.4.0", 1),
        )
        .unwrap();
        let error = validate_payload(&dir, &release(), LINUX_PAYLOAD).unwrap_err();
        assert!(error.contains("reports version 0.4.0"), "{error}");
    }

    #[test]
    fn install_refuses_a_release_asset_for_the_other_game_backend() {
        let root = tempfile::tempdir().unwrap();
        let old = working_installed(root.path(), "0.3.0");
        let removed = root.path().join("mods-removed");
        let staged = root.path().join("staged");
        let mut foreign = release();
        let other_suffix = if payload().kind == FileKind::WindowsPe {
            LINUX_PAYLOAD.asset_suffix
        } else {
            WINDOWS_PAYLOAD.asset_suffix
        };
        foreign.asset.name = format!("Trinity-v0.3.0{other_suffix}");
        let error = install_payload(&staged, &old, &removed, &foreign, false).unwrap_err();
        assert!(error.contains("does not match the active"), "{error}");
        assert_eq!(read_marker(&old).unwrap().version, "0.3.0");
        assert_eq!(
            fs::read_to_string(old.join("user-note.txt")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn status_reads_installed_files_and_keeps_version_and_abi_separate() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("mods/TrinityCore");
        assert_eq!(status_of(&dir).state(None), VersionState::Missing);
        let dir = working_installed(root.path(), "0.3.0");
        let current = status_of(&dir);
        assert!(current.valid());
        assert_eq!(current.version.as_deref(), Some("0.3.0"));
        assert!(current.version_source.contains("binary"));
        assert_eq!(current.abi_min, Some(1));
        assert_eq!(current.abi_max, Some(1));
        assert_eq!(current.compatible, Some(true));
        assert_eq!(current.binary_abi, Some(1));
        assert!(current.has_version_interface);
        assert_eq!(current.binary_name, payload().name());
        assert_eq!(current.state(None), VersionState::Current);

        // The binary marker wins over a lying manifest, and the mismatch is invalid.
        fs::write(dir.join("plugin.json"), manifest("9.9.9")).unwrap();
        let lying = status_of(&dir);
        assert_eq!(lying.version.as_deref(), Some("0.3.0"));
        assert!(
            lying
                .issues
                .iter()
                .any(|i| i.contains("plugin.json says 9.9.9")),
            "{:?}",
            lying.issues
        );
        assert_eq!(lying.state(None), VersionState::Invalid);

        // Missing binary and corrupt binary are both detected from the files.
        fs::remove_file(payload().file(&dir)).unwrap();
        let missing = status_of(&dir);
        assert!(!missing.binary_present);
        assert!(missing.issues.iter().any(|i| i.contains("is missing")));
        assert_eq!(missing.state(None), VersionState::Invalid);
        let dir = working_installed(&root.path().join("corrupt"), "0.3.0");
        fs::write(payload().file(&dir), b"truncated").unwrap();
        let corrupt = status_of(&dir);
        assert!(!corrupt.format_ok);
        assert_eq!(corrupt.state(None), VersionState::Invalid);

        // ABI version is reported separately, and an incompatible range is invalid.
        let dir = root.path().join("mods/TrinityCore");
        fs::write(
            dir.join("plugin.json"),
            r#"{"id":"org.xion.trinity.core","version":"0.3.0","abi":{"min":2,"max":2}}"#,
        )
        .unwrap();
        let bytes = sample_for(payload().kind, "0.3.0", 2);
        fs::write(payload().file(&dir), &bytes).unwrap();
        let marker = Marker {
            version: "0.3.0".into(),
            tag: "v0.3.0".into(),
            dll_sha256: sha256_hex(&bytes),
            abi_min: Some(2),
            abi_max: Some(2),
            binary_version: Some("0.3.0".into()),
            version_source: Some("binary marker".into()),
            ..Marker::default()
        };
        write_marker(&dir, &marker).unwrap();
        let incompatible = status_of(&dir);
        assert_eq!(incompatible.abi_min, Some(2));
        assert_eq!(incompatible.compatible, Some(false));
        assert_eq!(incompatible.version.as_deref(), Some("0.3.0"));
        assert_eq!(incompatible.state(None), VersionState::Incompatible);
    }

    #[test]
    fn status_and_release_compare_outdated_current_and_newer() {
        let root = tempfile::tempdir().unwrap();
        let dir = working_installed(root.path(), "0.3.0");
        let status = status_of(&dir);
        let mut rel = release();
        rel.version = (0, 3, 0);
        assert_eq!(status.state(Some(&rel)), VersionState::Current);
        rel.version = (0, 4, 0);
        assert_eq!(status.state(Some(&rel)), VersionState::Outdated);
        let dir = working_installed(&root.path().join("newer"), "9.0.0");
        let status = status_of(&dir);
        assert_eq!(status.state(Some(&rel)), VersionState::Newer);
    }

    #[test]
    fn stable_release_filtering_and_release_metadata() {
        let assets = r#"
            "assets": [
                {"name":"Trinity-v0.4.0-linux-x64.tar.gz","browser_download_url":"https://example.com/linux","size":1},
                {"name":"Trinity-v0.4.0-windows-x64.zip","browser_download_url":"https://example.com/win","size":2},
                {"name":"SHA256SUMS","browser_download_url":"https://example.com/SHA256SUMS","size":3},
                {"name":"release.json","browser_download_url":"https://example.com/release.json","size":4,"digest":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}
            ]"#;
        let stable = format!(r#"{{"tag_name":"v0.4.0",{assets}}}"#);
        let parsed = release_from_json(stable.as_bytes()).unwrap();
        assert_eq!(parsed.version, (0, 4, 0));
        assert!(parsed.metadata.is_some());
        assert_eq!(
            parsed.abi, None,
            "ABI is read from release.json, not the API listing"
        );
        let meta = serde_json::json!({
            "version": "0.4.0",
            "tag": "v0.4.0",
            "architectures": ["windows-x64", "linux-x64"],
            "abi": {"min": 1, "max": 1}
        });
        let bytes = serde_json::to_vec(&meta).unwrap();
        assert_eq!(release_metadata_from_json(&bytes, &parsed).unwrap(), (1, 1));
        let mut wrong = meta.clone();
        wrong["version"] = "9.9.9".into();
        assert!(release_metadata_from_json(&serde_json::to_vec(&wrong).unwrap(), &parsed).is_err());
        let mut wrong_abi = meta.clone();
        wrong_abi["abi"] = serde_json::json!({"min": 0, "max": 0});
        assert!(
            release_metadata_from_json(&serde_json::to_vec(&wrong_abi).unwrap(), &parsed).is_err()
        );
        let mut wrong_arch = meta;
        wrong_arch["architectures"] = serde_json::json!(["windows-x64"]);
        if payload().kind == FileKind::Elf64 {
            assert!(
                release_metadata_from_json(&serde_json::to_vec(&wrong_arch).unwrap(), &parsed)
                    .is_err()
            );
        }
        // Drafts, prereleases and prerelease-looking tags are never accepted.
        for body in [
            format!(r#"{{"tag_name":"v0.4.0","prerelease":true,{assets}}}"#),
            format!(r#"{{"tag_name":"v0.4.0","draft":true,{assets}}}"#),
            format!(r#"{{"tag_name":"v0.4.0-rc.1",{assets}}}"#),
            format!(r#"{{"tag_name":"v0.4.0-beta.2",{assets}}}"#),
            format!(r#"{{"tag_name":"nightly",{assets}}}"#),
        ] {
            assert!(release_from_json(body.as_bytes()).is_err(), "{body}");
        }
        // A release missing this platform's archive is refused with a clear error.
        let other_only = r#"{"tag_name":"v0.4.0","assets":[
            {"name":"Trinity-v0.4.0-other-x64.zip","browser_download_url":"https://example.com/x","size":1},
            {"name":"SHA256SUMS","browser_download_url":"https://example.com/SHA256SUMS","size":2}
        ]}"#;
        let error = release_from_json(other_only.as_bytes()).unwrap_err();
        assert!(error.contains("runtime archive"), "{error}");
        // Plain HTTP assets are refused.
        let insecure = format!(
            r#"{{"tag_name":"v0.4.0","assets":[
            {{"name":"Trinity-v0.4.0{}","browser_download_url":"http://example.com/a","size":1}},
            {{"name":"SHA256SUMS","browser_download_url":"https://example.com/SHA256SUMS","size":2}}
        ]}}"#,
            payload().asset_suffix
        );
        assert!(release_from_json(insecure.as_bytes()).is_err());
    }

    #[test]
    fn compatibility_blocks_incompatible_releases_before_touching_installed_copy() {
        assert!(abi_compatible(1, 1, HOST_NXP_ABI));
        assert!(abi_compatible(1, 2, HOST_NXP_ABI));
        assert!(!abi_compatible(2, 3, HOST_NXP_ABI));
        assert!(!abi_compatible(0, 0, HOST_NXP_ABI));
        let root = tempfile::tempdir().unwrap();
        let staged = staged_payload(root.path(), "0.3.0");
        let old = working_installed(&root.path().join("old"), "0.2.0");
        let removed = root.path().join("mods-removed");
        let base = release();
        let mut bad = base.clone();
        bad.abi = Some((2, 2));
        assert!(check_release_compatibility(&bad).is_err());
        let error = install_payload(&staged, &old, &removed, &bad, false).unwrap_err();
        assert!(error.contains("NXP ABI"), "{error}");
        assert_eq!(installed_version(&old).as_deref(), Some("0.2.0"));
        // Manifest declaring an ABI range that excludes this runtime is refused.
        fs::write(staged.join("plugin.json"), manifest_with_abi("0.3.0", 2, 2)).unwrap();
        let error = validate_payload(&staged, &base, payload()).unwrap_err();
        assert!(error.contains("provides ABI 1"), "{error}");
        // Mismatch between release.json and the payload manifest is refused.
        fs::write(staged.join("plugin.json"), manifest("0.3.0")).unwrap();
        let mut mismatched = base.clone();
        mismatched.abi = Some((1, 2));
        let error = validate_payload(&staged, &mismatched, payload()).unwrap_err();
        assert!(error.contains("release.json says 1–2"), "{error}");
    }

    #[test]
    fn cache_round_trip_freshness_and_auto_check_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cache.json");
        let rel = release();
        let cache = UpdateCache {
            checked_at: Some(1_000),
            last_attempt: Some(1_000),
            release: Some(CachedRelease::from(&rel)),
        };
        write_cache_to(&path, &cache).unwrap();
        let read = read_cache_from(&path);
        assert_eq!(read, cache);
        let restored = read.release.as_ref().unwrap().to_release();
        assert_eq!(restored.version, rel.version);
        assert_eq!(restored.asset, rel.asset);
        assert_eq!(restored.sums, rel.sums);
        assert!(cache_is_fresh(Some(1_000), 1_000 + 24 * 3600 - 1, 24));
        assert!(!cache_is_fresh(Some(1_000), 1_000 + 24 * 3600, 24));
        assert!(!cache_is_fresh(None, 1_000, 24));
        // Clamp keeps a bad interval from causing a request storm.
        assert!(cache_is_fresh(Some(1_000), 1_000 + 3_599, 0));
        // A corrupt or missing cache is ignored, not fatal.
        fs::write(&path, b"not json").unwrap();
        assert_eq!(read_cache_from(&path), UpdateCache::default());
        assert_eq!(
            read_cache_from(&root.path().join("absent.json")),
            UpdateCache::default()
        );
        // Automatic-check preference and interval are saved with the config.
        let defaults = crate::config::Updates::default();
        assert!(defaults.trinity_check);
        assert_eq!(defaults.trinity_check_interval_hours, 24);
        let legacy: crate::config::Updates =
            serde_json::from_str(r#"{"check":true,"mods":false,"skipped":""}"#).unwrap();
        assert!(legacy.trinity_check);
        assert_eq!(legacy.trinity_check_interval_hours, 24);
        let disabled = crate::config::Updates {
            trinity_check: false,
            trinity_check_interval_hours: 6,
            ..crate::config::Updates::default()
        };
        let saved = serde_json::to_string(&disabled).unwrap();
        let back: crate::config::Updates = serde_json::from_str(&saved).unwrap();
        assert!(!back.trinity_check);
        assert_eq!(back.trinity_check_interval_hours, 6);
    }

    #[test]
    fn atomic_write_replaces_without_leaving_temporary_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("lib/libTrinity.so");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"old bytes").unwrap();
        atomic_write(&path, b"new bytes").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new bytes");
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["libTrinity.so"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(fs::metadata(&path).unwrap().permissions().mode() & 0o400 != 0);
        }
    }

    #[test]
    fn a_pending_update_for_another_backend_is_kept_until_that_backend_is_active() {
        let root = tempfile::tempdir().unwrap();
        let removed = root.path().join("mods-removed");
        let target = root.path().join("mods/TrinityCore");
        let pending = removed.join(PENDING);
        let bytes = sample_for(FileKind::WindowsPe, "0.4.0", 1);
        fs::create_dir_all(WINDOWS_PAYLOAD.file(&pending).parent().unwrap()).unwrap();
        fs::write(pending.join("plugin.json"), manifest("0.4.0")).unwrap();
        fs::write(WINDOWS_PAYLOAD.file(&pending), &bytes).unwrap();
        let marker = Marker {
            version: "0.4.0".into(),
            tag: "v0.4.0".into(),
            dll_sha256: sha256_hex(&bytes),
            files: vec!["plugin.json".into(), WINDOWS_PAYLOAD.path.into()],
            last_checked: None,
            last_update: Some(1),
            abi_min: Some(1),
            abi_max: Some(1),
            binary_version: Some("0.4.0".into()),
            version_source: Some("binary marker".into()),
        };
        write_marker(&pending, &marker).unwrap();

        assert!(apply_pending_for(&target, &removed, LINUX_PAYLOAD)
            .unwrap()
            .is_none());
        assert!(
            pending.is_dir(),
            "a pending update for the other backend must be kept"
        );
        assert!(!target.exists());

        let note = apply_pending_for(&target, &removed, WINDOWS_PAYLOAD)
            .unwrap()
            .unwrap();
        assert!(note.contains("0.4.0"));
        assert!(WINDOWS_PAYLOAD.file(&target).is_file());
        assert!(!pending.exists());
    }

    #[test]
    fn backups_for_the_other_backend_are_preserved_and_filtered_by_active_backend() {
        let root = tempfile::tempdir().unwrap();
        let removed = root.path().join("mods-removed");
        fs::create_dir_all(&removed).unwrap();
        let target = root.path().join("mods/TrinityCore");
        let make_backup = |spec: Payload, version: &str, name: &str| {
            let dir = removed.join(name);
            fs::create_dir_all(spec.file(&dir).parent().unwrap()).unwrap();
            fs::write(dir.join("plugin.json"), manifest(version)).unwrap();
            let bytes = sample_for(spec.kind, version, 1);
            fs::write(spec.file(&dir), &bytes).unwrap();
            let marker = Marker {
                version: version.into(),
                tag: format!("v{version}"),
                dll_sha256: sha256_hex(&bytes),
                files: vec!["plugin.json".into(), spec.path.into()],
                last_checked: None,
                last_update: Some(1),
                abi_min: Some(1),
                abi_max: Some(1),
                binary_version: Some(version.into()),
                version_source: Some("binary marker".into()),
            };
            write_marker(&dir, &marker).unwrap();
            dir
        };
        let windows = make_backup(WINDOWS_PAYLOAD, "0.5.0", "TrinityCore before windows 0.5.0");
        let linux = make_backup(LINUX_PAYLOAD, "0.4.0", "TrinityCore before linux 0.4.0");
        assert_eq!(payload_in_folder(&windows), Some(WINDOWS_PAYLOAD));
        assert_eq!(payload_in_folder(&linux), Some(LINUX_PAYLOAD));
        let active = payload();
        let expected = if active == WINDOWS_PAYLOAD {
            &windows
        } else {
            &linux
        };
        assert_eq!(
            latest_backup(&target, &removed).as_ref(),
            Some(expected),
            "restore must pick a working backup for the active backend and keep the other"
        );
        assert!(windows.is_dir() && linux.is_dir());
    }

    #[test]
    fn restore_brings_back_the_newest_working_backup_and_keeps_settings() {
        let root = tempfile::tempdir().unwrap();
        let old = working_installed(root.path(), "0.2.0");
        let staged = staged_payload(root.path(), "0.3.0");
        let removed = root.path().join("mods-removed");
        install_payload(&staged, &old, &removed, &release(), false).unwrap();
        assert_eq!(installed_version(&old).as_deref(), Some("0.3.0"));
        assert!(verify_installed(&old).ok);
        fs::write(old.join(".nxp-settings.ini"), "trinity.enabled=0\n").unwrap();
        // A broken, newer backup must be skipped in favour of the working one.
        let broken = removed.join("TrinityCore before v9.9.9");
        fs::create_dir_all(payload().file(&broken).parent().unwrap()).unwrap();
        fs::write(broken.join("plugin.json"), manifest("9.9.9")).unwrap();
        fs::write(payload().file(&broken), b"not a module").unwrap();
        assert_eq!(
            latest_backup(&old, &removed).unwrap().parent(),
            Some(removed.as_path())
        );
        // A loaded library/game refuses restore.
        let error = restore_previous(&old, &removed, true).unwrap_err();
        assert!(error.contains("Close the game"), "{error}");
        let message = restore_previous(&old, &removed, false).unwrap();
        assert!(message.contains("0.2.0"), "{message}");
        assert_eq!(installed_version(&old).as_deref(), Some("0.2.0"));
        assert_eq!(
            fs::read(payload().file(&old)).unwrap(),
            sample_for(payload().kind, "0.2.0", 1)
        );
        assert_eq!(
            fs::read_to_string(old.join(".nxp-settings.ini")).unwrap(),
            "trinity.enabled=0\n"
        );
        // The replaced 0.3.0 copy is kept as another backup, not deleted.
        assert!(verify_installed(&old).ok);
        assert!(latest_backup(&old, &removed).is_some());
    }

    #[test]
    fn restore_discards_a_staged_update_so_it_cannot_undo_the_restore() {
        let root = tempfile::tempdir().unwrap();
        let old = working_installed(root.path(), "0.2.0");
        let staged = staged_payload(root.path(), "0.3.0");
        let removed = root.path().join("mods-removed");
        // First make a real backup via a normal install, then stage another
        // verified update while the library is in use.
        install_payload(&staged, &old, &removed, &release(), false).unwrap();
        let report = install_payload(&staged, &old, &removed, &release(), true).unwrap();
        assert!(report.pending);
        assert!(pending_info(&removed).is_some());
        let message = restore_previous(&old, &removed, false).unwrap();
        assert!(message.contains("0.2.0"), "{message}");
        assert!(!removed.join(".trinity-pending").exists());
        assert!(pending_info(&removed).is_none());
        assert_eq!(installed_version(&old).as_deref(), Some("0.2.0"));
        assert!(verify_installed(&old).ok);
    }

    #[test]
    fn pending_update_is_kept_after_a_failed_apply_and_can_retry() {
        let root = tempfile::tempdir().unwrap();
        let old = working_installed(root.path(), "0.2.0");
        let staged = staged_payload(root.path(), "0.3.0");
        let removed = root.path().join("mods-removed");
        let report = install_payload(&staged, &old, &removed, &release(), true).unwrap();
        assert!(report.pending);
        let pending = removed.join(".trinity-pending");
        // Simulate a use-time blocker: the target path is temporarily not a folder.
        let moved = root.path().join("old-away");
        fs::rename(&old, &moved).unwrap();
        fs::write(&old, "blocked").unwrap();
        let error = apply_pending(&old, &removed).unwrap_err();
        assert!(error.contains("not a folder"), "{error}");
        assert!(
            pending.is_dir(),
            "a failed apply must keep the staged update"
        );
        assert!(pending_info(&removed).is_some());
        fs::remove_file(&old).unwrap();
        fs::rename(&moved, &old).unwrap();
        let note = apply_pending(&old, &removed).unwrap().unwrap();
        assert!(note.contains("0.3.0"), "{note}");
        assert_eq!(installed_version(&old).as_deref(), Some("0.3.0"));
        assert!(verify_installed(&old).ok);
        assert!(!pending.exists());
    }

    #[test]
    fn legacy_payload_cannot_replace_an_installed_interface_bearing_copy() {
        let root = tempfile::tempdir().unwrap();
        let old = working_installed(root.path(), "0.3.0");
        let staged = staged_payload(root.path(), "0.3.0");
        fs::write(payload().file(&staged), legacy_sample(payload().kind)).unwrap();
        let removed = root.path().join("mods-removed");
        let error = install_payload(&staged, &old, &removed, &release(), false).unwrap_err();
        assert!(error.contains("legacy payload"), "{error}");
        assert_eq!(installed_version(&old).as_deref(), Some("0.3.0"));
        assert_eq!(
            fs::read(payload().file(&old)).unwrap(),
            sample_for(payload().kind, "0.3.0", 1)
        );
        assert!(latest_backup(&old, &removed).is_none());
    }

    #[test]
    fn corrupt_pending_update_is_discarded_without_touching_installed_copy() {
        let root = tempfile::tempdir().unwrap();
        let old = working_installed(root.path(), "0.2.0");
        let staged = staged_payload(root.path(), "0.3.0");
        let removed = root.path().join("mods-removed");
        let report = install_payload(&staged, &old, &removed, &release(), true).unwrap();
        assert!(report.pending);
        fs::write(
            payload().file(&removed.join(".trinity-pending")),
            b"corrupt",
        )
        .unwrap();
        let error = apply_pending(&old, &removed).unwrap_err();
        assert!(error.contains("discarded"), "{error}");
        assert!(!removed.join(".trinity-pending").exists());
        assert_eq!(installed_version(&old).as_deref(), Some("0.2.0"));
        assert_eq!(
            fs::read(payload().file(&old)).unwrap(),
            sample_for(payload().kind, "0.2.0", 1)
        );
        assert!(verify_installed(&old).ok);
    }

    #[test]
    fn linux_update_preserves_user_lib_config_and_never_copies_old_library() {
        let root = tempfile::tempdir().unwrap();
        let old = working_installed(root.path(), "0.2.0");
        let lib = old.join("lib");
        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join("user.cfg"), "keep=1\n").unwrap();
        fs::write(lib.join("libOther.so"), "other").unwrap();
        let staged = staged_payload(root.path(), "0.3.0");
        let removed = root.path().join("mods-removed");
        let report = install_payload(&staged, &old, &removed, &release(), false).unwrap();
        assert!(!report.pending);
        assert_eq!(
            fs::read_to_string(lib.join("user.cfg")).unwrap(),
            "keep=1\n"
        );
        assert_eq!(
            fs::read_to_string(lib.join("libOther.so")).unwrap(),
            "other",
            "user files in lib/ are preserved"
        );
        let active_lib = payload().file(&old);
        if active_lib.ends_with("libTrinity.so") {
            assert_eq!(fs::read(active_lib).unwrap(), sample(FileKind::Elf64));
        } else {
            assert!(
                !lib.join("libTrinity.so").exists(),
                "an old Linux library must not be copied into a Windows payload folder"
            );
            assert_eq!(fs::read(active_lib).unwrap(), sample(FileKind::WindowsPe));
        }
    }
}
