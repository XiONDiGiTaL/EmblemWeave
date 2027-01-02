//! Updates from GitHub Releases: asking whether a newer release exists,
//! downloading its zip and swapping the new launcher in for this one.
//!
//! Downloads go through Windows' own `curl.exe` and `tar.exe`, as the mods page
//! does, so the launcher carries no HTTP client of its own.
//!
//! An update is the whole release, not just the executable: the launcher, its
//! docs and the engine sources are written over the install, while the player's
//! data, built game and fetched tools stay where they are. A running executable
//! cannot be overwritten on Windows, but it can be replaced after exit: the new
//! binary is staged as `EmblemWeave.exe.new`, the current one is kept in `Old versions`,
//! and a short script swaps them and starts the new one. A kept copy takes the name the
//! launcher has on this system: `EmblemWeave.exe.old` on Windows, `EmblemWeave.old` on Linux.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

pub const REPO: &str = "XiONDiGiTaL/EmblemWeave";
/// The asset name a Windows build is published under.
pub const ASSET_SUFFIX: &str = "-windows-x64.zip";
/// The asset name a native Linux build is published under: the whole install, launcher and engine sources.
pub const LINUX_ASSET_SUFFIX: &str = "-linux-x64.tar.gz";
/// The string `apps/emblemweave/build.rs` writes into the launcher to name the commit it was built from. The packager
/// and `tools/verify_archive.py` read the same string, so an archive and an update can both be tied to a commit.
pub const STAMP: &str = "ew-build-commit:";

/// The environment variable `AppRun` sets before it clears `APPIMAGE` when the AppImage runtime started it.
pub const APPIMAGE_MOUNT_MARKER: &str = "EMBLEMWAVE_APPIMAGE_MOUNTED";
/// The AppImage file `AppRun` records for a real mounted start. It gives the desktop entry the stable path to
/// launch and never points into the temporary mount.
pub const APPIMAGE_PATH_ENV: &str = "EMBLEMWAVE_APPIMAGE_PATH";

/// Whether `current_exe` is inside the mount folder named by `APPDIR`. A stale `APPIMAGE` from a parent
/// AppImage must not mark an ordinary tarball launcher as mounted, so the environment name alone is not
/// enough: the running executable must actually live under that mount.
fn exe_inside_appdir(get: &dyn Fn(&str) -> Option<String>, current_exe: Option<&Path>) -> bool {
    let Some(appdir) = get("APPDIR").filter(|v| !v.trim().is_empty()) else {
        return false;
    };
    let Some(exe) = current_exe else {
        return false;
    };
    let appdir = PathBuf::from(appdir);
    let appdir = std::fs::canonicalize(&appdir).unwrap_or(appdir);
    let exe = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    exe.starts_with(&appdir)
}

/// Whether the environment says this copy was started from a mounted AppImage: either the runtime's own
/// `APPIMAGE` (a launcher started without our `AppRun`) or the marker our `AppRun` records before it clears
/// `APPIMAGE`, and the running executable is inside `APPDIR` rather than an ordinary install that inherited a
/// stale environment from a parent AppImage. The mount is read-only and gets a new path every start, so this
/// copy cannot replace itself.
fn appimage_mount_marked_for(
    get: &dyn Fn(&str) -> Option<String>,
    current_exe: Option<&Path>,
) -> bool {
    let named = ["APPIMAGE", APPIMAGE_MOUNT_MARKER]
        .iter()
        .any(|name| get(name).is_some_and(|v| !v.is_empty()));
    named && exe_inside_appdir(get, current_exe)
}

pub fn running_appimage() -> bool {
    let exe = current_exe();
    appimage_mount_marked_for(&|name| std::env::var(name).ok(), exe.as_deref())
}

/// The real AppImage file from a mounted start, when `AppRun` recorded it and it still exists. A path inside the
/// temporary mount is never returned because `AppRun` only records the runtime's `APPIMAGE` file path.
fn appimage_path_from(get: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let value = get(APPIMAGE_PATH_ENV)?;
    if value.trim().is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    path.is_file().then_some(path)
}

/// Whether `exe` is the launcher inside an unpacked AppDir: `<root>/usr/bin/emblemweave` with `AppRun` and
/// `recomplauncher.json` beside the AppDir root. Such a copy is part of an AppImage folder and must be updated by
/// replacing the package (or by RecompLauncher), not by the archive updater, which expects the tarball layout.
fn appdir_launcher_layout(exe: &Path) -> bool {
    crate::platform::appdir_root_from_launcher(exe).is_some()
}

pub fn unpacked_appimage_layout() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|exe| appdir_launcher_layout(&exe))
}

/// The path a desktop entry should launch for this copy: the AppImage file itself for a mounted start, `AppRun`
/// for an unpacked AppDir, or the executable for an ordinary folder install. A mounted start without a usable
/// recorded AppImage path returns `None`, because a temporary mount path would stop working after the first close.
fn launcher_desktop_target_from(
    env: &dyn Fn(&str) -> Option<String>,
    current_exe: Option<PathBuf>,
) -> Option<PathBuf> {
    let mount_marked = appimage_mount_marked_for(env, current_exe.as_deref());
    if mount_marked && env(APPIMAGE_PATH_ENV).is_some_and(|value| !value.trim().is_empty()) {
        // A recorded AppImage path is authoritative for a real mounted start: if the file was moved or deleted,
        // skip the desktop entry rather than falling back to a path inside the temporary mount or package.
        return appimage_path_from(env);
    }
    if mount_marked {
        return None;
    }
    let exe = current_exe?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    if let Some(root) = crate::platform::appdir_root_from_launcher(&exe) {
        return Some(root.join("AppRun"));
    }
    Some(exe)
}

pub(crate) fn launcher_desktop_target() -> Option<PathBuf> {
    launcher_desktop_target_from(
        &|name| std::env::var(name).ok(),
        std::env::current_exe().ok(),
    )
}

/// Whether this launcher can install a release itself. Windows downloads a zip and swaps the executable after it exits;
/// the Linux tarball downloads a tar.gz, replaces the launcher by rename and starts it. A mounted AppImage and an
/// unpacked AppDir get their release page instead (or RecompLauncher, which owns updates for its installs).
pub fn install_supported() -> bool {
    cfg!(windows)
        || (cfg!(target_os = "linux") && !running_appimage() && !unpacked_appimage_layout())
}

/// What an install or rollback answers when RecompLauncher started this copy: its release files belong to
/// RecompLauncher, which installs every update and replacement itself.
pub const RECOMPLAUNCHER_UPDATES: &str =
    "RecompLauncher installs EmblemWeave updates for this copy; update it from RecompLauncher.";

/// What the card says where [`install_supported`] is false.
pub const INSTALL_UNAVAILABLE: &str =
    "This copy cannot replace itself. Replace a mounted AppImage with the new AppImage file (or use an \
     AppImageUpdate-compatible tool with the published .zsync file), and update an unpacked AppDir by replacing its \
     folder or through RecompLauncher. Your data and saves are kept.";

/// One file attached to a release, with the size and SHA-256 GitHub records for it when the response carries them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

/// A published release, as much of it as the launcher shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Option<(u32, u32, u32)>,
    pub notes: String,
    pub page: String,
    /// The Windows zip: its name, download URL and published hash.
    pub asset: Option<Asset>,
    /// The native Linux archive (`-linux-x64.tar.gz`), when the release carries one.
    pub linux: Option<Asset>,
    /// The release's `release-manifest.json`, which also pins an archive's SHA-256 and size.
    pub manifest: Option<Asset>,
}

/// What `release-manifest.json` pins for one archive.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pin {
    sha256: String,
    size: Option<u64>,
    /// The commit the release's launcher was built from, when the manifest names one.
    commit: Option<String>,
}

impl Release {
    /// The archive this system installs: the Windows zip, or the native Linux tar.gz. `None` when the release carries
    /// no archive for this system, and the card then offers the release page instead of an install.
    pub fn asset_for_platform(&self) -> Option<&Asset> {
        if cfg!(windows) {
            self.asset.as_ref()
        } else {
            self.linux.as_ref()
        }
    }
}

/// Whether RecompLauncher started this copy. It sets `RECOMPLAUNCHER=1` on the programs it starts and installs every
/// release itself, so such a copy never checks for, downloads or swaps in a release of its own: two updaters on one
/// folder fight.
pub fn managed_by_recomplauncher() -> bool {
    managed_by_recomplauncher_from(&|k| std::env::var(k).ok())
}

/// The guard [`install`] and [`restore_previous`] share: a copy RecompLauncher started refuses both with the
/// message that points at RecompLauncher. Pure over the environment lookup so tests cover it without changing
/// the process environment.
fn refuse_when_managed(env: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    if managed_by_recomplauncher_from(env) {
        return Err(RECOMPLAUNCHER_UPDATES.into());
    }
    Ok(())
}

pub fn managed_by_recomplauncher_from(env: &dyn Fn(&str) -> Option<String>) -> bool {
    env("RECOMPLAUNCHER").is_some_and(|v| v.trim() == "1")
}

pub fn version_now() -> (u32, u32, u32) {
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0))
}

/// `v0.1.4`, `0.1.4` and `0.1.4-rc1` all give `(0, 1, 4)`.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let t = text.trim().trim_start_matches(['v', 'V']);
    let mut parts = t.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Whether `tag` names a release newer than `now`.
pub fn is_newer(tag: &str, now: (u32, u32, u32)) -> bool {
    parse_version(tag).is_some_and(|v| v > now)
}

/// A release version with its prerelease part, ordered the way semver orders versions: `0.1.48-beta.1` is newer than
/// `0.1.47` and older than `0.1.48`. Build metadata (`+...`) does not change the order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Semver {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    /// Lowercase prerelease identifiers; empty for a stable release.
    pub pre: Vec<String>,
}

impl Semver {
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

fn compare_pre_id(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        _ => a.cmp(b),
    }
}

