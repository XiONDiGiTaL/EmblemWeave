//! The first-run guide. Every screen reads real detection, dependency and job
//! state; its step and dismissal are kept in the config so closing the launcher
//! halfway through resumes in the same place. The guide never claims a step is
//! done because the player pressed Continue.

use crate::jobs::JobKind;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{self};

const STEP_BUILD: u8 = 3;
const STEP_READY: u8 = 4;

/// Whether the guide belongs on screen. A screenshot/tour run must not have a dialog in the
/// way; otherwise an uncompleted first-run guide stays available even when the engine is
/// already shipped (the native Linux package), because the player still has to choose game
/// files before Play can work.
pub fn wanted(app: &App) -> bool {
    app.config.onboarding.introduced
        && !app.config.onboarding.completed
        && !app.config.onboarding.dismissed
        && app.screenshot.is_none()
        && app.tour.is_none()
        && app.confirm.is_none()
}

/// Show the guide if it is wanted. Called after the page and floating panels so
/// its veil is the topmost thing on screen.
pub fn show(app: &mut App, ctx: &egui::Context) {
    if !wanted(app) {
        return;
    }
    let p = app.config.theme.palette();
    let data_ready = app.game.files_readable();
    let rows = crate::deps::cached();
    let blocking = rows
        .as_deref()
        .map(crate::deps::blocking)
        .map(|v| v.len())
        .unwrap_or(0);
    let ready = crate::engine::can_play();
    let detecting = app.running(JobKind::Detect).is_some();
    let building = app.running(JobKind::Engine).is_some();

    // Linux cannot run the Windows build tools, so the guide must not send the player to a screen
    // where no install is possible. That screen exists only on a build host; elsewhere the engine
    // step explains where the engine comes from.
    let host_builds = crate::platform::build_supported();
    // Windows and Linux are both native build hosts. `build_supported` is false on Linux until the tools are
    // present, so using it here would hide the tools screen from exactly the user who needs to install them and
    // send them to the Proton path instead. The capability is the platform; the toolchain is checked on step 2.
    let native_platform = cfg!(windows) || cfg!(target_os = "linux");
    // A Windows release player build carries its runtime and provisions Zig and Python itself. It has no
    // build-tool checklist to finish, so the guide goes straight from the game files to preparing the game.
    // Source checkouts and native Linux builds keep the tools screen.
    let managed_player = crate::player_build::player_mode();
    // A packaged Linux release ships its native engine; it needs no compiler, CMake, Ninja or
    // dav1d development files to play, so the guide must not hold those over the player. If the
    // prebuilt engine is missing, `native_engine` is false and the tools screen still explains
    // how to restore or rebuild it.
    let prebuilt_native = crate::engine::native_engine();
    let tools_screen = native_platform && !managed_player && !prebuilt_native;
    let fetch = crate::portable::fetch_status();
    let step = guide_step(
        app.config.onboarding.step,
        native_platform,
        tools_screen,
        data_ready || detecting || app.game.checks.is_empty(),
        // On a native host whose toolchain is not present yet, stay on the tools screen even before the first
        // background dependency report arrives. Otherwise a stored step 3 briefly shows the Proton path on a
        // Linux machine that is about to be told to install clang.
        tools_screen && ((native_platform && !host_builds) || (rows.is_some() && blocking > 0)),
        ready,
    );

    let titles = if native_platform {
        [
            "Welcome to EmblemWeave",
            "Choose your game files",
            "Install the build tools",
            "Preparing the game",
            "You are ready to play",
        ]
    } else {
        [
            "Welcome to EmblemWeave",
            "Choose your game files",
            "Install the build tools",
            "Get the Windows engine",
            "You are ready to play",
        ]
    };
    // On a build host the guide starts the build as soon as the game files are ready, so the
    // player never has to find a separate Build button. One automatic attempt is remembered
    // for this window: a failed build shows its reason and a manual Build button, not a loop.
    let auto_build_id = egui::Id::new("first-run-auto-build");
    let auto_build_started = ctx
        .data(|d| d.get_temp::<bool>(auto_build_id))
        .unwrap_or(false);
    if step == STEP_BUILD
        && host_builds
        && data_ready
        && !building
        && !ready
        && !auto_build_started
        && last_build_failure(app).is_none()
        && app.can_start_build()
        && app.start_build()
    {
        ctx.data_mut(|d| d.insert_temp(auto_build_id, true));
    }

    let title = titles[step as usize];
    let subtitle = if step == 0 {
        "A one-time setup, with the real state of your PC shown at every step.".to_string()
    } else {
        format!(
            "Step {} of {}  ·  saved automatically",
            screen_number(tools_screen, step),
            screen_count(tools_screen)
        )
    };

    #[derive(Clone, Copy)]
    enum Action {
        Step(u8),
        ChooseFolder,
        SetupPage,
        Install,
        Provision,
        PickEngine,
        UseEnginePath,
        Recheck,
        Build,
        Play,
        Finish,
        Dismiss,
    }
    let action: std::cell::Cell<Option<Action>> = std::cell::Cell::new(None);

    let engine_path_id = egui::Id::new("first-run-engine-path");
    let mut engine_path = ctx
        .data(|d| d.get_temp::<String>(engine_path_id))
        .unwrap_or_default();

    let shown = widgets::modal(
        ctx,
        &p,
        "first-run-guide",
        title,
        &subtitle,
        700.0,
        |ui| {
            ui.set_min_height(300.0);
            match step {
                0 => {
                    ui.label(
                        crate::i18n::text(if native_platform {
                            "A native PC copy, built from your own copy of the game."
                        } else {
                            "A Windows PC build of the game, run through Proton from your own copy."
                        })
                        .font(theme::display(18.0))
                        .color(p.ink),
                    );
                    ui.add_space(5.0);
                    ui.label(crate::i18n::text(if cfg!(windows) {
                    "The launcher checks this PC and downloads the build tools it can carry into its own folder; it does not install system-wide tools without asking. Your game dump is read where it is, and saves, mods and settings stay in the launcher's own folder."
                } else {
                    "Nothing is downloaded or run without asking. Your game dump is read where it is, and saves, mods and settings stay in the launcher's own folder."
                }).size(12.0).color(p.body));
                    ui.add_space(14.0);
                    intro_row(
                        ui,
                        &p,
                        1,
                        "Point at your game files",
                        "Choose the folder that holds exefs and romfs. The guide checks what it can read before it lets you continue.",
                    );
                    if managed_player {
                        intro_row(
                            ui,
                            &p,
                            2,
                            "Nothing else to install",
                            "EmblemWeave downloads and checks only the support files it needs inside its own folder. No developer tools or system-wide installs are needed.",
                        );
                        intro_row(
                            ui,
                            &p,
                            3,
                            "Press Play",
                            "The first time, EmblemWeave builds the game from your copy and then starts it. Later launches only redo what changed.",
                        );
                    } else {
                        let tools_title = if cfg!(windows) {
                            "Install the tools once"
                        } else if native_platform {
                            "Install the native tools"
                        } else {
                            "Get the Windows engine"
                        };
                        let tools_body = if cfg!(windows) {
                            "The guide asks Windows to install only what this PC is missing. A release with the bundled shader translator needs no .NET SDK."
                        } else if native_platform {
                            "The guide checks clang, clang++, CMake, Ninja, Python 3 and bash. Requirements names the packages for your distribution; nothing from Windows is needed."
                        } else {
                            "Point the launcher at an engine folder built on a Windows PC. Nothing is compiled on this Linux host."
                        };
                        intro_row(ui, &p, 2, tools_title, tools_body);
                        intro_row(
                            ui,
                            &p,
                            3,
                            if native_platform {
                                "Build once, then play"
                            } else {
                                "Play through Proton"
                            },
                            if native_platform {
                                "The first build is the slow one. Later builds only redo what changed, and this guide remembers where you stopped."
                            } else {
                                "The engine runs through Proton, umu-run or Wine. Saves, mods and settings stay in this launcher's folder."
                            },
                        );
                    }
                }
                1 => {
                    ui.label(
                        crate::i18n::text(
                            "EmblemWeave reads these files once; it never changes or moves them.",
                        )
                        .size(12.0)
                        .color(p.body),
                    );
                    ui.add_space(9.0);
                    file_row(
                        ui,
                        &p,
                        "Game code (exefs/main)",
                        app.game.exefs.is_some(),
                        app.game.exefs.as_ref(),
                    );
                    file_row(
                        ui,
                        &p,
                        "Game data (romfs or NSP)",
                        app.game.romfs.is_some() || app.game.nup.is_some(),
                        app.game.romfs.as_ref().or(app.game.nup.as_ref()),
                    );
                    file_row(
                        ui,
                        &p,
                        "Title metadata (optional)",
                        app.game.nacp.is_some(),
                        app.game.nacp.as_ref(),
                    );
                    ui.add_space(9.0);
                    if detecting {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                            ui.label(
                                crate::i18n::text("Checking the folder…")
                                    .size(12.0)
                                    .color(p.body),
                            );
                        });
                    } else if data_ready {
                        if let Some((name, version)) = &app.game.title {
                            widgets::status_line(
                                ui,
                                &p,
                                Tone::Ok,
                                "Game found",
                                &format!("{name} · v{version}"),
                            );
                        } else {
                            widgets::status_line(
                                ui,
                                &p,
                                Tone::Ok,
                                "Game files found",
                                "The title name was not in the metadata, but the executable and data are readable.",
                            );
                        }
                    } else if !app.config.paths.game_root.trim().is_empty() {
                        widgets::error_note(
                            ui,
                            &p,
                            "That folder does not contain a readable exefs/main and romfs (or NSP). Choose the folder that holds both, or open Game Setup to pick each file.",
                        );
                    } else {
                        widgets::empty_note(
                            ui,
                            &p,
                            "No game folder chosen yet",
                            "An extracted game folder usually has an exefs folder and a romfs folder side by side. A folder holding an NSP works too.",
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if widgets::primary_button(ui, &p, "Choose game folder…", !detecting)
                            .clicked()
                        {
                            action.set(Some(Action::ChooseFolder));
                        }
                        if widgets::button(ui, &p, "Advanced setup", true).clicked() {
                            action.set(Some(Action::SetupPage));
                        }
                    });
                    ui.add_space(3.0);
                    ui.label(crate::i18n::text("Advanced setup can point at each file separately and decode a packed package.").size(10.5).color(p.muted));
                }
                2 => {
                    ui.label(crate::i18n::text(if cfg!(windows) {
                    "Only the tools that block this build are shown. The release's bundled translator removes the .NET SDK requirement on a normal install."
                } else {
                    "Only the native tools that block this build are shown. The launcher cannot install system packages for you, but Requirements gives the command for your distribution."
                }).size(12.0).color(p.body));
                    if fetch.running {
                        ui.add_space(8.0);
                        widgets::status_line(
                            ui,
                            &p,
                            Tone::Neutral,
                            "Preparing build tools",
                            &fetch.line,
                        );
                        ui.add_space(4.0);
                        widgets::progress_bar(ui, &p, Some(fetch.fraction));
                        ui.label(crate::i18n::text("The launcher is downloading the tools it can carry. Wait for this to finish before installing anything else.").size(10.5).color(p.muted));
                    } else if let Some(error) = &fetch.error {
                        // A failure from an earlier launch is not news once the tools are actually present.
                        if !rows
                            .as_deref()
                            .is_some_and(|r| crate::deps::blocking(r).is_empty())
                        {
                            ui.add_space(8.0);
                            widgets::error_note(
                                ui,
                                &p,
                                &format!("The automatic tool download did not finish: {error}"),
                            );
                            ui.label(crate::i18n::text("You can retry with Check again, or install the remaining tools from Requirements.").size(10.5).color(p.muted));
                        }
                    }
                    ui.add_space(9.0);
                    match rows.as_deref() {
                        None => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                                ui.label(
                                    crate::i18n::text(if cfg!(windows) {
                                        "Checking the build tools and managed resources…"
                                    } else {
                                        "Checking clang, CMake, Ninja, Python and bash…"
                                    })
                                    .size(12.0)
                                    .color(p.body),
                                );
                            });
                        }
                        Some(rows) => {
                            let blocking_rows = crate::deps::blocking(rows);
                            let install_lines = crate::deps::install_lines(rows);
                            let manual = crate::deps::manual_fixes(rows);
                            let has_provisioned = blocking_rows.iter().any(|r| {
                                matches!(r.dep.install, Some(crate::deps::Install::Provisioned(_)))
                            });
                            let provisioned_only = has_provisioned && install_lines.is_empty();
                            if blocking_rows.is_empty() {
                                widgets::status_line(
                                    ui,
                                    &p,
                                    Tone::Ok,
                                    "Build tools ready",
                                    "Every dependency this configuration needs is installed.",
                                );
                            } else {
                                widgets::error_note(
                                    ui,
                                    &p,
                                    &format!(
                                        "{} build tool{} still need{} attention. Continue is available once they are installed and re-checked.",
                                        blocking_rows.len(),
                                        if blocking_rows.len() == 1 { "" } else { "s" },
                                        if blocking_rows.len() == 1 { "s" } else { "" }
                                    ),
                                );
                                ui.add_space(6.0);
                                for row in blocking_rows.iter().take(8) {
                                    ui.horizontal_top(|ui| {
                                        widgets::status_dot(ui, &p, Tone::Warn);
                                        ui.vertical(|ui| {
                                            ui.label(
                                                crate::i18n::text(row.dep.name)
                                                    .font(theme::semibold(12.5))
                                                    .color(p.ink),
                                            );
                                            let detail = row.status.detail();
                                            ui.add(
                                                egui::Label::new(
                                                    crate::i18n::text(compact_path(&detail))
                                                        .size(11.0)
                                                        .color(p.muted),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    });
                                }
                            }
                            if !manual.is_empty() {
                                ui.add_space(7.0);
                                ui.label(
                                    crate::i18n::text("Manual step")
                                        .font(theme::semibold(11.5))
                                        .color(p.warn),
                                );
                                for line in &manual {
                                    ui.add(
                                        egui::Label::new(
                                            crate::i18n::text(format!("• {line}"))
                                                .size(11.0)
                                                .color(p.body),
                                        )
                                        .wrap(),
                                    );
                                }
                                if crate::deps::row(rows, "sdk").is_some_and(|r| r.blocking()) {
                                    ui.hyperlink_to(
                                        crate::i18n::text("Open the Windows SDK download page"),
                                        crate::deps::WINDOWS_SDK_URL,
                                    );
                                }
                            }
                            if provisioned_only {
                                ui.add_space(6.0);
                                ui.label(
                                    crate::i18n::text("The launcher prepares Python and the ZBIC decoder automatically. Press Install missing tools to start that setup in the background, then press Check again.")
                                        .size(11.0)
                                        .color(p.muted),
                                );
                            }
                            ui.add_space(9.0);
                            let can_install = cfg!(windows)
                                && !fetch.running
                                && ((!install_lines.is_empty() && crate::engine::have_winget())
                                    || provisioned_only);
                            ui.horizontal_wrapped(|ui| {
                            if cfg!(windows) {
                                if widgets::primary_button(ui, &p, "Install missing tools", can_install)
                                    .on_hover_text(if fetch.running {
                                        "The launcher is already downloading the tools it can carry. Wait for that to finish.".to_string()
                                    } else if provisioned_only {
                                        "Starts the launcher's automatic Python and ZBIC environment setup in the background.".to_string()
                                    } else if install_lines.is_empty() {
                                        "The remaining tool needs the manual step above.".to_string()
                                    } else {
                                        format!("Runs these in a new window, one after another:\n{}", install_lines.join("\n"))
                                    })
                                    .clicked()
                                {
                                    action.set(Some(if provisioned_only { Action::Provision } else { Action::Install }));
                                }
                            }
                            if widgets::button(ui, &p, "Check again", true).clicked() {
                                action.set(Some(Action::Recheck));
                            }
                            if cfg!(windows) && !blocking_rows.is_empty() && !crate::engine::have_winget() {
                                ui.label(crate::i18n::text("winget is not available; Requirements lists the manual links.").size(10.5).color(p.warn));
                            }
                        });
                            // Native is the default on Linux, but a prebuilt Windows engine through Proton is still a
                            // supported path. Offer it here so the native tools screen never becomes a dead end for
                            // someone who does not want a compiler on their machine.
                            if cfg!(target_os = "linux") && !blocking_rows.is_empty() {
                                ui.add_space(4.0);
                                if widgets::button(ui, &p, "Use a prebuilt Windows engine instead", true)
                                .on_hover_text(crate::i18n::tr("Opens Engine setup. The engine runs through Proton, umu-run or Wine; no native build tools are needed on this PC."))
                                .clicked()
                            {
                                action.set(Some(Action::SetupPage));
                            }
                            }
                            if !blocking_rows.is_empty() {
                                ui.add_space(3.0);
                                ui.label(crate::i18n::text("A tool that was installed while the game is open may only appear after reopening the launcher. The check itself is live.").size(10.5).color(p.muted));
                            }
                        }
                    }
                }
                STEP_BUILD => {
                    if ready {
                        widgets::status_line(
                            ui,
                            &p,
                            Tone::Ok,
                            "Build complete",
                            "The native executable is ready.",
                        );
                    } else if !host_builds && cfg!(target_os = "linux") {
                        let engine_built = crate::engine::ready();
                        let text = if engine_built {
                            "The Windows engine is ready. Install Proton, umu-run or Wine to launch it; saves, mods and settings stay here."
                        } else {
                            "This launcher is native Linux; the game engine is the Windows build, run through Proton. Build the game once on a Windows PC, or copy an engine folder from one, then point this launcher at it. Saves, mods and settings stay here."
                        };
                        ui.label(crate::i18n::text(text).size(12.0).color(p.body));
                        ui.add_space(9.0);
                        match crate::engine::root() {
                            Some(root) => file_row(ui, &p, "Engine folder", true, Some(&root)),
                            None => file_row(ui, &p, "Engine folder", false, None),
                        }
                        let runtime = crate::platform::compat_runner_available();
                        ready_row(
                            ui,
                            &p,
                            runtime,
                            "Proton, umu-run or Wine",
                            if runtime {
                                "A compatibility runner was found"
                            } else {
                                "Install Steam and Proton, umu-launcher, or Wine"
                            },
                        );
                        ui.add_space(5.0);
                        ui.horizontal_wrapped(|ui| {
                            let pick_label = if crate::engine::ready() {
                                "Change engine folder…"
                            } else {
                                "Use an engine folder…"
                            };
                            if widgets::primary_button(ui, &p, pick_label, true).clicked() {
                                action.set(Some(Action::PickEngine));
                            }
                            if widgets::button(ui, &p, "Engine setup", true).clicked() {
                                action.set(Some(Action::SetupPage));
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(
                            crate::i18n::text("Or paste the engine folder path:")
                                .size(11.0)
                                .color(p.body),
                        );
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut engine_path)
                                    .hint_text(crate::i18n::tr("…/engine/weavecore"))
                                    .desired_width(380.0)
                                    .font(theme::mono(11.5)),
                            );
                            if widgets::button(ui, &p, "Use this path", true).clicked() {
                                action.set(Some(Action::UseEnginePath));
                            }
                        });
                        ui.label(
                            crate::i18n::text(
                                "If the folder picker does not open, paste the path here instead.",
                            )
                            .size(10.5)
                            .color(p.muted),
                        );
                        ui.add_space(4.0);
                        ui.hyperlink_to(
                            crate::i18n::text("How the Linux build works"),
                            "https://github.com/XiONDiGiTaL/EmblemWeave/blob/main/docs/LINUX.md",
                        );
                        if app.game.exefs.is_none() {
                            ui.add_space(6.0);
                            widgets::error_note(
                                ui,
                                &p,
                                "Choose your game folder first: the engine needs it for the run configuration.",
                            );
                        }
                    } else if !host_builds {
                        widgets::error_note(ui, &p, &crate::platform::build_unsupported_reason());
                    } else if let Some(job) = app.running(JobKind::Engine) {
                        let (stages, stage_fraction) =
                            job.snapshot(|pr| (pr.stages.clone(), pr.fraction));
                        let done = stages
                            .iter()
                            .filter(|s| {
                                matches!(
                                    s.status,
                                    crate::jobs::StageStatus::Done
                                        | crate::jobs::StageStatus::Skipped
                                        | crate::jobs::StageStatus::Failed
                                )
                            })
                            .count();
                        widgets::progress_bar(
                            ui,
                            &p,
                            if stages.is_empty() {
                                None
                            } else {
                                Some(
                                    ((done as f32 + stage_fraction) / stages.len() as f32).min(1.0),
                                )
                            },
                        );
                        ui.add_space(5.0);
                        if let Some(active) = stages
                            .iter()
                            .find(|s| matches!(s.status, crate::jobs::StageStatus::Active))
                        {
                            ui.label(
                                crate::i18n::text(active.name)
                                    .font(theme::semibold(13.0))
                                    .color(p.ink),
                            );
                            ui.label(crate::i18n::text(&active.detail).size(11.5).color(p.body));
                        } else {
                            ui.label(
                                crate::i18n::text("Preparing the build…")
                                    .size(12.0)
                                    .color(p.body),
                            );
                        }
                        ui.add_space(8.0);
                        ui.label(crate::i18n::text("You can close this guide; the build continues in the activity hub at the bottom of the window. Reopening Setup guide from Overview returns here.").size(10.8).color(p.muted));
                    } else {
                        if fetch.running {
                            widgets::status_line(
                                ui,
                                &p,
                                Tone::Neutral,
                                "Preparing build tools",
                                &fetch.line,
                            );
                        }
                        if !managed_player
                            && rows
                                .as_deref()
                                .is_some_and(|r| !crate::deps::blocking(r).is_empty())
                            && !fetch.running
                        {
                            widgets::error_note(
                                ui,
                                &p,
                                "The build is blocked by missing tools. Go back one step to install them.",
                            );
                        } else if app.game.exefs.is_none() {
                            widgets::error_note(
                                ui,
                                &p,
                                "The game files are not chosen yet. Go back one step to point at them.",
                            );
                        } else {
                            ui.label(crate::i18n::text("This compiles a native executable from your dump. It is the one long step; later builds are incremental.").size(12.0).color(p.body));
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                widgets::pill(ui, &p, "one-time", Tone::Accent);
                                widgets::pill(ui, &p, "saves are untouched", Tone::Neutral);
                                widgets::pill(ui, &p, "can run in background", Tone::Neutral);
                            });
                        }
                        if let Some(failed) = last_build_failure(app) {
                            ui.add_space(9.0);
                            widgets::error_note(ui, &p, &failed);
                        }
                        ui.add_space(10.0);
                        let can_build = app.game.exefs.is_some()
                            && (managed_player
                                || fetch.running
                                || rows
                                    .as_deref()
                                    .is_some_and(|r| crate::deps::blocking(r).is_empty()));
                        if widgets::primary_button(ui, &p, "Build the game", can_build).clicked() {
                            action.set(Some(Action::Build));
                        }
                    }
                }
                STEP_READY => {
                    ui.label(crate::i18n::text("The setup path is complete. The launcher will open here next time, with Play ready.").font(theme::display(18.0)).color(p.ink));
                    ui.add_space(12.0);
                    ready_row(
                        ui,
                        &p,
                        data_ready,
                        "Game data",
                        if data_ready {
                            "Executable and data are readable"
                        } else {
                            "Needs game files"
                        },
                    );
                    if host_builds {
                        ready_row(
                            ui,
                            &p,
                            rows.as_deref()
                                .is_some_and(|r| crate::deps::blocking(r).is_empty()),
                            "Build tools",
                            summary_tools(rows.as_deref()),
                        );
                    } else {
                        let runtime = crate::platform::compat_runner_available();
                        ready_row(
                            ui,
                            &p,
                            runtime,
                            "Proton, umu-run or Wine",
                            if runtime {
                                "A compatibility runner was found"
                            } else {
                                "Not found"
                            },
                        );
                    }
                    ready_row(
                        ui,
                        &p,
                        ready,
                        if host_builds {
                            "Native build"
                        } else {
                            "Windows engine"
                        },
                        if ready {
                            "Built and ready to launch"
                        } else {
                            "Not built yet"
                        },
                    );
                    ui.add_space(12.0);
                    widgets::status_line(
                        ui,
                        &p,
                        if ready { Tone::Ok } else { Tone::Warn },
                        "Readiness",
                        if ready {
                            "Everything required is present."
                        } else {
                            "One of the checks above still needs work."
                        },
                    );
                    ui.add_space(7.0);
                    ui.label(crate::i18n::text("Saves, mods, controls and graphics can be changed later from the sidebar. They are not part of this setup path.").size(11.0).color(p.muted));
                }
                _ => {}
            }
        },
        |ui| {
            ui.horizontal(|ui| {
                if step > 0 && step != STEP_READY && !(step == STEP_BUILD && building) {
                    // The tools screen is skipped where it is automatic or where there is no build toolchain,
                    // so Back from the engine screen returns to the game files, not a screen that does not exist.
                    let back = if step == STEP_BUILD && (!tools_screen || !host_builds) {
                        1
                    } else {
                        step - 1
                    };
                    if widgets::button(ui, &p, "Back", true).clicked() {
                        action.set(Some(Action::Step(back)));
                    }
                }
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| match step {
                        0 => {
                            if widgets::button(ui, &p, "Skip for now", true).clicked() {
                                action.set(Some(Action::Dismiss));
                            }
                            if widgets::primary_button(ui, &p, "Get started", true).clicked() {
                                action.set(Some(Action::Step(1)));
                            }
                        }
                        1 => {
                            let can_continue = data_ready;
                            if widgets::primary_button(
                                ui,
                                &p,
                                if detecting { "Checking…" } else { "Continue" },
                                can_continue,
                            )
                            .clicked()
                            {
                                action.set(Some(Action::Step(if tools_screen { 2 } else { STEP_BUILD })));
                            }
                            if !data_ready {
                                ui.label(
                                    crate::i18n::text("Choose a readable game folder to continue.")
                                        .size(10.5)
                                        .color(p.muted),
                                );
                            }
                        }
                        2 => {
                            let can_continue = rows
                                .as_deref()
                                .is_some_and(|r| crate::deps::blocking(r).is_empty());
                            if widgets::primary_button(ui, &p, "Continue", can_continue).clicked() {
                                action.set(Some(Action::Step(3)));
                            }
                        }
                        STEP_BUILD => {
                            if ready {
                                if widgets::primary_button(ui, &p, "Continue", true).clicked() {
                                    action.set(Some(Action::Step(STEP_READY)));
                                }
                            } else if !host_builds && cfg!(target_os = "linux") {
                                let footer = if crate::engine::ready() {
                                    "Install Proton, umu-run or Wine to continue."
                                } else {
                                    "Point this launcher at a built engine to continue."
                                };
                                ui.label(crate::i18n::text(footer).size(10.5).color(p.muted));
                            } else {
                                ui.label(
                                    crate::i18n::text(if fetch.running {
                                        "The tool download continues in the background if this guide is closed."
                                    } else {
                                        "The build continues if this guide is closed."
                                    })
                                    .size(10.5)
                                    .color(p.muted),
                                );
                            }
                        }
                        STEP_READY => {
                            if widgets::primary_button(ui, &p, "Finish setup", ready).clicked() {
                                action.set(Some(Action::Finish));
                            }
                            if ready && widgets::button(ui, &p, "Play now", true).clicked() {
                                action.set(Some(Action::Play));
                            }
                        }
                        _ => {}
                    },
                );
            });
        },
    );

    ctx.data_mut(|d| d.insert_temp(engine_path_id, engine_path.clone()));
    if shown.close {
        app.config.onboarding.dismissed = true;
        app.config.onboarding.step = step;
        ctx.request_repaint();
        return;
    }
    let Some(action) = action.get() else {
        // Reaching a screen is useful progress on its own, even if the player
        // closes the window before pressing Continue.
        if app.config.onboarding.step != step {
            app.config.onboarding.step = step;
        }
        return;
    };
    match action {
        Action::Step(next) => {
            app.config.onboarding.step = next;
            app.config.onboarding.dismissed = false;
        }
        Action::Dismiss => {
            app.config.onboarding.dismissed = true;
            app.config.onboarding.step = step;
            app.notify("Guided setup is ready to resume from Overview", Tone::Neutral);
        }
        Action::SetupPage => {
            app.config.onboarding.dismissed = true;
            app.config.onboarding.step = 1;
            app.open(crate::pages::Page::Setup);
        }
        Action::ChooseFolder => {
            if let Some(folder) = crate::pickers::FileDialog::new().set_title("Choose the folder holding exefs and romfs").pick_folder() {
                app.config.paths = crate::config::Paths { game_root: folder.display().to_string(), ..Default::default() };
                app.config.onboarding.step = 1;
                app.start(JobKind::Detect);
                app.notify("Checking the chosen game folder", Tone::Accent);
            }
        }
        Action::Install => match crate::engine::start_install() {
            Ok(_) => app.notify("Installing build tools in a new window. Accept the Windows prompt, then press Check again.", Tone::Ok),
            Err(e) => app.notify(e, Tone::Bad),
        },
        Action::Provision => {
            let key = if cfg!(target_os = "linux") { "python" } else { "zbic" };
            match crate::provision::start_install_for(key) {
                Ok(()) => app.notify("Preparing the launcher's Python and ZBIC environment in the background. Press Check again when it finishes.", Tone::Neutral),
                Err(e) => app.notify(e, Tone::Bad),
            }
        }
        Action::PickEngine => match crate::pickers::FileDialog::new()
            .set_title("Choose the engine folder (engine/weavecore, legacy engine/fefw-recomp, or an older EmblemWeave copy)")
            .pick_folder()
        {
            Some(dir) => use_engine(app, &dir),
            None => app.notify(
                "The folder picker did not open. Paste the engine folder path in the guide and press Use this path.",
                Tone::Warn,
            ),
        },
        Action::UseEnginePath => {
            let typed = engine_path.trim();
            if typed.is_empty() {
                app.notify("Paste the engine folder path first.", Tone::Warn);
            } else {
                use_engine(app, std::path::Path::new(typed));
            }
        }
        Action::Recheck => {
            crate::platform::forget_compat_runner();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                crate::deps::warm();
                ctx.request_repaint();
            });
            app.notify("Checking the build tools again", Tone::Neutral);
        }
        Action::Build => {
            app.start_build();
        }
        Action::Finish => {
            app.config.onboarding.completed = true;
            app.config.onboarding.dismissed = false;
            app.config.onboarding.step = STEP_READY;
            app.notify("Guided setup complete — Play is ready", Tone::Ok);
        }
        Action::Play => {
            app.config.onboarding.completed = true;
            app.config.onboarding.dismissed = false;
            app.config.onboarding.step = STEP_READY;
            app.play();
        }
    }
    ctx.request_repaint();
}

