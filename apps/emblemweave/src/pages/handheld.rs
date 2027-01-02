//! Handheld: Steam Deck/SteamOS detection, Steam and Gamescope integration,
//! handheld performance profiles and the lightweight extension registry.
//!
//! The page shares the desktop widgets and design system. The handheld layout
//! reaches it from the bottom navigation; it is also available from the
//! desktop rail so every control can be used with keyboard, mouse or touch.

use crate::device::{DeviceProfile, Platform};
use crate::extensions::{
    self, State, CONTROLLER_NAV, GAMESCOPE_HELPER, HANDHELD_PROFILES, STEAM_INTEGRATION,
};
use crate::handheld::{self, HandheldMode, Profile};
use crate::pages::Page;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui;

/// The large bottom tabs in handheld mode. All are available in Standard mode;
/// every remaining page is one tap away in the page grid at the bottom of the
/// Handheld page.
pub const HANDHELD_TABS: [Page; 8] = [
    Page::Overview,
    Page::Setup,
    Page::Mods,
    Page::Graphics,
    Page::Performance,
    Page::Controls,
    Page::Appearance,
    Page::Handheld,
];

/// Short labels for the bottom navigation, where eight tabs share one row.
pub fn tab_label(page: Page) -> &'static str {
    match page {
        Page::Overview => "Home",
        Page::Setup => "Setup",
        Page::Mods => "Mods",
        Page::Graphics => "Graphics",
        Page::Performance => "Perf",
        Page::Controls => "Controls",
        Page::Appearance => "Settings",
        Page::Handheld => "Handheld",
        other => other.label(),
    }
}

pub fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Overview => "Play, status and quick actions",
        Page::Setup => "Game data, engine and Steam shortcut",
        Page::Saves => "Back up, restore and edit save slots",
        Page::Mods => "Install, enable and manage mods",
        Page::Cheats => "Cheat codes and unit tools",
        Page::Recompile => "Rebuild the game code and shaders",
        Page::Graphics => "Resolution, scaling, upscaling and display",
        Page::Performance => "Engine workload and frame pacing",
        Page::Lab => "System profile, benchmark and checks",
        Page::Audio => "Volume, music, effects and voice",
        Page::Controls => "Keyboard and gamepad bindings",
        Page::Appearance => "Theme, language, fonts and interface mode",
        Page::Diagnostics => "Runtime checks and reports",
        Page::Troubleshoot => "Fixes for common problems",
        Page::Log => "Read weavecore.log",
        Page::About => "Version, updates and credits",
        Page::Requirements => "Build tools and dependencies",
        Page::Handheld => "Device, Steam, profiles and extensions",
        Page::Features => "Install and verify optional enhancements",
    }
}

fn changes_summary(changes: &[String]) -> String {
    if changes.is_empty() {
        return "no settings changed".into();
    }
    if changes.len() <= 3 {
        return changes.join("; ");
    }
    format!(
        "{}; … and {} more change{}",
        changes[..2].join("; "),
        changes.len() - 2,
        if changes.len() - 2 == 1 { "" } else { "s" }
    )
}

fn state_tone(state: &State) -> Tone {
    match state {
        State::Enabled => Tone::Ok,
        State::Disabled => Tone::Neutral,
        State::Unavailable(_) | State::Incompatible(_) => Tone::Warn,
        State::Invalid(_) => Tone::Bad,
    }
}

