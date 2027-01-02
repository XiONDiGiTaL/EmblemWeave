//! File and folder dialogs.
//!
//! On Windows and Linux this is `rfd`. Android has no desktop dialog, so the
//! Android build routes the same builder calls through the Storage Access
//! Framework. The Android picker needs the running Activity, which the launcher
//! shell registers when it starts; until then a pick returns `None` and records
//! why in [`android::last_problem`].

#[cfg(not(target_os = "android"))]
pub use rfd::FileDialog;

#[cfg(target_os = "android")]
pub use android::FileDialog;

#[cfg(target_os = "android")]
pub mod android {
    use std::path::PathBuf;
    use std::sync::Mutex;

    static LAST_PROBLEM: Mutex<Option<String>> = Mutex::new(None);

    /// Why the last Android picker call returned no path, when it did.
    pub fn last_problem() -> Option<String> {
        LAST_PROBLEM.lock().ok().and_then(|p| p.clone())
    }

    /// Record why the last pick returned nothing. The future Storage Access
    /// Framework bridge reports unsupported providers and cancelled calls here too.
    pub fn note_problem(why: impl Into<String>) {
        if let Ok(mut slot) = LAST_PROBLEM.lock() {
            *slot = Some(why.into());
        }
    }

    /// The same builder API as `rfd::FileDialog`, so the existing pages compile
    /// unchanged. Picking itself goes through the Storage Access Framework once
    /// the Activity bridge is connected; before that it reports why it could not.
    #[allow(dead_code)]
    #[derive(Debug, Default)]
    pub struct FileDialog {
        title: Option<String>,
        directory: Option<PathBuf>,
        file_name: Option<String>,
        filters: Vec<(String, Vec<String>)>,
    }

    #[allow(dead_code)]
    impl FileDialog {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn add_filter(mut self, name: impl Into<String>, extensions: &[impl ToString]) -> Self {
            self.filters.push((
                name.into(),
                extensions.iter().map(ToString::to_string).collect(),
            ));
            self
        }

        pub fn set_directory<P: AsRef<std::path::Path>>(mut self, path: P) -> Self {
            self.directory = Some(path.as_ref().to_path_buf());
            self
        }

        pub fn set_file_name(mut self, file_name: impl Into<String>) -> Self {
            self.file_name = Some(file_name.into());
            self
        }

        pub fn set_title(mut self, title: impl Into<String>) -> Self {
            self.title = Some(title.into());
            self
        }

        pub fn pick_file(self) -> Option<PathBuf> {
            let title = self.title.as_deref().unwrap_or("choose a file").to_string();
            self.unsupported_with("file picker", &title)
        }

        pub fn pick_files(self) -> Option<Vec<PathBuf>> {
            self.pick_file().map(|p| vec![p])
        }

        pub fn pick_folders(self) -> Option<Vec<PathBuf>> {
            self.pick_folder().map(|p| vec![p])
        }

        pub fn pick_folder(self) -> Option<PathBuf> {
            let title = self
                .title
                .as_deref()
                .unwrap_or("choose a folder")
                .to_string();
            self.unsupported_with("folder picker", &title)
        }

        pub fn save_file(self) -> Option<PathBuf> {
            let title = self.title.as_deref().unwrap_or("save a file").to_string();
            self.unsupported_with("save dialog", &title)
        }

        fn unsupported_with(self, kind: &str, title: &str) -> Option<PathBuf> {
            note_problem(format!(
                "Android {kind} is not connected yet (Storage Access Framework comes with the import milestone): {title}"
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    /// The desktop path uses rfd directly; this checks the builder still compiles.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn desktop_dialog_builder_is_rfd() {
        let _ = rfd::FileDialog::new().set_title("test");
    }
}
