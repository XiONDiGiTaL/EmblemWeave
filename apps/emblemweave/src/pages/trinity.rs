//! Trinity: the shared plugin layer across EmblemWeave, fefw-recomp and
//! ObeliskChamber. It lives inside the Mods page now (a folded "Trinity
//! Installed" section) and reads the same catalog and prefix registry as the
//! two Tauri launchers, drawn with EmblemWeave's own widgets.

use crate::mods::{Api, Mod};
use crate::theme::{self, alpha, Palette};
use crate::trinity_update::{self, RuntimeEvidence};
use crate::widgets::{self, Tone};
use eframe::egui::{self, Color32, RichText};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

const CATALOG: &str = include_str!("trinity_catalog.json");
const PREFIXES: &str = include_str!("trinity_prefixes.json");
const LOGO: &[u8] = include_bytes!("../../assets/trinity.png");
const REPO_URL: &str = "https://github.com/XiONDiGiTaL/Trinity";
const DOCS_URL: &str = "https://github.com/XiONDiGiTaL/Trinity/blob/main/docs/REGISTRY.md";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    Available,
    Updating,
    Current,
    Failed,
}

enum Event {
    Checked(Result<trinity_update::Release, String>),
    Installed(Result<trinity_update::InstallReport, String>),
}

/// The Mods page's Trinity state. One check or install runs at a time; the
/// worker owns all network and disk work so the page never blocks.
#[derive(Default)]
pub struct Ui {
    phase: Phase,
    release: Option<trinity_update::Release>,
    error: Option<String>,
    notice: Option<String>,
    checked: Option<SystemTime>,
    integrity: Option<trinity_update::Integrity>,
    runtime: Option<(Instant, RuntimeEvidence)>,
    rx: Option<Receiver<Event>>,
    refresh: bool,
}

impl Ui {
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Take the "the mods folder changed" signal after an install.
    pub fn take_refresh(&mut self) -> bool {
        std::mem::take(&mut self.refresh)
    }

