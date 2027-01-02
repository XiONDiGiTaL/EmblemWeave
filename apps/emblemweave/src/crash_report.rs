//! Automatic reports for a game process that ended unexpectedly.
//!
//! The launcher starts `weavecore.exe` itself, so it can see how that process ended.
//! A normal exit and a stop the player asked for are not crashes; an unhandled
//! Windows exception, a crash file the engine wrote, or a process that vanished
//! with an error in its log is. When the evidence says the run failed, this
//! module writes one plain-text report the player can attach to an issue, and
//! tells the interface where it is.
//!
//! Native minidumps are left to Windows Error Reporting. A process that has
//! already ended cannot be dumped from outside without a postmortem debugger,
//! so the launcher offers an optional per-user WER LocalDumps setting for
//! `weavecore.exe`; the textual report is always written, with or without a dump.
//! The report is never uploaded and is never deleted automatically.

use crate::config::Config;
use crate::gpu::Profile;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// Folder under the launcher's data directory that holds the reports.
pub const DIR_NAME: &str = "crash-reports";
/// How long the watcher waits for the game process a wrapper started after the
/// wrapper itself exits. The wrapper's exit code belongs to the wrapper; only a
/// run that never adopts a game is classified by it.
pub const ADOPT_GRACE: Duration = Duration::from_secs(2);
/// Every automatic report starts with this, so discovery cannot mistake a log
/// the player saved by hand for one the launcher wrote.
pub const FILE_PREFIX: &str = "EmblemWeave_Crash_";

pub fn reports_dir() -> Option<PathBuf> {
    Config::dir().map(|d| d.join(DIR_NAME))
}

/// `2026-11-30 14:05:09`, in the player's own timezone.
pub fn fmt_time(t: SystemTime) -> String {
    let ts = jiff::Timestamp::try_from(t).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    ts.to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn fmt_duration(d: Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else {
        format!(
            "{} h {:02} min {:02} s",
            secs / 3600,
            secs % 3600 / 60,
            secs % 60
        )
    }
}

fn hex_code(code: i32) -> String {
    format!("0x{:08X}", code as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Normal,
    UserStopped,
    LauncherClosed,
    Unexpected,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Normal => "normal exit",
            Outcome::UserStopped => "stopped at the player's request",
            Outcome::LauncherClosed => "the launcher was closing",
            Outcome::Unexpected => "unexpected termination",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::High => "high",
            Confidence::Medium => "medium",
            Confidence::Low => "low",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Startup,
    ShaderCompilation,
    GraphicsInitialization,
    Gameplay,
    Unknown,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Startup => "startup, before the graphics device was created",
            Phase::ShaderCompilation => "shader compilation or pipeline creation",
            Phase::GraphicsInitialization => "graphics initialization",
            Phase::Gameplay => "gameplay, after the first presented frame",
            Phase::Unknown => "not determinable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub outcome: Outcome,
    pub confidence: Confidence,
    pub phase: Phase,
    pub reason: String,
}

impl Verdict {
    pub fn is_crash(&self) -> bool {
        self.outcome == Outcome::Unexpected
    }

    /// Whether the notification may say "crashed" rather than the narrower
    /// "stopped unexpectedly": only evidence, not a bare nonzero exit.
    pub fn sounds_like_crash(&self) -> bool {
        self.is_crash() && !matches!(self.confidence, Confidence::Low)
    }
}

/// What the launcher observed about one run. Kept separate from the process so
/// the rules can be tested without starting a game.
#[derive(Debug, Clone, Default)]
pub struct Evidence {
    pub exit_code: Option<i32>,
    /// Unix signal that ended the process, when it did not exit normally.
    pub exit_signal: Option<i32>,
    /// The child exited but a `weavecore.exe` process it started kept running, so the
    /// launcher followed that process instead of treating the wrapper's exit as
    /// the game's.
    pub adopted: bool,
    pub user_stopped: bool,
    pub launcher_closing: bool,
    /// `weavecore_crash.txt` or `weavecore_fatal.txt` was written after this launch.
    pub crash_artifact: bool,
    /// Windows recorded an Application Error / WER event for the executable
    /// after this launch.
    pub windows_event: bool,
    /// The new part of weavecore.log has an error-looking line.
    pub error_line: bool,
    pub first_frame_seen: bool,
    pub ran_for: Duration,
    /// The last part of the game log, used only to name the stage.
    pub recent_log: String,
}

fn unexpected(confidence: Confidence, phase: Phase, reason: String) -> Verdict {
    Verdict {
        outcome: Outcome::Unexpected,
        confidence,
        phase,
        reason,
    }
}

/// The Windows exception code behind an unhandled termination. A process that
/// dies from an unhandled structured exception exits with that exception's code,
/// so this is the code the launcher reads from the process, not a separate dump.
pub fn exception(code: u32) -> Option<(&'static str, &'static str)> {
    match code {
        0xC000_0005 => Some((
            "ACCESS_VIOLATION",
            "the process read or wrote memory it does not own",
        )),
        0xC000_001D => Some((
            "ILLEGAL_INSTRUCTION",
            "it executed an instruction this processor does not support",
        )),
        0xC000_0017 => Some((
            "NO_MEMORY",
            "Windows could not commit the memory it asked for",
        )),
        0xC000_0094 => Some(("INTEGER_DIVIDE_BY_ZERO", "it divided an integer by zero")),
        0xC000_00FD => Some((
            "STACK_OVERFLOW",
            "its stack ran out, often from unbounded recursion",
        )),
        0xC000_0135 => Some((
            "DLL_NOT_FOUND",
            "a DLL it needs was not beside it or on PATH",
        )),
        0xC000_0139 => Some((
            "ENTRYPOINT_NOT_FOUND",
            "a DLL was found but does not export what it imports",
        )),
        0xC000_0142 => Some(("DLL_INIT_FAILED", "a DLL it loads could not initialize")),
        0xC000_0374 => Some((
            "HEAP_CORRUPTION",
            "its process heap was damaged earlier, elsewhere",
        )),
        0xC000_0409 => Some((
            "STACK_BUFFER_OVERRUN",
            "Windows terminated it for a fail-fast condition",
        )),
        0xC000_0602 => Some(("FAIL_FAST_EXCEPTION", "the program called a fail-fast path")),
        0xC000_007B => Some((
            "INVALID_IMAGE_FORMAT",
            "a 32/64-bit mismatch or a damaged DLL",
        )),
        0xE06D_7363 => Some((
            "C++ EXCEPTION",
            "an unhandled C++ exception reached the top of the process",
        )),
        0x8000_0003 => Some((
            "BREAKPOINT",
            "a breakpoint was hit with no debugger attached",
        )),
        0x8000_0004 => Some((
            "SINGLE_STEP",
            "a single-step trap reached the top of the process",
        )),
        _ => None,
    }
}

/// The last startup milestone the engine logged, in line order. Each marker is
/// a line the engine writes itself: an adapter selection, device creation,
/// shader cache load, first presented frame, and the first frame with enough
/// draws for the game scene. `None` means none of them appeared in the text.
pub fn last_completed_stage(text: &str) -> Option<&'static str> {
    let mut stage = None;
    for line in text.lines() {
        let found = if line.contains("startup ready: first frame")
            || line.contains("first frame with 16+ draws")
        {
            Some("gameplay scene ready (first frame with 16+ draws)")
        } else if line.contains("first frame presented:") {
            Some("first frame presented")
        } else if line.contains("shader cache ") && line.contains(" records") {
            Some("shader cache loaded")
        } else if line.contains("features: geometry") {
            Some("graphics device created")
        } else if line.contains("using GPU ") {
            Some("graphics adapter selected")
        } else {
            None
        };
        if found.is_some() {
            stage = found;
        }
    }
    stage
}

/// The faulting application and module fields of a Windows Application Error
/// event (Event ID 1000), as `wevtutil qe ... /f:text` prints them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventFault {
    pub application: Option<String>,
    pub module: Option<String>,
    pub module_path: Option<String>,
    pub exception_code: Option<u32>,
}

impl EventFault {
    /// One line for the incident block. Empty when the event named nothing.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(code) = self.exception_code {
            match exception(code) {
                Some((name, note)) => {
                    parts.push(format!("exception {code:#010X} ({name}): {note}"))
                }
                None => parts.push(format!("exception {code:#010X}")),
            }
        }
        if let Some(module) = &self.module {
            let path = self
                .module_path
                .as_deref()
                .map(|p| format!(" ({p})"))
                .unwrap_or_default();
            parts.push(format!("faulting module {module}{path}"));
        } else if let Some(path) = &self.module_path {
            parts.push(format!("faulting module {path}"));
        }
        if let Some(app) = &self.application {
            parts.push(format!("faulting application {app}"));
        }
        parts.join("; ")
    }
}

/// Read the faulting-module and exception fields from an Application Error
/// event. Lines are matched by their English field labels, which is what
/// `wevtutil /f:text` prints on a matching Windows display language; anything
/// else yields `None` rather than a guessed module.
pub fn parse_event_fault(text: &str) -> Option<EventFault> {
    let mut fault = EventFault::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let first = value.split(',').next().unwrap_or(value).trim();
        if first.is_empty() {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "faulting application name" => fault.application = Some(first.to_string()),
            "faulting module name" => fault.module = Some(first.to_string()),
            "faulting module path" => fault.module_path = Some(value.to_string()),
            "faulting application path" => {
                if fault.application.is_none() {
                    fault.application = Some(value.to_string());
                }
            }
            "exception code" => {
                let hex = first.trim_start_matches("0x").trim_start_matches("0X");
                if let Ok(code) = u32::from_str_radix(hex, 16) {
                    fault.exception_code = Some(code);
                }
            }
            _ => {}
        }
    }
    (fault.exception_code.is_some() || fault.module.is_some() || fault.application.is_some())
        .then_some(fault)
}

fn phase_from(e: &Evidence) -> Phase {
    if e.first_frame_seen {
        return Phase::Gameplay;
    }
    let log = e.recent_log.to_ascii_lowercase();
    let shader = (log.contains("shader") || log.contains("pipeline") || log.contains("spirv"))
        && (log.contains("failed")
            || log.contains("error")
            || log.contains("compil")
            || log.contains("reject"));
    if log.contains("gpu device lost") {
        return Phase::GraphicsInitialization;
    }
    if shader {
        return Phase::ShaderCompilation;
    }
    if log.contains("using gpu")
        || log.contains("  gpu:")
        || log.contains("vulkan")
        || log.contains("swapchain")
        || log.contains("swap chain")
    {
        return Phase::GraphicsInitialization;
    }
    if e.ran_for < Duration::from_secs(20) {
        Phase::Startup
    } else {
        Phase::Unknown
    }
}

/// Decide what an ended run was. The order matters: a stop the player asked for
/// outranks a nonzero exit code, and a Windows exception code is the strongest
/// positive evidence there is.
pub fn classify(e: &Evidence) -> Verdict {
    let phase = phase_from(e);
    if e.launcher_closing {
        return Verdict {
            outcome: Outcome::LauncherClosed,
            confidence: Confidence::High,
            phase,
            reason: "the launcher was closing, so the game process ending is expected".into(),
        };
    }
    if e.user_stopped {
        return Verdict {
            outcome: Outcome::UserStopped,
            confidence: Confidence::High,
            phase,
            reason: "the game was stopped from EmblemWeave's in-game menu".into(),
        };
    }
    if let Some(sig) = e.exit_signal {
        let name = signal_name(sig);
        let crash_signal = matches!(sig, 4 | 5 | 6 | 7 | 8 | 11 | 31);
        let confidence = if e.crash_artifact || crash_signal {
            Confidence::High
        } else if e.error_line || e.adopted {
            Confidence::Medium
        } else {
            Confidence::Low
        };
        let note = if crash_signal {
            "the operating system ended the process after a fault"
        } else {
            "the operating system ended the process with this signal"
        };
        return unexpected(
            confidence,
            phase,
            format!(
                "terminated by signal {sig} ({name}): {note}; the logs and engine reports below show where it stopped"
            ),
        );
    }
    if let Some(code) = e.exit_code {
        let raw = code as u32;
        if let Some((name, note)) = exception(raw) {
            return unexpected(
                Confidence::High,
                phase,
                format!(
                    "ended with the Windows exception code {} ({name}): {note}",
                    hex_code(code)
                ),
            );
        }
        let log = e.recent_log.to_ascii_lowercase();
        if raw == 5 && log.contains("gpu device lost") {
            return unexpected(
                Confidence::High,
                phase,
                "the engine stopped itself after losing the graphics device (exit code 5, GPU DEVICE LOST)".into(),
            );
        }
        if raw == 4 && log.contains("cpu") {
            return unexpected(
                Confidence::High,
                Phase::Startup,
                "the engine refused to run because this processor lacks a feature it needs (exit code 4)".into(),
            );
        }
        if raw == 2 {
            return unexpected(
                Confidence::High,
                phase,
                "the game aborted itself through svcBreak (exit code 2): the engine logs the guest abort reason to weavecore.log before it ends".into(),
            );
        }
        if raw == 0 {
            if e.crash_artifact {
                return unexpected(
                    Confidence::High,
                    phase,
                    "exited with code 0, but the engine wrote a crash or fatal report during this run".into(),
                );
            }
            if e.windows_event {
                return unexpected(
                    Confidence::Medium,
                    phase,
                    "exited with code 0, but Windows recorded an application error for this run"
                        .into(),
                );
            }
            return Verdict {
                outcome: Outcome::Normal,
                confidence: Confidence::High,
                phase,
                reason: "the game exited normally with code 0".into(),
            };
        }
        if raw == 0xC000_013A {
            return Verdict {
                outcome: Outcome::UserStopped,
                confidence: Confidence::Medium,
                phase,
                reason: "the process received a console control event (Ctrl+C or Ctrl+Break)"
                    .into(),
            };
        }
        if raw == 0x4001_0004 {
            return Verdict {
                outcome: Outcome::UserStopped,
                confidence: Confidence::Medium,
                phase,
                reason: "a debugger ended the process".into(),
            };
        }
        let confidence = if e.crash_artifact || e.windows_event {
            Confidence::High
        } else if e.error_line || e.adopted {
            Confidence::Medium
        } else {
            Confidence::Low
        };
        return unexpected(
            confidence,
            phase,
            format!(
                "exited with code {} ({}). Windows recorded no exception code, so this can be an early shutdown or a crash; the logs below say where it stopped.",
                raw,
                hex_code(code)
            ),
        );
    }
    // No exit code: the launcher followed a `weavecore.exe` that outlived the process
    // it started, and that process disappeared without a code it could read.
    if e.crash_artifact || e.windows_event {
        return unexpected(
            Confidence::High,
            phase,
            "the game process ended and Windows or the engine left crash evidence, but its exit code was not readable".into(),
        );
    }
    if e.error_line {
        return unexpected(
            Confidence::Medium,
            phase,
            "the game process ended without a readable exit code; its log has an error in the final lines".into(),
        );
    }
    Verdict {
        outcome: Outcome::Normal,
        confidence: Confidence::Low,
        phase,
        reason: "the game process ended without a readable exit code or crash evidence".into(),
    }
}

