//! Game Setup: locate, validate and prepare the user's own game data, and the
//! system values the runtime reports to the game.

use crate::config::LANGUAGES;
use crate::gamedata::Severity;
use crate::jobs::JobKind;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{self};

/// What a path row's Browse button picks.
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Folder,
    Nacp,
    /// The game data: an `.nx` archive, a `.nup` dump, an `.nsp` package, a
    /// plaintext `.xci` game card, or a folder.
    Dump,
}

fn path_row(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    label: &str,
    value: &mut String,
    hint: &str,
    pick: Pick,
) -> bool {
    let mut changed = false;
    ui.label(
        crate::i18n::text(label)
            .font(theme::semibold(13.5))
            .color(p.ink),
    );
    ui.horizontal(|ui| {
        let w = ui.available_width() - if pick == Pick::Dump { 236.0 } else { 110.0 };
        changed |= ui
            .add(
                egui::TextEdit::singleline(value)
                    .desired_width(w)
                    .hint_text(hint)
                    .font(theme::mono(12.5)),
            )
            .lost_focus();
        let mut picked = None;
        if pick == Pick::Dump && widgets::button(ui, p, "Choose package…", true).clicked() {
            picked = crate::pickers::FileDialog::new()
                .add_filter(
                    "Game package (.nx, .nup, .nsp, .xci)",
                    &["nx", "nup", "nsp", "xci"],
                )
                .pick_file();
        }
        let browse = if pick == Pick::Dump {
            "Folder…"
        } else {
            "Browse…"
        };
        if widgets::button(ui, p, browse, true).clicked() {
            picked = match pick {
                Pick::Nacp => crate::pickers::FileDialog::new()
                    .add_filter("control.nacp", &["nacp"])
                    .pick_file(),
                _ => crate::pickers::FileDialog::new().pick_folder(),
            };
        }
        if let Some(path) = picked {
            *value = path.to_string_lossy().into_owned();
            changed = true;
        }
    });
    ui.add_space(theme::SPACE_XS);
    changed
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    widgets::page_header(
        ui,
        &p,
        "Game Setup",
        "Point EmblemWeave at your own copy of the game. Nothing here modifies your files.",
    );

    let mut rescan = false;
    game_data(app, ui, &p, &mut rescan);

    game_folder(app, ui, &p);

    ui.columns(2, |cols| {
        profile(app, &mut cols[0], &p);
        region(app, &mut cols[1], &p);
    });

    dlc_section(app, ui, &p);

    advanced(app, ui, &p);

    if rescan {
        app.start(JobKind::Detect);
    }
}

/// Where the game data is, and the one button that reads it again.
fn game_data(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette, rescan: &mut bool) {
    widgets::section(ui, p, "Game data", |ui| {
        *rescan |= path_row(
            ui,
            p,
            "Game data",
            &mut app.config.paths.game_root,
            r"your .nx archive, .nup dump, .nsp package, .xci game card, or a folder with exefs and romfs",
            Pick::Dump,
        );
        ui.horizontal(|ui| {
            if widgets::button(
                ui,
                p,
                "Detect again",
                app.running(JobKind::Detect).is_none(),
            )
            .clicked()
            {
                *rescan = true;
            }
            if app.running(JobKind::Detect).is_some()
                && widgets::button(ui, p, "Cancel", true).clicked()
            {
                app.confirm = Some(crate::Confirm::CancelJob(JobKind::Detect));
            }
            if let Some(job) = app.running(JobKind::Detect) {
                let (copied, total) = job.snapshot(|pr| (pr.copied, pr.total));
                if total == 0 {
                    ui.spinner();
                } else {
                    ui.label(
                        crate::i18n::text(format!(
                            "{} of {}",
                            crate::fmt_size(copied),
                            crate::fmt_size(total)
                        ))
                        .size(12.5)
                        .color(p.body),
                    );
                }
            }
        });
        // A package is unpacked before anything else can be checked: show how
        // far that has got and how much of it is left.
        if let Some(job) = app.running(JobKind::Detect) {
            let (copied, total, message) =
                job.snapshot(|pr| (pr.copied, pr.total, pr.message.clone()));
            if total > 0 {
                ui.add_space(theme::SPACE_XS);
                widgets::progress_bar(ui, p, Some(copied as f32 / total.max(1) as f32));
                ui.label(crate::i18n::text(message).size(12.5).color(p.body));
                ui.add_space(theme::SPACE_XS);
            }
        }
        egui::CollapsingHeader::new(crate::i18n::text("Individual locations").color(p.body)).show(
            ui,
            |ui| {
                ui.label(
                    crate::i18n::text("Leave empty to detect from the game folder.")
                        .size(12.5)
                        .color(p.muted),
                );
                *rescan |= path_row(
                    ui,
                    p,
                    "ExeFS",
                    &mut app.config.paths.exefs,
                    "folder containing main, sdk, main.npdm",
                    Pick::Folder,
                );
                *rescan |= path_row(
                    ui,
                    p,
                    "RomFS",
                    &mut app.config.paths.romfs,
                    "folder containing Fs.bin.zst and the asset folders",
                    Pick::Folder,
                );
                *rescan |= path_row(
                    ui,
                    p,
                    "Add-on content",
                    &mut app.config.paths.dlc,
                    "folder with <title id>/<n>/romfs packs (optional)",
                    Pick::Folder,
                );
                *rescan |= path_row(
                    ui,
                    p,
                    "control.nacp",
                    &mut app.config.paths.nacp,
                    "the title metadata file",
                    Pick::Nacp,
                );
                *rescan |= path_row(
                    ui,
                    p,
                    "Decoded module",
                    &mut app.config.paths.decoded,
                    "folder with text.bin, rodata.bin, data.bin",
                    Pick::Folder,
                );
            },
        );
    });
}