    fn poll(&mut self, ctx: &egui::Context, core: Option<&Mod>) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok(Event::Checked(Ok(release))) => {
                self.phase = if core
                    .and_then(|m| crate::updater::parse_version(&m.version()))
                    .is_some_and(|installed| release.version > installed)
                {
                    Phase::Available
                } else {
                    Phase::Current
                };
                self.release = Some(release);
                self.checked = Some(SystemTime::now());
                self.error = None;
                self.rx = None;
            }
            Ok(Event::Checked(Err(error))) => {
                self.phase = Phase::Failed;
                self.error = Some(error);
                self.rx = None;
            }
            Ok(Event::Installed(Ok(report))) => {
                self.phase = Phase::Current;
                self.notice = Some(format!(
                    "Trinity {} is installed and verified.",
                    report.version
                ));
                self.error = None;
                self.checked = Some(SystemTime::now());
                self.integrity = None;
                self.runtime = None;
                self.refresh = true;
                self.rx = None;
            }
            Ok(Event::Installed(Err(error))) => {
                self.phase = Phase::Failed;
                self.error = Some(error);
                self.rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.phase = Phase::Failed;
                self.error = Some("the Trinity update worker stopped without a result".into());
                self.rx = None;
            }
        }
        if self.rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn start_check(&mut self, ctx: &egui::Context, target: Option<PathBuf>) {
        if self.busy() {
            return;
        }
        self.phase = Phase::Checking;
        self.error = None;
        self.notice = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = trinity_update::check_latest(target.as_deref());
            let _ = tx.send(Event::Checked(result));
            ctx.request_repaint();
        });
    }

    fn start_install(
        &mut self,
        ctx: &egui::Context,
        target: PathBuf,
        removed: PathBuf,
        release: trinity_update::Release,
    ) {
        if self.busy() {
            return;
        }
        if crate::platform::game_running() {
            self.phase = Phase::Failed;
            self.error = Some(
                "Close the game before updating Trinity Core: it holds the loaded library.".into(),
            );
            return;
        }
        self.phase = Phase::Updating;
        self.error = None;
        self.notice = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let payload = trinity_update::download(&release)?;
                // The game can start while the download runs; check again at
                // the only point where its library would be replaced.
                trinity_update::install_payload(
                    &payload,
                    &target,
                    &removed,
                    &release,
                    crate::platform::game_running(),
                )
            })();
            let _ = tx.send(Event::Installed(result));
            ctx.request_repaint();
        });
    }

    fn runtime(&mut self) -> Option<&RuntimeEvidence> {
        let stale = self
            .runtime
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(5));
        if stale {
            self.runtime = trinity_update::runtime_evidence().map(|e| (Instant::now(), e));
        }
        self.runtime.as_ref().map(|(_, e)| e)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Catalog {
    name: String,
    version: String,
    houses: Vec<House>,
    listings: Vec<Listing>,
    capabilities: Vec<Capability>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct House {
    id: String,
    name: String,
    monogram: String,
    host_api: String,
    launcher: String,
    prefix: String,
    accent: String,
    status: String,
    tone: String,
    evidence: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Listing {
    id: String,
    name: String,
    kind: String,
    version: String,
    status: String,
    tone: String,
    #[serde(default)]
    hosts: Vec<String>,
    summary: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Capability {
    name: String,
    detail: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Prefixes {
    neutral: Vec<PrefixEntry>,
    hosts: Vec<PrefixEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PrefixEntry {
    id: String,
    owner: String,
    prefix: String,
}

/// The folded section the Mods page draws under its installed list. Collapsed
/// by default so the mods themselves stay the page's subject; the header states
/// what is installed without being opened.
///
/// `installed` is the same scan the Mods page already made: the section never
/// walks the mods folder again.
pub fn section(ui: &mut egui::Ui, p: &Palette, installed: &[Mod], state: &mut Ui) {
    ui.add_space(theme::SPACE_S);
    let core = installed.iter().find(|m| m.is_trinity_core());
    state.poll(ui.ctx(), core);
    let version = core
        .map(|m| m.version().to_string())
        .filter(|v| !v.is_empty());
    let version = version.as_deref().unwrap_or("not installed");
    let target = core
        .map(|m| m.path.clone())
        .or_else(|| crate::mods::dir().map(|d| d.join(crate::trinity_bundle::MOD_FOLDER)));
    let removed = crate::mods::removed_dir();
    let (label, tone) = headline(core, state.phase);
    widgets::card_frame(p, egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::CollapsingHeader::new(
            RichText::new(format!("Trinity Core  ·  {version}  ·  {label}"))
                .font(theme::semibold(15.0))
                .color(p.ink),
        )
        .id_salt("trinity-installed")
        .default_open(false)
        .show(ui, |ui| {
            ui.add_space(5.0);
            identity(ui, p, core, state.phase, tone);
            ui.add_space(4.0);
            update_controls(ui, p, core, target.as_deref(), removed.as_deref(), state);
            installation_status(ui, p, core);
            if let Some(release) = state.release.clone() {
                release_area(ui, p, &release);
            }
            compatibility(ui, p, core, target.as_deref(), state);
            integrity(ui, p, target.as_deref(), state);
            diagnostics(ui, p, core, target.as_deref(), state);
            ui.add_space(theme::SPACE_S);
            egui::CollapsingHeader::new(
                RichText::new("Framework catalog")
                    .font(theme::semibold(12.0))
                    .color(p.body),
            )
            .id_salt("trinity-framework-catalog")
            .default_open(false)
            .show(ui, |ui| content(ui, p, installed));
        });
    });
}

fn headline(core: Option<&Mod>, phase: Phase) -> (&'static str, Tone) {
    match phase {
        Phase::Checking => ("checking for updates…", Tone::Neutral),
        Phase::Updating => ("updating…", Tone::Accent),
        Phase::Failed => ("needs attention", Tone::Bad),
        Phase::Available => ("update available", Tone::Accent),
        Phase::Current => ("current", Tone::Ok),
        Phase::Idle => match core {
            Some(m) if !m.has_code => ("Library missing", Tone::Bad),
            Some(m) if !m.enabled => ("switched off", Tone::Warn),
            Some(_) => ("installed", Tone::Ok),
            None => ("not installed", Tone::Warn),
        },
    }
}

fn identity(ui: &mut egui::Ui, p: &Palette, core: Option<&Mod>, phase: Phase, tone: Tone) {
    ui.horizontal(|ui| {
        show_logo_at(ui, 64.0);
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Trinity Core")
                        .font(theme::semibold(17.0))
                        .color(p.ink),
                );
                if let Some(version) = core.map(|m| m.version()).filter(|v| !v.is_empty()) {
                    widgets::pill(ui, p, version, Tone::Neutral);
                }
                let (label, _) = headline(core, phase);
                widgets::pill(ui, p, label, tone);
            });
            ui.label(
                RichText::new(
                    "The shared NXP plugin layer. EmblemWeave manages this component; the code mods above use it.",
                )
                .size(11.5)
                .color(p.muted),
            );
        });
    });
}

