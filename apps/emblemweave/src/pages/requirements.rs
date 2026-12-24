//! Requirements: what this release needs, what this PC has, and what to install.
//! The default view is a plain-language readiness summary. The full dependency
//! matrix and install commands live in one collapsed technical drawer.

#[cfg(not(target_os = "linux"))]
use crate::deps::{self, Row, Stage, Status};
#[cfg(not(target_os = "linux"))]
use crate::jobs::JobKind;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{self};
use std::time::Duration;

#[cfg(not(target_os = "linux"))]
fn tone(status: &Status) -> Tone {
    match status {
        Status::Ready { .. } => Tone::Ok,
        Status::NotNeeded { .. } => Tone::Neutral,
        Status::TooOld { .. } => Tone::Warn,
        Status::Incomplete { .. } => Tone::Bad,
        Status::CheckFailed { .. } => Tone::Warn,
        Status::Missing => Tone::Bad,
        // The build adds this by itself, so it is a note, not a fault.
        Status::FirstBuild { .. } => Tone::Neutral,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    widgets::page_header(
        ui,
        &p,
        "Requirements",
        "What EmblemWeave needs to build and run your game, what this PC already has, and what to install next.",
    );

    let Some(rows) = deps::cached() else {
        widgets::section(ui, &p, "Checking this PC", |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                ui.label(
                    crate::i18n::text("Preparing the build-tool report…")
                        .font(theme::semibold(13.0))
                        .color(p.ink),
                );
            });
            ui.add_space(7.0);
            widgets::progress_bar(ui, &p, None);
            ui.add_space(7.0);
            ui.label(
                crate::i18n::text(if cfg!(windows) {
                    "This runs in the background: Visual Studio, Windows SDK, LLVM, CMake, Ninja, Python and the packaged shader tools are checked independently. It usually takes a few seconds on the first launch."
                } else {
                    "This runs in the background: clang, clang++, CMake, Ninja, Python 3, bash and the packaged shader tools are checked independently. It usually takes a few seconds on the first launch."
                })
                .size(12.0)
                .color(p.body),
            );
            for (name, detail) in [
                (
                    "Build tools",
                    "The compiler, linker and build generator used for the native game.",
                ),
                (
                    "Python environment",
                    "The bridge that decodes the game's compressed main module.",
                ),
                (
                    "Packaged helpers",
                    "The shader translator shipped with this release, where present.",
                ),
            ] {
                ui.add_space(4.0);
                widgets::status_line(ui, &p, Tone::Neutral, name, detail);
            }
            if widgets::button(ui, &p, "Check now", true).clicked() {
                let rows = deps::refresh();
                app.notify(
                    deps::summary(&rows),
                    if deps::blocking(&rows).is_empty() {
                        Tone::Ok
                    } else {
                        Tone::Warn
                    },
                );
            }
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        });
        return;
    };

    let blocking = deps::blocking(&rows);
    let missing_lines = deps::install_lines(&rows);
    let manual = deps::manual_fixes(&rows);
    let all_ready = blocking.is_empty();
    // A row the build fills in later is not found yet, so the drawer must not say it is.
    let first_build = rows
        .iter()
        .any(|r| matches!(r.status, Status::FirstBuild { .. }));
    let fetch = crate::portable::fetch_status();

    if fetch.running {
        widgets::section(ui, &p, "Preparing build tools", |ui| {
            widgets::status_line(
                ui,
                &p,
                Tone::Neutral,
                if fetch.stage.is_empty() {
                    "Downloading automatically"
                } else {
                    &fetch.stage
                },
                &fetch.line,
            );
            ui.add_space(4.0);
            widgets::progress_bar(ui, &p, Some(fetch.fraction));
            let total = fetch.total_bytes;
            if total > 0 {
                let done = fetch.done_bytes.min(total);
                let remaining = total.saturating_sub(done);
                ui.label(
                    crate::i18n::text(format!(
                        "{:.1} of {:.1} MB processed; about {:.1} MB remaining. Downloads resume after a pause or restart.",
                        done as f64 / 1e6,
                        total as f64 / 1e6,
                        remaining as f64 / 1e6
                    ))
                    .size(11.0)
                    .color(p.body),
                );
            }
            ui.label(
                crate::i18n::text("The launcher is fetching the toolchain it can carry. This is a one-time download; the page updates when it finishes.")
                    .size(11.0)
                    .color(p.muted),
            );
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        });
    } else if let Some(error) = fetch.error.clone() {
        widgets::section(ui, &p, "Preparing build tools", |ui| {
            widgets::error_note(
                ui,
                &p,
                &format!("The automatic tool download did not finish: {error}"),
            );
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, &p, "Retry download", true)
                    .on_hover_text(crate::i18n::tr("Continues the interrupted download and checks every archive against its pinned SHA-256."))
                    .clicked()
                {
                    if crate::portable::retry_fetch() {
                        app.notify("Retrying the build-tool download. It resumes where it stopped.", Tone::Neutral);
                    } else {
                        app.notify("A build-tool download is already running.", Tone::Neutral);
                    }
                }
                ui.label(
                    crate::i18n::text("Progress is saved in tools/fetch.log. You can also install the remaining tools below.")
                        .size(11.0)
                        .color(p.muted),
                );
            });
        });
    }

    let provision_job = crate::provision::job();
    if provision_job.running {
        widgets::section(ui, &p, "Preparing the decoder environment", |ui| {
            widgets::status_line(
                ui,
                &p,
                Tone::Neutral,
                "Automatic dependency setup",
                &provision_job.line,
            );
            ui.add_space(4.0);
            widgets::progress_bar(ui, &p, Some(provision_job.fraction));
            ui.label(
                crate::i18n::text("The launcher is preparing its own Python and ZBIC environment. This happens once; later starts reuse the verified environment.")
                    .size(11.0)
                    .color(p.muted),
            );
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        });
    } else if provision_job.done && !provision_job.ok && !provision_job.summary.is_empty() {
        widgets::section(ui, &p, "Preparing the decoder environment", |ui| {
            widgets::error_note(
                ui,
                &p,
                &format!(
                    "The automatic dependency setup did not finish: {}",
                    provision_job.summary
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, &p, "Retry", true).clicked() {
                    let key = if cfg!(target_os = "linux") {
                        "python"
                    } else {
                        "zbic"
                    };
                    match crate::provision::start_install_for(key) {
                        Ok(()) => {
                            app.notify("Retrying the decoder environment setup.", Tone::Neutral)
                        }
                        Err(e) => app.notify(e, Tone::Bad),
                    }
                }
                ui.label(
                    crate::i18n::text(
                        "Every download, check and error is saved in logs/dependencies.log.",
                    )
                    .size(11.0)
                    .color(p.muted),
                );
            });
        });
    }

    // Readiness, in one sentence and with the next action beside it.
    widgets::section(ui, &p, "Readiness", |ui| {
        ui.horizontal_top(|ui| {
            widgets::status_dot(ui, &p, if all_ready { Tone::Ok } else { Tone::Bad });
            ui.vertical(|ui| {
                ui.label(
                    crate::i18n::text(if all_ready { "This PC can build the game" } else { "A few things are needed first" })
                        .font(theme::display(19.0))
                        .color(if all_ready { p.ok } else { p.warn }),
                );
                ui.label(crate::i18n::text(deps::summary(&rows)).size(12.5).color(p.body));
            });
            // A fixed-height slot keeps this right-aligned action from taking the remaining page height and
            // pushing the missing-tool rows and manual instructions below the fold.
            let width = ui.available_width();
            ui.allocate_ui_with_layout(egui::vec2(width, 40.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_install = cfg!(windows) && !fetch.running && !missing_lines.is_empty() && crate::engine::have_winget();
                if cfg!(windows) && !all_ready
                    && widgets::primary_button(ui, &p, "Install what is missing", can_install)
                        .on_hover_text(if crate::engine::have_winget() {
                            if missing_lines.is_empty() {
                                "The remaining tool needs the manual step below.".to_string()
                            } else {
                                format!("Runs these in a new window, one after another:\n{}", missing_lines.join("\n"))
                            }
                        } else {
                            "winget is not available on this PC. Install App Installer from the Microsoft Store, then check again.".to_string()
                        })
                        .clicked()
                {
                    match crate::engine::start_install_lines(&missing_lines) {
                        Ok(_) => app.notify("Installing in a new window. Accept the permission prompt, then press Check again.", Tone::Ok),
                        Err(e) => app.notify(e, Tone::Bad),
                    }
                }
            });
        });
        ui.add_space(7.0);
        ui.horizontal(|ui| {
            if widgets::button(ui, &p, "Check again", true)
                .on_hover_text(crate::i18n::tr("Runs every check again. Nothing needs a restart: the checks look where a fresh install lands."))
                .clicked()
            {
                if fetch.error.is_some() {
                    let _ = crate::portable::retry_fetch();
                }
                let rows = deps::refresh();
                let text = deps::summary(&rows);
                app.notify(text, if deps::blocking(&rows).is_empty() { Tone::Ok } else { Tone::Warn });
            }
            if !app.config.onboarding.completed && widgets::button(ui, &p, if app.config.onboarding.dismissed { "Resume setup guide" } else { "Open setup guide" }, true)
                .on_hover_text(crate::i18n::tr("Continue from the step you stopped at; the guide reads the same live tool checks."))
                .clicked()
            {
                app.config.onboarding.dismissed = false;
                app.config.onboarding.step = 2;
            }
            ui.label(crate::i18n::text("Checks happen in the background; this page updates itself.").size(10.5).color(p.muted));
        });
        for line in &manual {
            ui.add_space(3.0);
            ui.label(
                crate::i18n::text(format!("• {line}"))
                    .size(11.5)
                    .color(p.body),
            );
        }
        if cfg!(windows) && deps::row(&rows, "sdk").is_some_and(|r| r.blocking()) {
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                let installer_available = crate::toolchain::visual_studio_installer().is_file();
                if widgets::button(ui, &p, "Open Visual Studio Installer", installer_available)
                    .on_hover_text(if installer_available {
                        "Opens the Visual Studio Installer. Choose Build Tools 2022 → Modify → Individual components → Windows 11 SDK."
                    } else {
                        "Visual Studio Installer was not found; use the Windows SDK download page."
                    })
                    .clicked()
                {
                    match crate::toolchain::open_visual_studio_installer() {
                        Ok(()) => app.notify(
                            "Visual Studio Installer opened. Add the Windows 11 SDK under Individual components, then press Check again.",
                            Tone::Ok,
                        ),
                        Err(e) => app.notify(e, Tone::Warn),
                    }
                }
                ui.hyperlink_to(crate::i18n::text("Open the Windows SDK download page"), deps::WINDOWS_SDK_URL);
            });
        }
    });

    widgets::section(ui, &p, "Player requirements", |ui| {
        let os = if cfg!(windows) {
            "Windows 10 or 11, 64-bit"
        } else {
            "A 64-bit Linux system"
        };
        for (name, detail) in [
            (os, "the operating system this release supports"),
            ("A Vulkan 1.3 graphics driver", "for the game window"),
            (
                "Your own game dump",
                "chosen on Game Setup; it stays where it is",
            ),
            (
                "About 30 GB free",
                "for the game data, plus space for build output",
            ),
            (
                "Internet for the first build",
                "only when a managed tool or source archive is missing",
            ),
        ] {
            widgets::status_line(ui, &p, Tone::Neutral, name, detail);
        }
        let player_mode =
            crate::engine::root().is_some_and(|root| crate::player_build::payload_started(&root));
        let note = if cfg!(windows) && player_mode {
            "You do not need to install Visual Studio, the Windows SDK, LLVM, CMake, Ninja, NASM or Python. This release carries the prebuilt game runtime and downloads its pinned Zig compiler automatically; the launcher checks and repairs managed files itself."
        } else {
            "You do not need to install LLVM, CMake, Ninja, NASM or Python yourself. On Windows the source build still needs Visual Studio C++ Build Tools and the Windows SDK; the launcher checks both and links to the exact missing component."
        };
        ui.label(crate::i18n::text(note).size(11.5).color(p.muted));
    });

    if cfg!(windows) {
        widgets::section(ui, &p, "Managed build tools", |ui| {
            let player_mode = crate::engine::root()
                .is_some_and(|root| crate::player_build::payload_started(&root));
            ui.label(
                crate::i18n::text(if player_mode {
                    "EmblemWeave downloads these pinned tools itself when needed. They stay in engine\\fefw-recomp\\tools and are not added to the system PATH. Checked archives stay in tools\\download so a repair can work offline."
                } else {
                    "EmblemWeave downloads these pinned tools itself when this PC has no usable copy. They stay in engine\\fefw-recomp\\tools and are not added to the system PATH. Checked archives stay in tools\\download so a repair can work offline."
                })
                    .size(12.0)
                    .color(p.body),
            );
            ui.add_space(4.0);
            let mut total_bytes = 0u64;
            for piece in crate::portable::PIECES {
                // A release package carries the prebuilt runtime: only Python and Zig are fetched for the player build.
                if player_mode && !matches!(piece.key, "python" | "zig") {
                    continue;
                }
                total_bytes += piece.bytes;
                let is_carried = crate::portable::carried(piece);
                let (tone, detail) = if is_carried {
                    (Tone::Ok, format!("{} carried in tools\\bin", piece.version))
                } else if fetch.running && fetch.line.contains(piece.file) {
                    (Tone::Accent, format!("{} working now", piece.version))
                } else if fetch.running {
                    (Tone::Neutral, format!("{} queued", piece.version))
                } else {
                    (
                        Tone::Neutral,
                        format!(
                            "{} downloads when this PC has no usable copy",
                            piece.version
                        ),
                    )
                };
                widgets::status_line(ui, &p, tone, piece.name, &detail);
            }
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text(if player_mode {
                    format!(
                        "About {:.0} MB the first time: Python and the Zig compiler. The prebuilt game runtime is already in the release zip.",
                        total_bytes as f64 / 1e6
                    )
                } else {
                    format!(
                        "About {:.0} MB if every managed tool must be downloaded. The six CMake source archives add about 25 MB.",
                        total_bytes as f64 / 1e6
                    )
                })
                .size(11.0)
                .color(p.muted),
            );
            let damage = crate::portable::damage();
            if !damage.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    crate::i18n::text(format!(
                        "{} managed tool(s) have missing or damaged files: {}",
                        damage.len(),
                        damage
                            .iter()
                            .map(|d| d.summary())
                            .collect::<Vec<_>>()
                            .join("; ")
                    ))
                    .size(11.5)
                    .color(p.warn),
                );
                if widgets::button(ui, &p, "Repair build tools", true)
                    .on_hover_text(crate::i18n::tr("Downloads only the damaged pieces again and checks each archive against its pinned SHA-256. Rebuild afterwards."))
                    .clicked()
                {
                    app.start(JobKind::Toolchain);
                }
            }
        });
    }

    widgets::section(ui, &p, "Updates and existing builds", |ui| {
        ui.label(
            crate::i18n::text(
                "An EmblemWeave update replaces the launcher, documentation and engine sources in place. It does not delete your settings, saves, mods, fetched tools or built game, and it does not force a rebuild. Build reuses what is already there and only regenerates when the engine revision, compiler/toolchain or build settings actually changed.",
            )
            .size(12.0)
            .color(p.body),
        );
        ui.add_space(5.0);
        for (name, path) in [
            (
                "Settings, saves, mods and logs",
                crate::config::Config::dir(),
            ),
            ("Engine sources and build", crate::engine::root()),
            ("The game's run folder", crate::engine::run_dir()),
        ] {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    crate::i18n::text(format!("{name}:"))
                        .size(11.0)
                        .color(p.muted),
                );
                match path {
                    Some(path) => ui.label(
                        crate::i18n::text(path.display().to_string())
                            .size(11.0)
                            .monospace()
                            .color(p.ink),
                    ),
                    None => ui.label(
                        crate::i18n::text("not selected yet")
                            .size(11.0)
                            .color(p.muted),
                    ),
                };
            });
        }
        ui.add_space(4.0);
        widgets::pending_note(
            ui,
            &p,
            "Keep these folders when moving or backing up the launcher. Do not delete them to \"start fresh\" unless you intend to lose saves and rebuild the game.",
        );
    });

    if !blocking.is_empty() {
        widgets::section(ui, &p, "Needs attention", |ui| {
            for row in &blocking {
                row_view(app, ui, &p, row);
            }
        });
    }

    // Everything technical is still here, one deliberate step away.
    widgets::section_drawer(
        ui,
        &p,
        "dependencies",
        "All dependencies",
        if first_build {
            "everything found; one step on the first build"
        } else if all_ready {
            "everything found"
        } else {
            "detailed matrix"
        },
        false,
        |ui| {
            // The distinction people trip over: a release that bundles the
            // translator does not need the .NET SDK, only the runtime it ships.
            for key in ["dotnet-sdk", "sdk"] {
                if let Some(r) = deps::row(&rows, key) {
                    if matches!(r.status, Status::NotNeeded { .. }) {
                        let _ = widgets::pending_note(
                            ui,
                            &p,
                            &format!("{}: {}", r.dep.name, r.status.detail()),
                        );
                    }
                }
            }
            for stage in [
                Stage::Decode,
                Stage::Recompile,
                Stage::Build,
                Stage::Translate,
            ] {
                let stage_rows: Vec<&Row> = rows
                    .iter()
                    .filter(|r| r.dep.stages.contains(&stage))
                    .collect();
                if stage_rows.is_empty() {
                    continue;
                }
                ui.add_space(4.0);
                widgets::eyebrow(ui, &p, stage.label());
                ui.add_space(3.0);
                for row in stage_rows {
                    row_view(app, ui, &p, row);
                }
            }
            ui.add_space(5.0);
            ui.label(crate::i18n::text("Detection details and executable paths are included in the hover text and in Diagnostics → Export report.").size(10.5).color(p.muted));
        },
    );
}

