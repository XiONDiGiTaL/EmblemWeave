//! The ReWeaver card on the Mods page.
//!
//! It is drawn only while [`crate::reweaver::detect`] finds an installation.
//! ReWeaver itself stays the editor: its license forbids taking it apart, so
//! this page manages the official build, shows its documented folders, and
//! opens it. The install offer for a machine without ReWeaver lives in the
//! GameBanana section, not here.

use crate::reweaver::{self, Health, Install, Release};
use crate::theme::{self, Palette};
use crate::widgets::{self, Tone};
use eframe::egui::{self, RichText};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Checking,
    Downloading,
    Failed,
}

enum Event {
    Checked(Result<Release, String>),
    Installed(Result<Install, String>),
    Verified(Result<(), String>),
}

#[derive(Default)]
struct Act {
    open: bool,
    software: bool,
    check: bool,
    install: bool,
    verify: bool,
    remove: bool,
}

/// The Mods page's ReWeaver state. One network or disk job at a time; the
/// worker owns it so the page never blocks.
#[derive(Default)]
pub struct Ui {
    install: Option<Install>,
    seen: Option<Instant>,
    settings: Option<reweaver::Settings>,
    phase: Phase,
    release: Option<Release>,
    error: Option<String>,
    notice: Option<String>,
    checked: Option<SystemTime>,
    rx: Option<Receiver<Event>>,
    confirm_remove: bool,
    auto_checked: bool,
}

impl Ui {
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Re-read the installation at most twice a second: the section must
    /// appear, change and disappear as the files do, without a stat walk on
    /// every frame.
    pub fn refresh(&mut self) {
        if self
            .seen
            .is_none_or(|at| at.elapsed() > Duration::from_secs(2))
        {
            self.install = reweaver::detect();
            self.settings = reweaver::settings();
            self.seen = Some(Instant::now());
        }
    }

    /// Whether the dedicated section should exist right now.
    pub fn present(&mut self) -> bool {
        self.refresh();
        self.install.is_some()
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok(Event::Checked(result)) => {
                self.rx = None;
                match result {
                    Ok(release) => {
                        self.phase = Phase::Idle;
                        self.release = Some(release);
                        self.checked = Some(SystemTime::now());
                        self.error = None;
                        reweaver::note_checked(now());
                    }
                    Err(error) => {
                        self.phase = Phase::Failed;
                        self.error = Some(error);
                    }
                }
            }
            Ok(Event::Installed(result)) => {
                self.rx = None;
                match result {
                    Ok(install) => {
                        let version = install.version.clone();
                        self.install = Some(install);
                        self.seen = Some(Instant::now());
                        self.phase = Phase::Idle;
                        self.notice = Some(if version.is_empty() {
                            "ReWeaver is installed and verified.".to_string()
                        } else {
                            format!("ReWeaver {version} is installed and verified.")
                        });
                        self.error = None;
                        self.checked = Some(SystemTime::now());
                    }
                    Err(error) => {
                        self.phase = Phase::Failed;
                        self.error = Some(error);
                    }
                }
            }
            Ok(Event::Verified(result)) => {
                self.rx = None;
                match result {
                    Ok(()) => {
                        self.phase = Phase::Idle;
                        self.notice = Some(
                            "The installed ReWeaver.exe matches the checksum recorded at install."
                                .into(),
                        );
                        self.error = None;
                    }
                    Err(error) => {
                        self.phase = Phase::Failed;
                        self.error = Some(error);
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                self.phase = Phase::Failed;
                self.error = Some("the ReWeaver worker stopped without a result".into());
            }
        }
        if self.rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn start_check(&mut self, ctx: &egui::Context, quiet: bool) {
        if self.busy() {
            return;
        }
        self.phase = Phase::Checking;
        self.error = None;
        if !quiet {
            self.notice = None;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Checked(reweaver::check_latest()));
            ctx.request_repaint();
        });
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        if reweaver::running() {
            self.phase = Phase::Failed;
            self.error = Some(
                "Close ReWeaver before installing or updating it: Windows keeps a running program's files open."
                    .into(),
            );
            return;
        }
        self.phase = Phase::Downloading;
        self.error = None;
        self.notice = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let release = reweaver::check_latest()?;
                reweaver::install_release(&release)
            })();
            let _ = tx.send(Event::Installed(result));
            ctx.request_repaint();
        });
    }

    fn start_verify(&mut self, ctx: &egui::Context, install: Install) {
        if self.busy() {
            return;
        }
        self.phase = Phase::Checking;
        self.error = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Verified(reweaver::verify(&install)));
            ctx.request_repaint();
        });
    }

    fn start_remove(&mut self) {
        if !self.confirm_remove {
            self.confirm_remove = true;
            self.notice = Some("Press Remove again to delete EmblemWeave's managed copy.".into());
            return;
        }
        self.confirm_remove = false;
        match reweaver::uninstall() {
            Ok(()) => {
                self.install = None;
                self.seen = None;
                self.release = None;
                self.phase = Phase::Idle;
                self.error = None;
                self.notice = Some(
                    "ReWeaver was removed. Its settings, projects and save backups were left alone."
                        .into(),
                );
            }
            Err(error) => {
                self.phase = Phase::Failed;
                self.error = Some(error);
            }
        }
    }
}

