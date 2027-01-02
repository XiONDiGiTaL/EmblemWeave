//! EmblemWeave: the native PC recompilation launcher for Fire Emblem:
//! Fortune's Weave, by XiØN.
//!
//! The launcher is the product interface to the recompilation system: it
//! locates and validates the user's own game data, decodes and recompiles the
//! game's code, runs the runtime, and reports exactly how far it gets. It never
//! claims more than the runtime delivers: Play stays unavailable until the game
//! can present a frame.

#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "android")]
mod android_saf;
mod build_notes;
mod build_versioning;
mod build_versioning_cli;
mod cheats;
mod compat;
mod compat_runtime;
mod components;
mod config;
mod controller;
mod cpu;
mod crash;
mod crash_report;
#[cfg(target_os = "linux")]
mod dep_manager;
mod deps;
mod desktop_entry;
mod device;
mod discord;
mod dlc;
mod engine;
#[cfg(windows)]
mod exe_icon;
mod extensions;
mod fonts;
mod fx_library;
mod gamedata;
mod gamescope;
mod gpu;
mod handheld;
mod hostimport;
mod i18n;
mod ingame;
mod issue_report;
mod jobs;
mod labb;
#[cfg(target_os = "linux")]
mod linux;
mod logo;
mod manifest;
mod memory;
mod modclass;
mod modmanifest;
mod mods;
mod modweave;
mod object_store;
mod object_store_cli;
mod onboarding;
mod pad;
#[cfg(target_os = "linux")]
mod pad_linux;
mod pages;
mod patches;
mod perf;
mod performance;
mod pickers;
mod pipeline_cache;
mod pipeline_cache_cli;
mod platform;
mod player_build;
mod playtest;
mod portable;
mod portraits;
mod process;
mod provision;
mod recomplaunch;
mod report;
mod retranslation;
mod reweaver;
mod romfs_store;
mod runtime_report;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod saf;
mod save_states;
mod savefile;
mod saves;
mod scan_helper;
mod shell;
mod sites;
mod snapshots;
mod startup;
mod startup_overlay;
mod storage_manager;
mod storage_manager_cli;
mod theme;
mod toolchain;
mod toolchain_manager;
mod trinity_bundle;
mod trinity_settings;
mod trinity_update;
mod updater;
mod upscalers;
mod video_hw;
mod vk_layer_download;
mod vk_layers;
mod widgets;

use config::Config;
use eframe::egui::{self};
use gamedata::GameData;
use jobs::{Job, JobKind, JobResult};
use pages::{Page, PageLink, PageSection};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use widgets::Tone;

/// One line of the activity feed.
pub struct Activity {
    pub at: String,
    pub text: String,
    pub tone: Tone,
}

/// A slot a background thread leaves its result in.
type Slot<T> = std::sync::Arc<std::sync::Mutex<Option<Result<T, String>>>>;

/// What the About page says about updates.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Ready(Box<updater::Release>),
    UpToDate(String),
    Failed(String),
    /// The check worked but writing or swapping the release did not.
    InstallFailed(String),
    Downloading,
}

#[derive(Default)]
pub struct Updating {
    pub state: UpdateState,
    slot: Option<Slot<updater::Release>>,
    install: Option<Slot<std::path::PathBuf>>,
    /// The replacement is unpacked: close so the script can swap the files.
    pub restart: bool,
}

pub struct Toast {
    pub text: String,
    pub tone: Tone,
    pub until: Instant,
    /// The one thing worth doing about what the toast says, when there is one (a failed build can be started again from here).
    pub action: Option<ToastAction>,
}

#[derive(Debug, Clone, Copy)]
pub enum ToastAction {
    BuildAgain,
    InstallUpdate,
    /// Translate only the shader blocks the cache lacks, then start the game again.
    TranslateMissing,
}

/// The buttons on an automatic crash report notification.
#[derive(Debug, Clone, Copy)]
enum CrashNoticeAction {
    Troubleshooter,
    Copy,
    OpenLocation,
    Dismiss,
    SafeGraphics,
}

impl ToastAction {
    fn label(self) -> &'static str {
        match self {
            ToastAction::BuildAgain => "Build again",
            ToastAction::InstallUpdate => "Update now",
            ToastAction::TranslateMissing => "Translate the missing shaders",
        }
    }

    fn translated_label(self) -> String {
        crate::i18n::tr(self.label())
    }
}

#[derive(Debug, PartialEq)]
enum ReadyUpdateToast {
    Install(String),
    Notice(String),
}

/// Choose the toast for a ready release. Only a copy that has an archive for this system and can
/// replace itself gets the one-click install action; the other copies get a plain notice.
fn ready_update_toast(rel: &updater::Release, install_supported: bool) -> ReadyUpdateToast {
    if rel.asset_for_platform().is_none() {
        ReadyUpdateToast::Notice(format!(
            "EmblemWeave {} is available from its release page",
            rel.tag
        ))
    } else if install_supported {
        ReadyUpdateToast::Install(format!("EmblemWeave {} is available", rel.tag))
    } else {
        ReadyUpdateToast::Notice(format!(
            "EmblemWeave {} is available; open About > Updates to update this copy",
            rel.tag
        ))
    }
}

/// A question the user must answer before an action runs.
pub enum Confirm {
    ResetBindings,
    SafeGraphics,
    RestoreGraphics,
    CancelJob(JobKind),
    /// The player moved the master volume above 100%. The percentage is applied only after
    /// "I know the risks"; canceling restores the previous master volume.
    AudioBoost {
        pct: u32,
        previous: f32,
    },
    /// The current account save is empty while recoverable profiles/backups
    /// exist. Starting is allowed only after this explicit confirmation.
    EmptySave,
    /// One external fallback build folder selected in the Troubleshooter.
    RemoveBuildScratch(PathBuf),
    /// Decoded segment files already exist. Replacing them is allowed only
    /// after the new files pass validation.
    ReplaceDecoded,
    /// Put back the Graphics and Performance snapshot from before the first
    /// handheld or extension profile application.
    RestoreHandheld,
}

/// The master volume to keep after an above-100% warning: the requested boost when accepted,
/// otherwise the value from before the warning opened.
fn audio_boost_master(pct: u32, previous: f32, accepted: bool) -> f32 {
    if accepted {
        (pct as f32 / 100.0).clamp(0.0, 2.0)
    } else {
        previous
    }
}

pub struct App {
    pub config: Config,
    saved: String,
    last_save_check: Instant,
    pub page: Page,
    /// Bumped whenever navigation lands on a different page. Per-visit drawers
    /// use it so they open collapsed each time their page is entered.
    pub page_epoch: u32,
    /// A section on the current page to bring into view on its next draw.
    pub page_section: Option<PageSection>,
    /// The page the central scroll area was last laid out for, so a page opens
    /// at the top instead of inheriting the scroll position of the last one.
    page_seen: Option<Page>,
    pub game: GameData,
    pub jobs: Vec<Job>,
    pub last_boot: Option<(ew_boot::BootReport, u128)>,
    pub last_pipeline: Option<jobs::PipelineSummary>,
    pub last_job_log: Vec<String>,
    /// The file the last task's log was written to, for Diagnostics.
    pub last_job_log_path: Option<PathBuf>,
    pub activity: Vec<Activity>,
    pub toasts: Vec<Toast>,
    /// One-time WeaveCore migration notice shown near Play. ActionRequired
    /// blocks Play until migration succeeds.
    pub engine_notice: Option<weave_core::LauncherNotice>,
    /// Automatic crash reports waiting to be shown. A written report stays until
    /// the player dismisses it or opens the Troubleshooter.
    pub crash_notices: Vec<crate::crash_report::Notice>,
    pub confirm: Option<Confirm>,
    /// Set by the ReplaceDecoded confirmation and consumed by the decode job.
    decode_replace: bool,
    pub capture: Option<usize>,
    pub diag_tab: pages::diagnostics::Tab,
    pub diag_filter: String,
    pub lift_limit: usize,
    /// The Performance Lab's local page state, live run and saved history.
    pub lab: labb::Ui,
    /// `--boot-test`: start a boot test once game detection finishes.
    pub boot_on_start: bool,
    /// `--build-engine`: build the game with the engine once detection finishes.
    build_on_start: bool,
    /// Set when Play had to write a packed package's files first: the game starts when that finishes.
    play_after_repair: bool,
    /// Set when Play started a first build: the game starts when the build finishes.
    play_after_build: bool,
    /// Keep the selection until poll_jobs consumes the result, even if the worker has finished.
    #[cfg(target_os = "linux")]
    detecting_paths: Option<config::Paths>,
    #[cfg(target_os = "linux")]
    play_after_detection: bool,
    /// Set only by the EmptySave confirmation, and consumed by the next Play.
    allow_empty_play: bool,
    /// `--screenshot PATH`: save the window's own rendered frame and close.
    screenshot: Option<(std::path::PathBuf, u32)>,
    /// `--install-update [PATH]`: install the release the check finds, as if the card's button had been pressed. A run
    /// that points `EMBLEMWAVE_RELEASES_API` at a test release uses it; nothing else sets it. With a path, the launcher
    /// the update starts is given `--screenshot PATH`, so its own frame shows the restart without a click.
    install_on_start: bool,
    /// The path after `--install-update`, passed to the launcher the update starts.
    install_capture: Option<std::path::PathBuf>,
    /// `--restore-previous`: put the newest kept launcher back and restart, as the About card's button does. It lets a
    /// run check what Restore picks without a click.
    restore_on_start: bool,
    /// `--scroll`: the page's vertical offset in a screenshot run, so a row below the fold can be captured.
    capture_scroll: f32,
    /// `--hover TITLE`: a screenshot run puts the pointer on that mod's title,
    /// so its information card is drawn without touching the mouse.
    capture_hover: Option<String>,
    /// `--hover-into-card`: once the card is shown, put the pointer on it.
    capture_enter: bool,
    /// `--confirm TITLE`: a capture run shows that GameBanana row's "Install a
    /// second copy?" prompt, so the page's widest control cell is captured
    /// beside its own row without clicking Install. It is independent of
    /// `--hover`, so a baseline frame can hold the prompt still.
    capture_confirm: Option<String>,
    /// `--popup NAME`: a screenshot run draws that overview popup open, so its
    /// padding, width and footer alignment can be captured without a click.
    capture_popup: bool,
    /// The frame a capture run saves at. A package that takes a while to unpack
    /// needs more than the default.
    capture_frames: u32,
    /// `--open-unit N`: a screenshot run draws unit N's "class history,
    /// masteries and items" panel open, which is the only way a capture can show
    /// the item picker without a click. `open_unit` answers it only when
    /// `--screenshot` is set, and it never changes what the page saves.
    capture_unit: Option<usize>,
    /// Where the capture run's pointer is: the title's, then the card's.
    capture_pointer: Option<egui::Pos2>,
    /// The pointer moved onto the card: stop following the title.
    capture_entered: bool,
    applied: theme::Scheme,
    pub saves_ui: pages::saves::Ui,
    pub trouble_ui: pages::troubleshoot::Ui,
    pub mods_ui: pages::mods::Ui,
    /// Game Setup's add-on content packs and the import running.
    pub dlc_ui: dlc::Ui,
    pub trinity_ui: pages::trinity::Ui,
    pub reweaver_ui: pages::reweaver::Ui,
    pub cheats_ui: pages::cheats::Ui,
    /// The game's `[pad]` settings as the Controls page last read them.
    pub tuning: Option<pad::Tuning>,
    /// The last Performance settings before a Performance-page advisor Apply, for one-press Restore.
    pub performance_backup: Option<crate::config::Performance>,
    /// The launcher's own frame times.
    pub frames: perf::Frames,
    pub update: Updating,
    pub discord: discord::Presence,
    pub ingame: ingame::Ingame,
    pub log_ui: pages::log::Ui,
    /// A built engine found in an older copy of this launcher, offered on Overview until it is used or declined.
    pub reuse: Option<crate::engine::Existing>,
    /// Background channel for the async reuse offer detection.
    reuse_arc: std::sync::Arc<std::sync::Mutex<Option<crate::engine::Existing>>>,
    /// Cached build freshness, updated periodically in background.
    pub stale_build_cache: Option<crate::engine::BuildFreshness>,
    /// When the stale build cache was last refreshed.
    stale_build_cached_at: Option<Instant>,
    /// `--tour`: walk through the features by itself, for recordings.
    tour: Option<Instant>,
    tour_step: usize,
    /// The expandable background-task panel in the status strip.
    pub show_activity: bool,
    /// The one Overview panel open from the header or a status button.
    pub overview_popup: Option<crate::pages::overview::Popup>,
    /// The next Build changes popup starts its scroll body at the newest note, not where the last visit stopped.
    pub overview_popup_fresh: bool,
    /// Keep the hover preview open while the pointer crosses the gap between
    /// the status-bar hub and the panel. This is transient UI state, never
    /// written to config.
    pub activity_hover_until: Option<Instant>,
    /// Seen page, so opening a page from elsewhere reopens its navigation group.
    nav_last: Option<Page>,
    /// A Play succeeded and the launcher should minimize once this frame is done.
    minimize_after_play: bool,
    /// The always-on-top card shown while the game is booting.
    pub startup: startup_overlay::StartupOverlay,
    /// Detected platform, session and device signals, refreshed periodically.
    pub device: device::DeviceProfile,
    device_checked: Instant,
    /// Built-in and user extension entries plus their last discovery log.
    pub extensions: extensions::Registry,
    /// `--handheld` / `--desktop`: a per-run override of the saved mode.
    pub force_handheld: Option<bool>,
    /// Controller-first navigation state machine and its monotonic clock.
    pub controller_nav: controller::Nav,
    controller_clock: Instant,
    /// Time of the last controller action, used to poll faster while the
    /// player is actively navigating and slower when a desktop pad is idle.
    controller_last_action: Duration,
    pub controller_connected: bool,
    /// Pages visited before the current one, for controller Back.
    pub nav_history: Vec<Page>,
    /// The user extension waiting for a second Remove click on the Handheld page.
    pub remove_extension_armed: Option<String>,
    /// Ask the next frame for Tab after a controller page change or dialog.
    focus_reset: bool,
    /// Overlay state from the last frame, so closing a dialog can return
    /// keyboard/controller focus to the control that opened it.
    overlay_was_open: bool,
    focus_before_overlay: Option<egui::Id>,
    /// When the last redraw started, for the frame cap in `update`.
    last_frame: Instant,
}

/// Apply the startup selection to an in-memory config: a failed direct start keeps a
/// validated game selection for the Game Setup fallback, while a plain `--game` sets the
/// dump path for the normal launcher. Shared by `App::new` and the headless test seam.
fn apply_startup_selection(
    config: &mut Config,
    args: &[String],
    direct_failure: Option<&recomplaunch::DirectFailure>,
) {
    match direct_failure {
        Some(failure) => recomplaunch::apply_fallback_selection(config, args, failure),
        None => {
            if let Some(game) = startup::game_arg(args) {
                config.paths.game_root = game;
            }
        }
    }
}

/// Consume the direct-start failure and apply the matching startup selection. Shared by
/// `App::new` and the headless fallback test seam so both see the same state.
fn take_startup_fallback(
    config: &mut Config,
    args: &[String],
) -> Option<recomplaunch::DirectFailure> {
    let direct_failure = crate::recomplaunch::take_gui_error();
    apply_startup_selection(config, args, direct_failure.as_ref());
    direct_failure
}

/// The page a failed direct start opens on. Shared by `App::new` and the fallback test seam.
fn startup_error_page(direct_failure: Option<&recomplaunch::DirectFailure>) -> Option<Page> {
    direct_failure.map(|_| Page::Setup)
}

/// The warning `App::new` shows after a failed direct start. Shared with the fallback test seam.
fn startup_fallback_notice(failure: &recomplaunch::DirectFailure) -> String {
    format!(
        "EmblemWeave could not start directly, so the launcher opened: {}",
        failure.message
    )
}

