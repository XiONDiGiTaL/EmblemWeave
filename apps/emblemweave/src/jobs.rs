//! Background work: data detection, module decoding, the recompilation
//! pipeline and boot runs.
//!
//! Each job runs on its own thread and reports through a shared [`Progress`]:
//! named stages with their status and timing, a current message, a log, and a
//! result. The interface reads that state every frame and never waits on a
//! job. Cancellation is a flag the job checks between units of work (and, for
//! a boot, inside the dispatch loop), so it stops at a safe point.

use crate::config::Config;
use crate::gamedata::{self, GameData};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageStatus {
    Pending,
    Active,
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone)]
pub struct Stage {
    pub name: &'static str,
    pub status: StageStatus,
    pub detail: String,
    pub started: Option<Instant>,
    pub elapsed: Option<Duration>,
}

/// What a finished pipeline measured, for the overview and diagnostics.
#[derive(Debug, Clone, Default)]
pub struct PipelineSummary {
    pub report: Option<ew_lift::LiftReport>,
    pub output: Option<PathBuf>,
    pub compiled: Option<bool>,
    pub verified: Option<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub enum JobResult {
    Detected(Box<GameData>),
    Decoded(PathBuf),
    Pipeline(Box<PipelineSummary>),
    Boot(Box<ew_boot::BootReport>, u128),
    /// The engine built the game; the run folder holding emblemweave.ini.
    Engine(PathBuf),
    /// Game Setup's folder check: the overlay written for a packed package, when one was needed.
    Repaired(Option<PathBuf>),
    /// The first start's preparation finished; the number of shader blocks in the cache.
    Shaders(usize),
    /// The one-click shader repair finished: the blocks the dump has, those the cache lacked,
    /// and those still missing.
    ShaderRepair {
        expected: usize,
        missing_before: usize,
        missing_after: usize,
    },
    /// The optional D3D11VA movie runtime was downloaded and installed.
    VideoRuntime(PathBuf),
    /// Official vendor upscaler and frame-generation files were installed.
    Upscalers {
        vendor: crate::upscalers::Vendor,
        release: usize,
        dir: PathBuf,
        installed: usize,
        /// Verified files of another release removed by a package switch.
        pruned: usize,
    },
    /// The carried build toolchain's damaged pieces were fetched again.
    Toolchain,
}

#[derive(Debug, Default)]
pub struct Progress {
    pub stages: Vec<Stage>,
    pub message: String,
    pub log: Vec<String>,
    pub finished: bool,
    pub failed: Option<String>,
    pub result: Option<JobResult>,
    /// The file this job's log is written to, when one could be opened.
    pub log_file: Option<PathBuf>,
    /// Bytes copied and bytes to copy, while a package is being unpacked.
    pub copied: u64,
    pub total: u64,
    /// How far the running stage is, 0.0..=1.0, when the step prints a counter
    /// (`[123/206]` from Ninja). A stage that says nothing leaves it at zero and
    /// the estimate falls back to the finished stages' times.
    pub fraction: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Detect,
    Decode,
    Pipeline,
    Boot,
    Engine,
    /// The one-click check on Game Setup: reads the package and writes the files it cannot serve in place.
    Repair,
    /// The first start on a fresh install: the uncompressed `main`, then the shader cache.
    Shaders,
    /// The repair offered after a run whose log said draws had no translated shader: translate
    /// only the blocks the cache lacks.
    ShaderRepair,
    /// Downloads and verifies the optional FFmpeg/D3D11VA movie runtime.
    VideoRuntime,
    /// Downloads and verifies one release of a vendor's upscaler or
    /// frame-generation DLLs. `release` indexes `vendor.releases()`.
    Upscalers {
        vendor: crate::upscalers::Vendor,
        release: usize,
    },
    /// Re-fetches the carried build-tool pieces an antivirus quarantine partly removed.
    Toolchain,
}

impl JobKind {
    pub fn title(self) -> &'static str {
        match self {
            JobKind::Detect => "Checking game data",
            JobKind::Decode => "Decoding the main module",
            JobKind::Pipeline => "Recompilation pipeline",
            JobKind::Boot => "Running the game",
            JobKind::Engine => "Building the game",
            JobKind::Repair => "Checking the game folder",
            JobKind::Shaders => "Preparing the game for its first start",
            JobKind::ShaderRepair => "Translating the missing shaders",
            JobKind::VideoRuntime => "Installing the D3D11VA runtime",
            JobKind::Upscalers { vendor, .. } => match vendor {
                crate::upscalers::Vendor::Fsr => "Installing FSR files",
                crate::upscalers::Vendor::Dlss | crate::upscalers::Vendor::DlssFg => {
                    "Installing DLSS files"
                }
                crate::upscalers::Vendor::Xess => "Installing XeSS files",
            },
            JobKind::Toolchain => "Repairing the build tools",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            JobKind::Detect => "detect",
            JobKind::Decode => "decode",
            JobKind::Pipeline => "pipeline",
            JobKind::Boot => "boot",
            JobKind::Engine => "engine",
            JobKind::Repair => "repair",
            JobKind::Shaders => "shaders",
            JobKind::ShaderRepair => "shader-repair",
            JobKind::VideoRuntime => "video-runtime",
            JobKind::Upscalers { vendor, .. } => match vendor {
                crate::upscalers::Vendor::Fsr => "upscaler-fsr",
                crate::upscalers::Vendor::Dlss | crate::upscalers::Vendor::DlssFg => {
                    "upscaler-streamline"
                }
                crate::upscalers::Vendor::Xess => "upscaler-xess",
            },
            JobKind::Toolchain => "toolchain",
        }
    }
}

/// A running time the way a person reads it: `42s`, `3m 07s`, `1h 02m`.
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    }
}

/// How long is left, in the coarse words a file copy uses: `about 4 min`.
/// Seconds would claim a precision the stages cannot support.
pub fn short_eta(d: Duration) -> String {
    let s = d.as_secs();
    if s < 45 {
        "under a minute".to_string()
    } else if s < 90 {
        "about a minute".to_string()
    } else if s < 3600 {
        format!("about {} min", (s + 30) / 60)
    } else {
        format!("about {}h {:02}m", s / 3600, (s % 3600) / 60)
    }
}

/// Time left in a job. The finished stages give a mean, a running stage that
/// reports its own counter replaces that mean while it has one, and every stage
/// still ahead gets the mean. `None` until two stages are done: the first stages
/// are the quick ones, and their mean would promise a finish the compiler stage
/// blows past.
pub fn eta(stages: &[Stage], fraction: f32) -> Option<Duration> {
    let done: Vec<Duration> = stages
        .iter()
        .filter(|s| matches!(s.status, StageStatus::Done | StageStatus::Failed))
        .filter_map(|s| s.elapsed)
        .collect();
    if done.len() < 2 {
        return None;
    }
    let pending = stages
        .iter()
        .filter(|s| s.status == StageStatus::Pending)
        .count();
    let mean = done.iter().sum::<Duration>().div_f64(done.len() as f64);
    let mut left = mean * pending as u32;
    if let Some(running) = stages
        .iter()
        .find(|s| s.status == StageStatus::Active)
        .and_then(|s| s.started)
        .map(|t| t.elapsed())
    {
        left += if (0.02..1.0).contains(&fraction) {
            // The step's own counter is better than any mean: project it forward.
            let total = running.as_secs_f64() / fraction as f64;
            Duration::from_secs_f64((total - running.as_secs_f64()).max(0.0))
        } else {
            mean.saturating_sub(running)
        };
    }
    (!left.is_zero()).then_some(left)
}

/// `%APPDATA%\EmblemWeave\logs`, where every task writes what it did. When the
/// settings folder cannot be found the system temp folder is used instead, so a
/// failed build always leaves a file to read.
pub fn log_dir() -> Option<PathBuf> {
    let base = Config::dir().unwrap_or_else(|| std::env::temp_dir().join("EmblemWeave"));
    Some(base.join("logs"))
}