/// One log file copied into the report, with where it came from and when.
#[derive(Debug, Clone, Default)]
pub struct Section {
    pub title: String,
    pub source: Option<String>,
    pub meta: Option<String>,
    pub note: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub app_version: String,
    pub app_rev: String,
    pub generated: String,
    pub verdict: Option<Verdict>,
    pub launched: Option<String>,
    pub ended: Option<String>,
    pub ran_for: Option<String>,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub first_frame: Option<bool>,
    pub last_stage: Option<String>,
    pub event_fault: Option<String>,
    pub crash_artifact: Option<bool>,
    pub adopted: Option<bool>,
    pub game_exe: Option<String>,
    pub game_exe_size: Option<u64>,
    pub game_exe_modified: Option<String>,
    pub game_exe_version: Option<String>,
    pub data_dir: Option<String>,
    pub run_dir: Option<String>,
    pub engine_root: Option<String>,
    pub graphics: Vec<String>,
    pub ini: Option<String>,
    pub gpu: Option<String>,
    pub windows: Option<String>,
    pub cpu: Option<String>,
    pub reshade: Option<String>,
    pub caches: Vec<String>,
    pub logs: Vec<Section>,
    pub event_log: Option<String>,
    pub dump: Option<String>,
    pub dump_note: Option<String>,
    pub activity: Vec<String>,
}

impl Report {
    pub fn new() -> Report {
        Report {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            app_rev: env!("EW_GIT_REV").to_string(),
            generated: fmt_time(SystemTime::now()),
            ..Report::default()
        }
    }

    pub fn render(&self) -> String {
        let mut o = String::new();
        o.push_str("EmblemWeave crash report\n");
        o.push_str("========================\n\n");
        field(&mut o, "generated", Some(&self.generated));
        field(
            &mut o,
            "launcher",
            Some(&format!(
                "EmblemWeave {} ({}) · {} · {} build",
                self.app_version,
                self.app_rev,
                crate::platform::name(),
                if cfg!(debug_assertions) {
                    "debug"
                } else {
                    "release"
                }
            )),
        );
        field(
            &mut o,
            "architecture",
            Some(&format!("{}", std::env::consts::ARCH)),
        );

        o.push_str("\n== incident ==\n");
        match &self.verdict {
            Some(v) => {
                field(&mut o, "outcome", Some(v.outcome.label()));
                field(
                    &mut o,
                    "classification",
                    Some(if v.is_crash() { "CRASH" } else { "not a crash" }),
                );
                field(&mut o, "confidence", Some(v.confidence.label()));
                field(&mut o, "stage", Some(v.phase.label()));
                field(&mut o, "reason", Some(&v.reason));
            }
            None => {
                field(&mut o, "outcome", None);
                field(&mut o, "classification", None);
                field(&mut o, "confidence", None);
                field(&mut o, "stage", None);
                field(&mut o, "reason", None);
            }
        }
        field(&mut o, "launch time", self.launched.as_deref());
        field(&mut o, "end time", self.ended.as_deref());
        field(&mut o, "run time", self.ran_for.as_deref());
        field(
            &mut o,
            "exit code",
            self.exit_code
                .map(|c| format!("{c} ({})", hex_code(c)))
                .as_deref(),
        );
        if let Some(sig) = self.exit_signal {
            let text = format!("{sig} ({})", signal_name(sig));
            field(&mut o, "termination signal", Some(&text));
        }
        field(
            &mut o,
            "first frame presented",
            self.first_frame
                .map(|b| if b { "yes" } else { "no" })
                .as_deref(),
        );
        field(
            &mut o,
            "last completed startup stage",
            self.last_stage.as_deref(),
        );
        if cfg!(windows) || self.event_fault.is_some() {
            field(&mut o, "Windows event fault", self.event_fault.as_deref());
        }
        field(
            &mut o,
            "crash file written by this run",
            self.crash_artifact
                .map(|b| if b { "yes" } else { "no" })
                .as_deref(),
        );
        field(
            &mut o,
            "launcher followed a re-launched game process",
            self.adopted
                .map(|b| if b { "yes" } else { "no" })
                .as_deref(),
        );

        o.push_str("\n== application and build ==\n");
        field(&mut o, "game executable", self.game_exe.as_deref());
        field(
            &mut o,
            "game executable size",
            self.game_exe_size.map(|n| format!("{n} bytes")).as_deref(),
        );
        field(
            &mut o,
            "game executable last write",
            self.game_exe_modified.as_deref(),
        );
        field(
            &mut o,
            "game executable version",
            self.game_exe_version.as_deref(),
        );
        field(&mut o, "launcher data folder", self.data_dir.as_deref());
        field(&mut o, "run folder", self.run_dir.as_deref());
        field(&mut o, "engine checkout", self.engine_root.as_deref());

        o.push_str("\n== graphics and hardware ==\n");
        if self.graphics.is_empty() {
            o.push_str("graphics settings: (not available)\n");
        } else {
            for line in &self.graphics {
                o.push_str(line);
                if !line.ends_with('\n') {
                    o.push('\n');
                }
            }
        }
        field(
            &mut o,
            "GPU and driver evidence from the game log",
            self.gpu.as_deref(),
        );
        if cfg!(windows) || self.windows.is_some() {
            field(&mut o, "Windows version", self.windows.as_deref());
        }
        field(&mut o, "processor", self.cpu.as_deref());
        field(&mut o, "ReShade", self.reshade.as_deref());
        o.push_str("\nshader and pipeline caches:\n");
        if self.caches.is_empty() {
            o.push_str("  (not available: no pipeline cache or shader preload pack was found)\n");
        } else {
            for c in &self.caches {
                o.push_str(&format!("  {c}\n"));
            }
        }
        if let Some(ini) = &self.ini {
            o.push_str(
                "\n== settings on disk (the game may have changed these in its F1 menu) ==\n",
            );
            o.push_str(ini);
            if !ini.ends_with('\n') {
                o.push('\n');
            }
        }

        o.push_str("\n== diagnostic evidence ==\n");
        if self.logs.is_empty() {
            o.push_str("(no log sections were collected)\n");
        }
        for section in &self.logs {
            o.push_str(&format!("\n== {} ==\n", section.title));
            field(&mut o, "file", section.source.as_deref());
            field(&mut o, "timestamp and size", section.meta.as_deref());
            if let Some(note) = section
                .note
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                field(&mut o, "note", Some(note));
            }
            match section
                .text
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                Some(text) => {
                    o.push_str(text);
                    if !text.ends_with('\n') {
                        o.push('\n');
                    }
                }
                None => o.push_str("(not available or not written by this run)\n"),
            }
        }

        if cfg!(windows) {
            o.push_str("\n== Windows event log ==\n");
            match self.event_log.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                Some(text) => {
                    o.push_str(text);
                    if !text.ends_with('\n') {
                        o.push('\n');
                    }
                }
                None => o.push_str("(not available: Windows recorded no application error event for this run, or the event log could not be read)\n"),
            }

            o.push_str("\n== native minidump ==\n");
            match self.dump.as_deref() {
                Some(path) => {
                    o.push_str(&format!("found: {path}\n"));
                    o.push_str("The dump was written by Windows Error Reporting for this executable and is not uploaded. It can be attached beside this report if the issue tracker accepts its size.\n");
                }
                None => {
                    o.push_str("(not available)\n");
                    if let Some(note) = &self.dump_note {
                        o.push_str(note);
                        if !note.ends_with('\n') {
                            o.push('\n');
                        }
                    }
                }
            }
        } else {
            o.push_str("\n== crash evidence ==\n");
            if let Some(path) = self.dump.as_deref() {
                o.push_str(&format!("dump: {path}\n"));
            }
            if let Some(note) = self
                .dump_note
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                o.push_str(note);
                if !note.ends_with('\n') {
                    o.push('\n');
                }
            } else if self.dump.is_none() {
                o.push_str("(no native dump was captured; the report and game logs above are the evidence)\n");
            }
        }

        o.push_str("\n== launcher activity before the launch and during it ==\n");
        if self.activity.is_empty() {
            o.push_str("(none recorded)\n");
        } else {
            for line in &self.activity {
                o.push_str(line);
                o.push('\n');
            }
        }

        o.push_str("\n== about this report ==\n");
        o.push_str(
            "This file was written by the launcher on this PC and has not been uploaded. It can contain local \
             folder paths, your user name in those paths, the GPU model and driver version, and the last \
             lines of the game's own logs. Passwords, tokens, private keys and environment variables are not \
             collected; obvious secret assignments are replaced with <redacted>. Review the file before attaching \
             it to an issue. Reports are kept until you delete them and are never deleted automatically.\n",
        );
        redact(&o)
    }
}

fn field(out: &mut String, label: &str, value: Option<&str>) {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => {
            out.push_str(&format!("{label}: {v}\n"));
        }
        None => out.push_str(&format!("{label}: (not available)\n")),
    }
}

fn bool_yes(flag: bool) -> &'static str {
    if flag {
        "yes"
    } else {
        "no"
    }
}

fn file_meta(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let when = meta
        .modified()
        .ok()
        .map(fmt_time)
        .unwrap_or_else(|| "unknown time".into());
    Some(format!("{when}, {} bytes", meta.len()))
}

fn file_is_new(path: &Path, since: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t + Duration::from_secs(2) >= since)
}

fn read_head(path: &Path, max: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Up to `max` bytes from the position `from`. A file shorter than `from` was
/// started over, so it is read from the beginning.
fn read_from(path: &Path, from: u64, max: u64) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let len = meta.len();
    let start = if len < from { 0 } else { from.min(len) };
    if start >= len {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.take((len - start).min(max))
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Where this run's bytes start in `weavecore.log`, or `None` when the file holds
/// nothing from this run.
///
/// The engine opens `weavecore.log` with truncation on every start, so a log with a
/// timestamp after the launch was written by this run from byte 0, even when it
/// has exactly the same length as the earlier log (a start-up failure that stops
/// at the same point: issue #160). A changed length also counts as new, which
/// keeps working when the filesystem timestamp is too coarse to tell the runs
/// apart.
pub fn this_run_log_from(path: &Path, launched: SystemTime, log_from: u64) -> Option<u64> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let len = meta.len();
    if len == 0 {
        return None;
    }
    if meta.modified().ok().is_some_and(|t| t > launched) {
        return Some(0);
    }
    if len < log_from {
        return Some(0);
    }
    (len > log_from).then_some(log_from)
}

/// The last `max_lines` lines written at or after `from`. A log that got shorter
/// was started over, so it is read whole. At most 1 MiB is read, so a runaway log
/// cannot make a report take minutes.
pub fn tail_since(path: &Path, from: u64, max_lines: usize) -> Option<String> {
    const CAP: u64 = 1024 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let len = meta.len();
    let start = if len < from { 0 } else { from.min(len) };
    let read_from = start.max(len.saturating_sub(CAP));
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(read_from)).ok()?;
    let mut buf = Vec::new();
    file.take(len - read_from).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    let first = lines.len().saturating_sub(max_lines);
    Some(lines[first..].join("\n"))
}

fn read_text_capped(path: &Path, max_bytes: u64) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > max_bytes {
        return tail_since(path, 0, 2000);
    }
    std::fs::read_to_string(path).ok()
}

fn log_section(title: &str, path: &Path, from: u64, max_lines: usize) -> Section {
    Section {
        title: title.to_string(),
        source: Some(path.display().to_string()),
        meta: file_meta(path),
        note: None,
        text: tail_since(path, from, max_lines).filter(|t| !t.trim().is_empty()),
    }
}

fn newest_file(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut best: Option<(PathBuf, SystemTime)> = None;
    for path in paths {
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if best
            .as_ref()
            .map_or(true, |(_, previous)| modified > *previous)
        {
            best = Some((path.clone(), modified));
        }
    }
    best.map(|(path, _)| path)
}

/// The engine writes these beside `weavecore.exe`; older layouts and hand-made folders
/// have put them in the run folder, so both are checked. If both exist, the newest
/// file is the one this run most likely wrote.
fn game_artifact(run: &Path, exe: &Path, name: &str) -> Option<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = exe.parent() {
        paths.push(dir.join(name));
    }
    paths.push(run.join(name));
    newest_file(&paths)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RomFsState {
    Readable,
    Missing,
    Inaccessible,
    Invalid,
    Incomplete,
}

impl RomFsState {
    fn label(self) -> &'static str {
        match self {
            RomFsState::Readable => "readable",
            RomFsState::Missing => "missing",
            RomFsState::Inaccessible => "inaccessible",
            RomFsState::Invalid => "invalid",
            RomFsState::Incomplete => "incomplete",
        }
    }
}

/// A diagnostic snapshot of the configured RomFS path. It is deliberately
/// separate from the crash verdict: a runtime crash after a successful boot is
/// not a RomFS failure, and a stale `weavecore_fatal.txt` from an earlier run must
/// not make it look like one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RomFsCheck {
    configured: Option<String>,
    configured_from: &'static str,
    resolved: Option<PathBuf>,
    state: RomFsState,
    detail: String,
    engine_status: Vec<String>,
}

impl RomFsCheck {
    fn render(&self) -> String {
        let mut o = String::new();
        let source = self.configured_from;
        match self.configured.as_deref() {
            Some(v) if v.trim().is_empty() => {
                o.push_str(&format!(
                    "configured [fs] romfs ({source}): \"\" (empty value)\n"
                ));
            }
            Some(v) => o.push_str(&format!("configured [fs] romfs ({source}): {v}\n")),
            None => o.push_str(&format!(
                "configured [fs] romfs ({source}): (not set; engine default game/dump/romfs)\n"
            )),
        }
        match &self.resolved {
            Some(p) => o.push_str(&format!("resolved path: {}\n", p.display())),
            None => o.push_str("resolved path: (not resolved: the configured value is empty)\n"),
        }
        o.push_str(&format!("filesystem state: {}\n", self.state.label()));
        o.push_str(&format!("detail: {}\n", self.detail));
        for line in &self.engine_status {
            o.push_str(&format!("engine this run: {line}\n"));
        }
        o.push_str(
            "note: a game crash after startup is not a RomFS failure. This section reports the configured path, its \
             readable state now, and the engine's own RomFS messages from this run only.\n",
        );
        o
    }
}

