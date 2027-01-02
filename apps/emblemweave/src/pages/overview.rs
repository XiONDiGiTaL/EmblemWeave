//! The landing page: the title, where the project stands, and the next step.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::gamedata::{Severity, TITLE_NAME};
use crate::jobs::JobKind;
use crate::pages::Page;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::{logo, App};
use eframe::egui::{self, Color32, RichText, Sense, Vec2};

/// A lightweight panel opened from the header or a status button. Only one is
/// open at a time, so the page never accumulates floating cards.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Popup {
    WhatsNew,
    QuickHelp,
    GameStatus,
    BuildStatus,
    BuildChanges,
    SetupGuide,
}

/// One honest word for the sidebar: what the user can do right now.
pub fn readiness(app: &App) -> (&'static str, Tone) {
    if app.running(JobKind::Boot).is_some() {
        ("Runtime running", Tone::Accent)
    } else {
        readiness_built(app, crate::engine::ready())
    }
}

fn readiness_built(app: &App, engine_built: bool) -> (&'static str, Tone) {
    if app.running(JobKind::Boot).is_some() {
        ("Runtime running", Tone::Accent)
    } else if app.engine_migration_blocked() {
        ("Engine update needed", Tone::Warn)
    } else if crate::engine::can_play_built(engine_built) {
        // The built game is the strongest thing the user can do, and it is what
        // the Overview card says; without this the sidebar still read "Setup
        // incomplete" over a card that read "Ready to play".
        ("Ready to play", Tone::Accent)
    } else if engine_built {
        ("Runtime missing", Tone::Warn)
    } else if app.game.bootable_inputs() {
        ("Boot test available", Tone::Accent)
    } else if app.game.exefs.is_some() {
        ("Setup incomplete", Tone::Warn)
    } else {
        ("No game data", Tone::Neutral)
    }
}