/// Point the launcher at a built engine, whichever way the folder was chosen.
fn use_engine(app: &mut App, dir: &std::path::Path) {
    match crate::engine::remember_root(dir) {
        Ok(root) => {
            app.config.onboarding.step = STEP_BUILD;
            app.notify(format!("Using the engine in {}", root.display()), Tone::Ok);
        }
        Err(e) => app.notify(e, Tone::Bad),
    }
}

fn intro_row(ui: &mut egui::Ui, p: &theme::Palette, number: usize, title: &str, body: &str) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(25.0), egui::Sense::hover());
        ui.painter()
            .circle_filled(rect.center(), 11.0, theme::alpha(p.accent, 30));
        ui.painter().circle_stroke(
            rect.center(),
            11.0,
            egui::Stroke::new(1.0_f32, theme::alpha(p.accent, 110)),
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            number.to_string(),
            theme::semibold(10.0),
            p.accent_hi,
        );
        ui.vertical(|ui| {
            ui.label(
                crate::i18n::text(title)
                    .font(theme::semibold(13.0))
                    .color(p.ink),
            );
            ui.add(egui::Label::new(crate::i18n::text(body).size(11.5).color(p.body)).wrap());
        });
    });
    ui.add_space(9.0);
}

fn file_row(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    label: &str,
    ok: bool,
    path: Option<&std::path::PathBuf>,
) {
    ui.horizontal_top(|ui| {
        widgets::status_dot(ui, p, if ok { Tone::Ok } else { Tone::Neutral });
        ui.vertical(|ui| {
            ui.label(
                crate::i18n::text(label)
                    .font(theme::semibold(12.5))
                    .color(p.ink),
            );
            let detail = path
                .map(|path| compact_path(&path.display().to_string()))
                .unwrap_or_else(|| {
                    if ok {
                        "found".into()
                    } else {
                        "not found".into()
                    }
                });
            ui.add(
                egui::Label::new(crate::i18n::text(detail).size(10.8).color(if ok {
                    p.muted
                } else {
                    p.warn
                }))
                .wrap(),
            );
        });
    });
    ui.add_space(5.0);
}

