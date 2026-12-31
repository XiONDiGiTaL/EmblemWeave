//! Persistent launcher settings.
//!
//! Stored as JSON at `%APPDATA%\EmblemWeave\config.json`. Every section has a
//! serde default, so a file written by an older build loads with the new
//! fields filled in instead of being discarded. Writes go to a temporary file
//! first and are renamed into place, so a crash mid-write cannot leave a
//! truncated config behind.

use crate::fonts::FontSettings;
use crate::i18n::Language;
use crate::theme::Scheme;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Writes `bytes` to `path` and flushes them to the device before returning, so a following rename never publishes a file whose
/// contents are still only in the page cache.
pub(crate) fn write_file_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Where the user's own game data lives. Every path is optional: the setup
/// page detects what it can from `game_root` and the user may override any
/// individual location.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(target_os = "linux", derive(PartialEq, Eq))]
#[serde(default)]
pub struct Paths {
    /// The folder the user picked: an extracted dump, an NSP extraction, or a
    /// folder holding `exefs` and `romfs`.
    pub game_root: String,
    pub exefs: String,
    pub romfs: String,
    /// The player's dumped add-on content: a folder with one `<title id>/romfs`
    /// (or `<title id>/<n>/romfs`) per pack. Empty: detect `dlc` beside the dump.
    pub dlc: String,
    pub nacp: String,
    /// Decompressed `main` segments (`text.bin`, `rodata.bin`, `data.bin`).
    pub decoded: String,
}

pub(crate) const LANGUAGES: [(&str, &str); 12] = [
    ("en-US", "English (US)"),
    ("en-GB", "English (UK)"),
    ("ja", "日本語"),
    ("fr", "Français"),
    ("fr-CA", "Français (Canada)"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("es-419", "Español (Latinoamérica)"),
    ("it", "Italiano"),
    ("ko", "한국어"),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
];

/// Values the runtime reports to the game as system settings. These are live:
/// the boot passes them to `nn::oe` and `nn::account`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct System {
    pub language: String,
    pub user_name: String,
}

impl Default for System {
    fn default() -> Self {
        System {
            language: "en-US".into(),
            user_name: "Player".into(),
        }
    }
}

/// Run parameters for the guest execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Runtime {
    /// Guest instructions before a boot run stops on its own.
    pub max_steps: u64,
    /// Guest heap arena, in MiB.
    pub heap_mib: u64,
}

impl Default for Runtime {
    fn default() -> Self {
        Runtime {
            max_steps: 50_000_000,
            heap_mib: 4096,
        }
    }
}

/// Choices that change how the game build is produced, rather than how it
/// runs. These are read when a build starts; changing one does not touch the
/// CPU feature detection that chooses the default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Build {
    /// The lifted game code's processor target: `auto` uses the best variant
    /// this PC supports, while `v3` or `fma` force that target for an A/B build.
    pub cpu_variant: String,
}

impl Default for Build {
    fn default() -> Self {
        Build {
            cpu_variant: "auto".into(),
        }
    }
}