/// A small in-page notice near Play for the WeaveCore migration. ActionRequired
/// explains what is kept and cleaned up, and offers retry or Engine setup.
fn engine_migration_banner(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    let Some(notice) = app.engine_notice.clone() else {
        return;
    };
    match notice {
        weave_core::LauncherNotice::Migrated => {
            egui::Frame::new()
                .fill(p.panel)
                .stroke(egui::Stroke::new(1.0_f32, p.ok))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(weave_core::MIGRATION_SUCCESS_MESSAGE)
                                .size(12.5)
                                .color(p.ink),
                        )
                        .wrap(),
                    );
                    ui.horizontal(|ui| {
                        if widgets::button(ui, p, "Dismiss", true).clicked() {
                            app.engine_notice = None;
                        }
                    });
                });
        }
        weave_core::LauncherNotice::ActionRequired {
            message,
            can_retry,
        } => {
            egui::Frame::new()
                .fill(p.panel)
                .stroke(egui::Stroke::new(1.0_f32, p.warn))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(RichText::new(&message).size(12.5).color(p.ink)).wrap(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if can_retry
                            && widgets::button(ui, p, "Retry migration", true).clicked()
                        {
                            app.retry_engine_migration();
                        }
                        if widgets::button(ui, p, "Engine setup", true).clicked() {
                            app.open(Page::Setup);
                        }
                    });
                });
        }
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    if app.handheld_ui() {
        show_handheld(app, ui);
        return;
    }
    let p = app.config.theme.palette();
    let host_builds = crate::platform::build_supported();
    let native = crate::engine::native_engine();
    // Evaluate the filesystem checks once for this frame's hero, Play button and next steps.
    let engine_built = crate::engine::ready();
    let ready = crate::engine::can_play_built(engine_built);
    ui.add_space(theme::SPACE_L);

    // Hero: the lockup over a faint electric wash, then the title card.
    egui::Frame::new()
        .fill(p.panel)
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_M + 4))
        .inner_margin(egui::Margin::symmetric(24, 20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                logo::show_lockup(ui, &p, 244.0_f32.min(ui.available_width() * 0.38));
                ui.add_space(theme::SPACE_L);
                ui.vertical(|ui| {
                    ui.add_space(theme::SPACE_M);
                    let (name, version) = app.game.title.clone().unwrap_or_else(|| (TITLE_NAME.to_string(), String::new()));
                    ui.label(RichText::new(name).font(theme::display(26.0)).color(p.ink));
                    ui.horizontal(|ui| {
                        if !version.is_empty() {
                            widgets::pill(ui, &p, &format!("Version {version}"), Tone::Neutral);
                        }
                        widgets::pill(ui, &p, crate::engine::target_label(), Tone::Accent);
                        widgets::pill(ui, &p, "Engine: WeaveCore", Tone::Neutral);
                        if app.config.mod_safe_mode {
                            widgets::pill(ui, &p, "Mod safe mode: code mods off", Tone::Warn);
                        }
                    });
                    ui.add_space(theme::SPACE_S);
                    ui.label(
                        crate::i18n::text("Statically recompiled from your own copy of the game into native code. No emulator.")
                            .size(14.0)
                            .color(p.body),
                    );
                    ui.add_space(theme::SPACE_M);
                    let building = app.running(JobKind::Engine).is_some();
                    let migration_blocked = app.engine_migration_blocked();
                    let fetch = crate::portable::fetch_status();
                    let can_autobuild = host_builds
                        && app.game.files_readable()
                        && app.running(JobKind::Detect).is_none();
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, &p, "▶  Play", (ready || can_autobuild) && !building && !migration_blocked)
                            .on_disabled_hover_text(if migration_blocked {
                                crate::i18n::tr("Finish the engine update before Play.")
                            } else if engine_built && !native {
                                crate::i18n::tr("Install Proton, umu-run or Wine to play.")
                            } else if host_builds && !app.game.files_readable() {
                                crate::i18n::tr("Choose your game files on Game Setup first.")
                            } else if !engine_built && host_builds {
                                crate::i18n::tr("Play builds the game from your copy first, then starts it.")
                            } else if native && !engine_built {
                                crate::i18n::tr("The native Linux engine is not ready. Restore it or set its folder on Game Setup.")
                            } else if engine_built && building {
                                crate::i18n::tr("Wait for the current job to finish before Play.")
                            } else if host_builds {
                                crate::i18n::tr("Choose your game files on Game Setup first.")
                            } else {
                                crate::i18n::tr("Point the launcher at a built Windows engine first.")
                            })
                            .clicked()
                        {
                            app.play();
                        }
                        if host_builds {
                            let label = if engine_built { "Rebuild" } else { "Build the game" };
                            let can_build = app.game.files_readable() && !building;
                            if widgets::button(ui, &p, label, can_build)
                                .on_hover_text(crate::i18n::tr("Compiles the game from your dump and translates its shaders. The first build takes a while; later ones only redo what changed."))
                                .on_disabled_hover_text(if building {
                                    crate::i18n::tr("Wait for the current job to finish")
                                } else {
                                    crate::i18n::tr("Choose your game files on Game Setup first.")
                                })
                                .clicked()
                            {
                                app.start_build();
                            }
                        } else {
                            let tip = if native {
                                "The launcher uses the native Linux engine; no compatibility runner is needed. Engine setup shows its folder."
                            } else {
                                "Choose the engine folder built on a Windows PC; this Linux launcher runs it through Proton."
                            };
                            if widgets::button(ui, &p, if engine_built { "Engine folder" } else { "Set up the engine" }, !building)
                                .on_hover_text(crate::i18n::tr(tip))
                                .clicked()
                            {
                                app.open(Page::Setup);
                            }
                        }
                    });
                    engine_migration_banner(app, ui, &p);
                    ui.add_space(4.0);
                    let missing = if host_builds { crate::engine::missing_tools() } else { Vec::new() };
                    let damage = if cfg!(windows) { crate::portable::damage() } else { Vec::new() };
                    let (text, color) = if building {
                        ("Building the game from your dump; progress is in the status bar and on Diagnostics.".to_string(), p.body)
                    } else if fetch.running {
                        (
                            crate::i18n::tr_args(
                                "Preparing build tools automatically: {line}",
                                &[("line", crate::i18n::tr(&fetch.line))],
                            ),
                            p.warn,
                        )
                    } else if !missing.is_empty() && fetch.error.is_some() {
                        (format!("The automatic build-tool download did not finish: {}. Open Requirements to retry.", fetch.error.as_deref().unwrap_or("")), p.warn)
                    } else if !damage.is_empty() {
                        ("Some files of the carried build toolchain are missing; Repair restores them.".to_string(), p.warn)
                    } else if ready {
                        if app.config.mod_safe_mode {
                            ("Ready to play in mod safe mode: the next Play loads no code mods; RomFS mods stay active.".to_string(), p.warn)
                        } else {
                            ("Ready to play. Saves are kept in EmblemWeave's save folder; RomFS mods go in the run folder's mods folder.".to_string(), p.ok)
                        }
                    } else if engine_built && !native {
                        ("The Windows engine is ready, but no Proton, umu-run or Wine was found. Install one to play.".to_string(), p.warn)
                    } else if !host_builds {
                        let runtime = crate::platform::compat_runner_available();
                        if native {
                            ("The native Linux engine is not ready. Replace its fefw file from the release archive, or set the engine folder on Game Setup.".to_string(), p.warn)
                        } else if runtime {
                            ("No Windows engine yet. Point the launcher at a built engine folder from Engine setup.".to_string(), p.warn)
                        } else {
                            ("No Windows engine yet. Install Proton or umu-run, then point the launcher at a built engine folder.".to_string(), p.warn)
                        }
                    } else if !missing.is_empty() {
                        (
                            format!(
                                "Build tools need attention: {}. Open Requirements for details.",
                                missing.join(", ")
                            ),
                            p.warn,
                        )
                    } else if app.last_pipeline.is_some() {
                        // The recompilation card goes green when the code pipeline finishes; that is stage 3 of 8 of the game
                        // build, not the executable. Say so instead of "Not built yet", which reads as if the work was lost.
                        (format!("The game code is recompiled; press Play to finish building {} and start it.", crate::engine::build_exe_name()), p.warn)
                    } else {
                        ("Not built yet: press Play. The first time, it builds the game from your dump on this PC; later launches only redo what changed.".to_string(), p.warn)
                    };
                    ui.label(RichText::new(text).size(12.5).color(color));
                    // An antivirus quarantine removes individual files but leaves the carried-toolchain stamps, so without
                    // this report the first sign was a build that failed at its first link or .rc compile (issue #116).
                    if !building && !damage.is_empty() {
                        ui.add_space(6.0);
                        let list = damage.iter().map(|d| d.summary()).collect::<Vec<_>>().join("; ");
                        let paths = damage
                            .iter()
                            .flat_map(|d| d.paths().map(|p| p.display().to_string()))
                            .collect::<Vec<_>>()
                            .join("\n");
                        ui.label(
                            RichText::new(crate::i18n::tr_args(
                                "Missing or damaged: {list}. A quarantine can leave the install record behind; Repair fetches only the damaged pieces.",
                                &[("list", list)],
                            ))
                            .size(12.5)
                            .color(p.warn),
                        );
                        let repairing = app.running(JobKind::Toolchain).is_some();
                        let label = if repairing { "Repairing the build tools…" } else { "Repair build tools" };
                        if widgets::button(ui, &p, label, !repairing && !app.busy())
                            .on_hover_text(format!(
                                "{paths}\n\nDownloads only these pieces again and checks each archive against its pinned SHA-256. Rebuild afterwards."
                            ))
                            .clicked()
                        {
                            app.start(JobKind::Toolchain);
                        }
                    }
                    // A game folder built by an older release still plays with the engine it was built with. Say so, and
                    // offer the comparison rather than implying Play is blocked: an in-place update deliberately carries
                    // the build forward (issue #56), while an older folder can be rebuilt for newer engine code (#24).
                    if ready && !building {
                        if let Some(freshness) = app.stale_build_cache.clone() {
                            if freshness.differs() {
                                let now = env!("CARGO_PKG_VERSION");
                                let built = freshness.built.as_deref().unwrap_or("an earlier release");
                                let text = if freshness.carried() {
                                    format!("This build was kept across the update to {now}; it plays as-is. Rebuild only if you want the newer engine code.")
                                } else {
                                    format!("This game folder was built by {built}; it plays as-is. Rebuild only if you want the newer engine code.")
                                };
                                ui.label(RichText::new(text).size(12.5).color(p.body));
                                if widgets::button(ui, &p, "Compare changes", true)
                                    .on_hover_text(crate::i18n::tr("See what the releases since this build changed, and what a rebuild would compile in"))
                                    .clicked()
                                {
                                    app.overview_popup = Some(Popup::BuildChanges);
                                    app.overview_popup_fresh = true;
                                }
                            }
                        }
                        // Code mods installed or updated since the last build bring hook sites the game lacks (their code would not run),
                        // or a .sites file has a problem that will stop the build.
                        if let Some(note) = crate::sites::installed_note() {
                            ui.label(RichText::new(note).size(12.5).color(p.warn));
                        }
                    }
                    // One click for the tool everyone trips on: winget does the
                    // download and the permission prompt, the launcher only
                    // starts it. Restarting is needed because a new PATH is
                    // only read by a new process.
                    if !building && !missing.is_empty() && crate::platform::install_supported() {
                        ui.add_space(6.0);
                        let winget = crate::engine::have_winget();
                        let label = if missing.len() == 1 { "Install the missing build tool" } else { "Install the missing build tools" };
                        if widgets::button(ui, &p, label, winget)
                            .on_hover_text(if winget {
                                format!(
                                    "Runs winget in a new window for: {}. Visual Studio is a few GB, the others are small. Accept the Windows permission prompt, then press Check again on Requirements; a restart is only needed if a tool still is not found.",
                                    missing.join(", ")
                                )
                            } else {
                                "winget is not available on this PC. Install App Installer from the Microsoft Store, or install the tools by hand from docs/TROUBLESHOOTING.md.".to_string()
                            })
                            .clicked()
                        {
                            let n = missing.len();
                            match crate::engine::start_install() {
                                Ok(_) => app.notify(
                                    format!("Installing {n} build tool(s) in a new window. Accept the permission prompt, then restart EmblemWeave and press Build the game."),
                                    Tone::Ok,
                                ),
                                Err(e) => app.notify(e, Tone::Bad),
                            }
                        }
                    }
                    ui.add_space(theme::SPACE_S);
                    quick_actions(app, ui, &p);
                });
            });
        });
    ui.add_space(theme::SPACE_M);

    // Three status cards.
    ui.columns(3, |cols| {
        let worst = app.game.worst();
        let (data_text, data_tone) = match worst {
            Severity::Ok | Severity::Info => ("Ready", Tone::Ok),
            Severity::Warn => ("Needs attention", Tone::Warn),
            Severity::Error => ("Incomplete", Tone::Bad),
        };
        // The reason first and the version line under it: "Needs attention"
        // has to say what needs it, and the version still belongs on the card.
        let (data_detail, data_note) = match app.game.attention_line() {
            Some(reason) => (reason, Some(summary_of_data(app))),
            None => (summary_of_data(app), None),
        };
        let unfinished = matches!(worst, Severity::Error);
        let decoding = app.running(JobKind::Decode).is_some();
        let decode_label = if app.game.decoded.is_some() || decoding {
            "Decode again"
        } else {
            "Decode main module"
        };
        let show_decode = app.game.decode_needed() || (unfinished && app.game.has_main_module());
        let decode_hint = crate::i18n::tr_args(
            "Runs the built-in ZBIC bridge with the launcher's Python environment. Output goes to {path}; your dump is only read. Existing decoded files are replaced only after you confirm.",
            &[("path", crate::jobs::decoded_output_display())],
        );
        let decode_action = show_decode.then_some((
            decode_label,
            app.game.has_main_module() && !decoding,
            decode_hint,
        ));
        if card(
            &mut cols[0],
            &p,
            "Game data",
            data_text,
            data_tone,
            &data_detail,
            data_note.as_deref(),
            decode_action,
        ) {
            app.request_decode();
        }

        let (rtext, rtone, rdetail) = match &app.last_pipeline {
            Some(s) => match (&s.report, s.verified) {
                (Some(r), Some((ok, n))) => (
                    "Recompiled".to_string(),
                    if ok == n { Tone::Ok } else { Tone::Warn },
                    format!(
                        "{} functions, {:.2}% decode, {ok}/{n} verified",
                        r.lifted_functions,
                        r.decode_coverage * 100.0
                    ),
                ),
                (Some(r), None) => (
                    "Lifted".to_string(),
                    Tone::Accent,
                    format!(
                        "{} functions; native build not verified",
                        r.lifted_functions
                    ),
                ),
                _ => ("Run incomplete".to_string(), Tone::Warn, String::new()),
            },
            None => (
                "Not run this session".to_string(),
                Tone::Neutral,
                "Run the pipeline on the Recompilation page".to_string(),
            ),
        };
        card(
            &mut cols[1],
            &p,
            "Recompilation",
            &rtext,
            rtone,
            &rdetail,
            None,
            None,
        );

        let (btext, btone, bdetail) = match &app.last_boot {
            Some((r, ms)) => (
                format!("Reached {}", r.phase),
                Tone::Accent,
                format!(
                    "{} instructions, {} threads, {:.1}s. {}",
                    crate::fmt_count(r.steps),
                    r.threads,
                    *ms as f32 / 1000.0,
                    widgets::demangle_line(&r.stop.describe())
                ),
            ),
            None => (
                "No run yet".to_string(),
                Tone::Neutral,
                "Run the boot test to execute the game's code".to_string(),
            ),
        };
        card(&mut cols[2], &p, "Runtime", &btext, btone, &bdetail, None, None);
    });
    ui.add_space(theme::SPACE_M);

    // Next steps, while setup is incomplete.
    let build_step = if host_builds {
        (
            engine_built,
            "Build the game",
            format!(
                "Compile the engine and write {} from your dump",
                crate::engine::build_exe_name()
            ),
            Page::Overview,
        )
    } else if native {
        (
            engine_built,
            "Restore the native engine",
            "Replace fefw from the release archive or set the engine folder".to_string(),
            Page::Setup,
        )
    } else {
        (
            engine_built,
            "Get the Windows engine",
            "Point the launcher at an engine built on a Windows PC".to_string(),
            Page::Setup,
        )
    };
    let steps = [
        (
            app.game.files_readable(),
            "Choose your game folder",
            "Game Setup finds ExeFS, RomFS and control.nacp".to_string(),
            Page::Setup,
        ),
        (
            app.game.bootable_inputs(),
            "Decode the main module",
            "One-time decode of the ZBIC-compressed executable".to_string(),
            Page::Setup,
        ),
        (
            app.last_pipeline.is_some(),
            "Run the recompilation pipeline",
            "Lift, emit, compile and verify the game's code".to_string(),
            Page::Recompile,
        ),
        // The pipeline only produces the game's code. The executable Play runs comes from the game build, so a green
        // pipeline card must not read as the last step while Play is still disabled (issue #120).
        build_step,
        (
            app.last_boot.is_some(),
            "Run the boot test",
            "Execute the game through startup and see where it stops".to_string(),
            Page::Overview,
        ),
    ];
    if steps.iter().any(|s| !s.0) {
        widgets::section(ui, &p, "Next steps", |ui| {
            for (i, (done, title, help, page)) in steps.iter().enumerate() {
                ui.horizontal(|ui| {
                    let mark = if *done {
                        RichText::new("✔").color(p.ok)
                    } else {
                        RichText::new(format!("{}", i + 1)).color(p.accent_hi)
                    };
                    ui.label(mark.font(theme::semibold(14.0)));
                    ui.label(
                        crate::i18n::text(*title)
                            .font(theme::semibold(14.0))
                            .color(if *done { p.body } else { p.ink }),
                    );
                    ui.label(crate::i18n::text(help.as_str()).size(12.5).color(p.muted));
                    if !*done && *page != Page::Overview {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .link(crate::i18n::tr("Open {}").replacen(
                                    "{}",
                                    &crate::i18n::tr(page.label()),
                                    1,
                                ))
                                .clicked()
                            {
                                app.open(*page);
                            }
                        });
                    }
                });
            }
        });
    }

    ui.columns(2, |cols| {
        widgets::section(&mut cols[0], &p, "Current configuration", |ui| {
            widgets::kv(ui, &p, "Language", &app.config.system.language);
            widgets::kv(ui, &p, "Profile", &app.config.system.user_name);
            widgets::kv(ui, &p, "Theme", app.config.theme.label());
            widgets::kv(
                ui,
                &p,
                "Instruction budget",
                &crate::fmt_count(app.config.runtime.max_steps),
            );
            widgets::kv(
                ui,
                &p,
                "Guest heap",
                &format!("{} MiB", app.config.runtime.heap_mib),
            );
        });
        widgets::section(&mut cols[1], &p, "Recent activity", |ui| {
            if app.activity.is_empty() {
                ui.label(crate::i18n::text("Nothing yet").color(p.muted));
            }
            for a in app.activity.iter().rev().take(7) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&a.at).font(theme::mono(11.5)).color(p.muted));
                    ui.add(
                        egui::Label::new(RichText::new(&a.text).size(13.0).color(a.tone.color(&p)))
                            .wrap(),
                    );
                });
            }
        });
    });
}