fn update_controls(
    ui: &mut egui::Ui,
    p: &Palette,
    core: Option<&Mod>,
    target: Option<&Path>,
    removed: Option<&Path>,
    state: &mut Ui,
) {
    let installed = core.and_then(|m| crate::updater::parse_version(&m.version()));
    let release = state.release.clone();
    let update = release
        .as_ref()
        .is_some_and(|r| installed.is_none_or(|v| r.version > v));
    let same = release
        .as_ref()
        .is_some_and(|r| installed == Some(r.version));
    let newer_installed = release
        .as_ref()
        .is_some_and(|r| installed.is_some_and(|v| v > r.version));
    let running = crate::platform::game_running();
    let mut check = false;
    let mut install = false;
    ui.horizontal_wrapped(|ui| {
        if state.busy() {
            ui.spinner();
            ui.label(
                RichText::new(if state.phase == Phase::Checking {
                    "Checking the official Trinity releases…"
                } else {
                    "Downloading, verifying and installing…"
                })
                .size(12.0)
                .color(p.muted),
            );
        } else if widgets::button(ui, p, "Check for updates", true).clicked() {
            check = true;
        }
        if let Some(release) = &release {
            let can_install = target.is_some()
                && removed.is_some()
                && !running
                && !state.busy()
                && !newer_installed;
            let label = if installed.is_none() {
                format!("Install {}", release.version_text())
            } else if update {
                format!("Update to {}", release.version_text())
            } else if same {
                format!("Reinstall {}", release.version_text())
            } else {
                format!("Reinstall {}", release.version_text())
            };
            let response = if update || installed.is_none() {
                widgets::primary_button(ui, p, &label, can_install)
            } else {
                widgets::button(ui, p, &label, can_install)
            };
            let response = if newer_installed {
                response.on_disabled_hover_text(crate::i18n::tr(
                    "The installed copy is newer; EmblemWeave will not downgrade it",
                ))
            } else {
                if running {
                    response.on_disabled_hover_text(crate::i18n::tr(
                        "Close the game first: it keeps Trinity's library open",
                    ))
                } else if target.is_none() || removed.is_none() {
                    response.on_disabled_hover_text(crate::i18n::tr(
                        "The game's mods folder is not available",
                    ))
                } else {
                    response
                }
            };
            if response.clicked() {
                install = true;
            }
        }
        if let Some(at) = state.checked {
            ui.label(
                RichText::new(format!(
                    "Last checked {}",
                    crate::pages::saves::ago(Some(at))
                ))
                .size(10.5)
                .color(p.muted),
            );
        }
    });
    if newer_installed {
        widgets::status_line(
            ui,
            p,
            Tone::Warn,
            "The installed copy is newer than the published stable release",
            "EmblemWeave will not downgrade it. Reinstall is available only when the published release is the same or newer.",
        );
    }
    if running {
        ui.label(
            RichText::new("The game is running. Close it before updating Trinity Core.")
                .size(11.5)
                .color(p.warn),
        );
    }
    if let Some(error) = &state.error {
        widgets::status_line(ui, p, Tone::Bad, "Trinity update did not complete", error);
        if !state.busy() && widgets::button(ui, p, "Try again", true).clicked() {
            if release.is_some() {
                install = true;
            } else {
                check = true;
            }
        }
    }
    if let Some(notice) = &state.notice {
        widgets::status_line(ui, p, Tone::Ok, "Trinity is up to date", notice);
    }
    if check {
        state.start_check(ui.ctx(), target.map(Path::to_path_buf));
    } else if install {
        if let (Some(release), Some(target), Some(removed)) = (
            release,
            target.map(Path::to_path_buf),
            removed.map(Path::to_path_buf),
        ) {
            state.start_install(ui.ctx(), target, removed, release);
        }
    }
}

/// The installed copy's state, in the words a repair needs.
fn installation_status(ui: &mut egui::Ui, p: &Palette, core: Option<&Mod>) {
    let Some(core) = core else {
        widgets::status_line(
            ui,
            p,
            Tone::Warn,
            "Trinity Core is not installed",
            "Use Check for updates, then Install, or restart EmblemWeave to restore the bundled copy. If this stays, the mods folder is not writable.",
        );
        return;
    };
    if !core.has_code {
        widgets::status_line(
            ui,
            p,
            Tone::Bad,
            "Trinity Core's code mod is missing",
            "The folder and its manifest are there, but its code mod file is not: the game cannot load it.\
             Reinstall from the release above, or restart EmblemWeave to restore the bundled copy.",
        );
    } else if !core.enabled {
        widgets::status_line(
            ui,
            p,
            Tone::Warn,
            "Trinity Core is switched off",
            "Code mods that need it will not start. Switch it back on in the installed list above.",
        );
    } else {
        widgets::status_line(
            ui,
            p,
            Tone::Ok,
            "Trinity Core is installed",
            "This confirms the files are present, not that the game loaded them. Runtime evidence is below.",
        );
    }
}

