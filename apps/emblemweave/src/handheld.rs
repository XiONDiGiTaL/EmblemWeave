//! Handheld interface mode and hardware-aware performance profiles.
//!
//! The profiles only change settings the launcher already writes to the
//! engine's own ini files. They never touch TDP, clock speeds, fan curves,
//! display refresh, audio routing, saves, mods or system files. Every value is
//! inside the engine's normal validation range, and an applied profile keeps a
//! snapshot for one-press restore (the same pattern as the Low Memory profile).

use crate::config::{Config, Graphics, Performance};
use crate::device::DeviceProfile;
use crate::extensions::ProfilePatch;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How the handheld layout is selected. `Auto` follows detection (a handheld
/// or Steam Gaming Mode); `On` can be used on any Linux desktop with a gamepad;
/// `Off` keeps the full desktop rail even on a Deck.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandheldMode {
    #[default]
    Auto,
    On,
    Off,
}

impl HandheldMode {
    pub const ALL: [HandheldMode; 3] = [HandheldMode::Auto, HandheldMode::On, HandheldMode::Off];

    pub fn label(self) -> &'static str {
        match self {
            HandheldMode::Auto => "Auto",
            HandheldMode::On => "On",
            HandheldMode::Off => "Off",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            HandheldMode::Auto => "Use the handheld layout on a handheld or in Steam Gaming Mode; keep the desktop layout elsewhere.",
            HandheldMode::On => "Use the handheld layout on this desktop too: controller-first tabs, large targets and a simplified home.",
            HandheldMode::Off => "Keep the full desktop rail and layout even on a handheld or in Gaming Mode.",
        }
    }
}

/// Whether the handheld interface should be shown for this session. Explicit
/// `--handheld` / `--desktop` command-line flags win for that run, then the
/// saved mode, then the detected device and Gaming Mode.
pub fn effective_handheld_ui(
    mode: HandheldMode,
    profile: &DeviceProfile,
    cli_override: Option<bool>,
) -> bool {
    if let Some(force) = cli_override {
        return force;
    }
    match mode {
        HandheldMode::On => true,
        HandheldMode::Off => false,
        HandheldMode::Auto => profile.handheld_ui_default(),
    }
}

/// Saved handheld settings, including the restore snapshot for the last
/// applied profile. All fields have serde defaults so older configs load.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HandheldConfig {
    pub mode: HandheldMode,
    /// The launcher reads the gamepad for focus navigation and page changes.
    pub controller_navigation: bool,
    /// Exchange Confirm and Back between the bottom and right face buttons.
    pub swap_face_buttons: bool,
    /// The built-in profile label, "Custom", an "Extension: …" label, or empty.
    pub applied_profile: String,
    pub previous_graphics: Option<Graphics>,
    pub previous_performance: Option<Performance>,
    pub applied_graphics: Option<Graphics>,
    pub applied_performance: Option<Performance>,
}

impl Default for HandheldConfig {
    fn default() -> Self {
        HandheldConfig {
            mode: HandheldMode::Auto,
            // Controller focus navigation is on by default on Linux, where it
            // is part of the handheld support. Windows keeps its existing
            // keyboard/mouse behavior unless the player turns it on.
            controller_navigation: cfg!(target_os = "linux"),
            swap_face_buttons: false,
            applied_profile: String::new(),
            previous_graphics: None,
            previous_performance: None,
            applied_graphics: None,
            applied_performance: None,
        }
    }
}

impl HandheldConfig {
    /// Validate restored config data. Snapshots must exist as a graphics and
    /// performance pair, because restore puts both back together. A label is
    /// trimmed and bounded; an inconsistent snapshot is dropped rather than
    /// letting a broken config block the Handheld page.
    pub fn normalize(&mut self) {
        self.applied_profile = self.applied_profile.trim().chars().take(160).collect();
        if self.previous_graphics.is_some() != self.previous_performance.is_some() {
            self.previous_graphics = None;
            self.previous_performance = None;
        }
        if self.applied_graphics.is_some() != self.applied_performance.is_some() {
            self.applied_graphics = None;
            self.applied_performance = None;
        }
        // Restore puts these snapshots back directly, so validate them with
        // the same rules as the live configuration when loading a config.
        if let (Some(g), Some(p)) = (
            self.previous_graphics.as_mut(),
            self.previous_performance.as_mut(),
        ) {
            g.normalize();
            p.normalize();
        }
        if let (Some(g), Some(p)) = (
            self.applied_graphics.as_mut(),
            self.applied_performance.as_mut(),
        ) {
            g.normalize();
            p.normalize();
        }
    }

