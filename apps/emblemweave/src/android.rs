//! The Android launcher shell.
//!
//! Milestone E: the EmblemWeave egui design system, theme, configuration and
//! storage diagnostics run inside an Android Activity through eframe's winit
//! GameActivity backend. The Storage tab imports game data through the Storage
//! Access Framework: `.nup` packages are read in place through a seekable file
//! descriptor, extracted folders are scanned, checked for free space and staged
//! in app-private storage, and the existing game-data validation runs on the
//! chosen source. The shell stays honest about what has not arrived yet: the
//! on-device build (F/G) and the Vulkan game runtime (C/H) are named as
//! unavailable or planned, never shown as working. `docs/ANDROID_FEASIBILITY.md`
//! is the feasibility record behind the milestone list.

use crate::android_saf::{SafBridge, SafPoll};
use crate::saf::{self, SourceKind};
use crate::theme;
use crate::widgets::{self, Tone};
use eframe::egui;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;
use winit::platform::android::activity::AndroidApp;

const SETTINGS_FILE: &str = "android-settings.json";

fn default_jobs() -> u32 {
    2
}

/// The last game-data source the user chose. `.nup` packages are reopened
/// through their saved URI; staged folders are read from app-private storage.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SavedSource {
    /// "nup" or "folder".
    kind: String,
    uri: String,
    display_name: String,
    /// True when Android kept read access across restarts for this URI.
    #[serde(default)]
    persistent: bool,
    #[serde(default)]
    staged_path: Option<String>,
    #[serde(default)]
    staged_files: Option<u64>,
    #[serde(default)]
    staged_bytes: Option<u64>,
}

/// Android-only launcher settings. The shared `config.json` keeps the normal
/// EmblemWeave preferences; this file holds the knobs that only the Android
/// build consumes.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct AndroidSettings {
    /// Compiler jobs for the on-device build (milestones F and G).
    #[serde(default = "default_jobs")]
    compile_jobs: u32,
    /// Saved game-data source (milestone E). Replaces the earlier placeholder
    /// `selected_source` fields; old settings files load without them.
    #[serde(default)]
    saved_source: Option<SavedSource>,
}

impl Default for AndroidSettings {
    fn default() -> Self {
        Self {
            compile_jobs: default_jobs(),
            saved_source: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Storage,
    Diagnostics,
    Settings,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Home => "Home",
            Tab::Storage => "Storage",
            Tab::Diagnostics => "Diagnostics",
            Tab::Settings => "Settings",
        }
    }
}

#[derive(Debug, Clone)]
struct StorageProbe {
    ok: bool,
    detail: String,
    root: String,
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

/// Bytes available to this app on the volume that holds `path`.
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

/// Write, read back and remove a small file in the app-private workspace.
fn storage_probe(root: Option<&Path>) -> StorageProbe {
    let Some(root) = root else {
        return StorageProbe {
            ok: false,
            detail: "the app's internal files directory is not available".into(),
            root: "unavailable".into(),
        };
    };
    let file = root.join("storage-probe.tmp");
    let payload = b"EmblemWeave Android storage probe";
    let result = (|| -> Result<(), String> {
        std::fs::create_dir_all(root).map_err(|e| format!("creating the data folder: {e}"))?;
        std::fs::write(&file, payload).map_err(|e| format!("writing the probe file: {e}"))?;
        let back = std::fs::read(&file).map_err(|e| format!("reading the probe file: {e}"))?;
        if back != payload {
            return Err("the bytes read back differ from the bytes written".into());
        }
        std::fs::remove_file(&file).map_err(|e| format!("removing the probe file: {e}"))?;
        Ok(())
    })();
    let free = free_bytes(root)
        .map(|b| format!("{} free", gib(b)))
        .unwrap_or_else(|| "free space unknown".into());
    match result {
        Ok(()) => StorageProbe {
            ok: true,
            detail: format!("the app-private workspace is writable; {free}"),
            root: root.display().to_string(),
        },
        Err(e) => StorageProbe {
            ok: false,
            detail: format!("{e}; {free}"),
            root: root.display().to_string(),
        },
    }
}

/// Ask the NDK-built runtime platform layer (`libweavecore.so`, packaged in this
/// APK) for its self-check report. The library is found by soname in the app's
/// own linker namespace; a missing library or export is reported, not hidden.
fn native_report() -> Result<String, String> {
    use std::ffi::{c_char, CStr};
    unsafe {
        let lib = libc::dlopen(
            c"libweavecore.so".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if lib.is_null() {
            let err = libc::dlerror();
            let why = if err.is_null() {
                "dlopen returned no error text".to_string()
            } else {
                CStr::from_ptr(err).to_string_lossy().into_owned()
            };
            return Err(format!("libweavecore.so did not load: {why}"));
        }
        let sym = libc::dlsym(lib, c"weavecore_android_platform_report".as_ptr());
        if sym.is_null() {
            return Err(format!(
                "libweavecore.so has no weavecore_android_platform_report export (stale library?)"
            ));
        }
        let report: extern "C" fn(*mut c_char, usize) -> i32 = std::mem::transmute(sym);
        let mut buf = [0u8; 4096];
        let n = report(buf.as_mut_ptr().cast::<c_char>(), buf.len());
        if n < 0 {
            return Err("libweavecore.so platform report failed".into());
        }
        let text = CStr::from_ptr(buf.as_ptr().cast::<c_char>())
            .to_string_lossy()
            .into_owned();
        if text.is_empty() {
            return Err("libweavecore.so returned an empty platform report".into());
        }
        let _ = libc::dlclose(lib);
        Ok(text)
    }
}

/// Start the Android launcher. Called from the `android_main` symbol in
/// `apps/emblemweave-android`.
pub fn run(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("EmblemWeave"),
    );
    let sdk = AndroidApp::sdk_version();
    let internal = app.internal_data_path();
    let external = app.external_data_path();
    let data_root = internal.as_ref().map(|p| p.join("EmblemWeave"));
    if let Some(root) = &data_root {
        match std::fs::create_dir_all(root) {
            Ok(()) => {
                crate::platform::set_android_data_root(root.clone());
                // Android has no /tmp: point the native lock files at the app-private folder.
                #[cfg(target_os = "android")]
                if let Ok(dir) = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()) {
                    unsafe {
                        libc::setenv(c"NXRT_RUNTIME_DIR".as_ptr(), dir.as_ptr(), 0);
                    }
                }
            }
            Err(e) => log::error!("Android data folder {}: {e}", root.display()),
        }
    }
    log::info!(
        "EmblemWeave {} Android shell starting (SDK {sdk})",
        env!("CARGO_PKG_VERSION")
    );
    // egui-winit does not report Android safe-area insets, so the shell keeps a
    // handle on the GameActivity and reads its real content rectangle each frame.
    let safe_app = app.clone();
    let options = eframe::NativeOptions {
        android_app: Some(app),
        viewport: egui::ViewportBuilder::default().with_title("EmblemWeave"),
        ..Default::default()
    };
    let root_for_app = data_root.clone();
    let result = eframe::run_native(
        "EmblemWeave",
        options,
        Box::new(move |cc| {
            Ok(Box::new(AndroidShell::new(
                cc,
                root_for_app.clone(),
                external.clone(),
                sdk,
                safe_app,
            )))
        }),
    );
    if let Err(e) = result {
        log::error!("EmblemWeave Android shell stopped: {e}");
    }
}

/// A `.nup` package opened through a seekable file descriptor.
struct NupSource {
    /// Owned descriptor from Android; dropped (closed) with this source.
    fd: OwnedFd,
    /// App-private symlink to `/proc/self/fd/<fd>` used by the path-based readers.
    link: PathBuf,
    display_name: String,
    uri: String,
    size: u64,
    /// Bytes validation writes to the app work folder: ExeFS plus add-ons.
    working_bytes: u64,
    persistent: bool,
}

impl Drop for NupSource {
    fn drop(&mut self) {
        // Remove the symlink only if it still belongs to this descriptor, so a
        // replacement source with the same display name keeps its own link.
        let expected = format!("/proc/self/fd/{}", self.fd.as_raw_fd());
        if std::fs::read_link(&self.link)
            .map(|target| target == Path::new(&expected))
            .unwrap_or(false)
        {
            let _ = std::fs::remove_file(&self.link);
        }
    }
}

/// An extracted folder staged in app-private storage.
struct FolderSource {
    root: PathBuf,
    display_name: String,
    uri: String,
    files: u64,
    bytes: u64,
    persistent: bool,
}

enum ActiveSource {
    Nup(NupSource),
    Folder(FolderSource),
}

