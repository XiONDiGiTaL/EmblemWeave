//! Launcher typography: bundled free fonts, system font selection and the
//! automatic Unicode fallback chain.
//!
//! Latin text uses the selected interface face (Noto Sans by default, or
//! Nunito with Baloo 2 headings when chosen). A separate Unicode fallback
//! choice (Noto Sans CJK by default, bundled) is tried after the selected face;
//! after it come bundled Noto Sans CJK (regional face by UI language), bundled
//! Noto Sans, Noto Sans Symbols 2 and Noto Emoji, then the egui built-in faces.
//! Eframe's system font provider adds
//! fonts on demand for scripts no bundled face covers (Arabic, Indic, …). That
//! provider is backed by fontique and the platform's own font backend
//! (DirectWrite on Windows, CoreText on macOS, Fontconfig on Linux), so it does
//! not depend on hard-coded font paths or on the user editing Fontconfig. The
//! installed system families are enumerated once when the cached catalog is
//! built, so the picker can offer them without scanning the fonts again.
//!
//! Warnings are deliberately absent from normal operation: a missing optional
//! font falls back to Noto Sans and the fallback chain without breaking the UI.

use eframe::egui::epaint::text::{FontDefinitions, FontFamily};
use eframe::egui::FontId;
use fontique::{
    Attributes, Collection, CollectionOptions, FontStyle, FontWeight, FontWidth, GenericFamily,
    QueryFamily, QueryFont, SourceCache, SourceCacheOptions,
};
use serde::{Deserialize, Serialize};
use skrifa::string::StringId;
use skrifa::MetadataProvider;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const DEFAULT_UI_FONT: &str = "noto_sans";
pub const DEFAULT_FALLBACK_FONT: &str = "fallback_noto_sans_cjk";
pub const DEFAULT_MONO_FONT: &str = "hack";
pub const DEFAULT_FONT_SIZE: f32 = 14.5;
pub const DEFAULT_UI_SCALE: f32 = 1.0;
pub const MIN_FONT_SIZE: f32 = 12.0;
pub const MAX_FONT_SIZE: f32 = 18.0;
pub const MIN_UI_SCALE: f32 = 0.85;
pub const MAX_UI_SCALE: f32 = 1.4;

/// Persisted font preferences. Unknown or missing font IDs are kept as written
/// so a config copied from another machine still remembers the choice; the
/// build falls back safely until that font is installed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSettings {
    /// Interface (proportional) font choice ID.
    pub ui_font: String,
    /// Preferred Unicode fallback choice ID. The automatic chain stays active
    /// after it, so choosing a fallback never removes coverage.
    pub fallback_font: String,
    /// Technical/monospace font choice ID.
    pub mono_font: String,
    /// Base interface font size in points (12–18, default 14.5).
    pub size: f32,
    /// Whole-interface text and layout scale (85–140 %, default 100 %).
    pub scale: f32,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            ui_font: DEFAULT_UI_FONT.to_owned(),
            fallback_font: DEFAULT_FALLBACK_FONT.to_owned(),
            mono_font: DEFAULT_MONO_FONT.to_owned(),
            size: DEFAULT_FONT_SIZE,
            scale: DEFAULT_UI_SCALE,
        }
    }
}

impl FontSettings {
    /// Clamp numeric values and replace empty/NaN values with defaults.
    pub fn normalize(&mut self) {
        self.ui_font = self.ui_font.trim().to_owned();
        self.fallback_font = self.fallback_font.trim().to_owned();
        self.mono_font = self.mono_font.trim().to_owned();
        if self.ui_font.is_empty() {
            self.ui_font = DEFAULT_UI_FONT.to_owned();
        }
        if self.fallback_font.is_empty() {
            self.fallback_font = DEFAULT_FALLBACK_FONT.to_owned();
        }
        if self.mono_font.is_empty() {
            self.mono_font = DEFAULT_MONO_FONT.to_owned();
        }
        if !self.size.is_finite() {
            self.size = DEFAULT_FONT_SIZE;
        }
        self.size = self.size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if !self.scale.is_finite() {
            self.scale = DEFAULT_UI_SCALE;
        }
        self.scale = self.scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn size_factor(&self) -> f32 {
        let size = if self.size.is_finite() {
            self.size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            DEFAULT_FONT_SIZE
        };
        size / DEFAULT_FONT_SIZE
    }
}

// ---- bundled fonts ---------------------------------------------------------

const BALOO_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Baloo2-600.ttf");
const BALOO_BOLD: &[u8] = include_bytes!("../assets/fonts/Baloo2-700.ttf");
const NUNITO: &[u8] = include_bytes!("../assets/fonts/Nunito-400.ttf");
const NUNITO_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Nunito-600.ttf");
const NUNITO_BOLD: &[u8] = include_bytes!("../assets/fonts/Nunito-700.ttf");
const INTER: &[u8] = include_bytes!("../assets/fonts/Inter.ttf");
const OPEN_SANS: &[u8] = include_bytes!("../assets/fonts/OpenSans.ttf");
const ATKINSON: &[u8] = include_bytes!("../assets/fonts/AtkinsonHyperlegible-Regular.ttf");
const NOTO_SANS: &[u8] = include_bytes!("../assets/fonts/NotoSans.ttf");
const NOTO_SYMBOLS2: &[u8] = include_bytes!("../assets/fonts/NotoSansSymbols2-Regular.ttf");
const NOTO_EMOJI: &[u8] = include_bytes!("../assets/fonts/NotoEmoji.ttf");
const NOTO_CJK: &[u8] = include_bytes!("../assets/fonts/NotoSansCJK-Regular.ttc");
const JETBRAINS_MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

// ---- choices ---------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontCategory {
    General,
    Unicode,
    Monospace,
    System,
}

impl FontCategory {
    pub fn label(self) -> &'static str {
        match self {
            FontCategory::General => "General interface fonts",
            FontCategory::Unicode => "Unicode and multilingual fonts",
            FontCategory::Monospace => "Monospace fonts",
            FontCategory::System => "Installed system fonts",
        }
    }
}

/// Prefix for a font discovered through the platform font backend. The rest
/// of the ID is the family name, so a saved choice survives a restart.
pub const SYSTEM_FONT_PREFIX: &str = "system:";

fn system_family_name(id: &str) -> Option<&str> {
    id.strip_prefix(SYSTEM_FONT_PREFIX)
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

#[derive(Debug, Clone, Copy)]
pub struct FontChoice {
    pub id: &'static str,
    pub label: &'static str,
    pub category: FontCategory,
    pub detail: &'static str,
    pub bundled: bool,
    /// Font family names to query through fontique, in priority order.
    pub families: &'static [&'static str],
    /// Generic family used when `families` is empty.
    pub generic: Option<GenericFamily>,
}

const fn ui_choice(
    id: &'static str,
    label: &'static str,
    category: FontCategory,
    detail: &'static str,
    bundled: bool,
    families: &'static [&'static str],
) -> FontChoice {
    FontChoice {
        id,
        label,
        category,
        detail,
        bundled,
        families,
        generic: None,
    }
}

const fn generic_choice(
    id: &'static str,
    label: &'static str,
    category: FontCategory,
    detail: &'static str,
    generic: GenericFamily,
) -> FontChoice {
    FontChoice {
        id,
        label,
        category,
        detail,
        bundled: false,
        families: &[],
        generic: Some(generic),
    }
}

pub const UI_FONTS: &[FontChoice] = &[
    ui_choice(
        "nunito",
        "Nunito (bundled)",
        FontCategory::General,
        "The default rounded interface face, with Baloo 2 headings. Latin. SIL OFL 1.1.",
        true,
        &[],
    ),
    ui_choice(
        "inter",
        "Inter (bundled)",
        FontCategory::General,
        "Neutral interface sans with Latin, Greek and Cyrillic coverage. SIL OFL 1.1.",
        true,
        &[],
    ),
    ui_choice(
        "atkinson",
        "Atkinson Hyperlegible (bundled)",
        FontCategory::General,
        "High-legibility letterforms for low vision. Latin. SIL OFL 1.1.",
        true,
        &[],
    ),
    ui_choice(
        "open_sans",
        "Open Sans (bundled)",
        FontCategory::General,
        "Humanist sans for long reading. SIL OFL 1.1.",
        true,
        &[],
    ),
    generic_choice(
        "system",
        "System default",
        FontCategory::General,
        "The desktop's own interface font (Segoe UI, SF Pro, Cantarell, Adwaita or the Fontconfig default).",
        GenericFamily::SystemUi,
    ),
    ui_choice(
        "roboto",
        "Roboto (system)",
        FontCategory::General,
        "System-installed Roboto. Automatic fallback covers missing scripts.",
        false,
        &["Roboto", "Roboto Flex", "Roboto Condensed"],
    ),
    ui_choice(
        "ubuntu",
        "Ubuntu (system)",
        FontCategory::General,
        "System-installed Ubuntu. Automatic fallback covers missing scripts.",
        false,
        &["Ubuntu", "Ubuntu Sans"],
    ),
    ui_choice(
        "source_sans",
        "Source Sans 3 (system)",
        FontCategory::General,
        "System-installed Source Sans 3. Automatic fallback covers missing scripts.",
        false,
        &["Source Sans 3", "Source Sans Pro", "Source Sans"],
    ),
    ui_choice(
        "liberation_sans",
        "Liberation Sans (system)",
        FontCategory::General,
        "System-installed Liberation Sans (Arial-metric). Automatic fallback stays active.",
        false,
        &["Liberation Sans"],
    ),
    ui_choice(
        "noto_sans",
        "Noto Sans (bundled)",
        FontCategory::Unicode,
        "Broad Latin, Greek and Cyrillic coverage. SIL OFL 1.1.",
        true,
        &[],
    ),
    ui_choice(
        "noto_sans_cjk",
        "Noto Sans CJK (bundled)",
        FontCategory::Unicode,
        "Korean Hangul, Japanese kana and kanji, and Simplified/Traditional Chinese. Bundled for offline use. SIL OFL 1.1.",
        true,
        &[],
    ),
    ui_choice(
        "dejavu_sans",
        "DejaVu Sans (system)",
        FontCategory::Unicode,
        "Wide symbol and script coverage where installed. Automatic fallback stays active.",
        false,
        &["DejaVu Sans"],
    ),
];

