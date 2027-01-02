//! Diagnostics: what the runtime and the pipeline measured, with search and
//! an exportable report.

use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{self};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Runtime,
    Recompilation,
    Log,
}

/// The launcher's own frame times, with the 1 % and 0.1 % lows.
pub(crate) fn frame_times(app: &mut App, ui: &mut egui::Ui, p: &crate::theme::Palette) {
    widgets::section(ui, p, "Frame times", |ui| {
        let samples = app.frames.samples();
        let s = app.frames.stats();
        if samples.is_empty() {
            ui.label(crate::i18n::text("No frames measured yet.").color(p.muted));
            return;
        }
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().min(860.0), 130.0),
            egui::Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(6),
            crate::theme::alpha(p.panel_hi, 90),
        );
        // The scale follows the 99th percentile: one start-up hitch would
        // otherwise flatten every other frame against the floor.
        let ceil = (s.p99_ms * 1.5).clamp(20.0, 100.0);
        let span = 1000.0 / 60.0;
        let y = |ms: f32| rect.bottom() - (ms / ceil).clamp(0.0, 1.0) * rect.height();
        for (ms, label) in [(span, "60 fps"), (2.0 * span, "30 fps")] {
            if ms < ceil {
                painter.line_segment(
                    [
                        egui::pos2(rect.left(), y(ms)),
                        egui::pos2(rect.right(), y(ms)),
                    ],
                    egui::Stroke::new(1.0_f32, crate::theme::alpha(p.muted, 60)),
                );
                painter.text(
                    egui::pos2(rect.right() - 4.0, y(ms) - 7.0),
                    egui::Align2::RIGHT_BOTTOM,
                    label,
                    egui::FontId::new(9.5, egui::FontFamily::Proportional),
                    crate::theme::alpha(p.muted, 160),
                );
            }
        }
        let step = rect.width() / samples.len().max(1) as f32;
        for (i, t) in samples.iter().enumerate() {
            let x = rect.left() + i as f32 * step;
            let h = (t * 1000.0 / ceil).clamp(0.0, 1.0) * rect.height();
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, rect.bottom() - h),
                    egui::pos2(x + step.max(1.0), rect.bottom()),
                ),
                0,
                crate::theme::alpha(p.accent, 150),
            );
        }
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            // The label is part of the catalog key, so the number is filled in
            // after the lookup: a composed string would never match an entry.
            for (template, value) in [
                ("Frames  {value}", format!("{}", s.frames)),
                (
                    "Average  {value}",
                    format!("{:.1} fps  ({:.1} ms)", s.avg_fps, s.avg_ms),
                ),
                ("1 % low  {value}", format!("{:.0} fps", s.low1_fps)),
                ("0.1 % low  {value}", format!("{:.0} fps", s.low01_fps)),
                ("Worst frame  {value}", format!("{:.1} ms", s.max_ms)),
            ] {
                let text = crate::i18n::tr_args(template, &[("value", value)]);
                widgets::pill(ui, p, &text, Tone::Neutral);
            }
        });
        ui.add_space(4.0);
        ui.label(crate::i18n::text("Measured on the launcher's window, not the game's: the game draws in its own process.").size(12.0).color(p.muted));
    });
}

/// Settings the launcher saved before it changed something.
fn snapshots(app: &mut App, ui: &mut egui::Ui, p: &crate::theme::Palette) {
    let list = crate::snapshots::list();
    widgets::section(ui, p, "Settings snapshots", |ui| {
        ui.horizontal(|ui| {
            if widgets::button(ui, p, "Snap settings now", true).clicked() {
                match crate::snapshots::take("manual") {
                    Some(dir) => {
                        app.notify(format!("Settings saved to {}", dir.display()), Tone::Ok)
                    }
                    None => app.notify("There are no settings files to copy yet", Tone::Warn),
                }
            }
            ui.label(
                crate::i18n::text(format!(
                    "{}, newest first, taken before the launcher changes a game setting.",
                    list.len()
                ))
                .size(12.5)
                .color(p.muted),
            );
        });
        if list.is_empty() {
            ui.label(crate::i18n::text("None yet.").size(12.5).color(p.muted));
            return;
        }
        for s in list.iter().take(6) {
            ui.horizontal(|ui| {
                ui.label(
                    crate::i18n::text(crate::snapshots::when(&s.name))
                        .font(theme::mono(12.0))
                        .color(p.muted),
                );
                ui.label(crate::i18n::text(crate::snapshots::reason(&s.name)).color(p.body));
                ui.label(
                    crate::i18n::text(s.files.join(", "))
                        .size(11.5)
                        .color(p.muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, p, "Restore", true).clicked() {
                        match crate::snapshots::restore(s) {
                            Ok(files) => {
                                app.notify(format!("Restored {}", files.join(", ")), Tone::Ok)
                            }
                            Err(e) => app.notify(e, Tone::Bad),
                        }
                    }
                });
            });
        }
    });
}