/// Append one line to the launcher's own log, `%APPDATA%\EmblemWeave\logs\launcher.log`. Unlike a toast, this line is
/// still there when a reporter copies the log into an issue.
pub fn launcher_log(line: impl AsRef<str>) {
    let dir = log_dir().unwrap_or_else(std::env::temp_dir);
    append_launcher_line(&dir, line.as_ref());
}

fn append_launcher_line(dir: &Path, line: &str) {
    let _ = std::fs::create_dir_all(dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("launcher.log"))
    {
        let _ = writeln!(file, "{line}");
    }
}

/// The newest engine log, the one the last build wrote. `--verify-log` reads it
/// when it is given no path; the diagnostics export quotes it.
pub fn newest_log() -> Option<std::path::PathBuf> {
    let dir = log_dir()?;
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter_map(|e| {
            e.metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .map(|t| (t, e.path()))
        })
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

/// A UTC stamp for the file name: `2026-11-14 18.42.07`.
fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rem) = (secs / 86400, secs % 86400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Civil date from days since the epoch.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 {
        yoe + era * 400 + 1
    } else {
        yoe + era * 400
    };
    format!("{y:04}-{mo:02}-{d:02} {h:02}.{m:02}.{s:02}")
}

/// Open a fresh log file for one job, with what a bug report needs first.
pub(crate) fn open_log(dir: &Path, kind: JobKind) -> std::io::Result<(PathBuf, std::fs::File)> {
    std::fs::create_dir_all(dir)?;
    let mut path = dir.join(format!("{}-{}.log", kind.slug(), stamp()));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{}-{} ({}).log", kind.slug(), stamp(), n));
        n += 1;
    }
    let mut f = std::fs::File::create(&path)?;
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    writeln!(
        f,
        "EmblemWeave {} ({})",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV")
    )?;
    writeln!(f, "{}: {} UTC", kind.title(), stamp())?;
    writeln!(f, "os: {} {}", std::env::consts::OS, std::env::consts::ARCH)?;
    writeln!(f, "exe: {exe}")?;
    writeln!(f, "cwd: {cwd}")?;
    writeln!(f, "args: {}", args.join(" "))?;
    writeln!(f)?;
    Ok((path, f))
}

pub struct Job {
    pub kind: JobKind,
    pub started: Instant,
    pub progress: Arc<Mutex<Progress>>,
    pub cancel: Arc<AtomicBool>,
    /// Guest instructions executed, for a boot job.
    pub steps: Arc<AtomicU64>,
    pub handle: Option<std::thread::JoinHandle<()>>,
}

impl Job {
    pub fn snapshot<R>(&self, f: impl FnOnce(&Progress) -> R) -> R {
        let p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        f(&p)
    }

    pub fn finished(&self) -> bool {
        self.snapshot(|p| p.finished)
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The job's side of the shared state.
#[derive(Clone)]
pub struct Ctx {
    progress: Arc<Mutex<Progress>>,
    pub cancel: Arc<AtomicBool>,
    pub steps: Arc<AtomicU64>,
    /// The job's log file, when one could be created.
    file: Arc<Mutex<Option<std::fs::File>>>,
    /// A job run from the command line has no window to show its work in, so every log line
    /// and stage result also goes to stdout.
    console: bool,
}

impl Ctx {
    fn with<R>(&self, f: impl FnOnce(&mut Progress) -> R) -> R {
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut p)
    }
    pub fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    /// A copy of the progress state, for a console reporter running beside the job.
    pub fn snapshot<R>(&self, f: impl FnOnce(&Progress) -> R) -> R {
        self.with(|p| f(p))
    }
    /// Append one line to the job's log file. The file is the record that
    /// survives the window, so it is written before the interface copies.
    fn write(&self, line: &str) {
        if let Ok(mut f) = self.file.lock() {
            if let Some(file) = f.as_mut() {
                let _ = writeln!(file, "{line}");
                let _ = file.flush();
            }
        }
    }
    pub fn log(&self, line: impl Into<String>) {
        let line = line.into();
        self.write(&line);
        if self.console {
            println!("{line}");
        }
        self.with(|p| {
            p.message = line.clone();
            // The activity panel shows the running step's latest output, so a long compile reads as work rather
            // than a label that has not changed since the stage started.
            if let Some(s) = p
                .stages
                .iter_mut()
                .find(|s| s.status == StageStatus::Active)
            {
                s.detail = line.clone();
            }
            p.log.push(line);
        });
    }
    /// Report a byte count without a log line: unpacking copies a quarter of
    /// a million files, and the log records stages, not every block.
    pub fn bytes(&self, done: u64, total: u64) {
        self.with(|p| {
            p.copied = done;
            p.total = total;
            p.message = format!(
                "Unpacking the package: {} of {} copied",
                crate::fmt_size(done),
                crate::fmt_size(total)
            );
        });
    }
    /// Download progress uses the same byte counters, but says what is arriving
    /// instead of pretending the package is being unpacked.
    pub fn download(&self, done: u64, total: u64) {
        self.download_named("the D3D11VA runtime", done, total);
    }

    /// Download progress with a caller-selected name for the transfer.
    pub fn download_named(&self, label: &str, done: u64, total: u64) {
        self.with(|p| {
            p.copied = done;
            p.total = total;
            p.fraction = if total == 0 {
                0.0
            } else {
                (done as f32 / total as f32).clamp(0.0, 1.0)
            };
            p.message = format!(
                "Downloading {label}: {} of {}",
                crate::fmt_size(done),
                crate::fmt_size(total)
            );
        });
    }
    /// How far the running step is, when it prints a counter like Ninja's
    /// `[123/206]`; the status strip and the time-left estimate read it.
    pub fn fraction(&self, fraction: f32) {
        self.with(|p| p.fraction = fraction.clamp(0.0, 1.0));
    }
    /// Update the status line and its fraction without adding a log line per download tick.
    pub fn progress(&self, fraction: f32, message: impl Into<String>) {
        self.with(|p| {
            p.fraction = fraction.clamp(0.0, 1.0);
            p.message = message.into();
        });
    }
    pub fn start(&self, i: usize) {
        self.with(|p| {
            if let Some(s) = p.stages.get_mut(i) {
                s.status = StageStatus::Active;
                s.started = Some(Instant::now());
                s.detail.clear();
                p.fraction = 0.0;
                p.message = format!("{}...", s.name);
            }
        });
    }
    pub fn end(&self, i: usize, status: StageStatus, detail: impl Into<String>) {
        let detail = detail.into();
        self.write(&format!("({status:?}) {detail}"));
        if self.console {
            println!("[{status:?}] {detail}");
        }
        self.with(|p| {
            if let Some(s) = p.stages.get_mut(i) {
                s.status = status;
                s.elapsed = s.started.map(|t| t.elapsed());
                s.detail = detail.clone();
            }
            p.fraction = 0.0;
            p.log.push(format!("{:?}: {}", status, detail));
        });
    }

    /// Completed and failed stages so far. An `Active` stage is the one that was
    /// running when a job failed; `finish` has not marked it yet when the
    /// structured failure event is built, so count it as failed here.
    pub fn stage_summary(&self) -> (usize, usize) {
        self.with(|p| {
            let mut completed = 0;
            let mut failed = 0;
            for stage in &p.stages {
                match stage.status {
                    StageStatus::Done | StageStatus::Skipped => completed += 1,
                    StageStatus::Failed | StageStatus::Active => failed += 1,
                    StageStatus::Pending => {}
                }
            }
            (completed, failed)
        })
    }
    fn finish(&self, result: Result<JobResult, String>) {
        if let Err(e) = &result {
            self.write(&format!("failed: {e}"));
        }
        self.with(|p| {
            for s in p
                .stages
                .iter_mut()
                .filter(|s| s.status == StageStatus::Pending)
            {
                s.status = StageStatus::Skipped;
            }
            match result {
                Ok(r) => p.result = Some(r),
                Err(e) => {
                    p.log.push(format!("failed: {e}"));
                    p.failed = Some(e);
                }
            }
            p.finished = true;
        });
    }
}

/// A context for a job that runs on the command line instead of in a thread: the same stages
/// the window shows, no log file of its own, and every line goes to stdout too.
pub fn console(stages: &[&'static str]) -> Ctx {
    let progress = Arc::new(Mutex::new(Progress {
        stages: stages
            .iter()
            .map(|&name| Stage {
                name,
                status: StageStatus::Pending,
                detail: String::new(),
                started: None,
                elapsed: None,
            })
            .collect(),
        ..Default::default()
    }));
    Ctx {
        progress,
        cancel: Arc::new(AtomicBool::new(false)),
        steps: Arc::new(AtomicU64::new(0)),
        file: Arc::new(Mutex::new(None)),
        console: true,
    }
}

pub(crate) fn spawn(
    kind: JobKind,
    stages: &[&'static str],
    work: impl FnOnce(&Ctx) -> Result<JobResult, String> + Send + 'static,
) -> Job {
    let progress = Arc::new(Mutex::new(Progress {
        stages: stages
            .iter()
            .map(|&name| Stage {
                name,
                status: StageStatus::Pending,
                detail: String::new(),
                started: None,
                elapsed: None,
            })
            .collect(),
        ..Default::default()
    }));
    let (log_path, log) = match log_dir().map(|d| open_log(&d, kind)) {
        Some(Ok((path, file))) => (Some(path), Some(file)),
        _ => (None, None),
    };
    progress.lock().unwrap_or_else(|e| e.into_inner()).log_file = log_path;
    let ctx = Ctx {
        progress: progress.clone(),
        cancel: Arc::new(AtomicBool::new(false)),
        steps: Arc::new(AtomicU64::new(0)),
        file: Arc::new(Mutex::new(log)),
        console: false,
    };
    let job = Job {
        kind,
        started: Instant::now(),
        progress,
        cancel: ctx.cancel.clone(),
        steps: ctx.steps.clone(),
        handle: None,
    };
    let thread_ctx = ctx.clone();
    let handle = std::thread::Builder::new()
        .name(format!("ew-{kind:?}"))
        // Recovery and the dispatcher recurse; give them room.
        .stack_size(64 << 20)
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&thread_ctx)));
            let r = r.unwrap_or_else(|panic| {
                let what = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "unknown panic".into());
                Err(format!("internal error: {what}"))
            });
            thread_ctx.finish(r);
        })
        .ok();
    Job { handle, ..job }
}