pub fn section(ui: &mut egui::Ui, p: &Palette, state: &mut Ui) {
    state.poll(ui.ctx());
    state.refresh();
    let Some(install) = state.install.clone() else {
        return;
    };
    if !state.auto_checked && !state.busy() && install.compatible() {
        state.auto_checked = true;
        let checked = install
            .manifest
            .as_ref()
            .map(|m| m.last_checked)
            .unwrap_or(0);
        if checked == 0 || now().saturating_sub(checked) > 6 * 3600 {
            state.start_check(ui.ctx(), true);
        }
    }
    let (label, tone) = headline(&install, state.phase, state.release.as_ref());
    let version = if install.version.is_empty() {
        "version unknown".to_string()
    } else {
        install.version.clone()
    };
    widgets::card_frame(p, egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::CollapsingHeader::new(
            RichText::new(format!("ReWeaver  ·  {version}  ·  {label}"))
                .font(theme::semibold(15.0))
                .color(p.ink),
        )
        .id_salt("reweaver-installed")
        .default_open(false)
        .show(ui, |ui| {
            ui.add_space(5.0);
            identity(ui, p, &install, label, tone);
            ui.add_space(5.0);
            let mut act = Act::default();
            controls(ui, p, &install, state, &mut act);
            ui.add_space(theme::SPACE_S);
            health(ui, p, &install);
            details(ui, p, &install, state);
            if let Some(release) = state.release.clone() {
                release_area(ui, p, &release);
            }
            if act.open || act.software {
                if let Err(error) = reweaver::launch(act.software) {
                    state.error = Some(error);
                    state.phase = Phase::Failed;
                }
            }
            if act.check {
                state.start_check(ui.ctx(), false);
            }
            if act.install {
                state.start_install(ui.ctx());
            }
            if act.verify {
                state.start_verify(ui.ctx(), install.clone());
            }
            if act.remove {
                state.start_remove();
            }
        });
    });
}

fn identity(ui: &mut egui::Ui, p: &Palette, install: &Install, label: &str, tone: Tone) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(52.0, 52.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 10.0, p.surface);
        ui.painter().rect_stroke(
            rect,
            10.0,
            egui::Stroke::new(1.0_f32, p.line_strong),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "RW",
            theme::semibold(17.0),
            p.accent,
        );
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("ReWeaver")
                        .font(theme::semibold(17.0))
                        .color(p.ink),
                );
                if !install.version.is_empty() {
                    widgets::pill(ui, p, &install.version, Tone::Neutral);
                }
                widgets::pill(ui, p, label, tone);
            });
            ui.label(
                RichText::new(
                    "An independent editor and viewer for Fortune's Weave mods and save data, by wicsm. EmblemWeave installs and updates the official GameBanana release; editing stays in ReWeaver.",
                )
                .size(11.5)
                .color(p.muted),
            );
        });
    });
}

