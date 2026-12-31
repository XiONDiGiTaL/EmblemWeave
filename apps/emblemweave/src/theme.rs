//! The design system: color schemes, type, spacing and the shared widget
//! style. Every screen takes its colors from [`Palette`] and its sizes from
//! the constants here, so a scheme is data, never a branch inside a screen.
//!
//! * **XiØN** (default): the xiondigital.net tokens exactly, as its stylesheet
//!   defines them: `--bg #050607`, `--bg-raised #0a0b0d`, `--panel #0c0e11`,
//!   `--panel-hi #101318`, hairlines of 7% and 14% white, `--ink #ecedef`,
//!   `--body-copy #bdc3cc`, `--muted #8b9099`, `--blue #3f80ff`,
//!   `--blue-hi #79a8ff`, and `#4d8aff` for a hovered primary button.
//! * **Arcade**: a retro video-game palette: deep violet surfaces, hot pink,
//!   arcade yellow and cyan over a neon grid.
//! * **FE**: tactical fantasy, metallic gold and white silver over blackened
//!   steel, outlined in royal blue: the colors of the original logo render.
//! * **Ember**: forge fire, ember orange and molten gold over oxblood steel.
//! * **Verdant**: deep forest, emerald and pale gold over moss-black.
//! * **Frost**: cold steel, glacier blue and ice silver over midnight.
//! * **RecompLauncher**: deep midnight navy surfaces, turquoise and cyan
//!   accents, and a restrained turquoise-to-blue gradient on primary actions.
//! * **Light**: daylight porcelain surfaces, signature blue and the primary
//!   EmblemWeave wordmark, used when the desktop prefers a light appearance or
//!   reports none.
//!
//! Each dark scheme carries its own colourway of the logo artwork; the Light
//! (white) scheme draws the primary `logo-xion.png` wordmark, as XiØN does. A
//! fresh installation follows the desktop's light/dark preference (see
//! [`system_scheme`]); an explicit saved scheme is kept.

use eframe::egui::{self, Color32, FontFamily, FontId, TextStyle};
use serde::{Deserialize, Serialize};

/// Spacing scale, in points.
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_S: f32 = 8.0;
pub const SPACE_M: f32 = 14.0;
pub const SPACE_L: f32 = 20.0;
pub const SPACE_XL: f32 = 30.0;
/// Corner radii: 11 pixel controls and 18 pixel cards. The launcher's own site
/// (Yenilume) uses a generous 28 pixel radius on its panels; a desktop window
/// reads better a step tighter, but the softer corner is the same idea, not the
/// old fully round pill.
pub const RADIUS_S: u8 = 11;
pub const RADIUS_M: u8 = 18;
/// Width of the navigation rail.
pub const NAV_WIDTH: f32 = 218.0;
/// The rail's compact, icon-only width.
pub const NAV_RAIL_WIDTH: f32 = 58.0;
/// The brand and status strips above and below the pages. The status strip
/// must be tall enough for the 34 px button it hosts, not just its labels.
pub const TOPBAR_HEIGHT: f32 = 44.0;
/// Fallback insets for the window's native caption, used until the shell
/// reports the empty strip between its left chips and right-hand actions.
pub const TOPBAR_DRAG_LEFT: f32 = 270.0;
pub const TOPBAR_DRAG_RIGHT: f32 = 330.0;
pub const STATUSBAR_HEIGHT: f32 = 40.0;
/// The widest the page column grows; wider windows center it instead of
/// stretching the text across the screen.
pub const CONTENT_MAX: f32 = 1120.0;
/// The radius of buttons and navigation rows. Chips keep their own 255 in
/// `widgets::pill`; controls are softly rounded rectangles now, not pills.
pub const RADIUS_PILL: u8 = 11;
/// A card: one soft radius on all four corners, so the dashboard reads level.
pub const CARD: egui::CornerRadius = egui::CornerRadius::same(RADIUS_M);
/// Letter spacing for the small-caps labels, as the reference launcher sets it.
pub const TRACK_WIDE: f32 = 2.4;
pub const TRACK_MID: f32 = 1.6;

/// Every color a screen may use.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// Window background.
    pub bg: Color32,
    /// Deepest fill: inputs, code blocks.
    pub bg_deep: Color32,
    /// Secondary background: navigation rail, status bar.
    pub panel: Color32,
    /// Raised fill for hover.
    pub panel_hi: Color32,
    /// Elevated surface: sections and cards.
    pub surface: Color32,
    /// Hairlines, and the stronger hairline controls use.
    pub line: Color32,
    pub line_strong: Color32,
    /// Primary text.
    pub ink: Color32,
    /// Secondary text.
    pub body: Color32,
    /// Muted text: labels, hints.
    pub muted: Color32,
    /// Signature accent.
    pub accent: Color32,
    /// End stop of a vertical gradient for primary fills. Equal to `accent`
    /// in flat schemes; RecompLauncher runs turquoise to blue.
    pub accent_end: Color32,
    /// The accent a primary button takes on hover.
    pub accent_hover: Color32,
    /// Brighter accent for links and focus.
    pub accent_hi: Color32,
    /// Highlight for glows and the active indicator.
    pub electric: Color32,
    /// Deep accent for selection fills and pressed buttons.
    pub accent_deep: Color32,
    /// Text on a primary fill: white, or near-black where the accent is light.
    pub on_accent: Color32,
    /// Ambient glow, already translucent.
    pub glow: Color32,
    /// The navigation rail's own wash, from its top edge down to nothing at the
    /// bottom. Fully transparent leaves the rail plain.
    pub nav_glow: Color32,
    /// Restrained gold for brand details.
    pub gold: Color32,
    /// The logo artwork in this scheme's colourway (a transparent PNG).
    pub logo: &'static [u8],
    pub ok: Color32,
    pub warn: Color32,
    pub bad: Color32,
    /// Draw the arcade page's 32 pixel grid behind the content.
    pub grid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    #[default]
    Xion,
    Arcade,
    /// Saved by earlier versions as `emblem`.
    #[serde(alias = "emblem")]
    Fe,
    Ember,
    Verdant,
    Frost,
    RecompLauncher,
    Light,
}

