// SPDX-License-Identifier: GPL-3.0-only
//! Shared core for EmblemWeave: engine identity, layout validation, and the
//! idempotent WeaveCore layout migration with staged legacy-engine cleanup.

pub mod fsutil;
pub mod identity;
pub mod inventory;
pub mod layout;
pub mod migration;
pub mod state;

pub use identity::{
    ENGINE_DIR, ENGINE_LAYOUT_MIGRATION_ID, ENGINE_LAYOUT_MIGRATION_VERSION, ENGINE_PARENT_DIR,
    ENGINE_VERSION_FILE, LEGACY_ENGINE_DIR,
};
pub use migration::{
    apply_migration, retry_launcher_migration, startup_migration, take_launcher_notice,
    LauncherNotice, MigrationError, MigrationOutcome, MigrationPaths, MigrationReport,
    StartupOutcome, StartupSkip, MIGRATION_SUCCESS_MESSAGE,
};