fn headline(install: &Install, phase: Phase, release: Option<&Release>) -> (&'static str, Tone) {
    if install.health == Health::Incomplete {
        return ("installation incomplete", Tone::Bad);
    }
    if !install.compatible() {
        return ("not supported on this system", Tone::Warn);
    }
    match phase {
        Phase::Checking => ("checking for updates…", Tone::Neutral),
        Phase::Downloading => ("installing…", Tone::Accent),
        Phase::Failed => ("needs attention", Tone::Bad),
        Phase::Idle => {
            if install.health == Health::Unmanaged {
                return ("existing copy, not managed", Tone::Warn);
            }
            match release {
                Some(release) if install.update_available(release) => {
                    ("update available", Tone::Accent)
                }
                Some(release) if install.same_as(release) => ("current", Tone::Ok),
                Some(release) if install.newer_than_release(release) => {
                    ("newer than GameBanana", Tone::Ok)
                }
                _ => ("installed", Tone::Ok),
            }
        }
    }
}

fn controls(ui: &mut egui::Ui, p: &Palette, install: &Install, state: &mut Ui, act: &mut Act) {
    let busy = state.busy();
    let running = reweaver::running();
    let can_open = install.compatible() && install.health != Health::Incomplete;
    let release = state.release.clone();
    let newer = release
        .as_ref()
        .is_some_and(|r| install.update_available(r));
    let same = release.as_ref().is_some_and(|r| install.same_as(r));
    let needs_repair = install.health != Health::Verified;

    ui.horizontal_wrapped(|ui| {
        if widgets::primary_button(ui, p, "Open ReWeaver", can_open && !busy).clicked() {
            act.open = true;
        }
        if widgets::button(ui, p, "Software rendering", can_open && !busy)
            .on_hover_text(crate::i18n::tr("Starts ReWeaver with --software, its documented fallback for graphics driver crashes"))
            .clicked()
        {
            act.software = true;
        }
        if busy {
            ui.spinner();
            ui.label(
                RichText::new(match state.phase {
                    Phase::Checking => "Checking GameBanana…",
                    Phase::Downloading => "Downloading, verifying and installing…",
                    _ => "Working…",
                })
                .size(12.0)
                .color(p.muted),
            );
        } else if widgets::button(ui, p, "Check for updates", true).clicked() {
            act.check = true;
        }
        if let Some(release) = &release {
            // Only an older installed copy is "newer than GameBanana"; in that
            // case there is nothing to install from this release.
            let older = install.newer_than_release(release);
            if !older {
                let label = if newer {
                    format!("Update to {}", release.version)
                } else if needs_repair || same {
                    format!("Reinstall {}", release.version)
                } else {
                    format!("Install {}", release.version)
                };
                let enabled = can_open && !busy && !running;
                let button = widgets::primary_button(ui, p, &label, enabled);
                if enabled {
                    if button.clicked() {
                        act.install = true;
                    }
                } else if running {
                    button.on_hover_text(crate::i18n::tr("Close ReWeaver first"));
                }
            }
        }
        if widgets::button(ui, p, "Verify files", install.manifest.is_some() && !busy).clicked() {
            act.verify = true;
        }
        if widgets::button(ui, p, "Open folder", true).clicked() {
            if let Err(error) = reveal(&install.dir) {
                state.error = Some(error);
            }
        }
        if widgets::button(ui, p, "Logs", true).clicked() {
            match reweaver::logs_dir() {
                Some(dir) if dir.is_dir() => {
                    if let Err(error) = reveal(&dir) {
                        state.error = Some(error);
                    }
                }
                _ => {
                    state.error = Some(
                        "ReWeaver has not written a log yet. Start it once, then check again."
                            .into(),
                    )
                }
            }
        }
        let remove_label = if state.confirm_remove { "Confirm removal" } else { "Remove" };
        if widgets::button(ui, p, remove_label, !busy && !running).clicked() {
            act.remove = true;
        }
    });
    if running {
        ui.label(
            RichText::new("ReWeaver is running. Close it before updating or removing it.")
                .size(11.0)
                .color(p.warn),
        );
    }
    let checked = state
        .checked
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .or_else(|| install.manifest.as_ref().map(|m| m.last_checked))
        .unwrap_or(0);
    ui.label(
        RichText::new(format!("Last update check: {}", ago(checked)))
            .size(10.5)
            .color(p.muted),
    );
    if let Some(error) = &state.error {
        widgets::status_line(ui, p, Tone::Bad, "ReWeaver could not do that", error);
    }
    if let Some(notice) = &state.notice {
        widgets::status_line(ui, p, Tone::Ok, "ReWeaver", notice);
    }
}