    fn snapshot_before(&mut self, g: &Graphics, p: &Performance) {
        if self.previous_graphics.is_none() || self.previous_performance.is_none() {
            self.previous_graphics = Some(g.clone());
            self.previous_performance = Some(p.clone());
        }
    }
}

/// The built-in handheld profiles. Each is a set of ordinary engine settings;
/// the snapshot keeps a restore path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    BatteryEfficiency,
    Balanced,
    Performance,
    MaximumPerformance,
    Quality,
    Custom,
}

impl Profile {
    pub const ALL: [Profile; 6] = [
        Profile::BatteryEfficiency,
        Profile::Balanced,
        Profile::Performance,
        Profile::MaximumPerformance,
        Profile::Quality,
        Profile::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Profile::BatteryEfficiency => "Battery Efficiency",
            Profile::Balanced => "Balanced",
            Profile::Performance => "Performance",
            Profile::MaximumPerformance => "Maximum Performance",
            Profile::Quality => "Quality",
            Profile::Custom => "Custom",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Profile::BatteryEfficiency => {
                "30 fps cap, 0.67× render scale with FSR 1.0, Fast texture preparation and one idle shader thread. Lowest GPU and CPU load for battery play."
            }
            Profile::Balanced => {
                "40 fps cap, 0.80× render scale with FSR 1.0, adaptive mip bias and moderate upload budgets. Pair it with a 40 Hz or 120 Hz display mode where the compositor offers one."
            }
            Profile::Performance => {
                "60 fps cap, 0.85× render scale with FSR 1.0, High texture quality and shorter upload budgets. For plugged-in play or lighter scenes."
            }
            Profile::MaximumPerformance => {
                "Frame cap follows the known panel ceiling (90 fps on Steam Deck OLED, 60 on LCD; 60 on other handhelds, 120 on desktop). 0.75× render scale with FSR 1.0 and the Aggressive performance policy. Uses more power."
            }
            Profile::Quality => {
                "60 fps cap at native 1.0× render scale with upscaling off, High texture quality and sharpening, and a 100% scene scale. Sharper picture at higher GPU cost, with the same battery-safe shader settings."
            }
            Profile::Custom => {
                "Keep the current settings and tune them by hand on Graphics and Performance. Audio, controls, saves and mods are never changed by a profile."
            }
        }
    }

    /// Suggested maximum frame limit for Maximum Performance. It uses the known
    /// panel ceiling when the device is identifiable and otherwise a
    /// conservative 60 on handhelds and 120 on desktop. It never changes the
    /// compositor refresh rate.
    pub fn max_performance_frame_limit(device: &DeviceProfile) -> u32 {
        if let Some(hz) = device.panel_refresh_hz() {
            return hz.clamp(24, 240);
        }
        if device.is_handheld {
            60
        } else {
            120
        }
    }

    /// Build the settings for this profile from the current configuration,
    /// preserving fields a profile does not own (audio, controls, mods, saves,
    /// GPU choice, ReShade, video decoder, debug keys and so on). `Custom`
    /// returns the current values unchanged.
    pub fn settings(
        self,
        base_graphics: &Graphics,
        base_performance: &Performance,
        device: &DeviceProfile,
    ) -> (Graphics, Performance) {
        let mut g = base_graphics.clone();
        let mut p = base_performance.clone();
        if self == Profile::Custom {
            return (g, p);
        }

        // Common handheld baseline: native display in a borderless window,
        // vsync on for even pacing, spatial FSR 1.0 (works on any Vulkan GPU
        // with no vendor DLL), frame generation off, and the existing
        // performance controller enabled. Expensive optional frame generation
        // is never turned on by a profile.
        g.resolution = "Native display".into();
        g.display_mode = "Borderless window".into();
        g.vsync = true;
        g.upscaling = "FSR 1.0".into();
        g.sharpening = "Default".into();
        g.frame_gen = "Off".into();
        g.quality = "Original".into();
        g.compile_priority = "Idle".into();
        g.compile_eco = true;

        p.controller = true;
        p.stability = true;
        p.scene_profiles = true;
        p.tex_prep = true;
        p.lean_draws = true;
        p.prewarm = true;
        p.gpl = true;

        match self {
            Profile::BatteryEfficiency => {
                g.frame_limit = 30;
                g.render_scale = 0.67;
                g.scene_scale = 70;
                g.sharpening = "Low".into();
                g.astc_quality = "Fast".into();
                g.compile_threads = 1;
                p.mode = "Conservative".into();
                p.target_fps = 30;
                p.adaptive_mip = true;
                p.max_mip_bias = 1.0;
                p.staging_ring_mb = 128;
                p.pool_upload_ms = 4;
                p.tex_prep_threads = 1;
                p.tex_prep_mb = 512;
                p.residency = "On".into();
                p.residency_percent = 65;
            }
            Profile::Balanced => {
                g.frame_limit = 40;
                g.render_scale = 0.80;
                g.scene_scale = 80;
                g.astc_quality = "Fast".into();
                g.compile_threads = 2;
                p.mode = "Balanced".into();
                p.target_fps = 40;
                p.adaptive_mip = true;
                p.max_mip_bias = 0.75;
                p.staging_ring_mb = 192;
                p.pool_upload_ms = 5;
                p.tex_prep_threads = 0;
                p.tex_prep_mb = 768;
                p.residency = "Automatic".into();
                p.residency_percent = 75;
            }
            Profile::Performance => {
                g.frame_limit = 60;
                g.render_scale = 0.85;
                g.scene_scale = 90;
                g.astc_quality = "High".into();
                g.compile_threads = 2;
                p.mode = "Balanced".into();
                p.target_fps = 60;
                p.adaptive_mip = false;
                p.max_mip_bias = 0.75;
                p.staging_ring_mb = 256;
                p.pool_upload_ms = 6;
                p.tex_prep_threads = 0;
                p.tex_prep_mb = 1024;
                p.residency = "Automatic".into();
                p.residency_percent = 80;
            }
            Profile::MaximumPerformance => {
                let cap = Self::max_performance_frame_limit(device);
                g.frame_limit = cap;
                g.render_scale = 0.75;
                g.scene_scale = 100;
                g.astc_quality = "High".into();
                g.compile_threads = 3;
                g.compile_priority = "Normal".into();
                p.mode = "Aggressive".into();
                p.target_fps = cap;
                p.adaptive_mip = false;
                p.max_mip_bias = 0.5;
                p.staging_ring_mb = 384;
                p.pool_upload_ms = 8;
                p.tex_prep_threads = 0;
                p.tex_prep_mb = 1024;
                p.residency = "Automatic".into();
                p.residency_percent = 85;
            }
            Profile::Quality => {
                g.frame_limit = 60;
                g.render_scale = 1.0;
                g.upscaling = "Off".into();
                g.scene_scale = 100;
                g.sharpening = "High".into();
                g.astc_quality = "High".into();
                g.compile_threads = 2;
                g.compile_priority = "Idle".into();
                g.compile_eco = true;
                p.mode = "Balanced".into();
                p.target_fps = 60;
                p.adaptive_mip = false;
                p.max_mip_bias = 0.75;
                p.staging_ring_mb = 256;
                p.pool_upload_ms = 6;
                p.tex_prep_threads = 0;
                p.tex_prep_mb = 1024;
                p.residency = "Automatic".into();
                p.residency_percent = 80;
            }
            Profile::Custom => {}
        }
        g.normalize();
        p.normalize();
        (g, p)
    }
}