fn summary_of_data(app: &App) -> String {
    let g = &app.game;
    match (&g.exefs, &g.title) {
        (None, _) => crate::i18n::tr("Choose the folder with your extracted game"),
        (Some(_), Some((_, v))) => crate::i18n::tr_args(
            "Version {v}, {n} RomFS entries",
            &[("v", v.clone()), ("n", g.romfs_entries.to_string())],
        ),
        (Some(_), None) => {
            crate::i18n::tr_args("{n} RomFS entries", &[("n", g.romfs_entries.to_string())])
        }
    }
}

/// The three cards share one body height: they sit side by side, and a card with
/// more to say must not make the row ragged. The tallest case is a three-line
/// reason with the version line under it, so that is what every card reserves.
const CARD_BODY: f32 = 104.0;

fn card(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    title: &str,
    value: &str,
    tone: Tone,
    detail: &str,
    note: Option<&str>,
    action: Option<(&str, bool, String)>,
) -> bool {
    let mut clicked = false;
    widgets::section(ui, p, title, |ui| {
        ui.set_min_height(CARD_BODY);
        ui.label(
            crate::i18n::text(value)
                .font(theme::display(20.0))
                .color(tone.color(p)),
        );
        ui.add_space(2.0);
        ui.label(crate::i18n::text(detail).size(12.5).color(p.body));
        if let Some(note) = note {
            ui.add_space(2.0);
            ui.label(crate::i18n::text(note).size(12.5).color(p.muted));
        }
        if let Some((label, enabled, hover)) = action {
            ui.add_space(theme::SPACE_XS);
            if widgets::button(ui, p, label, enabled)
                .on_hover_text(hover)
                .clicked()
            {
                clicked = true;
            }
        }
    });
    clicked
}

