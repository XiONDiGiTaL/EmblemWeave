//! Appearance: choose the launcher's color scheme from compact live previews.

use crate::config::{Config, InterfaceMode};
use crate::fonts::{self, FontCategory, FontOption};
use crate::pages::Page;
use crate::theme::{self, Scheme};
use crate::widgets::{self, Tone};
use crate::{logo, App};
use eframe::egui::{self, Vec2};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    let header = crate::i18n::tr("{} coordinated schemes. Each preview uses its own palette and wordmark; the choice is saved.")
        .replace("{}", &Scheme::ALL.len().to_string());
    widgets::page_header(ui, &p, "Appearance", &header);
    ui.add_space(2.0);
    let mut chosen_language = None;
    widgets::section(ui, &p, "Language", |ui| {
        ui.label(
            crate::i18n::text("Choose the language used by the launcher. The game's own text and voice language is set on Game Setup.")
                .size(12.0)
                .color(p.body),
        );
        ui.add_space(7.0);
        egui::ComboBox::from_id_salt("ui-language")
            .selected_text(app.config.ui_language.native_label())
            .width(220.0)
            .show_ui(ui, |ui| {
                for language in crate::i18n::Language::ALL {
                    if ui
                        .selectable_label(
                            app.config.ui_language == language,
                            language.native_label(),
                        )
                        .clicked()
                    {
                        chosen_language = Some(language);
                    }
                }
            });
    });
    if let Some(language) = chosen_language {
        app.config.ui_language = language;
        crate::i18n::set_language(language);
        crate::theme::install_font_provider(ui.ctx(), language);
        crate::theme::configure_fonts(ui.ctx(), &app.config.fonts, language);
        app.note(
            format!(
                "{} {}",
                crate::i18n::tr("Language set to"),
                language.native_label()
            ),
            Tone::Neutral,
        );
        ui.ctx().request_repaint();
    }
    let before_fonts = app.config.fonts.clone();
    let catalog = fonts::catalog();
    let language = app.config.ui_language;
    let ui_options = catalog.ui_options(language);
    let fallback_options = catalog.fallback_options(language);
    let mono_options = catalog.mono_options(language);
    let mut import_font = false;
    let mut remove_font: Option<String> = None;
    widgets::section_drawer(
        ui,
        &p,
        "settings-fonts",
        "Fonts",
        "Font families, size and preview",
        false,
        |ui| {
            ui.label(
            crate::i18n::text(
                "Choose the interface font, the Unicode fallback, and the monospace font, then adjust size and scale. Missing glyphs use the selected fallback first, then bundled Noto Sans CJK, Noto Sans, Noto Sans Symbols 2 and Noto Emoji, and finally the desktop's system fonts.",
            )
            .size(12.0)
            .color(p.body),
        );
            ui.add_space(8.0);
            ui.label(
                crate::i18n::text("Interface font")
                    .size(11.0)
                    .color(p.muted),
            );
            egui::ComboBox::from_id_salt("ui-font")
                .selected_text(selected_font_label(
                    &catalog,
                    &app.config.fonts.ui_font,
                    &ui_options,
                ))
                .width(300.0)
                .show_ui(ui, |ui| {
                    for category in [
                        FontCategory::General,
                        FontCategory::Unicode,
                        FontCategory::System,
                    ] {
                        ui.label(
                            crate::i18n::text(category.label())
                                .size(10.0)
                                .color(p.muted),
                        );
                        for option in ui_options.iter().filter(|o| o.category == category) {
                            let label = option_label(option);
                            if ui
                                .selectable_label(app.config.fonts.ui_font == option.id, label)
                                .clicked()
                            {
                                app.config.fonts.ui_font = option.id.clone();
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
            if let Some(detail) = ui_options
                .iter()
                .find(|o| o.id == app.config.fonts.ui_font)
                .map(|o| o.detail.as_str())
            {
                ui.label(crate::i18n::text(detail).size(10.5).color(p.muted));
            }
            if !catalog.is_available(&app.config.fonts.ui_font, language) {
                ui.label(
                crate::i18n::text(
                    "This font is not installed here. Noto Sans and the automatic fallback are used, and the choice stays saved for a machine that has it.",
                )
                .size(10.5)
                .color(p.warn),
            );
            }
            ui.add_space(10.0);
            ui.label(
                crate::i18n::text("Unicode fallback")
                    .size(11.0)
                    .color(p.muted),
            );
            egui::ComboBox::from_id_salt("unicode-fallback")
                .selected_text(selected_font_label(
                    &catalog,
                    &app.config.fonts.fallback_font,
                    &fallback_options,
                ))
                .width(300.0)
                .show_ui(ui, |ui| {
                    for category in [FontCategory::Unicode, FontCategory::System] {
                        let mut any = false;
                        for option in fallback_options
                            .iter()
                            .filter(|option| option.category == category)
                        {
                            if !any {
                                ui.label(
                                    crate::i18n::text(category.label())
                                        .size(10.0)
                                        .color(p.muted),
                                );
                                any = true;
                            }
                            if ui
                                .selectable_label(
                                    app.config.fonts.fallback_font == option.id,
                                    option_label(option),
                                )
                                .clicked()
                            {
                                app.config.fonts.fallback_font = option.id.clone();
                            }
                        }
                        if any {
                            ui.add_space(4.0);
                        }
                    }
                });
            if let Some(detail) = fallback_options
                .iter()
                .find(|o| o.id == app.config.fonts.fallback_font)
                .map(|o| o.detail.as_str())
            {
                ui.label(crate::i18n::text(detail).size(10.5).color(p.muted));
            }
            ui.label(
            crate::i18n::text(
                "Automatically used when the primary font lacks a character. The automatic fallback chain stays active.",
            )
            .size(10.5)
            .color(p.muted),
        );
            if !catalog.is_fallback_available(&app.config.fonts.fallback_font, language) {
                ui.label(
                crate::i18n::text(
                    "This fallback is not installed here. Noto Sans CJK and the automatic fallback are used, and the choice stays saved for a machine that has it.",
                )
                .size(10.5)
                .color(p.warn),
            );
            }
            ui.add_space(10.0);
            ui.label(
                crate::i18n::text("Monospace font")
                    .size(11.0)
                    .color(p.muted),
            );
            egui::ComboBox::from_id_salt("mono-font")
                .selected_text(selected_font_label(
                    &catalog,
                    &app.config.fonts.mono_font,
                    &mono_options,
                ))
                .width(300.0)
                .show_ui(ui, |ui| {
                    ui.label(
                        crate::i18n::text(FontCategory::Monospace.label())
                            .size(10.0)
                            .color(p.muted),
                    );
                    for option in &mono_options {
                        if ui
                            .selectable_label(
                                app.config.fonts.mono_font == option.id,
                                option_label(option),
                            )
                            .clicked()
                        {
                            app.config.fonts.mono_font = option.id.clone();
                        }
                    }
                });
            if !catalog.is_available(&app.config.fonts.mono_font, language) {
                ui.label(
                crate::i18n::text(
                    "This monospace font is not installed here. Hack and the automatic fallback are used.",
                )
                .size(10.5)
                .color(p.warn),
            );
            }
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let mut size = app.config.fonts.size;
                if ui
                    .add(
                        egui::Slider::new(&mut size, fonts::MIN_FONT_SIZE..=fonts::MAX_FONT_SIZE)
                            .step_by(0.5)
                            .suffix(" pt")
                            .text(crate::i18n::tr("Font size")),
                    )
                    .changed()
                {
                    app.config.fonts.size = size;
                }
                let mut scale = app.config.fonts.scale;
                if ui
                    .add(
                        egui::Slider::new(&mut scale, fonts::MIN_UI_SCALE..=fonts::MAX_UI_SCALE)
                            .step_by(0.05)
                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                            .text(crate::i18n::tr("UI scale")),
                    )
                    .changed()
                {
                    app.config.fonts.scale = scale;
                }
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, &p, "Add font file…", true).clicked() {
                    import_font = true;
                }
                let selected_custom = ui_options
                    .iter()
                    .any(|o| o.custom && o.id == app.config.fonts.ui_font);
                if selected_custom
                    && widgets::button(ui, &p, "Remove imported font", true).clicked()
                {
                    remove_font = Some(app.config.fonts.ui_font.clone());
                }
                if app.config.fonts != fonts::FontSettings::default()
                    && widgets::button(ui, &p, "Reset font settings", true).clicked()
                {
                    app.config.fonts.reset();
                }
            });
            ui.label(
            crate::i18n::text(
                "Imported fonts are validated and copied into the launcher's data folder. Only add fonts you have the right to use. Bundled fonts are SIL Open Font License 1.1; their license texts are under assets/fonts.",
            )
            .size(10.5)
            .color(p.muted),
        );
            ui.add_space(10.0);
            ui.label(crate::i18n::text("Live preview").size(11.0).color(p.muted));
            egui::Frame::new()
                .fill(p.bg_deep)
                .stroke(egui::Stroke::new(1.0_f32, p.line))
                .corner_radius(egui::CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (label, sample) in fonts::PREVIEW_LINES {
                        ui.label(crate::i18n::text(*label).size(10.5).color(p.muted));
                        ui.add(egui::Label::new(egui::RichText::new(*sample).color(p.ink)).wrap());
                        ui.add_space(6.0);
                    }
                });
        },
    );
    if import_font {
        if let Some(path) = crate::pickers::FileDialog::new()
            .set_title("Choose a font file to import")
            .add_filter("Font files", &["ttf", "otf", "ttc", "otc"])
            .pick_file()
        {
            match fonts::import_font_file(&path) {
                Ok(imported) => {
                    app.config.fonts.ui_font = imported.id;
                    app.note(format!("Imported {}", imported.family), Tone::Neutral);
                }
                Err(error) => app.note(format!("Font could not be imported: {error}"), Tone::Bad),
            }
        }
    }
    if let Some(id) = remove_font {
        match fonts::remove_custom_font(&id) {
            Ok(()) => {
                if app.config.fonts.ui_font == id {
                    app.config.fonts.ui_font = fonts::DEFAULT_UI_FONT.to_owned();
                }
                app.note("Imported font removed", Tone::Neutral);
            }
            Err(error) => app.note(format!("Font could not be removed: {error}"), Tone::Bad),
        }
    }
    if app.config.fonts != before_fonts {
        crate::theme::configure_fonts(ui.ctx(), &app.config.fonts, app.config.ui_language);
        ui.ctx().request_repaint();
    }
    widgets::section(ui, &p, "Interface", |ui| {
        ui.label(
            crate::i18n::text("Choose how much of the launcher you want to see. Both modes use the same installation, settings, saves and build.")
                .size(12.0)
                .color(p.body),
        );
        ui.add_space(7.0);
        ui.horizontal_wrapped(|ui| {
            for mode in [InterfaceMode::Standard, InterfaceMode::Advanced] {
                if app.config.interface_mode == mode {
                    let _ = widgets::primary_button(ui, &p, mode.label(), true);
                    widgets::pill(ui, &p, "Current", Tone::Accent);
                } else if widgets::button(ui, &p, mode.label(), true).clicked() {
                    set_mode(app, mode);
                }
            }
        });
        ui.add_space(4.0);
        ui.label(
            crate::i18n::text(app.config.interface_mode.detail())
                .size(11.0)
                .color(p.muted),
        );
        ui.label(
            crate::i18n::text("Advanced pages are hidden in Standard mode, not removed. Switch back at any time; no setting or installation data changes.")
                .size(10.5)
                .color(p.muted),
        );
    });
    ui.add_space(6.0);
    let mut follow_system = false;
    widgets::section(ui, &p, "System appearance", |ui| {
        ui.label(
            crate::i18n::text(
                "Follow the desktop's light or dark appearance. When the desktop does not report a preference, the Light scheme is used. Choosing a scheme below keeps that scheme.",
            )
            .size(12.0)
            .color(p.body),
        );
        ui.add_space(7.0);
        ui.horizontal_wrapped(|ui| {
            if app.config.theme_follows_system {
                let _ = widgets::primary_button(ui, &p, "Following system appearance", true);
                widgets::pill(ui, &p, "Active", Tone::Accent);
            } else if widgets::button(ui, &p, "Follow system appearance", true).clicked() {
                follow_system = true;
            }
        });
    });
    if follow_system {
        follow_system_appearance(&mut app.config, theme::system_scheme());
        app.note(
            crate::i18n::tr("Theme set to {}").replace("{}", app.config.theme.label()),
            Tone::Neutral,
        );
        ui.ctx().request_repaint();
    }
    ui.add_space(6.0);
    let mut chosen = None;

    let available = ui.available_width();
    let cols = if available >= 880.0 {
        3
    } else if available >= 560.0 {
        2
    } else {
        1
    };
    let gap = 10.0;
    let cell = ((available - gap * (cols - 1) as f32) / cols as f32).max(240.0);
    for row_schemes in Scheme::ALL.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for scheme in row_schemes {
                let sp = scheme.palette();
                let active = app.config.theme == *scheme;
                let explicit = active && !app.config.theme_follows_system;
                let mut clicked = false;
                ui.allocate_ui_with_layout(
                    Vec2::new(cell, 226.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(cell);
                        let response = egui::Frame::new()
                            .fill(sp.bg)
                            .stroke(egui::Stroke::new(
                                if active { 1.5_f32 } else { 1.0_f32 },
                                if active { sp.electric } else { sp.line },
                            ))
                            .corner_radius(egui::CornerRadius::same(12))
                            .inner_margin(egui::Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height(196.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        crate::i18n::text(scheme.label())
                                            .font(theme::display(16.0))
                                            .color(sp.ink),
                                    );
                                    if active {
                                        widgets::pill(
                                            ui,
                                            &sp,
                                            if explicit { "Active" } else { "System" },
                                            Tone::Accent,
                                        );
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let dots = if sp.primary_gradient().is_some() {
                                                [sp.accent, sp.accent_end, sp.electric]
                                            } else {
                                                [sp.accent, sp.electric, sp.gold]
                                            };
                                            for c in dots {
                                                let (r, _) = ui.allocate_exact_size(
                                                    Vec2::new(10.0, 10.0),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().circle_filled(r.center(), 4.0, c);
                                            }
                                        },
                                    );
                                });
                                ui.add_space(3.0);
                                logo::show_lockup(ui, &sp, (cell - 28.0).min(154.0));
                                ui.add_space(5.0);
                                ui.add(
                                    egui::Label::new(
                                        crate::i18n::text(scheme.detail())
                                            .size(10.5)
                                            .color(sp.body),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let gradient = sp.primary_gradient().is_some();
                                    for (name, c, show) in [
                                        ("Background", sp.bg, true),
                                        ("Surface", sp.surface, true),
                                        ("Text", sp.ink, true),
                                        ("Accent", sp.accent, true),
                                        ("Highlight", sp.electric, true),
                                        ("Blue", sp.accent_end, gradient),
                                    ] {
                                        if !show {
                                            continue;
                                        }
                                        let (rect, resp) = ui.allocate_exact_size(
                                            Vec2::new(18.0, 12.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(rect, 3, c);
                                        ui.painter().rect_stroke(
                                            rect,
                                            3,
                                            egui::Stroke::new(1.0_f32, sp.line),
                                            egui::StrokeKind::Inside,
                                        );
                                        resp.on_hover_text(format!(
                                            "{name}  #{:02X}{:02X}{:02X}",
                                            c.r(),
                                            c.g(),
                                            c.b()
                                        ));
                                    }
                                });
                                if !explicit
                                    && widgets::button(ui, &sp, "Use this scheme", true).clicked()
                                {
                                    chosen = Some(*scheme);
                                }
                            });
                        if response.response.interact(egui::Sense::click()).clicked() && !explicit {
                            clicked = true;
                        }
                        if clicked {
                            chosen = Some(*scheme);
                        }
                    },
                );
            }
        });
        ui.add_space(gap);
    }
    if let Some(s) = chosen {
        select_scheme(&mut app.config, s);
        app.note(
            crate::i18n::tr("Theme set to {}").replace("{}", s.label()),
            Tone::Neutral,
        );
    }
}