/// The game folder itself: what was found, whether it is usable, and the one
/// repair a packed package needs.
fn game_folder(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    widgets::section(ui, p, "Game folder", |ui| {
        if app.game.checks.is_empty() {
            ui.label(crate::i18n::text("No game folder chosen yet.").color(p.muted));
            return;
        }
        let mut shown = 0;
        for c in &app.game.checks {
            // A problem is worth its own line; passes are one each.
            if c.severity == Severity::Ok && shown >= 3 {
                continue;
            }
            let tone = match c.severity {
                Severity::Ok => Tone::Ok,
                Severity::Info => Tone::Accent,
                Severity::Warn => Tone::Warn,
                Severity::Error => Tone::Bad,
            };
            widgets::status_line(ui, p, tone, &c.label, &c.detail);
            shown += 1;
        }
        if let Some((name, version)) = &app.game.title {
            ui.add_space(theme::SPACE_XS);
            widgets::kv(ui, p, "Title", &format!("{name} — {version}"));
        }
        // One click for the failure that otherwise shows up two seconds into
        // play: a package that packs some of its files with zstd (issue #24).
        if app.game.romfs.is_some() {
            ui.add_space(theme::SPACE_S);
            let busy = app.running(JobKind::Repair).is_some();
            if widgets::button(ui, p, "Check my game folder", !busy)
                .on_hover_text(crate::i18n::tr("Writes the packed files into the engine's work folder. Nothing is compiled and the package is only read."))
                .clicked()
            {
                app.start(JobKind::Repair);
            }
        }
    });
}

fn profile(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    widgets::section(ui, p, "Profile", |ui| {
        widgets::setting_row(
            ui,
            p,
            "Profile name",
            "The local user. Its account identifier, and so the save data, derive from it.",
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.system.user_name)
                        .desired_width(200.0),
                );
            },
        );
    });
}

fn region(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    widgets::section(ui, p, "Region", |ui| {
        widgets::setting_row(
            ui,
            p,
            "Language",
            "Reported to the game through nn::oe; selects its text and voice language.",
            |ui| {
                let current = LANGUAGES
                    .iter()
                    .find(|(c, _)| *c == app.config.system.language)
                    .map(|(_, n)| *n)
                    .unwrap_or("Custom");
                egui::ComboBox::from_id_salt("language")
                    .selected_text(current)
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for (code, name) in LANGUAGES {
                            ui.selectable_value(
                                &mut app.config.system.language,
                                code.to_string(),
                                format!("{name}  ({code})"),
                            );
                        }
                    });
            },
        );
        widgets::kv(
            ui,
            p,
            "Title id",
            &app.game
                .title_id
                .map(|id| format!("{id:016X}"))
                .unwrap_or_else(|| "not read yet".into()),
        );
    });
}

/// The import target: the folder a detected pack lives in, else the one the
/// engine will look in.
fn dlc_root(app: &App) -> Option<std::path::PathBuf> {
    crate::dlc::root_for(&app.game, &app.config.paths)
}