// ---- detection ---------------------------------------------------------------

pub fn detect(config: &Config) -> Job {
    let paths = config.paths.clone();
    spawn(
        JobKind::Detect,
        &["Locate and validate game data"],
        move |ctx| {
            ctx.start(0);
            let c = ctx.clone();
            let stop = ctx.cancel.clone();
            let g = gamedata::detect_with(&paths, &mut |done, total| c.bytes(done, total), &|| {
                stop.load(Ordering::Relaxed)
            });
            ctx.end(0, StageStatus::Done, format!("{} checks", g.checks.len()));
            #[cfg(target_os = "linux")]
            if ctx.canceled() {
                return Err("canceled by the user".into());
            }
            Ok(JobResult::Detected(Box::new(g)))
        },
    )
}

/// The preparation a fresh install needs before its first start: the uncompressed `main` the
/// engine reads and the SPIR-V cache it draws with, both made from the user's own dump.
pub fn prepare_shaders(config: &Config) -> Job {
    let config = config.clone();
    spawn(
        JobKind::Shaders,
        &crate::engine::PREPARE_STAGES,
        move |ctx| crate::engine::prepare_play(ctx, &config),
    )
}

/// Translate only the shader blocks the cache lacks, then leave the game ready to start again.
pub fn repair_shaders(config: &Config) -> Job {
    let config = config.clone();
    spawn(
        JobKind::ShaderRepair,
        &crate::engine::REPAIR_SHADER_STAGES,
        move |ctx| crate::engine::repair_shaders(ctx, &config),
    )
}

// ---- decoding ------------------------------------------------------------------

/// The ZBIC decoder is a development bridge: a small script run out of
/// process by a Python that has the `zbic` package. It is compiled into the
/// launcher, so a release download with no `tools` folder beside it still
/// decodes, and it is written into the work folder before it runs.
const ZBIC_BRIDGE: &str = include_str!("../../../tools/zbic_extract.py");

/// A Python to run the bridge with: the engine checkout's own environment
/// first (that is usually where `zbic` was installed), then the one on PATH.
/// The interpreter that runs the bridge: the engine's own virtual environment when it has one, otherwise `py -3`,
/// otherwise `python`. The answer is a whole command because `py` needs its `-3`, and a candidate only counts when it
/// says which version it is: the Microsoft Store alias named `python` prints nothing and opens the Store instead, which
/// is the silent decode failure in issue #11.
fn interpreter() -> Vec<String> {
    // The venv the documented setup creates carries the lifter's dependencies (lz4,
    // capstone, zbic). Windows puts the interpreter in Scripts\python.exe and Linux in
    // bin/python, so both layouts are tried before a system Python, which usually has
    // none of them.
    let mut candidates: Vec<Vec<String>> = Vec::new();
    if let Some(root) = crate::engine::root() {
        for rel in [
            ["tools", ".venv", "Scripts", "python.exe"],
            ["tools", ".venv", "bin", "python"],
            ["recomp", ".venv", "bin", "python"],
        ] {
            let p = rel.iter().fold(root.clone(), |acc, part| acc.join(part));
            if p.is_file() {
                candidates.push(vec![p.to_string_lossy().into_owned()]);
            }
        }
    }
    candidates.push(vec!["py".into(), "-3".into()]);
    candidates.push(vec!["python".into()]);
    candidates.push(vec!["python3".into()]);
    for c in &candidates {
        let mut cmd = std::process::Command::new(&c[0]);
        cmd.args(&c[1..])
            .arg("--version")
            .stdin(std::process::Stdio::null());
        hidden(&mut cmd);
        if let Ok(out) = cmd.output() {
            let said = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            if said.contains("Python 3") {
                return c.clone();
            }
        }
    }
    vec!["python".into()]
}

/// Write the bridge into `dir` (the work folder's `tools`) and return its path.
fn write_bridge(dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let script = dir.join("zbic_extract.py");
    if std::fs::read_to_string(&script).ok().as_deref() != Some(ZBIC_BRIDGE) {
        std::fs::write(&script, ZBIC_BRIDGE)
            .map_err(|e| format!("writing {}: {e}", script.display()))?;
    }
    Ok(script)
}

/// Write the decode bridge into the work folder's `tools` folder.
fn bridge() -> Result<PathBuf, String> {
    let dir = Config::work_dir()
        .ok_or(crate::platform::NO_DATA_DIR)?
        .join("tools");
    write_bridge(&dir)
}

/// The folder where the launcher installs the decoded main segments.
pub fn decoded_output_dir() -> Option<PathBuf> {
    Some(
        Config::work_dir()?
            .join("decoded")
            .join(gamedata::MAIN_MODULE),
    )
}

/// Where Decode main module writes, for the interface's help text.
pub fn decoded_output_display() -> String {
    decoded_output_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "the launcher's work folder".into())
}