fn state_detail(state: &State) -> Option<String> {
    match state {
        State::Unavailable(missing) => Some(format!(
            "Missing required capability: {}. The pack stays off until this session or machine provides it.",
            missing.join(", ")
        )),
        State::Incompatible(api) => Some(format!(
            "Built for extension API version {api}; this launcher supports version {}. It was skipped safely.",
            extensions::API_VERSION
        )),
        State::Invalid(reason) => Some(format!("Not loaded: {reason}")),
        _ => None,
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let pal = app.config.theme.palette();
    widgets::page_header(
        ui,
        &pal,
        "Handheld",
        "Device detection for Windows desktops, laptops, Steam Deck and Linux handhelds, Steam and Gamescope helpers, hardware-aware profiles and lightweight extensions.",
    );
    let device = app.device.clone();

    // ---------------------------------------------------------------- Status
    widgets::section(ui, &pal, "Status and notifications", |ui| {
        let (readiness, tone) = crate::pages::overview::readiness(app);
        widgets::status_line(
            ui,
            &pal,
            tone,
            readiness,
            &format!(
                "{} · {} controller",
                if app.handheld_ui() {
                    "Handheld layout"
                } else {
                    "Desktop layout"
                },
                if app.controller_connected {
                    "connected"
                } else if device.controller_available() {
                    "listed, waiting for input"
                } else {
                    "not connected"
                }
            ),
        );
        let active: Option<(String, f32)> = app
            .jobs
            .iter()
            .find(|j| !j.finished() && j.kind != crate::jobs::JobKind::Detect)
            .map(|j| {
                let snapshot = j.snapshot(|pr| (pr.message.clone(), pr.fraction));
                snapshot
            });
        if let Some((message, fraction)) = active {
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text(format!("Task: {message} ({:.0}%)", fraction * 100.0))
                    .size(12.5)
                    .color(pal.body),
            );
        }
        let recent: Vec<(String, String, Tone)> = app
            .activity
            .iter()
            .rev()
            .take(4)
            .map(|a| (a.at.clone(), a.text.clone(), a.tone))
            .collect();
        if !recent.is_empty() {
            ui.add_space(6.0);
            for (at, text, tone) in recent {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        crate::i18n::text(at)
                            .font(theme::mono(11.0))
                            .color(pal.muted),
                    );
                    ui.label(crate::i18n::text(text).size(12.0).color(tone.color(&pal)));
                });
            }
        }
        ui.add_space(6.0);
        ui.label(
            crate::i18n::text(
                "Toasts and confirmations also appear over every page. An active build or repair task stays in the status bar with its progress and Cancel.",
            )
            .size(12.0)
            .color(pal.muted),
        );
    });

    // --------------------------------------------------------- Device / session
    widgets::section(ui, &pal, "Device and session", |ui| {
        ui.horizontal_wrapped(|ui| {
            widgets::button(ui, &pal, "Refresh detection", true)
                .on_hover_text(crate::i18n::tr(
                    "Re-read os-release, DMI, Steam, Gamescope, DRM mode, controller list and mount information. No files are changed.",
                ))
                .clicked()
                .then(|| {
                    app.refresh_device();
                    app.notify("Device and session detection refreshed", Tone::Neutral);
                });
            widgets::pill(
                ui,
                &pal,
                &device.mobility_label(),
                if device.is_handheld {
                    Tone::Accent
                } else if device.is_laptop {
                    Tone::Ok
                } else {
                    Tone::Neutral
                },
            );
            if let Some(battery) = device.battery_label() {
                widgets::pill(
                    ui,
                    &pal,
                    &battery,
                    if device.battery_external_power == Some(false) {
                        Tone::Warn
                    } else {
                        Tone::Neutral
                    },
                );
            }
            if device.is_steamos {
                widgets::pill(ui, &pal, "SteamOS", Tone::Accent);
            }
            if device.platform == Platform::Linux {
                if device.gaming_mode {
                    widgets::pill(ui, &pal, "Gaming Mode", Tone::Ok);
                } else {
                    widgets::pill(ui, &pal, "Desktop Mode", Tone::Neutral);
                }
            }
        });
        ui.add_space(8.0);
        // A tower is not a handheld: say so once and keep the handheld-only
        // controls off below, rather than letting a desktop user apply a
        // battery profile or a Gamescope option that cannot work there.
        if !device.is_handheld {
            widgets::pending_note(
                ui,
                &pal,
                if device.is_laptop {
                    "Laptop detected: this is not a handheld. Steam Deck and Gamescope options stay off on this machine; battery-aware profiles under Handheld performance profiles apply here."
                } else {
                    "Desktop PC detected: this is not a handheld. Handheld-only controls (Steam Deck and Gamescope helpers, handheld and battery profiles) are disabled on this machine; graphics and performance settings stay on their own pages."
                },
            );
            ui.add_space(8.0);
        }
        let rows: Vec<(&str, String, String)> = vec![
            (
                "Device",
                device.device_name.clone(),
                if device.is_steam_deck {
                    format!(
                        "DMI {} {} · panel {}",
                        device.dmi_vendor,
                        device.dmi_product,
                        device
                            .panel_refresh_hz()
                            .map(|hz| format!("{hz} Hz maximum"))
                            .unwrap_or_else(|| "refresh not reported".into())
                    )
                } else {
                    // The value above already names the machine when SMBIOS has
                    // a real product name: do not repeat it, show the signals
                    // that classified it (chassis, battery) beside it.
                    let hardware = format!("{} {}", device.dmi_vendor, device.dmi_product)
                        .trim()
                        .to_string();
                    let mut parts: Vec<String> = Vec::new();
                    if !hardware.is_empty() && hardware != device.device_name {
                        parts.push(hardware);
                    }
                    if let Some(kind) = device.chassis_label() {
                        parts.push(format!(
                            "SMBIOS chassis type {} ({kind})",
                            device.chassis_type.unwrap_or(0)
                        ));
                    }
                    if let Some(battery) = device.battery_label() {
                        parts.push(battery);
                    }
                    parts.join(" · ")
                },
            ),
            (
                "Operating system",
                device.os_label(),
                if !device.os_version.is_empty() {
                    device.os_version.clone()
                } else {
                    match device.platform {
                        Platform::Windows => "Windows".into(),
                        Platform::Other => "Version not reported".into(),
                        Platform::Linux => "Linux".into(),
                    }
                },
            ),
            (
                "Session",
                format!(
                    "{} · {}",
                    device.session.label(),
                    device.desktop.label()
                ),
                if device.platform == Platform::Windows {
                    "A normal Windows desktop session. Gaming Mode and Gamescope are Linux-only.".into()
                } else {
                    format!(
                        "Display server: {}{}",
                        device.session_type_label(),
                        if device.gamescope_session {
                            " · Gamescope environment present"
                        } else {
                            ""
                        }
                    )
                },
            ),
            (
                "Display",
                device.display_label(),
                if device.platform == Platform::Windows {
                    "Primary display resolution reported by Windows. The launcher never changes display modes or refresh rates.".into()
                } else {
                    "Read from the active DRM connector when available. The launcher never changes display modes or refresh rates.".into()
                },
            ),
            (
                "Steam",
                if device.steam_installed {
                    "Installed".into()
                } else {
                    "Not found".into()
                },
                device
                    .steam_root
                    .as_ref()
                    .map(|r| r.display().to_string())
                    .unwrap_or_else(|| "No Steam folder in the usual user locations.".into()),
            ),
            (
                "Launch origin",
                if device.steam_launch {
                    "Launched from Steam".into()
                } else {
                    "Not launched by Steam".into()
                },
                if device.steam_launch {
                    "SteamClientLaunch=1 is present; the launcher uses the same pages and keeps running while the game runs."
                } else {
                    "Start the shortcut from Steam to use the same flow from Game Mode."
                }
                .into(),
            ),
            (
                "Controller",
                device.controller_summary(),
                if app.controller_connected {
                    "A live gamepad is reporting input to the launcher.".into()
                } else if device.controller_available() {
                    if device.platform == Platform::Windows {
                        "XInput reports a controller; press a button to wake it.".into()
                    } else {
                        "The kernel lists a readable gamepad; press a button to wake its event stream.".into()
                    }
                } else if device.platform == Platform::Windows {
                    "Keyboard, mouse and touch always work; XInput controllers are detected automatically.".into()
                } else {
                    "Keyboard, mouse and touch always work. No permission change is required to launch.".into()
                },
            ),
            (
                "System partition",
                match device.root_read_only {
                    Some(true) => "Read-only (as reported)".into(),
                    Some(false) => "Writable (as reported)".into(),
                    None => {
                        if device.platform == Platform::Windows {
                            "Not applicable on Windows".into()
                        } else {
                            "Not reported".into()
                        }
                    }
                },
                if device.platform == Platform::Windows {
                    "Windows has no /proc/mounts. EmblemWeave stays in user space and never changes system files.".into()
                } else if device.is_steamos {
                    "SteamOS protects its system image. EmblemWeave stays in user space and never asks you to disable read-only mode or use pacman.".into()
                } else {
                    "Mount status comes from /proc/mounts; ordinary detection needs no elevated rights.".into()
                },
            ),
            (
                "User data folder",
                device
                    .data_root
                    .as_ref()
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| "Unavailable".into()),
                match device.data_writable {
                    Some(true) => "Writable by this user; settings, saves and extensions live here.".into(),
                    Some(false) => "The data folder is not writable by this user. Use portable mode or choose a folder this user can write.".into(),
                    None => if device.platform == Platform::Windows {
                        "Next to the launcher in portable mode, otherwise under %APPDATA%.".into()
                    } else {
                        "Next to the launcher in portable mode, otherwise under XDG_CONFIG_HOME or HOME.".into()
                    },
                },
            ),
        ];
        for (label, value, detail) in rows {
            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    crate::i18n::text(label)
                        .font(theme::semibold(12.0))
                        .color(pal.muted),
                );
                ui.label(crate::i18n::text(value).color(pal.ink).size(13.0));
            });
            ui.label(crate::i18n::text(detail).size(12.0).color(pal.body));
        }
        ui.add_space(8.0);
        widgets::pending_note(
            ui,
            &pal,
            if device.platform == Platform::Windows {
                "Detection reads the Windows version, SMBIOS system and chassis data, the battery and power state, and XInput controllers; Steam is looked up in its usual install folders. EmblemWeave has not been validated on every laptop or handheld model; review these signals on your device."
            } else {
                "Detection combines independent signals instead of trusting one variable: os-release, DMI, the SMBIOS chassis type, session variables, Steam paths, Gamescope, DRM mode and the kernel input list. EmblemWeave has not been validated on physical Steam Deck hardware; review these signals on your device."
            },
        );
        ui.add_space(6.0);
        ui.label(
            crate::i18n::text("Detection evidence")
                .font(theme::semibold(12.0))
                .color(pal.muted),
        );
        for line in &device.evidence {
            ui.label(
                crate::i18n::text(format!("• {line}"))
                    .size(11.5)
                    .color(pal.muted),
            );
        }
    });

    // ------------------------------------------------------- Layout / controls
    let mut mode = app.config.handheld.mode;
    let mut controller_nav = app.config.handheld.controller_navigation;
    let mut swap_face = app.config.handheld.swap_face_buttons;
    let before_mode = mode;
    let before_nav = controller_nav;
    let before_swap = swap_face;
    let nav_extension = app.extensions.is_enabled(CONTROLLER_NAV);
    let effective = app.handheld_ui();
    widgets::section(ui, &pal, "Handheld interface and controller", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                crate::i18n::text("Interface mode")
                    .font(theme::semibold(12.5))
                    .color(pal.muted),
            );
            egui::ComboBox::from_id_salt("handheld-mode")
                .selected_text(crate::i18n::tr(mode.label()))
                .width(150.0)
                .show_ui(ui, |ui| {
                    for option in HandheldMode::ALL {
                        ui.selectable_value(&mut mode, option, crate::i18n::tr(option.label()));
                    }
                });
            widgets::pill(
                ui,
                &pal,
                if effective {
                    "Handheld layout active"
                } else {
                    "Desktop layout active"
                },
                if effective {
                    Tone::Accent
                } else {
                    Tone::Neutral
                },
            );
        });
        ui.label(crate::i18n::text(mode.detail()).size(12.5).color(pal.body));
        if app.force_handheld.is_some() {
            ui.label(
                crate::i18n::text("A command-line flag (--handheld or --desktop) overrides the saved mode for this run.")
                    .size(12.0)
                    .color(pal.warn),
            );
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(nav_extension, |ui| {
                if widgets::toggle(ui, &pal, &mut controller_nav).changed() {}
            });
            ui.label(
                crate::i18n::text("Controller navigation")
                    .color(pal.ink)
                    .size(13.0),
            );
            widgets::pill(
                ui,
                &pal,
                if controller_nav && nav_extension {
                    "On"
                } else {
                    "Off"
                },
                if controller_nav && nav_extension {
                    Tone::Ok
                } else {
                    Tone::Neutral
                },
            );
        });
        ui.label(
            crate::i18n::text(
                "D-pad or left stick moves focus; bottom face button confirms; right face button goes back; LB/RB change page; Start/Menu opens or leaves this hub. Keyboard, mouse and touch keep working at all times.",
            )
            .size(12.0)
            .color(pal.body),
        );
        if !nav_extension {
            ui.label(
                crate::i18n::text("The Controller navigation extension is disabled below. Enable it to use the gamepad in the launcher.")
                    .size(12.0)
                    .color(pal.warn),
            );
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(controller_nav && nav_extension, |ui| {
                if widgets::toggle(ui, &pal, &mut swap_face).changed() {}
            });
            ui.label(
                crate::i18n::text("Swap Confirm and Back face buttons")
                    .color(pal.ink)
                    .size(13.0),
            );
        });
        ui.label(
            crate::i18n::text(
                "Off uses the standard position mapping: bottom button (A / Cross) confirms, right button (B / Circle) backs out. On swaps the right button confirms and the bottom button backs out, matching a Nintendo-style preference. Steam Input's gamepad template exposes Deck controls in these standard positions.",
            )
            .size(12.0)
            .color(pal.body),
        );
        ui.add_space(4.0);
        ui.label(
            crate::i18n::text(
                "Text entry still uses the system or Steam on-screen keyboard; the launcher does not draw a fake keyboard. Touch taps work on buttons, tiles, toggles and lists.",
            )
            .size(12.0)
            .color(pal.muted),
        );
    });
    if mode != before_mode {
        app.config.handheld.mode = mode;
        app.notify(
            format!("Handheld interface mode: {}", mode.label()),
            Tone::Neutral,
        );
        ui.ctx().request_repaint();
    }
    if controller_nav != before_nav {
        app.config.handheld.controller_navigation = controller_nav;
        app.controller_nav.reset();
        app.notify(
            format!(
                "Controller navigation {}",
                if controller_nav {
                    "enabled"
                } else {
                    "disabled"
                }
            ),
            Tone::Neutral,
        );
    }
    if swap_face != before_swap {
        app.config.handheld.swap_face_buttons = swap_face;
        app.controller_nav.reset();
        app.notify(
            format!(
                "Face buttons: {}",
                if swap_face {
                    "right confirms, bottom backs"
                } else {
                    "bottom confirms, right backs"
                }
            ),
            Tone::Neutral,
        );
    }

    // ------------------------------------------------------ Steam integration
    #[cfg(target_os = "linux")]
    steam_section(app, ui, &pal, &device);
    #[cfg(not(target_os = "linux"))]
    widgets::section(ui, &pal, "Steam and launch", |ui| {
        ui.label(
            crate::i18n::text(
                "Steam Gaming Mode and non-Steam shortcut integration are available in the Linux build. Windows behaviour is unchanged.",
            )
            .size(12.5)
            .color(pal.body),
        );
    });

    // ------------------------------------------------------------- Gamescope
    if device.platform != Platform::Linux {
        widgets::section(ui, &pal, "Gamescope and presentation", |ui| {
            ui.label(
                crate::i18n::text(
                    "Gamescope is a Linux compositor. It is not available on Windows, so this section is disabled on this machine.",
                )
                .size(12.5)
                .color(pal.muted),
            );
        });
    } else if app.extensions.is_enabled(GAMESCOPE_HELPER) {
        let advice = crate::gamescope::advice(&device);
        widgets::section(ui, &pal, "Gamescope and presentation", |ui| {
            let (tone, label) = match &advice {
                crate::gamescope::Advice::InGamingMode => (Tone::Ok, "Session Gamescope"),
                crate::gamescope::Advice::AlreadyInSession => {
                    (Tone::Ok, "Gamescope session active")
                }
                crate::gamescope::Advice::Available { .. } => {
                    (Tone::Accent, "Desktop launch option")
                }
                crate::gamescope::Advice::Missing => (Tone::Neutral, "Not installed"),
            };
            widgets::status_line(ui, &pal, tone, label, advice.title());
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text(advice.detail())
                    .size(12.5)
                    .color(pal.body),
            );
            if let Some(command) = advice.command() {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(pal.bg_deep)
                    .stroke(egui::Stroke::new(1.0_f32, pal.line))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                crate::i18n::text(command)
                                    .font(theme::mono(12.0))
                                    .color(pal.ink),
                            );
                            if widgets::button(ui, &pal, "Copy command", true).clicked() {
                                ui.ctx().copy_text(command.to_string());
                                app.notify("Copied Gamescope launch option", Tone::Neutral);
                            }
                        });
                    });
                ui.add_space(4.0);
                ui.label(
                    crate::i18n::text(
                        "This is an optional desktop convenience. It never changes VRR, HDR, the refresh rate or your Steam settings by itself, and Game Mode users should not wrap the game again.",
                    )
                    .size(12.0)
                    .color(pal.muted),
                );
            }
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text(
                    "MAKO-style spatial scaling is already available in Graphics as MAKO (spatial) and as FSR 1.0 in the profiles. Expensive frame generation is left off by every profile on handhelds; enabling it is optional and depends on the driver.",
                )
                .size(12.0)
                .color(pal.muted),
            );
        });
    } else {
        widgets::section(ui, &pal, "Gamescope and presentation", |ui| {
            ui.label(
                crate::i18n::text("The Gamescope helper extension is disabled below.")
                    .size(12.5)
                    .color(pal.muted),
            );
        });
    }

    // ------------------------------------------------------ Performance profiles
    if !device.is_portable() {
        widgets::section(ui, &pal, "Handheld performance profiles", |ui| {
            ui.label(
                crate::i18n::text(
                    "These profiles are for handhelds and laptops. This desktop PC keeps the standard settings on the Graphics and Performance pages.",
                )
                .size(12.5)
                .color(pal.muted),
            );
            profile_restore_row(app, ui, &pal);
        });
    } else if app.extensions.is_enabled(HANDHELD_PROFILES) {
        widgets::section(ui, &pal, "Handheld performance profiles", |ui| {
            if let Some(battery) = device.battery_label() {
                widgets::status_line(
                    ui,
                    &pal,
                    if device.battery_external_power == Some(false) {
                        Tone::Accent
                    } else {
                        Tone::Neutral
                    },
                    &battery,
                    if device.is_laptop {
                        "Laptop power state: Battery Efficiency keeps the lowest GPU and CPU load."
                    } else {
                        "Battery-aware profile: Battery Efficiency."
                    },
                );
                ui.add_space(6.0);
            }
            ui.horizontal_wrapped(|ui| {
                let applied = app.config.handheld.applied_profile.clone();
                widgets::pill(
                    ui,
                    &pal,
                    if applied.is_empty() {
                        "No profile applied"
                    } else {
                        applied.as_str()
                    },
                    if applied.is_empty() {
                        Tone::Neutral
                    } else {
                        Tone::Accent
                    },
                );
                if app.config.handheld_profile_drifted() {
                    widgets::pill(ui, &pal, "Edited after applying", Tone::Warn);
                }
            });
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text(
                    "Profiles change existing graphics and performance settings only, within the engine's normal ranges, for the next Play. They never touch TDP, CPU/GPU clocks, fan curves, display refresh, audio, controls, saves, mods or system files, and no elevation is needed. The previous settings are kept for restore.",
                )
                .size(12.0)
                .color(pal.body),
            );
            ui.add_space(6.0);
            let applied_label = app.config.handheld.applied_profile.clone();
            let mut apply: Option<Profile> = None;
            for spec in Profile::ALL {
                egui::Frame::new()
                    .fill(pal.bg_deep)
                    .stroke(egui::Stroke::new(1.0_f32, pal.line))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                crate::i18n::text(spec.label())
                                    .font(theme::semibold(14.0))
                                    .color(pal.ink),
                            );
                            if applied_label.eq_ignore_ascii_case(spec.label()) {
                                widgets::pill(ui, &pal, "Applied", Tone::Ok);
                            }
                            if spec == Profile::BatteryEfficiency && device.is_portable() {
                                widgets::pill(
                                    ui,
                                    &pal,
                                    if device.battery_external_power == Some(false) {
                                        "On battery"
                                    } else {
                                        "Battery"
                                    },
                                    Tone::Accent,
                                );
                            }
                            if spec == Profile::Custom {
                                if widgets::button(ui, &pal, "Use current settings", true)
                                    .on_hover_text(crate::i18n::tr(
                                        "Keeps every current setting and marks the profile as manual tuning.",
                                    ))
                                    .clicked()
                                {
                                    apply = Some(spec);
                                }
                            } else if widgets::button(ui, &pal, "Apply", true)
                                .on_hover_text(crate::i18n::tr(
                                    "Applies this profile's settings now and keeps a restore snapshot. The next Play writes them to the engine's ini files.",
                                ))
                                .clicked()
                            {
                                apply = Some(spec);
                            }
                        });
                        ui.label(
                            crate::i18n::text(spec.description())
                                .size(12.0)
                                .color(pal.body),
                        );
                    });
                ui.add_space(5.0);
            }
            if let Some(spec) = apply {
                if spec == Profile::Custom {
                    let _ = app.config.apply_handheld_profile(spec, &device);
                    app.notify(
                        "Profile marked Custom; current settings are kept",
                        Tone::Neutral,
                    );
                } else {
                    let changes = app.config.apply_handheld_profile(spec, &device);
                    if changes.is_empty() {
                        app.notify(
                            format!("{} already matches the current settings", spec.label()),
                            Tone::Neutral,
                        );
                    } else {
                        app.notify(
                            format!("{} applied: {}", spec.label(), changes_summary(&changes)),
                            Tone::Ok,
                        );
                    }
                }
                app.note(
                    format!("Handheld profile selected: {}", spec.label()),
                    Tone::Neutral,
                );
            }
            profile_restore_row(app, ui, &pal);
        });
    } else {
        widgets::section(ui, &pal, "Handheld performance profiles", |ui| {
            ui.label(
                crate::i18n::text("The Handheld performance profiles extension is disabled below.")
                    .size(12.5)
                    .color(pal.muted),
            );
            // A user extension profile can still have saved a snapshot while
            // the built-in profile module is off; keep its restore available.
            profile_restore_row(app, ui, &pal);
        });
    }

    // ------------------------------------------------------------- Extensions
    widgets::section(ui, &pal, "Extensions", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                crate::i18n::text(format!(
                    "{} enabled · {} skipped or needing attention",
                    app.extensions.enabled_count(),
                    app.extensions.error_count()
                ))
                .size(12.5)
                .color(pal.body),
            );
            if widgets::button(ui, &pal, "Reload extensions", true)
                .on_hover_text(crate::i18n::tr(
                    "Re-scan built-in modules and the user extensions folder, re-check dependencies and rewrite the extension log.",
                ))
                .clicked()
            {
                app.reload_extensions();
                app.notify("Extensions reloaded", Tone::Neutral);
            }
            if widgets::button(ui, &pal, "Open extensions folder", true)
                .on_hover_text(crate::i18n::tr(
                    "Creates the folder if needed and opens it in the file manager. User packs are declarative .json profile files; no executable code is loaded.",
                ))
                .clicked()
            {
                if let Some(dir) = app.extensions.extensions_dir() {
                    match std::fs::create_dir_all(&dir)
                        .map_err(|e| e.to_string())
                        .and_then(|_| crate::platform::open_folder(&dir).map_err(|e| e.to_string()))
                    {
                        Ok(()) => app.notify(
                            format!("Opened {}", dir.display()),
                            Tone::Neutral,
                        ),
                        Err(e) => app.notify(format!("Could not open the extensions folder: {e}"), Tone::Bad),
                    }
                } else {
                    app.notify("The launcher's data folder is not available.", Tone::Bad);
                }
            }
        });
        if let Some(dir) = app.extensions.extensions_dir() {
            ui.label(
                crate::i18n::text(format!("Folder: {}", dir.display()))
                    .font(theme::mono(11.5))
                    .color(pal.muted),
            );
        }
        if let Some(log) = app.extensions.log_path() {
            ui.label(
                crate::i18n::text(format!("Log: {}", log.display()))
                    .font(theme::mono(11.5))
                    .color(pal.muted),
            );
        }
        if let Some(error) = &app.extensions.scan_error {
            widgets::error_note(ui, &pal, error);
        }
        ui.add_space(4.0);
        ui.label(
            crate::i18n::text(
                "Built-in modules can be switched off and on. User packs in <data>/extensions/<id>.json add named Graphics/Performance presets; unknown keys, invalid values, duplicate ids, incompatible API versions and missing dependencies are isolated per file and never block startup. Removing a user pack deletes only that JSON file.",
            )
            .size(12.0)
            .color(pal.body),
        );
        ui.add_space(6.0);
        let entries = app.extensions.entries.clone();
        for entry in &entries {
            let state_tone = state_tone(&entry.state);
            egui::Frame::new()
                .fill(pal.bg_deep)
                .stroke(egui::Stroke::new(1.0_f32, pal.line))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            crate::i18n::text(entry.name())
                                .font(theme::semibold(14.0))
                                .color(pal.ink),
                        );
                        if let Some(manifest) = &entry.manifest {
                            ui.label(
                                crate::i18n::text(format!("v{}", manifest.version))
                                    .font(theme::mono(11.5))
                                    .color(pal.muted),
                            );
                        }
                        widgets::pill(
                            ui,
                            &pal,
                            match &entry.source {
                                extensions::Source::Builtin => "Built-in",
                                extensions::Source::User(_) => "User pack",
                            },
                            Tone::Neutral,
                        );
                        widgets::pill(ui, &pal, entry.state.label(), state_tone);
                    });
                    if let Some(manifest) = &entry.manifest {
                        if !manifest.author.trim().is_empty() {
                            ui.label(
                                crate::i18n::text(format!("By {}", manifest.author))
                                    .size(11.5)
                                    .color(pal.muted),
                            );
                        }
                        if !manifest.description.trim().is_empty() {
                            ui.label(
                                crate::i18n::text(&manifest.description)
                                    .size(12.0)
                                    .color(pal.body),
                            );
                        }
                        if !manifest.requires.is_empty() {
                            ui.label(
                                crate::i18n::text(format!(
                                    "Requires: {}",
                                    manifest.requires.join(", ")
                                ))
                                .size(11.5)
                                .color(pal.muted),
                            );
                        }
                    }
                    if let Some(detail) = state_detail(&entry.state) {
                        ui.label(crate::i18n::text(detail).size(12.0).color(state_tone.color(&pal)));
                    }
                    ui.horizontal_wrapped(|ui| {
                        match entry.state {
                            State::Enabled | State::Disabled => {
                                let enabled = matches!(entry.state, State::Enabled);
                                if widgets::button(
                                    ui,
                                    &pal,
                                    if enabled { "Disable" } else { "Enable" },
                                    true,
                                )
                                .clicked()
                                {
                                    app.config.extensions.set_enabled(&entry.id, !enabled);
                                    app.reload_extensions();
                                    app.notify(
                                        format!(
                                            "{} {}",
                                            entry.name(),
                                            if enabled { "disabled" } else { "enabled" }
                                        ),
                                        Tone::Neutral,
                                    );
                                }
                            }
                            _ => {}
                        }
                        if let Some(path) = entry.user_path() {
                            let armed = app.remove_extension_armed.as_deref() == Some(entry.id.as_str());
                            if armed {
                                widgets::button(ui, &pal, "Remove file (confirm)", true)
                                    .on_hover_text(crate::i18n::tr(
                                        "Deletes only this user extension JSON file. Built-in modules and other packs are untouched.",
                                    ))
                                    .clicked()
                                    .then(|| app.remove_user_extension(&entry.id));
                                if widgets::button(ui, &pal, "Cancel", true).clicked() {
                                    app.remove_extension_armed = None;
                                }
                                ui.label(
                                    crate::i18n::text(format!(
                                        "Deletes {} only.",
                                        path.display()
                                    ))
                                    .size(11.5)
                                    .color(pal.warn),
                                );
                            } else if widgets::button(ui, &pal, "Remove…", true).clicked() {
                                app.remove_extension_armed = Some(entry.id.clone());
                            }
                        }
                    });
                    if matches!(entry.state, State::Enabled) && !entry.profiles().is_empty() {
                        ui.add_space(4.0);
                        for profile in entry.profiles() {
                            egui::Frame::new()
                                .fill(pal.panel)
                                .stroke(egui::Stroke::new(1.0_f32, pal.line))
                                .corner_radius(egui::CornerRadius::same(8))
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            crate::i18n::text(&profile.name)
                                                .font(theme::semibold(12.5))
                                                .color(pal.ink),
                                        );
                                        if widgets::button(ui, &pal, "Apply extension profile", true)
                                            .on_hover_text(crate::i18n::tr(
                                                "Applies this pack's validated Graphics/Performance patch and keeps the same restore snapshot as a built-in profile.",
                                            ))
                                            .clicked()
                                        {
                                            let changes = app.config.apply_extension_profile(
                                                entry.name(),
                                                &profile.name,
                                                &profile.patch,
                                            );
                                            if changes.is_empty() {
                                                app.notify(
                                                    format!("{} already matches the current settings", profile.name),
                                                    Tone::Neutral,
                                                );
                                            } else {
                                                app.notify(
                                                    format!(
                                                        "{} applied: {}",
                                                        profile.name,
                                                        changes_summary(&changes)
                                                    ),
                                                    Tone::Ok,
                                                );
                                            }
                                        }
                                    });
                                    if !profile.description.trim().is_empty() {
                                        ui.label(
                                            crate::i18n::text(&profile.description)
                                                .size(12.0)
                                                .color(pal.body),
                                        );
                                    }
                                });
                            ui.add_space(4.0);
                        }
                    }
                });
            ui.add_space(6.0);
        }
    });

    // ----------------------------------------------------------- All pages
    widgets::section(ui, &pal, "All launcher pages", |ui| {
        let cols = if ui.available_width() < 700.0 {
            1.0
        } else {
            2.0
        };
        let gap = 10.0;
        let tile_w = ((ui.available_width() - gap * (cols - 1.0)) / cols).max(220.0);
        let visible: Vec<Page> = Page::ALL
            .into_iter()
            .filter(|page| app.handheld_ui() || page.available(app.config.interface_mode))
            .collect();
        for row in visible.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for page in row {
                    if widgets::page_tile(ui, &pal, tile_w, *page, page_subtitle(*page)).clicked() {
                        app.open(*page);
                    }
                }
            });
            ui.add_space(8.0);
        }
        if !app.handheld_ui() && app.config.interface_mode == crate::config::InterfaceMode::Standard
        {
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text(
                    "Diagnostics, Game Log and Recompilation stay available in Advanced interface mode (Appearance → Interface). Device evidence, extension errors and recent status are shown above without switching modes.",
                )
                .size(11.5)
                .color(pal.muted),
            );
        }
    });
}