/// Automatic reports for the game, and the launcher's own panic bundles.
fn crashes(app: &mut App, ui: &mut egui::Ui, p: &crate::theme::Palette) {
    let bundles = crate::crash::reports();
    let reports = crate::crash_report::reports();
    widgets::section(ui, p, "Crash reports", |ui| {
        ui.horizontal_wrapped(|ui| {
            if widgets::button(ui, p, "Save a launcher report now", true)
                .on_hover_text(crate::i18n::tr("Writes this build, its settings and the recent activity to the launcher's crashes folder. The game's own crash reports are written automatically."))
                .clicked()
            {
                match crate::crash::write_bundle(&crate::crash::diagnostics_text(), "saved on request") {
                    Some(dir) => app.notify(format!("Report written to {}", dir.display()), Tone::Ok),
                    None => app.notify("The report could not be written", Tone::Bad),
                }
            }
            if crate::crash_report::reports_dir().is_some()
                && widgets::button(ui, p, "Open crash reports", true).clicked()
            {
                if let Some(dir) = crate::crash_report::reports_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = crate::platform::open_folder(&dir);
                }
            }
            if !bundles.is_empty() && widgets::button(ui, p, "Open launcher bundles", true).clicked() {
                if let Some(dir) = crate::crash::reports_dir() {
                    let _ = crate::platform::open_folder(&dir);
                }
            }
        });
        if let Some(latest) = reports.first() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    crate::i18n::text("Newest automatic report:")
                        .size(11.5)
                        .color(p.body),
                );
                ui.label(
                    egui::RichText::new(
                        latest
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| latest.display().to_string()),
                    )
                    .font(theme::mono(11.0))
                    .color(p.ink),
                );
                if widgets::button(ui, p, "Copy", true).clicked() {
                    match crate::crash_report::read(latest) {
                        Ok(text) => {
                            ui.ctx().copy_text(text);
                            app.notify("The crash report was copied to the clipboard", Tone::Ok);
                        }
                        Err(e) => app.notify(
                            format!("The crash report could not be read: {e}"),
                            Tone::Bad,
                        ),
                    }
                }
                if widgets::button(ui, p, "Open", true).clicked() {
                    let _ = crate::platform::reveal_file(latest);
                }
            });
        }
        ui.label(
            egui::RichText::new(crate::i18n::tr_args(
                "{reports} automatic game crash report(s); {bundles} launcher crash bundle(s).",
                &[
                    ("reports", reports.len().to_string()),
                    ("bundles", bundles.len().to_string()),
                ],
            ))
            .size(12.0)
            .color(p.muted),
        );
        ui.label(
            crate::i18n::text(
                "Automatic reports are written when the game ends unexpectedly. They are kept until you delete them and are never uploaded.",
            )
            .size(11.0)
            .color(p.muted),
        );
        #[cfg(windows)]
        {
            ui.add_space(4.0);
            let on = crate::crash_report::dumps_enabled_cached();
            if widgets::button(
                ui,
                p,
                if on { "Turn off Windows crash dumps" } else { "Turn on Windows crash dumps" },
                true,
            )
            .on_hover_text(crate::i18n::tr(
                "Optional. A per-user Windows Error Reporting setting for weavecore.exe only: no administrator rights and no debugger. It makes the next crash leave a minidump beside these reports.",
            ))
            .clicked()
            {
                let result = if on {
                    crate::crash_report::disable_dumps().map(|_| "Windows crash dumps are off for weavecore.exe.".to_string())
                } else {
                    crate::crash_report::enable_dumps()
                        .map(|dir| format!("Windows crash dumps are on for weavecore.exe only. The next dump goes to {}", dir.display()))
                };
                match result {
                    Ok(text) => app.notify(text, Tone::Ok),
                    Err(e) => app.notify(format!("The Windows dump setting could not be changed: {e}"), Tone::Bad),
                }
            }
            ui.label(
                crate::i18n::text(
                    "Dumps are optional: they can be tens of megabytes and contain process memory, so they stay on this PC beside the reports. The textual report is written with or without one.",
                )
                .size(10.5)
                .color(p.muted),
            );
        }
    });
}