fn clipped(line: &str, max: usize) -> String {
    let t = line.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        format!("{}...", t.chars().take(max).collect::<String>())
    }
}

/// Read `[fs] romfs` from emblemweave.ini with the same quoting and comment rules as
/// the runtime's config parser. `None` means the key is absent, so the engine's
/// build-time default applies.
fn emblemweave_ini_romfs(ini: &Path) -> Option<String> {
    let text = std::fs::read_to_string(ini).ok()?;
    let mut section = String::new();
    let mut value = None;
    for line in text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with(';') || s.starts_with('#') {
            continue;
        }
        if let Some(rest) = s.strip_prefix('[') {
            if let Some(end) = rest.find(']') {
                section = rest[..end].trim().to_ascii_lowercase();
            }
            continue;
        }
        if section != "fs" {
            continue;
        }
        let Some((key, rest)) = s.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("romfs") {
            continue;
        }
        let rest = rest.trim_start_matches([' ', '\t']);
        let parsed = if let Some(quoted) = rest.strip_prefix('"') {
            quoted.split('"').next().unwrap_or("").to_string()
        } else {
            // Unquoted: a ';' or '#' after whitespace starts a comment.
            let bytes = rest.as_bytes();
            let mut cut = bytes.len();
            for i in 1..bytes.len() {
                if (bytes[i] == b';' || bytes[i] == b'#')
                    && (bytes[i - 1] == b' ' || bytes[i - 1] == b'\t')
                {
                    cut = i;
                    break;
                }
            }
            rest[..cut].trim().to_string()
        };
        value = Some(parsed);
    }
    value
}

fn inspect_romfs_path(path: &Path) -> (RomFsState, String) {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            RomFsState::Missing,
            format!("no file or folder exists at {}", path.display()),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => (
            RomFsState::Inaccessible,
            format!("permission denied while inspecting {}: {e}", path.display()),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => (
            RomFsState::Invalid,
            format!(
                "a parent component of {} is not a folder: {e}",
                path.display()
            ),
        ),
        Err(e) => (
            RomFsState::Inaccessible,
            format!("cannot inspect {}: {e}", path.display()),
        ),
        Ok(meta) if meta.is_dir() => match std::fs::read_dir(path) {
            Err(e) => (
                RomFsState::Inaccessible,
                format!("the folder cannot be listed: {e}"),
            ),
            Ok(entries) => {
                let mut count = 0usize;
                let mut failure = None;
                for entry in entries {
                    match entry {
                        Ok(_) => count += 1,
                        Err(e) => {
                            failure = Some(e);
                            break;
                        }
                    }
                }
                if let Some(e) = failure {
                    (
                        RomFsState::Inaccessible,
                        format!("the folder listing failed after {count} entries: {e}"),
                    )
                } else if count == 0 {
                    (
                        RomFsState::Incomplete,
                        "the folder exists but has no entries".into(),
                    )
                } else {
                    (
                        RomFsState::Readable,
                        format!("readable folder with {count} top-level entries; the engine's file-count check decides completeness"),
                    )
                }
            }
        },
        Ok(meta) if meta.is_file() => match std::fs::File::open(path) {
            Err(e) => (
                RomFsState::Inaccessible,
                format!("the package file cannot be opened: {e}"),
            ),
            Ok(mut f) => {
                let mut magic = [0u8; 4];
                match f.read_exact(&mut magic) {
                    Ok(()) if magic == *b"NUP\x01" => (
                        RomFsState::Readable,
                        "readable .nup package (NUP\\x01 header); the engine validates its contents".into(),
                    ),
                    Ok(()) => (
                        RomFsState::Invalid,
                        "the path is a regular file without a .nup (NUP\\x01) header; the engine expects a RomFS folder or a .nup package"
                            .into(),
                    ),
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => (
                        RomFsState::Invalid,
                        "the path is a file shorter than 4 bytes, not a RomFS folder or .nup package"
                            .into(),
                    ),
                    Err(e) => (
                        RomFsState::Inaccessible,
                        format!("the package file cannot be read: {e}"),
                    ),
                }
            }
        },
        Ok(_) => (
            RomFsState::Invalid,
            "the path is neither a folder nor a regular file".into(),
        ),
    }
}

fn romfs_diagnostic(
    run_dir: &Path,
    log_text: Option<&str>,
    fresh_fatal: Option<&str>,
    first_frame_seen: bool,
    stale_fatal: bool,
) -> RomFsCheck {
    // The runtime resolves configuration as environment > ini, so NXRT_FS_ROMSF wins when present.
    const ROMFS_ENV: &str = "NXRT_FS_ROMSF";
    let (configured, configured_from) = match std::env::var(ROMFS_ENV) {
        Ok(v) => (Some(v), ROMFS_ENV),
        Err(_) => (
            emblemweave_ini_romfs(&run_dir.join("emblemweave.ini")),
            "emblemweave.ini",
        ),
    };
    let default_path = "game/dump/romfs";
    let mut resolved = None;
    let (mut state, mut detail) = match configured.as_deref() {
        Some(v) if v.trim().is_empty() => (
            RomFsState::Invalid,
            "the configured RomFS value is empty; the engine has no path to open".to_string(),
        ),
        Some(v) => {
            let raw = Path::new(v);
            let path = if raw.is_absolute() {
                raw.to_path_buf()
            } else {
                run_dir.join(raw)
            };
            let inspected = inspect_romfs_path(&path);
            resolved = Some(path);
            inspected
        }
        None => {
            let path = run_dir.join(default_path);
            let inspected = inspect_romfs_path(&path);
            resolved = Some(path);
            inspected
        }
    };

    let mut engine_status = Vec::new();
    let mut fatal_marks_romfs = false;
    if let Some(fatal) = fresh_fatal {
        let lower = fatal.to_ascii_lowercase();
        let mentions_romfs = lower.contains("romfs") || lower.contains("game's files");
        if mentions_romfs {
            fatal_marks_romfs = true;
            if lower.contains("incomplete") {
                state = RomFsState::Incomplete;
                detail =
                    "the engine's fresh fatal report says the game's files are incomplete".into();
                engine_status.push(
                    "fresh weavecore_fatal.txt from this run reports incomplete game files".into(),
                );
            } else {
                if !matches!(state, RomFsState::Missing | RomFsState::Inaccessible) {
                    state = RomFsState::Invalid;
                }
                detail = "the engine's fresh fatal report says the RomFS cannot be read at startup"
                    .into();
                engine_status.push(
                    "fresh weavecore_fatal.txt from this run reports a RomFS startup failure"
                        .into(),
                );
            }
        } else {
            engine_status.push(
                "fresh weavecore_fatal.txt from this run reports a different startup error (not a RomFS error)"
                    .into(),
            );
        }
    }

    let mut mounted_line = None;
    let mut failure_line = None;
    let mut incomplete_line = None;
    if let Some(text) = log_text {
        for line in text.lines() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let lower = t.to_ascii_lowercase();
            if t.contains("RomFS image from ") {
                mounted_line = Some(t.to_string());
            }
            if lower.contains("romfs folder '") && lower.contains("cannot be served") {
                failure_line = Some(t.to_string());
            }
            if lower.contains("the game's files are incomplete")
                || (lower.contains("the romfs folder ")
                    && lower.contains("complete romfs of this version")
                    && lower.contains("game data differs"))
            {
                incomplete_line = Some(t.to_string());
            }
        }
    }

    if !fatal_marks_romfs {
        if let Some(line) = incomplete_line {
            state = RomFsState::Incomplete;
            detail = "the engine log from this run reports incomplete game files".into();
            engine_status.push(format!(
                "engine log file-count check: {}",
                clipped(&line, 300)
            ));
            if let Some(mounted) = mounted_line.as_deref() {
                engine_status.push(format!(
                    "the engine mounted the folder before the file-count check: {}",
                    clipped(mounted, 300)
                ));
            }
        } else if let Some(line) = failure_line {
            if !matches!(state, RomFsState::Missing | RomFsState::Inaccessible) {
                state = RomFsState::Invalid;
            }
            detail = "the engine log from this run says the RomFS folder cannot be served".into();
            engine_status.push(format!("engine log: {}", clipped(&line, 300)));
        } else if let Some(line) = mounted_line {
            engine_status.push(format!(
                "RomFS successfully mounted by the engine in this run: {}",
                clipped(&line, 300)
            ));
        } else if first_frame_seen {
            engine_status.push(
                "the game reached gameplay in this run; the log has no RomFS startup failure"
                    .into(),
            );
        } else {
            engine_status.push(
                "no RomFS startup failure appears in this run's log or fresh fatal file".into(),
            );
        }
    }
    if stale_fatal {
        engine_status.push(
            "an older weavecore_fatal.txt predates this launch and was ignored; its content is not from this run"
                .into(),
        );
    }

    RomFsCheck {
        configured,
        configured_from,
        resolved,
        state,
        detail,
        engine_status,
    }
}

/// The incident and Windows event fault block of a saved crash report, for a
/// compact summary. It stops at the next `== ... ==` section.
pub fn incident_excerpt(text: &str) -> Option<String> {
    let start = text.find("== incident ==")?;
    let rest = &text[start..];
    let end = rest[2..].find("\n== ").map(|i| i + 2).unwrap_or(rest.len());
    let block = rest[..end].trim();
    (!block.is_empty()).then(|| block.to_string())
}

/// GPU, driver, swapchain and device-lost lines the engine writes. They are
/// quoted raw so a report does not invent a driver version the engine did not
/// name.
pub fn gpu_lines(text: &str) -> Option<String> {
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|l| {
            l.contains("using GPU")
                || l.contains("  GPU:")
                || l.contains("GPU DEVICE LOST")
                || l.contains("swapchain ")
        })
        .map(str::trim_end)
        .collect();
    lines.dedup();
    if lines.is_empty() {
        return None;
    }
    lines.truncate(6);
    Some(lines.join("\n"))
}

/// Decode the `driver 0x........` value the engine logs, with the same packing
/// the runtime uses for each vendor.
pub fn decode_driver(vendor: u32, raw: u32) -> Option<String> {
    match vendor {
        0x10DE => Some(format!(
            "{}.{}.{}.{}",
            (raw >> 22) & 0x3ff,
            (raw >> 14) & 0xff,
            (raw >> 6) & 0xff,
            raw & 0x3f
        )),
        0x8086 => Some(format!("{}.{}", raw >> 14, raw & 0x3fff)),
        0x1002 | 0x1022 => Some(format!(
            "{}.{}.{}",
            (raw >> 22) & 0x7f,
            (raw >> 12) & 0x3ff,
            raw & 0xfff
        )),
        _ => None,
    }
}

/// Add a decoded driver beside the raw line when the GPU line can be parsed.
pub fn driver_from_gpu_line(line: &str) -> Option<String> {
    let vendor_at = line.find("vendor 0x")? + "vendor 0x".len();
    let vendor = u32::from_str_radix(line.get(vendor_at..vendor_at + 4)?, 16).ok()?;
    let driver_at = line.find("driver 0x")? + "driver 0x".len();
    let raw = u32::from_str_radix(line.get(driver_at..driver_at + 8)?, 16).ok()?;
    decode_driver(vendor, raw)
        .map(|v| format!("driver {v} (vendor 0x{vendor:04X}, raw 0x{raw:08X})"))
}

#[cfg(windows)]
pub fn windows_version() -> Option<String> {
    let out = run_command("cmd", &["/c", "ver"], Duration::from_secs(3))?;
    let line = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    // `ver` prints a blank line first; the second line is
    // "Microsoft Windows [Version 10.0.22631.4169]".
    Some(
        out.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .next_back()
            .unwrap_or(line)
            .to_string(),
    )
}

#[cfg(not(windows))]
pub fn windows_version() -> Option<String> {
    None
}

/// Name of a Unix signal that ended a game process. The numeric values match
/// Linux; unknown values are still reported by number.
pub fn signal_name(signal: i32) -> &'static str {
    match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        10 => "SIGUSR1",
        11 => "SIGSEGV",
        12 => "SIGUSR2",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        31 => "SIGSYS",
        _ => "SIGUNKNOWN",
    }
}

fn cpu_text() -> String {
    let f = crate::cpu::probe();
    let build = match crate::cpu::choose(&f) {
        Ok(v) => format!("{} build ({})", v.key(), v.label()),
        Err(why) => format!("cannot run the game: {why}"),
    };
    let brand = if f.brand.trim().is_empty() {
        "(processor name unavailable)".to_string()
    } else {
        f.brand
    };
    format!("{brand} · {build}")
}

/// The graphics keys that decide what the engine creates. Values come from the
/// game's own files, not from the launcher's in-memory copy, so a change made in
/// the F1 menu is visible.
fn ini_excerpt(paths: &[PathBuf]) -> Option<String> {
    const WANTED: &[&str] = &[
        "display", "upscale", "nvn", "gfx", "dlss", "media", "perf", "engine",
    ];
    let mut out = String::new();
    let mut lines = 0usize;
    for path in paths {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("ini");
        out.push_str(&format!("# {name}\n"));
        let mut current = String::new();
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with('[') && t.ends_with(']') {
                current = t[1..t.len() - 1].trim().to_ascii_lowercase();
                continue;
            }
            if WANTED.contains(&current.as_str())
                && !t.is_empty()
                && !t.starts_with(';')
                && !t.starts_with('#')
            {
                out.push_str(line.trim_end());
                out.push('\n');
                lines += 1;
                if lines >= 90 {
                    out.push_str("(more keys omitted)\n");
                    return Some(out);
                }
            }
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

fn cache_line(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(meta) => format!(
            "{} · {} bytes · {}",
            path.display(),
            meta.len(),
            meta.modified()
                .ok()
                .map(fmt_time)
                .unwrap_or_else(|| "unknown time".into())
        ),
        Err(_) => format!("{} · not present", path.display()),
    }
}

/// Everything the report needs that is not already in a file. The watcher fills
/// it after the process ended, while the paths are still known.
pub struct Incident<'a> {
    pub config: &'a Config,
    pub exe: &'a Path,
    pub run_dir: &'a Path,
    pub root: Option<&'a Path>,
    pub launched: SystemTime,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub adopted: bool,
    pub first_frame_seen: bool,
    pub ran_for: Duration,
    pub log_from: u64,
    pub event_log: Option<String>,
    pub dump: Option<PathBuf>,
}

