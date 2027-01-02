//! Native controls for Trinity Core's `.nxp-settings.ini`.
//!
//! The file stays in the plugin folder so Trinity and its other hosts keep
//! reading the same two keys (`trinity.enabled` and `trinity.prefix_guard`).
//! This dialog edits them without asking a player to open an INI file, keeps
//! unknown keys and comments, validates before writing, and provides an
//! advanced text editor for values without a dedicated control.

use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui;
use std::path::{Path, PathBuf};

pub const FILE: &str = ".nxp-settings.ini";
const ENABLED_KEY: &str = "trinity.enabled";
const PREFIX_KEY: &str = "trinity.prefix_guard";
const DIALOG_ID: &str = "trinity-settings-dialog";

/// Parse a settings file into its text: the known toggles and every other line
/// stay in `raw`, so saving never drops a comment or a value another tool wrote.
fn default_text() -> String {
    format!("{ENABLED_KEY}=1\n{PREFIX_KEY}=1\n")
}

fn parse_bool(text: &str, key: &str, fallback: bool) -> bool {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((left, right)) = line.split_once('=') else {
            continue;
        };
        if left.trim() == key {
            let value = right.trim();
            if value.is_empty() {
                return false;
            }
            return match value.to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" => true,
                "false" | "no" | "off" => false,
                _ => value.parse::<i64>().map(|v| v != 0).unwrap_or(false),
            };
        }
    }
    fallback
}

/// Validate every setting line. Blank lines and `#`/`;` comments pass through;
/// keys are ASCII identifiers and values are one UTF-8 line, as Trinity's
/// settings adapter requires.
pub fn validate(text: &str) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((left, right)) = line.split_once('=') else {
            return Err(format!("line {line_no}: expected key=value"));
        };
        let key = left.trim();
        if key.is_empty() {
            return Err(format!("line {line_no}: the key is empty"));
        }
        if !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        {
            return Err(format!(
                "line {line_no}: key {key:?} must use ASCII letters, digits, '.', '_' or '-'"
            ));
        }
        if right.contains('\0') || right.chars().any(|c| c.is_control()) {
            return Err(format!(
                "line {line_no}: value for {key} contains a control character"
            ));
        }
        if !seen.insert(key.to_string()) {
            return Err(format!("line {line_no}: {key} appears more than once"));
        }
    }
    Ok(())
}

/// Set one key while keeping the rest of the file's layout, comments and
/// unknown keys intact. A missing key is appended with one trailing newline.
pub fn set_toggle(text: &str, key: &str, on: bool) -> String {
    let value = if on { "1" } else { "0" };
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut found = false;
    let mut lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|line| {
            let body = line.trim_end_matches(['\r', '\n']);
            let ending = &line[body.len()..];
            let trimmed = body.trim_start();
            let leading = &body[..body.len() - trimmed.len()];
            if !found
                && trimmed
                    .split_once('=')
                    .is_some_and(|(k, _)| k.trim() == key)
            {
                found = true;
                format!("{leading}{key}={value}{ending}")
            } else {
                line.to_string()
            }
        })
        .collect();
    if !found {
        if let Some(last) = lines.last_mut() {
            if !last.ends_with('\n') {
                last.push_str(newline);
            }
        }
        lines.push(format!("{key}={value}{newline}"));
    }
    lines.concat()
}

/// Safe defaults for the keys this dialog owns; unrelated keys are kept.
pub fn reset_defaults(text: &str) -> String {
    set_toggle(&set_toggle(text, ENABLED_KEY, true), PREFIX_KEY, true)
}

