//! The performance policy written to `emblemweave.ini`, and the supported ReShade
//! style bridge.
//!
//! The launcher does not reimplement the engine's optimizations. It maps its
//! controls onto keys the runtime already reads, so the same value is visible
//! in the F1 menu and in `runtime/docs/CONFIG.md`. `values()` is the single
//! mapping; `engine::write_settings` merges it with the graphics and audio
//! mappings before it touches the file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::Performance;

/// `key` -> value, using the dotted `section.key` names the engine writer
/// understands. Only keys the runtime actually reads are emitted.
pub fn values(p: &Performance) -> BTreeMap<String, String> {
    let mut d = BTreeMap::new();
    let b = |v: bool| if v { "1" } else { "0" };
    d.insert("perf.enabled".into(), b(p.controller).into());
    d.insert("perf.mode".into(), p.mode.to_ascii_lowercase());
    d.insert("perf.target_fps".into(), p.target_fps.to_string());
    d.insert("perf.stability".into(), b(p.stability).into());
    d.insert("perf.scene_profiles".into(), b(p.scene_profiles).into());
    d.insert(
        "perf.scene_override".into(),
        p.scene_override.to_ascii_lowercase(),
    );
    d.insert("perf.adaptive_mip".into(), b(p.adaptive_mip).into());
    d.insert("perf.max_mip_bias".into(), format!("{:.2}", p.max_mip_bias));
    d.insert("nvn.staging_ring_mb".into(), p.staging_ring_mb.to_string());
    d.insert("nvn.pool_upload_ms".into(), p.pool_upload_ms.to_string());
    d.insert("nvn.tex_prep".into(), b(p.tex_prep).into());
    d.insert(
        "nvn.tex_prep_threads".into(),
        p.tex_prep_threads.to_string(),
    );
    d.insert("nvn.tex_prep_mb".into(), p.tex_prep_mb.to_string());
    d.insert(
        "gfx.residency".into(),
        match p.residency.as_str() {
            "On" => "on",
            "Off" => "off",
            _ => "auto",
        }
        .into(),
    );
    d.insert(
        "gfx.residency_percent".into(),
        p.residency_percent.to_string(),
    );
    d.insert("nvn.lean_draws".into(), b(p.lean_draws).into());
    d.insert("nvn.prewarm".into(), b(p.prewarm).into());
    d.insert("nvn.gpl".into(), b(p.gpl).into());
    d
}

/// `ReShade.ini` beside the game executable, when ReShade is installed there.
pub fn reshade_ini() -> Option<PathBuf> {
    let path = crate::engine::game_folder()?.join("ReShade.ini");
    path.is_file().then_some(path)
}

/// A font from the Windows folder this machine actually uses. Windows can be installed on a drive other than `C:`, so
/// `C:\Windows\Fonts` is not a safe path any more than `C:\Program Files` was (issue 73).
fn windows_font_from(root: &std::path::Path, name: &str) -> Option<PathBuf> {
    let path = root.join("Fonts").join(name);
    path.is_file().then_some(path)
}

fn windows_font(name: &str) -> Option<PathBuf> {
    windows_font_from(&PathBuf::from(std::env::var_os("SystemRoot")?), name)
}

