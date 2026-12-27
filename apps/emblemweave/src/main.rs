//! EmblemWeave desktop launcher entry point (Windows and Linux).
//!
//! The launcher code lives in the library target (`lib.rs`) so the Android
//! port can share its modules and add its own entry point in
//! `apps/emblemweave-android`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    emblemweave::desktop_main()
}
