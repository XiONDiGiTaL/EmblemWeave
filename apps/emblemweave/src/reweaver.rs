//! ReWeaver: the independent Fortune's Weave mod and save editor.
//!
//! ReWeaver is closed-source and its license forbids decompiling,
//! disassembling or reverse engineering it. This module therefore does not
//! reimplement its editors. It manages the unmodified official release
//! published on GameBanana: it downloads it, checks the published checksum,
//! validates the archive's own README against the release version, keeps the
//! files in EmblemWeave's tools folder, launches the original application,
//! and reads only the settings file ReWeaver's README documents.
//!
//! The ReWeaver section of the Mods page exists only while [`detect`] finds an
//! installation. Nothing here is bundled with EmblemWeave.

use serde::{Deserialize, Serialize};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const TOOL_ID: u64 = 24806;
pub const PAGE_URL: &str = "https://gamebanana.com/tools/24806";
pub const UPDATES_PAGE: &str = "https://gamebanana.com/tools/updates/24806";
pub const EXE_NAME: &str = "ReWeaver.exe";
const MANIFEST_NAME: &str = "emblemweave-reweaver.json";
const README: &str = "README.txt";
const LICENSE: &str = "LICENSE.txt";
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
/// A real ReWeaver.exe is about 79 MB. The floor catches a truncated copy
/// without pretending to know the byte count of a future release.
const MIN_EXE_BYTES: u64 = 40_000_000;
/// The release this integration was written and checked against. A newer
/// release is not refused, but the page says it is newer than the tested one.
pub const TESTED: (u32, u32, u32) = (0, 1, 1);
const MAX_ARCHIVE_BYTES: u64 = 250 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 600 * 1024 * 1024;
const MAX_ENTRIES: usize = 400;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn tools_root() -> Option<PathBuf> {
    crate::config::Config::dir().map(|d| d.join("tools"))
}

pub fn install_dir() -> Option<PathBuf> {
    tools_root().map(|d| d.join("ReWeaver"))
}

pub fn exe_path() -> Option<PathBuf> {
    install_dir().map(|d| d.join(EXE_NAME))
}

fn manifest_path(dir: &Path) -> PathBuf {
    dir.join(MANIFEST_NAME)
}

/// What EmblemWeave recorded when it installed the copy. Written beside the
/// application, so moving or hand-editing the install is detectable.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Manifest {
    /// The version the release page gave this file (`0.1.1 beta`).
    pub version: String,
    pub file_id: u64,
    /// The MD5 GameBanana published for the downloaded archive.
    pub md5: String,
    /// The MD5 of the extracted executable, so Verify files can hash it later.
    pub exe_md5: String,
    pub exe_bytes: u64,
    /// Unix seconds.
    pub installed_at: u64,
    pub source: String,
    pub archive: String,
    /// Unix seconds of the last successful update check.
    pub last_checked: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Files and manifest agree on the release EmblemWeave installed.
    Verified,
    /// A ReWeaver.exe is there, but EmblemWeave did not install it or the
    /// recorded size no longer matches.
    Unmanaged,
    /// The folder exists but the application is missing, truncated or not a
    /// Windows executable.
    Incomplete,
}

/// One found installation, or an attempted one that needs repair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub dir: PathBuf,
    pub exe: PathBuf,
    pub version: String,
    pub version_id: Option<(u32, u32, u32)>,
    pub health: Health,
    pub manifest: Option<Manifest>,
    pub exe_bytes: u64,
    pub problems: Vec<String>,
}

impl Install {
    /// ReWeaver is a Windows x64 application. On other hosts the files can be
    /// managed but not run.
    pub fn compatible(&self) -> bool {
        cfg!(all(windows, target_arch = "x86_64")) && self.version_id.is_some()
    }

    pub fn newer_than_tested(&self) -> bool {
        self.version_id.is_some_and(|v| v > TESTED)
    }

    pub fn update_available(&self, release: &Release) -> bool {
        Some(release.version_id) > self.version_id
    }

    pub fn same_as(&self, release: &Release) -> bool {
        Some(release.version_id) == self.version_id
    }

    pub fn newer_than_release(&self, release: &Release) -> bool {
        Some(release.version_id) < self.version_id
    }
}

/// The managed install when one exists, including an incomplete one so the
/// Mods page can offer Repair. `None` means there is nothing to show.
pub fn detect() -> Option<Install> {
    let dir = install_dir()?;
    if !dir.is_dir() {
        return None;
    }
    Some(inspect(&dir))
}

/// Inspect a folder as a ReWeaver installation. Pure disk work, so tests can
/// point it at a temporary folder.
pub fn inspect(dir: &Path) -> Install {
    inspect_with_min(dir, MIN_EXE_BYTES)
}