fn health(ui: &mut egui::Ui, p: &Palette, install: &Install) {
    match install.health {
        Health::Verified => widgets::status_line(
            ui,
            p,
            Tone::Ok,
            "Managed installation",
            "Installed by EmblemWeave from the official GameBanana release, with its checksum recorded. Verify files hashes the executable again.",
        ),
        Health::Unmanaged => widgets::status_line(
            ui,
            p,
            Tone::Warn,
            "Existing copy found, not installed by EmblemWeave",
            "It can still be opened. Reinstall it through EmblemWeave to manage updates and verify its files.",
        ),
        Health::Incomplete => widgets::status_line(
            ui,
            p,
            Tone::Bad,
            "The installation is incomplete",
            &format!(
                "{} Reinstall it from the GameBanana row below.",
                install.problems.join("; ")
            ),
        ),
    }
    if !install.compatible() {
        widgets::status_line(
            ui,
            p,
            if cfg!(windows) { Tone::Warn } else { Tone::Bad },
            "ReWeaver needs Windows 10 or 11, 64-bit",
            if cfg!(windows) {
                "This copy of EmblemWeave is not a 64-bit Windows build, so it cannot run ReWeaver."
            } else {
                "ReWeaver is a Windows application. EmblemWeave can manage its files here, but not run it on this system."
            },
        );
    } else if install.newer_than_tested() {
        widgets::status_line(
            ui,
            p,
            Tone::Warn,
            "Newer than the release this integration was tested with",
            "The launcher uses only ReWeaver's published release and documented settings, so a newer build is normally fine. If a button stops working, update EmblemWeave.",
        );
    }
}

fn details(ui: &mut egui::Ui, p: &Palette, install: &Install, state: &mut Ui) {
    ui.add_space(theme::SPACE_S);
    widgets::kv(
        ui,
        p,
        "Installed version",
        if install.version.is_empty() {
            "unknown"
        } else {
            &install.version
        },
    );
    widgets::kv(ui, p, "Install folder", &install.dir.display().to_string());
    if let Some(manifest) = &install.manifest {
        widgets::kv(ui, p, "Archive", &manifest.archive);
        if !manifest.md5.is_empty() {
            widgets::kv(ui, p, "Published MD5", &manifest.md5);
        }
    }
    let settings = state.settings.clone().unwrap_or_default();
    if let Some(dump) = settings.dump_path.as_deref().filter(|s| !s.is_empty()) {
        ui.horizontal(|ui| {
            widgets::kv(ui, p, "Game dump", dump);
            if widgets::button(ui, p, "Open", true).clicked() {
                if let Err(error) = reveal(Path::new(dump)) {
                    state.error = Some(error);
                }
            }
        });
    }
    if let Some(export) = settings.mod_folder.as_deref().filter(|s| !s.is_empty()) {
        ui.horizontal(|ui| {
            widgets::kv(ui, p, "Export folder", export);
            if widgets::button(ui, p, "Open", true).clicked() {
                if let Err(error) = reveal(Path::new(export)) {
                    state.error = Some(error);
                }
            }
        });
        ui.label(
            RichText::new(
                "ReWeaver writes its exported romfs here. EmblemWeave's Mods page can install that folder with Add a mod › From folder….",
            )
            .size(10.5)
            .color(p.muted),
        );
    } else {
        widgets::kv(ui, p, "Export folder", "not set in ReWeaver yet");
    }
    if let Some(project) = settings.project_file.as_deref().filter(|s| !s.is_empty()) {
        widgets::kv(ui, p, "Open project", project);
    }
    ui.horizontal_wrapped(|ui| {
        ui.hyperlink_to("GameBanana page", reweaver::PAGE_URL);
        ui.hyperlink_to("Update history", reweaver::UPDATES_PAGE);
    });
    ui.label(
        RichText::new(
            "ReWeaver is closed-source and licensed CC BY-NC-ND 4.0. EmblemWeave downloads the unmodified official archive at install time and does not redistribute it.",
        )
        .size(10.5)
        .color(p.muted),
    );
}