fn ready_row(ui: &mut egui::Ui, p: &theme::Palette, ok: bool, label: &str, detail: &str) {
    ui.horizontal_top(|ui| {
        widgets::status_dot(ui, p, if ok { Tone::Ok } else { Tone::Warn });
        ui.vertical(|ui| {
            ui.label(
                crate::i18n::text(label)
                    .font(theme::semibold(12.5))
                    .color(p.ink),
            );
            ui.add(
                egui::Label::new(crate::i18n::text(detail).size(11.0).color(if ok {
                    p.muted
                } else {
                    p.warn
                }))
                .wrap(),
            );
        });
    });
    ui.add_space(7.0);
}

fn summary_tools(rows: Option<&[crate::deps::Row]>) -> &'static str {
    match rows {
        None => "Still checking",
        Some(rows) if crate::deps::blocking(rows).is_empty() => "Every required tool is installed",
        Some(_) => "Missing at least one required tool",
    }
}

fn last_build_failure(app: &App) -> Option<String> {
    let job = app
        .jobs
        .iter()
        .rev()
        .find(|j| j.kind == JobKind::Engine && j.finished())?;
    if crate::engine::ready() {
        return None;
    }
    let failed = job.snapshot(|pr| {
        pr.stages
            .iter()
            .find(|s| matches!(s.status, crate::jobs::StageStatus::Failed))
            .map(|s| format!("The last build stopped at “{}”: {}", s.name, s.detail))
    });
    failed.or_else(|| Some("The last build did not produce a runnable executable. Open the game log for its output.".into()))
}

