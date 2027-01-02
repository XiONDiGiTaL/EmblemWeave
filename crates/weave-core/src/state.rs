// SPDX-License-Identifier: GPL-3.0-only
//! Persisted migration state and the transaction journal.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::migration::MigrationError;

pub(crate) const STATE_SCHEMA: u32 = 1;
pub(crate) const JOURNAL_SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct AppliedMigration {
    pub(crate) id: String,
    pub(crate) version: u32,
    pub(crate) install_root: String,
    pub(crate) active_engine: String,
    pub(crate) legacy_engine: String,
    pub(crate) legacy_preserved: bool,
    pub(crate) previous_pointer: Option<String>,
    pub(crate) pointer_updated: bool,
    /// True when cleanup ran and removed every allowlisted legacy entry.
    #[serde(default)]
    pub(crate) cleanup_completed: bool,
    /// True when a real legacy engine was present before cleanup, so the
    /// launcher shows the one-time transition notice after cleanup succeeds.
    #[serde(default)]
    pub(crate) legacy_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct MigrationState {
    pub(crate) schema: u32,
    #[serde(default)]
    pub(crate) records: Vec<AppliedMigration>,
    /// One-time launcher notice pending after a successful migration.
    #[serde(default)]
    pub(crate) notice_pending: bool,
}

impl Default for MigrationState {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA,
            records: Vec::new(),
            notice_pending: false,
        }
    }
}

impl MigrationState {
    pub(crate) fn find(&self, id: &str, install_root: &str) -> Option<&AppliedMigration> {
        self.records
            .iter()
            .find(|record| record.id == id && record.install_root == install_root)
    }
}

/// The on-disk record of a migration that started. Its presence means a
/// previous launch stopped between validation, pointer replacement and state
/// commit. The legacy engine tree is never moved, so recovery only needs the
/// pointer bytes kept here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Journal {
    pub(crate) schema: u32,
    pub(crate) id: String,
    pub(crate) version: u32,
    pub(crate) install_root: String,
    pub(crate) active_engine: String,
    pub(crate) legacy_engine: String,
    pub(crate) pointer_path: String,
    pub(crate) pointer_was_present: bool,
    pub(crate) replaces_pointer: bool,
    /// Exact bytes of the previous engine.txt. JSON stores the small byte
    /// array directly so rollback does not depend on text decoding.
    pub(crate) previous_pointer: Option<Vec<u8>>,
}

pub(crate) fn load_state(path: &Path) -> Result<MigrationState, MigrationError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(MigrationState::default())
        }
        Err(error) => {
            return Err(MigrationError::Io {
                action: "reading migration state",
                path: path.to_path_buf(),
                source: error,
            })
        }
    };
    let state: MigrationState =
        serde_json::from_str(&text).map_err(|error| MigrationError::CorruptState {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    if state.schema != STATE_SCHEMA {
        return Err(MigrationError::UnsupportedStateSchema {
            path: path.to_path_buf(),
            found: state.schema,
            supported: STATE_SCHEMA,
        });
    }
    Ok(state)
}

pub(crate) fn encode_state(state: &MigrationState) -> Result<Vec<u8>, MigrationError> {
    let mut bytes =
        serde_json::to_vec_pretty(state).map_err(|error| MigrationError::Serialization {
            what: "migration state",
            reason: error.to_string(),
        })?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn load_journal(path: &Path) -> Result<Option<Journal>, MigrationError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(MigrationError::Io {
                action: "reading migration journal",
                path: path.to_path_buf(),
                source: error,
            })
        }
    };
    let journal: Journal =
        serde_json::from_str(&text).map_err(|error| MigrationError::CorruptJournal {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    if journal.schema != JOURNAL_SCHEMA {
        return Err(MigrationError::UnsupportedJournalSchema {
            path: path.to_path_buf(),
            found: journal.schema,
            supported: JOURNAL_SCHEMA,
        });
    }
    Ok(Some(journal))
}

pub(crate) fn encode_journal(journal: &Journal) -> Result<Vec<u8>, MigrationError> {
    let mut bytes =
        serde_json::to_vec_pretty(journal).map_err(|error| MigrationError::Serialization {
            what: "migration journal",
            reason: error.to_string(),
        })?;
    bytes.push(b'\n');
    Ok(bytes)
}