#[cfg(not(target_os = "linux"))]
fn row_view(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette, row: &Row) {
    let status = &row.status;
    let tone = tone(status);
    ui.horizontal_wrapped(|ui| {
        widgets::status_dot(ui, p, tone);
        ui.label(
            crate::i18n::text(row.dep.name)
                .font(theme::semibold(12.5))
                .color(p.ink),
        );
        widgets::pill(ui, p, status.label(), tone);
        if let Some(min) = row.dep.min {
            ui.label(
                crate::i18n::text(format!("needs {min}"))
                    .size(11.0)
                    .color(p.muted),
            );
        }
        ui.label(
            crate::i18n::text(if row.required {
                "required"
            } else {
                "optional here"
            })
            .size(10.5)
            .color(p.muted),
        );
    });
    ui.horizontal_top(|ui| {
        ui.add_space(14.0);
        ui.vertical(|ui| {
            ui.add(egui::Label::new(crate::i18n::text(status.detail()).size(11.5).color(p.body)).wrap());
            ui.add(egui::Label::new(crate::i18n::text(row.dep.note).size(11.0).color(p.muted)).wrap());
        });
        if !status.ok() {
            if let Some(install) = row.dep.install {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    match install {
                        deps::Install::Provisioned(_) => {
                            let job = crate::provision::job();
                            if job.running {
                                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                                ui.label(crate::i18n::text("Preparing…").size(10.5).color(p.muted));
                                ui.ctx().request_repaint_after(Duration::from_millis(250));
                            } else if widgets::button(ui, p, "Install", true)
                                .on_hover_text(install.line())
                                .clicked()
                            {
                                match crate::provision::start_install_for(row.dep.key) {
                                    Ok(()) => app.notify(
                                        "Preparing this dependency in the background. The check updates when it finishes.",
                                        Tone::Neutral,
                                    ),
                                    Err(e) => app.notify(e, Tone::Bad),
                                }
                            }
                        }
                        _ if install.runnable() => {
                            if widgets::button(ui, p, "Install", true)
                                .on_hover_text(format!("Runs in a new window:\n{}", install.line()))
                                .clicked()
                            {
                                match crate::engine::start_install_lines(&[install.line().to_string()]) {
                                    Ok(_) => app.notify("Installing in a new window. Accept the permission prompt, then press Check again.", Tone::Ok),
                                    Err(e) => app.notify(e, Tone::Bad),
                                }
                            }
                        }
                        _ => {
                            ui.vertical(|ui| {
                                ui.label(crate::i18n::text("Manual step").size(10.0).color(p.warn)).on_hover_text(install.line());
                                if row.dep.key == "sdk" {
                                    ui.hyperlink_to(crate::i18n::text("Download page"), deps::WINDOWS_SDK_URL);
                                }
                            });
                        }
                    }
                });
            }
        }
    });
    ui.add_space(7.0);
    let line = ui.available_rect_before_wrap();
    ui.painter().hline(
        line.x_range(),
        line.top(),
        egui::Stroke::new(1.0_f32, theme::alpha(p.line, 100)),
    );
    ui.add_space(6.0);
}