/// A readable list of performance fields a profile changes. Graphics changes
/// reuse the existing `memory::changes` wording and add display, frame limit,
/// vsync, sharpening and quality when they differ.
pub fn performance_changes(before: &Performance, after: &Performance) -> Vec<String> {
    let mut out = Vec::new();
    if before.mode != after.mode {
        out.push(format!(
            "Performance policy: {} (was {})",
            after.mode, before.mode
        ));
    }
    if before.target_fps != after.target_fps {
        out.push(format!(
            "Performance target: {} fps (was {} fps)",
            after.target_fps, before.target_fps
        ));
    }
    if before.adaptive_mip != after.adaptive_mip
        || (before.max_mip_bias - after.max_mip_bias).abs() > 0.001
    {
        out.push(format!(
            "Adaptive mip: {} at {:.2} bias (was {} at {:.2})",
            if after.adaptive_mip { "on" } else { "off" },
            after.max_mip_bias,
            if before.adaptive_mip { "on" } else { "off" },
            before.max_mip_bias
        ));
    }
    if before.staging_ring_mb != after.staging_ring_mb {
        out.push(format!(
            "Staging ring: {} MB (was {} MB)",
            after.staging_ring_mb, before.staging_ring_mb
        ));
    }
    if before.pool_upload_ms != after.pool_upload_ms {
        out.push(format!(
            "Upload budget: {} ms (was {} ms)",
            after.pool_upload_ms, before.pool_upload_ms
        ));
    }
    if before.tex_prep_mb != after.tex_prep_mb || before.tex_prep_threads != after.tex_prep_threads
    {
        out.push(format!(
            "Texture preparation: {} MB, {} thread(s) (was {} MB, {} thread(s))",
            after.tex_prep_mb,
            if after.tex_prep_threads == 0 {
                "auto".to_string()
            } else {
                after.tex_prep_threads.to_string()
            },
            before.tex_prep_mb,
            if before.tex_prep_threads == 0 {
                "auto".to_string()
            } else {
                before.tex_prep_threads.to_string()
            }
        ));
    }
    if before.residency != after.residency || before.residency_percent != after.residency_percent {
        out.push(format!(
            "Texture residency: {} at {}% (was {} at {}%)",
            after.residency, after.residency_percent, before.residency, before.residency_percent
        ));
    }
    out
}