/// The newest one-second snapshot the game runtime wrote: frame pacing plus audio queue, underruns and DSP timing. After the
/// game exits this keeps showing the last snapshot from the run folder, marked as the last run.
fn live_game_runtime(ui: &mut egui::Ui, p: &crate::theme::Palette) {
    let live = crate::performance::runtime_status();
    let last_run = live.is_none();
    let Some(s) = live.or_else(crate::performance::runtime_status_snapshot) else {
        return;
    };
    let title = if last_run {
        "Game runtime (last run)"
    } else {
        "Game runtime"
    };
    widgets::section(ui, p, title, |ui| {
        let audio_issues = s.audio_has_issues();
        widgets::status_line(
            ui,
            p,
            if audio_issues { Tone::Warn } else { Tone::Ok },
            &format!("{:.1} fps · {} · {}", s.avg_fps, s.bottleneck, s.scene),
            &format!(
                "1% low {:.1} fps · 0.1% low {:.1} fps · P95 {:.2} ms · P99 {:.2} ms",
                s.low1_fps, s.low01_fps, s.p95_ms, s.p99_ms
            ),
        );
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            widgets::pill(ui, p, &format!("Frames  {}", s.frames), Tone::Neutral);
            widgets::pill(
                ui,
                p,
                &format!("Active CPU  {:.2} ms", s.cpu_ms),
                Tone::Neutral,
            );
            widgets::pill(
                ui,
                p,
                &format!("Total GPU  {:.2} ms", s.gpu_ms),
                Tone::Neutral,
            );
            if !s.audio_sink.is_empty() {
                widgets::pill(
                    ui,
                    p,
                    &format!("Audio  {} @ {} Hz", s.audio_sink, s.audio_sample_rate),
                    Tone::Neutral,
                );
                widgets::pill(
                    ui,
                    p,
                    &format!(
                        "Audio queue  {:.1} ms ({:.1}..{:.1})",
                        s.audio_queue_ms, s.audio_queue_low_ms, s.audio_queue_peak_ms
                    ),
                    Tone::Neutral,
                );
                widgets::pill(
                    ui,
                    p,
                    &format!("Audio underruns  {}", s.audio_underruns),
                    if s.audio_underruns > 0 {
                        Tone::Warn
                    } else {
                        Tone::Neutral
                    },
                );
                widgets::pill(
                    ui,
                    p,
                    &format!("Audio dropped  {}", s.audio_dropped_frames),
                    if s.audio_dropped_frames > 0 {
                        Tone::Warn
                    } else {
                        Tone::Neutral
                    },
                );
            }
            if !s.audio_sink.is_empty()
                || s.audio_slow_dsp_frames > 0
                || s.audio_longest_dsp_ms > 0.0
            {
                let dsp_warn = s.audio_dsp_is_slow();
                widgets::pill(
                    ui,
                    p,
                    &format!("Slow DSP frames  {}", s.audio_slow_dsp_frames),
                    if dsp_warn { Tone::Warn } else { Tone::Neutral },
                );
                widgets::pill(
                    ui,
                    p,
                    &format!("Longest DSP  {:.1} ms", s.audio_longest_dsp_ms),
                    if dsp_warn { Tone::Warn } else { Tone::Neutral },
                );
            }
        });
        let note = if last_run {
            "Last snapshot saved by the game runtime before it exited. Queue values come from the active host audio sink; underruns, drops and slow DSP frames are cumulative for that session. A slow DSP frame takes more than 15 ms."
        } else {
            "Refreshed once a second by the game runtime. Queue values come from the active host audio sink; underruns, drops and slow DSP frames are cumulative for the session. A slow DSP frame takes more than 15 ms."
        };
        ui.label(crate::i18n::text(note).size(11.5).color(p.muted));
    });
}