fn release_area(ui: &mut egui::Ui, p: &Palette, release: &Release) {
    ui.add_space(theme::SPACE_S);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("Latest on GameBanana: {}", release.version))
                .font(theme::semibold(12.5))
                .color(p.ink),
        );
        ui.label(
            RichText::new(format!("{} · {}", release.file.name, release.size_text()))
                .size(10.5)
                .color(p.muted),
        );
    });
    if !release.notes.is_empty() {
        egui::CollapsingHeader::new(
            RichText::new("Release notes")
                .font(theme::semibold(12.0))
                .color(p.body),
        )
        .id_salt("reweaver-release-notes")
        .default_open(false)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| {
                    for note in &release.notes {
                        ui.label(RichText::new(format!("• {note}")).size(11.5).color(p.body));
                    }
                });
        });
    }
}

/// The install offer shown beside the GameBanana list while no installation
/// exists. It is a row, not the dedicated section: that section stays hidden
/// until ReWeaver is installed.
pub fn install_row(ui: &mut egui::Ui, p: &Palette, state: &mut Ui) {
    state.poll(ui.ctx());
    if state.present() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("ReWeaver").font(theme::semibold(13.0)).color(p.ink));
        widgets::pill(ui, p, "not installed", Tone::Neutral);
        ui.label(
            RichText::new(
                "The independent editor for Fortune's Weave mods and save data. Install the official build to add its own section above.",
            )
            .size(11.5)
            .color(p.muted),
        );
        if !cfg!(windows) {
            widgets::pill(ui, p, "Windows-Only Feature", Tone::Warn);
            ui.label(
                RichText::new(
                    "ReWeaver's installer is a Windows program, so the launcher cannot install it here. Download it from GameBanana and run it with Wine, or on a Windows PC.",
                )
                .size(11.5)
                .color(p.muted),
            );
            return;
        }
        if state.busy() {
            ui.spinner();
            ui.label(RichText::new("Installing ReWeaver…").size(11.5).color(p.muted));
        } else if widgets::button(ui, p, "Install ReWeaver", true).clicked() {
            state.start_install(ui.ctx());
        }
        ui.hyperlink_to("GameBanana", reweaver::PAGE_URL);
    });
    if let Some(error) = &state.error {
        widgets::status_line(ui, p, Tone::Bad, "ReWeaver install failed", error);
    }
    if let Some(notice) = &state.notice {
        widgets::status_line(ui, p, Tone::Ok, "ReWeaver", notice);
    }
}

fn reveal(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    #[cfg(windows)]
    let mut cmd = Command::new("explorer");
    #[cfg(not(windows))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not open {}: {e}", path.display()))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn ago(secs: u64) -> String {
    if secs == 0 {
        return "never".into();
    }
    let delta = now().saturating_sub(secs);
    if delta < 60 {
        "just now".into()
    } else if delta < 3600 {
        format!("{} min ago", delta / 60)
    } else if delta < 86400 {
        format!("{} h ago", delta / 3600)
    } else {
        format!("{} days ago", delta / 86400)
    }
}