fn dlc_section(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    let base = app.game.title_id.or_else(crate::gamedata::known_program_id);
    let root = dlc_root(app);
    app.dlc_ui.sync(root.as_deref(), base);

    // A finished background job is reported once. Inspection shows a preview
    // first; only an explicit confirmation starts the install job.
    if let Some(job) = app.dlc_ui.job.take_if(|j| j.finished()) {
        let mode = job.mode;
        match job.take() {
            Some(Ok(crate::dlc::JobOutcome::Classified(classification))) => {
                let source = app.dlc_ui.source.clone().unwrap_or_default();
                app.dlc_ui.preview = Some((source, classification));
            }
            Some(Ok(crate::dlc::JobOutcome::Installed(report))) => {
                app.notify(report.message(), Tone::Ok);
                app.dlc_ui.preview = None;
                app.dlc_ui.source = None;
                app.dlc_ui.dirty = true;
                app.start(JobKind::Detect);
            }
            Some(Err(e)) => {
                app.notify(format!("Add-on import failed: {e}"), Tone::Bad);
                if mode == crate::dlc::JobMode::Install {
                    app.dlc_ui.dirty = true;
                }
                app.dlc_ui.source = None;
            }
            Some(Ok(_)) | None => {}
        }
    }
    app.dlc_ui.sync(root.as_deref(), base);

    let mut start_inspect: Option<std::path::PathBuf> = None;
    let mut install_now = false;
    let mut dismiss = false;
    let mut open_mods = false;
    let mut toggle_pack: Option<(crate::dlc::Pack, bool)> = None;
    let mut refresh = false;
    widgets::section(ui, p, "Add-on content", |ui| {
        let Some(root) = root.clone() else {
            ui.label(
                crate::i18n::text("Choose the game data first; add-on packs are looked for in a dlc folder beside it.")
                    .size(13.0)
                    .color(p.body),
            );
            return;
        };
        let packs = app.dlc_ui.packs.clone();
        ui.horizontal_wrapped(|ui| {
            let count = packs.len();
            let off = packs
                .iter()
                .filter(|pack| !app.dlc_ui.is_enabled(pack))
                .count();
            let summary = if count == 0 {
                "No add-on packs found".to_string()
            } else if off == 0 {
                format!(
                    "{count} add-on pack{} detected",
                    if count == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "{count} add-on pack{} detected ({off} disabled)",
                    if count == 1 { "" } else { "s" }
                )
            };
            ui.label(
                egui::RichText::new(summary)
                    .font(theme::semibold(13.5))
                    .color(if count == 0 { p.muted } else { p.ink }),
            );
            if widgets::button(ui, p, "Refresh", true).clicked() {
                refresh = true;
            }
            if widgets::button(ui, p, "Open folder", true).clicked() {
                open_folder(&root);
            }
        });
        ui.label(
            crate::i18n::text(format!("Add-on folder: {}", root.display()))
                .size(11.5)
                .color(p.muted),
        );

        // The import zone: drop a .zip, .7z, .nup or a folder of packs here.
        let busy = app.dlc_ui.job.is_some();
        let (zone, zone_response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 62.0), egui::Sense::hover());
        let hovering_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let over_zone = zone_response
            .hover_pos()
            .is_some_and(|pos| zone.contains(pos));
        draw_drop_zone(ui, p, zone, hovering_files && over_zone, busy);
        if over_zone && !busy {
            if let Some(path) = take_dropped(ui) {
                start_inspect = Some(path);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, p, "Import archive…", !busy).clicked() {
                if let Some(path) = crate::pickers::FileDialog::new()
                    .add_filter("Add-on archive or mod archive", &["zip", "7z"])
                    .set_title("Choose an archive to inspect")
                    .pick_file()
                {
                    start_inspect = Some(path);
                }
            }
            if widgets::button(ui, p, "Import folder…", !busy).clicked() {
                if let Some(path) = crate::pickers::FileDialog::new()
                    .set_title("Choose a folder holding <title id>/<n>/romfs")
                    .pick_folder()
                {
                    start_inspect = Some(path);
                }
            }
            if widgets::button(ui, p, "Import .nup…", !busy).clicked() {
                if let Some(path) = crate::pickers::FileDialog::new()
                    .add_filter("Package", &["nup"])
                    .set_title("Choose a .nup holding add-on packages")
                    .pick_file()
                {
                    start_inspect = Some(path);
                }
            }
            if let Some(job) = &app.dlc_ui.job {
                ui.spinner();
                let (done, total, label) = job.snapshot();
                if total > 0 {
                    widgets::progress_bar(ui, p, Some(done as f32 / total.max(1) as f32));
                }
                ui.label(crate::i18n::text(label).size(11.5).color(p.muted));
            }
        });

        // Classification result and confirmation.
        if let Some((source, classification)) = app.dlc_ui.preview.clone() {
            ui.add_space(theme::SPACE_S);
            ui.label(
                egui::RichText::new(source.display().to_string())
                    .font(theme::mono(11.5))
                    .color(p.muted),
            );
            match classification {
                crate::dlc::Classification::AddOn(analysis) => {
                    let conflict = analysis.has_conflicts();
                    let all_duplicate = analysis.all_duplicate();
                    let title = if conflict {
                        "Add-on content conflict"
                    } else if all_duplicate {
                        "Duplicate add-on content"
                    } else if analysis.duplicate_count() > 0 {
                        "Add-on content partly present"
                    } else {
                        "Add-on identified"
                    };
                    let tone = if conflict {
                        Tone::Bad
                    } else if analysis.duplicate_count() > 0 {
                        Tone::Warn
                    } else {
                        Tone::Ok
                    };
                    widgets::status_line(ui, p, tone, title, "");
                    if let Some(note) = analysis.duplicate_notice() {
                        ui.label(crate::i18n::text(note).size(12.5).color(p.body));
                    }
                    for item in &analysis.plan.items {
                        let duplicate = analysis
                            .duplicates
                            .iter()
                            .find(|d| d.id.eq_ignore_ascii_case(&item.id) && d.slot == item.slot);
                        let (state, pill_tone) = match duplicate {
                            Some(d) if d.conflict => ("Conflict with installed pack", Tone::Bad),
                            Some(_) => ("Already present", Tone::Warn),
                            None => ("Ready to install", Tone::Ok),
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(item.title())
                                    .font(theme::semibold(13.0))
                                    .color(p.ink),
                            );
                            widgets::pill(ui, p, state, pill_tone);
                            ui.label(
                                egui::RichText::new(item.id.clone())
                                    .font(theme::mono(11.5))
                                    .color(p.muted),
                            );
                            let version = item
                                .version()
                                .map(|v| format!("version {v}"))
                                .unwrap_or_else(|| "version not in index".into());
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} file{}, {}, {version}",
                                    item.files,
                                    if item.files == 1 { "" } else { "s" },
                                    pack_size(item.bytes)
                                ))
                                .size(11.5)
                                .color(p.muted),
                            );
                        });
                        if let Some(d) = duplicate {
                            if d.conflict {
                                let old = d.existing_version.as_deref().unwrap_or("unknown");
                                let new = d.incoming_version.as_deref().unwrap_or("unknown");
                                ui.label(
                                    crate::i18n::text(format!(
                                        "Installed release: {old}; archive release: {new}. Different content is never overwritten."
                                    ))
                                    .size(11.5)
                                    .color(p.muted),
                                );
                            }
                        }
                    }
                    widgets::kv(
                        ui,
                        p,
                        "Compatibility",
                        &format!(
                            "Compatible add-on for title {}{}",
                            base.map(|b| format!("{b:016X}"))
                                .unwrap_or_else(|| "id unknown".into()),
                            if analysis.plan.kind == crate::dlc::Kind::Folder {
                                ""
                            } else if analysis.plan.archive_sha256.is_some() {
                                "; archive and file hashes verified"
                            } else {
                                ""
                            }
                        ),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if analysis.can_install()
                            && widgets::primary_button(ui, p, "Install add-on", !busy).clicked()
                        {
                            install_now = true;
                        }
                        if widgets::button(ui, p, "Dismiss", true).clicked() {
                            dismiss = true;
                        }
                    });
                }
                crate::dlc::Classification::Mod { detail } => {
                    widgets::status_line(ui, p, Tone::Warn, crate::dlc::MOD_NOTICE, &detail);
                    ui.horizontal_wrapped(|ui| {
                        if widgets::primary_button(ui, p, "Open Mods page", true).clicked() {
                            open_mods = true;
                        }
                        if widgets::button(ui, p, "Dismiss", true).clicked() {
                            dismiss = true;
                        }
                    });
                }
                crate::dlc::Classification::Unsupported { reason, detail } => {
                    widgets::status_line(ui, p, Tone::Bad, reason.label(), &detail);
                    if widgets::button(ui, p, "Dismiss", true).clicked() {
                        dismiss = true;
                    }
                }
            }
        }

        for pack in &packs {
            if let Some(on) = pack_row(app, ui, p, pack, busy) {
                toggle_pack = Some((pack.clone(), on));
            }
        }
        let addon_preview = matches!(
            app.dlc_ui.preview,
            Some((_, crate::dlc::Classification::AddOn(_)))
        );
        if packs.is_empty() && !addon_preview {
            ui.label(
                crate::i18n::text("Nothing has been imported yet. Drop an archive above, or use one of the buttons; nothing is written until the contents are classified and you confirm an add-on install.")
                    .size(12.0)
                    .color(p.muted),
            );
        }
        if app.game.nup.is_some() {
            ui.add_space(theme::SPACE_XS);
            ui.label(
                crate::i18n::text("Add-on packages inside the .nup are unpacked into this folder by Detect; an import is only needed for content that is not in it.")
                    .size(11.5)
                    .color(p.muted),
            );
        }
    });

    if refresh {
        app.dlc_ui.dirty = true;
        app.dlc_ui.sync(root.as_deref(), base);
        app.start(JobKind::Detect);
    }
    if dismiss {
        app.dlc_ui.preview = None;
    }
    if open_mods {
        app.open(crate::pages::Page::Mods);
    }
    if let Some(source) = start_inspect {
        if let (Some(root), Some(base)) = (dlc_root(app), base) {
            app.dlc_ui.preview = None;
            app.dlc_ui.source = Some(source.clone());
            app.dlc_ui.job = Some(crate::dlc::Job::inspect(source, root, base));
        }
    }
    if install_now {
        if let (
            Some((source, crate::dlc::Classification::AddOn(analysis))),
            Some(root),
            Some(base),
        ) = (app.dlc_ui.preview.clone(), dlc_root(app), base)
        {
            app.dlc_ui.preview = None;
            app.dlc_ui.source = Some(source);
            app.dlc_ui.job = Some(crate::dlc::Job::install(analysis.plan, root, base));
        }
    }
    if let Some((pack, on)) = toggle_pack {
        if let (Some(root), Some(base)) = (root.as_deref(), base) {
            match crate::dlc::set_enabled(root, base, &pack, on) {
                Ok(()) => {
                    app.dlc_ui.dirty = true;
                    app.start(JobKind::Detect);
                    app.notify(
                        if on {
                            format!(
                                "Add-on {} enabled; it is included on the next build or Play",
                                pack.id
                            )
                        } else {
                            format!(
                                "Add-on {} disabled; it is excluded from the next build and Play",
                                pack.id
                            )
                        },
                        Tone::Ok,
                    );
                }
                Err(e) => app.notify(
                    format!("The add-on setting could not be saved: {e}"),
                    Tone::Bad,
                ),
            }
        }
    }
}