/// A preferred Unicode fallback choice, separate from the interface font.
/// The fixed Noto Sans CJK, Noto Sans Symbols 2 and Noto Emoji chain stays
/// active after whichever choice is selected.
#[derive(Debug, Clone, Copy)]
pub struct FallbackChoice {
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub bundled: bool,
    pub families: &'static [&'static str],
}

pub const FALLBACK_FONTS: &[FallbackChoice] = &[
    FallbackChoice {
        id: "fallback_noto_sans_cjk",
        label: "Noto Sans CJK (bundled)",
        detail: "Korean Hangul, Japanese kana and kanji, and Simplified/Traditional Chinese. SIL OFL 1.1.",
        bundled: true,
        families: &[],
    },
    FallbackChoice {
        id: "fallback_noto_sans",
        label: "Noto Sans (bundled)",
        detail: "Extended Latin, Greek and Cyrillic coverage. SIL OFL 1.1.",
        bundled: true,
        families: &[],
    },
    FallbackChoice {
        id: "fallback_dejavu_sans",
        label: "DejaVu Sans (system)",
        detail: "Wide symbol and script coverage where installed.",
        bundled: false,
        families: &["DejaVu Sans"],
    },
    FallbackChoice {
        id: "fallback_system",
        label: "System fonts",
        detail: "The desktop's own fallback fonts through the platform font backend (Fontconfig on Linux, DirectWrite on Windows).",
        bundled: false,
        families: &[],
    },
];

pub const MONO_FONTS: &[FontChoice] = &[
    ui_choice(
        "hack",
        "Hack (bundled with egui)",
        FontCategory::Monospace,
        "The default technical monospace face. Falls back for CJK and symbols.",
        true,
        &[],
    ),
    ui_choice(
        "jetbrains_mono",
        "JetBrains Mono (bundled)",
        FontCategory::Monospace,
        "Clear coding font with distinct letterforms. SIL OFL 1.1.",
        true,
        &[],
    ),
    generic_choice(
        "system_mono",
        "System monospace",
        FontCategory::Monospace,
        "The desktop's monospace font through the platform font backend.",
        GenericFamily::Monospace,
    ),
    ui_choice(
        "noto_sans_mono",
        "Noto Sans Mono (system)",
        FontCategory::Monospace,
        "System-installed Noto Sans Mono. Automatic fallback covers missing scripts.",
        false,
        &["Noto Sans Mono"],
    ),
    ui_choice(
        "dejavu_sans_mono",
        "DejaVu Sans Mono (system)",
        FontCategory::Monospace,
        "System-installed DejaVu Sans Mono. Automatic fallback stays active.",
        false,
        &["DejaVu Sans Mono"],
    ),
    ui_choice(
        "liberation_mono",
        "Liberation Mono (system)",
        FontCategory::Monospace,
        "System-installed Liberation Mono. Automatic fallback stays active.",
        false,
        &["Liberation Mono"],
    ),
    ui_choice(
        "adwaita_mono",
        "Adwaita Mono (system)",
        FontCategory::Monospace,
        "System-installed Adwaita Mono. Automatic fallback stays active.",
        false,
        &["Adwaita Mono"],
    ),
];

/// One choice as shown in Appearance, including imported fonts and whether it
/// is actually installed on this machine.
#[derive(Debug, Clone)]
pub struct FontOption {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub category: FontCategory,
    pub bundled: bool,
    pub custom: bool,
    pub available: bool,
}

/// Text shown in the Appearance preview and exercised by the coverage tests.
/// Every entry is real Unicode text rendered through the live font stack.
pub const PREVIEW_LINES: &[(&str, &str)] = &[
    (
        "English",
        "EmblemWeave — The quick brown fox jumps over 13 lazy dogs.",
    ),
    (
        "Accented Latin and Turkish",
        "Àéîõü Çağrı ğĞ şŞ ıİ öÖ üÜ çÇ Ññ Åå Ææ Øø",
    ),
    (
        "Korean",
        "한국어 글꼴: 엠블렘위브 한글 자모 ㄱㄴㄷㄹㅁㅂㅅㅇㅈ",
    ),
    (
        "Japanese",
        "日本語: ひらがな カタカナ 漢字 エンブレムウィーブ",
    ),
    ("Chinese", "简体與繁體中文: 徽纹织机 字体预览 龍鳳 遊戲"),
    (
        "Greek and Cyrillic",
        "Ελληνικά γράμματα · Русский текст · Кириллица",
    ),
    (
        "Mathematical and technical symbols",
        "∑ ∫ √ ∞ ≠ ≤ ≥ → ← ↗ ✓ ★ ♥ ⚙ … € £ ¥ © ® ™",
    ),
    ("Emoji", "🎮 ✨ 🔧 📦"),
];

// ---- catalog ---------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CustomFont {
    pub id: String,
    pub family: String,
    pub path: PathBuf,
}

struct CatalogInner {
    collection: Collection,
    source: SourceCache,
}

impl CatalogInner {
    fn query_font(
        &mut self,
        families: &[&str],
        generic: Option<GenericFamily>,
        weight: f32,
    ) -> Option<QueryFont> {
        let mut query = self.collection.query(&mut self.source);
        let mut query_families = Vec::new();
        if !families.is_empty() {
            query_families.extend(families.iter().copied().map(QueryFamily::Named));
        }
        if let Some(generic) = generic {
            query_families.push(QueryFamily::Generic(generic));
        }
        query.set_families(query_families);
        query.set_attributes(Attributes {
            width: FontWidth::NORMAL,
            style: FontStyle::Normal,
            weight: FontWeight::new(weight),
        });
        query.first_available_font()
    }

    fn has_family(&mut self, families: &[&str]) -> bool {
        families
            .iter()
            .any(|f| self.collection.family_id(f).is_some())
    }

    fn has_generic(&mut self, generic: GenericFamily) -> bool {
        self.collection.generic_families(generic).next().is_some()
    }
}

pub struct FontCatalog {
    inner: Mutex<CatalogInner>,
    custom: Vec<CustomFont>,
    /// Locally installed families discovered once at catalog load. Fixed
    /// preset families are left out because they already have their own
    /// entries, and the list is sorted by family name for a stable picker.
    system: Vec<String>,
}

