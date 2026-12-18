//! Troubleshooter: the checks a support reply would ask for, in the order they
//! are useful, plus one place to produce a report that can be attached to an
//! issue. It deliberately reuses the same detections as the rest of the
//! launcher instead of maintaining a second, contradictory list.

use crate::deps::{self, Status};
use crate::jobs::JobKind;
use crate::pages::Page;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui;

/// The Troubleshooter's report workspace, kept on the app so collapsing the
/// Report An Issue drawer never discards a draft or a loaded attachment list.
#[derive(Default)]
pub struct Ui {
    pub report: crate::pages::report_issue::State,
    /// Set by the crash notification or the crash row so the next frame opens
    /// Report An Issue with the automatic report in front of the player.
    pub open_report: bool,
    /// The external fallback builds, measured away from the UI thread because
    /// a build tree can be large.
    pub scratch: Option<Result<Vec<crate::engine::ExternalBuild>, String>>,
    pub scratch_scan:
        Option<std::sync::mpsc::Receiver<Result<Vec<crate::engine::ExternalBuild>, String>>>,
}

#[cfg(windows)]
fn start_scratch_scan(app: &mut App) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(crate::engine::list_external_builds());
    });
    app.trouble_ui.scratch = None;
    app.trouble_ui.scratch_scan = Some(rx);
}

#[cfg(windows)]
fn poll_scratch_scan(app: &mut App, ctx: &egui::Context) {
    let Some(rx) = app.trouble_ui.scratch_scan.take() else {
        return;
    };
    match rx.try_recv() {
        Ok(result) => app.trouble_ui.scratch = Some(result),
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            app.trouble_ui.scratch_scan = Some(rx);
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            app.trouble_ui.scratch =
                Some(Err("The build scratch scan stopped unexpectedly.".into()));
        }
    }
}

/// List and remove the per-checkout external fallback builds. Nothing is
/// deleted here: the button opens the same confirmation used by the other
/// destructive actions, and the engine re-checks the folder before removing it.
#[cfg(windows)]
fn scratch_folders(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    let base = crate::engine::external_build_base();
    let current = crate::engine::root().map(|r| std::fs::canonicalize(&r).unwrap_or(r));
    let scanning = app.trouble_ui.scratch_scan.is_some();
    let can_remove = !app.busy();
    let mut result = app.trouble_ui.scratch.take();
    let mut refresh = false;
    let mut open: Option<std::path::PathBuf> = None;
    let mut remove: Option<std::path::PathBuf> = None;

    widgets::section(ui, p, "Build scratch folders", |ui| {
        if let Some(base) = &base {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    crate::i18n::text("External fallback builds are kept under:")
                        .size(12.0)
                        .color(p.muted),
                );
                ui.label(
                    egui::RichText::new(base.display().to_string())
                        .font(theme::mono(11.5))
                        .color(p.body),
                );
                if widgets::button(ui, p, "Open", true).clicked() {
                    open = Some(base.clone());
                }
                if widgets::button(ui, p, "Refresh", !scanning).clicked() {
                    refresh = true;
                }
            });
        } else {
            ui.label(
                crate::i18n::text(
                    "LOCALAPPDATA is not set, so the external build folder cannot be listed.",
                )
                .size(12.5)
                .color(p.warn),
            );
        }
        ui.label(
            crate::i18n::text("These are only created when Windows refuses the short build junction. Each one belongs to the checkout named in its .source marker; removing one never touches the checkout, the normal build, saves or mods. The next fallback build recreates it.")
                .size(11.5)
                .color(p.muted),
        );
        ui.add_space(theme::SPACE_S);
        if scanning {
            ui.label(
                crate::i18n::text("Measuring the fallback builds…")
                    .size(12.5)
                    .color(p.body),
            );
        } else {
            match &result {
                None => {}
                Some(Err(e)) => {
                    ui.label(
                        crate::i18n::text(format!("The fallback builds could not be listed: {e}"))
                            .size(12.5)
                            .color(p.warn),
                    );
                }
                Some(Ok(builds)) if builds.is_empty() => {
                    ui.label(
                        crate::i18n::text("No external fallback build folders are present.")
                            .size(12.5)
                            .color(p.muted),
                    );
                }
                Some(Ok(builds)) => {
                    for build in builds {
                        let is_current = current.as_ref().is_some_and(|c| c == &build.source);
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(build.source.display().to_string()).font(theme::mono(11.5)).color(p.body));
                                ui.label(egui::RichText::new(build.path.display().to_string()).font(theme::mono(10.5)).color(p.muted));
                                ui.horizontal(|ui| {
                                    widgets::pill(ui, p, &crate::fmt_size(build.bytes), Tone::Neutral);
                                    if is_current {
                                        widgets::pill(ui, p, "this checkout", Tone::Accent);
                                    }
                                });
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                                let remove_button = widgets::button(ui, p, "Remove", can_remove);
                                if remove_button
                                    .on_hover_text(if can_remove {
                                        "Delete this marked fallback build folder. It is recreated if a later build needs it."
                                    } else {
                                        "Wait for the current task to finish before removing a build folder."
                                    })
                                    .clicked()
                                {
                                    remove = Some(build.path.clone());
                                }
                                if widgets::button(ui, p, "Open", true).clicked() {
                                    open = Some(build.path.clone());
                                }
                            });
                        });
                        ui.add_space(theme::SPACE_XS);
                    }
                }
            }
        }
    });

    if refresh {
        start_scratch_scan(app);
    } else {
        app.trouble_ui.scratch = result;
    }
    if let Some(dir) = open {
        let _ = std::fs::create_dir_all(&dir);
        let _ = crate::platform::open_folder(&dir);
    }
    if let Some(dir) = remove {
        app.confirm = Some(crate::Confirm::RemoveBuildScratch(dir));
    }
}