fn has_entries(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// Whether decoded files already sit in the launcher's output folder. Decode
/// asks for confirmation before it replaces them.
pub fn decoded_output_exists() -> bool {
    decoded_output_dir().is_some_and(|dir| has_entries(&dir))
}

fn remove_path(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// The sizes the `main` module header declares for the three decoded files.
fn expected_segments(exefs: &Path) -> Result<[(&'static str, u64); 3], String> {
    let scan = ew_format::ExeFs::scan_dir(exefs)
        .map_err(|e| format!("reading ExeFS {}: {e:#}", exefs.display()))?;
    let main = scan.find(gamedata::MAIN_MODULE).ok_or_else(|| {
        format!(
            "no `{}` module in {}",
            gamedata::MAIN_MODULE,
            exefs.display()
        )
    })?;
    Ok([
        ("text", main.text_size as u64),
        ("rodata", main.rodata_size as u64),
        ("data", main.data_size as u64),
    ])
}

/// Check the three decoded files on disk against the sizes the header declares.
fn validate_decoded_segments(
    dir: &Path,
    expected: &[(&'static str, u64); 3],
) -> Result<(), String> {
    let mut bad = Vec::new();
    for (name, declared) in expected {
        let path = dir.join(format!("{name}.bin"));
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() == *declared => {}
            Ok(meta) if meta.is_file() => bad.push(format!(
                "{name}.bin is {} bytes, header declares {declared}",
                meta.len()
            )),
            Ok(_) => bad.push(format!("{}.bin is not a file", name)),
            Err(e) => bad.push(format!("{name}.bin: {e}")),
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "decoded segment validation failed: {}",
            bad.join("; ")
        ))
    }
}

/// Move validated staged segments into place. An old folder is renamed aside
/// first and put back if the replacement fails, so a failed decode cannot
/// leave the player with missing or partial segments.
fn install_decoded_dir(staged: &Path, out: &Path, final_dir: &Path) -> Result<(), String> {
    let backup = out.join(format!(".main-old-{}", std::process::id()));
    remove_path(&backup);
    let had_old = final_dir.exists();
    if had_old {
        std::fs::rename(final_dir, &backup).map_err(|e| {
            format!(
                "moving existing decoded segments aside from {}: {e}",
                final_dir.display()
            )
        })?;
    }
    match std::fs::rename(staged, final_dir) {
        Ok(()) => {
            if had_old {
                remove_path(&backup);
            }
            Ok(())
        }
        Err(e) => {
            if had_old {
                let _ = std::fs::rename(&backup, final_dir);
            }
            Err(format!(
                "installing decoded segments in {}: {e}",
                final_dir.display()
            ))
        }
    }
}

/// Dependency instructions. The launcher prepares its own Python and ZBIC environment, so this only points at the
/// automatic recovery step and the log; it never asks the player to install Python, pip or `zbic` by hand.
fn decode_dependency_hint() -> &'static str {
    "The launcher prepares its own Python and ZBIC environment automatically. Check the network connection, then press Decode main module again. Details are in the dependency log (logs/dependencies.log)."
}

/// The interpreter that runs the decode bridge, from the launcher-managed provisioner (which reuses an existing valid
/// environment, or creates and verifies one from packaged or pinned verified wheels).
fn decode_interpreter(ctx: &Ctx) -> Result<Vec<String>, String> {
    crate::provision::ensure_decode_python(ctx)
        .map(|python| vec![python.to_string_lossy().into_owned()])
}

pub fn decode(exefs: PathBuf, replace: bool) -> Job {
    spawn(
        JobKind::Decode,
        &[
            "Prepare the ZBIC decoder",
            "Decode text, rodata and data",
            "Check sizes",
        ],
        move |ctx| {
            ctx.start(0);
            let script = bridge()?;
            let python = match decode_interpreter(&ctx) {
                Ok(python) => python,
                Err(e) => {
                    ctx.end(
                        0,
                        StageStatus::Failed,
                        "the ZBIC decoder environment could not be prepared",
                    );
                    return Err(e);
                }
            };
            ctx.end(
                0,
                StageStatus::Done,
                format!("{} with {}", script.display(), python.join(" ")),
            );

            ctx.start(1);
            let expected = match expected_segments(&exefs) {
                Ok(expected) => expected,
                Err(e) => {
                    ctx.end(1, StageStatus::Failed, "the main module could not be read");
                    return Err(e);
                }
            };
            let out = Config::work_dir()
                .ok_or(crate::platform::NO_DATA_DIR)?
                .join("decoded");
            let staging = Config::work_dir()
                .ok_or(crate::platform::NO_DATA_DIR)?
                .join(format!("decoded-staging-{}", std::process::id()));
            remove_path(&staging);
            if let Err(e) =
                std::fs::create_dir_all(&staging).and_then(|_| std::fs::create_dir_all(&out))
            {
                ctx.end(1, StageStatus::Failed, "the work folder cannot be written");
                return Err(format!("creating decoded staging folders: {e}"));
            }
            let mut decode = std::process::Command::new(&python[0]);
            let output = match hidden(&mut decode)
                .args(&python[1..])
                .arg("-I")
                .arg(&script)
                .arg(&exefs)
                .arg(&staging)
                .arg(gamedata::MAIN_MODULE)
                .output()
            {
                Ok(output) => output,
                Err(e) => {
                    remove_path(&staging);
                    ctx.end(1, StageStatus::Failed, "the decoder could not start");
                    return Err(format!(
                        "starting {}: {e}. {}",
                        python.join(" "),
                        decode_dependency_hint()
                    ));
                }
            };
            let text = String::from_utf8_lossy(&output.stdout).into_owned()
                + &String::from_utf8_lossy(&output.stderr);
            for line in text.lines() {
                ctx.log(line.to_string());
            }
            if !output.status.success() {
                remove_path(&staging);
                ctx.end(
                    1,
                    StageStatus::Failed,
                    "the bridge reported an error (see the log)",
                );
                if text.contains("zbic") {
                    return Err(format!(
                        "the decoder could not use the `zbic` package. {}",
                        decode_dependency_hint()
                    ));
                }
                return Err("decoding failed; the log has the bridge's own message".into());
            }
            ctx.end(1, StageStatus::Done, "segments decoded into staging");

            ctx.start(2);
            let staged_main = staging.join(gamedata::MAIN_MODULE);
            if let Err(e) = validate_decoded_segments(&staged_main, &expected) {
                remove_path(&staging);
                ctx.log(e.clone());
                ctx.end(
                    2,
                    StageStatus::Failed,
                    "a decoded segment is missing or does not match the module header",
                );
                return Err(e);
            }
            let final_dir = out.join(gamedata::MAIN_MODULE);
            if has_entries(&final_dir) && !replace {
                remove_path(&staging);
                ctx.end(
                    2,
                    StageStatus::Failed,
                    "existing decoded files were not replaced",
                );
                return Err(format!(
                    "decoded segments already exist in {}; confirm replacement before decoding again",
                    final_dir.display()
                ));
            }
            if let Err(e) = install_decoded_dir(&staged_main, &out, &final_dir) {
                remove_path(&staging);
                ctx.end(
                    2,
                    StageStatus::Failed,
                    "the decoded segments could not be installed",
                );
                return Err(e);
            }
            remove_path(&staging);
            ctx.end(
                2,
                StageStatus::Done,
                "every segment matches its declared size",
            );
            Ok(JobResult::Decoded(final_dir))
        },
    )
}

// ---- recompilation pipeline -----------------------------------------------------

pub const PIPELINE_STAGES: [&str; 9] = [
    "Parse executable",
    "Segment decompression",
    "Instruction decoding",
    "Function recovery",
    "Control-flow analysis",
    "C code generation",
    "Native compilation",
    "Verification",
    "Runtime preparation",
];

/// A C compiler for the emitted code: zig's bundled clang through the Python
/// wheel, `zig` on the PATH, or LLVM's clang. Each is run once to see that it
/// answers: a name on the PATH is not a working compiler.
/// Folders a C compiler is installed into on Windows: the ones the build steps get on their PATH, LLVM's two default homes, and
/// the clang that Visual Studio's C++ workload can install. LLVM is not usually on the PATH of the running process, which is why
/// asking for a bare `clang` found nothing on a PC that had it (issue 10).
fn cc_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = crate::toolchain::path_dirs(&crate::engine::tool_path());
    for root in crate::toolchain::program_files_roots() {
        dirs.push(root.join("LLVM").join("bin"));
    }
    dirs.extend(vs_cc_dirs(
        crate::player_build::player_mode(),
        visual_studio_cc_dirs,
    ));
    dirs
}

/// A release install is a player build: it has no developer toolchain and its compiler search must not walk
/// Visual Studio's folders. `scan` enumerates the LLVM folders inside Visual Studio installs.
fn vs_cc_dirs(player: bool, scan: impl FnOnce() -> Vec<PathBuf>) -> Vec<PathBuf> {
    if player {
        Vec::new()
    } else {
        scan()
    }
}

fn visual_studio_cc_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in crate::toolchain::program_files_roots() {
        let Ok(editions) = std::fs::read_dir(root.join("Microsoft Visual Studio")) else {
            continue;
        };
        for edition in editions.flatten() {
            let Ok(years) = std::fs::read_dir(edition.path()) else {
                continue;
            };
            for year in years.flatten() {
                let bin = year
                    .path()
                    .join("VC")
                    .join("Tools")
                    .join("Llvm")
                    .join("x64")
                    .join("bin");
                if bin.is_dir() {
                    dirs.push(bin);
                }
            }
        }
    }
    dirs
}

