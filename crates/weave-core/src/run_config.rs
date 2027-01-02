// SPDX-License-Identifier: GPL-3.0-only
//! Safe migration of a run folder's configuration from the legacy `fefw.ini`
//! name and `[fefw]` section to `emblemweave.ini` with `[fortunesweave]`.
//!
//! The migration is deliberately one-way and non-destructive:
//! - the original `fefw.ini` is never changed or deleted;
//! - an existing `emblemweave.ini` is never overwritten;
//! - the new file is written to a temporary file, synced, validated, and only
//!   then published without replacing an existing destination;
//! - a repeated run is a cheap no-op once `emblemweave.ini` exists.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const LEGACY_RUN_CONFIG: &str = "fefw.ini";
pub const RUN_CONFIG: &str = "emblemweave.ini";
pub const LEGACY_GAME_SECTION: &str = "fefw";
pub const GAME_SECTION: &str = "fortunesweave";

/// What [`migrate_legacy_run_config`] found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunConfigMigration {
    /// No legacy `fefw.ini` is present.
    NoLegacy,
    /// `emblemweave.ini` already exists; nothing was changed (the legacy file,
    /// if present, is left untouched).
    AlreadyMigrated { legacy_preserved: bool },
    /// The legacy file was converted into a new `emblemweave.ini`; the original
    /// was kept.
    Migrated { headers_rewritten: usize },
}

/// The legacy configuration path inside a run folder.
pub fn legacy_run_config_path(dir: &Path) -> PathBuf {
    dir.join(LEGACY_RUN_CONFIG)
}

/// The current configuration path inside a run folder.
pub fn run_config_path(dir: &Path) -> PathBuf {
    dir.join(RUN_CONFIG)
}

/// Rewrites `[fefw]` section headers to `[fortunesweave]`, preserving all other
/// bytes, comments, line endings and whitespace. Returns the new text and how
/// many headers changed.
fn rewrite_section_headers(text: &str) -> Result<(String, usize), String> {
    if text.contains('\0') {
        return Err("legacy configuration contains a NUL byte".into());
    }
    let mut out = String::with_capacity(text.len());
    let mut rewritten = 0usize;
    for line in text.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(rest) => match rest.strip_suffix('\r') {
                Some(b) => (b, "\r\n"),
                None => (rest, "\n"),
            },
            None => (line, ""),
        };
        let trimmed = body.trim();
        let mut changed = false;
        let mut rebuilt = body.to_string();
        if trimmed.starts_with('[') {
            if let Some(open) = body.find('[') {
                if let Some(close) = body[open..].find(']').map(|i| open + i) {
                    if open < close {
                        let inner = &body[open + 1..close];
                        if inner.trim().eq_ignore_ascii_case(LEGACY_GAME_SECTION) {
                            let tail = &body[close + 1..];
                            rebuilt = format!("{}[{}]{}", &body[..open], GAME_SECTION, tail);
                            changed = true;
                        }
                    }
                }
            }
        }
        out.push_str(&rebuilt);
        out.push_str(newline);
        if changed {
            rewritten += 1;
        }
    }
    Ok((out, rewritten))
}

/// Minimal validation of the configuration syntax: UTF-8 text, no NUL, and
/// every non-empty, non-comment line is either a section header or a key/value
/// pair. The launcher's parser ignores garbage; a migration must not publish a
/// file whose content cannot be validated, so this is intentionally strict.
fn validate_ini(text: &str) -> Result<(), String> {
    if text.contains('\0') {
        return Err("configuration contains a NUL byte".into());
    }
    let mut in_section = false;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            let Some(close) = trimmed.find(']') else {
                return Err(format!("line {}: malformed section header", index + 1));
            };
            if close < 2 {
                return Err(format!("line {}: malformed section header", index + 1));
            }
            let tail = trimmed[close + 1..].trim();
            if !tail.is_empty() && !tail.starts_with(';') && !tail.starts_with('#') {
                return Err(format!("line {}: malformed section header", index + 1));
            }
            in_section = true;
            continue;
        }
        if trimmed.contains('=') {
            in_section = true;
            continue;
        }
        return Err(format!(
            "line {}: not a key=value pair or section",
            index + 1
        ));
    }
    if !in_section && !text.trim().is_empty() {
        return Err("configuration has no valid section or key".into());
    }
    Ok(())
}

fn parse_semantics(text: &str) -> BTreeMap<(String, String), String> {
    let mut out = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with(';') || s.starts_with('#') {
            continue;
        }
        if s.starts_with('[') {
            if let Some(close) = s.find(']') {
                section = s[1..close].trim().to_ascii_lowercase();
            }
            continue;
        }
        if let Some(eq) = s.find('=') {
            let key = s[..eq].trim().to_ascii_lowercase();
            let value = s[eq + 1..].trim().to_string();
            out.insert((section.clone(), key), value);
        }
    }
    out
}