impl FontCatalog {
    fn load_from(app_dir: Option<&Path>, system_fonts: bool) -> Self {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts,
        });
        let system = if system_fonts {
            let presets: HashSet<String> = UI_FONTS
                .iter()
                .flat_map(|choice| choice.families.iter().copied())
                .chain(
                    MONO_FONTS
                        .iter()
                        .flat_map(|choice| choice.families.iter().copied()),
                )
                .chain(
                    FALLBACK_FONTS
                        .iter()
                        .flat_map(|choice| choice.families.iter().copied()),
                )
                .map(|family| family.trim().to_ascii_lowercase())
                .collect();
            let mut names: Vec<String> = collection
                .family_names()
                .map(str::trim)
                .filter(|name| !name.is_empty() && !presets.contains(&name.to_ascii_lowercase()))
                .map(str::to_owned)
                .collect();
            names.sort_by_key(|name| name.to_ascii_lowercase());
            names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
            names
        } else {
            Vec::new()
        };
        let mut custom = Vec::new();
        if let Some(dir) = app_dir {
            if dir.is_dir() {
                collection.load_fonts_from_paths(std::iter::once(dir));
                custom = scan_custom_dir(dir);
            }
        }
        Self {
            inner: Mutex::new(CatalogInner {
                collection,
                source: SourceCache::new(SourceCacheOptions::default()),
            }),
            custom,
            system,
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, CatalogInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn custom_by_id(&self, id: &str) -> Option<&CustomFont> {
        self.custom.iter().find(|c| c.id == id)
    }

    /// The font families to query for an optional system choice, in priority
    /// order. Bundled and custom faces are loaded before this is used.
    fn families_for_choice(&self, choice: &FontChoice) -> Vec<&str> {
        if let Some(custom) = self.custom_by_id(choice.id) {
            return vec![custom.family.as_str()];
        }
        choice.families.to_vec()
    }

    /// Is an interface or monospace choice installed and usable? Bundled fonts
    /// are always available. Unicode fallback choices use
    /// [`Self::is_fallback_available`] instead.
    pub fn is_available(&self, id: &str, _language: crate::i18n::Language) -> bool {
        if let Some(choice) = UI_FONTS.iter().chain(MONO_FONTS).find(|c| c.id == id) {
            if choice.bundled {
                return true;
            }
            let mut inner = self.inner();
            if let Some(custom) = self.custom_by_id(id) {
                return inner.has_family(&[custom.family.as_str()]);
            }
            let families = self.families_for_choice(choice);
            if !families.is_empty() {
                return inner.has_family(&families);
            }
            return choice.generic.is_some_and(|g| inner.has_generic(g));
        }
        if let Some(custom) = self.custom_by_id(id) {
            return self.inner().has_family(&[custom.family.as_str()]);
        }
        if let Some(family) = system_family_name(id) {
            return self.inner().has_family(&[family]);
        }
        false
    }

    /// Is a Unicode fallback choice usable here? System choices may be absent;
    /// the bundled chain still covers missing glyphs when one is missing.
    pub fn is_fallback_available(&self, id: &str, _language: crate::i18n::Language) -> bool {
        if let Some(family) = system_family_name(id) {
            return self.inner().has_family(&[family]);
        }
        let Some(choice) = FALLBACK_FONTS.iter().find(|c| c.id == id) else {
            return false;
        };
        if choice.bundled {
            return true;
        }
        let mut inner = self.inner();
        if choice.id == "fallback_system" {
            return inner.has_generic(GenericFamily::SystemUi)
                || inner.has_generic(GenericFamily::SansSerif);
        }
        if !choice.families.is_empty() {
            return inner.has_family(choice.families);
        }
        false
    }

    pub fn label_for(&self, id: &str) -> String {
        if let Some(choice) = FALLBACK_FONTS.iter().find(|c| c.id == id) {
            return choice.label.to_owned();
        }
        if let Some(choice) = UI_FONTS.iter().chain(MONO_FONTS).find(|c| c.id == id) {
            return choice.label.to_owned();
        }
        if let Some(custom) = self.custom_by_id(id) {
            return format!("{} (imported)", custom.family);
        }
        if let Some(family) = system_family_name(id) {
            return if self.inner().has_family(&[family]) {
                format!("{family} (system)")
            } else {
                format!("{family} (not installed)")
            };
        }
        format!("{id} (not installed)")
    }

    /// Choices for the interface font picker, grouped by category.
    pub fn ui_options(&self, language: crate::i18n::Language) -> Vec<FontOption> {
        let mut options: Vec<FontOption> = UI_FONTS
            .iter()
            .map(|choice| FontOption {
                id: choice.id.to_owned(),
                label: choice.label.to_owned(),
                detail: choice.detail.to_owned(),
                category: choice.category,
                bundled: choice.bundled,
                custom: false,
                available: self.is_available(choice.id, language),
            })
            .collect();
        for custom in &self.custom {
            options.push(FontOption {
                id: custom.id.clone(),
                label: format!("{} (imported)", custom.family),
                detail: "Local font file stored in the launcher's fonts folder.".to_owned(),
                category: FontCategory::General,
                bundled: false,
                custom: true,
                available: self.is_available(&custom.id, language),
            });
        }
        for family in &self.system {
            options.push(FontOption {
                id: format!("{SYSTEM_FONT_PREFIX}{family}"),
                label: family.clone(),
                detail: "Installed system font, discovered through the platform font backend. Missing glyphs use the automatic fallback chain.".to_owned(),
                category: FontCategory::System,
                bundled: false,
                custom: false,
                available: true,
            });
        }
        options
    }

    pub fn mono_options(&self, language: crate::i18n::Language) -> Vec<FontOption> {
        MONO_FONTS
            .iter()
            .map(|choice| FontOption {
                id: choice.id.to_owned(),
                label: choice.label.to_owned(),
                detail: choice.detail.to_owned(),
                category: choice.category,
                bundled: choice.bundled,
                custom: false,
                available: self.is_available(choice.id, language),
            })
            .collect()
    }

    /// Choices for the separate Unicode fallback picker: bundled/system
    /// presets first, then installed system families in the System category.
    pub fn fallback_options(&self, language: crate::i18n::Language) -> Vec<FontOption> {
        let mut options: Vec<FontOption> = FALLBACK_FONTS
            .iter()
            .map(|choice| FontOption {
                id: choice.id.to_owned(),
                label: choice.label.to_owned(),
                detail: choice.detail.to_owned(),
                category: FontCategory::Unicode,
                bundled: choice.bundled,
                custom: false,
                available: self.is_fallback_available(choice.id, language),
            })
            .collect();
        for family in &self.system {
            options.push(FontOption {
                id: format!("{SYSTEM_FONT_PREFIX}{family}"),
                label: family.clone(),
                detail: "Installed system font used for missing glyphs first; the automatic fallback chain stays active.".to_owned(),
                category: FontCategory::System,
                bundled: false,
                custom: false,
                available: self.is_fallback_available(
                    &format!("{SYSTEM_FONT_PREFIX}{family}"),
                    language,
                ),
            });
        }
        options
    }

    fn bundled_loaded(id: &str) -> Option<LoadedFamily> {
        let family = |body: &str, semibold: &str, bold: &str| LoadedFamily {
            body: body.to_owned(),
            semibold: semibold.to_owned(),
            bold: bold.to_owned(),
            display_semibold: semibold.to_owned(),
            display_bold: bold.to_owned(),
        };
        match id {
            "nunito" => Some(LoadedFamily {
                body: "nunito".to_owned(),
                semibold: "nunito_semibold".to_owned(),
                bold: "nunito_bold".to_owned(),
                display_semibold: "baloo_semibold".to_owned(),
                display_bold: "baloo_bold".to_owned(),
            }),
            "inter" => Some(family("inter", "inter_semibold", "inter_bold")),
            "open_sans" => Some(family("open_sans", "open_sans_semibold", "open_sans_bold")),
            "noto_sans" => Some(family("noto_sans", "noto_sans_semibold", "noto_sans_bold")),
            "atkinson" => Some(family("atkinson", "atkinson", "atkinson")),
            "hack" => Some(family("Hack", "Hack", "Hack")),
            "jetbrains_mono" => Some(family("jetbrains_mono", "jetbrains_mono", "jetbrains_mono")),
            _ => None,
        }
    }

    fn default_ui_font() -> LoadedFamily {
        Self::bundled_loaded(DEFAULT_UI_FONT).expect("bundled default font")
    }

    fn default_hack() -> LoadedFamily {
        Self::bundled_loaded("hack").expect("bundled default mono font")
    }

    /// The bundled Noto Sans CJK face for the current script order. All faces
    /// in the collection share the CJK repertoire; the region face gives Han
    /// characters the preferred shapes for the active UI language.
    fn cjk_face(language: crate::i18n::Language, mono: bool) -> (&'static str, u32) {
        use crate::i18n::Language;
        match (language, mono) {
            (Language::Chinese, false) => ("noto_cjk_sc", 2),
            (Language::Japanese, false) => ("noto_cjk_jp", 0),
            (_, false) => ("noto_cjk_kr", 1),
            (Language::Chinese, true) => ("noto_cjk_mono_sc", 7),
            (Language::Japanese, true) => ("noto_cjk_mono_jp", 5),
            (_, true) => ("noto_cjk_mono_kr", 6),
        }
    }

    fn ensure_bundled_cjk(
        fonts: &mut FontDefinitions,
        language: crate::i18n::Language,
        mono: bool,
    ) -> String {
        let (key, index) = Self::cjk_face(language, mono);
        if !fonts.font_data.contains_key(key) {
            add_bundled_index(fonts, key, NOTO_CJK, index, None);
        }
        key.to_owned()
    }

    fn load_fallback(
        &self,
        inner: &mut CatalogInner,
        fonts: &mut FontDefinitions,
        id: &str,
        mono: bool,
    ) -> Option<String> {
        if let Some(family) = system_family_name(id) {
            return Self::insert_system_family(inner, fonts, id, &[family], None)
                .map(|loaded| loaded.body);
        }
        match id {
            "fallback_noto_sans" => Some("noto_sans".to_owned()),
            "fallback_dejavu_sans" => Self::insert_system_family(
                inner,
                fonts,
                "fallback_dejavu_sans",
                &["DejaVu Sans"],
                None,
            )
            .map(|loaded| loaded.body),
            "fallback_system" if mono => Self::insert_system_family(
                inner,
                fonts,
                "fallback_system_mono",
                &[],
                Some(GenericFamily::Monospace),
            )
            .map(|loaded| loaded.body),
            "fallback_system" => Self::insert_system_family(
                inner,
                fonts,
                "fallback_system",
                &[],
                Some(GenericFamily::SystemUi),
            )
            .or_else(|| {
                Self::insert_system_family(
                    inner,
                    fonts,
                    "fallback_system",
                    &[],
                    Some(GenericFamily::SansSerif),
                )
            })
            .map(|loaded| loaded.body),
            _ => None,
        }
    }

    fn insert_system_family(
        inner: &mut CatalogInner,
        fonts: &mut FontDefinitions,
        id: &str,
        families: &[&str],
        generic: Option<GenericFamily>,
    ) -> Option<LoadedFamily> {
        let mut add = |fonts: &mut FontDefinitions, weight: f32| -> Option<String> {
            let font = inner.query_font(families, generic, weight)?;
            let key = format!("font:{id}:{}", weight as u32);
            insert_query_font(fonts, &key, font);
            Some(key)
        };
        let body = add(fonts, 400.0)?;
        let semibold = add(fonts, 600.0).unwrap_or_else(|| body.clone());
        let bold = add(fonts, 700.0).unwrap_or_else(|| semibold.clone());
        Some(LoadedFamily {
            body,
            semibold: semibold.clone(),
            bold: bold.clone(),
            display_semibold: semibold,
            display_bold: bold,
        })
    }

    fn load_choice(
        &self,
        inner: &mut CatalogInner,
        fonts: &mut FontDefinitions,
        id: &str,
        language: crate::i18n::Language,
        mono: bool,
    ) -> Option<LoadedFamily> {
        if let Some(family) = system_family_name(id) {
            return Self::insert_system_family(inner, fonts, id, &[family], None);
        }
        if id == "noto_sans_cjk" {
            let key = Self::ensure_bundled_cjk(fonts, language, mono);
            return Some(LoadedFamily {
                body: key.clone(),
                semibold: key.clone(),
                bold: key.clone(),
                display_semibold: key.clone(),
                display_bold: key,
            });
        }
        if let Some(loaded) = Self::bundled_loaded(id) {
            return Some(loaded);
        }
        if let Some(choice) = UI_FONTS
            .iter()
            .chain(MONO_FONTS)
            .find(|c| c.id == id && !c.bundled)
        {
            if let Some(custom) = self.custom_by_id(id) {
                return Self::insert_system_family(
                    inner,
                    fonts,
                    id,
                    &[custom.family.as_str()],
                    None,
                );
            }
            if id == "system" {
                return Self::insert_system_family(
                    inner,
                    fonts,
                    id,
                    &[],
                    Some(GenericFamily::SystemUi),
                )
                .or_else(|| {
                    Self::insert_system_family(
                        inner,
                        fonts,
                        id,
                        &[],
                        Some(GenericFamily::SansSerif),
                    )
                });
            }
            if id == "system_mono" || (mono && choice.generic == Some(GenericFamily::Monospace)) {
                return Self::insert_system_family(
                    inner,
                    fonts,
                    id,
                    &[],
                    Some(GenericFamily::Monospace),
                );
            }
            let families = self.families_for_choice(choice);
            return Self::insert_system_family(inner, fonts, id, &families, choice.generic);
        }
        if let Some(custom) = self.custom_by_id(id) {
            return Self::insert_system_family(inner, fonts, id, &[custom.family.as_str()], None);
        }
        let _ = language;
        None
    }

    /// Build the egui font definitions for the current preferences. The first
    /// face of each family is the user's choice (or Noto Sans if it is missing);
    /// the rest of the chain is the automatic Unicode fallback.
    pub fn build(
        &self,
        settings: &FontSettings,
        language: crate::i18n::Language,
    ) -> (FontDefinitions, FontResolution) {
        let mut fonts = FontDefinitions::default();

        // Bundled families, present in memory regardless of system fonts.
        add_bundled(&mut fonts, "baloo_semibold", BALOO_SEMIBOLD, None);
        add_bundled(&mut fonts, "baloo_bold", BALOO_BOLD, None);
        add_bundled(&mut fonts, "nunito", NUNITO, None);
        add_bundled(&mut fonts, "nunito_semibold", NUNITO_SEMIBOLD, None);
        add_bundled(&mut fonts, "nunito_bold", NUNITO_BOLD, None);
        add_bundled(&mut fonts, "inter", INTER, Some(400.0));
        add_bundled(&mut fonts, "inter_semibold", INTER, Some(600.0));
        add_bundled(&mut fonts, "inter_bold", INTER, Some(700.0));
        add_bundled(&mut fonts, "open_sans", OPEN_SANS, Some(400.0));
        add_bundled(&mut fonts, "open_sans_semibold", OPEN_SANS, Some(600.0));
        add_bundled(&mut fonts, "open_sans_bold", OPEN_SANS, Some(700.0));
        add_bundled(&mut fonts, "atkinson", ATKINSON, None);
        add_bundled(&mut fonts, "noto_sans", NOTO_SANS, Some(400.0));
        add_bundled(&mut fonts, "noto_sans_semibold", NOTO_SANS, Some(600.0));
        add_bundled(&mut fonts, "noto_sans_bold", NOTO_SANS, Some(700.0));
        add_bundled(&mut fonts, "noto_symbols2", NOTO_SYMBOLS2, None);
        add_bundled(&mut fonts, "noto_emoji", NOTO_EMOJI, None);
        add_bundled(&mut fonts, "jetbrains_mono", JETBRAINS_MONO, None);

        // egui's own built-in Latin/mono/icon faces stay as final fallbacks.
        let base_prop = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        let base_mono = fonts
            .families
            .get(&FontFamily::Monospace)
            .cloned()
            .unwrap_or_default();

        // The automatic chain loads the regional CJK faces once, so a selected
        // CJK fallback can reuse them instead of querying or inserting twice.
        let cjk_ui = Self::ensure_bundled_cjk(&mut fonts, language, false);
        let cjk_mono = Self::ensure_bundled_cjk(&mut fonts, language, true);
        let mut inner = self.inner();
        let (ui_loaded, ui_fallback) =
            match self.load_choice(&mut inner, &mut fonts, &settings.ui_font, language, false) {
                Some(loaded) => (loaded, false),
                None => (Self::default_ui_font(), true),
            };
        let (mono_loaded, mono_fallback) =
            match self.load_choice(&mut inner, &mut fonts, &settings.mono_font, language, true) {
                Some(loaded) => (loaded, false),
                None => (Self::default_hack(), true),
            };
        let (unicode_fallback_key, mono_fallback_key) = match settings.fallback_font.as_str() {
            "fallback_noto_sans_cjk" => (Some(cjk_ui.clone()), Some(cjk_mono.clone())),
            "fallback_system" => (
                self.load_fallback(&mut inner, &mut fonts, &settings.fallback_font, false),
                self.load_fallback(&mut inner, &mut fonts, &settings.fallback_font, true),
            ),
            id => {
                let key = self.load_fallback(&mut inner, &mut fonts, id, false);
                (key.clone(), key)
            }
        };
        drop(inner);

        // The selected fallback comes first, then the bundled automatic chain
        // stays active: Noto Sans CJK (for the active language), Noto Sans,
        // Noto Sans Symbols 2 for additional symbols, and Noto Emoji.
        let mut prop_fallback_keys: Vec<String> = Vec::new();
        if let Some(key) = unicode_fallback_key.clone() {
            prop_fallback_keys.push(key);
        }
        for key in [cjk_ui.as_str(), "noto_sans", "noto_symbols2", "noto_emoji"] {
            if !prop_fallback_keys.iter().any(|k| k == key) {
                prop_fallback_keys.push(key.to_owned());
            }
        }
        prop_fallback_keys.extend(base_prop);
        let mut mono_fallback_keys: Vec<String> = Vec::new();
        if let Some(key) = mono_fallback_key {
            mono_fallback_keys.push(key);
        }
        for key in [
            cjk_mono.as_str(),
            "noto_symbols2",
            "noto_emoji",
            "noto_sans",
        ] {
            if !mono_fallback_keys.iter().any(|k| k == key) {
                mono_fallback_keys.push(key.to_owned());
            }
        }
        mono_fallback_keys.extend(base_mono);

        fonts.families.insert(
            FontFamily::Proportional,
            dedup_chain(&[ui_loaded.body.as_str()], &prop_fallback_keys),
        );
        fonts.families.insert(
            FontFamily::Monospace,
            dedup_chain(&[mono_loaded.body.as_str()], &mono_fallback_keys),
        );
        fonts.families.insert(
            crate::theme::display_family(),
            dedup_chain(
                &[
                    ui_loaded.display_semibold.as_str(),
                    ui_loaded.display_bold.as_str(),
                ],
                &prop_fallback_keys,
            ),
        );
        fonts.families.insert(
            crate::theme::display_bold_family(),
            dedup_chain(
                &[
                    ui_loaded.display_bold.as_str(),
                    ui_loaded.display_semibold.as_str(),
                ],
                &prop_fallback_keys,
            ),
        );
        fonts.families.insert(
            crate::theme::semibold_family(),
            dedup_chain(
                &[ui_loaded.semibold.as_str(), ui_loaded.body.as_str()],
                &prop_fallback_keys,
            ),
        );

        // Scale every glyph face proportionally to the font-size preference.
        // Explicitly sized labels in pages follow the preference as well, while
        // the separate UI scale uses egui's zoom factor on the whole layout.
        let factor = settings.size_factor();
        if (factor - 1.0).abs() > f32::EPSILON {
            for data in fonts.font_data.values_mut() {
                let mut tweaked = (**data).clone();
                tweaked.tweak.scale *= factor;
                *data = Arc::new(tweaked);
            }
        }

        (
            fonts,
            FontResolution {
                ui_body_key: ui_loaded.body,
                ui_display_key: ui_loaded.display_semibold,
                ui_bold_key: ui_loaded.bold,
                mono_body_key: mono_loaded.body,
                ui_fallback,
                mono_fallback,
                unicode_fallback_key,
            },
        )
    }
}