impl Build {
    /// Keep hand-edited or older values inside the three targets the build
    /// understands. `auto` is the safe default for anything else.
    pub fn normalize(&mut self) {
        self.cpu_variant = match self.cpu_variant.trim().to_ascii_lowercase().as_str() {
            "v3" => "v3".into(),
            "fma" => "fma".into(),
            _ => "auto".into(),
        };
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Graphics {
    pub resolution: String,
    pub display_mode: String,
    pub vsync: bool,
    pub frame_limit: u32,
    pub aspect: String,
    /// `[fefw] ultrawide`: the game-specific hooks that widen the 3D view and
    /// keep the menus in the centered 16:9 area. `auto` (on) is the runtime's
    /// default; off stretches the 16:9 picture to a wide output as before.
    pub ultrawide: bool,
    /// `[fefw] gamebanana_menu`: an opt-in host feature, not a mod. The runtime
    /// rewrites the title menu's DLC labels in the player's own message files
    /// and opens the fixed GameBanana page when the entry is confirmed. Off by
    /// default; the game keeps its normal DLC/eShop entry.
    pub gamebanana_menu: bool,
    pub render_scale: f32,
    pub upscaling: String,
    /// How crisp the final picture is: the engine's `[upscale] sharpness`, in
    /// the four steps the game's own menu scene understands.
    pub sharpening: String,
    pub quality: String,
    pub shader_precompile: bool,
    /// The temporal upscalers' render scale preset: the game's `[upscale] quality`.
    pub upscale_quality: String,
    /// Percent of the output the scene is drawn at, `[upscale] scene_scale`: the game's own scene buffer,
    /// separate from the launcher's render scale.
    pub scene_scale: u32,
    /// `[dlss] frame_gen`: off, DLSS Frame Generation or FSR 3 Frame Generation.
    pub frame_gen: String,
    /// Load ReShade's Vulkan layer while the game runs. Off disables the layer
    /// for this game process only; it does not uninstall ReShade.
    pub re_shade: bool,
    /// `[dlss] upscaler`: what renders frames the game asks its console's DLSS to make.
    pub dlss_upscaler: String,
    /// `[display] astc_quality`: how the game's ASTC textures reach the GPU.
    pub astc_quality: String,
    /// `[gfx] gpu`: which Vulkan device the engine picks.
    pub gpu: String,
    /// `[gfx] present_guard`: whether the engine replaces the immediate present path that can reset Intel's Windows
    /// driver (#72). "Automatic" (its own rule: Intel GPUs that are not discrete), "Always on" or "Off".
    pub present_guard: String,
    /// `[media] movie_decoder`: the engine's AV1 decoder for cutscene movies. "dav1d (CPU)" is built in;
    /// "FFmpeg (libavcodec)" loads the shipped avcodec/avutil/swresample DLLs and can use D3D11VA.
    pub video_decoder: String,
    /// `[media] movie_hwaccel`: ask FFmpeg for D3D11VA instead of its software decoder. Ignored by dav1d.
    pub video_hwaccel: bool,
    /// `[display] windows_hdr` (controls.ini): whether the game may enable Windows HDR on its monitor for the session.
    /// "Preserve" (default) never touches Windows HDR; "Auto" enables it only when game HDR output is Auto, On or Native;
    /// "On" enables it for every game HDR mode. Only changes the runtime itself made are restored on exit.
    pub windows_hdr: String,
    /// Threads the engine may use to compile shader parts while playing; 0 leaves the engine's own
    /// `min(4, cpus / 6)`.
    pub compile_threads: u32,
    /// `[nvn] compile_priority` for those threads.
    pub compile_priority: String,
    /// `[nvn] compile_eco`: run them in Windows efficiency mode.
    pub compile_eco: bool,
    /// `[memory] heap_import_private`: the guest heap is private anonymous memory, and the range a GPU pool import
    /// covers is committed before the pin. AMD's Linux driver (RADV) imports a host pointer only from private,
    /// committed pages; without this the engine copies every pool and the game runs at 4-7 fps instead of 60. On by
    /// default on Linux, where that driver is the one in use; off elsewhere, where the section heap works.
    pub heap_import_private: bool,
    /// Native post-processing in the runtime's present pass (`[picture]`): colour temperature, tint, vibrance and
    /// luma sharpening. These run on every GPU in the native Linux and Windows builds; neutral values skip the pass.
    pub postfx_contrast: f32,
    pub postfx_saturation: f32,
    pub postfx_black: f32,
    pub postfx_gamma: f32,
    pub postfx_temperature: f32,
    pub postfx_tint: f32,
    pub postfx_vibrance: f32,
    pub postfx_sharpen: f32,
    /// Native single-pass effect ported from the shipped EW ReShade effects:
    /// `none`, `retro_crt` or `gameboy`. Vivid maps to the colour sliders above.
    pub postfx_effect: String,
    pub postfx_scanline_strength: f32,
    pub postfx_scanline_count: f32,
    pub postfx_mask_strength: f32,
    pub postfx_vignette: f32,
    pub postfx_glow: f32,
    pub postfx_gameboy_palette: u32,
    pub postfx_gameboy_dither: f32,
    pub postfx_gameboy_block_size: f32,
    /// Per-game Vulkan layer choices: layer name -> `auto`, `on` or `off`. Only
    /// the game process's environment is changed; manifests and system files
    /// are never touched.
    pub vk_layers: BTreeMap<String, String>,
}

/// What Safe Graphics / Reset graphics applies: every graphics setting at its
/// default, with ReShade's Vulkan layer off. ReShade loads before the engine and
/// a preset that fails to compile there can end the process without fefw.log
/// ever naming the cause, so the safe profile must not leave it on.
pub fn safe_graphics() -> Graphics {
    let mut g = Graphics::default();
    g.re_shade = false;
    g
}

impl Default for Graphics {
    fn default() -> Self {
        Graphics {
            resolution: "Native display".into(),
            display_mode: "Borderless window".into(),
            vsync: true,
            frame_limit: 60,
            aspect: "16:9".into(),
            ultrawide: true,
            gamebanana_menu: false,
            render_scale: 1.0,
            upscaling: "Off".into(),
            sharpening: "Default".into(),
            quality: "Original".into(),
            shader_precompile: true,
            upscale_quality: "Native".into(),
            scene_scale: 100,
            frame_gen: "Off".into(),
            re_shade: true,
            dlss_upscaler: "Automatic".into(),
            astc_quality: "High".into(),
            gpu: "Automatic".into(),
            present_guard: "Automatic".into(),
            video_decoder: "dav1d (CPU)".into(),
            video_hwaccel: true,
            windows_hdr: "Preserve".into(),
            // Two workers, below idle and in efficiency mode: a laptop stays a laptop. Players who want the
            // fastest first draw can raise this on Graphics.
            compile_threads: 2,
            compile_priority: "Idle".into(),
            compile_eco: true,
            heap_import_private: cfg!(target_os = "linux"),
            postfx_contrast: 1.0,
            postfx_saturation: 1.0,
            postfx_black: 0.0,
            postfx_gamma: 1.0,
            postfx_temperature: 0.0,
            postfx_tint: 0.0,
            postfx_vibrance: 1.0,
            postfx_sharpen: 0.0,
            postfx_effect: "none".into(),
            postfx_scanline_strength: 0.35,
            postfx_scanline_count: 480.0,
            postfx_mask_strength: 0.12,
            postfx_vignette: 0.22,
            postfx_glow: 0.12,
            postfx_gameboy_palette: 0,
            postfx_gameboy_dither: 0.75,
            postfx_gameboy_block_size: 2.0,
            vk_layers: BTreeMap::new(),
        }
    }
}

/// Validate and clamp every graphics setting so an invalid config.json (or a
/// hand-edited one) cannot reach the engine. This mirrors the normalization
/// that Performance and Audio already perform.
impl Graphics {
    pub fn normalize(&mut self) {
        // Resolution: known values or "Native display"
        const RESOLUTIONS: &[&str] = &[
            "Native display",
            "1280 × 720",
            "1920 × 1080",
            "2560 × 1440",
            "3840 × 2160",
        ];
        if !RESOLUTIONS
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&self.resolution))
        {
            self.resolution = "Native display".into();
        } else {
            let i = RESOLUTIONS
                .iter()
                .position(|r| r.eq_ignore_ascii_case(&self.resolution))
                .unwrap_or(0);
            self.resolution = RESOLUTIONS[i].into();
        }

        // Display mode
        const DISPLAY_MODES: &[&str] = &["Windowed", "Borderless window", "Exclusive fullscreen"];
        if !DISPLAY_MODES
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&self.display_mode))
        {
            self.display_mode = "Borderless window".into();
        } else {
            let i = DISPLAY_MODES
                .iter()
                .position(|m| m.eq_ignore_ascii_case(&self.display_mode))
                .unwrap_or(1);
            self.display_mode = DISPLAY_MODES[i].into();
        }

        // Frame limit: clamp to reasonable range
        self.frame_limit = self.frame_limit.clamp(24, 360);

        // Aspect ratio
        const ASPECTS: &[&str] = &["16:9", "16:10", "21:9", "32:9"];
        if !ASPECTS.iter().any(|a| a.eq_ignore_ascii_case(&self.aspect)) {
            self.aspect = "16:9".into();
        } else {
            let i = ASPECTS
                .iter()
                .position(|a| a.eq_ignore_ascii_case(&self.aspect))
                .unwrap_or(0);
            self.aspect = ASPECTS[i].into();
        }

        // Render scale: the engine writes this through `display.render_scale`
        // and clamps it to 0.5..2.0. Keep the stored value inside the same
        // interval so the launcher can never report a scale the game will not use.
        if !self.render_scale.is_finite() || self.render_scale < 0.5 || self.render_scale > 2.0 {
            self.render_scale = 1.0;
        }

        // Upscaling
        const UPSCALERS: &[&str] = &[
            "Off",
            "FSR 1.0",
            "FSR 4.1.2",
            "FSR 3.1",
            "NVIDIA Image Scaling",
            "MAKO (spatial)",
            "DLSS",
            "DLAA",
            "XeSS",
        ];
        if !UPSCALERS
            .iter()
            .any(|u| u.eq_ignore_ascii_case(&self.upscaling))
        {
            self.upscaling = "Off".into();
        } else {
            let i = UPSCALERS
                .iter()
                .position(|u| u.eq_ignore_ascii_case(&self.upscaling))
                .unwrap_or(0);
            self.upscaling = UPSCALERS[i].into();
        }

        // Sharpening
        const SHARPENING: &[&str] = &["Off", "Low", "Default", "High"];
        if !SHARPENING
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&self.sharpening))
        {
            self.sharpening = "Default".into();
        } else {
            let i = SHARPENING
                .iter()
                .position(|s| s.eq_ignore_ascii_case(&self.sharpening))
                .unwrap_or(2);
            self.sharpening = SHARPENING[i].into();
        }

        // Quality
        const QUALITIES: &[&str] = &["Original", "Enhanced"];
        if !QUALITIES
            .iter()
            .any(|q| q.eq_ignore_ascii_case(&self.quality))
        {
            self.quality = "Original".into();
        } else {
            let i = QUALITIES
                .iter()
                .position(|q| q.eq_ignore_ascii_case(&self.quality))
                .unwrap_or(0);
            self.quality = QUALITIES[i].into();
        }

        // Upscale quality
        const UPSCALE_QUALITIES: &[&str] = &[
            "Native",
            "Quality",
            "Balanced",
            "Performance",
            "Ultra performance",
        ];
        if !UPSCALE_QUALITIES
            .iter()
            .any(|q| q.eq_ignore_ascii_case(&self.upscale_quality))
        {
            self.upscale_quality = "Native".into();
        } else {
            let i = UPSCALE_QUALITIES
                .iter()
                .position(|q| q.eq_ignore_ascii_case(&self.upscale_quality))
                .unwrap_or(0);
            self.upscale_quality = UPSCALE_QUALITIES[i].into();
        }

        // Scene scale: clamp to 25-100%
        self.scene_scale = self.scene_scale.clamp(25, 100);

        // Frame generation
        const FRAME_GEN: &[&str] = &["Off", "DLSS Frame Generation", "FSR 3 Frame Generation"];
        if !FRAME_GEN
            .iter()
            .any(|f| f.eq_ignore_ascii_case(&self.frame_gen))
        {
            self.frame_gen = "Off".into();
        } else {
            let i = FRAME_GEN
                .iter()
                .position(|f| f.eq_ignore_ascii_case(&self.frame_gen))
                .unwrap_or(0);
            self.frame_gen = FRAME_GEN[i].into();
        }
        // Frame generation needs a temporal upscaler to make the frames it
        // interpolates. Do not hand the engine a combination it has to reject.
        if self.frame_gen != "Off" && self.upscaling == "Off" {
            self.frame_gen = "Off".into();
        }

        // DLSS upscaler replacement
        const DLSS_UPSCALERS: &[&str] = &[
            "Automatic",
            "TAAU",
            "DLSS",
            "FSR 4 / 3 (FidelityFX)",
            "XeSS",
            "Bilinear",
        ];
        if !DLSS_UPSCALERS
            .iter()
            .any(|d| d.eq_ignore_ascii_case(&self.dlss_upscaler))
        {
            self.dlss_upscaler = "Automatic".into();
        } else {
            let i = DLSS_UPSCALERS
                .iter()
                .position(|d| d.eq_ignore_ascii_case(&self.dlss_upscaler))
                .unwrap_or(0);
            self.dlss_upscaler = DLSS_UPSCALERS[i].into();
        }

        // ASTC quality
        const ASTC_QUALITIES: &[&str] = &["High", "Fast", "Uncompressed"];
        if !ASTC_QUALITIES
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&self.astc_quality))
        {
            self.astc_quality = "High".into();
        } else {
            let i = ASTC_QUALITIES
                .iter()
                .position(|a| a.eq_ignore_ascii_case(&self.astc_quality))
                .unwrap_or(0);
            self.astc_quality = ASTC_QUALITIES[i].into();
        }

        // GPU selection - accept any string (device name or category), but normalize known categories
        const GPU_CHOICES: &[&str] = &["Automatic", "Discrete", "Integrated"];
        if GPU_CHOICES
            .iter()
            .any(|g| g.eq_ignore_ascii_case(&self.gpu))
        {
            let i = GPU_CHOICES
                .iter()
                .position(|g| g.eq_ignore_ascii_case(&self.gpu))
                .unwrap_or(0);
            self.gpu = GPU_CHOICES[i].into();
        }
        // If it's a device name, leave it as-is (validated at apply time)

        // Present guard
        const PRESENT_GUARDS: &[&str] = &["Automatic", "Always on", "Off"];
        if !PRESENT_GUARDS
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&self.present_guard))
        {
            self.present_guard = "Automatic".into();
        } else {
            let i = PRESENT_GUARDS
                .iter()
                .position(|p| p.eq_ignore_ascii_case(&self.present_guard))
                .unwrap_or(0);
            self.present_guard = PRESENT_GUARDS[i].into();
        }

        // Video decoder
        const VIDEO_DECODERS: &[&str] = &["dav1d (CPU)", "FFmpeg (libavcodec)"];
        if !VIDEO_DECODERS
            .iter()
            .any(|v| v.eq_ignore_ascii_case(&self.video_decoder))
        {
            self.video_decoder = "dav1d (CPU)".into();
        } else {
            let i = VIDEO_DECODERS
                .iter()
                .position(|v| v.eq_ignore_ascii_case(&self.video_decoder))
                .unwrap_or(0);
            self.video_decoder = VIDEO_DECODERS[i].into();
        }
        if self.video_decoder == "dav1d (CPU)" {
            self.video_hwaccel = false;
        }

        // Windows HDR management. The runtime's own words are preserve/auto/on; the launcher keeps the same three
        // values. Linux builds keep the stored value but write "preserve" (see engine::desired_values), and the F1 page
        // only offers the controls on Windows.
        const WINDOWS_HDR: &[&str] = &["Preserve", "Auto", "On"];
        if !WINDOWS_HDR
            .iter()
            .any(|w| w.eq_ignore_ascii_case(self.windows_hdr.trim()))
        {
            self.windows_hdr = "Preserve".into();
        } else {
            let i = WINDOWS_HDR
                .iter()
                .position(|w| w.eq_ignore_ascii_case(self.windows_hdr.trim()))
                .unwrap_or(0);
            self.windows_hdr = WINDOWS_HDR[i].into();
        }

        // Native post-processing: keep every value inside the runtime's documented range.
        self.postfx_contrast = if self.postfx_contrast.is_finite() {
            self.postfx_contrast.clamp(0.5, 1.5)
        } else {
            1.0
        };
        self.postfx_saturation = if self.postfx_saturation.is_finite() {
            self.postfx_saturation.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.postfx_black = if self.postfx_black.is_finite() {
            self.postfx_black.clamp(-0.5, 0.25)
        } else {
            0.0
        };
        self.postfx_gamma = if self.postfx_gamma.is_finite() {
            self.postfx_gamma.clamp(0.5, 2.0)
        } else {
            1.0
        };
        self.postfx_temperature = if self.postfx_temperature.is_finite() {
            self.postfx_temperature.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.postfx_tint = if self.postfx_tint.is_finite() {
            self.postfx_tint.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.postfx_vibrance = if self.postfx_vibrance.is_finite() {
            self.postfx_vibrance.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.postfx_sharpen = if self.postfx_sharpen.is_finite() {
            self.postfx_sharpen.clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Native effect and its parameters: allowlist the effect and clamp every value to the runtime's ranges.
        if !matches!(
            self.postfx_effect.as_str(),
            "none" | "retro_crt" | "gameboy"
        ) {
            self.postfx_effect = "none".into();
        }
        self.postfx_scanline_strength = clamp_unit(self.postfx_scanline_strength, 0.35);
        self.postfx_scanline_count = if self.postfx_scanline_count.is_finite() {
            self.postfx_scanline_count.clamp(180.0, 1200.0)
        } else {
            480.0
        };
        self.postfx_mask_strength = clamp_unit(self.postfx_mask_strength, 0.12);
        self.postfx_vignette = clamp_unit(self.postfx_vignette, 0.22);
        self.postfx_glow = clamp_unit(self.postfx_glow, 0.12);
        self.postfx_gameboy_palette = self.postfx_gameboy_palette.min(1);
        self.postfx_gameboy_dither = clamp_unit(self.postfx_gameboy_dither, 0.75);
        self.postfx_gameboy_block_size = if self.postfx_gameboy_block_size.is_finite() {
            self.postfx_gameboy_block_size.clamp(1.0, 8.0)
        } else {
            2.0
        };

        // Vulkan layer choices: keep only known modes; an unknown word falls back to Auto.
        self.vk_layers.retain(|name, word| {
            !name.trim().is_empty() && crate::vk_layers::Mode::parse(word).is_some()
        });
        for word in self.vk_layers.values_mut() {
            *word = crate::vk_layers::Mode::parse(word)
                .unwrap_or(crate::vk_layers::Mode::Auto)
                .word()
                .to_string();
        }

        // Compile threads: clamp to 0-8 (0 = automatic)
        self.compile_threads = self.compile_threads.min(8);

        // Compile priority
        const COMPILE_PRIORITIES: &[&str] = &["Below normal", "Normal", "Idle"];
        if !COMPILE_PRIORITIES
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&self.compile_priority))
        {
            self.compile_priority = "Idle".into();
        } else {
            let i = COMPILE_PRIORITIES
                .iter()
                .position(|c| c.eq_ignore_ascii_case(&self.compile_priority))
                .unwrap_or(2);
            self.compile_priority = COMPILE_PRIORITIES[i].into();
        }
    }

    /// A complete, human-readable snapshot for diagnostics. This deliberately
    /// includes settings that are not written to the game's ini (the launcher
    /// selection, ReShade and cache policy) because a report that omits them
    /// cannot explain which configuration was active when a run failed.
    pub fn report_lines(&self) -> Vec<String> {
        vec![
            format!(
                "output: {} · display mode: {} · vsync: {} · frame limit: {} · aspect: {} · ultrawide: {}",
                self.resolution,
                self.display_mode,
                if self.vsync { "on" } else { "off" },
                self.frame_limit,
                self.aspect,
                if self.ultrawide { "on" } else { "off" }
            ),
            format!(
                "picture: render scale {:.2}× · upscaling {} · upscaler quality {} · scene scale {}% · sharpening {} · quality {}",
                self.render_scale,
                self.upscaling,
                self.upscale_quality,
                self.scene_scale,
                self.sharpening,
                self.quality
            ),
            format!(
                "frame generation: {} · DLSS replacement: {} · ReShade: {}",
                self.frame_gen,
                self.dlss_upscaler,
                if self.re_shade { "on" } else { "off" }
            ),
            format!(
                "native post-processing: effect {} · contrast {:.2} · saturation {:.2} · black {:+.2} · gamma {:.2} · temperature {:+.2} · tint {:+.2} · vibrance {:.2} · sharpen {:.2}",
                self.postfx_effect, self.postfx_contrast, self.postfx_saturation, self.postfx_black, self.postfx_gamma,
                self.postfx_temperature, self.postfx_tint, self.postfx_vibrance, self.postfx_sharpen
            ),
            format!(
                "textures and shaders: ASTC {} · precompile {} · compile threads {} ({}, eco {})",
                self.astc_quality,
                if self.shader_precompile { "on" } else { "off" },
                self.compile_threads,
                self.compile_priority,
                if self.compile_eco { "on" } else { "off" }
            ),
            format!(
                "device and video: GPU {} · present guard {} · movie decoder {} · D3D11VA {}",
                self.gpu,
                self.present_guard,
                self.video_decoder,
                if self.video_hwaccel { "on" } else { "off" }
            ),
        ]
    }
}

/// The engine's optimization policy, written to `fefw.ini` before Play and
/// edited live from the F1 menu. Defaults are the working systems' own defaults:
/// adding this section to an older config changes nothing until a switch is
/// moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Performance {
    /// `[perf] enabled`: measure frames and classify the bottleneck.
    pub controller: bool,
    /// Automatic, Conservative, Balanced, Aggressive or Manual.
    pub mode: String,
    /// The controller's frame-time budget, not a frame limiter.
    pub target_fps: u32,
    /// `[perf] stability`: hold reductions through a spike and record them.
    pub stability: bool,
    /// `[perf] scene_profiles`: classify the workload shape.
    pub scene_profiles: bool,
    /// Auto, Exploration, Crowded, Combat, Cinematic, Menu or Loading.
    pub scene_override: String,
    /// `[perf] adaptive_mip`: the only live visual action the controller owns.
    pub adaptive_mip: bool,
    pub max_mip_bias: f32,
    /// `[nvn] staging_ring_mb`: persistent upload ring size.
    pub staging_ring_mb: u32,
    /// `[nvn] pool_upload_ms`: render-thread upload budget per frame.
    pub pool_upload_ms: u32,
    /// `[nvn] tex_prep`: prepare compressed textures on workers.
    pub tex_prep: bool,
    /// `[nvn] tex_prep_threads`: 0 chooses a third of the hardware threads.
    pub tex_prep_threads: u32,
    /// `[nvn] tex_prep_mb`: memory finished/queued preparations may hold.
    pub tex_prep_mb: u32,
    /// `[gfx] residency`: Automatic, On or Off.
    pub residency: String,
    /// `[gfx] residency_percent`: VRAM budget share that starts demotion.
    pub residency_percent: u32,
    /// `[nvn] lean_draws`: existing lean-replay path.
    pub lean_draws: bool,
    /// `[nvn] prewarm`: build recorded pipelines on workers.
    pub prewarm: bool,
    /// `[nvn] gpl`: background shader-part compilation.
    pub gpl: bool,
    /// Write the XiØN palette into ReShade.ini's supported `[STYLE]` keys when
    /// Play starts. ReShade remains a third-party overlay; this never patches
    /// its binaries.
    pub reshade_theme: bool,
}