fn clock() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3600, s % 3600 / 60, s % 60)
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> App {
        // main() runs startup_migration before the launcher starts. Take its
        // one-shot UI notice here; a successful notice is acknowledged at once.
        let engine_notice = weave_core::take_launcher_notice();
        let (mut config, mut warning) = Config::load();
        // Finish or roll back an import killed in an earlier process before any
        // page reads the save folder. Leaving it until Play would show an empty
        // current save and invite the player to start over.
        if let Some(save_dir) = Config::save_dir() {
            if let Err(e) = crate::saves::recover_interrupted_import(&save_dir) {
                let message = format!(
                    "An interrupted save import could not be resolved: {e}. Its staged copy and backups were left in place."
                );
                warning = Some(match warning {
                    Some(previous) => format!("{previous} {message}"),
                    None => message,
                });
            }
        }
        // A failed direct start falls back to the launcher. Remember why, so the window opens on
        // Game Setup with the reason. A rejected input keeps the saved selection; a runtime
        // failure keeps a validated selection in memory for retry without writing config.json.
        let startup_args: Vec<String> = std::env::args().collect();
        let direct_failure = take_startup_fallback(&mut config, &startup_args);
        config.lab.normalize();
        i18n::set_language(config.ui_language);
        config.fonts.normalize();
        theme::install_font_provider(&cc.egui_ctx, config.ui_language);
        theme::configure_fonts(&cc.egui_ctx, &config.fonts, config.ui_language);
        // An older release carried the upstream Tauri launcher beside the engine.
        // The updated launcher removes that folder in the background; the engine
        // sources beside it are left untouched.
        std::thread::spawn(crate::engine::remove_legacy_launcher);
        if !config.onboarding.introduced {
            config.onboarding.introduced = true;
            // A configuration with game paths belongs to someone who used the
            // launcher before this guide existed. Do not greet them with
            // first-run setup; Overview can reopen it when they want it.
            if !config.paths.game_root.trim().is_empty() || !config.paths.exefs.trim().is_empty() {
                config.onboarding.completed = true;
            }
        }
        if config.theme_follows_system {
            config.theme = theme::system_scheme();
        }
        theme::apply(&cc.egui_ctx, config.theme);
        let saved = serde_json::to_string(&config).unwrap_or_default();
        let last_boot = Config::dir()
            .map(|d| d.join("last-boot.json"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .map(|_| ());
        // An older updater moved only the executable out of its download. Finish that release before any background
        // thread reads the engine; a release this version downloaded still has its executable and was already overlaid.
        // RecompLauncher owns its installs: nothing in that install folder is finished, moved or rewritten here.
        let managed = crate::updater::managed_by_recomplauncher();
        let repaired = if managed {
            None
        } else {
            crate::updater::current_exe().and_then(|exe| {
                let install = exe.parent()?.to_path_buf();
                let engine = crate::engine::root()
                    .unwrap_or_else(|| install.join("engine").join(weave_core::ENGINE_DIR));
                Some(crate::updater::finish_interrupted_update(&install, &engine))
            })
        };
        // The previous build is kept in `backups\`; one an older version wrote beside the launcher moves in here, so
        // the install root never collects `.old` files.
        if !managed {
            crate::updater::migrate_legacy_backup();
        }
        // Quiver Launcher updates by merging a release over this folder. It keeps the compiled game, but it cannot
        // write the carry marker this launcher's updater writes. Recognize its install record before the stale check
        // below (a hand overlay has no such record and keeps the warning).
        crate::engine::adopt_quiver_carried_build();
        // The game's taskbar icon comes from weavecore.exe, which a build or the
        // engine can replace: make it ours again at every start, off the render
        // thread because the executable is rewritten on disk. Refresh the build
        // stamp in the same thread afterwards: branding moves the executable's
        // mtime, and refreshing first would leave the ini older than the binary.
        std::thread::spawn(|| {
            let _ = crate::engine::brand_game();
            let _ = crate::engine::refresh_build_stamp();
        });
        // The dependency report takes a second (vswhere, dotnet, vcvars) and
        // every page reads it from the cache; nothing else fills it at start.
        std::thread::spawn(|| crate::deps::warm());
        // A failed or interrupted update used to leave its download behind in
        // %TEMP%. It is never needed by the running launcher, so clear it at
        // startup; saves, profiles, mods and the engine build live elsewhere.
        // If finishing it above failed, keep the release so the next start can retry.
        let keep_cache = matches!(&repaired, Some(Err(_)));
        std::thread::spawn(move || {
            if !keep_cache {
                let _ = crate::updater::clean_cache();
            }
        });
        // A fresh copy has no build of its own. Find one already on the PC (an older copy beside this one, or a checkout an
        // earlier copy's `engine.txt` names) and offer it before the player is asked to compile the engine again.
        // Run in background to avoid blocking startup on filesystem scans.
        let reuse_arc = std::sync::Arc::new(std::sync::Mutex::new(None::<crate::engine::Existing>));
        let reuse_clone = reuse_arc.clone();
        let config_clone = config.clone();
        std::thread::spawn(move || {
            if let Some(e) = crate::engine::existing_build() {
                if !config_clone
                    .reuse_dismissed
                    .contains(&e.root.display().to_string())
                {
                    *reuse_clone.lock().unwrap() = Some(e);
                }
            }
        });

        let lab = labb::Ui::load(&config);
        // The release carries Trinity in the launcher itself for Windows and native
        // Linux. Install, repair or apply a staged update before any page lists
        // mods; the runtime's code-mod loader then starts it on the next Play.
        let trinity = trinity_bundle::ensure_installed();
        // The shared-asset composition tool travels the same way, so a clean install does not need a
        // Trinity build to answer the Conflicts panel.
        #[cfg(windows)]
        let modweave = modweave::ensure_installed();
        // The compatibility tool travels the same way, on every platform: the Mods page runs it to
        // describe a package, so a clean install needs no Trinity build for that either.
        let compat_tool = compat::ensure_installed();
        let device = crate::device::detect();
        let extensions =
            crate::extensions::Registry::discover(Config::dir(), &config.extensions, &device);
        let mut app = App {
            stale_build_cache: None,
            stale_build_cached_at: None,
            applied: config.theme,
            config,
            saved,
            last_save_check: Instant::now(),
            page: Page::Overview,
            page_epoch: 0,
            page_seen: None,
            page_section: None,
            game: GameData::default(),
            jobs: Vec::new(),
            last_boot: None,
            last_pipeline: None,
            last_job_log: Vec::new(),
            last_job_log_path: None,
            activity: Vec::new(),
            toasts: Vec::new(),
            engine_notice,
            crash_notices: Vec::new(),
            confirm: None,
            decode_replace: false,
            capture: None,
            diag_tab: pages::diagnostics::Tab::Runtime,
            diag_filter: String::new(),
            lift_limit: 4000,
            lab,
            boot_on_start: false,
            build_on_start: false,
            play_after_repair: false,
            play_after_build: false,
            #[cfg(target_os = "linux")]
            detecting_paths: None,
            #[cfg(target_os = "linux")]
            play_after_detection: false,
            allow_empty_play: false,
            screenshot: None,
            install_on_start: false,
            install_capture: None,
            restore_on_start: false,
            capture_scroll: 0.0,
            capture_hover: None,
            capture_enter: false,
            capture_confirm: None,
            capture_popup: false,
            capture_frames: 90,
            capture_unit: None,
            capture_pointer: None,
            capture_entered: false,
            saves_ui: Default::default(),
            trouble_ui: Default::default(),
            mods_ui: Default::default(),
            dlc_ui: Default::default(),
            trinity_ui: Default::default(),
            reweaver_ui: Default::default(),
            cheats_ui: Default::default(),
            tuning: None,
            performance_backup: None,
            frames: Default::default(),
            update: Default::default(),
            discord: Default::default(),
            ingame: Default::default(),
            log_ui: Default::default(),
            reuse: None, // Will be populated by background thread
            reuse_arc,
            tour: None,
            tour_step: 0,
            show_activity: false,
            overview_popup: None,
            overview_popup_fresh: false,
            activity_hover_until: None,
            nav_last: None,
            minimize_after_play: false,
            startup: Default::default(),
            device,
            device_checked: Instant::now(),
            extensions,
            force_handheld: None,
            controller_nav: controller::Nav::new(),
            controller_clock: Instant::now(),
            controller_last_action: Duration::ZERO,
            controller_connected: false,
            nav_history: Vec::new(),
            remove_extension_armed: None,
            focus_reset: false,
            overlay_was_open: false,
            focus_before_overlay: None,
            last_frame: Instant::now(),
        };
        match trinity {
            Ok(Some(note)) => app.note(note, Tone::Accent),
            Ok(None) => {}
            Err(error) => app.notify(
                format!("Trinity code mod not installed: {error}"),
                Tone::Warn,
            ),
        }
        #[cfg(windows)]
        match modweave {
            Ok(Some(note)) => app.note(note, Tone::Accent),
            Ok(None) => {}
            Err(error) => app.notify(
                format!("trinity-modweave not installed: {error}"),
                Tone::Warn,
            ),
        }
        match compat_tool {
            Ok(Some(note)) => app.note(note, Tone::Accent),
            Ok(None) => {}
            Err(error) => app.notify(format!("trinity-compat not installed: {error}"), Tone::Warn),
        }
        match repaired {
            Some(Ok(n)) if n > 0 => app.note(
                format!("Finished the previous update: {n} release files written"),
                Tone::Accent,
            ),
            Some(Err(e)) => app.notify(
                format!("The previous update could not finish: {e}"),
                Tone::Warn,
            ),
            _ => {}
        }
        // A direct start that could not launch opens the normal launcher on Game Setup, with the
        // saved game selection preserved, so the player can fix the input.
        if let Some(page) = startup_error_page(direct_failure.as_ref()) {
            app.open(page);
        }
        // Command line: `--page <name>` opens a page, `--boot-test` runs the
        // boot test as soon as the game data is detected.
        let args: Vec<String> = std::env::args().collect();
        // The Find Units helper is a single-use child of the launcher, not a GUI run (#76): it owns the
        // ReadProcessMemory loop so the launcher can terminate it when a read never returns.
        if args.len() >= 6 && args[1] == scan_helper::HELPER_ARG {
            let pid: u32 = args[2].parse().unwrap_or(0);
            let timeout: f64 = args[3].parse().unwrap_or(30.0);
            let cap: u64 = args[4].parse().unwrap_or(0);
            let threads: usize = args[5].parse().unwrap_or(0);
            std::process::exit(scan_helper::helper_main(pid, timeout, cap, threads));
        }
        // A screenshot/layout run can pin the UI scale and the page's scroll
        // position, so the same row is captured at 100 % and 200 %.
        if let Some(scale) = capture_scale(&args) {
            cc.egui_ctx.set_zoom_factor(scale);
        }
        app.capture_scroll = capture_scroll(&args);
        for (i, a) in args.iter().enumerate() {
            match a.as_str() {
                "--boot-test" => app.boot_on_start = true,
                "--build-engine" => app.build_on_start = true,
                "--handheld" => app.force_handheld = Some(true),
                "--desktop" => app.force_handheld = Some(false),
                "--tour" => {
                    app.tour = Some(Instant::now());
                    // The recorded tour visits every page, including the ones
                    // Standard mode normally hides. Tour settings are not saved.
                    app.config.interface_mode = crate::config::InterfaceMode::Advanced;
                }
                "--screenshot" => {
                    app.screenshot = args.get(i + 1).map(|p| (std::path::PathBuf::from(p), 0))
                }
                // `--inspect PATH` asks Trinity's bundled inspector about one
                // binary (for example a Windows DLL) and prints its bounded
                // portability report. The file is read, never executed.
                "--inspect" => {
                    if let Some(path) = args.get(i + 1) {
                        match compat::inspect_tool(std::path::Path::new(path)) {
                            Ok(text) => {
                                print!("{text}");
                                std::process::exit(0);
                            }
                            Err(e) => {
                                eprintln!("--inspect: {e}");
                                std::process::exit(1);
                            }
                        }
                    }
                }
                // `--compat PATH` asks Trinity's compatibility service what a
                // package holds and prints its answer: the same report the
                // Mods page shows, for a script or a bug report. Exit 0 when
                // the package can be installed, 2 when it cannot.
                "--compat" => {
                    if let Some(path) = args.get(i + 1) {
                        match compat::analyze(std::path::Path::new(path), None) {
                            Ok(report) => {
                                print!("{}", report.text());
                                std::process::exit(if report.installable { 0 } else { 2 });
                            }
                            Err(e) => {
                                eprintln!("--compat: {e}");
                                std::process::exit(1);
                            }
                        }
                    }
                }
                // `--preview PATH` prints what the launcher makes of a package
                // and exits: the same classification the Mods page shows, for
                // a script or a bug report.
                "--preview" => {
                    if let Some(path) = args.get(i + 1) {
                        match mods::prepare(std::path::Path::new(path), mods::Info::default()) {
                            Ok(p) => {
                                println!("{}", preview_text(&p));
                                p.discard();
                                std::process::exit(0);
                            }
                            Err(e) => {
                                eprintln!("--preview: {e}");
                                std::process::exit(1);
                            }
                        }
                    }
                }
                // `--drop PATH` imports a package as if it had been dropped on
                // the Mods page: what a capture run uses to show the review.
                "--drop" => {
                    if let Some(path) = args.get(i + 1) {
                        app.page = Page::Mods;
                        app.mods_ui
                            .pending_drop
                            .push(std::path::PathBuf::from(path));
                    }
                }
                "--hover" => app.capture_hover = args.get(i + 1).cloned(),
                "--hover-into-card" => app.capture_enter = true,
                "--confirm" => app.capture_confirm = args.get(i + 1).cloned(),
                // `--popup NAME` draws one overview popup in a capture run:
                // quickhelp, whatsnew, gamestatus, buildstatus, buildchanges
                // or setupguide.
                "--popup" => {
                    let kind = match args.get(i + 1).map(|s| s.to_ascii_lowercase()).as_deref() {
                        Some("quickhelp") | Some("quick-help") | Some("help") => {
                            Some(crate::pages::overview::Popup::QuickHelp)
                        }
                        Some("whatsnew") | Some("whats-new") => {
                            Some(crate::pages::overview::Popup::WhatsNew)
                        }
                        Some("gamestatus") | Some("game-status") => {
                            Some(crate::pages::overview::Popup::GameStatus)
                        }
                        Some("buildstatus") | Some("build-status") => {
                            Some(crate::pages::overview::Popup::BuildStatus)
                        }
                        Some("buildchanges") | Some("build-changes") => {
                            Some(crate::pages::overview::Popup::BuildChanges)
                        }
                        Some("setupguide") | Some("setup-guide") => {
                            Some(crate::pages::overview::Popup::SetupGuide)
                        }
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        app.overview_popup = Some(kind);
                        app.overview_popup_fresh = true;
                        app.capture_popup = true;
                    }
                }
                "--open-unit" => app.capture_unit = args.get(i + 1).and_then(|n| n.parse().ok()),
                // `--screenshot-after N` saves the capture at frame N: a real
                // archive takes longer to unpack than the 90-frame default.
                "--screenshot-after" => {
                    app.capture_frames = args.get(i + 1).and_then(|n| n.parse().ok()).unwrap_or(90)
                }
                // The path is optional and is handed to the new launcher as `--screenshot`, so the window the update
                // opens draws itself and saves that frame.
                "--install-update" => {
                    app.install_on_start = true;
                    app.install_capture = args
                        .get(i + 1)
                        .filter(|p| !p.starts_with("--"))
                        .map(std::path::PathBuf::from);
                }
                "--restore-previous" => app.restore_on_start = true,
                // `--install PATH` runs an import for a capture run: the same
                // prepare and install the review dialog calls, without a click.
                "--install" => {
                    if let Some(path) = args.get(i + 1) {
                        let path = std::path::PathBuf::from(path);
                        if let Some(dir) = mods::dir() {
                            match mods::prepare(&path, mods::Info::default()) {
                                Ok(p) => {
                                    let picks: Vec<usize> = (0..p.choices.len()).collect();
                                    let r = mods::existing_match(&p, &mods::list(&dir))
                                        .map(|old| mods::finish_update(&p, p.recommended(), &old))
                                        .unwrap_or_else(|| mods::finish(&p, &picks, &dir));
                                    eprintln!("--install {}: {r:?}", path.display());
                                    p.discard();
                                }
                                Err(e) => eprintln!("--install {}: {e}", path.display()),
                            }
                        }
                        app.page = Page::Mods;
                    }
                }
                "--gpu-list" => {
                    if let Some(spec) = args.get(i + 1) {
                        match parse_capture_devices(spec) {
                            Ok(devices) => {
                                if !crate::gpu::set_for_capture(devices) {
                                    eprintln!("--gpu-list: the Vulkan device scan already started");
                                }
                            }
                            Err(e) => eprintln!("--gpu-list: {e}"),
                        }
                    }
                }
                "--page" => {
                    if let Some(name) = args.get(i + 1) {
                        if let Some(p) = Page::ALL.iter().find(|p| {
                            p.label()
                                .eq_ignore_ascii_case(name.replace('-', " ").as_str())
                        }) {
                            app.open(*p);
                        }
                    }
                }
                // Capture runs can show each Lab tab without driving the
                // window; it has no effect on saved settings.
                "--lab-tab" => {
                    if let Some(name) = args.get(i + 1) {
                        app.lab.tab = match name.to_ascii_lowercase().as_str() {
                            "benchmark" => labb::Tab::Benchmark,
                            "optimization" | "optimize" => labb::Tab::Optimize,
                            _ => labb::Tab::Profile,
                        };
                    }
                }
                _ => {}
            }
        }
        // A capture run that names a GameBanana row has to have the listing: the page loads it on
        // request, so a screenshot run asks for it up front instead of capturing an empty section.
        if app.screenshot.is_some() && app.capture_hover.is_some() {
            pages::mods::load_gamebanana(&mut app);
        }
        let _ = last_boot;
        if app.config.discord.enabled {
            app.discord.start_launcher();
        }
        if let Some(w) = warning {
            app.notify(w, Tone::Warn);
        }
        // A swap script that could not replace the running launcher starts the old one and leaves a note instead of
        // disappearing. Say what happened once, then clear it so a successful start is not followed by it every time.
        if let Some(e) = crate::updater::take_failure() {
            app.notify(e, Tone::Bad);
        }
        app.note("Launcher started", Tone::Neutral);
        if let Some(failure) = direct_failure {
            app.notify(startup_fallback_notice(&failure), Tone::Warn);
        }
        // Say this at startup, while the player is still on Overview. An older build still plays; the compare popup is
        // how a player decides whether a rebuild is worth it.
        if let Some(freshness) = crate::engine::build_freshness().filter(|f| f.needs_rebuild()) {
            let built = freshness.built.as_deref().unwrap_or("an older release");
            app.notify(
                format!("This game folder was built by {built}; it still plays. Overview can compare what a rebuild would change."),
                Tone::Neutral,
            );
        }
        app.start(JobKind::Detect);
        // Started from RecompLauncher, which installs the releases itself.
        if app.config.updates.check && !updater::managed_by_recomplauncher() {
            app.check_updates();
        }
        app
    }

    pub fn note(&mut self, text: impl Into<String>, tone: Tone) {
        let text = crate::i18n::tr(&text.into());
        // The crash report carries the last few of these.
        crate::crash::note(&text);
        self.activity.push(Activity {
            at: clock(),
            text,
            tone,
        });
        if self.activity.len() > 200 {
            self.activity.remove(0);
        }
    }

    pub fn notify(&mut self, text: impl Into<String>, tone: Tone) {
        let text = text.into();
        self.note(text.clone(), tone);
        self.toasts.push(Toast {
            text,
            tone,
            until: Instant::now() + Duration::from_secs(5),
            action: None,
        });
    }

    /// Open an external link in the default browser and show a toast if the
    /// system could not launch it.
    pub fn open_link(&mut self, url: &str) {
        if let Err(e) = crate::platform::open_url(url) {
            self.notify(e, Tone::Bad);
        }
    }

    /// A toast that carries the action that answers it, and stays long enough to be used.
    /// Offer the one-click shader repair after a run whose log said draws had no translated
    /// shader. The sentence is the one `--play` reports, word for word, so a player who never opens
    /// a terminal reads the same reason.
    pub fn offer_shader_repair(&mut self, lines: usize, first: &str) {
        if self.running(JobKind::ShaderRepair).is_some() {
            return;
        }
        let reason = crate::playtest::shader_skip_problem(lines, first);
        // The toast lasts a minute; the Activity list keeps the sentence after it is gone.
        self.note(reason.clone(), Tone::Warn);
        // Two runs in a minute offer the same repair: keep the newest card, not one card
        // per run, so the window never shows the same button twice.
        self.toasts
            .retain(|t| !matches!(t.action, Some(ToastAction::TranslateMissing)));
        self.notify_action(
            format!("{reason}. Translate only the missing shaders and start the game again?"),
            Tone::Warn,
            ToastAction::TranslateMissing,
        );
    }

    pub fn notify_action(&mut self, text: String, tone: Tone, action: ToastAction) {
        self.toasts.push(Toast {
            text,
            tone,
            until: Instant::now() + Duration::from_secs(60),
            action: Some(action),
        });
    }

    pub fn running(&self, kind: JobKind) -> Option<&Job> {
        self.jobs.iter().find(|j| j.kind == kind && !j.finished())
    }

    pub fn busy(&self) -> bool {
        self.jobs
            .iter()
            .any(|j| !j.finished() && j.kind != JobKind::Detect)
    }

    /// The configuration a Play or shader-preparation run uses. Auto-detected
    /// add-on content is written even when the optional path field is empty.
    fn play_config(&self) -> crate::config::Config {
        let mut config = self.config.clone();
        #[cfg(target_os = "linux")]
        crate::linux::use_detected_paths(&mut config, &self.game);
        if let Some(dlc) = &self.game.dlc {
            config.paths.dlc = dlc.display().to_string();
        }
        config
    }

    /// Ask to decode the main module. Existing decoded files are never
    /// replaced without an explicit confirmation.
    pub fn request_decode(&mut self) {
        if self.running(JobKind::Decode).is_some() {
            return;
        }
        if !self.game.has_main_module() {
            self.notify(
                "Choose game data with an ExeFS main module before decoding",
                Tone::Warn,
            );
            return;
        }
        if crate::jobs::decoded_output_exists() {
            self.confirm = Some(Confirm::ReplaceDecoded);
        } else {
            self.decode_replace = false;
            self.start(JobKind::Decode);
        }
    }

    /// Whether the selected game has the inputs a build needs. Kept in one place so Play, the
    /// guide and the manual Build action all agree on when a build can start.
    pub fn build_inputs_ready(&self) -> bool {
        self.game.exefs.is_some() && (self.game.nup.is_some() || self.game.romfs.is_some())
    }

    /// Whether a build can be requested right now (the updater is not rewriting the tree).
    pub fn can_start_build(&self) -> bool {
        self.update.state != UpdateState::Downloading && self.build_inputs_ready()
    }

    /// Start a build and answer whether one is now running. Used by Play, the first-run guide
    /// and Overview, so an automatic attempt is only recorded when the job was accepted.
    pub fn start_build(&mut self) -> bool {
        if self.running(JobKind::Engine).is_some() {
            return true;
        }
        if self.update.state == UpdateState::Downloading {
            self.notify(
                "The launcher is installing an update; it restarts when that finishes",
                Tone::Warn,
            );
            return false;
        }
        if !self.build_inputs_ready() {
            self.notify(
                "Choose the game data on Game Setup before building",
                Tone::Warn,
            );
            return false;
        }
        self.start(JobKind::Engine);
        self.running(JobKind::Engine).is_some()
    }

    /// Start a job of `kind` unless one is already running.
    pub fn start(&mut self, kind: JobKind) {
        let replace_decoded = std::mem::take(&mut self.decode_replace);
        if self.running(kind).is_some() {
            return;
        }
        #[cfg(target_os = "linux")]
        if kind == JobKind::ShaderRepair && self.detecting_paths.is_some() {
            self.play_after_repair = false;
            self.notify(
                "Wait for game detection to finish before repairing shaders.",
                Tone::Warn,
            );
            return;
        }
        // The updater is writing the engine sources; a build started now would read a half-updated tree. The update
        // closes and restarts the launcher, after which the usual build action is available again.
        if self.update.state == UpdateState::Downloading {
            self.notify(
                "The launcher is installing an update; it restarts when that finishes",
                Tone::Warn,
            );
            return;
        }
        #[cfg(target_os = "linux")]
        if kind == JobKind::Detect {
            if self.detecting_paths.is_some() {
                return;
            }
            self.detecting_paths = Some(self.config.paths.clone());
        }
        let job = match kind {
            JobKind::Detect => jobs::detect(&self.config),
            JobKind::Decode => match self.game.exefs.clone() {
                Some(exefs) => jobs::decode(exefs, replace_decoded),
                None => return self.notify("Choose the game folder before decoding", Tone::Warn),
            },
            JobKind::Pipeline => jobs::pipeline(self.game.clone(), self.lift_limit),
            JobKind::Boot => jobs::boot(&self.config, &self.game),
            JobKind::Engine => match (
                self.game.exefs.clone(),
                self.game.nup.clone().or_else(|| self.game.romfs.clone()),
            ) {
                (Some(exefs), Some(romfs)) => {
                    let dlc = self.game.dlc.clone();
                    // The setting is read when the build starts, so an A/B
                    // switch applies to this build even if auto-detection
                    // would choose a different target.
                    let forced_cpu = crate::cpu::forced(&self.config.build.cpu_variant);
                    jobs::spawn(JobKind::Engine, &engine::STAGES, move |ctx| {
                        engine::build(ctx, exefs, romfs, dlc, forced_cpu)
                    })
                }
                _ => {
                    return self.notify(
                        "Choose the game data on Game Setup before building",
                        Tone::Warn,
                    )
                }
            },
            JobKind::Shaders => jobs::prepare_shaders(&self.play_config()),
            #[cfg(target_os = "linux")]
            JobKind::ShaderRepair => jobs::repair_shaders(&self.play_config()),
            #[cfg(not(target_os = "linux"))]
            JobKind::ShaderRepair => jobs::repair_shaders(&self.config),
            JobKind::Repair => match self.game.nup.clone().or_else(|| self.game.romfs.clone()) {
                Some(romfs) => jobs::spawn(JobKind::Repair, engine::REPAIR_STAGES, move |ctx| {
                    engine::repair(ctx, romfs)
                }),
                None => {
                    return self.notify(
                        "Choose the game data on Game Setup before checking it",
                        Tone::Warn,
                    )
                }
            },
            JobKind::VideoRuntime => jobs::video_runtime(),
            JobKind::Upscalers { vendor, release } => jobs::upscalers(vendor, release),
            JobKind::Toolchain => jobs::toolchain(),
        };
        if kind != JobKind::Detect {
            self.note(format!("{} started", kind.title()), Tone::Accent);
        }
        self.jobs.push(job);
    }

    /// Whether the migration left an action that must finish before Play.
    pub fn engine_migration_blocked(&self) -> bool {
        matches!(
            self.engine_notice,
            Some(weave_core::LauncherNotice::ActionRequired { .. })
        )
    }

    /// Retry the startup migration from the notice near Play and refresh the
    /// engine lookup so a corrected install is found in this session.
    pub fn retry_engine_migration(&mut self) {
        let _ = weave_core::retry_launcher_migration();
        self.engine_notice = weave_core::take_launcher_notice();
        crate::platform::forget_resolved_folders();
        crate::engine::forget_root();
        if matches!(
            self.engine_notice,
            Some(weave_core::LauncherNotice::Migrated)
        ) {
            self.note("The installation now uses WeaveCore", Tone::Accent);
        }
    }

    /// Play, after preparing the game folder when it needs it: engines that stream packed files start directly, while an older game
    /// folder that still needs an extracted overlay runs the same check Game Setup offers and starts on its own when it finishes (issue #24).
    pub fn play(&mut self) {
        if self.engine_migration_blocked() {
            self.notify(
                "Finish the WeaveCore engine update before starting the game. Choose Retry migration near Play, or open Engine setup.",
                Tone::Warn,
            );
            return;
        }
        #[cfg(target_os = "linux")]
        if self.detecting_paths.is_some() {
            self.play_after_detection = true;
            return;
        }
        // Two copies share one dump, one save folder and one GPU, and that reads as lag spikes.
        // The native engine runs as "main", which the process-name check now recognizes.
        if crate::platform::game_running() {
            self.notify(
                "The game is already running. Close it before you start another copy: two copies share the game folder and the graphics card, which shows as lag spikes.",
                Tone::Warn,
            );
            return;
        }
        // A build already on its way from Play (or started from Overview) is the same work:
        // wait for it and continue into the game instead of starting a second build.
        if self.running(JobKind::Engine).is_some() {
            self.play_after_build = true;
            self.notify(
                "Building the game from your copy; it starts when the build finishes",
                Tone::Accent,
            );
            return;
        }
        // The preparation a fresh install needs is already running: it starts the game when it ends.
        if self.running(JobKind::Shaders).is_some() {
            self.play_after_repair = true;
            return;
        }
        // The shader repair is running: it starts the game when it ends and the cache is complete.
        if self.running(JobKind::ShaderRepair).is_some() {
            self.play_after_repair = true;
            return;
        }
        // A check already on its way (from Game Setup, or an earlier press of Play) is the same work: wait for it rather than starting twice.
        if self.running(JobKind::Repair).is_some() {
            self.play_after_repair = true;
            self.notify(
                "Writing the files this package keeps packed: the game starts when that finishes",
                Tone::Accent,
            );
            return;
        }
        // The first Play on a host that builds the game does the first build itself. Players do
        // not have to find the separate Build button: the build runs with progress here, and
        // Play resumes on its own when the executable is ready.
        if !engine::ready() {
            if !crate::platform::build_supported() {
                self.notify(
                    "The game engine is not built yet. Restore the engine from the release archive, or set its folder on Game Setup.",
                    Tone::Warn,
                );
                return;
            }
            self.play_after_build = true;
            self.notify(
                "Preparing the game for its first start: building it from your copy, then it starts",
                Tone::Accent,
            );
            if !self.start_build() {
                self.play_after_build = false;
            }
            return;
        }
        // A freshly extracted install has no uncompressed `main` and no shader cache yet. Both are
        // made from the player's own dump on this PC before the first start, or the game exits in
        // under a second or presents black frames.
        let config = self.play_config();
        if let Some(romfs) =
            engine::packed_package_without_overlay_for(&config, engine::root().as_deref())
        {
            self.play_after_repair = true;
            self.notify("This package keeps some of its files packed: writing them first, then the game starts", Tone::Accent);
            if self.game.nup.is_none() {
                self.game.nup = Some(romfs);
            }
            self.start(JobKind::Repair);
            return;
        }
        // A missing or empty account save beside recoverable profiles/backups
        // must not silently start a new game. Ask once; the confirmation sets
        // the one-shot permission the engine checks.
        if !self.allow_empty_play {
            if let Some(save_dir) = crate::config::Config::save_dir() {
                if let Some(note) = crate::saves::empty_namespace_blocker(&save_dir) {
                    self.confirm = Some(Confirm::EmptySave);
                    self.notify(note, Tone::Warn);
                    return;
                }
            }
        }
        if engine::play_needs_preparation(&config) {
            self.play_after_repair = true;
            self.notify(
                "Preparing the game for its first start: the main module and the shaders, then the game starts",
                Tone::Accent,
            );
            self.start(JobKind::Shaders);
            return;
        }
        let allow_empty = self.allow_empty_play;
        self.allow_empty_play = false;
        match engine::play(&config, allow_empty) {
            Ok(()) => {
                self.minimize_after_play = self.config.minimize_on_play;
                self.startup.begin();
                if self.config.mod_safe_mode {
                    self.notify(
                        "Starting Fire Emblem: Fortune's Weave in mod safe mode (code mods off)",
                        Tone::Ok,
                    );
                } else {
                    self.notify("Starting Fire Emblem: Fortune's Weave", Tone::Ok);
                }
            }
            Err(e) => self.notify(e, Tone::Bad),
        }
    }

    /// Collect finished jobs and apply their results.
    fn poll_jobs(&mut self) {
        let mut finished = Vec::new();
        self.jobs.retain(|j| {
            if j.finished() {
                finished.push((j.kind, j.progress.clone()));
                false
            } else {
                true
            }
        });
        for (kind, progress) in finished {
            let mut p = progress.lock().unwrap_or_else(|e| e.into_inner());
            if p.log_file.is_some() {
                self.last_job_log_path = p.log_file.clone();
            }
            if kind != JobKind::Detect {
                self.last_job_log = std::mem::take(&mut p.log);
            }
            if let Some(err) = p.failed.take() {
                // The log path travels with the failure: a report that says
                // "no log files are generated" is worse than one line of text.
                let where_ = p
                    .log_file
                    .as_ref()
                    .map(|f| format!(" [log: {}]", f.display()))
                    .unwrap_or_default();
                drop(p);
                let text = format!("{}: {err}{where_}", kind.title());
                // A failed build is the one failure with an obvious next step, and the step resets a broken build folder on its own, so the
                // message carries the button that runs it.
                if kind == JobKind::Engine {
                    self.notify_action(text, Tone::Bad, ToastAction::BuildAgain);
                } else {
                    self.notify(text, Tone::Bad);
                }
                if kind == JobKind::Engine {
                    self.play_after_build = false;
                }
                // A Play waiting on the check has to be dropped, or it would start the game after a failure.
                #[cfg(target_os = "linux")]
                if kind == JobKind::Detect {
                    self.detecting_paths = None;
                    self.play_after_detection = false;
                    self.game = GameData::default();
                }
                if matches!(kind, JobKind::Repair | JobKind::ShaderRepair) {
                    self.play_after_repair = false;
                }
                continue;
            }
            match p.result.take() {
                Some(JobResult::Detected(g)) => {
                    #[cfg(target_os = "linux")]
                    if self.detecting_paths.take().as_ref() != Some(&self.config.paths) {
                        drop(p);
                        self.start(JobKind::Detect);
                        continue;
                    }
                    self.game = *g;
                    #[cfg(target_os = "linux")]
                    if std::mem::take(&mut self.play_after_detection) {
                        drop(p);
                        self.play();
                    }
                }
                Some(JobResult::Decoded(dir)) => {
                    drop(p);
                    self.config.paths.decoded = dir.to_string_lossy().into_owned();
                    self.notify("Main module decoded and verified", Tone::Ok);
                    self.start(JobKind::Detect);
                }
                Some(JobResult::Pipeline(s)) => {
                    drop(p);
                    let tone = if s.verified.is_some_and(|(ok, n)| ok == n) {
                        Tone::Ok
                    } else {
                        Tone::Warn
                    };
                    let text = match (&s.report, s.verified) {
                        (Some(r), Some((ok, n))) => format!(
                            "Pipeline finished: {} functions, {ok}/{n} verified",
                            r.lifted_functions
                        ),
                        (Some(r), None) => format!(
                            "Pipeline finished: {} functions (native build not verified)",
                            r.lifted_functions
                        ),
                        _ => "Pipeline finished".to_string(),
                    };
                    self.last_pipeline = Some(*s);
                    self.notify(text, tone);
                }
                Some(JobResult::Engine(dir)) => {
                    drop(p);
                    self.stale_build_cache = None;
                    self.stale_build_cached_at = None;
                    let continue_play = std::mem::take(&mut self.play_after_build);
                    // A native Linux build changes which Trinity payload the game
                    // loads. Refresh the authoritative copy before the next Play.
                    let (message, tone) = match trinity_bundle::ensure_installed() {
                        Ok(Some(setup)) => (
                            format!("The game is built and ready to play ({}) · {setup}", dir.display()),
                            Tone::Ok,
                        ),
                        Ok(None) => (
                            format!("The game is built and ready to play ({})", dir.display()),
                            Tone::Ok,
                        ),
                        Err(error) => (
                            format!(
                                "The game is built and ready to play ({}), but Trinity setup failed: {error}",
                                dir.display()
                            ),
                            Tone::Warn,
                        ),
                    };
                    self.notify(message, tone);
                    if continue_play {
                        self.play();
                    }
                }
                Some(JobResult::Toolchain) => {
                    drop(p);
                    self.notify(
                        "The build toolchain is repaired. Press Rebuild when you are ready.",
                        Tone::Ok,
                    );
                }
                Some(JobResult::Shaders(blocks)) => {
                    drop(p);
                    self.notify(
                        format!("The game is ready: {blocks} shader blocks translated"),
                        Tone::Ok,
                    );
                    if std::mem::take(&mut self.play_after_repair) {
                        self.play();
                    }
                }
                Some(JobResult::ShaderRepair {
                    expected,
                    missing_before,
                    missing_after,
                }) => {
                    drop(p);
                    let text = engine::repair_summary(expected, missing_before, missing_after);
                    let waiting = std::mem::take(&mut self.play_after_repair);
                    // A start with blocks still missing would draw the same black window, so the
                    // game starts only when the cache is complete.
                    if missing_after == 0 {
                        self.notify(text, Tone::Ok);
                        if waiting {
                            self.play();
                        }
                    } else {
                        self.note(text, Tone::Warn);
                    }
                }
                Some(JobResult::Repaired(overlay)) => {
                    drop(p);
                    let text = match overlay {
                        Some(dir) => format!("Game folder ready: the packed files are read from {}", dir.display()),
                        None => "Game folder ready: the package is read where it lies, nothing to prepare".to_string(),
                    };
                    self.notify(text, Tone::Ok);
                    if std::mem::take(&mut self.play_after_repair) {
                        self.play();
                    }
                }
                Some(JobResult::Boot(report, ms)) => {
                    drop(p);
                    let text = format!("Runtime stopped: {}", report.stop.describe());
                    self.last_boot = Some((*report, ms));
                    self.notify(text, Tone::Accent);
                }
                Some(JobResult::VideoRuntime(dir)) => {
                    drop(p);
                    crate::engine::forget_sdk();
                    self.notify(
                        format!("D3D11VA runtime installed in {}. Enable it on Graphics when you want it.", dir.display()),
                        Tone::Ok,
                    );
                }
                Some(JobResult::Upscalers {
                    vendor,
                    release,
                    dir,
                    installed,
                    pruned,
                }) => {
                    drop(p);
                    crate::engine::forget_sdk();
                    let name = vendor
                        .releases()
                        .get(release)
                        .map(|r| r.name)
                        .unwrap_or(vendor.label());
                    let text = if installed == 0 && pruned == 0 {
                        format!(
                            "{} files were already installed and verified in {}",
                            vendor.label(),
                            dir.display()
                        )
                    } else if installed == 0 {
                        format!(
                            "{name} is now in use in {} ({} files of the other release removed). The next start uses it.",
                            dir.display(),
                            pruned
                        )
                    } else if pruned > 0 {
                        format!(
                            "{name} installed in {} ({} files, {} files of the other release removed). The next start uses it.",
                            dir.display(),
                            installed,
                            pruned
                        )
                    } else {
                        format!(
                            "{name} installed in {} ({} files). The next start uses it.",
                            dir.display(),
                            installed
                        )
                    };
                    self.notify(text, Tone::Ok);
                }
                None => {}
            }
        }
    }

    /// One step of `--tour`: pages and actions on a fixed timetable, then
    /// the launcher closes. Settings changed on the way are never saved.
    fn tour_frame(&mut self, ctx: &egui::Context) {
        let Some(start) = self.tour else { return };
        ctx.request_repaint_after(Duration::from_millis(30));
        let t = start.elapsed().as_secs_f32();
        let steps: [f32; 13] = [
            0.0, 3.5, 5.0, 9.0, 10.0, 14.0, 17.5, 21.0, 22.0, 23.5, 25.0, 26.5, 29.0,
        ];
        while self.tour_step < steps.len() && t >= steps[self.tour_step] {
            match self.tour_step {
                0 => self.open(Page::Overview),
                1 => self.open(Page::Saves),
                2 => {
                    let auto = Config::save_dir()
                        .map(|d| crate::saves::account_dir(&d).join("000").join("Auto"));
                    if let Some(a) = auto {
                        let _ = pages::saves::open_slot(self, &a);
                        self.saves_ui.scroll_to_editor = true;
                    }
                }
                3 => self.open(Page::Mods),
                4 => pages::mods::load_gamebanana(self),
                5 => self.open(Page::Cheats),
                6 => self.open(Page::Log),
                7 => self.open(Page::Appearance),
                8 => {
                    self.config.theme_follows_system = false;
                    self.config.theme = theme::Scheme::Arcade;
                }
                9 => {
                    self.config.theme_follows_system = false;
                    self.config.theme = theme::Scheme::Fe;
                }
                10 => {
                    self.config.theme_follows_system = false;
                    self.config.theme = theme::Scheme::Xion;
                }
                11 => self.open(Page::About),
                _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
            self.tour_step += 1;
        }
    }

    /// Ask GitHub for the newest release.
    pub fn check_updates(&mut self) {
        if updater::managed_by_recomplauncher() {
            return;
        }
        if self.update.slot.is_some() || self.update.state == UpdateState::Downloading {
            return;
        }
        self.update.state = UpdateState::Checking;
        let prerelease = self.config.updates.prerelease;
        let slot: Slot<updater::Release> = std::sync::Arc::new(std::sync::Mutex::new(None));
        let handle = slot.clone();
        std::thread::spawn(move || {
            *handle.lock().unwrap() = Some(updater::latest_for_channel(prerelease));
        });
        self.update.slot = Some(slot);
    }

    /// Download the release found, write the launcher, docs and engine sources over this install, and swap the launcher.
    ///
    /// A running build or repair is reading the same engine folder the update would replace, so the update waits for it
    /// rather than changing files underneath it. `data`, the built game, the fetched tools and the portable-storage choice
    /// are not part of the release and are preserved by [`updater::install`].
    pub fn install_update(&mut self) {
        if updater::managed_by_recomplauncher() {
            return;
        }
        if !updater::install_supported() {
            self.notify(updater::INSTALL_UNAVAILABLE, Tone::Warn);
            return;
        }
        let UpdateState::Ready(release) = self.update.state.clone() else {
            return;
        };
        if self
            .jobs
            .iter()
            .any(|j| !j.finished() && j.kind != JobKind::Detect)
        {
            self.notify(
                "Finish the current build or task before updating",
                Tone::Warn,
            );
            return;
        }
        self.update.state = UpdateState::Downloading;
        self.notify(
            format!("Downloading EmblemWeave {}…", release.tag),
            Tone::Accent,
        );
        let engine = crate::engine::root();
        let release_tag = release.tag.clone();
        let capture = self.install_capture.take();
        let slot: Slot<std::path::PathBuf> = std::sync::Arc::new(std::sync::Mutex::new(None));
        let handle = slot.clone();
        std::thread::spawn(move || {
            let dir = std::env::temp_dir().join("emblemweave-update");
            let r = updater::download(&release, &dir).and_then(|exe| {
                updater::install(
                    &exe,
                    engine.as_deref(),
                    true,
                    &release_tag,
                    capture.as_deref(),
                )
                .map(|()| exe)
            });
            *handle.lock().unwrap() = Some(r);
        });
        self.update.install = Some(slot);
    }

    fn present_ready_update(&mut self, rel: &updater::Release, install_supported: bool) {
        match ready_update_toast(rel, install_supported) {
            ReadyUpdateToast::Install(text) => {
                self.notify_action(text, Tone::Accent, ToastAction::InstallUpdate)
            }
            ReadyUpdateToast::Notice(text) => self.notify(text, Tone::Accent),
        }
    }

    fn poll_updates(&mut self, ctx: &egui::Context) {
        if let Some(slot) = self.update.slot.clone() {
            let done = slot.lock().unwrap().take();
            if let Some(r) = done {
                self.update.slot = None;
                self.update.state = match r {
                    Ok(rel) if updater::is_newer_than(&rel.tag, env!("CARGO_PKG_VERSION")) => {
                        if rel.tag == self.config.updates.skipped {
                            UpdateState::Idle
                        } else {
                            // A release with no archive for this system cannot be installed from here; the card offers its page instead.
                            // A mounted AppImage or unpacked AppDir cannot replace itself either: its card explains how to
                            // update, so the toast must not offer an Update now action that can only report that it cannot.
                            self.present_ready_update(&rel, updater::install_supported());
                            UpdateState::Ready(Box::new(rel))
                        }
                    }
                    Ok(rel) => UpdateState::UpToDate(rel.tag),
                    Err(e) => UpdateState::Failed(e),
                };
            }
        }
        if let Some(slot) = self.update.install.clone() {
            let done = slot.lock().unwrap().take();
            if let Some(r) = done {
                self.update.install = None;
                match r {
                    Ok(_) => {
                        self.update.restart = true;
                        self.notify(
                            "Installing the new version: the launcher restarts",
                            Tone::Ok,
                        );
                    }
                    Err(e) => {
                        self.notify(format!("The update failed: {e}"), Tone::Bad);
                        self.update.state = UpdateState::InstallFailed(e);
                    }
                }
            }
        }
        // `--install-update`: press the card's button once a newer release has been found, so a test release can be
        // installed without a click.
        if self.install_on_start {
            if matches!(self.update.state, UpdateState::Ready(_)) {
                self.install_on_start = false;
                self.install_update();
            }
        }
        // `--restore-previous`: press Restore on the About card, so a run can show which kept launcher it picks.
        if self.restore_on_start {
            self.restore_on_start = false;
            match updater::restore_previous() {
                Ok(()) => self.update.restart = true,
                Err(e) => self.notify(e, Tone::Bad),
            }
        }
        if self.update.restart {
            ctx.request_repaint();
        } else if self.update.state == UpdateState::Checking
            || self.update.state == UpdateState::Downloading
        {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn autosave(&mut self) {
        if self.tour.is_some() || self.screenshot.is_some() {
            return;
        }
        if self.last_save_check.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_save_check = Instant::now();
        let now = serde_json::to_string(&self.config).unwrap_or_default();
        if now != self.saved {
            let paths_changed = serde_json::to_string(&self.config.paths).ok()
                != serde_json::from_str::<Config>(&self.saved)
                    .ok()
                    .and_then(|c| serde_json::to_string(&c.paths).ok());
            match self.config.save() {
                Ok(()) => self.saved = now,
                Err(e) => {
                    self.saved = now;
                    self.notify(format!("Settings could not be saved: {e}"), Tone::Bad);
                }
            }
            if paths_changed {
                self.start(JobKind::Detect);
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.capture.is_some() {
            return;
        }
        let pages = Page::ALL;
        ctx.input(|i| {
            if i.modifiers.ctrl {
                for (n, key) in [
                    egui::Key::Num1,
                    egui::Key::Num2,
                    egui::Key::Num3,
                    egui::Key::Num4,
                    egui::Key::Num5,
                    egui::Key::Num6,
                    egui::Key::Num7,
                    egui::Key::Num8,
                    egui::Key::Num9,
                ]
                .into_iter()
                .enumerate()
                {
                    if i.key_pressed(key) {
                        if let Some(p) = pages
                            .get(n)
                            .filter(|p| p.available(self.config.interface_mode))
                        {
                            self.open(*p);
                        }
                    }
                }
            }
        });
    }

    fn overlays(&mut self, ctx: &egui::Context) {
        let p = self.config.theme.palette();
        // Toasts, newest at the bottom right.
        let mut clicked: Option<ToastAction> = None;
        self.toasts.retain(|t| t.until > Instant::now());
        if !self.toasts.is_empty() {
            egui::Area::new(egui::Id::new("toasts"))
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-18.0, -48.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    for t in &self.toasts {
                        egui::Frame::new()
                            .fill(p.surface)
                            .stroke(egui::Stroke::new(
                                1.0_f32,
                                theme::alpha(t.tone.color(&p), 160),
                            ))
                            .corner_radius(egui::CornerRadius::same(theme::RADIUS_M))
                            .inner_margin(egui::Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(420.0);
                                ui.label(crate::i18n::text(&t.text).size(13.5).color(p.ink));
                                if let Some(action) = t.action {
                                    ui.add_space(theme::SPACE_XS);
                                    if widgets::button(ui, &p, &action.translated_label(), true)
                                        .clicked()
                                    {
                                        clicked = Some(action);
                                    }
                                }
                            });
                        ui.add_space(6.0);
                    }
                });
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if let Some(action) = clicked {
            match action {
                ToastAction::BuildAgain => {
                    // One press answers the message that is still on screen.
                    self.toasts
                        .retain(|t| !matches!(t.action, Some(ToastAction::BuildAgain)));
                    self.start(JobKind::Engine);
                }
                ToastAction::InstallUpdate => {
                    self.toasts
                        .retain(|t| !matches!(t.action, Some(ToastAction::InstallUpdate)));
                    self.install_update();
                }
                ToastAction::TranslateMissing => {
                    self.toasts
                        .retain(|t| !matches!(t.action, Some(ToastAction::TranslateMissing)));
                    self.play_after_repair = true;
                    self.start(JobKind::ShaderRepair);
                }
            }
        }
        // Confirmation dialog.
        if let Some(confirm) = &self.confirm {
            let (title, body, action) = match confirm {
                Confirm::ResetBindings => ("Reset controls?", "Every binding returns to its default. This cannot be undone.", "Reset"),
                Confirm::SafeGraphics => (
                    "Reset graphics?",
                    "Resolution, window mode, upscaling, sharpening, shader settings and ReShade return to their safe defaults, and the game's own settings files are rewritten now. Cached shader and pipeline files are cleared and rebuilt on the next start. Saves, mods and game data are not touched. This is the first thing to try for a crash or black screen.",
                    "Reset graphics",
                ),
                Confirm::RestoreGraphics if self.config.low_memory_drifted() => (
                    "Restore the settings from before Low Memory?",
                    "Graphics settings changed after Low Memory was applied. Restoring the saved snapshot replaces those changes too. Audio, controls, saves and mods are untouched.",
                    "Restore anyway",
                ),
                Confirm::RestoreGraphics => (
                    "Restore the settings from before Low Memory?",
                    "Every graphics setting goes back to the value it had before the first Low Memory application. Audio, controls, saves and mods are untouched.",
                    "Restore",
                ),
                Confirm::RestoreHandheld if self.config.handheld_profile_drifted() => (
                    "Restore the settings from before the handheld profile?",
                    "Graphics or Performance settings changed after the profile was applied. Restoring the saved snapshot replaces those later edits too. Audio, controls, saves and mods are untouched.",
                    "Restore anyway",
                ),
                Confirm::RestoreHandheld => (
                    "Restore the settings from before the handheld profile?",
                    "Graphics and Performance return to the values they had before the first handheld or extension profile was applied. Audio, controls, saves and mods are untouched.",
                    "Restore",
                ),
                Confirm::CancelJob(k) => ("Stop this task?", k.title(), "Stop"),
                Confirm::AudioBoost { .. } => (
                    "Enable boost above 100%?",
                    "This raises the master volume above 100%, up to 200% (about +6 dB). Sustained loud output can damage speakers, headphones or your hearing. The engine's limiter prevents digital clipping, but it does not make a loud signal safe for your ears or your equipment. Start low and turn it up only as far as you need.",
                    "I know the risks",
                ),
                Confirm::EmptySave => (
                    "Start with an empty save?",
                    "The current save is empty, but profiles or backups still hold progress. Starting now lets the game create a new save; existing profiles and backups are not deleted. Load or restore one on Saves if you want that progress.",
                    "Start empty",
                ),
                Confirm::RemoveBuildScratch(_) => (
                    "Remove this build scratch folder?",
                    "This deletes one external fallback build folder. It is recreated if a later build needs a short path. The checkout, the normal game build, saves and mods are not touched. The folder is removed only if it still carries the launcher's .source marker.",
                    "Remove",
                ),
                Confirm::ReplaceDecoded => (
                    "Replace decoded segments?",
                    "Decoded segment files already exist in the launcher's work folder. New files replace them only after every segment matches the module header. If decoding fails, the existing files stay in place.",
                    "Replace",
                ),
            };
            let cancel_label = if matches!(confirm, Confirm::AudioBoost { .. } | Confirm::EmptySave)
            {
                "Cancel"
            } else {
                "Keep"
            };
            let decision = std::cell::Cell::new(None::<bool>);
            let shown = widgets::modal(
                ctx,
                &p,
                "confirm-action",
                title,
                "This action is applied to the current configuration.",
                480.0,
                |ui| {
                    ui.label(crate::i18n::text(body).color(p.body));
                },
                |ui| {
                    ui.horizontal(|ui| {
                        if widgets::button(ui, &p, action, true).clicked() {
                            decision.set(Some(true));
                        }
                        if widgets::button(ui, &p, cancel_label, true).clicked() {
                            decision.set(Some(false));
                        }
                    });
                },
            );
            if shown.close {
                decision.set(Some(false));
            }
            if let Some(yes) = decision.get() {
                if yes {
                    match self.confirm.take() {
                        Some(Confirm::ResetBindings) => {
                            self.config.input.bindings = config::default_bindings();
                            self.notify("Controls reset to their defaults", Tone::Ok);
                        }
                        Some(Confirm::SafeGraphics) => {
                            // ReShade is off in this profile: its layer loads before the
                            // engine and a bad preset can end the process before
                            // weavecore.log says why. The preset files stay for later.
                            match self.config.apply_safe_graphics() {
                                Ok(cleared) => self.notify(
                                    format!(
                                        "Graphics reset to safe defaults and written to the game's files; ReShade is off for this game. Cleared {cleared} cached shader/pipeline file(s); the next start rebuilds them."
                                    ),
                                    Tone::Ok,
                                ),
                                Err(e) => self.notify(
                                    format!(
                                        "Graphics reset in the launcher, but the game's settings could not be rewritten: {e}. The next Play will not start until the run folder can be written."
                                    ),
                                    Tone::Warn,
                                ),
                            }
                        }
                        Some(Confirm::RestoreGraphics) => {
                            if self.config.restore_low_memory() {
                                self.notify("Graphics settings restored from before Low Memory. The next Play writes them.", Tone::Ok);
                            } else {
                                self.notify("There is no saved pre-Low Memory graphics snapshot to restore.", Tone::Warn);
                            }
                        }
                        Some(Confirm::RestoreHandheld) => {
                            if self.config.restore_handheld_profile() {
                                self.notify("Graphics and Performance restored from before the handheld profile. The next Play writes them.", Tone::Ok);
                            } else {
                                self.notify(
                                    "There is no saved handheld profile snapshot to restore.",
                                    Tone::Warn,
                                );
                            }
                        }
                        Some(Confirm::CancelJob(kind)) => {
                            if let Some(j) =
                                self.jobs.iter().find(|j| j.kind == kind && !j.finished())
                            {
                                j.request_cancel();
                            }
                        }
                        Some(Confirm::AudioBoost { pct, previous }) => {
                            self.config.audio.master = audio_boost_master(pct, previous, true);
                            self.notify("Master volume boost enabled. The next Play writes it; keep the level sensible.", Tone::Warn);
                        }
                        Some(Confirm::EmptySave) => {
                            self.allow_empty_play = true;
                            self.play();
                        }
                        Some(Confirm::ReplaceDecoded) => {
                            self.decode_replace = true;
                            self.start(JobKind::Decode);
                        }
                        Some(Confirm::RemoveBuildScratch(path)) => {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            if self.busy() {
                                self.notify(
                                    format!("Wait for the current task to finish before removing {name}"),
                                    Tone::Warn,
                                );
                            } else {
                                match crate::engine::remove_external_build(&path) {
                                    Ok(()) => {
                                        self.trouble_ui.scratch = None;
                                        self.trouble_ui.scratch_scan = None;
                                        self.notify(
                                            format!("Removed build scratch folder {name}"),
                                            Tone::Ok,
                                        );
                                    }
                                    Err(e) => self
                                        .notify(format!("Could not remove {name}: {e}"), Tone::Bad),
                                }
                            }
                        }
                        None => {}
                    }
                } else if let Some(Confirm::AudioBoost { pct, previous }) = &self.confirm {
                    self.config.audio.master = audio_boost_master(*pct, *previous, false);
                }
                self.confirm = None;
            }
        }
        crate::onboarding::show(self, ctx);
        self.crash_notice_window(ctx);
    }

    /// The one notification that must not scroll away or expire: a report exists,
    /// or the launcher has to say that it could not write one. The buttons are
    /// the four actions the message is useful for.
    fn crash_notice_window(&mut self, ctx: &egui::Context) {
        let Some(notice) = self.crash_notices.first().cloned() else {
            return;
        };
        let p = self.config.theme.palette();
        let mut action: Option<CrashNoticeAction> = None;
        let mut open = true;
        egui::Window::new(if notice.crashed {
            "Oops! It looks like the game crashed."
        } else {
            "The game stopped unexpectedly."
        })
        .id(egui::Id::new(("crash-notice", notice.id)))
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_max_width(560.0);
            ui.label(
                egui::RichText::new(if notice.report.is_some() {
                    "A diagnostic report has been generated to help us identify the problem."
                } else {
                    "The game ended unexpectedly, but the report file could not be written."
                })
                .size(13.0)
                .color(p.ink),
            );
            if let Some(path) = &notice.report {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Location").font(theme::semibold(11.0)).color(p.muted));
                ui.label(egui::RichText::new(path.display().to_string()).font(theme::mono(11.0)).color(p.body));
            }
            ui.add_space(6.0);
            if let Some(error) = &notice.error {
                ui.label(
                    egui::RichText::new(format!("EmblemWeave could not write the report file: {error}"))
                        .size(12.0)
                        .color(p.bad),
                );
                ui.label(
                    egui::RichText::new("The launcher's own diagnostics are still available with Copy what we have.")
                        .size(11.0)
                        .color(p.muted),
                );
            } else {
                ui.label(egui::RichText::new(&notice.summary).size(11.5).color(p.body));
            }
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(
                    "Please open the Troubleshooter and submit an issue with this report attached. You can also copy the report and paste its contents directly into your issue submission.",
                )
                .size(11.5)
                .color(p.body),
            );
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::primary_button(ui, &p, "Open Troubleshooter", true).clicked() {
                    action = Some(CrashNoticeAction::Troubleshooter);
                }
                if widgets::button(
                    ui,
                    &p,
                    if notice.report.is_some() { "Copy Crash Report" } else { "Copy what we have" },
                    true,
                )
                .clicked()
                {
                    action = Some(CrashNoticeAction::Copy);
                }
                if notice.report.is_some()
                    && widgets::button(ui, &p, "Open Report Location", true).clicked()
                {
                    action = Some(CrashNoticeAction::OpenLocation);
                }
                // Offer safe graphics mode if the config indicates repeated graphics failures
                if self.config.should_offer_safe_mode()
                    && widgets::button(ui, &p, "Apply Safe Graphics", true).clicked()
                {
                    action = Some(CrashNoticeAction::SafeGraphics);
                }
                if widgets::button(ui, &p, "Dismiss", true).clicked() {
                    action = Some(CrashNoticeAction::Dismiss);
                }
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(if notice.report.is_some() {
                    "The report was written on this PC and has not been uploaded. Review it before attaching: it can contain local paths, the GPU model and driver version."
                } else {
                    "No file was uploaded. The copy button takes the launcher's current diagnostics so they can still be included in an issue."
                })
                .size(10.0)
                .color(p.muted),
            );
        });
        if !open {
            action = Some(CrashNoticeAction::Dismiss);
        }
        match action {
            Some(CrashNoticeAction::Troubleshooter) => {
                self.open(Page::Troubleshoot);
                self.trouble_ui.open_report = true;
                self.crash_notices.remove(0);
            }
            Some(CrashNoticeAction::Copy) => {
                let text = match &notice.report {
                    Some(path) => crate::crash_report::read(path),
                    None => Ok(notice.fallback.clone()),
                };
                match text {
                    Ok(text) => {
                        ctx.copy_text(text);
                        self.notify("Crash report copied to the clipboard", Tone::Ok);
                    }
                    Err(e) => self.notify(format!("The crash report could not be read: {e}"), Tone::Bad),
                }
            }
            Some(CrashNoticeAction::OpenLocation) => {
                if let Some(path) = &notice.report {
                    let _ = crate::platform::reveal_file(path);
                }
            }
            Some(CrashNoticeAction::SafeGraphics) => {
                match self.config.apply_safe_graphics() {
                    Ok(cleared) => {
                        let _ = self.config.save();
                        self.notify(
                            format!(
                                "Safe graphics applied: the next start uses conservative defaults with ReShade off. Cleared {cleared} cached shader/pipeline file(s). The previous settings were kept for recovery."
                            ),
                            Tone::Ok,
                        );
                        self.crash_notices.remove(0);
                    }
                    Err(e) => self.notify(
                        format!("Safe graphics could not be written to the game folder: {e}. The launcher settings were changed; check the run folder permissions and try Play again."),
                        Tone::Bad,
                    ),
                }
            }
            Some(CrashNoticeAction::Dismiss) => {
                self.crash_notices.remove(0);
            }
            None => {}
        }
    }
}

