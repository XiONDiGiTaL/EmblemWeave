//! About: the project's links, credits, updates, storage and legal position.

use crate::pages::PageSection;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::{logo, updater, App, UpdateState};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self};
use std::time::Duration;

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    ui.add_space(theme::SPACE_L);
    ui.vertical_centered(|ui| {
        logo::show_lockup(ui, &p, 460.0_f32.min(ui.available_width()));
        ui.label(
            crate::i18n::text("A native PC recompilation of Fire Emblem: Fortune's Weave")
                .size(15.0)
                .color(p.body),
        );
        // Measure the two pieces and allocate a row exactly that wide. A
        // `with_layout` child fills the remaining height, which left a large
        // scroll gap, while `ui.horizontal` keeps its contents on the left.
        // A fixed-width child is centered by `vertical_centered`.
        let by_text = crate::i18n::tr("by");
        let name_text = crate::i18n::tr("XiØN");
        let by_font = egui::FontId::proportional(15.0);
        let name_font = theme::semibold(15.0);
        let gap = 4.0;
        let painter = ui.painter();
        let by = painter.layout_no_wrap(by_text.clone(), by_font.clone(), p.muted);
        let name = painter.layout_no_wrap(name_text.clone(), name_font.clone(), p.accent_hi);
        let row_width = by.size().x + gap + name.size().x;
        ui.allocate_ui_with_layout(
            egui::vec2(row_width.ceil(), 22.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.label(crate::i18n::text("by").font(by_font).color(p.muted));
                ui.hyperlink_to(
                    crate::i18n::text("XiØN").font(name_font).color(p.accent_hi),
                    "https://github.com/XiONDiGiTaL",
                );
            },
        );
        // A plain text link, beside the attribution. Nothing is asked for on
        // start-up, and there is no dialog or badge: it opens the creator's
        // general support page only when the player chooses it.
        ui.add_space(4.0);
        ui.hyperlink_to(
            crate::i18n::text("Support independent development")
                .size(12.5)
                .color(p.muted),
            "https://buymeacoffee.com/xiondigital",
        )
        .on_hover_text(crate::i18n::tr(
            "Voluntary support for XiØN's independent software and creative work. \
             Not a purchase of EmblemWeave, the game, or any Nintendo content.",
        ));
    });
    ui.add_space(theme::SPACE_L);

    links(app, ui, &p);
    credits(ui, &p);
    updates(app, ui, &p);
    discord(app, ui, &p);
    storage(app, ui, &p);

    widgets::section(ui, &p, "Legal", |ui| {
        ui.label(
            crate::i18n::text(
                "EmblemWeave is not affiliated with, endorsed by, or supported by \
                 Nintendo or Intelligent Systems. It contains no game code, no game assets, no firmware and no keys, and it \
                 downloads none. You must supply data from your own legally obtained copy of the game; EmblemWeave only \
                 reads it. All trademarks belong to their respective owners.",
            )
            .size(13.0)
            .color(p.body),
        );
    });
}