impl Default for Performance {
    fn default() -> Self {
        Performance {
            controller: true,
            mode: "Automatic".into(),
            target_fps: 60,
            stability: true,
            scene_profiles: true,
            scene_override: "Auto".into(),
            adaptive_mip: false,
            max_mip_bias: 0.75,
            staging_ring_mb: 256,
            pool_upload_ms: 6,
            tex_prep: true,
            tex_prep_threads: 0,
            tex_prep_mb: 1024,
            residency: "Automatic".into(),
            residency_percent: 80,
            lean_draws: true,
            prewarm: true,
            gpl: true,
            reshade_theme: false,
        }
    }
}

impl Performance {
    pub fn normalize(&mut self) {
        const MODES: [&str; 5] = [
            "Automatic",
            "Conservative",
            "Balanced",
            "Aggressive",
            "Manual",
        ];
        const SCENES: [&str; 7] = [
            "Auto",
            "Exploration",
            "Crowded",
            "Combat",
            "Cinematic",
            "Menu",
            "Loading",
        ];
        const RESIDENCY: [&str; 3] = ["Automatic", "On", "Off"];
        if !MODES.iter().any(|m| m.eq_ignore_ascii_case(&self.mode)) {
            self.mode = "Automatic".into();
        } else {
            let i = MODES
                .iter()
                .position(|m| m.eq_ignore_ascii_case(&self.mode))
                .unwrap_or(0);
            self.mode = MODES[i].into();
        }
        if !SCENES
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&self.scene_override))
        {
            self.scene_override = "Auto".into();
        } else {
            let i = SCENES
                .iter()
                .position(|s| s.eq_ignore_ascii_case(&self.scene_override))
                .unwrap_or(0);
            self.scene_override = SCENES[i].into();
        }
        if !RESIDENCY
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&self.residency))
        {
            self.residency = "Automatic".into();
        } else {
            let i = RESIDENCY
                .iter()
                .position(|r| r.eq_ignore_ascii_case(&self.residency))
                .unwrap_or(0);
            self.residency = RESIDENCY[i].into();
        }
        self.target_fps = self.target_fps.clamp(24, 360);
        if !self.max_mip_bias.is_finite() {
            self.max_mip_bias = 0.75;
        }
        self.max_mip_bias = self.max_mip_bias.clamp(0.25, 2.0);
        self.staging_ring_mb = self.staging_ring_mb.min(1024);
        self.pool_upload_ms = self.pool_upload_ms.min(24);
        self.tex_prep_threads = self.tex_prep_threads.min(8);
        self.tex_prep_mb = self.tex_prep_mb.clamp(128, 4096);
        self.residency_percent = self.residency_percent.clamp(50, 100);
    }
}