/// The screen the guide opens on. A stored step is a starting point, not a claim: the real state
/// of the game files, the tools and the build is what decides. `STEP_BUILD` is the widest screen:
/// on a build host it builds, and elsewhere it explains where the engine comes from.
fn guide_step(
    stored: u8,
    build_host: bool,
    tools_screen: bool,
    data_ready: bool,
    tools_blocking: bool,
    ready: bool,
) -> u8 {
    let mut step = stored.min(STEP_READY);
    if ready {
        step = STEP_READY;
    } else if step >= STEP_READY {
        step = STEP_BUILD;
    }
    if step >= 2 && !data_ready {
        step = 1;
    }
    // The tools screen only exists where the launcher must show a build toolchain. A stored step
    // from another install, or from before this rule existed, lands on the prepare screen instead
    // of a screen whose only button can never become enabled.
    if (!build_host || !tools_screen) && step == 2 {
        step = STEP_BUILD;
    }
    // A build that already exists and validates is ready whatever a tools report says: a tool
    // removed after the build must not send a playable install back to the install screen.
    if tools_screen && build_host && !ready && step >= STEP_BUILD && tools_blocking {
        step = 2;
    }
    step
}

/// How many numbered screens the guide has on this platform. The tools screen is not one of them
/// where the launcher does not show it.
fn screen_count(tools_screen: bool) -> u8 {
    if tools_screen {
        4
    } else {
        3
    }
}