fn draw_drop_zone(ui: &egui::Ui, p: &theme::Palette, rect: egui::Rect, hot: bool, busy: bool) {
    let painter = ui.painter();
    let fill = if hot {
        theme::alpha(p.accent, 26)
    } else if busy {
        p.panel
    } else {
        p.bg_deep
    };
    painter.rect_filled(rect, egui::CornerRadius::same(theme::RADIUS_S), fill);
    let stroke = if hot { p.accent_hi } else { p.line_strong };
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(theme::RADIUS_S),
        egui::Stroke::new(1.0_f32, stroke),
        egui::StrokeKind::Inside,
    );
    let text = if busy {
        "Working…"
    } else if hot {
        "Drop it here"
    } else {
        "Drop a .zip, .7z, .nup or folder here to classify it"
    };
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        crate::i18n::tr(text),
        theme::semibold(13.0),
        if hot { p.accent_hi } else { p.body },
    );
    painter.text(
        rect.center() + egui::vec2(0.0, 18.0),
        egui::Align2::CENTER_CENTER,
        crate::i18n::tr("Add-ons go to <title id>/<n>/romfs; mods are sent to the Mods page; nothing is overwritten"),
        egui::FontId::proportional(11.0),
        p.muted,
    );
}

/// The first path dropped on the zone this frame.
fn take_dropped(ui: &egui::Ui) -> Option<std::path::PathBuf> {
    let dropped = ui
        .ctx()
        .input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
    dropped
        .into_iter()
        .find_map(|f| Some(f.path().to_path_buf()))
}

fn open_folder(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = crate::platform::open_folder(dir);
}

/// A pack's size in the unit that reads honestly for it.
fn pack_size(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{bytes} B")
    } else {
        crate::fmt_size(bytes)
    }
}