/// The output latency range the Audio page offers and `[audio] out_latency_ms` accepts.
pub const AUDIO_BUFFER_MIN_MS: u32 = 10;
pub const AUDIO_BUFFER_MAX_MS: u32 = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub device: String,
    pub master: f32,
    pub music: f32,
    pub effects: f32,
    pub voice: f32,
    /// Output latency margin written as `[audio] out_latency_ms`, in ms.
    pub buffer_ms: u32,
    /// The engine's software EQ on the final mix (`[audio] eq`). The F1 menu can
    /// change it live; this is the value written before the next start.
    pub eq: bool,
    /// A preset name from [`EQ_PRESETS`], or `custom` when the bands were moved
    /// by hand in the game's F1 menu.
    pub eq_preset: String,
    /// Ten gains in dB, 31 Hz through 16 kHz, matching the engine's band table.
    pub eq_bands: Vec<f32>,
    /// The preset's extra preamp. `None` leaves the game's existing
    /// `eq_preamp` alone, so adding this field to old configs does not reset a
    /// preamp tuned in the F1 menu.
    pub eq_preamp: Option<f32>,
}

impl Default for Audio {
    fn default() -> Self {
        Audio {
            device: "System default".into(),
            master: 1.0,
            music: 0.85,
            effects: 1.0,
            voice: 1.0,
            buffer_ms: 40,
            eq: false,
            eq_preset: "flat".into(),
            eq_bands: vec![0.0; EQ_BAND_COUNT],
            eq_preamp: None,
        }
    }
}

impl Audio {
    /// Keep an older `config.json` (or a hand-edited one) from writing a key the
    /// engine would reject: always a known preset key or `custom`, always ten
    /// finite band gains, a master volume inside 0..200%, mix buses inside
    /// 0..100% and an output buffer inside the page's 10..200 ms range.
    pub fn normalize(&mut self) {
        self.master = if self.master.is_finite() {
            self.master.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.music = if self.music.is_finite() {
            self.music.clamp(0.0, 1.0)
        } else {
            0.85
        };
        self.effects = if self.effects.is_finite() {
            self.effects.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.voice = if self.voice.is_finite() {
            self.voice.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.buffer_ms = self
            .buffer_ms
            .clamp(AUDIO_BUFFER_MIN_MS, AUDIO_BUFFER_MAX_MS);
        let key = self
            .eq_preset
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '_'], "-");
        self.eq_preset = if key.is_empty() {
            "flat".into()
        } else if key == "custom" || eq_preset_label(&key) != "Custom" {
            key
        } else {
            "custom".into()
        };
        if self.eq_bands.len() != EQ_BAND_COUNT {
            self.eq_bands = eq_preset_bands(&self.eq_preset).to_vec();
        }
        for db in &mut self.eq_bands {
            *db = if db.is_finite() {
                db.clamp(-12.0, 12.0)
            } else {
                0.0
            };
        }
        if let Some(db) = self.eq_preamp {
            self.eq_preamp = Some(if db.is_finite() {
                db.clamp(-12.0, 12.0)
            } else {
                0.0
            });
        }
    }
}

/// The ten slider positions the engine's EQ exposes: 31, 62, 125, 250, 500,
/// 1k, 2k, 4k, 8k and 16k Hz. Kept in step with `nxrt/audio_eq.h`.
pub const EQ_BAND_COUNT: usize = 10;

pub type EqCurve = [f32; EQ_BAND_COUNT];

/// `(key, label, curve, preamp)`. Keys are what `[audio] eq_preset` stores; the
/// labels are what the Audio page shows. The curves and preamps match the
/// engine's presets.
pub const EQ_PRESETS: [(&str, &str, EqCurve, f32); 8] = [
    ("flat", "Flat", [0.0; EQ_BAND_COUNT], 0.0),
    (
        "bass",
        "Bass",
        [7.0, 6.0, 5.0, 3.0, 1.0, 0.0, -1.0, -2.0, -3.0, -4.0],
        0.0,
    ),
    (
        "treble",
        "Treble",
        [-3.0, -2.0, -1.0, 0.0, 0.0, 1.0, 3.0, 5.0, 6.0, 7.0],
        0.0,
    ),
    (
        "vocal",
        "Vocal",
        [-4.0, -2.0, 0.0, 2.0, 4.0, 4.0, 3.0, 1.0, 0.0, -1.0],
        0.0,
    ),
    (
        "warm",
        "Warm",
        [3.0, 2.0, 1.0, 1.0, 0.0, 0.0, -1.0, -1.0, -2.0, -3.0],
        0.0,
    ),
    (
        "v-shape",
        "V-Shape",
        [6.0, 5.0, 3.0, 0.0, -2.0, -2.0, 0.0, 3.0, 5.0, 6.0],
        0.0,
    ),
    (
        "night",
        "Night",
        [-6.0, -4.0, -2.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0, 1.0],
        0.0,
    ),
    (
        "headphones-boost",
        "Headphones Boost",
        [9.5, 6.0, 5.0, -2.5, 1.0, 0.0, -1.0, 7.0, 5.0, 9.5],
        -12.0,
    ),
];

/// The curve for a preset key, or a flat one for `custom`/an unknown key.
pub fn eq_preset_bands(key: &str) -> EqCurve {
    let key = key.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    EQ_PRESETS
        .iter()
        .find(|(name, _, _, _)| *name == key)
        .map(|(_, _, curve, _)| *curve)
        .unwrap_or([0.0; EQ_BAND_COUNT])
}

/// The page label for a preset key. An unknown key is shown as Custom, which is
/// what the F1 menu writes after a band is moved by hand.
pub fn eq_preset_label(key: &str) -> &'static str {
    let key = key.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    EQ_PRESETS
        .iter()
        .find(|(name, _, _, _)| *name == key)
        .map(|(_, label, _, _)| *label)
        .unwrap_or("Custom")
}

/// One action the game understands and the host key bound to it. The pad button is not kept
/// here: the Controls page draws it on the pad map, which is the one controller mapping.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Binding {
    pub action: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    pub profile: String,
    pub deadzone: f32,
    pub vibration: f32,
    pub bindings: Vec<Binding>,
}