impl Ord for Semver {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        self.major
            .cmp(&other.major)
            .then(self.minor.cmp(&other.minor))
            .then(self.patch.cmp(&other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A stable release is newer than any prerelease of the same version.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let ord = compare_pre_id(a, b);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for Semver {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// `v0.1.48-beta.1`, `0.1.48-rc.2` and `0.1.48` parsed with the prerelease part. Anything that is not a
/// `major.minor.patch[-prerelease]` version gives `None`; a tag like `nightly` never takes part in update checks.
pub fn parse_semver(text: &str) -> Option<Semver> {
    let t = text.trim().trim_start_matches(['v', 'V']);
    let without_build = t.split('+').next().unwrap_or(t);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let pre = pre
        .map(|p| {
            p.split('.')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(Semver {
        major,
        minor,
        patch,
        pre,
    })
}

/// Whether release `tag` is newer than the version `current` with semver ordering, prereleases included.
pub fn is_newer_than(tag: &str, current: &str) -> bool {
    match (parse_semver(tag), parse_semver(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Whether this launcher is itself a prerelease build, for example `0.1.48-beta.1`.
/// Beta builds follow the beta channel by default so they can find newer betas and the stable release that
/// replaces them.
pub fn is_prerelease_build() -> bool {
    parse_semver(env!("CARGO_PKG_VERSION")).is_some_and(|v| v.is_prerelease())
}

/// A release tag in the same `major.minor.patch` form as `CARGO_PKG_VERSION`, which is how the carried-build stamp is
/// compared. A tag that is not a version is kept as written.
fn version_text(tag: &str) -> String {
    parse_version(tag)
        .map(|(a, b, c)| format!("{a}.{b}.{c}"))
        .unwrap_or_else(|| tag.trim().to_string())
}

pub(crate) fn system_tool(name: &str) -> PathBuf {
    #[cfg(not(windows))]
    {
        // A Unix launcher must use its own curl/tar. Under WSL, `curl.exe`
        // resolves to the Windows binary, which cannot write a `/tmp` path.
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

pub(crate) fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

const MAX_FETCH_BYTES: usize = 16 * 1024 * 1024;

/// `curl` with the launcher's user agent; the output is the response body.
/// The HTTP status is read so a rate limit or an unavailable release can be
/// named instead of being reported as a transport failure.
pub(crate) fn fetch_bytes(url: &str, accept: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") && !loopback_http(url) {
        return Err("the request address is not an HTTPS URL".into());
    }
    let max = MAX_FETCH_BYTES.to_string();
    let mut command = Command::new(system_tool("curl.exe"));
    command.args([
        "-sS",
        "-L",
        "--proto-redir",
        "=https",
        "--max-time",
        "120",
        "--max-filesize",
        &max,
        "--retry",
        "2",
        "--retry-delay",
        "1",
        "-A",
        concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
        "-H",
    ]);
    command.arg(format!("Accept: {accept}"));
    command.args(["-w", "\n%{http_code}", url]);
    let out = hidden(&mut command)
        .output()
        .map_err(|e| curl_launch_error(&e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if err.contains("Maximum file size exceeded") || err.contains("(63)") {
            return Err(format!(
                "the reply is larger than the {} MiB limit",
                MAX_FETCH_BYTES >> 20
            ));
        }
        return Err(format!("the request failed: {err}"));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (body, status) = stdout
        .rsplit_once('\n')
        .and_then(|(body, code)| code.trim().parse::<u16>().ok().map(|code| (body, code)))
        .unwrap_or((stdout.as_ref(), 0));
    if body.len() > MAX_FETCH_BYTES {
        return Err(format!(
            "the reply is larger than the {} MiB limit",
            MAX_FETCH_BYTES >> 20
        ));
    }
    if (200..300).contains(&status) {
        return Ok(body.as_bytes().to_vec());
    }
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned));
    Err(match status {
        404 => "no release was found for this repository".into(),
        403 | 429 => format!(
            "GitHub refused the request (HTTP {status}): rate limit or access denied{}. Try again later.",
            message
                .map(|m| format!(" ({m})"))
                .unwrap_or_default()
        ),
        _ => format!(
            "GitHub answered HTTP {status}{}",
            message
                .map(|m| format!(": {m}"))
                .unwrap_or_default()
        ),
    })
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    fetch_bytes(url, "application/vnd.github+json")
}

/// Where the release answer is read from. `EMBLEMWAVE_RELEASES_API` points it at another address: a mirror, or a test
/// release on this machine.
pub fn releases_api() -> String {
    std::env::var("EMBLEMWAVE_RELEASES_API")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| format!("https://api.github.com/repos/{REPO}/releases/latest"))
}

/// The newest published stable release. GitHub's `releases/latest` endpoint leaves out drafts and prereleases, so a
/// stable user is never moved onto a beta by this call.
pub fn latest() -> Result<Release, String> {
    let api = releases_api();
    if !api.starts_with("https://") && !loopback_http(&api) {
        return Err("the release address is not https".into());
    }
    let body = fetch(&api)?;
    release_from_json(&body)
}

/// Parse the releases list endpoint for one channel. `include_prerelease == false` skips entries GitHub marks as
/// prereleases and tags with a prerelease suffix, so the stable channel never offers a beta. `include_prerelease ==
/// true` keeps both, so a beta build can move to the next beta or to the stable release that replaces it.
pub fn newest_for_channel_from_list_json(
    body: &[u8],
    include_prerelease: bool,
) -> Result<Release, String> {
    let list: Vec<serde_json::Value> = serde_json::from_slice(body)
        .map_err(|e| format!("GitHub answered with something unexpected: {e}"))?;
    let mut best: Option<(Semver, Release)> = None;
    for entry in &list {
        if entry
            .get("draft")
            .and_then(|d| d.as_bool())
            .unwrap_or(false)
        {
            continue;
        }
        let marked_prerelease = entry
            .get("prerelease")
            .and_then(|p| p.as_bool())
            .unwrap_or(false);
        let Ok(bytes) = serde_json::to_vec(entry) else {
            continue;
        };
        let Ok(rel) = release_from_json(&bytes) else {
            continue;
        };
        let Some(version) = parse_semver(&rel.tag) else {
            continue;
        };
        if !include_prerelease && (marked_prerelease || version.is_prerelease()) {
            continue;
        }
        let replace = match &best {
            Some((known, _)) => version > *known,
            None => true,
        };
        if replace {
            best = Some((version, rel));
        }
    }
    best.map(|(_, rel)| rel)
        .ok_or_else(|| "no published release with a version tag was found".to_string())
}

/// The newest release for the chosen channel from the GitHub releases feed. `prerelease == false` keeps stable
/// releases only; `prerelease == true` also considers prereleases, so a beta build finds a newer beta or the
/// stable release that replaces it. `EMBLEMWAVE_RELEASES_API` overrides both channels with one recorded release,
/// for mirrors and tests; normal runs always read the GitHub releases feed for `REPO`.
pub fn latest_for_channel(prerelease: bool) -> Result<Release, String> {
    let overridden = std::env::var("EMBLEMWAVE_RELEASES_API")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    if overridden {
        return latest();
    }
    let api = format!("https://api.github.com/repos/{REPO}/releases?per_page=100");
    let body = fetch(&api)?;
    newest_for_channel_from_list_json(&body, prerelease)
}

/// One attached file from a GitHub release object. A missing download URL or name makes it unusable.
pub(crate) fn asset_from_json(v: &serde_json::Value) -> Option<Asset> {
    Some(Asset {
        name: v.get("name")?.as_str()?.to_string(),
        url: v.get("browser_download_url")?.as_str()?.to_string(),
        size: v.get("size").and_then(|s| s.as_u64()),
        sha256: v
            .get("digest")
            .and_then(|d| d.as_str())
            .and_then(|d| d.strip_prefix("sha256:"))
            .map(str::to_ascii_lowercase)
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())),
    })
}

/// The first 64-character hex run after `marker`. The release notes quote the zip's hash as
/// `` `sha256` of the zip: `<hash>` ``, which older releases publish even when GitHub records no asset digest.
fn sha256_after(text: &str, marker: &str) -> Option<String> {
    let start = text
        .to_ascii_lowercase()
        .find(&marker.to_ascii_lowercase())?
        + marker.len();
    let bytes = text.as_bytes();
    let mut i = start;
    while i + 64 <= bytes.len() {
        if bytes[i..i + 64].iter().all(u8::is_ascii_hexdigit) {
            return Some(String::from_utf8_lossy(&bytes[i..i + 64]).to_ascii_lowercase());
        }
        i += 1;
    }
    None
}

/// Reads a GitHub release object. Separated from the request so it can be
/// tested against recorded responses.
pub fn release_from_json(body: &[u8]) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_slice(body)
        .map_err(|e| format!("GitHub answered with something unexpected: {e}"))?;
    let tag = v
        .get("tag_name")
        .and_then(|t| t.as_str())
        .unwrap_or_default()
        .to_string();
    if tag.is_empty() {
        return Err("the release has no tag".into());
    }
    let body_text = v.get("body").and_then(|b| b.as_str()).unwrap_or_default();
    let assets = v.get("assets").and_then(|a| a.as_array());
    let zip_sha = sha256_after(body_text, "of the zip:");
    let mut asset = assets.and_then(|a| {
        a.iter()
            .filter_map(asset_from_json)
            .find(|a| a.name.ends_with(ASSET_SUFFIX))
    });
    if let Some(a) = asset.as_mut() {
        if a.sha256.is_none() {
            a.sha256 = zip_sha;
        }
    }
    let linux = assets.and_then(|a| {
        a.iter()
            .filter_map(asset_from_json)
            .find(|a| a.name.ends_with(LINUX_ASSET_SUFFIX))
    });
    // A release carries one manifest per archive it can install: `release-manifest.json` names the Windows zip and
    // `release-manifest-linux.json` the Linux tar.gz. This system reads its own first.
    let manifest_names: &[&str] = if cfg!(windows) {
        &["release-manifest.json"]
    } else {
        &["release-manifest-linux.json", "release-manifest.json"]
    };
    let manifest = assets.and_then(|a| {
        manifest_names.iter().find_map(|want| {
            a.iter()
                .filter_map(asset_from_json)
                .find(|asset| asset.name.eq_ignore_ascii_case(want))
        })
    });
    Ok(Release {
        version: parse_version(&tag),
        notes: body_text.to_string(),
        page: v
            .get("html_url")
            .and_then(|p| p.as_str())
            .unwrap_or_default()
            .to_string(),
        asset,
        linux,
        manifest,
        tag,
    })
}

/// Where a downloaded update is unpacked. It is disposable: the new launcher
/// is moved out of it before the swap script starts.
pub fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("emblemweave-update")
}

fn tree_bytes(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

/// Remove the previous update's download and unpack folders. A failed or
/// interrupted update can leave a partial zip or an old executable here; none
/// of it is needed once this launcher is running. Saves, profiles and the
/// engine build are elsewhere and are never touched.
pub fn clean_cache() -> u64 {
    let dir = cache_dir();
    let freed = tree_bytes(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    // The swap scripts delete themselves, but one interrupted by a reboot can
    // stay behind. They hold no user data either.
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for e in entries.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name.starts_with("emblemweave-update-") && name.ends_with(".cmd") {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    freed
}

/// The launcher running now.
pub fn current_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// Where builds replaced by updates are kept: `Old versions\EmblemWeave.exe.old*` and `Old versions/EmblemWeave.old*`
/// beside the launcher, so an update never leaves an `.old` file in the install root.
///
/// Multiple previous builds are kept, with incrementing extensions: .old, .old.1, .old.2, etc.
pub fn backup_exes() -> Vec<PathBuf> {
    current_exe()
        .map(|exe| kept_launchers(&old_versions_dir(&exe)))
        .unwrap_or_default()
}

/// The launcher's file name without its extension: `EmblemWeave.exe` on Windows, `EmblemWeave` on Linux. A kept copy
/// takes that name and `.old`, `.old.1`, … after it.
fn backup_base() -> &'static str {
    if cfg!(windows) {
        "EmblemWeave.exe"
    } else {
        "EmblemWeave"
    }
}

/// The number a kept copy carries: `<base>.old` is 0, `<base>.old.2` is 2. Both spellings are read, so a folder
/// written by a build for the other system is still understood, and the order of the copies is the number.
fn backup_number(name: &str) -> Option<u32> {
    for base in ["EmblemWeave.exe", "EmblemWeave"] {
        let Some(rest) = name.strip_prefix(base).and_then(|r| r.strip_prefix(".old")) else {
            continue;
        };
        if rest.is_empty() {
            return Some(0);
        }
        return rest.strip_prefix('.').and_then(|n| n.parse().ok());
    }
    None
}

/// The kept launchers in `dir`, oldest first. The order comes from the number in the name, not from the text: a plain
/// string sort puts `.old.10` before `.old.2`, so Restore used to hand back the oldest copy.
fn kept_launchers(dir: &Path) -> Vec<PathBuf> {
    let mut kept: Vec<(u32, PathBuf)> = std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let number = backup_number(path.file_name()?.to_str()?)?;
            Some((number, path))
        })
        .collect();
    kept.sort_by_key(|(number, _)| *number);
    kept.into_iter().map(|(_, path)| path).collect()
}

/// The folder beside the launcher that keeps previous builds.
fn old_versions_dir(exe: &Path) -> PathBuf {
    exe.with_file_name("Old versions")
}

/// Move the `.old` an earlier version wrote beside the launcher into `Old versions`, and give every kept copy this
/// system's launcher name, so the install root is clear and the folder reads the same on every install.
pub fn migrate_legacy_backup() {
    if let Some(exe) = current_exe() {
        migrate_backup(&exe);
    }
}

fn migrate_backup(exe: &Path) {
    let dir = old_versions_dir(exe);
    rename_to_platform_names(&dir);
    for legacy in legacy_backup_paths(exe) {
        if !legacy.is_file() {
            continue;
        }
        // The next free number keeps the older copy behind the ones already kept, so Restore still offers the newest.
        let kept = dir.join(next_old_version_name(&dir));
        // A move keeps the install from holding two copies of the same build; if it fails the file stays put and the next
        // start tries again.
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::rename(&legacy, &kept);
        }
    }
}

/// The `.old` files an earlier build could have written beside the launcher. Builds before the `Old versions` folder
/// wrote `EmblemWeave.exe.old` on every system, so that name is checked on Linux too.
fn legacy_backup_paths(exe: &Path) -> Vec<PathBuf> {
    let mut names = vec![
        "EmblemWeave.exe.old".to_string(),
        format!("{}.old", backup_base()),
    ];
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| exe.with_file_name(name))
        .collect()
}

/// Give a kept copy the launcher name this system uses, keeping its number: `EmblemWeave.exe.old.1` becomes
/// `EmblemWeave.old.1` on Linux, and the other way round on Windows. Restore reads both spellings, so the order and the
/// copy it picks do not change; the folder just stops mixing the two names.
fn rename_to_platform_names(dir: &Path) {
    for path in kept_launchers(dir) {
        let Some(number) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(backup_number)
        else {
            continue;
        };
        let wanted = if number == 0 {
            format!("{}.old", backup_base())
        } else {
            format!("{}.old.{number}", backup_base())
        };
        if path.file_name().is_some_and(|n| n == wanted.as_str()) {
            continue;
        }
        let target = dir.join(&wanted);
        if !target.exists() {
            let _ = std::fs::rename(&path, &target);
        }
    }
}

pub fn has_backup() -> bool {
    !backup_exes().is_empty()
}

/// The SHA-256 of a file, read in chunks so a release zip does not have to fit in memory.
pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(ew_format::hex(hasher.finalize()))
}

/// The archive hash and size `release-manifest.json` pins, and the commit its launcher was built from.
///
/// `None` when the manifest describes a different archive of the same release: a manifest written for the Windows zip
/// says nothing about the Linux tar.gz, so it cannot verify it. The digest GitHub records and the hash in the notes
/// still do.
fn manifest_pin(body: &[u8], archive_name: &str) -> Result<Option<Pin>, String> {
    let v: serde_json::Value = serde_json::from_slice(body)
        .map_err(|e| format!("release-manifest.json is not JSON: {e}"))?;
    let archive = v
        .get("archive")
        .ok_or("release-manifest.json has no archive entry")?;
    let name = archive
        .get("name")
        .and_then(|n| n.as_str())
        .ok_or("release-manifest.json does not name its archive")?;
    if !name.eq_ignore_ascii_case(archive_name) {
        return Ok(None);
    }
    let sha = archive
        .get("sha256")
        .and_then(|s| s.as_str())
        .ok_or("release-manifest.json has no archive SHA-256")?;
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "release-manifest.json's archive SHA-256 is malformed: {sha}"
        ));
    }
    let commit = v
        .get("build")
        .and_then(|b| b.get("launcher"))
        .and_then(|l| l.get("commit"))
        .or_else(|| v.get("source").and_then(|s| s.get("commit")))
        .and_then(|c| c.as_str())
        .map(str::to_ascii_lowercase)
        .filter(|c| c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit()));
    Ok(Some(Pin {
        sha256: sha.to_ascii_lowercase(),
        size: archive.get("size").and_then(|s| s.as_u64()),
        commit,
    }))
}

/// Reject a download that is not the exact file the release published: the wrong size (an interrupted download) or the
/// wrong SHA-256 (a corrupted or substituted archive). The hash comes from GitHub's asset digest, the release notes, or
/// the release's `release-manifest.json`. When more than one is published they must agree. Returns the commit the
/// release's launcher was built from, when its manifest names one.
fn verify_download(file: &Path, release: &Release) -> Result<Option<String>, String> {
    let asset = release
        .asset_for_platform()
        .ok_or("that release has no download for this system")?;
    let size = std::fs::metadata(file)
        .map_err(|e| format!("reading the downloaded archive: {e}"))?
        .len();
    if let Some(want) = asset.size {
        if size != want {
            return Err(format!(
                "the download is incomplete: {size} bytes arrived, the release publishes {want}. Nothing was installed; try the update again."
            ));
        }
    }
    let mut sha = asset.sha256.clone();
    let mut published_size = asset.size;
    let mut commit: Option<String> = None;
    if let Some(manifest) = &release.manifest {
        if !manifest.url.starts_with("https://") && !loopback_http(&manifest.url) {
            return Err("the release manifest address is not https".into());
        }
        match fetch(&manifest.url) {
            Ok(body) => {
                // A manifest written for another archive of this release pins nothing here.
                if let Some(pin) = manifest_pin(&body, &asset.name)? {
                    if let Some(known) = &sha {
                        if !known.eq_ignore_ascii_case(&pin.sha256) {
                            return Err(format!(
                                "the release's SHA-256 ({known}) and release-manifest.json ({}) disagree; nothing was installed",
                                pin.sha256
                            ));
                        }
                    }
                    if let (Some(a), Some(b)) = (published_size, pin.size) {
                        if a != b {
                            return Err(format!(
                                "the release's archive size ({a}) and release-manifest.json ({b}) disagree; nothing was installed"
                            ));
                        }
                    }
                    sha = Some(pin.sha256);
                    if pin.size.is_some() {
                        published_size = pin.size;
                    }
                    commit = pin.commit;
                }
            }
            // The manifest is a second source, not the only one: a digest or the hash in the notes still verifies the zip.
            Err(e) if sha.is_none() => {
                return Err(format!(
                    "the release's SHA-256 could not be read from release-manifest.json ({e}), and it publishes no other one; nothing was installed"
                ));
            }
            Err(_) => {}
        }
    }
    let Some(expected) = sha else {
        return Err(
            "the release publishes no SHA-256 for its archive, so EmblemWeave cannot verify the download. Install it from the release page and check SHA256SUMS."
                .into(),
        );
    };
    let got = sha256_file(file)?;
    if got != expected {
        return Err(format!(
            "the download does not match the SHA-256 the release publishes: got {got}, expected {expected}. Nothing was installed; try the update again."
        ));
    }
    if let Some(want) = published_size {
        if size != want {
            return Err(format!(
                "the download is incomplete: {size} bytes arrived, release-manifest.json publishes {want}. Nothing was installed; try the update again."
            ));
        }
    }
    Ok(commit)
}