/// Every changed setting for one profile application, for the page preview
/// and the notification. Only values that actually changed are listed.
pub fn changes(
    before_g: &Graphics,
    before_p: &Performance,
    after_g: &Graphics,
    after_p: &Performance,
) -> Vec<String> {
    let mut out = Vec::new();
    if before_g.display_mode != after_g.display_mode {
        out.push(format!(
            "Display mode: {} (was {})",
            after_g.display_mode, before_g.display_mode
        ));
    }
    let mut graphics = crate::memory::changes(before_g, after_g);
    if before_g.vsync != after_g.vsync {
        graphics.push(format!(
            "VSync: {} (was {})",
            if after_g.vsync { "on" } else { "off" },
            if before_g.vsync { "on" } else { "off" }
        ));
    }
    if before_g.frame_limit != after_g.frame_limit {
        graphics.push(format!(
            "Frame limit: {} fps (was {} fps)",
            after_g.frame_limit, before_g.frame_limit
        ));
    }
    if before_g.sharpening != after_g.sharpening {
        graphics.push(format!(
            "Sharpening: {} (was {})",
            after_g.sharpening, before_g.sharpening
        ));
    }
    if before_g.quality != after_g.quality {
        graphics.push(format!(
            "Quality mode: {} (was {})",
            after_g.quality, before_g.quality
        ));
    }
    out.extend(graphics);
    out.extend(performance_changes(before_p, after_p));
    out
}

impl Config {
    fn snapshot_before_handheld(&mut self) {
        self.handheld
            .snapshot_before(&self.graphics, &self.performance);
    }

    /// Apply a built-in handheld profile and update the restore snapshot.
    /// Returns the changed settings for the UI message; `Custom` changes no
    /// settings and only marks the selection as manual.
    pub fn apply_handheld_profile(
        &mut self,
        profile: Profile,
        device: &DeviceProfile,
    ) -> Vec<String> {
        if profile == Profile::Custom {
            self.handheld.applied_profile = Profile::Custom.label().into();
            return Vec::new();
        }
        self.snapshot_before_handheld();
        let before_g = self.graphics.clone();
        let before_p = self.performance.clone();
        let (next_g, next_p) = profile.settings(&self.graphics, &self.performance, device);
        let changed = changes(&before_g, &before_p, &next_g, &next_p);
        self.graphics = next_g;
        self.performance = next_p;
        self.handheld.applied_profile = profile.label().into();
        self.handheld.applied_graphics = Some(self.graphics.clone());
        self.handheld.applied_performance = Some(self.performance.clone());
        changed
    }