impl ActiveSource {
    fn path(&self) -> &Path {
        match self {
            ActiveSource::Nup(n) => &n.link,
            ActiveSource::Folder(f) => &f.root,
        }
    }

    fn kind(&self) -> SourceKind {
        match self {
            ActiveSource::Nup(_) => SourceKind::Nup,
            ActiveSource::Folder(_) => SourceKind::Folder,
        }
    }

    /// Bytes the existing validator will write to the app work folder for this
    /// source. A staged folder is already in app storage, so it adds nothing.
    fn validation_working_bytes(&self) -> u64 {
        match self {
            ActiveSource::Nup(n) => n.working_bytes,
            ActiveSource::Folder(_) => 0,
        }
    }
}

#[derive(Debug, Clone)]
struct ScanSummary {
    files: u64,
    bytes: u64,
    unknown: u64,
    dirs: u64,
}

/// A folder chosen through the picker, waiting for its check or its staged copy.
struct PendingFolder {
    uri: String,
    display_name: String,
    persistent: bool,
    /// Java request counter for the current scan or stage attempt; None until
    /// a poll result for the newest request arrives.
    request: Option<u64>,
    scan: Option<ScanSummary>,
    scan_error: Option<String>,
    stage_error: Option<String>,
    scanning: bool,
}

#[derive(Debug, Clone)]
struct CheckView {
    tone: &'static str,
    label: String,
    detail: String,
}

#[derive(Debug, Clone)]
struct ValidationSummary {
    worst: &'static str,
    headline: String,
    title: Option<(String, String)>,
    title_id: Option<String>,
    files_readable: bool,
    bootable_inputs: bool,
    checks: Vec<CheckView>,
}

enum ValidationState {
    Idle,
    Running,
    Done(Result<ValidationSummary, String>),
}

fn severity_name(severity: crate::gamedata::Severity) -> &'static str {
    match severity {
        crate::gamedata::Severity::Ok => "ok",
        crate::gamedata::Severity::Info => "info",
        crate::gamedata::Severity::Warn => "warn",
        crate::gamedata::Severity::Error => "error",
    }
}

fn tone_of(name: &str) -> Tone {
    match name {
        "ok" => Tone::Ok,
        "info" => Tone::Neutral,
        "warn" => Tone::Warn,
        _ => Tone::Bad,
    }
}

/// Turn the shared validator's result into an owned summary. The worker thread
/// builds this, so the UI thread never touches the validator's data.
fn validation_summary(data: &crate::gamedata::GameData) -> ValidationSummary {
    let worst = severity_name(data.worst());
    let headline = match worst {
        "error" => "Game data has errors".to_string(),
        "warn" => "Game data needs attention".to_string(),
        _ if data.files_readable() => "Game data passed the checks".to_string(),
        _ => "Game data was not found".to_string(),
    };
    let checks = data
        .checks
        .iter()
        .map(|c| CheckView {
            tone: severity_name(c.severity),
            label: c.label.clone(),
            detail: c.detail.clone(),
        })
        .collect();
    ValidationSummary {
        worst,
        headline,
        title: data.title.clone(),
        title_id: data.title_id.map(|id| format!("{id:016X}")),
        files_readable: data.files_readable(),
        bootable_inputs: data.bootable_inputs(),
        checks,
    }
}

/// Size of an open file from `fstat`, or None when it cannot be read.
fn fd_size(fd: &OwnedFd) -> Option<u64> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } == 0;
    if ok && st.st_size > 0 {
        Some(st.st_size as u64)
    } else {
        None
    }
}

/// Bytes the existing validator writes to the app work folder for a `.nup`:
/// the program's ExeFS files plus the RomFS trees of add-on packs for this
/// title (`gamedata::use_nup` and `unpack_nup_addons`). Returns None when the
/// package cannot be opened; the validator then reports that error.
fn nup_validation_working_bytes(path: &Path) -> Option<u64> {
    use ew_format::nup::{Nup, PackageKind};
    let nup = Nup::open(path).ok()?;
    let program = nup.program_package()?;
    let base = nup
        .packages
        .iter()
        .find(|p| p.kind == PackageKind::Base)
        .map_or(program.title_id, |p| p.title_id);
    let mut total = 0u64;
    let mut add_walk = |dir: u32| {
        if (dir as usize) < nup.dirs.len() {
            for (_, index) in nup.walk(dir) {
                if let Some(file) = nup.files.get(index as usize) {
                    total = total.saturating_add(file.size);
                }
            }
        }
    };
    add_walk(program.exefs);
    for pkg in &nup.packages {
        if pkg.kind == PackageKind::AddOn && crate::dlc::is_addon_of(base, pkg.title_id) {
            add_walk(pkg.romfs);
        }
    }
    Some(total)
}

struct AndroidShell {
    config: crate::config::Config,
    config_warning: Option<String>,
    data_root: Option<PathBuf>,
    external: Option<PathBuf>,
    sdk: i32,
    /// Handle on the running GameActivity, for its content rectangle (safe area).
    app: AndroidApp,
    /// Last safe-area insets in points: left, top, right, bottom.
    insets: (f32, f32, f32, f32),
    settings: AndroidSettings,
    tab: Tab,
    probe: Option<StorageProbe>,
    native: Option<Result<String, String>>,
    saf: Option<SafBridge>,
    poll: SafPoll,
    poll_error: Option<String>,
    pick_in_progress: Option<SourceKind>,
    /// Last file descriptor taken from a `file_ready` poll, so a failed
    /// acknowledgement cannot hand the same descriptor to Rust twice.
    last_taken_fd: Option<i32>,
    awaiting_open_file: bool,
    pending_folder: Option<PendingFolder>,
    active_source: Option<ActiveSource>,
    source_error: Option<String>,
    validation: ValidationState,
    validation_generation: u64,
    validation_rx: Option<Receiver<(u64, Result<ValidationSummary, String>)>>,
    validation_cancel: Option<Arc<AtomicBool>>,
    message: Option<String>,
}

impl AndroidShell {
    fn new(
        cc: &eframe::CreationContext<'_>,
        data_root: Option<PathBuf>,
        external: Option<PathBuf>,
        sdk: i32,
        app: AndroidApp,
    ) -> Self {
        let (mut config, config_warning) = crate::config::Config::load();
        crate::i18n::set_language(config.ui_language);
        config.fonts.normalize();
        theme::configure_fonts(&cc.egui_ctx, &config.fonts, config.ui_language);
        if config.theme_follows_system {
            config.theme = theme::system_scheme();
        }
        theme::apply(&cc.egui_ctx, config.theme);
        let settings = data_root
            .as_ref()
            .and_then(|r| std::fs::read_to_string(r.join(SETTINGS_FILE)).ok())
            .and_then(|t| serde_json::from_str::<AndroidSettings>(&t).ok())
            .unwrap_or_default();
        let mut shell = Self {
            config,
            config_warning,
            data_root,
            external,
            sdk,
            app,
            insets: (0.0, 0.0, 0.0, 0.0),
            settings,
            tab: Tab::Home,
            probe: None,
            native: None,
            saf: None,
            poll: SafPoll::default(),
            poll_error: None,
            pick_in_progress: None,
            last_taken_fd: None,
            awaiting_open_file: false,
            pending_folder: None,
            active_source: None,
            source_error: None,
            validation: ValidationState::Idle,
            validation_generation: 0,
            validation_rx: None,
            validation_cancel: None,
            message: None,
        };
        shell.native = Some(native_report());
        shell.probe = Some(storage_probe(shell.data_root.as_deref()));
        match SafBridge::new(&shell.app) {
            Ok(bridge) => {
                shell.saf = Some(bridge);
            }
            Err(e) => {
                shell.source_error =
                    Some(format!("The Android document bridge is not available: {e}"));
            }
        }
        shell.restore_source();
        shell
    }

    /// Safe-area insets in points, from GameActivity's real content rectangle
    /// (physical pixels). egui-winit 0.38 sets safe-area insets only on iOS, and
    /// Android edge-to-edge draws under the status bar, cutout and gesture bar.
    fn safe_insets(&self, ctx: &egui::Context) -> (f32, f32, f32, f32) {
        let rect = self.app.content_rect();
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let ppp = ctx.pixels_per_point().max(0.1);
        let Some(view) = ctx.input(|i| {
            let vp = i.viewport();
            vp.inner_rect.or(vp.outer_rect)
        }) else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        let view_w = view.width() * ppp;
        let view_h = view.height() * ppp;
        let left = (rect.left as f32 / ppp).max(0.0);
        let top = (rect.top as f32 / ppp).max(0.0);
        let right = ((view_w - rect.right as f32) / ppp).max(0.0);
        let bottom = ((view_h - rect.bottom as f32) / ppp).max(0.0);
        (left, top, right, bottom)
    }