pub fn default_bindings() -> Vec<Binding> {
    let b = |action: &str, key: &str| Binding {
        action: action.into(),
        key: key.into(),
    };
    vec![
        b("Confirm", "Enter"),
        b("Cancel", "Escape"),
        b("Menu", "Tab"),
        b("Unit details", "Q"),
        b("Previous unit", "PageUp"),
        b("Next unit", "PageDown"),
        b("Danger zone", "Z"),
        b("Fast forward", "Space"),
        b("End turn", "E"),
        b("Map", "M"),
        b("Cursor up", "W"),
        b("Cursor down", "S"),
        b("Cursor left", "A"),
        b("Cursor right", "D"),
        b("Camera", "Mouse drag"),
    ]
}

impl Default for Input {
    fn default() -> Self {
        Input {
            profile: "Default".into(),
            deadzone: 0.15,
            vibration: 0.8,
            bindings: default_bindings(),
        }
    }
}

/// Update checking and the launcher's own overlay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    /// Ask GitHub for a newer release when the launcher starts.
    pub check: bool,
    /// Include prerelease builds (for example `0.1.48-beta.1`) in the update check. A beta build defaults to true
    /// so it follows the releases feed it was published on; a stable build defaults to false so it stays on the
    /// stable channel until the user turns this on.
    #[serde(default = "default_include_prerelease")]
    pub prerelease: bool,
    /// Set when the user changes the update channel in About. Configs written before this marker exist get the
    /// build's default channel once; after that a saved false is a real opt-out and is kept.
    pub prerelease_chosen: bool,
    /// Ask GameBanana for newer uploads of installed mods when the Mods page
    /// opens. Off by default: the page's Check for updates button asks on demand.
    pub mods: bool,
    /// The tag the user turned down, so a dismissed update is not offered
    /// again on every start.
    pub skipped: String,
    /// Check the official Trinity releases automatically, at most once per
    /// configured interval. Cached answers avoid network traffic on every start.
    pub trinity_check: bool,
    /// Minimum hours between automatic Trinity update checks (1–720).
    pub trinity_check_interval_hours: u32,
}

/// Missing prerelease settings follow the running build: beta builds check the beta channel by default, while
/// stable builds check stable releases only.
fn default_include_prerelease() -> bool {
    crate::updater::is_prerelease_build()
}

/// Move a config written by an older beta build from the old stable default onto the beta channel. A saved true
/// (a stable user who opted in) stays true, and a channel the user chose with the marker stays as chosen.
fn migrate_update_channel(updates: &mut Updates, beta_build: bool) {
    if beta_build && !updates.prerelease_chosen && !updates.prerelease {
        updates.prerelease = true;
    }
}

impl Default for Updates {
    fn default() -> Self {
        Updates {
            check: true,
            prerelease: default_include_prerelease(),
            prerelease_chosen: false,
            mods: false,
            skipped: String::new(),
            trinity_check: true,
            trinity_check_interval_hours: 24,
        }
    }
}

/// Discord Rich Presence while the launcher or game runs. The application id is
/// built into the launcher; this only stores whether the player wants presence.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Discord {
    pub enabled: bool,
}

impl Default for Discord {
    fn default() -> Self {
        Discord {
            // On by default. Presence is a no-op when Discord is not running.
            enabled: true,
        }
    }
}

/// Which of the launcher's own readouts are shown.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Hud {
    /// The frame-time graph on the Diagnostics page.
    pub graph: bool,
}

impl Default for Hud {
    fn default() -> Self {
        Hud { graph: true }
    }
}

/// Navigation presentation the player has chosen. Groups remember whether
/// they are open and the rail can stay compact, so the same layout comes back
/// at the next launch instead of resetting itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NavState {
    /// Icon-only rail instead of the labeled sidebar.
    pub rail: bool,
    /// Group keys that are folded away.
    pub collapsed: Vec<String>,
}

impl Default for NavState {
    fn default() -> Self {
        NavState {
            rail: false,
            collapsed: vec!["system".into(), "settings".into()],
        }
    }
}

/// How much of the launcher the player wants to see. Both modes operate on the
/// same configuration and installation; the mode only changes navigation and
/// the amount of detail a page puts in front of the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InterfaceMode {
    /// The default for a new installation: Play, setup and everyday settings.
    #[default]
    Standard,
    /// Every diagnostic, build and engine control, for players who want them.
    Advanced,
}

impl InterfaceMode {
    pub fn label(self) -> &'static str {
        match self {
            InterfaceMode::Standard => "Standard",
            InterfaceMode::Advanced => "Advanced",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            InterfaceMode::Standard => {
                "Play, setup, saves, mods and everyday graphics and audio settings."
            }
            InterfaceMode::Advanced => {
                "Everything in Standard, plus builds, diagnostics, logs and engine options."
            }
        }
    }
}

/// A named set of mods to switch on together.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ModProfile {
    pub name: String,
    /// Names of the mods that are on in this profile (without the `_` a
    /// switched-off mod carries).
    pub enabled: Vec<String>,
}

/// A named snapshot of the Graphics page for this game. Applying one replaces
/// the graphics settings only; saves, mods and the game installation are not
/// touched. The profile list lives in the launcher config, so it survives
/// restarts and can be switched before Play.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GraphicsProfile {
    pub name: String,
    pub graphics: Graphics,
}

fn clamp_unit(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

/// The Low Memory profile's state: what the user had before it was applied, and
/// what it set, so the previous settings can be restored without touching any
/// section the preset does not own.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GraphicsPreset {
    pub low_memory: bool,
    /// The recommendation was shown and the user said not now; it stays quiet
    /// until it is applied or the card is opened again.
    pub dismissed: bool,
    pub previous: Option<Graphics>,
    pub applied: Option<Graphics>,
}

/// The guided setup's durable position. `step` is the guide's own page, not a
/// claim about the machine: every screen re-checks the real game data, tools
/// and build before it offers to continue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Onboarding {
    pub completed: bool,
    /// Closed without finishing. It stays quiet until Overview's setup card or
    /// Game Setup asks for it again.
    pub dismissed: bool,
    pub step: u8,
    /// Set on the first launch after this field exists, so an older config with
    /// an already chosen game folder is not greeted with first-run setup.
    pub introduced: bool,
}

impl Default for Onboarding {
    fn default() -> Self {
        Onboarding {
            completed: false,
            dismissed: false,
            step: 0,
            introduced: false,
        }
    }
}

/// Thresholds for the Performance Lab's read-only pressure indicator. GPU
/// thresholds are percentage of the driver budget in use; host thresholds are
/// percentage of installed RAM still available. They are deliberately
/// configurable because the right values differ by GPU and workload; the
/// defaults are conservative starting points, not experimentally universal
/// limits. The Lab never changes these values by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lab {
    pub gpu_elevated: u32,
    pub gpu_high: u32,
    pub gpu_critical: u32,
    pub host_elevated: u32,
    pub host_high: u32,
    pub host_critical: u32,
}

impl Default for Lab {
    fn default() -> Self {
        Lab {
            gpu_elevated: 70,
            gpu_high: 85,
            gpu_critical: 95,
            host_elevated: 20,
            host_high: 10,
            host_critical: 5,
        }
    }
}