/// The one-press restore for whichever built-in or extension profile was
/// applied last. Shown whenever a complete pair of snapshots exists.
fn profile_restore_row(app: &mut App, ui: &mut egui::Ui, pal: &theme::Palette) {
    if app.config.handheld.previous_graphics.is_some()
        && app.config.handheld.previous_performance.is_some()
    {
        ui.add_space(2.0);
        let drifted = app.config.handheld_profile_drifted();
        ui.horizontal_wrapped(|ui| {
            if widgets::button(
                ui,
                pal,
                if drifted {
                    "Restore previous (replaces later edits)"
                } else {
                    "Restore settings from before profile"
                },
                true,
            )
            .on_hover_text(crate::i18n::tr(
                "Puts back the Graphics and Performance settings from before the first profile application. Audio, controls, saves and mods are untouched.",
            ))
            .clicked()
            {
                app.confirm = Some(crate::Confirm::RestoreHandheld);
            }
            ui.label(
                crate::i18n::text(
                    "A restore covers both Graphics and Performance because a profile can change both sections.",
                )
                .size(11.5)
                .color(pal.muted),
            );
        });
    }
}

#[cfg(target_os = "linux")]
fn steam_section(app: &mut App, ui: &mut egui::Ui, pal: &theme::Palette, device: &DeviceProfile) {
    widgets::section(ui, pal, "Steam and launch", |ui| {
        let integration_enabled = app.extensions.is_enabled(STEAM_INTEGRATION);
        ui.horizontal_wrapped(|ui| {
            if !integration_enabled {
                widgets::pill(ui, pal, "Steam integration disabled", Tone::Warn);
            } else if device.steam_installed {
                widgets::pill(ui, pal, "Steam detected", Tone::Ok);
            } else {
                widgets::pill(ui, pal, "Steam not found", Tone::Warn);
            }
            if device.gaming_mode {
                widgets::pill(ui, pal, "Gaming Mode", Tone::Accent);
            } else if device.steam_installed {
                widgets::pill(ui, pal, "Desktop Mode", Tone::Neutral);
            }
            if device.steam_launch {
                widgets::pill(ui, pal, "Launched from Steam", Tone::Accent);
            }
        });
        ui.add_space(4.0);
        if !integration_enabled {
            ui.label(
                crate::i18n::text(
                    "The Steam integration extension is disabled in the Extensions list below. Enable it to add or remove launcher shortcuts and copy launch options.",
                )
                .size(12.5)
                .color(pal.body),
            );
            return;
        }
        ui.label(
            crate::i18n::text(
                "Adding a shortcut is an explicit, user-approved action: Steam is asked to close, only shortcuts.vdf is changed after a backup is kept, and Steam starts again. Nothing is edited silently, and the game shortcut and launcher shortcut are separate entries.",
            )
            .size(12.0)
            .color(pal.body),
        );
        ui.add_space(6.0);
        let launcher_exe = std::env::current_exe().ok();
        let launcher_start = launcher_exe
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let cache_key = egui::Id::unique("launcher-shortcut-present-cache");
        let now = ui.input(|i| i.time);
        let present = if !device.steam_installed {
            false
        } else if let Some((_, value)) = ui
            .ctx()
            .data(|d| d.get_temp::<(f64, bool)>(cache_key))
            .filter(|(at, _)| now - *at < 3.0)
        {
            value
        } else {
            let value = launcher_exe
                .as_ref()
                .is_some_and(|exe| crate::linux::launcher_shortcut_present(exe));
            ui.ctx()
                .data_mut(|d| d.insert_temp(cache_key, (now, value)));
            value
        };

        ui.horizontal_wrapped(|ui| {
            let can_launcher = device.steam_installed
                && launcher_exe.is_some()
                && launcher_start.is_some();
            if widgets::button(
                ui,
                pal,
                if present {
                    "Update launcher shortcut"
                } else {
                    "Add launcher to Steam"
                },
                can_launcher,
            )
            .on_hover_text(crate::i18n::tr(
                "Adds or refreshes the EmblemWeave Launcher non-Steam shortcut with the launch option %command% --handheld. Steam restarts while shortcuts.vdf is written; a backup stays beside it.",
            ))
            .on_disabled_hover_text(crate::i18n::tr(if !device.steam_installed {
                "No Steam installation was found. Install and sign in to Steam first."
            } else {
                "The running launcher executable could not be located."
            }))
            .clicked()
            {
                if let (Some(exe), Some(start)) = (&launcher_exe, &launcher_start) {
                    match crate::linux::add_launcher_to_steam(exe, start) {
                        Ok(message) => {
                            ui.ctx()
                                .data_mut(|d| d.remove::<(f64, bool)>(cache_key));
                            app.notify(message, Tone::Ok);
                        }
                        Err(error) => app.notify(error, Tone::Bad),
                    }
                }
            }
            if present {
                if widgets::button(ui, pal, "Remove launcher from Steam", true)
                    .on_hover_text(crate::i18n::tr(
                        "Removes only the EmblemWeave Launcher shortcut from every signed-in Steam account. The game shortcut and library stay untouched. Steam restarts while shortcuts.vdf is written.",
                    ))
                    .clicked()
                {
                    if let Some(exe) = &launcher_exe {
                        match crate::linux::remove_launcher_from_steam(exe) {
                            Ok(message) => {
                                ui.ctx()
                                    .data_mut(|d| d.remove::<(f64, bool)>(cache_key));
                                app.notify(message, Tone::Ok);
                            }
                            Err(error) => app.notify(error, Tone::Bad),
                        }
                    }
                }
            }
            // The game shortcut keeps the existing Overview workflow; this
            // button does the same user-approved add right where a handheld
            // user is looking.
            let game_exe = crate::engine::root().map(|r| crate::engine::game_exe(&r));
            let game_start = crate::engine::run_dir();
            let can_game = device.steam_installed
                && game_exe.as_ref().is_some_and(|e| e.is_file())
                && game_start.is_some();
            if widgets::button(ui, pal, "Add game to Steam", can_game)
                .on_hover_text(crate::i18n::tr(
                    "Adds the built game as a separate non-Steam shortcut to every signed-in account. Steam restarts while shortcuts.vdf is written. The native Linux engine starts directly; weavecore.exe uses Proton.",
                ))
                .on_disabled_hover_text(crate::i18n::tr(if !device.steam_installed {
                    "No Steam installation was found. Install and sign in to Steam first."
                } else {
                    "A built game and run folder are needed first."
                }))
                .clicked()
            {
                if let (Some(exe), Some(start)) = (&game_exe, &game_start) {
                    match crate::linux::add_to_steam(exe, start) {
                        Ok(message) => app.notify(message, Tone::Ok),
                        Err(error) => app.notify(error, Tone::Bad),
                    }
                }
            }
        });
        ui.add_space(6.0);
        for (label, value) in [
            (
                "Game shortcut launch option",
                crate::linux::shortcut_launch_options(),
            ),
            (
                "Launcher shortcut launch option",
                crate::linux::launcher_shortcut_launch_options(),
            ),
        ] {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    crate::i18n::text(label)
                        .font(theme::semibold(12.0))
                        .color(pal.muted),
                );
                ui.label(
                    crate::i18n::text(&value)
                        .font(theme::mono(12.0))
                        .color(pal.ink),
                );
                if widgets::button(ui, pal, "Copy", true).clicked() {
                    ui.ctx().copy_text(value.clone());
                    app.notify(format!("Copied {label}"), Tone::Neutral);
                }
            });
        }
        ui.add_space(4.0);
        ui.label(
            crate::i18n::text(
                "Launch option notes: the game shortcut passes --ini emblemweave.ini from its run folder. The launcher shortcut passes --handheld so it opens controller-first even if the environment is not recognised; remove that flag in Steam's shortcut properties to follow the saved Auto/On/Off mode instead. The launcher remains the game's parent process, so closing the game returns to the launcher window (restore it from Steam or the taskbar if Minimize on play is enabled).",
            )
            .size(12.0)
            .color(pal.body),
        );
        ui.add_space(4.0);
        ui.label(
            crate::i18n::text(
                "Steam Input: the default gamepad template presents the Deck controls to Linux as a standard gamepad (Xbox-style positions), which the launcher's existing evdev reader consumes without SDL or extra packages. If Desktop Mode hands the launcher keyboard/mouse style input instead, check the shortcut's Steam Input template or switch layout with the touch screen. The launcher does not replace Steam Input, the Steam overlay or Gamescope.",
            )
            .size(12.0)
            .color(pal.muted),
        );
        if !device.steam_installed {
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text(
                    "No Steam installation was found in ~/.local/share/Steam, ~/.steam/steam, ~/.steam/root or the Flatpak Steam folder. The buttons stay unavailable until Steam is installed and signed in once.",
                )
                .size(12.0)
                .color(pal.warn),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::InterfaceMode;

    #[test]
    fn handheld_tabs_are_unique_and_available_in_standard_mode() {
        let mut seen = Vec::new();
        for page in HANDHELD_TABS {
            assert!(!seen.contains(&page), "duplicate handheld tab {page:?}");
            seen.push(page);
            assert!(
                page.available(InterfaceMode::Standard),
                "{} must be reachable in the Standard handheld UI",
                page.label()
            );
        }
        assert!(HANDHELD_TABS.contains(&Page::Handheld));
        assert!(HANDHELD_TABS.contains(&Page::Overview));
    }

    #[test]
    fn tab_labels_fit_and_are_unique_for_the_tabs() {
        let labels: Vec<&str> = HANDHELD_TABS.into_iter().map(tab_label).collect();
        for (i, label) in labels.iter().enumerate() {
            assert!(
                !labels[i + 1..].contains(label),
                "duplicate handheld tab label {label}"
            );
            assert!(label.chars().count() <= 10, "tab label too long: {label}");
        }
    }

    #[test]
    fn every_page_has_a_subtitle() {
        for page in Page::ALL {
            assert!(!page_subtitle(page).is_empty(), "{page:?}");
        }
        assert_eq!(Page::ALL.len(), 19);
    }

    #[test]
    fn changes_summary_is_short_and_counts_the_rest() {
        assert_eq!(changes_summary(&[]), "no settings changed");
        assert_eq!(changes_summary(&["a".into(), "b".into()]), "a; b");
        let many: Vec<String> = ["a", "b", "c", "d"].into_iter().map(String::from).collect();
        let text = changes_summary(&many);
        assert!(text.contains("a; b"));
        assert!(text.contains("and 2 more changes"));
        assert_eq!(handheld::poll_interval().as_millis(), 50);
    }
}