/// Validate the legacy file and migrate it into `emblemweave.ini` when safe.
pub fn migrate_legacy_run_config(dir: &Path) -> Result<RunConfigMigration, String> {
    let legacy = legacy_run_config_path(dir);
    if !legacy.is_file() {
        return Ok(RunConfigMigration::NoLegacy);
    }
    let target = run_config_path(dir);
    if target.is_file() {
        // A newer file exists. Never overwrite it; the legacy file stays as the
        // preserved original for manual recovery.
        return Ok(RunConfigMigration::AlreadyMigrated {
            legacy_preserved: true,
        });
    }
    if target.exists() {
        return Err(format!(
            "{} exists and is not a regular file; refusing to migrate",
            target.display()
        ));
    }
    let bytes = fs::read(&legacy)
        .map_err(|e| format!("reading {}: {e}; original kept", legacy.display()))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| format!("{} is not UTF-8 ({e}); original kept", legacy.display()))?;
    validate_ini(text).map_err(|e| {
        format!(
            "{} is not a valid configuration: {e}; original kept",
            legacy.display()
        )
    })?;
    let (rewritten, headers_rewritten) = rewrite_section_headers(text)
        .map_err(|e| format!("{}: {e}; original kept", legacy.display()))?;
    validate_ini(&rewritten)
        .map_err(|e| format!("migrated configuration failed validation: {e}; original kept"))?;
    // The only allowed semantic change is the game section name.
    let before = parse_semantics(text);
    let after = parse_semantics(&rewritten);
    let mut mapped_before = BTreeMap::new();
    for ((sec, key), value) in before {
        let sec = if sec == LEGACY_GAME_SECTION {
            GAME_SECTION.to_string()
        } else {
            sec
        };
        mapped_before.insert((sec, key), value);
    }
    if mapped_before != after {
        return Err(
            "migrated configuration does not match the legacy values; original kept".into(),
        );
    }

    // Write the converted content to a temporary file beside the target, flush
    // it, check it by reading back, then publish it without replacing anything.
    let tmp = dir.join(format!(".{RUN_CONFIG}.migrate.tmp"));
    let write_result = (|| -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("writing {}: {e}", tmp.display()))?;
        file.write_all(rewritten.as_bytes())
            .map_err(|e| format!("writing {}: {e}", tmp.display()))?;
        file.sync_all()
            .map_err(|e| format!("flushing {}: {e}", tmp.display()))?;
        drop(file);
        let check = fs::read(&tmp).map_err(|e| format!("reading back {}: {e}", tmp.display()))?;
        if check != rewritten.as_bytes() {
            return Err("temporary migrated file did not verify".into());
        }
        Ok(())
    })();
    if let Err(e) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{e}; original kept"));
    }

    // Publish without overwrite: link() fails atomically when the destination
    // exists. If hard links are unavailable, create the destination exclusively
    // and write the verified bytes, so a concurrently created file is never
    // replaced.
    match fs::hard_link(&tmp, &target) {
        Ok(()) => {
            let _ = fs::remove_file(&tmp);
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&tmp);
            return Ok(RunConfigMigration::AlreadyMigrated {
                legacy_preserved: true,
            });
        }
        Err(_) => {
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
            {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = fs::remove_file(&tmp);
                    return Ok(RunConfigMigration::AlreadyMigrated {
                        legacy_preserved: true,
                    });
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(format!(
                        "publishing {}: {e}; original kept",
                        target.display()
                    ));
                }
            };
            let write_result = file
                .write_all(rewritten.as_bytes())
                .and_then(|_| file.sync_all());
            drop(file);
            let _ = fs::remove_file(&tmp);
            if let Err(e) = write_result {
                let _ = fs::remove_file(&target);
                return Err(format!(
                    "publishing {}: {e}; original kept",
                    target.display()
                ));
            }
        }
    }

    // Final validation of what was published. On failure remove only the new
    // file we just created; the legacy original is still untouched.
    let published = fs::read(&target).map_err(|e| {
        format!(
            "reading {} after migration: {e}; original kept",
            target.display()
        )
    })?;
    let published_text = match std::str::from_utf8(&published) {
        Ok(t) => t,
        Err(e) => {
            let _ = fs::remove_file(&target);
            return Err(format!(
                "migrated file is not UTF-8 ({e}); removed incomplete copy, original kept"
            ));
        }
    };
    if published != rewritten.as_bytes() || validate_ini(published_text).is_err() {
        let _ = fs::remove_file(&target);
        return Err(
            "migrated configuration failed final validation; removed new copy, original kept"
                .into(),
        );
    }
    Ok(RunConfigMigration::Migrated { headers_rewritten })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ew-run-config-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn migrates_section_and_preserves_original() {
        let dir = temp_dir("basic");
        let legacy = dir.join(LEGACY_RUN_CONFIG);
        let original = "[engine]\r\nbuilt_by = 0.1.48\r\n[fefw]\r\noutput = 1440p\r\nfps60 = 1\r\n[fs]\r\nmods = mods\r\n";
        fs::write(&legacy, original).unwrap();
        let result = migrate_legacy_run_config(&dir).unwrap();
        assert_eq!(
            result,
            RunConfigMigration::Migrated {
                headers_rewritten: 1
            }
        );
        assert_eq!(fs::read_to_string(dir.join(RUN_CONFIG)).unwrap(), "[engine]\r\nbuilt_by = 0.1.48\r\n[fortunesweave]\r\noutput = 1440p\r\nfps60 = 1\r\n[fs]\r\nmods = mods\r\n");
        assert_eq!(fs::read_to_string(&legacy).unwrap(), original);
        // A second run is a no-op and does not touch either file.
        let again = migrate_legacy_run_config(&dir).unwrap();
        assert_eq!(
            again,
            RunConfigMigration::AlreadyMigrated {
                legacy_preserved: true
            }
        );
        assert_eq!(fs::read_to_string(&legacy).unwrap(), original);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn never_overwrites_existing_new_file() {
        let dir = temp_dir("no-overwrite");
        fs::write(dir.join(LEGACY_RUN_CONFIG), "[fefw]\noutput = 1080p\n").unwrap();
        fs::write(dir.join(RUN_CONFIG), "[fortunesweave]\noutput = 4K\n").unwrap();
        let result = migrate_legacy_run_config(&dir).unwrap();
        assert_eq!(
            result,
            RunConfigMigration::AlreadyMigrated {
                legacy_preserved: true
            }
        );
        assert_eq!(
            fs::read_to_string(dir.join(RUN_CONFIG)).unwrap(),
            "[fortunesweave]\noutput = 4K\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join(LEGACY_RUN_CONFIG)).unwrap(),
            "[fefw]\noutput = 1080p\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_legacy_is_not_migrated() {
        let dir = temp_dir("corrupt");
        fs::write(dir.join(LEGACY_RUN_CONFIG), "this is not an ini file\n").unwrap();
        let err = migrate_legacy_run_config(&dir).unwrap_err();
        assert!(err.contains("not a valid configuration"), "{err}");
        assert!(!dir.join(RUN_CONFIG).exists());
        assert_eq!(
            fs::read_to_string(dir.join(LEGACY_RUN_CONFIG)).unwrap(),
            "this is not an ini file\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn interrupted_temp_is_recovered_on_next_run() {
        let dir = temp_dir("interrupted");
        fs::write(dir.join(LEGACY_RUN_CONFIG), "[fefw]\noutput = 1080p\n").unwrap();
        fs::write(dir.join(format!(".{RUN_CONFIG}.migrate.tmp")), "partial").unwrap();
        let result = migrate_legacy_run_config(&dir).unwrap();
        assert_eq!(
            result,
            RunConfigMigration::Migrated {
                headers_rewritten: 1
            }
        );
        assert_eq!(
            fs::read_to_string(dir.join(RUN_CONFIG)).unwrap(),
            "[fortunesweave]\noutput = 1080p\n"
        );
        assert!(!dir.join(format!(".{RUN_CONFIG}.migrate.tmp")).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn header_with_trailing_comment_is_migrated() {
        let dir = temp_dir("header-comment");
        fs::write(
            dir.join(LEGACY_RUN_CONFIG),
            "[fefw] ; game settings\noutput = 1080p\n",
        )
        .unwrap();
        let result = migrate_legacy_run_config(&dir).unwrap();
        assert_eq!(
            result,
            RunConfigMigration::Migrated {
                headers_rewritten: 1
            }
        );
        assert_eq!(
            fs::read_to_string(dir.join(RUN_CONFIG)).unwrap(),
            "[fortunesweave] ; game settings\noutput = 1080p\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_legacy_is_noop_and_missing_sections_are_validated() {
        let dir = temp_dir("none");
        assert_eq!(
            migrate_legacy_run_config(&dir).unwrap(),
            RunConfigMigration::NoLegacy
        );
        assert!(!dir.join(RUN_CONFIG).exists());
        fs::write(dir.join(LEGACY_RUN_CONFIG), "").unwrap();
        assert_eq!(
            migrate_legacy_run_config(&dir).unwrap(),
            RunConfigMigration::Migrated {
                headers_rewritten: 0
            }
        );
        assert!(dir.join(RUN_CONFIG).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
