// SPDX-License-Identifier: GPL-3.0-only
//! Versioned, idempotent migration from the legacy `engine/fefw-recomp`
//! layout to `engine/weavecore`.
//!
//! The new WeaveCore tree is treated as a pre-staged payload supplied by the
//! release. The migration validates it completely before touching anything,
//! leaves the legacy tree untouched as a compatibility and rollback fallback,
//! and switches only the launcher's `engine.txt` pointer through a journaled
//! atomic replacement.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::fsutil;
use crate::identity::*;
use crate::inventory;
use crate::layout;
use crate::state::{self, AppliedMigration, Journal, MigrationState};

const MIGRATIONS_DIR: &str = "migrations";
const STATE_FILE: &str = "weavecore.json";
const DIAGNOSTIC_FILE: &str = "last-error.txt";
const PORTABLE_MARKER: &str = "portable.txt";
const LAUNCHER_DATA_DIR: &str = "EmblemWeave";
const UPDATE_CACHE_DIR: &str = "emblemweave-update";

/// Exact one-time notice shown near the Play button after an automatic
/// migration from a legacy installation.
pub const MIGRATION_SUCCESS_MESSAGE: &str = "EmblemWeave now uses its own WeaveCore engine. Your installation has been updated and obsolete engine files have been cleaned up.";

/// Paths used by one installation's engine-layout migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPaths {
    pub data_root: PathBuf,
    pub install_root: PathBuf,
    pub engine_parent: PathBuf,
    pub legacy_engine: PathBuf,
    pub target_engine: PathBuf,
    pub pointer_file: PathBuf,
    pub state_file: PathBuf,
    pub journal_file: PathBuf,
    pub pointer_backup_file: PathBuf,
    pub diagnostic_file: PathBuf,
}

impl MigrationPaths {
    pub fn new(data_root: impl Into<PathBuf>, install_root: impl Into<PathBuf>) -> Self {
        let data_root = data_root.into();
        let install_root = install_root.into();
        let engine_parent = install_root.join(ENGINE_PARENT_DIR);
        let migrations = data_root.join(MIGRATIONS_DIR);
        let fingerprint = path_fingerprint(&normalize_path(&install_root));
        Self {
            legacy_engine: engine_parent.join(LEGACY_ENGINE_DIR),
            target_engine: engine_parent.join(ENGINE_DIR),
            engine_parent,
            install_root,
            pointer_file: data_root.join(ENGINE_POINTER_FILE),
            state_file: migrations.join(STATE_FILE),
            journal_file: migrations.join(format!("weavecore.journal.{fingerprint}.json")),
            pointer_backup_file: migrations
                .join("backups")
                .join("engine-layout")
                .join(fingerprint)
                .join(ENGINE_POINTER_FILE),
            diagnostic_file: migrations.join(DIAGNOSTIC_FILE),
            data_root,
        }
    }
}

/// Details of a completed migration or recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub install_root: PathBuf,
    pub active_engine: PathBuf,
    /// True when the legacy engine was present before cleanup.
    pub legacy_detected: bool,
    /// True when user files, unknown files or legal notices remain in the
    /// legacy folder after cleanup.
    pub legacy_preserved: bool,
    /// True when every allowlisted obsolete engine entry is gone.
    pub legacy_cleaned: bool,
    /// Why obsolete engine cleanup could not finish, when it failed.
    pub cleanup_error: Option<String>,
    pub pointer_updated: bool,
    pub state_updated: bool,
    pub backup_file: Option<PathBuf>,
}

/// One-shot message for the launcher's Play-button area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherNotice {
    /// Automatic migration succeeded and obsolete engine files were removed.
    Migrated,
    /// Migration cannot finish safely without recovery action.
    ActionRequired { message: String, can_retry: bool },
}

struct StartupUi {
    notice: Option<LauncherNotice>,
    state_file: Option<PathBuf>,
}

static STARTUP_UI: Mutex<Option<StartupUi>> = Mutex::new(None);

fn set_startup_ui(notice: Option<LauncherNotice>, state_file: Option<PathBuf>) {
    *STARTUP_UI.lock().unwrap_or_else(|e| e.into_inner()) = Some(StartupUi {
        notice,
        state_file,
    });
}

/// Take the launcher notice once. A successful migration notice is marked as
/// shown in the persisted state before it is returned, so later launches do
/// not repeat it.
pub fn take_launcher_notice() -> Option<LauncherNotice> {
    let ui = STARTUP_UI
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()?;
    if matches!(ui.notice, Some(LauncherNotice::Migrated)) {
        if let Some(state_file) = ui.state_file.as_deref() {
            if let Ok(mut state) = state::load_state(state_file) {
                if state.notice_pending {
                    state.notice_pending = false;
                    if let Ok(bytes) = state::encode_state(&state) {
                        let _ = fsutil::atomic_write(state_file, &bytes);
                    }
                }
            }
        }
    }
    ui.notice
}

/// Retry the startup migration after a requested recovery action.
pub fn retry_launcher_migration() -> Result<StartupOutcome, MigrationError> {
    startup_migration()
}

/// Result of applying the engine-layout migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// The release has no `engine/weavecore` tree beside the launcher, so the
    /// old installation must be left exactly as it is.
    NoWeaveCoreInstalled,
    /// The requested migration version is already recorded and active.
    AlreadyCurrent,
    /// A non-legacy pointer chosen by the user is left alone.
    ExternalPointerPreserved { pointer: Option<String> },
    /// The layout changed now and allowlisted legacy engine files were removed.
    Migrated(MigrationReport),
    /// A journaled migration from an earlier launch was completed or rolled
    /// forward safely.
    Recovered(MigrationReport),
    /// An interrupted migration could not use its staged WeaveCore tree and
    /// the previous pointer was restored.
    RolledBack { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupSkip {
    ExternalEngine,
    PackagedAppImage,
    NoDataRoot,
    NoInstallRoot,
}

/// Result of the automatic startup check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupOutcome {
    Skipped(StartupSkip),
    Finished(MigrationOutcome),
}