fn release_area(ui: &mut egui::Ui, p: &Palette, release: &trinity_update::Release) {
    ui.add_space(theme::SPACE_S);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("Latest stable: {}", release.version_text()))
                .font(theme::semibold(12.5))
                .color(p.ink),
        );
        ui.label(
            RichText::new(format!(
                "released {}",
                release.published.get(..10).unwrap_or(&release.published)
            ))
            .size(11.0)
            .color(p.muted),
        );
        ui.hyperlink_to("Release page", &release.page);
        ui.hyperlink_to("Repository", REPO_URL);
        ui.hyperlink_to("Documentation", DOCS_URL);
    });
    ui.label(
        RichText::new(format!("Runtime asset: {}", release.asset.name))
            .size(10.5)
            .color(p.muted),
    );
    if !release.notes.trim().is_empty() {
        egui::CollapsingHeader::new(
            RichText::new("Release notes")
                .font(theme::semibold(12.0))
                .color(p.body),
        )
        .id_salt("trinity-release-notes")
        .default_open(false)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| {
                    ui.label(RichText::new(release.notes.trim()).size(11.5).color(p.body));
                });
        });
    }
}

fn compatibility(
    ui: &mut egui::Ui,
    p: &Palette,
    core: Option<&Mod>,
    target: Option<&Path>,
    state: &mut Ui,
) {
    let runtime = state.runtime().cloned();
    let abi = core
        .and_then(|m| m.plugin.as_ref())
        .and_then(|plugin| plugin.abi)
        .map(|abi| format!("NXP ABI {}–{}", abi.min, abi.max))
        .unwrap_or_else(|| "NXP ABI not declared".to_string());
    let dll_modified = target
        .and_then(|dir| std::fs::metadata(trinity_update::payload().file(dir)).ok())
        .and_then(|m| m.modified().ok());
    ui.add_space(theme::SPACE_S);
    widgets::section(ui, p, "Compatibility", |ui| {
        ui.horizontal_wrapped(|ui| {
            widgets::pill(ui, p, &abi, Tone::Neutral);
            if let Some(runtime) = &runtime {
                if let Some(api) = &runtime.host_api {
                    widgets::pill(ui, p, api, Tone::Neutral);
                }
            }
        });
        match &runtime {
            None => widgets::status_line(
                ui,
                p,
                Tone::Neutral,
                "Runtime loading not observed",
                "No game log was found. Start the game once; the launcher will report what the runtime logged, not just that the library exists.",
            ),
            Some(runtime) if dll_modified.zip(runtime.modified).is_some_and(|(dll, log)| log < dll) => {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Warn,
                    "The last game log predates this Trinity install",
                    "Start the game once to see whether this version loads and initializes. The installed files are verified separately.",
                )
            }
            Some(runtime) => {
                if let Some(version) = &runtime.initialized {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Ok,
                        &format!("Runtime initialized Trinity {version}"),
                        &format!(
                            "Last game log: {} on {} ({}).",
                            version,
                            runtime.host_id.as_deref().unwrap_or("an unknown host"),
                            runtime.host_api.as_deref().unwrap_or("host API not reported")
                        ),
                    );
                } else if runtime.loaded {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Warn,
                        "The runtime loaded Trinity's library, but initialization was not observed",
                        "The loader log line is present; the Trinity initialization line is not. Check the game log for the plugin's own error.",
                    );
                } else {
                    widgets::status_line(
                        ui,
                        p,
                        Tone::Warn,
                        "The last game log does not show Trinity loading",
                        "The library is installed, but the runtime did not report loading it. Start the game from Play and check again.",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    widgets::pill(ui, p, if runtime.registry_online { "registry online" } else { "registry not observed" }, if runtime.registry_online { Tone::Ok } else { Tone::Neutral });
                    widgets::pill(ui, p, if runtime.panel_registered { "panel registered" } else { "panel not observed" }, if runtime.panel_registered { Tone::Ok } else { Tone::Neutral });
                });
                if let Some(error) = &runtime.error {
                    ui.label(RichText::new(error).font(theme::mono(9.5)).color(p.bad));
                }
            }
        }
    });
}