fn inspect_with_min(dir: &Path, min_exe: u64) -> Install {
    let exe = dir.join(EXE_NAME);
    let manifest = std::fs::read_to_string(manifest_path(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Manifest>(&text).ok());
    let mut problems = Vec::new();
    let mut version = manifest
        .as_ref()
        .map(|m| m.version.clone())
        .unwrap_or_default();
    if version.is_empty() {
        if let Some(v) = readme_version(&dir.join(README)) {
            version = v;
        }
    }
    let version_id = crate::updater::parse_version(&version);
    let exe_bytes = std::fs::metadata(&exe).map(|m| m.len()).unwrap_or(0);
    let health = if !exe.is_file() {
        problems.push(format!("{EXE_NAME} is missing"));
        Health::Incomplete
    } else if exe_bytes < min_exe {
        problems.push(format!(
            "{EXE_NAME} is only {exe_bytes} bytes; a complete release is much larger"
        ));
        Health::Incomplete
    } else if !is_pe(&exe) {
        problems.push(format!("{EXE_NAME} is not a Windows executable"));
        Health::Incomplete
    } else {
        match &manifest {
            None => {
                problems.push("EmblemWeave did not install this copy (no install record)".into());
                Health::Unmanaged
            }
            Some(m) if m.exe_bytes == exe_bytes && !m.exe_md5.is_empty() => Health::Verified,
            Some(m) => {
                problems.push(if m.exe_md5.is_empty() {
                    "the install record has no executable checksum".to_string()
                } else {
                    format!(
                        "{EXE_NAME} is {exe_bytes} bytes, but the install record says {}",
                        m.exe_bytes
                    )
                });
                Health::Unmanaged
            }
        }
    };
    if version.is_empty() && health != Health::Incomplete {
        problems.push("the installed version cannot be read".into());
    }
    Install {
        dir: dir.to_path_buf(),
        exe,
        version,
        version_id,
        health,
        manifest,
        exe_bytes,
        problems,
    }
}

fn is_pe(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = vec![0u8; 0x400];
    let Ok(n) = f.read(&mut head) else {
        return false;
    };
    head.truncate(n);
    if head.len() < 0x40 || &head[..2] != b"MZ" {
        return false;
    }
    let at = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]) as usize;
    head.get(at..at + 4) == Some(b"PE\0\0")
}

/// The version line at the top of the README (`ReWeaver v0.1.1 (beta)`).
pub fn readme_version(path: &Path) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    let line = text.lines().next()?.trim();
    let rest = line.split_once("ReWeaver v").map(|(_, r)| r).or_else(|| {
        line.to_lowercase()
            .starts_with("reweaver ")
            .then(|| line["ReWeaver ".len()..].trim_start_matches(['v', 'V']))
    })?;
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let version = rest[..end].trim_end_matches('.');
    (!version.is_empty()).then(|| version.to_string())
}

/// What ReWeaver's documented settings file holds. Only the fields the Mods
/// page shows; the Gemini key and every editor preference stay unread.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Settings {
    pub dump_path: Option<String>,
    pub mod_folder: Option<String>,
    pub project_file: Option<String>,
}

pub fn settings_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("ReWeaver"))
}

pub fn settings() -> Option<Settings> {
    let path = settings_dir()?.join("settings.json");
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn logs_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("ReWeaver").join("logs"))
}

/// Start the original application. `--software` is the flag ReWeaver's own
/// README documents for machines whose graphics driver crashes it.
pub fn launch(software: bool) -> Result<(), String> {
    let exe = exe_path().ok_or(crate::platform::NO_DATA_DIR)?;
    if !exe.is_file() {
        return Err(format!(
            "ReWeaver is not installed at {}; install it from the Mods page first.",
            exe.display()
        ));
    }
    let mut cmd = Command::new(&exe);
    if software {
        cmd.arg("--software");
    }
    if let Some(dir) = install_dir() {
        cmd.current_dir(dir);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start {}: {e}", exe.display()))
}

/// Whether an unmodified ReWeaver.exe is running. Windows locks a running
/// image, so an update or removal must wait.
#[cfg(windows)]
pub fn running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            if name.eq_ignore_ascii_case(EXE_NAME) {
                CloseHandle(snap);
                return true;
            }
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        false
    }
}

#[cfg(not(windows))]
pub fn running() -> bool {
    false
}

pub fn uninstall() -> Result<(), String> {
    let Some(dir) = install_dir() else {
        return Err(crate::platform::NO_DATA_DIR.into());
    };
    if running() {
        return Err(
            "Close ReWeaver before removing it: Windows keeps a running program's files open."
                .into(),
        );
    }
    if !dir.exists() {
        return Ok(());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("could not remove {}: {e}", dir.display()))
}

/// The latest current release on the official GameBanana page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub version_id: (u32, u32, u32),
    pub file: crate::mods::GbFile,
    /// The newest update entry's changelog lines, when GameBanana has them.
    pub notes: Vec<String>,
    pub page: String,
    pub checked_at: u64,
}

impl Release {
    pub fn size_text(&self) -> String {
        if self.file.size == 0 {
            return "size unknown".into();
        }
        format!("{:.1} MB", self.file.size as f64 / (1024.0 * 1024.0))
    }
}

