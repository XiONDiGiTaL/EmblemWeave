//! Performance: one policy, the working systems it coordinates, and the
//! runtime's own measured status. Every control maps to a key the engine reads;
//! the sections that cannot be changed live say so instead of showing a switch
//! that does nothing.

use crate::config::Performance;
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui;

const MODES: &[&str] = &[
    "Automatic",
    "Conservative",
    "Balanced",
    "Aggressive",
    "Manual",
];
const SCENES: &[&str] = &[
    "Auto",
    "Exploration",
    "Crowded",
    "Combat",
    "Cinematic",
    "Menu",
    "Loading",
];
const RESIDENCY: &[&str] = &["Automatic", "On", "Off"];

fn combo(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[&str]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(crate::i18n::tr(value))
        .width(190.0)
        .show_ui(ui, |ui| {
            if !value.is_empty() && !options.iter().any(|o| *o == value.as_str()) {
                ui.selectable_label(true, crate::i18n::tr(value));
                ui.separator();
            }
            for o in options {
                if ui
                    .selectable_label(value.as_str() == *o, crate::i18n::tr(o))
                    .clicked()
                {
                    *value = (*o).to_owned();
                }
            }
        });
}

fn number(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    value: &mut u32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &'static str,
) {
    let mut v = *value as f32;
    if widgets::Slider::new(&mut v, range)
        .suffix(suffix)
        .show(ui, p)
        .changed()
    {
        *value = v.round() as u32;
    }
}

/// The game's own recent frame times. They are measured by the runtime and published once a second; the launcher only draws them.
fn game_frame_history(
    s: &crate::performance::RuntimeStatus,
    ui: &mut egui::Ui,
    p: &theme::Palette,
) {
    if s.frame_history_ms.len() < 2 {
        return;
    }
    ui.add_space(theme::SPACE_S);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(860.0), 110.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::same(6),
        crate::theme::alpha(p.panel_hi, 90),
    );
    let ceil = (s.p99_ms * 1.5).clamp(20.0, 100.0) as f32;
    let fps = if s.target_fps > 0 { s.target_fps } else { 60 };
    let target = 1000.0 / fps as f32;
    let y = |ms: f32| rect.bottom() - (ms / ceil).clamp(0.0, 1.0) * rect.height();
    for (ms, label) in [
        (target, format!("{fps} fps")),
        (target * 2.0, format!("{} fps", (fps / 2).max(1))),
    ] {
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
    let n = s.frame_history_ms.len();
    let step = rect.width() / n as f32;
    for (i, ms) in s.frame_history_ms.iter().enumerate() {
        let x = rect.left() + i as f32 * step;
        let h = (ms / ceil).clamp(0.0, 1.0) * rect.height();
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, rect.bottom() - h),
                egui::pos2(x + step.max(1.0), rect.bottom()),
            ),
            0,
            crate::theme::alpha(p.accent, 150),
        );
    }
    ui.add_space(4.0);
    ui.label(
        crate::i18n::text(crate::i18n::tr_args(
            "The game's last {count} presented frames, oldest on the left. These are the runtime's samples, not the launcher's.",
            &[("count", n.to_string())],
        ))
            .size(11.5)
            .color(p.muted),
    );
}