fn matches(filter: &str, text: &str) -> bool {
    filter.is_empty() || text.to_lowercase().contains(&filter.to_lowercase())
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    widgets::page_header(
        ui,
        &p,
        "Diagnostics",
        "Measurements from the runtime and the recompiler, for troubleshooting and bug reports.",
    );

    ui.horizontal(|ui| {
        for (tab, label) in [
            (Tab::Runtime, "Runtime"),
            (Tab::Recompilation, "Recompilation"),
            (Tab::Log, "Activity log"),
        ] {
            if ui
                .selectable_label(
                    app.diag_tab == tab,
                    crate::i18n::text(label).font(theme::semibold(14.0)),
                )
                .clicked()
            {
                app.diag_tab = tab;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::button(ui, &p, "Export report…", true).clicked() {
                export(app);
            }
            if widgets::button(ui, &p, "Copy diagnostic summary", true)
                .on_hover_text(crate::i18n::tr(
                    "Copies one redacted text block with the launcher and system versions, CPU, memory, Vulkan devices, game build, mods, caches, the last completed startup stage and the ends of the relevant logs. Nothing is uploaded.",
                ))
                .clicked()
            {
                let profiles = crate::gpu::cached_profiles().unwrap_or_default();
                let text = crate::report::diagnostic_summary(app, &profiles);
                ui.ctx().copy_text(text);
                app.notify("Diagnostic summary copied to the clipboard", Tone::Ok);
            }
            ui.add(
                egui::TextEdit::singleline(&mut app.diag_filter)
                    .hint_text(crate::i18n::tr("🔍 Filter"))
                    .desired_width(220.0),
            );
        });
    });
    widgets::status_line(
        ui,
        &p,
        if app.config.mod_safe_mode {
            Tone::Warn
        } else {
            Tone::Neutral
        },
        "Launch mode",
        crate::mods::mod_safe_mode_label(app.config.mod_safe_mode),
    );
    ui.add_space(theme::SPACE_M);
    let filter = app.diag_filter.clone();

    match app.diag_tab {
        Tab::Runtime => {
            // What this processor is and which build of the game code it gets: the first thing a "code 4" report needs (cpu.rs).
            widgets::section(ui, &p, "This PC", |ui| {
                let f = crate::cpu::probe();
                let chosen = crate::cpu::choose(&f);
                widgets::kv(
                    ui,
                    &p,
                    "Processor",
                    if f.brand.is_empty() {
                        "unknown"
                    } else {
                        f.brand.as_str()
                    },
                );
                widgets::kv(
                    ui,
                    &p,
                    "Instruction sets",
                    &format!(
                        "SSE4.2 {} · POPCNT {} · CMPXCHG16B {} · AVX {} · FMA3 {} · AVX2 {} · BMI2 {}",
                        if f.sse42 { "yes" } else { "no" },
                        if f.popcnt { "yes" } else { "no" },
                        if f.cx16 { "yes" } else { "no" },
                        if f.avx { "yes" } else { "no" },
                        if f.fma { "yes" } else { "no" },
                        if f.avx2 { "yes" } else { "no" },
                        if f.bmi2 { "yes" } else { "no" }
                    ),
                );
                match &chosen {
                    Ok(v) => widgets::kv(
                        ui,
                        &p,
                        "Build for this CPU",
                        &format!("{} ({})", v.key(), v.label()),
                    ),
                    Err(why) => widgets::mono_line(ui, &widgets::demangle_line(why), p.warn),
                }
            });
            live_game_runtime(ui, &p);
            frame_times(app, ui, &p);
            snapshots(app, ui, &p);
            crashes(app, ui, &p);
            let Some((r, ms)) = &app.last_boot else {
                widgets::section(ui, &p, "", |ui| {
                    ui.label(
                        crate::i18n::text(
                            "No boot test has run this session. Run one from the Overview.",
                        )
                        .color(p.body),
                    );
                });
                return;
            };
            widgets::section(ui, &p, "Stop", |ui| {
                widgets::mono_line(ui, &widgets::demangle_line(&r.stop.describe()), p.warn);
                ui.add_space(theme::SPACE_S);
                widgets::kv(ui, &p, "Phase", &r.phase);
                widgets::kv(ui, &p, "Completed phases", &r.phases.join(" → "));
                widgets::kv(ui, &p, "Instructions", &crate::fmt_count(r.steps));
                widgets::kv(
                    ui,
                    &p,
                    "Distinct functions",
                    &crate::fmt_count(r.distinct_functions as u64),
                );
                widgets::kv(
                    ui,
                    &p,
                    "Host calls",
                    &format!(
                        "{} ({} services available)",
                        crate::fmt_count(r.host_calls),
                        r.host_implemented
                    ),
                );
                widgets::kv(
                    ui,
                    &p,
                    "Threads / switches",
                    &format!("{} / {}", r.threads, crate::fmt_count(r.switches)),
                );
                widgets::kv(ui, &p, "Wall time", &format!("{:.2}s", *ms as f32 / 1000.0));
            });
            widgets::section(ui, &p, "Guest threads", |ui| {
                for t in r.thread_states.iter().filter(|t| matches(&filter, t)) {
                    let tone = if t.contains("running") {
                        Tone::Accent
                    } else if t.contains("waiting") {
                        Tone::Neutral
                    } else {
                        Tone::Warn
                    };
                    ui.horizontal(|ui| {
                        widgets::pill(
                            ui,
                            &p,
                            if t.contains("running") {
                                "running"
                            } else if t.contains("waiting") {
                                "waiting"
                            } else {
                                "ready"
                            },
                            tone,
                        );
                        widgets::mono_line(ui, &widgets::demangle_line(t), p.body);
                    });
                }
            });
            widgets::section(ui, &p, "Host events", |ui| {
                for l in r.host_log.iter().filter(|l| matches(&filter, l)) {
                    widgets::mono_line(ui, l, p.body);
                }
            });
            widgets::section(ui, &p, "Imports reached", |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("imports")
                    .max_height(crate::widgets::list_height(ui, 0.26))
                    .show(ui, |ui| {
                        for i in r.import_calls.iter().filter(|i| {
                            matches(&filter, &i.name)
                                || matches(&filter, &widgets::demangle(&i.name))
                        }) {
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [70.0, 16.0],
                                    egui::Label::new(
                                        crate::i18n::text(crate::fmt_count(i.calls))
                                            .font(theme::mono(12.0))
                                            .color(p.accent_hi),
                                    ),
                                );
                                ui.label(
                                    crate::i18n::text(widgets::demangle(&i.name))
                                        .font(theme::mono(12.0))
                                        .color(p.body),
                                )
                                .on_hover_text(&i.name);
                            });
                        }
                    });
            });
            widgets::section(ui, &p, "Last events before the stop", |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("recent")
                    .max_height(crate::widgets::list_height(ui, 0.30))
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for e in r.recent.iter().filter(|e| matches(&filter, e)) {
                            widgets::mono_line(ui, &widgets::demangle_line(e), p.body);
                        }
                    });
            });
            widgets::section(ui, &p, "Hottest functions", |ui| {
                for h in &r.hot {
                    widgets::kv(
                        ui,
                        &p,
                        &format!("0x{:x}", h.addr),
                        &format!(
                            "{} entries, {} instructions",
                            crate::fmt_count(h.entries),
                            crate::fmt_count(h.instructions)
                        ),
                    );
                }
            });
        }
        Tab::Recompilation => match app.last_pipeline.as_ref().and_then(|s| s.report.as_ref()) {
            None => {
                widgets::section(ui, &p, "", |ui| {
                    ui.label(
                        crate::i18n::text("The pipeline has not run this session.").color(p.body),
                    );
                });
            }
            Some(r) => {
                widgets::section(ui, &p, "Lift report", |ui| {
                    let json = serde_json::to_string_pretty(r).unwrap_or_default();
                    for line in json.lines().filter(|l| matches(&filter, l)) {
                        ui.label(
                            crate::i18n::text(line)
                                .font(theme::mono(12.0))
                                .color(p.body),
                        );
                    }
                });
            }
        },
        Tab::Log => {
            widgets::section(ui, &p, "Log files", |ui| {
                let dir = crate::jobs::log_dir();
                let folder = dir
                    .as_ref()
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| crate::platform::NO_DATA_DIR.into());
                widgets::kv(ui, &p, "Folder", &folder);
                if let Some(path) = &app.last_job_log_path {
                    widgets::kv(ui, &p, "Last task", &path.display().to_string());
                }
                if let Some(dir) = &dir {
                    if widgets::button(ui, &p, "Open the log folder", true).clicked() {
                        let _ = crate::platform::open_folder(dir);
                    }
                }
                ui.label(
                    crate::i18n::text("Every task writes its own file there: what it ran, the whole output of the tools it called, and why it stopped.")
                        .size(12.5)
                        .color(p.muted),
                );
            });
            widgets::section(ui, &p, "Activity", |ui| {
                for a in app
                    .activity
                    .iter()
                    .rev()
                    .filter(|a| matches(&filter, &a.text))
                {
                    ui.horizontal(|ui| {
                        ui.label(
                            crate::i18n::text(&a.at)
                                .font(theme::mono(11.5))
                                .color(p.muted),
                        );
                        ui.label(crate::i18n::text(&a.text).color(a.tone.color(&p)));
                    });
                }
            });
            widgets::section(ui, &p, "Last task log", |ui| {
                for l in app.last_job_log.iter().filter(|l| matches(&filter, l)) {
                    ui.label(crate::i18n::text(l).font(theme::mono(12.0)).color(p.body));
                }
            });
        }
    }
}