struct LoadedFamily {
    body: String,
    semibold: String,
    bold: String,
    display_semibold: String,
    display_bold: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontResolution {
    pub ui_body_key: String,
    pub ui_display_key: String,
    pub ui_bold_key: String,
    pub mono_body_key: String,
    pub ui_fallback: bool,
    pub mono_fallback: bool,
    /// Key loaded for the selected Unicode fallback preference, when it is
    /// available. The automatic bundled chain is present even when this is
    /// `None` because an optional system fallback is missing.
    pub unicode_fallback_key: Option<String>,
}

fn add_bundled(fonts: &mut FontDefinitions, key: &str, bytes: &'static [u8], weight: Option<f32>) {
    add_bundled_index(fonts, key, bytes, 0, weight);
}

fn add_bundled_index(
    fonts: &mut FontDefinitions,
    key: &str,
    bytes: &'static [u8],
    index: u32,
    weight: Option<f32>,
) {
    use eframe::egui::epaint::text::{FontData, FontTweak, VariationCoords};
    let mut tweak = FontTweak::default();
    if let Some(weight) = weight {
        tweak.coords = VariationCoords::new([(b"wght", weight)]);
    }
    let data = if index == 0 {
        FontData::from_static(bytes)
    } else {
        FontData::from_blob(Arc::new(bytes), index)
    };
    fonts
        .font_data
        .insert(key.to_owned(), Arc::new(data.tweak(tweak)));
}

fn insert_query_font(fonts: &mut FontDefinitions, key: &str, font: QueryFont) {
    use eframe::egui::epaint::text::{FontData, FontTweak, VariationCoords};
    let vars: Vec<([u8; 4], f32)> = font
        .synthesis
        .variation_settings()
        .iter()
        .map(|(tag, value)| (tag.to_be_bytes(), *value))
        .collect();
    let (blob, _) = font.blob.into_raw_parts();
    let mut data = FontData::from_blob(blob, font.index);
    if !vars.is_empty() {
        data = data.tweak(FontTweak {
            coords: VariationCoords::new(vars),
            ..Default::default()
        });
    }
    fonts.font_data.insert(key.to_owned(), Arc::new(data));
}

fn dedup_chain(primary: &[&str], fallback: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(primary.len() + fallback.len());
    for key in primary {
        let key = (*key).to_owned();
        if !out.contains(&key) {
            out.push(key);
        }
    }
    for key in fallback {
        if !out.contains(key) {
            out.push(key.clone());
        }
    }
    out
}

/// The shared catalog: system fonts are enumerated once per refresh; imported
/// fonts live in the launcher's data folder so they persist across updates.
static CATALOG_CACHE: OnceLock<Mutex<Option<Arc<FontCatalog>>>> = OnceLock::new();

pub fn catalog() -> Arc<FontCatalog> {
    let cache = CATALOG_CACHE.get_or_init(|| Mutex::new(None));
    let mut slot = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(catalog) = slot.as_ref() {
        return Arc::clone(catalog);
    }
    let dir = app_font_dir();
    let catalog = Arc::new(FontCatalog::load_from(dir.as_deref(), true));
    *slot = Some(Arc::clone(&catalog));
    catalog
}

pub fn refresh_catalog() {
    if let Some(cache) = CATALOG_CACHE.get() {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

// ---- imported fonts --------------------------------------------------------

pub fn app_font_dir() -> Option<PathBuf> {
    crate::config::Config::dir().map(|dir| dir.join("fonts"))
}

fn font_extension(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "ttf" => Some("ttf"),
        "otf" => Some("otf"),
        "ttc" => Some("ttc"),
        "otc" => Some("otc"),
        _ => None,
    }
}

fn validate_font_bytes(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 12 {
        return Err("the file is too small to be a font".into());
    }
    let font = skrifa::FontRef::from_index(bytes, 0)
        .map_err(|e| format!("the file is not a valid TrueType/OpenType font ({e})"))?;
    let family = font
        .localized_strings(StringId::FAMILY_NAME)
        .english_or_first()
        .map(|name| name.to_string())
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| "the font has no family name".to_owned())?;
    Ok(family.trim().to_owned())
}

fn scan_custom_dir(dir: &Path) -> Vec<CustomFont> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_file() && font_extension(path).is_some())
        .collect();
    paths.sort();
    let mut custom = Vec::new();
    for path in paths {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(family) = validate_font_bytes(&bytes) else {
            continue;
        };
        custom.push(CustomFont {
            id: format!("custom:{file_name}"),
            family,
            path,
        });
    }
    custom
}