impl Scheme {
    pub const ALL: [Scheme; 8] = [
        Scheme::Xion,
        Scheme::Arcade,
        Scheme::Fe,
        Scheme::Ember,
        Scheme::Verdant,
        Scheme::Frost,
        Scheme::RecompLauncher,
        Scheme::Light,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Scheme::Xion => "XiØN",
            Scheme::Arcade => "Arcade",
            Scheme::Fe => "FE",
            Scheme::Ember => "Ember",
            Scheme::Verdant => "Verdant",
            Scheme::Frost => "Frost",
            Scheme::RecompLauncher => "RecompLauncher",
            Scheme::Light => "Light",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Scheme::Xion => "XiØN: graphite surfaces, signature blue and a silver wordmark",
            Scheme::Arcade => "Retro arcade: hot pink, arcade yellow and cyan on a violet cabinet, over a neon grid drawn behind every page",
            Scheme::Fe => "Tactical fantasy: metallic gold, white silver and royal blue",
            Scheme::Ember => "Forge fire: ember orange and molten gold over oxblood steel",
            Scheme::Verdant => "Deep forest: emerald and pale gold over moss-black",
            Scheme::Frost => "Cold steel: glacier blue and ice silver over midnight",
            Scheme::RecompLauncher => "Deep midnight navy, turquoise and cyan accents, and a turquoise-to-blue gradient",
            Scheme::Light => "Daylight: porcelain surfaces, signature blue and the primary wordmark",
        }
    }

    pub fn palette(self) -> Palette {
        // xiondigital.net, from its stylesheet.
        let xion = Palette {
            bg: rgb(0x05, 0x06, 0x07),
            bg_deep: rgb(0x07, 0x08, 0x0A),
            panel: rgb(0x0A, 0x0B, 0x0D),
            panel_hi: rgb(0x10, 0x13, 0x18),
            surface: rgb(0x0C, 0x0E, 0x11),
            line: white(0.07),
            line_strong: white(0.14),
            ink: rgb(0xEC, 0xED, 0xEF),
            body: rgb(0xBD, 0xC3, 0xCC),
            muted: rgb(0x8B, 0x90, 0x99),
            accent: rgb(0x3F, 0x80, 0xFF),
            accent_end: rgb(0x3F, 0x80, 0xFF),
            accent_hover: rgb(0x4D, 0x8A, 0xFF),
            accent_hi: rgb(0x79, 0xA8, 0xFF),
            electric: rgb(0x79, 0xA8, 0xFF),
            accent_deep: rgb(0x1A, 0x3D, 0x82),
            on_accent: Color32::WHITE,
            glow: rgba(0x3F, 0x80, 0xFF, 40),
            nav_glow: rgba(0x3F, 0x80, 0xFF, 0),
            gold: rgb(0xCF, 0xD4, 0xDC),
            logo: crate::logo::LOGO_XION,
            ok: rgb(0x4F, 0xC9, 0x8C),
            warn: rgb(0xE6, 0xB0, 0x4F),
            bad: rgb(0xE5, 0x5F, 0x6A),
            grid: false,
        };
        match self {
            Scheme::Xion => xion,
            // Retro arcade: a deep violet cabinet, hot pink, arcade yellow
            // and cyan, over a neon grid.
            Scheme::Arcade => Palette {
                bg: rgb(0x0B, 0x07, 0x16),
                bg_deep: rgb(0x07, 0x04, 0x0F),
                panel: rgb(0x11, 0x0A, 0x22),
                panel_hi: rgb(0x1D, 0x12, 0x38),
                surface: rgb(0x15, 0x0D, 0x2B),
                line: rgb(0x2A, 0x1C, 0x4A),
                line_strong: rgb(0x3D, 0x29, 0x6B),
                ink: rgb(0xFF, 0xF6, 0xE0),
                body: rgb(0xD3, 0xC8, 0xF0),
                muted: rgb(0x8F, 0x82, 0xB3),
                accent: rgb(0xFF, 0x2E, 0x97),
                accent_end: rgb(0xFF, 0x2E, 0x97),
                accent_hover: rgb(0xFF, 0x52, 0xAA),
                accent_hi: rgb(0x29, 0xE3, 0xFF),
                electric: rgb(0x29, 0xE3, 0xFF),
                accent_deep: rgb(0x8A, 0x14, 0x56),
                on_accent: Color32::WHITE,
                glow: rgba(0xFF, 0x2E, 0x97, 48),
                nav_glow: rgba(0xFF, 0x2E, 0x97, 56),
                gold: rgb(0xFF, 0xD2, 0x3F),
                logo: crate::logo::LOGO_ARCADE,
                ok: rgb(0x4D, 0xFF, 0x9A),
                warn: rgb(0xFF, 0xD2, 0x3F),
                bad: rgb(0xFF, 0x4D, 0x6D),
                grid: true,
            },
            Scheme::Fe => Palette {
                // Royal blue over darker blues, with white text and gold as
                // the second accent: the colors of the FE logo.
                bg: rgb(0x08, 0x0C, 0x1A),
                bg_deep: rgb(0x05, 0x08, 0x12),
                panel: rgb(0x0D, 0x14, 0x2A),
                panel_hi: rgb(0x16, 0x21, 0x42),
                surface: rgb(0x10, 0x19, 0x33),
                line: rgba(0x5C, 0x8C, 0xFF, 0x33),
                line_strong: rgba(0x79, 0xA8, 0xFF, 0x66),
                ink: rgb(0xF4, 0xF7, 0xFF),
                body: rgb(0xC5, 0xCF, 0xE8),
                muted: rgb(0x86, 0x93, 0xB6),
                accent: rgb(0x2E, 0x5F, 0xD8),
                accent_end: rgb(0x2E, 0x5F, 0xD8),
                accent_hover: rgb(0x3F, 0x74, 0xF2),
                accent_hi: rgb(0xEA, 0xCF, 0x77),
                electric: rgb(0x7F, 0xA8, 0xFF),
                accent_deep: rgb(0x16, 0x30, 0x6B),
                on_accent: Color32::WHITE,
                glow: rgba(0x2E, 0x5F, 0xD8, 72),
                nav_glow: rgba(0x3F, 0x80, 0xFF, 104),
                gold: rgb(0xD9, 0xB6, 0x5A),
                logo: crate::logo::LOGO_FE,
                ok: rgb(0x7C, 0xB3, 0x7C),
                warn: rgb(0xD4, 0xA0, 0x4C),
                bad: rgb(0xC4, 0x5E, 0x5E),
                grid: false,
            },
            Scheme::Ember => Palette {
                bg: rgb(0x12, 0x07, 0x06),
                bg_deep: rgb(0x0B, 0x04, 0x03),
                panel: rgb(0x1A, 0x0A, 0x08),
                panel_hi: rgb(0x2A, 0x12, 0x10),
                surface: rgb(0x22, 0x0F, 0x0C),
                line: rgb(0x3A, 0x21, 0x1D),
                line_strong: rgb(0x55, 0x32, 0x2B),
                ink: rgb(0xFF, 0xED, 0xE8),
                body: rgb(0xD9, 0xB3, 0xA8),
                muted: rgb(0x9C, 0x74, 0x69),
                accent: rgb(0xF9, 0x73, 0x16),
                accent_end: rgb(0xF9, 0x73, 0x16),
                accent_hover: rgb(0xFB, 0x8A, 0x33),
                accent_hi: rgb(0xFD, 0xBA, 0x74),
                electric: rgb(0xFB, 0x92, 0x3C),
                accent_deep: rgb(0x9A, 0x3D, 0x0C),
                on_accent: Color32::WHITE,
                glow: rgba(0xF9, 0x73, 0x16, 48),
                nav_glow: rgba(0xF9, 0x73, 0x16, 48),
                gold: rgb(0xF4, 0xC1, 0x5A),
                logo: crate::logo::LOGO_EMBER,
                ok: rgb(0x6E, 0xCF, 0x8E),
                warn: rgb(0xF2, 0xB4, 0x4C),
                bad: rgb(0xE8, 0x62, 0x6D),
                grid: false,
            },
            Scheme::Verdant => Palette {
                bg: rgb(0x04, 0x12, 0x0C),
                bg_deep: rgb(0x02, 0x0B, 0x07),
                panel: rgb(0x08, 0x1A, 0x12),
                panel_hi: rgb(0x12, 0x29, 0x1F),
                surface: rgb(0x0C, 0x22, 0x17),
                line: rgb(0x21, 0x40, 0x2F),
                line_strong: rgb(0x35, 0x5C, 0x46),
                ink: rgb(0xE8, 0xFF, 0xF4),
                body: rgb(0xB4, 0xD9, 0xC6),
                muted: rgb(0x7C, 0x99, 0x89),
                accent: rgb(0x10, 0xB9, 0x81),
                accent_end: rgb(0x10, 0xB9, 0x81),
                accent_hover: rgb(0x22, 0xC7, 0x93),
                accent_hi: rgb(0x6E, 0xE7, 0xB7),
                electric: rgb(0x34, 0xD3, 0x99),
                accent_deep: rgb(0x0A, 0x6B, 0x4B),
                on_accent: Color32::WHITE,
                glow: rgba(0x10, 0xB9, 0x81, 40),
                nav_glow: rgba(0x10, 0xB9, 0x81, 40),
                gold: rgb(0xD9, 0xC5, 0x6A),
                logo: crate::logo::LOGO_VERDANT,
                ok: rgb(0x5F, 0xD3, 0x9A),
                warn: rgb(0xE0, 0xB4, 0x5C),
                bad: rgb(0xD9, 0x6A, 0x6A),
                grid: false,
            },
            Scheme::Frost => Palette {
                bg: rgb(0x06, 0x10, 0x1A),
                bg_deep: rgb(0x03, 0x0A, 0x12),
                panel: rgb(0x0A, 0x17, 0x24),
                panel_hi: rgb(0x14, 0x26, 0x38),
                surface: rgb(0x0E, 0x1E, 0x2E),
                line: rgb(0x22, 0x3A, 0x50),
                line_strong: rgb(0x34, 0x53, 0x6F),
                ink: rgb(0xEA, 0xF6, 0xFF),
                body: rgb(0xB5, 0xCC, 0xDD),
                muted: rgb(0x7E, 0x97, 0xAC),
                accent: rgb(0x38, 0xBD, 0xF8),
                accent_end: rgb(0x38, 0xBD, 0xF8),
                accent_hover: rgb(0x56, 0xCB, 0xFB),
                accent_hi: rgb(0xA5, 0xE4, 0xFF),
                electric: rgb(0x7D, 0xD3, 0xFC),
                accent_deep: rgb(0x14, 0x62, 0x8F),
                // Glacier blue is light: dark ink keeps a white-free button legible.
                on_accent: rgb(0x04, 0x16, 0x24),
                glow: rgba(0x38, 0xBD, 0xF8, 40),
                nav_glow: rgba(0x38, 0xBD, 0xF8, 40),
                gold: rgb(0xCF, 0xE3, 0xF2),
                logo: crate::logo::LOGO_FROST,
                ok: rgb(0x5B, 0xD3, 0xA6),
                warn: rgb(0xE6, 0xC0, 0x5A),
                bad: rgb(0xE4, 0x77, 0x7F),
                grid: false,
            },
            Scheme::RecompLauncher => Palette {
                bg: rgb(0x07, 0x11, 0x1F),
                bg_deep: rgb(0x04, 0x0B, 0x14),
                panel: rgb(0x0B, 0x19, 0x29),
                panel_hi: rgb(0x15, 0x31, 0x49),
                surface: rgb(0x10, 0x24, 0x38),
                line: rgb(0x1B, 0x34, 0x4A),
                line_strong: rgb(0x2A, 0x4E, 0x68),
                ink: rgb(0xF1, 0xF6, 0xFA),
                body: rgb(0xB4, 0xC8, 0xD8),
                muted: rgb(0x90, 0xA8, 0xBB),
                accent: rgb(0x28, 0xD9, 0xD1),
                accent_end: rgb(0x31, 0x8F, 0xCB),
                accent_hover: rgb(0x38, 0xE5, 0xE0),
                accent_hi: rgb(0x6F, 0xED, 0xEA),
                electric: rgb(0x39, 0xDD, 0xE0),
                accent_deep: rgb(0x1B, 0x62, 0x87),
                // Both gradient stops are light enough for dark navy button text.
                on_accent: rgb(0x05, 0x13, 0x1F),
                glow: rgba(0x28, 0xD9, 0xD1, 36),
                nav_glow: rgba(0x2C, 0xBF, 0xD4, 44),
                gold: rgb(0xDC, 0xEB, 0xF5),
                logo: crate::logo::LOGO_RECOMPLAUNCHER,
                ok: rgb(0x4F, 0xD6, 0x8C),
                warn: rgb(0xF2, 0xBE, 0x62),
                bad: rgb(0xF0, 0x71, 0x7E),
                grid: false,
            },
            // Daylight: porcelain surfaces, dark ink text and the same
            // signature blue as XiØN, tuned darker for contrast on white. The
            // wordmark is the primary `logo-xion.png` artwork, as in XiØN: the
            // dark recolour this scheme used before had muddy letter interiors
            // and blue fringes on its light-metal letters.
            Scheme::Light => Palette {
                bg: rgb(0xF3, 0xF5, 0xF9),
                bg_deep: rgb(0xE7, 0xEB, 0xF2),
                panel: rgb(0xED, 0xF0, 0xF6),
                panel_hi: rgb(0xE1, 0xE7, 0xF0),
                surface: rgb(0xFF, 0xFF, 0xFF),
                line: rgb(0xD4, 0xDB, 0xE7),
                line_strong: rgb(0xB4, 0xC0, 0xD2),
                ink: rgb(0x0F, 0x17, 0x2A),
                body: rgb(0x34, 0x40, 0x51),
                muted: rgb(0x62, 0x6D, 0x80),
                accent: rgb(0x25, 0x63, 0xEB),
                accent_end: rgb(0x25, 0x63, 0xEB),
                accent_hover: rgb(0x1D, 0x4E, 0xD8),
                accent_hi: rgb(0x1E, 0x40, 0xAF),
                electric: rgb(0x25, 0x63, 0xEB),
                accent_deep: rgb(0x1E, 0x40, 0xAF),
                on_accent: Color32::WHITE,
                glow: rgba(0x25, 0x63, 0xEB, 24),
                nav_glow: rgba(0x25, 0x63, 0xEB, 22),
                gold: rgb(0x33, 0x41, 0x55),
                logo: crate::logo::LOGO_XION,
                ok: rgb(0x15, 0x80, 0x3D),
                warn: rgb(0xB4, 0x53, 0x09),
                bad: rgb(0xB4, 0x23, 0x18),
                grid: false,
            },
        }
    }
}