/// The canonical site and its mirrors, as one row of brand-colored tiles. The
/// old page linked only GitHub and the arcade site; the mirror and fallback are
/// first-class links now, because the main host can be blocked.
fn links(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    widgets::section(ui, p, "Links", |ui| {
        ui.label(
            crate::i18n::text("The project site, the source, its mirrors, and a fallback if the domain cannot be reached.")
                .size(13.0)
                .color(p.body),
        );
        ui.add_space(theme::SPACE_S);
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        ui.horizontal_wrapped(|ui| {
            link_tile(
                app,
                ui,
                p,
                "◆",
                "Website",
                "project site",
                "https://xiondigital.net/EmblemWeave/",
                p.accent_hi,
            );
            link_tile(
                app,
                ui,
                p,
                "↓",
                "Releases",
                "downloads",
                "https://github.com/XiONDiGiTaL/EmblemWeave/releases",
                p.accent,
            );
            link_tile(
                app,
                ui,
                p,
                "GD",
                "Guides",
                "documentation",
                "https://github.com/XiONDiGiTaL/EmblemWeave/blob/main/docs/GUIDES.md",
                egui::Color32::from_rgb(120, 200, 160),
            );
            link_tile(
                app,
                ui,
                p,
                "WK",
                "Wiki",
                "notes and guides",
                "https://github.com/XiONDiGiTaL/EmblemWeave/wiki",
                egui::Color32::from_rgb(196, 176, 120),
            );
            link_tile(
                app,
                ui,
                p,
                "GH",
                "GitHub",
                "source + releases",
                "https://github.com/XiONDiGiTaL/EmblemWeave",
                egui::Color32::from_rgb(226, 232, 240),
            );
            link_tile(
                app,
                ui,
                p,
                "GL",
                "GitLab",
                "mirror",
                "https://gitlab.com/XiONDiGiTaL/emblemweave",
                egui::Color32::from_rgb(252, 109, 38),
            );
            link_tile(
                app,
                ui,
                p,
                "GG",
                "GitGud",
                "mirror",
                "https://gitgud.io/xiondigital/EmblemWeave",
                egui::Color32::from_rgb(132, 96, 255),
            );
            link_tile(
                app,
                ui,
                p,
                "SC",
                "SourceCraft",
                "mirror",
                "https://sourcecraft.dev/xiondigital/emblemweave",
                egui::Color32::from_rgb(88, 166, 255),
            );
            link_tile(
                app,
                ui,
                p,
                "GF",
                "GitFlic",
                "mirror",
                "https://gitflic.ru/project/xiondigital-mirror/emblemweave",
                egui::Color32::from_rgb(64, 132, 255),
            );
            link_tile(
                app,
                ui,
                p,
                "↗",
                "Fallback",
                "if the domain is blocked",
                "https://emblemweave.xiondigital.workers.dev",
                p.warn,
            );
        });
        ui.add_space(theme::SPACE_XS);
        ui.label(
            crate::i18n::text("Each tile opens in your browser. The mirrors carry the same source and releases, and none of them need an account.")
                .size(12.0)
                .color(p.muted),
        );
    });
}

fn link_tile(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &theme::Palette,
    glyph: &str,
    name: &str,
    detail: &str,
    url: &str,
    tint: egui::Color32,
) {
    // Names and subtitles are painted directly, so they are looked up here;
    // brand names are their own key and come back unchanged.
    let name = crate::i18n::tr(name);
    let detail = crate::i18n::tr(detail);
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    let (rect, response) = ui.allocate_exact_size(egui::vec2(112.0, 88.0), egui::Sense::click());
    let hover = ui
        .ctx()
        .animate_bool(response.id.with("hover"), response.hovered());
    let tile = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 25.0),
        egui::vec2(50.0, 50.0),
    );
    let radius = egui::CornerRadius::same(13);
    let painter = ui.painter();

    if hover > 0.04 {
        painter.rect_filled(
            tile.expand(4.0),
            egui::CornerRadius::same(17),
            theme::alpha(tint, (22.0 * hover) as u8),
        );
    }
    painter.rect_filled(tile, radius, p.bg_deep);
    widgets::gradient_fill(
        painter,
        tile.shrink(1.0),
        12.0,
        theme::alpha(tint, (42.0 + 20.0 * hover) as u8),
        egui::Color32::TRANSPARENT,
    );
    painter.rect_stroke(
        tile,
        radius,
        egui::Stroke::new(1.0_f32, theme::alpha(tint, (92.0 + 90.0 * hover) as u8)),
        egui::StrokeKind::Inside,
    );
    painter.text(
        tile.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        theme::semibold(if glyph.len() > 1 { 13.0 } else { 18.0 }),
        tint,
    );
    painter.text(
        egui::pos2(rect.center().x, rect.top() + 57.0),
        egui::Align2::CENTER_TOP,
        name,
        theme::semibold(11.5),
        if hover > 0.5 { p.ink } else { p.body },
    );
    painter.text(
        egui::pos2(rect.center().x, rect.top() + 72.0),
        egui::Align2::CENTER_TOP,
        detail,
        egui::FontId::proportional(9.5),
        p.muted,
    );

    if response.clicked() {
        app.open_link(url);
    }
    response.on_hover_text(url);
}