fn pack_row(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &theme::Palette,
    pack: &crate::dlc::Pack,
    busy: bool,
) -> Option<bool> {
    let key = (pack.id.clone(), pack.slot.clone());
    let open = app.dlc_ui.open.as_ref() == Some(&key);
    let enabled = app.dlc_ui.is_enabled(pack);
    let mut toggle = None;
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(pack.title())
                .font(theme::semibold(13.5))
                .color(if enabled { p.ink } else { p.muted }),
        );
        if enabled {
            widgets::pill(ui, p, "Installed", Tone::Ok);
        } else {
            widgets::pill(ui, p, "Disabled", Tone::Neutral);
        }
        ui.label(
            egui::RichText::new(format!(
                "{:016X}",
                u64::from_str_radix(&pack.id, 16).unwrap_or(0)
            ))
            .font(theme::mono(11.5))
            .color(p.muted),
        );
        ui.label(
            egui::RichText::new(format!(
                "{} file{}, {}",
                pack.files,
                if pack.files == 1 { "" } else { "s" },
                pack_size(pack.bytes)
            ))
            .size(11.5)
            .color(p.muted),
        );
        let mut on = enabled;
        if ui
            .add_enabled_ui(!busy, |ui| widgets::toggle(ui, p, &mut on))
            .inner
            .changed()
        {
            toggle = Some(on);
        }
        let label = if open { "Hide details" } else { "Details" };
        if widgets::button(ui, p, label, true).clicked() {
            app.dlc_ui.open = if open { None } else { Some(key.clone()) };
        }
    });
    if open {
        let index = pack.index.as_ref();
        widgets::kv(
            ui,
            p,
            "Content folder",
            if pack.slot.is_empty() {
                "<id>/romfs"
            } else {
                "<id>/<n>/romfs"
            },
        );
        if !pack.slot.is_empty() {
            widgets::kv(ui, p, "Content index", &pack.slot);
        }
        widgets::kv(
            ui,
            p,
            "Contents name",
            index
                .map(|i| i.contents.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("not in the index"),
        );
        widgets::kv(
            ui,
            p,
            "Release name",
            index
                .map(|i| i.release.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("not in the index"),
        );
        widgets::kv(
            ui,
            p,
            "Release version",
            &index
                .and_then(|i| i.version)
                .map(|v| v.to_string())
                .unwrap_or_else(|| "not in the index".into()),
        );
        widgets::kv(ui, p, "Folder", &pack.dir.display().to_string());
        if let Some(record) = app.dlc_ui.registry.get(&pack.id, &pack.slot) {
            if let Some(source) = &record.source_archive {
                widgets::kv(ui, p, "Source archive", source);
            }
            if let Some(hash) = &record.archive_sha256 {
                widgets::kv(ui, p, "Archive SHA-256", hash);
            }
            if !record.content_sha256.is_empty() {
                widgets::kv(ui, p, "Content SHA-256", &record.content_sha256);
            }
            widgets::kv(
                ui,
                p,
                "Install status",
                if record.status.is_empty() {
                    "installed"
                } else {
                    &record.status
                },
            );
        }
        ui.label(
            crate::i18n::text("Read from the pack's own Fs.bin index and its files; EmblemWeave shows nothing this data does not say.")
                .size(11.0)
                .color(p.muted),
        );
    }
    toggle
}

/// Step 1 when this copy can replace itself from the update controls.
pub(crate) const UPDATE_STEP_SUPPORTED: &str =
    "1. When a newer release is found, press Update now on the update notice, or open About > Updates and press Download and install. It writes the new launcher, docs and engine sources over this install and restarts once. data\\, the built game, the fetched tools and the third-party sources are kept, and portable storage stays as it is.";

/// Step 1 for a mounted AppImage or unpacked AppDir, which cannot replace themselves.
pub(crate) const UPDATE_STEP_UNSUPPORTED: &str =
    "1. A mounted AppImage or an unpacked AppDir cannot replace itself. Update the package or use RecompLauncher: download the new AppImage or archive from the releases page, then replace the AppImage file or unpack the archive over this copy. data\\, the built game, the fetched tools and the third-party sources are kept, and portable storage stays as it is.";

/// Step 1 when RecompLauncher started this copy, whatever its layout. RecompLauncher owns updates, so About
/// hides the in-place update controls and Game Setup must not point at them.
pub(crate) const UPDATE_STEP_RECOMPLAUNCHER: &str =
    "1. RecompLauncher started this copy and installs new releases itself, so EmblemWeave does not check for or install updates here. Update EmblemWeave through RecompLauncher. RecompLauncher keeps your data folder, including saves and settings.";

fn updating_steps(managed_by_recomplauncher: bool, install_supported: bool) -> Vec<&'static str> {
    if managed_by_recomplauncher {
        // Steps 2-4 describe manual swaps and the launcher's update log, which do not apply here.
        return vec![UPDATE_STEP_RECOMPLAUNCHER];
    }
    vec![
        if install_supported {
            UPDATE_STEP_SUPPORTED
        } else {
            UPDATE_STEP_UNSUPPORTED
        },
        "2. Updating by hand instead? Unzip the new release over this folder, or copy data\\ and engine\\ into a new one. Nothing is moved or deleted.",
        "3. A fresh copy with no build finds one already on this PC by itself: Overview opens with A build is already on this PC and a Use this build button. Not now declines it until you say otherwise.",
        "4. If a swap cannot replace the running launcher, the old one starts and the reason is written to logs\\update.log.",
    ]
}

