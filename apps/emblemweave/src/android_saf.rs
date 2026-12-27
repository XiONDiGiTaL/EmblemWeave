//! JNI bridge from the Rust launcher shell to `MainActivity`'s Storage Access
//! Framework methods (implemented in `SafBridge.java`).
//!
//! Each call attaches the current thread to the Java VM, wraps the Activity
//! handle `android-activity` owns as an unowned JNI object and calls one
//! `embSaf*` method. Polls return one JSON document that `SafPoll` reads.
//! Long work (picker wait, folder scan, folder copy) runs on the Java side; no
//! call here blocks on the picker or on a copy.

use crate::saf::SourceKind;
use jni::objects::{JObject, JString, JValue};
use jni::{Env, JavaVM};
use serde::Deserialize;
use std::ffi::c_void;

/// Snapshot returned by `MainActivity.embSafPoll()`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SafPoll {
    /// Picker state: idle, picking, file_ready, file_taken, folder_ready, cancelled, error.
    pub state: String,
    pub error: Option<String>,
    pub uri: Option<String>,
    pub name: Option<String>,
    /// Detached, seekable file descriptor for a `.nup`. The Rust shell owns it.
    pub fd: i32,
    /// Size reported by the provider, or -1 when it reported none.
    pub size: i64,
    /// True when the provider granted persistent read access across restarts.
    pub persistent: bool,
    /// Folder state: idle, scanning, scan_done, scan_error, scan_cancelled,
    /// staging, staged, stage_error, stage_cancelled.
    pub stage_state: String,
    pub stage_error: Option<String>,
    /// Folder URI the current folder state belongs to.
    pub stage_uri: Option<String>,
    /// Counter that changes for every scan or stage request; results from an
    /// older request are ignored by the shell.
    pub stage_request: u64,
    pub scan_files: u64,
    pub scan_bytes: u64,
    pub scan_unknown: u64,
    pub scan_dirs: u64,
    pub staged_path: Option<String>,
    pub stage_files: u64,
    pub stage_bytes: u64,
    /// Known bytes from the scan that started this stage, or 0 when unknown.
    pub stage_total: u64,
}

impl SafPoll {
    /// True while the picker or a folder worker needs the shell to repaint and poll again.
    pub fn busy(&self) -> bool {
        self.state == "picking"
            || matches!(self.stage_state.as_str(), "scanning" | "staging")
    }
}

/// Handle to the Activity's SAF bridge methods.
pub struct SafBridge {
    vm: JavaVM,
    activity: *mut c_void,
}

impl SafBridge {
    pub fn new(app: &winit::platform::android::activity::AndroidApp) -> Result<Self, String> {
        let vm_ptr = app.vm_as_ptr();
        let activity = app.activity_as_ptr();
        if vm_ptr.is_null() || activity.is_null() {
            return Err("the Activity or Java VM handle is not available".into());
        }
        // SAFETY: android-activity owns the VM for the process lifetime.
        let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) };
        Ok(Self { vm, activity })
    }

    fn activity_raw(&self) -> jni::sys::jobject {
        self.activity as jni::sys::jobject
    }

    pub fn pick(&self, kind: SourceKind) -> Result<(), String> {
        let raw = self.activity_raw();
        let code: jni::sys::jint = kind.pick_code();
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                // SAFETY: the Activity reference belongs to android-activity; the cast wrapper
                // does not take ownership and is dropped before this call returns.
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafPick"),
                    jni::jni_sig!("(I)V"),
                    &[JValue::from(code)],
                )?;
                Ok(())
            })
            .map_err(|e| format!("{e}"))
    }

    pub fn poll(&self) -> Result<SafPoll, String> {
        let raw = self.activity_raw();
        let text = self
            .vm
            .attach_current_thread(|env: &mut Env| -> jni::errors::Result<String> {
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                let ret = env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafPoll"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?;
                let obj = ret.l()?;
                let string = env.cast_local::<JString>(obj)?;
                string.try_to_string(env)
            })
            .map_err(|e| format!("SAF bridge call failed: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("SAF bridge reply could not be read: {e}"))
    }

    /// Reopens the saved `.nup` URI. The result arrives through `poll()`.
    pub fn open_file(&self, uri: &str) -> Result<(), String> {
        let raw = self.activity_raw();
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                let uri = env.new_string(uri)?;
                env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafOpenFile"),
                    jni::jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::from(&uri)],
                )?;
                Ok(())
            })
            .map_err(|e| format!("{e}"))
    }

    /// Confirms that Rust owns the file descriptor handed over in `file_ready`.
    pub fn ack_file(&self) -> Result<(), String> {
        let raw = self.activity_raw();
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafAckFile"),
                    jni::jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            })
            .map_err(|e| format!("{e}"))
    }

    /// Starts a background size and file-count check of an extracted folder.
    pub fn scan_folder(&self, uri: &str) -> Result<(), String> {
        let raw = self.activity_raw();
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                let uri = env.new_string(uri)?;
                env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafScanFolder"),
                    jni::jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::from(&uri)],
                )?;
                Ok(())
            })
            .map_err(|e| format!("{e}"))
    }

    /// Starts a background copy of the selected folder tree into `dest`.
    pub fn stage_folder(&self, uri: &str, dest: &str) -> Result<(), String> {
        let raw = self.activity_raw();
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                let uri = env.new_string(uri)?;
                let dest = env.new_string(dest)?;
                env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafStageFolder"),
                    jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                    &[JValue::from(&uri), JValue::from(&dest)],
                )?;
                Ok(())
            })
            .map_err(|e| format!("{e}"))
    }

    /// Releases a persisted read grant for a URI the app no longer uses.
    pub fn release(&self, uri: &str) -> Result<(), String> {
        let raw = self.activity_raw();
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                let uri = env.new_string(uri)?;
                env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafRelease"),
                    jni::jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::from(&uri)],
                )?;
                Ok(())
            })
            .map_err(|e| format!("{e}"))
    }

    /// Asks a running folder scan or copy to stop.
    pub fn cancel(&self) -> Result<(), String> {
        let raw = self.activity_raw();
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let act = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                env.call_method(
                    act.as_ref(),
                    jni::jni_str!("embSafCancel"),
                    jni::jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            })
            .map_err(|e| format!("{e}"))
    }
}