/// The Overview's save/mod/cheat summary is display-only, but reading it walks
/// the save folder, every mod tree and the cheats file. Doing that on every
/// hover frame was measurable, so keep the values for one second: long enough
/// to stay current on the page, short enough that a change made elsewhere
/// appears as soon as the player returns.
const QUICK_TTL: Duration = Duration::from_secs(1);

struct QuickState {
    profiles: Vec<crate::saves::Profile>,
    mods_label: String,
    cheats_label: String,
    running: bool,
}

thread_local! {
    static QUICK: RefCell<Option<(Instant, Rc<QuickState>)>> = const { RefCell::new(None) };
}

fn quick_state() -> Rc<QuickState> {
    QUICK.with(|cell| {
        let mut cache = cell.borrow_mut();
        let stale = cache
            .as_ref()
            .map_or(true, |(at, _)| at.elapsed() >= QUICK_TTL);
        if stale {
            let save_dir = crate::config::Config::save_dir();
            let profiles = save_dir
                .as_deref()
                .map(crate::saves::profiles)
                .unwrap_or_default();
            let mods_on = crate::mods::dir()
                .map(|d| crate::mods::list(&d).iter().filter(|m| m.enabled).count())
                .unwrap_or(0);
            let cheats_on: usize = crate::cheats::dir()
                .map(|d| {
                    crate::cheats::load_enabled(&d)
                        .values()
                        .map(|v| v.len())
                        .sum()
                })
                .unwrap_or(0);
            *cache = Some((
                Instant::now(),
                Rc::new(QuickState {
                    profiles,
                    mods_label: crate::i18n::tr_args(
                        "Mods ({n} on)",
                        &[("n", mods_on.to_string())],
                    ),
                    cheats_label: crate::i18n::tr_args(
                        "Cheats ({n} on)",
                        &[("n", cheats_on.to_string())],
                    ),
                    running: crate::platform::game_running(),
                }),
            ));
        }
        cache
            .as_ref()
            .expect("the quick-action cache was just refreshed")
            .1
            .clone()
    })
}