impl Palette {
    /// Whether this colourway has a light background. The light scheme is the
    /// only one whose window background is brighter than mid-grey.
    pub fn is_light(self) -> bool {
        let [r, g, b, _] = self.bg.to_array();
        (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000 > 127
    }

    /// The two stops of the primary-action gradient, or `None` when the scheme
    /// paints primary fills with its flat accent.
    pub fn primary_gradient(self) -> Option<(Color32, Color32)> {
        (self.accent_end != self.accent).then_some((self.accent, self.accent_end))
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(
        (r as u32 * a as u32 / 255) as u8,
        (g as u32 * a as u32 / 255) as u8,
        (b as u32 * a as u32 / 255) as u8,
        a,
    )
}

/// White at an opacity, as the site's `rgba(255, 255, 255, a)` hairlines.
const fn white(a: f32) -> Color32 {
    let v = (a * 255.0) as u8;
    Color32::from_rgba_premultiplied(v, v, v, v)
}

/// Translucent version of an opaque color.
pub fn alpha(c: Color32, a: u8) -> Color32 {
    let [r, g, b, _] = c.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

// ---- typography ------------------------------------------------------------

pub fn display_family() -> FontFamily {
    FontFamily::Name("display".into())
}
pub fn display_bold_family() -> FontFamily {
    FontFamily::Name("display_bold".into())
}
pub fn semibold_family() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Semibold sans for branding, page titles and card values.
pub fn display(size: f32) -> FontId {
    FontId::new(size, display_family())
}
/// Baloo 2 at its boldest: the wordmark and a page's first line.
pub fn display_bold(size: f32) -> FontId {
    FontId::new(size, display_bold_family())
}
/// Semibold sans for labels and buttons.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, semibold_family())
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// A display line with the slight negative tracking the xiØN site sets its
/// headings in: at 24 points and up, default spacing makes a two-word title
/// read as two words rather than one phrase. `ui.label` cannot carry letter
/// spacing, so this lays the line out itself.
pub fn headline(ui: &mut egui::Ui, text: &str, size: f32, color: Color32) -> egui::Response {
    let mut job = egui::text::LayoutJob::single_section(
        crate::i18n::tr(text),
        egui::TextFormat {
            font_id: display(size),
            color: color,
            extra_letter_spacing: -size * 0.012,
            ..Default::default()
        },
    );
    job.wrap.max_width = ui.available_width().max(1.0);
    ui.add(egui::Label::new(ui.painter().layout_job(job)))
}

// ---- the launcher's own typefaces ------------------------------------------

/// Baloo 2 and Nunito, the rounded display face for titles and the soft
/// humanist sans of the xiØN front end (Yenilume), are bundled selectable
/// faces alongside the default Noto Sans interface font and the Unicode
/// fallback stack. Carried in the binary, so the look does not depend on which
/// fonts a machine has installed; both are SIL Open Font License 1.1.
/// Install the platform font fallback provider. Must be called before
/// [`configure_fonts`] (and again when the launcher language changes, so Han
/// glyph variants follow the selected language).
pub fn install_font_provider(ctx: &egui::Context, language: crate::i18n::Language) {
    crate::fonts::install_system_font_provider(ctx, language);
}

/// Install the selected faces and the automatic Unicode fallback chain.
pub fn configure_fonts(
    ctx: &egui::Context,
    settings: &crate::fonts::FontSettings,
    language: crate::i18n::Language,
) {
    crate::fonts::configure(ctx, settings, language);
}

/// Apply a scheme to the whole interface.
pub fn apply(ctx: &egui::Context, scheme: Scheme) {
    let p = scheme.palette();
    let mut style = (*ctx.global_style()).clone();
    let v = &mut style.visuals;
    v.dark_mode = !p.is_light();
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = egui::Stroke::new(1.0_f32, p.line_strong);
    v.faint_bg_color = p.panel;
    v.extreme_bg_color = p.bg_deep;
    v.code.bg_color = p.bg_deep;
    v.override_text_color = Some(p.body);
    v.hyperlink_color = p.accent_hi;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.bad;
    v.window_corner_radius = RADIUS_M.into();
    v.menu_corner_radius = RADIUS_S.into();
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 12],
        blur: 30,
        spread: 0,
        color: Color32::from_black_alpha(if p.is_light() { 60 } else { 190 }),
    };
    v.window_shadow = v.popup_shadow;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, p.line);
    w.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, p.body);
    w.inactive.bg_fill = p.panel_hi;
    w.inactive.weak_bg_fill = alpha(p.ink, 5);
    w.inactive.bg_stroke = egui::Stroke::new(1.0_f32, p.line_strong);
    w.inactive.fg_stroke = egui::Stroke::new(1.0_f32, p.ink);
    w.hovered.bg_fill = alpha(p.accent, 40);
    w.hovered.weak_bg_fill = alpha(p.accent, 18);
    w.hovered.bg_stroke = egui::Stroke::new(1.0_f32, alpha(p.accent, 115));
    w.hovered.fg_stroke = egui::Stroke::new(1.5_f32, p.ink);
    w.active.bg_fill = alpha(p.accent, 80);
    w.active.weak_bg_fill = alpha(p.accent, 60);
    w.active.bg_stroke = egui::Stroke::new(1.0_f32, p.accent_hi);
    w.active.fg_stroke = egui::Stroke::new(1.5_f32, p.ink);
    w.open.bg_fill = p.panel_hi;
    w.open.weak_bg_fill = p.panel_hi;
    w.open.bg_stroke = egui::Stroke::new(1.0_f32, p.accent);
    for state in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        state.corner_radius = RADIUS_S.into();
    }
    v.selection.bg_fill = alpha(p.accent, 110);
    v.selection.stroke = egui::Stroke::new(1.0_f32, p.ink);
    // Show the filled part of egui sliders (the font size and UI scale rows)
    // from the left edge to the handle, so their range is visible on the card.
    v.slider_trailing_fill = true;

    style.spacing.item_spacing = egui::vec2(SPACE_S + 2.0, SPACE_S);
    style.spacing.button_padding = egui::vec2(14.0, 7.0);
    // Every control on a row (a button, a combo box, a text field) is the
    // same height, so a toolbar reads as one line.
    style.spacing.interact_size.y = 34.0;
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(RADIUS_PILL);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(RADIUS_PILL);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(RADIUS_PILL);
    style.spacing.slider_width = 220.0;
    // Nunito is a little smaller on the body than Segoe at the same size, so
    // the reading styles go up half a point; headings are Baloo 2, which needs
    // no help at all.
    style.text_styles.insert(TextStyle::Heading, display(20.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(14.5, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(14.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(12.5, FontFamily::Proportional),
    );
    style.text_styles.insert(TextStyle::Monospace, mono(12.5));
    style.animation_time = 0.18;
    ctx.set_global_style(style);
}

// ---- desktop appearance ----------------------------------------------------

/// The host desktop's colour preference: `Some(true)` for dark, `Some(false)`
/// for light, or `None` when it cannot be determined.
///
/// On Linux the query follows the freedesktop.org portal setting first, then
/// the KDE, GNOME-family, Xfce and LXQt configuration, then GTK settings files
/// and the terminal background as last hints. It never waits on a command for
/// more than a fraction of a second, and a missing tool or file is ignored.
pub fn detect_dark_preference() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        linux::detect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The scheme used when the launcher follows the desktop appearance. A dark
/// preference uses the default XiØN scheme; a light preference and an unknown
/// preference both use the Light scheme.
pub fn system_scheme() -> Scheme {
    scheme_for_preference(detect_dark_preference())
}

pub fn scheme_for_preference(dark: Option<bool>) -> Scheme {
    if dark == Some(true) {
        Scheme::Xion
    } else {
        Scheme::Light
    }
}

/// Pick the effective scheme: following the desktop uses the detected
/// preference, while an explicit saved theme is kept unchanged.
pub fn resolve_scheme(follows_system: bool, explicit: Scheme, dark: Option<bool>) -> Scheme {
    if follows_system {
        scheme_for_preference(dark)
    } else {
        explicit
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::io::Read;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const COMMAND_TIMEOUT: Duration = Duration::from_millis(400);

    pub(super) fn detect() -> Option<bool> {
        if let Ok(value) = std::env::var("GTK_THEME") {
            let value = value.trim();
            if !value.is_empty() {
                return Some(theme_name_is_dark(value));
            }
        }
        if let Some(dark) = portal_preference() {
            return Some(dark);
        }
        let desktop = desktop_names();
        let has = |needle: &str| desktop.contains(needle);
        if has("kde") || has("plasma") {
            if let Some(dark) = kde_preference() {
                return Some(dark);
            }
        }
        if has("gnome") || has("unity") || has("budgie") || has("pantheon") {
            if let Some(dark) = gsettings_color_scheme("org.gnome.desktop.interface") {
                return Some(dark);
            }
            if let Some(dark) = gsettings_theme("org.gnome.desktop.interface", "gtk-theme") {
                return Some(dark);
            }
        }
        if has("cinnamon") {
            if let Some(dark) = gsettings_color_scheme("org.cinnamon.desktop.interface") {
                return Some(dark);
            }
            if let Some(dark) = gsettings_theme("org.cinnamon.desktop.interface", "gtk-theme") {
                return Some(dark);
            }
        }
        if has("mate") {
            if let Some(dark) = gsettings_theme("org.mate.interface", "gtk-theme") {
                return Some(dark);
            }
        }
        if has("xfce") {
            if let Some(out) =
                command_stdout("xfconf-query", &["-c", "xsettings", "-p", "/Net/ThemeName"])
            {
                let name = out.trim();
                if !name.is_empty() {
                    return Some(theme_name_is_dark(name));
                }
            }
        }
        if has("lxqt") {
            if let Some(dark) = lxqt_preference() {
                return Some(dark);
            }
        }
        if let Some(dark) = gtk_settings_files_preference() {
            return Some(dark);
        }
        // A GNOME-compatible schema can be present on a desktop whose
        // environment name is custom; use it only after the specific desktop
        // probes above have run.
        if let Some(dark) = gsettings_color_scheme("org.gnome.desktop.interface") {
            return Some(dark);
        }
        if let Ok(value) = std::env::var("COLORFGBG") {
            if let Some(dark) = parse_colorfgbg(&value) {
                return Some(dark);
            }
        }
        None
    }

    fn desktop_names() -> String {
        let mut names = String::new();
        for key in [
            "XDG_CURRENT_DESKTOP",
            "XDG_SESSION_DESKTOP",
            "DESKTOP_SESSION",
        ] {
            if let Ok(value) = std::env::var(key) {
                let value = value.trim();
                if !value.is_empty() {
                    if !names.is_empty() {
                        names.push(':');
                    }
                    names.push_str(&value.to_ascii_lowercase());
                }
            }
        }
        names
    }

    fn user_config_dir() -> Option<PathBuf> {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            })
    }

    fn user_data_dir() -> Option<PathBuf> {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".local").join("share"))
            })
    }

    fn portal_preference() -> Option<bool> {
        let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
        if bus.is_empty() {
            return None;
        }
        for method in [
            "org.freedesktop.portal.Settings.ReadOne",
            "org.freedesktop.portal.Settings.Read",
        ] {
            if let Some(out) = command_stdout(
                "gdbus",
                &[
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.portal.Desktop",
                    "--object-path",
                    "/org/freedesktop/portal/desktop",
                    "--method",
                    method,
                    "org.freedesktop.appearance",
                    "color-scheme",
                ],
            ) {
                if let Some(dark) = parse_portal_color_scheme(&out) {
                    return Some(dark);
                }
            }
        }
        if let Some(out) = command_stdout(
            "busctl",
            &[
                "--user",
                "call",
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.Settings",
                "ReadOne",
                "ss",
                "org.freedesktop.appearance",
                "color-scheme",
            ],
        ) {
            if let Some(dark) = parse_portal_color_scheme(&out) {
                return Some(dark);
            }
        }
        None
    }

    /// Read the freedesktop.org `color-scheme` value: 1 is prefer dark, 2 is
    /// prefer light, 0 is no preference. Both gdbus (`(<uint32 1>,)`) and
    /// busctl (`v v u 1`) print the value as the last token.
    fn parse_portal_color_scheme(text: &str) -> Option<bool> {
        let trimmed = text.trim();
        if trimmed.is_empty()
            || trimmed.contains("Error:")
            || trimmed.contains("failed")
            || trimmed.contains("Unknown")
        {
            return None;
        }
        let token = trimmed
            .rsplit(|c: char| {
                c.is_whitespace() || matches!(c, '(' | ')' | ',' | '<' | '>' | '{' | '}')
            })
            .find(|token| !token.is_empty())?;
        match token.parse::<u32>().ok()? {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }

    fn gsettings_color_scheme(schema: &str) -> Option<bool> {
        let out = command_stdout("gsettings", &["get", schema, "color-scheme"])?;
        parse_gsettings_color_scheme(&out)
    }

    fn parse_gsettings_color_scheme(text: &str) -> Option<bool> {
        let value = text.trim().trim_matches(|c| c == '\'' || c == '"');
        match value {
            "prefer-dark" => Some(true),
            "prefer-light" => Some(false),
            _ => None,
        }
    }

    fn gsettings_theme(schema: &str, key: &str) -> Option<bool> {
        let out = command_stdout("gsettings", &["get", schema, key])?;
        parse_theme_output(&out)
    }

    fn parse_theme_output(text: &str) -> Option<bool> {
        let value = text.trim().trim_matches(|c| c == '\'' || c == '"');
        if value.is_empty() {
            None
        } else {
            Some(theme_name_is_dark(value))
        }
    }

    fn theme_name_is_dark(name: &str) -> bool {
        let lower = name
            .trim()
            .trim_matches(|c| c == '\'' || c == '"')
            .to_ascii_lowercase();
        ["dark", "black", "night", "midnight", "inverse"]
            .iter()
            .any(|word| lower.contains(word))
    }

    fn kde_preference() -> Option<bool> {
        let config = user_config_dir()?;
        let globals = std::fs::read_to_string(config.join("kdeglobals")).ok()?;
        if let Some(dark) = parse_kdeglobals(&globals) {
            return Some(dark);
        }
        let name = parse_ini_value(
            &globals,
            |s| s.eq_ignore_ascii_case("General"),
            "ColorScheme",
        )?;
        let file_name = format!("{name}.colors");
        let mut dirs = Vec::new();
        if let Some(data) = user_data_dir() {
            dirs.push(data.join("color-schemes"));
        }
        dirs.push(PathBuf::from("/usr/share/color-schemes"));
        for dir in dirs {
            if let Ok(text) = std::fs::read_to_string(dir.join(&file_name)) {
                if let Some(dark) = parse_kde_colors(&text) {
                    return Some(dark);
                }
            }
        }
        parse_kde_scheme_name(&name)
    }

    fn parse_ini_value(text: &str, section_ok: impl Fn(&str) -> bool, key: &str) -> Option<String> {
        let mut section = String::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            if k.trim().eq_ignore_ascii_case(key) && section_ok(&section) {
                return Some(v.trim().trim_matches(|c| c == '"' || c == '\'').to_string());
            }
        }
        None
    }

    fn parse_kdeglobals(text: &str) -> Option<bool> {
        if let Some(rgb) = parse_ini_value(
            text,
            |s| s.eq_ignore_ascii_case("Colors:Window"),
            "BackgroundNormal",
        ) {
            if let Some(dark) = parse_rgb_luminance(&rgb) {
                return Some(dark);
            }
        }
        let scheme = parse_ini_value(text, |s| s.eq_ignore_ascii_case("General"), "ColorScheme")?;
        parse_kde_scheme_name(&scheme)
    }

    fn parse_kde_colors(text: &str) -> Option<bool> {
        let rgb = parse_ini_value(
            text,
            |s| s.eq_ignore_ascii_case("Colors:Window"),
            "BackgroundNormal",
        )?;
        parse_rgb_luminance(&rgb)
    }

    fn parse_kde_scheme_name(name: &str) -> Option<bool> {
        let lower = name
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        if ["dark", "black", "night", "midnight"]
            .iter()
            .any(|word| lower.contains(word))
        {
            return Some(true);
        }
        if ["light", "white", "day", "bright", "breeze", "oxygen"]
            .iter()
            .any(|word| lower.contains(word))
        {
            return Some(false);
        }
        None
    }

    fn parse_rgb_luminance(value: &str) -> Option<bool> {
        let parts: Vec<u16> = value
            .split(',')
            .map(|part| part.trim().parse::<u16>().ok())
            .collect::<Option<Vec<_>>>()?;
        if parts.len() != 3 || parts.iter().any(|c| *c > 255) {
            return None;
        }
        let luma =
            (299 * u32::from(parts[0]) + 587 * u32::from(parts[1]) + 114 * u32::from(parts[2]))
                / 1000;
        Some(luma < 128)
    }

    fn gtk_settings_files_preference() -> Option<bool> {
        if let Some(config) = user_config_dir() {
            for relative in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
                if let Ok(text) = std::fs::read_to_string(config.join(relative)) {
                    if let Some(dark) = parse_gtk_settings_ini(&text) {
                        return Some(dark);
                    }
                }
            }
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            let gtkrc = PathBuf::from(home).join(".gtkrc-2.0");
            if let Ok(text) = std::fs::read_to_string(gtkrc) {
                if let Some(dark) = parse_gtk_settings_ini(&text) {
                    return Some(dark);
                }
            }
        }
        None
    }

    fn parse_gtk_settings_ini(text: &str) -> Option<bool> {
        if let Some(prefer) = parse_ini_value(text, |_| true, "gtk-application-prefer-dark-theme") {
            if matches!(
                prefer.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            ) {
                return Some(true);
            }
        }
        let theme = parse_ini_value(text, |_| true, "gtk-theme-name")?;
        if theme.trim().is_empty() {
            None
        } else {
            Some(theme_name_is_dark(&theme))
        }
    }

    fn lxqt_preference() -> Option<bool> {
        let config = user_config_dir()?;
        let text = std::fs::read_to_string(config.join("lxqt").join("lxqt.conf")).ok()?;
        let theme = parse_ini_value(&text, |s| s.eq_ignore_ascii_case("General"), "theme")?;
        if theme.trim().is_empty() {
            None
        } else {
            Some(theme_name_is_dark(&theme))
        }
    }

    fn parse_colorfgbg(value: &str) -> Option<bool> {
        let bg = value.split(';').next_back()?.trim().parse::<u32>().ok()?;
        match bg {
            0..=6 | 8 => Some(true),
            7 | 9..=15 => Some(false),
            _ => None,
        }
    }

    fn command_stdout(program: &str, args: &[&str]) -> Option<String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        return None;
                    }
                    let mut output = String::new();
                    if let Some(pipe) = child.stdout.take() {
                        let _ = pipe.take(64 * 1024).read_to_string(&mut output);
                    }
                    return Some(output);
                }
                Ok(None) => {}
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn portal_values_follow_the_color_scheme_contract() {
            assert_eq!(parse_portal_color_scheme("(<uint32 1>,)"), Some(true));
            assert_eq!(parse_portal_color_scheme("(<uint32 2>,)\n"), Some(false));
            assert_eq!(parse_portal_color_scheme("v v u 1"), Some(true));
            assert_eq!(parse_portal_color_scheme("(uint32 2,)"), Some(false));
            assert_eq!(parse_portal_color_scheme("(<uint32 0>,)"), None);
            assert_eq!(
                parse_portal_color_scheme("GDBus.Error: org.freedesktop.DBus.Error.ServiceUnknown"),
                None
            );
        }

        #[test]
        fn gsettings_and_theme_names_map_to_dark_or_light() {
            assert_eq!(parse_gsettings_color_scheme("'prefer-dark'\n"), Some(true));
            assert_eq!(
                parse_gsettings_color_scheme("'prefer-light'\n"),
                Some(false)
            );
            assert_eq!(parse_gsettings_color_scheme("'default'\n"), None);
            assert_eq!(parse_gsettings_color_scheme("'something-else'\n"), None);
            assert_eq!(parse_theme_output("'Adwaita-dark'\n"), Some(true));
            assert_eq!(parse_theme_output("'Yaru'\n"), Some(false));
            assert!(theme_name_is_dark("Adwaita:dark"));
            assert!(theme_name_is_dark("BreezeDark"));
            assert!(!theme_name_is_dark("Adwaita"));
        }

        #[test]
        fn kde_schemes_use_colors_before_names() {
            let light = "[General]\nColorScheme=BreezeDark\n[Colors:Window]\nBackgroundNormal=239,240,241\n";
            assert_eq!(parse_kdeglobals(light), Some(false));
            let dark = "[Colors:Window]\nBackgroundNormal=30,30,30\n";
            assert_eq!(parse_kdeglobals(dark), Some(true));
            assert_eq!(parse_kde_scheme_name("BreezeDark"), Some(true));
            assert_eq!(parse_kde_scheme_name("Breeze"), Some(false));
            assert_eq!(parse_kde_scheme_name("Custom"), None);
            assert_eq!(
                parse_kde_colors("[Colors:Window]\nBackgroundNormal=17,17,27\n"),
                Some(true)
            );
        }

        #[test]
        fn gtk_settings_read_the_dark_flag_then_the_theme_name() {
            assert_eq!(
                parse_gtk_settings_ini("[Settings]\ngtk-application-prefer-dark-theme=1\n"),
                Some(true)
            );
            assert_eq!(
                parse_gtk_settings_ini("[Settings]\ngtk-theme-name=Adwaita-dark\n"),
                Some(true)
            );
            assert_eq!(
                parse_gtk_settings_ini("[Settings]\ngtk-theme-name=Adwaita\n"),
                Some(false)
            );
            assert_eq!(
                parse_gtk_settings_ini("gtk-theme-name=\"Yaru\"\n"),
                Some(false)
            );
            assert_eq!(parse_gtk_settings_ini(""), None);
        }

        #[test]
        fn terminal_background_is_the_last_hint() {
            assert_eq!(parse_colorfgbg("15;0"), Some(true));
            assert_eq!(parse_colorfgbg("0;15"), Some(false));
            assert_eq!(parse_colorfgbg("7;7"), Some(false));
            assert_eq!(parse_colorfgbg("not-a-color"), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_scheme_is_xion() {
        assert_eq!(Scheme::default(), Scheme::Xion);
    }

    #[test]
    fn the_xion_scheme_uses_the_site_tokens() {
        let p = Scheme::Xion.palette();
        assert_eq!(p.bg, Color32::from_rgb(0x05, 0x06, 0x07));
        assert_eq!(p.panel, Color32::from_rgb(0x0A, 0x0B, 0x0D));
        assert_eq!(p.surface, Color32::from_rgb(0x0C, 0x0E, 0x11));
        assert_eq!(p.panel_hi, Color32::from_rgb(0x10, 0x13, 0x18));
        assert_eq!(p.ink, Color32::from_rgb(0xEC, 0xED, 0xEF));
        assert_eq!(p.body, Color32::from_rgb(0xBD, 0xC3, 0xCC));
        assert_eq!(p.muted, Color32::from_rgb(0x8B, 0x90, 0x99));
        assert_eq!(p.accent, Color32::from_rgb(0x3F, 0x80, 0xFF));
        assert_eq!(p.accent_hover, Color32::from_rgb(0x4D, 0x8A, 0xFF));
        assert_eq!(p.accent_hi, Color32::from_rgb(0x79, 0xA8, 0xFF));
        assert_eq!(p.line, white(0.07));
        assert_eq!(p.line_strong, white(0.14));
    }

    #[test]
    fn arcade_is_its_own_palette_with_the_grid() {
        let (x, a) = (Scheme::Xion.palette(), Scheme::Arcade.palette());
        assert_ne!(x.accent, a.accent);
        assert_ne!(x.bg, a.bg);
        assert!(a.grid && !x.grid);
    }

    #[test]
    fn an_old_emblem_setting_loads_as_fe() {
        let s: Scheme = serde_json::from_str("\"emblem\"").unwrap();
        assert_eq!(s, Scheme::Fe);
    }

    #[test]
    fn a_missing_preference_falls_back_to_light() {
        assert_eq!(scheme_for_preference(None), Scheme::Light);
        assert_eq!(scheme_for_preference(Some(false)), Scheme::Light);
        assert_eq!(scheme_for_preference(Some(true)), Scheme::Xion);
        assert_eq!(
            resolve_scheme(true, Scheme::Frost, Some(true)),
            Scheme::Xion
        );
        assert_eq!(resolve_scheme(true, Scheme::Frost, None), Scheme::Light);
        assert_eq!(
            resolve_scheme(false, Scheme::Frost, Some(false)),
            Scheme::Frost
        );
    }

    #[test]
    fn the_light_scheme_is_bright_with_readable_text() {
        let p = Scheme::Light.palette();
        assert!(p.is_light());
        for s in Scheme::ALL.iter().filter(|s| **s != Scheme::Light) {
            assert!(!s.palette().is_light(), "{} should stay dark", s.label());
        }
        let luma = |c: Color32| {
            (u32::from(c.r()) * 299 + u32::from(c.g()) * 587 + u32::from(c.b()) * 114) / 1000
        };
        assert!(
            luma(p.bg) > 220,
            "the light page background should be bright"
        );
        assert!(luma(p.ink) < 40, "the light scheme needs dark ink");
        assert!(
            luma(p.bg) - luma(p.ink) > 180,
            "text must contrast with the page"
        );
        assert_eq!(Scheme::Light.label(), "Light");
    }

    #[test]
    fn every_dark_scheme_has_its_own_colourway_and_light_uses_the_master() {
        let mut seen = std::collections::HashSet::new();
        for s in Scheme::ALL.iter().filter(|s| **s != Scheme::Light) {
            assert!(
                seen.insert(s.palette().logo),
                "{} reuses another scheme's artwork",
                s.label()
            );
        }
        let light = Scheme::Light.palette();
        assert_eq!(
            light.logo,
            crate::logo::LOGO_XION,
            "the Light (white) scheme draws the primary logo-xion.png wordmark"
        );
    }

    /// FE has to read as its own theme: royal blue over darker blues, gold as
    /// the second accent, and the rail's blue wash. XiØN keeps a plain rail.
    #[test]
    fn fe_is_royal_blue_and_gold_over_a_washed_rail() {
        let fe = Scheme::Fe.palette();
        let x = Scheme::Xion.palette();
        assert!(
            fe.bg.b() > fe.bg.r() + 8 && fe.bg.b() > fe.bg.g() + 4,
            "FE's background should be blue"
        );
        assert!(
            fe.accent.b() > fe.accent.r() + 40,
            "FE's accent should be royal blue"
        );
        assert!(
            fe.accent_hi.r() > fe.accent_hi.b() + 40,
            "FE's highlight should be gold"
        );
        assert!(
            fe.ink.r() > 240 && fe.ink.g() > 240 && fe.ink.b() > 250,
            "FE's text should be white"
        );
        assert!(fe.nav_glow.a() > 60, "the FE rail should glow");
        assert_eq!(x.nav_glow.a(), 0, "XiØN's rail stays plain");
        assert_ne!(fe.bg, x.bg);
        assert_ne!(fe.panel, x.panel);
    }

    fn relative_luminance(c: Color32) -> f64 {
        let channel = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn recomplauncher_is_navy_turquoise_and_blue_with_readable_controls() {
        let p = Scheme::RecompLauncher.palette();
        assert_eq!(Scheme::RecompLauncher.label(), "RecompLauncher");
        assert!(!p.is_light(), "RecompLauncher is a dark scheme");
        assert!(p.bg.b() > p.bg.r() && p.bg.b() > p.bg.g());
        assert!(p.accent.g() > p.accent.r() && p.accent.b() > p.accent.r());
        assert!(p.accent_end.b() > p.accent_end.r());
        let (top, bottom) = p
            .primary_gradient()
            .expect("primary actions use the turquoise-to-blue gradient");
        assert_eq!((top, bottom), (p.accent, p.accent_end));
        for bg in [p.bg, p.panel, p.surface, p.panel_hi] {
            assert!(contrast(p.ink, bg) >= 7.0, "ink contrast on {bg:?}");
            assert!(contrast(p.body, bg) >= 4.5, "body contrast on {bg:?}");
        }
        for bg in [p.bg, p.surface, p.panel_hi] {
            assert!(contrast(p.muted, bg) >= 4.5, "muted contrast on {bg:?}");
        }
        assert!(contrast(p.on_accent, top) >= 4.5);
        assert!(contrast(p.on_accent, bottom) >= 4.5);
        for status in [p.ok, p.warn, p.bad] {
            assert!(contrast(status, p.surface) >= 4.5);
        }
        assert_ne!(p.ok, p.warn);
        assert_ne!(p.warn, p.bad);
        for s in Scheme::ALL.iter().filter(|s| **s != Scheme::RecompLauncher) {
            assert!(
                s.palette().primary_gradient().is_none(),
                "{} keeps its flat primary fill",
                s.label()
            );
        }
    }

    #[test]
    fn every_scheme_separates_its_surfaces_and_text() {
        for s in Scheme::ALL {
            let p = s.palette();
            assert_ne!(p.bg, p.surface, "{}", s.label());
            assert_ne!(p.ink, p.body, "{}", s.label());
            assert_ne!(p.accent, p.accent_hi, "{}", s.label());
        }
    }

    #[test]
    fn schemes_round_trip_through_the_config() {
        for s in Scheme::ALL {
            let back: Scheme = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(back, s);
        }
    }
}