fn integrity(ui: &mut egui::Ui, p: &Palette, target: Option<&Path>, state: &mut Ui) {
    ui.add_space(theme::SPACE_S);
    ui.horizontal_wrapped(|ui| {
        let enabled = target.is_some() && !state.busy();
        if widgets::button(ui, p, "Check installation integrity", enabled).clicked() {
            if let Some(target) = target {
                state.integrity = Some(trinity_update::verify_installed(target));
            }
        }
        if let Some(report) = &state.integrity {
            if report.ok {
                widgets::pill(ui, p, "files verified", Tone::Ok);
            } else {
                widgets::pill(ui, p, "needs repair", Tone::Bad);
            }
        }
    });
    if let Some(report) = &state.integrity {
        if report.ok {
            ui.label(
                RichText::new(format!(
                    "Trinity {} matches the checksum recorded at install.",
                    report.version
                ))
                .size(11.0)
                .color(p.muted),
            );
        } else {
            for issue in &report.issues {
                ui.label(RichText::new(format!("• {issue}")).size(11.0).color(p.warn));
            }
        }
    }
}

fn diagnostics(
    ui: &mut egui::Ui,
    p: &Palette,
    core: Option<&Mod>,
    target: Option<&Path>,
    state: &mut Ui,
) {
    let marker = target.and_then(trinity_update::read_marker);
    egui::CollapsingHeader::new(
        RichText::new("Diagnostics")
            .font(theme::semibold(12.0))
            .color(p.body),
    )
    .id_salt("trinity-diagnostics")
    .default_open(false)
    .show(ui, |ui| {
        if let Some(core) = core {
            crate::widgets::kv(ui, p, "Folder", &core.path.display().to_string());
        }
        if let Some(marker) = &marker {
            crate::widgets::kv(ui, p, "Recorded version", &marker.version);
            crate::widgets::kv(ui, p, "Source tag", &marker.tag);
            if !marker.dll_sha256.is_empty() {
                crate::widgets::kv(
                    ui,
                    p,
                    "Library SHA-256",
                    &marker.dll_sha256[..marker.dll_sha256.len().min(24)],
                );
            }
            if let Some(at) = marker.last_update.map(unix_time) {
                crate::widgets::kv(ui, p, "Last update", &crate::pages::saves::ago(Some(at)));
            }
            if let Some(at) = marker.last_checked.map(unix_time) {
                crate::widgets::kv(ui, p, "Last check", &crate::pages::saves::ago(Some(at)));
            }
        } else {
            ui.label(
                RichText::new("No launcher checksum record yet. Reinstall to create one.")
                    .size(11.0)
                    .color(p.muted),
            );
        }
        if let Some(runtime) = state.runtime() {
            crate::widgets::kv(ui, p, "Game log", &runtime.log.display().to_string());
            if let Some(modified) = runtime.modified {
                crate::widgets::kv(
                    ui,
                    p,
                    "Log updated",
                    &crate::pages::saves::ago(Some(modified)),
                );
            }
        }
        ui.hyperlink_to("Trinity registry diagnostics", DOCS_URL);
    });
}