impl Lab {
    /// Keep the thresholds ordered and inside 1..=100, so a hand-edited
    /// config cannot make "critical" easier than "elevated".
    pub fn normalize(&mut self) {
        let mut gpu = [self.gpu_elevated, self.gpu_high, self.gpu_critical];
        gpu.sort_unstable();
        for v in &mut gpu {
            *v = (*v).clamp(1, 100);
        }
        if gpu[0] == gpu[1] || gpu[1] == gpu[2] {
            let d = Lab::default();
            gpu = [d.gpu_elevated, d.gpu_high, d.gpu_critical];
        }
        self.gpu_elevated = gpu[0];
        self.gpu_high = gpu[1];
        self.gpu_critical = gpu[2];

        let mut host = [self.host_elevated, self.host_high, self.host_critical];
        host.sort_unstable_by(|a, b| b.cmp(a));
        for v in &mut host {
            *v = (*v).clamp(1, 100);
        }
        if host[0] == host[1] || host[1] == host[2] {
            let d = Lab::default();
            host = [d.host_elevated, d.host_high, d.host_critical];
        }
        self.host_elevated = host[0];
        self.host_high = host[1];
        self.host_critical = host[2];
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub paths: Paths,
    pub system: System,
    pub runtime: Runtime,
    pub build: Build,
    pub graphics: Graphics,
    pub performance: Performance,
    pub lab: Lab,
    pub audio: Audio,
    pub input: Input,
    /// Interface colour scheme. An unknown saved theme name falls back to
    /// XiØN instead of discarding the rest of the configuration.
    #[serde(deserialize_with = "theme_or_xion")]
    pub theme: Scheme,
    /// Follow the desktop's light or dark appearance. A config saved before
    /// this setting existed loads with `false`, preserving its saved theme; a
    /// fresh installation starts with `true`.
    #[serde(default)]
    pub theme_follows_system: bool,
    /// The launcher's own language. The game's text and voice language is
    /// `system.language`, reported to the runtime through nn::oe.
    pub ui_language: Language,
    /// Interface and monospace font preferences, font size and UI scale.
    pub fonts: FontSettings,
    pub updates: Updates,
    pub discord: Discord,
    pub graphics_preset: GraphicsPreset,
    /// Named per-game graphics profiles saved from the Graphics page.
    #[serde(default)]
    pub graphics_profiles: Vec<GraphicsProfile>,
    pub hud: Hud,
    pub nav: NavState,
    pub profiles: Vec<ModProfile>,
    /// The profile last applied, for the Mods page.
    pub profile: String,
    /// User-chosen labels for save slots, keyed by profile and then by the
    /// slot path inside that profile. These are display names only: the game
    /// file name and contents are never changed.
    pub slot_names: BTreeMap<String, BTreeMap<String, String>>,
    /// The protagonist portrait chosen for a save profile. `cai`, `dietrich`,
    /// `eshmel`, `leda` or `theodora`; absent means Automatic, which reads the
    /// newest readable slot. Display-only, like the slot labels above.
    pub profile_portraits: BTreeMap<String, String>,
    /// First-run guided setup progress.
    pub onboarding: Onboarding,
    /// How much of the launcher is shown. Standard is the default for a fresh
    /// install; an older config is migrated to Advanced in `load` so existing
    /// users keep the interface they already know.
    pub interface_mode: InterfaceMode,
    /// Hide EmblemWeave when the game starts; the taskbar restores it when the
    /// player comes back. Off by default, so a new install keeps the launcher
    /// visible unless the player asks for this.
    pub minimize_on_play: bool,
    /// Mod safe mode: the next Play starts the game with no code-mod DLLs
    /// loaded. The runtime switch is per launch and does not rewrite `fefw.ini`,
    /// rename, disable or reorder mod folders.
    #[serde(default)]
    pub mod_safe_mode: bool,
    /// Show the runtime's debug console window (fefw.exe). Off by default to
    /// avoid an unwanted console window; on displays the console for troubleshooting.
    /// Logging to fefw.log continues regardless of this setting.
    pub show_debug_console: bool,
    /// Built engine checkouts (as `engine.txt` records them) whose reuse offer was declined. The offer for one folder does not
    /// hide an offer for another, and a declined one stays declined across restarts.
    pub reuse_dismissed: Vec<String>,
    /// Number of consecutive graphics-related launch failures. Reset to 0 on successful launch (first frame presented).
    /// Used to trigger automatic safe mode recovery offer.
    #[serde(default)]
    pub graphics_failure_count: u32,
    /// The last graphics configuration that successfully launched (first frame presented).
    /// Used for rollback when safe mode is triggered.
    #[serde(default)]
    pub last_working_graphics: Option<Graphics>,
    /// The graphics settings that were active when Safe Graphics was applied.
    /// Kept separately from `last_working_graphics`, which must only ever hold
    /// a configuration that actually presented a frame.
    #[serde(default)]
    pub safe_mode_previous: Option<Graphics>,
    /// Handheld interface mode, controller mapping and the last applied
    /// handheld/extension profile with its restore snapshot.
    #[serde(default)]
    pub handheld: crate::handheld::HandheldConfig,
    /// Enable/disable state for launcher extension modules and user packs.
    #[serde(default)]
    pub extensions: crate::extensions::ExtensionPrefs,
}

/// Keep an existing user's full launcher after this field is introduced. A
/// config written before interface modes existed has no `interface_mode` key;
/// someone already using the full launcher should not suddenly lose pages. A
/// genuinely new install has no file and starts with `Config::default`.
fn apply_saved_mode(text: &str, cfg: &mut Config) {
    let has_mode = serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|value| value.get("interface_mode").cloned())
        .is_some();
    if !has_mode {
        cfg.interface_mode = InterfaceMode::Advanced;
    }
}

impl Config {
    /// A brand-new installation: no saved preferences, so appearance follows
    /// the desktop until the player chooses a scheme.
    pub fn fresh() -> Self {
        Config {
            theme_follows_system: true,
            ..Config::default()
        }
    }

    pub fn dir() -> Option<PathBuf> {
        // %APPDATA%\EmblemWeave on Windows, $XDG_CONFIG_HOME/EmblemWeave (else ~/.config/EmblemWeave)
        // elsewhere: platform.rs is the one place that decides, so a build for another platform reads
        // and writes a folder it can actually reach.
        crate::platform::data_root()
    }

    pub fn path() -> Option<PathBuf> {
        Self::dir().map(|d| d.join("config.json"))
    }

    /// Load the config. A missing file is a fresh install; a file that cannot
    /// be parsed is reported, kept on disk under a `.bad` name, and replaced
    /// by defaults so the launcher still starts.
    pub fn load() -> (Config, Option<String>) {
        let Some(path) = Self::path() else {
            return (
                Config::fresh(),
                Some("the launcher's data folder is not set; settings will not persist".into()),
            );
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                match serde_json::from_str::<Config>(&text) {
                    Ok(mut cfg) => {
                        apply_saved_mode(&text, &mut cfg);
                        migrate_update_channel(
                            &mut cfg.updates,
                            crate::updater::is_prerelease_build(),
                        );
                        cfg.audio.normalize();
                        cfg.fonts.normalize();
                        cfg.performance.normalize();
                        cfg.build.normalize();
                        cfg.graphics.normalize();
                        cfg.handheld.normalize();
                        cfg.extensions.normalize();
                        // The DLSS replacement's FidelityFX entry was called "FSR 3" before it named the provider it runs.
                        if cfg.graphics.dlss_upscaler == "FSR 3" {
                            cfg.graphics.dlss_upscaler = "FSR 4 / 3 (FidelityFX)".into();
                        }
                        (cfg, None)
                    }
                    Err(e) => {
                        let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                        (Config::fresh(), Some(format!("config.json could not be read ({e}); it was kept as config.json.bad")))
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::fresh(), None),
            Err(e) => (
                Config::fresh(),
                Some(format!("config.json could not be opened: {e}")),
            ),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or(crate::platform::NO_DATA_DIR)?;
        let dir = path.parent().ok_or("config path has no parent")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        if let Err(e) = write_file_synced(&tmp, json.as_bytes()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("writing {}: {e}", tmp.display()));
        }
        std::fs::rename(&tmp, &path).map_err(|e| format!("replacing {}: {e}", path.display()))
    }

    /// Writable directory for save data, kept apart from the user's dump.
    pub fn save_dir() -> Option<PathBuf> {
        Self::dir().map(|d| d.join("save"))
    }

    /// Writable directory for decoded modules and lift output.
    pub fn work_dir() -> Option<PathBuf> {
        Self::dir().map(|d| d.join("work"))
    }

    /// Save the current graphics settings under `name` (replacing a profile
    /// with the same name, case-insensitively). Empty names are refused.
    pub fn save_graphics_profile(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let mut graphics = self.graphics.clone();
        graphics.normalize();
        match self
            .graphics_profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(name))
        {
            Some(existing) => {
                existing.name = name.to_string();
                existing.graphics = graphics;
            }
            None => self.graphics_profiles.push(GraphicsProfile {
                name: name.to_string(),
                graphics,
            }),
        }
        true
    }

    /// Apply a saved graphics profile. Returns false when no profile has that
    /// name. The applied values are normalized again so a hand-edited config
    /// cannot put the engine outside its documented ranges.
    pub fn apply_graphics_profile(&mut self, name: &str) -> bool {
        let Some(profile) = self
            .graphics_profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
            .cloned()
        else {
            return false;
        };
        self.graphics = profile.graphics;
        self.graphics.normalize();
        true
    }

    /// Delete a saved graphics profile by name.
    pub fn delete_graphics_profile(&mut self, name: &str) -> bool {
        let before = self.graphics_profiles.len();
        self.graphics_profiles
            .retain(|p| !p.name.eq_ignore_ascii_case(name.trim()));
        self.graphics_profiles.len() != before
    }

    /// Apply the Low Memory graphics profile, keeping the settings it replaces.
    /// Returns the settings that actually changed, for the page to name. The
    /// first application snapshots every graphics setting; later applications
    /// keep the original snapshot, so one press restores the player's setup.
    pub fn apply_low_memory(&mut self) -> Vec<String> {
        if !self.graphics_preset.low_memory {
            self.graphics_preset.previous = Some(self.graphics.clone());
        }
        let next = crate::memory::low_memory(&self.graphics);
        let changes = crate::memory::changes(&self.graphics, &next);
        self.graphics = next.clone();
        self.graphics_preset.applied = Some(next);
        self.graphics_preset.low_memory = true;
        self.graphics_preset.dismissed = false;
        changes
    }

    /// Keep the recommendation quiet for this profile. It changes no setting.
    pub fn dismiss_low_memory(&mut self) {
        self.graphics_preset.dismissed = true;
    }

    /// Put back every graphics setting from before the first Low Memory apply.
    pub fn restore_low_memory(&mut self) -> bool {
        let Some(previous) = self.graphics_preset.previous.take() else {
            return false;
        };
        self.graphics = previous;
        self.graphics_preset.low_memory = false;
        self.graphics_preset.applied = None;
        true
    }