    fn save_config(&mut self) {
        match self.config.save() {
            Ok(()) => self.message = Some("Settings saved.".into()),
            Err(e) => self.message = Some(format!("Settings could not be saved: {e}")),
        }
    }

    fn save_settings_now(&mut self) -> Result<(), String> {
        let root = self
            .data_root
            .clone()
            .ok_or_else(|| "no app data folder is available".to_string())?;
        let path = root.join(SETTINGS_FILE);
        std::fs::create_dir_all(&root).map_err(|e| format!("creating the app data folder: {e}"))?;
        let text = serde_json::to_string_pretty(&self.settings)
            .map_err(|e| format!("encoding Android settings: {e}"))?;
        std::fs::write(&path, text).map_err(|e| format!("writing {}: {e}", path.display()))
    }

    fn save_settings(&mut self) {
        self.message = Some(match self.save_settings_now() {
            Ok(()) => "Android settings saved.".into(),
            Err(e) => format!("Android settings could not be saved: {e}"),
        });
    }

    // ---- source restore, SAF polling and validation -------------------------------------------

    /// Reopen the saved source after a restart.
    fn restore_source(&mut self) {
        let Some(saved) = self.settings.saved_source.clone() else {
            return;
        };
        let Some(kind) = SourceKind::from_str(&saved.kind) else {
            self.source_error = Some(
                "The saved game-data source has an unknown kind. Choose the source again.".into(),
            );
            return;
        };
        let Some(bridge) = self.saf.as_ref() else {
            self.source_error = Some(
                "The Android document bridge is not available, so the saved source cannot be reopened."
                    .into(),
            );
            return;
        };
        match kind {
            SourceKind::Nup => match bridge.open_file(&saved.uri) {
                Ok(()) => {
                    self.awaiting_open_file = true;
                }
                Err(e) => {
                    self.source_error = Some(format!(
                        "The saved .nup package could not be reopened: {e}. Choose the .nup file again."
                    ));
                }
            },
            SourceKind::Folder => {
                if let Some(root) = self.staged_root_from_marker(&saved) {
                    self.active_source = Some(ActiveSource::Folder(FolderSource {
                        root,
                        display_name: saved.display_name.clone(),
                        uri: saved.uri.clone(),
                        files: saved.staged_files.unwrap_or(0),
                        bytes: saved.staged_bytes.unwrap_or(0),
                        persistent: saved.persistent,
                    }));
                    self.start_validation_for_active();
                    return;
                }
                let uri = saved.uri.clone();
                self.pending_folder = Some(PendingFolder {
                    uri: uri.clone(),
                    display_name: saved.display_name.clone(),
                    persistent: saved.persistent,
                    request: None,
                    scan: None,
                    scan_error: None,
                    stage_error: None,
                    scanning: true,
                });
                if let Err(e) = bridge.scan_folder(&uri) {
                    if let Some(pending) = self.pending_folder.as_mut() {
                        pending.scanning = false;
                        pending.scan_error = Some(format!("The folder check could not start: {e}"));
                    }
                    self.source_error = Some(
                        "The saved folder is not staged in app storage. Check the folder again or choose a folder."
                            .into(),
                    );
                } else {
                    self.message = Some(
                        "The saved folder is not staged in app storage. Checking the folder again..."
                            .into(),
                    );
                }
            }
        }
    }

    /// App-private staged folder path, but only when the folder and its staging
    /// record both exist and match the saved source.
    fn staged_root_from_marker(&self, saved: &SavedSource) -> Option<PathBuf> {
        let data_root = self.data_root.as_ref()?;
        let expected = data_root.join("source").join("game");
        let listed = saved.staged_path.as_deref()?;
        if Path::new(listed) != expected || !expected.is_dir() {
            return None;
        }
        let marker_path = data_root.join("source").join("game.staged.json");
        let text = std::fs::read_to_string(&marker_path).ok()?;
        let marker: SavedSource = serde_json::from_str(&text).ok()?;
        if marker.kind != "folder"
            || marker.uri != saved.uri
            || marker.staged_path.as_deref() != Some(listed)
        {
            return None;
        }
        Some(expected)
    }

    fn reset_validation(&mut self) {
        self.validation_generation = self.validation_generation.wrapping_add(1);
        if let Some(cancel) = self.validation_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.validation_rx = None;
        self.validation = ValidationState::Idle;
    }

