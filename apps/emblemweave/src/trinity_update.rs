//! Trinity Core updates from the official GitHub release.
//!
//! The launcher already embeds a Trinity payload for first install and repair.
//! This module is the online path: it asks the official Releases API for the
//! latest stable release, downloads the payload the game runtime here can load,
//! verifies the release's `SHA256SUMS`, rejects unsafe archive entries, and
//! stages the new `TrinityCore` folder before replacing the installed one. The
//! previous folder is moved to `mods-removed`, never deleted in place.
//!
//! `[`Payload`]` is the one place that says what this system installs: the asset
//! suffix (`-windows-x64.zip`, `-linux-x64.tar.gz`), the file inside `TrinityCore`
//! (`exefs/Trinity.dll`, `lib/libTrinity.so`), the kind of file it must be (a PE
//! for the Windows runtime, a 64-bit ELF for the native Linux one) and the archive
//! format. Every step reads it from there: the asset choice, the unpack, the
//! payload check, the checksum, the marker and the install folder.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::updater::{self, Asset};

pub const REPO: &str = "XiONDiGiTaL/Trinity";
const API_LATEST: &str = "https://api.github.com/repos/XiONDiGiTaL/Trinity/releases/latest";
const SUM_NAME: &str = "SHA256SUMS";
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

/// The payload this system installs: the one this host's game runtime can load.
pub fn payload() -> Payload {
    if cfg!(windows) {
        WINDOWS_PAYLOAD
    } else {
        LINUX_PAYLOAD
    }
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
                if bytes.len() >= 1024 && bytes.starts_with(b"MZ") {
                    Ok(())
                } else {
                    Err("is not a Windows PE".into())
                }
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub version: String,
    pub tag: String,
    pub dll_sha256: String,
    pub backup: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

pub fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("emblemweave-trinity-update")
}

/// The official latest stable release, with the Windows runtime asset and the
/// checksum manifest selected. No version is hardcoded.
pub fn latest() -> Result<Release, String> {
    let body = updater::fetch_bytes(API_LATEST, "application/vnd.github+json")?;
    release_from_json(&body)
}