/// Writes the XiØN palette into ReShade's documented custom style
/// (`[STYLE] StyleIndex=4`, the `Col*` ImGui color keys). ReShade's source
/// reads these keys for that style; no binary is touched and nothing is
/// injected. A one-time `.xion-backup` copy keeps the previous style
/// recoverable.
pub fn apply_reshade_theme() -> Result<String, String> {
    let path = reshade_ini().ok_or_else(|| {
        "ReShade.ini was not found next to the game executable; install ReShade for this game first".to_string()
    })?;
    let original =
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let backup = path.with_extension("ini.xion-backup");
    if !backup.exists() {
        std::fs::write(&backup, &original)
            .map_err(|e| format!("write {}: {e}", backup.display()))?;
    }

    let text = [0.925, 0.929, 0.937, 1.0]; // #ECEDEF
    let muted = [0.545, 0.565, 0.600, 1.0]; // #8B9099
    let bg = [0.020, 0.024, 0.027, 1.0]; // #050607
    let panel = [0.039, 0.043, 0.051, 1.0]; // #0A0B0D
    let surface = [0.047, 0.055, 0.067, 1.0]; // #0C0E11
    let surface_hi = [0.063, 0.075, 0.094, 1.0]; // #101318
    let field = [0.090, 0.106, 0.133, 1.0]; // #171B22
    let field_hover = [0.125, 0.149, 0.192, 1.0]; // #202631
    let field_active = [0.161, 0.204, 0.275, 1.0]; // #293446
    let line = [1.0, 1.0, 1.0, 0.07];
    let line_strong = [1.0, 1.0, 1.0, 0.14];
    let accent = [0.247, 0.502, 1.0, 1.0]; // #3F80FF
    let accent_hi = [0.475, 0.659, 1.0, 1.0]; // #79A8FF
    let accent_deep = [0.102, 0.239, 0.510, 1.0]; // #1A3D82
    let accent_soft = [0.247, 0.502, 1.0, 0.12];
    let accent_mid = [0.247, 0.502, 1.0, 0.20];
    let accent_strong = [0.247, 0.502, 1.0, 0.30];
    let black_55 = [0.0, 0.0, 0.0, 0.55];

    let colors: &[(&str, [f32; 4])] = &[
        ("ColText", text),
        ("ColTextDisabled", muted),
        ("ColWindowBg", [bg[0], bg[1], bg[2], 0.94]),
        ("ColChildBg", surface),
        ("ColPopupBg", [surface[0], surface[1], surface[2], 0.98]),
        ("ColBorder", line),
        ("ColBorderShadow", [0.0, 0.0, 0.0, 0.0]),
        ("ColFrameBg", field),
        ("ColFrameBgHovered", field_hover),
        ("ColFrameBgActive", field_active),
        ("ColTitleBg", panel),
        ("ColTitleBgActive", surface_hi),
        ("ColTitleBgCollapsed", bg),
        ("ColMenuBarBg", panel),
        ("ColScrollbarBg", [0.027, 0.031, 0.039, 1.0]),
        ("ColScrollbarGrab", field_active),
        ("ColScrollbarGrabHovered", accent_deep),
        ("ColScrollbarGrabActive", accent),
        ("ColCheckMark", accent_hi),
        ("ColSliderGrab", accent),
        ("ColSliderGrabActive", accent_hi),
        ("ColButton", field),
        ("ColButtonHovered", field_hover),
        ("ColButtonActive", accent_deep),
        ("ColHeader", accent_soft),
        ("ColHeaderHovered", accent_mid),
        ("ColHeaderActive", accent_strong),
        ("ColSeparator", line),
        ("ColSeparatorHovered", accent_hi),
        ("ColSeparatorActive", accent),
        ("ColResizeGrip", accent_soft),
        ("ColResizeGripHovered", accent_hi),
        ("ColResizeGripActive", accent),
        ("ColTab", [1.0, 1.0, 1.0, 0.0]),
        ("ColTabHovered", accent_mid),
        ("ColTabActive", [0.247, 0.502, 1.0, 0.16]),
        ("ColTabUnfocused", [1.0, 1.0, 1.0, 0.0]),
        ("ColTabUnfocusedActive", [0.247, 0.502, 1.0, 0.08]),
        ("ColPlotLines", accent_hi),
        ("ColPlotLinesHovered", text),
        ("ColPlotHistogram", accent),
        ("ColPlotHistogramHovered", accent_hi),
        ("ColTableHeaderBg", surface_hi),
        ("ColTableBorderStrong", line_strong),
        ("ColTableBorderLight", line),
        ("ColTableRowBg", [0.0, 0.0, 0.0, 0.0]),
        ("ColTableRowBgAlt", [1.0, 1.0, 1.0, 0.025]),
        ("ColTextSelectedBg", [0.247, 0.502, 1.0, 0.45]),
        ("ColDragDropTarget", accent_hi),
        ("ColNavHighlight", accent_hi),
        ("ColNavWindowingHighlight", [1.0, 1.0, 1.0, 0.70]),
        ("ColModalWindowDimBg", black_55),
    ];
    let mut out = original;
    out = crate::engine::set_ini_key(&out, "STYLE", "StyleIndex", "4");
    out = crate::engine::set_ini_key(&out, "STYLE", "Alpha", "1.000000");
    out = crate::engine::set_ini_key(
        &out,
        "STYLE",
        "ColFPSText",
        "0.475000,0.659000,1.000000,1.000000",
    );
    for (key, c) in colors {
        let value = format!("{:.6},{:.6},{:.6},{:.6}", c[0], c[1], c[2], c[3]);
        out = crate::engine::set_ini_key(&out, "STYLE", key, &value);
    }
    for (key, value) in [
        ("WindowRounding", "14"),
        ("ChildRounding", "10"),
        ("FrameRounding", "8"),
        ("PopupRounding", "10"),
        ("ScrollbarRounding", "8"),
        ("GrabRounding", "8"),
        ("TabRounding", "8"),
        ("BorderSize", "1"),
        ("FrameBorderSize", "1"),
        ("WindowBorderSize", "1"),
    ] {
        out = crate::engine::set_ini_key(&out, "STYLE", key, value);
    }
    if let Some(font) = windows_font("segoeui.ttf") {
        out = crate::engine::set_ini_key(&out, "STYLE", "Font", &font.display().to_string());
        out = crate::engine::set_ini_key(&out, "STYLE", "FontSize", "16.000000");
    }
    std::fs::write(&path, out).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(format!(
        "XiØN style written to {} (previous style saved as {})",
        path.display(),
        backup.display()
    ))
}

