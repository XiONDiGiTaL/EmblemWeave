//! EmblemWeave desktop launcher entry point (Windows and Linux).
//!
//! The launcher code lives in the library target (`lib.rs`) so the Android
//! port can share its modules and add its own entry point in
//! `apps/emblemweave-android`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    // Transition an older installation to the WeaveCore engine layout before
    // the launcher resolves its engine. A migration error never blocks start.
    match weave_core::startup_migration() {
        Ok(weave_core::StartupOutcome::Finished(weave_core::MigrationOutcome::Migrated(
            report,
        ))) => {
            eprintln!(
                "WeaveCore: migrated engine layout to {}",
                report.active_engine.display()
            );
        }
        Ok(weave_core::StartupOutcome::Finished(weave_core::MigrationOutcome::Recovered(
            report,
        ))) => {
            eprintln!(
                "WeaveCore: recovered engine layout migration to {}",
                report.active_engine.display()
            );
        }
        Ok(weave_core::StartupOutcome::Finished(weave_core::MigrationOutcome::RolledBack {
            reason,
        })) => {
            eprintln!("WeaveCore: restored the previous engine pointer: {reason}");
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!("WeaveCore migration could not run safely: {error}");
        }
    }
    emblemweave::desktop_main()
}