fn tool_status() -> (Tone, String) {
    let Some(rows) = deps::cached() else {
        return (
            Tone::Neutral,
            "Still checking the build tools on this PC.".into(),
        );
    };
    let blocking = deps::blocking(&rows);
    if blocking.is_empty() {
        let optional = rows
            .iter()
            .filter(|r| matches!(r.status, Status::NotNeeded { .. }))
            .count();
        (
            Tone::Ok,
            if optional == 0 {
                "Everything needed to build is installed.".into()
            } else {
                format!("Everything needed is installed; {optional} optional item(s) are not needed here.")
            },
        )
    } else {
        let names: Vec<&str> = blocking.iter().map(|r| r.dep.name).collect();
        (
            Tone::Bad,
            format!(
                "Missing or too old: {}. Open Requirements for the one-line installs.",
                names.join(", ")
            ),
        )
    }
}

fn data_status(app: &App) -> (Tone, String) {
    match app.game.worst() {
        crate::gamedata::Severity::Ok | crate::gamedata::Severity::Info => (
            Tone::Ok,
            "The game files needed for a build were found.".into(),
        ),
        crate::gamedata::Severity::Warn => (
            Tone::Warn,
            app.game
                .attention_line()
                .unwrap_or_else(|| "The game files need attention.".into()),
        ),
        crate::gamedata::Severity::Error => (
            Tone::Bad,
            app.game
                .attention_line()
                .unwrap_or_else(|| "The game files are incomplete.".into()),
        ),
    }
}