    /// Whether a setting changed after the profile was applied, which a restore
    /// would overwrite. The page asks before it does that.
    pub fn low_memory_drifted(&self) -> bool {
        self.graphics_preset.low_memory
            && self
                .graphics_preset
                .applied
                .as_ref()
                .is_some_and(|a| *a != self.graphics)
    }

    /// Record a graphics-related launch failure. Returns true if the failure
    /// count reaches the threshold for offering safe mode (3 consecutive failures).
    pub fn record_graphics_failure(&mut self) -> bool {
        self.graphics_failure_count = self.graphics_failure_count.saturating_add(1);
        self.graphics_failure_count == 3
    }

    /// Record a successful graphics launch (first frame presented). Resets the
    /// failure count and saves the current graphics as the last working config.
    pub fn record_graphics_success(&mut self) {
        self.graphics_failure_count = 0;
        self.last_working_graphics = Some(self.graphics.clone());
    }

    /// Check if safe mode should be offered (3+ consecutive failures).
    pub fn should_offer_safe_mode(&self) -> bool {
        self.graphics_failure_count >= 3
    }

    /// Apply safe graphics configuration, preserving the current (failed) config
    /// for potential restoration. Returns the number of cached files cleared.
    pub fn apply_safe_graphics(&mut self) -> Result<usize, String> {
        self.enter_safe_graphics();
        crate::engine::reset_graphics_on_disk()
    }

    /// Change the in-memory settings without touching disk. Split out so the
    /// rollback/state transitions can be tested without a real game folder.
    fn enter_safe_graphics(&mut self) {
        if self.safe_mode_previous.is_none() {
            self.safe_mode_previous = Some(self.graphics.clone());
        }
        self.graphics = crate::config::safe_graphics();
        self.audio = crate::config::Audio::default();
        self.graphics_failure_count = 0;
    }

    /// Put back the settings that were active before Safe Graphics. The failed
    /// configuration is retained only as the recovery snapshot; it is never
    /// recorded as a working configuration.
    pub fn restore_safe_mode_previous(&mut self) -> bool {
        let Some(previous) = self.safe_mode_previous.take() else {
            return false;
        };
        self.graphics = previous;
        self.graphics_failure_count = 0;
        true
    }

    /// Restore the last working graphics configuration.
    pub fn restore_last_working_graphics(&mut self) -> bool {
        if let Some(working) = self.last_working_graphics.clone() {
            self.graphics = working;
            self.graphics_failure_count = 0;
            true
        } else {
            false
        }
    }
}