/// Ask the official GameBanana page for the current file. A file without a
/// published version or checksum is refused: EmblemWeave will not treat an
/// unverified download as safe.
pub fn check_latest() -> Result<Release, String> {
    let v = crate::mods::json(&format!(
        "https://gamebanana.com/apiv11/Tool/{TOOL_ID}/ProfilePage"
    ))?;
    if v.get("_sName").is_none() {
        return Err(format!(
            "ReWeaver (tool {TOOL_ID}) was not found on GameBanana; it may have been removed or made private"
        ));
    }
    let mut best: Option<(crate::mods::GbFile, (u32, u32, u32), i32)> = None;
    if let Some(files) = v.get("_aFiles").and_then(|f| f.as_array()) {
        for f in files {
            let archived = f
                .get("_bIsArchived")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            if archived {
                continue;
            }
            let version = string(f, "_sVersion");
            let Some(id) = crate::updater::parse_version(&version) else {
                continue;
            };
            let file = crate::mods::GbFile {
                id: f.get("_idRow").and_then(|x| x.as_u64()).unwrap_or(0),
                name: string(f, "_sFile"),
                size: f.get("_nFilesize").and_then(|x| x.as_u64()).unwrap_or(0),
                url: string(f, "_sDownloadUrl"),
                description: string(f, "_sDescription"),
                version: version.clone(),
                date: f.get("_tsDateAdded").and_then(|x| x.as_u64()).unwrap_or(0),
                archived,
                md5: string(f, "_sMd5Checksum").to_ascii_lowercase(),
            };
            let fit = platform_fit(&file.name);
            if fit < 0
                || file.id == 0
                || file.size == 0
                || file.source_only()
                || !file.name.to_ascii_lowercase().ends_with(".zip")
            {
                continue;
            }
            let better = match &best {
                None => true,
                Some((old, old_id, old_fit)) => {
                    (fit, id, file.date) > (*old_fit, *old_id, old.date)
                }
            };
            if better {
                best = Some((file, id, fit));
            }
        }
    }
    let Some((file, version_id, _)) = best else {
        return Err("GameBanana lists no current ReWeaver file with a version".into());
    };
    if file.url.is_empty() || !file.url.starts_with("https://gamebanana.com/") {
        return Err("GameBanana did not give a downloadable ReWeaver file".into());
    }
    if file.md5.len() != 32 || !file.md5.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(
            "GameBanana did not publish an MD5 checksum for this ReWeaver release, so EmblemWeave will not install it unverified"
                .into(),
        );
    }
    let notes = update_notes().unwrap_or_default();
    Ok(Release {
        version: file.version.clone(),
        version_id,
        file,
        notes,
        page: PAGE_URL.into(),
        checked_at: now(),
    })
}

/// How well a release file fits this Windows x64 build. A future page may
/// carry Linux or ARM uploads; they must never win the update selection.
fn platform_fit(name: &str) -> i32 {
    let n = name.to_ascii_lowercase();
    if ["arm64", "aarch64", "linux", "macos", "osx", "darwin"]
        .iter()
        .any(|w| n.contains(w))
    {
        return -1;
    }
    let win = n.contains("win");
    let x64 = n.contains("x64") || n.contains("x86_64");
    match (win, x64) {
        (true, true) => 2,
        (true, false) | (false, true) => 1,
        (false, false) => 0,
    }
}

fn update_notes() -> Result<Vec<String>, String> {
    let v = crate::mods::json(&format!(
        "https://gamebanana.com/apiv11/Tool/{TOOL_ID}/Updates"
    ))?;
    let mut out = Vec::new();
    if let Some(records) = v.get("_aRecords").and_then(|r| r.as_array()) {
        if let Some(latest) = records.first() {
            if let Some(items) = latest.get("_aChangeLog").and_then(|c| c.as_array()) {
                for item in items.iter().take(20) {
                    let text = string(item, "text");
                    if text.is_empty() {
                        continue;
                    }
                    let cat = string(item, "cat");
                    out.push(if cat.is_empty() {
                        text
                    } else {
                        format!("{cat}: {text}")
                    });
                }
            }
        }
    }
    Ok(out)
}

fn string(v: &serde_json::Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string()
}