/// A slow, continuous credits strip. It is deliberately one laid-out line
/// rather than a list: the page should feel like the project has a pulse, not
/// like a legal appendix. Hovering pauses it so a name can be read.
fn credits(ui: &mut egui::Ui, p: &theme::Palette) {
    widgets::section(ui, p, "Credits", |ui| {
        ui.label(
            crate::i18n::text(
                "A project is never one person. This is everyone whose work EmblemWeave stands on.",
            )
            .size(13.0)
            .color(p.body),
        );
        ui.add_space(theme::SPACE_S);

        // Creator and Assists from the repository's own Credits table. Kudos
        // (the projects EmblemWeave builds on) stay in the README; the strip is
        // for the people who wrote this project.
        let entries = [
            (
                "XiØN",
                "creator, project lead, architecture, design and direction",
            ),
            ("ranbinrang-rgb", "the Code Mods API and its loader"),
            (
                "Mi-Kel",
                "Code Mods API V4, the F1 Mods interface, and PR fixes",
            ),
            (
                "moistman7",
                "HDR, engine integration and rendering improvements",
            ),
            (
                "mmkzer0",
                "launcher and build fixes, and Vulkan integration",
            ),
            ("tchaikov", "various PR additions and fixes for Linux"),
        ];
        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        for (i, (who, what)) in entries.iter().enumerate() {
            if i > 0 {
                job.append(
                    "     ◆     ",
                    0.0,
                    TextFormat {
                        font_id: theme::semibold(10.0),
                        color: p.muted,
                        ..Default::default()
                    },
                );
            }
            job.append(
                who,
                0.0,
                TextFormat {
                    font_id: theme::semibold(13.5),
                    color: p.ink,
                    ..Default::default()
                },
            );
            job.append(
                "  ",
                0.0,
                TextFormat {
                    font_id: egui::FontId::proportional(13.0),
                    color: p.body,
                    ..Default::default()
                },
            );
            job.append(
                what,
                0.0,
                TextFormat {
                    font_id: egui::FontId::proportional(13.0),
                    color: p.body,
                    ..Default::default()
                },
            );
        }
        let galley = ui.painter().layout_job(job);
        let span = galley.size().x.max(1.0) + 48.0;
        let width = ui.available_width().max(240.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 54.0), egui::Sense::hover());
        let id = ui.id().with("credits-scroll");
        let mut offset = ui.ctx().data(|d| d.get_temp::<f32>(id).unwrap_or(0.0));
        if !response.hovered() {
            offset += ui.input(|i| i.unstable_dt.min(0.05)) * 18.0;
        }
        offset %= span;
        ui.ctx().data_mut(|d| d.insert_temp(id, offset));
        // A slow marquee at 20 frames a second reads as smoothly as at 30 and
        // leaves the CPU alone while it scrolls.
        ui.ctx().request_repaint_after(Duration::from_millis(50));

        let painter = ui.painter();
        let radius = egui::CornerRadius::same(10);
        painter.rect_filled(rect, radius, p.bg_deep);
        painter.rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.0_f32, p.line),
            egui::StrokeKind::Inside,
        );
        let strip = painter.with_clip_rect(rect);
        let y = rect.center().y - galley.size().y * 0.5;
        for k in -1..=2 {
            let x = rect.left() - offset + k as f32 * span;
            if x < rect.right() && x + galley.size().x > rect.left() {
                strip.galley(egui::pos2(x, y), galley.clone(), p.ink);
            }
        }
        for i in 0..26 {
            let t = i as f32 / 26.0;
            let a = (232.0 * (1.0 - t)) as u8;
            let left = rect.left() + i as f32;
            let right = rect.right() - i as f32 - 1.0;
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(left, rect.top() + 1.0),
                    egui::pos2(left + 1.0, rect.bottom() - 1.0),
                ),
                0.0,
                theme::alpha(p.bg_deep, a),
            );
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(right, rect.top() + 1.0),
                    egui::pos2(right + 1.0, rect.bottom() - 1.0),
                ),
                0.0,
                theme::alpha(p.bg_deep, a),
            );
        }
        ui.add_space(theme::SPACE_XS);
        ui.label(
            crate::i18n::text("Hover over the credit line to pause it.")
                .size(11.5)
                .color(p.muted),
        );
        response.on_hover_text(crate::i18n::tr("Pause the credits"));
    });
}