#[derive(Debug, Clone)]
pub struct ImportedFont {
    pub id: String,
    pub family: String,
    pub path: PathBuf,
}

fn sanitize_stem(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().replace(' ', "-");
    if trimmed.is_empty() {
        "font".into()
    } else {
        trimmed
    }
}

/// Validate and copy a font file into `dir`, then refresh the shared catalog.
/// The destination is written to a temporary file and atomically renamed, so
/// an interrupted import never leaves a half-written font in place.
pub fn import_font_into(dir: &Path, source: &Path) -> Result<ImportedFont, String> {
    let ext = font_extension(source)
        .ok_or_else(|| "choose a .ttf, .otf, .ttc or .otc font file".to_owned())?;
    let meta =
        std::fs::metadata(source).map_err(|e| format!("reading {}: {e}", source.display()))?;
    if meta.len() > 64 * 1024 * 1024 {
        return Err("font files larger than 64 MB are not imported".into());
    }
    let bytes = std::fs::read(source).map_err(|e| format!("reading {}: {e}", source.display()))?;
    let family = validate_font_bytes(&bytes)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let stem = sanitize_stem(
        source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("font"),
    );
    let mut target = dir.join(format!("{stem}.{ext}"));
    let mut suffix = 2;
    while target.exists() {
        target = dir.join(format!("{stem}-{suffix}.{ext}"));
        suffix += 1;
    }
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "the destination font path has no file name".to_owned())?
        .to_owned();
    let tmp = dir.join(format!(".{file_name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("installing {}: {e}", target.display()));
    }
    refresh_catalog();
    Ok(ImportedFont {
        id: format!("custom:{file_name}"),
        family,
        path: target,
    })
}

/// Validate and install a font chosen in the file picker into the launcher's
/// per-user fonts folder.
pub fn import_font_file(source: &Path) -> Result<ImportedFont, String> {
    let dir = app_font_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    import_font_into(&dir, source)
}

/// Remove an imported font file. Bundled and system choices cannot be removed.
pub fn remove_custom_font(id: &str) -> Result<(), String> {
    let catalog = catalog();
    let Some(custom) = catalog.custom_by_id(id).cloned() else {
        return Err("only imported fonts can be removed".into());
    };
    let Some(dir) = app_font_dir() else {
        return Err(crate::platform::NO_DATA_DIR.into());
    };
    if custom.path.parent() != Some(dir.as_path()) {
        return Err("the imported font is outside the launcher fonts folder".into());
    }
    match std::fs::remove_file(&custom.path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("removing {}: {e}", custom.path.display())),
    }
    refresh_catalog();
    Ok(())
}

// ---- egui integration ------------------------------------------------------

pub fn install_system_font_provider(ctx: &eframe::egui::Context, language: crate::i18n::Language) {
    let locale = match language {
        crate::i18n::Language::Chinese => "zh-CN",
        other => other.code(),
    };
    ctx.set_font_providers(vec![Arc::new(
        egui_system_font_provider::SystemFontProvider::new().with_locale(Some(locale)),
    )]);
}