/// The runtime's one-second controller snapshot. Missing means the game is not
/// running (or has not presented a frame since this build); stale means the same.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
pub struct RuntimeStatus {
    pub updated_unix_ms: u64,
    pub frames: u64,
    pub enabled: bool,
    pub mode: String,
    pub scene: String,
    pub bottleneck: String,
    pub avg_fps: f64,
    pub low1_fps: f64,
    pub low01_fps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub cpu_ms: f64,
    pub gpu_ms: f64,
    pub upload_ms: f64,
    pub replay_ms: f64,
    /// The last presented frame times, oldest first. Older runtimes did not write it.
    #[serde(default)]
    pub frame_history_ms: Vec<f32>,
    pub vram_percent: i32,
    pub shader_backlog: i32,
    pub target_fps: u32,
    pub mip_bias: f32,
    pub adjustments: u64,
    pub spikes: u64,
    pub action: String,
    pub profile_reason: String,
    /// Audio telemetry from the runtime's active sink. Missing in older snapshots.
    #[serde(default)]
    pub audio_sink: String,
    #[serde(default)]
    pub audio_sample_rate: u32,
    #[serde(default)]
    pub audio_underruns: u64,
    #[serde(default)]
    pub audio_dropped_frames: u64,
    #[serde(default)]
    pub audio_queue_ms: f64,
    #[serde(default)]
    pub audio_queue_low_ms: f64,
    #[serde(default)]
    pub audio_queue_peak_ms: f64,
    #[serde(default)]
    pub audio_slow_dsp_frames: u64,
    #[serde(default)]
    pub audio_longest_dsp_ms: f64,
    /// GPU time split: game submissions and the present pass. Missing in older snapshots.
    #[serde(default)]
    pub game_gpu_ms: f64,
    #[serde(default)]
    pub present_gpu_ms: f64,
    /// Frame-limiter wait inside the frame interval (not CPU work).
    #[serde(default)]
    pub pacing_wait_ms: f64,
    /// Process video-memory use and budget from VK_EXT_memory_budget / VMA. Zero when not known.
    #[serde(default)]
    pub vram_used_mb: f64,
    #[serde(default)]
    pub vram_budget_mb: f64,
    /// Displayed frames per rendered frame (0 or <= 1: frame generation off).
    #[serde(default)]
    pub frame_gen_ratio: f32,
    /// Rendered fps scaled by frame generation; equals avg_fps without frame generation.
    #[serde(default)]
    pub displayed_fps: f64,
}

impl RuntimeStatus {
    /// Frames per second added by frame generation (displayed minus rendered); zero when it is off.
    pub fn generated_fps(&self) -> f64 {
        if self.frame_gen_ratio > 1.05 && self.displayed_fps > self.avg_fps {
            self.displayed_fps - self.avg_fps
        } else {
            0.0
        }
    }

    /// True when the last DSP frame or the count points at a frame over the runtime's 15 ms threshold.
    pub fn audio_dsp_is_slow(&self) -> bool {
        self.audio_slow_dsp_frames > 0 || self.audio_longest_dsp_ms > 15.0
    }

    /// True when the audio telemetry shows underruns, dropped frames or slow DSP frames.
    pub fn audio_has_issues(&self) -> bool {
        self.audio_underruns > 0 || self.audio_dropped_frames > 0 || self.audio_dsp_is_slow()
    }

    /// One line for diagnostic reports and bundles; empty when the snapshot has no audio data. `label` is "live"/"last"
    /// (or "Live"/"Last").
    pub fn audio_report_line(&self, label: &str) -> String {
        if !self.audio_sink.is_empty() {
            return format!(
                "{label} audio: {} @ {} Hz · queue {:.1} ms ({:.1}..{:.1} ms) · underruns {} · dropped frames {} · slow DSP frames {} · longest DSP {:.1} ms\n",
                self.audio_sink,
                self.audio_sample_rate,
                self.audio_queue_ms,
                self.audio_queue_low_ms,
                self.audio_queue_peak_ms,
                self.audio_underruns,
                self.audio_dropped_frames,
                self.audio_slow_dsp_frames,
                self.audio_longest_dsp_ms
            );
        }
        if self.audio_slow_dsp_frames > 0 || self.audio_longest_dsp_ms > 0.0 {
            return format!(
                "{label} audio: slow DSP frames {} · longest DSP {:.1} ms\n",
                self.audio_slow_dsp_frames, self.audio_longest_dsp_ms
            );
        }
        String::new()
    }
}

/// How strong the evidence behind a recommendation is. `Measured` means the live snapshot shows the condition;
/// `Likely` means the condition is measured but the benefit of the change is an expectation, not a measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    Measured,
    Likely,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::Measured => "Measured",
            Confidence::Likely => "Likely",
        }
    }
}

/// One data-backed suggestion for the Performance page. Nothing is changed until the user presses Apply;
/// the caller keeps one backup of `Performance` so a single Restore returns to the settings from before.
#[derive(Debug, Clone)]
pub struct Recommendation {
    pub id: &'static str,
    pub title: &'static str,
    /// The live numbers and classifier result the suggestion is based on.
    pub evidence: String,
    /// The exact setting change, in words; `apply` makes it.
    pub change: String,
    pub confidence: Confidence,
    pub apply: fn(&mut Performance),
}

