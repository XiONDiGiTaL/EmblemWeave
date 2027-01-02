//! Feature & Optimization Center: the launcher's hardware-aware view of every
//! optional enhancement in `components::CATALOG`.
//!
//! The page draws the catalog grouped by category, with the detected hardware,
//! one status chip per component, and the actions the existing installers and
//! settings pages already provide. It never downloads or installs by itself:
//! Install starts the same job the Graphics page starts, Configure opens the
//! page that owns the switches, and Refresh re-reads the files on disk.

use crate::components::{self, Action, Assessment, Category, Hardware, Status, Switch};
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui;
use std::collections::BTreeMap;

/// How long a hardware + evidence snapshot stays valid while the page is open.
const TTL_MS: u64 = 4_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Compatible,
    Installed,
    Updates,
    NotApplicable,
    Failed,
}

impl Filter {
    const ALL: [Filter; 6] = [
        Filter::All,
        Filter::Compatible,
        Filter::Installed,
        Filter::Updates,
        Filter::NotApplicable,
        Filter::Failed,
    ];

    fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Compatible => "Compatible",
            Filter::Installed => "Installed",
            Filter::Updates => "Updates available",
            Filter::NotApplicable => "Not applicable",
            Filter::Failed => "Failed",
        }
    }

    fn matches(self, a: &Assessment) -> bool {
        match self {
            Filter::All => true,
            Filter::Compatible => matches!(a.status, Status::Compatible | Status::UpdateAvailable),
            Filter::Installed => a.installed,
            Filter::Updates => a.status == Status::UpdateAvailable,
            Filter::NotApplicable => matches!(
                a.status,
                Status::NotApplicable
                    | Status::UnsupportedConfiguration
                    | Status::DriverUpdateRequired
                    | Status::Unavailable
            ),
            Filter::Failed => matches!(
                a.status,
                Status::InstallationFailed | Status::VerificationFailed
            ),
        }
    }
}

#[derive(Clone)]
struct Cached {
    at_ms: u64,
    hardware: Option<Hardware>,
    assessments: Vec<Assessment>,
}

fn tone(status: Status) -> Tone {
    match status {
        Status::Compatible | Status::UpdateAvailable => Tone::Accent,
        Status::Installed | Status::Enabled | Status::Active => Tone::Ok,
        Status::NotApplicable | Status::Unavailable => Tone::Neutral,
        Status::UnsupportedConfiguration | Status::DriverUpdateRequired => Tone::Warn,
        Status::InstallationFailed | Status::VerificationFailed => Tone::Bad,
    }
}

fn rebuild(app: &App, failures: &BTreeMap<String, String>) -> Cached {
    let now = crate::labb::unix_ms();
    let Some(hw) = components::detect(&app.config) else {
        return Cached {
            at_ms: now,
            hardware: None,
            assessments: Vec::new(),
        };
    };
    let mut evidence = components::collect(&app.config);
    evidence.failures = failures.clone();
    let assessments = components::assess_all(&hw, &evidence);
    Cached {
        at_ms: now,
        hardware: Some(hw),
        assessments,
    }
}

fn matches_search(a: &Assessment, needle: &str) -> bool {
    a.name.to_ascii_lowercase().contains(needle)
        || a.category.label().to_ascii_lowercase().contains(needle)
        || a.reason.to_ascii_lowercase().contains(needle)
        || a.requirement.to_ascii_lowercase().contains(needle)
}

fn names_of(ids: &[&str]) -> String {
    if ids.is_empty() {
        return "None".into();
    }
    ids.iter()
        .map(|id| components::find(id).map(|c| c.name).unwrap_or(id))
        .collect::<Vec<_>>()
        .join(", ")
}

fn install_label(status: Status) -> &'static str {
    match status {
        Status::VerificationFailed => "Repair",
        Status::UpdateAvailable => "Update",
        Status::Installed | Status::Enabled | Status::Active => "Reinstall",
        Status::InstallationFailed => "Retry",
        _ => "Install",
    }
}