/// One-click access to what the player changes most between sessions: which
/// save to play, the save editor, mods and cheats.
fn quick_actions(app: &mut App, ui: &mut egui::Ui, p: &crate::theme::Palette) {
    let quick = quick_state();
    let profiles = &quick.profiles;
    let mut load: Option<crate::saves::Profile> = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(crate::i18n::text("Save").color(p.muted));
        egui::ComboBox::from_id_salt("quick-profile")
            .selected_text(if profiles.is_empty() {
                crate::i18n::tr("current save")
            } else {
                crate::i18n::tr("load a profile…")
            })
            .width(150.0)
            .show_ui(ui, |ui| {
                if profiles.is_empty() {
                    ui.label(crate::i18n::text(
                        "No profiles yet: keep one on the Saves page.",
                    ));
                }
                for pr in profiles {
                    if ui
                        .add_enabled(!quick.running, egui::Button::new(&pr.name))
                        .on_disabled_hover_text(crate::i18n::tr("Close the game first"))
                        .clicked()
                    {
                        load = Some(pr.clone());
                    }
                }
            });
        if widgets::button(ui, p, "Saves", true)
            .on_hover_text(crate::i18n::tr(
                "Open the Saves page: profiles, the slots in this save and the editor",
            ))
            .clicked()
        {
            app.open(crate::pages::Page::Saves);
        }
        if widgets::button(ui, p, &quick.mods_label, true)
            .on_hover_text(crate::i18n::tr("Open the Mods page"))
            .clicked()
        {
            app.open(crate::pages::Page::Mods);
        }
        if widgets::button(ui, p, &quick.cheats_label, true)
            .on_hover_text(crate::i18n::tr("Open the Cheats page"))
            .clicked()
        {
            app.open(crate::pages::Page::Cheats);
        }
    });
    if let Some(pr) = load {
        let Some(dir) = crate::config::Config::save_dir() else {
            return;
        };
        let title = app
            .game
            .title_id
            .or_else(|| {
                app.game
                    .nacp
                    .as_deref()
                    .and_then(crate::saves::nacp_save_owner)
            })
            .unwrap_or(crate::saves::FALLBACK_TITLE_ID);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .to_string();
        match crate::saves::load_profile(&dir, &pr, title, &stamp) {
            Ok(_) => {
                app.saves_ui.editor = None;
                app.notify(
                    format!(
                        "Loaded save profile {}; the previous save is in the backups folder",
                        pr.name
                    ),
                    Tone::Ok,
                );
            }
            Err(e) => app.notify(format!("Could not load the profile: {e}"), Tone::Bad),
        }
    }
    #[cfg(target_os = "linux")]
    {
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::i18n::text("Steam").color(p.muted));
            // Either engine can be a non-Steam game: a native Linux archive ships
            // `release/weavecore`, and Steam starts that file directly. Asking only for
            // `weavecore.exe` grayed the button out on every native install.
            let exe = crate::engine::root().map(|r| crate::engine::game_exe(&r));
            let can_add = exe.as_ref().is_some_and(|e| e.is_file());
            let native = exe.as_deref().is_some_and(crate::linux::is_native_exe);
            let tip = if native {
                "Adds the native Linux engine as a non-Steam game to every signed-in Steam account. Steam starts it directly, so it also appears in Game Mode. Steam is restarted while the shortcut file is written."
            } else {
                "Adds weavecore.exe as a non-Steam game to every signed-in Steam account. Steam runs it with Proton, so it also appears in Game Mode. Steam is restarted while the shortcut file is written."
            };
            if widgets::button(ui, p, "Add to Steam", can_add)
                .on_hover_text(crate::i18n::tr(tip))
                .on_disabled_hover_text(crate::i18n::tr("A built game is needed first."))
                .clicked()
            {
                let Some(exe) = exe else {
                    app.notify("the engine folder was not found", Tone::Bad);
                    return;
                };
                let Some(start) = crate::engine::run_dir() else {
                    app.notify(crate::platform::NO_DATA_DIR, Tone::Bad);
                    return;
                };
                match crate::linux::add_to_steam(&exe, &start) {
                    Ok(message) => app.notify(message, Tone::Ok),
                    Err(e) => app.notify(e, Tone::Bad),
                }
            }
            ui.label(
                crate::i18n::text("Steam → Library → Non-Steam Games. Game Mode uses the same shortcut.")
                    .size(12.5)
                    .color(p.muted),
            );
        });
    }
}