/// Suggestions derived only from the live runtime snapshot and the current policy. A snapshot that is missing,
/// empty or older than 30 frames produces nothing; the classifier's words are observations, not proof of cause.
pub fn recommendations(s: &RuntimeStatus, p: &Performance) -> Vec<Recommendation> {
    let mut out = Vec::new();
    if s.updated_unix_ms == 0 || s.frames < 30 {
        return out;
    }
    let target_fps = if s.target_fps > 0 { s.target_fps } else { 60 };
    let target_ms = 1000.0 / target_fps as f64;
    let gpu_pressure = s.bottleneck == "GPU-bound" && s.gpu_ms > target_ms * 0.9;
    let vram_pressure = s.bottleneck == "VRAM pressure" || s.vram_percent >= 92;
    let cpu_bound = s.bottleneck == "CPU-bound" || s.bottleneck == "CPU scheduling";
    let streaming = s.bottleneck == "Streaming";
    let shader_pressure = s.bottleneck == "Shader compilation" || s.shader_backlog >= 16;
    let spike_ratio = if s.p50_ms > 0.0 {
        s.p99_ms / s.p50_ms
    } else {
        0.0
    };
    let stability_pressure =
        s.bottleneck == "Synchronization stalls" || (s.p50_ms > 0.0 && spike_ratio > 2.0);

    // Adaptive texture detail: the one live control the controller owns.
    if !p.adaptive_mip && (gpu_pressure || vram_pressure) && p.max_mip_bias > 0.0 {
        let evidence = if vram_pressure {
            if s.vram_used_mb > 0.0 && s.vram_budget_mb > 0.0 {
                format!(
                    "Video memory use is {}% of the process budget ({:.2} of {:.2} GB) and the controller classifies the frame as {}.",
                    s.vram_percent,
                    s.vram_used_mb / 1024.0,
                    s.vram_budget_mb / 1024.0,
                    s.bottleneck
                )
            } else {
                format!(
                    "Video memory use is {}% of the process budget and the controller classifies the frame as {}.",
                    s.vram_percent, s.bottleneck
                )
            }
        } else {
            format!(
                "Total GPU work is {:.2} ms/frame ({:.0}% of the {:.1} ms budget for {} fps) and the controller classifies the frame as {}.",
                s.gpu_ms,
                s.gpu_ms / target_ms * 100.0,
                target_ms,
                target_fps,
                s.bottleneck
            )
        };
        out.push(Recommendation {
            id: "gpu_adaptive_mip",
            title: "Adaptive texture detail under GPU/VRAM pressure",
            evidence,
            change: format!(
                "Turns on Adaptive texture detail and the controller{}. While pressure lasts, the sampler mip offset can rise to +{:.2} and it is released after a quiet interval. The native UI uses a separate path.",
                if p.mode == "Manual" {
                    " and switches Manual mode to Automatic, which drives it"
                } else {
                    ""
                },
                p.max_mip_bias
            ),
            confidence: Confidence::Measured,
            apply: |p| {
                p.adaptive_mip = true;
                p.controller = true;
                if p.mode == "Manual" {
                    p.mode = "Automatic".into();
                }
            },
        });
    }

    // VRAM: lower the residency threshold so idle textures are demoted earlier.
    if vram_pressure && p.residency != "Off" && p.residency_percent > 50 {
        let from = p.residency_percent;
        let to = from.saturating_sub(10).clamp(50, 90);
        let evidence = if s.vram_used_mb > 0.0 && s.vram_budget_mb > 0.0 {
            format!(
                "Video memory use is {}% of the process budget ({:.2} of {:.2} GB); the controller classifies the frame as {}.",
                s.vram_percent,
                s.vram_used_mb / 1024.0,
                s.vram_budget_mb / 1024.0,
                s.bottleneck
            )
        } else {
            format!(
                "Video memory use is {}% of the process budget; the controller classifies the frame as {}.",
                s.vram_percent, s.bottleneck
            )
        };
        out.push(Recommendation {
            id: "vram_residency",
            title: "Demote idle textures sooner",
            evidence,
            change: format!(
                "Lowers the residency threshold from {from}% to {to}%. Idle textures are released at the next start; resident textures are not touched."
            ),
            confidence: Confidence::Likely,
            apply: |p| {
                p.residency_percent = p.residency_percent.saturating_sub(10).clamp(50, 90);
            },
        });
    }

    // CPU: draw submission and texture preparation are the two host costs the launcher can move.
    if cpu_bound && !p.lean_draws {
        out.push(Recommendation {
            id: "cpu_lean_draws",
            title: "Turn on lean draw submission",
            evidence: format!(
                "Active CPU time is {:.2} ms/frame against a {:.1} ms budget and the controller classifies the frame as {}.",
                s.cpu_ms, target_ms, s.bottleneck
            ),
            change: "Turns on lean draw submission, which skips redundant state and descriptor work on the render thread. Applies at the next start.".into(),
            confidence: Confidence::Likely,
            apply: |p| p.lean_draws = true,
        });
    }
    if cpu_bound && !p.tex_prep {
        out.push(Recommendation {
            id: "cpu_tex_prep",
            title: "Move texture preparation off the render thread",
            evidence: format!(
                "Active CPU time is {:.2} ms/frame; texture preparation is currently done on the render thread because background preparation is off.",
                s.cpu_ms
            ),
            change: "Turns on background texture preparation so decoding and staging run on worker threads. Applies at the next start.".into(),
            confidence: Confidence::Likely,
            apply: |p| p.tex_prep = true,
        });
    }

    // Streaming: background preparation, then a larger upload slice.
    if streaming && !p.tex_prep {
        out.push(Recommendation {
            id: "streaming_tex_prep",
            title: "Turn on background texture preparation",
            evidence: format!(
                "Texture upload work is {:.2} ms/frame and the controller classifies the frame as {}.",
                s.upload_ms, s.bottleneck
            ),
            change: "Turns on background texture preparation so uploads are prepared before they reach the render thread. Applies at the next start.".into(),
            confidence: Confidence::Measured,
            apply: |p| p.tex_prep = true,
        });
    } else if streaming && p.pool_upload_ms < 12 {
        let from = p.pool_upload_ms;
        let to = (from + 2).min(12);
        out.push(Recommendation {
            id: "streaming_upload_budget",
            title: "Raise the per-frame upload budget",
            evidence: format!(
                "Texture upload work is {:.2} ms/frame and the controller classifies the frame as {}.",
                s.upload_ms, s.bottleneck
            ),
            change: format!(
                "Raises the per-frame texture upload budget from {from} to {to} ms so queued uploads finish sooner. Applies at the next start; a larger slice can lengthen the slowest frames."
            ),
            confidence: Confidence::Likely,
            apply: |p| p.pool_upload_ms = (p.pool_upload_ms + 2).min(12),
        });
    }

    // Shader and pipeline preparation.
    if shader_pressure && !p.prewarm {
        out.push(Recommendation {
            id: "shader_prewarm",
            title: "Turn on background pipeline prewarm",
            evidence: format!(
                "{} shader job(s) are waiting or running and the controller classifies the frame as {}.",
                s.shader_backlog, s.bottleneck
            ),
            change: "Turns on background pipeline prewarm with the recorded key list. Applies at the next start.".into(),
            confidence: Confidence::Measured,
            apply: |p| p.prewarm = true,
        });
    } else if shader_pressure && p.prewarm && !p.gpl {
        out.push(Recommendation {
            id: "shader_gpl",
            title: "Turn on parallel shader preparation",
            evidence: format!(
                "{} shader job(s) are waiting or running with prewarm already on; the controller classifies the frame as {}.",
                s.shader_backlog, s.bottleneck
            ),
            change: "Turns on graphics pipeline library parallel preparation so vertex and fragment shader parts build together. Applies at the next start.".into(),
            confidence: Confidence::Measured,
            apply: |p| p.gpl = true,
        });
    }

    // Frame-time stability.
    if stability_pressure && !p.stability {
        out.push(Recommendation {
            id: "frame_stability",
            title: "Hold detail through frame-time spikes",
            evidence: format!(
                "P99 frame time is {:.2} ms against a {:.2} ms median ({:.1}x spread) with {} recorded spike(s); the controller classifies the frame as {}.",
                s.p99_ms, s.p50_ms, spike_ratio, s.spikes, s.bottleneck
            ),
            change: "Turns on the Frame-Time Stability Optimizer. It holds an active adaptive texture-detail reduction through a spike so the image does not change mid-stutter, and records the spikes. Applies at the next start.".into(),
            confidence: Confidence::Likely,
            apply: |p| p.stability = true,
        });
    }

    out
}