    /// Apply a named profile from an enabled user extension. The patch has
    /// already been validated; it passes through config normalization too.
    pub fn apply_extension_profile(
        &mut self,
        extension_name: &str,
        profile_name: &str,
        patch: &ProfilePatch,
    ) -> Vec<String> {
        self.snapshot_before_handheld();
        let before_g = self.graphics.clone();
        let before_p = self.performance.clone();
        patch.apply(&mut self.graphics, &mut self.performance);
        let changed = changes(&before_g, &before_p, &self.graphics, &self.performance);
        self.handheld.applied_profile = format!("Extension: {extension_name} / {profile_name}")
            .chars()
            .take(160)
            .collect();
        self.handheld.applied_graphics = Some(self.graphics.clone());
        self.handheld.applied_performance = Some(self.performance.clone());
        changed
    }

    /// Restore the Graphics and Performance values kept before the first
    /// profile application. Both are restored together because profiles can
    /// touch both sections. Returns false when no complete snapshot exists.
    pub fn restore_handheld_profile(&mut self) -> bool {
        let (Some(g), Some(p)) = (
            self.handheld.previous_graphics.take(),
            self.handheld.previous_performance.take(),
        ) else {
            self.handheld.previous_graphics = None;
            self.handheld.previous_performance = None;
            self.handheld.applied_graphics = None;
            self.handheld.applied_performance = None;
            self.handheld.applied_profile.clear();
            return false;
        };
        self.graphics = g;
        self.performance = p;
        self.handheld.applied_profile.clear();
        self.handheld.applied_graphics = None;
        self.handheld.applied_performance = None;
        true
    }

    /// True when settings changed after a profile was applied, which a restore
    /// would overwrite. The page asks before restoring in that case.
    pub fn handheld_profile_drifted(&self) -> bool {
        let h = &self.handheld;
        !h.applied_profile.is_empty()
            && h.applied_profile != Profile::Custom.label()
            && (h
                .applied_graphics
                .as_ref()
                .is_some_and(|g| *g != self.graphics)
                || h.applied_performance
                    .as_ref()
                    .is_some_and(|p| *p != self.performance))
    }
}

/// `--size` helper for handheld runs: the Deck panel is 1280 × 800, while
/// other handhelds commonly use 1280 × 720. This is only a default capture
/// size, never a display mode change.
pub fn default_window_size(profile: &DeviceProfile, handheld_ui: bool) -> [f32; 2] {
    if handheld_ui {
        if profile.panel_refresh_hz().is_some() || profile.is_steam_deck {
            [1280.0, 800.0]
        } else {
            [1280.0, 720.0]
        }
    } else {
        [1440.0, 900.0]
    }
}

/// How often the launcher polls the pad while controller navigation or the
/// handheld UI is active. The Linux reader thread updates the shared state as
/// events arrive; this cadence lets focus and hotplug changes appear promptly
/// without spinning the render loop.
pub fn poll_interval() -> Duration {
    Duration::from_millis(50)
}