/// Errors reported when the migration cannot proceed safely. A caller should
/// keep starting the launcher with the existing engine when one is present.
#[derive(Debug)]
pub enum MigrationError {
    InvalidEngine {
        engine: PathBuf,
        reason: String,
    },
    InvalidVersion {
        path: PathBuf,
        value: String,
    },
    RefuseDowngrade {
        legacy: PathBuf,
        target: PathBuf,
    },
    InvalidPointer {
        path: PathBuf,
        reason: String,
    },
    CorruptState {
        path: PathBuf,
        reason: String,
    },
    UnsupportedStateSchema {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    CorruptJournal {
        path: PathBuf,
        reason: String,
    },
    UnsupportedJournalSchema {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    UnsupportedJournalVersion {
        path: PathBuf,
        id: String,
        version: u32,
        supported: u32,
    },
    InterruptedMigrationConflict {
        path: PathBuf,
        install_root: String,
    },
    NewerMigrationApplied {
        install_root: String,
        version: u32,
    },
    Serialization {
        what: &'static str,
        reason: String,
    },
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    RollbackFailed {
        pointer: PathBuf,
        rollback: String,
        original: String,
    },
}

impl std::fmt::Display for MigrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidEngine { engine, reason } => {
                write!(f, "invalid WeaveCore engine at {}: {reason}", engine.display())
            }
            Self::InvalidVersion { path, value } => {
                write!(f, "invalid engine version {value:?} in {}", path.display())
            }
            Self::RefuseDowngrade { legacy, target } => write!(
                f,
                "refusing to replace newer or versioned engine {} with an older or unstamped WeaveCore engine {}",
                legacy.display(),
                target.display()
            ),
            Self::InvalidPointer { path, reason } => {
                write!(f, "engine pointer {} is not usable: {reason}", path.display())
            }
            Self::CorruptState { path, reason } => {
                write!(f, "migration state {} is corrupt: {reason}", path.display())
            }
            Self::UnsupportedStateSchema {
                path,
                found,
                supported,
            } => write!(
                f,
                "migration state {} uses schema {found}, but this build supports {supported}",
                path.display()
            ),
            Self::CorruptJournal { path, reason } => {
                write!(f, "migration journal {} is corrupt: {reason}", path.display())
            }
            Self::UnsupportedJournalSchema {
                path,
                found,
                supported,
            } => write!(
                f,
                "migration journal {} uses schema {found}, but this build supports {supported}",
                path.display()
            ),
            Self::UnsupportedJournalVersion {
                path,
                id,
                version,
                supported,
            } => write!(
                f,
                "migration journal {} records {id} version {version}, newer than supported {supported}",
                path.display()
            ),
            Self::InterruptedMigrationConflict {
                path,
                install_root,
            } => write!(
                f,
                "a pending migration in {} belongs to installation {install_root}, not this launcher",
                path.display()
            ),
            Self::NewerMigrationApplied {
                install_root,
                version,
            } => write!(
                f,
                "installation {install_root} already records a newer migration version ({version})"
            ),
            Self::Serialization { what, reason } => {
                write!(f, "could not encode {what}: {reason}")
            }
            Self::Io {
                action,
                path,
                source,
            } => write!(f, "{action} at {}: {source}", path.display()),
            Self::RollbackFailed {
                pointer,
                rollback,
                original,
            } => write!(
                f,
                "rollback of {} failed ({rollback}) after: {original}",
                pointer.display()
            ),
        }
    }
}

impl std::error::Error for MigrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Faults {
    fail_pointer_replace: bool,
    fail_state_write: bool,
    fail_cleanup: bool,
}

impl Faults {
    fn injected(action: &'static str, path: &Path) -> MigrationError {
        MigrationError::Io {
            action,
            path: path.to_path_buf(),
            source: io::Error::other("injected migration failure"),
        }
    }
}

/// Apply the current engine-layout migration to `paths`.
///
/// The function is idempotent: a completed installation returns
/// [`MigrationOutcome::AlreadyCurrent`] without writing anything.
pub fn apply_migration(paths: &MigrationPaths) -> Result<MigrationOutcome, MigrationError> {
    apply_inner(paths, Faults::default())
}

fn apply_inner(paths: &MigrationPaths, faults: Faults) -> Result<MigrationOutcome, MigrationError> {
    let install_key = normalize_path(&paths.install_root);

    let existing_journal = state::load_journal(&paths.journal_file)?;
    if let Some(journal) = &existing_journal {
        if journal.id != ENGINE_LAYOUT_MIGRATION_ID {
            return Err(MigrationError::CorruptJournal {
                path: paths.journal_file.clone(),
                reason: format!("journal is for migration {:?}", journal.id),
            });
        }
        if journal.version > ENGINE_LAYOUT_MIGRATION_VERSION {
            return Err(MigrationError::UnsupportedJournalVersion {
                path: paths.journal_file.clone(),
                id: journal.id.clone(),
                version: journal.version,
                supported: ENGINE_LAYOUT_MIGRATION_VERSION,
            });
        }
        if journal.version != ENGINE_LAYOUT_MIGRATION_VERSION {
            return Err(MigrationError::CorruptJournal {
                path: paths.journal_file.clone(),
                reason: format!("journal uses unsupported version {}", journal.version),
            });
        }
        if journal.install_root != install_key {
            return Err(MigrationError::InterruptedMigrationConflict {
                path: paths.journal_file.clone(),
                install_root: journal.install_root.clone(),
            });
        }
    }

    let target_validation = if paths.target_engine.exists() {
        Some(layout::validate_target(&paths.target_engine))
    } else {
        None
    };

    match target_validation {
        None => {
            if let Some(journal) = existing_journal {
                let reason = "the staged WeaveCore engine directory is missing";
                rollback_interrupted(paths, &journal)?;
                return Ok(MigrationOutcome::RolledBack {
                    reason: reason.into(),
                });
            }
            return Ok(MigrationOutcome::NoWeaveCoreInstalled);
        }
        Some(Err(error)) => {
            if let Some(journal) = existing_journal {
                let reason = error.to_string();
                rollback_interrupted(paths, &journal)?;
                return Ok(MigrationOutcome::RolledBack { reason });
            }
            return Err(error);
        }
        Some(Ok(_)) => {}
    }

    if let Some(journal) = existing_journal {
        return recover_journal(paths, &install_key, journal, faults);
    }

    let state = state::load_state(&paths.state_file)?;
    if let Some(record) = state.find(ENGINE_LAYOUT_MIGRATION_ID, &install_key) {
        if record.version > ENGINE_LAYOUT_MIGRATION_VERSION {
            return Err(MigrationError::NewerMigrationApplied {
                install_root: install_key,
                version: record.version,
            });
        }
    }

    let pointer = read_pointer(paths)?;
    if let PointerKind::Other(bytes) = pointer {
        return Ok(MigrationOutcome::ExternalPointerPreserved {
            pointer: Some(String::from_utf8_lossy(&bytes).trim().to_string()),
        });
    }

    let legacy_exists = inventory::legacy_engine_present(&paths.legacy_engine);
    let pointer_is_target = matches!(pointer, PointerKind::Target);
    let needs_pointer_update = !pointer_is_target;
    if legacy_exists && needs_pointer_update {
        layout::ensure_not_downgrade(&paths.legacy_engine, &paths.target_engine)?;
    }

    let has_current_record = state
        .find(ENGINE_LAYOUT_MIGRATION_ID, &install_key)
        .is_some_and(|record| record.version == ENGINE_LAYOUT_MIGRATION_VERSION);
    if has_current_record && pointer_is_target {
        if state
            .find(ENGINE_LAYOUT_MIGRATION_ID, &install_key)
            .is_some_and(|record| record.cleanup_completed)
        {
            return Ok(MigrationOutcome::AlreadyCurrent);
        }
        // The layout commit succeeded earlier but cleanup was blocked or the
        // process stopped. Resume cleanup without changing the active engine.
        return finish_cleanup(
            paths,
            &install_key,
            state,
            false,
            None,
            false,
            faults.fail_cleanup,
        );
    }

    let (pointer_was_present, previous_pointer) = match pointer {
        PointerKind::Legacy(bytes) => (true, Some(bytes)),
        PointerKind::Target => (true, None),
        PointerKind::Missing => (false, None),
        PointerKind::Other(_) => unreachable!("external pointer returned above"),
    };
    let previous_pointer_text = previous_pointer
        .as_ref()
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string());

    let record = AppliedMigration {
        id: ENGINE_LAYOUT_MIGRATION_ID.into(),
        version: ENGINE_LAYOUT_MIGRATION_VERSION,
        install_root: install_key.clone(),
        active_engine: ENGINE_DIR.into(),
        legacy_engine: LEGACY_ENGINE_DIR.into(),
        legacy_preserved: false,
        previous_pointer: previous_pointer_text,
        pointer_updated: needs_pointer_update,
        cleanup_completed: false,
        legacy_installed: legacy_exists,
    };
    let mut new_state = state;
    upsert_record(&mut new_state, record);
    let encoded_state = state::encode_state(&new_state)?;

    let mut backup_file = None;
    if needs_pointer_update && pointer_was_present {
        let bytes = previous_pointer
            .as_deref()
            .ok_or_else(|| MigrationError::CorruptJournal {
                path: paths.journal_file.clone(),
                reason: "previous pointer bytes are missing".into(),
            })?;
        fsutil::write_backup_once(&paths.pointer_backup_file, bytes).map_err(|error| {
            MigrationError::Io {
                action: "writing engine pointer backup",
                path: paths.pointer_backup_file.clone(),
                source: error,
            }
        })?;
        backup_file = Some(paths.pointer_backup_file.clone());
    }

    let journal = Journal {
        schema: state::JOURNAL_SCHEMA,
        id: ENGINE_LAYOUT_MIGRATION_ID.into(),
        version: ENGINE_LAYOUT_MIGRATION_VERSION,
        install_root: install_key.clone(),
        active_engine: paths.target_engine.display().to_string(),
        legacy_engine: paths.legacy_engine.display().to_string(),
        pointer_path: paths.pointer_file.display().to_string(),
        pointer_was_present,
        replaces_pointer: needs_pointer_update,
        previous_pointer: previous_pointer.clone(),
    };
    let encoded_journal = state::encode_journal(&journal)?;
    fsutil::atomic_write(&paths.journal_file, &encoded_journal).map_err(|error| {
        MigrationError::Io {
            action: "writing migration journal",
            path: paths.journal_file.clone(),
            source: error,
        }
    })?;

    let mut pointer_changed = false;
    if needs_pointer_update {
        if faults.fail_pointer_replace {
            let _ = fsutil::remove_file_if_exists(&paths.journal_file);
            return Err(Faults::injected(
                "replacing engine pointer",
                &paths.pointer_file,
            ));
        }
        let content = paths.target_engine.display().to_string();
        if let Err(error) = fsutil::atomic_write(&paths.pointer_file, content.as_bytes()) {
            let _ = fsutil::remove_file_if_exists(&paths.journal_file);
            return Err(MigrationError::Io {
                action: "replacing engine pointer",
                path: paths.pointer_file.clone(),
                source: error,
            });
        }
        pointer_changed = true;
    }

    let state_write = if faults.fail_state_write {
        Err(io::Error::other("injected state write failure"))
    } else {
        fsutil::atomic_write(&paths.state_file, &encoded_state)
    };
    if let Err(error) = state_write {
        if pointer_changed {
            if let Err(rollback) = restore_previous_pointer(paths, &journal) {
                return Err(MigrationError::RollbackFailed {
                    pointer: paths.pointer_file.clone(),
                    rollback: rollback.to_string(),
                    original: format!("writing migration state: {error}"),
                });
            }
        }
        let _ = fsutil::remove_file_if_exists(&paths.journal_file);
        return Err(MigrationError::Io {
            action: "writing migration state",
            path: paths.state_file.clone(),
            source: error,
        });
    }

    let _ = fsutil::remove_file_if_exists(&paths.journal_file);
    finish_cleanup(
        paths,
        &install_key,
        new_state,
        pointer_changed,
        backup_file,
        false,
        faults.fail_cleanup,
    )
}

