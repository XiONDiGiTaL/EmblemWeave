// SPDX-License-Identifier: GPL-3.0-only
//! Authoritative inventory of the legacy `engine/fefw-recomp` installation.
//!
//! The migration never deletes a legacy directory as a whole. It recognizes a
//! real legacy engine only by files the retired engine shipped, then removes
//! only the allowlisted engine-owned entries below. User data, game copies,
//! run configurations and anything not named here stay where they are.

use std::path::Path;

/// Files that identify an installed legacy fefw-recomp engine. A folder that
/// only holds a transition marker, legal notice or user file is not an engine.
pub const LEGACY_ENGINE_MARKERS: &[&str] = &[
    "recomp/CMakeLists.txt",
    "runtime/CMakeLists.txt",
    "recomp/nxrecomp/__main__.py",
    "game-build/fefw/CMakeLists.txt",
    "game-build/release/fefw_build.py",
    "game-build/scripts/build_fefw.ps1",
    "game-build/fefw/build/release/fefw",
    "game-build/fefw/build/release/fefw.exe",
    "game-build/fefw/build/rtdll/fefw_rt.dll",
];

/// Top-level engine-owned directories and files from a released legacy engine
/// tree. Paths are relative to `engine/fefw-recomp`.
pub const OBSOLETE_ENGINE_ENTRIES: &[&str] = &[
    ".github",
    ".gitignore",
    "README.md",
    "README-LEGACY.txt",
    "SECURITY.md",
    "android-game",
    "docs",
    "game-build",
    "locales",
    "recomp",
    "reshade",
    "runtime",
    "shader_order.txt",
    "tools",
    "tools.lock",
    // Generated or copied legacy engine binaries at the checkout root.
    "fefw",
    "fefw.exe",
    "fefw.dll",
    "fefw.pdb",
    "fefw.map",
    "fefw_rt.dll",
    "fefw_rt.lib",
    "nxrt.log",
    "nxrt.log.prev",
];

/// Legacy work/cache folders that WeaveCore must not reuse. Unknown files and
/// the player-facing `work/play` folder are deliberately not listed.
pub const OBSOLETE_LEGACY_CACHES: &[&str] = &[
    "work/build",
    "work/shader_cache",
    "work/shaders",
    "work/bc7_cache",
    "work/logs",
];

/// Legal notices that must stay even after the obsolete engine files are gone.
pub const PRESERVED_LEGAL_NOTICES: &[&str] = &["LEGAL.md", "LICENSE"];

/// Whether `dir` contains a real legacy fefw-recomp engine tree.
pub fn legacy_engine_present(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    LEGACY_ENGINE_MARKERS
        .iter()
        .any(|marker| dir.join(marker).is_file())
}