fn unix_time(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

/// The old Trinity page's content, unchanged, now drawn inside the section.
fn content(ui: &mut egui::Ui, p: &Palette, installed: &[Mod]) {
    let catalog = match serde_json::from_str::<Catalog>(CATALOG) {
        Ok(c) if !c.houses.is_empty() && !c.listings.is_empty() => c,
        _ => {
            widgets::empty_note(
                ui,
                p,
                "The Trinity catalog could not be read",
                "The embedded catalog is missing or invalid. Rebuild the launcher from a Trinity release.",
            );
            return;
        }
    };
    let prefixes = serde_json::from_str::<Prefixes>(PREFIXES).unwrap_or_default();

    hero(
        ui,
        p,
        &catalog,
        prefixes.neutral.len() + prefixes.hosts.len(),
    );
    metrics(ui, p, &catalog, &prefixes);
    code_mods(ui, p, installed);
    houses(ui, p, &catalog);
    registry(ui, p, &catalog);
    capabilities(ui, p, &catalog);
    prefix_table(ui, p, &catalog, &prefixes);
}

/// The installed code mods that use Trinity or NxModApi, told apart from the
/// core itself and from libraries that declare nothing.
fn code_mods(ui: &mut egui::Ui, p: &Palette, installed: &[Mod]) {
    let core_ok = installed.iter().any(|m| m.is_trinity_core() && m.has_code);
    let list: Vec<&Mod> = installed
        .iter()
        .filter(|m| m.has_code && !m.is_trinity_core())
        .collect();
    widgets::section(ui, p, "Code mods", |ui| {
        if list.is_empty() {
            ui.label(
                RichText::new("No code mods are installed. Only Trinity Core is loaded.")
                    .size(12.0)
                    .color(p.muted),
            );
            return;
        }
        for m in list {
            let (compat, tone) = match (m.api, m.enabled) {
                (_, false) => ("switched off".to_string(), Tone::Neutral),
                (Api::Trinity, true) if !core_ok => (
                    "needs Trinity Core, which is not loaded".to_string(),
                    Tone::Bad,
                ),
                (Api::Trinity, true) => {
                    let abi = m
                        .plugin
                        .as_ref()
                        .and_then(|p| p.abi)
                        .map(|a| format!("declares NXP ABI {}–{}", a.min, a.max))
                        .unwrap_or_else(|| "uses the NXP layer".to_string());
                    if m.uses_trinity() {
                        (format!("{abi}; Trinity Core is loaded"), Tone::Ok)
                    } else {
                        (abi, Tone::Ok)
                    }
                }
                (Api::NxMod, true) => (
                    "NxModApi: the runtime loads it directly, without Trinity".to_string(),
                    Tone::Ok,
                ),
                (Api::Unknown, true) => (
                    "its files do not declare an API: EmblemWeave cannot tell whether it uses Trinity".to_string(),
                    Tone::Warn,
                ),
            };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(&m.info.title)
                                .font(theme::semibold(13.0))
                                .color(p.ink),
                        );
                        if !m.version().is_empty() {
                            ui.label(
                                RichText::new(m.version())
                                    .font(theme::mono(10.5))
                                    .color(p.muted),
                            );
                        }
                    });
                    ui.label(
                        RichText::new(format!("{}  ·  {compat}", m.api.label()))
                            .size(11.0)
                            .color(p.body),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    widgets::pill(
                        ui,
                        p,
                        if m.enabled { "on" } else { "off" },
                        if m.enabled { tone } else { Tone::Neutral },
                    );
                });
            });
            ui.separator();
        }
        ui.label(
            RichText::new(
                "Read from each mod's plugin.json and native library exports. A library that declares neither is reported as unknown rather than guessed at.",
            )
            .size(11.0)
            .color(p.muted),
        );
    });
}

pub(crate) fn logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    static TEXTURE: Mutex<Option<egui::TextureHandle>> = Mutex::new(None);
    let mut guard = TEXTURE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(texture) = guard.as_ref() {
        return Some(texture.clone());
    }
    let decoded = image::load_from_memory_with_format(LOGO, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let size = [decoded.width() as usize, decoded.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw());
    let texture = ctx.load_texture("trinity-logo", pixels, egui::TextureOptions::LINEAR);
    *guard = Some(texture.clone());
    Some(texture)
}

fn show_logo(ui: &mut egui::Ui) {
    show_logo_at(ui, 168.0);
}

fn show_logo_at(ui: &mut egui::Ui, wanted: f32) {
    let Some(texture) = logo_texture(ui.ctx()) else {
        return;
    };
    let width = wanted.min(ui.available_width());
    let height = width * texture.size()[1] as f32 / texture.size()[0] as f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn hero(ui: &mut egui::Ui, p: &Palette, catalog: &Catalog, prefix_count: usize) {
    widgets::card_frame(p, egui::Margin::symmetric(24, 20)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            show_logo(ui);
        });
        ui.add_space(4.0);
        widgets::eyebrow(ui, p, &format!("NXP LAYER {}", catalog.version));
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "A common NXP contract, a compatibility bridge for the existing loaders, and a catalog that keeps each launcher's own character.",
            )
            .size(13.5)
            .color(p.body),
        );
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            widgets::pill(ui, p, &format!("{} launchers", catalog.houses.len()), Tone::Neutral);
            widgets::pill(ui, p, &format!("{} listings", catalog.listings.len()), Tone::Neutral);
            widgets::pill(ui, p, &format!("{} prefixes", prefix_count), Tone::Neutral);
            widgets::pill(ui, p, &format!("NXP {}", catalog.version), Tone::Accent);
        });
    });
    ui.add_space(theme::SPACE_M);
}

fn metrics(ui: &mut egui::Ui, p: &Palette, catalog: &Catalog, prefixes: &Prefixes) {
    widgets::section(ui, p, "", |ui| {
        ui.columns(4, |cols| {
            metric(
                &mut cols[0],
                p,
                &catalog.houses.len().to_string(),
                "Launchers connected",
                "one shared contract",
            );
            metric(
                &mut cols[1],
                p,
                &catalog.listings.len().to_string(),
                "Listings",
                "runtimes, bridges, standards",
            );
            metric(
                &mut cols[2],
                p,
                &(prefixes.neutral.len() + prefixes.hosts.len()).to_string(),
                "Owned prefixes",
                "no silent collisions",
            );
            metric(
                &mut cols[3],
                p,
                &catalog.capabilities.len().to_string(),
                "Core capabilities",
                "UI, settings, files, frame",
            );
        });
    });
}