/// The tool id in a GameBanana link (`https://gamebanana.com/tools/24806`).
pub fn tool_id(link: &str) -> Option<u64> {
    let t = link.trim().trim_end_matches('/');
    if let Ok(n) = t.parse() {
        return Some(n);
    }
    let i = t.find("/tools/")?;
    t[i + 7..]
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

fn md5_file(path: &Path) -> Result<String, String> {
    use md5::{Digest, Md5};
    let mut f =
        std::fs::File::open(path).map_err(|e| format!("opening {}: {e}", path.display()))?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(crate::manifest::hex_bytes(&hasher.finalize()))
}

fn download(url: &str, dest: &Path) -> Result<u64, String> {
    if !url.starts_with("https://gamebanana.com/") {
        return Err("that download is not on gamebanana.com".into());
    }
    let mut cmd = Command::new(crate::process::system_tool("curl.exe"));
    cmd.args([
        "-sSfL",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "15",
        "--max-time",
        "900",
        "-A",
        "EmblemWeave",
        "-o",
    ])
    .arg(dest)
    .arg(url);
    let out = crate::process::hidden(&mut cmd)
        .output()
        .map_err(|e| format!("running curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "download failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        return Err("GameBanana returned an empty file".into());
    }
    if size > MAX_ARCHIVE_BYTES {
        return Err(format!("the download is unexpectedly large ({size} bytes)"));
    }
    Ok(size)
}

/// Extract a zip without ever writing outside `to`. Entries that name a
/// parent (`..`), an absolute path, a Windows device or a symbolic link are
/// refused before anything is written.
pub fn extract_zip(archive: &Path, to: &Path) -> Result<(), String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("reading {}: {e}", archive.display()))?;
    if zip.len() > MAX_ENTRIES {
        return Err(format!(
            "the archive holds {} entries, more than expected",
            zip.len()
        ));
    }
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let mut written = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("reading an archive entry: {e}"))?;
        // 9.x makes the name fallible; a name that is not UTF-8 is refused rather
        // than shown lossily, so the message always names the entry that failed.
        let name = entry
            .name()
            .map(|n| n.into_owned())
            .map_err(|e| format!("reading an archive entry name: {e}"))?;
        // 9.x's enclosed_name() resolves an absolute name into a relative one, which
        // keeps the write inside the destination but silently changes where the entry
        // lands. An archive that names an absolute path is not the payload we expect.
        if name.starts_with('/') || name.starts_with('\\') || name.as_bytes().get(1) == Some(&b':')
        {
            return Err(format!("the archive contains an absolute path: {name}"));
        }
        let Some(rel) = entry.enclosed_name() else {
            return Err(format!("the archive contains an unsafe path: {name}"));
        };
        if !safe_zip_path(&rel) {
            return Err(format!("the archive contains an unsafe path: {name}"));
        }
        let dest = to.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
            continue;
        }
        // is_symlink() is the crate's own predicate; the mode check stays as a
        // fallback for an entry whose type bit the crate did not map.
        if entry.is_symlink() || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(format!("the archive contains a symbolic link: {name}"));
        }
        // Refuse from the declared size before writing: a header that claims more
        // than the archive may expand to would otherwise fill the disk up to the
        // limit and only then fail. The count after copying stays as the check for
        // a header that understates its entry.
        let declared = entry.size();
        if declared > MAX_UNPACKED_BYTES || written.saturating_add(declared) > MAX_UNPACKED_BYTES {
            return Err("the archive expands to more than expected".into());
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&dest)
            .map_err(|e| format!("creating {}: {e}", dest.display()))?;
        let mut limited = std::io::Read::take(&mut entry, declared.saturating_add(1));
        let n = io::copy(&mut limited, &mut out)
            .map_err(|e| format!("extracting {}: {e}", dest.display()))?;
        if n > declared {
            return Err(format!(
                "the archive entry {name} is larger than its declared size"
            ));
        }
        written = written.saturating_add(n);
        if written > MAX_UNPACKED_BYTES {
            return Err("the archive expands to more than expected".into());
        }
    }
    Ok(())
}

/// A relative path whose every component is a normal name. `enclosed_name`
/// already removes `.` and `..`, but the check is repeated here so the
/// guarantee survives a zip-crate change.
pub fn safe_zip_path(path: &Path) -> bool {
    let mut any = false;
    for c in path.components() {
        match c {
            Component::Normal(name) => {
                any = true;
                let text = name.to_string_lossy();
                let stem = text
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase();
                if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                    || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                        && stem.len() == 4
                        && stem.as_bytes()[3].is_ascii_digit()
                        && stem.as_bytes()[3] != b'0')
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    any
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(from)
        .map_err(|e| format!("reading {}: {e}", from.display()))?
        .flatten()
    {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let meta = std::fs::symlink_metadata(&src).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| format!("copying {}: {e}", src.display()))?;
        }
    }
    Ok(())
}

fn find_payload(root: &Path) -> Result<PathBuf, String> {
    if root.join(EXE_NAME).is_file() {
        return Ok(root.to_path_buf());
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root)
        .map_err(|e| format!("reading {}: {e}", root.display()))?
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() && path.join(EXE_NAME).is_file() {
            found.push(path);
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!("the archive does not contain {EXE_NAME}")),
        _ => Err(format!("the archive contains more than one {EXE_NAME}")),
    }
}

fn validate_payload(dir: &Path, release: &Release, min_exe: u64) -> Result<(), String> {
    let exe = dir.join(EXE_NAME);
    let meta = std::fs::metadata(&exe)
        .map_err(|_| format!("the archive does not contain a readable {EXE_NAME}"))?;
    if meta.len() < min_exe {
        return Err(format!(
            "{EXE_NAME} in the archive is only {} bytes; the download looks incomplete",
            meta.len()
        ));
    }
    if !is_pe(&exe) {
        return Err(format!(
            "{EXE_NAME} in the archive is not a Windows executable"
        ));
    }
    let readme = dir.join(README);
    let Some(version) = readme_version(&readme) else {
        return Err(format!(
            "the archive does not contain a readable {README} version line"
        ));
    };
    let Some(id) = crate::updater::parse_version(&version) else {
        return Err(format!("the README names an unreadable version: {version}"));
    };
    if id != release.version_id {
        return Err(format!(
            "the archive's README says ReWeaver {version}, but GameBanana lists {}; refusing to install an unverified build",
            release.version
        ));
    }
    Ok(())
}