/// The command that compiles C for the recompiler, for the Requirements page.
pub fn cc_command() -> Option<Vec<String>> {
    find_cc()
}

/// Run a child without giving it a console window. The launcher is a GUI program, so a console child started without this
/// flag gets a window of its own: the compile stage starts one compiler per shard and the verification stages compile and
/// run more, which on a large dump opened hundreds of blank windows and kept them open after the launcher closed (issue
/// #23). Every spawn in this file goes through here or sets the flag itself.
fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

fn find_cc() -> Option<Vec<String>> {
    let works = |program: &str, args: &[&str]| {
        let mut cmd = std::process::Command::new(program);
        cmd.args(args)
            .env("PATH", crate::engine::tool_path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        hidden(&mut cmd)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    let mut pythons: Vec<Vec<String>> = vec![interpreter()];
    pythons.push(vec!["python".into()]);
    pythons.push(vec!["py".into(), "-3".into()]);
    for py in pythons {
        let mut args: Vec<String> = py[1..].to_vec();
        args.extend(["-m".into(), "ziglang".into(), "version".into()]);
        let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        if works(&py[0], &refs) {
            let mut cc = py.clone();
            cc.extend(["-m".into(), "ziglang".into(), "cc".into()]);
            return Some(cc);
        }
    }
    // A compiler that is installed but not on PATH, in the order the build trusts: zig, then clang.
    for dir in cc_dirs() {
        let zig = dir.join("zig.exe");
        if zig.is_file() {
            let zig = zig.to_string_lossy().into_owned();
            if works(&zig, &["version"]) {
                return Some(vec![zig, "cc".into()]);
            }
        }
        let clang = dir.join("clang.exe");
        if clang.is_file() {
            let clang = clang.to_string_lossy().into_owned();
            if works(&clang, &["--version"]) {
                return Some(vec![clang]);
            }
        }
    }
    if works("zig", &["version"]) {
        return Some(vec!["zig".into(), "cc".into()]);
    }
    works("clang", &["--version"]).then(|| vec!["clang".to_string()])
}

pub fn pipeline(game: GameData, limit: usize) -> Job {
    spawn(JobKind::Pipeline, &PIPELINE_STAGES, move |ctx| {
        let mut summary = PipelineSummary::default();
        let check = |ctx: &Ctx| {
            if ctx.canceled() {
                Err("canceled by the user".to_string())
            } else {
                Ok(())
            }
        };

        ctx.start(0);
        let main = game
            .modules
            .as_ref()
            .and_then(|e| e.find(gamedata::MAIN_MODULE))
            .cloned();
        let Some(main) = main else {
            ctx.end(0, StageStatus::Failed, "no ExeFS with a `main` module");
            return Err("set the game folder on Game Setup first".into());
        };
        ctx.end(
            0,
            StageStatus::Done,
            format!(
                "`{}`: text {} bytes, rodata {}, data {}",
                main.module_name, main.text_size, main.rodata_size, main.data_size
            ),
        );
        check(ctx)?;

        ctx.start(1);
        let Some(dir) = game
            .decoded
            .clone()
            .filter(|_| game.segments.iter().all(|s| s.ok()))
        else {
            ctx.end(
                1,
                StageStatus::Failed,
                "decode the module on Game Setup first",
            );
            return Err("the main module is not decoded".into());
        };
        let module = ew_boot::Module::from_dir(&dir).map_err(|e| format!("{e:#}"))?;
        ctx.end(
            1,
            StageStatus::Done,
            format!("{} verified against the header", dir.display()),
        );
        check(ctx)?;

        ctx.start(2);
        let segments: Vec<(u64, &[u8])> = vec![
            (module.rodata_addr, &module.rodata),
            (module.data_addr, &module.data),
        ];
        let opts = ew_lift::LiftOptions {
            module: "app".into(),
            max_functions: limit,
            max_insns: 4096,
            ..Default::default()
        };
        let (report, funcs) = ew_lift::lift_text_in(&module.text, &segments, &opts);
        ctx.end(
            2,
            StageStatus::Done,
            format!(
                "{:.2}% of {} instruction words decode ({} unsupported)",
                report.decode_coverage * 100.0,
                report.text_words - report.padding_words,
                report.unsupported_words
            ),
        );
        ctx.start(3);
        ctx.end(
            3,
            StageStatus::Done,
            format!(
                "{} functions recovered, {} complete",
                report.lifted_functions, report.complete_functions
            ),
        );
        ctx.start(4);
        ctx.end(
            4,
            StageStatus::Done,
            format!(
                "{} blocks, {} jump tables ({} targets), {} indirect edges left for run time",
                report.blocks_lifted,
                report.jump_tables,
                report.jump_table_targets,
                report.unresolved_edges
            ),
        );
        check(ctx)?;

        ctx.start(5);
        let out = Config::work_dir()
            .ok_or(crate::platform::NO_DATA_DIR)?
            .join("lift");
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        // Shards of a few hundred functions compile in parallel and fail
        // independently, where one translation unit of the whole lift takes
        // minutes on a single core.
        for old in std::fs::read_dir(&out)
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let name = old.file_name().to_string_lossy().into_owned();
            if name.starts_with("app_lift") && (name.ends_with(".c") || name.ends_with(".o")) {
                let _ = std::fs::remove_file(old.path());
            }
        }
        std::fs::write(out.join("ew_aarch64.h"), ew_lift::RUNTIME_HEADER)
            .map_err(|e| e.to_string())?;
        std::fs::write(out.join("ew_dispatch.h"), ew_lift::dispatch_header())
            .map_err(|e| e.to_string())?;
        let mut shards = Vec::new();
        let mut bytes = 0usize;
        for (i, chunk) in balanced_shards(&funcs).into_iter().enumerate() {
            let c = ew_lift::emit_module(&format!("app_{i:03}"), chunk);
            bytes += c.len();
            let path = out.join(format!("app_lift_{i:03}.c"));
            std::fs::write(&path, &c).map_err(|e| e.to_string())?;
            shards.push(path);
            check(ctx)?;
        }
        ctx.end(
            5,
            StageStatus::Done,
            format!(
                "{} MiB of C in {} shards, {}",
                bytes >> 20,
                shards.len(),
                out.display()
            ),
        );
        summary.output = Some(out.clone());
        check(ctx)?;

        ctx.start(6);
        let cc = find_cc();
        match &cc {
            None => ctx.end(
                6,
                StageStatus::Skipped,
                "no C compiler found: install Visual Studio Build Tools with the C++ workload (or LLVM's clang, or zig via `uv pip install --python tools\\.venv ziglang`), then run the pipeline again",
            ),
            Some(cc) => {
                if let Err(e) = check_compiler(ctx, cc, &out, shards.first().map(|p| p.as_path())) {
                    ctx.end(6, StageStatus::Failed, e.clone());
                    return Err(e);
                }
                let (built, failed, threads, first) = compile_shards(ctx, cc, &out, &shards)?;
                summary.compiled = Some(failed == 0);
                if failed == 0 {
                    ctx.end(6, StageStatus::Done, format!("{built} native objects built on {threads} threads"));
                } else {
                    // The compiler's own words, not just a count: that is what a
                    // reader needs to tell a missing tool from a bad shard.
                    let why = first.unwrap_or_else(|| "no output".into());
                    ctx.end(6, StageStatus::Failed, format!("{failed} of {} shards were rejected by the C compiler: {why}", shards.len()));
                    return Err(format!(
                        "the C compiler rejected {failed} of {} shards ({why}). The whole output is in {}",
                        shards.len(),
                        log_hint()
                    ));
                }
            }
        }
        check(ctx)?;

        ctx.start(7);
        match &cc {
            Some(cc) if summary.compiled == Some(true) => {
                let (ok, total) = verify(ctx, cc, &funcs, &out)?;
                summary.verified = Some((ok, total));
                let status = if ok == total {
                    StageStatus::Done
                } else {
                    StageStatus::Failed
                };
                ctx.end(
                    7,
                    status,
                    format!("{ok} of {total} functions identical to the reference interpreter"),
                );
            }
            _ => ctx.end(7, StageStatus::Skipped, "needs the native build"),
        }

        ctx.start(8);
        let services = ew_boot::hle::HostServices::defaults();
        let seq = module.startup_sequence();
        ctx.end(
            8,
            StageStatus::Done,
            format!(
                "{} imports named, {} host services, startup: {}",
                module.imports.jumps.len(),
                services.len(),
                seq.iter()
                    .map(|(n, _)| n.as_str())
                    .collect::<Vec<_>>()
                    .join(" -> ")
            ),
        );
        summary.report = Some(report);
        Ok(JobResult::Pipeline(Box::new(summary)))
    })
}

/// Translation units per compiler thread. Several per thread keep every core
/// busy to the end even when one unit holds an unusually large function.
const SHARDS_PER_THREAD: usize = 4;

/// Split the lifted functions into contiguous groups of roughly equal
/// instruction count, which is what compile time follows.
fn balanced_shards(funcs: &[ew_lift::LiftedFunction]) -> Vec<&[ew_lift::LiftedFunction]> {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let total: usize = funcs.iter().map(|f| f.insn_count()).sum();
    let target = (total / (threads * SHARDS_PER_THREAD).max(1)).max(1);
    let mut out = Vec::new();
    let (mut start, mut acc) = (0usize, 0usize);
    for (i, f) in funcs.iter().enumerate() {
        acc += f.insn_count();
        if acc >= target {
            out.push(&funcs[start..=i]);
            start = i + 1;
            acc = 0;
        }
    }
    if start < funcs.len() {
        out.push(&funcs[start..]);
    }
    out
}

/// The flags every shard and both probes are compiled with. One copy, so a
/// change cannot make the probe pass while the shards fail.
const CC_FLAGS: [&str; 5] = ["-std=c99", "-O0", "-c", "-w", "-I"];

/// Where a reader can find the compiler's own words. Named in every failure.
fn log_hint() -> String {
    log_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "the log folder".into())
}