/// The controller-first home for the handheld layout. It is a compact,
/// large-target arrangement of the same live state and actions as the desktop
/// Overview, not a second launcher: Play, setup, status, the frequent pages
/// and recent notifications all read from the same fields and jobs.
fn show_handheld(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    let host_builds = crate::platform::build_supported();
    let native = crate::engine::native_engine();
    let engine_built = crate::engine::ready();
    let ready = crate::engine::can_play_built(engine_built);
    let device = app.device.clone();
    ui.add_space(theme::SPACE_M);

    // Hero with identity, current state and the large Play action.
    egui::Frame::new()
        .fill(p.panel)
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_M + 4))
        .inner_margin(egui::Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let (mark, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                logo::icon(ui.painter(), mark, Color32::WHITE);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("EmblemWeave")
                            .font(theme::display_bold(22.0))
                            .color(p.ink),
                    );
                    let (name, version) = app
                        .game
                        .title
                        .clone()
                        .unwrap_or_else(|| (TITLE_NAME.to_string(), String::new()));
                    ui.label(
                        RichText::new(if version.is_empty() {
                            name
                        } else {
                            format!("{name} · v{version}")
                        })
                        .font(theme::semibold(12.5))
                        .color(p.body),
                    );
                });
                ui.add_space(6.0);
                // The hero chip names the machine in one short phrase; a long
                // SMBIOS product name stays on the Handheld page.
                let hero_device = if device.is_steam_deck || device.is_handheld {
                    device.device_name.clone()
                } else {
                    device.mobility_label()
                };
                widgets::pill(ui, &p, &hero_device, Tone::Neutral);
                widgets::pill(
                    ui,
                    &p,
                    device.session.label(),
                    if device.gaming_mode {
                        Tone::Accent
                    } else {
                        Tone::Neutral
                    },
                );
                if device.steam_launch {
                    widgets::pill(ui, &p, "From Steam", Tone::Accent);
                }
                widgets::pill(ui, &p, "Engine: WeaveCore", Tone::Neutral);
                if app.config.mod_safe_mode {
                    widgets::pill(ui, &p, "Mod safe mode", Tone::Warn);
                }
            });
            ui.add_space(10.0);
            let building = app.running(JobKind::Engine).is_some();
            let migration_blocked = app.engine_migration_blocked();
            let can_autobuild = host_builds
                && app.game.files_readable()
                && app.running(JobKind::Detect).is_none();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                if widgets::large_button(
                    ui,
                    &p,
                    "▶  Play",
                    (ready || can_autobuild) && !building && !migration_blocked,
                    true,
                )
                .on_disabled_hover_text(if migration_blocked {
                    crate::i18n::tr("Finish the engine update before Play.")
                } else if engine_built && !native {
                    crate::i18n::tr("Install Proton, umu-run or Wine to play.")
                } else if host_builds && !app.game.files_readable() {
                    crate::i18n::tr("Choose your game files on Game Setup first.")
                } else if !engine_built && host_builds {
                    crate::i18n::tr("Play builds the game from your copy first, then starts it.")
                } else if native && !engine_built {
                    crate::i18n::tr("The native Linux engine is not ready. Restore it or set its folder on Game Setup.")
                } else if engine_built && building {
                    crate::i18n::tr("Wait for the current job to finish before Play.")
                } else if host_builds {
                    crate::i18n::tr("Choose your game files on Game Setup first.")
                } else {
                    crate::i18n::tr("Point the launcher at a built Windows engine first.")
                })
                .clicked()
                {
                    app.play();
                }
                if host_builds {
                    let label = if engine_built {
                        "Rebuild"
                    } else {
                        "Build the game"
                    };
                    let can_build = app.game.files_readable() && !building;
                    if widgets::large_button(ui, &p, label, can_build, false)
                        .on_hover_text(crate::i18n::tr(
                            "Compiles the game from your dump and translates its shaders. The first build takes a while; later ones only redo what changed.",
                        ))
                        .clicked()
                    {
                        app.start_build();
                    }
                } else {
                    let tip = if native {
                        "The launcher uses the native Linux engine; no compatibility runner is needed. Engine setup shows its folder."
                    } else {
                        "Choose the engine folder built on a Windows PC; this Linux launcher runs it through Proton."
                    };
                    if widgets::large_button(
                        ui,
                        &p,
                        if engine_built { "Engine folder" } else { "Set up engine" },
                        !building,
                        false,
                    )
                    .on_hover_text(crate::i18n::tr(tip))
                    .clicked()
                    {
                        app.open(Page::Setup);
                    }
                }
                if widgets::large_button(ui, &p, "Device & profiles", false, false).clicked() {
                    app.open(Page::Handheld);
                }
            });
            engine_migration_banner(app, ui, &p);
            ui.add_space(6.0);
            let (status, tone) = readiness_built(app, engine_built);
            let detail = if building {
                "Building the game from your dump. Progress and Cancel stay in the status bar.".to_string()
            } else if ready {
                "The built engine is ready. Play starts it now; closing the game returns to this launcher.".to_string()
            } else if engine_built && !native {
                "The Windows engine is ready, but no Proton, umu-run or Wine was found. Install one to play.".to_string()
            } else if !host_builds && native {
                "The native Linux engine is not ready. Restore fefw from the release archive, then try again.".to_string()
            } else if !host_builds {
                "Point the launcher at a built engine folder from Setup, then add it to Steam if you want a Game Mode shortcut.".to_string()
            } else if app.game.files_readable() {
                "Game data is readable. Press Play: the first build runs from your copy, and later launches only rebuild what changed.".to_string()
            } else {
                "Choose your own game dump on Game Setup: the cards below show what is still missing.".to_string()
            };
            widgets::status_line(ui, &p, tone, status, &detail);
        });

    ui.add_space(10.0);

    // Two explicit columns of compact status cards. Columns keep each frame
    // fixed to half of the content width; a wrapped horizontal row lets long
    // frames push the next card off-screen instead of wrapping it.
    ui.spacing_mut().item_spacing.x = 10.0;
    ui.columns(2, |cols| {
        handheld_card(&mut cols[0], &p, "Game status", |ui| {
            let data = if app.game.files_readable() {
                "Game data readable"
            } else if app.game.exefs.is_some() {
                "Game data incomplete"
            } else {
                "No game data yet"
            };
            let engine = if ready {
                "Engine ready"
            } else if engine_built {
                "Runtime missing"
            } else if host_builds {
                "Engine not built"
            } else if native {
                "Native engine not ready"
            } else {
                "Engine folder not set"
            };
            ui.label(
                crate::i18n::text(format!("{data} · {engine}"))
                    .font(theme::semibold(14.0))
                    .color(p.ink),
            );
            ui.label(
                crate::i18n::text(format!(
                    "{} · saves and mods are kept in the launcher's user data.",
                    if app.game.files_readable() {
                        "Setup is ready"
                    } else {
                        "Finish setup to enable Play"
                    }
                ))
                .size(12.0)
                .color(p.body),
            );
            ui.add_space(6.0);
            if widgets::button(ui, &p, "Open Game Setup", true).clicked() {
                app.open(Page::Setup);
            }
        });
        cols[0].add_space(10.0);
        handheld_card(&mut cols[0], &p, "Controller and session", |ui| {
            ui.label(
                crate::i18n::text(if app.controller_connected {
                    "Controller connected".to_string()
                } else if device.controller_available() {
                    device.controller_summary()
                } else {
                    "No controller connected".to_string()
                })
                .font(theme::semibold(14.0))
                .color(p.ink),
            );
            ui.label(
                crate::i18n::text(format!(
                    "{} · {} — D-pad/left stick moves focus, A confirms, B goes back, LB/RB change page, Menu opens this hub.",
                    device.session.label(),
                    device.desktop.label()
                ))
                .size(12.0)
                .color(p.body),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, &p, "Controls", true).clicked() {
                    app.open(Page::Controls);
                }
                if widgets::button(ui, &p, "Settings", true).clicked() {
                    app.open(Page::Appearance);
                }
            });
        });

        handheld_card(&mut cols[1], &p, "Handheld profile", |ui| {
            let applied = app.config.handheld.applied_profile.clone();
            ui.label(
                crate::i18n::text(if applied.is_empty() {
                    "No profile applied".to_string()
                } else {
                    applied.clone()
                })
                .font(theme::semibold(14.0))
                .color(p.ink),
            );
            ui.horizontal_wrapped(|ui| {
                if app.config.handheld_profile_drifted() {
                    widgets::pill(ui, &p, "Edited after applying", Tone::Warn);
                }
                if app.extensions.is_enabled(crate::extensions::HANDHELD_PROFILES) {
                    widgets::pill(ui, &p, "Profiles available", Tone::Neutral);
                } else {
                    widgets::pill(ui, &p, "Profiles extension off", Tone::Warn);
                }
            });
            ui.label(
                crate::i18n::text(
                    "Profiles change Graphics and Performance only, keep a restore snapshot, and never force clocks, TDP or fans.",
                )
                .size(12.0)
                .color(p.body),
            );
            ui.add_space(6.0);
            if widgets::button(ui, &p, "Profiles & device", true).clicked() {
                app.open(Page::Handheld);
            }
        });
        cols[1].add_space(10.0);
        handheld_card(&mut cols[1], &p, "Recent activity", |ui| {
            let recent: Vec<(String, Tone)> = app
                .activity
                .iter()
                .rev()
                .take(3)
                .map(|a| (a.text.clone(), a.tone))
                .collect();
            if recent.is_empty() {
                ui.label(
                    crate::i18n::text("No recent activity yet.")
                        .size(12.0)
                        .color(p.muted),
                );
            } else {
                for (text, tone) in recent {
                    ui.label(
                        crate::i18n::text(format!("• {text}"))
                            .size(12.0)
                            .color(tone.color(&p)),
                    );
                }
            }
        });
    });

    ui.add_space(12.0);
    ui.label(
        crate::i18n::text("Quick pages")
            .font(theme::semibold(11.0))
            .color(p.accent_hi),
    );
    ui.add_space(5.0);
    let gap = 10.0;
    let tile_w = ((ui.available_width() - gap) * 0.5).max(220.0);
    let pages = [
        Page::Setup,
        Page::Mods,
        Page::Graphics,
        Page::Performance,
        Page::Controls,
        Page::Handheld,
    ];
    for row in pages.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for page in row {
                if widgets::page_tile(
                    ui,
                    &p,
                    tile_w,
                    *page,
                    crate::pages::handheld::page_subtitle(*page),
                )
                .clicked()
                {
                    app.open(*page);
                }
            }
        });
        ui.add_space(8.0);
    }
}