/// Where the launcher keeps its data, and the button that moves it beside the program. A fresh copy starts here already, so this page is
/// for the player who has been using a build in their profile and wants the saves, cache and game in one folder they can carry.
fn storage(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    widgets::section(ui, p, "Storage", |ui| {
        let mode = crate::platform::storage_mode();
        let exe = crate::platform::exe_dir();
        let folder = crate::config::Config::dir();
        widgets::kv(
            ui,
            p,
            "Folder",
            &folder
                .as_ref()
                .map(|d| d.display().to_string())
                .unwrap_or_else(|| crate::platform::NO_DATA_DIR.to_string()),
        );
        if mode.is_launcher_managed() {
            widgets::kv(ui, p, "Storage", "RecompLauncher-managed");
            ui.add_space(theme::SPACE_S);
            ui.label(
                crate::i18n::text(format!(
                    "RecompLauncher owns this folder and moves, backs it up and removes it with the game. Portable mode \
                     is not available here: start {} directly to keep its data beside the program.",
                    crate::platform::LAUNCHER_EXE
                ))
                .size(13.0)
                .color(p.muted),
            );
            return;
        }
        let portable = matches!(mode, crate::platform::StorageMode::Portable(_));
        widgets::kv(
            ui,
            p,
            "Portable",
            if portable {
                "yes, everything is in this folder"
            } else {
                "no, in your profile folder"
            },
        );
        if portable {
            ui.add_space(theme::SPACE_S);
            ui.label(
                crate::i18n::text(
                    "Move or copy this whole folder to take the saves and the game with it.",
                )
                .size(13.0)
                .color(p.muted),
            );
            return;
        }
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, p, "Keep everything in this folder", true).clicked() {
                match exe.as_deref().map(|d| crate::platform::set_portable(d, true)) {
                    Some(Ok(copied)) => {
                        let saves = if copied.is_some() { " Your saves, settings and installed mods were copied across." } else { " Your settings and installed mods were copied across." };
                        app.notify(
                            format!("Portable mode is on. Restart EmblemWeave to use it; the game is built into this folder on the next build.{saves}"),
                            Tone::Ok,
                        );
                    }
                    Some(Err(e)) => app.notify(format!("Portable mode could not be turned on: {e}"), Tone::Bad),
                    None => app.notify("The folder this copy runs from could not be found", Tone::Bad),
                }
            }
        });
        ui.label(
            crate::i18n::text(
                "Everything then lives in a `data` folder beside the program, so the whole thing can be moved, copied or kept on a stick, \
                 and no other copy on this PC sees its saves. The game folder that is already built stays where it was, and is built again \
                 inside this folder on the next build; nothing in the old profile is deleted. An unpacked release zip is portable from the \
                 start, with no button to press.",
            )
            .size(13.0)
            .color(p.muted),
        );
    });
}