/// Choose a scheme explicitly; the desktop preference no longer overrides it.
fn select_scheme(config: &mut Config, scheme: Scheme) {
    config.theme = scheme;
    config.theme_follows_system = false;
}

/// Follow the desktop appearance again, showing the resolved scheme now.
fn follow_system_appearance(config: &mut Config, detected: Scheme) {
    config.theme_follows_system = true;
    config.theme = detected;
}

/// Select an interface mode. The page moves to Overview only when the new mode hides it, and every setting (including
/// the values only the Advanced graphics page can edit) is left exactly as it was. Returns whether the mode changed.
fn switch_mode(config: &mut Config, page: &mut Page, mode: InterfaceMode) -> bool {
    if config.interface_mode == mode {
        return false;
    }
    config.interface_mode = mode;
    if !page.available(mode) {
        *page = Page::Overview;
    }
    true
}

fn set_mode(app: &mut App, mode: InterfaceMode) {
    if switch_mode(&mut app.config, &mut app.page, mode) {
        app.note(format!("{} mode selected", mode.label()), Tone::Neutral);
    }
}

fn option_label(option: &FontOption) -> String {
    if option.available {
        option.label.clone()
    } else {
        format!("{} — not installed", option.label)
    }
}

fn selected_font_label(catalog: &fonts::FontCatalog, id: &str, options: &[FontOption]) -> String {
    match options.iter().find(|option| option.id == id) {
        Some(option) if option.available => option.label.clone(),
        Some(option) => format!("{} — not installed", option.label),
        None => catalog.label_for(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A configuration carrying values only the Advanced graphics page can set.
    fn advanced_config() -> Config {
        let mut config = Config::default();
        config.interface_mode = InterfaceMode::Advanced;
        config.graphics.upscaling = "DLSS".into();
        config.graphics.upscale_quality = "Performance".into();
        config.graphics.scene_scale = 75;
        config.graphics.frame_gen = "FSR 3 Frame Generation".into();
        config.graphics.re_shade = false;
        config.graphics.compile_threads = 8;
        config.graphics.compile_eco = false;
        config
    }

    #[test]
    fn switching_modes_keeps_advanced_values_and_a_visible_page() {
        let mut config = advanced_config();
        let graphics = config.graphics.clone();
        let mut page = Page::Graphics;

        assert!(switch_mode(&mut config, &mut page, InterfaceMode::Standard));
        assert_eq!(config.interface_mode, InterfaceMode::Standard);
        assert_eq!(
            page,
            Page::Graphics,
            "both modes show Graphics, so it stays selected"
        );
        assert_eq!(
            config.graphics, graphics,
            "switching to Standard must not rewrite an Advanced setting"
        );

        assert!(switch_mode(&mut config, &mut page, InterfaceMode::Advanced));
        assert_eq!(config.interface_mode, InterfaceMode::Advanced);
        assert_eq!(
            config.graphics, graphics,
            "and switching back changes nothing either"
        );
    }

    #[test]
    fn a_page_the_new_mode_hides_falls_back_to_overview() {
        let mut config = advanced_config();
        let graphics = config.graphics.clone();
        let mut page = Page::Diagnostics;

        assert!(switch_mode(&mut config, &mut page, InterfaceMode::Standard));
        assert_eq!(page, Page::Overview, "Diagnostics is hidden in Standard");
        assert_eq!(
            config.graphics, graphics,
            "the setting behind the hidden page is kept"
        );
    }

    #[test]
    fn choosing_a_scheme_is_an_explicit_choice() {
        let mut config = Config::fresh();
        config.theme = Scheme::Light;
        select_scheme(&mut config, Scheme::Frost);
        assert_eq!(config.theme, Scheme::Frost);
        assert!(!config.theme_follows_system);
    }

    #[test]
    fn choosing_system_appearance_clears_the_explicit_choice() {
        let mut config = Config::fresh();
        select_scheme(&mut config, Scheme::Ember);
        follow_system_appearance(&mut config, theme::scheme_for_preference(Some(true)));
        assert!(config.theme_follows_system);
        assert_eq!(config.theme, Scheme::Xion);
    }

    #[test]
    fn choosing_the_current_mode_changes_nothing() {
        let mut config = advanced_config();
        let graphics = config.graphics.clone();
        let mut page = Page::Log;

        assert!(!switch_mode(
            &mut config,
            &mut page,
            InterfaceMode::Advanced
        ));
        assert_eq!(
            page,
            Page::Log,
            "an advanced page stays selected in Advanced mode"
        );
        assert_eq!(config.graphics, graphics);
    }
}