struct CleanupSummary {
    detected: bool,
    preserved: bool,
    error: Option<String>,
}

fn directory_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

fn remove_allowlisted_entry(root: &Path, relative: &str, errors: &mut Vec<String>) {
    if relative.is_empty() || relative.starts_with('/') || relative.contains('\\') {
        errors.push(format!("refusing unsafe cleanup path {relative:?}"));
        return;
    }
    let path = root.join(relative);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            errors.push(format!("reading {}: {error}", path.display()));
            return;
        }
    };
    if metadata.file_type().is_symlink() {
        // Never follow a link out of the legacy folder.
        errors.push(format!(
            "refusing to remove symbolic link in the legacy engine tree: {}",
            path.display()
        ));
        return;
    }
    let result = if metadata.is_dir() {
        fs::remove_dir_all(&path)
    } else {
        fs::remove_file(&path)
    };
    if let Err(error) = result {
        if error.kind() != io::ErrorKind::NotFound {
            errors.push(format!("removing {}: {error}", path.display()));
        }
    }
}

/// Remove only the explicit allowlist of obsolete engine files. Anything else
/// in the legacy folder (the player's `game/`, unknown files, legal notices)
/// is preserved.
fn cleanup_legacy_engine(paths: &MigrationPaths) -> CleanupSummary {
    let legacy = &paths.legacy_engine;
    let detected = inventory::legacy_engine_present(legacy);
    if !legacy.is_dir() {
        return CleanupSummary {
            detected: false,
            preserved: false,
            error: None,
        };
    }
    let mut errors = Vec::new();
    if detected {
        for entry in inventory::OBSOLETE_ENGINE_ENTRIES
            .iter()
            .chain(inventory::OBSOLETE_LEGACY_CACHES.iter())
        {
            remove_allowlisted_entry(legacy, entry, &mut errors);
        }
        // Remove the folder only when nothing that must be preserved is left.
        if !directory_has_entries(legacy) {
            let _ = fs::remove_dir(legacy);
        }
        if inventory::legacy_engine_present(legacy) {
            errors.push(
                "legacy engine markers remain after the allowlisted cleanup".to_string(),
            );
        }
    } else {
        // New packages carry only this transition marker in the legacy folder so
        // older launchers accept the archive. Remove that known marker; leave any
        // real user files in the folder untouched.
        let marker = legacy.join("README-LEGACY.txt");
        if marker.is_file() {
            if let Err(error) = fs::remove_file(&marker) {
                errors.push(format!("removing {}: {error}", marker.display()));
            } else if !directory_has_entries(legacy) {
                let _ = fs::remove_dir(legacy);
            }
        }
    }
    let preserved = legacy.is_dir() && directory_has_entries(legacy);
    CleanupSummary {
        detected,
        preserved,
        error: if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    }
}

/// Finish the staged cleanup after the layout pointer and state are committed.
/// A cleanup error leaves WeaveCore active and asks the launcher for recovery;
/// the original layout state and pointer backup stay intact.
fn finish_cleanup(
    paths: &MigrationPaths,
    install_key: &str,
    mut state: MigrationState,
    pointer_updated: bool,
    backup_file: Option<PathBuf>,
    recovered: bool,
    inject_cleanup_error: bool,
) -> Result<MigrationOutcome, MigrationError> {
    let legacy_installed = state
        .find(ENGINE_LAYOUT_MIGRATION_ID, install_key)
        .is_some_and(|record| record.legacy_installed)
        || inventory::legacy_engine_present(&paths.legacy_engine);
    let cleanup = if inject_cleanup_error {
        CleanupSummary {
            detected: inventory::legacy_engine_present(&paths.legacy_engine),
            preserved: paths.legacy_engine.is_dir() && directory_has_entries(&paths.legacy_engine),
            error: Some("injected cleanup failure".into()),
        }
    } else {
        cleanup_legacy_engine(paths)
    };
    let cleanup_ok = cleanup.error.is_none();
    if let Some(record) = state
        .records
        .iter_mut()
        .find(|record| record.id == ENGINE_LAYOUT_MIGRATION_ID && record.install_root == install_key)
    {
        record.cleanup_completed = cleanup_ok;
        record.legacy_preserved = cleanup.preserved;
        record.legacy_installed |= legacy_installed;
    }
    if cleanup_ok && legacy_installed && cleanup.detected {
        state.notice_pending = true;
    }
    let mut state_error = None;
    match state::encode_state(&state) {
        Ok(bytes) => {
            if let Err(error) = fsutil::atomic_write(&paths.state_file, &bytes) {
                state_error = Some(format!("writing migration state: {error}"));
            }
        }
        Err(error) => state_error = Some(format!("encoding migration state: {error}")),
    }
    let cleanup_error = cleanup.error.or(state_error);
    let report = MigrationReport {
        install_root: paths.install_root.clone(),
        active_engine: paths.target_engine.clone(),
        legacy_detected: legacy_installed,
        legacy_preserved: cleanup.preserved,
        legacy_cleaned: cleanup_ok,
        cleanup_error,
        pointer_updated,
        state_updated: true,
        backup_file,
    };
    if recovered {
        Ok(MigrationOutcome::Recovered(report))
    } else {
        Ok(MigrationOutcome::Migrated(report))
    }
}

