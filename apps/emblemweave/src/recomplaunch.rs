//! RecompLauncher's setup step and direct game start.
//!
//! `--prepare` builds the game from the player's own copy without a window and prints the
//! `progress ...` / `wrong-input ...` lines RecompLauncher reads. A RecompLauncher start
//! (`RECOMPLAUNCHER=1` with `--game PATH`, or an explicit `--direct`) skips EmblemWeave's
//! launcher window after checking the same preparation is current. Starting EmblemWeave with
//! no arguments, or with `--game` alone, keeps the normal launcher.

use crate::config::Config;
use crate::jobs::StageStatus;
use crate::startup::GameArg;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PREPARE_ARG: &str = "--prepare";
pub const DIRECT_ARG: &str = "--direct";
/// Test-only switches for the end-to-end direct-start test. `EW_TEST_FAKE_ENGINE` makes
/// preparation run the fake engine instead of a real build; `EW_TEST_DIRECT_FALLBACK` makes
/// `desktop_main` report the Game Setup fallback without opening a window.
pub(crate) const TEST_FAKE_ENGINE_ENV: &str = "EW_TEST_FAKE_ENGINE";
pub(crate) const TEST_DIRECT_FALLBACK_ENV: &str = "EW_TEST_DIRECT_FALLBACK";
const MARKER_NAME: &str = "prepare.done";
const PROCESS_GRACE: Duration = Duration::from_secs(20);
const WATCH_GRACE: Duration = Duration::from_secs(30);

/// Why a direct launch fell back to the launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectFailure {
    /// The message shown to the player and written to the launcher log.
    pub message: String,
    /// Whether the supplied game input passed validation. A runtime failure keeps the valid
    /// selection in the fallback launcher; a rejected input leaves the saved selection untouched.
    pub game_valid: bool,
}

impl DirectFailure {
    fn input(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            game_valid: false,
        }
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            game_valid: true,
        }
    }
}

static GUI_ERROR: Mutex<Option<DirectFailure>> = Mutex::new(None);

/// Remember why a direct start fell back to the launcher window, for `App::new` to show.
pub fn set_gui_error(failure: DirectFailure) {
    *GUI_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = Some(failure);
}

pub fn take_gui_error() -> Option<DirectFailure> {
    GUI_ERROR.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Apply a validated command-line game to the fallback launcher in memory when a direct start
/// failed after validation. Invalid inputs leave the saved selection unchanged.
pub(crate) fn apply_fallback_selection(
    config: &mut Config,
    args: &[String],
    failure: &DirectFailure,
) {
    if !failure.game_valid {
        return;
    }
    if let Some(game) = crate::startup::game_arg(args) {
        let _ = crate::startup::apply_game_arg(config, &game);
    }
}

/// What this process was asked to do at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StartupIntent {
    /// Open the normal EmblemWeave launcher.
    Launcher,
    /// Go straight into the game: RecompLauncher started this copy with a game input, or the
    /// explicit `--direct` switch was passed.
    Direct { game: GameArg },
}

impl StartupIntent {
    pub(crate) fn is_direct(&self) -> bool {
        matches!(self, StartupIntent::Direct { .. })
    }
}

/// Decide the startup mode. RecompLauncher sets `RECOMPLAUNCHER=1` and passes `--game {input:game}`;
/// standalone `--game` is only a game selection for the launcher, not an automatic start.
pub(crate) fn startup_intent(args: &[String], managed_by_recomplauncher: bool) -> StartupIntent {
    if args.iter().any(|a| a == PREPARE_ARG) {
        return StartupIntent::Launcher;
    }
    let game = crate::startup::parse_game_arg(args);
    let explicit = args.iter().any(|a| a == DIRECT_ARG);
    let game_requested = !matches!(game, GameArg::Absent);
    if explicit || (managed_by_recomplauncher && game_requested) {
        StartupIntent::Direct { game }
    } else {
        StartupIntent::Launcher
    }
}

pub(crate) fn startup_intent_now(args: &[String]) -> StartupIntent {
    startup_intent(args, crate::updater::managed_by_recomplauncher())
}

/// Whether the saved configuration has a game selection that a bare `--direct` can use.
fn saved_game_selected(config: &Config) -> bool {
    !config.paths.game_root.trim().is_empty()
        || (!config.paths.exefs.trim().is_empty() && !config.paths.romfs.trim().is_empty())
}