pub fn report_for(inc: &Incident, verdict: &Verdict) -> Report {
    let mut r = Report::new();
    r.verdict = Some(verdict.clone());
    r.launched = Some(fmt_time(inc.launched));
    r.ended = Some(fmt_time(inc.launched + inc.ran_for));
    r.ran_for = Some(fmt_duration(inc.ran_for));
    r.exit_code = inc.exit_code;
    r.exit_signal = inc.exit_signal;
    r.first_frame = Some(inc.first_frame_seen);
    r.adopted = Some(inc.adopted);

    let crash_file = game_artifact(inc.run_dir, inc.exe, "weavecore_crash.txt");
    let fatal_file = game_artifact(inc.run_dir, inc.exe, "weavecore_fatal.txt");
    let crash_fresh = crash_file
        .as_deref()
        .is_some_and(|p| file_is_new(p, inc.launched));
    let fatal_fresh = fatal_file
        .as_deref()
        .is_some_and(|p| file_is_new(p, inc.launched));
    r.crash_artifact = Some(crash_fresh || fatal_fresh);

    r.game_exe = Some(inc.exe.display().to_string());
    if let Ok(meta) = std::fs::metadata(inc.exe) {
        r.game_exe_size = Some(meta.len());
        r.game_exe_modified = meta.modified().ok().map(fmt_time);
    }
    r.game_exe_version = None;
    r.data_dir = Config::dir().map(|p| p.display().to_string());
    r.run_dir = Some(inc.run_dir.display().to_string());
    r.engine_root = inc.root.map(|p| p.display().to_string());

    let g = &inc.config.graphics;
    r.graphics = g
        .report_lines()
        .into_iter()
        .map(|line| format!("launcher setting: {line}"))
        .collect();
    r.graphics.push(format!(
        "launcher recovery: consecutive graphics launch failures {} · last working graphics {}",
        inc.config.graphics_failure_count,
        if inc.config.last_working_graphics.is_some() {
            "recorded"
        } else {
            "not recorded"
        }
    ));
    if let Some(previous) = &inc.config.safe_mode_previous {
        r.graphics.push("safe graphics recovery snapshot:".into());
        r.graphics.extend(
            previous
                .report_lines()
                .into_iter()
                .map(|line| format!("  {line}")),
        );
    }
    if let Some(working) = &inc.config.last_working_graphics {
        r.graphics
            .push("last graphics configuration that presented a frame:".into());
        r.graphics.extend(
            working
                .report_lines()
                .into_iter()
                .map(|line| format!("  {line}")),
        );
    }
    let memory = crate::memory::snapshot();
    r.graphics.push(format!(
        "system memory: installed {} · available {} · commit free {}",
        memory
            .installed_mb
            .or(memory.total_mb)
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .available_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .commit_free_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into())
    ));

    let game_log = inc.run_dir.join("weavecore.log");
    let game_log_len = std::fs::metadata(&game_log)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len());
    let this_run_from = this_run_log_from(&game_log, inc.launched, inc.log_from);
    let log_has_new = this_run_from.is_some();
    let log_from = this_run_from.unwrap_or(inc.log_from);
    let head = if log_has_new {
        read_from(&game_log, log_from, 1024 * 1024)
    } else {
        read_head(&game_log, 1024 * 1024)
    };
    if let Some(text) = &head {
        r.gpu = gpu_lines(text);
        if let Some(line) = text.lines().find(|l| l.contains("  GPU:")) {
            if let Some(driver) = driver_from_gpu_line(line) {
                r.gpu = Some(format!(
                    "{}\n{driver}",
                    r.gpu.unwrap_or_else(|| line.trim().to_string())
                ));
            }
        }
        if !log_has_new {
            let note = "this launch wrote no new lines to weavecore.log, so these lines are from the existing log and can come from an earlier run";
            r.gpu = Some(match r.gpu.take() {
                Some(gpu) => format!("{note}:\n{gpu}"),
                None => format!("{note}; the existing log has no GPU line"),
            });
        }
    }
    let log_text = if log_has_new {
        let mut text = head.clone().unwrap_or_default();
        if let Some(tail) = tail_since(&game_log, log_from, 400) {
            text.push('\n');
            text.push_str(&tail);
        }
        Some(text)
    } else {
        None
    };
    match log_has_new {
        true => {
            let text = log_text.as_deref().unwrap_or_default();
            r.last_stage = Some(
                last_completed_stage(text)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        "none of the logged startup stages completed (no graphics adapter, device, shader cache or first frame line)"
                            .into()
                    }),
            );
        }
        false if game_log_len.is_some_and(|len| len > 0) => {
            r.last_stage = Some(
                "unknown: this launch wrote no new lines to weavecore.log, so the existing log cannot name a stage for this run"
                    .into(),
            );
        }
        false => {}
    }
    r.event_fault = inc
        .event_log
        .as_deref()
        .and_then(parse_event_fault)
        .map(|fault| fault.summary());
    r.windows = windows_version();
    r.cpu = Some(cpu_text());

    let reshade_ini = game_artifact(inc.run_dir, inc.exe, "ReShade.ini");
    let reshade_log = game_artifact(inc.run_dir, inc.exe, "ReShade.log");
    r.ini = ini_excerpt(&[
        inc.run_dir.join("emblemweave.ini"),
        inc.run_dir.join("controls.ini"),
    ]);
    r.reshade = Some(format!(
        "enabled for this launch: {}\nReShade.ini: {}\nReShade.log: {}",
        bool_yes(g.re_shade),
        match &reshade_ini {
            Some(p) => format!(
                "{} ({})",
                p.display(),
                file_meta(p).unwrap_or_else(|| "no metadata".into())
            ),
            None => "(not found beside weavecore.exe or in the run folder)".into(),
        },
        match &reshade_log {
            Some(p) => format!(
                "{} ({})",
                p.display(),
                file_meta(p).unwrap_or_else(|| "no metadata".into())
            ),
            None => "(not found; ReShade did not log for this executable)".into(),
        }
    ));

    r.caches = crate::engine::graphics_cache_files()
        .iter()
        .map(|p| cache_line(p))
        .collect();

    if log_has_new {
        r.logs.push(log_section(
            "game log: weavecore.log (this run)",
            &game_log,
            log_from,
            200,
        ));
    } else if let Some(len) = game_log_len.filter(|len| *len > 0) {
        const WHOLE_LIMIT: u64 = 128 * 1024;
        let (what, text) = if len <= WHOLE_LIMIT {
            (
                format!("the whole existing log ({len} bytes)"),
                read_from(&game_log, 0, WHOLE_LIMIT),
            )
        } else {
            (
                format!("the last 200 lines of the existing log ({len} bytes)"),
                tail_since(&game_log, 0, 200),
            )
        };
        r.logs.push(Section {
            title: "game log: weavecore.log (existing log; nothing new this run)".into(),
            source: Some(game_log.display().to_string()),
            meta: file_meta(&game_log),
            note: Some(format!(
                "this launch wrote no new lines to weavecore.log (launch offset {} bytes, file size {len} bytes), so the report shows {what}; it was written before this launch and can come from an earlier run",
                inc.log_from
            )),
            text: text.filter(|t| !t.trim().is_empty()),
        });
    } else {
        r.logs.push(log_section(
            "game log: weavecore.log (this run)",
            &game_log,
            log_from,
            200,
        ));
    }
    let crash_exists = crash_file.is_some();
    let crash_path = crash_file.unwrap_or_else(|| inc.run_dir.join("weavecore_crash.txt"));
    r.logs.push(Section {
        title: "engine crash report: weavecore_crash.txt".into(),
        source: Some(crash_path.display().to_string()),
        meta: file_meta(&crash_path),
        note: (crash_exists && !crash_fresh).then(|| {
            "this file predates this launch and is not from this run, so its content is left out"
                .into()
        }),
        text: if crash_fresh {
            read_text_capped(&crash_path, 128 * 1024)
        } else {
            None
        },
    });
    let fatal_exists = fatal_file.is_some();
    let fatal_path = fatal_file.unwrap_or_else(|| inc.run_dir.join("weavecore_fatal.txt"));
    let fatal_text = if fatal_fresh {
        read_text_capped(&fatal_path, 128 * 1024)
    } else {
        None
    };
    let stale_fatal = fatal_exists && !fatal_fresh;
    r.logs.push(Section {
        title: "engine fatal report: weavecore_fatal.txt".into(),
        source: Some(fatal_path.display().to_string()),
        meta: file_meta(&fatal_path),
        note: stale_fatal.then(|| {
            "this file predates this launch and is not from this run, so its content is left out so an old error (such as a RomFS path warning) cannot be mistaken for this crash; the RomFS check below shows the configured path's current state"
                .into()
        }),
        text: fatal_text.clone(),
    });
    let romfs = romfs_diagnostic(
        inc.run_dir,
        log_text.as_deref(),
        fatal_text.as_deref(),
        inc.first_frame_seen,
        stale_fatal,
    );
    r.logs.push(Section {
        title: "RomFS diagnostic (filesystem and engine state; not a crash cause)".into(),
        source: None,
        meta: None,
        note: None,
        text: Some(romfs.render()),
    });
    let freeze_file = game_artifact(inc.run_dir, inc.exe, "weavecore_freeze.txt");
    let freeze_exists = freeze_file.is_some();
    let freeze_path = freeze_file.unwrap_or_else(|| inc.run_dir.join("weavecore_freeze.txt"));
    let freeze_fresh = file_is_new(&freeze_path, inc.launched);
    r.logs.push(Section {
        title: "freeze watchdog: weavecore_freeze.txt".into(),
        source: Some(freeze_path.display().to_string()),
        meta: file_meta(&freeze_path),
        note: (freeze_exists && !freeze_fresh).then(|| {
            "this file predates this launch and is not from this run, so its content is left out"
                .into()
        }),
        text: if freeze_fresh {
            read_text_capped(&freeze_path, 128 * 1024)
        } else {
            None
        },
    });
    if let Some(path) = &reshade_ini {
        r.logs.push(Section {
            title: "ReShade configuration: ReShade.ini".into(),
            source: Some(path.display().to_string()),
            meta: file_meta(path),
            note: None,
            text: read_text_capped(path, 64 * 1024),
        });
    }
    let reshade_path = reshade_log.unwrap_or_else(|| inc.run_dir.join("ReShade.log"));
    r.logs.push(log_section(
        "ReShade log (last lines)",
        &reshade_path,
        0,
        120,
    ));
    if let Some(text) = r.logs.last().and_then(|s| s.text.as_deref()) {
        let errors: Vec<&str> = text
            .lines()
            .filter(|l| {
                let l = l.to_ascii_lowercase();
                l.contains("error") || l.contains("failed") || l.contains("compile")
            })
            .take(30)
            .collect();
        if !errors.is_empty() {
            r.logs.push(Section {
                title: "ReShade compilation errors in that log".into(),
                source: None,
                meta: None,
                note: None,
                text: Some(errors.join("\n")),
            });
        }
    }

    r.event_log = inc.event_log.clone();
    r.dump = inc.dump.as_ref().map(|p| p.display().to_string());
    if r.dump.is_none() {
        r.dump_note = Some(if cfg!(windows) {
            "Windows did not leave a dump for this run. The Troubleshooter can turn on optional Windows crash dumps \
             for weavecore.exe (a per-user setting, no administrator rights); the next crash may then leave a minidump \
             beside these reports. The textual report above does not depend on it."
                .into()
        } else {
            "No native minidump was written for this run. The textual report above, the game log and the engine's own crash files are kept beside these reports."
                .into()
        });
    }

    r.activity = crate::crash::recent();
    r
}

/// What one ended run produced. `Ok(None)` means the run was not a crash, so
/// there is deliberately nothing to write and nothing to notify about.
#[derive(Debug)]
pub struct Recorded {
    pub verdict: Verdict,
    pub written: Result<Option<PathBuf>, String>,
}

/// Classify the run and, only if it was unexpected, build and write the report.
/// Kept separate from the watcher so every decision can be tested without a game.
pub fn record(evidence: &Evidence, dir: &Path, build: impl FnOnce(&Verdict) -> Report) -> Recorded {
    let verdict = classify(evidence);
    if !verdict.is_crash() {
        return Recorded {
            verdict,
            written: Ok(None),
        };
    }
    let mut report = build(&verdict);
    report.verdict = Some(verdict.clone());
    let written = write_in(dir, &report).map(Some);
    Recorded { verdict, written }
}

/// Write a report with a timestamped name. `create_new` means a second crash in
/// the same second gets `-2` instead of overwriting the first report.
pub fn write_in(dir: &Path, report: &Report) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let base = format!(
        "{FILE_PREFIX}{}",
        jiff::ZonedDateTime::now().strftime("%Y-%m-%d_%H-%M-%S")
    );
    let text = redact(&report.render());
    for n in 1..=200u32 {
        let name = if n == 1 {
            format!("{base}.log")
        } else {
            format!("{base}-{n}.log")
        };
        let path = dir.join(&name);
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("creating {}: {e}", path.display())),
        };
        file.write_all(text.as_bytes())
            .map_err(|e| format!("writing {}: {e}", path.display()))?;
        file.flush()
            .map_err(|e| format!("finishing {}: {e}", path.display()))?;
        return Ok(path);
    }
    Err(format!(
        "could not choose a crash report name in {}",
        dir.display()
    ))
}

fn report_sort_key(path: &Path) -> (String, u32) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let stamp_at = FILE_PREFIX.len();
    let stamp = name.get(stamp_at..stamp_at + 19).unwrap_or("").to_string();
    let rest = name
        .get(stamp_at + 19..)
        .unwrap_or("")
        .trim_end_matches(".log");
    let suffix = rest.trim_start_matches('-').parse::<u32>().unwrap_or(1);
    (stamp, suffix)
}

/// Reports newest first. The timestamp in the name is the sort key, so a copy
/// keeps its place even when the filesystem stores a coarse modified time.
pub fn reports_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(FILE_PREFIX) && n.ends_with(".log"))
        })
        .collect();
    files.sort_by(|a, b| report_sort_key(b).cmp(&report_sort_key(a)));
    files
}

pub fn reports() -> Vec<PathBuf> {
    reports_dir().map(|d| reports_in(&d)).unwrap_or_default()
}