/// Repaint cadence for the controller poll. The handheld layout and a recent
/// controller action poll at 20 Hz; a desktop with an idle pad uses 4 Hz and a
/// disconnected pad 1 Hz, so controller support does not pin a desktop to a
/// continuous 20 Hz repaint just because a gamepad is plugged in.
pub fn controller_poll_interval(
    handheld_ui: bool,
    connected: bool,
    recent_action: bool,
) -> Duration {
    if handheld_ui || (connected && recent_action) {
        poll_interval()
    } else if connected {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn profile(deck: bool, gaming: bool) -> DeviceProfile {
        let mut p = DeviceProfile::default();
        p.is_handheld = deck;
        p.is_steam_deck = deck;
        p.gaming_mode = gaming;
        p
    }

    fn oled() -> DeviceProfile {
        let mut p = DeviceProfile::default();
        p.is_steam_deck = true;
        p.is_handheld = true;
        p.deck_model = Some(crate::device::DeckModel::Oled);
        p
    }

    #[test]
    fn mode_selection_follows_detection_and_allows_manual_override() {
        let deck = profile(true, false);
        let desktop = profile(false, false);
        let gaming = profile(false, true);
        assert!(effective_handheld_ui(HandheldMode::Auto, &deck, None));
        assert!(!effective_handheld_ui(HandheldMode::Auto, &desktop, None));
        assert!(effective_handheld_ui(HandheldMode::Auto, &gaming, None));
        assert!(effective_handheld_ui(HandheldMode::On, &desktop, None));
        assert!(!effective_handheld_ui(HandheldMode::Off, &deck, None));
        assert!(!effective_handheld_ui(
            HandheldMode::On,
            &desktop,
            Some(false)
        ));
        assert!(effective_handheld_ui(HandheldMode::Off, &deck, Some(true)));
    }

    #[test]
    fn every_profile_keeps_normalized_ranges_and_preserves_owned_fields() {
        let deck_lcd = profile(true, false);
        let mut base_g = Graphics::default();
        base_g.gpu = "Discrete".into();
        base_g.re_shade = true;
        base_g.video_decoder = "FFmpeg (libavcodec)".into();
        base_g.heap_import_private = true;
        let mut base_p = Performance::default();
        base_p.reshade_theme = true;
        base_p.scene_override = "Combat".into();
        for spec in Profile::ALL {
            let (g, p) = spec.settings(&base_g, &base_p, &deck_lcd);
            assert_eq!(g.gpu, "Discrete", "{spec:?} must not own the GPU picker");
            assert!(g.re_shade, "{spec:?} must not turn ReShade off");
            assert_eq!(g.video_decoder, "FFmpeg (libavcodec)");
            assert!(g.heap_import_private);
            assert!(p.reshade_theme);
            assert_eq!(p.scene_override, "Combat");
            assert_eq!(g.frame_gen, "Off");
            let mut norm_g = g.clone();
            let mut norm_p = p.clone();
            norm_g.normalize();
            norm_p.normalize();
            assert_eq!(norm_g, g, "{spec:?} graphics must already be normalized");
            assert_eq!(norm_p, p, "{spec:?} performance must already be normalized");
            assert!((0.5..=2.0).contains(&g.render_scale));
            assert!((25..=100).contains(&g.scene_scale));
            assert!((24..=360).contains(&g.frame_limit));
        }
        // Custom leaves the base untouched.
        let (g, p) = Profile::Custom.settings(&base_g, &base_p, &deck_lcd);
        assert_eq!(g, base_g);
        assert_eq!(p, base_p);
    }

    #[test]
    fn handheld_profiles_are_ordered_by_load() {
        let deck = profile(true, false);
        let base_g = Graphics::default();
        let base_p = Performance::default();
        let (battery_g, battery_p) = Profile::BatteryEfficiency.settings(&base_g, &base_p, &deck);
        let (balanced_g, balanced_p) = Profile::Balanced.settings(&base_g, &base_p, &deck);
        let (perf_g, perf_p) = Profile::Performance.settings(&base_g, &base_p, &deck);
        let (quality_g, quality_p) = Profile::Quality.settings(&base_g, &base_p, &deck);
        assert_eq!(battery_g.frame_limit, 30);
        assert_eq!(balanced_g.frame_limit, 40);
        assert_eq!(perf_g.frame_limit, 60);
        assert_eq!(quality_g.frame_limit, 60);
        assert!(battery_g.render_scale < balanced_g.render_scale);
        assert!(balanced_g.render_scale < perf_g.render_scale);
        assert!(perf_g.render_scale < quality_g.render_scale);
        assert_eq!(quality_g.upscaling, "Off");
        assert_eq!(quality_g.sharpening, "High");
        assert_eq!(quality_g.scene_scale, 100);
        assert_eq!(quality_p.target_fps, 60);
        assert_eq!(quality_p.mode, "Balanced");
        // Every built-in profile except Custom must change at least one real setting from the defaults.
        for spec in Profile::ALL {
            if spec != Profile::Custom {
                let base_g = Graphics::default();
                let base_p = Performance::default();
                let (profile_g, profile_p) = spec.settings(&base_g, &base_p, &deck);
                assert!(
                    !changes(&base_g, &base_p, &profile_g, &profile_p).is_empty(),
                    "{spec:?}"
                );
            }
        }
        assert_eq!(battery_p.target_fps, 30);
        assert_eq!(balanced_p.target_fps, 40);
        assert_eq!(perf_p.target_fps, 60);
        assert!(battery_g.frame_limit < balanced_g.frame_limit);
        assert!(balanced_g.frame_limit < perf_g.frame_limit);
    }

    #[test]
    fn maximum_performance_uses_the_known_panel_ceiling() {
        let oled = oled();
        let mut lcd = DeviceProfile::default();
        lcd.is_steam_deck = true;
        lcd.is_handheld = true;
        lcd.is_handheld = true;
        lcd.deck_model = Some(crate::device::DeckModel::Lcd);
        let mut unknown_deck = DeviceProfile::default();
        unknown_deck.is_steam_deck = true;
        unknown_deck.is_handheld = true;
        unknown_deck.deck_model = Some(crate::device::DeckModel::Unknown);
        let mut other_handheld = DeviceProfile::default();
        other_handheld.is_handheld = true;
        let desktop = DeviceProfile::default();

        assert_eq!(Profile::max_performance_frame_limit(&oled), 90);
        assert_eq!(Profile::max_performance_frame_limit(&lcd), 60);
        assert_eq!(Profile::max_performance_frame_limit(&unknown_deck), 60);
        assert_eq!(Profile::max_performance_frame_limit(&other_handheld), 60);
        assert_eq!(Profile::max_performance_frame_limit(&desktop), 120);
        let (g, p) = Profile::MaximumPerformance.settings(
            &Graphics::default(),
            &Performance::default(),
            &oled,
        );
        assert_eq!(g.frame_limit, 90);
        assert_eq!(p.target_fps, 90);
        assert_eq!(p.mode, "Aggressive");
    }

    #[test]
    fn profile_application_keeps_a_snapshot_for_restore_and_detects_drift() {
        let mut c = Config::default();
        c.audio.master = 0.6;
        c.input.bindings[0].key = "K".into();
        c.graphics.frame_limit = 144;
        let original_g = c.graphics.clone();
        let original_p = c.performance.clone();

        let changed = c.apply_handheld_profile(Profile::Balanced, &profile(true, false));
        assert!(!changed.is_empty());
        assert_eq!(c.graphics.frame_limit, 40);
        assert_eq!(c.performance.target_fps, 40);
        assert_eq!(c.handheld.applied_profile, "Balanced");
        assert_eq!(c.handheld.previous_graphics.as_ref(), Some(&original_g));
        assert_eq!(c.handheld.previous_performance.as_ref(), Some(&original_p));
        assert!(!c.handheld_profile_drifted());
        // Applying another profile keeps the original snapshot.
        c.apply_handheld_profile(Profile::BatteryEfficiency, &profile(true, false));
        assert_eq!(c.graphics.frame_limit, 30);
        assert_eq!(c.handheld.previous_graphics.as_ref(), Some(&original_g));

        // User edits after applying count as drift.
        c.graphics.frame_limit = 55;
        assert!(c.handheld_profile_drifted());
        assert!(c.restore_handheld_profile());
        assert_eq!(c.graphics, original_g);
        assert_eq!(c.performance, original_p);
        assert!(c.handheld.applied_profile.is_empty());
        assert!(!c.handheld_profile_drifted());
        assert!(!c.restore_handheld_profile(), "no second restore");
        // Audio and controls were never touched.
        assert_eq!(c.audio.master, 0.6);
        assert_eq!(c.input.bindings[0].key, "K");
    }

    #[test]
    fn custom_is_a_no_op_but_marks_manual_tuning() {
        let mut c = Config::default();
        let before_g = c.graphics.clone();
        let before_p = c.performance.clone();
        let changed = c.apply_handheld_profile(Profile::Custom, &profile(true, false));
        assert!(changed.is_empty());
        assert_eq!(c.graphics, before_g);
        assert_eq!(c.performance, before_p);
        assert_eq!(c.handheld.applied_profile, "Custom");
        assert!(!c.handheld_profile_drifted());
        c.graphics.frame_limit = 30;
        assert!(!c.handheld_profile_drifted());
    }

    #[test]
    fn extension_profile_uses_the_same_snapshot_and_restore() {
        let mut c = Config::default();
        let original_g = c.graphics.clone();
        let original_p = c.performance.clone();
        let patch: ProfilePatch = serde_json::from_value(serde_json::json!({
            "graphics": {"frame_limit": 36, "render_scale": 0.72, "upscaling": "FSR 1.0"},
            "performance": {"target_fps": 36, "residency": "On"}
        }))
        .unwrap();
        let changed = c.apply_extension_profile("Night Mode", "Quiet", &patch);
        assert!(!changed.is_empty());
        assert_eq!(c.graphics.frame_limit, 36);
        assert!((c.graphics.render_scale - 0.72).abs() < 0.001);
        assert_eq!(c.performance.residency, "On");
        assert_eq!(c.handheld.applied_profile, "Extension: Night Mode / Quiet");
        assert!(!c.handheld_profile_drifted());
        assert!(c.restore_handheld_profile());
        assert_eq!(c.graphics, original_g);
        assert_eq!(c.performance, original_p);
    }

    #[test]
    fn changes_name_only_settings_that_differ() {
        let base_g = Graphics::default();
        let base_p = Performance::default();
        let deck = profile(true, false);
        let (g, p) = Profile::Balanced.settings(&base_g, &base_p, &deck);
        let changed = changes(&base_g, &base_p, &g, &p);
        assert!(changed.iter().any(|c| c.contains("Frame limit: 40 fps")));
        assert!(changed.iter().any(|c| c.contains("Render scale: 0.80")));
        assert!(changed.iter().any(|c| c.contains("Upscaling: FSR 1.0")));
        assert!(changed
            .iter()
            .any(|c| c.contains("Performance policy: Balanced")));
        // A no-op has no entries.
        assert!(changes(&g, &p, &g, &p).is_empty());
    }

    #[test]
    fn old_config_loads_handheld_defaults_and_roundtrips() {
        let old: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(old.handheld.mode, HandheldMode::Auto);
        assert_eq!(
            old.handheld.controller_navigation,
            cfg!(target_os = "linux"),
            "old configs get controller navigation on Linux, where it is part of the handheld layout"
        );
        assert!(!old.handheld.swap_face_buttons);
        assert!(old.handheld.applied_profile.is_empty());
        assert!(old.extensions.disabled.is_empty());

        let mut c = Config::default();
        c.handheld.mode = HandheldMode::On;
        c.handheld.swap_face_buttons = true;
        c.handheld.applied_profile = "Balanced".into();
        c.handheld.previous_graphics = Some(Graphics::default());
        c.handheld.previous_performance = Some(Performance::default());
        let text = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.handheld.mode, HandheldMode::On);
        assert!(back.handheld.swap_face_buttons);
        assert_eq!(back.handheld.applied_profile, "Balanced");
        assert!(text.contains("\"mode\":\"on\""));
    }

    #[test]
    fn normalize_drops_half_snapshots_and_bounds_label() {
        let mut h = HandheldConfig::default();
        h.previous_graphics = Some(Graphics::default());
        h.applied_performance = Some(Performance::default());
        h.applied_profile = format!(" {} ", "x".repeat(300));
        h.normalize();
        assert!(h.previous_graphics.is_none());
        assert!(h.previous_performance.is_none());
        assert!(h.applied_performance.is_none());
        assert!(h.applied_graphics.is_none());
        assert_eq!(h.applied_profile.len(), 160);
        // Snapshots that do survive are normalized like live settings.
        let mut g = Graphics::default();
        g.frame_limit = 9999;
        let mut p = Performance::default();
        p.target_fps = 1;
        h.previous_graphics = Some(g);
        h.previous_performance = Some(p);
        h.normalize();
        let g = h.previous_graphics.unwrap();
        let p = h.previous_performance.unwrap();
        assert!((24..=360).contains(&g.frame_limit));
        assert!((24..=360).contains(&p.target_fps));
    }

    #[test]
    fn controller_poll_interval_is_slower_on_idle_desktop() {
        assert_eq!(
            controller_poll_interval(true, false, false),
            poll_interval()
        );
        assert_eq!(controller_poll_interval(false, true, true), poll_interval());
        assert_eq!(
            controller_poll_interval(false, true, false),
            Duration::from_millis(250)
        );
        assert_eq!(
            controller_poll_interval(false, false, false),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn default_window_size_matches_handheld_panels() {
        let oled = oled();
        assert_eq!(default_window_size(&oled, true), [1280.0, 800.0]);
        let mut other = profile(true, false);
        other.is_steam_deck = false;
        other.deck_model = None;
        assert_eq!(default_window_size(&other, true), [1280.0, 720.0]);
        let desktop = profile(false, false);
        assert_eq!(default_window_size(&desktop, true), [1280.0, 720.0]);
        assert_eq!(default_window_size(&desktop, false), [1440.0, 900.0]);
    }
}