fn carry_extra(old: &Path, new: &Path) -> Result<(), String> {
    let known = [EXE_NAME, README, LICENSE, NOTICES, MANIFEST_NAME];
    for entry in std::fs::read_dir(old)
        .map_err(|e| format!("reading {}: {e}", old.display()))?
        .flatten()
    {
        let name = entry.file_name();
        if known
            .iter()
            .any(|k| name.to_string_lossy().eq_ignore_ascii_case(k))
        {
            continue;
        }
        let (src, dst) = (entry.path(), new.join(&name));
        let meta = std::fs::symlink_metadata(&src).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() || dst.exists() {
            continue;
        }
        if meta.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| format!("copying {}: {e}", src.display()))?;
        }
    }
    Ok(())
}

/// Install an already extracted, validated payload. The old copy is moved
/// aside before the new one takes its place; any failure puts it back. Files
/// the user added to the managed folder are carried over, and ReWeaver's own
/// settings and projects live outside it, so neither is lost.
fn install_staged_at(
    payload: &Path,
    dir: &Path,
    tools: &Path,
    release: &Release,
    running: bool,
    min_exe: u64,
) -> Result<Install, String> {
    if running {
        return Err(
            "Close ReWeaver before updating it: Windows keeps a running program's files open."
                .into(),
        );
    }
    validate_payload(payload, release, min_exe)?;
    std::fs::create_dir_all(tools).map_err(|e| e.to_string())?;
    let stamp = format!("{}-{}", now(), std::process::id());
    let fresh = tools.join(format!(".reweaver-new-{stamp}"));
    let backup = tools.join(format!(".reweaver-old-{stamp}"));
    let _ = std::fs::remove_dir_all(&fresh);
    if let Err(e) = copy_tree(payload, &fresh) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(e);
    }
    let outcome = (|| -> Result<Install, String> {
        let exe_md5 = md5_file(&fresh.join(EXE_NAME))?;
        let manifest = Manifest {
            version: release.version.clone(),
            file_id: release.file.id,
            md5: release.file.md5.clone(),
            exe_md5,
            exe_bytes: std::fs::metadata(fresh.join(EXE_NAME))
                .map(|m| m.len())
                .unwrap_or(0),
            installed_at: now(),
            source: release.page.clone(),
            archive: release.file.name.clone(),
            last_checked: release.checked_at,
        };
        let written = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        std::fs::write(manifest_path(&fresh), written).map_err(|e| e.to_string())?;
        validate_payload(&fresh, release, min_exe)?;
        if dir.is_dir() {
            carry_extra(dir, &fresh)?;
            std::fs::rename(dir, &backup)
                .map_err(|e| format!("could not move the old ReWeaver out of the way: {e}"))?;
        }
        if let Err(e) = std::fs::rename(&fresh, dir) {
            if backup.is_dir() {
                let _ = std::fs::rename(&backup, dir);
            }
            return Err(format!("could not put the new ReWeaver in place: {e}"));
        }
        let installed = inspect_with_min(dir, min_exe);
        if installed.health != Health::Verified {
            let _ = std::fs::remove_dir_all(dir);
            if backup.is_dir() {
                let _ = std::fs::rename(&backup, dir);
            }
            return Err(format!(
                "the new copy did not validate after installation ({}); the previous copy was restored",
                installed.problems.join("; ")
            ));
        }
        if backup.is_dir() {
            let _ = std::fs::remove_dir_all(&backup);
        }
        Ok(installed)
    })();
    if outcome.is_err() {
        let _ = std::fs::remove_dir_all(&fresh);
    }
    outcome
}

/// Download, verify and install the release. The archive stays in a staging
/// folder until its checksum, layout and README version all agree.
pub fn install_release(release: &Release) -> Result<Install, String> {
    if running() {
        return Err(
            "Close ReWeaver before updating it: Windows keeps a running program's files open."
                .into(),
        );
    }
    let tools = tools_root().ok_or(crate::platform::NO_DATA_DIR)?;
    let dir = install_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    install_release_at(release, &dir, &tools)
}