/// Release index the main action button installs. Normally the selected
/// release; but when an older release is installed and an update is
/// available, the target is the latest release even if the picker still shows
/// the installed one, so Update always moves forward.
fn action_target(a: &Assessment, sel: usize, releases: &[crate::upscalers::Release]) -> usize {
    if sel > 0
        && a.installed_release == Some(sel)
        && a.status == Status::UpdateAvailable
        && releases.len() > 1
    {
        0
    } else {
        sel
    }
}

/// Label for the main action button. When the selected release is not the
/// installed one, the label names what the button installs, so "Update to ..."
/// and "Restore ..." are explicit about the result.
fn action_label(a: &Assessment, sel: usize, releases: &[crate::upscalers::Release]) -> String {
    match (releases.get(sel), a.installed_release) {
        (Some(rel), Some(installed)) if sel != installed => {
            if sel < installed {
                format!("Update to {}", rel.name)
            } else {
                format!("Restore {}", rel.name)
            }
        }
        (Some(rel), None) => format!("Install {}", rel.name),
        _ => install_label(a.status).to_string(),
    }
}

/// The existing one-click ReShade flow from the Graphics page: the official
/// setup from reshade.me, run for this build with Vulkan preselected.
fn install_reshade(app: &mut App) {
    match crate::engine::download_reshade_setup() {
        Ok((path, version)) => match crate::engine::launch_reshade_setup_silent(&path) {
            Ok(msg) => app.notify(
                format!("ReShade {version} downloaded to {}. {msg}", path.display()),
                Tone::Ok,
            ),
            Err(e) => app.notify(
                format!(
                    "ReShade {version} was downloaded to {}, but the silent install could not start: {e}. Use Configure in Graphics for the ReShade section.",
                    path.display()
                ),
                Tone::Bad,
            ),
        },
        Err(e) => app.notify(format!("Could not download ReShade: {e}"), Tone::Bad),
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    widgets::page_header(
        ui,
        &p,
        "Feature Center",
        "Optional enhancements for the hardware EmblemWeave detected. The launcher downloads, verifies and installs each one; every status shows what is on disk and what the runtime reports.",
    );

    let cache_id = egui::Id::new("feature-center-cache");
    let failures_id = egui::Id::new("feature-center-failures");
    let pending_id = egui::Id::new("feature-center-pending");
    let search_id = egui::Id::new("feature-center-search");
    let filter_id = egui::Id::new("feature-center-filter");

    let now = crate::labb::unix_ms();
    let mut failures: BTreeMap<String, String> = ui
        .ctx()
        .data(|d| d.get_temp(failures_id).unwrap_or_default());
    let mut pending: Vec<(crate::jobs::JobKind, String)> = ui
        .ctx()
        .data(|d| d.get_temp(pending_id).unwrap_or_default());
    let mut cached: Option<Cached> = ui.ctx().data(|d| d.get_temp(cache_id));

    // A job started on this page is tracked until it leaves the running list.
    // If the component is still not installed after the refresh, the card says
    // so and offers Retry until a later install succeeds.
    let mut finished: Vec<String> = Vec::new();
    if cached.as_ref().is_some_and(|c| c.hardware.is_some()) {
        let mut keep = Vec::new();
        for (kind, id) in pending.drain(..) {
            if app.running(kind).is_some() {
                keep.push((kind, id));
            } else {
                finished.push(id);
            }
        }
        pending = keep;
    }

    let due = cached
        .as_ref()
        .is_some_and(|c| now.saturating_sub(c.at_ms) > TTL_MS);
    if cached.is_none() || due || !finished.is_empty() {
        if !finished.is_empty() {
            // A finished install job writes files that a cached scan cannot see yet.
            crate::engine::forget_sdk();
        }
        cached = Some(rebuild(app, &failures));
        if !finished.is_empty() {
            if let Some(c) = &cached {
                let mut changed_failures = false;
                for id in finished {
                    let installed = c
                        .assessments
                        .iter()
                        .find(|a| a.id == id)
                        .is_some_and(|a| a.installed);
                    if installed {
                        changed_failures |= failures.remove(&id).is_some();
                    } else {
                        failures.insert(
                            id,
                            "The installation did not finish; the component is not installed. Open the activity log for the error, then press Retry."
                                .into(),
                        );
                        changed_failures = true;
                    }
                }
                if changed_failures {
                    cached = Some(rebuild(app, &failures));
                }
            }
        }
    }
    let mut refresh = false;
    let mut changed = false;

    let Some(current) = cached.clone() else {
        return;
    };
    let Some(hw) = current.hardware.clone() else {
        widgets::pending_note(
            ui,
            &p,
            "Detecting the GPU and its Vulkan capabilities. This takes a moment on the first visit.",
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
        return;
    };

    widgets::section(ui, &p, "Detected hardware", |ui| {
        if let Some(gpu) = hw.active() {
            ui.label(
                crate::i18n::text(format!(
                    "{}  ·  {}  ·  {}",
                    gpu.name,
                    gpu.vendor.label(),
                    gpu.arch.label()
                ))
                .font(theme::semibold(13.5))
                .color(p.ink),
            );
            ui.add(
                egui::Label::new(
                    crate::i18n::text(format!(
                        "PCI IDs {:04X}:{:04X}  ·  {}  ·  {} MB VRAM  ·  driver {}  ·  {}",
                        gpu.vendor_id, gpu.device_id, gpu.kind, gpu.vram_mb, gpu.driver, gpu.api
                    ))
                    .size(12.0)
                    .color(p.body),
                )
                .wrap(),
            );
            ui.label(
                crate::i18n::text(format!(
                    "AV1 hardware decode: {}  ·  Vulkan extensions reported: {}",
                    if gpu.av1_decode {
                        "advertised"
                    } else {
                        "not advertised"
                    },
                    gpu.extensions.len()
                ))
                .size(11.5)
                .color(p.muted),
            );
            if let Some(v) = hw.adrenalin {
                let meets = v >= (26, 10, 1);
                ui.label(
                    crate::i18n::text(format!(
                        "AMD Software: Adrenalin Edition {}.{}.{}  ·  FSR Upscaling 4.1.2 on Vulkan needs 26.10.1 or later: {}",
                        v.0,
                        v.1,
                        v.2,
                        if meets {
                            "requirement met"
                        } else {
                            "update the driver; FSR 3.1.6 still works"
                        }
                    ))
                    .size(11.5)
                    .color(p.muted),
                );
            }
        } else if hw.gpus.is_empty() {
            ui.label(
                crate::i18n::text(
                    "No Vulkan GPU was detected. Components that need one cannot be evaluated.",
                )
                .size(12.5)
                .color(p.warn),
            );
        }
        for (i, gpu) in hw.gpus.iter().enumerate() {
            if Some(i) != hw.active_gpu {
                ui.label(
                    crate::i18n::text(format!(
                        "Also present: {} — {} — {}",
                        gpu.name,
                        gpu.vendor.label(),
                        gpu.arch.label()
                    ))
                    .size(11.5)
                    .color(p.muted),
                );
            }
        }
        let memory = hw
            .memory_mb
            .map(|mb| format!("{} GB memory", mb / 1024))
            .unwrap_or_else(|| "memory size unavailable".into());
        ui.label(
            crate::i18n::text(format!(
                "{}  ·  {} logical CPUs  ·  {}  ·  {} ({})",
                hw.cpu, hw.cpu_logical, memory, hw.os_name, hw.arch
            ))
            .size(11.5)
            .color(p.muted),
        );
        ui.add_space(theme::SPACE_S);
        if widgets::button(ui, &p, "Refresh hardware and status", true).clicked() {
            refresh = true;
        }
    });
    if refresh {
        crate::engine::forget_sdk();
        crate::upscalers::forget_statuses();
        cached = Some(rebuild(app, &failures));
    }
    let Some(current) = cached.clone() else {
        return;
    };

    let mut search: String = ui.ctx().data(|d| d.get_temp(search_id).unwrap_or_default());
    let mut filter_idx: usize = ui.ctx().data(|d| d.get_temp(filter_id).unwrap_or(0usize));
    let filter = Filter::ALL.get(filter_idx).copied().unwrap_or(Filter::All);

    ui.horizontal_wrapped(|ui| {
        for (i, f) in Filter::ALL.iter().enumerate() {
            let count = current.assessments.iter().filter(|a| f.matches(a)).count();
            let mark = if filter == *f { "●" } else { "○" };
            let text = format!("{mark} {} ({count})", f.label());
            if widgets::button(ui, &p, &text, filter != *f).clicked() {
                filter_idx = i;
            }
        }
    });
    ui.add_space(theme::SPACE_S);
    ui.add(
        egui::TextEdit::singleline(&mut search)
            .hint_text(crate::i18n::tr(
                "Search components by name, category or reason…",
            ))
            .desired_width(340.0),
    );
    ui.add_space(theme::SPACE_M);

    let needle = search.trim().to_ascii_lowercase();
    let filter = Filter::ALL.get(filter_idx).copied().unwrap_or(Filter::All);
    let mut shown = 0usize;
    for category in Category::ALL {
        let items: Vec<&Assessment> = current
            .assessments
            .iter()
            .filter(|a| {
                a.category == category
                    && filter.matches(a)
                    && (needle.is_empty() || matches_search(a, &needle))
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        shown += items.len();
        widgets::section(ui, &p, category.label(), |ui| {
            ui.add(
                egui::Label::new(
                    crate::i18n::text(category.blurb())
                        .size(12.0)
                        .color(p.muted),
                )
                .wrap(),
            );
            ui.add_space(theme::SPACE_S);
            let mut first = true;
            for a in items {
                if !first {
                    ui.add_space(theme::SPACE_S);
                    ui.separator();
                    ui.add_space(theme::SPACE_S);
                }
                first = false;
                let Some(spec) = components::find(a.id) else {
                    continue;
                };
                changed |= card(app, ui, &p, spec, a, &mut failures, &mut pending);
            }
        });
    }
    if shown == 0 {
        widgets::empty_note(
            ui,
            &p,
            "No components match",
            "Change the filter or clear the search to see the catalog again.",
        );
    }
    let mut latest = current;
    if changed {
        // A toggle, a removal or a started job changes what the cards must say;
        // rebuild at once so no status pill shows a stale state.
        latest = rebuild(app, &failures);
    }
    ui.ctx().data_mut(|d| {
        d.insert_temp(cache_id, latest);
        d.insert_temp(failures_id, failures);
        d.insert_temp(pending_id, pending);
        d.insert_temp(search_id, search);
        d.insert_temp(filter_id, filter_idx);
    });
    if changed {
        ui.ctx().request_repaint();
    }
}

/// One component card. Returns true when the launch configuration changed so
/// the page rebuilds its snapshot.
fn card(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &theme::Palette,
    spec: &components::Component,
    a: &Assessment,
    failures: &mut BTreeMap<String, String>,
    pending: &mut Vec<(crate::jobs::JobKind, String)>,
) -> bool {
    let t = tone(a.status);
    let mut changed = false;
    let mut start: Option<(crate::jobs::JobKind, &'static str)> = None;
    let mut remove: Option<&components::Component> = None;

    ui.horizontal_wrapped(|ui| {
        widgets::status_dot(ui, p, t);
        ui.label(
            crate::i18n::text(a.name)
                .font(theme::semibold(13.5))
                .color(p.ink),
        );
        widgets::pill(ui, p, a.status.label(), t);
    });
    ui.add(egui::Label::new(crate::i18n::text(spec.summary).size(12.5).color(p.body)).wrap());
    ui.add(egui::Label::new(crate::i18n::text(&a.reason).size(12.0).color(t.color(p))).wrap());

    // Version picker. The recommended release is selected first; a click
    // selects another release for the Install / Update / Restore button.
    let releases = components::releases_of(spec);
    let installed_release = a.installed_release;
    let sel_id = egui::Id::new(("feature-release", spec.id));
    let stored_sel: Option<usize> = if releases.len() > 1 {
        ui.ctx().data(|d| d.get_temp(sel_id))
    } else {
        None
    };
    let mut sel = match stored_sel {
        Some(idx) if idx < releases.len() => idx,
        _ => 0,
    };
    if releases.len() > 1 {
        ui.add_space(theme::SPACE_XS);
        ui.label(
            crate::i18n::text("Available versions")
                .size(11.5)
                .color(p.muted),
        );
        for (idx, rel) in releases.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                let marker = if Some(idx) == installed_release {
                    " · installed"
                } else {
                    ""
                };
                if ui
                    .selectable_label(sel == idx, crate::i18n::text(rel.name).size(12.5))
                    .clicked()
                    && sel != idx
                {
                    sel = idx;
                    ui.ctx().data_mut(|d| d.insert_temp(sel_id, idx));
                }
                ui.label(
                    crate::i18n::text(format!("{}  ·  {}{}", rel.date, rel.id, marker))
                        .size(11.0)
                        .color(p.muted),
                );
            });
            if sel == idx {
                ui.add(
                    egui::Label::new(crate::i18n::text(rel.detail).size(11.5).color(p.muted))
                        .wrap(),
                );
            }
        }
    }
    let target = action_target(a, sel, releases);
    let job_kind = components::install_job(spec, target);
    let job = job_kind.and_then(|kind| {
        app.running(kind)
            .map(|j| j.snapshot(|pr| (pr.fraction, pr.message.clone())))
    });
    let action_label = action_label(a, target, releases);

    ui.add_space(theme::SPACE_S);
    ui.horizontal_wrapped(|ui| {
        match spec.action {
            Action::Upscaler(_) | Action::VideoRuntime => {
                if a.status.installable()
                    && widgets::button(ui, p, action_label.as_str(), job.is_none())
                        .on_hover_text(crate::i18n::tr(
                            "Download the official files of the selected version over HTTPS, verify every SHA-256, and stage them for the runtime.",
                        ))
                        .clicked()
                {
                    if let Some(kind) = job_kind {
                        start = Some((kind, spec.id));
                    }
                }
                if a.installed
                    && widgets::button(ui, p, "Remove", job.is_none())
                        .on_hover_text(crate::i18n::tr(
                            "Deletes the files this launcher installed for the component when their SHA-256 matches the pinned package. Files with other contents are left in place.",
                        ))
                        .clicked()
                {
                    remove = Some(spec);
                }
            }
            Action::Reshade => {
                if cfg!(windows) && a.status == Status::Compatible {
                    if widgets::primary_button(ui, p, "Download & install ReShade", true)
                        .on_hover_text(crate::i18n::tr(
                            "Downloads the latest full add-on support setup from reshade.me and runs it for this build's weavecore.exe with Vulkan preselected. Windows asks for administrator approval.",
                        ))
                        .clicked()
                    {
                        install_reshade(app);
                    }
                }
            }
            _ => {}
        }
        match spec.switch {
            Switch::LoadReshade if a.installed => {
                let mut on = app.config.graphics.re_shade;
                ui.label(crate::i18n::text("Load ReShade").size(12.0).color(p.body));
                if widgets::toggle(ui, p, &mut on).changed() {
                    app.config.graphics.re_shade = on;
                    app.note(
                        if on {
                            "ReShade switched on for the next start"
                        } else {
                            "ReShade switched off for the next start"
                        },
                        Tone::Neutral,
                    );
                    changed = true;
                }
            }
            Switch::PerformanceController => {
                let mut on = app.config.performance.controller;
                ui.label(
                    crate::i18n::text("Adaptive Performance Controller")
                        .size(12.0)
                        .color(p.body),
                );
                if widgets::toggle(ui, p, &mut on).changed() {
                    app.config.performance.controller = on;
                    app.note(
                        if on {
                            "Adaptive Performance Controller on"
                        } else {
                            "Adaptive Performance Controller off"
                        },
                        Tone::Neutral,
                    );
                    changed = true;
                }
            }
            Switch::ShaderPrecompile => {
                let mut on = app.config.graphics.shader_precompile;
                ui.label(
                    crate::i18n::text("Shader precompilation")
                        .size(12.0)
                        .color(p.body),
                );
                if widgets::toggle(ui, p, &mut on).changed() {
                    app.config.graphics.shader_precompile = on;
                    app.note(
                        if on {
                            "Shader precompilation on"
                        } else {
                            "Shader precompilation off"
                        },
                        Tone::Neutral,
                    );
                    changed = true;
                }
            }
            _ => {}
        }
        if let Some(page) = spec.control.page() {
            if widgets::button(ui, p, spec.control.label(), true).clicked() {
                app.open(page);
            }
        }
    });
    if let Some((fraction, message)) = &job {
        ui.label(crate::i18n::text(message).size(11.5).color(p.muted));
        widgets::progress_bar(ui, p, Some(*fraction));
    }
    if let Some(target) = remove {
        match components::remove(target) {
            Some(Ok(message)) => {
                app.notify(message, Tone::Ok);
                failures.remove(target.id);
                changed = true;
            }
            Some(Err(error)) => app.notify(error, Tone::Bad),
            None => {}
        }
    }

    let open_id = egui::Id::new(("feature-details", spec.id));
    let mut open: bool = ui.ctx().data(|d| d.get_temp(open_id).unwrap_or(false));
    if widgets::button(ui, p, if open { "Hide details" } else { "Details" }, true).clicked() {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_temp(open_id, open));
    }
    if open {
        ui.add_space(theme::SPACE_S);
        widgets::kv(ui, p, "Publisher", spec.publisher);
        widgets::kv(ui, p, "Source", spec.source);
        widgets::kv(ui, p, "Licence", spec.license);
        widgets::kv(ui, p, "Integration", spec.stage.label());
        widgets::kv(ui, p, "Requires", spec.requires);
        widgets::kv(ui, p, "Hardware finding", &a.requirement);
        widgets::kv(ui, p, "Validated", spec.validated);
        widgets::kv(ui, p, "Available version", &a.available_version);
        if let Some(version) = &a.installed_version {
            widgets::kv(ui, p, "Installed version", version);
        }
        widgets::kv(ui, p, "Runtime verification", &a.runtime);
        widgets::kv(ui, p, "Depends on", &names_of(spec.depends));
        widgets::kv(ui, p, "Conflicts with", &names_of(spec.conflicts));
        ui.add_space(theme::SPACE_S);
        ui.add(egui::Label::new(crate::i18n::text(spec.details).size(12.0).color(p.body)).wrap());
    }

    if let Some((kind, id)) = start {
        app.start(kind);
        // `start` refuses when another job (an updater, for example) is busy.
        if app.running(kind).is_some() {
            failures.remove(id);
            pending.push((kind, id.to_string()));
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(status: Status, installed_release: Option<usize>) -> Assessment {
        components::Assessment {
            id: "fsr-upscaling",
            name: "FSR",
            category: components::Category::Upscaling,
            status,
            installed: installed_release.is_some(),
            enabled: installed_release.is_some(),
            active: false,
            installed_version: None,
            installed_release,
            available_version: String::new(),
            reason: String::new(),
            requirement: String::new(),
            runtime: String::new(),
        }
    }

    #[test]
    fn release_buttons_name_the_selected_version() {
        let fsr = crate::upscalers::Vendor::Fsr.releases();
        assert!(fsr.len() >= 2);
        // Older release installed, latest selected: Update names the latest.
        let a = sample(Status::UpdateAvailable, Some(1));
        assert_eq!(action_target(&a, 0, fsr), 0);
        assert_eq!(
            action_label(&a, 0, fsr),
            format!("Update to {}", fsr[0].name)
        );
        // The installed older release selected while an update is available:
        // the button still targets the latest release, not the installed one.
        assert_eq!(action_target(&a, 1, fsr), 0);
        assert_eq!(
            action_label(&a, action_target(&a, 1, fsr), fsr),
            format!("Update to {}", fsr[0].name)
        );
        // Partial files (no complete release installed): the pick is used.
        let partial = sample(Status::UpdateAvailable, None);
        assert_eq!(action_target(&partial, 1, fsr), 1);
        // Latest installed, older selected: Restore names the older release.
        let a = sample(Status::Installed, Some(0));
        assert_eq!(action_target(&a, 0, fsr), 0);
        assert_eq!(action_label(&a, 0, fsr), "Reinstall");
        assert_eq!(action_target(&a, 1, fsr), 1);
        assert_eq!(action_label(&a, 1, fsr), format!("Restore {}", fsr[1].name));
        // Nothing installed: Install names the selected release.
        let a = sample(Status::Compatible, None);
        assert_eq!(action_label(&a, 0, fsr), format!("Install {}", fsr[0].name));
        assert_eq!(action_label(&a, 1, fsr), format!("Install {}", fsr[1].name));
        // Components without a release list keep the plain install label.
        assert!(components::releases_of(components::find("video-decoder").unwrap()).is_empty());
        assert_eq!(action_label(&a, 0, &[]), "Install");
    }
}
