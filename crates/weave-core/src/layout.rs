// SPDX-License-Identifier: GPL-3.0-only
//! Engine layout validation and version comparison.

use std::cmp::Ordering;
use std::fs;
use std::path::Path;

use crate::identity::ENGINE_VERSION_FILE;
use crate::migration::MigrationError;

/// Build entry points shared by legacy and WeaveCore checkouts.
pub(crate) const REQUIRED_ENGINE_MARKERS: [&str; 2] =
    ["recomp/CMakeLists.txt", "runtime/CMakeLists.txt"];

/// The game build directory uses the current name, or the inherited legacy
/// name while the engine tree is transitioned to WeaveCore.
pub(crate) const GAME_BUILD_MARKERS: [&str; 2] = [
    "game-build/weavecore/CMakeLists.txt",
    "game-build/fefw/CMakeLists.txt",
];

/// A parsed dotted engine version with optional semantic-version prerelease.
/// Missing trailing numeric components compare as zero; build metadata is
/// ignored. A release sorts after a prerelease with the same numeric core.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct EngineVersion {
    parts: Vec<u64>,
    prerelease: Option<String>,
}

impl EngineVersion {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let trimmed = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        if trimmed.is_empty() {
            return None;
        }
        let without_build = trimmed.split('+').next()?;
        let (core, prerelease) = match without_build.split_once('-') {
            Some((core, prerelease)) => {
                if prerelease.is_empty()
                    || !prerelease
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                {
                    return None;
                }
                (core, Some(prerelease.to_string()))
            }
            None => (without_build, None),
        };
        if core.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        for part in core.split('.') {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            parts.push(part.parse::<u64>().ok()?);
            if parts.len() > 8 {
                return None;
            }
        }
        while parts.len() > 1 && parts.last() == Some(&0) {
            parts.pop();
        }
        Some(Self { parts, prerelease })
    }
}

fn compare_prerelease(left: &str, right: &str) -> Ordering {
    let mut left = left.split('.');
    let mut right = right.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

impl Ord for EngineVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        let len = self.parts.len().max(other.parts.len());
        for index in 0..len {
            let left = self.parts.get(index).copied().unwrap_or(0);
            let right = other.parts.get(index).copied().unwrap_or(0);
            match left.cmp(&right) {
                Ordering::Equal => {}
                ordering => return ordering,
            }
        }
        match (&self.prerelease, &other.prerelease) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(left), Some(right)) => compare_prerelease(left, right),
        }
    }
}

impl PartialOrd for EngineVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EngineMetadata {
    pub(crate) version: Option<EngineVersion>,
}

fn check_marker(root: &Path, marker: &str) -> Result<(), MigrationError> {
    let path = root.join(marker);
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() > 0 => Ok(()),
        Ok(_) => Err(MigrationError::InvalidEngine {
            engine: root.to_path_buf(),
            reason: format!("required engine file {marker} is empty or not a regular file"),
        }),
        Err(error) => Err(MigrationError::InvalidEngine {
            engine: root.to_path_buf(),
            reason: format!("required engine file {marker} is missing ({error})"),
        }),
    }
}

/// Validate a staged WeaveCore tree before any installation file is changed.
pub(crate) fn validate_target(root: &Path) -> Result<EngineMetadata, MigrationError> {
    if !root.is_dir() {
        return Err(MigrationError::InvalidEngine {
            engine: root.to_path_buf(),
            reason: "the WeaveCore engine directory is missing or not a directory".into(),
        });
    }
    for marker in REQUIRED_ENGINE_MARKERS {
        check_marker(root, marker)?;
    }
    if !GAME_BUILD_MARKERS.iter().any(|marker| {
        fs::metadata(root.join(marker)).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    }) {
        return Err(MigrationError::InvalidEngine {
            engine: root.to_path_buf(),
            reason: format!(
                "required engine build file is missing (expected one of {})",
                GAME_BUILD_MARKERS.join(", ")
            ),
        });
    }

    let version_path = root.join(ENGINE_VERSION_FILE);
    let version = match fs::read_to_string(&version_path) {
        Ok(text) => match EngineVersion::parse(&text) {
            Some(version) => Some(version),
            None => {
                return Err(MigrationError::InvalidVersion {
                    path: version_path,
                    value: text.trim().to_string(),
                })
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(MigrationError::InvalidEngine {
                engine: root.to_path_buf(),
                reason: format!("could not read {ENGINE_VERSION_FILE}: {error}"),
            })
        }
    };
    Ok(EngineMetadata { version })
}

/// Read a legacy checkout's version when it is present and valid. A damaged
/// legacy stamp does not block migration because the new tree is validated
/// independently.
pub(crate) fn legacy_version(root: &Path) -> Option<EngineVersion> {
    let text = fs::read_to_string(root.join(ENGINE_VERSION_FILE)).ok()?;
    EngineVersion::parse(&text)
}

/// Refuse to switch an installation from a versioned legacy engine to an
/// older WeaveCore engine, or to an unstamped tree whose age cannot be proven.
pub(crate) fn ensure_not_downgrade(
    legacy_root: &Path,
    target_root: &Path,
) -> Result<(), MigrationError> {
    let Some(legacy) = legacy_version(legacy_root) else {
        return Ok(());
    };
    let target = validate_target(target_root)?;
    match target.version {
        Some(target_version) if target_version >= legacy => Ok(()),
        Some(_) | None => Err(MigrationError::RefuseDowngrade {
            legacy: legacy_root.to_path_buf(),
            target: target_root.to_path_buf(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::EngineVersion;

    #[test]
    fn versions_compare_numerically_and_semver_prerelease() {
        let v = |text| EngineVersion::parse(text).expect("valid version");
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("v1.2") > v("1.1.9"));
        assert!(v("1.2.0") > v("1.2.0-beta.1"));
        assert!(v("1.2.0-beta.2") > v("1.2.0-beta.1"));
        assert!(v("1.2.0-beta.10") > v("1.2.0-beta.2"));
        assert!(v("1.2.0-beta.1") > v("1.2.0-alpha.9"));
        assert!(v("1.2.0-rc.1") > v("1.2.0-beta.9"));
        assert_eq!(v("1.2.0-beta.1"), v("1.2-beta.1"));
        assert_eq!(v("1.2.0+build.7"), v("1.2"));
        assert!(EngineVersion::parse("not-a-version").is_none());
        assert!(EngineVersion::parse("").is_none());
        assert!(EngineVersion::parse("1.2.0-").is_none());
    }
}
