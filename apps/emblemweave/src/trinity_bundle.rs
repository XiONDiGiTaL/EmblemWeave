//! The Trinity Core component that ships with EmblemWeave.
//!
//! The platform payload is embedded in the launcher: Windows carries
//! `Trinity.dll` and native Linux carries `libTrinity.so`. At startup the
//! launcher installs or repairs one authoritative copy under
//! `<profile>/play/mods/TrinityCore/`, using the layout the game runtime already
//! scans (`exefs/Trinity.dll` or `lib/libTrinity.so`). User settings and other
//! files in the folder are preserved, and a newer installed release is never
//! downgraded.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

include!(concat!(env!("OUT_DIR"), "/trinity_asset.rs"));

pub const MOD_FOLDER: &str = "TrinityCore";

const PLUGIN_JSON: &str = include_str!("../../../assets/trinity/plugin.json");
const EMBLEMWAVE_JSON: &str = include_str!("../../../assets/trinity/emblemweave.json");

/// Whether this build carries a Trinity payload for its target platform.
pub fn install_supported() -> bool {
    BUNDLED_BYTES.is_some() && !BUNDLED_REL_PATH.is_empty()
}

/// The ABI range declared by the bundled manifest.
pub fn bundled_abi() -> (u32, u32) {
    (BUNDLED_ABI_MIN, BUNDLED_ABI_MAX)
}

/// The installed binary path inside a TrinityCore folder for this platform.
pub fn binary_path(folder: &Path) -> PathBuf {
    folder.join(BUNDLED_REL_PATH)
}

/// Stage the bundled payload into the launcher's mods folder. `Ok(Some(message))`
/// means a file changed; `Ok(None)` means the installed version is current or
/// newer. Errors are startup diagnostics, not a reason to stop the launcher.
pub fn ensure_installed() -> Result<Option<String>, String> {
    if !install_supported() {
        return Ok(None);
    }
    let run = crate::engine::run_dir()
        .ok_or_else(|| "the launcher data folder is unavailable".to_string())?;
    let mods = run.join("mods");
    let removed = run.join("mods-removed");
    // A verified update staged while the library was loaded is applied here,
    // before any page or compatibility probe loads Trinity in this process.
    let pending = crate::trinity_update::apply_pending(&mods.join(MOD_FOLDER), &removed);
    // A package dropped beside EmblemWeave or under plugins/ is an explicit
    // request to use that payload instead of the embedded release. It is still
    // staged into the same authoritative mods/TrinityCore folder.
    let external = external_binary();
    let result = match external {
        Some(binary) => ensure_external_in(&mods, &binary),
        None => ensure_in(&mods),
    };
    match (pending, result) {
        (Ok(Some(note)), Ok(Some(second))) => Ok(Some(format!("{note}; {second}"))),
        (Ok(Some(note)), Ok(None)) => Ok(Some(note)),
        (Ok(Some(note)), Err(error)) => Ok(Some(format!("{note}; {error}"))),
        (Ok(None), result) => result,
        (Err(error), Ok(Some(note))) => Ok(Some(format!("{error} {note}"))),
        (Err(error), Ok(None)) => Err(error),
        (Err(error), Err(second)) => Err(format!("{error} {second}")),
    }
}

const WINDOWS_EXTERNAL_PATHS: [&str; 10] = [
    "TrinityCore/exefs/Trinity.dll",
    "plugins/TrinityCore/exefs/Trinity.dll",
    "plugins/TrinityCore/Trinity.dll",
    "plugins/exefs/Trinity.dll",
    "plugins/lib/Trinity.dll",
    "plugins/Trinity.dll",
    "TrinityCore/Trinity.dll",
    "exefs/Trinity.dll",
    "lib/Trinity.dll",
    "Trinity.dll",
];

const LINUX_EXTERNAL_PATHS: [&str; 8] = [
    "TrinityCore/lib/libTrinity.so",
    "plugins/TrinityCore/lib/libTrinity.so",
    "plugins/TrinityCore/libTrinity.so",
    "plugins/lib/libTrinity.so",
    "plugins/libTrinity.so",
    "TrinityCore/libTrinity.so",
    "lib/libTrinity.so",
    "libTrinity.so",
];