fn metric(ui: &mut egui::Ui, p: &Palette, value: &str, label: &str, note: &str) {
    ui.label(
        RichText::new(value)
            .font(theme::display_bold(25.0))
            .color(p.ink),
    );
    ui.label(
        RichText::new(label)
            .font(theme::semibold(12.0))
            .color(p.body),
    );
    ui.label(RichText::new(note).size(10.5).color(p.muted));
}

fn houses(ui: &mut egui::Ui, p: &Palette, catalog: &Catalog) {
    widgets::section(ui, p, "Browse launchers", |ui| {
        ui.columns(3, |cols| {
            for (i, house) in catalog.houses.iter().take(3).enumerate() {
                house_card(&mut cols[i], p, house);
            }
        });
    });
}

fn house_card(ui: &mut egui::Ui, p: &Palette, house: &House) {
    let accent = parse_accent(&house.accent);
    widgets::card_frame(p, egui::Margin::symmetric(15, 13)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            egui::Frame::new()
                .fill(alpha(accent, 28))
                .stroke(egui::Stroke::new(1.0_f32, alpha(accent, 110)))
                .corner_radius(egui::CornerRadius::same(7))
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(&house.monogram)
                            .font(theme::mono(10.0))
                            .color(accent),
                    );
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tone = if house.tone == "ok" {
                    Tone::Ok
                } else {
                    Tone::Warn
                };
                widgets::pill(ui, p, &house.status, tone);
            });
        });
        ui.add_space(7.0);
        ui.label(
            RichText::new(&house.name)
                .font(theme::semibold(15.0))
                .color(p.ink),
        );
        ui.add_space(5.0);
        widgets::kv(ui, p, "Prefix", &house.prefix);
        widgets::kv(ui, p, "Host API", &house.host_api);
        widgets::kv(ui, p, "Surface", &house.launcher);
        ui.add_space(4.0);
        ui.label(RichText::new(&house.evidence).size(10.5).color(p.muted));
    });
}

fn registry(ui: &mut egui::Ui, p: &Palette, catalog: &Catalog) {
    widgets::section(ui, p, "Registry", |ui| {
        for listing in &catalog.listings {
            let tone = if listing.tone == "ok" {
                Tone::Ok
            } else {
                Tone::Warn
            };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(&listing.id)
                            .font(theme::mono(9.5))
                            .color(p.muted),
                    );
                    ui.label(
                        RichText::new(&listing.name)
                            .font(theme::semibold(13.5))
                            .color(p.ink),
                    );
                    ui.label(RichText::new(&listing.summary).size(11.0).color(p.body));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // The row is as tall as its description; without a height of
                    // its own the pill would be drawn down the whole row.
                    ui.set_max_height(22.0);
                    widgets::pill(ui, p, &listing.status, tone);
                    let marks = listing
                        .hosts
                        .iter()
                        .filter_map(|id| {
                            catalog
                                .houses
                                .iter()
                                .find(|h| h.id == *id || h.monogram == *id)
                        })
                        .map(|h| h.monogram.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !marks.is_empty() {
                        ui.label(RichText::new(marks).font(theme::mono(9.0)).color(p.muted));
                    }
                    ui.label(
                        RichText::new(format!(
                            "{}  {}",
                            listing.kind.to_uppercase(),
                            listing.version
                        ))
                        .font(theme::mono(9.5))
                        .color(p.muted),
                    );
                });
            });
            ui.add_space(4.0);
            ui.separator();
        }
    });
}

fn capabilities(ui: &mut egui::Ui, p: &Palette, catalog: &Catalog) {
    widgets::section(ui, p, "Core capabilities", |ui| {
        for capability in &catalog.capabilities {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [180.0, 20.0],
                    egui::Label::new(
                        RichText::new(&capability.name)
                            .font(theme::semibold(12.0))
                            .color(p.ink),
                    ),
                );
                ui.label(RichText::new(&capability.detail).size(11.0).color(p.body));
            });
        }
    });
}

