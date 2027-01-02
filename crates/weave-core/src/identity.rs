// SPDX-License-Identifier: GPL-3.0-only
//! Stable names for the WeaveCore engine and the legacy layout it replaces.
//!
//! These constants are the single source of truth for the migration layer.
//! Compatibility-sensitive runtime file names are deliberately not renamed by
//! the layout migration; the legacy engine directory stays in place as the
//! fallback until a later, separately versioned cleanup migration.

/// Public engine identity.
pub const ENGINE_NAME: &str = "WeaveCore";

/// Name used by the engine before the WeaveCore transition.
pub const LEGACY_ENGINE_NAME: &str = "fefw-recomp";

/// Directory under the installation root that holds engine checkouts.
pub const ENGINE_PARENT_DIR: &str = "engine";

/// Current engine source directory name.
pub const ENGINE_DIR: &str = "weavecore";

/// Legacy engine source directory name.
pub const LEGACY_ENGINE_DIR: &str = "fefw-recomp";

/// Optional version stamp at the root of an engine checkout.
pub const ENGINE_VERSION_FILE: &str = "engine-version.txt";

/// File in the launcher data folder that remembers the active engine.
pub const ENGINE_POINTER_FILE: &str = "engine.txt";

/// Planned Windows runtime library name.
pub const WINDOWS_RUNTIME_LIBRARY: &str = "weavecore.dll";

/// Planned Linux runtime library name.
pub const LINUX_RUNTIME_LIBRARY: &str = "libweavecore.so";

/// Identifier of the first versioned layout migration.
pub const ENGINE_LAYOUT_MIGRATION_ID: &str = "engine-layout";

/// Version of the layout migration implemented in this crate.
pub const ENGINE_LAYOUT_MIGRATION_VERSION: u32 = 1;