// ---------------------------------------------------------------------------
// Linux: the dedicated dependency-management page
// ---------------------------------------------------------------------------

/// The Linux Requirements page. Every dependency has its own row with a purpose, classification, detected version,
/// minimum, update state, install state and, where the launcher can act on it, an Install, Update or Repair button.
/// Install, update and repair run asynchronously in the background with progress, verification, rollback and full
/// logging; no terminal window is opened.
#[cfg(target_os = "linux")]
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    use crate::dep_manager::{self, Need, Row as DepRow};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    static ASKED: AtomicBool = AtomicBool::new(false);
    static LAST_SPEC: OnceLock<Mutex<String>> = OnceLock::new();

    let p = app.config.theme.palette();
    widgets::page_header(
        ui,
        &p,
        "Requirements",
        "Linux dependencies: what EmblemWeave needs, what is installed, and install, update or repair without opening a terminal.",
    );

    // One online update check when the page is first shown; later rechecks are explicit.
    if !ASKED.swap(true, Ordering::SeqCst) && dep_manager::job().is_none() {
        dep_manager::start_refresh();
    }

    let rows: Vec<DepRow> = dep_manager::cached_rows();
    let job = dep_manager::job();
    let outcome = dep_manager::outcome();
    let checking = dep_manager::is_checking();
    let busy = job.is_some();
    let blocking: Vec<&DepRow> = rows.iter().filter(|r| r.blocking()).collect();
    let automatic_blocking: Vec<&DepRow> = blocking
        .iter()
        .copied()
        .filter(|r| r.installable())
        .collect();
    let manual_blocking: Vec<&DepRow> = blocking
        .iter()
        .copied()
        .filter(|r| !r.installable())
        .collect();
    let optional_missing: Vec<&DepRow> = rows
        .iter()
        .filter(|r| r.dep.need == Need::Optional && r.installable() && !r.ok())
        .collect();
    let log_file = dep_manager::log_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "{data}/logs/dependencies.log".into());
    let mut start: Option<String> = None;

    if let Some(job) = &job {
        widgets::section(ui, &p, "Dependency operation in progress", |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                ui.label(
                    crate::i18n::text(&job.label)
                        .font(theme::semibold(13.0))
                        .color(p.ink),
                );
                ui.label(
                    crate::i18n::text(format!("{} s elapsed", job.elapsed.as_secs()))
                        .size(11.0)
                        .color(p.muted),
                );
            });
            ui.add_space(4.0);
            widgets::status_line(ui, &p, Tone::Accent, "Current step", &job.line);
            ui.add_space(4.0);
            widgets::progress_bar(ui, &p, job.fraction);
            ui.add_space(3.0);
            ui.label(
                crate::i18n::text(format!(
                    "You can keep using the other pages while this runs. Every download, command, error and verification step is saved in {log_file}."
                ))
                .size(11.0)
                .color(p.muted),
            );
        });
    } else if let Some(out) = &outcome {
        widgets::section(
            ui,
            &p,
            if out.ok {
                "Last dependency operation"
            } else {
                "Dependency operation failed"
            },
            |ui| {
                widgets::status_line(
                    ui,
                    &p,
                    if out.ok { Tone::Ok } else { Tone::Bad },
                    if out.ok {
                        "Completed and verified"
                    } else {
                        "Did not finish"
                    },
                    &out.summary,
                );
                if !out.ok {
                    ui.add_space(4.0);
                    widgets::error_note(
                        ui,
                        &p,
                        &format!(
                            "No half-installed component was kept: a failed update or repair leaves the previous working copy in place. Full output: {log_file}"
                        ),
                    );
                }
                if !out.details.is_empty() {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("dep-outcome-log")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for line in &out.details {
                                ui.label(
                                    crate::i18n::text(line).size(10.5).monospace().color(p.body),
                                );
                            }
                        });
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if !out.ok && widgets::button(ui, &p, "Retry", true).clicked() {
                        let last = LAST_SPEC
                            .get_or_init(|| Mutex::new(String::new()))
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        if !last.is_empty() {
                            start = Some(last);
                        }
                    }
                    if widgets::button(ui, &p, "Dismiss", true).clicked() {
                        dep_manager::dismiss_outcome();
                    }
                });
            },
        );
    }

    widgets::section(ui, &p, "Readiness", |ui| {
        ui.horizontal_top(|ui| {
            widgets::status_dot(
                ui,
                &p,
                if blocking.is_empty() {
                    Tone::Ok
                } else {
                    Tone::Bad
                },
            );
            ui.vertical(|ui| {
                ui.label(
                    crate::i18n::text(if blocking.is_empty() {
                        "Linux dependencies are ready"
                    } else {
                        "Some dependencies need attention"
                    })
                    .font(theme::display(19.0))
                    .color(if blocking.is_empty() { p.ok } else { p.warn }),
                );
                ui.label(
                    crate::i18n::text(if blocking.is_empty() {
                        "Every required dependency is installed and passes its check.".to_string()
                    } else {
                        format!(
                            "{} required {} not ready: {}.",
                            blocking.len(),
                            if blocking.len() == 1 {
                                "dependency is"
                            } else {
                                "dependencies are"
                            },
                            blocking
                                .iter()
                                .map(|r| r.dep.name)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
                    .size(12.5)
                    .color(p.body),
                );
                if checking {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                        ui.label(
                            crate::i18n::text(
                                "Rechecking installed dependencies and looking for updates…",
                            )
                            .size(11.0)
                            .color(p.muted),
                        );
                    });
                }
            });
        });
        ui.add_space(7.0);
        ui.horizontal_wrapped(|ui| {
            let can_all = !busy && !automatic_blocking.is_empty();
            if widgets::primary_button(ui, &p, "Install All Required", can_all)
                .on_hover_text(crate::i18n::tr(
                    "Installs or repairs every missing required dependency the launcher can provide, one after another, with progress, verification and rollback. Optional components and source-build tools are not included.",
                ))
                .clicked()
            {
                start = Some("required".into());
            }
            let can_optional = !busy && !optional_missing.is_empty();
            if widgets::button(ui, &p, "Install optional components", can_optional)
                .on_hover_text(crate::i18n::tr(
                    "Installs the optional diagnostic components that are missing, such as the Vulkan validation layer. Nothing optional is ever downloaded unless you ask.",
                ))
                .clicked()
            {
                start = Some("optional".into());
            }
            if widgets::button(ui, &p, "Recheck installed dependencies", !busy).clicked() {
                if dep_manager::start_refresh() {
                    app.notify("Rechecking Linux dependencies and updates in the background…", Tone::Neutral);
                } else {
                    app.notify("A dependency check is already running.", Tone::Neutral);
                }
            }
            if busy {
                ui.label(
                    crate::i18n::text("A dependency operation is already running; wait for it to finish before starting another.")
                        .size(11.0)
                        .color(p.muted),
                );
            }
        });
        if !manual_blocking.is_empty() {
            ui.add_space(4.0);
            for row in &manual_blocking {
                ui.label(
                    crate::i18n::text(format!("• {}: {}", row.dep.name, row.status.why))
                        .size(11.5)
                        .color(p.body),
                );
            }
        }
        ui.add_space(3.0);
        ui.label(
            crate::i18n::text(format!(
                "Everything runs inside the launcher without terminal windows. Complete downloads, commands, verification results and errors are logged to {log_file}."
            ))
            .size(11.0)
            .color(p.muted),
        );
    });

    for (title, need) in [
        ("Required dependencies", Need::Required),
        ("Optional dependencies", Need::Optional),
        (
            "Conditional build tools (only for rebuilding the engine from source)",
            Need::Conditional,
        ),
        (
            "Development-only tools (source development and packaging; not needed to run EmblemWeave)",
            Need::DevOnly,
        ),
    ] {
        let group: Vec<&DepRow> = rows.iter().filter(|r| r.dep.need == need).collect();
        if group.is_empty() {
            continue;
        }
        widgets::section(ui, &p, title, |ui| {
            for row in group {
                dep_row(app, ui, &p, row, busy, &mut start);
            }
        });
    }

    // One action per frame, handled after the rows so the UI borrow ends before the job starts.
    if let Some(spec) = start {
        match dep_manager::start_install(&spec) {
            Ok(msg) => {
                *LAST_SPEC
                    .get_or_init(|| Mutex::new(String::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = spec;
                app.notify(msg, Tone::Accent);
            }
            Err(e) => app.notify(e, Tone::Warn),
        }
    }

    widgets::section(ui, &p, "Player requirements", |ui| {
        for (name, detail) in [
            (
                "A 64-bit x86-64 Linux system",
                "with glibc 2.35 or newer (Ubuntu 22.04 and later) for this build",
            ),
            (
                "A Vulkan 1.3 graphics driver",
                "Mesa RADV, Intel ANV or NVIDIA; your distribution supplies the driver",
            ),
            (
                "Your own game dump",
                "chosen on Game Setup; it stays where it is",
            ),
            (
                "About 30 GB free",
                "for the game data, plus space for build output",
            ),
            (
                "Internet for managed downloads",
                "only when a dependency is missing or an update is requested",
            ),
        ] {
            widgets::status_line(ui, &p, Tone::Neutral, name, detail);
        }
        ui.add_space(3.0);
        ui.label(
            crate::i18n::text("The packaged AppImage and tarball include the native engine, its Python wheels and the shader translator. clang, CMake, Ninja and bash are only needed if you choose to rebuild the engine from source; they are listed as conditional and are never installed by Install All Required.")
                .size(11.5)
                .color(p.muted),
        );
    });

    if busy || checking {
        ui.ctx().request_repaint_after(Duration::from_millis(150));
    }
}

#[cfg(target_os = "linux")]
fn dep_row(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &theme::Palette,
    row: &crate::dep_manager::Row,
    busy: bool,
    start: &mut Option<String>,
) {
    use crate::dep_manager::{InstallKind, Need};

    let tone = match row.dep.need {
        Need::Required => {
            if row.ok() {
                Tone::Ok
            } else {
                Tone::Bad
            }
        }
        _ => {
            if row.ok() {
                Tone::Ok
            } else {
                Tone::Neutral
            }
        }
    };
    ui.horizontal_wrapped(|ui| {
        widgets::status_dot(ui, p, tone);
        ui.label(
            crate::i18n::text(row.dep.name)
                .font(theme::semibold(12.5))
                .color(p.ink),
        );
        widgets::pill(ui, p, row.status.state.label(), tone);
        widgets::pill(ui, p, row.dep.need.label(), Tone::Neutral);
        if let Some(min) = row.dep.min {
            ui.label(
                crate::i18n::text(format!("minimum {min}"))
                    .size(10.5)
                    .color(p.muted),
            );
        }
    });
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.add_space(14.0);
        ui.label(
            crate::i18n::text(format!(
                "Detected: {}",
                row.status
                    .version
                    .clone()
                    .unwrap_or_else(|| "not found".into())
            ))
            .size(11.5)
            .color(p.ink),
        );
        ui.label(crate::i18n::text("•").size(11.0).color(p.muted));
        ui.label(
            crate::i18n::text(format!("Update status: {}", row.status.update))
                .size(11.5)
                .color(p.ink),
        );
        if let Some(meets) = row.status.meets_min {
            ui.label(crate::i18n::text("•").size(11.0).color(p.muted));
            ui.label(
                crate::i18n::text(if meets {
                    "Meets minimum: yes"
                } else {
                    "Meets minimum: no"
                })
                .size(11.5)
                .color(if meets { p.body } else { p.warn }),
            );
        }
    });
    ui.horizontal_top(|ui| {
        ui.add_space(14.0);
        ui.vertical(|ui| {
            ui.add(
                egui::Label::new(
                    crate::i18n::text(format!("Used for: {}", row.dep.purpose))
                        .size(11.5)
                        .color(p.body),
                )
                .wrap(),
            );
            ui.add(
                egui::Label::new(
                    crate::i18n::text(row.dep.need_note)
                        .size(11.0)
                        .color(p.muted),
                )
                .wrap(),
            );
            ui.add(
                egui::Label::new(
                    crate::i18n::text(format!("Installation status: {}", row.status.detail))
                        .size(11.5)
                        .color(p.body),
                )
                .wrap(),
            );
            if !row.status.why.is_empty() {
                ui.add(
                    egui::Label::new(
                        crate::i18n::text(format!("How to resolve: {}", row.status.why))
                            .size(11.5)
                            .color(if row.blocking() { p.warn } else { p.body }),
                    )
                    .wrap(),
                );
            }
            ui.add_space(3.0);
            let action = row.action_label();
            if !action.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    if widgets::button(ui, p, action, !busy)
                        .on_hover_text(crate::i18n::tr(if row.dep.install == InstallKind::Managed {
                            "Runs inside the launcher: downloads to a temporary folder, verifies integrity, installs under the launcher's data folder for this user, and rolls back if anything fails."
                        } else {
                            "Runs the distribution's package manager with non-interactive arguments. Your desktop's polkit dialog asks for authorization; no terminal window opens. The result is verified before it is reported as installed."
                        }))
                        .clicked()
                    {
                        *start = Some(row.dep.id.to_string());
                    }
                });
            }
            let method = match row.dep.install {
                InstallKind::Managed => "launcher-managed, user-local under {data}/tools (no root)",
                InstallKind::System => "system package manager, authorized through the desktop polkit prompt",
                InstallKind::Bundled => "bundled with this release",
                InstallKind::Manual => "manual step; not installed automatically",
            };
            egui::CollapsingHeader::new(crate::i18n::text("View diagnostic details"))
                .id_salt(("dep-detail", row.dep.id))
                .show(ui, |ui| {
                    ui.label(crate::i18n::text(format!("Check result: {}", row.status.detail)).size(11.0).color(p.body));
                    ui.label(crate::i18n::text(format!("Install method: {method}")).size(11.0).color(p.body));
                    ui.label(
                        crate::i18n::text(format!(
                            "Minimum version: {}",
                            row.dep.min.unwrap_or("none")
                        ))
                        .size(11.0)
                        .color(p.body),
                    );
                    if let Some(path) = &row.status.path {
                        ui.label(crate::i18n::text(format!("Path: {}", path.display())).size(11.0).monospace().color(p.body));
                    }
                    if !row.status.why.is_empty() {
                        ui.label(crate::i18n::text(format!("Resolution: {}", row.status.why)).size(11.0).color(p.body));
                    }
                });
        });
    });
    ui.add_space(7.0);
    let line = ui.available_rect_before_wrap();
    ui.painter().hline(
        line.x_range(),
        line.top(),
        egui::Stroke::new(1.0_f32, theme::alpha(p.line, 100)),
    );
    ui.add_space(6.0);
    let _ = app;
}