fn prefix_table(ui: &mut egui::Ui, p: &Palette, catalog: &Catalog, prefixes: &Prefixes) {
    widgets::section(ui, p, "Prefix registry", |ui| {
        ui.label(
            RichText::new(
                "A host claims one namespace. Portable services use trinity., and the compatibility ABI keeps nxp. Existing symbols stay valid.",
            )
            .size(12.0)
            .color(p.body),
        );
        ui.add_space(5.0);
        for entry in prefixes
            .neutral
            .iter()
            .map(|e| (e, "portable"))
            .chain(prefixes.hosts.iter().map(|e| (e, "host")))
        {
            let accent = prefix_accent(entry.0, entry.1 == "host", catalog, p.gold);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(132.0, 20.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        let (dot, _) =
                            ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 2.5, accent);
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(&entry.0.prefix)
                                .font(theme::mono(10.5))
                                .color(accent),
                        );
                    },
                );
                let name = if entry.0.owner.is_empty() {
                    &entry.0.id
                } else {
                    &entry.0.owner
                };
                ui.label(RichText::new(name).size(11.0).color(p.body));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(entry.1).size(9.5).color(p.muted));
                });
            });
            ui.separator();
        }
    });
}

fn prefix_accent(
    entry: &PrefixEntry,
    is_host: bool,
    catalog: &Catalog,
    fallback: Color32,
) -> Color32 {
    if !is_host {
        return fallback;
    }
    catalog
        .houses
        .iter()
        .find(|house| house.id == entry.id)
        .map(|house| parse_accent(&house.accent))
        .unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn trinity_root() -> PathBuf {
        std::env::var_os("TRINITY_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../Trinity")
                    .to_path_buf()
            })
    }

    fn assert_embedded_matches_shared(name: &str, embedded: &str) {
        let shared = trinity_root().join("shared").join(name);
        let expected = std::fs::read_to_string(&shared).unwrap_or_else(|error| {
            panic!(
                "cannot check the embedded Trinity {name} for drift: {} could not be read ({error}).\nSet TRINITY_ROOT to the Trinity checkout.",
                shared.display()
            )
        });
        let embedded = embedded.replace("\r\n", "\n");
        let expected = expected.replace("\r\n", "\n");
        if embedded == expected {
            return;
        }
        let first_difference = embedded
            .lines()
            .zip(expected.lines())
            .position(|(a, b)| a != b)
            .map(|line| line + 1)
            .unwrap_or_else(|| embedded.lines().count().min(expected.lines().count()) + 1);
        panic!(
            "EmblemWeave's embedded Trinity {name} has drifted from {} (first difference at line {first_difference}).\nRe-sync it from Trinity/shared before building the host page.",
            shared.display()
        );
    }

    #[test]
    fn the_embedded_catalog_has_the_three_houses() {
        let catalog: Catalog = serde_json::from_str(CATALOG).unwrap();
        assert_eq!(catalog.houses.len(), 3);
        assert_eq!(catalog.listings.len(), 5);
        assert!(catalog.houses.iter().all(|h| h.prefix.ends_with('.')));
    }

    #[test]
    fn the_embedded_prefix_registry_has_each_owner_once() {
        let prefixes: Prefixes = serde_json::from_str(PREFIXES).unwrap();
        assert_eq!(prefixes.neutral.len(), 2);
        assert_eq!(prefixes.hosts.len(), 3);
    }

    #[test]
    fn the_embedded_catalog_matches_trinity_shared() {
        assert_embedded_matches_shared("catalog.json", CATALOG);
    }

    #[test]
    fn the_embedded_prefix_registry_matches_trinity_shared() {
        assert_embedded_matches_shared("prefixes.json", PREFIXES);
    }

    #[test]
    fn house_prefixes_take_their_catalog_accent() {
        let catalog: Catalog = serde_json::from_str(CATALOG).unwrap();
        let prefixes: Prefixes = serde_json::from_str(PREFIXES).unwrap();
        let expected = [
            ("emblemweave", Color32::from_rgb(0x3F, 0x80, 0xFF)),
            ("fefw-recomp", Color32::from_rgb(0xA7, 0x8B, 0xFA)),
            ("obelisk-chamber", Color32::from_rgb(0x6F, 0xCF, 0x97)),
        ];
        for (id, want) in expected {
            let entry = prefixes.hosts.iter().find(|e| e.id == id).unwrap();
            assert_eq!(prefix_accent(entry, true, &catalog, Color32::GOLD), want);
        }
        assert_eq!(
            prefix_accent(&prefixes.neutral[0], false, &catalog, Color32::GOLD),
            Color32::GOLD
        );
    }
}

fn parse_accent(hex: &str) -> Color32 {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return Color32::from_rgb(0x3F, 0x80, 0xFF);
    }
    match u32::from_str_radix(h, 16) {
        Ok(v) => Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8),
        Err(_) => Color32::from_rgb(0x3F, 0x80, 0xFF),
    }
}