/// Discord Rich Presence while the launcher or game is running. The
/// application is built in; the player only chooses whether to show it.
fn discord(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    widgets::section(ui, p, "Discord Rich Presence", |ui| {
        let mut enabled = app.config.discord.enabled;
        ui.horizontal(|ui| {
            if widgets::toggle(ui, p, &mut enabled).changed() {
                app.config.discord.enabled = enabled;
                if enabled {
                    app.discord.start_launcher();
                } else {
                    app.discord.stop();
                }
            }
            ui.label(
                crate::i18n::text("Show EmblemWeave in Discord while the launcher or game runs")
                    .color(p.body),
            );
        });
        ui.add_space(theme::SPACE_S);
        ui.label(
            crate::i18n::text(
                "Built in: no application ID, token, or Discord setup is needed. Discord must be running on this PC. It shows \"In the launcher\" here and \"Playing the campaign\" while the game runs.",
            )
            .size(11.5)
            .color(p.muted),
        );
    });
}

/// Detail under a ready release when this copy cannot install updates in place.
pub(crate) const READY_UPDATE_UNSUPPORTED: &str = "Replace the package to update this copy.";

/// The Ready card's wording and controls, derived together so the message and buttons agree.
#[derive(Debug, PartialEq, Eq)]
struct ReadyUpdateView {
    detail: String,
    show_install: bool,
    install_enabled: bool,
    show_unavailable: bool,
    show_missing_asset: bool,
}

fn ready_update_view(install_supported: bool, has_asset: bool) -> ReadyUpdateView {
    let detail = if install_supported {
        format!(
            "This build is {}. Updating replaces the launcher, docs and engine sources, then restarts. Your data, saves, \
             built game, fetched tools and portable-storage choice are kept.",
            env!("CARGO_PKG_VERSION")
        )
    } else {
        READY_UPDATE_UNSUPPORTED.to_string()
    };
    ReadyUpdateView {
        detail,
        show_install: install_supported,
        install_enabled: install_supported && has_asset,
        show_unavailable: !install_supported,
        show_missing_asset: install_supported && !has_asset,
    }
}

/// Consume the pending About Updates target and ask the parent scroll area to
/// put the Updates card at the top of the viewport.
fn scroll_to_updates_if_pending(app: &mut App, ui: &egui::Ui, rect: egui::Rect) {
    if app.page_section == Some(PageSection::AboutUpdates) {
        app.page_section = None;
        ui.scroll_to_rect(rect, Some(egui::Align::TOP));
    }
}