pub fn configure(
    ctx: &eframe::egui::Context,
    settings: &FontSettings,
    language: crate::i18n::Language,
) {
    let mut normalized = settings.clone();
    normalized.normalize();
    let catalog = catalog();
    let (definitions, resolution) = catalog.build(&normalized, language);
    ctx.set_fonts(definitions);
    ctx.set_zoom_factor(normalized.scale);
    let _ = resolution;
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Color32, FontId};
    use std::sync::Arc;

    fn catalog_for_tests() -> FontCatalog {
        FontCatalog::load_from(None, true)
    }

    fn context_with(settings: &FontSettings) -> (egui::Context, FontResolution) {
        let ctx = egui::Context::default();
        install_system_font_provider(&ctx, crate::i18n::Language::English);
        let catalog = catalog_for_tests();
        let (defs, resolution) = catalog.build(settings, crate::i18n::Language::English);
        ctx.set_fonts(defs);
        (ctx, resolution)
    }

    fn configured_context(settings: &FontSettings) -> egui::Context {
        let ctx = egui::Context::default();
        install_system_font_provider(&ctx, crate::i18n::Language::English);
        configure(&ctx, settings, crate::i18n::Language::English);
        ctx
    }

    /// Render every non-whitespace / non-joining character in `sample` through
    /// the live context and report any character no configured or discovered
    /// face can draw. This exercises the real fallback chain and font provider,
    /// not just the selected family name.
    fn run_frame(ctx: &egui::Context, mut run: impl FnMut(&mut egui::Ui)) {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| run(ui));
        // Unit tests have no renderer, so acknowledge the font atlas delta.
        output.textures_delta.clear();
    }

    fn missing_glyphs(ctx: &egui::Context, sample: &str) -> Vec<char> {
        let mut missing = Vec::new();
        run_frame(ctx, |ui| {
            ui.fonts_mut(|fonts| {
                let font_id = FontId::proportional(DEFAULT_FONT_SIZE);
                for ch in sample.chars() {
                    if ch.is_whitespace() || matches!(ch, '\u{200d}' | '\u{fe0f}') {
                        continue;
                    }
                    if !fonts.has_glyph(&font_id, ch) {
                        missing.push(ch);
                    }
                }
                let galley = fonts.layout_no_wrap(sample.to_owned(), font_id, Color32::WHITE);
                assert!(
                    galley.size().x > 0.0 && galley.size().y > 0.0,
                    "layout produced an empty galley"
                );
            });
        });
        missing
    }

    fn all_samples() -> String {
        PREVIEW_LINES
            .iter()
            .map(|(_, text)| *text)
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn default_stack_covers_every_preview_script_and_symbol() {
        let (ctx, resolution) = context_with(&FontSettings::default());
        assert_eq!(resolution.ui_body_key, "noto_sans");
        assert_eq!(resolution.ui_display_key, "noto_sans_semibold");
        assert!(!resolution.ui_fallback);
        assert_eq!(
            resolution.unicode_fallback_key.as_deref(),
            Some("noto_cjk_kr")
        );
        let missing = missing_glyphs(&ctx, &all_samples());
        assert!(
            missing.is_empty(),
            "default font stack is missing glyphs: {missing:?}"
        );
    }

    /// The acceptance case for a fresh Arch install: no system fonts and no
    /// font provider, only the bundled faces. Korean, Japanese, Chinese and
    /// the other preview scripts must all resolve from the bundled fallback.
    #[test]
    fn bundled_chain_covers_the_preview_without_any_system_fonts() {
        let catalog = FontCatalog::load_from(None, false);
        let ctx = egui::Context::default();
        let (defs, resolution) =
            catalog.build(&FontSettings::default(), crate::i18n::Language::English);
        ctx.set_fonts(defs);
        assert_eq!(resolution.ui_body_key, "noto_sans");
        assert_eq!(
            resolution.unicode_fallback_key.as_deref(),
            Some("noto_cjk_kr")
        );
        let missing = missing_glyphs(&ctx, &all_samples());
        assert!(
            missing.is_empty(),
            "bundled font stack is missing glyphs without system fonts: {missing:?}"
        );

        // An unavailable optional fallback stays saved without disabling the
        // automatic bundled chain.
        let mut settings = FontSettings::default();
        settings.fallback_font = "fallback_dejavu_sans".into();
        assert!(
            !catalog.is_fallback_available(&settings.fallback_font, crate::i18n::Language::English)
        );
        let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
        assert!(resolution.unicode_fallback_key.is_none());
        ctx.set_fonts(defs);
        let missing = missing_glyphs(&ctx, &all_samples());
        assert!(
            missing.is_empty(),
            "a missing optional fallback disabled the automatic chain: {missing:?}"
        );
    }

    #[test]
    fn every_selectable_font_keeps_unicode_fallback_working() {
        let catalog = catalog_for_tests();
        let ctx = egui::Context::default();
        install_system_font_provider(&ctx, crate::i18n::Language::English);
        let mut checked = 0;
        for choice in UI_FONTS.iter().chain(MONO_FONTS) {
            let mut settings = FontSettings::default();
            if choice.category == FontCategory::Monospace {
                settings.mono_font = choice.id.to_owned();
            } else {
                settings.ui_font = choice.id.to_owned();
            }
            let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
            ctx.set_fonts(defs);
            let sample = all_samples();
            let missing = missing_glyphs(&ctx, &sample);
            assert!(
                missing.is_empty(),
                "{} left glyphs missing: {missing:?}",
                choice.id
            );
            if choice.bundled {
                assert!(
                    !resolution.ui_fallback && !resolution.mono_fallback,
                    "{} is bundled and must not fall back",
                    choice.id
                );
            }
            checked += 1;
        }
        assert!(checked >= UI_FONTS.len() + MONO_FONTS.len());
    }

    #[test]
    fn every_selectable_fallback_keeps_the_automatic_chain() {
        let catalog = catalog_for_tests();
        let ctx = egui::Context::default();
        install_system_font_provider(&ctx, crate::i18n::Language::English);
        for fallback in FALLBACK_FONTS {
            let mut settings = FontSettings::default();
            settings.fallback_font = fallback.id.to_owned();
            let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
            ctx.set_fonts(defs);
            let missing = missing_glyphs(&ctx, &all_samples());
            assert!(
                missing.is_empty(),
                "fallback {} left glyphs missing: {missing:?}",
                fallback.id
            );
            if fallback.bundled {
                assert!(
                    resolution.unicode_fallback_key.is_some(),
                    "bundled fallback {} did not load",
                    fallback.id
                );
            }
        }
    }

    #[test]
    fn unicode_fallback_is_separate_from_the_interface_font() {
        let catalog = catalog_for_tests();
        let mut settings = FontSettings::default();
        settings.ui_font = "inter".into();
        settings.fallback_font = "fallback_noto_sans_cjk".into();
        let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
        assert_eq!(resolution.ui_body_key, "inter");
        assert_eq!(
            resolution.unicode_fallback_key.as_deref(),
            Some("noto_cjk_kr")
        );
        let prop = &defs.families[&FontFamily::Proportional];
        assert_eq!(prop[0], "inter");
        assert_eq!(prop[1], "noto_cjk_kr");
        assert!(prop.contains(&"noto_symbols2".to_owned()));
        assert!(prop.contains(&"noto_emoji".to_owned()));

        // Changing only the fallback changes the preferred fallback face while
        // the interface font and the automatic CJK coverage stay intact.
        settings.fallback_font = "fallback_noto_sans".into();
        let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
        assert_eq!(resolution.ui_body_key, "inter");
        assert_eq!(
            resolution.unicode_fallback_key.as_deref(),
            Some("noto_sans")
        );
        let prop = &defs.families[&FontFamily::Proportional];
        assert_eq!(prop[0], "inter");
        assert_eq!(prop[1], "noto_sans");
        assert!(prop.contains(&"noto_cjk_kr".to_owned()));

        // With no system fonts or provider, Inter still renders Hangul and the
        // rest of the preview through the bundled CJK fallback, whether the
        // selected fallback is Noto Sans CJK or Noto Sans. This checks real
        // glyph rendering, not only the family order.
        let bundled_only = FontCatalog::load_from(None, false);
        let ctx = egui::Context::default();
        for fallback in ["fallback_noto_sans_cjk", "fallback_noto_sans"] {
            let mut settings = FontSettings::default();
            settings.ui_font = "inter".into();
            settings.fallback_font = fallback.into();
            let (defs, resolution) = bundled_only.build(&settings, crate::i18n::Language::English);
            assert_eq!(resolution.ui_body_key, "inter");
            ctx.set_fonts(defs);
            let missing = missing_glyphs(&ctx, &all_samples());
            assert!(
                missing.is_empty(),
                "{fallback} with Inter left glyphs missing: {missing:?}"
            );
        }
    }

    #[test]
    fn cjk_fallback_face_follows_the_ui_language() {
        let catalog = catalog_for_tests();
        for (language, prop_key, mono_key) in [
            (
                crate::i18n::Language::English,
                "noto_cjk_kr",
                "noto_cjk_mono_kr",
            ),
            (
                crate::i18n::Language::Japanese,
                "noto_cjk_jp",
                "noto_cjk_mono_jp",
            ),
            (
                crate::i18n::Language::Chinese,
                "noto_cjk_sc",
                "noto_cjk_mono_sc",
            ),
        ] {
            let (defs, resolution) = catalog.build(&FontSettings::default(), language);
            assert_eq!(
                resolution.unicode_fallback_key.as_deref(),
                Some(prop_key),
                "{language:?}"
            );
            assert!(defs.font_data.contains_key(prop_key));
            assert!(defs.font_data.contains_key(mono_key));
            assert!(defs.families[&FontFamily::Proportional].contains(&prop_key.to_owned()));
            assert!(defs.families[&FontFamily::Monospace].contains(&mono_key.to_owned()));
        }
    }

    #[test]
    fn fallback_options_are_listed_with_availability() {
        let catalog = catalog_for_tests();
        let options = catalog.fallback_options(crate::i18n::Language::English);
        assert_eq!(
            options
                .iter()
                .filter(|o| o.category == FontCategory::Unicode)
                .count(),
            FALLBACK_FONTS.len()
        );
        for option in options
            .iter()
            .filter(|o| o.category == FontCategory::System)
        {
            assert!(option.id.starts_with(SYSTEM_FONT_PREFIX));
            assert!(option.available);
        }
        for choice in FALLBACK_FONTS {
            let option = options
                .iter()
                .find(|o| o.id == choice.id)
                .expect("fallback option is listed");
            assert_eq!(option.label, choice.label);
            assert_eq!(
                option.available,
                catalog.is_fallback_available(choice.id, crate::i18n::Language::English)
            );
        }
        assert!(
            options
                .iter()
                .find(|o| o.id == "fallback_noto_sans_cjk")
                .unwrap()
                .bundled
        );
    }

    #[test]
    fn system_default_is_unavailable_without_system_fonts() {
        let catalog = FontCatalog::load_from(None, false);
        assert!(!catalog.is_available("system", crate::i18n::Language::English));
        assert!(!catalog.is_available("system_mono", crate::i18n::Language::English));
        assert!(!catalog.is_fallback_available("fallback_system", crate::i18n::Language::English));
        assert!(
            catalog.is_fallback_available("fallback_noto_sans_cjk", crate::i18n::Language::English)
        );
        let fallbacks = catalog.fallback_options(crate::i18n::Language::English);
        assert!(
            !fallbacks
                .iter()
                .find(|o| o.id == "fallback_system")
                .unwrap()
                .available
        );
        let interface = catalog.ui_options(crate::i18n::Language::English);
        assert!(
            !interface
                .iter()
                .find(|o| o.id == "system")
                .unwrap()
                .available
        );
    }

    #[test]
    fn a_missing_optional_font_falls_back_without_losing_glyphs() {
        let mut settings = FontSettings::default();
        settings.ui_font = "not-installed-font".into();
        settings.mono_font = "not-installed-mono".into();
        let (ctx, resolution) = context_with(&settings);
        assert!(resolution.ui_fallback);
        assert!(resolution.mono_fallback);
        assert_eq!(resolution.ui_body_key, "noto_sans");
        assert_eq!(resolution.ui_display_key, "noto_sans_semibold");
        assert_eq!(resolution.mono_body_key, "Hack");
        assert_eq!(
            resolution.unicode_fallback_key.as_deref(),
            Some("noto_cjk_kr")
        );
        let missing = missing_glyphs(&ctx, &all_samples());
        assert!(missing.is_empty(), "fallback missed glyphs: {missing:?}");
    }

    #[test]
    fn bundled_font_choices_change_the_family_but_keep_fallbacks() {
        let catalog = catalog_for_tests();
        for (id, body, display) in [
            ("inter", "inter", "inter_semibold"),
            ("atkinson", "atkinson", "atkinson"),
            ("open_sans", "open_sans", "open_sans_semibold"),
            ("noto_sans", "noto_sans", "noto_sans_semibold"),
        ] {
            let mut settings = FontSettings::default();
            settings.ui_font = id.into();
            let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
            assert_eq!(resolution.ui_body_key, body);
            assert_eq!(resolution.ui_display_key, display);
            let prop = &defs.families[&FontFamily::Proportional];
            assert_eq!(prop[0], body);
            assert!(prop.contains(&"noto_sans".to_owned()));
            assert!(prop.contains(&"noto_cjk_kr".to_owned()));
            assert!(prop.contains(&"noto_symbols2".to_owned()));
            assert!(prop.contains(&"noto_emoji".to_owned()));
        }
        let mut settings = FontSettings::default();
        settings.mono_font = "jetbrains_mono".into();
        let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
        assert_eq!(resolution.mono_body_key, "jetbrains_mono");
        assert_eq!(defs.families[&FontFamily::Monospace][0], "jetbrains_mono");
    }

    #[test]
    fn font_settings_normalize_and_round_trip_through_config_json() {
        let mut settings = FontSettings::default();
        settings.ui_font = " inter ".into();
        settings.fallback_font = " fallback_noto_sans ".into();
        settings.mono_font = String::new();
        settings.size = f32::NAN;
        settings.scale = 99.0;
        settings.normalize();
        assert_eq!(settings.ui_font, "inter");
        assert_eq!(settings.fallback_font, "fallback_noto_sans");
        assert_eq!(settings.mono_font, DEFAULT_MONO_FONT);
        assert_eq!(settings.size, DEFAULT_FONT_SIZE);
        assert_eq!(settings.scale, MAX_UI_SCALE);

        let mut blank = FontSettings::default();
        blank.fallback_font = "  ".into();
        blank.normalize();
        assert_eq!(blank.fallback_font, DEFAULT_FALLBACK_FONT);
        assert_eq!(DEFAULT_UI_FONT, "noto_sans");
        assert_eq!(DEFAULT_FALLBACK_FONT, "fallback_noto_sans_cjk");

        let mut config = crate::config::Config::default();
        config.fonts.ui_font = "inter".into();
        config.fonts.fallback_font = "fallback_dejavu_sans".into();
        config.fonts.mono_font = "jetbrains_mono".into();
        config.fonts.size = 16.5;
        config.fonts.scale = 1.2;
        let json = serde_json::to_string(&config).unwrap();
        let back: crate::config::Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.fonts, config.fonts);
        let old: crate::config::Config = serde_json::from_str("{}").unwrap();
        assert_eq!(old.fonts, FontSettings::default());

        // A config from before the separate fallback field existed normalizes
        // to the bundled Noto Sans CJK fallback.
        let mut legacy: crate::config::Config = serde_json::from_str(
            r#"{"fonts":{"ui_font":"nunito","mono_font":"hack","size":14.5,"scale":1.0}}"#,
        )
        .unwrap();
        legacy.fonts.normalize();
        assert_eq!(legacy.fonts.ui_font, "nunito");
        assert_eq!(legacy.fonts.fallback_font, DEFAULT_FALLBACK_FONT);
    }

    #[test]
    fn font_changes_apply_at_runtime_and_survive_a_restart() {
        let catalog = catalog_for_tests();
        let ctx = egui::Context::default();
        install_system_font_provider(&ctx, crate::i18n::Language::English);

        let mut settings = FontSettings::default();
        settings.ui_font = "inter".into();
        settings.fallback_font = "fallback_noto_sans_cjk".into();
        let (defs, first) = catalog.build(&settings, crate::i18n::Language::English);
        ctx.set_fonts(defs);
        assert!(missing_glyphs(&ctx, &all_samples()).is_empty());
        assert_eq!(first.unicode_fallback_key.as_deref(), Some("noto_cjk_kr"));

        settings.ui_font = "noto_sans_cjk".into();
        settings.fallback_font = "fallback_noto_sans".into();
        let (defs, second) = catalog.build(&settings, crate::i18n::Language::English);
        ctx.set_fonts(defs);
        assert!(missing_glyphs(&ctx, &all_samples()).is_empty());
        let korean = PREVIEW_LINES
            .iter()
            .find(|(label, _)| *label == "Korean")
            .unwrap()
            .1;
        assert!(missing_glyphs(&ctx, korean).is_empty());
        assert_ne!(first.ui_body_key, second.ui_body_key);
        assert_eq!(second.unicode_fallback_key.as_deref(), Some("noto_sans"));

        // Simulate a restart: serialize, deserialize into a fresh context.
        let json = serde_json::to_string(&settings).unwrap();
        let restored: FontSettings = serde_json::from_str(&json).unwrap();
        let fresh_ctx = egui::Context::default();
        install_system_font_provider(&fresh_ctx, crate::i18n::Language::English);
        let (defs, third) = catalog.build(&restored, crate::i18n::Language::English);
        fresh_ctx.set_fonts(defs);
        assert_eq!(third.ui_body_key, second.ui_body_key);
        assert_eq!(third.unicode_fallback_key, second.unicode_fallback_key);
        assert!(missing_glyphs(&fresh_ctx, &all_samples()).is_empty());
    }

    #[test]
    fn font_size_and_ui_scale_reach_layout() {
        let mut small = FontSettings::default();
        small.size = MIN_FONT_SIZE;
        let small_ctx = configured_context(&small);
        let mut large = FontSettings::default();
        large.size = MAX_FONT_SIZE;
        large.scale = MAX_UI_SCALE;
        let large_ctx = configured_context(&large);

        let layout_size = |ctx: &egui::Context| {
            let mut size = (0.0_f32, 0.0_f32);
            run_frame(ctx, |ui| {
                ui.fonts_mut(|fonts| {
                    let galley = fonts.layout_no_wrap(
                        "EmblemWeave 한국어 日本語".to_owned(),
                        FontId::proportional(DEFAULT_FONT_SIZE),
                        Color32::WHITE,
                    );
                    size = (galley.size().x, galley.size().y);
                });
            });
            size
        };
        let (sw, sh) = layout_size(&small_ctx);
        let (lw, lh) = layout_size(&large_ctx);
        assert!(
            lw > sw * 1.2 && lh > sh * 1.2,
            "font size did not scale glyph layout: {sw}x{sh} -> {lw}x{lh}"
        );
        assert!((large_ctx.zoom_factor() - MAX_UI_SCALE).abs() < 0.001);
        assert!((small_ctx.zoom_factor() - 1.0).abs() < 0.001);
    }

    #[test]
    fn long_mixed_language_text_wraps_without_panicking() {
        let (ctx, _) = context_with(&FontSettings::default());
        let long = all_samples().repeat(8);
        let mut wrapped = (0.0_f32, 0.0_f32);
        run_frame(&ctx, |ui| {
            ui.fonts_mut(|fonts| {
                let galley = fonts.layout(
                    long.clone(),
                    FontId::proportional(DEFAULT_FONT_SIZE),
                    Color32::WHITE,
                    360.0,
                );
                wrapped = (galley.size().x, galley.size().y);
                assert!(galley.rows.len() > 4, "long text should wrap across lines");
            });
        });
        assert!(wrapped.0 > 0.0 && wrapped.0 <= 361.0);
        assert!(wrapped.1 > 100.0);
    }

    #[test]
    fn installed_system_fonts_are_discovered_once_and_sorted() {
        let catalog = catalog_for_tests();
        let options = catalog.ui_options(crate::i18n::Language::English);
        let discovered: Vec<&FontOption> = options
            .iter()
            .filter(|option| option.id.starts_with(SYSTEM_FONT_PREFIX))
            .collect();
        if cfg!(any(target_os = "windows", target_os = "linux")) {
            assert!(
                !discovered.is_empty(),
                "the platform font backend returned no installed system fonts"
            );
        }
        for pair in discovered.windows(2) {
            assert!(
                pair[0].label.to_ascii_lowercase() <= pair[1].label.to_ascii_lowercase(),
                "system font choices are not sorted: {} then {}",
                pair[0].label,
                pair[1].label
            );
        }
        for option in &discovered {
            assert_eq!(option.category, FontCategory::System);
            assert!(
                option.available,
                "{} was listed as unavailable",
                option.label
            );
            assert!(option.id.starts_with(SYSTEM_FONT_PREFIX));
            assert!(!option.custom && !option.bundled);
            assert!(catalog.is_available(&option.id, crate::i18n::Language::English));
        }
        // A fixed preset family is offered once under its own choice, not again
        // in the installed-font list.
        assert!(discovered
            .iter()
            .all(|option| option.label != "DejaVu Sans" && option.label != "Liberation Sans"));
        let second = catalog.ui_options(crate::i18n::Language::English);
        let ids = |list: &[FontOption]| -> Vec<String> {
            list.iter().map(|option| option.id.clone()).collect()
        };
        assert_eq!(ids(&options), ids(&second), "the cached list is stable");
    }

    #[test]
    fn a_missing_system_font_falls_back_and_keeps_its_saved_id() {
        let catalog = catalog_for_tests();
        let id = "system:Definitely Not An Installed Font 12345";
        assert!(!catalog.is_available(id, crate::i18n::Language::English));
        assert!(catalog.label_for(id).contains("not installed"));
        let mut settings = FontSettings::default();
        settings.ui_font = id.to_owned();
        let (ctx, resolution) = context_with(&settings);
        assert!(resolution.ui_fallback);
        assert_eq!(resolution.ui_body_key, "noto_sans");
        assert!(missing_glyphs(&ctx, &all_samples()).is_empty());
        let json = serde_json::to_string(&settings).unwrap();
        let restored: FontSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.ui_font, id);
    }

    #[test]
    fn a_discovered_system_font_loads_draws_latin_and_keeps_the_full_fallback_stack() {
        let catalog = catalog_for_tests();
        let options = catalog.ui_options(crate::i18n::Language::English);
        let candidates: Vec<&FontOption> = options
            .iter()
            .filter(|option| option.id.starts_with(SYSTEM_FONT_PREFIX))
            .collect();
        if candidates.is_empty() {
            return;
        }
        // Try a few installed faces until one has basic Latin glyphs. Symbol
        // and emoji-only faces are valid system fonts but are not expected to
        // carry the interface sample on their own.
        let mut chosen = None;
        for option in candidates.iter().take(40) {
            let mut settings = FontSettings::default();
            settings.ui_font = option.id.clone();
            let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
            assert!(!resolution.ui_fallback);
            assert!(resolution.ui_body_key.starts_with("font:system:"));
            assert_eq!(
                defs.families[&FontFamily::Proportional][0],
                resolution.ui_body_key
            );
            assert!(defs.font_data.contains_key(&resolution.ui_body_key));

            let mut isolated = defs.clone();
            isolated.families.insert(
                FontFamily::Name("system-font-test".into()),
                vec![resolution.ui_body_key.clone()],
            );
            let ctx = egui::Context::default();
            ctx.set_fonts(isolated);
            let mut missing_latin = Vec::new();
            run_frame(&ctx, |ui| {
                ui.fonts_mut(|fonts| {
                    let font_id = FontId::new(
                        DEFAULT_FONT_SIZE,
                        FontFamily::Name("system-font-test".into()),
                    );
                    for ch in "EmblemWeave 0123456789".chars() {
                        if ch != ' ' && !fonts.has_glyph(&font_id, ch) {
                            missing_latin.push(ch);
                        }
                    }
                    let galley =
                        fonts.layout_no_wrap("EmblemWeave".to_owned(), font_id, Color32::WHITE);
                    assert!(galley.size().x > 0.0 && galley.size().y > 0.0);
                });
            });
            if missing_latin.is_empty() {
                chosen = Some((option.id.clone(), settings));
                break;
            }
        }
        let Some((id, settings)) = chosen else {
            panic!("none of the installed system fonts drew Latin text");
        };
        let (ctx, resolution) = context_with(&settings);
        assert!(!resolution.ui_fallback);
        assert!(resolution.ui_body_key.starts_with("font:system:"));
        assert!(
            missing_glyphs(&ctx, &all_samples()).is_empty(),
            "a system UI font lost the multilingual fallback stack"
        );
        let json = serde_json::to_string(&settings).unwrap();
        let restored: FontSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.ui_font, id);

        let fallback_id = id.clone();
        assert!(catalog.is_fallback_available(&fallback_id, crate::i18n::Language::English));
        assert!(catalog
            .fallback_options(crate::i18n::Language::English)
            .iter()
            .any(|option| option.id == fallback_id && option.category == FontCategory::System));
        let mut fallback_settings = FontSettings::default();
        fallback_settings.fallback_font = fallback_id.clone();
        let (fallback_defs, fallback_resolution) =
            catalog.build(&fallback_settings, crate::i18n::Language::English);
        let key = fallback_resolution
            .unicode_fallback_key
            .expect("a discovered system family loaded as the Unicode fallback");
        assert!(fallback_defs.font_data.contains_key(&key));
        assert_eq!(
            fallback_defs.families[&FontFamily::Proportional][1],
            key,
            "the selected system fallback comes first after the interface face"
        );
        let ctx = egui::Context::default();
        ctx.set_fonts(fallback_defs);
        assert!(missing_glyphs(&ctx, &all_samples()).is_empty());
        let restored: FontSettings =
            serde_json::from_str(&serde_json::to_string(&fallback_settings).unwrap()).unwrap();
        assert_eq!(restored.fallback_font, fallback_id);
    }

    #[test]
    fn missing_system_fallback_keeps_the_automatic_chain() {
        let catalog = catalog_for_tests();
        let id = "system:Definitely Not An Installed Font 12345";
        assert!(!catalog.is_fallback_available(id, crate::i18n::Language::English));
        let mut settings = FontSettings::default();
        settings.fallback_font = id.to_owned();
        let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
        assert!(resolution.unicode_fallback_key.is_none());
        let ctx = egui::Context::default();
        ctx.set_fonts(defs);
        assert!(missing_glyphs(&ctx, &all_samples()).is_empty());
        assert!(catalog.label_for(id).contains("not installed"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_directwrite_discovers_segoe_ui() {
        let catalog = catalog_for_tests();
        let id = format!("{SYSTEM_FONT_PREFIX}Segoe UI");
        assert!(
            catalog.is_available(&id, crate::i18n::Language::English),
            "DirectWrite did not report Segoe UI as an installed family"
        );
        let options = catalog.ui_options(crate::i18n::Language::English);
        assert!(options
            .iter()
            .any(|option| option.id == id && option.available));
    }

    fn bundled_font_file(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("fonts")
            .join(name)
    }

    #[test]
    fn importing_a_font_validates_copies_and_lists_it() {
        let temp = tempfile::tempdir().unwrap();
        let source = bundled_font_file("Inter.ttf");
        let imported = import_font_into(temp.path(), &source).unwrap();
        assert_eq!(imported.family, "Inter");
        assert_eq!(imported.id, "custom:Inter.ttf");
        assert!(imported.path.is_file());
        assert_eq!(
            std::fs::read(&imported.path).unwrap(),
            std::fs::read(&source).unwrap()
        );

        // Importing the same file again does not overwrite the first copy.
        let second = import_font_into(temp.path(), &source).unwrap();
        assert_eq!(second.id, "custom:Inter-2.ttf");
        assert!(second.path.is_file());

        let catalog = FontCatalog::load_from(Some(temp.path()), false);
        assert!(!catalog.custom.is_empty());
        let option = catalog
            .ui_options(crate::i18n::Language::English)
            .into_iter()
            .find(|o| o.id == imported.id)
            .expect("imported font appears in the picker");
        assert!(option.custom && option.available);
        assert_eq!(option.label, "Inter (imported)");

        let mut settings = FontSettings::default();
        settings.ui_font = imported.id.clone();
        let (defs, resolution) = catalog.build(&settings, crate::i18n::Language::English);
        assert!(!resolution.ui_fallback);
        assert!(resolution.ui_body_key.starts_with("font:custom:Inter.ttf:"));
        assert!(defs.families[&FontFamily::Proportional][0].starts_with("font:"));
    }

    #[test]
    fn importing_rejects_non_fonts_and_bad_extensions() {
        let temp = tempfile::tempdir().unwrap();
        let fake = temp.path().join("fake.ttf");
        std::fs::write(&fake, b"this is not a font file").unwrap();
        let error = import_font_into(temp.path(), &fake).unwrap_err();
        assert!(error.contains("not a valid"), "{error}");

        let text = temp.path().join("notes.txt");
        std::fs::write(&text, b"font?").unwrap();
        let error = import_font_into(temp.path(), &text).unwrap_err();
        assert!(error.contains("choose a .ttf"), "{error}");
        let mut entries: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(
            entries,
            ["fake.ttf", "notes.txt"],
            "a rejected import must not copy the file"
        );
    }
}