/// Resolve this launch's game input into `config` without writing it to disk. A rejected input
/// leaves `config` at the saved selection.
pub(crate) fn resolve_direct_config(config: &mut Config, args: &[String]) -> Result<(), String> {
    match crate::startup::parse_game_arg(args) {
        GameArg::Path(game) => {
            let mut last_percent = 1;
            let mut progress = |done, total| report_reading(done, total, &mut last_percent);
            crate::startup::apply_game_arg_with(config, &game, &mut progress)
        }
        GameArg::Missing => Err(
            "the --game option has no game path. Choose your game dump in RecompLauncher (Easy Setup) and press Play again."
                .into(),
        ),
        GameArg::Absent => {
            if saved_game_selected(config) {
                Ok(())
            } else {
                Err(
                    "No game copy is selected yet. Choose your game dump in RecompLauncher (Easy Setup) and press Play again."
                        .into(),
                )
            }
        }
    }
}

fn marker_path() -> Option<PathBuf> {
    Config::dir().map(|d| d.join("cache").join(MARKER_NAME))
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct Marker {
    version: String,
    game: String,
    #[serde(default)]
    copy: String,
    #[serde(default)]
    build: String,
}

fn game_key(config: &Config) -> String {
    let root = config.paths.game_root.trim();
    if !root.is_empty() {
        return root.to_string();
    }
    format!("{}|{}", config.paths.exefs.trim(), config.paths.romfs.trim())
}

fn file_stamp(path: &Path) -> String {
    let Ok(meta) = std::fs::metadata(path) else {
        return "missing".into();
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{modified}", meta.len())
}

/// The copy's identity: its main code, its data and its DLC. A dump replaced at the same path
/// gets a new stamp instead of reusing a build made from the old copy.
fn copy_stamp(config: &Config) -> String {
    let exefs = PathBuf::from(config.paths.exefs.trim());
    let main = if exefs.is_dir() {
        exefs.join("main")
    } else {
        exefs
    };
    let romfs = PathBuf::from(config.paths.romfs.trim());
    let dlc = config.paths.dlc.trim();
    let dlc_stamp = if dlc.is_empty() {
        "none".to_string()
    } else {
        file_stamp(Path::new(dlc))
    };
    let source = Path::new(config.paths.game_root.trim());
    let source_stamp = if source.as_os_str().is_empty() {
        "none".to_string()
    } else {
        file_stamp(source)
    };
    format!(
        "{};{};{};{}",
        file_stamp(&main),
        file_stamp(&romfs),
        dlc_stamp,
        source_stamp
    )
}

fn build_stamp() -> String {
    crate::engine::root()
        .map(|root| file_stamp(&crate::engine::game_exe(&root)))
        .unwrap_or_else(|| "missing".into())
}

fn marker_for(config: &Config) -> Marker {
    Marker {
        version: env!("CARGO_PKG_VERSION").to_string(),
        game: game_key(config),
        copy: copy_stamp(config),
        build: build_stamp(),
    }
}

fn marker_matches(data: &str, expected: &Marker) -> bool {
    serde_json::from_str::<Marker>(data).is_ok_and(|marker| marker == *expected)
}

fn marker_current(config: &Config) -> bool {
    let Some(path) = marker_path() else {
        return false;
    };
    let Ok(data) = std::fs::read_to_string(path) else {
        return false;
    };
    marker_matches(&data, &marker_for(config))
}

fn write_marker(config: &Config) -> Result<(), String> {
    let path = marker_path().ok_or(crate::platform::NO_DATA_DIR)?;
    let folder = path
        .parent()
        .ok_or("the preparation marker has no folder")?;
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
    let line = serde_json::to_string(&marker_for(config))
        .map_err(|e| format!("cannot write the preparation marker: {e}"))?;
    let tmp = path.with_extension("done.tmp");
    std::fs::write(&tmp, format!("{line}\n"))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&tmp, &path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn remove_marker() {
    if let Some(path) = marker_path() {
        let _ = std::fs::remove_file(path);
    }
}

fn game_ready(config: &Config) -> bool {
    if crate::engine::play_needs_preparation(config) {
        return false;
    }
    let Some(root) = crate::engine::root() else {
        return false;
    };
    if !crate::engine::game_exe(&root).is_file() {
        return false;
    }
    if crate::engine::launch_problem_for().is_some() {
        return false;
    }
    crate::engine::packed_package_without_overlay_for(config, Some(&root)).is_none()
}

fn prepared_fast_path(config: &Config) -> bool {
    // Windows builds the engine from the dump, so its marker names the release that built it.
    // Linux ships the engine with the release; its prepared files are the build.
    if cfg!(target_os = "windows") && !marker_current(config) {
        return false;
    }
    game_ready(config)
}

/// Print copy-progress updates in the lower part of the bar while a package is unpacked.
fn report_reading(done: u64, total: u64, last: &mut i32) {
    if total == 0 {
        return;
    }
    let fraction = 0.01 + 0.14 * (done.min(total) as f32 / total as f32);
    let percent = (fraction * 100.0).round() as i32;
    if percent <= *last {
        return;
    }
    *last = percent;
    println!(
        "progress {fraction:.2} Reading your copy: {} of {}",
        crate::fmt_size(done),
        crate::fmt_size(total)
    );
    let _ = std::io::stdout().flush();
}

fn validate_paths(config: &Config) -> Result<(PathBuf, PathBuf), String> {
    if config.paths.exefs.trim().is_empty() || config.paths.romfs.trim().is_empty() {
        return Err(
            "Choose your game copy again: the saved game folder has no ExeFS and RomFS.".into(),
        );
    }
    let exefs = PathBuf::from(config.paths.exefs.trim());
    let romfs = PathBuf::from(config.paths.romfs.trim());
    if !exefs.exists() {
        return Err(format!(
            "The game's ExeFS folder is missing ({}). Choose your copy again in Easy Setup.",
            exefs.display()
        ));
    }
    if exefs.is_dir() && !exefs.join("main").is_file() {
        return Err(format!(
            "The game's ExeFS is missing its main module ({}). Choose your copy again in Easy Setup.",
            exefs.join("main").display()
        ));
    }
    if !romfs.exists() {
        return Err(format!(
            "The game's RomFS folder is missing ({}). Choose your copy again in Easy Setup.",
            romfs.display()
        ));
    }
    if romfs.is_dir()
        && std::fs::read_dir(&romfs)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(true)
    {
        return Err(format!(
            "The game's RomFS folder is empty ({}). Choose your copy again in Easy Setup.",
            romfs.display()
        ));
    }
    Ok((exefs, romfs))
}

fn fake_engine_enabled() -> bool {
    std::env::var_os(TEST_FAKE_ENGINE_ENV).is_some_and(|value| !value.is_empty())
}

/// Test seam: run the fake engine executable as the preparation step, then write the
/// small outputs the real readiness checks look for. The rest of `prepare_work` still
/// runs its launch check, readiness check, marker write and progress lines.
fn prepare_with_fake_engine(config: &Config, exefs: &Path, romfs: &Path) -> Result<(), String> {
    let root = crate::engine::root()
        .ok_or("the test fake engine needs an engine root")?;
    let exe = crate::engine::game_exe(&root);
    if !exe.is_file() {
        return Err(format!(
            "the test fake engine is missing: {}",
            exe.display()
        ));
    }
    let status = std::process::Command::new(&exe)
        .arg("--emblemweave-test-prepare")
        .arg("--exefs")
        .arg(exefs)
        .arg("--romfs")
        .arg(romfs)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("starting the test fake engine {}: {e}", exe.display()))?;
    if !status.success() {
        return Err(format!(
            "the test fake engine preparation failed with {status}"
        ));
    }
    let prepared_exefs = crate::engine::prepared_exefs(&root);
    let prepared_main = prepared_exefs.join("main");
    if let Some(parent) = prepared_main.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    let mut module = vec![0u8; 0x60];
    module[..4].copy_from_slice(b"NSO0");
    std::fs::write(&prepared_main, module)
        .map_err(|e| format!("writing {}: {e}", prepared_main.display()))?;
    // A real build writes the run configuration beside the executable. Write it through
    // the same helper so the normal Play path can rewrite paths and settings from it.
    let dir = crate::engine::run_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let save_dir = Config::save_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let mods = dir.join("mods");
    for folder in [&dir, &save_dir, &mods] {
        std::fs::create_dir_all(folder)
            .map_err(|e| format!("creating {}: {e}", folder.display()))?;
    }
    let dlc = Some(PathBuf::from(config.paths.dlc.trim()))
        .filter(|path| !path.as_os_str().is_empty() && path.is_dir());
    let ini = crate::engine::ini_text(
        &root,
        &crate::engine::RunConfig {
            exefs: prepared_exefs,
            romfs: romfs.to_path_buf(),
            dlc,
            dlc_exclude: Vec::new(),
            save_dir,
            mods,
        },
    );
    let ini_path = dir.join("fefw.ini");
    std::fs::write(&ini_path, ini)
        .map_err(|e| format!("writing {}: {e}", ini_path.display()))?;
    #[cfg(target_os = "linux")]
    write_fake_linux_shader_cache(&root, romfs)?;
    Ok(())
}

/// The native Linux first-play check wants a prepared main, a current RomFS stamp and a
/// complete shader report. The fake engine's preparation writes the same small set of
/// cache files the real preparation ends with, so `engine::play_needs_preparation`
/// returns false without bypassing that check.
#[cfg(target_os = "linux")]
fn write_fake_linux_shader_cache(root: &Path, romfs: &Path) -> Result<(), String> {
    let (corpus, spirv) = crate::engine::shader_paths(root);
    let shaders = crate::engine::shader_dir(root);
    for dir in [&corpus, &spirv, &shaders] {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    let write = |path: &Path, bytes: &[u8]| -> Result<(), String> {
        std::fs::write(path, bytes).map_err(|e| format!("writing {}: {e}", path.display()))
    };
    write(
        &corpus.join(".romfs"),
        crate::engine::shader_source_id(romfs).as_bytes(),
    )?;
    write(&shaders.join("programs.bin"), b"fake shader programs\n")?;
    let hash = "00000000000000000000000000000001";
    write(&corpus.join("unique.tsv"), format!("hash\n{hash}\n").as_bytes())?;
    write(
        &spirv.join("results.tsv"),
        format!("hash\tgroup\tstage\tuses\tstatus\tms\tbytes\n{hash}\tgrp\tvert\t1\tok\t1\t20\n")
            .as_bytes(),
    )?;
    let mut shader = vec![0u8; 20];
    shader[..4].copy_from_slice(&0x0723_0203u32.to_le_bytes());
    shader[4..8].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    shader[12..16].copy_from_slice(&1u32.to_le_bytes());
    write(&spirv.join(format!("{hash}.spv")), &shader)
}

fn prepare_work(config: &Config, force: bool) -> Result<(), String> {
    if !force && prepared_fast_path(config) {
        if !marker_current(config) {
            write_marker(config)?;
        }
        println!("progress 1 Already built");
        let _ = std::io::stdout().flush();
        return Ok(());
    }
    // A cancelled step cannot clean up after itself. Remove the old marker before any work so
    // an interrupted build never leaves a completion marker behind.
    remove_marker();
    println!("progress 0.16 Checking your copy");
    let _ = std::io::stdout().flush();
    let (exefs, romfs) = validate_paths(config)?;

    if fake_engine_enabled() {
        prepare_with_fake_engine(config, &exefs, &romfs)?;
    } else {
        #[cfg(not(target_os = "linux"))]
        {
            let dlc = Some(PathBuf::from(config.paths.dlc.trim()))
                .filter(|p| !p.as_os_str().is_empty());
            let ctx = crate::jobs::console(&crate::engine::STAGES);
            with_reporter(&ctx, 0.18, 0.88, || {
                crate::engine::build(&ctx, exefs.clone(), romfs.clone(), dlc.clone(), None)
                    .map(|_| ())
            })?;
            if let Some(packed) = crate::engine::packed_package_without_overlay_for(
                config,
                crate::engine::root().as_deref(),
            ) {
                let ctx = crate::jobs::console(crate::engine::REPAIR_STAGES);
                with_reporter(&ctx, 0.88, 0.95, || {
                    crate::engine::repair(&ctx, packed).map(|_| ())
                })?;
            }
        }

        #[cfg(target_os = "linux")]
        {
            let _ = (&exefs, &romfs);
            if let Some(packed) = crate::engine::packed_package_without_overlay_for(
                config,
                crate::engine::root().as_deref(),
            ) {
                let ctx = crate::jobs::console(crate::engine::REPAIR_STAGES);
                with_reporter(&ctx, 0.18, 0.35, || {
                    crate::engine::repair(&ctx, packed).map(|_| ())
                })?;
            }
            if force || crate::engine::play_needs_preparation(config) {
                let ctx = crate::jobs::console(&crate::engine::PREPARE_STAGES);
                with_reporter(&ctx, 0.35, 0.90, || {
                    crate::engine::prepare_play(&ctx, config).map(|_| ())
                })?;
            }
        }
    }

    if let Some(problem) = crate::engine::launch_problem_for() {
        return Err(problem);
    }
    if !game_ready(config) {
        return Err(
            "the game still needs preparation after the setup step. Check the setup log above, then press Set Up again."
                .into(),
        );
    }
    // Play brands the Windows executable's icon on its first launch. Do it before the marker
    // records the build stamp, so the next direct start sees the same executable and does not
    // build again on every launch.
    let _ = crate::engine::brand_game();
    write_marker(config)?;
    println!("progress 1 Ready");
    let _ = std::io::stdout().flush();
    Ok(())
}

/// Run RecompLauncher's setup step. Exit code 0 means the game is ready to play.
pub fn run_prepare(args: &[String]) -> i32 {
    // A setup attempt invalidates any earlier completion marker before it validates or builds,
    // so a failed change to a bad dump cannot still look prepared to RecompLauncher.
    remove_marker();
    let game = match crate::startup::parse_game_arg(args) {
        GameArg::Path(game) => game,
        GameArg::Missing => {
            let line = "The --game option has no game path. Choose your copy in Easy Setup, then press Set Up again.";
            eprintln!("{line}");
            crate::jobs::launcher_log(format!("RecompLauncher setup: {line}"));
            return 1;
        }
        GameArg::Absent => {
            let line = "No game copy was given to the setup step. Choose your copy in Easy Setup, then press Set Up again.";
            eprintln!("{line}");
            crate::jobs::launcher_log(format!("RecompLauncher setup: {line}"));
            return 1;
        }
    };
    let (mut config, _) = Config::load();
    println!("progress 0.01 Checking your copy");
    let _ = std::io::stdout().flush();
    let mut last_percent = 1;
    let result = {
        let mut progress = |done, total| report_reading(done, total, &mut last_percent);
        crate::startup::apply_game_arg_with(&mut config, &game, &mut progress)
    };
    if let Err(error) = result {
        // Easy Setup reopens the row on this line; keep the reason in plain words on one line.
        let reason = error
            .strip_prefix(&format!("--game {game}: "))
            .unwrap_or(&error);
        let line = one_line(reason);
        println!("wrong-input game {line}");
        let _ = std::io::stdout().flush();
        crate::jobs::launcher_log(format!(
            "RecompLauncher setup rejected the game input: {line}"
        ));
        return 1;
    }
    #[cfg(target_os = "linux")]
    crate::linux::resolve_saved_game(&mut config);
    let _ = crate::engine::root();
    if let Err(error) = crate::trinity_bundle::ensure_installed() {
        crate::jobs::launcher_log(format!("Trinity code mod not installed: {error}"));
    }
    match prepare_work(&config, false) {
        Ok(()) => 0,
        Err(error) => {
            // RecompLauncher shows the last non-progress line first, so keep the reason on it.
            let line = one_line(&error);
            eprintln!("EmblemWeave setup failed: {line}");
            let _ = std::io::stdout().flush();
            crate::jobs::launcher_log(format!("RecompLauncher setup failed: {line}"));
            1
        }
    }
}

fn build_retry_needed(error: &str) -> bool {
    let lower = error.to_lowercase();
    lower.contains("build the game")
        || lower.contains("patches have changed")
        || lower.contains("packed files")
        || lower.contains("not built yet")
        || lower.contains("extracted overlay")
}

/// Run the game straight from RecompLauncher. On success the launcher stays alive until the
/// game exits. Any failure is logged and returned so `desktop_main` can open the normal
/// launcher, on Game Setup, with the reason instead of hiding it.
pub fn run_direct(args: &[String]) -> Result<i32, DirectFailure> {
    let result = run_direct_inner(args);
    if let Err(failure) = &result {
        crate::jobs::launcher_log(format!(
            "Direct launch failed: {}",
            one_line(&failure.message)
        ));
    }
    result
}

fn run_direct_inner(args: &[String]) -> Result<i32, DirectFailure> {
    if game_process_running() {
        return Err(DirectFailure::runtime(
            "the game is already running. Close it and press Play again.",
        ));
    }
    let (mut config, _) = Config::load();
    resolve_direct_config(&mut config, args).map_err(DirectFailure::input)?;
    run_direct_resolved(config).map_err(DirectFailure::runtime)
}

fn run_direct_resolved(mut config: Config) -> Result<i32, String> {
    #[cfg(target_os = "linux")]
    crate::linux::resolve_saved_game(&mut config);
    let _ = crate::engine::root();
    // Keep the same startup safety as the launcher window: finish a save import that was cut
    // off, and install the bundled Trinity code mod before the build sees the mods folder.
    if let Some(save_dir) = Config::save_dir() {
        if let Err(error) = crate::saves::recover_interrupted_import(&save_dir) {
            let line = format!("An interrupted save import could not be resolved: {error}");
            eprintln!("EmblemWeave: {line}");
            crate::jobs::launcher_log(&line);
        }
    }
    if let Err(error) = crate::trinity_bundle::ensure_installed() {
        let line = format!("Trinity code mod not installed: {error}");
        eprintln!("EmblemWeave: {line}");
        crate::jobs::launcher_log(&line);
    }
    if !prepared_fast_path(&config) {
        prepare_work(&config, false)?;
    }
    match crate::engine::play(&config, false) {
        Ok(()) => {}
        Err(first) if build_retry_needed(&first) => {
            crate::jobs::launcher_log(format!("Direct launch prepares the game again: {first}"));
            prepare_work(&config, true)?;
            crate::engine::play(&config, false)?;
        }
        Err(error) => return Err(error),
    }
    wait_for_game()?;
    Ok(0)
}

/// Whether the game runs under any name it uses, including `weavecore.exe` inside Proton on Linux.
fn game_process_running() -> bool {
    // The fake-engine test runs a short-lived process and must not depend on whether the
    // developer has a real game open. The launch watcher still uses the real process state.
    if fake_engine_enabled() {
        return false;
    }
    crate::cheats::candidates()
        .iter()
        .any(|name| crate::cheats::process::find(name).is_some())
}

/// A crash or failed-run notice the launch watcher queued. It is read without discarding it so
/// the fallback launcher can still show the crash report window.
fn game_failure_notice() -> Option<String> {
    let mut notices = Vec::new();
    while let Some(notice) = crate::crash_report::take_notice() {
        notices.push(notice);
    }
    let failure = notices.first().map(|notice| {
        let report = notice
            .report
            .as_ref()
            .map(|path| format!(" Crash report: {}", path.display()))
            .unwrap_or_default();
        format!("the game did not keep running: {}{report}", notice.summary)
    });
    for notice in notices {
        crate::crash_report::push_notice(notice);
    }
    failure
}

fn wait_for_game() -> Result<(), String> {
    await_game(
        PROCESS_GRACE,
        WATCH_GRACE,
        Duration::from_millis(200),
        game_process_running,
        crate::engine::play_watch_active,
        game_failure_notice,
    )
}

/// Wait for the launched game to keep running, then until it exits. `running`, `watch_active`
/// and `failure` are closures so unit tests can drive boot failures and repeated launches without
/// starting a real game.
fn await_game(
    process_grace: Duration,
    watch_grace: Duration,
    poll: Duration,
    mut running: impl FnMut() -> bool,
    mut watch_active: impl FnMut() -> bool,
    mut failure: impl FnMut() -> Option<String>,
) -> Result<(), String> {
    let deadline = Instant::now() + process_grace;
    let mut seen = false;
    while Instant::now() < deadline {
        if running() {
            seen = true;
            break;
        }
        // The launch watcher starts with the game and ends after it exits or fails to start.
        if !watch_active() {
            break;
        }
        std::thread::sleep(poll);
    }
    if !seen {
        if let Some(error) = failure() {
            return Err(error);
        }
        return Err(if watch_active() {
            "the game process did not appear after launch. Check EmblemWeave's Logs for the last message."
                .into()
        } else {
            "the game exited before it kept running. Check EmblemWeave's Logs or its crash report for the reason."
                .into()
        });
    }
    while running() {
        std::thread::sleep(poll);
    }
    // Let the launch watcher finish its crash report and display recovery before this process ends.
    let deadline = Instant::now() + watch_grace;
    while watch_active() && Instant::now() < deadline {
        std::thread::sleep(poll);
    }
    if let Some(error) = failure() {
        return Err(error);
    }
    Ok(())
}

fn with_reporter<T>(
    ctx: &crate::jobs::Ctx,
    start: f32,
    end: f32,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let handle = {
        let ctx = ctx.clone();
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || reporter_loop(&ctx, start, end, stop))
    };
    let result = work();
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    result
}

fn reporter_loop(
    ctx: &crate::jobs::Ctx,
    start: f32,
    end: f32,
    stop: Arc<AtomicBool>,
) {
    let mut last_percent = -1;
    let mut last_message = String::new();
    let mut highest = start;
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let (overall, message) = ctx.snapshot(|p| {
            let total = p.stages.len().max(1);
            let finished = p
                .stages
                .iter()
                .filter(|s| matches!(s.status, StageStatus::Done | StageStatus::Skipped))
                .count();
            let active = p
                .stages
                .iter()
                .find(|s| s.status == StageStatus::Active);
            let step = active
                .map(|s| {
                    if s.detail.trim().is_empty() {
                        s.name.to_string()
                    } else {
                        s.detail.clone()
                    }
                })
                .or_else(|| (!p.message.trim().is_empty()).then(|| p.message.clone()))
                .unwrap_or_else(|| "Building the game".to_string());
            let fraction = ((finished as f32)
                + if active.is_some() {
                    p.fraction.clamp(0.0, 1.0)
                } else {
                    0.0
                })
                / total as f32;
            (fraction.clamp(0.0, 1.0), step)
        });
        let fraction = (start + (end - start) * overall)
            .max(highest)
            .clamp(start, end);
        highest = fraction;
        let percent = (fraction * 100.0).round() as i32;
        let message = concise(&message);
        if percent != last_percent || message != last_message {
            println!("progress {fraction:.2} {message}");
            let _ = std::io::stdout().flush();
            last_percent = percent;
            last_message = message;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// A progress line's text, with control characters replaced and long compiler lines shortened.
fn concise(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut cut = false;
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_control() {
            space = !out.is_empty();
            continue;
        }
        if space {
            if count >= 110 {
                cut = true;
                break;
            }
            out.push(' ');
            count += 1;
            space = false;
        }
        if count >= 110 {
            cut = true;
            break;
        }
        out.push(ch);
        count += 1;
    }
    if out.is_empty() {
        return "Building the game".into();
    }
    if cut {
        format!("{out}...")
    } else {
        out
    }
}

/// Text that stays on one line, for `wrong-input`.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn startup_intent_distinguishes_recomplauncher_from_standalone() {
        let path = args(&["--game", "my dump.nup"]);
        assert_eq!(
            startup_intent(&args(&[]), false),
            StartupIntent::Launcher
        );
        assert_eq!(
            startup_intent(&args(&[]), true),
            StartupIntent::Launcher
        );
        assert_eq!(
            startup_intent(&path, false),
            StartupIntent::Launcher,
            "standalone --game selects a dump for the launcher, it does not auto-start"
        );
        assert_eq!(
            startup_intent(&path, true),
            StartupIntent::Direct {
                game: GameArg::Path("my dump.nup".into())
            }
        );
        assert_eq!(
            startup_intent(&args(&["--game=my dump.nup"]), true),
            StartupIntent::Direct {
                game: GameArg::Path("my dump.nup".into())
            }
        );
        assert!(startup_intent(&args(&["--direct"]), false).is_direct());
        assert_eq!(
            startup_intent(&args(&["--game"]), true),
            StartupIntent::Direct {
                game: GameArg::Missing
            },
            "a RecompLauncher start with a missing path is a direct-start error, not a saved-game launch"
        );
        assert_eq!(
            startup_intent(&args(&["--prepare", "--game", "x"]), true),
            StartupIntent::Launcher
        );
    }

    #[test]
    fn fallback_selection_keeps_saved_state_for_invalid_input_and_retries_valid_runtime_failures() {
        let mut config = Config::default();
        config.paths.game_root = "/saved/game".into();
        let args = args(&["--game", "/definitely/missing/emblemweave-dump"]);
        apply_fallback_selection(&mut config, &args, &DirectFailure::input("bad input"));
        assert_eq!(config.paths.game_root, "/saved/game");
        apply_fallback_selection(&mut config, &args, &DirectFailure::runtime("build failed"));
        assert_eq!(
            config.paths.game_root, "/saved/game",
            "a path that no longer validates must not replace the saved selection"
        );
    }

    #[test]
    fn direct_config_rejects_bad_input_without_changing_the_saved_selection() {
        let mut config = Config::default();
        let missing = std::env::temp_dir().join("emblemweave-not-a-real-dump-path");
        let err = resolve_direct_config(
            &mut config,
            &args(&["--game", missing.to_str().unwrap()]),
        )
        .unwrap_err();
        assert!(err.contains("is not there"), "{err}");
        assert_eq!(config.paths.game_root, "");

        let err = resolve_direct_config(&mut config, &args(&["--game"])).unwrap_err();
        assert!(err.contains("has no game path"), "{err}");
        let err = resolve_direct_config(&mut config, &args(&["--direct"])).unwrap_err();
        assert!(err.contains("No game copy is selected"), "{err}");
    }

    /// A normal run returns when the game exits, and a second launch uses the same path again.
    #[test]
    fn waited_game_runs_support_repeated_launches() {
        for _ in 0..2 {
            let running_calls = std::cell::Cell::new(0);
            let watch_calls = std::cell::Cell::new(0);
            let result = await_game(
                Duration::from_millis(100),
                Duration::from_millis(50),
                Duration::from_millis(1),
                || {
                    let n = running_calls.get() + 1;
                    running_calls.set(n);
                    n <= 2
                },
                || {
                    let n = watch_calls.get() + 1;
                    watch_calls.set(n);
                    n <= 3
                },
                || None,
            );
            assert!(result.is_ok(), "{result:?}");
        }
    }

    #[test]
    fn game_boot_failure_returns_the_watcher_reason() {
        let watch_calls = std::cell::Cell::new(0);
        let result = await_game(
            Duration::from_millis(100),
            Duration::from_millis(50),
            Duration::from_millis(1),
            || false,
            || {
                let n = watch_calls.get() + 1;
                watch_calls.set(n);
                n <= 2
            },
            || None,
        );
        let err = result.unwrap_err();
        assert!(err.contains("exited before it kept running"), "{err}");
    }

    #[test]
    fn a_started_game_that_crashes_returns_a_crash_notice() {
        let running_calls = std::cell::Cell::new(0);
        let watch_calls = std::cell::Cell::new(0);
        let failure_calls = std::cell::Cell::new(0);
        let result = await_game(
            Duration::from_millis(100),
            Duration::from_millis(50),
            Duration::from_millis(1),
            || {
                let n = running_calls.get() + 1;
                running_calls.set(n);
                n <= 2
            },
            || {
                let n = watch_calls.get() + 1;
                watch_calls.set(n);
                n <= 2
            },
            || {
                let n = failure_calls.get() + 1;
                failure_calls.set(n);
                (n == 1)
                    .then(|| "the game did not keep running: crash during startup".to_string())
            },
        );
        let err = result.unwrap_err();
        assert!(err.contains("crash during startup"), "{err}");
    }

    #[test]
    fn runtime_initialization_failure_is_reported_when_the_process_never_appears() {
        let result = await_game(
            Duration::from_millis(5),
            Duration::from_millis(5),
            Duration::from_millis(1),
            || false,
            || true,
            || None,
        );
        let err = result.unwrap_err();
        assert!(err.contains("did not appear after launch"), "{err}");
    }

    #[test]
    fn a_watcher_failure_notice_explains_a_process_that_never_appeared() {
        let result = await_game(
            Duration::from_millis(100),
            Duration::from_millis(50),
            Duration::from_millis(1),
            || false,
            || false,
            || Some("the game did not keep running: engine initialization failed".into()),
        );
        let err = result.unwrap_err();
        assert!(err.contains("engine initialization failed"), "{err}");
    }

    #[test]
    fn progress_text_is_one_short_line() {
        assert_eq!(concise("Building\n  the game\tnow"), "Building the game now");
        assert_eq!(concise("   "), "Building the game");
        let long = "x".repeat(200);
        let short = concise(&long);
        assert!(short.ends_with("..."));
        assert_eq!(short.trim_end_matches('.').chars().count(), 110);
    }

    #[test]
    fn wrong_input_reason_is_on_one_line() {
        assert_eq!(one_line("that path\ris not\nthere"), "that path is not there");
    }

    #[test]
    fn an_old_marker_without_copy_and_build_stamps_is_not_current() {
        let expected = Marker {
            version: env!("CARGO_PKG_VERSION").to_string(),
            game: "C:/games/few".into(),
            copy: "10-1;20-2;none".into(),
            build: "30-3".into(),
        };
        let current = serde_json::to_string(&expected).unwrap();
        assert!(marker_matches(&current, &expected));
        let old = format!(
            "{{\"version\":\"{}\",\"game\":\"C:/games/few\"}}",
            env!("CARGO_PKG_VERSION")
        );
        assert!(!marker_matches(&old, &expected));
        let other_copy = Marker {
            copy: "11-1;20-2;none".into(),
            ..expected
        };
        assert!(!marker_matches(&current, &other_copy));
    }

    #[test]
    fn build_failures_that_need_preparation_are_recognized() {
        assert!(build_retry_needed(
            "the active ExeFS patches have changed since the last build: press Build the game, then Play again"
        ));
        assert!(build_retry_needed(
            "this game folder's engine needs an extracted overlay for the packed files in this package: press Play again"
        ));
        assert!(!build_retry_needed(
            "The graphics settings could not be written, so the game was not started"
        ));
    }
}
