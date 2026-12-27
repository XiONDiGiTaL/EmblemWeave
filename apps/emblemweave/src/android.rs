//! The Android launcher shell.
//!
//! Milestone B of the Android port: the EmblemWeave egui design system, theme,
//! configuration and storage diagnostics run inside an Android Activity through
//! eframe's winit GameActivity backend. The shell is honest about what has not
//! arrived yet: the Storage Access Framework picker (milestone E), the on-device
//! build (F/G), and the Vulkan game runtime (C/H) are named as unavailable or
//! planned, never shown as working. `docs/ANDROID_FEASIBILITY.md` is the
//! feasibility record behind the milestone list.

use crate::theme;
use crate::widgets::{self, Tone};
use eframe::egui;
use std::path::{Path, PathBuf};
use winit::platform::android::activity::AndroidApp;

const SETTINGS_FILE: &str = "android-settings.json";
const BINARY_NAME: &str = "libfefw_rt.so";
const REPORT_SYMBOL: &str = "fefw_android_platform_report";

const SCHEMES: [theme::Scheme; 7] = [
    theme::Scheme::Xion,
    theme::Scheme::Arcade,
    theme::Scheme::Fe,
    theme::Scheme::Ember,
    theme::Scheme::Verdant,
    theme::Scheme::Frost,
    theme::Scheme::Light,
];

fn default_jobs() -> u32 {
    2
}

/// Android-only launcher settings. The shared `config.json` keeps the normal
/// EmblemWeave preferences; this file holds the knobs that only the Android
/// build consumes.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct AndroidSettings {
    /// Compiler jobs for the on-device build (milestones F and G).
    #[serde(default = "default_jobs")]
    compile_jobs: u32,
    /// The game-data source chosen in the Storage Access Framework (milestone E).
    #[serde(default)]
    selected_source: Option<String>,
    #[serde(default)]
    selected_source_kind: Option<String>,
}