/// The first platform-matching payload beside the launcher or under `plugins/`.
fn external_binary() -> Option<PathBuf> {
    let root = crate::platform::exe_dir()?;
    let paths: &[&str] = if cfg!(windows) {
        &WINDOWS_EXTERNAL_PATHS
    } else {
        &LINUX_EXTERNAL_PATHS
    };
    paths
        .iter()
        .map(|rel| root.join(rel))
        .find(|path| path.is_file())
}

/// Stage an externally supplied payload, keeping a newer installed copy rather
/// than downgrading it. The manifest beside the payload wins when present and
/// valid; otherwise the embedded manifest describes the staged payload.
fn ensure_external_in(mods: &Path, binary: &Path) -> Result<Option<String>, String> {
    let package = match binary
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
    {
        Some("exefs") | Some("lib") => binary
            .parent()
            .and_then(|p| p.parent())
            .unwrap_or(Path::new(".")),
        _ => binary.parent().unwrap_or(Path::new(".")),
    };
    let external_manifest = package.join("plugin.json");
    let external_version = manifest_version(&external_manifest);
    let folder = mods.join(MOD_FOLDER);
    let target = binary_path(&folder);
    let installed = manifest_version(&folder.join("plugin.json"));

    let installed_is_newer_than_known_external = match (&external_version, &installed) {
        (Some(ext), Some(inst)) => version_tuple(inst) > version_tuple(ext),
        (None, Some(inst)) => version_tuple(inst) > version_tuple(BUNDLED_VERSION),
        _ => false,
    };
    if installed_is_newer_than_known_external {
        return Ok(None);
    }

    let bytes = std::fs::read(binary).map_err(|e| format!("reading {}: {e}", binary.display()))?;
    let version = external_version.as_deref().unwrap_or(BUNDLED_VERSION).to_string();
    if crate::updater::parse_version(&version).is_none() {
        return Err(format!("{} has an invalid Trinity version {version:?}; nothing was staged", external_manifest.display()));
    }
    let abi = manifest_abi(&external_manifest).unwrap_or((BUNDLED_ABI_MIN, BUNDLED_ABI_MAX));
    crate::trinity_update::validate_binary_payload(
        &bytes,
        &version,
        abi.0,
        abi.1,
        crate::trinity_update::payload(),
    )
    .map_err(|why| format!("{} {why}; nothing was staged", binary.display()))?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    crate::trinity_update::atomic_write(&target, &bytes)?;

    let external_manifest_is_valid =
        external_manifest.is_file() && manifest_version(&external_manifest).is_some();
    if external_manifest_is_valid {
        crate::trinity_update::atomic_write(
            &folder.join("plugin.json"),
            &std::fs::read(&external_manifest)
                .map_err(|e| format!("reading {}: {e}", external_manifest.display()))?,
        )?;
    } else {
        crate::trinity_update::atomic_write(&folder.join("plugin.json"), PLUGIN_JSON.as_bytes())?;
    }
    crate::trinity_update::atomic_write(
        &folder.join("emblemweave.json"),
        EMBLEMWAVE_JSON.as_bytes(),
    )?;

    record_bundle_marker(&folder, &version, abi, &bytes)?;
    Ok(Some(format!(
        "Trinity {version} installed from {} for code mods",
        binary.display()
    )))
}