/// Write a validated settings file through a sibling temporary file, keeping
/// the previous copy until the new one is in place.
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    validate(text)?;
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", path.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    let tmp = parent.join(format!("{FILE}.tmp"));
    let old = parent.join(format!("{FILE}.old"));
    std::fs::write(&tmp, text).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
    let had_file = path.is_file();
    if had_file {
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(path, &old) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("replacing {}: {e}", path.display()));
        }
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        if had_file {
            let _ = std::fs::rename(&old, path);
        }
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("writing {}: {e}", path.display()));
    }
    if had_file {
        let _ = std::fs::remove_file(&old);
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
struct GameReport {
    started: Vec<String>,
    failed: Vec<String>,
}

#[derive(Clone, Debug)]
struct CoreInfo {
    folder: PathBuf,
    settings_path: PathBuf,
    version: String,
    abi: Option<(u32, u32)>,
    capabilities: Vec<String>,
    dependencies: Vec<String>,
    hosts: Vec<String>,
    mod_enabled: bool,
    game_running: bool,
    runtime_loaded: bool,
    mods_dir: Option<PathBuf>,
    log_path: Option<PathBuf>,
    report_path: Option<PathBuf>,
    detected_plugins: Vec<String>,
    game_report: Option<GameReport>,
    compat_tool: Option<PathBuf>,
}

/// Summarize the last run's report with the Mods page's own state model:
/// loaded or waiting plugins go under `started`; declined, failed and unknown
/// states go under `failed`. Missing or unreadable reports leave the dialog
/// with `None` instead of a guessed state.
fn summarize_game_report(report: &crate::runtime_report::Report) -> GameReport {
    use crate::runtime_report::State;
    let mut out = GameReport::default();
    for m in &report.mods {
        let state = m.state();
        let entry = format!("{} ({})", m.folder, state.phrase());
        match state {
            State::Operational | State::Initialized | State::Loaded => out.started.push(entry),
            State::Declined { .. }
            | State::DeclinedAtLoad { .. }
            | State::Failed(_)
            | State::Rejected { .. }
            | State::Unknown(_) => out.failed.push(entry),
        }
    }
    out
}

#[derive(Clone)]
struct Dialog {
    info: CoreInfo,
    raw: String,
    error: Option<String>,
    notice: Option<String>,
}

/// Open the native dialog for an installed Trinity Core folder.
pub fn open_for(ctx: &egui::Context, m: &crate::mods::Mod) {
    if !m.is_trinity_core() {
        return;
    }
    let settings_path = m.path.join(FILE);
    let (raw, error) = match std::fs::read_to_string(&settings_path) {
        Ok(text) => (text, None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (default_text(), None),
        Err(e) => (
            default_text(),
            Some(format!("Could not read {}: {e}", settings_path.display())),
        ),
    };
    let (version, abi, capabilities, dependencies, hosts) = m
        .plugin
        .as_ref()
        .map(|p| {
            (
                p.version.clone(),
                p.abi.map(|a| (a.min, a.max)),
                p.capabilities.clone(),
                p.dependencies.clone(),
                p.hosts.clone(),
            )
        })
        .unwrap_or_default();
    let mods_dir = crate::engine::run_dir().map(|d| d.join("mods"));
    let detected_plugins = mods_dir
        .as_deref()
        .map(crate::mods::list)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.plugin.is_some() || entry.has_code)
        .map(|entry| match entry.plugin.as_ref() {
            Some(p) if !p.version.trim().is_empty() => format!("{} {}", entry.name, p.version),
            _ => entry.name.clone(),
        })
        .collect();
    let log_path = crate::engine::run_dir().map(|d| d.join("weavecore.log"));
    let runtime_report = crate::runtime_report::latest();
    let report_path = runtime_report
        .as_ref()
        .map(|(path, _)| path.clone())
        .or_else(|| crate::engine::run_dir().map(|d| d.join("weavecore.mods.json")));
    let game_report = runtime_report
        .as_ref()
        .map(|(_, report)| summarize_game_report(report));
    let dialog = Dialog {
        info: CoreInfo {
            folder: m.path.clone(),
            settings_path,
            version,
            abi,
            capabilities,
            dependencies,
            hosts,
            mod_enabled: m.enabled,
            game_running: crate::platform::game_running(),
            runtime_loaded: crate::compat_runtime::loaded(),
            mods_dir,
            log_path,
            report_path,
            detected_plugins,
            game_report,
            compat_tool: crate::compat::tool(),
        },
        raw,
        error,
        notice: None,
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(DIALOG_ID), dialog));
}

/// One labelled diagnostic row in the dialog. Long paths and capability lists
/// wrap inside the value column instead of being cut off with an ellipsis.
fn info_row(ui: &mut egui::Ui, p: &theme::Palette, key: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(160.0, 18.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(160.0);
                ui.label(crate::i18n::text(key).size(13.0).color(p.muted));
            },
        );
        ui.add(
            egui::Label::new(
                crate::i18n::text(value)
                    .font(theme::mono(12.0))
                    .color(p.ink),
            )
            .wrap(),
        );
    });
}