fn runtime(
    status: Option<&crate::performance::RuntimeStatus>,
    ui: &mut egui::Ui,
    p: &theme::Palette,
) {
    let Some(s) = status else {
        ui.label(
            crate::i18n::text(
                "No live engine snapshot. Start the game and it writes one per second to play/perf_status.json; the F1 Diagnostics tab has the live graphs.",
            )
            .size(12.5)
            .color(p.muted),
        );
        return;
    };
    let audio_issues = s.audio_has_issues();
    let tone =
        if s.bottleneck.contains("VRAM") || s.bottleneck.contains("compilation") || audio_issues {
            Tone::Warn
        } else if s.bottleneck.contains("No dominant") {
            Tone::Ok
        } else {
            Tone::Accent
        };
    widgets::status_line(
        ui,
        p,
        tone,
        &format!("{:.1} fps · {} · {}", s.avg_fps, s.bottleneck, s.scene),
        &format!(
            "1% low {:.1} · 0.1% low {:.1} · P95 {:.2} ms · P99 {:.2} ms",
            s.low1_fps, s.low01_fps, s.p95_ms, s.p99_ms
        ),
    );
    ui.add_space(theme::SPACE_S);
    ui.horizontal_wrapped(|ui| {
        for (label, value) in [
            ("Active CPU", format!("{:.2} ms", s.cpu_ms)),
            (
                "Total GPU",
                if s.game_gpu_ms > 0.0 || s.present_gpu_ms > 0.0 {
                    format!(
                        "{:.2} ms (game {:.2}, present {:.2})",
                        s.gpu_ms, s.game_gpu_ms, s.present_gpu_ms
                    )
                } else {
                    format!("{:.2} ms", s.gpu_ms)
                },
            ),
            ("Upload", format!("{:.2} ms", s.upload_ms)),
            ("Replay", format!("{:.2} ms", s.replay_ms)),
            (
                "VRAM",
                if s.vram_percent >= 0 {
                    if s.vram_used_mb > 0.0 && s.vram_budget_mb > 0.0 {
                        format!(
                            "{}% ({:.2} / {:.2} GB)",
                            s.vram_percent,
                            s.vram_used_mb / 1024.0,
                            s.vram_budget_mb / 1024.0
                        )
                    } else {
                        format!("{}%", s.vram_percent)
                    }
                } else {
                    "unknown".into()
                },
            ),
            ("Shaders", format!("{} waiting", s.shader_backlog)),
            ("Mip offset", format!("{:+.2}", s.mip_bias)),
            ("Changes", format!("{}", s.adjustments)),
        ] {
            widgets::pill(ui, p, &format!("{label}  {value}"), Tone::Neutral);
        }
        if s.frame_gen_ratio > 1.05 {
            widgets::pill(
                ui,
                p,
                &format!("Rendered  {:.1} fps", s.avg_fps),
                Tone::Neutral,
            );
            widgets::pill(
                ui,
                p,
                &format!("Generated  {:.1} fps", s.generated_fps()),
                Tone::Neutral,
            );
            widgets::pill(
                ui,
                p,
                &format!("Displayed  {:.1} fps", s.displayed_fps),
                Tone::Accent,
            );
        }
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
                &format!("Audio queue  {:.1} ms", s.audio_queue_ms),
                Tone::Neutral,
            );
            widgets::pill(
                ui,
                p,
                &format!("Underruns  {}", s.audio_underruns),
                if s.audio_underruns > 0 {
                    Tone::Warn
                } else {
                    Tone::Neutral
                },
            );
            if s.audio_dropped_frames > 0 {
                widgets::pill(
                    ui,
                    p,
                    &format!("Audio drops  {}", s.audio_dropped_frames),
                    Tone::Warn,
                );
            }
        }
        if !s.audio_sink.is_empty() || s.audio_slow_dsp_frames > 0 || s.audio_longest_dsp_ms > 0.0 {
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
    game_frame_history(s, ui, p);
    if !s.profile_reason.is_empty() {
        ui.label(
            crate::i18n::text(crate::i18n::tr_args(
                "Profile: {scene} · {reason}",
                &[
                    ("scene", s.scene.clone()),
                    ("reason", s.profile_reason.clone()),
                ],
            ))
            .size(12.0)
            .color(p.muted),
        );
    }
    if !s.action.is_empty() {
        ui.add_space(4.0);
        ui.label(crate::i18n::text(&s.action).size(12.5).color(p.accent_hi));
    }
    ui.add_space(4.0);
    ui.label(
        crate::i18n::text("This is the game's measurement, refreshed once a second. The graph below is the launcher window's own timing.")
            .size(11.5)
            .color(p.muted),
    );
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    widgets::page_header(
        ui,
        &p,
        "Performance",
        "A measured controller over the engine systems that already exist — no decorative switches, and no silent quality changes.",
    );
    widgets::pending_note(
        ui,
        &p,
        "Stable systems are on by default. Adaptive texture detail is experimental and changes only sampler mip bias. Settings marked restart are read once when the game starts; the F1 Performance tab edits the same keys live.",
    );

    let runtime_now = crate::performance::runtime_status();
    if let Some(s) = &runtime_now {
        widgets::status_line(
            ui,
            &p,
            Tone::Ok,
            "Game is running",
            &format!("{} · {:.1} fps · {}", s.mode, s.avg_fps, s.scene),
        );
        ui.add_space(theme::SPACE_M);
    }

    // Performance advisor: suggestions come only from the live snapshot and the current policy. Applying one
    // keeps a backup of the previous Performance settings so Restore returns to them in one press.
    let recs = runtime_now
        .as_ref()
        .map(|s| crate::performance::recommendations(s, &app.config.performance))
        .unwrap_or_default();
    let mut apply_rec: Option<&'static str> = None;
    let mut restore_backup = false;
    if !recs.is_empty() || app.performance_backup.is_some() {
        widgets::section(ui, &p, "Recommended", |ui| {
            if recs.is_empty() {
                ui.label(
                    crate::i18n::text("No recommendation")
                        .size(12.0)
                        .color(p.muted),
                );
            }
            for r in &recs {
                let tone = if r.confidence == crate::performance::Confidence::Measured {
                    Tone::Accent
                } else {
                    Tone::Neutral
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(r.title)
                            .size(13.5)
                            .strong()
                            .color(p.ink),
                    );
                    widgets::pill(ui, &p, r.confidence.label(), tone);
                });
                ui.label(egui::RichText::new(&r.evidence).size(12.0).color(p.muted));
                ui.label(egui::RichText::new(&r.change).size(12.0).color(p.accent_hi));
                if widgets::button(ui, &p, "Apply", true)
                    .on_hover_text(crate::i18n::tr(
                        "Applies this recommendation now. Restore previous settings can put back the settings from before the first applied recommendation.",
                    ))
                    .clicked()
                {
                    apply_rec = Some(r.id);
                }
                ui.add_space(theme::SPACE_S);
            }
            if app.performance_backup.is_some()
                && widgets::button(ui, &p, "Restore previous settings", true)
                    .on_hover_text(crate::i18n::tr(
                        "Puts back the Performance settings saved before the first applied recommendation.",
                    ))
                    .clicked()
            {
                restore_backup = true;
            }
        });
    }
    if let Some(id) = apply_rec {
        if let Some(r) = recs.iter().find(|r| r.id == id) {
            if app.performance_backup.is_none() {
                app.performance_backup = Some(app.config.performance.clone());
            }
            (r.apply)(&mut app.config.performance);
            app.config.performance.normalize();
            app.notify(
                format!(
                    "{}: {}",
                    crate::i18n::tr("Applied"),
                    crate::i18n::tr(r.title)
                ),
                Tone::Ok,
            );
        }
    }
    if restore_backup {
        if let Some(prev) = app.performance_backup.take() {
            app.config.performance = prev;
            app.config.performance.normalize();
            app.notify(crate::i18n::tr("Restore previous settings"), Tone::Ok);
        }
    }

    let mut apply_reshade = false;
    {
        let perf: &mut Performance = &mut app.config.performance;
        widgets::section(ui, &p, "Automatic optimization", |ui| {
            widgets::setting_row(
                ui,
                &p,
                "Adaptive Performance Controller",
                "Classifies CPU, GPU, VRAM, streaming, shader, scheduling and synchronization pressure from the frame-time distribution. It reports its bottleneck and every action in the F1 Performance tab.",
                |ui| {
                    widgets::toggle(ui, &p, &mut perf.controller);
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Operating mode",
                "Automatic chooses the strength from measured pressure; Conservative, Balanced and Aggressive keep a fixed strength; Manual never actuates. Combat and cinematics are protected in every mode.",
                |ui| {
                    combo(ui, "perf-mode", &mut perf.mode, MODES);
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Target frame rate",
                "The controller's frame-time budget, not a frame limiter. Pacing lives on Display & Frame Pacing in the F1 menu and on Graphics here.",
                |ui| {
                    number(ui, &p, &mut perf.target_fps, 30.0..=240.0, " fps");
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Frame-Time Stability Optimizer",
                "Holds a detail reduction through a spike and counts recurring spikes. It adds no synchronization to the frame loop; the F1 Diagnostics tab records the distribution.",
                |ui| {
                    widgets::toggle(ui, &p, &mut perf.stability);
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Scene-aware profiles",
                "Recognises exploration, crowded areas, combat, cinematics, menus and loading from replay/CPU/GPU workload shape rather than location names.",
                |ui| {
                    widgets::toggle(ui, &p, &mut perf.scene_profiles);
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Profile override",
                "Auto follows the workload. A fixed profile is useful for an A/B run; it does not change the bottleneck classifier.",
                |ui| {
                    combo(ui, "perf-scene", &mut perf.scene_override, SCENES);
                },
            );
        });

        widgets::section(ui, &p, "Rendering", |ui| {
            ui.horizontal_wrapped(|ui| {
                widgets::pill(ui, &p, "Stable", Tone::Ok);
                ui.label(
                    crate::i18n::text("Adaptive LOD, occlusion culling, shadow resizing, effects quality, dynamic resolution, GPU-driven draws and object batching are not exposed as switches: the NVN replay renderer fixes those at startup or has no compatible path. The F1 Performance tab states each limit precisely.")
                        .size(12.0)
                        .color(p.muted),
                );
            });
            ui.add_space(theme::SPACE_S);
            widgets::setting_row(
                ui,
                &p,
                "Adaptive texture detail",
                "Experimental. Under sustained GPU or VRAM pressure the sampler LOD bias moves toward cheaper mips. The native UI is drawn by a separate path and stays sharp; the offset is released when pressure ends. It can soften high-frequency surfaces while it is active.",
                |ui| {
                    widgets::toggle(ui, &p, &mut perf.adaptive_mip);
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Maximum mip offset",
                "The ceiling for that automatic offset. 0.25 is subtle, 0.75 the default, 2.0 aggressive. Only used when adaptive texture detail is on.",
                |ui| {
                    widgets::Slider::new(&mut perf.max_mip_bias, 0.25..=2.0)
                        .fixed_decimals(2)
                        .show(ui, &p);
                },
            );
        });

        widgets::section(ui, &p, "CPU and scheduling", |ui| {
            ui.label(
                crate::i18n::text("Worker pools are sized when the game starts; live resizing of an already-created pool is unsupported because the pools own fixed command buffers and queues. These controls set the startup size and priority that the pools actually use.")
                    .size(12.0)
                    .color(p.muted),
            );
            ui.add_space(theme::SPACE_S);
            widgets::setting_row(
                ui,
                &p,
                "Background texture preparation",
                "Stable. Hashes, cache reads, untiling and BC7 work happen on workers when the game initializes a texture, not on the render thread at first use. Applies at the next start.",
                |ui| {
                    widgets::toggle(ui, &p, &mut perf.tex_prep);
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Preparation workers",
                "0 chooses a third of the hardware threads (2 to 8). Lower it on a low-core CPU so the game and render threads keep their share. Applies at the next start.",
                |ui| {
                    number(ui, &p, &mut perf.tex_prep_threads, 0.0..=8.0, " threads");
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Preparation memory budget",
                "Most finished or queued background texture data held at once. Over it the oldest unused results are dropped and prepared again only if needed. Applies at the next start.",
                |ui| {
                    number(ui, &p, &mut perf.tex_prep_mb, 128.0..=4096.0, " MB");
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Pipeline prewarm and shader parts",
                "Stable. Prewarm builds recorded pipelines for the next run; the pipeline library compiles shader parts on background workers. Both use the persistent pipeline cache. The shader worker cap is on Graphics (Compile threads) so it is set in one place.",
                |ui| {
                    ui.horizontal(|ui| {
                        widgets::toggle(ui, &p, &mut perf.prewarm);
                        ui.add_space(6.0);
                        widgets::toggle(ui, &p, &mut perf.gpl);
                        ui.label(
                            crate::i18n::text("prewarm / library")
                                .size(11.5)
                                .color(p.muted),
                        );
                    });
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Lean draw replay",
                "Stable, existing path: applies only changed Vulkan state, reads resolved bindings in place and pushes only changed uniform buffers. Turn it off only to troubleshoot.",
                |ui| {
                    widgets::toggle(ui, &p, &mut perf.lean_draws);
                },
            );
        });

        widgets::section(ui, &p, "Memory and streaming", |ui| {
            widgets::setting_row(
                ui,
                &p,
                "Upload staging ring",
                "Stable. A persistent host buffer reused as a ring for texture uploads, instead of allocating pinned memory per texture. 0 restores per-upload buffers. Applies at the next start.",
                |ui| {
                    number(ui, &p, &mut perf.staging_ring_mb, 0.0..=1024.0, " MB");
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Upload budget per frame",
                "Stable. Render-thread milliseconds for asset textures that only a pool needs. Past it they stream in over later frames, avoiding one multi-second load-in frame. 0 means no limit. Applies at the next start.",
                |ui| {
                    number(ui, &p, &mut perf.pool_upload_ms, 0.0..=24.0, " ms");
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "VRAM residency",
                "Stable. Demotes textures no recent draw uses when video memory approaches the budget, then restores them when needed. Automatic follows the GPU and the Intel compatibility quirk. Applies at the next start.",
                |ui| {
                    combo(ui, "perf-residency", &mut perf.residency, RESIDENCY);
                },
            );
            widgets::setting_row(
                ui,
                &p,
                "Residency threshold",
                "Share of the video-memory budget over which idle textures may be demoted. Higher uses more VRAM and demotes later; lower protects smaller cards. Applies at the next start.",
                |ui| {
                    number(ui, &p, &mut perf.residency_percent, 50.0..=100.0, " %");
                },
            );
        });

        widgets::section(ui, &p, "Diagnostics and ReShade", |ui| {
            runtime(runtime_now.as_ref(), ui, &p);
            ui.add_space(theme::SPACE_S);
            widgets::setting_row(
                ui,
                &p,
                "XiØN style for the ReShade overlay",
                "Writes the palette into ReShade.ini's documented [STYLE] custom-style keys (StyleIndex 4) when Play starts. ReShade remains third-party: no binary is patched. The first write keeps a .xion-backup beside it.",
                |ui| {
                    widgets::toggle(ui, &p, &mut perf.reshade_theme);
                },
            );
            if widgets::button(ui, &p, "Apply the XiØN style now", true)
                .on_hover_text(crate::i18n::tr(
                    "Requires ReShade.ini next to the built game executable.",
                ))
                .clicked()
            {
                apply_reshade = true;
            }
            if let Some(path) = crate::performance::reshade_ini() {
                ui.label(
                    crate::i18n::text(crate::i18n::tr_args(
                        "ReShade.ini found at {path}",
                        &[("path", path.display().to_string())],
                    ))
                    .size(11.5)
                    .color(p.muted),
                );
            } else {
                ui.label(
                    crate::i18n::text("ReShade.ini is not installed beside the game; install ReShade for this game to use its overlay.")
                        .size(11.5)
                        .color(p.muted),
                );
            }
        });
    }

    // The launcher's own graph; the game's numbers are the live snapshot above.
    crate::pages::diagnostics::frame_times(app, ui, &p);

    if apply_reshade {
        match crate::performance::apply_reshade_theme() {
            Ok(msg) => {
                app.config.performance.reshade_theme = true;
                app.notify(msg, Tone::Ok);
            }
            Err(e) => app.notify(e, Tone::Warn),
        }
    }
}