pub fn latest() -> Option<PathBuf> {
    reports().into_iter().next()
}

/// A self-contained graphics snapshot for the Troubleshooter clipboard. It is
/// deliberately local: nothing here is uploaded until the player chooses to
/// paste it into an issue. `redact` removes the Windows profile path.
pub fn graphics_diagnostics(config: &Config, profiles: &[Profile]) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "EmblemWeave {} graphics diagnostics\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(&format!(
        "generated: unix {} · os: {} · architecture: {}\n",
        SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));

    out.push_str("\n[Vulkan devices]\n");
    if profiles.is_empty() {
        out.push_str(
            "(no Vulkan device was identified; this is reported as unknown, not guessed)\n",
        );
    } else {
        for (i, profile) in profiles.iter().enumerate() {
            out.push_str(&format!(
                "{}: {} · vendor {} (0x{:04x}) · device 0x{:04x} · {} · {} · API {} · driver {}\n",
                i,
                profile.device.name,
                if profile.vendor.is_empty() {
                    "unknown"
                } else {
                    profile.vendor.as_str()
                },
                profile.vendor_id,
                profile.device_id,
                profile.device.kind,
                if profile.device.vram_mb == 0 {
                    "video memory unknown".into()
                } else {
                    format!(
                        "{} reported video memory",
                        crate::memory::gb(profile.device.vram_mb)
                    )
                },
                profile.api_version,
                profile.driver
            ));
            for heap in &profile.heaps {
                out.push_str(&format!(
                    "    heap: {} · {}{}{}\n",
                    crate::memory::gb(heap.size_mb),
                    if heap.device_local {
                        "device-local"
                    } else {
                        "host-visible"
                    },
                    heap.budget_mb
                        .map(|b| format!(" · budget {}", crate::memory::gb(b)))
                        .unwrap_or_default(),
                    heap.usage_mb
                        .map(|u| format!(" · used {}", crate::memory::gb(u)))
                        .unwrap_or_default()
                ));
            }
        }
    }

    let memory = crate::memory::snapshot();
    out.push_str("\n[System memory]\n");
    out.push_str(&format!(
        "installed {} · total usable {} · available {} · commit free {} of {}\n",
        memory
            .installed_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .total_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .available_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .commit_free_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .commit_limit_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into())
    ));
    if let Some(gpu) = &memory.gpu {
        out.push_str(&format!(
            "engine-log GPU: {} · heap {} · budget {} · used {}\n",
            gpu.name,
            gpu.heap_mb
                .map(crate::memory::gb)
                .unwrap_or_else(|| "unknown".into()),
            gpu.budget_mb
                .map(crate::memory::gb)
                .unwrap_or_else(|| "unknown".into()),
            gpu.used_mb
                .map(crate::memory::gb)
                .unwrap_or_else(|| "unknown".into())
        ));
    }

    out.push_str("\n[Active launcher graphics configuration]\n");
    for line in config.graphics.report_lines() {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(&format!(
        "consecutive graphics launch failures: {} · last working graphics: {}\n",
        config.graphics_failure_count,
        if config.last_working_graphics.is_some() {
            "recorded"
        } else {
            "not recorded"
        }
    ));
    if let Some(previous) = &config.safe_mode_previous {
        out.push_str("[Recovery snapshot before Safe Graphics]\n");
        for line in previous.report_lines() {
            out.push_str("  ");
            out.push_str(&line);
            out.push('\n');
        }
    }

    out.push_str(&format!(
        "\n[Mods]\n{}\n",
        crate::mods::mod_safe_mode_label(config.mod_safe_mode)
    ));

    let reshade = crate::engine::reshade_status();
    out.push_str(&format!(
        "\n[ReShade]\ninstalled {} · enabled for this executable {} · ReShade.ini present {} · log present {}\n",
        bool_yes(reshade.installed),
        bool_yes(reshade.enabled),
        bool_yes(reshade.configured),
        bool_yes(reshade.logged)
    ));

    out.push_str("\n[Run folder and derived caches]\n");
    match crate::engine::run_dir() {
        Some(dir) => out.push_str(&format!("run folder: {}\n", dir.display())),
        None => out.push_str("run folder: not created yet\n"),
    }
    let caches = crate::engine::graphics_cache_files();
    if caches.is_empty() {
        out.push_str("no graphics cache paths were available\n");
    } else {
        for path in caches {
            let state = match std::fs::metadata(&path) {
                Ok(meta) => format!("{} bytes", meta.len()),
                Err(_) => "absent".into(),
            };
            out.push_str(&format!("{}: {}\n", path.display(), state));
        }
    }
    if let Some(latest) = latest() {
        out.push_str(&format!(
            "latest automatic crash report: {}\n",
            latest.display()
        ));
    }

    redact(&out)
}

pub fn read(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    if meta.len() > 8 * 1024 * 1024 {
        return Err(format!(
            "{} is larger than 8 MiB; open it directly instead",
            path.display()
        ));
    }
    std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))
}

/// Replace the player's home folder and obvious credential assignments without
/// removing the paths and errors a developer needs.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let home = home.to_string_lossy().to_string();
        if home.len() > 3 {
            if let Ok(re) = regex::RegexBuilder::new(&regex::escape(&home))
                .case_insensitive(true)
                .build()
            {
                out = re.replace_all(&out, "%USERPROFILE%").into_owned();
            }
        }
    }
    // A report can quote a path another program wrote, for a different Windows
    // account, so the account name is removed by shape as well as by this one.
    if let Some(re) = windows_user_path() {
        out = re.replace_all(&out, "${1}<user>").into_owned();
    }
    if let Some(re) = unix_user_path() {
        out = re.replace_all(&out, "/home/<user>").into_owned();
    }
    if let Some(re) = bearer_value() {
        out = re.replace_all(&out, "Bearer <redacted>").into_owned();
    }
    if let Some(re) = secret_assignment() {
        out = re.replace_all(&out, "${1}${2}<redacted>").into_owned();
    }
    if let Some(re) = secret_shape() {
        out = re.replace_all(&out, "<redacted-token>").into_owned();
    }
    out
}

fn secret_assignment() -> Option<&'static regex::Regex> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)\b(password|passwd|passphrase|secret|token|api[_-]?key|authorization|bearer)\b(\s*[:=]\s*)([^\s]{4,})",
        )
        .ok()
    })
    .as_ref()
}

fn windows_user_path() -> Option<&'static regex::Regex> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    // Logs write Windows paths with either separator, and sometimes mix them.
    RE.get_or_init(|| regex::Regex::new(r"(?i)([A-Z]:[\\/]Users[\\/])[^\\/\s]+").ok())
        .as_ref()
}

fn unix_user_path() -> Option<&'static regex::Regex> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)(/home/)[^/\s]+").ok())
        .as_ref()
}

fn bearer_value() -> Option<&'static regex::Regex> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._~+/-]{8,}").ok())
        .as_ref()
}

fn secret_shape() -> Option<&'static regex::Regex> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-[A-Za-z0-9]{20,})\b").ok()
    })
    .as_ref()
}

/// A batch of reports waiting for the interface. Only the watcher thread writes.
#[derive(Clone)]
pub struct Notice {
    pub id: u64,
    pub crashed: bool,
    pub summary: String,
    pub report: Option<PathBuf>,
    pub error: Option<String>,
    pub fallback: String,
    /// The phase where the crash/failure occurred, for graphics failure tracking.
    pub phase: Phase,
}

impl Notice {
    pub fn created(path: PathBuf, verdict: &Verdict, summary: String, fallback: String) -> Notice {
        Notice {
            id: now_id(),
            crashed: verdict.sounds_like_crash(),
            summary,
            report: Some(path),
            error: None,
            fallback,
            phase: verdict.phase,
        }
    }

    pub fn failed(verdict: &Verdict, error: String, fallback: String) -> Notice {
        Notice {
            id: now_id(),
            crashed: verdict.sounds_like_crash(),
            summary: verdict.reason.clone(),
            report: None,
            error: Some(error),
            fallback,
            phase: verdict.phase,
        }
    }
}

fn now_id() -> u64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

static PENDING: Mutex<Vec<Notice>> = Mutex::new(Vec::new());

pub fn push_notice(notice: Notice) {
    if let Ok(mut q) = PENDING.lock() {
        q.push(notice);
    }
}

pub fn take_notice() -> Option<Notice> {
    PENDING.lock().ok()?.pop()
}

/// What to copy when no report could be written: the launcher's own recent
/// activity, the environment and the reason, so the user still has something.
pub fn fallback_text(verdict: &Verdict, error: &str) -> String {
    redact(&format!(
        "EmblemWeave crash report (not written)\n\
         =====================================\n\
         EmblemWeave {} ({})\n\
         classification: {}\n\
         confidence: {}\n\
         stage: {}\n\
         reason: {}\n\
         report error: {error}\n\n\
         == launcher diagnostics ==\n{}\n",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV"),
        verdict.outcome.label(),
        verdict.confidence.label(),
        verdict.phase.label(),
        verdict.reason,
        crate::crash::diagnostics_text()
    ))
}

// ---- What the process did -------------------------------------------------

static STOPPED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Record that the player asked for this process to stop, before it is
/// terminated. The watcher then reports a user stop, not a crash.
pub fn note_user_stop(pid: u32) {
    if let Ok(mut p) = STOPPED.lock() {
        if !p.contains(&pid) {
            p.push(pid);
        }
        if p.len() > 32 {
            p.remove(0);
        }
    }
    crate::crash::note(&format!("the player stopped the game process {pid}"));
}

pub fn was_user_stopped(pid: Option<u32>) -> bool {
    pid.is_some_and(|pid| STOPPED.lock().map(|p| p.contains(&pid)).unwrap_or(false))
}

static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The launcher is shutting down (or restarting for an update). A game that ends
/// now must not produce a report.
pub fn mark_launcher_closing() {
    CLOSING.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn launcher_closing() -> bool {
    CLOSING.load(std::sync::atomic::Ordering::Relaxed)
}

/// A `weavecore.exe` another process started, when the launcher's own child exited
/// first. `find` is polled for `grace`: a wrapper can exit just before the
/// process list shows the game it started. `find` is passed in so this rule is
/// testable without a game. The wrapper's exit code must be discarded when this
/// returns `Some`.
pub fn follow_after_exit(
    child_pid: u32,
    grace: Duration,
    find: impl Fn() -> Option<u32>,
) -> Option<u32> {
    let started = Instant::now();
    loop {
        if let Some(pid) = find().filter(|pid| *pid != child_pid) {
            return Some(pid);
        }
        let waited = started.elapsed();
        if waited >= grace {
            return None;
        }
        std::thread::sleep((grace - waited).min(Duration::from_millis(250)));
    }
}

#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    crate::cheats::process::pids().is_some_and(|pids| pids.contains(&pid))
}

#[cfg(not(windows))]
pub fn pid_alive(_pid: u32) -> bool {
    false
}

/// Whether `pid` was created at or after `since`. The watcher uses this before
/// adopting a process it did not spawn, so another copy of the game that was
/// already running can never be mistaken for this launch.
#[cfg(windows)]
pub fn process_started_after(pid: u32, since: SystemTime) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let Ok(since_unix) = since
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
    else {
        return false;
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut created: FILETIME = std::mem::zeroed();
        let mut exited: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        let ok = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(handle);
        if ok == 0 {
            return false;
        }
        let ticks = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
        let unix = (ticks / 10_000_000).saturating_sub(11_644_473_600);
        // File times and the launch stamp come from different clocks, so allow 2 s.
        unix + 2 >= since_unix
    }
}

#[cfg(not(windows))]
pub fn process_started_after(_pid: u32, _since: SystemTime) -> bool {
    false
}

// ---- Optional native dumps ------------------------------------------------

pub const DUMP_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\Windows Error Reporting\LocalDumps\weavecore.exe";

pub fn dump_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = reports_dir() {
        dirs.push(dir.join("dumps"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("CrashDumps"));
    }
    dirs
}

/// The newest dump for `stem` written at or after `since`. WER may write with
/// the process id in the name (`weavecore.exe.1234.dmp`), so the stem is a substring,
/// not a full name.
pub fn find_dump_in(dirs: &[PathBuf], since: SystemTime, stem: &str) -> Option<PathBuf> {
    let needle = stem.to_ascii_lowercase();
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.to_ascii_lowercase().contains(&needle)
                || !path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("dmp"))
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if modified + Duration::from_secs(5) < since {
                continue;
            }
            found.push((modified, path));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, p)| p).next()
}

pub fn find_dump_since(since: SystemTime, stem: &str) -> Option<PathBuf> {
    find_dump_in(&dump_dirs(), since, stem)
}