/// Check and remember the successful check on the installed folder, when there
/// is one. A failure to write the timestamp never hides a successful check.
pub fn check_latest(installed: Option<&Path>) -> Result<Release, String> {
    let release = latest()?;
    if let Some(dir) = installed {
        let _ = record_check(dir);
    }
    Ok(release)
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
    let version = updater::parse_version(&tag)
        .ok_or_else(|| format!("the release tag {tag} is not a version"))?;
    let assets = value
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or("the release has no assets")?;
    let mut asset = None;
    let mut sums = None;
    for value in assets {
        let Some(parsed) = updater::asset_from_json(value) else {
            continue;
        };
        let name = parsed.name.to_ascii_lowercase();
        if name.ends_with(payload().asset_suffix) && name.starts_with("trinity-") {
            asset = Some(parsed);
        } else if name == SUM_NAME.to_ascii_lowercase() {
            sums = Some(parsed);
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
    let sums_text = fetch_sums(release)?;
    let expected = expected_archive_sha(release, &sums_text)?;
    let dir = cache_dir().join(format!(
        "{}-{}",
        safe_component(&release.tag),
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let archive = dir.join(format!("release{}", payload().asset_suffix));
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
    let staged = archive
        .parent()
        .ok_or("the download has no folder")?
        .join("payload");
    if let Err(e) = extract_archive(archive, &staged, payload())
        .and_then(|_| validate_payload(&staged, release, payload()))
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
    }
    Ok(())
}

fn allowed_payload_path(lower: &str) -> bool {
    lower == "plugin.json"
        || lower == "emblemweave.json"
        || lower == "readme.md"
        || lower == "license"
        || lower.starts_with("docs/")
        || lower.starts_with("include/")
        || lower.starts_with("src/")
        || lower == "exefs/trinity.dll"
        || lower == "lib/libtrinity.so"
}

fn allowed_payload_dir(lower: &str) -> bool {
    matches!(lower, "docs" | "include" | "src" | "exefs" | "lib")
        || lower.starts_with("docs/")
        || lower.starts_with("include/")
        || lower.starts_with("src/")
        || lower.starts_with("lib/")
}

/// A payload must be the Trinity Core identity, declare the release version,
/// carry a Windows PE with the registry export, and have a sane ABI range.
fn validate_payload(dir: &Path, release: &Release, spec: Payload) -> Result<(), String> {
    let payload = dir;
    let manifest = payload.join("plugin.json");
    let text = fs::read_to_string(&manifest)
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
    if let Some(abi) = value.get("abi") {
        let min = abi.get("min").and_then(|v| v.as_u64()).unwrap_or(0);
        let max = abi.get("max").and_then(|v| v.as_u64()).unwrap_or(0);
        if min == 0 || max < min {
            return Err("the payload declares an invalid NXP ABI range".into());
        }
    }
    let file = spec.file(payload);
    let bytes = fs::read(&file).map_err(|e| format!("the payload has no {}: {e}", spec.path))?;
    spec.check(&bytes)
        .map_err(|why| format!("the payload's {} {why}", spec.path))?;
    let export = b"trinity_get_interface";
    if !bytes.windows(export.len()).any(|w| w == export) {
        return Err(format!(
            "the payload's {} does not export trinity_get_interface",
            spec.path
        ));
    }
    Ok(())
}

/// Install a verified payload over `target`. The folder name is preserved, so
/// a manually disabled `_TrinityCore` stays disabled. Unrelated files, the
/// settings INI and user-created configuration are copied into the new folder;
/// only release-owned paths are replaced.
pub fn install_payload(
    staged: &Path,
    target: &Path,
    removed: &Path,
    release: &Release,
    game_running: bool,
) -> Result<InstallReport, String> {
    if game_running {
        return Err(
            "Close the game before updating Trinity Core: it holds the loaded code mod.".into(),
        );
    }
    let spec = payload();
    validate_payload(staged, release, spec)?;
    let installed = installed_version(target);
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
        let old_marker = read_marker(target).unwrap_or_default();
        let dll_sha256 = updater::sha256_file(&spec.file(&new))?;
        let marker = Marker {
            version: release.version_text(),
            tag: release.tag.clone(),
            dll_sha256: dll_sha256.clone(),
            files: files_under(staged)?,
            last_checked: old_marker.last_checked,
            last_update: Some(now_secs()),
        };
        write_marker(&new, &marker)?;
        verify_install_dir(&new, Some(release))?;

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
        if let Err(error) = verify_install_dir(target, Some(release)) {
            let _ = fs::remove_dir_all(target);
            if let Some(backup) = &backup {
                let _ = rename_retry(backup, target);
            }
            return Err(format!(
                "the installed Trinity payload did not verify: {error}"
            ));
        }
        Ok(InstallReport {
            version: release.version_text(),
            tag: release.tag.clone(),
            dll_sha256,
            backup,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    } else {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

/// Verify the version, DLL presence and checksum record. A copy made by an
/// older launcher has no record; that is reported as a warning, not silently
/// called valid.
pub fn verify_installed(target: &Path) -> Integrity {
    let spec = payload();
    let version = installed_version(target).unwrap_or_default();
    let file = spec.file(target);
    let dll_sha256 = updater::sha256_file(&file).unwrap_or_default();
    let marker = read_marker(target);
    let mut issues = Vec::new();
    if version.is_empty() {
        issues.push("plugin.json is missing or has no version".into());
    }
    if !file.is_file() {
        issues.push(format!("{} is missing", spec.path));
    } else if let Err(why) = fs::read(&file)
        .map_err(|e| e.to_string())
        .and_then(|bytes| spec.check(&bytes))
    {
        issues.push(format!("{} {why}", spec.path));
    }
    if marker.is_none() {
        issues.push("no launcher checksum record yet; reinstall to record one".into());
    } else if let Some(marker) = &marker {
        if !marker.dll_sha256.is_empty() && !marker.dll_sha256.eq_ignore_ascii_case(&dll_sha256) {
            issues
                .push("the DLL does not match the checksum recorded when it was installed".into());
        }
    }
    let ok = !dll_sha256.is_empty() && issues.is_empty();
    Integrity {
        version,
        dll_sha256,
        recorded_sha256: marker.as_ref().map(|m| m.dll_sha256.clone()),
        ok,
        issues,
    }
}

fn verify_install_dir(dir: &Path, release: Option<&Release>) -> Result<(), String> {
    let version =
        installed_version(dir).ok_or("the installed folder has no plugin.json version")?;
    if let Some(release) = release {
        if updater::parse_version(&version) != Some(release.version) {
            return Err(format!(
                "the installed folder says {version}, expected {}",
                release.version_text()
            ));
        }
    }
    let spec = payload();
    let file = spec.file(dir);
    let bytes =
        fs::read(&file).map_err(|e| format!("the installed folder has no {}: {e}", spec.path))?;
    spec.check(&bytes)
        .map_err(|why| format!("the installed {} {why}", spec.path))?;
    let marker = read_marker(dir).ok_or("the installed folder has no checksum record")?;
    let got = updater::sha256_file(&file)?;
    if !marker.dll_sha256.is_empty() && !marker.dll_sha256.eq_ignore_ascii_case(&got) {
        return Err("the installed Trinity file does not match its recorded checksum".into());
    }
    Ok(())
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
    write_atomic(&dir.join(MARKER), text.as_bytes())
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
    let log = crate::engine::run_dir()?.join("fefw.log");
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
            if name.eq_ignore_ascii_case("exefs") {
                copy_user_files_exefs(&path, &dst)?;
            } else {
                copy_user_tree(&path, &dst)?;
            }
        } else if kind.is_file() && !dst.exists() {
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

/// A user-created config inside `exefs/` is preserved; another DLL is not.
fn copy_user_files_exefs(from: &Path, to: &Path) -> Result<(), String> {
    for entry in fs::read_dir(from).map_err(|e| format!("reading {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.eq_ignore_ascii_case(crate::trinity_bundle::DLL_NAME)
            || name.to_ascii_lowercase().ends_with(".dll")
        {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_file() {
            fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
            let dst = to.join(name);
            if !dst.exists() {
                fs::copy(&path, &dst).map_err(|e| format!("keeping {}: {e}", path.display()))?;
            }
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

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, bytes).map_err(|e| format!("writing {}: {e}", temporary.display()))?;
    if path.exists() {
        fs::remove_file(path).map_err(|e| format!("replacing {}: {e}", path.display()))?;
    }
    fs::rename(&temporary, path)
        .map_err(|e| format!("moving {} to {}: {e}", temporary.display(), path.display()))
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
        }
    }

    /// The bytes a payload of this kind must carry: a PE image, or a 64-bit x86-64 ELF shared object.
    fn sample(kind: FileKind) -> Vec<u8> {
        let mut bytes = match kind {
            FileKind::WindowsPe => b"MZ\0\0\0".to_vec(),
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
        bytes.extend_from_slice(b"trinity_get_interface");
        bytes.resize(2048, 0);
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
        // The digest belongs to the asset this host picks: the tar.gz on Linux, the zip on Windows.
        let expected = if cfg!(windows) {
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        } else {
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        };
        assert_eq!(release.asset.sha256.as_deref(), Some(expected));
        // The Linux payload is the tar.gz this test is written around; a Windows host installs the zip instead.
        if cfg!(not(windows)) {
            assert_eq!(payload().asset_suffix, LINUX_PAYLOAD.asset_suffix);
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
        assert!(allowed_payload_dir("docs"));
        assert!(allowed_payload_dir("include/trinity"));
        assert!(allowed_payload_dir("lib"));
        assert!(!allowed_payload_path("exefs/other.dll"));
        assert!(!allowed_payload_path("lib/other.so"));
        assert!(!allowed_payload_path("romfs/evil.bin"));
        assert!(!allowed_payload_path("../outside"));
        assert!(!allowed_payload_dir("romfs"));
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
    fn refuses_to_downgrade_or_update_while_running() {
        let root = tempfile::tempdir().unwrap();
        let payload = staged_payload(root.path(), "0.3.0");
        let old = installed(root.path(), "9.9.9");
        let removed = root.path().join("mods-removed");
        let error = install_payload(&payload, &old, &removed, &release(), false).unwrap_err();
        assert!(error.contains("newer"), "{error}");
        let old = installed(&root.path().join("other"), "0.2.0");
        let error = install_payload(&payload, &old, &removed, &release(), true).unwrap_err();
        assert!(error.contains("Close the game"), "{error}");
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
        let release = latest().unwrap();
        assert!(release.version >= (0, 3, 0));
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
            ],
            None,
        );
        let dest = root.path().join("out");
        extract_zip(&archive, &dest).unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("docs/RELEASE.md")).unwrap(),
            "notes"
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
        let file = File::create(path).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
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
        tar_gz_with(
            &archive,
            &[
                ("TrinityCore/plugin.json", profile.as_bytes()),
                (module.as_str(), elf.as_slice()),
                ("TrinityCore/docs/RELEASE.md", b"notes"),
            ],
            None,
        );
        let dest = root.path().join("out");
        extract_archive(&archive, &dest, LINUX_PAYLOAD).unwrap();
        assert!(
            LINUX_PAYLOAD.file(&dest).is_file(),
            "lib/libTrinity.so is unpacked"
        );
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
}