fn handheld_card(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    title: &str,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(p.bg_deep)
        .stroke(egui::Stroke::new(1.0_f32, p.line))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_M))
        .inner_margin(egui::Margin::symmetric(14, 11))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                crate::i18n::text(title)
                    .font(theme::semibold(11.0))
                    .color(p.accent_hi),
            );
            ui.add_space(4.0);
            add(ui);
        });
}

struct SetupStage {
    name: &'static str,
    ok: bool,
    counts: bool,
}

/// Draws any open overview popup (Quick Help, What's New, etc.).
pub fn popups(app: &mut App, ctx: &egui::Context) {
    // Capture runs skip popups so a page is saved without an overlay; `--popup`
    // asks for one popup on purpose so its layout can be captured too.
    if (app.screenshot.is_some() || app.tour.is_some()) && !app.capture_popup {
        return;
    }
    let Some(kind) = app.overview_popup else {
        return;
    };
    let focus_key = egui::Id::unique(("overview-popup-focus-pass", kind as u8));
    let pass = ctx.cumulative_pass_nr();
    let reopen = ctx
        .data(|d| d.get_temp::<u64>(focus_key))
        .is_none_or(|last| pass > last.saturating_add(1));
    ctx.data_mut(|d| d.insert_temp(focus_key, pass));
    let mut close_button_id = None;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.overview_popup = None;
        return;
    }
    let p = app.config.theme.palette();
    let freshness = app
        .stale_build_cache
        .clone()
        .or_else(crate::engine::build_freshness);
    let built = freshness.as_ref().and_then(|f| f.built.clone());
    let changes =
        (kind == Popup::BuildChanges).then(|| crate::build_notes::current(built.as_deref()));
    // Rebuild reads the same two inputs the Play card needs. A ready game with its data paths removed must not offer a
    // button that closes the popup only to warn that the build could not start. An automatic download in progress
    // does not block it: the build job waits for that download on its own thread.
    let can_rebuild = !app.busy()
        && crate::engine::ready()
        && app.game.exefs.is_some()
        && (app.game.nup.is_some() || app.game.romfs.is_some());
    let (title, subtitle) = match kind {
        Popup::WhatsNew => {
            let update = match &app.update.state {
                crate::UpdateState::Ready(release) => format!("{} is available", release.tag),
                crate::UpdateState::UpToDate(tag) => format!("Up to date ({tag})"),
                _ => format!("Launcher v{}", env!("CARGO_PKG_VERSION")),
            };
            ("What's new", update)
        }
        Popup::QuickHelp => ("Quick help", "Checks, logs and troubleshooting".to_string()),
        Popup::GameStatus => ("Game status", data_summary(app).0),
        Popup::BuildStatus => {
            let summary = if app.running(JobKind::Engine).is_some() {
                "Building now"
            } else if crate::engine::ready() {
                "Native build ready"
            } else {
                "Not built yet"
            };
            ("Build status", summary.to_string())
        }
        Popup::BuildChanges => {
            let to = env!("CARGO_PKG_VERSION");
            match built.as_deref() {
                Some(from) => ("Build changes", format!("{from} → {to}")),
                None => ("Build changes", format!("Up to {to}")),
            }
        }
        Popup::SetupGuide => {
            let stages = setup_stages(app);
            let total = stages.iter().filter(|s| s.counts).count();
            let done = if crate::engine::ready() {
                total
            } else {
                stages.iter().filter(|s| s.counts && s.ok).count()
            };
            ("Setup guide", format!("{done}/{total} ready"))
        }
    };
    let mut close = false;
    let area = egui::Area::new(egui::Id::new(("overview-popup", kind as u8)))
        .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-18.0, 54.0))
        .order(egui::Order::Foreground)
        // This is a notice, not a tool window: dragging it would move the comparison away from the edge it belongs to
        // and can leave it half off-screen. The other popups keep their existing behavior.
        .movable(kind != Popup::BuildChanges);
    area.show(ctx, |ui| {
        // Every popup gets the same inset as a page card and a fixed body
        // width. Without a set width the footer's right-aligned button asks
        // for the rest of the window and the popup stretches across the
        // screen; without the inset the title and the Close button sit on the
        // rounded border. BuildChanges keeps its 440 px total (404 + 2 x 18).
        let frame = egui::Frame::new()
            .fill(theme::alpha(p.surface, 238))
            .stroke(egui::Stroke::new(1.0_f32, p.line_strong))
            .corner_radius(egui::CornerRadius::same(14))
            .shadow(egui::epaint::Shadow {
                offset: [0, 10],
                blur: 28,
                spread: 0,
                color: Color32::from_black_alpha(150),
            })
            .inner_margin(egui::Margin::symmetric(18, 14));
        frame
            .show(ui, |ui| {
                ui.set_width(if kind == Popup::BuildChanges {
                    404.0
                } else {
                    340.0
                });
                ui.vertical(|ui| {
                    ui.add_space(theme::SPACE_S);
                    ui.label(
                        RichText::new(title)
                            .font(theme::semibold(15.0))
                            .color(p.ink),
                    );
                    ui.add_space(theme::SPACE_XS);
                    ui.add(egui::Label::new(RichText::new(subtitle).size(13.0).color(p.body)).wrap());
                    if let Some(changes) = &changes {
                        ui.add_space(theme::SPACE_XS);
                        let rule = ui.available_rect_before_wrap();
                        ui.painter().hline(rule.x_range(), rule.top(), egui::Stroke::new(1.0_f32, p.line));
                        ui.add_space(theme::SPACE_S);
                        // egui's default scrollbar is a 2 px dormant line that nearly disappears against this
                        // surface. A solid, accent-colored bar makes the scrollable body legible at a glance.
                        let style = ui.style_mut();
                        style.spacing.scroll.floating = false;
                        style.spacing.scroll.bar_width = 8.0;
                        style.spacing.scroll.bar_inner_margin = 6.0;
                        style.spacing.scroll.bar_outer_margin = 0.0;
                        style.spacing.scroll.foreground_color = true;
                        style.visuals.widgets.inactive.fg_stroke.color = p.accent;
                        style.visuals.widgets.hovered.fg_stroke.color = p.accent_hi;
                        style.visuals.widgets.active.fg_stroke.color = p.ink;
                        let mut body = egui::ScrollArea::vertical()
                            .id_salt("build-changes")
                            .auto_shrink([false, true])
                            // A clipped sentence at the fold without a bar reads as truncation. With the solid style
                            // above, "when needed" is enough to keep the affordance visible over the body.
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                            // Leave room for the footer: a body sized to 42% of the window ran under the buttons on a
                            // 900 px window. A third still shows several releases and always scrolls the rest.
                            .max_height(crate::widgets::list_height(ui, 0.34).max(220.0));
                        if app.overview_popup_fresh {
                            body = body.vertical_scroll_offset(0.0);
                        }
                        body.show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if changes.notes.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        crate::i18n::text(
                                            "The shipped release notes for this version were not found. A rebuild still compiles the engine sources that came with this launcher.",
                                        )
                                        .size(12.5)
                                        .color(p.muted),
                                    )
                                    .wrap(),
                                );
                            }
                            for note in &changes.notes {
                                ui.label(
                                    RichText::new(format!("EmblemWeave {}", note.version))
                                        .font(theme::semibold(13.0))
                                        .color(p.accent_hi),
                                );
                                if !note.summary.is_empty() {
                                    ui.add(
                                        egui::Label::new(RichText::new(&note.summary).size(12.0).color(p.muted))
                                            .wrap(),
                                    );
                                }
                                for point in &note.points {
                                    ui.horizontal_top(|ui| {
                                        ui.label(RichText::new("•").size(12.5).color(p.accent));
                                        ui.add(
                                            egui::Label::new(RichText::new(point).size(12.5).color(p.body))
                                                .wrap(),
                                        );
                                    });
                                }
                                ui.add_space(theme::SPACE_S);
                            }
                            if changes.older > 0 {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(crate::i18n::tr_args(
                                            "Plus {n} earlier release(s). A rebuild compiles all of them, not only the notes shown.",
                                            &[("n", changes.older.to_string())],
                                        ))
                                        .size(11.5)
                                        .color(p.muted),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                        app.overview_popup_fresh = false;
                    }
                    ui.add_space(theme::SPACE_S);
                    let rule = ui.available_rect_before_wrap();
                    ui.painter().hline(rule.x_range(), rule.top(), egui::Stroke::new(1.0_f32, p.line));
                    ui.add_space(theme::SPACE_XS);
                    ui.horizontal(|ui| {
                        let close_button = widgets::button(ui, &p, "Close", true);
                        if close_button.clicked() {
                            close = true;
                        }
                        close_button_id = Some(close_button.id);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if kind == Popup::BuildChanges {
                                let rebuild = widgets::primary_button(ui, &p, "Rebuild now", can_rebuild)
                                    .on_disabled_hover_text(if app.busy() {
                                        "Wait for the current job to finish"
                                    } else {
                                        "Choose the game data on Game Setup before rebuilding"
                                    });
                                if rebuild.clicked() {
                                    app.start(JobKind::Engine);
                                    close = true;
                                }
                            } else if widgets::button(ui, &p, "Open page", true).clicked() {
                                match kind {
                                    Popup::WhatsNew => app.open(Page::About),
                                    Popup::QuickHelp => app.open(Page::Troubleshoot),
                                    Popup::GameStatus => app.open(Page::Overview),
                                    Popup::BuildStatus => app.open(Page::Recompile),
                                    Popup::BuildChanges => {}
                                    Popup::SetupGuide => app.open(Page::Setup),
                                }
                                close = true;
                            }
                        });
                    });
                });
            });
        });
    if reopen {
        if let Some(id) = close_button_id {
            widgets::remember_overlay_focus(ctx);
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
    if close {
        app.overview_popup = None;
    }
}

fn setup_stages(app: &App) -> Vec<SetupStage> {
    let mut stages = Vec::new();
    let exefs = app.game.exefs.is_some();
    let romfs = app.game.romfs.is_some();
    let title = app.game.title.is_some();
    let control = app.game.nacp.is_some();
    let tools = crate::engine::missing_tools().is_empty();
    let built = crate::engine::ready();
    stages.push(SetupStage {
        name: "ExeFS",
        ok: exefs,
        counts: true,
    });
    stages.push(SetupStage {
        name: "RomFS",
        ok: romfs,
        counts: true,
    });
    stages.push(SetupStage {
        name: "Title",
        ok: title,
        counts: true,
    });
    stages.push(SetupStage {
        name: "control.nacp",
        ok: control,
        counts: true,
    });
    // A native Linux engine needs no compatibility runner. Build tools belong
    // in the guide when this host can build the engine; Proton / Wine belongs
    // there when this host would run the Windows engine instead.
    let native = crate::engine::native_engine();
    if crate::platform::build_supported() {
        stages.push(SetupStage {
            name: "Build tools",
            ok: tools,
            counts: true,
        });
    }
    if !cfg!(windows) && !native {
        stages.push(SetupStage {
            name: "Proton / Wine",
            ok: crate::platform::compat_runner_available(),
            counts: true,
        });
    }
    stages.push(SetupStage {
        name: "Game built",
        ok: built,
        counts: true,
    });
    stages
}

fn data_summary(app: &App) -> (String, Tone) {
    let worst = app.game.worst();
    match worst {
        Severity::Ok | Severity::Info => ("Ready".to_string(), Tone::Ok),
        Severity::Warn => ("Needs attention".to_string(), Tone::Warn),
        Severity::Error => ("Incomplete".to_string(), Tone::Bad),
    }
}
