//! Android shared library entry point for the EmblemWeave launcher.
//!
//! `android-activity` (through winit's GameActivity backend and eframe) looks up
//! a `android_main` symbol with the Rust ABI when the Activity starts. Everything
//! else lives in the `emblemweave` library target, shared with the desktop
//! launcher; this crate only gives Cargo a `cdylib` to build for Android.

#![cfg_attr(not(target_os = "android"), allow(unused))]

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: winit::platform::android::activity::AndroidApp) {
    emblemweave::android::run(app);
}