    fn start_validation_for_active(&mut self) {
        self.reset_validation();
        let Some((root, working_bytes)) = self
            .active_source
            .as_ref()
            .map(|s| (s.path().to_path_buf(), s.validation_working_bytes()))
        else {
            return;
        };
        let check = saf::preflight_validation(
            self.data_root.as_deref().and_then(free_bytes),
            working_bytes,
        );
        if !check.ok {
            self.validation =
                ValidationState::Done(Err(format!("{} {}", check.headline, check.detail)));
            return;
        }
        let generation = self.validation_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("emb-validation".into())
            .spawn(move || {
                let paths = crate::config::Paths {
                    game_root: root.display().to_string(),
                    exefs: String::new(),
                    romfs: String::new(),
                    dlc: String::new(),
                    nacp: String::new(),
                    decoded: String::new(),
                };
                // The validator reports progress through a callback; the shell
                // only needs the final answer, so the callback does nothing.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let data = crate::gamedata::detect_with(&paths, &mut |_, _| {}, &|| {
                        worker_cancel.load(Ordering::Relaxed)
                    });
                    if worker_cancel.load(Ordering::Relaxed) {
                        Err(
                            "Game-data validation was cancelled because the source changed."
                                .to_string(),
                        )
                    } else {
                        Ok(validation_summary(&data))
                    }
                }))
                .unwrap_or_else(|_| Err("Game-data validation stopped unexpectedly.".to_string()));
                let _ = tx.send((generation, result));
            });
        match spawned {
            Ok(_) => {
                self.validation_rx = Some(rx);
                self.validation_cancel = Some(cancel);
                self.validation = ValidationState::Running;
            }
            Err(e) => {
                self.validation = ValidationState::Done(Err(format!(
                    "The validation thread could not start: {e}"
                )));
            }
        }
    }

    fn poll_validation(&mut self) {
        let Some(rx) = &self.validation_rx else {
            return;
        };
        match rx.try_recv() {
            Ok((generation, result)) => {
                self.validation_rx = None;
                if generation == self.validation_generation {
                    self.validation = ValidationState::Done(result);
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.validation_rx = None;
                self.validation = ValidationState::Done(Err(
                    "Game-data validation stopped before it returned a result.".into(),
                ));
            }
        }
    }

    fn poll_saf(&mut self) {
        let result = self.saf.as_ref().map(|bridge| bridge.poll());
        match result {
            Some(Ok(poll)) => {
                self.poll_error = None;
                self.poll = poll;
                self.handle_saf_poll();
            }
            Some(Err(e)) => {
                if self.poll_error.as_deref() != Some(e.as_str()) {
                    log::warn!("{e}");
                    self.poll_error = Some(e);
                }
            }
            None => {}
        }
    }

    fn release_uri(&self, uri: &str) {
        if let Some(bridge) = &self.saf {
            if let Err(e) = bridge.release(uri) {
                log::info!("Could not release the saved permission for {uri}: {e}");
            }
        }
    }

    fn handle_saf_poll(&mut self) {
        let poll = self.poll.clone();
        match poll.state.as_str() {
            "file_ready" if poll.fd >= 0 && self.last_taken_fd != Some(poll.fd) => {
                self.pick_in_progress = None;
                self.awaiting_open_file = false;
                self.last_taken_fd = Some(poll.fd);
                let result = self.adopt_nup(&poll);
                if let Some(bridge) = &self.saf {
                    if let Err(e) = bridge.ack_file() {
                        log::warn!("SAF ack_file failed: {e}");
                    }
                }
                match result {
                    Ok(()) => {
                        self.message = Some(
                            "Package ready. The file is read in place and validation started."
                                .into(),
                        );
                    }
                    Err(e) => {
                        // A grant taken for a file that could not be used must not stay behind.
                        if poll.persistent {
                            if let Some(uri) = poll.uri.as_deref() {
                                let keep = self
                                    .settings
                                    .saved_source
                                    .as_ref()
                                    .is_some_and(|s| s.uri == uri);
                                if !keep {
                                    self.release_uri(uri);
                                }
                            }
                        }
                        self.source_error = Some(e);
                    }
                }
                return;
            }
            "folder_ready" => {
                if self.pick_in_progress.take() == Some(SourceKind::Folder) {
                    let uri = poll.uri.clone().unwrap_or_default();
                    if uri.is_empty() {
                        self.source_error = Some("The picker returned no folder address.".into());
                        return;
                    }
                    let display_name = poll
                        .name
                        .clone()
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| "Selected folder".into());
                    if let Some(old) = self.pending_folder.take() {
                        let old_is_saved = self
                            .settings
                            .saved_source
                            .as_ref()
                            .is_some_and(|s| s.uri == old.uri);
                        if old.uri != uri && !old_is_saved {
                            self.release_uri(&old.uri);
                        }
                    }
                    self.pending_folder = Some(PendingFolder {
                        uri: uri.clone(),
                        display_name,
                        persistent: poll.persistent,
                        request: None,
                        scan: None,
                        scan_error: None,
                        stage_error: None,
                        scanning: true,
                    });
                    self.source_error = None;
                    if let Some(bridge) = &self.saf {
                        if let Err(e) = bridge.scan_folder(&uri) {
                            if let Some(pending) = self.pending_folder.as_mut() {
                                pending.scanning = false;
                                pending.scan_error =
                                    Some(format!("The folder check could not start: {e}"));
                            }
                        }
                    }
                    self.message = Some("Folder selected. Checking its files and size...".into());
                    // The same poll snapshot still holds the previous folder's stage
                    // state. Stop here so it cannot be paired with the new folder.
                    return;
                }
            }
            "cancelled" => {
                if self.pick_in_progress.take().is_some() {
                    self.message = Some("No source was selected.".into());
                }
            }
            "error" => {
                if self.pick_in_progress.take().is_some() || self.awaiting_open_file {
                    self.awaiting_open_file = false;
                    self.source_error = Some(
                        poll.error
                            .clone()
                            .unwrap_or_else(|| "The document picker failed.".into()),
                    );
                }
            }
            _ => {}
        }

        let Some(pending) = self.pending_folder.as_ref() else {
            return;
        };
        // Java tags folder results with the URI and request counter they belong to.
        // Never apply results for another folder or an older scan/stage attempt.
        if poll.stage_uri.as_deref() != Some(pending.uri.as_str()) {
            return;
        }
        if pending.request.is_some_and(|r| r != poll.stage_request) {
            return;
        }
        if pending.request.is_none() {
            if let Some(p) = self.pending_folder.as_mut() {
                p.request = Some(poll.stage_request);
            }
        }
        let stage = poll.stage_state.as_str();
        match stage {
            "scanning" => {
                if let Some(p) = self.pending_folder.as_mut() {
                    p.scanning = true;
                }
            }
            "scan_done" => {
                let Some(p) = self.pending_folder.as_mut() else {
                    return;
                };
                if p.scan.is_none() && p.scan_error.is_none() {
                    p.scanning = false;
                    if poll.scan_files == 0 {
                        p.scan_error = Some(
                            "The selected folder has no files. Choose the folder that holds the extracted game (with exefs and romfs)."
                                .into(),
                        );
                    } else {
                        p.scan = Some(ScanSummary {
                            files: poll.scan_files,
                            bytes: poll.scan_bytes,
                            unknown: poll.scan_unknown,
                            dirs: poll.scan_dirs,
                        });
                    }
                }
            }
            "scan_error" | "scan_cancelled" => {
                let message = poll
                    .stage_error
                    .clone()
                    .unwrap_or_else(|| "The folder could not be checked.".into());
                if let Some(p) = self.pending_folder.as_mut() {
                    if p.scanning {
                        p.scanning = false;
                        p.scan_error = Some(message);
                    }
                }
            }
            "staging" => {
                if let Some(p) = self.pending_folder.as_mut() {
                    p.scanning = false;
                    p.stage_error = None;
                }
            }
            "stage_error" | "stage_cancelled" => {
                let message = poll
                    .stage_error
                    .clone()
                    .unwrap_or_else(|| "Folder staging did not complete.".into());
                if let Some(p) = self.pending_folder.as_mut() {
                    p.stage_error = Some(message);
                }
            }
            "staged" => {
                if let Some(pending) = self.pending_folder.take() {
                    match self.adopt_staged_folder(&pending, &poll) {
                        Ok(()) => {
                            self.source_error = None;
                            self.message =
                                Some("Folder staged in app storage. Validation started.".into());
                        }
                        Err(e) => {
                            if pending.persistent {
                                let keep = self
                                    .settings
                                    .saved_source
                                    .as_ref()
                                    .is_some_and(|s| s.uri == pending.uri);
                                if !keep {
                                    self.release_uri(&pending.uri);
                                }
                            }
                            self.source_error = Some(e);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Take ownership of the seekable `.nup` descriptor, link it into app
    /// storage for the path-based readers, and start validation.
    fn adopt_nup(&mut self, poll: &SafPoll) -> Result<(), String> {
        if poll.fd < 0 {
            return Err("The picker returned no file descriptor.".into());
        }
        // SAFETY: the Java bridge detached this descriptor and handed ownership
        // to Rust. Every early return below closes it through `fd`'s Drop.
        let fd = unsafe { OwnedFd::from_raw_fd(poll.fd) };
        let seekable = unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_CUR) } >= 0;
        if !seekable {
            return Err("This provider gives a stream, not a seekable file. Put the .nup file in local device storage (for example Download) and choose it there.".into());
        }
        let size = fd_size(&fd)
            .or_else(|| {
                if poll.size > 0 {
                    Some(poll.size as u64)
                } else {
                    None
                }
            })
            .ok_or("The selected .nup file is empty or its size cannot be read.")?;
        let data_root = self
            .data_root
            .clone()
            .ok_or("The app data folder is not available, so the package cannot be opened.")?;
        let live_dir = data_root.join("live");
        std::fs::create_dir_all(&live_dir)
            .map_err(|e| format!("Could not create the app's live folder: {e}"))?;
        let display = poll
            .name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "selected.nup".into());
        let link = live_dir.join(saf::link_name(&display));
        let uri = poll.uri.clone().unwrap_or_default();

        // A new source replaces the old one. Drop the old descriptor and links
        // before creating the new link, which may have the same file name.
        self.active_source = None;
        if let Some(old) = self.pending_folder.take() {
            // A saved source's grant is released only after the new source is in
            // place, so a failed open leaves the saved source restorable.
            let old_is_saved = self
                .settings
                .saved_source
                .as_ref()
                .is_some_and(|s| s.uri == old.uri);
            if old.uri != uri && !old_is_saved {
                self.release_uri(&old.uri);
            }
        }
        self.reset_validation();
        if let Ok(entries) = std::fs::read_dir(&live_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_symlink() || path.is_file() {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        let target = format!("/proc/self/fd/{}", fd.as_raw_fd());
        std::os::unix::fs::symlink(&target, &link)
            .map_err(|e| format!("Could not link the package into app storage: {e}"))?;
        if !link.is_file() {
            let _ = std::fs::remove_file(&link);
            return Err("The selected .nup could not be opened through its file descriptor. Choose the file again or copy it to local device storage.".into());
        }
        let working_bytes = nup_validation_working_bytes(&link).unwrap_or(0);
        let check = saf::preflight_validation(free_bytes(&data_root), working_bytes);
        if !check.ok {
            let _ = std::fs::remove_file(&link);
            return Err(format!("{} {}", check.headline, check.detail));
        }

        let previous_uri = self
            .settings
            .saved_source
            .as_ref()
            .map(|s| s.uri.clone())
            .filter(|u| *u != uri);
        let persistent = poll.persistent
            || self
                .settings
                .saved_source
                .as_ref()
                .is_some_and(|s| s.uri == uri && s.persistent);
        let saved = SavedSource {
            kind: SourceKind::Nup.as_str().into(),
            uri: uri.clone(),
            display_name: display.clone(),
            persistent,
            staged_path: None,
            staged_files: None,
            staged_bytes: None,
        };
        self.settings.saved_source = Some(saved);
        self.source_error = None;
        self.active_source = Some(ActiveSource::Nup(NupSource {
            link: link.clone(),
            fd,
            display_name: display,
            uri,
            size,
            working_bytes,
            persistent,
        }));
        if let Err(e) = self.save_settings_now() {
            self.source_error = Some(format!(
                "The package is ready for now, but its settings could not be saved: {e}"
            ));
        } else if let Some(previous) = previous_uri {
            self.release_uri(&previous);
        }
        self.start_validation_for_active();
        Ok(())
    }

    /// Adopt a finished folder copy and write its staging record.
    fn adopt_staged_folder(
        &mut self,
        pending: &PendingFolder,
        poll: &SafPoll,
    ) -> Result<(), String> {
        let data_root = self
            .data_root
            .clone()
            .ok_or("The app data folder is not available.")?;
        let expected = data_root.join("source").join("game");
        let staged = poll
            .staged_path
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| expected.clone());
        if staged != expected {
            return Err(format!(
                "The folder was staged at an unexpected path: {}",
                staged.display()
            ));
        }
        if !staged.is_dir() {
            return Err("The staged folder is missing after the copy finished.".into());
        }
        let files = poll.stage_files;
        let bytes = poll.stage_bytes;
        if files == 0 {
            return Err(
                "The staged folder contains no files. Choose the extracted game folder again."
                    .into(),
            );
        }
        let saved = SavedSource {
            kind: SourceKind::Folder.as_str().into(),
            uri: pending.uri.clone(),
            display_name: pending.display_name.clone(),
            persistent: pending.persistent,
            staged_path: Some(staged.display().to_string()),
            staged_files: Some(files),
            staged_bytes: Some(bytes),
        };
        let marker = data_root.join("source").join("game.staged.json");
        let text = serde_json::to_string_pretty(&saved)
            .map_err(|e| format!("encoding the staging record: {e}"))?;
        std::fs::write(&marker, text).map_err(|e| format!("writing {}: {e}", marker.display()))?;
        let previous_uri = self
            .settings
            .saved_source
            .as_ref()
            .map(|s| s.uri.clone())
            .filter(|u| *u != pending.uri);
        self.settings.saved_source = Some(saved);
        self.save_settings_now()?;
        if let Some(previous) = previous_uri {
            self.release_uri(&previous);
        }
        self.active_source = Some(ActiveSource::Folder(FolderSource {
            root: staged,
            display_name: pending.display_name.clone(),
            uri: pending.uri.clone(),
            files,
            bytes,
            persistent: pending.persistent,
        }));
        self.start_validation_for_active();
        Ok(())
    }

    fn forget_source(&mut self) {
        let mut uris: Vec<String> = Vec::new();
        if let Some(saved) = &self.settings.saved_source {
            uris.push(saved.uri.clone());
        }
        if let Some(pending) = &self.pending_folder {
            if !uris.contains(&pending.uri) {
                uris.push(pending.uri.clone());
            }
        }
        self.active_source = None;
        self.pending_folder = None;
        self.awaiting_open_file = false;
        self.source_error = None;
        self.settings.saved_source = None;
        self.reset_validation();
        match self.save_settings_now() {
            Ok(()) => {
                for uri in &uris {
                    self.release_uri(uri);
                }
                self.message = Some(
                    "Saved source cleared and its saved permission released. Staged files stay in app storage until a new folder is staged."
                        .into(),
                );
            }
            Err(e) => {
                self.message = Some(format!(
                    "Saved source cleared, but settings could not be saved: {e}"
                ));
            }
        }
    }

    fn diagnostics_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("EmblemWeave {}\n", env!("CARGO_PKG_VERSION")));
        out.push_str(&format!("commit: {}\n", env!("EW_BUILD_COMMIT")));
        out.push_str(&format!(
            "target: {}-{}\n",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
        out.push_str(&format!("Android SDK: {}\n", self.sdk));
        let rect = self.app.content_rect();
        out.push_str(&format!(
            "content rect px: left {} top {} right {} bottom {}\n",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        out.push_str(&format!(
            "safe-area insets pt: left {:.1} top {:.1} right {:.1} bottom {:.1}\n",
            self.insets.0, self.insets.1, self.insets.2, self.insets.3
        ));
        out.push_str(&format!(
            "data folder: {}\n",
            self.data_root
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "unavailable".into())
        ));
        out.push_str(&format!(
            "external files: {}\n",
            self.external
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "not mounted".into())
        ));
        match &self.probe {
            Some(probe) => out.push_str(&format!(
                "storage probe: {} ({})\n",
                if probe.ok { "passed" } else { "failed" },
                probe.detail
            )),
            None => out.push_str("storage probe: not run\n"),
        }
        match &self.native {
            Some(Ok(text)) => out.push_str(&format!("native runtime: {text}\n")),
            Some(Err(e)) => out.push_str(&format!("native runtime: {e}\n")),
            None => out.push_str("native runtime: not checked\n"),
        }
        match &self.active_source {
            Some(ActiveSource::Nup(n)) => out.push_str(&format!(
                "game source: nup {} ({}, validation working files about {}, {}, saved permission: {}) via {}\n",
                n.display_name,
                saf::format_bytes(n.size),
                saf::format_bytes(n.working_bytes),
                n.uri,
                n.persistent,
                n.link.display()
            )),
            Some(ActiveSource::Folder(f)) => out.push_str(&format!(
                "game source: staged folder {} ({} files, {}, {}, saved permission: {}) via {}\n",
                f.display_name,
                f.files,
                saf::format_bytes(f.bytes),
                f.uri,
                f.persistent,
                f.root.display()
            )),
            None => match &self.settings.saved_source {
                Some(s) => out.push_str(&format!(
                    "game source: saved {} \"{}\" not ready ({})\n",
                    s.kind, s.display_name, s.uri
                )),
                None => out.push_str("game source: none\n"),
            },
        }
        if let Some(p) = &self.pending_folder {
            out.push_str(&format!(
                "pending folder: {} ({}), stage state: {}\n",
                p.display_name, p.uri, self.poll.stage_state
            ));
        }
        out.push_str(&format!(
            "document bridge: {}\n",
            if self.saf.is_some() {
                format!(
                    "ready, picker state {}, folder state {}",
                    self.poll.state, self.poll.stage_state
                )
            } else {
                "unavailable".into()
            }
        ));
        if let Some(e) = &self.source_error {
            out.push_str(&format!("source error: {e}\n"));
        }
        match &self.validation {
            ValidationState::Idle => out.push_str("validation: not run\n"),
            ValidationState::Running => out.push_str("validation: running\n"),
            ValidationState::Done(Ok(summary)) => out.push_str(&format!(
                "validation: {} ({} checks, readable files: {}, bootable inputs: {})\n",
                summary.headline,
                summary.checks.len(),
                summary.files_readable,
                summary.bootable_inputs
            )),
            ValidationState::Done(Err(e)) => out.push_str(&format!("validation: failed: {e}\n")),
        }
        if let Some(w) = &self.config_warning {
            out.push_str(&format!("config warning: {w}\n"));
        }
        out
    }

    fn home(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        widgets::page_header(
            ui,
            p,
            "EmblemWeave for Android",
            "The native Android launcher shell. Game-data import through Android's document picker and validation work in this build; on-device building and play arrive in later milestones.",
        );
        widgets::section(ui, p, "What works now", |ui| {
            widgets::status_line(
                ui,
                p,
                Tone::Ok,
                "Launcher shell and settings",
                "The EmblemWeave egui interface runs on Android arm64-v8a. Settings stay in the app's private folder.",
            );
            match &self.native {
                Some(Ok(_)) => widgets::status_line(
                    ui,
                    p,
                    Tone::Ok,
                    "Native runtime platform layer",
                    "libweavecore.so is compiled for Android ARM64 and answered its platform self-check; details are under Diagnostics.",
                ),
                Some(Err(e)) => {
                    widgets::status_line(ui, p, Tone::Bad, "Native runtime platform layer", e)
                }
                None => widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Native runtime platform layer",
                    "Not checked yet.",
                ),
            }
            match &self.probe {
                Some(probe) if probe.ok => widgets::status_line(
                    ui,
                    p,
                    Tone::Ok,
                    "App storage",
                    &format!("The app-private workspace is writable; {}.", probe.detail),
                ),
                Some(probe) => widgets::status_line(ui, p, Tone::Bad, "App storage", &probe.detail),
                None => {
                    widgets::status_line(ui, p, Tone::Neutral, "App storage", "Not checked yet.")
                }
            }
            match (&self.active_source, &self.source_error) {
                (Some(ActiveSource::Nup(n)), _) => widgets::status_line(
                    ui,
                    p,
                    Tone::Ok,
                    "Game data source",
                    &format!(
                        "{} is open in place ({}). Details are under Storage.",
                        n.display_name,
                        saf::format_bytes(n.size)
                    ),
                ),
                (Some(ActiveSource::Folder(f)), _) => widgets::status_line(
                    ui,
                    p,
                    Tone::Ok,
                    "Game data source",
                    &format!(
                        "{} is staged in app storage ({} files, {}). Details are under Storage.",
                        f.display_name,
                        f.files,
                        saf::format_bytes(f.bytes)
                    ),
                ),
                (None, Some(e)) => widgets::status_line(ui, p, Tone::Bad, "Game data source", e),
                (None, None) => widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Game data source",
                    "No source is selected. Open Storage to choose a .nup package or an extracted folder.",
                ),
            }
            match &self.validation {
                ValidationState::Done(Ok(summary)) => widgets::status_line(
                    ui,
                    p,
                    tone_of(summary.worst),
                    "Game-data validation",
                    &summary.headline,
                ),
                ValidationState::Done(Err(e)) => {
                    widgets::status_line(ui, p, Tone::Bad, "Game-data validation", e)
                }
                ValidationState::Running => widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Game-data validation",
                    "Checking the selected source...",
                ),
                ValidationState::Idle => widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Game-data validation",
                    "No source has been validated yet.",
                ),
            }
            widgets::status_line(
                ui,
                p,
                Tone::Neutral,
                "Game build and play",
                "On-device building and the Vulkan runtime are under feasibility work; see docs/ANDROID_FEASIBILITY.md.",
            );
        });
        let mut run_probe = false;
        let mut run_native = false;
        widgets::section(ui, p, "Checks", |ui| {
            if widgets::primary_button(ui, p, "Run storage probe", true).clicked() {
                run_probe = true;
            }
            ui.add_space(theme::SPACE_S);
            if widgets::button(ui, p, "Check native runtime again", true).clicked() {
                run_native = true;
            }
        });
        if run_probe {
            self.probe = Some(storage_probe(self.data_root.as_deref()));
        }
        if run_native {
            self.native = Some(native_report());
        }
        widgets::section(ui, p, "Milestones", |ui| {
            for (label, detail, tone) in [
                (
                    "A · Feasibility audit",
                    "documented in docs/ANDROID_FEASIBILITY.md",
                    Tone::Ok,
                ),
                (
                    "B · Installable APK and launcher shell",
                    "this build; install and on-device runs are not yet validated",
                    Tone::Accent,
                ),
                (
                    "C · SDL3 activity and Vulkan presentation",
                    "planned; needs the S23 Ultra",
                    Tone::Neutral,
                ),
                (
                    "D · Native runtime for Android ARM64",
                    "platform layer built and checked here; full runtime planned",
                    Tone::Accent,
                ),
                (
                    "E · Storage Access Framework import",
                    "picker, saved permissions, seekable .nup access, folder staging, preflight and validation in this build; on-device check pending",
                    Tone::Accent,
                ),
                (
                    "F · On-device build experiment",
                    "planned; the feasibility gate",
                    Tone::Neutral,
                ),
                (
                    "G–J · Full build, gameplay, mods, stability",
                    "planned after the feasibility gate",
                    Tone::Neutral,
                ),
            ] {
                widgets::status_line(ui, p, tone, label, detail);
                ui.add_space(theme::SPACE_XS);
            }
        });
    }

    fn storage(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        widgets::page_header(
            ui,
            p,
            "Storage",
            "App-private workspace, game-data source through Android's document picker, storage preflight and validation.",
        );
        widgets::section(ui, p, "App-private workspace", |ui| {
            kv_wrap(
                ui,
                p,
                "Data folder",
                &self
                    .data_root
                    .as_ref()
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| "unavailable".into()),
            );
            kv_wrap(
                ui,
                p,
                "External files",
                &self
                    .external
                    .as_ref()
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| "not mounted".into()),
            );
            match self.data_root.as_deref().and_then(free_bytes) {
                Some(bytes) => kv_wrap(ui, p, "Free space", &saf::format_bytes(bytes)),
                None => kv_wrap(ui, p, "Free space", "unavailable"),
            }
            if let Some(probe) = &self.probe {
                widgets::status_line(
                    ui,
                    p,
                    if probe.ok { Tone::Ok } else { Tone::Bad },
                    if probe.ok {
                        "Storage probe passed"
                    } else {
                        "Storage probe failed"
                    },
                    &probe.detail,
                );
            }
            ui.add_space(theme::SPACE_S);
            if widgets::primary_button(ui, p, "Run storage probe", true).clicked() {
                self.probe = Some(storage_probe(self.data_root.as_deref()));
            }
        });

        let mut pick: Option<SourceKind> = None;
        let mut forget = false;
        let mut discard_pending = false;
        let mut scan_again = false;
        let mut stage_now = false;
        let mut cancel_worker = false;
        let mut validate_again = false;

        widgets::section(ui, p, "Game data source", |ui| {
            if let Some(e) = &self.poll_error {
                widgets::status_line(ui, p, Tone::Bad, "Document bridge", e);
            }
            if let Some(err) = &self.source_error {
                widgets::status_line(ui, p, Tone::Bad, "Source problem", err);
            }
            match &self.active_source {
                Some(ActiveSource::Nup(n)) => {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Ok,
                        "Package ready (read in place)",
                        &format!(
                            "{} · {} · {} · validation working files about {}.",
                            n.display_name,
                            saf::format_bytes(n.size),
                            if n.persistent {
                                "Android kept read access across restarts"
                            } else {
                                "access applies to this session only"
                            },
                            saf::format_bytes(n.working_bytes)
                        ),
                    );
                    kv_wrap(ui, p, "Opened through", &n.link.display().to_string());
                }
                Some(ActiveSource::Folder(f)) => {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Ok,
                        "Folder staged in app storage",
                        &format!(
                            "{} · {} files · {} · {}.",
                            f.display_name,
                            f.files,
                            saf::format_bytes(f.bytes),
                            if f.persistent {
                                "Android kept read access across restarts"
                            } else {
                                "source permission applies to this session only"
                            }
                        ),
                    );
                    kv_wrap(ui, p, "Staged at", &f.root.display().to_string());
                }
                None => {
                    let picking = self.pick_in_progress.is_some() || self.poll.state == "picking";
                    if !picking && self.pending_folder.is_none() {
                        widgets::status_line(
                            ui,
                            p,
                            Tone::Neutral,
                            "No game data source",
                            "Choose a decrypted .nup package (read in place, no copy) or an extracted game folder (copied into app storage after a space check).",
                        );
                    }
                }
            }
            if self.pick_in_progress.is_some() || self.poll.state == "picking" {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Document picker is open",
                    "Choose a source in Android's picker. Access is kept for the source where the provider allows it.",
                );
            }

            if let Some(pending) = &self.pending_folder {
                let busy = self.poll.busy();
                let stage_state = self.poll.stage_state.as_str();
                widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Selected folder (not staged yet)",
                    &format!(
                        "{} · {}",
                        pending.display_name,
                        if pending.persistent {
                            "Android kept read access across restarts"
                        } else {
                            "access applies to this session only"
                        }
                    ),
                );
                if pending.scanning && stage_state == "scanning" {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Neutral,
                        "Checking folder",
                        &format!(
                            "Found {} files ({}) in {} folders so far. {} file(s) have no reported size.",
                            self.poll.scan_files,
                            saf::format_bytes(self.poll.scan_bytes),
                            self.poll.scan_dirs,
                            self.poll.scan_unknown
                        ),
                    );
                    if widgets::button(ui, p, "Cancel folder check", true).clicked() {
                        cancel_worker = true;
                    }
                } else if let Some(err) = &pending.scan_error {
                    widgets::status_line(ui, p, Tone::Bad, "Folder check failed", err);
                    if widgets::button(ui, p, "Check folder again", !busy).clicked() {
                        scan_again = true;
                    }
                } else if let Some(scan) = &pending.scan {
                    if stage_state == "staging" {
                        let fraction = if self.poll.stage_total > 0 {
                            (self.poll.stage_bytes as f32 / self.poll.stage_total as f32).min(1.0)
                        } else {
                            0.0
                        };
                        widgets::status_line(
                            ui,
                            p,
                            Tone::Neutral,
                            "Staging folder",
                            &format!(
                                "{} of {} known copied ({} files). Keep the app open.",
                                saf::format_bytes(self.poll.stage_bytes),
                                saf::format_bytes(self.poll.stage_total),
                                self.poll.stage_files
                            ),
                        );
                        ui.add(egui::ProgressBar::new(fraction).text(format!(
                            "{} / {}",
                            saf::format_bytes(self.poll.stage_bytes),
                            saf::format_bytes(self.poll.stage_total)
                        )));
                        if widgets::button(ui, p, "Cancel staging", true).clicked() {
                            cancel_worker = true;
                        }
                    } else {
                        widgets::status_line(
                            ui,
                            p,
                            Tone::Ok,
                            "Folder check finished",
                            &format!(
                                "{} files ({}) in {} folders; {} file(s) have no reported size.",
                                scan.files,
                                saf::format_bytes(scan.bytes),
                                scan.dirs,
                                scan.unknown
                            ),
                        );
                        let check = saf::preflight_staging(
                            self.data_root.as_deref().and_then(free_bytes),
                            scan.bytes,
                            scan.unknown,
                        );
                        widgets::status_line(
                            ui,
                            p,
                            if check.ok { Tone::Ok } else { Tone::Bad },
                            &check.headline,
                            &check.detail,
                        );
                        if let Some(err) = &pending.stage_error {
                            widgets::status_line(ui, p, Tone::Bad, "Staging did not complete", err);
                        }
                        if check.ok
                            && widgets::primary_button(
                                ui,
                                p,
                                if pending.stage_error.is_some() {
                                    "Stage folder again"
                                } else {
                                    "Stage folder into app storage"
                                },
                                !busy,
                            )
                            .clicked()
                        {
                            stage_now = true;
                        }
                    }
                } else if busy {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Neutral,
                        "Folder work in progress",
                        "Waiting for the folder check to report...",
                    );
                }
                ui.add_space(theme::SPACE_S);
                if !busy && widgets::button(ui, p, "Discard folder selection", true).clicked() {
                    discard_pending = true;
                }
            }

            ui.add_space(theme::SPACE_S);
            let busy = self.poll.busy() || self.pick_in_progress.is_some();
            let bridge_ok = self.saf.is_some();
            let can_pick = !busy && bridge_ok;
            if widgets::button(ui, p, "Choose .nup package", can_pick).clicked() {
                pick = Some(SourceKind::Nup);
            }
            if widgets::button(ui, p, "Choose extracted game folder", can_pick).clicked() {
                pick = Some(SourceKind::Folder);
            }
            if (self.active_source.is_some() || self.settings.saved_source.is_some())
                && !busy
                && widgets::button(ui, p, "Forget saved source", true).clicked()
            {
                forget = true;
            }
            if !bridge_ok && self.saf.is_none() {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Bad,
                    "Picker unavailable",
                    "The document bridge did not start. Restart the app. If the problem stays, copy diagnostics from the Diagnostics tab.",
                );
            }
        });

        widgets::section(ui, p, "Game-data validation", |ui| {
            let Some(source) = &self.active_source else {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Not checked",
                    "Choose a .nup package or stage an extracted folder to run the existing EmblemWeave game-data checks.",
                );
                if self.pending_folder.is_some() {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Neutral,
                        "Folder not staged yet",
                        "Validation runs after the folder is staged in app storage.",
                    );
                }
                return;
            };
            kv_wrap(
                ui,
                p,
                "Validated path",
                &source.path().display().to_string(),
            );
            kv_wrap(ui, p, "Source kind", source.kind().label());
            match &self.validation {
                ValidationState::Idle => {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Neutral,
                        "Not checked yet",
                        "Run validation to read the source and report what it contains.",
                    );
                }
                ValidationState::Running => {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Neutral,
                        "Checking game data",
                        "Reading the source and running the existing EmblemWeave checks in the background...",
                    );
                    ui.spinner();
                }
                ValidationState::Done(Err(e)) => {
                    widgets::status_line(ui, p, Tone::Bad, "Validation failed", e);
                }
                ValidationState::Done(Ok(summary)) => {
                    widgets::status_line(
                        ui,
                        p,
                        tone_of(summary.worst),
                        &summary.headline,
                        &format!(
                            "{} checks · readable files: {} · bootable inputs: {}",
                            summary.checks.len(),
                            if summary.files_readable { "yes" } else { "no" },
                            if summary.bootable_inputs {
                                "present"
                            } else {
                                "missing"
                            }
                        ),
                    );
                    if let Some((title, version)) = &summary.title {
                        kv_wrap(ui, p, "Title", &format!("{title} (version {version})"));
                    }
                    if let Some(id) = &summary.title_id {
                        kv_wrap(ui, p, "Title ID", id);
                    }
                    ui.add_space(theme::SPACE_XS);
                    for check in &summary.checks {
                        widgets::status_line(
                            ui,
                            p,
                            tone_of(check.tone),
                            &check.label,
                            &check.detail,
                        );
                    }
                }
            }
            ui.add_space(theme::SPACE_S);
            let running = matches!(self.validation, ValidationState::Running);
            if widgets::button(ui, p, "Validate again", !running).clicked() {
                validate_again = true;
            }
        });

        // Apply the actions collected from the Storage tab.
        if let Some(kind) = pick {
            self.source_error = None;
            self.last_taken_fd = None;
            self.pick_in_progress = Some(kind);
            let result = self
                .saf
                .as_ref()
                .map(|bridge| bridge.pick(kind))
                .unwrap_or_else(|| Err("the document bridge is not available".into()));
            if let Err(e) = result {
                self.pick_in_progress = None;
                self.source_error = Some(format!("The document picker could not open: {e}"));
            }
        }
        if discard_pending {
            if let Some(pending) = self.pending_folder.take() {
                let is_saved = self
                    .settings
                    .saved_source
                    .as_ref()
                    .is_some_and(|s| s.uri == pending.uri);
                if !is_saved {
                    self.release_uri(&pending.uri);
                }
            }
            self.source_error = None;
            self.message = Some("Folder selection discarded. Nothing was staged.".into());
        }
        if scan_again {
            let uri = self.pending_folder.as_mut().map(|pending| {
                pending.scan = None;
                pending.scan_error = None;
                pending.stage_error = None;
                pending.scanning = true;
                pending.request = None;
                pending.uri.clone()
            });
            if let Some(uri) = uri {
                let result = self
                    .saf
                    .as_ref()
                    .map(|bridge| bridge.scan_folder(&uri))
                    .unwrap_or_else(|| Err("the document bridge is not available".into()));
                if let Err(e) = result {
                    if let Some(pending) = self.pending_folder.as_mut() {
                        pending.scanning = false;
                        pending.scan_error = Some(format!("The folder check could not start: {e}"));
                    }
                }
            }
        }
        if stage_now {
            let free = self.data_root.as_deref().and_then(free_bytes);
            let dest = self
                .data_root
                .as_ref()
                .map(|r| r.join("source").join("game").display().to_string());
            let mut action: Option<(String, String)> = None;
            if let Some(pending) = self.pending_folder.as_mut() {
                if let Some(scan) = pending.scan.clone() {
                    let check = saf::preflight_staging(free, scan.bytes, scan.unknown);
                    if !check.ok {
                        pending.stage_error = Some(format!("{} {}", check.headline, check.detail));
                    } else if let Some(dest) = dest {
                        pending.stage_error = None;
                        pending.scanning = false;
                        pending.request = None;
                        action = Some((pending.uri.clone(), dest));
                    } else {
                        pending.stage_error = Some("The app data folder is not available.".into());
                    }
                }
            }
            if let Some((uri, dest)) = action {
                let result = self
                    .saf
                    .as_ref()
                    .map(|bridge| bridge.stage_folder(&uri, &dest))
                    .unwrap_or_else(|| Err("the document bridge is not available".into()));
                match result {
                    Ok(()) => {
                        self.message = Some(
                            "Staging started. Keep the app open until the copy finishes.".into(),
                        );
                    }
                    Err(e) => {
                        if let Some(pending) = self.pending_folder.as_mut() {
                            pending.stage_error =
                                Some(format!("Folder staging could not start: {e}"));
                        }
                    }
                }
            }
        }
        if cancel_worker {
            match self.saf.as_ref().map(|bridge| bridge.cancel()) {
                Some(Ok(())) => self.message = Some("Cancelling folder work...".into()),
                Some(Err(e)) => self.message = Some(format!("Cancel request failed: {e}")),
                None => {}
            }
        }
        if forget {
            self.forget_source();
        }
        if validate_again {
            self.start_validation_for_active();
        }
        widgets::section(ui, p, "Before a build", |ui| {
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Storage plan",
                "An extracted game dump is about 27 GiB. A full build also needs temporary space for lifted C++ sources and object files. The folder preflight above keeps a 512 MiB working margin free. Check the free space before importing or building.",
            );
        });
    }

    fn diagnostics(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        widgets::page_header(
            ui,
            p,
            "Diagnostics",
            "Build identity, storage state and the native runtime self-check.",
        );
        let report = self.diagnostics_text();
        widgets::section(ui, p, "Build", |ui| {
            kv_wrap(ui, p, "Version", env!("CARGO_PKG_VERSION"));
            kv_wrap(ui, p, "Commit", env!("EW_BUILD_COMMIT"));
            kv_wrap(
                ui,
                p,
                "Target",
                &format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            );
            kv_wrap(ui, p, "Android SDK", &self.sdk.to_string());
            let rect = self.app.content_rect();
            kv_wrap(
                ui,
                p,
                "Activity content rect (px)",
                &format!(
                    "left {} · top {} · right {} · bottom {}",
                    rect.left, rect.top, rect.right, rect.bottom
                ),
            );
            kv_wrap(
                ui,
                p,
                "Safe-area insets (pt)",
                &format!(
                    "left {:.1} · top {:.1} · right {:.1} · bottom {:.1}",
                    self.insets.0, self.insets.1, self.insets.2, self.insets.3
                ),
            );
        });
        let mut refresh_native = false;
        widgets::section(ui, p, "Native runtime bridge", |ui| {
            match &self.native {
                Some(Ok(text)) => {
                    mono_block(ui, p, text);
                }
                Some(Err(e)) => {
                    widgets::status_line(ui, p, Tone::Bad, "Native runtime bridge", e);
                }
                None => {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Neutral,
                        "Native runtime bridge",
                        "Not checked yet.",
                    );
                }
            }
            ui.add_space(theme::SPACE_S);
            if widgets::button(ui, p, "Refresh native check", true).clicked() {
                refresh_native = true;
            }
        });
        if refresh_native {
            self.native = Some(native_report());
        }
        let mut run_probe = false;
        widgets::section(ui, p, "Storage probe", |ui| {
            match &self.probe {
                Some(probe) => {
                    mono_block(
                        ui,
                        p,
                        &format!(
                            "{}\n{}: {}",
                            if probe.ok { "passed" } else { "failed" },
                            probe.root,
                            probe.detail
                        ),
                    );
                }
                None => {
                    widgets::status_line(ui, p, Tone::Neutral, "Storage probe", "Not run yet.");
                }
            }
            ui.add_space(theme::SPACE_S);
            if widgets::button(ui, p, "Run storage probe", true).clicked() {
                run_probe = true;
            }
        });
        if run_probe {
            self.probe = Some(storage_probe(self.data_root.as_deref()));
        }
        widgets::section(ui, p, "Copyable report", |ui| {
            mono_block(ui, p, &report);
            ui.add_space(theme::SPACE_S);
            if widgets::button(ui, p, "Copy diagnostics", true).clicked() {
                ui.ctx().copy_text(report.clone());
                self.message = Some("Diagnostics copied to the clipboard.".into());
            }
        });
        if let Some(warning) = &self.config_warning {
            widgets::section(ui, p, "Config warning", |ui| {
                widgets::status_line(ui, p, Tone::Warn, "Configuration", warning);
            });
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        widgets::page_header(
            ui,
            p,
            "Settings",
            "Appearance and Android build settings. The shared EmblemWeave configuration format is preserved.",
        );
        let mut change_theme = false;
        widgets::section(ui, p, "Appearance", |ui| {
            kv_wrap(ui, p, "Theme", self.config.theme.label());
            ui.label(
                egui::RichText::new(self.config.theme.detail())
                    .size(12.5)
                    .color(p.muted),
            );
            ui.add_space(theme::SPACE_S);
            if widgets::button(ui, p, "Change theme", true).clicked() {
                change_theme = true;
            }
        });
        if change_theme {
            let current = theme::Scheme::ALL
                .iter()
                .position(|s| *s == self.config.theme)
                .unwrap_or(0);
            self.config.theme = theme::Scheme::ALL[(current + 1) % theme::Scheme::ALL.len()];
            self.config.theme_follows_system = false;
            theme::apply(ui.ctx(), self.config.theme);
            self.save_config();
        }
        let mut fewer = false;
        let mut more = false;
        widgets::section(ui, p, "Build concurrency", |ui| {
            kv_wrap(
                ui,
                p,
                "Compile jobs",
                &self.settings.compile_jobs.to_string(),
            );
            ui.label(
                egui::RichText::new(
                    "Limits compiler jobs for the on-device build (milestones F and G). The limit leaves memory for Android and the launcher.",
                )
                .size(12.5)
                .color(p.muted),
            );
            ui.add_space(theme::SPACE_S);
            ui.horizontal(|ui| {
                if widgets::button(ui, p, "Fewer jobs", self.settings.compile_jobs > 1).clicked() {
                    fewer = true;
                }
                if widgets::button(ui, p, "More jobs", self.settings.compile_jobs < 8).clicked() {
                    more = true;
                }
            });
        });
        if fewer {
            self.settings.compile_jobs -= 1;
            self.save_settings();
        }
        if more {
            self.settings.compile_jobs += 1;
            self.save_settings();
        }
        widgets::section(ui, p, "Files", |ui| {
            kv_wrap(
                ui,
                p,
                "Shared config",
                &crate::config::Config::path()
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| "unavailable".into()),
            );
            kv_wrap(
                ui,
                p,
                "Android settings",
                &self
                    .data_root
                    .as_ref()
                    .map(|r| r.join(SETTINGS_FILE).display().to_string())
                    .unwrap_or_else(|| "unavailable".into()),
            );
            if widgets::button(ui, p, "Save settings now", true).clicked() {
                self.save_config();
                self.save_settings();
            }
        });
    }
}