/// The testable part: install under a supplied mods folder.
pub fn ensure_in(mods: &Path) -> Result<Option<String>, String> {
    let Some(bytes) = BUNDLED_BYTES else {
        return Ok(None);
    };
    let folder = mods.join(MOD_FOLDER);
    let target = binary_path(&folder);
    let manifest = folder.join("plugin.json");
    crate::trinity_update::validate_binary_payload(
        bytes,
        BUNDLED_VERSION,
        BUNDLED_ABI_MIN,
        BUNDLED_ABI_MAX,
        crate::trinity_update::payload(),
    )
    .map_err(|why| format!("the embedded Trinity payload is invalid: {why}"))?;
    let already = installed_version(&manifest);
    let installed_status = crate::trinity_update::status_of(&folder);
    // A newer install wins even if its payload is missing: do not overwrite a
    // version this launcher does not know how to replace.
    if already
        .as_deref()
        .is_some_and(|v| version_tuple(v) > version_tuple(BUNDLED_VERSION))
    {
        return Ok(None);
    }
    let matches_bundled = installed_status.integrity.dll_sha256.eq_ignore_ascii_case(&crate::trinity_update::sha256_hex(bytes));
    let current = already.as_deref() == Some(BUNDLED_VERSION)
        && installed_status.valid()
        && installed_status.compatible != Some(false)
        && matches_bundled;
    if current {
        return Ok(None);
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    // Write the payload first, so a manifest claiming the new version never
    // points at an old or half-written payload.
    crate::trinity_update::atomic_write(&target, bytes)?;
    crate::trinity_update::atomic_write(&manifest, PLUGIN_JSON.as_bytes())?;
    crate::trinity_update::atomic_write(
        &folder.join("emblemweave.json"),
        EMBLEMWAVE_JSON.as_bytes(),
    )?;
    record_bundle_marker(&folder, BUNDLED_VERSION, bundled_abi(), bytes)?;

    // A prior launcher may have left the other platform's payload in the owned
    // folder. Remove only names this component owns, never settings or mods.
    #[cfg(not(windows))]
    {
        for legacy in [
            folder.join("exefs").join("Trinity.dll"),
            folder.join("exefs").join("trinity.dll"),
        ] {
            if legacy.is_file() {
                let _ = std::fs::remove_file(legacy);
            }
        }
    }
    #[cfg(windows)]
    {
        let legacy = folder.join("lib").join("libTrinity.so");
        if legacy.is_file() {
            let _ = std::fs::remove_file(legacy);
        }
    }

    let action = if already.is_some() { "updated" } else { "installed" };
    Ok(Some(format!(
        "Trinity {BUNDLED_VERSION} {action} for code mods ({})",
        folder.display()
    )))
}

fn record_bundle_marker(folder: &Path, version: &str, abi: (u32, u32), bytes: &[u8]) -> Result<(), String> {
    let marker = crate::trinity_update::Marker {
        version: version.to_string(),
        tag: format!("v{version}"),
        dll_sha256: crate::trinity_update::sha256_hex(bytes),
        files: vec![
            "plugin.json".to_string(),
            "emblemweave.json".to_string(),
            BUNDLED_REL_PATH.to_string(),
        ],
        last_checked: crate::trinity_update::read_marker(folder).and_then(|m| m.last_checked),
        last_update: Some(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        ),
        abi_min: Some(abi.0),
        abi_max: Some(abi.1),
        binary_version: None,
        version_source: Some("bundled".to_string()),
    };
    crate::trinity_update::write_marker_public(folder, &marker)
}

fn manifest_version(manifest: &Path) -> Option<String> {
    installed_version(manifest)
}

fn manifest_abi(manifest: &Path) -> Option<(u32, u32)> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let abi = value.get("abi")?;
    Some((
        abi.get("min")?.as_u64()? as u32,
        abi.get("max")?.as_u64()? as u32,
    ))
}

fn installed_version(manifest: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("version")?.as_str().map(ToOwned::to_owned)
}

