//! Shared cheat-file ownership for the EmblemWeave launcher and the native
//! engine.
//!
//! The launcher and engine exchange four small text files in the game's
//! `cheats/` folder: `units.txt`, `unit-config.txt`, `suspend.txt` and
//! `units-meta.txt`, plus the `units-scan.txt` request marker. Every read and
//! every write goes through [`file`], which holds the sidecar `<file>.lock`
//! while the file is read, merged or atomically replaced. Callers never open
//! these files directly. The C++ runtime implements the same contract in
//! `runtime/src/cheat_files.cpp`.

pub mod file;
pub mod meta;
pub mod scan_request;
pub mod shared;
pub mod suspend;
pub mod unit_config;