/// Unknown or malformed saved theme names fall back to the default XiØN
/// scheme while the other saved settings keep loading normally.
fn theme_or_xion<'de, D>(deserializer: D) -> Result<Scheme, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<Scheme>(value).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_config_without_new_sections_still_loads() {
        let cfg: Config = serde_json::from_str(r#"{"theme":"emblem"}"#).unwrap();
        assert_eq!(cfg.theme, Scheme::Fe);
        assert_eq!(cfg.system.language, "en-US");
        assert_eq!(cfg.ui_language, Language::English);
        assert_eq!(cfg.input.bindings.len(), default_bindings().len());
    }

    #[test]
    fn appearance_follows_the_desktop_only_for_a_fresh_install() {
        assert!(Config::fresh().theme_follows_system);
        let old: Config = serde_json::from_str(r#"{"theme":"ember"}"#).unwrap();
        assert_eq!(old.theme, Scheme::Ember);
        assert!(
            !old.theme_follows_system,
            "an existing saved theme stays explicit"
        );
        let mut chosen = Config::fresh();
        chosen.theme = Scheme::Light;
        chosen.theme_follows_system = false;
        let back: Config = serde_json::from_str(&serde_json::to_string(&chosen).unwrap()).unwrap();
        assert_eq!(back.theme, Scheme::Light);
        assert!(!back.theme_follows_system);
        let following = Config::fresh();
        let back: Config =
            serde_json::from_str(&serde_json::to_string(&following).unwrap()).unwrap();
        assert!(back.theme_follows_system);
    }

    #[test]
    fn recomplauncher_theme_persists_across_config_round_trip() {
        let mut cfg = Config::fresh();
        cfg.theme = Scheme::RecompLauncher;
        cfg.theme_follows_system = false;
        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.theme, Scheme::RecompLauncher);
        assert!(!back.theme_follows_system);
        assert_eq!(Scheme::RecompLauncher.label(), "RecompLauncher");
    }

    #[test]
    fn an_unknown_theme_falls_back_to_xion_without_discarding_settings() {
        let cfg: Config =
            serde_json::from_str(r#"{"theme":"neon_future","performance":{"target_fps":90}}"#)
                .unwrap();
        assert_eq!(cfg.theme, Scheme::Xion);
        assert_eq!(cfg.performance.target_fps, 90);
        let bad: Config =
            serde_json::from_str(r#"{"theme":42,"performance":{"target_fps":75}}"#).unwrap();
        assert_eq!(bad.theme, Scheme::Xion);
        assert_eq!(bad.performance.target_fps, 75);
    }

    #[test]
    fn audio_eq_normalizes_old_and_hand_edited_values() {
        let mut a = Audio::default();
        a.master = 5.0;
        a.eq_preset = " BASS ".into();
        a.eq_bands.clear();
        a.normalize();
        assert_eq!(a.master, 2.0);
        assert_eq!(a.eq_preset, "bass");
        assert_eq!(a.eq_bands, eq_preset_bands("bass").to_vec());

        a.eq_preset = "something_else".into();
        a.eq_bands = vec![99.0; EQ_BAND_COUNT];
        a.normalize();
        assert_eq!(a.eq_preset, "custom");
        assert!(a.eq_bands.iter().all(|db| *db == 12.0));
    }

    #[test]
    fn audio_values_normalize_clamped_and_finite() {
        let defaults = Audio::default();
        let mut a = Audio {
            master: f32::NAN,
            music: f32::INFINITY,
            effects: -0.5,
            voice: 1.5,
            buffer_ms: 0,
            eq_preamp: Some(f32::NAN),
            ..Audio::default()
        };
        a.normalize();
        assert_eq!(a.master, 1.0);
        assert_eq!(a.music, defaults.music);
        assert_eq!(a.effects, 0.0);
        assert_eq!(a.voice, 1.0);
        assert_eq!(a.buffer_ms, AUDIO_BUFFER_MIN_MS);
        assert_eq!(a.eq_preamp, Some(0.0));

        a.master = -1.0;
        a.music = -0.5;
        a.effects = f32::NAN;
        a.voice = f32::NEG_INFINITY;
        a.buffer_ms = 1000;
        a.eq_preamp = Some(99.0);
        a.normalize();
        assert_eq!(a.master, 0.0);
        assert_eq!(a.music, 0.0);
        assert_eq!(a.effects, defaults.effects);
        assert_eq!(a.voice, defaults.voice);
        assert_eq!(a.buffer_ms, AUDIO_BUFFER_MAX_MS);
        assert_eq!(a.eq_preamp, Some(12.0));

        a.buffer_ms = 75;
        a.normalize();
        assert_eq!(a.buffer_ms, 75);
    }

    #[test]
    fn update_channel_defaults_to_the_build_channel_and_keeps_a_saved_choice() {
        let beta = crate::updater::is_prerelease_build();
        assert_eq!(Updates::default().prerelease, beta);

        // A config written before the prerelease setting existed follows the build channel, and an explicit
        // save of the other channel is kept after a reload.
        let old: Config = serde_json::from_str(r#"{"updates":{"check":true}}"#).unwrap();
        assert_eq!(old.updates.prerelease, beta);
        let mut chosen = Updates::default();
        chosen.prerelease = !beta;
        chosen.prerelease_chosen = true;
        let back: Updates = serde_json::from_str(&serde_json::to_string(&chosen).unwrap()).unwrap();
        assert_eq!(back.prerelease, !beta);
        assert!(back.prerelease_chosen);
    }

    #[test]
    fn an_old_beta_config_moves_to_the_beta_channel_but_a_chosen_opt_out_is_kept() {
        // Older beta builds saved prerelease false without a choice marker. That old default moves to the beta
        // channel; a user who turned the channel off with the marker keeps false.
        let mut old_beta = Updates {
            prerelease: false,
            prerelease_chosen: false,
            ..Updates::default()
        };
        migrate_update_channel(&mut old_beta, true);
        assert!(old_beta.prerelease);

        let mut chosen_off = Updates {
            prerelease: false,
            prerelease_chosen: true,
            ..Updates::default()
        };
        migrate_update_channel(&mut chosen_off, true);
        assert!(!chosen_off.prerelease);

        // Stable builds keep false by default, and an old stable opt-in stays on the beta channel.
        let mut stable = Updates {
            prerelease: false,
            prerelease_chosen: false,
            ..Updates::default()
        };
        migrate_update_channel(&mut stable, false);
        assert!(!stable.prerelease);
        let mut opted_in = Updates {
            prerelease: true,
            prerelease_chosen: false,
            ..Updates::default()
        };
        migrate_update_channel(&mut opted_in, false);
        assert!(opted_in.prerelease);
    }

    #[test]
    fn config_round_trips() {
        let mut cfg = Config::default();
        cfg.system.user_name = "XiØN".into();
        cfg.graphics.frame_limit = 120;
        cfg.interface_mode = InterfaceMode::Advanced;
        cfg.ui_language = Language::Japanese;
        cfg.build.cpu_variant = "fma".into();
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.system.user_name, "XiØN");
        assert_eq!(back.graphics.frame_limit, 120);
        assert_eq!(back.interface_mode, InterfaceMode::Advanced);
        assert_eq!(back.ui_language, Language::Japanese);
        assert_eq!(back.build.cpu_variant, "fma");
    }

    #[test]
    fn build_cpu_target_defaults_to_auto_and_normalizes_hand_edited_values() {
        let cfg: Config = serde_json::from_str(r#"{"theme":"emblem"}"#).unwrap();
        assert_eq!(cfg.build.cpu_variant, "auto");

        let mut build = Build {
            cpu_variant: " V3 ".into(),
        };
        build.normalize();
        assert_eq!(build.cpu_variant, "v3");

        build.cpu_variant = "FMA".into();
        build.normalize();
        assert_eq!(build.cpu_variant, "fma");

        build.cpu_variant = "compat".into();
        build.normalize();
        assert_eq!(build.cpu_variant, "auto");
    }

    #[test]
    fn a_new_config_starts_in_standard_mode() {
        assert_eq!(Config::default().interface_mode, InterfaceMode::Standard);
    }

    #[test]
    fn a_config_from_before_interface_modes_keeps_the_advanced_interface() {
        let mut old = Config::default();
        apply_saved_mode(r#"{"system":{},"graphics":{}}"#, &mut old);
        assert_eq!(old.interface_mode, InterfaceMode::Advanced);

        let mut current = Config::default();
        apply_saved_mode(r#"{"interface_mode":"standard"}"#, &mut current);
        assert_eq!(current.interface_mode, InterfaceMode::Standard);
    }

    #[test]
    fn show_debug_console_defaults_to_false() {
        let cfg = Config::default();
        assert!(
            !cfg.show_debug_console,
            "show_debug_console should default to false"
        );
    }

    #[test]
    fn windows_hdr_defaults_validates_and_round_trips() {
        let mut g = Graphics::default();
        assert_eq!(g.windows_hdr, "Preserve");
        g.windows_hdr = " auto ".into();
        g.normalize();
        assert_eq!(g.windows_hdr, "Auto");
        g.windows_hdr = "sometimes".into();
        g.normalize();
        assert_eq!(g.windows_hdr, "Preserve");
        g.windows_hdr = "On".into();
        let back: Graphics = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(back.windows_hdr, "On");
    }

    #[test]
    fn show_debug_console_round_trips() {
        let mut cfg = Config::default();
        cfg.show_debug_console = true;
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(back.show_debug_console);
    }

    #[test]
    fn an_old_config_without_show_debug_console_defaults_to_false() {
        // Config from before this field existed should default to false
        let cfg: Config = serde_json::from_str(r#"{"theme":"emblem"}"#).unwrap();
        assert!(!cfg.show_debug_console);
    }

    #[test]
    fn graphics_normalization_clamps_domains_and_impossible_combinations() {
        let mut g = Graphics::default();
        g.resolution = String::new();
        g.display_mode = "borderless-ish".into();
        g.vsync = true;
        g.frame_limit = 1;
        g.aspect = "wide".into();
        g.render_scale = 99.0;
        g.scene_scale = 0;
        g.upscaling = "Off".into();
        g.frame_gen = "FSR 3 Frame Generation".into();
        g.upscale_quality = "Native".into();
        g.sharpening = "extreme".into();
        g.quality = "cinematic".into();
        g.astc_quality = "lossless".into();
        g.compile_threads = 500;
        g.compile_priority = "instant".into();
        g.present_guard = "maybe".into();
        g.video_decoder = "dav1d (CPU)".into();
        g.video_hwaccel = true;
        g.normalize();

        assert_eq!(g.resolution, "Native display");
        assert_eq!(g.display_mode, "Borderless window");
        assert_eq!(g.frame_limit, 24);
        assert_eq!(g.aspect, "16:9");
        assert_eq!(g.render_scale, 1.0);
        assert_eq!(g.scene_scale, 25);
        assert_eq!(
            g.frame_gen, "Off",
            "frame generation without an upscaler is not a valid request"
        );
        assert_eq!(g.upscale_quality, "Native");
        assert_eq!(g.sharpening, "Default");
        assert_eq!(g.quality, "Original");
        assert_eq!(g.astc_quality, "High");
        assert_eq!(g.compile_threads, 8);
        assert_eq!(g.compile_priority, "Idle");
        assert_eq!(g.present_guard, "Automatic");
        assert!(!g.video_hwaccel, "the CPU decoder cannot use D3D11VA");
    }

    #[test]
    fn mod_safe_mode_defaults_off_and_roundtrips() {
        let old: Config = serde_json::from_str("{}").unwrap();
        assert!(!old.mod_safe_mode, "an older config starts in normal mode");
        let mut c = Config::default();
        c.mod_safe_mode = true;
        let json = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert!(back.mod_safe_mode);
        assert!(json.contains("\"mod_safe_mode\":true"), "{json}");
    }

    #[test]
    fn safe_graphics_preserves_the_failed_config_and_never_calls_it_working() {
        let mut c = Config::default();
        let working = Graphics::default();
        c.last_working_graphics = Some(working.clone());
        c.graphics.render_scale = 1.75;
        c.graphics.upscaling = "DLSS".into();
        let failed = c.graphics.clone();

        for _ in 0..3 {
            c.record_graphics_failure();
        }
        assert!(c.should_offer_safe_mode());
        c.enter_safe_graphics();

        assert_eq!(c.graphics, safe_graphics());
        assert_eq!(c.safe_mode_previous.as_ref(), Some(&failed));
        assert_eq!(c.last_working_graphics.as_ref(), Some(&working));
        assert_eq!(c.graphics_failure_count, 0);
        assert!(!c.should_offer_safe_mode());

        assert!(c.restore_safe_mode_previous());
        assert_eq!(c.graphics, failed);
        assert!(c.safe_mode_previous.is_none());
        assert!(!c.restore_safe_mode_previous());
    }

    #[test]
    fn graphics_profiles_save_apply_delete_and_normalize_effects() {
        let mut c = Config::default();
        c.graphics.postfx_effect = "retro_crt".into();
        c.graphics.postfx_scanline_strength = 0.7;
        c.graphics.postfx_scanline_count = 720.0;
        c.graphics.postfx_contrast = 1.1;
        c.graphics.postfx_gameboy_block_size = 4.0;
        c.graphics
            .vk_layers
            .insert("VK_LAYER_example".into(), "on".into());
        assert!(c.save_graphics_profile("CRT"));
        assert!(
            !c.save_graphics_profile("   "),
            "empty profile names are refused"
        );

        c.graphics = Graphics::default();
        assert_eq!(c.graphics.postfx_effect, "none");
        assert!(
            c.apply_graphics_profile("crt"),
            "profile matching is case-insensitive"
        );
        assert_eq!(c.graphics.postfx_effect, "retro_crt");
        assert_eq!(c.graphics.postfx_scanline_count, 720.0);
        assert_eq!(
            c.graphics
                .vk_layers
                .get("VK_LAYER_example")
                .map(String::as_str),
            Some("on")
        );
        assert!(!c.apply_graphics_profile("missing"));
        assert!(c.delete_graphics_profile("CRT"));
        assert!(c.graphics_profiles.is_empty());
        assert!(!c.delete_graphics_profile("CRT"));

        // Invalid persisted values are normalized instead of reaching the runtime.
        c.graphics.postfx_effect = "bogus".into();
        c.graphics.postfx_scanline_count = 99999.0;
        c.graphics.postfx_gameboy_palette = 9;
        c.graphics
            .vk_layers
            .insert("VK_LAYER_bad".into(), "bogus".into());
        c.graphics.normalize();
        assert_eq!(c.graphics.postfx_effect, "none");
        assert_eq!(c.graphics.postfx_scanline_count, 1200.0);
        assert_eq!(c.graphics.postfx_gameboy_palette, 1);
        assert!(!c.graphics.vk_layers.contains_key("VK_LAYER_bad"));
    }

    #[test]
    fn the_failure_threshold_only_notifies_when_crossed() {
        let mut c = Config::default();
        assert!(!c.record_graphics_failure());
        assert!(!c.record_graphics_failure());
        assert!(c.record_graphics_failure());
        assert!(
            !c.record_graphics_failure(),
            "the offer is not repeated for every later failure"
        );
        assert!(c.should_offer_safe_mode());

        c.graphics.render_scale = 0.75;
        c.record_graphics_success();
        assert_eq!(c.graphics_failure_count, 0);
        assert_eq!(c.last_working_graphics.as_ref(), Some(&c.graphics));
        assert!(!c.should_offer_safe_mode());
    }
}