/// What `--preview` prints: the name, the manifest metadata, each choice's
/// classification and build, and what cannot be installed.
fn preview_text(p: &mods::Prepared) -> String {
    let mut out = format!("{}\n", p.info.title);
    if !p.info.source.trim().is_empty() {
        out.push_str(&format!("source: {}\n", p.info.source));
    }
    let single = p.choices.len() == 1;
    if single {
        if let Some(m) = p.manifests.first() {
            out.push_str(&format!("manifest: {} ({})\n", m.id, m.origin.label()));
            if !m.name.is_empty() && m.name != p.info.title {
                out.push_str(&format!("  name: {}\n", m.name));
            }
            let mut meta = Vec::new();
            if !m.author.is_empty() {
                meta.push(format!("author: {}", m.author));
            }
            if !m.version.is_empty() {
                meta.push(format!("version: {}", m.version));
            }
            if !m.source_url.is_empty() {
                meta.push(format!("source: {}", m.source_url));
            }
            if !meta.is_empty() {
                out.push_str(&format!("  {}\n", meta.join("; ")));
            }
            if !m.description.is_empty() {
                out.push_str(&format!("  description: {}\n", m.description));
            }
            if !m.installation_instructions.is_empty() {
                out.push_str(&format!(
                    "  installation: {}\n",
                    m.installation_instructions.replace('\n', " / ")
                ));
            }
            for n in &m.notes {
                out.push_str(&format!("  manifest note: {n}\n"));
            }
        }
    }
    for (i, c) in p.choices.iter().enumerate() {
        out.push_str(&format!("  [{}] {}\n", c.label, c.report.summary()));
        if !single {
            if let Some(m) = p.manifests.get(i) {
                let name = if m.name.is_empty() { &m.id } else { &m.name };
                out.push_str(&format!("    manifest: {} ({})\n", name, m.origin.label()));
            }
        }
        if let Some(b) = &c.report.build {
            out.push_str(&format!("    build: {b}\n"));
        }
        if let Some(k) = p.compatibility.get(i) {
            out.push_str(&format!(
                "    compatibility: {} - {}\n",
                k.class.label(),
                k.summary
            ));
            for r in &k.reasons {
                if *r != k.summary {
                    out.push_str(&format!("      {r}\n"));
                }
            }
        }
        for u in &c.report.unsupported {
            out.push_str(&format!("    not installed: {u}\n"));
        }
        for n in &c.report.notes {
            out.push_str(&format!("    {n}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        audio_boost_master, capture_unit, parse_capture_devices, ready_update_toast, App,
        ReadyUpdateToast, ToastAction,
    };
    use crate::pages::{Page, PageLink, PageSection};
    use crate::updater::{Asset, Release};
    use crate::widgets::Tone;

    #[test]
    fn engine_migration_notice_blocks_play_only_for_action_required() {
        let mut app = App::minimal();
        assert!(
            !app.engine_migration_blocked(),
            "a clean install is not blocked"
        );
        app.engine_notice = Some(weave_core::LauncherNotice::Migrated);
        assert!(!app.engine_migration_blocked());
        app.engine_notice = Some(weave_core::LauncherNotice::ActionRequired {
            message: "retry the update".into(),
            can_retry: true,
        });
        assert!(app.engine_migration_blocked());
        app.engine_notice = None;
        assert!(!app.engine_migration_blocked());
    }

    #[test]
    fn version_line_names_the_platform_it_was_built_for() {
        let platform = if cfg!(windows) {
            "windows-x64"
        } else {
            "linux-x64"
        };
        assert_eq!(
            super::version_line(),
            format!("EmblemWeave {} ({platform})", env!("CARGO_PKG_VERSION"))
        );
    }

    fn release_with(tag: &str, with_asset: bool) -> Release {
        let asset = Asset {
            name: "EmblemWeave-v0.1.49-x86_64.AppImage".into(),
            url: "https://example.com/EmblemWeave.AppImage".into(),
            size: None,
            sha256: None,
        };
        Release {
            tag: tag.into(),
            version: None,
            notes: String::new(),
            page: String::new(),
            asset: with_asset.then(|| asset.clone()),
            linux: with_asset.then_some(asset),
            manifest: None,
        }
    }

    #[test]
    fn opening_a_page_link_sets_and_clears_its_section() {
        let mut app = App::minimal();
        app.open_page_link(PageLink::section(Page::About, PageSection::AboutUpdates));
        assert_eq!(app.page, Page::About);
        assert_eq!(app.page_section, Some(PageSection::AboutUpdates));

        app.open(Page::Overview);
        assert_eq!(app.page, Page::Overview);
        assert_eq!(app.page_section, None);
    }

    #[test]
    fn ready_update_toast_uses_the_release_asset_and_install_support() {
        let with_asset = release_with("v0.1.49", true);
        let without_asset = release_with("v0.1.49", false);
        assert_eq!(
            ready_update_toast(&with_asset, true),
            ReadyUpdateToast::Install("EmblemWeave v0.1.49 is available".into())
        );
        assert_eq!(
            ready_update_toast(&with_asset, false),
            ReadyUpdateToast::Notice(
                "EmblemWeave v0.1.49 is available; open About > Updates to update this copy".into()
            )
        );
        let release_page = ReadyUpdateToast::Notice(
            "EmblemWeave v0.1.49 is available from its release page".into(),
        );
        assert_eq!(ready_update_toast(&without_asset, true), release_page);
        assert_eq!(ready_update_toast(&without_asset, false), release_page);
    }

    #[test]
    fn an_unsupported_copy_gets_a_plain_update_toast_without_the_install_action() {
        let mut app = App::minimal();
        app.present_ready_update(&release_with("v0.1.49", true), false);
        let toast = app.toasts.last().expect("a ready update toast");
        assert_eq!(
            toast.text,
            "EmblemWeave v0.1.49 is available; open About > Updates to update this copy"
        );
        assert!(
            toast.action.is_none(),
            "a copy that cannot install itself must not offer Update now"
        );
        assert_eq!(toast.tone, Tone::Accent);
    }

    #[test]
    fn a_ready_update_toast_offers_install_only_with_an_asset_and_supported_install() {
        let mut app = App::minimal();
        app.present_ready_update(&release_with("v0.1.49", true), true);
        let install = app.toasts.last().expect("an install toast");
        assert!(matches!(install.action, Some(ToastAction::InstallUpdate)));
        assert_eq!(install.text, "EmblemWeave v0.1.49 is available");

        let mut app = App::minimal();
        app.present_ready_update(&release_with("v0.1.49", false), false);
        let page = app.toasts.last().expect("a release page toast");
        assert!(
            page.action.is_none(),
            "a release without an archive must not offer Update now"
        );
        assert_eq!(
            page.text,
            "EmblemWeave v0.1.49 is available from its release page"
        );
    }

    #[test]
    fn play_waits_for_a_running_build_and_starts_when_it_finishes() {
        use super::JobKind;
        use std::sync::atomic::{AtomicBool, AtomicU64};
        use std::sync::{Arc, Mutex};
        let mut app = App::minimal();
        app.jobs.push(crate::jobs::Job {
            kind: JobKind::Engine,
            started: std::time::Instant::now(),
            progress: Arc::new(Mutex::new(crate::jobs::Progress::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            steps: Arc::new(AtomicU64::new(0)),
            handle: None,
        });
        app.play();
        assert!(
            app.play_after_build,
            "Play should wait for the build already running"
        );
        assert!(app
            .toasts
            .last()
            .is_some_and(|t| t.text.contains("starts when the build finishes")));
    }

    #[test]
    fn a_build_request_without_game_inputs_is_refused() {
        use super::JobKind;
        let mut app = App::minimal();
        assert!(!app.build_inputs_ready());
        assert!(!app.start_build());
        assert!(app.running(JobKind::Engine).is_none());
        assert!(app
            .toasts
            .last()
            .is_some_and(|t| t.text.contains("Choose the game data")));
    }

    #[test]
    fn a_failed_build_drops_the_waiting_play() {
        use super::JobKind;
        use std::sync::atomic::{AtomicBool, AtomicU64};
        use std::sync::{Arc, Mutex};
        let mut app = App::minimal();
        app.play_after_build = true;
        app.jobs.push(crate::jobs::Job {
            kind: JobKind::Engine,
            started: std::time::Instant::now(),
            progress: Arc::new(Mutex::new(crate::jobs::Progress {
                finished: true,
                failed: Some("the test build stopped".into()),
                ..Default::default()
            })),
            cancel: Arc::new(AtomicBool::new(false)),
            steps: Arc::new(AtomicU64::new(0)),
            handle: None,
        });
        app.poll_jobs();
        assert!(
            !app.play_after_build,
            "a failed first build must not start the game when the error is shown"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn play_waits_for_the_latest_detection_even_after_the_worker_finishes() {
        use super::JobKind;
        let mut app = App::minimal();
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first");
        let second = tmp.path().join("second");
        for root in [&first, &second] {
            std::fs::create_dir_all(root.join("exefs")).unwrap();
            std::fs::create_dir_all(root.join("romfs")).unwrap();
        }
        app.config.paths.game_root = first.display().to_string();
        app.start(JobKind::Detect);
        let wait = |app: &App| {
            let start = std::time::Instant::now();
            while app.running(JobKind::Detect).is_some() {
                assert!(start.elapsed().as_secs() < 10);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        wait(&app);
        app.config.paths.game_root = second.display().to_string();
        app.play();
        assert!(app.play_after_detection);
        app.poll_jobs();
        assert!(app.detecting_paths.is_some());
        assert!(app.play_after_detection);
        // Check the resolved paths without starting a real game.
        app.play_after_detection = false;
        wait(&app);
        app.poll_jobs();
        let paths = app.play_config().paths;
        assert_eq!(paths.exefs, second.join("exefs").display().to_string());
        assert_eq!(paths.romfs, second.join("romfs").display().to_string());
    }

    #[test]
    fn open_unit_applies_only_to_a_screenshot_run() {
        assert_eq!(
            capture_unit(false, Some(3)),
            None,
            "a normal launch forces nothing"
        );
        assert_eq!(
            capture_unit(true, Some(3)),
            Some(3),
            "a capture opens unit 3"
        );
        assert_eq!(capture_unit(true, None), None, "no flag, no panel");
    }

    #[test]
    fn cancelling_the_above_100_warning_restores_the_previous_master_volume() {
        let previous = 0.73;
        let kept = audio_boost_master(175, previous, false);
        assert_eq!(
            kept, previous,
            "Cancel must restore the volume from before the warning, not leave 100%"
        );
        assert_eq!(audio_boost_master(175, previous, true), 1.75);
    }

    #[test]
    fn a_capture_device_list_carries_the_optional_av1_flag() {
        let devices =
            parse_capture_devices("Radeon 780M|Integrated|512|1;RTX 3050|Discrete|4096").unwrap();
        assert_eq!(devices.len(), 2);
        assert!(devices[0].av1_decode);
        assert!(!devices[1].av1_decode);
        assert!(parse_capture_devices("GPU|Discrete|4096|maybe").is_err());
    }

    /// Rows as a release install reports them: the bundled runtime and Zig are required, and the source-only
    /// Visual Studio and Windows SDK rows say Not needed.
    fn player_rows() -> Vec<crate::deps::Row> {
        use crate::deps::{Row, Status};
        let dep = |key: &str| {
            crate::deps::DEPS
                .iter()
                .find(|d| d.key == key)
                .unwrap_or_else(|| panic!("no {key} row"))
        };
        vec![
            Row {
                dep: dep("runtime"),
                status: Status::Ready {
                    version: "prebuilt for this release (5 MB)".into(),
                    path: Some(std::path::PathBuf::from("engine/tools/build/weavecore.dll")),
                },
                required: true,
            },
            Row {
                dep: dep("zig"),
                status: Status::FirstBuild {
                    why: "downloaded on the first build".into(),
                },
                required: true,
            },
            Row {
                dep: dep("vs"),
                status: Status::NotNeeded {
                    why: "only needed for a source checkout",
                },
                required: false,
            },
            Row {
                dep: dep("sdk"),
                status: Status::NotNeeded {
                    why: "only needed for a source checkout",
                },
                required: false,
            },
        ]
    }

    #[test]
    fn check_toolchain_in_a_release_install_never_probes_or_reports_the_developer_toolchain() {
        let rows = player_rows();
        let mut probed = false;
        let (text, code) = super::toolchain_report(true, &rows, || {
            probed = true;
            (
                "\ntoolchain: Visual Studio 2022\nfingerprint: developer\n".into(),
                0,
            )
        });
        assert!(
            !probed,
            "--check-toolchain must not probe Visual Studio or the Windows SDK in a player build"
        );
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("requirements:"), "{text}");
        assert!(text.contains("Game runtime"), "{text}");
        assert!(text.contains("Bundled"), "{text}");
        assert!(text.contains("player build:"), "{text}");
        assert!(text.contains("Zig 0.17.0"), "{text}");
        assert!(!text.contains("Visual Studio"), "{text}");
        assert!(!text.contains("Windows 10/11 SDK"), "{text}");
        assert!(!text.contains("fingerprint:"), "{text}");
        assert!(
            !text.contains("compiled and linked its test file"),
            "{text}"
        );
        assert!(!text.contains("NASM search:"), "{text}");
        // A damaged release payload still exits 1 and never falls back to the developer probe.
        let mut broken = rows.clone();
        broken[0].status = crate::deps::Status::Incomplete {
            found: "the bundled runtime".into(),
            path: None,
            why: "weavecore.lib is missing".into(),
        };
        let mut probed = false;
        let (text, code) = super::toolchain_report(true, &broken, || {
            probed = true;
            (String::new(), 99)
        });
        assert!(
            !probed,
            "--check-toolchain fell back to the developer probe"
        );
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("missing: Game runtime"), "{text}");
        assert!(!text.contains("player build:"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    fn check_toolchain_in_a_source_checkout_runs_the_developer_receipt() {
        let rows = player_rows();
        let (text, code) = super::toolchain_report(false, &rows, || {
            ("\ntoolchain: test receipt\nfingerprint: abc\n".into(), 0)
        });
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("NASM search:"), "{text}");
        assert!(text.contains("Visual Studio C++ tools"), "{text}");
        assert!(text.contains("Windows 10/11 SDK"), "{text}");
        assert!(text.contains("toolchain: test receipt"), "{text}");
        assert!(text.contains("fingerprint: abc"), "{text}");
        assert!(!text.contains("player build:"), "{text}");
    }

    /// eframe 0.36 paints no `ui` for a minimized or occluded window, so the
    /// signals the watcher threads post have to be drained by the non-drawing
    /// pass `logic` runs. This calls that pass with no window at all: a queued
    /// play alert has to become a toast, a queued crash notice has to reach the
    /// app, and autosave has to run its timer.
    #[test]
    fn the_non_drawing_pass_drains_alerts_notices_and_autosaves() {
        let mut app = App::minimal();
        // Nothing to write: the saved copy matches the config, so autosave runs
        // its timer without touching the data folder.
        app.saved = serde_json::to_string(&app.config).unwrap();
        app.last_save_check = std::time::Instant::now() - std::time::Duration::from_secs(5);
        let before = app.last_save_check;

        crate::engine::queue_play_alert_for_test("the game drew nothing", false);
        crate::crash_report::push_notice(crate::crash_report::Notice {
            id: 1,
            crashed: false,
            summary: "a test notice".into(),
            report: None,
            error: None,
            fallback: String::new(),
            phase: crate::crash_report::Phase::Startup,
        });

        app.startup.begin();
        app.poll_background(&eframe::egui::Context::default());
        assert!(
            !app.startup.is_open(),
            "the loading card closed after the crash notice arrived"
        );

        assert!(
            app.toasts.iter().any(|t| t.text == "the game drew nothing"),
            "the play alert reached the app with no UI pass: {:?}",
            app.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
        assert!(
            app.crash_notices
                .iter()
                .any(|n| n.summary == "a test notice"),
            "the crash notice reached the app with no UI pass"
        );
        assert!(app.last_save_check > before, "autosave ran with no UI pass");
    }
}

#[cfg(test)]
mod toolchain_manager_tests;

/// A byte count for people: megabytes below a gigabyte, else gigabytes.
pub fn fmt_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= 1024.0 * MB {
        format!("{:.1} GB", bytes as f64 / (1024.0 * MB))
    } else {
        format!("{:.0} MB", bytes as f64 / MB)
    }
}

pub fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl App {
    /// Whether the controller-first handheld layout is active this run.
    pub fn handheld_ui(&self) -> bool {
        crate::handheld::effective_handheld_ui(
            self.config.handheld.mode,
            &self.device,
            self.force_handheld,
        )
    }

    /// Re-read device and session signals now and reload extension dependency
    /// checks. Used by the Handheld page's Refresh control.
    pub fn refresh_device(&mut self) {
        self.device = crate::device::detect_fresh();
        self.device_checked = Instant::now();
        self.extensions
            .reload(&self.config.extensions, &self.device);
        self.controller_nav.reset();
    }

    /// Re-run extension discovery after an enable/disable or folder change.
    pub fn reload_extensions(&mut self) {
        self.extensions
            .reload(&self.config.extensions, &self.device);
    }

    /// Remove a user extension pack after the page's second-click confirmation.
    pub fn remove_user_extension(&mut self, id: &str) {
        let result = self
            .extensions
            .remove_user(id, &mut self.config.extensions, &self.device);
        self.remove_extension_armed = None;
        match result {
            Ok(message) => self.notify(message, Tone::Ok),
            Err(error) => self.notify(error, Tone::Bad),
        }
    }

    /// True while a modal or floating panel wants Escape/Back first.
    fn controller_overlay_open(&self) -> bool {
        self.confirm.is_some()
            || self.overview_popup.is_some()
            || self.capture.is_some()
            || self.show_activity
            || self.log_ui.popped
    }

    /// Controller Back: close a dialog if one is open, otherwise pop the page
    /// history and finally return to Overview. Returns true when the page
    /// changed.
    pub fn go_back(&mut self) -> bool {
        while let Some(previous) = self.nav_history.pop() {
            if previous != self.page
                && (previous.available(self.config.interface_mode) || self.handheld_ui())
            {
                self.page_epoch = self.page_epoch.wrapping_add(1);
                self.page = previous;
                self.page_section = None;
                return true;
            }
        }
        if self.page != Page::Overview {
            self.page_epoch = self.page_epoch.wrapping_add(1);
            self.page = Page::Overview;
            self.page_section = None;
            return true;
        }
        false
    }

    fn controller_pages(&self) -> Vec<Page> {
        if self.handheld_ui() {
            crate::pages::handheld::HANDHELD_TABS.to_vec()
        } else {
            Page::ALL
                .into_iter()
                .filter(|page| page.available(self.config.interface_mode))
                .collect()
        }
    }

    fn handle_controller_action(
        &mut self,
        action: crate::controller::Action,
        ctx: &egui::Context,
        raw_input: &mut egui::RawInput,
    ) {
        use crate::controller::Action;
        let overlay = self.controller_overlay_open();
        match action {
            Action::Back => {
                if overlay {
                    raw_input.events.push(crate::controller::key_event(
                        egui::Key::Escape,
                        egui::Modifiers::NONE,
                    ));
                } else if self.go_back() {
                    self.focus_reset = true;
                }
                ctx.request_repaint();
            }
            Action::Menu if !overlay => {
                let target = if self.page == Page::Handheld {
                    Page::Overview
                } else {
                    Page::Handheld
                };
                self.open(target);
                self.focus_reset = true;
                ctx.request_repaint();
            }
            Action::PreviousPage | Action::NextPage if !overlay => {
                let list = self.controller_pages();
                if !list.is_empty() {
                    let current = list.iter().position(|p| *p == self.page).unwrap_or(0);
                    let next = if matches!(action, Action::NextPage) {
                        (current + 1) % list.len()
                    } else {
                        (current + list.len() - 1) % list.len()
                    };
                    self.open(list[next]);
                    self.focus_reset = true;
                    ctx.request_repaint();
                }
            }
            Action::Up
            | Action::Down
            | Action::Left
            | Action::Right
            | Action::Confirm
            | Action::Menu
            | Action::PreviousPage
            | Action::NextPage => {
                let has_focus = ctx.memory(|m| m.focused().is_some());
                // With a dialog open and nothing focused, Confirm starts the
                // dialog's focus walk instead of activating a control behind it.
                let keys_action = if overlay && action == Action::Confirm && !has_focus {
                    Action::Down
                } else {
                    action
                };
                for (key, modifiers) in crate::controller::navigation_keys(keys_action, has_focus) {
                    raw_input
                        .events
                        .push(crate::controller::key_event(key, modifiers));
                }
            }
        }
    }

    /// Show `page`. An advanced page is an explicit request for Advanced mode, so the rail reveals its siblings instead
    /// of leaving the player on a page Standard does not list. Nothing else changes.
    pub fn open(&mut self, page: Page) {
        self.open_page_link(PageLink::page(page));
    }

    /// Show a page and remember its named section so the page scrolls there on
    /// its next draw. Opening a plain page clears any pending section.
    pub fn open_page_link(&mut self, link: PageLink) {
        let page = link.page;
        if self.page != page {
            self.nav_history.push(self.page);
            if self.nav_history.len() > 24 {
                self.nav_history.remove(0);
            }
            self.page_epoch = self.page_epoch.wrapping_add(1);
        }
        self.page = page;
        self.page_section = link.section;
        // Direct links reveal Advanced on the desktop rail as before. In the
        // handheld layout every page is reachable from the Handheld page grid
        // without changing the saved interface mode.
        if !page.available(self.config.interface_mode) && !self.handheld_ui() {
            self.config.interface_mode = crate::config::InterfaceMode::Advanced;
        }
    }

    /// For `--screenshot`: once the page has settled, ask the renderer for
    /// this window's frame, save it as PNG, and close. The image comes from
    /// the GPU frame itself, so other windows can never appear in it.
    fn take_screenshot(&mut self, ctx: &egui::Context) {
        // A capture is documentation, not a moment in use: a five-second toast
        // that happens to be up hides the controls it is drawn over. Clear the
        // transient messages well before the frame is requested; persistent
        // cards and warnings stay in the picture.
        if self
            .screenshot
            .as_ref()
            .is_some_and(|(_, frames)| *frames + 10 == self.capture_frames)
        {
            self.toasts.clear();
        }
        let Some((path, frames)) = &mut self.screenshot else {
            return;
        };
        *frames += 1;
        ctx.request_repaint();
        if *frames == self.capture_frames {
            // egui 0.38 hands the image to a callback instead of a `UserData`-tagged event, so the
            // save and the close both happen inside it.
            let path = path.clone();
            let close_ctx = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |image| {
                    let [w, h] = image.size();
                    let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
                    if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                        if let Err(e) = img.save(&path) {
                            eprintln!("saving {}: {e}", path.display());
                        }
                    }
                    close_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }),
            ));
            return;
        }
    }
}

/// Poll the background-loaded reuse offer and update the cached stale build check.
impl App {
    /// Check if the background thread has found an existing build to offer.
    fn poll_reuse(&mut self) {
        if self.reuse.is_none() {
            if let Ok(mut guard) = self.reuse_arc.lock() {
                if let Some(e) = guard.take() {
                    self.reuse = Some(e);
                }
            }
        }
    }

    /// Refresh the build freshness if it is older than 30 seconds. A finished build clears it at once.
    fn poll_stale_build(&mut self) {
        let now = Instant::now();
        let should_refresh = self
            .stale_build_cached_at
            .map_or(true, |t| now.duration_since(t) > Duration::from_secs(30));
        if should_refresh {
            self.stale_build_cache = crate::engine::build_freshness();
            self.stale_build_cached_at = Some(now);
        }
    }

    /// A minimal app for tests: nothing is read from disk, no network, no game
    /// data. Its defaults are chosen so the background pass is harmless: `saved`
    /// matches the config, so a poll never writes it.
    #[cfg(test)]
    pub(crate) fn minimal() -> App {
        let config = Config::default();
        let applied = config.theme;
        let device = crate::device::DeviceProfile::default();
        let extensions = crate::extensions::Registry::discover(None, &config.extensions, &device);
        App {
            stale_build_cache: None,
            stale_build_cached_at: None,
            applied,
            config,
            saved: String::new(),
            last_save_check: Instant::now(),
            page: Page::Overview,
            page_epoch: 0,
            page_seen: None,
            page_section: None,
            game: GameData::default(),
            jobs: Vec::new(),
            last_boot: None,
            last_pipeline: None,
            last_job_log: Vec::new(),
            last_job_log_path: None,
            activity: Vec::new(),
            toasts: Vec::new(),
            engine_notice: None,
            crash_notices: Vec::new(),
            confirm: None,
            decode_replace: false,
            capture: None,
            diag_tab: pages::diagnostics::Tab::Runtime,
            diag_filter: String::new(),
            lift_limit: 4000,
            lab: Default::default(),
            boot_on_start: false,
            build_on_start: false,
            play_after_repair: false,
            play_after_build: false,
            #[cfg(target_os = "linux")]
            detecting_paths: None,
            #[cfg(target_os = "linux")]
            play_after_detection: false,
            allow_empty_play: false,
            screenshot: None,
            install_on_start: false,
            install_capture: None,
            restore_on_start: false,
            capture_scroll: 0.0,
            capture_hover: None,
            capture_enter: false,
            capture_confirm: None,
            capture_popup: false,
            capture_frames: 90,
            capture_unit: None,
            capture_pointer: None,
            capture_entered: false,
            saves_ui: Default::default(),
            trouble_ui: Default::default(),
            mods_ui: Default::default(),
            dlc_ui: Default::default(),
            trinity_ui: Default::default(),
            reweaver_ui: Default::default(),
            cheats_ui: Default::default(),
            tuning: None,
            performance_backup: None,
            frames: Default::default(),
            update: Default::default(),
            discord: Default::default(),
            ingame: Default::default(),
            log_ui: Default::default(),
            reuse: None,
            reuse_arc: std::sync::Arc::new(std::sync::Mutex::new(None)),
            tour: None,
            tour_step: 0,
            show_activity: false,
            overview_popup: None,
            overview_popup_fresh: false,
            activity_hover_until: None,
            nav_last: None,
            minimize_after_play: false,
            startup: Default::default(),
            device,
            device_checked: Instant::now(),
            extensions,
            force_handheld: None,
            controller_nav: controller::Nav::new(),
            controller_clock: Instant::now(),
            controller_last_action: Duration::ZERO,
            controller_connected: false,
            nav_history: Vec::new(),
            remove_extension_armed: None,
            focus_reset: false,
            overlay_was_open: false,
            focus_before_overlay: None,
            last_frame: Instant::now(),
        }
    }
}

/// The launcher's redraw ceiling. egui asks for the next frame the moment a
/// hover animation is live, and with no vsync that runs the window at the
/// monitor's refresh rate (144 frames a second here) for a 2D interface that
/// has nothing to show between 60 and 144. Sleeping out the rest of a 60 Hz
/// interval costs at most one frame of input latency and takes the interactive
/// CPU cost down with it. A frame that already took longer than the interval
/// is never delayed further.
const FRAME_INTERVAL: Duration = Duration::from_millis(16);

impl App {
    /// `--open-unit N` for a screenshot run only, the way `--scroll` is applied
    /// only when `--screenshot` is set. A normal launch answers `None`, so a
    /// player who once started with the flag never finds a panel forced open.
    pub fn open_unit(&self) -> Option<usize> {
        capture_unit(self.screenshot.is_some(), self.capture_unit)
    }

    /// Everything that runs every frame without drawing: background caches and
    /// jobs, the signals the watcher threads post (play alerts, crash notices,
    /// settings changed in the game's F1 menu), update checks and autosave.
    /// `logic` calls this, which is what keeps it running while eframe 0.36
    /// paints no `ui` for a minimized or occluded window (#8387).
    fn poll_background(&mut self, ctx: &egui::Context) {
        // Refresh device/session evidence periodically so hotplugged pads and a
        // changed environment appear without a restart. The file reads are
        // cheap and unprivileged; extensions reload only on the page button.
        if self.device_checked.elapsed() >= Duration::from_secs(2) {
            self.device = crate::device::detect_fresh();
            self.device_checked = Instant::now();
        }
        // Poll background-loaded caches.
        self.poll_reuse();
        self.poll_stale_build();
        self.poll_jobs();
        // A launch that drew nothing says so here, while the window is still
        // on screen and the player can act on it.
        while let Some((said, good)) = crate::engine::take_play_alert() {
            self.notify(said, if good { Tone::Ok } else { Tone::Bad });
        }
        if crate::engine::take_first_frame_success() {
            self.config.record_graphics_success();
        }
        while let Some(notice) = crate::crash_report::take_notice() {
            // The watcher only queued this after the file was written (or after the
            // write failed and the failure text was ready).
            // Track graphics-related failures for safe mode auto-recovery
            if notice.crashed
                && matches!(
                    notice.phase,
                    crate::crash_report::Phase::Startup
                        | crate::crash_report::Phase::ShaderCompilation
                        | crate::crash_report::Phase::GraphicsInitialization
                )
            {
                if self.config.record_graphics_failure() {
                    // Threshold reached - offer safe mode
                    self.notify(
                        "The game has failed to start 3 times with the current graphics settings. Safe mode (conservative defaults, ReShade off) is recommended.",
                        Tone::Warn,
                    );
                }
            }
            // The game ended without reaching the title screen: remove the
            // loading card before the crash report window is shown.
            self.startup.close();
            self.crash_notices.push(notice);
            ctx.request_repaint();
        }
        if crate::engine::play_watch_active() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        // The game's F1 menu is the other place its display and audio settings
        // are changed: take those back so the pages show what it will use.
        if crate::engine::adopt(
            &mut self.config.graphics,
            &mut self.config.audio,
            &mut self.config.performance,
        ) {
            ctx.request_repaint();
        }
        if self.boot_on_start
            && self.running(JobKind::Detect).is_none()
            && self.game.bootable_inputs()
        {
            self.boot_on_start = false;
            self.start(JobKind::Boot);
        }
        if self.build_on_start
            && self.running(JobKind::Detect).is_none()
            && self.game.exefs.is_some()
        {
            // The build job waits for an active automatic tool download on its own thread, so
            // `--build-engine` starts immediately instead of polling or dropping the request.
            self.build_on_start = false;
            self.start(JobKind::Engine);
        }
        if self.running(JobKind::Engine).is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.poll_updates(ctx);
        if self.update.restart {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.autosave();
        // A running job is discovered by polling its slot, so the passes have to
        // keep coming: while the window is hidden this is the only thing that
        // asks eframe for the next `logic` call.
        if !self.jobs.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
}

impl eframe::App for App {
    /// Non-painting per-frame work. 0.36 paints no `ui` for a minimized or
    /// occluded window (#8387), but it still calls `logic` on every requested
    /// repaint, so the polls, alerts, notices and autosave keep running.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The window's panels are shown inside this root Ui, so keep the context
        // by value: the pages and overlays below still draw against it.
        let context = ui.ctx().clone();
        let ctx = &context;
        let since = self.last_frame.elapsed();
        if since < FRAME_INTERVAL {
            std::thread::sleep(FRAME_INTERVAL - since);
        }
        self.last_frame = Instant::now();
        // The native caption is installed by title rather than by a viewport
        // command: a command runs after egui's frame, which is the one-frame
        // catch-up slide the title bar used to have.
        platform::install_native_drag();
        // The frameless window has no border the compositor can grab: the grips it draws itself ask
        // for a resize the way the caption asks for a move.
        platform::install_edge_resize(ctx);
        if self.config.theme != self.applied {
            self.applied = self.config.theme;
            theme::apply(ctx, self.config.theme);
        }
        // The dependency report is warmed off the render thread. Keep the
        // status chips and setup guide live until its result arrives.
        if crate::deps::cached().is_none() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        // The first-run fetch reports progress from its own thread; keep the guide and Overview live while it runs.
        if crate::portable::fetch_in_progress() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.frames.tick();
        self.shortcuts(ctx);
        labb::tick(&mut self.lab, &self.config);
        shell::top_bar(self, ui);
        shell::status_bar(self, ui);
        if self.handheld_ui() {
            shell::handheld_nav(self, ui);
        } else {
            shell::nav(self, ui);
        }
        let p = self.config.theme.palette();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin {
                left: if ctx.content_rect().width() < 1240.0 {
                    16
                } else {
                    24
                },
                right: if ctx.content_rect().width() < 1240.0 {
                    16
                } else {
                    24
                },
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                crate::widgets::backdrop(
                    ui.painter(),
                    ui.max_rect().expand2(egui::vec2(28.0, 0.0)),
                    &p,
                );
                let fresh_page = self.page_seen != Some(self.page);
                self.page_seen = Some(self.page);
                let mut page_area = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt(("page-scroll", self.page.label()));
                if fresh_page {
                    page_area = page_area.vertical_scroll_offset(0.0);
                }
                if self.screenshot.is_some() && self.capture_scroll > 0.0 {
                    page_area = page_area.vertical_scroll_offset(self.capture_scroll);
                }
                page_area.show(ui, |ui| {
                    // The page column stops growing at CONTENT_MAX and is
                    // centered in whatever is left, so a wide window gives the
                    // same measure of text rather than a stretched page.
                    let avail = ui.available_width();
                    let w = (avail - 12.0).min(theme::CONTENT_MAX);
                    let pad = ((avail - w) * 0.5).max(0.0);
                    ui.horizontal_top(|ui| {
                        ui.add_space(pad);
                        ui.vertical(|ui| {
                            ui.set_max_width(w.max(320.0));
                            // A mod dropped anywhere but the pages that take
                            // drops themselves opens Mods, where the same
                            // review and install run.
                            if !matches!(self.page, Page::Setup | Page::Mods) {
                                let dropped: Vec<std::path::PathBuf> = ctx
                                    .input_mut(|i| std::mem::take(&mut i.raw.dropped_files))
                                    .into_iter()
                                    .map(|f| f.path().to_path_buf())
                                    .collect();
                                if !dropped.is_empty() {
                                    self.page = Page::Mods;
                                    self.page_section = None;
                                    self.mods_ui.pending_drop.extend(dropped);
                                }
                            }
                            pages::show(self, ui);
                            ui.add_space(theme::SPACE_XL);
                        });
                    });
                });
            });
        shell::activity_window(self, ctx);
        crate::pages::overview::popups(self, ctx);
        self.overlays(ctx);
        self.tour_frame(ctx);
        ingame::frame(self, ctx);
        startup_overlay::frame(self, ctx);
        pages::log::window(self, ctx);
        self.take_screenshot(ctx);
        if std::mem::take(&mut self.minimize_after_play) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    /// A capture run drives a hover card from `--hover` instead of the mouse:
    /// the real page draws the real card, at the title's (then the card's)
    /// position as the last frame laid it out.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let capture_run = self.screenshot.is_some() || self.tour.is_some();
        if !capture_run && self.capture.is_none() {
            // Dialogs request focus on their Close control when they open
            // (widgets::modal). Remember where focus was before, then put it
            // back when the last dialog closes so controller navigation
            // continues from the control the player used.
            let overlay_now = self.controller_overlay_open();
            if overlay_now {
                if !self.overlay_was_open {
                    // A modal or popup saved its opener before taking focus;
                    // non-focus-stealing panels fall back to current focus.
                    self.focus_before_overlay = crate::widgets::take_overlay_focus(ctx)
                        .or_else(|| ctx.memory(|m| m.focused()));
                }
            } else {
                crate::widgets::clear_overlay_focus(ctx);
                if self.overlay_was_open {
                    if let Some(id) = self.focus_before_overlay.take() {
                        ctx.memory_mut(|m| m.request_focus(id));
                        self.focus_reset = false;
                    } else {
                        self.focus_reset = true;
                    }
                }
            }
            self.overlay_was_open = overlay_now;
        }
        if self.focus_reset && !capture_run && self.capture.is_none() {
            let overlay = self.controller_overlay_open();
            let no_focus = ctx.memory(|m| m.focused().is_none());
            if !overlay || no_focus {
                raw_input.events.push(crate::controller::key_event(
                    egui::Key::Tab,
                    egui::Modifiers::NONE,
                ));
                self.focus_reset = false;
            }
        }
        let nav_enabled = !capture_run
            && self.capture.is_none()
            && self.config.handheld.controller_navigation
            && self
                .extensions
                .is_enabled(crate::extensions::CONTROLLER_NAV);
        if nav_enabled {
            let live = crate::pad::poll();
            let waiting = crate::pad::waiting();
            let connected = live.is_some() || waiting.is_some();
            if connected != self.controller_connected {
                self.controller_connected = connected;
                if !capture_run {
                    if connected {
                        let name = waiting.unwrap_or_else(|| "gamepad".into());
                        self.notify(format!("Controller connected: {name}"), Tone::Ok);
                    } else {
                        self.notify(
                            "Controller disconnected. Keyboard, mouse and touch input still work.",
                            Tone::Warn,
                        );
                    }
                }
                ctx.request_repaint();
            }
            let mapping = crate::controller::Mapping {
                swap_face_buttons: self.config.handheld.swap_face_buttons,
                ..crate::controller::Mapping::default()
            };
            let now = self.controller_clock.elapsed();
            let actions = self.controller_nav.step(live, now, &mapping);
            if !actions.is_empty() {
                self.controller_last_action = now;
            }
            for action in actions {
                self.handle_controller_action(action, ctx, raw_input);
            }
            let recent =
                now.saturating_sub(self.controller_last_action) < Duration::from_millis(1200);
            ctx.request_repaint_after(crate::handheld::controller_poll_interval(
                self.handheld_ui(),
                connected,
                recent,
            ));
        }
        if self.screenshot.is_none() || self.capture_hover.is_none() {
            return;
        }
        let pos = self.capture_pointer.unwrap_or(egui::pos2(-1000.0, -1000.0));
        raw_input.events.push(egui::Event::PointerMoved(pos));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // A game that is still running when the launcher closes has not crashed.
        crate::crash_report::mark_launcher_closing();
        if self.screenshot.is_some() || self.tour.is_some() {
            // A capture run leaves the user's settings exactly as they were.
            return;
        }
        for j in &self.jobs {
            j.request_cancel();
        }
        let _ = self.config.save();
    }
}

/// Caption-button geometry. The three controls are one fixed-width cluster, so
/// the title bar can keep drag and double-click handling off them entirely.
const SHELL_BUTTON_W: f32 = 34.0;
const SHELL_BUTTON_H: f32 = 30.0;
const SHELL_BUTTON_GAP: f32 = 4.0;
const SHELL_CONTROL_INSET: f32 = 6.0;

#[derive(Clone, Copy)]
enum ShellControl {
    Minimize,
    Maximize { restore: bool },
    Close,
}

/// A caption button for the custom shell. The glyphs are painted rather than
/// taken from a fallback font, so the three icons share one stroke weight and
/// optical box at every DPI. Hover fades in, the face sinks on press, and close
/// is the one control that turns red instead of merely brightening.
fn shell_control(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    kind: ShellControl,
    tip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(SHELL_BUTTON_W, SHELL_BUTTON_H),
        egui::Sense::click(),
    );
    let hover =
        ui.ctx()
            .animate_bool_with_time(response.id.with("shell-hover"), response.hovered(), 0.12);
    let pressed = response.is_pointer_button_down_on();
    let close = matches!(kind, ShellControl::Close);
    let bg = if close {
        theme::alpha(p.bad, if pressed { 240 } else { (205.0 * hover) as u8 })
    } else if pressed {
        theme::alpha(egui::Color32::WHITE, 22)
    } else {
        theme::alpha(egui::Color32::WHITE, (10.0 * hover) as u8)
    };
    let sink = if pressed { 2.5 } else { 2.0 };
    let face = rect.shrink(sink);
    let radius = egui::CornerRadius::same(8);
    let painter = ui.painter();
    painter.rect_filled(face, radius, bg);
    if !close && hover > 0.0 {
        painter.rect_stroke(
            face,
            radius,
            egui::Stroke::new(
                1.0_f32,
                theme::alpha(egui::Color32::WHITE, (14.0 * hover) as u8),
            ),
            egui::StrokeKind::Inside,
        );
    }
    if response.has_focus() {
        painter.rect_stroke(
            face,
            radius,
            egui::Stroke::new(1.0_f32, p.electric),
            egui::StrokeKind::Inside,
        );
    }

    let ink = if close {
        mix_colour(
            p.body,
            egui::Color32::WHITE,
            if pressed { 1.0 } else { hover },
        )
    } else {
        mix_colour(p.body, p.ink, hover)
    };
    let stroke = egui::Stroke::new(1.35_f32, ink);
    let c = rect.center();
    match kind {
        ShellControl::Minimize => {
            shell_line(
                painter,
                &[
                    egui::pos2(c.x - 5.0, c.y + 0.5),
                    egui::pos2(c.x + 5.0, c.y + 0.5),
                ],
                stroke,
            );
        }
        ShellControl::Maximize { restore: false } => {
            painter.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(10.0, 10.0)),
                egui::CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        ShellControl::Maximize { restore: true } => {
            // The back window's top and right edges remain visible; its covered
            // edges are not drawn, so the two outlines never cross.
            shell_line(
                painter,
                &[
                    egui::pos2(c.x - 1.5, c.y - 4.5),
                    egui::pos2(c.x + 4.5, c.y - 4.5),
                    egui::pos2(c.x + 4.5, c.y + 1.0),
                ],
                stroke,
            );
            painter.rect_stroke(
                egui::Rect::from_min_max(
                    egui::pos2(c.x - 4.5, c.y - 1.5),
                    egui::pos2(c.x + 1.5, c.y + 4.5),
                ),
                egui::CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        ShellControl::Close => {
            let r = 4.25;
            shell_line(
                painter,
                &[egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)],
                stroke,
            );
            shell_line(
                painter,
                &[egui::pos2(c.x + r, c.y - r), egui::pos2(c.x - r, c.y + r)],
                stroke,
            );
        }
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::i18n::tr(tip))
}

/// A line with round caps, matching the softened corners of the painted box.
fn shell_line(painter: &egui::Painter, points: &[egui::Pos2], stroke: egui::Stroke) {
    if points.len() < 2 {
        return;
    }
    painter.add(egui::Shape::line(points.to_vec(), stroke));
    let cap = stroke.width * 0.5;
    for p in [points[0], points[points.len() - 1]] {
        painter.circle_filled(p, cap, stroke.color);
    }
}

fn mix_colour(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    egui::Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

pub(crate) fn window_icon() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).ok()
}

/// `--import-save <folder>`: import a save the way Game Setup does, print
/// what happened, and exit without opening a window.
fn import_save_cli(source: &str) -> std::process::ExitCode {
    let Some(save_dir) = config::Config::save_dir() else {
        eprintln!("APPDATA is not set");
        return std::process::ExitCode::FAILURE;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();
    // The same message the page shows: a console import that lands where the game will not read it has to say so rather than
    // print a success line.
    match saves::import(
        std::path::Path::new(source),
        &save_dir,
        saves::FALLBACK_TITLE_ID,
        &stamp,
    ) {
        Ok(i) => {
            let (text, ok) = saves::import_message(Ok(i));
            println!("{text}");
            if ok {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            }
        }
        Err(e) => {
            let (text, _) = saves::import_message(Err(e));
            eprintln!("{text}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `--recover-saves`: copy every `<stamp>-<slot>` file in the game's account
/// save to the name the game opens, the same repair Play runs before it starts
/// the game (#79), finish or roll back an interrupted import, and print what
/// was recovered. It runs without the window so a save moved back out of
/// `backups/` can be fixed when the launcher cannot open. It never starts the
/// game, and it does not delete the only copy of a save.
fn recover_saves_cli() -> i32 {
    let Some(save_dir) = config::Config::save_dir() else {
        eprintln!("APPDATA is not set");
        return 1;
    };
    match saves::recover_interrupted_import(&save_dir) {
        Ok(0) => {}
        Ok(n) => println!("Completed or rolled back {n} interrupted save import step(s)."),
        Err(e) => {
            eprintln!("recover-saves: an interrupted save import could not be resolved: {e}");
            return 1;
        }
    }
    match saves::repair_backup_named_slots(&save_dir) {
        Ok(repaired) if repaired.is_empty() => {
            println!("no backup-named slot needed recovery");
            0
        }
        Ok(repaired) => {
            println!("{}", saves::repair_note(&repaired));
            0
        }
        Err(e) => {
            eprintln!("recover-saves: {e}");
            1
        }
    }
}

/// `--verify-log [path]`: read an engine build log (the newest one, or the one
/// named) and print the error that explains a failed build, the repair the
/// launcher would try, and nothing else. It runs without the window, so a log
/// pasted from another machine can be diagnosed with one command.
///
/// Exit codes: 0 an error was found and printed, 3 the log has no error line,
/// 2 the file could not be read and no log was given or found.
fn verify_log_cli(path: Option<&str>) -> i32 {
    let file = match path {
        Some(p) => std::path::PathBuf::from(p),
        None => match crate::jobs::newest_log() {
            Some(p) => p,
            None => {
                eprintln!("no log file: name one, or build the game once so a log exists in %APPDATA%\\EmblemWeave\\logs");
                return 2;
            }
        },
    };
    let bytes = match std::fs::read(&file) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{}: {e}", file.display());
            return 2;
        }
    };
    // A log that came through a mail client or a chat window can carry bytes that are not UTF-8; the error is still
    // readable, so decode leniently instead of refusing the file.
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let found = crate::engine::first_error_block(&text).is_some();
    println!("log: {}", file.display());
    print!("{}", crate::engine::verify_log_text(&text));
    if found {
        0
    } else {
        3
    }
}

/// `--check-toolchain`: what the build will use, everything wrong with it, and
/// one file compiled and linked with it. It answers "can this PC build the game"
/// without starting a build, which is the only way to find out that a header is
/// missing before twenty minutes of compiling.
///
/// Exit codes: 0 ready, 1 a piece is missing or too old, 2 the pieces are there
/// but they cannot compile and link the test file.
/// `--build-shaders`: the shader half of the build, for an install that has the shader tools and
/// a built engine but no recompiler sources. `--game PATH` names the dump, as it does for `--play`.
fn build_shaders_cli(args: &[String]) -> i32 {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        eprintln!(
            "--build-shaders: this is the packaged Linux build path; Windows runs the whole build with Build the game"
        );
        return 2;
    }
    #[cfg(target_os = "linux")]
    {
        let (mut config, _warning) = Config::load();
        if let Some(game) = startup::game_arg(args) {
            if let Err(e) = crate::startup::apply_game_arg(&mut config, &game) {
                eprintln!("--build-shaders: {e}");
                return 1;
            }
        }
        crate::linux::resolve_saved_game(&mut config);
        let Some(root) = engine::root() else {
            eprintln!(
                "--build-shaders: the engine folder engine/weavecore (or legacy engine/fefw-recomp) is missing beside the launcher"
            );
            return 1;
        };
        let exefs = std::path::PathBuf::from(config.paths.exefs.trim());
        let romfs = std::path::PathBuf::from(config.paths.romfs.trim());
        let dlc = Some(config.paths.dlc.trim().to_string())
            .filter(|d| !d.is_empty())
            .map(std::path::PathBuf::from);
        let ctx = crate::jobs::console(&engine::STAGES);
        match crate::linux::build_shaders_only(&ctx, &root, &exefs, &romfs, dlc.as_deref()) {
            Ok(_) => {
                println!("shaders: the cache is complete and validated");
                0
            }
            Err(e) => {
                eprintln!("--build-shaders: {e}");
                1
            }
        }
    }
}

fn check_toolchain_cli() -> i32 {
    // The registry first: it is what the Requirements page and the pre-build
    // check read, and it names every log the player can act on.
    let rows = crate::deps::check();
    let (text, code) = toolchain_report(
        crate::player_build::player_mode(),
        &rows,
        developer_toolchain_report,
    );
    print!("{text}");
    code
}

/// The text and exit code of `--check-toolchain`.
///
/// A release install is a player build: its dependency rows already skip the source-only tools, and it gets the
/// player receipt below. `developer` probes Visual Studio, the Windows SDK and the carried LLVM toolchain, prints
/// their receipt and compiles the probe file. It runs only for a source checkout, so a player command never starts
/// `vswhere`, `vcvars64.bat` or the compiler probe.
fn toolchain_report(
    player: bool,
    rows: &[crate::deps::Row],
    developer: impl FnOnce() -> (String, i32),
) -> (String, i32) {
    let mut out = String::from("requirements:\n");
    for row in rows {
        // A player build does not report the source-only tools (Visual Studio, the Windows SDK, LLVM, CMake,
        // Ninja and NASM) at all: they are not part of its requirements and nothing probed them.
        if player && row.dep.need == crate::deps::Need::SourceOnly {
            continue;
        }
        out.push_str(&format!(
            "  {:<30} {:<11} {:<8} {}\n",
            row.dep.name,
            row.status.label(),
            if row.required { "required" } else { "optional" },
            row.status.detail()
        ));
    }
    // #147: a "not found" row without the lookup is not actionable. Print the
    // exact names and directories NASM detection tried, including the common
    // installer paths that are not on PATH. Neither the native Linux build nor a
    // player build from a release uses NASM, so neither report belongs there.
    if cfg!(windows) && !player {
        out.push('\n');
        out.push_str(&crate::deps::nasm_search_report());
        out.push('\n');
    }
    let blocking = crate::deps::blocking(rows);
    for row in &blocking {
        let install = match row.dep.install {
            Some(i) => i.line().to_string(),
            None => row.dep.note.to_string(),
        };
        out.push_str(&format!(
            "\nmissing: {} (needs {})\n  detection: {}\n  install: {install}\n",
            row.dep.name,
            row.dep.min.unwrap_or("any version"),
            row.status.detail()
        ));
    }
    if !blocking.is_empty() {
        return (out, 1);
    }
    if player {
        out.push_str(&player_build_receipt(rows));
        return (out, 0);
    }
    if !cfg!(windows) {
        // The developer probe below looks for vswhere, the Windows SDK and clang-cl. On Linux the native build uses
        // the system clang/CMake/Ninja, so a ready native toolchain is a success, not a list of missing Windows parts.
        if crate::platform::build_supported() {
            out.push_str(
                "\nnative Linux toolchain: clang, CMake, Ninja, Python and bash are present; Build the game uses them\n",
            );
            return (out, 0);
        }
        out.push_str(&format!(
            "\nproblem: the native Linux build tools are not all present. {} Then run this check again.\n",
            crate::deps::LINUX_TOOLS_HINT
        ));
        return (out, 1);
    }
    let (text, code) = developer();
    out.push_str(&text);
    (out, code)
}

/// The receipt for a player build: the release carries the game runtime and the managed Zig compiles the lifted
/// game code. It names no Visual Studio, Windows SDK or other source-checkout tool.
fn player_build_receipt(rows: &[crate::deps::Row]) -> String {
    let mut out = format!(
        "\nplayer build: the release carries the prebuilt game runtime and builds the game with Zig {}; it uses no developer toolchain\n",
        crate::player_build::ZIG_VERSION
    );
    if let Some(zig) = crate::deps::row(rows, "zig") {
        if matches!(zig.status, crate::deps::Status::FirstBuild { .. }) {
            out.push_str(&format!(
                "Zig {} is downloaded and checked automatically before the first build\n",
                crate::player_build::ZIG_VERSION
            ));
        }
    }
    out
}

/// The developer toolchain half of `--check-toolchain`: probe Visual Studio, the Windows SDK and the carried
/// LLVM/CMake/Ninja toolchain, compile and link one test file with it, and print the receipt.
fn developer_toolchain_report() -> (String, i32) {
    let mut out = String::new();
    let tc = crate::toolchain::probe();
    for (name, value) in crate::toolchain::stale_env() {
        out.push_str(&format!("ignoring the inherited {name}={value}\n"));
    }
    if !tc.problems.is_empty() {
        for p in &tc.problems {
            out.push_str(&format!("\nproblem: {p}\n"));
        }
        return (out, 1);
    }
    let resolved = match crate::toolchain::init() {
        Ok(r) => r,
        Err(e) => {
            out.push_str(&format!("\nproblem: {e}\n"));
            return (out, 1);
        }
    };
    out.push_str(&format!("\ntoolchain: {}\n", resolved.toolchain.summary()));
    out.push_str(&format!(
        "fingerprint: {}\n",
        resolved.toolchain.fingerprint()
    ));
    let dir = std::env::temp_dir().join("emblemweave-toolchain-probe");
    match crate::toolchain::probe_build(&resolved.compiler, &resolved.env, &dir) {
        Ok(()) => {
            out.push_str(
                "\nthe toolchain compiled and linked its test file with its own headers, libraries and SDK; the build can start\n",
            );
            (out, 0)
        }
        Err(e) => {
            out.push_str(&format!("\nproblem: {e}\n"));
            (out, 2)
        }
    }
}

/// `--scale FACTOR` for a screenshot/layout run: 2 is 200 %. Values outside
/// the range a display would report are ignored instead of making a bad image.
fn capture_scale(args: &[String]) -> Option<f32> {
    args.iter()
        .position(|a| a == "--scale")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|s| (0.5..=4.0).contains(s))
}

/// `--scroll POINTS` for a screenshot run: the page offset to capture, so a
/// row below the first screenful can be checked without a window taller than
/// the display.
fn capture_scroll(args: &[String]) -> f32 {
    args.iter()
        .position(|a| a == "--scroll")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .unwrap_or(0.0)
}

/// `--open-unit N` for a screenshot run only, the way `--scroll` is applied only
/// when `--screenshot` is set: without a capture nothing is forced open, so a
/// later normal launch of the same install cannot inherit an open panel.
fn capture_unit(screenshot: bool, unit: Option<usize>) -> Option<usize> {
    if screenshot {
        unit
    } else {
        None
    }
}

/// `--gpu-list NAME|KIND|VRAM_MB|AV1;...` for a screenshot of the GPU row with a
/// chosen adapter list. The fourth field is optional (`1`, `true`, `yes` or
/// `av1`); `none` (or an empty value) is the no-Vulkan-device case. Nothing here
/// touches the real Vulkan enumeration or the saved settings; it only supplies
/// the list this run draws.
fn parse_capture_devices(spec: &str) -> Result<Vec<crate::gpu::Device>, String> {
    if spec.trim().is_empty() || spec.trim().eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    spec.split(';')
        .filter(|entry| !entry.trim().is_empty())
        .map(|entry| {
            let mut fields = entry.split('|');
            let name = fields.next().unwrap_or_default().trim();
            let kind = fields.next().unwrap_or_default().trim();
            let vram = fields.next().unwrap_or("0").trim();
            let av1 = fields.next().unwrap_or("0").trim().to_ascii_lowercase();
            if name.is_empty() {
                return Err(format!("the device in {entry:?} has no name"));
            }
            let av1_decode = match av1.as_str() {
                "" | "0" | "false" | "no" => false,
                "1" | "true" | "yes" | "av1" => true,
                _ => return Err(format!("{av1:?} is not 0/1 for AV1 decode")),
            };
            let kind = match kind.to_ascii_lowercase().as_str() {
                "integrated" => "Integrated",
                "discrete" => "Discrete",
                "virtual" => "Virtual",
                "cpu" => "CPU",
                "other" | "" => "Other",
                _ => {
                    return Err(format!(
                        "{kind:?} is not Integrated, Discrete, Virtual, CPU or Other"
                    ))
                }
            };
            let vram_mb = vram
                .parse::<u64>()
                .map_err(|_| format!("{vram:?} is not a VRAM size in MiB"))?;
            Ok(crate::gpu::Device {
                name: name.to_string(),
                kind,
                vram_mb,
                av1_decode,
            })
        })
        .collect()
}

/// A release build is a `windows` subsystem binary: a flag such as `--verify-tools` has no console to print to unless
/// the process attaches to the one that started it. A double-click has no parent console and this fails harmlessly.
#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

/// Print the folders the launcher resolves for this process and exit. Used by
/// the integration test that starts the real executable with
/// `RECOMPLAUNCHER_DATA` set; it also gives support a one-line answer when a
/// storage question depends on the environment RecompLauncher supplied.
fn print_storage_paths() -> ! {
    let mode = match platform::storage_mode() {
        platform::StorageMode::Launcher(_) => "launcher",
        platform::StorageMode::Portable(_) => "portable",
        platform::StorageMode::Profile(_) => "profile",
    };
    println!("mode={mode}");
    for (name, path) in [
        ("data", Config::dir()),
        ("settings", Config::path()),
        ("saves", Config::save_dir()),
        ("mods", mods::dir()),
        ("logs", jobs::log_dir()),
    ] {
        println!(
            "{name}={}",
            path.map(|p| p.display().to_string()).unwrap_or_default()
        );
    }
    // The generated engine folders, when this copy has an engine checkout. They answer the storage question for a
    // build, a play and the shader caches without starting a build.
    if let Some(root) = engine::root() {
        let (corpus, spirv) = engine::shader_paths(&root);
        for (name, path) in [
            ("engine", root.clone()),
            ("engine_output", engine::output_root(&root)),
            ("carried_tools", portable::dir_for(&root)),
            ("shader_corpus", corpus),
            ("shader_cache", spirv),
            ("bc7_cache", engine::bc7_cache_dir(&root)),
        ] {
            println!("{name}={}", path.display());
        }
    }
    std::process::exit(0)
}

/// Print how this process's arguments select the startup mode and resolve the game input, without
/// opening a window or writing settings. Used by the integration tests that start the real
/// executable with RecompLauncher's environment and arguments.
fn print_startup_intent() -> ! {
    let args: Vec<String> = std::env::args().collect();
    match crate::recomplaunch::startup_intent_now(&args) {
        crate::recomplaunch::StartupIntent::Launcher => {
            println!("intent=launcher");
            if let Some(game) = crate::startup::game_arg(&args) {
                println!("game={game}");
            }
            std::process::exit(0);
        }
        crate::recomplaunch::StartupIntent::Direct { .. } => {
            let (mut config, _) = Config::load();
            if let Err(error) = crate::recomplaunch::resolve_direct_config(&mut config, &args) {
                eprintln!("startup-intent: {error}");
                std::process::exit(1);
            }
            println!("intent=direct");
            println!("game_root={}", config.paths.game_root);
            println!("exefs={}", config.paths.exefs);
            println!("romfs={}", config.paths.romfs);
            println!("dlc={}", config.paths.dlc);
            std::process::exit(0);
        }
    }
}

/// Test seam: report the state the launcher window would open with after a failed direct
/// start, without creating the window. Used by the RecompLauncher direct-start end-to-end
/// test (`EW_TEST_DIRECT_FALLBACK`).
fn print_direct_fallback_probe(args: &[String]) -> ! {
    let (mut config, _) = Config::load();
    let direct_failure = take_startup_fallback(&mut config, args);
    config.lab.normalize();
    let page = startup_error_page(direct_failure.as_ref()).unwrap_or(Page::Overview);
    let reason = direct_failure
        .as_ref()
        .map(|failure| failure.message.replace(['\r', '\n'], " "))
        .unwrap_or_default();
    let notice = direct_failure
        .as_ref()
        .map(startup_fallback_notice)
        .unwrap_or_default()
        .replace(['\r', '\n'], " ");
    println!("outcome=fallback");
    println!("page={}", page.label());
    println!(
        "game_valid={}",
        direct_failure
            .as_ref()
            .is_some_and(|failure| failure.game_valid)
    );
    println!("reason={reason}");
    println!("notice={notice}");
    println!("game_root={}", config.paths.game_root);
    println!("exefs={}", config.paths.exefs);
    println!("romfs={}", config.paths.romfs);
    println!(
        "config_saved={}",
        Config::path().is_some_and(|path| path.exists())
    );
    std::process::exit(0);
}

/// Write the run configuration for a packed package, mods and add-on content
/// through the normal Play configuration path, print the result and exit.
/// Used by the launcher-to-runtime integration test; it does not start a game.
fn write_play_config_probe() -> ! {
    let probe = (|| -> Result<(), String> {
        let (config, _) = Config::load();
        let root = engine::root().ok_or(
            "the engine folder engine/weavecore (or legacy engine/fefw-recomp) is missing",
        )?;
        let dir = engine::run_dir().ok_or(crate::platform::NO_DATA_DIR)?;
        let exe = engine::game_exe(&root);
        let romfs = PathBuf::from(config.paths.romfs.trim());
        let dlc = Some(PathBuf::from(config.paths.dlc.trim())).filter(|p| p.is_dir());
        let save_dir = Config::save_dir().ok_or(crate::platform::NO_DATA_DIR)?;
        let mods = dir.join("mods");
        std::fs::create_dir_all(&mods).map_err(|e| format!("creating {}: {e}", mods.display()))?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        // The build-written configuration, with a pack switched off after the build so Play must sync [aoc] exclude.
        let ini = engine::ini_text(
            &root,
            &engine::RunConfig {
                exefs: engine::prepared_exefs(&root),
                romfs,
                dlc,
                dlc_exclude: Vec::new(),
                save_dir,
                mods,
            },
        );
        let ini_path = dir.join("emblemweave.ini");
        std::fs::write(&ini_path, ini)
            .map_err(|e| format!("writing {}: {e}", ini_path.display()))?;
        engine::prepare_play_config(&root, &dir, &exe, &config)?;
        println!("ini={}", ini_path.display());
        Ok(())
    })();
    match probe {
        Ok(()) => std::process::exit(0),
        Err(error) => {
            eprintln!("play-config-probe: {error}");
            std::process::exit(1);
        }
    }
}

/// Write the settings file, a save profile, a switched-off mod and a job log
/// through the same code paths the launcher uses, print each file and exit.
/// Used by the integration test that starts the real executable with
/// `RECOMPLAUNCHER_DATA` set; it also answers a support question about where
/// this build writes. No preference is changed: the settings are saved exactly
/// as they load. The mod folder starts with `_`, the prefix that makes the
/// engine and the Mods page treat it as switched off.
fn write_storage_probe() -> ! {
    let probe = (|| -> Result<(), String> {
        use std::io::Write;

        let (config, _) = Config::load();
        config.save()?;
        println!(
            "settings_file={}",
            Config::path()
                .ok_or(crate::platform::NO_DATA_DIR)?
                .display()
        );

        let save_dir = Config::save_dir().ok_or(crate::platform::NO_DATA_DIR)?;
        let profile = saves::create_empty_profile(&save_dir, "RecompLauncher probe")?;
        println!(
            "save_file={}",
            profile.path.join(saves::EMPTY_PROFILE_MARKER).display()
        );

        let mods_dir = mods::dir().ok_or(crate::platform::NO_DATA_DIR)?;
        let folder = mods_dir.join("_RecompLauncher probe");
        std::fs::create_dir_all(&folder)
            .map_err(|e| format!("creating {}: {e}", folder.display()))?;
        mods::write_info(
            &folder,
            &mods::Info {
                title: "RecompLauncher probe".into(),
                ..mods::Info::default()
            },
        )?;
        println!("mod_file={}", folder.join("emblemweave.json").display());

        let log_dir = jobs::log_dir().ok_or(crate::platform::NO_DATA_DIR)?;
        let (log_path, mut log) = jobs::open_log(&log_dir, jobs::JobKind::Detect)
            .map_err(|e| format!("opening a log in {}: {e}", log_dir.display()))?;
        writeln!(log, "storage probe: setting, save, mod and log written")
            .and_then(|()| log.flush())
            .map_err(|e| format!("writing {}: {e}", log_path.display()))?;
        println!("log_file={}", log_path.display());
        Ok(())
    })();
    match probe {
        Ok(()) => std::process::exit(0),
        Err(error) => {
            eprintln!("storage-probe: {error}");
            std::process::exit(1);
        }
    }
}

fn version_line() -> String {
    let platform = if cfg!(windows) {
        "windows-x64"
    } else {
        "linux-x64"
    };
    format!("EmblemWeave {} ({platform})", env!("CARGO_PKG_VERSION"))
}

/// Starts the desktop launcher (Windows and Linux): CLI options, then the eframe window.
/// Android enters through [`android::run`] instead (see `apps/emblemweave-android`).
pub fn desktop_main() -> eframe::Result<()> {
    if std::env::args_os().len() > 1 {
        attach_parent_console();
    }
    crash::install();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("{}", version_line());
        return Ok(());
    }
    if args.iter().any(|a| a == "--print-storage-paths") {
        print_storage_paths();
    }
    if args.iter().any(|a| a == "--print-startup-intent") {
        print_startup_intent();
    }
    if args.iter().any(|a| a == "--write-storage-probe") {
        write_storage_probe();
    }
    if args.iter().any(|a| a == "--write-play-config-probe") {
        write_play_config_probe();
    }
    // The commit this binary was built from, for the deploy guard (tools/check_exe_revision.ps1). A rebuilt tree can
    // still yield an old executable when `target/` is reused; this line lets a script compare the artifact with HEAD.
    if args.iter().any(|a| a == "--build-commit") {
        println!("{}", env!("EW_BUILD_STAMP"));
        return Ok(());
    }
    // The Vulkan layers button without the window: repair missing known layers in the user Vulkan folder.
    if let Some(i) = args.iter().position(|a| a == "--download-vulkan-layers") {
        let filter = args
            .get(i + 1)
            .filter(|a| !a.starts_with('-'))
            .map(String::as_str);
        match vk_layer_download::download_now(filter) {
            vk_layer_download::Outcome::NothingMissing => {
                println!("all Vulkan layer libraries are already present");
                std::process::exit(0);
            }
            vk_layer_download::Outcome::Finished {
                installed,
                failures,
            } => {
                for name in &installed {
                    println!("installed {name}");
                }
                for failure in &failures {
                    eprintln!("{}: {}", failure.layer, failure.message);
                }
                if !installed.is_empty() {
                    println!("downloaded {} Vulkan layer(s)", installed.len());
                }
                std::process::exit(if failures.is_empty() { 0 } else { 1 });
            }
        }
    }
    // Read-only evidence for issue #70: hash the effective ExeFS and RomFS from
    // a `.nup` and from an extracted folder, write both manifests and the
    // per-path differences as JSON, and exit 2 when they differ. This does not
    // build, play, write the overlay, or change any runtime setting. It runs
    // before first-run setup or a tool fetch so the comparison itself only
    // reads the two trees and writes its report.
    if let Some(i) = args.iter().position(|a| a == "--compare-data") {
        let nup = args.get(i + 1).cloned().unwrap_or_default();
        let folder = args.get(i + 2).cloned().unwrap_or_default();
        if nup.is_empty() || folder.is_empty() {
            eprintln!("usage: EmblemWeave.exe --compare-data <game.nup> <folder> [report.json]");
            std::process::exit(1);
        }
        let out = args
            .get(i + 3)
            .filter(|arg| !arg.starts_with("--"))
            .cloned()
            .unwrap_or_else(|| "data-compare.json".to_string());
        match manifest::compare_data_cli(
            std::path::Path::new(&nup),
            std::path::Path::new(&folder),
            std::path::Path::new(&out),
        ) {
            Ok(report) => std::process::exit(if report.equal { 0 } else { 2 }),
            Err(e) => {
                eprintln!("compare-data: {e}");
                std::process::exit(1);
            }
        }
    }
    // Before anything reads the settings: a fresh copy keeps its data beside the program, so the first run writes its config there.
    platform::adopt_portable_on_first_run();
    // Automatic dependency provisioning from a console: status (exit 0 when the ZBIC decoder is ready) and a foreground install.
    if args.iter().any(|a| a == "--provision-status") {
        print!("{}", provision::status_text());
        std::process::exit(if provision::status_ok() { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--provision-zbic") {
        match provision::cli_ensure_zbic() {
            Ok(line) => {
                println!("{line}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("provision-zbic: {e}");
                std::process::exit(1);
            }
        }
    }
    // Linux dependency management from a console: inventory, checks and the same installs the Requirements page runs.
    #[cfg(target_os = "linux")]
    if args.iter().any(|a| {
        matches!(a.as_str(), "--deps-list" | "--deps-check" | "--deps-json")
            || a == "--deps-install"
            || a.starts_with("--deps-install=")
    }) {
        std::process::exit(dep_manager::cli(&args));
    }
    // Prime the tool_path cache with the correct PATH (including portable tools) before any
    // background thread or CLI command calls it. This ensures --check-toolchain and --build-engine
    // see the same CMake discovery as the build (issue #35).
    let _ = crate::toolchain::tool_path();
    // A copy without `tools\bin` carries the missing toolchain pieces into it on first run, in the background; the
    // Requirements page reports them as Carried once they land. Pieces the PC already has are not downloaded. `--fetch-tools`
    // forces all four in the foreground, so do not start the background fetch as well: both would download the same archives.
    let fetch_tools = args.iter().any(|a| a == "--fetch-tools");
    // Re-hash every carried tool without downloading or starting the background fetch. Exit 0 when every required file
    // matches the manifest written at install time, 1 when something is missing or damaged, so a build machine can gate
    // on it (issue #116).
    if args.iter().any(|a| a == "--verify-tools") {
        let (report, ok) = portable::verify_report();
        println!("{report}");
        std::process::exit(if ok { 0 } else { 1 });
    }
    if !fetch_tools {
        portable::auto_start();
    }
    // Carry the toolchain the release ships: the same four downloads the launcher would do on first run, runnable from a
    // console so a build machine can prepare `tools\bin` without opening the window.
    if fetch_tools {
        let last = std::cell::RefCell::new(String::new());
        let r = portable::install_all(&|f, line| {
            if *last.borrow() != line {
                println!("{:>3.0}% {line}", f * 100.0);
                *last.borrow_mut() = line;
            }
        });
        match r {
            Ok(()) => {
                println!(
                    "every piece is carried in {}",
                    portable::bin_dir()
                        .map(|d| d.display().to_string())
                        .unwrap_or_default()
                );
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("fetching the toolchain: {e}");
                std::process::exit(1);
            }
        }
    }
    // The Graphics page's preset picker, runnable from a console: copies the shipped shaders and preset beside weavecore.exe
    // and points ReShade.ini at them.
    if let Some(i) = args.iter().position(|a| a == "--apply-preset") {
        let name = args.get(i + 1).cloned().unwrap_or_default();
        match engine::apply_reshade_preset(&name) {
            Ok(msg) => {
                println!("{msg}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
    if args.iter().any(|a| a == "--check-toolchain") {
        std::process::exit(check_toolchain_cli());
    }
    // Build the shader half without the window. A packaged install has no recompiler sources, so
    // this is the only build there: extract the dump's shaders, translate them, validate the cache.
    if args.iter().any(|a| a == "--build-shaders") {
        std::process::exit(build_shaders_cli(&args));
    }
    // The dependency table the docs carry, from the registry the build checks:
    // the same text goes into README.md and docs/TROUBLESHOOTING.md.
    if args.iter().any(|a| a == "--print-requirements") {
        print!("{}", crate::deps::active_markdown());
        std::process::exit(0);
    }
    // Unpack a package whose RomFS is packed with zstd for an older engine that reads an overlay; current builds stream packed entries
    // directly from the package and need no unpack. Kept as an explicit tool so it can be run by hand on a package.
    if let Some(i) = args.iter().position(|a| a == "--unpack-romfs") {
        let src = args.get(i + 1).cloned().unwrap_or_default();
        let dest = args
            .get(i + 2)
            .cloned()
            .unwrap_or_else(|| "romfs-unpacked".to_string());
        let r = gamedata::unpack_romfs_command(
            std::path::Path::new(&src),
            std::path::Path::new(&dest),
            &mut |m| println!("{m}"),
        );
        match r {
            Ok(write) if write.reused => {
                println!("the overlay in {dest} is already up to date");
                std::process::exit(0);
            }
            Ok(write) => {
                println!(
                    "{} files, {:.1} GB written to {dest}",
                    write.written,
                    write.written_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                );
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("unpack-romfs: {e}");
                std::process::exit(1);
            }
        }
    }
    // About's portable switch without the window: the same call the button makes, for a script or a support reply.
    if let Some(i) = args.iter().position(|a| a == "--portable") {
        let on = !matches!(args.get(i + 1).map(String::as_str), Some("off") | Some("0"));
        let Some(dir) = platform::exe_dir() else {
            eprintln!("portable: the folder this copy runs from could not be found");
            std::process::exit(1);
        };
        match platform::set_portable(&dir, on) {
            Ok(copied) => {
                let where_to = dir.join("data");
                if on {
                    println!(
                        "portable mode is on: {} (restart to use it)",
                        where_to.display()
                    );
                    if let Some(save) = copied {
                        println!("saves copied to {}", save.display());
                    }
                } else {
                    println!("portable mode is off; the data folder is left in place");
                }
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("portable: {e}");
                std::process::exit(1);
            }
        }
    }
    // Download and verify one vendor's upscaler or frame-generation files without the window.
    if let Some(i) = args.iter().position(|a| a == "--install-upscalers") {
        let choice = args.get(i + 1).map(String::as_str).unwrap_or("");
        let (vendor_text, release_text) = match choice.split_once('@') {
            Some((vendor, release)) => (vendor, Some(release)),
            None => (choice, None),
        };
        let Some(vendor) = upscalers::vendor_from_cli(vendor_text) else {
            eprintln!("--install-upscalers: choose fsr, dlss, dlss-fg or xess, optionally with @<release> (fsr@3.1.6, dlss@2.14.1, dlss-fg@2.14.1, xess@3.0.2)");
            std::process::exit(2);
        };
        let release = match release_text {
            Some(id) => match vendor.release_index(id) {
                Some(index) => index,
                None => {
                    let names: Vec<&str> = vendor.releases().iter().map(|r| r.id).collect();
                    eprintln!(
                        "--install-upscalers: {} has no release {id}; available: {}",
                        vendor.label(),
                        names.join(", ")
                    );
                    std::process::exit(2);
                }
            },
            None => 0,
        };
        let mut reported = 0u64;
        let done = match upscalers::fetch_and_install_release(
            vendor,
            release,
            &mut |done, total| {
                if done > reported && (done - reported >= (8 << 20) || done == total) {
                    eprintln!("{}: {} of {} bytes", vendor.label(), done, total);
                    reported = done;
                }
            },
            &|| false,
        ) {
            Ok(done) => done,
            Err(e) => {
                eprintln!("--install-upscalers: {e}");
                std::process::exit(1);
            }
        };
        if done.already {
            println!(
                "{} files are already installed and verified in {}",
                vendor.label(),
                done.dir.display()
            );
        } else {
            println!(
                "{} installed in {} ({} files installed, {} files of another release removed)",
                done.version,
                done.dir.display(),
                done.installed,
                done.pruned
            );
        }
        std::process::exit(0);
    }
    // The Feature Center without the window: detected hardware, every catalog
    // entry evaluated, and its status. `--components json` prints the same as JSON.
    if let Some(i) = args.iter().position(|a| a == "--components") {
        let json = args.get(i + 1).map(String::as_str) == Some("json");
        let (config, _) = Config::load();
        let hardware = components::detect_now(&config);
        let evidence = components::collect(&config);
        let assessments = components::assess_all(&hardware, &evidence);
        if json {
            let report = components::Report {
                hardware,
                components: assessments,
            };
            match serde_json::to_string_pretty(&report) {
                Ok(text) => println!("{text}"),
                Err(e) => {
                    eprintln!("--components: {e}");
                    std::process::exit(1);
                }
            }
        } else {
            match hardware.active() {
                Some(gpu) => println!(
                    "GPU: {} ({} ID {:04X}:{:04X}, {}, driver {}, {})",
                    gpu.name,
                    gpu.vendor.label(),
                    gpu.vendor_id,
                    gpu.device_id,
                    gpu.arch.label(),
                    gpu.driver,
                    gpu.api
                ),
                None => println!("GPU: none detected"),
            }
            if let Some(v) = hardware.adrenalin {
                println!(
                    "Adrenalin: {}.{}.{} (AMD Software: Adrenalin Edition, read from the display driver entry)",
                    v.0, v.1, v.2
                );
            }
            println!(
                "CPU: {} ({} logical), {} GB memory, {} ({})",
                hardware.cpu,
                hardware.cpu_logical,
                hardware.memory_mb.unwrap_or(0) / 1024,
                hardware.os_name,
                hardware.arch
            );
            println!();
            for a in &assessments {
                println!("[{}] {} — {}", a.status.label(), a.name, a.reason);
                println!("    hardware: {}", a.requirement);
            }
        }
        std::process::exit(0);
    }
    // The Graphics page's "Look for the files" without the window, for a support report or a script.
    if args.iter().any(|a| a == "--adopt-upscalers") {
        match engine::adopt_upscaler_files() {
            Ok(outcome) => {
                println!("{}", outcome.message);
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("adopt-upscalers: {e}");
                std::process::exit(1);
            }
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--import-save") {
        let code = args
            .get(i + 1)
            .map(|s| import_save_cli(s))
            .unwrap_or(std::process::ExitCode::FAILURE);
        std::process::exit(if code == std::process::ExitCode::SUCCESS {
            0
        } else {
            1
        });
    }
    if args.iter().any(|a| a == "--recover-saves") {
        std::process::exit(recover_saves_cli());
    }
    if let Some(i) = args.iter().position(|a| a == "--verify-log") {
        let path = args.get(i + 1).map(|s| s.as_str());
        std::process::exit(verify_log_cli(path));
    }
    // `--play`: start the game the way the Play button does, then report the two facts a
    // session without a pointing device cannot show: the engine presented a frame, and the
    // cheat backend can read the game's memory. The launcher stays the game's parent, which
    // is what the kernel's ptrace scope requires.
    if args.iter().any(|a| a == playtest::ARG) {
        std::process::exit(playtest::run(&args));
    }
    // RecompLauncher setup step: build from the player's copy without a window, in the format
    // its setup screen reads.
    if args.iter().any(|a| a == recomplaunch::PREPARE_ARG) {
        std::process::exit(recomplaunch::run_prepare(&args));
    }
    // RecompLauncher Play: skip the launcher window and start the game. A failure opens the
    // normal launcher with the reason instead of exiting silently.
    if recomplaunch::startup_intent_now(&args).is_direct() {
        match recomplaunch::run_direct(&args) {
            Ok(code) => std::process::exit(code),
            Err(failure) => {
                eprintln!("EmblemWeave could not start directly: {}", failure.message);
                recomplaunch::set_gui_error(failure);
                if std::env::var_os(recomplaunch::TEST_DIRECT_FALLBACK_ENV).is_some() {
                    print_direct_fallback_probe(&args);
                }
            }
        }
    }
    // Screenshot and layout checks need a repeatable window size; it changes
    // this run only and never touches the saved preferences. `--scale 2`
    // doubles the physical window while egui's points stay the same, which is
    // what a 200 % display does.
    let scale = capture_scale(&args).unwrap_or(1.0);
    // Handheld panels are 1280 × 800 (Steam Deck) or commonly 1280 × 720
    // (other handhelds). The default window follows the detected device and
    // the per-run --handheld/--desktop flag, so a first Gaming Mode launch is
    // never born wider than the screen. A saved layout mode still applies
    // inside the launcher; the window is freely resizable.
    let handheld_flag = if args.iter().any(|a| a == "--handheld") {
        Some(true)
    } else if args.iter().any(|a| a == "--desktop") {
        Some(false)
    } else {
        None
    };
    let detected = crate::device::detect();
    let handheld_default = handheld_flag.unwrap_or_else(|| detected.handheld_ui_default());
    let default_size = crate::handheld::default_window_size(&detected, handheld_default);
    // Linux handhelds include 960 × 600 class panels; Windows keeps the
    // existing minimum so its desktop layout is unchanged.
    let min_size = if cfg!(windows) {
        [1120.0, 720.0]
    } else {
        [960.0, 600.0]
    };
    let window_size = args
        .iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?]))
        .map(|[w, h]| [w.max(min_size[0]), h.max(min_size[1])])
        .unwrap_or(default_size);
    // The launcher draws its own top bar and window buttons. Keeping the
    // native title bar would put a stock Windows strip above that design.
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([window_size[0] * scale, window_size[1] * scale])
        .with_min_inner_size([min_size[0] * scale, min_size[1] * scale])
        .with_decorations(false)
        .with_resizable(true)
        // The Wayland app id, which is what KDE and GNOME match against a
        // `.desktop` file: it has to be the same string as the entry's
        // `StartupWMClass`, or the taskbar and the switcher draw a generic icon.
        .with_app_id("EmblemWeave")
        .with_title("EmblemWeave");
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    // A folder install has no package manager to place a menu entry, so the launcher writes its own
    // entry and icons for this user before the window opens. It is a no-op when they are current.
    // Check the launcher-managed Python environment in the background once the window opens; nothing is downloaded when
    // an existing verified environment is already ready.
    provision::auto_start();
    desktop_entry::ensure_installed();
    eframe::run_native(
        "EmblemWeave",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