fn parse_runtime_status(text: &str, now_ms: u64, max_age_ms: Option<u64>) -> Option<RuntimeStatus> {
    let status: RuntimeStatus = serde_json::from_str(text).ok()?;
    match max_age_ms {
        Some(max_age) => {
            (now_ms.saturating_sub(status.updated_unix_ms) < max_age).then_some(status)
        }
        None => Some(status),
    }
}

fn read_runtime_status(max_age_ms: Option<u64>) -> Option<RuntimeStatus> {
    let path = crate::engine::run_dir()?.join("perf_status.json");
    let text = std::fs::read_to_string(path).ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    parse_runtime_status(&text, now, max_age_ms)
}

/// The newest snapshot from a live game (written within the last 5 seconds).
pub fn runtime_status() -> Option<RuntimeStatus> {
    read_runtime_status(Some(5_000))
}

/// The last snapshot in the run folder, even after the game has exited. Reports use this when no live game is running.
pub fn runtime_status_snapshot() -> Option<RuntimeStatus> {
    read_runtime_status(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_uses_the_keys_the_runtime_reads() {
        let p = Performance::default();
        let d = values(&p);
        assert_eq!(d.get("perf.enabled").map(String::as_str), Some("1"));
        assert_eq!(d.get("perf.mode").map(String::as_str), Some("automatic"));
        assert_eq!(d.get("perf.target_fps").map(String::as_str), Some("60"));
        assert_eq!(
            d.get("nvn.staging_ring_mb").map(String::as_str),
            Some("256")
        );
        assert_eq!(d.get("nvn.pool_upload_ms").map(String::as_str), Some("6"));
        assert_eq!(d.get("nvn.tex_prep").map(String::as_str), Some("1"));
        assert_eq!(d.get("gfx.residency").map(String::as_str), Some("auto"));
        assert_eq!(
            d.get("gfx.residency_percent").map(String::as_str),
            Some("80")
        );
        assert!(
            !d.contains_key("nvn.gpl_threads"),
            "Graphics owns the shared shader worker cap"
        );
    }

    #[test]
    fn a_style_font_is_found_under_the_reported_windows_folder() {
        let dir = std::env::temp_dir().join(format!("ew-font-{}", std::process::id()));
        let fonts = dir.join("Fonts");
        std::fs::create_dir_all(&fonts).unwrap();
        std::fs::write(fonts.join("segoeui.ttf"), "font").unwrap();
        assert_eq!(
            windows_font_from(&dir, "segoeui.ttf"),
            Some(fonts.join("segoeui.ttf"))
        );
        assert_eq!(windows_font_from(&dir, "missing.ttf"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn labels_normalize_to_engine_words() {
        let mut p = Performance::default();
        p.mode = "aggressive".into();
        p.scene_override = "Crowded".into();
        p.residency = "Off".into();
        p.normalize();
        let d = values(&p);
        assert_eq!(d.get("perf.mode").map(String::as_str), Some("aggressive"));
        assert_eq!(
            d.get("perf.scene_override").map(String::as_str),
            Some("crowded")
        );
        assert_eq!(d.get("gfx.residency").map(String::as_str), Some("off"));
    }

    #[test]
    fn runtime_status_accepts_live_snapshots_and_rejects_stale_ones() {
        let status = RuntimeStatus {
            updated_unix_ms: 1_000,
            avg_fps: 59.5,
            audio_sink: "sdl".into(),
            audio_underruns: 2,
            ..RuntimeStatus::default()
        };
        let text = serde_json::to_string(&status).unwrap();
        let live = parse_runtime_status(&text, 5_000, Some(5_000)).unwrap();
        assert_eq!(live.avg_fps, 59.5);
        assert_eq!(live.audio_sink, "sdl");
        assert_eq!(live.audio_underruns, 2);
        assert!(parse_runtime_status(&text, 6_000, Some(5_000)).is_none());
        let last = parse_runtime_status(&text, 60_000, None).unwrap();
        assert_eq!(last.audio_sink, "sdl");
        assert_eq!(last.audio_underruns, 2);
    }

    #[test]
    fn frame_history_is_read_and_older_snapshots_still_load() {
        let status = RuntimeStatus {
            frame_history_ms: vec![16.7, 33.4, 16.7],
            audio_sink: "sdl".into(),
            audio_sample_rate: 48000,
            audio_underruns: 2,
            audio_dropped_frames: 1,
            audio_queue_ms: 39.5,
            audio_queue_low_ms: 32.0,
            audio_queue_peak_ms: 44.0,
            audio_slow_dsp_frames: 3,
            audio_longest_dsp_ms: 29.2,
            ..RuntimeStatus::default()
        };
        let text = serde_json::to_string(&status).unwrap();
        let read: RuntimeStatus = serde_json::from_str(&text).unwrap();
        assert_eq!(read.frame_history_ms, vec![16.7, 33.4, 16.7]);
        assert_eq!(read.audio_sink, "sdl");
        assert_eq!(read.audio_sample_rate, 48000);
        assert_eq!(read.audio_underruns, 2);
        assert_eq!(read.audio_queue_ms, 39.5);
        assert_eq!(read.audio_slow_dsp_frames, 3);
        assert_eq!(read.audio_longest_dsp_ms, 29.2);

        // Snapshots from before the frame history and audio fields existed still load with zeros.
        let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
        let obj = old.as_object_mut().unwrap();
        for key in [
            "frame_history_ms",
            "audio_sink",
            "audio_sample_rate",
            "audio_underruns",
            "audio_dropped_frames",
            "audio_queue_ms",
            "audio_queue_low_ms",
            "audio_queue_peak_ms",
            "audio_slow_dsp_frames",
            "audio_longest_dsp_ms",
            "game_gpu_ms",
            "present_gpu_ms",
            "pacing_wait_ms",
            "vram_used_mb",
            "vram_budget_mb",
            "frame_gen_ratio",
            "displayed_fps",
        ] {
            obj.remove(key);
        }
        let read: RuntimeStatus = serde_json::from_value(old).unwrap();
        assert!(read.frame_history_ms.is_empty());
        assert!(read.audio_sink.is_empty());
        assert_eq!(read.audio_underruns, 0);
        assert_eq!(read.audio_queue_ms, 0.0);
        assert_eq!(read.audio_slow_dsp_frames, 0);
        assert_eq!(read.audio_longest_dsp_ms, 0.0);
        assert_eq!(read.game_gpu_ms, 0.0);
        assert_eq!(read.present_gpu_ms, 0.0);
        assert_eq!(read.pacing_wait_ms, 0.0);
        assert_eq!(read.vram_used_mb, 0.0);
        assert_eq!(read.vram_budget_mb, 0.0);
        assert_eq!(read.frame_gen_ratio, 0.0);
        assert_eq!(read.displayed_fps, 0.0);
    }

    fn live(avg_fps: f64, cpu_ms: f64, gpu_ms: f64) -> RuntimeStatus {
        RuntimeStatus {
            updated_unix_ms: 1,
            frames: 600,
            enabled: true,
            mode: "Automatic".into(),
            scene: "Exploration".into(),
            bottleneck: "No dominant bottleneck".into(),
            avg_fps,
            p50_ms: 1000.0 / 60.0,
            p95_ms: 17.0,
            p99_ms: 20.0,
            cpu_ms,
            gpu_ms,
            target_fps: 60,
            vram_percent: 40,
            ..RuntimeStatus::default()
        }
    }

    #[test]
    fn frame_generation_is_reported_separately_from_rendering() {
        let mut s = live(60.0, 8.0, 8.0);
        s.frame_gen_ratio = 2.0;
        s.displayed_fps = 120.0;
        assert_eq!(s.generated_fps(), 60.0);
        s.frame_gen_ratio = 0.0;
        s.displayed_fps = 60.0;
        assert_eq!(s.generated_fps(), 0.0);
    }

    #[test]
    fn recommendations_need_a_live_snapshot_and_state_their_evidence() {
        let p = Performance::default();
        assert!(recommendations(&RuntimeStatus::default(), &p).is_empty());
        let mut young = live(60.0, 8.0, 8.0);
        young.frames = 5;
        assert!(recommendations(&young, &p).is_empty());
        // A healthy snapshot on default settings has nothing to recommend.
        assert!(recommendations(&live(60.0, 8.0, 8.0), &p).is_empty());

        // GPU bound: adaptive texture detail, measured evidence, and Apply turns on both switches.
        let mut gpu = live(45.0, 16.0, 22.0);
        gpu.bottleneck = "GPU-bound".into();
        let recs = recommendations(&gpu, &p);
        let rec = recs
            .iter()
            .find(|r| r.id == "gpu_adaptive_mip")
            .expect("GPU recommendation");
        assert_eq!(rec.confidence, Confidence::Measured);
        assert!(rec.evidence.contains("22.00 ms"), "{}", rec.evidence);
        assert!(rec.evidence.contains("GPU-bound"), "{}", rec.evidence);
        assert!(rec.change.contains("Adaptive texture detail"));
        let mut after = p.clone();
        (rec.apply)(&mut after);
        assert!(after.adaptive_mip && after.controller);
        // With adaptive detail already on the same evidence does not repeat the suggestion.
        assert!(!recommendations(&gpu, &after)
            .iter()
            .any(|r| r.id == "gpu_adaptive_mip"));
        // Manual mode would block the controller, so the change names that and Apply leaves Manual mode.
        let mut manual = p.clone();
        manual.mode = "Manual".into();
        let rec = recommendations(&gpu, &manual)
            .into_iter()
            .find(|r| r.id == "gpu_adaptive_mip")
            .expect("GPU recommendation in Manual mode");
        assert!(
            rec.change.contains("Manual mode to Automatic"),
            "{}",
            rec.change
        );
        assert!(rec.change.contains("+0.75"), "{}", rec.change);
        let mut after_manual = manual.clone();
        (rec.apply)(&mut after_manual);
        assert_eq!(after_manual.mode, "Automatic");
        assert!(after_manual.adaptive_mip && after_manual.controller);
        // A zero ceiling means adaptive detail cannot move the offset, so it is not suggested.
        let mut zero_ceiling = p.clone();
        zero_ceiling.max_mip_bias = 0.0;
        assert!(!recommendations(&gpu, &zero_ceiling)
            .iter()
            .any(|r| r.id == "gpu_adaptive_mip"));

        // VRAM pressure: the residency threshold drops by ten points and never below 50.
        let mut vram = live(60.0, 8.0, 8.0);
        vram.bottleneck = "VRAM pressure".into();
        vram.vram_percent = 95;
        vram.vram_used_mb = 7000.0;
        vram.vram_budget_mb = 8192.0;
        let recs = recommendations(&vram, &p);
        let rec = recs
            .iter()
            .find(|r| r.id == "vram_residency")
            .expect("VRAM recommendation");
        assert!(rec.evidence.contains("6.84 of 8.00 GB"), "{}", rec.evidence);
        let mut after = p.clone();
        (rec.apply)(&mut after);
        assert_eq!(after.residency_percent, 70);
        (rec.apply)(&mut after);
        (rec.apply)(&mut after);
        (rec.apply)(&mut after);
        assert_eq!(after.residency_percent, 50, "the threshold stops at 50%");
        assert!(recommendations(&vram, &Performance::default())
            .iter()
            .any(|r| r.id == "gpu_adaptive_mip"));

        // CPU bound: lean draws and background texture preparation.
        let mut cpu = live(40.0, 24.0, 6.0);
        cpu.bottleneck = "CPU-bound".into();
        let mut off = p.clone();
        off.lean_draws = false;
        off.tex_prep = false;
        let recs = recommendations(&cpu, &off);
        let lean = recs
            .iter()
            .find(|r| r.id == "cpu_lean_draws")
            .expect("lean draws recommendation");
        assert!(lean.evidence.contains("24.00 ms"), "{}", lean.evidence);
        let prep = recs
            .iter()
            .find(|r| r.id == "cpu_tex_prep")
            .expect("texture prep recommendation");
        let mut after = off.clone();
        (lean.apply)(&mut after);
        (prep.apply)(&mut after);
        assert!(after.lean_draws && after.tex_prep);

        // Streaming with background preparation already on: raise the upload budget, capped at 12 ms.
        let mut stream = live(50.0, 12.0, 8.0);
        stream.bottleneck = "Streaming".into();
        stream.upload_ms = 6.5;
        let recs = recommendations(&stream, &p);
        let rec = recs
            .iter()
            .find(|r| r.id == "streaming_upload_budget")
            .expect("upload budget recommendation");
        assert!(rec.evidence.contains("6.50 ms"), "{}", rec.evidence);
        let mut after = p.clone();
        after.pool_upload_ms = 11;
        (rec.apply)(&mut after);
        assert_eq!(after.pool_upload_ms, 12);
        let mut no_prep = p.clone();
        no_prep.tex_prep = false;
        assert!(recommendations(&stream, &no_prep)
            .iter()
            .any(|r| r.id == "streaming_tex_prep"));

        // Shader backlog: prewarm first, then parallel shader preparation once prewarm is already on.
        let mut shader = live(55.0, 10.0, 10.0);
        shader.bottleneck = "Shader compilation".into();
        shader.shader_backlog = 24;
        let mut no_prewarm = p.clone();
        no_prewarm.prewarm = false;
        let recs = recommendations(&shader, &no_prewarm);
        let rec = recs
            .iter()
            .find(|r| r.id == "shader_prewarm")
            .expect("prewarm recommendation");
        assert!(rec.evidence.contains("24 shader job"), "{}", rec.evidence);
        let mut after = no_prewarm.clone();
        (rec.apply)(&mut after);
        assert!(after.prewarm);
        let mut no_gpl = p.clone();
        no_gpl.gpl = false;
        assert!(recommendations(&shader, &no_gpl)
            .iter()
            .any(|r| r.id == "shader_gpl"));

        // Frame-time spikes: stability optimizer when it is off.
        let mut spiky = live(55.0, 10.0, 10.0);
        spiky.p50_ms = 16.0;
        spiky.p99_ms = 40.0;
        spiky.spikes = 12;
        let mut no_stab = p.clone();
        no_stab.stability = false;
        let recs = recommendations(&spiky, &no_stab);
        let rec = recs
            .iter()
            .find(|r| r.id == "frame_stability")
            .expect("stability recommendation");
        assert_eq!(rec.confidence, Confidence::Likely);
        assert!(rec.evidence.contains("2.5x"), "{}", rec.evidence);
        let mut after = no_stab.clone();
        (rec.apply)(&mut after);
        assert!(after.stability);
    }

    #[test]
    fn audio_report_line_carries_slow_dsp_and_keeps_it_without_a_sink() {
        let status = RuntimeStatus {
            audio_sink: "sdl".into(),
            audio_sample_rate: 48_000,
            audio_underruns: 1,
            audio_queue_ms: 39.5,
            audio_queue_low_ms: 32.0,
            audio_queue_peak_ms: 44.0,
            audio_slow_dsp_frames: 3,
            audio_longest_dsp_ms: 29.2,
            ..RuntimeStatus::default()
        };
        let line = status.audio_report_line("last");
        assert!(line.contains("slow DSP frames 3"), "{line}");
        assert!(line.contains("longest DSP 29.2 ms"), "{line}");
        assert!(status.audio_has_issues());
        assert!(status.audio_dsp_is_slow());

        let dsp_only = RuntimeStatus {
            audio_slow_dsp_frames: 1,
            audio_longest_dsp_ms: 17.5,
            ..RuntimeStatus::default()
        };
        assert_eq!(
            dsp_only.audio_report_line("Last"),
            "Last audio: slow DSP frames 1 · longest DSP 17.5 ms\n"
        );
        assert!(dsp_only.audio_has_issues());

        let clean = RuntimeStatus::default();
        assert!(clean.audio_report_line("live").is_empty());
        assert!(!clean.audio_has_issues());
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let mut p = Performance::default();
        p.target_fps = 5;
        p.max_mip_bias = 9.0;
        p.tex_prep_mb = 1;
        p.residency_percent = 1;
        p.mode = "nonsense".into();
        p.normalize();
        assert_eq!(p.target_fps, 24);
        assert_eq!(p.max_mip_bias, 2.0);
        assert_eq!(p.tex_prep_mb, 128);
        assert_eq!(p.residency_percent, 50);
        assert_eq!(p.mode, "Automatic");
    }
}