/// The network and disk half of [`install_release`], with the destination
/// passed in so the official archive can be exercised in a temporary folder.
fn install_release_at(release: &Release, dir: &Path, tools: &Path) -> Result<Install, String> {
    std::fs::create_dir_all(tools).map_err(|e| e.to_string())?;
    let stage = tools.join(format!(
        ".reweaver-stage-{}-{}-{}",
        now(),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    let result = (|| {
        std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
        let archive = stage.join("release.zip");
        let size = download(&release.file.url, &archive)?;
        if release.file.size != 0 && size != release.file.size {
            return Err(format!(
                "the download is {size} bytes, but GameBanana lists {}",
                release.file.size
            ));
        }
        let md5 = md5_file(&archive)?;
        if !md5.eq_ignore_ascii_case(&release.file.md5) {
            return Err(format!(
                "the download's MD5 is {md5}, not the published {}; refusing to install it",
                release.file.md5
            ));
        }
        let payload = stage.join("payload");
        extract_zip(&archive, &payload)?;
        let root = find_payload(&payload)?;
        install_staged_at(&root, dir, tools, release, false, MIN_EXE_BYTES)
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// Compare the installed executable with the checksum recorded at install.
pub fn verify(install: &Install) -> Result<(), String> {
    let Some(manifest) = &install.manifest else {
        return Err("this copy has no install record, so there is no checksum to verify".into());
    };
    if !install.exe.is_file() {
        return Err(format!("{EXE_NAME} is missing"));
    }
    let md5 = md5_file(&install.exe)?;
    if !md5.eq_ignore_ascii_case(&manifest.exe_md5) {
        return Err(format!(
            "{EXE_NAME} does not match the checksum recorded at install ({md5} instead of {})",
            manifest.exe_md5
        ));
    }
    Ok(())
}

/// Remember when the update check last succeeded, for the page's timestamp.
pub fn note_checked(at: u64) {
    let Some(dir) = install_dir() else { return };
    let Some(mut manifest) = std::fs::read_to_string(manifest_path(&dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Manifest>(&text).ok())
    else {
        // A hand-copied installation has no record; checking updates must not
        // invent one, or the copy would start claiming to be managed.
        return;
    };
    manifest.last_checked = at;
    if let Ok(text) = serde_json::to_vec_pretty(&manifest) {
        let _ = std::fs::write(manifest_path(&dir), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ew-reweaver-{name}-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_exe(path: &Path, bytes: usize) {
        let mut data = vec![0u8; bytes.max(0x80)];
        data[0] = b'M';
        data[1] = b'Z';
        data[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        data[0x40..0x44].copy_from_slice(b"PE\0\0");
        std::fs::write(path, data).unwrap();
    }

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            version_id: crate::updater::parse_version(version).unwrap(),
            file: crate::mods::GbFile {
                md5: "d41d8cd98f00b204e9800998ecf8427e".into(),
                ..crate::mods::GbFile::default()
            },
            notes: Vec::new(),
            page: PAGE_URL.into(),
            checked_at: now(),
        }
    }

    fn payload(dir: &Path, version: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        fake_exe(&dir.join(EXE_NAME), 0x80);
        std::fs::write(
            dir.join(README),
            format!("ReWeaver v{version} (beta)\nAn editor.\n"),
        )
        .unwrap();
        dir.to_path_buf()
    }

    #[test]
    fn update_comparisons_follow_the_version_numbers() {
        let dir = temp("compare");
        fake_exe(&dir.join(EXE_NAME), 0x80);
        std::fs::write(dir.join(README), "ReWeaver v0.1.1 (beta)\n").unwrap();
        let installed = inspect_with_min(&dir, 4);
        assert!(installed.update_available(&release("0.1.2")));
        assert!(installed.same_as(&release("0.1.1")));
        assert!(installed.newer_than_release(&release("0.1.0")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_release_for_another_platform_never_wins() {
        assert_eq!(platform_fit("reweaver-v011-win-x64.zip"), 2);
        assert_eq!(platform_fit("reweaver-v012-linux-x64.zip"), -1);
        assert_eq!(platform_fit("reweaver-v012-win-arm64.zip"), -1);
    }

    #[test]
    fn tool_links_parse() {
        assert_eq!(tool_id("https://gamebanana.com/tools/24806"), Some(24806));
        assert_eq!(tool_id("gamebanana.com/tools/24806/"), Some(24806));
        assert_eq!(tool_id("24806"), Some(24806));
        assert_eq!(tool_id("https://gamebanana.com/mods/24806"), None);
    }

    #[test]
    fn the_readme_version_line_is_read() {
        let dir = temp("readme");
        std::fs::write(dir.join(README), "ReWeaver v0.1.1 (beta)\nAn editor.\n").unwrap();
        assert_eq!(readme_version(&dir.join(README)), Some("0.1.1".into()));
        std::fs::write(dir.join(README), "Something else\n").unwrap();
        assert_eq!(readme_version(&dir.join(README)), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_folder_without_the_application_is_incomplete() {
        let dir = temp("incomplete");
        std::fs::write(dir.join(README), "ReWeaver v0.1.1 (beta)\n").unwrap();
        let found = inspect(&dir);
        assert_eq!(found.health, Health::Incomplete);
        assert!(found.problems.iter().any(|p| p.contains("missing")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_hand_copied_application_is_found_but_unmanaged() {
        let dir = temp("unmanaged");
        fake_exe(&dir.join(EXE_NAME), 0x80);
        std::fs::write(dir.join(README), "ReWeaver v0.1.1 (beta)\n").unwrap();
        let found = inspect_with_min(&dir, 4);
        assert_eq!(found.health, Health::Unmanaged);
        assert_eq!(found.version_id, Some((0, 1, 1)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unsafe_archive_paths_are_refused() {
        assert!(safe_zip_path(Path::new("ReWeaver.exe")));
        assert!(safe_zip_path(Path::new("folder/README.txt")));
        assert!(!safe_zip_path(Path::new("../escape.txt")));
        assert!(!safe_zip_path(Path::new("folder/../../escape.txt")));
        assert!(!safe_zip_path(Path::new("/absolute.txt")));
        assert!(!safe_zip_path(Path::new("CON")));
    }

    /// Small synthetic archives for the extraction tests: a name and a few bytes,
    /// never a real payload.
    fn write_archive(path: &Path, entries: &[(&str, &[u8])]) {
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

    #[test]
    fn a_normal_archive_extracts_into_nested_folders() {
        let root = temp("normal");
        let archive = root.join("payload.zip");
        write_archive(
            &archive,
            &[("ReWeaver.exe", b"MZ"), ("docs/README.txt", b"read me")],
        );
        let dest = root.join("out");
        extract_zip(&archive, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("ReWeaver.exe")).unwrap(), b"MZ");
        assert_eq!(
            std::fs::read_to_string(dest.join("docs").join("README.txt")).unwrap(),
            "read me"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_empty_archive_extracts_nothing() {
        let root = temp("empty");
        let archive = root.join("empty.zip");
        write_archive(&archive, &[]);
        let dest = root.join("out");
        extract_zip(&archive, &dest).unwrap();
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_truncated_archive_is_refused() {
        let root = temp("truncated");
        let archive = root.join("payload.zip");
        write_archive(&archive, &[("ReWeaver.exe", &[b'M'; 4096])]);
        let bytes = std::fs::read(&archive).unwrap();
        std::fs::write(&archive, &bytes[..bytes.len() - 64]).unwrap();
        assert!(extract_zip(&archive, &root.join("out")).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    fn write_link_archive(path: &Path, target: &str) {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let link = zip::write::SimpleFileOptions::default();
        zw.add_symlink("ReWeaver.exe", target, link).unwrap();
        zw.finish().unwrap();
    }

    #[test]
    fn a_symbolic_link_entry_is_refused() {
        let root = temp("symlink");
        let archive = root.join("link.zip");
        write_link_archive(&archive, "../../Windows/System32/evil.dll");
        let dest = root.join("out");
        let err = extract_zip(&archive, &dest).unwrap_err();
        assert!(err.contains("symbolic link"), "{err}");
        assert!(!dest.join("ReWeaver.exe").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_symbolic_link_with_a_large_target_is_refused() {
        let root = temp("symlink-large");
        let archive = root.join("link.zip");
        write_link_archive(&archive, &"A".repeat(1024 * 1024));
        let err = extract_zip(&archive, &root.join("out")).unwrap_err();
        assert!(err.contains("symbolic link"), "{err}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn too_many_entries_are_refused() {
        let root = temp("entries");
        let archive = root.join("many.zip");
        let names: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("f{i}.txt")).collect();
        let entries: Vec<(&str, &[u8])> =
            names.iter().map(|n| (n.as_str(), b"x" as &[u8])).collect();
        write_archive(&archive, &entries);
        let err = extract_zip(&archive, &root.join("out")).unwrap_err();
        assert!(err.contains("more than expected"), "{err}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn absolute_and_windows_paths_are_refused() {
        for name in [
            "/etc/evil.txt",
            "C:/Windows/evil.txt",
            "\\\\server\\share\\evil.txt",
        ] {
            let root = temp("abs");
            let archive = root.join("abs.zip");
            write_archive(&archive, &[(name, b"no")]);
            assert!(extract_zip(&archive, &root.join("out")).is_err(), "{name}");
            assert!(!root.join("evil.txt").exists(), "{name} wrote outside");
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn a_duplicate_entry_name_is_refused_by_the_writer() {
        use std::io::Write;
        let root = temp("duplicate");
        let path = root.join("dup.zip");
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("ReWeaver.exe", opts).unwrap();
        zw.write_all(b"first").unwrap();
        assert!(
            zw.start_file("ReWeaver.exe", opts).is_err(),
            "zip 9 refuses a name it already wrote, so a report archive cannot hold two entries with one path"
        );
        let _ = zw.finish();
        let _ = std::fs::remove_dir_all(root);
    }

    /// 9.0.5 fixed an archive whose local header names one file and whose central
    /// directory names another. Patch the local header of a normal archive and
    /// check nothing lands outside the destination, whichever way the crate reads it.
    #[test]
    fn a_local_header_name_cannot_redirect_an_entry() {
        let root = temp("dualheader");
        let archive = root.join("dual.zip");
        write_archive(&archive, &[("aaaa.txt", b"hi")]);
        let mut bytes = std::fs::read(&archive).unwrap();
        assert_eq!(&bytes[30..38], b"aaaa.txt", "the local header starts at 0");
        bytes[30..38].copy_from_slice(b"../a.txt");
        std::fs::write(&archive, bytes).unwrap();
        let dest = root.join("out");
        let outcome = extract_zip(&archive, &dest);
        assert!(
            !root.join("a.txt").exists(),
            "the local-header name escaped"
        );
        assert!(
            !root.parent().unwrap().join("a.txt").exists(),
            "the local-header name escaped above the test folder"
        );
        if outcome.is_ok() {
            assert_eq!(std::fs::read(dest.join("aaaa.txt")).unwrap(), b"hi");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_entry_that_declares_too_much_is_refused_before_it_is_written() {
        let root = temp("declared");
        let archive = root.join("declared.zip");
        write_archive(&archive, &[("ReWeaver.exe", b"MZ")]);
        let mut bytes = std::fs::read(&archive).unwrap();
        let cd = bytes
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("central directory");
        // Uncompressed size in the central directory record.
        bytes[cd + 24..cd + 28].copy_from_slice(&700_000_000u32.to_le_bytes());
        std::fs::write(&archive, bytes).unwrap();
        let dest = root.join("out");
        let err = extract_zip(&archive, &dest).unwrap_err();
        assert!(err.contains("expands to more than expected"), "{err}");
        assert!(
            !dest.join("ReWeaver.exe").exists(),
            "the oversized entry was written"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn md5_matches_the_known_vector() {
        let dir = temp("md5");
        std::fs::write(dir.join("a"), "abc").unwrap();
        assert_eq!(
            md5_file(&dir.join("a")).unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_release_replaces_the_old_copy_and_keeps_user_files() {
        let root = temp("install");
        let tools = root.join("tools");
        let dir = tools.join("ReWeaver");
        let old = payload(&dir, "0.1.1");
        std::fs::write(old.join("my-notes.txt"), "keep me").unwrap();
        let fresh = payload(&root.join("payload"), "0.1.2");
        let found = install_staged_at(&fresh, &dir, &tools, &release("0.1.2"), false, 4).unwrap();
        assert_eq!(found.health, Health::Verified);
        assert_eq!(found.version_id, Some((0, 1, 2)));
        assert!(
            dir.join("my-notes.txt").is_file(),
            "user files are preserved"
        );
        let recorded = found.manifest.as_ref().unwrap();
        assert_eq!(recorded.exe_md5, md5_file(&dir.join(EXE_NAME)).unwrap());
        assert!(
            verify(&found).is_ok(),
            "the recorded executable checksum verifies"
        );
        // A changed executable must not keep claiming the recorded digest.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(EXE_NAME))
            .unwrap();
        use std::io::Write;
        f.write_all(b"changed").unwrap();
        assert!(
            verify(&found).is_err(),
            "a changed executable fails verification"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_running_reweaver_blocks_the_update_and_keeps_the_old_copy() {
        let root = temp("running");
        let tools = root.join("tools");
        let dir = tools.join("ReWeaver");
        payload(&dir, "0.1.1");
        let fresh = payload(&root.join("payload"), "0.1.2");
        let err = install_staged_at(&fresh, &dir, &tools, &release("0.1.2"), true, 4).unwrap_err();
        assert!(err.contains("Close ReWeaver"), "{err}");
        assert_eq!(inspect(&dir).version_id, Some((0, 1, 1)));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Exercises the real GameBanana release, its published MD5, the zip
    /// layout and the README version match. It downloads about 74 MB, so it is
    /// opt-in and never part of the normal suite.
    #[test]
    #[ignore = "downloads the official ReWeaver release; set EW_REWEAVER_E2E=1 to run"]
    fn the_official_release_downloads_validates_and_installs() {
        if std::env::var("EW_REWEAVER_E2E").ok().as_deref() != Some("1") {
            return;
        }
        let release = check_latest().expect("read the official GameBanana page");
        let work = temp("official");
        let tools = work.join("tools");
        let dir = tools.join("ReWeaver");
        let found = match std::env::var_os("EW_REWEAVER_ARCHIVE") {
            // A downloaded copy avoids a second 74 MB transfer while the
            // archive still goes through the real MD5, zip and validation path.
            Some(archive) => {
                let archive = PathBuf::from(archive);
                let md5 = md5_file(&archive).expect("hash the local archive");
                assert_eq!(
                    md5, release.file.md5,
                    "the local archive is not the published one"
                );
                let payload = work.join("payload");
                extract_zip(&archive, &payload).expect("extract the official archive");
                let payload = find_payload(&payload).expect("find ReWeaver.exe in the archive");
                install_staged_at(&payload, &dir, &tools, &release, false, MIN_EXE_BYTES)
                    .expect("install the official release")
            }
            None => {
                install_release_at(&release, &dir, &tools).expect("install the official release")
            }
        };
        assert_eq!(found.health, Health::Verified);
        assert_eq!(found.version_id, Some(release.version_id));
        assert!(dir.join(README).is_file());
        assert!(dir.join(EXE_NAME).is_file());
        verify(&found).expect("the installed executable matches its recorded checksum");
        let _ = std::fs::remove_dir_all(work);
    }

    #[test]
    fn a_mismatched_archive_is_refused_before_anything_is_replaced() {
        let root = temp("mismatch");
        let tools = root.join("tools");
        let dir = tools.join("ReWeaver");
        payload(&dir, "0.1.1");
        let fresh = payload(&root.join("payload"), "0.1.2");
        let err = install_staged_at(&fresh, &dir, &tools, &release("0.1.3"), false, 4).unwrap_err();
        assert!(err.contains("README says"), "{err}");
        assert_eq!(inspect(&dir).version_id, Some((0, 1, 1)));
        let _ = std::fs::remove_dir_all(root);
    }
}