impl Default for AndroidSettings {
    fn default() -> Self {
        Self {
            compile_jobs: default_jobs(),
            selected_source: None,
            selected_source_kind: None,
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

/// Ask the NDK-built runtime platform layer (`libfefw_rt.so`, packaged in this
/// APK) for its self-check report. The library is found by soname in the app's
/// own linker namespace; a missing library or export is reported, not hidden.
fn native_report() -> Result<String, String> {
    use std::ffi::{c_char, CStr};
    unsafe {
        let lib = libc::dlopen(
            c"libfefw_rt.so".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if lib.is_null() {
            let err = libc::dlerror();
            let why = if err.is_null() {
                "dlopen returned no error text".to_string()
            } else {
                CStr::from_ptr(err).to_string_lossy().into_owned()
            };
            return Err(format!("{BINARY_NAME} did not load: {why}"));
        }
        let sym = libc::dlsym(lib, c"fefw_android_platform_report".as_ptr());
        if sym.is_null() {
            return Err(format!(
                "{BINARY_NAME} has no {REPORT_SYMBOL} export (stale library?)"
            ));
        }
        let report: extern "C" fn(*mut c_char, usize) -> i32 = std::mem::transmute(sym);
        let mut buf = [0u8; 4096];
        let n = report(buf.as_mut_ptr().cast::<c_char>(), buf.len());
        if n < 0 {
            return Err(format!("{BINARY_NAME} platform report failed"));
        }
        let text = CStr::from_ptr(buf.as_ptr().cast::<c_char>())
            .to_string_lossy()
            .into_owned();
        if text.is_empty() {
            return Err(format!("{BINARY_NAME} returned an empty platform report"));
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
    picker_problem: Option<String>,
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
            picker_problem: None,
            message: None,
        };
        shell.native = Some(native_report());
        shell.probe = Some(storage_probe(shell.data_root.as_deref()));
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

    fn save_settings(&mut self) {
        let Some(root) = &self.data_root else {
            self.message = Some("Android settings could not be saved: no data folder.".into());
            return;
        };
        let path = root.join(SETTINGS_FILE);
        let result = std::fs::create_dir_all(root)
            .and_then(|_| serde_json::to_string_pretty(&self.settings).map_err(std::io::Error::other))
            .and_then(|text| std::fs::write(&path, text));
        self.message = Some(match result {
            Ok(()) => format!("Android settings saved to {}.", path.display()),
            Err(e) => format!("Android settings could not be saved: {e}"),
        });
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
            "The native Android launcher shell. Import, build and play arrive in later milestones; this build proves the shell, storage and native platform layer.",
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
                    "libfefw_rt.so is compiled for Android ARM64 and answered its platform self-check; details are under Diagnostics.",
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
                Some(probe) => widgets::status_line(
                    ui,
                    p,
                    Tone::Bad,
                    "App storage",
                    &probe.detail,
                ),
                None => widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "App storage",
                    "Not checked yet.",
                ),
            }
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Game data import",
                "Android's document picker and staging are the next step (milestone E). No source is selected yet.",
            );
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
                    "planned",
                    Tone::Neutral,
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
            "App-private workspace, free space and the game-data source.",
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
                Some(bytes) => kv_wrap(ui, p, "Free space", &gib(bytes)),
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
        let mut pick_file = false;
        let mut pick_folder = false;
        widgets::section(ui, p, "Game data source", |ui| {
            kv_wrap(
                ui,
                p,
                "Selected source",
                self.settings
                    .selected_source
                    .as_deref()
                    .unwrap_or("none"),
            );
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Document picker",
                "Android's Storage Access Framework picker is not connected yet (milestone E). A chosen source will be remembered across restarts.",
            );
            ui.add_space(theme::SPACE_S);
            if widgets::button(ui, p, "Choose .nup package", true).clicked() {
                pick_file = true;
            }
            if widgets::button(ui, p, "Choose extracted game folder", true).clicked() {
                pick_folder = true;
            }
        });
        if pick_file {
            let _ = crate::pickers::FileDialog::new()
                .set_title("Choose a decrypted .nup package")
                .add_filter("Nintendo package", &["nup"])
                .pick_file();
            self.picker_problem = crate::pickers::android::last_problem();
        }
        if pick_folder {
            let _ = crate::pickers::FileDialog::new()
                .set_title("Choose the extracted game folder")
                .pick_folder();
            self.picker_problem = crate::pickers::android::last_problem();
        }
        if let Some(why) = &self.picker_problem {
            widgets::section(ui, p, "Picker result", |ui| {
                widgets::status_line(ui, p, Tone::Warn, "No source selected", why);
            });
        }
        widgets::section(ui, p, "Before a build", |ui| {
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Storage plan",
                "An extracted game dump is about 27 GiB. A full build also needs temporary space for lifted C++ sources and object files. Check the free space above before importing or building.",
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
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Neutral,
                        "Storage probe",
                        "Not run yet.",
                    );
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
            let current = SCHEMES
                .iter()
                .position(|s| *s == self.config.theme)
                .unwrap_or(0);
            self.config.theme = SCHEMES[(current + 1) % SCHEMES.len()];
            self.config.theme_follows_system = false;
            theme::apply(ui.ctx(), self.config.theme);
            self.save_config();
        }
        let mut fewer = false;
        let mut more = false;
        widgets::section(ui, p, "Build concurrency", |ui| {
            kv_wrap(ui, p, "Compile jobs", &self.settings.compile_jobs.to_string());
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
        // Keep content clear of the status bar, camera cutout and gesture bar.
        // GameActivity's content rectangle is re-read every frame, so rotation,
        // cutout changes and the soft keyboard move the padding with them.
        let (safe_left, safe_top, safe_right, safe_bottom) = self.safe_insets(&ctx);
        self.insets = (safe_left, safe_top, safe_right, safe_bottom);
        let top_pad = safe_top + 10.0;
        let bottom_pad = safe_bottom + 14.0;
        let side_margin = |points: f32| points.round().clamp(0.0, 127.0) as i8;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new().fill(p.bg).inner_margin(egui::Margin {
                    left: side_margin(safe_left),
                    right: side_margin(safe_right),
                    top: 0,
                    bottom: 0,
                }),
            )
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
                                for (i, tab) in [
                                    Tab::Home,
                                    Tab::Storage,
                                    Tab::Diagnostics,
                                    Tab::Settings,
                                ]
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