/// WER writes the dump after the process ends, so give it a few seconds before
/// finalizing the report. Only waits when the player enabled local dumps.
pub fn find_dump_since_wait(since: SystemTime, stem: &str, limit: Duration) -> Option<PathBuf> {
    let start = Instant::now();
    loop {
        if let Some(path) = find_dump_since(since, stem) {
            return Some(path);
        }
        if start.elapsed() >= limit {
            return None;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn reg(args: &[&str], timeout: Duration) -> Result<String, String> {
    match run_process("reg", args, timeout) {
        Some((true, text)) => Ok(text),
        Some((false, text)) if !text.trim().is_empty() => Err(text),
        _ => Err("reg.exe did not answer".into()),
    }
}

static DUMP_CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// The same answer for a page that redraws every frame: `reg.exe` is not run
/// sixty times a second just to paint a button.
pub fn dumps_enabled_cached() -> bool {
    let mut cache = DUMP_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, value)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(5) {
            return *value;
        }
    }
    let value = dumps_enabled();
    *cache = Some((Instant::now(), value));
    value
}

fn forget_dump_cache() {
    *DUMP_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Whether the optional per-user LocalDumps setting for `weavecore.exe` is on. It
/// needs no administrator rights; it affects only this Windows user and only
/// this executable.
pub fn dumps_enabled() -> bool {
    #[cfg(windows)]
    {
        reg(
            &["query", DUMP_KEY, "/v", "DumpType"],
            Duration::from_secs(3),
        )
        .map(|out| {
            out.lines().any(|l| {
                let l = l.to_ascii_lowercase();
                l.contains("dumptype") && (l.contains("0x1") || l.trim_end().ends_with(" 1"))
            })
        })
        .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Turn on a small Windows minidump for weavecore.exe only, in the launcher's crash
/// folder. This is the postmortem mechanism Windows supports without a debugger,
/// administrator rights or a service; it is opt-in because dumps take disk space
/// and contain process memory.
pub fn enable_dumps() -> Result<PathBuf, String> {
    #[cfg(not(windows))]
    {
        return Err(
            "Windows crash dumps are a Windows feature; this build is not running on Windows."
                .into(),
        );
    }
    #[cfg(windows)]
    {
        let dir = reports_dir()
            .ok_or("the launcher's data folder is not available")?
            .join("dumps");
        std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let folder = dir.display().to_string();
        reg(
            &[
                "add",
                DUMP_KEY,
                "/v",
                "DumpFolder",
                "/t",
                "REG_EXPAND_SZ",
                "/d",
                &folder,
                "/f",
            ],
            Duration::from_secs(8),
        )?;
        reg(
            &[
                "add",
                DUMP_KEY,
                "/v",
                "DumpType",
                "/t",
                "REG_DWORD",
                "/d",
                "1",
                "/f",
            ],
            Duration::from_secs(8),
        )?;
        reg(
            &[
                "add",
                DUMP_KEY,
                "/v",
                "DumpCount",
                "/t",
                "REG_DWORD",
                "/d",
                "5",
                "/f",
            ],
            Duration::from_secs(8),
        )?;
        forget_dump_cache();
        if !dumps_enabled() {
            return Err(
                "the dump setting was written but could not be read back; Windows may not honor it"
                    .into(),
            );
        }
        Ok(dir)
    }
}

pub fn disable_dumps() -> Result<(), String> {
    #[cfg(not(windows))]
    {
        return Err(
            "Windows crash dumps are a Windows feature; this build is not running on Windows."
                .into(),
        );
    }
    #[cfg(windows)]
    {
        // A missing key is already "off".
        let result = match reg(&["delete", DUMP_KEY, "/f"], Duration::from_secs(8)) {
            Ok(_) => Ok(()),
            Err(e) if e.to_ascii_lowercase().contains("unable to find") => Ok(()),
            Err(e) => Err(e),
        };
        forget_dump_cache();
        result
    }
}

// ---- Commands and the Windows event log -----------------------------------

/// Run a short system command with a deadline. Returns whether it succeeded and
/// the combined output; `None` means it could not be started or did not answer.
fn run_process(program: &str, args: &[&str], timeout: Duration) -> Option<(bool, String)> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    crate::process::hidden(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => return None,
        }
    }
    let out = child.wait_with_output().ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Some((out.status.success(), text))
}

fn run_command(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    match run_process(program, args, timeout) {
        Some((true, text)) => Some(text),
        _ => None,
    }
}

/// The newest Application Error / WER event that names the executable, from the
/// Windows event log. This adds the faulting module and exception parameters the
/// process exit code alone cannot show.
pub fn crash_event_since(stem: &str, since: SystemTime) -> Option<String> {
    #[cfg(windows)]
    {
        // Second precision is enough: the start is already five seconds early,
        // so a millisecond field would only narrow a window that is wide by design.
        let when = jiff::Timestamp::from_second(
            since
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs()
                .saturating_sub(5) as i64,
        )
        .ok()?
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
        let query = format!(
            "*[System[(EventID=1000 or EventID=1001) and TimeCreated[@SystemTime>='{when}']]]"
        );
        let out = run_command(
            "wevtutil",
            &[
                "qe",
                "Application",
                &format!("/q:{query}"),
                "/f:text",
                "/c:8",
            ],
            Duration::from_secs(5),
        )?;
        pick_event_block(&out, stem)
    }
    #[cfg(not(windows))]
    {
        let _ = (stem, since);
        None
    }
}

/// Select the last event block that mentions `stem`, capped so one event does
/// not dominate the report.
pub fn pick_event_block(text: &str, stem: &str) -> Option<String> {
    let needle = stem.to_ascii_lowercase();
    let block = text
        .split("\n\n")
        .filter(|b| b.to_ascii_lowercase().contains(&needle))
        .collect::<Vec<_>>()
        .pop()?;
    let lines: Vec<&str> = block.lines().take(60).collect();
    let out = lines.join("\n");
    let out = out.trim();
    (!out.is_empty()).then(|| out.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn access_violation() -> Verdict {
        classify(&Evidence {
            exit_code: Some(0xC000_0005u32 as i32),
            ..Evidence::default()
        })
    }

    #[test]
    fn a_normal_exit_writes_no_report() {
        let dir = temp();
        let out = record(
            &Evidence {
                exit_code: Some(0),
                ..Evidence::default()
            },
            dir.path(),
            |v| {
                let mut r = Report::new();
                r.verdict = Some(v.clone());
                r
            },
        );
        assert_eq!(out.verdict.outcome, Outcome::Normal);
        assert!(matches!(out.written, Ok(None)));
        assert!(reports_in(dir.path()).is_empty());
    }

    #[test]
    fn a_stop_the_player_asked_for_writes_no_report() {
        let dir = temp();
        let out = record(
            &Evidence {
                exit_code: Some(0xC000_0005u32 as i32),
                user_stopped: true,
                ..Evidence::default()
            },
            dir.path(),
            |v| {
                let mut r = Report::new();
                r.verdict = Some(v.clone());
                r
            },
        );
        assert_eq!(out.verdict.outcome, Outcome::UserStopped);
        assert!(matches!(out.written, Ok(None)));
        assert!(reports_in(dir.path()).is_empty());
    }

    #[test]
    fn a_launcher_shutdown_is_not_a_crash_even_with_a_nonzero_exit() {
        let dir = temp();
        let out = record(
            &Evidence {
                exit_code: Some(7),
                launcher_closing: true,
                ..Evidence::default()
            },
            dir.path(),
            |v| {
                let mut r = Report::new();
                r.verdict = Some(v.clone());
                r
            },
        );
        assert_eq!(out.verdict.outcome, Outcome::LauncherClosed);
        assert!(matches!(out.written, Ok(None)));
    }

    #[test]
    fn an_unhandled_windows_exception_is_a_high_confidence_crash() {
        let v = access_violation();
        assert!(v.is_crash());
        assert_eq!(v.confidence, Confidence::High);
        assert!(v.reason.contains("ACCESS_VIOLATION"), "{}", v.reason);
        assert!(v.reason.contains("0xC0000005"), "{}", v.reason);
    }

    #[test]
    fn an_incident_excerpt_keeps_only_the_incident_section() {
        let report = "header\n\n== incident ==\noutcome: unexpected termination\nlast completed startup stage: graphics device created\n\n== graphics and hardware ==\nsomething\n";
        let excerpt = incident_excerpt(report).unwrap();
        assert!(
            excerpt.contains("last completed startup stage"),
            "{excerpt}"
        );
        assert!(!excerpt.contains("graphics and hardware"), "{excerpt}");
        assert_eq!(incident_excerpt("no sections"), None);
    }

    #[test]
    fn the_last_startup_stage_comes_from_the_engine_log() {
        let log = " 0.1 W t1 gfx] using GPU 0: Test GPU (override)\n\
                   0.2 I t1 gfx] features: geometry 1 float64 0\n\
                   0.3 I t1 nvn] shader cache /x: 12 records\n";
        assert_eq!(last_completed_stage(log), Some("shader cache loaded"));
        let ready = format!("{log} 0.4 I t1 gfx] first frame presented: 1280x720, format 44, present mode fifo, frame 1\n");
        assert_eq!(last_completed_stage(&ready), Some("first frame presented"));
        assert_eq!(last_completed_stage("no engine markers here\n"), None);
    }

    #[test]
    fn a_windows_event_names_the_faulting_module_and_exception() {
        let event = "Log Name: Application\n\
                     Faulting application name: weavecore.exe, version: 0.0.0.0, time stamp: 0x1\n\
                     Faulting module name: nvoglv64.dll, version: 1.2.3.4, time stamp: 0x2\n\
                     Exception code: 0xc0000005\n\
                     Faulting module path: C:\\Windows\\System32\\DriverStore\\nvoglv64.dll\n";
        let fault = parse_event_fault(event).expect("the event has fault fields");
        assert_eq!(fault.application.as_deref(), Some("weavecore.exe"));
        assert_eq!(fault.module.as_deref(), Some("nvoglv64.dll"));
        assert_eq!(fault.exception_code, Some(0xC000_0005));
        let summary = fault.summary();
        assert!(summary.contains("nvoglv64.dll"), "{summary}");
        assert!(summary.contains("ACCESS_VIOLATION"), "{summary}");
        assert!(summary.contains("0xC0000005"), "{summary}");
        assert_eq!(parse_event_fault("no fault fields"), None);
    }

    #[test]
    fn a_bare_nonzero_exit_is_unexpected_but_not_called_a_confirmed_crash() {
        let v = classify(&Evidence {
            exit_code: Some(7),
            ..Evidence::default()
        });
        assert!(v.is_crash());
        assert_eq!(v.confidence, Confidence::Low);
        assert!(
            !v.sounds_like_crash(),
            "the notification must not say 'crashed' on a bare code"
        );
        assert!(v.reason.contains("exited with code 7"), "{}", v.reason);
        assert!(!v.reason.contains("exception code 0x"), "{}", v.reason);
    }

    #[test]
    fn a_crash_file_written_after_the_launch_is_evidence_even_with_exit_zero() {
        let v = classify(&Evidence {
            exit_code: Some(0),
            crash_artifact: true,
            ..Evidence::default()
        });
        assert!(v.is_crash());
        assert_eq!(v.confidence, Confidence::High);
        assert!(v.reason.contains("crash or fatal report"), "{}", v.reason);
    }

    #[test]
    fn the_game_log_names_the_stage() {
        let shader = classify(&Evidence {
            exit_code: Some(0xC000_0005u32 as i32),
            recent_log: "shader abc failed to compile: pipeline creation returned VK_ERROR_UNKNOWN"
                .into(),
            ..Evidence::default()
        });
        assert_eq!(shader.phase, Phase::ShaderCompilation);
        let gameplay = classify(&Evidence {
            exit_code: Some(0xC000_0005u32 as i32),
            first_frame_seen: true,
            ..Evidence::default()
        });
        assert_eq!(gameplay.phase, Phase::Gameplay);
    }

    #[test]
    fn a_gpu_device_loss_keeps_the_phase_it_happened_in() {
        let startup = classify(&Evidence {
            exit_code: Some(5),
            ran_for: Duration::from_secs(4),
            recent_log: "VK_ERROR_DEVICE_LOST: vkWaitForFences failed, GPU DEVICE LOST".into(),
            ..Evidence::default()
        });
        assert_eq!(startup.phase, Phase::GraphicsInitialization);
        assert!(
            startup.reason.contains("GPU DEVICE LOST"),
            "{}",
            startup.reason
        );

        let gameplay = classify(&Evidence {
            exit_code: Some(5),
            first_frame_seen: true,
            ran_for: Duration::from_secs(3 * 3600),
            recent_log: "VK_ERROR_DEVICE_LOST: vkWaitForFences failed after 410785 presented frames, GPU DEVICE LOST"
                .into(),
            ..Evidence::default()
        });
        assert_eq!(
            gameplay.phase,
            Phase::Gameplay,
            "a device loss after the first frame is a gameplay failure, not a startup failure"
        );
        assert!(
            gameplay.reason.contains("GPU DEVICE LOST"),
            "{}",
            gameplay.reason
        );
    }

    #[test]
    fn exit_code_two_names_the_guest_abort() {
        let v = classify(&Evidence {
            exit_code: Some(2),
            ran_for: Duration::from_secs(4),
            ..Evidence::default()
        });
        assert!(v.is_crash());
        assert_eq!(v.confidence, Confidence::High);
        assert_eq!(v.phase, Phase::Startup);
        assert!(v.reason.contains("exit code 2"), "{}", v.reason);
        assert!(v.reason.contains("svcBreak"), "{}", v.reason);
    }

    #[test]
    fn an_adopted_process_that_vanished_with_an_error_is_reported() {
        let v = classify(&Evidence {
            adopted: true,
            error_line: true,
            ran_for: Duration::from_secs(45),
            ..Evidence::default()
        });
        assert!(v.is_crash());
        assert_eq!(v.confidence, Confidence::Medium);
    }

    #[test]
    fn a_stale_child_is_replaced_by_the_game_it_started() {
        assert_eq!(
            follow_after_exit(100, Duration::ZERO, || Some(200)),
            Some(200)
        );
        assert_eq!(follow_after_exit(200, Duration::ZERO, || Some(200)), None);
        assert_eq!(follow_after_exit(100, Duration::ZERO, || None), None);
    }

    #[test]
    fn a_game_that_appears_after_its_wrapper_exits_is_adopted_within_the_grace() {
        let probes = std::cell::Cell::new(0);
        let found = follow_after_exit(100, Duration::from_secs(1), || {
            let n = probes.get();
            probes.set(n + 1);
            (n > 0).then_some(200)
        });
        assert_eq!(found, Some(200));
        assert!(
            probes.get() > 1,
            "the lookup must be retried; one immediate miss is the old bug"
        );
    }

    #[test]
    fn a_report_carries_the_version_time_and_verdict() {
        let dir = temp();
        let mut r = Report::new();
        r.verdict = Some(access_violation());
        let path = write_in(dir.path(), &r).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        assert!(text.contains("generated: "), "{text}");
        assert!(text.contains("ACCESS_VIOLATION"), "{text}");
        assert!(text.contains("classification: CRASH"), "{text}");
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(
            name.starts_with(FILE_PREFIX) && name.ends_with(".log"),
            "{name}"
        );
    }

    #[test]
    fn a_failed_write_is_reported_as_failed_not_as_a_path() {
        let notice = Notice::failed(
            &access_violation(),
            "the disk is full".into(),
            "fallback".into(),
        );
        assert!(notice.report.is_none());
        assert_eq!(notice.error.as_deref(), Some("the disk is full"));
        assert!(!notice.summary.is_empty());
    }

    #[test]
    fn the_report_can_be_copied_and_attached_to_a_draft() {
        let dir = temp();
        let mut r = Report::new();
        r.verdict = Some(access_violation());
        let path = write_in(dir.path(), &r).unwrap();
        let text = read(&path).unwrap();
        assert!(text.contains("ACCESS_VIOLATION"), "{text}");

        let mut draft = crate::issue_report::Draft::default();
        match crate::issue_report::add_attachment(&mut draft, &path) {
            crate::issue_report::AddResult::Added(a) => {
                assert_eq!(a.name, path.file_name().unwrap().to_string_lossy())
            }
            other => panic!(
                "the report was not attached: {}",
                match other {
                    crate::issue_report::AddResult::Duplicate(s)
                    | crate::issue_report::AddResult::Rejected(s) => s,
                    _ => "unknown".into(),
                }
            ),
        }
        assert_eq!(draft.attachments.len(), 1);
    }

    #[test]
    fn a_pid_the_player_stopped_is_remembered() {
        let pid = 4_242_424;
        note_user_stop(pid);
        assert!(was_user_stopped(Some(pid)));
        assert!(!was_user_stopped(Some(pid + 1)));
        assert!(!was_user_stopped(None));
    }

    #[test]
    fn two_crashes_in_the_same_second_get_two_files() {
        let dir = temp();
        let mut r = Report::new();
        r.verdict = Some(access_violation());
        let first = write_in(dir.path(), &r).unwrap();
        let second = write_in(dir.path(), &r).unwrap();
        assert_ne!(first, second);
        assert_eq!(reports_in(dir.path()).len(), 2);
    }

    #[test]
    fn the_latest_report_is_the_first_one_found() {
        let dir = temp();
        let mut r = Report::new();
        r.verdict = Some(access_violation());
        let first = write_in(dir.path(), &r).unwrap();
        let second = write_in(dir.path(), &r).unwrap();
        assert_eq!(reports_in(dir.path())[0], second);
        assert_eq!(reports_in(dir.path())[1], first);
        assert_eq!(latest_from(dir.path()), Some(second));
    }

    fn latest_from(dir: &Path) -> Option<PathBuf> {
        reports_in(dir).into_iter().next()
    }

    #[test]
    fn missing_logs_and_gpu_still_produce_a_report_that_says_so() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = Config::default();
        let launched = SystemTime::now();
        let verdict = access_violation();
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched,
            exit_code: Some(0xC000_0005u32 as i32),
            exit_signal: None,
            adopted: false,
            first_frame_seen: false,
            ran_for: Duration::from_secs(3),
            log_from: 0,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        assert!(text.contains("weavecore.log"), "{text}");
        assert!(text.contains("(not available"), "{text}");
        assert!(text.contains("GPU and driver evidence"), "{text}");
        if cfg!(windows) {
            assert!(text.contains("did not leave a dump"), "{text}");
        } else {
            assert!(text.contains("No native minidump was written"), "{text}");
            assert!(!text.contains("Windows event log"), "{text}");
        }
    }

    #[test]
    fn a_report_quotes_reshade_and_the_shader_stage() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(
            run.join("weavecore.log"),
            "gfx: using GPU 0: Test GPU (override)\n  GPU: Test GPU (vendor 0x10DE, device 0x1234, discrete, driver 0x12345678, Vulkan 1.3.0)\n\
             shader 9f failed to compile: pipeline creation failed\n",
        )
        .unwrap();
        std::fs::write(
            run.join("ReShade.log"),
            "ERROR: failed to compile preset Vivid.fx\n",
        )
        .unwrap();
        std::fs::write(run.join("ReShade.ini"), "[GENERAL]\nPresetPath=Vivid.ini\n").unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let mut cfg = Config::default();
        cfg.graphics = crate::config::safe_graphics();
        let launched = SystemTime::now();
        let verdict = classify(&Evidence {
            exit_code: Some(0xC000_0005u32 as i32),
            recent_log: "shader 9f failed to compile: pipeline creation failed".into(),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched,
            exit_code: Some(0xC000_0005u32 as i32),
            exit_signal: None,
            adopted: false,
            first_frame_seen: false,
            ran_for: Duration::from_secs(2),
            log_from: 0,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        assert!(text.contains("using GPU 0: Test GPU"), "{text}");
        assert!(text.contains("driver 0x12345678"), "{text}");
        assert!(text.contains("failed to compile preset"), "{text}");
        assert!(text.contains("ReShade compilation errors"), "{text}");
        assert!(
            text.contains("PresetPath=Vivid.ini"),
            "the ReShade configuration is quoted: {text}"
        );
        assert!(
            text.contains("enabled for this launch: no"),
            "Safe Graphics is reported as ReShade off: {text}"
        );
        assert_eq!(verdict.phase, Phase::ShaderCompilation);
    }

    #[test]
    fn a_log_with_nothing_new_is_still_quoted_and_old_gpu_is_marked() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let old_log = "gfx: using GPU 0: Old GPU (override)\n  GPU: Old GPU (vendor 0x10DE, device 0x1234, discrete, driver 0x12345678, Vulkan 1.3.0)\nboot: last line from the earlier run\n";
        std::fs::write(run.join("weavecore.log"), old_log).unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_code: Some(2),
            ran_for: Duration::from_secs(4),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now(),
            exit_code: Some(2),
            exit_signal: None,
            adopted: false,
            first_frame_seen: false,
            ran_for: Duration::from_secs(4),
            log_from: old_log.len() as u64,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        assert!(
            text.contains("last line from the earlier run"),
            "the existing log is quoted: {text}"
        );
        assert!(
            text.contains("== game log: weavecore.log"),
            "the game log section is kept: {text}"
        );
        assert!(text.contains("nothing new this run"), "{text}");
        assert!(text.contains("from the existing log"), "{text}");
        let section = text
            .split("== game log: weavecore.log")
            .nth(1)
            .and_then(|s| s.split("\n== ").next())
            .unwrap_or("");
        assert!(
            !section.contains("not available or not written by this run"),
            "the game log section is empty: {section}"
        );
    }

    #[test]
    fn a_grown_log_quotes_this_run_and_not_the_old_gpu() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let old = "gfx: using GPU 0: Old GPU (override)\nboot: earlier run line\n";
        let new = "gfx: using GPU 0: New GPU (override)\nboot: this run line\n";
        std::fs::write(run.join("weavecore.log"), format!("{old}{new}")).unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_code: Some(2),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now(),
            exit_code: Some(2),
            exit_signal: None,
            adopted: false,
            first_frame_seen: false,
            ran_for: Duration::from_secs(4),
            log_from: old.len() as u64,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        assert!(text.contains("this run line"), "{text}");
        assert!(text.contains("using GPU 0: New GPU"), "{text}");
        assert!(
            !text.contains("using GPU 0: Old GPU"),
            "the old head GPU line leaked: {text}"
        );
        assert!(
            !text.contains("earlier run line"),
            "the old log line leaked: {text}"
        );
    }

    #[test]
    fn a_restarted_log_shorter_than_the_launch_offset_is_this_run() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(
            run.join("weavecore.log"),
            "gfx: using GPU 0: New GPU (override)\nboot: restarted log line\n",
        )
        .unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_code: Some(2),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now(),
            exit_code: Some(2),
            exit_signal: None,
            adopted: false,
            first_frame_seen: false,
            ran_for: Duration::from_secs(4),
            log_from: 90_000,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        assert!(
            text.contains("game log: weavecore.log (this run)"),
            "{text}"
        );
        assert!(text.contains("restarted log line"), "{text}");
        assert!(!text.contains("nothing new this run"), "{text}");
    }

    #[test]
    fn the_run_log_offset_is_zero_for_a_rewritten_or_restarted_log() {
        let dir = temp();
        let log = dir.path().join("weavecore.log");
        let now = SystemTime::now();
        let old = now - Duration::from_secs(30);
        std::fs::write(&log, "line from this run\n").unwrap();
        let len = std::fs::metadata(&log).unwrap().len();
        let future = now + Duration::from_secs(60);
        assert_eq!(
            super::this_run_log_from(&log, old, len),
            Some(0),
            "a log rewritten with the same byte count is this run"
        );
        assert_eq!(
            super::this_run_log_from(&log, old, 4),
            Some(0),
            "a log rewritten longer than the old one is read from byte 0"
        );
        assert_eq!(
            super::this_run_log_from(&log, old, len + 100),
            Some(0),
            "a log shorter than the launch offset is read from byte 0"
        );
        assert_eq!(
            super::this_run_log_from(&log, future, len),
            None,
            "a log untouched since the launch has nothing new"
        );
        assert_eq!(
            super::this_run_log_from(&log, future, 4),
            Some(4),
            "an appended log starts at the launch offset"
        );
        assert_eq!(
            super::this_run_log_from(&log, future, len + 100),
            Some(0),
            "a log shorter than the launch offset is this run even with an old timestamp"
        );
        assert_eq!(
            super::this_run_log_from(&dir.path().join("missing.log"), old, len),
            None,
            "a missing log has nothing new"
        );
        std::fs::write(&log, "").unwrap();
        assert_eq!(
            super::this_run_log_from(&log, old, 0),
            None,
            "an empty log has nothing new"
        );
    }

    #[test]
    fn a_log_rewritten_with_the_same_length_is_this_run() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let old = "gfx: using GPU 0: Old GPU (override)\nboot: earlier run line (old!)\n";
        let new = "gfx: using GPU 0: New GPU (override)\nboot: this run line (new run)\n";
        assert_eq!(old.len(), new.len(), "the test needs the same byte count");
        // The old log is on disk when Play starts and the engine truncates and
        // rewrites the same number of bytes before the start-up failure (#160).
        let launched = SystemTime::now() - Duration::from_secs(30);
        std::fs::write(run.join("weavecore.log"), new).unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_code: Some(2),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched,
            exit_code: Some(2),
            exit_signal: None,
            adopted: false,
            first_frame_seen: false,
            ran_for: Duration::from_secs(4),
            log_from: old.len() as u64,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        assert!(
            text.contains("game log: weavecore.log (this run)"),
            "{text}"
        );
        assert!(text.contains("this run line (new run)"), "{text}");
        assert!(text.contains("using GPU 0: New GPU"), "{text}");
        assert!(
            !text.contains("earlier run line"),
            "the old log line leaked: {text}"
        );
        assert!(!text.contains("nothing new this run"), "{text}");
        let section = text
            .split("== game log: weavecore.log")
            .nth(1)
            .and_then(|s| s.split("\n== ").next())
            .unwrap_or("");
        assert!(
            !section.contains("not available or not written by this run"),
            "the game log section is empty: {section}"
        );
    }

    #[test]
    fn the_report_redacts_the_user_folder_and_obvious_secrets() {
        let text = format!(
            r"C:\Users\someone\AppData\Roaming\EmblemWeave\play\weavecore.log token=abcdef123456 Authorization: Bearer abcdefghijkl"
        );
        let out = redact(&text);
        assert!(!out.contains("abcdef123456"), "{out}");
        assert!(!out.contains("abcdefghijkl"), "{out}");
        assert!(
            out.contains("C:\\Users\\<user>") || out.contains("%USERPROFILE%"),
            "{out}"
        );
        assert!(out.contains("<redacted>"), "{out}");
    }

    #[test]
    fn a_windows_user_path_with_forward_slashes_is_redacted() {
        let out = redact("log: C:/Users/account-name/AppData/Roaming/EmblemWeave/weavecore.log");
        assert!(
            !out.contains("account-name"),
            "the account name leaked: {out}"
        );
        assert!(out.contains("C:/Users/<user>/AppData"), "{out}");
    }

    #[test]
    fn a_secret_shaped_token_is_removed_even_without_a_key_name() {
        let out =
            redact("clone https://github.com/x/y with ghp_abcdefghijklmnopqrstuvwxyz012345 now");
        assert!(
            !out.contains("ghp_abcdefghijklmnopqrstuvwxyz012345"),
            "{out}"
        );
        assert!(out.contains("<redacted-token>"), "{out}");
    }

    #[test]
    fn graphics_diagnostics_keeps_the_cached_gpu_profile() {
        let config = Config::default();
        let profiles = vec![crate::gpu::Profile {
            device: crate::gpu::Device {
                name: "Test Adapter".into(),
                kind: "Discrete",
                vram_mb: 8192,
                av1_decode: true,
            },
            vendor: "Test Vendor".into(),
            vendor_id: 0x1234,
            device_id: 0x5678,
            api_version: "Vulkan 1.3.0".into(),
            driver: "1.2.3".into(),
            extensions: vec!["VK_EXT_memory_budget".into()],
            heaps: vec![crate::gpu::Heap {
                size_mb: 8192,
                device_local: true,
                budget_mb: Some(8000),
                usage_mb: Some(1024),
            }],
        }];

        let text = graphics_diagnostics(&config, &profiles);
        assert!(text.contains("0: Test Adapter"), "{text}");
        assert!(
            text.contains("vendor Test Vendor (0x1234) · device 0x5678"),
            "{text}"
        );
        assert!(text.contains("API Vulkan 1.3.0 · driver 1.2.3"), "{text}");
        assert!(text.contains("heap:"), "{text}");
        assert!(text.contains("budget "), "{text}");
        assert!(text.contains("used "), "{text}");
        assert!(!text.contains("no Vulkan device was identified"), "{text}");
    }

    #[test]
    fn graphics_diagnostics_contains_full_configuration_and_recovery_state() {
        let mut config = Config::default();
        config.graphics.render_scale = 0.75;
        config.graphics.upscaling = "FSR 3.1".into();
        config.graphics_failure_count = 3;
        let mut failed = config.graphics.clone();
        failed.render_scale = 1.5;
        config.safe_mode_previous = Some(failed);

        let text = graphics_diagnostics(&config, &[]);
        assert!(text.contains("[Vulkan devices]"), "{text}");
        assert!(text.contains("no Vulkan device was identified"), "{text}");
        assert!(text.contains("picture: render scale 0.75×"), "{text}");
        assert!(
            text.contains("consecutive graphics launch failures: 3"),
            "{text}"
        );
        assert!(
            text.contains("[Recovery snapshot before Safe Graphics]"),
            "{text}"
        );
        assert!(text.contains("render scale 1.50×"), "{text}");
        assert!(text.contains("[ReShade]"), "{text}");
        assert!(text.contains("[Run folder and derived caches]"), "{text}");
        assert!(text.contains("Mod safe mode: off"), "{text}");
        config.mod_safe_mode = true;
        let safe = graphics_diagnostics(&config, &[]);
        assert!(safe.contains("[Mods]"), "{safe}");
        assert!(safe.contains("Mod safe mode: on"), "{safe}");
    }

    #[test]
    fn a_write_failure_is_an_error_not_a_claim_of_a_report() {
        let dir = temp();
        let not_a_dir = dir.path().join("file");
        std::fs::write(&not_a_dir, b"x").unwrap();
        let err = write_in(&not_a_dir, &Report::new()).unwrap_err();
        assert!(err.contains("creating"), "{err}");
    }

    #[test]
    fn the_event_log_picks_the_block_that_names_the_game() {
        let text = "Log Name: Application\nProvider: Application Error\nMessage: other.exe failed\n\n\
                    Log Name: Application\nProvider: Application Error\nMessage: weavecore.exe faulting module nvoglv64.dll exception 0xc0000005\n";
        let picked = pick_event_block(text, "weavecore").unwrap();
        assert!(picked.contains("weavecore.exe"), "{picked}");
        assert!(!picked.contains("other.exe"), "{picked}");
    }

    #[test]
    fn the_raw_driver_value_is_decoded_for_each_vendor() {
        assert_eq!(
            decode_driver(0x10DE, 0x12345678).as_deref(),
            Some("72.209.89.56")
        );
        assert_eq!(decode_driver(0x8086, 0x00080003).as_deref(), Some("32.3"));
        let line =
            "  GPU: GPU (vendor 0x10DE, device 0x1234, discrete, driver 0x12345678, Vulkan 1.3.0)";
        assert!(driver_from_gpu_line(line)
            .unwrap()
            .contains("driver 72.209.89.56"));
    }

    #[test]
    fn a_dump_for_another_program_is_not_collected() {
        let dir = temp();
        std::fs::write(dir.path().join("weavecore.exe.1234.dmp"), b"dump").unwrap();
        std::fs::write(dir.path().join("other.exe.999.dmp"), b"dump").unwrap();
        let found = find_dump_in(
            &[dir.path().to_path_buf()],
            SystemTime::now() - Duration::from_secs(60),
            "weavecore",
        );
        assert_eq!(
            found.unwrap().file_name().unwrap(),
            "weavecore.exe.1234.dmp"
        );
    }

    #[test]
    fn a_unix_signal_exit_is_classified_and_rendered() {
        let verdict = classify(&Evidence {
            exit_signal: Some(11),
            ..Evidence::default()
        });
        assert_eq!(verdict.outcome, Outcome::Unexpected);
        assert_eq!(verdict.confidence, Confidence::High);
        assert!(
            verdict.reason.contains("signal 11 (SIGSEGV)"),
            "{}",
            verdict.reason
        );
        let mut report = Report::new();
        report.verdict = Some(verdict);
        report.exit_signal = Some(11);
        let text = report.render();
        assert!(text.contains("termination signal: 11 (SIGSEGV)"), "{text}");
    }

    #[test]
    fn a_stale_fatal_file_is_left_out_of_the_report() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        std::fs::write(
            dir.path().join("weavecore_fatal.txt"),
            "old fatal: game/dump/romfs cannot be read\n",
        )
        .unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_code: Some(7),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now() + Duration::from_secs(30),
            exit_code: Some(7),
            exit_signal: None,
            adopted: false,
            first_frame_seen: true,
            ran_for: Duration::from_secs(10),
            log_from: 0,
            event_log: None,
            dump: None,
        };
        let report = report_for(&inc, &verdict);
        assert_eq!(report.crash_artifact, Some(false));
        let text = report.render();
        assert!(
            !text.contains("old fatal:"),
            "stale fatal was quoted: {text}"
        );
        assert!(text.contains("predates this launch"), "{text}");
    }

    #[test]
    fn a_fresh_run_dir_artifact_wins_over_a_stale_one_beside_the_exe() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let stale = dir.path().join("weavecore_fatal.txt");
        std::fs::write(&stale, "stale fatal beside exe\n").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let fresh = run.join("weavecore_fatal.txt");
        std::fs::write(&fresh, "fresh fatal from this run\n").unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_code: Some(7),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now() - Duration::from_secs(5),
            exit_code: Some(7),
            exit_signal: None,
            adopted: false,
            first_frame_seen: true,
            ran_for: Duration::from_secs(5),
            log_from: 0,
            event_log: None,
            dump: None,
        };
        let report = report_for(&inc, &verdict);
        assert_eq!(report.crash_artifact, Some(true));
        let text = report.render();
        assert!(text.contains("fresh fatal from this run"), "{text}");
        assert!(!text.contains("stale fatal beside exe"), "{text}");
    }

    #[test]
    fn romfs_check_reports_the_configured_external_path_and_a_successful_mount() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let external = dir.path().join("merged-131072-romfs");
        std::fs::create_dir_all(external.join("System")).unwrap();
        std::fs::write(external.join("System/Version.bin"), b"v").unwrap();
        std::fs::write(
            run.join("emblemweave.ini"),
            format!("[fs]\nromfs = \"{}\"\n", external.display()),
        )
        .unwrap();
        std::fs::write(
            run.join("weavecore.log"),
            format!(
                "[10.0 I fs] RomFS image from {}: 252686 files, 2000 directories, 1000 bytes of data, image size 2000\n\
                 [11.0 I nvn.prewarm] prewarm so far: 3666 built ahead (0 failed)\n",
                external.display()
            ),
        )
        .unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_code: Some(7),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now() - Duration::from_secs(5),
            exit_code: Some(7),
            exit_signal: None,
            adopted: false,
            first_frame_seen: true,
            ran_for: Duration::from_secs(5),
            log_from: 0,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        let external = external.display().to_string();
        let expected_configured = redact(&format!(
            "configured [fs] romfs (emblemweave.ini): {external}"
        ));
        let expected_resolved = redact(&format!("resolved path: {external}"));
        assert!(text.contains(&expected_configured), "{text}");
        assert!(text.contains(&expected_resolved), "{text}");
        assert!(text.contains("filesystem state: readable"), "{text}");
        assert!(
            text.contains("RomFS successfully mounted by the engine in this run"),
            "{text}"
        );
        assert!(!text.contains("game/dump/romfs"), "{text}");
    }

    #[test]
    fn romfs_check_distinguishes_missing_empty_invalid_and_inaccessible_paths() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let check = || romfs_diagnostic(&run, None, None, false, false);

        // Absent [fs] romfs: the engine's build-time default is checked and named.
        let absent = check();
        assert_eq!(absent.state, RomFsState::Missing);
        assert!(absent.configured.is_none());
        assert!(absent
            .resolved
            .as_ref()
            .unwrap()
            .ends_with("game/dump/romfs"));
        let absent_text = absent.render();
        assert!(
            absent_text.contains("engine default game/dump/romfs"),
            "{absent_text}"
        );
        assert!(
            absent_text.contains("filesystem state: missing"),
            "{absent_text}"
        );

        // Configured relative path that does not exist resolves against the run folder.
        std::fs::write(run.join("emblemweave.ini"), "[fs]\nromfs = missing-romfs\n").unwrap();
        let missing = check();
        assert_eq!(missing.state, RomFsState::Missing);
        assert_eq!(
            missing.resolved.as_deref(),
            Some(run.join("missing-romfs").as_path())
        );
        let missing_text = missing.render();
        assert!(
            missing_text.contains(&format!(
                "resolved path: {}",
                run.join("missing-romfs").display()
            )),
            "{missing_text}"
        );
        assert!(
            missing_text.contains("filesystem state: missing"),
            "{missing_text}"
        );

        // Existing but empty folder: incomplete, not missing.
        let empty = run.join("empty-romfs");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(
            run.join("emblemweave.ini"),
            format!("[fs]\nromfs = {}\n", empty.display()),
        )
        .unwrap();
        let incomplete = check();
        assert_eq!(incomplete.state, RomFsState::Incomplete);
        assert!(incomplete.render().contains("filesystem state: incomplete"));

        // A regular file without NUP\x01 magic is invalid.
        let bad = dir.path().join("not-romfs.bin");
        std::fs::write(&bad, b"plain file").unwrap();
        std::fs::write(
            run.join("emblemweave.ini"),
            format!("[fs]\nromfs = {}\n", bad.display()),
        )
        .unwrap();
        let invalid = check();
        assert_eq!(invalid.state, RomFsState::Invalid);
        assert!(invalid.render().contains("filesystem state: invalid"));

        // A .nup package with the expected header is readable.
        let nup = dir.path().join("game.nup");
        std::fs::write(&nup, b"NUP\x01rest").unwrap();
        std::fs::write(
            run.join("emblemweave.ini"),
            format!("[fs]\nromfs = {}\n", nup.display()),
        )
        .unwrap();
        let package = check();
        assert_eq!(package.state, RomFsState::Readable);
        assert!(package.render().contains("readable .nup package"));

        // A fresh fatal report about an unrelated startup failure must not turn into a RomFS failure.
        let unrelated = romfs_diagnostic(
            &run,
            None,
            Some("weavecore cannot start on this processor.\n"),
            false,
            false,
        );
        assert_eq!(unrelated.state, RomFsState::Readable);
        assert!(
            unrelated
                .render()
                .contains("different startup error (not a RomFS error)"),
            "{}",
            unrelated.render()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = dir.path().join("locked-romfs");
            std::fs::create_dir_all(&locked).unwrap();
            std::fs::write(locked.join("file.bin"), b"x").unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let denied = std::fs::read_dir(&locked).is_err();
            std::fs::write(
                run.join("emblemweave.ini"),
                format!("[fs]\nromfs = {}\n", locked.display()),
            )
            .unwrap();
            let inaccessible = check();
            let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));
            if denied {
                assert_eq!(inaccessible.state, RomFsState::Inaccessible);
                assert!(inaccessible
                    .render()
                    .contains("filesystem state: inaccessible"));
            }
        }
    }

    #[test]
    fn a_stale_romfs_fatal_is_ignored_and_a_fresh_one_is_reported() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        let external = dir.path().join("merged-romfs");
        std::fs::create_dir_all(external.join("Game")).unwrap();
        std::fs::write(external.join("Game/data.bin"), b"data").unwrap();
        std::fs::write(
            run.join("emblemweave.ini"),
            format!("[fs]\nromfs = {}\n", external.display()),
        )
        .unwrap();
        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let stale = dir.path().join("weavecore_fatal.txt");
        std::fs::write(
            &stale,
            "STALE-ROMFS-ERROR: game/dump/romfs cannot be read\n",
        )
        .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_signal: Some(11),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now() - Duration::from_secs(5),
            exit_code: None,
            exit_signal: Some(11),
            adopted: false,
            first_frame_seen: true,
            ran_for: Duration::from_secs(30),
            log_from: 0,
            event_log: None,
            dump: None,
        };
        let stale_report = report_for(&inc, &verdict);
        assert_eq!(stale_report.crash_artifact, Some(false));
        let text = stale_report.render();
        assert!(!text.contains("STALE-ROMFS-ERROR"), "{text}");
        assert!(text.contains("predates this launch"), "{text}");
        assert!(text.contains("filesystem state: readable"), "{text}");
        assert!(
            text.contains(
                "the game reached gameplay in this run; the log has no RomFS startup failure"
            ),
            "{text}"
        );
        assert!(
            !text.contains("fresh weavecore_fatal.txt from this run reports a RomFS"),
            "{text}"
        );

        // A fatal file written by this run is preserved and its RomFS finding is shown.
        let fresh = run.join("weavecore_fatal.txt");
        std::fs::write(
            &fresh,
            "FRESH-INCOMPLETE-MARKER: the game's files are incomplete: the RomFS folder has too few files\n",
        )
        .unwrap();
        let fresh_report = report_for(&inc, &verdict);
        assert_eq!(fresh_report.crash_artifact, Some(true));
        let fresh_text = fresh_report.render();
        assert!(
            fresh_text.contains("FRESH-INCOMPLETE-MARKER"),
            "{fresh_text}"
        );
        assert!(!fresh_text.contains("STALE-ROMFS-ERROR"), "{fresh_text}");
        assert!(
            fresh_text.contains("filesystem state: incomplete"),
            "{fresh_text}"
        );
        assert!(
            fresh_text
                .contains("fresh weavecore_fatal.txt from this run reports incomplete game files"),
            "{fresh_text}"
        );
    }

    #[test]
    fn romfs_check_marks_an_engine_incomplete_count_and_redacts_the_home_path() {
        let dir = temp();
        let run = dir.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(
            run.join("emblemweave.ini"),
            "[fs]\nromfs = /home/example-romfs-user/romfs\n",
        )
        .unwrap();
        let log = "[1.0 I fs] RomFS image from /home/example-romfs-user/romfs: 200 files, 10 directories, 10 bytes of data, image size 10\n\
                   [2.0 E fs] the game's files are incomplete: the RomFS folder has 200 files, the complete RomFS of this version has 252686\n";
        let check = romfs_diagnostic(&run, Some(log), None, true, false);
        assert_eq!(check.state, RomFsState::Incomplete);
        let rendered = check.render();
        assert!(
            rendered.contains("filesystem state: incomplete"),
            "{rendered}"
        );
        assert!(
            rendered.contains("the engine mounted the folder before the file-count check"),
            "{rendered}"
        );

        let exe = dir.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = Config::default();
        let verdict = classify(&Evidence {
            exit_signal: Some(11),
            ..Evidence::default()
        });
        let inc = Incident {
            config: &cfg,
            exe: &exe,
            run_dir: &run,
            root: None,
            launched: SystemTime::now() - Duration::from_secs(1),
            exit_code: None,
            exit_signal: Some(11),
            adopted: false,
            first_frame_seen: true,
            ran_for: Duration::from_secs(1),
            log_from: 0,
            event_log: None,
            dump: None,
        };
        let text = report_for(&inc, &verdict).render();
        assert!(!text.contains("example-romfs-user"), "{text}");
        assert!(text.contains("/home/<user>/romfs"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    fn a_real_process_that_exits_with_an_error_is_offered_a_report() {
        // A genuine child process with a nonzero code, not a simulated one. It is
        // not a game crash, so the low-confidence wording is the expected one.
        let status = std::process::Command::new("cmd")
            .args(["/c", "exit", "7"])
            .status()
            .unwrap();
        let dir = temp();
        let out = record(
            &Evidence {
                exit_code: status.code(),
                ..Evidence::default()
            },
            dir.path(),
            |v| {
                let mut r = Report::new();
                r.verdict = Some(v.clone());
                r
            },
        );
        assert_eq!(out.verdict.outcome, Outcome::Unexpected);
        let path = out.written.unwrap().unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("exited with code 7"), "{text}");
        assert!(text.contains("confidence: low"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    fn the_launcher_can_see_its_own_process_is_alive() {
        assert!(pid_alive(std::process::id()));
    }

    #[cfg(windows)]
    #[test]
    fn a_process_is_placed_after_the_launch_that_started_it() {
        let now = SystemTime::now();
        assert!(process_started_after(
            std::process::id(),
            now - Duration::from_secs(60)
        ));
        assert!(!process_started_after(
            std::process::id(),
            now + Duration::from_secs(3600)
        ));
    }
}