/// Checking GitHub, installing a release in place, and going back a version.
fn updates(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    let section_top = ui.cursor().top();
    widgets::section(ui, p, "Updates", |ui| {
        widgets::kv(ui, p, "This build", env!("CARGO_PKG_VERSION"));
        if updater::managed_by_recomplauncher() {
            ui.add_space(theme::SPACE_S);
            ui.horizontal_wrapped(|ui| {
                widgets::button(ui, p, "Updates come from RecompLauncher", false);
                ui.hyperlink_to(
                    crate::i18n::text("All releases"),
                    format!("https://github.com/{}/releases", updater::REPO),
                );
            });
            ui.add_space(theme::SPACE_S);
            ui.label(
                crate::i18n::text(
                    "RecompLauncher started this copy and installs new releases itself, so EmblemWeave does not check for or \
                     install updates here.",
                )
                .size(12.5)
                .color(p.muted),
            );
            return;
        }
        let mut check = app.config.updates.check;
        ui.horizontal(|ui| {
            if widgets::toggle(ui, p, &mut check).changed() {
                app.config.updates.check = check;
            }
            ui.label(crate::i18n::text("Check for updates when the launcher starts").color(p.body));
        });
        let mut prerelease = app.config.updates.prerelease;
        ui.horizontal(|ui| {
            if widgets::toggle(ui, p, &mut prerelease).changed() {
                app.config.updates.prerelease = prerelease;
                app.config.updates.prerelease_chosen = true;
                app.update.state = UpdateState::Idle;
            }
            ui.label(crate::i18n::text("Include beta and prerelease updates").color(p.body));
        });
        ui.label(
            crate::i18n::text("The stable channel only offers stable releases. Turn this on to include beta and prerelease builds such as 0.1.48-beta.1; turn it off to stay on the stable channel.")
                .size(11.0)
                .color(p.muted),
        );
        let busy = matches!(
            app.update.state,
            UpdateState::Checking | UpdateState::Downloading
        );
        if !app.config.updates.skipped.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    crate::i18n::text(format!("{} is skipped.", app.config.updates.skipped))
                        .size(12.0)
                        .color(p.muted),
                );
                if widgets::button(ui, p, "Stop skipping it", !busy).clicked() {
                    app.config.updates.skipped.clear();
                    app.check_updates();
                }
            });
        }
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, p, "Check for updates", !busy).clicked() {
                app.check_updates();
            }
            if updater::has_backup()
                && widgets::button(ui, p, "Restore the previous launcher", !busy)
                    .on_hover_text(crate::i18n::tr("Puts back the launcher file the last update replaced, and restarts. Engine sources are not rolled back; the built game and your data are unchanged"))
                    .clicked()
            {
                match updater::restore_previous() {
                    Ok(()) => app.update.restart = true,
                    Err(e) => app.notify(e, Tone::Bad),
                }
            }
            ui.hyperlink_to(crate::i18n::text("All releases"), format!("https://github.com/{}/releases", updater::REPO));
        });
        ui.add_space(theme::SPACE_S);

        match app.update.state.clone() {
            UpdateState::Idle => {
                let text = if updater::install_supported() {
                    "The launcher checks GitHub for a newer release and installs it in place. It replaces the launcher, the docs and the \
                     engine sources; your data, saves, built game, fetched tools and portable-storage choice are kept."
                } else {
                    updater::INSTALL_UNAVAILABLE
                };
                ui.label(crate::i18n::text(text).size(12.5).color(p.muted));
            }
            UpdateState::Checking => {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Neutral,
                    "Checking GitHub…",
                    "The newest published release is looked up; nothing is downloaded yet.",
                );
            }
            UpdateState::UpToDate(tag) => {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Ok,
                    "You are on the newest release",
                    &format!("No newer release than this build was found (newest checked: {tag})."),
                );
                if !updater::install_supported() {
                    ui.label(
                        crate::i18n::text(updater::INSTALL_UNAVAILABLE)
                            .size(12.0)
                            .color(p.muted),
                    );
                }
            }
            UpdateState::Failed(e) => {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Bad,
                    "The update check failed",
                    &format!("{e}. Nothing was changed."),
                );
            }
            UpdateState::InstallFailed(e) => {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Bad,
                    "The update did not finish",
                    &format!("{e}. This launcher is still running; your data and built game were not touched. If the swap itself failed, logs\\update.log has the details."),
                );
            }
            UpdateState::Downloading => {
                widgets::status_line(
                    ui,
                    p,
                    Tone::Accent,
                    "Downloading the new version…",
                    "It is written over this install; the launcher then closes, starts the new build and keeps your data and built game.",
                );
                ui.add_space(4.0);
                ui.spinner();
            }
            UpdateState::Ready(rel) => {
                let view = ready_update_view(
                    updater::install_supported(),
                    rel.asset_for_platform().is_some(),
                );
                widgets::status_line(
                    ui,
                    p,
                    Tone::Accent,
                    &format!("{} is available", rel.tag),
                    &view.detail,
                );
                ui.add_space(theme::SPACE_S);
                ui.horizontal_wrapped(|ui| {
                    if view.show_install
                        && widgets::primary_button(
                            ui,
                            p,
                            "Download and install",
                            view.install_enabled,
                        )
                        .clicked()
                    {
                        app.install_update();
                    }
                    if !rel.page.is_empty() {
                        ui.hyperlink_to(crate::i18n::text("Release notes"), &rel.page);
                    }
                    if widgets::button(ui, p, "Skip this version", true).clicked() {
                        app.config.updates.skipped = rel.tag.clone();
                        app.update.state = UpdateState::Idle;
                        app.notify(format!("Skipped {}; undo it above", rel.tag), Tone::Neutral);
                    }
                });
                if view.show_unavailable {
                    ui.label(
                        crate::i18n::text(updater::INSTALL_UNAVAILABLE)
                            .size(12.0)
                            .color(p.warn),
                    );
                } else if view.show_missing_asset {
                    ui.label(
                        crate::i18n::text(
                            "That release has no download for this system; use the release page.",
                        )
                        .size(12.0)
                        .color(p.warn),
                    );
                }
                if !rel.notes.is_empty() {
                    ui.add_space(theme::SPACE_S);
                    egui::ScrollArea::vertical()
                        .id_salt("release-notes")
                        .max_height(crate::widgets::list_height(ui, 0.22))
                        .show(ui, |ui| {
                            ui.label(crate::i18n::text(&rel.notes).size(12.5).color(p.body));
                        });
                }
            }
        }
    });
    let rect = egui::Rect::from_min_max(
        egui::pos2(ui.max_rect().left(), section_top),
        egui::pos2(ui.max_rect().right(), ui.cursor().top()),
    );
    scroll_to_updates_if_pending(app, ui, rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_update_detail_does_not_tell_an_unsupported_copy_to_replace_itself() {
        let supported = ready_update_view(true, true);
        assert_eq!(
            supported.detail,
            format!(
                "This build is {}. Updating replaces the launcher, docs and engine sources, then restarts. Your data, saves, built game, fetched tools and portable-storage choice are kept.",
                env!("CARGO_PKG_VERSION")
            )
        );
        assert!(supported.show_install);
        assert!(supported.install_enabled);
        assert!(!supported.show_unavailable);
        assert!(!supported.show_missing_asset);

        let unsupported = ready_update_view(false, true);
        assert_eq!(unsupported.detail, READY_UPDATE_UNSUPPORTED);
        assert!(unsupported.detail.contains("Replace the package"));
        assert!(!unsupported.detail.contains("Updating replaces"));
        assert!(!unsupported.detail.contains("cannot replace itself"));
        assert!(!unsupported.detail.contains("then restarts"));
        assert!(!unsupported.show_install);
        assert!(!unsupported.install_enabled);
        assert!(unsupported.show_unavailable);
        assert!(!unsupported.show_missing_asset);

        let missing_asset = ready_update_view(true, false);
        assert!(missing_asset.show_install);
        assert!(!missing_asset.install_enabled);
        assert!(!missing_asset.show_unavailable);
        assert!(missing_asset.show_missing_asset);
    }

    #[test]
    fn about_consumes_only_the_pending_updates_target_and_scrolls_to_its_card() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style.scroll_animation = egui::style::ScrollAnimation::none();
        });
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0));

        let run = |pending: Option<PageSection>| -> (Option<PageSection>, f32) {
            let mut app = App::minimal();
            app.page_section = pending;
            let mut offset = 0.0;
            for _ in 0..2 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            let area = egui::ScrollArea::vertical()
                                .id_salt(("about-scroll-test", pending.is_some()))
                                .show(ui, |ui| {
                                    ui.add_space(600.0);
                                    let top = ui.cursor().top();
                                    ui.allocate_space(egui::vec2(100.0, 40.0));
                                    let rect = egui::Rect::from_min_max(
                                        egui::pos2(ui.max_rect().left(), top),
                                        egui::pos2(ui.max_rect().right(), ui.cursor().top()),
                                    );
                                    scroll_to_updates_if_pending(&mut app, ui, rect);
                                });
                            offset = area.state.offset().y;
                        });
                    },
                );
                out.textures_delta.clear();
            }
            (app.page_section, offset)
        };

        let (pending, offset) = run(Some(PageSection::AboutUpdates));
        assert_eq!(pending, None, "the pending target is consumed once");
        assert!(
            offset > 0.0,
            "the Updates card scrolls into view instead of staying at the page top"
        );

        let (pending, offset) = run(None);
        assert_eq!(pending, None);
        assert_eq!(offset, 0.0, "normal About navigation stays at the top");
    }
}