fn recover_journal(
    paths: &MigrationPaths,
    install_key: &str,
    journal: Journal,
    faults: Faults,
) -> Result<MigrationOutcome, MigrationError> {
    let mut state = state::load_state(&paths.state_file)?;
    if let Some(record) = state.find(ENGINE_LAYOUT_MIGRATION_ID, install_key) {
        if record.version > ENGINE_LAYOUT_MIGRATION_VERSION {
            return Err(MigrationError::NewerMigrationApplied {
                install_root: install_key.to_string(),
                version: record.version,
            });
        }
    }

    let pointer = read_pointer(paths)?;
    if let PointerKind::Other(bytes) = pointer {
        let _ = fsutil::remove_file_if_exists(&paths.journal_file);
        return Ok(MigrationOutcome::ExternalPointerPreserved {
            pointer: Some(String::from_utf8_lossy(&bytes).trim().to_string()),
        });
    }

    if journal.replaces_pointer && journal.pointer_was_present && journal.previous_pointer.is_none()
    {
        return Err(MigrationError::CorruptJournal {
            path: paths.journal_file.clone(),
            reason: "journal says the pointer existed but has no previous bytes".into(),
        });
    }

    let mut backup_file = None;
    if journal.replaces_pointer && journal.pointer_was_present {
        if let Some(bytes) = journal.previous_pointer.as_deref() {
            fsutil::write_backup_once(&paths.pointer_backup_file, bytes).map_err(|error| {
                MigrationError::Io {
                    action: "writing engine pointer backup",
                    path: paths.pointer_backup_file.clone(),
                    source: error,
                }
            })?;
            backup_file = Some(paths.pointer_backup_file.clone());
        }
    }

    let previous_pointer_text = journal
        .previous_pointer
        .as_ref()
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string());
    let record = AppliedMigration {
        id: ENGINE_LAYOUT_MIGRATION_ID.into(),
        version: ENGINE_LAYOUT_MIGRATION_VERSION,
        install_root: install_key.to_string(),
        active_engine: ENGINE_DIR.into(),
        legacy_engine: LEGACY_ENGINE_DIR.into(),
        legacy_preserved: false,
        previous_pointer: previous_pointer_text,
        pointer_updated: journal.replaces_pointer,
        cleanup_completed: false,
        legacy_installed: inventory::legacy_engine_present(&paths.legacy_engine),
    };
    upsert_record(&mut state, record);
    let encoded_state = state::encode_state(&state)?;

    let mut pointer_changed = false;
    if journal.replaces_pointer && !matches!(pointer, PointerKind::Target) {
        if faults.fail_pointer_replace {
            return Err(Faults::injected(
                "replacing engine pointer",
                &paths.pointer_file,
            ));
        }
        let content = paths.target_engine.display().to_string();
        fsutil::atomic_write(&paths.pointer_file, content.as_bytes()).map_err(|error| {
            MigrationError::Io {
                action: "replacing engine pointer",
                path: paths.pointer_file.clone(),
                source: error,
            }
        })?;
        pointer_changed = true;
    }

    let state_write = if faults.fail_state_write {
        Err(io::Error::other("injected state write failure"))
    } else {
        fsutil::atomic_write(&paths.state_file, &encoded_state)
    };
    if let Err(error) = state_write {
        // A journal means this migration replaced the pointer (or was about
        // to replace it). Restore the original pointer even when recovery
        // found the pointer already switched, so state and pointer stay in
        // the same version after a failed commit.
        if journal.replaces_pointer {
            if let Err(rollback) = restore_previous_pointer(paths, &journal) {
                return Err(MigrationError::RollbackFailed {
                    pointer: paths.pointer_file.clone(),
                    rollback: rollback.to_string(),
                    original: format!("writing migration state: {error}"),
                });
            }
        }
        let _ = fsutil::remove_file_if_exists(&paths.journal_file);
        return Err(MigrationError::Io {
            action: "writing migration state",
            path: paths.state_file.clone(),
            source: error,
        });
    }

    let _ = fsutil::remove_file_if_exists(&paths.journal_file);
    finish_cleanup(
        paths,
        install_key,
        state,
        journal.replaces_pointer && pointer_changed,
        backup_file,
        true,
        faults.fail_cleanup,
    )
}

fn rollback_interrupted(paths: &MigrationPaths, journal: &Journal) -> Result<(), MigrationError> {
    let pointer = read_pointer(paths)?;
    match pointer {
        PointerKind::Other(_) => {}
        PointerKind::Legacy(_) => {}
        PointerKind::Target | PointerKind::Missing => {
            if journal.replaces_pointer {
                restore_previous_pointer(paths, journal).map_err(|error| MigrationError::Io {
                    action: "restoring engine pointer",
                    path: paths.pointer_file.clone(),
                    source: error,
                })?;
            }
        }
    }
    let _ = fsutil::remove_file_if_exists(&paths.journal_file);
    Ok(())
}

fn restore_previous_pointer(paths: &MigrationPaths, journal: &Journal) -> io::Result<()> {
    if !journal.replaces_pointer {
        return Ok(());
    }
    match (&journal.previous_pointer, journal.pointer_was_present) {
        (Some(bytes), _) => fsutil::atomic_write(&paths.pointer_file, bytes),
        (None, false) => {
            fsutil::remove_file_if_exists(&paths.pointer_file)?;
            Ok(())
        }
        (None, true) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "journal is missing the previous pointer bytes",
        )),
    }
}

fn upsert_record(state: &mut MigrationState, record: AppliedMigration) {
    state.schema = state::STATE_SCHEMA;
    if let Some(index) = state.records.iter().position(|existing| {
        existing.id == record.id && existing.install_root == record.install_root
    }) {
        state.records[index] = record;
    } else {
        state.records.push(record);
    }
    state.records.sort_by(|left, right| {
        (&left.id, &left.install_root).cmp(&(&right.id, &right.install_root))
    });
}

enum PointerKind {
    Missing,
    Legacy(Vec<u8>),
    Target,
    Other(Vec<u8>),
}