fn kv_wrap(ui: &mut egui::Ui, p: &theme::Palette, key: &str, value: &str) {
    ui.label(egui::RichText::new(key).size(12.0).color(p.muted));
    ui.add(
        egui::Label::new(
            egui::RichText::new(value)
                .font(theme::mono(12.0))
                .color(p.ink),
        )
        .wrap(),
    );
    ui.add_space(theme::SPACE_XS);
}

fn mono_block(ui: &mut egui::Ui, p: &theme::Palette, text: &str) {
    egui::Frame::new()
        .fill(p.bg_deep)
        .stroke(egui::Stroke::new(1.0, p.line))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_S))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .font(theme::mono(11.5))
                        .color(p.body),
                )
                .wrap(),
            );
        });
}

impl eframe::App for AndroidShell {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // eframe 0.38 gives each app the root Ui; panels are shown inside it.
        let ctx = ui.ctx().clone();
        let p = self.config.theme.palette();
        self.poll_saf();
        self.poll_validation();
        if self.poll.busy()
            || self.pick_in_progress.is_some()
            || matches!(self.validation, ValidationState::Running)
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Keep content clear of the status bar, camera cutout and gesture bar.
        // GameActivity's content rectangle is re-read every frame, so rotation,
        // cutout changes and the soft keyboard move the padding with them.
        let (safe_left, safe_top, safe_right, safe_bottom) = self.safe_insets(&ctx);
        self.insets = (safe_left, safe_top, safe_right, safe_bottom);
        let top_pad = safe_top + 10.0;
        let bottom_pad = safe_bottom + 14.0;
        let side_margin = |points: f32| points.round().clamp(0.0, 127.0) as i8;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin {
                left: side_margin(safe_left),
                right: side_margin(safe_right),
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.add_space(top_pad);
                        ui.horizontal(|ui| {
                            crate::logo::show_lockup(ui, &p, 128.0);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    widgets::pill(ui, &p, "Android · arm64-v8a", Tone::Accent);
                                },
                            );
                        });
                        ui.add_space(theme::SPACE_M);
                        let width = ui.available_width();
                        let gap = theme::SPACE_S;
                        let tab_width = ((width - gap) / 2.0).max(120.0);
                        egui::Grid::new("android-tabs")
                            .num_columns(2)
                            .spacing([gap, gap])
                            .show(ui, |ui| {
                                for (i, tab) in
                                    [Tab::Home, Tab::Storage, Tab::Diagnostics, Tab::Settings]
                                        .into_iter()
                                        .enumerate()
                                {
                                    let selected = self.tab == tab;
                                    let text = egui::RichText::new(tab.label())
                                        .font(theme::semibold(15.0))
                                        .color(if selected { p.accent_hi } else { p.ink });
                                    let mut button = egui::Button::new(text)
                                        .min_size(egui::vec2(tab_width, 46.0))
                                        .corner_radius(theme::RADIUS_S);
                                    if selected {
                                        button = button
                                            .fill(theme::alpha(p.accent, 38))
                                            .stroke(egui::Stroke::new(1.0, p.accent));
                                    }
                                    if ui.add(button).clicked() {
                                        self.tab = tab;
                                    }
                                    if i % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                        ui.add_space(theme::SPACE_M);
                        match self.tab {
                            Tab::Home => self.home(ui, &p),
                            Tab::Storage => self.storage(ui, &p),
                            Tab::Diagnostics => self.diagnostics(ui, &p),
                            Tab::Settings => self.settings(ui, &p),
                        }
                        if let Some(message) = &self.message {
                            widgets::status_line(ui, &p, Tone::Accent, "Status", message);
                            ui.add_space(theme::SPACE_M);
                        }
                        ui.add_space(bottom_pad);
                    });
            });
    }
}