/// Everything a player touches once and needs only for a problem: folded away
/// at the bottom, in the order a report usually asks for.
fn advanced(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    if let Some(exefs) = &app.game.modules {
        let modules = exefs.modules.len();
        widgets::section_drawer(
            ui,
            p,
            "modules",
            "Executable modules",
            &format!("{modules} module{}", if modules == 1 { "" } else { "s" }),
            false,
            |ui| {
                egui::Grid::new("modules-grid")
                    .num_columns(5)
                    .spacing([18.0, 6.0])
                    .striped(true)
                    .show(ui, |ui| {
                        for h in ["File", "Module", "Compression", "Image size", "Status"] {
                            ui.label(
                                crate::i18n::text(h)
                                    .font(theme::semibold(12.0))
                                    .color(p.muted),
                            );
                        }
                        ui.end_row();
                        for m in &exefs.modules {
                            ui.label(
                                crate::i18n::text(&m.file_name)
                                    .font(theme::mono(12.5))
                                    .color(p.ink),
                            );
                            ui.label(crate::i18n::text(&m.module_name).color(p.body));
                            ui.label(crate::i18n::text(m.compressions.join(" + ")).color(p.body));
                            ui.label(
                                crate::i18n::text(format!(
                                    "{:.1} MiB",
                                    m.image_size() as f64 / 1048576.0
                                ))
                                .font(theme::mono(12.5)),
                            );
                            let (t, tone) = if m.file_name == "main" {
                                ("game code", Tone::Accent)
                            } else if m.is_zbic() {
                                ("ZBIC", Tone::Warn)
                            } else {
                                ("SDK / library", Tone::Neutral)
                            };
                            widgets::pill(ui, p, t, tone);
                            ui.end_row();
                        }
                    });
            },
        );
    }

    if app.game.decode_control_visible() {
        let ok = app.game.segments.iter().filter(|s| s.ok()).count();
        widgets::section_drawer(
            ui,
            p,
            "decoded",
            "Decoded module",
            &format!("{ok}/{} segments", app.game.segments.len()),
            false,
            |ui| {
                for s in &app.game.segments {
                    let tone = if s.ok() { Tone::Ok } else { Tone::Bad };
                    let detail = match (s.actual, s.declared) {
                        (Some(a), Some(d)) if a == d => {
                            format!("{} bytes, matches the header", crate::fmt_count(a))
                        }
                        (Some(a), Some(d)) => format!(
                            "{} bytes, header declares {}",
                            crate::fmt_count(a),
                            crate::fmt_count(d)
                        ),
                        (None, _) => "missing".to_string(),
                        (Some(a), None) => {
                            format!("{} bytes, no header to compare", crate::fmt_count(a))
                        }
                    };
                    widgets::status_line(ui, p, tone, s.name, &detail);
                }
                ui.add_space(theme::SPACE_S);
                let busy = app.running(JobKind::Decode).is_some();
                let label = if app.game.decoded.is_some() {
                    "Decode again"
                } else {
                    "Decode main module"
                };
                let hint = crate::i18n::tr_args(
                    "Runs the built-in ZBIC bridge with the launcher's Python environment. Output goes to {path}; your dump is only read. Existing decoded files are replaced only after you confirm.",
                    &[("path", crate::jobs::decoded_output_display())],
                );
                if widgets::button(ui, p, label, app.game.has_main_module() && !busy)
                    .on_hover_text(hint)
                    .clicked()
                {
                    app.request_decode();
                }
            },
        );
    }

    let engine = crate::engine::root();
    widgets::section_drawer(
        ui,
        p,
        "engine",
        "Engine folder",
        "the built game and its build cache",
        false,
        |ui| {
            widgets::kv(
                ui,
                p,
                "Engine",
                &engine
                    .as_ref()
                    .map(|r| r.display().to_string())
                    .unwrap_or_else(|| "not found".into()),
            );
            ui.label(crate::i18n::text("Keep one engine folder anywhere on disk: a new launcher then reuses it instead of a full rebuild.").size(12.5).color(p.muted));
            let engine_path_id = egui::Id::new("setup-engine-path");
            let mut typed = ui
                .ctx()
                .data(|d| d.get_temp::<String>(engine_path_id))
                .unwrap_or_default();
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut typed)
                        .hint_text(crate::i18n::tr("…/engine/weavecore"))
                        .desired_width(340.0),
                );
                if widgets::button(ui, p, "Use this path", true).clicked() {
                    let text = typed.trim().to_string();
                    if text.is_empty() {
                        app.notify("Paste the engine folder path first.", Tone::Warn);
                    } else {
                        match crate::engine::remember_root(std::path::Path::new(&text)) {
                            Ok(root) => app.notify(
                                format!("Using the engine in {}", root.display()),
                                Tone::Ok,
                            ),
                            Err(e) => app.notify(e, Tone::Bad),
                        }
                    }
                }
            });
            ui.ctx().data_mut(|d| d.insert_temp(engine_path_id, typed));
            ui.horizontal(|ui| {
                if widgets::button(ui, p, "Use another engine folder…", true).clicked() {
                    if let Some(dir) = crate::pickers::FileDialog::new()
                        .set_title("Choose an engine folder (engine\\weavecore)")
                        .pick_folder()
                    {
                        match crate::engine::remember_root(&dir) {
                            Ok(root) => app.notify(
                                format!("Using the engine in {}", root.display()),
                                Tone::Ok,
                            ),
                            Err(e) => app.notify(e, Tone::Bad),
                        }
                    } else {
                        app.notify(
                            "The folder picker did not open. Paste the path above instead.",
                            Tone::Warn,
                        );
                    }
                }
                if let Some(root) = &engine {
                    if widgets::button(ui, p, "Open folder", true).clicked() {
                        open_folder(root);
                    }
                }
            });
        },
    );

    widgets::section_drawer(
        ui,
        p,
        "build",
        "Build settings",
        "the processor target of the lifted code",
        false,
        |ui| {
            let detected = crate::cpu::probe();
            let automatic = crate::cpu::choose(&detected);
            let automatic_best = automatic.as_ref().ok().copied();
            let automatic_label = automatic_best
                .map(|v| format!("Automatic ({})", v.key()))
                .unwrap_or_else(|| "Automatic (no supported build)".into());
            let selected_text = match app.config.build.cpu_variant.as_str() {
                "v3" => "v3 — AVX2 + BMI2 + FMA3".to_string(),
                "fma" => "fma — FMA3 + AVX".to_string(),
                _ => automatic_label.clone(),
            };
            widgets::setting_row(
                ui,
                p,
                "CPU target",
                "Automatic follows this PC. Changing it recompiles the lifted code on the next Build.",
                |ui| {
                    egui::ComboBox::from_id_salt("build-cpu-target")
                        .selected_text(selected_text)
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut app.config.build.cpu_variant, "auto".into(), automatic_label);
                            ui.selectable_value(&mut app.config.build.cpu_variant, "v3".into(), "v3 — AVX2 + BMI2 + FMA3");
                            ui.selectable_value(&mut app.config.build.cpu_variant, "fma".into(), "fma — FMA3 + AVX");
                        });
                },
            );
            if let (Some(forced), Some(best)) = (
                crate::cpu::forced(&app.config.build.cpu_variant),
                automatic_best,
            ) {
                if !crate::cpu::supports(best, forced) {
                    ui.label(
                        egui::RichText::new(format!(
                            "This processor's best build is {}; the {} target will be refused when the build starts.",
                            best.key(),
                            forced.key()
                        ))
                        .size(12.5)
                        .color(p.warn),
                    );
                }
            }
        },
    );

    widgets::section_drawer(
        ui,
        p,
        "runtime",
        "Runtime",
        "how the game's memory and boot test are limited",
        false,
        |ui| {
            widgets::setting_row(
                ui,
                p,
                "Instruction budget",
                "A boot test stops after this many guest instructions.",
                |ui| {
                    let mut millions = (app.config.runtime.max_steps / 1_000_000) as f32;
                    if widgets::Slider::new(&mut millions, 1.0..=2000.0)
                        .suffix(" M")
                        .logarithmic(true)
                        .show(ui, p)
                        .changed()
                    {
                        app.config.runtime.max_steps = millions.round() as u64 * 1_000_000;
                    }
                },
            );
            widgets::setting_row(
                ui,
                p,
                "Guest heap",
                "Memory reserved for the game's heap, committed only as used.",
                |ui| {
                    let mut heap = app.config.runtime.heap_mib as f32;
                    if widgets::Slider::new(&mut heap, 256.0..=8192.0)
                        .suffix(" MiB")
                        .logarithmic(true)
                        .show(ui, p)
                        .changed()
                    {
                        app.config.runtime.heap_mib = heap.round() as u64;
                    }
                },
            );
        },
    );

    widgets::section_drawer(
        ui,
        p,
        "launcher",
        "Launcher",
        "what it does while the game runs",
        false,
        |ui| {
            widgets::setting_row(
                ui,
                p,
                "Minimize on play",
                "Hide EmblemWeave while the game is running; restore it from the taskbar.",
                |ui| {
                    widgets::toggle(ui, p, &mut app.config.minimize_on_play);
                },
            );
            ui.add_space(theme::SPACE_XS);
            ui.label(
                crate::i18n::text("Saving, importing and the save editor are on the Saves page.")
                    .size(12.5)
                    .color(p.muted),
            );
        },
    );

    widgets::section_drawer(
        ui,
        p,
        "updating",
        "Updating EmblemWeave",
        "what to keep, and why nothing is rebuilt",
        false,
        |ui| {
            let steps = updating_steps(
                crate::updater::managed_by_recomplauncher(),
                crate::updater::install_supported(),
            );
            for step in steps {
                ui.label(crate::i18n::text(step).size(12.5).color(p.body));
                ui.add_space(3.0);
            }
            ui.add_space(theme::SPACE_XS);
            if let Some(dir) = crate::config::Config::dir() {
                widgets::kv(
                    ui,
                    p,
                    "This copy keeps settings and saves in",
                    &dir.display().to_string(),
                );
            }
            if let Some(root) = crate::engine::root() {
                widgets::kv(
                    ui,
                    p,
                    "The engine and its build",
                    &root.display().to_string(),
                );
            }
        },
    );
}