/// Compile every shard with one compiler process per core. Cancelling kills
/// the processes still running. Returns (built, failed, threads).
/// Build one short file first, then one real shard: a compiler that cannot run
/// at all, or that cannot compile what the lifter emits, says so once in its own
/// words instead of failing 118 shards in turn.
fn check_compiler(
    ctx: &Ctx,
    cc: &[String],
    out: &Path,
    shard: Option<&Path>,
) -> Result<(), String> {
    let probe = out.join("ew_cc_probe.c");
    std::fs::write(
        &probe,
        "int ew_cc_probe(void) { return 0; }
",
    )
    .map_err(|e| format!("writing {}: {e}", probe.display()))?;
    let mut probe_cmd = std::process::Command::new(&cc[0]);
    let output = hidden(&mut probe_cmd)
        .args(&cc[1..])
        .args(["-std=c99", "-c", "-o"])
        .arg(probe.with_extension("o"))
        .arg(&probe)
        .output()
        .map_err(|e| {
            format!("running `{}`: {e}. Install a C compiler: `pip install ziglang` (zig cc), or LLVM's clang", cc.join(" "))
        })?;
    if output.status.success() {
        // The shards include the generated headers too, so one of those is
        // built as well: a broken header then costs one clear message instead
        // of 118 rejections that all say the same thing.
        let hdr = out.join("ew_header_probe.c");
        std::fs::write(&hdr, "#include <ew_aarch64.h>\n#include <ew_dispatch.h>\nint ew_header_probe(void) { return 0; }\n")
            .map_err(|e| format!("writing {}: {e}", hdr.display()))?;
        let mut header_cmd = std::process::Command::new(&cc[0]);
        let second = hidden(&mut header_cmd)
            .args(&cc[1..])
            .args(["-std=c99", "-c", "-I"])
            .arg(out)
            .arg(&hdr)
            .arg("-o")
            .arg(hdr.with_extension("o"))
            .output()
            .map_err(|e| format!("running `{}`: {e}", cc.join(" ")))?;
        if !second.status.success() {
            let err = String::from_utf8_lossy(&second.stderr)
                .lines()
                .take(4)
                .collect::<Vec<_>>()
                .join(" | ");
            ctx.log(format!(
                "the compiler cannot build the generated headers: {err}"
            ));
            return Err(format!(
                "`{}` cannot build the generated headers in {}: {err}. Install Visual Studio Build Tools with the \
                 \"Desktop development with C++\" workload (its C++ headers and Windows SDK are what the generated \
                 code needs), or a recent LLVM: {}",
                cc.join(" "),
                out.display(),
                log_hint()
            ));
        }
        // One real shard, with the exact flags the rest use: a header that
        // compiles on its own is not proof that the lifted code does.
        if let Some(shard) = shard {
            let mut shard_cmd = std::process::Command::new(&cc[0]);
            let probe = hidden(&mut shard_cmd)
                .args(&cc[1..])
                .args(CC_FLAGS)
                .arg(out)
                .arg(shard)
                .arg("-o")
                .arg(shard.with_extension("o"))
                .output()
                .map_err(|e| format!("running `{}`: {e}", cc.join(" ")))?;
            if !probe.status.success() {
                let text = String::from_utf8_lossy(&probe.stderr).into_owned();
                let first = text
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("no output")
                    .trim()
                    .to_string();
                ctx.log(format!(
                    "the compiler cannot build {}: {first}",
                    shard.display()
                ));
                for line in text.lines().take(60) {
                    ctx.write(line);
                }
                return Err(format!(
                    "`{}` cannot compile the lifted code ({}): {first}. Every line the compiler printed is in {}. \
                     If it names a missing header, install Visual Studio Build Tools with the \"Desktop development \
                     with C++\" workload and press Build the game again.",
                    cc.join(" "),
                    shard.file_name().unwrap_or_default().to_string_lossy(),
                    log_hint()
                ));
            }
        }
        return Ok(());
    }
    let err = String::from_utf8_lossy(&output.stderr)
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join(" | ");
    ctx.log(format!("the compiler cannot build a one-line file: {err}"));
    Err(format!(
        "`{}` cannot build C: {err}. Every line it printed is in {}",
        cc.join(" "),
        log_hint()
    ))
}