/// Download this system's archive, check it against the hash the release publishes, unpack it into `dir`, and return the
/// launcher inside it. An archive that does not match is deleted and never unpacked.
///
/// On Linux the launcher must also carry a `ew-build-commit` stamp, and that stamp must agree with the commit the
/// release's manifest names: a hand-built archive with no stamp, or one built from another commit, never replaces the
/// install.
pub fn download(release: &Release, dir: &Path) -> Result<PathBuf, String> {
    if !install_supported() {
        return Err(INSTALL_UNAVAILABLE.into());
    }
    let asset = release
        .asset_for_platform()
        .ok_or("that release has no download for this system")?;
    let (name, url) = (&asset.name, &asset.url);
    if !url.starts_with("https://") && !loopback_http(url) {
        return Err("the download address is not https".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let archive = dir.join(crate::mods::clean_name(name));
    // An interrupted download must not be mistaken for the new archive.
    let _ = std::fs::remove_file(&archive);
    let out = hidden(Command::new(system_tool("curl.exe")).args([
        "-sSfL",
        "--proto-redir",
        "=https",
        "--max-time",
        "900",
        "-A",
        concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
        "-o",
    ]))
    .arg(&archive)
    .arg(url)
    .output()
    .map_err(|e| curl_launch_error(&e))?;
    if !out.status.success() {
        return Err(format!(
            "the download failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let commit = match verify_download(&archive, release) {
        Ok(commit) => commit,
        Err(e) => {
            let _ = std::fs::remove_file(&archive);
            return Err(e);
        }
    };
    let unpacked = dir.join("unpacked");

    let _ = std::fs::remove_dir_all(&unpacked);
    std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
    // Windows tar reads the zip; GNU tar reads the Linux release with -xzf.
    let flags = if cfg!(windows) { "-xf" } else { "-xzf" };
    let out = hidden(
        Command::new(system_tool("tar.exe"))
            .arg(flags)
            .arg(&archive)
            .arg("-C")
            .arg(&unpacked),
    )
    .output()
    .map_err(|e| format!("running tar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "the download could not be unpacked: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let exe = if cfg!(windows) {
        find_exe(&unpacked, 3)
            .ok_or_else(|| "the download has no EmblemWeave.exe in it".to_string())?
    } else {
        find_linux_launcher(&unpacked, 3).ok_or_else(|| {
            "the download has no EmblemWeave launcher with engine sources beside it".to_string()
        })?
    };
    if !cfg!(windows) {
        check_launcher_stamp(&exe, commit.as_deref())?;
    }
    Ok(exe)
}

/// Finish an update that an older launcher started but could not complete.
///
/// Before this release the updater moved only `EmblemWeave.exe` out of the download cache and left the rest of the
/// unpacked release there. The new executable starts, sees a matching release with no executable of its own, and writes
/// the docs and engine sources from it before [`clean_cache`] removes the folder. A release downloaded by this version
/// still has its executable (it is copied, not moved), so it is skipped: its overlay already ran.
pub fn finish_interrupted_update(install: &Path, engine: &Path) -> Result<usize, String> {
    let cache = cache_dir().join("unpacked");
    let Some(release) = incomplete_release(&cache) else {
        // A launcher from before `carried_by` existed wrote the whole release but left its executable in the cache. Its
        // presence proves this launcher came from an in-place update, so record the carry even though the sources were
        // already written (issue #56). This is idempotent with the marker [`install`] writes.
        if release_of_this_version(&cache).is_some() {
            crate::engine::mark_build_carried(engine, env!("CARGO_PKG_VERSION"));
        }
        return Ok(0);
    };
    let copied = overlay_release(&release, install, engine)?;
    crate::engine::mark_build_carried(engine, env!("CARGO_PKG_VERSION"));
    Ok(copied)
}

/// The unpacked release for this launcher's own version, executable included or not. A matching folder in the update
/// cache is how the first start after an update knows the build beside it was carried forward; whether it still needs
/// its sources written is [`incomplete_release`]'s question.
/// Whether a release folder carries engine sources in either supported layout.
fn has_engine_sources(root: &Path) -> bool {
    [weave_core::ENGINE_DIR, weave_core::LEGACY_ENGINE_DIR]
        .into_iter()
        .any(|name| root.join("engine").join(name).is_dir())
}

fn release_of_this_version(cache: &Path) -> Option<PathBuf> {
    for entry in std::fs::read_dir(cache).ok()?.flatten() {
        let root = entry.path();
        if !root.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let tag = name.split_once('-').map(|(_, tag)| tag).unwrap_or(&name);
        if parse_version(tag) != Some(version_now()) {
            continue;
        }
        if root.join("docs").join("PACKAGE.md").is_file() && has_engine_sources(&root) {
            return Some(root);
        }
    }
    None
}

fn incomplete_release(cache: &Path) -> Option<PathBuf> {
    // The old updater's signature: the executable was moved out, but the release and its manifest remain.
    release_of_this_version(cache).filter(|root| !root.join("EmblemWeave.exe").is_file())
}

fn find_exe(dir: &Path, depth: usize) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                if let Some(f) = find_exe(&p, depth - 1) {
                    return Some(f);
                }
            }
        } else if p
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("EmblemWeave.exe"))
        {
            return Some(p);
        }
    }
    None
}

/// The commit a launcher was built from: the `ew-build-commit:<sha>` string `build.rs` writes into the binary. It is
/// the same string `tools/verify_archive.py` reads out of a packed archive.
pub fn launcher_stamp(exe: &Path) -> Result<String, String> {
    let bytes = std::fs::read(exe).map_err(|e| format!("reading {}: {e}", exe.display()))?;
    let needle = STAMP.as_bytes();
    let mut i = 0;
    while i + needle.len() + 40 <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let hex = &bytes[i + needle.len()..i + needle.len() + 40];
            if hex.iter().all(u8::is_ascii_hexdigit) {
                return Ok(String::from_utf8_lossy(hex).to_ascii_lowercase());
            }
        }
        i += 1;
    }
    Err(format!(
        "the launcher in the download carries no {STAMP} stamp, so nothing ties it to a commit; nothing was installed"
    ))
}

/// Refuse a launcher that names no commit, or that names a different commit than the release does. This is the check
/// `tools/verify_archive.py --expect-commit` makes on a packed archive, made again before an update replaces an install.
fn check_launcher_stamp(exe: &Path, expect: Option<&str>) -> Result<String, String> {
    let stamp = launcher_stamp(exe)?;
    if let Some(want) = expect {
        if !stamp.eq_ignore_ascii_case(want) {
            return Err(format!(
                "the archive's launcher was built from {stamp}, but the release names {want}; nothing was installed"
            ));
        }
    }
    Ok(stamp)
}

/// The `EmblemWeave` launcher inside an unpacked Linux release. Its folder also holds `engine/weavecore`
/// or legacy `engine/fefw-recomp`, so a stray script in a sub-folder is not mistaken for it.
fn find_linux_launcher(dir: &Path, depth: usize) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                if let Some(f) = find_linux_launcher(&p, depth - 1) {
                    return Some(f);
                }
            }
        } else if p.file_name().is_some_and(|n| n == "EmblemWeave")
            && p.parent().is_some_and(has_engine_sources)
        {
            return Some(p);
        }
    }
    None
}

/// Give a file the executable bits a launcher needs.
fn executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)
            .map_err(|e| format!("reading {}: {e}", path.display()))?
            .permissions();
        perms.set_mode(0o755);
        return std::fs::set_permissions(path, perms)
            .map_err(|e| format!("making {} runnable: {e}", path.display()));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Replace the release in this install with the downloaded one, then start the new launcher.
///
/// The launcher, its docs and the engine sources are the release; `data`, the built game, the Python environment and the
/// fetched third-party sources are not in the zip and are left exactly where they are. The engine is written where this
/// copy actually reads it (`engine_root`), so an install that reuses an older checkout updates that checkout rather than
/// creating a second, stale copy beside it. `portable.txt` is never copied: an update must not switch a profile install to
/// portable storage behind the player's back. The caller closes the window afterwards; the script waits for the running
/// executable to be free and starts the new one.
pub fn install(
    new_exe: &Path,
    engine_root: Option<&Path>,
    keep_previous: bool,
    release_tag: &str,
    capture: Option<&Path>,
) -> Result<(), String> {
    refuse_when_managed(&|k| std::env::var(k).ok())?;
    if !install_supported() {
        return Err(INSTALL_UNAVAILABLE.into());
    }
    let target = current_exe().ok_or("the launcher's own path is unknown")?;
    install_to(
        &target,
        new_exe,
        engine_root,
        keep_previous,
        release_tag,
        capture,
        crate::engine::run_dir().as_deref(),
    )
}

/// [`install`] with the launcher's own path and the kept build's folder passed in, so a test can drive the whole
/// sequence (overlay, kept copy, replace, restart) against a temporary install.
fn install_to(
    target: &Path,
    new_exe: &Path,
    engine_root: Option<&Path>,
    keep_previous: bool,
    release_tag: &str,
    capture: Option<&Path>,
    play: Option<&Path>,
) -> Result<(), String> {
    let staged = install_into(
        new_exe,
        target,
        &old_versions_dir(target),
        play,
        engine_root,
        keep_previous,
        release_tag,
    )?;
    if cfg!(windows) {
        // Windows locks a running executable: the script moves the staged file into place after this process exits.
        swap_script(&staged, target, &update_log(), failure_marker().as_deref())
    } else {
        // Linux can replace a running program's file: the rename keeps this process on the old file and puts the new
        // launcher at the same path. Start it now; the caller closes this window.
        executable(&staged)?;
        std::fs::rename(&staged, target)
            .map_err(|e| format!("replacing {}: {e}", target.display()))?;
        let mut child = Command::new(target);
        child.current_dir(target.parent().unwrap_or(Path::new(".")));
        // `--install-update PATH`: the new window draws itself and saves that frame, so a run can see the restart. The
        // Windows swap script starts the launcher with no arguments, so the path is used on Linux only.
        if let Some(path) = capture {
            child.arg("--screenshot").arg(path);
        }
        child
            .spawn()
            .map_err(|e| format!("starting the new launcher: {e}"))?;
        Ok(())
    }
}