fn read_pointer(paths: &MigrationPaths) -> Result<PointerKind, MigrationError> {
    let bytes = match fs::read(&paths.pointer_file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(PointerKind::Missing),
        Err(error) => {
            return Err(MigrationError::InvalidPointer {
                path: paths.pointer_file.clone(),
                reason: error.to_string(),
            })
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(PointerKind::Other(bytes));
    }
    let candidate = Path::new(trimmed);
    if same_path(candidate, &paths.legacy_engine) {
        Ok(PointerKind::Legacy(bytes))
    } else if same_path(candidate, &paths.target_engine) {
        Ok(PointerKind::Target)
    } else {
        Ok(PointerKind::Other(bytes))
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn normalize_path(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn path_fingerprint(normalized_path: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized_path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Run the automatic startup check against this process's executable,
/// working directory, environment and platform.
///
/// Errors are also written to `migrations/last-error.txt` in the launcher data
/// folder, so a GUI start without a console still leaves a diagnostic.
pub fn startup_migration() -> Result<StartupOutcome, MigrationError> {
    set_startup_ui(None, None);
    let exe = std::env::current_exe().map_err(|error| {
        let error = MigrationError::Io {
            action: "locating the launcher executable",
            path: PathBuf::from("current_exe"),
            source: error,
        };
        set_startup_ui(
            Some(LauncherNotice::ActionRequired {
                message: format!("EmblemWeave could not check the engine installation: {error}"),
                can_retry: true,
            }),
            None,
        );
        error
    })?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let env = |key: &str| std::env::var(key).ok();
    let cache = std::env::temp_dir().join(UPDATE_CACHE_DIR);
    run_startup_migration_at_with_cache(&exe, &cwd, &env, cfg!(windows), Some(&cache))
}

#[cfg(test)]
fn run_startup_migration_at(
    exe: &Path,
    cwd: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    windows: bool,
) -> Result<StartupOutcome, MigrationError> {
    let cache = std::env::temp_dir().join(UPDATE_CACHE_DIR);
    run_startup_migration_at_with_cache(exe, cwd, env, windows, Some(&cache))
}

fn run_startup_migration_at_with_cache(
    exe: &Path,
    cwd: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    windows: bool,
    cache_root: Option<&Path>,
) -> Result<StartupOutcome, MigrationError> {
    if env("EW_ENGINE").is_some_and(|value| !value.trim().is_empty()) {
        set_startup_ui(None, None);
        return Ok(StartupOutcome::Skipped(StartupSkip::ExternalEngine));
    }
    if packaged_appdir_root(exe).is_some() {
        set_startup_ui(None, None);
        return Ok(StartupOutcome::Skipped(StartupSkip::PackagedAppImage));
    }
    let Some(install_root) = find_install_root(exe, cwd) else {
        set_startup_ui(None, None);
        return Ok(StartupOutcome::Skipped(StartupSkip::NoInstallRoot));
    };
    if let Some(cache_root) = cache_root {
        // Older published launchers copy only release/engine/fefw-recomp and
        // top-level non-engine folders. The WeaveCore tree stays in their
        // unpacked update cache until the next launch; adopt it before that
        // cache is cleaned or the stale pointer would block the new engine.
        let _ = adopt_cached_weavecore(&install_root, cache_root);
    }
    let exe_dir = exe.parent();
    let Some(data_root) = data_root_from(env, exe_dir, windows) else {
        set_startup_ui(None, None);
        return Ok(StartupOutcome::Skipped(StartupSkip::NoDataRoot));
    };
    let primary_paths = MigrationPaths::new(&data_root, &install_root);
    let (paths, result) = match apply_and_log(&primary_paths) {
        Ok(outcome) => (primary_paths.clone(), Ok(outcome)),
        Err(primary_error) => {
            // A fresh unpacked copy has no portable marker yet. The launcher
            // adopts portable storage on first run when its profile folder is
            // absent. If the folder beside the executable is not writable,
            // the launch cannot adopt it and will use the profile instead.
            let predicted_adoption = !env("RECOMPLAUNCHER_DATA")
                .is_some_and(|value| !value.trim().is_empty())
                && exe_dir
                    .is_some_and(|dir| data_root == dir.join("data") && !has_portable_marker(dir));
            let mut fallback_result = None;
            if matches!(primary_error, MigrationError::Io { .. }) && predicted_adoption {
                if let Some(profile) = profile_data_root_from(env, windows) {
                    if profile != data_root {
                        let fallback_paths = MigrationPaths::new(profile, &install_root);
                        let outcome = apply_and_log(&fallback_paths);
                        fallback_result = Some((fallback_paths, outcome));
                    }
                }
            }
            match fallback_result {
                Some((fallback_paths, outcome)) => (fallback_paths, outcome),
                None => (primary_paths, Err(primary_error)),
            }
        }
    };
    let notice = launcher_notice_for(&paths, &result);
    set_startup_ui(notice, Some(paths.state_file));
    match result {
        Ok(outcome) => Ok(StartupOutcome::Finished(outcome)),
        Err(error) => Err(error),
    }
}

fn launcher_notice_for(
    paths: &MigrationPaths,
    result: &Result<MigrationOutcome, MigrationError>,
) -> Option<LauncherNotice> {
    match result {
        Err(error) => Some(LauncherNotice::ActionRequired {
            message: format!("EmblemWeave could not finish updating its engine: {error}"),
            can_retry: true,
        }),
        Ok(MigrationOutcome::AlreadyCurrent) => {
            let pending = state::load_state(&paths.state_file)
                .map(|state| state.notice_pending)
                .unwrap_or(false);
            pending.then_some(LauncherNotice::Migrated)
        }
        Ok(MigrationOutcome::ExternalPointerPreserved { .. }) => None,
        Ok(MigrationOutcome::RolledBack { reason }) => Some(LauncherNotice::ActionRequired {
            message: format!(
                "EmblemWeave could not finish updating its engine. The legacy engine files were left in place. Recovery: {reason}"
            ),
            can_retry: true,
        }),
        Ok(MigrationOutcome::NoWeaveCoreInstalled) => {
            if inventory::legacy_engine_present(&paths.legacy_engine) {
                Some(LauncherNotice::ActionRequired {
                    message: "This installation contains legacy engine files, but WeaveCore is missing. EmblemWeave will not start the old engine. Your saves, mods, settings, controller profiles and game paths will be kept; after WeaveCore starts, the obsolete old engine files will be cleaned up. Install the latest EmblemWeave update or choose Engine setup, then Retry migration.".into(),
                    can_retry: true,
                })
            } else {
                None
            }
        }
        Ok(MigrationOutcome::Migrated(report)) | Ok(MigrationOutcome::Recovered(report)) => {
            if let Some(error) = &report.cleanup_error {
                Some(LauncherNotice::ActionRequired {
                    message: format!(
                        "WeaveCore is active, but obsolete engine files could not be removed: {error}. Close programs that use these files and choose Retry migration. Your saves, mods and settings are kept."
                    ),
                    can_retry: true,
                })
            } else if report.legacy_detected {
                Some(LauncherNotice::Migrated)
            } else {
                None
            }
        }
    }
}

fn copy_dir_safe(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let target = destination.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_safe(&entry.path(), &target)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Adopt `engine/weavecore` from the old launcher's unpacked update cache.
fn adopt_cached_weavecore(install_root: &Path, cache_root: &Path) -> bool {
    let target = install_root.join(ENGINE_PARENT_DIR).join(ENGINE_DIR);
    if target.exists() {
        return false;
    }
    let unpacked = cache_root.join("unpacked");
    let mut candidates = Vec::new();
    for root in [Some(unpacked.clone()), Some(cache_root.to_path_buf())]
        .into_iter()
        .flatten()
    {
        let direct = root.join(ENGINE_PARENT_DIR).join(ENGINE_DIR);
        if direct.is_dir() {
            candidates.push(direct);
        }
    }
    if let Ok(entries) = fs::read_dir(&unpacked) {
        let mut release_dirs: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
            .map(|entry| entry.path().join(ENGINE_PARENT_DIR).join(ENGINE_DIR))
            .filter(|candidate| candidate.is_dir())
            .collect();
        release_dirs.sort();
        release_dirs.reverse();
        candidates.extend(release_dirs);
    }
    let engine_dir = install_root.join(ENGINE_PARENT_DIR);
    if fs::create_dir_all(&engine_dir).is_err() {
        return false;
    }
    for candidate in candidates {
        if layout::validate_target(&candidate).is_err() {
            continue;
        }
        // Prefer a rename (fast and atomic when the cache and install share a
        // volume), then fall back to a staged copy.
        if fs::rename(&candidate, &target).is_ok() {
            return layout::validate_target(&target).is_ok();
        }
        let staging = engine_dir.join(format!(".weavecore.adopt.{}", std::process::id()));
        let _ = fs::remove_dir_all(&staging);
        let copied = copy_dir_safe(&candidate, &staging)
            .and_then(|_| fs::rename(&staging, &target));
        if copied.is_err() {
            let _ = fs::remove_dir_all(&staging);
            continue;
        }
        if layout::validate_target(&target).is_ok() {
            return true;
        }
        let _ = fs::remove_dir_all(&target);
    }
    false
}

fn apply_and_log(paths: &MigrationPaths) -> Result<MigrationOutcome, MigrationError> {
    match apply_migration(paths) {
        Ok(outcome) => {
            let _ = fsutil::remove_file_if_exists(&paths.diagnostic_file);
            Ok(outcome)
        }
        Err(error) => {
            let _ = fsutil::atomic_write(&paths.diagnostic_file, format!("{error}\n").as_bytes());
            Err(error)
        }
    }
}

fn data_root_from(
    env: &dyn Fn(&str) -> Option<String>,
    exe_dir: Option<&Path>,
    windows: bool,
) -> Option<PathBuf> {
    if let Some(dir) = env("RECOMPLAUNCHER_DATA").filter(|value| !value.trim().is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = exe_dir {
        if has_portable_marker(dir) {
            return Some(dir.join("data"));
        }
    }
    let profile = profile_data_root_from(env, windows)?;
    // Match the launcher's first-run adoption: a fresh copy with no profile
    // folder yet keeps its data beside the executable.
    if let Some(dir) = exe_dir {
        if !profile.exists() {
            return Some(dir.join("data"));
        }
    }
    Some(profile)
}

fn profile_data_root_from(env: &dyn Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    if windows {
        return env("APPDATA")
            .filter(|value| !value.is_empty())
            .map(|value| PathBuf::from(value).join(LAUNCHER_DATA_DIR));
    }
    env("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join(LAUNCHER_DATA_DIR))
        .or_else(|| {
            env("HOME")
                .filter(|value| !value.is_empty())
                .map(|value| PathBuf::from(value).join(".config").join(LAUNCHER_DATA_DIR))
        })
}

fn has_portable_marker(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case(PORTABLE_MARKER)
    })
}

/// Mirrors the launcher's unpacked AppImage package check. That package is
/// mounted read-only and its mount path changes every start, so a pointer in
/// the user profile must not be rewritten to point inside it.
fn packaged_appdir_root(exe: &Path) -> Option<PathBuf> {
    let exe_dir = exe.parent()?;
    if exe_dir.file_name()? != "bin" {
        return None;
    }
    let usr = exe_dir.parent()?;
    if usr.file_name()? != "usr" {
        return None;
    }
    let root = usr.parent()?;
    (root.join("AppRun").is_file() && root.join("recomplauncher.json").is_file())
        .then(|| root.to_path_buf())
}

fn has_engine_layout(install: &Path) -> bool {
    let engine = install.join(ENGINE_PARENT_DIR);
    engine.join(ENGINE_DIR).is_dir() || engine.join(LEGACY_ENGINE_DIR).is_dir()
}

fn find_install_root(exe: &Path, cwd: &Path) -> Option<PathBuf> {
    for start in [exe, cwd] {
        for ancestor in start.ancestors() {
            if has_engine_layout(ancestor) {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_engine(root: &Path, version: &str) {
        for marker in layout::REQUIRED_ENGINE_MARKERS
            .into_iter()
            .chain(std::iter::once("game-build/weavecore/CMakeLists.txt"))
        {
            let path = root.join(marker);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "marker\n").unwrap();
        }
        fs::write(root.join(ENGINE_VERSION_FILE), version).unwrap();
    }

    fn fixture() -> (tempfile::TempDir, MigrationPaths) {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("EmblemWeave");
        let data = dir.path().join("data");
        write_engine(&install.join("engine/weavecore"), "1.0.0");
        write_engine(&install.join("engine/fefw-recomp"), "0.9.0");
        fs::create_dir_all(&data).unwrap();
        (dir, MigrationPaths::new(&data, &install))
    }

    #[test]
    fn data_root_prefers_launcher_then_portable_then_profile() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Portable.TXT"), b"").unwrap();
        let env = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(candidate, _)| candidate == key)
                    .map(|(_, value)| value.clone())
            }
        };

        let with_launcher = env(&[
            ("RECOMPLAUNCHER_DATA", "/launcher/data"),
            ("HOME", "/home/user"),
        ]);
        assert_eq!(
            data_root_from(&with_launcher, Some(dir.path()), false),
            Some(PathBuf::from("/launcher/data"))
        );

        let portable = env(&[("HOME", "/home/user")]);
        assert_eq!(
            data_root_from(&portable, Some(dir.path()), false),
            Some(dir.path().join("data"))
        );

        let linux = env(&[("XDG_CONFIG_HOME", "/xdg")]);
        assert_eq!(
            data_root_from(&linux, None, false),
            Some(PathBuf::from("/xdg/EmblemWeave"))
        );
        let windows = env(&[("APPDATA", "/roaming")]);
        assert_eq!(
            data_root_from(&windows, None, true),
            Some(PathBuf::from("/roaming/EmblemWeave"))
        );

        // Fresh copy with no profile folder predicts the launcher's first-run
        // portable data folder; once the profile exists, it uses the profile.
        let fresh = tempfile::tempdir().unwrap();
        let profile_root = fresh.path().join("profile");
        let profile_text = profile_root.to_str().unwrap().to_string();
        let fresh_env = {
            let profile_text = profile_text.clone();
            move |key: &str| (key == "XDG_CONFIG_HOME").then(|| profile_text.clone())
        };
        let exe_dir = fresh.path().join("unpacked");
        fs::create_dir_all(&exe_dir).unwrap();
        assert_eq!(
            data_root_from(&fresh_env, Some(&exe_dir), false),
            Some(exe_dir.join("data"))
        );
        fs::create_dir_all(profile_root.join("EmblemWeave")).unwrap();
        assert_eq!(
            data_root_from(&fresh_env, Some(&exe_dir), false),
            Some(profile_root.join("EmblemWeave"))
        );
    }

    #[test]
    fn failed_pointer_replacement_leaves_pointer_and_no_state() {
        let (_dir, paths) = fixture();
        fs::write(
            &paths.pointer_file,
            paths.legacy_engine.display().to_string(),
        )
        .unwrap();

        let result = apply_inner(
            &paths,
            Faults {
                fail_pointer_replace: true,
                ..Faults::default()
            },
        );
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(&paths.pointer_file).unwrap(),
            paths.legacy_engine.display().to_string()
        );
        assert!(!paths.state_file.exists());
        assert!(!paths.journal_file.exists());
        assert!(paths.legacy_engine.is_dir());
    }

    #[test]
    fn failed_state_write_rolls_back_pointer() {
        let (_dir, paths) = fixture();
        let legacy_pointer = paths.legacy_engine.display().to_string();
        fs::write(&paths.pointer_file, &legacy_pointer).unwrap();

        let result = apply_inner(
            &paths,
            Faults {
                fail_state_write: true,
                ..Faults::default()
            },
        );
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(&paths.pointer_file).unwrap(),
            legacy_pointer
        );
        assert!(!paths.state_file.exists());
        assert!(!paths.journal_file.exists());
        assert!(paths.legacy_engine.is_dir());
        assert!(paths.target_engine.is_dir());
        assert_eq!(
            fs::read_to_string(&paths.pointer_backup_file).unwrap(),
            legacy_pointer
        );
    }

    #[test]
    fn interrupted_migration_after_journal_completes() {
        let (dir, paths) = fixture();
        fs::create_dir_all(paths.journal_file.parent().unwrap()).unwrap();
        let legacy_pointer = paths.legacy_engine.display().to_string();
        fs::write(&paths.pointer_file, &legacy_pointer).unwrap();
        let install_key = normalize_path(&paths.install_root);
        let journal = Journal {
            schema: state::JOURNAL_SCHEMA,
            id: ENGINE_LAYOUT_MIGRATION_ID.into(),
            version: ENGINE_LAYOUT_MIGRATION_VERSION,
            install_root: install_key.clone(),
            active_engine: paths.target_engine.display().to_string(),
            legacy_engine: paths.legacy_engine.display().to_string(),
            pointer_path: paths.pointer_file.display().to_string(),
            pointer_was_present: true,
            replaces_pointer: true,
            previous_pointer: Some(legacy_pointer.as_bytes().to_vec()),
        };
        fsutil::atomic_write(
            &paths.journal_file,
            &state::encode_journal(&journal).unwrap(),
        )
        .unwrap();

        let outcome = apply_migration(&paths).unwrap();
        assert!(matches!(outcome, MigrationOutcome::Recovered(_)));
        assert_eq!(
            fs::read_to_string(&paths.pointer_file).unwrap(),
            paths.target_engine.display().to_string()
        );
        assert!(!paths.journal_file.exists());
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap();
        assert_eq!(state["records"][0]["install_root"], install_key);
        // The fixture's TempDir must stay alive while the test runs.
        drop(dir);
    }

    #[test]
    fn recovery_state_write_failure_restores_pointer_when_already_target() {
        let (_dir, paths) = fixture();
        fs::create_dir_all(paths.journal_file.parent().unwrap()).unwrap();
        let legacy_pointer = paths.legacy_engine.display().to_string();
        fs::write(
            &paths.pointer_file,
            paths.target_engine.display().to_string(),
        )
        .unwrap();
        let journal = Journal {
            schema: state::JOURNAL_SCHEMA,
            id: ENGINE_LAYOUT_MIGRATION_ID.into(),
            version: ENGINE_LAYOUT_MIGRATION_VERSION,
            install_root: normalize_path(&paths.install_root),
            active_engine: paths.target_engine.display().to_string(),
            legacy_engine: paths.legacy_engine.display().to_string(),
            pointer_path: paths.pointer_file.display().to_string(),
            pointer_was_present: true,
            replaces_pointer: true,
            previous_pointer: Some(legacy_pointer.as_bytes().to_vec()),
        };
        fsutil::atomic_write(
            &paths.journal_file,
            &state::encode_journal(&journal).unwrap(),
        )
        .unwrap();

        let result = apply_inner(
            &paths,
            Faults {
                fail_state_write: true,
                ..Faults::default()
            },
        );
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(&paths.pointer_file).unwrap(),
            legacy_pointer
        );
        assert!(!paths.state_file.exists());
        assert!(!paths.journal_file.exists());
    }

    #[test]
    fn interrupted_migration_with_corrupt_target_restores_pointer() {
        let (_dir, paths) = fixture();
        fs::create_dir_all(paths.journal_file.parent().unwrap()).unwrap();
        let legacy_pointer = paths.legacy_engine.display().to_string();
        fs::write(
            &paths.pointer_file,
            paths.target_engine.display().to_string(),
        )
        .unwrap();
        let journal = Journal {
            schema: state::JOURNAL_SCHEMA,
            id: ENGINE_LAYOUT_MIGRATION_ID.into(),
            version: ENGINE_LAYOUT_MIGRATION_VERSION,
            install_root: normalize_path(&paths.install_root),
            active_engine: paths.target_engine.display().to_string(),
            legacy_engine: paths.legacy_engine.display().to_string(),
            pointer_path: paths.pointer_file.display().to_string(),
            pointer_was_present: true,
            replaces_pointer: true,
            previous_pointer: Some(legacy_pointer.as_bytes().to_vec()),
        };
        fsutil::atomic_write(
            &paths.journal_file,
            &state::encode_journal(&journal).unwrap(),
        )
        .unwrap();
        fs::remove_file(paths.target_engine.join("runtime/CMakeLists.txt")).unwrap();

        let outcome = apply_migration(&paths).unwrap();
        assert!(matches!(outcome, MigrationOutcome::RolledBack { .. }));
        assert_eq!(
            fs::read_to_string(&paths.pointer_file).unwrap(),
            legacy_pointer
        );
        assert!(!paths.journal_file.exists());
        assert!(!paths.state_file.exists());
        assert!(paths.legacy_engine.is_dir());
    }

    static STARTUP_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn cleanup_failure_keeps_weavecore_active_and_next_run_finishes() {
        let (_dir, paths) = fixture();
        let legacy_pointer = paths.legacy_engine.display().to_string();
        fs::write(&paths.pointer_file, &legacy_pointer).unwrap();
        let outcome = apply_inner(
            &paths,
            Faults {
                fail_cleanup: true,
                ..Faults::default()
            },
        )
        .unwrap();
        let MigrationOutcome::Migrated(report) = outcome else {
            panic!("expected migrated outcome, got {outcome:?}");
        };
        assert!(report.pointer_updated);
        assert!(report.legacy_detected);
        assert!(!report.legacy_cleaned);
        assert!(report.cleanup_error.is_some());
        assert_eq!(
            fs::read_to_string(&paths.pointer_file).unwrap(),
            paths.target_engine.display().to_string()
        );
        assert!(paths.legacy_engine.join("recomp/CMakeLists.txt").is_file());
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap();
        assert_eq!(state["records"][0]["cleanup_completed"], false);
        assert_eq!(state["notice_pending"], false);

        let outcome = apply_migration(&paths).unwrap();
        let MigrationOutcome::Migrated(report) = outcome else {
            panic!("expected cleanup retry, got {outcome:?}");
        };
        assert!(!report.pointer_updated);
        assert!(report.legacy_detected);
        assert!(report.legacy_cleaned);
        assert!(report.cleanup_error.is_none());
        assert!(!paths.legacy_engine.join("recomp/CMakeLists.txt").exists());
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap();
        assert_eq!(state["records"][0]["cleanup_completed"], true);
        assert_eq!(state["notice_pending"], true);
        assert_eq!(
            apply_migration(&paths).unwrap(),
            MigrationOutcome::AlreadyCurrent
        );
    }

    #[test]
    fn startup_cache_adoption_and_one_time_notice_lifecycle() {
        let _guard = STARTUP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        // A clean install never shows a migration notice.
        let clean = tempfile::tempdir().unwrap();
        let clean_install = clean.path().join("EmblemWeave");
        write_engine(&clean_install.join("engine/weavecore"), "1.0.0");
        // A freshly extracted package carries only the transition marker.
        let clean_marker = clean_install.join("engine/fefw-recomp/README-LEGACY.txt");
        fs::create_dir_all(clean_marker.parent().unwrap()).unwrap();
        fs::write(&clean_marker, b"transition notice").unwrap();
        let clean_exe = clean_install.join("EmblemWeave");
        fs::write(&clean_exe, b"launcher").unwrap();
        let clean_data = clean.path().join("data");
        let clean_data_text = clean_data.display().to_string();
        let clean_env = {
            let data = clean_data_text.clone();
            move |key: &str| (key == "RECOMPLAUNCHER_DATA").then(|| data.clone())
        };
        let empty_cache = clean.path().join("empty-cache");
        let outcome = run_startup_migration_at_with_cache(
            &clean_exe,
            clean.path(),
            &clean_env,
            false,
            Some(&empty_cache),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            StartupOutcome::Finished(MigrationOutcome::Migrated(ref report)) if !report.legacy_detected
        ));
        assert_eq!(take_launcher_notice(), None);
        assert!(
            !clean_install.join("engine/fefw-recomp").exists(),
            "the package transition marker is removed on a clean install"
        );
        let clean_state: serde_json::Value =
            serde_json::from_slice(&fs::read(clean_data.join("migrations/weavecore.json")).unwrap())
                .unwrap();
        assert_eq!(clean_state["notice_pending"], false);

        // An old launcher leaves engine/weavecore in its update cache.
        let old = tempfile::tempdir().unwrap();
        let install = old.path().join("EmblemWeave");
        write_engine(&install.join("engine/fefw-recomp"), "0.9.0");
        let legacy = install.join("engine/fefw-recomp");
        let user_file = legacy.join("game/dump/custom.bin");
        fs::create_dir_all(user_file.parent().unwrap()).unwrap();
        fs::write(&user_file, b"keep-me").unwrap();
        fs::write(legacy.join("fefw.exe"), b"old-engine").unwrap();
        let cache = old.path().join("emblemweave-update");
        write_engine(
            &cache.join("unpacked/0.1.48/engine/weavecore"),
            "1.0.0",
        );
        let exe = install.join("EmblemWeave");
        fs::write(&exe, b"new-launcher").unwrap();
        let data = old.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let pointer_path = data.join("engine.txt");
        fs::write(&pointer_path, legacy.display().to_string()).unwrap();
        let data_text = data.display().to_string();
        let env = {
            let data = data_text.clone();
            move |key: &str| (key == "RECOMPLAUNCHER_DATA").then(|| data.clone())
        };
        let outcome =
            run_startup_migration_at_with_cache(&exe, old.path(), &env, false, Some(&cache))
                .unwrap();
        let StartupOutcome::Finished(MigrationOutcome::Migrated(report)) = outcome else {
            panic!("expected adopted migration, got {outcome:?}");
        };
        assert!(report.legacy_detected);
        assert!(report.legacy_cleaned);
        assert!(install.join("engine/weavecore/recomp/CMakeLists.txt").is_file());
        assert_eq!(
            Path::new(fs::read_to_string(&pointer_path).unwrap().trim()),
            install.join("engine").join("weavecore")
        );
        assert!(!legacy.join("fefw.exe").exists());
        assert_eq!(fs::read(&user_file).unwrap(), b"keep-me");
        assert_eq!(take_launcher_notice(), Some(LauncherNotice::Migrated));
        let state_path = data.join("migrations/weavecore.json");
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(state["notice_pending"], false);
        assert_eq!(state["records"][0]["cleanup_completed"], true);

        // The next launch is quiet and does not repeat the notice.
        let outcome =
            run_startup_migration_at_with_cache(&exe, old.path(), &env, false, Some(&cache))
                .unwrap();
        assert_eq!(
            outcome,
            StartupOutcome::Finished(MigrationOutcome::AlreadyCurrent)
        );
        assert_eq!(take_launcher_notice(), None);
        let state_after: serde_json::Value =
            serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(state_after["notice_pending"], false);

        // Legacy files without WeaveCore must block launch and ask for action.
        let broken = tempfile::tempdir().unwrap();
        let install = broken.path().join("EmblemWeave");
        write_engine(&install.join("engine/fefw-recomp"), "0.9.0");
        let exe = install.join("EmblemWeave");
        fs::write(&exe, b"new-launcher").unwrap();
        let data = broken.path().join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("engine.txt"),
            install
                .join("engine/fefw-recomp")
                .display()
                .to_string(),
        )
        .unwrap();
        let data_text = data.display().to_string();
        let env = {
            let data = data_text.clone();
            move |key: &str| (key == "RECOMPLAUNCHER_DATA").then(|| data.clone())
        };
        let outcome = run_startup_migration_at_with_cache(
            &exe,
            broken.path(),
            &env,
            false,
            Some(&empty_cache),
        )
        .unwrap();
        assert_eq!(
            outcome,
            StartupOutcome::Finished(MigrationOutcome::NoWeaveCoreInstalled)
        );
        assert!(matches!(
            take_launcher_notice(),
            Some(LauncherNotice::ActionRequired { can_retry: true, .. })
        ));
        assert!(install.join("engine/fefw-recomp/recomp/CMakeLists.txt").is_file());
    }

    #[test]
    fn fresh_unpacked_install_uses_predicted_first_run_portable_data_folder() {
        let _guard = STARTUP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("EmblemWeave");
        write_engine(&install.join("engine/weavecore"), "1.0.0");
        let exe = install.join("EmblemWeave");
        fs::write(&exe, b"launcher").unwrap();
        let profile_parent = dir.path().join("profile");
        let profile_text = profile_parent.to_str().unwrap().to_string();
        let env = {
            let profile_text = profile_text.clone();
            move |key: &str| (key == "XDG_CONFIG_HOME").then(|| profile_text.clone())
        };

        let outcome = run_startup_migration_at(&exe, dir.path(), &env, false).unwrap();
        assert!(matches!(
            outcome,
            StartupOutcome::Finished(MigrationOutcome::Migrated(_))
        ));
        let portable_pointer = install.join("data/engine.txt");
        assert_eq!(
            fs::read_to_string(&portable_pointer).unwrap(),
            install
                .join("engine")
                .join("weavecore")
                .display()
                .to_string()
        );
        // The launcher itself still writes the portable marker on first run.
        assert!(!install.join("portable.txt").exists());
        assert!(!profile_parent.exists());
    }

    #[test]
    fn first_run_falls_back_to_profile_when_portable_data_cannot_be_written() {
        let _guard = STARTUP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("EmblemWeave");
        write_engine(&install.join("engine/weavecore"), "1.0.0");
        fs::write(install.join("EmblemWeave"), b"launcher").unwrap();
        // A file named data blocks the portable folder and its marker write.
        fs::write(install.join("data"), b"not a directory").unwrap();
        let exe = install.join("EmblemWeave");
        let profile_parent = dir.path().join("profile");
        let profile_text = profile_parent.to_str().unwrap().to_string();
        let env = {
            let profile_text = profile_text.clone();
            move |key: &str| (key == "XDG_CONFIG_HOME").then(|| profile_text.clone())
        };

        let outcome = run_startup_migration_at(&exe, dir.path(), &env, false).unwrap();
        assert!(matches!(
            outcome,
            StartupOutcome::Finished(MigrationOutcome::Migrated(_))
        ));
        let profile_pointer = profile_parent.join("EmblemWeave/engine.txt");
        assert_eq!(
            fs::read_to_string(profile_pointer).unwrap(),
            install
                .join("engine")
                .join("weavecore")
                .display()
                .to_string()
        );
    }

    #[test]
    fn migration_is_skipped_for_external_engine_or_packaged_appdir() {
        let _guard = STARTUP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("EmblemWeave");
        fs::write(&exe, b"launcher").unwrap();
        let env = |key: &str| match key {
            "EW_ENGINE" => Some("/external/engine".into()),
            "APPDATA" => Some("/roaming".into()),
            _ => None,
        };
        assert_eq!(
            run_startup_migration_at(&exe, dir.path(), &env, true).unwrap(),
            StartupOutcome::Skipped(StartupSkip::ExternalEngine)
        );

        let appdir = dir.path().join("AppDir");
        fs::create_dir_all(appdir.join("usr/bin")).unwrap();
        fs::write(appdir.join("AppRun"), b"").unwrap();
        fs::write(appdir.join("recomplauncher.json"), b"{}").unwrap();
        let exe = appdir.join("usr/bin/EmblemWeave");
        fs::write(&exe, b"launcher").unwrap();
        let env = |key: &str| match key {
            "HOME" => Some("/home/user".into()),
            _ => None,
        };
        assert_eq!(
            run_startup_migration_at(&exe, dir.path(), &env, false).unwrap(),
            StartupOutcome::Skipped(StartupSkip::PackagedAppImage)
        );
    }
}