fn compile_shards(
    ctx: &Ctx,
    cc: &[String],
    out: &Path,
    shards: &[PathBuf],
) -> Result<(usize, usize, usize, Option<String>), String> {
    // What will be run, and which version of it: a failing build is usually one
    // of these two lines.
    let mut version_cmd = std::process::Command::new(&cc[0]);
    let version = hidden(&mut version_cmd)
        .args(&cc[1..])
        .arg("--version")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .unwrap_or_else(|e| format!("could not run {}: {e}", cc[0]));
    ctx.log(format!("compiler: {}", cc.join(" ")));
    ctx.log(format!("version: {version}"));
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 32);
    let mut pending: std::collections::VecDeque<&PathBuf> = shards.iter().collect();
    let mut running: Vec<(PathBuf, std::process::Child)> = Vec::new();
    let (mut built, mut failed) = (0usize, 0usize);
    let mut first_error: Option<String> = None;
    loop {
        if ctx.canceled() {
            for (_, mut child) in running {
                let _ = child.kill();
            }
            return Err("canceled by the user".into());
        }
        while running.len() < threads {
            let Some(src) = pending.pop_front() else {
                break;
            };
            let mut shard = std::process::Command::new(&cc[0]);
            let child = hidden(&mut shard)
                .args(&cc[1..])
                // -O0: this stage proves the translation builds natively. The
                // largest lifted functions take many minutes at -O1, which is
                // recorded as open work in docs/STATUS.md.
                .args(CC_FLAGS)
                .arg(out)
                .arg(src)
                .arg("-o")
                .arg(src.with_extension("o"))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("starting the C compiler ({}): {e}", cc.join(" ")))?;
            running.push((src.clone(), child));
        }
        if running.is_empty() {
            break;
        }
        let mut still = Vec::new();
        for (src, mut child) in std::mem::take(&mut running) {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        built += 1;
                    } else {
                        failed += 1;
                        let mut err = String::new();
                        if let Some(mut e) = child.stderr.take() {
                            use std::io::Read;
                            let _ = e.read_to_string(&mut err);
                        }
                        let first = err
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("no output")
                            .trim()
                            .to_string();
                        if failed == 1 {
                            first_error = Some(format!(
                                "{}: {first}",
                                src.file_name().unwrap_or_default().to_string_lossy()
                            ));
                        }
                        // Most shards failing is not 118 separate problems: it
                        // is one broken compiler, disk or include path, and
                        // compiling the rest would only bury the reason.
                        if failed >= 3 && failed * 2 > shards.len() {
                            for (_, mut child) in running.drain(..) {
                                let _ = child.kill();
                            }
                            let why = first_error.clone().unwrap_or_else(|| first.clone());
                            ctx.log(format!("{failed} of {} shards already rejected; stopping with the first reason", shards.len()));
                            return Err(format!("the compiler rejected {failed} of {} shards before finishing, so the cause is systemic ({why})", shards.len()));
                        }
                        // The whole complaint goes to the file: the first line is
                        // usually the file and line, the reason is under it.
                        ctx.log(format!("{}: {}", src.display(), first));
                        for line in err.lines().take(200).skip(1) {
                            ctx.write(&format!("  {line}"));
                        }
                    }
                    ctx.log(format!(
                        "compiled {} of {} shards",
                        built + failed,
                        shards.len()
                    ));
                }
                Ok(None) => still.push((src, child)),
                Err(e) => return Err(format!("waiting for the C compiler: {e}")),
            }
        }
        running = still;
        std::thread::sleep(Duration::from_millis(50));
    }
    if failed > 0 {
        ctx.log(format!(
            "{failed} of {} shards failed with `{}`",
            shards.len(),
            cc.join(" ")
        ));
    }
    Ok((built, failed, threads, first_error))
}

/// Run up to 100 leaf functions through the reference interpreter and the
/// compiled C, and count the ones whose final registers agree.
fn verify(
    ctx: &Ctx,
    cc: &[String],
    funcs: &[ew_lift::LiftedFunction],
    out: &Path,
) -> Result<(usize, usize), String> {
    let mut chosen = Vec::new();
    let mut expected = Vec::new();
    for f in funcs.iter().filter(|f| f.complete && !f.has_calls) {
        if chosen.len() >= 100 {
            break;
        }
        let mut st = ew_lift::State::patterned();
        if ew_lift::interpreter::run_function(&mut st, f, 5000).is_ok() {
            let mut line = format!(
                "fn=0x{:x} halted={} pc={:x} nzcv={:x}",
                f.addr, st.halted as u32, st.pc, st.nzcv
            );
            for i in 0..31 {
                line.push_str(&format!(" x{i}={:x}", st.x[i]));
            }
            line.push_str(&format!(" sp={:x}", st.sp));
            for i in 0..32 {
                line.push_str(&format!(" v{i}={:x}:{:x}", st.v[i][1], st.v[i][0]));
            }
            expected.push(line);
            chosen.push(f.clone());
        }
    }
    let src = out.join("campaign.c");
    std::fs::write(&src, ew_lift::emit_campaign("app", &chosen)).map_err(|e| e.to_string())?;
    let exe = out.join("campaign.exe");
    let mut campaign_cmd = std::process::Command::new(&cc[0]);
    let built = hidden(&mut campaign_cmd)
        .args(&cc[1..])
        .args(["-std=c99", "-O1", "-w", "-I"])
        .arg(out)
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .map_err(|e| e.to_string())?;
    if !built.status.success() {
        ctx.log(String::from_utf8_lossy(&built.stderr).into_owned());
        return Err("the verification program did not compile".into());
    }
    let mut campaign = std::process::Command::new(&exe);
    let ran = hidden(&mut campaign).output().map_err(|e| e.to_string())?;
    let native = String::from_utf8_lossy(&ran.stdout).replace('\r', "");
    let native: Vec<&str> = native.lines().filter(|l| l.starts_with("fn=")).collect();
    let ok = expected
        .iter()
        .zip(&native)
        .filter(|(a, b)| a.as_str() == **b)
        .count();
    Ok((ok, expected.len()))
}

// ---- optional movie runtime ---------------------------------------------------------

pub const VIDEO_RUNTIME_STAGES: &[&str] = &["Download the D3D11VA runtime", "Verify and install"];

pub fn video_runtime() -> Job {
    spawn(JobKind::VideoRuntime, VIDEO_RUNTIME_STAGES, |ctx| {
        ctx.start(0);
        let progress = ctx.clone();
        let cancel = ctx.cancel.clone();
        let cache =
            crate::video_hw::download(&mut |done, total| progress.download(done, total), &|| {
                cancel.load(Ordering::Relaxed)
            })?;
        ctx.end(0, StageStatus::Done, "download verified");
        ctx.start(1);
        let dest = crate::video_hw::install(&cache)?;
        // The cache is only a retry aid; the installed copy is the runtime the
        // engine loads. Keeping both would leave ~100 MB of duplicate DLLs.
        let _ = std::fs::remove_dir_all(&cache);
        ctx.end(1, StageStatus::Done, dest.display().to_string());
        Ok(JobResult::VideoRuntime(dest))
    })
}

// ---- official vendor upscaler files -------------------------------------------------

pub const UPSCALER_STAGES: &[&str] = &["Download the official vendor files", "Verify and install"];

pub fn upscalers(vendor: crate::upscalers::Vendor, release: usize) -> Job {
    spawn(
        JobKind::Upscalers { vendor, release },
        UPSCALER_STAGES,
        move |ctx| {
            ctx.start(0);
            let progress = ctx.clone();
            let cancel = ctx.cancel.clone();
            let label = format!("{} files", vendor.label());
            let done = crate::upscalers::fetch_and_install_release(
                vendor,
                release,
                &mut |done, total| progress.download_named(&label, done, total),
                &|| cancel.load(Ordering::Relaxed),
            )?;
            if done.already {
                ctx.end(0, StageStatus::Done, "already installed and verified");
                ctx.end(1, StageStatus::Skipped, "nothing to replace");
            } else {
                ctx.end(0, StageStatus::Done, "download verified");
                ctx.start(1);
                let mut note = done.dir.display().to_string();
                if done.pruned > 0 {
                    note.push_str(&format!(", {} old files removed", done.pruned));
                }
                ctx.end(1, StageStatus::Done, note);
            }
            Ok(JobResult::Upscalers {
                vendor,
                release,
                dir: done.dir,
                installed: done.installed,
                pruned: done.pruned,
            })
        },
    )
}

// ---- carried toolchain --------------------------------------------------------------

/// Re-fetch the carried build-tool pieces the Overview's damage report selected. Unlike the first-run fetch this ignores
/// system copies: the player pressed Repair for the carried ones.
pub fn toolchain() -> Job {
    spawn(
        JobKind::Toolchain,
        &["Re-fetch the missing toolchain files"],
        |ctx| {
            ctx.start(0);
            crate::portable::repair_damaged(&|fraction, line| ctx.progress(fraction, line))?;
            crate::deps::warm();
            ctx.end(0, StageStatus::Done, "the carried toolchain is complete");
            Ok(JobResult::Toolchain)
        },
    )
}

// ---- boot ---------------------------------------------------------------------------