fn version_tuple(v: &str) -> (u64, u64, u64) {
    let mut parts = v.split('.');
    let mut next = || {
        parts
            .next()
            .and_then(|p| p.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (next(), next(), next())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ew-trinity-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A minimal binary of the right format for this target, with the release marker.
    fn fixture(version: &str) -> Vec<u8> {
        let mut bytes = if cfg!(windows) {
            let mut pe = vec![0u8; 1024];
            pe[..2].copy_from_slice(b"MZ");
            pe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
            pe[0x80..0x84].copy_from_slice(b"PE\0\0");
            pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
            pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
            pe[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
            pe[0x96..0x98].copy_from_slice(&0x2022u16.to_le_bytes());
            pe[0x98..0x9a].copy_from_slice(&0x020bu16.to_le_bytes());
            pe
        } else {
            let mut elf = vec![0u8; 64];
            elf[..4].copy_from_slice(b"\x7fELF");
            elf[4] = 2;
            elf[5] = 1;
            elf[16..18].copy_from_slice(&3u16.to_le_bytes());
            elf[18..20].copy_from_slice(&0x3eu16.to_le_bytes());
            elf
        };
        bytes.extend_from_slice(b"trinity_get_interface\0trinity_version_string\0trinity_version_info\0");
        bytes.extend_from_slice(format!("TRINITY_CORE:version={version};abi=1;").as_bytes());
        bytes
    }

    #[test]
    fn installs_the_embedded_payload_once() {
        let mods = temp("install");
        let msg = ensure_in(&mods).unwrap();
        assert!(msg.is_some());
        let folder = mods.join(MOD_FOLDER);
        assert_eq!(fs::read(binary_path(&folder)).unwrap(), BUNDLED_BYTES.unwrap());
        assert_eq!(
            installed_version(&folder.join("plugin.json")).as_deref(),
            Some(BUNDLED_VERSION)
        );
        assert!(crate::trinity_update::verify_installed(&folder).ok);
        assert!(ensure_in(&mods).unwrap().is_none());
        let _ = fs::remove_dir_all(mods);
    }

    #[test]
    fn install_uses_the_platform_layout_and_cleans_the_other_payload() {
        let mods = temp("layout");
        let folder = mods.join(MOD_FOLDER);
        if cfg!(windows) {
            fs::create_dir_all(folder.join("lib")).unwrap();
            fs::write(folder.join("lib/libTrinity.so"), b"wrong").unwrap();
        } else {
            fs::create_dir_all(folder.join("exefs")).unwrap();
            fs::write(folder.join("exefs/Trinity.dll"), b"MZ wrong").unwrap();
        }
        ensure_in(&mods).unwrap();
        assert!(binary_path(&folder).is_file());
        if cfg!(windows) {
            assert!(!folder.join("lib/libTrinity.so").exists());
        } else {
            assert!(!folder.join("exefs/Trinity.dll").exists());
        }
        let _ = fs::remove_dir_all(mods);
    }

    #[test]
    fn repairs_a_corrupt_same_version_payload() {
        let mods = temp("repair");
        ensure_in(&mods).unwrap();
        let folder = mods.join(MOD_FOLDER);
        fs::write(binary_path(&folder), b"corrupt").unwrap();
        let msg = ensure_in(&mods).unwrap();
        assert!(msg.is_some());
        assert_eq!(fs::read(binary_path(&folder)).unwrap(), BUNDLED_BYTES.unwrap());
        let _ = fs::remove_dir_all(mods);
    }

    #[test]
    fn repairs_a_same_version_copy_that_does_not_match_the_bundled_binary() {
        let mods = temp("repair-different");
        let folder = mods.join(MOD_FOLDER);
        fs::create_dir_all(binary_path(&folder).parent().unwrap()).unwrap();
        fs::write(
            folder.join("plugin.json"),
            PLUGIN_JSON.as_bytes(),
        )
        .unwrap();
        fs::write(binary_path(&folder), fixture(BUNDLED_VERSION)).unwrap();
        assert!(fs::read(binary_path(&folder)).unwrap() != BUNDLED_BYTES.unwrap());
        assert!(ensure_in(&mods).unwrap().is_some());
        assert_eq!(fs::read(binary_path(&folder)).unwrap(), BUNDLED_BYTES.unwrap());
        assert!(crate::trinity_update::verify_installed(&folder).ok);
        let _ = fs::remove_dir_all(mods);
    }

    #[test]
    fn keeps_the_plugin_settings() {
        let mods = temp("settings");
        ensure_in(&mods).unwrap();
        let settings = mods.join(MOD_FOLDER).join(".nxp-settings.ini");
        fs::write(&settings, "trinity.enabled=0\n").unwrap();
        ensure_in(&mods).unwrap();
        assert_eq!(fs::read_to_string(settings).unwrap(), "trinity.enabled=0\n");
        let _ = fs::remove_dir_all(mods);
    }

    #[test]
    fn does_not_downgrade_a_newer_install() {
        let mods = temp("newer");
        let folder = mods.join(MOD_FOLDER);
        fs::create_dir_all(binary_path(&folder).parent().unwrap()).unwrap();
        fs::write(folder.join("plugin.json"), r#"{"version":"9.9.9"}"#).unwrap();
        fs::write(binary_path(&folder), b"newer").unwrap();
        assert!(ensure_in(&mods).unwrap().is_none());
        assert_eq!(fs::read(binary_path(&folder)).unwrap(), b"newer");
        let _ = fs::remove_dir_all(mods);
    }

    #[test]
    fn stages_a_valid_external_payload_and_rejects_wrong_format() {
        let root = temp("external");
        let mods = root.join("mods");
        fs::write(root.join(BUNDLED_NAME), fixture("0.4.0")).unwrap();
        fs::write(root.join("plugin.json"), r#"{"version":"0.4.0","abi":{"min":1,"max":1}}"#).unwrap();
        let message = ensure_external_in(&mods, &root.join(BUNDLED_NAME)).unwrap().unwrap();
        assert!(message.contains("installed from"));
        let folder = mods.join(MOD_FOLDER);
        assert_eq!(installed_version(&folder.join("plugin.json")).as_deref(), Some("0.4.0"));
        assert!(crate::trinity_update::verify_installed(&folder).ok);
        let _ = fs::remove_dir_all(root);

        let root = temp("external-bad");
        let mods = root.join("mods");
        fs::write(root.join(BUNDLED_NAME), b"not a module").unwrap();
        assert!(ensure_external_in(&mods, &root.join(BUNDLED_NAME)).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn external_payload_with_a_mismatched_marker_is_rejected() {
        let root = temp("external-marker");
        let mods = root.join("mods");
        fs::write(root.join(BUNDLED_NAME), fixture("5.0.0")).unwrap();
        fs::write(
            root.join("plugin.json"),
            r#"{"id":"org.xion.trinity.core","version":"4.0.0","abi":{"min":1,"max":1}}"#,
        )
        .unwrap();
        let error = ensure_external_in(&mods, &root.join(BUNDLED_NAME)).unwrap_err();
        assert!(error.contains("reports version 5.0.0"), "{error}");
        assert!(!mods.join(MOD_FOLDER).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn keeps_a_newer_install_over_an_external_payload() {
        let root = temp("external-newer");
        let mods = root.join("mods");
        let folder = mods.join(MOD_FOLDER);
        fs::create_dir_all(binary_path(&folder).parent().unwrap()).unwrap();
        fs::write(folder.join("plugin.json"), r#"{"version":"9.9.9"}"#).unwrap();
        fs::write(binary_path(&folder), fixture("9.9.9")).unwrap();
        fs::write(root.join(BUNDLED_NAME), fixture("0.2.0")).unwrap();
        fs::write(root.join("plugin.json"), r#"{"version":"0.2.0"}"#).unwrap();
        assert!(ensure_external_in(&mods, &root.join(BUNDLED_NAME)).unwrap().is_none());
        assert_eq!(installed_version(&folder.join("plugin.json")).as_deref(), Some("9.9.9"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn external_payload_older_than_install_is_not_staged() {
        let root = temp("external-older");
        let mods = root.join("mods");
        let folder = mods.join(MOD_FOLDER);
        fs::create_dir_all(binary_path(&folder).parent().unwrap()).unwrap();
        fs::write(folder.join("plugin.json"), r#"{"version":"5.0.0"}"#).unwrap();
        fs::write(binary_path(&folder), fixture("5.0.0")).unwrap();
        fs::write(root.join(BUNDLED_NAME), fixture("2.0.0")).unwrap();
        fs::write(root.join("plugin.json"), r#"{"version":"2.0.0"}"#).unwrap();
        assert!(ensure_external_in(&mods, &root.join(BUNDLED_NAME)).unwrap().is_none());
        assert_eq!(installed_version(&folder.join("plugin.json")).as_deref(), Some("5.0.0"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn external_payload_newer_than_install_replaces_it() {
        let root = temp("external-newer-v");
        let mods = root.join("mods");
        let folder = mods.join(MOD_FOLDER);
        fs::create_dir_all(binary_path(&folder).parent().unwrap()).unwrap();
        fs::write(folder.join("plugin.json"), r#"{"version":"2.0.0"}"#).unwrap();
        fs::write(binary_path(&folder), fixture("2.0.0")).unwrap();
        fs::write(root.join(BUNDLED_NAME), fixture("5.0.0")).unwrap();
        fs::write(root.join("plugin.json"), r#"{"version":"5.0.0"}"#).unwrap();
        let msg = ensure_external_in(&mods, &root.join(BUNDLED_NAME)).unwrap().unwrap();
        assert!(msg.contains("5.0.0"));
        assert_eq!(installed_version(&folder.join("plugin.json")).as_deref(), Some("5.0.0"));
        assert_eq!(fs::read(binary_path(&folder)).unwrap(), fixture("5.0.0"));
        let _ = fs::remove_dir_all(root);
    }
}