/// Draw the dialog after the Mods page, so it sits above every row and card.
pub fn show(app: &mut App, ctx: &egui::Context, p: &theme::Palette) {
    let id = egui::Id::new(DIALOG_ID);
    let Some(mut dialog) = ctx.data(|d| d.get_temp::<Dialog>(id)) else {
        return;
    };
    let validation = validate(&dialog.raw);
    let can_apply = validation.is_ok();
    let mut apply = false;
    let mut cancel = false;

    let modal = widgets::modal(
        ctx,
        p,
        "trinity-settings",
        "Trinity Core settings",
        "Native controls for the plugin's own settings file, with diagnostics and an optional INI editor.",
        680.0,
        |ui| {
            if let Some(err) = &dialog.error {
                widgets::status_line(ui, p, Tone::Bad, "Settings file problem", err);
                ui.add_space(6.0);
            }
            if let Some(note) = &dialog.notice {
                ui.label(crate::i18n::text(note).size(12.0).color(p.accent));
                ui.add_space(4.0);
            }
            ui.label(
                crate::i18n::text("Trinity Core")
                    .font(theme::semibold(13.5))
                    .color(p.ink),
            );
            let tr = crate::i18n::tr;
            let label = |key: &str| tr(key);
            info_row(
                ui,
                p,
                &label("Installed version"),
                &if dialog.info.version.is_empty() {
                    tr("Not stated in plugin.json")
                } else {
                    dialog.info.version.clone()
                },
            );
            let host_abi = crate::trinity_update::HOST_NXP_ABI;
            let abi_text = match dialog.info.abi {
                Some((min, max)) if crate::trinity_update::abi_compatible(min, max, host_abi) => {
                    crate::i18n::tr_args(
                        "Compatible (plugin NXP ABI {min}–{max}, launcher provides {host})",
                        &[
                            ("min", min.to_string()),
                            ("max", max.to_string()),
                            ("host", host_abi.to_string()),
                        ],
                    )
                }
                Some((min, max)) => crate::i18n::tr_args(
                    "Incompatible (plugin needs NXP ABI {min}–{max}, launcher provides {host})",
                    &[
                        ("min", min.to_string()),
                        ("max", max.to_string()),
                        ("host", host_abi.to_string()),
                    ],
                ),
                None => tr("No NXP ABI range declared"),
            };
            info_row(ui, p, &label("Runtime compatibility"), &abi_text);
            let runtime_text = match crate::trinity_update::payload().kind {
                crate::trinity_update::FileKind::WindowsPe => {
                    tr("Windows x64 game runtime (Trinity.dll)").to_string()
                }
                crate::trinity_update::FileKind::Elf64 => {
                    tr("Linux x64 game runtime (libTrinity.so)").to_string()
                }
            };
            info_row(ui, p, &label("Game runtime"), &runtime_text);
            info_row(
                ui,
                p,
                &label("Mod status"),
                &if dialog.info.mod_enabled {
                    tr("Enabled on the Mods page")
                } else {
                    tr("Disabled on the Mods page")
                },
            );
            info_row(
                ui,
                p,
                &label("Plugin loading"),
                &if dialog.info.game_running {
                    tr("The game is running; restart it after changing these settings")
                } else if dialog.info.runtime_loaded {
                    tr("Trinity is loaded in this launcher process")
                } else {
                    tr("Loaded by the game at start when enabled")
                },
            );
            let features = if dialog.info.capabilities.is_empty() {
                tr("None declared in plugin.json")
            } else {
                dialog.info.capabilities.join(", ")
            };
            info_row(ui, p, &label("Declared features"), &features);
            let dependencies = if dialog.info.dependencies.is_empty() {
                tr("None declared in plugin.json")
            } else {
                dialog.info.dependencies.join(", ")
            };
            info_row(ui, p, &label("Dependencies"), &dependencies);
            if !dialog.info.hosts.is_empty() {
                info_row(ui, p, &label("Hosts"), &dialog.info.hosts.join(", "));
            }
            let detected = if dialog.info.detected_plugins.is_empty() {
                tr("None found in the mods folder")
            } else {
                dialog.info.detected_plugins.join(", ")
            };
            info_row(ui, p, &label("Detected plugins"), &detected);
            let (loaded, failures) = match &dialog.info.game_report {
                Some(report) => (
                    if report.started.is_empty() {
                        tr("None started in the last game run")
                    } else {
                        report.started.join(", ")
                    },
                    if report.failed.is_empty() {
                        tr("No plugin loading failures in the last game run report")
                    } else {
                        report.failed.join(", ")
                    },
                ),
                None => (
                    tr("No game run report yet (start the game once)"),
                    tr("No game run report yet (start the game once)"),
                ),
            };
            info_row(ui, p, &label("Loaded plugins"), &loaded);
            info_row(ui, p, &label("Plugin failures"), &failures);
            let settings_display = dialog.info.settings_path.display().to_string();
            let folder_display = dialog.info.folder.display().to_string();
            info_row(ui, p, &label("Settings file"), &settings_display);
            info_row(ui, p, &label("Plugin folder"), &folder_display);
            if let Some(mods) = &dialog.info.mods_dir {
                let path = mods.display().to_string();
                let value = crate::i18n::tr_args(
                    "{path} — code mods and Trinity plugins load from here when the game starts",
                    &[("path", path)],
                );
                info_row(ui, p, &label("Plugin discovery"), &value);
            }
            if let Some(log) = &dialog.info.log_path {
                info_row(ui, p, &label("Game log"), &log.display().to_string());
            }
            if let Some(report) = &dialog.info.report_path {
                info_row(ui, p, &label("Game run report"), &report.display().to_string());
            }
            let compat = match &dialog.info.compat_tool {
                Some(tool) => crate::i18n::tr_args(
                    "Bundled analysis tool ready ({path}); the Mods page uses it to report package compatibility",
                    &[("path", tool.display().to_string())],
                ),
                None => tr("Unavailable: this build has no bundled trinity-compat tool"),
            };
            info_row(ui, p, &label("Mod compatibility"), &compat);
            info_row(
                ui,
                p,
                &label("Updates and repair"),
                &tr("Use the Install, Update and Repair controls on the Trinity page"),
            );

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(
                crate::i18n::text("Configuration")
                    .font(theme::semibold(13.5))
                    .color(p.ink),
            );
            ui.label(
                crate::i18n::text("These are the two settings Trinity Core itself reads. Changes apply the next time the game starts.")
                    .size(11.5)
                    .color(p.muted),
            );
            ui.add_space(6.0);

            let mut enabled = parse_bool(&dialog.raw, ENABLED_KEY, true);
            let row = ui.horizontal_wrapped(|ui| {
                let response = widgets::toggle(ui, p, &mut enabled);
                ui.label(
                    crate::i18n::text("Enable Trinity Core")
                        .font(theme::semibold(13.0))
                        .color(p.ink),
                );
                response
            });
            if row.inner.changed() {
                dialog.raw = set_toggle(&dialog.raw, ENABLED_KEY, enabled);
                dialog.notice = None;
            }
            ui.label(
                crate::i18n::text("Runs Trinity Core as a plugin of the game process and exposes its native panel, settings and plugin registry. Off keeps the mod installed but inactive.")
                    .size(11.5)
                    .color(p.muted),
            );
            ui.add_space(6.0);

            let mut prefix_guard = parse_bool(&dialog.raw, PREFIX_KEY, true);
            let row = ui.horizontal_wrapped(|ui| {
                let response = widgets::toggle(ui, p, &mut prefix_guard);
                ui.label(
                    crate::i18n::text("Enforce prefix guard")
                        .font(theme::semibold(13.0))
                        .color(p.ink),
                );
                response
            });
            if row.inner.changed() {
                dialog.raw = set_toggle(&dialog.raw, PREFIX_KEY, prefix_guard);
                dialog.notice = None;
            }
            ui.label(
                crate::i18n::text("Rejects plugin interface names that do not use the prefix assigned to this host. Keep it on unless you are diagnosing a third-party plugin that registers an unnamespaced interface.")
                    .size(11.5)
                    .color(p.muted),
            );
            ui.add_space(8.0);
            if widgets::button(ui, p, "Reset to safe defaults", true)
                .on_hover_text(crate::i18n::tr("Sets trinity.enabled=1 and trinity.prefix_guard=1; other lines are kept"))
                .clicked()
            {
                dialog.raw = reset_defaults(&dialog.raw);
                dialog.notice = Some(crate::i18n::tr(
                    "Safe defaults restored in the editor. Press Apply changes to save.",
                ));
            }
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
            egui::CollapsingHeader::new(crate::i18n::text("Advanced INI editor"))
                .default_open(false)
                .show(ui, |ui| {
                    ui.label(
                        crate::i18n::text("Keys use ASCII letters, digits, '.', '_' or '-'; values are a single line. Unknown keys and comments are preserved. The file is validated before it is written.")
                            .size(11.5)
                            .color(p.muted),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut dialog.raw)
                            .font(theme::mono(12.0))
                            .desired_width(f32::INFINITY)
                            .desired_rows(7),
                    );
                });
            if let Err(err) = validate(&dialog.raw) {
                ui.add_space(4.0);
                let message = crate::i18n::tr_args(
                    "Not ready to save: {error}",
                    &[("error", err.clone())],
                );
                ui.label(crate::i18n::text(message).size(11.5).color(p.bad));
            }
        },
        |ui| {
            if widgets::primary_button(ui, p, "Apply changes", can_apply).clicked() {
                apply = true;
            }
            if widgets::button(ui, p, "Cancel", true).clicked() {
                cancel = true;
            }
        },
    );
    if modal.close {
        cancel = true;
    }

    if apply {
        match validate(&dialog.raw).and_then(|_| write(&dialog.info.settings_path, &dialog.raw)) {
            Ok(()) => {
                ctx.data_mut(|d| d.remove::<Dialog>(id));
                app.notify(
                    crate::i18n::tr(
                        "Trinity Core settings saved. They take effect the next time the game starts.",
                    ),
                    Tone::Ok,
                );
                return;
            }
            Err(err) => {
                dialog.error = Some(err);
                dialog.notice = None;
            }
        }
    }
    if cancel {
        ctx.data_mut(|d| d.remove::<Dialog>(id));
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, dialog));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_enable_both_settings() {
        let text = default_text();
        assert!(parse_bool(&text, ENABLED_KEY, false));
        assert!(parse_bool(&text, PREFIX_KEY, false));
        assert!(validate(&text).is_ok());
    }

    #[test]
    fn editing_keeps_comments_and_unknown_keys() {
        let text = "# player note\ntrinity.enabled=1\ntrinity.prefix_guard=1\ncustom.key=hello\n";
        let edited = set_toggle(text, ENABLED_KEY, false);
        assert!(edited.contains("# player note"));
        assert!(edited.contains("trinity.enabled=0"));
        assert!(edited.contains("custom.key=hello"));
        assert!(!parse_bool(&edited, ENABLED_KEY, true));
        assert!(parse_bool(&edited, PREFIX_KEY, false));
        let appended = set_toggle("custom.key=hello", PREFIX_KEY, true);
        assert_eq!(appended, "custom.key=hello\ntrinity.prefix_guard=1\n");
    }

    #[test]
    fn validation_refuses_bad_keys_controls_and_duplicates() {
        assert!(validate("valid.key=1\n# comment\n; another\n").is_ok());
        for bad in [
            "no equals sign",
            "=value",
            "bad key=1",
            "key=value\nkey=again",
            "key=bad\0value",
        ] {
            assert!(validate(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn reset_restores_safe_defaults_without_losing_unknown_lines() {
        let text = "trinity.enabled=0\ntrinity.prefix_guard=0\ncustom.key=hello\n";
        let reset = reset_defaults(text);
        assert!(parse_bool(&reset, ENABLED_KEY, false));
        assert!(parse_bool(&reset, PREFIX_KEY, false));
        assert!(reset.contains("custom.key=hello"));
    }

    #[test]
    fn game_report_uses_runtime_states() {
        use crate::runtime_report::{ModRow, Report};
        let mut waiting = ModRow::default();
        waiting.folder = "Waiting".into();
        waiting.status = "waiting".into();
        let mut declined = ModRow::default();
        declined.folder = "Declined".into();
        declined.status = "declined".into();
        declined.init = Some(3);
        let report = Report {
            mods: vec![waiting, declined],
            ..Report::default()
        };
        let summary = summarize_game_report(&report);
        assert_eq!(summary.started, vec!["Waiting (loaded, not initialized)"]);
        assert_eq!(
            summary.failed,
            vec!["Declined (initialization declined: nxmod_init returned 3)"]
        );
    }

    #[test]
    fn write_validates_and_replaces_atomically() {
        let dir = std::env::temp_dir().join("emblemweave-trinity-settings-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        write(&path, "trinity.enabled=0\ntrinity.prefix_guard=1\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "trinity.enabled=0\ntrinity.prefix_guard=1\n"
        );
        write(&path, "trinity.enabled=1\ntrinity.prefix_guard=1\n").unwrap();
        assert!(write(&path, "bad key=1\n").is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "trinity.enabled=1\ntrinity.prefix_guard=1\n"
        );
        assert!(!dir.join(format!("{FILE}.tmp")).exists());
        assert!(!dir.join(format!("{FILE}.old")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