pub fn boot(config: &Config, game: &GameData) -> Job {
    let decoded = game.decoded.clone();
    let romfs = game.romfs.clone();
    let exefs = game.exefs.clone();
    let title = game.title.clone();
    let cfg = config.clone();
    spawn(
        JobKind::Boot,
        &["Map the modules", "Execute the game"],
        move |ctx| {
            ctx.start(0);
            let dir = decoded.ok_or("the main module is not decoded")?;
            let module = ew_boot::Module::from_dir(&dir).map_err(|e| format!("{e:#}"))?;
            let mut sequence = module.startup_sequence();
            let (entry_name, entry) = sequence.remove(0);
            // The title's sdk module supplies the C++ standard library and other
            // pure library code. It is LZ4 compressed, so it is read straight from
            // the dump and never written anywhere.
            let mut libraries = Vec::new();
            if let Some(path) = exefs.map(|e| e.join("sdk")).filter(|p| p.is_file()) {
                let bytes =
                    std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
                let nso = ew_format::Nso::parse(&bytes).map_err(|e| format!("{e:#}"))?;
                let seg = |k| nso.decompress_segment(k).map_err(|e| format!("{e:#}"));
                let (t, r, d) = (
                    seg(ew_format::SegmentKind::Text)?,
                    seg(ew_format::SegmentKind::Rodata)?,
                    seg(ew_format::SegmentKind::Data)?,
                );
                libraries.push(
                    ew_boot::Module::from_segments("sdk", t, r, d).map_err(|e| format!("{e:#}"))?,
                );
                ctx.log(format!("sdk loaded from {}", path.display()));
            } else {
                ctx.log("no sdk module next to main; library calls will stop the run".to_string());
            }
            ctx.end(
                0,
                StageStatus::Done,
                format!(
                    "{} imports, {} library module(s), startup {} then {} more",
                    module.imports.jumps.len(),
                    libraries.len(),
                    entry_name,
                    sequence.len()
                ),
            );

            let mut settings = std::collections::BTreeMap::new();
            settings.insert("language".to_string(), cfg.system.language.clone());
            settings.insert("user_name".to_string(), cfg.system.user_name.clone());
            if let Some((_, version)) = title {
                settings.insert("display_version".to_string(), version);
            }
            let opts = ew_boot::BootOptions {
                entry,
                entry_name,
                then: sequence,
                max_steps: cfg.runtime.max_steps,
                heap_bytes: cfg.runtime.heap_mib.clamp(64, 8192) << 20,
                romfs,
                save_dir: Config::save_dir(),
                settings,
                cancel: Some(ctx.cancel.clone()),
                progress: Some(ctx.steps.clone()),
                libraries,
                ..Default::default()
            };
            ctx.start(1);
            let started = Instant::now();
            let report = ew_boot::boot(&module, &opts).map_err(|e| format!("{e:#}"))?;
            let ms = started.elapsed().as_millis();
            ctx.end(1, StageStatus::Done, report.headline());
            if let Some(path) = Config::dir().map(|d| d.join("last-boot.json")) {
                if let Ok(json) = serde_json::to_string_pretty(&report) {
                    let _ = std::fs::write(path, json);
                }
            }
            Ok(JobResult::Boot(Box::new(report), ms))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launcher_log_line_is_appended() {
        let dir = std::env::temp_dir().join(format!("ew-launcher-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        append_launcher_line(
            &dir,
            "find units: pass=fallback; rejected=3 (level 2, growth 1)",
        );
        append_launcher_line(&dir, "second line");
        let text = std::fs::read_to_string(dir.join("launcher.log")).unwrap();
        assert!(text.contains("find units: pass=fallback; rejected=3 (level 2, growth 1)\n"));
        assert!(text.ends_with("second line\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_job_log_starts_with_what_a_report_needs() {
        let dir = std::env::temp_dir().join(format!("ew-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (path, mut file) = open_log(&dir, JobKind::Pipeline).unwrap();
        writeln!(file, "compiled 3 of 3 shards").unwrap();
        drop(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("EmblemWeave "), "{text}");
        assert!(text.contains("Recompilation pipeline"), "{text}");
        assert!(text.contains("exe: "), "{text}");
        assert!(text.contains("compiled 3 of 3 shards"), "{text}");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("pipeline-"), "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bridge_is_written_where_it_can_run() {
        let dir = std::env::temp_dir().join(format!("ew-bridge-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let script = write_bridge(&dir).unwrap();
        assert!(script.is_file());
        let text = std::fs::read_to_string(&script).unwrap();
        assert_eq!(text, ZBIC_BRIDGE);
        assert!(
            text.contains("zbic.decompress"),
            "the bridge is not the decoder"
        );
        // Written again only when the text differs, so a running copy stays put.
        assert_eq!(write_bridge(&dir).unwrap(), script);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decode_validation_checks_each_generated_segment_file() {
        let dir = std::env::temp_dir().join(format!("ew-decode-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let expected: [(&str, u64); 3] = [("text", 4), ("rodata", 2), ("data", 1)];
        for (name, size) in expected {
            std::fs::write(dir.join(format!("{name}.bin")), vec![0u8; size as usize]).unwrap();
        }
        assert!(validate_decoded_segments(&dir, &expected).is_ok());

        std::fs::write(dir.join("text.bin"), vec![0u8; 3]).unwrap();
        let error = validate_decoded_segments(&dir, &expected).unwrap_err();
        assert!(error.contains("text.bin is 3 bytes"), "{error}");

        std::fs::write(dir.join("text.bin"), vec![0u8; 4]).unwrap();
        std::fs::remove_file(dir.join("rodata.bin")).unwrap();
        let error = validate_decoded_segments(&dir, &expected).unwrap_err();
        assert!(error.contains("rodata.bin"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installing_decoded_segments_keeps_old_files_on_failure() {
        let dir = std::env::temp_dir().join(format!("ew-decode-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out = dir.join("decoded");
        let final_dir = out.join("main");
        std::fs::create_dir_all(&final_dir).unwrap();
        std::fs::write(final_dir.join("text.bin"), b"old").unwrap();
        let staged = dir.join("staged-main");

        let error = install_decoded_dir(&staged, &out, &final_dir).unwrap_err();
        assert!(error.contains("installing decoded segments"), "{error}");
        assert_eq!(std::fs::read(final_dir.join("text.bin")).unwrap(), b"old");
        assert!(
            !out.join(format!(".main-old-{}", std::process::id()))
                .exists(),
            "the backup folder was not cleaned up"
        );

        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("text.bin"), b"new").unwrap();
        install_decoded_dir(&staged, &out, &final_dir).unwrap();
        assert_eq!(std::fs::read(final_dir.join("text.bin")).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_player_build_never_scans_visual_studio_for_a_c_compiler() {
        let mut scanned = false;
        let dirs = vs_cc_dirs(true, || {
            scanned = true;
            vec![PathBuf::from(r"C:\VS\Llvm\bin")]
        });
        assert!(
            !scanned,
            "a player build must not walk Visual Studio's folders"
        );
        assert!(dirs.is_empty());
        // A source checkout keeps the Visual Studio LLVM folders in its compiler search.
        let dirs = vs_cc_dirs(false, || vec![PathBuf::from(r"C:\VS\Llvm\bin")]);
        assert_eq!(dirs, vec![PathBuf::from(r"C:\VS\Llvm\bin")]);
    }

    #[test]
    fn running_times_and_estimates_read_like_a_file_copy() {
        assert_eq!(clock(Duration::from_secs(42)), "42s");
        assert_eq!(clock(Duration::from_secs(187)), "3m 07s");
        assert_eq!(clock(Duration::from_secs(3720)), "1h 02m");
        assert_eq!(short_eta(Duration::from_secs(200)), "about 3 min");
        assert_eq!(short_eta(Duration::from_secs(20)), "under a minute");
    }

    #[test]
    fn the_estimate_reads_the_finished_stages_and_the_running_counter() {
        let stage = |name, status, secs: f64, ago: Option<Duration>| Stage {
            name,
            status,
            detail: String::new(),
            started: ago.map(|d| Instant::now() - d),
            elapsed: (status != StageStatus::Active).then(|| Duration::from_secs_f64(secs)),
        };
        let stages = vec![
            stage("python", StageStatus::Done, 10.0, None),
            stage("exefs", StageStatus::Done, 30.0, None),
            stage(
                "build",
                StageStatus::Active,
                0.0,
                Some(Duration::from_secs(20)),
            ),
            stage("shaders", StageStatus::Pending, 0.0, None),
        ];
        // A 20s mean: the half-run step has about 20s left, and the stage after it gets the mean.
        let left = eta(&stages, 0.5).expect("two finished stages are enough for a rate");
        assert!((left.as_secs_f64() - 40.0).abs() < 1.5, "{left:?}");
        // One finished stage is not a rate yet.
        assert_eq!(eta(&stages[..1], 0.0), None);
    }
}