fn row(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    tone: Tone,
    title: &str,
    detail: &str,
    action: Option<&str>,
) -> bool {
    let mut clicked = false;
    ui.horizontal_top(|ui| {
        widgets::status_dot(ui, p, tone);
        ui.vertical(|ui| {
            ui.label(
                crate::i18n::text(title)
                    .font(theme::semibold(13.5))
                    .color(p.ink),
            );
            ui.label(crate::i18n::text(detail).size(12.5).color(p.body));
        });
        if let Some(label) = action {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if widgets::button(ui, p, label, true).clicked() {
                    clicked = true;
                }
            });
        }
    });
    ui.add_space(theme::SPACE_XS);
    clicked
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    widgets::page_header(
        ui,
        &p,
        "Troubleshooter",
        "The usual causes, the checks this launcher already runs, and one report to attach when none of it matches.",
    );

    #[cfg(windows)]
    {
        if app.trouble_ui.scratch.is_none() && app.trouble_ui.scratch_scan.is_none() {
            start_scratch_scan(app);
        }
        poll_scratch_scan(app, ui.ctx());
    }

    let (data_tone, data_text) = data_status(app);
    let (tools_tone, tools_text) = tool_status();
    let built = crate::engine::ready();
    let built_text = if built {
        "A game build is ready in this folder.".to_string()
    } else {
        "No game build was found yet.".to_string()
    };
    let logs = crate::jobs::newest_log();
    let log_text = logs
        .as_ref()
        .map(|p| crate::i18n::tr_args("Newest log: {path}", &[("path", p.display().to_string())]))
        .unwrap_or_else(|| "No task logs have been written yet.".into());
    let save_dir = crate::config::Config::save_dir();
    let save_text = save_dir
        .as_ref()
        .map(|p| crate::i18n::tr_args("Save folder: {path}", &[("path", p.display().to_string())]))
        .unwrap_or_else(|| "The launcher's data folder is not set.".into());

    widgets::section(ui, &p, "Start here", |ui| {
        if row(
            ui,
            &p,
            data_tone,
            "Game files",
            &data_text,
            Some("Game Setup"),
        ) {
            app.open(Page::Setup);
        }
        if row(
            ui,
            &p,
            tools_tone,
            "Build tools",
            &tools_text,
            Some("Requirements"),
        ) {
            app.open(Page::Requirements);
        }
        if row(
            ui,
            &p,
            if built { Tone::Ok } else { Tone::Neutral },
            "Game build",
            &built_text,
            if built {
                Some("Overview")
            } else {
                Some("Build")
            },
        ) {
            if built {
                app.open(Page::Overview);
            } else if app.game.exefs.is_some()
                && (app.game.romfs.is_some() || app.game.nup.is_some())
            {
                app.start(JobKind::Engine);
            } else {
                app.open(Page::Setup);
                app.notify(
                    "Choose your game data first; the build uses your own dump.",
                    Tone::Warn,
                );
            }
        }
        if let Some(latest) = crate::crash_report::latest() {
            let name = latest
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "crash report".into());
            let detail = format!("{name} — review it, attach it to a new issue, or copy it. Nothing has been uploaded.");
            if row(
                ui,
                &p,
                Tone::Warn,
                "Crash report ready",
                &detail,
                Some("Report an issue"),
            ) {
                app.trouble_ui.open_report = true;
                ui.ctx().request_repaint();
            }
        }
        if row(ui, &p, Tone::Neutral, "Task logs", &log_text, Some("Open")) {
            if let Some(dir) = crate::jobs::log_dir() {
                let _ = crate::platform::open_folder(&dir);
            }
        }
        if row(ui, &p, Tone::Neutral, "Saves", &save_text, Some("Open")) {
            if let Some(dir) = save_dir {
                let _ = std::fs::create_dir_all(&dir);
                let _ = crate::platform::open_folder(&dir);
            }
        }
    });

    let mut report_state = std::mem::take(&mut app.trouble_ui.report);
    report_state.ensure_loaded();
    let report_summary = report_state.summary();
    // A fresh navigation to this page gets a fresh drawer id, so Report An Issue
    // starts collapsed every time the Troubleshooter opens while the draft and
    // attachment list live on independently.
    let drawer_id = format!("report-an-issue-{}", app.page_epoch);
    if std::mem::take(&mut app.trouble_ui.open_report) {
        // A fresh navigation gives the drawer a fresh id, so writing its state is
        // what makes "Open Troubleshooter" land on the report instead of a fold.
        ui.ctx().data_mut(|d| {
            d.insert_temp(egui::Id::new(("section-drawer", drawer_id.as_str())), true)
        });
    }
    widgets::section_drawer(
        ui,
        &p,
        &drawer_id,
        "Report An Issue",
        &report_summary,
        false,
        |ui| crate::pages::report_issue::workspace(app, ui, &p, &mut report_state),
    );
    app.trouble_ui.report = report_state;
    // The drawer's body does not draw when collapsed; persist the last keystroke here.
    app.trouble_ui.report.flush();
    if let Some((message, tone)) = app.trouble_ui.report.take_notice() {
        app.notify(message, tone);
    }

    widgets::section(ui, &p, "Common fixes", |ui| {
        ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, &p, "Check the build tools again", true)
                .on_hover_text(crate::i18n::tr("Runs the same checks as Requirements; a newly installed tool is found without reopening the launcher."))
                .clicked()
            {
                let rows = deps::refresh();
                let text = deps::summary(&rows);
                app.notify(text, if deps::blocking(&rows).is_empty() { Tone::Ok } else { Tone::Warn });
                ui.ctx().request_repaint();
            }
            let fetching = crate::portable::fetch_in_progress();
            let can_repair = app.game.exefs.is_some()
                && (app.game.romfs.is_some() || app.game.nup.is_some())
                && app.running(JobKind::Engine).is_none()
                && !fetching;
            if widgets::button(ui, &p, "Repair the game build", can_repair)
                .on_hover_text(crate::i18n::tr("Clears the compiled game folder and builds it again from your dump. Saves, mods and game files are not touched."))
                .on_disabled_hover_text(if fetching {
                    crate::i18n::tr("Wait for the automatic build-tool download to finish, then repair the build.")
                } else {
                    crate::i18n::tr("Choose the game folder on Game Setup and wait for any running build first.")
                })
                .clicked()
            {
                match crate::engine::clean_runtime_build() {
                    Ok(()) => app.start(JobKind::Engine),
                    Err(e) => app.notify(format!("Could not start the repair: {e}"), Tone::Bad),
                }
            }
            if widgets::button(ui, &p, "Reset graphics to safe defaults", true)
                .on_hover_text(crate::i18n::tr("Returns resolution, upscaler, frame limit and shader settings to the defaults. Your saves and game files are not touched. This is the first thing to try for a black screen."))
                .clicked()
            {
                app.confirm = Some(crate::Confirm::SafeGraphics);
            }
            if app.config.safe_mode_previous.is_some()
                && widgets::button(ui, &p, "Restore graphics from before Safe Graphics", true)
                    .clicked()
            {
                if app.config.restore_safe_mode_previous() {
                    match app.config.save() {
                        Ok(()) => app.notify("Previous graphics settings restored. The next Play writes and validates them.", Tone::Ok),
                        Err(e) => app.notify(format!("Settings restored in the launcher but could not be saved: {e}"), Tone::Warn),
                    }
                }
            }
            if app.config.last_working_graphics.is_some()
                && widgets::button(ui, &p, "Restore last working graphics", true).clicked()
            {
                if app.config.restore_last_working_graphics() {
                    match app.config.save() {
                        Ok(()) => app.notify("Last working graphics restored. The next Play writes and validates them.", Tone::Ok),
                        Err(e) => app.notify(format!("Last working graphics restored in the launcher but could not be saved: {e}"), Tone::Warn),
                    }
                }
            }
            if widgets::button(ui, &p, "Open the game log", true).clicked() {
                if let Some(dir) = crate::engine::run_dir() {
                    let _ = crate::platform::open_folder(&dir);
                } else {
                    app.notify("The run folder is not available yet. Build or start the game once.", Tone::Warn);
                }
            }
            if widgets::button(ui, &p, "Open the data folder", true).clicked() {
                if let Some(dir) = crate::config::Config::dir() {
                    let _ = crate::platform::open_folder(&dir);
                }
            }
        });
        ui.add_space(theme::SPACE_S);
        ui.label(
            crate::i18n::text(
                "A black screen with working sound is almost always a shader cache or graphics setting problem. A build error is almost always a missing or mixed toolchain. The Requirements and Diagnostics pages name both.",
            )
            .size(12.5)
            .color(p.muted),
        );
    });

    widgets::section(ui, &p, "Graphics diagnostics", |ui| {
        let profiles = crate::gpu::cached_profiles();
        if profiles.is_none() {
            // The scan is on a worker; repaint until it lands so the buttons do
            // not stay disabled until the next unrelated interaction.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        ui.label(
            crate::i18n::text(
                if cfg!(windows) {
                    "Copy or save this before opening an issue. It includes the detected Vulkan adapters and driver versions, system memory, the complete launcher graphics configuration, the Safe Graphics recovery snapshot, ReShade state and the shader/pipeline cache files. It is generated locally and is never uploaded automatically. The Windows profile path is replaced with %USERPROFILE%."
                } else {
                    "Copy or save this before opening an issue. It includes the detected Vulkan adapters and driver versions, system memory, the complete launcher graphics configuration, the Safe Graphics recovery snapshot, ReShade state and the shader/pipeline cache files. It is generated locally and is never uploaded automatically. Your home-folder user name in paths is replaced with /home/<user>."
                },
            )
            .size(12.5)
            .color(p.body),
        );
        match profiles.as_deref() {
            None => {
                ui.label(
                    crate::i18n::text("Reading the Vulkan GPU profile in the background. Copy and Save become available when the scan finishes.")
                        .size(11.5)
                        .color(p.muted),
                );
            }
            Some([]) => {
                ui.label(
                    crate::i18n::text("No Vulkan 1.3 adapter is available. Diagnostics will report the GPU as unknown rather than guess.")
                        .size(11.5)
                        .color(p.warn),
                );
            }
            Some(ready) => {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_args(
                        "GPU profile ready: {count} Vulkan adapter(s) detected.",
                        &[("count", ready.len().to_string())],
                    ))
                    .size(11.5)
                    .color(p.ok),
                );
            }
        }
        ui.add_space(theme::SPACE_S);
        let ready = profiles.is_some();
        ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, &p, "Copy graphics diagnostics", ready).clicked() {
                let text = crate::crash_report::graphics_diagnostics(
                    &app.config,
                    profiles.as_deref().unwrap_or_default(),
                );
                ui.ctx().copy_text(text);
                app.notify(
                    crate::i18n::tr("Graphics diagnostics copied to the clipboard"),
                    Tone::Ok,
                );
            }
            if widgets::button(ui, &p, "Save graphics diagnostics", ready).clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("emblemweave-graphics-diagnostics.txt")
                    .save_file()
                {
                    match std::fs::write(
                        &path,
                        crate::crash_report::graphics_diagnostics(
                            &app.config,
                            profiles.as_deref().unwrap_or_default(),
                        ),
                    ) {
                        Ok(()) => app.notify(
                            crate::i18n::tr_args(
                                "Graphics diagnostics written to {path}",
                                &[("path", path.display().to_string())],
                            ),
                            Tone::Ok,
                        ),
                        Err(e) => app.notify(
                            crate::i18n::tr_args(
                                "Could not write the diagnostics: {error}",
                                &[("error", e.to_string())],
                            ),
                            Tone::Bad,
                        ),
                    }
                }
            }
            if widgets::button(ui, &p, "Open the run folder", true).clicked() {
                if let Some(dir) = crate::engine::run_dir() {
                    let _ = crate::platform::open_folder(&dir);
                } else {
                    app.notify(
                        crate::i18n::tr(
                            "The run folder is not available yet. Build or start the game once.",
                        ),
                        Tone::Warn,
                    );
                }
            }
        });
        if let Some(latest) = crate::crash_report::latest() {
            ui.add_space(theme::SPACE_XS);
            ui.label(
                crate::i18n::text(crate::i18n::tr_args(
                    "Latest automatic crash report: {path}",
                    &[("path", latest.display().to_string())],
                ))
                .font(theme::mono(11.0))
                .color(p.muted),
            );
        } else {
            ui.add_space(theme::SPACE_XS);
            ui.label(
                crate::i18n::text("No automatic crash report has been written yet.")
                    .size(11.5)
                    .color(p.muted),
            );
        }
    });

    #[cfg(windows)]
    scratch_folders(app, ui, &p);

    if cfg!(windows) {
        widgets::section(
            ui,
            &p,
            "The graphics device was lost at startup (#72)",
            |ui| {
                ui.label(
            crate::i18n::text(
                "If the game stops in its first seconds and the report says GPU DEVICE LOST with present mode immediate, and the GPU is an Intel one (Iris Xe, UHD, Core Ultra or Arc), Intel's Windows driver reset the device on the immediate present path. It is not a missing game file: the engine avoids that path on Intel graphics that share system memory. Install the newest Intel graphics driver, and press Rebuild once after a launcher update so the built game carries the fix.",
            )
            .size(12.5)
            .color(p.body),
        );
                ui.add_space(theme::SPACE_S);
                let safe = app.config.graphics.present_guard == "Always on";
                ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, &p, if safe { "Safe present mode is on" } else { "Use the safe present mode" }, !safe)
                .on_hover_text(crate::i18n::tr("Uses mailbox instead of immediate presentation on every GPU. The same switch is on Graphics > Display > Present mode safeguard; Off puts immediate back."))
                .clicked()
            {
                app.config.graphics.present_guard = "Always on".into();
                app.note(
                    crate::i18n::tr("Safe present mode is on: the next start avoids the immediate present path"),
                    Tone::Ok,
                );
            }
            if widgets::button(ui, &p, "Open Graphics", true).clicked() {
                app.open(Page::Graphics);
            }
        });
                ui.add_space(theme::SPACE_S);
                ui.label(
            crate::i18n::text(
                "By hand, `[gfx] present_guard = on` in fefw.ini (or present_mode = mailbox) does the same. The game log line `the present-mode guard replaced immediate with ...` says when the engine acted.",
            )
            .size(12.0)
            .color(p.muted),
        );
            },
        );
    }

    widgets::section(ui, &p, "Long sessions and memory", |ui| {
        ui.label(
            crate::i18n::text(
                "The engine reserves a large guest heap (12 GiB on this title) and stops itself at its host-memory limit (16 GiB by default). On a 16 GB PC, a long session followed by a scene that opens many voice banks can reach the system's memory or commit limit before the guard can write its own report. That is one plausible reading of the 0-frames freeze reported after about two hours of play; the attached freeze log did not contain a memory figure, so it is not proven yet.",
            )
            .size(12.5)
            .color(p.body),
        );
        ui.add_space(theme::SPACE_S);
        ui.label(
            crate::i18n::text(
                "This release makes the next report answer the question: the engine's freeze file now records private commit, working set, the host memory guard's footprint and limit, system RAM/commit, and presented frames. If it happens again, create a report below. Do not delete fefw_freeze.txt: it is copied into the bundle automatically.",
            )
            .size(12.5)
            .color(p.body),
        );
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            widgets::pill(ui, &p, "Freeze report: run/fefw_freeze.txt", Tone::Neutral);
            widgets::pill(ui, &p, "Game log: run/fefw.log", Tone::Neutral);
            if widgets::button(ui, &p, "Open the run folder", true).clicked() {
                if let Some(dir) = crate::engine::run_dir() {
                    let _ = crate::platform::open_folder(&dir);
                }
            }
        });
    });

    widgets::section(ui, &p, "Still stuck?", |ui| {
        ui.label(
            crate::i18n::text(
                "The issue tracker is the right place for a reproducible bug. Include the report bundle and the exact step that fails. Do not open an issue for game data you do not own, and do not upload game files, keys or saves that contain personal information.",
            )
            .size(12.5)
            .color(p.body),
        );
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, &p, "Open Troubleshooting", true).clicked() {
                app.open_link(
                    "https://github.com/XiONDiGiTaL/EmblemWeave/blob/main/docs/TROUBLESHOOTING.md",
                );
            }
            if widgets::button(ui, &p, "Open the issue tracker", true).clicked() {
                app.open_link("https://github.com/XiONDiGiTaL/EmblemWeave/issues");
            }
        });
    });
}