/// The part of [`install`] that runs before the restart, with the running launcher's paths passed in so a test can drive
/// the same sequence against a temporary install. `play` is the folder holding the kept build's `emblemweave.ini`; when there is
/// none, the release is still written but no carry is recorded. Returns the staged launcher the swap script replaces
/// `target` with.
fn install_into(
    new_exe: &Path,
    target: &Path,
    old_versions: &Path,
    play: Option<&Path>,
    engine_root: Option<&Path>,
    keep_previous: bool,
    release_tag: &str,
) -> Result<PathBuf, String> {
    let install = target.parent().ok_or("the launcher's folder is unknown")?;
    let release = new_exe
        .parent()
        .ok_or("the download has no release folder")?;
    let engine = engine_root.map(Path::to_path_buf).unwrap_or_else(|| {
        let parent = install.join("engine");
        let weave = parent.join(weave_core::ENGINE_DIR);
        if weave.is_dir() {
            weave
        } else {
            parent.join(weave_core::ENGINE_DIR)
        }
    });
    // The executable is the one file that cannot be written while it runs. Stage it beside the old one and let the
    // script move it once this process has exited. Stage it before the sources: if the overlay then fails, there is no
    // half-written new launcher waiting to be started and the previous version's backup is still intact.
    let staged = PathBuf::from(format!("{}.new", target.display()));
    std::fs::copy(new_exe, &staged).map_err(|e| format!("staging the new launcher: {e}"))?;
    if let Err(e) = overlay_release(release, install, &engine) {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    // The compiled game was deliberately kept: say so before the restart, so Overview opens ready to play instead of
    // treating the carried build as one from another release (issue #56).
    if let Some(play) = play {
        crate::engine::mark_build_carried_in(&engine, play, &version_text(release_tag));
    }
    if keep_previous {
        // The backup lives in `Old versions\`; the folder does not exist yet on an install that has never updated.
        if let Err(e) = std::fs::create_dir_all(old_versions) {
            let _ = std::fs::remove_file(&staged);
            return Err(format!("creating the Old versions folder: {e}"));
        }
        // Copying a running executable is allowed; replacing it is not. Do it only once the release is known to be
        // complete, so a failed update does not overwrite the version Restore would go back to.
        // Save with incrementing extension: .old, .old.1, .old.2, etc.
        let backup_name = next_old_version_name(old_versions);
        if let Err(e) = std::fs::copy(&target, old_versions.join(&backup_name)) {
            let _ = std::fs::remove_file(&staged);
            return Err(format!("keeping the current version: {e}"));
        }
    }
    Ok(staged)
}

/// The next kept-copy name for the launcher on this system: `EmblemWeave.exe.old`, then `.old.1`, `.old.2`, … on
/// Windows, and `EmblemWeave.old`, `.old.1`, … on Linux. `restore_previous` puts the highest number back.
fn next_old_version_name(old_versions: &Path) -> String {
    let base = backup_base();
    let highest = kept_launchers(old_versions)
        .iter()
        .filter_map(|p| p.file_name()?.to_str().and_then(backup_number))
        .max();
    match highest {
        None => format!("{base}.old"),
        Some(n) => format!("{base}.old.{}", n + 1),
    }
}

/// Put the most recent kept build back (the one with the highest version number).
pub fn restore_previous() -> Result<(), String> {
    refuse_when_managed(&|k| std::env::var(k).ok())?;
    let target = current_exe().ok_or("the launcher's own path is unknown")?;
    let staged = restore_staged(&target, &old_versions_dir(&target))?;
    if cfg!(windows) {
        return swap_script(&staged, &target, &update_log(), failure_marker().as_deref());
    }
    // Linux replaces the running program's file with a rename, then starts it.
    executable(&staged)?;
    std::fs::rename(&staged, &target)
        .map_err(|e| format!("putting the previous launcher back: {e}"))?;
    Command::new(&target)
        .current_dir(target.parent().unwrap_or(Path::new(".")))
        .spawn()
        .map_err(|e| format!("starting the previous launcher: {e}"))?;
    Ok(())
}

/// The part of a Restore that runs before the swap, with the launcher's paths passed in so a test can drive the whole
/// sequence.
///
/// The launcher this Restore replaces is copied into `Old versions` first, under the next free number. Without that copy
/// the version the player left disappeared: the folder went on holding only the version that had just been put back, and
/// the launcher's file was overwritten. The copy is written before the swap, so a second Restore finds it and brings it
/// back. The copy to put back is read first, so the launcher just saved cannot be mistaken for it.
fn restore_staged(target: &Path, old_versions: &Path) -> Result<PathBuf, String> {
    let kept = kept_launchers(old_versions);
    let backup = kept
        .last()
        .ok_or("there is no previous version to go back to")?;
    let staged = std::env::temp_dir().join(format!(
        "emblemweave-rollback-{}{}",
        std::process::id(),
        if cfg!(windows) { ".exe" } else { "" }
    ));
    std::fs::copy(backup, &staged).map_err(|e| format!("reading the previous version: {e}"))?;
    std::fs::create_dir_all(old_versions)
        .map_err(|e| format!("creating the Old versions folder: {e}"))?;
    let replaced = next_old_version_name(old_versions);
    std::fs::copy(target, old_versions.join(&replaced))
        .map_err(|e| format!("keeping the launcher Restore replaces: {e}"))?;
    Ok(staged)
}

/// The release's files that are not generated on this PC. The build folder, the engine's work folder, the Python
/// environment and the fetched third-party trees are outputs, not release files: a new zip never contains them, and an
/// update that replaced them would throw away the expensive parts of the install.
const KEEP_ENGINE: [&str; 8] = [
    "game-build/weavecore/build",
    "game-build/fefw/build",
    "work",
    "tools/.venv",
    "tools/bin",
    "tools/textures/third_party",
    "tools/shaders/third_party",
    "tools/shaders/build",
];

/// Copy one directory over another, skipping the generated paths in `keep`. Files are replaced, never deleted: a stale
/// file the new release no longer ships is harmless, while deleting the wrong folder would take a build with it.
fn overlay_tree(from: &Path, to: &Path, rel: &Path, keep: &[&str]) -> Result<usize, String> {
    if keep
        .iter()
        .any(|k| rel == Path::new(k) || rel.starts_with(k))
    {
        return Ok(0);
    }
    std::fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    let mut copied = 0;
    for entry in std::fs::read_dir(from)
        .map_err(|e| format!("reading {}: {e}", from.display()))?
        .flatten()
    {
        let src = entry.path();
        let name = entry.file_name();
        let dst = to.join(&name);
        if src.is_dir() {
            copied += overlay_tree(&src, &dst, &rel.join(&name), keep)?;
        } else {
            std::fs::copy(&src, &dst)
                .map_err(|e| format!("copying {} to {}: {e}", src.display(), dst.display()))?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// Write the release's launcher-side files into `install` and its engine sources into `engine`.
///
/// The release folder is the one `EmblemWeave.exe` sits in. `data` and `portable.txt` are deliberately not copied. The
/// engine is handled separately so it can live outside this install: `engine_root` is where this copy reads it, which is
/// the folder a reused build is in. Official releases must carry WeaveCore; a legacy-only archive is refused.
fn overlay_release(release: &Path, install: &Path, engine: &Path) -> Result<usize, String> {
    let from_engine = release.join("engine").join(weave_core::ENGINE_DIR);
    if !from_engine.is_dir() {
        return Err("the release has no engine/weavecore folder".to_string());
    }
    // A local install gets the new tree under engine/weavecore. A reused
    // external checkout is updated where it already lives.
    let target_engine = if engine.starts_with(install.join("engine")) || !engine.exists() {
        install.join("engine").join(weave_core::ENGINE_DIR)
    } else {
        engine.to_path_buf()
    };
    std::fs::create_dir_all(install).map_err(|e| format!("creating {}: {e}", install.display()))?;
    let mut copied = 0;
    for entry in std::fs::read_dir(release)
        .map_err(|e| format!("reading {}: {e}", release.display()))?
        .flatten()
    {
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        let src = entry.path();
        if matches!(
            lower.as_str(),
            "emblemweave.exe" | "portable.txt" | "data" | "engine"
        ) {
            continue;
        }
        // The launcher itself is staged and put in place by [`install_into`], on Linux by a rename after the kept copy
        // is taken. Copying it here would replace the running launcher before that copy was made.
        if !cfg!(windows) && lower == "emblemweave" && src.is_file() {
            continue;
        }
        let dst = install.join(&name);
        if src.is_dir() {
            copied += overlay_tree(&src, &dst, Path::new(""), &[])?;
        } else {
            std::fs::copy(&src, &dst)
                .map_err(|e| format!("copying {} to {}: {e}", src.display(), dst.display()))?;
            copied += 1;
        }
    }
    copied += overlay_tree(&from_engine, &target_engine, Path::new(""), &KEEP_ENGINE)?;
    // The release just rewrote the install and the checkout beside it, and may have brought engine sources this
    // copy had none of, so a folder resolved earlier in the session no longer describes what is on disk.
    crate::platform::forget_resolved_folders();
    Ok(copied)
}

/// The update script's output. It lives with the other launcher logs, so a failed swap can be diagnosed without asking the
/// player to find a hidden temporary file.
fn update_log() -> PathBuf {
    if let Some(dir) = crate::config::Config::dir().map(|d| d.join("logs")) {
        if std::fs::create_dir_all(&dir).is_ok() {
            return dir.join("update.log");
        }
    }
    // The script redirects into this path; a directory that was not created would turn a working move into a failure.
    std::env::temp_dir().join("emblemweave-update.log")
}

/// A plain `http` address on this machine: a release a test serves itself, or a mirror on the same PC. It is the only
/// plain `http` address the updater accepts.
fn loopback_http(url: &str) -> bool {
    url.strip_prefix("http://")
        .is_some_and(|rest| rest.starts_with("127.0.0.1:") || rest.starts_with("localhost:"))
}

fn curl_launch_error(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "curl is required for updates and downloads, but it was not found on PATH. Install curl with your package manager, then try again (running curl: no such file)".into()
    } else {
        format!("running curl: {e}")
    }
}

/// A note the swap script leaves when it cannot replace the launcher; the next start shows it instead of failing silently.
fn failure_marker() -> Option<PathBuf> {
    crate::config::Config::dir().map(|d| d.join("update-failed.txt"))
}

/// Read and clear the note a failed swap left behind.
pub fn take_failure() -> Option<String> {
    let path = failure_marker()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn swap_script(
    new_exe: &Path,
    target: &Path,
    log: &Path,
    failed: Option<&Path>,
) -> Result<(), String> {
    let script =
        std::env::temp_dir().join(format!("emblemweave-update-{}.cmd", std::process::id()));
    let marker = failed.map(|p| p.display().to_string()).unwrap_or_default();
    let text = format!(
        "@echo off\r\n\
         setlocal\r\n\
         set \"NEW={new}\"\r\n\
         set \"TARGET={target}\"\r\n\
         set \"LOG={log}\"\r\n\
         set \"FAIL={marker}\"\r\n\
         ping -n 3 127.0.0.1 >nul\r\n\
         set tries=0\r\n\
         :again\r\n\
         move /y \"%NEW%\" \"%TARGET%\" >> \"%LOG%\" 2>&1\r\n\
         if not errorlevel 1 goto installed\r\n\
         set /a tries+=1\r\n\
         if %tries% geq 30 goto failed\r\n\
         ping -n 2 127.0.0.1 >nul\r\n\
         goto again\r\n\
         :installed\r\n\
         if not \"%FAIL%\"==\"\" if exist \"%FAIL%\" del \"%FAIL%\" >nul 2>&1\r\n\
         start \"\" \"%TARGET%\"\r\n\
         goto done\r\n\
         :failed\r\n\
         if not \"%FAIL%\"==\"\" echo The update could not replace EmblemWeave.exe. The previous launcher was started. See \"%LOG%\". > \"%FAIL%\"\r\n\
         start \"\" \"%TARGET%\"\r\n\
         :done\r\n\
         del \"%~f0\"\r\n",
        new = new_exe.display(),
        target = target.display(),
        log = log.display(),
    );
    std::fs::write(&script, text).map_err(|e| format!("writing the update script: {e}"))?;
    hidden(Command::new("cmd").arg("/c").arg(&script))
        .spawn()
        .map_err(|e| format!("starting the update: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    /// The first kept copy's name on this system: `EmblemWeave.exe.old` on Windows, `EmblemWeave.old` on Linux.
    fn kept_first() -> String {
        format!("{}.old", backup_base())
    }

    #[test]
    fn a_mounted_appimage_is_recognized_only_inside_its_own_mount() {
        let base = std::env::temp_dir().join(format!("ew-appimage-mount-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mount = base.join("mount");
        let bin = mount.join("usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let mounted_exe = bin.join("emblemweave");
        std::fs::write(&mounted_exe, "launcher").unwrap();
        let normal = base.join("EmblemWeave");
        std::fs::write(&normal, "launcher").unwrap();
        let env = |pairs: Vec<(&'static str, String)>| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.clone())
            }
        };
        let by_appimage = env(vec![
            ("APPDIR", mount.display().to_string()),
            (
                "APPIMAGE",
                "/tmp/.mount_EmblemAbC/EmblemWeave.AppImage".into(),
            ),
        ]);
        assert!(appimage_mount_marked_for(&by_appimage, Some(&mounted_exe)));
        let by_marker = env(vec![
            ("APPDIR", mount.display().to_string()),
            (APPIMAGE_MOUNT_MARKER, "1".into()),
        ]);
        assert!(appimage_mount_marked_for(&by_marker, Some(&mounted_exe)));
        // An ordinary tarball launcher launched from a shell inside another AppImage inherits its
        // APPIMAGE and APPDIR. It is not mounted and must keep its updater and desktop entry.
        let stale_parent = env(vec![
            ("APPDIR", "/tmp/.mount_ExampleApp".into()),
            ("APPIMAGE", "/home/me/Downloads/Example.AppImage".into()),
            (APPIMAGE_MOUNT_MARKER, "1".into()),
        ]);
        assert!(!appimage_mount_marked_for(&stale_parent, Some(&normal)));
        let no_appdir = env(vec![("APPIMAGE", "/tmp/x.AppImage".into())]);
        assert!(!appimage_mount_marked_for(&no_appdir, Some(&mounted_exe)));
        let empty = env(vec![]);
        assert!(!appimage_mount_marked_for(&empty, Some(&mounted_exe)));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_desktop_entry_targets_the_appimage_file_or_apprun_not_a_temporary_mount() {
        let base = std::env::temp_dir().join(format!("ew-desktop-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let image = base.join("EmblemWeave.AppImage");
        std::fs::write(&image, "appimage").unwrap();
        let env = |pairs: Vec<(&'static str, String)>| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.clone())
            }
        };
        let mounted_exe = base.join("usr/bin/emblemweave");
        std::fs::create_dir_all(mounted_exe.parent().unwrap()).unwrap();
        std::fs::write(&mounted_exe, "").unwrap();
        let mounted = env(vec![
            ("APPDIR", base.display().to_string()),
            (APPIMAGE_MOUNT_MARKER, "1".into()),
            (APPIMAGE_PATH_ENV, image.display().to_string()),
        ]);
        assert_eq!(
            launcher_desktop_target_from(&mounted, Some(mounted_exe.clone())),
            Some(std::fs::canonicalize(&image).unwrap()),
            "a mounted AppImage points at the file, not the mount"
        );
        // A mounted start with no usable path must not write an entry pointing into the temporary mount.
        let mount_only = env(vec![
            ("APPDIR", base.display().to_string()),
            (APPIMAGE_MOUNT_MARKER, "1".into()),
        ]);
        assert_eq!(
            launcher_desktop_target_from(&mount_only, Some(mounted_exe.clone())),
            None,
            "a temporary mount path is never written to the desktop entry"
        );
        let stale = env(vec![
            ("APPDIR", base.display().to_string()),
            (APPIMAGE_MOUNT_MARKER, "1".into()),
            (
                APPIMAGE_PATH_ENV,
                base.join("gone.AppImage").display().to_string(),
            ),
        ]);
        assert_eq!(
            launcher_desktop_target_from(&stale, Some(mounted_exe)),
            None,
            "a removed AppImage file is not written to the desktop entry"
        );
        // An unpacked AppDir launches through AppRun so moved copies and AppRun's environment setup both work.
        let root = base.join("EmblemWeave.AppDir");
        let bin = root.join("usr").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let bin_exe = bin.join("emblemweave");
        std::fs::write(&bin_exe, "").unwrap();
        std::fs::write(root.join("AppRun"), "#!/bin/sh\n").unwrap();
        std::fs::write(root.join("recomplauncher.json"), "{}").unwrap();
        let empty = env(vec![]);
        assert_eq!(
            launcher_desktop_target_from(&empty, Some(bin_exe)),
            Some(std::fs::canonicalize(root.join("AppRun")).unwrap_or(root.join("AppRun")))
        );
        // An ordinary folder install still launches its executable, even when it inherited a stale
        // APPIMAGE/APPDIR from a parent AppImage shell.
        let normal = base.join("EmblemWeave");
        std::fs::write(&normal, "").unwrap();
        assert_eq!(
            launcher_desktop_target_from(&empty, Some(normal.clone())),
            Some(std::fs::canonicalize(&normal).unwrap())
        );
        let stale_parent = env(vec![
            ("APPDIR", "/tmp/.mount_ExampleApp".into()),
            ("APPIMAGE", "/home/me/Downloads/Example.AppImage".into()),
            (APPIMAGE_MOUNT_MARKER, "1".into()),
            (
                "EMBLEMWAVE_APPIMAGE_PATH",
                "/bogus/EmblemWeave.AppImage".into(),
            ),
        ]);
        assert_eq!(
            launcher_desktop_target_from(&stale_parent, Some(normal.clone())),
            Some(std::fs::canonicalize(&normal).unwrap()),
            "stale parent AppImage variables must not suppress an ordinary install's desktop entry"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_unpacked_appdir_launcher_layout_is_recognized() {
        let base = std::env::temp_dir().join(format!("ew-appdir-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("EmblemWeave");
        let bin = root.join("usr").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("emblemweave");
        std::fs::write(&exe, "").unwrap();
        assert!(
            !appdir_launcher_layout(&exe),
            "needs AppRun and recomplauncher.json"
        );
        std::fs::write(root.join("AppRun"), "#!/bin/sh\n").unwrap();
        assert!(!appdir_launcher_layout(&exe));
        std::fs::write(root.join("recomplauncher.json"), "{}").unwrap();
        assert!(appdir_launcher_layout(&exe));
        // The tarball layout beside the same root is an ordinary install, not an AppDir.
        let tarball_exe = root.join("EmblemWeave");
        std::fs::write(&tarball_exe, "").unwrap();
        assert!(!appdir_launcher_layout(&tarball_exe));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_recomplauncher_one_leaves_updates_to_recomplauncher() {
        let with = |value: Option<&str>| {
            let value = value.map(str::to_string);
            managed_by_recomplauncher_from(&move |k| {
                if k == "RECOMPLAUNCHER" {
                    value.clone()
                } else {
                    None
                }
            })
        };
        assert!(with(Some("1")));
        assert!(!with(None));
        assert!(!with(Some("")));
        assert!(!with(Some("0")));
    }

    /// The guard `install` and `restore_previous` run first: a RecompLauncher copy refuses both and points at
    /// RecompLauncher; every other copy passes the guard and reaches its normal update path.
    #[test]
    fn install_and_rollback_refuse_a_recomplauncher_copy() {
        let with = |value: Option<&str>| {
            let value = value.map(str::to_string);
            refuse_when_managed(&move |k| (k == "RECOMPLAUNCHER").then(|| value.clone()).flatten())
        };
        assert_eq!(with(Some("1")), Err(RECOMPLAUNCHER_UPDATES.to_string()));
        assert_eq!(with(None), Ok(()));
        assert_eq!(with(Some("0")), Ok(()));
    }

    /// Trimmed from `https://api.github.com/repos/XiONDiGiTaL/EmblemWeave/releases/latest` on 2026-12-14, with the
    /// asset list, the digests and the notes' hash line kept as GitHub returned them.
    const V0_1_46: &str = r#"{
        "tag_name": "v0.1.46",
        "html_url": "https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.1.46",
        "body": "`sha256` of the zip: `986105cd99818c88f142ee7f74fd5fdce1d691dfa60009a5f85ecdfb3ede4568`",
        "assets": [
            {"name": "EmblemWeave-v0.1.46-linux-x64-launcher.tar.gz", "size": 60785642,
             "browser_download_url": "https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.46/EmblemWeave-v0.1.46-linux-x64-launcher.tar.gz",
             "digest": "sha256:7d4b3b6504d7ee24c4fa7822a3d697369bb1e7e65a551de606e4861c816b686e"},
            {"name": "EmblemWeave-v0.1.46-shader-translator-linux-x64.tar.gz", "size": 34134776,
             "browser_download_url": "https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.46/EmblemWeave-v0.1.46-shader-translator-linux-x64.tar.gz",
             "digest": "sha256:63ff3a534507b06cbd2bfaf36c9fdef314540840d14e5859863ee2da259b15ff"},
            {"name": "EmblemWeave-v0.1.46-windows-x64.zip", "size": 100426016,
             "browser_download_url": "https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.46/EmblemWeave-v0.1.46-windows-x64.zip",
             "digest": "sha256:986105cd99818c88f142ee7f74fd5fdce1d691dfa60009a5f85ecdfb3ede4568"},
            {"name": "release-manifest.json", "size": 417495,
             "browser_download_url": "https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.46/release-manifest.json",
             "digest": "sha256:4299ae243833294e2c31e667145a349a84d2b8d7409536eeb00e633099430ead"},
            {"name": "SHA256SUMS", "size": 423,
             "browser_download_url": "https://github.com/XiONDiGiTaL/EmblemWeave/releases/download/v0.1.46/SHA256SUMS",
             "digest": "sha256:6de95dc75f919a210f1773bde767c825ac37aeb42bee36ff586fce33a90920ea"}
        ]
    }"#;

    #[test]
    fn the_published_0_1_46_metadata_is_read_the_way_the_updater_expects() {
        let rel = release_from_json(V0_1_46.as_bytes()).unwrap();
        assert_eq!(rel.tag, "v0.1.46");
        assert_eq!(rel.version, Some((0, 1, 46)));
        // A 0.1.47 tag is newer than the running 0.1.46, so the release is offered.
        assert!(is_newer("v0.1.47", rel.version.unwrap()));
        assert!(!is_newer("v0.1.46", rel.version.unwrap()));
        // The installable asset is the Windows zip, with GitHub's own digest for it.
        let asset = rel.asset.expect("the Windows zip");
        assert_eq!(asset.name, "EmblemWeave-v0.1.46-windows-x64.zip");
        assert_eq!(asset.size, Some(100426016));
        assert_eq!(
            asset.sha256.as_deref(),
            Some("986105cd99818c88f142ee7f74fd5fdce1d691dfa60009a5f85ecdfb3ede4568")
        );
        assert!(rel.manifest.is_some(), "release-manifest.json is found");
    }

    #[test]
    fn the_notes_hash_is_used_when_github_records_no_digest() {
        let without = V0_1_46.replace(
            ",\n             \"digest\": \"sha256:986105cd99818c88f142ee7f74fd5fdce1d691dfa60009a5f85ecdfb3ede4568\"",
            "",
        );
        // The hash now appears once only: in the notes, not in the asset.
        assert_eq!(
            without.matches("986105cd").count(),
            1,
            "the digest was removed"
        );
        let rel = release_from_json(without.as_bytes()).unwrap();
        assert_eq!(
            rel.asset.unwrap().sha256.as_deref(),
            Some("986105cd99818c88f142ee7f74fd5fdce1d691dfa60009a5f85ecdfb3ede4568")
        );
    }

    /// The full Linux archive is found beside the Windows zip, and the launcher-only archive is not taken for it.
    #[test]
    fn a_linux_release_is_installed_from_its_linux_archive() {
        let body = br#"{
            "tag_name": "v0.9.0",
            "assets": [
                {"name": "EmblemWeave-v0.9.0-windows-x64.zip", "browser_download_url": "https://example.com/app.zip"},
                {"name": "EmblemWeave-v0.9.0-linux-x64-launcher.tar.gz", "browser_download_url": "https://example.com/launcher.tar.gz",
                 "digest": "sha256:4444444444444444444444444444444444444444444444444444444444444444"},
                {"name": "EmblemWeave-v0.9.0-linux-x64.tar.gz", "browser_download_url": "https://example.com/app.tar.gz",
                 "digest": "sha256:5555555555555555555555555555555555555555555555555555555555555555"}
            ]
        }"#;
        let r = release_from_json(body).unwrap();
        assert_eq!(
            r.asset.as_ref().unwrap().name,
            "EmblemWeave-v0.9.0-windows-x64.zip"
        );
        // The whole install wins over the launcher-only archive.
        assert_eq!(
            r.linux.as_ref().unwrap().name,
            "EmblemWeave-v0.9.0-linux-x64.tar.gz"
        );
        if cfg!(windows) {
            assert!(r.asset_for_platform().unwrap().name.ends_with(ASSET_SUFFIX));
        } else {
            assert!(r
                .asset_for_platform()
                .unwrap()
                .name
                .ends_with(LINUX_ASSET_SUFFIX));
        }
    }

    /// More than one kept copy: the newest is the one with the highest number, and the order must not come from the
    /// text, which puts `.old.10` before `.old.2`. Restore takes the last one.
    #[test]
    fn the_newest_kept_copy_comes_last() {
        let dir = std::env::temp_dir().join(format!("ew-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let base = backup_base();
        let oldest = format!("{base}.old");
        let middle = format!("{base}.old.2");
        let newest = format!("{base}.old.10");
        for name in [&oldest, &middle, &newest] {
            write(&dir.join(name), name);
        }
        write(&dir.join("notes.txt"), "not a kept launcher");

        let kept: Vec<String> = kept_launchers(&dir)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(kept, vec![oldest.clone(), middle.clone(), newest.clone()]);
        assert!(kept.last().unwrap().ends_with(".old.10"));
        assert_eq!(
            next_old_version_name(&dir),
            format!("{base}.old.11"),
            "the next copy continues past the highest number"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Restore keeps the launcher it replaces, so the version it takes out of the install is not lost. A second Restore
    /// then brings that launcher back, and both versions stay in the folder.
    #[test]
    fn a_second_restore_comes_back_to_the_launcher_the_first_one_replaced() {
        let root = std::env::temp_dir().join(format!("ew-restore-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("install");
        let exe = install.join("EmblemWeave");
        let kept = install.join("Old versions");
        write(&exe, "newer launcher");
        write(&kept.join(kept_first()), "older launcher");

        // The swap the launcher makes after the copy: put the staged file where the launcher runs from.
        let swap = |staged: PathBuf| {
            std::fs::rename(&staged, &exe).unwrap();
        };

        swap(restore_staged(&exe, &kept).unwrap());
        assert_eq!(read(&exe), "older launcher");
        // The launcher Restore replaced is kept under the next number.
        let replaced = format!("{}.old.1", backup_base());
        assert_eq!(read(&kept.join(&replaced)), "newer launcher");

        swap(restore_staged(&exe, &kept).unwrap());
        assert_eq!(
            read(&exe),
            "newer launcher",
            "the second Restore goes back to the launcher the first one replaced"
        );
        let texts: Vec<String> = kept_launchers(&kept).iter().map(|p| read(p)).collect();
        assert!(texts.contains(&"older launcher".to_string()), "{texts:?}");
        assert!(texts.contains(&"newer launcher".to_string()), "{texts:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// The launcher names the commit it was built from, and an update refuses one that does not.
    #[test]
    fn the_launcher_stamp_is_the_commit_the_archive_was_built_from() {
        let dir = std::env::temp_dir().join(format!("ew-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("EmblemWeave");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        std::fs::write(&exe, format!("junk\0ew-build-commit:{sha}\0more")).unwrap();
        assert_eq!(launcher_stamp(&exe).unwrap(), sha);
        assert!(check_launcher_stamp(&exe, Some(sha)).is_ok());
        assert!(
            check_launcher_stamp(&exe, Some("ffffffffffffffffffffffffffffffffffffffff")).is_err(),
            "a launcher built from another commit is refused"
        );
        std::fs::write(&exe, "a launcher built by hand").unwrap();
        let err = launcher_stamp(&exe).unwrap_err();
        assert!(err.contains("carries no ew-build-commit"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Release requests must use HTTPS, except a loopback HTTP address that a
    /// test or local mirror serves. A local file URL is never fetched.
    #[test]
    fn fetch_bytes_refuses_unsafe_urls() {
        for url in [
            "http://example.com/release.json",
            "file:///etc/passwd",
            "ftp://example.com/release.json",
        ] {
            let err = fetch_bytes(url, "application/json").unwrap_err();
            assert!(err.contains("HTTPS"), "{url}: {err}");
        }
        assert!(loopback_http("http://127.0.0.1:8080/release.json"));
        assert!(loopback_http("http://localhost:8080/release.json"));
        assert!(!loopback_http("http://127.0.0.1.evil.example/release.json"));
    }

    /// Serve files from this machine, one per request, in order, so no network and no publication is involved.
    #[cfg(unix)]
    fn serve_files(files: Vec<Vec<u8>>) -> u16 {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for file in files {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                loop {
                    match listener.accept() {
                        Ok((mut sock, _)) => {
                            sock.set_nonblocking(false).unwrap();
                            let mut buf = [0u8; 4096];
                            let _ = sock.read(&mut buf);
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                file.len()
                            );
                            let _ = sock.write_all(head.as_bytes());
                            let _ = sock.write_all(&file);
                            let _ = sock.flush();
                            break;
                        }
                        Err(_) if std::time::Instant::now() < deadline => {
                            std::thread::sleep(std::time::Duration::from_millis(20))
                        }
                        Err(_) => return,
                    }
                }
            }
        });
        port
    }

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    /// The whole Linux path against a release this machine serves itself: read the release JSON, pick the Linux
    /// archive, verify its SHA-256, unpack it, read the stamp, replace the install and start the new launcher.
    #[cfg(unix)]
    #[test]
    fn a_linux_update_runs_end_to_end_from_a_local_release() {
        let root = std::env::temp_dir().join(format!("ew-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let served_dir = root.join("served");
        let unpack_root = root.join("release");
        std::fs::create_dir_all(&served_dir).unwrap();
        std::fs::create_dir_all(&unpack_root).unwrap();

        // The release folder, in the layout the Linux packager writes.
        let prefix = "EmblemWeave-v0.9.9";
        let release_dir = unpack_root.join(prefix);
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let new_launcher = release_dir.join("EmblemWeave");
        write(
            &new_launcher,
            &format!(
                "#!/bin/sh\necho started > \"$(dirname \"$0\")/started.txt\"\n# ew-build-commit:{commit}\n"
            ),
        );
        make_executable(&new_launcher);
        write(&release_dir.join("docs/PACKAGE.md"), "release manifest");
        write(
            &release_dir.join("engine/weavecore/README.md"),
            "new engine readme",
        );
        write(
            &release_dir.join("engine/weavecore/recomp/CMakeLists.txt"),
            "marker\n",
        );
        write(
            &release_dir.join("engine/weavecore/runtime/CMakeLists.txt"),
            "marker\n",
        );
        write(
            &release_dir.join("engine/weavecore/game-build/weavecore/CMakeLists.txt"),
            "marker\n",
        );
        write(
            &release_dir.join("engine/fefw-recomp/README-LEGACY.txt"),
            "transition notice",
        );
        write(&release_dir.join("data/save/Other"), "release save");

        // The archive, as the packager writes it, and the hash the release publishes for it.
        let archive = served_dir.join(format!("{prefix}-linux-x64.tar.gz"));
        let status = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&unpack_root)
            .arg(prefix)
            .status()
            .expect("tar runs");
        assert!(status.success(), "the test archive is made");
        let bytes = std::fs::read(&archive).unwrap();
        let sha = sha256_file(&archive).unwrap();
        let name = format!("{prefix}-linux-x64.tar.gz");
        // The manifest the packager writes beside the archive, naming it, its hash and the commit.
        let manifest = serde_json::json!({
            "kind": "emblemweave-release-manifest",
            "schema": 2,
            "version": "0.9.9",
            "source": {"commit": commit},
            "build": {"launcher": {"commit": commit}},
            "archive": {"name": name, "sha256": sha, "size": bytes.len()},
        })
        .to_string();
        let port = serve_files(vec![bytes.clone(), manifest.clone().into_bytes()]);

        // The release answer GitHub would give, with a Windows zip beside the Linux archive.
        let json = format!(
            r#"{{
                "tag_name": "v0.9.9",
                "html_url": "https://example.invalid/v0.9.9",
                "body": "test release",
                "assets": [
                    {{"name": "{prefix}-windows-x64.zip", "browser_download_url": "https://example.invalid/app.zip"}},
                    {{"name": "{name}", "size": {}, "digest": "sha256:{sha}",
                      "browser_download_url": "http://127.0.0.1:{port}/{name}"}},
                    {{"name": "release-manifest-linux.json",
                      "browser_download_url": "http://127.0.0.1:{port}/release-manifest-linux.json"}}
                ]
            }}"#,
            bytes.len()
        );
        let release = release_from_json(json.as_bytes()).unwrap();
        assert_eq!(
            release.asset_for_platform().unwrap().name,
            format!("{prefix}-linux-x64.tar.gz"),
            "the Linux archive is picked, not the zip"
        );
        assert!(
            is_newer(&release.tag, version_now()),
            "v0.9.9 is newer than this build"
        );
        assert_eq!(
            release.manifest.as_ref().unwrap().name,
            "release-manifest-linux.json",
            "the Linux manifest is the one read here, not the Windows one"
        );

        // Pick, verify, unpack, stamp-check.
        let cache = root.join("cache");
        let exe = download(&release, &cache).expect("the local release is downloaded and checked");
        assert!(
            exe.ends_with(format!("{prefix}/EmblemWeave")),
            "the unpacked launcher is {} and not a script in a sub-folder",
            exe.display()
        );

        // The install it replaces: a launcher, a save and a compiled game that must all survive.
        let install = root.join("install");
        write(&install.join("EmblemWeave"), "old launcher");
        make_executable(&install.join("EmblemWeave"));
        write(&install.join("README.md"), "old readme");
        write(&install.join("data/save/Keep"), "my save");
        let legacy_engine = install.join("engine/fefw-recomp");
        write(&legacy_engine.join("README.md"), "legacy engine readme");
        write(
            &legacy_engine.join("game-build/fefw/build/release/fefw"),
            "my build",
        );
        let play = root.join("data/play");
        write(
            &play.join("emblemweave.ini"),
            "[engine]\nbuilt_by = 0.9.8\npacked_nup = 1\n[fs]\nromfs = game.nup\n",
        );

        install_to(
            &install.join("EmblemWeave"),
            &exe,
            None,
            true,
            "v0.9.9",
            None,
            Some(&play),
        )
        .expect("the update installs");

        assert_ne!(
            read(&install.join("EmblemWeave")),
            "old launcher",
            "the launcher was replaced"
        );
        assert_eq!(read(&install.join("docs/PACKAGE.md")), "release manifest");
        assert_eq!(read(&install.join("data/save/Keep")), "my save");
        assert_eq!(
            read(&install.join("Old versions").join(kept_first())),
            "old launcher",
            "the previous launcher is kept under this system's name"
        );
        let new_engine = install.join("engine/weavecore");
        assert_eq!(
            read(&new_engine.join("README.md")),
            "new engine readme",
            "the new engine tree is installed"
        );
        assert_eq!(
            read(&legacy_engine.join("README.md")),
            "legacy engine readme",
            "the updater leaves the old tree for the verified startup migration"
        );
        assert!(
            !legacy_engine.join("README-LEGACY.txt").exists(),
            "the new updater does not copy the legacy transition marker"
        );
        let legacy_build = legacy_engine.join("game-build/fefw/build/release/fefw");
        assert_eq!(
            read(&legacy_build),
            "my build",
            "the old build is removed by startup migration, not by the overlay"
        );
        let expected_weave_build = new_engine.join(if cfg!(windows) {
            "game-build/weavecore/build/release/weavecore.exe"
        } else {
            "game-build/weavecore/build/release/weavecore"
        });
        assert_eq!(
            crate::engine::game_exe(&new_engine),
            expected_weave_build,
            "the new tree never falls back to the retired legacy build"
        );
        assert_ne!(crate::engine::game_exe(&new_engine), legacy_build);
        // No legacy build is carried forward; Play builds WeaveCore from the kept source tree.
        let next_play = root.join("data/play-next");
        write(
            &next_play.join("emblemweave.ini"),
            "[engine]\nbuilt_by = 0.9.8\npacked_nup = 1\n[fs]\nromfs = game.nup\n",
        );
        crate::engine::mark_build_carried_in(&new_engine, &next_play, "0.9.9");
        let next_ini = read(&next_play.join("emblemweave.ini"));
        assert!(!next_ini.contains("carried_by"), "{next_ini}");
        let ini = read(&play.join("emblemweave.ini"));
        assert!(!ini.contains("carried_by"), "{ini}");
        assert!(ini.contains("built_by = 0.9.8"), "{ini}");
        // The new launcher started and wrote its marker beside itself.
        let started = install.join("started.txt");
        for _ in 0..100 {
            if started.is_file() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            read(&started).trim(),
            "started",
            "the new launcher was started"
        );

        // A manifest that names another commit stops the update, even though the launcher's own stamp is well formed.
        let wrong = serde_json::json!({
            "archive": {"name": name, "sha256": sha, "size": bytes.len()},
            "build": {"launcher": {"commit": "ffffffffffffffffffffffffffffffffffffffff"}},
        })
        .to_string();
        let port = serve_files(vec![bytes.clone(), wrong.into_bytes()]);
        let json = format!(
            r#"{{
                "tag_name": "v0.9.9",
                "assets": [
                    {{"name": "{name}", "size": {}, "digest": "sha256:{sha}",
                      "browser_download_url": "http://127.0.0.1:{port}/{name}"}},
                    {{"name": "release-manifest-linux.json",
                      "browser_download_url": "http://127.0.0.1:{port}/release-manifest-linux.json"}}
                ]
            }}"#,
            bytes.len()
        );
        let wrong_release = release_from_json(json.as_bytes()).unwrap();
        let err = download(&wrong_release, &root.join("cache-wrong")).unwrap_err();
        assert!(err.contains("but the release names"), "{err}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Build an archive with the real `tools/package_linux.py`, serve it as a release, and install it over an
    /// install that still has the legacy `engine/fefw-recomp` build. The archive carries WeaveCore only; startup
    /// migration cleans the old tree and the retired build is never a fallback. A packager change to the engine
    /// folder, transition marker, archive name or manifest would fail this test.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_packaged_linux_archive_installs_weavecore_without_legacy_fallback() {
        fn write_bytes(path: &Path, bytes: &[u8]) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        // Minimal little-endian x86-64 ELF with DT_NEEDED libdav1d.so.7, as the native packager requires.
        fn fake_native_engine() -> Vec<u8> {
            fn push_u64(out: &mut Vec<u8>, value: u64) {
                out.extend_from_slice(&value.to_le_bytes());
            }
            let mut strings = vec![0u8];
            let needed_offset = strings.len() as u64;
            strings.extend_from_slice(b"libdav1d.so.7");
            strings.push(0);
            let ehsize = 64u64;
            let phentsize = 56u64;
            let phnum = 2u64;
            let dyn_off = ehsize + phentsize * phnum;
            let strtab_vaddr = dyn_off + 16 * 4;
            let mut dyn_section = Vec::new();
            push_u64(&mut dyn_section, 1); // DT_NEEDED
            push_u64(&mut dyn_section, needed_offset);
            push_u64(&mut dyn_section, 5); // DT_STRTAB
            push_u64(&mut dyn_section, strtab_vaddr);
            push_u64(&mut dyn_section, 10); // DT_STRSZ
            push_u64(&mut dyn_section, strings.len() as u64);
            push_u64(&mut dyn_section, 0); // DT_NULL
            push_u64(&mut dyn_section, 0);
            let total = strtab_vaddr + strings.len() as u64;
            let mut header = vec![0u8; 64];
            header[..4].copy_from_slice(b"\x7fELF");
            header[4] = 2; // ELFCLASS64
            header[5] = 1; // little-endian
            header[6] = 1;
            header[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
            header[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86-64
            header[20..24].copy_from_slice(&1u32.to_le_bytes());
            header[0x20..0x28].copy_from_slice(&ehsize.to_le_bytes());
            header[0x34..0x36].copy_from_slice(&(ehsize as u16).to_le_bytes());
            header[0x36..0x38].copy_from_slice(&(phentsize as u16).to_le_bytes());
            header[0x38..0x3a].copy_from_slice(&(phnum as u16).to_le_bytes());
            let mut load = vec![0u8; 56];
            load[0..4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
            load[32..40].copy_from_slice(&total.to_le_bytes());
            load[40..48].copy_from_slice(&total.to_le_bytes());
            load[48..56].copy_from_slice(&0x1000u64.to_le_bytes());
            let mut dynamic = vec![0u8; 56];
            dynamic[0..4].copy_from_slice(&2u32.to_le_bytes()); // PT_DYNAMIC
            dynamic[8..16].copy_from_slice(&dyn_off.to_le_bytes());
            dynamic[16..24].copy_from_slice(&dyn_off.to_le_bytes());
            dynamic[32..40].copy_from_slice(&(dyn_section.len() as u64).to_le_bytes());
            dynamic[40..48].copy_from_slice(&(dyn_section.len() as u64).to_le_bytes());
            dynamic[48..56].copy_from_slice(&8u64.to_le_bytes());
            [header, load, dynamic, dyn_section, strings].concat()
        }

        let root = std::env::temp_dir().join(format!("ew-package-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        // A clean tiny git tree, so the launcher stamp check has a commit of its own.
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        let git = |args: &[&str]| -> String {
            let out = Command::new("git")
                .args(args)
                .current_dir(&source)
                .output()
                .expect("git runs");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        write_bytes(&source.join("apps/emblemweave/src/lib.rs"), b"one");
        git(&["add", "-A"]);
        git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "one"]);
        let stamp = git(&["rev-parse", "HEAD"]);
        assert_eq!(stamp.len(), 40, "git returned a commit: {stamp}");

        // The launcher the packager puts in the archive; it is never started here.
        let launcher = root.join("launcher/EmblemWeave");
        let mut launcher_bytes = vec![0u8; 64];
        launcher_bytes[..4].copy_from_slice(b"\x7fELF");
        launcher_bytes.extend_from_slice(format!("ew-build-commit:{stamp}").as_bytes());
        write_bytes(&launcher, &launcher_bytes);

        // The engine checkout the packager turns into the archive's WeaveCore tree.
        let engine = root.join("engine-src");
        write_bytes(
            &engine.join("game-build/weavecore/build/release/weavecore"),
            &fake_native_engine(),
        );
        write_bytes(
            &engine.join("tools/shaders/prebuilt/linux-x64/spirv_harness"),
            b"fake shader translator",
        );
        write_bytes(
            &engine.join("tools/shaders/scripts/setup_ryujinx.sh"),
            b"#!/bin/sh\n",
        );
        write_bytes(
            &engine.join("recomp/games/fortunesweave/main.sites"),
            b"site 0x1000 0x0\n",
        );
        write_bytes(&engine.join("runtime/README.md"), b"runtime marker\n");
        write_bytes(&engine.join("recomp/CMakeLists.txt"), b"recomp marker\n");
        write_bytes(
            &engine.join("game-build/weavecore/CMakeLists.txt"),
            b"game-build marker\n",
        );

        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("the repository root");
        let out = root.join("out");
        let packaged = Command::new("python3")
            .arg(workspace.join("tools/package_linux.py"))
            .args(["--version", "9.9.9", "--native"])
            .arg("--launcher")
            .arg(&launcher)
            .arg("--engine")
            .arg(&engine)
            .arg("--out-dir")
            .arg(&out)
            .arg("--source-tree")
            .arg(&source)
            .current_dir(&workspace)
            .output()
            .expect("python3 runs tools/package_linux.py");
        assert!(
            packaged.status.success(),
            "package_linux.py failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&packaged.stdout),
            String::from_utf8_lossy(&packaged.stderr)
        );

        let archive = out.join("EmblemWeave-v9.9.9-linux-x64.tar.gz");
        let manifest_path = out.join("release-manifest-linux.json");
        assert!(
            archive.is_file(),
            "the packager wrote {}",
            archive.display()
        );
        assert!(
            manifest_path.is_file(),
            "the packager wrote {}",
            manifest_path.display()
        );
        let bytes = std::fs::read(&archive).unwrap();
        let manifest_bytes = std::fs::read(&manifest_path).unwrap();
        let sha = sha256_file(&archive).unwrap();
        let name = "EmblemWeave-v9.9.9-linux-x64.tar.gz";
        // The packager's manifest must name this archive, hash, size and the launcher commit.
        let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).unwrap();
        assert_eq!(manifest["archive"]["name"].as_str(), Some(name));
        assert_eq!(manifest["archive"]["sha256"].as_str(), Some(sha.as_str()));
        assert_eq!(
            manifest["archive"]["size"].as_u64(),
            Some(bytes.len() as u64)
        );
        assert_eq!(
            manifest["build"]["launcher"]["commit"].as_str(),
            Some(stamp.as_str())
        );
        assert_eq!(manifest["source"]["commit"].as_str(), Some(stamp.as_str()));
        let port = serve_files(vec![bytes.clone(), manifest_bytes]);
        // The release itself publishes no independent hash or size: download must consume the
        // manifest the packager wrote for the archive to pass verification.
        let json = format!(
            r#"{{
                "tag_name": "v9.9.9",
                "html_url": "https://example.invalid/v9.9.9",
                "body": "packaged test release",
                "assets": [
                    {{"name": "{name}",
                      "browser_download_url": "http://127.0.0.1:{port}/{name}"}},
                    {{"name": "release-manifest-linux.json",
                      "browser_download_url": "http://127.0.0.1:{port}/release-manifest-linux.json"}}
                ]
            }}"#
        );
        let release = release_from_json(json.as_bytes()).unwrap();
        let cache = root.join("cache");
        let exe = download(&release, &cache)
            .expect("the archive package_linux.py produced passes the updater checks");
        assert!(
            exe.ends_with("EmblemWeave-v9.9.9-linux-x64/EmblemWeave"),
            "the packaged launcher is found in its release folder: {}",
            exe.display()
        );

        // The install has only the legacy tree, as an install from before the WeaveCore migration does.
        let install = root.join("install");
        let legacy_engine = install.join("engine/fefw-recomp");
        let legacy_build = legacy_engine.join("game-build/fefw/build/release/fefw");
        write_bytes(&install.join("EmblemWeave"), b"old launcher");
        write_bytes(&install.join("README.md"), b"old readme");
        write_bytes(&legacy_engine.join("README.md"), b"legacy engine readme");
        write_bytes(&legacy_build, b"my build");
        let play = root.join("data/play");
        write_bytes(
            &play.join("emblemweave.ini"),
            b"[engine]\nbuilt_by = 0.9.8\npacked_nup = 1\n[fs]\nromfs = game.nup\n",
        );
        let old_versions = root.join("Old versions");
        let staged = install_into(
            &exe,
            &install.join("EmblemWeave"),
            &old_versions,
            Some(&play),
            None,
            true,
            "v9.9.9",
        )
        .expect("the packaged archive installs over the legacy tree");

        assert_eq!(
            std::fs::read(&staged).unwrap(),
            launcher_bytes,
            "the packaged launcher is staged for the swap"
        );
        assert_eq!(read(&old_versions.join(kept_first())), "old launcher");
        assert!(
            install.join("README-LINUX.txt").is_file(),
            "the packaged root files are installed"
        );
        let new_engine = install.join("engine/weavecore");
        assert_eq!(
            read(&new_engine.join("runtime/README.md")),
            "runtime marker\n",
            "the packaged WeaveCore runtime tree is installed"
        );
        assert_eq!(
            read(&new_engine.join("recomp/CMakeLists.txt")),
            "recomp marker\n",
            "the packaged WeaveCore recomp tree is installed"
        );
        assert_eq!(
            read(&new_engine.join("game-build/weavecore/CMakeLists.txt")),
            "game-build marker\n",
            "the packaged WeaveCore game-build tree is installed"
        );
        assert_eq!(
            read(&new_engine.join("recomp/games/fortunesweave/main.sites")),
            "site 0x1000 0x0\n",
            "the packaged hook-site list is installed"
        );
        assert_eq!(
            read(&new_engine.join("tools/shaders/prebuilt/linux-x64/spirv_harness")),
            "fake shader translator",
            "the packaged shader translator is installed"
        );
        assert_eq!(
            read(&new_engine.join("tools/shaders/scripts/setup_ryujinx.sh")),
            "#!/bin/sh\n",
            "the packaged shader setup script is installed"
        );
        assert!(
            !new_engine.join("game-build/weavecore/build").exists(),
            "the archive does not carry the packager's build folder"
        );
        assert_eq!(
            read(&legacy_engine.join("README.md")),
            "legacy engine readme",
            "startup migration, not the updater overlay, owns legacy cleanup"
        );
        assert!(
            !legacy_engine.join("README-LEGACY.txt").exists(),
            "the updater writes only WeaveCore"
        );
        assert_eq!(
            read(&legacy_build),
            "my build",
            "the old build is left for the verified startup migration"
        );
        let expected_weave_build = new_engine.join("game-build/weavecore/build/release/weavecore");
        assert_eq!(
            crate::engine::game_exe(&new_engine),
            expected_weave_build,
            "the new tree never falls back to the retired legacy build"
        );
        let ini = read(&play.join("emblemweave.ini"));
        assert!(!ini.contains("carried_by"), "{ini}");
        assert!(ini.contains("built_by = 0.9.8"), "{ini}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// A real release archive, when one is given: it is served from this machine and goes through every check the
    /// updater makes before it installs anything: pick, size, SHA-256, `tar -xzf`, and the launcher's stamp. Nothing is
    /// installed, so the real launcher is not started. Ignored by default because a release archive is 170 MB and not in
    /// the repository: `EW_E2E_ARCHIVE=<path> EW_E2E_COMMIT=<40 hex> cargo test … -- --ignored`.
    #[cfg(unix)]
    #[test]
    #[ignore]
    fn a_real_archive_passes_the_linux_update_checks() {
        let archive = std::env::var("EW_E2E_ARCHIVE").expect("EW_E2E_ARCHIVE=<archive path>");
        let commit = std::env::var("EW_E2E_COMMIT").expect("EW_E2E_COMMIT=<40 hex>");
        let archive = PathBuf::from(archive);
        let name = archive
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .expect("the archive has a name");
        assert!(
            name.ends_with(LINUX_ASSET_SUFFIX),
            "the updater picks only {LINUX_ASSET_SUFFIX} archives, and this is {name}"
        );
        let bytes = std::fs::read(&archive).unwrap();
        let sha = sha256_file(&archive).unwrap();
        let port = serve_files(vec![bytes.clone()]);
        let json = format!(
            r#"{{
                "tag_name": "v9.9.9",
                "assets": [
                    {{"name": "{name}", "size": {}, "digest": "sha256:{sha}",
                      "browser_download_url": "http://127.0.0.1:{port}/{name}"}}
                ]
            }}"#,
            bytes.len()
        );
        let release = release_from_json(json.as_bytes()).unwrap();
        let root = std::env::temp_dir().join(format!("ew-e2e-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = download(&release, &root)
            .unwrap_or_else(|e| panic!("the real archive did not pass the checks: {e}"));
        assert_eq!(
            launcher_stamp(&exe).unwrap(),
            commit,
            "the archive's launcher is built from the expected commit"
        );
        assert!(exe.file_name().is_some_and(|n| n == "EmblemWeave"));
        println!("archive {}, launcher stamp {commit}", sha);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_update_replaces_the_release_and_keeps_the_build_and_data() {
        let root = std::env::temp_dir().join(format!("ew-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("EmblemWeave-v0.9.0");
        let install = root.join("EmblemWeave-v0.1.39");
        let engine = install.join("engine/weavecore");

        write(&release.join("EmblemWeave.exe"), "new launcher");
        write(&release.join("portable.txt"), "release marker");
        write(&release.join("data/save/Other"), "release save");
        write(&release.join("README.md"), "new readme");
        write(&release.join("docs/USAGE.md"), "new docs");
        write(
            &release.join("engine/weavecore/README.md"),
            "new engine readme",
        );
        write(
            &release.join("engine/weavecore/recomp/new.txt"),
            "new engine source",
        );
        // Generated folders must never be taken from the release, even if a malformed zip carries them.
        write(
            &release.join("engine/weavecore/game-build/weavecore/build/release/weavecore.exe"),
            "release build",
        );
        write(
            &release.join("engine/weavecore/tools/.venv/pyvenv.cfg"),
            "release venv",
        );
        write(&release.join("engine/weavecore/work/cache"), "release work");
        write(
            &release.join("engine/weavecore/tools/textures/third_party/lib.txt"),
            "release fetched",
        );

        write(&install.join("EmblemWeave.exe"), "old launcher");
        write(&install.join("data/save/Auto"), "save");
        write(
            &install.join("engine/weavecore/game-build/weavecore/build/release/weavecore.exe"),
            "built game",
        );
        write(
            &install.join("engine/weavecore/tools/.venv/pyvenv.cfg"),
            "keep venv",
        );
        write(
            &install.join("engine/weavecore/tools/textures/third_party/lib.txt"),
            "keep fetched",
        );

        overlay_release(&release, &install, &engine).unwrap();

        // The release's launcher-side files are written over the install.
        assert_eq!(read(&install.join("README.md")), "new readme");
        assert_eq!(read(&install.join("docs/USAGE.md")), "new docs");
        assert_eq!(
            read(&install.join("engine/weavecore/README.md")),
            "new engine readme"
        );
        assert_eq!(
            read(&install.join("engine/weavecore/recomp/new.txt")),
            "new engine source"
        );

        // The executable is swapped by the script after the process exits, not by the overlay; the storage marker is
        // never added by an update.
        assert_eq!(read(&install.join("EmblemWeave.exe")), "old launcher");
        assert!(!install.join("portable.txt").exists());

        // Everything generated on this PC survives.
        assert_eq!(read(&install.join("data/save/Auto")), "save");
        assert!(!install.join("data/save/Other").exists());
        assert_eq!(
            read(
                &install.join("engine/weavecore/game-build/weavecore/build/release/weavecore.exe")
            ),
            "built game"
        );
        assert_eq!(
            read(&install.join("engine/weavecore/tools/.venv/pyvenv.cfg")),
            "keep venv"
        );
        assert_eq!(
            read(&install.join("engine/weavecore/tools/textures/third_party/lib.txt")),
            "keep fetched"
        );
        assert!(!install.join("engine/weavecore/work/cache").exists());

        let _ = std::fs::remove_dir_all(root);
    }

    /// An in-place update keeps the compiled game, so the restarted launcher must not treat it as a build from another
    /// release: the install path records `carried_by` in `emblemweave.ini` while never writing the build folder (issue #56).
    #[test]
    fn an_in_place_update_records_the_carried_build_and_keeps_the_compiled_game() {
        let root = std::env::temp_dir().join(format!("ew-update-carried-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("EmblemWeave-v0.1.40");
        let install = root.join("EmblemWeave");
        let engine = install.join("engine/weavecore");
        let play = root.join("data/play");

        write(&release.join("EmblemWeave.exe"), "new launcher");
        write(&release.join("docs/PACKAGE.md"), "release manifest");
        // A malformed zip's generated folder must never replace the player's build.
        write(
            &release.join("engine/weavecore/game-build/weavecore/build/release/weavecore.exe"),
            "release build",
        );

        write(&install.join("EmblemWeave.exe"), "old launcher");
        write(&install.join("data/config.json"), "player settings");
        let built = engine.join("game-build/weavecore/build/release/weavecore.exe");
        write(&built, "compiled game");
        write(
            &play.join("emblemweave.ini"),
            "[engine]\nbuilt_by = 0.1.39\npacked_nup = 1\n[fs]\nromfs = game.nup\n",
        );

        let staged = install_into(
            &release.join("EmblemWeave.exe"),
            &install.join("EmblemWeave.exe"),
            &install.join("Old versions"),
            Some(&play),
            Some(&engine),
            true,
            "v0.1.40",
        )
        .unwrap();

        // The build was deliberately carried: its own stamp stays and the update is recorded.
        let ini = read(&play.join("emblemweave.ini"));
        assert!(
            ini.contains("built_by = 0.1.39"),
            "the build's own stamp is kept: {ini}"
        );
        assert!(
            ini.contains("carried_by = 0.1.40"),
            "the carry is recorded: {ini}"
        );
        // The compiled game is exactly the file that was already there.
        assert_eq!(read(&built), "compiled game");
        // The release is written, while the running launcher waits for the swap script and is kept as the backup.
        assert_eq!(read(&install.join("docs/PACKAGE.md")), "release manifest");
        assert_eq!(read(&staged), "new launcher");
        assert_eq!(read(&install.join("EmblemWeave.exe")), "old launcher");
        // The backup goes in `Old versions\`, which the update creates; nothing is written beside the launcher.
        assert_eq!(
            read(&install.join("Old versions").join(kept_first())),
            "old launcher"
        );
        assert!(!install.join("EmblemWeave.exe.old").exists());
        // The player's data is not part of the release overlay.
        assert_eq!(read(&install.join("data/config.json")), "player settings");

        let _ = std::fs::remove_dir_all(root);
    }

    /// The `.old` an older version kept beside the launcher is moved into `Old versions`, under this system's launcher
    /// name, so upgrading does not leave the install root with an `.old` file after the update that starts using the
    /// folder.
    #[test]
    fn a_backup_beside_the_launcher_moves_into_the_old_versions_folder() {
        let root = std::env::temp_dir().join(format!("ew-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join(backup_base());
        let legacy = root.join(format!("{}.old", backup_base()));
        write(&exe, "current launcher");
        write(&legacy, "previous launcher");

        migrate_backup(&exe);

        assert!(!legacy.exists());
        assert_eq!(
            read(&root.join("Old versions").join(kept_first())),
            "previous launcher"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// The root copy an older version left behind goes behind the kept one, so Restore still offers the newest build.
    #[test]
    fn an_older_backup_beside_the_launcher_does_not_replace_the_kept_one() {
        let root = std::env::temp_dir().join(format!("ew-migrate-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join(backup_base());
        let legacy = root.join(format!("{}.old", backup_base()));
        write(&exe, "current launcher");
        write(&legacy, "older");
        write(&root.join("Old versions").join(kept_first()), "kept");

        migrate_backup(&exe);

        assert!(!legacy.exists());
        assert_eq!(read(&root.join("Old versions").join(kept_first())), "kept");
        // The older copy is kept too, behind the one the update wrote.
        assert_eq!(
            read(
                &root
                    .join("Old versions")
                    .join(format!("{}.old.1", backup_base()))
            ),
            "older"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A build for the other system names its kept copy `EmblemWeave.exe.old.1` on Linux. The start renames it to this
    /// system's name, keeps its number, and leaves Restore reading the same copy.
    #[test]
    fn a_kept_copy_written_for_the_other_system_takes_this_systems_name() {
        let root = std::env::temp_dir().join(format!("ew-migrate-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join(backup_base());
        let kept_dir = root.join("Old versions");
        let foreign = if cfg!(windows) {
            "EmblemWeave.old.1".to_string()
        } else {
            "EmblemWeave.exe.old.1".to_string()
        };
        write(&exe, "current launcher");
        write(&kept_dir.join(kept_first()), "first kept");
        write(&kept_dir.join(&foreign), "second kept");

        migrate_backup(&exe);

        let platform = format!("{}.old.1", backup_base());
        assert!(!kept_dir.join(&foreign).exists(), "the other name is gone");
        assert_eq!(read(&kept_dir.join(&platform)), "second kept");
        // The number is kept, so this copy is still the last one and Restore still takes it.
        let texts: Vec<String> = kept_launchers(&kept_dir).iter().map(|p| read(p)).collect();
        assert_eq!(
            texts,
            vec!["first kept".to_string(), "second kept".to_string()]
        );
        // The launcher itself is only replaced by the swap, never by the rename.
        assert_eq!(read(&exe), "current launcher");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_update_keeps_an_existing_portable_marker() {
        let root = std::env::temp_dir().join(format!("ew-update-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("EmblemWeave-v0.9.0");
        let install = root.join("EmblemWeave");
        write(&release.join("EmblemWeave.exe"), "new");
        write(&release.join("portable.txt"), "release marker");
        write(
            &release.join("engine/weavecore/README.md"),
            "new engine readme",
        );
        write(&install.join("portable.txt"), "this install is portable");

        overlay_release(&release, &install, &install.join("engine/weavecore")).unwrap();
        assert_eq!(
            read(&install.join("portable.txt")),
            "this install is portable"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_update_writes_the_engine_where_this_copy_reads_it() {
        // A launcher that reused a build elsewhere must update that checkout, not just the unused copy beside the exe.
        let root = std::env::temp_dir().join(format!("ew-update-engine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("EmblemWeave-v0.9.0");
        let install = root.join("EmblemWeave");
        let shared = root.join("old-install/engine/weavecore");
        write(&release.join("EmblemWeave.exe"), "new");
        write(
            &release.join("engine/weavecore/README.md"),
            "new engine readme",
        );
        write(
            &release.join("engine/weavecore/recomp/new.txt"),
            "new source",
        );
        write(
            &shared.join("game-build/weavecore/build/release/weavecore.exe"),
            "existing build",
        );
        write(&shared.join("recomp/old.txt"), "old source");

        overlay_release(&release, &install, &shared).unwrap();
        assert_eq!(read(&shared.join("README.md")), "new engine readme");
        assert_eq!(read(&shared.join("recomp/new.txt")), "new source");
        assert_eq!(
            read(&shared.join("game-build/weavecore/build/release/weavecore.exe")),
            "existing build"
        );
        assert!(!install.join("engine/weavecore/README.md").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cached_release_and_linux_launcher_accept_both_engine_layouts() {
        let root = std::env::temp_dir().join(format!("ew-update-layouts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (major, minor, patch) = version_now();
        for layout in [weave_core::ENGINE_DIR, weave_core::LEGACY_ENGINE_DIR] {
            let cache = root.join(layout);
            let release = cache.join(format!("EmblemWeave-v{major}.{minor}.{patch}"));
            write(&release.join("docs/PACKAGE.md"), "release manifest");
            write(
                &release.join(format!("engine/{layout}/README.md")),
                "engine",
            );
            assert_eq!(
                release_of_this_version(&cache).as_deref(),
                Some(release.as_path()),
                "the {layout} release is recognized after an interrupted update"
            );
            let launcher = release.join("EmblemWeave");
            write(&launcher, "launcher");
            assert_eq!(
                find_linux_launcher(&cache, 3).as_deref(),
                Some(launcher.as_path()),
                "the Linux updater accepts a {layout} release"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_weavecore_release_installs_the_new_tree_and_ignores_legacy_marker() {
        let root = std::env::temp_dir().join(format!("ew-update-weavecore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("EmblemWeave-v1.0.0");
        let install = root.join("EmblemWeave");
        let legacy = install.join("engine/fefw-recomp");
        write(&release.join("EmblemWeave.exe"), "new");
        write(
            &release.join("engine/weavecore/README.md"),
            "weavecore sources",
        );
        write(
            &release.join("engine/fefw-recomp/README-LEGACY.txt"),
            "transition notice",
        );
        write(&legacy.join("README.md"), "legacy sources");
        let legacy_build = legacy.join(if cfg!(windows) {
            "game-build/fefw/build/release/fefw.exe"
        } else {
            "game-build/fefw/build/release/fefw"
        });
        write(&legacy_build, "existing build");

        overlay_release(&release, &install, &legacy).unwrap();
        assert_eq!(
            read(&install.join("engine/weavecore/README.md")),
            "weavecore sources"
        );
        // The update writes only WeaveCore. The old folder is cleaned by the
        // verified startup migration, not by the updater overlay.
        assert_eq!(read(&legacy.join("README.md")), "legacy sources");
        assert_eq!(read(&legacy_build), "existing build");
        assert!(!legacy.join("README-LEGACY.txt").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_legacy_only_release_layout_is_refused() {
        let root =
            std::env::temp_dir().join(format!("ew-update-legacy-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("EmblemWeave-v1.0.0");
        let install = root.join("EmblemWeave");
        let legacy = install.join("engine/fefw-recomp");
        write(&release.join("EmblemWeave.exe"), "new");
        write(
            &release.join("engine/fefw-recomp/README.md"),
            "legacy release sources",
        );
        let legacy_build = legacy.join(if cfg!(windows) {
            "game-build/fefw/build/release/fefw.exe"
        } else {
            "game-build/fefw/build/release/fefw"
        });
        write(&legacy.join("README.md"), "old legacy readme");
        write(&legacy_build, "existing legacy build");

        let err = overlay_release(&release, &install, &legacy).unwrap_err();
        assert!(err.contains("no engine/weavecore"), "{err}");
        assert_eq!(read(&legacy.join("README.md")), "old legacy readme");
        assert_eq!(read(&legacy_build), "existing legacy build");
        assert!(!install.join("engine/weavecore").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_release_without_engine_sources_is_refused_before_anything_is_written() {
        let root = std::env::temp_dir().join(format!("ew-update-no-engine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let release = root.join("EmblemWeave-v0.9.0");
        let install = root.join("EmblemWeave");
        write(&release.join("README.md"), "new readme");
        write(&install.join("README.md"), "old readme");

        assert!(overlay_release(&release, &install, &install.join("engine/weavecore")).is_err());
        assert_eq!(read(&install.join("README.md")), "old readme");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_old_updaters_cache_is_finished_once() {
        // Releases before this one moved the executable out and left the rest of the zip behind. That release is the
        // only one an interrupted update should finish; a release this version downloaded keeps its executable.
        let cache = std::env::temp_dir().join(format!("ew-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let root = cache.join(format!("EmblemWeave-v{}", env!("CARGO_PKG_VERSION")));
        write(&root.join("docs/PACKAGE.md"), "release manifest");
        write(&root.join("engine/weavecore/README.md"), "engine");
        assert_eq!(incomplete_release(&cache), Some(root.clone()));

        write(&root.join("EmblemWeave.exe"), "new launcher");
        assert_eq!(incomplete_release(&cache), None);
        // A completed release still identifies the update to the first start of this launcher.
        assert_eq!(release_of_this_version(&cache), Some(root.clone()));

        // A newer release left in the cache is not this build's unfinished update.
        let other = cache.join("EmblemWeave-v9.9.9");
        write(&other.join("docs/PACKAGE.md"), "release manifest");
        write(&other.join("engine/weavecore/README.md"), "engine");
        assert_eq!(incomplete_release(&cache), None);
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn prerelease_versions_compare_like_semver() {
        assert!(is_newer_than("v0.1.48-beta.1", "0.1.47"));
        assert!(!is_newer_than("v0.1.47", "0.1.48-beta.1"));
        assert!(is_newer_than("v0.1.48-beta.2", "0.1.48-beta.1"));
        assert!(is_newer_than("v0.1.48-beta.10", "0.1.48-beta.2"));
        assert!(is_newer_than("v0.1.48", "0.1.48-beta.1"));
        assert!(!is_newer_than("v0.1.48-beta.1", "0.1.48"));
        assert!(is_newer_than("v0.1.48-rc.1", "0.1.48-beta.9"));
        assert!(is_newer_than("v0.1.49-beta.1", "0.1.48"));
        assert!(!is_newer_than("nightly", "0.1.48-beta.1"));
        let rel = parse_semver("v0.1.48-beta.1").unwrap();
        assert!(rel.is_prerelease());
        assert_eq!((rel.major, rel.minor, rel.patch), (0, 1, 48));
        assert_eq!(rel.pre, vec!["beta", "1"]);
    }

    #[test]
    fn the_prerelease_channel_picks_the_highest_version_and_skips_drafts() {
        let body = br#"[
            {"tag_name": "v0.1.47", "draft": false, "prerelease": false, "assets": []},
            {"tag_name": "v0.1.48-beta.1", "draft": false, "prerelease": true, "assets": []},
            {"tag_name": "v0.1.48-beta.2", "draft": false, "prerelease": true, "assets": []},
            {"tag_name": "v0.1.49-beta.1", "draft": true, "prerelease": true, "assets": []},
            {"tag_name": "nightly", "draft": false, "prerelease": false, "assets": []}
        ]"#;
        let rel = newest_for_channel_from_list_json(body, true).unwrap();
        assert_eq!(rel.tag, "v0.1.48-beta.2");
        let stable =
            br#"[{"tag_name": "v0.1.47", "draft": false, "prerelease": false, "assets": []}]"#;
        assert_eq!(
            newest_for_channel_from_list_json(stable, true).unwrap().tag,
            "v0.1.47"
        );
        assert!(newest_for_channel_from_list_json(b"[]", true).is_err());
        assert!(newest_for_channel_from_list_json(b"[]", false).is_err());
    }

    #[test]
    fn the_release_feed_respects_the_stable_and_beta_channels() {
        // The live feed shape on 2026-12-19: the beta release is the newest published release, and the newest
        // stable release is older than this beta build. There is no 0.2.0. Higher draft and malformed tags are
        // ignored. Stable-only selection skips both the GitHub prerelease flag and a prerelease tag.
        let body = br#"[
            {"tag_name": "v0.1.49-beta.2", "draft": false, "prerelease": true, "assets": []},
            {"tag_name": "v0.1.49-beta.1", "draft": false, "prerelease": true, "assets": []},
            {"tag_name": "v0.1.48", "draft": false, "prerelease": false, "assets": []},
            {"tag_name": "v0.1.48-rc.1", "draft": false, "prerelease": false, "assets": []},
            {"tag_name": "v0.1.47", "draft": false, "prerelease": false, "assets": []},
            {"tag_name": "v0.2.0", "draft": true, "prerelease": false, "assets": []},
            {"tag_name": "nightly", "draft": false, "prerelease": false, "assets": []}
        ]"#;
        assert_eq!(
            newest_for_channel_from_list_json(body, true).unwrap().tag,
            "v0.1.49-beta.2"
        );
        assert_eq!(
            newest_for_channel_from_list_json(body, false).unwrap().tag,
            "v0.1.48"
        );

        let current_feed = br#"[
            {"tag_name": "v0.1.48-beta.1", "draft": false, "prerelease": true, "assets": []},
            {"tag_name": "v0.1.47", "draft": false, "prerelease": false, "assets": []}
        ]"#;
        assert_eq!(
            newest_for_channel_from_list_json(current_feed, true)
                .unwrap()
                .tag,
            "v0.1.48-beta.1"
        );
        assert_eq!(
            newest_for_channel_from_list_json(current_feed, false)
                .unwrap()
                .tag,
            "v0.1.47"
        );
        assert!(!is_newer_than("v0.1.48-beta.1", "0.1.48-beta.1"));

        // Once the regular release arrives, the beta channel is offered it because stable sorts after its beta.
        let stable_arrives = br#"[
            {"tag_name": "v0.1.48-beta.1", "draft": false, "prerelease": true, "assets": []},
            {"tag_name": "v0.1.48", "draft": false, "prerelease": false, "assets": []},
            {"tag_name": "v0.1.47", "draft": false, "prerelease": false, "assets": []}
        ]"#;
        let next = newest_for_channel_from_list_json(stable_arrives, true).unwrap();
        assert_eq!(next.tag, "v0.1.48");
        assert!(is_newer_than(&next.tag, "0.1.48-beta.1"));
        assert_eq!(
            newest_for_channel_from_list_json(stable_arrives, false)
                .unwrap()
                .tag,
            "v0.1.48"
        );
    }

    #[test]
    fn tags_compare_like_versions() {
        assert_eq!(parse_version("v0.1.4"), Some((0, 1, 4)));
        assert_eq!(parse_version("0.2.0"), Some((0, 2, 0)));
        assert_eq!(version_text("v0.1.4-rc1"), "0.1.4");
        assert_eq!(parse_version("v0.1.4-rc1"), Some((0, 1, 4)));
        assert!(is_newer("v0.1.5", (0, 1, 4)));
        assert!(is_newer("v0.2.0", (0, 1, 9)));
        assert!(!is_newer("v0.1.4", (0, 1, 4)));
        assert!(!is_newer("v0.1.3", (0, 1, 4)));
        assert!(!is_newer("nightly", (0, 1, 4)));
    }

    /// The Windows zip is picked out of a release's assets, and the notes and
    /// page come along.
    #[test]
    fn reads_a_release() {
        let body = br#"{
            "tag_name": "v0.9.0",
            "body": "Big changes.",
            "html_url": "https://github.com/XiONDiGiTaL/EmblemWeave/releases/tag/v0.9.0",
            "assets": [
                {"name": "source.tar.gz", "browser_download_url": "https://example.com/source.tar.gz"},
                {"name": "EmblemWeave-v0.9.0-windows-x64.zip", "browser_download_url": "https://example.com/app.zip"}
            ]
        }"#;
        let r = release_from_json(body).unwrap();
        assert_eq!(r.tag, "v0.9.0");
        assert_eq!(r.version, Some((0, 9, 0)));
        assert_eq!(r.notes, "Big changes.");
        assert!(r.page.ends_with("v0.9.0"));
        assert_eq!(r.asset.unwrap().name, "EmblemWeave-v0.9.0-windows-x64.zip");
    }

    /// GitHub records a digest and size for each asset; the release's manifest is found beside the zip, and the notes'
    /// quoted hash is the fallback for releases whose API response carries no digest.
    #[test]
    fn reads_the_published_hash_size_and_manifest() {
        let body = br#"{
            "tag_name": "v0.9.0",
            "body": "`sha256` of the zip: `1111111111111111111111111111111111111111111111111111111111111111`",
            "assets": [
                {
                    "name": "EmblemWeave-v0.9.0-windows-x64.zip",
                    "browser_download_url": "https://example.com/app.zip",
                    "size": 42,
                    "digest": "sha256:2222222222222222222222222222222222222222222222222222222222222222"
                },
                {
                    "name": "release-manifest.json",
                    "browser_download_url": "https://example.com/release-manifest.json",
                    "size": 7
                }
            ]
        }"#;
        let r = release_from_json(body).unwrap();
        let asset = r.asset.unwrap();
        assert_eq!(asset.size, Some(42));
        assert_eq!(
            asset.sha256.as_deref(),
            Some("2222222222222222222222222222222222222222222222222222222222222222")
        );
        assert_eq!(
            r.manifest.unwrap().name,
            "release-manifest.json",
            "the manifest is kept as its own asset"
        );

        let no_digest = br#"{
            "tag_name": "v0.9.0",
            "body": "`sha256` of the zip: `3333333333333333333333333333333333333333333333333333333333333333`",
            "assets": [{"name": "EmblemWeave-v0.9.0-windows-x64.zip", "browser_download_url": "https://example.com/app.zip"}]
        }"#;
        let r = release_from_json(no_digest).unwrap();
        assert_eq!(
            r.asset.unwrap().sha256.as_deref(),
            Some("3333333333333333333333333333333333333333333333333333333333333333")
        );
        assert!(r.manifest.is_none());
    }

    #[test]
    fn release_manifest_pins_the_zip_it_describes() {
        let sha = "a".repeat(64);
        let commit = "b".repeat(40);
        let body = serde_json::json!({
            "schema": 1,
            "source": { "commit": commit },
            "archive": {
                "name": "EmblemWeave-v0.9.0-windows-x64.zip",
                "sha256": sha,
                "size": 1234
            }
        });
        let text = body.to_string();
        let pin = manifest_pin(text.as_bytes(), "EmblemWeave-v0.9.0-windows-x64.zip")
            .unwrap()
            .expect("a pin for the archive it names");
        assert_eq!(pin.sha256, sha);
        assert_eq!(pin.size, Some(1234));
        assert_eq!(pin.commit.as_deref(), Some(commit.as_str()));
        assert!(
            manifest_pin(text.as_bytes(), "EmblemWeave-v0.9.0-other.zip")
                .unwrap()
                .is_none(),
            "a manifest for another archive pins nothing for this download"
        );
        assert!(manifest_pin(b"{}", "EmblemWeave-v0.9.0-windows-x64.zip").is_err());
        assert!(manifest_pin(b"not json", "EmblemWeave-v0.9.0-windows-x64.zip").is_err());
    }

    /// A release carries one manifest per archive; this system reads its own first.
    #[test]
    fn the_linux_manifest_is_the_one_read_on_linux() {
        let body = br#"{
            "tag_name": "v0.9.9",
            "assets": [
                {"name": "EmblemWeave-v0.9.9-windows-x64.zip", "browser_download_url": "https://example.com/app.zip"},
                {"name": "release-manifest.json", "browser_download_url": "https://example.com/win.json"},
                {"name": "EmblemWeave-v0.9.9-linux-x64.tar.gz", "browser_download_url": "https://example.com/app.tar.gz"},
                {"name": "release-manifest-linux.json", "browser_download_url": "https://example.com/linux.json"}
            ]
        }"#;
        let r = release_from_json(body).unwrap();
        let chosen = r.manifest.as_ref().unwrap();
        if cfg!(windows) {
            assert_eq!(chosen.name, "release-manifest.json");
        } else {
            assert_eq!(chosen.name, "release-manifest-linux.json");
        }
    }

    fn zip_with_launcher() -> Vec<u8> {
        use std::io::Write;
        let mut bytes = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut bytes);
            zw.start_file(
                "EmblemWeave-v0.9.0/EmblemWeave.exe",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zw.write_all(b"new launcher").unwrap();
            zw.finish().unwrap();
        }
        bytes.into_inner()
    }

    fn release_for_zip(name: &str, sha: String, size: u64) -> Release {
        Release {
            tag: "v0.9.0".into(),
            version: Some((0, 9, 0)),
            notes: String::new(),
            page: String::new(),
            asset: Some(Asset {
                name: name.into(),
                url: "https://example.com/app.zip".into(),
                size: Some(size),
                sha256: Some(sha.clone()),
            }),
            // The same file stands in for this system's archive, so the verification is the same on every system.
            linux: Some(Asset {
                name: name.into(),
                url: "https://example.com/app.tar.gz".into(),
                size: Some(size),
                sha256: Some(sha),
            }),
            manifest: None,
        }
    }

    /// A zip that bit rot, a truncated transfer or a substituted file changed must never reach the installer.
    #[test]
    fn a_corrupted_or_incomplete_download_is_rejected() {
        let dir = std::env::temp_dir().join(format!("ew-update-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let name = "EmblemWeave-v0.9.0-windows-x64.zip";
        let path = dir.join(name);

        let good = zip_with_launcher();
        std::fs::write(&path, &good).unwrap();
        let release = release_for_zip(name, sha256_file(&path).unwrap(), good.len() as u64);
        assert!(
            verify_download(&path, &release).is_ok(),
            "the intact download passes"
        );

        let mut corrupted = good.clone();
        let at = corrupted.len() / 2;
        corrupted[at] ^= 0xff;
        std::fs::write(&path, &corrupted).unwrap();
        let err = verify_download(&path, &release).unwrap_err();
        assert!(err.contains("does not match the SHA-256"), "{err}");

        std::fs::write(&path, &good[..good.len() / 2]).unwrap();
        let err = verify_download(&path, &release).unwrap_err();
        assert!(err.contains("incomplete"), "{err}");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_release_without_a_windows_build_says_so() {
        let body = br#"{"tag_name": "v1.0.0", "assets": []}"#;
        let r = release_from_json(body).unwrap();
        assert!(r.asset.is_none());
        assert!(download(&r, &std::env::temp_dir()).is_err());
        assert!(release_from_json(b"{}").is_err());
        assert!(release_from_json(b"not json").is_err());
    }
}