/// Save data: where EmblemWeave keeps it, saves found from emulators, and
/// import and export.
pub(crate) fn saves_section(app: &mut App, ui: &mut egui::Ui, p: &crate::theme::Palette) {
    let Some(save_dir) = crate::config::Config::save_dir() else {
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
    let stamp = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .to_string()
    };
    let mut message: Option<(String, Tone)> = None;
    widgets::section(ui, p, "Save data", |ui| {
        let (files, _) = crate::saves::summary(&crate::saves::account_dir(&save_dir));
        widgets::kv(ui, p, "Save folder", &save_dir.display().to_string());
        // Show effective save_dir from emblemweave.ini (what the game actually uses).
        if let Some(effective) = crate::engine::effective_save_dir() {
            if effective != save_dir {
                widgets::kv(
                    ui,
                    p,
                    "Effective (emblemweave.ini)",
                    &format!("{} (differs from above)", effective.display()),
                );
            } else {
                widgets::kv(
                    ui,
                    p,
                    "Effective (emblemweave.ini)",
                    &effective.display().to_string(),
                );
            }
        }
        widgets::kv(
            ui,
            p,
            "Files",
            &if files == 0 {
                "none yet".to_string()
            } else {
                files.to_string()
            },
        );
        widgets::kv(ui, p, "Title", &format!("{title:016X}"));
        ui.add_space(6.0);

        // Scanning all yuzu-family profiles in APPDATA and LOCALAPPDATA every
        // frame is wasted work. Keep the list for five seconds, and let the
        // player force a rescan after copying a save into an emulator.
        let now = ui.input(|i| i.time);
        if app.saves_ui.sources_title != Some(title) || now - app.saves_ui.sources_at > 5.0 {
            let survey = crate::saves::survey_here(title);
            app.saves_ui.sources = survey.saves;
            app.saves_ui.empty_sources = survey.empty;
            app.saves_ui.sources_title = Some(title);
            app.saves_ui.sources_at = now;
        }
        let found = app.saves_ui.sources.clone();

        ui.horizontal(|ui| {
            ui.label(
                crate::i18n::text("Emulator saves")
                    .font(theme::semibold(13.0))
                    .color(p.ink),
            );
            if widgets::button(ui, p, "Scan again", true)
                .on_hover_text(crate::i18n::tr("Looks in Switch emulator save folders"))
                .clicked()
            {
                let survey = crate::saves::survey_here(title);
                app.saves_ui.sources = survey.saves;
                app.saves_ui.empty_sources = survey.empty;
                app.saves_ui.sources_title = Some(title);
                app.saves_ui.sources_at = now;
            }
            if !found.is_empty()
                && widgets::primary_button(ui, p, "Import newest", true)
                    .on_hover_text(crate::i18n::tr(
                        "Imports the most recently written emulator save above",
                    ))
                    .clicked()
            {
                message = Some(import_notice(crate::saves::import(
                    &found[0].path,
                    &save_dir,
                    title,
                    &stamp(),
                )));
            }
        });
        if found.is_empty() {
            ui.label(crate::i18n::text("No emulator saves for this game were found. Lichii, Fritchii and Eden use the yuzu NAND layout; a portable install can be picked with Import from folder.").size(12.5).color(p.muted));
        }
        // A title folder the emulator created and never wrote to is common (an
        // unused profile, or a save that was moved out). Say that it exists and
        // is empty, instead of leaving the player to guess why the scan found
        // nothing on a folder they can see in Explorer.
        for path in &app.saves_ui.empty_sources {
            ui.label(
                crate::i18n::text(format!(
                    "Empty save folder (nothing to import): {}",
                    path.display()
                ))
                .size(11.5)
                .color(p.muted),
            )
            .on_hover_text(crate::i18n::tr(
                "The emulator created this title folder but no save was written to it",
            ));
        }
        for f in &found {
            ui.horizontal(|ui| {
                let label = match f.source.as_str() {
                    "yuzu" => "yuzu",
                    "suyu" => "suyu",
                    "sudachi" => "sudachi",
                    "citron" => "citron",
                    "eden" => "Eden",
                    "lichii" => "Lichii",
                    "fritchii" => "Fritchii",
                    "torzu" => "torzu",
                    other => other,
                };
                let when = f
                    .modified
                    .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
                    .map(|d| match d.as_secs() {
                        0..=59 => "just now".to_string(),
                        60..=3599 => format!("{} min ago", d.as_secs() / 60),
                        3600..=86_399 => format!("{} h ago", d.as_secs() / 3600),
                        secs => format!("{} days ago", secs / 86_400),
                    })
                    .unwrap_or_default();
                ui.label(format!("{}: {} files, {}", label, f.files, when))
                    .on_hover_text(f.path.display().to_string());
                if widgets::button(ui, p, "Import", true).clicked() {
                    message = Some(import_notice(crate::saves::import(
                        &f.path,
                        &save_dir,
                        title,
                        &stamp(),
                    )));
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::button(ui, p, "Import from folder…", true).clicked() {
                if let Some(dir) = crate::pickers::FileDialog::new().set_title("Choose a save folder: the title's folder, its account folder, or the old install's data\\save").pick_folder() {
                    message = Some(import_notice(crate::saves::import(&dir, &save_dir, title, &stamp())));
                }
            }
            if widgets::button(ui, p, "Export…", files > 0).clicked() {
                if let Some(dir) = crate::pickers::FileDialog::new().set_title("Choose a folder to export the save into").pick_folder() {
                    message = Some(match crate::saves::export(&save_dir, &dir, title) {
                        Ok((to, n)) => (format!("Exported {n} save files to {}", to.display()), Tone::Ok),
                        Err(e) => (format!("Export failed: {e}"), Tone::Bad),
                    });
                }
            }
            if widgets::button(ui, p, "Open folder", true).clicked() {
                open_folder(&save_dir);
            }
        });
        ui.label(crate::i18n::text("Importing moves the current save to the backups folder first; the source is only read."));
    });
    if let Some((text, tone)) = message {
        app.notify(text, tone);
    }
}

/// The page's tone for an import result. The wording itself lives in [`crate::saves::import_message`], so the command line and
/// the window say the same thing without the CLI importing a page module.
fn import_notice(r: Result<crate::saves::Imported, String>) -> (String, Tone) {
    let (text, ok) = crate::saves::import_message(r);
    (text, if ok { Tone::Ok } else { Tone::Bad })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsupported_copy_is_not_told_to_use_in_place_update_controls() {
        let unsupported = updating_steps(false, false)[0];
        assert!(unsupported.contains("mounted AppImage"));
        assert!(unsupported.contains("unpacked AppDir"));
        assert!(unsupported.contains("replace the AppImage file"));
        assert!(unsupported.contains("unpack the archive over this copy"));
        assert!(!unsupported.contains("Update now"));
        assert!(!unsupported.contains("Download and install"));

        let supported = updating_steps(false, true)[0];
        assert!(supported.contains("Update now"));
        assert!(supported.contains("Download and install"));
    }

    #[test]
    fn a_recomplauncher_regular_layout_copy_is_not_sent_to_the_hidden_update_controls() {
        // A regular install reports install_supported() = true, but About hides Update now and
        // Download and install for every copy RecompLauncher starts.
        let env = |key: &str| (key == "RECOMPLAUNCHER").then(|| "1".to_string());
        let managed = crate::updater::managed_by_recomplauncher_from(&env);
        let steps = updating_steps(managed, true);
        assert_eq!(
            steps.len(),
            1,
            "manual swap steps must not appear for a managed copy"
        );
        let step = steps[0];
        assert!(step.starts_with("1. RecompLauncher started this copy"));
        assert!(step.contains("installs new releases itself"));
        assert!(step.contains("Update EmblemWeave through RecompLauncher"));
        assert!(step.contains("RecompLauncher keeps your data folder"));
        assert!(!step.contains("Update now"));
        assert!(!step.contains("Download and install"));
        assert!(!step.contains("A mounted AppImage"));
        assert!(!step.contains("Unzip the new release"));
        assert!(!step.contains("logs"));
    }
}