/// Write everything this page shows to a text file the user chooses.
fn export(app: &mut App) {
    let Some(path) = crate::pickers::FileDialog::new()
        .set_file_name("emblemweave-diagnostics.txt")
        .save_file()
    else {
        return;
    };
    let mut out = String::new();
    out.push_str(&format!(
        "EmblemWeave {} ({})\n\n",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV")
    ));
    out.push_str("== game data ==\n");
    for c in &app.game.checks {
        out.push_str(&format!("{:?} {}: {}\n", c.severity, c.label, c.detail));
    }
    if let Some((r, ms)) = &app.last_boot {
        out.push_str(&format!("\n== runtime ({ms} ms) ==\n{}\n", r.headline()));
        for t in &r.thread_states {
            out.push_str(&format!("{t}\n"));
        }
        for l in &r.host_log {
            out.push_str(&format!("host: {l}\n"));
        }
        for i in &r.import_calls {
            out.push_str(&format!("import {} x{}\n", i.name, i.calls));
        }
        for e in &r.recent {
            out.push_str(&format!("event {e}\n"));
        }
    }
    if let Some(r) = app.last_pipeline.as_ref().and_then(|s| s.report.as_ref()) {
        out.push_str(&format!(
            "\n== lift ==\n{}\n",
            serde_json::to_string_pretty(r).unwrap_or_default()
        ));
    }
    out.push_str("\n== activity ==\n");
    for a in &app.activity {
        out.push_str(&format!("{} {}\n", a.at, a.text));
    }
    // What the build tools look like on this PC and the tail of the newest log:
    // the report a user attaches has to carry the reason, not just the stage.
    out.push_str(&crate::crash::environment_text());
    match std::fs::write(&path, out) {
        Ok(()) => app.notify(
            format!("Diagnostics written to {}", path.display()),
            Tone::Ok,
        ),
        Err(e) => app.notify(format!("Could not write the report: {e}"), Tone::Bad),
    }
}