/// The number shown for a screen, with the skipped tools screen left out of the count.
fn screen_number(tools_screen: bool, step: u8) -> u8 {
    if tools_screen || step <= 1 {
        step
    } else {
        step - 1
    }
}

fn compact_path(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 74 {
        return text.to_string();
    }
    let tail: String = chars[chars.len() - 58..].iter().collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_host_follows_the_real_state_through_the_tools_screen() {
        // Missing game files always come first, even if a later step was stored.
        assert_eq!(guide_step(3, true, true, false, false, false), 1);
        // Missing tools send a build host back to the screen that installs them.
        assert_eq!(guide_step(STEP_BUILD, true, true, true, true, false), 2);
        // With the tools present the build screen is kept.
        assert_eq!(
            guide_step(STEP_BUILD, true, true, true, false, false),
            STEP_BUILD
        );
        // A ready build is the last screen whatever was stored.
        assert_eq!(guide_step(1, true, true, true, true, true), STEP_READY);
    }

    #[test]
    fn a_managed_player_build_skips_the_tools_screen() {
        // Zig and Python are provisioned by the release itself, so a missing tool report must not
        // stop the guide before the game files are ready to prepare.
        assert_eq!(
            guide_step(STEP_BUILD, true, false, true, true, false),
            STEP_BUILD
        );
        assert_eq!(guide_step(2, true, false, true, true, false), STEP_BUILD);
        assert_eq!(guide_step(1, true, false, true, true, false), 1);
    }

    #[test]
    fn a_non_build_host_never_stops_on_the_tools_screen() {
        // This is the reported dead end: the guide opened on "Install the build tools" and its only
        // button could never enable. The tools report is blocking here by definition, so it must not
        // matter at all.
        assert_eq!(guide_step(2, false, true, true, true, false), STEP_BUILD);
        assert_eq!(
            guide_step(STEP_BUILD, false, true, true, true, false),
            STEP_BUILD
        );
        // A stored Windows step is carried to the engine screen, not dropped or reset.
        assert_eq!(guide_step(2, false, false, true, false, false), STEP_BUILD);
        // The earlier screens still work.
        assert_eq!(guide_step(3, false, true, false, false, false), 1);
        assert_eq!(guide_step(1, false, true, true, false, true), STEP_READY);
    }

    #[test]
    fn the_skipped_screen_is_not_counted() {
        assert_eq!(screen_count(true), 4);
        assert_eq!(screen_count(false), 3);
        assert_eq!(screen_number(true, STEP_BUILD), 3);
        assert_eq!(screen_number(false, STEP_BUILD), 2);
        assert_eq!(screen_number(false, STEP_READY), 3);
        assert_eq!(screen_number(false, 1), 1);
    }
}
